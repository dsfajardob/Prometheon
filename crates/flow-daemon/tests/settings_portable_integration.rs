#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET /api/settings/export`, `POST /api/settings/import` and `GET /api/settings/storage` over a
//! temporary data folder, through the daemon's own router.

mod support;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
/// Uri, body, status, the field refused or named by the error, and the settings file after.
type Case<'a> = (&'a str, Value, StatusCode, Option<&'a str>, &'a [u8]);

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    // The daemon's own router: proves settings_portable_router() is merged into build_router.
    let router = daemon.router();
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.map(|v| v.to_string()).unwrap_or_default()))?;
    let resp = router.oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[tokio::test]
async fn export_import_round_trip_preview_and_refusals() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    tokio::fs::create_dir_all(&data_dir).await?;
    let settings_file = data_dir.join("settings.json");
    // A key this version does not know stays in the user's file through every write.
    tokio::fs::write(&settings_file, r#"{"future_key":{"x":1}}"#).await?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data_dir.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;

    let saved = json!({ "appearance": { "theme": "dark" }, "keep_awake_while_running": true });
    let (status, _) = send(&daemon, Method::PUT, "/api/settings", Some(saved)).await?;
    assert_eq!(status, StatusCode::OK);
    let original = tokio::fs::read(&settings_file).await?;

    let (status, export) = send(&daemon, Method::GET, "/api/settings/export", None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(export["schema_version"], 1);
    assert_eq!(export["kind"], "prometheon_settings");
    assert!(export["settings"].get("future_key").is_none());
    assert_eq!(
        tokio::fs::read(&settings_file).await?,
        original,
        "export writes nothing"
    );

    let change = json!({ "keep_awake_while_running": false, "appearance": { "theme": "light" } });
    let (status, _) = send(&daemon, Method::PATCH, "/api/settings", Some(change)).await?;
    assert_eq!(status, StatusCode::OK);
    let changed = tokio::fs::read(&settings_file).await?;

    // Sets `key` of the object at `parent` in a copy of the export.
    let with = |parent: &str, key: &str, value: Value| -> TestResult<Value> {
        let mut file = export.clone();
        file.pointer_mut(parent)
            .and_then(Value::as_object_mut)
            .ok_or("the parent is an object")?
            .insert(key.to_owned(), value);
        Ok(file)
    };
    let mut theem = export.clone();
    theem["settings"]["theem"] = json!("dark");
    let cases: [Case<'_>; 5] = [
        (
            "/api/settings/import",
            with(
                "/settings",
                "legacy_code_check_command",
                json!("sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"),
            )?,
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("settings.legacy_code_check_command"),
            &changed,
        ),
        (
            "/api/settings/import",
            with("", "schema_version", json!(2))?,
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("schema_version"),
            &changed,
        ),
        (
            "/api/settings/import",
            with("", "kind", json!("prometheon_flow"))?,
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("kind"),
            &changed,
        ),
        (
            "/api/settings/import?dry_run=true",
            theem.clone(),
            StatusCode::OK,
            Some("theem"),
            &changed,
        ),
        (
            "/api/settings/import",
            theem,
            StatusCode::OK,
            Some("theem"),
            &original,
        ),
    ];
    for (uri, body, expected, field, file_after) in cases {
        let (status, answer) = send(&daemon, Method::POST, uri, Some(body)).await?;
        assert_eq!(status, expected, "{uri}: {answer}");
        let named = answer
            .pointer("/fields/0/field")
            .or_else(|| answer.pointer("/refused/0/field"))
            .and_then(Value::as_str);
        assert_eq!(named, field, "{uri}: {answer}");
        if status == StatusCode::OK {
            assert_eq!(
                answer["changed"],
                json!(["appearance.theme", "keep_awake_while_running"])
            );
        }
        assert_eq!(tokio::fs::read(&settings_file).await?, file_after, "{uri}");
    }
    // The applied import left the file byte-identical to the one exported, unknown key and all.
    let text = tokio::fs::read_to_string(&settings_file).await?;
    assert!(text.contains("future_key") && !text.contains("theem"));

    let (status, storage) = send(&daemon, Method::GET, "/api/settings/storage", None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(storage["known_workspace_count"], 0);
    assert_eq!(storage["settings_file"].as_str(), settings_file.to_str());
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn import_names_every_refused_key_and_writes_the_rest() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data_dir.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let stored = json!({ "stall_warn_minutes": 10, "stall_stop_minutes": 60 });
    let (status, _) = send(&daemon, Method::PUT, "/api/settings", Some(stored)).await?;
    assert_eq!(status, StatusCode::OK);

    let file = |settings: Value| json!({ "schema_version": 1, "kind": "prometheon_settings", "exported_at_utc_ms": 0, "settings": settings });
    // (import settings, refused field, its code, changed)
    let cases = [
        (
            json!({ "appearance": { "theme": "dark", "theem": "light" } }),
            "appearance.theem",
            "unknown_setting",
            json!(["appearance.theme"]),
        ),
        (
            json!({ "stall_stop_minutes": 5, "keep_awake_while_running": true }),
            "stall_stop_minutes",
            "out_of_range",
            json!(["keep_awake_while_running"]),
        ),
    ];
    for (settings, field, code, changed) in cases {
        let (status, preview) = send(
            &daemon,
            Method::POST,
            "/api/settings/import",
            Some(file(settings)),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{preview}");
        assert_eq!(preview["refused"][0]["field"], field, "{preview}");
        assert_eq!(preview["refused"][0]["code"], code, "{preview}");
        assert_eq!(preview["changed"], changed, "{preview}");
    }
    let written: Value =
        serde_json::from_str(&tokio::fs::read_to_string(data_dir.join("settings.json")).await?)?;
    assert_eq!(written["appearance"], json!({ "theme": "dark" }));
    assert_eq!(written["keep_awake_while_running"], true);
    assert_eq!(written["stall_stop_minutes"], 60);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn import_never_turns_raw_theme_css_on() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data_dir.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let import = |appearance: Value| {
        let file = json!({ "schema_version": 1, "kind": "prometheon_settings", "exported_at_utc_ms": 0, "settings": { "appearance": appearance } });
        send(&daemon, Method::POST, "/api/settings/import", Some(file))
    };
    let stored = || async {
        let text = tokio::fs::read_to_string(data_dir.join("settings.json")).await?;
        TestResult::Ok(serde_json::from_str::<Value>(&text)?["appearance"].clone())
    };

    // The switch is off: `true` is left out and named, and the rest of the group is applied.
    let (status, preview) = import(json!({ "theme": "dark", "raw_theme_css": true })).await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["refused"][0]["field"], "appearance.raw_theme_css",
        "{preview}"
    );
    assert_eq!(preview["refused"][0]["code"], "not_imported", "{preview}");
    assert_eq!(preview["changed"], json!(["appearance.theme"]), "{preview}");
    assert_eq!(stored().await?, json!({ "theme": "dark" }));

    // A file carrying only `raw_theme_css: true` under appearance refuses it and leaves existing
    // appearance fields untouched.
    let (status, preview) = import(json!({ "raw_theme_css": true })).await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview["refused"][0]["field"], "appearance.raw_theme_css",
        "{preview}"
    );
    assert_eq!(preview["refused"][0]["code"], "not_imported", "{preview}");
    assert_eq!(preview["changed"], json!([]), "{preview}");
    assert_eq!(stored().await?, json!({ "theme": "dark" }));

    // Settings turns it on. A file that holds `true` then changes nothing, and one may turn it
    // off.
    let on = json!({ "appearance": { "raw_theme_css": true } });
    let (status, _) = send(&daemon, Method::PATCH, "/api/settings", Some(on)).await?;
    assert_eq!(status, StatusCode::OK);
    let (_, preview) = import(json!({ "theme": "light", "raw_theme_css": true })).await?;
    assert_eq!(preview["refused"], json!([]), "{preview}");
    assert_eq!(
        stored().await?,
        json!({ "theme": "light", "raw_theme_css": true })
    );
    let (_, preview) = import(json!({ "theme": "light", "raw_theme_css": false })).await?;
    assert_eq!(
        preview["changed"],
        json!(["appearance.raw_theme_css"]),
        "{preview}"
    );
    assert_eq!(
        stored().await?,
        json!({ "theme": "light", "raw_theme_css": false })
    );
    daemon.shutdown().await;
    Ok(())
}

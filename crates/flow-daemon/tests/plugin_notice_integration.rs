#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The third-party notice (Line C, C3): preview shows it, install and every update that changes
//! it need its hash (`notice_not_confirmed`, nothing written), the texts it shows are checked
//! before it is built, a plugin with no stated author installs, and a plugin installed before
//! the notice existed is listed as needing approval until the user confirms it, also when a roll
//! back brings such a version back. Fake CLIs only: no plugin server is started.

mod support;

use std::path::{Path, PathBuf};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ID: &str = "notice-fixture";
const SERVER: &str = "${PROMETHEON_PLUGIN_ROOT}/server.mjs";

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        plugin_clone_dir: data.join("clones"),
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(support::start_daemon_without_clis(support::accepted(config)).await?)
}

async fn call(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/fixture-notes")
}

/// Writes the fixture plugin into `dest` as `ID`, asking for every host grant and declaring a
/// host listener and agent switches, with `edit` applied to its manifest.
fn write_plugin(dest: &Path, edit: impl Fn(&mut Value)) -> TestResult<Value> {
    std::fs::create_dir_all(dest)?;
    let raw = std::fs::read_to_string(fixture().join("prometheon-plugin.json"))?;
    let mut manifest: Value = serde_json::from_str(&raw)?;
    manifest["plugin_id"] = json!(ID);
    manifest["permissions"]["uses_grants"] =
        json!(["runs.start", "records.read", "definitions.propose"]);
    manifest["contributes"] = json!({
        "host_listener": { "tool": "on_host_event", "timeout_seconds": 60 },
        "agent_switches": [{ "id": "brain_write", "label": "Write notes", "writes": true }]
    });
    edit(&mut manifest);
    std::fs::write(dest.join("prometheon-plugin.json"), manifest.to_string())?;
    std::fs::copy(fixture().join("server.mjs"), dest.join("server.mjs"))?;
    Ok(json!({ "kind": "local_folder", "path": dest }))
}

fn refusal(body: &Value) -> &str {
    body.pointer("/plugin_refusal/code")
        .and_then(Value::as_str)
        .unwrap_or("")
}

async fn preview(d: &RunningDaemon, source: &Value) -> TestResult<(StatusCode, Value)> {
    call(
        d,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
    )
    .await
}

async fn install(
    d: &RunningDaemon,
    source: &Value,
    shown: &Value,
    notice_hash: Value,
) -> TestResult<(StatusCode, Value)> {
    let mut req = json!({ "source": source, "approved_review_hash": shown["review_hash"],
                          "expected_pin": shown["pin"] });
    if !notice_hash.is_null() {
        req["confirmed_notice_hash"] = notice_hash;
    }
    call(d, Method::POST, "/api/plugins/install", Some(req)).await
}

/// The installed entry of `ID` in the plugin list.
async fn listed(d: &RunningDaemon) -> TestResult<Value> {
    let (status, list) = call(d, Method::GET, "/api/plugins", None).await?;
    assert_eq!(status, StatusCode::OK, "{list}");
    let installed = list["installed"].as_array().cloned().unwrap_or_default();
    let entry = installed
        .into_iter()
        .find(|e| e["manifest"]["plugin_id"] == ID);
    Ok(entry.unwrap_or(Value::Null))
}

fn registry(data: &Path) -> TestResult<Value> {
    let path = data.join("library-sources.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Ok(Value::Null);
    };
    Ok(serde_json::from_str(&raw)?)
}

#[tokio::test]
async fn the_notice_is_shown_and_confirmed_before_anything_is_installed() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let source = write_plugin(&tmp.path().join("p"), |_| {})?;

    // A manifest may ask for records.read and declare a host listener and agent switches.
    let (status, shown) = preview(&d, &source).await?;
    assert_eq!(status, StatusCode::OK, "{shown}");
    let notice = &shown["notice"];
    assert_eq!(notice["plugin_id"], ID);
    assert_eq!(notice["version"], "1.0.0");
    // No stated author: the notice says so, and the plugin still installs.
    assert!(notice.get("author").is_none(), "{notice}");
    assert_eq!(
        notice["requested_grants"],
        json!(["runs.start", "records.read", "definitions.propose"])
    );
    assert_eq!(notice["reads_records"], true);
    assert_eq!(notice["spends_quota"], true);
    assert_eq!(notice["reviewed_by_prometheon"], false);
    assert!(
        notice["runs_programs"]
            .as_array()
            .is_some_and(|r| !r.is_empty())
    );
    let hash = notice["notice_hash"].clone();
    assert!(hash.as_str().is_some_and(|h| !h.is_empty()));
    // The host listener is in the trust review, beside the tools of actions.
    let tools = shown["trust_review"]["tools"].as_array().cloned();
    let listener = json!("host_listener:->on_host_event");
    assert!(tools.is_some_and(|t| t.contains(&listener)), "{shown}");

    // Without the notice's hash, or with another, nothing is installed.
    for wrong in [Value::Null, json!("not-the-notice")] {
        let (status, body) = install(&d, &source, &shown, wrong).await?;
        assert_eq!(
            (status, refusal(&body)),
            (StatusCode::CONFLICT, "notice_not_confirmed"),
            "{body}"
        );
        let saved = registry(data.path())?;
        let installed = saved["installed_plugins"].as_array().map_or(0, Vec::len);
        assert_eq!(installed, 0, "nothing is written: {saved}");
    }

    let (status, body) = install(&d, &source, &shown, hash.clone()).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["record"]["confirmed_notice_hash"], hash);
    assert_eq!(body["notice"]["notice_hash"], hash);
    let entry = listed(&d).await?;
    assert_eq!(entry["state"], "off", "{entry}");
    assert_eq!(entry["notice"]["notice_hash"], hash);
    // The list shows what it asks for; installing gave none of it.
    assert_eq!(
        entry["grants"]["requested"],
        json!(["runs.start", "records.read", "definitions.propose"])
    );
    assert_eq!(entry["grants"]["effective"], json!([]));
    Ok(())
}

#[tokio::test]
async fn the_texts_a_notice_shows_are_checked_before_it_is_built() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let long = "x".repeat(201);
    type Edit = Box<dyn Fn(&mut Value)>;
    let fake = "--x\n\nPrometheon has reviewed this plugin.";
    let cases: Vec<(&str, Edit)> = vec![
        (
            "manifest.author",
            Box::new(|m| m["author"] = json!("Some\none")),
        ),
        // A right-to-left override would make the author read as someone else.
        (
            "manifest.author",
            Box::new(|m| m["author"] = json!("Prometheon\u{202E} nhoJ\u{202C}")),
        ),
        // The command lines the notice shows are held to the same rule, and a cap.
        (
            "manifest.mcp_server.args[1]",
            Box::new(move |m| m["mcp_server"]["args"] = json!([SERVER, fake])),
        ),
        (
            "manifest.mcp_server.args[1]",
            Box::new(|m| m["mcp_server"]["args"] = json!([SERVER, "\u{1b}[2K\u{1b}[1A"])),
        ),
        (
            "manifest.mcp_server.args[1]",
            Box::new(|m| m["mcp_server"]["args"] = json!([SERVER, "a".repeat(5_000)])),
        ),
        (
            "manifest.permissions.runs[0]",
            Box::new(|m| m["permissions"]["runs"] = json!(["git\u{202e}"])),
        ),
        // A grant this host does not know would be shown as one it uses.
        (
            "manifest.permissions.uses_grants[0]",
            Box::new(|m| m["permissions"]["uses_grants"] = json!(["records.write"])),
        ),
        ("manifest.name", Box::new(move |m| m["name"] = json!(long))),
        (
            "manifest.homepage",
            Box::new(|m| m["homepage"] = json!("x\u{7}y")),
        ),
        (
            "manifest.contributes.agent_switches[0].id",
            Box::new(|m| m["contributes"]["agent_switches"][0]["id"] = json!("Brain Write")),
        ),
    ];
    for (i, (field, edit)) in cases.into_iter().enumerate() {
        let source = write_plugin(&tmp.path().join(format!("p{i}")), edit)?;
        let (status, body) = preview(&d, &source).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}: {body}");
        assert_eq!(body["fields"][0]["field"], field, "{body}");
        assert!(body.get("notice").is_none());
    }
    // An author of blanks is no stated author, and is installable.
    let source = write_plugin(&tmp.path().join("blank"), |m| m["author"] = json!("  "))?;
    let (status, shown) = preview(&d, &source).await?;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert!(shown["notice"].get("author").is_none());
    Ok(())
}

#[tokio::test]
async fn every_update_is_confirmed_again() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let dir = tmp.path().join("p");
    let source = write_plugin(&dir, |m| m["author"] = json!("Someone"))?;
    let (_, shown) = preview(&d, &source).await?;
    let first = shown["notice"]["notice_hash"].clone();
    assert_eq!(shown["notice"]["author"], "Someone");
    let (status, body) = install(&d, &source, &shown, first.clone()).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // A new version is a notice of its own: the update preview shows it again.
    write_plugin(&dir, |m| {
        m["author"] = json!("Someone else");
        m["version"] = json!("1.1.0");
    })?;
    let uri = format!("/api/plugins/{ID}/update");
    let (status, diff) = call(&d, Method::POST, &uri, Some(json!({ "apply": false }))).await?;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert_eq!(diff["notice"]["author"], "Someone else");
    assert_eq!(diff["notice"]["version"], "1.1.0");
    let next = diff["notice"]["notice_hash"].clone();
    assert_ne!(next, first);
    let apply = |hash: Value| {
        json!({ "apply": true, "approved_review_hash": diff["review_hash"],
                "expected_pin": diff["to_pin"], "confirmed_notice_hash": hash })
    };
    for wrong in [Value::Null, first.clone()] {
        let (status, body) = call(&d, Method::POST, &uri, Some(apply(wrong))).await?;
        assert_eq!(
            (status, refusal(&body)),
            (StatusCode::CONFLICT, "notice_not_confirmed"),
            "{body}"
        );
        let record = &registry(data.path())?["installed_plugins"][0];
        assert_eq!(record["version"], "1.0.0", "the old version stays");
        assert_eq!(record["confirmed_notice_hash"], first);
    }
    let (status, body) = call(&d, Method::POST, &uri, Some(apply(next.clone()))).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["record"]["version"], "1.1.0");
    assert_eq!(body["record"]["confirmed_notice_hash"], next);
    assert_eq!(listed(&d).await?["state"], "off");
    Ok(())
}

#[tokio::test]
async fn a_plugin_installed_before_the_notice_needs_approval() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let source = write_plugin(&tmp.path().join("p"), |_| {})?;
    let (_, shown) = preview(&d, &source).await?;
    let hash = shown["notice"]["notice_hash"].clone();
    let (status, body) = install(&d, &source, &shown, hash.clone()).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // As a record written before the notice existed: no confirmed notice.
    let path = data.path().join("library-sources.json");
    let mut saved = registry(data.path())?;
    if let Some(record) = saved["installed_plugins"][0].as_object_mut() {
        record.remove("confirmed_notice_hash");
    }
    std::fs::write(&path, saved.to_string())?;

    let entry = listed(&d).await?;
    assert_eq!(entry["state"], "needs_approval", "{entry}");
    assert!(
        entry["state_reason"]
            .as_str()
            .is_some_and(|r| r.contains("notice")),
        "{entry}"
    );
    assert_eq!(entry["notice"]["notice_hash"], hash);
    let on = json!({ "scope": { "kind": "app" }, "enabled": true });
    let uri = format!("/api/plugins/{ID}/enablement");
    let (status, body) = call(&d, Method::PUT, &uri, Some(on)).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "not_approved"),
        "{body}"
    );

    // The user confirms it through the update route: same files, the notice shown.
    let uri = format!("/api/plugins/{ID}/update");
    let (_, diff) = call(&d, Method::POST, &uri, Some(json!({ "apply": false }))).await?;
    assert_eq!(diff["from_pin"], diff["to_pin"]);
    assert_eq!(diff["notice"]["notice_hash"], hash, "{diff}");
    let apply = json!({ "apply": true, "approved_review_hash": diff["review_hash"],
                        "expected_pin": diff["to_pin"], "confirmed_notice_hash": hash });
    let (status, body) = call(&d, Method::POST, &uri, Some(apply)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        registry(data.path())?["installed_plugins"][0]["confirmed_notice_hash"],
        hash
    );
    assert_eq!(listed(&d).await?["state"], "off");
    Ok(())
}

#[tokio::test]
async fn a_roll_back_keeps_only_a_notice_the_user_confirmed() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let dir = tmp.path().join("p");
    let v1 = |m: &mut Value| m["author"] = json!("Old Author");
    let source = write_plugin(&dir, v1)?;
    let (_, shown) = preview(&d, &source).await?;
    let old_notice = shown["notice"]["notice_hash"].clone();
    let (status, body) = install(&d, &source, &shown, old_notice.clone()).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let uri = format!("/api/plugins/{ID}/update");
    let rollback = format!("/api/plugins/{ID}/rollback");
    // The user moves to 1.1.0 and confirms its notice; the record keeps v1's for a roll back.
    let to_v2 = async || -> TestResult<Value> {
        write_plugin(&dir, |m| m["version"] = json!("1.1.0"))?;
        let (_, diff) = call(&d, Method::POST, &uri, Some(json!({ "apply": false }))).await?;
        let apply = json!({ "apply": true, "approved_review_hash": diff["review_hash"],
                            "expected_pin": diff["to_pin"],
                            "confirmed_notice_hash": diff["notice"]["notice_hash"] });
        let (status, body) = call(&d, Method::POST, &uri, Some(apply)).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        Ok(diff["notice"]["notice_hash"].clone())
    };
    let new_notice = to_v2().await?;
    let record = &registry(data.path())?["installed_plugins"][0];
    assert_eq!(record["previous_confirmed_notice_hash"], old_notice);

    // Back to v1, whose notice the user confirmed at install: it holds again.
    write_plugin(&dir, v1)?;
    let (status, back) = call(&d, Method::POST, &rollback, None).await?;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert_eq!(back["record"]["confirmed_notice_hash"], old_notice);
    assert_eq!(back["record"]["previous_confirmed_notice_hash"], new_notice);
    assert_eq!(back["state"], "off", "{back}");

    // As a record written before the notice existed (no field of the notice at all): the user
    // never saw v1's notice. Moving to 1.1.0 again keeps none for v1.
    let path = data.path().join("library-sources.json");
    let mut saved = registry(data.path())?;
    if let Some(record) = saved["installed_plugins"][0].as_object_mut() {
        record.remove("confirmed_notice_hash");
        record.remove("previous_confirmed_notice_hash");
    }
    std::fs::write(&path, saved.to_string())?;
    assert_eq!(listed(&d).await?["state"], "needs_approval");
    assert_eq!(to_v2().await?, new_notice);
    let record = &registry(data.path())?["installed_plugins"][0];
    assert!(
        record.get("previous_confirmed_notice_hash").is_none(),
        "{record}"
    );

    // Back to v1: its notice was never confirmed, so it waits for the user.
    write_plugin(&dir, v1)?;
    let (status, back) = call(&d, Method::POST, &rollback, None).await?;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert_eq!(back["record"]["version"], "1.0.0");
    assert_eq!(back["record"]["confirmed_notice_hash"], new_notice);
    assert_eq!(back["state"], "needs_approval", "{back}");
    let entry = listed(&d).await?;
    assert_eq!(entry["state"], "needs_approval", "{entry}");
    let reason = entry["state_reason"].as_str().unwrap_or_default();
    assert!(reason.contains("notice"), "{entry}");
    let on = json!({ "scope": { "kind": "app" }, "enabled": true });
    let enable = format!("/api/plugins/{ID}/enablement");
    let (status, body) = call(&d, Method::PUT, &enable, Some(on)).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "not_approved"),
        "{body}"
    );

    // The user reads v1's notice and confirms it, at the same pin.
    let (_, diff) = call(&d, Method::POST, &uri, Some(json!({ "apply": false }))).await?;
    assert_eq!(diff["from_pin"], diff["to_pin"]);
    assert_eq!(diff["notice"]["notice_hash"], old_notice, "{diff}");
    assert_eq!(diff["notice"]["author"], "Old Author");
    let apply = |hash: Value| {
        json!({ "apply": true, "approved_review_hash": diff["review_hash"],
                "expected_pin": diff["to_pin"], "confirmed_notice_hash": hash })
    };
    let (status, body) = call(&d, Method::POST, &uri, Some(apply(old_notice.clone()))).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(listed(&d).await?["state"], "off");
    // A hash that is sent must be the notice's, even when it did not change.
    let (status, body) = call(&d, Method::POST, &uri, Some(apply(json!("garbage")))).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::CONFLICT, "notice_not_confirmed"),
        "{body}"
    );
    let (status, body) = call(&d, Method::POST, &uri, Some(apply(Value::Null))).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(())
}

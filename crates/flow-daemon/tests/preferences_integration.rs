#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET /api/settings/effective` and the preference checks of both write paths, with a fake
//! detector only: no CLI is ever started.

mod support;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection, HarnessId, LoginState, Project};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
/// Installed CLIs, uri, default CLI status, effective CLI and the source of the default CLI.
type Case<'a> = (
    &'a [&'static str],
    &'a str,
    &'a str,
    Option<&'a str>,
    &'a str,
);

/// Reports the CLIs the test names as installed; read again on every refresh.
struct FakeDetector(Arc<Mutex<Vec<&'static str>>>);

#[async_trait]
impl CliProviderDetector for FakeDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let installed = self.0.lock().map_or_default(|ids| ids.clone());
        installed
            .into_iter()
            .map(|id| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: true,
                version: Some("1.0.0-test".to_owned()),
                resolved_path: None,
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    if body.is_some() {
        req = req.header(header::CONTENT_TYPE, "application/json");
    }
    let payload = body.map_or_default(|v| v.to_string());
    let resp = daemon
        .router()
        .oneshot(req.body(Body::from(payload))?)
        .await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await?;
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status, value))
}

fn refused_field(body: &Value) -> Option<&str> {
    body.pointer("/fields/0/field").and_then(Value::as_str)
}

#[tokio::test]
async fn effective_preferences_and_refused_writes() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws = tmp.path().join("ws");
    tokio::fs::create_dir_all(&ws).await?;
    let installed = Arc::new(Mutex::new(vec!["ClaudeCode", "Codex"]));
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(FakeDetector(Arc::clone(&installed))),
    )
    .await?;

    let (status, _) = send(
        &daemon,
        Method::PUT,
        "/api/settings",
        Some(json!({ "default_cli": { "harness_id": "ClaudeCode" } })),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let (status, project) = send(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "P", "description": "", "root_path": ws })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let project: Project = serde_json::from_value(project)?;
    let project_settings = json!({ "preferences": { "default_cli": { "harness_id": "Codex" } } });
    let project_uri = format!("/api/projects/{}", project.id);
    let (status, _) = send(
        &daemon,
        Method::PATCH,
        &project_uri,
        Some(json!({ "settings": project_settings })),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);

    let settings_file = data_dir.join("settings.json");
    let before = tokio::fs::read(&settings_file).await?;
    let with_project = format!("/api/settings/effective?project_id={}", project.id);
    let cases: [Case<'_>; 4] = [
        (
            &["ClaudeCode", "Codex"],
            "/api/settings/effective",
            "ready",
            Some("ClaudeCode"),
            "user",
        ),
        (
            &["ClaudeCode", "Codex"],
            &with_project,
            "ready",
            Some("Codex"),
            "project",
        ),
        (
            &["Codex"],
            "/api/settings/effective",
            "not_installed",
            Some("Codex"),
            "user",
        ),
        (
            &[],
            "/api/settings/effective",
            "none_installed",
            None,
            "user",
        ),
    ];
    for (ids, uri, cli_status, effective, source) in cases {
        if let Ok(mut current) = installed.lock() {
            *current = ids.to_vec();
        }
        let (status, _) = send(&daemon, Method::POST, "/api/harnesses/refresh", None).await?;
        assert_eq!(status, StatusCode::OK);
        let (status, body) = send(&daemon, Method::GET, uri, None).await?;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        assert_eq!(
            body.pointer("/default_cli/status"),
            Some(&json!(cli_status)),
            "{uri} {ids:?}"
        );
        assert_eq!(
            body.pointer("/default_cli/effective/harness_id")
                .and_then(Value::as_str),
            effective,
            "{uri} {ids:?}"
        );
        assert_eq!(body.pointer("/default_cli/source"), Some(&json!(source)));
        assert_eq!(body.pointer("/sources/default_cli"), Some(&json!(source)));
        assert_eq!(
            body.pointer("/sources/appearance.theme"),
            Some(&json!("app_default"))
        );
        assert_eq!(
            body.pointer("/settings/appearance/theme"),
            Some(&json!("light"))
        );
    }
    assert_eq!(tokio::fs::read(&settings_file).await?, before);

    let (status, _) = send(
        &daemon,
        Method::GET,
        "/api/settings/effective?project_id=nope",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A refused write names the field and changes neither the file nor the store.
    let unknown_cli = json!({ "default_cli": { "harness_id": "NoSuchCli" } });
    for method in [Method::PUT, Method::PATCH] {
        let (status, body) =
            send(&daemon, method, "/api/settings", Some(unknown_cli.clone())).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(refused_field(&body), Some("default_cli.harness_id"));
        assert_eq!(tokio::fs::read(&settings_file).await?, before);
    }
    let (status, body) = send(
        &daemon,
        Method::PATCH,
        &project_uri,
        Some(json!({ "settings": { "preferences": unknown_cli } })),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        refused_field(&body),
        Some("preferences.default_cli.harness_id")
    );
    let (_, stored) = send(&daemon, Method::GET, &project_uri, None).await?;
    assert_eq!(stored.get("settings"), Some(&project_settings));

    // A stored CLI the registry no longer has never refuses a patch of another key (D-065).
    let stale = json!({ "default_cli": { "harness_id": "RemovedCli" } });
    tokio::fs::write(&settings_file, stale.to_string()).await?;
    let cases = [
        (json!({ "start_page": "flows" }), StatusCode::OK),
        (unknown_cli.clone(), StatusCode::UNPROCESSABLE_ENTITY),
    ];
    for (patch, expected) in cases {
        let (status, body) = send(&daemon, Method::PATCH, "/api/settings", Some(patch)).await?;
        assert_eq!(status, expected, "{body}");
        if expected == StatusCode::UNPROCESSABLE_ENTITY {
            assert_eq!(refused_field(&body), Some("default_cli.harness_id"));
        }
    }

    // The same rule on the project write path: a stored CLI the registry no longer has never
    // refuses a write that leaves it as it was; a new unknown CLI still names the field.
    let stale_project = json!({ "preferences": stale });
    let store = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        ws.join(".prometheon").join("store.db").display()
    ))
    .await?;
    sqlx::query("UPDATE workspace_project SET settings_json = ?1 WHERE singleton = 1")
        .bind(stale_project.to_string())
        .execute(&store)
        .await?;
    store.close().await;
    let cases = [
        (
            json!({ "preferences": stale, "tidy_up": true }),
            StatusCode::OK,
        ),
        (
            json!({ "preferences": unknown_cli, "tidy_up": true }),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ];
    for (settings, expected) in cases {
        let (status, body) = send(
            &daemon,
            Method::PATCH,
            &project_uri,
            Some(json!({ "settings": settings })),
        )
        .await?;
        assert_eq!(status, expected, "{body}");
        if expected == StatusCode::UNPROCESSABLE_ENTITY {
            assert_eq!(
                refused_field(&body),
                Some("preferences.default_cli.harness_id")
            );
        }
    }
    let (_, stored) = send(&daemon, Method::GET, &project_uri, None).await?;
    assert_eq!(stored.pointer("/settings/tidy_up"), Some(&json!(true)));
    assert_eq!(
        stored.pointer("/settings/preferences/default_cli/harness_id"),
        Some(&json!("RemovedCli"))
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn setup_completed_persists_across_patch_settings_and_restart() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let config = || {
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        })
    };

    let daemon = start_daemon_with_detector(
        config(),
        Arc::new(FakeDetector(Arc::new(Mutex::new(Vec::new())))),
    )
    .await?;

    // Unset by default in both stored and effective preferences.
    let (status, initial) = send(&daemon, Method::GET, "/api/settings", None).await?;
    assert_eq!(status, StatusCode::OK, "{initial}");
    assert!(initial.get("setup_completed").is_none());

    // Invalid type is refused with 422 naming `setup_completed`.
    let (status, bad) = send(
        &daemon,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "setup_completed": "yes" })),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(refused_field(&bad), Some("setup_completed"));

    // PATCH { "setup_completed": true } persists cleanly.
    let (status, patched) = send(
        &daemon,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "setup_completed": true })),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched.get("setup_completed"), Some(&json!(true)));

    let (status, fetched) = send(&daemon, Method::GET, "/api/settings", None).await?;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched.get("setup_completed"), Some(&json!(true)));

    let (status, eff) = send(&daemon, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(status, StatusCode::OK, "{eff}");
    assert_eq!(eff.pointer("/settings/setup_completed"), Some(&json!(true)));
    assert_eq!(
        eff.pointer("/sources/setup_completed"),
        Some(&json!("user"))
    );

    daemon.shutdown().await;

    // Persists across daemon restart.
    let restarted = start_daemon_with_detector(
        config(),
        Arc::new(FakeDetector(Arc::new(Mutex::new(Vec::new())))),
    )
    .await?;
    let (status, after_restart) = send(&restarted, Method::GET, "/api/settings", None).await?;
    assert_eq!(status, StatusCode::OK, "{after_restart}");
    assert_eq!(after_restart.get("setup_completed"), Some(&json!(true)));

    // Sending null clears the setting cleanly.
    let (status, cleared) = send(
        &restarted,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "setup_completed": null })),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert!(cleared.get("setup_completed").is_none());

    restarted.shutdown().await;
    Ok(())
}

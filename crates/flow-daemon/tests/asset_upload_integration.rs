#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! SHELL-01: the daemon's version and clock on `GET /api/health`, picture uploads into a
//! project's workspace CAS (`POST /api/assets`), how they are served back, and an agent's
//! `avatar_cas_hash` checked against the CAS on `PUT /api/agents/{id}`.

mod support;

use std::{path::Path, sync::Arc};

use async_trait::async_trait;

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AssetHandle, CliProviderDetector, HarnessDetection, HarnessId, LoginState, WorkspacePaths,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0\x00\x10JFIF";
const WEBP: &[u8] = b"RIFF\x10\x00\x00\x00WEBPVP8 ";
const SVG: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>1</script></svg>";

struct ClaudeInstalled;

#[async_trait]
impl CliProviderDetector for ClaudeInstalled {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("1.0.0-test".to_owned()),
            resolved_path: Some("/usr/bin/claude".into()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn boot(data_dir: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(config, Arc::new(ClaudeInstalled)).await?)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Vec<u8>,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))?;
    let resp = d.router().oneshot(req).await?;
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = to_bytes(resp.into_body(), 32 * 1024 * 1024).await?.to_vec();
    Ok((status, headers, bytes))
}

async fn send_json(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: &Value,
) -> TestResult<(StatusCode, Value)> {
    let (status, _, bytes) = send(d, method, uri, serde_json::to_vec(body)?).await?;
    Ok((status, serde_json::from_slice(&bytes)?))
}

fn agent_body(project_id: &Value, avatar: &Value) -> Value {
    json!({ "project_id": project_id, "name": "Painter", "role": "Paints", "avatar_cas_hash": avatar,
        "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
            "system_prompt": "", "main_prompt": "Paint.",
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] } },
        "output_contract": { "kind": "any" },
        "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": null } })
}

#[tokio::test]
async fn health_names_the_daemon_version_and_its_clock() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data")).await?;
    let (status, health) = send_json(&d, Method::GET, "/api/health", &Value::Null).await?;
    d.shutdown().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["status"], "ok");
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        health["server_time_utc_ms"]
            .as_i64()
            .is_some_and(|ms| ms > 0),
        "{health}"
    );
    Ok(())
}

#[tokio::test]
async fn pictures_upload_into_the_workspace_cas_and_only_a_project_agent_names_one() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path().join("project");
    std::fs::create_dir_all(&root)?;
    let data_dir = tmp.path().join("data");
    let d = boot(&data_dir).await?;
    let project = json!({ "name": "Pics", "description": "", "root_path": root });
    let (status, project) = send_json(&d, Method::POST, "/api/projects", &project).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let upload = format!(
        "/api/assets?project_id={}",
        project["id"].as_str().unwrap_or_default()
    );

    // PNG, JPEG and WebP are stored in the workspace CAS and served back sandboxed.
    let mut png_hash = String::new();
    for (bytes, mime) in [
        (PNG, "image/png"),
        (JPEG, "image/jpeg"),
        (WEBP, "image/webp"),
    ] {
        let (status, _, body) = send(&d, Method::POST, &upload, bytes.to_vec()).await?;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&body)
        );
        let handle: AssetHandle = serde_json::from_slice(&body)?;
        assert_eq!(handle.mime, mime);
        assert!(
            WorkspacePaths::of(&root).assets.is_dir(),
            "the blob lives in the workspace"
        );
        let (status, headers, served) = send(
            &d,
            Method::GET,
            &format!("/api/assets/{}", handle.hash),
            Vec::new(),
        )
        .await?;
        assert_eq!((status, served.as_slice()), (StatusCode::OK, bytes));
        let header_of = |name| headers.get(name).and_then(|v| v.to_str().ok());
        assert_eq!(header_of(header::CONTENT_SECURITY_POLICY), Some("sandbox"));
        assert_eq!(header_of(header::X_CONTENT_TYPE_OPTIONS), Some("nosniff"));
        assert_eq!(header_of(header::CONTENT_TYPE), Some(mime));
        if mime == "image/png" {
            png_hash = handle.hash.to_string();
        }
    }
    assert!(
        !data_dir.join("assets").exists(),
        "nothing is written to the app's data folder"
    );

    // SVG and unknown bytes are refused by what they are; a picture over the cap by its size.
    for bytes in [SVG.to_vec(), b"hello".to_vec()] {
        let (status, _, body) = send(&d, Method::POST, &upload, bytes).await?;
        let body: Value = serde_json::from_slice(&body)?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["fields"][0]["code"], "unsupported_picture");
    }
    let mut big = PNG.to_vec();
    big.resize(10 * 1024 * 1024 + 1, 0);
    let (status, _, body) = send(&d, Method::POST, &upload, big).await?;
    let body: Value = serde_json::from_slice(&body)?;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["fields"][0]["code"], "payload_too_large");

    // A request without a project answers the JSON error shape; a direction mark leaves the name.
    let (status, _, body) = send(&d, Method::POST, "/api/assets", PNG.to_vec()).await?;
    let body: Value = serde_json::from_slice(&body)?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["fields"][0]["field"], "project_id", "{body}");
    let named = format!("{upload}&name=%E2%80%AEgnp%E2%81%A6.exe");
    let (status, _, body) = send(&d, Method::POST, &named, [PNG, b"bidi"].concat()).await?;
    assert_eq!(status, StatusCode::CREATED);
    let handle: AssetHandle = serde_json::from_slice(&body)?;
    assert_eq!(handle.filename, "gnp.exe");

    // A picture stored only in another project, for the checks below.
    let other_root = tmp.path().join("other");
    std::fs::create_dir_all(&other_root)?;
    let other = json!({ "name": "Other", "description": "", "root_path": other_root });
    let (_, other) = send_json(&d, Method::POST, "/api/projects", &other).await?;
    let other_upload = format!(
        "/api/assets?project_id={}",
        other["id"].as_str().unwrap_or_default()
    );
    let (status, _, body) =
        send(&d, Method::POST, &other_upload, [JPEG, b"other"].concat()).await?;
    assert_eq!(status, StatusCode::CREATED);
    let elsewhere = json!(
        serde_json::from_slice::<AssetHandle>(&body)?
            .hash
            .to_string()
    );

    // Create and PUT keep an avatar address only for a picture stored in the agent's own
    // project; a global agent never takes one.
    let code_of = |v: &Value| {
        (
            v["fields"][0]["field"].clone(),
            v["fields"][0]["code"].clone(),
        )
    };
    let not_stored = (json!("avatar_cas_hash"), json!("avatar_not_stored"));
    let global = (json!("avatar_cas_hash"), json!("avatar_global_agent"));
    let missing = json!("0".repeat(64));
    let stored = json!(png_hash);
    let scope = project["id"].clone();
    let (status, refused) = send_json(
        &d,
        Method::POST,
        "/api/agents",
        &agent_body(&scope, &missing),
    )
    .await?;
    assert_eq!(
        (status, code_of(&refused)),
        (StatusCode::UNPROCESSABLE_ENTITY, not_stored.clone())
    );
    let (status, agent) = send_json(
        &d,
        Method::POST,
        "/api/agents",
        &agent_body(&scope, &Value::Null),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    let uri = format!("/api/agents/{}", agent["id"].as_str().unwrap_or_default());
    for wrong in [&missing, &elsewhere] {
        let (status, refused) =
            send_json(&d, Method::PUT, &uri, &agent_body(&scope, wrong)).await?;
        assert_eq!(
            (status, code_of(&refused)),
            (StatusCode::UNPROCESSABLE_ENTITY, not_stored.clone())
        );
    }
    let (status, saved) = send_json(&d, Method::PUT, &uri, &agent_body(&scope, &stored)).await?;
    assert_eq!(
        (status, &saved["avatar_cas_hash"]),
        (StatusCode::OK, &stored),
        "{saved}"
    );
    let (_, read) = send_json(&d, Method::GET, &uri, &Value::Null).await?;
    assert_eq!(read["avatar_cas_hash"], stored);

    let (status, refused) = send_json(
        &d,
        Method::POST,
        "/api/agents",
        &agent_body(&Value::Null, &stored),
    )
    .await?;
    assert_eq!(
        (status, code_of(&refused)),
        (StatusCode::UNPROCESSABLE_ENTITY, global.clone())
    );
    let (status, agent) = send_json(
        &d,
        Method::POST,
        "/api/agents",
        &agent_body(&Value::Null, &Value::Null),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    let uri = format!("/api/agents/{}", agent["id"].as_str().unwrap_or_default());
    let (status, refused) =
        send_json(&d, Method::PUT, &uri, &agent_body(&Value::Null, &stored)).await?;
    assert_eq!(
        (status, code_of(&refused)),
        (StatusCode::UNPROCESSABLE_ENTITY, global)
    );
    d.shutdown().await;
    Ok(())
}

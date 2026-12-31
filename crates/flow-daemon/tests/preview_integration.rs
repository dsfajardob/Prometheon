#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{path::Path, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ApiErrorEnvelope, ApiErrorResponse, LinkedFolder, PreviewInstance, PreviewLogResponse,
    PreviewMode, PreviewStatus, Project, Session,
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use flow_engine::PREVIEW_IDLE_TIMEOUT_MS;
use serde::de::DeserializeOwned;
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn send_with_origin(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    origin: &str,
    body: Option<serde_json::Value>,
    extra_headers: &[(&str, &str)],
) -> TestResult<(StatusCode, Vec<u8>)> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, origin);
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req = match body {
        Some(val) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&val)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = daemon.router().oneshot(req).await?;
    Ok((
        resp.status(),
        to_bytes(resp.into_body(), 4 * 1024 * 1024).await?.to_vec(),
    ))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
    let origin = daemon.origin();
    let (status, bytes) = send_with_origin(daemon, method, uri, &origin, body, &[]).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).map_err(|err| {
            format!(
                "{uri} ({status}): {err}; body={}",
                String::from_utf8_lossy(&bytes)
            )
        })?,
    ))
}

async fn boot_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    let cfg = support::accepted(DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    Ok(support::start_daemon_without_clis(cfg).await?)
}

async fn create_project(daemon: &RunningDaemon, root: &Path) -> TestResult<Project> {
    let (st, proj): (_, Project) = send_json(
        daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Preview App", "description": "", "root_path": root })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    Ok(proj)
}

/// Listens on the preview's port in place of a dev server, then waits until the daemon has seen
/// it answer: a command preview is `starting` until then (R14).
async fn answer_on_port(
    daemon: &RunningDaemon,
    preview: &PreviewInstance,
) -> TestResult<std::net::TcpListener> {
    let port = preview.port.ok_or("missing loopback port")?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))?;
    let uri = format!("/api/previews/{}/logs", preview.id);
    for _ in 0..500 {
        let (_, resp): (_, PreviewLogResponse) = send_json(daemon, Method::GET, &uri, None).await?;
        if resp.preview.status == PreviewStatus::Running {
            return Ok(listener);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Err(format!("preview {} never answered on port {port}", preview.id).into())
}

#[tokio::test]
async fn preview_accept_warning_port_logs_open_and_origin_boundary() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, project_dir) = (tmp.path().join("data"), tmp.path().join("app"));
    tokio::fs::create_dir_all(&project_dir).await?;
    let daemon = boot_daemon(&data_dir).await?;
    let proj = create_project(&daemon, &project_dir).await?;
    let folder = &proj.linked_folders[0];

    let cmd = if cfg!(windows) {
        "echo READY PORT=%PORT% HOST=%HOST% & ping -n 30 127.0.0.1 >NUL"
    } else {
        "printf 'READY PORT=%s HOST=%s\\n' \"$PORT\" \"$HOST\"; sleep 30"
    };

    // HC2: secret-shaped preview command is refused with 422.
    let (sec_st, sec_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", folder.id),
        Some(json!({
            "path": folder.path, "label": folder.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "",
            "preview_command": "OPENAI_API_KEY=sk-proj-1234567890abcdefghijklmnop npm run dev"
        })),
    )
    .await?;
    assert_eq!(sec_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(sec_err.fields.iter().any(|f| f.code == "secret_detected"));

    // 1) Save unread command + pending proposal -> start rejected with 409.
    let (patch_st, updated): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", folder.id),
        Some(json!({
            "path": folder.path, "label": folder.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "",
            "preview_command": "echo old",
            "proposed_preview_command": cmd,
            "preview_path": "/dashboard"
        })),
    )
    .await?;
    assert_eq!(patch_st, StatusCode::OK);
    assert_eq!(updated.preview_command_read_at_utc_ms, None);

    let (prop_st, prop_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({ "folder_id": folder.id })),
    )
    .await?;
    assert_eq!(prop_st, StatusCode::CONFLICT);
    assert_eq!(prop_err.fields[0].code, "proposed_preview_command_pending");

    // Clear proposal only -> unread command still rejected with 409.
    let (patch2_st, _): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", folder.id),
        Some(json!({
            "path": folder.path, "label": folder.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "",
            "preview_command": cmd,
            "preview_path": "/dashboard"
        })),
    )
    .await?;
    assert_eq!(patch2_st, StatusCode::OK);

    let (unread_st, unread_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({ "folder_id": folder.id })),
    )
    .await?;
    assert_eq!(unread_st, StatusCode::CONFLICT);
    assert_eq!(unread_err.fields[0].code, "preview_command_unread");

    // Restore proposal and accept via POST /api/folders/{id}/preview/accept.
    let (patch3_st, _): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", folder.id),
        Some(json!({
            "path": folder.path, "label": folder.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "",
            "proposed_preview_command": cmd,
            "preview_path": "/dashboard"
        })),
    )
    .await?;
    assert_eq!(patch3_st, StatusCode::OK);

    let (acc_st, accepted): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/folders/{}/preview/accept", folder.id),
        None,
    )
    .await?;
    assert_eq!(acc_st, StatusCode::OK);
    assert_eq!(accepted.preview_command.as_deref(), Some(cmd));
    assert_eq!(accepted.proposed_preview_command, None);
    assert!(accepted.preview_command_read_at_utc_ms.is_some());
    assert_eq!(accepted.preview_first_start_warned_at_utc_ms, None);
    assert!(accepted.link_status.is_some());

    // Untrusted PUT with unchanged preview_command cannot spoof preview_first_start_warned_at_utc_ms.
    let (spoof_st, spoof_f): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", folder.id),
        Some(json!({
            "path": folder.path, "label": folder.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "",
            "preview_command": cmd, "preview_path": "/dashboard",
            "preview_first_start_warned_at_utc_ms": 999
        })),
    )
    .await?;
    assert_eq!(spoof_st, StatusCode::OK);
    assert_eq!(spoof_f.preview_first_start_warned_at_utc_ms, None);

    // 2) First-start warning required (409) until acknowledged.
    let (warn_st, warn_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({ "folder_id": folder.id })),
    )
    .await?;
    assert_eq!(warn_st, StatusCode::CONFLICT);
    assert_eq!(warn_err.fields[0].code, "first_start_warning_required");
    assert!(warn_err.detail.contains(cmd));

    // Acknowledge first-start warning -> starts command with injected $PORT.
    let (start_st, started): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({
            "folder_id": folder.id,
            "acknowledge_first_start_warning": true,
            "open_on_start": false
        })),
    )
    .await?;
    assert_eq!(start_st, StatusCode::CREATED);
    let port = started.port.ok_or("missing loopback port")?;
    assert_eq!(started.mode, PreviewMode::Command);
    assert_eq!(started.status, PreviewStatus::Starting);
    assert_eq!(started.url, format!("http://127.0.0.1:{port}/dashboard"));
    assert!(daemon.state().previews.opened_urls().is_empty());

    // Open is refused until the server answers on its port.
    let (early_st, early): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/previews/{}/open", started.id),
        None,
    )
    .await?;
    assert_eq!(early_st, StatusCode::CONFLICT);
    assert_eq!(early.fields[0].code, "preview_not_ready");

    // Poll GET /api/previews/{id}/logs (read-only: never bumps last_active_utc_ms).
    let mut saw_ready = false;
    for _ in 0..50 {
        let (log_st, log_resp): (_, PreviewLogResponse) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/previews/{}/logs", started.id),
            None,
        )
        .await?;
        assert_eq!(log_st, StatusCode::OK);
        assert_eq!(
            log_resp.preview.last_active_utc_ms,
            started.last_active_utc_ms
        );
        if log_resp.logs.contains(&format!("READY PORT={port}")) {
            saw_ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(saw_ready, "expected injected PORT={port} in preview logs");
    let _server = answer_on_port(&daemon, &started).await?;
    assert!(daemon.state().previews.opened_urls().is_empty());

    // POST /api/previews/{id}/open records browser URL and updates last_active_utc_ms.
    let (open_st, opened): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/previews/{}/open", started.id),
        None,
    )
    .await?;
    assert_eq!(open_st, StatusCode::OK);
    assert!(opened.last_active_utc_ms >= started.last_active_utc_ms);
    assert_eq!(
        daemon.state().previews.opened_urls(),
        vec![started.url.clone()]
    );

    // 5) E00 Origin boundary isolation: preview port origin is rejected for HTTP & WS.
    let preview_origin = format!("http://127.0.0.1:{port}");
    for (method, uri, body, headers) in [
        (
            Method::POST,
            "/api/previews/start",
            Some(json!({ "folder_id": folder.id })),
            Vec::new(),
        ),
        (Method::GET, "/api/sessions", None, Vec::new()),
        (
            Method::GET,
            "/api/runs/run_1/ws",
            None,
            vec![
                ("upgrade", "websocket"),
                ("connection", "Upgrade"),
                ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
                ("sec-websocket-version", "13"),
            ],
        ),
    ] {
        let (st, bytes) =
            send_with_origin(&daemon, method, uri, &preview_origin, body, &headers).await?;
        assert_eq!(st, StatusCode::FORBIDDEN, "expected 403 for {uri}");
        let err: ApiErrorResponse = serde_json::from_slice(&bytes)?;
        assert_eq!(err.code, "ORIGIN_FORBIDDEN");
    }

    // Stopping is idempotent and persisted warning timestamp lets next start skip warning.
    let (stop_st, stopped): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/previews/{}/stop", started.id),
        None,
    )
    .await?;
    assert_eq!(stop_st, StatusCode::OK);
    assert_eq!(stopped.status, PreviewStatus::Stopped);

    let (stop2_st, stopped2): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/previews/{}/stop", started.id),
        None,
    )
    .await?;
    assert_eq!(stop2_st, StatusCode::OK);
    assert_eq!(stopped2.status, PreviewStatus::Stopped);

    let (open_stopped_st, _): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/previews/{}/open", started.id),
        None,
    )
    .await?;
    assert_eq!(open_stopped_st, StatusCode::CONFLICT);

    // Persisted warning timestamp allows restarting without re-acknowledging; unchanged PUT keeps it.
    let (same_put_st, same_f): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", folder.id),
        Some(json!({
            "path": folder.path, "label": folder.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "updated desc",
            "preview_command": cmd, "preview_path": "/dashboard"
        })),
    )
    .await?;
    assert_eq!(same_put_st, StatusCode::OK);
    assert!(same_f.preview_command_read_at_utc_ms.is_some());
    assert!(same_f.preview_first_start_warned_at_utc_ms.is_some());

    let (restart_st, restarted): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({ "folder_id": folder.id, "open_on_start": false })),
    )
    .await?;
    assert_eq!(restart_st, StatusCode::CREATED);
    let (_, _): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/previews/{}/stop", restarted.id),
        None,
    )
    .await?;

    // Changing preview_command clears preview_first_start_warned_at_utc_ms and requires accept again.
    let (chg_st, chg_f): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", folder.id),
        Some(json!({
            "path": folder.path, "label": folder.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "",
            "preview_command": "echo changed && sleep 10"
        })),
    )
    .await?;
    assert_eq!(chg_st, StatusCode::OK);
    assert_eq!(chg_f.preview_command_read_at_utc_ms, None);
    assert_eq!(chg_f.preview_first_start_warned_at_utc_ms, None);

    let (acc_cur_st, acc_cur): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/folders/{}/preview/accept", folder.id),
        None,
    )
    .await?;
    assert_eq!(acc_cur_st, StatusCode::OK);
    assert!(acc_cur.preview_command_read_at_utc_ms.is_some());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn preview_caps_idle_sweep_and_shutdown_teardown() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, project_dir, folder2_dir, folder3_dir) = (
        tmp.path().join("data"),
        tmp.path().join("app1"),
        tmp.path().join("app2"),
        tmp.path().join("app3"),
    );
    for d in [&project_dir, &folder2_dir, &folder3_dir] {
        tokio::fs::create_dir_all(d).await?;
    }
    let pid_file = tmp.path().join("descendant.pid");
    let daemon = boot_daemon(&data_dir).await?;
    let proj = create_project(&daemon, &project_dir).await?;
    let f1 = &proj.linked_folders[0];

    let cmd = if cfg!(windows) {
        "ping -n 60 127.0.0.1 >NUL".to_owned()
    } else {
        format!("sleep 60 & echo $! > '{}' && wait", pid_file.display())
    };
    let simple_cmd = if cfg!(windows) {
        "ping -n 60 127.0.0.1 >NUL"
    } else {
        "sleep 60"
    };

    // Configure folder 1 with descendant-spawning command, and create folders 2 & 3.
    let (p1_st, _): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", f1.id),
        Some(json!({
            "path": f1.path, "label": f1.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "",
            "preview_command": cmd,
            "preview_command_read_at_utc_ms": 100
        })),
    )
    .await?;
    assert_eq!(p1_st, StatusCode::OK);

    let (f2_st, f2): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", proj.id),
        Some(json!({
            "path": folder2_dir, "label": "App2", "is_primary_output": false,
            "access": "ReadWrite", "description": "",
            "preview_command": simple_cmd,
            "preview_command_read_at_utc_ms": 100
        })),
    )
    .await?;
    assert_eq!(f2_st, StatusCode::CREATED);

    let (f3_st, f3): (_, LinkedFolder) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/folders", proj.id),
        Some(json!({
            "path": folder3_dir, "label": "App3", "is_primary_output": false,
            "access": "ReadWrite", "description": "",
            "preview_command": simple_cmd,
            "preview_command_read_at_utc_ms": 100
        })),
    )
    .await?;
    assert_eq!(f3_st, StatusCode::CREATED);

    let (_, ses): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": proj.id, "title": "Preview Cap Session",
            "brief": "b", "yolo_enabled": false, "turns": []
        })),
    )
    .await?;

    // Start 1st preview on folder 1 -> enforce 1-per-worktree cap.
    let (s1_st, p1): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({
            "folder_id": f1.id, "acknowledge_first_start_warning": true, "open_on_start": false
        })),
    )
    .await?;
    assert_eq!(s1_st, StatusCode::CREATED);

    let (dup_st, dup_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({
            "folder_id": f1.id, "acknowledge_first_start_warning": true, "open_on_start": false
        })),
    )
    .await?;
    assert_eq!(dup_st, StatusCode::CONFLICT);
    assert_eq!(dup_err.fields[0].code, "worktree_preview_cap_reached");

    // Start 2nd and 3rd previews -> enforce 3-total cap on 4th worktree.
    let (s2_st, p2): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({
            "folder_id": f2.id, "acknowledge_first_start_warning": true, "open_on_start": false
        })),
    )
    .await?;
    assert_eq!(s2_st, StatusCode::CREATED);

    let (s3_st, _p3): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({
            "folder_id": f3.id, "acknowledge_first_start_warning": true, "open_on_start": false
        })),
    )
    .await?;
    assert_eq!(s3_st, StatusCode::CREATED);

    let (cap_st, cap_err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({
            "folder_id": f1.id, "session_id": ses.id,
            "acknowledge_first_start_warning": true, "open_on_start": false
        })),
    )
    .await?;
    assert_eq!(cap_st, StatusCode::CONFLICT);
    assert_eq!(cap_err.fields[0].code, "total_preview_cap_reached");

    // Verify GET /api/previews lists all 3 active previews and filters cleanly.
    let (list_st, listed): (_, Vec<PreviewInstance>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/previews?folder_id={}", f2.id),
        None,
    )
    .await?;
    assert_eq!(list_st, StatusCode::OK);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, p2.id);

    // Wait for descendant PID file before testing idle sweep + shutdown teardown.
    #[cfg(unix)]
    let descendant_pid = {
        let mut found = None;
        for _ in 0..100 {
            if let Ok(raw) = tokio::fs::read_to_string(&pid_file).await
                && let Ok(pid) = raw.trim().parse::<u32>()
            {
                found = Some(pid);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let pid = found.ok_or("descendant pid file was not written")?;
        assert!(flow_harnesses::is_process_alive(pid));
        pid
    };

    // 30-minute idle sweep tears down p2 (keep p1 running by bumping p1 via /open first).
    let _server = answer_on_port(&daemon, &p1).await?;
    let (_, p1_refreshed): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/previews/{}/open", p1.id),
        None,
    )
    .await?;
    let swept = daemon
        .state()
        .previews
        .sweep_idle(p2.last_active_utc_ms + PREVIEW_IDLE_TIMEOUT_MS)
        .await;
    assert!(swept.contains(&p2.id));
    if p1_refreshed.last_active_utc_ms > p2.last_active_utc_ms {
        assert!(!swept.contains(&p1.id));
    }

    // Daemon shutdown terminates remaining active preview process trees including descendants.
    daemon.shutdown().await;

    #[cfg(unix)]
    {
        let mut dead = false;
        for _ in 0..50 {
            if !flow_harnesses::is_process_alive(descendant_pid) {
                dead = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            dead,
            "descendant preview pid {descendant_pid} survived daemon shutdown"
        );
    }
    Ok(())
}

#[tokio::test]
async fn static_preview_opens_folder_directly_without_http_server_and_blocks_escape() -> TestResult
{
    let tmp = TempDir::new()?;
    let (data_dir, site_dir, outside) = (
        tmp.path().join("data"),
        tmp.path().join("static-site"),
        tmp.path().join("outside.txt"),
    );
    tokio::fs::create_dir_all(&site_dir).await?;
    tokio::fs::write(site_dir.join("index.html"), "<h1>static</h1>").await?;
    tokio::fs::write(&outside, "outside").await?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, site_dir.join("escape.html"))?;

    let daemon = boot_daemon(&data_dir).await?;
    let proj = create_project(&daemon, &site_dir).await?;
    let folder = &proj.linked_folders[0];

    let (patch_st, _): (_, LinkedFolder) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/folders/{}", folder.id),
        Some(json!({
            "path": folder.path, "label": folder.label, "is_primary_output": true,
            "access": "ReadWrite", "description": "",
            "preview_path": "index.html"
        })),
    )
    .await?;
    assert_eq!(patch_st, StatusCode::OK);

    let (st, inst): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        "/api/previews/start",
        Some(json!({ "folder_id": folder.id })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(inst.mode, PreviewMode::StaticFiles);
    assert_eq!(inst.port, None);
    assert_eq!(inst.status, PreviewStatus::Stopped);
    let canonical = tokio::fs::canonicalize(site_dir.join("index.html")).await?;
    assert_eq!(inst.url, format!("file://{}", canonical.display()));
    assert_eq!(
        daemon.state().previews.opened_paths(),
        vec![canonical.clone()]
    );
    assert!(daemon.state().previews.opened_urls().is_empty());

    // Re-opening static preview re-validates path and calls open_path again.
    let (reopen_st, _): (_, PreviewInstance) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/previews/{}/open", inst.id),
        None,
    )
    .await?;
    assert_eq!(reopen_st, StatusCode::OK);
    assert_eq!(
        daemon.state().previews.opened_paths(),
        vec![canonical.clone(), canonical]
    );

    // Symlink escaping the worktree is rejected with 422 invalid_preview_path.
    #[cfg(unix)]
    {
        let (esc_patch_st, _): (_, LinkedFolder) = send_json(
            &daemon,
            Method::PUT,
            &format!("/api/folders/{}", folder.id),
            Some(json!({
                "path": folder.path, "label": folder.label, "is_primary_output": true,
                "access": "ReadWrite", "description": "",
                "preview_path": "escape.html"
            })),
        )
        .await?;
        assert_eq!(esc_patch_st, StatusCode::OK);

        let (esc_st, esc_err): (_, ApiErrorEnvelope) = send_json(
            &daemon,
            Method::POST,
            "/api/previews/start",
            Some(json!({ "folder_id": folder.id })),
        )
        .await?;
        assert_eq!(esc_st, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(esc_err.fields[0].code, "invalid_preview_path");
    }

    daemon.shutdown().await;
    Ok(())
}

/// Prefix of the variables the child process of the environment test is given.
#[cfg(unix)]
const PROBE: &str = "PREVIEWFIX_PROBE";

#[cfg(unix)]
fn probe(suffix: &str) -> String {
    format!("{PROBE}_{suffix}")
}

/// Runs `test` again in a child process with a known environment: a few names of this one and
/// the probe variables (a value made here, never printed).
#[cfg(unix)]
fn run_in_child(test: &str) -> TestResult {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let value = format!("v{}x{nanos}", std::process::id());
    let mut child = std::process::Command::new(std::env::current_exe()?);
    child
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env_clear()
        .stdin(std::process::Stdio::null());
    for kept in [
        "PATH",
        "HOME",
        "TMPDIR",
        "FLOW_PLUGINS_DIR",
        "FLOW_DEFINITIONS_DIR",
    ] {
        if let Some(kept_value) = std::env::var_os(kept) {
            child.env(kept, kept_value);
        }
    }
    for suffix in ["TOKEN", "PLAIN", "HELD"] {
        child.env(probe(suffix), &value);
    }
    let out = child.output()?;
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(!text.contains(&value), "the child's output held a value");
    let ran = out.status.success() && text.contains("test result: ok. 1 passed");
    assert!(ran, "{}", text.replace(&value, "<value>"));
    Ok(())
}

/// B4 review #1: a preview command starts from an empty environment and inherits only what the
/// project's `preview` rules pass (`EnvScope::Preview`): not a secret-named variable, not one the
/// preview rules hold back, but a plain one, even when the `check` rules hold that one back.
#[cfg(unix)]
#[tokio::test]
async fn a_preview_command_inherits_only_what_the_preview_rules_pass() -> TestResult {
    let test = "a_preview_command_inherits_only_what_the_preview_rules_pass";
    if std::env::var_os(probe("TOKEN")).is_none() {
        return run_in_child(test);
    }
    let (token, plain, held) = (probe("TOKEN"), probe("PLAIN"), probe("HELD"));
    let tmp = TempDir::new()?;
    let (data_dir, project_dir) = (tmp.path().join("data"), tmp.path().join("app"));
    tokio::fs::create_dir_all(&project_dir).await?;
    let daemon = boot_daemon(&data_dir).await?;
    let proj = create_project(&daemon, &project_dir).await?;
    let folder = &proj.linked_folders[0];
    let settings = flow_contracts::WorkspacePaths::of(&project_dir).settings_file;
    std::fs::create_dir_all(settings.parent().ok_or("no .prometheon")?)?;
    let rules = json!({ "environment": {
        "preview": { "hold_back": [held] }, "check": { "hold_back": [plain] } } });
    std::fs::write(&settings, rules.to_string())?;

    // The command prints the NAMES it sees, never a value.
    let cmd = "awk 'BEGIN { for (k in ENVIRON) print \"NAME=\" k }'; echo ENV-DONE; sleep 30";
    let folder_uri = format!("/api/folders/{}", folder.id);
    let body = json!({ "path": folder.path, "label": folder.label, "is_primary_output": true,
        "access": "ReadWrite", "description": "", "proposed_preview_command": cmd });
    let (st, _): (_, LinkedFolder) =
        send_json(&daemon, Method::PUT, &folder_uri, Some(body)).await?;
    assert_eq!(st, StatusCode::OK);
    let accept = format!("{folder_uri}/preview/accept");
    let (st, _): (_, LinkedFolder) = send_json(&daemon, Method::POST, &accept, None).await?;
    assert_eq!(st, StatusCode::OK);
    let start = json!({ "folder_id": folder.id, "acknowledge_first_start_warning": true,
        "open_on_start": false });
    let (st, started): (_, PreviewInstance) =
        send_json(&daemon, Method::POST, "/api/previews/start", Some(start)).await?;
    assert_eq!(st, StatusCode::CREATED);

    let mut logs = String::new();
    for _ in 0..250 {
        let uri = format!("/api/previews/{}/logs", started.id);
        let (_, resp): (_, PreviewLogResponse) =
            send_json(&daemon, Method::GET, &uri, None).await?;
        logs = resp.logs;
        if logs.contains("ENV-DONE") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(logs.contains("ENV-DONE"), "the preview command did not run");
    let names: std::collections::BTreeSet<&str> = logs
        .lines()
        .filter_map(|l| l.strip_prefix("NAME="))
        .collect();
    for seen in [plain.as_str(), "PATH", "PORT", "HOST"] {
        assert!(names.contains(seen), "the preview did not see {seen}");
    }
    for unseen in [token.as_str(), held.as_str()] {
        assert!(!names.contains(unseen), "the preview saw {unseen}");
    }
    let stop = format!("/api/previews/{}/stop", started.id);
    let (st, _): (_, PreviewInstance) = send_json(&daemon, Method::POST, &stop, None).await?;
    assert_eq!(st, StatusCode::OK);
    daemon.shutdown().await;
    Ok(())
}

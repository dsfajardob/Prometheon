#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Integration tests for `/api/storage/*` routes, local origin boundary, active-run restore
//! conflict guard, and the opt-in 24-hour daily backup scheduler (BACKUP-03).

mod support;

use std::{
    path::Path,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    DAILY_BACKUP_INTERVAL_MS, DaemonSettingsFile, ProjectId, RestorePreview,
    StorageSettingsResponse, StorageUsageResponse, WorkspacePaths,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceDb, backup_routes::run_daily_backup_tick};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn cfg(data_dir: std::path::PathBuf) -> DaemonConfig {
    support::accepted(DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    })
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    origin: Option<&str>,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(o) = origin {
        b = b.header(header::ORIGIN, o);
    }
    let req = b.body(Body::from(body.map_or_default(|v| v.to_string())))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn seed_session(ws: &Path, sid: &str) -> TestResult {
    let db = WorkspaceDb::connect(&WorkspacePaths::of(ws).store_db).await?;
    let q = "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms) VALUES (?1, 'active', ?2, 10, 10)";
    sqlx::query(q)
        .bind(sid)
        .bind(json!({ "id": sid }).to_string())
        .execute(db.pool())
        .await?;
    db.pool().close().await;
    Ok(())
}

#[tokio::test]
async fn storage_routes_usage_backup_restore_and_origin_boundary() -> TestResult {
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws)?;
    let daemon = support::start_daemon_without_clis(cfg(tmp.path().join("data"))).await?;
    let app = daemon.origin();

    let (st, raw) = send(&daemon, Method::GET, "/api/storage/usage", Some(&app), None).await?;
    assert_eq!(st, StatusCode::OK);
    let empty: StorageUsageResponse = serde_json::from_value(raw)?;
    assert!(!empty.daily_backup.enabled && !WorkspacePaths::of(&ws).root.exists());

    for (m, uri, org) in [
        (
            Method::GET,
            "/api/storage/usage",
            Some("http://evil.example"),
        ),
        (
            Method::POST,
            "/api/storage/backup",
            Some("http://evil.example"),
        ),
        (Method::POST, "/api/storage/backup", None),
        (
            Method::POST,
            "/api/storage/restore/preview",
            Some("http://evil.example"),
        ),
        (Method::POST, "/api/storage/restore/preview", None),
        (
            Method::POST,
            "/api/storage/restore",
            Some("http://evil.example"),
        ),
        (Method::POST, "/api/storage/restore", None),
        (
            Method::PATCH,
            "/api/storage/settings",
            Some("http://evil.example"),
        ),
        (Method::PATCH, "/api/storage/settings", None),
    ] {
        let (code, _) = send(&daemon, m.clone(), uri, org, Some(json!({}))).await?;
        assert_eq!(code, StatusCode::FORBIDDEN, "{m} {uri} origin={org:?}");
    }

    let (st, proj) = send(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(&app),
        Some(json!({ "name": "Demo", "description": "", "root_path": ws })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let pid = proj["id"].as_str().ok_or("missing id")?.to_owned();
    let ws = tokio::fs::canonicalize(&ws).await?;
    let paths = WorkspacePaths::of(&ws);
    daemon.state().workspaces.evict(&ws).await;
    seed_session(&ws, "ses_v1").await?;
    std::fs::create_dir_all(&paths.documents)?;
    std::fs::write(paths.documents.join("spec.md"), "# v1\n")?;

    let (st, raw) = send(
        &daemon,
        Method::GET,
        &format!("/api/storage/usage?project_id={pid}"),
        Some(&app),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let usage: StorageUsageResponse = serde_json::from_value(raw)?;
    assert!(usage.total_bytes > 0 && usage.workspaces.len() == 1);
    assert_eq!(usage.workspaces[0].project_id, Some(ProjectId::new(&pid)));

    let (st, bkp) = send(
        &daemon,
        Method::POST,
        "/api/storage/backup",
        Some(&app),
        Some(json!({ "project_id": pid })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let archive_path = bkp["archive_path"].as_str().ok_or("missing archive_path")?;
    assert!(Path::new(archive_path).is_file() && bkp["manifest"]["counts"]["sessions"] == 1);

    daemon.state().workspaces.evict(&ws).await;
    seed_session(&ws, "ses_v2").await?;
    std::fs::remove_file(paths.documents.join("spec.md"))?;
    std::fs::write(paths.documents.join("stale.md"), "remove")?;

    let body = json!({ "project_id": pid, "archive_path": archive_path });
    let (st, raw) = send(
        &daemon,
        Method::POST,
        "/api/storage/restore/preview",
        Some(&app),
        Some(body.clone()),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let pv: RestorePreview = serde_json::from_value(raw)?;
    assert_eq!(
        (
            pv.replacements.replaced.sessions,
            pv.replacements.incoming.sessions
        ),
        (2, 1)
    );
    assert!(paths.documents.join("stale.md").exists());

    let (st, restored) = send(
        &daemon,
        Method::POST,
        "/api/storage/restore",
        Some(&app),
        Some(body),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(
        Path::new(
            restored["fallback_backup_path"]
                .as_str()
                .ok_or("missing fallback")?
        )
        .is_file()
    );
    assert_eq!(
        std::fs::read_to_string(paths.documents.join("spec.md"))?,
        "# v1\n"
    );
    assert!(!paths.documents.join("stale.md").exists());
    let rows: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions ORDER BY id")
        .fetch_all(daemon.state().workspaces.open(&ws).await?.db().pool())
        .await?;
    assert_eq!(rows, vec!["ses_v1".to_owned()]);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn daily_backup_scheduler_defaults_off_persists_and_runs_once_per_24h() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, ws) = (tmp.path().join("data"), tmp.path().join("ws"));
    std::fs::create_dir_all(&data_dir)?;
    std::fs::create_dir_all(&ws)?;
    std::fs::write(
        data_dir.join("settings.json"),
        r#"{"future_key":{"keep":1},"coordinator":{"agent_id":"agt_lead"}}"#,
    )?;
    let daemon = support::start_daemon_without_clis(cfg(data_dir.clone())).await?;
    let app = daemon.origin();
    let (st, _) = send(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(&app),
        Some(json!({ "name": "Daily", "description": "", "root_path": ws })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let ws = tokio::fs::canonicalize(&ws).await?;
    daemon.state().workspaces.evict(&ws).await;
    seed_session(&ws, "ses_daily").await?;

    let t0 = 1_750_000_000_000_i64;
    assert!(
        !run_daily_backup_tick(daemon.state(), t0)
            .await
            .map_err(|e| e.0.detail)?
            .ran
    );

    let (st, raw) = send(
        &daemon,
        Method::PATCH,
        "/api/storage/settings",
        Some(&app),
        Some(json!({ "daily_backup_enabled": true })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(
        serde_json::from_value::<StorageSettingsResponse>(raw)?
            .daily_backup
            .enabled
    );

    assert_eq!(
        send(
            &daemon,
            Method::PATCH,
            "/api/settings",
            Some(&app),
            Some(json!({ "keep_awake_while_running": true }))
        )
        .await?
        .0,
        StatusCode::OK
    );
    let on_disk: DaemonSettingsFile =
        serde_json::from_str(&std::fs::read_to_string(data_dir.join("settings.json"))?)?;
    assert!(on_disk.daily_backup.as_ref().is_some_and(|s| s.enabled));
    assert_eq!(on_disk.extra.get("future_key"), Some(&json!({"keep": 1})));
    // The coordinator settings belong to their own route: other settings writes carry them.
    let coordinator = on_disk
        .coordinator
        .as_ref()
        .and_then(|c| c.agent_id.as_ref());
    assert_eq!(
        coordinator.map(flow_contracts::AgentId::as_str),
        Some("agt_lead")
    );

    for (label, now, ran, cnt) in [
        ("initial_due", t0, true, 1_usize),
        ("before_24h", t0 + DAILY_BACKUP_INTERVAL_MS - 1, false, 0),
        ("at_24h", t0 + DAILY_BACKUP_INTERVAL_MS, true, 1),
    ] {
        let rep = run_daily_backup_tick(daemon.state(), now)
            .await
            .map_err(|e| e.0.detail)?;
        assert_eq!((rep.ran, rep.backed_up.len()), (ran, cnt), "{label}");
    }

    let (st, raw) = send(
        &daemon,
        Method::PATCH,
        "/api/storage/settings",
        Some(&app),
        Some(json!({ "daily_backup_enabled": false })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let disabled: StorageSettingsResponse = serde_json::from_value(raw)?;
    assert!(
        !disabled.daily_backup.enabled
            && disabled.daily_backup.last_backup_at_utc_ms == Some(t0 + DAILY_BACKUP_INTERVAL_MS)
    );
    assert!(
        !run_daily_backup_tick(daemon.state(), t0 + 3 * DAILY_BACKUP_INTERVAL_MS)
            .await
            .map_err(|e| e.0.detail)?
            .ran
    );
    daemon.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn restore_returns_409_conflict_while_run_is_actively_executing() -> TestResult {
    use async_trait::async_trait;
    use flow_contracts::{
        AgentProfile, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
        HarnessId, LoginState,
    };
    use flow_daemon::{
        agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
    };
    use flow_engine::TurnRoundFlowEngine;
    use std::{os::unix::fs::PermissionsExt, sync::Arc};

    struct FakeHermes(std::path::PathBuf);
    #[async_trait]
    impl CliProviderDetector for FakeHermes {
        async fn detect(&self) -> Vec<HarnessDetection> {
            vec![HarnessDetection {
                harness_id: HarnessId::new("Hermes"),
                installed: true,
                version: Some("1.0.0-fake".into()),
                resolved_path: Some(self.0.clone()),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            }]
        }
    }

    let tmp = TempDir::new()?;
    let (data_dir, ws, marker, cli) = (
        tmp.path().join("data"),
        tmp.path().join("ws"),
        tmp.path().join("started"),
        tmp.path().join("fake-hermes.sh"),
    );
    std::fs::create_dir_all(&ws)?;
    std::fs::write(
        &cli,
        format!("#!/bin/sh\ntouch '{}'\nsleep 30\n", marker.display()),
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;

    let daemon =
        start_daemon_with_detector(cfg(data_dir.clone()), Arc::new(FakeHermes(cli))).await?;
    let app = daemon.origin();
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_slow", "project_id": null, "name": "agt_slow", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Wait", "tools": {"read": true, "edit": false, "shell": false, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1
    }))?;
    persist_global_agent_profile_file_first(
        &daemon.state().db,
        &data_dir,
        &agent,
        daemon.state().harness_registry.as_ref(),
        false,
        None,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_bkp_conflict", "name": "wait", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "n_one", "label": "n_one", "agent_id": "agt_slow", "turn_id": "one", "parent_loop_id": null, "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e_one", "from_node": "start", "from_port": "out", "to_node": "n_one", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}]
    }))?;
    assert_eq!(
        send(
            &daemon,
            Method::POST,
            "/api/flows",
            Some(&app),
            Some(serde_json::to_value(
                TurnRoundFlowEngine.compile_config_to_graph(&flow)?
            )?)
        )
        .await?
        .0,
        StatusCode::CREATED
    );
    let (st, proj) = send(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(&app),
        Some(json!({ "name": "Live", "description": "", "root_path": ws })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let pid = proj["id"].as_str().ok_or("missing id")?.to_owned();
    let (st, bkp) = send(
        &daemon,
        Method::POST,
        "/api/storage/backup",
        Some(&app),
        Some(json!({ "project_id": pid })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let archive_path = bkp["archive_path"]
        .as_str()
        .ok_or("missing archive_path")?
        .to_owned();

    let (st, started) = send(
        &daemon,
        Method::POST,
        "/api/flows/flw_bkp_conflict/runs",
        Some(&app),
        Some(json!({ "workspace_root": ws })),
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED);
    let run_id = started["run_id"]
        .as_str()
        .ok_or("missing run_id")?
        .to_owned();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !marker.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(marker.exists(), "fake CLI did not start within 5s");

    let body = json!({ "project_id": pid, "archive_path": archive_path });
    let (st, err) = send(
        &daemon,
        Method::POST,
        "/api/storage/restore",
        Some(&app),
        Some(body.clone()),
    )
    .await?;
    assert_eq!(
        (st, err["fields"][0]["code"].as_str()),
        (StatusCode::CONFLICT, Some("active_runs_conflict"))
    );

    assert_eq!(
        send(
            &daemon,
            Method::POST,
            &format!("/api/runs/{run_id}/cancel"),
            Some(&app),
            Some(json!({}))
        )
        .await?
        .0,
        StatusCode::OK
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while daemon.state().run_manager.has_active_runs().await && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!daemon.state().run_manager.has_active_runs().await);
    assert_eq!(
        send(
            &daemon,
            Method::POST,
            "/api/storage/restore",
            Some(&app),
            Some(body)
        )
        .await?
        .0,
        StatusCode::OK
    );
    daemon.shutdown().await;
    Ok(())
}

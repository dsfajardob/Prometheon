#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The emergency stop over three sessions whose fake CLIs sleep in child processes:
//! `flow-daemon stop --agents` reaches the daemon of its data folder and every session is
//! paused for the emergency stop within five seconds, the children gone; the banner lists them
//! with triggers held back until they are turned on again.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentProfile, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session, SessionStatus, TurnStatus,
    session_runtime::{EmergencyStopReport, PauseReason, RecoveryBannerSummary},
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn call(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// `flow-daemon stop --agents --data-dir <dir>`: its exit status and what it printed.
async fn stop_cli(dir: &std::path::Path) -> TestResult<(bool, String)> {
    let dir = dir.to_path_buf();
    let out = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_flow-daemon"))
            .env_remove("FLOW_DATA_DIR")
            .args(["stop", "--agents"])
            .arg("--data-dir")
            .arg(dir)
            .output()
    })
    .await??;
    Ok((out.status.success(), String::from_utf8(out.stdout)?))
}

/// Saves the agent `agt_slow` of Hermes, the one-step flow `flw_stop` running it and a project
/// over `ws`, and returns the project.
async fn slow_flow(
    d: &RunningDaemon,
    data: &std::path::Path,
    ws: &std::path::Path,
) -> TestResult<Value> {
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_slow", "project_id": null, "name": "agt_slow", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 120, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_stop", "name": "stop", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "n_one", "label": "n_one", "agent_id": "agt_slow", "turn_id": "one", "parent_loop_id": null, "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e_one", "from_node": "start", "from_port": "out", "to_node": "n_one", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    call(d, Method::POST, "/api/flows", graph).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws});
    call(d, Method::POST, "/api/projects", project).await
}

#[tokio::test]
async fn stop_everything_pauses_three_sessions_and_kills_their_clis() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli = bin.path().join("hermes");
    let script = format!(
        "#!/bin/sh\nsleep 60 & echo $! >> '{}/pids'; wait\necho done\n",
        bin.path().display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    // A Git workspace: its runs work side by side (a folder without Git takes turns).
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    ] {
        let mut git = Command::new("git");
        git.env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        git.arg("-C").arg(ws.path()).args(args).status()?;
    }
    // No daemon runs over a fresh data folder: the command says so and fails.
    assert!(!stop_cli(data.path()).await?.0);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let project = slow_flow(&d, data.path(), ws.path()).await?;
    let mut sids = Vec::new();
    for title in ["a", "b", "c"] {
        let req = json!({"project_id": project["id"], "flow_id": "flw_stop", "title": title, "brief": "Goal",
            "yolo_enabled": false, "turns": [], "max_rounds": 1});
        let session: Session =
            serde_json::from_value(call(&d, Method::POST, "/api/sessions", req).await?)?;
        sids.push(session.id);
    }
    // A plain run of the same flow belongs to no session.
    let run = json!({"project_id": project["id"]});
    let run = call(&d, Method::POST, "/api/flows/flw_stop/runs", run).await?;
    let run_uri = format!("/api/runs/{}", run["run_id"].as_str().unwrap_or_default());
    let pids_file = bin.path().join("pids");
    let mut pids = Vec::new();
    for _ in 0..300 {
        let raw = std::fs::read_to_string(&pids_file).unwrap_or_default();
        pids = raw.lines().map(str::to_owned).collect();
        if pids.len() == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(pids.len(), 4, "four CLIs sleep at once");

    let started = Instant::now();
    let (ok, printed) = stop_cli(data.path()).await?;
    let elapsed = started.elapsed();
    assert!(ok, "flow-daemon stop failed");
    assert!(
        elapsed < Duration::from_secs(5),
        "the stop took {elapsed:?}"
    );
    let report: EmergencyStopReport = serde_json::from_str(&printed)?;
    let mut stopped = report.stopped_session_ids.clone();
    stopped.sort();
    let mut want = sids.clone();
    want.sort();
    // Three session runs and the plain run outside any session are cut.
    assert_eq!(
        (stopped, report.cut_run_count, report.triggers_suspended),
        (want, 4, true)
    );
    assert_eq!(report.unfinished_hooks, None);
    for pid in &pids {
        let alive = Command::new("kill")
            .args(["-0", pid])
            .stderr(std::process::Stdio::null())
            .status()?;
        assert!(!alive.success(), "the CLI's child {pid} outlived the stop");
    }
    let mut ended = Value::Null;
    for _ in 0..50 {
        ended = call(&d, Method::GET, &run_uri, Value::Null).await?["summary"]["status"].clone();
        if ended == "Cancelled" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(ended, "Cancelled", "the plain run ends cancelled");
    for sid in &sids {
        let session: Session = serde_json::from_value(
            call(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}"),
                Value::Null,
            )
            .await?,
        )?;
        let paused = (session.status, session.pause_reason);
        assert_eq!(
            paused,
            (SessionStatus::Paused, Some(PauseReason::EmergencyStop))
        );
    }
    let banner: RecoveryBannerSummary =
        serde_json::from_value(call(&d, Method::GET, "/api/recovery/banner", Value::Null).await?)?;
    assert_eq!(
        (banner.sessions.len(), banner.triggers_suspended),
        (3, true)
    );
    let uri = "/api/emergency-stop/resume-triggers";
    let banner: RecoveryBannerSummary =
        serde_json::from_value(call(&d, Method::POST, uri, json!({})).await?)?;
    assert_eq!(
        (banner.sessions.len(), banner.triggers_suspended),
        (3, false)
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn stop_says_no_daemon_answers_for_a_dead_owner_or_a_silent_address() -> TestResult {
    let (dead, silent) = (TempDir::new()?, TempDir::new()?);
    // A port that accepts and never answers: the stop gives up on its own.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let gone = Command::new("true").spawn()?;
    let gone_pid = gone.id();
    let _ = tokio::task::spawn_blocking(move || {
        let mut gone = gone;
        gone.wait()
    })
    .await?;
    for (dir, pid) in [(&dead, gone_pid), (&silent, std::process::id())] {
        let owner =
            json!({"pid": pid, "process": "flow-daemon", "since_unix_secs": 1, "origin": origin});
        std::fs::write(dir.path().join(".writer.lock.owner"), owner.to_string())?;
    }
    let started = Instant::now();
    for dir in [&dead, &silent] {
        assert!(!stop_cli(dir.path()).await?.0, "{}", dir.path().display());
    }
    assert!(started.elapsed() < Duration::from_secs(10), "the stop hung");
    drop(listener);
    Ok(())
}

/// The session's state, polled until `done` holds (for at most five seconds), and how long that
/// took.
async fn until(
    d: &RunningDaemon,
    sid: &str,
    done: impl Fn(&Session) -> bool,
) -> TestResult<(Session, Duration)> {
    let started = Instant::now();
    loop {
        let uri = format!("/api/sessions/{sid}");
        let session: Session =
            serde_json::from_value(call(d, Method::GET, &uri, Value::Null).await?)?;
        if done(&session) || started.elapsed() > Duration::from_secs(5) {
            return Ok((session, started.elapsed()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// In a folder without Git one CLI works at a time. While one sleeps, a session waiting for its
/// turn pauses at once with its step neither started nor failed, and stop now ends another
/// waiting session at once.
#[tokio::test]
async fn sessions_waiting_their_turn_without_git_pause_and_stop_at_once() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli = bin.path().join("hermes");
    let pids_file = bin.path().join("pids");
    let script = format!(
        "#!/bin/sh\nsleep 60 & echo $! >> '{}'; wait\necho done\n",
        pids_file.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let project = slow_flow(&d, data.path(), ws.path()).await?;
    let pids = || {
        let raw = std::fs::read_to_string(&pids_file).unwrap_or_default();
        raw.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let mut sids = Vec::new();
    for title in ["a", "b", "c"] {
        let req = json!({"project_id": project["id"], "flow_id": "flw_stop", "title": title, "brief": "Goal",
            "yolo_enabled": false, "turns": [], "max_rounds": 1});
        let session: Session =
            serde_json::from_value(call(&d, Method::POST, "/api/sessions", req).await?)?;
        sids.push(session.id.to_string());
        // The first session's CLI holds the folder before the others ask for it.
        for _ in 0..100 {
            if !pids().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let [_, waits, stops] = &sids[..] else {
        return Err("three sessions".into());
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(pids().len(), 1, "one CLI works at a time");

    let paused = |s: &Session| s.status == SessionStatus::Paused;
    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{waits}/pause"),
        json!({}),
    )
    .await?;
    let (session, took) = until(&d, waits, paused).await?;
    assert!(
        paused(&session) && took < Duration::from_secs(3),
        "{took:?}: {session:?}"
    );
    assert!(
        session
            .turns
            .iter()
            .all(|t| t.status == TurnStatus::Pending),
        "{:?}",
        session.turns
    );

    call(
        &d,
        Method::POST,
        &format!("/api/sessions/{stops}/stop-now"),
        json!({}),
    )
    .await?;
    let (session, took) = until(&d, stops, paused).await?;
    assert!(
        paused(&session) && took < Duration::from_secs(3),
        "{took:?}: {session:?}"
    );
    assert_eq!(pids().len(), 1, "a waiting session never started its CLI");
    d.shutdown().await;
    for pid in pids() {
        let _ = Command::new("kill")
            .arg(&pid)
            .stderr(std::process::Stdio::null())
            .status();
    }
    Ok(())
}

/// Claude Code installed at the fake `.0`.
struct FakeClaude(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeClaude {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

/// `call`, with the answer's status.
async fn call_status(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// The pids the fake CLIs wrote to `file`, once `want` of them sleep.
async fn sleeping(file: &std::path::Path, want: usize) -> TestResult<Vec<String>> {
    for _ in 0..300 {
        let raw = std::fs::read_to_string(file).unwrap_or_default();
        let pids: Vec<String> = raw.lines().map(str::to_owned).collect();
        if pids.len() >= want {
            return Ok(pids);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!("fewer than {want} fake CLIs started").into())
}

fn alive(pid: &str) -> TestResult<bool> {
    let status = Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()?;
    Ok(status.success())
}

#[tokio::test]
async fn stop_everything_ends_the_builder_chat_cli_and_the_limit_probe_cli() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli = bin.path().join("claude");
    let pids_file = bin.path().join("pids");
    let script = format!(
        "#!/bin/sh\nsleep 60 & echo $! >> '{}'; wait\necho done\n",
        pids_file.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = Arc::new(
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeClaude(cli))).await?,
    );
    let project = json!({"name": "P", "description": "", "root_path": ws.path()});
    let project = call(&d, Method::POST, "/api/projects", project).await?;
    let sonnet =
        json!({ "harness_id": "ClaudeCode", "model": "claude-sonnet-4-6", "effort": "high" });
    let (st, body) = call_status(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({ "default_cli": sonnet }),
    )
    .await?;
    assert_eq!(st, 200, "{body}");
    let chat = json!({ "title": "C", "project_id": project["id"] });
    let chat = call(&d, Method::POST, "/api/builder/chats", chat).await?;
    let msgs = format!(
        "/api/builder/chats/{}/messages",
        chat["chat"]["id"].as_str().ok_or("chat id")?
    );
    // Claude Code held in the project's workspace, so Try now probes it.
    let state = d.state().clone();
    let root = std::fs::canonicalize(ws.path())?;
    let store = state.workspaces.open(&root).await?;
    (state.limit_holds)
        .record_hit(
            &store,
            &flow_contracts::AgentId::new("agt_held"),
            &HarnessId::new("ClaudeCode"),
            flow_engine::fallback::LimitWhy::Quota,
            flow_contracts::now_utc_ms(),
            None,
        )
        .await;
    drop(store);

    let builder = {
        let (d, msgs) = (Arc::clone(&d), msgs.clone());
        tokio::spawn(async move {
            let body = json!({ "content": "Make a flow" });
            call_status(&d, Method::POST, &msgs, body)
                .await
                .map_err(|e| e.to_string())
        })
    };
    sleeping(&pids_file, 1).await?;
    let probe = {
        let d = Arc::clone(&d);
        tokio::spawn(async move {
            let uri = "/api/limits/ClaudeCode/try-now";
            call_status(&d, Method::POST, uri, Value::Null)
                .await
                .map_err(|e| e.to_string())
        })
    };
    let pids = sleeping(&pids_file, 2).await?;

    let started = Instant::now();
    let report = call(&d, Method::POST, "/api/emergency-stop", json!({})).await?;
    let report: EmergencyStopReport = serde_json::from_value(report)?;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the stop took too long"
    );
    // The Builder chat CLI and the probe CLI are each cut.
    assert_eq!((report.cut_run_count, report.unfinished_hooks), (2, None));
    for pid in &pids {
        assert!(!alive(pid)?, "the fake CLI's child {pid} outlived the stop");
    }
    let (status, answer) = builder.await??;
    assert_eq!(status, 409, "{answer}");
    let (status, holds) = probe.await??;
    assert_eq!(status, 200, "{holds}");
    assert_eq!(
        holds.as_array().map(Vec::len),
        Some(1),
        "the hold stays: {holds}"
    );

    // Once the stop has answered, a new Builder message may start a CLI again.
    let builder = {
        let (d, msgs) = (Arc::clone(&d), msgs.clone());
        tokio::spawn(async move {
            let body = json!({ "content": "Again" });
            call_status(&d, Method::POST, &msgs, body)
                .await
                .map_err(|e| e.to_string())
        })
    };
    let pids = sleeping(&pids_file, 3).await?;
    let report = call(&d, Method::POST, "/api/emergency-stop", json!({})).await?;
    assert_eq!(report["cut_run_count"], 1, "{report}");
    assert!(!alive(pids.last().ok_or("pid")?)?);
    assert_eq!(builder.await??.0, 409);
    let d = Arc::try_unwrap(d).map_err(|_| "daemon still shared")?;
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_hold_on_triggers_lives_in_the_app_settings_and_survives_a_lost_state_db() -> TestResult
{
    let data = TempDir::new()?;
    let boot = || async {
        let config = DaemonConfig {
            data_dir: data.path().to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        support::start_daemon_without_clis(support::accepted(config)).await
    };
    let settings = || -> TestResult<Value> {
        let raw = std::fs::read_to_string(data.path().join("settings.json"))?;
        Ok(serde_json::from_str(&raw)?)
    };
    let held = |d: &RunningDaemon| d.state().emergency_stop.triggers_suspended();
    let d = boot().await?;
    assert!(!held(&d));
    call(&d, Method::POST, "/api/emergency-stop", json!({})).await?;
    assert!(settings()?["triggers_held_since_utc_ms"].is_i64());
    // A settings write keeps the hold, and cannot name it.
    let (st, _) = call_status(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({"stall_warn_minutes": 9}),
    )
    .await?;
    assert_eq!(st, 200);
    assert!(settings()?["triggers_held_since_utc_ms"].is_i64());
    let (st, _) = call_status(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({"triggers_held_since_utc_ms": null}),
    )
    .await?;
    assert_eq!(st, 422);
    d.shutdown().await;

    // The app's index is rebuildable: losing it does not turn triggers back on.
    for name in ["state.db", "state.db-wal", "state.db-shm"] {
        let path = data.path().join(name);
        if path.exists() {
            std::fs::remove_file(path)?;
        }
    }
    let d = boot().await?;
    assert!(held(&d), "the restart turned triggers back on");
    let banner: RecoveryBannerSummary =
        serde_json::from_value(call(&d, Method::GET, "/api/recovery/banner", Value::Null).await?)?;
    assert!(banner.triggers_suspended);
    call(
        &d,
        Method::POST,
        "/api/emergency-stop/resume-triggers",
        json!({}),
    )
    .await?;
    assert!(settings()?.get("triggers_held_since_utc_ms").is_none());
    assert_eq!(settings()?["stall_warn_minutes"], 9);
    d.shutdown().await;

    // Turned on by the person, they stay on after the next restart.
    let d = boot().await?;
    assert!(!held(&d));
    d.shutdown().await;
    Ok(())
}

/// Boots a daemon over `data` that finds no CLI.
async fn boot_plain(data: &std::path::Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(support::start_daemon_without_clis(support::accepted(config)).await?)
}

/// Whether the app's state keeps the hold (`app_holds`).
async fn kept_in_state(d: &RunningDaemon) -> TestResult<bool> {
    let row: Option<i64> = sqlx::query_scalar("SELECT 1 FROM app_holds WHERE name = 'triggers'")
        .fetch_optional(d.state().db.pool())
        .await?;
    Ok(row.is_some())
}

#[tokio::test]
async fn a_settings_file_that_cannot_be_read_keeps_the_hold_and_its_row_at_boot() -> TestResult {
    let data = TempDir::new()?;
    let d = boot_plain(data.path()).await?;
    sqlx::query("INSERT INTO app_holds (name, since_utc_ms) VALUES ('triggers', 5)")
        .execute(d.state().db.pool())
        .await?;
    d.shutdown().await;
    let settings = data.path().join("settings.json");
    let good = std::fs::read_to_string(&settings)?;
    std::fs::write(&settings, "{ not json")?;
    // Booted as it is: `accepted` would write a fresh settings file over it.
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(config).await?;
    assert!(d.state().emergency_stop.triggers_suspended());
    assert!(kept_in_state(&d).await?, "boot dropped the only kept hold");
    d.shutdown().await;

    // Readable again, the hold moves into the settings file and leaves the app's state.
    std::fs::write(&settings, good)?;
    let d = boot_plain(data.path()).await?;
    assert!(d.state().emergency_stop.triggers_suspended());
    assert!(!kept_in_state(&d).await?);
    let file: Value = serde_json::from_str(&std::fs::read_to_string(&settings)?)?;
    assert_eq!(file["triggers_held_since_utc_ms"], 5);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_settings_file_that_cannot_be_written_keeps_the_hold_in_the_app_state() -> TestResult {
    let data = TempDir::new()?;
    // Written by a newer Prometheon: this one never writes over it.
    std::fs::write(
        data.path().join("settings.json"),
        r#"{"schema_version": 999}"#,
    )?;
    let d = boot_plain(data.path()).await?;
    call(&d, Method::POST, "/api/emergency-stop", json!({})).await?;
    d.shutdown().await;
    let d = boot_plain(data.path()).await?;
    assert!(
        d.state().emergency_stop.triggers_suspended(),
        "the restart turned triggers back on"
    );
    let uri = "/api/emergency-stop/resume-triggers";
    let (status, banner) = call_status(&d, Method::POST, uri, json!({})).await?;
    assert_eq!(
        (status, banner["triggers_suspended"].clone()),
        (200, json!(false))
    );
    d.shutdown().await;
    let d = boot_plain(data.path()).await?;
    assert!(!d.state().emergency_stop.triggers_suspended());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn automatic_limit_probes_wait_while_triggers_are_held_and_run_once_turned_on() -> TestResult
{
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli = bin.path().join("claude");
    let log = bin.path().join("runs");
    let script = format!(
        "#!/bin/sh\necho run >> '{}'\necho '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"OK\"}}'\n",
        log.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeClaude(cli))).await?;
    let state = d.state().clone();
    let root = std::fs::canonicalize(ws.path())?;
    state.db.ensure_workspace_registered(&root).await?;
    call(&d, Method::POST, "/api/emergency-stop", json!({})).await?;
    let store = state.workspaces.open(&root).await?;
    (state.limit_holds)
        .record_hit(
            &store,
            &flow_contracts::AgentId::new("agt_held"),
            &HarnessId::new("ClaudeCode"),
            flow_engine::fallback::LimitWhy::Quota,
            flow_contracts::now_utc_ms(),
            None,
        )
        .await;
    // Its automatic probe is due now.
    sqlx::query("UPDATE limit_events SET next_try_at_utc_ms = 0")
        .execute(store.db().pool())
        .await?;
    drop(store);
    state.limit_holds.reload().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !log.exists(),
        "an automatic probe ran while triggers were held"
    );
    assert_eq!(state.limit_holds.list().await.len(), 1);

    call(
        &d,
        Method::POST,
        "/api/emergency-stop/resume-triggers",
        json!({}),
    )
    .await?;
    for _ in 0..200 {
        if log.exists() && state.limit_holds.list().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(log.exists(), "the probe did not run once triggers were on");
    assert!(
        state.limit_holds.list().await.is_empty(),
        "the clear probe left the hold"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn resuming_triggers_with_corrupt_settings_names_the_file_and_keeps_the_hold() -> TestResult {
    let data = TempDir::new()?;
    let d = boot_plain(data.path()).await?;
    d.shutdown().await;
    let settings = data.path().join("settings.json");
    std::fs::write(&settings, "{ not json")?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(config).await?;
    assert!(d.state().emergency_stop.triggers_suspended());
    let (status, body) = call_status(
        &d,
        Method::POST,
        "/api/emergency-stop/resume-triggers",
        json!({}),
    )
    .await?;
    assert_eq!(status, 500, "{body}");
    let text = body.to_string();
    assert!(
        text.contains(&settings.display().to_string()),
        "error should name settings.json path: {text}"
    );
    assert!(
        text.contains("Fix its JSON syntax or remove the file"),
        "error should explain how to recover: {text}"
    );
    assert!(d.state().emergency_stop.triggers_suspended());
    d.shutdown().await;
    Ok(())
}

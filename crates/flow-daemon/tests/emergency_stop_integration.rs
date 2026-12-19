#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The emergency stop over three sessions whose fake CLIs sleep in child processes:
//! `flow-daemon stop` reaches the daemon of its data folder and every session is paused for
//! the emergency stop within five seconds, the children gone; the banner lists them with
//! triggers held back until they are turned on again.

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

/// `flow-daemon stop --data-dir <dir>`: its exit status and what it printed.
async fn stop_cli(dir: &std::path::Path) -> TestResult<(bool, String)> {
    let dir = dir.to_path_buf();
    let out = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_flow-daemon"))
            .env_remove("FLOW_DATA_DIR")
            .arg("stop")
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

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Pause, stop now, resume, cancel and finish over a slow fake CLI: pause lets the running
//! step finish and starts no next step, stop now cuts the run into a resumable record, resume
//! continues cleanly, and an ended session refuses to resume (409).

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, CardExecutionState, CliProviderDetector, EventFilter, EventPayload, EventStore,
    FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState, Session,
    SessionEvent, SessionId, SessionStatus, TurnStatus,
    session_runtime::{CutRunReason, PauseReason},
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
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

async fn send(d: &RunningDaemon, method: Method, uri: &str) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn post_json(d: &RunningDaemon, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Launches a two-step flow (`one`, then `two`) whose fake CLI sleeps while `<cli dir>/slow`
/// exists.
async fn launch(
    dirs: &(TempDir, TempDir, TempDir),
    secs: u32,
) -> TestResult<(RunningDaemon, Session)> {
    let (data, ws, bin) = (dirs.0.path(), dirs.1.path(), dirs.2.path());
    let cli = bin.join("hermes");
    let flag = bin.join("slow");
    std::fs::write(&flag, "")?;
    let script = format!(
        "#!/bin/sh\n[ -f '{}' ] && sleep {secs}\necho done\n",
        flag.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, Arc::new(FakeHermes(cli))).await?;
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_ok", "project_id": null, "name": "agt_ok", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let (mut turns, mut agents, mut links, mut from) =
        (vec![], vec![], vec![], ("start".to_owned(), "out"));
    for (i, step) in ["one", "two"].into_iter().enumerate() {
        turns.push(json!({"id": step, "order_index": i + 1, "title": step, "description": "", "output_kind": "Any"}));
        let node = format!("n_{step}");
        agents.push(json!({"node_id": node, "label": node, "agent_id": "agt_ok", "turn_id": step, "position": {"x": i, "y": 0}}));
        links.push(json!({"id": format!("e_{step}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node, "text");
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_pause", "name": "pause", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "inputs": [], "loops": [], "agents": agents, "connections": links,
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    post_json(&d, "/api/flows", graph).await?;
    let project = post_json(
        &d,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws}),
    )
    .await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_pause", "title": "p", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let session = serde_json::from_value(post_json(&d, "/api/sessions", req).await?)?;
    Ok((d, session))
}

/// Polls the session until `done` holds for it.
async fn wait(
    d: &RunningDaemon,
    sid: &SessionId,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    for _ in 0..300 {
        let session: Session = serde_json::from_value(
            send(d, Method::GET, &format!("/api/sessions/{sid}"))
                .await?
                .1,
        )?;
        if done(&session) {
            return Ok(session);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never got there".into())
}

async fn control(
    d: &RunningDaemon,
    sid: &SessionId,
    action: &str,
) -> TestResult<(StatusCode, Option<SessionStatus>)> {
    let (status, body) = send(d, Method::POST, &format!("/api/sessions/{sid}/{action}")).await?;
    Ok((status, serde_json::from_value(body["status"].clone()).ok()))
}

async fn events(d: &RunningDaemon, ws: &Path, sid: &SessionId) -> TestResult<Vec<SessionEvent>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let log = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    Ok(log
        .into_iter()
        .filter_map(|e| match e.payload {
            EventPayload::Session(event) => Some(event),
            EventPayload::Run(_) => None,
        })
        .collect())
}

/// Waits until the first step's CLI run is going.
async fn wait_run(d: &RunningDaemon, ws: &Path, sid: &SessionId) -> TestResult {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    for _ in 0..300 {
        let cps = store.db().list_checkpoints(sid).await?;
        if cps
            .iter()
            .any(|c| c.state == CardExecutionState::Running && c.run_id.is_some())
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("no run started".into())
}

#[tokio::test]
async fn pause_drains_the_running_step_and_resume_runs_the_next() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch(&dirs, 2).await?;
    wait_run(&d, dirs.1.path(), &s.id).await?;
    assert_eq!(
        control(&d, &s.id, "pause").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Pausing))
    );
    let paused = wait(&d, &s.id, |s| s.status == SessionStatus::Paused).await?;
    // The running step finished; the next one never started.
    let statuses: Vec<_> = paused.turns.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TurnStatus::Done, TurnStatus::Pending]);
    assert_eq!(paused.pause_reason, Some(PauseReason::User));
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    assert_eq!(control(&d, &s.id, "resume").await?.0, StatusCode::ACCEPTED);
    wait(&d, &s.id, |s| s.status == SessionStatus::Completed).await?;
    let log = events(&d, dirs.1.path(), &s.id).await?;
    assert!(log.contains(&SessionEvent::SessionPausing {
        reason: PauseReason::User,
        finishing_runs_count: 1
    }));
    assert!(log.contains(&SessionEvent::SessionPaused {
        reason: PauseReason::User
    }));
    assert!(
        log.iter()
            .any(|e| matches!(e, SessionEvent::SessionResumed { .. }))
    );
    // An ended session never resumes.
    assert_eq!(control(&d, &s.id, "resume").await?.0, StatusCode::CONFLICT);
    Ok(())
}

#[tokio::test]
async fn stop_now_cuts_the_run_and_resume_reruns_it() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch(&dirs, 30).await?;
    wait_run(&d, dirs.1.path(), &s.id).await?;
    assert_eq!(
        control(&d, &s.id, "stop-now").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Paused))
    );
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    wait(&d, &s.id, |s| {
        s.turns
            .first()
            .is_some_and(|t| t.status == TurnStatus::Pending)
    })
    .await?;
    let cuts = store.db().list_cut_runs(&s.id).await?;
    assert_eq!(
        cuts.iter().map(|c| c.cut_reason).collect::<Vec<_>>(),
        [CutRunReason::UserStop]
    );
    let attempts: Vec<_> = (store.db().list_checkpoints(&s.id).await?.into_iter())
        .map(|c| (c.attempt.get(), c.state))
        .collect();
    assert_eq!(
        attempts,
        [
            (1, CardExecutionState::Failed),
            (2, CardExecutionState::Pending)
        ]
    );
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    assert_eq!(control(&d, &s.id, "resume").await?.0, StatusCode::ACCEPTED);
    wait(&d, &s.id, |s| s.status == SessionStatus::Completed).await?;
    let log = events(&d, dirs.1.path(), &s.id).await?;
    assert!(log.iter().any(|e| matches!(
        e,
        SessionEvent::RunCut {
            reason: CutRunReason::UserStop,
            ..
        }
    )));
    Ok(())
}

#[tokio::test]
async fn cancel_and_finish_end_the_session_and_it_never_resumes() -> TestResult {
    // (action, status it ends in, how its turns end)
    let cases = [
        ("cancel", SessionStatus::Cancelled, TurnStatus::Pending),
        ("finish", SessionStatus::Completed, TurnStatus::Skipped),
    ];
    for (action, ended, turn) in cases {
        let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
        let (d, s) = launch(&dirs, 30).await?;
        wait_run(&d, dirs.1.path(), &s.id).await?;
        assert_eq!(
            control(&d, &s.id, action).await?,
            (StatusCode::ACCEPTED, Some(ended)),
            "{action}"
        );
        let settled = |s: &Session| s.turns.first().is_some_and(|t| t.status == turn);
        let after = wait(&d, &s.id, |s| s.status == ended && settled(s)).await?;
        assert_eq!(
            after.turns.first().map(|t| t.status),
            Some(turn),
            "{action}"
        );
        for again in ["resume", "pause", "stop-now"] {
            assert_eq!(
                control(&d, &s.id, again).await?.0,
                StatusCode::CONFLICT,
                "{action} {again}"
            );
        }
        let log = events(&d, dirs.1.path(), &s.id).await?;
        assert!(
            log.contains(&SessionEvent::SessionFinished { status: ended }),
            "{action}"
        );
    }
    Ok(())
}

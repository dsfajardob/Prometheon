#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Pause, stop now, resume, cancel and finish over a slow fake CLI: pause lets the running
//! node finish and starts no next node or step, stop now cuts the run (its process group is
//! gone) into a resumable record, finish lets the running step finish, a session left pausing
//! by a restart is paused and resumes, and an ended session refuses to resume (409).

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AttemptEnd, CardExecutionState, CliProviderDetector, EventFilter, EventPayload,
    EventStore, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState, RunId,
    Session, SessionEvent, SessionId, SessionStatus, TurnStatus, WorkspacePaths,
    session_runtime::{CutRunReason, PauseReason},
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, WorkspaceLookup,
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

type Dirs = (TempDir, TempDir, TempDir);

/// Each step and its agent nodes, chained in this order.
const TWO_STEPS: &[(&str, &str)] = &[("one", "n_one"), ("two", "n_two")];

/// How many times the fake CLI ran.
fn calls(dirs: &Dirs) -> usize {
    let log = std::fs::read_to_string(dirs.2.path().join("calls")).unwrap_or_default();
    log.lines().count()
}

/// Starts a daemon over `dirs` whose fake CLI counts its calls and, while `<cli dir>/slow`
/// exists, sleeps in a child process whose pid it writes to `<cli dir>/pid`.
async fn start(dirs: &Dirs, secs: u32) -> TestResult<RunningDaemon> {
    let bin = dirs.2.path();
    let cli = bin.join("hermes");
    let script = format!(
        "#!/bin/sh\necho x >> '{b}/calls'\nif [ -f '{b}/slow' ]; then sleep {secs} & echo $! > '{b}/pid'; wait; fi\necho done\n",
        b = bin.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: dirs.0.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?)
}

/// Launches a flow of `layout` whose fake CLI is slow until `<cli dir>/slow` goes away.
async fn launch(
    dirs: &Dirs,
    secs: u32,
    layout: &[(&str, &str)],
) -> TestResult<(RunningDaemon, Session)> {
    launch_with(dirs, secs, layout, None).await
}

/// [`launch`], and with `rounds` every node runs inside one loop of that many rounds that
/// makes up the first step.
async fn launch_with(
    dirs: &Dirs,
    secs: u32,
    layout: &[(&str, &str)],
    rounds: Option<u32>,
) -> TestResult<(RunningDaemon, Session)> {
    let (data, ws) = (dirs.0.path(), dirs.1.path());
    std::fs::write(dirs.2.path().join("slow"), "")?;
    let d = start(dirs, secs).await?;
    // One agent per node: a step names each of its agents once.
    for &(_, node) in layout {
        let id = format!("agt_{node}");
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    let (mut turns, mut agents, mut links, mut loops) = (vec![], vec![], vec![], vec![]);
    let mut from = ("start".to_owned(), "out", "prompt");
    if let (Some(rounds), Some(&(step, _))) = (rounds, layout.first()) {
        let members: Vec<_> = layout.iter().map(|&(_, node)| node).collect();
        loops.push(json!({"node_id": "rounds", "label": "rounds", "turn_id": step, "member_node_ids": members,
            "policy": {"max_iterations": rounds, "max_duration_ms": null, "max_loop_tokens": null,
                "max_run_tokens": null, "break_on_quota_warning": false, "until_data": []},
            "position": {"x": 0, "y": 1}}));
        links.push(json!({"id": "e_rounds", "from_node": "start", "from_port": "out", "to_node": "rounds", "to_port": "in", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = ("rounds".to_owned(), "continue", "feedback");
    }
    let parent = rounds.map(|_| "rounds");
    for (i, &(step, node)) in layout.iter().enumerate() {
        if !turns.iter().any(|t: &Value| t["id"] == step) {
            turns.push(json!({"id": step, "order_index": i + 1, "title": step, "description": "", "output_kind": "Any"}));
        }
        agents.push(json!({"node_id": node, "label": node, "agent_id": format!("agt_{node}"), "turn_id": step, "parent_loop_id": parent, "position": {"x": i, "y": 0}}));
        links.push(json!({"id": format!("e_{node}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": from.2, "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node.to_owned(), "text", "prompt");
    }
    if rounds.is_some() {
        links.push(json!({"id": "e_back", "from_node": from.0, "from_port": "result", "to_node": "rounds", "to_port": "feedback", "kind": "LoopBack", "interaction": "OutputHandoff"}));
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_pause", "name": "pause", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "inputs": [], "loops": loops, "agents": agents, "connections": links,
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

/// Waits until the first step's CLI is running (sleeping).
async fn wait_run(d: &RunningDaemon, dirs: &Dirs, sid: &SessionId) -> TestResult {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    for _ in 0..300 {
        let cps = store.db().list_checkpoints(sid).await?;
        if cps
            .iter()
            .any(|c| c.state == CardExecutionState::Running && c.run_id.is_some())
        {
            return slept_pid(dirs).await.map(drop);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("no run started".into())
}

/// The pid of the child the slow fake CLI sleeps in.
async fn slept_pid(dirs: &Dirs) -> TestResult<String> {
    for _ in 0..100 {
        let pid = std::fs::read_to_string(dirs.2.path().join("pid")).unwrap_or_default();
        if !pid.trim().is_empty() {
            return Ok(pid.trim().to_owned());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("the fake CLI never slept".into())
}

#[tokio::test]
async fn pause_drains_the_running_step_and_resume_runs_the_next() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch(&dirs, 2, TWO_STEPS).await?;
    wait_run(&d, &dirs, &s.id).await?;
    assert_eq!(
        control(&d, &s.id, "pause").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Pausing))
    );
    let paused = wait(&d, &s.id, |s| s.status == SessionStatus::Paused).await?;
    // The running step finished and was recorded before the pause; the next one never started.
    let statuses: Vec<_> = paused.turns.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TurnStatus::Done, TurnStatus::Pending]);
    assert_eq!(paused.pause_reason, Some(PauseReason::User));
    // Its work stopped when the drained step ended, after the pause was asked (which stays put).
    let step_end = paused.turns.first().and_then(|t| t.ended_at_utc_ms);
    let (asked, stopped) = (paused.paused_at_utc_ms, paused.work_stopped_at_utc_ms);
    assert!(
        asked.is_some() && step_end.is_some() && stopped >= step_end && stopped >= asked,
        "asked {asked:?}, step ended {step_end:?}, work stopped {stopped:?}"
    );
    let log = events(&d, dirs.1.path(), &s.id).await?;
    let at = |want: fn(&SessionEvent) -> bool| log.iter().position(want);
    let finished = at(|e| matches!(e, SessionEvent::TurnFinished { .. }));
    let paused_at = at(|e| matches!(e, SessionEvent::SessionPaused { .. }));
    assert!(
        finished.is_some() && finished < paused_at,
        "the drained turn finishes before the session pauses: {log:?}"
    );
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    assert_eq!(control(&d, &s.id, "resume").await?.0, StatusCode::ACCEPTED);
    let done = wait(&d, &s.id, |s| s.status == SessionStatus::Completed).await?;
    // Paused once and then completed on its own: not finished by the user.
    assert_eq!(
        (
            done.finished_by_user_at_utc_ms,
            done.finishing_runs_count,
            done.work_stopped_at_utc_ms
        ),
        (None, None, None)
    );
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
    let (d, s) = launch(&dirs, 30, TWO_STEPS).await?;
    wait_run(&d, &dirs, &s.id).await?;
    let pid = slept_pid(&dirs).await?;
    assert_eq!(
        control(&d, &s.id, "stop-now").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Paused))
    );
    // The CLI's whole process group is gone, the sleeping child included.
    let mut gone = false;
    for _ in 0..100 {
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()?;
        if !alive.success() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "the CLI's child {pid} outlived stop now");
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    // The session read marks the cut turn as stopped by stop now while it waits to run again.
    let cut = wait(&d, &s.id, |s| {
        s.turns
            .first()
            .is_some_and(|t| t.status == TurnStatus::Pending && t.stopped_by.is_some())
    })
    .await?;
    let stopped_by: Vec<_> = cut.turns.iter().map(|t| t.stopped_by).collect();
    assert_eq!(stopped_by, [Some(AttemptEnd::StopNow), None]);
    // A board edit while paused answers with the mark too, so the badges stay.
    let card = json!({"code": null, "title": "Note", "brief": "", "column": "Backlog", "group_name": null,
        "tags": [], "depends_on_codes": [], "assigned_agent_name": null, "author_name": null,
        "round": null, "size": null});
    let created = post_json(&d, &format!("/api/sessions/{}/cards", s.id), card).await?;
    let card_id = created["cards"][0]["id"]
        .as_str()
        .ok_or("no card")?
        .to_owned();
    let uri = format!("/api/sessions/{}/cards/{card_id}", s.id);
    for (method, answer) in [
        (Method::POST, created),
        (Method::PATCH, send(&d, Method::PATCH, &uri).await?.1),
        (Method::DELETE, send(&d, Method::DELETE, &uri).await?.1),
    ] {
        assert_eq!(answer["turns"][0]["stopped_by"], "stop_now", "{method}");
    }
    let cuts = store.db().list_cut_runs(&s.id).await?;
    assert_eq!(
        cuts.iter().map(|c| c.cut_reason).collect::<Vec<_>>(),
        [CutRunReason::UserStop]
    );
    let attempts: Vec<_> = (store.db().list_checkpoints(&s.id).await?.into_iter())
        .map(|c| (c.attempt.get(), c.state, c.ended_by))
        .collect();
    assert_eq!(
        attempts,
        [
            (1, CardExecutionState::Failed, Some(AttemptEnd::StopNow)),
            (2, CardExecutionState::Pending, None)
        ]
    );
    // A driver pass over the paused session starts no run.
    let before = calls(&dirs);
    let runs = Arc::clone(&d.state().run_manager);
    (d.state().session_drivers)
        .ensure(Arc::clone(&store), runs, s.id.clone())
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(calls(&dirs), before);
    let any_running = (store.db().list_checkpoints(&s.id).await?.into_iter())
        .any(|c| c.state == CardExecutionState::Running);
    assert!(!any_running);
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    assert_eq!(control(&d, &s.id, "resume").await?.0, StatusCode::ACCEPTED);
    let done = wait(&d, &s.id, |s| s.status == SessionStatus::Completed).await?;
    // Once it ran again nothing is marked stopped.
    assert!(done.turns.iter().all(|t| t.stopped_by.is_none()));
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
async fn resume_right_after_stop_now_reruns_the_cut_step_and_never_fails_it() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch(&dirs, 30, TWO_STEPS).await?;
    wait_run(&d, &dirs, &s.id).await?;
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    assert_eq!(
        control(&d, &s.id, "stop-now").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Paused))
    );
    // Resumed at once, maybe before the driver recorded the cut run: it is still cut.
    assert_eq!(control(&d, &s.id, "resume").await?.0, StatusCode::ACCEPTED);
    let done = wait(&d, &s.id, |s| {
        s.status == SessionStatus::Completed || s.status == SessionStatus::Failed
    })
    .await?;
    assert_eq!(done.status, SessionStatus::Completed);
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let first = &done.turns.first().ok_or("no turn")?.id;
    let attempts: Vec<_> = (store.db().list_checkpoints(&s.id).await?.into_iter())
        .filter(|c| &c.turn_id == first)
        .map(|c| (c.attempt.get(), c.state))
        .collect();
    assert_eq!(
        attempts,
        [
            (1, CardExecutionState::Failed),
            (2, CardExecutionState::Succeeded)
        ]
    );
    Ok(())
}

#[tokio::test]
async fn a_run_cancelled_through_the_api_fails_its_turn_and_never_reruns() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch(&dirs, 30, TWO_STEPS).await?;
    wait_run(&d, &dirs, &s.id).await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let cps = store.db().list_checkpoints(&s.id).await?;
    let run_id = cps.first().and_then(|c| c.run_id.clone()).ok_or("no run")?;
    let (status, _) = send(&d, Method::POST, &format!("/api/runs/{run_id}/cancel")).await?;
    assert_eq!(status, StatusCode::OK);
    let done = wait(&d, &s.id, |s| {
        s.turns
            .first()
            .is_some_and(|t| t.status == TurnStatus::Failed)
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(calls(&dirs), 1, "no paid call again");
    let first = &done.turns.first().ok_or("no turn")?.id;
    let attempts: Vec<_> = (store.db().list_checkpoints(&s.id).await?.into_iter())
        .filter(|c| &c.turn_id == first)
        .map(|c| (c.attempt.get(), c.state, c.ended_by))
        .collect();
    assert_eq!(attempts, [(1, CardExecutionState::Failed, None)]);
    Ok(())
}

#[tokio::test]
async fn cancel_and_finish_end_the_session_and_it_never_resumes() -> TestResult {
    // (action, CLI seconds, steps, status it ends in, how its turns end, CLI calls): cancel
    // cuts the running step and skips it with the next one; finish lets it run to its end (both of its nodes, Done, nothing
    // cut) and skips the next one.
    let two_nodes: &[(&str, &str)] = &[("one", "n_a"), ("one", "n_b"), ("two", "n_c")];
    let cases = [
        (
            "cancel",
            30,
            TWO_STEPS,
            SessionStatus::Cancelled,
            [TurnStatus::Skipped, TurnStatus::Skipped],
            1,
        ),
        (
            "finish",
            2,
            two_nodes,
            SessionStatus::Completed,
            [TurnStatus::Done, TurnStatus::Skipped],
            2,
        ),
    ];
    for (action, secs, layout, ended, turns, ran) in cases {
        let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
        let (d, s) = launch(&dirs, secs, layout).await?;
        wait_run(&d, &dirs, &s.id).await?;
        assert_eq!(
            control(&d, &s.id, action).await?,
            (StatusCode::ACCEPTED, Some(ended)),
            "{action}"
        );
        let statuses = |s: &Session| s.turns.iter().map(|t| t.status).collect::<Vec<_>>();
        let after = wait(&d, &s.id, |s| s.status == ended && statuses(s) == turns).await?;
        assert_eq!(statuses(&after), turns, "{action}");
        assert_eq!(calls(&dirs), ran, "{action}");
        let by_user = after.finished_by_user_at_utc_ms.is_some();
        assert_eq!(by_user, action == "finish", "{action}");
        let activity = after.turns.iter().flat_map(|t| &t.activity);
        let cut_logged = activity
            .map(|a| format!("{a:?}"))
            .any(|a| a.contains("Cut"));
        assert_eq!(cut_logged, action == "cancel", "{action}");
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
            return Err("workspace not open".into());
        };
        let cut = store.db().list_cut_runs(&s.id).await?;
        assert_eq!(cut.is_empty(), action == "finish", "{action}");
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

#[tokio::test]
async fn pause_inside_a_step_starts_not_its_next_node_until_resumed() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch(&dirs, 2, &[("one", "n_a"), ("one", "n_b")]).await?;
    wait_run(&d, &dirs, &s.id).await?;
    assert_eq!(
        control(&d, &s.id, "pause").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Pausing))
    );
    let paused = wait(&d, &s.id, |s| s.status == SessionStatus::Paused).await?;
    // The first node finished; the second never started and the step waits for resume.
    assert_eq!(calls(&dirs), 1);
    let statuses: Vec<_> = paused.turns.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TurnStatus::Pending]);
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    assert_eq!(control(&d, &s.id, "resume").await?.0, StatusCode::ACCEPTED);
    wait(&d, &s.id, |s| s.status == SessionStatus::Completed).await?;
    // The step picks up from its drained run: only the node that never started ran.
    assert_eq!(calls(&dirs), 2);
    Ok(())
}

#[tokio::test]
async fn finish_during_a_pause_skips_the_drained_step_without_a_cut() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch(&dirs, 2, &[("one", "n_a"), ("one", "n_b")]).await?;
    wait_run(&d, &dirs, &s.id).await?;
    assert_eq!(
        control(&d, &s.id, "pause").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Pausing))
    );
    assert_eq!(
        control(&d, &s.id, "finish").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Completed))
    );
    let skipped = |s: &Session| s.turns.iter().all(|t| t.status == TurnStatus::Skipped);
    let done = wait(&d, &s.id, skipped).await?;
    // The first node finished, the second never started; the step is skipped, not cut.
    assert_eq!(calls(&dirs), 1);
    let activity = done.turns.iter().flat_map(|t| &t.activity);
    let notes: Vec<_> = activity.map(|a| format!("{a:?}")).collect();
    assert!(!notes.iter().any(|a| a.contains("Cut")), "{notes:?}");
    Ok(())
}

#[tokio::test]
async fn pause_in_a_round_of_a_closing_loop_leaves_the_step_open_until_resumed() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch_with(&dirs, 2, &[("one", "n_body")], Some(3)).await?;
    wait_run(&d, &dirs, &s.id).await?;
    assert_eq!(
        control(&d, &s.id, "pause").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Pausing))
    );
    let paused = wait(&d, &s.id, |s| s.status == SessionStatus::Paused).await?;
    // Round 1 finished, rounds 2 and 3 are held back: the step is not done.
    assert_eq!(calls(&dirs), 1);
    let statuses: Vec<_> = paused.turns.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TurnStatus::Pending]);
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    assert_eq!(control(&d, &s.id, "resume").await?.0, StatusCode::ACCEPTED);
    let done = wait(&d, &s.id, |s| s.status == SessionStatus::Completed).await?;
    // The step ran again whole, all three rounds.
    assert_eq!(calls(&dirs), 4);
    let statuses: Vec<_> = done.turns.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TurnStatus::Done]);
    Ok(())
}

#[tokio::test]
async fn a_session_left_pausing_by_a_restart_is_paused_and_resumes() -> TestResult {
    let dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, s) = launch(&dirs, 30, TWO_STEPS).await?;
    wait_run(&d, &dirs, &s.id).await?;
    assert_eq!(
        control(&d, &s.id, "pause").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Pausing))
    );
    d.shutdown().await;
    // What a daemon that died while pausing leaves: pausing, its run still marked running.
    let db = WorkspaceDb::connect(&WorkspacePaths::of(dirs.1.path()).store_db).await?;
    // The run the stopping daemon cut is kept as cut by the shutdown, not by the person.
    let reasons: Vec<_> = (db.list_cut_runs(&s.id).await?.into_iter())
        .map(|c| c.cut_reason)
        .collect();
    assert_eq!(reasons, [CutRunReason::Shutdown]);
    let mut session = db.get_session(&s.id, None).await?.ok_or("no session")?;
    let read = session.updated_at_utc_ms;
    session.status = SessionStatus::Pausing;
    session.finishing_runs_count = Some(1);
    if let Some(turn) = session.turns.first_mut() {
        turn.status = TurnStatus::Running;
    }
    db.update_session(&session, read).await?;
    let mut cp = (db.list_checkpoints(&s.id).await?.into_iter().next()).ok_or("no checkpoint")?;
    sqlx::query("DELETE FROM session_checkpoints")
        .execute(db.pool())
        .await?;
    (cp.state, cp.run_id) = (CardExecutionState::Running, Some(RunId::new("run_gone")));
    db.save_checkpoint(&cp).await?;
    db.pool().close().await;
    std::fs::remove_file(dirs.2.path().join("slow"))?;
    // Even the auto-resume policy leaves a pause the person asked for to the person.
    let settings = dirs.0.path().join("settings.json");
    std::fs::write(settings, r#"{"after_restart":"auto_resume"}"#)?;
    let calls_before = calls(&dirs);
    let d = start(&dirs, 30).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let held = wait(&d, &s.id, |_| true).await?;
    assert_eq!(
        (held.status, held.pause_reason, calls(&dirs)),
        (SessionStatus::Paused, Some(PauseReason::User), calls_before)
    );
    assert_eq!(
        control(&d, &s.id, "resume").await?,
        (StatusCode::ACCEPTED, Some(SessionStatus::Running))
    );
    wait(&d, &s.id, |s| s.status == SessionStatus::Completed).await?;
    // It stayed the person's pause across the shutdown and the start.
    let log = events(&d, dirs.1.path(), &s.id).await?;
    assert!(log.contains(&SessionEvent::SessionPaused {
        reason: PauseReason::User
    }));
    assert!(!log.contains(&SessionEvent::SessionPaused {
        reason: PauseReason::Restart
    }));
    Ok(())
}

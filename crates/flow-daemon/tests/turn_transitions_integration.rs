#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The session driver over fake CLIs: steps run in order, prerequisites hold a turn, an output
//! that breaks its contract fails the turn, a retry opens the next attempt, and cards wait for
//! the cards they depend on.

mod support;

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, BoardColumn, CardExecutionState, CliProviderDetector, EventFilter, EventPayload,
    EventStore, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState, NodeId,
    RunId, Session, SessionCheckpoint, SessionEvent, SessionStatus, SessionTurn, TimelineSpanKind,
    TurnStatus,
    session_runtime::{ConcurrencySettings, ExecutionLane},
    traits::{ExecutionPermitPool, ExecutionPermitRequest},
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

/// Detects Hermes at the given fake CLI (the shared fixture when `None`).
struct FakeHermes(Option<PathBuf>);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness");
        let bin = self.0.clone().unwrap_or(fixture);
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(bin),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A flow of `steps` (`[id, agent, extra step fields]`), each step's agent fed by the one before;
/// the fields under `node` go on the step's agent node.
fn flow(id: &str, steps: &[(&str, &str, Value)]) -> TestResult<Value> {
    let mut turns = Vec::new();
    let (mut agents, mut links) = (Vec::new(), Vec::new());
    let mut from = ("start".to_owned(), "out");
    for (i, (step, agent, extra)) in steps.iter().enumerate() {
        let mut turn = json!({"id": step, "order_index": i + 1, "title": step, "description": "", "output_kind": "Any"});
        let node = format!("n_{step}");
        let mut agent = json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": step, "position": {"x": i, "y": 0}});
        for (k, v) in extra.as_object().into_iter().flatten() {
            match (k.as_str(), v.as_object()) {
                ("node", Some(fields)) => fields.iter().for_each(|(f, v)| agent[f] = v.clone()),
                _ => turn[k] = v.clone(),
            }
        }
        turns.push(turn);
        agents.push(agent);
        links.push(json!({"id": format!("e_{step}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node, "text");
    }
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "inputs": [], "loops": [], "agents": agents, "connections": links,
    }))?;
    Ok(serde_json::to_value(
        TurnRoundFlowEngine.compile_config_to_graph(&config)?,
    )?)
}

async fn boot(data: &Path, ws: &Path, flows: Vec<Value>) -> TestResult<(RunningDaemon, Value)> {
    boot_with(data, ws, flows, None).await
}

async fn boot_with(
    data: &Path,
    ws: &Path,
    flows: Vec<Value>,
    cli: Option<PathBuf>,
) -> TestResult<(RunningDaemon, Value)> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let agents = [
        ("agt_ok", "Go"),
        ("agt_slow", "#fake sleep_ms=1500\nGo"),
        ("agt_cards", "MAKE_CARDS"),
        ("agt_qa", "QA_VERDICT"),
    ];
    for (id, prompt) in agents {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    for graph in flows {
        assert_eq!(
            send(&d, Method::POST, "/api/flows", graph).await?.0,
            StatusCode::CREATED
        );
    }
    let body = json!({"name": "P", "description": "", "root_path": ws});
    let (st, project) = send(&d, Method::POST, "/api/projects", body).await?;
    assert_eq!(st, StatusCode::CREATED);
    Ok((d, project["id"].clone()))
}

async fn launch(d: &RunningDaemon, project: &Value, flow_id: &str) -> TestResult<Session> {
    launch_with(d, project, flow_id, json!({})).await
}

/// Launches `flow_id` with the request fields of `extra` laid over the plain request.
async fn launch_with(
    d: &RunningDaemon,
    project: &Value,
    flow_id: &str,
    extra: Value,
) -> TestResult<Session> {
    let mut req = json!({"project_id": project, "flow_id": flow_id, "title": flow_id, "brief": "Goal", "yolo_enabled": false, "turns": []});
    for (k, v) in extra.as_object().into_iter().flatten() {
        req[k] = v.clone();
    }
    let (st, body) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    Ok(serde_json::from_value(body)?)
}

/// Polls the session until every turn has the wanted status.
async fn wait_turns(d: &RunningDaemon, s: &Session, want: &[TurnStatus]) -> TestResult<Session> {
    for _ in 0..300 {
        let (_, body) = send(
            d,
            Method::GET,
            &format!("/api/sessions/{}", s.id),
            Value::Null,
        )
        .await?;
        let session: Session = serde_json::from_value(body)?;
        if session
            .turns
            .iter()
            .map(|t| t.status)
            .eq(want.iter().copied())
        {
            return Ok(session);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (_, body) = send(
        d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    Err(format!("turns never reached {want:?}: {}", body["turns"]).into())
}

/// Polls the session until the driver has ended it `Completed`.
async fn wait_completed(d: &RunningDaemon, s: &Session) -> TestResult<Session> {
    let uri = format!("/api/sessions/{}", s.id);
    let mut status = Value::Null;
    for _ in 0..300 {
        let (_, body) = send(d, Method::GET, &uri, Value::Null).await?;
        status = body["status"].clone();
        if status == json!(SessionStatus::Completed) {
            return Ok(serde_json::from_value(body)?);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the session never completed: {status}").into())
}

async fn log_and_checkpoints(
    d: &RunningDaemon,
    ws: &Path,
    s: &Session,
) -> TestResult<(Vec<SessionEvent>, Vec<SessionCheckpoint>)> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 1000).await?;
    let events = events.into_iter().filter_map(|e| match e.payload {
        EventPayload::Session(ev) => Some(ev),
        EventPayload::Run(_) => None,
    });
    Ok((events.collect(), store.db().list_checkpoints(&s.id).await?))
}

#[tokio::test]
async fn steps_progress_in_order_and_prerequisites_hold() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let flows = vec![
        flow(
            "flw_two",
            &[
                (
                    "s1",
                    "agt_ok",
                    json!({"output_name": "spec", "output_kind": "Text"}),
                ),
                ("s2", "agt_ok", json!({"prerequisite_outputs": ["spec"]})),
            ],
        )?,
        flow(
            "flw_pre",
            &[("s1", "agt_ok", json!({"prerequisite_outputs": ["missing"]}))],
        )?,
    ];
    let (d, project) = boot(data.path(), ws.path(), flows).await?;
    let two = launch(&d, &project, "flw_two").await?;
    let done = wait_completed(&d, &two).await?;
    assert_eq!(
        done.turns.iter().map(|t| t.status).collect::<Vec<_>>(),
        [TurnStatus::Done, TurnStatus::Done]
    );
    // `Completed` is stored before the finish event is written: wait for that event.
    let mut read = log_and_checkpoints(&d, ws.path(), &two).await?;
    for _ in 0..100 {
        if read
            .0
            .iter()
            .any(|e| matches!(e, SessionEvent::SessionFinished { .. }))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        read = log_and_checkpoints(&d, ws.path(), &two).await?;
    }
    let (events, cps) = read;
    let order: Vec<String> = events
        .iter()
        .filter_map(|e| {
            if let SessionEvent::TurnStarted { step_id, .. } = e {
                return Some(format!("start {step_id}"));
            }
            if let SessionEvent::TurnFinished { status, .. } = e {
                return Some(format!("{status:?}"));
            }
            matches!(e, SessionEvent::SessionFinished { .. }).then(|| "finished".to_owned())
        })
        .collect();
    assert_eq!(order, ["start s1", "Done", "start s2", "Done", "finished"]);
    assert!(cps.iter().all(|c| c.state == CardExecutionState::Succeeded
        && c.run_id.is_some()
        && c.card_id.is_none()));
    let uri = format!("/api/sessions/{}/turns/{}", two.id, done.turns[0].id);
    let (st, body) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(st, StatusCode::OK);
    let turn: SessionTurn = serde_json::from_value(body)?;
    assert_eq!(turn.outputs.first().map(|o| o.label.as_str()), Some("spec"));
    assert!(!turn.agents.is_empty());

    // A prerequisite no earlier step outputs is refused at launch.
    let req = json!({"project_id": project, "flow_id": "flw_pre", "title": "pre", "brief": "Goal", "yolo_enabled": false, "turns": []});
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("missing"), "{body}");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_rejected_output_fails_the_turn_and_retry_opens_the_next_attempt() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let flows = vec![flow(
        "flw_data",
        &[("s1", "agt_ok", json!({"output_kind": "Data"}))],
    )?];
    let (d, project) = boot(data.path(), ws.path(), flows).await?;
    let s = launch(&d, &project, "flw_data").await?;
    let failed = wait_turns(&d, &s, &[TurnStatus::Failed]).await?;
    let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    assert_eq!(cps.len(), 1);
    assert_eq!(cps[0].state, CardExecutionState::Failed);
    let attempts: Vec<u32> = cps[0]
        .output_validation
        .iter()
        .map(|r| r.attempt.get())
        .collect();
    assert_eq!(attempts, [1, 2], "one repair before the turn fails");

    let uri = format!("/api/sessions/{}/turns/{}/retry", s.id, failed.turns[0].id);
    let (st, body) = send(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let opened: Vec<SessionCheckpoint> = serde_json::from_value(body)?;
    assert_eq!(
        opened
            .iter()
            .map(|c| (c.attempt.get(), c.state))
            .collect::<Vec<_>>(),
        [(2, CardExecutionState::Pending)]
    );
    wait_turns(&d, &s, &[TurnStatus::Failed]).await?;
    let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let states: Vec<_> = cps.iter().map(|c| (c.attempt.get(), c.state)).collect();
    assert_eq!(
        states,
        [
            (1, CardExecutionState::Failed),
            (2, CardExecutionState::Failed)
        ]
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_card_waits_for_the_card_it_depends_on() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let flows = vec![flow(
        "flw_cards",
        &[
            ("plan", "agt_slow", json!({})),
            (
                "build",
                "agt_ok",
                json!({"step_mode": "per_card_loop", "max_parallel_cards": 2}),
            ),
        ],
    )?];
    let (d, project) = boot(data.path(), ws.path(), flows).await?;
    let s = launch(&d, &project, "flw_cards").await?;
    for (code, deps) in [("C-1", json!([])), ("C-2", json!(["C-1"]))] {
        let card = json!({"code": code, "title": code, "brief": "", "column": "Backlog", "group_name": null, "tags": [], "depends_on_codes": deps, "assigned_agent_name": null});
        let (st, body) = send(
            &d,
            Method::POST,
            &format!("/api/sessions/{}/cards", s.id),
            card,
        )
        .await?;
        assert!(st.is_success(), "{body}");
    }
    let done = wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::Done]).await?;
    assert!(done.cards.iter().all(|c| c.column == BoardColumn::Done));
    let (events, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    assert_eq!(cps.iter().filter(|c| c.card_id.is_some()).count(), 2);
    let first = done
        .cards
        .iter()
        .find(|c| c.code == "C-1")
        .map(|c| c.id.clone());
    let moved = events.iter().position(
        |e| matches!(e, SessionEvent::CardMoved { card_id, .. } if Some(card_id) == first.as_ref()),
    );
    let last_run = events
        .iter()
        .rposition(|e| matches!(e, SessionEvent::StepRunStarted { .. }));
    assert!(
        moved.is_some() && moved < last_run,
        "C-2 starts only after C-1 is done"
    );
    d.shutdown().await;
    Ok(())
}

/// The text every node of the session's step runs printed, one entry per run.
async fn run_texts(
    d: &RunningDaemon,
    ws: &Path,
    s: &Session,
) -> TestResult<Vec<(Vec<String>, String)>> {
    let (events, _) = log_and_checkpoints(d, ws, s).await?;
    let mut out = Vec::new();
    for e in events {
        let SessionEvent::StepRunStarted { run_id, .. } = e else {
            continue;
        };
        let (st, body) = send(d, Method::GET, &format!("/api/runs/{run_id}"), Value::Null).await?;
        assert_eq!(st, StatusCode::OK, "{body}");
        let nodes = body["nodes"].as_array().cloned().unwrap_or_default();
        let ran: Vec<String> = (nodes.iter())
            .filter(|n| n["status"] != "Pending" && n["status"] != "Skipped")
            .filter_map(|n| n["node_id"].as_str().map(str::to_owned))
            .collect();
        out.push((ran, body["nodes"].to_string()));
    }
    Ok(out)
}

#[cfg(unix)]
#[tokio::test]
async fn brief_card_repair_and_project_instruction_reach_the_prompt() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // A CLI that prints every argument it gets: its system prompt and its prompt.
    let cli = bin.path().join("hermes-echo");
    std::fs::write(
        &cli,
        "#!/bin/sh\nsleep 1\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done\n",
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let flows = vec![flow(
        "flw_ctx",
        &[
            ("plan", "agt_ok", json!({})),
            (
                "build",
                "agt_ok",
                json!({"step_mode": "per_card_loop", "output_kind": "Data"}),
            ),
        ],
    )?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let patch = json!({"name": null, "description": null, "asset_output_subdir": null, "linked_folders": null,
        "core_instruction": "## Rules\nPROJECT_RULE_7"});
    let uri = format!("/api/projects/{}", project.as_str().unwrap_or_default());
    let (st, body) = send(&d, Method::PATCH, &uri, patch).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let s = launch_with(&d, &project, "flw_ctx", json!({"brief": "SESSION_BRIEF_7"})).await?;
    let card = json!({"code": "C-1", "title": "CARD_TITLE_7", "brief": "CARD_BRIEF_7", "column": "Backlog", "group_name": null, "tags": [], "depends_on_codes": [], "assigned_agent_name": null});
    let (st, body) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cards", s.id),
        card,
    )
    .await?;
    assert!(st.is_success(), "{body}");
    // The card's repair fails too: the card is Blocked and holds no step, and with nothing
    // else left the session waits for the person on the build step, naming it (WORK-06).
    let held = wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::WaitingForYou]).await?;
    assert_eq!(held.status, SessionStatus::NeedsYou);
    let build = held.turns.last().ok_or("no build turn")?;
    assert!(
        (build.activity.iter()).any(|i| i.text.contains("cannot go on: C-1")),
        "{:?}",
        build.activity
    );
    let runs = run_texts(&d, ws.path(), &s).await?;
    assert_eq!(runs.len(), 3, "plan, build and its repair");
    for (_, text) in &runs {
        assert!(text.contains("SESSION_BRIEF_7"), "brief missing: {text}");
        assert!(
            text.contains("PROJECT_RULE_7"),
            "instruction missing: {text}"
        );
    }
    let card_runs = &runs[1..];
    assert!(
        card_runs
            .iter()
            .all(|(_, t)| t.contains("CARD_TITLE_7") && t.contains("CARD_BRIEF_7"))
    );
    assert!(!runs[1].1.contains("Fix your last output"));
    assert!(
        runs[2].1.contains("Fix your last output"),
        "repair missing: {}",
        runs[2].1
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_disabled_node_does_not_run_and_hands_its_input_on() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_off", "name": "flw_off", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "s1", "order_index": 1, "title": "s1", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": [],
        "agents": [
            {"node_id": "n_a", "label": "n_a", "agent_id": "agt_ok", "turn_id": "s1", "position": {"x": 1, "y": 0}},
            {"node_id": "n_b", "label": "n_b", "agent_id": "agt_ok", "turn_id": "s1", "position": {"x": 2, "y": 0}},
        ],
        "connections": [
            {"id": "e_a", "from_node": "start", "from_port": "out", "to_node": "n_a", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
            {"id": "e_b", "from_node": "n_a", "from_port": "text", "to_node": "n_b", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
        ],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    let (d, project) = boot(data.path(), ws.path(), vec![graph]).await?;
    let off = json!({"node_overrides": [{"node_id": "n_a", "changes": {"enabled": false}}]});
    let s = launch_with(&d, &project, "flw_off", off).await?;
    wait_turns(&d, &s, &[TurnStatus::Done]).await?;
    let runs = run_texts(&d, ws.path(), &s).await?;
    let ran: Vec<&String> = runs.iter().flat_map(|(ran, _)| ran).collect();
    assert!(ran.iter().any(|n| n.as_str() == "n_b"), "{ran:?}");
    assert!(!ran.iter().any(|n| n.as_str() == "n_a"), "{ran:?}");
    d.shutdown().await;
    Ok(())
}

/// Every node of a three-node step: `n_c` is off in the flow file.
fn three_node_flow() -> TestResult<Value> {
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_three", "name": "flw_three", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "s1", "order_index": 1, "title": "s1", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": [],
        "agents": [
            {"node_id": "n_a", "label": "n_a", "agent_id": "agt_ok", "turn_id": "s1", "position": {"x": 1, "y": 0}},
            {"node_id": "n_b", "label": "n_b", "agent_id": "agt_slow", "turn_id": "s1", "position": {"x": 2, "y": 0}},
            {"node_id": "n_c", "label": "n_c", "agent_id": "agt_cards", "turn_id": "s1", "position": {"x": 3, "y": 0}, "enabled": false},
        ],
        "connections": [
            {"id": "e_a", "from_node": "start", "from_port": "out", "to_node": "n_a", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
            {"id": "e_b", "from_node": "n_a", "from_port": "text", "to_node": "n_b", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
            {"id": "e_c", "from_node": "n_b", "from_port": "text", "to_node": "n_c", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
        ],
    }))?;
    Ok(serde_json::to_value(
        TurnRoundFlowEngine.compile_config_to_graph(&config)?,
    )?)
}

#[tokio::test]
async fn the_launch_set_decides_which_nodes_run_and_a_stale_write_is_refused() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path(), vec![three_node_flow()?]).await?;
    // n_a is off in the launch form; n_c, off in the flow, is turned back on by the session.
    let req = json!({"disabled_node_ids": ["n_a"],
        "node_overrides": [{"node_id": "n_c", "changes": {"enabled": true}}]});
    let s = launch_with(&d, &project, "flw_three", req).await?;
    wait_turns(&d, &s, &[TurnStatus::Done]).await?;
    // The version is read once the driver ended the session: its finish is its last write.
    let done = wait_completed(&d, &s).await?;
    let runs = run_texts(&d, ws.path(), &s).await?;
    let ran: Vec<&str> = runs
        .iter()
        .flat_map(|(r, _)| r)
        .map(String::as_str)
        .collect();
    assert!(!ran.contains(&"n_a"), "{ran:?}");
    assert!(ran.contains(&"n_b") && ran.contains(&"n_c"), "{ran:?}");

    // A write against the version read before another write is refused with the current one.
    let patch = |version: i64, title: &str| -> TestResult<Request<Body>> {
        Ok(Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/sessions/{}", s.id))
            .header(header::HOST, d.addr().to_string())
            .header(header::ORIGIN, d.origin())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::IF_MATCH, version.to_string())
            .body(Body::from(serde_json::to_vec(&json!({"title": title}))?))?)
    };
    let version = done.updated_at_utc_ms;
    let first = d.router().oneshot(patch(version, "First")?).await?;
    assert_eq!(first.status(), StatusCode::OK);
    let stale = d.router().oneshot(patch(version, "Second")?).await?;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let body: Value = serde_json::from_slice(&to_bytes(stale.into_body(), 1 << 20).await?)?;
    assert!(body.to_string().contains("stale_version"), "{body}");
    let (_, now) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    assert_eq!(now["title"], "First");
    d.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_concurrent_wakes_run_a_unit_once() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let flows = vec![flow(
        "flw_data",
        &[("s1", "agt_ok", json!({"output_kind": "Data"}))],
    )?];
    let (d, project) = boot(data.path(), ws.path(), flows).await?;
    let s = launch(&d, &project, "flw_data").await?;
    wait_turns(&d, &s, &[TurnStatus::Failed]).await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let failed = cps.first().ok_or("no checkpoint")?.clone();
    // What a retry asks for, then two wakes at once.
    store
        .db()
        .save_checkpoint(&SessionCheckpoint {
            attempt: NonZeroU32::MIN.saturating_add(1),
            state: CardExecutionState::Pending,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            ..failed
        })
        .await?;
    let wake = || {
        let (drivers, store) = (d.state().session_drivers.clone(), Arc::clone(&store));
        let (runs, sid) = (Arc::clone(&d.state().run_manager), s.id.clone());
        tokio::spawn(async move { drivers.ensure(store, runs, sid).await })
    };
    let (a, b) = (wake(), wake());
    a.await?;
    b.await?;
    for _ in 0..300 {
        let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
        if cps
            .iter()
            .any(|c| c.attempt.get() == 2 && c.state == CardExecutionState::Failed)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let started = events
        .iter()
        .filter(|e| matches!(e, SessionEvent::StepRunStarted { .. }))
        .count();
    assert_eq!(
        started, 4,
        "two runs (one repair) per attempt, attempt 2 once"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_stopped_daemons_running_checkpoint_fails_at_boot_and_retry_is_accepted() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let flows = vec![flow("flw_one", &[("s1", "agt_ok", json!({}))])?];
    let (d, project) = boot(data.path(), ws.path(), flows).await?;
    let s = launch(&d, &project, "flw_one").await?;
    wait_completed(&d, &s).await?;
    // Leave the store as a daemon stopped mid-step would: attempt 2 running, its turn too.
    let store = d.state().workspaces.open(ws.path()).await?;
    let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let done = cps.first().ok_or("no checkpoint")?.clone();
    store
        .db()
        .save_checkpoint(&SessionCheckpoint {
            attempt: NonZeroU32::MIN.saturating_add(1),
            state: CardExecutionState::Running,
            run_id: Some(RunId::new("run_gone")),
            ..done
        })
        .await?;
    let mut session = store.db().get_session(&s.id, None).await?.ok_or("gone")?;
    let read = session.updated_at_utc_ms;
    session.turns[0].status = TurnStatus::Running;
    store.db().update_session(&session, read).await?;
    drop(store);
    d.shutdown().await;

    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(None))).await?;
    // The boot step failed it already: a read shows the turn failed, with Retry to offer.
    let uri = format!("/api/sessions/{}", s.id);
    let (_, body) = send(&d, Method::GET, &uri, Value::Null).await?;
    let read: Session = serde_json::from_value(body)?;
    assert_eq!(read.turns[0].status, TurnStatus::Failed);
    let uri = format!("/api/sessions/{}/turns/{}/retry", s.id, s.turns[0].id);
    let (st, body) = send(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let opened: Vec<SessionCheckpoint> = serde_json::from_value(body)?;
    assert_eq!(
        opened.iter().map(|c| c.attempt.get()).collect::<Vec<_>>(),
        [3]
    );
    let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let interrupted = cps
        .iter()
        .find(|c| c.attempt.get() == 2)
        .ok_or("no attempt 2")?;
    assert_eq!(interrupted.state, CardExecutionState::Failed);
    wait_completed(&d, &s).await?;
    d.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_cards_step_fills_the_board_and_the_per_card_step_runs_per_card() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // Prints two cards when its agent asks for them, `done` otherwise.
    let cli = bin.path().join("hermes-cards");
    let cards = r#"[{"code":"K-1","title":"One","brief":"First"},{"code":"K-2","title":"Two","brief":"Second"}]"#;
    std::fs::write(
        &cli,
        format!(
            "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{cards}' ;; *) echo done ;; esac\n"
        ),
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let flows = vec![flow(
        "flw_board",
        &[
            ("plan", "agt_cards", json!({"output_kind": "Cards"})),
            ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
        ],
    )?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch(&d, &project, "flw_board").await?;
    let mut per_card = Vec::new();
    for _ in 0..300 {
        let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
        per_card = cps.into_iter().filter(|c| c.card_id.is_some()).collect();
        if per_card.len() == 2
            && per_card
                .iter()
                .all(|c| c.state == CardExecutionState::Succeeded)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (_, body) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    let session: Session = serde_json::from_value(body)?;
    let mut codes: Vec<&str> = session.cards.iter().map(|c| c.code.as_str()).collect();
    codes.sort_unstable();
    assert_eq!(codes, ["K-1", "K-2"], "{:?}", session.turns[0].activity);
    assert_eq!(session.turns[0].status, TurnStatus::Done);
    let ran: std::collections::BTreeSet<_> =
        per_card.iter().filter_map(|c| c.card_id.clone()).collect();
    assert_eq!(ran.len(), 2, "{per_card:?}");
    assert!(
        per_card
            .iter()
            .all(|c| c.state == CardExecutionState::Succeeded)
    );
    d.shutdown().await;
    Ok(())
}

/// A build step and a per-card QA step that answers `verdict`, over C-1 and C-2 (which needs
/// C-1). Waits for the held build turn, adds the cards and returns once both turns are done.
#[cfg(unix)]
async fn review_cards(
    verdict: &str,
) -> TestResult<(Session, Vec<SessionEvent>, Vec<SessionCheckpoint>)> {
    use std::os::unix::fs::PermissionsExt;
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli = bin.path().join("hermes-qa");
    std::fs::write(
        &cli,
        format!("#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) echo {verdict} ;; *) echo done ;; esac\n"),
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let qa = json!({"step_mode": "per_card_loop", "output_kind": "Verdict"});
    let flows = vec![flow(
        "flw_qa",
        &[
            ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
            ("qa", "agt_cards", qa),
        ],
    )?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch_with(&d, &project, "flw_qa", json!({"max_rounds": 1})).await?;
    // With no cards the build turn waits: a hold, not a finished turn.
    let mut held = false;
    for _ in 0..100 {
        let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
        held = events.iter().any(|e| {
            matches!(e, SessionEvent::TurnHeld { turn_id, .. } if turn_id.as_ref() == Some(&s.turns[0].id))
        });
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, SessionEvent::TurnFinished { .. })),
            "{events:?}"
        );
        if held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(held, "the build turn never held");
    for (code, deps) in [("C-1", json!([])), ("C-2", json!(["C-1"]))] {
        let card = json!({"code": code, "title": code, "brief": "", "column": "Backlog", "group_name": null, "tags": [], "depends_on_codes": deps, "assigned_agent_name": null});
        let uri = format!("/api/sessions/{}/cards", s.id);
        let (st, body) = send(&d, Method::POST, &uri, card).await?;
        assert!(st.is_success(), "{body}");
    }
    let done = wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::Done]).await?;
    let (events, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    assert!(!events.iter().any(|e| matches!(
        e,
        SessionEvent::TurnFinished {
            status: TurnStatus::WaitingForYou,
            ..
        }
    )));
    d.shutdown().await;
    Ok((done, events, cps))
}

#[cfg(unix)]
#[tokio::test]
async fn an_approving_verdict_moves_the_card_to_done_and_a_rejection_sends_it_back() -> TestResult {
    let card = |s: &Session, code: &str| s.cards.iter().find(|c| c.code == code).cloned();
    let (s, _, cps) = review_cards("approved").await?;
    assert!(s.cards.iter().all(|c| c.column == BoardColumn::Done));
    let c2 = card(&s, "C-2").ok_or("no C-2")?.id;
    assert!(cps.iter().any(|c| c.card_id.as_ref() == Some(&c2)));
    let qa: Vec<_> = cps.iter().filter(|c| c.turn_id == s.turns[1].id).collect();
    assert_eq!(qa.len(), 2);
    assert!(qa.iter().all(|c| c.verdict_approved == Some(true)));

    let (s, _, cps) = review_cards("rejected").await?;
    assert!(s.cards.iter().all(|c| c.column != BoardColumn::Done));
    let (c1, c2) = (
        card(&s, "C-1").ok_or("no C-1")?,
        card(&s, "C-2").ok_or("no C-2")?,
    );
    assert_eq!(c1.sent_back_count, 1);
    assert!(!cps.iter().any(|c| c.card_id.as_ref() == Some(&c2.id)));
    let qa = cps.iter().find(|c| c.turn_id == s.turns[1].id);
    assert_eq!(qa.and_then(|c| c.verdict_approved), Some(false));
    Ok(())
}

/// A fake CLI that prints two cards for a Cards step, `rejected` for a review and `done`
/// otherwise; `others` runs before that last answer.
#[cfg(unix)]
fn cards_cli(dir: &Path, others: &str) -> TestResult<PathBuf> {
    let cards = r#"[{"code":"K-1","title":"One","brief":"First"},{"code":"K-2","title":"Two","brief":"Second"}]"#;
    factory_cli(dir, cards, "rejected", others)
}

/// A fake CLI that prints `cards` for a Cards step, `verdict` for a review and `done` otherwise.
#[cfg(unix)]
fn factory_cli(dir: &Path, cards: &str, verdict: &str, others: &str) -> TestResult<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let cli = dir.join("hermes-factory");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{cards}' ;; *QA_VERDICT*) echo {verdict} ;; *) {others} echo done ;; esac\n"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    Ok(cli)
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_pass_stops_its_runs_and_fails_their_turn() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // The first card's run ends after 2 s, the second runs until it is cancelled.
    let first = bin.path().join("first");
    let slow = format!(
        "if mkdir '{}' 2>/dev/null; then sleep 2; else sleep 30; fi;",
        first.display()
    );
    let cli = cards_cli(bin.path(), &slow)?;
    let flows = vec![flow(
        "flw_stop",
        &[
            ("plan", "agt_cards", json!({"output_kind": "Cards"})),
            ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
        ],
    )?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch(&d, &project, "flw_stop").await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    let build = s.turns[1].id.clone();
    let mut both = false;
    for _ in 0..200 {
        let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
        both = 2 == events
            .iter()
            .filter(
                |e| matches!(e, SessionEvent::StepRunStarted { turn_id, .. } if turn_id == &build),
            )
            .count();
        if both {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(both, "both cards never started");
    // Recording the first card's finished run now fails, which fails the driver's pass.
    sqlx::query("CREATE TRIGGER refuse BEFORE INSERT ON events WHEN NEW.payload_json LIKE '%step_run_finished%' BEGIN SELECT RAISE(ABORT, 'refused'); END")
        .execute(store.db().pool())
        .await?;
    let failed = wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::Failed]).await?;
    let (events, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let units: Vec<_> = cps.iter().filter(|c| c.turn_id == build).collect();
    assert_eq!(units.len(), 2);
    assert!(
        units.iter().all(|c| c.state == CardExecutionState::Failed),
        "{units:?}"
    );
    assert!(events.iter().any(|e| matches!(e, SessionEvent::TurnFinished { turn_id, status: TurnStatus::Failed } if turn_id == &build)));
    assert!(
        failed.turns[1]
            .activity
            .iter()
            .any(|a| a.text.contains("Interrupted"))
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_removed_turn_never_shifts_the_steps_of_the_others() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let flows = vec![flow(
        "flw_three",
        &[
            ("first", "agt_ok", json!({})),
            ("cards", "agt_ok", json!({"step_mode": "per_card_loop"})),
            ("last", "agt_ok", json!({})),
        ],
    )?];
    let (d, project) = boot(data.path(), ws.path(), flows).await?;
    let s = launch(&d, &project, "flw_three").await?;
    let waiting = [
        TurnStatus::Done,
        TurnStatus::WaitingForYou,
        TurnStatus::Pending,
    ];
    wait_turns(&d, &s, &waiting).await?;
    // Paired by position, `last` would now run as the per-card step and wait for cards.
    let uri = format!("/api/sessions/{}/turns/{}", s.id, s.turns[1].id);
    let (st, body) = send(&d, Method::DELETE, &uri, Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::Done]).await?;
    let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let last: Vec<_> = cps.iter().filter(|c| c.turn_id == s.turns[2].id).collect();
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].card_id, None);
    d.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_planning_step_runs_once_and_a_rejecting_review_stops_at_the_round_limit() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli = cards_cli(bin.path(), "")?;
    let flows = vec![flow(
        "flw_factory",
        &[
            ("plan", "agt_cards", json!({"output_kind": "Cards"})),
            ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
            ("qa", "agt_qa", json!({"output_kind": "Verdict"})),
            ("ship", "agt_ok", json!({})),
        ],
    )?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch_with(&d, &project, "flw_factory", json!({"max_rounds": 2})).await?;
    let mut ended = None;
    for _ in 0..300 {
        let (_, body) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{}", s.id),
            Value::Null,
        )
        .await?;
        let read: Session = serde_json::from_value(body)?;
        if read.status == SessionStatus::StoppedAtLimit {
            ended = Some(read);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let ended = ended.ok_or("the session never stopped at its round limit")?;
    let (events, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let ran = |i: usize| cps.iter().filter(|c| c.turn_id == s.turns[i].id).count();
    // Planned once, built per card in both rounds, reviewed twice, never shipped.
    assert_eq!([ran(0), ran(1), ran(2), ran(3)], [1, 4, 2, 0]);
    let mut codes: Vec<_> = ended.cards.iter().map(|c| c.code.as_str()).collect();
    codes.sort_unstable();
    assert_eq!(codes, ["K-1", "K-2"]);
    assert!(ended.cards.iter().all(|c| c.sent_back_count == 2));
    assert!(events.iter().any(|e| matches!(
        e,
        SessionEvent::SessionFinished {
            status: SessionStatus::StoppedAtLimit
        }
    )));
    // A card in Human review after the stop, then written through the board (an edit that
    // changes nothing: the card is not on the Backlog), keeps the status the driver ended the
    // session with.
    let store = d.state().workspaces.open(ws.path()).await?;
    let card = &ended.cards[0];
    support::set_card_column(&store, &s.id, &card.id, BoardColumn::HumanReview).await?;
    let uri = format!("/api/sessions/{}/cards/{}", s.id, card.id);
    let (st, body) = send(&d, Method::PATCH, &uri, json!({})).await?;
    assert!(st.is_success(), "{body}");
    let (_, body) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    assert_eq!(body["status"], json!("StoppedAtLimit"));
    // Deleting a turn after the stop does not reopen the session either.
    let last = ended.turns.last().map_or_default(|t| t.id.to_string());
    let uri = format!("/api/sessions/{}/turns/{last}", s.id);
    let (st, body) = send(&d, Method::DELETE, &uri, Value::Null).await?;
    assert!(st.is_success(), "{body}");
    assert_eq!(body["status"], json!("StoppedAtLimit"));
    d.shutdown().await;
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_card_unblocked_after_an_approving_review_leaves_the_session_completed() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cards = r#"[{"code":"C-1","title":"One","brief":"First"},{"code":"C-2","title":"Two","brief":"Second","depends_on_codes":["C-1"]}]"#;
    let cli = factory_cli(bin.path(), cards, "approved", "")?;
    let flows = vec![flow(
        "flw_factory",
        &[
            ("plan", "agt_cards", json!({"output_kind": "Cards"})),
            ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
            ("qa", "agt_qa", json!({"output_kind": "Verdict"})),
            ("ship", "agt_ok", json!({})),
        ],
    )?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch_with(&d, &project, "flw_factory", json!({"max_rounds": 1})).await?;
    let mut finished = false;
    for _ in 0..300 {
        let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
        finished = events
            .iter()
            .any(|e| matches!(e, SessionEvent::SessionFinished { .. }));
        if finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(finished, "the session never finished");
    let (_, body) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    let read: Session = serde_json::from_value(body)?;
    assert_eq!(read.status, SessionStatus::Completed);
    assert!(
        read.turns.iter().all(|t| t.status == TurnStatus::Done),
        "{:?}",
        read.turns
    );
    assert_eq!(read.cards.len(), 2);
    assert!(read.cards.iter().all(|c| c.column == BoardColumn::Done));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_session_whose_turns_name_no_step_pairs_them_by_position() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let flows = vec![flow(
        "flw_old",
        &[
            ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
            ("last", "agt_ok", json!({})),
        ],
    )?];
    let (d, project) = boot(data.path(), ws.path(), flows).await?;
    let s = launch(&d, &project, "flw_old").await?;
    wait_turns(&d, &s, &[TurnStatus::WaitingForYou, TurnStatus::Pending]).await?;
    // Written as a session launched before turns named their step.
    let store = d.state().workspaces.open(ws.path()).await?;
    let mut old = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    let read = old.updated_at_utc_ms;
    old.turns.iter_mut().for_each(|t| t.step_id = None);
    store.db().update_session(&old, read).await?;
    let card = json!({"code": "C-1", "title": "C-1", "brief": "", "column": "Backlog", "group_name": null, "tags": [], "depends_on_codes": [], "assigned_agent_name": null});
    let (st, body) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cards", s.id),
        card,
    )
    .await?;
    assert!(st.is_success(), "{body}");
    wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::Done]).await?;
    let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let ran = |i: usize| cps.iter().filter(|c| c.turn_id == s.turns[i].id).count();
    assert_eq!([ran(0), ran(1)], [1, 1]);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_node_held_in_line_gets_a_queue_wait_span_of_its_waited_time() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let flows = vec![flow("flw_line", &[("s1", "agt_ok", json!({}))])?];
    let (d, project) = boot(data.path(), ws.path(), flows).await?;
    // One place in all, taken by someone else: the session's node waits in line for it.
    let pool = Arc::clone(&d.state().concurrency);
    pool.set_settings(ConcurrencySettings {
        global_max_workers: NonZeroU32::MIN,
        ..ConcurrencySettings::default()
    });
    let other = pool
        .acquire(ExecutionPermitRequest {
            run_id: RunId::new("run-other"),
            node_id: NodeId::new("n_other"),
            session_id: None,
            top_session_id: None,
            harness_id: HarnessId::new("Hermes"),
            local_model: false,
            lane: ExecutionLane::Normal,
            bypass: None,
            exclusive_items: Vec::new(),
        })
        .await?;
    let s = launch(&d, &project, "flw_line").await?;
    tokio::time::sleep(Duration::from_millis(700)).await;
    drop(other);
    let done = wait_turns(&d, &s, &[TurnStatus::Done]).await?;
    let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let waited: Vec<i64> = events
        .iter()
        .filter_map(|e| {
            let SessionEvent::NodeQueueAdmitted { waited_ms, .. } = e else {
                return None;
            };
            i64::try_from(*waited_ms).ok()
        })
        .collect();
    let spans: Vec<_> = (done.timeline.iter())
        .filter(|t| t.kind == TimelineSpanKind::QueueWait)
        .collect();
    assert_eq!(spans.len(), 1, "{:?}", done.timeline);
    let span = spans.first().ok_or("no span")?;
    assert_eq!(waited, [span.end_utc_ms - span.start_utc_ms]);
    assert!(waited.iter().all(|w| *w >= 600), "{waited:?}");
    assert_eq!(span.turn_id.as_ref(), done.turns.first().map(|t| &t.id));
    assert_eq!(span.agent_name, "agt_ok");
    d.shutdown().await;
    Ok(())
}

/// New-session defaults are resolved once at launch: the user's cards at once (3) and
/// auto-decide default when the project and the flow set none, then the project's (1 card,
/// its own switches) once it sets them; a session already launched keeps what it started with.
#[cfg(unix)]
#[tokio::test]
async fn new_sessions_take_cards_at_once_and_auto_decide_from_the_launch_defaults() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // A Git workspace: its cards run side by side (a folder without Git takes turns).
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
        let ok = std::process::Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .arg("-C")
            .arg(ws.path())
            .args(args)
            .status()?
            .success();
        assert!(ok, "git {args:?} failed");
    }
    let (marks, counts) = (bin.path().join("marks"), bin.path().join("counts"));
    let want = bin.path().join("want");
    std::fs::create_dir(&marks)?;
    // Each card run counts the runs in flight while it works. It first waits (up to 20 s, a
    // bound against a hang only) until as many runs as the launch allows are in flight, so a
    // late start on a loaded machine cannot make the count smaller; then it holds its mark 1 s
    // so a run beyond the limit would be counted.
    let (m, c, w) = (marks.display(), counts.display(), want.display());
    let others = format!(
        "touch {m}/$$; i=0; while [ $(ls {m} | wc -l) -lt $(cat {w}) ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i+1)); done; sleep 1; ls {m} | wc -l >> {c}; rm {m}/$$;"
    );
    let cards = r#"[{"code":"K-1","title":"One","brief":"1"},{"code":"K-2","title":"Two","brief":"2"},{"code":"K-3","title":"Three","brief":"3"}]"#;
    let cli = factory_cli(bin.path(), cards, "approved", &others)?;
    let flows = vec![flow(
        "flw_defaults",
        &[
            ("plan", "agt_cards", json!({"output_kind": "Cards"})),
            ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
        ],
    )?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let user_yolo = json!({"auto_resolve_gates": ["approve_card"]});
    let user = json!({"default_max_parallel_cards": 3, "default_yolo": user_yolo});
    assert_eq!(
        send(&d, Method::PATCH, "/api/settings", user).await?.0,
        StatusCode::OK
    );
    let project_yolo = json!({"auto_resolve_gates": ["select_items"]});
    let overrides = json!({"settings": {"yolo": project_yolo, "preferences": {"default_max_parallel_cards": 1}}});
    let mut first = None;
    // The first launch leaves YOLO off; the second turns it on.
    for (step, want_cards, want_yolo) in [(0, 3, &user_yolo), (1, 1, &project_yolo)] {
        if step == 1 {
            let uri = format!("/api/projects/{}", project.as_str().unwrap_or_default());
            assert_eq!(
                send(&d, Method::PATCH, &uri, overrides.clone()).await?.0,
                StatusCode::OK
            );
        }
        std::fs::write(&counts, "")?;
        std::fs::write(&want, want_cards.to_string())?;
        let opts = json!({"yolo_enabled": step == 1, "max_rounds": 1});
        let s = launch_with(&d, &project, "flw_defaults", opts).await?;
        let snap = s.launch_snapshot.as_ref().ok_or("no snapshot")?;
        let resolved = serde_json::to_value(&snap.resolved_yolo)?;
        assert_eq!(
            resolved["auto_resolve_gates"],
            want_yolo["auto_resolve_gates"]
        );
        let cards = snap.default_max_parallel_cards.map(NonZeroU32::get);
        assert_eq!(cards, Some(want_cards));
        wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::Done]).await?;
        let seen = std::fs::read_to_string(&counts)?;
        let most = seen
            .split_whitespace()
            .filter_map(|n| n.parse::<u32>().ok())
            .max();
        assert_eq!(most, Some(want_cards), "runs in flight: {seen:?}");
        first.get_or_insert(s);
    }
    // The settings changed after the first launch: its snapshot keeps what it started with,
    // and YOLO turned on now takes the launch-time switches, not the project's or the new
    // user default.
    let later = json!({"default_yolo": {"auto_resolve_gates": ["approve_fix"]}});
    assert_eq!(
        send(&d, Method::PATCH, "/api/settings", later).await?.0,
        StatusCode::OK
    );
    let first = first.ok_or("no session")?;
    let uri = format!("/api/sessions/{}", first.id);
    let (st, body) = send(&d, Method::PATCH, &uri, json!({"yolo_enabled": true})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(
        body["yolo"]["auto_resolve_gates"],
        user_yolo["auto_resolve_gates"]
    );
    assert_eq!(
        body["launch_snapshot"]["default_max_parallel_cards"],
        json!(3)
    );
    d.shutdown().await;
    Ok(())
}

/// A custom session (no flow, so no launch snapshot) keeps the YOLO switches resolved at its
/// launch, the user's included: YOLO turned on after the user default changed uses the old ones.
#[tokio::test]
async fn a_custom_session_turns_yolo_on_with_the_launch_time_user_switches() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path(), Vec::new()).await?;
    let user_yolo = json!({"auto_resolve_gates": ["approve_card"]});
    let user = json!({"default_yolo": user_yolo});
    assert_eq!(
        send(&d, Method::PATCH, "/api/settings", user).await?.0,
        StatusCode::OK
    );
    let req = json!({"project_id": project, "title": "custom", "brief": "Goal", "yolo_enabled": false, "turns": []});
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let s: Session = serde_json::from_value(body)?;
    assert!(s.launch_snapshot.is_none());
    assert!(!s.yolo_enabled);
    let launch_yolo = serde_json::to_value(&s.launch_yolo)?;
    assert_eq!(
        launch_yolo["auto_resolve_gates"],
        user_yolo["auto_resolve_gates"]
    );

    let later = json!({"default_yolo": {"auto_resolve_gates": ["approve_fix"]}});
    assert_eq!(
        send(&d, Method::PATCH, "/api/settings", later).await?.0,
        StatusCode::OK
    );
    let uri = format!("/api/sessions/{}", s.id);
    let (st, body) = send(&d, Method::PATCH, &uri, json!({"yolo_enabled": true})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["yolo_enabled"], json!(true));
    assert_eq!(
        body["yolo"]["auto_resolve_gates"],
        user_yolo["auto_resolve_gates"]
    );
    d.shutdown().await;
    Ok(())
}

/// A review node sends the build back and the rework fails for good: the build step is shown
/// failed, waiting for the person with the Failed hold's sentence, never left running with
/// nothing running; a retry starts it again.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_rework_after_a_send_back_holds_its_step_for_a_retry() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // The first build hands in data; every later run of it answers what is no data.
    let first = bin.path().join("first");
    let once = format!(
        "if mkdir '{}' 2>/dev/null; then echo '{{\"ok\":1}}'; exit 0; fi;",
        first.display()
    );
    let cli = cards_cli(bin.path(), &once)?;
    let review = json!({"node": {"gate_role": "HumanReview"}});
    let steps = [
        ("build", "agt_ok", json!({"output_kind": "Data"})),
        ("review", "agt_ok", review),
    ];
    let flows = vec![flow("flw_back", &steps)?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch(&d, &project, "flw_back").await?;
    let mut gate = Value::Null;
    for _ in 0..300 {
        let (_, items) = send(&d, Method::GET, "/api/attention", Value::Null).await?;
        let item = (items["items"].as_array().into_iter().flatten())
            .find(|i| i["session_id"] == json!(s.id) && i["gate"].is_object());
        if let Some(item) = item {
            gate = item["gate"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let gate_id = gate["gate_id"].as_str().ok_or("the review never asked")?;
    let back =
        json!({"expected_version": 1, "decision": {"decision": "send_back", "note": "Again"}});
    let uri = format!("/api/sessions/{}/gates/{gate_id}/decide", s.id);
    assert_eq!(
        send(&d, Method::POST, &uri, back).await?.0,
        StatusCode::ACCEPTED
    );
    let build = s.turns[0].id.clone();
    let mut held = None;
    for _ in 0..300 {
        let (_, body) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{}", s.id),
            Value::Null,
        )
        .await?;
        let now: Session = serde_json::from_value(body)?;
        if now.turns[0].status == TurnStatus::Failed {
            held = Some(now);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let held = held.ok_or("the failed rework was never shown")?;
    let activity = held.turns[0].activity.iter().map(|a| a.text.as_str());
    assert!(
        activity
            .clone()
            .any(|t| t == "On hold: a step failed; retry it to go on"),
        "{:?}",
        activity.collect::<Vec<_>>()
    );
    let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let states: Vec<_> = (cps.iter().filter(|c| c.turn_id == build))
        .map(|c| (c.attempt.get(), c.state))
        .collect();
    assert_eq!(
        states,
        [
            (1, CardExecutionState::Succeeded),
            (2, CardExecutionState::Failed)
        ]
    );
    assert!(
        cps.iter().all(|c| c.state != CardExecutionState::Running),
        "{cps:?}"
    );
    let retry = format!("/api/sessions/{}/turns/{build}/retry", s.id);
    let (st, body) = send(&d, Method::POST, &retry, Value::Null).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let mut started = false;
    for _ in 0..300 {
        let (_, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
        started = cps.iter().any(|c| {
            c.turn_id == build && c.attempt.get() == 3 && c.state != CardExecutionState::Pending
        });
        if started {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(started, "the retry never started the build step");
    d.shutdown().await;
    Ok(())
}

/// Waits for a review gate of the session in Needs you that is not one of `seen`; its id.
async fn next_gate(d: &RunningDaemon, s: &Session, seen: &[String]) -> TestResult<String> {
    for _ in 0..300 {
        let (_, items) = send(d, Method::GET, "/api/attention", Value::Null).await?;
        let new = (items["items"].as_array().into_iter().flatten())
            .filter(|i| i["session_id"] == json!(s.id))
            .filter_map(|i| i["gate"]["gate_id"].as_str())
            .find(|id| !seen.iter().any(|s| s == id));
        if let Some(id) = new {
            return Ok(id.to_owned());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("no gate after {seen:?}").into())
}

/// The shipped team's shape: a per-card build, then a whole review with a person's review node.
/// C-1 goes Done at the first review; C-2 (which needs it) is built, and the second review sends
/// the work back. Only C-2 runs again (C-1 gets no pending attempt), the build completes once
/// more, the review asks the person again, and the session's log stops growing.
#[cfg(unix)]
#[tokio::test]
async fn a_send_back_after_a_card_went_done_reruns_only_open_cards_and_settles() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cards = r#"[{"code":"C-1","title":"One","brief":"First"},{"code":"C-2","title":"Two","brief":"Second","depends_on_codes":["C-1"]}]"#;
    let cli = factory_cli(bin.path(), cards, "approved", "")?;
    let review = json!({"output_kind": "Verdict", "node": {"gate_role": "HumanReview"}});
    let steps = [
        ("plan", "agt_cards", json!({"output_kind": "Cards"})),
        ("build", "agt_ok", json!({"step_mode": "per_card_loop"})),
        ("review", "agt_qa", review),
        ("ship", "agt_ok", json!({})),
    ];
    let flows = vec![flow("flw_done_back", &steps)?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch_with(&d, &project, "flw_done_back", json!({"max_rounds": 1})).await?;
    let decide = |gate: &str, decision: Value| {
        let uri = format!("/api/sessions/{}/gates/{gate}/decide", s.id);
        let body = json!({"expected_version": 1, "decision": decision});
        let d = &d;
        async move { send(d, Method::POST, &uri, body).await }
    };
    let first = next_gate(&d, &s, &[]).await?;
    let (st, body) = decide(&first, json!({"decision": "approve"})).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let second = next_gate(&d, &s, std::slice::from_ref(&first)).await?;
    let back = json!({"decision": "send_back", "note": "Again"});
    let (st, body) = decide(&second, back).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    next_gate(&d, &s, &[first, second]).await?;
    // Nothing runs now: the log stops growing (the same length on three reads in a row).
    let (mut last, mut same) = (usize::MAX, 0);
    for _ in 0..50 {
        let len = log_and_checkpoints(&d, ws.path(), &s).await?.0.len();
        same = if len == last { same + 1 } else { 0 };
        last = len;
        if same == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        same == 3 && last < 1000,
        "the log kept growing: {last} events"
    );
    let (events, cps) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let (_, body) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    let read: Session = serde_json::from_value(body)?;
    let build = read.turns[1].id.clone();
    let card = |code: &str| read.cards.iter().find(|c| c.code == code).cloned();
    let (c1, c2) = (card("C-1").ok_or("C-1")?, card("C-2").ok_or("C-2")?);
    let units = |id: &flow_contracts::CardId| -> Vec<_> {
        (cps.iter()
            .filter(|c| c.turn_id == build && c.card_id.as_ref() == Some(id)))
        .map(|c| (c.attempt.get(), c.state))
        .collect()
    };
    assert_eq!(units(&c1.id), [(1, CardExecutionState::Succeeded)]);
    let rework = [
        (1, CardExecutionState::Succeeded),
        (2, CardExecutionState::Succeeded),
    ];
    assert_eq!(units(&c2.id), rework);
    assert_eq!((c1.column, c1.stopped_by), (BoardColumn::Done, None));
    let completions = (events.iter()).filter(|e| matches!(e, SessionEvent::TurnFinished { turn_id, status: TurnStatus::Done } if turn_id == &build));
    // Done when it first completes, when C-2's run in it ends, and after the rework: never more.
    assert_eq!(completions.count(), 3);
    d.shutdown().await;
    Ok(())
}

/// A per-card check, a per-card build with a person's review node fed by it, a whole review.
/// C-1 passes and goes Done; C-2 (which needs it) runs through check and build; the person sends
/// C-2 back at the build's node and the check's rerun rejects it: the round ends at its limit
/// (never a silent stop with nothing running).
#[cfg(unix)]
#[tokio::test]
async fn a_card_the_check_rejects_after_a_send_back_ends_the_round() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cards = r#"[{"code":"C-1","title":"One","brief":"First"},{"code":"C-2","title":"Two","brief":"Second","depends_on_codes":["C-1"]}]"#;
    // Verdicts in order: check C-1, review, check C-2, then the check's rerun of C-2 rejects.
    let calls = bin.path().join("q");
    let verdict = format!(
        "$(n=1; while ! mkdir '{}'$n 2>/dev/null; do n=$((n+1)); done; [ $n = 4 ] && echo rejected || echo approved)",
        calls.display()
    );
    let cli = factory_cli(bin.path(), cards, &verdict, "")?;
    let check = json!({"step_mode": "per_card_loop", "output_kind": "Verdict"});
    let build = json!({"step_mode": "per_card_loop", "node": {"gate_role": "HumanReview"}});
    let steps = [
        ("plan", "agt_cards", json!({"output_kind": "Cards"})),
        ("check", "agt_qa", check),
        ("build", "agt_ok", build),
        ("review", "agt_qa", json!({"output_kind": "Verdict"})),
    ];
    let flows = vec![flow("flw_check_back", &steps)?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch_with(&d, &project, "flw_check_back", json!({"max_rounds": 1})).await?;
    let mut seen = Vec::new();
    for decision in ["approve", "send_back"] {
        let gate = next_gate(&d, &s, &seen).await?;
        let uri = format!("/api/sessions/{}/gates/{gate}/decide", s.id);
        let body =
            json!({"expected_version": 1, "decision": {"decision": decision, "note": "Again"}});
        let (st, body) = send(&d, Method::POST, &uri, body).await?;
        assert_eq!(st, StatusCode::ACCEPTED, "{body}");
        seen.push(gate);
    }
    let uri = format!("/api/sessions/{}", s.id);
    let mut status = Value::Null;
    for _ in 0..300 {
        status = send(&d, Method::GET, &uri, Value::Null).await?.1["status"].clone();
        if status == json!(SessionStatus::StoppedAtLimit) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(status, json!(SessionStatus::StoppedAtLimit));
    d.shutdown().await;
    Ok(())
}

/// The runs of the step `build` in log order: each start (`true`) and end, by run.
fn build_runs(events: &[SessionEvent], build: &flow_contracts::TurnId) -> Vec<(bool, RunId)> {
    let mut runs = Vec::new();
    for e in events {
        if let SessionEvent::StepRunStarted { turn_id, run_id } = e
            && turn_id == build
        {
            runs.push((true, run_id.clone()));
        } else if let SessionEvent::StepRunFinished {
            turn_id, run_id, ..
        } = e
            && turn_id == build
        {
            runs.push((false, run_id.clone()));
        }
    }
    runs
}

/// The number of cards at once the person chooses on the Plan is kept with the session, wins
/// over the step's own, is logged, and a running session picks cards under it at once; going
/// back to the steps' own numbers is logged too. What a card asks (its brief and acceptance
/// criteria) still changes while it runs, the rest of it does not: the card then runs once more
/// with what it asks now, and its timeline says both. A Done card does not change at all.
#[cfg(unix)]
#[tokio::test]
async fn the_chosen_number_of_cards_at_once_holds_from_the_next_pick() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // Every run takes four seconds, so runs that overlap are seen in the log and an edit made
    // once a card is in progress lands while its run works.
    let cli = bin.path().join("hermes-slow");
    std::fs::write(&cli, "#!/bin/sh\nsleep 4\necho done\n")?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let one = json!({"step_mode": "per_card_loop", "max_parallel_cards": 1});
    let steps = [("plan", "agt_ok", json!({})), ("build", "agt_ok", one)];
    let flows = vec![flow("flw_cap", &steps)?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch(&d, &project, "flw_cap").await?;
    let uri = format!("/api/sessions/{}", s.id);
    for code in ["C-1", "C-2", "C-3"] {
        let card = json!({"code": code, "title": code, "brief": "", "column": "Backlog", "group_name": null, "tags": [], "depends_on_codes": [], "assigned_agent_name": null});
        let (st, body) = send(&d, Method::POST, &format!("{uri}/cards"), card).await?;
        assert!(st.is_success(), "{body}");
    }
    let (st, body) = send(&d, Method::PATCH, &uri, json!({"max_parallel_cards": 9})).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let build = s
        .turns
        .get(1)
        .map(|t| t.id.clone())
        .ok_or("no build turn")?;
    // The first card runs alone, as its step says.
    let mut first = None;
    for _ in 0..400 {
        let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
        first = build_runs(&events, &build).into_iter().next();
        if first.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (_, first_run) = first.ok_or("the build step never started")?;
    let (st, body) = send(&d, Method::PATCH, &uri, json!({"max_parallel_cards": 3})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["max_parallel_cards"], json!(3));
    let (st, plan) = send(&d, Method::GET, &format!("{uri}/plan"), Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{plan}");
    assert_eq!(
        plan["max_parallel_cards"],
        json!(3),
        "the plan says the chosen number"
    );

    // The card at work takes new acceptance criteria, and no new title.
    let mut working = None;
    for _ in 0..400 {
        let (_, body) = send(&d, Method::GET, &uri, Value::Null).await?;
        let now: Session = serde_json::from_value(body)?;
        working = now
            .cards
            .into_iter()
            .find(|c| c.column == BoardColumn::InProgress);
        if working.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let working = working.ok_or("no card in progress")?;
    let card_uri = format!("{uri}/cards/{}", working.id);
    let ask = json!({"acceptance_criteria": "It works\nIt is fast"});
    let (st, body) = send(&d, Method::PATCH, &card_uri, ask).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = send(&d, Method::PATCH, &card_uri, json!({"title": "Else"})).await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");

    let done = wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::Done]).await?;
    assert!(done.cards.iter().all(|c| c.column == BoardColumn::Done));
    assert_eq!(
        done.max_parallel_cards,
        NonZeroU32::new(3),
        "kept with the session"
    );
    let edited = (done.cards.iter()).find(|c| c.id == working.id);
    assert_eq!(
        edited.and_then(|c| c.acceptance_criteria.as_deref()),
        Some("It works\nIt is fast")
    );
    // The other two cards started while the first one still ran; the edited card ran once
    // more, and said why.
    let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let runs = build_runs(&events, &build);
    let starts = runs.iter().filter(|(start, _)| *start).count();
    assert_eq!(starts, 4, "three cards and the edited one again: {runs:?}");
    let again = events.iter().any(
        |e| matches!(e, SessionEvent::CardRunsAgain { card_id, .. } if card_id == &working.id),
    );
    assert!(again, "the edited card runs again");
    let chosen: Vec<Option<u32>> = (events.iter())
        .filter_map(|e| {
            if let SessionEvent::CardsAtOnceChanged { count, .. } = e {
                Some(count.map(NonZeroU32::get))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(chosen, vec![Some(3)], "the chosen number is logged");
    let (st, line) = send(
        &d,
        Method::GET,
        &format!("/api/cards/{}/timeline", working.id),
        Value::Null,
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{line}");
    let labels = line.to_string();
    assert!(
        labels.contains("Acceptance criteria changed while it was in progress"),
        "{labels}"
    );
    assert!(labels.contains("running again to meet them"), "{labels}");
    let first_end = runs
        .iter()
        .position(|(start, run)| !start && run == &first_run);
    let started_before = runs
        .iter()
        .take(first_end.ok_or("the first card's run never ended")?)
        .filter(|(start, _)| *start)
        .count();
    assert_eq!(started_before, 3, "{runs:?}");
    // A Done card is kept as it was.
    let ask = json!({"acceptance_criteria": "Else"});
    let (st, body) = send(&d, Method::PATCH, &card_uri, ask).await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    // Back to each step's own number, never together with a number.
    let both = json!({"max_parallel_cards": 2, "reset_max_parallel_cards": true});
    let (st, body) = send(&d, Method::PATCH, &uri, both).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let reset = json!({"reset_max_parallel_cards": true});
    let (st, body) = send(&d, Method::PATCH, &uri, reset).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body.get("max_parallel_cards"), None, "{body}");
    let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let last = events.iter().rev().find_map(|e| {
        if let SessionEvent::CardsAtOnceChanged { count, .. } = e {
            Some(*count)
        } else {
            None
        }
    });
    assert_eq!(last, Some(None), "the way back is logged");
    d.shutdown().await;
    Ok(())
}

/// The pause variant of [`the_chosen_number_of_cards_at_once_holds_from_the_next_pick`]: a card
/// whose acceptance criteria change while its run works, with the session paused before that
/// run ends, runs again whole once resumed, its agent called again, never picking up the run
/// that read the old text.
#[cfg(unix)]
#[tokio::test]
async fn a_card_changed_while_a_pause_drains_its_run_runs_again_whole() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // Each call of the agent is counted, and takes long enough to edit and pause under it.
    let calls = bin.path().join("calls");
    let cli = bin.path().join("hermes-slow");
    let script = format!(
        "#!/bin/sh\necho call >> '{}'\nsleep 3\necho done\n",
        calls.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let one = json!({"step_mode": "per_card_loop", "max_parallel_cards": 1});
    let steps = [("plan", "agt_ok", json!({})), ("build", "agt_ok", one)];
    let flows = vec![flow("flw_pause", &steps)?];
    let (d, project) = boot_with(data.path(), ws.path(), flows, Some(cli)).await?;
    let s = launch(&d, &project, "flw_pause").await?;
    let uri = format!("/api/sessions/{}", s.id);
    let card = json!({"code": "C-1", "title": "C-1", "brief": "", "column": "Backlog", "group_name": null, "tags": [], "depends_on_codes": [], "assigned_agent_name": null});
    let (st, body) = send(&d, Method::POST, &format!("{uri}/cards"), card).await?;
    assert!(st.is_success(), "{body}");
    let build = s
        .turns
        .get(1)
        .map(|t| t.id.clone())
        .ok_or("no build turn")?;
    let mut working = None;
    for _ in 0..400 {
        let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
        let (_, body) = send(&d, Method::GET, &uri, Value::Null).await?;
        let now: Session = serde_json::from_value(body)?;
        working = (now.cards.into_iter())
            .find(|c| c.column == BoardColumn::InProgress)
            .filter(|_| !build_runs(&events, &build).is_empty());
        if working.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let working = working.ok_or("the card's build never started")?;
    let card_uri = format!("{uri}/cards/{}", working.id);
    let ask = json!({"acceptance_criteria": "It works\nIt is fast"});
    let (st, body) = send(&d, Method::PATCH, &card_uri, ask).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (st, body) = send(&d, Method::POST, &format!("{uri}/pause"), json!({})).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let mut paused = false;
    for _ in 0..400 {
        let (_, body) = send(&d, Method::GET, &uri, Value::Null).await?;
        let now: Session = serde_json::from_value(body)?;
        if now.status == SessionStatus::Paused {
            paused = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(paused, "the session pauses once the run going ends");
    let (st, body) = send(&d, Method::POST, &format!("{uri}/resume"), json!({})).await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{body}");
    let done = wait_turns(&d, &s, &[TurnStatus::Done, TurnStatus::Done]).await?;
    assert!(done.cards.iter().all(|c| c.column == BoardColumn::Done));
    let (events, _) = log_and_checkpoints(&d, ws.path(), &s).await?;
    let starts = (build_runs(&events, &build).iter())
        .filter(|(start, _)| *start)
        .count();
    assert_eq!(starts, 2, "the build ran again after the pause");
    let again = events.iter().any(
        |e| matches!(e, SessionEvent::CardRunsAgain { card_id, .. } if card_id == &working.id),
    );
    assert!(again, "the edited card runs again");
    // The plan's agent, the build's, and the build's again: nothing was kept from the run
    // that read the old criteria.
    let called = std::fs::read_to_string(&calls)?.lines().count();
    assert_eq!(called, 3, "the rerun called its agent");
    let kept = (done.turns.iter().flat_map(|t| &t.activity))
        .any(|a| a.text.starts_with("Kept the finished work"));
    assert!(!kept, "nothing of the stale run was kept");
    d.shutdown().await;
    Ok(())
}

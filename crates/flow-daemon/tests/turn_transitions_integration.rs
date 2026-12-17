#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The session driver over fake CLIs: steps run in order, prerequisites hold a turn, an output
//! that breaks its contract fails the turn, a retry opens the next attempt, and cards wait for
//! the cards they depend on.

use std::{path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, BoardColumn, CardExecutionState, CliProviderDetector, EventFilter, EventPayload,
    EventStore, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState,
    Session, SessionCheckpoint, SessionEvent, SessionTurn, TurnStatus,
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

struct FakeHermes;

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness");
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

/// A flow of `steps` (`[id, agent, extra step fields]`), each step's agent fed by the one before.
fn flow(id: &str, steps: &[(&str, &str, Value)]) -> TestResult<Value> {
    let mut turns = Vec::new();
    let (mut agents, mut links) = (Vec::new(), Vec::new());
    let mut from = ("start".to_owned(), "out");
    for (i, (step, agent, extra)) in steps.iter().enumerate() {
        let mut turn = json!({"id": step, "order_index": i + 1, "title": step, "description": "", "output_kind": "Any"});
        for (k, v) in extra.as_object().into_iter().flatten() {
            turn[k] = v.clone();
        }
        turns.push(turn);
        let node = format!("n_{step}");
        agents.push(json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": step, "position": {"x": i, "y": 0}}));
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
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, Arc::new(FakeHermes)).await?;
    for (id, prompt) in [("agt_ok", "Go"), ("agt_slow", "#fake sleep_ms=1500\nGo")] {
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
    let req = json!({"project_id": project, "flow_id": flow_id, "title": flow_id, "brief": "Goal", "yolo_enabled": false, "turns": []});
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
    let done = wait_turns(&d, &two, &[TurnStatus::Done, TurnStatus::Done]).await?;
    let (events, cps) = log_and_checkpoints(&d, ws.path(), &two).await?;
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

    let pre = launch(&d, &project, "flw_pre").await?;
    let held = wait_turns(&d, &pre, &[TurnStatus::WaitingForYou]).await?;
    assert!(
        held.turns[0]
            .activity
            .iter()
            .any(|a| a.text.contains("missing"))
    );
    let (events, cps) = log_and_checkpoints(&d, ws.path(), &pre).await?;
    assert!(
        cps.is_empty()
            && !events
                .iter()
                .any(|e| matches!(e, SessionEvent::StepRunStarted { .. }))
    );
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

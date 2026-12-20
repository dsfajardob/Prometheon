#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A card's moves over fake CLIs: the driver writes the card and its `CardMoved` together, the
//! log is the card's history, and a move never claims a column the card was not in.

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, AgentProfile, BoardColumn, CardMoveReason, CliProviderDetector, DeliveryId, EventFilter,
    EventPayload, EventStore, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    LoginState, Session, SessionEvent, SessionStatus,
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

/// A daemon with one flow (a per-card build step; with `held`, a second per-card step that
/// waits for the user before it starts, so the card cannot pass until the test says so), a
/// session of it with card C-1 on the Backlog, and the session.
async fn session_with_a_card(
    data: &Path,
    ws: &Path,
    held: bool,
) -> TestResult<(RunningDaemon, Session)> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes)).await?;
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_build", "project_id": null, "name": "agt_build", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let mut flow = json!({
        "schema_version": 1, "flow_id": "flw_board", "name": "flw_board", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "n_build", "label": "n_build", "agent_id": "agt_build", "turn_id": "build", "position": {"x": 1, "y": 0}}],
        "connections": [link("e_build", "start", "out", "n_build")],
    });
    if held {
        let check = json!({"id": "check", "order_index": 2, "title": "check", "description": "", "output_kind": "Any",
            "step_mode": "per_card_loop", "gate": {"kind": "pre_turn_wait_for_me"}});
        let node = json!({"node_id": "n_check", "label": "n_check", "agent_id": "agt_build", "turn_id": "check", "position": {"x": 2, "y": 0}});
        (flow["turns"].as_array_mut().ok_or("turns")?).push(check);
        (flow["agents"].as_array_mut().ok_or("agents")?).push(node);
        let edge = link("e_check", "n_build", "text", "n_check");
        (flow["connections"].as_array_mut().ok_or("connections")?).push(edge);
    }
    let config: FlowConfigFile = serde_json::from_value(flow)?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    assert_eq!(
        send(&d, Method::POST, "/api/flows", graph).await?.0,
        StatusCode::CREATED
    );
    let body = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", body).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_board", "title": "t", "brief": "Goal", "yolo_enabled": false, "turns": [], "max_rounds": 2});
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let s: Session = serde_json::from_value(body)?;
    let card = json!({"code": "C-1", "title": "C-1", "brief": "", "column": "Backlog", "group_name": null, "tags": [], "depends_on_codes": [], "assigned_agent_name": null});
    let (st, body) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cards", s.id),
        card,
    )
    .await?;
    assert!(st.is_success(), "{body}");
    Ok((d, s))
}

/// The card moves the session logged, as the session socket replays them: (who, from, to,
/// reason, comment, time).
type Move = (
    Actor,
    BoardColumn,
    BoardColumn,
    Option<CardMoveReason>,
    Option<String>,
    i64,
);

async fn moves(d: &RunningDaemon, ws: &Path, s: &Session) -> TestResult<Vec<Move>> {
    let store = d.state().workspaces.open(ws).await?;
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    Ok(events
        .into_iter()
        .filter_map(|e| match e.payload {
            EventPayload::Session(SessionEvent::CardMoved {
                by,
                from,
                to,
                reason,
                comment,
                ..
            }) => Some((by, from, to, reason, comment, e.ts_utc_ms)),
            EventPayload::Session(_) | EventPayload::Run(_) => None,
        })
        .collect())
}

/// Polls until `done` holds for the session as read.
async fn wait_for(
    d: &RunningDaemon,
    s: &Session,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    for _ in 0..300 {
        let (_, body) = send(
            d,
            Method::GET,
            &format!("/api/sessions/{}", s.id),
            Value::Null,
        )
        .await?;
        let read: Session = serde_json::from_value(body)?;
        if done(&read) {
            return Ok(read);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never got there".into())
}

#[tokio::test]
async fn a_finished_then_requeued_card_has_both_moves_in_its_history() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, s) = session_with_a_card(data.path(), ws.path(), false).await?;
    let done = wait_for(&d, &s, |r| r.status == SessionStatus::Completed).await?;
    let card = done.cards.first().ok_or("no card")?.clone();
    let history = moves(&d, ws.path(), &s).await?;
    let [(by, from, to, reason, comment, at)] = history.as_slice() else {
        return Err(format!("one move expected: {history:?}").into());
    };
    assert_eq!(
        (by, *from, *to, *reason, comment),
        (
            &Actor::System,
            BoardColumn::Backlog,
            BoardColumn::Done,
            Some(CardMoveReason::Finished),
            &None
        )
    );
    let entered = card.column_entered_at_utc_ms.ok_or("no entry time")?;
    assert!(
        entered <= *at,
        "the card entered Done as its move was logged"
    );

    // The delivery of its work was taken back: the person puts the card back on the Backlog.
    let store = d.state().workspaces.open(ws.path()).await?;
    let mut marked = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    let read = marked.updated_at_utc_ms;
    marked
        .cards
        .iter_mut()
        .for_each(|c| c.taken_back_delivery_id = Some(DeliveryId::new("dlv_gone")));
    store.db().update_session(&marked, read).await?;
    let uri = format!("/api/sessions/{}/cards/requeue-taken-back", s.id);
    let (st, body) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let history = moves(&d, ws.path(), &s).await?;
    let second = history.get(1).ok_or("no second move")?;
    assert_eq!(
        (&second.0, second.1, second.2, second.3),
        (
            &Actor::User,
            BoardColumn::Done,
            BoardColumn::Backlog,
            Some(CardMoveReason::Requeued)
        )
    );
    d.shutdown().await;
    Ok(())
}

/// A column a person changed in the store while the driver held the card is the `from` of the
/// driver's next move of it, never the column the driver last wrote. (Here the driver's next
/// pass reads the change before it decides; a change that lands between that read and the
/// write is refused by the write's version check and decided again.)
#[tokio::test]
async fn a_column_changed_in_the_store_is_the_from_of_the_drivers_next_move() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, s) = session_with_a_card(data.path(), ws.path(), true).await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    // The card cannot pass its second step until the test approves the gate before it.
    let mut gate = None;
    for _ in 0..600 {
        let gates = store.db().list_gates(Some(&s.id)).await?;
        gate = gates.into_iter().find_map(|(g, open)| open.then_some(g));
        if gate.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let gate = gate.ok_or("the wait-for-me gate never opened")?;
    let read = store
        .db()
        .get_session(&s.id, None)
        .await?
        .ok_or("no session")?;
    let card = read.cards.first().ok_or("no card")?;
    assert_eq!(
        card.column,
        BoardColumn::Backlog,
        "the card is held off Done"
    );
    let uri = format!("/api/sessions/{}/cards/{}", s.id, card.id);
    let (st, body) = send(&d, Method::PATCH, &uri, json!({"column": "ToTest"})).await?;
    assert!(st.is_success(), "{body}");
    let uri = format!("/api/sessions/{}/gates/{}/decide", s.id, gate.gate_id);
    let approve = json!({"expected_version": gate.version, "decision": {"decision": "approve"}});
    let (st, body) = send(&d, Method::POST, &uri, approve).await?;
    assert!(st.is_success(), "{body}");
    wait_for(&d, &s, |r| r.status == SessionStatus::Completed).await?;
    let history = moves(&d, ws.path(), &s).await?;
    let froms: Vec<_> = history.iter().map(|m| (m.1, m.2)).collect();
    assert_eq!(froms, [(BoardColumn::ToTest, BoardColumn::Done)]);
    d.shutdown().await;
    Ok(())
}

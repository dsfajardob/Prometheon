//! `GET /api/sessions/{id}/code-nodes`: each Code node of a session as its views show it (where
//! it is, how long it usually takes in this project, what it printed and what was read from it).
//! Computed from the workspace store's events on every request, only those of the flow's Code
//! nodes (their states and outputs, and the log of each one's last run): the store is opened
//! read-only, nothing is kept for it, and no process starts.

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::get,
};
use flow_contracts::{
    CodeLogLine, EventPayload, FlowConfigFile, FlowValue, LogStream, NodeId, NodeRunStatus, PortId,
    RunEvent, RunId, Session, SessionCodeNodeView, SessionCodeNodesResponse, SessionId,
    StoredEvent, TurnId, ports,
};
use flow_engine::code_timing::{NodeSpan, code_node_spans, typical_ms, typical_samples};

use crate::{
    code_executor::is_not_kept_note,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    session_export::find_session_ro,
};

/// How many of a node's latest printed lines a view holds.
pub const CODE_LOG_LINES: usize = 200;
/// How many of the flow's latest runs in the project its typical time is read from.
pub const CODE_HISTORY_RUNS: u32 = 50;

pub fn code_node_views_router() -> Router<AppState> {
    Router::new().route("/sessions/{id}/code-nodes", get(get_session_code_nodes))
}

async fn get_session_code_nodes(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionCodeNodesResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_ro(&state, &sid).await?;
    let Some(flow) = session.launch_snapshot.as_ref().map(|l| &l.flow) else {
        return Ok(Json(SessionCodeNodesResponse { nodes: Vec::new() }));
    };
    if flow.code_nodes.as_ref().is_none_or(Vec::is_empty) {
        return Ok(Json(SessionCodeNodesResponse { nodes: Vec::new() }));
    }
    let code_ids: Vec<NodeId> = (flow.code_nodes.iter().flatten())
        .map(|n| n.node_id.clone())
        .collect();
    let db = store.db();
    let events = db.event_store();
    let states = (events
        .session_node_states_and_outputs(&sid, &code_ids)
        .await)
        .map_err(DaemonError::from)?;
    let mut logs = BTreeMap::new();
    for id in &code_ids {
        if let Some(last) = last_state(&states, id) {
            let chunks =
                (events.node_log_chunks(last.run_id, id).await).map_err(DaemonError::from)?;
            logs.insert(id.clone(), chunks);
        }
    }
    let flow_ids = run_flow_ids(db, &session).await?;
    let history = (events
        .node_states_of_flows(&flow_ids, CODE_HISTORY_RUNS)
        .await)
        .map_err(DaemonError::from)?;
    Ok(Json(SessionCodeNodesResponse {
        nodes: code_node_views(flow, &session, &states, &history, &logs),
    }))
}

/// The flow ids the session's runs carry: read from a run of the session; before it has one,
/// the two a run of it may carry (`<flow>` and, bound to its project, `<flow>_<project>`).
async fn run_flow_ids(
    db: &crate::db::WorkspaceDb,
    session: &Session,
) -> Result<Vec<String>, DaemonError> {
    if let Some(flow_id) = db.event_store().session_run_flow_id(&session.id).await? {
        return Ok(vec![flow_id]);
    }
    let Some(flow) = &session.flow_id else {
        return Ok(Vec::new());
    };
    let mut ids = vec![flow.to_string()];
    if let Some(project) = &session.project_id {
        ids.push(format!("{flow}_{project}"));
    }
    Ok(ids)
}

/// The views of `flow`'s Code nodes in `session`: the state of each from the session's
/// `events` (their states and outputs), its typical time from `history` (the node state events
/// of the flow's latest runs in the project, this session's included), what it printed from
/// `logs` (the log chunks of each node's last run).
#[must_use]
pub fn code_node_views(
    flow: &FlowConfigFile,
    session: &Session,
    events: &[StoredEvent],
    history: &[StoredEvent],
    logs: &BTreeMap<NodeId, Vec<StoredEvent>>,
) -> Vec<SessionCodeNodeView> {
    let caps: BTreeMap<&NodeId, u32> = (flow.loops.iter())
        .flat_map(|l| {
            let cap = l.policy.max_iterations.get();
            (l.member_node_ids.iter()).map(move |member| (member, cap))
        })
        .collect();
    let loop_cap = |node: &flow_contracts::FlowCodeBindingDef| {
        let parent = (node.parent_loop_id.as_ref())
            .and_then(|p| flow.loops.iter().find(|l| &l.node_id == p))
            .map(|l| l.policy.max_iterations.get());
        parent.or_else(|| caps.get(&node.node_id).copied())
    };
    let turn_of_step = |node: &flow_contracts::FlowCodeBindingDef| -> Option<TurnId> {
        let step = node.turn_id.as_ref()?;
        (session.turns.iter())
            .find(|t| t.step_id.as_ref() == Some(step))
            .map(|t| t.id.clone())
    };
    (flow.code_nodes.iter().flatten())
        .map(|node| {
            let id = &node.node_id;
            let only = BTreeSet::from([id.clone()]);
            let spans = code_node_spans(events, &only);
            let past = code_node_spans(history, &only);
            let last = last_state(events, id);
            let running = last
                .as_ref()
                .is_some_and(|s| s.status == NodeRunStatus::Running);
            let started_at_utc_ms = running
                .then(|| spans.iter().rev().find(|s| s.end_utc_ms.is_none()))
                .flatten()
                .map(|s| s.start_utc_ms);
            let last_ms = (spans.iter().rev()).find_map(NodeSpan::duration_ms);
            let turn_id =
                (last.as_ref().and_then(|s| s.turn_id.cloned())).or_else(|| turn_of_step(node));
            let log = match (&last, logs.get(id)) {
                (Some(s), Some(chunks)) => printed_lines(chunks, s.run_id, id),
                (Some(_) | None, _) => Vec::new(),
            };
            let not_kept = (log.iter().rev())
                .find(|l| l.stream == LogStream::System && is_not_kept_note(&l.text))
                .map(|l| l.text.clone());
            SessionCodeNodeView {
                node_id: id.clone(),
                label: node.label.clone(),
                turn_id,
                status: last.as_ref().map_or(NodeRunStatus::Pending, |s| s.status),
                round: last.as_ref().map_or(1, |s| s.iteration.max(1)),
                max_rounds: loop_cap(node),
                started_at_utc_ms,
                last_ms,
                typical_ms: typical_ms(&past),
                samples: typical_samples(&past),
                result: last_result(events, id),
                error: last.as_ref().and_then(|s| s.error.cloned()),
                log,
                not_kept,
            }
        })
        .collect()
}

/// A node's latest state event in a session.
struct LastState<'a> {
    run_id: &'a RunId,
    status: NodeRunStatus,
    iteration: u32,
    error: Option<&'a String>,
    turn_id: Option<&'a TurnId>,
}

fn last_state<'a>(events: &'a [StoredEvent], node: &NodeId) -> Option<LastState<'a>> {
    events.iter().rev().find_map(|e| match &e.payload {
        EventPayload::Run(RunEvent::NodeStateChanged {
            run_id,
            node_id,
            status,
            iteration,
            error,
            ..
        }) if node_id == node => Some(LastState {
            run_id,
            status: *status,
            iteration: *iteration,
            error: error.as_ref(),
            turn_id: e.turn_id.as_ref(),
        }),
        EventPayload::Run(_) | EventPayload::Session(_) => None,
    })
}

/// The last value read from what the node printed (its `result`).
fn last_result(events: &[StoredEvent], node: &NodeId) -> Option<serde_json::Value> {
    let result = PortId::from(ports::HARNESS_OUT_RESULT);
    events.iter().rev().find_map(|e| match &e.payload {
        EventPayload::Run(RunEvent::NodeOutputProduced {
            node_id,
            port_id,
            value,
            ..
        }) if node_id == node && *port_id == result => match value {
            FlowValue::Json(json) => Some(json.clone()),
            FlowValue::Text(text) => Some(serde_json::Value::String(text.clone())),
            FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => None,
        },
        EventPayload::Run(_) | EventPayload::Session(_) => None,
    })
}

/// The node's printed lines in `run`, oldest first, the last [`CODE_LOG_LINES`]: the stored
/// chunks (masked when they were emitted) cut at line ends, each stream on its own.
fn printed_lines(events: &[StoredEvent], run: &RunId, node: &NodeId) -> Vec<CodeLogLine> {
    let mut lines: Vec<CodeLogLine> = Vec::new();
    let mut open: BTreeMap<u8, (LogStream, String)> = BTreeMap::new();
    let key = |stream: LogStream| match stream {
        LogStream::Stdout => 0_u8,
        LogStream::Stderr => 1,
        LogStream::System => 2,
    };
    for e in events {
        let EventPayload::Run(RunEvent::NodeLogChunk {
            run_id,
            node_id,
            stream,
            text,
            ..
        }) = &e.payload
        else {
            continue;
        };
        if run_id != run || node_id != node {
            continue;
        }
        let pending = &mut open
            .entry(key(*stream))
            .or_insert((*stream, String::new()))
            .1;
        pending.push_str(text);
        while let Some(end) = pending.find('\n') {
            let line: String = pending.drain(..=end).collect();
            let text = line.trim_end_matches(['\n', '\r']).to_owned();
            lines.push(CodeLogLine {
                stream: *stream,
                text,
            });
        }
    }
    for (stream, rest) in open.into_values() {
        if !rest.is_empty() {
            lines.push(CodeLogLine { stream, text: rest });
        }
    }
    let from = lines.len().saturating_sub(CODE_LOG_LINES);
    lines.split_off(from)
}

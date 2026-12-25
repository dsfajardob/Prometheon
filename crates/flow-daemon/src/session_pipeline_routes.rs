#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The pipeline of a session tree (TREE-01D): `GET /api/sessions/{id}/pipeline` answers the
//! flows the top session froze when it started and, for each session of the tree, where it
//! stands now: the step it is in, its nodes running and waiting for the person, one line on
//! it, what it handed back and when it ran. Reads only: the store opened read-only, no lock
//! taken, nothing started.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::get,
};
use flow_contracts::{
    CardExecutionState, ChildSessionLink, NodeId, ProjectId, RunId, Session, SessionId,
    SessionPipelineNodeSummary, SessionPipelineResponse, SessionStatus, SessionTurn, TurnStatus,
    session_runtime::HeldBreakpoint,
};
use flow_engine::session_engine::{lifecycle::is_ended, tree::build_session_tree_rows};

use crate::{
    db::WorkspaceDb, error::DaemonError, error::Spec002ApiError, routes::AppState,
    sessions_db::gate_closed_by, subflow_routes::tree_counts,
};

pub fn session_pipeline_router() -> Router<AppState> {
    Router::new().route("/sessions/{id}/pipeline", get(get_session_pipeline))
}

/// The pipeline of the tree the session is in, read from its top whether it is the top or a
/// session inside. 404 when no project has the session.
async fn get_session_pipeline(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionPipelineResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (asked, held) = (&sid, &state.session_drivers.held);
    let found = (state.workspaces).search(&state.db, false, |entry, store| async move {
        let project = Some((&entry.id, entry.name.as_str()));
        let db = store.db();
        let Some(session) = db.get_session(asked, project).await? else {
            return Ok(None);
        };
        let pipeline = read_session_pipeline(db, &session, project, &held.undecided()).await?;
        Ok(Some(pipeline))
    });
    let pipeline = found.await?;
    Ok(Json(
        pipeline.into_write_result(format!("Session '{sid}' not found"))?,
    ))
}

/// The pipeline of the tree `session` is in, from one read of each of its sessions; `holds`
/// are the breakpoints held now. Reads only.
pub(crate) async fn read_session_pipeline(
    db: &WorkspaceDb,
    session: &Session,
    project: Option<(&ProjectId, &str)>,
    holds: &[HeldBreakpoint],
) -> Result<SessionPipelineResponse, DaemonError> {
    let top_id = (session.child_of.as_ref()).map_or(&session.id, |link| &link.top_session_id);
    let tree = db.session_tree(top_id, project).await?;
    let rows = build_session_tree_rows(top_id, &tree, &tree_counts(db, &tree, holds).await?);
    let by_id: BTreeMap<&SessionId, &Session> = tree.iter().map(|s| (&s.id, s)).collect();
    let mut nodes = Vec::with_capacity(rows.rows.len());
    for row in rows.rows {
        let Some(one) = by_id.get(&row.session_id).copied() else {
            continue;
        };
        let link = one.child_of.as_ref();
        let live = !is_ended(one.status);
        let handover = match link {
            Some(_) => db.get_handover(&one.id).await?,
            None => None,
        };
        let current = (one.active_turn_id.as_ref())
            .and_then(|id| one.turns.iter().find(|t| &t.id == id))
            .and_then(|t| t.step_id.clone());
        nodes.push(SessionPipelineNodeSummary {
            pinned_version: link.and_then(|l| pinned_version(&by_id, l)),
            card_code: link.and_then(|l| l.card_code.clone()),
            current_turn_id: current.filter(|_| live),
            active_node_ids: if live {
                running_nodes(db, one).await?
            } else {
                Vec::new()
            },
            waiting_node_ids: if live {
                waiting_nodes(db, one, holds).await?
            } else {
                Vec::new()
            },
            summary: summary_line(one, row.waiting_count),
            handover,
            started_at_utc_ms: one.created_at_utc_ms,
            ended_at_utc_ms: (!live).then_some(one.updated_at_utc_ms),
            session: row,
        });
    }
    let top = by_id
        .get(top_id)
        .and_then(|top| top.launch_snapshot.as_ref());
    Ok(SessionPipelineResponse {
        top_session_id: rows.top_session_id,
        tree_flows: top
            .and_then(|snap| snap.tree_flows.clone())
            .unwrap_or_default(),
        nodes,
    })
}

/// The version the parent's flow step that started `link`'s session pinned, as its parent
/// froze the step.
fn pinned_version(
    tree: &BTreeMap<&SessionId, &Session>,
    link: &ChildSessionLink,
) -> Option<NonZeroU32> {
    let parent = tree.get(&link.parent_session_id)?;
    let steps = parent
        .launch_snapshot
        .as_ref()?
        .flow
        .subflow_nodes
        .as_ref()?;
    let step = steps.iter().find(|s| s.node_id == link.parent_node_id)?;
    step.pinned_version
}

/// The nodes of `session`'s runs going now that are running.
async fn running_nodes(db: &WorkspaceDb, session: &Session) -> Result<Vec<NodeId>, DaemonError> {
    let checkpoints = db.list_checkpoints(&session.id).await?;
    let runs: BTreeSet<&RunId> = (checkpoints.iter())
        .filter(|cp| cp.state == CardExecutionState::Running)
        .filter_map(|cp| cp.run_id.as_ref())
        .collect();
    let runs: Vec<RunId> = runs.into_iter().cloned().collect();
    let nodes = db
        .running_nodes(&runs)
        .await?
        .into_iter()
        .map(|(_, node)| node);
    Ok(nodes.collect::<BTreeSet<_>>().into_iter().collect())
}

/// The nodes of `session` waiting for the person: its open gates on a node, its questions not
/// answered yet and the breakpoints held on it.
async fn waiting_nodes(
    db: &WorkspaceDb,
    session: &Session,
    holds: &[HeldBreakpoint],
) -> Result<Vec<NodeId>, DaemonError> {
    let gates = db.list_gates(Some(&session.id)).await?;
    let gates = (gates.into_iter())
        .filter(|(gate, open)| *open && gate_closed_by(session, gate).is_none())
        .filter_map(|(gate, _)| gate.node_id);
    let asked = db.list_pending_questions(Some(&session.id)).await?;
    let held = (holds.iter()).filter(|h| h.held.session_id == session.id);
    let nodes: BTreeSet<NodeId> = gates
        .chain(asked.into_iter().map(|q| q.node_id))
        .chain(held.map(|h| h.held.node_id.clone()))
        .collect();
    Ok(nodes.into_iter().collect())
}

const fn status_words(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Running => "Running",
        SessionStatus::NeedsYou => "Needs you",
        SessionStatus::BlockedNeedsYou => "Blocked, needs you",
        SessionStatus::Pausing => "Pausing",
        SessionStatus::Paused => "Paused",
        SessionStatus::BetweenRounds => "Between rounds",
        SessionStatus::Completed => "Completed",
        SessionStatus::Failed => "Failed",
        SessionStatus::Stopped => "Stopped",
        SessionStatus::StoppedAtLimit => "Stopped at its limit",
        SessionStatus::Cancelled => "Cancelled",
    }
}

/// One line on where `session` stands, from its records only: its status, the step of its
/// round it is in (or how many are done) and how much waits for the person.
pub(crate) fn summary_line(session: &Session, waiting: u32) -> String {
    let in_round =
        |t: &&SessionTurn| t.round == session.current_round && t.status != TurnStatus::Skipped;
    let steps: Vec<&SessionTurn> = session.turns.iter().filter(in_round).collect();
    let words = status_words(session.status);
    let at = (steps.iter().enumerate())
        .find(|(_, t)| session.active_turn_id.as_ref() == Some(&t.id))
        .filter(|_| !is_ended(session.status));
    let total = steps.len();
    let mut line = match at {
        Some((i, turn)) => {
            let title = turn.title.split_whitespace().collect::<Vec<_>>().join(" ");
            format!(
                "{words} at step {} of {total}, {title}.",
                i.saturating_add(1)
            )
        }
        None if total > 0 => {
            let done = steps
                .iter()
                .filter(|t| t.status == TurnStatus::Done)
                .count();
            format!("{words}, {done} of {total} steps done.")
        }
        None => format!("{words}."),
    };
    if waiting > 0 {
        line.push_str(&format!(" {waiting} waiting for you."));
    }
    line
}

#[cfg(test)]
mod tests {
    use flow_contracts::{SessionStatus, TurnId, TurnStatus};

    use super::summary_line;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_summary_says_the_step_or_how_many_are_done_and_what_waits() -> TestResult {
        let turn = |id: &str, round: u32, status: &str| {
            serde_json::json!({ "id": id, "session_id": "ses_1", "order_index": 0, "round": round,
                "title": format!("Draw\n {id}"), "requires": "", "human_gate": false,
                "loop_label": null, "status": status, "started_at_utc_ms": null,
                "ended_at_utc_ms": null, "duration_ms": 0,
                "tokens": { "input_tokens": 0, "output_tokens": 0 }, "agents": [], "outputs": [],
                "conversation": [], "activity": [],
                "output_spec": { "requirement": "None", "expected_kind": null, "description": "" } })
        };
        let session = serde_json::json!({ "id": "ses_1", "project_id": null, "project_name": "P",
            "title": "S", "brief": "", "status": "Running", "yolo_enabled": false,
            "delivered_round": 0, "current_round": 2, "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName", "active_turn_id": "t2", "linked_run_id": null,
            "turns": [turn("t0", 1, "Done"), turn("t1", 2, "Done"), turn("t9", 2, "Skipped"),
                turn("t2", 2, "Running")],
            "cards": [], "timeline": [], "assets": [], "created_at_utc_ms": 1,
            "updated_at_utc_ms": 2 });
        let mut session: flow_contracts::Session = serde_json::from_value(session)?;
        let mut lines = vec![summary_line(&session, 0)];
        session.status = SessionStatus::NeedsYou;
        lines.push(summary_line(&session, 2));
        session.status = SessionStatus::Completed;
        if let Some(last) = session.turns.last_mut() {
            last.status = TurnStatus::Done;
        }
        lines.push(summary_line(&session, 0));
        (session.status, session.turns) = (SessionStatus::Paused, Vec::new());
        session.active_turn_id = Some(TurnId::new("t2"));
        lines.push(summary_line(&session, 0));
        assert_eq!(
            lines,
            [
                "Running at step 2 of 2, Draw t2.",
                "Needs you at step 2 of 2, Draw t2. 2 waiting for you.",
                "Completed, 2 of 2 steps done.",
                "Paused."
            ]
        );
        Ok(())
    }
}

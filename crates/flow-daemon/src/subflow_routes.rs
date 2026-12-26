#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! "Start it again" on a flow step (NESTED-04C): the next attempt of the step's session inside,
//! and a retry of the parent's failed work that waits for it. The tree a session is in
//! (NESTED-05), read only.

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    CardExecutionState, ChildSessionLink, FieldValidationError, NodeId, RunKeyScope, Session,
    SessionCheckpoint, SessionId, SessionTreeResponse, TokenUsage, TurnStatus, now_utc_ms,
    session_runtime::HeldBreakpoint,
};
use flow_engine::session_engine::tree::{
    SessionTreeCounts, build_session_tree_rows, subflow_terminal_action,
};

use crate::{
    db::WorkspaceDb,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    sessions_db::{apply_turn_status_transition, compute_session_status, make_turn_activity_item},
    sessions_routes::{find_session_store_for_write, wake_driver},
    subflow_driver::restart_child,
};

/// How many times the retry's session write is tried when another write meets it.
const WRITE_TRIES: usize = 16;

pub fn subflow_router() -> Router<AppState> {
    Router::new()
        .route(
            "/sessions/{id}/subflows/{node_id}/restart",
            post(restart_subflow),
        )
        .route("/sessions/{id}/tree", get(get_session_tree))
}

/// The tree the session is in, read from its top whether it is the top or a session inside:
/// each session with its own waits (open gates, questions, held breakpoints), cards, tokens and
/// time, and the sums. Reads only: the store opened read-only, nothing started.
async fn get_session_tree(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionTreeResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (asked, held) = (&sid, &state.session_drivers.held);
    let found = (state.workspaces).search(&state.db, false, |entry, store| async move {
        let project = Some((&entry.id, entry.name.as_str()));
        let db = store.db();
        let Some(session) = db.get_session(asked, project).await? else {
            return Ok(None);
        };
        let top = session
            .child_of
            .map_or(session.id, |link| link.top_session_id);
        let tree = db.session_tree(&top, project).await?;
        let counts = tree_counts(db, &tree, &held.undecided()).await?;
        Ok(Some(build_session_tree_rows(&top, &tree, &counts)))
    });
    let tree = found.await?;
    Ok(Json(
        tree.into_write_result(format!("Session '{sid}' not found"))?,
    ))
}

/// Each session of `tree` with its own numbers, its waits counted with the breakpoints held
/// on it (of `holds`). Reads only.
pub(crate) async fn tree_counts(
    db: &WorkspaceDb,
    tree: &[Session],
    holds: &[HeldBreakpoint],
) -> Result<BTreeMap<SessionId, SessionTreeCounts>, DaemonError> {
    let mut counts = BTreeMap::new();
    for one in tree {
        let held = holds.iter().filter(|h| h.held.session_id == one.id).count();
        let held = u32::try_from(held).unwrap_or(u32::MAX);
        let waiting = db.count_waiting(one).await?.saturating_add(held);
        counts.insert(one.id.clone(), own_counts(one, waiting));
    }
    Ok(counts)
}

/// One session's own numbers in its tree: `waiting` as read, its cards, and its turns' tokens
/// and time (as its Usage view sums them).
fn own_counts(session: &Session, waiting: u32) -> SessionTreeCounts {
    let turns = session.turns.iter();
    let tokens = (turns.clone()).fold(TokenUsage::default(), |sum, t| {
        sum.saturating_add(&t.tokens)
    });
    let reported = (turns.clone().flat_map(|t| &t.agents)).map(|a| a.reported_tokens);
    SessionTreeCounts {
        waiting_count: waiting,
        cards_count: u32::try_from(session.cards.len()).unwrap_or(u32::MAX),
        tokens,
        tokens_not_reported: not_reported(tokens, reported),
        active_ms: turns.fold(0, |sum, t| sum.saturating_add(t.duration_ms)),
    }
}

/// Whether a session's tokens read "not reported": it counted none, and a CLI of its agents left
/// a count out (FTR-USAGE: never a 0 for a count nobody reported).
fn not_reported(
    counted: TokenUsage,
    mut agents: impl Iterator<Item = Option<flow_contracts::ReportedTokens>>,
) -> bool {
    counted.input_tokens == 0
        && counted.output_tokens == 0
        && agents.any(|r| r.is_some_and(|r| r.input_tokens.is_none() || r.output_tokens.is_none()))
}

fn refused(code: &str, why: String) -> Spec002ApiError {
    let field = FieldValidationError {
        field: "node_id".to_owned(),
        code: code.to_owned(),
        message: why.clone(),
    };
    Spec002ApiError::conflict(why, vec![field])
}

/// Starts the latest session inside the flow step `node_id` again as its next attempt, from
/// the same commits, and opens the next attempt of the parent's work that failed with it; that
/// work finds the new session and waits for it. 202 with the new session. 409 while the latest
/// session inside has not ended, and when the parent's work did not fail.
async fn restart_subflow(
    State(state): State<AppState>,
    AxumPath((id, node_id)): AxumPath<(String, String)>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    let (sid, node_id) = (SessionId::new(id), NodeId::new(node_id));
    let (store, _) = find_session_store_for_write(&state, &sid).await?;
    let db = store.db();
    let old = latest_child(db, &sid, &node_id).await?;
    let (Some(old), Some(link)) = (old.as_ref(), old.as_ref().and_then(|o| o.child_of.clone()))
    else {
        return Err(Spec002ApiError::not_found(format!(
            "The flow step '{node_id}' has started no session inside"
        )));
    };
    if subflow_terminal_action(old.status, None).is_none() {
        let why =
            "The session inside has not ended: go on inside, or stop it, before starting it again.";
        return Err(refused("child_running", why.to_owned()));
    }
    // Checked before the new session starts, so a refusal leaves nothing behind.
    if failed_unit(&db.list_checkpoints(&sid).await?, &link).is_none() {
        return Err(not_failed());
    }
    let child = restart_child(&state, db, old).await;
    let child = child.map_err(|e| Spec002ApiError::unprocessable(e.to_string(), Vec::new()))?;
    retry_unit(db, &link).await?;
    wake_driver(&state, &store, &sid).await;
    Ok((StatusCode::ACCEPTED, Json(child)))
}

fn not_failed() -> Spec002ApiError {
    let why = "Only a step that failed starts its session inside again.";
    refused("step_not_failed", why.to_owned())
}

/// The session inside `parent`'s flow step `node` started last.
async fn latest_child(
    db: &WorkspaceDb,
    parent: &SessionId,
    node: &NodeId,
) -> Result<Option<Session>, DaemonError> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM sessions WHERE parent_session_id = ?1
         AND json_extract(session_json, '$.child_of.parent_node_id') = ?2
         ORDER BY created_at_utc_ms DESC, parent_attempt DESC LIMIT 1",
    )
    .bind(parent.as_str())
    .bind(node.as_str())
    .fetch_optional(db.pool())
    .await?;
    match id {
        Some(id) => db.get_session(&SessionId::new(id), None).await,
        None => Ok(None),
    }
}

/// The latest attempt of the parent's unit whose work started `link`'s session, when it failed.
fn failed_unit<'a>(
    checkpoints: &'a [SessionCheckpoint],
    link: &ChildSessionLink,
) -> Option<&'a SessionCheckpoint> {
    let ours = |cp: &SessionCheckpoint| {
        let scope = RunKeyScope::of_attempt(cp, checkpoints);
        link.parent_run_key.starts_with(&format!("{scope}/"))
    };
    let unit = (checkpoints.iter())
        .filter(|cp| ours(cp))
        .max_by_key(|cp| cp.attempt)?;
    let latest = (checkpoints.iter())
        .filter(|cp| cp.turn_id == unit.turn_id && cp.card_id == unit.card_id)
        .filter(|cp| cp.round == unit.round)
        .max_by_key(|cp| cp.attempt)?;
    (latest.state == CardExecutionState::Failed && ours(latest)).then_some(latest)
}

/// Opens the next attempt of the failed unit of `link`'s work, as "Retry turn" does for it.
async fn retry_unit(db: &WorkspaceDb, link: &ChildSessionLink) -> Result<(), Spec002ApiError> {
    let sid = &link.parent_session_id;
    for _ in 0..WRITE_TRIES {
        let gone = || Spec002ApiError::not_found(format!("Session '{sid}' not found"));
        let mut session = db.get_session(sid, None).await?.ok_or_else(gone)?;
        let checkpoints = db.list_checkpoints(sid).await?;
        let cp = failed_unit(&checkpoints, link).ok_or_else(not_failed)?;
        let now = now_utc_ms();
        let retry = SessionCheckpoint {
            attempt: cp.attempt.saturating_add(1),
            state: CardExecutionState::Pending,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            verdict_approved: None,
            ended_by: None,
            updated_at_utc_ms: now,
            ..cp.clone()
        };
        let read = session.updated_at_utc_ms;
        let turn = session.turns.iter_mut().find(|t| t.id == cp.turn_id);
        let turn = turn.ok_or_else(|| Spec002ApiError::not_found("The step's turn is gone"))?;
        apply_turn_status_transition(turn, TurnStatus::Pending, now);
        let said = make_turn_activity_item("Start it again asked for".to_owned(), now);
        turn.activity.push(said);
        session.status = compute_session_status(&session.turns, &session.cards);
        session.updated_at_utc_ms = now;
        match db.update_session(&session, read).await {
            Err(DaemonError::Conflict { .. }) => continue,
            Ok(Some(_)) => return Ok(db.save_checkpoint(&retry).await?),
            Ok(None) => return Err(gone()),
            Err(err) => return Err(err.into()),
        }
    }
    let why = "The session kept changing; try again";
    Err(Spec002ApiError::conflict(why, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::ReportedTokens;

    #[test]
    fn a_tree_row_says_not_reported_only_when_nothing_was_counted() {
        let left_out = Some(ReportedTokens {
            input_tokens: Some(0),
            output_tokens: None,
            cached_tokens: None,
        });
        let whole = Some(ReportedTokens {
            input_tokens: Some(0),
            output_tokens: Some(0),
            cached_tokens: None,
        });
        let none = TokenUsage::default();
        let some = TokenUsage {
            input_tokens: 12,
            output_tokens: 0,
        };
        assert!(not_reported(none, [whole, left_out].into_iter()));
        assert!(!not_reported(some, [left_out].into_iter()));
        assert!(!not_reported(none, [whole, None].into_iter()));
    }
}

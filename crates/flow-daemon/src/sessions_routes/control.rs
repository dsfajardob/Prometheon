//! Session retrieval, metadata updates, deletion, lifecycle control (pause/resume/stop/cancel/finish), and rounds.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::Arc,
};

use axum::{
    Json,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode, header},
};
use flow_contracts::session_runtime::{Actor, PauseReason, SessionCommand};
use flow_contracts::{
    AttemptEnd, BoardColumn, CardExecutionState, CardId, FieldValidationError, NewEvent, NodeId,
    ProjectId, Session, SessionCheckpoint, SessionEvent, SessionId, SessionPlanResponse,
    SessionStatus, StepMode, TurnId, TurnStatus, UpdateSessionRequest, UpdateSessionYoloRequest,
    YoloConfig, now_utc_ms,
};
use flow_contracts::{
    DEFAULT_KEPT_ROUNDS, SessionRoundsResponse, SessionStop, StopCause, StopRoundsRequest,
    StopWhen, settings::MAX_CHOSEN_PARALLEL_CARDS,
};
use flow_engine::session_engine::{
    cards::asks_changed,
    decide::CardsAtOnce,
    gates::EngineGate,
    lifecycle::{
        Lifecycle, LifecycleError, LifecycleRequest, is_ended, keep_block, transition,
        work_stopped_at,
    },
    progress::{
        active_nodes, round_selection, running_card_runs, turn_card_progress, works_on_cards,
    },
    rounds::{resolved_repeat, round_plan},
    run_graph::{session_run_graph, turn_steps},
    state::SessionState,
    tree::parent_resume_lifts,
    waves::compute_waves,
};
use serde::Deserialize;

use crate::{
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    session_driver::{RUN_GONE, remove_session_card_worktrees},
    session_estimates::refreshed_session,
    sessions_db::{apply_turn_status_transition, make_activity_item_at},
    workspace_stores::{
        ORPHANED_RUN_REASON, WorkspaceLookup, WorkspaceSearch, WorkspaceStore, WorkspaceUnavailable,
    },
};

use super::{
    SessionTries, find_session_store, find_session_store_for_write,
    launch::{launch_yolo, log_yolo, user_settings, yolo_in_force},
    write_session,
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CompareQuery {
    left: String,
    right: String,
}

/// `GET /api/sessions/compare?left=&right=`: two sessions of one flow side by side; sessions of
/// different flows (or without one) answer 400.
pub(super) async fn compare_two_sessions(
    State(state): State<AppState>,
    Query(query): Query<CompareQuery>,
) -> Result<Json<flow_contracts::SessionCompareResponse>, Spec002ApiError> {
    let mut found = Vec::with_capacity(2);
    for id in [query.left, query.right] {
        let sid = SessionId::new(id);
        let (_, session) = find_session_store(&state, &sid, false)
            .await?
            .into_write_result(format!("Session '{sid}' not found"))?;
        found.push(session);
    }
    let (Some(left), Some(right)) = (found.first(), found.get(1)) else {
        return Err(Spec002ApiError::bad_request("Two sessions are needed."));
    };
    flow_engine::session_compare::compare_sessions(left, right)
        .map(Json)
        .map_err(|refusal| Spec002ApiError::bad_request(refusal.message()))
}

/// `GET /api/sessions/{id}?project_id=`: the project the caller believes holds the session.
#[derive(Debug, Default, Deserialize)]
pub(super) struct GetSessionQuery {
    #[serde(default)]
    project_id: Option<String>,
}

pub(super) async fn get_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<GetSessionQuery>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    if let Some(project_id) = query.project_id {
        return get_session_in_project(&state, &session_id, &ProjectId::new(project_id))
            .await
            .map(Json);
    }
    let sid = &session_id;
    let state = &state;
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| async move {
            let project = Some((&entry.id, entry.name.as_str()));
            let Some(session) = store.db().get_session(sid, project).await? else {
                return Ok(None);
            };
            // Card Git state is stored by whoever changes it (`card_git`): read, never Git.
            Ok(Some(with_stopped_by(&store, session).await?))
        })
        .await?;
    // A folder the daemon cannot open now may hold the session: 409 workspace_unavailable, not
    // 404, so a page keeps it rather than closing it as gone.
    let session = found.into_write_result(format!("Session '{session_id}' not found"))?;
    Ok(Json(session))
}

/// The session read from its project's folder only: 404 when the project or the session is not
/// there, 409 workspace_unavailable only when that folder itself cannot be opened (another
/// folder that cannot be opened changes nothing). Reads only.
async fn get_session_in_project(
    state: &AppState,
    session_id: &SessionId,
    project_id: &ProjectId,
) -> Result<Session, Spec002ApiError> {
    let not_found = || Spec002ApiError::not_found(format!("Session '{session_id}' not found"));
    let Some(entry) = state.db.get_workspace(project_id).await? else {
        return Err(not_found());
    };
    let store = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => store,
        WorkspaceLookup::Unavailable(reason) => return Err(reason.into_api_error()),
        WorkspaceLookup::Outdated(paths) => {
            return Err(WorkspaceUnavailable::outdated(&paths.workspace_root).into_api_error());
        }
        WorkspaceLookup::Uninitialized(_) => return Err(not_found()),
    };
    let project = Some((&entry.id, entry.name.as_str()));
    let Some(session) = store.db().get_session(session_id, project).await? else {
        return Err(not_found());
    };
    Ok(with_stopped_by(&store, session).await?)
}

/// A session a route answers with, its stopped work marked from one read of its checkpoints.
pub(super) async fn with_stopped_by(
    store: &WorkspaceStore,
    mut session: Session,
) -> Result<Session, DaemonError> {
    let checkpoints = store.db().list_checkpoints(&session.id).await?;
    fill_stopped_by(&mut session, &checkpoints);
    // A card's failure shows only while its last move is the one that failure made (best
    // effort: a log that cannot be read gives none).
    let moves = if super::failures::any_card_failed(&checkpoints) {
        let log = store.db().event_store().selection_events(&session.id).await;
        log.unwrap_or_default()
    } else {
        Vec::new()
    };
    super::failures::fill_failures(&mut session, &checkpoints, &moves);
    Box::pin(fill_card_work(store, &mut session, &checkpoints)).await?;
    // Which cards ask something their last run did not read.
    for card in &mut session.cards {
        card.asks_changed = asks_changed(card).then_some(true);
    }
    Ok(crate::card_git::present_card_git(session))
}

/// Fills what a read derives of the session's card work, only on the copy a route answers
/// with (the store never keeps it): the flow's nodes that work on cards now, from the running
/// nodes of the runs of the cards' current attempts, on each per-card turn how many of the
/// round's selected cards moved on, and on each Backlog card whether this round's selection
/// gate chose it while its work has not started. Reads only.
async fn fill_card_work(
    store: &WorkspaceStore,
    session: &mut Session,
    checkpoints: &[SessionCheckpoint],
) -> Result<(), DaemonError> {
    for card in &mut session.cards {
        card.chosen_for_round = None;
    }
    let Some(snap) = session.launch_snapshot.as_ref() else {
        return Ok(());
    };
    let db = store.db();
    let card_runs = running_card_runs(checkpoints);
    if !card_runs.is_empty() {
        let runs: Vec<_> = card_runs.iter().map(|(_, run_id)| run_id.clone()).collect();
        let graph = session_run_graph(snap).map_or_default(|g| g.nodes);
        let work = graph.into_iter().filter(|n| works_on_cards(&n.kind));
        let flow_nodes: BTreeSet<NodeId> = work.map(|n| n.id).collect();
        let mut node_runs = db.running_nodes(&runs).await?;
        node_runs.retain(|(_, node_id)| flow_nodes.contains(node_id));
        let active = active_nodes(&card_runs, &node_runs);
        session.active_nodes = (!active.is_empty()).then_some(active);
    }
    let steps = turn_steps(&session.turns, &snap.flow.turns).into_iter();
    let steps: Vec<_> = steps
        .filter(|(t, _)| t.status != TurnStatus::Skipped)
        .collect();
    let gated = (steps.iter().filter_map(|(_, step)| step.as_ref())).any(|s| {
        s.gate
            .as_ref()
            .is_some_and(|g| g.kind == flow_contracts::GateKind::SelectItems)
    });
    let per_card: BTreeSet<TurnId> = (steps.iter())
        .filter(|(_, step)| step.is_some_and(|s| s.step_mode == Some(StepMode::PerCardLoop)))
        .map(|(turn, _)| turn.id.clone())
        .collect();
    if (per_card.is_empty() && !gated) || session.current_round == 0 {
        return Ok(());
    }
    let log = (db.event_store().selection_events(&session.id).await).map_err(DaemonError::from)?;
    let selected = round_selection(&session.cards, gated, &log).unwrap_or_default();
    let progress = turn_card_progress(&session.cards, &selected);
    for turn in (session.turns.iter_mut()).filter(|t| per_card.contains(&t.id)) {
        turn.card_progress = progress;
    }
    if gated && !is_ended(session.status) {
        let started: BTreeSet<&CardId> = checkpoints
            .iter()
            .filter(|cp| cp.round == Some(session.current_round))
            .filter_map(|cp| cp.card_id.as_ref())
            .collect();
        let chosen: BTreeSet<&CardId> = selected.iter().collect();
        for card in &mut session.cards {
            if card.column == BoardColumn::Backlog
                && chosen.contains(&card.id)
                && !started.contains(&card.id)
            {
                card.chosen_for_round = Some(true);
            }
        }
    }
    Ok(())
}

/// Marks the turns and cards whose work stopped part-way and waits to run again. A unit (turn
/// or card slot) waits when its latest attempt is pending with no run and the attempt before it
/// ended by a pause, stop now or a stopped daemon; rows from before `ended_by` tell the last by
/// their error text. `checkpoints` come oldest attempt first within each unit.
fn fill_stopped_by(session: &mut Session, checkpoints: &[SessionCheckpoint]) {
    type Slot<'a> = (&'a TurnId, Option<&'a CardId>);
    let mut slots: BTreeMap<Slot<'_>, (Option<&SessionCheckpoint>, &SessionCheckpoint)> =
        BTreeMap::new();
    for cp in checkpoints {
        let key = (&cp.turn_id, cp.card_id.as_ref());
        let before = slots.get(&key).map(|&(_, latest)| latest);
        slots.insert(key, (before, cp));
    }
    for ((turn_id, card_id), (before, latest)) in slots {
        let asked_again = latest.state == CardExecutionState::Pending && latest.run_id.is_none();
        let Some(before) =
            before.filter(|b| asked_again && b.attempt.saturating_add(1) == latest.attempt)
        else {
            continue;
        };
        let legacy = before.state == CardExecutionState::Failed
            && (before.error.as_deref())
                .is_some_and(|e| [RUN_GONE, ORPHANED_RUN_REASON].contains(&e));
        let Some(end) = before.ended_by.or(legacy.then_some(AttemptEnd::Shutdown)) else {
            continue;
        };
        if let Some(turn) = session.turns.iter_mut().find(|t| &t.id == turn_id) {
            turn.stopped_by = Some(end);
        }
        if let Some(card) = card_id.and_then(|id| session.cards.iter_mut().find(|c| &c.id == id)) {
            card.stopped_by = Some(end);
        }
    }
}

pub(super) async fn update_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateSessionRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    // `If-Match` names the version (`updated_at_utc_ms`) the client read; a stale one is a 409.
    let if_match = headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok());
    let if_match = if_match.and_then(|v| v.trim().trim_matches('"').parse().ok());
    let cards_at_once_before = session.max_parallel_cards;
    let mut tries = SessionTries::new(&store, session);
    let (mut saved, yolo_changed, timing_changed) = loop {
        let session = tries.next().await?;
        let req = req.clone();
        if let Some(done) = update_session_once(&state, &store, session, req, if_match).await? {
            break done;
        }
    };
    if yolo_changed {
        wake_driver(&state, &store, &session_id).await;
    }
    if saved.max_parallel_cards != cards_at_once_before {
        // The change is logged, the forecast worked out again under it, and a pass waiting on
        // its runs picks cards again now.
        let event = SessionEvent::CardsAtOnceChanged {
            count: saved.max_parallel_cards,
            by: Actor::User,
        };
        let runs = &state.run_manager;
        // The number is kept already: a log that cannot be written is said, not answered.
        let logged =
            crate::session_driver::commit_session_event(&store, runs, &session_id, None, event);
        if let Err(err) = logged.await {
            tracing::warn!(session = %session_id, %err, "the change of cards at once was not logged");
        }
        saved = Box::pin(refreshed_session(&store, runs, saved)).await;
        state.session_drivers.nudge(&session_id);
    }
    // A session that was stopped, cancelled or failed never delivers on its own: Deliver now
    // still does. One without a flow has no driver to ask.
    let ended_otherwise = matches!(
        saved.status,
        SessionStatus::Cancelled
            | SessionStatus::Stopped
            | SessionStatus::StoppedAtLimit
            | SessionStatus::Failed
    );
    if timing_changed && saved.launch_snapshot.is_some() && !ended_otherwise {
        // Cards the new timing makes due are delivered by the session's driver, which owns the
        // Git writes; the answer does not wait for that delivery (the status bar follows it).
        let (state, store, sid) = (state.clone(), Arc::clone(&store), session_id.clone());
        tokio::spawn(async move {
            let runs = Arc::clone(&state.run_manager);
            let command = vec![SessionCommand::DeliveryTimingChanged];
            let asked = state
                .session_drivers
                .ask(store, runs, sid.clone(), command)
                .await;
            if let Err(err) = asked {
                tracing::warn!(session = %sid, error = ?err, "the new delivery timing was not applied");
            }
        });
    }
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// One try of [`update_session`] on `session` as read: the saved session and whether YOLO and
/// the delivery timing changed. Without `If-Match`, `Ok(None)` when its write met another write.
/// A retry logs no second YOLO change: it reads the switches the first try logged.
async fn update_session_once(
    state: &AppState,
    store: &WorkspaceStore,
    mut session: Session,
    req: UpdateSessionRequest,
    if_match: Option<i64>,
) -> Result<Option<(Session, bool, bool)>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = if_match.unwrap_or(session.updated_at_utc_ms);

    let mut errors = Vec::new();
    if let Some(raw_title) = req.title {
        let trimmed = raw_title.trim();
        if trimmed.is_empty() {
            errors.push(FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Session title must not be empty".to_owned(),
            });
        } else {
            trimmed.clone_into(&mut session.title);
        }
    }

    if let Some(cap) = req.max_parallel_cards
        && cap.get() > MAX_CHOSEN_PARALLEL_CARDS
    {
        errors.push(FieldValidationError {
            field: "max_parallel_cards".to_owned(),
            code: "too_many".to_owned(),
            message: format!("At most {MAX_CHOSEN_PARALLEL_CARDS} cards can run at once"),
        });
    }
    if req.max_parallel_cards.is_some() && req.reset_max_parallel_cards == Some(true) {
        errors.push(FieldValidationError {
            field: "reset_max_parallel_cards".to_owned(),
            code: "both_given".to_owned(),
            message: "Choose a number of cards at once or each step's own number, not both"
                .to_owned(),
        });
    }

    if let Some(ref turn_id) = req.active_turn_id
        && !session.turns.iter().any(|turn| &turn.id == turn_id)
    {
        errors.push(FieldValidationError {
            field: "active_turn_id".to_owned(),
            code: "turn_not_found".to_owned(),
            message: format!("Turn '{turn_id}' does not exist in session '{session_id}'"),
        });
    }

    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Session update validation failed",
            errors,
        ));
    }

    if let Some(flow_id) = req.flow_id {
        session.flow_id = Some(flow_id);
    }
    if let Some(status) = req.status {
        session.status = status;
    }
    let yolo_changed = req
        .yolo_enabled
        .is_some_and(|on| on != session.yolo_enabled);
    if let Some(yolo_enabled) = req.yolo_enabled {
        session.yolo_enabled = yolo_enabled;
    }
    if yolo_changed && session.yolo_enabled {
        // Turned on, YOLO follows the switches last logged for the session, else those a
        // launch would put in force; it stays off when neither has one on.
        let events = store.db().event_store();
        let latest = events.latest_settings(&session_id).await;
        let logged = latest.map_err(DaemonError::from)?.and_then(|s| {
            yolo_in_force(&YoloConfig {
                auto_resolve_gates: s.auto_resolve_gates,
                auto_answer_questions: s.auto_answer_questions,
            })
        });
        session.yolo = if let Some(yolo) = logged {
            Some(yolo)
        } else {
            let snap = session.launch_snapshot.as_ref();
            // The switches resolved at launch (in the snapshot, else on a session without
            // one); a session from before they were stored resolves them now, without the
            // user's settings, as it always did (D-066).
            let resolved = snap.and_then(|s| s.resolved_yolo.clone());
            let yolo = if let Some(resolved) = resolved.or_else(|| session.launch_yolo.clone()) {
                resolved
            } else {
                let record = store.db().get_workspace_project().await?;
                let project = record.and_then(|r| r.settings).and_then(|s| s.yolo);
                let flow_id = session.flow_id.as_ref();
                let chosen = snap.and_then(|s| s.yolo.as_ref());
                let flow = snap.map(|s| &s.flow);
                launch_yolo(state, chosen, project.as_ref(), flow_id, flow, None).await
            };
            let yolo = yolo_in_force(&yolo);
            if yolo.is_some() {
                log_yolo(events, &session, yolo.as_ref()).await?;
            }
            yolo
        };
        session.yolo_enabled = session.yolo.is_some();
    } else if yolo_changed {
        session.yolo = None;
    }
    if let Some(delivered_round) = req.delivered_round {
        session.delivered_round = delivered_round;
    }
    if let Some(current_round) = req.current_round {
        session.current_round = current_round;
    }
    let timing_changed = req
        .delivery_policy
        .is_some_and(|p| p != session.delivery_policy);
    if let Some(delivery_policy) = req.delivery_policy {
        session.delivery_policy = delivery_policy;
    }
    if let Some(commit_author_mode) = req.commit_author_mode {
        session.commit_author_mode = commit_author_mode;
    }
    if let Some(active_turn_id) = req.active_turn_id {
        session.active_turn_id = Some(active_turn_id);
    }
    if let Some(after_restart) = req.after_restart {
        session.after_restart = Some(after_restart);
    }
    if let Some(cap) = req.max_parallel_cards {
        session.max_parallel_cards = Some(cap);
    }
    if req.reset_max_parallel_cards == Some(true) {
        session.max_parallel_cards = None;
    }

    session.updated_at_utc_ms = now_utc_ms();

    let written = match if_match {
        // The client's own version: a stale one stays its 409 (`stale_version`), never retried.
        Some(_) => Some(
            store
                .db()
                .update_session(&session, read)
                .await?
                .ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Session '{session_id}' not found"))
                })?,
        ),
        None => write_session(store, &session, read).await?,
    };
    Ok(written.map(|saved| (saved, yolo_changed, timing_changed)))
}

/// Replaces the YOLO switches of a session in force from its next pass on (decisions already
/// made stay) and logs the settings now in force as `SettingsChanged`.
pub(super) async fn update_session_yolo(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateSessionYoloRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    // YOLO is on exactly while one of its switches is.
    let yolo = yolo_in_force(&req.yolo);
    // The log first: a pass that finds YOLO on already reads these switches, and one that
    // still finds it on after it is turned off decides with none.
    log_yolo(store.db().event_store(), &session, yolo.as_ref()).await?;
    // Then the flag, read again whenever a driver wrote the session meanwhile, until it
    // lands (bounded): the log and the session never disagree for longer than that.
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let mut session = match tries.next().await {
            Ok(session) => session,
            Err(err) => break Err(err),
        };
        let read = session.updated_at_utc_ms;
        session.yolo_enabled = yolo.is_some();
        session.yolo.clone_from(&yolo);
        session.updated_at_utc_ms = now_utc_ms();
        match write_session(&store, &session, read).await {
            Ok(None) => {}
            Ok(Some(saved)) => break Ok(saved),
            Err(err) => break Err(err),
        }
    };
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved?).await?))
}

/// A soft delete; the body may choose undelivered branches of the delete preview for the purge
/// (`SoftDeleteRequest`), kept with the deleted session.
pub(super) async fn delete_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Result<StatusCode, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let db = store.db();
    if let Some(link) = &session.child_of {
        let top = db.get_session(&link.top_session_id, None).await?;
        let title = top.map_or_else(|| link.top_session_id.to_string(), |top| top.title);
        let why = format!("A session inside is deleted with its top session '{title}', not alone.");
        return Err(Spec002ApiError::conflict(why, Vec::new()));
    }
    let chosen = crate::retention::parse_chosen(&body)?;
    if !chosen.is_empty() {
        let tree = db.session_tree(&session_id, None).await?;
        let pid = session.project_id.as_ref();
        crate::retention::check_chosen(&state, &store, pid, &tree, false, &chosen).await?;
    }
    // The whole tree stops first, the top, then a level at a time, each session cut under its
    // control lock before the sessions inside it are read: one that has ended starts none, so
    // the tree read after is whole and nothing writes into a session going away.
    Box::pin(cut_before_delete(&state, &store, &session)).await;
    let (cancel, reason) = (SessionControl::Cancel, PauseReason::User);
    Box::pin(control_inside(&state, &store, &session_id, cancel, &reason)).await;
    let project = (session.project_id.as_ref()).map(|p| (p, session.project_name.as_str()));
    let tree = db.session_tree(&session_id, project).await?;
    for inside in tree.iter().skip(1) {
        Box::pin(cut_before_delete(&state, &store, inside)).await;
    }
    // A soft delete (RETENTION-04): the tree waits in Recently Deleted for 7 days with all it
    // holds; its usage is kept as day totals only when it is purged.
    let now = state.triggers.clock().now_utc_ms();
    if !db.set_session_mark(&session_id, true, Some(now)).await? {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    }
    // Their clean card checkouts go (their branches stay, so nothing is lost); one with
    // changes is kept.
    for one in &tree {
        remove_session_card_worktrees(&store, &state.run_manager, one).await;
    }
    db.set_purge_branches(&session_id, &chosen).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Purges the deleted (or live) top session `session_id` with every session inside it for
/// good: their finished runs are kept as day totals first, their stored diffs and per-run disk
/// folders (logs/scratch/art/media/docs) go. Their branches stay. `false` when there is no such
/// session.
pub(crate) async fn purge_session(
    state: &AppState,
    store: &WorkspaceStore,
    session_id: &SessionId,
) -> Result<bool, Spec002ApiError> {
    let tree = store.db().session_tree_with_deleted(session_id).await?;
    let now = state.triggers.clock().now_utc_ms();
    let offset = crate::triggers_service::utc_offset_minutes(state, now).await;
    let Some(purged_runs) = store
        .db()
        .delete_session_with_runs(session_id, offset)
        .await?
    else {
        return Ok(false);
    };
    for one in &tree {
        remove_session_card_worktrees(store, &state.run_manager, one).await;
        crate::change_sets_routes::remove_session_changes(store.paths(), &one.id).await;
    }
    let active_runs = state.run_manager.active_run_ids().await;
    remove_purged_run_artifacts(store.paths(), &purged_runs, &active_runs).await;
    Ok(true)
}

async fn remove_purged_run_artifacts(
    paths: &flow_contracts::WorkspacePaths,
    purged_runs: &[flow_contracts::RunId],
    active_runs: &BTreeSet<flow_contracts::RunId>,
) {
    for run_id in purged_runs {
        if active_runs.contains(run_id) {
            continue;
        }
        crate::session_storage::remove_run_docs(paths, run_id).await;
        crate::run_art::remove_run_art(paths, run_id).await;
        crate::run_media::remove_run_media(paths, run_id).await;
        if let Some(run_dir) = paths.run_dir(run_id)
            && let Ok(meta) = tokio::fs::symlink_metadata(&run_dir).await
            && meta.is_dir()
            && !meta.file_type().is_symlink()
            && let Err(err) = tokio::fs::remove_dir_all(&run_dir).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                run_id = %run_id,
                dir = %run_dir.display(),
                error = %err,
                "failed to remove purged session run directory"
            );
        }
    }
}

/// Cuts what runs of `session` before it is deleted: one that has not ended is cancelled (its
/// runs cut under its control lock, so its driver starts no other), then any run left is cut
/// and waited for.
async fn cut_before_delete(state: &AppState, store: &Arc<WorkspaceStore>, session: &Session) {
    let sid = &session.id;
    crate::coordinator_tools::cut_cards_step_run(state, sid);
    if !is_ended(session.status) {
        let (control, reason) = (SessionControl::Cancel, PauseReason::User);
        let cancel = control_one(state, store, sid.clone(), control, reason, false);
        if let Err(err) = Box::pin(cancel).await {
            tracing::warn!(session = %sid, error = %err.0.detail, "not cancelled before its delete");
        }
    }
    for run_id in state.run_manager.session_runs(sid).await {
        let _ = state.run_manager.cancel_run(&run_id).await;
    }
}

/// Wakes the session's driver after a change to its cards, turns or gates, so a session
/// waiting on that change goes on.
pub(crate) async fn wake_driver(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session_id: &SessionId,
) {
    let runs = Arc::clone(&state.run_manager);
    let drivers = &state.session_drivers;
    drivers
        .ensure(Arc::clone(store), runs, session_id.clone())
        .await;
}

/// What the user asks of a session from its header.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionControl {
    Pause,
    StopNow,
    Resume,
    Cancel,
    Finish,
    /// The person's stop now of a session that repeats: what runs is cut as a cancel cuts it,
    /// and it ends `Stopped` ([`stop_rounds`]).
    Stop,
}

type Controlled = Result<(StatusCode, Json<Session>), Spec002ApiError>;

pub(super) async fn pause_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::Pause).await
}

pub(super) async fn stop_session_now(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::StopNow).await
}

pub(super) async fn resume_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::Resume).await
}

pub(super) async fn cancel_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::Cancel).await
}

pub(super) async fn finish_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    control_session(&state, SessionId::new(id), SessionControl::Finish).await
}

/// What a resume reads of the session (here and after a restart): only which gates are still
/// open; it leaves them as they are.
pub(crate) async fn open_gates_state(
    db: &crate::db::WorkspaceDb,
    sid: &SessionId,
) -> Result<SessionState, DaemonError> {
    let mut gates = SessionState::new(Vec::new(), NonZeroU32::MIN);
    for (gate, _) in db.list_gates(Some(sid)).await?.into_iter().filter(|g| g.1) {
        let (round, decision) = (0, None);
        gates.gates.push(EngineGate {
            gate,
            round,
            decision,
        });
    }
    Ok(gates)
}

/// Pause (the runs going finish first), stop now (they are cut, kept to resume), resume,
/// cancel (cut) or finish (the runs going run to the end of their step, then the turns not done
/// are skipped). The pure lifecycle says which status follows; it is written with its event
/// under the lock a driver starts runs under, so the runs counted are all there are. Under that
/// lock a pause drains the runs going and a stop or cancel cuts them (the driver records
/// them); then the driver is woken. Answers 202, or
/// 409 when the session's status does not allow it; asking again changes nothing.
async fn control_session(state: &AppState, sid: SessionId, control: SessionControl) -> Controlled {
    // Boxed: the future holds whole sessions, and stays off the caller's stack.
    Box::pin(control_session_as(state, sid, control, PauseReason::User)).await
}

/// The Pause asked for in the session's chat: the user's own Pause. `true` when the session's
/// lifecycle moved; `false` when a pause was already under way or held (read under the lock).
pub(crate) async fn pause_session_as_coordinator(
    state: &AppState,
    sid: SessionId,
) -> Result<bool, Spec002ApiError> {
    let control = SessionControl::Pause;
    let moved = Box::pin(control_session_moved(
        state,
        sid,
        control,
        PauseReason::User,
    ))
    .await;
    moved.map(|(moved, _)| moved)
}

/// The person's stop now, paused with `reason` (the emergency stop's own). A pause already
/// under way keeps its own reason, read under the lock.
pub(crate) async fn stop_session_now_as(
    state: &AppState,
    sid: SessionId,
    reason: PauseReason,
) -> Controlled {
    Box::pin(control_session_as(
        state,
        sid,
        SessionControl::StopNow,
        reason,
    ))
    .await
}

async fn control_session_as(
    state: &AppState,
    sid: SessionId,
    control: SessionControl,
    reason: PauseReason,
) -> Controlled {
    let moved = Box::pin(control_session_moved(state, sid, control, reason)).await;
    moved.map(|(_, controlled)| controlled)
}

/// The session's own control, then the same control spread through the sessions inside it.
async fn control_session_moved(
    state: &AppState,
    sid: SessionId,
    control: SessionControl,
    reason: PauseReason,
) -> Result<(bool, (StatusCode, Json<Session>)), Spec002ApiError> {
    if control == SessionControl::Resume {
        crate::disclaimer::require_accepted(state).await?;
    }
    let (store, session) = find_session_store_for_write(state, &sid).await?;
    // A session paused at its cost limit goes on only once the limit was raised (FTR-PRICING).
    let at_limit = PauseReason::Limit {
        kind: flow_contracts::session_runtime::LimitKind::BilledCost,
    };
    if control == SessionControl::Resume && session.pause_reason.as_ref() == Some(&at_limit) {
        let over =
            crate::pricing_db::over_cost_limit(store.db().pool(), Some(&state.data_dir), &sid);
        if over
            .await
            .map_err(|e| Spec002ApiError::internal(e.to_string()))?
        {
            let detail = "Raise this session's limit first.";
            return Err(Spec002ApiError::conflict(detail, Vec::new()));
        }
    }
    let one = control_one(state, &store, sid.clone(), control, reason.clone(), false);
    let moved = Box::pin(one).await?;
    Box::pin(control_inside(state, &store, &sid, control, &reason)).await;
    Ok(moved)
}

/// The pause of a session's parent reaching `child`, started inside it after the pause spread
/// (the spread read the sessions inside before `child` was written): held with its parent, so
/// the parent's resume lifts it.
pub(crate) async fn pause_with_parent(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    child: &SessionId,
    reason: PauseReason,
) {
    let one = control_one(
        state,
        store,
        child.clone(),
        SessionControl::Pause,
        reason,
        true,
    );
    if let Err(err) = Box::pin(one).await {
        tracing::warn!(session = %child, error = %err.0.detail, "not paused with its parent");
    }
}

/// The stop of a session its own driver ended (its flow stopped it, at a gate or a limit, it
/// completed, or its pass failed), spread as the control route's stop is. Its future is named
/// `Send` here: the driver that awaits it is started by the wakes this spread makes.
pub(crate) fn stop_inside<'a>(
    state: &'a AppState,
    store: &'a Arc<WorkspaceStore>,
    root: &'a SessionId,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let (control, reason) = (SessionControl::Stop, PauseReason::User);
        Box::pin(control_inside(state, store, root, control, &reason)).await;
    })
}

/// Why the sessions inside a session whose pass failed are paused.
pub(crate) const PARENT_FAILED: &str = "the session it belongs to failed";

/// The pause of the sessions inside `root`, whose pass failed (its driver's own runs are cut):
/// they keep their work, a retry of their step resumes them and a stop of `root` stops them.
pub(crate) fn pause_inside<'a>(
    state: &'a AppState,
    store: &'a Arc<WorkspaceStore>,
    root: &'a SessionId,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        let reason = PauseReason::Failure {
            message: PARENT_FAILED.to_owned(),
        };
        let control = SessionControl::Pause;
        Box::pin(control_inside(state, store, root, control, &reason)).await;
    })
}

/// The resume of `child`, held with its parent, by the parent's step that waits for it again (a
/// retry after the parent's pass failed): as a parent's resume, it goes on with what it held.
pub(crate) async fn resume_with_parent(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    child: &SessionId,
) {
    let (control, reason) = (SessionControl::Resume, PauseReason::User);
    let one = control_one(state, store, child.clone(), control, reason.clone(), true);
    match Box::pin(one).await {
        Ok((true, _)) => Box::pin(control_inside(state, store, child, control, &reason)).await,
        Ok(_) => {}
        Err(err) => tracing::warn!(session = %child, error = %err.0.detail, "not resumed"),
    }
}

/// The stop of `child` and the sessions inside it, whose step's run was cancelled on its own.
pub(crate) async fn stop_with_parent(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    child: &SessionId,
) {
    let (control, reason) = (SessionControl::Stop, PauseReason::User);
    let one = control_one(state, store, child.clone(), control, reason.clone(), true);
    if let Err(err) = Box::pin(one).await {
        tracing::warn!(session = %child, error = %err.0.detail, "not stopped");
    }
    Box::pin(control_inside(state, store, child, control, &reason)).await;
}

/// Spreads `control` through the sessions inside `root` that have not ended, a level at a time
/// from the top, each under its own control lock (never two at once). It goes on below a session
/// that has ended, which may still hold one that has not. A resume goes down only through the
/// sessions it resumed: what waits under a session paused alone stays as it is.
async fn control_inside(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    root: &SessionId,
    control: SessionControl,
    reason: &PauseReason,
) {
    let mut level = vec![root.clone()];
    for _ in 0..flow_contracts::MAX_CHILD_DEPTH {
        let mut below = Vec::new();
        for parent in &level {
            let read = |live| async move {
                let found = store.db().child_session_ids(parent, live).await;
                found.unwrap_or_else(|err| {
                    tracing::warn!(session = %parent, error = %err, "sessions inside not read");
                    Vec::new()
                })
            };
            let (all, live) = (read(false).await, read(true).await);
            let (live, ended): (Vec<_>, Vec<_>) = all.into_iter().partition(|c| live.contains(c));
            if control != SessionControl::Resume {
                below.extend(ended);
            }
            for child in live {
                let one = control_one(state, store, child.clone(), control, reason.clone(), true);
                match Box::pin(one).await {
                    Ok((moved, _)) if moved || control != SessionControl::Resume => {
                        below.push(child);
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(session = %child, error = %err.0.detail, "not reached");
                    }
                }
            }
        }
        if below.is_empty() {
            break;
        }
        level = below;
    }
}

/// Whether a session inside `root`, at any depth, has not ended.
async fn live_inside(db: &crate::db::WorkspaceDb, root: &SessionId) -> Result<bool, DaemonError> {
    let tree = db.session_tree(root, None).await?;
    Ok(tree.iter().skip(1).any(|inside| !is_ended(inside.status)))
}

/// Whether a session inside follows its parent's `control`: a pause or a stop now passes over
/// one paused on its own (by the person, at a limit, a quota or a failure); a resume lifts
/// only what [`parent_resume_lifts`] allows; a cancel, a finish or a stop reaches every one.
fn follows_parent(child: &Session, control: SessionControl) -> bool {
    let with_parent = (child.child_of.as_ref()).and_then(|l| l.paused_with_parent);
    let paused = matches!(child.status, SessionStatus::Paused | SessionStatus::Pausing);
    match control {
        SessionControl::Pause | SessionControl::StopNow => {
            with_parent == Some(true) || !(paused && child.pause_reason.is_some())
        }
        SessionControl::Resume => parent_resume_lifts(child),
        SessionControl::Cancel | SessionControl::Finish | SessionControl::Stop => true,
    }
}

struct ControlPlan {
    request: Option<LifecycleRequest>,
    release: Option<flow_contracts::session_runtime::BreakpointRelease>,
    by: Actor,
}

impl ControlPlan {
    fn new(control: SessionControl, reason: &PauseReason, live_len: usize, driven: bool) -> Self {
        let request = match control {
            SessionControl::Pause => Some(LifecycleRequest::Pause {
                reason: reason.clone(),
                finishing_runs: u32::try_from(live_len)
                    .unwrap_or(u32::MAX)
                    .max(u32::from(driven)),
            }),
            SessionControl::StopNow => Some(LifecycleRequest::StopNow {
                reason: reason.clone(),
            }),
            SessionControl::Resume => Some(LifecycleRequest::Resume),
            SessionControl::Cancel | SessionControl::Stop => Some(LifecycleRequest::Cancel),
            SessionControl::Finish => None,
        };
        let release = match control {
            SessionControl::StopNow | SessionControl::Stop => {
                Some(flow_contracts::session_runtime::BreakpointRelease::Stopped)
            }
            SessionControl::Cancel => {
                Some(flow_contracts::session_runtime::BreakpointRelease::Cancelled)
            }
            SessionControl::Finish => {
                Some(flow_contracts::session_runtime::BreakpointRelease::Finished)
            }
            SessionControl::Pause | SessionControl::Resume => None,
        };
        let by = match reason {
            PauseReason::User | PauseReason::EmergencyStop => Actor::User,
            PauseReason::Restart
            | PauseReason::Quota { .. }
            | PauseReason::Limit { .. }
            | PauseReason::Failure { .. }
            | PauseReason::DisclaimerRequired => Actor::System,
        };
        Self {
            request,
            release,
            by,
        }
    }
}

enum ControlTransitionOutcome {
    Unchanged(Session),
    Changed { session: Session, next: Lifecycle },
}

fn cut_control_replies(state: &AppState, sid: &SessionId, control: SessionControl) {
    if matches!(control, SessionControl::StopNow | SessionControl::Cancel) {
        crate::coordinator_tools::cut_cards_step_run(state, sid);
        state.run_manager.coordinator_runs().cut(sid);
    }
}

/// Applies the optimistic-retry lifecycle transition for one session under its control lock.
async fn apply_control_transition(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    sid: &SessionId,
    control: SessionControl,
    plan: &ControlPlan,
    (live_empty, driven, by_parent): (bool, bool, bool),
) -> Result<ControlTransitionOutcome, Spec002ApiError> {
    let db = store.db();
    let gates = open_gates_state(db, sid).await?;
    for _ in 0..8 {
        let Some(mut session) = db.get_session(sid, None).await? else {
            return Err(Spec002ApiError::not_found(format!(
                "Session '{sid}' not found"
            )));
        };
        // Read under the lock: a session inside that does not follow its parent stays as it is.
        if by_parent && !follows_parent(&session, control) {
            return Ok(ControlTransitionOutcome::Unchanged(session));
        }
        let read = session.updated_at_utc_ms;
        let current = Lifecycle {
            status: session.status,
            pause_reason: session.pause_reason.clone(),
            finishing_runs: session.finishing_runs_count.unwrap_or(0),
        };
        let blocked = (session.blocked_by.as_ref()).is_some_and(|b| !b.is_empty());
        let request = match (&plan.request, current.status, &current.pause_reason) {
            (
                Some(LifecycleRequest::StopNow {
                    reason: PauseReason::EmergencyStop,
                }),
                SessionStatus::Pausing,
                Some(theirs),
            ) => Some(LifecycleRequest::StopNow {
                reason: theirs.clone(),
            }),
            _ => plan.request.clone(),
        };
        let next = match &request {
            Some(request @ LifecycleRequest::Resume) => {
                transition(&current, request, &gates).map(|next| keep_block(next, blocked))
            }
            Some(request) => transition(&current, request, &gates),
            None if is_ended(current.status) => Err(LifecycleError::Ended(current.status)),
            None => Ok(Lifecycle {
                status: SessionStatus::Completed,
                pause_reason: None,
                finishing_runs: 0,
            }),
        };
        // A failed pass paused the sessions inside (`pause_inside`): the person's stop or cancel
        // of it ends them by the spread after this one; the failed session stays as it is.
        if matches!(next, Err(LifecycleError::Ended(SessionStatus::Failed)))
            && !by_parent
            && matches!(control, SessionControl::Stop | SessionControl::Cancel)
            && live_inside(db, sid).await?
        {
            let session = with_stopped_by(store, session).await?;
            return Ok(ControlTransitionOutcome::Unchanged(session));
        }
        let next = next.map_err(|err| {
            let detail = match err {
                LifecycleError::Ended(status) => format!("The session has ended ({status:?})"),
                LifecycleError::NotPaused(status) => {
                    format!("Only a paused session resumes; this one is {status:?}")
                }
            };
            Spec002ApiError::conflict(detail, Vec::new())
        })?;
        cut_control_replies(state, sid, control);
        let next = match control {
            SessionControl::Stop => Lifecycle {
                status: SessionStatus::Stopped,
                ..next
            },
            SessionControl::Pause
            | SessionControl::StopNow
            | SessionControl::Resume
            | SessionControl::Cancel
            | SessionControl::Finish => next,
        };
        if next == current {
            if let Some(release) = plan.release {
                crate::breakpoints_routes::release_holds(
                    &state.session_drivers.held,
                    db,
                    sid,
                    (release, plan.by.clone(), false),
                )
                .await;
            }
            let session = with_stopped_by(store, session).await?;
            return Ok(ControlTransitionOutcome::Unchanged(session));
        }
        let now = now_utc_ms();
        let ending = match control {
            SessionControl::Finish => Some("Skipped: the session was finished"),
            SessionControl::Cancel => Some("Skipped: the session was cancelled"),
            SessionControl::Stop => Some("Skipped: the session was stopped"),
            SessionControl::Pause | SessionControl::StopNow | SessionControl::Resume => None,
        };
        if let Some(text) = ending {
            // An end takes away the wait for a next round.
            if let Some(repeat) = &mut session.repeat_state {
                repeat.next_round_at_utc_ms = None;
            }
            // A turn whose run is going finishes first (or is cut); the driver skips it if it
            // is not done. A cancel leaves a failed turn as it failed.
            let open = session.turns.iter_mut().filter(|t| match t.status {
                TurnStatus::Done | TurnStatus::Skipped => false,
                TurnStatus::Running => live_empty && !driven,
                TurnStatus::Failed => control == SessionControl::Finish,
                TurnStatus::Pending | TurnStatus::WaitingForYou => true,
            });
            for turn in open {
                apply_turn_status_transition(turn, TurnStatus::Skipped, now);
                turn.activity.push(make_activity_item_at(
                    flow_contracts::ActivityLevel::Info,
                    text.to_owned(),
                    now,
                ));
            }
        }
        let paused_at = session.paused_at_utc_ms.unwrap_or(now);
        session.paused_at_utc_ms = next.pause_reason.as_ref().map(|_| paused_at);
        session.work_stopped_at_utc_ms = work_stopped_at(
            session.status,
            next.status,
            session.work_stopped_at_utc_ms,
            now,
        );
        session.finishing_runs_count =
            (next.status == SessionStatus::Pausing).then_some(next.finishing_runs);
        if control == SessionControl::Finish {
            session.finished_by_user_at_utc_ms = Some(now);
        }
        if control == SessionControl::Stop {
            session.stop = Some(stopped_by_you(StopWhen::Now, session.current_round, now));
        }
        session.status = next.status;
        session.pause_reason.clone_from(&next.pause_reason);
        // A pause or stop now from above marks the session so its parent's resume lifts it;
        // any other control clears the mark (a pause asked of it alone is its own).
        if let Some(link) = &mut session.child_of {
            let spread = matches!(control, SessionControl::Pause | SessionControl::StopNow);
            link.paused_with_parent = (by_parent && spread).then_some(true);
        }
        session.updated_at_utc_ms = now;
        match db.update_session(&session, read).await {
            Err(DaemonError::Conflict { .. }) => {}
            written => {
                if let Some(saved) = written? {
                    return Ok(ControlTransitionOutcome::Changed {
                        session: saved,
                        next,
                    });
                }
                break;
            }
        }
    }
    Err(Spec002ApiError::conflict(
        "The session kept changing; try again",
        Vec::new(),
    ))
}

/// One session's control; `by_parent` when it is spread from the session above.
async fn control_one(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    sid: SessionId,
    control: SessionControl,
    reason: PauseReason,
    by_parent: bool,
) -> Result<(bool, (StatusCode, Json<Session>)), Spec002ApiError> {
    let db = store.db();
    let lock = state.session_drivers.control(&sid);
    let held = lock.lock().await;
    let live = state.run_manager.session_runs(&sid).await;
    // A live driver may hold a run that has ended but is not recorded yet: it settles a pause
    // (Pausing, then Paused once every run is recorded) and the turns a finish leaves going.
    let driven = state.session_drivers.driving(&sid);
    let plan = ControlPlan::new(control, &reason, live.len(), driven);

    let (session, next) = match apply_control_transition(
        state,
        store,
        &sid,
        control,
        &plan,
        (live.is_empty(), driven, by_parent),
    )
    .await?
    {
        ControlTransitionOutcome::Unchanged(session) => {
            return Ok((false, (StatusCode::ACCEPTED, Json(session))));
        }
        ControlTransitionOutcome::Changed { session, next } => (session, next),
    };

    cut_control_replies(state, &sid, control);
    let event = match control {
        SessionControl::Pause if next.status == SessionStatus::Pausing => {
            SessionEvent::SessionPausing {
                reason,
                finishing_runs_count: next.finishing_runs,
            }
        }
        SessionControl::Pause | SessionControl::StopNow => SessionEvent::SessionPaused {
            reason: next.pause_reason.clone().unwrap_or(reason),
        },
        SessionControl::Resume => SessionEvent::SessionResumed { by: Actor::User },
        SessionControl::Cancel | SessionControl::Finish | SessionControl::Stop => {
            SessionEvent::SessionFinished {
                status: next.status,
            }
        }
    };
    let runs = &state.run_manager;
    if control == SessionControl::Stop {
        let (when, round) = (StopWhen::Now, session.current_round);
        let asked = SessionEvent::StopAsked {
            when,
            round,
            by: plan.by.clone(),
        };
        crate::session_driver::commit_session_event(store, runs, &sid, None, asked).await?;
    }
    crate::session_driver::commit_session_event(store, runs, &sid, None, event).await?;
    // The tokens fire under the lock, so a resume right after cannot meet a late cancel; a
    // finish lets the runs going run to the end of their step.
    let cancels = matches!(
        control,
        SessionControl::StopNow | SessionControl::Cancel | SessionControl::Stop
    );
    if let Some(release) = plan.release {
        crate::breakpoints_routes::release_holds(
            &state.session_drivers.held,
            db,
            &sid,
            (release, plan.by, cancels),
        )
        .await;
    }
    for run_id in &live {
        match control {
            SessionControl::Pause => state.run_manager.drain_run(run_id).await,
            SessionControl::StopNow => state.run_manager.stop_run_now(run_id).await,
            SessionControl::Cancel | SessionControl::Stop => {
                state.run_manager.signal_cancel(run_id).await;
            }
            SessionControl::Resume | SessionControl::Finish => {}
        }
    }
    drop(held);
    for run_id in live.iter().filter(|_| cancels) {
        let _ = state.run_manager.cancel_run(run_id).await;
    }
    wake_driver(state, store, &sid).await;
    let session = with_stopped_by(store, session).await?;
    Ok((true, (StatusCode::ACCEPTED, Json(session))))
}

/// The session's plan, computed from its cards on each read. A pure read: the store is opened
/// read-only, and nothing is written or started.
pub(super) async fn get_session_plan(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionPlanResponse>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let sid = &session_id;
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| async move {
            Ok(store.db().get_session(sid, None).await?)
        })
        .await?;
    let WorkspaceSearch::Found(session) = found else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    let snap = session.launch_snapshot.as_ref();
    let steps = snap.map_or_default(|s| s.flow.turns.as_slice());
    let plan = compute_waves(
        session.id.clone(),
        &session.cards,
        steps,
        CardsAtOnce::of(&session),
    );
    Ok(Json(plan))
}

/// `GET /api/sessions/{id}/rounds`: the record of each round of the session, read from its
/// workspace store, and how many rounds keep their details. Read only.
pub(super) async fn get_session_rounds(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionRoundsResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                if store.db().get_session(&sid, project).await?.is_none() {
                    return Ok(None);
                }
                Ok(Some(store.db().list_session_rounds(&sid).await?))
            }
        })
        .await?;
    let rounds = found.into_write_result(format!("Session '{sid}' not found"))?;
    let kept = user_settings(&state).await.kept_rounds;
    let kept_rounds = (kept.or(NonZeroU32::new(DEFAULT_KEPT_ROUNDS))).unwrap_or(NonZeroU32::MIN);
    Ok(Json(SessionRoundsResponse {
        rounds,
        kept_rounds,
    }))
}

/// The person's stop of a session that repeats, in `round`.
fn stopped_by_you(when: StopWhen, round: u32, at_utc_ms: i64) -> SessionStop {
    SessionStop {
        cause: StopCause::User { when },
        round,
        turn_id: None,
        reason: "Stopped by you.".to_owned(),
        at_utc_ms,
    }
}

/// Why the person's stop of `session`'s rounds is refused: it has ended, or it runs once.
fn stop_refusal(session: &Session) -> Option<Spec002ApiError> {
    let snap = session.launch_snapshot.as_ref();
    let repeat = snap.and_then(|s| resolved_repeat(s.flow.repeat.as_ref(), s.repeat.as_ref()));
    let why = if is_ended(session.status) {
        "The session has ended."
    } else if repeat.is_none_or(|r| round_plan(r).max_rounds <= NonZeroU32::MIN) {
        "This session does not repeat. Use Finish or Cancel."
    } else {
        return None;
    };
    Some(Spec002ApiError::conflict(why, Vec::new()))
}

/// `POST /api/sessions/{id}/rounds/start-now`: a session waiting between two rounds starts the
/// next one now (its driver starts it once woken). Answers the session.
pub(super) async fn start_round_now(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Controlled {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let mut session = tries.next().await?;
        let waits = (session.repeat_state).is_some_and(|r| r.next_round_at_utc_ms.is_some());
        let why = if waits && session.pause_reason.is_some() {
            "Resume the session first."
        } else if !waits || session.status != SessionStatus::BetweenRounds {
            "This session is not between rounds."
        } else {
            let read = session.updated_at_utc_ms;
            session.updated_at_utc_ms = now_utc_ms();
            let repeat = session.repeat_state.get_or_insert_default();
            repeat.next_round_at_utc_ms = Some(session.updated_at_utc_ms);
            match write_session(&store, &session, read).await? {
                Some(saved) => break saved,
                None => continue,
            }
        };
        return Err(Spec002ApiError::conflict(why, Vec::new()));
    };
    wake_driver(&state, &store, &sid).await;
    let saved = with_stopped_by(&store, saved).await?;
    Ok((StatusCode::ACCEPTED, Json(saved)))
}

/// `POST /api/sessions/{id}/rounds/stop`: the person stops a session that repeats. After this
/// round: the round going (or the one that ended, between rounds) finishes, then the session
/// ends `Stopped`. Now: what runs is cut, the steps not done are skipped and it ends `Stopped`.
/// Answers the session.
pub(super) async fn stop_rounds(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<StopRoundsRequest>,
) -> Controlled {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    // A failed session has no round left: its stop ends at once what its failure paused.
    let failed = session.status == SessionStatus::Failed && live_inside(store.db(), &sid).await?;
    if !failed && let Some(refused) = stop_refusal(&session) {
        return Err(refused);
    }
    if failed || req.when == StopWhen::Now {
        return Box::pin(control_session(&state, sid, SessionControl::Stop)).await;
    }
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let mut session = tries.next().await?;
        if let Some(refused) = stop_refusal(&session) {
            return Err(refused);
        }
        let read = session.updated_at_utc_ms;
        let round = session.current_round.max(1);
        let repeat = session.repeat_state.get_or_insert_default();
        if repeat.stop_after_round.is_some() {
            break session;
        }
        repeat.stop_after_round = NonZeroU32::new(round);
        session.updated_at_utc_ms = now_utc_ms();
        let (when, by) = (StopWhen::AfterRound, Actor::User);
        let asked = SessionEvent::StopAsked { when, round, by };
        let events = vec![NewEvent::session(sid.clone(), None, asked)];
        match store
            .db()
            .update_session_logged(&session, read, events)
            .await
        {
            Err(DaemonError::Conflict { .. }) => {}
            written => {
                let missing = || Spec002ApiError::not_found(format!("Session '{sid}' not found"));
                break written?.ok_or_else(missing)?;
            }
        }
    };
    wake_driver(&state, &store, &sid).await;
    let saved = with_stopped_by(&store, saved).await?;
    Ok((StatusCode::ACCEPTED, Json(saved)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn session() -> Result<Session, serde_json::Error> {
        let turn = json!({"id": "trn", "session_id": "ses", "order_index": 0, "round": 1, "title": "Build",
            "requires": "", "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
            "human_gate": false, "loop_label": null, "status": "Pending", "started_at_utc_ms": null,
            "ended_at_utc_ms": null, "duration_ms": 0, "tokens": {"input_tokens": 0, "output_tokens": 0},
            "agents": [], "outputs": [], "conversation": [], "activity": []});
        let card = json!({"id": "crd", "session_id": "ses", "code": "C-1", "title": "C", "brief": "",
            "column": "InProgress", "group_name": null, "tags": [], "depends_on_codes": [],
            "assigned_agent_name": null, "author_name": "A", "round": 1, "iteration": 1,
            "max_iterations": 3, "size": "M", "branch_name": null, "commits_count": 0,
            "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 1});
        serde_json::from_value(
            json!({"id": "ses", "project_name": "P", "title": "S", "brief": "",
            "status": "Paused", "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
            "delivery_policy": "AfterEachRoundIntegration", "commit_author_mode": "KeepAgentName",
            "turns": [turn], "cards": [card], "timeline": [], "assets": [],
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1}),
        )
    }

    /// An attempt of the turn (or of its card `crd`): its number, state, whether it has a run,
    /// how it ended and its error.
    fn cp(
        card: bool,
        attempt: u32,
        state: &str,
        run: bool,
        ended_by: Option<&str>,
        error: Option<&str>,
    ) -> Result<SessionCheckpoint, serde_json::Error> {
        serde_json::from_value(json!({"session_id": "ses", "turn_id": "trn",
            "card_id": card.then_some("crd"), "attempt": attempt, "state": state,
            "run_id": run.then_some("run_1"), "output_validation": [], "error": error,
            "ended_by": ended_by, "updated_at_utc_ms": 1}))
    }

    #[test]
    fn fill_stopped_by_marks_only_a_cut_attempt_asked_again() -> TestResult {
        use AttemptEnd::{Drained, Shutdown, StopNow};
        let other = "the agent gave up";
        // (case, card slot, attempt before: number, state, ended_by, error; latest attempt:
        // number, state, has a run; the turn's and the card's mark)
        type Before<'a> = (u32, &'a str, Option<&'a str>, Option<&'a str>);
        type Marks = (Option<AttemptEnd>, Option<AttemptEnd>);
        type Case<'a> = (&'a str, bool, Before<'a>, (u32, &'a str, bool), Marks);
        let cases: [Case<'_>; 9] = [
            (
                "stop now",
                false,
                (1, "failed", Some("stop_now"), None),
                (2, "pending", false),
                (Some(StopNow), None),
            ),
            (
                "legacy run gone",
                false,
                (1, "failed", None, Some(RUN_GONE)),
                (2, "pending", false),
                (Some(Shutdown), None),
            ),
            (
                "legacy orphaned",
                false,
                (1, "failed", None, Some(ORPHANED_RUN_REASON)),
                (2, "pending", false),
                (Some(Shutdown), None),
            ),
            (
                "other failure",
                false,
                (1, "failed", None, Some(other)),
                (2, "pending", false),
                (None, None),
            ),
            (
                "card slot",
                true,
                (1, "failed", Some("drained"), None),
                (2, "pending", false),
                (Some(Drained), Some(Drained)),
            ),
            (
                "not consecutive",
                false,
                (1, "failed", Some("stop_now"), None),
                (3, "pending", false),
                (None, None),
            ),
            (
                "next has a run",
                false,
                (1, "failed", Some("shutdown"), None),
                (2, "pending", true),
                (None, None),
            ),
            (
                "next is running",
                false,
                (1, "failed", Some("shutdown"), None),
                (2, "running", true),
                (None, None),
            ),
            (
                "user pause, no cut",
                false,
                (1, "succeeded", None, None),
                (2, "pending", false),
                (None, None),
            ),
        ];
        for (case, card, (n, state, ended_by, error), (m, latest, run), marks) in cases {
            let mut s = session()?;
            let rows = [
                cp(card, n, state, true, ended_by, error)?,
                cp(card, m, latest, run, None, None)?,
            ];
            fill_stopped_by(&mut s, &rows);
            let got = (
                s.turns.first().and_then(|t| t.stopped_by),
                s.cards.first().and_then(|c| c.stopped_by),
            );
            assert_eq!(got, marks, "{case}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn remove_purged_run_artifacts_deletes_purged_logs_and_protects_active_and_other_runs()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let paths = flow_contracts::WorkspacePaths::of(tmp.path());
        let purged = flow_contracts::RunId::new("run_purged");
        let active = flow_contracts::RunId::new("run_active");
        let other = flow_contracts::RunId::new("run_other");

        for rid in [&purged, &active, &other] {
            let logs = paths.run_logs_dir(rid).ok_or("logs dir")?;
            tokio::fs::create_dir_all(&logs).await?;
            tokio::fs::write(logs.join("out.log"), b"log-line").await?;
        }

        let active_set = BTreeSet::from([active.clone()]);
        remove_purged_run_artifacts(&paths, &[purged.clone(), active.clone()], &active_set).await;

        assert!(
            !paths.run_dir(&purged).ok_or("run dir")?.exists(),
            "purged session run directory and logs must be deleted"
        );
        assert!(
            paths
                .run_logs_dir(&active)
                .ok_or("logs dir")?
                .join("out.log")
                .is_file(),
            "active run directory must remain untouched"
        );
        assert!(
            paths
                .run_logs_dir(&other)
                .ok_or("logs dir")?
                .join("out.log")
                .is_file(),
            "other session run directory must remain untouched"
        );
        Ok(())
    }
}

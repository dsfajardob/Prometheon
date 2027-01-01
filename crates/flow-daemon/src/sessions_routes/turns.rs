//! Session turn CRUD, retry, and step-check resolution routes.

use std::{collections::BTreeMap, num::NonZeroU32};

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
};
use flow_contracts::session_runtime::{
    Actor, GateConflict, GateConflictReason, GateDecision, GateDecisionRecord,
};
use flow_contracts::{
    CardExecutionState, CardId, CreateSessionTurnInput, FieldValidationError, QuestionAnswerMode,
    QuestionAnsweredBy, Session, SessionCheckpoint, SessionId, SessionTurn, ToolGrantSet, TurnId,
    TurnStatus, UpdateSessionTurnRequest, UserQuestion, now_utc_ms,
};
use flow_engine::session_engine::spec_check::{
    ACCEPT_THE_WORK, CheckContext, CheckEffect, CheckEvent, CheckPhase, LOCKED_SPEC_ASKING,
    UNLOCK_THE_SPEC, documents_locked_for, record_unchecked, step_check,
};
use serde::Deserialize;

use crate::{
    error::Spec002ApiError,
    gates_routes::GateRouteError,
    routes::AppState,
    session_driver::{StoredCheck, edit_session, findings_note},
    sessions_db::{
        RETRY_THE_CHECK, WENT_ON_UNCHECKED, apply_turn_status_transition, build_session_turn,
        check_answer_gate, compute_session_status, find_next_active_turn_id, gate_closed_by,
        keeps_ended_status, make_activity_item_at,
    },
    workspace_stores::{WorkspaceSearch, WorkspaceStore},
};

use super::{
    SessionTries,
    control::{wake_driver, with_stopped_by},
    find_session_store, find_session_store_for_write, load_agents_by_name_lower,
    recompute_status_preserving_explicit_pause, write_session,
};

// ─── PERSONALIZED TURNS ─────────────────────────────────────────────────────

pub(super) async fn create_session_turn(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<CreateSessionTurnInput>,
) -> Result<(StatusCode, Json<Session>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        if let Some(saved) =
            create_session_turn_once(&state, &store, session, input.clone()).await?
        {
            break saved;
        }
    };
    wake_driver(&state, &store, &session_id).await;
    Ok((
        StatusCode::CREATED,
        Json(with_stopped_by(&store, saved).await?),
    ))
}

/// One try of [`create_session_turn`]; `Ok(None)` when its write met another write.
async fn create_session_turn_once(
    state: &AppState,
    store: &WorkspaceStore,
    mut session: Session,
    input: CreateSessionTurnInput,
) -> Result<Option<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    if input.title.trim().is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Turn validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Turn title is required".to_owned(),
            }],
        ));
    }

    let agents_map = load_agents_by_name_lower(state, session.project_id.as_ref()).await?;
    let order_index = u32::try_from(session.turns.len()).unwrap_or(u32::MAX);
    let new_turn = build_session_turn(&session_id, order_index, input, &agents_map);
    let new_turn_id = new_turn.id.clone();

    session.turns.push(new_turn);
    if session.active_turn_id.is_none() {
        session.active_turn_id = Some(new_turn_id);
    }

    recompute_status_preserving_explicit_pause(&mut session, false);
    session.updated_at_utc_ms = now_utc_ms();

    write_session(store, &session, read).await
}

pub(super) async fn update_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
    Json(req): Json<UpdateSessionTurnRequest>,
) -> Result<Json<Session>, GateRouteError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        if let Some(saved) =
            update_session_turn_once(&store, session, &turn_id, req.clone()).await?
        {
            break saved;
        }
    };
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// One try of [`update_session_turn`], its open-gate check included; `Ok(None)` when its write
/// met another write.
async fn update_session_turn_once(
    store: &WorkspaceStore,
    mut session: Session,
    turn_id: &TurnId,
    req: UpdateSessionTurnRequest,
) -> Result<Option<Session>, GateRouteError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let Some(turn_idx) = session.turns.iter().position(|turn| turn.id == *turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        ))
        .into());
    };

    if let Some(ref raw_title) = req.title
        && raw_title.trim().is_empty()
    {
        return Err(Spec002ApiError::unprocessable(
            "Turn update validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Turn title must not be empty".to_owned(),
            }],
        )
        .into());
    }

    // A status change, or turning "Wait for me" on or off, would pass the turn's open gate.
    let gate_toggled = (session.turns.get(turn_idx))
        .is_some_and(|t| req.human_gate.is_some_and(|g| g != t.human_gate));
    if req.status.is_some() || gate_toggled {
        let gates = store.db().list_gates(Some(&session_id)).await?;
        let open = gates.into_iter().find(|(g, open)| {
            *open && g.turn_id.as_ref() == Some(turn_id) && gate_closed_by(&session, g).is_none()
        });
        if let Some((gate, _)) = open {
            return Err(GateRouteError::Conflict(GateConflict {
                error: "This turn waits for your decision. Decide it first.".to_owned(),
                reason: GateConflictReason::GateOpen,
                current_version: gate.version,
            }));
        }
    }

    let now = now_utc_ms();
    let mut turn_status_changed = false;
    let mut transitioned_to_done = false;

    if let Some(turn) = session.turns.get_mut(turn_idx) {
        if let Some(raw_title) = req.title {
            raw_title.trim().clone_into(&mut turn.title);
        }
        if let Some(round) = req.round {
            turn.round = round;
        }
        if let Some(requires) = req.requires {
            turn.requires = requires;
        }
        if let Some(output_spec) = req.output_spec {
            turn.output_spec = output_spec;
        }
        if let Some(human_gate) = req.human_gate {
            turn.human_gate = human_gate;
        }
        if let Some(loop_label) = req.loop_label {
            let trimmed = loop_label.trim();
            turn.loop_label = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }
        if let Some(output) = req.add_output {
            turn.outputs.push(output);
        }
        if let Some(item) = req.add_conversation {
            turn.conversation.push(item);
        }
        if let Some(activity_text) = req.add_activity {
            let trimmed = activity_text.trim();
            if !trimmed.is_empty() {
                // The screens write plain notes here ("Started …", "Completed …"): they say so.
                let level = flow_contracts::ActivityLevel::Info;
                let said = make_activity_item_at(level, trimmed.to_owned(), now);
                turn.activity.push(said);
            }
        }
        if let Some(new_status) = req.status {
            turn_status_changed = true;
            transitioned_to_done = new_status == TurnStatus::Done;
            apply_turn_status_transition(turn, new_status, now);
        }
    }

    if transitioned_to_done {
        let next_active = find_next_active_turn_id(&session.turns, turn_idx);
        if let Some(ref next_id) = next_active
            && let Some(next_turn) = session.turns.iter().find(|turn| &turn.id == next_id)
        {
            session.current_round = next_turn.round;
        }
        session.active_turn_id = next_active;
    }

    recompute_status_preserving_explicit_pause(&mut session, turn_status_changed);
    session.updated_at_utc_ms = now;

    Ok(write_session(store, &session, read).await?)
}

/// The turn as the store has it: its outputs, agents' work, conversation and activity.
pub(super) async fn get_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
) -> Result<Json<SessionTurn>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);
    let WorkspaceSearch::Found((_, session)) =
        find_session_store(&state, &session_id, false).await?
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Session '{session_id}' not found"
        )));
    };
    let turn = session.turns.into_iter().find(|t| t.id == turn_id);
    turn.map(Json)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Turn '{turn_id}' not found")))
}

/// Opens the next attempt of every failed unit of the turn and wakes the session driver.
/// Answers 202 with the new attempts' checkpoints; the work shows up in the event stream.
pub(super) async fn retry_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
) -> Result<(StatusCode, Json<Vec<SessionCheckpoint>>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let retries = loop {
        let session = tries.next().await?;
        if let Some(retries) = retry_session_turn_once(&store, session, &turn_id).await? {
            break retries;
        }
    };
    for cp in &retries {
        store.db().save_checkpoint(cp).await?;
    }
    wake_driver(&state, &store, &session_id).await;
    Ok((StatusCode::ACCEPTED, Json(retries)))
}

/// One try of [`retry_session_turn`]: the next attempts to open once the session is written;
/// `Ok(None)` when its write met another write. A session gone answers 404 (no checkpoint).
async fn retry_session_turn_once(
    store: &WorkspaceStore,
    mut session: Session,
    turn_id: &TurnId,
) -> Result<Option<Vec<SessionCheckpoint>>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;
    let now = now_utc_ms();
    let Some(turn) = session.turns.iter_mut().find(|t| t.id == *turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found"
        )));
    };
    let mut latest: BTreeMap<Option<CardId>, SessionCheckpoint> = BTreeMap::new();
    for cp in store.db().list_checkpoints(&session_id).await? {
        if cp.turn_id == *turn_id {
            latest.insert(cp.card_id.clone(), cp);
        }
    }
    let retries: Vec<SessionCheckpoint> = latest
        .into_values()
        .filter(|cp| cp.state == CardExecutionState::Failed)
        .map(|cp| SessionCheckpoint {
            attempt: cp.attempt.saturating_add(1),
            state: CardExecutionState::Pending,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            verdict_approved: None,
            ended_by: None,
            updated_at_utc_ms: now,
            ..cp
        })
        .collect();
    if retries.is_empty() {
        return Err(Spec002ApiError::conflict(
            "The turn has no failed attempt to retry",
            Vec::new(),
        ));
    }
    apply_turn_status_transition(turn, TurnStatus::Pending, now);
    turn.activity.push(make_activity_item_at(
        flow_contracts::ActivityLevel::Info,
        "Retry asked for".to_owned(),
        now,
    ));
    session.status = compute_session_status(&session.turns, &session.cards);
    session.updated_at_utc_ms = now;
    let written = write_session(store, &session, read).await?;
    Ok(written.map(|_| retries))
}

/// The comment a person sends with an answer to a failed step check.
#[derive(Debug, Default, Deserialize)]
pub(super) struct CheckAnswerBody {
    #[serde(default)]
    comment: Option<String>,
}

impl CheckAnswerBody {
    fn comment(self) -> Option<String> {
        let comment = self.comment.map(|c| c.trim().to_owned());
        comment.filter(|c| !c.is_empty())
    }
}

type CheckAnswered = Result<(StatusCode, Json<Session>), Spec002ApiError>;

/// Lets the turn's output through without a passing check (`spec_unchecked`).
pub(super) async fn go_on_anyway(
    State(state): State<AppState>,
    AxumPath((id, turn_id)): AxumPath<(String, String)>,
) -> CheckAnswered {
    let (sid, turn_id) = (SessionId::new(id), TurnId::new(turn_id));
    answer_check(&state, &sid, &turn_id, None).await
}

/// Revises the step with the person's comment, which may not be empty.
pub(super) async fn retry_with_comment(
    State(state): State<AppState>,
    AxumPath((id, turn_id)): AxumPath<(String, String)>,
    Json(body): Json<CheckAnswerBody>,
) -> CheckAnswered {
    let comment = body.comment().ok_or_else(|| {
        Spec002ApiError::unprocessable("Say what the step should change", Vec::new())
    })?;
    let (sid, turn_id) = (SessionId::new(id), TurnId::new(turn_id));
    answer_check(&state, &sid, &turn_id, Some(comment)).await
}

/// Revises the step with a fresh set of retries; without a comment its writers get the last
/// check's findings, unless the check could not run: then only the checker runs again.
pub(super) async fn revise_checked_step(
    State(state): State<AppState>,
    AxumPath((id, turn_id)): AxumPath<(String, String)>,
    body: Option<Json<Option<CheckAnswerBody>>>,
) -> CheckAnswered {
    let (sid, turn_id) = (SessionId::new(id), TurnId::new(turn_id));
    let comment = body.and_then(|Json(b)| b?.comment());
    let (_, session) = find_session_store_for_write(&state, &sid).await?;
    let bare = comment.is_none();
    let comment = if let Some(comment) = comment {
        comment
    } else {
        let turn = session.turns.iter().find(|t| t.id == turn_id);
        let last = turn.and_then(|t| t.spec_checks.as_ref()?.last());
        last.map_or_default(findings_note)
    };
    answer_check_as(&state, &sid, &turn_id, Some(comment), bare).await
}

/// Answers the escalation of a turn whose step check failed with no retry left: "go on anyway"
/// (`revise` `None`) or "revise the step" with that comment. The pure check rules decide; the
/// answer is stored with its time (with the next attempts a revise asks for), then the turn
/// moves on and the driver is woken. 409 unless the turn waits in Needs you for a failed check
/// or when someone answered first.
async fn answer_check(
    state: &AppState,
    sid: &SessionId,
    turn_id: &TurnId,
    revise: Option<String>,
) -> CheckAnswered {
    answer_check_as(state, sid, turn_id, revise, false).await
}

/// [`answer_check`]; `bare` is a revise without the person's comment, which after a check that
/// could not run retries the check alone: the answer is stored with no next attempt, so no
/// writer runs again and the driver runs the checker once more.
async fn answer_check_as(
    state: &AppState,
    sid: &SessionId,
    turn_id: &TurnId,
    revise: Option<String>,
    bare: bool,
) -> CheckAnswered {
    Box::pin(answer_check_with(state, sid, turn_id, revise, bare, false)).await
}

/// [`answer_check_as`]; with `unlock`, the same write that moves the turn on also lifts the lock
/// on the documents locked for its step ([`unlock_for_step`]), so a refused answer unlocks
/// nothing.
async fn answer_check_with(
    state: &AppState,
    sid: &SessionId,
    turn_id: &TurnId,
    revise: Option<String>,
    bare: bool,
    unlock: bool,
) -> CheckAnswered {
    let (store, session) = find_session_store_for_write(state, sid).await?;
    let db = store.db();
    let turn = session.turns.iter().find(|t| &t.id == turn_id);
    let turn =
        turn.ok_or_else(|| Spec002ApiError::not_found(format!("Turn '{turn_id}' not found")))?;
    let waits =
        || Spec002ApiError::conflict("The turn does not wait for a failed check", Vec::new());
    let snapshot = session.launch_snapshot.as_ref();
    let steps = snapshot.map_or(&[][..], |s| s.flow.turns.as_slice());
    let step = steps.iter().find(|s| Some(&s.id) == turn.step_id.as_ref());
    let step = step
        .filter(|_| turn.status == TurnStatus::WaitingForYou)
        .ok_or_else(waits)?;
    let stored = StoredCheck::read(db, sid, turn_id, session.current_round).await?;
    let retry_check = bare && revise.is_some() && stored.not_run_waits();
    let event = match revise {
        Some(comment) => CheckEvent::ReviseStep { comment },
        None => CheckEvent::GoOnAnyway,
    };
    let ctx = CheckContext {
        step,
        checker_grants: &ToolGrantSet::default(),
        declared_documents: &[],
        document_hashes: &BTreeMap::new(),
        yolo_enabled: session.yolo_enabled,
        locked_documents: &[],
        previous: None,
    };
    let next = step_check(&stored.phase(step), event, &ctx).map_err(|_| waits())?;
    let (decision, pending, text, level) = match next.effect {
        CheckEffect::GoOnUnchecked => (
            GateDecision::Approve,
            Vec::new(),
            WENT_ON_UNCHECKED.to_owned(),
            flow_contracts::ActivityLevel::Warning,
        ),
        CheckEffect::Revise { .. } if retry_check => (
            GateDecision::SendBack {
                note: RETRY_THE_CHECK.to_owned(),
            },
            Vec::new(),
            RETRY_THE_CHECK.to_owned(),
            flow_contracts::ActivityLevel::Info,
        ),
        CheckEffect::Revise { comment } => {
            let mut latest: BTreeMap<Option<CardId>, SessionCheckpoint> = BTreeMap::new();
            for cp in db.list_checkpoints(sid).await? {
                if &cp.turn_id == turn_id {
                    latest.insert(cp.card_id.clone(), cp);
                }
            }
            let pending = (latest.into_values())
                .map(|cp| SessionCheckpoint {
                    attempt: cp.attempt.saturating_add(1),
                    state: CardExecutionState::Pending,
                    run_id: None,
                    output_validation: Vec::new(),
                    error: None,
                    verdict_approved: None,
                    ended_by: None,
                    updated_at_utc_ms: now_utc_ms(),
                    ..cp
                })
                .collect();
            let text = format!("Revise asked for: {comment}");
            let level = flow_contracts::ActivityLevel::Warning;
            (
                GateDecision::SendBack { note: comment },
                pending,
                text,
                level,
            )
        }
        CheckEffect::NoCheck
        | CheckEffect::RunChecker { .. }
        | CheckEffect::Lock { .. }
        | CheckEffect::NeedsYou { .. }
        | CheckEffect::AskLockedSpec { .. } => return Err(waits()),
    };
    let answered = db.check_answers(sid, turn_id).await?.len();
    let record = GateDecisionRecord {
        gate_id: check_answer_gate(turn_id),
        session_id: sid.clone(),
        version: NonZeroU32::MIN.saturating_add(u32::try_from(answered).unwrap_or(u32::MAX)),
        decision: decision.clone(),
        by: Actor::User,
        decided_at_utc_ms: now_utc_ms(),
    };
    if !db.record_check_answer(&record, &pending).await? {
        return Err(Spec002ApiError::conflict(
            "Someone answered this check first",
            Vec::new(),
        ));
    }
    let go_on = decision == GateDecision::Approve;
    let edited = edit_session(db, sid, None, |s| {
        if go_on {
            *s = record_unchecked(s.clone(), turn_id);
        }
        if unlock {
            unlock_for_step(s, turn_id);
        }
        let now = now_utc_ms();
        if let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
            let to = if go_on || retry_check {
                TurnStatus::Running
            } else {
                TurnStatus::Pending
            };
            apply_turn_status_transition(t, to, now);
            t.activity
                .push(make_activity_item_at(level, text.clone(), now));
        }
        Ok(true)
    });
    edited.await?;
    // The question the check asked about a locked spec, answered here, is answered too.
    let asked = db.list_pending_questions(Some(sid)).await?.into_iter();
    let asked: Vec<UserQuestion> = (asked.filter(|q| is_locked_spec_question(q, turn_id)))
        .map(|q| {
            let (mode, answer) = match &decision {
                GateDecision::SendBack { note } => (QuestionAnswerMode::FreeText, note.clone()),
                GateDecision::Approve | GateDecision::Select { .. } | GateDecision::Stop => {
                    (QuestionAnswerMode::Choice, ACCEPT_THE_WORK.to_owned())
                }
            };
            UserQuestion {
                answer: Some(answer),
                answer_mode: Some(mode),
                answered_by: Some(QuestionAnsweredBy::Human),
                answered_at_utc_ms: Some(now_utc_ms()),
                ..q
            }
        })
        .collect();
    if !asked.is_empty() {
        let session = db.get_session(sid, None).await?;
        if let Some(session) = session {
            crate::questions_db::record_answers(&store, &session, asked).await?;
        }
    }
    wake_driver(state, &store, sid).await;
    let saved = db.get_session(sid, None).await?;
    let saved =
        saved.ok_or_else(|| Spec002ApiError::not_found(format!("Session '{sid}' not found")))?;
    Ok((StatusCode::ACCEPTED, Json(saved)))
}

/// Whether `q` is the question a check of `turn_id` asked about the locked spec its step follows.
fn is_locked_spec_question(q: &UserQuestion, turn_id: &TurnId) -> bool {
    &q.turn_id == turn_id && q.invocation_id.starts_with(LOCKED_SPEC_ASKING)
}

/// Lifts the lock on the documents locked for the step of `turn_id` in `s`, for every step,
/// and says so on the turn.
fn unlock_for_step(s: &mut Session, turn_id: &TurnId) {
    let steps = (s.launch_snapshot.as_ref()).map_or(&[][..], |l| l.flow.turns.as_slice());
    let step = (s.turns.iter().find(|t| &t.id == turn_id)).and_then(|t| t.step_id.clone());
    let locked = s.protected_documents.clone().unwrap_or_default();
    let paths = step.map_or_else(Vec::new, |id| documents_locked_for(steps, &locked, &id));
    if paths.is_empty() {
        return;
    }
    let kept: Vec<_> = (locked.into_iter())
        .filter(|d| !paths.contains(&d.path))
        .collect();
    s.protected_documents = (!kept.is_empty()).then_some(kept);
    if let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
        let text = format!(
            "The spec is unlocked: the step may change {}",
            paths.join(", ")
        );
        let level = flow_contracts::ActivityLevel::Info;
        (t.activity).push(make_activity_item_at(level, text, now_utc_ms()));
    }
}

/// 409 unless the turn `turn_id` waits in Needs you for its step check, as it does while the
/// question its check asked about a locked spec is open: checked before that question is
/// answered, so an answer that comes too late changes nothing and the question stays open.
///
/// # Errors
/// The turn no longer waits for its check, or a store failure.
pub(crate) async fn locked_spec_waits(
    state: &AppState,
    sid: &SessionId,
    turn_id: &TurnId,
) -> Result<(), Spec002ApiError> {
    let (store, session) = find_session_store_for_write(state, sid).await?;
    let turn = session.turns.iter().find(|t| &t.id == turn_id);
    let steps = (session.launch_snapshot.as_ref()).map_or(&[][..], |l| l.flow.turns.as_slice());
    let step = turn
        .filter(|t| t.status == TurnStatus::WaitingForYou)
        .and_then(|t| steps.iter().find(|s| Some(&s.id) == t.step_id.as_ref()));
    let stored = match step {
        Some(_) => Some(StoredCheck::read(store.db(), sid, turn_id, session.current_round).await?),
        None => None,
    };
    let waits = (step.zip(stored.as_ref()))
        .is_some_and(|(step, stored)| matches!(stored.phase(step), CheckPhase::NeedsYou { .. }));
    if waits {
        return Ok(());
    }
    Err(Spec002ApiError::conflict(
        "The step no longer waits for this answer",
        Vec::new(),
    ))
}

/// Does what the person answered to the question a check asked about the locked spec its step
/// follows (`CheckEffect::AskLockedSpec`, [`is_locked_spec_question`]): "Unlock the spec" lifts
/// the lock on the documents locked for that step (for every step) and revises it with the last
/// check's findings; their own words revise it with them (the spec stays locked); "Accept the
/// work" lets it through unchecked, as "go on anyway" does. Any other answer, or question, is
/// left as it is: the questions route refuses leaving this question to anyone else.
///
/// # Errors
/// The turn no longer waits for its check (someone answered first), or a store failure.
pub(crate) async fn answer_locked_spec(
    state: &AppState,
    sid: &SessionId,
    q: &UserQuestion,
) -> Result<(), Spec002ApiError> {
    if !is_locked_spec_question(q, &q.turn_id) {
        return Ok(());
    }
    let turn_id = &q.turn_id;
    let picked = |choice: &str| {
        q.answer_mode == Some(QuestionAnswerMode::Choice) && q.answer.as_deref() == Some(choice)
    };
    let (revise, unlock) = if picked(UNLOCK_THE_SPEC) {
        let (store, session) = find_session_store_for_write(state, sid).await?;
        let stored = StoredCheck::read(store.db(), sid, turn_id, session.current_round).await?;
        let revision = stored.revision().unwrap_or_default();
        let comment = format!("{revision}\nThe spec is unlocked now: you may change it.");
        (Some(comment.trim().to_owned()), true)
    } else if picked(ACCEPT_THE_WORK) {
        (None, false)
    } else if let Some(words) = (q.answer.clone())
        .filter(|w| q.answer_mode == Some(QuestionAnswerMode::FreeText) && !w.trim().is_empty())
    {
        (Some(words), false)
    } else {
        return Ok(());
    };
    let answered = answer_check_with(state, sid, turn_id, revise, false, unlock);
    let (_, _saved) = Box::pin(answered).await?;
    Ok(())
}

pub(super) async fn delete_session_turn(
    State(state): State<AppState>,
    AxumPath((id, turn_id_raw)): AxumPath<(String, String)>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let turn_id = TurnId::new(turn_id_raw);

    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        if let Some(saved) = delete_session_turn_once(&store, session, &turn_id).await? {
            break saved;
        }
    };
    wake_driver(&state, &store, &session_id).await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

/// One try of [`delete_session_turn`]; `Ok(None)` when its write met another write.
async fn delete_session_turn_once(
    store: &WorkspaceStore,
    mut session: Session,
    turn_id: &TurnId,
) -> Result<Option<Session>, Spec002ApiError> {
    let session_id = session.id.clone();
    let read = session.updated_at_utc_ms;

    let Some(turn_idx) = session.turns.iter().position(|turn| turn.id == *turn_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Turn '{turn_id}' not found in session '{session_id}'"
        )));
    };

    let removed = session.turns.remove(turn_idx);
    for (idx, turn) in session.turns.iter_mut().enumerate() {
        turn.order_index = u32::try_from(idx).unwrap_or(u32::MAX);
    }

    if session.active_turn_id.as_ref() == Some(&removed.id) {
        session.active_turn_id = session
            .turns
            .iter()
            .find(|turn| {
                matches!(
                    turn.status,
                    TurnStatus::Pending | TurnStatus::WaitingForYou | TurnStatus::Running
                )
            })
            .map(|turn| turn.id.clone());
    }

    // Deleting a turn never reopens a session the driver ended (StoppedAtLimit, Completed).
    let reopens = !keeps_ended_status(&session);
    recompute_status_preserving_explicit_pause(&mut session, reopens);
    session.updated_at_utc_ms = now_utc_ms();

    write_session(store, &session, read).await
}

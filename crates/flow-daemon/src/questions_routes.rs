//! The questions agents ask the person (FTR-QUESTIONS). `GET /api/sessions/{id}/questions` and
//! `GET /api/sessions/{id}/cards/{card_id}/questions` list a session's or a card's questions,
//! oldest first, read-only (no lock, nothing started). `POST .../questions/answer` and
//! `POST .../cards/{card_id}/questions/answer` take the person's answers, all or none: 404 for a
//! question the route does not cover, 409 for one answered already or an ended session, 400 for
//! an answer that breaks its mode, 422 naming the field for a secret (checked first). A paused
//! session takes answers and starts nothing. `GET /api/sessions/{id}/decisions` lists what the
//! session's agents decided themselves, read from their stored outputs (no table of its own),
//! oldest first, read-only and bounded to the newest (`conversations_db::session_decisions`:
//! a very long session's oldest decisions are left out).

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    AnswerQuestionsRequest, AnswerQuestionsResponse, CardExecutionState, CardId,
    FieldValidationError, NodeId, QuestionAnswerMode, QuestionAnsweredBy, Session,
    SessionCheckpoint, SessionCommand, SessionDecisionsResponse, SessionId,
    SessionQuestionsResponse, TurnId, UserQuestion, now_utc_ms,
};
use flow_engine::{
    QuestionInputError,
    session_engine::{lifecycle::is_ended, spec_check::LOCKED_SPEC_ASKING},
    validate_question_answer,
};
use serde::Deserialize;

use crate::{
    WorkspaceDb,
    error::{DaemonError, Spec002ApiError},
    questions_db::record_answers,
    routes::AppState,
    secret_scan::ensure_no_secret,
    sessions_routes::find_session_store_for_write,
};

pub fn questions_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/questions", get(list_questions))
        .route(
            "/sessions/{id}/cards/{card_id}/questions",
            get(list_questions),
        )
        .route("/sessions/{id}/decisions", get(list_decisions))
        .route("/sessions/{id}/questions/answer", post(answer_questions))
        .route(
            "/sessions/{id}/cards/{card_id}/questions/answer",
            post(answer_questions),
        )
}

/// A route's session, and its card on the card routes.
#[derive(Deserialize)]
struct QuestionsPath {
    id: String,
    card_id: Option<String>,
}

/// A refusal with `status` naming `field`.
fn refuse(status: StatusCode, field: &str, code: &str, message: String) -> Spec002ApiError {
    let fields = vec![FieldValidationError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: message.clone(),
    }];
    Spec002ApiError::new(status, message, fields)
}

/// The questions of `session` a route covers: all of them, or those of its card `card` (404
/// for a card the session does not have).
async fn covered(
    db: &WorkspaceDb,
    session: &Session,
    card: Option<&CardId>,
) -> Result<Vec<UserQuestion>, Spec002ApiError> {
    let Some(card) = card else {
        return Ok(db.list_session_questions(&session.id).await?);
    };
    if !session.cards.iter().any(|c| c.id == *card) {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card}' not found"
        )));
    }
    Ok(db.list_card_questions(&session.id, card).await?)
}

async fn list_questions(
    State(state): State<AppState>,
    AxumPath(path): AxumPath<QuestionsPath>,
) -> Result<Json<SessionQuestionsResponse>, Spec002ApiError> {
    let (sid, card) = (SessionId::new(path.id), path.card_id.map(CardId));
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let (sid, card) = (sid.clone(), card.clone());
            async move {
                let (db, project) = (store.db(), Some((&entry.id, entry.name.as_str())));
                match db.get_session(&sid, project).await? {
                    Some(session) => Ok(Some(covered(db, &session, card.as_ref()).await?)),
                    None => Ok(None),
                }
            }
        })
        .await?;
    let questions = found.into_write_result(format!("Session '{sid}' not found"))?;
    Ok(Json(SessionQuestionsResponse { questions }))
}

/// The decisions of the session `id`, from a store opened read-only; 404 for an unknown session.
async fn list_decisions(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionDecisionsResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let db = store.db();
                match db
                    .get_session(&sid, Some((&entry.id, entry.name.as_str())))
                    .await?
                {
                    Some(_) => Ok(Some(db.session_decisions(&sid).await?)),
                    None => Ok(None),
                }
            }
        })
        .await?;
    let decisions = found.into_write_result(format!("Session '{sid}' not found"))?;
    Ok(Json(SessionDecisionsResponse { decisions }))
}

/// Whether `q` is the question a step's check asked about the locked spec its step follows.
fn is_locked_spec(q: &UserQuestion) -> bool {
    q.invocation_id.starts_with(LOCKED_SPEC_ASKING)
}

/// `question` answered by the person in `mode` with `answer` at `now`; a turn's question also
/// lets its node ask once more when `ask_more`.
fn answer_by_person(
    question: &mut UserQuestion,
    (mode, answer): (QuestionAnswerMode, Option<String>),
    ask_more: bool,
    now: i64,
) {
    question.answer = answer;
    question.answer_mode = Some(mode);
    question.answered_by = Some(QuestionAnsweredBy::Human);
    question.answered_at_utc_ms = Some(now);
    question.ask_more = (ask_more && question.card_id.is_none()).then_some(true);
}

/// The rows `req` answers among `covered`: each answer's question, then with `you_decide_rest`
/// every other pending one as `you_decide`. 404 for a question not covered, 409 for one
/// answered already (also by an earlier answer of `req`), 400 for an answer that breaks its
/// mode or a request that answers nothing.
fn answered_rows(
    mut covered: Vec<UserQuestion>,
    req: &AnswerQuestionsRequest,
    now: i64,
) -> Result<Vec<UserQuestion>, Spec002ApiError> {
    let ask_more = req.ask_more == Some(true);
    let mut answered = Vec::new();
    for (index, input) in req.answers.iter().enumerate() {
        let (field, id) = (format!("answers[{index}]"), &input.question_id);
        let Some(question) = covered.iter_mut().find(|q| q.id == *id) else {
            let message = format!("Question '{id}' not found");
            return Err(refuse(
                StatusCode::NOT_FOUND,
                &field,
                "unknown_question",
                message,
            ));
        };
        validate_question_answer(question, input).map_err(|err| {
            let (status, code) = if matches!(err, QuestionInputError::AlreadyAnswered { .. }) {
                (StatusCode::CONFLICT, "already_answered")
            } else {
                (StatusCode::BAD_REQUEST, "invalid_answer")
            };
            refuse(status, &field, code, err.to_string())
        })?;
        // A step check's question about its locked spec is the person's own to decide.
        let leaves = matches!(
            input.mode,
            QuestionAnswerMode::Default | QuestionAnswerMode::YouDecide
        );
        if leaves && is_locked_spec(question) {
            let message = "Only you can answer this question: unlock the spec, accept the work, \
                           or write what to change"
                .to_owned();
            return Err(refuse(
                StatusCode::BAD_REQUEST,
                &field,
                "yours_to_answer",
                message,
            ));
        }
        let text = match input.mode {
            QuestionAnswerMode::Choice | QuestionAnswerMode::FreeText => input.answer.clone(),
            QuestionAnswerMode::Default => Some(question.default_answer.clone()),
            QuestionAnswerMode::YouDecide => None,
        };
        answer_by_person(question, (input.mode, text), ask_more, now);
        answered.push(question.clone());
    }
    if req.you_decide_rest == Some(true) {
        let rest = |q: &&mut UserQuestion| q.answered_by.is_none() && !is_locked_spec(q);
        for question in covered.iter_mut().filter(rest) {
            answer_by_person(
                question,
                (QuestionAnswerMode::YouDecide, None),
                ask_more,
                now,
            );
            answered.push(question.clone());
        }
    }
    if answered.is_empty() {
        let message = "There is no question to answer".to_owned();
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "answers",
            "nothing_to_answer",
            message,
        ));
    }
    Ok(answered)
}

async fn answer_questions(
    State(state): State<AppState>,
    AxumPath(path): AxumPath<QuestionsPath>,
    Json(req): Json<AnswerQuestionsRequest>,
) -> Result<Json<AnswerQuestionsResponse>, Spec002ApiError> {
    ensure_no_secret(&req)?;
    let (sid, card) = (SessionId::new(path.id), path.card_id.map(CardId));
    if card.is_some() && req.ask_more == Some(true) {
        let message = "ask_more is for a turn's questions, not a card's".to_owned();
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "ask_more",
            "card_question",
            message,
        ));
    }
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    if is_ended(session.status) {
        let message = format!("Session '{sid}' has ended");
        return Err(Spec002ApiError::conflict(message, Vec::new()));
    }
    let covered = covered(store.db(), &session, card.as_ref()).await?;
    let rows = answered_rows(covered, &req, now_utc_ms())?;
    // The check that asked about a locked spec must still wait, or nothing is answered.
    for q in rows.iter().filter(|q| is_locked_spec(q)) {
        Box::pin(crate::sessions_routes::locked_spec_waits(
            &state, &sid, &q.turn_id,
        ))
        .await?;
    }
    let answered = (record_answers(&store, &session, rows).await).map_err(|err| {
        if let DaemonError::Conflict { message, .. } = err {
            Spec002ApiError::conflict(message, Vec::new())
        } else {
            err.into()
        }
    })?;
    // A question a step's check asked about its locked spec is answered by doing what it says;
    // no agent asked it, so none runs again for it.
    let (by_check, by_agents): (Vec<&UserQuestion>, Vec<&UserQuestion>) =
        (answered.iter()).partition(|q| is_locked_spec(q));
    for q in by_check {
        Box::pin(crate::sessions_routes::answer_locked_spec(&state, &sid, q)).await?;
    }
    let remaining = store.db().list_pending_questions(Some(&sid)).await?;
    let pending = remaining.len();
    let mut ready_units: Vec<(TurnId, Option<CardId>, NodeId)> = Vec::new();
    for q in by_agents {
        let unit_still_pending = remaining
            .iter()
            .any(|p| p.turn_id == q.turn_id && p.card_id == q.card_id);
        if unit_still_pending {
            continue;
        }
        if let Some(existing) = ready_units
            .iter_mut()
            .find(|(t, c, _)| *t == q.turn_id && *c == q.card_id)
        {
            existing.2 = q.node_id.clone();
        } else {
            ready_units.push((q.turn_id.clone(), q.card_id.clone(), q.node_id.clone()));
        }
    }
    if !ready_units.is_empty() {
        // A paused session starts nothing on an answer: its next attempt waits on disk until
        // resumed, and only an already-draining (`Pausing`) live driver is notified.
        if session.pause_reason.is_some() {
            ensure_pending_resume_checkpoints(store.db(), &sid, &ready_units).await?;
            if session.launch_snapshot.is_some() && state.session_drivers.driving(&sid) {
                let commands = ready_units
                    .into_iter()
                    .map(
                        |(turn_id, card_id, node_id)| SessionCommand::ResumeAfterQuestions {
                            turn_id,
                            card_id,
                            node_id,
                        },
                    )
                    .collect();
                let _ = state
                    .session_drivers
                    .ask(
                        std::sync::Arc::clone(&store),
                        std::sync::Arc::clone(&state.run_manager),
                        sid,
                        commands,
                    )
                    .await?;
            }
        } else if session.launch_snapshot.is_some() {
            let commands = ready_units
                .into_iter()
                .map(
                    |(turn_id, card_id, node_id)| SessionCommand::ResumeAfterQuestions {
                        turn_id,
                        card_id,
                        node_id,
                    },
                )
                .collect();
            let _ = state
                .session_drivers
                .ask(
                    std::sync::Arc::clone(&store),
                    std::sync::Arc::clone(&state.run_manager),
                    sid,
                    commands,
                )
                .await?;
        }
    }
    Ok(Json(AnswerQuestionsResponse {
        answered,
        pending: u32::try_from(pending).unwrap_or(u32::MAX),
    }))
}

async fn ensure_pending_resume_checkpoints(
    db: &WorkspaceDb,
    sid: &SessionId,
    ready_units: &[(TurnId, Option<CardId>, NodeId)],
) -> Result<(), DaemonError> {
    let mut latest = std::collections::BTreeMap::new();
    for cp in db.list_checkpoints(sid).await? {
        latest.insert((cp.turn_id.clone(), cp.card_id.clone()), cp);
    }
    let now = now_utc_ms();
    for (turn_id, card_id, _) in ready_units {
        let Some(cp) = latest.get(&(turn_id.clone(), card_id.clone())) else {
            continue;
        };
        if cp.state != CardExecutionState::Pending {
            db.save_checkpoint(&SessionCheckpoint {
                session_id: sid.clone(),
                turn_id: turn_id.clone(),
                card_id: card_id.clone(),
                attempt: cp.attempt.saturating_add(1),
                state: CardExecutionState::Pending,
                run_id: None,
                output_validation: Vec::new(),
                error: None,
                failure: None,
                verdict_approved: None,
                ended_by: None,
                round: cp.round,
                base_sha: None,
                folder_bases: None,
                updated_at_utc_ms: now,
            })
            .await?;
        }
    }
    Ok(())
}

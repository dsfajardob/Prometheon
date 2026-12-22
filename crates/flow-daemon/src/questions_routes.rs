#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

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
    AnswerQuestionsRequest, AnswerQuestionsResponse, CardId, FieldValidationError,
    QuestionAnswerMode, QuestionAnsweredBy, Session, SessionDecisionsResponse, SessionId,
    SessionQuestionsResponse, UserQuestion, now_utc_ms,
};
use flow_engine::{
    QuestionInputError, session_engine::lifecycle::is_ended, validate_question_answer,
};
use serde::Deserialize;

use crate::{
    WorkspaceDb,
    error::{DaemonError, Spec002ApiError},
    questions_db::record_answers,
    routes::AppState,
    secret_scan::ensure_no_secret,
    sessions_routes::{find_session_store_for_write, wake_driver},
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
        let text = match input.mode {
            QuestionAnswerMode::Choice | QuestionAnswerMode::FreeText => input.answer.clone(),
            QuestionAnswerMode::Default => Some(question.default_answer.clone()),
            QuestionAnswerMode::YouDecide => None,
        };
        answer_by_person(question, (input.mode, text), ask_more, now);
        answered.push(question.clone());
    }
    if req.you_decide_rest == Some(true) {
        for question in covered.iter_mut().filter(|q| q.answered_by.is_none()) {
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
    let answered = (record_answers(&store, &session, rows).await).map_err(|err| {
        if let DaemonError::Conflict { message, .. } = err {
            Spec002ApiError::conflict(message, Vec::new())
        } else {
            err.into()
        }
    })?;
    let pending = store.db().list_pending_questions(Some(&sid)).await?.len();
    // A paused session starts nothing on an answer: its driver is woken when it resumes.
    if session.pause_reason.is_none() {
        wake_driver(&state, &store, &sid).await;
    }
    Ok(Json(AnswerQuestionsResponse {
        answered,
        pending: u32::try_from(pending).unwrap_or(u32::MAX),
    }))
}

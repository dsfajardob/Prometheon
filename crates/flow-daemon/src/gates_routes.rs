//! Human gate decisions: `POST /api/sessions/{id}/gates/{gate_id}/decide` and
//! `/select-cards`. A decision is checked against the gate's version (409 when stale, repeated
//! or of the wrong kind), recorded with its audit row and event, and handed to the session
//! driver, which applies it through the engine.

use std::num::NonZeroU32;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use flow_contracts::{
    Actor, BoardColumn, CardExecutionState, CardId, CardKind, EventStore, FieldValidationError,
    GateConflict, GateConflictReason, GateDecision, GateDecisionRecord, GateDecisionRequest,
    GateId, GateKind, NewEvent, OpenGate, ReviewCommentState, SelectCardsRequest, Session,
    SessionCard, SessionEvent, SessionId, now_utc_ms,
};
use flow_engine::{
    GateConflictError, evaluate_gate_decision, send_back_checkpoints,
    session_engine::{
        decide::CardsAtOnce,
        lifecycle::is_ended,
        progress::unchosen_prerequisite,
        waves::{compute_waves, transitive_prerequisites},
    },
};

use crate::{
    db::WorkspaceDb,
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    session_driver::edit_session,
    sessions_db::{CommentSubject, finished_by_user, gate_closed_by, make_activity_item_at},
    sessions_routes::{find_session_store_for_write, wake_driver},
};

/// Shown when a person sends back a whole review whose feeding cards are all Done.
pub(crate) const ALL_CARDS_DONE_SEND_BACK: &str = "All cards this review covers are already Done, so a send back reaches no builder; approve the review, stop here, or take a Done card back first.";

/// The gate decision routes (nested under `/api`).
pub fn gates_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/gates/{gate_id}/decide", post(decide_gate))
        .route(
            "/sessions/{id}/gates/{gate_id}/select-cards",
            post(select_cards),
        )
}

/// A refused gate decision: a 409 answers a [`GateConflict`] body, anything else the usual
/// error envelope.
#[derive(Debug)]
pub enum GateRouteError {
    Api(Spec002ApiError),
    Conflict(GateConflict),
}

impl From<Spec002ApiError> for GateRouteError {
    fn from(err: Spec002ApiError) -> Self {
        Self::Api(err)
    }
}

impl From<DaemonError> for GateRouteError {
    fn from(err: DaemonError) -> Self {
        Self::Api(err.into())
    }
}

impl IntoResponse for GateRouteError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(err) => err.into_response(),
            Self::Conflict(body) => (StatusCode::CONFLICT, Json(body)).into_response(),
        }
    }
}

type Accepted = (StatusCode, Json<GateDecisionRecord>);

async fn decide_gate(
    State(state): State<AppState>,
    Path((id, gate_id)): Path<(String, String)>,
    Json(req): Json<GateDecisionRequest>,
) -> Result<Accepted, GateRouteError> {
    let (sid, gate_id) = (SessionId::new(id), GateId::new(gate_id));
    let confirm = req.confirm_open_comments.unwrap_or(false);
    let seen = (req.expected_version, req.round);
    record_decision(&state, sid, gate_id, seen, req.decision, confirm).await
}

async fn select_cards(
    State(state): State<AppState>,
    Path((id, gate_id)): Path<(String, String)>,
    Json(req): Json<SelectCardsRequest>,
) -> Result<Accepted, GateRouteError> {
    let (sid, gate_id) = (SessionId::new(id), GateId::new(gate_id));
    let item_ids = req.card_ids.into_iter().map(|c| c.0).collect();
    let decision = GateDecision::Select { item_ids };
    let seen = (req.expected_version, req.round);
    record_decision(&state, sid, gate_id, seen, decision, false).await
}

/// Records a person's decision made against the gate `version` seen in the session's `round`
/// (when the request names one): a round the session is no longer in answers 409
/// `gate_round_stale` and changes nothing.
async fn record_decision(
    state: &AppState,
    sid: SessionId,
    gate_id: GateId,
    (version, round): (NonZeroU32, Option<u32>),
    decision: GateDecision,
    confirm_open_comments: bool,
) -> Result<Accepted, GateRouteError> {
    let (store, session) = find_session_store_for_write(state, &sid).await?;
    if let Some(seen) = round.filter(|r| *r != session.current_round) {
        let gates = store.db().list_gates(Some(&sid)).await?;
        let Some((gate, _)) = gates.into_iter().find(|(g, _)| g.gate_id == gate_id) else {
            return Err(Spec002ApiError::not_found(format!("Gate '{gate_id}' not found")).into());
        };
        return Err(GateRouteError::Conflict(GateConflict {
            error: format!(
                "This decision was made in round {seen}; the session is in round {} now",
                session.current_round
            ),
            reason: GateConflictReason::GateRoundStale,
            current_version: gate.version,
        }));
    }
    let decided = decide_in_store_as_inner(
        store.db(),
        &session,
        gate_id,
        version,
        decision,
        Actor::User,
        confirm_open_comments,
    )
    .await;
    // A gate already closed may have been decided by a daemon that stopped before it woke
    // the driver: waking it again is harmless.
    let closed = matches!(&decided, Err(GateRouteError::Conflict(c)) if c.reason == GateConflictReason::Closed);
    if decided.is_ok() || closed {
        wake_driver(state, &store, &sid).await;
    }
    Ok((StatusCode::ACCEPTED, Json(decided?)))
}

/// Checks a decision of the user on a gate of `session` and records it in the session's
/// store ([`decide_in_store_as`]). The driver is not woken.
///
/// # Errors
/// As [`decide_in_store_as`].
pub async fn decide_in_store(
    db: &WorkspaceDb,
    session: &Session,
    gate_id: GateId,
    version: NonZeroU32,
    decision: GateDecision,
) -> Result<GateDecisionRecord, GateRouteError> {
    decide_in_store_as(db, session, gate_id, version, decision, Actor::User).await
}

/// Checks a decision on a gate of `session` and records it as made `by` in the session's
/// store: the gate closes with its audit row and, for a send back, the next attempts of the
/// turn's passed units, all in one transaction; then `GateResolved` is logged. YOLO
/// (`Actor::System`) may select no card when the Backlog is empty.
///
/// # Errors
/// 404 for an unknown gate, 409 ([`GateConflict`]) for a stale version, a closed gate, the
/// wrong kind of decision or open inline comments (a card's or a step's), 422 for an empty
/// send-back note without drafts, an empty selection, a card not on the board or (for the user's
/// choice) a card put off for later or waiting on a card that does not exist.
pub async fn decide_in_store_as(
    db: &WorkspaceDb,
    session: &Session,
    gate_id: GateId,
    version: NonZeroU32,
    decision: GateDecision,
    by: Actor,
) -> Result<GateDecisionRecord, GateRouteError> {
    decide_in_store_as_inner(db, session, gate_id, version, decision, by, false).await
}

async fn decide_in_store_as_inner(
    db: &WorkspaceDb,
    session: &Session,
    gate_id: GateId,
    version: NonZeroU32,
    decision: GateDecision,
    by: Actor,
    confirm_open_comments: bool,
) -> Result<GateDecisionRecord, GateRouteError> {
    let gates = db.list_gates(Some(&session.id)).await?;
    let Some((gate, open)) = gates.into_iter().find(|(g, _)| g.gate_id == gate_id) else {
        return Err(Spec002ApiError::not_found(format!("Gate '{gate_id}' not found")).into());
    };
    let open = open && gate_closed_by(session, &gate).is_none();
    if open
        && version == gate.version
        && matches!(decision, GateDecision::SendBack { .. })
        && all_feeding_cards_done(db, session, &gate).await?
    {
        if let Some(turn_id) = gate.turn_id.as_ref() {
            let _ = edit_session(db, &session.id, None, |s| {
                let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) else {
                    return Ok(false);
                };
                t.activity.push(make_activity_item_at(
                    flow_contracts::ActivityLevel::Warning,
                    ALL_CARDS_DONE_SEND_BACK.to_owned(),
                    now_utc_ms(),
                ));
                Ok(true)
            })
            .await;
        }
        return Err(GateRouteError::Conflict(GateConflict {
            error: ALL_CARDS_DONE_SEND_BACK.to_owned(),
            reason: GateConflictReason::WrongKind,
            current_version: gate.version,
        }));
    }
    check(&gate, open, version, &decision)?;
    let comments = comment_subject(&gate, session);
    // The note reaches an agent's prompt: it is scanned like any other note before anything
    // is written. An empty note is accepted on a card's or a step's gate only when it has draft
    // comments.
    if let GateDecision::SendBack { note } = &decision {
        if let Err(mut err) = ensure_no_secret(note) {
            "decision.note".clone_into(&mut err.field);
            return Err(Spec002ApiError::from(err).into());
        }
        if note.trim().is_empty() {
            let has_drafts = match comments {
                Some(subject) => db
                    .list_review_comments(&session.id, subject)
                    .await?
                    .iter()
                    .any(|c| c.state == ReviewCommentState::Draft),
                None => false,
            };
            if !has_drafts {
                let why = "Add a note explaining what to change, or leave at least one inline draft comment.";
                return Err(Spec002ApiError::unprocessable(
                    why,
                    vec![FieldValidationError {
                        field: "decision.note".to_owned(),
                        code: "empty_note".to_owned(),
                        message: why.to_owned(),
                    }],
                )
                .into());
            }
        }
    }
    if matches!(decision, GateDecision::Approve)
        && by == Actor::User
        && !confirm_open_comments
        && let Some(subject) = comments
    {
        let open_count = db.count_open_review_comments(&session.id, subject).await?;
        if open_count > 0 {
            let plural = if open_count == 1 {
                "comment"
            } else {
                "comments"
            };
            let what = match subject {
                CommentSubject::Card(_) => "card",
                CommentSubject::Step { .. } => "step",
            };
            return Err(GateRouteError::Conflict(GateConflict {
                error: format!(
                    "This {what} still has {open_count} open review {plural}; confirm approval to continue anyway."
                ),
                reason: GateConflictReason::OpenComments,
                current_version: gate.version,
            }));
        }
    }
    if let GateDecision::Select { item_ids } = &decision {
        let unknown = item_ids
            .iter()
            .find(|id| !session.cards.iter().any(|c| &c.id.0 == *id));
        let refused = match (item_ids.is_empty() && by == Actor::User, unknown) {
            (true, _) => Some("Choose at least one card, or stop the session".to_owned()),
            (false, Some(id)) => Some(format!("Card '{id}' is not on the board")),
            // YOLO never picks such a card: only the user's choice is checked.
            (false, None) if by == Actor::User => cannot_implement(session, item_ids),
            (false, None) => None,
        };
        if let Some(detail) = refused {
            return Err(Spec002ApiError::unprocessable(detail, Vec::new()).into());
        }
    }
    let record = GateDecisionRecord {
        gate_id: gate_id.clone(),
        session_id: session.id.clone(),
        version,
        decision: decision.clone(),
        by: by.clone(),
        decided_at_utc_ms: now_utc_ms(),
    };
    let pending = match &decision {
        GateDecision::SendBack { .. } => {
            let cps = db.list_checkpoints(&session.id).await?;
            // An Integration card's gate carries `card_id`, while the integration step's unit
            // checkpoint is whole-step (`card_id: None`).
            let is_integration_card = gate.card_id.as_ref().is_some_and(|id| {
                session
                    .cards
                    .iter()
                    .any(|c| &c.id == id && c.kind == Some(CardKind::Integration))
            });
            let effective_gate = if is_integration_card {
                OpenGate {
                    card_id: None,
                    ..gate.clone()
                }
            } else {
                gate.clone()
            };
            send_back_checkpoints(
                &effective_gate,
                &cps,
                session.current_round,
                record.decided_at_utc_ms,
            )
        }
        GateDecision::Approve | GateDecision::Select { .. } | GateDecision::Stop => Vec::new(),
    };
    // A person's send back opens the step's drafts with the decision (a card's are found by
    // the store from the gate's card).
    let step_drafts = comments.filter(|s| matches!(s, CommentSubject::Step { .. }));
    if let Some((now, open)) = db.decide_gate_with(&record, &pending, step_drafts).await? {
        check(&now, open, version, &decision)?;
        return Err(GateRouteError::Conflict(GateConflict {
            error: "The gate changed since you saw it".to_owned(),
            reason: GateConflictReason::Stale,
            current_version: now.version,
        }));
    }
    let event = SessionEvent::GateResolved {
        gate_id,
        decision,
        by,
        turn_id: gate.turn_id,
        version: Some(version),
    };
    db.event_store()
        .append(NewEvent::session(session.id.clone(), None, event))
        .await
        .map_err(DaemonError::from)?;
    Ok(record)
}

/// Why the first chosen card that can never be implemented is refused: it is put off for
/// later (or waits on such a card), or it waits, directly or through other cards, on a code no
/// card of the session has, or a card of the session it waits for directly is neither Done
/// nor chosen too. `None` when every chosen card may run.
fn cannot_implement(session: &Session, item_ids: &[String]) -> Option<String> {
    let cards = session.cards.as_slice();
    let later = compute_waves(session.id.clone(), cards, &[], CardsAtOnce::default()).later_codes;
    let by_code = |code: &str| cards.iter().find(|c| c.code == code);
    let missing = |card: &SessionCard| {
        let mut deps = card.depends_on_codes.iter();
        deps.find(|code| by_code(code).is_none()).cloned()
    };
    let chosen = item_ids
        .iter()
        .filter_map(|id| cards.iter().find(|c| &c.id.0 == id));
    for card in chosen {
        if card.chat_draft == Some(true) {
            return Some(format!(
                "Accept draft card {} on the Board before choosing it",
                card.code
            ));
        }
        let unaccepted_prereq = transitive_prerequisites(cards, &card.code)
            .into_iter()
            .find_map(|code| by_code(&code).filter(|c| c.chat_draft == Some(true)));
        if let Some(draft) = unaccepted_prereq {
            return Some(format!(
                "Accept draft card {} on the Board before choosing {}",
                draft.code, card.code
            ));
        }
        if later.contains(&card.code) {
            return Some(format!(
                "Card {} is put off for later: put it back in the plan before choosing it",
                card.code
            ));
        }
        let waits = std::iter::once(card.code.clone())
            .chain(transitive_prerequisites(cards, &card.code))
            .find_map(|code| by_code(&code).and_then(missing));
        if let Some(gone) = waits {
            return Some(format!(
                "Card {} waits for the card {gone}, which no card of this session has",
                card.code
            ));
        }
    }
    unchosen_prerequisite(cards, item_ids).map(|(card, prerequisite)| {
        let (code, before) = (&card.code, &prerequisite.code);
        format!("Card {code} waits for the card {before}, which is not done: choose {before} too")
    })
}

/// How a decision of the system on a gate ended ([`decide_or_take_winner`]).
#[derive(Debug)]
pub enum Taken {
    /// Ours was recorded.
    Decided(GateDecisionRecord),
    /// Someone decided first: this decision won, for the caller to go on with.
    TookWinner(GateDecisionRecord),
    /// The gate closed with no decision (its turn was deleted or its session ended): nothing
    /// to decide any more.
    GateGone,
    /// The session is paused, pausing, being finished or has ended: the system decides
    /// nothing, and the gate waits for the resume.
    Halted,
}

/// Whether the system (YOLO) may decide a gate of `session`: never while it is paused or
/// pausing (a pause always carries its reason; a `Paused` without one is only what the turns
/// gave between steps), nor once the user finished it or it ended.
#[must_use]
pub fn system_may_decide(session: &Session) -> bool {
    session.pause_reason.is_none() && !is_ended(session.status) && !finished_by_user(session)
}

/// Records a decision of `by` ([`decide_in_store_as`]); on a 409, the decision that won or,
/// with none on record, that the gate is gone. A decision of the system is refused
/// ([`Taken::Halted`]) when the session, read again, is paused, pausing or ended.
///
/// # Errors
/// Any other refusal.
pub async fn decide_or_take_winner(
    db: &WorkspaceDb,
    session: &Session,
    gate_id: GateId,
    version: NonZeroU32,
    decision: GateDecision,
    by: Actor,
) -> Result<Taken, DaemonError> {
    if by == Actor::System {
        match db.get_session(&session.id, None).await? {
            None => return Ok(Taken::GateGone),
            Some(now) if !system_may_decide(&now) => return Ok(Taken::Halted),
            Some(_) => {}
        }
    }
    match decide_in_store_as(db, session, gate_id.clone(), version, decision, by).await {
        Ok(record) => return Ok(Taken::Decided(record)),
        Err(GateRouteError::Conflict(_)) => {}
        Err(GateRouteError::Api(err)) => {
            return Err(DaemonError::Internal(format!(
                "Gate '{gate_id}' refused the decision: {}",
                err.0.detail
            )));
        }
    }
    let decisions = db.list_gate_decisions(&session.id).await?;
    let won = decisions.into_iter().rev().find(|d| d.gate_id == gate_id);
    Ok(won.map_or(Taken::GateGone, Taken::TookWinner))
}

/// Whether `gate` is a whole-step review whose feeding cards this round are all Done, so a
/// send back reaches no builder.
async fn all_feeding_cards_done(
    db: &WorkspaceDb,
    session: &Session,
    gate: &OpenGate,
) -> Result<bool, DaemonError> {
    if gate.card_id.is_some() {
        return Ok(false);
    }
    let whole_review = (gate.kind == GateKind::NodeHumanReview && gate.sends_back == Some(false))
        || gate.kind == GateKind::ApproveCard;
    if !whole_review {
        return Ok(false);
    }
    let cps = db.list_checkpoints(&session.id).await?;
    let fed_cards: Vec<&CardId> = cps
        .iter()
        .filter(|cp| {
            cp.state == CardExecutionState::Succeeded
                && cp.round == Some(session.current_round)
                && Some(&cp.turn_id) != gate.turn_id.as_ref()
        })
        .filter_map(|cp| cp.card_id.as_ref())
        .collect();
    if fed_cards.is_empty() {
        return Ok(false);
    }
    Ok(fed_cards.into_iter().all(|id| {
        session
            .cards
            .iter()
            .find(|c| &c.id == id)
            .is_some_and(|c| c.column == BoardColumn::Done)
    }))
}

/// Whose inline review comments `gate` reads: its card's, or, on a gate of a step without a
/// card, the step's in the session's round (CHANGES-04E).
fn comment_subject<'a>(gate: &'a OpenGate, session: &Session) -> Option<CommentSubject<'a>> {
    match (gate.card_id.as_ref(), gate.turn_id.as_ref()) {
        (Some(card_id), _) => Some(CommentSubject::Card(card_id)),
        (None, Some(turn_id)) => Some(CommentSubject::Step {
            turn_id,
            round: session.current_round,
        }),
        (None, None) => None,
    }
}

/// Whether `decision` may close `gate`, answered as a 409 body when it may not.
fn check(
    gate: &OpenGate,
    open: bool,
    version: NonZeroU32,
    decision: &GateDecision,
) -> Result<(), GateRouteError> {
    let refused = evaluate_gate_decision(gate, open, version, decision).err();
    let wrong = if matches!(decision, GateDecision::SendBack { .. }) {
        "Nothing before this gate can be sent back: approve it or stop here"
    } else {
        "This gate does not choose cards"
    };
    let Some(err) = refused else {
        return Ok(());
    };
    let (reason, error) = match err {
        GateConflictError::Closed(_) => (
            GateConflictReason::Closed,
            "This gate is already decided or no longer waits for you",
        ),
        GateConflictError::StaleVersion { .. } => (
            GateConflictReason::Stale,
            "The gate changed since you saw it",
        ),
        GateConflictError::WrongDecision(_) => (GateConflictReason::WrongKind, wrong),
    };
    Err(GateRouteError::Conflict(GateConflict {
        error: error.to_owned(),
        reason,
        current_version: gate.version,
    }))
}

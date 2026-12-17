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
    Actor, EventStore, GateConflict, GateConflictReason, GateDecision, GateDecisionRecord,
    GateDecisionRequest, GateId, NewEvent, OpenGate, SelectCardsRequest, Session, SessionEvent,
    SessionId, now_utc_ms,
};
use flow_engine::{GateConflictError, evaluate_gate_decision, send_back_checkpoints};

use crate::{
    db::WorkspaceDb,
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    sessions_db::gate_closed_by,
    sessions_routes::{find_session_store_for_write, wake_driver},
};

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
    record_decision(&state, sid, gate_id, req.expected_version, req.decision).await
}

async fn select_cards(
    State(state): State<AppState>,
    Path((id, gate_id)): Path<(String, String)>,
    Json(req): Json<SelectCardsRequest>,
) -> Result<Accepted, GateRouteError> {
    let (sid, gate_id) = (SessionId::new(id), GateId::new(gate_id));
    let item_ids = req.card_ids.into_iter().map(|c| c.0).collect();
    let decision = GateDecision::Select { item_ids };
    record_decision(&state, sid, gate_id, req.expected_version, decision).await
}

async fn record_decision(
    state: &AppState,
    sid: SessionId,
    gate_id: GateId,
    version: NonZeroU32,
    decision: GateDecision,
) -> Result<Accepted, GateRouteError> {
    let (store, session) = find_session_store_for_write(state, &sid).await?;
    let decided = decide_in_store(store.db(), &session, gate_id, version, decision).await;
    // A gate already closed may have been decided by a daemon that stopped before it woke
    // the driver: waking it again is harmless.
    let closed = matches!(&decided, Err(GateRouteError::Conflict(c)) if c.reason == GateConflictReason::Closed);
    if decided.is_ok() || closed {
        wake_driver(state, &store, &sid).await;
    }
    Ok((StatusCode::ACCEPTED, Json(decided?)))
}

/// Checks a decision on a gate of `session` and records it in the session's store: the gate
/// closes with its audit row and, for a send back, the next attempts of the turn's passed
/// units, all in one transaction; then `GateResolved` is logged. The driver is not woken.
///
/// # Errors
/// 404 for an unknown gate, 409 ([`GateConflict`]) for a stale version, a closed gate or the
/// wrong kind of decision, 422 for an empty selection or a card not on the board.
pub async fn decide_in_store(
    db: &WorkspaceDb,
    session: &Session,
    gate_id: GateId,
    version: NonZeroU32,
    decision: GateDecision,
) -> Result<GateDecisionRecord, GateRouteError> {
    let gates = db.list_gates(Some(&session.id)).await?;
    let Some((gate, open)) = gates.into_iter().find(|(g, _)| g.gate_id == gate_id) else {
        return Err(Spec002ApiError::not_found(format!("Gate '{gate_id}' not found")).into());
    };
    let open = open && gate_closed_by(session, &gate).is_none();
    check(&gate, open, version, &decision)?;
    // The note reaches an agent's prompt: it is scanned like any other note before anything
    // is written.
    if let GateDecision::SendBack { note } = &decision
        && let Err(mut err) = ensure_no_secret(note)
    {
        err.field = "decision.note".to_owned();
        return Err(Spec002ApiError::from(err).into());
    }
    if let GateDecision::Select { item_ids } = &decision {
        let unknown = item_ids
            .iter()
            .find(|id| !session.cards.iter().any(|c| &c.id.0 == *id));
        let refused = match (item_ids.is_empty(), unknown) {
            (true, _) => Some("Choose at least one card, or stop the session".to_owned()),
            (false, Some(id)) => Some(format!("Card '{id}' is not on the board")),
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
        by: Actor::User,
        decided_at_utc_ms: now_utc_ms(),
    };
    let pending = match &decision {
        GateDecision::SendBack { .. } => {
            let cps = db.list_checkpoints(&session.id).await?;
            send_back_checkpoints(&gate, &cps, session.current_round, record.decided_at_utc_ms)
        }
        GateDecision::Approve | GateDecision::Select { .. } | GateDecision::Stop => Vec::new(),
    };
    if let Some((now, open)) = db.decide_gate(&record, &pending).await? {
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
        by: Actor::User,
        turn_id: gate.turn_id,
        version: Some(version),
    };
    db.event_store()
        .append(NewEvent::session(session.id.clone(), None, event))
        .await
        .map_err(DaemonError::from)?;
    Ok(record)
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

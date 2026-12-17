//! Human gate decisions: `POST /api/sessions/{id}/gates/{gate_id}/decide` and
//! `/select-cards`. A decision is checked against the gate's version (409 when stale, repeated
//! or of the wrong kind), recorded with its audit row and event, and handed to the session
//! driver, which applies it through the engine.

use std::{collections::BTreeMap, num::NonZeroU32};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use flow_contracts::{
    Actor, CardExecutionState, CardId, EventStore, GateDecision, GateDecisionRecord,
    GateDecisionRequest, GateId, NewEvent, SelectCardsRequest, SessionCheckpoint, SessionEvent,
    SessionId, now_utc_ms,
};
use flow_engine::session_engine::gates::evaluate_gate_decision;

use crate::{
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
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

type Accepted = (StatusCode, Json<GateDecisionRecord>);

async fn decide_gate(
    State(state): State<AppState>,
    Path((id, gate_id)): Path<(String, String)>,
    Json(req): Json<GateDecisionRequest>,
) -> Result<Accepted, Spec002ApiError> {
    let (sid, gate_id) = (SessionId::new(id), GateId::new(gate_id));
    record_decision(&state, sid, gate_id, req.expected_version, req.decision).await
}

async fn select_cards(
    State(state): State<AppState>,
    Path((id, gate_id)): Path<(String, String)>,
    Json(req): Json<SelectCardsRequest>,
) -> Result<Accepted, Spec002ApiError> {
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
) -> Result<Accepted, Spec002ApiError> {
    let (store, session) = find_session_store_for_write(state, &sid).await?;
    let db = store.db();
    let gates = db.list_gates(Some(&sid)).await?;
    let Some((gate, open)) = gates.into_iter().find(|(g, _)| g.gate_id == gate_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Gate '{gate_id}' not found"
        )));
    };
    evaluate_gate_decision(&gate, open, version, &decision)
        .map_err(|err| Spec002ApiError::conflict(format!("{err:?}"), Vec::new()))?;
    if let GateDecision::Select { item_ids } = &decision
        && let Some(unknown) = item_ids
            .iter()
            .find(|id| !session.cards.iter().any(|c| &c.id.0 == *id))
    {
        return Err(Spec002ApiError::unprocessable(
            format!("Card '{unknown}' is not on the board"),
            Vec::new(),
        ));
    }
    let record = GateDecisionRecord {
        gate_id: gate_id.clone(),
        session_id: sid.clone(),
        version,
        decision: decision.clone(),
        by: Actor::User,
        decided_at_utc_ms: now_utc_ms(),
    };
    db.decide_gate(&gate, &record).await?;
    // A send back runs the turn's passed attempts again: each gets its next attempt, the way
    // a retry asks for one, so a restarted driver still runs it.
    if let (GateDecision::SendBack { .. }, Some(turn_id)) = (&decision, &gate.turn_id) {
        let mut latest: BTreeMap<Option<CardId>, SessionCheckpoint> = BTreeMap::new();
        for cp in db.list_checkpoints(&sid).await? {
            if &cp.turn_id == turn_id {
                latest.insert(cp.card_id.clone(), cp);
            }
        }
        let passed = latest
            .into_values()
            .filter(|cp| cp.state == CardExecutionState::Succeeded);
        for cp in passed {
            db.save_checkpoint(&SessionCheckpoint {
                attempt: cp.attempt.saturating_add(1),
                state: CardExecutionState::Pending,
                run_id: None,
                output_validation: Vec::new(),
                error: None,
                verdict_approved: None,
                updated_at_utc_ms: record.decided_at_utc_ms,
                ..cp
            })
            .await?;
        }
    }
    let event = SessionEvent::GateResolved {
        gate_id,
        decision,
        by: Actor::User,
    };
    db.event_store()
        .append(NewEvent::session(sid.clone(), None, event))
        .await
        .map_err(DaemonError::from)?;
    wake_driver(state, &store, &sid).await;
    Ok((StatusCode::ACCEPTED, Json(record)))
}

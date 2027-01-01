//! Changing a step of a session before it runs (`PATCH /api/sessions/{id}/steps/{step_id}`).

use std::sync::Arc;

use crate::error::DaemonError;
use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use flow_contracts::{Session, SessionId, StepId, UpdateSessionStepRequest, now_utc_ms};
use flow_engine::session_engine::step_edit::{StepEditError, edit_session_step};

use crate::{
    error::Spec002ApiError, routes::AppState, secret_scan::ensure_no_secret,
    sessions_db::make_turn_activity_item,
};

use super::{SessionTries, control::with_stopped_by, field_err, find_session_store_for_write};

fn refused(err: StepEditError) -> Spec002ApiError {
    match err {
        StepEditError::NotFound(why) => Spec002ApiError::not_found(why),
        StepEditError::Locked(lock) => {
            let why = lock.reason();
            Spec002ApiError::conflict(why, vec![field_err("step", "step_locked", why)])
        }
        StepEditError::Invalid(fields) => {
            let why = fields.first().map_or_else(
                || "The step change is not valid".to_owned(),
                |f| f.message.clone(),
            );
            Spec002ApiError::unprocessable(why, fields)
        }
    }
}

/// Changes a step of the session that has not started: its output, its talking turns, what it
/// takes, its handoffs and the talk lines between its agents, in the flow as the session launched
/// it. The pure rules refuse a step that started (409) and a change that is not valid or would
/// leave a flow that does not compile (422: a cycle, ports that do not fit). The session is
/// written with a line on the turn saying what changed, then its driver is rebuilt so the pass
/// going on plans with the changed flow.
pub(super) async fn update_session_step(
    State(state): State<AppState>,
    AxumPath((id, step_raw)): AxumPath<(String, String)>,
    Json(req): Json<UpdateSessionStepRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let step_id = StepId::from(step_raw);
    ensure_no_secret(&req)
        .map_err(|e| Spec002ApiError::unprocessable("The step change holds a secret", vec![e]))?;
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        let read = session.updated_at_utc_ms;
        let edit = edit_session_step(&session, &step_id, &req).map_err(refused)?;
        let mut next = edit.session;
        let now = now_utc_ms();
        if let Some(turn) = next.turns.iter_mut().find(|t| t.id == edit.turn_id) {
            let text = format!("Changed before it ran: {}", edit.changed.join(", "));
            turn.activity.push(make_turn_activity_item(text, now));
        }
        next.updated_at_utc_ms = now;
        // The flow as launched is its own column: it is written with the session, or not at all.
        match store.db().update_session_and_snapshot(&next, read).await {
            Err(DaemonError::Conflict { .. }) => {}
            Ok(Some(saved)) => break saved,
            Ok(None) => {
                return Err(Spec002ApiError::not_found(format!(
                    "Session '{session_id}' not found"
                )));
            }
            Err(err) => return Err(err.into()),
        }
    };
    let runs = Arc::clone(&state.run_manager);
    (state.session_drivers)
        .rebuild(Arc::clone(&store), runs, session_id)
        .await;
    Ok(Json(with_stopped_by(&store, saved).await?))
}

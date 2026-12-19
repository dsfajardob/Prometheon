#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Held CLIs: list them, try one now, move a waiting invocation to another model.

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{EffortId, FallbackEntry, HarnessId, session_runtime::LimitHoldSummary};

use crate::{
    definitions::validate_cli_flag_safe_id,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
};

pub fn limits_router() -> Router<AppState> {
    Router::new()
        .route("/limits", get(list_limits))
        .route("/limits/{harness_id}/try-now", post(try_now))
        .route("/invocations/{id}/switch-model", post(switch_model))
}

async fn list_limits(State(state): State<AppState>) -> Json<Vec<LimitHoldSummary>> {
    Json(state.limit_holds.list().await)
}

fn known_harness(state: &AppState, id: &HarnessId) -> Result<(), DaemonError> {
    let found = state.harness_registry.get(id).map(drop);
    found.ok_or_else(|| DaemonError::NotFound(format!("harness '{id}' not found")))
}

async fn try_now(
    State(state): State<AppState>,
    AxumPath(harness_id): AxumPath<String>,
) -> Result<Json<Vec<LimitHoldSummary>>, Spec002ApiError> {
    let id = HarnessId::new(harness_id);
    known_harness(&state, &id)?;
    if state.emergency_stop.loose_clis().is_stopping() {
        let msg = "An emergency stop is under way; try again when it has finished.";
        return Err(Spec002ApiError::conflict(msg, Vec::new()));
    }
    state.limit_holds.try_now(&id).await;
    Ok(Json(state.limit_holds.list().await))
}

async fn switch_model(
    State(state): State<AppState>,
    AxumPath(invocation_id): AxumPath<String>,
    Json(entry): Json<FallbackEntry>,
) -> Result<StatusCode, DaemonError> {
    known_harness(&state, &entry.harness_id)?;
    let effort = entry.effort.as_ref().map_or("", EffortId::as_str);
    for (field, raw) in [("model", entry.model.as_str()), ("effort", effort)] {
        validate_cli_flag_safe_id(field, raw).map_err(DaemonError::Unprocessable)?;
    }
    if state.limit_holds.switch_model(&invocation_id, entry) {
        Ok(StatusCode::ACCEPTED)
    } else {
        let msg = format!("invocation '{invocation_id}' is not waiting for a held CLI");
        Err(DaemonError::NotFound(msg))
    }
}

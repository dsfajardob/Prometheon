#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET /api/limits` (held CLIs, read-only), `POST /api/limits/{harness_id}/try-now` and
//! `POST /api/invocations/{id}/switch-model` (moves a waiting invocation to another model).

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{FallbackEntry, HarnessId, session_runtime::LimitHoldSummary};

use crate::{definitions::validate_cli_flag_safe_id, error::DaemonError, routes::AppState};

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
    match state.harness_registry.get(id) {
        Some(_) => Ok(()),
        None => Err(DaemonError::NotFound(format!("harness '{id}' not found"))),
    }
}

async fn try_now(
    State(state): State<AppState>,
    AxumPath(harness_id): AxumPath<String>,
) -> Result<Json<Vec<LimitHoldSummary>>, DaemonError> {
    let id = HarnessId::new(harness_id);
    known_harness(&state, &id)?;
    state.limit_holds.try_now(&id).await;
    Ok(Json(state.limit_holds.list().await))
}

async fn switch_model(
    State(state): State<AppState>,
    AxumPath(invocation_id): AxumPath<String>,
    Json(entry): Json<FallbackEntry>,
) -> Result<StatusCode, DaemonError> {
    known_harness(&state, &entry.harness_id)?;
    let effort = entry.effort.as_ref().map(ToString::to_string);
    let ids = [("model", Some(entry.model.clone())), ("effort", effort)];
    for (field, raw) in ids {
        if let Some(raw) = raw {
            validate_cli_flag_safe_id(field, &raw).map_err(DaemonError::Unprocessable)?;
        }
    }
    if state.limit_holds.switch_model(&invocation_id, entry) {
        Ok(StatusCode::ACCEPTED)
    } else {
        let msg = format!("invocation '{invocation_id}' is not waiting for a held CLI");
        Err(DaemonError::NotFound(msg))
    }
}

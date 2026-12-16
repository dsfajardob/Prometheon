//! Trial runs: `POST /api/agents/{id}/test` and the routes that read a trial back.
//!
//! A trial is a one-agent run in a scratch Git repository inside the chosen workspace (hard
//! constraint 8; see `flow_contracts::trials`). The routes of this file are merged into the API
//! router by `routes::build_router`.

use axum::Router;

use crate::routes::AppState;

/// The sub-router of the trial routes (nested under `/api`).
pub fn trial_router() -> Router<AppState> {
    Router::new()
}

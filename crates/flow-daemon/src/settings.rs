//! The user's app settings: `GET` and `PUT /api/settings` over `{data_dir}/settings.json`.
//!
//! Configuration only (hard constraints 2 and 8). The routes of this file are merged into the
//! API router by `routes::build_router`.

use axum::Router;

use crate::routes::AppState;

/// The sub-router of the settings routes (nested under `/api`).
pub fn settings_router() -> Router<AppState> {
    Router::new()
}

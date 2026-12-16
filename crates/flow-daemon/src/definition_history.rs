//! Edit history and recovery of definitions (FTR-VERSIONS): earlier versions as files beside the
//! definition they belong to, a trash folder for deleted definitions, and the routes that read
//! and restore them. No table (hard constraint 8, decision D-060; see `flow_contracts::versions`).
//! The routes of this file are merged into the API router by `routes::build_router`.

use axum::Router;

use crate::routes::AppState;

/// The sub-router of the history and recovery routes (nested under `/api`).
pub fn history_router() -> Router<AppState> {
    Router::new()
}

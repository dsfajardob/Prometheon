//! An agent's picture: one image file beside its definition, never a blob store (hard
//! constraint 8). The routes of this file are merged into the API router by
//! `routes::build_router`.

use axum::Router;

use crate::routes::AppState;

/// The sub-router of the avatar routes (nested under `/api`).
pub fn avatar_router() -> Router<AppState> {
    Router::new()
}

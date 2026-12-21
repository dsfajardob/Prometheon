//! `GET /api/sessions/{id}/ws?since_seq=N`: delegates to [`crate::ws_routes::ws_session_events`]
//! so both `/api/sessions/{id}/ws` and `/ws/sessions/{id}` share replay, `follow`/`unfollow`, and
//! `1013` lag cutoff behavior.

use axum::{Router, routing::get};

use crate::{routes::AppState, ws_routes::ws_session_events};

pub fn session_ws_router() -> Router<AppState> {
    Router::new().route("/sessions/{id}/ws", get(ws_session_events))
}

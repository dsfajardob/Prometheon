#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET /api/conversations?session_id=&turn_id=&card_id=`: a session's talk-line conversations
//! and their messages, read-only from every known workspace store.

use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use flow_contracts::ConversationsResponse;
use serde::Deserialize;

use crate::{error::DaemonError, routes::AppState, workspace_stores::WorkspaceLookup};

pub fn conversations_router() -> Router<AppState> {
    Router::new().route("/conversations", get(list_conversations))
}

#[derive(Deserialize)]
struct ConversationQuery {
    session_id: String,
    turn_id: Option<String>,
    card_id: Option<String>,
}

async fn list_conversations(
    State(state): State<AppState>,
    Query(q): Query<ConversationQuery>,
) -> Result<Json<ConversationsResponse>, DaemonError> {
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    let mut out = ConversationsResponse::default();
    for entry in workspaces {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            let (turn, card) = (q.turn_id.as_deref(), q.card_id.as_deref());
            (store.db())
                .list_conversations(&q.session_id, turn, card, &mut out)
                .await?;
        }
    }
    Ok(Json(out))
}

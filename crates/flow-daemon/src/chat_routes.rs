#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Session chat (FTR-CHAT): `GET`/`POST /api/sessions/{id}/chats` list a session's threads and
//! open one more, `GET`/`POST /api/chats/{id}/messages` list a thread's messages and post one of
//! the user's. A `GET` opens the workspace store read-only, takes no lock and stores nothing: a
//! session's default thread is listed before it is stored and is stored with its first message.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::get,
};
use flow_contracts::{
    ChatId, ChatMessagesResponse, ChatRole, ChatThread, CreateChatThreadRequest,
    FieldValidationError, PostChatMessageRequest, PostChatMessageResponse, Session,
    SessionChatsResponse, SessionId,
};
use flow_engine::{
    ChatInputError, chat_limits, chat_mention_targets, default_chat_id, default_chat_thread,
    resolve_chat_route, session_of_default_chat, validate_chat_message_input,
};

use crate::{
    chat_db::{NewChatMessage, post_chat_message},
    error::Spec002ApiError,
    routes::AppState,
    sessions_routes::find_session_store_for_write,
    workspace_stores::{WorkspaceSearch, WorkspaceStore},
};

pub fn chat_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/chats", get(list_chats).post(create_chat))
        .route(
            "/chats/{id}/messages",
            get(list_messages).post(post_message),
        )
}

/// The store and session of the thread `chat_id`, searched read-only unless `for_write`: a
/// session's default thread is found by its session whether it is stored yet or not, any other
/// thread by its row.
async fn find_thread(
    state: &AppState,
    chat_id: &ChatId,
    for_write: bool,
) -> Result<WorkspaceSearch<(Arc<WorkspaceStore>, Session)>, Spec002ApiError> {
    let of_default = session_of_default_chat(chat_id);
    (state.workspaces)
        .search(&state.db, for_write, |entry, store| {
            let of_default = of_default.clone();
            async move {
                let session_id = match of_default {
                    Some(session_id) => session_id,
                    None => match store.db().chat_session_id(chat_id).await? {
                        Some(session_id) => session_id,
                        None => return Ok(None),
                    },
                };
                let project = Some((&entry.id, entry.name.as_str()));
                let session = store.db().get_session(&session_id, project).await?;
                Ok(session.map(|session| (store, session)))
            }
        })
        .await
}

/// A refused message: 400 naming the field at fault.
fn input_error(err: ChatInputError) -> Spec002ApiError {
    let message = err.to_string();
    let field = FieldValidationError {
        field: err.field().to_owned(),
        code: err.code().to_owned(),
        message: message.clone(),
    };
    Spec002ApiError::new(StatusCode::BAD_REQUEST, message, vec![field])
}

async fn list_chats(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionChatsResponse>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_thread(&state, &default_chat_id(&session_id), false)
        .await?
        .into_write_result(format!("Session '{session_id}' not found"))?;
    let mut chats = store.db().list_session_chats(&session_id).await?;
    if !chats.iter().any(|chat| chat.is_default) {
        chats.insert(
            0,
            default_chat_thread(&session_id, session.created_at_utc_ms),
        );
    }
    let flow = session.launch_snapshot.as_ref().map(|launch| &launch.flow);
    Ok(Json(SessionChatsResponse {
        chats,
        mention_targets: flow.map(chat_mention_targets).unwrap_or_default(),
        default_responder_agent_id: flow.and_then(|flow| flow.default_responder_agent_id.clone()),
        limits: chat_limits(),
    }))
}

async fn create_chat(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateChatThreadRequest>,
) -> Result<(StatusCode, Json<ChatThread>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, _) = find_session_store_for_write(&state, &session_id).await?;
    let thread = store
        .db()
        .create_session_chat(&session_id, req.title.as_deref())
        .await?;
    Ok((StatusCode::CREATED, Json(thread)))
}

async fn list_messages(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ChatMessagesResponse>, Spec002ApiError> {
    let chat_id = ChatId::new(id);
    let (store, _) = find_thread(&state, &chat_id, false)
        .await?
        .into_write_result(format!("Chat '{chat_id}' not found"))?;
    let messages = store.db().list_chat_messages(&chat_id).await?;
    Ok(Json(ChatMessagesResponse { messages }))
}

async fn post_message(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PostChatMessageRequest>,
) -> Result<Json<PostChatMessageResponse>, Spec002ApiError> {
    let files = req.attachments.as_deref().unwrap_or_default();
    validate_chat_message_input(&req.content, files.len()).map_err(input_error)?;
    let chat_id = ChatId::new(id);
    let session_id = match session_of_default_chat(&chat_id) {
        Some(session_id) => session_id,
        None => {
            let (_, session) = find_thread(&state, &chat_id, true)
                .await?
                .into_write_result(format!("Chat '{chat_id}' not found"))?;
            session.id
        }
    };
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let new = NewChatMessage::new(ChatRole::User, req.content);
    let message = post_chat_message(&store, &session, &chat_id, new).await?;

    let flow = session.launch_snapshot.as_ref().map(|launch| &launch.flow);
    let targets = flow.map(chat_mention_targets).unwrap_or_default();
    let responder = flow.and_then(|flow| flow.default_responder_agent_id.as_ref());
    let route = resolve_chat_route(&message.content, &targets, responder);
    Ok(Json(PostChatMessageResponse {
        message,
        route,
        dispatched: false,
    }))
}

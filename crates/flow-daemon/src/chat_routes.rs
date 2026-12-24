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
//!
//! A posted message is routed by the flow the session was launched with and the agents the
//! session switched on: a leading mention of no such agent gets a `System` note listing whom it
//! can mention, and asks nobody; any other message goes, once stored, to the registered
//! [`ChatDispatchHook`], if there is one, which has [`DISPATCH_TIMEOUT`] to take it.
//!
//! Text a person writes here is refused with a secret in it (422 `forbidden_secret` naming the
//! field), as everywhere else in a session, before any file is decoded or anything is stored.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    AgentId, CHAT_ATTACHMENT_MAX_BYTES, CHAT_MESSAGE_MAX_ATTACHMENTS, ChatDispatchHook,
    ChatDispatchRequest, ChatId, ChatMentionTarget, ChatMessagesResponse, ChatRole, ChatRoute,
    ChatThread, CreateChatThreadRequest, FieldValidationError, PostChatMessageRequest,
    PostChatMessageResponse, Session, SessionAttachment, SessionChatsResponse, SessionId,
};
use flow_engine::{
    ChatInputError, chat_limits,
    chat_rules::{has_control_characters, session_mention_targets, validate_chat_thread_title},
    default_chat_id, default_chat_thread, resolve_chat_route, session_of_default_chat,
    validate_chat_message_input,
};

use crate::{
    chat_db::{ChatFile, NewChatMessage, post_chat_message},
    definitions::ensure_no_secret,
    error::Spec002ApiError,
    routes::AppState,
    sessions_routes::{data_url_mime, decode_attachments, find_session_store_for_write},
    workspace_stores::{WorkspaceSearch, WorkspaceStore},
};

/// How long a dispatch hook may take to accept a message; past it nobody is said to answer.
/// A hook hands the work to a task of its own and returns.
const DISPATCH_TIMEOUT: Duration = Duration::from_secs(5);

/// The largest message body: every file base64-encoded, plus 1 MiB for the text and the rest.
const MESSAGE_BODY_LIMIT: usize = CHAT_MESSAGE_MAX_ATTACHMENTS as usize
    * (CHAT_ATTACHMENT_MAX_BYTES as usize / 3 * 4 + 128)
    + (1 << 20);

pub fn chat_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/chats", get(list_chats).post(create_chat))
        .route(
            "/chats/{id}/messages",
            get(list_messages)
                .merge(post(post_message).layer(DefaultBodyLimit::max(MESSAGE_BODY_LIMIT))),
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

/// Refuses `text` when it holds a secret: 422 `forbidden_secret` naming `field` and the kind of
/// secret found, never the text itself.
fn refuse_secret(field: &str, text: &str) -> Result<(), Spec002ApiError> {
    ensure_no_secret(&BTreeMap::from([(field, text)])).map_err(Spec002ApiError::from)
}

/// Whom the session's chat can address and who answers the rest: the agents the session
/// switched on and the flow's default responder, as launched. None without a launch.
fn session_routing(session: &Session) -> (Vec<ChatMentionTarget>, Option<AgentId>) {
    let Some(launch) = session.launch_snapshot.as_ref() else {
        return (Vec::new(), None);
    };
    let responder = launch.flow.default_responder_agent_id.clone();
    (session_mention_targets(launch), responder)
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
    let (mention_targets, default_responder_agent_id) = session_routing(&session);
    let responder = default_responder_agent_id.as_ref();
    let responder = crate::coordinator_runner::responder_of(&state, &session, responder).await;
    Ok(Json(SessionChatsResponse {
        chats,
        mention_targets,
        default_responder_agent_id,
        limits: chat_limits(),
        responder,
    }))
}

async fn create_chat(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateChatThreadRequest>,
) -> Result<(StatusCode, Json<ChatThread>), Spec002ApiError> {
    if let Some(title) = req.title.as_deref() {
        validate_chat_thread_title(title).map_err(input_error)?;
        refuse_secret("title", title)?;
    }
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

/// The message's files decoded and checked as a launch's are (a plain file name with no control
/// character but a line break or a tab, base64 of at most 10 MiB, which is
/// [`CHAT_ATTACHMENT_MAX_BYTES`]): else 400 naming the file at fault. Nothing is written.
fn decode_files(list: &[SessionAttachment]) -> Result<Vec<ChatFile>, Spec002ApiError> {
    if let Some(at) = list
        .iter()
        .position(|file| has_control_characters(&file.name))
    {
        let message = "A file name must not hold control characters".to_owned();
        let field = FieldValidationError {
            field: format!("attachments.{at}.name"),
            code: "control_characters".to_owned(),
            message: message.clone(),
        };
        return Err(Spec002ApiError::new(
            StatusCode::BAD_REQUEST,
            message,
            vec![field],
        ));
    }
    let decoded = decode_attachments(list).map_err(|Spec002ApiError(mut envelope)| {
        envelope.status = StatusCode::BAD_REQUEST.as_u16();
        Spec002ApiError(envelope)
    })?;
    let files = decoded.into_iter().map(|(file, bytes)| {
        let mime = data_url_mime(&file.path).unwrap_or("application/octet-stream");
        let (name, kind, mime) = (file.name, file.kind, mime.to_owned());
        ChatFile {
            name,
            kind,
            mime,
            bytes,
        }
    });
    Ok(files.collect())
}

/// The `System` note on a message whose leading mention names no agent of the session's flow.
fn unknown_mention_note(available_names: &[String]) -> String {
    if available_names.is_empty() {
        return "Nobody was asked: this session has no agent to mention.".to_owned();
    }
    format!(
        "Nobody was asked: no agent of this session has that name. You can mention {}.",
        available_names.join(", ")
    )
}

/// Hands a stored message to `hook`: whether someone will answer it. With no hook registered,
/// when the hook fails (logged) or takes longer than [`DISPATCH_TIMEOUT`], nobody does; the
/// message stays stored either way.
async fn dispatch(hook: Option<&Arc<dyn ChatDispatchHook>>, request: ChatDispatchRequest) -> bool {
    let Some(hook) = hook else {
        return false;
    };
    let chat_id = request.message.chat_id.clone();
    match tokio::time::timeout(DISPATCH_TIMEOUT, hook.dispatch(request)).await {
        Ok(Ok(dispatched)) => dispatched,
        Ok(Err(err)) => {
            tracing::warn!(%chat_id, error = %err, "chat dispatch failed; nobody answers");
            false
        }
        Err(_) => {
            tracing::warn!(%chat_id, "chat dispatch took too long; nobody answers");
            false
        }
    }
}

async fn post_message(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PostChatMessageRequest>,
) -> Result<Json<PostChatMessageResponse>, Spec002ApiError> {
    let attachments = req.attachments.as_deref().unwrap_or_default();
    validate_chat_message_input(&req.content, attachments.len()).map_err(input_error)?;
    refuse_secret("content", &req.content)?;
    let files = decode_files(attachments)?;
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
    let new = NewChatMessage {
        files,
        ..NewChatMessage::new(ChatRole::User, req.content)
    };
    let message = post_chat_message(&store, &session, &chat_id, new).await?;

    let (targets, responder) = session_routing(&session);
    let route = resolve_chat_route(&message.content, &targets, responder.as_ref());
    let dispatched = match &route {
        ChatRoute::UnknownMention { available_names } => {
            let note = NewChatMessage {
                in_reply_to: Some(message.id.clone()),
                ..NewChatMessage::new(ChatRole::System, unknown_mention_note(available_names))
            };
            post_chat_message(&store, &session, &chat_id, note).await?;
            false
        }
        ChatRoute::DirectConsult { .. } | ChatRoute::DefaultResponder { .. } => {
            let request = ChatDispatchRequest {
                session_id: session.id.clone(),
                message: message.clone(),
                route: route.clone(),
                active_card_id: req.active_card_id,
            };
            dispatch(state.chat_dispatch_hook().as_ref(), request).await
        }
    };
    Ok(Json(PostChatMessageResponse {
        message,
        route,
        dispatched,
    }))
}

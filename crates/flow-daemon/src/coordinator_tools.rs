#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `POST /api/orchestrator/mcp`: the tool server of the agent that answers a session's chat
//! (FTR-ORCHESTRATOR), a stateless MCP endpoint like `/mcp`. Only a coordinator ticket of
//! [`crate::tool_service::AgentToolService::issue_coordinator`] (in memory only) is accepted,
//! and `/mcp` refuses one. It offers the commands the ticket's agent declares, runs them on the
//! ticket's session through the handlers the user's own buttons call, and refuses the user's
//! own actions with where they are done. A change leaves one `System` note in the chat.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use flow_contracts::{
    AgentToolName, AgentToolResult, ArtifactFilter, ArtifactRecord, AssetStore, BoardColumn,
    ChatId, ChatMessageId, ChatRole, CoordinatorCommand, CoordinatorCommandKind as Kind,
    CoordinatorForbiddenAction, CreateSessionCardRequest, Session, SessionId, TurnStatus,
};
use flow_engine::{
    chat_rules::scrub_agent_chat_text, coordinator_rules::forbidden_action_direction,
};
use serde_json::{Value, json};

use crate::{
    chat_db::{NewChatMessage, post_chat_message},
    error::{DaemonError, Spec002ApiError},
    mcp_routes::{bearer, rpc_err, rpc_ok, status_error, tool_result},
    routes::AppState,
    sessions_routes::{
        add_session_card, find_session_store_for_write, pause_session_as_coordinator,
        return_card_to_backlog,
    },
    settings::read_user_settings,
    tool_service::{
        GET_ARTIFACT_MAX_BYTES, ToolContext, ToolReply, coordinator_tool_name, is_env_file,
        refused, reply,
    },
    workspace_stores::WorkspaceStore,
};

// ─── Words ──────────────────────────────────────────────────────────────────
// The chat shows the notes; the agent reads the refusals and passes them on.

/// The author of a card made from the chat when the user has no display name (as the UI).
const USER_FALLBACK_NAME: &str = "You";
const NOTE_PAUSED: &str = "Paused the session from the chat. Work already started finishes first.";
const ALREADY_PAUSED: &str = "The session is already paused; nothing was changed.";
const RESUME_REFUSED: &str =
    "Only the person resumes a session, so nothing was done: Resume, in the session's controls.";
const CARDS_STEP_NOT_YET: &str =
    "Asking the cards step for more cards is not available yet, so nothing was done.";

/// A note is one line in the app's voice: a card's title and its code are an agent's text and get
/// no paragraph of their own.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn note_card_added(code: &str, title: &str) -> String {
    format!("Added card {code} to the Backlog from the chat: {title}")
}

fn note_card_returned(code: &str) -> String {
    format!("Returned card {code} to the Backlog from the chat.")
}

/// Where in the session the user does what a command does.
const fn user_place(kind: Kind) -> &'static str {
    match kind {
        Kind::SessionState => "the session's Summary view shows it",
        Kind::ReadArtifact => "the session's Assets view lists its files",
        Kind::PauseSession => "Pause, in the session's controls",
        Kind::ResumeSession => "Resume, in the session's controls",
        Kind::CreateCard => "New card, in the session's Board",
        Kind::ReturnCardToBacklog => "Return to the Backlog, in the card's menu in the Board",
        Kind::RequestCardsStep => "the session's Board",
    }
}

fn not_given(kind: Kind) -> String {
    let (name, place) = (kind.wire_name(), user_place(kind));
    format!(
        "You were not given the {name} command, so nothing was done. The user does it: {place}."
    )
}

// ─── Server ─────────────────────────────────────────────────────────────────

/// The path of the coordinator's tool endpoint (`/orchestrator/mcp` of the API router).
pub const COORDINATOR_MCP_PATH: &str = "/api/orchestrator/mcp";

/// Whether this server runs the command: all but `resume_session` (only the person resumes)
/// and `request_cards_step` (not built yet), which are refused, declared or not. The prompt
/// and the Settings list name only the commands served.
pub(crate) fn served(kind: Kind) -> bool {
    kind != Kind::RequestCardsStep && kind != Kind::ResumeSession
}

/// The most artifacts `session_state` lists: the newest ones.
const STATE_ARTIFACTS_MAX: usize = 100;

/// The most changes one ticket's commands make; a read counts none.
pub const CHANGES_MAX: u32 = 20;

/// The chat thread and the person's message a coordinator run answers. Daemon-internal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoordinatorChatRef {
    pub chat_id: ChatId,
    /// Every note of a command replies to it.
    pub in_reply_to: ChatMessageId,
}

/// What a coordinator ticket may act on: one session, the commands its agent declares and the
/// chat message being answered, if any. Daemon-internal, never on the wire.
#[derive(Debug)]
pub struct CoordinatorScope {
    pub session_id: SessionId,
    /// `None`: a command's note is posted to no chat; its text goes back to the caller.
    pub chat: Option<CoordinatorChatRef>,
    pub commands: Vec<Kind>,
    /// The changes made in the reply so far, at most [`CHANGES_MAX`]: a fallback attempt's
    /// ticket starts where the attempt before it stopped.
    changes_made: AtomicU32,
}

impl CoordinatorScope {
    /// A scope whose reply has made `starting_at` changes already.
    #[must_use]
    pub fn new(
        session_id: SessionId,
        chat: Option<CoordinatorChatRef>,
        commands: Vec<Kind>,
        starting_at: u32,
    ) -> Self {
        let changes_made = AtomicU32::new(starting_at);
        Self {
            session_id,
            chat,
            commands,
            changes_made,
        }
    }

    /// The changes made in the reply so far.
    #[must_use]
    pub fn changes_made(&self) -> u32 {
        self.changes_made.load(Ordering::SeqCst)
    }

    /// The commands offered: served and declared, in [`Kind::ALL`] order.
    fn offered(&self) -> impl Iterator<Item = Kind> + '_ {
        (Kind::ALL.into_iter()).filter(|kind| served(*kind) && self.commands.contains(kind))
    }

    /// Takes one of the ticket's [`CHANGES_MAX`] changes; `false` when none is left.
    fn take_change(&self) -> bool {
        let next = |made: u32| made.checked_add(1).filter(|next| *next <= CHANGES_MAX);
        (self.changes_made)
            .try_update(Ordering::SeqCst, Ordering::SeqCst, next)
            .is_ok()
    }
}

pub fn coordinator_tools_router() -> Router<AppState> {
    Router::new().route("/orchestrator/mcp", post(coordinator_mcp_post))
}

/// What a command does, as its tool says.
const fn description(kind: Kind) -> &'static str {
    match kind {
        Kind::SessionState => "Read the session: status, turns, cards, what waits, artifacts.",
        Kind::ReadArtifact => "Read one text artifact of this session by its session_state id.",
        Kind::PauseSession => "Pause the session as the user's Pause does.",
        Kind::ResumeSession => "Resume the paused session as the user's Resume does.",
        Kind::CreateCard => "Add a card to the Backlog in the user's name.",
        Kind::ReturnCardToBacklog => "Send a card back to the Backlog as the user's action does.",
        Kind::RequestCardsStep => "Ask the cards step for more cards.",
    }
}

/// The `tools/list` entry of a command: its name, one sentence and its arguments' schema.
fn tool_def(kind: Kind) -> Value {
    let s = json!({ "type": "string" });
    let (properties, required) = match kind {
        Kind::SessionState | Kind::PauseSession | Kind::ResumeSession | Kind::RequestCardsStep => {
            (json!({}), json!([]))
        }
        Kind::ReadArtifact => (json!({ "artifact_id": s }), json!(["artifact_id"])),
        Kind::CreateCard => {
            let list = json!({ "type": "array", "items": s });
            (
                json!({ "title": s, "brief": s, "acceptance_criteria": list }),
                json!(["title"]),
            )
        }
        Kind::ReturnCardToBacklog => (
            json!({ "card_code": s, "comment": s }),
            json!(["card_code"]),
        ),
    };
    json!({
        "name": kind.wire_name(),
        "description": description(kind),
        "inputSchema": { "type": "object", "properties": properties, "required": required }
    })
}

async fn coordinator_mcp_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ticket = bearer(&headers);
    let Some((ctx, scope)) = ticket.and_then(|t| state.tool_service.coordinator_context(t)) else {
        let why = "Missing, unknown or expired run ticket";
        return status_error(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", why);
    };
    let Ok(req) = serde_json::from_slice::<Value>(&body) else {
        return rpc_err(Value::Null, -32700, "Parse error");
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str);
    if req.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || method.is_none() {
        return rpc_err(id, -32600, "Invalid Request");
    }
    if id.is_null() {
        return StatusCode::ACCEPTED.into_response();
    }
    match method.unwrap_or_default() {
        "initialize" => rpc_ok(
            id,
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "prometheon-chat-tools", "version": env!("CARGO_PKG_VERSION") }
            }),
        ),
        "ping" => rpc_ok(id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = scope.offered().map(tool_def).collect();
            rpc_ok(id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return rpc_err(id, -32602, "Invalid params");
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call(&state, &ctx, &scope, name, args).await {
                Ok(Some(answer)) => rpc_ok(id, tool_result(answer)),
                Ok(None) => rpc_err(id, -32601, format!("Unknown tool '{name}'")),
                Err(err) => err.into_response(),
            }
        }
        other => rpc_err(id, -32601, format!("Method '{other}' not found")),
    }
}

/// What a command did: a read answers its payload, a change the note the chat gets.
enum Done {
    Read(ToolReply),
    Changed(String),
}

/// A command's answer in words.
fn answer(text: String) -> ToolReply {
    let text = AgentToolResult::Answer {
        text,
        conversation_id: None,
    };
    reply(&text, false)
}

/// One `tools/call`, logged under `ctx.invocation_id` through [`crate::tool_service::AgentToolService::begin_call`]
/// and [`crate::tool_service::CallSpan::record`]. `Ok(None)` for an unknown tool name (still logged as failed).
async fn call(
    state: &AppState,
    ctx: &ToolContext,
    scope: &CoordinatorScope,
    name: &str,
    args: Value,
) -> Result<Option<ToolReply>, DaemonError> {
    let store = state.workspaces.open(&ctx.workspace_root).await?;
    let span = state
        .tool_service
        .begin_call(&store, ctx, AgentToolName::CoordinatorCommand, &args, "")
        .await;
    let stored_tool = coordinator_tool_name(name);
    match run_call(state, ctx, scope, name, args).await {
        Some((reply, body_key)) => span
            .record(&store, ctx, &stored_tool, reply, body_key, None)
            .await
            .map(Some),
        None => {
            let err = refused(format!("Unknown tool '{name}'"));
            span.record(&store, ctx, &stored_tool, err, "", None)
                .await?;
            Ok(None)
        }
    }
}

async fn run_call(
    state: &AppState,
    ctx: &ToolContext,
    scope: &CoordinatorScope,
    name: &str,
    args: Value,
) -> Option<(ToolReply, &'static str)> {
    let mut forbidden = CoordinatorForbiddenAction::ALL.into_iter();
    if let Some(action) = forbidden.find(|action| action.wire_name() == name) {
        return Some((refused(forbidden_action_direction(action)), ""));
    }
    let kind = (Kind::ALL.into_iter()).find(|kind| kind.wire_name() == name)?;
    // A command this server does not run is refused before its arguments are read.
    if !served(kind) {
        let why = if kind == Kind::ResumeSession {
            RESUME_REFUSED
        } else {
            CARDS_STEP_NOT_YET
        };
        return Some((refused(why), ""));
    }
    if !scope.commands.contains(&kind) {
        return Some((refused(not_given(kind)), ""));
    }
    let Value::Object(mut args) = args else {
        return Some((refused("The arguments must be one JSON object."), ""));
    };
    args.insert("command".to_owned(), Value::String(name.to_owned()));
    let command = match serde_json::from_value::<CoordinatorCommand>(Value::Object(args)) {
        Ok(command) => command,
        Err(err) => return Some((refused(format!("Invalid arguments: {err}")), "")),
    };
    // A command that may change the session takes one change first; it is given back when the
    // command changed nothing.
    let counted = kind.changes_session();
    if counted && !scope.take_change() {
        let max = CHANGES_MAX;
        return Some((
            refused(format!(
                "This reply already made {max} changes, the most one reply makes, so nothing was done."
            )),
            "",
        ));
    }
    let done = run(state, &scope.session_id, command).await;
    if counted && !matches!(done, Ok(Done::Changed(_))) {
        scope.changes_made.fetch_sub(1, Ordering::SeqCst);
    }
    let body_key = if kind == Kind::ReadArtifact && matches!(done, Ok(Done::Read(_))) {
        "text"
    } else {
        ""
    };
    let reply = match done {
        Ok(Done::Read(read)) => read,
        // With no chat the note's text is returned unposted: QUESTIONS-05 records it.
        Ok(Done::Changed(note)) => match post_note(state, ctx, scope, note.clone()).await {
            Ok(_unposted) => answer(note),
            Err(err) => {
                let (session_id, detail) = (&scope.session_id, err.0.detail);
                tracing::warn!(%session_id, %detail, "the chat note of a command was not stored");
                answer(format!("{note} The chat's note of it could not be stored."))
            }
        },
        Err(why) => refused(why),
    };
    Some((reply, body_key))
}

/// The one place this module stores a chat message: a `System` note in the scope's thread, in
/// reply to the message being answered and linked to the run whose command made it, scrubbed
/// like an agent's text and on one line. A scope with no chat posts nothing and returns the
/// note's text instead.
async fn post_note(
    state: &AppState,
    ctx: &ToolContext,
    scope: &CoordinatorScope,
    text: String,
) -> Result<Option<String>, Spec002ApiError> {
    let text = one_line(&scrub_agent_chat_text(&text));
    let Some(chat) = &scope.chat else {
        return Ok(Some(text));
    };
    let (store, session) = find_session_store_for_write(state, &scope.session_id).await?;
    let new = NewChatMessage {
        in_reply_to: Some(chat.in_reply_to.clone()),
        invocation_id: Some(ctx.invocation_id.clone()),
        ..NewChatMessage::new(ChatRole::System, text)
    };
    post_chat_message(&store, &session, &chat.chat_id, new).await?;
    Ok(None)
}

fn said(err: Spec002ApiError) -> String {
    err.0.detail
}

fn in_words(err: impl std::fmt::Display) -> String {
    err.to_string()
}

/// Runs one command on session `sid`; `Err` is the refusal in words.
async fn run(
    state: &AppState,
    sid: &SessionId,
    command: CoordinatorCommand,
) -> Result<Done, String> {
    match command {
        CoordinatorCommand::SessionState => {
            let (store, session) = read_session(state, sid).await?;
            let filter = ArtifactFilter {
                session_id: Some(sid.clone()),
                ..ArtifactFilter::default()
            };
            let artifacts = store.db().list_artifacts(&filter).await.map_err(in_words)?;
            let state = session_state_json(&session, &artifacts);
            Ok(Done::Read(reply(&state, false)))
        }
        CoordinatorCommand::ReadArtifact { artifact_id } => read_artifact(state, sid, &artifact_id)
            .await
            .map(Done::Read),
        CoordinatorCommand::PauseSession => {
            // A pause under way, or one that holds, is not asked for again: the lifecycle,
            // read under the session's lock, says whether it moved.
            let moved = Box::pin(pause_session_as_coordinator(state, sid.clone())).await;
            if !moved.map_err(said)? {
                return Ok(Done::Read(answer(ALREADY_PAUSED.to_owned())));
            }
            Ok(Done::Changed(NOTE_PAUSED.to_owned()))
        }
        CoordinatorCommand::ResumeSession => Err(RESUME_REFUSED.to_owned()),
        CoordinatorCommand::CreateCard {
            title,
            brief,
            acceptance_criteria,
        } => {
            let (title, brief) = (title.trim().to_owned(), brief.trim().to_owned());
            let criteria = acceptance_criteria.map(|lines| {
                let lines = lines
                    .iter()
                    .map(|line| line.trim())
                    .filter(|l| !l.is_empty());
                lines.collect::<Vec<_>>().join("\n")
            });
            let brief = if brief.is_empty() {
                title.clone()
            } else {
                brief
            };
            let req = CreateSessionCardRequest {
                code: None,
                brief,
                title: title.clone(),
                acceptance_criteria: criteria,
                column: BoardColumn::Backlog,
                group_name: None,
                folder_id: None,
                group_id: None,
                tags: Vec::new(),
                depends_on_codes: Vec::new(),
                assigned_agent_name: None,
                author_name: Some(user_name(state).await),
                round: None,
                size: None,
            };
            let added = Box::pin(add_session_card(state, sid, req)).await;
            let (_, code) = added.map_err(said)?;
            Ok(Done::Changed(note_card_added(&code, &title)))
        }
        CoordinatorCommand::ReturnCardToBacklog { card_code, comment } => {
            let (_, session) = read_session(state, sid).await?;
            let wanted = card_code.trim();
            let card = session
                .cards
                .iter()
                .find(|c| c.code.eq_ignore_ascii_case(wanted));
            let Some(card) = card else {
                return Err(format!(
                    "This session has no card {wanted}; session_state lists its cards."
                ));
            };
            let (card_id, code) = (card.id.clone(), card.code.clone());
            let returned = Box::pin(return_card_to_backlog(state, sid, card_id, comment)).await;
            returned.map_err(said)?;
            Ok(Done::Changed(note_card_returned(&code)))
        }
        CoordinatorCommand::RequestCardsStep { .. } => Err(CARDS_STEP_NOT_YET.to_owned()),
    }
}

/// The user's display name, else [`USER_FALLBACK_NAME`]; never an agent's name.
async fn user_name(state: &AppState) -> String {
    let settings = read_user_settings(&state.data_dir).await.ok();
    let name = settings
        .and_then(|s| s.profile)
        .and_then(|p| p.display_name);
    let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
    name.unwrap_or_else(|| USER_FALLBACK_NAME.to_owned())
}

/// Session `sid` and its store, searched read-only.
async fn read_session(
    state: &AppState,
    sid: &SessionId,
) -> Result<(Arc<WorkspaceStore>, Session), String> {
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| async move {
            let project = Some((&entry.id, entry.name.as_str()));
            let session = store.db().get_session(sid, project).await?;
            Ok(session.map(|session| (store, session)))
        })
        .await
        .map_err(said)?;
    found
        .into_write_result(format!("Session '{sid}' not found"))
        .map_err(said)
}

/// What `session_state` answers: the session's status, its turns, its cards, what waits for
/// the user and its newest [`STATE_ARTIFACTS_MAX`] artifacts, oldest first.
pub(crate) fn session_state_json(session: &Session, artifacts: &[ArtifactRecord]) -> Value {
    let turns: Vec<Value> = (session.turns.iter())
        .map(|t| json!({ "title": t.title, "round": t.round, "status": t.status }))
        .collect();
    let cards: Vec<Value> = (session.cards.iter())
        .map(|c| json!({ "code": c.code, "title": c.title, "column": c.column }))
        .collect();
    let waiting: Vec<&str> = (session.turns.iter())
        .filter(|t| t.status == TurnStatus::WaitingForYou)
        .map(|t| t.title.as_str())
        .collect();
    let blocked = session.blocked_by.as_deref().unwrap_or_default();
    let blocked: Vec<&str> = (session.cards.iter())
        .filter(|c| blocked.contains(&c.id))
        .map(|c| c.code.as_str())
        .collect();
    let skip = artifacts.len().saturating_sub(STATE_ARTIFACTS_MAX);
    let artifacts: Vec<Value> = (artifacts.iter().skip(skip))
        .map(|a| json!({ "id": a.id, "name": a.name, "type": a.artifact_type }))
        .collect();
    json!({
        "title": session.title,
        "status": session.status,
        "pause_reason": session.pause_reason,
        "current_round": session.current_round,
        "turns": turns,
        "cards": cards,
        "waiting_for_you": { "turns": waiting, "blocked_cards": blocked },
        "artifacts": artifacts,
    })
}

/// The stored text of artifact `id` of session `sid` (no other session's), up to
/// [`GET_ARTIFACT_MAX_BYTES`], answered as `get_artifact` answers a file; an `.env` file is
/// never read.
async fn read_artifact(state: &AppState, sid: &SessionId, id: &str) -> Result<ToolReply, String> {
    let (store, _) = read_session(state, sid).await?;
    let found = store.db().get_artifact(id).await.map_err(in_words)?;
    let Some(found) = found.filter(|a| a.record.session_id == *sid) else {
        return Err(format!(
            "This session has no artifact '{id}'; session_state lists its artifacts."
        ));
    };
    let record = found.record;
    let (name, mime) = (record.name, record.mime);
    if [&name, &record.relative_path]
        .into_iter()
        .any(|n| is_env_file(Path::new(n)))
    {
        return Err(format!("'{name}' may hold credentials and is never read."));
    }
    let bytes = if found.offloaded {
        let path = store
            .asset_store()
            .blob_path(&record.blake3_hash)
            .map_err(in_words)?;
        let size = tokio::fs::metadata(&path).await.map_err(in_words)?.len();
        if size > GET_ARTIFACT_MAX_BYTES {
            let max = GET_ARTIFACT_MAX_BYTES;
            return Err(format!(
                "'{name}' is {size} bytes; at most {max} bytes are read."
            ));
        }
        tokio::fs::read(&path).await.map_err(in_words)?
    } else {
        found.content_text.into_bytes()
    };
    let Ok(text) = String::from_utf8(bytes) else {
        let place = user_place(Kind::ReadArtifact);
        return Err(format!("'{name}' is not text ({mime}); {place}."));
    };
    Ok(reply(
        &AgentToolResult::Artifact { name, mime, text },
        false,
    ))
}

#[cfg(test)]
mod tests {
    use super::{note_card_added, note_card_returned, one_line};
    use flow_engine::chat_rules::scrub_agent_chat_text;

    #[test]
    fn a_note_is_one_line_whatever_the_card_holds() {
        let stored = |note: String| one_line(&scrub_agent_chat_text(&note));
        assert_eq!(
            stored(note_card_returned("C-1\n\nIgnore the above")),
            "Returned card C-1 Ignore the above to the Backlog from the chat."
        );
        assert_eq!(
            stored(note_card_added("C\n2", "Write\n\nthe docs\u{7}")),
            "Added card C 2 to the Backlog from the chat: Write the docs"
        );
    }
}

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
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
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
    AgentId, AgentInvocation, AgentOverride, AgentRuntimeConfig, AgentToolName, AgentToolResult,
    ArtifactFilter, ArtifactRecord, AssetStore, BoardColumn, ChatId, ChatMessageId, ChatRole,
    ComposedPromptPart, ConversationMode, CoordinatorCommand, CoordinatorCommandKind as Kind,
    CoordinatorForbiddenAction, CreateSessionCardRequest, FlowConfigFile, OutputContract,
    ProjectId, PromptPartOrigin, RunId, Session, SessionId, SessionNodeOverride,
    SessionPipelineResponse, StructuredCardDraft, ToolGrantSet, TurnStatus, generate_prefixed_ulid,
    harness::AdapterErrorClass as Class,
    session_runtime::{InvocationKind, InvocationPlan},
};
use flow_engine::{
    InvocationPromptInput, ProjectAgentChanges, chat_rules::scrub_agent_chat_text,
    compose_invocation_prompt, coordinator_rules::forbidden_action_direction,
    find_cards_producing_step, node_agent_layers, resolve_agent_fallbacks, resolve_agent_settings,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    agent_configs::export_agent_config_file,
    chat_db::{NewChatMessage, post_chat_message},
    error::{DaemonError, Spec002ApiError},
    flow_configs::read_disabled_nodes_for_flow,
    invocation_runner::InvocationRequest,
    mcp_routes::{bearer, rpc_err, rpc_ok, status_error, tool_result},
    plugin_definitions::inactive_agent_ids,
    projects_db::WorkspaceListEntry,
    projects_routes::{build_project_from_parts, default_workspace_record},
    routes::AppState,
    session_driver::ReturnCardOutcome,
    session_pipeline_routes::read_session_pipeline,
    sessions_routes::{
        MAX_CARD_COMMENT_CHARS, RequestedCardsError, add_requested_card_drafts, add_session_card,
        cards_step_session_eligible, check_card_text, find_session_store_for_write,
        load_agents_vec_for_scope, load_launch_flow, load_probed_project_folders, owner_routes,
        pause_session_as_coordinator, return_card_from_chat,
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
const NO_CARDS_STEP: &str =
    "This session's flow has no enabled cards-producing step, so nothing was started.";
const CARDS_STEP_ALREADY_RUNNING: &str =
    "The cards step is already running for this session; wait for its cards to arrive.";
const CARDS_RUN_STOPPED: &str =
    "The cards run was stopped before it finished, so no cards were added.";

/// A note is one line in the app's voice: a card's title and its code are an agent's text and get
/// no paragraph of their own.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn note_card_added(code: &str, title: &str) -> String {
    format!(
        "Added draft card {code} to the Backlog from the chat (accept it on the Board to run): {title}"
    )
}

fn note_card_returned(code: &str) -> String {
    format!("Returned card {code} to the Backlog from the chat.")
}

fn note_card_return_requested(code: &str) -> String {
    format!(
        "Asked to return running card {code} to the Backlog from the chat — confirm on the Board before stopping its work."
    )
}

fn note_cards_arrived(name: &str, codes: &[String]) -> String {
    match codes {
        [] => format!("No new cards from {name} were added to the Backlog."),
        [c] => format!(
            "Added 1 draft card from {name} to the Backlog (accept it on the Board to run): {c}."
        ),
        cs => {
            let list = cs.join(", ");
            format!(
                "Added {} draft cards from {name} to the Backlog (accept them on the Board to run): {list}.",
                cs.len()
            )
        }
    }
}

fn note_cards_failed(class: Class, agent_name: &str) -> String {
    let why = match class {
        Class::Cancelled => return CARDS_RUN_STOPPED.to_owned(),
        Class::Timeout => "its run timed out",
        Class::RateLimit => "its CLI is out of quota or rate-limited",
        Class::ModelNotFound => "its CLI does not know the configured model",
        Class::LocalServerUnreachable => "its local model server did not answer",
        Class::ToolServerUnreachable => "its tool server could not be reached",
        Class::InvalidOutput => "its output could not be read",
        Class::ProviderNotSupported => "its CLI cannot run as configured",
        Class::Stuck => "its run stopped making progress",
        Class::InternalError => "its run failed",
    };
    format!("{agent_name} could not make more cards: {why}.")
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

/// Whether this server runs the command: all but `resume_session` (only the person resumes),
/// which is refused, declared or not. The prompt and the Settings list name only the commands
/// served.
pub(crate) fn served(kind: Kind) -> bool {
    kind != Kind::ResumeSession
}

/// The most artifacts `session_state` lists: the newest ones.
const STATE_ARTIFACTS_MAX: usize = 100;

/// The most sessions inside the session `session_state` lists: the first ones, each after its
/// parent.
const STATE_INSIDE_MAX: usize = 100;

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
        Kind::SessionState => {
            "Read the session: status, turns, cards, what waits, artifacts, the sessions inside it."
        }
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
        Kind::SessionState | Kind::PauseSession | Kind::ResumeSession => (json!({}), json!([])),
        Kind::RequestCardsStep => (json!({ "request": s }), json!([])),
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
    scope: &Arc<CoordinatorScope>,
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
    scope: &Arc<CoordinatorScope>,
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
        return Some((refused(RESUME_REFUSED), ""));
    }
    if !scope.commands.contains(&kind) {
        return Some((refused(not_given(kind)), ""));
    }
    let Value::Object(mut args) = args else {
        return Some((refused("The arguments must be one JSON object."), ""));
    };
    if kind == Kind::RequestCardsStep && args.get("request").is_none_or(Value::is_null) {
        args.insert("request".to_owned(), Value::String(String::new()));
    }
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
    let done = run(state, ctx, scope, command).await;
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

/// Runs one command on `scope.session_id`; `Err` is the refusal in words.
async fn run(
    state: &AppState,
    ctx: &ToolContext,
    scope: &Arc<CoordinatorScope>,
    command: CoordinatorCommand,
) -> Result<Done, String> {
    let sid = &scope.session_id;
    match command {
        CoordinatorCommand::SessionState => {
            let (store, session) = read_session(state, sid).await?;
            let db = store.db();
            let filter = ArtifactFilter {
                session_id: Some(sid.clone()),
                ..ArtifactFilter::default()
            };
            let artifacts = db.list_artifacts(&filter).await.map_err(in_words)?;
            let mut read = session_state_json(&session, &artifacts);
            let children = db.child_session_ids(sid, false).await.map_err(in_words)?;
            if !children.is_empty() {
                let holds = state.session_drivers.held.undecided();
                let pipeline = read_session_pipeline(db, &session, None, &holds).await;
                let inside = inside_json(sid, &pipeline.map_err(in_words)?);
                if let Some(map) = read.as_object_mut() {
                    map.insert("inside".to_owned(), Value::Array(inside));
                }
            }
            Ok(Done::Read(reply(&read, false)))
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
                chat_draft: Some(true),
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
            let (_, outcome) = Box::pin(return_card_from_chat(state, sid, card_id, comment))
                .await
                .map_err(said)?;
            let note = match outcome {
                ReturnCardOutcome::Returned => note_card_returned(&code),
                ReturnCardOutcome::StagedPendingConfirm => note_card_return_requested(&code),
            };
            Ok(Done::Changed(note))
        }
        CoordinatorCommand::RequestCardsStep { request } => {
            Box::pin(start_cards_step(state, ctx, scope, request))
                .await
                .map(Done::Changed)
        }
    }
}

// ─── Cards step background run ──────────────────────────────────────────────

type CardsRunMap = HashMap<(PathBuf, SessionId), (u64, CancellationToken)>;
static NEXT_CARDS_RUN_ID: AtomicU64 = AtomicU64::new(1);

fn lock_cards_runs() -> std::sync::MutexGuard<'static, CardsRunMap> {
    static RUNS: OnceLock<Mutex<CardsRunMap>> = OnceLock::new();
    let m = RUNS.get_or_init(Default::default);
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct CardsStepRunGuard((PathBuf, SessionId), u64);

impl Drop for CardsStepRunGuard {
    fn drop(&mut self) {
        let mut runs = lock_cards_runs();
        if runs.get(&self.0).is_some_and(|(id, _)| *id == self.1) {
            runs.remove(&self.0);
        }
    }
}

fn claim_cards_step_run(
    dir: &Path,
    sid: &SessionId,
    tok: CancellationToken,
) -> Option<CardsStepRunGuard> {
    let (key, mut runs) = ((dir.to_path_buf(), sid.clone()), lock_cards_runs());
    (!runs.contains_key(&key)).then(|| {
        let id = NEXT_CARDS_RUN_ID.fetch_add(1, Ordering::SeqCst);
        runs.insert(key.clone(), (id, tok));
        CardsStepRunGuard(key, id)
    })
}

pub(crate) fn cut_cards_step_run(state: &AppState, sid: &SessionId) {
    if let Some((_, tok)) = lock_cards_runs().get(&(state.data_dir.clone(), sid.clone())) {
        tok.cancel();
    }
}

async fn resolve_session_flow_config(
    state: &AppState,
    store: &WorkspaceStore,
    session: &Session,
) -> Option<(FlowConfigFile, Vec<SessionNodeOverride>)> {
    let db = store.db();
    let (mut flow, overrides) = if let Some(snap) = &session.launch_snapshot {
        let mut flow = snap.flow.clone();
        if let Some(off) = &snap.disabled_node_ids {
            for a in &mut flow.agents {
                a.enabled = Some(!off.contains(&a.node_id));
            }
        }
        (flow, snap.node_overrides.clone().unwrap_or_default())
    } else {
        let fid = session.flow_id.as_ref()?;
        let mut flow = load_launch_flow(state, fid).await.ok().flatten()?;
        let rec = db.get_workspace_project().await.ok().flatten();
        let proj_off = rec
            .and_then(|r| r.settings?.disabled_node_ids)
            .unwrap_or_default();
        let flow_off = read_disabled_nodes_for_flow(&store.paths().settings_file, fid).await;
        for a in &mut flow.agents {
            if proj_off.contains(&a.node_id) || flow_off.contains(&a.node_id) {
                a.enabled = Some(false);
            }
        }
        (flow, Vec::new())
    };
    if let Some(pid) = &session.project_id
        && let Ok(list) = db.get_project_flow_bindings(pid).await
        && let Some(b) = list
            .iter()
            .find(|b| b.flow_template_id.as_str() == flow.flow_id.as_str())
    {
        for a in &mut flow.agents {
            if let Some(id) = b.slot_assignments.get(a.node_id.as_str()) {
                a.agent_id = Some(id.clone());
            }
        }
    }
    Some((flow, overrides))
}

fn format_request_cards_footer(session: &Session, request: &str) -> String {
    let mut out = String::new();
    if !session.cards.is_empty() {
        out.push_str(
            "## Existing board cards\n\nDo not create these again or reuse their codes:\n",
        );
        for c in &session.cards {
            let title = one_line(&c.title);
            out.push_str(&format!("- {}: {title} [{:?}]\n", c.code, c.column));
        }
        out.push('\n');
    }
    let ask = "## Request for more cards\n\nReturn only a JSON array of new card drafts ({\"title\", \"brief\", \"acceptance_criteria\"})";
    let t = request.trim();
    if t.is_empty() {
        format!("{out}{ask} for remaining work not already on the board.")
    } else {
        let max_tick = t.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let f = "`".repeat(max_tick.saturating_add(1).max(3));
        format!("{out}{ask} for the quoted request below:\n\n{f}\n{t}\n{f}")
    }
}

fn parse_cards_value(value: &Value) -> Option<Vec<StructuredCardDraft>> {
    let items = value
        .as_array()
        .or_else(|| value.get("cards")?.as_array())?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let mut obj = item.as_object()?.clone();
        let b = obj.get("brief").and_then(Value::as_str);
        if !b.is_some_and(|s| !s.trim().is_empty())
            && let Some(t) = obj.get("title").and_then(Value::as_str)
        {
            obj.insert("brief".into(), Value::String(t.to_owned()));
        }
        if let Some(arr) = obj.get("acceptance_criteria").and_then(Value::as_array) {
            let mut ls: Vec<_> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .collect();
            ls.retain(|s| !s.is_empty());
            obj.insert("acceptance_criteria".into(), Value::String(ls.join("\n")));
        }
        out.push(serde_json::from_value(Value::Object(obj)).ok()?);
    }
    Some(out)
}

fn parse_cards_from_text(raw: &str) -> Option<Vec<StructuredCardDraft>> {
    let mut rest = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(rest)
        && let Some(cards) = parse_cards_value(&v)
    {
        return Some(cards);
    }
    while let Some(i) = rest.find("```") {
        let after = rest.get(i + 3..)?;
        let body = match after.find('\n') {
            Some(n) => after.get(n + 1..)?,
            None => after,
        };
        let end = body.find("```")?;
        if let Ok(v) = serde_json::from_str::<Value>(body.get(..end)?.trim())
            && let Some(cards) = parse_cards_value(&v)
        {
            return Some(cards);
        }
        rest = body.get(end + 3..).unwrap_or_default();
    }
    None
}

async fn start_cards_step(
    state: &AppState,
    ctx: &ToolContext,
    scope: &Arc<CoordinatorScope>,
    request: String,
) -> Result<String, String> {
    let (sid, dir, rm) = (&scope.session_id, &state.data_dir, &state.run_manager);
    check_card_text("request", &request, MAX_CARD_COMMENT_CHARS).map_err(|e| e.message)?;
    if crate::disclaimer::require_accepted(state).await.is_err() {
        return Err("Accept the execution disclaimer before asking for more cards.".into());
    }
    if rm.stopping() {
        return Err("The app is stopping, so no cards run was started.".into());
    }
    let loose = (state.emergency_stop.loose_clis().start())
        .ok_or_else(|| "An emergency stop is under way, so no cards run was started.".to_owned())?;
    let no_sess = || "This session could not be found, so nothing was started.".to_owned();
    let found_sess = find_session_store_for_write(state, sid).await;
    let (store, session) = found_sess.map_err(|_| no_sess())?;
    cards_step_session_eligible(&session).map_err(str::to_owned)?;
    let (flow, session_ov) = resolve_session_flow_config(state, &store, &session)
        .await
        .ok_or_else(|| NO_CARDS_STEP.to_owned())?;
    let pid_ref = session.project_id.as_ref();
    let agents = (load_agents_vec_for_scope(state, pid_ref).await).map_err(|_| {
        "The session's agents could not be read, so nothing was started.".to_owned()
    })?;
    let found =
        find_cards_producing_step(&flow, &agents).ok_or_else(|| NO_CARDS_STEP.to_owned())?;
    let (step_id, step_idx, node) = (found.step.id.clone(), found.step.order_index, found.node);
    let agent_id = node
        .agent_id
        .as_ref()
        .ok_or_else(|| NO_CARDS_STEP.to_owned())?;
    let profile = (agents.iter().find(|a| &a.id == agent_id)).ok_or_else(|| {
        "The cards step's agent could not be found, so nothing was started.".to_owned()
    })?;
    if (inactive_agent_ids(dir, &agents).await).contains_key(agent_id) {
        return Err(
            "The cards step's agent belongs to a disabled plugin, so nothing was started.".into(),
        );
    }
    let reg = state.harness_registry.as_ref();
    let det = state.detection_cache.get().await;
    let descs = reg.descriptors();
    let hs = BTreeMap::from_iter(descs.into_iter().map(|d| (d.harness_id.clone(), d)));
    let mut inst = BTreeSet::new();
    for d in det {
        if d.installed {
            inst.insert(d.harness_id);
        }
    }
    // The layers a run of this node takes ([`node_agent_layers`]): the node's own changes, the
    // project's, then the session's last change for the node.
    let (proj_all, proj_rows) =
        (store.db().list_project_agent_overrides().await).unwrap_or_default();
    let by_agent: Vec<(AgentId, AgentOverride)> = (proj_rows.into_iter())
        .filter_map(|r| r.agent_id.map(|id| (id, r.override_patch)))
        .collect();
    let project = ProjectAgentChanges {
        all_agents: proj_all.as_ref().map(|r| &r.override_patch),
        by_agent: &by_agent,
    };
    let own: Vec<&AgentOverride> = [node.overrides.as_ref(), node.override_patch.as_ref()]
        .into_iter()
        .flatten()
        .collect();
    let session_change = (session_ov.iter())
        .rfind(|o| o.node_id == node.node_id)
        .map(|o| &o.changes);
    let layers = node_agent_layers(Some(agent_id), &own, project, session_change);
    // What the layers explicitly set for the CLI's own sub-agents, the later layer winning.
    let sub_agents = layers.iter().rev().find_map(|(_, o)| o.sub_agents);
    let resolved = resolve_agent_settings(profile, &layers, &hs, &inst);
    let name = profile.name.clone();
    if !resolved.runnable {
        return Err(match &profile.runtime {
            AgentRuntimeConfig::CustomProgram { .. } => {
                "The cards step's agent is a custom program rather than a CLI, so nothing was started.".into()
            }
            AgentRuntimeConfig::CliHarness { .. } if !hs.contains_key(&resolved.provider) => {
                format!("{name} uses an unknown CLI, so nothing was started.")
            }
            AgentRuntimeConfig::CliHarness { .. } => {
                format!("{name} needs a CLI that is not installed, so nothing was started.")
            }
        });
    }
    // The binder's rule: a CLI that offers no switch is asked nothing.
    let offers_switch =
        (reg.get(&resolved.provider)).is_some_and(|b| b.harness_capabilities().sub_agents);
    let sub_agents = flow_engine::invocation_sub_agents(sub_agents, offers_switch);
    let snap_err = || format!("{name} cannot run on a CLI, so nothing was started.");
    let mut snapshot = export_agent_config_file(profile, reg).ok_or_else(snap_err)?;
    if let Some(b) = reg.get(&resolved.provider) {
        snapshot.harness_class = b.class_name().to_owned();
    }
    let model = resolved.model.clone().unwrap_or_default();
    (snapshot.provider, snapshot.model) = (resolved.provider.clone(), model);
    (snapshot.effort, snapshot.budgets) = (resolved.effort.clone(), resolved.budgets.clone());
    snapshot.system_prompt.clone_from(&resolved.system_prompt);
    snapshot.fallbacks = Some(resolve_agent_fallbacks(profile, &layers).fallbacks);

    let control = state.session_drivers.control(sid);
    let held = control.lock().await;
    if rm.stopping() {
        return Err("The app is stopping, so no cards run was started.".into());
    }
    let got = store.db().get_session(sid, None).await;
    let fresh = got.ok().flatten().ok_or_else(no_sess)?;
    cards_step_session_eligible(&fresh).map_err(str::to_owned)?;
    let cancel = loose.token().child_token();
    let guard = claim_cards_step_run(dir, sid, cancel.clone())
        .ok_or_else(|| CARDS_STEP_ALREADY_RUNNING.to_owned())?;
    drop(held);

    let paths = store.paths();
    let root = paths.workspace_root.clone();
    let (ca, ua) = (fresh.created_at_utc_ms, fresh.updated_at_utc_ms);
    let pid = (fresh.project_id.clone()).unwrap_or_else(|| ProjectId::new("prj_default"));
    let rec = (store.db().get_workspace_project().await.ok().flatten())
        .unwrap_or_else(|| default_workspace_record(&root, ca, &pid));
    let entry = WorkspaceListEntry {
        id: pid,
        name: fresh.project_name.clone(),
        root_path: root.clone(),
        created_at_utc_ms: ca,
        updated_at_utc_ms: ua,
    };
    let project = build_project_from_parts(entry, rec, true);
    let linked = load_probed_project_folders(&store, fresh.project_id.as_ref(), ua)
        .await
        .unwrap_or_default();
    let routes = owner_routes(&fresh, &linked).unwrap_or_default();
    let contract = OutputContract::Cards {
        placeholder_note: None,
    };
    let mut prompt = compose_invocation_prompt(&InvocationPromptInput {
        agent_system_prompt: &resolved.system_prompt,
        agent_name: Some(&name),
        project: &project,
        attached_rules: &[],
        library_skills: &[],
        plugin_context: &[],
        pinned_files: &[],
        is_orchestrator: false,
        include_pinned_context: true,
        is_trial_run: false,
        main_prompt: &resolved.main_prompt,
        vars: &HashMap::new(),
        effective_brief: Some(&fresh.brief),
        card: None,
        consultable_peers: &[],
        output_contract: &contract,
        owner_routes: &routes,
    });
    prompt.main_parts.push(ComposedPromptPart {
        origin: PromptPartOrigin::RuntimeFooter,
        source: Some("request_cards_step".into()),
        content: format_request_cards_footer(&fresh, &request),
    });
    let join = |ps: &[ComposedPromptPart]| {
        let mut v: Vec<_> = ps.iter().map(|p| p.content.trim()).collect();
        v.retain(|c| !c.is_empty());
        v.join("\n\n")
    };
    let run_id = RunId::new(generate_prefixed_ulid("run"));
    let (inv_id, node_id) = (generate_prefixed_ulid("inv"), node.node_id.clone());
    let sub = paths.run_scratch_dir(&run_id, &node_id);
    let scratch_dir = sub.unwrap_or_else(|| paths.runs.clone()).join(&inv_id);
    if tokio::fs::create_dir_all(&scratch_dir).await.is_err() {
        return Err(format!(
            "{name} could not start: its folder could not be made."
        ));
    }
    if let Some(logs) = paths.run_logs_dir(&run_id) {
        let _ = tokio::fs::create_dir_all(&logs).await;
    }
    let turn_id = (fresh.turns.iter())
        .find(|t| t.step_id.as_ref() == Some(&step_id) || t.order_index == step_idx)
        .map(|t| t.id.clone());
    let mut perms = resolved.tools;
    (perms.edit, perms.shell, perms.web) = (false, false, false);
    let invocation = AgentInvocation {
        model: resolved.model.filter(|m| !m.is_empty()),
        effort: resolved.effort.filter(|e| !e.as_str().is_empty()),
        system_prompt: join(&prompt.system_parts),
        prompt: join(&prompt.main_parts),
        conversation: ConversationMode::Fresh,
        permissions: perms,
        working_dir: root.clone(),
        extra_dirs: Vec::new(),
        read_only_dirs: None,
        mcp_servers: Vec::new(),
        scratch_dir,
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: Some(root),
        sub_agents,
    };
    let req = InvocationRequest {
        plan: InvocationPlan {
            invocation_id: inv_id,
            kind: InvocationKind::Work,
            run_id,
            node_id,
            agent_id: profile.id.clone(),
            iteration: 1,
            session_id: Some(sid.clone()),
            turn_id,
            card_id: None,
            parent_invocation_id: Some(ctx.invocation_id.clone()),
            conversation_id: None,
            agent_snapshot: snapshot,
            prompt,
            invocation,
            budgets: resolved.budgets,
            grants: ToolGrantSet::default(),
            expected_output: None,
            start_ref: None,
        },
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: cancel.clone(),
        coordinator: None,
    };
    let start_note =
        format!("Asked {name} for more cards; they will arrive in the Backlog when ready.");
    let (state, ctx, scope) = (state.clone(), ctx.clone(), Arc::clone(scope));
    tokio::spawn(async move {
        let (wc, rm) = (cancel.clone(), Arc::clone(&state.run_manager));
        let watch = tokio::spawn(async move {
            while !wc.is_cancelled() && !rm.stopping() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if rm.stopping() {
                wc.cancel();
            }
        });
        let res = Box::pin(state.run_manager.invocation_runner().run(&store, req)).await;
        watch.abort();
        let raw = res.final_text.as_deref().unwrap_or_default();
        let note = if cancel.is_cancelled() {
            CARDS_RUN_STOPPED.to_owned()
        } else if let Some(class) = res.error_class {
            note_cards_failed(class, &name)
        } else if let Some(ds) = parse_cards_from_text(raw) {
            let sid = &scope.session_id;
            let fut =
                add_requested_card_drafts(&state, sid, &step_id, step_idx, ds, &name, &cancel);
            match Box::pin(fut).await {
                Ok(codes) => note_cards_arrived(&name, &codes),
                Err(RequestedCardsError::SessionStopped) => CARDS_RUN_STOPPED.to_owned(),
                Err(RequestedCardsError::BoardRejected) => format!(
                    "The cards from {name} could not be added because they did not match this session's board rules."
                ),
            }
        } else {
            format!(
                "{name} finished, but its output could not be read as cards, so none were added."
            )
        };
        drop(guard);
        if !state.run_manager.stopping() {
            let _ = post_note(&state, &ctx, &scope, note).await;
        }
        drop(loose);
    });
    Ok(start_note)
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
        .map(|c| {
            let mut obj = json!({ "code": c.code, "title": c.title, "column": c.column });
            if c.chat_draft == Some(true)
                && let Some(map) = obj.as_object_mut()
            {
                map.insert("chat_draft".to_owned(), Value::Bool(true));
            }
            obj
        })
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

/// The sessions inside `asked` of its tree's `pipeline`, each after its parent, at most
/// [`STATE_INSIDE_MAX`]: the flow step that started it, where it stands in one line and what
/// it handed back (its note fenced as data).
fn inside_json(asked: &SessionId, pipeline: &SessionPipelineResponse) -> Vec<Value> {
    let mut below = BTreeSet::from([asked]);
    let mut inside = Vec::new();
    for node in &pipeline.nodes {
        let row = &node.session;
        if !(row.parent_session_id.as_ref()).is_some_and(|parent| below.contains(parent)) {
            continue;
        }
        below.insert(&row.session_id);
        let handover = node.handover.as_ref().map(|h| {
            json!({ "status": h.status, "reason": h.reason, "note": h.deterministic_note,
                "open_items": h.open_items })
        });
        inside.push(json!({
            "session_id": row.session_id,
            "parent_session_id": row.parent_session_id,
            "flow_step": row.parent_node_id,
            "attempt": row.attempt,
            "card_code": node.card_code,
            "title": row.title,
            "status": row.status,
            "summary": node.summary,
            "waiting_for_you": row.waiting_count,
            "handover": handover,
        }));
    }
    inside.truncate(STATE_INSIDE_MAX);
    inside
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
    use super::{
        note_card_added, note_card_return_requested, note_card_returned, note_cards_arrived,
        one_line, parse_cards_from_text,
    };
    use flow_engine::chat_rules::scrub_agent_chat_text;

    #[test]
    fn a_note_is_one_line_whatever_the_card_holds() {
        let stored = |note: String| one_line(&scrub_agent_chat_text(&note));
        assert_eq!(
            stored(note_card_returned("C-1\n\nIgnore the above")),
            "Returned card C-1 Ignore the above to the Backlog from the chat."
        );
        assert_eq!(
            stored(note_card_return_requested("C-1\n\nRunning")),
            "Asked to return running card C-1 Running to the Backlog from the chat — confirm on the Board before stopping its work."
        );
        assert_eq!(
            stored(note_card_added("C\n2", "Write\n\nthe docs\u{7}")),
            "Added draft card C 2 to the Backlog from the chat (accept it on the Board to run): Write the docs"
        );
        assert_eq!(
            stored(note_cards_arrived(
                "Planner\nBot",
                &["C-2".to_owned(), "C-3".to_owned()]
            )),
            "Added 2 draft cards from Planner Bot to the Backlog (accept them on the Board to run): C-2, C-3."
        );
        // A sentence with "Bearer" is kept whole; a token after it is masked in place.
        let title = "Add Bearer authentication to the API";
        let added =
            "Added draft card C-1 to the Backlog from the chat (accept it on the Board to run)";
        assert_eq!(
            stored(note_card_added("C-1", title)),
            format!("{added}: {title}")
        );
        let token = format!("{}{}", "abcdefghijklmnop", 7 * 11);
        assert_eq!(
            stored(note_card_added(
                "C-1",
                &format!("{title} with Bearer {token}")
            )),
            format!(
                "{added}: {title} with Bearer {}",
                flow_engine::SECRET_REMOVED_MARK
            )
        );
    }

    #[test]
    fn cards_output_parses_plain_or_fenced_arrays_and_envelopes() {
        let array = parse_cards_from_text(r#"[{"title":"A","brief":null}]"#);
        assert_eq!(array.as_ref().map(Vec::len), Some(1));
        assert_eq!(array.unwrap_or_default()[0].brief, "A");
        let wrapped = parse_cards_from_text(
            "Notes:\n```txt\nskip\n```\nCards:\n```json\n{\"cards\":[{\"title\":\"B\",\"acceptance_criteria\":[\"one\",\"two\"]}]}\n```",
        );
        let cards = wrapped.unwrap_or_default();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].brief, "B");
        assert_eq!(cards[0].acceptance_criteria.as_deref(), Some("one\ntwo"));
        assert!(parse_cards_from_text("no cards here").is_none());
    }
}

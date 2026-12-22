#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The agent tool service: answers the tool calls a running CLI makes on `POST /mcp`.
//!
//! A run proves who it is with a [`RunTicket`] issued here. Tickets live only in this process's
//! memory, keyed by their BLAKE3 digest (whose equality is constant time), and vanish when the
//! run revokes them, when they expire or when the daemon exits. They are never written to
//! SQLite, a file or a log (HC2). Every call that passes the grant check is logged in the
//! workspace store's `tool_calls` table; a result above 64 KB keeps a prefix in the row and its
//! full bytes in the workspace CAS (HC8).

use std::{
    borrow::Cow,
    collections::HashMap,
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use flow_contracts::TaskProgressToolArgs;
use flow_contracts::{
    AgentToolName, AgentToolResult, ArtifactRecord, ArtifactType, AskAgentToolArgs, AssetKind,
    AssetStore, Blake3Hash, CardId, DashboardPointRecord, FlowAgentBindingDef, GetArtifactToolArgs,
    NodeId, OutputContract, OutputEvidence, PluginCallReason, PluginId, PluginRunKind,
    PluginToolOutcome, ReportKpiToolArgs, RunId, RunTicket, SaveArtifactToolArgs, SessionId,
    SubmitOutputToolArgs, ToolCallRecord, ToolGrantSet, TurnId, WORKSPACE_DIR_NAME, WorkspacePaths,
    is_safe_relative_path, now_utc_ms,
    projects_agents::SubmitOutputPayload,
    session_runtime::{InspectableBlobRef, InspectedToolCall, InvocationKind},
};
use flow_engine::{
    artifact_rules::{ARTIFACT_DB_MAX_BYTES, truncate_for_db_utf8},
    dashboard_pins::infer_value_kind,
    library_inject::{RunPlugin, is_safe_plugin_tool_id},
    mask_secrets,
    output_checks::validate_submission,
};
use flow_git_cas::FsAssetStore;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::Row;

use flow_contracts::traits::HostModuleScope;
use flow_harnesses::{DEFAULT_PLUGIN_CALL_TIMEOUT, PluginCallLimits};
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio_util::sync::CancellationToken;

use crate::{
    WorkspaceDb,
    consultations::ConsultationService,
    error::DaemonError,
    live_progress::{LiveInput, cleaned, refusal},
    plugin_context::{
        PluginCallTarget, PluginCaller, PluginHold, PluginInFlight, SavedPluginLayers,
        StillAllowed, call_plugin_tool, plugin_still_allowed,
    },
    plugin_modules::run_kind,
    workspace_stores::{WorkspaceStore, WorkspaceStores},
};

/// The tools this service answers. A granted tool outside this list is refused as a tool error.
pub const SERVED_TOOLS: [AgentToolName; 5] = [
    AgentToolName::AskAgent,
    AgentToolName::SubmitOutput,
    AgentToolName::SaveArtifact,
    AgentToolName::GetArtifact,
    AgentToolName::ReportKpi,
];

/// Everything the service knows about the invocation a ticket stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolContext {
    pub invocation_id: String,
    pub run_id: RunId,
    pub node_id: NodeId,
    /// Work or consult: a consult is offered only the module tools its own resolution gives.
    pub kind: InvocationKind,
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
    pub card_id: Option<CardId>,
    /// The invocation's workspace: every path a tool reads or writes stays inside it.
    pub workspace_root: PathBuf,
    pub grants: ToolGrantSet,
    /// What `submit_output` is checked against.
    pub output_contract: OutputContract,
}

struct TicketEntry {
    ctx: Arc<ToolContext>,
    /// Cancelled when the ticket is revoked or expires: ends the plugin calls still running.
    cancel: CancellationToken,
    /// At most [`PLUGIN_CALLS_PER_TICKET`] plugin calls of one ticket run at a time.
    plugin_calls: Arc<tokio::sync::Semaphore>,
    expires_at: Instant,
    submit_attempts: u32,
    submitted: Option<SubmitOutputPayload>,
    /// The live picture of the ticket's attempt, fed by `task_progress` and its open questions.
    live: Option<mpsc::Sender<LiveInput>>,
}

/// Holds an invocation at `WaitingAnswer` while a question it put is open; when the call ends,
/// answered, refused or dropped, the state before it comes back. The slot of the close is taken
/// when it opens, so a full channel never loses the close: it only keeps the question unshown.
struct OpenQuestion {
    close: Option<mpsc::OwnedPermit<LiveInput>>,
    /// The question made a consult.
    counted: bool,
}

impl OpenQuestion {
    fn open(live: Option<mpsc::Sender<LiveInput>>) -> Self {
        let close = live.and_then(|tx| {
            let close = tx.clone().try_reserve_owned().ok()?;
            tx.try_send(LiveInput::AskOpened).ok().map(|()| close)
        });
        let counted = false;
        Self { close, counted }
    }
}

impl Drop for OpenQuestion {
    fn drop(&mut self) {
        let counted = self.counted;
        if let Some(close) = self.close.take() {
            close.send(LiveInput::AskClosed { counted });
        }
    }
}

/// Why a call was not answered at all (as opposed to a tool error the agent reads).
#[derive(Debug)]
pub enum ToolCallError {
    /// No ticket, an unknown ticket or an expired one (401).
    Unauthorized,
    /// The ticket's grants do not include the tool (403).
    Forbidden(AgentToolName),
    Internal(DaemonError),
}

/// A tool's answer: the payload the agent reads, and whether it reports a failure.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolReply {
    pub payload: Value,
    pub is_error: bool,
}

fn reply(payload: &impl Serialize, is_error: bool) -> ToolReply {
    let payload = serde_json::to_value(payload).unwrap_or(Value::Null);
    ToolReply { payload, is_error }
}

fn refused(reason: impl Into<String>) -> ToolReply {
    reply(
        &AgentToolResult::Refused {
            reason: reason.into(),
        },
        true,
    )
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, ToolReply> {
    serde_json::from_value(args).map_err(|err| refused(format!("Invalid arguments: {err}")))
}

/// How a host module tool's calls are stored in `tool_calls.tool`: the prefix, then
/// `<module>/<tool>`.
const MODULE_TOOL_PREFIX: &str = "host_module_tool:";
/// How many plugin tool calls of one ticket run at the same time; the others wait their turn.
const PLUGIN_CALLS_PER_TICKET: usize = 2;
/// How a plugin tool's calls through the helper are stored in `tool_calls.tool`: the prefix,
/// then `<plugin>/<tool>`.
const PLUGIN_TOOL_PREFIX: &str = "plugin_tool:";

/// The arguments of `plugin_tool`, as the helper's plugin form sends them.
#[derive(Deserialize)]
struct PluginToolArgs {
    plugin_id: String,
    tool: String,
    #[serde(default)]
    arguments: Option<Value>,
}

/// A live node and the kind of invocation its plugins were resolved for.
type PluginOfferKey = (RunId, NodeId, PluginRunKind);

/// A node's effective plugins at run start and the layers the run saved for it.
#[derive(Clone)]
struct Offered {
    plugins: Vec<RunPlugin>,
    layers: Arc<SavedPluginLayers>,
}

/// The plugins effective for each live node and invocation kind, resolved at run start: the
/// only plugins whose tools the helper reaches there, each checked again by
/// [`plugin_still_allowed`] with the saved layers at every call. Withdrawn when the run ends.
#[derive(Default)]
pub struct PluginOffers(Mutex<HashMap<PluginOfferKey, Offered>>);

impl PluginOffers {
    fn lock(&self) -> MutexGuard<'_, HashMap<PluginOfferKey, Offered>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers a node's invocations of `kind` its effective plugins, with the definition layers
    /// the run started with; none removes the entry.
    pub fn offer(
        &self,
        (run, node, kind): (&RunId, &NodeId, PluginRunKind),
        on: &[RunPlugin],
        layers: SavedPluginLayers,
    ) {
        let key = (run.clone(), node.clone(), kind);
        let on: Vec<RunPlugin> = on.iter().filter(|p| p.plugin.enabled).cloned().collect();
        if on.is_empty() {
            self.lock().remove(&key);
        } else {
            let layers = Arc::new(layers);
            self.lock().insert(
                key,
                Offered {
                    plugins: on,
                    layers,
                },
            );
        }
    }

    /// Ends every offer of a run.
    pub fn withdraw(&self, run: &RunId) {
        self.lock().retain(|(r, _, _), _| r != run);
    }

    /// Whether a node's invocations of `kind` have an effective plugin.
    #[must_use]
    pub fn has_offers(&self, run: &RunId, node: &NodeId, kind: PluginRunKind) -> bool {
        self.lock().contains_key(&(run.clone(), node.clone(), kind))
    }

    /// The offered plugin `id` and the node's saved layers.
    pub(crate) fn get(
        &self,
        (run, node, kind): (&RunId, &NodeId, PluginRunKind),
        id: &str,
    ) -> Option<(RunPlugin, Arc<SavedPluginLayers>)> {
        let offers = self.lock();
        let on = offers.get(&(run.clone(), node.clone(), kind))?;
        let plugin = on
            .plugins
            .iter()
            .find(|p| p.plugin.plugin_id.as_str() == id);
        Some((plugin?.clone(), Arc::clone(&on.layers)))
    }
}

/// Withdraws a run's plugin offers when dropped, like the host modules' guard.
pub(crate) struct PluginOfferGuard {
    pub(crate) offers: Arc<PluginOffers>,
    pub(crate) run: RunId,
}

impl Drop for PluginOfferGuard {
    fn drop(&mut self) {
        self.offers.withdraw(&self.run);
    }
}

/// One row of the tool call log.
struct ToolCallRow<'a> {
    call_id: Option<&'a str>,
    seq: Option<u32>,
    tool: &'a str,
    args_json: &'a str,
    result_text: &'a str,
    is_error: bool,
    started_at_utc_ms: i64,
    duration_ms: u64,
    consult_invocation_id: Option<&'a str>,
}

/// The most bytes of a call's arguments the log keeps.
pub const LOGGED_ARGS_MAX_BYTES: usize = 4 * 1024;
/// The largest file `get_artifact` reads.
pub const GET_ARTIFACT_MAX_BYTES: u64 = 1024 * 1024;

/// What the log keeps of a JSON object: a file body under `body_key` becomes its size and hash
/// (the file itself is in the workspace), and the whole is masked before cutting to
/// [`LOGGED_ARGS_MAX_BYTES`].
fn log_text(value: &Value, body_key: &str) -> String {
    let mut logged = value.clone();
    if !body_key.is_empty()
        && let Some(field) = logged.get_mut(body_key)
        && let Value::String(body) = field
    {
        let hash = blake3::hash(body.as_bytes()).to_hex().to_string();
        *field = serde_json::json!({ "bytes": body.len(), "blake3": hash });
    }
    let raw = serde_json::to_string(&logged).unwrap_or_default();
    let mut text = mask_secrets(&raw).into_owned();
    text.truncate(text.floor_char_boundary(LOGGED_ARGS_MAX_BYTES));
    text
}

fn mask_json_strings(value: &mut Value) {
    match value {
        Value::String(s) => {
            if let Cow::Owned(masked) = mask_secrets(s) {
                *s = masked;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_json_strings),
        Value::Object(map) => {
            let entries: Vec<(String, Value)> = std::mem::take(map)
                .into_iter()
                .map(|(k, mut v)| {
                    mask_json_strings(&mut v);
                    (mask_secrets(&k).into_owned(), v)
                })
                .collect();
            map.extend(entries);
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn mask_json_value(mut value: Value) -> Value {
    if let Ok(raw) = serde_json::to_string(&value) {
        return match mask_secrets(&raw) {
            Cow::Borrowed(_) => value,
            Cow::Owned(masked) => serde_json::from_str(&masked).unwrap_or_else(|_| {
                mask_json_strings(&mut value);
                value
            }),
        };
    }
    mask_json_strings(&mut value);
    value
}

fn mask_builtin_tool_args(tool: AgentToolName, mut args: Value) -> Value {
    match tool {
        AgentToolName::ReportKpi => args,
        AgentToolName::SaveArtifact => {
            let held_text = args
                .as_object_mut()
                .filter(|m| matches!(m.get("text"), Some(Value::String(_))))
                .and_then(|m| m.remove("text"));
            let mut masked = mask_json_value(args);
            if let (Some(text), Some(map)) = (held_text, masked.as_object_mut()) {
                map.insert("text".to_owned(), text);
            }
            masked
        }
        AgentToolName::AskAgent
        | AgentToolName::SubmitOutput
        | AgentToolName::GetArtifact
        | AgentToolName::AskUser
        | AgentToolName::StateGet
        | AgentToolName::StateSet
        | AgentToolName::OpenContext
        | AgentToolName::HostModuleTool
        | AgentToolName::PluginTool => mask_json_value(args),
    }
}

/// True for `.env` and `.env.*` files, which hold credentials and are never read for an agent.
fn is_env_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy().to_ascii_lowercase();
        name == ".env" || name.starts_with(".env.")
    })
}

fn row_args<'a>(raw: &'a str, logged: &'a str) -> &'a str {
    if raw.len() > ARTIFACT_DB_MAX_BYTES {
        raw
    } else {
        logged
    }
}

/// The tool's wire name (`save_artifact`, ...).
#[must_use]
pub fn tool_to_str(tool: AgentToolName) -> String {
    match serde_json::to_value(tool) {
        Ok(Value::String(s)) => s,
        Ok(_) | Err(_) => String::new(),
    }
}

/// In-memory ticket store and dispatcher for agent tool calls.
#[derive(Clone, Default)]
pub struct AgentToolService {
    tickets: Arc<Mutex<HashMap<blake3::Hash, TicketEntry>>>,
    call_seqs: Arc<Mutex<HashMap<String, u32>>>,
    /// Answers `ask_agent` for the invocations registered with it.
    pub consultations: ConsultationService,
    /// The host modules, and the module tools offered to each live node.
    pub host_modules: Arc<crate::plugin_modules::HostModuleRegistry>,
    /// The plugins effective for each live node, reached through the helper's plugin form.
    pub plugin_offers: Arc<PluginOffers>,
    /// The per-plugin in-flight guard every run and plugin call holds; uninstall waits for it.
    pub plugin_inflight: Arc<PluginInFlight>,
}

fn digest(raw: &str) -> blake3::Hash {
    blake3::hash(raw.as_bytes())
}

impl AgentToolService {
    fn lock(&self) -> MutexGuard<'_, HashMap<blake3::Hash, TicketEntry>> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Issues a fresh ticket (244 bits from the OS CSPRNG) for `ctx`, valid for `ttl`.
    pub fn issue(&self, ctx: ToolContext, ttl: Duration) -> RunTicket {
        let (a, b) = (uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let ticket = RunTicket::new(format!("ptk_{a}{b}"));
        let now = Instant::now();
        let mut tickets = self.lock();
        tickets.retain(|_, entry| {
            let live = entry.expires_at > now;
            if !live {
                entry.cancel.cancel();
            }
            live
        });
        tickets.insert(
            digest(ticket.expose()),
            TicketEntry {
                ctx: Arc::new(ctx),
                cancel: CancellationToken::new(),
                plugin_calls: Arc::new(tokio::sync::Semaphore::new(PLUGIN_CALLS_PER_TICKET)),
                expires_at: now + ttl,
                submit_attempts: 0,
                submitted: None,
                live: None,
            },
        );
        ticket
    }

    /// Points the live inputs of `invocation_id`'s ticket at the fold of its running attempt.
    pub fn attach_live(&self, invocation_id: &str, live: &mpsc::Sender<LiveInput>) {
        let mut tickets = self.lock();
        let ours = tickets.values_mut();
        for entry in ours.filter(|e| e.ctx.invocation_id == invocation_id) {
            entry.live = Some(live.clone());
        }
    }

    fn live_of(&self, raw_ticket: &str) -> Option<mpsc::Sender<LiveInput>> {
        let tickets = self.lock();
        tickets
            .get(&digest(raw_ticket))
            .and_then(|e| e.live.clone())
    }

    /// `task_progress`, offered to every ticket: what the agent says about its own run goes,
    /// cut to clean lines, into the next progress frame of its invocation, under the same rate
    /// limit; a full channel drops it. No tool call row, no event, nothing stored.
    pub fn task_progress(&self, raw_ticket: &str, args: Value) -> Result<ToolReply, ToolCallError> {
        self.context(raw_ticket)
            .ok_or(ToolCallError::Unauthorized)?;
        let args = match parse::<TaskProgressToolArgs>(args) {
            Ok(args) => args,
            Err(reply) => return Ok(reply),
        };
        if let Some(why) = refusal(&args) {
            return Ok(refused(why));
        }
        let live = self.live_of(raw_ticket);
        let sent = live.map(|tx| tx.try_send(LiveInput::Report(cleaned(args))));
        Ok(match sent {
            Some(Ok(())) => reply(&AgentToolResult::Accepted { note: None }, false),
            Some(Err(TrySendError::Full(_))) => {
                refused("Too many reports at once; this one was dropped.")
            }
            Some(Err(TrySendError::Closed(_))) | None => {
                refused("This run shows no live activity now.")
            }
        })
    }

    /// Drops the ticket (the run's process exited), cancels the plugin calls still running for
    /// it and returns the output it last handed in through an accepted `submit_output`.
    pub fn revoke(&self, ticket: &RunTicket) -> Option<SubmitOutputPayload> {
        let entry = self.lock().remove(&digest(ticket.expose()))?;
        self.call_seqs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&entry.ctx.invocation_id);
        entry.cancel.cancel();
        entry.submitted
    }

    /// The context of a live ticket; an expired ticket is dropped and answers `None`.
    #[must_use]
    pub fn context(&self, raw_ticket: &str) -> Option<Arc<ToolContext>> {
        self.live(raw_ticket).map(|(ctx, _, _)| ctx)
    }

    /// A live ticket's context, cancel token and plugin call slots, read under one lock; an
    /// expired ticket is dropped (its token cancelled) and answers `None`.
    fn live(
        &self,
        raw_ticket: &str,
    ) -> Option<(
        Arc<ToolContext>,
        CancellationToken,
        Arc<tokio::sync::Semaphore>,
    )> {
        let key = digest(raw_ticket);
        let mut tickets = self.lock();
        let entry = tickets.get(&key)?;
        if entry.expires_at <= Instant::now() {
            let inv_id = entry.ctx.invocation_id.clone();
            entry.cancel.cancel();
            tickets.remove(&key);
            drop(tickets);
            self.call_seqs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&inv_id);
            return None;
        }
        let calls = Arc::clone(&entry.plugin_calls);
        Some((Arc::clone(&entry.ctx), entry.cancel.clone(), calls))
    }

    /// Runs one tool call for the ticket's invocation and logs it in the workspace store.
    pub async fn call(
        &self,
        workspaces: &WorkspaceStores,
        raw_ticket: &str,
        tool: AgentToolName,
        args: Value,
    ) -> Result<ToolReply, ToolCallError> {
        let ctx = self
            .context(raw_ticket)
            .ok_or(ToolCallError::Unauthorized)?;
        if !ctx.grants.tools.contains(&tool) {
            return Err(ToolCallError::Forbidden(tool));
        }
        let args = mask_builtin_tool_args(tool, args);
        let store = workspaces
            .open(&ctx.workspace_root)
            .await
            .map_err(ToolCallError::Internal)?;
        let started_at = now_utc_ms();
        let clock = Instant::now();
        let raw_args = (tool != AgentToolName::SaveArtifact).then(|| {
            let raw = serde_json::to_string(&args).unwrap_or_default();
            if tool == AgentToolName::ReportKpi {
                mask_secrets(&raw).into_owned()
            } else {
                raw
            }
        });
        let args_json = log_text(&args, "text");
        let meta = self.before_call(&store, &ctx, tool, &args_json).await;
        let (mut consult_invocation_id, mut question) = (None, None);
        let reply = match tool {
            AgentToolName::SubmitOutput => self.submit_output(raw_ticket, &ctx, args),
            AgentToolName::SaveArtifact => save_artifact(&store, &ctx, args).await,
            AgentToolName::GetArtifact => get_artifact(&ctx, args).await,
            AgentToolName::AskAgent => match parse::<AskAgentToolArgs>(args) {
                Ok(args)
                    if let Some(why) = off_round(&store, &ctx, args.agent_id.as_str()).await =>
                {
                    refused(why)
                }
                Ok(args) => {
                    // Waiting from here on: a question refused above never shows as waiting.
                    question = Some(OpenQuestion::open(self.live_of(raw_ticket)));
                    match self.consultations.ask(&store, &ctx, args).await {
                        Ok((text, thread, inv_id)) => {
                            consult_invocation_id = Some(inv_id);
                            let conversation_id = Some(thread);
                            let answer = AgentToolResult::Answer {
                                text,
                                conversation_id,
                            };
                            reply(&answer, false)
                        }
                        Err(err) => {
                            consult_invocation_id = err.invocation_id;
                            refused(err.reason)
                        }
                    }
                }
                Err(reply) => reply,
            },
            AgentToolName::ReportKpi => report_kpi(&store, &ctx, args).await,
            AgentToolName::AskUser
            | AgentToolName::StateGet
            | AgentToolName::StateSet
            | AgentToolName::OpenContext
            | AgentToolName::HostModuleTool
            | AgentToolName::PluginTool => refused("This tool is not served by this daemon yet."),
        };
        if let Some(question) = question.as_mut() {
            question.counted = consult_invocation_id.is_some();
        }
        drop(question);
        let result_text = if tool == AgentToolName::GetArtifact {
            log_text(&reply.payload, "text")
        } else {
            let raw = serde_json::to_string(&reply.payload).unwrap_or_default();
            mask_secrets(&raw).into_owned()
        };
        let duration_ms = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        let tool_name = tool_to_str(tool);
        let row = ToolCallRow {
            call_id: Some(meta.0.as_str()),
            seq: Some(meta.1),
            tool: &tool_name,
            args_json: row_args(raw_args.as_deref().unwrap_or(""), &args_json),
            result_text: &result_text,
            is_error: reply.is_error,
            started_at_utc_ms: started_at,
            duration_ms,
            consult_invocation_id: consult_invocation_id.as_deref(),
        };
        store
            .db()
            .insert_tool_call_row(&store.paths().assets, &ctx, row)
            .await
            .map_err(ToolCallError::Internal)?;
        meta.finish(&store, &ctx, (&result_text, reply.is_error, duration_ms))
            .await;
        Ok(reply)
    }

    /// Runs a host module tool offered to the ticket's node for its invocation kind, bounded by
    /// the host's tool call limit, and logs it as `host_module_tool:<module>/<tool>`. `None`
    /// when no module offered there has a tool of that name. The module's plugin must pass
    /// [`plugin_still_allowed`] at this call, and is held for its length.
    pub async fn call_module(
        &self,
        workspaces: &WorkspaceStores,
        app_data_dir: &Path,
        raw_ticket: &str,
        name: &str,
        args: Value,
    ) -> Option<Result<ToolReply, ToolCallError>> {
        let Some(ctx) = self.context(raw_ticket) else {
            return Some(Err(ToolCallError::Unauthorized));
        };
        let key = (&ctx.run_id, &ctx.node_id, run_kind(ctx.kind));
        let (plugin_id, module) = self.host_modules.module_tool(key, name)?;
        let store = match workspaces.open(&ctx.workspace_root).await {
            Ok(store) => store,
            Err(err) => return Some(Err(ToolCallError::Internal(err))),
        };
        let scope = HostModuleScope {
            plugin_id,
            workspace_root: Some(ctx.workspace_root.clone()),
        };
        let raw_args = mask_secrets(&serde_json::to_string(&args).unwrap_or_default()).into_owned();
        let (started_at, clock, args_json) = (now_utc_ms(), Instant::now(), log_text(&args, ""));
        let meta = self
            .before_call(&store, &ctx, AgentToolName::HostModuleTool, &args_json)
            .await;
        let reply = match self
            .still_allowed(app_data_dir, &ctx, &scope.plugin_id)
            .await
        {
            Err(why) => refused(format!(
                "Plugin '{}' is not allowed here any more ({why}), so its module tool was not run.",
                scope.plugin_id
            )),
            Ok((_hold, _, _)) => {
                let call = module.call_tool(&scope, name, args);
                match tokio::time::timeout(DEFAULT_PLUGIN_CALL_TIMEOUT, call).await {
                    Ok(Ok(payload)) => ToolReply {
                        payload,
                        is_error: false,
                    },
                    Ok(Err(err)) => refused(err.to_string()),
                    Err(_) => refused("The module tool did not answer in time."),
                }
            }
        };
        let logged = format!("{MODULE_TOOL_PREFIX}{}/{name}", module.module_id());
        let result_text =
            mask_secrets(&serde_json::to_string(&reply.payload).unwrap_or_default()).into_owned();
        let duration_ms = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        let row = ToolCallRow {
            call_id: Some(meta.0.as_str()),
            seq: Some(meta.1),
            tool: &logged,
            args_json: row_args(&raw_args, &args_json),
            result_text: &result_text,
            is_error: reply.is_error,
            started_at_utc_ms: started_at,
            duration_ms,
            consult_invocation_id: None,
        };
        let insert = store
            .db()
            .insert_tool_call_row(&store.paths().assets, &ctx, row);
        let res = insert.await.map_err(ToolCallError::Internal);
        if res.is_ok() {
            meta.finish(&store, &ctx, (&result_text, reply.is_error, duration_ms))
                .await;
        }
        Some(res.map(|()| reply))
    }

    /// Runs one tool of a plugin effective for the ticket's node and invocation kind (the
    /// helper's plugin form) through the host's plugin call: bounded by the runner's limits,
    /// cancelled when the ticket is revoked, its files hashed again first. An unsafe id or a
    /// plugin that is not on there is refused in words before any process starts. Every call is
    /// logged as `plugin_tool:<plugin>/<tool>`.
    pub async fn call_plugin(
        &self,
        workspaces: &WorkspaceStores,
        app_data_dir: &Path,
        raw_ticket: &str,
        args: Value,
    ) -> Result<ToolReply, ToolCallError> {
        let (ctx, cancel, slots) = self.live(raw_ticket).ok_or(ToolCallError::Unauthorized)?;
        let store =
            (workspaces.open(&ctx.workspace_root).await).map_err(ToolCallError::Internal)?;
        let (started_at, clock) = (now_utc_ms(), Instant::now());
        let raw_args = mask_secrets(&serde_json::to_string(&args).unwrap_or_default()).into_owned();
        let args_json = log_text(&args, "");
        let meta = self
            .before_call(&store, &ctx, AgentToolName::PluginTool, &args_json)
            .await;
        let call = parse::<PluginToolArgs>(args);
        let safe = call
            .as_ref()
            .ok()
            .filter(|c| is_safe_plugin_tool_id(&c.plugin_id) && is_safe_plugin_tool_id(&c.tool));
        let logged = safe.map_or_else(
            || format!("{PLUGIN_TOOL_PREFIX}?"),
            |c| format!("{PLUGIN_TOOL_PREFIX}{}/{}", c.plugin_id, c.tool),
        );
        let reply = match call {
            Err(reply) => reply,
            Ok(_) if logged.ends_with('?') => refused(
                "The plugin id and the tool name must be plain ids (letters, digits, '-', '_', '.').",
            ),
            Ok(call) => match slots.acquire_owned().await {
                // A ticket revoked while the call waited for a slot starts nothing.
                Ok(_slot) if !cancel.is_cancelled() => {
                    self.run_plugin_tool(app_data_dir, &ctx, call, cancel).await
                }
                Ok(_) | Err(_) => refused("The run ended before the plugin tool could start."),
            },
        };
        let result_text =
            mask_secrets(&serde_json::to_string(&reply.payload).unwrap_or_default()).into_owned();
        let duration_ms = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        let row = ToolCallRow {
            call_id: Some(meta.0.as_str()),
            seq: Some(meta.1),
            tool: &logged,
            args_json: row_args(&raw_args, &args_json),
            result_text: &result_text,
            is_error: reply.is_error,
            started_at_utc_ms: started_at,
            duration_ms,
            consult_invocation_id: None,
        };
        let insert = store
            .db()
            .insert_tool_call_row(&store.paths().assets, &ctx, row);
        insert.await.map_err(ToolCallError::Internal)?;
        meta.finish(&store, &ctx, (&result_text, reply.is_error, duration_ms))
            .await;
        Ok(reply)
    }

    async fn before_call(
        &self,
        s: &WorkspaceStore,
        c: &ToolContext,
        tool: AgentToolName,
        a: &str,
    ) -> CallSpan {
        let db_max: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) FROM tool_calls WHERE invocation_id = ?1",
        )
        .bind(&c.invocation_id)
        .fetch_one(s.db().pool())
        .await
        .unwrap_or(0);
        let db_max = u32::try_from(db_max).unwrap_or(0);
        let seq = {
            let mut m = self
                .call_seqs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let e = m.entry(c.invocation_id.clone()).or_insert(db_max);
            *e = (*e).max(db_max).saturating_add(1);
            *e
        };
        let call_id = format!("tc_{}", uuid::Uuid::new_v4().simple());
        let ev = flow_contracts::SessionEvent::ToolCalled {
            invocation_id: c.invocation_id.clone(),
            call_id: call_id.clone(),
            seq,
            tool,
            args_preview: crate::event_store::preview_240(a),
        };
        let _ = crate::event_store::append_ctx(s.db(), c, ev).await;
        CallSpan(call_id, seq, tool)
    }

    /// The plugin `id` offered to the ticket's node, held and checked again with
    /// [`plugin_still_allowed`]; `Err` is the reason in words.
    async fn still_allowed(
        &self,
        app_data_dir: &Path,
        ctx: &ToolContext,
        id: &PluginId,
    ) -> Result<(PluginHold, StillAllowed, Arc<SavedPluginLayers>), String> {
        let kind = run_kind(ctx.kind);
        let key = (&ctx.run_id, &ctx.node_id, kind);
        let Some((on, layers)) = self.plugin_offers.get(key, id.as_str()) else {
            return Err("it is not on for this step".to_owned());
        };
        let hold = (self.plugin_inflight.hold(id)).ok_or("it is being uninstalled")?;
        let (root, source) = (&ctx.workspace_root, &on.source_id);
        let allowed = plugin_still_allowed(app_data_dir, root, id, source, &layers, kind).await?;
        Ok((hold, allowed, layers))
    }

    async fn run_plugin_tool(
        &self,
        app_data_dir: &Path,
        ctx: &ToolContext,
        call: PluginToolArgs,
        cancel: CancellationToken,
    ) -> ToolReply {
        let id = call.plugin_id.as_str();
        // Data only: one JSON object handed to the plugin as the tool's arguments.
        let arguments = call
            .arguments
            .unwrap_or_else(|| Value::Object(Default::default()));
        if !arguments.is_object() {
            return refused("The tool's arguments must be one JSON object.");
        }
        let pid = PluginId::new(id);
        let (_hold, allowed, layers) = match self.still_allowed(app_data_dir, ctx, &pid).await {
            Ok(allowed) => allowed,
            Err(why) => {
                return refused(format!(
                    "Plugin '{id}' cannot be called here: {why}. It was not started."
                ));
            }
        };
        let Some(record) = allowed.record() else {
            return refused(format!("Plugin '{id}' is no longer installed."));
        };
        // As the MCP-wired server: a node in a Git worktree gives the plugin that worktree, while
        // its data folder stays the project's.
        let workspace = WorkspacePaths::of(&ctx.workspace_root);
        let tree = (workspace.run_worktree(&ctx.run_id, &ctx.node_id)).filter(|t| t.is_dir());
        let session = ctx.session_id.as_ref().zip(ctx.turn_id.as_ref());
        let target = PluginCallTarget {
            cfg: &allowed.cfg,
            record,
            manifest: &allowed.entry.manifest,
            plugin: &allowed.plugin,
            workspace: &workspace,
            server_root: tree.as_deref(),
            who: PluginCaller {
                run_id: Some(&ctx.run_id),
                node_id: Some(&ctx.node_id),
                agent_id: layers.agent_id.as_ref(),
                session,
                kind: run_kind(ctx.kind),
            },
        };
        let limits = PluginCallLimits::from_seconds(None, cancel);
        let reason = PluginCallReason::ToolRelay;
        match call_plugin_tool(&target, &call.tool, arguments, reason, &limits).await {
            Err(why) => refused(format!("Plugin '{id}' was not started: {why}.")),
            Ok(PluginToolOutcome::Ok { content, is_error }) => ToolReply {
                payload: content,
                is_error,
            },
            Ok(PluginToolOutcome::Failed { message }) => {
                let said: String = message.chars().take(300).collect();
                refused(format!("The plugin tool failed: {said}"))
            }
            Ok(PluginToolOutcome::TimedOut) => refused("The plugin tool did not answer in time."),
            Ok(PluginToolOutcome::Cancelled) => refused("The plugin tool call was cancelled."),
            Ok(PluginToolOutcome::OutputTooLarge) => {
                refused("The plugin tool's output was too large.")
            }
        }
    }

    fn submit_output(&self, raw_ticket: &str, ctx: &ToolContext, args: Value) -> ToolReply {
        let mut args: SubmitOutputToolArgs = match parse(args) {
            Ok(args) => args,
            Err(reply) => return reply,
        };
        args.payload.decisions = args.payload.decisions.filter(|d| !d.is_empty());
        let mut tickets = self.lock();
        let Some(entry) = tickets.get_mut(&digest(raw_ticket)) else {
            return refused("The ticket was revoked.");
        };
        entry.submit_attempts = entry.submit_attempts.saturating_add(1);
        // Code and asset outputs are checked against the Git and file evidence the run collects,
        // which exists only when the run ends (INVOKE-03): accept them provisionally until then.
        let deferred = match &ctx.output_contract {
            OutputContract::Code { .. } | OutputContract::Asset { .. } => true,
            OutputContract::Any
            | OutputContract::Text { .. }
            | OutputContract::Data { .. }
            | OutputContract::Verdict
            | OutputContract::Cards { .. } => false,
        };
        if deferred {
            entry.submitted = Some(args.payload);
            let note = "Accepted provisionally: this output is checked against the run's Git \
                and file evidence when the run ends."
                .to_owned();
            return reply(&AgentToolResult::Accepted { note: Some(note) }, false);
        }
        let attempt = NonZeroU32::new(entry.submit_attempts).unwrap_or(NonZeroU32::MIN);
        let record = validate_submission(
            &ctx.output_contract,
            Some(&args.payload.output),
            OutputEvidence::default(),
            attempt,
        );
        if record.passed {
            entry.submitted = Some(args.payload);
            return reply(&AgentToolResult::Accepted { note: None }, false);
        }
        reply(&record, true)
    }
}

/// Why `ask_agent` may not reach `wanted` (a node or agent id): the asking step keeps its
/// agents to the round (`allow_off_round_consults: Some(false)`; `None` means they may ask
/// anyone, D-028) and `wanted` is off the session's round team.
async fn off_round(store: &WorkspaceStore, ctx: &ToolContext, wanted: &str) -> Option<String> {
    let (sid, turn_id) = (ctx.session_id.as_ref()?, ctx.turn_id.as_ref()?);
    let session = store.db().get_session(sid, None).await.ok().flatten()?;
    let flow = &session.launch_snapshot.as_ref()?.flow;
    let turn = session.turns.iter().find(|t| &t.id == turn_id)?;
    let step = flow
        .turns
        .iter()
        .find(|s| turn.step_id.as_ref() == Some(&s.id))?;
    let off = &session.round_team.as_ref()?.off_round_node_ids;
    off_round_refusal(step.allow_off_round_consults, &flow.agents, off, wanted)
}

/// Why a step that consults only agents of the round (`allows` is `Some(false)`) refuses
/// `wanted`: a node id decides by that node alone; an agent id is refused only when every node
/// of that agent is in `off` (off the round). `None` lets the consult go ahead.
fn off_round_refusal(
    allows: Option<bool>,
    agents: &[FlowAgentBindingDef],
    off: &[NodeId],
    wanted: &str,
) -> Option<String> {
    if allows != Some(false) {
        return None;
    }
    let by_node: Vec<&FlowAgentBindingDef> = agents
        .iter()
        .filter(|a| a.node_id.as_str() == wanted)
        .collect();
    let nodes = if by_node.is_empty() {
        let by_agent =
            |a: &&FlowAgentBindingDef| a.agent_id.as_ref().is_some_and(|id| id.as_str() == wanted);
        agents.iter().filter(by_agent).collect()
    } else {
        by_node
    };
    let first = nodes.first()?;
    nodes.iter().all(|a| off.contains(&a.node_id)).then(|| {
        format!(
            "{} does not work in this round, and this step consults only agents of the round.",
            first.label
        )
    })
}

/// The plain segments of a safe relative path (`.`, `./docs`, `docs/` normalise alike); an
/// empty result names the whole workspace.
fn normal_segments(rel: &str) -> PathBuf {
    Path::new(rel.trim())
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .collect()
}

/// The folder a `writable_paths` entry grants: `.` is the whole workspace; an unsafe entry
/// grants nothing.
fn grant_prefix(grant: &str) -> Option<PathBuf> {
    let grant = grant.trim();
    if matches!(grant, "." | "./" | ".\\") {
        return Some(PathBuf::new());
    }
    is_safe_relative_path(grant).then(|| normal_segments(grant))
}

/// True when the path's first segment names the store folder, however it is spelled on a
/// case-insensitive (macOS) or trailing-dot-stripping (Windows) file system.
fn is_store_dir(path: &Path) -> bool {
    path.components().next().is_some_and(|c| {
        c.as_os_str()
            .to_string_lossy()
            .trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(WORKSPACE_DIR_NAME)
    })
}

/// Resolves `rel` inside `root`, refusing absolute paths, `..`, segments ending in a dot or a
/// space, a final segment that is a symlink, anything whose real location is the `.prometheon`
/// store or outside the workspace, and paths outside `writable` (when it is not empty).
async fn resolve_in_workspace(
    root: &Path,
    rel: &str,
    writable: &[String],
) -> Result<PathBuf, String> {
    let refused_path =
        || format!("Path '{rel}' leaves the workspace or the folders granted to it.");
    if !is_safe_relative_path(rel) {
        return Err(refused_path());
    }
    let rel_path = normal_segments(rel);
    let odd_segment = rel_path
        .components()
        .any(|c| c.as_os_str().to_string_lossy().ends_with(['.', ' ']));
    if rel_path.as_os_str().is_empty() || odd_segment || is_store_dir(&rel_path) {
        return Err(refused_path());
    }
    let root = tokio::fs::canonicalize(root)
        .await
        .map_err(|err| format!("Workspace is unavailable: {err}"))?;
    let target = root.join(&rel_path);
    if tokio::fs::symlink_metadata(&target)
        .await
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(refused_path());
    }
    // The real location: the deepest existing entry, canonicalised, plus the rest of the path.
    let mut probe = target.as_path();
    while tokio::fs::symlink_metadata(probe).await.is_err() {
        probe = probe.parent().ok_or_else(refused_path)?;
    }
    let real = tokio::fs::canonicalize(probe)
        .await
        .map_err(|_| refused_path())?
        .join(target.strip_prefix(probe).map_err(|_| refused_path())?);
    let inside = real.strip_prefix(&root).map_err(|_| refused_path())?;
    let granted = writable.is_empty()
        || writable
            .iter()
            .map(String::as_str)
            .filter_map(grant_prefix)
            .any(|prefix| inside.starts_with(prefix));
    if is_store_dir(inside) || !granted {
        return Err(refused_path());
    }
    Ok(target)
}

async fn save_artifact(store: &WorkspaceStore, ctx: &ToolContext, args: Value) -> ToolReply {
    let args: SaveArtifactToolArgs = match parse(args) {
        Ok(args) => args,
        Err(reply) => return reply,
    };
    let target =
        match resolve_in_workspace(&ctx.workspace_root, &args.path, &ctx.grants.writable_paths)
            .await
        {
            Ok(target) => target,
            Err(reason) => return refused(reason),
        };
    if let Some(parent) = target.parent()
        && let Err(err) = tokio::fs::create_dir_all(parent).await
    {
        return refused(format!("Could not create the folder: {err}"));
    }
    if let Err(err) = tokio::fs::write(&target, args.text.as_bytes()).await {
        return refused(format!("Could not write the file: {err}"));
    }
    let hash = Blake3Hash::new(blake3::hash(args.text.as_bytes()).to_hex().to_string());
    if let (Some(session_id), Some(turn_id)) = (&ctx.session_id, &ctx.turn_id) {
        let artifact_type = args.artifact_type.unwrap_or(ArtifactType::Document);
        let record = ArtifactRecord {
            id: format!("art_{}", uuid::Uuid::new_v4().simple()),
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            card_id: ctx.card_id.clone(),
            chat_id: None,
            invocation_id: Some(ctx.invocation_id.clone()),
            producer: ctx.node_id.as_str().to_owned(),
            iteration: 0,
            name: target
                .file_name()
                .map_or_else(|| args.path.clone(), |n| n.to_string_lossy().into_owned()),
            relative_path: args.path.trim().to_owned(),
            artifact_type,
            mime: "text/plain".to_owned(),
            blake3_hash: hash.clone(),
            size_bytes: 0,
            created_at_utc_ms: now_utc_ms(),
        };
        let stored_text = if artifact_type == ArtifactType::CodeDiff {
            mask_secrets(&args.text)
        } else {
            Cow::Borrowed(args.text.as_str())
        };
        match store
            .db()
            .store_text_with_64k_offload(&store.paths().assets, record, &stored_text)
            .await
        {
            Ok(s) => {
                let ev = flow_contracts::SessionEvent::ArtifactCreated { artifact: s.record };
                let _ = crate::event_store::append_ctx(store.db(), ctx, ev).await;
            }
            Err(err) => return refused(format!("The file was written but not recorded: {err}")),
        }
    }
    reply(&AgentToolResult::ArtifactSaved { hash }, false)
}

struct CallSpan(String, u32, AgentToolName);

impl CallSpan {
    async fn finish(
        self,
        s: &WorkspaceStore,
        c: &ToolContext,
        (res, is_error, duration_ms): (&str, bool, u64),
    ) {
        let ev = flow_contracts::SessionEvent::ToolReturned {
            invocation_id: c.invocation_id.clone(),
            call_id: self.0,
            seq: self.1,
            tool: self.2,
            result_preview: crate::event_store::preview_240(res),
            is_error,
            duration_ms,
        };
        let _ = crate::event_store::append_ctx(s.db(), c, ev).await;
    }
}

async fn get_artifact(ctx: &ToolContext, args: Value) -> ToolReply {
    let args: GetArtifactToolArgs = match parse(args) {
        Ok(args) => args,
        Err(reply) => return reply,
    };
    let target = match resolve_in_workspace(&ctx.workspace_root, &args.path, &[]).await {
        Ok(target) => target,
        Err(reason) => return refused(reason),
    };
    if is_env_file(&target) {
        return refused(format!(
            "'{}' may hold credentials and is never read.",
            args.path
        ));
    }
    match tokio::fs::metadata(&target).await {
        Ok(meta) if meta.len() > GET_ARTIFACT_MAX_BYTES => {
            return refused(format!(
                "'{}' is {} bytes; get_artifact reads files up to {GET_ARTIFACT_MAX_BYTES} bytes.",
                args.path,
                meta.len()
            ));
        }
        Ok(_) | Err(_) => {}
    }
    match tokio::fs::read_to_string(&target).await {
        Ok(text) => {
            let (name, mime) = (args.path.trim().to_owned(), "text/plain".to_owned());
            reply(&AgentToolResult::Artifact { name, mime, text }, false)
        }
        Err(err) => refused(format!("Could not read '{}': {err}", args.path)),
    }
}

const MAX_KPI_NAME_BYTES: usize = 128;
const MAX_KPI_UNIT_BYTES: usize = 64;
const MAX_KPI_VALUE_BYTES: usize = 16 * 1024;

async fn report_kpi(store: &WorkspaceStore, ctx: &ToolContext, args: Value) -> ToolReply {
    let args: ReportKpiToolArgs = match parse(args) {
        Ok(args) => args,
        Err(reply) => return reply,
    };
    if let Err(err) = crate::secret_scan::ensure_no_secret(&args) {
        return refused(err.message);
    }
    let name = args.name.trim();
    if name.is_empty() {
        return refused("KPI name must not be empty.");
    }
    if name.len() > MAX_KPI_NAME_BYTES {
        return refused(format!("KPI name exceeds {MAX_KPI_NAME_BYTES} bytes."));
    }
    if args.value.is_null() {
        return refused("KPI value must not be null.");
    }
    let Ok(value_json) = serde_json::to_string(&args.value) else {
        return refused("KPI value could not be serialized as JSON.");
    };
    if value_json.len() > MAX_KPI_VALUE_BYTES {
        return refused(format!(
            "KPI value exceeds {MAX_KPI_VALUE_BYTES} bytes serialized."
        ));
    }
    let unit = args
        .unit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if unit.as_ref().is_some_and(|u| u.len() > MAX_KPI_UNIT_BYTES) {
        return refused(format!("KPI unit exceeds {MAX_KPI_UNIT_BYTES} bytes."));
    }
    if let Some(session_id) = &ctx.session_id {
        let Some(session) = (match store.db().get_session(session_id, None).await {
            Ok(session) => session,
            Err(err) => return refused(format!("Could not load session: {err}")),
        }) else {
            return refused("Session not found.");
        };
        let round = session.current_round;
        if round == 0 {
            return refused("Session round must be at least 1.");
        }
        let flow_version_id = session
            .launch_snapshot
            .as_ref()
            .and_then(|snap| snap.flow.definition_version)
            .map(|v| format!("v{v}"));
        let point = DashboardPointRecord {
            session_id: session_id.clone(),
            round,
            pin_name: mask_secrets(name).into_owned(),
            value_json: mask_secrets(&value_json).into_owned(),
            value_kind: infer_value_kind(&args.value),
            unit: unit.map(|u| mask_secrets(&u).into_owned()),
            flow_version_id,
            recorded_at_utc_ms: now_utc_ms(),
        };
        if let Err(err) = store.db().record_reported_kpi(&point).await {
            return refused(format!("KPI could not be recorded: {err}"));
        }
    }
    reply(&AgentToolResult::Accepted { note: None }, false)
}

async fn offload_tool_json(
    db: &WorkspaceDb,
    assets_dir: &Path,
    node_id: &NodeId,
    filename: &str,
    text: &str,
) -> Result<(Option<Blake3Hash>, Option<i64>), DaemonError> {
    let masked = mask_secrets(text);
    let text = masked.as_ref();
    if text.len() <= ARTIFACT_DB_MAX_BYTES {
        return Ok((None, None));
    }
    let handle = FsAssetStore::new(assets_dir)
        .put_bytes(
            text.as_bytes(),
            filename,
            AssetKind::Text,
            "application/json",
            node_id,
        )
        .await
        .map_err(DaemonError::Contract)?;
    db.insert_asset(&handle).await?;
    Ok((
        Some(handle.hash),
        Some(i64::try_from(text.len()).unwrap_or(i64::MAX)),
    ))
}

fn tool_blob_ref(
    hash: Option<String>,
    size_col: Option<i64>,
    preview: usize,
) -> Option<InspectableBlobRef> {
    let hash = hash?;
    let max_bytes = u64::try_from(ARTIFACT_DB_MAX_BYTES).unwrap_or(65_536);
    let size_bytes = size_col
        .and_then(|n| u64::try_from(n).ok())
        .unwrap_or_else(|| u64::try_from(preview).unwrap_or(0));
    Some(InspectableBlobRef {
        download_url: format!("/api/assets/{hash}"),
        blake3_hash: Blake3Hash::new(hash),
        size_bytes,
        mime: "application/json".to_owned(),
        truncated: size_bytes > max_bytes || size_col.is_none(),
    })
}

impl WorkspaceDb {
    /// Logs one tool call as the next `seq` of its invocation. A result above 64 KB keeps a
    /// UTF-8-safe prefix in the row and its full bytes in the CAS at `assets_dir`.
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_tool_call(
        &self,
        assets_dir: &Path,
        ctx: &ToolContext,
        tool: AgentToolName,
        args_json: &str,
        result_text: &str,
        is_error: bool,
        started_at_utc_ms: i64,
        duration_ms: u64,
    ) -> Result<(), DaemonError> {
        let tool = tool_to_str(tool);
        let row = ToolCallRow {
            call_id: None,
            seq: None,
            tool: &tool,
            args_json,
            result_text,
            is_error,
            started_at_utc_ms,
            duration_ms,
            consult_invocation_id: None,
        };
        self.insert_tool_call_row(assets_dir, ctx, row).await
    }

    /// Logs one call under its stored tool name (a host module tool as
    /// `host_module_tool:<module>/<tool>`, so the table needs no new column).
    async fn insert_tool_call_row(
        &self,
        assets_dir: &Path,
        ctx: &ToolContext,
        row: ToolCallRow<'_>,
    ) -> Result<(), DaemonError> {
        let ToolCallRow {
            call_id,
            seq,
            tool,
            args_json,
            result_text,
            is_error,
            started_at_utc_ms,
            duration_ms,
            consult_invocation_id,
        } = row;
        let masked_args = mask_secrets(args_json);
        let args_json = masked_args.as_ref();
        let masked_result = mask_secrets(result_text);
        let result_text = masked_result.as_ref();
        let (args_blob_hash, args_size_bytes) =
            offload_tool_json(self, assets_dir, &ctx.node_id, "tool-args.json", args_json).await?;
        let (result_blob_hash, result_size_bytes) = offload_tool_json(
            self,
            assets_dir,
            &ctx.node_id,
            "tool-result.json",
            result_text,
        )
        .await?;
        let owned_id;
        let id = match call_id {
            Some(existing) => existing,
            None => {
                owned_id = format!("tc_{}", uuid::Uuid::new_v4().simple());
                owned_id.as_str()
            }
        };
        sqlx::query(
            "INSERT INTO tool_calls (id, invocation_id, seq, tool, args_json, result_preview,
                result_blob_hash, is_error, started_at_utc_ms, duration_ms, args_blob_hash,
                args_size_bytes, result_size_bytes, consult_invocation_id)
             VALUES (?1, ?2,
                COALESCE(?10, (SELECT COALESCE(MAX(seq), 0) + 1 FROM tool_calls WHERE invocation_id = ?2)),
                ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?11, ?12, ?13, ?14)",
        )
        .bind(id)
        .bind(&ctx.invocation_id)
        .bind(tool)
        .bind(truncate_for_db_utf8(args_json))
        .bind(truncate_for_db_utf8(result_text))
        .bind(result_blob_hash.as_ref().map(Blake3Hash::as_str))
        .bind(i64::from(is_error))
        .bind(started_at_utc_ms)
        .bind(i64::try_from(duration_ms).unwrap_or(i64::MAX))
        .bind(seq.map(i64::from))
        .bind(args_blob_hash.as_ref().map(Blake3Hash::as_str))
        .bind(args_size_bytes)
        .bind(result_size_bytes)
        .bind(consult_invocation_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The logged tool calls of one invocation, in call order. A row whose tool this daemon does
    /// not know (written by a newer one) is left out with a warning, never failing the list.
    pub async fn list_tool_calls(
        &self,
        invocation_id: &str,
    ) -> Result<Vec<ToolCallRecord>, DaemonError> {
        let rows = sqlx::query(
            "SELECT id, invocation_id, seq, tool, args_json, result_preview, result_blob_hash,
                is_error, started_at_utc_ms, duration_ms
             FROM tool_calls WHERE invocation_id = ?1 ORDER BY seq ASC",
        )
        .bind(invocation_id)
        .fetch_all(self.pool())
        .await?;
        let records: Result<Vec<Option<ToolCallRecord>>, DaemonError> = rows
            .iter()
            .map(|row| {
                let tool: String = row.try_get("tool")?;
                let (tool, module_tool, plugin_tool) = match (
                    tool.strip_prefix(MODULE_TOOL_PREFIX),
                    tool.strip_prefix(PLUGIN_TOOL_PREFIX),
                ) {
                    (Some(named), _) => {
                        ("host_module_tool".to_owned(), Some(named.to_owned()), None)
                    }
                    (None, Some(named)) => ("plugin_tool".to_owned(), None, Some(named.to_owned())),
                    (None, None) => (tool, None, None),
                };
                let Ok(tool) = serde_json::from_value(Value::String(tool.clone())) else {
                    tracing::warn!(
                        invocation_id,
                        tool,
                        "tool call with an unknown tool left out"
                    );
                    return Ok(None);
                };
                let seq: i64 = row.try_get("seq")?;
                let is_error: i64 = row.try_get("is_error")?;
                let duration_ms: i64 = row.try_get("duration_ms")?;
                Ok(Some(ToolCallRecord {
                    id: row.try_get("id")?,
                    invocation_id: row.try_get("invocation_id")?,
                    seq: u32::try_from(seq).unwrap_or(0),
                    tool,
                    args_json: row.try_get("args_json")?,
                    result_preview: row.try_get("result_preview")?,
                    result_blob_hash: row
                        .try_get::<Option<String>, _>("result_blob_hash")?
                        .map(Blake3Hash::new),
                    is_error: is_error != 0,
                    started_at_utc_ms: row.try_get("started_at_utc_ms")?,
                    duration_ms: u64::try_from(duration_ms).unwrap_or(0),
                    module_tool,
                    plugin_tool,
                }))
            })
            .collect();
        Ok(records?.into_iter().flatten().collect())
    }

    /// Logged tool calls of one invocation enriched with consult links and >64 KB CAS blob refs.
    pub async fn list_inspected_tool_calls(
        &self,
        invocation_id: &str,
    ) -> Result<Vec<InspectedToolCall>, DaemonError> {
        type Row5 = (
            String,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<String>,
        );
        let base = self.list_tool_calls(invocation_id).await?;
        let rows: Vec<Row5> = sqlx::query_as(
            "SELECT id, args_blob_hash, args_size_bytes, result_size_bytes, consult_invocation_id
             FROM tool_calls WHERE invocation_id = ?1",
        )
        .bind(invocation_id)
        .fetch_all(self.pool())
        .await?;
        let extras: HashMap<_, _> = rows
            .into_iter()
            .map(|(id, a, s, r, c)| (id, (a, s, r, c)))
            .collect();
        Ok(base
            .into_iter()
            .map(|rec| {
                let mut call = InspectedToolCall::from(rec);
                if let Some((ab, asz, rsz, cid)) = extras.get(&call.id) {
                    let rh = call.result_blob_hash.as_ref().map(|h| h.0.clone());
                    call.consult_invocation_id.clone_from(cid);
                    call.args_blob = tool_blob_ref(ab.clone(), *asz, call.args_json.len());
                    call.result_blob = tool_blob_ref(rh, *rsz, call.result_preview.len());
                }
                call
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_round_consults_are_refused_by_node_first_and_only_when_the_step_says_so() {
        let bind = |node: &str, agent: &str| {
            let mut a: FlowAgentBindingDef = serde_json::from_value(serde_json::json!({
                "node_id": node, "label": node, "position": {"x": 0.0, "y": 0.0}
            }))
            .unwrap_or_else(|e| panic!("binding: {e}"));
            a.agent_id = Some(flow_contracts::AgentId::from(agent));
            a
        };
        let agents = [
            bind("docs", "writer"),
            bind("web", "coder"),
            bind("web_2", "writer"),
        ];
        let off = [NodeId::from("docs")];
        // (step allows off-round consults, wanted, refused)
        let rows = [
            (Some(false), "docs", true),
            (Some(false), "web", false),
            (Some(false), "writer", false), // also works in the round as web_2
            (Some(false), "coder", false),
            (Some(true), "docs", false),
            (None, "docs", false),
        ];
        for (allows, wanted, refused) in rows {
            let why = off_round_refusal(allows, &agents, &off, wanted);
            assert_eq!(why.is_some(), refused, "{allows:?} {wanted}: {why:?}");
        }
        let off = [NodeId::from("docs"), NodeId::from("web_2")];
        assert!(off_round_refusal(Some(false), &agents, &off, "writer").is_some());
    }

    #[test]
    fn a_question_says_at_once_that_it_waits_and_its_end_is_never_lost() {
        let (tx, mut rx) = mpsc::channel(3);
        let mut question = OpenQuestion::open(Some(tx.clone()));
        assert!(matches!(rx.try_recv(), Ok(LiveInput::AskOpened)));
        // Reports take every free slot; the end of the question keeps its own.
        let report = || LiveInput::Report(TaskProgressToolArgs::default());
        while tx.try_send(report()).is_ok() {}
        assert!(
            OpenQuestion::open(Some(tx.clone())).close.is_none(),
            "full: not shown"
        );
        question.counted = true;
        drop(question);
        let mut last = None;
        while let Ok(input) = rx.try_recv() {
            last = Some(input);
        }
        assert!(matches!(last, Some(LiveInput::AskClosed { counted: true })));
    }

    #[tokio::test]
    async fn ask_agent_holds_its_run_at_waiting_while_the_question_is_open()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let service = AgentToolService::default();
        let ctx = ToolContext {
            invocation_id: "inv_ask".into(),
            run_id: RunId::from("run_ask"),
            node_id: NodeId::from("node_ask"),
            kind: InvocationKind::Work,
            session_id: None,
            turn_id: None,
            card_id: None,
            workspace_root: tmp.path().to_path_buf(),
            grants: ToolGrantSet {
                tools: vec![AgentToolName::AskAgent],
                ask_agents: vec!["peer".into()],
                writable_paths: Vec::new(),
            },
            output_contract: OutputContract::Any,
        };
        let ticket = service.issue(ctx, Duration::from_secs(60));
        let (live, mut rx) = mpsc::channel(4);
        service.attach_live("inv_ask", &live);
        let question = serde_json::json!({ "agent_id": "peer", "question": "Ready?" });
        let asked = service
            .call(
                &WorkspaceStores::new(),
                ticket.expose(),
                AgentToolName::AskAgent,
                question,
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
        // No peer answers here: the question opened, then ended without making a consult.
        assert!(asked.is_error, "{:?}", asked.payload);
        assert!(matches!(rx.try_recv(), Ok(LiveInput::AskOpened)));
        assert!(matches!(
            rx.try_recv(),
            Ok(LiveInput::AskClosed { counted: false })
        ));
        Ok(())
    }
}

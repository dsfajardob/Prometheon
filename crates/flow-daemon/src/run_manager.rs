use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentInvocation, AgentOverride, AgentProfile, AgentRuntimeConfig, AssetStore,
    AttemptEnd, CancelRunResponse, ComposedPromptPart, ComposedSystemPrompt, ContractError,
    ContractResult, ConversationMode, EphemeralEvent, EventPayload, EventStore,
    FieldValidationError, FlowConfigFile, FlowGraph, FlowId, FlowTemplateId, FlowValue,
    HarnessAdapter, HarnessCommandLine, HarnessDescriptor, HarnessId, HarnessRegistry, LabReviewId,
    LabRunRef, LibraryItemId, LibraryItemKind, LibrarySourceKind, LibrarySourceRecord,
    LibrarySourcesConfigFile, LocalServerProbe, LogStream, McpServerSpec, NewEvent,
    NodeExecutionSnapshot, NodeId, NodeKind, NodeRunStatus, OutputContract, OutputKind,
    OverrideLayer, PluginId, PluginRunKind, PluginState, Project, ProjectAgentOverride,
    ProjectFlowBinding, ProjectSettingsFile, PromptPartOrigin, QuotaStatus, RunDetailsResponse,
    RunEvent, RunEventSink, RunId, RunStatus, SessionId, StartRunResponse, StoredEvent, TokenUsage,
    ToolEndpoint, ToolGrantSet, TrialRunView, TurnId, ValidationDiagnostic, ValidationError,
    WorkspacePaths, WorktreeDriver, is_safe_relative_path,
    session_runtime::{
        CutRunReason, ExecutionLane, InvocationKind, PermitBypassReason, SessionGuardLimits,
    },
    traits::ExecutionPermitPool,
};
use flow_engine::{
    CoordinatorConfig, CoordinatorServices, EngineError, FlowCoordinator, InstalledPluginInput,
    LOCAL_MODEL_PREFIX, LibraryInjectionItem, PluginLayerInputs, PluginOverrides, PluginRunContext,
    ProjectAgentChanges, RunAgentChanges, RunFolder, ValidationContext, assemble_library_injection,
    asset_paths::{output_path_problem, resolve_output_path},
    asset_worker::{AgentKind, agent_kind},
    bind_flow_config, bind_flow_graph,
    branch_gate::QueueWaits,
    compose_system_prompt_with_runtime_parts,
    coordinator::{
        CutRunProbe, NodePermitFacts, PermitGatedHarness, RunCheckpoint, RunControls, RunEnd,
    },
    executors::{
        NodeKindKey, SubFlowExecutor, is_visual_only_kind, subflow::SUBFLOW_NEEDS_SESSION,
    },
    find_agents_blocked_by_local_server, label_plugin_skill_parts,
    library_inject::RunPlugin,
    library_scan::scan_library_tree,
    project_rules::{BriefAttachment, attach_files_to_briefs},
    resolve_agent, resolve_effective_plugins,
    session_engine::slice_compiler::ExternalTalk,
    trial_flow, validate_authored_flow, validate_flow, validate_flow_diagnostics,
    validate_step_diagnostics,
};
use flow_git_cas::{
    GitDeliveryDriver, IdentityEnv, list_leases_for_run, worktree::probe_git_workspace,
};
use flow_harnesses::{
    LOG_COALESCE_INTERVAL_MS, runner::LOCAL_MODEL_SERVER_URL_VAR, tool_transport::plan_tool_run,
};
use futures_util::future::BoxFuture;
use tokio::{
    sync::{Mutex, RwLock, Semaphore, broadcast, watch},
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    InvocationRunner,
    agent_configs::build_harness_overviews,
    agent_executor::{
        AgentExecutor, InvocationBridge, PlannedNode, ReworkMediaContext, SessionRunContext,
        apply_art_direction, apply_session_context_with_media, apply_talk_roster,
        grant_asset_tools, grant_question_asking, grant_step_app_tools, grant_talk_lines,
        plan_answer_only_peers, plan_nodes, refresh_main_parts, resolve_planned_asset_generation,
        resolve_planned_vision, set_system_prompts, talk_lines,
    },
    code_executor::CodeExecutor,
    concurrency_pool::GlobalConcurrencyPool,
    db::{DaemonDb, WorkspaceDb, now_unix_ms},
    error::{DaemonError, Spec002ApiError},
    event_store::{CompletedInvocationStream, WorkspaceEventStore},
    flow_configs::read_disabled_nodes_for_flow,
    folder_probe::{inspect_workspace_folder, probe_existing_workspace_folder},
    library_db::{InstalledPluginExclusions, LibraryConfigStore},
    library_fetch::walk_library_files,
    node_review_gates::NodeReviewHook,
    overrides_db::{ALL_AGENTS_SCOPE_KEY, merge_plugin_overrides},
    plugin_context::{
        ContextNode, ContextRun, PluginHold, PluginInFlight, SavedPluginLayers,
        pinned_plugin_context,
    },
    plugins_routes,
    projects_db::ProjectsDbError,
    projects_routes::{build_project_from_parts, default_workspace_record},
    recovery::CasCutProbe,
    replay_db::RunKeying,
    routes::HarnessDetectionCache,
    run_art::{materialize_run_art_dirs, project_art_direction, run_has_asset_node},
    session_storage::run_docs_snapshot,
    settings::read_local_model_server_url,
    trial_runs::{field_err, map_trial_bind_errors, start_trial_repo, store_trial_check},
    workspace_stores::{
        WorkspaceLookup, WorkspaceStore, WorkspaceStores, is_blank_or_relative_path,
        validate_workspace_dir, workspace_open_error,
    },
};

const CANCEL_WAIT_TIMEOUT_MS: u64 = 1_900;

struct RunMediaPrep {
    catalog: Option<flow_contracts::catalog::ModelCatalogOverridesFile>,
    rework: Option<ReworkMediaContext>,
    has_session_assets: bool,
}

/// Loads user catalog overrides and, for non-trial session runs, existing session catalog assets
/// plus open review comments for rework briefs. Boxed to keep `start_run`'s stack frame small.
fn prepare_run_media_context<'a>(
    data_dir: Option<&'a Path>,
    db: &'a WorkspaceDb,
    session: Option<&'a SessionRunContext>,
    is_trial: bool,
) -> BoxFuture<'a, RunMediaPrep> {
    Box::pin(async move {
        let catalog = match data_dir {
            Some(dir) => crate::catalog_routes::read_catalog(dir).await.ok(),
            None => None,
        };
        let Some(ctx) = session.filter(|_| !is_trial) else {
            return RunMediaPrep {
                catalog,
                rework: None,
                has_session_assets: false,
            };
        };
        let assets: Vec<flow_contracts::AssetCatalogRecord> = db
            .list_session_assets(&ctx.session_id, None, flow_contracts::ASSETS_IN_BRIEF_MAX)
            .await
            .map(|page| page.assets)
            .unwrap_or_default()
            .into_iter()
            .filter(|rec| {
                ctx.card
                    .as_ref()
                    .is_none_or(|c| rec.card_id.as_ref().is_none_or(|rc| rc == &c.id))
            })
            .collect();
        let has_session_assets = !assets.is_empty();
        let rework = if ctx.feedback.is_some() {
            let comments = match ctx.card.as_ref() {
                Some(card) => db
                    .list_review_comments(&ctx.session_id, &card.id)
                    .await
                    .unwrap_or_default(),
                None => {
                    let round = ctx.key_scope.as_ref().map_or(1, |k| k.round);
                    let step = crate::sessions_db::CommentSubject::Step {
                        turn_id: &ctx.turn_id,
                        round,
                    };
                    db.list_review_comments(&ctx.session_id, step)
                        .await
                        .unwrap_or_default()
                }
            };
            (!comments.is_empty() || assets.iter().any(|a| a.source_path.is_some())).then_some(
                ReworkMediaContext {
                    comments,
                    assets,
                    asset_generation: BTreeMap::new(),
                },
            )
        } else {
            None
        };
        RunMediaPrep {
            catalog,
            rework,
            has_session_assets,
        }
    })
}

/// Pure predicate returning `true` when `status` is a terminal run lifecycle state.
#[must_use]
pub const fn is_terminal_run_status(status: RunStatus) -> bool {
    match status {
        RunStatus::Queued | RunStatus::Running => false,
        RunStatus::Succeeded
        | RunStatus::Failed
        | RunStatus::Cancelled
        | RunStatus::Interrupted => true,
    }
}

/// Pure predicate returning `true` when `event` represents a terminal run transition.
#[must_use]
pub const fn is_terminal_run_event(event: &RunEvent) -> bool {
    match event {
        RunEvent::RunStateChanged { status, .. } => is_terminal_run_status(*status),
        RunEvent::NodeStateChanged { .. }
        | RunEvent::NodeTelemetry { .. }
        | RunEvent::NodeLogChunk { .. }
        | RunEvent::NodeOutputProduced { .. }
        | RunEvent::LoopBreakTriggered { .. }
        | RunEvent::NodeLogSealed { .. }
        | RunEvent::GuardWarning(_) => false,
    }
}

/// Pure predicate returning `true` when `stored` carries a terminal [`RunEvent`].
#[must_use]
pub const fn is_terminal_stored_run_event(stored: &StoredEvent) -> bool {
    match &stored.payload {
        EventPayload::Run(event) => is_terminal_run_event(event),
        EventPayload::Session(_) => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum StreamKey {
    Stdout,
    Stderr,
    System,
}

impl StreamKey {
    const fn from_stream(stream: LogStream) -> Self {
        match stream {
            LogStream::Stdout => Self::Stdout,
            LogStream::Stderr => Self::Stderr,
            LogStream::System => Self::System,
        }
    }

    const fn to_stream(self) -> LogStream {
        match self {
            Self::Stdout => LogStream::Stdout,
            Self::Stderr => LogStream::Stderr,
            Self::System => LogStream::System,
        }
    }
}

struct BufferedLogEntry {
    text: String,
    timestamp_unix_ms: u64,
}

/// Pure coalescing accumulator merging rapid `NodeLogChunk` events per `(node_id, stream)`.
#[derive(Default)]
pub struct LogCoalesceBuffer {
    order: Vec<(NodeId, StreamKey)>,
    entries: BTreeMap<(NodeId, StreamKey), BufferedLogEntry>,
}

impl LogCoalesceBuffer {
    /// Buffers a log chunk text slice for `(node_id, stream)`. Empty chunks are ignored.
    pub fn push(&mut self, node_id: NodeId, stream: LogStream, text: &str, timestamp_unix_ms: u64) {
        if text.is_empty() {
            return;
        }

        let key = (node_id, StreamKey::from_stream(stream));
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.text.push_str(text);
            entry.timestamp_unix_ms = timestamp_unix_ms;
        } else {
            self.order.push(key.clone());
            self.entries.insert(
                key,
                BufferedLogEntry {
                    text: text.to_owned(),
                    timestamp_unix_ms,
                },
            );
        }
    }

    /// Drains all buffered entries into coalesced [`RunEvent::NodeLogChunk`] frames in FIFO order.
    pub fn drain_events(&mut self, run_id: &RunId) -> Vec<RunEvent> {
        if self.order.is_empty() {
            return Vec::new();
        }

        let keys = std::mem::take(&mut self.order);
        let mut drained = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(entry) = self.entries.remove(&key) {
                drained.push(RunEvent::NodeLogChunk {
                    run_id: run_id.clone(),
                    node_id: key.0,
                    stream: key.1.to_stream(),
                    text: entry.text,
                    timestamp_unix_ms: entry.timestamp_unix_ms,
                });
            }
        }
        drained
    }

    /// Returns `true` when no log chunks are currently buffered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

struct EventPublisher {
    run_id: RunId,
    /// The session the run belongs to, stored on every run event so a session's stream has it.
    session_id: Option<flow_contracts::SessionId>,
    event_store: Arc<WorkspaceEventStore>,
    cancel: CancellationToken,
    record_failure: OnceLock<String>,
    buffer: Mutex<LogCoalesceBuffer>,
}

impl EventPublisher {
    fn new(
        run_id: RunId,
        session_id: Option<flow_contracts::SessionId>,
        event_store: Arc<WorkspaceEventStore>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            run_id,
            session_id,
            event_store,
            cancel,
            record_failure: OnceLock::new(),
            buffer: Mutex::new(LogCoalesceBuffer::default()),
        }
    }

    fn failure_reason(&self) -> Option<&str> {
        self.record_failure.get().map(String::as_str)
    }

    async fn buffer_log(
        &self,
        node_id: NodeId,
        stream: LogStream,
        text: &str,
        timestamp_unix_ms: u64,
    ) {
        let mut guard = self.buffer.lock().await;
        guard.push(node_id, stream, text, timestamp_unix_ms);
    }

    async fn flush_logs(&self) {
        let mut guard = self.buffer.lock().await;
        let frames = guard.drain_events(&self.run_id);
        if frames.is_empty() {
            return;
        }
        self.append_events(frames).await;
    }

    async fn flush_and_publish(&self, event: RunEvent) {
        let mut guard = self.buffer.lock().await;
        let mut to_send = guard.drain_events(&self.run_id);
        to_send.push(event);
        self.append_events(to_send).await;
    }

    async fn append_events(&self, events: Vec<RunEvent>) {
        // Once the record could not be written the run is being cancelled: more attempts would
        // only block the engine for the store's busy timeout on every remaining event.
        if self.record_failure.get().is_some() {
            return;
        }
        for event in events {
            let Err(first_err) = self
                .event_store
                .append(NewEvent::run(
                    self.run_id.clone(),
                    self.session_id.clone(),
                    event.clone(),
                ))
                .await
            else {
                continue;
            };
            tracing::warn!(
                run_id = %self.run_id,
                error = %first_err,
                "failed to persist run event; retrying once"
            );
            if let Err(retry_err) = self
                .event_store
                .append(NewEvent::run(
                    self.run_id.clone(),
                    self.session_id.clone(),
                    event,
                ))
                .await
            {
                let reason = format!("run event record could not be written: {retry_err}");
                tracing::error!(run_id = %self.run_id, error = %retry_err, "{reason}");
                let _ = self.record_failure.set(reason);
                self.cancel.cancel();
                break;
            }
        }
    }
}

/// The files the person attached at launch: a picture by its workspace CAS address, which the
/// node hands over as a read-only copy when it starts. The bytes decide, as in the upload: only
/// a stored PNG, JPEG, GIF or WebP is a picture, whatever kind the browser gave the file.
async fn launch_attachments(
    session: Option<&flow_contracts::Session>,
    assets: &dyn AssetStore,
) -> Vec<BriefAttachment> {
    let files = session.map_or(&[][..], crate::sessions_routes::attached_by_person);
    let mut attached = Vec::with_capacity(files.len());
    for file in files {
        let mut picture = file.hash.clone();
        if let Some(hash) = &picture
            && crate::run_media::stored_picture_mime(assets, hash)
                .await
                .is_none()
        {
            picture = None;
        }
        attached.push(BriefAttachment {
            name: file.name.clone(),
            picture,
        });
    }
    attached
}

fn default_node_snapshot(node_id: &NodeId, iteration: u32) -> NodeExecutionSnapshot {
    NodeExecutionSnapshot {
        node_id: node_id.clone(),
        status: NodeRunStatus::Pending,
        iteration,
        token_usage: TokenUsage::default(),
        quota_status: QuotaStatus::Healthy,
        break_reason: None,
        outputs: BTreeMap::new(),
        log_asset: None,
        error: None,
        composed_prompt: None,
    }
}

struct RunProjection {
    total_tokens: TokenUsage,
    terminal_timestamp_ms: Option<u64>,
    current_iteration: BTreeMap<NodeId, u32>,
    composed_prompts: BTreeMap<NodeId, ComposedSystemPrompt>,
    nodes: BTreeMap<(NodeId, u32), NodeExecutionSnapshot>,
}

impl RunProjection {
    fn from_flow(flow: &FlowGraph) -> Self {
        let mut current_iteration = BTreeMap::new();
        let mut nodes = BTreeMap::new();
        for node in &flow.nodes {
            if is_visual_only_kind(&node.kind) {
                continue;
            }
            current_iteration.insert(node.id.clone(), 0);
            nodes.insert((node.id.clone(), 0), default_node_snapshot(&node.id, 0));
        }
        Self {
            total_tokens: TokenUsage::default(),
            terminal_timestamp_ms: None,
            current_iteration,
            composed_prompts: BTreeMap::new(),
            nodes,
        }
    }

    fn set_composed_prompts(&mut self, prompts: BTreeMap<NodeId, ComposedSystemPrompt>) {
        for ((nid, _), snap) in &mut self.nodes {
            snap.composed_prompt = prompts.get(nid).cloned();
        }
        self.composed_prompts = prompts;
    }

    fn entry_for_iteration_mut(
        &mut self,
        node_id: &NodeId,
        iteration: u32,
    ) -> &mut NodeExecutionSnapshot {
        self.current_iteration.insert(node_id.clone(), iteration);
        self.nodes
            .entry((node_id.clone(), iteration))
            .or_insert_with(|| {
                let mut snap = default_node_snapshot(node_id, iteration);
                snap.composed_prompt = self.composed_prompts.get(node_id).cloned();
                snap
            })
    }

    fn entry_current_mut(&mut self, node_id: &NodeId) -> &mut NodeExecutionSnapshot {
        let iteration = self.current_iteration.get(node_id).copied().unwrap_or(0);
        self.entry_for_iteration_mut(node_id, iteration)
    }

    fn reconcile_final_node(&mut self, snapshot: &NodeExecutionSnapshot) -> NodeExecutionSnapshot {
        let recorded_total: u64 = self
            .nodes
            .iter()
            .filter(|((id, _), _)| id == &snapshot.node_id)
            .map(|(_, s)| s.token_usage.total())
            .sum();
        let entry = self.entry_for_iteration_mut(&snapshot.node_id, snapshot.iteration);
        entry.status = snapshot.status;
        if recorded_total == 0 {
            entry.token_usage = snapshot.token_usage;
        }
        entry.quota_status = snapshot.quota_status.clone();
        if snapshot.break_reason.is_some() {
            entry.break_reason = snapshot.break_reason.clone();
        }
        if !snapshot.outputs.is_empty() {
            entry.outputs = snapshot.outputs.clone();
        }
        if snapshot.log_asset.is_some() {
            entry.log_asset = snapshot.log_asset.clone();
        }
        if snapshot.composed_prompt.is_some() {
            entry.composed_prompt = snapshot.composed_prompt.clone();
        }
        entry.error = snapshot.error.clone();
        entry.clone()
    }
}

type SessionUnitScope = (
    TurnId,
    Option<flow_contracts::CardId>,
    FlowGraph,
    BTreeMap<NodeId, std::collections::BTreeSet<NodeId>>,
);

/// [`RunEventSink`] implementation combining 30 Hz log coalescing, SQLite projection updates,
/// and commit-before-broadcast durable event publishing via [`WorkspaceEventStore`].
pub struct DaemonEventSink {
    db: WorkspaceDb,
    projection: Mutex<RunProjection>,
    publisher: Arc<EventPublisher>,
    deferred_succeeded: AtomicBool,
    session_unit: Option<SessionUnitScope>,
    loop_seen: Mutex<BTreeMap<NodeId, u32>>,
}

impl DaemonEventSink {
    /// `session_id` is the session the run belongs to, when it belongs to one.
    fn new(
        run_id: RunId,
        session_id: Option<flow_contracts::SessionId>,
        flow: &FlowGraph,
        db: WorkspaceDb,
        cancel: CancellationToken,
    ) -> Self {
        let event_store = Arc::clone(db.event_store());
        Self {
            db,
            projection: Mutex::new(RunProjection::from_flow(flow)),
            publisher: Arc::new(EventPublisher::new(run_id, session_id, event_store, cancel)),
            deferred_succeeded: AtomicBool::new(false),
            session_unit: None,
            loop_seen: Mutex::new(BTreeMap::new()),
        }
    }

    async fn set_composed_prompts(&self, prompts: BTreeMap<NodeId, ComposedSystemPrompt>) {
        self.projection.lock().await.set_composed_prompts(prompts);
    }

    fn take_deferred_succeeded(&self) -> bool {
        self.deferred_succeeded.swap(false, Ordering::AcqRel)
    }

    async fn publish_event(&self, event: RunEvent) {
        self.publisher.flush_and_publish(event).await;
    }

    fn event_write_failure(&self) -> Option<&str> {
        self.publisher.failure_reason()
    }

    async fn total_tokens(&self) -> TokenUsage {
        self.projection.lock().await.total_tokens
    }

    /// Records token usage spent by a node invocation that ended cleanly as `Cancelled` (such as an
    /// `ask_user` round) before the coordinator skipped normal `NodeExecutionResult` telemetry.
    pub async fn record_cancelled_node_tokens(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        iteration: u32,
        token_usage: TokenUsage,
    ) {
        if token_usage.total() == 0 {
            return;
        }
        let run_tokens = self.total_tokens().await.saturating_add(&token_usage);
        self.emit(RunEvent::NodeTelemetry {
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            iteration,
            token_usage,
            run_tokens,
            quota_status: QuotaStatus::Healthy,
        })
        .await;
    }

    /// Flushes any buffered log chunks immediately.
    pub async fn flush_logs(&self) {
        self.publisher.flush_logs().await;
    }

    fn spawn_coalesce_flusher(&self, stop: CancellationToken) -> tokio::task::JoinHandle<()> {
        let publisher = Arc::clone(&self.publisher);
        let period = Duration::from_millis(LOG_COALESCE_INTERVAL_MS.max(1));

        tokio::spawn(async move {
            let mut ticker = tokio::time::interval_at(Instant::now() + period, period);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);

            loop {
                tokio::select! {
                    biased;
                    () = stop.cancelled() => {
                        publisher.flush_logs().await;
                        break;
                    }
                    _ = ticker.tick() => {
                        publisher.flush_logs().await;
                    }
                }
            }
        })
    }

    async fn recorded_terminal_timestamp(&self) -> Option<u64> {
        self.projection.lock().await.terminal_timestamp_ms
    }

    async fn reconcile_final_node(&self, run_id: &RunId, snapshot: &NodeExecutionSnapshot) {
        let reconciled = {
            let mut proj = self.projection.lock().await;
            proj.reconcile_final_node(snapshot)
        };
        if let Err(err) = self.db.upsert_node_run(run_id, &reconciled).await {
            tracing::warn!(
                %run_id,
                node_id = %reconciled.node_id,
                error = %err,
                "failed to reconcile final node snapshot"
            );
        }
    }

    async fn persist_event(&self, event: &RunEvent) {
        match event {
            RunEvent::RunStateChanged {
                run_id,
                status,
                timestamp_unix_ms,
                error,
            } => {
                if is_terminal_run_status(*status) {
                    let total_tokens = {
                        let mut proj = self.projection.lock().await;
                        proj.terminal_timestamp_ms = Some(*timestamp_unix_ms);
                        proj.total_tokens
                    };
                    if let Err(err) = self
                        .db
                        .update_run_terminal(
                            run_id,
                            *status,
                            *timestamp_unix_ms,
                            total_tokens,
                            error.as_deref(),
                            None,
                        )
                        .await
                    {
                        tracing::warn!(%run_id, error = %err, "failed to persist terminal run status");
                    }
                } else if let Err(err) = self
                    .db
                    .update_run_status(run_id, *status, error.as_deref())
                    .await
                {
                    tracing::warn!(%run_id, error = %err, "failed to persist run status transition");
                }
            }
            RunEvent::NodeStateChanged {
                run_id,
                node_id,
                status,
                iteration,
                timestamp_unix_ms: _,
                error,
                invocation_id: _,
            } => {
                let snapshot = {
                    let mut proj = self.projection.lock().await;
                    let entry = proj.entry_for_iteration_mut(node_id, *iteration);
                    entry.status = *status;
                    entry.error = match status {
                        NodeRunStatus::Running => None,
                        NodeRunStatus::Pending
                        | NodeRunStatus::Succeeded
                        | NodeRunStatus::Skipped
                        | NodeRunStatus::Failed
                        | NodeRunStatus::Cancelled
                        | NodeRunStatus::RolledBack => error.clone(),
                    };
                    entry.clone()
                };
                if let Err(err) = self.db.upsert_node_run(run_id, &snapshot).await {
                    tracing::warn!(%run_id, %node_id, error = %err, "failed to persist node state");
                }
            }
            RunEvent::NodeTelemetry {
                run_id,
                node_id,
                iteration,
                token_usage,
                run_tokens,
                quota_status,
            } => {
                let snapshot = {
                    let mut proj = self.projection.lock().await;
                    proj.total_tokens = *run_tokens;
                    let entry = proj.entry_for_iteration_mut(node_id, *iteration);
                    entry.token_usage = entry.token_usage.saturating_add(token_usage);
                    entry.quota_status = quota_status.clone();
                    entry.clone()
                };
                if let Err(err) = self.db.upsert_node_run(run_id, &snapshot).await {
                    tracing::warn!(%run_id, %node_id, error = %err, "failed to persist node telemetry");
                }
                if let Err(err) = self.db.update_run_tokens(run_id, *run_tokens).await {
                    tracing::warn!(%run_id, error = %err, "failed to persist run token usage");
                }
            }
            RunEvent::NodeOutputProduced {
                run_id,
                node_id,
                port_id,
                value,
            } => {
                let snapshot = {
                    let mut proj = self.projection.lock().await;
                    let entry = proj.entry_current_mut(node_id);
                    entry.outputs.insert(port_id.clone(), value.clone());
                    entry.clone()
                };
                if let Err(err) = self.db.upsert_node_run(run_id, &snapshot).await {
                    tracing::warn!(%run_id, %node_id, error = %err, "failed to persist node output");
                }
            }
            RunEvent::LoopBreakTriggered {
                run_id,
                node_id,
                iteration,
                reason,
                rolled_back_to_ref: _,
            } => {
                let snapshot = {
                    let mut proj = self.projection.lock().await;
                    let entry = proj.entry_for_iteration_mut(node_id, *iteration);
                    entry.break_reason = Some(reason.clone());
                    entry.clone()
                };
                if let Err(err) = self.db.upsert_node_run(run_id, &snapshot).await {
                    tracing::warn!(%run_id, %node_id, error = %err, "failed to persist loop break reason");
                }
            }
            RunEvent::NodeLogSealed {
                run_id,
                node_id,
                log_asset,
            } => {
                let snapshot = {
                    let mut proj = self.projection.lock().await;
                    let entry = proj.entry_current_mut(node_id);
                    entry.log_asset = Some(log_asset.clone());
                    entry.clone()
                };
                if let Err(err) = self.db.upsert_node_run(run_id, &snapshot).await {
                    tracing::warn!(%run_id, %node_id, error = %err, "failed to persist sealed log asset");
                }
            }
            RunEvent::NodeLogChunk { .. } | RunEvent::GuardWarning(_) => {}
        }
    }
}

#[async_trait]
impl RunEventSink for DaemonEventSink {
    async fn emit(&self, event: RunEvent) {
        if let RunEvent::NodeLogChunk {
            node_id,
            stream,
            text,
            timestamp_unix_ms,
            ..
        } = event
        {
            self.publisher
                .buffer_log(node_id, stream, &text, timestamp_unix_ms)
                .await;
            return;
        }

        if self.publisher.failure_reason().is_none()
            && let RunEvent::RunStateChanged {
                status: RunStatus::Succeeded,
                timestamp_unix_ms,
                ..
            } = event
        {
            self.projection.lock().await.terminal_timestamp_ms = Some(timestamp_unix_ms);
            self.deferred_succeeded.store(true, Ordering::Release);
            return;
        }

        let mut event = event;
        if let Some(reason) = self.publisher.failure_reason()
            && let RunEvent::RunStateChanged { status, error, .. } = &mut event
            && matches!(status, RunStatus::Cancelled | RunStatus::Succeeded)
        {
            *status = RunStatus::Failed;
            *error = Some(reason.to_owned());
        }

        self.persist_event(&event).await;
        self.publisher.flush_and_publish(event.clone()).await;
        emit_derived_session(&self.publisher, &self.session_unit, &self.loop_seen, &event).await;
    }
}

async fn emit_derived_session(
    p: &EventPublisher,
    unit: &Option<SessionUnitScope>,
    loop_seen: &Mutex<BTreeMap<NodeId, u32>>,
    event: &RunEvent,
) {
    let (Some(sid), Some((turn_id, card_id, flow, loop_bodies))) = (&p.session_id, unit) else {
        return;
    };
    let kind_of = |id: &NodeId| flow.nodes.iter().find(|n| &n.id == id).map(|n| &n.kind);
    let is_loop = |id: &NodeId| matches!(kind_of(id), Some(NodeKind::LoopController { .. }));
    let work = |id: &NodeId| {
        kind_of(id).is_some_and(|k| {
            !is_visual_only_kind(k)
                && !matches!(k, NodeKind::Input { .. } | NodeKind::LoopController { .. })
        })
    };
    let mut out = Vec::new();
    if let RunEvent::NodeStateChanged {
        run_id,
        node_id,
        status: NodeRunStatus::Running,
        iteration,
        ..
    } = event
        && *iteration >= 1
        && work(node_id)
    {
        let mut seen = loop_seen.lock().await;
        for l in &flow.nodes {
            if let NodeKind::LoopController { policy } = &l.kind
                && loop_bodies
                    .get(&l.id)
                    .is_some_and(|body| body.contains(node_id))
            {
                let cur = seen.entry(l.id.clone()).or_insert(0);
                if *iteration > *cur {
                    *cur = *iteration;
                    out.push(flow_contracts::SessionEvent::LoopIteration {
                        run_id: run_id.clone(),
                        loop_id: l.id.clone(),
                        card_id: card_id.clone(),
                        iteration: *iteration,
                        max_iterations: policy.max_iterations.get(),
                    });
                }
            }
        }
    } else if let RunEvent::NodeOutputProduced {
        run_id,
        node_id,
        port_id,
        value,
    } = event
        && !matches!(value, FlowValue::Skip)
    {
        let up = node_id
            .as_str()
            .strip_prefix("entry__")
            .and_then(|r| r.split_once("__"));
        let Some(from_node) = work(node_id)
            .then(|| node_id.clone())
            .or_else(|| Some(NodeId::new(up?.0)))
        else {
            return;
        };
        let raw = serde_json::to_string(value).unwrap_or_default();
        let preview = crate::event_store::preview_240(raw.trim_matches('"'));
        let cont = flow_contracts::ports::LOOP_CONTINUE;
        for e in &flow.edges {
            let fwd = e.kind == flow_contracts::EdgeKind::Forward
                && e.interaction != Some(flow_contracts::EdgeInteraction::Conversation);
            if &e.source_node != node_id || &e.source_port != port_id || !fwd {
                continue;
            }
            let targets: Vec<_> = if is_loop(&e.target_node) {
                flow.edges
                    .iter()
                    .filter(|c| {
                        c.source_node == e.target_node
                            && c.source_port.as_str() == cont
                            && work(&c.target_node)
                    })
                    .map(|c| c.target_node.clone())
                    .collect()
            } else {
                work(&e.target_node)
                    .then(|| e.target_node.clone())
                    .into_iter()
                    .collect()
            };
            for to_node in targets {
                out.push(flow_contracts::SessionEvent::HandoffSent {
                    run_id: run_id.clone(),
                    from_node: from_node.clone(),
                    to_node,
                    card_id: card_id.clone(),
                    mode: e.handoff_mode.unwrap_or_default(),
                    preview: preview.clone(),
                });
            }
        }
    }
    let sc = (Some(&p.run_id), Some(turn_id), card_id.as_ref());
    for se in out {
        let _ = p
            .event_store
            .append(crate::event_store::scoped_ev(sid, sc, se))
            .await;
    }
}

/// Active run handle tracked by [`RunManager`].
pub struct ActiveRunHandle {
    pub cancel: CancellationToken,
    /// A session's pause: the run starts no new node and its running nodes finish.
    pause_drain: CancellationToken,
    /// Stop now cut it: its unit runs again once the session resumes.
    stop_now: Arc<AtomicBool>,
    /// The driver already read how it ended, so nothing is kept once it is removed.
    end_read: AtomicBool,
    session_id: Option<flow_contracts::SessionId>,
    done_rx: watch::Receiver<bool>,
    active: Arc<AtomicBool>,
    workspace_root: PathBuf,
    workspace_db: WorkspaceDb,
    worktree_driver: Arc<dyn WorktreeDriver>,
    /// The CLI and agent of each of its agent nodes (FTR-METER).
    clis: Vec<(HarnessId, AgentId)>,
}

impl ActiveRunHandle {
    /// Stop now cut it, or a pause drained it without another cancel.
    fn attempt_end(&self) -> Option<AttemptEnd> {
        if self.stop_now.load(Ordering::SeqCst) {
            Some(AttemptEnd::StopNow)
        } else if self.cancel.is_cancelled() {
            None
        } else {
            self.pause_drain
                .is_cancelled()
                .then_some(AttemptEnd::Drained)
        }
    }
}

/// Subscription returned to WebSocket handlers connecting to a run's durable event stream.
pub struct RunSubscription {
    pub event_store: Arc<WorkspaceEventStore>,
    pub broadcast_rx: broadcast::Receiver<StoredEvent>,
    pub done_rx: Option<watch::Receiver<bool>>,
}

struct DoneGuard {
    done_tx: watch::Sender<bool>,
    active: Arc<AtomicBool>,
}

impl Drop for DoneGuard {
    fn drop(&mut self) {
        self.active.store(false, Ordering::SeqCst);
        let _ = self.done_tx.send(true);
    }
}

/// Where a session step's run picks up ([`RunManager::start_run_picking_up`]).
pub enum PickUp {
    /// From the beginning.
    Start,
    /// From the run it replaces, which was cut, drained or stopped with the app: that run's
    /// whole checkpoint ([`crate::recovery::run_checkpoint`]). Nothing is planned.
    Cut(RunCheckpoint),
    /// After the attempt before it failed without being cut: from the recorded nodes whose
    /// answer still holds ([`RunKeying::plan_after_failure`]), else from the beginning.
    AfterFailure,
}

/// Unified input accepted by [`RunManager::start_run`] across both `POST /api/flows/{id}/runs`
/// and `POST /api/projects/{id}/flows/{flow}/runs`.
#[allow(clippy::large_enum_variant)]
pub enum RunLaunch {
    Graph {
        flow: FlowGraph,
        workspace_root: Option<PathBuf>,
        /// Set when a session runs one of its steps; `None` for a plain flow run.
        session: Option<SessionRunContext>,
    },
    Config {
        config: FlowConfigFile,
        workspace_root: PathBuf,
        brief: String,
    },
    Trial {
        agent_id: AgentId,
        workspace_root: PathBuf,
        brief: String,
        /// Runs this profile under `agent_id` instead of the saved agent (a Prompt Lab variant
        /// or judge); the saved agent is never written.
        agent: Option<Box<AgentProfile>>,
        /// The Prompt Lab cell it runs for: it takes a place from the pool like any run.
        lab: Option<LabRunRef>,
        /// The Prompt Lab review it runs for: it takes a place from the pool as a lab run does.
        /// Never set together with `lab`.
        review: Option<LabReviewId>,
    },
}

/// Error returned by [`RunManager::start_run`], converting into [`DaemonError`] or [`Spec002ApiError`].
#[derive(Debug)]
pub enum StartRunError {
    Daemon(DaemonError),
    Spec002(Spec002ApiError),
    WorkspaceOpen(PathBuf, DaemonError),
    Diagnostics {
        validation_errors: Vec<ValidationError>,
        fields: Vec<FieldValidationError>,
    },
}

impl From<DaemonError> for StartRunError {
    fn from(err: DaemonError) -> Self {
        Self::Daemon(err)
    }
}

impl From<ProjectsDbError> for StartRunError {
    fn from(err: ProjectsDbError) -> Self {
        Self::Daemon(DaemonError::Database(err.to_string()))
    }
}

impl From<StartRunError> for DaemonError {
    fn from(err: StartRunError) -> Self {
        match err {
            StartRunError::Daemon(d) | StartRunError::WorkspaceOpen(_, d) => d,
            StartRunError::Spec002(api) => Self::Unprocessable(api.0.detail),
            StartRunError::Diagnostics {
                validation_errors,
                fields,
            } => {
                if !validation_errors.is_empty() && fields.len() == validation_errors.len() {
                    Self::Validation(validation_errors)
                } else {
                    Self::FieldValidation(fields)
                }
            }
        }
    }
}

impl From<StartRunError> for Spec002ApiError {
    fn from(err: StartRunError) -> Self {
        match err {
            StartRunError::Spec002(api) => api,
            StartRunError::WorkspaceOpen(root, source) => workspace_open_error(&root, source),
            StartRunError::Daemon(d) => Self::from(d),
            StartRunError::Diagnostics { fields, .. } => {
                let detail = fields.first().map_or_else(
                    || "Flow validation failed".to_owned(),
                    |f| f.message.clone(),
                );
                Self::unprocessable(detail, fields)
            }
        }
    }
}

#[derive(Default)]
struct RunRegistry {
    handles: HashMap<RunId, ActiveRunHandle>,
    /// How the session runs that ended by stop now or a pause drain ended, until read.
    ended: HashMap<RunId, AttemptEnd>,
}

/// Manages active flow runs, per-workspace store resolution, event replay buffers, 30 Hz
/// coalescing sinks, and cancellation.
pub struct RunManager {
    permits: Arc<GlobalConcurrencyPool>,
    daemon_db: DaemonDb,
    workspaces: Arc<WorkspaceStores>,
    invocation_runner: InvocationRunner,
    harness_registry: Arc<dyn HarnessRegistry>,
    detection_cache: HarnessDetectionCache,
    registry: Arc<RwLock<RunRegistry>>,
    /// The daemon is stopping: runs end because of it, not because their work did.
    stopping: Arc<AtomicBool>,
    /// One place per workspace that is not a Git repository: its runs share the folder.
    serial: std::sync::Mutex<HashMap<PathBuf, Arc<tokio::sync::Semaphore>>>,
    /// The session chat replies in flight, cut by Stop now and Cancel of their session.
    coordinator_runs: crate::coordinator_runner::CoordinatorRuns,
    /// Starts the child sessions of flow steps; weak, since it holds the app's state.
    pub(crate) subflows: OnceLock<Weak<crate::subflow_driver::SubFlowDriver>>,
}

/// Lets one agent process or code node of a workspace that is not a Git repository work at a
/// time, across all of its runs; gates and holds take no place. Like a wait for a permit, a
/// stop or a pause drain takes a node out of the line before it starts (it never ran, so it is
/// not cut), and the time it waited does not count toward its loop's timeout.
struct Serial<T: ?Sized> {
    inner: Arc<T>,
    /// One line per shared folder, taken in one order by every run, so none waits on another
    /// holding a line it waits for.
    lanes: Vec<Arc<Semaphore>>,
    waits: Arc<QueueWaits>,
}

impl<T: ?Sized> Serial<T> {
    async fn turn(
        &self,
        node: &NodeId,
        cancel: &CancellationToken,
    ) -> ContractResult<Vec<tokio::sync::SemaphorePermit<'_>>> {
        let asked = std::time::Instant::now();
        let mut turns = Vec::with_capacity(self.lanes.len());
        for lane in &self.lanes {
            let turn = tokio::select! {
                biased;
                () = cancel.cancelled() => None,
                () = self.waits.drained() => None,
                turn = lane.acquire() => Some(turn),
            };
            let Some(turn) = turn else {
                self.waits.leave_line(node);
                return Err(ContractError::Cancelled);
            };
            turns.push(turn.map_err(|e| ContractError::Other(e.to_string()))?);
        }
        self.waits.record(node, asked, std::time::Instant::now());
        Ok(turns)
    }
}

#[async_trait]
impl HarnessAdapter for Serial<dyn HarnessAdapter> {
    async fn execute(
        &self,
        req: flow_contracts::HarnessRequest,
        log_tx: tokio::sync::mpsc::Sender<flow_contracts::RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<flow_contracts::HarnessOutcome> {
        let _turn = self.turn(&req.node_id, &cancel).await?;
        self.inner.execute(req, log_tx, cancel).await
    }
}

#[async_trait]
impl flow_contracts::NodeExecutor for Serial<dyn flow_contracts::NodeExecutor> {
    async fn execute(
        &self,
        req: flow_contracts::NodeExecutionRequest,
    ) -> ContractResult<flow_contracts::NodeExecutionResult> {
        let _turn = self.turn(&req.node.id, &req.cancel).await?;
        self.inner.execute(req).await
    }
}

fn root_path_validation_error(code: &str, message: String) -> StartRunError {
    StartRunError::Spec002(Spec002ApiError::unprocessable(
        message.clone(),
        vec![FieldValidationError {
            field: "root_path".to_owned(),
            code: code.to_owned(),
            message,
        }],
    ))
}

fn plain_graph_disabled_ids(
    flow: &FlowGraph,
    disabled_nodes: &BTreeSet<NodeId>,
) -> BTreeSet<NodeId> {
    flow.nodes
        .iter()
        .filter(|n| {
            let ui = n.ui_meta.as_ref();
            let ov_off = matches!(
                &n.kind,
                NodeKind::Agent {
                    overrides: Some(ov),
                    ..
                } if ov.enabled == Some(false)
            );
            disabled_nodes.contains(&n.id)
                || ov_off
                || ui.is_some_and(|m| {
                    m.enabled == Some(false)
                        || (m.override_patch.as_ref()).is_some_and(|o| o.enabled == Some(false))
                })
        })
        .map(|n| n.id.clone())
        .collect()
}

fn plain_config_disabled_ids(
    config: &FlowConfigFile,
    disabled_nodes: &BTreeSet<NodeId>,
) -> BTreeSet<NodeId> {
    let agent_off = config
        .agents
        .iter()
        .filter(|a| {
            disabled_nodes.contains(&a.node_id)
                || a.enabled == Some(false)
                || a.overrides
                    .as_ref()
                    .is_some_and(|o| o.enabled == Some(false))
                || (a.override_patch.as_ref()).is_some_and(|o| o.enabled == Some(false))
        })
        .map(|a| a.node_id.clone());
    let code_off = config
        .code_nodes
        .iter()
        .flatten()
        .filter(|c| disabled_nodes.contains(&c.node_id) || c.enabled == Some(false))
        .map(|c| c.node_id.clone());
    let router_off = config
        .routers
        .iter()
        .flatten()
        .filter(|r| disabled_nodes.contains(&r.node_id) || r.enabled == Some(false))
        .map(|r| r.node_id.clone());
    disabled_nodes
        .iter()
        .cloned()
        .chain(agent_off)
        .chain(code_off)
        .chain(router_off)
        .collect()
}

/// Why a plain run of a flow (outside a session) does not start: it asks no one and narrows
/// nothing, so a flow with a step or review node that waits for the person, or a step that
/// takes less than all of a value, runs only as a session. `None` for a session's run and any
/// other flow.
fn plain_run_refusal(launch: &RunLaunch, disabled_nodes: &BTreeSet<NodeId>) -> Option<String> {
    const WAITS_MSG: &str = "This flow has a step that waits for you. Start it as a session.";
    const ROUNDS_MSG: &str =
        "This flow hands work on to its next round or talks back. Start it as a session.";
    let (steps, has_human_review, runs_flow, waits_forever) = match launch {
        RunLaunch::Graph {
            flow,
            session: None,
            ..
        } => {
            let steps = flow
                .ui_meta
                .as_ref()
                .map_or(&[][..], |m| m.turns.as_slice());
            let off = plain_graph_disabled_ids(flow, disabled_nodes);
            let review = flow.nodes.iter().any(|n| {
                !off.contains(&n.id)
                    && n.ui_meta.as_ref().and_then(|m| m.gate_role)
                        == Some(flow_contracts::FlowGateRole::HumanReview)
            });
            let runs_flow = (flow.nodes.iter())
                .any(|n| !off.contains(&n.id) && matches!(n.kind, NodeKind::SubFlow { .. }));
            let on = |e: &&flow_contracts::FlowEdge| {
                e.kind == flow_contracts::EdgeKind::Forward
                    && !off.contains(&e.source_node)
                    && !off.contains(&e.target_node)
            };
            let links: Vec<_> = (flow.edges.iter().filter(on))
                .map(|e| {
                    (
                        &e.source_node,
                        &e.target_node,
                        e.interaction.unwrap_or_default(),
                    )
                })
                .collect();
            let waits = flow_engine::plain_run_waits_forever(&links);
            (steps, review, runs_flow, waits)
        }
        RunLaunch::Config { config, .. } => {
            let off = plain_config_disabled_ids(config, disabled_nodes);
            let review = config.agents.iter().any(|a| {
                !off.contains(&a.node_id)
                    && a.gate_role == Some(flow_contracts::FlowGateRole::HumanReview)
            });
            let runs_flow = (config.subflow_nodes.iter().flatten())
                .any(|s| s.enabled != Some(false) && !off.contains(&s.node_id));
            let on = |c: &&flow_contracts::FlowConnectionDef| {
                c.kind == flow_contracts::EdgeKind::Forward
                    && !off.contains(&c.from_node)
                    && !off.contains(&c.to_node)
            };
            let links: Vec<_> = (config.connections.iter().filter(on))
                .map(|c| (&c.from_node, &c.to_node, c.interaction))
                .collect();
            let waits = flow_engine::plain_run_waits_forever(&links);
            (config.turns.as_slice(), review, runs_flow, waits)
        }
        RunLaunch::Graph {
            session: Some(_), ..
        }
        | RunLaunch::Trial { .. } => (&[][..], false, false, false),
    };
    // A flow step's child needs a session to be its parent.
    if runs_flow {
        return Some(SUBFLOW_NEEDS_SESSION.to_owned());
    }
    // Only a session's rounds and conversations take what a next-round link or a talk back
    // hands on: a plain run would wait for it for good.
    if waits_forever {
        return Some(ROUNDS_MSG.to_owned());
    }
    if has_human_review || steps.iter().any(flow_contracts::FlowTurnDef::waits_for_me) {
        return Some(WAITS_MSG.to_owned());
    }
    let narrows = |s: &&flow_contracts::FlowTurnDef| {
        let mut entries = s.inputs.iter().flatten();
        entries.any(|i| !matches!(i, flow_contracts::StepInputDef::Whole { .. }))
    };
    steps.iter().find(narrows).map(|s| {
        format!(
            "Step '{}' takes only part of what it is handed. Start it as a session.",
            s.title
        )
    })
}

fn is_legacy_unauthored_only_code(code: &str) -> bool {
    matches!(
        code,
        "missing_start_node"
            | "missing_node_turn"
            | "invalid_verdict_source"
            | "non_exhaustive_conditional_branches"
    )
}

fn diagnostic_to_validation_error(
    diag: &ValidationDiagnostic,
    flow: &FlowGraph,
) -> Option<ValidationError> {
    match diag.code.as_str() {
        "agent_not_chosen" => diag
            .node_id
            .clone()
            .map(|node_id| ValidationError::AgentNotChosen { node_id }),
        "unknown_agent" => diag.node_id.clone().map(|node_id| {
            let agent_id = flow
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .and_then(|n| match &n.kind {
                    NodeKind::Agent {
                        agent_id: Some(id), ..
                    } => Some(id.clone()),
                    NodeKind::Start {}
                    | NodeKind::End {}
                    | NodeKind::Input { .. }
                    | NodeKind::Code { .. }
                    | NodeKind::Agent { agent_id: None, .. }
                    | NodeKind::Harness { .. }
                    | NodeKind::LoopController { .. }
                    | NodeKind::Router { .. }
                    | NodeKind::SubFlow { .. } => None,
                })
                .unwrap_or_else(|| AgentId::new(""));
            ValidationError::UnknownAgent { node_id, agent_id }
        }),
        "duplicate_node_id" => diag
            .node_id
            .clone()
            .map(|node_id| ValidationError::DuplicateNodeId { node_id }),
        "duplicate_edge_id" => diag
            .edge_id
            .clone()
            .map(|edge_id| ValidationError::DuplicateEdgeId { edge_id }),
        "invalid_end_connection" => diag
            .edge_id
            .clone()
            .zip(diag.node_id.clone())
            .map(|(edge_id, node_id)| ValidationError::InvalidEndConnection { edge_id, node_id }),
        "unguarded_cycle" => diag
            .node_id
            .clone()
            .map(|node_id| ValidationError::UnguardedCycle {
                nodes: vec![node_id],
            }),
        "raw_command_node" => diag
            .node_id
            .clone()
            .map(|node_id| ValidationError::RawCommandNode { node_id }),
        _ => None,
    }
}

fn diagnostic_to_field_error(diag: ValidationDiagnostic) -> FieldValidationError {
    let field = diag
        .node_id
        .as_ref()
        .map(|id| format!("nodes.{id}"))
        .or_else(|| diag.edge_id.as_ref().map(|id| format!("edges.{id}")))
        .or_else(|| diag.turn_id.as_ref().map(|id| format!("turns.{id}")))
        .or_else(|| diag.loop_id.as_ref().map(|id| format!("loops.{id}")))
        .unwrap_or_else(|| "graph".to_owned());
    FieldValidationError {
        field,
        code: diag.code,
        message: diag.message,
    }
}

async fn validate_run_workspace(
    raw: &Path,
    data_dir: Option<&Path>,
) -> Result<WorkspacePaths, StartRunError> {
    if is_blank_or_relative_path(raw) {
        return Err(root_path_validation_error(
            "invalid_directory",
            format!(
                "workspace folder '{}' must be an explicit absolute directory path",
                raw.display()
            ),
        ));
    }
    let workspace = validate_workspace_dir(raw, data_dir)
        .await
        .map_err(|err| root_path_validation_error("invalid_directory", err.to_string()))?;
    let inspected = inspect_workspace_folder(&workspace.workspace_root)
        .await
        .map_err(|err| {
            StartRunError::Spec002(Spec002ApiError::unprocessable(
                err.message.clone(),
                vec![err],
            ))
        })?;
    if !inspected.is_writable_on_disk {
        return Err(root_path_validation_error(
            "folder_not_writable",
            format!(
                "workspace folder '{}' is not writable on disk",
                inspected.canonical_path.display()
            ),
        ));
    }
    Ok(workspace)
}

impl RunManager {
    /// Returns the workspace DB and optional session ID for a currently active run.
    pub async fn active_run_context(
        &self,
        run_id: &RunId,
    ) -> Option<(WorkspaceDb, Option<SessionId>)> {
        let reg = self.registry.read().await;
        reg.handles
            .get(run_id)
            .map(|h| (h.workspace_db.clone(), h.session_id.clone()))
    }

    /// The CLIs the runs going on now use: each with the run's session and the agent on it.
    pub async fn active_clis(&self) -> Vec<(HarnessId, Option<SessionId>, AgentId)> {
        let reg = self.registry.read().await;
        (reg.handles.values())
            .flat_map(|h| {
                (h.clis.iter())
                    .map(|(cli, agent)| (cli.clone(), h.session_id.clone(), agent.clone()))
            })
            .collect()
    }

    /// Returns the set of currently active run IDs managed by this daemon.
    pub async fn active_run_ids(&self) -> BTreeSet<RunId> {
        let reg = self.registry.read().await;
        reg.handles.keys().cloned().collect()
    }

    /// Creates a new [`RunManager`] backed by `daemon_db` (workspace list) and `workspaces`
    /// (per-workspace SQLite, CAS, and Git worktree stores).
    #[must_use]
    pub fn new(
        permits: Arc<GlobalConcurrencyPool>,
        daemon_db: DaemonDb,
        workspaces: Arc<WorkspaceStores>,
        invocation_runner: InvocationRunner,
        harness_registry: Arc<dyn HarnessRegistry>,
        detection_cache: HarnessDetectionCache,
    ) -> Self {
        Self {
            permits,
            daemon_db,
            workspaces,
            invocation_runner,
            harness_registry,
            detection_cache,
            registry: Arc::new(RwLock::new(RunRegistry::default())),
            stopping: Arc::new(AtomicBool::new(false)),
            serial: std::sync::Mutex::default(),
            coordinator_runs: crate::coordinator_runner::CoordinatorRuns::default(),
            subflows: OnceLock::new(),
        }
    }

    /// The runner every invocation goes through: a session chat reply runs on it too.
    pub(crate) const fn invocation_runner(&self) -> &InvocationRunner {
        &self.invocation_runner
    }

    /// The session chat replies in flight.
    pub const fn coordinator_runs(&self) -> &crate::coordinator_runner::CoordinatorRuns {
        &self.coordinator_runs
    }

    /// The one Git configuration of every identity read and commit of the daemon's Git drivers
    /// (delivery, worktree snapshots, code nodes): the workspaces' (`DaemonConfig::git_config_global`).
    #[must_use]
    pub fn identity_env(&self) -> IdentityEnv {
        self.workspaces.identity_env().clone()
    }

    /// The Git delivery driver: the workspaces' shared repository locks and
    /// [`Self::identity_env`]. The one place the daemon makes such a driver.
    #[must_use]
    pub fn delivery_driver(&self) -> GitDeliveryDriver {
        GitDeliveryDriver::new(self.repo_locks()).with_identity_env(self.identity_env())
    }

    /// The per-repository locks the workspaces' Git drivers share.
    #[must_use]
    pub fn repo_locks(&self) -> flow_git_cas::SharedRepoLocks {
        self.workspaces.repo_locks()
    }

    /// The app data dir (settings and definitions), when there is one.
    #[must_use]
    pub fn data_dir(&self) -> Option<&Path> {
        self.workspaces.data_dir()
    }

    /// The CLI harness classes runs bind their agents to.
    #[must_use]
    pub fn harnesses(&self) -> &dyn HarnessRegistry {
        self.harness_registry.as_ref()
    }

    /// Whether the daemon is stopping (`cancel_all_active` was called).
    #[must_use]
    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    async fn find_store_with_run(
        &self,
        run_id: &RunId,
    ) -> Result<Option<Arc<WorkspaceStore>>, DaemonError> {
        let mut checked = BTreeSet::new();
        for store in self.workspaces.open_stores_snapshot().await {
            if store.db().run_exists(run_id).await? {
                return Ok(Some(store));
            }
            checked.insert(store.paths().workspace_root.clone());
        }

        for entry in self
            .daemon_db
            .list_workspaces()
            .await
            .map_err(|err| DaemonError::Database(err.to_string()))?
        {
            if let WorkspaceLookup::Open(store) = self.workspaces.lookup(&entry.root_path).await? {
                if !checked.insert(store.paths().workspace_root.clone()) {
                    continue;
                }
                if store.db().run_exists(run_id).await? {
                    return Ok(Some(store));
                }
            }
        }
        Ok(None)
    }

    /// Loads [`RunDetailsResponse`] for `run_id` from its workspace store.
    pub async fn get_run_details(
        &self,
        run_id: &RunId,
    ) -> Result<Option<RunDetailsResponse>, DaemonError> {
        let active_db = {
            let reg = self.registry.read().await;
            reg.handles
                .get(run_id)
                .filter(|h| h.active.load(Ordering::SeqCst))
                .map(|h| h.workspace_db.clone())
        };
        if let Some(db) = active_db {
            return db.get_run_details(run_id).await;
        }

        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(None);
        };
        store.db().get_run_details(run_id).await
    }

    /// Loads [`TrialRunView`] for `run_id` from its workspace store, or `None` when absent or not a trial.
    pub async fn get_trial_run_view(
        &self,
        run_id: &RunId,
    ) -> Result<Option<TrialRunView>, DaemonError> {
        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(None);
        };
        store.db().get_trial_run_view(run_id).await
    }

    /// The CLI of each agent a run in `workspace_root` can bind (the workspace's own on top).
    pub(crate) async fn agent_harnesses(
        &self,
        workspace_root: &Path,
    ) -> Result<BTreeMap<AgentId, flow_contracts::HarnessId>, StartRunError> {
        let (agents, _) = self
            .resolve_workspace_project(workspace_root, false)
            .await?;
        let cli = |p: AgentProfile| match p.runtime {
            AgentRuntimeConfig::CliHarness { provider, .. } => Some((p.id, provider)),
            AgentRuntimeConfig::CustomProgram { .. } => None,
        };
        Ok(agents.into_iter().filter_map(cli).collect())
    }

    /// The CLI and model of each agent a run in `workspace_root` can bind and the project's
    /// flow bindings, as a run start reads them: what an estimate of a run's cards needs.
    pub(crate) async fn agent_clis_and_bindings(
        &self,
        workspace_root: &Path,
    ) -> Result<(crate::session_estimates::AgentClis, Vec<ProjectFlowBinding>), StartRunError> {
        let (agents, project) = self
            .resolve_workspace_project(workspace_root, false)
            .await?;
        let cli = |p: AgentProfile| match p.runtime {
            AgentRuntimeConfig::CliHarness {
                provider, model, ..
            } => Some((p.id, (provider, model))),
            AgentRuntimeConfig::CustomProgram { .. } => None,
        };
        let bindings = project.map(|(_, bindings)| bindings).unwrap_or_default();
        Ok((agents.into_iter().filter_map(cli).collect(), bindings))
    }

    /// The output contract of each agent a run in `workspace_root` can bind.
    pub(crate) async fn agent_contracts(
        &self,
        workspace_root: &Path,
    ) -> Result<BTreeMap<AgentId, OutputContract>, StartRunError> {
        let (agents, _) = self
            .resolve_workspace_project(workspace_root, false)
            .await?;
        Ok(agents
            .into_iter()
            .map(|p| (p.id, p.output_contract))
            .collect())
    }

    async fn resolve_workspace_project(
        &self,
        workspace_root: &Path,
        probe_folders: bool,
    ) -> Result<
        (
            Vec<AgentProfile>,
            Option<(Project, Vec<ProjectFlowBinding>)>,
        ),
        StartRunError,
    > {
        let mut agents = self.daemon_db.list_agents().await?;
        let mut matched_entry = None;
        for entry in self.daemon_db.list_workspaces().await? {
            let matches = entry.root_path == workspace_root
                || tokio::fs::canonicalize(&entry.root_path)
                    .await
                    .is_ok_and(|c| c == workspace_root);
            if matches {
                matched_entry = Some(entry);
                break;
            }
        }
        let Some(mut entry) = matched_entry else {
            return Ok((agents, None));
        };
        entry.root_path = workspace_root.to_path_buf();

        let store_opt = match self.workspaces.lookup(workspace_root).await? {
            WorkspaceLookup::Open(store) => Some(store),
            WorkspaceLookup::Outdated(_) => {
                Some(self.workspaces.open(workspace_root).await.map_err(|err| {
                    StartRunError::WorkspaceOpen(workspace_root.to_path_buf(), err)
                })?)
            }
            WorkspaceLookup::Unavailable(u) => {
                return Err(StartRunError::Spec002(u.into_api_error()));
            }
            WorkspaceLookup::Uninitialized(_) => None,
        };
        let (record, bindings) = match &store_opt {
            Some(store) => (
                {
                    agents.extend(store.db().list_project_agents(&entry.id).await?);
                    store.db().get_workspace_project().await?
                },
                store.db().get_project_flow_bindings(&entry.id).await?,
            ),
            None => (None, Vec::new()),
        };
        let record = record.unwrap_or_else(|| {
            default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id)
        });
        let mut project = build_project_from_parts(entry, record, store_opt.is_some());
        if probe_folders {
            for folder in &mut project.linked_folders {
                probe_existing_workspace_folder(folder, &project.root_path).await;
            }
        }
        Ok((agents, Some((project, bindings))))
    }

    /// Single entry point starting any flow run: validates the workspace, validates the flow,
    /// resolves any project belonging to that workspace root, binds agent nodes once using cached
    /// CLI provider binaries, and then opens the workspace store and spawns [`FlowCoordinator`].
    pub async fn start_run(&self, launch: RunLaunch) -> Result<StartRunResponse, StartRunError> {
        // Boxed: a caller's future holds a pointer, not the whole start of a run.
        Box::pin(self.start_run_from(launch, None, None, ExternalTalk::default())).await
    }

    /// [`Self::start_run`]; a session step run with `checkpoint` picks up from the run it
    /// replaces: its finished nodes are not run again and its cut nodes continue their work.
    /// In a Git workspace its node worktrees are leased from `base` (the head of the session's
    /// card or session branch) instead of the checkout's `HEAD` when it is given.
    /// `external_talk` carries talk lines and answer-only peers outside the slice graph.
    pub async fn start_run_from(
        &self,
        launch: RunLaunch,
        checkpoint: Option<RunCheckpoint>,
        base: Option<String>,
        external_talk: ExternalTalk,
    ) -> Result<StartRunResponse, StartRunError> {
        let from = checkpoint.map_or(PickUp::Start, PickUp::Cut);
        let started = self.start_run_picking_up(launch, from, base, external_talk);
        Ok(Box::pin(started).await?.0)
    }

    /// [`Self::start_run_picking_up`], built and boxed in its own frame: a session driver's
    /// start of a run is on its deepest call chain and keeps only a pointer (a debug build keeps
    /// every future it builds in its frame).
    pub fn start_run_picking_up_boxed(
        &self,
        launch: RunLaunch,
        from: PickUp,
        base: Option<String>,
        external_talk: ExternalTalk,
    ) -> BoxFuture<'_, Result<(StartRunResponse, Vec<NodeId>), StartRunError>> {
        Box::pin(self.start_launch(launch, from, base, external_talk, None))
    }

    /// [`Self::start_run_from`], picking up as `from` says, with the nodes a retry after a plain
    /// failure took from their records ([`PickUp::AfterFailure`]; none otherwise).
    pub async fn start_run_picking_up(
        &self,
        launch: RunLaunch,
        from: PickUp,
        base: Option<String>,
        external_talk: ExternalTalk,
    ) -> Result<(StartRunResponse, Vec<NodeId>), StartRunError> {
        self.start_run_picking_up_boxed(launch, from, base, external_talk)
            .await
    }

    /// Starts one run of a plugin's batch (D-093): a trial run of `launch` (a
    /// [`RunLaunch::Trial`] without `lab` or `review`) that takes a place from the run pool like
    /// any run, starts no sub-agents (the user confirmed its count, and a sub-agent would be a CLI
    /// start nobody confirmed), and is marked with its plugin, batch and key
    /// (`TrialRunSummary::plugin`).
    pub async fn start_plugin_trial(
        &self,
        launch: RunLaunch,
        plugin: flow_contracts::PluginRunRef,
    ) -> Result<StartRunResponse, StartRunError> {
        let started = self.start_launch(
            launch,
            PickUp::Start,
            None,
            ExternalTalk::default(),
            Some(plugin),
        );
        Ok(Box::pin(started).await?.0)
    }

    async fn start_launch(
        &self,
        launch: RunLaunch,
        from: PickUp,
        base: Option<String>,
        mut external_talk: ExternalTalk,
        plugin: Option<flow_contracts::PluginRunRef>,
    ) -> Result<(StartRunResponse, Vec<NodeId>), StartRunError> {
        const MULTI_WS_MSG: &str = "flow declares multiple distinct workspace folders; launch through a project to select the workspace root";
        const MISSING_WS_MSG: &str = "run requires an explicit workspace folder; none was provided";
        let data_dir = self.workspaces.data_dir();
        // Every run starts here: none starts before the current disclaimer is accepted.
        crate::disclaimer::require_accepted_in(data_dir)
            .await
            .map_err(StartRunError::Spec002)?;
        let workspace = match &launch {
            RunLaunch::Config { workspace_root, .. } => {
                validate_run_workspace(workspace_root, data_dir).await?
            }
            RunLaunch::Trial {
                workspace_root,
                brief,
                lab,
                review,
                ..
            } => {
                if brief.trim().is_empty() {
                    return Err(StartRunError::Spec002(field_err(
                        "brief",
                        "required",
                        "Provide a non-empty trial brief",
                    )));
                }
                if lab.is_some() && review.is_some() {
                    return Err(StartRunError::Spec002(field_err(
                        "review",
                        "lab_and_review",
                        "A trial runs for a lab cell or for a review, never both",
                    )));
                }
                validate_run_workspace(workspace_root, data_dir).await?
            }
            RunLaunch::Graph {
                flow,
                workspace_root,
                ..
            } => {
                let ws_inputs: BTreeSet<&Path> = flow
                    .nodes
                    .iter()
                    .filter_map(|node| {
                        if let NodeKind::Input {
                            value: FlowValue::Workspace(snap),
                        } = &node.kind
                        {
                            Some(snap.repo_root.as_path())
                        } else {
                            None
                        }
                    })
                    .collect();
                if let Some(raw_root) = workspace_root {
                    let ws = validate_run_workspace(raw_root, data_dir).await?;
                    for candidate in ws_inputs {
                        if !is_blank_or_relative_path(candidate)
                            && tokio::fs::canonicalize(candidate)
                                .await
                                .unwrap_or_else(|_| candidate.to_path_buf())
                                != ws.workspace_root
                        {
                            return Err(DaemonError::Unprocessable(MULTI_WS_MSG.to_owned()).into());
                        }
                    }
                    ws
                } else {
                    let mut resolved: Option<WorkspacePaths> = None;
                    for candidate in ws_inputs {
                        let ws = validate_run_workspace(candidate, data_dir).await?;
                        if resolved
                            .as_ref()
                            .is_some_and(|prev| prev.workspace_root != ws.workspace_root)
                        {
                            return Err(DaemonError::Unprocessable(MULTI_WS_MSG.to_owned()).into());
                        }
                        resolved = Some(ws);
                    }
                    resolved.ok_or_else(|| DaemonError::Unprocessable(MISSING_WS_MSG.to_owned()))?
                }
            }
        };

        let is_trial = matches!(&launch, RunLaunch::Trial { .. });
        let (lab, review) = match &launch {
            RunLaunch::Trial { lab, review, .. } => (lab.clone(), review.clone()),
            RunLaunch::Graph { .. } | RunLaunch::Config { .. } => (None, None),
        };
        let git_workspace = if is_trial {
            None
        } else {
            probe_git_workspace(&workspace.workspace_root).await
        };
        let is_git_workspace = git_workspace.is_some();
        let workspace_git_head = git_workspace.map(|info| base.unwrap_or(info.head_commit));
        let (agents_list, project_ctx) = self
            .resolve_workspace_project(&workspace.workspace_root, true)
            .await?;
        let mut disabled_nodes = match &launch {
            RunLaunch::Graph { flow, .. } => {
                read_disabled_nodes_for_flow(&workspace.settings_file, &flow.id).await
            }
            RunLaunch::Config { config, .. } => {
                read_disabled_nodes_for_flow(&workspace.settings_file, &config.flow_id).await
            }
            RunLaunch::Trial { .. } => BTreeSet::new(),
        };
        if !is_trial
            && let Some(proj_off) = project_ctx
                .as_ref()
                .and_then(|(proj, _)| proj.settings.as_ref())
                .and_then(|s| s.disabled_node_ids.as_ref())
        {
            disabled_nodes.extend(proj_off.iter().cloned());
        }
        if let Some(why) = plain_run_refusal(&launch, &disabled_nodes) {
            return Err(DaemonError::Unprocessable(why).into());
        }
        // What the project changes in its agents lies over each node's own change; a trial runs
        // the agent as it is saved.
        let (project_all, project_rows) = if is_trial {
            (None, Vec::new())
        } else {
            read_project_agent_changes(&workspace.settings_file).await
        };
        let project_changes = ProjectAgentChanges {
            all_agents: project_all.as_ref(),
            by_agent: &project_rows,
        };
        let mut agents_btree: BTreeMap<AgentId, AgentProfile> = agents_list
            .iter()
            .map(|p| (p.id.clone(), p.clone()))
            .collect();
        let inactive = match data_dir {
            Some(dir) => crate::plugin_definitions::inactive_agent_ids(dir, &agents_list).await,
            None => BTreeMap::new(),
        };
        let detections = self.detection_cache.get().await;

        let node_overrides: BTreeMap<NodeId, AgentOverride> = match &launch {
            RunLaunch::Graph { flow, .. } => flow
                .nodes
                .iter()
                .filter_map(|n| {
                    let NodeKind::Agent {
                        overrides: Some(ov),
                        ..
                    } = &n.kind
                    else {
                        return None;
                    };
                    Some((n.id.clone(), ov.clone()))
                })
                .collect(),
            // The binder runs a flow file's agent with its node's overrides: the planned agent,
            // and so the environment chosen for it, follows them.
            RunLaunch::Config { config, .. } => (config.agents.iter())
                .filter_map(|a| Some((a.node_id.clone(), a.overrides.clone()?)))
                .collect(),
            // A Prompt Lab run (a cell or the judge) starts no sub-agents: the person confirmed
            // its cost from an estimate of its prompt alone, and the judge only reads. The same
            // switch is set on the trial flow's own node below, which the binder reads.
            RunLaunch::Trial { lab, .. } if lab.is_some() || plugin.is_some() => {
                BTreeMap::from([(
                    NodeId::from(flow_engine::TRIAL_AGENT_NODE_ID),
                    AgentOverride {
                        sub_agents: Some(false),
                        ..AgentOverride::default()
                    },
                )])
            }
            RunLaunch::Trial { .. } => BTreeMap::new(),
        };

        let mut trial_meta = None;
        let mut session = None;
        let mut authored_session_flow = None;
        let mut plain_node_kinds = BTreeMap::new();
        let mut flow = match launch {
            RunLaunch::Config {
                config,
                workspace_root: _,
                brief,
            } => {
                let Some((project, bindings)) = &project_ctx else {
                    return Err(DaemonError::NotFound(format!(
                        "project for workspace '{}' not found",
                        workspace.workspace_root.display()
                    ))
                    .into());
                };
                let template_id = FlowTemplateId::new(config.flow_id.as_str());
                let binding = bindings
                    .iter()
                    .find(|b| b.flow_template_id == template_id)
                    .cloned()
                    .unwrap_or_else(|| ProjectFlowBinding {
                        project_id: project.id.clone(),
                        flow_template_id: template_id,
                        slot_assignments: HashMap::new(),
                        updated_at_utc_ms: project.updated_at_utc_ms,
                    });
                let agents_hash: HashMap<AgentId, AgentProfile> = agents_list
                    .iter()
                    .map(|a| (a.id.clone(), a.clone()))
                    .collect();
                let harnesses =
                    build_harness_overviews(self.harness_registry.descriptors(), detections);
                let effective_disabled = plain_config_disabled_ids(&config, &disabled_nodes);
                let effective_config = if effective_disabled.is_empty() {
                    config
                } else {
                    use flow_contracts::FlowEngineBackend as _;
                    let bad_cfg = |err: ContractError| {
                        StartRunError::Spec002(Spec002ApiError::unprocessable(
                            format!("Flow '{}' is not ready to run", config.name),
                            vec![FieldValidationError {
                                field: "flow".to_owned(),
                                code: "invalid_flow_config".to_owned(),
                                message: err.to_string(),
                            }],
                        ))
                    };
                    let compiled = flow_engine::TurnRoundFlowEngine
                        .compile_config_to_graph(&config)
                        .map_err(bad_cfg)?;
                    let bypassed =
                        flow_engine::bypass_disabled_nodes(&compiled, &effective_disabled);
                    let mut extracted = flow_engine::TurnRoundFlowEngine
                        .extract_config_file(&bypassed, config.is_template)
                        .map_err(bad_cfg)?;
                    if extracted.agents.is_empty()
                        && extracted.code_nodes.as_ref().is_none_or(Vec::is_empty)
                    {
                        return Err(StartRunError::Spec002(Spec002ApiError::unprocessable(
                            format!("Flow '{}' has no enabled agents to run", config.name),
                            vec![FieldValidationError {
                                field: "agents".to_owned(),
                                code: "no_enabled_agents".to_owned(),
                                message: "At least one agent must remain enabled".to_owned(),
                            }],
                        )));
                    }
                    extracted.appetite.clone_from(&config.appetite);
                    extracted.definition_version = config.definition_version;
                    extracted
                };
                plain_node_kinds = (effective_config.agents.iter())
                    .filter_map(|a| {
                        let task_kind = a.turn_id.as_ref().and_then(|tid| {
                            a.turn_tasks
                                .as_deref()?
                                .iter()
                                .find(|t| &t.turn_id == tid)?
                                .output_kind
                        });
                        Some((a.node_id.clone(), task_kind.or(a.output_kind)?))
                    })
                    .collect();
                let mut bound = bind_flow_config(
                    &effective_config,
                    &binding,
                    &agents_hash,
                    &harnesses,
                    self.harness_registry.as_ref(),
                    project,
                    &brief,
                    RunAgentChanges {
                        project: project_changes,
                        session: None,
                    },
                )
                .map_err(|fields| {
                    StartRunError::Spec002(Spec002ApiError::unprocessable(
                        format!("Flow '{}' is not ready to run", effective_config.name),
                        fields,
                    ))
                })?;
                bound.id = FlowId::from(format!("{}_{}", effective_config.flow_id, project.id));
                bound
            }
            RunLaunch::Graph {
                mut flow,
                workspace_root: _,
                session: launched_for,
            } => {
                session = launched_for;
                validate_authored_flow(&flow).map_err(DaemonError::Validation)?;
                let project = project_ctx.as_ref().map(|(proj, _)| proj);
                let binding = (project_ctx.as_ref()).and_then(|(_, bindings)| {
                    flow_engine::project_rules::apply_slot_assignments(&mut flow, bindings)
                });
                if let Some(b) = binding {
                    for peer in &mut external_talk.peers {
                        if let Some(assigned) = b.slot_assignments.get(peer.node_id.as_str()) {
                            peer.agent_id = Some(assigned.clone());
                        }
                    }
                }
                let harnesses: BTreeMap<HarnessId, HarnessDescriptor> = self
                    .harness_registry
                    .descriptors()
                    .into_iter()
                    .map(|desc| (desc.harness_id.clone(), desc))
                    .collect();
                let installed_harnesses: BTreeSet<HarnessId> = detections
                    .iter()
                    .filter(|det| det.installed)
                    .map(|det| det.harness_id.clone())
                    .collect();
                let ctx = ValidationContext {
                    agents: &agents_btree,
                    harnesses: &harnesses,
                    installed_harnesses: &installed_harnesses,
                    disabled_nodes: &disabled_nodes,
                };
                // A session step's slice reads the nodes of its earlier steps by name.
                let diag = match session.as_ref().and_then(|s| s.session_flow.as_deref()) {
                    Some(whole) => validate_step_diagnostics(&flow, whole, &ctx),
                    None => validate_flow_diagnostics(&flow, &ctx),
                };
                let has_ui_meta = flow.ui_meta.is_some();
                let raw_blocking: Vec<ValidationDiagnostic> = diag
                    .errors
                    .into_iter()
                    .filter(|err| has_ui_meta || !is_legacy_unauthored_only_code(&err.code))
                    .collect();
                if !raw_blocking.is_empty() {
                    let validation_errors: Vec<ValidationError> = raw_blocking
                        .iter()
                        .filter_map(|d| diagnostic_to_validation_error(d, &flow))
                        .collect();
                    let fields: Vec<FieldValidationError> = raw_blocking
                        .into_iter()
                        .map(diagnostic_to_field_error)
                        .collect();
                    return Err(StartRunError::Diagnostics {
                        validation_errors,
                        fields,
                    });
                }
                if session.is_some() {
                    authored_session_flow = Some(Box::new(flow.clone()));
                } else {
                    let effective_disabled = plain_graph_disabled_ids(&flow, &disabled_nodes);
                    if !effective_disabled.is_empty() {
                        flow = flow_engine::bypass_disabled_nodes(&flow, &effective_disabled);
                    }
                    plain_node_kinds = crate::agent_executor::node_kinds(&flow);
                }
                bind_flow_graph(
                    flow,
                    &workspace.workspace_root,
                    project,
                    binding,
                    &agents_btree,
                    &detections,
                    self.harness_registry.as_ref(),
                    None,
                    RunAgentChanges {
                        project: project_changes,
                        session: session.as_ref().map(|c| &c.node_overrides),
                    },
                )
                .map_err(DaemonError::Validation)?
            }
            RunLaunch::Trial {
                agent_id,
                workspace_root: _,
                brief,
                agent,
                lab,
                review,
            } => {
                if let Some(agent) = agent {
                    agents_btree.insert(agent_id.clone(), *agent);
                }
                let mut authored = trial_flow(&agent_id, &brief);
                // A lab trial and a Coach review both run with sub-agents off: a review keeps to
                // its tool limits, and a sub-agent would bring its own tools.
                let no_sub_agents = lab.is_some() || review.is_some() || plugin.is_some();
                for node in &mut authored.nodes {
                    if let (true, NodeKind::Agent { overrides, .. }) =
                        (no_sub_agents, &mut node.kind)
                    {
                        overrides.get_or_insert_default().sub_agents = Some(false);
                    }
                }
                validate_authored_flow(&authored).map_err(DaemonError::Validation)?;
                let bound = bind_flow_graph(
                    authored,
                    &workspace.workspace_root,
                    None,
                    None,
                    &agents_btree,
                    &detections,
                    self.harness_registry.as_ref(),
                    None,
                    RunAgentChanges::default(),
                )
                .map_err(map_trial_bind_errors)?;
                let contract = agents_btree
                    .get(&agent_id)
                    .map_or(OutputContract::Any, |p| p.output_contract.clone());
                trial_meta = Some((agent_id, brief, contract));
                bound
            }
        };

        // An agent of a plugin that is not on any more (or whose files changed) does not run.
        let off_plugin_fields: Vec<FieldValidationError> = (flow.nodes.iter())
            .filter_map(|node| {
                let NodeKind::Harness {
                    agent_id: Some(aid),
                    ..
                } = &node.kind
                else {
                    return None;
                };
                inactive.get(aid).map(|plugin| FieldValidationError {
                    field: format!("nodes.{}", node.id),
                    code: "plugin_not_on".to_owned(),
                    message: format!(
                        "The agent '{aid}' comes from the plugin '{plugin}', which is not on. Turn the plugin on or choose another agent."
                    ),
                })
            })
            .collect();
        if !off_plugin_fields.is_empty() {
            return Err(StartRunError::Spec002(Spec002ApiError::unprocessable(
                off_plugin_fields[0].message.clone(),
                off_plugin_fields,
            )));
        }
        external_talk.peers.retain(|p| {
            p.agent_id
                .as_ref()
                .is_some_and(|aid| !inactive.contains_key(aid))
        });

        for node in &mut flow.nodes {
            if let NodeKind::Input {
                value: FlowValue::Workspace(snap),
            } = &mut node.kind
            {
                snap.repo_root.clone_from(&workspace.workspace_root);
                if let Some(head_sha) = &workspace_git_head
                    && (snap.commit_sha.trim().is_empty() || snap.commit_sha.trim() == "HEAD")
                {
                    snap.commit_sha.clone_from(head_sha);
                }
            }
        }

        let mut node_output_subdirs = BTreeMap::new();
        if !is_trial
            && let Some(sub) = project_ctx
                .as_ref()
                .map(|(project, _)| project.asset_output_subdir.trim())
                .filter(|sub| is_safe_relative_path(sub))
        {
            for node in &flow.nodes {
                if let NodeKind::Harness {
                    agent_id: Some(id), ..
                } = &node.kind
                    && agents_btree.get(id).is_some_and(|p| {
                        // An asset worker names its own folder (`output_path`): never nested.
                        p.output_contract.kind() == OutputKind::Asset
                            && agent_kind(&p.runtime) != AgentKind::AssetWorker
                    })
                {
                    node_output_subdirs.insert(node.id.clone(), sub.to_owned());
                }
            }
        }

        // The project's other writable Git folders: each node works on them in run worktrees,
        // or inside its own worktree for a folder its own branch holds.
        let (run_folders, inside_folders) = match project_ctx.as_ref().filter(|_| !is_trial) {
            Some((project, _)) => {
                let bases = session.as_ref().map(|c| &c.folder_bases);
                run_folders(project, &workspace.workspace_root, bases).await
            }
            None => (Vec::new(), Vec::new()),
        };

        validate_flow(&flow).map_err(DaemonError::Validation)?;

        let run_id = RunId::new(uuid::Uuid::new_v4().to_string());
        let changes = RunAgentChanges {
            project: project_changes,
            session: session.as_ref().map(|c| &c.node_overrides),
        };
        let mut planned = plan_nodes(
            &flow,
            &agents_btree,
            &node_overrides,
            self.harness_registry.as_ref(),
            changes,
        );
        let project_changes = project_agent_overrides(&workspace.settings_file, &planned).await;
        place_output_paths(
            &mut planned,
            &node_overrides,
            &project_changes,
            session.as_ref().map(|c| &c.node_overrides),
        )?;
        let mut answer_only_peers = if is_trial {
            BTreeMap::new()
        } else {
            plan_answer_only_peers(
                &external_talk.peers,
                &agents_btree,
                self.harness_registry.as_ref(),
                changes,
            )
        };
        // Talk lines grant their tools before the command lines are built; a trial run has none.
        let project = project_ctx.as_ref().map(|(project, _)| project);
        let mut talk = if is_trial {
            BTreeMap::new()
        } else {
            talk_lines(&flow, &planned, &external_talk.lines, &answer_only_peers)
        };
        grant_talk_lines(&mut planned, &answer_only_peers, &mut talk);
        if !is_trial {
            grant_asset_tools(&mut flow, &mut planned, session.is_some());
        }
        grant_step_app_tools(&flow, &mut planned);
        let question_parts = Box::new(match authored_session_flow.take() {
            Some(authored) => {
                let flow_policy = authored.ui_meta.as_ref().and_then(|m| m.question_policy);
                let peer_part = flow_engine::question_instructions(
                    flow_engine::effective_question_policy(flow_policy, None),
                    false,
                );
                for peer in answer_only_peers.values_mut() {
                    peer.prompt.system_parts.push(peer_part.clone());
                    if peer.snapshot.system_prompt.trim().is_empty() {
                        peer.snapshot.system_prompt.clone_from(&peer_part.content);
                    } else {
                        peer.snapshot.system_prompt =
                            format!("{}\n\n{}", peer.snapshot.system_prompt, peer_part.content);
                    }
                }
                grant_question_asking(&authored, &mut planned)
            }
            None => BTreeMap::new(),
        });
        let (
            composed_prompts,
            consult_prompts,
            plugin_notes,
            plugin_servers,
            plugin_holds,
            mcp,
            one_at_a_time,
            prepends,
        ) = if is_trial {
            Default::default()
        } else {
            apply_workspace_library_injection_boxed(
                &mut flow,
                &workspace,
                data_dir,
                &run_id,
                &agents_btree,
                &node_overrides,
                project_ctx.as_ref().map(|(proj, _)| proj),
                self.harness_registry.as_ref(),
                NodeToolWiring {
                    planned: &planned,
                    question_parts: &question_parts,
                    endpoint: &self.invocation_runner.endpoint,
                    helper: &self.invocation_runner.helper,
                    modules: &self.invocation_runner.tools.host_modules,
                    plugins: &self.invocation_runner.tools.plugin_offers,
                    inflight: &self.invocation_runner.tools.plugin_inflight,
                },
                PluginRunScope {
                    session: session.as_ref().map(|c| (&c.session_id, &c.turn_id)),
                    changes,
                    is_git_workspace,
                    folders: (&run_folders, &inside_folders),
                },
            )
            .await
        };
        drop(question_parts);
        // The host modules offered to its nodes end with the run, or here on an early return.
        let svc = &self.invocation_runner.tools;
        let offers = (
            crate::plugin_modules::OfferGuard {
                modules: Arc::clone(&svc.host_modules),
                run: run_id.clone(),
            },
            crate::tool_service::PluginOfferGuard {
                offers: Arc::clone(&svc.plugin_offers),
                run: run_id.clone(),
            },
            // The plugins this run uses stay held (no uninstall under it) until it ends.
            plugin_holds,
        );
        if let Some(dir) = data_dir {
            apply_local_model_server(
                &mut flow,
                &workspace,
                dir,
                &run_id,
                &agents_btree,
                (&node_overrides, changes),
                self.harness_registry.as_ref(),
            )
            .await?;
        }
        let (store, run_guard) = self
            .workspaces
            .open_for_run(&workspace.workspace_root, run_id.clone())
            .await
            .map_err(|err| StartRunError::WorkspaceOpen(workspace.workspace_root.clone(), err))?;
        let db = store.db().clone();
        let session_id = session.as_ref().map(|ctx| ctx.session_id.clone());
        let session_row = match &session_id {
            Some(sid) => db.get_session(sid, None).await?,
            None => None,
        };
        // A child session's agents wait in line with the rest of its tree.
        let top_session_id = (session_row.as_ref())
            .and_then(|s| s.child_of.clone())
            .map(|link| link.top_session_id);
        // The files the person attached at launch, named in every brief (SHELL-01).
        let attached = launch_attachments(session_row.as_ref(), store.asset_store().as_ref()).await;
        // Flow steps find or start their child sessions, with the round's values for a brief.
        let has_subflow = (flow.nodes.iter()).any(|n| matches!(n.kind, NodeKind::SubFlow { .. }));
        let subflows = match (self.subflows.get().and_then(Weak::upgrade), &session) {
            (Some(driver), Some(ctx)) if has_subflow => {
                let round = ctx.key_scope.as_ref().map_or(0, |k| k.round);
                let context =
                    crate::subflow_driver::round_context(&db, &ctx.session_id, round).await;
                let root = workspace.workspace_root.clone();
                let bases = (run_folders.iter()).map(|f| (f.id.clone(), f.base.clone()));
                let runner = crate::subflow_driver::RunSubFlows(
                    driver,
                    root,
                    workspace_git_head.clone(),
                    bases.collect(),
                );
                let report = ctx.round_report.as_ref().map(|part| part.content.clone());
                Some((Arc::new(runner), context, report))
            }
            (Some(_) | None, _) => None,
        };
        let asset_store: Arc<crate::db::PersistingAssetStore> = match (&session_id, &session) {
            (Some(sid), Some(c)) => {
                Arc::new(store.asset_store().without_on_saved().with_artifact_events(
                    crate::db::ArtifactEventScope {
                        session_id: sid.clone(),
                        run_id: Some(run_id.clone()),
                        turn_id: c.turn_id.clone(),
                        card_id: c.card.as_ref().map(|k| k.id.clone()),
                        invocation_id: None,
                        iteration: 1,
                    },
                ))
            }
            _ => Arc::clone(store.asset_store()),
        };
        let check_assets: Arc<dyn AssetStore> = Arc::clone(&asset_store) as Arc<dyn AssetStore>;
        let worktree_driver = Arc::clone(store.worktree_driver());

        let started_at_ms = now_unix_ms();

        let cancel = CancellationToken::new();
        let (done_tx, done_rx) = watch::channel(false);
        let active = Arc::new(AtomicBool::new(true));

        let queue_watch = session_id.clone().map(|sid| {
            let events = Arc::clone(db.event_store()) as Arc<dyn EventStore>;
            self.permits.watch_run(run_id.clone(), sid, events)
        });
        let permit_facts = node_permit_facts(&planned, one_at_a_time);
        let mut sink_val = DaemonEventSink::new(
            run_id.clone(),
            session_id.clone(),
            &flow,
            db.clone(),
            cancel.clone(),
        );
        if let Some(c) = &session {
            let cid = c.card.as_ref().map(|k| k.id.clone());
            let bodies = flow_engine::loop_body_nodes_map(&flow);
            sink_val.session_unit = Some((c.turn_id.clone(), cid, flow.clone(), bodies));
        }
        let sink = Arc::new(sink_val);
        sink.set_composed_prompts(composed_prompts.clone()).await;
        for (node_id, text) in plugin_notes {
            let event = RunEvent::NodeLogChunk {
                run_id: run_id.clone(),
                node_id,
                stream: LogStream::System,
                text,
                timestamp_unix_ms: started_at_ms,
            };
            sink.emit(event).await;
        }
        // A session's step run can be cut by stop now: the nodes it cuts are kept to resume.
        let pause_drain = CancellationToken::new();
        let controls = session.as_ref().map(|ctx| RunControls {
            session_id: ctx.session_id.clone(),
            stop_now: cancel.clone(),
            pause_drain: pause_drain.clone(),
            guard_limits: SessionGuardLimits::default(),
            cut_probe: Some(Arc::new(CasCutProbe {
                store: Arc::clone(&store),
            }) as Arc<dyn CutRunProbe>),
            breakpoints: (ctx.breakpoints.as_ref())
                .map(|b| b.for_run(&run_id, (pause_drain.clone(), cancel.clone()))),
        });
        set_system_prompts(&mut planned, &composed_prompts);
        for (id, parts) in consult_prompts {
            if let Some(node) = planned.get_mut(&id) {
                node.consult_system_parts = Some(parts);
            }
        }
        for (id, servers) in mcp {
            if let Some(node) = planned.get_mut(&id) {
                node.mcp_servers = servers;
            }
        }
        // A session step run's human review nodes wait at a gate the person decides.
        let review_hook = session.as_ref().map(|ctx| {
            Arc::new(NodeReviewHook {
                store: Arc::clone(&store),
                session_id: ctx.session_id.clone(),
                turn_id: ctx.turn_id.clone(),
                card_id: ctx.card.as_ref().map(|c| c.id.clone()),
                labels: (flow.nodes.iter())
                    .map(|n| (n.id.clone(), n.label.clone()))
                    .collect(),
                no_send_back: ctx.no_send_back.clone(),
                resume: ctx.resume.clone(),
            })
        });
        // A session unit's agent and code nodes run under their run keys; any other run does not.
        let start_commit = workspace_git_head.as_deref();
        let keying = (session.as_ref()).and_then(|ctx| RunKeying::of(&db, ctx, start_commit));
        // A session step's work gets the context its agents' plugin providers return for its brief.
        let pinned = match session.as_ref().zip(project).filter(|_| !is_trial) {
            Some((ctx, _)) => {
                let nodes: Vec<ContextNode<'_>> = (flow.nodes.iter())
                    .filter_map(|n| {
                        let NodeKind::Harness {
                            agent_id: Some(aid),
                            ..
                        } = &n.kind
                        else {
                            return None;
                        };
                        Some(ContextNode {
                            node_id: &n.id,
                            agent_id: aid,
                            agent_file: (agents_btree.get(aid)?.ui_meta.as_ref())
                                .and_then(|m| m.plugins.as_ref()),
                            flow_node: (node_overrides.get(&n.id)).and_then(|o| o.plugins.as_ref()),
                        })
                    })
                    .collect();
                let card_brief = ctx.card.as_ref().map(|c| c.brief.as_str());
                let query = Some(ctx.brief.as_str())
                    .filter(|b| !b.trim().is_empty())
                    .or(card_brief)
                    .unwrap_or_default();
                let kind = PluginRunKind::Work;
                let run = ContextRun {
                    run_id: Some(&run_id),
                    session: Some((&ctx.session_id, &ctx.turn_id)),
                    inflight: &self.invocation_runner.tools.plugin_inflight,
                };
                let calls = pinned_plugin_context(
                    kind,
                    &nodes,
                    &workspace,
                    data_dir,
                    query,
                    (run, &cancel),
                );
                tokio::pin!(calls);
                // The run is not registered yet: a daemon stop ends the calls and the run.
                let pinned = loop {
                    tokio::select! {
                        pinned = &mut calls => break pinned,
                        () = tokio::time::sleep(Duration::from_millis(200)) => {
                            if self.stopping() {
                                cancel.cancel();
                            }
                        }
                    }
                };
                if cancel.is_cancelled() {
                    return Err(StartRunError::Spec002(Spec002ApiError::conflict(
                        "The daemon is stopping; nothing new starts",
                        Vec::new(),
                    )));
                }
                pinned
            }
            None => BTreeMap::new(),
        };
        // The project's pinned context files open each worker's main prompt, unless a layer turns
        // the agent's knowledge off (FTR-FILES); never in a trial.
        let mut pinned = pinned;
        if session.is_some() && !is_trial {
            let files = match crate::context_files::pinned_context_texts(store.db().pool()).await {
                Ok(files) => flow_engine::context_files::pinned_for_prompt(
                    &files,
                    flow_engine::context_files::PINNED_PROMPT_MAX_BYTES,
                ),
                Err(err) => {
                    tracing::warn!(run_id = %run_id, error = %err, "pinned context files could not be read");
                    Vec::new()
                }
            };
            if !files.is_empty() {
                for node in &flow.nodes {
                    if matches!(node.kind, NodeKind::Harness { .. }) {
                        pinned
                            .entry(node.id.clone())
                            .or_default()
                            .files
                            .clone_from(&files);
                    }
                }
            }
        }
        let (art_direction, effective_node_kinds) = if is_trial {
            (None, BTreeMap::new())
        } else if let Some(ctx) = &session {
            (ctx.art_direction.clone(), ctx.node_kinds.clone())
        } else {
            (project_art_direction(&db).await?, plain_node_kinds)
        };
        let mut media_prep =
            prepare_run_media_context(data_dir, &db, session.as_ref(), is_trial).await;
        let supports_vision = resolve_planned_vision(
            &planned,
            media_prep.catalog.as_ref(),
            self.harness_registry.as_ref(),
        );
        if let Some(rework) = &mut media_prep.rework {
            rework.asset_generation =
                resolve_planned_asset_generation(&planned, self.harness_registry.as_ref());
        }
        let session = match session.zip(project) {
            Some((ctx, project)) => {
                let scope = match ctx.card.as_ref() {
                    Some(card) => crate::questions_db::QuestionScope::Card(card.id.clone()),
                    None => crate::questions_db::QuestionScope::Turn(ctx.turn_id.clone()),
                };
                let mut answered = BTreeMap::new();
                for node_id in planned.keys() {
                    let rows = db
                        .questions_of_scope(&ctx.session_id, &scope, node_id)
                        .await
                        .unwrap_or_default();
                    if rows.iter().any(|q| q.answered_by.is_some()) {
                        answered.insert(node_id.clone(), rows);
                    }
                }
                Some(apply_session_context_with_media(
                    &mut flow,
                    &mut planned,
                    &answer_only_peers,
                    &ctx,
                    project,
                    &talk,
                    &pinned,
                    &answered,
                    media_prep.rework.as_ref(),
                    media_prep.has_session_assets,
                ))
            }
            None => {
                apply_talk_roster(&mut flow, &mut planned, &answer_only_peers, &talk);
                None
            }
        };
        // A CLI that reads pictures is handed the attached ones as picture lines.
        let reads_images: BTreeMap<NodeId, bool> = (planned.keys())
            .map(|id| {
                (
                    id.clone(),
                    supports_vision.get(id).copied().flatten() == Some(true),
                )
            })
            .collect();
        attach_files_to_briefs(&mut flow, &attached, &reads_images);
        let (run_art, art_dirs) = match art_direction
            .as_ref()
            .filter(|_| run_has_asset_node(&flow, &planned, &effective_node_kinds))
        {
            Some(art) => {
                let assets = store.asset_store().as_ref();
                let made = materialize_run_art_dirs(&workspace, assets, &run_id, art);
                let (materialized, dirs) = made.await.map_err(DaemonError::Unprocessable)?;
                let art_dir = materialized.as_ref().and_then(|a| a.dir.to_str());
                apply_art_direction(
                    &mut flow,
                    &mut planned,
                    &effective_node_kinds,
                    art,
                    art_dir,
                    &supports_vision,
                );
                (materialized, dirs)
            }
            None => (None, Vec::new()),
        };
        // The project's read-only folders, as stored and as the system resolves them (on macOS
        // `/tmp` is `/private/tmp`); a folder that is missing is passed as stored.
        let mut read_only_dirs: Vec<PathBuf> = Vec::new();
        let read_only = (project.iter().flat_map(|p| &p.linked_folders))
            .filter(|f| f.access == flow_contracts::FolderAccessMode::ReadOnly);
        for folder in read_only {
            let canonical = tokio::fs::canonicalize(&folder.path).await.ok();
            for dir in std::iter::once(folder.path.clone()).chain(canonical) {
                if !read_only_dirs.contains(&dir) {
                    read_only_dirs.push(dir);
                }
            }
        }
        // A session step reads its session's documents from a fresh copy (as stored and as the
        // system resolves it), removed when the run ends; whatever it writes there is dropped.
        let run_docs = match &session {
            Some(bridge) => run_docs_snapshot(&workspace, &bridge.session_id, &run_id).await,
            None => None,
        };
        if let Some(docs) = &run_docs {
            let canonical = tokio::fs::canonicalize(&docs.dir).await.ok();
            read_only_dirs.extend(std::iter::once(docs.dir.clone()).chain(canonical));
        }
        // The CLI and agent of each planned node, for the Plans page while the run goes on.
        let clis = (planned.values())
            .map(|p| (p.snapshot.provider.clone(), p.snapshot.agent_id.clone()))
            .collect();
        // A run of a session's tree reads what its sessions inside handed over beside the code.
        if let Some(top) = top_session_id.as_ref().or(session_id.as_ref()) {
            for dir in crate::handover_assets::tree_handover_read_only(&workspace, top).await {
                if !read_only_dirs.contains(&dir) {
                    read_only_dirs.push(dir);
                }
            }
        }
        for dir in art_dirs {
            if !read_only_dirs.contains(&dir) {
                read_only_dirs.push(dir);
            }
        }
        // The record's main template is the one each node renders, without the library text in
        // front of it, which its system parts already hold.
        refresh_main_parts(&flow, &prepends, &mut planned);
        let bridge = Arc::new(
            InvocationBridge::new(self.invocation_runner.clone(), Arc::clone(&store), planned)
                .with_session(session)
                .with_talk(talk)
                .with_answer_only_peers(answer_only_peers)
                .with_read_only(read_only_dirs)
                .with_supports_vision(supports_vision)
                .with_submit_commits(is_git_workspace, run_folders.clone())
                .with_plugin_servers(plugin_servers)
                .with_event_sink(Arc::clone(&sink)),
        );
        // Every agent process takes a place from the daemon-wide pool right before it starts.
        let queue_waits = Arc::new(QueueWaits::default());
        let gated: Arc<dyn HarnessAdapter> = Arc::new(PermitGatedHarness {
            inner: bridge,
            pool: Arc::clone(&self.permits) as Arc<dyn ExecutionPermitPool>,
            session_id,
            top_session_id,
            bypass: (is_trial && lab.is_none() && review.is_none() && plugin.is_none())
                .then_some(PermitBypassReason::Trial),
            nodes: permit_facts,
            waits: Arc::clone(&queue_waits),
        });
        // A folder that is not a Git repository is shared by its runs: one works at a time, in
        // the workspace and in each writable folder of the project without Git.
        let mut shared = BTreeSet::new();
        if !is_trial {
            let plain = (project.iter().flat_map(|p| &p.linked_folders))
                .filter(|f| {
                    f.access == flow_contracts::FolderAccessMode::ReadWrite
                        && f.is_git_repo == Some(false)
                })
                .map(|f| f.path.clone());
            let own = (!is_git_workspace).then(|| workspace.workspace_root.clone());
            for dir in own.into_iter().chain(plain) {
                shared.insert(tokio::fs::canonicalize(&dir).await.unwrap_or(dir));
            }
        }
        let lanes: Vec<_> = {
            let mut lanes = self.serial.lock().unwrap_or_else(PoisonError::into_inner);
            let new = || Arc::new(Semaphore::new(1));
            (shared.into_iter())
                .map(|dir| Arc::clone(lanes.entry(dir).or_insert_with(new)))
                .collect()
        };
        let gated: Arc<dyn HarnessAdapter> = if lanes.is_empty() {
            gated
        } else {
            Arc::new(Serial {
                inner: gated,
                lanes: lanes.clone(),
                waits: Arc::clone(&queue_waits),
            })
        };
        let code_waits = Arc::clone(&queue_waits);
        // A flow step takes no place in a folder's one-at-a-time line: its child's nodes do.
        let subflow = subflows.map(|(runner, context, report)| {
            let step = SubFlowExecutor::new(runner)
                .with_queue_waits(Arc::clone(&queue_waits))
                .with_round_report(report);
            let step = context
                .into_iter()
                .fold(step, SubFlowExecutor::with_context);
            RunKeying::wrap(keying.as_ref(), Arc::new(step))
        });
        let code_identity = self.identity_env();
        let code_env = (
            Arc::clone(&self.invocation_runner.environment),
            Arc::clone(&self.invocation_runner.harnesses),
        );
        let agent_workspace = (
            is_git_workspace,
            workspace_git_head.clone(),
            node_output_subdirs.clone(),
            run_folders.clone(),
        );
        let code_folders = run_folders.clone();
        // A Code node reaches the plugins on for it through the helper and a ticket of its own.
        let code_tools = crate::code_executor::CodePluginTools {
            service: self.invocation_runner.tools.clone(),
            endpoint: self.invocation_runner.endpoint.clone(),
            helper: self.invocation_runner.helper.clone(),
        };

        let coordinator = FlowCoordinator::with_custom_executors(
            CoordinatorConfig {
                // Plain folders run one node at a time; a Git workspace's branches stay under
                // the live global cap (below), which also bounds worktrees and code nodes.
                max_concurrency: 1,
                workspace_is_git: is_git_workspace,
                workspace_git_head: workspace_git_head.clone(),
                node_output_subdirs,
                folders: run_folders,
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktree_driver),
                asset_store: Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                harness_adapter: Arc::clone(&gated),
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
            |registry, lease_tracker| {
                let agent = Arc::new(AgentExecutor::new(
                    gated,
                    Arc::clone(&lease_tracker),
                    Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                    Arc::clone(&sink) as Arc<dyn RunEventSink>,
                    agent_workspace,
                ));
                // Inside a gate (the coordinator's), so a review node is keyed once it runs.
                registry.register(NodeKindKey::Agent, RunKeying::wrap(keying.as_ref(), agent));
                let code: Arc<dyn flow_contracts::NodeExecutor> = Arc::new(
                    CodeExecutor::new(
                        lease_tracker,
                        Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                        Arc::clone(&sink) as Arc<dyn RunEventSink>,
                        is_git_workspace,
                        workspace_git_head,
                    )
                    .with_identity_env(code_identity)
                    .with_plugin_tools(code_tools)
                    .with_environment(code_env.0, code_env.1)
                    .with_folders(code_folders),
                );
                // Inside its place in line: a node taken out of the line before it ran is not keyed.
                let code = RunKeying::wrap(keying.as_ref(), code);
                let code = if lanes.is_empty() {
                    code
                } else {
                    Arc::new(Serial {
                        inner: code,
                        lanes,
                        waits: code_waits,
                    })
                };
                registry.register(NodeKindKey::Code, code);
                if let Some(subflow) = subflow {
                    registry.register(NodeKindKey::SubFlow, subflow);
                }
            },
        )
        .with_queue_waits(queue_waits);
        let coordinator = if is_git_workspace {
            coordinator.with_live_branch_cap(self.permits.branch_cap())
        } else {
            coordinator
        };

        let coordinator = match review_hook {
            Some(hook) => coordinator.with_gate_hook(hook),
            None => coordinator,
        };

        match coordinator.validate_graph(&flow) {
            Ok(()) => {}
            Err(EngineError::Validation(errors)) => {
                return Err(DaemonError::Validation(errors).into());
            }
            Err(
                err @ (EngineError::Contract(_)
                | EngineError::Cancelled
                | EngineError::Execution(_)),
            ) => {
                return Err(DaemonError::Unprocessable(err.to_string()).into());
            }
        }
        // After a plain failure the run goes on from the recorded nodes whose answer still holds,
        // planned on the graph as it runs (its workspace Inputs rewritten above).
        let (checkpoint, kept) = match (from, keying.as_ref()) {
            (PickUp::Cut(checkpoint), _) => (Some(checkpoint), Vec::new()),
            (PickUp::AfterFailure, Some(keying)) => match keying.plan_after_failure(&flow).await {
                Some((checkpoint, kept)) => (Some(checkpoint), kept),
                None => (None, Vec::new()),
            },
            (PickUp::Start, _) | (PickUp::AfterFailure, None) => (None, Vec::new()),
        };

        if trial_meta.is_none() {
            self.daemon_db
                .ensure_workspace_registered(&store.paths().workspace_root)
                .await
                .map_err(|err| DaemonError::Database(err.to_string()))?;
        }

        db.insert_run(&run_id, &flow, RunStatus::Queued, started_at_ms)
            .await?;
        db.set_run_composed_prompts(&run_id, &composed_prompts)
            .await?;
        let run_media_cleanup =
            crate::run_media::RunMediaCleanupGuard::new(workspace.clone(), run_id.clone());
        let (exec_workspace, trial_exec) = match trial_meta {
            Some(meta) => {
                let (ws, ctx) = start_trial_repo(&workspace, &db, &run_id, meta).await?;
                if let Some(lab) = &lab {
                    db.set_trial_lab(&run_id, lab).await?;
                }
                if let Some(review) = &review {
                    db.set_trial_review(&run_id, review).await?;
                }
                if let Some(plugin) = &plugin {
                    db.set_trial_plugin(&run_id, plugin).await?;
                }
                (ws, Some(ctx))
            }
            None => (workspace, None),
        };

        {
            let mut reg = self.registry.write().await;
            // Checked under the lock that shutdown reads the runs with: a run is either
            // registered before shutdown looks (and cancelled with the rest) or refused. Its
            // Queued row is marked failed at the next boot like any run a stopped daemon left.
            if self.stopping() {
                return Err(StartRunError::Spec002(Spec002ApiError::conflict(
                    "The daemon is stopping; nothing new starts",
                    Vec::new(),
                )));
            }
            reg.handles.insert(
                run_id.clone(),
                ActiveRunHandle {
                    cancel: cancel.clone(),
                    pause_drain,
                    stop_now: Arc::new(AtomicBool::new(false)),
                    end_read: AtomicBool::new(false),
                    session_id: controls.as_ref().map(|c| c.session_id.clone()),
                    done_rx,
                    active: Arc::clone(&active),
                    workspace_root: store.paths().workspace_root.clone(),
                    workspace_db: db.clone(),
                    worktree_driver: Arc::clone(&worktree_driver),
                    clis,
                },
            );
        }

        let response = StartRunResponse {
            run_id: run_id.clone(),
            flow_id: flow.id.clone(),
            status: RunStatus::Queued,
        };

        let registry = Arc::clone(&self.registry);
        let stopping = Arc::clone(&self.stopping);

        tokio::spawn(async move {
            let _done_guard = DoneGuard { done_tx, active };
            let _run_guard = run_guard;
            let _run_docs = run_docs;
            let run_art = run_art;
            let run_media_cleanup = run_media_cleanup;
            let _queue_watch = queue_watch;
            let flusher_stop = CancellationToken::new();
            let flusher_handle = sink.spawn_coalesce_flusher(flusher_stop.clone());

            let outcome = match &controls {
                None => {
                    coordinator
                        .execute_flow(run_id.clone(), exec_workspace, flow, cancel)
                        .await
                }
                Some(controls) => {
                    let (id, ws) = (run_id.clone(), exec_workspace);
                    let end = match &checkpoint {
                        Some(from) => {
                            // The nodes it picks up from are this run's too, so a second
                            // interruption never runs them again.
                            for snapshot in from.completed.values() {
                                sink.reconcile_final_node(&run_id, snapshot).await;
                            }
                            coordinator
                                .execute_flow_from_checkpoint(id, ws, flow, controls, from)
                                .await
                        }
                        None => {
                            coordinator
                                .execute_session_run(id, ws, flow, controls)
                                .await
                        }
                    };
                    match end {
                        Ok(RunEnd::Finished(report)) => Ok(report),
                        Ok(RunEnd::Cut { mut cut_runs, .. }) => {
                            // The stopping daemon cut it, not the person: it resumes after the
                            // restart.
                            if stopping.load(Ordering::SeqCst) {
                                for cut in &mut cut_runs {
                                    cut.cut_reason = CutRunReason::Shutdown;
                                }
                            }
                            for cut in &cut_runs {
                                if let Err(err) = db.save_cut_run(cut).await {
                                    tracing::warn!(%run_id, error = %err, "a cut run was not kept");
                                }
                            }
                            Err(EngineError::Cancelled)
                        }
                        // A pause drained it: the nodes it finished are kept, so a resume
                        // picks up from them.
                        Ok(RunEnd::Drained { nodes, .. }) => {
                            let done = nodes.values().filter(|n| {
                                matches!(
                                    n.status,
                                    NodeRunStatus::Succeeded | NodeRunStatus::Skipped
                                )
                            });
                            for snapshot in done {
                                sink.reconcile_final_node(&run_id, snapshot).await;
                            }
                            Err(EngineError::Cancelled)
                        }
                        Err(err) => Err(err),
                    }
                }
            };

            drop(run_art);
            run_media_cleanup.finish().await;
            flusher_stop.cancel();
            let _ = flusher_handle.await;
            sink.flush_logs().await;

            let recorded_terminal_ts = sink.recorded_terminal_timestamp().await;
            let finished_at_ms = recorded_terminal_ts.unwrap_or_else(now_unix_ms);

            let failure_reason = sink.event_write_failure().map(str::to_owned);
            match outcome {
                Ok(report) => {
                    for snapshot in report.nodes.values() {
                        sink.reconcile_final_node(&run_id, snapshot).await;
                    }
                    let (status, err_msg) = match failure_reason.as_deref() {
                        Some(reason) => (RunStatus::Failed, Some(reason)),
                        None => (report.status, None),
                    };
                    if status == RunStatus::Succeeded
                        && let Some(ref trial) = trial_exec
                    {
                        store_trial_check(
                            &db,
                            &run_id,
                            trial,
                            &report.nodes,
                            check_assets.as_ref(),
                        )
                        .await;
                    }
                    let branches_opt = (trial_exec.is_none()
                        && status == RunStatus::Succeeded
                        && !report.result_branches.is_empty())
                    .then_some(report.result_branches.as_slice());
                    if let Err(err) = db
                        .update_run_terminal(
                            &run_id,
                            status,
                            finished_at_ms,
                            report.total_tokens,
                            err_msg,
                            branches_opt,
                        )
                        .await
                    {
                        tracing::warn!(%run_id, error = %err, "failed to reconcile terminal run row");
                    }
                    if sink.take_deferred_succeeded() {
                        sink.publish_event(RunEvent::RunStateChanged {
                            run_id: run_id.clone(),
                            status,
                            timestamp_unix_ms: finished_at_ms,
                            error: err_msg.map(str::to_owned),
                        })
                        .await;
                    }
                }
                Err(err) => {
                    let (status, err_msg) = match (failure_reason.as_deref(), err) {
                        (Some(reason), _) => (RunStatus::Failed, Some(reason.to_owned())),
                        (None, EngineError::Cancelled) => (RunStatus::Cancelled, None),
                        (None, other) => (RunStatus::Failed, Some(other.to_string())),
                    };
                    if recorded_terminal_ts.is_none() {
                        sink.emit(RunEvent::RunStateChanged {
                            run_id: run_id.clone(),
                            status,
                            timestamp_unix_ms: finished_at_ms,
                            error: err_msg,
                        })
                        .await;
                    } else if let Some(reason) = failure_reason {
                        let total_tokens = sink.total_tokens().await;
                        if let Err(db_err) = db
                            .update_run_terminal(
                                &run_id,
                                RunStatus::Failed,
                                finished_at_ms,
                                total_tokens,
                                Some(&reason),
                                None,
                            )
                            .await
                        {
                            tracing::warn!(%run_id, error = %db_err, "failed to mark run failed after event store error");
                        }
                    }
                }
            }

            sweep_leases_for_run(&db, worktree_driver.as_ref(), &run_id).await;
            drop(offers);

            let mut reg = registry.write().await;
            let handle = reg.handles.remove(&run_id);
            let unread = handle.filter(|h| !h.end_read.load(Ordering::SeqCst));
            if let Some(end) = unread.and_then(|h| h.attempt_end()) {
                reg.ended.insert(run_id, end);
            }
        });

        Ok((response, kept))
    }

    /// The host modules and the app's data folder, for the session end hook.
    pub(crate) fn host_modules(
        &self,
    ) -> (
        (
            Arc<crate::plugin_modules::HostModuleRegistry>,
            Arc<PluginInFlight>,
        ),
        Option<PathBuf>,
    ) {
        let runner = &self.invocation_runner;
        let tools = &runner.tools;
        (
            (
                Arc::clone(&tools.host_modules),
                Arc::clone(&tools.plugin_inflight),
            ),
            runner.data_dir.clone(),
        )
    }

    /// The session's step runs still going.
    pub async fn session_runs(&self, session_id: &flow_contracts::SessionId) -> Vec<RunId> {
        let reg = self.registry.read().await;
        let ours = |h: &ActiveRunHandle| h.session_id.as_ref() == Some(session_id);
        let live = (reg.handles.iter()).filter(|(_, h)| ours(h) && h.active.load(Ordering::SeqCst));
        live.map(|(id, _)| id.clone()).collect()
    }

    /// Whether any run is going.
    pub async fn has_active_runs(&self) -> bool {
        let reg = self.registry.read().await;
        reg.handles
            .values()
            .any(|h| h.active.load(Ordering::SeqCst))
    }

    /// The live runs that belong to no session (plain flow runs and trial runs).
    pub async fn runs_outside_sessions(&self) -> Vec<RunId> {
        let reg = self.registry.read().await;
        let live = |h: &ActiveRunHandle| h.session_id.is_none() && h.active.load(Ordering::SeqCst);
        let ours = reg.handles.iter().filter(|(_, h)| live(h));
        ours.map(|(id, _)| id.clone()).collect()
    }

    /// Pauses a session's run: it starts no new node, and the nodes running finish.
    pub async fn drain_run(&self, run_id: &RunId) {
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            h.pause_drain.cancel();
        }
    }

    /// Stop now: cuts a session's run without waiting, marked so its unit runs again.
    pub async fn stop_run_now(&self, run_id: &RunId) {
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            h.stop_now.store(true, Ordering::SeqCst);
            h.cancel.cancel();
        }
    }

    /// How a session's run that came back cancelled ended when its unit runs again on its
    /// own: stop now cut it, or a pause drained it. `None` for any other end (a cancel
    /// through the API, a time or token limit). Read once after the run ended.
    pub async fn attempt_end(&self, run_id: &RunId) -> Option<AttemptEnd> {
        let mut reg = self.registry.write().await;
        match reg.handles.get(run_id) {
            Some(handle) => {
                handle.end_read.store(true, Ordering::SeqCst);
                handle.attempt_end()
            }
            None => reg.ended.remove(run_id),
        }
    }

    /// Fires an active run's cancel token without waiting; [`Self::cancel_run`] waits.
    pub async fn signal_cancel(&self, run_id: &RunId) {
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            h.cancel.cancel();
        }
    }

    /// Cancels an active run, waits briefly for process-tree termination & worktree release,
    /// and sweeps any lingering worktree leases for `run_id`.
    pub async fn cancel_run(&self, run_id: &RunId) -> Result<CancelRunResponse, DaemonError> {
        let active_entry = {
            let reg = self.registry.read().await;
            reg.handles
                .get(run_id)
                .filter(|h| h.active.load(Ordering::SeqCst))
                .map(|h| {
                    (
                        h.cancel.clone(),
                        h.done_rx.clone(),
                        h.workspace_db.clone(),
                        Arc::clone(&h.worktree_driver),
                    )
                })
        };

        let Some((cancel_token, mut done_rx, workspace_db, worktree_driver)) = active_entry else {
            let Some(store) = self.find_store_with_run(run_id).await? else {
                return Err(DaemonError::NotFound(format!("run '{run_id}' not found")));
            };
            let write_store = if store.is_writable() {
                store
            } else {
                self.workspaces.open(&store.paths().workspace_root).await?
            };
            sweep_leases_for_run(
                write_store.db(),
                write_store.worktree_driver().as_ref(),
                run_id,
            )
            .await;
            return Ok(CancelRunResponse {
                run_id: run_id.clone(),
                cancelled: false,
            });
        };

        cancel_token.cancel();

        let _ = tokio::time::timeout(
            Duration::from_millis(CANCEL_WAIT_TIMEOUT_MS),
            done_rx.wait_for(|finished| *finished),
        )
        .await;

        sweep_leases_for_run(&workspace_db, worktree_driver.as_ref(), run_id).await;

        Ok(CancelRunResponse {
            run_id: run_id.clone(),
            cancelled: true,
        })
    }

    /// Subscribes to a run's workspace [`WorkspaceEventStore`] before any replay watermark is read,
    /// supporting both active runs and finished runs across daemon restarts.
    pub async fn subscribe_run(
        &self,
        run_id: &RunId,
    ) -> Result<Option<RunSubscription>, DaemonError> {
        {
            let reg = self.registry.read().await;
            if let Some(handle) = reg.handles.get(run_id) {
                let event_store = Arc::clone(handle.workspace_db.event_store());
                let broadcast_rx = event_store.subscribe();
                let done_rx = handle
                    .active
                    .load(Ordering::SeqCst)
                    .then(|| handle.done_rx.clone());
                return Ok(Some(RunSubscription {
                    event_store,
                    broadcast_rx,
                    done_rx,
                }));
            }
        }

        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(None);
        };
        let event_store = Arc::clone(store.db().event_store());
        let broadcast_rx = event_store.subscribe();
        Ok(Some(RunSubscription {
            event_store,
            broadcast_rx,
            done_rx: None,
        }))
    }

    /// Resolves the [`WorkspaceEventStore`] for an active or persisted run.
    pub async fn event_store_for_run(
        &self,
        run_id: &RunId,
    ) -> Result<Option<Arc<WorkspaceEventStore>>, DaemonError> {
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            return Ok(Some(Arc::clone(h.workspace_db.event_store())));
        }
        Ok(self
            .find_store_with_run(run_id)
            .await?
            .map(|s| Arc::clone(s.db().event_store())))
    }

    /// Buffers an ephemeral invocation delta/log (`seq = 0`) in memory without writing DB `events`.
    pub async fn publish_invocation_ephemeral(
        &self,
        run_id: &RunId,
        mut event: EphemeralEvent,
    ) -> Result<bool, DaemonError> {
        event.run_id.get_or_insert_with(|| run_id.clone());
        if let Some(h) = self.registry.read().await.handles.get(run_id) {
            if event.session_id.is_none() {
                event.session_id.clone_from(&h.session_id);
            }
            h.workspace_db.event_store().publish_ephemeral(event);
            return Ok(true);
        }
        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(false);
        };
        store.db().event_store().publish_ephemeral(event);
        Ok(true)
    }

    /// Seals an active invocation stream, writing raw logs only to CAS `log_blob`.
    pub async fn finish_invocation_stream(
        &self,
        run_id: &RunId,
        invocation_id: &str,
        node_id: &NodeId,
    ) -> Result<Option<CompletedInvocationStream>, DaemonError> {
        let Some(store) = self.find_store_with_run(run_id).await? else {
            return Ok(None);
        };
        let raw_assets = store.asset_store().without_on_saved();
        store
            .db()
            .event_store()
            .finish_invocation_stream(invocation_id, Some((&raw_assets, node_id)))
            .await
            .map_err(DaemonError::Contract)
    }

    /// Evicts completed in-memory run handles belonging to `raw_root` so a removed workspace
    /// stops resolving runs immediately. Returns `Err(run_id)` without changing anything when a
    /// run for `raw_root` is currently active.
    pub async fn evict_workspace(&self, raw_root: &std::path::Path) -> Result<(), RunId> {
        let canonical = tokio::fs::canonicalize(raw_root)
            .await
            .unwrap_or_else(|_| raw_root.to_path_buf());
        let mut reg = self.registry.write().await;
        if let Some((active_id, _)) = reg.handles.iter().find(|(_, h)| {
            (h.workspace_root == raw_root || h.workspace_root == canonical)
                && h.active.load(Ordering::SeqCst)
        }) {
            return Err(active_id.clone());
        }
        reg.handles
            .retain(|_, h| h.workspace_root != raw_root && h.workspace_root != canonical);
        Ok(())
    }

    /// Cancels every currently active run and waits briefly for cleanup during daemon shutdown.
    pub async fn cancel_all_active(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let active_handles: Vec<_> = {
            let reg = self.registry.read().await;
            reg.handles
                .iter()
                .filter(|(_, handle)| handle.active.load(Ordering::SeqCst))
                .map(|(id, handle)| {
                    (
                        id.clone(),
                        handle.cancel.clone(),
                        handle.done_rx.clone(),
                        handle.workspace_db.clone(),
                        Arc::clone(&handle.worktree_driver),
                    )
                })
                .collect()
        };

        for (_, cancel, _, _, _) in &active_handles {
            cancel.cancel();
        }

        for (run_id, _, mut done_rx, workspace_db, worktree_driver) in active_handles {
            let _ = tokio::time::timeout(
                Duration::from_millis(CANCEL_WAIT_TIMEOUT_MS),
                done_rx.wait_for(|finished| *finished),
            )
            .await;
            sweep_leases_for_run(&workspace_db, worktree_driver.as_ref(), &run_id).await;
        }
    }
}

async fn sweep_leases_for_run(
    db: &WorkspaceDb,
    worktree_driver: &dyn WorktreeDriver,
    run_id: &RunId,
) {
    match list_leases_for_run(db.pool(), run_id).await {
        Ok(leases) => {
            for lease in leases {
                if let Err(err) = worktree_driver.release(run_id, &lease.node_id).await {
                    tracing::warn!(
                        %run_id,
                        node_id = %lease.node_id,
                        error = %err,
                        "failed to release lingering worktree lease"
                    );
                }
            }
        }
        Err(err) => {
            tracing::warn!(
                %run_id,
                error = %err,
                "failed to query lingering worktree leases for run"
            );
        }
    }
}

fn extract_mcp_spec(raw: &str, name: &str) -> Option<McpServerSpec> {
    let root: serde_json::Map<String, serde_json::Value> = serde_json::from_str(raw).ok()?;
    let srv = root.get("mcpServers").or_else(|| root.get("servers"));
    let obj = srv
        .and_then(|s| s.get(name))
        .and_then(|v| v.as_object())
        .unwrap_or(&root);
    let command = obj.get("command")?.as_str()?.trim().to_owned();
    (!command.is_empty()).then_some(())?;
    let strs = |k| {
        obj.get(k)
            .into_iter()
            .filter_map(|v| v.as_array())
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
    };
    let mut envs: BTreeSet<String> = strs("env_names").collect();
    if let Some(map) = obj.get("env").and_then(|v| v.as_object()) {
        envs.extend(map.keys().cloned());
    }
    Some(McpServerSpec {
        name: name.to_owned(),
        command,
        args: strs("args").collect(),
        env_names: envs.into_iter().collect(),
    })
}

fn load_source_items(src: &LibrarySourceRecord, dir: &Path) -> Vec<LibraryInjectionItem> {
    let Ok((files, _)) = walk_library_files(dir, src.subpath.as_deref()) else {
        return Vec::new();
    };
    let fmap: HashMap<&str, &str> = files
        .iter()
        .filter_map(|f| Some((f.rel_path.as_str(), f.content.as_deref()?)))
        .collect();
    let (items, _, _) = scan_library_tree(&src.id, &files, &[], &BTreeMap::new());
    let scan_root = src
        .subpath
        .as_deref()
        .filter(|s| is_safe_relative_path(s))
        .map_or_else(|| dir.to_path_buf(), |s| dir.join(s));
    items
        .into_iter()
        .filter_map(|mut item| {
            item.enabled = src.enabled_item_ids.contains(&item.id);
            let parent = item.rel_path.rsplit_once('/').map_or("", |(p, _)| p);
            let item_dir = if parent.is_empty() {
                scan_root.clone()
            } else {
                scan_root.join(parent)
            };
            let (mut content, mut mcp_def) = (None, None);
            match item.kind {
                LibraryItemKind::Plugin => {
                    if let Some(m) = item.plugin_manifest.as_mut() {
                        if let Some(mcp) = m.mcp_server.as_mut() {
                            for arg in &mut mcp.args {
                                let rel = arg
                                    .strip_prefix(&format!("{parent}/"))
                                    .unwrap_or(arg.as_str());
                                if !arg.starts_with('-')
                                    && is_safe_relative_path(rel)
                                    && item_dir.join(rel).is_file()
                                {
                                    *arg = item_dir.join(rel).to_string_lossy().into_owned();
                                }
                            }
                        }
                        content = m.skill_file.as_deref().and_then(|sf| {
                            let rel = if parent.is_empty() {
                                sf.to_owned()
                            } else {
                                format!("{parent}/{sf}")
                            };
                            fmap.get(rel.as_str()).map(|s| (*s).to_owned())
                        });
                    }
                }
                LibraryItemKind::Skill | LibraryItemKind::Command | LibraryItemKind::Rule => {
                    content = fmap.get(item.rel_path.as_str()).map(|s| (*s).to_owned());
                }
                LibraryItemKind::McpServer => {
                    mcp_def = fmap
                        .get(item.rel_path.as_str())
                        .and_then(|r| extract_mcp_spec(r, &item.name))
                }
                LibraryItemKind::AgentTemplate | LibraryItemKind::CustomAgent => return None,
            }
            Some(LibraryInjectionItem {
                item,
                resolved_content: content,
                resolved_root_dir: Some(item_dir),
                mcp_def,
            })
        })
        .collect()
}

/// The skill, rule and command texts a node's composed system prompt carries. Plugin texts come
/// only from the injection's effective plugins (`plugin_skills`), never from catalog flags.
fn node_skills_and_rules<'a>(
    attached: &'a [LibraryInjectionItem],
    plugin_skills: &'a [(String, String)],
) -> Vec<(&'a str, &'a str)> {
    let library = attached
        .iter()
        .filter(|e| e.item.enabled)
        .filter_map(|e| match e.item.kind {
            LibraryItemKind::Skill | LibraryItemKind::Rule | LibraryItemKind::Command => e
                .resolved_content
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|body| (e.item.name.as_str(), body)),
            LibraryItemKind::Plugin
            | LibraryItemKind::McpServer
            | LibraryItemKind::AgentTemplate
            | LibraryItemKind::CustomAgent => None,
        });
    let plugins = plugin_skills.iter().map(|(n, b)| (n.as_str(), b.as_str()));
    library.chain(plugins).collect()
}

fn compose_agent_and_skills_without_project(
    agent_system_prompt: &str,
    agent_name: &str,
    skills_and_rules: &[(&str, &str)],
    runtime_parts: &[ComposedPromptPart],
) -> Option<ComposedSystemPrompt> {
    let mut parts = Vec::new();
    let trimmed_agent = agent_system_prompt.trim();
    if !trimmed_agent.is_empty() {
        let source = (!agent_name.trim().is_empty()).then(|| agent_name.trim().to_owned());
        parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::AgentSystem,
            source,
            content: trimmed_agent.to_owned(),
        });
    }
    for &(label, body) in skills_and_rules {
        let trimmed = body.trim();
        if !trimmed.is_empty() {
            let source = (!label.trim().is_empty()).then(|| label.trim().to_owned());
            parts.push(ComposedPromptPart {
                origin: PromptPartOrigin::SkillsAndRules,
                source,
                content: trimmed.to_owned(),
            });
        }
    }
    parts.extend(runtime_parts.iter().cloned());
    if parts.is_empty() {
        return None;
    }
    let rendered = parts
        .iter()
        .map(|p| p.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(ComposedSystemPrompt { parts, rendered })
}

/// What the permit pool needs of each agent node: a judge (verdict output) goes first, a local
/// model counts against the local cap, and a node holds the one-at-a-time tools of its agent.
fn node_permit_facts(
    planned: &BTreeMap<NodeId, PlannedNode>,
    mut one_at_a_time: BTreeMap<NodeId, Vec<LibraryItemId>>,
) -> BTreeMap<NodeId, NodePermitFacts> {
    (planned.iter())
        .map(|(id, node)| {
            let judge = node.snapshot.output_contract.kind() == OutputKind::Verdict;
            let facts = NodePermitFacts {
                lane: if judge {
                    ExecutionLane::Judge
                } else {
                    ExecutionLane::Normal
                },
                local_model: node.snapshot.model.starts_with(LOCAL_MODEL_PREFIX),
                exclusive_items: one_at_a_time.remove(id).unwrap_or_default(),
            };
            (id.clone(), facts)
        })
        .collect()
}

/// What the project's settings file changes in its agents (`agent_overrides`): its change for
/// every agent and its change for each. A file that cannot be read changes nothing, as for the
/// nodes it switches off.
pub(crate) async fn read_project_agent_changes(
    settings_file: &Path,
) -> (Option<AgentOverride>, Vec<(AgentId, AgentOverride)>) {
    match crate::overrides_db::read_settings_file_overrides(settings_file).await {
        Ok((all, rows)) => (
            all.map(|row| row.override_patch),
            (rows.into_iter())
                .filter_map(|row| Some((row.agent_id?, row.override_patch)))
                .collect(),
        ),
        Err(err) => {
            tracing::warn!(error = %err, "the project's agent overrides cannot be read");
            (None, Vec::new())
        }
    }
}

/// Points every agent on a `local/<id>` model at the local model server of the app settings:
/// its harness class writes its own per-run config, and the address (never a key) marks the
/// run, so a failure is checked against that address before it can read as a quota.
///
/// # Errors
/// A field error naming each agent on a `local/<id>` model when no address is saved.
async fn apply_local_model_server(
    flow: &mut FlowGraph,
    workspace: &WorkspacePaths,
    data_dir: &Path,
    run_id: &RunId,
    agents: &BTreeMap<AgentId, AgentProfile>,
    (node_overrides, changes): (&BTreeMap<NodeId, AgentOverride>, RunAgentChanges<'_>),
    harness_registry: &dyn HarnessRegistry,
) -> Result<(), StartRunError> {
    let url = read_local_model_server_url(data_dir).await;
    for node in &mut flow.nodes {
        let NodeKind::Harness {
            agent_id: Some(aid),
            harness_id: Some(hid),
            env,
            scratch_files,
            ..
        } = &mut node.kind
        else {
            continue;
        };
        let (Some(profile), Some(harness)) = (agents.get(aid), harness_registry.get(hid)) else {
            continue;
        };
        let layers = changes.layers(&node.id, Some(aid), node_overrides.get(&node.id));
        let resolved = resolve_agent(profile, &layers);
        let Some(model_id) = resolved
            .model
            .as_deref()
            .and_then(|m| m.strip_prefix(LOCAL_MODEL_PREFIX))
        else {
            continue;
        };
        let Some(url) = url.as_deref() else {
            let mut effective = profile.clone();
            if let AgentRuntimeConfig::CliHarness { model, .. } = &mut effective.runtime {
                *model = resolved.model.clone().unwrap_or_default();
            }
            let fields = find_agents_blocked_by_local_server(
                &[effective],
                &LocalServerProbe::NotConfigured,
            )
            .into_iter()
            .map(|_| FieldValidationError {
                field: format!("nodes.{}", node.id),
                code: "local_server_not_configured".to_owned(),
                message: format!(
                    "{} uses a local model, but no local model server address is saved in Settings.",
                    profile.name
                ),
            })
            .collect::<Vec<_>>();
            if fields.is_empty() {
                continue;
            }
            return Err(StartRunError::Diagnostics {
                validation_errors: Vec::new(),
                fields,
            });
        };
        if !harness.harness_capabilities().local_model_server {
            continue;
        }
        let Some(scratch_dir) = workspace.run_scratch_dir(run_id, &node.id) else {
            continue;
        };
        let mut cmd = HarnessCommandLine {
            env: env.take().unwrap_or_default(),
            scratch_files: scratch_files.take().unwrap_or_default(),
            ..HarnessCommandLine::default()
        };
        harness.attach_local_model_server(&mut cmd, &scratch_dir, url, model_id);
        cmd.env
            .set
            .insert(LOCAL_MODEL_SERVER_URL_VAR.to_owned(), url.to_owned());
        *env = Some(cmd.env);
        *scratch_files = (!cmd.scratch_files.is_empty()).then_some(cmd.scratch_files);
    }
    Ok(())
}

/// What a run's nodes need to reach the agent tool service: each node's grant, and the
/// daemon's endpoint and helper program.
struct NodeToolWiring<'a> {
    planned: &'a BTreeMap<NodeId, PlannedNode>,
    question_parts: &'a BTreeMap<NodeId, (ComposedPromptPart, ComposedPromptPart)>,
    endpoint: &'a ToolEndpoint,
    helper: &'a Path,
    /// Offered the host modules each node's plugins name.
    modules: &'a crate::plugin_modules::HostModuleRegistry,
    /// Offered each node's effective plugins, for the helper's plugin form.
    plugins: &'a crate::tool_service::PluginOffers,
    /// Held for each plugin the run uses, from here to the run's end.
    inflight: &'a Arc<PluginInFlight>,
}

impl NodeToolWiring<'_> {
    /// The node's grant, when it grants a tool; no grant at all when only a host module's tools
    /// are offered to its work (they still need the tool server and a ticket).
    fn granted(&self, run_id: &RunId, node_id: &NodeId) -> Option<&ToolGrantSet> {
        static NO_GRANTS: ToolGrantSet = ToolGrantSet {
            tools: Vec::new(),
            ask_agents: Vec::new(),
            writable_paths: Vec::new(),
        };
        let grants = self.planned.get(node_id).map(|node| &node.grants);
        let offered = || (self.modules).has_offers(run_id, node_id, PluginRunKind::Work);
        (grants.filter(|g| !g.tools.is_empty())).or_else(|| offered().then_some(&NO_GRANTS))
    }
}

/// The project's change to every agent (`"__all__"`) and then to this agent: a user layer.
pub(crate) fn project_agent_plugins(
    agent_id: &AgentId,
    ps: &ProjectSettingsFile,
) -> Option<PluginOverrides> {
    let changes = |id: &str| {
        (ps.agent_overrides.iter().flatten())
            .find(|o| o.agent_id.as_str() == id)
            .and_then(|o| o.changes.plugins.as_ref())
    };
    merge_plugin_overrides(changes(ALL_AGENTS_SCOPE_KEY), changes(agent_id.as_str()))
}

/// The plugins effective for one kind of invocation, each with its installed source.
fn run_plugins_for(
    installed: &[InstalledPluginInput<'_>],
    layers: &PluginLayerInputs<'_>,
    kind: PluginRunKind,
    definitions_approved: bool,
) -> Vec<RunPlugin> {
    let effective = resolve_effective_plugins(installed, layers, kind, definitions_approved);
    (effective.into_iter().zip(installed))
        .filter(|(p, _)| p.enabled)
        .map(|(plugin, i)| RunPlugin {
            plugin,
            source_id: i.record.source_id.clone(),
        })
        .collect()
}

/// What one run's library injection hands back: the composed prompts for work and, where
/// plugins resolve differently for a consult, for consults; activity notes by node; the plugin
/// MCP server each node's command carries; and the holds of the plugins the run uses.
type InjectionOutput = (
    BTreeMap<NodeId, ComposedSystemPrompt>,
    // A consult's system parts per node: an empty list when the consult resolution adds nothing,
    // so a consult never falls back to the work parts (which can carry plugin skills).
    BTreeMap<NodeId, Vec<ComposedPromptPart>>,
    Vec<(NodeId, String)>,
    BTreeMap<NodeId, crate::agent_executor::WiredPluginServer>,
    Vec<PluginHold>,
    // The library and plugin MCP servers each node's command line was built with.
    BTreeMap<NodeId, Vec<McpServerSpec>>,
    // The local tools with "one at a time" on that each node's agent has (after its overrides).
    BTreeMap<NodeId, Vec<LibraryItemId>>,
    // The library text put in front of each node's prompt template, for a CLI whose class takes
    // no system prompt (`HarnessCapabilities::system_prompt`): recorded once, as system parts.
    BTreeMap<NodeId, String>,
);

/// The project's changes to its agents (`agent_overrides` of `.prometheon/settings.json`),
/// read only when an asset worker is planned. A file that cannot be read replaces nothing.
async fn project_agent_overrides(
    settings: &Path,
    planned: &BTreeMap<NodeId, PlannedNode>,
) -> Vec<ProjectAgentOverride> {
    if !planned.values().any(|p| p.snapshot.asset_worker.is_some()) {
        return Vec::new();
    }
    let raw = tokio::fs::read_to_string(settings)
        .await
        .unwrap_or_default();
    (serde_json::from_str::<ProjectSettingsFile>(&raw).ok())
        .and_then(|ps| ps.agent_overrides)
        .unwrap_or_default()
}

/// Pure. Each planned asset worker's output path: its agent's own, or the last layer that
/// replaces it (the flow node, the project for every agent and for this one, the session's
/// start). The winner goes into the node's snapshot; one a run cannot use fails the start with
/// its sentence.
fn place_output_paths(
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    node_overrides: &BTreeMap<NodeId, AgentOverride>,
    project: &[ProjectAgentOverride],
    session: Option<&BTreeMap<NodeId, AgentOverride>>,
) -> Result<(), StartRunError> {
    let changes_of = |id: &str| {
        (project.iter())
            .find(|o| o.agent_id.as_str() == id)
            .map(|o| &o.changes)
    };
    let mut fields = Vec::new();
    for (node_id, plan) in planned.iter_mut() {
        let agent_id = plan.snapshot.agent_id.as_str();
        let Some(worker) = plan.snapshot.asset_worker.as_mut() else {
            continue;
        };
        let layers: Vec<_> = [
            (OverrideLayer::FlowNode, node_overrides.get(node_id)),
            (
                OverrideLayer::ProjectAllAgents,
                changes_of(ALL_AGENTS_SCOPE_KEY),
            ),
            (OverrideLayer::Project, changes_of(agent_id)),
            (OverrideLayer::Session, session.and_then(|s| s.get(node_id))),
        ]
        .into_iter()
        .filter_map(|(layer, ov)| ov.map(|ov| (layer, ov)))
        .collect();
        let (path, _) = resolve_output_path(&worker.output_path, &layers);
        if let Some((code, message)) = output_path_problem(&path) {
            fields.push(FieldValidationError {
                field: format!("nodes.{node_id}.asset_output_path"),
                code: code.to_owned(),
                message,
            });
        }
        worker.output_path = path;
    }
    match fields.first().map(|f| f.message.clone()) {
        Some(message) => Err(StartRunError::Spec002(Spec002ApiError::unprocessable(
            message, fields,
        ))),
        None => Ok(()),
    }
}

/// Pure. The installed plugins some layer of this run turns on (the app, the project, the
/// project's change to its agents, an agent file of the flow, a flow node): only these can be
/// effective, so only their packages are read and hashed at run start.
fn plugins_some_layer_turns_on(
    cfg: &LibrarySourcesConfigFile,
    ps: &ProjectSettingsFile,
    flow: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    node_overrides: &BTreeMap<NodeId, AgentOverride>,
) -> BTreeSet<PluginId> {
    let on = |layer: Option<&PluginOverrides>| -> Vec<PluginId> {
        (layer.into_iter().flatten())
            .filter(|(_, o)| o.enabled == Some(true))
            .map(|(id, _)| id.clone())
            .collect()
    };
    let mut ids: BTreeSet<PluginId> = (cfg.installed_plugins.iter().flatten())
        .filter(|r| r.app_enabled)
        .map(|r| r.plugin_id.clone())
        .collect();
    ids.extend(on(ps.plugins.as_ref()));
    for o in ps.agent_overrides.iter().flatten() {
        ids.extend(on(o.changes.plugins.as_ref()));
    }
    for node in &flow.nodes {
        if let NodeKind::Harness {
            agent_id: Some(aid),
            ..
        } = &node.kind
        {
            let file = agents.get(aid).and_then(|p| p.ui_meta.as_ref());
            ids.extend(on(file.and_then(|m| m.plugins.as_ref())));
        }
        ids.extend(on(node_overrides
            .get(&node.id)
            .and_then(|o| o.plugins.as_ref())));
    }
    ids
}

/// Who runs a node's plugins: the session and turn ids, and whether nodes work in Git worktrees.
#[derive(Clone, Copy)]
struct PluginRunScope<'a> {
    session: Option<(&'a SessionId, &'a TurnId)>,
    /// The project's and the session's changes laid over each node's own.
    changes: RunAgentChanges<'a>,
    is_git_workspace: bool,
    /// The run's other writable Git folders, named in each node's prompt by its worktree of
    /// each; and those reached inside the node's own worktree (folder id, path in the repository).
    folders: (&'a [RunFolder], &'a [(String, PathBuf)]),
}

/// `project` as one node of a run sees it: each other writable Git folder of the run at the
/// node's run worktree of it ([`WorkspacePaths::run_folder_worktree`]), or inside the node's own
/// worktree ([`WorkspacePaths::run_worktree`]) for one its own branch holds; never the user's.
fn on_run_worktrees(
    project: &Project,
    (folders, inside): (&[RunFolder], &[(String, PathBuf)]),
    workspace: &WorkspacePaths,
    run_id: &RunId,
    node_id: &NodeId,
) -> Project {
    let join = |tree: PathBuf, rel: &Path| {
        if rel.as_os_str().is_empty() {
            tree
        } else {
            tree.join(rel)
        }
    };
    let mut seen = project.clone();
    for linked in &mut seen.linked_folders {
        let own = (folders.iter()).find(|f| f.id == linked.id).and_then(|f| {
            let tree = workspace.run_folder_worktree(run_id, node_id, &f.slug)?;
            Some(join(tree, &f.prefix))
        });
        let within = (inside.iter())
            .find(|(id, _)| *id == linked.id)
            .and_then(|(_, rel)| Some(join(workspace.run_worktree(run_id, node_id)?, rel)));
        if let Some(path) = own.or(within) {
            linked.path = path;
        }
    }
    seen
}

/// The project's other writable Git folders, each with the commit a run's nodes start from
/// there: the session unit's branch head (`bases`, which also names the folders a session's run
/// works on), else the folder's `HEAD`. A plain folder of the workspace's own checkout, and in a
/// session any folder of its repository (they share the session's branches), is reached inside
/// the node's own worktree instead (folder id, its path in the repository).
async fn run_folders(
    project: &Project,
    root: &Path,
    bases: Option<&BTreeMap<String, String>>,
) -> (Vec<RunFolder>, Vec<(String, PathBuf)>) {
    let own = probe_git_workspace(root).await;
    let root = tokio::fs::canonicalize(root)
        .await
        .unwrap_or_else(|_| root.to_path_buf());
    let (mut folders, mut inside): (Vec<RunFolder>, _) = (Vec::new(), Vec::new());
    let writable = (project.linked_folders.iter())
        .filter(|f| f.access == flow_contracts::FolderAccessMode::ReadWrite);
    for folder in writable {
        let Some(info) = probe_git_workspace(&folder.path).await else {
            continue;
        };
        let repo =
            (tokio::fs::canonicalize(&folder.path).await).unwrap_or_else(|_| folder.path.clone());
        let shared = own.as_ref().filter(|o| o.common_dir == info.common_dir);
        if repo == root {
            continue;
        }
        if let Some(own) = shared
            && (own.toplevel == info.toplevel || bases.is_some())
        {
            inside.push((folder.id.clone(), info.prefix));
            continue;
        }
        let base = match bases {
            Some(bases) => match bases.get(&folder.id) {
                Some(base) => base.clone(),
                None => continue,
            },
            None => info.head_commit,
        };
        let slug: String = (folder.label.trim().chars())
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let slug = slug.trim_matches('-');
        let taken = slug.is_empty() || folders.iter().any(|f| f.slug == slug);
        folders.push(RunFolder {
            id: folder.id.clone(),
            slug: if taken {
                folder.id.clone()
            } else {
                slug.to_owned()
            },
            repo,
            prefix: info.prefix,
            base,
            in_workspace_repo: shared.is_some(),
        });
    }
    (folders, inside)
}

/// Library and plugin injection for every agent node. Plugins come only from the enablement
/// [`apply_workspace_library_injection`], built and boxed in its own frame so [`start_launch`]
/// (on the take-back/requeue stack path) does not hold the injection future on its own stack.
#[allow(clippy::too_many_arguments)]
fn apply_workspace_library_injection_boxed<'a>(
    flow: &'a mut FlowGraph,
    workspace: &'a WorkspacePaths,
    data_dir: Option<&'a Path>,
    run_id: &'a RunId,
    agents: &'a BTreeMap<AgentId, AgentProfile>,
    node_overrides: &'a BTreeMap<NodeId, AgentOverride>,
    project: Option<&'a Project>,
    harness_registry: &'a dyn HarnessRegistry,
    tools: NodeToolWiring<'a>,
    scope: PluginRunScope<'a>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = InjectionOutput> + Send + 'a>> {
    Box::pin(apply_workspace_library_injection(
        flow,
        workspace,
        data_dir,
        run_id,
        agents,
        node_overrides,
        project,
        harness_registry,
        tools,
        scope,
    ))
}

/// resolver: a plugin listed in any state other than Off or On, or that no layer turns on, adds
/// nothing. Returns the composed prompts and the run's activity notes by node.
#[allow(clippy::too_many_arguments)]
async fn apply_workspace_library_injection(
    flow: &mut FlowGraph,
    workspace: &WorkspacePaths,
    data_dir: Option<&Path>,
    run_id: &RunId,
    agents: &BTreeMap<AgentId, AgentProfile>,
    node_overrides: &BTreeMap<NodeId, AgentOverride>,
    project: Option<&Project>,
    harness_registry: &dyn HarnessRegistry,
    tools: NodeToolWiring<'_>,
    scope: PluginRunScope<'_>,
) -> InjectionOutput {
    // A settings file that exists but cannot be read means no plugin for this run (fail closed).
    let (ps, ps_error) = match tokio::fs::read_to_string(&workspace.settings_file).await {
        Ok(raw) => match serde_json::from_str::<ProjectSettingsFile>(&raw) {
            Ok(ps) => (ps, None),
            Err(e) => (ProjectSettingsFile::default(), Some(e.to_string())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (ProjectSettingsFile::default(), None)
        }
        Err(e) => (ProjectSettingsFile::default(), Some(e.to_string())),
    };
    let store = LibraryConfigStore::new(data_dir.unwrap_or_else(|| Path::new("")));
    let cfg = data_dir
        .map(|_| store.load().unwrap_or_default())
        .unwrap_or_default();
    let mut notes = Vec::new();
    let any_installed = cfg
        .installed_plugins
        .as_ref()
        .is_some_and(|l| !l.is_empty());
    if let Some(err) = ps_error.as_ref().filter(|_| any_installed) {
        let text = format!(
            "Plugins are off for this run: the project's .prometheon/settings.json cannot be read ({err})."
        );
        let agents = (flow.nodes.iter()).filter(|n| matches!(n.kind, NodeKind::Harness { .. }));
        notes.extend(agents.map(|n| (n.id.clone(), text.clone())));
    }
    // Each plugin some layer turns on is held first (one being uninstalled is left out), then
    // read as `GET /api/plugins` reads it for this workspace, off the async threads; a plugin no
    // layer turns on is neither read nor hashed.
    let candidates = if ps_error.is_some() || !any_installed {
        BTreeSet::new()
    } else {
        plugins_some_layer_turns_on(&cfg, &ps, flow, agents, node_overrides)
    };
    let mut holds: Vec<(PluginId, PluginHold)> = Vec::new();
    let agent_nodes: Vec<&NodeId> = (flow.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::Harness { .. } | NodeKind::Code { .. }))
        .map(|n| &n.id)
        .collect();
    for id in candidates {
        match tools.inflight.hold(&id) {
            Some(hold) => holds.push((id, hold)),
            None => {
                let text =
                    format!("Plugin {id} is being uninstalled, so this run goes without it.");
                notes.extend(agent_nodes.iter().map(|n| ((*n).clone(), text.clone())));
            }
        }
    }
    let listed = if holds.is_empty() {
        Vec::new()
    } else {
        let (c, root) = (cfg.clone(), workspace.workspace_root.clone());
        let ids: BTreeSet<PluginId> = holds.iter().map(|(id, _)| id.clone()).collect();
        let read = move || plugins_routes::installed_entries_of(&c, &root, &ids);
        tokio::task::spawn_blocking(read).await.unwrap_or_default()
    };
    finish_workspace_library_injection(
        flow,
        workspace,
        &store,
        &cfg,
        &ps,
        listed,
        holds,
        notes,
        run_id,
        agents,
        node_overrides,
        project,
        harness_registry,
        tools,
        scope,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish_workspace_library_injection(
    flow: &mut FlowGraph,
    workspace: &WorkspacePaths,
    store: &LibraryConfigStore,
    cfg: &flow_contracts::LibrarySourcesConfigFile,
    ps: &ProjectSettingsFile,
    listed: Vec<flow_contracts::PluginListEntry>,
    holds: Vec<(PluginId, PluginHold)>,
    mut notes: Vec<(NodeId, String)>,
    run_id: &RunId,
    agents: &BTreeMap<AgentId, AgentProfile>,
    node_overrides: &BTreeMap<NodeId, AgentOverride>,
    project: Option<&Project>,
    harness_registry: &dyn HarnessRegistry,
    tools: NodeToolWiring<'_>,
    scope: PluginRunScope<'_>,
) -> InjectionOutput {
    let res_agent = |p: &AgentProfile, nid: &NodeId| {
        resolve_agent(
            p,
            &(scope.changes).layers(nid, Some(&p.id), node_overrides.get(nid)),
        )
    };
    let installed: Vec<InstalledPluginInput<'_>> = (listed.iter())
        .filter_map(|e| {
            Some(InstalledPluginInput {
                record: e.record.as_ref()?,
                manifest: &e.manifest,
                compatibility: &e.compatibility,
                review_hash: &e.review_hash,
                pin_matches: matches!(e.state, PluginState::Off | PluginState::On),
            })
        })
        .collect();
    // A Git plugin some node would have on, but whose files this project has no copy of yet:
    // said in the run instead of dropped in silence.
    let unfetched: Vec<InstalledPluginInput<'_>> = (listed.iter())
        .filter(|e| e.state_reason.as_deref() == Some(plugins_routes::NOT_FETCHED))
        .filter_map(|e| {
            Some(InstalledPluginInput {
                record: e.record.as_ref()?,
                manifest: &e.manifest,
                compatibility: &e.compatibility,
                review_hash: &e.review_hash,
                pin_matches: true,
            })
        })
        .collect();
    let mut note_unfetched = |node: &NodeId, layers: &PluginLayerInputs<'_>, approved: bool| {
        for p in run_plugins_for(&unfetched, layers, PluginRunKind::Work, approved) {
            let id = &p.plugin.plugin_id;
            notes.push((
                node.clone(),
                format!("Plugin {id} is not fetched into this project yet; turn it on again or update it."),
            ));
        }
    };
    // Per node: the plugins of its work invocations and, a subset, of the consults it answers.
    let unapproved_write_switch_ids = flow
        .ui_meta
        .as_ref()
        .and_then(|m| m.unapproved_write_switch_node_ids.as_deref())
        .unwrap_or(&[]);
    let merged_node_ov = |node: &flow_contracts::FlowNode| match (
        node_overrides.get(&node.id),
        node.ui_meta
            .as_ref()
            .and_then(|m| m.override_patch.as_ref()),
    ) {
        (Some(base), Some(patch)) => Some(crate::overrides_db::merge_agent_override(base, patch)),
        (Some(ov), None) | (None, Some(ov)) => Some(ov.clone()),
        (None, None) => None,
    };
    let resolve_switches_for = |switch_layers: &[(OverrideLayer, &AgentOverride)],
                                kind: PluginRunKind,
                                unapproved: bool|
     -> BTreeMap<PluginId, BTreeMap<String, bool>> {
        let mut by_plugin = BTreeMap::new();
        for p in &installed {
            let declared = p
                .manifest
                .contributes
                .as_ref()
                .map_or(&[][..], |c| c.agent_switches.as_slice());
            if declared.is_empty() {
                continue;
            }
            let resolved = flow_engine::plugin_enablement::resolve_plugin_switches(
                &p.record.plugin_id,
                declared,
                switch_layers,
                kind,
                unapproved,
            );
            by_plugin.insert(p.record.plugin_id.clone(), resolved.values);
        }
        by_plugin
    };
    let mut run_plugins: BTreeMap<NodeId, Vec<RunPlugin>> = BTreeMap::new();
    let mut consult_plugins: BTreeMap<NodeId, Vec<RunPlugin>> = BTreeMap::new();
    let mut node_work_switches: BTreeMap<NodeId, BTreeMap<PluginId, BTreeMap<String, bool>>> =
        BTreeMap::new();
    let mut node_consult_switches: BTreeMap<NodeId, BTreeMap<PluginId, BTreeMap<String, bool>>> =
        BTreeMap::new();
    let mut code_plugins: Vec<Vec<RunPlugin>> = Vec::new();
    for node in &flow.nodes {
        let session_plugins = scope
            .changes
            .session
            .and_then(|by_node| by_node.get(&node.id))
            .and_then(|o| o.plugins.as_ref());
        // A Code node reaches the plugins on for its own work (no agent layers) through the helper.
        if matches!(node.kind, NodeKind::Code { .. }) && !installed.is_empty() {
            let node_ov = merged_node_ov(node);
            let flow_node = node_ov.as_ref().and_then(|o| o.plugins.as_ref());
            let layers = PluginLayerInputs {
                app_settings: &cfg.plugin_settings,
                project: ps,
                agent_file: None,
                agent: None,
                flow_node,
                session: session_plugins,
            };
            let approved =
                !flow_engine::plugin_enablement::has_non_switch_plugin_changes(flow_node);
            note_unfetched(&node.id, &layers, approved);
            let work = run_plugins_for(&installed, &layers, PluginRunKind::Work, approved);
            let switch_layers = (scope.changes).layers(&node.id, None, node_ov.as_ref());
            let unapproved = unapproved_write_switch_ids.contains(&node.id);
            let switches = resolve_switches_for(&switch_layers, PluginRunKind::Work, unapproved);
            let saved = SavedPluginLayers {
                agent_id: None,
                agent_file: None,
                flow_node: flow_node.cloned(),
                ..SavedPluginLayers::default()
            }
            .with_plugin_switches(
                (run_id, &node.id, PluginRunKind::Work),
                PluginRunKind::Work,
                switches,
            );
            (tools.plugins).offer((run_id, &node.id, PluginRunKind::Work), &work, saved);
            code_plugins.push(work);
        }
        let NodeKind::Harness {
            agent_id: Some(aid),
            ..
        } = &node.kind
        else {
            continue;
        };
        let Some(profile) = agents.get(aid).filter(|_| !installed.is_empty()) else {
            continue;
        };
        let node_ov = merged_node_ov(node);
        let agent = project_agent_plugins(&profile.id, ps);
        let agent_file = profile.ui_meta.as_ref().and_then(|m| m.plugins.as_ref());
        let flow_node = node_ov.as_ref().and_then(|o| o.plugins.as_ref());
        let layers = PluginLayerInputs {
            app_settings: &cfg.plugin_settings,
            project: ps,
            agent_file,
            agent: agent.as_ref(),
            flow_node,
            session: session_plugins,
        };
        // Approved only while neither definition file changes plugin enablement/settings/providers:
        // switches alone on an agent or flow step do not turn a plugin on.
        let approved = !flow_engine::plugin_enablement::has_non_switch_plugin_changes(agent_file)
            && !flow_engine::plugin_enablement::has_non_switch_plugin_changes(flow_node);
        note_unfetched(&node.id, &layers, approved);
        let resolve = |kind| run_plugins_for(&installed, &layers, kind, approved);
        let work = resolve(PluginRunKind::Work);
        let consult = resolve(PluginRunKind::Consult);
        let agent_base = AgentOverride {
            plugins: agent_file.cloned(),
            legacy_fields: profile
                .ui_meta
                .as_ref()
                .map(|m| m.legacy_fields.clone())
                .unwrap_or_default(),
            ..AgentOverride::default()
        };
        let mut switch_layers = vec![(OverrideLayer::Agent, &agent_base)];
        switch_layers.extend((scope.changes).layers(&node.id, Some(&profile.id), node_ov.as_ref()));
        // Only persisted quarantine entries force write switches off over higher layers.
        let unapproved = unapproved_write_switch_ids.contains(&node.id);
        let work_switches = resolve_switches_for(&switch_layers, PluginRunKind::Work, unapproved);
        let consult_switches =
            resolve_switches_for(&switch_layers, PluginRunKind::Consult, unapproved);
        // Each kind of invocation is offered the host modules its own resolution turns on.
        let named = |ps: &[RunPlugin]| -> Vec<_> {
            (ps.iter())
                .map(|p| {
                    let i = (installed.iter()).find(|i| i.record.plugin_id == p.plugin.plugin_id);
                    let module = i.and_then(|i| i.manifest.host_module.clone());
                    (p.plugin.plugin_id.clone(), module)
                })
                .collect()
        };
        let (offer, id) = (tools.modules, &node.id);
        offer.offer((run_id, id, PluginRunKind::Work), &named(&work));
        offer.offer((run_id, id, PluginRunKind::Consult), &named(&consult));
        let saved = SavedPluginLayers {
            agent_id: Some(profile.id.clone()),
            agent_file: agent_file.cloned(),
            flow_node: flow_node.cloned(),
            ..SavedPluginLayers::default()
        };
        (tools.plugins).offer(
            (run_id, id, PluginRunKind::Work),
            &work,
            saved.clone().with_plugin_switches(
                (run_id, id, PluginRunKind::Work),
                PluginRunKind::Work,
                work_switches.clone(),
            ),
        );
        (tools.plugins).offer(
            (run_id, id, PluginRunKind::Consult),
            &consult,
            saved.with_plugin_switches(
                (run_id, id, PluginRunKind::Consult),
                PluginRunKind::Consult,
                consult_switches.clone(),
            ),
        );
        if !work.is_empty() {
            node_work_switches.insert(node.id.clone(), work_switches);
            node_consult_switches.insert(node.id.clone(), consult_switches);
            consult_plugins.insert(node.id.clone(), consult);
            run_plugins.insert(node.id.clone(), work);
        }
    }
    // A node holds each tool of its agent that only one run may use at a time: an enabled local
    // MCP server with "one at a time" on, unless the node's override takes it away.
    let exclusive: Vec<&LibraryItemId> = (cfg.local_mcp_servers.iter())
        .filter(|m| m.enabled && m.one_at_a_time == Some(true))
        .map(|m| &m.id)
        .collect();
    let one_at_a_time: BTreeMap<NodeId, Vec<LibraryItemId>> = (flow.nodes.iter())
        .filter(|_| !exclusive.is_empty())
        .filter_map(|n| {
            let NodeKind::Harness {
                agent_id: Some(aid),
                ..
            } = &n.kind
            else {
                return None;
            };
            let ids = res_agent(agents.get(aid)?, &n.id).tools.library_item_ids;
            let held: Vec<LibraryItemId> = (exclusive.iter())
                .filter(|tool| ids.iter().any(|id| id == tool.as_str()))
                .map(|tool| (*tool).clone())
                .collect();
            (!held.is_empty()).then(|| (n.id.clone(), held))
        })
        .collect();
    let has_refs = flow.nodes.iter().any(|n| matches!(&n.kind, NodeKind::Harness { agent_id: Some(aid), .. } if agents.get(aid).is_some_and(|p| !res_agent(p, &n.id).tools.library_item_ids.is_empty())));
    let any_granted = (flow.nodes.iter()).any(|n| tools.granted(run_id, &n.id).is_some());
    // Only the plugins some node's work, consult or Code node uses stay held for the run.
    let used: BTreeSet<&PluginId> = (run_plugins.values().chain(consult_plugins.values()))
        .chain(&code_plugins)
        .flatten()
        .map(|p| &p.plugin.plugin_id)
        .collect();
    let holds: Vec<PluginHold> = (holds.into_iter())
        .filter(|(id, _)| used.contains(id))
        .map(|(_, hold)| hold)
        .collect();
    if !has_refs
        && run_plugins.is_empty()
        && project.is_none()
        && !any_granted
        && tools.question_parts.is_empty()
    {
        return (
            BTreeMap::new(),
            BTreeMap::new(),
            notes,
            BTreeMap::new(),
            holds,
            BTreeMap::new(),
            one_at_a_time,
            BTreeMap::new(),
        );
    }

    let mut catalog = Vec::new();
    let installed_sources = InstalledPluginExclusions::of(cfg);
    if has_refs || !run_plugins.is_empty() {
        catalog.extend(
            store
                .discover_builtin_plugin_sources()
                .into_iter()
                .flat_map(|(s, d)| load_source_items(&s, &d)),
        );
        for src in &cfg.sources {
            let dir = match src.kind {
                LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
                    Some(PathBuf::from(&src.location)).filter(|p| p.is_dir())
                }
                // An installed Git plugin loads only from a Git copy.
                LibrarySourceKind::GitHub => workspace.library_source_dir(&src.id).filter(|p| {
                    p.is_dir()
                        && (!installed_sources.source_ids.contains(&src.id)
                            || p.join(".git").is_dir())
                }),
                LibrarySourceKind::LocalMcp => None,
            };
            if let Some(d) = dir {
                catalog.extend(load_source_items(src, &d));
            }
        }
        // An installed plugin's package adds only its plugin entry, and only through the
        // resolver (the assembler matches it to an effective plugin of the same source).
        catalog.retain(|e| {
            e.item.kind == LibraryItemKind::Plugin
                || !installed_sources.excludes(&e.item.source_id, e.item.plugin_manifest.as_ref())
        });
        catalog.extend(
            cfg.local_mcp_servers
                .iter()
                .map(LibraryInjectionItem::from_local_mcp),
        );
    }

    let with_root_placeholder = |proj: &Project| {
        let mut rp = proj.clone();
        let ph = PathBuf::from("{{project.root_path}}");
        rp.linked_folders
            .iter_mut()
            .filter(|f| f.path == proj.root_path)
            .for_each(|f| f.path.clone_from(&ph));
        rp.root_path = ph;
        rp
    };

    let (mut composed_prompts_out, mut consult_prompts_out) = (BTreeMap::new(), BTreeMap::new());
    let (mut plugin_servers, mut node_servers) = (BTreeMap::new(), BTreeMap::new());
    let mut prepends = BTreeMap::new();
    // The OS baseline variable NAMES a plugin server inherits (never values).
    let baseline: Vec<String> = flow_harnesses::os_baseline_env_names()
        .map(str::to_owned)
        .collect();
    for node in &mut flow.nodes {
        let NodeKind::Harness {
            agent_id: Some(aid),
            harness_id: Some(hid),
            args_template,
            prompt_template,
            env,
            scratch_files,
            stdin,
            ..
        } = &mut node.kind
        else {
            continue;
        };
        let (Some(profile), Some(harness)) = (agents.get(aid), harness_registry.get(hid)) else {
            continue;
        };
        let resolved = res_agent(profile, &node.id);
        // Each other writable Git folder is named by this node's worktree of it.
        let node_project =
            project.map(|p| on_run_worktrees(p, scope.folders, workspace, run_id, &node.id));
        let (project, run_project) = (
            node_project.as_ref(),
            node_project.as_ref().map(with_root_placeholder),
        );
        let plugins = run_plugins.get(&node.id).map_or(&[][..], Vec::as_slice);
        let effective = |e: &LibraryInjectionItem| {
            let m = e.item.plugin_manifest.as_ref();
            m.is_some_and(|m| {
                (plugins.iter()).any(|p| {
                    p.plugin.plugin_id.as_str() == m.plugin_id && p.source_id == e.item.source_id
                })
            })
        };
        let attached: Vec<_> = catalog
            .iter()
            .filter(|e| {
                (resolved.tools.library_item_ids.iter()).any(|id| id == e.item.id.as_str())
                    || (e.item.kind == LibraryItemKind::Plugin && effective(e))
            })
            .cloned()
            .collect();

        let caps = harness.harness_capabilities();
        let assemble = |kind, plugins: &[RunPlugin], plugin_switches| {
            let ctx = PluginRunContext {
                node_id: &node.id,
                agent_id: Some(aid),
                session_id: scope.session.map(|(s, _)| s),
                turn_id: scope.session.map(|(_, t)| t),
                kind,
                plugins,
                baseline_env_names: if plugins.is_empty() { &[] } else { &baseline },
            };
            match plugin_switches {
                Some(s) => flow_engine::library_inject::assemble_library_injection_with_switches(
                    &resolved.tools,
                    &attached,
                    &caps,
                    workspace,
                    run_id,
                    &ctx,
                    Some(s),
                ),
                None => assemble_library_injection(
                    &resolved.tools,
                    &attached,
                    &caps,
                    workspace,
                    run_id,
                    &ctx,
                ),
            }
        };
        let mut asm = assemble(
            PluginRunKind::Work,
            plugins,
            node_work_switches.get(&node.id),
        );
        notes.extend(asm.withheld_plugin_servers.iter().map(|id| {
            let note = format!(
                "Plugin {id}'s server was not started for this step: one plugin server runs per step."
            );
            (node.id.clone(), note)
        }));
        // A node working in a Git worktree gives its plugin server that worktree as its
        // workspace root; the plugin's data folder stays the project's one folder.
        if let Some(root) = asm.env.set.get_mut("PROMETHEON_WORKSPACE_ROOT")
            && scope.is_git_workspace
            && let Some(tree) = workspace.run_worktree(run_id, &node.id)
        {
            *root = tree.to_string_lossy().into_owned();
        }
        let node_questions = tools.question_parts.get(&node.id);
        let work_runtime: &[ComposedPromptPart] = match node_questions {
            Some((work_part, _)) => std::slice::from_ref(work_part),
            None => &[],
        };
        let consult_runtime: &[ComposedPromptPart] = match node_questions {
            Some((_, consult_part)) => std::slice::from_ref(consult_part),
            None => &[],
        };
        let skills_and_rules = node_skills_and_rules(&attached, &asm.plugin_skills);
        let compose = |skills: &[(&str, &str)], runtime: &[ComposedPromptPart]| match project {
            Some(proj) => Some(compose_system_prompt_with_runtime_parts(
                &resolved.system_prompt,
                Some(&resolved.name),
                proj,
                skills,
                resolved.output_contract.kind(),
                runtime,
            )),
            None => compose_agent_and_skills_without_project(
                &resolved.system_prompt,
                &resolved.name,
                skills,
                runtime,
            ),
        };
        if let Some(mut composed) = compose(&skills_and_rules, work_runtime) {
            label_plugin_skill_parts(&mut composed.parts, &asm);
            composed_prompts_out.insert(node.id.clone(), composed);
        }
        // A consult of this node gets the plugins and question rules resolved for a consult,
        // never the work ones.
        if let Some(consult) = consult_plugins.get(&node.id) {
            let consult_asm = assemble(
                PluginRunKind::Consult,
                consult,
                node_consult_switches.get(&node.id),
            );
            let skills = node_skills_and_rules(&attached, &consult_asm.plugin_skills);
            let mut parts = compose(&skills, consult_runtime)
                .map(|c| c.parts)
                .unwrap_or_default();
            label_plugin_skill_parts(&mut parts, &consult_asm);
            consult_prompts_out.insert(node.id.clone(), parts);
        } else if !consult_runtime.is_empty() {
            let mut parts = compose(&skills_and_rules, consult_runtime)
                .map(|c| c.parts)
                .unwrap_or_default();
            label_plugin_skill_parts(&mut parts, &asm);
            consult_prompts_out.insert(node.id.clone(), parts);
        }

        let granted = tools.granted(run_id, &node.id);
        if attached.is_empty()
            && run_project.is_none()
            && granted.is_none()
            && work_runtime.is_empty()
        {
            continue;
        }

        let sys = if let Some(ref rp) = run_project {
            let exec_skills: &[(&str, &str)] = if caps.system_prompt {
                &skills_and_rules
            } else {
                &[]
            };
            compose_system_prompt_with_runtime_parts(
                &resolved.system_prompt,
                Some(&resolved.name),
                rp,
                exec_skills,
                resolved.output_contract.kind(),
                work_runtime,
            )
            .rendered
        } else {
            let mut s = resolved.system_prompt.clone();
            if !asm.system_prompt_append.is_empty() {
                if !s.trim().is_empty() {
                    s.push_str("\n\n");
                }
                s.push_str(&asm.system_prompt_append);
            }
            for part in work_runtime {
                if !s.trim().is_empty() {
                    s.push_str("\n\n");
                }
                s.push_str(&part.content);
            }
            s
        };
        let invocation = AgentInvocation {
            read_only_dirs: None,
            model: resolved.model.clone(),
            effort: resolved.effort.clone(),
            system_prompt: sys,
            prompt: "{{prompt}}".into(),
            conversation: ConversationMode::Fresh,
            permissions: asm.permissions,
            working_dir: PathBuf::new(),
            extra_dirs: Vec::new(),
            mcp_servers: asm.mcp_servers,
            scratch_dir: workspace
                .run_scratch_dir(run_id, &node.id)
                .unwrap_or_default(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: Some(workspace.workspace_root.clone()),
            // The node's layers as its agent was resolved with: the project's switch counts.
            sub_agents: flow_engine::invocation_sub_agents(
                (scope
                    .changes
                    .layers(&node.id, Some(&profile.id), node_overrides.get(&node.id)))
                .iter()
                .rev()
                .find_map(|(_, ov)| ov.sub_agents),
                caps.sub_agents,
            ),
        };
        // A granted node reaches the tool service the way every invocation does: the tool MCP
        // server beside its library ones when its CLI takes MCP (else the runner's PATH helper).
        // The plugin whose MCP server this command carries (at most one per step).
        let wired = plugins.iter().find(|p| {
            let id = p.plugin.plugin_id.as_str();
            invocation.mcp_servers.iter().any(|s| s.name == id)
        });
        if !invocation.mcp_servers.is_empty() {
            node_servers.insert(node.id.clone(), invocation.mcp_servers.clone());
        }
        let (cmd, servers) = match granted {
            Some(grants) => {
                let (endpoint, helper) = (tools.endpoint, tools.helper);
                let kind = InvocationKind::Work;
                let plan = plan_tool_run(
                    harness.as_ref(),
                    kind,
                    &invocation,
                    grants,
                    endpoint,
                    helper,
                );
                // As `plan_tool_run` built it: the tool server replaces a server of its name.
                let wiring = &plan.wiring.mcp_servers;
                let mut servers = invocation.mcp_servers.clone();
                servers.retain(|s| wiring.iter().all(|w| w.name != s.name));
                servers.extend(wiring.iter().cloned());
                (plan.command_line, servers)
            }
            None => (
                harness.build_invocation(&invocation),
                invocation.mcp_servers.clone(),
            ),
        };
        if let Some(p) = wired.filter(|p| {
            servers
                .iter()
                .any(|s| s.name == p.plugin.plugin_id.as_str())
        }) {
            let server = crate::agent_executor::WiredPluginServer {
                plugin_id: p.plugin.plugin_id.clone(),
                source_id: p.source_id.clone(),
                servers,
            };
            plugin_servers.insert(node.id.clone(), server);
        }
        *args_template = cmd.args;
        *stdin = cmd.stdin;
        let mut menv = cmd.env;
        menv.remove.extend(asm.env.remove);
        menv.set.extend(asm.env.set);
        *env = (!menv.set.is_empty() || !menv.remove.is_empty()).then_some(menv);
        let mut msf = cmd.scratch_files;
        msf.extend(asm.scratch_files);
        *scratch_files = (!msf.is_empty()).then_some(msf);
        if !asm.task_prompt_prepend.is_empty() {
            *prompt_template = if prompt_template.trim().is_empty() {
                asm.task_prompt_prepend.clone()
            } else {
                format!("{}\n\n{prompt_template}", asm.task_prompt_prepend)
            };
            prepends.insert(node.id.clone(), asm.task_prompt_prepend);
        }
    }
    (
        composed_prompts_out,
        consult_prompts_out,
        notes,
        plugin_servers,
        holds,
        node_servers,
        one_at_a_time,
        prepends,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_run_of_a_flow_that_hands_on_to_the_next_round_or_talks_back_is_refused() {
        let launch = |connections: serde_json::Value| -> RunLaunch {
            let config = serde_json::json!({
                "schema_version": 1, "flow_id": "flw_r", "name": "R", "description": "",
                "is_template": false, "engine_class": "TurnRoundFlowEngine",
                "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
                "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
                "turns": [{"id": "s", "order_index": 1, "title": "S", "description": ""}],
                "inputs": [], "loops": [],
                "agents": [
                    {"node_id": "a", "label": "a", "agent_id": "agt_a", "turn_id": "s", "position": {"x": 1, "y": 0}},
                    {"node_id": "b", "label": "b", "agent_id": "agt_b", "turn_id": "s", "position": {"x": 2, "y": 0}}
                ],
                "connections": connections,
            });
            let config = serde_json::from_value(config).unwrap_or_else(|e| panic!("config: {e}"));
            RunLaunch::Config {
                config,
                workspace_root: PathBuf::from("/w"),
                brief: String::new(),
            }
        };
        let link = |from: &str, to: &str, interaction: &str| {
            serde_json::json!({"id": format!("{from}>{to}"), "from_node": from, "from_port": "text",
                "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": interaction})
        };
        let off = BTreeSet::new();
        let handoff = link("a", "b", "OutputHandoff");
        let alone = launch(serde_json::json!([handoff.clone()]));
        assert_eq!(plain_run_refusal(&alone, &off), None);
        let one_way_talk = link("a", "b", "Conversation");
        assert_eq!(
            plain_run_refusal(&launch(serde_json::json!([one_way_talk])), &off),
            None
        );
        for back in [
            link("b", "a", "NextRound"),
            link("b", "b", "NextRound"),
            link("b", "a", "Conversation"),
        ] {
            let both = launch(serde_json::json!([handoff.clone(), back.clone()]));
            let refused = plain_run_refusal(&both, &off);
            let refused = refused.unwrap_or_default();
            assert!(
                refused.ends_with("Start it as a session."),
                "{back}: {refused}"
            );
        }
    }

    #[test]
    fn an_off_plugin_leaves_the_composed_system_prompt_byte_identical() {
        let manifest: flow_contracts::PrometheonPluginManifest = serde_json::from_str(
            include_str!("../../../plugins/knowledge/prometheon-plugin.json"),
        )
        .unwrap_or_else(|e| panic!("manifest: {e}"));
        let item = |id: &str, kind, text: &str| LibraryInjectionItem {
            item: flow_contracts::LibraryScannedItem {
                id: flow_contracts::LibraryItemId::new(id),
                source_id: flow_contracts::LibrarySourceId::new("src"),
                kind,
                name: id.to_owned(),
                description: String::new(),
                rel_path: String::new(),
                env_names: Vec::new(),
                warnings: Vec::new(),
                // Turned on by a catalog flag (legacy `enabled_plugins`), not by the resolver.
                enabled: true,
                usage_count: 0,
                cli_support: Vec::new(),
                plugin_manifest: (kind == LibraryItemKind::Plugin).then(|| manifest.clone()),
                content_preview: None,
            },
            resolved_content: Some(text.to_owned()),
            resolved_root_dir: None,
            mcp_def: None,
        };
        let rule = item("rule", LibraryItemKind::Rule, "Keep it pure.");
        let with_plugin = [
            rule.clone(),
            item("knowledge", LibraryItemKind::Plugin, "Plugin text"),
        ];
        let (ws, run_id, node) = (
            WorkspacePaths::of(Path::new("/w")),
            RunId::from("run"),
            NodeId::from("n"),
        );
        let caps = flow_contracts::HarnessCapabilities {
            system_prompt: true,
            mcp: true,
            ..Default::default()
        };
        let compose = |attached: &[LibraryInjectionItem]| {
            let ctx = PluginRunContext {
                node_id: &node,
                agent_id: None,
                session_id: None,
                turn_id: None,
                kind: PluginRunKind::Work,
                plugins: &[],
                baseline_env_names: &[],
            };
            let perms = flow_contracts::ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: true,
                library_item_ids: Vec::new(),
            };
            let asm = assemble_library_injection(&perms, attached, &caps, &ws, &run_id, &ctx);
            let skills = node_skills_and_rules(attached, &asm.plugin_skills);
            let composed = compose_agent_and_skills_without_project("Be brief.", "a", &skills, &[]);
            (composed, asm)
        };
        let (with, without) = (compose(&with_plugin), compose(&[rule]));
        assert_eq!(with, without);
        assert!(with.0.is_some_and(|c| !c.rendered.contains("Plugin text")));
    }

    /// A plugin's skill is labelled with its plugin, while a library skill of the same name keeps
    /// its label, and the composed prompt's bytes are the same as before the labels.
    #[test]
    fn plugin_skill_labels_name_their_own_plugin_and_leave_the_prompt_bytes_unchanged() {
        let skill = LibraryInjectionItem {
            item: flow_contracts::LibraryScannedItem {
                id: flow_contracts::LibraryItemId::new("notes"),
                source_id: flow_contracts::LibrarySourceId::new("src"),
                kind: LibraryItemKind::Skill,
                name: "Brain notes".to_owned(),
                description: String::new(),
                rel_path: String::new(),
                env_names: Vec::new(),
                warnings: Vec::new(),
                enabled: true,
                usage_count: 0,
                cli_support: Vec::new(),
                plugin_manifest: None,
                content_preview: None,
            },
            resolved_content: Some("Library text".to_owned()),
            resolved_root_dir: None,
            mcp_def: None,
        };
        let (ws, run_id, node) = (
            WorkspacePaths::of(Path::new("/w")),
            RunId::from("run"),
            NodeId::from("n"),
        );
        let ctx = PluginRunContext {
            node_id: &node,
            agent_id: None,
            session_id: None,
            turn_id: None,
            kind: PluginRunKind::Work,
            plugins: &[],
            baseline_env_names: &[],
        };
        let perms = flow_contracts::ToolPermissions {
            read: true,
            edit: true,
            shell: true,
            web: true,
            library_item_ids: Vec::new(),
        };
        let caps = flow_contracts::HarnessCapabilities {
            system_prompt: true,
            ..Default::default()
        };
        let attached = [skill];
        let mut asm = assemble_library_injection(&perms, &attached, &caps, &ws, &run_id, &ctx);
        // Two plugins name a skill alike: each is labelled with its own plugin.
        for (plugin, text) in [("brain", " Plugin text "), ("other", "Other text")] {
            (asm.plugin_skills).push(("Brain notes".to_owned(), text.to_owned()));
            (asm.plugin_skill_owners).push(Some(PluginId::new(plugin)));
        }
        let skills = node_skills_and_rules(&attached, &asm.plugin_skills);
        let before = compose_agent_and_skills_without_project("Be brief.", "a", &skills, &[])
            .unwrap_or_else(|| panic!("composed"));
        let mut after = before.clone();
        label_plugin_skill_parts(&mut after.parts, &asm);
        let text = |c: &ComposedSystemPrompt| {
            (c.parts.iter().map(|p| p.content.as_str()))
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        assert_eq!(
            (text(&after), &after.rendered),
            (text(&before), &before.rendered)
        );
        let labels: Vec<_> = (after.parts.iter())
            .map(|p| (p.origin, p.source.as_deref()))
            .collect();
        assert_eq!(
            labels,
            [
                (PromptPartOrigin::AgentSystem, Some("a")),
                (PromptPartOrigin::SkillsAndRules, Some("Brain notes")),
                (PromptPartOrigin::PluginSkill, Some("brain/Brain notes")),
                (PromptPartOrigin::PluginSkill, Some("other/Brain notes")),
            ]
        );
    }

    /// A consult of a node is composed from the plugins resolved for a consult, which never hold
    /// a plugin that is off for a consult.
    #[tokio::test]
    async fn a_consult_gets_the_plugins_resolved_for_a_consult() {
        let tmp = tempfile::TempDir::new().unwrap_or_else(|e| panic!("tmp: {e}"));
        let (data, ws, plugin) = (
            tmp.path().join("data"),
            tmp.path().join("ws"),
            tmp.path().join("p"),
        );
        for d in [&data, &ws, &plugin] {
            std::fs::create_dir_all(d).unwrap_or_else(|e| panic!("dir: {e}"));
        }
        let manifest = serde_json::json!({ "schema_version": 2, "plugin_id": "consult-probe",
            "name": "Probe", "version": "1.0.0", "description": "Probe.", "capabilities": ["skill"],
            "env_names": [], "skill_file": "SKILL.md", "settings_schema": [{ "key": "w",
            "label": "W", "field_type": "boolean", "default_value": false, "permission": true }] });
        std::fs::write(plugin.join("prometheon-plugin.json"), manifest.to_string())
            .and_then(|()| std::fs::write(plugin.join("SKILL.md"), "PROBE-SKILL\n"))
            .unwrap_or_else(|e| panic!("plugin: {e}"));
        let store = LibraryConfigStore::new(&data);
        let installed = plugins_routes::install_approved(&store, &plugin, true).await;
        assert_eq!(installed, Ok(()));

        let profile = (crate::agent_configs::preconfigured_agent_profiles().into_iter())
            .find(|p| matches!(&p.runtime, AgentRuntimeConfig::CliHarness { provider, .. } if provider.as_str() == "ClaudeCode"))
            .unwrap_or_else(|| panic!("a claude agent"));
        let node = NodeId::from("n");
        let kind = NodeKind::Harness {
            cli_bin: "claude".into(),
            args_template: Vec::new(),
            prompt_template: "{{prompt}}".into(),
            output_globs: Vec::new(),
            agent_id: Some(profile.id.clone()),
            harness_id: Some(HarnessId::new("ClaudeCode")),
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: None,
        };
        let (inputs, outputs) = flow_contracts::default_ports_for_kind(&kind);
        let mut flow = FlowGraph {
            id: FlowId::from("f"),
            name: "f".into(),
            description: String::new(),
            nodes: vec![flow_contracts::FlowNode {
                id: node.clone(),
                label: "n".into(),
                position: flow_contracts::NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };
        let agents = BTreeMap::from([(profile.id.clone(), profile)]);
        let registry = flow_harnesses::DefaultHarnessRegistry::default();
        let endpoint = ToolEndpoint {
            base_url: String::new(),
        };
        let (work, consult, notes, _, _, _, _, _) = apply_workspace_library_injection(
            &mut flow,
            &WorkspacePaths::of(&ws),
            Some(&data),
            &RunId::from("run"),
            &agents,
            &BTreeMap::new(),
            None,
            &registry,
            NodeToolWiring {
                planned: &BTreeMap::new(),
                question_parts: &BTreeMap::new(),
                endpoint: &endpoint,
                helper: Path::new(""),
                modules: &crate::plugin_modules::HostModuleRegistry::default(),
                plugins: &crate::tool_service::PluginOffers::default(),
                inflight: &Arc::default(),
            },
            PluginRunScope {
                session: None,
                changes: RunAgentChanges::default(),
                is_git_workspace: false,
                folders: (&[], &[]),
            },
        )
        .await;
        let rendered =
            |m: &BTreeMap<NodeId, ComposedSystemPrompt>| m.get(&node).map(|c| c.rendered.clone());
        assert!(
            rendered(&work).is_some_and(|r| r.contains("PROBE-SKILL")),
            "{work:?}"
        );
        // The consult prompt is composed from the consult resolution (here the same plugin, its
        // permission setting forced safe).
        let consult_text = consult.get(&node).map(|parts| {
            parts
                .iter()
                .map(|p| p.content.clone())
                .collect::<Vec<_>>()
                .join("\n")
        });
        assert!(
            consult_text.is_some_and(|r| r.contains("PROBE-SKILL")),
            "{consult:?}"
        );
        assert!(notes.is_empty());

        // A plugin off for a consult (a permission setting with no safe value: only a manifest
        // that skipped validation) is in the work resolution and not in the consult one.
        let no_safe: flow_contracts::PrometheonPluginManifest = serde_json::from_value(serde_json::json!({
            "schema_version": 2, "plugin_id": "p", "name": "P", "version": "1.0.0", "description": "P",
            "capabilities": ["skill"], "env_names": [], "settings_schema": [{ "key": "w",
            "label": "W", "field_type": "boolean", "permission": true }] }))
        .unwrap_or_else(|e| panic!("manifest: {e}"));
        let hash = flow_contracts::Blake3Hash::new("h");
        let record: flow_contracts::InstalledPluginRecord = serde_json::from_value(serde_json::json!({
            "plugin_id": "p", "source_id": "s", "version": "1.0.0",
            "pin": { "kind": "commit", "commit": "c" }, "app_enabled": true,
            "approval": { "status": "approved", "review": flow_contracts::PluginTrustReview::default(),
                "review_hash": "h", "approved_at_utc_ms": 1 } }))
        .unwrap_or_else(|e| panic!("record: {e}"));
        let installed = [InstalledPluginInput {
            record: &record,
            manifest: &no_safe,
            compatibility: &flow_contracts::PluginCompatibility::Compatible,
            review_hash: &hash,
            pin_matches: true,
        }];
        let ps = ProjectSettingsFile::default();
        let app = BTreeMap::new();
        let layers = PluginLayerInputs {
            app_settings: &app,
            project: &ps,
            agent_file: None,
            agent: None,
            flow_node: None,
            session: None,
        };
        let ids = |kind| run_plugins_for(&installed, &layers, kind, true).len();
        assert_eq!(
            (ids(PluginRunKind::Work), ids(PluginRunKind::Consult)),
            (1, 0)
        );
    }

    #[test]
    fn coalesce_buffer_merges_per_node_and_stream_without_losing_bytes() {
        let mut buf = LogCoalesceBuffer::default();
        let run_id = RunId::from("run-coalesce");
        let node_a = NodeId::from("node_a");
        let node_b = NodeId::from("node_b");

        buf.push(node_a.clone(), LogStream::Stdout, "line-1\n", 100);
        buf.push(node_a.clone(), LogStream::Stderr, "err-1\n", 101);
        buf.push(node_a.clone(), LogStream::Stdout, "line-2\n", 102);
        buf.push(node_b.clone(), LogStream::Stdout, "other\n", 103);
        buf.push(node_a.clone(), LogStream::Stdout, "", 104);

        assert!(!buf.is_empty());
        let drained = buf.drain_events(&run_id);
        assert!(buf.is_empty());
        assert_eq!(drained.len(), 3);

        assert_eq!(
            drained.first(),
            Some(&RunEvent::NodeLogChunk {
                run_id: run_id.clone(),
                node_id: node_a.clone(),
                stream: LogStream::Stdout,
                text: "line-1\nline-2\n".to_owned(),
                timestamp_unix_ms: 102,
            })
        );
        assert_eq!(
            drained.get(1),
            Some(&RunEvent::NodeLogChunk {
                run_id: run_id.clone(),
                node_id: node_a,
                stream: LogStream::Stderr,
                text: "err-1\n".to_owned(),
                timestamp_unix_ms: 101,
            })
        );
        assert_eq!(
            drained.get(2),
            Some(&RunEvent::NodeLogChunk {
                run_id,
                node_id: node_b,
                stream: LogStream::Stdout,
                text: "other\n".to_owned(),
                timestamp_unix_ms: 103,
            })
        );
    }

    #[tokio::test]
    async fn event_append_failure_cancels_and_fails_run() -> Result<(), Box<dyn std::error::Error>>
    {
        let tmp = tempfile::TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let flow = FlowGraph {
            id: flow_contracts::FlowId::from("flw-write-fail"),
            name: "Write Fail".to_owned(),
            description: String::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            ui_meta: None,
        };
        let run_id = RunId::from("run-write-fail");
        ws_db
            .insert_run(&run_id, &flow, RunStatus::Queued, 1_000)
            .await?;

        // Force every insert into `events` to fail so retry also fails.
        sqlx::query(
            "CREATE TRIGGER fail_event_inserts BEFORE INSERT ON events \
             BEGIN SELECT RAISE(ABORT, 'simulated disk error'); END",
        )
        .execute(ws_db.pool())
        .await?;

        let cancel = CancellationToken::new();
        let sink = DaemonEventSink::new(run_id.clone(), None, &flow, ws_db.clone(), cancel.clone());
        sink.emit(RunEvent::RunStateChanged {
            run_id: run_id.clone(),
            status: RunStatus::Running,
            timestamp_unix_ms: 1_001,
            error: None,
        })
        .await;

        assert!(cancel.is_cancelled());
        let reason = sink
            .event_write_failure()
            .ok_or("expected recorded event write failure")?;
        assert!(
            reason.contains("record could not be written"),
            "reason: {reason}"
        );

        // Coordinator emits Cancelled upon observing cancellation; sink converts it to Failed.
        sink.emit(RunEvent::RunStateChanged {
            run_id: run_id.clone(),
            status: RunStatus::Cancelled,
            timestamp_unix_ms: 1_002,
            error: None,
        })
        .await;

        let (status, error): (String, Option<String>) =
            sqlx::query_as("SELECT status, error FROM runs WHERE id = ?1")
                .bind(run_id.as_str())
                .fetch_one(ws_db.pool())
                .await?;
        assert_eq!(status, "Failed");
        assert!(
            error
                .as_deref()
                .is_some_and(|msg| msg.contains("record could not be written")),
            "expected failure reason in runs.error, got: {error:?}"
        );

        Ok(())
    }
}

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentProfile, AssetStore, CancelRunResponse, EventPayload, EventStore,
    FieldValidationError, FlowConfigFile, FlowGraph, FlowId, FlowTemplateId, FlowValue,
    HarnessAdapter, HarnessRegistry, LogStream, NewEvent, NodeExecutionSnapshot, NodeId, NodeKind,
    NodeRunStatus, OutputContract, OutputKind, Project, ProjectFlowBinding, QuotaStatus,
    RunDetailsResponse, RunEvent, RunEventSink, RunId, RunStatus, StartRunResponse, StoredEvent,
    TokenUsage, TrialRunView, WorkspacePaths, WorktreeDriver, is_safe_relative_path,
};
use flow_engine::{
    CoordinatorConfig, CoordinatorServices, EngineError, FlowCoordinator, TRIAL_AGENT_NODE_ID,
    bind_flow_config, bind_flow_graph, executors::is_visual_only_kind, trial_flow,
    validate_authored_flow, validate_flow,
};
use flow_git_cas::{list_leases_for_run, worktree::probe_git_workspace};
use flow_harnesses::LOG_COALESCE_INTERVAL_MS;
use tokio::{
    sync::{Mutex, RwLock, broadcast, watch},
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    agent_configs::build_harness_overviews,
    db::{DaemonDb, WorkspaceDb, now_unix_ms},
    error::{DaemonError, Spec002ApiError},
    event_store::WorkspaceEventStore,
    folder_probe::inspect_folder,
    projects_db::ProjectsDbError,
    projects_routes::{
        build_project_from_parts, default_workspace_record, refresh_project_folders_live,
    },
    routes::HarnessDetectionCache,
    trial_runs::{
        empty_trial_brief_error, evaluate_trial_output_check, init_trial_scratch_repo,
        map_trial_bind_errors, prune_old_trial_repos,
    },
    workspace_stores::{
        WorkspaceLookup, WorkspaceStore, WorkspaceStores, is_blank_or_relative_path,
        validate_workspace_dir, workspace_open_error,
    },
};

const CANCEL_WAIT_TIMEOUT_MS: u64 = 1_900;

/// Pure predicate returning `true` when `status` is a terminal run lifecycle state.
#[must_use]
pub const fn is_terminal_run_status(status: RunStatus) -> bool {
    match status {
        RunStatus::Queued | RunStatus::Running => false,
        RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled => true,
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
        | RunEvent::NodeLogSealed { .. } => false,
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
    event_store: Arc<WorkspaceEventStore>,
    cancel: CancellationToken,
    record_failure: OnceLock<String>,
    buffer: Mutex<LogCoalesceBuffer>,
}

impl EventPublisher {
    fn new(
        run_id: RunId,
        event_store: Arc<WorkspaceEventStore>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            run_id,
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
                .append(NewEvent::run(self.run_id.clone(), None, event.clone()))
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
                .append(NewEvent::run(self.run_id.clone(), None, event))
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
    }
}

struct RunProjection {
    total_tokens: TokenUsage,
    terminal_timestamp_ms: Option<u64>,
    current_iteration: BTreeMap<NodeId, u32>,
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
            nodes,
        }
    }

    fn entry_for_iteration_mut(
        &mut self,
        node_id: &NodeId,
        iteration: u32,
    ) -> &mut NodeExecutionSnapshot {
        self.current_iteration.insert(node_id.clone(), iteration);
        self.nodes
            .entry((node_id.clone(), iteration))
            .or_insert_with(|| default_node_snapshot(node_id, iteration))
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
        entry.error = snapshot.error.clone();
        entry.clone()
    }
}

/// [`RunEventSink`] implementation combining 30 Hz log coalescing, SQLite projection updates,
/// and commit-before-broadcast durable event publishing via [`WorkspaceEventStore`].
pub struct DaemonEventSink {
    db: WorkspaceDb,
    projection: Mutex<RunProjection>,
    publisher: Arc<EventPublisher>,
    deferred_succeeded: AtomicBool,
}

impl DaemonEventSink {
    fn new(run_id: RunId, flow: &FlowGraph, db: WorkspaceDb, cancel: CancellationToken) -> Self {
        let event_store = Arc::clone(db.event_store());
        Self {
            db,
            projection: Mutex::new(RunProjection::from_flow(flow)),
            publisher: Arc::new(EventPublisher::new(run_id, event_store, cancel)),
            deferred_succeeded: AtomicBool::new(false),
        }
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
            RunEvent::NodeLogChunk { .. } => {}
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
        self.publisher.flush_and_publish(event).await;
    }
}

/// Active run handle tracked by [`RunManager`].
pub struct ActiveRunHandle {
    pub cancel: CancellationToken,
    done_rx: watch::Receiver<bool>,
    active: Arc<AtomicBool>,
    workspace_root: PathBuf,
    workspace_db: WorkspaceDb,
    worktree_driver: Arc<dyn WorktreeDriver>,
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

/// Unified input accepted by [`RunManager::start_run`] across both `POST /api/flows/{id}/runs`
/// and `POST /api/projects/{id}/flows/{flow}/runs`.
pub enum RunLaunch {
    Graph {
        flow: FlowGraph,
        workspace_root: Option<PathBuf>,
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
    },
}

struct TrialExecutionContext {
    agent_id: AgentId,
    brief: String,
    contract: OutputContract,
    trial_repo: PathBuf,
    initial_commit: String,
}

/// Error returned by [`RunManager::start_run`], converting into [`DaemonError`] or [`Spec002ApiError`].
#[derive(Debug)]
pub enum StartRunError {
    Daemon(DaemonError),
    Spec002(Spec002ApiError),
    WorkspaceOpen(PathBuf, DaemonError),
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
        }
    }
}

impl From<StartRunError> for Spec002ApiError {
    fn from(err: StartRunError) -> Self {
        match err {
            StartRunError::Spec002(api) => api,
            StartRunError::WorkspaceOpen(root, source) => workspace_open_error(&root, source),
            StartRunError::Daemon(d) => Self::from(d),
        }
    }
}

#[derive(Default)]
struct RunRegistry {
    handles: HashMap<RunId, ActiveRunHandle>,
}

/// Manages active flow runs, per-workspace store resolution, event replay buffers, 30 Hz
/// coalescing sinks, and cancellation.
pub struct RunManager {
    max_concurrency: usize,
    daemon_db: DaemonDb,
    workspaces: Arc<WorkspaceStores>,
    harness_adapter: Arc<dyn HarnessAdapter>,
    harness_registry: Arc<dyn HarnessRegistry>,
    detection_cache: HarnessDetectionCache,
    registry: Arc<RwLock<RunRegistry>>,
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
    let inspected = inspect_folder(raw).await.map_err(|err| {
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
    validate_workspace_dir(raw, data_dir)
        .await
        .map_err(|err| root_path_validation_error("invalid_directory", err.to_string()))
}

impl RunManager {
    /// Creates a new [`RunManager`] backed by `daemon_db` (workspace list) and `workspaces`
    /// (per-workspace SQLite, CAS, and Git worktree stores).
    #[must_use]
    pub fn new(
        max_concurrency: usize,
        daemon_db: DaemonDb,
        workspaces: Arc<WorkspaceStores>,
        harness_adapter: Arc<dyn HarnessAdapter>,
        harness_registry: Arc<dyn HarnessRegistry>,
        detection_cache: HarnessDetectionCache,
    ) -> Self {
        Self {
            max_concurrency: max_concurrency.max(1),
            daemon_db,
            workspaces,
            harness_adapter,
            harness_registry,
            detection_cache,
            registry: Arc::new(RwLock::new(RunRegistry::default())),
        }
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

    async fn db_for_run(&self, run_id: &RunId) -> Result<Option<WorkspaceDb>, DaemonError> {
        let active_db = {
            let reg = self.registry.read().await;
            reg.handles
                .get(run_id)
                .filter(|h| h.active.load(Ordering::SeqCst))
                .map(|h| h.workspace_db.clone())
        };
        if let Some(db) = active_db {
            return Ok(Some(db));
        }
        Ok(self
            .find_store_with_run(run_id)
            .await?
            .map(|s| s.db().clone()))
    }

    /// Loads [`RunDetailsResponse`] for `run_id` from its workspace store.
    pub async fn get_run_details(
        &self,
        run_id: &RunId,
    ) -> Result<Option<RunDetailsResponse>, DaemonError> {
        let Some(db) = self.db_for_run(run_id).await? else {
            return Ok(None);
        };
        db.get_run_details(run_id).await
    }

    /// Loads [`TrialRunView`] for `run_id` from its workspace store, or `None` when absent or not a trial.
    pub async fn get_trial_run_view(
        &self,
        run_id: &RunId,
    ) -> Result<Option<TrialRunView>, DaemonError> {
        let Some(db) = self.db_for_run(run_id).await? else {
            return Ok(None);
        };
        db.get_trial_run_view(run_id).await
    }

    async fn resolve_workspace_project(
        &self,
        workspace_root: &Path,
        probe_live_folders: bool,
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
        if probe_live_folders {
            refresh_project_folders_live(&mut project).await;
        }
        Ok((agents, Some((project, bindings))))
    }

    /// Single entry point starting any flow run: validates the workspace, validates the flow,
    /// resolves any project belonging to that workspace root, binds agent nodes once using cached
    /// CLI provider binaries, and then opens the workspace store and spawns [`FlowCoordinator`].
    pub async fn start_run(&self, launch: RunLaunch) -> Result<StartRunResponse, StartRunError> {
        const MULTI_WS_MSG: &str = "flow declares multiple distinct workspace folders; launch through a project to select the workspace root";
        const MISSING_WS_MSG: &str = "run requires an explicit workspace folder; none was provided";
        let data_dir = self.workspaces.data_dir();
        let workspace = match &launch {
            RunLaunch::Config { workspace_root, .. } => {
                validate_run_workspace(workspace_root, data_dir).await?
            }
            RunLaunch::Trial {
                workspace_root,
                brief,
                ..
            } => {
                if brief.trim().is_empty() {
                    return Err(StartRunError::Spec002(empty_trial_brief_error()));
                }
                validate_run_workspace(workspace_root, data_dir).await?
            }
            RunLaunch::Graph {
                flow,
                workspace_root,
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
        let git_workspace = if is_trial {
            None
        } else {
            probe_git_workspace(&workspace.workspace_root).await
        };
        let is_git_workspace = git_workspace.is_some();
        let workspace_git_head = git_workspace.map(|info| info.head_commit);
        let (agents_list, project_ctx) = self
            .resolve_workspace_project(&workspace.workspace_root, !is_trial)
            .await?;
        let agents_btree: BTreeMap<AgentId, AgentProfile> = agents_list
            .iter()
            .map(|p| (p.id.clone(), p.clone()))
            .collect();
        let detections = self.detection_cache.get().await;

        let (mut flow, trial_meta) = match launch {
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
                let mut bound = bind_flow_config(
                    &config,
                    &binding,
                    &agents_hash,
                    &harnesses,
                    self.harness_registry.as_ref(),
                    project,
                    &brief,
                )
                .map_err(|fields| {
                    StartRunError::Spec002(Spec002ApiError::unprocessable(
                        format!("Flow '{}' is not ready to run", config.name),
                        fields,
                    ))
                })?;
                bound.id = FlowId::from(format!("{}_{}", config.flow_id, project.id));
                (bound, None)
            }
            RunLaunch::Graph {
                flow,
                workspace_root: _,
            } => {
                validate_authored_flow(&flow).map_err(DaemonError::Validation)?;
                let project = project_ctx.as_ref().map(|(proj, _)| proj);
                let binding = project_ctx.as_ref().and_then(|(_, bindings)| {
                    bindings
                        .iter()
                        .find(|b| b.flow_template_id.as_str() == flow.id.as_str())
                });
                let bound = bind_flow_graph(
                    flow,
                    &workspace.workspace_root,
                    project,
                    binding,
                    &agents_btree,
                    &detections,
                    self.harness_registry.as_ref(),
                    None,
                )
                .map_err(DaemonError::Validation)?;
                (bound, None)
            }
            RunLaunch::Trial {
                agent_id,
                workspace_root: _,
                brief,
            } => {
                let authored = trial_flow(&agent_id, &brief);
                validate_authored_flow(&authored).map_err(DaemonError::Validation)?;
                let harnesses = build_harness_overviews(
                    self.harness_registry.descriptors(),
                    detections.clone(),
                );
                let bound = bind_flow_graph(
                    authored,
                    &workspace.workspace_root,
                    None,
                    None,
                    &agents_btree,
                    &detections,
                    self.harness_registry.as_ref(),
                    None,
                )
                .map_err(|errs| map_trial_bind_errors(errs, &agents_btree, &harnesses))?;
                let contract = agents_btree
                    .get(&agent_id)
                    .map(|p| p.output_contract.clone())
                    .unwrap_or(OutputContract::Any);
                (bound, Some((agent_id, brief, contract)))
            }
        };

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
        if let Some(sub) = project_ctx
            .as_ref()
            .map(|(project, _)| project.asset_output_subdir.trim())
            .filter(|sub| is_safe_relative_path(sub))
        {
            for node in &flow.nodes {
                if let NodeKind::Harness {
                    agent_id: Some(id), ..
                } = &node.kind
                    && agents_btree
                        .get(id)
                        .is_some_and(|p| p.output_contract.kind() == OutputKind::Asset)
                {
                    node_output_subdirs.insert(node.id.clone(), sub.to_owned());
                }
            }
        }

        validate_flow(&flow).map_err(DaemonError::Validation)?;

        let run_id = RunId::new(uuid::Uuid::new_v4().to_string());
        let (store, run_guard) = self
            .workspaces
            .open_for_run(&workspace.workspace_root, run_id.clone())
            .await
            .map_err(|err| StartRunError::WorkspaceOpen(workspace.workspace_root.clone(), err))?;
        let db = store.db().clone();
        let asset_store = Arc::clone(store.asset_store());
        let asset_store_for_check: Arc<dyn AssetStore> =
            Arc::clone(&asset_store) as Arc<dyn AssetStore>;
        let worktree_driver = Arc::clone(store.worktree_driver());

        let (exec_workspace, trial_exec) = match trial_meta {
            Some((agent_id, brief, contract)) => {
                let trial_repo = workspace.trial_repo(&run_id).ok_or_else(|| {
                    DaemonError::Internal(format!("invalid trial run_id '{run_id}'"))
                })?;
                let initial_commit = init_trial_scratch_repo(&trial_repo).await?;
                let mut trial_ws = workspace.clone();
                trial_ws.workspace_root.clone_from(&trial_repo);
                (
                    trial_ws,
                    Some(TrialExecutionContext {
                        agent_id,
                        brief,
                        contract,
                        trial_repo,
                        initial_commit,
                    }),
                )
            }
            None => (workspace.clone(), None),
        };

        let started_at_ms = now_unix_ms();

        let cancel = CancellationToken::new();
        let (done_tx, done_rx) = watch::channel(false);
        let active = Arc::new(AtomicBool::new(true));

        let sink = Arc::new(DaemonEventSink::new(
            run_id.clone(),
            &flow,
            db.clone(),
            cancel.clone(),
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: if is_git_workspace {
                    self.max_concurrency
                } else {
                    1
                },
                workspace_is_git: is_git_workspace,
                workspace_git_head: match &trial_exec {
                    Some(t) => Some(t.initial_commit.clone()),
                    None => workspace_git_head,
                },
                node_output_subdirs,
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktree_driver),
                asset_store: asset_store as Arc<dyn AssetStore>,
                harness_adapter: Arc::clone(&self.harness_adapter),
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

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

        if trial_exec.is_none() {
            self.daemon_db
                .ensure_workspace_registered(&store.paths().workspace_root)
                .await
                .map_err(|err| DaemonError::Database(err.to_string()))?;
        }

        db.insert_run(&run_id, &flow, RunStatus::Queued, started_at_ms)
            .await?;
        if let Some(ref trial) = trial_exec {
            db.insert_trial_run(&run_id, &trial.agent_id, &trial.brief)
                .await?;
            prune_old_trial_repos(&workspace, &db).await;
        }

        {
            let mut reg = self.registry.write().await;
            reg.handles.insert(
                run_id.clone(),
                ActiveRunHandle {
                    cancel: cancel.clone(),
                    done_rx,
                    active: Arc::clone(&active),
                    workspace_root: store.paths().workspace_root.clone(),
                    workspace_db: db.clone(),
                    worktree_driver: Arc::clone(&worktree_driver),
                },
            );
        }

        let response = StartRunResponse {
            run_id: run_id.clone(),
            flow_id: flow.id.clone(),
            status: RunStatus::Queued,
        };

        let registry = Arc::clone(&self.registry);

        tokio::spawn(async move {
            let _done_guard = DoneGuard { done_tx, active };
            let _run_guard = run_guard;
            let flusher_stop = CancellationToken::new();
            let flusher_handle = sink.spawn_coalesce_flusher(flusher_stop.clone());

            let outcome = coordinator
                .execute_flow(run_id.clone(), exec_workspace, flow, cancel)
                .await;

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
                        let node_id = NodeId::from(TRIAL_AGENT_NODE_ID);
                        let empty_outputs = BTreeMap::new();
                        let outputs = report
                            .nodes
                            .get(&node_id)
                            .map_or(&empty_outputs, |snap| &snap.outputs);
                        let check_res = evaluate_trial_output_check(
                            &trial.trial_repo,
                            &trial.initial_commit,
                            &trial.contract,
                            &node_id,
                            outputs,
                            asset_store_for_check.as_ref(),
                        )
                        .await;
                        if let Err(err) = db.update_trial_output_check(&run_id, &check_res).await {
                            tracing::warn!(%run_id, error = %err, "failed to store trial output check");
                        }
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

            registry.write().await.handles.remove(&run_id);
        });

        Ok(response)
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let sink = DaemonEventSink::new(run_id.clone(), &flow, ws_db.clone(), cancel.clone());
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

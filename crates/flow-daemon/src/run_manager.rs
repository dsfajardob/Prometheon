use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetStore, Blake3Hash, CancelRunResponse, ContractError, ContractResult, FlowGraph, FlowValue,
    HarnessAdapter, HarnessOutcome, HarnessRequest, LogStream, NodeExecutionSnapshot, NodeId,
    NodeKind, NodeRunStatus, QuotaStatus, RawLogChunk, RunDetailsResponse, RunEvent, RunEventSink,
    RunId, RunStatus, StartRunResponse, TokenUsage, WorkspacePaths, WorktreeDriver,
};
use flow_engine::{
    CoordinatorConfig, CoordinatorServices, EngineError, FlowCoordinator,
    executors::is_visual_only_kind, validate_flow,
};
use flow_git_cas::{
    FsAssetStore, GitWorktreeDriver, list_leases_for_run, validate_blake3_hash,
    worktree::ensure_workspace_git_exclude,
};
use flow_harnesses::LOG_COALESCE_INTERVAL_MS;
use tokio::{
    sync::{Mutex, RwLock, broadcast, mpsc, watch},
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    db::{DaemonDb, PersistingAssetStore, now_unix_ms},
    error::DaemonError,
};

const BROADCAST_CAPACITY: usize = 2048;
const MAX_RETAINED_COMPLETED_RUNS: usize = 64;
const CANCEL_WAIT_TIMEOUT_MS: u64 = 1_900;

/// A [`RunEvent`] paired with a monotonically increasing per-run sequence number so WebSocket
/// subscribers can replay history and switch to live broadcast with zero gaps and zero duplicates.
#[derive(Clone, Debug)]
pub struct SequencedRunEvent {
    pub seq: u64,
    pub event: RunEvent,
}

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

/// Pure helper synthesizing replay events from a persisted [`RunDetailsResponse`] for runs loaded
/// from SQLite after in-memory history eviction or daemon restart.
#[must_use]
pub fn synthesize_replay_events(details: &RunDetailsResponse) -> Vec<RunEvent> {
    let run_id = details.summary.run_id.clone();
    let base_ts = details
        .summary
        .finished_at_ms
        .unwrap_or(details.summary.started_at_ms);

    let mut events = Vec::new();
    events.push(RunEvent::RunStateChanged {
        run_id: run_id.clone(),
        status: RunStatus::Running,
        timestamp_unix_ms: details.summary.started_at_ms,
        error: None,
    });

    for node in &details.nodes {
        if node.token_usage.total() > 0 || node.quota_status != QuotaStatus::Healthy {
            events.push(RunEvent::NodeTelemetry {
                run_id: run_id.clone(),
                node_id: node.node_id.clone(),
                iteration: node.iteration,
                token_usage: node.token_usage,
                run_tokens: details.summary.total_tokens,
                quota_status: node.quota_status.clone(),
            });
        }

        for (port_id, value) in &node.outputs {
            events.push(RunEvent::NodeOutputProduced {
                run_id: run_id.clone(),
                node_id: node.node_id.clone(),
                port_id: port_id.clone(),
                value: value.clone(),
            });
        }

        if let Some(reason) = &node.break_reason {
            events.push(RunEvent::LoopBreakTriggered {
                run_id: run_id.clone(),
                node_id: node.node_id.clone(),
                iteration: node.iteration,
                reason: reason.clone(),
                rolled_back_to_ref: None,
            });
        }

        if let Some(log_asset) = &node.log_asset {
            events.push(RunEvent::NodeLogSealed {
                run_id: run_id.clone(),
                node_id: node.node_id.clone(),
                log_asset: log_asset.clone(),
            });
        }

        events.push(RunEvent::NodeStateChanged {
            run_id: run_id.clone(),
            node_id: node.node_id.clone(),
            status: node.status,
            iteration: node.iteration,
            timestamp_unix_ms: base_ts,
            error: node.error.clone(),
        });
    }

    if is_terminal_run_status(details.summary.status) {
        events.push(RunEvent::RunStateChanged {
            run_id,
            status: details.summary.status,
            timestamp_unix_ms: base_ts,
            error: None,
        });
    }

    events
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

struct PublisherInner {
    buffer: LogCoalesceBuffer,
    next_seq: u64,
}

struct EventPublisher {
    run_id: RunId,
    broadcast_tx: broadcast::Sender<SequencedRunEvent>,
    history: Arc<RwLock<Vec<SequencedRunEvent>>>,
    inner: Mutex<PublisherInner>,
}

impl EventPublisher {
    fn new(
        run_id: RunId,
        broadcast_tx: broadcast::Sender<SequencedRunEvent>,
        history: Arc<RwLock<Vec<SequencedRunEvent>>>,
    ) -> Self {
        Self {
            run_id,
            broadcast_tx,
            history,
            inner: Mutex::new(PublisherInner {
                buffer: LogCoalesceBuffer::default(),
                next_seq: 1,
            }),
        }
    }

    async fn buffer_log(
        &self,
        node_id: NodeId,
        stream: LogStream,
        text: &str,
        timestamp_unix_ms: u64,
    ) {
        let mut guard = self.inner.lock().await;
        guard.buffer.push(node_id, stream, text, timestamp_unix_ms);
    }

    async fn flush_logs(&self) {
        let mut guard = self.inner.lock().await;
        let frames = guard.buffer.drain_events(&self.run_id);
        if frames.is_empty() {
            return;
        }
        self.publish_locked(&mut guard, frames).await;
    }

    async fn flush_and_publish(&self, event: RunEvent) {
        let mut guard = self.inner.lock().await;
        let mut to_send = guard.buffer.drain_events(&self.run_id);
        to_send.push(event);
        self.publish_locked(&mut guard, to_send).await;
    }

    async fn publish_locked(&self, guard: &mut PublisherInner, events: Vec<RunEvent>) {
        let mut history = self.history.write().await;
        for event in events {
            let sequenced = SequencedRunEvent {
                seq: guard.next_seq,
                event,
            };
            guard.next_seq = guard.next_seq.saturating_add(1);
            history.push(sequenced.clone());
            let _ = self.broadcast_tx.send(sequenced);
        }
    }
}

struct RunProjection {
    total_tokens: TokenUsage,
    terminal_timestamp_ms: Option<u64>,
    nodes: BTreeMap<NodeId, NodeExecutionSnapshot>,
}

impl RunProjection {
    fn from_flow(flow: &FlowGraph) -> Self {
        let mut nodes = BTreeMap::new();
        for node in &flow.nodes {
            if is_visual_only_kind(&node.kind) {
                continue;
            }
            nodes.insert(
                node.id.clone(),
                NodeExecutionSnapshot {
                    node_id: node.id.clone(),
                    status: NodeRunStatus::Pending,
                    iteration: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    break_reason: None,
                    outputs: BTreeMap::new(),
                    log_asset: None,
                    error: None,
                },
            );
        }
        Self {
            total_tokens: TokenUsage::default(),
            terminal_timestamp_ms: None,
            nodes,
        }
    }

    fn entry_mut(&mut self, node_id: &NodeId) -> &mut NodeExecutionSnapshot {
        self.nodes
            .entry(node_id.clone())
            .or_insert_with(|| NodeExecutionSnapshot {
                node_id: node_id.clone(),
                status: NodeRunStatus::Pending,
                iteration: 0,
                token_usage: TokenUsage::default(),
                quota_status: QuotaStatus::Healthy,
                break_reason: None,
                outputs: BTreeMap::new(),
                log_asset: None,
                error: None,
            })
    }
}

/// [`RunEventSink`] implementation combining 30 Hz log coalescing, SQLite state persistence,
/// in-memory replay history, and live broadcast fan-out.
pub struct DaemonEventSink {
    db: DaemonDb,
    projection: Mutex<RunProjection>,
    publisher: Arc<EventPublisher>,
}

impl DaemonEventSink {
    fn new(
        run_id: RunId,
        flow: &FlowGraph,
        db: DaemonDb,
        broadcast_tx: broadcast::Sender<SequencedRunEvent>,
        history: Arc<RwLock<Vec<SequencedRunEvent>>>,
    ) -> Self {
        Self {
            db,
            projection: Mutex::new(RunProjection::from_flow(flow)),
            publisher: Arc::new(EventPublisher::new(run_id, broadcast_tx, history)),
        }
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

    async fn snapshot_terminal_state(&self) -> (TokenUsage, Option<u64>) {
        let guard = self.projection.lock().await;
        (guard.total_tokens, guard.terminal_timestamp_ms)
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
                    let entry = proj.entry_mut(node_id);
                    entry.status = *status;
                    entry.iteration = *iteration;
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
                    let entry = proj.entry_mut(node_id);
                    entry.iteration = *iteration;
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
                    let entry = proj.entry_mut(node_id);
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
                    let entry = proj.entry_mut(node_id);
                    entry.iteration = *iteration;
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
                    let entry = proj.entry_mut(node_id);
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

        self.persist_event(&event).await;
        self.publisher.flush_and_publish(event).await;
    }
}

/// Active or recently completed run handle tracked by [`RunManager`].
pub struct ActiveRunHandle {
    pub cancel: CancellationToken,
    pub broadcast_tx: broadcast::Sender<SequencedRunEvent>,
    pub history: Arc<RwLock<Vec<SequencedRunEvent>>>,
    done_rx: watch::Receiver<bool>,
    active: Arc<AtomicBool>,
    worktree_driver: Arc<dyn WorktreeDriver>,
}

/// Subscription returned to WebSocket handlers connecting to a run's event stream.
pub enum RunSubscription {
    Live {
        broadcast_rx: broadcast::Receiver<SequencedRunEvent>,
        history: Arc<RwLock<Vec<SequencedRunEvent>>>,
    },
    Historical(Vec<RunEvent>),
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

/// Thin [`HarnessAdapter`] wrapper that redirects `req.workdir` into a Project's deliverable
/// directory (`root_path` or `asset_output_subdir`) while keeping `req.scratch_dir` and
/// `req.log_file` under `<workspace>/.prometheon/`.
struct ProjectWorkdirHarnessAdapter {
    inner: Arc<dyn HarnessAdapter>,
    target_workdir: PathBuf,
}

#[async_trait]
impl HarnessAdapter for ProjectWorkdirHarnessAdapter {
    async fn execute(
        &self,
        mut req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        req.workdir = self.target_workdir.clone();
        self.inner.execute(req, log_tx, cancel).await
    }
}

#[derive(Default)]
struct RunRegistry {
    handles: HashMap<RunId, ActiveRunHandle>,
    completed_order: VecDeque<RunId>,
}

fn is_blank_or_relative_path(path: &Path) -> bool {
    path.as_os_str().is_empty()
        || path.to_str().is_some_and(|text| text.trim().is_empty())
        || !path.is_absolute()
}

async fn validate_workspace_subdir(path: &Path, label: &str) -> Result<(), DaemonError> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.file_type().is_symlink() => Err(DaemonError::Unprocessable(format!(
            "{label} '{}' must not be a symlink",
            path.display()
        ))),
        Ok(meta) if !meta.is_dir() => Err(DaemonError::Unprocessable(format!(
            "{label} '{}' exists and is not a directory",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(DaemonError::Unprocessable(format!(
            "cannot inspect {label} '{}': {err}",
            path.display()
        ))),
    }
}

async fn validate_workspace_dir(raw: &Path) -> Result<WorkspacePaths, DaemonError> {
    if is_blank_or_relative_path(raw) {
        return Err(DaemonError::Unprocessable(format!(
            "workspace folder '{}' must be an explicit absolute directory path",
            raw.display()
        )));
    }
    let canonical = tokio::fs::canonicalize(raw).await.map_err(|err| {
        DaemonError::Unprocessable(format!(
            "workspace folder '{}' does not exist or cannot be accessed: {err}",
            raw.display()
        ))
    })?;
    let meta = tokio::fs::metadata(&canonical).await.map_err(|err| {
        DaemonError::Unprocessable(format!(
            "cannot inspect workspace folder '{}': {err}",
            canonical.display()
        ))
    })?;
    if !meta.is_dir() {
        return Err(DaemonError::Unprocessable(format!(
            "workspace path '{}' is not a directory",
            canonical.display()
        )));
    }
    let workspace = WorkspacePaths::of(&canonical);
    validate_workspace_subdir(&workspace.root, "workspace store").await?;
    validate_workspace_subdir(&workspace.assets, "workspace assets directory").await?;
    Ok(workspace)
}

async fn lookup_blob_in_workspace(workspace_root: &Path, hash: &Blake3Hash) -> Option<PathBuf> {
    let workspace = WorkspacePaths::of(workspace_root);
    let blob_path = FsAssetStore::new(&workspace.assets).blob_path(hash).ok()?;
    let leaf_meta = tokio::fs::symlink_metadata(&blob_path).await.ok()?;
    if !leaf_meta.file_type().is_file() {
        return None;
    }
    let mut cursor = blob_path.parent();
    while let Some(dir) = cursor {
        let meta = tokio::fs::symlink_metadata(dir).await.ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
        if dir == workspace.root {
            return Some(blob_path);
        }
        cursor = dir.parent();
    }
    None
}

struct WorkspaceServices {
    asset_store: Arc<PersistingAssetStore>,
    worktree_driver: Arc<dyn WorktreeDriver>,
}

/// Manages active flow runs, per-workspace asset stores, event replay buffers, 30 Hz coalescing
/// sinks, and cancellation.
pub struct RunManager {
    max_concurrency: usize,
    db: DaemonDb,
    lease_driver: Arc<dyn WorktreeDriver>,
    harness_adapter: Arc<dyn HarnessAdapter>,
    workspace_services: Arc<RwLock<BTreeMap<PathBuf, WorkspaceServices>>>,
    registry: Arc<RwLock<RunRegistry>>,
}

impl RunManager {
    /// Creates a new [`RunManager`] backed by the provided persistence and host-native adapters.
    ///
    /// Each run builds and caches a workspace-scoped [`PersistingAssetStore`] and
    /// [`GitWorktreeDriver`] rooted at `<workspace>/.prometheon/assets`. `lease_driver` is used
    /// only for cleaning up worktree leases of runs whose workspace runtime is not cached in memory.
    #[must_use]
    pub fn new(
        max_concurrency: usize,
        db: DaemonDb,
        lease_driver: Arc<dyn WorktreeDriver>,
        harness_adapter: Arc<dyn HarnessAdapter>,
    ) -> Self {
        Self {
            max_concurrency: max_concurrency.max(1),
            db,
            lease_driver,
            harness_adapter,
            workspace_services: Arc::new(RwLock::new(BTreeMap::new())),
            registry: Arc::new(RwLock::new(RunRegistry::default())),
        }
    }

    async fn services_for_workspace(
        &self,
        workspace: &WorkspacePaths,
    ) -> (Arc<PersistingAssetStore>, Arc<dyn WorktreeDriver>) {
        {
            let cache = self.workspace_services.read().await;
            if let Some(entry) = cache.get(&workspace.workspace_root) {
                return (
                    Arc::clone(&entry.asset_store),
                    Arc::clone(&entry.worktree_driver),
                );
            }
        }
        let mut cache = self.workspace_services.write().await;
        let entry = cache
            .entry(workspace.workspace_root.clone())
            .or_insert_with(|| {
                let asset_store = Arc::new(PersistingAssetStore::new(
                    &workspace.assets,
                    self.db.clone(),
                ));
                let worktree_driver: Arc<dyn WorktreeDriver> = Arc::new(GitWorktreeDriver::new(
                    self.db.pool().clone(),
                    Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                ));
                WorkspaceServices {
                    asset_store,
                    worktree_driver,
                }
            });
        (
            Arc::clone(&entry.asset_store),
            Arc::clone(&entry.worktree_driver),
        )
    }

    /// Validates `workspace_root` and returns the cached [`PersistingAssetStore`] rooted at
    /// `<workspace>/.prometheon/assets`.
    pub async fn asset_store_for_workspace(
        &self,
        workspace_root: &Path,
    ) -> Result<Arc<PersistingAssetStore>, DaemonError> {
        let workspace = validate_workspace_dir(workspace_root).await?;
        let (asset_store, _) = self.services_for_workspace(&workspace).await;
        Ok(asset_store)
    }

    async fn persisted_workspace_roots(&self) -> Result<Vec<PathBuf>, DaemonError> {
        let mut raw_paths = BTreeSet::new();
        for root in sqlx::query_scalar::<_, String>("SELECT root_path FROM projects")
            .fetch_all(self.db.pool())
            .await?
        {
            raw_paths.insert(PathBuf::from(root));
        }
        for raw_json in sqlx::query_scalar::<_, String>("SELECT flow_snapshot_json FROM runs")
            .fetch_all(self.db.pool())
            .await?
        {
            let Ok(flow) = serde_json::from_str::<FlowGraph>(&raw_json) else {
                continue;
            };
            for node in &flow.nodes {
                if let NodeKind::Input {
                    value: FlowValue::Workspace(snap),
                } = &node.kind
                {
                    raw_paths.insert(snap.repo_root.clone());
                }
            }
        }
        let mut canonical_roots = Vec::new();
        let mut seen = BTreeSet::new();
        for raw in raw_paths {
            if is_blank_or_relative_path(&raw) {
                continue;
            }
            if let Ok(canonical) = tokio::fs::canonicalize(&raw).await
                && seen.insert(canonical.clone())
            {
                canonical_roots.push(canonical);
            }
        }
        Ok(canonical_roots)
    }

    /// Read-only lookup resolving a validated BLAKE3 asset blob path either in one explicitly
    /// named known workspace (`workspace = Some(...)`) or across all known workspaces of running,
    /// finished, or registered project runs (`workspace = None`).
    pub async fn resolve_asset_blob_path(
        &self,
        hash: &Blake3Hash,
        workspace: Option<&Path>,
    ) -> Result<PathBuf, DaemonError> {
        let valid_hash = validate_blake3_hash(hash)?;
        let not_found = || {
            DaemonError::Contract(ContractError::Cas(format!(
                "asset blob not found: {valid_hash}"
            )))
        };

        if let Some(raw_workspace) = workspace {
            if is_blank_or_relative_path(raw_workspace) {
                return Err(DaemonError::Contract(ContractError::InvalidInput(format!(
                    "workspace '{}' must be an explicit absolute directory path",
                    raw_workspace.display()
                ))));
            }
            let Ok(canonical) = tokio::fs::canonicalize(raw_workspace).await else {
                return Err(not_found());
            };
            let is_cached = self
                .workspace_services
                .read()
                .await
                .contains_key(&canonical);
            let is_known = is_cached
                || self
                    .persisted_workspace_roots()
                    .await?
                    .iter()
                    .any(|known| known == &canonical);
            if !is_known {
                return Err(not_found());
            }
            return lookup_blob_in_workspace(&canonical, hash)
                .await
                .ok_or_else(not_found);
        }

        let cached_roots: Vec<PathBuf> = {
            let cache = self.workspace_services.read().await;
            cache.keys().cloned().collect()
        };
        for root in &cached_roots {
            if let Some(path) = lookup_blob_in_workspace(root, hash).await {
                return Ok(path);
            }
        }

        let checked: BTreeSet<PathBuf> = cached_roots.into_iter().collect();
        for root in self.persisted_workspace_roots().await? {
            if checked.contains(&root) {
                continue;
            }
            if let Some(path) = lookup_blob_in_workspace(&root, hash).await {
                return Ok(path);
            }
        }

        Err(not_found())
    }

    /// Validates `flow` and its explicit workspace folder, persists a `Queued` snapshot, spawns
    /// [`FlowCoordinator`], and immediately returns [`StartRunResponse`].
    pub async fn start_run(&self, flow: FlowGraph) -> Result<StartRunResponse, DaemonError> {
        let mut raw_candidates = BTreeSet::new();
        for node in &flow.nodes {
            if let NodeKind::Input {
                value: FlowValue::Workspace(snap),
            } = &node.kind
            {
                raw_candidates.insert(snap.repo_root.as_path());
            }
        }
        if raw_candidates.is_empty() {
            return Err(DaemonError::Unprocessable(
                "run requires an explicit workspace folder; none was provided".to_owned(),
            ));
        }
        let mut resolved: Option<WorkspacePaths> = None;
        for candidate in raw_candidates {
            let ws = validate_workspace_dir(candidate).await?;
            if let Some(prev) = &resolved
                && prev.workspace_root != ws.workspace_root
            {
                return Err(DaemonError::Unprocessable(
                    "flow declares multiple distinct workspace folders; launch through a project to select the workspace root".to_owned(),
                ));
            }
            resolved = Some(ws);
        }
        let Some(workspace) = resolved else {
            return Err(DaemonError::Unprocessable(
                "run requires an explicit workspace folder; none was provided".to_owned(),
            ));
        };
        self.start_run_with_options(flow, workspace, Arc::clone(&self.harness_adapter))
            .await
    }

    /// Starts a [`FlowGraph`] in `workspace_root` (validating the workspace once and storing run
    /// scratch, logs, and worktrees under `<workspace_root>/.prometheon/`) while redirecting
    /// harness `workdir` into `target_workdir` (e.g., `root_path` or `asset_output_subdir`).
    pub async fn start_run_with_workdir(
        &self,
        flow: FlowGraph,
        workspace_root: PathBuf,
        target_workdir: PathBuf,
    ) -> Result<StartRunResponse, DaemonError> {
        let workspace = validate_workspace_dir(&workspace_root).await?;
        let adapter: Arc<dyn HarnessAdapter> = Arc::new(ProjectWorkdirHarnessAdapter {
            inner: Arc::clone(&self.harness_adapter),
            target_workdir,
        });
        self.start_run_with_options(flow, workspace, adapter).await
    }

    async fn start_run_with_options(
        &self,
        flow: FlowGraph,
        workspace: WorkspacePaths,
        harness_adapter: Arc<dyn HarnessAdapter>,
    ) -> Result<StartRunResponse, DaemonError> {
        let run_id = RunId::new(uuid::Uuid::new_v4().to_string());
        let started_at_ms = now_unix_ms();

        let cancel = CancellationToken::new();
        let (broadcast_tx, _) = broadcast::channel::<SequencedRunEvent>(BROADCAST_CAPACITY);
        let history = Arc::new(RwLock::new(Vec::new()));
        let (done_tx, done_rx) = watch::channel(false);
        let active = Arc::new(AtomicBool::new(true));

        let sink = Arc::new(DaemonEventSink::new(
            run_id.clone(),
            &flow,
            self.db.clone(),
            broadcast_tx.clone(),
            Arc::clone(&history),
        ));

        validate_flow(&flow).map_err(DaemonError::Validation)?;
        let (asset_store, worktree_driver) = self.services_for_workspace(&workspace).await;

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: self.max_concurrency,
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktree_driver),
                asset_store: asset_store as Arc<dyn AssetStore>,
                harness_adapter,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        match coordinator.validate_graph(&flow) {
            Ok(()) => {}
            Err(EngineError::Validation(errors)) => return Err(DaemonError::Validation(errors)),
            Err(
                err @ (EngineError::Contract(_)
                | EngineError::Cancelled
                | EngineError::Execution(_)),
            ) => {
                return Err(DaemonError::Unprocessable(err.to_string()));
            }
        }

        ensure_workspace_git_exclude(&workspace.workspace_root).await?;

        self.db
            .insert_run(&run_id, &flow, RunStatus::Queued, started_at_ms)
            .await?;

        {
            let mut reg = self.registry.write().await;
            reg.handles.insert(
                run_id.clone(),
                ActiveRunHandle {
                    cancel: cancel.clone(),
                    broadcast_tx,
                    history,
                    done_rx,
                    active: Arc::clone(&active),
                    worktree_driver: Arc::clone(&worktree_driver),
                },
            );
        }

        let response = StartRunResponse {
            run_id: run_id.clone(),
            flow_id: flow.id.clone(),
            status: RunStatus::Queued,
        };

        let db = self.db.clone();
        let registry = Arc::clone(&self.registry);

        tokio::spawn(async move {
            let _done_guard = DoneGuard { done_tx, active };
            let flusher_stop = CancellationToken::new();
            let flusher_handle = sink.spawn_coalesce_flusher(flusher_stop.clone());

            let outcome = coordinator
                .execute_flow(run_id.clone(), workspace, flow, cancel)
                .await;

            flusher_stop.cancel();
            let _ = flusher_handle.await;
            sink.flush_logs().await;

            let (proj_tokens, recorded_terminal_ts) = sink.snapshot_terminal_state().await;
            let finished_at_ms = recorded_terminal_ts.unwrap_or_else(now_unix_ms);

            match outcome {
                Ok(report) => {
                    for snapshot in report.nodes.values() {
                        if let Err(err) = db.upsert_node_run(&run_id, snapshot).await {
                            tracing::warn!(
                                %run_id,
                                node_id = %snapshot.node_id,
                                error = %err,
                                "failed to reconcile final node snapshot"
                            );
                        }
                    }
                    if let Err(err) = db
                        .update_run_terminal(
                            &run_id,
                            report.status,
                            finished_at_ms,
                            report.total_tokens,
                            None,
                        )
                        .await
                    {
                        tracing::warn!(%run_id, error = %err, "failed to reconcile terminal run row");
                    }
                }
                Err(EngineError::Cancelled) => {
                    if recorded_terminal_ts.is_none()
                        && let Err(err) = db
                            .update_run_terminal(
                                &run_id,
                                RunStatus::Cancelled,
                                finished_at_ms,
                                proj_tokens,
                                None,
                            )
                            .await
                    {
                        tracing::warn!(%run_id, error = %err, "failed to persist cancelled terminal status");
                    }
                }
                Err(err) => {
                    if recorded_terminal_ts.is_none()
                        && let Err(db_err) = db
                            .update_run_terminal(
                                &run_id,
                                RunStatus::Failed,
                                finished_at_ms,
                                proj_tokens,
                                Some(&err.to_string()),
                            )
                            .await
                    {
                        tracing::warn!(%run_id, error = %db_err, "failed to persist failed terminal status");
                    }
                }
            }

            sweep_leases_for_run(&db, worktree_driver.as_ref(), &run_id).await;

            let mut reg = registry.write().await;
            reg.completed_order.push_back(run_id);
            while reg.completed_order.len() > MAX_RETAINED_COMPLETED_RUNS {
                if let Some(oldest) = reg.completed_order.pop_front() {
                    let should_remove = reg
                        .handles
                        .get(&oldest)
                        .is_some_and(|h| !h.active.load(Ordering::SeqCst));
                    if should_remove {
                        reg.handles.remove(&oldest);
                    }
                }
            }
        });

        Ok(response)
    }

    /// Cancels an active run, waits briefly for process-tree termination & worktree release,
    /// and sweeps any lingering worktree leases for `run_id`.
    pub async fn cancel_run(&self, run_id: &RunId) -> Result<CancelRunResponse, DaemonError> {
        let active_entry = {
            let reg = self.registry.read().await;
            reg.handles.get(run_id).map(|h| {
                (
                    h.cancel.clone(),
                    h.done_rx.clone(),
                    h.active.load(Ordering::SeqCst),
                    Arc::clone(&h.worktree_driver),
                )
            })
        };

        let Some((cancel_token, mut done_rx, was_active, worktree_driver)) = active_entry else {
            if !self.db.run_exists(run_id).await? {
                return Err(DaemonError::NotFound(format!("run '{run_id}' not found")));
            }
            sweep_leases_for_run(&self.db, self.lease_driver.as_ref(), run_id).await;
            return Ok(CancelRunResponse {
                run_id: run_id.clone(),
                cancelled: false,
            });
        };

        if !was_active {
            sweep_leases_for_run(&self.db, worktree_driver.as_ref(), run_id).await;
            return Ok(CancelRunResponse {
                run_id: run_id.clone(),
                cancelled: false,
            });
        }

        cancel_token.cancel();

        let _ = tokio::time::timeout(
            Duration::from_millis(CANCEL_WAIT_TIMEOUT_MS),
            done_rx.wait_for(|finished| *finished),
        )
        .await;

        sweep_leases_for_run(&self.db, worktree_driver.as_ref(), run_id).await;

        Ok(CancelRunResponse {
            run_id: run_id.clone(),
            cancelled: true,
        })
    }

    /// Subscribes to an active or recently completed run's replay buffer + live broadcast stream,
    /// or synthesizes replay events from SQLite for older historical runs.
    pub async fn subscribe_run(
        &self,
        run_id: &RunId,
    ) -> Result<Option<RunSubscription>, DaemonError> {
        {
            let reg = self.registry.read().await;
            if let Some(handle) = reg.handles.get(run_id) {
                return Ok(Some(RunSubscription::Live {
                    broadcast_rx: handle.broadcast_tx.subscribe(),
                    history: Arc::clone(&handle.history),
                }));
            }
        }

        match self.db.get_run_details(run_id).await? {
            Some(details) => Ok(Some(RunSubscription::Historical(synthesize_replay_events(
                &details,
            )))),
            None => Ok(None),
        }
    }

    /// Cancels every currently active run and waits briefly for cleanup during daemon shutdown.
    pub async fn cancel_all_active(&self) {
        struct ActiveCancelTarget {
            run_id: RunId,
            cancel: CancellationToken,
            done_rx: watch::Receiver<bool>,
            worktree_driver: Arc<dyn WorktreeDriver>,
        }

        let active_handles: Vec<ActiveCancelTarget> = {
            let reg = self.registry.read().await;
            reg.handles
                .iter()
                .filter(|(_, handle)| handle.active.load(Ordering::SeqCst))
                .map(|(id, handle)| ActiveCancelTarget {
                    run_id: id.clone(),
                    cancel: handle.cancel.clone(),
                    done_rx: handle.done_rx.clone(),
                    worktree_driver: Arc::clone(&handle.worktree_driver),
                })
                .collect()
        };

        for target in &active_handles {
            target.cancel.cancel();
        }

        for mut target in active_handles {
            let _ = tokio::time::timeout(
                Duration::from_millis(CANCEL_WAIT_TIMEOUT_MS),
                target.done_rx.wait_for(|finished| *finished),
            )
            .await;
            sweep_leases_for_run(&self.db, target.worktree_driver.as_ref(), &target.run_id).await;
        }
    }
}

async fn sweep_leases_for_run(db: &DaemonDb, worktree_driver: &dyn WorktreeDriver, run_id: &RunId) {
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
}

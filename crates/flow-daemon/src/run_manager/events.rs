//! Run event coalescing buffer, SQLite projection state, and commit-before-broadcast sink.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    ComposedSystemPrompt, EventPayload, EventStore, FlowGraph, FlowValue, LogStream, NewEvent,
    NodeExecutionSnapshot, NodeId, NodeKind, NodeRunStatus, QuotaStatus, RunEvent, RunEventSink,
    RunId, RunStatus, SessionId, StoredEvent, TokenUsage, TurnId,
};
use flow_engine::executors::is_visual_only_kind;
use flow_harnesses::LOG_COALESCE_INTERVAL_MS;
use tokio::{
    sync::Mutex,
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{db::WorkspaceDb, event_store::WorkspaceEventStore};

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

/// Maximum byte size of a single coalesced `NodeLogChunk` frame written to SQLite and broadcast.
pub const MAX_COALESCED_CHUNK_BYTES: usize = 64 * 1024;

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn split_utf8_chunks(text: &str, max_bytes: usize) -> Vec<String> {
    if text.len() <= max_bytes || max_bytes == 0 {
        return vec![text.to_owned()];
    }
    let mut out = Vec::with_capacity(text.len() / max_bytes + 1);
    let mut rest = text;
    while rest.len() > max_bytes {
        let mut split = floor_char_boundary(rest, max_bytes);
        if split == 0 {
            split = rest.chars().next().map_or(rest.len(), char::len_utf8);
        }
        let (head, tail) = rest.split_at(split);
        out.push(head.to_owned());
        rest = tail;
    }
    if !rest.is_empty() {
        out.push(rest.to_owned());
    }
    out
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

    /// Drains all buffered entries into coalesced [`RunEvent::NodeLogChunk`] frames in FIFO order,
    /// splitting entries larger than [`MAX_COALESCED_CHUNK_BYTES`] on UTF-8 character boundaries.
    pub fn drain_events(&mut self, run_id: &RunId) -> Vec<RunEvent> {
        if self.order.is_empty() {
            return Vec::new();
        }

        let keys = std::mem::take(&mut self.order);
        let mut drained = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(entry) = self.entries.remove(&key) {
                let stream = key.1.to_stream();
                if entry.text.len() <= MAX_COALESCED_CHUNK_BYTES {
                    drained.push(RunEvent::NodeLogChunk {
                        run_id: run_id.clone(),
                        node_id: key.0,
                        stream,
                        text: entry.text,
                        timestamp_unix_ms: entry.timestamp_unix_ms,
                    });
                } else {
                    for chunk in split_utf8_chunks(&entry.text, MAX_COALESCED_CHUNK_BYTES) {
                        drained.push(RunEvent::NodeLogChunk {
                            run_id: run_id.clone(),
                            node_id: key.0.clone(),
                            stream,
                            text: chunk,
                            timestamp_unix_ms: entry.timestamp_unix_ms,
                        });
                    }
                }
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
    session_id: Option<SessionId>,
    event_store: Arc<WorkspaceEventStore>,
    cancel: CancellationToken,
    record_failure: OnceLock<String>,
    /// Serializes SQLite durable appends so drained logs and state events stay in order without
    /// blocking log producers (`buffer_log`). Lock order: `flush_lock` -> `buffer`.
    flush_lock: Mutex<()>,
    buffer: std::sync::Mutex<LogCoalesceBuffer>,
}

impl EventPublisher {
    pub(super) fn new(
        run_id: RunId,
        session_id: Option<SessionId>,
        event_store: Arc<WorkspaceEventStore>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            run_id,
            session_id,
            event_store,
            cancel,
            record_failure: OnceLock::new(),
            flush_lock: Mutex::new(()),
            buffer: std::sync::Mutex::new(LogCoalesceBuffer::default()),
        }
    }

    fn failure_reason(&self) -> Option<&str> {
        self.record_failure.get().map(String::as_str)
    }

    fn buffer_log(&self, node_id: NodeId, stream: LogStream, text: &str, timestamp_unix_ms: u64) {
        crate::lock::lock_mutex(&self.buffer).push(node_id, stream, text, timestamp_unix_ms);
    }

    async fn flush_logs(&self) {
        let _flushing = self.flush_lock.lock().await;
        let frames = crate::lock::lock_mutex(&self.buffer).drain_events(&self.run_id);
        if frames.is_empty() {
            return;
        }
        self.append_events(frames).await;
    }

    async fn flush_and_publish(&self, event: RunEvent) {
        let _flushing = self.flush_lock.lock().await;
        let mut to_send = crate::lock::lock_mutex(&self.buffer).drain_events(&self.run_id);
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
        entry.quota_status.clone_from(&snapshot.quota_status);
        if snapshot.break_reason.is_some() {
            entry.break_reason.clone_from(&snapshot.break_reason);
        }
        if !snapshot.outputs.is_empty() {
            entry.outputs.clone_from(&snapshot.outputs);
        }
        if snapshot.log_asset.is_some() {
            entry.log_asset.clone_from(&snapshot.log_asset);
        }
        if snapshot.composed_prompt.is_some() {
            entry.composed_prompt.clone_from(&snapshot.composed_prompt);
        }
        entry.error.clone_from(&snapshot.error);
        entry.clone()
    }
}

type SessionUnitScope = (
    TurnId,
    Option<flow_contracts::CardId>,
    FlowGraph,
    BTreeMap<NodeId, BTreeSet<NodeId>>,
);

/// [`RunEventSink`] implementation combining 30 Hz log coalescing, SQLite projection updates,
/// and commit-before-broadcast durable event publishing via [`WorkspaceEventStore`].
pub struct DaemonEventSink {
    db: WorkspaceDb,
    projection: Mutex<RunProjection>,
    publisher: Arc<EventPublisher>,
    deferred_succeeded: AtomicBool,
    pub(super) session_unit: Option<SessionUnitScope>,
    loop_seen: Mutex<BTreeMap<NodeId, u32>>,
}

impl DaemonEventSink {
    /// `session_id` is the session the run belongs to, when it belongs to one.
    pub(super) fn new(
        run_id: RunId,
        session_id: Option<SessionId>,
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

    pub(super) async fn set_composed_prompts(
        &self,
        prompts: BTreeMap<NodeId, ComposedSystemPrompt>,
    ) {
        self.projection.lock().await.set_composed_prompts(prompts);
    }

    pub(super) fn take_deferred_succeeded(&self) -> bool {
        self.deferred_succeeded.swap(false, Ordering::AcqRel)
    }

    pub(super) async fn publish_event(&self, event: RunEvent) {
        self.publisher.flush_and_publish(event).await;
    }

    pub(super) fn event_write_failure(&self) -> Option<&str> {
        self.publisher.failure_reason()
    }

    pub(super) async fn total_tokens(&self) -> TokenUsage {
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

    pub(super) fn spawn_coalesce_flusher(
        &self,
        stop: CancellationToken,
    ) -> tokio::task::JoinHandle<()> {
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

    pub(super) async fn recorded_terminal_timestamp(&self) -> Option<u64> {
        self.projection.lock().await.terminal_timestamp_ms
    }

    pub(super) async fn reconcile_final_node(
        &self,
        run_id: &RunId,
        snapshot: &NodeExecutionSnapshot,
    ) {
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
                    entry.quota_status.clone_from(quota_status);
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
                .buffer_log(node_id, stream, &text, timestamp_unix_ms);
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
        emit_derived_session(
            &self.publisher,
            self.session_unit.as_ref(),
            &self.loop_seen,
            &event,
        )
        .await;
    }
}

async fn emit_derived_session(
    p: &EventPublisher,
    unit: Option<&SessionUnitScope>,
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

#[cfg(test)]
mod tests {
    use flow_contracts::{FlowId, WorkspacePaths};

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
            id: FlowId::from("flw-write-fail"),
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

    #[test]
    fn coalesce_buffer_splits_oversized_utf8_chunks_at_64kib_boundaries() {
        let mut buf = LogCoalesceBuffer::default();
        let run_id = RunId::from("run-big-chunk");
        let node_id = NodeId::from("node_utf8");
        // 3-byte UTF-8 sequence repeated past 2x MAX_COALESCED_CHUNK_BYTES.
        let payload = "é─🚀".repeat(20_000);
        assert!(payload.len() > MAX_COALESCED_CHUNK_BYTES * 2);

        buf.push(node_id.clone(), LogStream::Stdout, &payload, 555);
        let frames = buf.drain_events(&run_id);
        assert!(frames.len() >= 3);

        let mut reassembled = String::new();
        for frame in frames {
            let RunEvent::NodeLogChunk {
                node_id: got_node,
                stream,
                text,
                timestamp_unix_ms,
                ..
            } = frame
            else {
                panic!("expected NodeLogChunk");
            };
            assert_eq!(got_node, node_id);
            assert_eq!(stream, LogStream::Stdout);
            assert_eq!(timestamp_unix_ms, 555);
            assert!(text.len() <= MAX_COALESCED_CHUNK_BYTES);
            reassembled.push_str(&text);
        }
        assert_eq!(reassembled, payload);
    }

    #[tokio::test]
    async fn buffer_log_does_not_block_while_flush_holds_flush_lock()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let publisher = EventPublisher::new(
            RunId::from("run-nonblocking-buffer"),
            None,
            Arc::clone(ws_db.event_store()),
            CancellationToken::new(),
        );

        // Simulate an in-flight flush holding `flush_lock` during a slow SQLite write.
        let _inflight_flush = publisher.flush_lock.lock().await;
        publisher.buffer_log(NodeId::from("n1"), LogStream::Stdout, "concurrent-log", 42);
        assert!(!crate::lock::lock_mutex(&publisher.buffer).is_empty());
        drop(_inflight_flush);

        publisher.flush_logs().await;
        let stored = ws_db
            .event_store()
            .replay(&flow_contracts::EventFilter::default(), 0, 10)
            .await?;
        assert_eq!(stored.len(), 1);
        Ok(())
    }
}

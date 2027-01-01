//! Durable per-workspace event log implementing [`flow_contracts::EventStore`].
//!
//! Because log output is coalesced in 33 ms windows per `(node_id, stream)` before appending
//! (`LOG_COALESCE_INTERVAL_MS`), a long run writes at most ~30 log-chunk rows per second per
//! active node stream (at most ~90 rows per second across stdout, stderr, and system for one
//! active node, scaled by the nodes running at once).
//!
//! The text of coalesced log chunks is stored in the `events` table as well as in the run's
//! log files under `<workspace>/.prometheon/runs/<run>/logs`, so the table grows by about the
//! size of the logs (decision D-053 keeps it that way until the Replay view is built).

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use flow_contracts::{
    AssetHandle, AssetKind, AssetStore, CardId, ContractError, ContractResult, EphemeralEvent,
    EphemeralPayload, EventFilter, EventPayload, EventStore, FlowSettings, InsideChangedEvent,
    InvocationProgressEvent, LiveRunningInvocation, LiveWorkerState, NewEvent, NodeId, RunEvent,
    RunId, SessionEvent, SessionId, StoredEvent, TurnId, now_utc_ms,
};
use sqlx::{Row, SqliteConnection, SqlitePool, sqlite::SqliteRow};
use tokio::sync::{Mutex, MutexGuard, broadcast};

const EVENT_BROADCAST_CAPACITY: usize = 10_000;
const EPHEMERAL_BROADCAST_CAPACITY: usize = 4_096;
const MAX_EPHEMERAL_STREAM_BUFFER_BYTES: usize = 16 * 1024 * 1024;
/// Maximum byte length of a single catch-up ephemeral text/reasoning frame sent on WS follow.
pub const MAX_CATCHUP_FRAME_BYTES: usize = 512 * 1024;
/// Threshold above which final raw-log secret masking runs on `spawn_blocking`.
const BLOCKING_MASK_THRESHOLD_BYTES: usize = 64 * 1024;

/// Maximum unread durable event lag before a subscriber or replay cursor is cut off (`1013`).
pub const MAX_SUBSCRIBER_LAG_EVENTS: u64 = 10_000;

/// WebSocket close code (`1013` Try Again Later) sent when lag exceeds [`MAX_SUBSCRIBER_LAG_EVENTS`].
pub const WS_CLOSE_CODE_LAGGED: u16 = 1013;

const SELECT_EVENT_COLS: &str = "seq, ts_utc_ms, session_id, run_id, turn_id, card_id, \
    node_id, invocation_id, top_session_id, session_path_json, payload_json";

/// Retired `events.kind` values whose payloads no longer exist in [`EventPayload`].
/// Old workspace databases can still hold these rows (no destructive schema migration),
/// so replay queries skip them rather than failing deserialization.
const RETIRED_EVENT_KINDS: [&str; 2] = ["session.proposal_made", "session.proposal_settled"];
const NOT_RETIRED_KIND_SQL: &str =
    "kind NOT IN ('session.proposal_made', 'session.proposal_settled')";

/// Pure classification of an [`EventPayload`] into its stored `events.kind` tag.
#[must_use]
pub const fn event_kind_label(payload: &EventPayload) -> &'static str {
    match payload {
        EventPayload::Run(event) => match event {
            RunEvent::RunStateChanged { .. } => "run.state_changed",
            RunEvent::NodeStateChanged { .. } => "run.node_state_changed",
            RunEvent::NodeTelemetry { .. } => "run.node_telemetry",
            RunEvent::NodeLogChunk { .. } => "run.node_log_chunk",
            RunEvent::NodeOutputProduced { .. } => "run.node_output_produced",
            RunEvent::LoopBreakTriggered { .. } => "run.loop_break_triggered",
            RunEvent::NodeLogSealed { .. } => "run.node_log_sealed",
            RunEvent::GuardWarning(_) => "run.guard_warning",
        },
        EventPayload::Session(event) => match event {
            SessionEvent::SessionStarted { .. } => "session.session_started",
            SessionEvent::SettingsChanged { .. } => "session.settings_changed",
            SessionEvent::SessionPausing { .. } => "session.session_pausing",
            SessionEvent::SessionPaused { .. } => "session.session_paused",
            SessionEvent::SessionResumed { .. } => "session.session_resumed",
            SessionEvent::SessionFinished { .. } => "session.session_finished",
            SessionEvent::SessionReopened { .. } => "session.session_reopened",
            SessionEvent::RoundStarted { .. } => "session.round_started",
            SessionEvent::RoundEnded { .. } => "session.round_ended",
            SessionEvent::StopAsked { .. } => "session.stop_asked",
            SessionEvent::TurnStarted { .. } => "session.turn_started",
            SessionEvent::TurnFinished { .. } => "session.turn_finished",
            SessionEvent::TurnHeld { .. } => "session.turn_held",
            SessionEvent::StepRunStarted { .. } => "session.step_run_started",
            SessionEvent::StepRunFinished { .. } => "session.step_run_finished",
            SessionEvent::RunCut { .. } => "session.run_cut",
            SessionEvent::OutputSubmitted { .. } => "session.output_submitted",
            SessionEvent::OutputChecked { .. } => "session.output_checked",
            SessionEvent::SpecChecked { .. } => "session.spec_checked",
            SessionEvent::GateOpened { .. } => "session.gate_opened",
            SessionEvent::GateResolved { .. } => "session.gate_resolved",
            SessionEvent::CardCreated { .. } => "session.card_created",
            SessionEvent::CardMoved { .. } => "session.card_moved",
            SessionEvent::CardRunStarted { .. } => "session.card_run_started",
            SessionEvent::CardRunFinished { .. } => "session.card_run_finished",
            SessionEvent::CardMerged { .. } => "session.card_merged",
            SessionEvent::CardRetestStarted { .. } => "session.card_retest_started",
            SessionEvent::CardRetestFinished { .. } => "session.card_retest_finished",
            SessionEvent::QuestionAsked { .. } => "session.question_asked",
            SessionEvent::QuestionRouted { .. } => "session.question_routed",
            SessionEvent::QuestionAnswered { .. } => "session.question_answered",
            SessionEvent::ChangeSetRecorded { .. } => "session.change_set_recorded",
            SessionEvent::DeliveryStarted { .. } => "session.delivery_started",
            SessionEvent::DeliveryFinished { .. } => "session.delivery_finished",
            SessionEvent::DeliveryRecorded { .. } => "session.delivery_recorded",
            SessionEvent::DeliveryTakeBackStarted { .. } => "session.delivery_take_back_started",
            SessionEvent::DeliveryTakenBack { .. } => "session.delivery_taken_back",
            SessionEvent::TargetBroughtIn { .. } => "session.target_brought_in",
            SessionEvent::ConflictFixCardAdded { .. } => "session.conflict_fix_card_added",
            SessionEvent::IntegrationCardAdded { .. } => "session.integration_card_added",
            SessionEvent::FollowUpCardAdded { .. } => "session.follow_up_card_added",
            SessionEvent::CardBecameRegression { .. } => "session.card_became_regression",
            SessionEvent::BranchesTidied { .. } => "session.branches_tidied",
            SessionEvent::CardGitUpdated { .. } => "session.card_git_updated",
            SessionEvent::FirstVersionDelivered { .. } => "session.first_version_delivered",
            SessionEvent::PlanEstimated { .. } => "session.plan_estimated",
            SessionEvent::AppetiteExceeded { .. } => "session.appetite_exceeded",
            SessionEvent::GitIdentityChanged { .. } => "session.git_identity_changed",
            SessionEvent::DocumentsSynced { .. } => "session.documents_synced",
            SessionEvent::LimitReached { .. } => "session.limit_reached",
            SessionEvent::UsageRecorded { .. } => "session.usage_recorded",
            SessionEvent::ConversationRecorded { .. } => "session.conversation_recorded",
            SessionEvent::AgentOverrideChanged { .. } => "session.agent_override_changed",
            SessionEvent::NodeQueueUpdated { .. } => "session.node_queue_updated",
            SessionEvent::NodeQueueAdmitted { .. } => "session.node_queue_admitted",
            SessionEvent::BreakpointReached { .. } => "session.breakpoint_reached",
            SessionEvent::BreakpointResolved { .. } => "session.breakpoint_resolved",
            SessionEvent::OrphanProcessTerminated { .. } => "session.orphan_process_terminated",
            SessionEvent::TurnSkipped { .. } => "session.turn_skipped",
            SessionEvent::TurnProgress { .. } => "session.turn_progress",
            SessionEvent::CardUpdated { .. } => "session.card_updated",
            SessionEvent::CardRunsAgain { .. } => "session.card_runs_again",
            SessionEvent::CardsAtOnceChanged { .. } => "session.cards_at_once_changed",
            SessionEvent::CardDeleted { .. } => "session.card_deleted",
            SessionEvent::LoopIteration { .. } => "session.loop_iteration",
            SessionEvent::InvocationStarted { .. } => "session.invocation_started",
            SessionEvent::InvocationFinished { .. } => "session.invocation_finished",
            SessionEvent::ToolCalled { .. } => "session.tool_called",
            SessionEvent::ToolReturned { .. } => "session.tool_returned",
            SessionEvent::ConsultAsked { .. } => "session.consult_asked",
            SessionEvent::ConsultAnswered { .. } => "session.consult_answered",
            SessionEvent::HandoffSent { .. } => "session.handoff_sent",
            SessionEvent::IntegrationResult { .. } => "session.integration_result",
            SessionEvent::ArtifactCreated { .. } => "session.artifact_created",
            SessionEvent::AssetSaved { .. } => "session.asset_saved",
            SessionEvent::PictureRequested { .. } => "session.picture_requested",
            SessionEvent::PictureFulfilled { .. } => "session.picture_fulfilled",
            SessionEvent::AssetsCollected { .. } => "session.assets_collected",
            SessionEvent::LimitHit { .. } => "session.limit_hit",
            SessionEvent::LimitCleared { .. } => "session.limit_cleared",
            SessionEvent::SubagentStarted { .. } => "session.subagent_started",
            SessionEvent::SubagentEnded { .. } => "session.subagent_ended",
            SessionEvent::ChildSessionStarted { .. } => "session.child_session_started",
            SessionEvent::ChildSessionEnded { .. } => "session.child_session_ended",
            SessionEvent::HandoverMade { .. } => "session.handover_made",
            SessionEvent::ProcessLeftRunning { .. } => "session.process_left_running",
            SessionEvent::ErrorOccurred { .. } => "session.error_occurred",
            SessionEvent::ChatMessage { .. } => "session.chat_message",
            SessionEvent::OldTextsCleaned { .. } => "session.old_texts_cleaned",
        },
    }
}

/// Pure predicate returning `true` when `event` satisfies all scope constraints in `filter`.
#[must_use]
pub fn event_matches_filter(event: &StoredEvent, filter: &EventFilter) -> bool {
    let session_ok = filter
        .session_id
        .as_ref()
        .is_none_or(|expected| event.session_id.as_ref() == Some(expected));
    let run_ok = filter
        .run_id
        .as_ref()
        .is_none_or(|expected| event.run_id.as_ref() == Some(expected));
    session_ok && run_ok
}

#[derive(Clone, Debug, PartialEq)]
pub enum EventRecvOutcome {
    Event(Box<StoredEvent>),
    LaggedCutoff { close_code: u16, skipped: u64 },
    Closed,
}

#[derive(Debug)]
pub struct LagAwareReceiver {
    rx: broadcast::Receiver<StoredEvent>,
    latest_seq: Arc<AtomicU64>,
}

impl LagAwareReceiver {
    pub async fn recv(&mut self) -> EventRecvOutcome {
        match self.rx.recv().await {
            Ok(ev) => {
                let unread = self
                    .latest_seq
                    .load(Ordering::Acquire)
                    .saturating_sub(ev.seq)
                    + 1;
                if unread > MAX_SUBSCRIBER_LAG_EVENTS {
                    EventRecvOutcome::LaggedCutoff {
                        close_code: WS_CLOSE_CODE_LAGGED,
                        skipped: unread,
                    }
                } else {
                    EventRecvOutcome::Event(Box::new(ev))
                }
            }
            Err(broadcast::error::RecvError::Lagged(skipped)) => EventRecvOutcome::LaggedCutoff {
                close_code: WS_CLOSE_CODE_LAGGED,
                skipped,
            },
            Err(broadcast::error::RecvError::Closed) => EventRecvOutcome::Closed,
        }
    }
}

fn sync_opt<T: Clone>(saved: &mut Option<T>, incoming: &mut Option<T>) {
    if incoming.is_some() {
        saved.clone_from(incoming);
    } else {
        incoming.clone_from(saved);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvocationDeltaSnapshot {
    pub invocation_id: String,
    template: EphemeralEvent,
    pub joined_text: String,
    pub joined_reasoning: String,
    /// The last progress frame sent, the whole live picture (FTR-LIVE), with its `elapsed_ms`
    /// counted on to the moment of the follow.
    pub progress: Option<InvocationProgressEvent>,
    /// The last `inside_changed` picture sent: a wall opened mid-run counts sub-agents at once.
    pub inside: Option<InsideChangedEvent>,
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    if index >= s.len() {
        return s.len();
    }
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

pub(crate) fn split_utf8_chunks(text: &str, max_bytes: usize) -> Vec<String> {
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

impl InvocationDeltaSnapshot {
    #[must_use]
    pub fn catchup_events(&self, ts_utc_ms: i64) -> Vec<EphemeralEvent> {
        let mut payloads = Vec::new();
        // First chunk is marked as the whole text so far (replaces client state); subsequent
        // chunks (only when >512 KiB) stream as deltas so every WebSocket frame stays bounded.
        if !self.joined_reasoning.is_empty() {
            for (idx, chunk) in split_utf8_chunks(&self.joined_reasoning, MAX_CATCHUP_FRAME_BYTES)
                .into_iter()
                .enumerate()
            {
                payloads.push(if idx == 0 {
                    EphemeralPayload::ReasoningSoFar { text: chunk }
                } else {
                    EphemeralPayload::ReasoningDelta { text: chunk }
                });
            }
        }
        if !self.joined_text.is_empty() {
            for (idx, chunk) in split_utf8_chunks(&self.joined_text, MAX_CATCHUP_FRAME_BYTES)
                .into_iter()
                .enumerate()
            {
                payloads.push(if idx == 0 {
                    EphemeralPayload::TextSoFar { text: chunk }
                } else {
                    EphemeralPayload::TextDelta { text: chunk }
                });
            }
        }
        if let Some(inside) = &self.inside {
            payloads.push(EphemeralPayload::InsideChanged(inside.clone()));
        }
        if let Some(progress) = &self.progress {
            payloads.push(EphemeralPayload::Progress(progress.clone()));
        }
        payloads
            .into_iter()
            .map(|payload| EphemeralEvent {
                seq: 0,
                ts_utc_ms,
                payload,
                ..self.template.clone()
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedInvocationStream {
    pub invocation_id: String,
    pub joined_text: String,
    pub joined_reasoning: String,
    pub log_blob: Option<AssetHandle>,
}

#[derive(Default)]
struct StreamMask(flow_engine::MaskedStream);

impl std::fmt::Debug for StreamMask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamMask")
            .field("holding", &self.0.is_holding())
            .finish()
    }
}

#[derive(Debug)]
struct ActiveInvocationStream {
    template: EphemeralEvent,
    text_mask: StreamMask,
    reasoning_mask: StreamMask,
    joined_text: String,
    joined_reasoning: String,
    raw_log_bytes: Vec<u8>,
    /// The last progress frame sent, and when: a catch-up counts its time on to now.
    progress: Option<(InvocationProgressEvent, std::time::Instant)>,
    /// The last inside picture sent, masked, for a catch-up.
    inside: Option<InsideChangedEvent>,
    /// When the run last showed any sign of life: a progress frame, text, thinking, a raw log
    /// line (a sub-agent's work sends no progress frame of the run) or an inside picture.
    last_output: Option<std::time::Instant>,
}

impl ActiveInvocationStream {
    /// The last progress frame as a late follow reads it: its time counted on to now, and how long
    /// the run has shown no sign of life (`quiet_ms`).
    fn caught_up_progress(&self) -> Option<InvocationProgressEvent> {
        self.progress.as_ref().map(|(frame, made)| {
            let since = u64::try_from(made.elapsed().as_millis()).unwrap_or(u64::MAX);
            let quiet = self.last_output.map_or(since, |at| {
                since.min(u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX))
            });
            InvocationProgressEvent {
                elapsed_ms: frame.elapsed_ms.saturating_add(since),
                quiet_ms: Some(quiet),
                ..frame.clone()
            }
        })
    }
}

fn mask_in_place(s: &mut String) {
    if let Cow::Owned(masked) = flow_engine::mask_secrets(s) {
        *s = masked;
    }
}

fn mask_opt_id<T>(opt: &mut Option<T>, as_str: impl Fn(&T) -> &str, make: impl Fn(String) -> T) {
    if let Some(val) = opt
        && let Cow::Owned(masked) = flow_engine::mask_secrets(as_str(val))
    {
        *val = make(masked);
    }
}

/// A worker's state and last action, which carry a CLI's tool name and input, masked.
fn mask_live(state: Option<&mut LiveWorkerState>, last_action: Option<&mut String>) {
    if let Some(LiveWorkerState::ToolCall { tool_name }) = state {
        mask_in_place(tool_name);
    }
    if let Some(action) = last_action {
        mask_in_place(action);
    }
}

fn mask_progress(progress: &mut InvocationProgressEvent) {
    mask_live(progress.state.as_mut(), progress.last_action.as_mut());
    mask_opt_id(&mut progress.active_card_id, CardId::as_str, CardId::new);
    for call in &mut progress.recent_tool_calls {
        mask_in_place(&mut call.name);
        if let Some(summary) = &mut call.summary {
            mask_in_place(summary);
        }
    }
}

/// The sub-agents' live picture masked as a parent's progress frame is: their tool names and
/// last actions; the rest of the frame is counts and ids the daemon made.
fn mask_inside(inside: &mut InsideChangedEvent) {
    for sub in &mut inside.working {
        mask_live(Some(&mut sub.state), sub.last_action.as_mut());
        for text in [sub.label.as_mut(), sub.task.as_mut()]
            .into_iter()
            .flatten()
        {
            mask_in_place(text);
        }
    }
}

fn into_nonempty_utf8(bytes: Vec<u8>) -> Option<String> {
    (!bytes.is_empty()).then(|| {
        String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(&e.into_bytes()).into_owned())
    })
}

fn snapshot_from_stream(
    invocation_id: &str,
    e: &ActiveInvocationStream,
) -> InvocationDeltaSnapshot {
    InvocationDeltaSnapshot {
        invocation_id: invocation_id.to_owned(),
        template: e.template.clone(),
        joined_text: e.joined_text.clone(),
        joined_reasoning: e.joined_reasoning.clone(),
        // The frame is as old as the time since it was made: a late follow reads the time now.
        progress: e.caught_up_progress(),
        inside: e.inside.clone(),
    }
}

async fn mask_log_bytes_offload(raw_log_bytes: Vec<u8>) -> Vec<u8> {
    let mask_sync = |bytes: Vec<u8>| match std::str::from_utf8(&bytes) {
        Ok(raw) => match flow_engine::mask_secrets(raw) {
            Cow::Borrowed(_) => bytes,
            Cow::Owned(masked) => masked.into_bytes(),
        },
        Err(_) => bytes,
    };
    if raw_log_bytes.len() > BLOCKING_MASK_THRESHOLD_BYTES {
        tokio::task::spawn_blocking(move || mask_sync(raw_log_bytes))
            .await
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, "blocking log secret masking task failed");
                Vec::new()
            })
    } else {
        mask_sync(raw_log_bytes)
    }
}

#[derive(Debug, Default)]
struct ActiveStreamsState {
    /// Monotonic internal sequence stamped on every ephemeral broadcast while holding
    /// `active_streams`, so WebSocket catch-up snapshots can skip already-included frames
    /// without altering the wire `EphemeralEvent { seq: 0, .. }` contract.
    ephemeral_seq: u64,
    streams: HashMap<String, ActiveInvocationStream>,
}

/// SQLite-backed [`EventStore`] over a single workspace's `store.db` pool.
#[derive(Debug)]
pub struct WorkspaceEventStore {
    pool: SqlitePool,
    write_lock: Mutex<()>,
    broadcast_tx: broadcast::Sender<StoredEvent>,
    latest_seq: Arc<AtomicU64>,
    ephemeral_tx: broadcast::Sender<EphemeralEvent>,
    sequenced_ephemeral_tx: broadcast::Sender<(u64, EphemeralEvent)>,
    active_streams: std::sync::Mutex<ActiveStreamsState>,
    /// The invocations that run now, by id, with their session: memory only (FTR-LIVE).
    running: std::sync::Mutex<HashMap<String, (SessionId, LiveRunningInvocation)>>,
}

impl WorkspaceEventStore {
    #[must_use]
    pub fn new(pool: SqlitePool) -> Self {
        let (broadcast_tx, _) = broadcast::channel(EVENT_BROADCAST_CAPACITY);
        let (ephemeral_tx, _) = broadcast::channel(EPHEMERAL_BROADCAST_CAPACITY);
        let (sequenced_ephemeral_tx, _) = broadcast::channel(EPHEMERAL_BROADCAST_CAPACITY);
        Self {
            pool,
            write_lock: Mutex::new(()),
            broadcast_tx,
            latest_seq: Arc::new(AtomicU64::new(0)),
            ephemeral_tx,
            sequenced_ephemeral_tx,
            active_streams: std::sync::Mutex::new(ActiveStreamsState::default()),
            running: std::sync::Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn subscribe_lag_aware(&self) -> LagAwareReceiver {
        LagAwareReceiver {
            rx: self.broadcast_tx.subscribe(),
            latest_seq: Arc::clone(&self.latest_seq),
        }
    }

    pub async fn exceeds_lag_cutoff(&self, since_seq: u64) -> ContractResult<bool> {
        Ok(self.last_seq().await?.saturating_sub(since_seq) > MAX_SUBSCRIBER_LAG_EVENTS)
    }

    pub async fn replay_for_invocation(
        &self,
        invocation_id: &str,
        since_seq: u64,
        limit: u32,
    ) -> ContractResult<Vec<StoredEvent>> {
        let (Ok(since_i64), true) = (i64::try_from(since_seq), limit > 0) else {
            return Ok(Vec::new());
        };
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {SELECT_EVENT_COLS} FROM events \
             WHERE invocation_id = ?1 AND seq > ?2 AND {NOT_RETIRED_KIND_SQL} \
             ORDER BY seq ASC LIMIT ?3"
        )))
        .bind(invocation_id)
        .bind(since_i64)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        rows.iter().map(row_to_stored_event).collect()
    }

    #[must_use]
    pub fn subscribe_ephemeral(&self) -> broadcast::Receiver<EphemeralEvent> {
        self.ephemeral_tx.subscribe()
    }

    #[must_use]
    pub(crate) fn subscribe_ephemeral_sequenced(
        &self,
    ) -> broadcast::Receiver<(u64, EphemeralEvent)> {
        self.sequenced_ephemeral_tx.subscribe()
    }

    fn send_ephemeral_locked(&self, state: &mut ActiveStreamsState, event: EphemeralEvent) {
        state.ephemeral_seq = state.ephemeral_seq.wrapping_add(1);
        let seq = state.ephemeral_seq;
        let has_seq = self.sequenced_ephemeral_tx.receiver_count() > 0;
        let has_plain = self.ephemeral_tx.receiver_count() > 0;
        if has_seq && has_plain {
            let _ = self.sequenced_ephemeral_tx.send((seq, event.clone()));
            let _ = self.ephemeral_tx.send(event);
        } else if has_seq {
            let _ = self.sequenced_ephemeral_tx.send((seq, event));
        } else if has_plain {
            let _ = self.ephemeral_tx.send(event);
        }
    }

    pub fn publish_ephemeral(&self, event: EphemeralEvent) {
        self.publish(event, true);
    }

    /// [`Self::publish_ephemeral`] only while the invocation's stream is open: once
    /// [`Self::finish_invocation_stream`] has run, the frame is dropped and `false` comes back.
    /// For a frame sent late, which must never follow `invocation_finished`.
    pub fn publish_ephemeral_if_open(&self, event: EphemeralEvent) -> bool {
        self.publish(event, false)
    }

    fn publish(&self, mut event: EphemeralEvent, open: bool) -> bool {
        event.seq = 0;
        mask_in_place(&mut event.invocation_id);
        mask_opt_id(&mut event.session_id, SessionId::as_str, SessionId::new);
        mask_opt_id(&mut event.run_id, RunId::as_str, RunId::new);
        mask_opt_id(&mut event.turn_id, TurnId::as_str, TurnId::new);
        mask_opt_id(&mut event.card_id, CardId::as_str, CardId::new);
        mask_opt_id(&mut event.node_id, NodeId::as_str, NodeId::new);
        mask_opt_id(&mut event.top_session_id, SessionId::as_str, SessionId::new);
        if let Some(path) = &mut event.session_path {
            for id in path {
                if let Cow::Owned(masked) = flow_engine::mask_secrets(id.as_str()) {
                    *id = SessionId::new(masked);
                }
            }
        }
        // Stateless secret masking runs before locking `active_streams` so concurrent streams do
        // not contend on regex scans.
        match &mut event.payload {
            EphemeralPayload::Log { line, .. }
            | EphemeralPayload::TextSoFar { text: line }
            | EphemeralPayload::ReasoningSoFar { text: line } => {
                mask_in_place(line);
            }
            EphemeralPayload::Progress(progress) => {
                mask_progress(progress);
            }
            EphemeralPayload::InsideChanged(inside) => {
                mask_inside(inside);
            }
            EphemeralPayload::TextDelta { .. }
            | EphemeralPayload::ReasoningDelta { .. }
            | EphemeralPayload::ReplayDone => {}
        }
        let mut guard = crate::lock::lock_mutex(&self.active_streams);
        let key = event.invocation_id.clone();
        let e = if open {
            guard
                .streams
                .entry(key)
                .or_insert_with(|| ActiveInvocationStream {
                    template: EphemeralEvent {
                        payload: EphemeralPayload::ReplayDone,
                        ..event.clone()
                    },
                    text_mask: StreamMask::default(),
                    reasoning_mask: StreamMask::default(),
                    joined_text: String::new(),
                    joined_reasoning: String::new(),
                    raw_log_bytes: Vec::new(),
                    progress: None,
                    inside: None,
                    last_output: None,
                })
        } else if let Some(e) = guard.streams.get_mut(&key) {
            e
        } else {
            return false;
        };
        sync_opt(&mut e.template.session_id, &mut event.session_id);
        sync_opt(&mut e.template.run_id, &mut event.run_id);
        sync_opt(&mut e.template.turn_id, &mut event.turn_id);
        sync_opt(&mut e.template.card_id, &mut event.card_id);
        sync_opt(&mut e.template.node_id, &mut event.node_id);
        sync_opt(&mut e.template.top_session_id, &mut event.top_session_id);
        sync_opt(&mut e.template.session_path, &mut event.session_path);
        if matches!(
            event.payload,
            EphemeralPayload::TextDelta { .. }
                | EphemeralPayload::ReasoningDelta { .. }
                | EphemeralPayload::Log { .. }
                | EphemeralPayload::Progress(_)
                | EphemeralPayload::InsideChanged(_)
        ) {
            e.last_output = Some(std::time::Instant::now());
        }
        match &mut event.payload {
            EphemeralPayload::TextDelta { text } => {
                let Some(out) = into_nonempty_utf8(e.text_mask.0.push(text.as_bytes())) else {
                    return true;
                };
                if e.joined_text.len() < MAX_EPHEMERAL_STREAM_BUFFER_BYTES {
                    e.joined_text.push_str(&out);
                }
                *text = out;
            }
            EphemeralPayload::ReasoningDelta { text } => {
                let Some(out) = into_nonempty_utf8(e.reasoning_mask.0.push(text.as_bytes())) else {
                    return true;
                };
                if e.joined_reasoning.len() < MAX_EPHEMERAL_STREAM_BUFFER_BYTES {
                    e.joined_reasoning.push_str(&out);
                }
                *text = out;
            }
            EphemeralPayload::Log { stream: _, line } => {
                if e.raw_log_bytes.len() < MAX_EPHEMERAL_STREAM_BUFFER_BYTES {
                    e.raw_log_bytes.extend_from_slice(line.as_bytes());
                    if !line.ends_with('\n') {
                        e.raw_log_bytes.push(b'\n');
                    }
                }
            }
            EphemeralPayload::Progress(progress) => {
                e.progress = Some((progress.clone(), std::time::Instant::now()));
            }
            EphemeralPayload::InsideChanged(inside) => {
                e.inside = Some(inside.clone());
            }
            EphemeralPayload::TextSoFar { .. }
            | EphemeralPayload::ReasoningSoFar { .. }
            | EphemeralPayload::ReplayDone => {}
        }
        self.send_ephemeral_locked(&mut guard, event);
        true
    }

    /// Snapshots an active invocation's catch-up buffer without replacing an existing ephemeral
    /// broadcast receiver.
    #[must_use]
    pub fn snapshot_invocation(&self, invocation_id: &str) -> Option<InvocationDeltaSnapshot> {
        self.snapshot_invocation_sequenced(invocation_id).0
    }

    /// Snapshots an active invocation alongside the exact internal ephemeral broadcast sequence
    /// already included in the snapshot, so callers keeping a shared receiver skip duplicates.
    #[must_use]
    pub(crate) fn snapshot_invocation_sequenced(
        &self,
        invocation_id: &str,
    ) -> (Option<InvocationDeltaSnapshot>, u64) {
        let guard = crate::lock::lock_mutex(&self.active_streams);
        let snap = guard
            .streams
            .get(invocation_id)
            .map(|e| snapshot_from_stream(invocation_id, e));
        (snap, guard.ephemeral_seq)
    }

    #[must_use]
    pub(crate) fn follow_invocation_sequenced(
        &self,
        invocation_id: &str,
    ) -> (
        Option<InvocationDeltaSnapshot>,
        u64,
        broadcast::Receiver<(u64, EphemeralEvent)>,
    ) {
        let guard = crate::lock::lock_mutex(&self.active_streams);
        let rx = self.sequenced_ephemeral_tx.subscribe();
        let snap = guard
            .streams
            .get(invocation_id)
            .map(|e| snapshot_from_stream(invocation_id, e));
        (snap, guard.ephemeral_seq, rx)
    }

    #[must_use]
    pub fn follow_invocation(
        &self,
        invocation_id: &str,
    ) -> (
        Option<InvocationDeltaSnapshot>,
        broadcast::Receiver<EphemeralEvent>,
    ) {
        let guard = crate::lock::lock_mutex(&self.active_streams);
        let rx = self.ephemeral_tx.subscribe();
        let snap = guard
            .streams
            .get(invocation_id)
            .map(|e| snapshot_from_stream(invocation_id, e));
        (snap, rx)
    }

    pub async fn finish_invocation_stream(
        &self,
        invocation_id: &str,
        assets: Option<(&dyn AssetStore, &NodeId)>,
    ) -> ContractResult<Option<CompletedInvocationStream>> {
        crate::lock::lock_mutex(&self.running).remove(invocation_id);
        let s = {
            let mut guard = crate::lock::lock_mutex(&self.active_streams);
            let Some(mut s) = guard.streams.remove(invocation_id) else {
                return Ok(None);
            };
            let ts_utc_ms = now_utc_ms();
            if let Some(tail) = into_nonempty_utf8(s.reasoning_mask.0.finish()) {
                if s.joined_reasoning.len() < MAX_EPHEMERAL_STREAM_BUFFER_BYTES {
                    s.joined_reasoning.push_str(&tail);
                }
                self.send_ephemeral_locked(
                    &mut guard,
                    EphemeralEvent {
                        seq: 0,
                        ts_utc_ms,
                        payload: EphemeralPayload::ReasoningDelta { text: tail },
                        ..s.template.clone()
                    },
                );
            }
            if let Some(tail) = into_nonempty_utf8(s.text_mask.0.finish()) {
                if s.joined_text.len() < MAX_EPHEMERAL_STREAM_BUFFER_BYTES {
                    s.joined_text.push_str(&tail);
                }
                self.send_ephemeral_locked(
                    &mut guard,
                    EphemeralEvent {
                        seq: 0,
                        ts_utc_ms,
                        payload: EphemeralPayload::TextDelta { text: tail },
                        ..s.template.clone()
                    },
                );
            }
            s
        };
        let mut log_blob = None;
        if let Some((store, producer)) = assets.filter(|_| !s.raw_log_bytes.is_empty()) {
            let (name, mime) = (format!("{invocation_id}.log"), "text/plain; charset=utf-8");
            let log_bytes = mask_log_bytes_offload(s.raw_log_bytes).await;
            log_blob = Some(
                store
                    .put_bytes(&log_bytes, &name, AssetKind::Log, mime, producer)
                    .await?,
            );
        }
        let f_txt =
            (!s.joined_text.is_empty()).then(|| flow_engine::truncate_for_db_utf8(&s.joined_text));
        let r_txt = (!s.joined_reasoning.is_empty())
            .then(|| flow_engine::truncate_for_db_utf8(&s.joined_reasoning));
        let log_h = log_blob.as_ref().map(|h| h.hash.as_str());
        let log_sz = log_blob
            .as_ref()
            .map(|h| i64::try_from(h.size_bytes).unwrap_or(i64::MAX));
        if f_txt.is_some() || r_txt.is_some() || log_h.is_some() {
            sqlx::query(
                "UPDATE invocations SET final_text = COALESCE(final_text, ?1), \
                 reasoning_text = COALESCE(reasoning_text, ?2), \
                 log_blob_hash = COALESCE(log_blob_hash, ?3), \
                 log_size_bytes = COALESCE(log_size_bytes, ?4) WHERE id = ?5",
            )
            .bind(f_txt)
            .bind(r_txt)
            .bind(log_h)
            .bind(log_sz)
            .bind(invocation_id)
            .execute(&self.pool)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        }
        Ok(Some(CompletedInvocationStream {
            invocation_id: invocation_id.to_owned(),
            joined_text: s.joined_text,
            joined_reasoning: s.joined_reasoning,
            log_blob,
        }))
    }

    /// The settings the session's log last recorded: at its start or at a later change.
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn latest_settings(&self, sid: &SessionId) -> ContractResult<Option<FlowSettings>> {
        let row: Option<String> = sqlx::query_scalar(
            "SELECT payload_json FROM events WHERE session_id = ?1
             AND kind IN ('session.session_started', 'session.settings_changed')
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(sid.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        let Some(json) = row else {
            return Ok(None);
        };
        let payload: EventPayload = serde_json::from_str(&json)
            .map_err(|err| ContractError::Database(format!("invalid event payload JSON: {err}")))?;
        Ok(
            if let EventPayload::Session(
                SessionEvent::SessionStarted { settings, .. }
                | SessionEvent::SettingsChanged { settings, .. },
            ) = payload
            {
                Some(settings)
            } else {
                None
            },
        )
    }
}

// The filters of the Code node view's queries. `+kind` keeps SQLite off the kind index, which
// it would otherwise pick and walk every event of that kind in the workspace: these go by
// session or run instead (`idx_events_session_id`, `idx_events_run_id`).
/// A session's node states and outputs, for the nodes `?2` (a JSON list).
const SESSION_NODE_STATES_WHERE: &str = "session_id = ?1
    AND +kind IN ('run.node_state_changed', 'run.node_output_produced')
    AND node_id IN (SELECT value FROM json_each(?2))";
/// One node's log chunks in one run.
const NODE_LOG_CHUNKS_WHERE: &str = "run_id = ?1 AND node_id = ?2 AND +kind = 'run.node_log_chunk'";
/// The node states of the latest `?2` runs of the flow `?1`.
const FLOW_NODE_STATES_WHERE: &str = "+kind = 'run.node_state_changed'
    AND run_id IN (SELECT id FROM runs WHERE flow_id = ?1 ORDER BY started_at_ms DESC LIMIT ?2)";

impl WorkspaceEventStore {
    /// The newest `limit` events of `kind` in this workspace, newest first (`ORDER BY seq DESC`).
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn latest_of_kind(&self, kind: &str, limit: u32) -> ContractResult<Vec<StoredEvent>> {
        if limit == 0 || RETIRED_EVENT_KINDS.contains(&kind) {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {SELECT_EVENT_COLS} FROM events
             WHERE kind = ?1
             ORDER BY seq DESC LIMIT ?2"
        )))
        .bind(kind)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        rows.iter().map(row_to_stored_event).collect()
    }

    /// The state changes and outputs of the nodes `node_ids` in the session `sid`, oldest
    /// first: what a Code node's view is read from, without the session's other events.
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn session_node_states_and_outputs(
        &self,
        sid: &SessionId,
        node_ids: &[NodeId],
    ) -> ContractResult<Vec<StoredEvent>> {
        let ids: Vec<&str> = node_ids.iter().map(NodeId::as_str).collect();
        let ids = serde_json::to_string(&ids).map_err(|e| ContractError::Other(e.to_string()))?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {SELECT_EVENT_COLS} FROM events WHERE {SESSION_NODE_STATES_WHERE}
             ORDER BY seq ASC"
        )))
        .bind(sid.as_str())
        .bind(ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        rows.iter().map(row_to_stored_event).collect()
    }

    /// The log chunks of the node `node_id` in the run `run_id`, oldest first.
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn node_log_chunks(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
    ) -> ContractResult<Vec<StoredEvent>> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {SELECT_EVENT_COLS} FROM events WHERE {NODE_LOG_CHUNKS_WHERE}
             ORDER BY seq ASC"
        )))
        .bind(run_id.as_str())
        .bind(node_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        rows.iter().map(row_to_stored_event).collect()
    }

    /// The flow id of the session `sid`'s first run, if it has one.
    ///
    /// # Errors
    /// A database error.
    pub async fn session_run_flow_id(&self, sid: &SessionId) -> ContractResult<Option<String>> {
        let found: Option<(String,)> = sqlx::query_as(
            "SELECT flow_id FROM runs WHERE id = (SELECT run_id FROM events
             WHERE session_id = ?1 AND run_id IS NOT NULL ORDER BY seq ASC LIMIT 1)",
        )
        .bind(sid.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        Ok(found.map(|(flow_id,)| flow_id))
    }

    /// The node state changes of the latest `runs` runs of the flows `flow_ids` in this
    /// workspace, oldest first: what a Code node's usual time is read from. Never their log
    /// chunks.
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn node_states_of_flows(
        &self,
        flow_ids: &[String],
        runs: u32,
    ) -> ContractResult<Vec<StoredEvent>> {
        let mut out = Vec::new();
        for flow_id in flow_ids {
            let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT {SELECT_EVENT_COLS} FROM events WHERE {FLOW_NODE_STATES_WHERE}
                 ORDER BY seq ASC"
            )))
            .bind(flow_id)
            .bind(i64::from(runs))
            .fetch_all(&self.pool)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
            for row in &rows {
                out.push(row_to_stored_event(row)?);
            }
        }
        out.sort_by_key(|e| e.seq);
        Ok(out)
    }

    /// The session's breakpoint holds and decisions, oldest first.
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn breakpoint_events(&self, sid: &SessionId) -> ContractResult<Vec<StoredEvent>> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {SELECT_EVENT_COLS} FROM events
             WHERE session_id = ?1
             AND kind IN ('session.breakpoint_reached', 'session.breakpoint_resolved')
             ORDER BY seq ASC"
        )))
        .bind(sid.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        rows.iter().map(row_to_stored_event).collect()
    }

    /// What a round's card selection is read from: the session's rounds, card moves, gates
    /// and conflict-fix cards, oldest first (never its run events).
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn selection_events(&self, sid: &SessionId) -> ContractResult<Vec<SessionEvent>> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {SELECT_EVENT_COLS} FROM events
             WHERE session_id = ?1
             AND kind IN ('session.round_started', 'session.card_moved', 'session.gate_opened',
                          'session.gate_resolved', 'session.conflict_fix_card_added')
             ORDER BY seq ASC"
        )))
        .bind(sid.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        let events = rows.iter().map(row_to_stored_event);
        let session = events.filter_map(|stored| match stored {
            Ok(StoredEvent {
                payload: EventPayload::Session(event),
                ..
            }) => Some(Ok(event)),
            Ok(_) => None,
            Err(err) => Some(Err(err)),
        });
        session.collect()
    }

    /// What a session's usage report reads of its log (FTR-USAGE): its card moves and gates,
    /// with their times, oldest first. Only those kinds are read, never its log chunks.
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn board_and_gate_events(
        &self,
        sid: &SessionId,
    ) -> ContractResult<Vec<(i64, SessionEvent)>> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {SELECT_EVENT_COLS} FROM events
             WHERE session_id = ?1
             AND kind IN ('session.card_moved', 'session.gate_opened', 'session.gate_resolved')
             ORDER BY seq ASC"
        )))
        .bind(sid.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        let events = rows.iter().map(row_to_stored_event);
        let session = events.filter_map(|stored| match stored {
            Ok(StoredEvent {
                ts_utc_ms,
                payload: EventPayload::Session(event),
                ..
            }) => Some(Ok((ts_utc_ms, event))),
            Ok(_) => None,
            Err(err) => Some(Err(err)),
        });
        session.collect()
    }
}

pub(crate) fn preview_240(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    flow_engine::mask_secrets(trimmed)
        .chars()
        .take(240)
        .collect()
}

pub(crate) async fn append_ctx(
    db: &crate::WorkspaceDb,
    c: &crate::ToolContext,
    ev: SessionEvent,
) -> ContractResult<()> {
    let Some(sid) = &c.session_id else {
        return Ok(());
    };
    let tool = matches!(
        ev,
        SessionEvent::ToolCalled { .. } | SessionEvent::ToolReturned { .. }
    );
    let sc = (Some(&c.run_id), c.turn_id.as_ref(), c.card_id.as_ref());
    let mut n = scoped_ev(sid, sc, ev);
    if tool {
        n = n.with_node(c.node_id.clone());
    }
    db.event_store().append(n).await.map(drop)
}

pub(crate) fn scoped_ev(
    sid: &SessionId,
    (run, turn, card): (Option<&RunId>, Option<&TurnId>, Option<&CardId>),
    ev: SessionEvent,
) -> NewEvent {
    let mut n = NewEvent::session(sid.clone(), run.cloned(), ev);
    if let Some(t) = turn {
        n = n.with_turn(t.clone());
    }
    if let Some(c) = card {
        n = n.with_card(c.clone());
    }
    n
}

fn fill_stored_event_scope(s: &mut StoredEvent, val: &serde_json::Value) {
    let Some(raw) = val.get("event") else { return };
    let Some(ev) = raw
        .get("type")
        .map(|_| raw)
        .or_else(|| raw.as_object()?.values().next())
    else {
        return;
    };
    let nul = &serde_json::Value::Null;
    let all = &[
        ev,
        ev.get("artifact").unwrap_or(nul),
        ev.get("asset").unwrap_or(nul),
    ];
    let pick = |objs: &[&serde_json::Value], keys: &str| {
        objs.iter().find_map(|o| {
            keys.split_whitespace().find_map(|k| {
                o.get(k)?
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
            })
        })
    };
    let p = |keys: &str| pick(all, keys);
    s.session_id = s.session_id.take().or(p("session_id").map(SessionId::new));
    s.run_id = s.run_id.take().or(pick(&[ev], "run_id").map(RunId::new));
    s.turn_id = s.turn_id.take().or(p("turn_id").map(TurnId::new));
    s.card_id = s.card_id.take().or(p("card_id").map(CardId::new));
    let nk = "node_id loop_id from_node producer producer_node";
    s.node_id = s.node_id.take().or(p(nk).map(NodeId::new));
    let ik = "invocation_id from_invocation_id consult_invocation_id parent_invocation_id";
    s.invocation_id = s.invocation_id.take().or(p(ik));
}

impl WorkspaceEventStore {
    /// Takes the writer lock. Whoever appends inside a transaction of their own holds it from
    /// before that transaction to after [`Self::announce`], so subscribers see `seq` in order.
    pub(crate) async fn lock_writes(&self) -> MutexGuard<'_, ()> {
        self.write_lock.lock().await
    }

    /// Inserts `event` on `conn` (inside the caller's transaction) and answers it as stored,
    /// with its sequence number and time; nothing is broadcast.
    pub(crate) async fn insert(
        conn: &mut SqliteConnection,
        event: NewEvent,
    ) -> ContractResult<StoredEvent> {
        let mut stored = StoredEvent {
            seq: 0,
            ts_utc_ms: now_utc_ms(),
            session_id: event.session_id().cloned(),
            run_id: event.run_id().cloned(),
            turn_id: event.turn_id().cloned(),
            card_id: event.card_id().cloned(),
            node_id: event.node_id().cloned(),
            invocation_id: event.invocation_id().map(str::to_owned),
            top_session_id: event.top_session_id().cloned(),
            session_path: event.session_path().map(<[SessionId]>::to_vec),
            payload: event.into_payload(),
        };
        let raw_val = serde_json::to_value(&stored.payload)
            .map_err(|e| ContractError::Database(format!("serialize event payload: {e}")))?;
        let raw_json = serde_json::to_string(&raw_val)
            .map_err(|e| ContractError::Database(format!("serialize event payload: {e}")))?;
        // Masked value by value where the text's mask would leave it unreadable.
        let (payload_val, payload_json) = match flow_engine::mask_json_text(&raw_json) {
            Cow::Borrowed(_) => (raw_val, raw_json),
            Cow::Owned(masked_json) => {
                stored.payload = serde_json::from_str(&masked_json).map_err(|e| {
                    ContractError::Database(format!("deserialize masked event payload: {e}"))
                })?;
                let masked_val: serde_json::Value =
                    serde_json::from_str(&masked_json).map_err(|e| {
                        ContractError::Database(format!("deserialize masked event value: {e}"))
                    })?;
                (masked_val, masked_json)
            }
        };
        mask_opt_id(&mut stored.session_id, SessionId::as_str, SessionId::new);
        mask_opt_id(&mut stored.run_id, RunId::as_str, RunId::new);
        mask_opt_id(&mut stored.turn_id, TurnId::as_str, TurnId::new);
        mask_opt_id(&mut stored.card_id, CardId::as_str, CardId::new);
        mask_opt_id(&mut stored.node_id, NodeId::as_str, NodeId::new);
        mask_opt_id(&mut stored.invocation_id, String::as_str, |s| s);
        mask_opt_id(
            &mut stored.top_session_id,
            SessionId::as_str,
            SessionId::new,
        );
        if let Some(path) = &mut stored.session_path {
            for id in path {
                if let Cow::Owned(masked) = flow_engine::mask_secrets(id.as_str()) {
                    *id = SessionId::new(masked);
                }
            }
        }
        fill_stored_event_scope(&mut stored, &payload_val);
        let path_json = stored
            .session_path
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| ContractError::Database(format!("serialize session_path: {e}")))?;
        // An event of a child session carries its tree, read from the session's own row in the
        // same statement: a read before the insert would make the transaction a reader that
        // cannot become the writer once another connection has written.
        let (row_id, top, path): (i64, Option<String>, Option<String>) = sqlx::query_as(
            "INSERT INTO events (ts_utc_ms, session_id, run_id, turn_id, card_id, node_id, \
             invocation_id, top_session_id, session_path_json, kind, payload_json) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, \
             COALESCE(?8, (SELECT top_session_id FROM sessions WHERE id = ?2)), \
             COALESCE(?9, (SELECT json_insert(COALESCE(session_path_json, '[]'), '$[#]', id) \
                           FROM sessions WHERE id = ?2 AND top_session_id IS NOT NULL)), \
             ?10, ?11) RETURNING seq, top_session_id, session_path_json",
        )
        .bind(stored.ts_utc_ms)
        .bind(stored.session_id.as_ref().map(SessionId::as_str))
        .bind(stored.run_id.as_ref().map(RunId::as_str))
        .bind(stored.turn_id.as_ref().map(TurnId::as_str))
        .bind(stored.card_id.as_ref().map(CardId::as_str))
        .bind(stored.node_id.as_ref().map(NodeId::as_str))
        .bind(stored.invocation_id.as_deref())
        .bind(stored.top_session_id.as_ref().map(SessionId::as_str))
        .bind(path_json.as_deref())
        .bind(event_kind_label(&stored.payload))
        .bind(&payload_json)
        .fetch_one(&mut *conn)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        stored.top_session_id = top.map(SessionId::new);
        stored.session_path = (path.as_deref().map(serde_json::from_str))
            .transpose()
            .map_err(|e| ContractError::Database(format!("invalid session path: {e}")))?;
        stored.seq = u64::try_from(row_id).map_err(|err| {
            ContractError::Database(format!("invalid event seq '{row_id}': {err}"))
        })?;
        Ok(stored)
    }

    /// Broadcasts an event once its transaction committed.
    pub(crate) fn announce(&self, stored: &StoredEvent) {
        self.note_running(stored);
        self.latest_seq.store(stored.seq, Ordering::Release);
        let _ = self.broadcast_tx.send(stored.clone());
    }

    /// Keeps the running list in step with the log, before the event goes out: a stored
    /// `invocation_started` adds the invocation, `invocation_finished` takes it away (as does
    /// [`Self::finish_invocation_stream`], which comes first).
    fn note_running(&self, stored: &StoredEvent) {
        let (EventPayload::Session(event), Some(session)) = (&stored.payload, &stored.session_id)
        else {
            return;
        };
        let mut running = crate::lock::lock_mutex(&self.running);
        if let SessionEvent::InvocationStarted {
            invocation_id,
            kind,
            node_id,
            agent_id,
            turn_id,
            card_id,
            harness_id,
            ..
        } = event
        {
            let entry = LiveRunningInvocation {
                invocation_id: invocation_id.clone(),
                node_id: node_id.clone(),
                agent_id: agent_id.clone(),
                turn_id: turn_id.clone(),
                card_id: card_id.clone(),
                started_at_utc_ms: stored.ts_utc_ms,
                kind: Some(*kind),
                harness_id: Some(harness_id.clone()),
                held_ms: None,
                held_since_utc_ms: None,
            };
            running.insert(invocation_id.clone(), (session.clone(), entry));
        } else if let SessionEvent::InvocationFinished { invocation_id, .. } = event {
            running.remove(invocation_id);
        }
    }

    /// Marks a running invocation held on a CLI limit from `at` (`held`), or back at work at
    /// `at` (not `held`), the hold then added to its time not worked (as its record leaves it
    /// out). Memory only, as the running list; nothing for an invocation not in it.
    pub fn note_held(&self, invocation_id: &str, held: bool, at: i64) {
        let mut running = crate::lock::lock_mutex(&self.running);
        let Some((_, entry)) = running.get_mut(invocation_id) else {
            return;
        };
        if held {
            entry.held_since_utc_ms.get_or_insert(at);
        } else if let Some(since) = entry.held_since_utc_ms.take() {
            let spent = u64::try_from(at.saturating_sub(since)).unwrap_or(0);
            entry.held_ms = Some(entry.held_ms.unwrap_or(0).saturating_add(spent));
        }
    }

    /// Takes the invocation out of the running list and evicts any active ephemeral stream
    /// buffer. For an end that never reaches [`Self::finish_invocation_stream`] (a panic or early
    /// return): neither `running` nor `active_streams` retains stale entries.
    pub fn forget_running(&self, invocation_id: &str) {
        crate::lock::lock_mutex(&self.running).remove(invocation_id);
        crate::lock::lock_mutex(&self.active_streams)
            .streams
            .remove(invocation_id);
    }

    /// The invocations of `session` that run now, the oldest first: started in this store and
    /// not finished. Held in memory only, so a store opened after a restart names none.
    #[must_use]
    pub fn running_invocations(&self, session: &SessionId) -> Vec<LiveRunningInvocation> {
        let running = crate::lock::lock_mutex(&self.running);
        let mut out: Vec<LiveRunningInvocation> = (running.values())
            .filter(|(sid, _)| sid == session)
            .map(|(_, entry)| entry.clone())
            .collect();
        drop(running);
        out.sort_by(|a, b| {
            (a.started_at_utc_ms, &a.invocation_id).cmp(&(b.started_at_utc_ms, &b.invocation_id))
        });
        out
    }

    /// Whether the invocation runs now in this store (memory only, as [`Self::running_invocations`]).
    #[must_use]
    pub fn is_running(&self, invocation_id: &str) -> bool {
        crate::lock::lock_mutex(&self.running).contains_key(invocation_id)
    }

    /// Every invocation that runs now in this store, whatever its session, with its last live
    /// frame counted on to now (`None` before its first frame). For the Watch wall.
    #[must_use]
    pub fn watch_running(
        &self,
    ) -> Vec<(
        SessionId,
        LiveRunningInvocation,
        Option<InvocationProgressEvent>,
    )> {
        #[expect(
            clippy::needless_collect,
            reason = "snapshot running lock before acquiring active_streams lock"
        )]
        let running: Vec<(SessionId, LiveRunningInvocation)> =
            crate::lock::lock_mutex(&self.running)
                .values()
                .cloned()
                .collect();
        let streams = crate::lock::lock_mutex(&self.active_streams);
        running
            .into_iter()
            .map(|(sid, entry)| {
                let frame = streams
                    .streams
                    .get(&entry.invocation_id)
                    .and_then(ActiveInvocationStream::caught_up_progress);
                (sid, entry, frame)
            })
            .collect()
    }
}

#[async_trait]
impl EventStore for WorkspaceEventStore {
    async fn append(&self, event: NewEvent) -> ContractResult<StoredEvent> {
        let _guard = self.write_lock.lock().await;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        let stored = Self::insert(&mut tx, event).await?;
        tx.commit()
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        self.announce(&stored);
        Ok(stored)
    }

    fn subscribe(&self) -> broadcast::Receiver<StoredEvent> {
        self.broadcast_tx.subscribe()
    }

    async fn replay(
        &self,
        filter: &EventFilter,
        since_seq: u64,
        limit: u32,
    ) -> ContractResult<Vec<StoredEvent>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let Ok(since_i64) = i64::try_from(since_seq) else {
            return Ok(Vec::new());
        };

        let limit_i64 = i64::from(limit);
        let q = |w: &str| {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT {SELECT_EVENT_COLS} FROM events \
                 WHERE {w} AND {NOT_RETIRED_KIND_SQL} ORDER BY seq ASC LIMIT ?"
            )))
        };
        let query = match (filter.run_id.as_ref(), filter.session_id.as_ref()) {
            (Some(r), Some(s)) => q("run_id = ? AND session_id = ? AND seq > ?")
                .bind(r.as_str())
                .bind(s.as_str())
                .bind(since_i64)
                .bind(limit_i64),
            (Some(r), None) => q("run_id = ? AND seq > ?")
                .bind(r.as_str())
                .bind(since_i64)
                .bind(limit_i64),
            (None, Some(s)) => q("session_id = ? AND seq > ?")
                .bind(s.as_str())
                .bind(since_i64)
                .bind(limit_i64),
            (None, None) => q("seq > ?").bind(since_i64).bind(limit_i64),
        };
        let rows = query
            .fetch_all(&self.pool)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;

        rows.iter().map(row_to_stored_event).collect()
    }

    async fn last_seq(&self) -> ContractResult<u64> {
        let max_seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM events")
            .fetch_one(&self.pool)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        Ok(u64::try_from(max_seq).unwrap_or(0))
    }
}

fn col<'r, T>(row: &'r SqliteRow, name: &str) -> ContractResult<T>
where
    T: sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    row.try_get(name)
        .map_err(|err| ContractError::Database(err.to_string()))
}

fn row_to_stored_event(row: &SqliteRow) -> ContractResult<StoredEvent> {
    let seq_raw: i64 = col(row, "seq")?;
    let seq = u64::try_from(seq_raw)
        .map_err(|err| ContractError::Database(format!("negative event seq '{seq_raw}': {err}")))?;
    let session_path: Option<Vec<SessionId>> = col::<Option<String>>(row, "session_path_json")?
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|err| ContractError::Database(format!("invalid event session_path: {err}")))?;
    let payload: EventPayload = serde_json::from_str(&col::<String>(row, "payload_json")?)
        .map_err(|err| ContractError::Database(format!("invalid event payload JSON: {err}")))?;

    Ok(StoredEvent {
        seq,
        ts_utc_ms: col(row, "ts_utc_ms")?,
        session_id: col::<Option<String>>(row, "session_id")?.map(SessionId::new),
        run_id: col::<Option<String>>(row, "run_id")?.map(RunId::new),
        turn_id: col::<Option<String>>(row, "turn_id")?.map(TurnId::new),
        card_id: col::<Option<String>>(row, "card_id")?.map(CardId::new),
        node_id: col::<Option<String>>(row, "node_id")?.map(NodeId::new),
        invocation_id: col(row, "invocation_id")?,
        top_session_id: col::<Option<String>>(row, "top_session_id")?.map(SessionId::new),
        session_path,
        payload,
    })
}

#[cfg(test)]
mod tests {
    use flow_contracts::{RunStatus, WorkspacePaths};
    use sqlx::sqlite::SqliteConnectOptions;
    use tempfile::TempDir;

    use super::*;
    use crate::db::WorkspaceDb;

    #[test]
    fn collected_assets_are_stored_under_their_own_kind() {
        let collected = SessionEvent::AssetsCollected {
            node_id: NodeId::from("artist"),
            kept: 1,
        };
        assert_eq!(
            event_kind_label(&EventPayload::Session(collected)),
            "session.assets_collected"
        );
    }

    /// The Code node view's queries go by session or run, never over every event of a kind.
    #[tokio::test]
    async fn the_code_node_view_queries_use_the_session_and_run_indexes()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        for (filter, index) in [
            (SESSION_NODE_STATES_WHERE, "idx_events_session_id"),
            (NODE_LOG_CHUNKS_WHERE, "idx_events_run_id"),
            (FLOW_NODE_STATES_WHERE, "idx_events_run_id"),
        ] {
            let sql = format!(
                "EXPLAIN QUERY PLAN SELECT {SELECT_EVENT_COLS} FROM events WHERE {filter}
                 ORDER BY seq ASC"
            );
            let rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
                .bind("a")
                .bind("[\"b\"]")
                .fetch_all(ws_db.pool())
                .await?;
            let plan: Vec<&str> = rows.iter().map(|r| r.3.as_str()).collect();
            let on_events = (plan.iter())
                .find(|d| d.contains("events"))
                .ok_or("no plan")?;
            assert!(on_events.contains(index), "{filter}: {plan:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn append_commits_before_broadcast_and_replays_run_and_session_events()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        let store = Arc::clone(ws_db.event_store());
        assert_eq!(store.last_seq().await?, 0);

        let reader_pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(&store_path)
                .read_only(true),
        )
        .await?;

        let mut rx = store.subscribe();
        let observer = tokio::spawn(async move {
            let received = rx.recv().await?;
            let committed_count: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE seq = ?1")
                    .bind(i64::try_from(received.seq).unwrap_or(0))
                    .fetch_one(&reader_pool)
                    .await
                    .unwrap_or(0);
            Ok::<(StoredEvent, i64), broadcast::error::RecvError>((received, committed_count))
        });

        let run_id = RunId::from("run-ev-1");
        let session_id = SessionId::from("ses-ev-1");
        let first = store
            .append(NewEvent::run(
                run_id.clone(),
                None,
                RunEvent::RunStateChanged {
                    run_id: run_id.clone(),
                    status: RunStatus::Running,
                    timestamp_unix_ms: 1_700_000_000_000,
                    error: None,
                },
            ))
            .await?;
        assert_eq!(first.seq, 1);

        let (observed, committed_on_wake) = observer.await??;
        assert_eq!(observed, first);
        assert_eq!(
            committed_on_wake, 1,
            "event row must already be committed on a separate SQLite reader when subscriber wakes"
        );

        let second = store
            .append(NewEvent::session(
                session_id.clone(),
                Some(run_id.clone()),
                SessionEvent::RoundStarted { round: 1 },
            ))
            .await?;
        assert_eq!(second.seq, 2);
        assert_eq!(store.last_seq().await?, 2);

        let all = store.replay(&EventFilter::default(), 0, 10).await?;
        assert_eq!(all, vec![first.clone(), second.clone()]);

        let session_only = store
            .replay(
                &EventFilter {
                    session_id: Some(session_id.clone()),
                    run_id: None,
                },
                0,
                10,
            )
            .await?;
        assert_eq!(session_only, vec![second.clone()]);

        let both = store
            .replay(
                &EventFilter {
                    session_id: Some(session_id),
                    run_id: Some(run_id.clone()),
                },
                0,
                10,
            )
            .await?;
        assert_eq!(both, vec![second.clone()]);

        let since_first_limited = store
            .replay(
                &EventFilter {
                    session_id: None,
                    run_id: Some(run_id),
                },
                1,
                1,
            )
            .await?;
        assert_eq!(since_first_limited, vec![second]);

        // Verify SQLite chooses the run_id and session_id indexes rather than scanning the table.
        let run_plan_rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(
            "EXPLAIN QUERY PLAN SELECT seq, ts_utc_ms, session_id, run_id, payload_json \
             FROM events WHERE run_id = 'run-ev-1' AND seq > 0 ORDER BY seq ASC LIMIT 10",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert!(
            run_plan_rows
                .iter()
                .any(|(_, _, _, detail)| detail.contains("idx_events_run_id")),
            "expected idx_events_run_id in query plan, got: {run_plan_rows:?}"
        );

        let session_plan_rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(
            "EXPLAIN QUERY PLAN SELECT seq, ts_utc_ms, session_id, run_id, payload_json \
             FROM events WHERE session_id = 'ses-ev-1' AND seq > 0 ORDER BY seq ASC LIMIT 10",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert!(
            session_plan_rows
                .iter()
                .any(|(_, _, _, detail)| detail.contains("idx_events_session_id")),
            "expected idx_events_session_id in query plan, got: {session_plan_rows:?}"
        );

        Ok(())
    }

    #[tokio::test]
    async fn a_late_follow_reads_the_last_frame_with_its_time_counted_on_to_the_follow()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = Arc::clone(ws_db.event_store());
        let frame = InvocationProgressEvent {
            last_action: Some("Bash npm test".to_owned()),
            ..InvocationProgressEvent::at(1_000)
        };
        store.publish_ephemeral(EphemeralEvent::new(
            1,
            "inv_late",
            EphemeralPayload::Progress(frame),
        ));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let progress = store
            .follow_invocation("inv_late")
            .0
            .and_then(|s| s.progress);
        let (elapsed, quiet) = (
            progress.as_ref().map(|p| p.elapsed_ms),
            progress.as_ref().and_then(|p| p.quiet_ms),
        );
        let action = progress.and_then(|p| p.last_action);
        assert!(
            elapsed.is_some_and(|ms| (1_300..60_000).contains(&ms)),
            "{elapsed:?}"
        );
        // The copy says how long the picture has been still: a screen opened now reads the silence.
        assert!(
            quiet.is_some_and(|ms| (300..59_000).contains(&ms)),
            "{quiet:?}"
        );
        assert_eq!(action.as_deref(), Some("Bash npm test"));
        // A raw line (a sub-agent at work sends no frame of the run) is a sign of life too.
        store.publish_ephemeral(EphemeralEvent::new(
            2,
            "inv_late",
            EphemeralPayload::Log {
                stream: flow_contracts::LogStream::Stdout,
                line: "sub-agent: reading src".to_owned(),
            },
        ));
        let quiet = store
            .follow_invocation("inv_late")
            .0
            .and_then(|s| s.progress)
            .and_then(|p| p.quiet_ms);
        assert!(quiet.is_some_and(|ms| ms < 300), "{quiet:?}");
        Ok(())
    }

    #[tokio::test]
    async fn a_child_sessions_events_carry_its_tree_and_its_parent_hears_of_it()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::num::NonZeroU32;

        use flow_contracts::SessionStatus;

        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = Arc::clone(ws_db.event_store());
        for (id, top, path) in [
            ("ses_top", None, None),
            ("ses_kid", Some("ses_top"), Some(r#"["ses_top"]"#)),
            (
                "ses_grand",
                Some("ses_top"),
                Some(r#"["ses_top","ses_kid"]"#),
            ),
        ] {
            sqlx::query(
                "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, \
                 updated_at_utc_ms, top_session_id, session_path_json) \
                 VALUES (?1, 'Running', '{}', 1, 1, ?2, ?3)",
            )
            .bind(id)
            .bind(top)
            .bind(path)
            .execute(ws_db.pool())
            .await?;
        }
        let (top, kid) = (SessionId::from("ses_top"), SessionId::from("ses_kid"));
        let started = SessionEvent::ChildSessionStarted {
            node_id: NodeId::from("art"),
            child_session_id: kid.clone(),
            run_key: "s=ses_top/r=1/t=trn_1/v=1/n=art/i=0".to_owned(),
            attempt: NonZeroU32::MIN,
        };
        let ended = SessionEvent::ChildSessionEnded {
            node_id: NodeId::from("art"),
            child_session_id: kid.clone(),
            status: SessionStatus::Completed,
            reason: None,
        };
        let made = SessionEvent::HandoverMade {
            node_id: NodeId::from("art"),
            child_session_id: kid.clone(),
            status: flow_contracts::ChildHandoverStatus::Stopped,
        };
        let path = |ids: &[&str]| Some(ids.iter().map(|id| SessionId::from(*id)).collect());
        // (session, event, kind, top session and path it is stored with)
        let cases = [
            (&top, started, "session.child_session_started", None, None),
            (&top, ended, "session.child_session_ended", None, None),
            (&top, made, "session.handover_made", None, None),
            (
                &kid,
                SessionEvent::RoundStarted { round: 1 },
                "session.round_started",
                Some(top.clone()),
                path(&["ses_top", "ses_kid"]),
            ),
            (
                &SessionId::from("ses_grand"),
                SessionEvent::RoundStarted { round: 1 },
                "session.round_started",
                Some(top.clone()),
                path(&["ses_top", "ses_kid", "ses_grand"]),
            ),
            (
                &SessionId::from("ses_gone"),
                SessionEvent::RoundStarted { round: 1 },
                "session.round_started",
                None,
                None,
            ),
        ];
        let mut written = Vec::new();
        for (session, event, kind, top_session, session_path) in cases {
            let stored = store
                .append(NewEvent::session(session.clone(), None, event))
                .await?;
            assert_eq!(
                (&stored.top_session_id, &stored.session_path),
                (&top_session, &session_path)
            );
            let row: String = sqlx::query_scalar("SELECT kind FROM events WHERE seq = ?1")
                .bind(i64::try_from(stored.seq)?)
                .fetch_one(ws_db.pool())
                .await?;
            assert_eq!(row, kind);
            written.push(stored);
        }
        assert_eq!(store.replay(&EventFilter::default(), 0, 10).await?, written);
        Ok(())
    }

    #[tokio::test]
    async fn a_follow_catches_up_with_the_last_inside_picture_masked()
    -> Result<(), Box<dyn std::error::Error>> {
        use flow_contracts::{SubRunId, SubRunLive};

        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = Arc::clone(ws_db.event_store());
        let picture = |active: u32, action: &str| {
            EphemeralPayload::InsideChanged(InsideChangedEvent {
                active_subagents: active,
                working: vec![SubRunLive {
                    sub_run_id: SubRunId::new("sub_1"),
                    state: LiveWorkerState::Thinking,
                    last_action: Some(action.to_owned()),
                    label: Some("Explore".to_owned()),
                    task: Some(action.to_owned()),
                    started_at_utc_ms: Some(1_000),
                    tool_calls: None,
                }],
                processes_kept: Some(1),
                total_subagents: Some(active),
                failed_subagents: None,
            })
        };
        store.publish_ephemeral(EphemeralEvent::new(1, "inv_in", picture(1, "Read a.rs")));
        let key_action = "Bash echo sk-ant-api03-CatchUpKey0123456789";
        store.publish_ephemeral(EphemeralEvent::new(2, "inv_in", picture(2, key_action)));
        let snap = store
            .follow_invocation("inv_in")
            .0
            .ok_or("no open stream")?;
        let pictures: Vec<InsideChangedEvent> = snap
            .catchup_events(3)
            .into_iter()
            .filter_map(|e| {
                if let EphemeralPayload::InsideChanged(inside) = e.payload {
                    (e.invocation_id == "inv_in" && e.seq == 0).then_some(inside)
                } else {
                    None
                }
            })
            .collect();
        // The newest picture only, masked as its frame was.
        let [newest] = pictures.as_slice() else {
            return Err(format!("expected one inside picture, got {pictures:?}").into());
        };
        assert_eq!(
            (newest.active_subagents, newest.processes_kept),
            (2, Some(1))
        );
        let action = newest
            .working
            .first()
            .and_then(|w| w.last_action.as_deref());
        assert!(
            action.is_some_and(|a| a.starts_with("Bash echo") && !a.contains("CatchUpKey")),
            "{action:?}"
        );
        // The task a frame names its sub-agent by is masked the same way.
        let task = newest.working.first().and_then(|w| w.task.as_deref());
        assert!(
            task.is_some_and(|t| t.starts_with("Bash echo") && !t.contains("CatchUpKey")),
            "{task:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn round_events_keep_their_kinds_and_come_back_as_written()
    -> Result<(), Box<dyn std::error::Error>> {
        use flow_contracts::{Actor, RoundEnding, StopWhen};

        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = Arc::clone(ws_db.event_store());
        let session_id = SessionId::from("ses-rounds");
        let cases = [
            (
                SessionEvent::RoundEnded {
                    round: 2,
                    ending: RoundEnding::EndedByRule,
                    reason: Some("Rejected: too risky".to_owned()),
                },
                "session.round_ended",
            ),
            (
                SessionEvent::StopAsked {
                    when: StopWhen::AfterRound,
                    round: 3,
                    by: Actor::User,
                },
                "session.stop_asked",
            ),
        ];
        let mut written = Vec::new();
        for (event, kind) in cases {
            let stored = store
                .append(NewEvent::session(session_id.clone(), None, event))
                .await?;
            let row: String = sqlx::query_scalar("SELECT kind FROM events WHERE seq = ?1")
                .bind(i64::try_from(stored.seq)?)
                .fetch_one(ws_db.pool())
                .await?;
            assert_eq!(row, kind);
            written.push(stored);
        }
        let filter = EventFilter {
            session_id: Some(session_id),
            run_id: None,
        };
        assert_eq!(store.replay(&filter, 0, 10).await?, written);
        Ok(())
    }

    #[test]
    fn integration_card_event_kinds_have_stable_labels() {
        use flow_contracts::CardId;

        let cases = [
            (
                SessionEvent::IntegrationCardAdded {
                    card_id: CardId::new("crd_int"),
                    round: 1,
                    related_card_ids: vec![CardId::new("crd_1")],
                },
                "session.integration_card_added",
            ),
            (
                SessionEvent::FollowUpCardAdded {
                    card_id: CardId::new("crd_fu"),
                    from_card_id: CardId::new("crd_1"),
                },
                "session.follow_up_card_added",
            ),
            (
                SessionEvent::CardBecameRegression {
                    card_id: CardId::new("crd_int"),
                    round: 1,
                    finding: "failed".to_owned(),
                },
                "session.card_became_regression",
            ),
            (
                SessionEvent::ChangeSetRecorded {
                    change_set_id: flow_contracts::ChangeSetId::new("chs_1"),
                    turn_id: TurnId::new("trn_build"),
                    folder_id: "fld_1".to_owned(),
                    files: 1,
                    insertions: 2,
                    deletions: 0,
                },
                "session.change_set_recorded",
            ),
        ];
        for (event, want) in cases {
            assert_eq!(event_kind_label(&EventPayload::Session(event)), want);
        }
    }

    #[test]
    fn preview_240_masks_before_truncating_to_240_chars() -> Result<(), Box<dyn std::error::Error>>
    {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../../../definitions/secret-patterns.json"))?;
        let prefix = doc["key_shapes"][0]["prefix"]
            .as_str()
            .ok_or("missing prefix")?;
        let min_len = usize::try_from(doc["key_shapes"][0]["min_length"].as_u64().ok_or("min")?)?;
        let body = format!("7{}", "a1b2c3d4".repeat(min_len.div_ceil(8) + 1));
        let key = format!("{prefix}{body}");

        let short = preview_240(&format!("  used {key} in call  "));
        assert_eq!(
            short,
            format!("used {} in call", flow_engine::SECRET_REMOVED_MARK)
        );
        assert!(flow_engine::collect_secret_pattern_hits(&short).is_empty());

        // Key crosses char 240: masking first prevents a half-cut key from leaking.
        let crossing = preview_240(&format!("{} {key}", "x".repeat(232)));
        assert_eq!(crossing.chars().count(), 240);
        assert!(!crossing.contains(&body[..8]));
        assert!(flow_engine::collect_secret_pattern_hits(&crossing).is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn latest_of_kind_reads_newest_first_over_kind_seq_index()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = ws_db.event_store();
        let sid = SessionId::from("ses_kind");
        for round in 1..=3 {
            store
                .append(NewEvent::session(
                    sid.clone(),
                    None,
                    SessionEvent::RoundStarted { round },
                ))
                .await?;
        }
        store
            .append(NewEvent::session(
                sid,
                None,
                SessionEvent::SessionFinished {
                    status: flow_contracts::SessionStatus::Completed,
                },
            ))
            .await?;

        let got = store.latest_of_kind("session.round_started", 2).await?;
        let seqs: Vec<u64> = got.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, [3, 2]);
        assert!(
            store
                .latest_of_kind("session.round_started", 0)
                .await?
                .is_empty()
        );

        let plan_rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(
            "EXPLAIN QUERY PLAN SELECT seq FROM events \
             WHERE kind = 'session.round_started' ORDER BY seq DESC LIMIT 2",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert!(
            plan_rows
                .iter()
                .any(|(_, _, _, detail)| detail.contains("idx_events_kind_seq")),
            "expected idx_events_kind_seq in query plan, got: {plan_rows:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn replay_skips_retired_proposal_event_rows() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = ws_db.event_store();
        let sid = SessionId::from("ses_legacy_proposals");
        let inv = "inv_legacy_proposals";

        let first = store
            .append(
                NewEvent::session(sid.clone(), None, SessionEvent::RoundStarted { round: 1 })
                    .with_invocation(inv),
            )
            .await?;

        for (kind, payload_json) in [
            (
                "session.proposal_made",
                r#"{"stream":"session","event":{"type":"proposal_made","proposal_id":"prp_old_1","target":{"kind":"agent_main_prompt","agent_id":"agt_1"},"summary":"old"}}"#,
            ),
            (
                "session.proposal_settled",
                r#"{"stream":"session","event":{"type":"proposal_settled","proposal_id":"prp_old_1","status":"accepted"}}"#,
            ),
        ] {
            sqlx::query(
                "INSERT INTO events (ts_utc_ms, session_id, invocation_id, kind, payload_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .bind(1_760_000_000_000_i64)
            .bind(sid.as_str())
            .bind(inv)
            .bind(kind)
            .bind(payload_json)
            .execute(ws_db.pool())
            .await?;
        }

        let last = store
            .append(
                NewEvent::session(
                    sid.clone(),
                    None,
                    SessionEvent::SessionFinished {
                        status: flow_contracts::SessionStatus::Completed,
                    },
                )
                .with_invocation(inv),
            )
            .await?;
        assert!(last.seq > first.seq + 2);

        let session_filter = EventFilter {
            session_id: Some(sid),
            run_id: None,
        };
        // Full session replay skips the two retired rows without error and respects LIMIT.
        let page1 = store.replay(&session_filter, 0, 1).await?;
        assert_eq!(page1.len(), 1);
        assert_eq!(page1[0].seq, first.seq);

        let page2 = store.replay(&session_filter, page1[0].seq, 10).await?;
        assert_eq!(page2.len(), 1);
        assert_eq!(page2[0].seq, last.seq);

        // Unfiltered workspace replay and invocation replay also skip the retired rows.
        let all = store.replay(&EventFilter::default(), 0, 10).await?;
        let all_seqs: Vec<u64> = all.iter().map(|e| e.seq).collect();
        assert_eq!(all_seqs, [first.seq, last.seq]);

        let by_inv = store.replay_for_invocation(inv, 0, 10).await?;
        let inv_seqs: Vec<u64> = by_inv.iter().map(|e| e.seq).collect();
        assert_eq!(inv_seqs, [first.seq, last.seq]);

        // latest_of_kind returns empty for retired kinds rather than failing JSON decode.
        assert!(
            store
                .latest_of_kind("session.proposal_made", 10)
                .await?
                .is_empty()
        );
        assert!(
            store
                .latest_of_kind("session.proposal_settled", 10)
                .await?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn forget_running_evicts_both_running_and_active_streams()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = ws_db.event_store();
        let inv = "inv_panic_leak";
        store.publish_ephemeral(EphemeralEvent::new(
            now_utc_ms(),
            inv.to_owned(),
            EphemeralPayload::TextDelta {
                text: "partial output".to_owned(),
            },
        ));
        assert!(store.snapshot_invocation(inv).is_some());

        store.forget_running(inv);
        assert!(store.snapshot_invocation(inv).is_none());
        assert!(!store.publish_ephemeral_if_open(EphemeralEvent::new(
            now_utc_ms(),
            inv.to_owned(),
            EphemeralPayload::TextDelta {
                text: "late".to_owned(),
            },
        )));
        Ok(())
    }

    #[test]
    fn catchup_events_splits_large_utf8_buffers_into_bounded_frames_losslessly() {
        let big_reasoning = "思─".repeat(160_000);
        let big_text = "hé🚀".repeat(170_000);
        assert!(big_reasoning.len() > MAX_CATCHUP_FRAME_BYTES);
        assert!(big_text.len() > MAX_CATCHUP_FRAME_BYTES);

        let snap = InvocationDeltaSnapshot {
            invocation_id: "inv_big".to_owned(),
            template: EphemeralEvent::new(0, "inv_big".to_owned(), EphemeralPayload::ReplayDone),
            joined_text: big_text.clone(),
            joined_reasoning: big_reasoning.clone(),
            progress: None,
            inside: None,
        };
        let frames = snap.catchup_events(1_234);
        let (mut got_reasoning, mut got_text) = (String::new(), String::new());
        let (mut saw_r_so_far, mut saw_r_delta, mut saw_t_so_far, mut saw_t_delta) =
            (false, false, false, false);

        for frame in frames {
            match frame.payload {
                EphemeralPayload::ReasoningSoFar { text } => {
                    assert!(!saw_r_so_far);
                    assert!(text.len() <= MAX_CATCHUP_FRAME_BYTES);
                    saw_r_so_far = true;
                    got_reasoning.push_str(&text);
                }
                EphemeralPayload::ReasoningDelta { text } => {
                    assert!(saw_r_so_far);
                    assert!(text.len() <= MAX_CATCHUP_FRAME_BYTES);
                    saw_r_delta = true;
                    got_reasoning.push_str(&text);
                }
                EphemeralPayload::TextSoFar { text } => {
                    assert!(!saw_t_so_far);
                    assert!(text.len() <= MAX_CATCHUP_FRAME_BYTES);
                    saw_t_so_far = true;
                    got_text.push_str(&text);
                }
                EphemeralPayload::TextDelta { text } => {
                    assert!(saw_t_so_far);
                    assert!(text.len() <= MAX_CATCHUP_FRAME_BYTES);
                    saw_t_delta = true;
                    got_text.push_str(&text);
                }
                EphemeralPayload::Log { .. }
                | EphemeralPayload::Progress(_)
                | EphemeralPayload::InsideChanged(_)
                | EphemeralPayload::ReplayDone => {}
            }
        }
        assert!(saw_r_so_far && saw_r_delta && saw_t_so_far && saw_t_delta);
        assert_eq!(got_reasoning, big_reasoning);
        assert_eq!(got_text, big_text);
    }
}

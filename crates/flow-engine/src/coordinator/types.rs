use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Instant};

use async_trait::async_trait;
use flow_contracts::{
    AssetStore, Blake3Hash, ContractError, ContractResult, HarnessAdapter, HarnessId,
    HarnessOutcome, HarnessRequest, LibraryItemId, NodeExecutionSnapshot, NodeId, NodeRunStatus,
    RawLogChunk, RunEvent, RunEventSink, RunId, RunResultBranch, RunStatus, SessionId, TokenUsage,
    ValidationError, WorktreeDriver,
    session_runtime::{
        Actor, BreakpointActionRequest, CutRunRecord, ExecutionLane, HeldBreakpointState,
        LimitKind, NodeContinuationMode, PermitBypassReason, RunOverrideAudit, SessionGuardLimits,
    },
    traits::{ExecutionPermitPool, ExecutionPermitRequest},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    branch_gate::QueueWaits, executors::RunFolder, session_engine::breakpoints::BreakpointPlan,
};

const fn default_true() -> bool {
    true
}

/// Runtime configuration for [`super::FlowCoordinator`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorConfig {
    /// Branches of one run working at once (1 runs a plain folder's nodes one after another),
    /// unless [`super::FlowCoordinator::with_live_branch_cap`] gives a live cap. The daemon-wide
    /// caps on agent processes are the [`PermitGatedHarness`]'s pool.
    pub max_concurrency: usize,
    #[serde(default = "default_true")]
    pub workspace_is_git: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_git_head: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub node_output_subdirs: BTreeMap<NodeId, String>,
    /// The run's other writable Git folders: their result branches go in their repositories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<RunFolder>,
}

impl Default for CoordinatorConfig {
    fn default() -> Self {
        Self {
            max_concurrency: 4,
            workspace_is_git: true,
            workspace_git_head: None,
            node_output_subdirs: BTreeMap::new(),
            folders: Vec::new(),
        }
    }
}

/// Pluggable host-native I/O adapters injected into [`super::FlowCoordinator`].
#[derive(Clone)]
pub struct CoordinatorServices {
    pub worktree_driver: Arc<dyn WorktreeDriver>,
    pub asset_store: Arc<dyn AssetStore>,
    pub harness_adapter: Arc<dyn HarnessAdapter>,
    pub event_sink: Arc<dyn RunEventSink>,
}

/// Final summary returned when [`super::FlowCoordinator::execute_flow`] succeeds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunExecutionReport {
    pub run_id: RunId,
    pub status: RunStatus,
    pub total_tokens: TokenUsage,
    pub nodes: BTreeMap<NodeId, NodeExecutionSnapshot>,
    /// The branches a plain run published; a session's run publishes none, so each of its
    /// entries names the commit with an empty branch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub result_branches: Vec<RunResultBranch>,
    /// Nodes whose brief, inputs or output a person changed at a breakpoint.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub override_audits: BTreeMap<NodeId, RunOverrideAudit>,
}

/// Errors produced during static validation or async flow execution.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("flow validation failed: {0:?}")]
    Validation(Vec<ValidationError>),
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error("flow execution cancelled")]
    Cancelled,
    #[error("flow execution failed: {0}")]
    Execution(String),
}

/// A no-op [`RunEventSink`] useful when callers do not need live event streaming.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopEventSink;

#[async_trait]
impl RunEventSink for NoopEventSink {
    async fn emit(&self, _event: RunEvent) {}
}

/// How a session steers one of its flow runs.
#[derive(Clone)]
pub struct RunControls {
    pub session_id: SessionId,
    /// Stop now: running nodes are cancelled and kept as cut runs.
    pub stop_now: CancellationToken,
    /// Pause: no node starts any more; nodes already running finish and checkpoint. A node
    /// still waiting at a gate or for a free slot counts as drained and waits for resume.
    pub pause_drain: CancellationToken,
    pub guard_limits: SessionGuardLimits,
    /// Reads what a cut node left to resume from; without it the cut runs carry nothing.
    pub cut_probe: Option<Arc<dyn CutRunProbe>>,
    /// Where the run holds before nodes start; `None` holds nowhere.
    pub breakpoints: Option<RunBreakpoints>,
}

/// A node whose run a stop cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutNode {
    pub run_id: RunId,
    pub node_id: NodeId,
    pub iteration: u32,
    /// The worktree the node worked in, still leased.
    pub worktree: Option<PathBuf>,
    /// The commit the cut attempt started from, when known.
    pub start_commit: Option<String>,
}

/// What a cut run left to resume from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CutDetails {
    pub cli_session_id: Option<String>,
    /// The asset holding the patch of its uncommitted changes.
    pub patch_asset_hash: Option<Blake3Hash>,
}

/// Gathers a cut node's CLI session and partial patch (the daemon's invocation records).
#[async_trait]
pub trait CutRunProbe: Send + Sync {
    async fn cut_details(&self, node: &CutNode) -> CutDetails;
}

/// How a session's flow run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum RunEnd {
    Finished(RunExecutionReport),
    /// A pause or a round limit drained the run; nodes that never started are `Pending`.
    Drained {
        nodes: BTreeMap<NodeId, NodeExecutionSnapshot>,
        total_tokens: TokenUsage,
        limit: Option<LimitKind>,
    },
    /// Stop now, or a time or token limit, cut the running nodes.
    Cut {
        cut_runs: Vec<CutRunRecord>,
        total_tokens: TokenUsage,
        limit: Option<LimitKind>,
    },
}

/// Where an interrupted session run picks up again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunCheckpoint {
    /// Nodes the interrupted run finished, as it left them: they never run again, and their
    /// outputs feed the nodes after them.
    pub completed: BTreeMap<NodeId, NodeExecutionSnapshot>,
    /// How each cut node continues; it reaches the node's next start as JSON on
    /// [`crate::session_engine::recovery::CONTINUATION_PORT`].
    pub continuations: BTreeMap<NodeId, NodeContinuationMode>,
    /// The files each node's failed try wrote (a Try again), measured from where that node
    /// first started in the failed run, so they fit its first start here: they reach that start
    /// like a continuation, also inside a loop that starts again from round 1 (a cut node's
    /// work there was made against a later round's base and is dropped). Only its first start
    /// gets them; its later rounds start from their round's base.
    pub earlier_tries: BTreeMap<NodeId, NodeContinuationMode>,
}

/// Whether a node an earlier run left behind counts as finished.
pub(super) const fn finished_snapshot(snap: &NodeExecutionSnapshot) -> bool {
    match snap.status {
        NodeRunStatus::Succeeded | NodeRunStatus::Skipped => true,
        NodeRunStatus::Pending
        | NodeRunStatus::Running
        | NodeRunStatus::Failed
        | NodeRunStatus::Cancelled
        | NodeRunStatus::RolledBack => false,
    }
}

/// What the permit pool is told about one agent node of a run (FTR-QUEUE).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodePermitFacts {
    pub lane: ExecutionLane,
    /// It runs on the user's local model server, so the local cap applies as well.
    pub local_model: bool,
    /// The Library tools of its agent that only one run may use at a time.
    pub exclusive_items: Vec<LibraryItemId>,
}

/// A run's [`HarnessAdapter`] behind the daemon-wide [`ExecutionPermitPool`]: an agent takes
/// its place right before its process starts and gives it back when the process ends. The wait
/// in line comes before the inner adapter runs, so it never counts as the node's working time.
///
/// A node held anywhere else (a breakpoint, a human gate, a session hold) holds no place, as
/// long as the hold happens before [`HarnessAdapter::execute`] is called, never inside it.
/// Likewise the inner adapter must never wait for a CLI limit to reset while the permit is held:
/// today flow nodes run with `publish_node_events: false`, so the runner fails at once instead
/// of waiting; a task that lets flow nodes wait for a reset must give the place back around it.
pub struct PermitGatedHarness {
    pub inner: Arc<dyn HarnessAdapter>,
    pub pool: Arc<dyn ExecutionPermitPool>,
    pub session_id: Option<SessionId>,
    /// The top session of the tree a child session's run is in: its agents wait in line as
    /// the tree's (`None` for a top session and a plain run).
    pub top_session_id: Option<SessionId>,
    /// Set for a run that never waits in line (a trial the user is watching).
    pub bypass: Option<PermitBypassReason>,
    pub nodes: BTreeMap<NodeId, NodePermitFacts>,
    /// Where the time each node waited in line is kept (shared with the run's coordinator).
    pub waits: Arc<QueueWaits>,
}

#[async_trait]
impl HarnessAdapter for PermitGatedHarness {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let facts = self.nodes.get(&req.node_id).cloned().unwrap_or_default();
        let ask = ExecutionPermitRequest {
            run_id: req.run_id.clone(),
            node_id: req.node_id.clone(),
            session_id: self.session_id.clone(),
            top_session_id: self.top_session_id.clone(),
            harness_id: req.harness_id.clone().unwrap_or_else(|| HarnessId::new("")),
            local_model: facts.local_model,
            lane: facts.lane,
            bypass: self.bypass,
            exclusive_items: facts.exclusive_items,
        };
        let asked = clock_now();
        // A pause drain or a stop that comes while the node waits in line takes it out of the
        // line before its process starts: it never holds a place it does not use.
        let _permit = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                self.waits.leave_line(&req.node_id);
                return Err(ContractError::Cancelled);
            }
            () = self.waits.drained() => {
                self.waits.leave_line(&req.node_id);
                return Err(ContractError::Cancelled);
            }
            permit = self.pool.acquire(ask) => permit?,
        };
        self.waits.record(&req.node_id, asked, clock_now());
        self.inner.execute(req, log_tx, cancel).await
    }
}

/// A person's decision at a held breakpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct BreakpointDecision {
    pub action: BreakpointActionRequest,
    pub by: Actor,
}

/// Receives `BreakpointHit` (the held node, with its brief, named values and resolved prompt)
/// and answers with the person's decision. Called again on the same hold with `refusal` set
/// when the previous decision was refused: it must then wait for a new decision, not repeat
/// the refused one. Several nodes of one run can be held at once.
#[async_trait]
pub trait BreakpointHandler: Send + Sync {
    async fn breakpoint_hit(
        &self,
        held: &HeldBreakpointState,
        refusal: Option<&str>,
    ) -> BreakpointDecision;
}

/// Breakpoints of one run: where it holds and who decides.
#[derive(Clone)]
pub struct RunBreakpoints {
    pub plan: BreakpointPlan,
    pub handler: Arc<dyn BreakpointHandler>,
}

/// "Now" for the loop and run clocks, as a `std::time::Instant` read from tokio's clock. Outside
/// a paused test runtime it is the same monotonic clock as `Instant::now()` (and needs no
/// runtime to be called); under `#[tokio::test(start_paused = true)]` it stands still while
/// tasks work, so a test of a loop timeout does not count a busy machine's scheduler delay.
pub(super) fn clock_now() -> Instant {
    tokio::time::Instant::now().into_std()
}

pub(super) fn now_unix_ms() -> u64 {
    u64::try_from(flow_contracts::now_utc_ms()).unwrap_or(0)
}

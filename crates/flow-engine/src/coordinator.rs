use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    num::NonZeroU32,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use flow_contracts::{
    AssetStore, Blake3Hash, BreakReason, ContractError, EdgeKind, ExecutionContext, FlowEdge,
    FlowGraph, FlowNode, FlowValue, GitSnapshot, HarnessAdapter, LoopPolicy, NodeExecutionRequest,
    NodeExecutionResult, NodeExecutionSnapshot, NodeExecutor, NodeExecutorRegistry, NodeId,
    NodeKind, NodeRunStatus, PortId, QuotaStatus, RunEvent, RunEventSink, RunId, RunResultBranch,
    RunStatus, SessionId, TokenUsage, ValidationError, WorkspacePaths, WorktreeDriver,
    default_ports_for_kind, ports,
    session_runtime::{
        Actor, BreakpointActionRequest, CutRunReason, CutRunRecord, HeldBreakpointState, LimitKind,
        NodeContinuationMode, RunOverrideAudit, SessionGuardLimits,
    },
    traits::NodeExecutionFailure,
};
use flow_contracts::{
    ContractResult, HarnessId, HarnessOutcome, HarnessRequest, LibraryItemId, RawLogChunk,
    session_runtime::{ExecutionLane, PermitBypassReason},
    traits::{ExecutionPermitPool, ExecutionPermitRequest},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::{
    branch_gate::{BranchGate, BranchSlot, QueueWaits},
    executors::{
        DefaultNodeExecutorRegistry, GateHook, LeaseTrackingWorktreeDriver, RunFolder, RunGates,
        format_unregistered_executor_errors, is_visual_only_kind, loop_policy,
        validate_registered_executors,
    },
    loop_eval::evaluate_loop_break,
    session_engine::{
        breakpoints::{BreakpointPlan, BreakpointResolution, apply_run_edits, manual_outputs},
        card_loop::is_checker_loopback_port,
        lifecycle::{GuardUsage, guard_breach, guard_cut},
        recovery::CONTINUATION_PORT,
    },
    validator::{hands_on_within_round, validate_flow},
};

const fn default_true() -> bool {
    true
}

/// Runtime configuration for [`FlowCoordinator`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorConfig {
    /// Branches of one run working at once (1 runs a plain folder's nodes one after another),
    /// unless [`FlowCoordinator::with_live_branch_cap`] gives a live cap. The daemon-wide caps on
    /// agent processes are the [`PermitGatedHarness`]'s pool.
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

/// Pluggable host-native I/O adapters injected into [`FlowCoordinator`].
#[derive(Clone)]
pub struct CoordinatorServices {
    pub worktree_driver: Arc<dyn WorktreeDriver>,
    pub asset_store: Arc<dyn AssetStore>,
    pub harness_adapter: Arc<dyn HarnessAdapter>,
    pub event_sink: Arc<dyn RunEventSink>,
}

/// Final summary returned when [`FlowCoordinator::execute_flow`] succeeds.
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
    /// [`CONTINUATION_PORT`].
    pub continuations: BTreeMap<NodeId, NodeContinuationMode>,
}

/// Whether a node an earlier run left behind counts as finished.
fn finished_snapshot(snap: &NodeExecutionSnapshot) -> bool {
    match snap.status {
        NodeRunStatus::Succeeded | NodeRunStatus::Skipped => true,
        NodeRunStatus::Pending
        | NodeRunStatus::Running
        | NodeRunStatus::Failed
        | NodeRunStatus::Cancelled
        | NodeRunStatus::RolledBack => false,
    }
}

/// Pure map from each `LoopController` node ID in `graph` to the set of member node IDs inside
/// that loop's body.
#[must_use]
pub fn loop_body_nodes_map(graph: &FlowGraph) -> BTreeMap<NodeId, BTreeSet<NodeId>> {
    GraphTopology::from_graph(graph).loop_body_nodes
}

/// The cut nodes of `checkpoint` that start fresh because they rerun with an unfinished loop
/// from round 1, so the caller can say so where the person reads it.
pub fn continuations_restarting_with_loop(
    graph: &FlowGraph,
    checkpoint: &RunCheckpoint,
) -> Vec<NodeId> {
    let carried = carried_continuations(&GraphTopology::from_graph(graph), checkpoint);
    (checkpoint.continuations.keys())
        .filter(|id| !carried.contains_key(*id))
        .cloned()
        .collect()
}

/// The continuations a resumed run hands on. A node inside a loop the earlier run had not
/// finished reruns with that loop from round 1, so it starts fresh: work cut in a later round
/// was made against that round's base and never carries over to round 1.
fn carried_continuations(
    topology: &GraphTopology,
    checkpoint: &RunCheckpoint,
) -> BTreeMap<NodeId, NodeContinuationMode> {
    let loop_finished =
        |loop_id: &NodeId| (checkpoint.completed.get(loop_id)).is_some_and(finished_snapshot);
    let mut carried = BTreeMap::new();
    for (node_id, mode) in &checkpoint.continuations {
        let reruns_with_loop = (topology.loop_body_nodes.iter())
            .any(|(loop_id, body)| body.contains(node_id) && !loop_finished(loop_id));
        if reruns_with_loop {
            tracing::info!(
                node = %node_id,
                "the node reruns with its loop from round 1, so its cut work starts afresh"
            );
            continue;
        }
        carried.insert(node_id.clone(), mode.clone());
    }
    carried
}

const TASK_PENDING: u8 = 0;
const TASK_STARTED: u8 = 1;
const TASK_HELD: u8 = 2;

/// Whether a spawned node has started its executor, or was held back by a drain first.
#[derive(Clone)]
struct TaskStart {
    state: Arc<AtomicU8>,
    cancel: CancellationToken,
}

impl TaskStart {
    fn hold_back(&self) {
        let held = self.state.compare_exchange(
            TASK_PENDING,
            TASK_HELD,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        if held.is_ok() {
            self.cancel.cancel();
        }
    }

    fn get(&self) -> u8 {
        self.state.load(Ordering::SeqCst)
    }
}

/// Runs the node's executor only if no drain held the node back first.
struct StartGuard {
    inner: Arc<dyn NodeExecutor>,
    state: Arc<AtomicU8>,
}

#[async_trait]
impl NodeExecutor for StartGuard {
    async fn execute(
        &self,
        req: NodeExecutionRequest,
    ) -> flow_contracts::ContractResult<NodeExecutionResult> {
        let start = self.state.compare_exchange(
            TASK_PENDING,
            TASK_STARTED,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        if start.is_err() {
            return Err(ContractError::Cancelled);
        }
        self.inner.execute(req).await
    }
}

async fn wait_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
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

struct BreakpointRun {
    plan: BreakpointPlan,
    audits: BTreeMap<NodeId, RunOverrideAudit>,
    /// When each node in flight was held (start, end), for pausing its loop's clock.
    held: BTreeMap<NodeId, (Instant, Instant)>,
}

/// The breakpoints of a running flow, shared by the tasks of its nodes.
#[derive(Clone)]
struct RunHold {
    state: Arc<tokio::sync::Mutex<BreakpointRun>>,
    handler: Arc<dyn BreakpointHandler>,
}

/// Actor-driven async execution engine for validated directed flow graphs with
/// bounded cyclic loops, semaphore-bounded parallelism, worktree checkpointing,
/// and deterministic quota/timeout rollback.
///
/// Dispatches every executable node uniformly through [`NodeExecutorRegistry`].
pub struct FlowCoordinator {
    config: CoordinatorConfig,
    lease_tracker: Arc<LeaseTrackingWorktreeDriver>,
    event_sink: Arc<dyn RunEventSink>,
    executor_registry: Arc<dyn NodeExecutorRegistry>,
    gate_hook: Option<Arc<dyn GateHook>>,
    branch_cap: Option<watch::Receiver<usize>>,
    queue_waits: Arc<QueueWaits>,
}

impl FlowCoordinator {
    #[must_use]
    pub fn new(config: CoordinatorConfig, services: CoordinatorServices) -> Self {
        Self::with_custom_executors(config, services, |_, _| {})
    }

    /// Builds a [`FlowCoordinator`] and allows callers in higher crates (such as `flow-daemon`)
    /// to register additional [`NodeExecutor`]s sharing the coordinator's `lease_tracker`.
    #[must_use]
    pub fn with_custom_executors<F>(
        config: CoordinatorConfig,
        services: CoordinatorServices,
        customize: F,
    ) -> Self
    where
        F: FnOnce(&mut DefaultNodeExecutorRegistry, Arc<LeaseTrackingWorktreeDriver>),
    {
        let lease_tracker = Arc::new(LeaseTrackingWorktreeDriver::new(Arc::clone(
            &services.worktree_driver,
        )));
        let mut registry = DefaultNodeExecutorRegistry::with_workspace_config(
            Arc::clone(&lease_tracker),
            Arc::clone(&services.asset_store),
            Arc::clone(&services.harness_adapter),
            Arc::clone(&services.event_sink),
            config.workspace_is_git,
            config.workspace_git_head.clone(),
            config.node_output_subdirs.clone(),
        );
        customize(&mut registry, Arc::clone(&lease_tracker));
        Self {
            config,
            lease_tracker,
            event_sink: services.event_sink,
            executor_registry: Arc::new(registry),
            gate_hook: None,
            branch_cap: None,
            queue_waits: Arc::new(QueueWaits::default()),
        }
    }

    /// Makes human review nodes and "wait for me" steps wait for `hook`'s decision.
    #[must_use]
    pub fn with_gate_hook(mut self, hook: Arc<dyn GateHook>) -> Self {
        self.gate_hook = Some(hook);
        self
    }

    /// Caps the run's branches at `cap`, read again each time a node asks (FTR-QUEUE: the
    /// daemon's live global cap), in place of `max_concurrency`.
    #[must_use]
    pub fn with_live_branch_cap(mut self, cap: watch::Receiver<usize>) -> Self {
        self.branch_cap = Some(cap);
        self
    }

    /// Shares `waits` with the run's [`PermitGatedHarness`], so the time its nodes wait in line
    /// for a place does not count toward their loop's timeout.
    #[must_use]
    pub fn with_queue_waits(mut self, waits: Arc<QueueWaits>) -> Self {
        self.queue_waits = waits;
        self
    }

    /// Validates structural graph rules and verifies that every executable node kind has a
    /// registered [`NodeExecutor`] before the flow starts.
    pub fn validate_graph(&self, graph: &FlowGraph) -> Result<(), EngineError> {
        if let Err(errors) = validate_flow(graph) {
            return Err(EngineError::Validation(errors));
        }

        if let Err(unregistered) =
            validate_registered_executors(graph, self.executor_registry.as_ref())
        {
            return Err(EngineError::Contract(ContractError::InvalidInput(
                format_unregistered_executor_errors(&unregistered),
            )));
        }

        Ok(())
    }

    pub async fn execute_flow(
        &self,
        run_id: RunId,
        workspace: WorkspacePaths,
        graph: FlowGraph,
        cancel: CancellationToken,
    ) -> Result<RunExecutionReport, EngineError> {
        self.execute_flow_with_breakpoints(run_id, workspace, graph, cancel, None)
            .await
    }

    /// [`Self::execute_flow`], holding before nodes at the run's breakpoints (and before every
    /// node in step mode) until the handler decides. Only the held node waits: the rest of the
    /// run goes on, and the time a node is held does not count toward its loop's timeout.
    pub async fn execute_flow_with_breakpoints(
        &self,
        run_id: RunId,
        workspace: WorkspacePaths,
        graph: FlowGraph,
        cancel: CancellationToken,
        breakpoints: Option<RunBreakpoints>,
    ) -> Result<RunExecutionReport, EngineError> {
        match self
            .run(run_id, workspace, graph, cancel, None, None, breakpoints)
            .await?
        {
            RunEnd::Finished(report) => Ok(report),
            RunEnd::Drained { .. } | RunEnd::Cut { .. } => Err(EngineError::Cancelled),
        }
    }

    /// Runs a session's flow under `controls`: it can drain on pause, be cut by stop now,
    /// and pauses itself when it reaches one of the session's guard limits.
    pub async fn execute_session_run(
        &self,
        run_id: RunId,
        workspace: WorkspacePaths,
        graph: FlowGraph,
        controls: &RunControls,
    ) -> Result<RunEnd, EngineError> {
        let cancel = controls.stop_now.clone();
        let breakpoints = controls.breakpoints.clone();
        self.run(
            run_id,
            workspace,
            graph,
            cancel,
            Some(controls),
            None,
            breakpoints,
        )
        .await
    }

    /// Runs a session's flow again from `checkpoint`: finished nodes are not run again and the
    /// cut nodes start with their continuation.
    pub async fn execute_flow_from_checkpoint(
        &self,
        run_id: RunId,
        workspace: WorkspacePaths,
        graph: FlowGraph,
        controls: &RunControls,
        checkpoint: &RunCheckpoint,
    ) -> Result<RunEnd, EngineError> {
        let cancel = controls.stop_now.clone();
        self.run(
            run_id,
            workspace,
            graph,
            cancel,
            Some(controls),
            Some(checkpoint),
            controls.breakpoints.clone(),
        )
        .await
    }

    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    async fn run(
        &self,
        run_id: RunId,
        workspace: WorkspacePaths,
        graph: FlowGraph,
        cancel: CancellationToken,
        controls: Option<&RunControls>,
        checkpoint: Option<&RunCheckpoint>,
        breakpoints: Option<RunBreakpoints>,
    ) -> Result<RunEnd, EngineError> {
        self.validate_graph(&graph)?;
        let holds = breakpoints.map(|b| RunHold {
            state: Arc::new(tokio::sync::Mutex::new(BreakpointRun {
                plan: b.plan,
                audits: BTreeMap::new(),
                held: BTreeMap::new(),
            })),
            handler: b.handler,
        });

        let topology = GraphTopology::from_graph(&graph);
        let mut scheduler = SchedulerState::new(&topology);
        let mut continuations = BTreeMap::new();
        if let Some(checkpoint) = checkpoint {
            scheduler.seed_completed(&topology, &checkpoint.completed);
            continuations = carried_continuations(&topology, checkpoint);
        }
        let mut total_tokens = TokenUsage::default();
        let gates = self
            .gate_hook
            .as_ref()
            .map(|hook| RunGates::new(Arc::clone(hook), &graph));

        self.event_sink
            .emit(RunEvent::RunStateChanged {
                run_id: run_id.clone(),
                status: RunStatus::Running,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
            })
            .await;

        let branches = match &self.branch_cap {
            Some(cap) => BranchGate::new(cap.clone()),
            None => BranchGate::fixed(self.config.max_concurrency),
        };
        let run_cancel = CancellationToken::new();
        let mut join_set: JoinSet<ExecutorTaskResult> = JoinSet::new();

        let drain = controls.map_or_else(CancellationToken::new, |c| c.pause_drain.clone());
        // A new run starts with nobody held out of the line.
        self.queue_waits.reopen();
        let limits = controls.map(|c| c.guard_limits).unwrap_or_default();
        let started_at = clock_now();
        let deadline = limits
            .max_duration_ms
            .map(|ms| tokio::time::Instant::from_std(started_at) + Duration::from_millis(ms));
        let mut starts: BTreeMap<NodeId, TaskStart> = BTreeMap::new();
        let mut draining = false;
        let mut stop: Option<CutRunReason> = None;
        let mut limit: Option<LimitKind> = None;
        let mut cut_nodes: Vec<(NodeId, u32)> = Vec::new();

        let mut cancelled = false;
        let mut fatal_error: Option<EngineError> = None;

        loop {
            if cancel.is_cancelled() && !cancelled {
                stop.get_or_insert(CutRunReason::UserStop);
                cancelled = true;
                run_cancel.cancel();
            }
            let usage = GuardUsage {
                round: 0,
                tokens: total_tokens.total(),
                elapsed_ms: u64::try_from(
                    clock_now()
                        .saturating_duration_since(started_at)
                        .as_millis(),
                )
                .unwrap_or(u64::MAX),
            };
            if let (false, Some(kind)) = (cancelled, guard_breach(&limits, usage)) {
                limit.get_or_insert(kind);
                if let Some(reason) = guard_cut(kind) {
                    stop.get_or_insert(reason);
                    cancelled = true;
                    run_cancel.cancel();
                }
            }
            if drain.is_cancelled() && !draining {
                draining = true;
                starts.values().for_each(TaskStart::hold_back);
                self.queue_waits.drain();
            }

            if !cancelled && !draining && fatal_error.is_none() {
                let max_round = limits.max_rounds.map(NonZeroU32::get);
                match self
                    .advance_scheduler(
                        &run_id,
                        &workspace,
                        &topology,
                        &mut scheduler,
                        total_tokens,
                        &branches,
                        &run_cancel,
                        &mut join_set,
                        gates.as_ref(),
                        max_round,
                        &mut starts,
                        &mut continuations,
                        holds.as_ref(),
                    )
                    .await
                {
                    Ok(false) => {}
                    Ok(true) => {
                        limit.get_or_insert(LimitKind::Rounds);
                        draining = true;
                        starts.values().for_each(TaskStart::hold_back);
                        self.queue_waits.drain();
                    }
                    Err(EngineError::Cancelled) => {
                        cancelled = true;
                        run_cancel.cancel();
                    }
                    Err(err) => {
                        fatal_error = Some(err);
                        run_cancel.cancel();
                    }
                }
            }

            if join_set.is_empty() {
                break;
            }

            tokio::select! {
                biased;
                () = cancel.cancelled(), if !cancelled => {}
                () = drain.cancelled(), if !draining => {}
                () = wait_until(deadline), if !cancelled => {}
                maybe_joined = join_set.join_next() => {
                    if let Some(join_result) = maybe_joined {
                        match join_result {
                            Ok(mut task_result) => {
                                let branch = task_result.branch.take();
                                let node_id = task_result.node_id.clone();
                                for waited in self.queue_waits.take(&node_id) {
                                    scheduler.pause_loop_clocks(&topology, &node_id, waited);
                                }
                                if let Some(hold) = &holds
                                    && let Some(held) = hold.state.lock().await.held.remove(&node_id)
                                {
                                    scheduler.pause_loop_clocks(&topology, &node_id, held);
                                }
                                // A node that left the line for its place before its process
                                // started never ran: a drain holds it back, a stop does not cut it.
                                let in_line = self.queue_waits.take_left_line(&node_id);
                                let state = starts.remove(&node_id).map_or(TASK_STARTED, |s| s.get());
                                if state == TASK_HELD || (in_line && draining && !cancelled) {
                                    drop(branch);
                                    self.hold_back_node(&run_id, &mut scheduler, &node_id, task_result.iteration).await;
                                    continue;
                                }
                                let clean = matches!(&task_result.outcome, ExecutorTaskOutcome::Completed(r) if r.failure.is_none());
                                if stop.is_some() && state == TASK_STARTED && !clean && !in_line {
                                    cut_nodes.push((node_id, task_result.iteration));
                                }
                                self.handle_executor_completion(
                                    &run_id,
                                    &topology,
                                    &mut scheduler,
                                    &mut total_tokens,
                                    task_result,
                                    &mut cancelled,
                                    &mut fatal_error,
                                    &run_cancel,
                                )
                                .await;
                                drop(branch);
                            }
                            Err(join_err) => {
                                if fatal_error.is_none() {
                                    fatal_error = Some(EngineError::Execution(format!(
                                        "executor task panicked or aborted: {join_err}"
                                    )));
                                }
                                run_cancel.cancel();
                            }
                        }
                    }
                }
            }
        }

        let mut cut_runs = Vec::new();
        if let (Some(reason), Some(controls)) = (stop, controls) {
            let worktrees = self.lease_tracker.snapshot_for_run(&run_id).await;
            for (node_id, iteration) in cut_nodes {
                let node = CutNode {
                    run_id: run_id.clone(),
                    worktree: worktrees.get(&node_id).cloned(),
                    start_commit: self.lease_tracker.start_commit(&run_id, &node_id).await,
                    node_id,
                    iteration,
                };
                let details = match &controls.cut_probe {
                    Some(probe) => probe.cut_details(&node).await,
                    None => CutDetails::default(),
                };
                cut_runs.push(CutRunRecord {
                    session_id: controls.session_id.clone(),
                    run_id: node.run_id,
                    node_id: node.node_id,
                    attempt: NonZeroU32::new(iteration).unwrap_or(NonZeroU32::MIN),
                    cli_session_id: details.cli_session_id,
                    patch_asset_hash: details.patch_asset_hash,
                    cut_reason: reason,
                    cut_at_utc_ms: i64::try_from(now_unix_ms()).unwrap_or(i64::MAX),
                });
            }
        }

        // Guaranteed worktree cleanup on completion, failure, or cancellation.
        self.lease_tracker.release_run(&run_id).await;

        // A pause that held nothing back (every node had run) lets the run finish. A loop
        // controller stays Running between rounds, so a Running node is held back too.
        let held = (scheduler.snapshots.values())
            .any(|s| matches!(s.status, NodeRunStatus::Pending | NodeRunStatus::Running));
        if cancelled || (draining && fatal_error.is_none() && (held || limit.is_some())) {
            self.event_sink
                .emit(RunEvent::RunStateChanged {
                    run_id: run_id.clone(),
                    status: RunStatus::Cancelled,
                    timestamp_unix_ms: now_unix_ms(),
                    error: None,
                })
                .await;
            return match (cancelled, stop) {
                (true, None) => Err(EngineError::Cancelled),
                (true, Some(_)) => Ok(RunEnd::Cut {
                    cut_runs,
                    total_tokens,
                    limit,
                }),
                (false, _) => Ok(RunEnd::Drained {
                    nodes: scheduler.snapshots,
                    total_tokens,
                    limit,
                }),
            };
        }

        if let Some(err) = fatal_error {
            self.event_sink
                .emit(RunEvent::RunStateChanged {
                    run_id: run_id.clone(),
                    status: RunStatus::Failed,
                    timestamp_unix_ms: now_unix_ms(),
                    error: Some(err.to_string()),
                })
                .await;
            return Err(err);
        }

        let mut result_branches = if self.config.workspace_is_git {
            compute_result_branches(&run_id, &graph, &scheduler.snapshots)
        } else {
            Vec::new()
        };
        let folders = &self.config.folders;
        result_branches.extend(compute_folder_result_branches(
            &run_id,
            &graph,
            &scheduler.snapshots,
            folders,
        ));
        // The repository each branch goes in: its folder's, else the workspace's.
        let repo_of = |rb: &RunResultBranch| {
            let folder = (folders.iter()).find(|f| rb.folder_id.as_ref() == Some(&f.id));
            folder.map_or(workspace.workspace_root.as_path(), |f| f.repo.as_path())
        };
        if controls.is_some() {
            // A session's run publishes no branch: the session puts its work on its own branch
            // (and a card's), so the run's record names each snapshot's commit only.
            result_branches.iter_mut().for_each(|rb| rb.branch.clear());
        } else {
            let mut published: Vec<&RunResultBranch> = Vec::with_capacity(result_branches.len());
            for rb in &result_branches {
                if let Err(err) = self
                    .lease_tracker
                    .publish_branch(repo_of(rb), &rb.branch, &rb.commit)
                    .await
                {
                    for prev in published.into_iter().rev() {
                        if let Err(del_err) = self
                            .lease_tracker
                            .delete_branch(repo_of(prev), &prev.branch, &prev.commit)
                            .await
                        {
                            tracing::warn!(
                                %run_id,
                                branch = %prev.branch,
                                error = %del_err,
                                "failed to remove partially published result branch"
                            );
                        }
                    }
                    let engine_err = EngineError::Contract(err);
                    self.event_sink
                        .emit(RunEvent::RunStateChanged {
                            run_id: run_id.clone(),
                            status: RunStatus::Failed,
                            timestamp_unix_ms: now_unix_ms(),
                            error: Some(engine_err.to_string()),
                        })
                        .await;
                    return Err(engine_err);
                }
                published.push(rb);
            }
        }

        self.event_sink
            .emit(RunEvent::RunStateChanged {
                run_id: run_id.clone(),
                status: RunStatus::Succeeded,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
            })
            .await;

        Ok(RunEnd::Finished(RunExecutionReport {
            run_id,
            status: RunStatus::Succeeded,
            total_tokens,
            nodes: scheduler.snapshots,
            result_branches,
            override_audits: match holds {
                Some(hold) => std::mem::take(&mut hold.state.lock().await.audits),
                None => BTreeMap::new(),
            },
        }))
    }

    /// Puts a node a drain held back before it started back to `Pending`.
    async fn hold_back_node(
        &self,
        run_id: &RunId,
        scheduler: &mut SchedulerState,
        node_id: &NodeId,
        iteration: u32,
    ) {
        scheduler.in_flight.remove(node_id);
        if let Some(snap) = scheduler.snapshots.get_mut(node_id) {
            snap.status = NodeRunStatus::Pending;
        }
        self.event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                status: NodeRunStatus::Pending,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
                invocation_id: None,
            })
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn advance_scheduler(
        &self,
        run_id: &RunId,
        workspace: &WorkspacePaths,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        run_tokens: TokenUsage,
        branches: &Arc<BranchGate>,
        run_cancel: &CancellationToken,
        join_set: &mut JoinSet<ExecutorTaskResult>,
        gates: Option<&RunGates>,
        max_round: Option<u32>,
        starts: &mut BTreeMap<NodeId, TaskStart>,
        continuations: &mut BTreeMap<NodeId, NodeContinuationMode>,
        holds: Option<&RunHold>,
    ) -> Result<bool, EngineError> {
        let mut capped = false;
        loop {
            if run_cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }

            let ready_steps = scheduler.plan_ready_steps(topology, run_tokens, clock_now());
            if ready_steps.is_empty() {
                break;
            }

            let mut broke_loop = false;
            for step in ready_steps {
                if run_cancel.is_cancelled() {
                    return Err(EngineError::Cancelled);
                }

                match step {
                    ScheduledStep::Skipped {
                        node_id,
                        iteration,
                        outputs,
                    } => {
                        self.emit_outputs(run_id, &node_id, &outputs).await;
                        self.event_sink
                            .emit(RunEvent::NodeStateChanged {
                                run_id: run_id.clone(),
                                node_id,
                                status: NodeRunStatus::Skipped,
                                iteration,
                                timestamp_unix_ms: now_unix_ms(),
                                error: None,
                                invocation_id: None,
                            })
                            .await;
                    }
                    ScheduledStep::LoopContinued {
                        node_id,
                        completed_iteration,
                        outputs,
                    } => {
                        tracing::debug!(
                            %run_id,
                            %node_id,
                            completed_iteration,
                            next_iteration = completed_iteration.saturating_add(1),
                            "loop continuing to next iteration"
                        );
                        self.emit_outputs(run_id, &node_id, &outputs).await;
                    }
                    ScheduledStep::LoopBreak(break_step) => {
                        self.complete_loop_break(run_id, topology, scheduler, *break_step)
                            .await?;
                        broke_loop = true;
                    }
                    ScheduledStep::Execute(exec_step) => {
                        let Some(node) = topology.nodes.get(&exec_step.node_id) else {
                            continue;
                        };
                        // Past the session's round limit nothing more starts: the run drains.
                        if capped || max_round.is_some_and(|max| exec_step.iteration > max) {
                            capped = true;
                            self.hold_back_node(
                                run_id,
                                scheduler,
                                &exec_step.node_id,
                                exec_step.iteration,
                            )
                            .await;
                            continue;
                        }

                        let Some(executor) = self.executor_registry.executor_for(&node.kind) else {
                            debug_assert!(false, "validated node missing registered executor");
                            return Err(EngineError::Execution(
                                "missing executor after validation".to_owned(),
                            ));
                        };
                        let start = TaskStart {
                            state: Arc::new(AtomicU8::new(TASK_PENDING)),
                            cancel: run_cancel.child_token(),
                        };
                        let executor: Arc<dyn NodeExecutor> = Arc::new(StartGuard {
                            inner: executor,
                            state: Arc::clone(&start.state),
                        });
                        let executor = match gates {
                            Some(gates) => gates.wrap(node, executor),
                            None => executor,
                        };

                        let mut inputs = exec_step.inputs;
                        if let Some(mode) = continuations.remove(&exec_step.node_id) {
                            let value = serde_json::to_value(&mode).map_err(|err| {
                                EngineError::Execution(format!("continuation: {err}"))
                            })?;
                            inputs.insert(PortId::from(CONTINUATION_PORT), FlowValue::Json(value));
                        }
                        let req = NodeExecutionRequest::new(
                            run_id.clone(),
                            workspace.clone(),
                            node.clone(),
                            exec_step.iteration,
                            inputs,
                            start.cancel.clone(),
                            exec_step.prev_clean_snapshot,
                        )
                        .with_workspace_inputs(exec_step.workspace_inputs)
                        .with_given(topology.given.clone());

                        let spawn_params = ExecutorSpawnParams {
                            executor,
                            req,
                            step_kind: exec_step.step_kind,
                            branches: Arc::clone(branches),
                            queue_waits: Arc::clone(&self.queue_waits),
                            event_sink: Arc::clone(&self.event_sink),
                        };

                        starts.insert(exec_step.node_id.clone(), start);
                        let hold = holds
                            .filter(|_| exec_step.step_kind == StepExecutionKind::Standard)
                            .cloned();
                        join_set.spawn(run_held_executor_task(spawn_params, hold));
                    }
                }
            }

            if !broke_loop || capped {
                break;
            }
        }

        Ok(capped)
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_executor_completion(
        &self,
        run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        total_tokens: &mut TokenUsage,
        task_result: ExecutorTaskResult,
        cancelled: &mut bool,
        fatal_error: &mut Option<EngineError>,
        run_cancel: &CancellationToken,
    ) {
        let node_id = task_result.node_id;
        scheduler.in_flight.remove(&node_id);

        match task_result.outcome {
            ExecutorTaskOutcome::Completed(result) => match task_result.step_kind {
                StepExecutionKind::Standard => {
                    if let Some(err) = self
                        .complete_standard_node(
                            run_id,
                            topology,
                            scheduler,
                            total_tokens,
                            &node_id,
                            task_result.iteration,
                            *result,
                        )
                        .await
                    {
                        if fatal_error.is_none() {
                            *fatal_error = Some(err);
                        }
                        run_cancel.cancel();
                    }
                }
                StepExecutionKind::LoopEntry => {
                    self.emit_outputs(run_id, &node_id, &result.outputs).await;
                    scheduler.record_loop_entry_completion(
                        topology,
                        &node_id,
                        result.outputs,
                        clock_now(),
                    );
                }
            },
            ExecutorTaskOutcome::Cancelled { iteration } => {
                if let Some(snap) = scheduler.snapshots.get_mut(&node_id) {
                    snap.status = NodeRunStatus::Cancelled;
                    snap.iteration = iteration;
                }
                *cancelled = true;
                run_cancel.cancel();
            }
            ExecutorTaskOutcome::Failed { iteration, error } => {
                self.record_node_failure(
                    run_id,
                    scheduler,
                    &node_id,
                    iteration,
                    NodeRunStatus::Failed,
                    &error,
                    None,
                )
                .await;
                if fatal_error.is_none() {
                    *fatal_error = Some(error);
                }
                run_cancel.cancel();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn complete_standard_node(
        &self,
        run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        total_tokens: &mut TokenUsage,
        node_id: &NodeId,
        iteration: u32,
        result: NodeExecutionResult,
    ) -> Option<EngineError> {
        let prev_quota = scheduler
            .snapshots
            .get(node_id)
            .map_or(QuotaStatus::Healthy, |snap| snap.quota_status.clone());
        *total_tokens = total_tokens.saturating_add(&result.token_usage);

        if result.token_usage.total() > 0
            || result.quota_status != QuotaStatus::Healthy
            || (result.failure.is_none() && prev_quota != QuotaStatus::Healthy)
        {
            self.event_sink
                .emit(RunEvent::NodeTelemetry {
                    run_id: run_id.clone(),
                    node_id: node_id.clone(),
                    iteration,
                    token_usage: result.token_usage,
                    run_tokens: *total_tokens,
                    quota_status: result.quota_status.clone(),
                })
                .await;
        }

        if let Some(failure) = result.failure {
            if let Some(snap) = scheduler.snapshots.get_mut(node_id) {
                snap.token_usage = snap.token_usage.saturating_add(&result.token_usage);
                if result.token_usage.total() > 0 || result.quota_status != QuotaStatus::Healthy {
                    snap.quota_status = result.quota_status;
                }
            }
            let status = if result.rolled_back_to_ref.is_some() {
                NodeRunStatus::RolledBack
            } else {
                NodeRunStatus::Failed
            };
            let err = match failure {
                NodeExecutionFailure::Contract(contract_err) => EngineError::Contract(contract_err),
                NodeExecutionFailure::Execution(msg) => EngineError::Execution(msg),
            };
            self.record_node_failure(
                run_id,
                scheduler,
                node_id,
                iteration,
                status,
                &err,
                result.log_asset,
            )
            .await;
            return Some(err);
        }

        self.emit_outputs(run_id, node_id, &result.outputs).await;

        let final_status = if result.rolled_back_to_ref.is_some() {
            NodeRunStatus::RolledBack
        } else {
            NodeRunStatus::Succeeded
        };

        self.event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                status: final_status,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
                invocation_id: None,
            })
            .await;

        scheduler.record_standard_completion(topology, node_id, iteration, result);
        None
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_node_failure(
        &self,
        run_id: &RunId,
        scheduler: &mut SchedulerState,
        node_id: &NodeId,
        iteration: u32,
        status: NodeRunStatus,
        error: &EngineError,
        log_asset: Option<flow_contracts::AssetHandle>,
    ) {
        let err_msg = error.to_string();
        self.event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                status,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: Some(err_msg.clone()),
                invocation_id: None,
            })
            .await;

        if let Some(snap) = scheduler.snapshots.get_mut(node_id) {
            snap.status = status;
            snap.iteration = iteration;
            snap.error = Some(err_msg);
            if log_asset.is_some() {
                snap.log_asset = log_asset;
            }
        }
    }

    async fn complete_loop_break(
        &self,
        run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        step: LoopBreakStep,
    ) -> Result<(), EngineError> {
        let mut rolled_back_to_ref: Option<String> = None;
        let mut rolled_back_snapshot: Option<GitSnapshot> = None;

        if break_reason_requires_rollback(&step.reason) {
            let candidate_nodes = scheduler.loop_rollback_candidates(topology, &step.node_id);
            let worktrees_snapshot = self.lease_tracker.snapshot_for_run(run_id).await;

            for body_node_id in candidate_nodes {
                let already_rolled_back = scheduler
                    .node_runtime
                    .get(&body_node_id)
                    .is_some_and(|rt| rt.rolled_back_at_iter == Some(step.iteration));

                if already_rolled_back {
                    if let Some(rt) = scheduler.node_runtime.get(&body_node_id) {
                        if rolled_back_to_ref.is_none() {
                            rolled_back_to_ref = rt.rolled_back_to_ref.clone();
                        }
                        if rolled_back_snapshot.is_none() {
                            rolled_back_snapshot = rt.last_clean_snapshot.clone();
                        }
                    }
                    continue;
                }

                let prev_snap = scheduler
                    .node_runtime
                    .get(&body_node_id)
                    .and_then(|rt| rt.prev_clean_snapshot.clone());

                if let (Some(wt_path), Some(prev_snap)) =
                    (worktrees_snapshot.get(&body_node_id), prev_snap)
                {
                    self.lease_tracker
                        .rollback(wt_path, &prev_snap.hidden_ref)
                        .await?;

                    scheduler.record_body_node_rollback(
                        topology,
                        &body_node_id,
                        step.iteration,
                        &prev_snap,
                    );

                    self.event_sink
                        .emit(RunEvent::NodeStateChanged {
                            run_id: run_id.clone(),
                            node_id: body_node_id.clone(),
                            status: NodeRunStatus::RolledBack,
                            iteration: step.iteration,
                            timestamp_unix_ms: now_unix_ms(),
                            error: None,
                            invocation_id: None,
                        })
                        .await;

                    if rolled_back_to_ref.is_none() {
                        rolled_back_to_ref = Some(prev_snap.hidden_ref.clone());
                    }
                    if rolled_back_snapshot.is_none() {
                        rolled_back_snapshot = Some(prev_snap);
                    }
                }
            }
        }

        let exit_value = match rolled_back_snapshot {
            Some(clean_snap) => FlowValue::Workspace(clean_snap),
            None => step.feedback_value,
        };
        let reason_json = serde_json::to_value(&step.reason).map_err(|err| {
            EngineError::Execution(format!("failed to serialize BreakReason: {err}"))
        })?;

        let mut outputs = BTreeMap::new();
        outputs.insert(PortId::from(ports::LOOP_EXIT), exit_value);
        outputs.insert(
            PortId::from(ports::LOOP_BREAK_REASON),
            FlowValue::Json(reason_json),
        );
        outputs.insert(PortId::from(ports::LOOP_CONTINUE), FlowValue::Skip);

        self.event_sink
            .emit(RunEvent::LoopBreakTriggered {
                run_id: run_id.clone(),
                node_id: step.node_id.clone(),
                iteration: step.iteration,
                reason: step.reason.clone(),
                rolled_back_to_ref,
            })
            .await;

        self.emit_outputs(run_id, &step.node_id, &outputs).await;

        scheduler.record_loop_exit_completion(
            topology,
            &step.node_id,
            step.iteration,
            step.quota_status,
            step.reason,
            outputs,
        );

        self.event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: run_id.clone(),
                node_id: step.node_id,
                status: NodeRunStatus::Succeeded,
                iteration: step.iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
                invocation_id: None,
            })
            .await;

        Ok(())
    }

    async fn emit_outputs(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        outputs: &BTreeMap<PortId, FlowValue>,
    ) {
        for (port_id, value) in outputs {
            self.event_sink
                .emit(RunEvent::NodeOutputProduced {
                    run_id: run_id.clone(),
                    node_id: node_id.clone(),
                    port_id: port_id.clone(),
                    value: value.clone(),
                })
                .await;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepExecutionKind {
    Standard,
    LoopEntry,
}

struct ExecutorSpawnParams {
    executor: Arc<dyn NodeExecutor>,
    req: NodeExecutionRequest,
    step_kind: StepExecutionKind,
    branches: Arc<BranchGate>,
    queue_waits: Arc<QueueWaits>,
    event_sink: Arc<dyn RunEventSink>,
}

enum ExecutorTaskOutcome {
    Completed(Box<NodeExecutionResult>),
    Cancelled { iteration: u32 },
    Failed { iteration: u32, error: EngineError },
}

struct ExecutorTaskResult {
    node_id: NodeId,
    step_kind: StepExecutionKind,
    iteration: u32,
    outcome: ExecutorTaskOutcome,
    /// The node's branch place, given back once its end is recorded, so the next node is not
    /// shown `Running` before this one is shown done.
    branch: Option<BranchSlot>,
}

/// Runs a node's task, first holding it at its breakpoint. The hold takes no concurrency
/// permit; a node skipped by hand completes with the person's output without running.
async fn run_held_executor_task(
    mut params: ExecutorSpawnParams,
    hold: Option<RunHold>,
) -> ExecutorTaskResult {
    if let Some(hold) = hold
        && let Some(output) = hold_at_breakpoint(&hold, &mut params.req).await
    {
        let workspace = params.req.workspace_inputs.first().map(|(_, snap)| snap);
        let outputs = manual_outputs(&params.req.node, &output, workspace);
        return ExecutorTaskResult {
            node_id: params.req.node.id.clone(),
            step_kind: params.step_kind,
            iteration: params.req.iteration,
            outcome: ExecutorTaskOutcome::Completed(Box::new(NodeExecutionResult {
                outputs,
                ..NodeExecutionResult::default()
            })),
            branch: None,
        };
    }
    run_executor_task(params).await
}

/// Holds the node of `req` when the run's breakpoints say so and waits for a decision. Edits
/// for a run go into `req`; returns the manual output when the node is skipped. A cancelled
/// hold returns `None`, and the task then stops as cancelled.
async fn hold_at_breakpoint(hold: &RunHold, req: &mut NodeExecutionRequest) -> Option<FlowValue> {
    let now = || i64::try_from(now_unix_ms()).unwrap_or(i64::MAX);
    let held = {
        let mut state = hold.state.lock().await;
        let target = state.plan.hold_target(&req.node)?;
        let merges = req.workspace_inputs.len() > 1;
        let scratch = req.workspace.run_scratch_dir(&req.run_id, &req.node.id);
        state.plan.held_state(
            target,
            &req.node,
            &req.inputs,
            scratch.as_deref(),
            req.iteration,
            merges,
            now(),
        )
    };
    let started = clock_now();
    let mut refusal: Option<String> = None;
    let output = loop {
        let decision = tokio::select! {
            biased;
            () = req.cancel.cancelled() => break None,
            decision = hold.handler.breakpoint_hit(&held, refusal.as_deref()) => decision,
        };
        let mut state = hold.state.lock().await;
        match state
            .plan
            .resolve(&held, decision.action, decision.by, now())
        {
            Err(message) => refusal = Some(message),
            Ok(BreakpointResolution::Skip { output, audit }) => {
                state.audits.insert(req.node.id.clone(), audit);
                break Some(output);
            }
            Ok(BreakpointResolution::Run {
                brief,
                named_values,
                audit,
            }) => {
                apply_run_edits(
                    &mut req.node,
                    &mut req.inputs,
                    brief.as_ref(),
                    named_values.as_ref(),
                );
                if let Some(audit) = audit {
                    state.audits.insert(req.node.id.clone(), audit);
                }
                break None;
            }
        }
    };
    hold.state
        .lock()
        .await
        .held
        .insert(req.node.id.clone(), (started, clock_now()));
    output
}

async fn run_executor_task(params: ExecutorSpawnParams) -> ExecutorTaskResult {
    let node_id = params.req.node.id.clone();
    let run_id = params.req.run_id.clone();
    let iteration = params.req.iteration;
    let step_kind = params.step_kind;

    let asked = clock_now();
    let branch = tokio::select! {
        biased;
        () = params.req.cancel.cancelled() => {
            params
                .event_sink
                .emit(RunEvent::NodeStateChanged {
                    run_id,
                    node_id: node_id.clone(),
                    status: NodeRunStatus::Cancelled,
                    iteration,
                    timestamp_unix_ms: now_unix_ms(),
                    error: None,
                    invocation_id: None,
                })
                .await;
            return ExecutorTaskResult {
                node_id,
                step_kind,
                iteration,
                outcome: ExecutorTaskOutcome::Cancelled { iteration },
                branch: None,
            };
        }
        slot = params.branches.enter() => slot,
    };
    params.queue_waits.record(&node_id, asked, clock_now());

    params
        .event_sink
        .emit(RunEvent::NodeStateChanged {
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            status: NodeRunStatus::Running,
            iteration,
            timestamp_unix_ms: now_unix_ms(),
            error: None,
            invocation_id: None,
        })
        .await;

    let branch = Some(branch);
    match params.executor.execute(params.req).await {
        Ok(result) => ExecutorTaskResult {
            node_id,
            step_kind,
            iteration,
            outcome: ExecutorTaskOutcome::Completed(Box::new(result)),
            branch,
        },
        Err(ContractError::Cancelled) => {
            params
                .event_sink
                .emit(RunEvent::NodeStateChanged {
                    run_id,
                    node_id: node_id.clone(),
                    status: NodeRunStatus::Cancelled,
                    iteration,
                    timestamp_unix_ms: now_unix_ms(),
                    error: None,
                    invocation_id: None,
                })
                .await;
            ExecutorTaskResult {
                node_id,
                step_kind,
                iteration,
                outcome: ExecutorTaskOutcome::Cancelled { iteration },
                branch,
            }
        }
        Err(err) => ExecutorTaskResult {
            node_id,
            step_kind,
            iteration,
            outcome: ExecutorTaskOutcome::Failed {
                iteration,
                error: EngineError::Contract(err),
            },
            branch,
        },
    }
}

// ---------------------------------------------------------------------------
// Pure static topology & scheduling state machine (functional core)
// ---------------------------------------------------------------------------

struct ScheduledExecuteStep {
    node_id: NodeId,
    step_kind: StepExecutionKind,
    iteration: u32,
    inputs: BTreeMap<PortId, FlowValue>,
    workspace_inputs: Vec<(NodeId, GitSnapshot)>,
    prev_clean_snapshot: Option<GitSnapshot>,
}

struct LoopBreakStep {
    node_id: NodeId,
    iteration: u32,
    quota_status: QuotaStatus,
    reason: BreakReason,
    feedback_value: FlowValue,
}

enum ScheduledStep {
    Skipped {
        node_id: NodeId,
        iteration: u32,
        outputs: BTreeMap<PortId, FlowValue>,
    },
    LoopContinued {
        node_id: NodeId,
        completed_iteration: u32,
        outputs: BTreeMap<PortId, FlowValue>,
    },
    LoopBreak(Box<LoopBreakStep>),
    Execute(Box<ScheduledExecuteStep>),
}

struct GraphTopology {
    nodes: BTreeMap<NodeId, FlowNode>,
    forward_in_edges: BTreeMap<NodeId, Vec<FlowEdge>>,
    forward_out_edges: BTreeMap<NodeId, Vec<FlowEdge>>,
    loopback_in_edges: BTreeMap<NodeId, Vec<FlowEdge>>,
    loopback_out_edges: BTreeMap<NodeId, Vec<FlowEdge>>,
    loop_policies: BTreeMap<NodeId, LoopPolicy>,
    /// For each loop controller node, the set of nodes reachable from its `continue` port via `Forward` edges.
    loop_body_nodes: BTreeMap<NodeId, BTreeSet<NodeId>>,
    all_edge_ids: Vec<String>,
    /// The values the session was given (`given.<name>`), read by every condition of the run.
    given: BTreeMap<String, String>,
}

impl GraphTopology {
    fn from_graph(graph: &FlowGraph) -> Self {
        let mut nodes = BTreeMap::new();
        let mut forward_in_edges: BTreeMap<NodeId, Vec<FlowEdge>> = BTreeMap::new();
        let mut forward_out_edges: BTreeMap<NodeId, Vec<FlowEdge>> = BTreeMap::new();
        let mut loopback_in_edges: BTreeMap<NodeId, Vec<FlowEdge>> = BTreeMap::new();
        let mut loopback_out_edges: BTreeMap<NodeId, Vec<FlowEdge>> = BTreeMap::new();
        let mut all_edge_ids = Vec::with_capacity(graph.edges.len());

        let mut visual_only_ids = BTreeSet::new();
        for node in &graph.nodes {
            if is_visual_only_kind(&node.kind) {
                visual_only_ids.insert(node.id.clone());
                continue;
            }
            nodes.insert(node.id.clone(), node.clone());
            forward_in_edges.entry(node.id.clone()).or_default();
            forward_out_edges.entry(node.id.clone()).or_default();
            loopback_in_edges.entry(node.id.clone()).or_default();
            loopback_out_edges.entry(node.id.clone()).or_default();
        }

        for edge in &graph.edges {
            // A talk line or a handoff to the next round hands nothing on within the run, as the
            // validator's cycle check reads them: no node waits for one (a session hands them on).
            if visual_only_ids.contains(&edge.source_node)
                || visual_only_ids.contains(&edge.target_node)
                || (edge.kind == EdgeKind::Forward && !hands_on_within_round(edge))
            {
                continue;
            }
            all_edge_ids.push(edge.id.clone());
            match edge.kind {
                EdgeKind::Forward => {
                    forward_out_edges
                        .entry(edge.source_node.clone())
                        .or_default()
                        .push(edge.clone());
                    forward_in_edges
                        .entry(edge.target_node.clone())
                        .or_default()
                        .push(edge.clone());
                }
                EdgeKind::LoopBack => {
                    loopback_out_edges
                        .entry(edge.source_node.clone())
                        .or_default()
                        .push(edge.clone());
                    loopback_in_edges
                        .entry(edge.target_node.clone())
                        .or_default()
                        .push(edge.clone());
                }
            }
        }

        let mut loop_policies = BTreeMap::new();
        let mut loop_body_nodes = BTreeMap::new();
        for (node_id, node) in &nodes {
            if let Some(policy) = loop_policy(&node.kind) {
                let body = compute_loop_body_nodes(node_id, &nodes, &forward_out_edges);
                loop_policies.insert(node_id.clone(), policy.clone());
                loop_body_nodes.insert(node_id.clone(), body);
            }
        }

        Self {
            nodes,
            forward_in_edges,
            forward_out_edges,
            loopback_in_edges,
            loopback_out_edges,
            loop_policies,
            loop_body_nodes,
            all_edge_ids,
            given: (graph.ui_meta.as_ref())
                .and_then(|m| m.given.clone())
                .unwrap_or_default(),
        }
    }
}

fn compute_loop_body_nodes(
    loop_id: &NodeId,
    nodes: &BTreeMap<NodeId, FlowNode>,
    forward_out_edges: &BTreeMap<NodeId, Vec<FlowEdge>>,
) -> BTreeSet<NodeId> {
    let mut declared = BTreeSet::new();
    if let Some(member_ids) = nodes
        .get(loop_id)
        .and_then(|n| n.ui_meta.as_ref())
        .and_then(|m| m.loop_member_ids.as_ref())
    {
        for id in member_ids {
            if id != loop_id && nodes.contains_key(id) {
                declared.insert(id.clone());
            }
        }
    }
    for (id, node) in nodes {
        if id != loop_id
            && node
                .ui_meta
                .as_ref()
                .and_then(|m| m.parent_loop_id.as_ref())
                == Some(loop_id)
        {
            declared.insert(id.clone());
        }
    }
    if !declared.is_empty() {
        return declared;
    }

    let mut from_exit = BTreeSet::new();
    let mut exit_queue = VecDeque::new();
    if let Some(edges) = forward_out_edges.get(loop_id) {
        for edge in edges {
            if edge.source_port.as_str() != ports::LOOP_CONTINUE
                && edge.target_node != *loop_id
                && from_exit.insert(edge.target_node.clone())
            {
                exit_queue.push_back(edge.target_node.clone());
            }
        }
    }
    while let Some(current) = exit_queue.pop_front() {
        if let Some(edges) = forward_out_edges.get(&current) {
            for edge in edges {
                if edge.target_node != *loop_id && from_exit.insert(edge.target_node.clone()) {
                    exit_queue.push_back(edge.target_node.clone());
                }
            }
        }
    }

    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    if let Some(edges) = forward_out_edges.get(loop_id) {
        for edge in edges {
            if edge.source_port.as_str() == ports::LOOP_CONTINUE
                && !from_exit.contains(&edge.target_node)
                && visited.insert(edge.target_node.clone())
            {
                queue.push_back(edge.target_node.clone());
            }
        }
    }
    while let Some(current) = queue.pop_front() {
        if let Some(edges) = forward_out_edges.get(&current) {
            for edge in edges {
                if edge.target_node != *loop_id
                    && !from_exit.contains(&edge.target_node)
                    && visited.insert(edge.target_node.clone())
                {
                    queue.push_back(edge.target_node.clone());
                }
            }
        }
    }
    visited
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // one per edge of a run; boxing the value buys nothing
enum EdgeDelivery {
    Pending,
    LoopDormantSkip,
    Ready { value: FlowValue, generation: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopPhase {
    WaitingForEntry,
    RunningBody,
    Exited,
    Skipped,
}

#[derive(Clone, Debug)]
struct LoopRuntimeState {
    phase: LoopPhase,
    current_iteration: u32,
    started_at: Option<Instant>,
    /// Times body nodes waited in line or were held at a breakpoint this loop run; the clock
    /// moves by their union.
    held_intervals: Vec<(Instant, Instant)>,
    loop_tokens: TokenUsage,
    entry_value: FlowValue,
    iteration_worst_quota: QuotaStatus,
    iteration_body_outputs: BTreeMap<PortId, FlowValue>,
    executed_in_current_iter: BTreeSet<NodeId>,
    /// The workspace the body node that finished last in this pass left; cleared when a body
    /// node is rolled back, so a pass that was undone hands nothing on.
    latest_workspace: Option<GitSnapshot>,
    /// What this pass starts from: the latest workspace of an earlier pass (`None` in pass 1).
    carried_workspace: Option<GitSnapshot>,
}

impl Default for LoopRuntimeState {
    fn default() -> Self {
        Self {
            phase: LoopPhase::WaitingForEntry,
            current_iteration: 0,
            started_at: None,
            held_intervals: Vec::new(),
            loop_tokens: TokenUsage::default(),
            entry_value: FlowValue::Json(serde_json::Value::Null),
            iteration_worst_quota: QuotaStatus::Healthy,
            iteration_body_outputs: BTreeMap::new(),
            executed_in_current_iter: BTreeSet::new(),
            latest_workspace: None,
            carried_workspace: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct NodeRuntimeState {
    exec_count: u32,
    prev_clean_snapshot: Option<GitSnapshot>,
    last_clean_snapshot: Option<GitSnapshot>,
    rolled_back_at_iter: Option<u32>,
    rolled_back_to_ref: Option<String>,
}

struct SchedulerState {
    snapshots: BTreeMap<NodeId, NodeExecutionSnapshot>,
    node_runtime: BTreeMap<NodeId, NodeRuntimeState>,
    loop_states: BTreeMap<NodeId, LoopRuntimeState>,
    edge_deliveries: BTreeMap<String, EdgeDelivery>,
    edge_generation_counter: BTreeMap<String, u64>,
    last_consumed_generation: BTreeMap<String, u64>,
    in_flight: BTreeSet<NodeId>,
}

impl SchedulerState {
    fn new(topology: &GraphTopology) -> Self {
        let mut snapshots = BTreeMap::new();
        let mut node_runtime = BTreeMap::new();
        let mut loop_states = BTreeMap::new();

        for node_id in topology.nodes.keys() {
            snapshots.insert(
                node_id.clone(),
                NodeExecutionSnapshot {
                    node_id: node_id.clone(),
                    status: NodeRunStatus::Pending,
                    iteration: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    break_reason: None,
                    outputs: BTreeMap::new(),
                    log_asset: None,
                    error: None,
                    composed_prompt: None,
                },
            );
            node_runtime.insert(node_id.clone(), NodeRuntimeState::default());
        }

        for loop_id in topology.loop_body_nodes.keys() {
            loop_states.insert(loop_id.clone(), LoopRuntimeState::default());
        }

        let mut edge_deliveries = BTreeMap::new();
        let mut edge_generation_counter = BTreeMap::new();
        let mut last_consumed_generation = BTreeMap::new();

        for edge_id in &topology.all_edge_ids {
            edge_deliveries.insert(edge_id.clone(), EdgeDelivery::Pending);
            edge_generation_counter.insert(edge_id.clone(), 0);
            last_consumed_generation.insert(edge_id.clone(), 0);
        }

        Self {
            snapshots,
            node_runtime,
            loop_states,
            edge_deliveries,
            edge_generation_counter,
            last_consumed_generation,
            in_flight: BTreeSet::new(),
        }
    }

    /// Takes over the nodes an earlier run finished: their snapshots and outputs stand and they
    /// are not scheduled again. Nodes inside a loop that had not finished run again with it.
    fn seed_completed(
        &mut self,
        topology: &GraphTopology,
        completed: &BTreeMap<NodeId, NodeExecutionSnapshot>,
    ) {
        let finished = finished_snapshot;
        let done: BTreeSet<&NodeId> = completed
            .iter()
            .filter(|(id, snap)| topology.nodes.contains_key(*id) && finished(snap))
            .map(|(id, _)| id)
            .collect();
        let seeded: Vec<&NodeExecutionSnapshot> = completed
            .iter()
            .filter(|(id, _)| {
                done.contains(id)
                    && topology
                        .loop_body_nodes
                        .iter()
                        .all(|(loop_id, body)| !body.contains(*id) || done.contains(loop_id))
            })
            .map(|(_, snap)| snap)
            .collect();
        for snap in &seeded {
            let id = &snap.node_id;
            self.snapshots.insert(id.clone(), (*snap).clone());
            let rt = self.node_runtime.entry(id.clone()).or_default();
            rt.exec_count = snap.iteration.max(1);
            if let Some(FlowValue::Workspace(ws)) = snap
                .outputs
                .get(&PortId::from(ports::HARNESS_OUT_WORKSPACE))
            {
                rt.last_clean_snapshot = Some(ws.clone());
            }
            let skipped = snap.status == NodeRunStatus::Skipped;
            if let Some(state) = self.loop_states.get_mut(id).filter(|_| !skipped) {
                state.phase = LoopPhase::Exited;
                let port = |p: &str| {
                    snap.outputs
                        .get(&PortId::from(p))
                        .cloned()
                        .unwrap_or(FlowValue::Skip)
                };
                let (exit, reason) = (port(ports::LOOP_EXIT), port(ports::LOOP_BREAK_REASON));
                self.publish_loop_exit_step(topology, id, exit, reason);
            } else {
                if let Some(state) = self.loop_states.get_mut(id) {
                    state.phase = LoopPhase::Skipped;
                }
                self.publish_node_outputs(topology, id, &snap.outputs);
            }
        }
        for snap in seeded {
            self.mark_forward_inputs_consumed(topology, &snap.node_id);
        }
    }

    /// Pure scheduling step planner: advances skip propagation, evaluates end-of-round loop break
    /// rules, and emits all ready node executions without branching on [`flow_contracts::NodeKind`].
    fn plan_ready_steps(
        &mut self,
        topology: &GraphTopology,
        run_tokens: TokenUsage,
        now: Instant,
    ) -> Vec<ScheduledStep> {
        let mut steps = Vec::new();
        let node_ids: Vec<NodeId> = topology.nodes.keys().cloned().collect();

        loop {
            let mut progressed = false;

            for node_id in &node_ids {
                let Some(node) = topology.nodes.get(node_id) else {
                    continue;
                };

                if self.loop_states.contains_key(node_id) {
                    if self.is_loop_ready_for_entry(topology, node_id) {
                        let (inputs, workspace_inputs, all_skipped) =
                            self.collect_forward_inputs(topology, node_id);
                        self.mark_forward_inputs_consumed(topology, node_id);

                        if all_skipped {
                            if let Some(loop_state) = self.loop_states.get_mut(node_id) {
                                loop_state.phase = LoopPhase::Skipped;
                            }
                            steps.push(self.record_skipped_node(topology, node, 0));
                        } else {
                            self.in_flight.insert(node_id.clone());
                            if let Some(snap) = self.snapshots.get_mut(node_id) {
                                snap.status = NodeRunStatus::Running;
                                snap.iteration = 0;
                                snap.error = None;
                            }
                            steps.push(ScheduledStep::Execute(Box::new(ScheduledExecuteStep {
                                node_id: node_id.clone(),
                                step_kind: StepExecutionKind::LoopEntry,
                                iteration: 0,
                                inputs,
                                workspace_inputs,
                                prev_clean_snapshot: None,
                            })));
                        }
                        progressed = true;
                    } else if self.is_loop_ready_for_evaluation(topology, node_id) {
                        let Some(policy) = topology.loop_policies.get(node_id) else {
                            continue;
                        };
                        steps.push(
                            self.evaluate_ready_loop(topology, node_id, policy, run_tokens, now),
                        );
                        progressed = true;
                    }
                } else if self.is_non_loop_node_ready(topology, node_id) {
                    let (inputs, workspace_inputs, all_skipped) =
                        self.collect_forward_inputs(topology, node_id);
                    let workspace_inputs =
                        self.carry_loop_workspace(topology, node_id, workspace_inputs);
                    self.mark_forward_inputs_consumed(topology, node_id);
                    let next_iteration = self.increment_node_iteration(node_id);

                    if all_skipped {
                        steps.push(self.record_skipped_node(topology, node, next_iteration));
                    } else {
                        self.in_flight.insert(node_id.clone());
                        if let Some(snap) = self.snapshots.get_mut(node_id) {
                            snap.status = NodeRunStatus::Running;
                            snap.iteration = next_iteration;
                            snap.error = None;
                        }
                        let prev_clean_snapshot = self
                            .node_runtime
                            .get(node_id)
                            .and_then(|rt| rt.last_clean_snapshot.clone());

                        steps.push(ScheduledStep::Execute(Box::new(ScheduledExecuteStep {
                            node_id: node_id.clone(),
                            step_kind: StepExecutionKind::Standard,
                            iteration: next_iteration,
                            inputs,
                            workspace_inputs,
                            prev_clean_snapshot,
                        })));
                    }
                    progressed = true;
                }
            }

            if !progressed {
                break;
            }
        }

        steps
    }

    fn record_skipped_node(
        &mut self,
        topology: &GraphTopology,
        node: &FlowNode,
        iteration: u32,
    ) -> ScheduledStep {
        let outputs = build_skip_outputs(node);
        if let Some(snap) = self.snapshots.get_mut(&node.id) {
            snap.status = NodeRunStatus::Skipped;
            snap.iteration = iteration;
            snap.outputs = outputs.clone();
        }
        self.publish_node_outputs(topology, &node.id, &outputs);
        ScheduledStep::Skipped {
            node_id: node.id.clone(),
            iteration,
            outputs,
        }
    }

    fn evaluate_ready_loop(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        policy: &LoopPolicy,
        run_tokens: TokenUsage,
        now: Instant,
    ) -> ScheduledStep {
        let feedback_inputs = self.collect_loopback_inputs(topology, node_id);
        let held_back = self.held_back_loopbacks(topology, node_id);
        self.mark_loopback_inputs_consumed(topology, node_id);

        let loop_state = self.loop_states.get(node_id).cloned().unwrap_or_default();

        let mut eval_outputs = loop_state.iteration_body_outputs;
        if let Some(loopback_edges) = topology.loopback_in_edges.get(node_id) {
            for edge in loopback_edges {
                if let Some(src_snap) = self.snapshots.get(&edge.source_node) {
                    for (port_id, val) in &src_snap.outputs {
                        if !val.is_skip() || !eval_outputs.contains_key(port_id) {
                            eval_outputs.insert(port_id.clone(), val.clone());
                        }
                    }
                }
            }
        }
        for (port_id, val) in &feedback_inputs {
            if !val.is_skip() || !eval_outputs.contains_key(port_id) {
                eval_outputs.insert(port_id.clone(), val.clone());
            }
        }

        let elapsed_ms = loop_state.started_at.map_or(0, |started| {
            u64::try_from(now.saturating_duration_since(started).as_millis()).unwrap_or(u64::MAX)
        });
        let ctx = ExecutionContext {
            iteration: loop_state.current_iteration,
            elapsed_ms,
            loop_tokens: loop_state.loop_tokens,
            run_tokens,
            quota: loop_state.iteration_worst_quota,
        };
        let (feedback_value, break_reason) = {
            let checkers = self.collect_checker_feedback(topology, node_id);
            let feedback_value = if checkers.len() >= 2 {
                combine_checker_feedback(&checkers, &loop_state.entry_value)
            } else {
                select_loop_feedback_value(&feedback_inputs, &loop_state.entry_value)
            };
            let break_reason = evaluate_loop_round_break(
                policy,
                &ctx,
                node_id,
                &eval_outputs,
                &feedback_value,
                &checkers,
                &topology.given,
            );
            (feedback_value, break_reason)
        };
        // No conditional loop-back held this round: the loop ends as met and hands on what they
        // would have carried, unless a limit that rolls the round back broke it.
        let (feedback_value, break_reason) = match held_back {
            Some(carried) => {
                let keep = break_reason.as_ref().is_some_and(|r| {
                    break_reason_requires_rollback(r)
                        || matches!(r, BreakReason::DataConditionMet { .. })
                });
                let met = Some(BreakReason::DataConditionMet { predicate_index: 0 });
                let value = select_loop_feedback_value(&carried, &loop_state.entry_value);
                (value, if keep { break_reason } else { met })
            }
            None => (feedback_value, break_reason),
        };

        match break_reason {
            None => {
                let mut outputs = BTreeMap::new();
                outputs.insert(PortId::from(ports::LOOP_CONTINUE), feedback_value);
                outputs.insert(PortId::from(ports::LOOP_EXIT), FlowValue::Skip);
                outputs.insert(PortId::from(ports::LOOP_BREAK_REASON), FlowValue::Skip);

                self.record_loop_continue_completion(
                    topology,
                    node_id,
                    loop_state.current_iteration,
                    ctx.quota,
                    outputs.clone(),
                );
                ScheduledStep::LoopContinued {
                    node_id: node_id.clone(),
                    completed_iteration: loop_state.current_iteration,
                    outputs,
                }
            }
            Some(reason) => {
                if let Some(state) = self.loop_states.get_mut(node_id) {
                    state.phase = LoopPhase::Exited;
                }
                ScheduledStep::LoopBreak(Box::new(LoopBreakStep {
                    node_id: node_id.clone(),
                    iteration: loop_state.current_iteration,
                    quota_status: ctx.quota,
                    reason,
                    feedback_value,
                }))
            }
        }
    }

    fn record_standard_completion(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        iteration: u32,
        result: NodeExecutionResult,
    ) {
        let rolled_back = result.rolled_back_to_ref.is_some();
        let clean_snapshot = if result.checkpoint_ref.is_some() || rolled_back {
            match result
                .outputs
                .get(&PortId::from(ports::HARNESS_OUT_WORKSPACE))
            {
                Some(FlowValue::Workspace(snap)) => Some(snap.clone()),
                Some(
                    FlowValue::Text(_) | FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Skip,
                )
                | None => None,
            }
        } else {
            None
        };

        let runtime = self.node_runtime.entry(node_id.clone()).or_default();
        if rolled_back {
            runtime.rolled_back_at_iter = Some(iteration);
            runtime.rolled_back_to_ref = result.rolled_back_to_ref;
            if let Some(clean_snap) = clean_snapshot {
                runtime.last_clean_snapshot = Some(clean_snap);
            }
        } else if let Some(new_snap) = clean_snapshot {
            runtime.prev_clean_snapshot = runtime.last_clean_snapshot.take();
            runtime.last_clean_snapshot = Some(new_snap);
            runtime.rolled_back_at_iter = None;
            runtime.rolled_back_to_ref = None;
        }

        if let Some(snap) = self.snapshots.get_mut(node_id) {
            snap.status = if rolled_back {
                NodeRunStatus::RolledBack
            } else {
                NodeRunStatus::Succeeded
            };
            snap.iteration = iteration;
            snap.token_usage = snap.token_usage.saturating_add(&result.token_usage);
            snap.quota_status = result.quota_status.clone();
            snap.outputs = result.outputs.clone();
            if result.log_asset.is_some() {
                snap.log_asset = result.log_asset;
            }
            snap.error = None;
        }

        // Update enclosing active LoopControllers that own this body node.
        let workspace_port = PortId::from(ports::HARNESS_OUT_WORKSPACE);
        for (loop_id, body_nodes) in &topology.loop_body_nodes {
            if body_nodes.contains(node_id)
                && let Some(loop_state) = self.loop_states.get_mut(loop_id)
                && loop_state.phase == LoopPhase::RunningBody
            {
                loop_state.loop_tokens = loop_state.loop_tokens.saturating_add(&result.token_usage);
                loop_state.iteration_worst_quota =
                    merge_quota_status(&loop_state.iteration_worst_quota, &result.quota_status);
                loop_state.executed_in_current_iter.insert(node_id.clone());
                if rolled_back {
                    loop_state.latest_workspace = None;
                } else if let Some(FlowValue::Workspace(snap)) = result.outputs.get(&workspace_port)
                {
                    loop_state.latest_workspace = Some(snap.clone());
                }
                for (port_id, val) in &result.outputs {
                    loop_state
                        .iteration_body_outputs
                        .insert(port_id.clone(), val.clone());
                }
            }
        }

        self.publish_node_outputs(topology, node_id, &result.outputs);
    }

    /// Moves the clock of every loop holding `node_id` forward by the part of `held` no other
    /// wait or hold in that loop covered, so time spent in line or a person's time at a
    /// breakpoint does not count toward the loop's timeout, and overlapping spans count once.
    fn pause_loop_clocks(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        held: (Instant, Instant),
    ) {
        for (loop_id, body_nodes) in &topology.loop_body_nodes {
            if body_nodes.contains(node_id)
                && let Some(loop_state) = self.loop_states.get_mut(loop_id)
                && let Some(started) = loop_state.started_at
            {
                let before = union_length(&loop_state.held_intervals);
                loop_state.held_intervals.push(held);
                let added = union_length(&loop_state.held_intervals).saturating_sub(before);
                loop_state.started_at = Some(started.checked_add(added).unwrap_or(started));
            }
        }
    }

    fn record_loop_entry_completion(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        outputs: BTreeMap<PortId, FlowValue>,
        now: Instant,
    ) {
        let entry_value = outputs
            .get(&PortId::from(ports::LOOP_CONTINUE))
            .cloned()
            .unwrap_or(FlowValue::Json(serde_json::Value::Null));

        if let Some(snap) = self.snapshots.get_mut(node_id) {
            snap.status = NodeRunStatus::Running;
            snap.iteration = 0;
            snap.outputs = outputs;
        }

        if let Some(loop_state) = self.loop_states.get_mut(node_id) {
            loop_state.phase = LoopPhase::RunningBody;
            loop_state.current_iteration = 1;
            loop_state.started_at = Some(now);
            loop_state.held_intervals.clear();
            loop_state.loop_tokens = TokenUsage::default();
            loop_state.entry_value = entry_value.clone();
            loop_state.iteration_worst_quota = QuotaStatus::Healthy;
            loop_state.iteration_body_outputs.clear();
            loop_state.executed_in_current_iter.clear();
            loop_state.latest_workspace = None;
            loop_state.carried_workspace = None;
        }

        self.publish_loop_continue_step(topology, node_id, entry_value);
    }

    fn record_loop_continue_completion(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        completed_iteration: u32,
        quota_status: QuotaStatus,
        outputs: BTreeMap<PortId, FlowValue>,
    ) {
        let continue_value = outputs
            .get(&PortId::from(ports::LOOP_CONTINUE))
            .cloned()
            .unwrap_or(FlowValue::Skip);

        if let Some(snap) = self.snapshots.get_mut(node_id) {
            snap.iteration = completed_iteration;
            snap.quota_status = quota_status;
            snap.outputs = outputs;
        }

        if let Some(state) = self.loop_states.get_mut(node_id) {
            state.current_iteration = completed_iteration.saturating_add(1);
            state.iteration_worst_quota = QuotaStatus::Healthy;
            state.iteration_body_outputs.clear();
            state.executed_in_current_iter.clear();
            // A pass that left no workspace keeps handing on the one before it.
            if let Some(latest) = state.latest_workspace.take() {
                state.carried_workspace = Some(latest);
            }
        }

        self.reset_loop_body_for_next_iteration(topology, node_id);
        self.publish_loop_continue_step(topology, node_id, continue_value);
    }

    fn loop_rollback_candidates(&self, topology: &GraphTopology, node_id: &NodeId) -> Vec<NodeId> {
        let Some(loop_state) = self.loop_states.get(node_id) else {
            return Vec::new();
        };

        // Prioritize LoopBack source nodes first, then any remaining body nodes.
        let mut candidate_nodes: Vec<NodeId> = Vec::new();
        if let Some(loopback_edges) = topology.loopback_in_edges.get(node_id) {
            for edge in loopback_edges {
                if !candidate_nodes.contains(&edge.source_node) {
                    candidate_nodes.push(edge.source_node.clone());
                }
            }
        }
        if let Some(body_nodes) = topology.loop_body_nodes.get(node_id) {
            for body_node_id in body_nodes {
                if !candidate_nodes.contains(body_node_id) {
                    candidate_nodes.push(body_node_id.clone());
                }
            }
        }

        candidate_nodes
            .into_iter()
            .filter(|body_node_id| loop_state.executed_in_current_iter.contains(body_node_id))
            .collect()
    }

    fn record_body_node_rollback(
        &mut self,
        topology: &GraphTopology,
        body_node_id: &NodeId,
        current_iteration: u32,
        prev_snap: &GitSnapshot,
    ) {
        for (loop_id, body_nodes) in &topology.loop_body_nodes {
            if body_nodes.contains(body_node_id)
                && let Some(loop_state) = self.loop_states.get_mut(loop_id)
            {
                loop_state.latest_workspace = None;
            }
        }
        if let Some(rt) = self.node_runtime.get_mut(body_node_id) {
            rt.last_clean_snapshot = Some(prev_snap.clone());
            rt.rolled_back_at_iter = Some(current_iteration);
            rt.rolled_back_to_ref = Some(prev_snap.hidden_ref.clone());
        }

        if let Some(body_snap) = self.snapshots.get_mut(body_node_id) {
            body_snap.status = NodeRunStatus::RolledBack;
            body_snap.outputs.insert(
                PortId::from(ports::HARNESS_OUT_WORKSPACE),
                FlowValue::Workspace(prev_snap.clone()),
            );
        }
    }

    fn record_loop_exit_completion(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        current_iteration: u32,
        quota_status: QuotaStatus,
        reason: BreakReason,
        outputs: BTreeMap<PortId, FlowValue>,
    ) {
        let exit_value = outputs
            .get(&PortId::from(ports::LOOP_EXIT))
            .cloned()
            .unwrap_or(FlowValue::Skip);
        let break_reason_value = outputs
            .get(&PortId::from(ports::LOOP_BREAK_REASON))
            .cloned()
            .unwrap_or(FlowValue::Skip);

        if let Some(state) = self.loop_states.get_mut(node_id) {
            state.phase = LoopPhase::Exited;
        }

        if let Some(snap) = self.snapshots.get_mut(node_id) {
            snap.status = NodeRunStatus::Succeeded;
            snap.iteration = current_iteration;
            snap.quota_status = quota_status;
            snap.break_reason = Some(reason);
            snap.outputs = outputs;
        }

        self.publish_loop_exit_step(topology, node_id, exit_value, break_reason_value);
    }

    /// From the second pass on, a body node that takes no workspace from inside its loop starts
    /// from the workspace the loop's earlier pass ended with, not from the loop's first base:
    /// in `A -> B -> loop`, pass 2 of `A` builds on what `B` left in pass 1. The innermost loop
    /// holding such a workspace wins.
    fn carry_loop_workspace(
        &self,
        topology: &GraphTopology,
        node_id: &NodeId,
        workspace_inputs: Vec<(NodeId, GitSnapshot)>,
    ) -> Vec<(NodeId, GitSnapshot)> {
        let carried = (topology.loop_body_nodes.iter())
            .filter(|(_, body)| {
                body.contains(node_id)
                    && !workspace_inputs.iter().any(|(src, _)| body.contains(src))
            })
            .filter_map(|(loop_id, body)| {
                let state = self.loop_states.get(loop_id)?;
                let snap = state.carried_workspace.as_ref()?;
                (state.phase == LoopPhase::RunningBody).then_some((body.len(), loop_id, snap))
            })
            .min_by_key(|(body_len, _, _)| *body_len);
        match carried {
            Some((_, loop_id, snap)) => vec![(loop_id.clone(), snap.clone())],
            None => workspace_inputs,
        }
    }

    fn increment_node_iteration(&mut self, node_id: &NodeId) -> u32 {
        let rt = self.node_runtime.entry(node_id.clone()).or_default();
        rt.exec_count = rt.exec_count.saturating_add(1);
        rt.exec_count
    }

    fn has_fresh_forward_inputs(&self, in_edges: &[FlowEdge]) -> bool {
        let mut has_fresh_input = false;
        for edge in in_edges {
            match self.edge_deliveries.get(&edge.id) {
                Some(EdgeDelivery::Ready { generation, .. }) => {
                    let consumed = self
                        .last_consumed_generation
                        .get(&edge.id)
                        .copied()
                        .unwrap_or(0);
                    if *generation > consumed {
                        has_fresh_input = true;
                    }
                }
                Some(EdgeDelivery::Pending | EdgeDelivery::LoopDormantSkip) | None => {
                    return false;
                }
            }
        }
        has_fresh_input
    }

    fn is_non_loop_node_ready(&self, topology: &GraphTopology, node_id: &NodeId) -> bool {
        if self.in_flight.contains(node_id) {
            return false;
        }
        let in_edges = topology
            .forward_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);

        if in_edges.is_empty() {
            return self
                .node_runtime
                .get(node_id)
                .is_none_or(|rt| rt.exec_count == 0);
        }
        self.has_fresh_forward_inputs(in_edges)
    }

    fn is_loop_ready_for_entry(&self, topology: &GraphTopology, node_id: &NodeId) -> bool {
        if self.in_flight.contains(node_id) {
            return false;
        }
        if self
            .loop_states
            .get(node_id)
            .is_none_or(|state| state.phase != LoopPhase::WaitingForEntry)
        {
            return false;
        }
        let in_edges = topology
            .forward_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);

        in_edges.is_empty() || self.has_fresh_forward_inputs(in_edges)
    }

    fn is_loop_ready_for_evaluation(&self, topology: &GraphTopology, node_id: &NodeId) -> bool {
        if self.in_flight.contains(node_id) {
            return false;
        }
        let Some(state) = self.loop_states.get(node_id) else {
            return false;
        };
        if state.phase != LoopPhase::RunningBody {
            return false;
        }

        if let Some(body_nodes) = topology.loop_body_nodes.get(node_id)
            && body_nodes.iter().any(|b| {
                self.in_flight.contains(b)
                    || if let Some(nested) = self.loop_states.get(b) {
                        nested.phase == LoopPhase::RunningBody
                            || self.is_loop_ready_for_entry(topology, b)
                    } else {
                        self.is_non_loop_node_ready(topology, b)
                    }
            })
        {
            return false;
        }

        let loopback_edges = topology
            .loopback_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);

        if loopback_edges.is_empty() {
            return true;
        }

        for edge in loopback_edges {
            match self.edge_deliveries.get(&edge.id) {
                Some(EdgeDelivery::Ready { generation, .. }) => {
                    let consumed = self
                        .last_consumed_generation
                        .get(&edge.id)
                        .copied()
                        .unwrap_or(0);
                    if *generation <= consumed {
                        return false;
                    }
                }
                Some(EdgeDelivery::Pending | EdgeDelivery::LoopDormantSkip) | None => {
                    return false;
                }
            }
        }

        true
    }

    fn collect_forward_inputs(
        &self,
        topology: &GraphTopology,
        node_id: &NodeId,
    ) -> (
        BTreeMap<PortId, FlowValue>,
        Vec<(NodeId, GitSnapshot)>,
        bool,
    ) {
        let mut inputs = BTreeMap::new();
        let mut direct_workspaces = Vec::new();
        let mut feedback_workspaces = Vec::new();
        let in_edges = topology
            .forward_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);

        if in_edges.is_empty() {
            return (inputs, Vec::new(), false);
        }

        // Several connections may feed one port: a delivered value always wins over a Skip,
        // whatever their order. Between two values the workspace port keeps the first, any
        // other port the last.
        let mut all_skipped = true;
        for edge in in_edges {
            if let Some(EdgeDelivery::Ready { value, .. }) = self.edge_deliveries.get(&edge.id) {
                let held = inputs.get(&edge.target_port);
                let first_value = held.is_none_or(FlowValue::is_skip);
                if value.is_skip() {
                    if held.is_none() {
                        inputs.insert(edge.target_port.clone(), value.clone());
                    }
                    continue;
                }
                all_skipped = false;
                if let FlowValue::Workspace(snap) = value {
                    if edge.target_port.as_str() == ports::HARNESS_IN_WORKSPACE {
                        direct_workspaces.push((edge.source_node.clone(), snap.clone()));
                        if first_value {
                            inputs.insert(edge.target_port.clone(), value.clone());
                        }
                        continue;
                    }
                    if edge.target_port.as_str() == ports::HARNESS_IN_FEEDBACK {
                        feedback_workspaces.push((edge.source_node.clone(), snap.clone()));
                    }
                }
                inputs.insert(edge.target_port.clone(), value.clone());
            }
        }

        let workspace_inputs = if !direct_workspaces.is_empty() {
            direct_workspaces
        } else {
            feedback_workspaces
        };
        (inputs, workspace_inputs, all_skipped)
    }

    fn collect_loopback_inputs(
        &self,
        topology: &GraphTopology,
        node_id: &NodeId,
    ) -> BTreeMap<PortId, FlowValue> {
        let mut inputs = BTreeMap::new();
        let loopback_edges = topology
            .loopback_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);

        for edge in loopback_edges {
            if let Some(EdgeDelivery::Ready { value, .. }) = self.edge_deliveries.get(&edge.id) {
                inputs.insert(edge.target_port.clone(), value.clone());
            }
        }
        inputs
    }

    /// What a loop's loop-backs would have carried, by target port, when at least one of them
    /// asks a condition and every one delivered nothing this round.
    fn held_back_loopbacks(
        &self,
        topology: &GraphTopology,
        loop_id: &NodeId,
    ) -> Option<BTreeMap<PortId, FlowValue>> {
        let edges = (topology.loopback_in_edges.get(loop_id)).map_or(&[][..], Vec::as_slice);
        let asks = (edges.iter()).any(|e| e.when.as_deref().is_some_and(|w| !w.trim().is_empty()));
        let none_delivered = edges.iter().all(|e| match self.edge_deliveries.get(&e.id) {
            Some(EdgeDelivery::Ready { value, .. }) => value.is_skip(),
            Some(EdgeDelivery::Pending | EdgeDelivery::LoopDormantSkip) | None => false,
        });
        (asks && none_delivered).then(|| {
            (edges.iter())
                .filter_map(|e| {
                    let value = self
                        .snapshots
                        .get(&e.source_node)?
                        .outputs
                        .get(&e.source_port)?;
                    (!value.is_skip()).then(|| (e.target_port.clone(), value.clone()))
                })
                .collect()
        })
    }

    fn collect_checker_feedback<'a>(
        &'a self,
        topology: &'a GraphTopology,
        node_id: &NodeId,
    ) -> Vec<CheckerFeedback<'a>> {
        let loopback_edges = topology
            .loopback_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);
        let mut checkers: Vec<CheckerFeedback<'a>> = Vec::new();
        for edge in loopback_edges {
            if !is_checker_loopback_port(&edge.source_port) {
                continue;
            }
            let Some(EdgeDelivery::Ready { value, .. }) = self.edge_deliveries.get(&edge.id) else {
                continue;
            };
            match value {
                FlowValue::Text(_) | FlowValue::Json(_) => {}
                FlowValue::Workspace(_) | FlowValue::Asset(_) | FlowValue::Skip => continue,
            }
            let Some(src_snap) = self.snapshots.get(&edge.source_node) else {
                continue;
            };
            if let Some(existing) = checkers.iter_mut().find(|c| c.node_id == &edge.source_node) {
                existing
                    .delivered
                    .insert(edge.target_port.clone(), value.clone());
            } else {
                let label = topology
                    .nodes
                    .get(&edge.source_node)
                    .map(|n| n.label.trim())
                    .filter(|l| !l.is_empty())
                    .unwrap_or_else(|| edge.source_node.as_str());
                let mut delivered = BTreeMap::new();
                delivered.insert(edge.target_port.clone(), value.clone());
                checkers.push(CheckerFeedback {
                    node_id: &edge.source_node,
                    label,
                    outputs: &src_snap.outputs,
                    delivered,
                });
            }
        }
        checkers
    }

    fn mark_forward_inputs_consumed(&mut self, topology: &GraphTopology, node_id: &NodeId) {
        if let Some(in_edges) = topology.forward_in_edges.get(node_id) {
            for edge in in_edges {
                if let Some(EdgeDelivery::Ready { generation, .. }) =
                    self.edge_deliveries.get(&edge.id)
                {
                    self.last_consumed_generation
                        .insert(edge.id.clone(), *generation);
                }
            }
        }
    }

    fn mark_loopback_inputs_consumed(&mut self, topology: &GraphTopology, node_id: &NodeId) {
        if let Some(loopback_edges) = topology.loopback_in_edges.get(node_id) {
            for edge in loopback_edges {
                if let Some(EdgeDelivery::Ready { generation, .. }) =
                    self.edge_deliveries.get(&edge.id)
                {
                    self.last_consumed_generation
                        .insert(edge.id.clone(), *generation);
                }
            }
        }
    }

    fn publish_edge_ready(&mut self, edge_id: &str, value: FlowValue) {
        let next_gen = self
            .edge_generation_counter
            .get(edge_id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        self.edge_generation_counter
            .insert(edge_id.to_owned(), next_gen);
        self.edge_deliveries.insert(
            edge_id.to_owned(),
            EdgeDelivery::Ready {
                value,
                generation: next_gen,
            },
        );
    }

    fn publish_node_outputs(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        outputs: &BTreeMap<PortId, FlowValue>,
    ) {
        let iteration = self.snapshots.get(node_id).map_or(0, |s| s.iteration);
        let given = &topology.given;
        if let Some(fwd_edges) = topology.forward_out_edges.get(node_id) {
            self.publish_edge_group(fwd_edges, node_id, iteration, outputs, given);
        }
        if let Some(back_edges) = topology.loopback_out_edges.get(node_id) {
            self.publish_edge_group(back_edges, node_id, iteration, outputs, given);
        }
    }

    fn publish_edge_group(
        &mut self,
        edges: &[FlowEdge],
        node_id: &NodeId,
        iteration: u32,
        outputs: &BTreeMap<PortId, FlowValue>,
        given: &BTreeMap<String, String>,
    ) {
        let mut any_conditional_matched = false;
        let mut matched_flags = Vec::with_capacity(edges.len());

        for edge in edges {
            let port_val = outputs.get(&edge.source_port).unwrap_or(&FlowValue::Skip);
            let when_expr = edge
                .when
                .as_deref()
                .map(str::trim)
                .filter(|w| !w.is_empty());
            let matched = if port_val.is_skip() {
                false
            } else if let Some(expr_raw) = when_expr {
                let eval_ctx = with_given(
                    crate::expr::build_eval_context(
                        port_val,
                        Some(outputs),
                        None,
                        iteration,
                        Some(node_id),
                    ),
                    given,
                );
                let ok = crate::expr::eval_when(expr_raw, &eval_ctx).unwrap_or(false);
                if ok {
                    any_conditional_matched = true;
                }
                ok
            } else {
                false
            };
            matched_flags.push(matched);
        }
        // A branch pair on the answer's approval takes its false branch when the answer cannot
        // be read, rather than handing a skip down both. An edge whose port holds nothing asks
        // nothing, so a pair missing one port never fires.
        let whens: Vec<Option<&str>> = (edges.iter())
            .map(|e| {
                let port = outputs.get(&e.source_port).filter(|v| !v.is_skip());
                port.and(e.when.as_deref())
            })
            .collect();
        let any_default = edges.iter().any(|e| e.is_default == Some(true));
        let unread =
            crate::expr::unread_approval_branches(&whens, any_conditional_matched, any_default);
        for (flag, take) in matched_flags.iter_mut().zip(unread) {
            *flag |= take;
        }

        for (edge, matched) in edges.iter().zip(matched_flags) {
            let has_when = edge.when.as_deref().is_some_and(|w| !w.trim().is_empty());
            let is_default = edge.is_default == Some(true);
            let port_val = outputs
                .get(&edge.source_port)
                .cloned()
                .unwrap_or(FlowValue::Skip);

            let deliver = if (!has_when && !is_default)
                || (has_when && matched)
                || (is_default && !any_conditional_matched)
            {
                port_val
            } else {
                FlowValue::Skip
            };
            self.publish_edge_ready(&edge.id, deliver);
        }
    }

    fn publish_loop_continue_step(
        &mut self,
        topology: &GraphTopology,
        loop_id: &NodeId,
        continue_value: FlowValue,
    ) {
        if let Some(fwd_edges) = topology.forward_out_edges.get(loop_id) {
            for edge in fwd_edges {
                if edge.source_port.as_str() == ports::LOOP_CONTINUE {
                    self.publish_edge_ready(&edge.id, continue_value.clone());
                } else {
                    self.edge_deliveries
                        .insert(edge.id.clone(), EdgeDelivery::LoopDormantSkip);
                }
            }
        }
    }

    fn publish_loop_exit_step(
        &mut self,
        topology: &GraphTopology,
        loop_id: &NodeId,
        exit_value: FlowValue,
        break_reason_value: FlowValue,
    ) {
        if let Some(fwd_edges) = topology.forward_out_edges.get(loop_id) {
            for edge in fwd_edges {
                if edge.source_port.as_str() == ports::LOOP_CONTINUE {
                    // Keep loop-continue dormant so loop body does not re-execute after break.
                    self.edge_deliveries
                        .insert(edge.id.clone(), EdgeDelivery::LoopDormantSkip);
                } else if edge.source_port.as_str() == ports::LOOP_BREAK_REASON {
                    self.publish_edge_ready(&edge.id, break_reason_value.clone());
                } else {
                    self.publish_edge_ready(&edge.id, exit_value.clone());
                }
            }
        }
    }

    fn reset_loop_body_for_next_iteration(&mut self, topology: &GraphTopology, loop_id: &NodeId) {
        let Some(body_nodes) = topology.loop_body_nodes.get(loop_id) else {
            return;
        };

        for body_node_id in body_nodes {
            // Reset any nested loop controller inside this loop body.
            if let Some(nested_state) = self.loop_states.get_mut(body_node_id) {
                *nested_state = LoopRuntimeState::default();
            }

            // Reset internal forward edges sourced inside the loop body so join nodes
            // wait for all fresh outputs from the new iteration rather than reading stale
            // values from the previous iteration.
            if let Some(fwd_edges) = topology.forward_out_edges.get(body_node_id) {
                for edge in fwd_edges {
                    self.edge_deliveries
                        .insert(edge.id.clone(), EdgeDelivery::Pending);
                }
            }

            if let Some(back_edges) = topology.loopback_out_edges.get(body_node_id) {
                for edge in back_edges {
                    self.edge_deliveries
                        .insert(edge.id.clone(), EdgeDelivery::Pending);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pure helper functions
// ---------------------------------------------------------------------------

/// Pure computation of the terminal published branches for a succeeded Git run: selects the last
/// snapshot of every agent/harness node, code node that writes into its folder (whatever it
/// outputs: its checkpoint holds the work it was handed, so the work of an asset worker before
/// it travels on) and flow step (the head of its child session's branch) whose `workspace`
/// output no other executed node consumes,
/// naming the branch `prometheon/run-<first8>` when there is one such node and
/// `prometheon/run-<first8>/<node_id>` when there are several.
#[must_use]
pub fn compute_result_branches(
    run_id: &RunId,
    graph: &FlowGraph,
    nodes: &BTreeMap<NodeId, NodeExecutionSnapshot>,
) -> Vec<RunResultBranch> {
    let heads = (unconsumed_workspaces(graph, nodes).into_iter())
        .filter(|(_, snap)| !snap.commit_sha.trim().is_empty())
        .map(|(node_id, snap)| (node_id.clone(), snap.commit_sha.clone()));
    name_result_branches(run_id, None, heads.collect())
}

/// [`compute_result_branches`] in each of the run's other folders: the head each such node left
/// there (its snapshot's `folder_heads`) when it moved from the folder's base, on
/// `prometheon/run-<first8>/<folder slug>` in that folder's repository (`-<folder slug>` in the
/// workspace's own), with `/<node_id>` after it when several nodes left one there.
#[must_use]
pub fn compute_folder_result_branches(
    run_id: &RunId,
    graph: &FlowGraph,
    nodes: &BTreeMap<NodeId, NodeExecutionSnapshot>,
    folders: &[RunFolder],
) -> Vec<RunResultBranch> {
    let last = unconsumed_workspaces(graph, nodes);
    let in_folder = |folder: &RunFolder| {
        let heads = (last.iter()).filter_map(|(node_id, snap)| {
            let head = snap.folder_heads.as_ref()?.get(&folder.id)?;
            (*head != folder.base).then(|| ((*node_id).clone(), head.clone()))
        });
        name_result_branches(run_id, Some(folder), heads.collect())
    };
    folders.iter().flat_map(in_folder).collect()
}

fn name_result_branches(
    run_id: &RunId,
    folder: Option<&RunFolder>,
    heads: Vec<(NodeId, String)>,
) -> Vec<RunResultBranch> {
    let short_run: String = run_id.as_str().chars().take(8).collect();
    let base = match folder {
        Some(f) if f.in_workspace_repo => format!("prometheon/run-{short_run}-{}", f.slug),
        Some(f) => format!("prometheon/run-{short_run}/{}", f.slug),
        None => format!("prometheon/run-{short_run}"),
    };
    let multi = heads.len() > 1;
    (heads.into_iter())
        .map(|(node_id, commit)| RunResultBranch {
            branch: if multi {
                format!("{base}/{node_id}")
            } else {
                base.clone()
            },
            node_id,
            commit,
            folder_id: folder.map(|f| f.id.clone()),
        })
        .collect()
}

/// The last snapshot of every agent/harness node, code node that writes code and flow step
/// whose `workspace` output no other executed node consumes.
fn unconsumed_workspaces<'a>(
    graph: &FlowGraph,
    nodes: &'a BTreeMap<NodeId, NodeExecutionSnapshot>,
) -> Vec<(&'a NodeId, &'a GitSnapshot)> {
    let agent_node_ids: BTreeSet<&NodeId> = graph
        .nodes
        .iter()
        .filter(|n| {
            matches!(
                n.kind,
                NodeKind::Agent { .. }
                    | NodeKind::Harness { .. }
                    | NodeKind::SubFlow { .. }
                    | NodeKind::Code {
                        writes_code: true,
                        ..
                    }
            )
        })
        .map(|n| &n.id)
        .collect();
    let is_active_target = |target: &NodeId| -> bool {
        nodes
            .get(target)
            .is_some_and(|snap| snap.status != NodeRunStatus::Skipped)
    };

    let mut unconsumed = Vec::new();
    for (node_id, snap) in nodes {
        if !agent_node_ids.contains(node_id) {
            continue;
        }
        if !matches!(
            snap.status,
            NodeRunStatus::Succeeded | NodeRunStatus::RolledBack
        ) {
            continue;
        }
        let Some(FlowValue::Workspace(ws_snap)) = snap
            .outputs
            .get(&PortId::from(ports::HARNESS_OUT_WORKSPACE))
        else {
            continue;
        };

        let consumed_forward = graph.edges.iter().any(|e| {
            hands_on_within_round(e)
                && &e.source_node == node_id
                && e.source_port.as_str() == ports::HARNESS_OUT_WORKSPACE
                && &e.target_node != node_id
                && is_active_target(&e.target_node)
        });
        let consumed_via_loop_exit = graph.edges.iter().any(|e| {
            e.kind == EdgeKind::LoopBack
                && &e.source_node == node_id
                && e.source_port.as_str() == ports::HARNESS_OUT_WORKSPACE
                && graph.edges.iter().any(|exit_edge| {
                    exit_edge.kind == EdgeKind::Forward
                        && exit_edge.source_node == e.target_node
                        && exit_edge.source_port.as_str() == ports::LOOP_EXIT
                        && &exit_edge.target_node != node_id
                        && is_active_target(&exit_edge.target_node)
                })
        });

        if !consumed_forward && !consumed_via_loop_exit {
            unconsumed.push((node_id, ws_snap));
        }
    }
    unconsumed
}

fn build_skip_outputs(node: &FlowNode) -> BTreeMap<PortId, FlowValue> {
    let mut outputs = BTreeMap::new();
    if node.outputs.is_empty() {
        let (_, default_outputs) = default_ports_for_kind(&node.kind);
        for port in default_outputs {
            outputs.insert(port.id, FlowValue::Skip);
        }
    } else {
        for port in &node.outputs {
            outputs.insert(port.id.clone(), FlowValue::Skip);
        }
    }
    outputs
}

fn select_loop_eval_primary(
    eval_outputs: &BTreeMap<PortId, FlowValue>,
    fallback: &FlowValue,
) -> FlowValue {
    if let Some(val) = eval_outputs.get(&PortId::from(ports::HARNESS_OUT_RESULT))
        && matches!(val, FlowValue::Json(_))
    {
        return val.clone();
    }
    if let Some(val) = eval_outputs.get(&PortId::from(ports::LOOP_FEEDBACK))
        && matches!(val, FlowValue::Json(_))
    {
        return val.clone();
    }
    for val in eval_outputs.values() {
        if matches!(val, FlowValue::Json(_)) {
            return val.clone();
        }
    }
    fallback.clone()
}

struct CheckerFeedback<'a> {
    node_id: &'a NodeId,
    label: &'a str,
    outputs: &'a BTreeMap<PortId, FlowValue>,
    delivered: BTreeMap<PortId, FlowValue>,
}

fn checker_eval_outputs(checker: &CheckerFeedback<'_>) -> BTreeMap<PortId, FlowValue> {
    let mut outputs = checker.outputs.clone();
    for (port_id, val) in &checker.delivered {
        if !val.is_skip() || !outputs.contains_key(port_id) {
            outputs.insert(port_id.clone(), val.clone());
        }
    }
    outputs
}

fn evaluate_loop_exit_when(
    expr: &str,
    loop_id: &NodeId,
    iteration: u32,
    eval_outputs: &BTreeMap<PortId, FlowValue>,
    feedback_value: &FlowValue,
    checkers: &[CheckerFeedback<'_>],
    given: &BTreeMap<String, String>,
) -> bool {
    if checkers.len() >= 2 {
        return checkers.iter().all(|checker| {
            let c_outputs = checker_eval_outputs(checker);
            let c_feedback = select_loop_feedback_value(&checker.delivered, &FlowValue::Skip);
            let primary = select_loop_eval_primary(&c_outputs, &c_feedback);
            let eval_ctx = with_given(
                crate::expr::build_eval_context(
                    &primary,
                    Some(&c_outputs),
                    None,
                    iteration,
                    Some(loop_id),
                ),
                given,
            );
            crate::expr::eval_when(expr, &eval_ctx).unwrap_or(false)
        });
    }
    let primary = select_loop_eval_primary(eval_outputs, feedback_value);
    let eval_ctx = with_given(
        crate::expr::build_eval_context(
            &primary,
            Some(eval_outputs),
            None,
            iteration,
            Some(loop_id),
        ),
        given,
    );
    crate::expr::eval_when(expr, &eval_ctx).unwrap_or(false)
}

/// A condition's context with the values the session was given, read as `given.<name>`.
fn with_given(mut ctx: serde_json::Value, given: &BTreeMap<String, String>) -> serde_json::Value {
    if let Some(map) = ctx.as_object_mut() {
        map.insert(
            flow_contracts::GIVEN_ROOT.to_owned(),
            serde_json::json!(given),
        );
    }
    ctx
}

fn evaluate_loop_round_break(
    policy: &LoopPolicy,
    ctx: &ExecutionContext,
    loop_id: &NodeId,
    eval_outputs: &BTreeMap<PortId, FlowValue>,
    feedback_value: &FlowValue,
    checkers: &[CheckerFeedback<'_>],
    given: &BTreeMap<String, String>,
) -> Option<BreakReason> {
    let exit_when = policy
        .exit_when
        .as_deref()
        .map(str::trim)
        .filter(|expr| !expr.is_empty());
    if checkers.len() >= 2 {
        for (predicate_index, predicate) in policy.until_data.iter().enumerate() {
            let single = LoopPolicy {
                until_data: vec![predicate.clone()],
                ..policy.clone()
            };
            let all_match = checkers.iter().all(|checker| {
                let c_outputs = checker_eval_outputs(checker);
                matches!(
                    evaluate_loop_break(&single, ctx, &c_outputs),
                    Some(BreakReason::DataConditionMet { .. })
                )
            });
            if all_match {
                return Some(BreakReason::DataConditionMet { predicate_index });
            }
        }
        if let Some(expr) = exit_when
            && evaluate_loop_exit_when(
                expr,
                loop_id,
                ctx.iteration,
                eval_outputs,
                feedback_value,
                checkers,
                given,
            )
        {
            return Some(BreakReason::DataConditionMet { predicate_index: 0 });
        }
        let without_data = LoopPolicy {
            until_data: Vec::new(),
            ..policy.clone()
        };
        return evaluate_loop_break(&without_data, ctx, eval_outputs);
    }

    let mut break_reason = evaluate_loop_break(policy, ctx, eval_outputs);
    let exit_when_matched = exit_when.is_some_and(|expr| {
        evaluate_loop_exit_when(
            expr,
            loop_id,
            ctx.iteration,
            eval_outputs,
            feedback_value,
            checkers,
            given,
        )
    });
    if exit_when_matched && !matches!(break_reason, Some(BreakReason::DataConditionMet { .. })) {
        break_reason = Some(BreakReason::DataConditionMet { predicate_index: 0 });
    }
    break_reason
}

fn flow_value_feedback_text(value: &FlowValue) -> Option<String> {
    match value {
        FlowValue::Text(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        FlowValue::Json(v) => {
            if let Some(s) = v.as_str() {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            } else if !v.is_null() {
                serde_json::to_string_pretty(v).ok()
            } else {
                None
            }
        }
        FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => None,
    }
}

fn combine_checker_feedback(checkers: &[CheckerFeedback<'_>], fallback: &FlowValue) -> FlowValue {
    let sections: Vec<String> = checkers
        .iter()
        .filter_map(|checker| {
            let val = select_loop_feedback_value(&checker.delivered, &FlowValue::Skip);
            let text = flow_value_feedback_text(&val)?;
            Some(format!("### {}\n{text}", checker.label))
        })
        .collect();
    if sections.is_empty() {
        fallback.clone()
    } else {
        FlowValue::Text(sections.join("\n\n"))
    }
}

fn select_loop_feedback_value(
    feedback_inputs: &BTreeMap<PortId, FlowValue>,
    fallback: &FlowValue,
) -> FlowValue {
    if let Some(val) = feedback_inputs.get(&PortId::from(ports::LOOP_FEEDBACK))
        && !val.is_skip()
    {
        return val.clone();
    }
    for val in feedback_inputs.values() {
        if !val.is_skip() {
            return val.clone();
        }
    }
    fallback.clone()
}

/// The time covered by at least one of `intervals`.
fn union_length(intervals: &[(Instant, Instant)]) -> Duration {
    let mut sorted = intervals.to_vec();
    sorted.sort_unstable();
    let mut total = Duration::ZERO;
    let mut covered: Option<(Instant, Instant)> = None;
    for (start, end) in sorted {
        covered = match covered {
            Some((from, to)) if start <= to => Some((from, to.max(end))),
            Some((from, to)) => {
                total += to.saturating_duration_since(from);
                Some((start, end))
            }
            None => Some((start, end)),
        };
    }
    total
        + covered.map_or(Duration::ZERO, |(from, to)| {
            to.saturating_duration_since(from)
        })
}

const fn break_reason_requires_rollback(reason: &BreakReason) -> bool {
    match reason {
        BreakReason::QuotaTriggered {
            status: QuotaStatus::Exhausted { .. },
        }
        | BreakReason::TimeoutReached => true,
        BreakReason::DataConditionMet { .. }
        | BreakReason::MaxIterationsReached
        | BreakReason::LoopTokenBudgetReached
        | BreakReason::RunTokenBudgetReached
        | BreakReason::QuotaTriggered {
            status: QuotaStatus::Healthy | QuotaStatus::Warning { .. },
        } => false,
    }
}

const fn quota_severity(status: &QuotaStatus) -> u8 {
    match status {
        QuotaStatus::Healthy => 0,
        QuotaStatus::Warning { .. } => 1,
        QuotaStatus::Exhausted { .. } => 2,
    }
}

fn merge_quota_status(current: &QuotaStatus, candidate: &QuotaStatus) -> QuotaStatus {
    if quota_severity(candidate) > quota_severity(current) {
        candidate.clone()
    } else {
        current.clone()
    }
}

/// "Now" for the loop and run clocks, as a `std::time::Instant` read from tokio's clock. Outside
/// a paused test runtime it is the same monotonic clock as `Instant::now()` (and needs no
/// runtime to be called); under `#[tokio::test(start_paused = true)]` it stands still while
/// tasks work, so a test of a loop timeout does not count a busy machine's scheduler delay.
fn clock_now() -> Instant {
    tokio::time::Instant::now().into_std()
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsStr,
        num::NonZeroU32,
        path::{Path, PathBuf},
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use flow_contracts::{
        AssetHandle, AssetKind, Blake3Hash, ContractResult, DataPredicate, EdgeInteraction, FlowId,
        HarnessOutcome, HarnessRequest, LogStream, LoopPolicy, NodeKind, NodePosition, RawLogChunk,
        default_ports_for_kind, traits::ExecutionPermit,
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::{Mutex, Semaphore, mpsc};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // -----------------------------------------------------------------------
    // Deterministic in-memory mock adapters
    // -----------------------------------------------------------------------

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct AcquireCall {
        run_id: RunId,
        node_id: NodeId,
        base_ref: String,
        exclusive_handoff: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct RollbackCall {
        worktree: PathBuf,
        hidden_ref: String,
    }

    struct MockWorktreeDriver {
        root: PathBuf,
        fail_checkpoint_on_ref: Option<String>,
        fail_publish_on_branch: Option<String>,
        checkpoint_overrides: Mutex<BTreeMap<String, (String, String)>>,
        acquires: Mutex<Vec<AcquireCall>>,
        checkpoints: Mutex<Vec<(PathBuf, String)>>,
        rollbacks: Mutex<Vec<RollbackCall>>,
        releases: Mutex<Vec<(RunId, NodeId)>>,
        published_branches: Mutex<Vec<(String, String)>>,
        deleted_branches: Mutex<Vec<(String, String)>>,
        active_leases: Mutex<BTreeSet<(RunId, NodeId)>>,
    }

    impl MockWorktreeDriver {
        fn new(root: PathBuf) -> Self {
            Self {
                root,
                fail_checkpoint_on_ref: None,
                fail_publish_on_branch: None,
                checkpoint_overrides: Mutex::new(BTreeMap::new()),
                acquires: Mutex::new(Vec::new()),
                checkpoints: Mutex::new(Vec::new()),
                rollbacks: Mutex::new(Vec::new()),
                releases: Mutex::new(Vec::new()),
                published_branches: Mutex::new(Vec::new()),
                deleted_branches: Mutex::new(Vec::new()),
                active_leases: Mutex::new(BTreeSet::new()),
            }
        }
    }

    #[async_trait]
    impl WorktreeDriver for MockWorktreeDriver {
        async fn acquire(
            &self,
            run_id: &RunId,
            node_id: &NodeId,
            base: &GitSnapshot,
            dest: &Path,
            exclusive_handoff: bool,
        ) -> ContractResult<PathBuf> {
            let wt_path = dest.to_path_buf();
            tokio::fs::create_dir_all(&wt_path).await?;
            self.acquires.lock().await.push(AcquireCall {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                base_ref: base.hidden_ref.clone(),
                exclusive_handoff,
            });
            self.active_leases
                .lock()
                .await
                .insert((run_id.clone(), node_id.clone()));
            Ok(wt_path)
        }

        async fn checkpoint(
            &self,
            worktree: &Path,
            hidden_ref: &str,
        ) -> ContractResult<GitSnapshot> {
            if self.fail_checkpoint_on_ref.as_deref() == Some(hidden_ref) {
                return Err(ContractError::Git(format!(
                    "simulated checkpoint failure for {hidden_ref}"
                )));
            }
            self.checkpoints
                .lock()
                .await
                .push((worktree.to_path_buf(), hidden_ref.to_owned()));
            let (commit_sha, out_ref) = self
                .checkpoint_overrides
                .lock()
                .await
                .get(hidden_ref)
                .cloned()
                .unwrap_or_else(|| (format!("sha:{hidden_ref}"), hidden_ref.to_owned()));
            Ok(GitSnapshot {
                repo_root: self.root.clone(),
                commit_sha,
                hidden_ref: out_ref,
                diff_asset: None,
                folder_heads: None,
            })
        }

        async fn rollback(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<()> {
            self.rollbacks.lock().await.push(RollbackCall {
                worktree: worktree.to_path_buf(),
                hidden_ref: hidden_ref.to_owned(),
            });
            Ok(())
        }

        async fn release(&self, run_id: &RunId, node_id: &NodeId) -> ContractResult<()> {
            self.releases
                .lock()
                .await
                .push((run_id.clone(), node_id.clone()));
            self.active_leases
                .lock()
                .await
                .remove(&(run_id.clone(), node_id.clone()));
            Ok(())
        }

        async fn prune_expired_leases(&self) -> ContractResult<()> {
            Ok(())
        }

        async fn publish_branch(
            &self,
            _workspace_root: &Path,
            branch_name: &str,
            commit_sha: &str,
        ) -> ContractResult<()> {
            if self.fail_publish_on_branch.as_deref() == Some(branch_name) {
                return Err(ContractError::Git(format!(
                    "failed to publish branch '{branch_name}': already exists"
                )));
            }
            self.published_branches
                .lock()
                .await
                .push((branch_name.to_owned(), commit_sha.to_owned()));
            Ok(())
        }

        async fn delete_branch(
            &self,
            _workspace_root: &Path,
            branch_name: &str,
            expected_commit_sha: &str,
        ) -> ContractResult<()> {
            self.deleted_branches
                .lock()
                .await
                .push((branch_name.to_owned(), expected_commit_sha.to_owned()));
            Ok(())
        }
    }

    struct MockAssetStore {
        blobs_dir: PathBuf,
        blobs: Mutex<BTreeMap<Blake3Hash, Vec<u8>>>,
        materialized: Mutex<Vec<(Blake3Hash, PathBuf)>>,
        next_id: AtomicUsize,
    }

    impl MockAssetStore {
        fn new(blobs_dir: PathBuf) -> Self {
            Self {
                blobs_dir,
                blobs: Mutex::new(BTreeMap::new()),
                materialized: Mutex::new(Vec::new()),
                next_id: AtomicUsize::new(1),
            }
        }
    }

    #[async_trait]
    impl AssetStore for MockAssetStore {
        async fn put_file(
            &self,
            path: &Path,
            kind: AssetKind,
            mime: &str,
            producer: &NodeId,
        ) -> ContractResult<AssetHandle> {
            let bytes = tokio::fs::read(path).await?;
            let filename = path
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or("file.bin");
            self.put_bytes(&bytes, filename, kind, mime, producer).await
        }

        async fn put_bytes(
            &self,
            bytes: &[u8],
            filename: &str,
            kind: AssetKind,
            mime: &str,
            producer: &NodeId,
        ) -> ContractResult<AssetHandle> {
            let seq = self.next_id.fetch_add(1, Ordering::SeqCst);
            let hash = Blake3Hash::new(format!("mockhash_{seq:08}"));
            tokio::fs::create_dir_all(&self.blobs_dir).await?;
            let blob_path = self.blobs_dir.join(hash.as_str());
            tokio::fs::write(&blob_path, bytes).await?;
            self.blobs.lock().await.insert(hash.clone(), bytes.to_vec());
            Ok(AssetHandle {
                hash,
                kind,
                mime: mime.to_owned(),
                size_bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                filename: filename.to_owned(),
                producer_node: producer.clone(),
            })
        }

        async fn open_read(&self, hash: &Blake3Hash) -> ContractResult<tokio::fs::File> {
            let path = self.blob_path(hash)?;
            Ok(tokio::fs::File::open(path).await?)
        }

        fn blob_path(&self, hash: &Blake3Hash) -> ContractResult<PathBuf> {
            Ok(self.blobs_dir.join(hash.as_str()))
        }

        async fn materialize(&self, hash: &Blake3Hash, dest_path: &Path) -> ContractResult<()> {
            let maybe_bytes = self.blobs.lock().await.get(hash).cloned();
            let Some(bytes) = maybe_bytes else {
                return Err(ContractError::Cas(format!("missing blob {hash}")));
            };
            if let Some(parent) = dest_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(dest_path, &bytes).await?;
            self.materialized
                .lock()
                .await
                .push((hash.clone(), dest_path.to_path_buf()));
            Ok(())
        }
    }

    struct RecordingEventSink {
        events: Mutex<Vec<RunEvent>>,
    }

    impl RecordingEventSink {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl RunEventSink for RecordingEventSink {
        async fn emit(&self, event: RunEvent) {
            self.events.lock().await.push(event);
        }
    }

    type HarnessFn = Box<
        dyn Fn(
                HarnessRequest,
                mpsc::Sender<RawLogChunk>,
                CancellationToken,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = ContractResult<HarnessOutcome>> + Send>,
            > + Send
            + Sync,
    >;

    struct ScriptedHarnessAdapter {
        handler: HarnessFn,
    }

    impl ScriptedHarnessAdapter {
        fn new<F, Fut>(f: F) -> Self
        where
            F: Fn(HarnessRequest, mpsc::Sender<RawLogChunk>, CancellationToken) -> Fut
                + Send
                + Sync
                + 'static,
            Fut: std::future::Future<Output = ContractResult<HarnessOutcome>> + Send + 'static,
        {
            Self {
                handler: Box::new(move |req, tx, cancel| Box::pin(f(req, tx, cancel))),
            }
        }
    }

    #[async_trait]
    impl HarnessAdapter for ScriptedHarnessAdapter {
        async fn execute(
            &self,
            req: HarnessRequest,
            log_tx: mpsc::Sender<RawLogChunk>,
            cancel: CancellationToken,
        ) -> ContractResult<HarnessOutcome> {
            (self.handler)(req, log_tx, cancel).await
        }
    }

    // -----------------------------------------------------------------------
    // Graph builder helpers
    // -----------------------------------------------------------------------

    fn nz(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN)
    }

    fn make_node(id: &str, kind: NodeKind) -> FlowNode {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    }

    fn make_harness(id: &str) -> FlowNode {
        make_node(
            id,
            NodeKind::Harness {
                cli_bin: "fake-cli".to_owned(),
                args_template: vec!["--json".to_owned()],
                prompt_template: "execute".to_owned(),
                output_globs: Vec::new(),
                agent_id: None,
                harness_id: None,
                env: None,
                scratch_files: None,
                stdin: None,
                static_vars: None,
            },
        )
    }

    fn make_edge(
        id: &str,
        src_node: &str,
        src_port: &str,
        dst_node: &str,
        dst_port: &str,
        kind: EdgeKind,
    ) -> FlowEdge {
        FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(src_node),
            source_port: PortId::from(src_port),
            target_node: NodeId::from(dst_node),
            target_port: PortId::from(dst_port),
            kind,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    fn base_workspace_snapshot(root: &Path) -> GitSnapshot {
        GitSnapshot {
            repo_root: root.to_path_buf(),
            commit_sha: "base_commit_0".to_owned(),
            hidden_ref: "refs/heads/main".to_owned(),
            diff_asset: None,
            folder_heads: None,
        }
    }

    // -----------------------------------------------------------------------
    // Async FlowCoordinator tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn parallel_fan_out_executes_concurrently_bounded_by_semaphore() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let active = Arc::new(AtomicUsize::new(0));
        let max_observed = Arc::new(AtomicUsize::new(0));
        let active_clone = Arc::clone(&active);
        let max_clone = Arc::clone(&max_observed);

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, log_tx, _cancel| {
            let active = Arc::clone(&active_clone);
            let max_observed = Arc::clone(&max_clone);
            async move {
                let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_observed.fetch_max(now_active, Ordering::SeqCst);

                let _ = log_tx
                    .send(RawLogChunk {
                        node_id: req.node_id.clone(),
                        stream: LogStream::Stdout,
                        bytes: format!("running {}", req.node_id).into_bytes(),
                        timestamp_unix_ms: 1,
                    })
                    .await;
                tokio::fs::write(&req.log_file, format!("log for {}\n", req.node_id)).await?;

                tokio::time::sleep(Duration::from_millis(80)).await;
                active.fetch_sub(1, Ordering::SeqCst);

                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 10,
                        output_tokens: 5,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(json!({ "node": req.node_id.as_str() })),
                    stdout_text: format!("ok:{}", req.node_id),
                    captured_files: Vec::new(),
                })
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("fanout"),
            name: "Fan Out".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_harness("branch_a"),
                make_harness("branch_b"),
                make_harness("branch_c"),
            ],
            edges: vec![
                make_edge(
                    "e_a",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_a",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_b",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_b",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_c",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_c",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-fanout"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(report.total_tokens.total(), 45);
        // Must execute concurrently (>= 2) and respect semaphore cap (<= 2).
        assert_eq!(max_observed.load(Ordering::SeqCst), 2);

        // Parallel fan-out must always create fresh isolated worktrees (`exclusive_handoff = false`).
        let acquires = worktrees.acquires.lock().await;
        assert_eq!(acquires.len(), 3);
        assert!(acquires.iter().all(|a| !a.exclusive_handoff));
        drop(acquires);

        // All worktree leases released cleanly.
        assert!(worktrees.active_leases.lock().await.is_empty());
        assert_eq!(worktrees.releases.lock().await.len(), 3);

        // Log files were sealed into CAS and events emitted.
        let events = sink.events.lock().await;
        let sealed_count = events
            .iter()
            .filter(|ev| match ev {
                RunEvent::NodeLogSealed { .. } => true,
                RunEvent::RunStateChanged { .. }
                | RunEvent::NodeStateChanged { .. }
                | RunEvent::NodeTelemetry { .. }
                | RunEvent::NodeLogChunk { .. }
                | RunEvent::NodeOutputProduced { .. }
                | RunEvent::LoopBreakTriggered { .. }
                | RunEvent::GuardWarning(_) => false,
            })
            .count();
        assert_eq!(sealed_count, 3);
        let chunk_count = events
            .iter()
            .filter(|ev| match ev {
                RunEvent::NodeLogChunk { .. } => true,
                RunEvent::RunStateChanged { .. }
                | RunEvent::NodeStateChanged { .. }
                | RunEvent::NodeTelemetry { .. }
                | RunEvent::NodeOutputProduced { .. }
                | RunEvent::LoopBreakTriggered { .. }
                | RunEvent::NodeLogSealed { .. }
                | RunEvent::GuardWarning(_) => false,
            })
            .count();
        assert_eq!(chunk_count, 3);

        Ok(())
    }

    #[tokio::test]
    async fn bounded_cycle_breaks_on_iteration_2_and_post_node_runs_only_after_break() -> TestResult
    {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let execution_log: Arc<Mutex<Vec<(NodeId, u32)>>> = Arc::new(Mutex::new(Vec::new()));
        let exec_log_clone = Arc::clone(&execution_log);

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log_tx, _cancel| {
            let execution_log = Arc::clone(&exec_log_clone);
            async move {
                execution_log
                    .lock()
                    .await
                    .push((req.node_id.clone(), req.iteration));

                if req.node_id.as_str() == "body" {
                    let tests_passed = req.iteration >= 2;
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage {
                            input_tokens: 100,
                            output_tokens: 50,
                        },
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: Some(json!({ "tests_passed": tests_passed })),
                        stdout_text: format!("body iter {}", req.iteration),
                        captured_files: Vec::new(),
                    })
                } else {
                    // Post-loop node verifies it received the workspace produced by iter_2.
                    let ws_ref = match req.inputs.get(&PortId::from(ports::HARNESS_IN_FEEDBACK)) {
                        Some(FlowValue::Workspace(snap)) => snap.hidden_ref.clone(),
                        Some(
                            FlowValue::Text(_)
                            | FlowValue::Json(_)
                            | FlowValue::Asset(_)
                            | FlowValue::Skip,
                        )
                        | None => String::new(),
                    };
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage {
                            input_tokens: 20,
                            output_tokens: 10,
                        },
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: Some(json!({ "received_ref": ws_ref })),
                        stdout_text: "post done".to_owned(),
                        captured_files: Vec::new(),
                    })
                }
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 4,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(5),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/tests_passed".to_owned(),
            }],
            exit_when: None,
        };

        let graph = FlowGraph {
            id: FlowId::from("bounded-loop"),
            name: "Bounded Loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("body"),
                make_harness("post"),
            ],
            edges: vec![
                make_edge(
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_continue",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_loopback",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_exit",
                    "loop_ctrl",
                    ports::LOOP_EXIT,
                    "post",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-loop-ok"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(report.total_tokens.total(), 330);

        // Exact execution sequence: body iter 1, body iter 2, then post iter 1 (ONLY after break!).
        let log = execution_log.lock().await;
        assert_eq!(
            *log,
            vec![
                (NodeId::from("body"), 1),
                (NodeId::from("body"), 2),
                (NodeId::from("post"), 1),
            ]
        );
        drop(log);

        // Worktree reuse on loop iteration 2 (`exclusive_handoff = true`).
        let acquires = worktrees.acquires.lock().await;
        let body_acquires: Vec<&AcquireCall> = acquires
            .iter()
            .filter(|a| a.node_id.as_str() == "body")
            .collect();
        assert_eq!(body_acquires.len(), 2);
        assert!(!body_acquires[0].exclusive_handoff);
        assert!(body_acquires[1].exclusive_handoff);
        drop(acquires);

        // LoopController snapshot records break reason and outputs.
        let Some(loop_snap) = report.nodes.get(&NodeId::from("loop_ctrl")) else {
            panic!("missing loop_ctrl snapshot");
        };
        assert_eq!(loop_snap.iteration, 2);
        assert_eq!(
            loop_snap.break_reason,
            Some(BreakReason::DataConditionMet { predicate_index: 0 })
        );
        assert_eq!(
            loop_snap.outputs.get(&PortId::from(ports::LOOP_CONTINUE)),
            Some(&FlowValue::Skip)
        );

        let Some(post_snap) = report.nodes.get(&NodeId::from("post")) else {
            panic!("missing post snapshot");
        };
        assert_eq!(
            post_snap
                .outputs
                .get(&PortId::from(ports::HARNESS_OUT_RESULT)),
            Some(&FlowValue::Json(json!({
                "received_ref": "refs/flows/run-loop-ok/body/iter_2"
            })))
        );

        assert!(worktrees.active_leases.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn quota_exhausted_on_iteration_3_rolls_back_to_iter_2_and_emits_iter_2_on_exit()
    -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |req, _log_tx, _cancel| async move {
                if req.node_id.as_str() == "body" {
                    let quota_status = if req.iteration == 3 {
                        QuotaStatus::Exhausted {
                            provider: "claude".to_owned(),
                            reset_unix_ms: Some(1_700_000_000_000),
                        }
                    } else {
                        QuotaStatus::Healthy
                    };
                    Ok(HarnessOutcome {
                        exit_code: if req.iteration == 3 { 1 } else { 0 },
                        token_usage: TokenUsage {
                            input_tokens: 50,
                            output_tokens: 25,
                        },
                        quota_status,
                        stdout_json: Some(json!({ "tests_passed": false })),
                        stdout_text: format!("iter {}", req.iteration),
                        captured_files: Vec::new(),
                    })
                } else {
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: None,
                        stdout_text: "done".to_owned(),
                        captured_files: Vec::new(),
                    })
                }
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 4,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(5),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/tests_passed".to_owned(),
            }],
            exit_when: None,
        };

        let graph = FlowGraph {
            id: FlowId::from("quota-rollback"),
            name: "Quota Rollback".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("body"),
                make_harness("post"),
            ],
            edges: vec![
                make_edge(
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_continue",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_loopback",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_exit",
                    "loop_ctrl",
                    ports::LOOP_EXIT,
                    "post",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let run_id = RunId::from("run-quota");
        let report = coordinator
            .execute_flow(
                run_id.clone(),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);

        let expected_iter2_ref = "refs/flows/run-quota/body/iter_2";

        // Rollback must be called exactly once targeting iter_2.
        let rollbacks = worktrees.rollbacks.lock().await;
        assert_eq!(rollbacks.len(), 1);
        assert_eq!(rollbacks[0].hidden_ref, expected_iter2_ref);
        drop(rollbacks);

        // Body status is RolledBack and LoopController.exit emits iter_2 snapshot + QuotaTriggered.
        let Some(body_snap) = report.nodes.get(&NodeId::from("body")) else {
            panic!("missing body snapshot");
        };
        assert_eq!(body_snap.status, NodeRunStatus::RolledBack);

        let Some(loop_snap) = report.nodes.get(&NodeId::from("loop_ctrl")) else {
            panic!("missing loop_ctrl snapshot");
        };
        let expected_reason = BreakReason::QuotaTriggered {
            status: QuotaStatus::Exhausted {
                provider: "claude".to_owned(),
                reset_unix_ms: Some(1_700_000_000_000),
            },
        };
        assert_eq!(loop_snap.break_reason, Some(expected_reason.clone()));
        assert_eq!(
            loop_snap.outputs.get(&PortId::from(ports::LOOP_EXIT)),
            Some(&FlowValue::Workspace(GitSnapshot {
                repo_root: tmp.path().to_path_buf(),
                commit_sha: format!("sha:{expected_iter2_ref}"),
                hidden_ref: expected_iter2_ref.to_owned(),
                diff_asset: None,
                folder_heads: None,
            }))
        );
        assert_eq!(
            loop_snap
                .outputs
                .get(&PortId::from(ports::LOOP_BREAK_REASON)),
            Some(&FlowValue::Json(serde_json::to_value(&expected_reason)?))
        );

        // Verify LoopBreakTriggered event carries rolled_back_to_ref = Some(iter_2).
        let events = sink.events.lock().await;
        let break_event = events.iter().find_map(|ev| match ev {
            RunEvent::LoopBreakTriggered {
                iteration,
                reason,
                rolled_back_to_ref,
                ..
            } => Some((*iteration, reason.clone(), rolled_back_to_ref.clone())),
            RunEvent::RunStateChanged { .. }
            | RunEvent::NodeStateChanged { .. }
            | RunEvent::NodeTelemetry { .. }
            | RunEvent::NodeLogChunk { .. }
            | RunEvent::NodeOutputProduced { .. }
            | RunEvent::NodeLogSealed { .. }
            | RunEvent::GuardWarning(_) => None,
        });
        assert_eq!(
            break_event,
            Some((3, expected_reason, Some(expected_iter2_ref.to_owned())))
        );

        assert!(worktrees.active_leases.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn active_cancellation_releases_all_worktree_leases_cleanly() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let (started_tx, mut started_rx) = mpsc::channel::<NodeId>(4);
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log_tx, cancel| {
            let started_tx = started_tx.clone();
            async move {
                let _ = started_tx.send(req.node_id.clone()).await;
                cancel.cancelled().await;
                Err(ContractError::Cancelled)
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("cancel-test"),
            name: "Cancel Test".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_harness("worker_a"),
                make_harness("worker_b"),
            ],
            edges: vec![
                make_edge(
                    "e_a",
                    "input_ws",
                    ports::INPUT_OUT,
                    "worker_a",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_b",
                    "input_ws",
                    ports::INPUT_OUT,
                    "worker_b",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        let trigger_task = tokio::spawn(async move {
            // Wait until both workers have acquired worktrees and entered execute().
            let _ = started_rx.recv().await;
            let _ = started_rx.recv().await;
            cancel_trigger.cancel();
        });

        let result = coordinator
            .execute_flow(
                RunId::from("run-cancel"),
                WorkspacePaths::of(tmp.path()),
                graph,
                cancel,
            )
            .await;

        let _ = trigger_task.await;

        let is_cancelled = match result {
            Err(EngineError::Cancelled) => true,
            Ok(_)
            | Err(
                EngineError::Validation(_) | EngineError::Contract(_) | EngineError::Execution(_),
            ) => false,
        };
        assert!(is_cancelled);

        // Both worktrees were acquired and both were cleanly released.
        assert_eq!(worktrees.acquires.lock().await.len(), 2);
        assert_eq!(worktrees.releases.lock().await.len(), 2);
        assert!(worktrees.active_leases.lock().await.is_empty());

        // Terminal RunStateChanged must be Cancelled.
        let events = sink.events.lock().await;
        let last_run_status = events.iter().rev().find_map(|ev| match ev {
            RunEvent::RunStateChanged { status, .. } => Some(*status),
            RunEvent::NodeStateChanged { .. }
            | RunEvent::NodeTelemetry { .. }
            | RunEvent::NodeLogChunk { .. }
            | RunEvent::NodeOutputProduced { .. }
            | RunEvent::LoopBreakTriggered { .. }
            | RunEvent::NodeLogSealed { .. }
            | RunEvent::GuardWarning(_) => None,
        });
        assert_eq!(last_run_status, Some(RunStatus::Cancelled));

        Ok(())
    }

    #[tokio::test]
    async fn skip_propagation_skips_downstream_harness_nodes_without_executing() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let invocations = Arc::new(AtomicUsize::new(0));
        let inv_clone = Arc::clone(&invocations);
        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |_req, _log_tx, _cancel| {
                let inv = Arc::clone(&inv_clone);
                async move {
                    inv.fetch_add(1, Ordering::SeqCst);
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: None,
                        stdout_text: String::new(),
                        captured_files: Vec::new(),
                    })
                }
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: sink,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("skip-dag"),
            name: "Skip DAG".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "in_skip",
                    NodeKind::Input {
                        value: FlowValue::Skip,
                    },
                ),
                make_harness("h1"),
                make_harness("h2"),
            ],
            edges: vec![
                make_edge(
                    "e1",
                    "in_skip",
                    ports::INPUT_OUT,
                    "h1",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e2",
                    "h1",
                    ports::HARNESS_OUT_TEXT,
                    "h2",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-skip"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(invocations.load(Ordering::SeqCst), 0);
        assert_eq!(
            report.nodes.get(&NodeId::from("h1")).map(|s| s.status),
            Some(NodeRunStatus::Skipped)
        );
        assert_eq!(
            report.nodes.get(&NodeId::from("h2")).map(|s| s.status),
            Some(NodeRunStatus::Skipped)
        );

        Ok(())
    }

    /// fix/006-tail (ii): a talk line back and a handoff to the next round hand nothing on
    /// within the run (as the validator reads them): `a` does not wait for `b`'s talk line, nor
    /// `b` for its own next round, so both run once.
    #[tokio::test]
    async fn talk_lines_and_next_round_links_leave_no_node_waiting() -> TestResult {
        let tmp = TempDir::new()?;
        let invocations = Arc::new(AtomicUsize::new(0));
        let inv_clone = Arc::clone(&invocations);
        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |_req, _log_tx, _cancel| {
                let inv = Arc::clone(&inv_clone);
                async move {
                    inv.fetch_add(1, Ordering::SeqCst);
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: None,
                        stdout_text: "said".to_owned(),
                        captured_files: Vec::new(),
                    })
                }
            },
        ));
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(RecordingEventSink::new()),
            },
        );
        let (text, prompt, feedback) = (
            ports::HARNESS_OUT_TEXT,
            ports::HARNESS_IN_PROMPT,
            ports::HARNESS_IN_FEEDBACK,
        );
        let mut talk_back = make_edge("e2", "b", text, "a", feedback, EdgeKind::Forward);
        talk_back.interaction = Some(EdgeInteraction::Conversation);
        let mut next_round = make_edge("e3", "b", text, "b", feedback, EdgeKind::Forward);
        next_round.interaction = Some(EdgeInteraction::NextRound);
        let graph = FlowGraph {
            id: FlowId::from("talk-back"),
            name: "Talk back".to_owned(),
            description: String::new(),
            nodes: vec![make_harness("a"), make_harness("b")],
            edges: vec![
                make_edge("e1", "a", text, "b", prompt, EdgeKind::Forward),
                talk_back,
                next_round,
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-talk-back"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(invocations.load(Ordering::SeqCst), 2);
        for id in ["a", "b"] {
            assert_eq!(
                report.nodes.get(&NodeId::from(id)).map(|s| s.status),
                Some(NodeRunStatus::Succeeded),
                "{id}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn asset_input_materialization_and_captured_file_ingestion() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let input_asset = assets
            .put_bytes(
                b"reference image bytes",
                "ref.png",
                AssetKind::Image,
                "image/png",
                &NodeId::from("in_asset"),
            )
            .await?;

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |req, _log_tx, _cancel| async move {
                let expected_input = req
                    .scratch_dir
                    .join(".flow-inputs")
                    .join(ports::HARNESS_IN_ASSET)
                    .join("ref.png");
                assert!(!req.workdir.join(".flow-inputs").exists());
                let content = tokio::fs::read(&expected_input).await?;
                assert_eq!(content, b"reference image bytes");

                let out_file = req.scratch_dir.join("scene.glb");
                tokio::fs::write(&out_file, b"glTF-binary-payload").await?;

                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 15,
                        output_tokens: 25,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: "rendered".to_owned(),
                    captured_files: vec![out_file],
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: sink,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("asset-flow"),
            name: "Asset Flow".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "in_asset",
                    NodeKind::Input {
                        value: FlowValue::Asset(input_asset),
                    },
                ),
                make_harness("renderer"),
            ],
            edges: vec![make_edge(
                "e1",
                "in_asset",
                ports::INPUT_OUT,
                "renderer",
                ports::HARNESS_IN_ASSET,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-asset"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        let Some(renderer_snap) = report.nodes.get(&NodeId::from("renderer")) else {
            panic!("missing renderer snapshot");
        };
        let Some(FlowValue::Asset(out_asset)) = renderer_snap
            .outputs
            .get(&PortId::from(ports::HARNESS_OUT_ASSET))
        else {
            panic!("expected output AssetHandle on HARNESS_OUT_ASSET");
        };
        assert_eq!(out_asset.kind, AssetKind::Model3d);
        assert_eq!(out_asset.mime, "model/gltf-binary");
        assert_eq!(out_asset.filename, "scene.glb");

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_break_rolls_back_to_prev_checkpoint_and_preserves_static_inputs() -> TestResult
    {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        type PromptLog = Vec<(u32, Option<String>)>;
        let prompts_seen: Arc<Mutex<PromptLog>> = Arc::new(Mutex::new(Vec::new()));
        let prompts_clone = Arc::clone(&prompts_seen);

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log_tx, _cancel| {
            let prompts_seen = Arc::clone(&prompts_clone);
            async move {
                let prompt = match req.inputs.get(&PortId::from(ports::HARNESS_IN_PROMPT)) {
                    Some(FlowValue::Text(s)) => Some(s.clone()),
                    Some(
                        FlowValue::Json(_)
                        | FlowValue::Asset(_)
                        | FlowValue::Workspace(_)
                        | FlowValue::Skip,
                    )
                    | None => None,
                };
                prompts_seen.lock().await.push((req.iteration, prompt));

                if req.iteration == 2 {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }

                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 10,
                        output_tokens: 10,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(json!({ "done": false })),
                    stdout_text: format!("iter {}", req.iteration),
                    captured_files: Vec::new(),
                })
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(5),
            max_duration_ms: Some(40),
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/done".to_owned(),
            }],
            exit_when: None,
        };

        let graph = FlowGraph {
            id: FlowId::from("timeout-loop"),
            name: "Timeout Loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node(
                    "input_prompt",
                    NodeKind::Input {
                        value: FlowValue::Text("keep fixing".to_owned()),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("body"),
            ],
            edges: vec![
                make_edge(
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_prompt",
                    "input_prompt",
                    ports::INPUT_OUT,
                    "body",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-timeout"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);

        // Static external prompt input was preserved across both iterations.
        let seen = prompts_seen.lock().await;
        assert_eq!(
            *seen,
            vec![
                (1, Some("keep fixing".to_owned())),
                (2, Some("keep fixing".to_owned())),
            ]
        );
        drop(seen);

        // LoopController rolled back iter_2 to iter_1 on TimeoutReached.
        let expected_iter1_ref = "refs/flows/run-timeout/body/iter_1";
        let rollbacks = worktrees.rollbacks.lock().await;
        assert_eq!(rollbacks.len(), 1);
        assert_eq!(rollbacks[0].hidden_ref, expected_iter1_ref);
        drop(rollbacks);

        let Some(loop_snap) = report.nodes.get(&NodeId::from("loop_ctrl")) else {
            panic!("missing loop_ctrl snapshot");
        };
        assert_eq!(loop_snap.break_reason, Some(BreakReason::TimeoutReached));
        assert_eq!(
            loop_snap.outputs.get(&PortId::from(ports::LOOP_EXIT)),
            Some(&FlowValue::Workspace(GitSnapshot {
                repo_root: tmp.path().to_path_buf(),
                commit_sha: format!("sha:{expected_iter1_ref}"),
                hidden_ref: expected_iter1_ref.to_owned(),
                diff_asset: None,
                folder_heads: None,
            }))
        );

        let Some(body_snap) = report.nodes.get(&NodeId::from("body")) else {
            panic!("missing body snapshot");
        };
        assert_eq!(body_snap.status, NodeRunStatus::RolledBack);
        assert!(worktrees.active_leases.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn invalid_graph_rejected_before_emitting_events() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());
        let harness = Arc::new(ScriptedHarnessAdapter::new(
            |_req, _log_tx, _cancel| async {
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: String::new(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let invalid_graph = FlowGraph {
            id: FlowId::from("bad-cycle"),
            name: "Bad Cycle".to_owned(),
            description: String::new(),
            nodes: vec![make_harness("a")],
            edges: vec![make_edge(
                "e_self",
                "a",
                ports::HARNESS_OUT_TEXT,
                "a",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };

        let result = coordinator
            .execute_flow(
                RunId::from("run-invalid"),
                WorkspacePaths::of(tmp.path()),
                invalid_graph,
                CancellationToken::new(),
            )
            .await;

        let got_validation_err = match result {
            Err(EngineError::Validation(errs)) => errs.contains(&ValidationError::UnguardedCycle {
                nodes: vec![NodeId::from("a")],
            }),
            Ok(_)
            | Err(EngineError::Contract(_) | EngineError::Cancelled | EngineError::Execution(_)) => {
                false
            }
        };
        assert!(got_validation_err);
        assert!(sink.events.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn end_node_is_never_scheduled_or_recorded_in_report_or_events() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());
        let harness = Arc::new(ScriptedHarnessAdapter::new(
            |_req, _log_tx, _cancel| async {
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 5,
                        output_tokens: 3,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: "ok".to_owned(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let start_kind = NodeKind::Start {};
        let (s_in, s_out) = default_ports_for_kind(&start_kind);
        let end_kind = NodeKind::End {};
        let (e_in, e_out) = default_ports_for_kind(&end_kind);

        let graph = FlowGraph {
            id: FlowId::from("flow-with-end"),
            name: "With End".to_owned(),
            description: String::new(),
            nodes: vec![
                FlowNode {
                    id: NodeId::from("node_start"),
                    label: "Start".to_owned(),
                    position: NodePosition::default(),
                    kind: start_kind,
                    inputs: s_in,
                    outputs: s_out,
                    ui_meta: None,
                },
                make_harness("worker"),
                FlowNode {
                    id: NodeId::from("node_end"),
                    label: "End".to_owned(),
                    position: NodePosition::default(),
                    kind: end_kind,
                    inputs: e_in,
                    outputs: e_out,
                    ui_meta: None,
                },
            ],
            edges: vec![make_edge(
                "e_start_worker",
                "node_start",
                ports::START_OUT,
                "worker",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-with-end"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("node_start"))
                .map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        assert_eq!(
            report.nodes.get(&NodeId::from("worker")).map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        assert!(!report.nodes.contains_key(&NodeId::from("node_end")));

        let events = sink.events.lock().await;
        assert!(!events.iter().any(|ev| match ev {
            RunEvent::NodeStateChanged { node_id, .. }
            | RunEvent::NodeTelemetry { node_id, .. }
            | RunEvent::NodeOutputProduced { node_id, .. }
            | RunEvent::NodeLogChunk { node_id, .. }
            | RunEvent::NodeLogSealed { node_id, .. }
            | RunEvent::LoopBreakTriggered { node_id, .. } => node_id.as_str() == "node_end",
            RunEvent::GuardWarning(w) => w.node_id.as_str() == "node_end",
            RunEvent::RunStateChanged { .. } => false,
        }));

        Ok(())
    }

    struct CountingExecutor {
        key: crate::executors::NodeKindKey,
        counts: Arc<Mutex<BTreeMap<crate::executors::NodeKindKey, usize>>>,
        inner: Arc<dyn NodeExecutor>,
    }

    #[async_trait]
    impl NodeExecutor for CountingExecutor {
        async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
            {
                let mut guard = self.counts.lock().await;
                let count = guard.entry(self.key).or_insert(0);
                *count = count.saturating_add(1);
            }
            self.inner.execute(req).await
        }
    }

    #[tokio::test]
    async fn coordinator_dispatches_start_input_agent_and_loop_controller_through_registry()
    -> TestResult {
        use crate::executors::{
            AgentExecutor, InputExecutor, LoopControllerExecutor, NodeKindKey, StartExecutor,
        };

        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |req, _log_tx, _cancel| async move {
                let done = req.iteration >= 2;
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 12,
                        output_tokens: 8,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(json!({ "done": done })),
                    stdout_text: format!("iter {}", req.iteration),
                    captured_files: Vec::new(),
                })
            },
        ));

        let config = CoordinatorConfig {
            max_concurrency: 2,
            ..CoordinatorConfig::default()
        };
        let lease_tracker = Arc::new(LeaseTrackingWorktreeDriver::new(
            Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>
        ));
        let counts: Arc<Mutex<BTreeMap<NodeKindKey, usize>>> =
            Arc::new(Mutex::new(BTreeMap::new()));

        let wrap = |key: NodeKindKey, inner: Arc<dyn NodeExecutor>| -> Arc<dyn NodeExecutor> {
            Arc::new(CountingExecutor {
                key,
                counts: Arc::clone(&counts),
                inner,
            })
        };

        let mut registry = DefaultNodeExecutorRegistry::empty();
        registry.register(
            NodeKindKey::Start,
            wrap(NodeKindKey::Start, Arc::new(StartExecutor)),
        );
        registry.register(
            NodeKindKey::Input,
            wrap(NodeKindKey::Input, Arc::new(InputExecutor)),
        );
        registry.register(
            NodeKindKey::Agent,
            wrap(
                NodeKindKey::Agent,
                Arc::new(AgentExecutor::new(
                    Arc::clone(&lease_tracker),
                    Arc::clone(&assets) as Arc<dyn AssetStore>,
                    harness,
                    Arc::clone(&sink) as Arc<dyn RunEventSink>,
                )),
            ),
        );
        registry.register(
            NodeKindKey::LoopController,
            wrap(
                NodeKindKey::LoopController,
                Arc::new(LoopControllerExecutor),
            ),
        );

        let coordinator = FlowCoordinator {
            config,
            lease_tracker,
            event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            executor_registry: Arc::new(registry),
            gate_hook: None,
            branch_cap: None,
            queue_waits: Arc::default(),
        };

        let policy = LoopPolicy {
            max_iterations: nz(4),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/done".to_owned(),
            }],
            exit_when: None,
        };

        let graph = FlowGraph {
            id: FlowId::from("registry-dispatch"),
            name: "Registry Dispatch".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("node_start", NodeKind::Start {}),
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("worker"),
                make_node("node_end", NodeKind::End {}),
            ],
            edges: vec![
                make_edge(
                    "e_start_worker",
                    "node_start",
                    ports::START_OUT,
                    "worker",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_ws_loop",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_loop_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "worker",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_loop_back",
                    "worker",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-registry-dispatch"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);

        let recorded = counts.lock().await;
        assert_eq!(recorded.get(&NodeKindKey::Start), Some(&1));
        assert_eq!(recorded.get(&NodeKindKey::Input), Some(&1));
        assert_eq!(recorded.get(&NodeKindKey::Agent), Some(&2));
        // Loop entry pass-through runs once; round break evaluation is a pure planner decision.
        assert_eq!(recorded.get(&NodeKindKey::LoopController), Some(&1));
        drop(recorded);

        assert!(worktrees.active_leases.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn unregistered_node_kind_fails_validation_with_clear_error_before_running() -> TestResult
    {
        use crate::executors::{NodeKindKey, StartExecutor};

        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let sink = Arc::new(RecordingEventSink::new());

        let mut registry = DefaultNodeExecutorRegistry::empty();
        registry.register(NodeKindKey::Start, Arc::new(StartExecutor));

        let coordinator = FlowCoordinator {
            config: CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            lease_tracker: Arc::new(LeaseTrackingWorktreeDriver::new(worktrees)),
            event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            executor_registry: Arc::new(registry),
            gate_hook: None,
            branch_cap: None,
            queue_waits: Arc::default(),
        };

        let graph = FlowGraph {
            id: FlowId::from("missing-executor"),
            name: "Missing Executor".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("node_start", NodeKind::Start {}),
                make_harness("worker_unregistered"),
                make_node("node_end", NodeKind::End {}),
            ],
            edges: vec![make_edge(
                "e1",
                "node_start",
                ports::START_OUT,
                "worker_unregistered",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };

        let result = coordinator
            .execute_flow(
                RunId::from("run-unregistered"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await;

        let message = match result {
            Err(EngineError::Contract(ContractError::InvalidInput(msg))) => msg,
            Ok(_)
            | Err(
                EngineError::Validation(_)
                | EngineError::Contract(_)
                | EngineError::Cancelled
                | EngineError::Execution(_),
            ) => panic!("expected ContractError::InvalidInput for unregistered node kind"),
        };

        assert!(message.contains("flow validation failed"));
        assert!(message.contains("worker_unregistered"));
        assert!(message.contains("Agent"));
        assert!(sink.events.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn nonzero_exit_still_emits_node_telemetry_with_spent_tokens() -> TestResult {
        let tmp = TempDir::new()?;
        let sink = Arc::new(RecordingEventSink::new());
        let spent = TokenUsage {
            input_tokens: 40,
            output_tokens: 15,
        };
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |_, _, _| async move {
            Ok(HarnessOutcome {
                exit_code: 1,
                token_usage: spent,
                quota_status: QuotaStatus::Healthy,
                stdout_json: None,
                stdout_text: "compile error".to_owned(),
                captured_files: Vec::new(),
            })
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("failed-usage"),
            name: "Failed Usage".to_owned(),
            description: String::new(),
            nodes: vec![make_harness("worker")],
            edges: Vec::new(),
            ui_meta: None,
        };

        assert!(
            coordinator
                .execute_flow(
                    RunId::from("run-failed-usage"),
                    WorkspacePaths::of(tmp.path()),
                    graph,
                    CancellationToken::new(),
                )
                .await
                .is_err()
        );

        let events = sink.events.lock().await;
        let mut telemetry_idx = None;
        let mut failed_idx = None;
        for (idx, ev) in events.iter().enumerate() {
            if let RunEvent::NodeTelemetry {
                node_id,
                token_usage,
                run_tokens,
                ..
            } = ev
                && node_id.as_str() == "worker"
                && *token_usage == spent
                && *run_tokens == spent
            {
                telemetry_idx = Some(idx);
            }
            if let RunEvent::NodeStateChanged {
                node_id,
                status: NodeRunStatus::Failed,
                ..
            } = ev
                && node_id.as_str() == "worker"
            {
                failed_idx = Some(idx);
            }
        }
        let (Some(t_idx), Some(f_idx)) = (telemetry_idx, failed_idx) else {
            panic!("expected both NodeTelemetry and Failed NodeStateChanged events");
        };
        assert!(t_idx < f_idx);
        Ok(())
    }

    #[tokio::test]
    async fn failed_checkpoint_reports_failed_status_without_rolling_back() -> TestResult {
        let tmp = TempDir::new()?;
        let mut driver = MockWorktreeDriver::new(tmp.path().to_path_buf());
        driver.fail_checkpoint_on_ref = Some("refs/flows/run-ckpt-fail/body/iter_2".to_owned());
        let worktrees = Arc::new(driver);
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| async move {
            Ok(HarnessOutcome {
                exit_code: 0,
                token_usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                quota_status: QuotaStatus::Healthy,
                stdout_json: Some(json!({ "done": false })),
                stdout_text: format!("iter {}", req.iteration),
                captured_files: Vec::new(),
            })
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(4),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let graph = FlowGraph {
            id: FlowId::from("ckpt-fail"),
            name: "Checkpoint Fail".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("body"),
            ],
            edges: vec![
                make_edge(
                    "e1",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e2",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e3",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };

        assert!(
            coordinator
                .execute_flow(
                    RunId::from("run-ckpt-fail"),
                    WorkspacePaths::of(tmp.path()),
                    graph,
                    CancellationToken::new(),
                )
                .await
                .is_err()
        );
        assert_eq!(worktrees.checkpoints.lock().await.len(), 1);
        assert!(worktrees.rollbacks.lock().await.is_empty());
        assert!(worktrees.active_leases.lock().await.is_empty());

        let events = sink.events.lock().await;
        let mut last_body_status = None;
        let mut iter2_telemetry_tokens = None;
        for ev in events.iter() {
            if let RunEvent::NodeStateChanged {
                node_id, status, ..
            } = ev
                && node_id.as_str() == "body"
            {
                last_body_status = Some(*status);
            }
            if let RunEvent::NodeTelemetry {
                node_id,
                iteration: 2,
                token_usage,
                ..
            } = ev
                && node_id.as_str() == "body"
            {
                iter2_telemetry_tokens = Some(*token_usage);
            }
        }
        assert_eq!(last_body_status, Some(NodeRunStatus::Failed));
        assert_eq!(
            iter2_telemetry_tokens,
            Some(TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
            })
        );
        Ok(())
    }

    #[tokio::test]
    async fn declared_loop_member_without_loopback_reruns_each_round() -> TestResult {
        use flow_contracts::FlowNodeUiMeta;

        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let log: Arc<Mutex<Vec<(NodeId, u32)>>> = Arc::new(Mutex::new(Vec::new()));
        let log_clone = Arc::clone(&log);

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log_tx, _cancel| {
            let log = Arc::clone(&log_clone);
            async move {
                log.lock().await.push((req.node_id.clone(), req.iteration));
                let json =
                    (req.node_id.as_str() == "body").then(|| json!({ "done": req.iteration >= 2 }));
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: json,
                    stdout_text: format!("{}-{}", req.node_id, req.iteration),
                    captured_files: Vec::new(),
                })
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(NoopEventSink),
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(4),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::LOOP_FEEDBACK),
                pointer: "/done".to_owned(),
            }],
            exit_when: None,
        };
        let mut loop_node = make_node("loop_ctrl", NodeKind::LoopController { policy });
        loop_node.ui_meta = Some(FlowNodeUiMeta {
            loop_member_ids: Some(vec![NodeId::from("body"), NodeId::from("side_member")]),
            ..Default::default()
        });
        let mut body = make_harness("body");
        body.ui_meta = Some(FlowNodeUiMeta {
            parent_loop_id: Some(NodeId::from("loop_ctrl")),
            ..Default::default()
        });
        let mut side = make_harness("side_member");
        side.ui_meta = Some(FlowNodeUiMeta {
            parent_loop_id: Some(NodeId::from("loop_ctrl")),
            ..Default::default()
        });

        let graph = FlowGraph {
            id: FlowId::from("loop-side-member"),
            name: "Loop Side Member".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                loop_node,
                body,
                side,
                make_harness("post"),
            ],
            edges: vec![
                make_edge(
                    "e_in",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_ws",
                    "input_ws",
                    ports::INPUT_OUT,
                    "body",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont_body",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont_side",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "side_member",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_body_side",
                    "body",
                    ports::HARNESS_OUT_TEXT,
                    "side_member",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back",
                    "body",
                    ports::HARNESS_OUT_RESULT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_exit",
                    "loop_ctrl",
                    ports::LOOP_EXIT,
                    "post",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_post_ws",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "post",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-side"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(report.status, RunStatus::Succeeded);

        let entries = log.lock().await;
        let side_iters: Vec<u32> = entries
            .iter()
            .filter(|(n, _)| n.as_str() == "side_member")
            .map(|(_, i)| *i)
            .collect();
        let post_iters: Vec<u32> = entries
            .iter()
            .filter(|(n, _)| n.as_str() == "post")
            .map(|(_, i)| *i)
            .collect();
        assert_eq!(
            side_iters,
            vec![1, 2],
            "non-feedback member must rerun every round: {entries:?}"
        );
        assert_eq!(
            post_iters,
            vec![1],
            "post-loop node must run once after loop exit: {entries:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn worktree_reuse_tracks_base_commit_and_reacquires_on_commit_change() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        // On round 3, upstream emits a snapshot with an earlier hidden_ref (".../iter_1", NOT
        // ending with "/iter_3") and a commit different from round 2's, simulating a rollback.
        worktrees.checkpoint_overrides.lock().await.insert(
            "refs/flows/run-base-reuse/up/iter_3".to_owned(),
            (
                "sha:refs/flows/run-base-reuse/up/iter_1".to_owned(),
                "refs/flows/run-base-reuse/up/iter_1".to_owned(),
            ),
        );

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |_req, _log_tx, _cancel| async move {
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(json!({ "ok": false })),
                    stdout_text: String::new(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(NoopEventSink),
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(3),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let graph = FlowGraph {
            id: FlowId::from("base-reuse"),
            name: "Base Commit Reuse".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("up"),
                make_harness("down"),
            ],
            edges: vec![
                make_edge(
                    "e1",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e2",
                    "input_ws",
                    ports::INPUT_OUT,
                    "up",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e3",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "up",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e4",
                    "up",
                    ports::HARNESS_OUT_WORKSPACE,
                    "down",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e5",
                    "down",
                    ports::HARNESS_OUT_RESULT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-base-reuse"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(report.status, RunStatus::Succeeded);

        let acquires = worktrees.acquires.lock().await;
        let up_reuses: Vec<bool> = acquires
            .iter()
            .filter(|a| a.node_id.as_str() == "up")
            .map(|a| a.exclusive_handoff)
            .collect();
        let down_reuses: Vec<bool> = acquires
            .iter()
            .filter(|a| a.node_id.as_str() == "down")
            .map(|a| a.exclusive_handoff)
            .collect();
        // From round 2 `up` starts from what `down` left, a new base commit every round.
        assert_eq!(up_reuses, vec![false, false, false]);
        assert_eq!(down_reuses, vec![false, false, false]);
        Ok(())
    }

    fn snap_at(hidden_ref: &str) -> GitSnapshot {
        GitSnapshot {
            repo_root: PathBuf::from("/repo"),
            commit_sha: format!("sha:{hidden_ref}"),
            hidden_ref: hidden_ref.to_owned(),
            diff_asset: None,
            folder_heads: None,
        }
    }

    /// `input_ws -> loop_ctrl -> a -> b -> router -> loop_ctrl`, the loop feeding back JSON.
    /// With `a_takes_input`, `a` also takes the input's workspace directly; without it `a` gets
    /// a workspace only from the loop's first pass.
    fn two_writer_loop_graph(root: &Path, a_takes_input: bool) -> FlowGraph {
        let policy = LoopPolicy {
            max_iterations: nz(3),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let fwd = EdgeKind::Forward;
        let mut edges = vec![
            make_edge(
                "e_in",
                "input_ws",
                ports::INPUT_OUT,
                "loop_ctrl",
                ports::LOOP_IN,
                fwd,
            ),
            make_edge(
                "e_cont",
                "loop_ctrl",
                ports::LOOP_CONTINUE,
                "a",
                ports::HARNESS_IN_FEEDBACK,
                fwd,
            ),
            make_edge(
                "e_ab",
                "a",
                ports::HARNESS_OUT_WORKSPACE,
                "b",
                ports::HARNESS_IN_WORKSPACE,
                fwd,
            ),
            make_edge(
                "e_br",
                "b",
                ports::HARNESS_OUT_RESULT,
                "router",
                ports::ROUTER_IN,
                fwd,
            ),
            make_edge(
                "e_back",
                "router",
                ports::ROUTER_OUT,
                "loop_ctrl",
                ports::LOOP_FEEDBACK,
                EdgeKind::LoopBack,
            ),
        ];
        if a_takes_input {
            edges.push(make_edge(
                "e_ws",
                "input_ws",
                ports::INPUT_OUT,
                "a",
                ports::HARNESS_IN_WORKSPACE,
                fwd,
            ));
        }
        let input = NodeKind::Input {
            value: FlowValue::Workspace(base_workspace_snapshot(root)),
        };
        let router = NodeKind::Router {
            route_field: None,
            routes: Vec::new(),
        };
        FlowGraph {
            id: FlowId::from("two-writer-loop"),
            name: "Two writers in a loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("input_ws", input),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("a"),
                make_harness("b"),
                make_node("router", router),
            ],
            edges,
            ui_meta: None,
        }
    }

    #[test]
    fn a_loop_keeps_its_latest_body_workspace_and_forgets_it_on_a_rollback() {
        let graph = two_writer_loop_graph(Path::new("/repo"), false);
        let topology = GraphTopology::from_graph(&graph);
        let mut scheduler = SchedulerState::new(&topology);
        let (loop_id, a, b) = (
            NodeId::from("loop_ctrl"),
            NodeId::from("a"),
            NodeId::from("b"),
        );
        let wrote = |hidden_ref: &str, rolled_back: bool| NodeExecutionResult {
            outputs: BTreeMap::from([(
                PortId::from(ports::HARNESS_OUT_WORKSPACE),
                FlowValue::Workspace(snap_at(hidden_ref)),
            )]),
            checkpoint_ref: Some(hidden_ref.to_owned()),
            rolled_back_to_ref: rolled_back.then(|| hidden_ref.to_owned()),
            ..NodeExecutionResult::default()
        };
        let state = |s: &SchedulerState| {
            let st = s.loop_states.get(&loop_id).cloned().unwrap_or_default();
            let hidden = |snap: Option<GitSnapshot>| snap.map(|s| s.hidden_ref);
            (hidden(st.latest_workspace), hidden(st.carried_workspace))
        };
        let some = |r: &str| Some(r.to_owned());

        scheduler.record_loop_entry_completion(&topology, &loop_id, BTreeMap::new(), clock_now());
        scheduler.record_standard_completion(&topology, &a, 1, wrote("a1", false));
        assert_eq!(state(&scheduler), (some("a1"), None));
        scheduler.record_standard_completion(&topology, &b, 1, wrote("b1", false));
        assert_eq!(state(&scheduler), (some("b1"), None));
        let cont = BTreeMap::new();
        scheduler.record_loop_continue_completion(
            &topology,
            &loop_id,
            1,
            QuotaStatus::Healthy,
            cont,
        );
        assert_eq!(state(&scheduler), (None, some("b1")));

        // Pass 2: `a` takes nothing from inside the loop, so it starts from `b`'s pass-1 head;
        // `b` takes `a`'s workspace and keeps it.
        let carried = scheduler.carry_loop_workspace(&topology, &a, Vec::new());
        assert_eq!(carried, vec![(loop_id.clone(), snap_at("b1"))]);
        let from_a = vec![(a.clone(), snap_at("a2"))];
        assert_eq!(
            scheduler.carry_loop_workspace(&topology, &b, from_a.clone()),
            from_a
        );

        // A rollback forgets the pass's latest workspace, and the next pass starts from the
        // last one that was not undone.
        scheduler.record_standard_completion(&topology, &a, 2, wrote("a2", false));
        scheduler.record_standard_completion(&topology, &b, 2, wrote("b1", true));
        assert_eq!(state(&scheduler), (None, some("b1")));
        scheduler.record_standard_completion(&topology, &b, 2, wrote("b2", false));
        scheduler.record_body_node_rollback(&topology, &b, 2, &snap_at("b1"));
        assert_eq!(state(&scheduler), (None, some("b1")));
        let cont = BTreeMap::new();
        scheduler.record_loop_continue_completion(
            &topology,
            &loop_id,
            2,
            QuotaStatus::Healthy,
            cont,
        );
        assert_eq!(state(&scheduler), (None, some("b1")));
    }

    #[tokio::test]
    async fn each_pass_of_a_two_writer_loop_starts_from_what_the_last_writer_left() -> TestResult {
        for a_takes_input in [true, false] {
            let tmp = TempDir::new()?;
            let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
            let runs: Arc<Mutex<Vec<(NodeId, u32)>>> = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&runs);
            let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
                let seen = Arc::clone(&seen);
                async move {
                    seen.lock().await.push((req.node_id.clone(), req.iteration));
                    Ok(ok_outcome(json!({ "ok": true })))
                }
            }));
            let coordinator = FlowCoordinator::new(
                CoordinatorConfig::default(),
                CoordinatorServices {
                    worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                    asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                    harness_adapter: harness,
                    event_sink: Arc::new(NoopEventSink),
                },
            );
            let report = coordinator
                .execute_flow(
                    RunId::from("run-carry"),
                    WorkspacePaths::of(tmp.path()),
                    two_writer_loop_graph(tmp.path(), a_takes_input),
                    CancellationToken::new(),
                )
                .await?;
            assert_eq!(report.status, RunStatus::Succeeded, "{a_takes_input}");

            let acquires = worktrees.acquires.lock().await;
            let bases = |node: &str| -> Vec<String> {
                let of_node = acquires.iter().filter(|c| c.node_id.as_str() == node);
                of_node.map(|c| c.base_ref.clone()).collect()
            };
            let refs = |node: &str, iters: &[u32]| -> Vec<String> {
                let iters = iters.iter();
                iters
                    .map(|i| format!("refs/flows/run-carry/{node}/iter_{i}"))
                    .collect()
            };
            let mut want_a = vec!["refs/heads/main".to_owned()];
            want_a.extend(refs("b", &[1, 2]));
            assert_eq!(bases("a"), want_a, "{a_takes_input}");
            assert_eq!(bases("b"), refs("a", &[1, 2, 3]), "{a_takes_input}");
            drop(acquires);
            let a_runs: Vec<u32> = (runs.lock().await.iter())
                .filter(|(n, _)| n.as_str() == "a")
                .map(|(_, i)| *i)
                .collect();
            assert_eq!(a_runs, vec![1, 2, 3], "{a_takes_input}");
            let loop_snap = report.nodes.get(&NodeId::from("loop_ctrl")).ok_or("loop")?;
            assert_eq!(
                loop_snap.break_reason,
                Some(BreakReason::MaxIterationsReached)
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn publish_branch_failure_removes_earlier_published_branches() -> TestResult {
        let tmp = TempDir::new()?;
        let mut driver = MockWorktreeDriver::new(tmp.path().to_path_buf());
        driver.fail_publish_on_branch = Some("prometheon/run-run-pub-/branch_b".to_owned());
        let worktrees = Arc::new(driver);
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |_req, _log_tx, _cancel| async move {
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: "ok".to_owned(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("pub-rollback"),
            name: "Publish Rollback".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_harness("branch_a"),
                make_harness("branch_b"),
            ],
            edges: vec![
                make_edge(
                    "ea",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_a",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "eb",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_b",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let err = coordinator
            .execute_flow(
                RunId::from("run-pub-1234"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await
            .err()
            .ok_or("expected publish failure")?;
        assert!(err.to_string().contains("prometheon/run-run-pub-/branch_b"));
        assert_eq!(
            worktrees.published_branches.lock().await.as_slice(),
            &[(
                "prometheon/run-run-pub-/branch_a".to_owned(),
                "sha:refs/flows/run-pub-1234/branch_a/iter_1".to_owned()
            )]
        );
        assert_eq!(
            worktrees.deleted_branches.lock().await.as_slice(),
            &[(
                "prometheon/run-run-pub-/branch_a".to_owned(),
                "sha:refs/flows/run-pub-1234/branch_a/iter_1".to_owned()
            )]
        );
        let events = sink.events.lock().await;
        assert!(matches!(
            events.last(),
            Some(RunEvent::RunStateChanged {
                status: RunStatus::Failed,
                ..
            })
        ));
        Ok(())
    }

    #[tokio::test]
    async fn conditional_edges_route_matching_branch_and_default_fallback() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            |req, _log_tx, _cancel| async move {
                tokio::fs::write(&req.log_file, "ok\n").await?;
                let verdict = if req.node_id.as_str() == "producer" {
                    "needs_fix"
                } else {
                    "done"
                };
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 5,
                        output_tokens: 5,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(serde_json::json!({ "verdict": verdict })),
                    stdout_text: verdict.to_owned(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: sink,
            },
        );

        let mut e_approved = make_edge(
            "e_approved",
            "producer",
            ports::HARNESS_OUT_RESULT,
            "on_approved",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        e_approved.when = Some("verdict == 'approved'".to_owned());

        let mut e_default = make_edge(
            "e_default",
            "producer",
            ports::HARNESS_OUT_RESULT,
            "on_default",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        e_default.is_default = Some(true);

        let graph = FlowGraph {
            id: FlowId::from("conditional-edges"),
            name: "Conditional Edges".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("start", NodeKind::Start {}),
                make_harness("producer"),
                make_harness("on_approved"),
                make_harness("on_default"),
                make_node("end", NodeKind::End {}),
            ],
            edges: vec![
                make_edge(
                    "e_start",
                    "start",
                    ports::START_OUT,
                    "producer",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                e_approved,
                e_default,
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-cond-edges"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("on_approved"))
                .map(|s| s.status),
            Some(NodeRunStatus::Skipped)
        );
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("on_default"))
                .map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        Ok(())
    }

    #[tokio::test]
    async fn loop_exit_when_evaluates_only_at_end_of_round_after_body_nodes_finish() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            |req, _log_tx, _cancel| async move {
                tokio::fs::write(&req.log_file, "ok\n").await?;
                let payload = if req.node_id.as_str() == "step_a" {
                    serde_json::json!({ "verdict": "approved" })
                } else {
                    serde_json::json!({ "finalized": true })
                };
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 4,
                        output_tokens: 4,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(payload),
                    stdout_text: "ok".to_owned(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: sink,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("loop-exit-when"),
            name: "Loop exit_when".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("start", NodeKind::Start {}),
                make_node(
                    "loop_ctrl",
                    NodeKind::LoopController {
                        policy: LoopPolicy {
                            max_iterations: nz(4),
                            max_duration_ms: None,
                            max_loop_tokens: None,
                            max_run_tokens: None,
                            break_on_quota_warning: false,
                            until_data: Vec::new(),
                            exit_when: Some("output.verdict == 'approved'".to_owned()),
                        },
                    },
                ),
                make_harness("step_a"),
                make_harness("step_b"),
                make_harness("after_loop"),
                make_node("end", NodeKind::End {}),
            ],
            edges: vec![
                make_edge(
                    "e_in",
                    "start",
                    ports::START_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "step_a",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_ab",
                    "step_a",
                    ports::HARNESS_OUT_RESULT,
                    "step_b",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back_a",
                    "step_a",
                    ports::HARNESS_OUT_RESULT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_exit",
                    "loop_ctrl",
                    ports::LOOP_EXIT,
                    "after_loop",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-loop-exit-when"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        let loop_snap = report
            .nodes
            .get(&NodeId::from("loop_ctrl"))
            .ok_or("missing loop_ctrl")?;
        assert_eq!(loop_snap.iteration, 1);
        assert_eq!(
            loop_snap.break_reason,
            Some(BreakReason::DataConditionMet { predicate_index: 0 })
        );
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("step_b"))
                .map(|s| (s.status, s.iteration)),
            Some((NodeRunStatus::Succeeded, 1))
        );
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("after_loop"))
                .map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        Ok(())
    }

    /// A loop whose loop-back asks a condition ends as met in the first round that holds it
    /// back, in round 1 or in round 2, and hands on that round's answer, not the loop's input.
    #[tokio::test]
    async fn a_loop_ends_as_met_in_the_round_its_conditional_loop_back_holds_back() -> TestResult {
        for open_rounds in [0_usize, 1] {
            let tmp = TempDir::new()?;
            let calls = Arc::new(AtomicUsize::new(0));
            let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
                let round = calls.fetch_add(1, Ordering::SeqCst);
                async move {
                    tokio::fs::write(&req.log_file, "ok\n").await?;
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: Some(json!({ "open": round < open_rounds, "round": round })),
                        stdout_text: "ok".to_owned(),
                        captured_files: Vec::new(),
                    })
                }
            }));
            let coordinator = FlowCoordinator::new(
                CoordinatorConfig::default(),
                CoordinatorServices {
                    worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                    asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                    harness_adapter: harness,
                    event_sink: Arc::new(NoopEventSink),
                },
            );
            let policy = LoopPolicy {
                max_iterations: nz(4),
                max_duration_ms: None,
                max_loop_tokens: None,
                max_run_tokens: None,
                break_on_quota_warning: false,
                until_data: Vec::new(),
                exit_when: None,
            };
            let mut back = make_edge(
                "e_back",
                "step_a",
                ports::HARNESS_OUT_RESULT,
                "loop_ctrl",
                ports::LOOP_FEEDBACK,
                EdgeKind::LoopBack,
            );
            back.when = Some("output.open == true".to_owned());
            let graph = FlowGraph {
                id: FlowId::from("conditional-loop-back"),
                name: "Conditional loop-back".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node("start", NodeKind::Start {}),
                    make_node("loop_ctrl", NodeKind::LoopController { policy }),
                    make_harness("step_a"),
                    make_harness("after_loop"),
                ],
                edges: vec![
                    make_edge(
                        "e_in",
                        "start",
                        ports::START_OUT,
                        "loop_ctrl",
                        ports::LOOP_IN,
                        EdgeKind::Forward,
                    ),
                    make_edge(
                        "e_cont",
                        "loop_ctrl",
                        ports::LOOP_CONTINUE,
                        "step_a",
                        ports::HARNESS_IN_FEEDBACK,
                        EdgeKind::Forward,
                    ),
                    back,
                    make_edge(
                        "e_exit",
                        "loop_ctrl",
                        ports::LOOP_EXIT,
                        "after_loop",
                        ports::HARNESS_IN_FEEDBACK,
                        EdgeKind::Forward,
                    ),
                ],
                ui_meta: None,
            };
            let run = RunId::from("run-conditional-loop-back");
            let (ws, cancel) = (WorkspacePaths::of(tmp.path()), CancellationToken::new());
            let report = coordinator.execute_flow(run, ws, graph, cancel).await?;
            assert_eq!(report.status, RunStatus::Succeeded);
            let node = |id: &str| report.nodes.get(&NodeId::from(id)).ok_or("missing node");
            let (looped, step_a) = (node("loop_ctrl")?, node("step_a")?);
            let rounds = u32::try_from(open_rounds + 1)?;
            assert_eq!((looped.iteration, step_a.iteration), (rounds, rounds));
            assert_eq!(
                looped.break_reason,
                Some(BreakReason::DataConditionMet { predicate_index: 0 })
            );
            let port = |p: &str| PortId::from(p);
            assert_eq!(
                looped.outputs.get(&port(ports::LOOP_EXIT)),
                step_a.outputs.get(&port(ports::HARNESS_OUT_RESULT))
            );
            assert_eq!(node("after_loop")?.status, NodeRunStatus::Succeeded);
        }
        Ok(())
    }

    /// What the session was given reaches every node's request and every condition's context.
    #[tokio::test]
    async fn the_values_a_session_was_given_reach_each_node_and_each_condition() -> TestResult {
        let given = BTreeMap::from([("way".to_owned(), "picture".to_owned())]);
        let answer = FlowValue::Json(json!({ "open": true }));
        let edge_ctx = with_given(
            crate::expr::build_eval_context(&answer, None, None, 1, None),
            &given,
        );
        assert_eq!(
            edge_ctx[flow_contracts::GIVEN_ROOT],
            json!({ "way": "picture" })
        );
        assert_eq!(edge_ctx["output"], json!({ "open": true }));

        struct GivenProbe(Arc<Mutex<Vec<BTreeMap<String, String>>>>);
        #[async_trait]
        impl NodeExecutor for GivenProbe {
            async fn execute(
                &self,
                req: NodeExecutionRequest,
            ) -> ContractResult<NodeExecutionResult> {
                self.0.lock().await.push(req.given);
                Ok(NodeExecutionResult::default())
            }
        }
        let tmp = TempDir::new()?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let probe: Arc<dyn NodeExecutor> = Arc::new(GivenProbe(Arc::clone(&seen)));
        let no_agent = Arc::new(ScriptedHarnessAdapter::new(|_, _, _| async {
            Err(ContractError::Other("no agent runs here".to_owned()))
        }));
        let coordinator = FlowCoordinator::with_custom_executors(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: no_agent,
                event_sink: Arc::new(NoopEventSink),
            },
            |registry, _| {
                registry.register(crate::executors::NodeKindKey::Agent, probe);
            },
        );
        let graph = FlowGraph {
            id: FlowId::from("given"),
            name: "Given".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("start", NodeKind::Start {}),
                make_harness("maker"),
            ],
            edges: vec![make_edge(
                "e_in",
                "start",
                ports::START_OUT,
                "maker",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            )],
            ui_meta: Some(flow_contracts::FlowGraphUiMeta {
                given: Some(given.clone()),
                ..Default::default()
            }),
        };
        let (ws, cancel) = (WorkspacePaths::of(tmp.path()), CancellationToken::new());
        let report =
            (coordinator.execute_flow(RunId::from("run-given"), ws, graph, cancel)).await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(*seen.lock().await, vec![given]);
        Ok(())
    }

    /// A coordinator whose every node answers `text`, and `json` on its `result` port.
    fn answering_coordinator(
        tmp: &Path,
        text: &str,
        json: Option<serde_json::Value>,
    ) -> FlowCoordinator {
        let text = text.to_owned();
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
            let (text, json) = (text.clone(), json.clone());
            async move {
                tokio::fs::write(&req.log_file, "ok\n").await?;
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: json,
                    stdout_text: text,
                    captured_files: Vec::new(),
                })
            }
        }));
        FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(NoopEventSink),
            },
        )
    }

    #[tokio::test]
    async fn loop_exit_when_approved_ends_on_a_checker_that_approves() -> TestResult {
        let envelope = json!({"type": "result", "result": "approved\nAll tests pass."});
        for (text, json, rounds, reason) in [
            (
                "approved\nAll tests pass.",
                None,
                1,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (
                "approved\nAll tests pass.",
                Some(envelope.clone()),
                1,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (
                "rejected: the login test fails",
                None,
                3,
                BreakReason::MaxIterationsReached,
            ),
            (
                "**Approved**",
                None,
                1,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (
                "Ok, but the login test fails",
                None,
                3,
                BreakReason::MaxIterationsReached,
            ),
            (
                "",
                Some(envelope.clone()),
                3,
                BreakReason::MaxIterationsReached,
            ),
        ] {
            let tmp = TempDir::new()?;
            let graph = FlowGraph {
                id: FlowId::from("loop-approved"),
                name: "Loop approved".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node("start", NodeKind::Start {}),
                    make_node(
                        "loop_ctrl",
                        NodeKind::LoopController {
                            policy: LoopPolicy {
                                max_iterations: nz(3),
                                max_duration_ms: None,
                                max_loop_tokens: None,
                                max_run_tokens: None,
                                break_on_quota_warning: false,
                                until_data: Vec::new(),
                                exit_when: Some("approved == true".to_owned()),
                            },
                        },
                    ),
                    make_harness("check"),
                    make_node("end", NodeKind::End {}),
                ],
                edges: vec![
                    make_edge(
                        "e_in",
                        "start",
                        ports::START_OUT,
                        "loop_ctrl",
                        ports::LOOP_IN,
                        EdgeKind::Forward,
                    ),
                    make_edge(
                        "e_cont",
                        "loop_ctrl",
                        ports::LOOP_CONTINUE,
                        "check",
                        ports::HARNESS_IN_FEEDBACK,
                        EdgeKind::Forward,
                    ),
                    make_edge(
                        "e_back",
                        "check",
                        ports::HARNESS_OUT_TEXT,
                        "loop_ctrl",
                        ports::LOOP_FEEDBACK,
                        EdgeKind::LoopBack,
                    ),
                ],
                ui_meta: None,
            };
            let report = answering_coordinator(tmp.path(), text, json.clone())
                .execute_flow(
                    RunId::from("run-loop-approved"),
                    WorkspacePaths::of(tmp.path()),
                    graph,
                    CancellationToken::new(),
                )
                .await?;
            let snap = report
                .nodes
                .get(&NodeId::from("loop_ctrl"))
                .ok_or("missing loop_ctrl")?;
            assert_eq!(
                (snap.iteration, snap.break_reason.clone()),
                (rounds, Some(reason)),
                "{text:?} / {json:?}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn router_when_approved_takes_its_route() -> TestResult {
        let tmp = TempDir::new()?;
        let envelope = json!({"type": "result", "result": "approved"});
        let coordinator = answering_coordinator(tmp.path(), "approved\nShip it.", Some(envelope));
        let mut ship = make_edge(
            "e_ship",
            "check",
            ports::HARNESS_OUT_RESULT,
            "ship",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        ship.when = Some("approved == true".to_owned());
        let mut fix = make_edge(
            "e_fix",
            "check",
            ports::HARNESS_OUT_RESULT,
            "fix",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        fix.is_default = Some(true);
        let graph = FlowGraph {
            id: FlowId::from("router-approved"),
            name: "Router approved".to_owned(),
            description: String::new(),
            nodes: vec![
                make_harness("check"),
                make_harness("ship"),
                make_harness("fix"),
            ],
            edges: vec![ship, fix],
            ui_meta: None,
        };
        let report = coordinator
            .execute_flow(
                RunId::from("run-router-approved"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        let status = |id: &str| report.nodes.get(&NodeId::from(id)).map(|s| s.status);
        assert_eq!(
            (status("ship"), status("fix")),
            (Some(NodeRunStatus::Succeeded), Some(NodeRunStatus::Skipped))
        );
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Session run controls: pause-drain, stop now and guard limits
    // -----------------------------------------------------------------------

    /// Each node reports that it started, then waits for a release permit (and spends
    /// `tokens`) or for its cancellation.
    fn waiting_harness(
        started: mpsc::UnboundedSender<NodeId>,
        release: Arc<Semaphore>,
        tokens: u64,
    ) -> Arc<ScriptedHarnessAdapter> {
        Arc::new(ScriptedHarnessAdapter::new(move |req, _, cancel| {
            let (started, release) = (started.clone(), Arc::clone(&release));
            async move {
                let _ = started.send(req.node_id.clone());
                tokio::select! {
                    () = cancel.cancelled() => Err(ContractError::Cancelled),
                    permit = release.acquire_owned() => {
                        permit.map_err(|e| ContractError::Other(e.to_string()))?.forget();
                        Ok(HarnessOutcome {
                            exit_code: 0,
                            token_usage: TokenUsage { input_tokens: tokens, output_tokens: 0 },
                            quota_status: QuotaStatus::Healthy,
                            stdout_json: None,
                            stdout_text: String::new(),
                            captured_files: Vec::new(),
                        })
                    }
                }
            }
        }))
    }

    /// `a` and `c` both start from the workspace; `b` follows `a`.
    fn session_setup(
        tmp: &Path,
        harness: Arc<dyn HarnessAdapter>,
        max_concurrency: usize,
    ) -> (FlowCoordinator, FlowGraph) {
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(NoopEventSink),
            },
        );
        let ws = |id: &str, from: &str, port: &str, to: &str| {
            make_edge(
                id,
                from,
                port,
                to,
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            )
        };
        let graph = FlowGraph {
            id: FlowId::from("session-run"),
            name: "Session Run".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp)),
                    },
                ),
                make_harness("a"),
                make_harness("b"),
                make_harness("c"),
            ],
            edges: vec![
                ws("e_a", "input_ws", ports::INPUT_OUT, "a"),
                ws("e_c", "input_ws", ports::INPUT_OUT, "c"),
                ws("e_b", "a", ports::HARNESS_OUT_WORKSPACE, "b"),
            ],
            ui_meta: None,
        };
        (coordinator, graph)
    }

    fn controls(limits: SessionGuardLimits, probe: Option<Arc<dyn CutRunProbe>>) -> RunControls {
        RunControls {
            session_id: SessionId::new("ses_1"),
            stop_now: CancellationToken::new(),
            pause_drain: CancellationToken::new(),
            guard_limits: limits,
            cut_probe: probe,
            breakpoints: None,
        }
    }

    struct FakeProbe {
        seen: Mutex<Vec<CutNode>>,
    }

    #[async_trait]
    impl CutRunProbe for FakeProbe {
        async fn cut_details(&self, node: &CutNode) -> CutDetails {
            self.seen.lock().await.push(node.clone());
            CutDetails {
                cli_session_id: Some(format!("cli-{}", node.node_id)),
                patch_asset_hash: None,
            }
        }
    }

    #[tokio::test]
    async fn pause_drain_lets_the_running_node_finish_and_starts_nothing_new() -> TestResult {
        let tmp = TempDir::new()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let release = Arc::new(Semaphore::new(0));
        let harness = waiting_harness(tx, Arc::clone(&release), 7);
        // One slot: the second root node waits for it and is held back by the drain.
        let (coordinator, graph) = session_setup(tmp.path(), harness, 1);
        let ctl = controls(SessionGuardLimits::default(), None);
        let drain = ctl.pause_drain.clone();
        let trigger = tokio::spawn(async move {
            let first = rx.recv().await;
            drain.cancel();
            tokio::time::sleep(Duration::from_millis(30)).await;
            release.add_permits(8);
            (first, rx)
        });
        let end = coordinator
            .execute_session_run(
                RunId::from("run-drain"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &ctl,
            )
            .await?;
        let (first, mut rx) = trigger.await?;
        let first = first.ok_or("no node started")?;
        assert!(rx.try_recv().is_err(), "a node started after the pause");
        let RunEnd::Drained {
            nodes,
            total_tokens,
            limit,
        } = end
        else {
            panic!("expected a drained run, got {end:?}");
        };
        assert_eq!((total_tokens.total(), limit), (7, None));
        for (id, node) in &nodes {
            let want = if id == &first {
                NodeRunStatus::Succeeded
            } else if id.as_str() == "input_ws" {
                continue;
            } else {
                NodeRunStatus::Pending
            };
            assert_eq!(node.status, want, "{id}");
        }
        Ok(())
    }

    /// One place in the daemon-wide line for the whole run.
    struct OnePlacePool(Arc<Semaphore>);

    #[async_trait]
    impl ExecutionPermitPool for OnePlacePool {
        async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit> {
            let place = Arc::clone(&self.0)
                .acquire_owned()
                .await
                .map_err(|e| ContractError::Other(e.to_string()))?;
            Ok(ExecutionPermit::granted(req.lane, Duration::ZERO, place))
        }
    }

    #[tokio::test]
    async fn pause_drain_takes_a_node_waiting_in_line_out_and_it_never_starts() -> TestResult {
        let tmp = TempDir::new()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let release = Arc::new(Semaphore::new(0));
        let waits = Arc::new(QueueWaits::default());
        // Both roots get a branch, but only one gets the daemon's single place.
        let harness = Arc::new(PermitGatedHarness {
            inner: waiting_harness(tx, Arc::clone(&release), 7),
            pool: Arc::new(OnePlacePool(Arc::new(Semaphore::new(1)))),
            session_id: None,
            top_session_id: None,
            bypass: None,
            nodes: BTreeMap::new(),
            waits: Arc::clone(&waits),
        });
        let (coordinator, graph) = session_setup(tmp.path(), harness, 2);
        let coordinator = coordinator.with_queue_waits(waits);
        let ctl = controls(SessionGuardLimits::default(), None);
        let drain = ctl.pause_drain.clone();
        let trigger = tokio::spawn(async move {
            let first = rx.recv().await;
            drain.cancel();
            tokio::time::sleep(Duration::from_millis(30)).await;
            // The first node finishes and gives its place back: nobody in line takes it.
            release.add_permits(8);
            (first, rx)
        });
        let end = coordinator
            .execute_session_run(
                RunId::from("run-drain-line"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &ctl,
            )
            .await?;
        let (first, mut rx) = trigger.await?;
        let first = first.ok_or("no node started")?;
        assert!(
            rx.try_recv().is_err(),
            "a node waiting in line started after the pause"
        );
        let RunEnd::Drained { nodes, .. } = end else {
            panic!("expected a drained run, got {end:?}");
        };
        for (id, node) in nodes.iter().filter(|(id, _)| id.as_str() != "input_ws") {
            let want = if id == &first {
                NodeRunStatus::Succeeded
            } else {
                NodeRunStatus::Pending
            };
            assert_eq!(node.status, want, "{id}");
        }
        Ok(())
    }

    /// A flow step's child as the daemon's runner reports it: its head in the folder the step
    /// was handed. With `drain` the parent's pause comes first and the child settles paused.
    struct ChildRunner {
        drain: Option<CancellationToken>,
    }

    #[async_trait]
    impl flow_contracts::SubFlowRunner for ChildRunner {
        async fn run_subflow(
            &self,
            req: flow_contracts::SubFlowRunRequest,
            _: CancellationToken,
        ) -> ContractResult<flow_contracts::SubFlowRunOutcome> {
            let (_, handed) = (req.workspace_inputs.first()).ok_or(ContractError::Cancelled)?;
            let head = GitSnapshot {
                commit_sha: "child_head".to_owned(),
                ..handed.clone()
            };
            if let Some(drain) = &self.drain {
                drain.cancel();
            }
            let status = match self.drain {
                Some(_) => flow_contracts::SessionStatus::Paused,
                None => flow_contracts::SessionStatus::Completed,
            };
            Ok(flow_contracts::SubFlowRunOutcome {
                child_session_id: SessionId::new("ses_child"),
                attempt: NonZeroU32::MIN,
                status,
                reason: None,
                outputs: BTreeMap::new(),
                heads: vec![head],
            })
        }
    }

    /// Hands each node its key, as the daemon does for a session's unit.
    struct Keyed(Arc<dyn NodeExecutor>);

    #[async_trait]
    impl NodeExecutor for Keyed {
        async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
            let scope = flow_contracts::RunKeyScope {
                session_id: SessionId::new("ses_1"),
                round: 1,
                turn_id: flow_contracts::TurnId("trn_1".to_owned()),
                card_id: None,
                revision: NonZeroU32::MIN,
            };
            let (node_id, iteration) = (req.node.id.clone(), req.iteration);
            let key = flow_contracts::RunKey {
                scope,
                node_id,
                iteration,
            };
            self.0.execute(req.with_run_key(Some(key))).await
        }
    }

    /// An asset worker's checkpoint that a code node writing into the folder takes in (with a
    /// text output, as the SVG-to-PNG step) travels on in the code node's: it is never lost.
    #[test]
    fn a_writing_code_node_of_any_output_carries_the_work_it_was_handed() {
        let render = NodeKind::Code {
            language: flow_contracts::CodeLanguage::Shell,
            script: "true".to_owned(),
            output_kind: flow_contracts::OutputKind::Text,
            writes_code: true,
            timeout_secs: 60,
            env_names: Vec::new(),
            reviewed: true,
            data_fields: None,
        };
        let ws = ports::HARNESS_OUT_WORKSPACE;
        let graph = FlowGraph {
            id: FlowId::from("assets"),
            name: "Assets".to_owned(),
            description: String::new(),
            nodes: vec![make_harness("maker"), make_node("render", render)],
            edges: vec![make_edge(
                "e_ws",
                "maker",
                ws,
                "render",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };
        let snap = |id: &str, commit: &str| {
            let outputs = BTreeMap::from([(
                PortId::from(ws),
                FlowValue::Workspace(GitSnapshot {
                    repo_root: PathBuf::from("/ws"),
                    commit_sha: commit.to_owned(),
                    hidden_ref: format!("refs/flows/run/{id}/iter_1"),
                    diff_asset: None,
                    folder_heads: None,
                }),
            )]);
            let snapshot = NodeExecutionSnapshot {
                node_id: NodeId::from(id),
                status: NodeRunStatus::Succeeded,
                iteration: 1,
                token_usage: TokenUsage::default(),
                quota_status: QuotaStatus::Healthy,
                break_reason: None,
                outputs,
                log_asset: None,
                error: None,
                composed_prompt: None,
            };
            (NodeId::from(id), snapshot)
        };
        let nodes = BTreeMap::from([snap("maker", "maker_1"), snap("render", "render_1")]);
        let got = compute_result_branches(&RunId::from("run-assets-01"), &graph, &nodes);
        let want = RunResultBranch {
            node_id: NodeId::from("render"),
            branch: "prometheon/run-run-asse".to_owned(),
            commit: "render_1".to_owned(),
            folder_id: None,
        };
        assert_eq!(got, [want]);
    }

    /// A flow step is one more executor: its child's head is published like an agent's work,
    /// and after the parent's pause the step waits to run again instead of being cut.
    #[tokio::test]
    async fn a_flow_step_publishes_its_child_head_or_waits_after_a_pause() -> TestResult {
        for paused in [false, true] {
            let tmp = TempDir::new()?;
            let waits = Arc::new(QueueWaits::default());
            let ctl = controls(SessionGuardLimits::default(), None);
            let runner = Arc::new(ChildRunner {
                drain: paused.then(|| ctl.pause_drain.clone()),
            });
            let step =
                crate::executors::SubFlowExecutor::new(runner).with_queue_waits(Arc::clone(&waits));
            let no_agent = Arc::new(ScriptedHarnessAdapter::new(|_, _, _| async {
                Err(ContractError::Other("no agent runs here".to_owned()))
            }));
            let coordinator = FlowCoordinator::with_custom_executors(
                CoordinatorConfig::default(),
                CoordinatorServices {
                    worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                    asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                    harness_adapter: no_agent,
                    event_sink: Arc::new(NoopEventSink),
                },
                |registry, _| {
                    let step: Arc<dyn NodeExecutor> = Arc::new(Keyed(Arc::new(step)));
                    registry.register(crate::executors::NodeKindKey::SubFlow, step);
                },
            )
            .with_queue_waits(waits);
            let art = NodeKind::SubFlow {
                flow_id: FlowId::from("flw_art"),
                pinned_version: None,
                output_kind: flow_contracts::OutputKind::Code,
                input_template: None,
                given_bindings: None,
                folder_access: None,
                yolo: None,
                limits: None,
                skip_spec_if_card_is_spec: None,
            };
            let base = FlowValue::Workspace(base_workspace_snapshot(tmp.path()));
            let graph = FlowGraph {
                id: FlowId::from("parent"),
                name: "Parent".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node("input_ws", NodeKind::Input { value: base }),
                    make_node("art", art),
                ],
                edges: vec![make_edge(
                    "e_ws",
                    "input_ws",
                    ports::INPUT_OUT,
                    "art",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                )],
                ui_meta: None,
            };
            let ws = WorkspacePaths::of(tmp.path());
            let run = RunId::from("run-step-0001");
            let end = coordinator
                .execute_session_run(run, ws, graph, &ctl)
                .await?;
            let art = NodeId::from("art");
            match end {
                RunEnd::Finished(report) if !paused => {
                    // A session's run publishes no branch (CHANGES-06B): the record names the
                    // child's head only, and the session puts it on its own branch.
                    let want = RunResultBranch {
                        node_id: art,
                        branch: String::new(),
                        commit: "child_head".to_owned(),
                        folder_id: None,
                    };
                    assert_eq!(report.result_branches, [want]);
                    assert_eq!(report.total_tokens, TokenUsage::default());
                }
                RunEnd::Drained { nodes, .. } if paused => {
                    let status = nodes.get(&art).map(|n| n.status);
                    assert_eq!(status, Some(NodeRunStatus::Pending));
                }
                other @ (RunEnd::Finished(_) | RunEnd::Drained { .. } | RunEnd::Cut { .. }) => {
                    panic!("paused {paused}: {other:?}")
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn stop_now_cuts_running_nodes_into_resumable_records() -> TestResult {
        let tmp = TempDir::new()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let harness = waiting_harness(tx, Arc::new(Semaphore::new(0)), 0);
        let (coordinator, graph) = session_setup(tmp.path(), harness, 2);
        let probe = Arc::new(FakeProbe {
            seen: Mutex::new(Vec::new()),
        });
        let ctl = controls(
            SessionGuardLimits::default(),
            Some(Arc::clone(&probe) as Arc<dyn CutRunProbe>),
        );
        let stop = ctl.stop_now.clone();
        let trigger = tokio::spawn(async move {
            let _ = rx.recv().await;
            let _ = rx.recv().await;
            stop.cancel();
        });
        let end = coordinator
            .execute_session_run(
                RunId::from("run-stop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &ctl,
            )
            .await?;
        trigger.await?;
        let RunEnd::Cut {
            cut_runs, limit, ..
        } = end
        else {
            panic!("expected a cut run, got {end:?}");
        };
        assert_eq!(limit, None);
        let mut got: Vec<_> = cut_runs
            .iter()
            .map(|c| {
                (
                    c.node_id.as_str(),
                    c.session_id.0.as_str(),
                    c.attempt.get(),
                    c.cli_session_id.as_deref(),
                    c.cut_reason,
                )
            })
            .collect();
        got.sort_by_key(|row| row.0);
        assert_eq!(
            got,
            [
                ("a", "ses_1", 1, Some("cli-a"), CutRunReason::UserStop),
                ("c", "ses_1", 1, Some("cli-c"), CutRunReason::UserStop),
            ]
        );
        // The probe saw each cut node while its worktree was still leased.
        assert!(probe.seen.lock().await.iter().all(|n| n.worktree.is_some()));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn guard_limits_cut_the_run_at_the_token_and_time_caps() -> TestResult {
        // (limits, nodes let finish once both roots run, limit reached, reasons of the cuts)
        let cases = [
            (
                SessionGuardLimits {
                    max_tokens: Some(15),
                    ..SessionGuardLimits::default()
                },
                1,
                LimitKind::TokenBudget,
                vec![CutRunReason::TokenBudget],
            ),
            (
                SessionGuardLimits {
                    max_duration_ms: Some(40),
                    ..SessionGuardLimits::default()
                },
                0,
                LimitKind::WallClock,
                vec![CutRunReason::Timeout, CutRunReason::Timeout],
            ),
        ];
        for (limits, permits, want_limit, want_cuts) in cases {
            let tmp = TempDir::new()?;
            let (tx, mut rx) = mpsc::unbounded_channel();
            let release = Arc::new(Semaphore::new(0));
            let harness = waiting_harness(tx, Arc::clone(&release), 15);
            let (coordinator, graph) = session_setup(tmp.path(), harness, 2);
            let ctl = controls(limits, None);
            tokio::spawn(async move {
                let _ = rx.recv().await;
                let _ = rx.recv().await;
                release.add_permits(permits);
            });
            let end = tokio::time::timeout(
                Duration::from_secs(5),
                coordinator.execute_session_run(
                    RunId::from("run-guard"),
                    WorkspacePaths::of(tmp.path()),
                    graph,
                    &ctl,
                ),
            )
            .await??;
            let RunEnd::Cut {
                cut_runs, limit, ..
            } = end
            else {
                panic!("expected a cut run, got {end:?}");
            };
            assert_eq!(limit, Some(want_limit));
            let reasons: Vec<_> = cut_runs.iter().map(|c| c.cut_reason).collect();
            assert_eq!(reasons, want_cuts, "{want_limit:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn checkpoint_resume_skips_finished_nodes_and_hands_cut_nodes_their_continuation()
    -> TestResult {
        let tmp = TempDir::new()?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
            let log = Arc::clone(&log);
            async move {
                let continuation = req.inputs.get(&PortId::from(CONTINUATION_PORT)).cloned();
                log.lock().await.push((req.node_id.clone(), continuation));
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: String::new(),
                    captured_files: Vec::new(),
                })
            }
        }));
        let (coordinator, graph) = session_setup(tmp.path(), harness, 2);
        let done = |id: &str, port: &str| NodeExecutionSnapshot {
            node_id: NodeId::from(id),
            status: NodeRunStatus::Succeeded,
            iteration: 1,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            break_reason: None,
            outputs: BTreeMap::from([(
                PortId::from(port),
                FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
            )]),
            log_asset: None,
            error: None,
            composed_prompt: None,
        };
        let resume = NodeContinuationMode::ResumeCliSession {
            cli_session_id: "cli-c".to_owned(),
            recovery_brief: "continue".to_owned(),
        };
        // `input_ws` and `a` finished before the stop; `c` was cut; `b` never started.
        let checkpoint = RunCheckpoint {
            completed: BTreeMap::from([
                (NodeId::from("input_ws"), done("input_ws", ports::INPUT_OUT)),
                (NodeId::from("a"), done("a", ports::HARNESS_OUT_WORKSPACE)),
            ]),
            continuations: BTreeMap::from([(NodeId::from("c"), resume.clone())]),
        };
        let end = coordinator
            .execute_flow_from_checkpoint(
                RunId::from("run-resume"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &controls(SessionGuardLimits::default(), None),
                &checkpoint,
            )
            .await?;
        let RunEnd::Finished(report) = end else {
            panic!("expected a finished run, got {end:?}");
        };
        let mut ran = seen.lock().await.clone();
        ran.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(
            ran,
            [
                (NodeId::from("b"), None),
                (
                    NodeId::from("c"),
                    Some(FlowValue::Json(serde_json::to_value(&resume)?))
                ),
            ]
        );
        assert!(
            report
                .nodes
                .values()
                .all(|n| n.status == NodeRunStatus::Succeeded)
        );
        Ok(())
    }

    fn ok_outcome(json: serde_json::Value) -> HarnessOutcome {
        HarnessOutcome {
            exit_code: 0,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            stdout_json: Some(json),
            stdout_text: String::new(),
            captured_files: Vec::new(),
        }
    }

    #[tokio::test]
    async fn live_branch_cap_two_bounds_worktrees_and_running_nodes_of_a_wide_fan_out() -> TestResult
    {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());
        let (active, max_active) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (finished, max_open_worktrees) =
            (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let harness = {
            let (active, max_active) = (Arc::clone(&active), Arc::clone(&max_active));
            let (finished, max_open) = (Arc::clone(&finished), Arc::clone(&max_open_worktrees));
            let worktrees = Arc::clone(&worktrees);
            Arc::new(ScriptedHarnessAdapter::new(move |_req, _log, _cancel| {
                let (active, max_active) = (Arc::clone(&active), Arc::clone(&max_active));
                let (finished, max_open) = (Arc::clone(&finished), Arc::clone(&max_open));
                let worktrees = Arc::clone(&worktrees);
                async move {
                    max_active
                        .fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    // Worktrees created for nodes that have not finished yet.
                    let created = worktrees.acquires.lock().await.len();
                    max_open.fetch_max(
                        created.saturating_sub(finished.load(Ordering::SeqCst)),
                        Ordering::SeqCst,
                    );
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    finished.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_outcome(json!({})))
                }
            }))
        };
        let (cap_tx, cap_rx) = watch::channel(2_usize);
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: usize::MAX,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        )
        .with_live_branch_cap(cap_rx);
        let branches: Vec<String> = (0..6).map(|i| format!("branch_{i}")).collect();
        let mut nodes = vec![make_node(
            "input_ws",
            NodeKind::Input {
                value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
            },
        )];
        nodes.extend(branches.iter().map(|b| make_harness(b)));
        let edges = (branches.iter())
            .map(|b| {
                make_edge(
                    &format!("e_{b}"),
                    "input_ws",
                    ports::INPUT_OUT,
                    b,
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                )
            })
            .collect();
        let graph = FlowGraph {
            id: FlowId::from("wide"),
            name: "Wide".to_owned(),
            description: String::new(),
            nodes,
            edges,
            ui_meta: None,
        };
        let report = coordinator
            .execute_flow(
                RunId::from("run-wide"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        drop(cap_tx);

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(max_active.load(Ordering::SeqCst), 2);
        assert!(max_open_worktrees.load(Ordering::SeqCst) <= 2);
        assert_eq!(worktrees.acquires.lock().await.len(), 6);
        let mut running = BTreeSet::new();
        let mut max_running = 0;
        for event in sink.events.lock().await.iter() {
            if let RunEvent::NodeStateChanged {
                node_id, status, ..
            } = event
                && node_id.as_str().starts_with("branch_")
            {
                if *status == NodeRunStatus::Running {
                    running.insert(node_id.clone());
                } else {
                    running.remove(node_id);
                }
                max_running = max_running.max(running.len());
            }
        }
        assert_eq!(max_running, 2, "never more than 2 nodes Running at once");
        Ok(())
    }

    /// Lets every node in after `delay` in line.
    struct SlowPool(Duration);

    #[async_trait]
    impl ExecutionPermitPool for SlowPool {
        async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit> {
            tokio::time::sleep(self.0).await;
            Ok(ExecutionPermit::granted(req.lane, self.0, ()))
        }
    }

    /// Keeps the one-at-a-time tools each request named.
    #[derive(Default)]
    struct NamingPool(Mutex<Vec<Vec<LibraryItemId>>>);

    #[async_trait]
    impl ExecutionPermitPool for NamingPool {
        async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit> {
            self.0.lock().await.push(req.exclusive_items);
            Ok(ExecutionPermit::granted(req.lane, Duration::ZERO, ()))
        }
    }

    #[tokio::test]
    async fn a_node_asks_for_its_place_with_its_one_at_a_time_tools() -> TestResult {
        let pool = Arc::new(NamingPool::default());
        let tools = vec![LibraryItemId::from("lib_x")];
        let facts = NodePermitFacts {
            exclusive_items: tools.clone(),
            ..NodePermitFacts::default()
        };
        let harness = PermitGatedHarness {
            inner: Arc::new(ScriptedHarnessAdapter::new(|_req, _log, _cancel| async {
                Ok(ok_outcome(json!({})))
            })),
            pool: Arc::clone(&pool) as Arc<dyn ExecutionPermitPool>,
            session_id: None,
            top_session_id: None,
            bypass: None,
            nodes: BTreeMap::from([(NodeId::from("a"), facts)]),
            waits: Arc::new(QueueWaits::default()),
        };
        for node in ["a", "b"] {
            let req = HarnessRequest {
                run_id: RunId::from("run_1"),
                node_id: NodeId::from(node),
                iteration: 0,
                harness_id: None,
                command_line: flow_contracts::HarnessCommandLine::default(),
                output_globs: Vec::new(),
                workdir: PathBuf::new(),
                scratch_dir: PathBuf::new(),
                log_file: PathBuf::new(),
                inputs: BTreeMap::new(),
                tool_access: None,
            };
            let (log_tx, _log_rx) = mpsc::channel(4);
            harness
                .execute(req, log_tx, CancellationToken::new())
                .await?;
        }
        assert_eq!(*pool.0.lock().await, vec![tools, Vec::new()]);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_loop_member_waiting_in_line_past_the_timeout_is_not_broken_on_timeout() -> TestResult
    {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());
        let waits = Arc::new(QueueWaits::default());
        let inner = Arc::new(ScriptedHarnessAdapter::new(|_req, _log, _cancel| async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            Ok(ok_outcome(json!({ "done": false })))
        }));
        // Each round waits 150 ms in line, well past the loop's 60 ms timeout.
        let harness = Arc::new(PermitGatedHarness {
            inner,
            pool: Arc::new(SlowPool(Duration::from_millis(150))),
            session_id: None,
            top_session_id: None,
            bypass: None,
            nodes: BTreeMap::new(),
            waits: Arc::clone(&waits),
        });
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        )
        .with_queue_waits(waits);
        let policy = LoopPolicy {
            max_iterations: nz(2),
            max_duration_ms: Some(60),
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/done".to_owned(),
            }],
            exit_when: None,
        };
        let graph = FlowGraph {
            id: FlowId::from("queued-loop"),
            name: "Queued Loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("body"),
            ],
            edges: vec![
                make_edge(
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };
        let report = coordinator
            .execute_flow(
                RunId::from("run-queued-loop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        let Some(loop_snap) = report.nodes.get(&NodeId::from("loop_ctrl")) else {
            panic!("missing loop_ctrl snapshot");
        };
        assert_eq!(
            loop_snap.break_reason,
            Some(BreakReason::MaxIterationsReached),
            "both rounds ran: the time in line did not count"
        );
        Ok(())
    }

    struct ScriptedBreakpoints {
        decisions: Mutex<VecDeque<BreakpointActionRequest>>,
        hits: Mutex<Vec<(HeldBreakpointState, Option<String>)>>,
    }

    #[async_trait]
    impl BreakpointHandler for ScriptedBreakpoints {
        async fn breakpoint_hit(
            &self,
            held: &HeldBreakpointState,
            refusal: Option<&str>,
        ) -> BreakpointDecision {
            self.hits
                .lock()
                .await
                .push((held.clone(), refusal.map(str::to_owned)));
            let action = self.decisions.lock().await.pop_front();
            BreakpointDecision {
                action: action.unwrap_or(BreakpointActionRequest::ContinueRemovingBreakpoint),
                by: Actor::User,
            }
        }
    }

    /// Runs the held node once its gate opens, or after `delay`.
    struct GatedBreakpoints {
        gate: tokio::sync::Notify,
        delay: Option<Duration>,
        hits: Mutex<Vec<NodeId>>,
    }

    #[async_trait]
    impl BreakpointHandler for GatedBreakpoints {
        async fn breakpoint_hit(
            &self,
            held: &HeldBreakpointState,
            _refusal: Option<&str>,
        ) -> BreakpointDecision {
            self.hits.lock().await.push(held.node_id.clone());
            match self.delay {
                Some(delay) => tokio::time::sleep(delay).await,
                None => self.gate.notified().await,
            }
            BreakpointDecision {
                action: BreakpointActionRequest::Run {
                    brief: None,
                    named_values: None,
                },
                by: Actor::User,
            }
        }
    }

    /// A coordinator whose harness records each prompt it runs and answers `out:<prompt>`.
    fn bp_coordinator(
        tmp: &TempDir,
        ran: &Arc<Mutex<Vec<String>>>,
        sink: &Arc<RecordingEventSink>,
    ) -> FlowCoordinator {
        let ran = Arc::clone(ran);
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log, _cancel| {
            let ran = Arc::clone(&ran);
            async move {
                let prompt = req.command_line.args.join(" ");
                ran.lock().await.push(prompt.clone());
                if prompt == "slow" {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: format!("out:{prompt}"),
                    captured_files: Vec::new(),
                })
            }
        }));
        FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::clone(sink) as Arc<dyn RunEventSink>,
            },
        )
    }

    /// A bound agent: a static brief `B` and the upstream handoff in `{{prompt}}`.
    fn bound_agent(id: &str) -> FlowNode {
        let mut node = make_harness(id);
        if let NodeKind::Harness {
            args_template,
            prompt_template,
            static_vars,
            ..
        } = &mut node.kind
        {
            *args_template = vec!["{{prompt}}".to_owned()];
            *prompt_template = "{{requirement}}: {{prompt}}".to_owned();
            *static_vars = Some(BTreeMap::from([
                ("brief".to_owned(), "B".to_owned()),
                ("requirement".to_owned(), "B".to_owned()),
            ]));
        }
        node
    }

    /// `draft` feeds `first`; `first`'s text feeds `second` when given, else `draft` feeds it too.
    fn bp_graph(first: &str, second: &str, chained: bool) -> FlowGraph {
        let (src, port) = if chained {
            (first, ports::HARNESS_OUT_TEXT)
        } else {
            ("draft", ports::INPUT_OUT)
        };
        FlowGraph {
            id: FlowId::from("bp"),
            name: "Breakpoints".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "draft",
                    NodeKind::Input {
                        value: FlowValue::Text("draft".to_owned()),
                    },
                ),
                bound_agent(first),
                bound_agent(second),
            ],
            edges: vec![
                make_edge(
                    "e1",
                    "draft",
                    ports::INPUT_OUT,
                    first,
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e2",
                    src,
                    port,
                    second,
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        }
    }

    fn bp_plan(target: &str) -> BreakpointPlan {
        use flow_contracts::{OutputContract, SessionId, session_runtime::BreakpointTarget};
        BreakpointPlan {
            session_id: SessionId::from("s1"),
            turn_id: None,
            card_id: None,
            targets: vec![BreakpointTarget::Node {
                node_id: NodeId::from(target),
            }],
            step_mode: false,
            output_contracts: ["h1", "h2", "a", "b"]
                .into_iter()
                .map(|id| {
                    let text = OutputContract::Text {
                        expected_files: Vec::new(),
                    };
                    (NodeId::from(id), text)
                })
                .collect(),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        }
    }

    #[tokio::test]
    async fn breakpoints_show_what_runs_edit_step_and_skip_with_checked_manual_output() -> TestResult
    {
        use flow_contracts::session_runtime::RunOverrideKind;
        let run = |brief: Option<&str>, step: bool| {
            let brief = brief.map(str::to_owned);
            if step {
                BreakpointActionRequest::Step {
                    brief,
                    named_values: None,
                }
            } else {
                BreakpointActionRequest::Run {
                    brief,
                    named_values: None,
                }
            }
        };
        let skip =
            |value: FlowValue| BreakpointActionRequest::SkipWithManualOutput { output: value };
        // (breakpoint, decisions, prompts run, holds, previews, refusals, audits)
        let cases = [
            (
                "h2",
                vec![run(Some("E"), false)],
                vec!["B: draft", "E: out:B: draft"],
                vec!["h2"],
                vec!["B: out:B: draft"],
                0,
                vec![("h2", RunOverrideKind::EditedBrief)],
            ),
            (
                "h1",
                vec![
                    skip(FlowValue::Skip),
                    skip(FlowValue::Text("by hand".to_owned())),
                ],
                vec!["B: by hand"],
                vec!["h1", "h1"],
                vec!["B: draft", "B: draft"],
                1,
                vec![("h1", RunOverrideKind::ManualOutput)],
            ),
            (
                "h1",
                vec![run(None, true), run(None, false)],
                vec!["B: draft", "B: out:B: draft"],
                vec!["h1", "h2"],
                vec!["B: draft", "B: out:B: draft"],
                0,
                vec![],
            ),
        ];
        for (target, decisions, prompts, holds, previews, refusals, audits) in cases {
            let tmp = TempDir::new()?;
            let ran = Arc::new(Mutex::new(Vec::<String>::new()));
            let coordinator = bp_coordinator(&tmp, &ran, &Arc::new(RecordingEventSink::new()));
            let handler = Arc::new(ScriptedBreakpoints {
                decisions: Mutex::new(decisions.into()),
                hits: Mutex::new(Vec::new()),
            });
            let breakpoints = RunBreakpoints {
                plan: bp_plan(target),
                handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
            };
            let report = coordinator
                .execute_flow_with_breakpoints(
                    RunId::from("run-bp"),
                    WorkspacePaths::of(tmp.path()),
                    bp_graph("h1", "h2", true),
                    CancellationToken::new(),
                    Some(breakpoints),
                )
                .await?;
            assert_eq!(report.status, RunStatus::Succeeded);
            assert_eq!(*ran.lock().await, prompts);
            let hits = handler.hits.lock().await;
            let held: Vec<&str> = hits.iter().map(|(h, _)| h.node_id.as_str()).collect();
            assert_eq!(held, holds);
            let shown: Vec<&str> = hits
                .iter()
                .map(|(h, _)| h.resolved_prompt.as_str())
                .collect();
            assert_eq!(shown, previews);
            assert_eq!(hits.iter().filter(|(_, r)| r.is_some()).count(), refusals);
            let got: Vec<(&str, Vec<RunOverrideKind>)> = report
                .override_audits
                .iter()
                .map(|(node, audit)| (node.as_str(), audit.overrides.clone()))
                .collect();
            let want: Vec<(&str, Vec<RunOverrideKind>)> =
                audits.into_iter().map(|(n, k)| (n, vec![k])).collect();
            assert_eq!(got, want);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_held_node_lets_parallel_nodes_finish_and_a_cancel_stops_the_hold() -> TestResult {
        for cancel_while_held in [false, true] {
            let tmp = TempDir::new()?;
            let ran = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = Arc::new(RecordingEventSink::new());
            let coordinator = bp_coordinator(&tmp, &ran, &sink);
            let handler = Arc::new(GatedBreakpoints {
                gate: tokio::sync::Notify::new(),
                delay: None,
                hits: Mutex::new(Vec::new()),
            });
            let cancel = CancellationToken::new();
            let run = coordinator.execute_flow_with_breakpoints(
                RunId::from("run-par"),
                WorkspacePaths::of(tmp.path()),
                bp_graph("a", "b", false),
                cancel.clone(),
                Some(RunBreakpoints {
                    plan: bp_plan("a"),
                    handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
                }),
            );
            let events_for = |events: &[RunEvent], node: &str| -> Vec<NodeRunStatus> {
                events
                    .iter()
                    .filter_map(|event| {
                        if let RunEvent::NodeStateChanged {
                            node_id, status, ..
                        } = event
                            && node_id.as_str() == node
                        {
                            return Some(*status);
                        }
                        None
                    })
                    .collect()
            };
            let drive = async {
                for _ in 0..300 {
                    let events = sink.events.lock().await;
                    if events_for(&events, "b").contains(&NodeRunStatus::Succeeded) {
                        break;
                    }
                    drop(events);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                let events = sink.events.lock().await;
                let seen = (events_for(&events, "b"), events_for(&events, "a"));
                drop(events);
                if cancel_while_held {
                    cancel.cancel();
                } else {
                    handler.gate.notify_one();
                }
                seen
            };
            let (report, (b_events, a_events)) = tokio::join!(run, drive);
            // b is Done while a is still held: a has not even started.
            assert!(b_events.contains(&NodeRunStatus::Succeeded), "{b_events:?}");
            assert!(a_events.is_empty(), "{a_events:?}");
            assert_eq!(*handler.hits.lock().await, vec![NodeId::from("a")]);
            if cancel_while_held {
                assert!(matches!(report, Err(EngineError::Cancelled)));
                assert_eq!(*ran.lock().await, vec!["B: draft"]);
            } else {
                assert_eq!(report?.status, RunStatus::Succeeded);
                assert_eq!(ran.lock().await.len(), 2);
            }
        }
        // A card target holds only one of the nodes that start together.
        use flow_contracts::{CardId, session_runtime::BreakpointTarget};
        let tmp = TempDir::new()?;
        let ran = Arc::new(Mutex::new(Vec::<String>::new()));
        let coordinator = bp_coordinator(&tmp, &ran, &Arc::new(RecordingEventSink::new()));
        let handler = Arc::new(GatedBreakpoints {
            gate: tokio::sync::Notify::new(),
            delay: Some(Duration::from_millis(50)),
            hits: Mutex::new(Vec::new()),
        });
        let mut plan = bp_plan("a");
        plan.card_id = Some(CardId::from("c1"));
        plan.targets = vec![BreakpointTarget::Card {
            card_id: CardId::from("c1"),
        }];
        let report = coordinator
            .execute_flow_with_breakpoints(
                RunId::from("run-card"),
                WorkspacePaths::of(tmp.path()),
                bp_graph("a", "b", false),
                CancellationToken::new(),
                Some(RunBreakpoints {
                    plan,
                    handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
                }),
            )
            .await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(handler.hits.lock().await.len(), 1);
        assert_eq!(ran.lock().await.len(), 2);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn time_held_does_not_count_toward_the_loop_timeout() -> TestResult {
        use flow_contracts::session_runtime::BreakpointTarget;
        let tmp = TempDir::new()?;
        let ran = Arc::new(Mutex::new(Vec::<String>::new()));
        let coordinator = bp_coordinator(&tmp, &ran, &Arc::new(RecordingEventSink::new()));
        let policy = LoopPolicy {
            max_iterations: nz(2),
            max_duration_ms: Some(100),
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let policy_rounds = policy.clone();
        let graph = FlowGraph {
            id: FlowId::from("held-loop"),
            name: "Held loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("body"),
            ],
            edges: vec![
                make_edge(
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };
        let mut plan = bp_plan("body");
        plan.output_contracts.clear();
        let handler = Arc::new(GatedBreakpoints {
            gate: tokio::sync::Notify::new(),
            delay: Some(Duration::from_millis(150)),
            hits: Mutex::new(Vec::new()),
        });
        let report = coordinator
            .execute_flow_with_breakpoints(
                RunId::from("run-held-loop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
                Some(RunBreakpoints {
                    plan,
                    handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
                }),
            )
            .await?;
        // Each round was held past the timeout, yet the loop ran both rounds.
        assert_eq!(handler.hits.lock().await.len(), 2);
        assert_eq!(ran.lock().await.len(), 2);
        let loop_snap = report.nodes.get(&NodeId::from("loop_ctrl"));
        assert_eq!(
            loop_snap.and_then(|s| s.break_reason.clone()),
            Some(BreakReason::MaxIterationsReached)
        );

        // Parallel members a and b are held together for 400 ms each round; j works 200 ms
        // unheld. The overlap counts once, so the 300 ms timeout ends the loop after round 2.
        let tmp = TempDir::new()?;
        let ran = Arc::new(Mutex::new(Vec::<String>::new()));
        let coordinator = bp_coordinator(&tmp, &ran, &Arc::new(RecordingEventSink::new()));
        let mut slow = make_harness("j");
        if let NodeKind::Harness { args_template, .. } = &mut slow.kind {
            *args_template = vec!["slow".to_owned()];
        }
        let edge = |id: &str, from: (&str, &str), to: (&str, &str), kind: EdgeKind| {
            make_edge(id, from.0, from.1, to.0, to.1, kind)
        };
        let graph = FlowGraph {
            id: FlowId::from("held-par-loop"),
            name: "Held parallel loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node(
                    "loop_ctrl",
                    NodeKind::LoopController {
                        policy: LoopPolicy {
                            max_iterations: nz(3),
                            max_duration_ms: Some(300),
                            ..policy_rounds
                        },
                    },
                ),
                make_harness("a"),
                make_harness("b"),
                slow,
            ],
            edges: vec![
                edge(
                    "e_entry",
                    ("input_ws", ports::INPUT_OUT),
                    ("loop_ctrl", ports::LOOP_IN),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_a",
                    ("loop_ctrl", ports::LOOP_CONTINUE),
                    ("a", ports::HARNESS_IN_FEEDBACK),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_b",
                    ("loop_ctrl", ports::LOOP_CONTINUE),
                    ("b", ports::HARNESS_IN_FEEDBACK),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_aj",
                    ("a", ports::HARNESS_OUT_WORKSPACE),
                    ("j", ports::HARNESS_IN_WORKSPACE),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_bj",
                    ("b", ports::HARNESS_OUT_TEXT),
                    ("j", ports::HARNESS_IN_PROMPT),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_back",
                    ("j", ports::HARNESS_OUT_WORKSPACE),
                    ("loop_ctrl", ports::LOOP_FEEDBACK),
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };
        let mut plan = bp_plan("a");
        plan.output_contracts.clear();
        plan.targets.push(BreakpointTarget::Node {
            node_id: NodeId::from("b"),
        });
        let handler = Arc::new(GatedBreakpoints {
            gate: tokio::sync::Notify::new(),
            delay: Some(Duration::from_millis(400)),
            hits: Mutex::new(Vec::new()),
        });
        let report = coordinator
            .execute_flow_with_breakpoints(
                RunId::from("run-held-par-loop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
                Some(RunBreakpoints {
                    plan,
                    handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
                }),
            )
            .await?;
        assert_eq!(handler.hits.lock().await.len(), 4);
        assert_eq!(ran.lock().await.len(), 6);
        let loop_snap = report.nodes.get(&NodeId::from("loop_ctrl"));
        assert_eq!(
            loop_snap.and_then(|s| s.break_reason.clone()),
            Some(BreakReason::TimeoutReached)
        );
        Ok(())
    }

    /// An agent that answers from a script, keyed by node, and records what it was given. Like a
    /// CLI, it has a `result` only when its answer is JSON.
    struct ScriptedAgent {
        answers: BTreeMap<&'static str, &'static str>,
        given: Mutex<BTreeMap<NodeId, BTreeMap<PortId, FlowValue>>>,
    }

    #[async_trait]
    impl NodeExecutor for ScriptedAgent {
        async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
            let answer = self
                .answers
                .get(req.node.id.as_str())
                .copied()
                .unwrap_or("done");
            let text = (
                PortId::from(ports::HARNESS_OUT_TEXT),
                FlowValue::Text(answer.to_owned()),
            );
            let mut outputs = BTreeMap::from([text]);
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(answer) {
                outputs.insert(
                    PortId::from(ports::HARNESS_OUT_RESULT),
                    FlowValue::Json(json),
                );
            }
            if let Some(ws) = req.inputs.get(&PortId::from(ports::HARNESS_IN_WORKSPACE)) {
                outputs.insert(PortId::from(ports::HARNESS_OUT_WORKSPACE), ws.clone());
            }
            self.given
                .lock()
                .await
                .insert(req.node.id.clone(), req.inputs);
            Ok(NodeExecutionResult {
                outputs,
                ..NodeExecutionResult::default()
            })
        }
    }

    async fn run_with_scripted_agents(
        graph: FlowGraph,
        answers: &[(&'static str, &'static str)],
    ) -> Result<
        (
            RunExecutionReport,
            BTreeMap<NodeId, BTreeMap<PortId, FlowValue>>,
        ),
        Box<dyn std::error::Error>,
    > {
        let tmp = TempDir::new()?;
        let agent = Arc::new(ScriptedAgent {
            answers: answers.iter().copied().collect(),
            given: Mutex::new(BTreeMap::new()),
        });
        let registered = Arc::clone(&agent);
        let coordinator = FlowCoordinator::with_custom_executors(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: Arc::new(ScriptedHarnessAdapter::new(|_, _, _| async {
                    Err(ContractError::InvalidInput(
                        "no harness in this test".to_owned(),
                    ))
                })),
                event_sink: Arc::new(NoopEventSink),
            },
            move |registry, _| {
                registry.register(crate::executors::NodeKindKey::Agent, registered);
            },
        );
        let report = coordinator
            .execute_flow(
                RunId::from("run-scripted"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        let given = agent.given.lock().await.clone();
        Ok((report, given))
    }

    #[tokio::test]
    async fn a_value_on_a_port_wins_over_a_skip_in_either_order_of_the_connections() -> TestResult {
        use flow_contracts::PortDataType;

        let ws = FlowValue::Workspace(base_workspace_snapshot(Path::new("/repo")));
        let input = |id: &str, value: FlowValue| make_node(id, NodeKind::Input { value });
        let edge = |id: &str, from: &str, port: &str| {
            make_edge(
                id,
                from,
                ports::INPUT_OUT,
                "checker",
                port,
                EdgeKind::Forward,
            )
        };
        let routed = [
            edge("e_report", "owner_report", ports::HARNESS_IN_PROMPT),
            edge("e_ws", "owner_ws", ports::HARNESS_IN_WORKSPACE),
        ];
        // "Not this card": a skip input per port type, as a card's run graph makes them.
        let not_this_card = [
            edge("e_skip_report", "skip_text", ports::HARNESS_IN_PROMPT),
            edge("e_skip_ws", "skip_ws", ports::HARNESS_IN_WORKSPACE),
        ];
        let skip = |id: &str, ty: PortDataType| {
            let mut node = input(id, FlowValue::Skip);
            node.outputs.iter_mut().for_each(|p| p.data_type = ty);
            node
        };
        for skip_first in [false, true] {
            let edges = if skip_first {
                not_this_card.iter().chain(&routed).cloned().collect()
            } else {
                routed.iter().chain(&not_this_card).cloned().collect()
            };
            let graph = FlowGraph {
                id: FlowId::from("skip-and-value"),
                name: "Skip and value".to_owned(),
                description: String::new(),
                nodes: vec![
                    input("owner_report", FlowValue::Text("owner's report".to_owned())),
                    input("owner_ws", ws.clone()),
                    skip("skip_text", PortDataType::Text),
                    skip("skip_ws", PortDataType::Workspace),
                    make_harness("checker"),
                ],
                edges,
                ui_meta: None,
            };
            let (report, given) = run_with_scripted_agents(graph, &[]).await?;
            assert_eq!(
                report.status,
                RunStatus::Succeeded,
                "skip first: {skip_first}"
            );
            let checker = given.get(&NodeId::from("checker"));
            let port = |p: &str| checker.and_then(|i| i.get(&PortId::from(p))).cloned();
            assert_eq!(
                port(ports::HARNESS_IN_PROMPT),
                Some(FlowValue::Text("owner's report".to_owned())),
                "skip first: {skip_first}"
            );
            assert_eq!(
                port(ports::HARNESS_IN_WORKSPACE),
                Some(ws.clone()),
                "skip first: {skip_first}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_shipped_teams_checker_reads_the_report_of_the_cards_developer() -> TestResult {
        use flow_contracts::{FlowConfigFile, FlowEngineBackend as _, SessionCard};

        use crate::session_engine::{routing::card_run_graph, slice_compiler::compile_turn_slice};

        let cfg: FlowConfigFile = serde_json::from_str(include_str!(
            "../../../definitions/flows/tpl_software_factory.json"
        ))?;
        let graph = crate::TurnRoundFlowEngine.compile_config_to_graph(&cfg)?;
        let step = (graph.ui_meta.iter())
            .flat_map(|m| m.turns.iter())
            .find(|t| t.id.as_str() == "turn_3_impl")
            .cloned()
            .ok_or("no implementation step")?;
        let card: SessionCard = serde_json::from_value(json!({"id":"crd_1","session_id":"ses_1",
            "code":"C-1","title":"API","brief":"","column":"Backlog","group_name":null,
            "folder_id":"fld_1","tags":[],"depends_on_codes":[],"assigned_agent_name":null,
            "author_name":"PM","round":1,"iteration":0,"max_iterations":3,"size":"M",
            "branch_name":null,"commits_count":0,"passed_qa_first_try":false,"sent_back_count":0,
            "total_tokens":0,"updated_at_utc_ms":1,"owner_tag":"backend"}))?;
        let entry = BTreeMap::from([
            (
                (
                    NodeId::from("agent-pm"),
                    PortId::from(ports::HARNESS_OUT_RESULT),
                ),
                FlowValue::Json(json!({"cards": [{"code": "C-1", "tag": "backend"}]})),
            ),
            (
                (
                    NodeId::from("agent-pm"),
                    PortId::from(ports::HARNESS_OUT_WORKSPACE),
                ),
                FlowValue::Workspace(base_workspace_snapshot(Path::new("/repo"))),
            ),
        ]);
        let run = card_run_graph(&graph, &step.id, &card);
        let slice =
            compile_turn_slice(&run, &step, &[], &entry, None).map_err(|e| format!("{e:?}"))?;
        let report_text = "Backend: added the /login route; 4 tests pass.";
        let (report, given) = run_with_scripted_agents(
            slice.graph.clone(),
            &[
                ("agent-backend-dev", report_text),
                ("agent-qa", r#"{"verdict":"approved"}"#),
            ],
        )
        .await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        assert!(!given.contains_key(&NodeId::from("agent-frontend-dev")));
        let qa_prompt = given
            .get(&NodeId::from("agent-qa"))
            .and_then(|i| i.get(&PortId::from(ports::HARNESS_IN_PROMPT)));
        assert_eq!(qa_prompt, Some(&FlowValue::Text(report_text.to_owned())));

        // What QA's CLI is given: the node bound from its agent file, rendered with the static
        // brief a card's run sets and the inputs QA received.
        let profiles = [
            include_str!("../../../definitions/agents/agt_starter_backend.json"),
            include_str!("../../../definitions/agents/agt_starter_qa.json"),
        ]
        .map(serde_json::from_str::<flow_contracts::AgentConfigFile>)
        .into_iter()
        .map(|cfg| cfg.map(|c| crate::draft_agent_to_provisional_profile(&c, 1)))
        .map(|p| p.map(|p| (p.id.clone(), p)))
        .collect::<Result<BTreeMap<_, _>, _>>()?;
        let binaries = (profiles.values())
            .filter_map(|p| match &p.runtime {
                flow_contracts::AgentRuntimeConfig::CliHarness { provider, .. } => {
                    Some((provider.clone(), PathBuf::from("/fake/cli")))
                }
                flow_contracts::AgentRuntimeConfig::CustomProgram { .. } => None,
            })
            .collect();
        let brief = BTreeMap::from([("brief".to_owned(), "The session's brief.".to_owned())]);
        let bound = crate::bind_agent_nodes(
            &slice.graph,
            &profiles,
            &AnyHarness,
            &binaries,
            None,
            &brief,
        )
        .map_err(|e| format!("{e:?}"))?;
        let qa = bound.nodes.iter().find(|n| n.id.as_str() == "agent-qa");
        let Some(NodeKind::Harness {
            prompt_template,
            static_vars,
            ..
        }) = qa.map(|n| &n.kind)
        else {
            return Err("agent-qa was not bound".into());
        };
        let qa_inputs = given
            .get(&NodeId::from("agent-qa"))
            .cloned()
            .unwrap_or_default();
        let vars = crate::project_rules::node_prompt_variables(static_vars.as_ref(), &qa_inputs);
        let rendered = crate::project_rules::render_node_prompt(prompt_template, &vars);
        assert!(rendered.contains("The session's brief."), "{rendered}");
        assert!(rendered.contains(report_text), "{rendered}");
        Ok(())
    }

    /// One harness class that answers to every harness id.
    struct AnyHarness;

    impl flow_contracts::CliHarnessBackend for AnyHarness {
        fn harness_id(&self) -> flow_contracts::HarnessId {
            flow_contracts::HarnessId::new("any")
        }
        fn class_name(&self) -> &'static str {
            "AnyHarness"
        }
        fn display_name(&self) -> &'static str {
            "Any"
        }
        fn binary_name(&self) -> &'static str {
            "any"
        }
        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }
        fn build_agent_invocation_args(
            &self,
            _: &str,
            _: Option<flow_contracts::EffortId>,
            _: &str,
            prompt: &str,
            _: &[String],
        ) -> Vec<String> {
            vec![prompt.to_owned()]
        }
    }

    impl flow_contracts::HarnessRegistry for AnyHarness {
        fn get(
            &self,
            _: &flow_contracts::HarnessId,
        ) -> Option<Arc<dyn flow_contracts::CliHarnessBackend>> {
            Some(Arc::new(AnyHarness))
        }
        fn all(&self) -> Vec<Arc<dyn flow_contracts::CliHarnessBackend>> {
            vec![Arc::new(AnyHarness)]
        }
        fn descriptor(
            &self,
            _: &flow_contracts::HarnessId,
        ) -> Option<flow_contracts::HarnessDescriptor> {
            None
        }
    }

    #[tokio::test]
    async fn an_approval_pair_takes_its_false_edge_only_when_the_answer_cannot_be_read()
    -> TestResult {
        // (checker's answer, port of the true edge, port of the false edge, who gets work)
        for (answer, true_port, false_port, want) in [
            // One port, unreadable answer: the false edge, fail closed.
            (
                "Looks fine to me",
                ports::HARNESS_OUT_TEXT,
                ports::HARNESS_OUT_TEXT,
                "dev",
            ),
            // Readable approval, but the true edge's port is empty (no JSON): nobody, as before.
            (
                "approved",
                ports::HARNESS_OUT_RESULT,
                ports::HARNESS_OUT_TEXT,
                "",
            ),
        ] {
            let mut to_ship = make_edge(
                "e_ship",
                "checker",
                true_port,
                "ship",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            );
            to_ship.when = Some("approved == true".to_owned());
            let mut to_dev = make_edge(
                "e_dev",
                "checker",
                false_port,
                "dev",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            );
            to_dev.when = Some("approved == false".to_owned());
            let graph = FlowGraph {
                id: FlowId::from("approval-pair"),
                name: "Approval pair".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node(
                        "work",
                        NodeKind::Input {
                            value: FlowValue::Text("work".to_owned()),
                        },
                    ),
                    make_harness("checker"),
                    make_harness("ship"),
                    make_harness("dev"),
                ],
                edges: vec![
                    make_edge(
                        "e_in",
                        "work",
                        ports::INPUT_OUT,
                        "checker",
                        ports::HARNESS_IN_PROMPT,
                        EdgeKind::Forward,
                    ),
                    to_ship,
                    to_dev,
                ],
                ui_meta: None,
            };
            let (report, given) = run_with_scripted_agents(graph, &[("checker", answer)]).await?;
            assert_eq!(report.status, RunStatus::Succeeded, "{answer}");
            let ran: Vec<&str> = ["ship", "dev"]
                .into_iter()
                .filter(|n| given.contains_key(&NodeId::from(*n)))
                .collect();
            assert_eq!(ran.join(","), want, "{answer}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn loop_with_two_checkers_ends_only_when_both_approve_and_passes_both_feedbacks()
    -> TestResult {
        use std::sync::Mutex;

        let build_graph = |with_dev_ws_loopback: bool| {
            let mut edges = vec![
                make_edge(
                    "e_in",
                    "start",
                    ports::START_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "dev",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_dev_a",
                    "dev",
                    ports::HARNESS_OUT_TEXT,
                    "check_a",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_dev_b",
                    "dev",
                    ports::HARNESS_OUT_TEXT,
                    "check_b",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back_a",
                    "check_a",
                    ports::HARNESS_OUT_TEXT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_back_b",
                    "check_b",
                    ports::HARNESS_OUT_TEXT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ];
            if with_dev_ws_loopback {
                edges.push(make_edge(
                    "e_back_ws",
                    "dev",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ));
            }
            FlowGraph {
                id: FlowId::from("two-checkers"),
                name: "Two checkers".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node("start", NodeKind::Start {}),
                    make_node(
                        "loop_ctrl",
                        NodeKind::LoopController {
                            policy: LoopPolicy {
                                max_iterations: nz(3),
                                max_duration_ms: None,
                                max_loop_tokens: None,
                                max_run_tokens: None,
                                break_on_quota_warning: false,
                                until_data: Vec::new(),
                                exit_when: Some("approved == true".to_owned()),
                            },
                        },
                    ),
                    {
                        let mut dev = make_harness("dev");
                        if let NodeKind::Harness {
                            args_template,
                            prompt_template,
                            ..
                        } = &mut dev.kind
                        {
                            *args_template = vec!["--json".to_owned(), "{{prompt}}".to_owned()];
                            *prompt_template = "work: {{feedback}}".to_owned();
                        }
                        dev
                    },
                    make_harness("check_a"),
                    make_harness("check_b"),
                    make_node("end", NodeKind::End {}),
                ],
                edges,
                ui_meta: None,
            }
        };

        // Case 1: check_a rejects in round 1 while check_b (later edge) approves; round 2 gets
        // both feedbacks and ends when both approve.
        // Case 2: check_a rejects every round while check_b (later edge) approves every round;
        // loop runs all 3 rounds and breaks on MaxIterationsReached.
        // Case 3: dev also has a workspace LoopBack edge; both checkers approve in round 1 and
        // dev's non-approval text does not block DataConditionMet.
        for (reject_a_rounds, with_ws, want_rounds, want_reason) in [
            (
                1_u32,
                false,
                2_u32,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (3_u32, false, 3_u32, BreakReason::MaxIterationsReached),
            (
                0_u32,
                true,
                1_u32,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
        ] {
            let tmp = TempDir::new()?;
            let dev_prompts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let dev_prompts_ref = Arc::clone(&dev_prompts);
            let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
                let dev_prompts = Arc::clone(&dev_prompts_ref);
                async move {
                    tokio::fs::write(&req.log_file, "ok\n").await?;
                    let text = match req.node_id.as_str() {
                        "dev" => {
                            if let Ok(mut guard) = dev_prompts.lock() {
                                guard.push(req.command_line.args.join(" "));
                            }
                            "built".to_owned()
                        }
                        "check_a" => {
                            if req.iteration <= reject_a_rounds {
                                "rejected: FIND-A1 missing unit tests".to_owned()
                            } else {
                                "approved\nTests pass.".to_owned()
                            }
                        }
                        "check_b" => "approved\nFIND-B1 security ok".to_owned(),
                        _ => "ok".to_owned(),
                    };
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: None,
                        stdout_text: text,
                        captured_files: Vec::new(),
                    })
                }
            }));
            let coordinator = FlowCoordinator::new(
                CoordinatorConfig::default(),
                CoordinatorServices {
                    worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                    asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                    harness_adapter: harness,
                    event_sink: Arc::new(NoopEventSink),
                },
            );
            let report = coordinator
                .execute_flow(
                    RunId::from("run-two-checkers"),
                    WorkspacePaths::of(tmp.path()),
                    build_graph(with_ws),
                    CancellationToken::new(),
                )
                .await?;
            let snap = report
                .nodes
                .get(&NodeId::from("loop_ctrl"))
                .ok_or("missing loop_ctrl")?;
            assert_eq!(
                (snap.iteration, snap.break_reason.clone()),
                (want_rounds, Some(want_reason)),
                "reject_a_rounds={reject_a_rounds} with_ws={with_ws}"
            );
            if reject_a_rounds == 1 {
                let prompts = dev_prompts.lock().map_err(|_| "lock poisoned")?.clone();
                assert_eq!(prompts.len(), 2, "expected 2 dev rounds: {prompts:?}");
                assert!(
                    prompts[1].contains("FIND-A1") && prompts[1].contains("FIND-B1"),
                    "round 2 dev feedback should include both checkers: {}",
                    prompts[1]
                );
            }
        }
        Ok(())
    }
}

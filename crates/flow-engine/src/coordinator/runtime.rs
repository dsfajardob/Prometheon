use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    sync::{Arc, atomic::AtomicU8},
    time::{Duration, Instant},
};

use flow_contracts::{
    AssetHandle, ContractError, FlowGraph, FlowValue, GitSnapshot, NodeExecutionRequest,
    NodeExecutionResult, NodeExecutor, NodeExecutorRegistry, NodeId, NodeRunStatus, PortId,
    QuotaStatus, RunEvent, RunEventSink, RunId, RunResultBranch, RunStatus, TokenUsage,
    WorkspacePaths, WorktreeDriver, ports,
    session_runtime::{
        CutRunReason, CutRunRecord, LimitKind, NodeContinuationMode, SessionGuardLimits,
    },
    traits::NodeExecutionFailure,
};
use tokio::{sync::watch, task::JoinSet};
use tokio_util::sync::CancellationToken;

use crate::{
    branch_gate::{BranchGate, QueueWaits},
    executors::{
        DefaultNodeExecutorRegistry, GateHook, LeaseTrackingWorktreeDriver, RunGates,
        format_unregistered_executor_errors, validate_registered_executors,
    },
    session_engine::{
        lifecycle::{GuardUsage, guard_breach, guard_cut},
        recovery::CONTINUATION_PORT,
    },
    validator::validate_flow,
};

use super::{
    branches::{compute_folder_result_branches, compute_result_branches},
    loop_policy::break_reason_requires_rollback,
    scheduler::{LoopBreakStep, ScheduledStep, SchedulerState, StepExecutionKind},
    tasks::{
        BreakpointRun, ExecutorSpawnParams, ExecutorTaskOutcome, ExecutorTaskResult, RunHold,
        StartGuard, TASK_HELD, TASK_PENDING, TASK_STARTED, TaskStart, run_held_executor_task,
        wait_until,
    },
    topology::{GraphTopology, carried_continuations},
    types::{
        CoordinatorConfig, CoordinatorServices, CutDetails, CutNode, EngineError, RunBreakpoints,
        RunCheckpoint, RunControls, RunEnd, RunExecutionReport, clock_now, now_unix_ms,
    },
};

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

struct RunOptions<'a> {
    cancel: CancellationToken,
    controls: Option<&'a RunControls>,
    checkpoint: Option<&'a RunCheckpoint>,
    breakpoints: Option<RunBreakpoints>,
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

    #[cfg(test)]
    pub(super) fn from_parts(
        config: CoordinatorConfig,
        lease_tracker: Arc<LeaseTrackingWorktreeDriver>,
        event_sink: Arc<dyn RunEventSink>,
        executor_registry: Arc<dyn NodeExecutorRegistry>,
    ) -> Self {
        Self {
            config,
            lease_tracker,
            event_sink,
            executor_registry,
            gate_hook: None,
            branch_cap: None,
            queue_waits: Arc::default(),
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

    /// Shares `waits` with the run's [`super::PermitGatedHarness`], so the time its nodes wait in
    /// line for a place does not count toward their loop's timeout.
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
        let opts = RunOptions {
            cancel,
            controls: None,
            checkpoint: None,
            breakpoints,
        };
        match self.run(run_id, workspace, graph, opts).await? {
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
        let opts = RunOptions {
            cancel: controls.stop_now.clone(),
            controls: Some(controls),
            checkpoint: None,
            breakpoints: controls.breakpoints.clone(),
        };
        self.run(run_id, workspace, graph, opts).await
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
        let opts = RunOptions {
            cancel: controls.stop_now.clone(),
            controls: Some(controls),
            checkpoint: Some(checkpoint),
            breakpoints: controls.breakpoints.clone(),
        };
        self.run(run_id, workspace, graph, opts).await
    }

    async fn run(
        &self,
        run_id: RunId,
        workspace: WorkspacePaths,
        graph: FlowGraph,
        opts: RunOptions<'_>,
    ) -> Result<RunEnd, EngineError> {
        self.validate_graph(&graph)?;
        let mut session = RunSession::new(self, run_id, workspace, &graph, opts);
        session.drive().await;
        session.finish(&graph).await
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

    async fn emit_run_state(&self, run_id: &RunId, status: RunStatus, error: Option<String>) {
        self.event_sink
            .emit(RunEvent::RunStateChanged {
                run_id: run_id.clone(),
                status,
                timestamp_unix_ms: now_unix_ms(),
                error,
            })
            .await;
    }
}

/// Per-run mutable execution context driving the scheduler loop, join set, guard limits,
/// breakpoints, and terminal cleanup for one [`FlowCoordinator::run`] call.
struct RunSession<'a> {
    coordinator: &'a FlowCoordinator,
    run_id: RunId,
    workspace: WorkspacePaths,
    topology: GraphTopology,
    scheduler: SchedulerState,
    total_tokens: TokenUsage,
    gates: Option<RunGates>,
    branches: Arc<BranchGate>,
    cancel: CancellationToken,
    drain: CancellationToken,
    run_cancel: CancellationToken,
    controls: Option<&'a RunControls>,
    limits: SessionGuardLimits,
    started_at: Instant,
    deadline: Option<tokio::time::Instant>,
    join_set: JoinSet<ExecutorTaskResult>,
    starts: BTreeMap<NodeId, TaskStart>,
    continuations: BTreeMap<NodeId, NodeContinuationMode>,
    holds: Option<RunHold>,
    draining: bool,
    stop: Option<CutRunReason>,
    limit: Option<LimitKind>,
    cut_nodes: Vec<(NodeId, u32)>,
    cancelled: bool,
    fatal_error: Option<EngineError>,
}

impl<'a> RunSession<'a> {
    fn new(
        coordinator: &'a FlowCoordinator,
        run_id: RunId,
        workspace: WorkspacePaths,
        graph: &FlowGraph,
        opts: RunOptions<'a>,
    ) -> Self {
        let holds = opts.breakpoints.map(|b| RunHold {
            state: Arc::new(tokio::sync::Mutex::new(BreakpointRun {
                plan: b.plan,
                audits: BTreeMap::new(),
                held: BTreeMap::new(),
            })),
            handler: b.handler,
        });
        let topology = GraphTopology::from_graph(graph);
        let mut scheduler = SchedulerState::new(&topology);
        let continuations = if let Some(checkpoint) = opts.checkpoint {
            scheduler.seed_completed(&topology, &checkpoint.completed);
            let mut carried = carried_continuations(&topology, checkpoint);
            for (node_id, mode) in &checkpoint.earlier_tries {
                if topology.nodes.contains_key(node_id)
                    && !checkpoint.completed.contains_key(node_id)
                {
                    carried
                        .entry(node_id.clone())
                        .or_insert_with(|| mode.clone());
                }
            }
            carried
        } else {
            BTreeMap::new()
        };
        let gates = coordinator
            .gate_hook
            .as_ref()
            .map(|hook| RunGates::new(Arc::clone(hook), graph));
        let branches = match &coordinator.branch_cap {
            Some(cap) => BranchGate::new(cap.clone()),
            None => BranchGate::fixed(coordinator.config.max_concurrency),
        };
        let drain = opts
            .controls
            .map_or_else(CancellationToken::new, |c| c.pause_drain.clone());
        let limits = opts
            .controls
            .map_or_else(SessionGuardLimits::default, |c| c.guard_limits);
        let started_at = clock_now();
        let deadline = limits
            .max_duration_ms
            .map(|ms| tokio::time::Instant::from_std(started_at) + Duration::from_millis(ms));

        Self {
            coordinator,
            run_id,
            workspace,
            topology,
            scheduler,
            total_tokens: TokenUsage::default(),
            gates,
            branches,
            cancel: opts.cancel,
            drain,
            run_cancel: CancellationToken::new(),
            controls: opts.controls,
            limits,
            started_at,
            deadline,
            join_set: JoinSet::new(),
            starts: BTreeMap::new(),
            continuations,
            holds,
            draining: false,
            stop: None,
            limit: None,
            cut_nodes: Vec::new(),
            cancelled: false,
            fatal_error: None,
        }
    }

    async fn drive(&mut self) {
        self.coordinator
            .emit_run_state(&self.run_id, RunStatus::Running, None)
            .await;
        // A new run starts with nobody held out of the line.
        self.coordinator.queue_waits.reopen();

        loop {
            self.poll_signals_and_guards();

            if !self.cancelled && !self.draining && self.fatal_error.is_none() {
                match self.advance_scheduler().await {
                    Ok(false) => {}
                    Ok(true) => {
                        self.limit.get_or_insert(LimitKind::Rounds);
                        self.begin_drain();
                    }
                    Err(EngineError::Cancelled) => {
                        self.cancelled = true;
                        self.run_cancel.cancel();
                    }
                    Err(err) => {
                        self.fatal_error = Some(err);
                        self.run_cancel.cancel();
                    }
                }
            }

            if self.join_set.is_empty() {
                break;
            }

            tokio::select! {
                biased;
                () = self.cancel.cancelled(), if !self.cancelled => {}
                () = self.drain.cancelled(), if !self.draining => {}
                () = wait_until(self.deadline), if !self.cancelled => {}
                maybe_joined = self.join_set.join_next() => {
                    if let Some(join_result) = maybe_joined {
                        self.handle_joined_task(join_result).await;
                    }
                }
            }
        }
    }

    fn poll_signals_and_guards(&mut self) {
        if self.cancel.is_cancelled() && !self.cancelled {
            self.stop.get_or_insert(CutRunReason::UserStop);
            self.cancelled = true;
            self.run_cancel.cancel();
        }
        let usage = GuardUsage {
            round: 0,
            tokens: self.total_tokens.total(),
            elapsed_ms: u64::try_from(
                clock_now()
                    .saturating_duration_since(self.started_at)
                    .as_millis(),
            )
            .unwrap_or(u64::MAX),
        };
        if !self.cancelled
            && let Some(kind) = guard_breach(&self.limits, usage)
        {
            self.limit.get_or_insert(kind);
            if let Some(reason) = guard_cut(kind) {
                self.stop.get_or_insert(reason);
                self.cancelled = true;
                self.run_cancel.cancel();
            }
        }
        if self.drain.is_cancelled() && !self.draining {
            self.begin_drain();
        }
    }

    fn begin_drain(&mut self) {
        self.draining = true;
        for start in self.starts.values() {
            start.hold_back();
        }
        self.coordinator.queue_waits.drain();
    }

    async fn handle_joined_task(
        &mut self,
        join_result: Result<ExecutorTaskResult, tokio::task::JoinError>,
    ) {
        let mut task_result = match join_result {
            Ok(res) => res,
            Err(join_err) => {
                if self.fatal_error.is_none() {
                    self.fatal_error = Some(EngineError::Execution(format!(
                        "executor task panicked or aborted: {join_err}"
                    )));
                }
                self.run_cancel.cancel();
                return;
            }
        };

        let branch = task_result.branch.take();
        let node_id = task_result.node_id.clone();
        for waited in self.coordinator.queue_waits.take(&node_id) {
            self.scheduler
                .pause_loop_clocks(&self.topology, &node_id, waited);
        }
        if let Some(hold) = &self.holds
            && let Some(held) = hold.state.lock().await.held.remove(&node_id)
        {
            self.scheduler
                .pause_loop_clocks(&self.topology, &node_id, held);
        }
        // A node that left the line for its place before its process
        // started never ran: a drain holds it back, a stop does not cut it.
        let in_line = self.coordinator.queue_waits.take_left_line(&node_id);
        let state = self
            .starts
            .remove(&node_id)
            .map_or(TASK_STARTED, |s| s.get());
        if state == TASK_HELD || (in_line && self.draining && !self.cancelled) {
            drop(branch);
            self.hold_back_node(&node_id, task_result.iteration).await;
            return;
        }
        let clean = matches!(
            &task_result.outcome,
            ExecutorTaskOutcome::Completed(r) if r.failure.is_none()
        );
        if self.stop.is_some() && state == TASK_STARTED && !clean && !in_line {
            self.cut_nodes.push((node_id, task_result.iteration));
        }
        self.handle_executor_completion(task_result).await;
        drop(branch);
    }

    async fn finish(mut self, graph: &FlowGraph) -> Result<RunEnd, EngineError> {
        let cut_runs = self.collect_cut_runs().await;

        // Guaranteed worktree cleanup on completion, failure, or cancellation.
        self.coordinator
            .lease_tracker
            .release_run(&self.run_id)
            .await;

        // A pause that held nothing back (every node had run) lets the run finish. A loop
        // controller stays Running between rounds, so a Running node is held back too.
        let held = self
            .scheduler
            .snapshots
            .values()
            .any(|s| matches!(s.status, NodeRunStatus::Pending | NodeRunStatus::Running));
        if self.cancelled
            || (self.draining && self.fatal_error.is_none() && (held || self.limit.is_some()))
        {
            self.coordinator
                .emit_run_state(&self.run_id, RunStatus::Cancelled, None)
                .await;
            return match (self.cancelled, self.stop) {
                (true, None) => Err(EngineError::Cancelled),
                (true, Some(_)) => Ok(RunEnd::Cut {
                    cut_runs,
                    total_tokens: self.total_tokens,
                    limit: self.limit,
                }),
                (false, _) => Ok(RunEnd::Drained {
                    nodes: self.scheduler.snapshots,
                    total_tokens: self.total_tokens,
                    limit: self.limit,
                }),
            };
        }

        if let Some(err) = self.fatal_error {
            self.coordinator
                .emit_run_state(&self.run_id, RunStatus::Failed, Some(err.to_string()))
                .await;
            return Err(err);
        }

        let result_branches = self.publish_result_branches(graph).await?;

        self.coordinator
            .emit_run_state(&self.run_id, RunStatus::Succeeded, None)
            .await;

        Ok(RunEnd::Finished(RunExecutionReport {
            run_id: self.run_id,
            status: RunStatus::Succeeded,
            total_tokens: self.total_tokens,
            nodes: self.scheduler.snapshots,
            result_branches,
            override_audits: match self.holds {
                Some(hold) => std::mem::take(&mut hold.state.lock().await.audits),
                None => BTreeMap::new(),
            },
        }))
    }

    async fn collect_cut_runs(&mut self) -> Vec<CutRunRecord> {
        let (Some(reason), Some(controls)) = (self.stop, self.controls) else {
            return Vec::new();
        };
        let worktrees = self
            .coordinator
            .lease_tracker
            .snapshot_for_run(&self.run_id)
            .await;
        let cut_nodes = std::mem::take(&mut self.cut_nodes);
        let mut cut_runs = Vec::with_capacity(cut_nodes.len());
        for (node_id, iteration) in cut_nodes {
            let start_commit = self
                .coordinator
                .lease_tracker
                .start_commit(&self.run_id, &node_id)
                .await;
            let node = CutNode {
                run_id: self.run_id.clone(),
                worktree: worktrees.get(&node_id).cloned(),
                start_commit,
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
        cut_runs
    }

    async fn publish_result_branches(
        &self,
        graph: &FlowGraph,
    ) -> Result<Vec<RunResultBranch>, EngineError> {
        let mut result_branches = if self.coordinator.config.workspace_is_git {
            compute_result_branches(&self.run_id, graph, &self.scheduler.snapshots)
        } else {
            Vec::new()
        };
        let folders = &self.coordinator.config.folders;
        result_branches.extend(compute_folder_result_branches(
            &self.run_id,
            graph,
            &self.scheduler.snapshots,
            folders,
        ));
        if self.controls.is_some() {
            // A session's run publishes no branch: the session puts its work on its own branch
            // (and a card's), so the run's record names each snapshot's commit only.
            for rb in &mut result_branches {
                rb.branch.clear();
            }
            return Ok(result_branches);
        }

        // The repository each branch goes in: its folder's, else the workspace's.
        let repo_of = |rb: &RunResultBranch| {
            folders
                .iter()
                .find(|f| rb.folder_id.as_ref() == Some(&f.id))
                .map_or(self.workspace.workspace_root.as_path(), |f| {
                    f.repo.as_path()
                })
        };
        let mut published: Vec<&RunResultBranch> = Vec::with_capacity(result_branches.len());
        for rb in &result_branches {
            if let Err(err) = self
                .coordinator
                .lease_tracker
                .publish_branch(repo_of(rb), &rb.branch, &rb.commit)
                .await
            {
                for prev in published.into_iter().rev() {
                    if let Err(del_err) = self
                        .coordinator
                        .lease_tracker
                        .delete_branch(repo_of(prev), &prev.branch, &prev.commit)
                        .await
                    {
                        tracing::warn!(
                            run_id = %self.run_id,
                            branch = %prev.branch,
                            error = %del_err,
                            "failed to remove partially published result branch"
                        );
                    }
                }
                let engine_err = EngineError::Contract(err);
                self.coordinator
                    .emit_run_state(
                        &self.run_id,
                        RunStatus::Failed,
                        Some(engine_err.to_string()),
                    )
                    .await;
                return Err(engine_err);
            }
            published.push(rb);
        }
        Ok(result_branches)
    }

    /// Puts a node a drain held back before it started back to `Pending`.
    async fn hold_back_node(&mut self, node_id: &NodeId, iteration: u32) {
        self.scheduler.in_flight.remove(node_id);
        if let Some(snap) = self.scheduler.snapshots.get_mut(node_id) {
            snap.status = NodeRunStatus::Pending;
        }
        self.coordinator
            .event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: self.run_id.clone(),
                node_id: node_id.clone(),
                status: NodeRunStatus::Pending,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
                invocation_id: None,
            })
            .await;
    }

    async fn advance_scheduler(&mut self) -> Result<bool, EngineError> {
        let max_round = self.limits.max_rounds.map(NonZeroU32::get);
        let mut capped = false;
        loop {
            if self.run_cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }

            let ready_steps =
                self.scheduler
                    .plan_ready_steps(&self.topology, self.total_tokens, clock_now());
            if ready_steps.is_empty() {
                break;
            }

            let mut broke_loop = false;
            for step in ready_steps {
                if self.run_cancel.is_cancelled() {
                    return Err(EngineError::Cancelled);
                }

                match step {
                    ScheduledStep::Skipped { node_id, iteration } => {
                        if let Some(snap) = self.scheduler.snapshots.get(&node_id) {
                            self.coordinator
                                .emit_outputs(&self.run_id, &node_id, &snap.outputs)
                                .await;
                        }
                        self.coordinator
                            .event_sink
                            .emit(RunEvent::NodeStateChanged {
                                run_id: self.run_id.clone(),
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
                    } => {
                        tracing::debug!(
                            run_id = %self.run_id,
                            %node_id,
                            completed_iteration,
                            next_iteration = completed_iteration.saturating_add(1),
                            "loop continuing to next iteration"
                        );
                        if let Some(snap) = self.scheduler.snapshots.get(&node_id) {
                            self.coordinator
                                .emit_outputs(&self.run_id, &node_id, &snap.outputs)
                                .await;
                        }
                    }
                    ScheduledStep::LoopBreak(break_step) => {
                        self.complete_loop_break(*break_step).await?;
                        broke_loop = true;
                    }
                    ScheduledStep::Execute(exec_step) => {
                        let Some(node) = self.topology.nodes.get(&exec_step.node_id) else {
                            continue;
                        };
                        // Past the session's round limit nothing more starts: the run drains.
                        if capped || max_round.is_some_and(|max| exec_step.iteration > max) {
                            capped = true;
                            self.hold_back_node(&exec_step.node_id, exec_step.iteration)
                                .await;
                            continue;
                        }

                        let Some(executor) =
                            self.coordinator.executor_registry.executor_for(&node.kind)
                        else {
                            debug_assert!(false, "validated node missing registered executor");
                            return Err(EngineError::Execution(
                                "missing executor after validation".to_owned(),
                            ));
                        };
                        let start = TaskStart {
                            state: Arc::new(AtomicU8::new(TASK_PENDING)),
                            cancel: self.run_cancel.child_token(),
                        };
                        let executor: Arc<dyn NodeExecutor> = Arc::new(StartGuard {
                            inner: executor,
                            state: Arc::clone(&start.state),
                        });
                        let executor = match self.gates.as_ref() {
                            Some(gates) => gates.wrap(node, executor),
                            None => executor,
                        };

                        let mut inputs = exec_step.inputs;
                        if let Some(mode) = self.continuations.remove(&exec_step.node_id) {
                            let value = serde_json::to_value(&mode).map_err(|err| {
                                EngineError::Execution(format!("continuation: {err}"))
                            })?;
                            inputs.insert(PortId::from(CONTINUATION_PORT), FlowValue::Json(value));
                        }
                        let req = NodeExecutionRequest::new(
                            self.run_id.clone(),
                            self.workspace.clone(),
                            node.clone(),
                            exec_step.iteration,
                            inputs,
                            start.cancel.clone(),
                            exec_step.prev_clean_snapshot,
                        )
                        .with_workspace_inputs(exec_step.workspace_inputs)
                        .with_given(self.topology.given.clone());

                        let spawn_params = ExecutorSpawnParams {
                            executor,
                            req,
                            step_kind: exec_step.step_kind,
                            branches: Arc::clone(&self.branches),
                            queue_waits: Arc::clone(&self.coordinator.queue_waits),
                            event_sink: Arc::clone(&self.coordinator.event_sink),
                        };

                        self.starts.insert(exec_step.node_id, start);
                        let hold = self
                            .holds
                            .as_ref()
                            .filter(|_| exec_step.step_kind == StepExecutionKind::Standard)
                            .cloned();
                        self.join_set
                            .spawn(run_held_executor_task(spawn_params, hold));
                    }
                }
            }

            if !broke_loop || capped {
                break;
            }
        }

        Ok(capped)
    }

    async fn handle_executor_completion(&mut self, task_result: ExecutorTaskResult) {
        let node_id = task_result.node_id;
        self.scheduler.in_flight.remove(&node_id);

        match task_result.outcome {
            ExecutorTaskOutcome::Completed(result) => match task_result.step_kind {
                StepExecutionKind::Standard => {
                    if let Some(err) = self
                        .complete_standard_node(&node_id, task_result.iteration, *result)
                        .await
                    {
                        if self.fatal_error.is_none() {
                            self.fatal_error = Some(err);
                        }
                        self.run_cancel.cancel();
                    }
                }
                StepExecutionKind::LoopEntry => {
                    self.coordinator
                        .emit_outputs(&self.run_id, &node_id, &result.outputs)
                        .await;
                    self.scheduler.record_loop_entry_completion(
                        &self.topology,
                        &node_id,
                        result.outputs,
                        clock_now(),
                    );
                }
            },
            ExecutorTaskOutcome::Cancelled { iteration } => {
                if let Some(snap) = self.scheduler.snapshots.get_mut(&node_id) {
                    snap.status = NodeRunStatus::Cancelled;
                    snap.iteration = iteration;
                }
                self.cancelled = true;
                self.run_cancel.cancel();
            }
            ExecutorTaskOutcome::Failed { iteration, error } => {
                self.record_node_failure(&node_id, iteration, NodeRunStatus::Failed, &error, None)
                    .await;
                if self.fatal_error.is_none() {
                    self.fatal_error = Some(error);
                }
                self.run_cancel.cancel();
            }
        }
    }

    async fn complete_standard_node(
        &mut self,
        node_id: &NodeId,
        iteration: u32,
        result: NodeExecutionResult,
    ) -> Option<EngineError> {
        let prev_quota_unhealthy = self
            .scheduler
            .snapshots
            .get(node_id)
            .is_some_and(|snap| snap.quota_status != QuotaStatus::Healthy);
        self.total_tokens = self.total_tokens.saturating_add(&result.token_usage);

        if result.token_usage.total() > 0
            || result.quota_status != QuotaStatus::Healthy
            || (result.failure.is_none() && prev_quota_unhealthy)
        {
            self.coordinator
                .event_sink
                .emit(RunEvent::NodeTelemetry {
                    run_id: self.run_id.clone(),
                    node_id: node_id.clone(),
                    iteration,
                    token_usage: result.token_usage,
                    run_tokens: self.total_tokens,
                    quota_status: result.quota_status.clone(),
                })
                .await;
        }

        if let Some(failure) = result.failure {
            if let Some(snap) = self.scheduler.snapshots.get_mut(node_id) {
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
            self.record_node_failure(node_id, iteration, status, &err, result.log_asset)
                .await;
            return Some(err);
        }

        self.coordinator
            .emit_outputs(&self.run_id, node_id, &result.outputs)
            .await;

        let final_status = if result.rolled_back_to_ref.is_some() {
            NodeRunStatus::RolledBack
        } else {
            NodeRunStatus::Succeeded
        };

        self.coordinator
            .event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: self.run_id.clone(),
                node_id: node_id.clone(),
                status: final_status,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
                invocation_id: None,
            })
            .await;

        self.scheduler
            .record_standard_completion(&self.topology, node_id, iteration, result);
        None
    }

    async fn record_node_failure(
        &mut self,
        node_id: &NodeId,
        iteration: u32,
        status: NodeRunStatus,
        error: &EngineError,
        log_asset: Option<AssetHandle>,
    ) {
        let err_msg = error.to_string();
        self.coordinator
            .event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: self.run_id.clone(),
                node_id: node_id.clone(),
                status,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: Some(err_msg.clone()),
                invocation_id: None,
            })
            .await;

        if let Some(snap) = self.scheduler.snapshots.get_mut(node_id) {
            snap.status = status;
            snap.iteration = iteration;
            snap.error = Some(err_msg);
            if log_asset.is_some() {
                snap.log_asset = log_asset;
            }
        }
    }

    async fn complete_loop_break(&mut self, step: LoopBreakStep) -> Result<(), EngineError> {
        let mut rolled_back_to_ref: Option<String> = None;
        let mut rolled_back_snapshot: Option<GitSnapshot> = None;

        if break_reason_requires_rollback(&step.reason) {
            let candidate_nodes = self
                .scheduler
                .loop_rollback_candidates(&self.topology, &step.node_id);
            let worktrees_snapshot = self
                .coordinator
                .lease_tracker
                .snapshot_for_run(&self.run_id)
                .await;

            for body_node_id in candidate_nodes {
                let already_rolled_back = self
                    .scheduler
                    .node_runtime
                    .get(&body_node_id)
                    .is_some_and(|rt| rt.rolled_back_at_iter == Some(step.iteration));

                if already_rolled_back {
                    if let Some(rt) = self.scheduler.node_runtime.get(&body_node_id) {
                        if rolled_back_to_ref.is_none() {
                            rolled_back_to_ref.clone_from(&rt.rolled_back_to_ref);
                        }
                        if rolled_back_snapshot.is_none() {
                            rolled_back_snapshot.clone_from(&rt.last_clean_snapshot);
                        }
                    }
                    continue;
                }

                let prev_snap = self
                    .scheduler
                    .node_runtime
                    .get(&body_node_id)
                    .and_then(|rt| rt.prev_clean_snapshot.clone());

                if let (Some(wt_path), Some(prev_snap)) =
                    (worktrees_snapshot.get(&body_node_id), prev_snap)
                {
                    self.coordinator
                        .lease_tracker
                        .rollback(wt_path, &prev_snap.hidden_ref)
                        .await?;

                    self.scheduler.record_body_node_rollback(
                        &self.topology,
                        &body_node_id,
                        step.iteration,
                        &prev_snap,
                    );

                    self.coordinator
                        .event_sink
                        .emit(RunEvent::NodeStateChanged {
                            run_id: self.run_id.clone(),
                            node_id: body_node_id,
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

        self.coordinator
            .event_sink
            .emit(RunEvent::LoopBreakTriggered {
                run_id: self.run_id.clone(),
                node_id: step.node_id.clone(),
                iteration: step.iteration,
                reason: step.reason.clone(),
                rolled_back_to_ref,
            })
            .await;

        self.coordinator
            .emit_outputs(&self.run_id, &step.node_id, &outputs)
            .await;

        self.scheduler.record_loop_exit_completion(
            &self.topology,
            &step.node_id,
            step.iteration,
            step.quota_status,
            step.reason,
            outputs,
        );

        self.coordinator
            .event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: self.run_id.clone(),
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
}

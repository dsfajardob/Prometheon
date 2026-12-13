use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use flow_contracts::{
    AssetHandle, AssetKind, AssetStore, BreakReason, ContractError, EdgeKind, ExecutionContext,
    FlowEdge, FlowGraph, FlowNode, FlowValue, GitSnapshot, HarnessAdapter, HarnessOutcome,
    HarnessRequest, LoopPolicy, NodeExecutionSnapshot, NodeId, NodeKind, NodeRunStatus, PortId,
    QuotaStatus, RawLogChunk, RunEvent, RunEventSink, RunId, RunStatus, TokenUsage,
    ValidationError, WorktreeDriver, ports,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::{
    sync::{Mutex, Semaphore, mpsc},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

use crate::{loop_eval::evaluate_loop_break, validator::validate_flow};

/// Runtime configuration for [`FlowCoordinator`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorConfig {
    pub data_dir: PathBuf,
    pub max_concurrency: usize,
}

impl Default for CoordinatorConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from(".flow-data"),
            max_concurrency: 4,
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

/// Actor-driven async execution engine for validated directed flow graphs with
/// bounded cyclic loops, semaphore-bounded parallelism, worktree checkpointing,
/// and deterministic quota/timeout rollback.
pub struct FlowCoordinator {
    config: CoordinatorConfig,
    services: CoordinatorServices,
}

impl FlowCoordinator {
    #[must_use]
    pub fn new(config: CoordinatorConfig, services: CoordinatorServices) -> Self {
        Self { config, services }
    }

    pub async fn execute_flow(
        &self,
        run_id: RunId,
        graph: FlowGraph,
        cancel: CancellationToken,
    ) -> Result<RunExecutionReport, EngineError> {
        if let Err(errors) = validate_flow(&graph) {
            return Err(EngineError::Validation(errors));
        }

        let topology = GraphTopology::from_graph(&graph);
        let mut scheduler = SchedulerState::new(&topology);

        self.services
            .event_sink
            .emit(RunEvent::RunStateChanged {
                run_id: run_id.clone(),
                status: RunStatus::Running,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
            })
            .await;

        let semaphore = Arc::new(Semaphore::new(self.config.max_concurrency.max(1)));
        let acquired_worktrees: Arc<Mutex<BTreeMap<NodeId, PathBuf>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let shared_run_tokens: Arc<Mutex<TokenUsage>> = Arc::new(Mutex::new(TokenUsage::default()));
        let run_cancel = CancellationToken::new();
        let mut join_set: JoinSet<HarnessTaskResult> = JoinSet::new();

        let mut cancelled = cancel.is_cancelled();
        if cancelled {
            run_cancel.cancel();
        }
        let mut fatal_error: Option<EngineError> = None;

        loop {
            if cancel.is_cancelled() && !cancelled {
                cancelled = true;
                run_cancel.cancel();
            }

            if !cancelled && fatal_error.is_none() {
                match self
                    .advance_scheduler(
                        &run_id,
                        &topology,
                        &mut scheduler,
                        &semaphore,
                        &acquired_worktrees,
                        &shared_run_tokens,
                        &run_cancel,
                        &mut join_set,
                    )
                    .await
                {
                    Ok(()) => {}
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
                () = cancel.cancelled(), if !cancelled => {
                    cancelled = true;
                    run_cancel.cancel();
                }
                maybe_joined = join_set.join_next() => {
                    if let Some(join_result) = maybe_joined {
                        match join_result {
                            Ok(task_result) => {
                                self.handle_harness_completion(
                                    &run_id,
                                    &topology,
                                    &mut scheduler,
                                    task_result,
                                    &mut cancelled,
                                    &mut fatal_error,
                                    &run_cancel,
                                )
                                .await;
                            }
                            Err(join_err) => {
                                if fatal_error.is_none() {
                                    fatal_error = Some(EngineError::Execution(format!(
                                        "harness task panicked or aborted: {join_err}"
                                    )));
                                }
                                run_cancel.cancel();
                            }
                        }
                    }
                }
            }
        }

        // Guaranteed worktree cleanup on completion, failure, or cancellation.
        self.release_all_worktrees(&run_id, &acquired_worktrees)
            .await;

        let total_tokens = *shared_run_tokens.lock().await;

        if cancelled {
            self.services
                .event_sink
                .emit(RunEvent::RunStateChanged {
                    run_id: run_id.clone(),
                    status: RunStatus::Cancelled,
                    timestamp_unix_ms: now_unix_ms(),
                    error: None,
                })
                .await;
            return Err(EngineError::Cancelled);
        }

        if let Some(err) = fatal_error {
            self.services
                .event_sink
                .emit(RunEvent::RunStateChanged {
                    run_id: run_id.clone(),
                    status: RunStatus::Failed,
                    timestamp_unix_ms: now_unix_ms(),
                    error: Some(err.to_string()),
                })
                .await;
            return Err(err);
        }

        self.services
            .event_sink
            .emit(RunEvent::RunStateChanged {
                run_id: run_id.clone(),
                status: RunStatus::Succeeded,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
            })
            .await;

        Ok(RunExecutionReport {
            run_id,
            status: RunStatus::Succeeded,
            total_tokens,
            nodes: scheduler.snapshots,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn advance_scheduler(
        &self,
        run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        semaphore: &Arc<Semaphore>,
        acquired_worktrees: &Arc<Mutex<BTreeMap<NodeId, PathBuf>>>,
        shared_run_tokens: &Arc<Mutex<TokenUsage>>,
        run_cancel: &CancellationToken,
        join_set: &mut JoinSet<HarnessTaskResult>,
    ) -> Result<(), EngineError> {
        loop {
            if run_cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }

            let mut progressed = false;

            let node_ids: Vec<NodeId> = topology.nodes.keys().cloned().collect();
            for node_id in node_ids {
                if run_cancel.is_cancelled() {
                    return Err(EngineError::Cancelled);
                }

                let Some(node) = topology.nodes.get(&node_id) else {
                    continue;
                };

                match &node.kind {
                    NodeKind::Start {} => {
                        if scheduler.is_non_loop_node_ready(topology, &node_id) {
                            let start_val = FlowValue::Text("start".to_owned());
                            self.execute_input_node(run_id, topology, scheduler, node, &start_val)
                                .await;
                            progressed = true;
                        }
                    }
                    NodeKind::End {} => {
                        // Exclusively a non-executable visual representation of flow termination.
                    }
                    NodeKind::Input { value } => {
                        if scheduler.is_non_loop_node_ready(topology, &node_id) {
                            self.execute_input_node(run_id, topology, scheduler, node, value)
                                .await;
                            progressed = true;
                        }
                    }
                    NodeKind::LoopController { policy } => {
                        if scheduler.is_loop_ready_for_entry(topology, &node_id) {
                            self.enter_loop_controller(run_id, topology, scheduler, node)
                                .await;
                            progressed = true;
                        } else if scheduler.is_loop_ready_for_evaluation(topology, &node_id) {
                            self.evaluate_loop_controller(
                                run_id,
                                topology,
                                scheduler,
                                node,
                                policy,
                                acquired_worktrees,
                                shared_run_tokens,
                            )
                            .await?;
                            progressed = true;
                        }
                    }
                    NodeKind::Harness {
                        cli_bin,
                        args_template,
                        prompt_template,
                        output_globs,
                    } => {
                        if scheduler.is_non_loop_node_ready(topology, &node_id) {
                            let (inputs, all_skipped) =
                                scheduler.collect_forward_inputs(topology, &node_id);
                            scheduler.mark_forward_inputs_consumed(topology, &node_id);

                            let next_iteration = scheduler.increment_node_iteration(&node_id);

                            if all_skipped {
                                self.skip_harness_node(
                                    run_id,
                                    topology,
                                    scheduler,
                                    node,
                                    next_iteration,
                                )
                                .await;
                                progressed = true;
                            } else {
                                scheduler.in_flight.insert(node_id.clone());
                                if let Some(snap) = scheduler.snapshots.get_mut(&node_id) {
                                    snap.status = NodeRunStatus::Running;
                                    snap.iteration = next_iteration;
                                    snap.error = None;
                                }

                                let prev_clean_snapshot = scheduler
                                    .node_runtime
                                    .get(&node_id)
                                    .and_then(|rt| rt.last_clean_snapshot.clone());

                                let already_acquired =
                                    acquired_worktrees.lock().await.contains_key(&node_id);

                                let params = HarnessSpawnParams {
                                    run_id: run_id.clone(),
                                    node: node.clone(),
                                    iteration: next_iteration,
                                    cli_bin: cli_bin.clone(),
                                    args_template: args_template.clone(),
                                    prompt_template: prompt_template.clone(),
                                    output_globs: output_globs.clone(),
                                    inputs,
                                    prev_clean_snapshot,
                                    already_acquired_worktree: already_acquired,
                                    data_dir: self.config.data_dir.clone(),
                                    services: self.services.clone(),
                                    semaphore: Arc::clone(semaphore),
                                    acquired_worktrees: Arc::clone(acquired_worktrees),
                                    shared_run_tokens: Arc::clone(shared_run_tokens),
                                    node_cancel: run_cancel.child_token(),
                                };

                                join_set.spawn(run_harness_task(params));
                                progressed = true;
                            }
                        }
                    }
                }
            }

            if !progressed {
                break;
            }
        }

        Ok(())
    }

    async fn execute_input_node(
        &self,
        run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        node: &FlowNode,
        value: &FlowValue,
    ) {
        let iteration = scheduler.increment_node_iteration(&node.id);
        scheduler.mark_forward_inputs_consumed(topology, &node.id);

        self.services
            .event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: run_id.clone(),
                node_id: node.id.clone(),
                status: NodeRunStatus::Running,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
            })
            .await;

        let mut outputs = BTreeMap::new();
        if node.outputs.is_empty() {
            outputs.insert(PortId::from(ports::INPUT_OUT), value.clone());
        } else {
            for port in &node.outputs {
                outputs.insert(port.id.clone(), value.clone());
            }
        }

        for (port_id, out_val) in &outputs {
            self.services
                .event_sink
                .emit(RunEvent::NodeOutputProduced {
                    run_id: run_id.clone(),
                    node_id: node.id.clone(),
                    port_id: port_id.clone(),
                    value: out_val.clone(),
                })
                .await;
        }

        if let Some(snap) = scheduler.snapshots.get_mut(&node.id) {
            snap.status = NodeRunStatus::Succeeded;
            snap.iteration = iteration;
            snap.outputs = outputs.clone();
        }

        self.services
            .event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: run_id.clone(),
                node_id: node.id.clone(),
                status: NodeRunStatus::Succeeded,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
            })
            .await;

        scheduler.publish_node_outputs(topology, &node.id, &outputs);
    }

    async fn skip_harness_node(
        &self,
        run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        node: &FlowNode,
        iteration: u32,
    ) {
        let mut outputs = BTreeMap::new();
        if node.outputs.is_empty() {
            for port_name in [
                ports::HARNESS_OUT_WORKSPACE,
                ports::HARNESS_OUT_RESULT,
                ports::HARNESS_OUT_TEXT,
                ports::HARNESS_OUT_ASSET,
            ] {
                outputs.insert(PortId::from(port_name), FlowValue::Skip);
            }
        } else {
            for port in &node.outputs {
                outputs.insert(port.id.clone(), FlowValue::Skip);
            }
        }

        for (port_id, out_val) in &outputs {
            self.services
                .event_sink
                .emit(RunEvent::NodeOutputProduced {
                    run_id: run_id.clone(),
                    node_id: node.id.clone(),
                    port_id: port_id.clone(),
                    value: out_val.clone(),
                })
                .await;
        }

        if let Some(snap) = scheduler.snapshots.get_mut(&node.id) {
            snap.status = NodeRunStatus::Skipped;
            snap.iteration = iteration;
            snap.outputs = outputs.clone();
        }

        self.services
            .event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: run_id.clone(),
                node_id: node.id.clone(),
                status: NodeRunStatus::Skipped,
                iteration,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
            })
            .await;

        scheduler.publish_node_outputs(topology, &node.id, &outputs);
    }

    async fn enter_loop_controller(
        &self,
        run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        node: &FlowNode,
    ) {
        let (inputs, all_skipped) = scheduler.collect_forward_inputs(topology, &node.id);
        scheduler.mark_forward_inputs_consumed(topology, &node.id);

        if all_skipped {
            let mut outputs = BTreeMap::new();
            outputs.insert(PortId::from(ports::LOOP_CONTINUE), FlowValue::Skip);
            outputs.insert(PortId::from(ports::LOOP_EXIT), FlowValue::Skip);
            outputs.insert(PortId::from(ports::LOOP_BREAK_REASON), FlowValue::Skip);

            for (port_id, out_val) in &outputs {
                self.services
                    .event_sink
                    .emit(RunEvent::NodeOutputProduced {
                        run_id: run_id.clone(),
                        node_id: node.id.clone(),
                        port_id: port_id.clone(),
                        value: out_val.clone(),
                    })
                    .await;
            }

            if let Some(loop_state) = scheduler.loop_states.get_mut(&node.id) {
                loop_state.phase = LoopPhase::Skipped;
            }

            if let Some(snap) = scheduler.snapshots.get_mut(&node.id) {
                snap.status = NodeRunStatus::Skipped;
                snap.iteration = 0;
                snap.outputs = outputs.clone();
            }

            self.services
                .event_sink
                .emit(RunEvent::NodeStateChanged {
                    run_id: run_id.clone(),
                    node_id: node.id.clone(),
                    status: NodeRunStatus::Skipped,
                    iteration: 0,
                    timestamp_unix_ms: now_unix_ms(),
                    error: None,
                })
                .await;

            scheduler.publish_node_outputs(topology, &node.id, &outputs);
            return;
        }

        let entry_value = select_loop_entry_value(&inputs);

        self.services
            .event_sink
            .emit(RunEvent::NodeStateChanged {
                run_id: run_id.clone(),
                node_id: node.id.clone(),
                status: NodeRunStatus::Running,
                iteration: 0,
                timestamp_unix_ms: now_unix_ms(),
                error: None,
            })
            .await;

        let mut outputs = BTreeMap::new();
        outputs.insert(PortId::from(ports::LOOP_CONTINUE), entry_value.clone());
        outputs.insert(PortId::from(ports::LOOP_EXIT), FlowValue::Skip);
        outputs.insert(PortId::from(ports::LOOP_BREAK_REASON), FlowValue::Skip);

        for (port_id, out_val) in &outputs {
            self.services
                .event_sink
                .emit(RunEvent::NodeOutputProduced {
                    run_id: run_id.clone(),
                    node_id: node.id.clone(),
                    port_id: port_id.clone(),
                    value: out_val.clone(),
                })
                .await;
        }

        if let Some(snap) = scheduler.snapshots.get_mut(&node.id) {
            snap.status = NodeRunStatus::Running;
            snap.iteration = 0;
            snap.outputs = outputs;
        }

        if let Some(loop_state) = scheduler.loop_states.get_mut(&node.id) {
            loop_state.phase = LoopPhase::RunningBody;
            loop_state.current_iteration = 1;
            loop_state.started_at = Some(Instant::now());
            loop_state.loop_tokens = TokenUsage::default();
            loop_state.entry_value = entry_value.clone();
            loop_state.iteration_worst_quota = QuotaStatus::Healthy;
            loop_state.iteration_body_outputs.clear();
            loop_state.executed_in_current_iter.clear();
        }

        scheduler.publish_loop_continue_step(topology, &node.id, entry_value);
    }

    #[allow(clippy::too_many_arguments)]
    async fn evaluate_loop_controller(
        &self,
        run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        node: &FlowNode,
        policy: &LoopPolicy,
        acquired_worktrees: &Arc<Mutex<BTreeMap<NodeId, PathBuf>>>,
        shared_run_tokens: &Arc<Mutex<TokenUsage>>,
    ) -> Result<(), EngineError> {
        let Some(loop_state) = scheduler.loop_states.get(&node.id).cloned() else {
            return Err(EngineError::Execution(format!(
                "missing loop state for controller {}",
                node.id
            )));
        };

        let current_iteration = loop_state.current_iteration;
        let feedback_inputs = scheduler.collect_loopback_inputs(topology, &node.id);
        scheduler.mark_loopback_inputs_consumed(topology, &node.id);

        // Assemble outputs for `evaluate_loop_break`:
        // 1. All outputs recorded from loop-body nodes during this iteration.
        // 2. Outputs from the direct LoopBack source node(s) (taking priority).
        // 3. Feedback edge target ports (e.g., `feedback`).
        let mut eval_outputs = loop_state.iteration_body_outputs.clone();
        if let Some(loopback_edges) = topology.loopback_in_edges.get(&node.id) {
            for edge in loopback_edges {
                if let Some(src_snap) = scheduler.snapshots.get(&edge.source_node) {
                    for (port_id, val) in &src_snap.outputs {
                        eval_outputs.insert(port_id.clone(), val.clone());
                    }
                }
            }
        }
        for (port_id, val) in &feedback_inputs {
            eval_outputs.insert(port_id.clone(), val.clone());
        }

        let elapsed_ms = loop_state.started_at.map_or(0, |started| {
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
        });
        let run_tokens = *shared_run_tokens.lock().await;

        let ctx = ExecutionContext {
            iteration: current_iteration,
            elapsed_ms,
            loop_tokens: loop_state.loop_tokens,
            run_tokens,
            quota: loop_state.iteration_worst_quota.clone(),
        };

        let feedback_value = select_loop_feedback_value(&feedback_inputs, &loop_state.entry_value);

        match evaluate_loop_break(policy, &ctx, &eval_outputs) {
            None => {
                let next_iteration = current_iteration.saturating_add(1);
                tracing::debug!(
                    %run_id,
                    node_id = %node.id,
                    completed_iteration = current_iteration,
                    next_iteration,
                    "loop continuing to next iteration"
                );

                let mut outputs = BTreeMap::new();
                outputs.insert(PortId::from(ports::LOOP_CONTINUE), feedback_value.clone());
                outputs.insert(PortId::from(ports::LOOP_EXIT), FlowValue::Skip);
                outputs.insert(PortId::from(ports::LOOP_BREAK_REASON), FlowValue::Skip);

                for (port_id, out_val) in &outputs {
                    self.services
                        .event_sink
                        .emit(RunEvent::NodeOutputProduced {
                            run_id: run_id.clone(),
                            node_id: node.id.clone(),
                            port_id: port_id.clone(),
                            value: out_val.clone(),
                        })
                        .await;
                }

                if let Some(snap) = scheduler.snapshots.get_mut(&node.id) {
                    snap.iteration = current_iteration;
                    snap.quota_status = ctx.quota.clone();
                    snap.outputs = outputs;
                }

                if let Some(state) = scheduler.loop_states.get_mut(&node.id) {
                    state.current_iteration = next_iteration;
                    state.iteration_worst_quota = QuotaStatus::Healthy;
                    state.iteration_body_outputs.clear();
                    state.executed_in_current_iter.clear();
                }

                scheduler.reset_loop_body_for_next_iteration(topology, &node.id);
                scheduler.publish_loop_continue_step(topology, &node.id, feedback_value);
            }
            Some(reason) => {
                let needs_rollback = break_reason_requires_rollback(&reason);
                let mut rolled_back_to_ref: Option<String> = None;
                let mut rolled_back_snapshot: Option<GitSnapshot> = None;

                if needs_rollback {
                    // Prioritize LoopBack source nodes first, then any remaining body nodes.
                    let mut candidate_nodes: Vec<NodeId> = Vec::new();
                    if let Some(loopback_edges) = topology.loopback_in_edges.get(&node.id) {
                        for edge in loopback_edges {
                            if !candidate_nodes.contains(&edge.source_node) {
                                candidate_nodes.push(edge.source_node.clone());
                            }
                        }
                    }
                    if let Some(body_nodes) = topology.loop_body_nodes.get(&node.id) {
                        for body_node_id in body_nodes {
                            if !candidate_nodes.contains(body_node_id) {
                                candidate_nodes.push(body_node_id.clone());
                            }
                        }
                    }

                    let worktrees_guard = acquired_worktrees.lock().await;
                    let worktrees_snapshot = worktrees_guard.clone();
                    drop(worktrees_guard);

                    for body_node_id in candidate_nodes {
                        if !loop_state.executed_in_current_iter.contains(&body_node_id) {
                            continue;
                        }

                        let already_rolled_back = scheduler
                            .node_runtime
                            .get(&body_node_id)
                            .is_some_and(|rt| rt.rolled_back_at_iter == Some(current_iteration));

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
                            self.services
                                .worktree_driver
                                .rollback(wt_path, &prev_snap.hidden_ref)
                                .await?;

                            if let Some(rt) = scheduler.node_runtime.get_mut(&body_node_id) {
                                rt.last_clean_snapshot = Some(prev_snap.clone());
                                rt.rolled_back_at_iter = Some(current_iteration);
                                rt.rolled_back_to_ref = Some(prev_snap.hidden_ref.clone());
                            }

                            if let Some(body_snap) = scheduler.snapshots.get_mut(&body_node_id) {
                                body_snap.status = NodeRunStatus::RolledBack;
                                body_snap.outputs.insert(
                                    PortId::from(ports::HARNESS_OUT_WORKSPACE),
                                    FlowValue::Workspace(prev_snap.clone()),
                                );
                            }

                            self.services
                                .event_sink
                                .emit(RunEvent::NodeStateChanged {
                                    run_id: run_id.clone(),
                                    node_id: body_node_id.clone(),
                                    status: NodeRunStatus::RolledBack,
                                    iteration: current_iteration,
                                    timestamp_unix_ms: now_unix_ms(),
                                    error: None,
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
                    None => feedback_value,
                };

                self.services
                    .event_sink
                    .emit(RunEvent::LoopBreakTriggered {
                        run_id: run_id.clone(),
                        node_id: node.id.clone(),
                        iteration: current_iteration,
                        reason: reason.clone(),
                        rolled_back_to_ref,
                    })
                    .await;

                let reason_json = serde_json::to_value(&reason).map_err(|err| {
                    EngineError::Execution(format!("failed to serialize BreakReason: {err}"))
                })?;

                let mut outputs = BTreeMap::new();
                outputs.insert(PortId::from(ports::LOOP_EXIT), exit_value.clone());
                outputs.insert(
                    PortId::from(ports::LOOP_BREAK_REASON),
                    FlowValue::Json(reason_json.clone()),
                );
                outputs.insert(PortId::from(ports::LOOP_CONTINUE), FlowValue::Skip);

                for (port_id, out_val) in &outputs {
                    self.services
                        .event_sink
                        .emit(RunEvent::NodeOutputProduced {
                            run_id: run_id.clone(),
                            node_id: node.id.clone(),
                            port_id: port_id.clone(),
                            value: out_val.clone(),
                        })
                        .await;
                }

                if let Some(state) = scheduler.loop_states.get_mut(&node.id) {
                    state.phase = LoopPhase::Exited;
                }

                if let Some(snap) = scheduler.snapshots.get_mut(&node.id) {
                    snap.status = NodeRunStatus::Succeeded;
                    snap.iteration = current_iteration;
                    snap.quota_status = ctx.quota.clone();
                    snap.break_reason = Some(reason);
                    snap.outputs = outputs;
                }

                self.services
                    .event_sink
                    .emit(RunEvent::NodeStateChanged {
                        run_id: run_id.clone(),
                        node_id: node.id.clone(),
                        status: NodeRunStatus::Succeeded,
                        iteration: current_iteration,
                        timestamp_unix_ms: now_unix_ms(),
                        error: None,
                    })
                    .await;

                scheduler.publish_loop_exit_step(
                    topology,
                    &node.id,
                    exit_value,
                    FlowValue::Json(reason_json),
                );
            }
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_harness_completion(
        &self,
        _run_id: &RunId,
        topology: &GraphTopology,
        scheduler: &mut SchedulerState,
        task_result: HarnessTaskResult,
        cancelled: &mut bool,
        fatal_error: &mut Option<EngineError>,
        run_cancel: &CancellationToken,
    ) {
        let node_id = task_result.node_id;
        scheduler.in_flight.remove(&node_id);

        match task_result.outcome {
            HarnessTaskOutcome::Completed(completed) => {
                let runtime = scheduler.node_runtime.entry(node_id.clone()).or_default();
                if completed.rolled_back {
                    runtime.rolled_back_at_iter = Some(completed.iteration);
                    runtime.rolled_back_to_ref = completed.rolled_back_to_ref.clone();
                    if let Some(clean_snap) = completed.clean_snapshot {
                        runtime.last_clean_snapshot = Some(clean_snap);
                    }
                } else if let Some(new_snap) = completed.clean_snapshot {
                    runtime.prev_clean_snapshot = runtime.last_clean_snapshot.take();
                    runtime.last_clean_snapshot = Some(new_snap);
                    runtime.rolled_back_at_iter = None;
                    runtime.rolled_back_to_ref = None;
                }

                if let Some(snap) = scheduler.snapshots.get_mut(&node_id) {
                    snap.status = if completed.rolled_back {
                        NodeRunStatus::RolledBack
                    } else {
                        NodeRunStatus::Succeeded
                    };
                    snap.iteration = completed.iteration;
                    snap.token_usage = snap.token_usage.saturating_add(&completed.token_usage);
                    snap.quota_status = completed.quota_status.clone();
                    snap.outputs = completed.outputs.clone();
                    if completed.log_asset.is_some() {
                        snap.log_asset = completed.log_asset;
                    }
                    snap.error = None;
                }

                // Update enclosing active LoopControllers that own this body node.
                for (loop_id, body_nodes) in &topology.loop_body_nodes {
                    if body_nodes.contains(&node_id)
                        && let Some(loop_state) = scheduler.loop_states.get_mut(loop_id)
                        && loop_state.phase == LoopPhase::RunningBody
                    {
                        loop_state.loop_tokens = loop_state
                            .loop_tokens
                            .saturating_add(&completed.token_usage);
                        loop_state.iteration_worst_quota = merge_quota_status(
                            &loop_state.iteration_worst_quota,
                            &completed.quota_status,
                        );
                        loop_state.executed_in_current_iter.insert(node_id.clone());
                        for (port_id, val) in &completed.outputs {
                            loop_state
                                .iteration_body_outputs
                                .insert(port_id.clone(), val.clone());
                        }
                    }
                }

                scheduler.publish_node_outputs(topology, &node_id, &completed.outputs);
            }
            HarnessTaskOutcome::Cancelled {
                iteration,
                log_asset,
            } => {
                if let Some(snap) = scheduler.snapshots.get_mut(&node_id) {
                    snap.status = NodeRunStatus::Cancelled;
                    snap.iteration = iteration;
                    if log_asset.is_some() {
                        snap.log_asset = log_asset;
                    }
                }
                *cancelled = true;
                run_cancel.cancel();
            }
            HarnessTaskOutcome::Failed {
                iteration,
                error,
                rolled_back,
                log_asset,
            } => {
                if let Some(snap) = scheduler.snapshots.get_mut(&node_id) {
                    snap.status = if rolled_back {
                        NodeRunStatus::RolledBack
                    } else {
                        NodeRunStatus::Failed
                    };
                    snap.iteration = iteration;
                    snap.error = Some(error.to_string());
                    if log_asset.is_some() {
                        snap.log_asset = log_asset;
                    }
                }
                if fatal_error.is_none() {
                    *fatal_error = Some(error);
                }
                run_cancel.cancel();
            }
        }
    }

    async fn release_all_worktrees(
        &self,
        run_id: &RunId,
        acquired_worktrees: &Arc<Mutex<BTreeMap<NodeId, PathBuf>>>,
    ) {
        let node_ids: Vec<NodeId> = {
            let guard = acquired_worktrees.lock().await;
            guard.keys().cloned().collect()
        };

        for node_id in node_ids {
            if let Err(err) = self
                .services
                .worktree_driver
                .release(run_id, &node_id)
                .await
            {
                tracing::warn!(
                    %run_id,
                    %node_id,
                    error = %err,
                    "failed to release worktree lease"
                );
            }
        }
    }
}

struct HarnessSpawnParams {
    run_id: RunId,
    node: FlowNode,
    iteration: u32,
    cli_bin: String,
    args_template: Vec<String>,
    prompt_template: String,
    output_globs: Vec<String>,
    inputs: BTreeMap<PortId, FlowValue>,
    prev_clean_snapshot: Option<GitSnapshot>,
    already_acquired_worktree: bool,
    data_dir: PathBuf,
    services: CoordinatorServices,
    semaphore: Arc<Semaphore>,
    acquired_worktrees: Arc<Mutex<BTreeMap<NodeId, PathBuf>>>,
    shared_run_tokens: Arc<Mutex<TokenUsage>>,
    node_cancel: CancellationToken,
}

struct HarnessCompletedData {
    iteration: u32,
    token_usage: TokenUsage,
    quota_status: QuotaStatus,
    outputs: BTreeMap<PortId, FlowValue>,
    log_asset: Option<AssetHandle>,
    clean_snapshot: Option<GitSnapshot>,
    rolled_back: bool,
    rolled_back_to_ref: Option<String>,
}

enum HarnessTaskOutcome {
    Completed(Box<HarnessCompletedData>),
    Cancelled {
        iteration: u32,
        log_asset: Option<AssetHandle>,
    },
    Failed {
        iteration: u32,
        error: EngineError,
        rolled_back: bool,
        log_asset: Option<AssetHandle>,
    },
}

struct HarnessTaskResult {
    node_id: NodeId,
    outcome: HarnessTaskOutcome,
}

async fn run_harness_task(params: HarnessSpawnParams) -> HarnessTaskResult {
    let node_id = params.node.id.clone();
    let iteration = params.iteration;

    let _permit = tokio::select! {
        biased;
        () = params.node_cancel.cancelled() => {
            params
                .services
                .event_sink
                .emit(RunEvent::NodeStateChanged {
                    run_id: params.run_id.clone(),
                    node_id: node_id.clone(),
                    status: NodeRunStatus::Cancelled,
                    iteration,
                    timestamp_unix_ms: now_unix_ms(),
                    error: None,
                })
                .await;
            return HarnessTaskResult {
                node_id,
                outcome: HarnessTaskOutcome::Cancelled {
                    iteration,
                    log_asset: None,
                },
            };
        }
        permit_res = Arc::clone(&params.semaphore).acquire_owned() => {
            match permit_res {
                Ok(permit) => permit,
                Err(_) => {
                    return HarnessTaskResult {
                        node_id,
                        outcome: HarnessTaskOutcome::Failed {
                            iteration,
                            error: EngineError::Execution("concurrency semaphore closed".to_owned()),
                            rolled_back: false,
                            log_asset: None,
                        },
                    };
                }
            }
        }
    };

    params
        .services
        .event_sink
        .emit(RunEvent::NodeStateChanged {
            run_id: params.run_id.clone(),
            node_id: node_id.clone(),
            status: NodeRunStatus::Running,
            iteration,
            timestamp_unix_ms: now_unix_ms(),
            error: None,
        })
        .await;

    let run_root = params.data_dir.join("runs").join(params.run_id.as_str());
    let scratch_dir = run_root.join("scratch").join(node_id.as_str());
    let logs_dir = run_root.join("logs");
    let log_file = logs_dir.join(format!("{}.log", node_id.as_str()));

    if let Err(io_err) = tokio::fs::create_dir_all(&scratch_dir).await {
        return emit_and_return_failure(
            &params,
            EngineError::Contract(ContractError::Io(io_err)),
            false,
            None,
        )
        .await;
    }
    if let Err(io_err) = tokio::fs::create_dir_all(&logs_dir).await {
        return emit_and_return_failure(
            &params,
            EngineError::Contract(ContractError::Io(io_err)),
            false,
            None,
        )
        .await;
    }

    let base_workspace = extract_workspace_input(&params.inputs);
    let mut worktree_path: Option<PathBuf> = None;

    let workdir = if let Some(base_snap) = base_workspace {
        let reuse_existing = iteration > 1 && params.already_acquired_worktree;
        match params
            .services
            .worktree_driver
            .acquire(&params.run_id, &node_id, &base_snap, reuse_existing)
            .await
        {
            Ok(path) => {
                params
                    .acquired_worktrees
                    .lock()
                    .await
                    .insert(node_id.clone(), path.clone());
                worktree_path = Some(path.clone());
                path
            }
            Err(err) => {
                return emit_and_return_failure(&params, EngineError::Contract(err), false, None)
                    .await;
            }
        }
    } else {
        scratch_dir.clone()
    };

    // Materialize any `FlowValue::Asset` inputs into `{workdir}/.flow-inputs/{port_id}/{filename}`.
    for (port_id, value) in &params.inputs {
        match value {
            FlowValue::Asset(handle) => {
                let dest_dir = workdir.join(".flow-inputs").join(port_id.as_str());
                if let Err(io_err) = tokio::fs::create_dir_all(&dest_dir).await {
                    return emit_and_return_failure(
                        &params,
                        EngineError::Contract(ContractError::Io(io_err)),
                        false,
                        None,
                    )
                    .await;
                }
                let safe_filename = Path::new(&handle.filename)
                    .file_name()
                    .unwrap_or_else(|| OsStr::new("asset.bin"));
                let dest_path = dest_dir.join(safe_filename);
                if let Err(err) = params
                    .services
                    .asset_store
                    .materialize(&handle.hash, &dest_path)
                    .await
                {
                    return emit_and_return_failure(
                        &params,
                        EngineError::Contract(err),
                        false,
                        None,
                    )
                    .await;
                }
            }
            FlowValue::Text(_) | FlowValue::Json(_) | FlowValue::Workspace(_) | FlowValue::Skip => {
            }
        }
    }

    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(256);
    let log_sink = Arc::clone(&params.services.event_sink);
    let log_run_id = params.run_id.clone();
    let log_forwarder = tokio::spawn(async move {
        while let Some(chunk) = log_rx.recv().await {
            let text = String::from_utf8_lossy(&chunk.bytes).into_owned();
            log_sink
                .emit(RunEvent::NodeLogChunk {
                    run_id: log_run_id.clone(),
                    node_id: chunk.node_id,
                    stream: chunk.stream,
                    text,
                    timestamp_unix_ms: chunk.timestamp_unix_ms,
                })
                .await;
        }
    });

    let request = HarnessRequest {
        run_id: params.run_id.clone(),
        node_id: node_id.clone(),
        iteration,
        cli_bin: params.cli_bin.clone(),
        args_template: params.args_template.clone(),
        prompt_template: params.prompt_template.clone(),
        output_globs: params.output_globs.clone(),
        workdir: workdir.clone(),
        scratch_dir,
        log_file: log_file.clone(),
        inputs: params.inputs.clone(),
        env_overrides: BTreeMap::new(),
    };

    let exec_result = params
        .services
        .harness_adapter
        .execute(request, log_tx, params.node_cancel.clone())
        .await;

    // Ensure all emitted log chunks are flushed before sealing or reporting state transitions.
    let _ = log_forwarder.await;

    let log_asset = seal_log_file_if_present(&params, &log_file).await;

    match exec_result {
        Err(ContractError::Cancelled) => {
            params
                .services
                .event_sink
                .emit(RunEvent::NodeStateChanged {
                    run_id: params.run_id.clone(),
                    node_id: node_id.clone(),
                    status: NodeRunStatus::Cancelled,
                    iteration,
                    timestamp_unix_ms: now_unix_ms(),
                    error: None,
                })
                .await;
            HarnessTaskResult {
                node_id,
                outcome: HarnessTaskOutcome::Cancelled {
                    iteration,
                    log_asset,
                },
            }
        }
        Err(err) => {
            let rolled_back =
                rollback_on_failure_if_possible(&params, worktree_path.as_deref()).await;
            emit_and_return_failure(&params, EngineError::Contract(err), rolled_back, log_asset)
                .await
        }
        Ok(outcome) => {
            finalize_harness_outcome(&params, worktree_path.as_deref(), outcome, log_asset).await
        }
    }
}

async fn finalize_harness_outcome(
    params: &HarnessSpawnParams,
    worktree_path: Option<&Path>,
    outcome: HarnessOutcome,
    log_asset: Option<AssetHandle>,
) -> HarnessTaskResult {
    let node_id = params.node.id.clone();
    let iteration = params.iteration;

    let updated_run_tokens = {
        let mut guard = params.shared_run_tokens.lock().await;
        *guard = guard.saturating_add(&outcome.token_usage);
        *guard
    };

    params
        .services
        .event_sink
        .emit(RunEvent::NodeTelemetry {
            run_id: params.run_id.clone(),
            node_id: node_id.clone(),
            iteration,
            token_usage: outcome.token_usage,
            run_tokens: updated_run_tokens,
            quota_status: outcome.quota_status.clone(),
        })
        .await;

    let is_quota_exhausted = is_quota_exhausted(&outcome.quota_status);

    // Treat a non-zero exit code without quota exhaustion and without structured JSON as failure.
    if outcome.exit_code != 0 && !is_quota_exhausted && outcome.stdout_json.is_none() {
        let rolled_back = rollback_on_failure_if_possible(params, worktree_path).await;
        return emit_and_return_failure(
            params,
            EngineError::Execution(format!(
                "harness node {} exited with status {}",
                node_id, outcome.exit_code
            )),
            rolled_back,
            log_asset,
        )
        .await;
    }

    let mut outputs = BTreeMap::new();
    let mut rolled_back = false;
    let mut rolled_back_to_ref: Option<String> = None;
    let mut clean_snapshot: Option<GitSnapshot> = None;

    if let Some(wt_path) = worktree_path {
        if is_quota_exhausted && let Some(prev_snap) = params.prev_clean_snapshot.clone() {
            if let Err(err) = params
                .services
                .worktree_driver
                .rollback(wt_path, &prev_snap.hidden_ref)
                .await
            {
                return emit_and_return_failure(
                    params,
                    EngineError::Contract(err),
                    false,
                    log_asset,
                )
                .await;
            }
            rolled_back = true;
            rolled_back_to_ref = Some(prev_snap.hidden_ref.clone());
            outputs.insert(
                PortId::from(ports::HARNESS_OUT_WORKSPACE),
                FlowValue::Workspace(prev_snap.clone()),
            );
            clean_snapshot = Some(prev_snap);
        } else {
            let hidden_ref = format!(
                "refs/flows/{}/{}/iter_{}",
                params.run_id, node_id, iteration
            );
            match params
                .services
                .worktree_driver
                .checkpoint(wt_path, &hidden_ref)
                .await
            {
                Ok(snap) => {
                    outputs.insert(
                        PortId::from(ports::HARNESS_OUT_WORKSPACE),
                        FlowValue::Workspace(snap.clone()),
                    );
                    clean_snapshot = Some(snap);
                }
                Err(err) => {
                    return emit_and_return_failure(
                        params,
                        EngineError::Contract(err),
                        false,
                        log_asset,
                    )
                    .await;
                }
            }
        }
    }

    let mut first_captured_asset: Option<AssetHandle> = None;
    for captured_path in &outcome.captured_files {
        let (kind, mime) = classify_captured_file(captured_path);
        match params
            .services
            .asset_store
            .put_file(captured_path, kind, mime, &node_id)
            .await
        {
            Ok(handle) => {
                if first_captured_asset.is_none() {
                    first_captured_asset = Some(handle);
                }
            }
            Err(err) => {
                return emit_and_return_failure(
                    params,
                    EngineError::Contract(err),
                    rolled_back,
                    log_asset,
                )
                .await;
            }
        }
    }
    if let Some(asset_handle) = first_captured_asset {
        outputs.insert(
            PortId::from(ports::HARNESS_OUT_ASSET),
            FlowValue::Asset(asset_handle),
        );
    }

    if let Some(json_val) = outcome.stdout_json {
        outputs.insert(
            PortId::from(ports::HARNESS_OUT_RESULT),
            FlowValue::Json(json_val),
        );
    }
    outputs.insert(
        PortId::from(ports::HARNESS_OUT_TEXT),
        FlowValue::Text(outcome.stdout_text),
    );

    for (port_id, value) in &outputs {
        params
            .services
            .event_sink
            .emit(RunEvent::NodeOutputProduced {
                run_id: params.run_id.clone(),
                node_id: node_id.clone(),
                port_id: port_id.clone(),
                value: value.clone(),
            })
            .await;
    }

    let final_status = if rolled_back {
        NodeRunStatus::RolledBack
    } else {
        NodeRunStatus::Succeeded
    };

    params
        .services
        .event_sink
        .emit(RunEvent::NodeStateChanged {
            run_id: params.run_id.clone(),
            node_id: node_id.clone(),
            status: final_status,
            iteration,
            timestamp_unix_ms: now_unix_ms(),
            error: None,
        })
        .await;

    HarnessTaskResult {
        node_id,
        outcome: HarnessTaskOutcome::Completed(Box::new(HarnessCompletedData {
            iteration,
            token_usage: outcome.token_usage,
            quota_status: outcome.quota_status,
            outputs,
            log_asset,
            clean_snapshot,
            rolled_back,
            rolled_back_to_ref,
        })),
    }
}

async fn seal_log_file_if_present(
    params: &HarnessSpawnParams,
    log_file: &Path,
) -> Option<AssetHandle> {
    if !tokio::fs::try_exists(log_file).await.unwrap_or(false) {
        return None;
    }
    match params
        .services
        .asset_store
        .put_file(log_file, AssetKind::Log, "text/plain", &params.node.id)
        .await
    {
        Ok(log_asset) => {
            params
                .services
                .event_sink
                .emit(RunEvent::NodeLogSealed {
                    run_id: params.run_id.clone(),
                    node_id: params.node.id.clone(),
                    log_asset: log_asset.clone(),
                })
                .await;
            Some(log_asset)
        }
        Err(err) => {
            tracing::warn!(
                run_id = %params.run_id,
                node_id = %params.node.id,
                error = %err,
                "failed to seal node log file into CAS"
            );
            None
        }
    }
}

async fn rollback_on_failure_if_possible(
    params: &HarnessSpawnParams,
    worktree_path: Option<&Path>,
) -> bool {
    let (Some(wt_path), Some(prev_snap)) = (worktree_path, &params.prev_clean_snapshot) else {
        return false;
    };

    match params
        .services
        .worktree_driver
        .rollback(wt_path, &prev_snap.hidden_ref)
        .await
    {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!(
                run_id = %params.run_id,
                node_id = %params.node.id,
                hidden_ref = %prev_snap.hidden_ref,
                error = %err,
                "failed to rollback worktree after execution error"
            );
            false
        }
    }
}

async fn emit_and_return_failure(
    params: &HarnessSpawnParams,
    error: EngineError,
    rolled_back: bool,
    log_asset: Option<AssetHandle>,
) -> HarnessTaskResult {
    let status = if rolled_back {
        NodeRunStatus::RolledBack
    } else {
        NodeRunStatus::Failed
    };
    params
        .services
        .event_sink
        .emit(RunEvent::NodeStateChanged {
            run_id: params.run_id.clone(),
            node_id: params.node.id.clone(),
            status,
            iteration: params.iteration,
            timestamp_unix_ms: now_unix_ms(),
            error: Some(error.to_string()),
        })
        .await;

    HarnessTaskResult {
        node_id: params.node.id.clone(),
        outcome: HarnessTaskOutcome::Failed {
            iteration: params.iteration,
            error,
            rolled_back,
            log_asset,
        },
    }
}

// ---------------------------------------------------------------------------
// Pure static topology & scheduling state machine (functional core)
// ---------------------------------------------------------------------------

struct GraphTopology {
    nodes: BTreeMap<NodeId, FlowNode>,
    forward_in_edges: BTreeMap<NodeId, Vec<FlowEdge>>,
    forward_out_edges: BTreeMap<NodeId, Vec<FlowEdge>>,
    loopback_in_edges: BTreeMap<NodeId, Vec<FlowEdge>>,
    loopback_out_edges: BTreeMap<NodeId, Vec<FlowEdge>>,
    /// For each `LoopController`, the set of nodes reachable from its `continue` port via `Forward` edges.
    loop_body_nodes: BTreeMap<NodeId, BTreeSet<NodeId>>,
    all_edge_ids: Vec<String>,
}

impl GraphTopology {
    fn from_graph(graph: &FlowGraph) -> Self {
        let mut nodes = BTreeMap::new();
        let mut forward_in_edges: BTreeMap<NodeId, Vec<FlowEdge>> = BTreeMap::new();
        let mut forward_out_edges: BTreeMap<NodeId, Vec<FlowEdge>> = BTreeMap::new();
        let mut loopback_in_edges: BTreeMap<NodeId, Vec<FlowEdge>> = BTreeMap::new();
        let mut loopback_out_edges: BTreeMap<NodeId, Vec<FlowEdge>> = BTreeMap::new();
        let mut all_edge_ids = Vec::with_capacity(graph.edges.len());

        let mut end_node_ids = BTreeSet::new();
        for node in &graph.nodes {
            if matches!(node.kind, NodeKind::End {}) {
                end_node_ids.insert(node.id.clone());
                continue;
            }
            nodes.insert(node.id.clone(), node.clone());
            forward_in_edges.entry(node.id.clone()).or_default();
            forward_out_edges.entry(node.id.clone()).or_default();
            loopback_in_edges.entry(node.id.clone()).or_default();
            loopback_out_edges.entry(node.id.clone()).or_default();
        }

        for edge in &graph.edges {
            if end_node_ids.contains(&edge.source_node) || end_node_ids.contains(&edge.target_node) {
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

        let mut loop_body_nodes = BTreeMap::new();
        for (node_id, node) in &nodes {
            match node.kind {
                NodeKind::LoopController { .. } => {
                    let body = compute_loop_body_nodes(node_id, &forward_out_edges);
                    loop_body_nodes.insert(node_id.clone(), body);
                }
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Harness { .. } => {}
            }
        }

        Self {
            nodes,
            forward_in_edges,
            forward_out_edges,
            loopback_in_edges,
            loopback_out_edges,
            loop_body_nodes,
            all_edge_ids,
        }
    }
}

fn compute_loop_body_nodes(
    loop_id: &NodeId,
    forward_out_edges: &BTreeMap<NodeId, Vec<FlowEdge>>,
) -> BTreeSet<NodeId> {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();

    if let Some(edges) = forward_out_edges.get(loop_id) {
        for edge in edges {
            if edge.source_port.as_str() == ports::LOOP_CONTINUE
                && visited.insert(edge.target_node.clone())
            {
                queue.push_back(edge.target_node.clone());
            }
        }
    }

    while let Some(current) = queue.pop_front() {
        if let Some(edges) = forward_out_edges.get(&current) {
            for edge in edges {
                if edge.target_node != *loop_id && visited.insert(edge.target_node.clone()) {
                    queue.push_back(edge.target_node.clone());
                }
            }
        }
    }

    visited
}

#[derive(Clone, Debug)]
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
    loop_tokens: TokenUsage,
    entry_value: FlowValue,
    iteration_worst_quota: QuotaStatus,
    iteration_body_outputs: BTreeMap<PortId, FlowValue>,
    executed_in_current_iter: BTreeSet<NodeId>,
}

impl Default for LoopRuntimeState {
    fn default() -> Self {
        Self {
            phase: LoopPhase::WaitingForEntry,
            current_iteration: 0,
            started_at: None,
            loop_tokens: TokenUsage::default(),
            entry_value: FlowValue::Json(serde_json::Value::Null),
            iteration_worst_quota: QuotaStatus::Healthy,
            iteration_body_outputs: BTreeMap::new(),
            executed_in_current_iter: BTreeSet::new(),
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

        for (node_id, node) in &topology.nodes {
            if matches!(node.kind, NodeKind::End {}) {
                continue;
            }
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
                },
            );
            node_runtime.insert(node_id.clone(), NodeRuntimeState::default());

            match node.kind {
                NodeKind::LoopController { .. } => {
                    loop_states.insert(node_id.clone(), LoopRuntimeState::default());
                }
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Harness { .. } => {}
            }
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

    fn increment_node_iteration(&mut self, node_id: &NodeId) -> u32 {
        let rt = self.node_runtime.entry(node_id.clone()).or_default();
        rt.exec_count = rt.exec_count.saturating_add(1);
        rt.exec_count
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

    fn is_loop_ready_for_entry(&self, topology: &GraphTopology, node_id: &NodeId) -> bool {
        let Some(state) = self.loop_states.get(node_id) else {
            return false;
        };
        if state.phase != LoopPhase::WaitingForEntry {
            return false;
        }

        let in_edges = topology
            .forward_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);

        if in_edges.is_empty() {
            return true;
        }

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

    fn is_loop_ready_for_evaluation(&self, topology: &GraphTopology, node_id: &NodeId) -> bool {
        let Some(state) = self.loop_states.get(node_id) else {
            return false;
        };
        if state.phase != LoopPhase::RunningBody {
            return false;
        }

        if let Some(body_nodes) = topology.loop_body_nodes.get(node_id)
            && body_nodes.iter().any(|b| self.in_flight.contains(b))
        {
            return false;
        }

        let loopback_edges = topology
            .loopback_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);

        if loopback_edges.is_empty() {
            // Degenerate LoopController with no LoopBack edges: wait until all body nodes finish.
            if let Some(body_nodes) = topology.loop_body_nodes.get(node_id)
                && body_nodes
                    .iter()
                    .any(|b| self.is_non_loop_node_ready(topology, b))
            {
                return false;
            }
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
    ) -> (BTreeMap<PortId, FlowValue>, bool) {
        let mut inputs = BTreeMap::new();
        let in_edges = topology
            .forward_in_edges
            .get(node_id)
            .map_or(&[][..], Vec::as_slice);

        if in_edges.is_empty() {
            return (inputs, false);
        }

        let mut all_skipped = true;
        for edge in in_edges {
            if let Some(EdgeDelivery::Ready { value, .. }) = self.edge_deliveries.get(&edge.id) {
                if !value.is_skip() {
                    all_skipped = false;
                }
                inputs.insert(edge.target_port.clone(), value.clone());
            }
        }

        (inputs, all_skipped)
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
        if let Some(fwd_edges) = topology.forward_out_edges.get(node_id) {
            for edge in fwd_edges {
                let value = outputs
                    .get(&edge.source_port)
                    .cloned()
                    .unwrap_or(FlowValue::Skip);
                self.publish_edge_ready(&edge.id, value);
            }
        }
        if let Some(back_edges) = topology.loopback_out_edges.get(node_id) {
            for edge in back_edges {
                let value = outputs
                    .get(&edge.source_port)
                    .cloned()
                    .unwrap_or(FlowValue::Skip);
                self.publish_edge_ready(&edge.id, value);
            }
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

fn select_loop_entry_value(inputs: &BTreeMap<PortId, FlowValue>) -> FlowValue {
    if let Some(val) = inputs.get(&PortId::from(ports::LOOP_IN))
        && !val.is_skip()
    {
        return val.clone();
    }
    for val in inputs.values() {
        if !val.is_skip() {
            return val.clone();
        }
    }
    FlowValue::Json(serde_json::Value::Null)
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

fn extract_workspace_input(inputs: &BTreeMap<PortId, FlowValue>) -> Option<GitSnapshot> {
    if let Some(FlowValue::Workspace(snap)) = inputs.get(&PortId::from(ports::HARNESS_IN_WORKSPACE))
    {
        return Some(snap.clone());
    }
    if let Some(FlowValue::Workspace(snap)) = inputs.get(&PortId::from(ports::HARNESS_IN_FEEDBACK))
    {
        return Some(snap.clone());
    }
    None
}

fn is_quota_exhausted(status: &QuotaStatus) -> bool {
    match status {
        QuotaStatus::Exhausted { .. } => true,
        QuotaStatus::Healthy | QuotaStatus::Warning { .. } => false,
    }
}

fn break_reason_requires_rollback(reason: &BreakReason) -> bool {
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

fn quota_severity(status: &QuotaStatus) -> u8 {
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

fn classify_captured_file(path: &Path) -> (AssetKind, &'static str) {
    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);

    match ext.as_deref() {
        Some("png") => (AssetKind::Image, "image/png"),
        Some("jpg" | "jpeg") => (AssetKind::Image, "image/jpeg"),
        Some("webp") => (AssetKind::Image, "image/webp"),
        Some("svg") => (AssetKind::Image, "image/svg+xml"),
        Some("mp4") => (AssetKind::Video, "video/mp4"),
        Some("webm") => (AssetKind::Video, "video/webm"),
        Some("glb") => (AssetKind::Model3d, "model/gltf-binary"),
        Some("gltf") => (AssetKind::Model3d, "model/gltf+json"),
        Some("rs" | "ts" | "tsx" | "js" | "py" | "toml" | "yaml" | "yml" | "diff" | "patch") => {
            (AssetKind::Code, "text/plain")
        }
        Some("json") => (AssetKind::Code, "application/json"),
        Some("txt" | "md") => (AssetKind::Text, "text/plain"),
        Some("log") => (AssetKind::Log, "text/plain"),
        Some(_) | None => (AssetKind::Binary, "application/octet-stream"),
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use std::{
        num::NonZeroU32,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use flow_contracts::{
        Blake3Hash, ContractResult, DataPredicate, FlowId, LogStream, NodePosition,
        default_ports_for_kind,
    };
    use serde_json::json;
    use tempfile::TempDir;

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
        acquires: Mutex<Vec<AcquireCall>>,
        checkpoints: Mutex<Vec<(PathBuf, String)>>,
        rollbacks: Mutex<Vec<RollbackCall>>,
        releases: Mutex<Vec<(RunId, NodeId)>>,
        active_leases: Mutex<BTreeSet<(RunId, NodeId)>>,
    }

    impl MockWorktreeDriver {
        fn new(root: PathBuf) -> Self {
            Self {
                root,
                acquires: Mutex::new(Vec::new()),
                checkpoints: Mutex::new(Vec::new()),
                rollbacks: Mutex::new(Vec::new()),
                releases: Mutex::new(Vec::new()),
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
            exclusive_handoff: bool,
        ) -> ContractResult<PathBuf> {
            let wt_path = self
                .root
                .join("worktrees")
                .join(run_id.as_str())
                .join(node_id.as_str());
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
            self.checkpoints
                .lock()
                .await
                .push((worktree.to_path_buf(), hidden_ref.to_owned()));
            Ok(GitSnapshot {
                repo_root: self.root.clone(),
                commit_sha: format!("sha:{hidden_ref}"),
                hidden_ref: hidden_ref.to_owned(),
                diff_asset: None,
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
        }
    }

    fn base_workspace_snapshot(root: &Path) -> GitSnapshot {
        GitSnapshot {
            repo_root: root.to_path_buf(),
            commit_sha: "base_commit_0".to_owned(),
            hidden_ref: "refs/heads/main".to_owned(),
            diff_asset: None,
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 2,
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
            .execute_flow(RunId::from("run-fanout"), graph, CancellationToken::new())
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
                | RunEvent::LoopBreakTriggered { .. } => false,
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
                | RunEvent::NodeLogSealed { .. } => false,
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 4,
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
            .execute_flow(RunId::from("run-loop-ok"), graph, CancellationToken::new())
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 4,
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
            .execute_flow(run_id.clone(), graph, CancellationToken::new())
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
            | RunEvent::NodeLogSealed { .. } => None,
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 2,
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
            .execute_flow(RunId::from("run-cancel"), graph, cancel)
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
            | RunEvent::NodeLogSealed { .. } => None,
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 2,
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
            .execute_flow(RunId::from("run-skip"), graph, CancellationToken::new())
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
                    .workdir
                    .join(".flow-inputs")
                    .join(ports::HARNESS_IN_ASSET)
                    .join("ref.png");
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 2,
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
            .execute_flow(RunId::from("run-asset"), graph, CancellationToken::new())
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

    #[tokio::test]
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 2,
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
            .execute_flow(RunId::from("run-timeout"), graph, CancellationToken::new())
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 2,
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
                data_dir: tmp.path().join("data"),
                max_concurrency: 2,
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
            .execute_flow(RunId::from("run-with-end"), graph, CancellationToken::new())
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(
            report.nodes.get(&NodeId::from("node_start")).map(|s| s.status),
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
            RunEvent::RunStateChanged { .. } => false,
        }));

        Ok(())
    }
}

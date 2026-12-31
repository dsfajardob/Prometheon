use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use flow_contracts::{
    BreakReason, ExecutionContext, FlowNode, FlowValue, GitSnapshot, LoopPolicy,
    NodeExecutionResult, NodeExecutionSnapshot, NodeId, NodeRunStatus, PortId, QuotaStatus,
    TokenUsage, ports,
};

use crate::session_engine::card_loop::is_checker_loopback_port;

use super::{
    loop_policy::{
        CheckerFeedback, break_reason_requires_rollback, build_skip_outputs,
        combine_checker_feedback, evaluate_loop_round_break, select_loop_feedback_value,
        update_worst_quota, with_given,
    },
    topology::GraphTopology,
    types::finished_snapshot,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepExecutionKind {
    Standard,
    LoopEntry,
}

pub(super) struct ScheduledExecuteStep {
    pub(super) node_id: NodeId,
    pub(super) step_kind: StepExecutionKind,
    pub(super) iteration: u32,
    pub(super) inputs: BTreeMap<PortId, FlowValue>,
    pub(super) workspace_inputs: Vec<(NodeId, GitSnapshot)>,
    pub(super) prev_clean_snapshot: Option<GitSnapshot>,
}

pub(super) struct LoopBreakStep {
    pub(super) node_id: NodeId,
    pub(super) iteration: u32,
    pub(super) quota_status: QuotaStatus,
    pub(super) reason: BreakReason,
    pub(super) feedback_value: FlowValue,
}

pub(super) enum ScheduledStep {
    Skipped {
        node_id: NodeId,
        iteration: u32,
    },
    LoopContinued {
        node_id: NodeId,
        completed_iteration: u32,
    },
    LoopBreak(Box<LoopBreakStep>),
    Execute(Box<ScheduledExecuteStep>),
}

#[derive(Clone, Debug)]
enum EdgeDelivery {
    Pending,
    LoopDormantSkip,
    Ready(Box<FlowValue>),
}

#[derive(Clone, Debug)]
struct EdgeSlot {
    delivery: EdgeDelivery,
    generation: u64,
    last_consumed: u64,
}

impl Default for EdgeSlot {
    fn default() -> Self {
        Self {
            delivery: EdgeDelivery::Pending,
            generation: 0,
            last_consumed: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoopPhase {
    WaitingForEntry,
    RunningBody,
    Exited,
    Skipped,
}

#[derive(Clone, Debug)]
pub(super) struct LoopRuntimeState {
    pub(super) phase: LoopPhase,
    pub(super) current_iteration: u32,
    pub(super) started_at: Option<Instant>,
    /// Merged, disjoint intervals during which body nodes waited in line or were held at a
    /// breakpoint this loop run; the clock moves by their union.
    held_intervals: Vec<(Instant, Instant)>,
    held_total: Duration,
    pub(super) loop_tokens: TokenUsage,
    pub(super) entry_value: FlowValue,
    pub(super) iteration_worst_quota: QuotaStatus,
    pub(super) iteration_body_outputs: BTreeMap<PortId, FlowValue>,
    pub(super) executed_in_current_iter: BTreeSet<NodeId>,
    /// The workspace the body node that finished last in this pass left; cleared when a body
    /// node is rolled back, so a pass that was undone hands nothing on.
    pub(super) latest_workspace: Option<GitSnapshot>,
    /// What this pass starts from: the latest workspace of an earlier pass (`None` in pass 1).
    pub(super) carried_workspace: Option<GitSnapshot>,
}

impl Default for LoopRuntimeState {
    fn default() -> Self {
        Self {
            phase: LoopPhase::WaitingForEntry,
            current_iteration: 0,
            started_at: None,
            held_intervals: Vec::new(),
            held_total: Duration::ZERO,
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

impl LoopRuntimeState {
    /// Adds `span` to the disjoint union of held intervals and returns the newly covered duration.
    fn record_held_interval(&mut self, span: (Instant, Instant)) -> Duration {
        if span.1 <= span.0 {
            return Duration::ZERO;
        }
        self.held_intervals.push(span);
        self.held_intervals.sort_unstable();
        let mut merged_len = 0usize;
        let mut new_total = Duration::ZERO;
        for idx in 0..self.held_intervals.len() {
            let (start, end) = self.held_intervals[idx];
            if merged_len > 0 && start <= self.held_intervals[merged_len - 1].1 {
                let prev = &mut self.held_intervals[merged_len - 1];
                if end > prev.1 {
                    new_total += end.saturating_duration_since(prev.1);
                    prev.1 = end;
                }
            } else {
                new_total += end.saturating_duration_since(start);
                self.held_intervals[merged_len] = (start, end);
                merged_len += 1;
            }
        }
        self.held_intervals.truncate(merged_len);
        let added = new_total.saturating_sub(self.held_total);
        self.held_total = new_total;
        added
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct NodeRuntimeState {
    pub(super) exec_count: u32,
    pub(super) prev_clean_snapshot: Option<GitSnapshot>,
    pub(super) last_clean_snapshot: Option<GitSnapshot>,
    pub(super) rolled_back_at_iter: Option<u32>,
    pub(super) rolled_back_to_ref: Option<String>,
}

pub(super) struct SchedulerState {
    pub(super) snapshots: BTreeMap<NodeId, NodeExecutionSnapshot>,
    pub(super) node_runtime: BTreeMap<NodeId, NodeRuntimeState>,
    pub(super) loop_states: BTreeMap<NodeId, LoopRuntimeState>,
    edge_slots: Vec<EdgeSlot>,
    pub(super) in_flight: BTreeSet<NodeId>,
}

impl SchedulerState {
    pub(super) fn new(topology: &GraphTopology) -> Self {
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

        Self {
            snapshots,
            node_runtime,
            loop_states,
            edge_slots: vec![EdgeSlot::default(); topology.edges.len()],
            in_flight: BTreeSet::new(),
        }
    }

    /// Takes over the nodes an earlier run finished: their snapshots and outputs stand and they
    /// are not scheduled again. Nodes inside a loop that had not finished run again with it.
    pub(super) fn seed_completed(
        &mut self,
        topology: &GraphTopology,
        completed: &BTreeMap<NodeId, NodeExecutionSnapshot>,
    ) {
        let done: BTreeSet<&NodeId> = completed
            .iter()
            .filter(|(id, snap)| topology.nodes.contains_key(*id) && finished_snapshot(snap))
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
                let exit = snap
                    .outputs
                    .get(&PortId::from(ports::LOOP_EXIT))
                    .unwrap_or(&FlowValue::Skip);
                let reason = snap
                    .outputs
                    .get(&PortId::from(ports::LOOP_BREAK_REASON))
                    .unwrap_or(&FlowValue::Skip);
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
    pub(super) fn plan_ready_steps(
        &mut self,
        topology: &GraphTopology,
        run_tokens: TokenUsage,
        now: Instant,
    ) -> Vec<ScheduledStep> {
        let mut steps = Vec::new();

        loop {
            let mut progressed = false;

            for (node_id, node) in &topology.nodes {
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
                        let Some(policy) = topology.loop_policy_for(node_id) else {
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
        self.publish_node_outputs(topology, &node.id, &outputs);
        if let Some(snap) = self.snapshots.get_mut(&node.id) {
            snap.status = NodeRunStatus::Skipped;
            snap.iteration = iteration;
            snap.outputs = outputs;
        }
        ScheduledStep::Skipped {
            node_id: node.id.clone(),
            iteration,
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

        let (current_iteration, elapsed_ms, loop_tokens, worst_quota, eval_outputs, entry_value) = {
            let state = self.loop_states.entry(node_id.clone()).or_default();
            let elapsed_ms = state.started_at.map_or(0, |started| {
                u64::try_from(now.saturating_duration_since(started).as_millis())
                    .unwrap_or(u64::MAX)
            });
            let mut eval_outputs = std::mem::take(&mut state.iteration_body_outputs);
            for &edge_idx in topology.loopback_in(node_id) {
                let edge = &topology.edges[edge_idx];
                if let Some(src_snap) = self.snapshots.get(&edge.source_node) {
                    for (port_id, val) in &src_snap.outputs {
                        if !val.is_skip() || !eval_outputs.contains_key(port_id) {
                            eval_outputs.insert(port_id.clone(), val.clone());
                        }
                    }
                }
            }
            for (port_id, val) in &feedback_inputs {
                if !val.is_skip() || !eval_outputs.contains_key(port_id) {
                    eval_outputs.insert(port_id.clone(), val.clone());
                }
            }
            (
                state.current_iteration,
                elapsed_ms,
                state.loop_tokens,
                std::mem::take(&mut state.iteration_worst_quota),
                eval_outputs,
                state.entry_value.clone(),
            )
        };

        let ctx = ExecutionContext {
            iteration: current_iteration,
            elapsed_ms,
            loop_tokens,
            run_tokens,
            quota: worst_quota,
        };
        let (feedback_value, break_reason) = {
            let checkers =
                collect_checker_feedback(topology, &self.edge_slots, &self.snapshots, node_id);
            let feedback_value = if checkers.len() >= 2 {
                combine_checker_feedback(&checkers, &entry_value)
            } else {
                select_loop_feedback_value(&feedback_inputs, &entry_value).clone()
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
        let (feedback_value, break_reason) = if let Some(carried) = held_back {
            let keep = break_reason.as_ref().is_some_and(|r| {
                break_reason_requires_rollback(r)
                    || matches!(r, BreakReason::DataConditionMet { .. })
            });
            let met = Some(BreakReason::DataConditionMet { predicate_index: 0 });
            let value = select_loop_feedback_value(&carried, &entry_value).clone();
            (value, if keep { break_reason } else { met })
        } else {
            (feedback_value, break_reason)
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
                    current_iteration,
                    ctx.quota,
                    outputs,
                );
                ScheduledStep::LoopContinued {
                    node_id: node_id.clone(),
                    completed_iteration: current_iteration,
                }
            }
            Some(reason) => {
                if let Some(state) = self.loop_states.get_mut(node_id) {
                    state.phase = LoopPhase::Exited;
                }
                ScheduledStep::LoopBreak(Box::new(LoopBreakStep {
                    node_id: node_id.clone(),
                    iteration: current_iteration,
                    quota_status: ctx.quota,
                    reason,
                    feedback_value,
                }))
            }
        }
    }

    pub(super) fn record_standard_completion(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        iteration: u32,
        result: NodeExecutionResult,
    ) {
        let rolled_back = result.rolled_back_to_ref.is_some();
        let workspace_port = PortId::from(ports::HARNESS_OUT_WORKSPACE);
        let clean_snapshot = if result.checkpoint_ref.is_some() || rolled_back {
            match result.outputs.get(&workspace_port) {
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

        // Update enclosing active LoopControllers that own this body node before moving outputs.
        for (loop_id, body_nodes) in &topology.loop_body_nodes {
            if body_nodes.contains(node_id)
                && let Some(loop_state) = self.loop_states.get_mut(loop_id)
                && loop_state.phase == LoopPhase::RunningBody
            {
                loop_state.loop_tokens = loop_state.loop_tokens.saturating_add(&result.token_usage);
                update_worst_quota(&mut loop_state.iteration_worst_quota, &result.quota_status);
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

        if let Some(snap) = self.snapshots.get_mut(node_id) {
            snap.status = if rolled_back {
                NodeRunStatus::RolledBack
            } else {
                NodeRunStatus::Succeeded
            };
            snap.iteration = iteration;
            snap.token_usage = snap.token_usage.saturating_add(&result.token_usage);
            snap.quota_status = result.quota_status;
            if result.log_asset.is_some() {
                snap.log_asset = result.log_asset;
            }
            snap.error = None;
        }

        self.publish_node_outputs(topology, node_id, &result.outputs);
        if let Some(snap) = self.snapshots.get_mut(node_id) {
            snap.outputs = result.outputs;
        }
    }

    /// Moves the clock of every loop holding `node_id` forward by the part of `held` no other
    /// wait or hold in that loop covered, so time spent in line or a person's time at a
    /// breakpoint does not count toward the loop's timeout, and overlapping spans count once.
    pub(super) fn pause_loop_clocks(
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
                let added = loop_state.record_held_interval(held);
                loop_state.started_at = Some(started.checked_add(added).unwrap_or(started));
            }
        }
    }

    pub(super) fn record_loop_entry_completion(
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
            loop_state.held_total = Duration::ZERO;
            loop_state.loop_tokens = TokenUsage::default();
            loop_state.entry_value = entry_value.clone();
            loop_state.iteration_worst_quota = QuotaStatus::Healthy;
            loop_state.iteration_body_outputs.clear();
            loop_state.executed_in_current_iter.clear();
            loop_state.latest_workspace = None;
            loop_state.carried_workspace = None;
        }

        self.publish_loop_continue_step(topology, node_id, &entry_value);
    }

    pub(super) fn record_loop_continue_completion(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        completed_iteration: u32,
        quota_status: QuotaStatus,
        outputs: BTreeMap<PortId, FlowValue>,
    ) {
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
        let continue_value = outputs
            .get(&PortId::from(ports::LOOP_CONTINUE))
            .unwrap_or(&FlowValue::Skip);
        self.publish_loop_continue_step(topology, node_id, continue_value);

        if let Some(snap) = self.snapshots.get_mut(node_id) {
            snap.iteration = completed_iteration;
            snap.quota_status = quota_status;
            snap.outputs = outputs;
        }
    }

    pub(super) fn loop_rollback_candidates(
        &self,
        topology: &GraphTopology,
        node_id: &NodeId,
    ) -> Vec<NodeId> {
        let Some(loop_state) = self.loop_states.get(node_id) else {
            return Vec::new();
        };

        // Prioritize LoopBack source nodes first, then any remaining body nodes.
        let mut seen: BTreeSet<&NodeId> = BTreeSet::new();
        let mut candidate_nodes: Vec<NodeId> = Vec::new();
        for &edge_idx in topology.loopback_in(node_id) {
            let src = &topology.edges[edge_idx].source_node;
            if loop_state.executed_in_current_iter.contains(src) && seen.insert(src) {
                candidate_nodes.push(src.clone());
            }
        }
        if let Some(body_nodes) = topology.loop_body_nodes.get(node_id) {
            for body_node_id in body_nodes {
                if loop_state.executed_in_current_iter.contains(body_node_id)
                    && seen.insert(body_node_id)
                {
                    candidate_nodes.push(body_node_id.clone());
                }
            }
        }
        candidate_nodes
    }

    pub(super) fn record_body_node_rollback(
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

    pub(super) fn record_loop_exit_completion(
        &mut self,
        topology: &GraphTopology,
        node_id: &NodeId,
        current_iteration: u32,
        quota_status: QuotaStatus,
        reason: BreakReason,
        outputs: BTreeMap<PortId, FlowValue>,
    ) {
        if let Some(state) = self.loop_states.get_mut(node_id) {
            state.phase = LoopPhase::Exited;
        }

        let exit_value = outputs
            .get(&PortId::from(ports::LOOP_EXIT))
            .unwrap_or(&FlowValue::Skip);
        let break_reason_value = outputs
            .get(&PortId::from(ports::LOOP_BREAK_REASON))
            .unwrap_or(&FlowValue::Skip);
        self.publish_loop_exit_step(topology, node_id, exit_value, break_reason_value);

        if let Some(snap) = self.snapshots.get_mut(node_id) {
            snap.status = NodeRunStatus::Succeeded;
            snap.iteration = current_iteration;
            snap.quota_status = quota_status;
            snap.break_reason = Some(reason);
            snap.outputs = outputs;
        }
    }

    /// From the second pass on, a body node that takes no workspace from inside its loop starts
    /// from the workspace the loop's earlier pass ended with, not from the loop's first base:
    /// in `A -> B -> loop`, pass 2 of `A` builds on what `B` left in pass 1. The innermost loop
    /// holding such a workspace wins.
    pub(super) fn carry_loop_workspace(
        &self,
        topology: &GraphTopology,
        node_id: &NodeId,
        workspace_inputs: Vec<(NodeId, GitSnapshot)>,
    ) -> Vec<(NodeId, GitSnapshot)> {
        let carried = topology
            .loop_body_nodes
            .iter()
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
        if let Some((_, loop_id, snap)) = carried {
            vec![(loop_id.clone(), snap.clone())]
        } else {
            workspace_inputs
        }
    }

    fn increment_node_iteration(&mut self, node_id: &NodeId) -> u32 {
        let rt = self.node_runtime.entry(node_id.clone()).or_default();
        rt.exec_count = rt.exec_count.saturating_add(1);
        rt.exec_count
    }

    fn has_fresh_forward_inputs(&self, in_edges: &[usize]) -> bool {
        let mut has_fresh_input = false;
        for &edge_idx in in_edges {
            let slot = &self.edge_slots[edge_idx];
            match slot.delivery {
                EdgeDelivery::Ready(_) => {
                    if slot.generation > slot.last_consumed {
                        has_fresh_input = true;
                    }
                }
                EdgeDelivery::Pending | EdgeDelivery::LoopDormantSkip => return false,
            }
        }
        has_fresh_input
    }

    fn is_non_loop_node_ready(&self, topology: &GraphTopology, node_id: &NodeId) -> bool {
        if self.in_flight.contains(node_id) {
            return false;
        }
        let in_edges = topology.forward_in(node_id);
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
        let in_edges = topology.forward_in(node_id);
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

        let loopback_edges = topology.loopback_in(node_id);
        if loopback_edges.is_empty() {
            return true;
        }

        for &edge_idx in loopback_edges {
            let slot = &self.edge_slots[edge_idx];
            match slot.delivery {
                EdgeDelivery::Ready(_) => {
                    if slot.generation <= slot.last_consumed {
                        return false;
                    }
                }
                EdgeDelivery::Pending | EdgeDelivery::LoopDormantSkip => return false,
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
        let in_edges = topology.forward_in(node_id);

        if in_edges.is_empty() {
            return (inputs, Vec::new(), false);
        }

        // Several connections may feed one port: a delivered value always wins over a Skip,
        // whatever their order. Between two values the workspace port keeps the first, any
        // other port the last.
        let mut all_skipped = true;
        for &edge_idx in in_edges {
            let edge = &topology.edges[edge_idx];
            if let EdgeDelivery::Ready(value) = &self.edge_slots[edge_idx].delivery {
                let held = inputs.get(&edge.target_port);
                let first_value = held.is_none_or(FlowValue::is_skip);
                if value.is_skip() {
                    if held.is_none() {
                        inputs.insert(edge.target_port.clone(), FlowValue::Skip);
                    }
                    continue;
                }
                all_skipped = false;
                if let FlowValue::Workspace(snap) = value.as_ref() {
                    if edge.target_port.as_str() == ports::HARNESS_IN_WORKSPACE {
                        direct_workspaces.push((edge.source_node.clone(), snap.clone()));
                        if first_value {
                            inputs.insert(edge.target_port.clone(), (**value).clone());
                        }
                        continue;
                    }
                    if edge.target_port.as_str() == ports::HARNESS_IN_FEEDBACK {
                        feedback_workspaces.push((edge.source_node.clone(), snap.clone()));
                    }
                }
                inputs.insert(edge.target_port.clone(), (**value).clone());
            }
        }

        // A conversation's turn that was handed no words (someone agreed) does not run.
        let said = PortId::from(crate::session_engine::conversation::SAID_PORT);
        if inputs.get(&said).is_some_and(FlowValue::is_skip) {
            all_skipped = true;
        }
        let workspace_inputs = if direct_workspaces.is_empty() {
            feedback_workspaces
        } else {
            direct_workspaces
        };
        (inputs, workspace_inputs, all_skipped)
    }

    fn collect_loopback_inputs(
        &self,
        topology: &GraphTopology,
        node_id: &NodeId,
    ) -> BTreeMap<PortId, FlowValue> {
        let mut inputs = BTreeMap::new();
        for &edge_idx in topology.loopback_in(node_id) {
            if let EdgeDelivery::Ready(value) = &self.edge_slots[edge_idx].delivery {
                inputs.insert(
                    topology.edges[edge_idx].target_port.clone(),
                    (**value).clone(),
                );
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
        let edges = topology.loopback_in(loop_id);
        let asks = edges.iter().any(|&idx| {
            topology.edges[idx]
                .when
                .as_deref()
                .is_some_and(|w| !w.trim().is_empty())
        });
        let none_delivered = edges
            .iter()
            .all(|&idx| match &self.edge_slots[idx].delivery {
                EdgeDelivery::Ready(value) => value.is_skip(),
                EdgeDelivery::Pending | EdgeDelivery::LoopDormantSkip => false,
            });
        (asks && none_delivered).then(|| {
            edges
                .iter()
                .filter_map(|&idx| {
                    let edge = &topology.edges[idx];
                    let value = self
                        .snapshots
                        .get(&edge.source_node)?
                        .outputs
                        .get(&edge.source_port)?;
                    (!value.is_skip()).then(|| (edge.target_port.clone(), value.clone()))
                })
                .collect()
        })
    }

    fn mark_forward_inputs_consumed(&mut self, topology: &GraphTopology, node_id: &NodeId) {
        for &edge_idx in topology.forward_in(node_id) {
            let slot = &mut self.edge_slots[edge_idx];
            if matches!(slot.delivery, EdgeDelivery::Ready(_)) {
                slot.last_consumed = slot.generation;
            }
        }
    }

    fn mark_loopback_inputs_consumed(&mut self, topology: &GraphTopology, node_id: &NodeId) {
        for &edge_idx in topology.loopback_in(node_id) {
            let slot = &mut self.edge_slots[edge_idx];
            if matches!(slot.delivery, EdgeDelivery::Ready(_)) {
                slot.last_consumed = slot.generation;
            }
        }
    }

    fn publish_edge_ready(&mut self, edge_idx: usize, value: FlowValue) {
        let slot = &mut self.edge_slots[edge_idx];
        slot.generation = slot.generation.saturating_add(1);
        slot.delivery = EdgeDelivery::Ready(Box::new(value));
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
            self.publish_edge_group(topology, fwd_edges, node_id, iteration, outputs, given);
        }
        if let Some(back_edges) = topology.loopback_out_edges.get(node_id) {
            self.publish_edge_group(topology, back_edges, node_id, iteration, outputs, given);
        }
    }

    fn publish_edge_group(
        &mut self,
        topology: &GraphTopology,
        edge_indices: &[usize],
        node_id: &NodeId,
        iteration: u32,
        outputs: &BTreeMap<PortId, FlowValue>,
        given: &BTreeMap<String, String>,
    ) {
        let mut any_conditional_matched = false;
        let mut matched_flags = Vec::with_capacity(edge_indices.len());

        for &edge_idx in edge_indices {
            let edge = &topology.edges[edge_idx];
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
        let whens: Vec<Option<&str>> = edge_indices
            .iter()
            .map(|&edge_idx| {
                let edge = &topology.edges[edge_idx];
                let port = outputs.get(&edge.source_port).filter(|v| !v.is_skip());
                port.and(edge.when.as_deref())
            })
            .collect();
        let any_default = edge_indices
            .iter()
            .any(|&edge_idx| topology.edges[edge_idx].is_default == Some(true));
        let unread =
            crate::expr::unread_approval_branches(&whens, any_conditional_matched, any_default);
        for (flag, take) in matched_flags.iter_mut().zip(unread) {
            *flag |= take;
        }

        for (&edge_idx, matched) in edge_indices.iter().zip(matched_flags) {
            let edge = &topology.edges[edge_idx];
            let has_when = edge.when.as_deref().is_some_and(|w| !w.trim().is_empty());
            let is_default = edge.is_default == Some(true);
            let deliver = if (!has_when && !is_default)
                || (has_when && matched)
                || (is_default && !any_conditional_matched)
            {
                outputs
                    .get(&edge.source_port)
                    .cloned()
                    .unwrap_or(FlowValue::Skip)
            } else {
                FlowValue::Skip
            };
            self.publish_edge_ready(edge_idx, deliver);
        }
    }

    fn publish_loop_continue_step(
        &mut self,
        topology: &GraphTopology,
        loop_id: &NodeId,
        continue_value: &FlowValue,
    ) {
        if let Some(fwd_edges) = topology.forward_out_edges.get(loop_id) {
            for &edge_idx in fwd_edges {
                if topology.edges[edge_idx].source_port.as_str() == ports::LOOP_CONTINUE {
                    self.publish_edge_ready(edge_idx, continue_value.clone());
                } else {
                    self.edge_slots[edge_idx].delivery = EdgeDelivery::LoopDormantSkip;
                }
            }
        }
    }

    fn publish_loop_exit_step(
        &mut self,
        topology: &GraphTopology,
        loop_id: &NodeId,
        exit_value: &FlowValue,
        break_reason_value: &FlowValue,
    ) {
        if let Some(fwd_edges) = topology.forward_out_edges.get(loop_id) {
            for &edge_idx in fwd_edges {
                let port = topology.edges[edge_idx].source_port.as_str();
                if port == ports::LOOP_CONTINUE {
                    // Keep loop-continue dormant so loop body does not re-execute after break.
                    self.edge_slots[edge_idx].delivery = EdgeDelivery::LoopDormantSkip;
                } else if port == ports::LOOP_BREAK_REASON {
                    self.publish_edge_ready(edge_idx, break_reason_value.clone());
                } else {
                    self.publish_edge_ready(edge_idx, exit_value.clone());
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
                for &edge_idx in fwd_edges {
                    self.edge_slots[edge_idx].delivery = EdgeDelivery::Pending;
                }
            }

            if let Some(back_edges) = topology.loopback_out_edges.get(body_node_id) {
                for &edge_idx in back_edges {
                    self.edge_slots[edge_idx].delivery = EdgeDelivery::Pending;
                }
            }
        }
    }
}

fn collect_checker_feedback<'a>(
    topology: &'a GraphTopology,
    edge_slots: &[EdgeSlot],
    snapshots: &'a BTreeMap<NodeId, NodeExecutionSnapshot>,
    node_id: &NodeId,
) -> Vec<CheckerFeedback<'a>> {
    let mut checkers: Vec<CheckerFeedback<'a>> = Vec::new();
    for &edge_idx in topology.loopback_in(node_id) {
        let edge = &topology.edges[edge_idx];
        if !is_checker_loopback_port(&edge.source_port) {
            continue;
        }
        let EdgeDelivery::Ready(value) = &edge_slots[edge_idx].delivery else {
            continue;
        };
        match value.as_ref() {
            FlowValue::Text(_) | FlowValue::Json(_) => {}
            FlowValue::Workspace(_) | FlowValue::Asset(_) | FlowValue::Skip => continue,
        }
        let Some(src_snap) = snapshots.get(&edge.source_node) else {
            continue;
        };
        if let Some(existing) = checkers.iter_mut().find(|c| c.node_id == &edge.source_node) {
            existing
                .delivered
                .insert(edge.target_port.clone(), (**value).clone());
        } else {
            let label = topology
                .nodes
                .get(&edge.source_node)
                .map(|n| n.label.trim())
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| edge.source_node.as_str());
            let mut delivered = BTreeMap::new();
            delivered.insert(edge.target_port.clone(), (**value).clone());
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

#[cfg(test)]
mod tests {
    use std::{
        num::NonZeroU32,
        path::{Path, PathBuf},
    };

    use flow_contracts::{
        EdgeKind, FlowEdge, FlowGraph, FlowId, NodeKind, NodePosition, default_ports_for_kind,
    };

    use super::*;
    use crate::coordinator::types::clock_now;

    fn snap_at(hidden_ref: &str) -> GitSnapshot {
        GitSnapshot {
            repo_root: PathBuf::from("/repo"),
            commit_sha: format!("sha:{hidden_ref}"),
            hidden_ref: hidden_ref.to_owned(),
            diff_asset: None,
            folder_heads: None,
        }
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
                cli_bin: "mock-cli".to_owned(),
                args_template: vec!["--run".to_owned()],
                prompt_template: "work".to_owned(),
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
        src: &str,
        src_port: &str,
        dst: &str,
        dst_port: &str,
        kind: EdgeKind,
    ) -> FlowEdge {
        FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(src),
            source_port: PortId::from(src_port),
            target_node: NodeId::from(dst),
            target_port: PortId::from(dst_port),
            kind,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    #[test]
    fn a_loop_keeps_its_latest_body_workspace_and_forgets_it_on_a_rollback() {
        let policy = LoopPolicy {
            max_iterations: NonZeroU32::new(3).unwrap_or(NonZeroU32::MIN),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let fwd = EdgeKind::Forward;
        let graph = FlowGraph {
            id: FlowId::from("two-writer-loop"),
            name: "Two writers in a loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(GitSnapshot {
                            repo_root: Path::new("/repo").to_path_buf(),
                            commit_sha: "base-sha".to_owned(),
                            hidden_ref: "refs/heads/main".to_owned(),
                            diff_asset: None,
                            folder_heads: None,
                        }),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("a"),
                make_harness("b"),
                make_node(
                    "router",
                    NodeKind::Router {
                        route_field: None,
                        routes: Vec::new(),
                    },
                ),
            ],
            edges: vec![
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
            ],
            ui_meta: None,
        };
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
        scheduler.record_loop_continue_completion(
            &topology,
            &loop_id,
            1,
            QuotaStatus::Healthy,
            BTreeMap::new(),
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
        scheduler.record_loop_continue_completion(
            &topology,
            &loop_id,
            2,
            QuotaStatus::Healthy,
            BTreeMap::new(),
        );
        assert_eq!(state(&scheduler), (None, some("b1")));
    }
}

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Instant,
};

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, FlowValue, NodeExecutionRequest, NodeExecutionResult,
    NodeExecutor, NodeId, NodeRunStatus, RunEvent, RunEventSink, session_runtime::RunOverrideAudit,
};
use tokio_util::sync::CancellationToken;

use crate::{
    branch_gate::{BranchGate, BranchSlot, QueueWaits},
    session_engine::breakpoints::{
        BreakpointPlan, BreakpointResolution, apply_run_edits, manual_outputs,
    },
};

use super::{
    scheduler::StepExecutionKind,
    types::{BreakpointHandler, EngineError, clock_now, now_unix_ms},
};

pub(super) const TASK_PENDING: u8 = 0;
pub(super) const TASK_STARTED: u8 = 1;
pub(super) const TASK_HELD: u8 = 2;

/// Whether a spawned node has started its executor, or was held back by a drain first.
#[derive(Clone)]
pub(super) struct TaskStart {
    pub(super) state: Arc<AtomicU8>,
    pub(super) cancel: CancellationToken,
}

impl TaskStart {
    pub(super) fn hold_back(&self) {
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

    pub(super) fn get(&self) -> u8 {
        self.state.load(Ordering::SeqCst)
    }
}

/// Runs the node's executor only if no drain held the node back first.
pub(super) struct StartGuard {
    pub(super) inner: Arc<dyn NodeExecutor>,
    pub(super) state: Arc<AtomicU8>,
}

#[async_trait]
impl NodeExecutor for StartGuard {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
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

pub(super) async fn wait_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

pub(super) struct BreakpointRun {
    pub(super) plan: BreakpointPlan,
    pub(super) audits: BTreeMap<NodeId, RunOverrideAudit>,
    /// When each node in flight was held (start, end), for pausing its loop's clock.
    pub(super) held: BTreeMap<NodeId, (Instant, Instant)>,
}

/// The breakpoints of a running flow, shared by the tasks of its nodes.
#[derive(Clone)]
pub(super) struct RunHold {
    pub(super) state: Arc<tokio::sync::Mutex<BreakpointRun>>,
    pub(super) handler: Arc<dyn BreakpointHandler>,
}

pub(super) struct ExecutorSpawnParams {
    pub(super) executor: Arc<dyn NodeExecutor>,
    pub(super) req: NodeExecutionRequest,
    pub(super) step_kind: StepExecutionKind,
    pub(super) branches: Arc<BranchGate>,
    pub(super) queue_waits: Arc<QueueWaits>,
    pub(super) event_sink: Arc<dyn RunEventSink>,
}

pub(super) enum ExecutorTaskOutcome {
    Completed(Box<NodeExecutionResult>),
    Cancelled { iteration: u32 },
    Failed { iteration: u32, error: EngineError },
}

pub(super) struct ExecutorTaskResult {
    pub(super) node_id: NodeId,
    pub(super) step_kind: StepExecutionKind,
    pub(super) iteration: u32,
    pub(super) outcome: ExecutorTaskOutcome,
    /// The node's branch place, given back once its end is recorded, so the next node is not
    /// shown `Running` before this one is shown done.
    pub(super) branch: Option<BranchSlot>,
}

/// Runs a node's task, first holding it at its breakpoint. The hold takes no concurrency
/// permit; a node skipped by hand completes with the person's output without running.
pub(super) async fn run_held_executor_task(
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
        state
            .plan
            .held_state(crate::session_engine::breakpoints::HeldStateInput {
                target,
                node: &req.node,
                inputs: &req.inputs,
                scratch_dir: scratch.as_deref(),
                iteration: req.iteration,
                merges_workspaces: merges,
                now_ms: now(),
            })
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

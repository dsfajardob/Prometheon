//! Human gates in a flow run: a human review node, and the nodes of a step marked "wait for
//! me", wait for the user's decision before they run. One decision covers every node of a
//! "wait for me" step in a run; a human review node asks each time it runs.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, FlowGateRole, FlowGraph, FlowNode, GateKind,
    NodeExecutionRequest, NodeExecutionResult, NodeExecutor, NodeId, RunId, StepId,
    session_runtime::GateDecision,
};
use tokio::sync::OnceCell;

/// What a gate of a running flow asks the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowGateRequest {
    pub run_id: RunId,
    pub node_id: NodeId,
    pub step_id: Option<StepId>,
    pub kind: GateKind,
    pub iteration: u32,
}

/// Opens a gate where the user sees it and waits for its decision (the daemon's gate store).
#[async_trait]
pub trait GateHook: Send + Sync {
    async fn wait_for_decision(&self, request: FlowGateRequest) -> ContractResult<GateDecision>;
}

/// The steps of `graph` whose declared gate is "wait for me".
#[must_use]
pub fn wait_for_me_steps(graph: &FlowGraph) -> BTreeSet<StepId> {
    let turns = graph.ui_meta.iter().flat_map(|m| &m.turns);
    turns
        .filter(|t| t.gate.as_ref().map(|g| g.kind) == Some(GateKind::PreTurnWaitForMe))
        .map(|t| t.id.clone())
        .collect()
}

/// The gates of one run: the hook, and one shared decision per "wait for me" step.
pub struct RunGates {
    hook: Arc<dyn GateHook>,
    steps: BTreeMap<StepId, Arc<OnceCell<GateDecision>>>,
}

impl RunGates {
    #[must_use]
    pub fn new(hook: Arc<dyn GateHook>, graph: &FlowGraph) -> Self {
        let steps = wait_for_me_steps(graph)
            .into_iter()
            .map(|s| (s, Arc::default()))
            .collect();
        Self { hook, steps }
    }

    /// `executor` as it runs `node`: behind a gate when the node waits at one.
    #[must_use]
    pub fn wrap(&self, node: &FlowNode, executor: Arc<dyn NodeExecutor>) -> Arc<dyn NodeExecutor> {
        let meta = node.ui_meta.as_ref();
        let (kind, decision) = if meta.and_then(|m| m.gate_role) == Some(FlowGateRole::HumanReview)
        {
            (GateKind::NodeHumanReview, Arc::default())
        } else if let Some(cell) = meta
            .and_then(|m| m.turn_id.as_ref())
            .and_then(|s| self.steps.get(s))
        {
            (GateKind::PreTurnWaitForMe, Arc::clone(cell))
        } else {
            return executor;
        };
        Arc::new(GateExecutor {
            inner: executor,
            hook: Arc::clone(&self.hook),
            kind,
            decision,
        })
    }
}

/// Runs its node only after the gate's decision: approved, the node runs; sent back, it
/// fails; stopped, the run ends as cancelled.
pub struct GateExecutor {
    inner: Arc<dyn NodeExecutor>,
    hook: Arc<dyn GateHook>,
    kind: GateKind,
    decision: Arc<OnceCell<GateDecision>>,
}

#[async_trait]
impl NodeExecutor for GateExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let request = FlowGateRequest {
            run_id: req.run_id.clone(),
            node_id: req.node.id.clone(),
            step_id: req.node.ui_meta.as_ref().and_then(|m| m.turn_id.clone()),
            kind: self.kind,
            iteration: req.iteration,
        };
        let wait = self
            .decision
            .get_or_try_init(|| self.hook.wait_for_decision(request));
        let decision = tokio::select! {
            biased;
            () = req.cancel.cancelled() => return Err(ContractError::Cancelled),
            decision = wait => decision?.clone(),
        };
        match decision {
            GateDecision::Approve | GateDecision::Select { .. } => self.inner.execute(req).await,
            GateDecision::SendBack { note } => Err(ContractError::Other(format!(
                "sent back at the gate: {note}"
            ))),
            GateDecision::Stop => Err(ContractError::Cancelled),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::Path,
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use flow_contracts::{FlowGraphUiMeta, FlowNodeUiMeta, NodeKind, NodePosition, WorkspacePaths};
    use serde_json::json;
    use tokio::sync::watch;
    use tokio_util::sync::CancellationToken;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    struct Counting(AtomicUsize);

    #[async_trait]
    impl NodeExecutor for Counting {
        async fn execute(&self, _req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(NodeExecutionResult::default())
        }
    }

    struct Hook(AtomicUsize, watch::Receiver<Option<GateDecision>>);

    #[async_trait]
    impl GateHook for Hook {
        async fn wait_for_decision(&self, _r: FlowGateRequest) -> ContractResult<GateDecision> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let mut rx = self.1.clone();
            let got = rx.wait_for(Option::is_some).await;
            got.ok()
                .and_then(|d| d.clone())
                .ok_or(ContractError::Cancelled)
        }
    }

    fn node(id: &str, step: &str, role: Option<FlowGateRole>) -> FlowNode {
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind: NodeKind::Start {},
            inputs: Vec::new(),
            outputs: Vec::new(),
            ui_meta: Some(FlowNodeUiMeta {
                turn_id: Some(StepId::new(step)),
                gate_role: role,
                ..FlowNodeUiMeta::default()
            }),
        }
    }

    fn req(node: FlowNode) -> NodeExecutionRequest {
        let ws = WorkspacePaths::of(Path::new("/tmp/ws"));
        let cancel = CancellationToken::new();
        NodeExecutionRequest::new(
            RunId::new("run_g"),
            ws,
            node,
            1,
            BTreeMap::new(),
            cancel,
            None,
        )
    }

    #[tokio::test]
    async fn gates_pause_nodes_until_the_user_decides() -> TestResult {
        let turn = json!({ "id": "build", "order_index": 1, "title": "b", "description": "",
            "gate": { "kind": "pre_turn_wait_for_me" } });
        let graph = FlowGraph {
            id: "f".into(),
            name: "f".to_owned(),
            description: String::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![serde_json::from_value(turn)?],
                ..FlowGraphUiMeta::default()
            }),
        };
        let (tx, rx) = watch::channel(None);
        let hook = Arc::new(Hook(AtomicUsize::new(0), rx));
        let inner = Arc::new(Counting(AtomicUsize::new(0)));
        let gates = RunGates::new(Arc::clone(&hook) as Arc<dyn GateHook>, &graph);
        let free = node("free", "other", None);
        let plain = gates.wrap(&free, Arc::clone(&inner) as Arc<dyn NodeExecutor>);
        plain.execute(req(free)).await?;
        // Two nodes of a "wait for me" step wait for one shared decision.
        let mut waiting = Vec::new();
        for id in ["a", "b"] {
            let n = node(id, "build", None);
            let gated = gates.wrap(&n, Arc::clone(&inner) as Arc<dyn NodeExecutor>);
            waiting.push(tokio::spawn(async move { gated.execute(req(n)).await }));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            inner.0.load(Ordering::SeqCst),
            1,
            "nothing ran past the gate"
        );
        tx.send(Some(GateDecision::Approve))?;
        for task in waiting {
            task.await??;
        }
        assert_eq!(inner.0.load(Ordering::SeqCst), 3);
        assert_eq!(hook.0.load(Ordering::SeqCst), 1);
        // A human review node asks again; "Stop here" ends the run without running it.
        let review = node("review", "other", Some(FlowGateRole::HumanReview));
        tx.send(Some(GateDecision::Stop))?;
        let gated = gates.wrap(&review, Arc::clone(&inner) as Arc<dyn NodeExecutor>);
        let stopped = gated.execute(req(review)).await;
        assert!(matches!(stopped, Err(ContractError::Cancelled)));
        assert_eq!(
            (
                inner.0.load(Ordering::SeqCst),
                hook.0.load(Ordering::SeqCst)
            ),
            (3, 2)
        );
        Ok(())
    }
}

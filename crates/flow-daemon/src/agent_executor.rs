#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The daemon's executor of agent nodes. It keeps the engine's work around a node (worktree,
//! fan-in merge, inputs, checkpoint, captured files) and hands the CLI run itself to the
//! [`InvocationRunner`], so every node run has its budgets and its record in the workspace store.

use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use flow_contracts::{
    harness::AdapterErrorClass as Class,
    session_runtime::{InvocationKind, InvocationPlan},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_engine::{
    executors::{AgentExecutor as EngineAgentExecutor, LeaseTrackingWorktreeDriver},
    resolve_agent,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    InvocationRequest, InvocationRunner, WorkspaceStore, agent_configs::export_agent_config_file,
};

/// How long a flow node's CLI may run.
// shortcut: flow nodes do not take the agent's session budgets (12 turns, 5 minutes would kill a
// normal coding node); a flow-level node budget replaces this bound in a later task.
const FLOW_NODE_TIMEOUT: NonZeroU32 = match NonZeroU32::new(24 * 60 * 60) {
    Some(secs) => secs,
    None => NonZeroU32::MIN,
};

/// What an agent node's invocations are planned from: the agent as resolved and its prompts.
#[derive(Clone, Debug)]
pub struct PlannedNode {
    pub snapshot: AgentConfigFile,
    pub prompt: ComposedPromptBundle,
    /// The agent tools its runs may call; empty: no ticket, no tool server, no helper.
    pub grants: ToolGrantSet,
}

fn parts(origin: PromptPartOrigin, content: &str) -> Vec<ComposedPromptPart> {
    let part = ComposedPromptPart {
        origin,
        source: None,
        content: content.to_owned(),
    };
    (!content.trim().is_empty())
        .then_some(part)
        .into_iter()
        .collect()
}

/// The planned agent of every bound agent node of `flow`, with its node overrides applied.
#[must_use]
pub fn plan_nodes(
    flow: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    overrides: &BTreeMap<NodeId, AgentOverride>,
    prompts: &BTreeMap<NodeId, ComposedSystemPrompt>,
    registry: &dyn HarnessRegistry,
) -> BTreeMap<NodeId, PlannedNode> {
    let mut planned = BTreeMap::new();
    for node in &flow.nodes {
        let NodeKind::Harness {
            agent_id: Some(agent_id),
            prompt_template,
            ..
        } = &node.kind
        else {
            continue;
        };
        let Some(profile) = agents.get(agent_id) else {
            continue;
        };
        let Some(mut snapshot) = export_agent_config_file(profile, registry) else {
            continue;
        };
        let layers: Vec<_> = (overrides.get(&node.id))
            .map(|ov| (OverrideLayer::FlowNode, ov))
            .into_iter()
            .collect();
        let resolved = resolve_agent(profile, &layers);
        if let Some(backend) = registry.get(&resolved.harness_id) {
            snapshot.harness_class = backend.class_name().to_owned();
        }
        let system_parts = prompts.get(&node.id).map_or_else(
            || parts(PromptPartOrigin::AgentSystem, &resolved.system_prompt),
            |composed| composed.parts.clone(),
        );
        snapshot.provider = resolved.harness_id;
        snapshot.model = resolved.model.unwrap_or_default();
        snapshot.effort = resolved.effort;
        snapshot.system_prompt = resolved.system_prompt;
        snapshot.tools = resolved.tools;
        snapshot.budgets = resolved.budgets;
        let prompt = ComposedPromptBundle {
            system_parts,
            main_parts: parts(PromptPartOrigin::MainTemplate, prompt_template),
        };
        let grants = ToolGrantSet::default();
        planned.insert(
            node.id.clone(),
            PlannedNode {
                snapshot,
                prompt,
                grants,
            },
        );
    }
    planned
}

/// The [`HarnessAdapter`] the engine's agent executor runs CLIs through: each call becomes one
/// work invocation of the [`InvocationRunner`] against the run's workspace store.
pub struct InvocationBridge {
    runner: InvocationRunner,
    store: Arc<WorkspaceStore>,
    nodes: BTreeMap<NodeId, PlannedNode>,
}

impl InvocationBridge {
    #[must_use]
    pub fn new(
        runner: InvocationRunner,
        store: Arc<WorkspaceStore>,
        nodes: BTreeMap<NodeId, PlannedNode>,
    ) -> Self {
        Self {
            runner,
            store,
            nodes,
        }
    }
}

#[async_trait]
impl HarnessAdapter for InvocationBridge {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let Some(node) = self.nodes.get(&req.node_id) else {
            let msg = format!("node '{}' has no agent to invoke", req.node_id);
            return Err(ContractError::InvalidInput(msg));
        };
        let snapshot = &node.snapshot;
        let invocation = AgentInvocation {
            model: Some(snapshot.model.clone()).filter(|m| !m.is_empty()),
            effort: snapshot.effort.clone(),
            system_prompt: snapshot.system_prompt.clone(),
            prompt: req.command_line.stdin.clone().unwrap_or_default(),
            conversation: ConversationMode::Fresh,
            permissions: snapshot.tools.clone(),
            working_dir: req.workdir.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: req.scratch_dir.clone(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: Some(self.store.paths().workspace_root.clone()),
        };
        let plan = InvocationPlan {
            invocation_id: format!("inv_{}", uuid::Uuid::new_v4().simple()),
            kind: InvocationKind::Work,
            run_id: req.run_id.clone(),
            node_id: req.node_id.clone(),
            agent_id: snapshot.agent_id.clone(),
            iteration: req.iteration,
            session_id: None,
            turn_id: None,
            card_id: None,
            parent_invocation_id: None,
            conversation_id: None,
            agent_snapshot: snapshot.clone(),
            prompt: node.prompt.clone(),
            invocation,
            budgets: InvocationBudgets {
                max_turns: None,
                timeout_secs: FLOW_NODE_TIMEOUT,
                ..snapshot.budgets.clone()
            },
            grants: node.grants.clone(),
            expected_output: None,
            start_ref: None,
        };
        let prepared = Arc::new(PreparedRun {
            inner: Arc::clone(&self.runner.adapter),
            request: req,
            live_log: log_tx,
            outcome: Mutex::new(None),
        });
        let runner = InvocationRunner {
            adapter: Arc::clone(&prepared) as Arc<dyn HarnessAdapter>,
            ..self.runner.clone()
        };
        let request = InvocationRequest {
            plan,
            owned_paths: None,
            check_command: None,
            publish_node_events: false,
            cancel,
        };
        let result = runner.run(&self.store, request).await;
        let outcome = prepared.outcome.lock().ok().and_then(|mut o| o.take());
        match (result.error_class, outcome) {
            (Some(Class::Cancelled), _) => Err(ContractError::Cancelled),
            // Its CLI is held for its quota: nothing ran, and the engine takes the quota break
            // (and its rollback) as for a quota signal from the CLI itself.
            (Some(Class::RateLimit), None) => Ok(HarnessOutcome {
                exit_code: 1,
                token_usage: TokenUsage::default(),
                quota_status: QuotaStatus::Exhausted {
                    provider: snapshot.provider.to_string(),
                    reset_unix_ms: None,
                },
                stdout_json: None,
                stdout_text: result.error_message.unwrap_or_default(),
                captured_files: Vec::new(),
            }),
            (Some(Class::Timeout), _) | (_, None) => Err(ContractError::Harness(
                result
                    .error_message
                    .unwrap_or_else(|| "The CLI did not run.".to_owned()),
            )),
            // A non-zero exit or a quota signal is the engine's to judge, as before.
            (_, Some(outcome)) => Ok(outcome),
        }
    }
}

/// Runs the node's own prepared command line (bound agent, library injection, local model
/// server) for the runner, copying its log to the engine's live log as well.
struct PreparedRun {
    inner: Arc<dyn HarnessAdapter>,
    request: HarnessRequest,
    live_log: mpsc::Sender<RawLogChunk>,
    outcome: Mutex<Option<HarnessOutcome>>,
}

#[async_trait]
impl HarnessAdapter for PreparedRun {
    async fn execute(
        &self,
        runner_request: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        // The runner's ticket (issued only with grants) reaches the node's own command line,
        // whose tool MCP server, when its CLI takes MCP, was wired in at run start.
        let mut request = self.request.clone();
        request.tool_access = runner_request.tool_access;
        let (tx, mut rx) = mpsc::channel::<RawLogChunk>(256);
        let live = self.live_log.clone();
        let tee = tokio::spawn(async move {
            while let Some(chunk) = rx.recv().await {
                let _ = live.send(chunk.clone()).await;
                let _ = log_tx.send(chunk).await;
            }
        });
        let executed = self.inner.execute(request, tx, cancel).await;
        let _ = tee.await;
        if let (Ok(outcome), Ok(mut slot)) = (&executed, self.outcome.lock()) {
            *slot = Some(outcome.clone());
        }
        executed
    }
}

/// [`NodeExecutor`] for bound agent nodes: the engine's agent executor with every CLI run going
/// through an [`InvocationBridge`].
pub struct AgentExecutor {
    inner: EngineAgentExecutor,
}

impl AgentExecutor {
    #[must_use]
    pub fn new(
        bridge: Arc<InvocationBridge>,
        worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
        asset_store: Arc<dyn AssetStore>,
        event_sink: Arc<dyn RunEventSink>,
        workspace: (bool, Option<String>, BTreeMap<NodeId, String>),
    ) -> Self {
        let (is_git, git_head, output_subdirs) = workspace;
        let adapter = bridge as Arc<dyn HarnessAdapter>;
        let inner = EngineAgentExecutor::new(worktree_driver, asset_store, adapter, event_sink)
            .with_workspace_config(is_git, git_head, output_subdirs);
        Self { inner }
    }
}

#[async_trait]
impl NodeExecutor for AgentExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        self.inner.execute(req).await
    }
}

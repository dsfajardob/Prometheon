pub mod agent;
pub mod input;
pub mod loop_controller;
pub mod start;

use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetStore, ContractResult, FlowGraph, FlowNode, FlowValue, GitSnapshot, HarnessAdapter,
    LoopPolicy, NodeExecutor, NodeExecutorRegistry, NodeId, NodeKind, PortId, RunEventSink, RunId,
    WorktreeDriver, WorktreeMergeOutcome,
};
use tokio::sync::Mutex;

pub use agent::AgentExecutor;
pub use input::InputExecutor;
pub use loop_controller::LoopControllerExecutor;
pub use start::StartExecutor;

/// Discriminant key identifying an executable [`NodeKind`] in [`DefaultNodeExecutorRegistry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKindKey {
    Start,
    Input,
    Agent,
    LoopController,
}

impl NodeKindKey {
    /// Maps a [`NodeKind`] to its registry key, or `None` for visual-only anchors (`NodeKind::End`)
    /// that never execute.
    #[must_use]
    pub const fn from_node_kind(kind: &NodeKind) -> Option<Self> {
        match kind {
            NodeKind::Start {} => Some(Self::Start),
            NodeKind::End {} => None,
            NodeKind::Input { .. } => Some(Self::Input),
            NodeKind::Agent { .. } | NodeKind::Harness { .. } => Some(Self::Agent),
            NodeKind::LoopController { .. } => Some(Self::LoopController),
        }
    }
}

/// Pure predicate returning `true` when `kind` is a non-executable visual-only anchor (`End`).
#[must_use]
pub const fn is_visual_only_kind(kind: &NodeKind) -> bool {
    NodeKindKey::from_node_kind(kind).is_none()
}

/// Pure extractor returning the [`LoopPolicy`] when `kind` is an iterative loop controller.
#[must_use]
pub const fn loop_policy(kind: &NodeKind) -> Option<&LoopPolicy> {
    match kind {
        NodeKind::LoopController { policy } => Some(policy),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Agent { .. }
        | NodeKind::Harness { .. } => None,
    }
}

/// Human-readable label for any [`NodeKind`] used in validation diagnostics.
#[must_use]
const fn node_kind_label(kind: &NodeKind) -> &'static str {
    match kind {
        NodeKind::Start {} => "Start",
        NodeKind::End {} => "End",
        NodeKind::Input { .. } => "Input",
        NodeKind::Agent { .. } | NodeKind::Harness { .. } => "Agent",
        NodeKind::LoopController { .. } => "LoopController",
    }
}

/// Validation diagnostic produced when an executable node's [`NodeKind`] has no registered
/// [`NodeExecutor`] in the active [`NodeExecutorRegistry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnregisteredNodeKindError {
    pub node_id: NodeId,
    pub kind_name: String,
}

impl fmt::Display for UnregisteredNodeKindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "no executor registered for node '{}' of kind '{}'",
            self.node_id, self.kind_name
        )
    }
}

impl std::error::Error for UnregisteredNodeKindError {}

/// Pure validator checking that every executable node in `graph` resolves to a registered
/// [`NodeExecutor`] in `registry`.
pub fn validate_registered_executors(
    graph: &FlowGraph,
    registry: &dyn NodeExecutorRegistry,
) -> Result<(), Vec<UnregisteredNodeKindError>> {
    let mut errors = Vec::new();
    for node in &graph.nodes {
        if is_visual_only_kind(&node.kind) {
            continue;
        }
        if registry.executor_for(&node.kind).is_none() {
            errors.push(UnregisteredNodeKindError {
                node_id: node.id.clone(),
                kind_name: node_kind_label(&node.kind).to_owned(),
            });
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Formats one or more [`UnregisteredNodeKindError`] diagnostics into a clear validation message.
#[must_use]
pub fn format_unregistered_executor_errors(errors: &[UnregisteredNodeKindError]) -> String {
    let joined = errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ");
    format!("flow validation failed: {joined}")
}

/// Map-backed [`NodeExecutorRegistry`] indexing node executors by [`NodeKindKey`].
#[derive(Clone, Default)]
pub struct DefaultNodeExecutorRegistry {
    executors: BTreeMap<NodeKindKey, Arc<dyn NodeExecutor>>,
}

impl DefaultNodeExecutorRegistry {
    /// Creates an empty registry with no executors registered.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Creates a registry populated with the built-in executors for `Start`, `Input`, `Agent`,
    /// and `LoopController`.
    #[must_use]
    pub fn with_defaults(
        worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
        asset_store: Arc<dyn AssetStore>,
        harness_adapter: Arc<dyn HarnessAdapter>,
        event_sink: Arc<dyn RunEventSink>,
    ) -> Self {
        Self::with_workspace_config(
            worktree_driver,
            asset_store,
            harness_adapter,
            event_sink,
            true,
            None,
            BTreeMap::new(),
        )
    }

    /// Creates a registry populated with the built-in executors and explicit workspace settings
    /// for [`AgentExecutor`].
    #[must_use]
    pub fn with_workspace_config(
        worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
        asset_store: Arc<dyn AssetStore>,
        harness_adapter: Arc<dyn HarnessAdapter>,
        event_sink: Arc<dyn RunEventSink>,
        workspace_is_git: bool,
        workspace_git_head: Option<String>,
        node_output_subdirs: BTreeMap<NodeId, String>,
    ) -> Self {
        let mut registry = Self::empty();
        registry.register(NodeKindKey::Start, Arc::new(StartExecutor));
        registry.register(NodeKindKey::Input, Arc::new(InputExecutor));
        registry.register(
            NodeKindKey::Agent,
            Arc::new(
                AgentExecutor::new(
                    worktree_driver,
                    asset_store,
                    harness_adapter,
                    event_sink,
                )
                .with_workspace_config(
                    workspace_is_git,
                    workspace_git_head,
                    node_output_subdirs,
                ),
            ),
        );
        registry.register(
            NodeKindKey::LoopController,
            Arc::new(LoopControllerExecutor),
        );
        registry
    }

    /// Registers or replaces the [`NodeExecutor`] responsible for `key`.
    pub fn register(
        &mut self,
        key: NodeKindKey,
        executor: Arc<dyn NodeExecutor>,
    ) -> &mut Self {
        self.executors.insert(key, executor);
        self
    }
}

impl NodeExecutorRegistry for DefaultNodeExecutorRegistry {
    fn executor_for(&self, kind: &NodeKind) -> Option<Arc<dyn NodeExecutor>> {
        let key = NodeKindKey::from_node_kind(kind)?;
        self.executors.get(&key).cloned()
    }
}

/// Thin [`WorktreeDriver`] decorator tracking acquired `(run_id, node_id)` worktree paths so the
/// coordinator can reuse worktrees across loop rounds, roll back on break/failure, and release
/// every lease on run completion or cancellation.
type PendingWorkspacesMap = BTreeMap<(RunId, NodeId), Vec<(NodeId, GitSnapshot)>>;

pub struct LeaseTrackingWorktreeDriver {
    inner: Arc<dyn WorktreeDriver>,
    leases: Mutex<BTreeMap<(RunId, NodeId), PathBuf>>,
    pending_workspaces: Mutex<PendingWorkspacesMap>,
}

impl LeaseTrackingWorktreeDriver {
    #[must_use]
    pub fn new(inner: Arc<dyn WorktreeDriver>) -> Self {
        Self {
            inner,
            leases: Mutex::new(BTreeMap::new()),
            pending_workspaces: Mutex::new(BTreeMap::new()),
        }
    }

    pub async fn set_pending_workspaces(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        inputs: Vec<(NodeId, GitSnapshot)>,
    ) {
        self.pending_workspaces
            .lock()
            .await
            .insert((run_id.clone(), node_id.clone()), inputs);
    }

    pub async fn take_pending_workspaces(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
    ) -> Vec<(NodeId, GitSnapshot)> {
        self.pending_workspaces
            .lock()
            .await
            .remove(&(run_id.clone(), node_id.clone()))
            .unwrap_or_default()
    }

    pub async fn has_lease(&self, run_id: &RunId, node_id: &NodeId) -> bool {
        self.leases
            .lock()
            .await
            .contains_key(&(run_id.clone(), node_id.clone()))
    }

    pub async fn snapshot_for_run(&self, run_id: &RunId) -> BTreeMap<NodeId, PathBuf> {
        let guard = self.leases.lock().await;
        guard
            .iter()
            .filter(|((lease_run_id, _), _)| lease_run_id == run_id)
            .map(|((_, node_id), path)| (node_id.clone(), path.clone()))
            .collect()
    }

    pub async fn release_run(&self, run_id: &RunId) {
        let node_ids: Vec<NodeId> = {
            let mut guard = self.leases.lock().await;
            let keys: Vec<(RunId, NodeId)> = guard
                .keys()
                .filter(|(lease_run_id, _)| lease_run_id == run_id)
                .cloned()
                .collect();
            for key in &keys {
                guard.remove(key);
            }
            keys.into_iter().map(|(_, node_id)| node_id).collect()
        };

        self.pending_workspaces
            .lock()
            .await
            .retain(|(lease_run_id, _), _| lease_run_id != run_id);

        for node_id in node_ids {
            if let Err(err) = self.inner.release(run_id, &node_id).await {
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

#[async_trait]
impl WorktreeDriver for LeaseTrackingWorktreeDriver {
    async fn acquire(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base: &GitSnapshot,
        dest: &Path,
        exclusive_handoff: bool,
    ) -> ContractResult<PathBuf> {
        let path = self
            .inner
            .acquire(run_id, node_id, base, dest, exclusive_handoff)
            .await?;
        self.leases
            .lock()
            .await
            .insert((run_id.clone(), node_id.clone()), path.clone());
        Ok(path)
    }

    async fn checkpoint(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<GitSnapshot> {
        self.inner.checkpoint(worktree, hidden_ref).await
    }

    async fn rollback(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<()> {
        self.inner.rollback(worktree, hidden_ref).await
    }

    async fn release(&self, run_id: &RunId, node_id: &NodeId) -> ContractResult<()> {
        self.leases
            .lock()
            .await
            .remove(&(run_id.clone(), node_id.clone()));
        self.inner.release(run_id, node_id).await
    }

    async fn prune_expired_leases(&self) -> ContractResult<()> {
        self.inner.prune_expired_leases().await
    }

    async fn merge_snapshot(
        &self,
        worktree: &Path,
        other: &GitSnapshot,
    ) -> ContractResult<WorktreeMergeOutcome> {
        self.inner.merge_snapshot(worktree, other).await
    }

    async fn publish_branch(
        &self,
        workspace_root: &Path,
        branch_name: &str,
        commit_sha: &str,
    ) -> ContractResult<()> {
        self.inner
            .publish_branch(workspace_root, branch_name, commit_sha)
            .await
    }
}

#[must_use]
pub(crate) fn build_broadcast_outputs(
    node: &FlowNode,
    default_port: PortId,
    value: &FlowValue,
) -> BTreeMap<PortId, FlowValue> {
    let mut outputs = BTreeMap::new();
    if node.outputs.is_empty() {
        outputs.insert(default_port, value.clone());
    } else {
        for port in &node.outputs {
            outputs.insert(port.id.clone(), value.clone());
        }
    }
    outputs
}

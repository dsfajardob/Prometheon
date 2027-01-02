pub mod agent;
pub mod gate;
pub mod input;
pub mod loop_controller;
pub mod router;
pub mod start;
pub mod subflow;

use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetStore, ContractError, ContractResult, FlowGraph, FlowNode, FlowValue, GitSnapshot,
    HarnessAdapter, LoopPolicy, NodeExecutionRequest, NodeExecutor, NodeExecutorRegistry, NodeId,
    NodeKind, PortId, RunEventSink, RunId, WorktreeDriver, WorktreeMergeOutcome,
    folder_worktree_node, traits::NodeExecutionFailure,
};
use tokio::sync::Mutex;

pub use agent::AgentExecutor;
pub use gate::{FlowGateRequest, GateExecutor, GateHook, RunGates, wait_for_me_steps};
pub use input::InputExecutor;
pub use loop_controller::LoopControllerExecutor;
pub use router::RouterExecutor;
pub use start::StartExecutor;
pub use subflow::SubFlowExecutor;

/// Discriminant key identifying an executable [`NodeKind`] in [`DefaultNodeExecutorRegistry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKindKey {
    Start,
    Input,
    Agent,
    Code,
    LoopController,
    Router,
    /// A step that runs another flow. No default executor: the daemon registers a
    /// [`SubFlowExecutor`] over its runner; until then a run refuses the node by
    /// `validate_registered_executors`.
    SubFlow,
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
            NodeKind::Code { .. } => Some(Self::Code),
            NodeKind::LoopController { .. } => Some(Self::LoopController),
            NodeKind::Router { .. } => Some(Self::Router),
            NodeKind::SubFlow { .. } => Some(Self::SubFlow),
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
        | NodeKind::Code { .. }
        | NodeKind::Harness { .. }
        | NodeKind::Router { .. }
        | NodeKind::SubFlow { .. } => None,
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
        NodeKind::Code { .. } => "Code",
        NodeKind::LoopController { .. } => "LoopController",
        NodeKind::Router { .. } => "Router",
        NodeKind::SubFlow { .. } => "SubFlow",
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
    let mut out = String::from("flow validation failed: ");
    for (idx, err) in errors.iter().enumerate() {
        if idx > 0 {
            out.push_str("; ");
        }
        let _ = fmt::Write::write_fmt(&mut out, format_args!("{err}"));
    }
    out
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
                AgentExecutor::new(worktree_driver, asset_store, harness_adapter, event_sink)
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
        registry.register(NodeKindKey::Router, Arc::new(RouterExecutor));
        registry
    }

    /// Registers or replaces the [`NodeExecutor`] responsible for `key`.
    pub fn register(&mut self, key: NodeKindKey, executor: Arc<dyn NodeExecutor>) -> &mut Self {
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

/// Another writable Git folder of the run's project (not the run's own folder): each agent node,
/// and each code node that writes code, works on it in a run worktree of its own
/// ([`flow_contracts::WorkspacePaths::run_folder_worktree`], leased as `<node>@<folder id>`),
/// from the head an earlier node handed on in its snapshot's `folder_heads`, else from `base`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RunFolder {
    /// The linked folder's id.
    pub id: String,
    /// One plain segment, unique in the run: its worktrees' and result branches' name.
    pub slug: String,
    /// The folder as linked.
    pub repo: PathBuf,
    /// Where the folder is inside its repository's checkout (empty at its top).
    #[serde(default)]
    pub prefix: PathBuf,
    /// The session's (or card's) branch head there, else the folder's `HEAD`.
    pub base: String,
    /// A linked worktree of the workspace's own repository: its result branches sit beside the
    /// workspace's there, as `prometheon/run-<8>-<slug>` (Git keeps no branch under another).
    #[serde(default)]
    pub in_workspace_repo: bool,
}

/// A node's worktree of one of the run's other folders ([`acquire_folders`]).
pub struct FolderTree<'a> {
    pub folder: &'a RunFolder,
    /// The folder in that worktree.
    pub path: PathBuf,
    /// The commit it started at, when no other head was merged in.
    start: Option<String>,
}

/// The node's worktree of each of `folders`: at the head the first of `handed` (workspace inputs)
/// handed on there, else the folder's base, with the heads the others handed on there merged in.
///
/// # Errors
/// A worktree that cannot be made, or heads that conflict in a folder.
pub async fn acquire_folders<'a>(
    driver: &LeaseTrackingWorktreeDriver,
    req: &NodeExecutionRequest,
    folders: &'a [RunFolder],
    handed: &[(NodeId, GitSnapshot)],
) -> Result<Vec<FolderTree<'a>>, NodeExecutionFailure> {
    let (run, node) = (&req.run_id, &req.node.id);
    let mut trees = Vec::with_capacity(folders.len());
    for folder in folders {
        let lease = folder_worktree_node(node, &folder.id);
        let dest =
            (req.workspace.run_folder_worktree(run, node, &folder.slug)).ok_or_else(|| {
                let why = format!("invalid worktree path for folder '{}'", folder.slug);
                NodeExecutionFailure::Contract(ContractError::InvalidInput(why))
            })?;
        let at = |commit: &str| GitSnapshot {
            repo_root: folder.repo.clone(),
            commit_sha: commit.to_owned(),
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        };
        let mut heads = (handed.iter())
            .filter_map(|(src, snap)| Some((src, snap.folder_heads.as_ref()?.get(&folder.id)?)));
        let first = heads.next();
        let rest: Vec<_> = heads.collect();
        let base = at(first.map_or(folder.base.as_str(), |(_, head)| head.as_str()));
        let reuse = req.iteration > 1
            && rest.is_empty()
            && (driver.can_reuse_worktree(run, &lease, &base.commit_sha)).await;
        let path = (driver.acquire(run, &lease, &base, &dest, reuse).await)
            .map_err(NodeExecutionFailure::Contract)?;
        for (src, head) in &rest {
            match driver.merge_snapshot(&path, &at(head)).await {
                Ok(WorktreeMergeOutcome::Clean) => {}
                Ok(WorktreeMergeOutcome::Conflict) => {
                    let first = first.map_or("", |(src, _)| src.as_str());
                    return Err(NodeExecutionFailure::Execution(format!(
                        "the work of {first} and {src} conflicts in {}",
                        folder.slug
                    )));
                }
                Err(err) => return Err(NodeExecutionFailure::Contract(err)),
            }
        }
        let start = rest.is_empty().then_some(base.commit_sha);
        trees.push(FolderTree {
            folder,
            path,
            start,
        });
    }
    Ok(trees)
}

/// Checkpoints each of `trees` under its own hidden ref, `refs/flows/<run>/<node>@<folder id>/
/// iter_<n>`: the head of each folder (folder id → commit), the commit it started at for one the
/// node left as it was (no file differs from it, its agent's own commits included).
///
/// # Errors
/// When Git cannot commit or read a folder.
pub async fn checkpoint_folders(
    driver: &LeaseTrackingWorktreeDriver,
    req: &NodeExecutionRequest,
    trees: &[FolderTree<'_>],
) -> ContractResult<Option<BTreeMap<String, String>>> {
    let mut heads = BTreeMap::new();
    for tree in trees {
        let node = folder_worktree_node(&req.node.id, &tree.folder.id);
        let hidden_ref = format!("refs/flows/{}/{node}/iter_{}", req.run_id, req.iteration);
        let snap = driver.checkpoint(&tree.path, &hidden_ref).await?;
        let mut unchanged = None;
        if let Some(start) = &tree.start {
            let differs = driver.head_differs_from(&tree.path, start).await?;
            unchanged = (!differs.unwrap_or(snap.diff_asset.is_some())).then_some(start);
        }
        let head = unchanged.map_or(snap.commit_sha, Clone::clone);
        heads.insert(tree.folder.id.clone(), head);
    }
    Ok((!heads.is_empty()).then_some(heads))
}

/// Thin [`WorktreeDriver`] decorator tracking acquired `(run_id, node_id)` worktree paths and
/// base commits so the coordinator can safely reuse worktrees across loop rounds, roll back on
/// break/failure, and release every lease on run completion or cancellation.
struct TrackedLease {
    path: PathBuf,
    base_commit: String,
    head_commit: Option<String>,
}

pub struct LeaseTrackingWorktreeDriver {
    inner: Arc<dyn WorktreeDriver>,
    leases: Mutex<BTreeMap<(RunId, NodeId), TrackedLease>>,
}

impl LeaseTrackingWorktreeDriver {
    #[must_use]
    pub fn new(inner: Arc<dyn WorktreeDriver>) -> Self {
        Self {
            inner,
            leases: Mutex::new(BTreeMap::new()),
        }
    }

    pub async fn can_reuse_worktree(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base_commit: &str,
    ) -> bool {
        self.leases
            .lock()
            .await
            .get(&(run_id.clone(), node_id.clone()))
            .is_some_and(|lease| {
                lease.base_commit == base_commit
                    || lease.head_commit.as_deref() == Some(base_commit)
            })
    }

    pub async fn snapshot_for_run(&self, run_id: &RunId) -> BTreeMap<NodeId, PathBuf> {
        let guard = self.leases.lock().await;
        guard
            .iter()
            .filter(|((lease_run_id, _), _)| lease_run_id == run_id)
            .map(|((_, node_id), lease)| (node_id.clone(), lease.path.clone()))
            .collect()
    }

    /// The commit the node's current attempt started from: its last checkpoint, else the
    /// commit its worktree was leased at.
    pub async fn start_commit(&self, run_id: &RunId, node_id: &NodeId) -> Option<String> {
        let leases = self.leases.lock().await;
        let lease = leases.get(&(run_id.clone(), node_id.clone()))?;
        let sha = lease
            .head_commit
            .as_ref()
            .unwrap_or(&lease.base_commit)
            .trim();
        (!sha.is_empty() && sha != "HEAD").then(|| sha.to_owned())
    }

    /// Updates the tracked head commit for `worktree` after an external commit (such as an
    /// attributed `CodeExecutor` commit) so subsequent loop rounds can reuse the worktree.
    pub async fn record_head_commit(&self, worktree: &Path, commit_sha: &str) {
        let mut leases = self.leases.lock().await;
        for lease in leases.values_mut() {
            if lease.path == worktree {
                lease.head_commit = Some(commit_sha.to_owned());
            }
        }
    }

    pub async fn release_run(&self, run_id: &RunId) {
        let node_ids: Vec<NodeId> = {
            let mut guard = self.leases.lock().await;
            let mut removed = Vec::new();
            guard.retain(|(lease_run_id, node_id), _| {
                if lease_run_id == run_id {
                    removed.push(node_id.clone());
                    false
                } else {
                    true
                }
            });
            removed
        };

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
        let mut leases = self.leases.lock().await;
        let key = (run_id.clone(), node_id.clone());
        if exclusive_handoff && let Some(existing) = leases.get_mut(&key) {
            path.clone_into(&mut existing.path);
        } else {
            leases.insert(
                key,
                TrackedLease {
                    path: path.clone(),
                    base_commit: base.commit_sha.clone(),
                    head_commit: None,
                },
            );
        }
        Ok(path)
    }

    async fn checkpoint(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<GitSnapshot> {
        let snap = self.inner.checkpoint(worktree, hidden_ref).await?;
        let mut leases = self.leases.lock().await;
        for lease in leases.values_mut() {
            if lease.path == worktree {
                lease.head_commit = Some(snap.commit_sha.clone());
            }
        }
        Ok(snap)
    }

    /// Rolls back `worktree` and the node's worktrees of the run's other folders
    /// ([`RunFolder`]), each checkpointed under the same hidden ref.
    async fn rollback(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<()> {
        self.inner.rollback(worktree, hidden_ref).await?;
        // The node's folder worktrees (`<node>@<folder id>`) go back to their own refs too.
        let folders: Vec<(PathBuf, String)> = {
            let mut leases = self.leases.lock().await;
            let owner = (leases.iter()).find(|(_, l)| l.path == worktree);
            let owner = owner.map(|((run, node), _)| (run.clone(), node.clone()));
            let mut folders = Vec::new();
            for ((run, node), lease) in leases.iter_mut() {
                let of_node = (owner.as_ref()).filter(|(r, n)| {
                    let rest = node.as_str().strip_prefix(n.as_str());
                    r == run && rest.is_some_and(|rest| rest.starts_with('@'))
                });
                if let Some((_, n)) = of_node {
                    let own = hidden_ref.replacen(&format!("/{n}/"), &format!("/{node}/"), 1);
                    folders.push((lease.path.clone(), own));
                }
                if of_node.is_some() || lease.path == worktree {
                    lease.head_commit = None;
                }
            }
            folders
        };
        for (folder, own_ref) in folders {
            self.inner.rollback(&folder, &own_ref).await?;
        }
        Ok(())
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

    async fn head_differs_from(
        &self,
        worktree: &Path,
        commit: &str,
    ) -> ContractResult<Option<bool>> {
        self.inner.head_differs_from(worktree, commit).await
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

    async fn delete_branch(
        &self,
        workspace_root: &Path,
        branch_name: &str,
        expected_commit_sha: &str,
    ) -> ContractResult<()> {
        self.inner
            .delete_branch(workspace_root, branch_name, expected_commit_sha)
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

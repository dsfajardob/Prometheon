use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use thiserror::Error;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::{
    AgentInvocation, AgentToolName, AssetHandle, AssetKind, Blake3Hash, BringInOutcome,
    BringSessionInRequest, CardWorktree, ContextFileType, DeliverRequest, DeliveryOutcome,
    DiffSummary, EffortId, EmergencyStopCounts, EnvChanges, EventFilter, FlowConfigFile, FlowGraph,
    FlowNode, FlowValue, GitIdentityReading, GitSnapshot, HarnessCapabilities, HarnessCommandLine,
    HarnessCommandOutput, HarnessCommandSpec, HarnessDescriptor, HarnessDetection, HarnessId,
    HarnessReportSection, HarnessStreamEvent, LoginState, MergeCardRequest, MergeOutcome, NewEvent,
    NodeId, NodeKind, OutputCheckContext, OutputCheckResult, OutputKind, PortId, QuotaStatus,
    RawLogChunk, RunEvent, RunId, RunTicket, SessionBranch, SessionId, StoredEvent, StreamSource,
    TakeBackOutcome, TakeBackPreview, TakeBackRequest, TokenUsage, ToolEndpoint, ToolWiring,
    TrackedProcessRecord, UndeliveredBranch, WorkspacePaths,
    session_runtime::{ExecutionLane, PermitBypassReason},
};

#[derive(Debug, Error)]
pub enum ContractError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("git operation failed: {0}")]
    Git(String),
    #[error("git hook '{hook}' rejected operation: {output}")]
    GitHookRejected { hook: String, output: String },
    #[error("git signing blocked: {reason}")]
    GitSigningBlocked { reason: String },
    #[error("CAS error: {0}")]
    Cas(String),
    #[error("harness execution failed: {0}")]
    Harness(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("execution cancelled")]
    Cancelled,
    #[error("{0}")]
    Other(String),
}

pub type ContractResult<T> = Result<T, ContractError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorktreeMergeOutcome {
    Clean,
    Conflict,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeOptions {
    pub hooks_enabled: bool,
    pub allow_submodule_commits: bool,
    pub ignored_files_to_copy: Vec<String>,
    pub target_branch: Option<String>,
}

#[async_trait]
pub trait WorktreeDriver: Send + Sync {
    /// Acquires an isolated detached checkout at `dest` (computed by the caller via
    /// [`WorkspacePaths::run_worktree`]), so the driver never decides where work is kept.
    async fn acquire(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base: &GitSnapshot,
        dest: &Path,
        exclusive_handoff: bool,
    ) -> ContractResult<PathBuf>;

    async fn acquire_worktree_with_options(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base: &GitSnapshot,
        dest: &Path,
        exclusive_handoff: bool,
        _options: &WorktreeOptions,
    ) -> ContractResult<PathBuf> {
        self.acquire(run_id, node_id, base, dest, exclusive_handoff)
            .await
    }

    async fn checkpoint(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<GitSnapshot>;

    async fn rollback(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<()>;

    async fn release(&self, run_id: &RunId, node_id: &NodeId) -> ContractResult<()>;

    async fn prune_expired_leases(&self) -> ContractResult<()>;

    async fn merge_snapshot(
        &self,
        _worktree: &Path,
        _other: &GitSnapshot,
    ) -> ContractResult<WorktreeMergeOutcome> {
        Ok(WorktreeMergeOutcome::Clean)
    }

    async fn publish_branch(
        &self,
        _workspace_root: &Path,
        _branch_name: &str,
        _commit_sha: &str,
    ) -> ContractResult<()> {
        Ok(())
    }

    async fn delete_branch(
        &self,
        _workspace_root: &Path,
        _branch_name: &str,
        _expected_commit_sha: &str,
    ) -> ContractResult<()> {
        Ok(())
    }

    /// Whether the files at `worktree`'s `HEAD` differ from those of `commit` (commits an agent
    /// made itself count); `None` when this driver cannot tell.
    async fn head_differs_from(
        &self,
        _worktree: &Path,
        _commit: &str,
    ) -> ContractResult<Option<bool>> {
        Ok(None)
    }
}

#[async_trait]
pub trait AssetStore: Send + Sync {
    async fn put_file(
        &self,
        path: &Path,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle>;

    async fn put_bytes(
        &self,
        bytes: &[u8],
        filename: &str,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle>;

    async fn open_read(&self, hash: &Blake3Hash) -> ContractResult<tokio::fs::File>;

    fn blob_path(&self, hash: &Blake3Hash) -> ContractResult<PathBuf>;

    async fn materialize(&self, hash: &Blake3Hash, dest_path: &Path) -> ContractResult<()>;

    /// As `put_file`, for a file an agent left: never through a link, and at most `max_bytes`.
    /// The default looks once with `symlink_metadata`; a store may check the file it opened.
    ///
    /// # Errors
    /// `InvalidInput` when `source_path` is a link, not a plain file, or above `max_bytes`.
    async fn put_file_bounded(
        &self,
        source_path: &Path,
        max_bytes: u64,
        kind: AssetKind,
        mime: &str,
        producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        let meta = tokio::fs::symlink_metadata(source_path).await?;
        if !meta.file_type().is_file() {
            return Err(ContractError::InvalidInput(format!(
                "'{}' is not a plain file",
                source_path.display()
            )));
        }
        if meta.len() > max_bytes {
            return Err(ContractError::InvalidInput(format!(
                "'{}' has {} bytes, more than the limit of {max_bytes}",
                source_path.display(),
                meta.len()
            )));
        }
        self.put_file(source_path, kind, mime, producer).await
    }

    /// Every blob of the store with its size and when it was last written, for a sweep of the
    /// blobs nothing refers to any more. Never through a link and never anything but a blob.
    /// Changes nothing.
    async fn list_blobs(&self) -> ContractResult<Vec<StoredBlob>> {
        Err(ContractError::Other(
            "this asset store does not list its blobs".to_owned(),
        ))
    }

    /// Deletes the blob `hash` names, a plain file inside the store, read-only or not; `false`
    /// when there is none. Never deletes a folder, a link or anything a link leads to. Whether
    /// the blob is still referenced is the caller's decision.
    ///
    /// # Errors
    /// `InvalidInput` when the blob's place holds anything but a plain file inside the store.
    async fn delete_blob(&self, hash: &Blake3Hash) -> ContractResult<bool> {
        let _ = hash;
        Err(ContractError::Other(
            "this asset store does not delete blobs".to_owned(),
        ))
    }
}

/// One blob of an [`AssetStore`], as [`AssetStore::list_blobs`] finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredBlob {
    pub hash: Blake3Hash,
    pub size_bytes: u64,
    /// When the blob's file was last written, in milliseconds since the Unix epoch.
    pub modified_at_utc_ms: i64,
}

/// Tool-service wiring and the in-memory run ticket handed to a spawned harness process.
///
/// Deliberately derives `Clone` and `Debug` only (no `Serialize`, `Deserialize` or `specta::Type`):
/// a ticket must never be serialized or written to logs or disk.
#[derive(Clone, Debug)]
pub struct ToolAccess {
    pub wiring: ToolWiring,
    pub ticket: RunTicket,
}

/// What an adapter runs: a resolved [`HarnessCommandLine`] plus optional [`ToolAccess`]
/// carrying the only typed path for an in-memory [`RunTicket`] into a spawned process.
#[derive(Clone, Debug)]
pub struct HarnessRequest {
    pub run_id: RunId,
    pub node_id: NodeId,
    pub iteration: u32,
    pub harness_id: Option<HarnessId>,
    pub command_line: HarnessCommandLine,
    pub output_globs: Vec<String>,
    pub workdir: PathBuf,
    pub scratch_dir: PathBuf,
    pub log_file: PathBuf,
    pub inputs: BTreeMap<PortId, FlowValue>,
    pub tool_access: Option<ToolAccess>,
}

impl HarnessRequest {
    /// The run key this request hands its process ([`crate::RUN_KEY_ENV_VAR`] of its command
    /// line), as its text. `None` for work outside a session's unit.
    #[must_use]
    pub fn run_key(&self) -> Option<&str> {
        self.command_line.run_key()
    }
}

#[derive(Clone, Debug)]
pub struct HarnessOutcome {
    pub exit_code: i32,
    pub token_usage: TokenUsage,
    pub quota_status: QuotaStatus,
    pub stdout_json: Option<serde_json::Value>,
    pub stdout_text: String,
    pub captured_files: Vec<PathBuf>,
}

#[async_trait]
pub trait HarnessAdapter: Send + Sync {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome>;
}

#[derive(Clone, Debug)]
pub struct NodeExecutionRequest {
    pub run_id: RunId,
    pub workspace: WorkspacePaths,
    pub node: FlowNode,
    pub iteration: u32,
    pub inputs: BTreeMap<PortId, FlowValue>,
    pub workspace_inputs: Vec<(NodeId, GitSnapshot)>,
    pub cancel: CancellationToken,
    pub prev_clean_snapshot: Option<GitSnapshot>,
    /// The key of this node's work, when the run does a session unit's work. The node's
    /// executor hands it to the process it starts ([`crate::RUN_KEY_ENV_VAR`]).
    pub run_key: Option<crate::RunKey>,
    /// The values the session was given (`given.<name>`); empty when it was given none.
    pub given: BTreeMap<String, String>,
}

impl NodeExecutionRequest {
    #[must_use]
    pub fn new(
        run_id: RunId,
        workspace: WorkspacePaths,
        node: FlowNode,
        iteration: u32,
        inputs: BTreeMap<PortId, FlowValue>,
        cancel: CancellationToken,
        prev_clean_snapshot: Option<GitSnapshot>,
    ) -> Self {
        Self {
            run_id,
            workspace,
            node,
            iteration,
            inputs,
            workspace_inputs: Vec::new(),
            cancel,
            prev_clean_snapshot,
            run_key: None,
            given: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn with_workspace_inputs(mut self, workspace_inputs: Vec<(NodeId, GitSnapshot)>) -> Self {
        self.workspace_inputs = workspace_inputs;
        self
    }

    #[must_use]
    pub fn with_run_key(mut self, run_key: Option<crate::RunKey>) -> Self {
        self.run_key = run_key;
        self
    }

    #[must_use]
    pub fn with_given(mut self, given: BTreeMap<String, String>) -> Self {
        self.given = given;
        self
    }
}

/// Why a node failed after its executor had results worth keeping (the tokens it spent, its
/// quota status, its log). An executor reports such a failure inside an `Ok` result, so the
/// coordinator can record the usage first and then fail the node. `Contract` keeps the
/// original error of an adapter, Git or the asset store; `Execution` is a failure of the
/// node's own work, such as a non-zero exit.
#[derive(Debug)]
pub enum NodeExecutionFailure {
    Contract(ContractError),
    Execution(String),
}

impl Clone for NodeExecutionFailure {
    fn clone(&self) -> Self {
        match self {
            Self::Contract(err) => Self::Contract(match err {
                ContractError::Io(io_err) => {
                    ContractError::Io(std::io::Error::new(io_err.kind(), io_err.to_string()))
                }
                ContractError::Git(msg) => ContractError::Git(msg.clone()),
                ContractError::GitHookRejected { hook, output } => ContractError::GitHookRejected {
                    hook: hook.clone(),
                    output: output.clone(),
                },
                ContractError::GitSigningBlocked { reason } => ContractError::GitSigningBlocked {
                    reason: reason.clone(),
                },
                ContractError::Cas(msg) => ContractError::Cas(msg.clone()),
                ContractError::Harness(msg) => ContractError::Harness(msg.clone()),
                ContractError::Database(msg) => ContractError::Database(msg.clone()),
                ContractError::InvalidInput(msg) => ContractError::InvalidInput(msg.clone()),
                ContractError::Cancelled => ContractError::Cancelled,
                ContractError::Other(msg) => ContractError::Other(msg.clone()),
            }),
            Self::Execution(msg) => Self::Execution(msg.clone()),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NodeExecutionResult {
    pub outputs: BTreeMap<PortId, FlowValue>,
    pub token_usage: TokenUsage,
    pub quota_status: QuotaStatus,
    pub log_asset: Option<AssetHandle>,
    pub worktree_path: Option<PathBuf>,
    pub checkpoint_ref: Option<String>,
    pub rolled_back_to_ref: Option<String>,
    pub failure: Option<NodeExecutionFailure>,
}

#[async_trait]
pub trait NodeExecutor: Send + Sync {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult>;
}

/// Finds the executor of a node. The coordinator runs every node through this lookup, so a new
/// node kind is a new executor, not a new branch in the scheduler.
pub trait NodeExecutorRegistry: Send + Sync {
    /// `None` means no executor is registered for this kind; the graph must fail validation
    /// before it runs.
    fn executor_for(&self, kind: &NodeKind) -> Option<Arc<dyn NodeExecutor>>;
}

/// Judges a submitted output against its contract. Pure: everything that needs I/O arrives
/// in the context as evidence. One implementation per `OutputKind`.
pub trait OutputCheck: Send + Sync {
    fn kind(&self) -> OutputKind;

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult;
}

#[async_trait]
pub trait RunEventSink: Send + Sync {
    async fn emit(&self, event: RunEvent);
}

/// Durable workspace process registry sink receiving pre-launch reservations, post-spawn OS
/// identity updates, and teardown removals so orphan sweeps can reap crashed process groups
/// without signaling recycled PIDs.
#[async_trait]
pub trait ProcessRegistrySink: Send + Sync {
    /// Inserts or updates a [`TrackedProcessRecord`] (recorded as `Launching` before `spawn()`
    /// and updated to `Running` with [`crate::OsProcessIdentity`] before output streams).
    async fn upsert(&self, record: TrackedProcessRecord) -> ContractResult<()>;

    /// Removes (or closes) the tracked process row on normal exit, cancellation, or launch failure.
    async fn remove(&self, process_id: &str) -> ContractResult<()>;
}

/// What the process watch of a run may keep, handed by the daemon to the adapter that runs
/// CLIs. An adapter that was given none watches nothing and starts no task. Nothing the watch
/// read of a process leaves the adapter before it went through `describe`.
pub trait ProcessWatchPolicy: Send + Sync {
    /// The settings in force for a run that starts now.
    fn settings(&self) -> crate::inside::ProcessWatchSettings;

    /// Pure. The kind of a process, told from `program` (its program name) and `is_run_cli`
    /// (it is the run's own CLI) alone, and the text kept for it: the program's name, at most
    /// [`crate::inside::PROCESS_COMMAND_MAX_CHARS`] characters. The watch calls it with
    /// `command_line: None`; nothing of a command line is read or kept.
    fn describe(
        &self,
        program: &str,
        command_line: Option<&str>,
        is_run_cli: bool,
    ) -> (crate::inside::ProcessKind, String);
}

/// What a node asks of the [`ExecutionPermitPool`] before its agent invocation starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionPermitRequest {
    pub run_id: RunId,
    pub node_id: NodeId,
    /// The session the run belongs to. Places are handed out round-robin between sessions;
    /// a run without a session takes its turn as one of its own.
    pub session_id: Option<SessionId>,
    /// The top session of `session_id`'s tree, when it is a child session: a tree takes its
    /// turn as one.
    pub top_session_id: Option<SessionId>,
    /// The harness the invocation runs on; its cap in `ConcurrencySettings::per_harness_caps`
    /// applies as well as the global one.
    pub harness_id: HarnessId,
    /// The invocation runs on the user's local model server, so the local cap applies too.
    pub local_model: bool,
    pub lane: ExecutionLane,
    /// Set when the invocation runs without taking a place.
    pub bypass: Option<PermitBypassReason>,
    /// Library tools only one run may use at a time. The invocation waits until no running one
    /// holds any of them, takes them all at once with its place and gives them back with it. A
    /// request with `bypass` holds none of them.
    pub exclusive_items: Vec<crate::LibraryItemId>,
}

/// A place to run, held while the invocation runs. Dropping it gives the place back.
pub struct ExecutionPermit {
    lane: ExecutionLane,
    waited: Duration,
    bypass: Option<PermitBypassReason>,
    _release: Option<Box<dyn std::any::Any + Send + Sync>>,
}

impl ExecutionPermit {
    /// A place taken after `waited`; dropping `release` gives it back.
    #[must_use]
    pub fn granted(
        lane: ExecutionLane,
        waited: Duration,
        release: impl std::any::Any + Send + Sync,
    ) -> Self {
        Self {
            lane,
            waited,
            bypass: None,
            _release: Some(Box::new(release)),
        }
    }

    /// No place taken, for `reason`.
    #[must_use]
    pub fn bypassed(lane: ExecutionLane, reason: PermitBypassReason) -> Self {
        Self {
            lane,
            waited: Duration::ZERO,
            bypass: Some(reason),
            _release: None,
        }
    }

    #[must_use]
    pub fn lane(&self) -> ExecutionLane {
        self.lane
    }

    /// Time spent in line, left out of the node's working time.
    #[must_use]
    pub fn waited(&self) -> Duration {
        self.waited
    }

    #[must_use]
    pub fn bypass(&self) -> Option<PermitBypassReason> {
        self.bypass
    }
}

/// Daemon-wide limits on how many agent invocations run at once (`ConcurrencySettings`).
/// Every invocation acquires a permit first; the pool reports places in line as
/// `SessionEvent::NodeQueueUpdated` and the start as `SessionEvent::NodeQueueAdmitted`.
#[async_trait]
pub trait ExecutionPermitPool: Send + Sync {
    /// Waits for a place under every cap that applies to `req`; a judge goes before ordinary
    /// work. A request with `bypass` returns at once without taking a place. Dropping the
    /// future leaves the line.
    async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit>;
}

/// The durable event log of one workspace, kept in that workspace's store. An event is
/// stored, and so has its `seq`, before any subscriber sees it; a client that reconnects
/// replays from the last `seq` it saw.
///
/// There is one writer, so subscribers receive events in `seq` order. To miss nothing, a
/// client subscribes first, then replays from the last `seq` it saw, then ignores any live
/// event whose `seq` it already has. `seq` counts per workspace: a client that follows
/// several workspaces subscribes to each and remembers the last `seq` of each.
#[async_trait]
pub trait EventStore: Send + Sync {
    async fn append(&self, event: NewEvent) -> ContractResult<StoredEvent>;

    /// Live events, each sent after it was stored.
    fn subscribe(&self) -> broadcast::Receiver<StoredEvent>;

    /// Events with `seq` greater than `since_seq` that match the filter, oldest first, at most
    /// `limit` of them.
    async fn replay(
        &self,
        filter: &EventFilter,
        since_seq: u64,
        limit: u32,
    ) -> ContractResult<Vec<StoredEvent>>;

    /// The `seq` of the newest stored event, or 0 when the log is empty.
    async fn last_seq(&self) -> ContractResult<u64>;
}

/// Local Git delivery: session branches, card worktrees, merging a card and putting the
/// session's work into the user's branch. No remotes and no hosting services. Every branch it
/// creates is under [`crate::APP_BRANCH_PREFIX`]; only `deliver` and `take_back` write a user
/// branch. Agent commits carry the agent as author and the repository's identity as committer.
#[async_trait]
pub trait DeliveryDriver: Send + Sync {
    /// The identity Git commits with in this repository and where it came from (`git config
    /// --show-origin --show-scope`), or `None` when none is configured. Never writes Git config
    /// and keeps no copy.
    async fn identity(&self, repo: &Path) -> ContractResult<Option<GitIdentityReading>>;

    /// The identity of the user's global Git config, read the same way.
    async fn global_identity(&self) -> ContractResult<Option<GitIdentityReading>>;

    /// Creates the session's branch ([`crate::session_branch_name`]) from the head of
    /// `base_branch`. `known` is the session branch this session's folder binding already
    /// names; an existing branch is adopted when it is that one. With no `known` (a start that
    /// stopped before its binding was written), an existing branch is adopted only while its
    /// head is in `base_branch` (no commit of its own); else it is an error, as is an existing
    /// branch that `known` names otherwise. A symbolic ref is never adopted.
    async fn ensure_session_branch(
        &self,
        repo: &Path,
        session_id: &SessionId,
        base_branch: &str,
        known: Option<&str>,
    ) -> ContractResult<SessionBranch>;

    /// Creates the branch of a child session ([`crate::session_branch_name`]) at `base_commit`,
    /// the full SHA of a commit in `repo`, and never from a branch of the user. `known` is the
    /// branch its folder binding already names; an existing branch is adopted when it is that
    /// one or its head is `base_commit`.
    async fn ensure_session_branch_at(
        &self,
        repo: &Path,
        session_id: &SessionId,
        base_commit: &str,
        known: Option<&str>,
    ) -> ContractResult<SessionBranch> {
        let _ = (repo, session_id, base_commit, known);
        Err(ContractError::Other(
            "this delivery driver does not make a session branch at a commit".to_owned(),
        ))
    }

    /// The isolated checkout for one card on `branch`, branched from the session branch,
    /// created at `dest`. The caller names the branch with [`crate::card_branch_name`] (and
    /// handles a code that gives none) and takes `dest` from `WorkspacePaths::card_worktree`,
    /// so the driver never decides names or where work is kept. Returns the existing checkout
    /// when `dest` (keyed by the card's id) has one on `branch`. An existing `branch` with no
    /// checkout at `dest` is adopted only with `own_branch`: the caller recorded that this card
    /// made it earlier (`SessionCard::branch_name`); else it is refused, so a card never takes
    /// over a branch another card (one deleted, with the same code) left behind.
    async fn card_worktree(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        branch: &str,
        dest: &Path,
        own_branch: bool,
    ) -> ContractResult<CardWorktree>;

    /// Removes a card's checkout once its work is merged or abandoned. Its branch stays.
    async fn remove_card_worktree(
        &self,
        repo: &Path,
        worktree: &CardWorktree,
    ) -> ContractResult<()>;

    async fn diff(&self, repo: &Path, base: &str, head: &str) -> ContractResult<DiffSummary>;

    async fn merge_card(&self, req: &MergeCardRequest) -> ContractResult<MergeOutcome>;

    /// Merges the session branch's head into the card's branch in memory (card head first,
    /// session head second as parents, as the repository's identity in either author mode)
    /// and moves the card's branch there: with `git merge --ff-only` in the checkout that has
    /// it open, which keeps untracked and ignored files and refuses what is in the way, else
    /// with a compare-and-swap. Under the repository's lock; a conflict or changes in the way
    /// change nothing.
    async fn bring_session_in(
        &self,
        req: &BringSessionInRequest,
    ) -> ContractResult<BringInOutcome> {
        let _ = req;
        Err(ContractError::Other(
            "this delivery driver does not bring the session branch into a card".to_owned(),
        ))
    }

    /// Never leaves the target branch half changed: a conflict or a refusal changes nothing.
    /// How it writes the branch is on [`DeliverRequest`].
    async fn deliver(&self, req: &DeliverRequest) -> ContractResult<DeliveryOutcome>;

    /// Merges the session branch's target branch into it, so a delivery that conflicted can be
    /// fixed; after a squash delivery from the session tip that squash recorded. A conflict
    /// changes nothing on the session branch and names the files; the session then fixes them on
    /// a card, which merges [`crate::meeting_branch_name`] when a squash came in between.
    async fn bring_target_in(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        message: &str,
    ) -> ContractResult<MergeOutcome>;

    /// Deletes those of `branches` that are under [`crate::APP_BRANCH_PREFIX`] and that `git
    /// merge-base --is-ancestor` proves are contained in `target_branch`, and returns their
    /// names. Never deletes any other branch.
    async fn tidy_branches(
        &self,
        repo: &Path,
        target_branch: &str,
        branches: &[String],
    ) -> ContractResult<Vec<String>>;

    /// The short names of the local branches (`refs/heads/*`) of `repo`, sorted, without those
    /// under [`crate::APP_BRANCH_PREFIX`]: the choices for a folder's target branch. Changes
    /// nothing.
    async fn list_local_branches(&self, repo: &Path) -> ContractResult<Vec<String>> {
        let _ = repo;
        Err(ContractError::Other(
            "this delivery driver does not list branches".to_owned(),
        ))
    }

    /// The app's branches of `repo` whose names start with `prefix` (itself under
    /// [`crate::APP_BRANCH_PREFIX`]) and that hold commits `target_branch` does not reach, each
    /// with how many: the work a delete would lose. A branch fully contained in the target, a
    /// symbolic ref and every branch of the user are left out. Changes nothing.
    async fn undelivered_branches(
        &self,
        repo: &Path,
        target_branch: &str,
        prefix: &str,
    ) -> ContractResult<Vec<UndeliveredBranch>> {
        let _ = (repo, target_branch, prefix);
        Err(ContractError::Other(
            "this delivery driver does not list undelivered branches".to_owned(),
        ))
    }

    /// Deletes those of `branches`, named by the caller, that are under
    /// [`crate::APP_BRANCH_PREFIX`], exist, are not symbolic and are not checked out (or
    /// rebased or bisected) in any worktree, nor a session branch whose card checkouts still
    /// exist; returns the names it deleted. Only the branch names go: no commit, no checkout and
    /// no other branch is touched.
    async fn delete_app_branches(
        &self,
        repo: &Path,
        branches: &[String],
    ) -> ContractResult<Vec<String>> {
        let _ = (repo, branches);
        Err(ContractError::Other(
            "this delivery driver does not delete branches".to_owned(),
        ))
    }

    /// What [`DeliveryDriver::take_back`] would do now. Changes nothing: the conflict check
    /// against later commits runs in memory (`git merge-tree`).
    async fn preview_take_back(&self, req: &TakeBackRequest) -> ContractResult<TakeBackPreview>;

    /// Takes a delivery back with one new revert commit on the target branch, made as the
    /// repository's identity, without rewriting history; the same revert goes onto the session
    /// branch. Both reverts are computed in memory (`git merge-tree`, `git commit-tree`) before
    /// either ref is written, so the target is never reverted while the session branch cannot
    /// be. The target branch is then written as in `deliver` (see [`DeliverRequest`]). Refused,
    /// with nothing changed, when there are changes in the way as defined there, when later
    /// commits conflict on either branch, or when the delivery was already taken back.
    async fn take_back(&self, req: &TakeBackRequest) -> ContractResult<TakeBackOutcome>;

    /// Writes the session's documents of record (`documents`: path relative to the
    /// repository root, with `/` separators, to content) into the session branch and commits
    /// them as the repository's identity with `message`. Returns the new commit, or `None`
    /// when nothing changed. A refused commit (a Git hook) leaves the branch and its worktree
    /// as they were and is `ContractError::GitHookRejected`. Never touches the user's branches.
    async fn commit_documents_to_session_branch(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        documents: &BTreeMap<String, Vec<u8>>,
        message: &str,
    ) -> ContractResult<Option<String>> {
        let _ = (repo, session_branch, documents, message);
        Err(ContractError::Other(
            "this delivery driver does not commit documents".to_owned(),
        ))
    }
}

/// One way for a running CLI to reach the tool service (an MCP helper, a helper on `PATH`).
pub trait AgentToolTransport: Send + Sync {
    fn name(&self) -> &'static str;

    /// Whether a harness with these capabilities can use this transport.
    fn supports(&self, capabilities: &HarnessCapabilities) -> bool;

    /// Pure. How a run reaches the tool service through this transport. It never sees the
    /// ticket: it names the variable, and the adapter sets the value on the process it spawns.
    fn wiring(&self, endpoint: &ToolEndpoint, tools: &[AgentToolName]) -> ToolWiring;
}

/// Keeps the computer awake for as long as it lives. The computer may sleep again when every
/// guard has been dropped.
pub trait KeepAwakeGuard: Send + Sync {}

/// A started process together with everything it started.
pub trait ProcessTree: Send + Sync {
    /// Ends all of it.
    fn kill(&self) -> ContractResult<()>;
}

/// What the app asks of the operating system. One implementation per OS.
pub trait PlatformServices: Send + Sync {
    /// Prepares a command so that everything it starts can be ended together (its own process
    /// group on Unix). Called before the command is spawned.
    fn isolate(&self, command: &mut std::process::Command);

    /// Takes hold of a process right after it was spawned from an isolated command (on
    /// Windows this is where it joins a job object). The handle ends the whole tree.
    fn adopt(&self, child_pid: u32) -> ContractResult<Box<dyn ProcessTree>>;

    fn notify(&self, title: &str, body: &str) -> ContractResult<()>;

    /// Opens a file or folder with the user's default app.
    fn open_path(&self, path: &Path) -> ContractResult<()>;

    /// Opens an address in the user's browser.
    fn open_url(&self, url: &str) -> ContractResult<()>;

    /// Keeps the computer from sleeping while the returned guard lives.
    fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>>;

    // ── Added with defaults (D-038), so a backend can adopt them one at a time ──────────

    /// What this computer provides. The default claims nothing: an empty list.
    fn capabilities(&self) -> crate::platform::PlatformCapabilities {
        crate::platform::PlatformCapabilities {
            os: crate::platform::OsKind::current(),
            capabilities: Vec::new(),
            host_tools: Vec::new(),
        }
    }

    /// The OS's own folder for this app's settings and definitions, used only when the daemon
    /// was given no `--data-dir`. The default knows none.
    fn os_data_dir(&self) -> Option<PathBuf> {
        None
    }

    /// The user's home folder. The default knows none.
    fn home_dir(&self) -> Option<PathBuf> {
        None
    }

    /// Whether the user may create files in this folder. The default cannot tell.
    fn is_writable_dir(&self, _dir: &Path) -> ContractResult<bool> {
        Err(ContractError::Other(
            "folder probes are not supported here".into(),
        ))
    }

    /// Whether this file can be run as a program. The default cannot tell.
    fn is_executable(&self, _path: &Path) -> ContractResult<bool> {
        Err(ContractError::Other(
            "file probes are not supported here".into(),
        ))
    }

    /// Shows one desktop notification through [`Self::notify`].
    fn send_notification(
        &self,
        notification: &crate::platform::DesktopNotification,
    ) -> ContractResult<()> {
        self.notify(&notification.title, &notification.body)
    }

    /// Opens a path or an address through [`Self::open_path`] or [`Self::open_url`].
    fn open(&self, request: &crate::platform::OpenRequest) -> crate::platform::OpenOutcome {
        let opened = match request {
            crate::platform::OpenRequest::Path { path } => self.open_path(path),
            crate::platform::OpenRequest::Url { url } => self.open_url(url),
        };
        match opened {
            Ok(()) => crate::platform::OpenOutcome::Opened,
            Err(err) => crate::platform::OpenOutcome::Failed {
                reason: err.to_string(),
            },
        }
    }

    /// Applies a custom OS application icon (Finder/Dock/Spotlight `.app` bundle on macOS,
    /// Start Menu/Desktop `.lnk` shortcut `.ico` on Windows, XDG desktop icon on Linux),
    /// or restores the built-in default Prometheon icon when `icon_png_path` is `None`.
    fn set_app_icon(&self, _icon_png_path: Option<&Path>) -> ContractResult<()> {
        Ok(())
    }
}

#[async_trait]
pub trait CliProviderDetector: Send + Sync {
    async fn detect(&self) -> Vec<HarnessDetection>;

    /// Full detection sweep returning binary detections alongside any live CLI-discovered models
    /// and plan quota windows. Defaults to [`Self::detect`] with empty model and quota maps so
    /// minimal mock detectors need no extra implementation.
    async fn detect_full(&self) -> crate::ProviderProbeBatch {
        crate::ProviderProbeBatch {
            detections: self.detect().await,
            discovered_models: BTreeMap::new(),
            plan_windows: Vec::new(),
        }
    }

    /// Probes live plan quota windows for already-detected installed harnesses. Defaults to an
    /// empty list so offline test detectors never spawn host CLIs.
    async fn probe_quotas(
        &self,
        _detections: &[HarnessDetection],
    ) -> Vec<(HarnessId, crate::PlanWindowSample, i64)> {
        Vec::new()
    }
}

/// Unified backend interface implemented by each concrete CLI harness class
/// (`AntigravityHarness`, `ClaudeCodeHarness`, `CodexHarness`, `PiHarness`,
/// `OpenCodeHarness`, `HermesHarness`) and referenced by declarative agent config files.
pub trait CliHarnessBackend: Send + Sync {
    /// The open id of this harness. Agent definitions name it and the registry is keyed by it.
    fn harness_id(&self) -> HarnessId;

    fn class_name(&self) -> &'static str;

    fn display_name(&self) -> &'static str;

    fn binary_name(&self) -> &'static str;

    fn capabilities(&self) -> Vec<String>;

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortId>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        capabilities: &[String],
    ) -> Vec<String>;

    // ── The harness contract ─────────────────────────────────────────────────────────────
    // Each method has a default so a harness class can adopt them one at a time.

    /// What this class implements. Callers branch on these flags, never on the harness id.
    fn harness_capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities::default()
    }

    /// Pure. Refuses an invocation this class cannot pass faithfully, such as a read-only folder
    /// its CLI's write-deny form cannot hold exactly; the error names what it refused. Callers
    /// check it before `build_invocation`. The default accepts every invocation.
    fn validate_invocation(&self, _invocation: &AgentInvocation) -> Result<(), ContractError> {
        Ok(())
    }

    /// Pure. The arguments that keep the invocation's `read_only_dirs` read-only for this CLI,
    /// added to a command line prepared without them. Each is one self-contained `--flag=value`
    /// token, so it can go at any place among the options. The error names a folder this class
    /// cannot hold. The default passes nothing: its CLI has no write-deny form.
    fn read_only_args(&self, _invocation: &AgentInvocation) -> Result<Vec<String>, ContractError> {
        Ok(Vec::new())
    }

    /// Pure. The command line of one agent run. This is the only place that knows this CLI's
    /// flags.
    fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
        HarnessCommandLine {
            program: self.binary_name().to_owned(),
            args: self.build_agent_invocation_args(
                invocation.model.as_deref().unwrap_or_default(),
                invocation.effort.clone(),
                &invocation.system_prompt,
                &invocation.prompt,
                &[],
            ),
            ..HarnessCommandLine::default()
        }
    }

    /// Pure. Points one run at the user's own OpenAI-compatible model server: `server_url` is
    /// its address (never a key), `model_id` the model as that server lists it and `scratch_dir`
    /// the run's own folder. The default leaves the command line as it is: the CLI cannot use one.
    fn attach_local_model_server(
        &self,
        _cmd: &mut HarnessCommandLine,
        _scratch_dir: &Path,
        _server_url: &str,
        _model_id: &str,
    ) {
    }

    /// Pure. The meaning of one line this CLI printed during a run. A line of a structured
    /// kind the class does not map must come back as `HarnessStreamEvent::Unknown`. The raw
    /// line reaches the run log either way, so returning nothing hides nothing.
    fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
        match source {
            StreamSource::Stdout => vec![HarnessStreamEvent::Text {
                text: line.to_owned(),
            }],
            StreamSource::Stderr => Vec::new(),
        }
    }

    /// Pure. The command line that runs one personalized command for real, or `None` when the
    /// command cannot run outside the CLI's interactive session. `spec` comes from the harness
    /// definition file. `extra_args` stay discrete arguments; the runner passes none today,
    /// because no command definition declares which arguments it accepts (D-047).
    fn command_invocation(
        &self,
        spec: &HarnessCommandSpec,
        extra_args: &[String],
    ) -> Option<HarnessCommandLine> {
        let args = spec.args.as_ref()?;
        Some(HarnessCommandLine {
            program: self.binary_name().to_owned(),
            args: args.iter().chain(extra_args).cloned().collect(),
            ..HarnessCommandLine::default()
        })
    }

    /// The names this class accepts in `HarnessCommandSpec::output_parser`. The definition
    /// loader rejects a harness file that names any other.
    fn output_parsers(&self) -> &'static [&'static str] {
        &[]
    }

    /// Pure. Reads what a personalized command printed. An empty list means the class could
    /// not read it and the output is shown as printed.
    fn parse_command_output(
        &self,
        _spec: &HarnessCommandSpec,
        _output: &HarnessCommandOutput,
    ) -> Vec<HarnessReportSection> {
        Vec::new()
    }

    /// Environment changes that keep every run of this CLI independent of the user's
    /// interactive setup (colors, pagers, update checks). The adapter applies them before the
    /// `env` of the command line being run.
    fn clean_run_env(&self) -> EnvChanges {
        EnvChanges::default()
    }

    /// A cheap command that tells whether the user is signed in to this CLI. `None` when the
    /// CLI offers no such command.
    fn login_probe(&self) -> Option<HarnessCommandLine> {
        None
    }

    /// Pure. Reads the output of `login_probe`.
    fn parse_login_probe(&self, _output: &HarnessCommandOutput) -> LoginState {
        LoginState::Unknown
    }

    /// Read-only command or stdio RPC that lists the models this CLI currently exposes. `None`
    /// when the CLI offers no model-listing command.
    fn models_probe(&self) -> Option<HarnessCommandLine> {
        None
    }

    /// Pure. Reads the output of [`Self::models_probe`] into live model definitions and an
    /// optional CLI-declared default model id.
    fn parse_models_probe(&self, _output: &HarnessCommandOutput) -> crate::DiscoveredModels {
        crate::DiscoveredModels::default()
    }

    /// Read-only command or stdio RPC that reports the user's current plan quota windows without
    /// spending model tokens. `None` when the CLI offers no such query.
    fn quota_probe(&self) -> Option<HarnessCommandLine> {
        None
    }

    /// Pure. Reads the output of [`Self::quota_probe`] into normalized plan window samples.
    fn parse_quota_probe(&self, _output: &HarnessCommandOutput) -> Vec<crate::PlanWindowSample> {
        Vec::new()
    }

    /// How this CLI reports token usage while a run is going on, before any report has come:
    /// `Reported` when its stream carries usage as it goes, `NotReportedUntilEnd` when usage
    /// comes only with the end, `Unreported` (the default) when it never comes. A class never
    /// answers `Incomplete`. Everything else about a live run (state, last action, text and
    /// reasoning, tool calls, tokens) is reported through `parse_stream_line`.
    fn live_usage_reporting(&self) -> crate::live::TelemetryReportingState {
        crate::live::TelemetryReportingState::Unreported
    }

    /// Pure. Where this CLI keeps its own record of the session `session_id` (the id of its
    /// `SessionStarted` event), when that record gets token counts the stream does not carry.
    /// `None` (the default): there is no such record. The class describes the place; the
    /// adapter finds and follows the file.
    fn session_record_locator(
        &self,
        _session_id: &str,
    ) -> Option<crate::live::SessionRecordLocator> {
        None
    }

    /// Pure. Reads one line of the session record that `session_record_locator` names. It
    /// returns token counts (`Usage` with scope `Total`: the session's count as the record
    /// states it) and plan windows (`Quota`) and nothing else: the prompts and answers in the
    /// record are never read out.
    fn parse_session_record_line(&self, _line: &str) -> Vec<HarnessStreamEvent> {
        Vec::new()
    }

    /// Pure. The plan windows a CLI printed once a run ended (`output` is the end of what it
    /// printed). Empty (the default): this CLI prints none, and nothing is ever probed.
    fn read_post_run_plan_windows(&self, _output: &str) -> Vec<crate::PlanWindowSample> {
        Vec::new()
    }

    /// How this CLI is asked to use several agents of its own for one task (the node's
    /// Multi-agent switch), in the words its docs use. `None` (the default): it has no way,
    /// and no switch is offered.
    fn multi_agent_way(&self) -> Option<crate::MultiAgentWay> {
        None
    }

    /// Whether this class reads its CLI's sub-agents at all. `false` (the default): the CLI
    /// says nothing about them that the class understands, and a run of it shows "This CLI
    /// does not report its sub-agents" where their tree would be.
    fn reports_sub_agents(&self) -> bool {
        false
    }

    /// Whether an agent of this CLI commits its own work in a run's Git worktree. `true` (the
    /// default): it can run git there, and work it leaves uncommitted is its leftovers. `false`:
    /// it cannot (Antigravity's sandbox does not reach the repository's `.git` folder, and its
    /// prompt tells it not to try), so the app commits a code agent's work when it hands it in,
    /// as for an agent with no shell, and never asks it to commit or merge.
    fn commits_own_work(&self) -> bool {
        true
    }

    /// Pure. What one line this CLI printed says about its sub-agents: their start, what they
    /// do and their end. It is called on the same lines as `parse_stream_line`, whose result
    /// it never changes: the run's own events, turns and usage are read there as before.
    fn parse_sub_agent_line(
        &self,
        _line: &str,
        _source: StreamSource,
    ) -> Vec<crate::inside::SubAgentStreamEvent> {
        Vec::new()
    }

    /// Pure. Post-run command exporting one observed sub-agent child session (`None` by default,
    /// or when `sub_agent_ref` fails D-058 CLI-argument validation).
    fn sub_agent_export_command(&self, _sub_agent_ref: &str) -> Option<HarnessCommandLine> {
        None
    }

    /// Pure. Parses [`Self::sub_agent_export_command`] output into sub-agent events (`Ended`
    /// carries the child's own `tokens`; empty on error, timeout or non-child output).
    fn parse_sub_agent_export(
        &self,
        _sub_agent_ref: &str,
        _parent_session_id: Option<&str>,
        _output: &HarnessCommandOutput,
    ) -> Vec<crate::inside::SubAgentStreamEvent> {
        Vec::new()
    }
}

/// The single source of harnesses. Built once from the harness classes and their definition
/// files; every list of harnesses and every lookup by id goes through it.
pub trait HarnessRegistry: Send + Sync {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>>;

    /// Every registered harness, in a stable order.
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>>;

    /// The class's identity and capabilities merged with its definition file.
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor>;

    fn descriptors(&self) -> Vec<HarnessDescriptor> {
        self.all()
            .iter()
            .filter_map(|harness| self.descriptor(&harness.harness_id()))
            .collect()
    }

    /// The user saved `price` for `model` in this harness's file: every descriptor read from
    /// now on carries it. The default does nothing (a registry that is never written to).
    fn set_model_price(&self, _id: &HarnessId, _model: &str, _price: crate::ModelPrice) {}

    /// Replaces the live CLI-discovered model lists across all harnesses after a startup warm-up
    /// or `POST /api/harnesses/refresh`. Subsequent [`Self::descriptor`] reads serve these live
    /// models while preserving saved prices and metadata by model id.
    fn set_discovered_models(&self, _discovered: BTreeMap<HarnessId, crate::DiscoveredModels>) {}

    /// `estimate_defaults` of this harness's definition file: where estimates start before the
    /// workspace has history. `None` when the file has none. Not part of the descriptor: only
    /// the daemon's estimator reads it.
    fn estimate_defaults(
        &self,
        _id: &HarnessId,
    ) -> Option<crate::catalog::HarnessEstimateDefaults> {
        None
    }

    /// `login_env_names`, `billing_env_vars` and `isolation_limits` of this harness's
    /// definition file (`HarnessDefinitionFile::env_facts`). `None` when the file declares
    /// none. Not part of the descriptor: the daemon's environment filter and routes read it.
    fn env_facts(&self, _id: &HarnessId) -> Option<crate::environment::HarnessEnvFacts> {
        None
    }

    /// `sub_agent_token_accounting` of this harness's definition file: how the CLI's total for
    /// a run stands to its sub-agents' tokens. `NotReported` when the file does not say. Data
    /// of the file, so no caller asks which harness it is.
    fn sub_agent_token_accounting(&self, _id: &HarnessId) -> crate::SubAgentTokenAccounting {
        crate::SubAgentTokenAccounting::NotReported
    }

    /// The registered prompt tokenizer whose id a model's definition names
    /// (`HarnessModelDef::tokenizer`). `None` by default: that prompt's tokens are estimated.
    fn prompt_tokenizer(&self, _tokenizer: &str) -> Option<Arc<dyn crate::PromptTokenizer>> {
        None
    }
}

/// One part of the app the emergency stop must halt (sessions, runs, triggers, and whatever
/// comes later). Each part registers its own hook, so the stop names none of them.
#[async_trait]
pub trait EmergencyStopHook: Send + Sync {
    /// The name the report gives this part when it has not finished by the deadline.
    fn name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }

    /// Ends everything this part has running and holds back what would start more, answering
    /// before `deadline` with what it ended.
    async fn stop_within(&self, deadline: Instant) -> ContractResult<EmergencyStopCounts>;
}

/// Pure-code flow engine interface separating flow compilation/execution functionality
/// (concrete engine classes and pure methods) from declarative `FlowConfigFile` definitions.
pub trait FlowEngineBackend: Send + Sync {
    fn class_name(&self) -> &'static str;

    fn ensure_start_and_end_nodes(&self, graph: &mut FlowGraph);

    fn extract_config_file(
        &self,
        graph: &FlowGraph,
        is_template: bool,
    ) -> ContractResult<FlowConfigFile>;

    fn compile_config_to_graph(&self, config: &FlowConfigFile) -> ContractResult<FlowGraph>;
}

/// Reads the text of a context file from its bytes (FTR-FILES). No I/O beyond the bytes given.
pub trait ContextTextExtractor: Send + Sync {
    /// # Errors
    /// [`ContractError::InvalidInput`] when the bytes hold no text of that type.
    fn extract(&self, file_type: ContextFileType, bytes: &[u8]) -> ContractResult<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DelegatingDriver;

    #[async_trait]
    impl WorktreeDriver for DelegatingDriver {
        async fn acquire(
            &self,
            _run_id: &RunId,
            _node_id: &NodeId,
            _base: &GitSnapshot,
            dest: &Path,
            _exclusive_handoff: bool,
        ) -> ContractResult<PathBuf> {
            Ok(dest.to_path_buf())
        }

        async fn checkpoint(
            &self,
            _worktree: &Path,
            _hidden_ref: &str,
        ) -> ContractResult<GitSnapshot> {
            Err(ContractError::Other("unused".to_owned()))
        }

        async fn rollback(&self, _worktree: &Path, _hidden_ref: &str) -> ContractResult<()> {
            Ok(())
        }

        async fn release(&self, _run_id: &RunId, _node_id: &NodeId) -> ContractResult<()> {
            Ok(())
        }

        async fn prune_expired_leases(&self) -> ContractResult<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn worktree_options_default_and_trait_delegation() -> ContractResult<()> {
        let opts = WorktreeOptions::default();
        assert!(!opts.hooks_enabled);
        assert!(!opts.allow_submodule_commits);
        assert!(opts.ignored_files_to_copy.is_empty());
        assert_eq!(opts.target_branch, None);

        let driver = DelegatingDriver;
        let base = GitSnapshot {
            repo_root: PathBuf::from("/tmp/repo"),
            commit_sha: "abc123".to_owned(),
            hidden_ref: "refs/heads/main".to_owned(),
            diff_asset: None,
            folder_heads: None,
        };
        let dest = Path::new("/tmp/wt");
        let got = driver
            .acquire_worktree_with_options(
                &RunId::from("run_1"),
                &NodeId::from("node_1"),
                &base,
                dest,
                false,
                &opts,
            )
            .await?;
        assert_eq!(got, dest);

        let hook_err = NodeExecutionFailure::Contract(ContractError::GitHookRejected {
            hook: "pre-commit".to_owned(),
            output: "lint failed".to_owned(),
        });
        assert!(matches!(
            hook_err,
            NodeExecutionFailure::Contract(ContractError::GitHookRejected { .. })
        ));
        let sign_err = NodeExecutionFailure::Contract(ContractError::GitSigningBlocked {
            reason: "pinentry unavailable".to_owned(),
        });
        assert!(matches!(
            sign_err,
            NodeExecutionFailure::Contract(ContractError::GitSigningBlocked { .. })
        ));
        Ok(())
    }

    /// Keeps nothing: answers a handle for whatever file reaches `put_file`.
    struct NamingStore;

    #[async_trait]
    impl AssetStore for NamingStore {
        async fn put_file(
            &self,
            path: &Path,
            kind: AssetKind,
            mime: &str,
            producer: &NodeId,
        ) -> ContractResult<AssetHandle> {
            Ok(AssetHandle {
                hash: Blake3Hash::from("0".repeat(64)),
                kind,
                mime: mime.to_owned(),
                size_bytes: tokio::fs::metadata(path).await?.len(),
                filename: path.display().to_string(),
                producer_node: producer.clone(),
            })
        }

        async fn put_bytes(
            &self,
            _bytes: &[u8],
            _filename: &str,
            _kind: AssetKind,
            _mime: &str,
            _producer: &NodeId,
        ) -> ContractResult<AssetHandle> {
            Err(ContractError::Other("unused".to_owned()))
        }

        async fn open_read(&self, _hash: &Blake3Hash) -> ContractResult<tokio::fs::File> {
            Err(ContractError::Other("unused".to_owned()))
        }

        fn blob_path(&self, _hash: &Blake3Hash) -> ContractResult<PathBuf> {
            Err(ContractError::Other("unused".to_owned()))
        }

        async fn materialize(&self, _hash: &Blake3Hash, _dest: &Path) -> ContractResult<()> {
            Err(ContractError::Other("unused".to_owned()))
        }
    }

    #[tokio::test]
    async fn a_bounded_put_refuses_a_link_a_folder_and_a_file_above_the_limit() -> ContractResult<()>
    {
        let dir = std::env::temp_dir().join(format!(
            "flow-contracts-put-bounded-{}",
            uuid::Uuid::new_v4().simple()
        ));
        tokio::fs::create_dir_all(dir.join("folder")).await?;
        let file = dir.join("hero.png");
        tokio::fs::write(&file, [7_u8; 10]).await?;
        #[cfg_attr(not(unix), allow(unused_mut))] // the symlink case below is Unix only
        let mut cases = vec![
            (file.clone(), 10, true),
            (file.clone(), 9, false),
            (dir.join("folder"), 10, false),
            (dir.join("gone.png"), 10, false),
        ];
        #[cfg(unix)]
        {
            let link = dir.join("link.png");
            std::os::unix::fs::symlink(&file, &link)?;
            cases.push((link, 10, false));
        }
        let node = NodeId::from("artist");
        for (path, max_bytes, kept) in &cases {
            let put = NamingStore
                .put_file_bounded(path, *max_bytes, AssetKind::Image, "image/png", &node)
                .await;
            assert_eq!(put.is_ok(), *kept, "{} at {max_bytes}", path.display());
        }
        tokio::fs::remove_dir_all(&dir).await?;
        Ok(())
    }

    struct CountingHook(EmergencyStopCounts);

    #[async_trait]
    impl EmergencyStopHook for CountingHook {
        async fn stop_within(&self, deadline: Instant) -> ContractResult<EmergencyStopCounts> {
            if Instant::now() > deadline {
                return Err(ContractError::Other("deadline passed".to_owned()));
            }
            Ok(self.0.clone())
        }
    }

    #[tokio::test]
    async fn emergency_stop_hooks_answer_their_counts_before_the_deadline() -> ContractResult<()> {
        let sessions = EmergencyStopCounts {
            stopped_session_ids: vec![SessionId::from("ses_1")],
            cut_run_count: 2,
            triggers_suspended: 0,
        };
        let triggers = EmergencyStopCounts {
            triggers_suspended: 3,
            ..EmergencyStopCounts::default()
        };
        let hooks: Vec<Box<dyn EmergencyStopHook>> = vec![
            Box::new(CountingHook(sessions.clone())),
            Box::new(CountingHook(triggers.clone())),
        ];
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut answers = Vec::new();
        for hook in &hooks {
            answers.push(hook.stop_within(deadline).await?);
        }
        assert_eq!(answers, vec![sessions, triggers]);
        Ok(())
    }

    struct UnlimitedPool;

    #[async_trait]
    impl ExecutionPermitPool for UnlimitedPool {
        async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit> {
            Ok(match req.bypass {
                Some(reason) => ExecutionPermit::bypassed(req.lane, reason),
                None => ExecutionPermit::granted(req.lane, Duration::from_millis(5), ()),
            })
        }
    }

    #[tokio::test]
    async fn permit_pool_acquire_carries_lane_and_bypass_reason() -> ContractResult<()> {
        let pool: Arc<dyn ExecutionPermitPool> = Arc::new(UnlimitedPool);
        let cases = [
            (ExecutionLane::Normal, None, 5),
            (ExecutionLane::Judge, None, 5),
            (
                ExecutionLane::Normal,
                Some(PermitBypassReason::Consultation),
                0,
            ),
        ];
        for (lane, bypass, waited_ms) in cases {
            let permit = pool
                .acquire(ExecutionPermitRequest {
                    run_id: RunId::from("run_1"),
                    node_id: NodeId::from("node_1"),
                    session_id: None,
                    top_session_id: None,
                    harness_id: HarnessId::new("any-cli"),
                    local_model: false,
                    lane,
                    bypass,
                    exclusive_items: Vec::new(),
                })
                .await?;
            assert_eq!(permit.lane(), lane);
            assert_eq!(permit.bypass(), bypass);
            assert_eq!(permit.waited(), Duration::from_millis(waited_ms));
        }
        Ok(())
    }

    /// A delivery driver of the old kind: it knows nothing of child sessions.
    struct OldDeliveryDriver;

    fn not_here<T>() -> ContractResult<T> {
        Err(ContractError::Other("not here".to_owned()))
    }

    #[async_trait]
    impl DeliveryDriver for OldDeliveryDriver {
        async fn identity(&self, _: &Path) -> ContractResult<Option<GitIdentityReading>> {
            not_here()
        }
        async fn global_identity(&self) -> ContractResult<Option<GitIdentityReading>> {
            not_here()
        }
        async fn ensure_session_branch(
            &self,
            _: &Path,
            _: &SessionId,
            _: &str,
            _: Option<&str>,
        ) -> ContractResult<SessionBranch> {
            not_here()
        }
        async fn card_worktree(
            &self,
            _: &Path,
            _: &SessionBranch,
            _: &str,
            _: &Path,
            _: bool,
        ) -> ContractResult<CardWorktree> {
            not_here()
        }
        async fn remove_card_worktree(&self, _: &Path, _: &CardWorktree) -> ContractResult<()> {
            not_here()
        }
        async fn diff(&self, _: &Path, _: &str, _: &str) -> ContractResult<DiffSummary> {
            not_here()
        }
        async fn merge_card(&self, _: &MergeCardRequest) -> ContractResult<MergeOutcome> {
            not_here()
        }
        async fn deliver(&self, _: &DeliverRequest) -> ContractResult<DeliveryOutcome> {
            not_here()
        }
        async fn bring_target_in(
            &self,
            _: &Path,
            _: &SessionBranch,
            _: &str,
        ) -> ContractResult<MergeOutcome> {
            not_here()
        }
        async fn tidy_branches(
            &self,
            _: &Path,
            _: &str,
            _: &[String],
        ) -> ContractResult<Vec<String>> {
            not_here()
        }
        async fn preview_take_back(&self, _: &TakeBackRequest) -> ContractResult<TakeBackPreview> {
            not_here()
        }
        async fn take_back(&self, _: &TakeBackRequest) -> ContractResult<TakeBackOutcome> {
            not_here()
        }
    }

    #[tokio::test]
    async fn a_driver_that_cannot_branch_at_a_commit_says_so() {
        let driver: &dyn DeliveryDriver = &OldDeliveryDriver;
        let made = driver
            .ensure_session_branch_at(Path::new("/repo"), &SessionId::from("ses_c"), "ab12", None)
            .await;
        assert!(
            matches!(&made, Err(ContractError::Other(m)) if m.contains("at a commit")),
            "{made:?}"
        );
    }
}

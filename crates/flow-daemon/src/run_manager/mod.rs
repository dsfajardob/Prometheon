//! Run lifecycle manager, event coalescing sink, launch validation, library/plugin injection,
//! and coordinator execution orchestration.

mod events;
mod launch;
mod library_injection;
mod lifecycle;
mod validation;

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentProfile, AttemptEnd, ContractError, ContractResult, FieldValidationError,
    FlowConfigFile, FlowGraph, HarnessAdapter, HarnessId, HarnessRegistry, NodeId, RunId,
    SessionId, StoredEvent, ValidationError, WorktreeDriver, session_runtime::NodeContinuationMode,
};
use flow_engine::{branch_gate::QueueWaits, coordinator::RunCheckpoint};
use flow_git_cas::{GitDeliveryDriver, IdentityEnv};
use tokio::sync::{RwLock, Semaphore, broadcast, watch};
use tokio_util::sync::CancellationToken;

use crate::{
    InvocationRunner,
    agent_executor::SessionRunContext,
    concurrency_pool::GlobalConcurrencyPool,
    db::{DaemonDb, WorkspaceDb},
    error::{DaemonError, Spec002ApiError},
    event_store::WorkspaceEventStore,
    projects_db::ProjectsDbError,
    routes::HarnessDetectionCache,
    workspace_stores::{WorkspaceStores, workspace_open_error},
};

pub use events::{
    DaemonEventSink, LogCoalesceBuffer, is_terminal_run_event, is_terminal_run_status,
    is_terminal_stored_run_event,
};
pub(crate) use library_injection::{project_agent_plugins, read_project_agent_changes};

pub(super) const CANCEL_WAIT_TIMEOUT_MS: u64 = 1_900;

/// Active run handle tracked by [`RunManager`].
pub struct ActiveRunHandle {
    pub cancel: CancellationToken,
    /// A session's pause: the run starts no new node and its running nodes finish.
    pub(super) pause_drain: CancellationToken,
    /// Stop now cut it: its unit runs again once the session resumes.
    pub(super) stop_now: Arc<AtomicBool>,
    /// The driver already read how it ended, so nothing is kept once it is removed.
    pub(super) end_read: AtomicBool,
    pub(super) session_id: Option<SessionId>,
    pub(super) done_rx: watch::Receiver<bool>,
    pub(super) active: Arc<AtomicBool>,
    pub(super) workspace_root: PathBuf,
    pub(super) workspace_db: WorkspaceDb,
    pub(super) worktree_driver: Arc<dyn WorktreeDriver>,
    /// The CLI and agent of each of its agent nodes (FTR-METER).
    pub(super) clis: Vec<(HarnessId, AgentId)>,
}

impl ActiveRunHandle {
    /// Stop now cut it, or a pause drained it without another cancel.
    pub(super) fn attempt_end(&self) -> Option<AttemptEnd> {
        if self.stop_now.load(Ordering::SeqCst) {
            Some(AttemptEnd::StopNow)
        } else if self.cancel.is_cancelled() {
            None
        } else {
            self.pause_drain
                .is_cancelled()
                .then_some(AttemptEnd::Drained)
        }
    }
}

/// Subscription returned to WebSocket handlers connecting to a run's durable event stream.
pub struct RunSubscription {
    pub event_store: Arc<WorkspaceEventStore>,
    pub broadcast_rx: broadcast::Receiver<StoredEvent>,
    pub done_rx: Option<watch::Receiver<bool>>,
}

pub(super) struct DoneGuard {
    pub(super) done_tx: watch::Sender<bool>,
    pub(super) active: Arc<AtomicBool>,
}

impl Drop for DoneGuard {
    fn drop(&mut self) {
        self.active.store(false, Ordering::SeqCst);
        let _ = self.done_tx.send(true);
    }
}

/// Where a session step's run picks up ([`RunManager::start_run_picking_up`]).
pub enum PickUp {
    /// From the beginning.
    Start,
    /// From the run it replaces, which was cut, drained or stopped with the app: that run's
    /// whole checkpoint ([`crate::recovery::run_checkpoint`]). Nothing is planned.
    Cut(RunCheckpoint),
    /// After the attempt before it failed without being cut: from the recorded nodes whose
    /// answer still holds ([`RunKeying::plan_after_failure`]), else from the beginning; each
    /// node of the map continues from the files its failed try wrote (their patch replayed).
    AfterFailure(BTreeMap<NodeId, NodeContinuationMode>),
}

/// Unified input accepted by [`RunManager::start_run`] across both `POST /api/flows/{id}/runs`
/// and `POST /api/projects/{id}/flows/{flow}/runs`.
pub enum RunLaunch {
    Graph {
        flow: Box<FlowGraph>,
        workspace_root: Option<PathBuf>,
        /// Set when a session runs one of its steps; `None` for a plain flow run.
        session: Option<Box<SessionRunContext>>,
    },
    Config {
        config: Box<FlowConfigFile>,
        workspace_root: PathBuf,
        brief: String,
    },
    Trial {
        agent_id: AgentId,
        workspace_root: PathBuf,
        brief: String,
        /// Runs this profile under `agent_id` instead of the saved agent (for a plugin's trial
        /// run); the saved agent is never written.
        agent: Option<Box<AgentProfile>>,
    },
}

/// Error returned by [`RunManager::start_run`], converting into [`DaemonError`] or [`Spec002ApiError`].
#[derive(Debug)]
pub enum StartRunError {
    Daemon(DaemonError),
    Spec002(Spec002ApiError),
    WorkspaceOpen(PathBuf, DaemonError),
    Diagnostics {
        validation_errors: Vec<ValidationError>,
        fields: Vec<FieldValidationError>,
    },
}

impl From<DaemonError> for StartRunError {
    fn from(err: DaemonError) -> Self {
        Self::Daemon(err)
    }
}

impl From<ProjectsDbError> for StartRunError {
    fn from(err: ProjectsDbError) -> Self {
        Self::Daemon(DaemonError::Database(err.to_string()))
    }
}

impl From<StartRunError> for DaemonError {
    fn from(err: StartRunError) -> Self {
        match err {
            StartRunError::Daemon(d) | StartRunError::WorkspaceOpen(_, d) => d,
            StartRunError::Spec002(api) => Self::Unprocessable(api.0.detail),
            StartRunError::Diagnostics {
                validation_errors,
                fields,
            } => {
                if !validation_errors.is_empty() && fields.len() == validation_errors.len() {
                    Self::Validation(validation_errors)
                } else {
                    Self::FieldValidation(fields)
                }
            }
        }
    }
}

impl From<StartRunError> for Spec002ApiError {
    fn from(err: StartRunError) -> Self {
        match err {
            StartRunError::Spec002(api) => api,
            StartRunError::WorkspaceOpen(root, source) => workspace_open_error(&root, source),
            StartRunError::Daemon(d) => Self::from(d),
            StartRunError::Diagnostics { fields, .. } => {
                let detail = fields.first().map_or_else(
                    || "Flow validation failed".to_owned(),
                    |f| f.message.clone(),
                );
                Self::unprocessable(detail, fields)
            }
        }
    }
}

#[derive(Default)]
pub(super) struct RunRegistry {
    pub(super) handles: HashMap<RunId, ActiveRunHandle>,
    /// How the session runs that ended by stop now or a pause drain ended, until read.
    pub(super) ended: HashMap<RunId, AttemptEnd>,
}

/// Manages active flow runs, per-workspace store resolution, event replay buffers, 30 Hz
/// coalescing sinks, and cancellation.
pub struct RunManager {
    permits: Arc<GlobalConcurrencyPool>,
    daemon_db: DaemonDb,
    workspaces: Arc<WorkspaceStores>,
    invocation_runner: InvocationRunner,
    harness_registry: Arc<dyn HarnessRegistry>,
    detection_cache: HarnessDetectionCache,
    registry: Arc<RwLock<RunRegistry>>,
    /// The daemon is stopping: runs end because of it, not because their work did.
    stopping: Arc<AtomicBool>,
    /// One place per workspace that is not a Git repository: its runs share the folder.
    serial: std::sync::Mutex<HashMap<PathBuf, Arc<Semaphore>>>,
    /// The session chat replies in flight, cut by Stop now and Cancel of their session.
    coordinator_runs: crate::coordinator_runner::CoordinatorRuns,
    /// Starts the child sessions of flow steps; weak, since it holds the app's state.
    pub(crate) subflows: OnceLock<Weak<crate::subflow_driver::SubFlowDriver>>,
}

/// Lets one agent process or code node of a workspace that is not a Git repository work at a
/// time, across all of its runs; gates and holds take no place. Like a wait for a permit, a
/// stop or a pause drain takes a node out of the line before it starts (it never ran, so it is
/// not cut), and the time it waited does not count toward its loop's timeout.
pub(super) struct Serial<T: ?Sized> {
    pub(super) inner: Arc<T>,
    /// One line per shared folder, taken in one order by every run, so none waits on another
    /// holding a line it waits for.
    pub(super) lanes: Vec<Arc<Semaphore>>,
    pub(super) waits: Arc<QueueWaits>,
}

impl<T: ?Sized> Serial<T> {
    async fn turn(
        &self,
        node: &NodeId,
        cancel: &CancellationToken,
    ) -> ContractResult<Vec<tokio::sync::SemaphorePermit<'_>>> {
        let asked = std::time::Instant::now();
        let mut turns = Vec::with_capacity(self.lanes.len());
        for lane in &self.lanes {
            let turn = tokio::select! {
                biased;
                () = cancel.cancelled() => None,
                () = self.waits.drained() => None,
                turn = lane.acquire() => Some(turn),
            };
            let Some(turn) = turn else {
                self.waits.leave_line(node);
                return Err(ContractError::Cancelled);
            };
            turns.push(turn.map_err(|e| ContractError::Other(e.to_string()))?);
        }
        self.waits.record(node, asked, std::time::Instant::now());
        Ok(turns)
    }
}

#[async_trait]
impl HarnessAdapter for Serial<dyn HarnessAdapter> {
    async fn execute(
        &self,
        req: flow_contracts::HarnessRequest,
        log_tx: tokio::sync::mpsc::Sender<flow_contracts::RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<flow_contracts::HarnessOutcome> {
        let _turn = self.turn(&req.node_id, &cancel).await?;
        self.inner.execute(req, log_tx, cancel).await
    }
}

#[async_trait]
impl flow_contracts::NodeExecutor for Serial<dyn flow_contracts::NodeExecutor> {
    async fn execute(
        &self,
        req: flow_contracts::NodeExecutionRequest,
    ) -> ContractResult<flow_contracts::NodeExecutionResult> {
        let _turn = self.turn(&req.node.id, &req.cancel).await?;
        self.inner.execute(req).await
    }
}

impl RunManager {
    /// (per-workspace SQLite, CAS, and Git worktree stores).
    #[must_use]
    pub fn new(
        permits: Arc<GlobalConcurrencyPool>,
        daemon_db: DaemonDb,
        workspaces: Arc<WorkspaceStores>,
        invocation_runner: InvocationRunner,
        harness_registry: Arc<dyn HarnessRegistry>,
        detection_cache: HarnessDetectionCache,
    ) -> Self {
        Self {
            permits,
            daemon_db,
            workspaces,
            invocation_runner,
            harness_registry,
            detection_cache,
            registry: Arc::new(RwLock::new(RunRegistry::default())),
            stopping: Arc::new(AtomicBool::new(false)),
            serial: std::sync::Mutex::default(),
            coordinator_runs: crate::coordinator_runner::CoordinatorRuns::default(),
            subflows: OnceLock::new(),
        }
    }

    /// The runner every invocation goes through: a session chat reply runs on it too.
    pub(crate) const fn invocation_runner(&self) -> &InvocationRunner {
        &self.invocation_runner
    }

    /// The session chat replies in flight.
    pub const fn coordinator_runs(&self) -> &crate::coordinator_runner::CoordinatorRuns {
        &self.coordinator_runs
    }

    /// The one Git configuration of every identity read and commit of the daemon's Git drivers
    /// (delivery, worktree snapshots, code nodes): the workspaces' (`DaemonConfig::git_config_global`).
    #[must_use]
    pub fn identity_env(&self) -> IdentityEnv {
        self.workspaces.identity_env().clone()
    }

    /// The Git delivery driver: the workspaces' shared repository locks and
    /// [`Self::identity_env`]. The one place the daemon makes such a driver.
    #[must_use]
    pub fn delivery_driver(&self) -> GitDeliveryDriver {
        GitDeliveryDriver::new(self.repo_locks()).with_identity_env(self.identity_env())
    }

    /// The per-repository locks the workspaces' Git drivers share.
    #[must_use]
    pub fn repo_locks(&self) -> flow_git_cas::SharedRepoLocks {
        self.workspaces.repo_locks()
    }

    /// The app data dir (settings and definitions), when there is one.
    #[must_use]
    pub fn data_dir(&self) -> Option<&Path> {
        self.workspaces.data_dir()
    }

    /// The CLI harness classes runs bind their agents to.
    #[must_use]
    pub fn harnesses(&self) -> &dyn HarnessRegistry {
        self.harness_registry.as_ref()
    }

    /// Whether the daemon is stopping (`cancel_all_active` was called).
    #[must_use]
    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }
}

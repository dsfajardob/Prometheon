#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Axum HTTP/WS orchestration daemon and SQLite WAL persistence (Phase C1).

pub mod agent_configs;
pub mod db;
pub mod definitions;
pub mod error;
pub mod flow_configs;
pub mod folder_probe;
pub mod fs_browse;
pub mod lock;
pub mod projects_db;
pub mod projects_routes;
pub mod routes;
pub mod run_manager;
pub mod sessions_db;
pub mod sessions_routes;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use axum::Router;
use flow_contracts::{
    AssetHandle, AssetKind, AssetStore, Blake3Hash, CliProviderDetector, ContractError,
    ContractResult, HarnessAdapter, HarnessRegistry, NodeId, WorktreeDriver,
};
use flow_git_cas::GitWorktreeDriver;
use flow_harnesses::{HeadlessHarnessAdapter, HostCliProviderDetector};
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_util::sync::CancellationToken;

pub use db::{DaemonDb, PersistingAssetStore};
pub use error::{DaemonError, Spec002ApiError};
pub use folder_probe::{
    FolderInspection, atomic_write_spec_to_project, detect_git_branch, inspect_folder,
    inspect_folder_for_field, probe_existing_folder_status,
};
pub use lock::{
    DirLockError, DirectoryLock, LOCK_FILE_NAME, LOCK_OWNER_FILE_NAME, LockOwner, acquire_dir_lock,
};
pub use projects_db::ProjectsDbError;
pub use routes::{
    AppState, NormalizedOrigin, OriginDecision, OriginPolicy, ProviderCache, TAURI_APP_ORIGINS,
    build_router, evaluate_origin_request,
};
pub use run_manager::{DaemonEventSink, LogCoalesceBuffer, RunManager, RunSubscription};

/// Runtime configuration for booting `flow-daemon` (CLI, embedded Tauri, or tests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonConfig {
    pub data_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub max_concurrency: usize,
    pub static_dir: Option<PathBuf>,
    /// Additional allowed browser origins (e.g., Tauri app origins or a configured local dev server).
    pub allowed_origins: Vec<String>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from(".flow-data"),
            host: "127.0.0.1".to_owned(),
            port: 3000,
            max_concurrency: 4,
            static_dir: None,
            allowed_origins: Vec::new(),
        }
    }
}

/// Handle to a running `flow-daemon` HTTP/WS server bound to a local TCP socket.
pub struct RunningDaemon {
    addr: SocketAddr,
    state: AppState,
    router: Router,
    shutdown_token: CancellationToken,
    server_handle: JoinHandle<Result<(), std::io::Error>>,
}

impl RunningDaemon {
    /// Returns the bound local socket address (resolves ephemeral `:0` ports).
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Returns the HTTP origin URL (e.g., `http://127.0.0.1:54321`).
    #[must_use]
    pub fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Returns a cloned [`Router`] backed by this daemon's live [`AppState`].
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// Returns a reference to the live [`AppState`] (SQLite DB, directory lock, and [`RunManager`]).
    #[must_use]
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// Gracefully cancels active runs, stops the HTTP/WS listener, awaits server task exit,
    /// closes the SQLite connection pool, and releases the data-directory lock.
    pub async fn shutdown(self) {
        self.state.run_manager.cancel_all_active().await;
        self.shutdown_token.cancel();

        match self.server_handle.await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "axum server exited with I/O error during shutdown");
            }
            Err(join_err) => {
                tracing::warn!(error = %join_err, "axum server task panicked or was aborted");
            }
        }

        self.state.db.pool().close().await;
        self.state.dir_lock.release();
    }
}

/// Fail-closed [`AssetStore`] used only by the daemon's lease-maintenance [`GitWorktreeDriver`]
/// (`prune_expired_leases` and historical `release`), guaranteeing no blob is ever written outside
/// a workspace's `.prometheon/assets` folder.
struct UnboundAssetStore;

#[async_trait]
impl AssetStore for UnboundAssetStore {
    async fn put_file(
        &self,
        _path: &Path,
        _kind: AssetKind,
        _mime: &str,
        _producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        Err(ContractError::Cas(
            "no workspace asset store is bound for lease maintenance".to_owned(),
        ))
    }

    async fn put_bytes(
        &self,
        _bytes: &[u8],
        _filename: &str,
        _kind: AssetKind,
        _mime: &str,
        _producer: &NodeId,
    ) -> ContractResult<AssetHandle> {
        Err(ContractError::Cas(
            "no workspace asset store is bound for lease maintenance".to_owned(),
        ))
    }

    async fn open_read(&self, _hash: &Blake3Hash) -> ContractResult<tokio::fs::File> {
        Err(ContractError::Cas(
            "no workspace asset store is bound for lease maintenance".to_owned(),
        ))
    }

    fn blob_path(&self, _hash: &Blake3Hash) -> ContractResult<PathBuf> {
        Err(ContractError::Cas(
            "no workspace asset store is bound for lease maintenance".to_owned(),
        ))
    }

    async fn materialize(&self, _hash: &Blake3Hash, _dest_path: &Path) -> ContractResult<()> {
        Err(ContractError::Cas(
            "no workspace asset store is bound for lease maintenance".to_owned(),
        ))
    }
}

/// Initializes isolated daemon state (`data_dir`, SQLite WAL, Git worktree lease pruning),
/// seeds built-in agents and flow templates before binding the TCP listener (including
/// `127.0.0.1:0`), warms the CLI provider cache in the background, and spawns the Axum HTTP/WS
/// server using the default host-native [`HostCliProviderDetector`].
pub async fn start_daemon(config: DaemonConfig) -> Result<RunningDaemon, DaemonError> {
    let harness_registry = definitions::build_harness_registry(Some(&config.data_dir))?;
    let detector = Arc::new(HostCliProviderDetector::from_registry(Arc::clone(
        &harness_registry,
    )));
    start_daemon_inner(config, harness_registry, detector, true).await
}

/// Same as [`start_daemon`], accepting a custom [`CliProviderDetector`] implementation (e.g.,
/// deterministic fake-`PATH` detectors in automated tests) without seeding the default agent
/// roster into SQLite.
pub async fn start_daemon_with_detector(
    config: DaemonConfig,
    provider_detector: Arc<dyn CliProviderDetector>,
) -> Result<RunningDaemon, DaemonError> {
    let harness_registry = definitions::build_harness_registry(Some(&config.data_dir))?;
    start_daemon_inner(config, harness_registry, provider_detector, false).await
}

async fn start_daemon_inner(
    config: DaemonConfig,
    harness_registry: Arc<dyn HarnessRegistry>,
    provider_detector: Arc<dyn CliProviderDetector>,
    seed_default_agents: bool,
) -> Result<RunningDaemon, DaemonError> {
    tokio::fs::create_dir_all(&config.data_dir).await?;

    let lock_dir = config.data_dir.clone();
    let dir_lock = Arc::new(
        tokio::task::spawn_blocking(move || lock::acquire_dir_lock(&lock_dir))
            .await
            .map_err(|err| DaemonError::Internal(format!("directory lock task failed: {err}")))??,
    );

    let db = DaemonDb::connect(&config.data_dir).await?;
    let lease_driver: Arc<dyn WorktreeDriver> = Arc::new(GitWorktreeDriver::new(
        db.pool().clone(),
        Arc::new(UnboundAssetStore),
    ));

    lease_driver.prune_expired_leases().await?;

    agent_configs::sync_disk_agents_into_db(&db, &config.data_dir, harness_registry.as_ref())
        .await?;
    if seed_default_agents {
        agent_configs::seed_preconfigured_agents(&db, &config.data_dir, harness_registry.as_ref())
            .await?;
    }
    flow_configs::ensure_flow_templates_seeded(&config.data_dir).await?;
    flow_configs::sync_disk_flows_into_db(&db, &config.data_dir).await?;

    let harness_adapter: Arc<dyn HarnessAdapter> = Arc::new(HeadlessHarnessAdapter::with_registry(
        Arc::clone(&harness_registry),
    ));

    let run_manager = Arc::new(RunManager::new(
        config.max_concurrency,
        db.clone(),
        lease_driver,
        harness_adapter,
    ));

    let listener = TcpListener::bind((config.host.as_str(), config.port)).await?;
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        tracing::warn!(
            host = %config.host,
            addr = %addr,
            "flow-daemon is listening on a non-loopback address; an Origin check is not authentication"
        );
    }

    let shutdown_token = CancellationToken::new();
    let provider_cache =
        ProviderCache::spawn_warmup(Arc::clone(&provider_detector), shutdown_token.clone());

    let state = AppState {
        data_dir: config.data_dir.clone(),
        db,
        dir_lock,
        run_manager,
        harness_registry,
        provider_detector,
        provider_cache,
    };

    let origin_policy = OriginPolicy::new(addr, &config.allowed_origins);
    let router = build_router(state.clone(), config.static_dir.as_deref(), origin_policy);
    let server_shutdown = shutdown_token.clone();
    let serve_router = router.clone();

    let server_handle = tokio::spawn(async move {
        axum::serve(listener, serve_router)
            .with_graceful_shutdown(async move {
                server_shutdown.cancelled().await;
            })
            .await
    });

    tracing::info!(
        origin = %format!("http://{addr}"),
        data_dir = %config.data_dir.display(),
        max_concurrency = config.max_concurrency.max(1),
        "flow-daemon listening"
    );

    Ok(RunningDaemon {
        addr,
        state,
        router,
        shutdown_token,
        server_handle,
    })
}

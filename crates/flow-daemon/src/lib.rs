#![forbid(unsafe_code)]
#![warn(clippy::large_futures)]

//! Axum HTTP/WS orchestration daemon and SQLite WAL persistence (Phase C1).

pub(crate) mod agent_cards_routes;
pub mod agent_configs;
pub mod agent_executor;
pub(crate) mod appetite_overrun;
pub(crate) mod appetite_planning;
pub(crate) mod art_direction_db;
pub(crate) mod art_direction_routes;
pub(crate) mod artifacts_db;
pub(crate) mod artifacts_routes;
pub mod asset_catalog_db;
pub(crate) mod asset_catalog_routes;
pub mod asset_collector;
pub mod asset_templates;
pub mod asset_tools;
pub mod asset_tries_db;
pub(crate) mod asset_upload_routes;
pub mod attention_routes;
pub mod attention_watch;
pub mod avatar;
pub mod backup;
pub mod backup_routes;
pub mod breakpoints_routes;
pub mod builder_db;
pub(crate) mod builder_mcp;
pub(crate) mod builder_routes;
pub mod builder_runner;
pub mod bundled_themes;
pub(crate) mod candidate_swaps_db;
pub(crate) mod card_comments_routes;
pub(crate) mod card_git;
pub(crate) mod card_reviews_routes;
pub(crate) mod catalog_routes;
pub(crate) mod change_sets;
pub(crate) mod change_sets_db;
pub(crate) mod change_sets_routes;
pub mod chat_db;
pub(crate) mod chat_routes;
pub mod cli;
pub mod code_executor;
pub mod code_node_views;
pub mod code_routes;
pub mod concurrency_pool;
pub mod consultations;
pub(crate) mod consumption_db;
pub(crate) mod consumption_routes;
pub mod context_files;
pub mod conversations_db;
pub(crate) mod conversations_routes;
pub mod coordinator_runner;
pub(crate) mod coordinator_settings;
pub mod coordinator_tools;
pub(crate) mod custom_agents_routes;
pub(crate) mod dashboard_db;
pub mod dashboard_recorder;
pub(crate) mod dashboard_routes;
pub mod db;
pub mod definition_history;
pub mod definition_trash;
pub mod definition_updates;
pub mod definitions;
pub(crate) mod delivery_db;
pub(crate) mod delivery_routes;
pub(crate) mod delivery_tools;
pub mod diagnostics;
pub(crate) mod diff_routes;
pub mod disclaimer;
pub mod emergency_stop;
pub mod env_policy;
pub mod error;
pub(crate) mod estimate_routes;
pub mod event_store;
pub mod examples;
pub mod flow_configs;
pub(crate) mod flow_tree_routes;
pub mod folder_probe;
pub mod fs_browse;
pub mod gates_routes;
pub mod git_identity_cache;
pub(crate) mod git_identity_routes;
pub(crate) mod git_init_routes;
pub mod handover_assets;
pub(crate) mod handovers_db;
pub(crate) mod handovers_routes;
pub mod inside_db;
pub(crate) mod inside_fold;
pub(crate) mod inside_routes;
pub mod install;
pub(crate) mod invocation_runner;
pub(crate) mod invocations_db;
pub(crate) mod invocations_routes;
pub mod languages_routes;
pub mod library_db;
pub mod library_fetch;
pub(crate) mod library_probe;
pub(crate) mod library_routes;
pub mod limit_holds;
pub(crate) mod limits_routes;
pub mod live_progress;
pub mod lock;
pub(crate) mod mcp_routes;
pub(crate) mod media_routes;
pub(crate) mod node_review_gates;
pub mod old_text_scrub;
pub mod orphan_reaper;
pub(crate) mod output_probe;
pub mod overrides_db;
pub(crate) mod overrides_routes;
pub(crate) mod pack_store;
pub mod picture_requests_db;
pub(crate) mod picture_requests_routes;
pub mod plans_db;
pub(crate) mod plans_routes;
pub mod platform_routes;
pub mod plugin_check;
pub mod plugin_context;
pub(crate) mod plugin_definitions;
pub(crate) mod plugin_host_api;
pub(crate) mod plugin_host_db;
pub(crate) mod plugin_host_routes;
pub(crate) mod plugin_proposals;
pub mod plugin_run_batches;
pub(crate) mod plugins_routes;
pub(crate) mod preferences_routes;
pub mod preview_manager;
pub(crate) mod preview_routes;
pub(crate) mod pricing_db;
pub(crate) mod process_command_routes;
pub(crate) mod processes_db;
pub(crate) mod project_records;
pub(crate) mod projects_db;
pub(crate) mod projects_routes;
pub(crate) mod prompt_parts_db;
pub mod questions_db;
pub(crate) mod questions_routes;
pub mod recovery;
pub(crate) mod replay_db;
pub mod retention;
pub mod retention_gc;
pub mod round_compaction;
pub mod round_outputs;
pub(crate) mod rounds_db;
pub mod routes;
pub mod run_art;
pub mod run_manager;
pub mod run_media;
pub(crate) mod scene_routes;
pub(crate) mod search_db;
pub(crate) mod search_routes;
pub mod secret_scan;
pub mod security;
pub mod session_driver;
pub mod session_estimates;
pub(crate) mod session_export;
pub(crate) mod session_pipeline_routes;
pub mod session_storage;
pub(crate) mod session_summary_routes;
pub(crate) mod session_ws_routes;
pub mod sessions_db;
pub mod sessions_routes;
pub mod settings;
pub(crate) mod settings_portable;
pub(crate) mod settings_routes;
pub(crate) mod step_comments_routes;
pub mod storage_compat;
pub(crate) mod stored_files;
pub(crate) mod subflow_driver;
pub(crate) mod subflow_routes;
pub(crate) mod test_results_db;
pub(crate) mod themes_routes;
pub(crate) mod timeline_routes;
pub mod tool_service;
pub mod trial_runs;
pub mod triggers_routes;
pub mod triggers_service;
pub mod usage_db;
pub mod usage_kept;
pub(crate) mod usage_routes;
pub mod workspace_stores;
pub(crate) mod ws_routes;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use axum::Router;
use flow_contracts::{
    CliProviderDetector, HarnessAdapter, HarnessRegistry, PlatformServices, ProcessWatchPolicy,
    traits::ProcessRegistrySink,
};
use flow_harnesses::{HeadlessHarnessAdapter, HostCliProviderDetector, native_platform_services};
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_util::sync::CancellationToken;

pub use builder_mcp::{
    BuilderRunTicket, BuilderTicketError, BuilderTokenStore, DEFAULT_MAX_TOOL_ROUNDS,
    DEFAULT_TICKET_TTL,
};
pub use code_executor::CodeExecutor;
pub use consultations::{ConsultScope, ConsultationService, ScopeGuard};
pub use db::{DaemonDb, PersistingAssetStore, WorkspaceDb};
pub use error::{DaemonError, Spec002ApiError};
pub use event_store::WorkspaceEventStore;
pub use folder_probe::{
    FolderInspection, atomic_write_spec_to_project, detect_git_branch, inspect_folder,
    inspect_folder_for_field, probe_existing_folder_status,
};
pub use inside_fold::DaemonProcessWatchPolicy;
pub use invocation_runner::{InvocationRequest, InvocationRunner};
pub use lock::{
    DirLockError, DirectoryLock, LOCK_FILE_NAME, LOCK_OWNER_FILE_NAME, LockOrigin, LockOwner,
    StateDbLock, StateDbOwner, acquire_dir_lock, acquire_state_db_lock, format_state_db_locked,
};
pub use orphan_reaper::{
    ORPHAN_REAP_INTERVAL, OrphanReaper, OrphanSweepReport, WorkspaceProcessRegistry,
};
pub use preview_manager::{
    HostPreviewOpener, PreviewManager, PreviewOpener, RecordingPreviewOpener,
};
pub use projects_db::ProjectsDbError;
pub use routes::{
    AppState, HarnessDetectionCache, NormalizedOrigin, OriginDecision, OriginPolicy,
    TAURI_APP_ORIGINS, build_router, evaluate_origin_request,
};
pub use run_art::{RunArt, materialize_run_art, remove_run_art};
pub use run_manager::{DaemonEventSink, LogCoalesceBuffer, RunManager, RunSubscription};
pub use run_media::{RunMedia, materialize_run_media, remove_run_media};
pub use themes_routes::{ActiveThemeIcon, ThemeIconWatch, resolve_active_theme_icon};
pub use tool_service::{AgentToolService, ToolCallLogEntry, ToolContext};
pub use workspace_stores::{WorkspaceLookup, WorkspaceStore, WorkspaceStores};

/// Runtime configuration for booting `flow-daemon` (CLI, embedded Tauri, or tests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonConfig {
    pub data_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub static_dir: Option<PathBuf>,
    /// Additional allowed browser origins (e.g., Tauri app origins or a configured local dev server).
    pub allowed_origins: Vec<String>,
    /// When set, every Git identity read and every commit of the daemon's Git drivers uses this file
    /// as the global Git config, its folder as `HOME` and no system config: tests point it at a
    /// sandbox, never the user's identity.
    pub git_config_global: Option<PathBuf>,
    /// Where a plugin's Git repository is cloned for a preview, install, update or roll back;
    /// each clone is removed when the call returns.
    pub plugin_clone_dir: PathBuf,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from(".flow-data"),
            host: "127.0.0.1".to_owned(),
            port: cli::DEFAULT_PORT,
            static_dir: None,
            allowed_origins: Vec::new(),
            git_config_global: None,
            plugin_clone_dir: std::env::temp_dir(),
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
    trigger_ticks: JoinHandle<()>,
    trigger_stop: CancellationToken,
    /// The start-up pass over card branches ([`card_git::spawn_boot_refresh`]) and its stop.
    card_git_boot: JoinHandle<()>,
    card_git_stop: CancellationToken,
    /// The start-up pass that upgrades older workspace stores
    /// ([`WorkspaceStores::upgrade_at_boot`]), its stop, and the token it cancels when done.
    store_upgrade_boot: JoinHandle<()>,
    store_upgrade_stop: CancellationToken,
    store_upgrade_done: CancellationToken,
    /// Periodic 60-second workspace orphan reaper task and its cancellation token.
    orphan_reaper_task: JoinHandle<()>,
    orphan_reaper_stop: CancellationToken,
    /// Opt-in daily workspace backup scheduler task and its cancellation token.
    daily_backup_task: JoinHandle<()>,
    daily_backup_stop: CancellationToken,
    preview_reaper_task: JoinHandle<()>,
    preview_reaper_stop: CancellationToken,
    /// The watch over "Needs you" ([`attention_watch::spawn`]); it stops with the server.
    attention_task: JoinHandle<()>,
    /// Wakes parked sessions when a plan-limit hold clears; stopped on `shutdown_token`.
    limit_cleared_task: JoinHandle<()>,
    /// Starts the child sessions of flow steps; the run manager holds it only weakly.
    _subflows: Arc<subflow_driver::SubFlowDriver>,
    db_lock: StateDbLock,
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

    /// Resolves once `POST /api/daemon/stop` (`prometheon stop`) asked this daemon to stop.
    /// Calling it says an owner takes the request; until then the route answers 409.
    pub fn stop_requested(&self) -> impl Future<Output = ()> + Send + '_ {
        self.state
            .install
            .stop_listened
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.state.install.stop_requested.cancelled()
    }

    /// The same wait as [`Self::stop_requested`], owned: the desktop app holds it while the daemon
    /// itself moves into the app's state.
    pub fn stop_requested_owned(&self) -> impl Future<Output = ()> + Send + 'static {
        self.state
            .install
            .stop_listened
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.state.install.stop_requested.clone().cancelled_owned()
    }

    /// Waits until the start-up pass that upgrades older workspace stores is over.
    pub async fn boot_upgrades_done(&self) {
        self.store_upgrade_done.cancelled().await;
    }

    /// Returns a reference to the live [`AppState`] (SQLite DB, directory lock, and [`RunManager`]).
    #[must_use]
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// Subscribes to live updates of the effective theme's application icon.
    #[must_use]
    pub fn watch_theme_icon(&self) -> tokio::sync::watch::Receiver<ActiveThemeIcon> {
        self.state.theme_icon.subscribe()
    }

    /// Gracefully cuts active runs (each kept as a server-stopped cut run, its uncommitted
    /// changes saved to the workspace CAS) and the chat replies in flight, pauses the sessions it stopped for the restart and
    /// lists them on the recovery banner, stops the HTTP/WS listener, awaits server task exit,
    /// closes the SQLite connection pool, and releases the data-directory lock.
    pub async fn shutdown(self) {
        // Block new runs, session drivers, and loose CLIs first so nothing new starts while
        // the server and background subsystems wind down.
        let _stop_launches = self.state.emergency_stop.block_launches();
        self.shutdown_token.cancel();

        // The pass over older stores ends after the workspace it is upgrading.
        self.store_upgrade_stop.cancel();
        if let Err(err) = self.store_upgrade_boot.await {
            tracing::warn!(error = %err, "the start-up store upgrade panicked or was aborted");
        }
        // The start-up pass over card branches stops with the git it runs.
        self.card_git_stop.cancel();
        if let Err(err) = self.card_git_boot.await {
            tracing::warn!(error = %err, "card branch pass panicked or was aborted");
        }
        // Triggers first, so no session starts while the others are being stopped.
        self.trigger_stop.cancel();
        if let Err(err) = self.trigger_ticks.await {
            tracing::warn!(error = %err, "trigger ticks panicked or were aborted");
        }
        self.orphan_reaper_stop.cancel();
        if let Err(err) = self.orphan_reaper_task.await {
            tracing::warn!(error = %err, "orphan reaper task panicked or was aborted");
        }
        self.daily_backup_stop.cancel();
        if let Err(err) = self.daily_backup_task.await {
            tracing::warn!(error = %err, "daily backup scheduler task panicked or was aborted");
        }
        self.preview_reaper_stop.cancel();
        let _ = self.preview_reaper_task.await;
        if let Err(err) = self.limit_cleared_task.await {
            tracing::warn!(error = %err, "limit-cleared wake task panicked or was aborted");
        }

        // Prevent new session drivers or timers before cancelling in-flight work.
        self.state.session_drivers.begin_shutdown();
        self.state.previews.stop_all().await;
        // A plugin's running batch ends `app_stopped` before its run is cut.
        plugin_run_batches::shutdown(&self.state.plugin_host).await;
        // Cancel loose CLIs (Builder turns, limit probes, code test-runs) cleanly before
        // aborting any lingering limit-hold probe tasks.
        let loose_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let _ = self
            .state
            .emergency_stop
            .loose_clis()
            .stop_all(loose_deadline)
            .await;
        self.state.limit_holds.shutdown();
        self.state.run_manager.cancel_all_active().await;
        self.state.session_drivers.shutdown().await;
        // The chat replies in flight are cut and awaited, notes stored, before the stores close.
        self.state.run_manager.coordinator_runs().shutdown().await;
        recovery::pause_sessions_for_shutdown(&self.state.workspaces).await;

        match self.server_handle.await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "axum server exited with I/O error during shutdown");
            }
            Err(join_err) => {
                tracing::warn!(error = %join_err, "axum server task panicked or was aborted");
            }
        }
        if let Err(err) = self.attention_task.await {
            tracing::warn!(error = %err, "the Needs you watch panicked or was aborted");
        }

        self.state.workspaces.close_all().await;
        self.state.db.pool().close().await;
        self.state.platform().wait_app_icon_sync_idle().await;
        bundled_themes::clear_refused_bundled(&self.state.data_dir);
        self.db_lock.guard.release();
        self.state.dir_lock.release();
    }
}

/// Initializes isolated daemon state (`data_dir`, SQLite WAL, definition sync),
/// seeds built-in agents and flow templates before binding the TCP listener (including
/// `127.0.0.1:0`), warms the CLI provider cache in the background, and spawns the Axum HTTP/WS
/// server using the default host-native [`HostCliProviderDetector`].
pub async fn start_daemon(config: DaemonConfig) -> Result<RunningDaemon, DaemonError> {
    start_daemon_as(config, LockOrigin::Daemon).await
}

/// Same as [`start_daemon`], recording `origin` (the standalone daemon or the desktop app) as the
/// holder of the data folder's `state.db` lock.
pub async fn start_daemon_as(
    config: DaemonConfig,
    origin: LockOrigin,
) -> Result<RunningDaemon, DaemonError> {
    start_platform_daemon(config, native_platform_services(), origin, None).await
}

/// Same as [`start_daemon_as`], installing bundled theme packs found in `bundled_themes_dir`
/// (falling back to `FLOW_BUNDLED_THEMES_DIR` or `bundled-themes/` next to the binary when
/// `None`).
pub async fn start_daemon_as_with_bundled_themes(
    config: DaemonConfig,
    origin: LockOrigin,
    bundled_themes_dir: Option<PathBuf>,
) -> Result<RunningDaemon, DaemonError> {
    start_platform_daemon(
        config,
        native_platform_services(),
        origin,
        bundled_themes_dir,
    )
    .await
}

/// Same as [`start_daemon`] over `platform` in place of this computer's own services: every
/// CLI, folder probe, keep-awake guard, notification and opener goes through it.
pub async fn start_daemon_with_platform(
    config: DaemonConfig,
    platform: Arc<dyn PlatformServices>,
) -> Result<RunningDaemon, DaemonError> {
    start_platform_daemon(config, platform, LockOrigin::Daemon, None).await
}

async fn start_platform_daemon(
    config: DaemonConfig,
    platform: Arc<dyn PlatformServices>,
    origin: LockOrigin,
    bundled_themes_dir: Option<PathBuf>,
) -> Result<RunningDaemon, DaemonError> {
    let harness_registry = definitions::build_harness_registry(Some(&config.data_dir));
    let detector = HostCliProviderDetector::from_registry(Arc::clone(&harness_registry))
        .with_platform(Arc::clone(&platform));
    let start = (
        harness_registry,
        Arc::new(detector) as Arc<dyn CliProviderDetector>,
    );
    start_daemon_inner(
        config,
        start,
        origin,
        None,
        platform,
        bundled_themes_dir,
        Some(std::time::Duration::from_secs(300)),
    )
    .await
}

/// Same as [`start_daemon_with_detector`] over `platform`: for tests with a fake of both.
pub async fn start_daemon_with_detector_and_platform(
    config: DaemonConfig,
    provider_detector: Arc<dyn CliProviderDetector>,
    platform: Arc<dyn PlatformServices>,
) -> Result<RunningDaemon, DaemonError> {
    let harness_registry = definitions::build_harness_registry(Some(&config.data_dir));
    let start = (harness_registry, provider_detector);
    start_daemon_inner(
        config,
        start,
        LockOrigin::Daemon,
        None,
        platform,
        None,
        None,
    )
    .await
}

/// Same as [`start_daemon`] with a detector that searches no folder, so no CLI on this computer
/// is found or started: for tests of the shell around the daemon.
pub async fn start_daemon_without_clis(config: DaemonConfig) -> Result<RunningDaemon, DaemonError> {
    let none =
        HostCliProviderDetector::with_options(Some(Vec::new()), std::time::Duration::from_secs(1));
    start_daemon_with_detector(config, Arc::new(none)).await
}

/// Same as [`start_daemon_without_clis`], pointing boot-time bundled theme installation at
/// `bundled_themes_dir`.
pub async fn start_daemon_without_clis_with_bundled_themes(
    config: DaemonConfig,
    bundled_themes_dir: Option<PathBuf>,
) -> Result<RunningDaemon, DaemonError> {
    let none =
        HostCliProviderDetector::with_options(Some(Vec::new()), std::time::Duration::from_secs(1));
    let harness_registry = definitions::build_harness_registry(Some(&config.data_dir));
    let start = (
        harness_registry,
        Arc::new(none) as Arc<dyn CliProviderDetector>,
    );
    start_daemon_inner(
        config,
        start,
        LockOrigin::Daemon,
        None,
        test_platform(),
        bundled_themes_dir,
        None,
    )
    .await
}

/// Same as [`start_daemon`], running the identical startup definition reconciliation while
/// accepting a custom [`CliProviderDetector`] (e.g., deterministic fake-`PATH` detectors in tests),
/// over the fake platform: for tests only.
pub async fn start_daemon_with_detector(
    config: DaemonConfig,
    provider_detector: Arc<dyn CliProviderDetector>,
) -> Result<RunningDaemon, DaemonError> {
    let harness_registry = definitions::build_harness_registry(Some(&config.data_dir));
    let start = (harness_registry, provider_detector);
    start_daemon_inner(
        config,
        start,
        LockOrigin::Daemon,
        None,
        test_platform(),
        None,
        None,
    )
    .await
}

/// The platform of the test daemons: no keep-awake, notification or opener of this computer
/// is ever started by a test (a CLI's process tree is still the real one).
fn test_platform() -> Arc<dyn PlatformServices> {
    Arc::new(flow_harnesses::FakePlatformServices::new())
}

/// Same as [`start_daemon_with_detector`] with the triggers reading `clock` from their first
/// tick on: for tests only, so no release build can change the daemon's clock.
#[cfg(any(test, feature = "test-support"))]
pub async fn start_daemon_with_clock(
    config: DaemonConfig,
    provider_detector: Arc<dyn CliProviderDetector>,
    clock: Arc<dyn triggers_service::TriggerClock>,
) -> Result<RunningDaemon, DaemonError> {
    let harness_registry = definitions::build_harness_registry(Some(&config.data_dir));
    let start = (harness_registry, provider_detector);
    let platform = test_platform();
    start_daemon_inner(
        config,
        start,
        LockOrigin::Daemon,
        Some(clock),
        platform,
        None,
        None,
    )
    .await
}

async fn start_daemon_inner(
    config: DaemonConfig,
    (harness_registry, provider_detector): (Arc<dyn HarnessRegistry>, Arc<dyn CliProviderDetector>),
    origin: LockOrigin,
    trigger_clock: Option<Arc<dyn triggers_service::TriggerClock>>,
    platform: Arc<dyn PlatformServices>,
    bundled_themes_dir: Option<PathBuf>,
    quota_refresh_interval: Option<std::time::Duration>,
) -> Result<RunningDaemon, DaemonError> {
    // Refused before the data directory, the lock or any socket is touched.
    let bind_ip = security::loopback_bind_ip(&config.host)?;
    // Read before the folder is made: only a folder this start makes, one found empty, or the
    // default data folder is marked as Prometheon's.
    let mark_data_dir = install::may_mark_data_dir(&config.data_dir, platform.as_ref());
    tokio::fs::create_dir_all(&config.data_dir).await?;

    let lock_dir = config.data_dir.clone();
    let dir_lock = Arc::new(
        tokio::task::spawn_blocking(move || acquire_dir_lock(&lock_dir))
            .await
            .map_err(|err| DaemonError::Internal(format!("directory lock task failed: {err}")))??,
    );
    // The canonical state.db is locked before anything connects to, migrates or prunes it, so a
    // second data folder aliasing the same SQLite file is refused untouched.
    let db_dir = config.data_dir.clone();
    let db_lock = tokio::task::spawn_blocking(move || acquire_state_db_lock(&db_dir, origin))
        .await
        .map_err(|err| DaemonError::Internal(format!("state.db lock task failed: {err}")))??;

    // The store opens through the folder the lock was taken for, not the path passed in.
    let db = DaemonDb::connect(&db_lock.data_dir).await?;
    // What lets `prometheon uninstall --remove-data` prove the folder is Prometheon's.
    if let Err(err) = install::ensure_data_marker(&config.data_dir, mark_data_dir) {
        tracing::warn!(error = %err, "data folder marker not written");
    }

    agent_configs::seed_preconfigured_agents(&db, &config.data_dir, harness_registry.as_ref())
        .await?;
    flow_configs::ensure_flow_templates_seeded(&config.data_dir).await?;
    flow_configs::sync_disk_flows_into_db(&db, &config.data_dir).await?;
    definition_trash::sweep_expired_trash(&config.data_dir, flow_contracts::now_utc_ms()).await?;
    // A theme pack or language pack write the last run did not finish is put back before any route answers.
    themes_routes::recover_theme_packs(&config.data_dir).await;
    languages_routes::recover_language_packs(&config.data_dir).await;
    // Install bundled theme packs present in the bundled folder that are not installed and were
    // not previously removed by the user (PACK-05; D-108).
    let bundled_data_dir = db_lock.data_dir.clone();
    let refused_bundled = tokio::task::spawn_blocking(move || {
        let env_dir = std::env::var_os(bundled_themes::BUNDLED_THEMES_DIR_ENV).map(PathBuf::from);
        let exe = std::env::current_exe().ok();
        let resolved_dir = bundled_themes::resolve_bundled_themes_dir(
            bundled_themes_dir.as_deref(),
            env_dir.as_deref(),
            exe.as_deref(),
        );
        bundled_themes::install_bundled_themes(&bundled_data_dir, resolved_dir.as_deref())
    })
    .await
    .unwrap_or_default();
    bundled_themes::record_refused_bundled(&db_lock.data_dir, refused_bundled);

    // The one Git configuration of every identity read and commit of the daemon's Git drivers.
    let identity_env = config
        .git_config_global
        .clone()
        .map_or(flow_git_cas::IdentityEnv::Process, |global_config| {
            flow_git_cas::IdentityEnv::Sandbox { global_config }
        });
    // Workspaces resolve through the canonical folder the state.db lock was taken for.
    let workspaces = Arc::new(
        WorkspaceStores::with_data_dir(db_lock.data_dir.clone()).with_identity_env(identity_env),
    );
    let process_registry = Arc::new(WorkspaceProcessRegistry::new(Arc::clone(&workspaces)));
    let harness_adapter: Arc<dyn HarnessAdapter> = Arc::new(
        HeadlessHarnessAdapter::with_registry(Arc::clone(&harness_registry))
            .with_platform(Arc::clone(&platform))
            .with_process_registry(Arc::clone(&process_registry) as Arc<dyn ProcessRegistrySink>),
    );
    let process_watch_policy: Arc<dyn ProcessWatchPolicy> =
        Arc::new(DaemonProcessWatchPolicy::new(
            settings::load_live_process_watch_settings(&config.data_dir).await,
        ));
    let watched_harness_adapter: Arc<dyn HarnessAdapter> = Arc::new(
        HeadlessHarnessAdapter::with_registry(Arc::clone(&harness_registry))
            .with_platform(Arc::clone(&platform))
            .with_process_registry(Arc::clone(&process_registry) as Arc<dyn ProcessRegistrySink>)
            .with_process_watch(process_watch_policy),
    );

    let listener = TcpListener::bind((bind_ip, config.port)).await?;
    let addr = listener.local_addr()?;

    let shutdown_token = CancellationToken::new();
    let detection_cache = HarnessDetectionCache::spawn_warmup_full(
        Arc::clone(&provider_detector),
        Arc::clone(&harness_registry),
        shutdown_token.clone(),
    );

    let mut tool_service = AgentToolService::default();
    tool_service.data_dir = Some(config.data_dir.clone());
    let helper_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from));
    // Made before the probe, which registers its CLI with the emergency stop.
    let emergency_stop: Arc<emergency_stop::EmergencyStopCoordinator> = Arc::default();
    // The catalog in effect and the start warnings, read once before the first request; every
    // process started for a run is filtered with it.
    let environment = Arc::new(env_policy::StartupEnvironment::load(&config.data_dir));
    let attention: Arc<attention_watch::AttentionWatch> = Arc::default();
    let probe = limit_holds::AdapterProbe {
        harnesses: Arc::clone(&harness_registry),
        adapter: Arc::clone(&harness_adapter),
        detection: detection_cache.clone(),
        loose_clis: emergency_stop.loose_clis(),
        environment: Arc::clone(&environment),
    };
    let limit_holds =
        limit_holds::LimitHoldScheduler::new(db.clone(), Arc::clone(&workspaces), Arc::new(probe))
            .held_by(Arc::clone(&emergency_stop))
            .with_attention(Arc::clone(&attention));
    let invocation_runner = InvocationRunner {
        holds: Some(limit_holds.clone()),
        detection: Some(detection_cache.clone()),
        harnesses: Arc::clone(&harness_registry),
        adapter: watched_harness_adapter,
        tools: tool_service.clone(),
        endpoint: flow_contracts::ToolEndpoint {
            base_url: format!("http://{addr}"),
        },
        helper: helper_dir
            .unwrap_or_default()
            .join(flow_harnesses::tool_transport::HELPER_NAME),
        data_dir: Some(config.data_dir.clone()),
        environment: Arc::clone(&environment),
    };
    let concurrency = Arc::new(concurrency_pool::GlobalConcurrencyPool::new(
        concurrency_pool::load_concurrency_settings(&config.data_dir).await,
    ));
    let run_manager = Arc::new(RunManager::new(
        Arc::clone(&concurrency),
        db.clone(),
        Arc::clone(&workspaces),
        invocation_runner,
        Arc::clone(&harness_registry),
        detection_cache.clone(),
    ));
    process_registry.attach_run_manager(&run_manager);
    // Reads through the runs' delivery driver, so a reading is what its commits are made as.
    let identity_probe = git_identity_cache::GitProbe {
        driver: run_manager.delivery_driver(),
    };

    // Before any request: what a stopped daemon left running is kept as cut runs and its
    // sessions are paused, then its interrupted checkpoints are failed (no run is live yet),
    // and verified leftover processes / crashed runs / scratch dirs are reaped.
    recovery::reconcile_at_boot(&db, &workspaces).await;
    workspaces.recover_at_boot(&db).await;
    let orphan_reaper = Arc::new(OrphanReaper::new(
        db.clone(),
        Arc::clone(&workspaces),
        Arc::clone(&run_manager),
    ));
    let boot_reap = orphan_reaper.sweep_all().await;
    if boot_reap != OrphanSweepReport::default() {
        tracing::info!(?boot_reap, "startup orphan sweep completed");
    }

    // A plan limit hold that clears wakes the sessions YOLO parked on it.
    // The keep-awake and notification preferences in effect from the start; every settings
    // write updates them.
    let hub = platform_routes::PlatformHub::new(Arc::clone(&platform), Arc::clone(&attention));
    hub.apply_settings(
        &settings::read_user_settings(&config.data_dir)
            .await
            .unwrap_or_default(),
    );
    let session_drivers = session_driver::SessionDrivers::with_platform(Arc::new(hub));
    let (mut cleared, drivers) = (limit_holds.cleared(), session_drivers.clone());
    let stop = shutdown_token.clone();
    let limit_cleared_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = cleared.changed() => match changed {
                    Ok(()) => drivers.wake_parked(),
                    Err(_) => break,
                },
                () = stop.cancelled() => break,
            }
        }
    });

    let trigger_clock =
        trigger_clock.unwrap_or_else(|| Arc::new(triggers_service::SystemClock::new(db.clone())));
    let no_open =
        config.git_config_global.is_some() || std::env::var_os("FLOW_DISABLE_OS_OPEN").is_some();
    let previews = Arc::new(PreviewManager::new(if no_open {
        Arc::new(RecordingPreviewOpener::default()) as Arc<dyn PreviewOpener>
    } else {
        Arc::new(HostPreviewOpener::new(platform))
    }));
    let state = AppState {
        data_dir: config.data_dir.clone(),
        listen_addr: addr,
        db,
        workspaces,
        dir_lock,
        run_manager,
        harness_adapter,
        harness_registry,
        provider_detector,
        detection_cache,
        builder_tokens: BuilderTokenStore::new(),
        builder_streams: builder_runner::BuilderStreamHub::default(),
        tool_service,
        limit_holds,
        session_drivers,
        emergency_stop,
        concurrency,
        settings_writes: Arc::default(),
        triggers: Arc::new(triggers_service::TriggerService::new(trigger_clock)),
        // Read before the first request, so it finds the global identity.
        git_identity: git_identity_cache::GitIdentityCache::boot(Arc::new(identity_probe)).await,
        previews,
        plugin_clone_dir: config.plugin_clone_dir.clone(),
        environment,
        attention,
        chat_dispatch: Arc::default(),
        // Git is probed once here, so `GET /api/diagnostics` starts no process.
        install: Arc::new(diagnostics::InstallState::probe().await),
        plugin_host: Arc::default(),
        theme_icon: Arc::default(),
    };
    themes_routes::sync_active_theme_icon(&state).await;
    // An emergency stop's hold on triggers outlives the daemon that made it.
    state.emergency_stop.restore(&state).await;
    // After the hold is taken back, so a probe due at boot waits while triggers are held.
    state.limit_holds.reload().await;
    state.emergency_stop.register(|state| {
        Arc::new(emergency_stop::SessionsStopHook {
            state: state.clone(),
        })
    });
    state.emergency_stop.register(|state| {
        Arc::new(emergency_stop::RunsStopHook {
            state: state.clone(),
        })
    });
    state.emergency_stop.register(|state| {
        Arc::new(triggers_service::TriggersStopHook {
            state: state.clone(),
        })
    });
    state.emergency_stop.register(|state| {
        Arc::new(plugin_run_batches::PluginBatchesStopHook {
            state: state.clone(),
        })
    });
    // A plugin's batch a stopped daemon left open ends `app_stopped`; no plugin starts here.
    plugin_run_batches::end_left_open(&state).await;
    // The coordinator answers plain chat messages; an emergency stop cuts a reply's loose CLI.
    state.set_chat_dispatch_maker(Some(Arc::new(|state: &AppState| {
        let responder: Arc<dyn flow_contracts::ChatDispatchHook> =
            Arc::new(coordinator_runner::CoordinatorResponder {
                state: state.clone(),
            });
        responder
    })));

    // A session's flow steps start their child sessions through the daemon.
    let subflows = Arc::new(subflow_driver::SubFlowDriver::new(state.clone()));
    let _ = (state.run_manager.subflows).set(Arc::downgrade(&subflows));

    // Only the restart policy starts the stopped sessions again before the person does; their
    // stores open for writing before the first request reads them.
    recovery::auto_resume_at_boot(&state).await;

    let origin_policy = OriginPolicy::new(addr, &config.allowed_origins);
    let router = build_router(state.clone(), config.static_dir.as_deref(), origin_policy);
    let server_shutdown = shutdown_token.clone();
    let serve_router = router.clone();

    // `flow-daemon stop` finds this daemon at the address it records in its lock owner file,
    // before the server accepts a request.
    if let Err(err) = emergency_stop::record_origin(&config.data_dir, addr).await {
        tracing::warn!(error = %err, "daemon address not recorded for `flow-daemon stop`");
    }
    let trigger_stop = CancellationToken::new();
    let trigger_ticks = triggers_service::spawn(state.clone(), trigger_stop.clone());
    let attention_task = attention_watch::spawn(state.clone(), shutdown_token.clone());
    if let Some(interval) = quota_refresh_interval {
        let quota_state = state.clone();
        let quota_stop = shutdown_token.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Boot warm-up already seeded initial live quotas; skip the immediate first tick.
            ticker.tick().await;
            loop {
                tokio::select! {
                    () = quota_stop.cancelled() => break,
                    _ = ticker.tick() => {
                        let _guard = quota_state.detection_cache.quota_cache().lock_refresh().await;
                        let detected = quota_state.detection_cache.get().await;
                        let probed = quota_state.provider_detector.probe_quotas(&detected).await;
                        if quota_state.detection_cache.quota_cache().merge(probed) {
                            quota_state.limit_holds.plans_changed();
                        }
                    }
                }
            }
        });
    }
    let server_handle = tokio::spawn(async move {
        // The peer address lets the trigger run routes answer only this computer.
        let service = serve_router.into_make_service_with_connect_info::<SocketAddr>();
        axum::serve(listener, service)
            .with_graceful_shutdown(async move {
                server_shutdown.cancelled().await;
            })
            .await
    });

    // A store older than this Prometheon reads as unavailable until a write upgrades it, so the
    // workspaces known at start are upgraded in the background, one at a time (a GET never
    // writes). Workspaces added later upgrade at their first write. A removed project whose
    // folder is still there is upgraded too: the dashboard still sums its store.
    let mut known = state.db.list_workspaces().await.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "could not list workspaces to upgrade at start");
        Vec::new()
    });
    for entry in state
        .db
        .list_removed_workspaces()
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(error = %err, "could not list removed workspaces to upgrade at start");
            Vec::new()
        })
    {
        if tokio::fs::try_exists(&entry.root_path)
            .await
            .unwrap_or(false)
        {
            known.push(entry);
        }
    }
    let (store_upgrade_stop, store_upgrade_done) =
        (CancellationToken::new(), CancellationToken::new());
    let store_upgrade_boot = {
        let (stores, stop, done) = (
            Arc::clone(&state.workspaces),
            store_upgrade_stop.clone(),
            store_upgrade_done.clone(),
        );
        tokio::spawn(async move {
            let _done = done.drop_guard();
            stores.upgrade_at_boot(known, &stop).await;
        })
    };

    // Card branches changed while the daemon was off are stored in the background (a GET
    // only reads them); start-up never waits for Git.
    let card_git_stop = CancellationToken::new();
    let card_git_boot = card_git::spawn_boot_refresh(
        state.db.clone(),
        Arc::clone(&state.workspaces),
        state.run_manager.delivery_driver(),
        card_git_stop.clone(),
    );

    let orphan_reaper_stop = CancellationToken::new();
    let orphan_reaper_task = orphan_reaper.spawn_periodic(orphan_reaper_stop.clone());

    let daily_backup_stop = CancellationToken::new();
    let daily_backup_task =
        backup_routes::spawn_daily_backup_scheduler(state.clone(), daily_backup_stop.clone());
    let preview_reaper_stop = CancellationToken::new();
    let preview_reaper_task = state
        .previews
        .spawn_idle_reaper(preview_reaper_stop.clone());

    tracing::info!(
        origin = %format!("http://{addr}"),
        data_dir = %config.data_dir.display(),
        "flow-daemon listening"
    );

    Ok(RunningDaemon {
        addr,
        state,
        router,
        shutdown_token,
        server_handle,
        trigger_ticks,
        trigger_stop,
        card_git_boot,
        card_git_stop,
        store_upgrade_boot,
        store_upgrade_stop,
        store_upgrade_done,
        orphan_reaper_task,
        orphan_reaper_stop,
        daily_backup_task,
        daily_backup_stop,
        preview_reaper_task,
        preview_reaper_stop,
        attention_task,
        limit_cleared_task,
        _subflows: subflows,
        db_lock,
    })
}

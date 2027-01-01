//! Workspace-scoped process registry sink and startup / periodic orphan reaper (EPC-018).

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use flow_contracts::{
    AssetStore, ContractError, ContractResult, EventStore, NewEvent, OrphanSweepDecision,
    OsProcessIdentity, ProcessEndedBy, RunId, RunProcessRecord, RunStatus, SessionEvent, SessionId,
    TrackedProcessRecord, TrackedProcessState, TurnActivityItem, WorkspacePaths, WorktreeDriver,
    generate_prefixed_ulid, now_utc_ms, traits::ProcessRegistrySink,
};
use flow_engine::{classify_tracked_process, describe_process};
use flow_git_cas::{GitWorktreeDriver, list_expired_leases};
use flow_harnesses::{inspect_process_identity, is_process_alive, terminate_process_group};
use tokio::{
    task::JoinHandle,
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    db::{DaemonDb, PersistingAssetStore, WorkspaceDb},
    error::DaemonError,
    inside_db::LeftRunningProcess,
    lock::{LOCK_OWNER_FILE_NAME, LockOwner},
    run_manager::RunManager,
    workspace_stores::{
        ExclusiveClosedMode, ORPHANED_RUN_REASON, WorkspaceLookup, WorkspaceStores,
    },
};

pub const ORPHAN_REAP_INTERVAL: Duration = Duration::from_secs(60);
pub const ORPHAN_TERMINATE_GRACE_MS: u64 = 1_500;
pub const SYSTEM_CLEANUP_SESSION_ID: &str = "__system__";
/// Newly written `.writer.lock.owner` files younger than this are treated as in-flight/live even
/// if empty or partially visible, preventing false stale-lock classifications.
const OWNER_FILE_FRESH_GRACE: Duration = Duration::from_secs(1);
/// Grace window before sweeping an unreferenced `runs/<run_id>/` directory whose run row is absent
/// from SQLite so a brand-new run folder created before its DB insert is never removed.
const ORPHAN_RUN_DIR_GRACE: Duration = Duration::from_secs(60);
/// Defensive upper bound on the in-memory `process_id -> workspace_root` hint map in case callers
/// drop process futures without calling `remove`.
const MAX_TRACKED_PROCESS_CACHE: usize = 4_096;

/// Formats a human-readable activity line matching `TimelineView.tsx` for a reaped process.
#[must_use]
pub fn format_orphan_cleanup_activity(
    executable: &str,
    pid: u32,
    pgid: Option<u32>,
    reason: &str,
) -> String {
    match pgid {
        Some(g) => format!(
            "Process cleanup: terminated leftover {executable} (pid {pid}, pgid {g}) — {reason}"
        ),
        None => format!("Process cleanup: terminated leftover {executable} (pid {pid}) — {reason}"),
    }
}

#[async_trait]
impl ProcessRegistrySink for WorkspaceDb {
    async fn upsert(&self, record: TrackedProcessRecord) -> ContractResult<()> {
        self.upsert_tracked_process(&record)
            .await
            .map_err(|e| ContractError::Database(e.to_string()))
    }

    async fn remove(&self, process_id: &str) -> ContractResult<()> {
        self.delete_tracked_process(process_id)
            .await
            .map(|_| ())
            .map_err(|e| ContractError::Database(e.to_string()))
    }
}

/// Maps tracked `process_id` to `(canonical_workspace_root, optional_session_id)`.
///
/// Storing only the workspace root path (never a strong `WorkspaceDb` / `SqlitePool`) ensures that
/// even if a caller drops a process future before calling `remove`, no `SqlitePool` or
/// `Arc<WorkspaceEventStore>` is ever leaked.
type ProcessDbCache = HashMap<String, (PathBuf, Option<SessionId>)>;

/// Routes every [`flow_harnesses::HeadlessHarnessAdapter`] launch/exit event into its owning
/// workspace's `<workspace>/.prometheon/store.db` `processes` table (HC8).
#[derive(Clone)]
pub struct WorkspaceProcessRegistry {
    workspaces: Arc<WorkspaceStores>,
    run_manager: Arc<OnceLock<Weak<RunManager>>>,
    process_dbs: Arc<Mutex<ProcessDbCache>>,
}

impl WorkspaceProcessRegistry {
    #[must_use]
    pub fn new(workspaces: Arc<WorkspaceStores>) -> Self {
        Self {
            workspaces,
            run_manager: Arc::new(OnceLock::new()),
            process_dbs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn attach_run_manager(&self, run_manager: &Arc<RunManager>) {
        let _ = self.run_manager.set(Arc::downgrade(run_manager));
    }

    async fn lookup_session_id(&self, db: &WorkspaceDb, rid: &RunId) -> Option<SessionId> {
        if let Some(rm) = self.run_manager.get().and_then(Weak::upgrade)
            && let Some((_, Some(sid))) = rm.active_run_context(rid).await
        {
            return Some(sid);
        }
        db.find_session_for_run(rid).await.ok().flatten()
    }

    async fn open_writable_db_for_root(&self, root: &Path) -> Option<WorkspaceDb> {
        self.workspaces
            .open_stores_snapshot()
            .await
            .into_iter()
            .find(|s| s.is_writable() && s.paths().workspace_root == root)
            .map(|s| s.db().clone())
    }

    async fn resolve_db(
        &self,
        record: &mut TrackedProcessRecord,
    ) -> Option<(Option<PathBuf>, WorkspaceDb)> {
        let cached = crate::lock::lock_mutex(&self.process_dbs)
            .get(&record.id)
            .cloned();
        if let Some((cached_root, cached_sid)) = cached
            && let Some(cached_db) = self.open_writable_db_for_root(&cached_root).await
        {
            if record.session_id.is_none() {
                record.session_id = cached_sid;
            }
            if record.session_id.is_none()
                && let Some(rid) = record.run_id.as_ref()
            {
                record.session_id = self.lookup_session_id(&cached_db, rid).await;
            }
            return Some((Some(cached_root), cached_db));
        }
        let writable: Vec<_> = self
            .workspaces
            .open_stores_snapshot()
            .await
            .into_iter()
            .filter(|s| s.is_writable())
            .collect();
        if let (Some(rm), Some(rid)) = (
            self.run_manager.get().and_then(Weak::upgrade),
            record.run_id.as_ref(),
        ) && let Some((db, sid)) = rm.active_run_context(rid).await
        {
            if record.session_id.is_none() {
                record.session_id = sid;
            }
            if record.session_id.is_none() {
                record.session_id = db.find_session_for_run(rid).await.ok().flatten();
            }
            let root = writable
                .iter()
                .find(|s| Arc::ptr_eq(s.db().event_store(), db.event_store()))
                .map(|s| s.paths().workspace_root.clone());
            return Some((root, db));
        }
        let mut found: Option<(PathBuf, WorkspaceDb)> = None;
        if let Some(raw_wd) = record.working_dir.as_deref() {
            let wd = Path::new(raw_wd);
            let canon = tokio::fs::canonicalize(wd).await.ok();
            let hit = writable
                .iter()
                .filter(|s| {
                    let r = &s.paths().workspace_root;
                    wd.starts_with(r) || canon.as_ref().is_some_and(|c| c.starts_with(r))
                })
                .max_by_key(|s| s.paths().workspace_root.components().count());
            if let Some(store) = hit {
                found = Some((store.paths().workspace_root.clone(), store.db().clone()));
            }
        }
        if found.is_none()
            && let Some(rid) = record.run_id.as_ref()
        {
            for store in writable {
                if store.db().run_exists(rid).await.unwrap_or(false) {
                    found = Some((store.paths().workspace_root.clone(), store.db().clone()));
                    break;
                }
            }
        }
        let (root, db) = found?;
        if record.session_id.is_none()
            && let Some(rid) = record.run_id.as_ref()
        {
            record.session_id = db.find_session_for_run(rid).await.ok().flatten();
        }
        Some((Some(root), db))
    }
}

#[async_trait]
impl ProcessRegistrySink for WorkspaceProcessRegistry {
    async fn upsert(&self, mut record: TrackedProcessRecord) -> ContractResult<()> {
        if record
            .run_id
            .as_ref()
            .is_some_and(|id| id.as_str().starts_with("limit_probe_"))
        {
            record.run_id = None;
        }
        let Some((root_opt, db)) = self.resolve_db(&mut record).await else {
            return Ok(());
        };
        if let Some(root) = root_opt {
            let mut cache = crate::lock::lock_mutex(&self.process_dbs);
            if !cache.contains_key(&record.id) && cache.len() >= MAX_TRACKED_PROCESS_CACHE {
                // Evict stale entries deterministically if callers dropped futures without `remove`.
                if let Some(drop_key) = cache.keys().next().cloned() {
                    cache.remove(&drop_key);
                }
            }
            let cached_sid = record.session_id.clone().or_else(|| {
                cache
                    .get(&record.id)
                    .and_then(|(_, existing_sid)| existing_sid.clone())
            });
            cache.insert(record.id.clone(), (root, cached_sid));
        }
        db.upsert_tracked_process(&record)
            .await
            .map_err(|e| ContractError::Database(e.to_string()))
    }

    async fn remove(&self, process_id: &str) -> ContractResult<()> {
        let cached_root = crate::lock::lock_mutex(&self.process_dbs)
            .remove(process_id)
            .map(|(root, _)| root);
        if let Some(root) = cached_root {
            if let Some(db) = self.open_writable_db_for_root(&root).await {
                return db
                    .delete_tracked_process(process_id)
                    .await
                    .map(|_| ())
                    .map_err(|e| ContractError::Database(e.to_string()));
            }
            return Ok(());
        }
        for store in self.workspaces.open_stores_snapshot().await {
            if store.is_writable()
                && store
                    .db()
                    .delete_tracked_process(process_id)
                    .await
                    .unwrap_or(false)
            {
                break;
            }
        }
        Ok(())
    }
}

/// Summary counts returned by one orphan-reaper sweep pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OrphanSweepReport {
    pub terminated_orphans: usize,
    pub retired_exited: usize,
    pub retired_mismatches: usize,
    pub interrupted_runs: usize,
    pub cleaned_scratch_dirs: usize,
    pub pruned_leases: usize,
    pub cleaned_dead_locks: usize,
    /// Processes that a run left running, ended by the pass (`ended_by: orphan_cleanup`).
    pub ended_left_running: usize,
}

impl OrphanSweepReport {
    fn add(&mut self, o: Self) {
        self.terminated_orphans += o.terminated_orphans;
        self.retired_exited += o.retired_exited;
        self.retired_mismatches += o.retired_mismatches;
        self.interrupted_runs += o.interrupted_runs;
        self.cleaned_scratch_dirs += o.cleaned_scratch_dirs;
        self.pruned_leases += o.pruned_leases;
        self.cleaned_dead_locks += o.cleaned_dead_locks;
        self.ended_left_running += o.ended_left_running;
    }
}

#[derive(Clone, Copy)]
enum ActiveRunsSource<'a> {
    Live {
        workspaces: &'a WorkspaceStores,
        run_manager: &'a RunManager,
    },
    Fixed(&'a BTreeSet<RunId>),
}

impl ActiveRunsSource<'_> {
    async fn read(&self) -> BTreeSet<RunId> {
        match *self {
            Self::Live {
                workspaces,
                run_manager,
            } => {
                let mut active = run_manager.active_run_ids().await;
                active.extend(workspaces.active_run_ids());
                active
            }
            Self::Fixed(fixed) => fixed.clone(),
        }
    }
}

/// Startup and 60-second periodic orphan reaper operating strictly on workspace stores (HC8).
#[derive(Clone)]
pub struct OrphanReaper {
    daemon_db: DaemonDb,
    workspaces: Arc<WorkspaceStores>,
    run_manager: Arc<RunManager>,
    grace_ms: u64,
}

impl OrphanReaper {
    #[must_use]
    pub fn new(
        daemon_db: DaemonDb,
        workspaces: Arc<WorkspaceStores>,
        run_manager: Arc<RunManager>,
    ) -> Self {
        Self {
            daemon_db,
            workspaces,
            run_manager,
            grace_ms: ORPHAN_TERMINATE_GRACE_MS,
        }
    }

    /// Sweeps all open writable stores and known current-schema workspaces.
    pub async fn sweep_all(&self) -> OrphanSweepReport {
        let mut total = OrphanSweepReport::default();
        let active_source = ActiveRunsSource::Live {
            workspaces: &self.workspaces,
            run_manager: &self.run_manager,
        };
        let pid = std::process::id();
        let mut visited = BTreeSet::new();

        for store in self.workspaces.open_stores_snapshot().await {
            if !store.is_writable() || !visited.insert(store.paths().workspace_root.clone()) {
                continue;
            }
            match sweep_workspace_db_with_source(
                store.paths(),
                store.db(),
                store.worktree_driver().as_ref(),
                pid,
                active_source,
                self.grace_ms,
            )
            .await
            {
                Ok(r) => total.add(r),
                Err(e) => tracing::warn!(error = %e, "orphan sweep failed on open workspace"),
            }
        }

        let Ok(known) = self.daemon_db.list_workspaces().await else {
            return total;
        };
        for entry in known {
            let Ok(WorkspaceLookup::Open(ro)) = self.workspaces.lookup(&entry.root_path).await
            else {
                continue;
            };
            let paths = ro.paths().clone();
            if ro.db().newer_store().is_some() || !visited.insert(paths.workspace_root.clone()) {
                continue;
            }
            let needed = workspace_needs_sweep(&paths, ro.db(), active_source).await;
            drop(ro);
            if !needed {
                continue;
            }
            match sweep_closed_workspace(
                &paths,
                &self.workspaces,
                pid,
                active_source,
                self.grace_ms,
            )
            .await
            {
                Ok(r) => total.add(r),
                Err(e) => {
                    tracing::warn!(workspace = %paths.workspace_root.display(), error = %e, "orphan sweep failed");
                }
            }
        }
        total
    }

    /// Spawns the 60-second periodic sweep loop; cancels cleanly when `stop` is triggered.
    #[must_use]
    pub fn spawn_periodic(self: Arc<Self>, stop: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut tick = tokio::time::interval_at(
                Instant::now() + ORPHAN_REAP_INTERVAL,
                ORPHAN_REAP_INTERVAL,
            );
            tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = stop.cancelled() => break,
                    _ = tick.tick() => { let _ = self.sweep_all().await; }
                }
            }
        })
    }
}

async fn workspace_needs_sweep(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    active_source: ActiveRunsSource<'_>,
) -> bool {
    if has_dead_lock_owner(&paths.root).await
        || db
            .list_open_tracked_processes()
            .await
            .is_ok_and(|r| !r.is_empty())
        || list_expired_leases(db.pool(), now_utc_ms())
            .await
            .is_ok_and(|l| !l.is_empty())
        || has_left_running_to_end(db, active_source).await
    {
        return true;
    }
    let open_runs: Vec<String> =
        sqlx::query_scalar("SELECT id FROM runs WHERE status IN ('Queued', 'Running')")
            .fetch_all(db.pool())
            .await
            .unwrap_or_default();
    if !open_runs.is_empty() {
        let active = active_source.read().await;
        if open_runs
            .into_iter()
            .any(|id| !active.contains(&RunId::new(id)))
        {
            return true;
        }
    }
    !collect_sweepable_run_subdirs(paths, db, active_source, &HashSet::new(), "scratch")
        .await
        .is_empty()
        || !collect_sweepable_run_subdirs(paths, db, active_source, &HashSet::new(), "art")
            .await
            .is_empty()
        || !collect_sweepable_run_subdirs(paths, db, active_source, &HashSet::new(), "media")
            .await
            .is_empty()
        || !collect_orphaned_deleted_run_dirs(
            paths,
            db,
            active_source,
            &HashSet::new(),
            ORPHAN_RUN_DIR_GRACE,
        )
        .await
        .is_empty()
}

async fn has_dead_lock_owner(lock_dir: &Path) -> bool {
    let owner_path = lock_dir.join(LOCK_OWNER_FILE_NAME);
    tokio::task::spawn_blocking(move || has_dead_lock_owner_sync(&owner_path))
        .await
        .unwrap_or(false)
}

fn has_dead_lock_owner_sync(owner_path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(owner_path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    let Ok(raw) = std::fs::read_to_string(owner_path) else {
        return false;
    };
    if let Ok(owner) = serde_json::from_str::<LockOwner>(&raw) {
        !is_process_alive(owner.pid)
    } else {
        // Only classify an empty/unparseable owner file as dead once its modification time is
        // proven to be at least `OWNER_FILE_FRESH_GRACE` in the past; future timestamps (clock
        // skew / coarse filesystem granularity) stay live so in-flight writes are never treated as
        // stale.
        meta.modified()
            .ok()
            .and_then(|m| SystemTime::now().duration_since(m).ok())
            .is_some_and(|age| age >= OWNER_FILE_FRESH_GRACE)
    }
}

async fn sweep_closed_workspace(
    paths: &WorkspacePaths,
    workspaces: &WorkspaceStores,
    pid: u32,
    active_source: ActiveRunsSource<'_>,
    grace_ms: u64,
) -> Result<OrphanSweepReport, DaemonError> {
    let Some(report) = workspaces
        .with_exclusive_closed(
            paths,
            ExclusiveClosedMode::SkipIfOpenOrLocked,
            |ctx| async move {
                let db = WorkspaceDb::connect(&paths.store_db).await?;
                let assets: Arc<dyn AssetStore> =
                    Arc::new(PersistingAssetStore::new(&paths.assets, db.clone()));
                let driver = GitWorktreeDriver::with_repo_locks(
                    db.pool().clone(),
                    assets,
                    workspaces.repo_locks(),
                )
                .with_identity_env(workspaces.identity_env().clone());
                let swept = sweep_workspace_db_with_source(
                    paths,
                    &db,
                    &driver,
                    pid,
                    active_source,
                    grace_ms,
                )
                .await;
                db.pool().close().await;
                let mut report = swept?;
                if ctx.took_over_stale_lock {
                    report.cleaned_dead_locks += 1;
                }
                Ok::<OrphanSweepReport, DaemonError>(report)
            },
        )
        .await?
    else {
        return Ok(OrphanSweepReport::default());
    };
    Ok(report)
}

/// Runs one complete orphan-cleanup pass over an already-locked writable workspace store.
pub async fn sweep_workspace_db(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    worktree_driver: &dyn WorktreeDriver,
    current_daemon_pid: u32,
    active_run_ids: &BTreeSet<RunId>,
    grace_ms: u64,
) -> Result<OrphanSweepReport, DaemonError> {
    sweep_workspace_db_with_source(
        paths,
        db,
        worktree_driver,
        current_daemon_pid,
        ActiveRunsSource::Fixed(active_run_ids),
        grace_ms,
    )
    .await
}

async fn sweep_workspace_db_with_source(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    worktree_driver: &dyn WorktreeDriver,
    current_daemon_pid: u32,
    active_source: ActiveRunsSource<'_>,
    grace_ms: u64,
) -> Result<OrphanSweepReport, DaemonError> {
    let mut report = OrphanSweepReport::default();
    let mut failed_terminate_runs: HashSet<RunId> = HashSet::new();

    let open_processes = db.list_open_tracked_processes().await?;
    for record in open_processes {
        let active = active_source.read().await;
        if record.daemon_pid == current_daemon_pid
            && (record.state == TrackedProcessState::Launching
                || record.run_id.as_ref().is_some_and(|id| active.contains(id)))
        {
            continue;
        }
        let live_id = record.pid.and_then(inspect_process_identity);
        // Protect live daemon processes with `run_id = None` unless OS liveness says dead.
        let decision = if record.daemon_pid == current_daemon_pid && record.run_id.is_none() {
            match (record.pid, live_id.as_ref()) {
                (Some(_), Some(_)) => OrphanSweepDecision::KeepActive,
                _ => OrphanSweepDecision::RetireAlreadyExited,
            }
        } else {
            classify_tracked_process(&record, live_id.as_ref(), current_daemon_pid, &active)
        };
        match decision {
            OrphanSweepDecision::KeepActive => {}
            OrphanSweepDecision::RetireAlreadyExited => {
                if db
                    .resolve_tracked_process(
                        &record,
                        TrackedProcessState::Retired,
                        now_utc_ms(),
                        Some("process already exited or never spawned"),
                    )
                    .await?
                {
                    report.retired_exited += 1;
                }
            }
            OrphanSweepDecision::RetireIdentityMismatch { reason } => {
                tracing::warn!(process_id = %record.id, pid = ?record.pid, reason = %reason, "skipping process termination on OS identity mismatch");
                if db
                    .resolve_tracked_process(
                        &record,
                        TrackedProcessState::Retired,
                        now_utc_ms(),
                        Some(&reason),
                    )
                    .await?
                {
                    report.retired_mismatches += 1;
                }
            }
            OrphanSweepDecision::TerminateOrphan { pid, pgid, reason } => {
                match terminate_process_group(pgid.unwrap_or(pid), grace_ms).await {
                    Ok(()) => {
                        let now = now_utc_ms();
                        if db
                            .resolve_tracked_process(
                                &record,
                                TrackedProcessState::TerminatedOrphan,
                                now,
                                Some(&reason),
                            )
                            .await?
                        {
                            if let Err(e) = record_orphan_terminated_activity(
                                db, &record, pid, pgid, &reason, now,
                            )
                            .await
                            {
                                tracing::warn!(process_id = %record.id, error = %e, "failed to record orphan termination activity");
                            }
                            tracing::info!(process_id = %record.id, pid, pgid = ?pgid, executable = %record.executable, "terminated verified orphan process group");
                            report.terminated_orphans += 1;
                        }
                    }
                    Err(e) => {
                        if let Some(rid) = &record.run_id {
                            failed_terminate_runs.insert(rid.clone());
                        }
                        tracing::warn!(process_id = %record.id, pid, error = %e, "failed to terminate orphan process group");
                    }
                }
            }
        }
    }

    report.interrupted_runs = interrupt_crashed_runs_live(
        paths,
        db,
        active_source,
        &failed_terminate_runs,
        ORPHANED_RUN_REASON,
    )
    .await?;

    report.ended_left_running = end_left_running_processes(db, active_source, grace_ms)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "processes left running were not checked");
            0
        });

    let expired_before = list_expired_leases(db.pool(), now_utc_ms())
        .await
        .map_or(0, |r| r.len());
    worktree_driver
        .prune_expired_leases()
        .await
        .map_err(DaemonError::Contract)?;
    report.pruned_leases = expired_before;

    let mut protected_runs: HashSet<RunId> = db
        .list_open_tracked_processes()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.run_id)
        .collect();
    protected_runs.extend(failed_terminate_runs.iter().cloned());
    for (scratch, run_id) in
        collect_sweepable_run_subdirs(paths, db, active_source, &protected_runs, "scratch").await
    {
        if active_source.read().await.contains(&run_id)
            || protected_runs.contains(&run_id)
            || matches!(
                db.get_run_status(&run_id).await,
                Ok(Some(RunStatus::Queued | RunStatus::Running)) | Err(_)
            )
        {
            continue;
        }
        if tokio::fs::remove_dir_all(&scratch).await.is_ok() {
            report.cleaned_scratch_dirs += 1;
        }
        if !active_source.read().await.contains(&run_id) && !protected_runs.contains(&run_id) {
            crate::session_storage::remove_run_docs(paths, &run_id).await;
            crate::run_art::remove_run_art(paths, &run_id).await;
            crate::run_media::remove_run_media(paths, &run_id).await;
        }
    }
    for (_, run_id) in
        collect_sweepable_run_subdirs(paths, db, active_source, &protected_runs, "art").await
    {
        if active_source.read().await.contains(&run_id)
            || protected_runs.contains(&run_id)
            || matches!(
                db.get_run_status(&run_id).await,
                Ok(Some(RunStatus::Queued | RunStatus::Running)) | Err(_)
            )
        {
            continue;
        }
        crate::run_art::remove_run_art(paths, &run_id).await;
    }
    for (_, run_id) in
        collect_sweepable_run_subdirs(paths, db, active_source, &protected_runs, "media").await
    {
        if active_source.read().await.contains(&run_id)
            || protected_runs.contains(&run_id)
            || matches!(
                db.get_run_status(&run_id).await,
                Ok(Some(RunStatus::Queued | RunStatus::Running)) | Err(_)
            )
        {
            continue;
        }
        crate::run_media::remove_run_media(paths, &run_id).await;
    }
    for (run_dir, run_id) in collect_orphaned_deleted_run_dirs(
        paths,
        db,
        active_source,
        &protected_runs,
        ORPHAN_RUN_DIR_GRACE,
    )
    .await
    {
        if active_source.read().await.contains(&run_id)
            || protected_runs.contains(&run_id)
            || !matches!(db.get_run_status(&run_id).await, Ok(None))
        {
            continue;
        }
        if let Err(err) = tokio::fs::remove_dir_all(&run_dir).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                run_id = %run_id,
                dir = %run_dir.display(),
                error = %err,
                "failed to remove orphaned deleted-run directory"
            );
        }
    }
    Ok(report)
}

async fn interrupt_crashed_runs_live(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    active_source: ActiveRunsSource<'_>,
    skip_runs: &HashSet<RunId>,
    reason: &str,
) -> Result<usize, DaemonError> {
    let candidate_runs: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT id, input_tokens, output_tokens FROM runs
         WHERE status IN ('Queued', 'Running') ORDER BY started_at_ms ASC, id ASC",
    )
    .fetch_all(db.pool())
    .await?;

    let mut interrupted = 0usize;
    for (raw_id, run_in, run_out) in candidate_runs {
        let run_id = RunId::new(raw_id);
        if skip_runs.contains(&run_id) || active_source.read().await.contains(&run_id) {
            continue;
        }
        let (node_in, node_out): (i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0)
             FROM node_runs WHERE run_id = ?1",
        )
        .bind(run_id.as_str())
        .fetch_one(db.pool())
        .await?;
        let sid = db.find_session_for_run(&run_id).await?;
        let Some(prev_status @ (RunStatus::Queued | RunStatus::Running)) =
            db.get_run_status(&run_id).await?
        else {
            continue;
        };
        if active_source.read().await.contains(&run_id) {
            continue;
        }
        if db
            .interrupt_run_if_open(
                &run_id,
                prev_status,
                sid,
                run_in.max(node_in),
                run_out.max(node_out),
                reason,
            )
            .await?
        {
            interrupted += 1;
            if !active_source.read().await.contains(&run_id) && !skip_runs.contains(&run_id) {
                crate::session_storage::remove_run_docs(paths, &run_id).await;
                crate::run_art::remove_run_art(paths, &run_id).await;
                crate::run_media::remove_run_media(paths, &run_id).await;
            }
        }
    }
    Ok(interrupted)
}

/// Since when a start token names one process only. A Linux token counts clock ticks since boot,
/// so it holds within the current boot (`btime` of `/proc/stat`); a macOS or Windows token is a
/// creation time and always holds. `None`: the boot time cannot be read, so no token is trusted.
fn start_tokens_hold_since_utc_ms() -> Option<i64> {
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        stat.lines()
            .find_map(|line| line.strip_prefix("btime "))
            .and_then(|secs| secs.trim().parse::<i64>().ok())
            .map(|secs| secs.saturating_mul(1_000))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Some(i64::MIN)
    }
}

/// Pure. Whether `live`, what the OS gives now for the pid of `row`, is the very process its run
/// left running, so that ending its group ends that process and nothing else: the row says left
/// running and not yet ended by this pass; the OS gives the same start token and the same program
/// name, and both are known; the row was last seen while its token held (`tokens_hold_since`);
/// and the process leads its own group (one that left its run's group does, by `setsid` or
/// `setpgid`; one that does not is never ended, as its group is not its own).
fn is_process_left_running(
    row: &RunProcessRecord,
    live: Option<&OsProcessIdentity>,
    tokens_hold_since_utc_ms: i64,
) -> bool {
    let Some(live) = live else {
        return false;
    };
    let token = row.start_token.as_deref().filter(|t| !t.is_empty());
    let program = live
        .executable
        .as_deref()
        .map(|exe| describe_process(exe, false, &[]).1);
    row.left_running
        && row.ended_by != Some(ProcessEndedBy::OrphanCleanup)
        && row.last_seen_utc_ms >= tokens_hold_since_utc_ms
        && token.is_some()
        && live.start_token.as_deref() == token
        && !row.command.is_empty()
        && program.as_deref() == Some(row.command.as_str())
        && live.pid == row.pid
        && live.pgid == Some(row.pid)
}

fn may_end_left_running(
    left: &LeftRunningProcess,
    active: &BTreeSet<RunId>,
    tokens_hold_since_utc_ms: i64,
) -> bool {
    let live = inspect_process_identity(left.process.pid);
    !active.contains(&left.run_id)
        && is_process_left_running(&left.process, live.as_ref(), tokens_hold_since_utc_ms)
}

/// Whether a process that a run left running may be ended in this workspace now (read-only).
async fn has_left_running_to_end(db: &WorkspaceDb, active_source: ActiveRunsSource<'_>) -> bool {
    let Ok(rows) = db.list_left_running_processes().await else {
        return false;
    };
    let Some(since) = start_tokens_hold_since_utc_ms().filter(|_| !rows.is_empty()) else {
        return false;
    };
    let active = active_source.read().await;
    rows.iter()
        .any(|left| may_end_left_running(left, &active, since))
}

/// Ends the processes that runs no longer going on left running (FTR-INSIDE) and marks each row
/// `ended_by: orphan_cleanup` once the OS no longer gives that process for its pid. Each process
/// is checked by [`is_process_left_running`] right before its group is ended. A row whose process
/// is gone, whose pid now names another process (another start token or program) or that has no
/// start token is left exactly as it is: with `ended_by` empty it says that its process ended by
/// itself or still runs, and with `run` the forecast of its run's cleanup stands.
async fn end_left_running_processes(
    db: &WorkspaceDb,
    active_source: ActiveRunsSource<'_>,
    grace_ms: u64,
) -> Result<usize, DaemonError> {
    let rows = db.list_left_running_processes().await?;
    let Some(since) = start_tokens_hold_since_utc_ms().filter(|_| !rows.is_empty()) else {
        return Ok(0);
    };
    let mut ended = 0;
    for left in rows {
        let pid = left.process.pid;
        if !may_end_left_running(&left, &active_source.read().await, since) {
            continue;
        }
        if let Err(e) = terminate_process_group(pid, grace_ms).await {
            tracing::warn!(pid, error = %e, "failed to end a process its run left running");
            continue;
        }
        let token = inspect_process_identity(pid).and_then(|live| live.start_token);
        if token.is_some() && token == left.process.start_token {
            tracing::warn!(pid, "a process its run left running did not end");
            continue;
        }
        if db
            .mark_run_process_ended(&left, ProcessEndedBy::OrphanCleanup)
            .await?
        {
            tracing::info!(pid, program = %left.process.command, "ended a process its run left running");
            ended += 1;
        }
    }
    Ok(ended)
}

async fn record_orphan_terminated_activity(
    db: &WorkspaceDb,
    record: &TrackedProcessRecord,
    pid: u32,
    pgid: Option<u32>,
    reason: &str,
    now: i64,
) -> Result<(), DaemonError> {
    let resolved_sid = match (&record.session_id, &record.run_id) {
        (Some(sid), _) => Some(sid.clone()),
        (None, Some(rid)) => db.find_session_for_run(rid).await?,
        (None, None) => None,
    };
    let event = SessionEvent::OrphanProcessTerminated {
        process_id: record.id.clone(),
        pid,
        pgid,
        executable: record.executable.clone(),
        reason: reason.to_owned(),
        run_id: record.run_id.clone(),
        turn_id: record.turn_id.clone(),
        card_id: record.card_id.clone(),
        node_id: record.node_id.clone(),
        agent_id: record.agent_id.clone(),
    };
    let event_sid = resolved_sid
        .clone()
        .unwrap_or_else(|| SessionId::new(SYSTEM_CLEANUP_SESSION_ID));
    db.event_store()
        .append(NewEvent::session(event_sid, record.run_id.clone(), event))
        .await
        .map_err(DaemonError::Contract)?;

    if let Some(sid) = resolved_sid
        && let Some(mut session) = db.get_session(&sid, None).await?
    {
        let read_ts = session.updated_at_utc_ms;
        let idx = record
            .turn_id
            .as_ref()
            .and_then(|tid| session.turns.iter().position(|t| &t.id == tid))
            .or_else(|| {
                session
                    .active_turn_id
                    .as_ref()
                    .and_then(|tid| session.turns.iter().position(|t| &t.id == tid))
            })
            .or_else(|| session.turns.len().checked_sub(1));
        if let Some(turn) = idx.and_then(|i| session.turns.get_mut(i)) {
            turn.activity.push(TurnActivityItem {
                id: generate_prefixed_ulid("act_orphan"),
                text: format_orphan_cleanup_activity(&record.executable, pid, pgid, reason),
                timestamp_utc_ms: now,
                level: Some(flow_contracts::ActivityLevel::Warning),
            });
            session.updated_at_utc_ms = now.max(read_ts.saturating_add(1));
            let _ = db.update_session(&session, read_ts).await?;
        }
    }
    Ok(())
}

async fn collect_sweepable_run_subdirs(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    active_source: ActiveRunsSource<'_>,
    protected_runs: &HashSet<RunId>,
    subdir_name: &str,
) -> Vec<(PathBuf, RunId)> {
    let is_real_dir = |m: std::fs::Metadata| m.is_dir() && !m.file_type().is_symlink();
    if !tokio::fs::symlink_metadata(&paths.runs)
        .await
        .is_ok_and(is_real_dir)
    {
        return Vec::new();
    }
    let Ok(mut entries) = tokio::fs::read_dir(&paths.runs).await else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let p = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !tokio::fs::symlink_metadata(&p).await.is_ok_and(is_real_dir) {
            continue;
        }
        let subdir = p.join(subdir_name);
        if tokio::fs::symlink_metadata(&subdir)
            .await
            .is_ok_and(is_real_dir)
        {
            candidates.push((subdir, RunId::new(name)));
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let active = active_source.read().await;
    let mut out = Vec::new();
    for (scratch, run_id) in candidates {
        if active.contains(&run_id) || protected_runs.contains(&run_id) {
            continue;
        }
        match db.get_run_status(&run_id).await {
            Ok(Some(RunStatus::Queued | RunStatus::Running)) | Err(_) => continue,
            Ok(_) => {}
        }
        out.push((scratch, run_id));
    }
    out
}

async fn is_dir_older_than_grace(dir: &Path, grace: Duration) -> bool {
    let now = SystemTime::now();
    let Ok(meta) = tokio::fs::symlink_metadata(dir).await else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    // Require proven age >= grace so future timestamps (clock skew / coarse FS mtime) stay fresh.
    if !now.duration_since(modified).is_ok_and(|age| age >= grace) {
        return false;
    }
    // Also check direct children (e.g. `logs/`, `scratch/`) so a run actively writing inside a
    // pre-created folder is never mistaken for stale.
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return false;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(child_meta) = tokio::fs::symlink_metadata(entry.path()).await else {
            return false;
        };
        let Ok(child_mod) = child_meta.modified() else {
            return false;
        };
        if !now.duration_since(child_mod).is_ok_and(|age| age >= grace) {
            return false;
        }
    }
    true
}

/// Collects `<workspace>/.prometheon/runs/<run_id>` directories whose run row no longer exists in
/// SQLite (e.g. after session purge or crash before DB insert) and whose modification time is
/// older than `grace`.
async fn collect_orphaned_deleted_run_dirs(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    active_source: ActiveRunsSource<'_>,
    protected_runs: &HashSet<RunId>,
    grace: Duration,
) -> Vec<(PathBuf, RunId)> {
    let is_real_dir = |m: std::fs::Metadata| m.is_dir() && !m.file_type().is_symlink();
    if !tokio::fs::symlink_metadata(&paths.runs)
        .await
        .is_ok_and(is_real_dir)
    {
        return Vec::new();
    }
    let Ok(mut entries) = tokio::fs::read_dir(&paths.runs).await else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let p = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !tokio::fs::symlink_metadata(&p).await.is_ok_and(is_real_dir) {
            continue;
        }
        candidates.push((p, RunId::new(name)));
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let active = active_source.read().await;
    let mut out = Vec::new();
    for (run_dir, run_id) in candidates {
        if active.contains(&run_id) || protected_runs.contains(&run_id) {
            continue;
        }
        if !matches!(db.get_run_status(&run_id).await, Ok(None)) {
            continue;
        }
        if is_dir_older_than_grace(&run_dir, grace).await {
            out.push((run_dir, run_id));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use flow_contracts::{OsProcessIdentity, ProcessEndedBy, ProcessKind, RunProcessRecord};

    use super::*;

    fn row(
        token: Option<&str>,
        command: &str,
        ended_by: Option<ProcessEndedBy>,
    ) -> RunProcessRecord {
        RunProcessRecord {
            pid: 4242,
            parent_pid: None,
            start_token: token.map(str::to_owned),
            kind: ProcessKind::Program,
            command: command.to_owned(),
            first_seen_utc_ms: 1_000,
            last_seen_utc_ms: 2_000,
            left_running: true,
            ended_by,
        }
    }

    fn live(token: &str, exe: &str, pgid: u32) -> OsProcessIdentity {
        OsProcessIdentity {
            pid: 4242,
            pgid: Some(pgid),
            start_token: Some(token.to_owned()),
            started_at_utc_ms: None,
            executable: Some(exe.to_owned()),
        }
    }

    #[test]
    fn only_the_same_token_and_program_of_a_group_leader_is_ended() {
        let same = live("17.000042", "sleep", 4242);
        let not_left = RunProcessRecord {
            left_running: false,
            ..row(Some("17.000042"), "sleep", None)
        };
        let cases: [(&str, RunProcessRecord, Option<OsProcessIdentity>, i64, bool); 11] = [
            (
                "the same process",
                row(Some("17.000042"), "sleep", None),
                Some(same.clone()),
                0,
                true,
            ),
            (
                "forecast run, still alive",
                row(Some("17.000042"), "sleep", Some(ProcessEndedBy::Run)),
                Some(same.clone()),
                0,
                true,
            ),
            (
                "no start token",
                row(None, "sleep", None),
                Some(same.clone()),
                0,
                false,
            ),
            (
                "an empty start token",
                row(Some(""), "sleep", None),
                Some(live("", "sleep", 4242)),
                0,
                false,
            ),
            (
                "the pid is gone",
                row(Some("17.000042"), "sleep", None),
                None,
                0,
                false,
            ),
            (
                "another process now",
                row(Some("17.000042"), "sleep", None),
                Some(live("99.000001", "sleep", 4242)),
                0,
                false,
            ),
            (
                "another program now",
                row(Some("17.000042"), "sleep", None),
                Some(live("17.000042", "node", 4242)),
                0,
                false,
            ),
            (
                "no program name kept",
                row(Some("17.000042"), "", None),
                Some(same.clone()),
                0,
                false,
            ),
            (
                "last seen before this boot",
                row(Some("17.000042"), "sleep", None),
                Some(same.clone()),
                2_001,
                false,
            ),
            (
                "not its own group",
                row(Some("17.000042"), "sleep", None),
                Some(live("17.000042", "sleep", 77)),
                0,
                false,
            ),
            (
                "already ended by the pass",
                row(
                    Some("17.000042"),
                    "sleep",
                    Some(ProcessEndedBy::OrphanCleanup),
                ),
                Some(same.clone()),
                0,
                false,
            ),
        ];
        for (name, row, live, since, expected) in cases {
            assert_eq!(
                is_process_left_running(&row, live.as_ref(), since),
                expected,
                "{name}"
            );
        }
        assert!(
            !is_process_left_running(&not_left, Some(&same), 0),
            "not left running"
        );
    }

    #[test]
    fn has_dead_lock_owner_treats_fresh_empty_owner_file_as_live()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let owner_path = tmp.path().join(LOCK_OWNER_FILE_NAME);
        std::fs::write(&owner_path, "")?;
        assert!(
            !has_dead_lock_owner_sync(&owner_path),
            "newly created empty owner file must not be treated as dead"
        );

        let old = SystemTime::now()
            .checked_sub(Duration::from_secs(10))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        std::fs::File::open(&owner_path)?.set_modified(old)?;
        assert!(
            has_dead_lock_owner_sync(&owner_path),
            "stale corrupt owner file older than grace must be classified dead"
        );

        let future = SystemTime::now() + Duration::from_mins(1);
        std::fs::File::open(&owner_path)?.set_modified(future)?;
        assert!(
            !has_dead_lock_owner_sync(&owner_path),
            "clock-skewed future owner file must stay live (not classified dead)"
        );
        Ok(())
    }

    #[tokio::test]
    async fn is_dir_older_than_grace_treats_future_timestamps_as_fresh()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let future_dir = tmp.path().join("future_dir");
        tokio::fs::create_dir_all(&future_dir).await?;
        let future = SystemTime::now() + Duration::from_mins(1);
        std::fs::File::open(&future_dir)?.set_modified(future)?;
        assert!(
            !is_dir_older_than_grace(&future_dir, ORPHAN_RUN_DIR_GRACE).await,
            "directory with future mtime must not be classified older than grace"
        );

        // Old parent dir containing a child with a future mtime must also stay fresh.
        let mixed_dir = tmp.path().join("mixed_dir");
        let child = mixed_dir.join("logs");
        tokio::fs::create_dir_all(&child).await?;
        let old = SystemTime::now()
            .checked_sub(Duration::from_hours(1))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        std::fs::File::open(&child)?.set_modified(future)?;
        std::fs::File::open(&mixed_dir)?.set_modified(old)?;
        assert!(
            !is_dir_older_than_grace(&mixed_dir, ORPHAN_RUN_DIR_GRACE).await,
            "directory with future child mtime must not be classified older than grace"
        );
        Ok(())
    }

    #[tokio::test]
    async fn process_registry_does_not_retain_workspace_db_or_pool_when_remove_never_runs()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws = tokio::fs::canonicalize(tmp.path()).await?;
        let stores = Arc::new(WorkspaceStores::new());
        let registry = WorkspaceProcessRegistry::new(Arc::clone(&stores));
        let store = stores.open(&ws).await?;
        let weak_events = Arc::downgrade(store.db().event_store());

        let rec = TrackedProcessRecord {
            id: "proc_leak_test".to_owned(),
            daemon_pid: std::process::id(),
            executable: "sleep".to_owned(),
            state: TrackedProcessState::Running,
            pid: Some(std::process::id()),
            pgid: None,
            os_identity: None,
            working_dir: Some(ws.to_string_lossy().into_owned()),
            run_id: None,
            session_id: None,
            turn_id: None,
            card_id: None,
            node_id: None,
            agent_id: None,
            harness_id: None,
            invocation_id: None,
            registered_at_utc_ms: now_utc_ms(),
            spawned_at_utc_ms: Some(now_utc_ms()),
            finished_at_utc_ms: None,
            resolution_note: None,
        };
        registry.upsert(rec).await?;
        // Simulate a dropped future: `remove` is never called, then the workspace store is evicted.
        drop(store);
        stores.evict(&ws).await;
        assert!(
            weak_events.upgrade().is_none(),
            "WorkspaceProcessRegistry must not hold a strong Arc<WorkspaceEventStore>/SqlitePool"
        );
        // Removing after eviction is a clean no-op.
        registry.remove("proc_leak_test").await?;
        Ok(())
    }

    #[tokio::test]
    async fn sweep_closed_workspace_serializes_with_concurrent_open_without_409()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws = tokio::fs::canonicalize(tmp.path()).await?;
        let paths = WorkspacePaths::of(&ws);
        let stores = Arc::new(WorkspaceStores::new());
        drop(stores.open(&ws).await?);
        stores.evict(&ws).await;

        let active = BTreeSet::new();
        let stores_a = Arc::clone(&stores);
        let paths_a = paths.clone();
        let sweep_task = tokio::spawn(async move {
            for _ in 0..10 {
                let _ = sweep_closed_workspace(
                    &paths_a,
                    &stores_a,
                    std::process::id(),
                    ActiveRunsSource::Fixed(&active),
                    100,
                )
                .await?;
            }
            Ok::<(), DaemonError>(())
        });

        let stores_b = Arc::clone(&stores);
        let ws_b = ws.clone();
        let open_task = tokio::spawn(async move {
            for _ in 0..10 {
                let store = stores_b.open(&ws_b).await?;
                let _ = store.db().list_sessions(None).await;
                drop(store);
                stores_b.release_unused(&ws_b).await;
            }
            Ok::<(), DaemonError>(())
        });

        let (r1, r2) = tokio::join!(sweep_task, open_task);
        r1??;
        r2??;
        stores.close_all().await;
        Ok(())
    }

    #[tokio::test]
    async fn orphan_reaper_sweeps_expired_deleted_run_dirs_while_respecting_grace_and_live_runs()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws = tokio::fs::canonicalize(tmp.path()).await?;
        let paths = WorkspacePaths::of(&ws);
        let stores = WorkspaceStores::new();
        let store = stores.open(&ws).await?;

        let old_deleted = RunId::new("run_deleted_old");
        let fresh_deleted = RunId::new("run_deleted_fresh");
        let existing_db = RunId::new("run_in_db");
        sqlx::query(
            "INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms) \
             VALUES ('run_in_db', 'f', '{}', 'Succeeded', 1)",
        )
        .execute(store.db().pool())
        .await?;

        for rid in [&old_deleted, &fresh_deleted, &existing_db] {
            let logs = paths.run_logs_dir(rid).ok_or("logs")?;
            tokio::fs::create_dir_all(&logs).await?;
            tokio::fs::write(logs.join("run.log"), b"hi").await?;
        }
        let old_time = SystemTime::now()
            .checked_sub(Duration::from_hours(1))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let old_dir = paths.run_dir(&old_deleted).ok_or("old dir")?;
        let old_logs = paths.run_logs_dir(&old_deleted).ok_or("old logs")?;
        std::fs::File::open(&old_logs)?.set_modified(old_time)?;
        std::fs::File::open(&old_dir)?.set_modified(old_time)?;

        let active = BTreeSet::new();
        let _ = sweep_workspace_db(
            &paths,
            store.db(),
            store.worktree_driver().as_ref(),
            std::process::id(),
            &active,
            100,
        )
        .await?;

        assert!(
            !old_dir.exists(),
            "orphaned deleted-run directory past grace must be swept"
        );
        assert!(
            paths.run_dir(&fresh_deleted).ok_or("fresh")?.exists(),
            "fresh directory inside grace must be preserved"
        );
        assert!(
            paths.run_dir(&existing_db).ok_or("existing")?.exists(),
            "run present in SQLite must be preserved"
        );
        drop(store);
        stores.close_all().await;
        Ok(())
    }
}

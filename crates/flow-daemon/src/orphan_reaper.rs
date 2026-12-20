#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Workspace-scoped process registry sink and startup / periodic orphan reaper (EPC-018).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetStore, ContractError, ContractResult, EventStore, NewEvent, OrphanSweepDecision, RunId,
    RunStatus, SessionEvent, SessionId, TrackedProcessRecord, TrackedProcessState,
    TurnActivityItem, WorkspacePaths, WorktreeDriver, generate_prefixed_ulid, now_utc_ms,
    traits::ProcessRegistrySink,
};
use flow_engine::classify_tracked_process;
use flow_git_cas::{GitWorktreeDriver, list_expired_leases};
use flow_harnesses::{inspect_process_identity, is_process_alive, terminate_process_group};
use tokio::{
    sync::Mutex,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    db::{DaemonDb, PersistingAssetStore, WorkspaceDb},
    error::DaemonError,
    lock::{DirLockError, LOCK_OWNER_FILE_NAME, LockOwner, acquire_dir_lock},
    run_manager::RunManager,
    workspace_stores::{ORPHANED_RUN_REASON, WorkspaceLookup, WorkspaceStore, WorkspaceStores},
};

/// Interval between periodic orphan-reaper sweeps.
pub const ORPHAN_REAP_INTERVAL: Duration = Duration::from_secs(60);

/// Default SIGTERM-to-SIGKILL grace window when terminating verified orphan process groups.
pub const ORPHAN_TERMINATE_GRACE_MS: u64 = 1_500;

/// Fallback session scope recorded on `EventStore` rows for standalone runs without a session.
pub const SYSTEM_CLEANUP_SESSION_ID: &str = "__system__";

const LIMIT_PROBE_RUN_PREFIX: &str = "limit_probe_";
const PROCESS_CLEANUP_ACTIVITY_PREFIX: &str = "act_orphan";

/// Formats a human-readable activity line matching `TimelineView.tsx` for a reaped process.
#[must_use]
pub fn format_orphan_cleanup_activity(
    executable: &str,
    pid: u32,
    pgid: Option<u32>,
    reason: &str,
) -> String {
    match pgid {
        Some(group) => format!(
            "Process cleanup: terminated leftover {executable} (pid {pid}, pgid {group}) — {reason}"
        ),
        None => format!("Process cleanup: terminated leftover {executable} (pid {pid}) — {reason}"),
    }
}

#[async_trait]
impl ProcessRegistrySink for WorkspaceDb {
    async fn upsert(&self, record: TrackedProcessRecord) -> ContractResult<()> {
        self.upsert_tracked_process(&record)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))
    }

    async fn remove(&self, process_id: &str) -> ContractResult<()> {
        let _ = self
            .delete_tracked_process(process_id)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        Ok(())
    }
}

/// Routes every [`flow_harnesses::HeadlessHarnessAdapter`] launch/exit event into its owning
/// workspace's `<workspace>/.prometheon/store.db` `processes` table (HC8).
#[derive(Clone)]
pub struct WorkspaceProcessRegistry {
    workspaces: Arc<WorkspaceStores>,
    run_manager: Arc<OnceLock<Arc<RunManager>>>,
    process_dbs: Arc<Mutex<HashMap<String, WorkspaceDb>>>,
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

    /// Attaches the daemon's [`RunManager`] so active runs resolve their workspace store and
    /// session ID directly even when a worktree or linked folder lies outside `workspace_root`.
    pub fn attach_run_manager(&self, run_manager: Arc<RunManager>) {
        let _ = self.run_manager.set(run_manager);
    }

    async fn resolve_db_for_record(
        &self,
        record: &mut TrackedProcessRecord,
    ) -> Option<WorkspaceDb> {
        if let Some(cached) = self.process_dbs.lock().await.get(&record.id).cloned() {
            return Some(cached);
        }
        if let (Some(rm), Some(run_id)) = (self.run_manager.get(), record.run_id.as_ref())
            && let Some((db, session_id)) = rm.active_run_context(run_id).await
        {
            if record.session_id.is_none() {
                record.session_id = session_id;
            }
            return Some(db);
        }
        let open_stores = self.workspaces.open_stores_snapshot().await;
        if let Some(raw_workdir) = record.working_dir.as_deref() {
            let workdir = Path::new(raw_workdir);
            let canonical_workdir = tokio::fs::canonicalize(workdir).await.ok();
            let mut best: Option<(usize, WorkspaceDb)> = None;
            for store in open_stores.iter().filter(|s| s.is_writable()) {
                let root = &store.paths().workspace_root;
                let matches = workdir.starts_with(root)
                    || canonical_workdir
                        .as_ref()
                        .is_some_and(|cand| cand.starts_with(root));
                if matches {
                    let depth = root.components().count();
                    if best.as_ref().is_none_or(|(prev, _)| depth > *prev) {
                        best = Some((depth, store.db().clone()));
                    }
                }
            }
            if let Some((_, db)) = best {
                return Some(db);
            }
        }
        if let Some(run_id) = record.run_id.as_ref() {
            for store in open_stores.iter().filter(|s| s.is_writable()) {
                if store.db().run_exists(run_id).await.unwrap_or(false) {
                    return Some(store.db().clone());
                }
            }
        }
        None
    }
}

#[async_trait]
impl ProcessRegistrySink for WorkspaceProcessRegistry {
    async fn upsert(&self, mut record: TrackedProcessRecord) -> ContractResult<()> {
        if record
            .run_id
            .as_ref()
            .is_some_and(|id| id.as_str().starts_with(LIMIT_PROBE_RUN_PREFIX))
        {
            record.run_id = None;
        }
        let Some(db) = self.resolve_db_for_record(&mut record).await else {
            tracing::debug!(
                process_id = %record.id,
                executable = %record.executable,
                "no writable workspace store matched spawned process; skipping process row"
            );
            return Ok(());
        };
        self.process_dbs
            .lock()
            .await
            .insert(record.id.clone(), db.clone());
        db.upsert_tracked_process(&record)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))
    }

    async fn remove(&self, process_id: &str) -> ContractResult<()> {
        let cached = self.process_dbs.lock().await.remove(process_id);
        if let Some(db) = cached {
            let _ = db
                .delete_tracked_process(process_id)
                .await
                .map_err(|err| ContractError::Database(err.to_string()))?;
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrphanSweepReport {
    pub terminated_orphans: usize,
    pub retired_exited: usize,
    pub retired_mismatches: usize,
    pub interrupted_runs: usize,
    pub cleaned_scratch_dirs: usize,
    pub pruned_leases: usize,
    pub cleaned_dead_locks: usize,
}

impl OrphanSweepReport {
    fn merge(&mut self, other: Self) {
        self.terminated_orphans += other.terminated_orphans;
        self.retired_exited += other.retired_exited;
        self.retired_mismatches += other.retired_mismatches;
        self.interrupted_runs += other.interrupted_runs;
        self.cleaned_scratch_dirs += other.cleaned_scratch_dirs;
        self.pruned_leases += other.pruned_leases;
        self.cleaned_dead_locks += other.cleaned_dead_locks;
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

    #[must_use]
    pub const fn with_grace_ms(mut self, grace_ms: u64) -> Self {
        self.grace_ms = grace_ms;
        self
    }

    /// Runs one full sweep across all known current-schema workspaces and open writable stores.
    pub async fn sweep_all(&self) -> OrphanSweepReport {
        let mut total = OrphanSweepReport::default();
        let active_run_ids = self.run_manager.active_run_ids().await;
        let current_pid = std::process::id();

        let mut open_writable: BTreeMap<PathBuf, Arc<WorkspaceStore>> = BTreeMap::new();
        for store in self.workspaces.open_stores_snapshot().await {
            if store.is_writable() {
                open_writable.insert(store.paths().workspace_root.clone(), store);
            }
        }

        let mut visited: BTreeSet<PathBuf> = BTreeSet::new();
        for (root, store) in &open_writable {
            visited.insert(root.clone());
            match sweep_workspace_db(
                store.paths(),
                store.db(),
                store.worktree_driver().as_ref(),
                current_pid,
                &active_run_ids,
                self.grace_ms,
            )
            .await
            {
                Ok(report) => total.merge(report),
                Err(err) => tracing::warn!(
                    workspace = %root.display(),
                    error = %err,
                    "orphan sweep failed on open workspace"
                ),
            }
        }

        let known = match self.daemon_db.list_workspaces().await {
            Ok(known) => known,
            Err(err) => {
                tracing::warn!(error = %err, "orphan reaper could not list workspaces");
                return total;
            }
        };
        for entry in known {
            let Ok(WorkspaceLookup::Open(ro_store)) = self.workspaces.lookup(&entry.root_path).await
            else {
                continue;
            };
            if ro_store.db().newer_store().is_some() {
                continue;
            }
            let paths = ro_store.paths().clone();
            if !visited.insert(paths.workspace_root.clone()) {
                continue;
            }
            if ro_store.is_writable() {
                match sweep_workspace_db(
                    &paths,
                    ro_store.db(),
                    ro_store.worktree_driver().as_ref(),
                    current_pid,
                    &active_run_ids,
                    self.grace_ms,
                )
                .await
                {
                    Ok(report) => total.merge(report),
                    Err(err) => tracing::warn!(
                        workspace = %paths.workspace_root.display(),
                        error = %err,
                        "orphan sweep failed on writable workspace"
                    ),
                }
                continue;
            }
            let needs_sweep = workspace_needs_sweep(&paths, ro_store.db(), &active_run_ids).await;
            drop(ro_store);
            if !needs_sweep {
                continue;
            }
            self.workspaces.evict(&paths.workspace_root).await;
            match sweep_closed_workspace(
                &paths,
                &self.workspaces,
                current_pid,
                &active_run_ids,
                self.grace_ms,
            )
            .await
            {
                Ok(report) => total.merge(report),
                Err(err) => tracing::warn!(
                    workspace = %paths.workspace_root.display(),
                    error = %err,
                    "orphan sweep failed on workspace"
                ),
            }
        }

        total
    }

    /// Spawns the 60-second periodic sweep loop; cancels cleanly when `stop` is triggered.
    #[must_use]
    pub fn spawn_periodic(self: Arc<Self>, stop: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(async move {
            let start = Instant::now() + ORPHAN_REAP_INTERVAL;
            let mut tick = tokio::time::interval_at(start, ORPHAN_REAP_INTERVAL);
            tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = stop.cancelled() => break,
                    _ = tick.tick() => {
                        let _ = self.sweep_all().await;
                    }
                }
            }
        })
    }
}

/// Checks read-only whether a workspace has any open tracked process, crashed run, expired
/// worktree lease, finished run scratch folder, or stale dead lock owner file.
async fn workspace_needs_sweep(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    active_run_ids: &BTreeSet<RunId>,
) -> bool {
    if has_dead_lock_owner(&paths.root) {
        return true;
    }
    if db
        .list_open_tracked_processes()
        .await
        .is_ok_and(|rows| !rows.is_empty())
    {
        return true;
    }
    let non_terminal: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM runs WHERE status IN ('Queued', 'Running')",
    )
    .fetch_all(db.pool())
    .await
    .unwrap_or_default();
    if non_terminal
        .into_iter()
        .any(|id| !active_run_ids.contains(&RunId::new(id)))
    {
        return true;
    }
    if list_expired_leases(db.pool(), now_utc_ms())
        .await
        .is_ok_and(|leases| !leases.is_empty())
    {
        return true;
    }
    has_sweepable_scratch_dir(paths, db, active_run_ids).await
}

fn has_dead_lock_owner(lock_dir: &Path) -> bool {
    let owner_path = lock_dir.join(LOCK_OWNER_FILE_NAME);
    let Ok(raw) = std::fs::read_to_string(&owner_path) else {
        return false;
    };
    match serde_json::from_str::<LockOwner>(&raw) {
        Ok(owner) => !is_process_alive(owner.pid),
        Err(_) => true,
    }
}

async fn sweep_closed_workspace(
    paths: &WorkspacePaths,
    workspaces: &WorkspaceStores,
    current_daemon_pid: u32,
    active_run_ids: &BTreeSet<RunId>,
    grace_ms: u64,
) -> Result<OrphanSweepReport, DaemonError> {
    let dead_lock = has_dead_lock_owner(&paths.root);
    let lock_dir = paths.root.clone();
    let dir_lock = match tokio::task::spawn_blocking(move || acquire_dir_lock(&lock_dir))
        .await
        .map_err(|err| DaemonError::Internal(format!("workspace lock task failed: {err}")))?
    {
        Ok(lock) => lock,
        Err(DirLockError::AlreadyLocked { .. }) => return Ok(OrphanSweepReport::default()),
        Err(err) => return Err(err.into()),
    };

    let outcome = match WorkspaceDb::connect(&paths.store_db).await {
        Ok(db) => {
            let asset_store: Arc<dyn AssetStore> =
                Arc::new(PersistingAssetStore::new(&paths.assets, db.clone()));
            let worktree_driver = GitWorktreeDriver::with_repo_locks(
                db.pool().clone(),
                asset_store,
                workspaces.repo_locks(),
            )
            .with_identity_env(workspaces.identity_env().clone());
            let swept = sweep_workspace_db(
                paths,
                &db,
                &worktree_driver,
                current_daemon_pid,
                active_run_ids,
                grace_ms,
            )
            .await;
            db.pool().close().await;
            swept
        }
        Err(err) => Err(err),
    };
    dir_lock.release();

    let mut report = outcome?;
    if dead_lock {
        tracing::info!(
            workspace = %paths.workspace_root.display(),
            "cleaned stale dead workspace lock owner file"
        );
        report.cleaned_dead_locks += 1;
    }
    Ok(report)
}

/// Runs one complete orphan-cleanup pass over an already-locked writable workspace store:
/// 1. Reaps verified leftover process groups (never signaling mismatched PIDs or live `run_id=None` processes).
/// 2. Appends [`SessionEvent::OrphanProcessTerminated`] to `EventStore` and a turn activity line to the session.
/// 3. Marks crashed `Queued`/`Running` runs as `Interrupted` with partial tokens preserved.
/// 4. Prunes expired worktree leases and removes finished run scratch folders (preserving `logs/`).
pub async fn sweep_workspace_db(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    worktree_driver: &dyn WorktreeDriver,
    current_daemon_pid: u32,
    active_run_ids: &BTreeSet<RunId>,
    grace_ms: u64,
) -> Result<OrphanSweepReport, DaemonError> {
    let mut report = OrphanSweepReport::default();

    for record in db.list_open_tracked_processes().await? {
        let live_identity = record.pid.and_then(inspect_process_identity);
        // Protect live daemon processes with `run_id = None` unless OS liveness explicitly says dead.
        let decision = if record.daemon_pid == current_daemon_pid && record.run_id.is_none() {
            match (record.state, record.pid, live_identity.as_ref()) {
                (TrackedProcessState::Launching, _, _) => OrphanSweepDecision::KeepActive,
                (_, Some(_), Some(_)) => OrphanSweepDecision::KeepActive,
                _ => OrphanSweepDecision::RetireAlreadyExited,
            }
        } else {
            classify_tracked_process(
                &record,
                live_identity.as_ref(),
                current_daemon_pid,
                active_run_ids,
            )
        };

        match decision {
            OrphanSweepDecision::KeepActive => {}
            OrphanSweepDecision::RetireAlreadyExited => {
                let _ = db
                    .resolve_tracked_process(
                        &record.id,
                        TrackedProcessState::Retired,
                        now_utc_ms(),
                        Some("process already exited or never spawned"),
                    )
                    .await?;
                report.retired_exited += 1;
            }
            OrphanSweepDecision::RetireIdentityMismatch { reason } => {
                tracing::warn!(
                    process_id = %record.id,
                    pid = ?record.pid,
                    executable = %record.executable,
                    reason = %reason,
                    "refusing to terminate tracked process due to OS identity mismatch"
                );
                let _ = db
                    .resolve_tracked_process(
                        &record.id,
                        TrackedProcessState::Retired,
                        now_utc_ms(),
                        Some(&reason),
                    )
                    .await?;
                report.retired_mismatches += 1;
            }
            OrphanSweepDecision::TerminateOrphan { pid, pgid, reason } => {
                let target = pgid.unwrap_or(pid);
                match terminate_process_group(target, grace_ms).await {
                    Ok(()) => {
                        let now = now_utc_ms();
                        let _ = db
                            .resolve_tracked_process(
                                &record.id,
                                TrackedProcessState::TerminatedOrphan,
                                now,
                                Some(&reason),
                            )
                            .await?;
                        record_orphan_terminated_activity(db, &record, pid, pgid, &reason, now)
                            .await?;
                        tracing::info!(
                            process_id = %record.id,
                            pid,
                            pgid = ?pgid,
                            executable = %record.executable,
                            reason = %reason,
                            "terminated verified leftover process group"
                        );
                        report.terminated_orphans += 1;
                    }
                    Err(err) => {
                        tracing::warn!(
                            process_id = %record.id,
                            pid,
                            pgid = ?pgid,
                            error = %err,
                            "failed to terminate verified leftover process group"
                        );
                    }
                }
            }
        }
    }

    let active_set: HashSet<RunId> = active_run_ids.iter().cloned().collect();
    let interrupted = db
        .interrupt_crashed_runs(&active_set, ORPHANED_RUN_REASON)
        .await?;
    for run_id in &interrupted {
        crate::session_storage::remove_run_docs(paths, run_id).await;
    }
    report.interrupted_runs = interrupted.len();

    let expired_before = list_expired_leases(db.pool(), now_utc_ms())
        .await
        .map_or(0, |rows| rows.len());
    worktree_driver
        .prune_expired_leases()
        .await
        .map_err(DaemonError::Contract)?;
    let expired_after = list_expired_leases(db.pool(), now_utc_ms())
        .await
        .map_or(0, |rows| rows.len());
    report.pruned_leases = expired_before.saturating_sub(expired_after);

    report.cleaned_scratch_dirs = sweep_finished_run_scratch_dirs(paths, db, active_run_ids).await;
    Ok(report)
}

async fn record_orphan_terminated_activity(
    db: &WorkspaceDb,
    record: &TrackedProcessRecord,
    pid: u32,
    pgid: Option<u32>,
    reason: &str,
    now: i64,
) -> Result<(), DaemonError> {
    let resolved_session = match record.session_id.clone() {
        Some(sid) => Some(sid),
        None => match record.run_id.as_ref() {
            Some(rid) => db.find_session_for_run(rid).await?,
            None => None,
        },
    };
    let event_session_id = resolved_session
        .clone()
        .unwrap_or_else(|| SessionId::new(SYSTEM_CLEANUP_SESSION_ID));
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
    db.event_store()
        .append(NewEvent::session(
            event_session_id,
            record.run_id.clone(),
            event,
        ))
        .await
        .map_err(DaemonError::Contract)?;

    if let Some(sid) = resolved_session
        && let Some(mut session) = db.get_session(&sid, None).await?
    {
        let read_ts = session.updated_at_utc_ms;
        let text = format_orphan_cleanup_activity(&record.executable, pid, pgid, reason);
        let item = TurnActivityItem {
            id: generate_prefixed_ulid(PROCESS_CLEANUP_ACTIVITY_PREFIX),
            text,
            timestamp_utc_ms: now,
        };
        let target_idx = record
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
        if let Some(turn) = target_idx.and_then(|idx| session.turns.get_mut(idx)) {
            turn.activity.push(item);
            session.updated_at_utc_ms = now.max(read_ts.saturating_add(1));
            let _ = db.update_session(&session, read_ts).await?;
        }
    }
    Ok(())
}

async fn has_sweepable_scratch_dir(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    active_run_ids: &BTreeSet<RunId>,
) -> bool {
    let Ok(mut entries) = tokio::fs::read_dir(&paths.runs).await else {
        return false;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let run_id = RunId::new(name);
        if active_run_ids.contains(&run_id) {
            continue;
        }
        let scratch_dir = entry.path().join("scratch");
        if tokio::fs::symlink_metadata(&scratch_dir)
            .await
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
            && !matches!(
                db.get_run_status(&run_id).await.ok().flatten(),
                Some(RunStatus::Queued | RunStatus::Running)
            )
        {
            return true;
        }
    }
    false
}

async fn sweep_finished_run_scratch_dirs(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    active_run_ids: &BTreeSet<RunId>,
) -> usize {
    let Ok(runs_meta) = tokio::fs::symlink_metadata(&paths.runs).await else {
        return 0;
    };
    if !runs_meta.is_dir() || runs_meta.file_type().is_symlink() {
        return 0;
    }
    let open_proc_runs: HashSet<RunId> = db
        .list_open_tracked_processes()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.run_id)
        .collect();
    let Ok(mut entries) = tokio::fs::read_dir(&paths.runs).await else {
        return 0;
    };
    let mut cleaned = 0;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let entry_path = entry.path();
        let Ok(meta) = tokio::fs::symlink_metadata(&entry_path).await else {
            continue;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let run_id = RunId::new(name);
        if active_run_ids.contains(&run_id) || open_proc_runs.contains(&run_id) {
            continue;
        }
        if matches!(
            db.get_run_status(&run_id).await.ok().flatten(),
            Some(RunStatus::Queued | RunStatus::Running)
        ) {
            continue;
        }
        let scratch_dir = entry_path.join("scratch");
        if tokio::fs::symlink_metadata(&scratch_dir)
            .await
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        {
            match tokio::fs::remove_dir_all(&scratch_dir).await {
                Ok(()) => cleaned += 1,
                Err(err) => tracing::warn!(
                    path = %scratch_dir.display(),
                    error = %err,
                    "failed to remove finished run scratch directory"
                ),
            }
        }
        let docs_dir = entry_path.join("docs");
        if tokio::fs::symlink_metadata(&docs_dir)
            .await
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        {
            let _ = tokio::fs::remove_dir_all(&docs_dir).await;
        }
    }
    cleaned
}

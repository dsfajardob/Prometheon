#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Workspace-scoped process registry sink and startup / periodic orphan reaper (EPC-018).

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak},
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
    workspace_stores::{ORPHANED_RUN_REASON, WorkspaceLookup, WorkspaceStores},
};

pub const ORPHAN_REAP_INTERVAL: Duration = Duration::from_secs(60);
pub const ORPHAN_TERMINATE_GRACE_MS: u64 = 1_500;
pub const SYSTEM_CLEANUP_SESSION_ID: &str = "__system__";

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

type ProcessDbCache = HashMap<String, (WorkspaceDb, Option<SessionId>)>;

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

    async fn resolve_db(&self, record: &mut TrackedProcessRecord) -> Option<WorkspaceDb> {
        if let Some((cached_db, cached_sid)) =
            self.process_dbs.lock().await.get(&record.id).cloned()
        {
            if record.session_id.is_none() {
                record.session_id = cached_sid;
            }
            if record.session_id.is_none()
                && let Some(rid) = record.run_id.as_ref()
            {
                record.session_id = self.lookup_session_id(&cached_db, rid).await;
            }
            return Some(cached_db);
        }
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
            return Some(db);
        }
        let writable: Vec<_> = self
            .workspaces
            .open_stores_snapshot()
            .await
            .into_iter()
            .filter(|s| s.is_writable())
            .collect();
        let mut found = None;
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
                found = Some(store.db().clone());
            }
        }
        if found.is_none()
            && let Some(rid) = record.run_id.as_ref()
        {
            for store in writable {
                if store.db().run_exists(rid).await.unwrap_or(false) {
                    found = Some(store.db().clone());
                    break;
                }
            }
        }
        let db = found?;
        if record.session_id.is_none()
            && let Some(rid) = record.run_id.as_ref()
        {
            record.session_id = db.find_session_for_run(rid).await.ok().flatten();
        }
        Some(db)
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
        let Some(db) = self.resolve_db(&mut record).await else {
            return Ok(());
        };
        {
            let mut cache = self.process_dbs.lock().await;
            let cached_sid = record.session_id.clone().or_else(|| {
                cache
                    .get(&record.id)
                    .and_then(|(_, existing_sid)| existing_sid.clone())
            });
            cache.insert(record.id.clone(), (db.clone(), cached_sid));
        }
        db.upsert_tracked_process(&record)
            .await
            .map_err(|e| ContractError::Database(e.to_string()))
    }

    async fn remove(&self, process_id: &str) -> ContractResult<()> {
        if let Some((db, _)) = self.process_dbs.lock().await.remove(process_id) {
            return db
                .delete_tracked_process(process_id)
                .await
                .map(|_| ())
                .map_err(|e| ContractError::Database(e.to_string()));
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
    fn add(&mut self, o: Self) {
        self.terminated_orphans += o.terminated_orphans;
        self.retired_exited += o.retired_exited;
        self.retired_mismatches += o.retired_mismatches;
        self.interrupted_runs += o.interrupted_runs;
        self.cleaned_scratch_dirs += o.cleaned_scratch_dirs;
        self.pruned_leases += o.pruned_leases;
        self.cleaned_dead_locks += o.cleaned_dead_locks;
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
                    tracing::warn!(workspace = %paths.workspace_root.display(), error = %e, "orphan sweep failed")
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
    if has_dead_lock_owner(&paths.root)
        || db
            .list_open_tracked_processes()
            .await
            .is_ok_and(|r| !r.is_empty())
        || list_expired_leases(db.pool(), now_utc_ms())
            .await
            .is_ok_and(|l| !l.is_empty())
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
    !collect_sweepable_scratch_dirs(paths, db, active_source, &HashSet::new())
        .await
        .is_empty()
}

fn has_dead_lock_owner(lock_dir: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(lock_dir.join(LOCK_OWNER_FILE_NAME)) else {
        return false;
    };
    serde_json::from_str::<LockOwner>(&raw).map_or(true, |owner| !is_process_alive(owner.pid))
}

async fn sweep_closed_workspace(
    paths: &WorkspacePaths,
    workspaces: &WorkspaceStores,
    pid: u32,
    active_source: ActiveRunsSource<'_>,
    grace_ms: u64,
) -> Result<OrphanSweepReport, DaemonError> {
    let dead_lock = has_dead_lock_owner(&paths.root);
    let lock_dir = paths.root.clone();
    let dir_lock = match tokio::task::spawn_blocking(move || acquire_dir_lock(&lock_dir))
        .await
        .map_err(|e| DaemonError::Internal(format!("workspace lock task failed: {e}")))?
    {
        Ok(lock) => lock,
        Err(DirLockError::AlreadyLocked { .. }) => return Ok(OrphanSweepReport::default()),
        Err(e) => return Err(e.into()),
    };
    let outcome = match WorkspaceDb::connect(&paths.store_db).await {
        Ok(db) => {
            let assets: Arc<dyn AssetStore> =
                Arc::new(PersistingAssetStore::new(&paths.assets, db.clone()));
            let driver = GitWorktreeDriver::with_repo_locks(
                db.pool().clone(),
                assets,
                workspaces.repo_locks(),
            )
            .with_identity_env(workspaces.identity_env().clone());
            let swept =
                sweep_workspace_db_with_source(paths, &db, &driver, pid, active_source, grace_ms)
                    .await;
            db.pool().close().await;
            swept
        }
        Err(e) => Err(e),
    };
    dir_lock.release();
    let mut report = outcome?;
    if dead_lock {
        report.cleaned_dead_locks += 1;
    }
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
                        tracing::warn!(process_id = %record.id, pid, error = %e, "failed to terminate orphan process group")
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
        collect_sweepable_scratch_dirs(paths, db, active_source, &protected_runs).await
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
            }
        }
    }
    Ok(interrupted)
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
            });
            session.updated_at_utc_ms = now.max(read_ts.saturating_add(1));
            let _ = db.update_session(&session, read_ts).await?;
        }
    }
    Ok(())
}

async fn collect_sweepable_scratch_dirs(
    paths: &WorkspacePaths,
    db: &WorkspaceDb,
    active_source: ActiveRunsSource<'_>,
    protected_runs: &HashSet<RunId>,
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
        let scratch = p.join("scratch");
        if tokio::fs::symlink_metadata(&scratch)
            .await
            .is_ok_and(is_real_dir)
        {
            candidates.push((scratch, RunId::new(name)));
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

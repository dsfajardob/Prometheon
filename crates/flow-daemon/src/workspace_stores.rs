use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ffi::OsStr,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use flow_contracts::{
    AssetHandle, AssetStore, Blake3Hash, ContractError, FieldValidationError, RunId,
    WORKSPACE_DIR_NAME, WorkspacePaths, WorktreeDriver,
};
use flow_git_cas::{
    FsAssetStore, GitWorktreeDriver, IdentityEnv, SharedRepoLocks, validate_blake3_hash,
    worktree::ensure_workspace_git_exclude,
};
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

use crate::{
    db::{DaemonDb, PersistingAssetStore, WorkspaceDb},
    error::{DaemonError, Spec002ApiError},
    lock::{DirLockError, DirectoryLock, acquire_dir_lock},
    projects_db::WorkspaceListEntry,
};

/// Failure reason recorded when a write open reconciles runs left `Queued` or `Running` after a
/// daemon stopped without finishing them.
pub const ORPHANED_RUN_REASON: &str = "the daemon stopped while this run was active";

/// Maximum number of keys tracked in `warn_due` so repeated transient workspace errors never leak
/// memory across long daemon uptime.
const MAX_WARNED_KEYS: usize = 1_024;
/// Maximum grace window `evict_key_locked` waits for external `Arc<WorkspaceStore>` holders to
/// drop after `superseded` is cancelled before closing the pool (still serialized under `open_gate`).
const EVICT_DRAIN_ATTEMPTS: usize = 50;
const EVICT_DRAIN_STEP: std::time::Duration = std::time::Duration::from_millis(2);

fn warned_keys() -> &'static std::sync::Mutex<HashMap<String, std::time::Instant>> {
    static WARNED: std::sync::OnceLock<std::sync::Mutex<HashMap<String, std::time::Instant>>> =
        std::sync::OnceLock::new();
    WARNED.get_or_init(std::sync::Mutex::default)
}

/// Whether a failed read of `key` (a project or its folder) is due a warning: at most one a
/// minute for each, so a read repeated by the "Needs you" watch does not repeat it.
pub(crate) fn warn_due(key: &str) -> bool {
    let mut warned = crate::lock::lock_mutex(warned_keys());
    let now = std::time::Instant::now();
    let every = std::time::Duration::from_secs(60);
    let due = (warned.get(key)).is_none_or(|at| now.duration_since(*at) >= every);
    if due {
        if !warned.contains_key(key) && warned.len() >= MAX_WARNED_KEYS {
            warned.retain(|_, at| now.duration_since(*at) < every);
            if warned.len() >= MAX_WARNED_KEYS
                && let Some(oldest) = warned
                    .iter()
                    .min_by_key(|(_, at)| *at)
                    .map(|(k, _)| k.clone())
            {
                warned.remove(&oldest);
            }
        }
        warned.insert(key.to_owned(), now);
    }
    due
}

pub(crate) fn is_blank_or_relative_path(path: &Path) -> bool {
    path.as_os_str().is_empty()
        || path.to_str().is_some_and(|text| text.trim().is_empty())
        || !path.is_absolute()
}

async fn validate_workspace_subdir(path: &Path, label: &str) -> Result<(), DaemonError> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.file_type().is_symlink() => Err(DaemonError::Unprocessable(format!(
            "{label} '{}' must not be a symlink",
            path.display()
        ))),
        Ok(meta) if !meta.is_dir() => Err(DaemonError::Unprocessable(format!(
            "{label} '{}' exists and is not a directory",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(DaemonError::Unprocessable(format!(
            "cannot inspect {label} '{}': {err}",
            path.display()
        ))),
    }
}

fn has_workspace_store_component(path: &Path) -> bool {
    let store_name = OsStr::new(WORKSPACE_DIR_NAME);
    path.components().any(|component| match component {
        Component::Normal(name) => name == store_name,
        Component::Prefix(_) | Component::RootDir | Component::CurDir | Component::ParentDir => {
            false
        }
    })
}

/// Canonicalizes and validates `raw` as an explicit, existing directory that does not lie inside
/// a `.prometheon` store directory or Prometheon's data folder, and whose `.prometheon` and
/// `.prometheon/assets` entries are not symlinks or regular files.
pub async fn validate_workspace_dir(
    raw: &Path,
    data_dir: Option<&Path>,
) -> Result<WorkspacePaths, DaemonError> {
    if is_blank_or_relative_path(raw) {
        return Err(DaemonError::Unprocessable(format!(
            "workspace folder '{}' must be an explicit absolute directory path",
            raw.display()
        )));
    }
    let canonical = tokio::fs::canonicalize(raw).await.map_err(|err| {
        let reason = if err.kind() == std::io::ErrorKind::NotFound {
            "is missing"
        } else if err.kind() == std::io::ErrorKind::PermissionDenied {
            "is not writable or cannot be accessed"
        } else {
            "does not exist or cannot be accessed"
        };
        DaemonError::Unprocessable(format!(
            "workspace folder '{}' {reason}: {err}",
            raw.display()
        ))
    })?;
    let meta = tokio::fs::metadata(&canonical).await.map_err(|err| {
        DaemonError::Unprocessable(format!(
            "cannot inspect workspace folder '{}': {err}",
            canonical.display()
        ))
    })?;
    if !meta.is_dir() {
        return Err(DaemonError::Unprocessable(format!(
            "workspace path '{}' is not a directory",
            canonical.display()
        )));
    }
    if has_workspace_store_component(&canonical) {
        return Err(DaemonError::Unprocessable(format!(
            "workspace folder '{}' must not be inside a '{WORKSPACE_DIR_NAME}' store directory",
            canonical.display()
        )));
    }
    if let Some(app_data_dir) = data_dir
        && canonical.starts_with(app_data_dir)
    {
        return Err(DaemonError::Unprocessable(format!(
            "workspace folder '{}' must not be or lie inside Prometheon's data folder '{}'",
            canonical.display(),
            app_data_dir.display()
        )));
    }
    let workspace = WorkspacePaths::of(&canonical);
    validate_workspace_subdir(&workspace.root, "workspace store").await?;
    validate_workspace_subdir(&workspace.assets, "workspace assets directory").await?;
    Ok(workspace)
}

async fn store_db_is_regular_file(paths: &WorkspacePaths) -> bool {
    let Ok(root_meta) = tokio::fs::symlink_metadata(&paths.root).await else {
        return false;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return false;
    }
    tokio::fs::symlink_metadata(&paths.store_db)
        .await
        .is_ok_and(|meta| meta.file_type().is_file())
}

async fn lookup_blob_in_workspace(workspace_root: &Path, hash: &Blake3Hash) -> Option<PathBuf> {
    let workspace = WorkspacePaths::of(workspace_root);
    let blob_path = FsAssetStore::new(&workspace.assets).blob_path(hash).ok()?;
    let leaf_meta = tokio::fs::symlink_metadata(&blob_path).await.ok()?;
    if !leaf_meta.file_type().is_file() {
        return None;
    }
    let mut cursor = blob_path.parent();
    while let Some(dir) = cursor {
        let meta = tokio::fs::symlink_metadata(dir).await.ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
        if dir == workspace.root {
            return Some(blob_path);
        }
        cursor = dir.parent();
    }
    None
}

/// An open `<workspace>/.prometheon/` runtime store bundling SQLite (`store.db`),
/// content-addressed [`PersistingAssetStore`], and [`GitWorktreeDriver`].
///
/// Read opens (`lookup`) hold `dir_lock: None` and a SQLite read-only pool; write opens (`open`)
/// hold `dir_lock: Some(_)` and a read-write WAL pool with schema migrations applied.
pub struct WorkspaceStore {
    paths: WorkspacePaths,
    db: WorkspaceDb,
    asset_store: Arc<PersistingAssetStore>,
    worktree_driver: Arc<dyn WorktreeDriver>,
    dir_lock: Option<Arc<DirectoryLock>>,
    /// Held across every read-modify-write of `.prometheon/settings.json`, and across the store
    /// write that goes with it, so no two changes of the project settings interleave. One lock per
    /// settings file path for the whole daemon, so two stores briefly open on the same workspace
    /// (one evicted, still held by a request) share it too.
    settings_file: Arc<Mutex<()>>,
    /// Cancelled once this store is no longer the one the daemon hands out: another store
    /// replaced it in the cache (a read-only one upgraded for a write), or it was closed. A
    /// holder that keeps reading still can; one that follows live events (a session socket)
    /// ends, so its client reconnects to the store now open.
    superseded: CancellationToken,
}

impl WorkspaceStore {
    /// Cancelled once this store is replaced or closed (see `superseded`).
    #[must_use]
    pub fn superseded(&self) -> CancellationToken {
        self.superseded.clone()
    }

    /// Takes the lock of this workspace's project settings file (see `settings_file`).
    pub async fn lock_settings_file(&self) -> tokio::sync::OwnedMutexGuard<()> {
        Arc::clone(&self.settings_file).lock_owned().await
    }

    /// The same lock, only when it is free at once.
    pub fn try_lock_settings_file(&self) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        Arc::clone(&self.settings_file).try_lock_owned().ok()
    }

    #[must_use]
    pub fn paths(&self) -> &WorkspacePaths {
        &self.paths
    }

    #[must_use]
    pub fn db(&self) -> &WorkspaceDb {
        &self.db
    }

    #[must_use]
    pub fn asset_store(&self) -> &Arc<PersistingAssetStore> {
        &self.asset_store
    }

    #[must_use]
    pub fn worktree_driver(&self) -> &Arc<dyn WorktreeDriver> {
        &self.worktree_driver
    }

    /// Returns `true` when this store was opened for writing (holding the workspace directory lock
    /// and a read-write SQLite pool).
    #[must_use]
    pub fn is_writable(&self) -> bool {
        self.dir_lock.is_some()
    }

    async fn close(&self) {
        self.superseded.cancel();
        self.db.pool().close().await;
        if let Some(lock) = &self.dir_lock {
            let lock = Arc::clone(lock);
            let _ = tokio::task::spawn_blocking(move || lock.release()).await;
        }
    }
}

/// Strategy for [`WorkspaceStores::with_exclusive_closed`] when a workspace is already open or locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExclusiveClosedMode {
    /// Evicts any idle cached store (read-only or writable), blocks concurrent opens and
    /// `read_uncached` for the canonical root, and refuses if runs are active.
    EvictForMaintenance,
    /// Skips cleanly (returns `Ok(None)`) when a writable store is already cached, runs are
    /// active, or another process holds `.writer.lock`.
    SkipIfOpenOrLocked,
}

/// Context passed to the callback of [`WorkspaceStores::with_exclusive_closed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExclusiveClosedContext {
    /// `true` when acquiring `.writer.lock` replaced a stale `.writer.lock.owner` from a dead process.
    pub took_over_stale_lock: bool,
}

/// RAII guard pinning a workspace store open while `run_id` is active in this daemon.
pub struct ActiveWorkspaceRunGuard {
    active_runs: Arc<std::sync::RwLock<HashMap<RunId, PathBuf>>>,
    run_id: RunId,
}

impl Drop for ActiveWorkspaceRunGuard {
    fn drop(&mut self) {
        crate::lock::write_rwlock(&self.active_runs).remove(&self.run_id);
    }
}

fn classify_io_reason(err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        "folder is missing".to_owned()
    } else if err.kind() == std::io::ErrorKind::PermissionDenied
        || err.kind() == std::io::ErrorKind::ReadOnlyFilesystem
    {
        format!("folder is not writable ({err})")
    } else {
        err.to_string()
    }
}

// An Unprocessable here only comes from validate_workspace_dir; do not raise another one inside the open path.
fn unavailable_reason_on_open(err: &DaemonError) -> Option<String> {
    match err {
        DaemonError::Locked(DirLockError::AlreadyLocked { holder, .. }) => Some(match holder {
            Some(owner) => format!("in use by another Prometheon instance ({owner})"),
            None => "in use by another Prometheon instance".to_owned(),
        }),
        DaemonError::Locked(DirLockError::Io { source, .. }) => Some(classify_io_reason(source)),
        DaemonError::Io(io_err) | DaemonError::Contract(ContractError::Io(io_err)) => {
            Some(classify_io_reason(io_err))
        }
        DaemonError::Unprocessable(msg) | DaemonError::NewerStore(msg) => Some(msg.clone()),
        DaemonError::ReadOnlyStore => Some(
            "its saved data opens only for reading (check that you can write to the folder and \
             its .prometheon folder)"
                .to_owned(),
        ),
        DaemonError::Validation(_)
        | DaemonError::FieldValidation(_)
        | DaemonError::NotFound(_)
        | DaemonError::BadRequest(_)
        | DaemonError::Database(_)
        | DaemonError::Contract(
            ContractError::InvalidInput(_)
            | ContractError::Git(_)
            | ContractError::GitHookRejected { .. }
            | ContractError::GitSigningBlocked { .. }
            | ContractError::Cas(_)
            | ContractError::Harness(_)
            | ContractError::Database(_)
            | ContractError::Cancelled
            | ContractError::Other(_),
        )
        | DaemonError::Engine(_)
        | DaemonError::Serialization(_)
        | DaemonError::Conflict { .. }
        | DaemonError::MigrationFailed { .. }
        | DaemonError::DataDirLocked { .. }
        | DaemonError::Internal(_)
        | DaemonError::NonLoopbackBind(_) => None,
    }
}

/// Explains why a known workspace folder's store could not be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceUnavailable {
    pub root_path: PathBuf,
    pub reason: String,
}

impl WorkspaceUnavailable {
    /// Classifies a workspace open/validation error into a folder + reason pair naming whether
    /// the folder is in use by another Prometheon instance, not writable, or missing.
    #[must_use]
    pub fn from_error(root_path: &Path, err: &DaemonError) -> Self {
        Self {
            root_path: root_path.to_path_buf(),
            reason: unavailable_reason_on_open(err).unwrap_or_else(|| err.to_string()),
        }
    }

    #[must_use]
    pub fn outdated(root_path: &Path) -> Self {
        Self {
            root_path: root_path.to_path_buf(),
            reason:
                "this project's records need an upgrade: any change to the project upgrades them"
                    .to_owned(),
        }
    }

    /// Formats a human-readable message naming the workspace folder and the reason it could not
    /// be opened.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "Workspace folder '{}' is unavailable: {}",
            self.root_path.display(),
            self.reason
        )
    }

    /// Maps this unavailable workspace into a 409 Conflict [`Spec002ApiError`] with code
    /// `workspace_unavailable`.
    #[must_use]
    pub fn into_api_error(self) -> Spec002ApiError {
        Self::many_into_api_error(&[self])
    }

    /// Maps one or more unavailable workspaces into a single 409 Conflict [`Spec002ApiError`]
    /// with code `workspace_unavailable`.
    #[must_use]
    pub fn many_into_api_error(items: &[Self]) -> Spec002ApiError {
        let message = items
            .iter()
            .map(Self::message)
            .collect::<Vec<_>>()
            .join("; ");
        Spec002ApiError::conflict(
            message.clone(),
            vec![FieldValidationError {
                field: "root_path".to_owned(),
                code: "workspace_unavailable".to_owned(),
                message,
            }],
        )
    }
}

/// Maps workspace-open availability failures (lock contention, I/O errors, or folder validation
/// failures on open) to 409 Conflict (`workspace_unavailable`), passing all other errors through
/// unchanged.
#[must_use]
pub(crate) fn workspace_open_error(root_path: &Path, err: DaemonError) -> Spec002ApiError {
    match unavailable_reason_on_open(&err) {
        Some(reason) => WorkspaceUnavailable {
            root_path: root_path.to_path_buf(),
            reason,
        }
        .into_api_error(),
        None => err.into(),
    }
}

/// Outcome of scanning known workspaces for a record by ID, distinguishing genuine absence from
/// workspaces whose stores could not be opened.
pub(crate) enum WorkspaceSearch<T> {
    Found(T),
    NotFound,
    Unavailable(Vec<WorkspaceUnavailable>),
}

impl<T> WorkspaceSearch<T> {
    pub(crate) fn into_write_result(self, not_found_detail: String) -> Result<T, Spec002ApiError> {
        match self {
            Self::Found(value) => Ok(value),
            Self::Unavailable(items) => Err(WorkspaceUnavailable::many_into_api_error(&items)),
            Self::NotFound => Err(Spec002ApiError::not_found(not_found_detail)),
        }
    }
}

/// Read-path status of a known workspace folder without creating `.prometheon/` on uninitialized
/// or missing folders.
pub enum WorkspaceLookup {
    Unavailable(WorkspaceUnavailable),
    Uninitialized(WorkspacePaths),
    Outdated(WorkspacePaths),
    Open(Arc<WorkspaceStore>),
}

/// Lazily opened cache of [`WorkspaceStore`] handles keyed by canonical workspace root, sharing a
/// single [`SharedRepoLocks`] map across every workspace's [`GitWorktreeDriver`].
#[derive(Default)]
pub struct WorkspaceStores {
    stores: RwLock<BTreeMap<PathBuf, Arc<WorkspaceStore>>>,
    open_gate: Mutex<()>,
    /// In-memory reader/writer gate coordinating `read_uncached` (`.read().await`) against
    /// `with_exclusive_closed(EvictForMaintenance)` (`.write().await`). Lock order:
    /// `open_gate -> maintenance_gate`. Purely in-memory (no disk locks) so GETs stay read-only.
    maintenance_gate: RwLock<()>,
    repo_locks: SharedRepoLocks,
    data_dir: Option<PathBuf>,
    active_runs: Arc<std::sync::RwLock<HashMap<RunId, PathBuf>>>,
    /// The one Git configuration of every identity read and commit of the daemon's Git drivers
    /// (`DaemonConfig::git_config_global`).
    identity_env: IdentityEnv,
}

impl WorkspaceStores {
    #[must_use]
    pub fn new() -> Self {
        Self {
            stores: RwLock::new(BTreeMap::new()),
            open_gate: Mutex::new(()),
            maintenance_gate: RwLock::new(()),
            repo_locks: Arc::new(Mutex::new(HashMap::new())),
            data_dir: None,
            active_runs: Arc::new(std::sync::RwLock::new(HashMap::new())),
            identity_env: IdentityEnv::Process,
        }
    }

    /// The same stores whose Git drivers read and commit with `env`.
    #[must_use]
    pub fn with_identity_env(mut self, env: IdentityEnv) -> Self {
        self.identity_env = env;
        self
    }

    /// The Git configuration of every identity read and commit of the daemon's Git drivers.
    #[must_use]
    pub fn identity_env(&self) -> &IdentityEnv {
        &self.identity_env
    }

    #[must_use]
    pub fn with_data_dir(data_dir: PathBuf) -> Self {
        Self {
            data_dir: Some(data_dir),
            ..Self::new()
        }
    }

    #[must_use]
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// The per-repository locks every workspace's Git drivers share.
    #[must_use]
    pub fn repo_locks(&self) -> SharedRepoLocks {
        Arc::clone(&self.repo_locks)
    }

    pub(crate) fn has_active_runs(&self, workspace_root: &Path) -> bool {
        crate::lock::read_rwlock(&self.active_runs)
            .values()
            .any(|root| root == workspace_root)
    }

    pub(crate) fn active_run_ids(&self) -> HashSet<RunId> {
        crate::lock::read_rwlock(&self.active_runs)
            .keys()
            .cloned()
            .collect()
    }

    fn register_active_run(
        &self,
        run_id: RunId,
        workspace_root: PathBuf,
    ) -> ActiveWorkspaceRunGuard {
        crate::lock::write_rwlock(&self.active_runs).insert(run_id.clone(), workspace_root);
        ActiveWorkspaceRunGuard {
            active_runs: Arc::clone(&self.active_runs),
            run_id,
        }
    }

    /// Evicts any cached [`WorkspaceStore`] for `raw_root`, closing its SQLite pool and releasing
    /// its `<workspace>/.prometheon/` directory lock without touching files on disk.
    /// Never evicts a store while a run for that workspace is active.
    pub async fn evict(&self, raw_root: &Path) {
        let canonical = tokio::fs::canonicalize(raw_root).await.ok();
        let gate = self.open_gate.lock().await;
        self.evict_key_locked(&gate, raw_root).await;
        if let Some(canonical) = canonical
            && canonical != raw_root
        {
            self.evict_key_locked(&gate, &canonical).await;
        }
    }

    async fn evict_key(&self, key: &Path) -> bool {
        let gate = self.open_gate.lock().await;
        self.evict_key_locked(&gate, key).await
    }

    /// Evicts the store cached for `workspace` when its `store.db` is still missing once
    /// `open_gate` is held; `false` when the file is there. A caller that saw the file missing
    /// before taking the gate may have raced an `open` that created it: that store is in use
    /// and stays open.
    async fn evict_if_store_missing(&self, workspace: &WorkspacePaths) -> bool {
        let gate = self.open_gate.lock().await;
        if store_db_is_regular_file(workspace).await {
            return false;
        }
        self.evict_key_locked(&gate, &workspace.workspace_root)
            .await;
        true
    }

    /// Removes `key` from `self.stores` and closes its SQLite pool + directory lock while holding
    /// `self.open_gate` (preserving strict lock order `open_gate -> stores`), so concurrent `open`
    /// calls never observe a half-released `.writer.lock`.
    async fn evict_key_locked(&self, _gate: &tokio::sync::MutexGuard<'_, ()>, key: &Path) -> bool {
        let removed = {
            let mut cache = self.stores.write().await;
            let canonical = cache
                .get(key)
                .map_or(key, |store| store.paths.workspace_root.as_path());
            if self.has_active_runs(canonical) {
                tracing::warn!(
                    workspace = %canonical.display(),
                    "refusing to evict workspace store while a run is active"
                );
                return false;
            }
            cache.remove(key)
        };
        if let Some(store) = removed {
            store.superseded.cancel();
            // Give in-flight handlers/WS subscribers a brief window to release their Arc before
            // closing the pool while still serialized under `open_gate`.
            for _ in 0..EVICT_DRAIN_ATTEMPTS {
                if Arc::strong_count(&store) == 1 {
                    break;
                }
                tokio::time::sleep(EVICT_DRAIN_STEP).await;
            }
            store.close().await;
            true
        } else {
            false
        }
    }

    /// Removes `closed` from the cache when it is still the store cached under `key`, and frees
    /// its folder lock while holding `open_gate` (never releasing the lock under `stores.write`).
    async fn remove_closed(&self, key: &Path, closed: &Arc<WorkspaceStore>) {
        let gate = self.open_gate.lock().await;
        self.remove_closed_locked(&gate, key, closed).await;
    }

    async fn remove_closed_locked(
        &self,
        _gate: &tokio::sync::MutexGuard<'_, ()>,
        key: &Path,
        closed: &Arc<WorkspaceStore>,
    ) {
        let removed = {
            let mut cache = self.stores.write().await;
            match cache.get(key) {
                Some(cached) if Arc::ptr_eq(cached, closed) => cache.remove(key),
                Some(_) | None => None,
            }
        };
        if let Some(store) = removed {
            store.close().await;
        }
    }

    /// Runs `work` with exclusive closed ownership of `paths`: serialized under `open_gate`, with
    /// `.writer.lock` held for the duration of `work` and released inside `spawn_blocking` before
    /// `open_gate` is dropped. Under [`ExclusiveClosedMode::EvictForMaintenance`], any idle cached
    /// store is evicted and concurrent `open`/`open_readonly`/`read_uncached` calls block until
    /// `work` completes.
    pub(crate) async fn with_exclusive_closed<T, E, F, Fut>(
        &self,
        paths: &WorkspacePaths,
        mode: ExclusiveClosedMode,
        work: F,
    ) -> Result<Option<T>, E>
    where
        E: From<DaemonError>,
        F: FnOnce(ExclusiveClosedContext) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let gate = self.open_gate.lock().await;
        let canonical = &paths.workspace_root;
        if self.has_active_runs(canonical) {
            return match mode {
                ExclusiveClosedMode::SkipIfOpenOrLocked => Ok(None),
                ExclusiveClosedMode::EvictForMaintenance => Err(DaemonError::Conflict {
                    message: format!(
                        "Cannot maintain workspace '{}' while a run is active",
                        canonical.display()
                    ),
                    current_version: 0,
                }
                .into()),
            };
        }
        match mode {
            ExclusiveClosedMode::SkipIfOpenOrLocked => {
                let already_writable = self
                    .stores
                    .read()
                    .await
                    .get(canonical)
                    .is_some_and(|s| s.is_writable());
                if already_writable {
                    return Ok(None);
                }
            }
            ExclusiveClosedMode::EvictForMaintenance => {
                self.evict_key_locked(&gate, canonical).await;
            }
        }
        let _maint_write = if mode == ExclusiveClosedMode::EvictForMaintenance {
            Some(self.maintenance_gate.write().await)
        } else {
            None
        };
        let lock_dir = paths.root.clone();
        let dir_lock = match tokio::task::spawn_blocking(move || acquire_dir_lock(&lock_dir))
            .await
            .map_err(|err| {
                DaemonError::Internal(format!("workspace directory lock task failed: {err}"))
            })? {
            Ok(lock) => lock,
            Err(DirLockError::AlreadyLocked { .. })
                if mode == ExclusiveClosedMode::SkipIfOpenOrLocked =>
            {
                return Ok(None);
            }
            Err(err) => return Err(DaemonError::Locked(err).into()),
        };
        let ctx = ExclusiveClosedContext {
            took_over_stale_lock: dir_lock.took_over_stale(),
        };
        let outcome = work(ctx).await;
        let _ = tokio::task::spawn_blocking(move || dir_lock.release()).await;
        drop(_maint_write);
        drop(gate);
        outcome.map(Some)
    }

    async fn validate_or_evict(&self, raw_root: &Path) -> Result<WorkspacePaths, DaemonError> {
        match validate_workspace_dir(raw_root, self.data_dir.as_deref()).await {
            Ok(workspace) => Ok(workspace),
            Err(err) => {
                self.evict_key(raw_root).await;
                Err(err)
            }
        }
    }

    /// Opens (creating `<workspace>/.prometheon/store.db` if needed) and caches the writable store
    /// for `raw_root`, acquiring the directory lock on `<workspace>/.prometheon/`, pruning expired
    /// worktree leases, and marking any orphaned `Queued`/`Running` runs as `Failed` once per
    /// write open.
    pub async fn open(&self, raw_root: &Path) -> Result<Arc<WorkspaceStore>, DaemonError> {
        let workspace = self.validate_or_evict(raw_root).await?;
        self.open_writable(workspace).await
    }

    /// Opens the writable store for `raw_root` and atomically registers `run_id` as an active run
    /// of that workspace so the store cannot be evicted or closed until the returned guard drops.
    pub async fn open_for_run(
        &self,
        raw_root: &Path,
        run_id: RunId,
    ) -> Result<(Arc<WorkspaceStore>, ActiveWorkspaceRunGuard), DaemonError> {
        let workspace = self.validate_or_evict(raw_root).await?;
        loop {
            let store = self.open_writable(workspace.clone()).await?;
            let cache = self.stores.read().await;
            if cache
                .get(&workspace.workspace_root)
                .is_some_and(|cached| Arc::ptr_eq(cached, &store))
            {
                return Ok((
                    store,
                    self.register_active_run(run_id, workspace.workspace_root),
                ));
            }
        }
    }

    /// Read-only probe for a known workspace folder without touching the lock file or running
    /// migrations, and without evicting any store that has an active run.
    pub async fn lookup(&self, raw_root: &Path) -> Result<WorkspaceLookup, DaemonError> {
        let workspace = match self.validate_or_evict(raw_root).await {
            Ok(workspace) => workspace,
            Err(err) => {
                return Ok(WorkspaceLookup::Unavailable(
                    WorkspaceUnavailable::from_error(raw_root, &err),
                ));
            }
        };
        if !store_db_is_regular_file(&workspace).await {
            if self.has_active_runs(&workspace.workspace_root) {
                return Ok(WorkspaceLookup::Unavailable(WorkspaceUnavailable {
                    root_path: workspace.workspace_root,
                    reason: "workspace store is temporarily unavailable while a run is active"
                        .to_owned(),
                }));
            }
            if self.evict_if_store_missing(&workspace).await {
                return Ok(WorkspaceLookup::Uninitialized(workspace));
            }
        }
        let root = workspace.workspace_root.clone();
        match self.open_readonly(workspace.clone()).await {
            Ok(Some(store)) => Ok(WorkspaceLookup::Open(store)),
            Ok(None) => Ok(WorkspaceLookup::Outdated(workspace)),
            Err(err) => {
                if warn_due(&root.to_string_lossy()) {
                    tracing::warn!(workspace = %root.display(), error = %err, "failed to open workspace store; marking workspace unavailable");
                }
                Ok(WorkspaceLookup::Unavailable(
                    WorkspaceUnavailable::from_error(&root, &err),
                ))
            }
        }
    }

    /// The current store of `raw_root` opened read-only for one look and left out of the cache:
    /// no folder lock, nothing evicted, and its pool is the caller's to close once the look is
    /// done. `None` for a folder that is invalid, uninitialized, outdated or cannot be read.
    pub async fn read_uncached(&self, raw_root: &Path) -> Option<Arc<WorkspaceStore>> {
        let workspace = validate_workspace_dir(raw_root, self.data_dir.as_deref())
            .await
            .ok()?;
        // Hold shared in-memory read lock across existence check + SQLite connect so exclusive
        // maintenance (e.g. backup restore) cannot delete `-wal`/`-shm` or replace `store.db`
        // mid-connect; uses zero disk locks (preserving Strict GET Rule).
        let _maint_read = self.maintenance_gate.read().await;
        if !store_db_is_regular_file(&workspace).await {
            return None;
        }
        let db = WorkspaceDb::connect_readonly(&workspace.store_db)
            .await
            .ok()??;
        Some(self.build_store(workspace, db, None))
    }

    /// Closes the writable store cached for `root` and frees its folder lock once nothing but
    /// the cache holds it and no run of the workspace is active. `false` while it is in use;
    /// `true` when no writable store of `root` is cached any more.
    pub async fn release_unused(&self, root: &Path) -> bool {
        let _gate = self.open_gate.lock().await;
        let removed = {
            let mut cache = self.stores.write().await;
            match cache.get(root) {
                Some(store) if store.is_writable() => {
                    // Under the cache's lock no one can take another handle of it.
                    if Arc::strong_count(store) > 1 || self.has_active_runs(root) {
                        return false;
                    }
                    cache.remove(root)
                }
                Some(_) | None => None,
            }
        };
        if let Some(store) = removed {
            store.close().await;
        }
        true
    }

    /// Like [`Self::lookup`], except when `upgrade_outdated` is `true` an [`WorkspaceLookup::Outdated`]
    /// store is opened for writing (upgrading its schema) so write-side searches can proceed.
    pub async fn lookup_for_write_search(
        &self,
        raw_root: &Path,
    ) -> Result<WorkspaceLookup, DaemonError> {
        match self.lookup(raw_root).await? {
            WorkspaceLookup::Outdated(paths) => match self.open(&paths.workspace_root).await {
                Ok(store) => Ok(WorkspaceLookup::Open(store)),
                Err(err) => Ok(WorkspaceLookup::Unavailable(
                    WorkspaceUnavailable::from_error(&paths.workspace_root, &err),
                )),
            },
            other @ (WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Open(_)) => Ok(other),
        }
    }

    /// Scans all known workspaces in `daemon_db`, opening outdated stores for writing when
    /// `for_write` is `true`, and returns the first match or all unavailable workspaces. With
    /// `for_write`, the store a match carries can always be written: a match found in a
    /// read-only store (how every store opens after a start, through a read) is looked up again
    /// in the store opened for writing, so only the workspace that holds it takes its lock.
    pub(crate) async fn search<T, F, Fut>(
        &self,
        daemon_db: &DaemonDb,
        for_write: bool,
        mut probe: F,
    ) -> Result<WorkspaceSearch<T>, Spec002ApiError>
    where
        F: FnMut(WorkspaceListEntry, Arc<WorkspaceStore>) -> Fut,
        Fut: Future<Output = Result<Option<T>, Spec002ApiError>>,
    {
        let mut unavailable = Vec::new();
        for entry in daemon_db.list_workspaces().await? {
            let lookup = if for_write {
                self.lookup_for_write_search(&entry.root_path).await?
            } else {
                self.lookup(&entry.root_path).await?
            };
            match lookup {
                WorkspaceLookup::Open(store) => {
                    // A store written by a newer Prometheon is read-only: it is no target for a
                    // write, and a probe that fails on its schema makes only it unavailable.
                    let newer = store.db().newer_store().map(|reason| WorkspaceUnavailable {
                        root_path: store.paths().workspace_root.clone(),
                        reason: reason.to_owned(),
                    });
                    match (newer, for_write) {
                        (Some(newer), true) => unavailable.push(newer),
                        (None, true) if !store.is_writable() => {
                            let upgraded = self.probe_writable(entry, store, &mut probe);
                            match Box::pin(upgraded).await? {
                                Ok(Some(found)) => return Ok(WorkspaceSearch::Found(found)),
                                Ok(None) => {}
                                Err(reason) => unavailable.push(reason),
                            }
                        }
                        (newer, _) => match (probe(entry, store).await, newer) {
                            (Ok(Some(found)), _) => return Ok(WorkspaceSearch::Found(found)),
                            (Ok(None), _) => {}
                            (Err(_), Some(newer)) => unavailable.push(newer),
                            (Err(err), None) => return Err(err),
                        },
                    }
                }
                WorkspaceLookup::Unavailable(reason) => unavailable.push(reason),
                WorkspaceLookup::Outdated(paths) => {
                    unavailable.push(WorkspaceUnavailable::outdated(&paths.workspace_root));
                }
                WorkspaceLookup::Uninitialized(_) => {}
            }
        }
        Ok(if unavailable.is_empty() {
            WorkspaceSearch::NotFound
        } else {
            WorkspaceSearch::Unavailable(unavailable)
        })
    }

    /// A write search's probe of `entry`, whose `store` is read-only: a match is looked up again
    /// in the store opened for writing (taking its folder lock), so the match carries a store a
    /// write can go through. `Err` names why the workspace could not be opened for writing.
    async fn probe_writable<T, F, Fut>(
        &self,
        entry: WorkspaceListEntry,
        store: Arc<WorkspaceStore>,
        probe: &mut F,
    ) -> Result<Result<Option<T>, WorkspaceUnavailable>, Spec002ApiError>
    where
        F: FnMut(WorkspaceListEntry, Arc<WorkspaceStore>) -> Fut,
        Fut: Future<Output = Result<Option<T>, Spec002ApiError>>,
    {
        let root = entry.root_path.clone();
        if probe(entry.clone(), store).await?.is_none() {
            return Ok(Ok(None));
        }
        match self.open(&root).await {
            Ok(writable) => probe(entry, writable).await.map(Ok),
            Err(err) => Ok(Err(WorkspaceUnavailable::from_error(&root, &err))),
        }
    }

    fn build_store(
        &self,
        workspace: WorkspacePaths,
        db: WorkspaceDb,
        dir_lock: Option<DirectoryLock>,
    ) -> Arc<WorkspaceStore> {
        let asset_store = PersistingAssetStore::new(&workspace.assets, db.clone());
        let asset_store = Arc::new(asset_store.with_limit_from(self.data_dir.clone()));
        let worktree_driver: Arc<dyn WorktreeDriver> = Arc::new(
            GitWorktreeDriver::with_repo_locks(
                db.pool().clone(),
                Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                Arc::clone(&self.repo_locks),
            )
            .with_identity_env(self.identity_env.clone()),
        );
        let settings_file = crate::stored_files::settings_path_lock(&workspace.settings_file);
        Arc::new(WorkspaceStore {
            paths: workspace,
            db,
            asset_store,
            worktree_driver,
            dir_lock: dir_lock.map(Arc::new),
            settings_file,
            superseded: CancellationToken::new(),
        })
    }

    /// Caches `store` for its workspace; a store it replaces is told it was superseded (its
    /// pool stays open for whoever still reads through it).
    async fn cache_store(&self, store: &Arc<WorkspaceStore>) {
        let replaced = self
            .stores
            .write()
            .await
            .insert(store.paths.workspace_root.clone(), Arc::clone(store));
        if let Some(old) = replaced.filter(|old| !Arc::ptr_eq(old, store)) {
            old.superseded.cancel();
        }
    }

    async fn try_reuse_cached(
        &self,
        workspace: &WorkspacePaths,
        for_write: bool,
        gate: Option<&tokio::sync::MutexGuard<'_, ()>>,
    ) -> Result<Option<Arc<WorkspaceStore>>, DaemonError> {
        let Some(existing) = self
            .stores
            .read()
            .await
            .get(&workspace.workspace_root)
            .cloned()
        else {
            return Ok(None);
        };
        // A store whose pool was closed is never handed out again: it leaves the cache (freeing
        // its folder lock) and the caller opens a fresh one.
        if existing.db.pool().is_closed() {
            if let Some(gate) = gate {
                self.remove_closed_locked(gate, &workspace.workspace_root, &existing)
                    .await;
            }
            return Ok(None);
        }
        if !store_db_is_regular_file(workspace).await {
            if self.has_active_runs(&workspace.workspace_root) {
                return Err(DaemonError::Unprocessable(format!(
                    "workspace store '{}' is temporarily unavailable while a run is active",
                    workspace.workspace_root.display()
                )));
            }
            if let Some(gate) = gate {
                self.evict_key_locked(gate, &workspace.workspace_root).await;
            }
            return Ok(None);
        }
        if existing.is_writable() || !for_write {
            return Ok(Some(existing));
        }
        // An upgrade to writing leaves the read-only store cached (and its pool open) until the
        // writable one replaces it in one insert: a request still reading through it finishes,
        // and its pool closes once the last holder drops it. It holds no folder lock. The insert
        // marks it superseded, so a live session socket on it ends and its client reconnects.
        Ok(None)
    }

    async fn open_readonly(
        &self,
        workspace: WorkspacePaths,
    ) -> Result<Option<Arc<WorkspaceStore>>, DaemonError> {
        if let Some(existing) = self.try_reuse_cached(&workspace, false, None).await? {
            return Ok(Some(existing));
        }
        let guard = self.open_gate.lock().await;
        if let Some(existing) = self
            .try_reuse_cached(&workspace, false, Some(&guard))
            .await?
        {
            return Ok(Some(existing));
        }
        let db = match WorkspaceDb::connect_readonly(&workspace.store_db).await {
            Ok(Some(db)) => db,
            Ok(None) => return Ok(None),
            Err(err) => {
                if tokio::fs::metadata(&workspace.root)
                    .await
                    .is_ok_and(|m| m.permissions().readonly())
                {
                    return Err(DaemonError::Io(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!("'{}' is read-only", workspace.root.display()),
                    )));
                }
                return Err(err);
            }
        };
        let store = self.build_store(workspace, db, None);
        self.cache_store(&store).await;
        Ok(Some(store))
    }

    async fn open_writable(
        &self,
        workspace: WorkspacePaths,
    ) -> Result<Arc<WorkspaceStore>, DaemonError> {
        if let Some(existing) = self.try_reuse_cached(&workspace, true, None).await? {
            return Ok(existing);
        }
        let guard = self.open_gate.lock().await;
        if let Some(existing) = self
            .try_reuse_cached(&workspace, true, Some(&guard))
            .await?
        {
            return Ok(existing);
        }
        ensure_workspace_git_exclude(&workspace.workspace_root).await?;
        let lock_dir = workspace.root.clone();
        let dir_lock = tokio::task::spawn_blocking(move || acquire_dir_lock(&lock_dir))
            .await
            .map_err(|err| {
                DaemonError::Internal(format!("workspace directory lock task failed: {err}"))
            })??;
        let db = match WorkspaceDb::connect(&workspace.store_db).await {
            Ok(db) => db,
            Err(err) => {
                let _ = tokio::task::spawn_blocking(move || dir_lock.release()).await;
                return Err(err);
            }
        };
        let store = self.build_store(workspace.clone(), db, Some(dir_lock));
        if let Err(err) = store.worktree_driver.prune_expired_leases().await {
            store.close().await;
            return Err(DaemonError::Contract(err));
        }
        let live = self.active_run_ids();
        let orphans = store
            .db
            .fail_orphaned_runs(&live, ORPHANED_RUN_REASON)
            .await;
        let interrupted = match orphans {
            Ok(failed) => {
                // The documents, art reference and reviewer media copies a stopped daemon left behind.
                for run in &failed {
                    crate::session_storage::remove_run_docs(&workspace, run).await;
                    crate::run_art::remove_run_art(&workspace, run).await;
                    crate::run_media::remove_run_media(&workspace, run).await;
                }
                crate::run_art::sweep_leftover_run_art(&workspace, &live).await;
                crate::run_media::sweep_leftover_run_media(&workspace, &live).await;
                (store.db)
                    .fail_interrupted_checkpoints(&live, ORPHANED_RUN_REASON)
                    .await
            }
            Err(err) => Err(err),
        };
        if let Err(err) = interrupted {
            store.close().await;
            return Err(err);
        }
        self.cache_store(&store).await;
        Ok(store)
    }

    /// The daemon's start-up step, before it serves a request: every known workspace whose
    /// store is current is opened for writing once, under its folder lock, to mark the
    /// session checkpoints a stopped daemon left running (no run is live yet) as failed, with
    /// their turns. The store is closed again, so stores still open lazily; missing,
    /// unavailable and outdated stores are left as they are.
    pub async fn recover_at_boot(&self, daemon_db: &DaemonDb) {
        let known = match daemon_db.list_workspaces().await {
            Ok(known) => known,
            Err(err) => {
                tracing::warn!(error = %err, "could not list workspaces to recover");
                return;
            }
        };
        for entry in known {
            let Ok(WorkspaceLookup::Open(store)) = self.lookup(&entry.root_path).await else {
                continue;
            };
            let paths = store.paths.clone();
            drop(store);
            self.evict(&paths.workspace_root).await;
            if let Err(err) = fail_interrupted_once(&paths).await {
                let root = paths.workspace_root.display();
                tracing::warn!(workspace = %root, error = %err, "workspace not recovered");
            }
        }
    }

    /// The daemon's start-up pass, in the background once it listens: each of `known` whose
    /// store is older than this Prometheon, or whose cleaning of old texts is not finished, is
    /// opened for writing once, one at a time (that upgrades it and cleans its old texts, so it
    /// reads again before its first write), then closed so stores still open lazily. A folder
    /// that is missing or whose lock another process holds is skipped with a log line; its next
    /// write open upgrades it. Stops before the next workspace once `stop` is cancelled.
    pub async fn upgrade_at_boot(&self, known: Vec<WorkspaceListEntry>, stop: &CancellationToken) {
        for entry in known {
            if stop.is_cancelled() {
                return;
            }
            let root = entry.root_path.as_path();
            let due = match validate_workspace_dir(root, self.data_dir.as_deref()).await {
                Ok(workspace) if store_db_is_regular_file(&workspace).await => {
                    match WorkspaceDb::connect_readonly(&workspace.store_db).await {
                        Ok(None) => Ok(true),
                        Ok(Some(db)) => {
                            let due = db.newer_store().is_none()
                                && crate::old_text_scrub::pending(db.pool()).await;
                            db.pool().close().await;
                            Ok(due)
                        }
                        Err(err) => Err(err),
                    }
                }
                Ok(_) => Ok(false),
                Err(err) => Err(err),
            };
            let opened = match due {
                Ok(true) => self.open(root).await.map(Some),
                Ok(false) => Ok(None),
                Err(err) => Err(err),
            };
            match opened {
                Ok(Some(store)) => {
                    let key = store.paths.workspace_root.clone();
                    drop(store);
                    self.release_unused(&key).await;
                }
                Ok(None) => {}
                Err(err) => tracing::warn!(
                    workspace = %root.display(),
                    error = %err,
                    "workspace store not upgraded at start; its next write upgrades it"
                ),
            }
        }
    }

    /// Returns snapshots of all currently cached stores whose `store.db` is still present on disk.
    pub async fn open_stores_snapshot(&self) -> Vec<Arc<WorkspaceStore>> {
        let candidates: Vec<Arc<WorkspaceStore>> = {
            let cache = self.stores.read().await;
            cache.values().cloned().collect()
        };
        let mut live = Vec::with_capacity(candidates.len());
        for store in candidates {
            if store.db.pool().is_closed() {
                let root = store.paths.workspace_root.clone();
                self.remove_closed(&root, &store).await;
            } else if store_db_is_regular_file(&store.paths).await {
                live.push(store);
            } else if !self.has_active_runs(&store.paths.workspace_root) {
                self.evict_if_store_missing(&store.paths).await;
            }
        }
        live
    }

    /// Resolves a content-addressed asset blob and its optional persisted metadata across cached
    /// stores and the workspace list in `daemon_db`, opening existing workspace stores lazily.
    pub async fn resolve_asset(
        &self,
        daemon_db: &DaemonDb,
        hash: &Blake3Hash,
    ) -> Result<(PathBuf, Option<AssetHandle>), DaemonError> {
        let valid_hash = validate_blake3_hash(hash)?;
        let not_found = || {
            DaemonError::Contract(ContractError::Cas(format!(
                "asset blob not found: {valid_hash}"
            )))
        };

        let mut checked = BTreeSet::new();
        for store in self.open_stores_snapshot().await {
            let root = store.paths.workspace_root.clone();
            if let Some(blob_path) = lookup_blob_in_workspace(&root, hash).await {
                let metadata = store.db.get_asset_metadata(hash).await?;
                return Ok((blob_path, metadata));
            }
            checked.insert(root);
        }

        for entry in daemon_db
            .list_workspaces()
            .await
            .map_err(|err| DaemonError::Database(err.to_string()))?
        {
            let Ok(workspace) =
                validate_workspace_dir(&entry.root_path, self.data_dir.as_deref()).await
            else {
                continue;
            };
            if !checked.insert(workspace.workspace_root.clone()) {
                continue;
            }
            if let Some(blob_path) = lookup_blob_in_workspace(&workspace.workspace_root, hash).await
            {
                let metadata = match self.lookup(&workspace.workspace_root).await? {
                    WorkspaceLookup::Open(store) => store.db.get_asset_metadata(hash).await?,
                    WorkspaceLookup::Unavailable(_)
                    | WorkspaceLookup::Uninitialized(_)
                    | WorkspaceLookup::Outdated(_) => None,
                };
                return Ok((blob_path, metadata));
            }
        }

        Err(not_found())
    }

    /// Closes every cached workspace SQLite pool and releases every workspace directory lock,
    /// serialized under `open_gate` so concurrent opens never race a half-released lock.
    pub async fn close_all(&self) {
        let _gate = self.open_gate.lock().await;
        let drained: Vec<Arc<WorkspaceStore>> = {
            let mut cache = self.stores.write().await;
            std::mem::take(&mut *cache).into_values().collect()
        };
        for store in drained {
            store.close().await;
        }
    }
}

/// Opens the store at `paths` for writing under its folder lock, fails its interrupted
/// session checkpoints, then closes it and frees the lock.
async fn fail_interrupted_once(paths: &WorkspacePaths) -> Result<(), DaemonError> {
    let lock_dir = paths.root.clone();
    let lock = tokio::task::spawn_blocking(move || acquire_dir_lock(&lock_dir))
        .await
        .map_err(|err| {
            DaemonError::Internal(format!("workspace directory lock task failed: {err}"))
        })??;
    let swept = match WorkspaceDb::connect(&paths.store_db).await {
        Ok(db) => {
            let none = HashSet::new();
            let swept = db
                .fail_interrupted_checkpoints(&none, ORPHANED_RUN_REASON)
                .await;
            db.pool().close().await;
            swept
        }
        Err(err) => Err(err),
    };
    let _ = tokio::task::spawn_blocking(move || lock.release()).await;
    swept
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn workspace_open_error_maps_only_availability_errors_to_409() {
        let root = Path::new("/tmp/ws");
        let cases = [
            (
                DaemonError::Locked(DirLockError::AlreadyLocked {
                    dir: root.join(".prometheon"),
                    holder: None,
                }),
                StatusCode::CONFLICT,
            ),
            (
                DaemonError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "denied",
                )),
                StatusCode::CONFLICT,
            ),
            (
                DaemonError::Unprocessable("workspace folder '/tmp/ws' is missing".to_owned()),
                StatusCode::CONFLICT,
            ),
            (
                DaemonError::Database("migration failed".to_owned()),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (
                DaemonError::Contract(ContractError::Git("git error".to_owned())),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (
                DaemonError::Internal("bug".to_owned()),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
        ];
        for (err, expected) in cases {
            let api = workspace_open_error(root, err);
            assert_eq!(api.0.status, expected.as_u16());
            assert_eq!(
                api.0
                    .fields
                    .iter()
                    .any(|f| f.code == "workspace_unavailable"),
                expected == StatusCode::CONFLICT
            );
        }
        assert_eq!(
            WorkspaceUnavailable::outdated(root).reason,
            "this project's records need an upgrade: any change to the project upgrades them"
        );
    }

    #[tokio::test]
    async fn search_counts_a_newer_store_as_unavailable_instead_of_failing()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let db = DaemonDb::connect(&tmp.path().join("data")).await?;
        let ws_dir = tokio::fs::canonicalize(tmp.path()).await?.join("ws");
        let paths = WorkspacePaths::of(&ws_dir);
        std::fs::create_dir_all(&paths.root)?;
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&paths.store_db)
            .create_if_missing(true);
        let pool = sqlx::SqlitePool::connect_with(options).await?;
        sqlx::raw_sql("CREATE TABLE t (x); PRAGMA user_version = 99;")
            .execute(&pool)
            .await?;
        pool.close().await;
        db.ensure_workspace_registered(&ws_dir).await?;
        let stores = WorkspaceStores::new();
        for for_write in [false, true] {
            let found = stores
                .search(&db, for_write, |_, store| async move {
                    let missing = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sessions")
                        .fetch_one(store.db().pool())
                        .await;
                    missing
                        .map(Some)
                        .map_err(|err| Spec002ApiError::internal(err.to_string()))
                })
                .await
                .map_err(|err| format!("{err:?}"))?;
            let WorkspaceSearch::Unavailable(items) = found else {
                return Err(format!("expected unavailable (for_write={for_write})").into());
            };
            assert!(items[0].reason.contains("schema 99"), "{:?}", items[0]);
        }
        Ok(())
    }

    /// POOL-01: a request still reading through the read-only store when another one upgrades
    /// the workspace to writing keeps a working pool, and a cached store whose pool was closed
    /// is never handed out again: the next open reopens it, and a write through it succeeds.
    #[tokio::test]
    async fn an_upgrade_or_a_closed_pool_never_hands_out_a_closed_store()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws_dir = tokio::fs::canonicalize(tmp.path()).await?;
        let stores = WorkspaceStores::new();
        drop(stores.open(&ws_dir).await?);
        stores.evict(&ws_dir).await;
        let WorkspaceLookup::Open(read) = stores.lookup(&ws_dir).await? else {
            return Err("the store did not open for reading".into());
        };
        assert!(!read.is_writable());

        let write = stores.open(&ws_dir).await?;
        assert!(write.is_writable());
        read.db().list_sessions(None).await?;
        let WorkspaceLookup::Open(cached) = stores.lookup(&ws_dir).await? else {
            return Err("the store is not cached".into());
        };
        assert!(
            Arc::ptr_eq(&cached, &write),
            "the upgrade swapped the cache"
        );
        drop((read, cached));

        // A closed writable store: the next write open reopens it (its folder lock freed first).
        write.db().pool().close().await;
        let reopened = stores.open(&ws_dir).await?;
        assert!(!Arc::ptr_eq(&reopened, &write));
        sqlx::query("CREATE TABLE pool01_probe (x INTEGER)")
            .execute(reopened.db().pool())
            .await?;
        drop((write, reopened));

        // A closed read-only store: the next read reopens it.
        stores.evict(&ws_dir).await;
        let WorkspaceLookup::Open(read) = stores.lookup(&ws_dir).await? else {
            return Err("the store did not open for reading".into());
        };
        read.db().pool().close().await;
        let WorkspaceLookup::Open(again) = stores.lookup(&ws_dir).await? else {
            return Err("the store did not reopen for reading".into());
        };
        sqlx::query("SELECT x FROM pool01_probe")
            .fetch_all(again.db().pool())
            .await?;
        drop((read, again));
        let written = stores.open(&ws_dir).await?;
        sqlx::query("INSERT INTO pool01_probe (x) VALUES (1)")
            .execute(written.db().pool())
            .await?;
        Ok(())
    }

    /// A look (a background sweep) that found no `store.db` just before an `open` created it
    /// keeps the store that open handed out: closing it failed the work writing through it
    /// with "a closed pool". A store whose file is really gone is still evicted.
    #[tokio::test]
    async fn a_store_opened_after_a_look_found_none_stays_open()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws_dir = tokio::fs::canonicalize(tmp.path()).await?;
        let paths = WorkspacePaths::of(&ws_dir);
        let stores = WorkspaceStores::new();
        assert!(!store_db_is_regular_file(&paths).await, "the look's check");
        let store = stores.open(&ws_dir).await?;
        assert!(!stores.evict_if_store_missing(&paths).await, "its eviction");
        assert!(!store.db().pool().is_closed());
        let WorkspaceLookup::Open(cached) = stores.lookup(&ws_dir).await? else {
            return Err("the opened store is not cached".into());
        };
        assert!(Arc::ptr_eq(&cached, &store));
        drop(cached);

        tokio::fs::remove_file(&paths.store_db).await?;
        assert!(stores.evict_if_store_missing(&paths).await);
        assert!(store.db().pool().is_closed());
        Ok(())
    }

    #[tokio::test]
    async fn active_run_prevents_eviction_on_evict_lookup_and_snapshot()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws_dir = tokio::fs::canonicalize(tmp.path()).await?;
        let paths = WorkspacePaths::of(&ws_dir);
        let stores = WorkspaceStores::new();

        let (store, run_guard) = stores
            .open_for_run(&ws_dir, RunId::from("run-active-pin"))
            .await?;
        assert!(store.is_writable());
        assert!(acquire_dir_lock(&paths.root).is_err());

        // Direct eviction must not close the pool or release the directory lock.
        stores.evict(&ws_dir).await;
        assert!(!store.db().pool().is_closed());
        assert!(acquire_dir_lock(&paths.root).is_err());

        // Transiently missing store.db during lookup and snapshot must report Unavailable without
        // evicting or closing the active run's store.
        let hidden_db = paths.root.join("store.db.hidden");
        tokio::fs::rename(&paths.store_db, &hidden_db).await?;
        let lookup_res = stores.lookup(&ws_dir).await?;
        assert!(matches!(lookup_res, WorkspaceLookup::Unavailable(_)));
        assert!(stores.open_stores_snapshot().await.is_empty());
        assert!(!store.db().pool().is_closed());
        assert!(acquire_dir_lock(&paths.root).is_err());
        tokio::fs::rename(&hidden_db, &paths.store_db).await?;

        assert_eq!(stores.open_stores_snapshot().await.len(), 1);

        // Once the active run guard drops, eviction closes the pool and releases the lock.
        drop(run_guard);
        stores.evict(&ws_dir).await;
        assert!(store.db().pool().is_closed());
        drop(acquire_dir_lock(&paths.root)?);
        Ok(())
    }

    /// RT-01: Concurrent `open` + `evict` cycles must never fail with self-contention `AlreadyLocked`
    /// or hang when another task briefly holds a cloned `Arc<WorkspaceStore>`.
    #[tokio::test]
    async fn concurrent_open_and_evict_never_contends_on_own_directory_lock()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws_dir = tokio::fs::canonicalize(tmp.path()).await?;
        let stores = Arc::new(WorkspaceStores::new());
        drop(stores.open(&ws_dir).await?);

        let opener_stores = Arc::clone(&stores);
        let opener_dir = ws_dir.clone();
        let opener = tokio::spawn(async move {
            for _ in 0..25 {
                let store = opener_stores.open(&opener_dir).await?;
                let _ = store.db().list_sessions(None).await;
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            Ok::<(), DaemonError>(())
        });

        let evictor_stores = Arc::clone(&stores);
        let evictor_dir = ws_dir.clone();
        let evictor = tokio::spawn(async move {
            for _ in 0..25 {
                evictor_stores.evict(&evictor_dir).await;
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        });

        let (open_res, evict_res) =
            tokio::time::timeout(std::time::Duration::from_secs(15), async {
                tokio::join!(opener, evictor)
            })
            .await?;
        open_res??;
        evict_res?;
        stores.close_all().await;
        Ok(())
    }

    /// RT-02: `with_exclusive_closed` serializes behind `open_gate`, evicting idle stores and
    /// blocking concurrent `open`/`lookup`/`read_uncached` until maintenance finishes.
    #[tokio::test]
    async fn with_exclusive_closed_serializes_concurrent_opens_and_uncached_reads()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws_dir = tokio::fs::canonicalize(tmp.path()).await?;
        let paths = WorkspacePaths::of(&ws_dir);
        let stores = Arc::new(WorkspaceStores::new());
        drop(stores.open(&ws_dir).await?);

        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let entered_task = Arc::clone(&entered);
        let release_task = Arc::clone(&release);
        let maint_stores = Arc::clone(&stores);
        let maint_paths = paths.clone();
        let maint = tokio::spawn(async move {
            maint_stores
                .with_exclusive_closed(
                    &maint_paths,
                    ExclusiveClosedMode::EvictForMaintenance,
                    |_| async move {
                        entered_task.notify_one();
                        release_task.notified().await;
                        Ok::<_, DaemonError>(())
                    },
                )
                .await
        });

        entered.notified().await;
        // Concurrent open and read_uncached must wait until maintenance finishes (never 409).
        let open_stores = Arc::clone(&stores);
        let open_dir = ws_dir.clone();
        let open_fut = tokio::spawn(async move { open_stores.open(&open_dir).await });
        let uncached_stores = Arc::clone(&stores);
        let uncached_dir = ws_dir.clone();
        let uncached_fut =
            tokio::spawn(async move { uncached_stores.read_uncached(&uncached_dir).await });

        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        assert!(
            !open_fut.is_finished(),
            "open must wait during exclusive maintenance"
        );
        assert!(
            !uncached_fut.is_finished(),
            "read_uncached must wait during exclusive maintenance"
        );

        release.notify_one();
        assert_eq!(maint.await??, Some(()));
        let opened = open_fut.await??;
        assert!(opened.is_writable());
        let uncached = uncached_fut.await?;
        assert!(uncached.is_some());
        drop((opened, uncached));
        stores.close_all().await;
        Ok(())
    }

    #[test]
    fn warn_due_map_stays_bounded_at_max_warned_keys() {
        for i in 0..(MAX_WARNED_KEYS + 128) {
            let _ = warn_due(&format!("test-warn-bound-{i}"));
        }
        let len = crate::lock::lock_mutex(warned_keys()).len();
        assert!(
            len <= MAX_WARNED_KEYS,
            "WARNED cache grew past cap: {len} > {MAX_WARNED_KEYS}"
        );
    }
}

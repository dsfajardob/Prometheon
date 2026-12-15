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
    FsAssetStore, GitWorktreeDriver, SharedRepoLocks, validate_blake3_hash,
    worktree::ensure_workspace_git_exclude,
};
use tokio::sync::{Mutex, RwLock};

use crate::{
    db::{DaemonDb, PersistingAssetStore, WorkspaceDb},
    error::{DaemonError, Spec002ApiError},
    lock::{
        DirLockError, DirectoryLock, LOCK_FILE_NAME, LOCK_OWNER_FILE_NAME, LockOwner,
        acquire_dir_lock,
    },
};

/// Failure reason recorded when a write open reconciles runs left `Queued` or `Running` after a
/// daemon stopped without finishing them.
pub const ORPHANED_RUN_REASON: &str = "the daemon stopped while this run was active";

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
    dir_lock: Option<DirectoryLock>,
}

impl WorkspaceStore {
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
        self.db.pool().close().await;
        if let Some(lock) = &self.dir_lock {
            lock.release();
        }
    }
}

/// RAII guard pinning a workspace store open while `run_id` is active in this daemon.
pub struct ActiveWorkspaceRunGuard {
    active_runs: Arc<std::sync::RwLock<HashMap<RunId, PathBuf>>>,
    run_id: RunId,
}

impl Drop for ActiveWorkspaceRunGuard {
    fn drop(&mut self) {
        self.active_runs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.run_id);
    }
}

fn probe_dir_lock_held(dir: &Path) -> Result<(), DirLockError> {
    let lock_path = dir.join(LOCK_FILE_NAME);
    let file = match std::fs::OpenOptions::new().read(true).open(&lock_path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(DirLockError::Io { path: lock_path, source }),
    };
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = file.unlock();
            Ok(())
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let holder = std::fs::read_to_string(dir.join(LOCK_OWNER_FILE_NAME))
                .ok()
                .and_then(|raw| serde_json::from_str::<LockOwner>(&raw).ok());
            Err(DirLockError::AlreadyLocked { dir: dir.to_path_buf(), holder })
        }
        Err(std::fs::TryLockError::Error(source)) => Err(DirLockError::Io { path: lock_path, source }),
    }
}

async fn probe_dir_lock_held_async(dir: PathBuf) -> Result<(), DaemonError> {
    tokio::task::spawn_blocking(move || probe_dir_lock_held(&dir))
        .await
        .map_err(|err| DaemonError::Internal(format!("workspace lock probe failed: {err}")))??;
    Ok(())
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
        DaemonError::Unprocessable(msg) => Some(msg.clone()),
        DaemonError::Validation(_)
        | DaemonError::NotFound(_)
        | DaemonError::BadRequest(_)
        | DaemonError::Database(_)
        | DaemonError::Contract(
            ContractError::InvalidInput(_)
            | ContractError::Git(_)
            | ContractError::Cas(_)
            | ContractError::Harness(_)
            | ContractError::Database(_)
            | ContractError::Cancelled
            | ContractError::Other(_),
        )
        | DaemonError::Engine(_)
        | DaemonError::Serialization(_)
        | DaemonError::Internal(_) => None,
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
    Open(Arc<WorkspaceStore>),
}

/// Lazily opened cache of [`WorkspaceStore`] handles keyed by canonical workspace root, sharing a
/// single [`SharedRepoLocks`] map across every workspace's [`GitWorktreeDriver`].
#[derive(Default)]
pub struct WorkspaceStores {
    stores: RwLock<BTreeMap<PathBuf, Arc<WorkspaceStore>>>,
    open_gate: Mutex<()>,
    repo_locks: SharedRepoLocks,
    data_dir: Option<PathBuf>,
    active_runs: Arc<std::sync::RwLock<HashMap<RunId, PathBuf>>>,
}

impl WorkspaceStores {
    #[must_use]
    pub fn new() -> Self {
        Self {
            stores: RwLock::new(BTreeMap::new()),
            open_gate: Mutex::new(()),
            repo_locks: Arc::new(Mutex::new(HashMap::new())),
            data_dir: None,
            active_runs: Arc::new(std::sync::RwLock::new(HashMap::new())),
        }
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

    fn has_active_runs(&self, workspace_root: &Path) -> bool {
        self.active_runs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .any(|root| root == workspace_root)
    }

    fn active_run_ids(&self) -> HashSet<RunId> {
        self.active_runs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }

    fn register_active_run(&self, run_id: RunId, workspace_root: PathBuf) -> ActiveWorkspaceRunGuard {
        self.active_runs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(run_id.clone(), workspace_root);
        ActiveWorkspaceRunGuard {
            active_runs: Arc::clone(&self.active_runs),
            run_id,
        }
    }

    /// Evicts any cached [`WorkspaceStore`] for `raw_root`, closing its SQLite pool and releasing
    /// its `<workspace>/.prometheon/` directory lock without touching files on disk.
    /// Never evicts a store while a run for that workspace is active.
    pub async fn evict(&self, raw_root: &Path) {
        self.evict_key(raw_root).await;
        if let Ok(canonical) = tokio::fs::canonicalize(raw_root).await
            && canonical != raw_root
        {
            self.evict_key(&canonical).await;
        }
    }

    async fn evict_key(&self, key: &Path) -> bool {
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
            store.close().await;
            true
        } else {
            false
        }
    }

    /// Opens (creating `<workspace>/.prometheon/store.db` if needed) and caches the writable store
    /// for `raw_root`, acquiring the directory lock on `<workspace>/.prometheon/`, pruning expired
    /// worktree leases, and marking any orphaned `Queued`/`Running` runs as `Failed` once per
    /// write open.
    pub async fn open(&self, raw_root: &Path) -> Result<Arc<WorkspaceStore>, DaemonError> {
        let workspace = match validate_workspace_dir(raw_root, self.data_dir.as_deref()).await {
            Ok(workspace) => workspace,
            Err(err) => {
                self.evict_key(raw_root).await;
                return Err(err);
            }
        };
        self.open_validated(workspace, true).await
    }

    /// Opens the writable store for `raw_root` and atomically registers `run_id` as an active run
    /// of that workspace so the store cannot be evicted or closed until the returned guard drops.
    pub async fn open_for_run(
        &self,
        raw_root: &Path,
        run_id: RunId,
    ) -> Result<(Arc<WorkspaceStore>, ActiveWorkspaceRunGuard), DaemonError> {
        let workspace = match validate_workspace_dir(raw_root, self.data_dir.as_deref()).await {
            Ok(workspace) => workspace,
            Err(err) => {
                self.evict_key(raw_root).await;
                return Err(err);
            }
        };
        loop {
            let store = self.open_validated(workspace.clone(), true).await?;
            let cache = self.stores.read().await;
            if cache
                .get(&workspace.workspace_root)
                .is_some_and(|cached| Arc::ptr_eq(cached, &store))
            {
                let guard = self.register_active_run(run_id, workspace.workspace_root);
                return Ok((store, guard));
            }
        }
    }

    /// Read-only probe for a known workspace folder without taking an exclusive lock or running
    /// migrations, and without evicting any store that has an active run.
    pub async fn lookup(&self, raw_root: &Path) -> Result<WorkspaceLookup, DaemonError> {
        let workspace = match validate_workspace_dir(raw_root, self.data_dir.as_deref()).await {
            Ok(workspace) => workspace,
            Err(err) => {
                self.evict_key(raw_root).await;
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
            self.evict_key(&workspace.workspace_root).await;
            return Ok(WorkspaceLookup::Uninitialized(workspace));
        }

        let root = workspace.workspace_root.clone();
        match self.open_validated(workspace, false).await {
            Ok(store) => Ok(WorkspaceLookup::Open(store)),
            Err(err) => {
                tracing::warn!(
                    workspace = %root.display(),
                    error = %err,
                    "failed to open workspace store; marking workspace unavailable"
                );
                Ok(WorkspaceLookup::Unavailable(
                    WorkspaceUnavailable::from_error(&root, &err),
                ))
            }
        }
    }

    fn build_store(
        &self,
        workspace: WorkspacePaths,
        db: WorkspaceDb,
        dir_lock: Option<DirectoryLock>,
    ) -> Arc<WorkspaceStore> {
        let asset_store = Arc::new(PersistingAssetStore::new(&workspace.assets, db.clone()));
        let worktree_driver: Arc<dyn WorktreeDriver> = Arc::new(
            GitWorktreeDriver::with_repo_locks(
                db.pool().clone(),
                Arc::clone(&asset_store) as Arc<dyn AssetStore>,
                Arc::clone(&self.repo_locks),
            ),
        );
        Arc::new(WorkspaceStore {
            paths: workspace,
            db,
            asset_store,
            worktree_driver,
            dir_lock,
        })
    }

    async fn try_reuse_cached(
        &self,
        workspace: &WorkspacePaths,
        for_write: bool,
        under_gate: bool,
    ) -> Result<Option<Arc<WorkspaceStore>>, DaemonError> {
        let Some(existing) = self.stores.read().await.get(&workspace.workspace_root).cloned() else {
            return Ok(None);
        };
        if !store_db_is_regular_file(workspace).await {
            if self.has_active_runs(&workspace.workspace_root) {
                return Err(DaemonError::Unprocessable(format!(
                    "workspace store '{}' is temporarily unavailable while a run is active",
                    workspace.workspace_root.display()
                )));
            }
            if under_gate {
                self.evict_key(&workspace.workspace_root).await;
            }
            return Ok(None);
        }
        if existing.is_writable() {
            return Ok(Some(existing));
        }
        if for_write {
            if under_gate {
                self.evict_key(&workspace.workspace_root).await;
            }
            return Ok(None);
        }
        match probe_dir_lock_held_async(workspace.root.clone()).await {
            Ok(()) => Ok(Some(existing)),
            Err(err) => {
                self.evict_key(&workspace.workspace_root).await;
                Err(err)
            }
        }
    }

    async fn open_validated(
        &self,
        workspace: WorkspacePaths,
        for_write: bool,
    ) -> Result<Arc<WorkspaceStore>, DaemonError> {
        if let Some(existing) = self.try_reuse_cached(&workspace, for_write, false).await? {
            return Ok(existing);
        }

        let _guard = self.open_gate.lock().await;
        if let Some(existing) = self.try_reuse_cached(&workspace, for_write, true).await? {
            return Ok(existing);
        }

        let store = if !for_write {
            probe_dir_lock_held_async(workspace.root.clone()).await?;
            let db = match WorkspaceDb::connect_readonly(&workspace.store_db).await {
                Ok(db) => db,
                Err(err) => {
                    if tokio::fs::metadata(&workspace.root)
                        .await
                        .is_ok_and(|meta| meta.permissions().readonly())
                    {
                        return Err(DaemonError::Io(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            format!("'{}' is read-only", workspace.root.display()),
                        )));
                    }
                    return Err(err);
                }
            };
            self.build_store(workspace.clone(), db, None)
        } else {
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
                    dir_lock.release();
                    return Err(err);
                }
            };
            let store = self.build_store(workspace.clone(), db, Some(dir_lock));
            if let Err(err) = store.worktree_driver.prune_expired_leases().await {
                store.close().await;
                return Err(DaemonError::Contract(err));
            }
            let active_ids = self.active_run_ids();
            if let Err(err) = store
                .db
                .fail_orphaned_runs(&active_ids, ORPHANED_RUN_REASON)
                .await
            {
                store.close().await;
                return Err(err);
            }
            store
        };

        self.stores
            .write()
            .await
            .insert(workspace.workspace_root, Arc::clone(&store));
        Ok(store)
    }

    /// Returns snapshots of all currently cached stores whose `store.db` is still present on disk.
    pub async fn open_stores_snapshot(&self) -> Vec<Arc<WorkspaceStore>> {
        let candidates: Vec<Arc<WorkspaceStore>> = {
            let cache = self.stores.read().await;
            cache.values().cloned().collect()
        };
        let mut live = Vec::with_capacity(candidates.len());
        for store in candidates {
            if store_db_is_regular_file(&store.paths).await {
                live.push(store);
            } else if !self.has_active_runs(&store.paths.workspace_root) {
                self.evict_key(&store.paths.workspace_root).await;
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
            if let Some(blob_path) =
                lookup_blob_in_workspace(&workspace.workspace_root, hash).await
            {
                let metadata = match self.lookup(&workspace.workspace_root).await? {
                    WorkspaceLookup::Open(store) => store.db.get_asset_metadata(hash).await?,
                    WorkspaceLookup::Unavailable(_) | WorkspaceLookup::Uninitialized(_) => None,
                };
                return Ok((blob_path, metadata));
            }
        }

        Err(not_found())
    }

    /// Closes every cached workspace SQLite pool and releases every workspace directory lock.
    pub async fn close_all(&self) {
        let drained: Vec<Arc<WorkspaceStore>> = {
            let mut cache = self.stores.write().await;
            std::mem::take(&mut *cache).into_values().collect()
        };
        for store in drained {
            store.close().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn workspace_open_error_maps_only_availability_errors_to_409() {
        let root = Path::new("/tmp/ws");
        let cases = [
            (DaemonError::Locked(DirLockError::AlreadyLocked { dir: root.join(".prometheon"), holder: None }), StatusCode::CONFLICT),
            (DaemonError::Io(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied")), StatusCode::CONFLICT),
            (DaemonError::Unprocessable("workspace folder '/tmp/ws' is missing".to_owned()), StatusCode::CONFLICT),
            (DaemonError::Database("migration failed".to_owned()), StatusCode::INTERNAL_SERVER_ERROR),
            (DaemonError::Contract(ContractError::Git("git error".to_owned())), StatusCode::INTERNAL_SERVER_ERROR),
            (DaemonError::Internal("bug".to_owned()), StatusCode::INTERNAL_SERVER_ERROR),
        ];
        for (err, expected) in cases {
            let api = workspace_open_error(root, err);
            assert_eq!(api.0.status, expected.as_u16());
            assert_eq!(
                api.0.fields.iter().any(|f| f.code == "workspace_unavailable"),
                expected == StatusCode::CONFLICT
            );
        }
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
}

//! Single-file BLAKE3-verified workspace backups, safe restore with automatic fallback rollback,
//! and read-only `.prometheon/` disk usage scanning (HC2, HC8).

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
};

use flow_contracts::{
    BACKUP_ARCHIVE_VERSION, BackupArchiveEntry, BackupArchiveManifest, BackupContentCounts,
    Blake3Hash, FieldValidationError, ProjectId, RestorePreview, StorageUsageBreakdown,
    StorageUsageCategory as Cat, StorageUsageCategoryEntry, UnknownKeys, WorkspacePaths,
    is_safe_relative_path, now_utc_ms,
};
use flow_engine::{BackupValidationError, RestoreTargetContext, validate_backup_manifest};
use uuid::Uuid;

use crate::{
    db::{
        WORKSPACE_SCHEMA_VERSION, WorkspaceSnapshotMeta, now_unix_ms, read_workspace_snapshot_meta,
        snapshot_sqlite_file,
    },
    error::DaemonError,
    secret_scan, storage_compat,
};

pub const ARCHIVE_MAGIC: &[u8; 8] = b"PRMBKP01";
pub const BACKUPS_DIR_NAME: &str = "backups";
const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";
const ALL_CATS: [Cat; 7] = [
    Cat::Database,
    Cat::Assets,
    Cat::Runs,
    Cat::Worktrees,
    Cat::Documents,
    Cat::Backups,
    Cat::Other,
];
const MANAGED_DIRS: [&str; 7] = [
    "agents/",
    "documents/",
    "sessions/",
    "assets/",
    "plugins/",
    "library/",
    "checkpoints/",
];

#[derive(Clone, Debug)]
pub struct ArchiveInputEntry {
    pub path: String,
    pub category: Cat,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct VerifiedBackupArchive {
    pub manifest: BackupArchiveManifest,
    pub files: BTreeMap<String, Vec<u8>>,
}

#[derive(Clone, Debug, Default)]
pub struct CreateBackupOptions {
    pub project_id: Option<ProjectId>,
    pub workspace_name: Option<String>,
    pub destination: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct CreatedBackup {
    pub path: PathBuf,
    pub manifest: BackupArchiveManifest,
}

#[derive(Clone, Debug)]
pub struct RestoreResult {
    pub preview: RestorePreview,
    pub fallback_backup_path: Option<PathBuf>,
}

fn bad(msg: impl Into<String>) -> DaemonError {
    DaemonError::Unprocessable(msg.into())
}

fn is_canonical(path: &str) -> bool {
    is_safe_relative_path(path)
        && path == path.trim()
        && !path.contains('\\')
        && !path.split('/').any(|s| s.is_empty() || s == ".")
}

fn is_managed(rel: &str) -> bool {
    let env = rel
        .split('/')
        .any(|s| s == ".env" || s.starts_with(".env."));
    is_canonical(rel)
        && !env
        && !rel.contains(".pre-migration.")
        && !rel.ends_with(".tmp")
        && (matches!(rel, "store.db" | "settings.json")
            || MANAGED_DIRS.iter().any(|p| rel.starts_with(p)))
}

#[must_use]
pub fn classify_workspace_path(rel: &str) -> Cat {
    if matches!(rel, "store.db" | "store.db-wal" | "store.db-shm") {
        Cat::Database
    } else if rel.starts_with("assets/") {
        Cat::Assets
    } else if rel.starts_with("runs/") || rel.starts_with("trials/") {
        Cat::Runs
    } else if rel.starts_with("worktrees/") {
        Cat::Worktrees
    } else if rel.starts_with("documents/")
        || (rel.starts_with("sessions/") && rel.contains("/docs/"))
    {
        Cat::Documents
    } else if rel.starts_with("backups/") || rel.contains(".pre-migration.") {
        Cat::Backups
    } else {
        Cat::Other
    }
}

fn no_symlink(path: &Path, label: &str) -> Result<(), DaemonError> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            Err(bad(format!("{label} '{}' is a symlink", path.display())))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn safe_target(root: &Path, rel: &str) -> Result<PathBuf, DaemonError> {
    if !is_canonical(rel) {
        return Err(bad(format!("non-canonical path '{rel}'")));
    }
    no_symlink(root, "workspace store")?;
    let mut cur = root.to_path_buf();
    for seg in rel.split('/') {
        cur.push(seg);
        no_symlink(&cur, "backup target")?;
    }
    Ok(cur)
}

fn check_secret_free(path: &str, bytes: &[u8]) -> Result<(), DaemonError> {
    if path.ends_with(".json")
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(bytes)
    {
        return secret_scan::ensure_no_secret(&val).map_err(|mut err| {
            err.field = format!("{path}.{}", err.field);
            DaemonError::FieldValidation(vec![err])
        });
    }
    if let Some(pat) = secret_scan::detect_secret_pattern(&String::from_utf8_lossy(bytes)) {
        return Err(DaemonError::FieldValidation(vec![FieldValidationError {
            field: path.to_owned(),
            code: "forbidden_secret".to_owned(),
            message: format!("Backup entry '{path}' contains forbidden secret ({pat})"),
        }]));
    }
    Ok(())
}

fn write_private_atomic(dest: &Path, bytes: &[u8]) -> Result<(), DaemonError> {
    no_symlink(dest, "destination")?;
    let parent = dest
        .parent()
        .ok_or_else(|| DaemonError::BadRequest("destination has no parent".into()))?;
    storage_compat::create_private_dirs(parent)?;
    let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("bkp");
    let tmp = parent.join(format!(".{name}.{}.tmp", Uuid::new_v4().simple()));
    let res = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, dest)?;
        storage_compat::make_file_private(dest)
    })();
    if let Err(err) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

fn new_manifest(
    schema_version: u32,
    project_id: Option<ProjectId>,
    workspace_name: Option<String>,
    counts: BackupContentCounts,
    extra: UnknownKeys,
) -> BackupArchiveManifest {
    BackupArchiveManifest {
        archive_version: BACKUP_ARCHIVE_VERSION,
        schema_version,
        app_version: Some(env!("CARGO_PKG_VERSION").into()),
        created_at_utc_ms: now_utc_ms(),
        project_id,
        workspace_name,
        payload_blake3: Blake3Hash::new(String::new()),
        total_bytes: 0,
        counts,
        entries: Vec::new(),
        extra,
    }
}

/// Encodes `entries` and `manifest` into one BLAKE3-verified archive with `0600` permissions.
pub fn write_archive(
    dest: &Path,
    mut manifest: BackupArchiveManifest,
    entries: &[ArchiveInputEntry],
) -> Result<BackupArchiveManifest, DaemonError> {
    if entries.is_empty() {
        return Err(bad("cannot write empty backup archive"));
    }
    let mut seen = BTreeSet::new();
    let mut payload = Vec::new();
    let mut list = Vec::with_capacity(entries.len());
    for e in entries {
        if !is_canonical(&e.path) || !seen.insert(e.path.as_str()) {
            return Err(bad(format!("invalid or duplicate entry '{}'", e.path)));
        }
        list.push(BackupArchiveEntry {
            path: e.path.clone(),
            category: e.category,
            blake3_hash: Blake3Hash::new(blake3::hash(&e.bytes).to_hex().to_string()),
            size_bytes: u64::try_from(e.bytes.len()).unwrap_or(u64::MAX),
        });
        payload.extend_from_slice(&e.bytes);
    }
    manifest.archive_version = BACKUP_ARCHIVE_VERSION;
    manifest.payload_blake3 = Blake3Hash::new(blake3::hash(&payload).to_hex().to_string());
    manifest.total_bytes = u64::try_from(payload.len()).unwrap_or(u64::MAX);
    manifest.entries = list;
    let json = serde_json::to_vec(&manifest)?;
    let len = u32::try_from(json.len())
        .map_err(|_| DaemonError::Internal("manifest header overflow".into()))?;
    let mut raw = Vec::with_capacity(12 + json.len() + payload.len());
    raw.extend_from_slice(ARCHIVE_MAGIC);
    raw.extend_from_slice(&len.to_be_bytes());
    raw.extend_from_slice(&json);
    raw.extend_from_slice(&payload);
    write_private_atomic(dest, &raw)?;
    Ok(manifest)
}

/// Packs one SQLite snapshot into the shared single-file BLAKE3 archive format.
pub fn write_single_db_archive(
    dest: &Path,
    db_name: &str,
    schema_version: u32,
    bytes: Vec<u8>,
) -> Result<BackupArchiveManifest, DaemonError> {
    let m = new_manifest(
        schema_version,
        None,
        None,
        BackupContentCounts::default(),
        UnknownKeys::new(),
    );
    let entry = ArchiveInputEntry {
        path: db_name.to_owned(),
        category: Cat::Database,
        bytes,
    };
    write_archive(dest, m, &[entry])
}

/// Reads and verifies an archive's magic header, manifest, canonical paths, and BLAKE3 digests.
pub fn read_verified_archive(archive_path: &Path) -> Result<VerifiedBackupArchive, DaemonError> {
    let meta = std::fs::symlink_metadata(archive_path).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            DaemonError::NotFound(format!("archive '{}' not found", archive_path.display()))
        } else {
            DaemonError::Io(e)
        }
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(bad("backup archive must be a regular non-symlink file"));
    }
    let raw = std::fs::read(archive_path)?;
    if raw.len() < 12 || &raw[..8] != ARCHIVE_MAGIC {
        return Err(bad("not a valid Prometheon backup archive"));
    }
    let len = usize::try_from(u32::from_be_bytes([raw[8], raw[9], raw[10], raw[11]]))
        .unwrap_or(usize::MAX);
    let end = 12_usize.saturating_add(len);
    if len == 0 || len > MAX_MANIFEST_BYTES || end > raw.len() {
        return Err(bad("invalid or truncated backup manifest header"));
    }
    let manifest: BackupArchiveManifest = serde_json::from_slice(&raw[12..end])
        .map_err(|e| bad(format!("invalid backup manifest JSON: {e}")))?;
    if manifest.archive_version == 0 {
        return Err(bad("invalid backup archive version 0"));
    }
    if manifest.archive_version > BACKUP_ARCHIVE_VERSION {
        return Err(DaemonError::NewerStore(format!(
            "backup archive version {} is newer than supported version {BACKUP_ARCHIVE_VERSION}",
            manifest.archive_version
        )));
    }
    if manifest.entries.is_empty() {
        return Err(bad("backup archive manifest is empty (0 entries)"));
    }
    let payload = &raw[end..];
    if u64::try_from(payload.len()).ok() != Some(manifest.total_bytes) {
        return Err(bad("backup payload length mismatch"));
    }
    if blake3::hash(payload).to_hex().as_str() != manifest.payload_blake3.as_str() {
        return Err(bad("backup payload BLAKE3 checksum mismatch"));
    }
    let (mut files, mut off) = (BTreeMap::new(), 0_usize);
    for e in &manifest.entries {
        if !is_canonical(&e.path) {
            return Err(bad(format!("non-canonical entry '{}'", e.path)));
        }
        let sz = usize::try_from(e.size_bytes).map_err(|_| bad("entry size overflow"))?;
        let next = off.checked_add(sz).ok_or_else(|| bad("offset overflow"))?;
        let slice = payload
            .get(off..next)
            .ok_or_else(|| bad("entry out of bounds"))?;
        if blake3::hash(slice).to_hex().as_str() != e.blake3_hash.as_str() {
            return Err(bad(format!("entry '{}' BLAKE3 mismatch", e.path)));
        }
        if files.insert(e.path.clone(), slice.to_vec()).is_some() {
            return Err(bad(format!("duplicate entry '{}'", e.path)));
        }
        off = next;
    }
    if off != payload.len() {
        return Err(bad("backup payload has trailing unindexed bytes"));
    }
    Ok(VerifiedBackupArchive { manifest, files })
}

fn walk_regular_files(root: &Path) -> Result<Vec<(String, PathBuf, u64)>, DaemonError> {
    let mut out = Vec::new();
    match std::fs::symlink_metadata(root) {
        Ok(m) if m.file_type().is_symlink() => return Err(bad("workspace store is a symlink")),
        Ok(m) if !m.is_dir() => return Ok(out),
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    }
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if meta.is_dir() {
                stack.push((path, rel));
            } else if meta.is_file() {
                out.push((rel, path, meta.len()));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Scans `<workspace>/.prometheon/` read-only (never following symlinks) per category.
pub async fn scan_workspace_storage_usage(
    paths: &WorkspacePaths,
    project_id: Option<ProjectId>,
) -> Result<StorageUsageBreakdown, DaemonError> {
    let (root, workspace_root) = (paths.root.clone(), paths.workspace_root.clone());
    tokio::task::spawn_blocking(move || {
        let mut map: BTreeMap<_, _> = ALL_CATS.into_iter().map(|c| (c, (0_u64, 0_u64))).collect();
        let (mut total_bytes, mut total_files) = (0_u64, 0_u64);
        for (rel, _, sz) in walk_regular_files(&root)? {
            if let Some((b, c)) = map.get_mut(&classify_workspace_path(&rel)) {
                *b = b.saturating_add(sz);
                *c = c.saturating_add(1);
            }
            total_bytes = total_bytes.saturating_add(sz);
            total_files = total_files.saturating_add(1);
        }
        let categories = ALL_CATS
            .into_iter()
            .map(|category| {
                let (bytes, file_count) = map.get(&category).copied().unwrap_or((0, 0));
                StorageUsageCategoryEntry {
                    category,
                    bytes,
                    file_count,
                }
            })
            .collect();
        Ok(StorageUsageBreakdown {
            project_id,
            workspace_root,
            total_bytes,
            total_files,
            categories,
            measured_at_utc_ms: now_utc_ms(),
        })
    })
    .await
    .map_err(|e| DaemonError::Internal(format!("usage scan failed: {e}")))?
}

fn default_backup_path(paths: &WorkspacePaths, prefix: &str) -> PathBuf {
    let id = &Uuid::new_v4().simple().to_string()[..8];
    let file = format!("{prefix}-{}-{id}.prometheon-backup", now_unix_ms());
    paths.root.join(BACKUPS_DIR_NAME).join(file)
}

fn validate_backup_destination(
    paths: &WorkspacePaths,
    dest: &Path,
) -> Result<PathBuf, DaemonError> {
    if dest.file_name().is_none() || dest.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(bad(
            "backup destination must be a direct file path without '..'",
        ));
    }
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| DaemonError::BadRequest("destination has no parent".into()))?;
    if let Ok(meta) = std::fs::symlink_metadata(dest)
        && (meta.file_type().is_symlink() || !meta.file_type().is_file())
    {
        return Err(bad("backup destination must be a regular non-symlink file"));
    }
    let store_real = std::fs::canonicalize(&paths.root).ok();
    let backups_dir = paths.root.join(BACKUPS_DIR_NAME);
    let inside_store = dest.starts_with(&paths.root)
        || store_real.as_ref().is_some_and(|root| {
            parent
                .ancestors()
                .find_map(|a| std::fs::canonicalize(a).ok())
                .is_some_and(|anc| anc.starts_with(root))
        });
    if inside_store {
        no_symlink(&backups_dir, "backups directory")?;
        let backups_real = std::fs::canonicalize(&backups_dir).ok();
        let in_backups = dest.starts_with(&backups_dir)
            || backups_real.as_ref().is_some_and(|bd| {
                parent
                    .ancestors()
                    .find_map(|a| std::fs::canonicalize(a).ok())
                    .is_some_and(|anc| anc.starts_with(bd))
            });
        if !in_backups {
            return Err(bad(
                "backup destination inside .prometheon must be under .prometheon/backups",
            ));
        }
        // Check ancestors strictly between backups_dir and dest for symlinks.
        let mut cur = parent;
        while cur != backups_dir && cur != paths.root && cur != paths.workspace_root {
            if let Ok(m) = std::fs::symlink_metadata(cur)
                && m.file_type().is_symlink()
            {
                return Err(bad("backup destination parent must not be a symlink"));
            }
            let Some(next) = cur.parent() else { break };
            cur = next;
        }
    } else if let Ok(m) = std::fs::symlink_metadata(parent)
        && m.file_type().is_symlink()
        && parent != Path::new("/tmp")
        && parent != Path::new("/var")
    {
        return Err(bad("backup destination parent must not be a symlink"));
    }
    Ok(parent.to_path_buf())
}

/// Builds a single-file BLAKE3-verified, `0600`, credential-free workspace backup archive.
pub async fn create_workspace_backup(
    paths: &WorkspacePaths,
    options: CreateBackupOptions,
) -> Result<CreatedBackup, DaemonError> {
    let paths_owned = paths.clone();
    let dest_opt = options.destination;
    let (dest, snap_dir) = tokio::task::spawn_blocking(move || {
        no_symlink(&paths_owned.workspace_root, "workspace root")?;
        no_symlink(&paths_owned.root, "workspace store")?;
        let dest = if let Some(path) = dest_opt {
            path
        } else {
            no_symlink(
                &paths_owned.root.join(BACKUPS_DIR_NAME),
                "backups directory",
            )?;
            default_backup_path(&paths_owned, "backup")
        };
        let parent = validate_backup_destination(&paths_owned, &dest)?;
        let snap_dir = match std::fs::symlink_metadata(&paths_owned.store_db) {
            Ok(m) => {
                if m.file_type().is_symlink() || !m.file_type().is_file() {
                    return Err(bad("workspace store.db must be a regular non-symlink file"));
                }
                storage_compat::create_private_dirs(&parent)?;
                let dir = parent.join(format!(".snap-{}", Uuid::new_v4().simple()));
                storage_compat::create_private_dirs(&dir)?;
                Some(dir)
            }
            Err(_) => None,
        };
        Ok::<_, DaemonError>((dest, snap_dir))
    })
    .await
    .map_err(|e| DaemonError::Internal(format!("backup preparation failed: {e}")))??;

    let mut entries = Vec::new();
    let mut meta = WorkspaceSnapshotMeta {
        schema_version: u32::try_from(WORKSPACE_SCHEMA_VERSION).unwrap_or(0),
        ..WorkspaceSnapshotMeta::default()
    };
    if let Some(snap_dir) = snap_dir {
        let tmp = snap_dir.join("store.sqlite");
        let snap = async {
            snapshot_sqlite_file(&paths.store_db, &tmp).await?;
            let sm = read_workspace_snapshot_meta(&tmp).await?;
            Ok::<_, DaemonError>((sm, tokio::fs::read(&tmp).await?))
        }
        .await;
        let _ = tokio::fs::remove_dir_all(&snap_dir).await;
        let (sm, bytes) = snap?;
        check_secret_free("store.db", &bytes)?;
        meta = sm;
        entries.push(ArchiveInputEntry {
            path: "store.db".into(),
            category: Cat::Database,
            bytes,
        });
    }

    let root = paths.root.clone();
    let dest_write = dest.clone();
    let project_id = options.project_id;
    let workspace_name = options.workspace_name;
    let manifest = tokio::task::spawn_blocking(move || {
        for (rel, full, _) in walk_regular_files(&root)? {
            if rel == "store.db" || !is_managed(&rel) {
                continue;
            }
            let bytes = std::fs::read(&full)?;
            check_secret_free(&rel, &bytes)?;
            entries.push(ArchiveInputEntry {
                category: classify_workspace_path(&rel),
                path: rel,
                bytes,
            });
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let mut extra = UnknownKeys::new();
        if !meta.checkpoints.is_empty() {
            extra.insert("checkpoints".into(), meta.checkpoints.into());
        }
        let m = new_manifest(
            meta.schema_version,
            project_id,
            workspace_name,
            meta.counts,
            extra,
        );
        secret_scan::ensure_no_secret(&m).map_err(|e| DaemonError::FieldValidation(vec![e]))?;
        write_archive(&dest_write, m, &entries)
    })
    .await
    .map_err(|e| DaemonError::Internal(format!("backup archive write failed: {e}")))??;

    Ok(CreatedBackup {
        path: dest,
        manifest,
    })
}

fn map_val_err(err: &BackupValidationError) -> DaemonError {
    match err {
        BackupValidationError::NewerArchiveVersion { .. }
        | BackupValidationError::NewerSchemaVersion { .. } => {
            DaemonError::NewerStore(err.to_string())
        }
        BackupValidationError::InvalidArchiveVersion { .. }
        | BackupValidationError::InvalidPayloadHash
        | BackupValidationError::UnsafeEntryPath { .. }
        | BackupValidationError::DuplicateEntryPath { .. }
        | BackupValidationError::InvalidEntryHash { .. }
        | BackupValidationError::TotalBytesMismatch { .. }
        | BackupValidationError::FileCountOverflow => bad(err.to_string()),
    }
}

async fn validate_for_workspace(
    paths: &WorkspacePaths,
    archive_path: &Path,
) -> Result<(VerifiedBackupArchive, RestorePreview, Vec<String>), DaemonError> {
    let paths_owned = paths.clone();
    let archive_owned = archive_path.to_path_buf();
    let (arch, cur, has_store_db) = tokio::task::spawn_blocking(move || {
        no_symlink(&paths_owned.workspace_root, "workspace root")?;
        no_symlink(&paths_owned.root, "workspace store")?;
        let arch = read_verified_archive(&archive_owned)?;
        let cur: Vec<String> = walk_regular_files(&paths_owned.root)?
            .into_iter()
            .map(|(r, _, _)| r)
            .filter(|r| is_managed(r))
            .collect();
        let has_store_db =
            std::fs::symlink_metadata(&paths_owned.store_db).is_ok_and(|m| m.file_type().is_file());
        Ok::<_, DaemonError>((arch, cur, has_store_db))
    })
    .await
    .map_err(|e| DaemonError::Internal(format!("backup validation failed: {e}")))??;

    let counts = if has_store_db {
        read_workspace_snapshot_meta(&paths.store_db)
            .await
            .map_or_default(|m| m.counts)
    } else {
        BackupContentCounts::default()
    };
    let root = paths.root.clone();
    tokio::task::spawn_blocking(move || {
        let target = RestoreTargetContext {
            max_archive_version: BACKUP_ARCHIVE_VERSION,
            app_schema_version: u32::try_from(WORKSPACE_SCHEMA_VERSION).unwrap_or(0),
            app_version: env!("CARGO_PKG_VERSION").into(),
            current_counts: counts,
            current_files: cur.clone(),
        };
        let preview =
            validate_backup_manifest(&arch.manifest, &target).map_err(|e| map_val_err(&e))?;
        secret_scan::ensure_no_secret(&arch.manifest)
            .map_err(|e| DaemonError::FieldValidation(vec![e]))?;
        for (rel, bytes) in &arch.files {
            if !is_managed(rel) {
                return Err(bad(format!("disallowed workspace path '{rel}'")));
            }
            if rel == "store.db" && !bytes.starts_with(SQLITE_HEADER) {
                return Err(bad("store.db entry is not a valid SQLite database"));
            }
            check_secret_free(rel, bytes)?;
            let _ = safe_target(&root, rel)?;
        }
        Ok((arch, preview, cur))
    })
    .await
    .map_err(|e| DaemonError::Internal(format!("backup entry verification failed: {e}")))?
}

/// Side-effect-free preview of restoring `archive_path` into `paths`.
pub async fn preview_workspace_restore(
    paths: &WorkspacePaths,
    archive_path: &Path,
) -> Result<RestorePreview, DaemonError> {
    Ok(validate_for_workspace(paths, archive_path).await?.1)
}

fn remove_if_exists(path: &Path) -> Result<(), DaemonError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn apply_files(
    paths: &WorkspacePaths,
    files: &BTreeMap<String, Vec<u8>>,
    prev: &[String],
    written: &mut Vec<String>,
) -> Result<(), DaemonError> {
    storage_compat::create_private_dirs(&paths.root)?;
    for suffix in ["-wal", "-shm"] {
        let mut s = paths.store_db.as_os_str().to_owned();
        s.push(suffix);
        remove_if_exists(Path::new(&s))?;
    }
    let db_first = files.get("store.db").map(|b| ("store.db", b)).into_iter();
    let rest = files
        .iter()
        .filter(|(k, _)| k.as_str() != "store.db")
        .map(|(k, v)| (k.as_str(), v));
    for (rel, bytes) in db_first.chain(rest) {
        write_private_atomic(&safe_target(&paths.root, rel)?, bytes)?;
        written.push(rel.to_owned());
    }
    for old in prev {
        if !files.contains_key(old) {
            remove_if_exists(&safe_target(&paths.root, old)?)?;
        }
    }
    Ok(())
}

/// Validates compatibility/checksums, snapshots live state to a fallback archive before replacing
/// files, and rolls back automatically from that fallback archive on replacement failure.
pub async fn restore_workspace_backup(
    paths: &WorkspacePaths,
    archive_path: &Path,
) -> Result<RestoreResult, DaemonError> {
    let (arch, preview, cur) = validate_for_workspace(paths, archive_path).await?;
    let fallback_backup_path = if cur.is_empty() {
        None
    } else {
        let backups_dir = paths.root.join(BACKUPS_DIR_NAME);
        match tokio::fs::symlink_metadata(&backups_dir).await {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(bad(format!(
                    "backups directory '{}' is a symlink",
                    backups_dir.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let opts = CreateBackupOptions {
            project_id: arch.manifest.project_id.clone(),
            workspace_name: arch.manifest.workspace_name.clone(),
            destination: Some(default_backup_path(paths, "pre-restore-fallback")),
        };
        Some(create_workspace_backup(paths, opts).await?.path)
    };
    let paths_owned = paths.clone();
    tokio::task::spawn_blocking(move || {
        let mut written = Vec::new();
        match apply_files(&paths_owned, &arch.files, &cur, &mut written) {
            Ok(()) => Ok(RestoreResult {
                preview,
                fallback_backup_path,
            }),
            Err(err) => {
                if let Some(fb) = &fallback_backup_path {
                    let rb = read_verified_archive(fb).and_then(|a| {
                        apply_files(&paths_owned, &a.files, &written, &mut Vec::new())
                    });
                    let msg = match rb {
                        Ok(()) => format!(
                            "restore failed ({err}); rolled back from '{}'",
                            fb.display()
                        ),
                        Err(r) => format!("restore failed ({err}) and rollback failed ({r})"),
                    };
                    return Err(DaemonError::Internal(msg));
                }
                for rel in &written {
                    let _ = std::fs::remove_file(paths_owned.root.join(rel));
                }
                Err(err)
            }
        }
    })
    .await
    .map_err(|e| DaemonError::Internal(format!("backup restore task failed: {e}")))?
}

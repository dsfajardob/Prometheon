//! Single-file BLAKE3-verified workspace backups, safe restore with automatic fallback rollback,
//! and read-only `.prometheon/` disk usage scanning (HC2, HC8).

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use flow_contracts::{
    BACKUP_ARCHIVE_VERSION, BackupArchiveEntry, BackupArchiveManifest, BackupContentCounts,
    Blake3Hash, FieldValidationError, ProjectId, RestorePreview, StorageUsageBreakdown,
    StorageUsageCategory, StorageUsageCategoryEntry, UnknownKeys, WorkspacePaths,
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

/// 8-byte magic header identifying a Prometheon single-file BLAKE3 backup archive.
pub const ARCHIVE_MAGIC: &[u8; 8] = b"PRMBKP01";
/// Subdirectory under `<workspace>/.prometheon/` storing workspace backup archives.
pub const BACKUPS_DIR_NAME: &str = "backups";
const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";
const USAGE_CATEGORIES: [StorageUsageCategory; 7] = [
    StorageUsageCategory::Database,
    StorageUsageCategory::Assets,
    StorageUsageCategory::Runs,
    StorageUsageCategory::Worktrees,
    StorageUsageCategory::Documents,
    StorageUsageCategory::Backups,
    StorageUsageCategory::Other,
];

#[derive(Clone, Debug)]
pub struct ArchiveInputEntry {
    pub path: String,
    pub category: StorageUsageCategory,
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

fn is_canonical_rel_path(path: &str) -> bool {
    is_safe_relative_path(path)
        && path == path.trim()
        && !path.contains('\\')
        && !path.split('/').any(|s| s.is_empty() || s == ".")
}

fn is_managed_workspace_path(rel: &str) -> bool {
    let is_env = rel
        .split('/')
        .any(|s| s == ".env" || s.starts_with(".env."));
    if !is_canonical_rel_path(rel)
        || is_env
        || rel.contains(".pre-migration.")
        || rel.ends_with(".tmp")
        || rel.ends_with(".restore.tmp")
    {
        return false;
    }
    matches!(rel, "store.db" | "settings.json")
        || [
            "agents/",
            "documents/",
            "sessions/",
            "assets/",
            "plugins/",
            "library/",
            "checkpoints/",
        ]
        .iter()
        .any(|p| rel.starts_with(p))
}

/// Maps a relative path inside `<workspace>/.prometheon/` to its storage usage category.
#[must_use]
pub fn classify_workspace_path(rel: &str) -> StorageUsageCategory {
    if matches!(rel, "store.db" | "store.db-wal" | "store.db-shm") {
        StorageUsageCategory::Database
    } else if rel.starts_with("assets/") {
        StorageUsageCategory::Assets
    } else if rel.starts_with("runs/") || rel.starts_with("trials/") {
        StorageUsageCategory::Runs
    } else if rel.starts_with("worktrees/") {
        StorageUsageCategory::Worktrees
    } else if rel.starts_with("documents/")
        || (rel.starts_with("sessions/") && rel.contains("/docs/"))
    {
        StorageUsageCategory::Documents
    } else if rel.starts_with("backups/") || rel.contains(".pre-migration.") {
        StorageUsageCategory::Backups
    } else {
        StorageUsageCategory::Other
    }
}

fn ensure_not_symlink(path: &Path, label: &str) -> Result<(), DaemonError> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(bad(format!(
            "{label} '{}' must not be a symlink",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn ensure_safe_subtree_target(root: &Path, rel: &str) -> Result<PathBuf, DaemonError> {
    if !is_canonical_rel_path(rel) {
        return Err(bad(format!(
            "backup path '{rel}' is not a canonical relative path"
        )));
    }
    ensure_not_symlink(root, "workspace store")?;
    let mut cur = root.to_path_buf();
    for seg in rel.split('/') {
        cur.push(seg);
        ensure_not_symlink(&cur, "workspace backup target")?;
    }
    Ok(cur)
}

fn ensure_entry_secret_free(path: &str, bytes: &[u8]) -> Result<(), DaemonError> {
    if path.ends_with(".json")
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(bytes)
    {
        return secret_scan::ensure_no_secret(&val).map_err(|mut err| {
            err.field = format!("{path}.{}", err.field);
            DaemonError::FieldValidation(vec![err])
        });
    }
    if let Some(pattern) = secret_scan::detect_secret_pattern(&String::from_utf8_lossy(bytes)) {
        return Err(DaemonError::FieldValidation(vec![FieldValidationError {
            field: path.to_owned(),
            code: "forbidden_secret".to_owned(),
            message: format!("Backup entry '{path}' contains forbidden secret pattern ({pattern})"),
        }]));
    }
    Ok(())
}

fn write_private_atomic(dest: &Path, bytes: &[u8]) -> Result<(), DaemonError> {
    ensure_not_symlink(dest, "destination file")?;
    let parent = dest.parent().ok_or_else(|| {
        DaemonError::BadRequest(format!("destination '{}' has no parent", dest.display()))
    })?;
    storage_compat::create_private_dirs(parent)?;
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("backup");
    let tmp = parent.join(format!(".{name}.{}.tmp", Uuid::new_v4().simple()));
    let res = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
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
        app_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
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

/// Encodes `entries` and `manifest` into one BLAKE3-verified archive file with `0600` permissions.
pub fn write_archive(
    dest: &Path,
    mut manifest: BackupArchiveManifest,
    entries: &[ArchiveInputEntry],
) -> Result<BackupArchiveManifest, DaemonError> {
    if entries.is_empty() {
        return Err(bad("cannot write an empty backup archive (0 entries)"));
    }
    let (mut seen, mut payload, mut manifest_entries) = (
        BTreeSet::new(),
        Vec::new(),
        Vec::with_capacity(entries.len()),
    );
    for entry in entries {
        if !is_canonical_rel_path(&entry.path) {
            return Err(bad(format!(
                "backup entry path '{}' is not canonical",
                entry.path
            )));
        }
        if !seen.insert(entry.path.as_str()) {
            return Err(bad(format!("duplicate backup entry path '{}'", entry.path)));
        }
        manifest_entries.push(BackupArchiveEntry {
            path: entry.path.clone(),
            category: entry.category,
            blake3_hash: Blake3Hash::new(blake3::hash(&entry.bytes).to_hex().to_string()),
            size_bytes: u64::try_from(entry.bytes.len()).unwrap_or(u64::MAX),
        });
        payload.extend_from_slice(&entry.bytes);
    }
    manifest.archive_version = BACKUP_ARCHIVE_VERSION;
    manifest.payload_blake3 = Blake3Hash::new(blake3::hash(&payload).to_hex().to_string());
    manifest.total_bytes = u64::try_from(payload.len()).unwrap_or(u64::MAX);
    manifest.entries = manifest_entries;
    let json = serde_json::to_vec(&manifest)?;
    let len = u32::try_from(json.len()).map_err(|_| {
        DaemonError::Internal("backup manifest exceeds 4 GiB header size".to_owned())
    })?;
    let mut raw = Vec::with_capacity(ARCHIVE_MAGIC.len() + 4 + json.len() + payload.len());
    raw.extend_from_slice(ARCHIVE_MAGIC);
    raw.extend_from_slice(&len.to_be_bytes());
    raw.extend_from_slice(&json);
    raw.extend_from_slice(&payload);
    write_private_atomic(dest, &raw)?;
    Ok(manifest)
}

/// Packs one SQLite snapshot into the shared single-file BLAKE3 archive format (pre-migration).
pub fn write_single_db_archive(
    dest: &Path,
    db_file_name: &str,
    schema_version: u32,
    db_bytes: Vec<u8>,
) -> Result<BackupArchiveManifest, DaemonError> {
    let manifest = new_manifest(
        schema_version,
        None,
        None,
        BackupContentCounts::default(),
        UnknownKeys::new(),
    );
    write_archive(
        dest,
        manifest,
        &[ArchiveInputEntry {
            path: db_file_name.to_owned(),
            category: StorageUsageCategory::Database,
            bytes: db_bytes,
        }],
    )
}

/// Reads and verifies an archive's magic header, manifest, canonical paths, and BLAKE3 digests.
pub fn read_verified_archive(archive_path: &Path) -> Result<VerifiedBackupArchive, DaemonError> {
    let meta = std::fs::symlink_metadata(archive_path).map_err(|err| {
        if err.kind() == ErrorKind::NotFound {
            DaemonError::NotFound(format!(
                "backup archive '{}' does not exist",
                archive_path.display()
            ))
        } else {
            DaemonError::Io(err)
        }
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(bad(format!(
            "backup archive '{}' must be a regular non-symlink file",
            archive_path.display()
        )));
    }
    let raw = std::fs::read(archive_path)?;
    if raw.len() < ARCHIVE_MAGIC.len() + 4 || &raw[..ARCHIVE_MAGIC.len()] != ARCHIVE_MAGIC {
        return Err(bad(format!(
            "'{}' is not a valid Prometheon backup archive",
            archive_path.display()
        )));
    }
    let mut len_bytes = [0_u8; 4];
    len_bytes.copy_from_slice(&raw[ARCHIVE_MAGIC.len()..ARCHIVE_MAGIC.len() + 4]);
    let manifest_len = usize::try_from(u32::from_be_bytes(len_bytes)).unwrap_or(usize::MAX);
    let manifest_end = ARCHIVE_MAGIC.len() + 4 + manifest_len;
    if manifest_len == 0 || manifest_len > MAX_MANIFEST_BYTES || manifest_end > raw.len() {
        return Err(bad(
            "backup archive manifest header length is invalid or truncated",
        ));
    }
    let manifest: BackupArchiveManifest =
        serde_json::from_slice(&raw[ARCHIVE_MAGIC.len() + 4..manifest_end])
            .map_err(|err| bad(format!("invalid backup manifest JSON: {err}")))?;
    if manifest.entries.is_empty() {
        return Err(bad("backup archive manifest is empty (0 entries)"));
    }
    let payload = &raw[manifest_end..];
    if u64::try_from(payload.len()).ok() != Some(manifest.total_bytes) {
        return Err(bad(
            "backup payload length does not match manifest total_bytes",
        ));
    }
    if blake3::hash(payload).to_hex().as_str() != manifest.payload_blake3.as_str() {
        return Err(bad("backup archive payload BLAKE3 checksum mismatch"));
    }
    let (mut files, mut offset) = (BTreeMap::new(), 0_usize);
    for entry in &manifest.entries {
        if !is_canonical_rel_path(&entry.path) {
            return Err(bad(format!(
                "backup entry path '{}' is not canonical",
                entry.path
            )));
        }
        let len =
            usize::try_from(entry.size_bytes).map_err(|_| bad("backup entry size overflow"))?;
        let end = offset
            .checked_add(len)
            .ok_or_else(|| bad("backup entry offset overflow"))?;
        let slice = payload
            .get(offset..end)
            .ok_or_else(|| bad("backup entry exceeds payload bounds"))?;
        if blake3::hash(slice).to_hex().as_str() != entry.blake3_hash.as_str() {
            return Err(bad(format!(
                "backup entry '{}' BLAKE3 checksum mismatch",
                entry.path
            )));
        }
        if files.insert(entry.path.clone(), slice.to_vec()).is_some() {
            return Err(bad(format!("duplicate backup entry '{}'", entry.path)));
        }
        offset = end;
    }
    if offset != payload.len() {
        return Err(bad("backup payload has trailing unindexed bytes"));
    }
    Ok(VerifiedBackupArchive { manifest, files })
}

fn walk_regular_files(root: &Path) -> Result<Vec<(String, PathBuf, u64)>, DaemonError> {
    let mut out = Vec::new();
    match std::fs::symlink_metadata(root) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(bad(format!(
                "workspace store '{}' must not be a symlink",
                root.display()
            )));
        }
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

/// Scans `<workspace>/.prometheon/` read-only (never following symlinks) and reports bytes/files
/// per [`StorageUsageCategory`].
pub async fn scan_workspace_storage_usage(
    paths: &WorkspacePaths,
    project_id: Option<ProjectId>,
) -> Result<StorageUsageBreakdown, DaemonError> {
    let (root, workspace_root) = (paths.root.clone(), paths.workspace_root.clone());
    tokio::task::spawn_blocking(move || {
        let mut buckets: BTreeMap<_, _> = USAGE_CATEGORIES
            .into_iter()
            .map(|c| (c, (0_u64, 0_u64)))
            .collect();
        let (mut total_bytes, mut total_files) = (0_u64, 0_u64);
        for (rel, _, size) in walk_regular_files(&root)? {
            if let Some((b, c)) = buckets.get_mut(&classify_workspace_path(&rel)) {
                *b = b.saturating_add(size);
                *c = c.saturating_add(1);
            }
            total_bytes = total_bytes.saturating_add(size);
            total_files = total_files.saturating_add(1);
        }
        let categories = USAGE_CATEGORIES
            .into_iter()
            .map(|category| {
                let (bytes, file_count) = buckets.get(&category).copied().unwrap_or((0, 0));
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
    .map_err(|err| DaemonError::Internal(format!("usage scan task failed: {err}")))?
}

fn default_backup_path(paths: &WorkspacePaths, prefix: &str) -> PathBuf {
    let short_id = &Uuid::new_v4().simple().to_string()[..8];
    paths.root.join(BACKUPS_DIR_NAME).join(format!(
        "{prefix}-{}-{short_id}.prometheon-backup",
        now_unix_ms()
    ))
}

/// Builds a single-file BLAKE3-verified, `0600`, credential-free (HC2) backup archive of one
/// workspace (`<workspace>/.prometheon/`).
pub async fn create_workspace_backup(
    paths: &WorkspacePaths,
    options: CreateBackupOptions,
) -> Result<CreatedBackup, DaemonError> {
    ensure_not_symlink(&paths.workspace_root, "workspace root")?;
    ensure_not_symlink(&paths.root, "workspace store")?;
    let dest = options
        .destination
        .unwrap_or_else(|| default_backup_path(paths, "backup"));
    let dest_parent = dest.parent().ok_or_else(|| {
        DaemonError::BadRequest(format!("destination '{}' has no parent", dest.display()))
    })?;
    let mut entries = Vec::new();
    let mut meta = WorkspaceSnapshotMeta {
        schema_version: u32::try_from(WORKSPACE_SCHEMA_VERSION).unwrap_or(0),
        ..WorkspaceSnapshotMeta::default()
    };
    if let Ok(db_meta) = std::fs::symlink_metadata(&paths.store_db) {
        if db_meta.file_type().is_symlink() || !db_meta.file_type().is_file() {
            return Err(bad(format!(
                "workspace database '{}' must be a regular non-symlink file",
                paths.store_db.display()
            )));
        }
        storage_compat::create_private_dirs(dest_parent)?;
        let tmp_db = dest_parent.join(format!(".snapshot-{}.sqlite.tmp", Uuid::new_v4().simple()));
        let snap = async {
            snapshot_sqlite_file(&paths.store_db, &tmp_db).await?;
            Ok::<_, DaemonError>((
                read_workspace_snapshot_meta(&tmp_db).await?,
                tokio::fs::read(&tmp_db).await?,
            ))
        }
        .await;
        let _ = std::fs::remove_file(&tmp_db);
        let (db_meta, db_bytes) = snap?;
        ensure_entry_secret_free("store.db", &db_bytes)?;
        meta = db_meta;
        entries.push(ArchiveInputEntry {
            path: "store.db".to_owned(),
            category: StorageUsageCategory::Database,
            bytes: db_bytes,
        });
    }
    for (rel, full_path, _) in walk_regular_files(&paths.root)? {
        if rel == "store.db" || !is_managed_workspace_path(&rel) {
            continue;
        }
        let bytes = tokio::fs::read(&full_path).await?;
        ensure_entry_secret_free(&rel, &bytes)?;
        entries.push(ArchiveInputEntry {
            category: classify_workspace_path(&rel),
            path: rel,
            bytes,
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let mut extra = UnknownKeys::new();
    if !meta.checkpoints.is_empty() {
        extra.insert(
            "checkpoints".to_owned(),
            serde_json::Value::Array(meta.checkpoints),
        );
    }
    let manifest = new_manifest(
        meta.schema_version,
        options.project_id,
        options.workspace_name,
        meta.counts,
        extra,
    );
    secret_scan::ensure_no_secret(&manifest).map_err(|e| DaemonError::FieldValidation(vec![e]))?;
    let written = write_archive(&dest, manifest, &entries)?;
    Ok(CreatedBackup {
        path: dest,
        manifest: written,
    })
}

fn map_validation_error(err: BackupValidationError) -> DaemonError {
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
    ensure_not_symlink(&paths.workspace_root, "workspace root")?;
    ensure_not_symlink(&paths.root, "workspace store")?;
    let archive = read_verified_archive(archive_path)?;
    secret_scan::ensure_no_secret(&archive.manifest)
        .map_err(|e| DaemonError::FieldValidation(vec![e]))?;
    for (rel, bytes) in &archive.files {
        if !is_managed_workspace_path(rel) {
            return Err(bad(format!(
                "backup archive contains disallowed workspace path '{rel}'"
            )));
        }
        if rel == "store.db" && !bytes.starts_with(SQLITE_HEADER) {
            return Err(bad(
                "backup archive store.db entry is not a valid SQLite database",
            ));
        }
        ensure_entry_secret_free(rel, bytes)?;
        let _ = ensure_safe_subtree_target(&paths.root, rel)?;
    }
    let current_files: Vec<String> = walk_regular_files(&paths.root)?
        .into_iter()
        .map(|(rel, _, _)| rel)
        .filter(|rel| is_managed_workspace_path(rel))
        .collect();
    let current_counts = match std::fs::symlink_metadata(&paths.store_db) {
        Ok(m) if m.file_type().is_file() => read_workspace_snapshot_meta(&paths.store_db)
            .await
            .map(|m| m.counts)
            .unwrap_or_default(),
        Ok(_) | Err(_) => BackupContentCounts::default(),
    };
    let target = RestoreTargetContext {
        max_archive_version: BACKUP_ARCHIVE_VERSION,
        app_schema_version: u32::try_from(WORKSPACE_SCHEMA_VERSION).unwrap_or(0),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        current_counts,
        current_files: current_files.clone(),
    };
    let preview =
        validate_backup_manifest(&archive.manifest, &target).map_err(map_validation_error)?;
    Ok((archive, preview, current_files))
}

/// Side-effect-free preview of restoring `archive_path` into `paths`.
pub async fn preview_workspace_restore(
    paths: &WorkspacePaths,
    archive_path: &Path,
) -> Result<RestorePreview, DaemonError> {
    Ok(validate_for_workspace(paths, archive_path).await?.1)
}

fn apply_archive_files(
    paths: &WorkspacePaths,
    files: &BTreeMap<String, Vec<u8>>,
    previous_managed: &[String],
    written: &mut Vec<String>,
) -> Result<(), DaemonError> {
    storage_compat::create_private_dirs(&paths.root)?;
    for suffix in ["-wal", "-shm"] {
        let mut name = paths.store_db.as_os_str().to_owned();
        name.push(suffix);
        match std::fs::remove_file(PathBuf::from(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let ordered = files
        .get("store.db")
        .map(|b| ("store.db", b))
        .into_iter()
        .chain(
            files
                .iter()
                .filter(|(k, _)| k.as_str() != "store.db")
                .map(|(k, v)| (k.as_str(), v)),
        );
    for (rel, bytes) in ordered {
        write_private_atomic(&ensure_safe_subtree_target(&paths.root, rel)?, bytes)?;
        written.push(rel.to_owned());
    }
    for old_rel in previous_managed {
        if !files.contains_key(old_rel) {
            match std::fs::remove_file(ensure_safe_subtree_target(&paths.root, old_rel)?) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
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
    let (archive, preview, current_files) = validate_for_workspace(paths, archive_path).await?;
    let fallback_backup_path = if current_files.is_empty() {
        None
    } else {
        let created = create_workspace_backup(
            paths,
            CreateBackupOptions {
                project_id: archive.manifest.project_id.clone(),
                workspace_name: archive.manifest.workspace_name.clone(),
                destination: Some(default_backup_path(paths, "pre-restore-fallback")),
            },
        )
        .await?;
        Some(created.path)
    };
    let mut written = Vec::new();
    match apply_archive_files(paths, &archive.files, &current_files, &mut written) {
        Ok(()) => Ok(RestoreResult {
            preview,
            fallback_backup_path,
        }),
        Err(replace_err) => {
            if let Some(fb) = &fallback_backup_path {
                let rollback = read_verified_archive(fb)
                    .and_then(|a| apply_archive_files(paths, &a.files, &written, &mut Vec::new()));
                return Err(DaemonError::Internal(match rollback {
                    Ok(()) => format!(
                        "restore failed ({replace_err}); rolled back from '{}'",
                        fb.display()
                    ),
                    Err(rb) => format!(
                        "restore failed ({replace_err}) and rollback from '{}' failed ({rb})",
                        fb.display()
                    ),
                }));
            }
            for rel in &written {
                let _ = std::fs::remove_file(paths.root.join(rel));
            }
            Err(replace_err)
        }
    }
}

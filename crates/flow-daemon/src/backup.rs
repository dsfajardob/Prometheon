//! Single-file BLAKE3-verified workspace backups, safe restore with automatic fallback rollback,
//! and read-only `.prometheon/` disk usage scanning (HC2, HC8).

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write},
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
const STREAM_BUF_BYTES: usize = 64 * 1024;
/// Overlap retained across streaming secret-scan chunks so secrets straddling a 64 KiB read
/// boundary are still detected without buffering the whole file in RAM.
const SECRET_SCAN_OVERLAP_BYTES: usize = 512;
/// Maximum JSON file size parsed as structured JSON for field-level secret checks before falling
/// back to streaming text scan.
const MAX_JSON_STRUCTURED_SCAN_BYTES: u64 = 4 * 1024 * 1024;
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

/// Incrementally scans streaming entry bytes for forbidden secrets without buffering the entire
/// file in memory, retaining a [`SECRET_SCAN_OVERLAP_BYTES`] window across chunk boundaries.
struct StreamingSecretScanner<'a> {
    path: &'a str,
    window: Vec<u8>,
}

impl<'a> StreamingSecretScanner<'a> {
    fn new(path: &'a str) -> Self {
        Self {
            path,
            window: Vec::with_capacity(STREAM_BUF_BYTES + SECRET_SCAN_OVERLAP_BYTES),
        }
    }

    fn feed(&mut self, chunk: &[u8]) -> Result<(), DaemonError> {
        self.window.extend_from_slice(chunk);
        if let Some(pat) =
            secret_scan::detect_secret_pattern(&String::from_utf8_lossy(&self.window))
        {
            return Err(DaemonError::FieldValidation(vec![FieldValidationError {
                field: self.path.to_owned(),
                code: "forbidden_secret".to_owned(),
                message: format!(
                    "Backup entry '{}' contains forbidden secret ({pat})",
                    self.path
                ),
            }]));
        }
        if self.window.len() > SECRET_SCAN_OVERLAP_BYTES {
            let keep_from = self.window.len() - SECRET_SCAN_OVERLAP_BYTES;
            self.window.drain(..keep_from);
        }
        Ok(())
    }
}

/// Writes to a private sibling temp file (`0600` on Unix), fsyncs file + atomically renames to
/// `dest`, and fsyncs parent dir on Unix. Cleans up temp file on any error.
fn write_private_atomic_with<F>(dest: &Path, write_fn: F) -> Result<(), DaemonError>
where
    F: FnOnce(&mut BufWriter<File>) -> Result<(), DaemonError>,
{
    no_symlink(dest, "destination")?;
    let parent = dest
        .parent()
        .ok_or_else(|| DaemonError::BadRequest("destination has no parent".into()))?;
    storage_compat::create_private_dirs(parent)?;
    let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("bkp");
    let tmp = parent.join(format!(".{name}.{}.tmp", Uuid::new_v4().simple()));
    let res = (|| -> Result<(), DaemonError> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let file = opts.open(&tmp)?;
        let mut writer = BufWriter::with_capacity(STREAM_BUF_BYTES, file);
        write_fn(&mut writer)?;
        writer.flush()?;
        let file = writer
            .into_inner()
            .map_err(std::io::IntoInnerError::into_error)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, dest)?;
        storage_compat::make_file_private(dest)?;
        storage_compat::sync_parent_dir(dest);
        Ok(())
    })();
    if let Err(err) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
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

/// Encodes `entries` and `manifest` into one BLAKE3-verified archive with `0600` permissions,
/// streaming directly to a temp file rather than duplicating the payload in RAM.
pub fn write_archive(
    dest: &Path,
    mut manifest: BackupArchiveManifest,
    entries: &[ArchiveInputEntry],
) -> Result<BackupArchiveManifest, DaemonError> {
    if entries.is_empty() {
        return Err(bad("cannot write empty backup archive"));
    }
    let mut seen = BTreeSet::new();
    let mut payload_hasher = blake3::Hasher::new();
    let mut total_bytes: u64 = 0;
    let mut list = Vec::with_capacity(entries.len());
    for e in entries {
        if !is_canonical(&e.path) || !seen.insert(e.path.as_str()) {
            return Err(bad(format!("invalid or duplicate entry '{}'", e.path)));
        }
        let sz = u64::try_from(e.bytes.len()).unwrap_or(u64::MAX);
        total_bytes = total_bytes.saturating_add(sz);
        payload_hasher.update(&e.bytes);
        list.push(BackupArchiveEntry {
            path: e.path.clone(),
            category: e.category,
            blake3_hash: Blake3Hash::new(blake3::hash(&e.bytes).to_hex().to_string()),
            size_bytes: sz,
        });
    }
    manifest.archive_version = BACKUP_ARCHIVE_VERSION;
    manifest.payload_blake3 = Blake3Hash::new(payload_hasher.finalize().to_hex().to_string());
    manifest.total_bytes = total_bytes;
    manifest.entries = list;
    let json = serde_json::to_vec(&manifest)?;
    let len = u32::try_from(json.len())
        .map_err(|_| DaemonError::Internal("manifest header overflow".into()))?;
    write_private_atomic_with(dest, |writer| {
        writer.write_all(ARCHIVE_MAGIC)?;
        writer.write_all(&len.to_be_bytes())?;
        writer.write_all(&json)?;
        for e in entries {
            writer.write_all(&e.bytes)?;
        }
        Ok(())
    })?;
    Ok(manifest)
}

struct StreamSourceEntry {
    path: String,
    category: Cat,
    source: PathBuf,
}

/// Two-pass streaming archive writer: Pass 1 hashes and secret-scans each source file with a
/// bounded 64 KiB buffer; Pass 2 streams the header and file payloads straight to a private
/// temp file via `BufWriter<File>`, re-verifying size and BLAKE3 hash against Pass 1.
fn write_archive_from_files(
    dest: &Path,
    mut manifest: BackupArchiveManifest,
    sources: &[StreamSourceEntry],
) -> Result<BackupArchiveManifest, DaemonError> {
    if sources.is_empty() {
        return Err(bad("cannot write empty backup archive"));
    }
    let mut seen = BTreeSet::new();
    let mut payload_hasher = blake3::Hasher::new();
    let mut total_bytes: u64 = 0;
    let mut list = Vec::with_capacity(sources.len());
    let mut buf = vec![0_u8; STREAM_BUF_BYTES];

    for src in sources {
        if !is_canonical(&src.path) || !seen.insert(src.path.as_str()) {
            return Err(bad(format!("invalid or duplicate entry '{}'", src.path)));
        }
        let mut file = File::open(&src.source)?;
        let meta = file.metadata()?;
        if src.path.ends_with(".json") && meta.len() <= MAX_JSON_STRUCTURED_SCAN_BYTES {
            let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
            file.read_to_end(&mut bytes)?;
            check_secret_free(&src.path, &bytes)?;
            let sz = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            total_bytes = total_bytes.saturating_add(sz);
            payload_hasher.update(&bytes);
            list.push(BackupArchiveEntry {
                path: src.path.clone(),
                category: src.category,
                blake3_hash: Blake3Hash::new(blake3::hash(&bytes).to_hex().to_string()),
                size_bytes: sz,
            });
            continue;
        }
        let mut reader = BufReader::with_capacity(STREAM_BUF_BYTES, file);
        let mut entry_hasher = blake3::Hasher::new();
        let mut scanner = StreamingSecretScanner::new(&src.path);
        let mut entry_bytes: u64 = 0;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            let chunk = buf
                .get(..n)
                .ok_or_else(|| DaemonError::Internal("stream read length overflow".into()))?;
            scanner.feed(chunk)?;
            entry_hasher.update(chunk);
            payload_hasher.update(chunk);
            entry_bytes = entry_bytes.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        }
        total_bytes = total_bytes.saturating_add(entry_bytes);
        list.push(BackupArchiveEntry {
            path: src.path.clone(),
            category: src.category,
            blake3_hash: Blake3Hash::new(entry_hasher.finalize().to_hex().to_string()),
            size_bytes: entry_bytes,
        });
    }

    manifest.archive_version = BACKUP_ARCHIVE_VERSION;
    manifest.payload_blake3 = Blake3Hash::new(payload_hasher.finalize().to_hex().to_string());
    manifest.total_bytes = total_bytes;
    manifest.entries = list;
    secret_scan::ensure_no_secret(&manifest).map_err(|e| DaemonError::FieldValidation(vec![e]))?;
    let json = serde_json::to_vec(&manifest)?;
    let len = u32::try_from(json.len())
        .map_err(|_| DaemonError::Internal("manifest header overflow".into()))?;

    write_private_atomic_with(dest, |writer| {
        writer.write_all(ARCHIVE_MAGIC)?;
        writer.write_all(&len.to_be_bytes())?;
        writer.write_all(&json)?;
        for (entry, src) in manifest.entries.iter().zip(sources.iter()) {
            let mut reader = BufReader::with_capacity(STREAM_BUF_BYTES, File::open(&src.source)?);
            let mut check_hasher = blake3::Hasher::new();
            let mut written_bytes: u64 = 0;
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                let chunk = buf
                    .get(..n)
                    .ok_or_else(|| DaemonError::Internal("stream read length overflow".into()))?;
                check_hasher.update(chunk);
                writer.write_all(chunk)?;
                written_bytes = written_bytes.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
            }
            if written_bytes != entry.size_bytes
                || check_hasher.finalize().to_hex().as_str() != entry.blake3_hash.as_str()
            {
                return Err(DaemonError::Conflict {
                    message: format!(
                        "Workspace file '{}' changed while creating backup archive; retry",
                        entry.path
                    ),
                    current_version: 0,
                });
            }
        }
        Ok(())
    })?;
    Ok(manifest)
}

struct SnapDirGuard(Option<PathBuf>);

impl Drop for SnapDirGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

struct VerifiedArchiveStream {
    manifest: BackupArchiveManifest,
    /// Byte offsets within the archive file for each entry path.
    entry_offsets: BTreeMap<String, (u64, BackupArchiveEntry)>,
}

/// Streaming archive verifier: validates magic header, manifest, canonical unique paths, exact
/// payload length, whole-payload BLAKE3, per-entry BLAKE3, optional workspace managed/SQLite/
/// secret checks without loading the archive payload into memory.
fn verify_archive_streaming(
    archive_path: &Path,
    check_workspace_rules: bool,
) -> Result<VerifiedArchiveStream, DaemonError> {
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
    let opened = File::open(archive_path)?;
    let opened_meta = opened.metadata()?;
    if !opened_meta.is_file() {
        return Err(bad("backup archive must be a regular non-symlink file"));
    }
    let file_len = opened_meta.len();
    let mut reader = BufReader::with_capacity(STREAM_BUF_BYTES, opened);
    let mut header = [0_u8; 12];
    if reader.read_exact(&mut header).is_err() || &header[..8] != ARCHIVE_MAGIC {
        return Err(bad("not a valid Prometheon backup archive"));
    }
    let manifest_len = usize::try_from(u32::from_be_bytes([
        header[8], header[9], header[10], header[11],
    ]))
    .unwrap_or(usize::MAX);
    let payload_offset = 12_u64.saturating_add(u64::try_from(manifest_len).unwrap_or(u64::MAX));
    if manifest_len == 0 || manifest_len > MAX_MANIFEST_BYTES || payload_offset > file_len {
        return Err(bad("invalid or truncated backup manifest header"));
    }
    let mut manifest_bytes = vec![0_u8; manifest_len];
    reader.read_exact(&mut manifest_bytes)?;
    let manifest: BackupArchiveManifest = serde_json::from_slice(&manifest_bytes)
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
    let actual_payload_len = file_len.saturating_sub(payload_offset);
    if actual_payload_len != manifest.total_bytes {
        return Err(bad("backup payload length mismatch"));
    }

    let mut payload_hasher = blake3::Hasher::new();
    let mut entry_offsets = BTreeMap::new();
    let mut cursor = payload_offset;
    let mut accounted: u64 = 0;
    let mut buf = vec![0_u8; STREAM_BUF_BYTES];

    for entry in &manifest.entries {
        if !is_canonical(&entry.path) {
            return Err(bad(format!("non-canonical entry '{}'", entry.path)));
        }
        if entry_offsets
            .insert(entry.path.clone(), (cursor, entry.clone()))
            .is_some()
        {
            return Err(bad(format!("duplicate entry '{}'", entry.path)));
        }
        let next_accounted = accounted
            .checked_add(entry.size_bytes)
            .ok_or_else(|| bad("offset overflow"))?;
        if next_accounted > actual_payload_len {
            return Err(bad("entry out of bounds"));
        }
        let mut entry_hasher = blake3::Hasher::new();
        let mut remaining = entry.size_bytes;
        let is_small_json = check_workspace_rules
            && entry.path.ends_with(".json")
            && entry.size_bytes <= MAX_JSON_STRUCTURED_SCAN_BYTES;
        let mut json_buf = if is_small_json {
            Vec::with_capacity(usize::try_from(entry.size_bytes).unwrap_or(0))
        } else {
            Vec::new()
        };
        let mut scanner = StreamingSecretScanner::new(&entry.path);
        let mut sqlite_head = Vec::with_capacity(SQLITE_HEADER.len());

        while remaining > 0 {
            let want = usize::try_from(remaining.min(u64::try_from(buf.len()).unwrap_or(65536)))
                .unwrap_or(buf.len());
            let slice = buf
                .get_mut(..want)
                .ok_or_else(|| DaemonError::Internal("stream slice overflow".into()))?;
            reader
                .read_exact(slice)
                .map_err(|_| bad("entry out of bounds"))?;
            payload_hasher.update(slice);
            entry_hasher.update(slice);
            if check_workspace_rules {
                if entry.path == "store.db" && sqlite_head.len() < SQLITE_HEADER.len() {
                    let take = (SQLITE_HEADER.len() - sqlite_head.len()).min(slice.len());
                    if let Some(part) = slice.get(..take) {
                        sqlite_head.extend_from_slice(part);
                    }
                }
                if is_small_json {
                    json_buf.extend_from_slice(slice);
                } else {
                    scanner.feed(slice)?;
                }
            }
            remaining = remaining.saturating_sub(u64::try_from(want).unwrap_or(u64::MAX));
        }

        if entry_hasher.finalize().to_hex().as_str() != entry.blake3_hash.as_str() {
            return Err(bad(format!("entry '{}' BLAKE3 mismatch", entry.path)));
        }
        if check_workspace_rules {
            if !is_managed(&entry.path) {
                return Err(bad(format!("disallowed workspace path '{}'", entry.path)));
            }
            if entry.path == "store.db" && sqlite_head.as_slice() != SQLITE_HEADER {
                return Err(bad("store.db entry is not a valid SQLite database"));
            }
            if is_small_json {
                check_secret_free(&entry.path, &json_buf)?;
            }
        }
        cursor = cursor
            .checked_add(entry.size_bytes)
            .ok_or_else(|| bad("offset overflow"))?;
        accounted = next_accounted;
    }

    if accounted != actual_payload_len {
        return Err(bad("backup payload has trailing unindexed bytes"));
    }
    if payload_hasher.finalize().to_hex().as_str() != manifest.payload_blake3.as_str() {
        return Err(bad("backup payload BLAKE3 checksum mismatch"));
    }
    Ok(VerifiedArchiveStream {
        manifest,
        entry_offsets,
    })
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

    let mut sources = Vec::new();
    let mut meta = WorkspaceSnapshotMeta {
        schema_version: u32::try_from(WORKSPACE_SCHEMA_VERSION).unwrap_or(0),
        ..WorkspaceSnapshotMeta::default()
    };
    let snap_guard = SnapDirGuard(snap_dir);
    if let Some(dir) = snap_guard.0.as_ref() {
        let tmp = dir.join("store.sqlite");
        snapshot_sqlite_file(&paths.store_db, &tmp).await?;
        meta = read_workspace_snapshot_meta(&tmp).await?;
        sources.push(StreamSourceEntry {
            path: "store.db".into(),
            category: Cat::Database,
            source: tmp,
        });
    }

    let root = paths.root.clone();
    let dest_write = dest.clone();
    let project_id = options.project_id;
    let workspace_name = options.workspace_name;
    let manifest = tokio::task::spawn_blocking(move || {
        let _snap_guard = snap_guard;
        for (rel, full, _) in walk_regular_files(&root)? {
            if rel == "store.db" || !is_managed(&rel) {
                continue;
            }
            sources.push(StreamSourceEntry {
                category: classify_workspace_path(&rel),
                path: rel,
                source: full,
            });
        }
        sources.sort_by(|a, b| a.path.cmp(&b.path));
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
        write_archive_from_files(&dest_write, m, &sources)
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
) -> Result<(VerifiedArchiveStream, RestorePreview, Vec<String>), DaemonError> {
    let paths_owned = paths.clone();
    let archive_owned = archive_path.to_path_buf();
    let (arch, cur, has_store_db) = tokio::task::spawn_blocking(move || {
        no_symlink(&paths_owned.workspace_root, "workspace root")?;
        no_symlink(&paths_owned.root, "workspace store")?;
        let arch = verify_archive_streaming(&archive_owned, true)?;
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
        for rel in arch.entry_offsets.keys() {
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

fn apply_files_streaming(
    paths: &WorkspacePaths,
    archive_path: &Path,
    stream: &VerifiedArchiveStream,
    prev: &[String],
    written: &mut Vec<String>,
) -> Result<(), DaemonError> {
    storage_compat::create_private_dirs(&paths.root)?;
    for suffix in ["-wal", "-shm"] {
        let mut s = paths.store_db.as_os_str().to_owned();
        s.push(suffix);
        remove_if_exists(Path::new(&s))?;
    }
    let mut file = File::open(archive_path)?;
    let mut buf = vec![0_u8; STREAM_BUF_BYTES];

    let db_first = stream
        .entry_offsets
        .get("store.db")
        .map(|entry| ("store.db", entry))
        .into_iter();
    let rest = stream
        .entry_offsets
        .iter()
        .filter(|(k, _)| k.as_str() != "store.db")
        .map(|(k, v)| (k.as_str(), v));

    for (rel, (offset, entry)) in db_first.chain(rest) {
        let dest = safe_target(&paths.root, rel)?;
        file.seek(SeekFrom::Start(*offset))?;
        write_private_atomic_with(&dest, |writer| {
            let mut hasher = blake3::Hasher::new();
            let mut remaining = entry.size_bytes;
            while remaining > 0 {
                let want =
                    usize::try_from(remaining.min(u64::try_from(buf.len()).unwrap_or(65536)))
                        .unwrap_or(buf.len());
                let slice = buf
                    .get_mut(..want)
                    .ok_or_else(|| DaemonError::Internal("stream slice overflow".into()))?;
                file.read_exact(slice)
                    .map_err(|_| bad("archive truncated during restore"))?;
                hasher.update(slice);
                writer.write_all(slice)?;
                remaining = remaining.saturating_sub(u64::try_from(want).unwrap_or(u64::MAX));
            }
            if hasher.finalize().to_hex().as_str() != entry.blake3_hash.as_str() {
                return Err(bad(format!(
                    "entry '{}' BLAKE3 mismatch during restore",
                    entry.path
                )));
            }
            Ok(())
        })?;
        written.push(rel.to_owned());
    }
    for old in prev {
        if !stream.entry_offsets.contains_key(old) {
            remove_if_exists(&safe_target(&paths.root, old)?)?;
        }
    }
    Ok(())
}

/// Validates compatibility/checksums via streaming, snapshots live state to a fallback archive
/// before replacing files, and rolls back automatically from that fallback archive on failure.
pub async fn restore_workspace_backup(
    paths: &WorkspacePaths,
    archive_path: &Path,
) -> Result<RestoreResult, DaemonError> {
    let (stream, preview, cur) = validate_for_workspace(paths, archive_path).await?;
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
            project_id: stream.manifest.project_id.clone(),
            workspace_name: stream.manifest.workspace_name.clone(),
            destination: Some(default_backup_path(paths, "pre-restore-fallback")),
        };
        Some(create_workspace_backup(paths, opts).await?.path)
    };
    let paths_owned = paths.clone();
    let archive_owned = archive_path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut written = Vec::new();
        match apply_files_streaming(&paths_owned, &archive_owned, &stream, &cur, &mut written) {
            Ok(()) => Ok(RestoreResult {
                preview,
                fallback_backup_path,
            }),
            Err(err) => {
                if let Some(fb) = &fallback_backup_path {
                    let rb = verify_archive_streaming(fb, false).and_then(|fb_stream| {
                        apply_files_streaming(
                            &paths_owned,
                            fb,
                            &fb_stream,
                            &written,
                            &mut Vec::new(),
                        )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streaming_backup_catches_secret_straddling_chunk_boundary_and_restores_large_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws = tmp.path().join("ws");
        let paths = WorkspacePaths::of(&ws);
        std::fs::create_dir_all(&paths.documents)?;

        // Place a forbidden OpenAI-style key straddling the 64 KiB streaming read boundary.
        let mut bad_doc = vec![b' '; STREAM_BUF_BYTES - 10];
        bad_doc.extend_from_slice(b"sk-boundary1234567890abcdef123456 ");
        bad_doc.extend_from_slice(&vec![b'b'; 2048]);
        std::fs::write(paths.documents.join("boundary.txt"), &bad_doc)?;

        let blocked = tmp.path().join("blocked.prometheon-backup");
        let err = create_workspace_backup(
            &paths,
            CreateBackupOptions {
                destination: Some(blocked.clone()),
                ..Default::default()
            },
        )
        .await;
        assert!(
            matches!(err, Err(DaemonError::FieldValidation(ref f)) if f[0].code == "forbidden_secret"),
            "secret crossing 64 KiB chunk boundary must be caught: {err:?}"
        );
        assert!(!blocked.exists(), "blocked backup must leave no file");

        // Replace with a clean multi-chunk payload (>256 KiB) and verify streaming create + restore.
        let clean_doc = vec![b'z'; STREAM_BUF_BYTES * 5 + 123];
        std::fs::write(paths.documents.join("boundary.txt"), &clean_doc)?;
        let archive = tmp.path().join("clean.prometheon-backup");
        let created = create_workspace_backup(
            &paths,
            CreateBackupOptions {
                destination: Some(archive.clone()),
                ..Default::default()
            },
        )
        .await?;
        assert_eq!(created.manifest.entries.len(), 1);
        assert_eq!(
            created.manifest.total_bytes,
            u64::try_from(clean_doc.len())?
        );

        std::fs::write(paths.documents.join("boundary.txt"), b"mutated")?;
        let restored = restore_workspace_backup(&paths, &archive).await?;
        assert!(restored.fallback_backup_path.is_some());
        assert_eq!(
            std::fs::read(paths.documents.join("boundary.txt"))?,
            clean_doc
        );
        Ok(())
    }
}

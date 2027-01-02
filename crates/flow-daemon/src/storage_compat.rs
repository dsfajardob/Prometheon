//! Storage compatibility at the daemon's edge: the default data folder in the OS data home,
//! private permissions for what the app creates, and versioned SQLite migrations with a backup
//! beside the store. The decisions are `flow_engine::storage_compat`'s; this module does the I/O.

pub use flow_harnesses::platform::paths::{DATA_HOME_DIR_NAME, data_home_for};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use flow_contracts::{StorageVersionHeader, UnknownKeys};
use flow_engine::{
    PreMigrationBackup, SchemaCompatibility, evaluate_schema_compatibility, select_backups_to_prune,
};
use sqlx::{Connection, SqliteConnection, SqlitePool, sqlite::SqliteConnectOptions};

use crate::{db::now_unix_ms, error::DaemonError};

/// Marks a pre-migration backup: `<store>.pre-migration.<created ms>.v<schema>.bak`.
const BACKUP_MARKER: &str = ".pre-migration.";
const PRIVATE_DIR_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;

/// The data folder used when neither `--data-dir` nor `FLOW_DATA_DIR` is given: this computer's
/// [`flow_harnesses::platform_data_dir`], `FLOW_DATA_DIR` left to the caller.
#[must_use]
pub fn default_data_dir() -> Option<PathBuf> {
    flow_harnesses::platform_data_dir(flow_harnesses::native_platform_services().as_ref(), |_| {
        None
    })
}

/// Sets `mode` on `path` itself, never through a symlink: a symlink is left alone.
#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Ok(());
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Creates `dir` and the folders above it that are missing, making only the folders it creates
/// private (0700 on Unix): a folder that already existed keeps its permissions.
pub fn create_private_dirs(dir: &Path) -> std::io::Result<()> {
    let missing: Vec<&Path> = dir
        .ancestors()
        .take_while(|p| !p.as_os_str().is_empty() && !p.exists())
        .collect();
    std::fs::create_dir_all(dir)?;
    for created in missing {
        set_mode(created, PRIVATE_DIR_MODE)?;
    }
    Ok(())
}

/// Makes the app's file at `path` private (0600 on Unix) when it exists.
pub fn make_file_private(path: &Path) -> std::io::Result<()> {
    match set_mode(path, PRIVATE_FILE_MODE) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Marks a materialized file read-only (`0444` on Unix, read-only attribute on Windows).
#[cfg(unix)]
pub(crate) async fn set_readonly_file(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
        .await
        .map_err(|e| e.to_string())
}

/// Marks a materialized file read-only (`0444` on Unix, read-only attribute on Windows).
#[cfg(not(unix))]
pub(crate) async fn set_readonly_file(path: &Path) -> Result<(), String> {
    let mut perms = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|e| e.to_string())?
        .permissions();
    perms.set_readonly(true);
    tokio::fs::set_permissions(path, perms)
        .await
        .map_err(|e| e.to_string())
}

/// Marks a materialized directory read-only (`0555` on Unix; no-op on Windows).
#[cfg(unix)]
pub(crate) async fn set_readonly_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o555))
        .await
        .map_err(|e| e.to_string())
}

/// Marks a materialized directory read-only (`0555` on Unix; no-op on Windows).
#[cfg(not(unix))]
pub(crate) async fn set_readonly_dir(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Restores owner write permissions on a single non-symlink entry using already-fetched metadata.
fn clear_readonly_entry_meta(path: &Path, meta: &std::fs::Metadata) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if meta.is_dir() { 0o700 } else { 0o600 };
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[expect(
                clippy::permissions_set_readonly_false,
                reason = "Windows requires clearing the read-only attribute before modifying or deleting read-only run/blob entries"
            )]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

/// Restores owner write permission on a single non-symlink directory so new entries can be added.
pub(crate) fn clear_readonly_dir_no_links(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return;
    }
    clear_readonly_entry_meta(path, &meta);
}

/// Recursively restores owner write permissions across `path` without ever following symlinks, so
/// read-only materialized trees (`runs/<run_id>/art`, `runs/<run_id>/media`) can be removed.
pub(crate) fn clear_readonly_recursive_no_links(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    clear_readonly_entry_meta(path, &meta);
    if meta.is_dir()
        && let Ok(entries) = std::fs::read_dir(path)
    {
        for entry in entries.flatten() {
            clear_readonly_recursive_no_links(&entry.path());
        }
    }
}

/// Clears Windows read-only attributes on a stored blob file before deletion (no-op on Unix, where
/// unlinking depends on parent directory permissions). Never follows symlinks.
#[cfg(windows)]
pub(crate) fn allow_readonly_file_removal(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if !meta.file_type().is_symlink() {
        clear_readonly_entry_meta(path, &meta);
    }
}

/// Clears Windows read-only attributes on a stored blob file before deletion (no-op on Unix).
#[cfg(not(windows))]
pub(crate) fn allow_readonly_file_removal(_path: &Path) {}

/// Best-effort Unix parent-directory fsync after an atomic rename so the directory entry survives
/// power loss on filesystems that do not order metadata commits automatically.
pub(crate) fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(dir) = std::fs::File::open(parent)
        && let Err(err) = dir.sync_all()
    {
        tracing::debug!(
            dir = %parent.display(),
            error = %err,
            "parent directory sync_all failed after atomic rename"
        );
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Makes a SQLite store private before it is opened: creates it empty with 0600 when missing (so
/// its `-wal` and `-shm` files start with the same mode) and sets 0600 on the files that exist.
pub fn prepare_private_sqlite_file(path: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, PRIVATE_FILE_MODE);
    options.open(path)?;
    ["", "-wal", "-shm"]
        .into_iter()
        .try_for_each(|suffix| make_file_private(&sidecar(path, suffix)))
}

/// Reads the schema version of the SQLite store at `path` without writing to it, and refuses a
/// store newer than `app_schema_version` with upgrade guidance. `None` when there is no store yet.
pub async fn check_store_version(
    path: &Path,
    app_schema_version: u32,
) -> Result<Option<u32>, DaemonError> {
    match tokio::fs::metadata(path).await {
        Ok(meta) if meta.len() > 0 => {}
        Ok(_) => return Ok(None),
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    let options = SqliteConnectOptions::new().filename(path).read_only(true);
    let mut conn = SqliteConnection::connect_with(&options).await?;
    let raw: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut conn)
        .await?;
    conn.close().await?;
    let stored = u32::try_from(raw).map_err(|_| {
        DaemonError::Database(format!(
            "{} has an invalid schema version {raw}",
            path.display()
        ))
    })?;
    match newer_store_message(path, stored, app_schema_version) {
        Some(message) => Err(DaemonError::NewerStore(message)),
        None => Ok(Some(stored)),
    }
}

/// The upgrade guidance for the store at `path` stamped `stored`, when that schema is newer than
/// `app_schema_version`; `None` when this app can read and write it.
#[must_use]
pub fn newer_store_message(path: &Path, stored: u32, app_schema_version: u32) -> Option<String> {
    let header = StorageVersionHeader {
        schema_version: stored,
        app_version: None,
        extra: UnknownKeys::new(),
    };
    match evaluate_schema_compatibility(&header, app_schema_version, env!("CARGO_PKG_VERSION")) {
        newer @ SchemaCompatibility::NewerUnsupported { .. } => Some(format!(
            "{}: {newer}. Install a newer Prometheon to change it; this version leaves it as it is.",
            path.display()
        )),
        SchemaCompatibility::UpToDate { .. } | SchemaCompatibility::NeedsUpgrade { .. } => None,
    }
}

/// Runs `migrate` on the store at `path`, opened as `pool`. The caller holds the store folder's
/// write lock (the writable opens do). When the stored schema (`stored`, from
/// [`check_store_version`]) is older than `app_schema_version`, the store is first copied beside
/// itself as a pre-migration backup. A failed migration puts that copy back (closing `pool`) and
/// returns the migration's error with the backup named; a successful one prunes older backups so
/// the newest five remain, the one just taken always among them.
pub async fn migrate_with_backup<M>(
    pool: &SqlitePool,
    path: &Path,
    stored: Option<u32>,
    app_schema_version: u32,
    migrate: M,
) -> Result<(), DaemonError>
where
    M: AsyncFnOnce(&SqlitePool) -> Result<(), DaemonError>,
{
    let backup = match stored {
        Some(from) if from < app_schema_version => {
            if migration_failed_before(path) {
                return Err(DaemonError::Internal(format!(
                    "upgrading {} failed earlier since this daemon started; it is left as it \
                     was. Restart Prometheon to try again",
                    path.display()
                )));
            }
            Some(back_up(pool, path, from).await?)
        }
        Some(_) | None => None,
    };
    match (migrate(pool).await, backup) {
        (Ok(()), Some(backup)) => {
            if let Err(err) = prune_backups(&backup).await {
                tracing::warn!(backup = %backup.display(), error = %err, "failed to prune old pre-migration backups");
            }
            Ok(())
        }
        (Ok(()), None) => Ok(()),
        (Err(err), None) => Err(err),
        (Err(err), Some(backup)) => {
            pool.close().await;
            remember_failed_migration(path);
            let note = match restore(&backup, path).await {
                Ok(()) => format!("the store was restored from {}", backup.display()),
                Err(io) => format!(
                    "restoring the store from {} failed ({io}); restore it by hand",
                    backup.display()
                ),
            };
            tracing::warn!(store = %path.display(), error = %err, "{note}");
            // Older backups are pruned on this path too (never the one just taken), so a
            // migration that keeps failing cannot fill the disk with copies.
            if let Err(err) = prune_backups(&backup).await {
                tracing::warn!(backup = %backup.display(), error = %err, "failed to prune old pre-migration backups");
            }
            Err(DaemonError::MigrationFailed {
                source: Box::new(err),
                note,
            })
        }
    }
}

/// Puts `backup` over the store at `path` atomically. The half-migrated store's `-wal`/`-shm`
/// are removed first, while the store is still the one being thrown away, so no open can
/// replay their frames onto the restored file; if one cannot be removed, nothing is renamed and
/// the error says so. Then a copy synced to disk in the same folder is renamed over the store.
async fn restore(backup: &Path, path: &Path) -> std::io::Result<()> {
    let backup_owned = backup.to_path_buf();
    let archive =
        tokio::task::spawn_blocking(move || crate::backup::read_verified_archive(&backup_owned))
            .await
            .map_err(std::io::Error::other)?
            .map_err(|err| std::io::Error::new(ErrorKind::InvalidData, err.to_string()))?;
    let expected_name = path.file_name().and_then(|n| n.to_str());
    let db_bytes = expected_name
        .and_then(|name| archive.files.get(name))
        .or_else(|| {
            (archive.files.len() == 1)
                .then(|| archive.files.values().next())
                .flatten()
        })
        .ok_or_else(|| {
            std::io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "pre-migration archive {} does not contain {}",
                    backup.display(),
                    expected_name.unwrap_or("database")
                ),
            )
        })?;
    for suffix in ["-wal", "-shm"] {
        let stale = sidecar(path, suffix);
        match tokio::fs::remove_file(&stale).await {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                return Err(std::io::Error::new(
                    err.kind(),
                    format!(
                        "{} could not be removed ({err}), so the store was not replaced",
                        stale.display()
                    ),
                ));
            }
            Ok(()) | Err(_) => {}
        }
    }
    let tmp = sidecar(path, ".restore.tmp");
    let copied = async {
        let tmp_write = tmp.clone();
        let bytes = db_bytes.clone();
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            use std::io::Write;
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, PRIVATE_FILE_MODE);
            let mut file = opts.open(&tmp_write)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            make_file_private(&tmp_write)
        })
        .await
        .map_err(std::io::Error::other)??;
        tokio::fs::rename(&tmp, path).await?;
        let target = path.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || sync_parent_dir(&target)).await;
        Ok(())
    }
    .await;
    if let Err(err) = copied {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }
    Ok(())
}

/// Stores whose migration failed since this daemon started: they are not backed up and migrated
/// again on every open (each try would copy the whole store) until the next start.
static FAILED_MIGRATIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<PathBuf>>,
> = std::sync::LazyLock::new(Default::default);

fn migration_failed_before(path: &Path) -> bool {
    FAILED_MIGRATIONS
        .lock()
        .map_or(true, |failed| failed.contains(path))
}

fn remember_failed_migration(path: &Path) {
    if let Ok(mut failed) = FAILED_MIGRATIONS.lock() {
        failed.insert(path.to_path_buf());
    }
}

async fn back_up(pool: &SqlitePool, path: &Path, from: u32) -> Result<PathBuf, DaemonError> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Err(DaemonError::Internal(format!(
            "cannot back up {}",
            path.display()
        )));
    };
    let backup = dir.join(format!(
        "{name}{BACKUP_MARKER}{}.v{from}.bak",
        now_unix_ms()
    ));
    let tmp_sqlite = sidecar(&backup, ".sqlite.tmp");
    if tmp_sqlite.to_str().is_none() {
        return Err(DaemonError::BadRequest(format!(
            "the store path {} is not valid UTF-8, so it cannot be backed up before its upgrade; \
             move the folder to a UTF-8 path",
            path.display()
        )));
    }
    let snap = async {
        crate::db::vacuum_into_path(pool, &tmp_sqlite).await?;
        Ok::<Vec<u8>, DaemonError>(tokio::fs::read(&tmp_sqlite).await?)
    }
    .await;
    let _ = tokio::fs::remove_file(&tmp_sqlite).await;
    let db_bytes = snap?;
    let backup_write = backup.clone();
    let db_name = name.to_owned();
    tokio::task::spawn_blocking(move || {
        crate::backup::write_single_db_archive(&backup_write, &db_name, from, db_bytes)
    })
    .await
    .map_err(|err| DaemonError::Internal(format!("pre-migration backup task failed: {err}")))??;
    Ok(backup)
}

/// Deletes the pre-migration copies beside the store at `path` taken from a schema older than
/// `schema`, and what a copy stopped half way left of its temporary file.
pub async fn remove_backups_older_than(path: &Path, schema: u32) -> std::io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return Ok(());
    };
    let prefix = format!("{name}{BACKUP_MARKER}");
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        // `<created ms>.v<schema>.bak`, perhaps followed by `.sqlite.tmp`.
        let from = (file_name.strip_prefix(&prefix)).and_then(|rest| {
            rest.split('.')
                .nth(1)?
                .strip_prefix('v')?
                .parse::<u32>()
                .ok()
        });
        if from.is_some_and(|from| from < schema) {
            tokio::fs::remove_file(entry.path()).await?;
        }
    }
    Ok(())
}

/// Deletes the oldest pre-migration backups beside `kept` (the one just taken) so five remain.
/// `kept` ranks newest whatever its name says, so it is never deleted.
async fn prune_backups(kept: &Path) -> std::io::Result<()> {
    let (Some(dir), Some(kept_name)) = (kept.parent(), kept.file_name().and_then(|n| n.to_str()))
    else {
        return Ok(());
    };
    let Some((store_name, _)) = kept_name.split_once(BACKUP_MARKER) else {
        return Ok(());
    };
    let prefix = format!("{store_name}{BACKUP_MARKER}");
    let mut found = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let created = if file_name == kept_name {
            Some(u64::MAX)
        } else {
            file_name
                .strip_prefix(&prefix)
                .filter(|rest| rest.ends_with(".bak"))
                .and_then(|rest| rest.split('.').next()?.parse().ok())
        };
        if let Some(created_at_ms) = created {
            found.push(PreMigrationBackup {
                file_name,
                created_at_ms,
            });
        }
    }
    for stale in select_backups_to_prune(&found) {
        if stale != kept_name {
            tokio::fs::remove_file(dir.join(stale)).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn readonly_file_and_dir_helpers_lock_and_clear_recursively_without_following_symlinks()
    -> TestResult {
        let tmp = tempfile::TempDir::new()?;
        let root = tmp.path().join("readonly-tree");
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested)?;
        let file = nested.join("ref.png");
        std::fs::write(&file, b"png-bytes")?;

        let outside = tmp.path().join("outside.txt");
        std::fs::write(&outside, b"outside")?;
        set_readonly_file(&outside)
            .await
            .map_err(|e| format!("set_readonly_file outside failed: {e}"))?;

        #[cfg(unix)]
        {
            let link = nested.join("outside-link");
            std::os::unix::fs::symlink(&outside, &link)?;
        }

        set_readonly_file(&file)
            .await
            .map_err(|e| format!("set_readonly_file failed: {e}"))?;
        set_readonly_dir(&nested)
            .await
            .map_err(|e| format!("set_readonly_dir nested failed: {e}"))?;
        set_readonly_dir(&root)
            .await
            .map_err(|e| format!("set_readonly_dir root failed: {e}"))?;

        assert!(std::fs::symlink_metadata(&file)?.permissions().readonly());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::symlink_metadata(&file)?.permissions().mode() & 0o777,
                0o444
            );
            assert_eq!(
                std::fs::symlink_metadata(&root)?.permissions().mode() & 0o777,
                0o555
            );
        }

        // Single-directory helper unlocks only `root`, leaving nested files read-only.
        clear_readonly_dir_no_links(&root);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::symlink_metadata(&root)?.permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::symlink_metadata(&file)?.permissions().mode() & 0o777,
                0o444
            );
        }

        // Recursive helper unlocks the entire tree while never following symlinks outside.
        clear_readonly_recursive_no_links(&root);
        assert!(!std::fs::symlink_metadata(&file)?.permissions().readonly());
        assert!(
            std::fs::symlink_metadata(&outside)?
                .permissions()
                .readonly(),
            "symlink target outside the tree must remain untouched"
        );
        std::fs::remove_dir_all(&root)?;
        assert!(!root.exists());

        // Single-file removal helper allows unlinking a read-only blob cleanly on all OSes.
        allow_readonly_file_removal(&outside);
        std::fs::remove_file(&outside)?;
        assert!(!outside.exists());
        Ok(())
    }
}

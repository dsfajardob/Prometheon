//! Storage compatibility at the daemon's edge: the default data folder in the OS data home,
//! private permissions for what the app creates, and versioned SQLite migrations with a backup
//! beside the store. The decisions are `flow_engine::storage_compat`'s; this module does the I/O.

use std::{
    ffi::OsString,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use flow_contracts::{StorageVersionHeader, UnknownKeys};
use flow_engine::{
    PreMigrationBackup, SchemaCompatibility, evaluate_schema_compatibility, select_backups_to_prune,
};
use sqlx::{Connection, SqliteConnection, SqlitePool, sqlite::SqliteConnectOptions};

use crate::{db::now_unix_ms, error::DaemonError};

/// The folder under the OS data home that holds Prometheon's app data.
pub const DATA_HOME_DIR_NAME: &str = "Prometheon";
/// Marks a pre-migration backup: `<store>.pre-migration.<created ms>.v<schema>.bak`.
const BACKUP_MARKER: &str = ".pre-migration.";
const PRIVATE_DIR_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;

/// The default data folder on `os` (`std::env::consts::OS`), read from the environment through
/// `env`: Application Support on macOS, `%APPDATA%` on Windows and the XDG data home elsewhere.
/// `None` when the variables it needs are unset or not absolute.
#[must_use]
pub fn data_home_for(os: &str, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name: &str| {
        env(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let base = match os {
        "macos" => var("HOME")?.join("Library").join("Application Support"),
        "windows" => var("APPDATA")?,
        _ => var("XDG_DATA_HOME").or_else(|| var("HOME").map(|home| home.join(".local/share")))?,
    };
    Some(base.join(DATA_HOME_DIR_NAME))
}

/// The data folder used when neither `--data-dir` nor `FLOW_DATA_DIR` is given.
#[must_use]
pub fn default_data_dir() -> Option<PathBuf> {
    data_home_for(std::env::consts::OS, |name| std::env::var_os(name))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Creates the app's own folder `dir` and makes it private (0700 on Unix), also when it existed.
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    set_mode(dir, PRIVATE_DIR_MODE)
}

/// Creates `dir` and the folders above it that are missing, making only the folders it creates
/// private (0700 on Unix): a folder that already existed keeps its permissions.
pub fn create_private_dirs(dir: &Path) -> std::io::Result<()> {
    let missing: Vec<&Path> = dir
        .ancestors()
        .take_while(|p| !p.as_os_str().is_empty() && !p.exists())
        .collect();
    std::fs::create_dir_all(dir)?;
    missing
        .into_iter()
        .try_for_each(|created| set_mode(created, PRIVATE_DIR_MODE))
}

/// Makes the app's file at `path` private (0600 on Unix) when it exists.
pub fn make_file_private(path: &Path) -> std::io::Result<()> {
    match set_mode(path, PRIVATE_FILE_MODE) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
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
    let header = StorageVersionHeader {
        schema_version: stored,
        app_version: None,
        extra: UnknownKeys::new(),
    };
    match evaluate_schema_compatibility(&header, app_schema_version, env!("CARGO_PKG_VERSION")) {
        newer @ SchemaCompatibility::NewerUnsupported { .. } => {
            Err(DaemonError::NewerStore(format!(
                "{}: {newer}. Install a newer Prometheon to change it; this version leaves it as it is.",
                path.display()
            )))
        }
        SchemaCompatibility::UpToDate { .. } | SchemaCompatibility::NeedsUpgrade { .. } => {
            Ok(Some(stored))
        }
    }
}

/// Runs `migrate` on the store at `path`, opened as `pool`. When the stored schema (`stored`, from
/// [`check_store_version`]) is older than `app_schema_version`, the store is first copied beside
/// itself as a pre-migration backup (keeping the newest five), and a failed migration puts that
/// copy back before returning the error. `pool` is closed when the backup is restored.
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
        Some(from) if from < app_schema_version => Some(back_up(pool, path, from).await?),
        Some(_) | None => None,
    };
    let (err, backup) = match (migrate(pool).await, backup) {
        (Ok(()), _) => return Ok(()),
        (Err(err), None) => return Err(err),
        (Err(err), Some(backup)) => (err, backup),
    };
    pool.close().await;
    for suffix in ["-wal", "-shm"] {
        match tokio::fs::remove_file(sidecar(path, suffix)).await {
            Err(io) if io.kind() != ErrorKind::NotFound => return Err(io.into()),
            Ok(()) | Err(_) => {}
        }
    }
    tokio::fs::copy(&backup, path).await?;
    tracing::warn!(store = %path.display(), backup = %backup.display(), error = %err,
        "store migration failed; restored the pre-migration backup");
    Err(err)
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
    sqlx::query("VACUUM INTO ?1")
        .bind(backup.to_string_lossy().into_owned())
        .execute(pool)
        .await?;
    make_file_private(&backup)?;
    let prefix = format!("{name}{BACKUP_MARKER}");
    let mut found = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let created = file_name
            .strip_prefix(&prefix)
            .filter(|rest| rest.ends_with(".bak"))
            .and_then(|rest| rest.split('.').next()?.parse().ok());
        if let Some(created_at_ms) = created {
            found.push(PreMigrationBackup {
                file_name,
                created_at_ms,
            });
        }
    }
    for stale in select_backups_to_prune(&found) {
        tokio::fs::remove_file(dir.join(stale)).await?;
    }
    Ok(backup)
}

//! Exclusive single-writer directory lock reusable across data and workspace folders.
//!
//! Uses an OS-level exclusive lock ([`File::try_lock`]) on [`LOCK_FILE_NAME`] so mutual exclusion
//! is kernel-enforced across both separate processes and duplicate handles in the same process,
//! without the classic `flock` + `unlink` inode race. Holder metadata lives in the separate
//! [`LOCK_OWNER_FILE_NAME`] JSON file so contending processes on Windows (where `LockFileEx`
//! blocks reads on the locked file itself) can still read and name the process holding the lock.

use std::{
    fmt,
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use flow_harnesses::is_process_alive;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::DaemonError;

/// Locks a [`Mutex`], logging a structured error naming the caller site if a prior panic poisoned
/// it before recovering the inner guard. Workspace policy denies `expect_used` and `unwrap_used`,
/// so this centralizes recovery without silently masking poisoned locks.
#[track_caller]
pub(crate) fn lock_mutex<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| {
        let loc = std::panic::Location::caller();
        tracing::error!(
            file = loc.file(),
            line = loc.line(),
            "mutex poisoned; recovering inner state"
        );
        poisoned.into_inner()
    })
}

/// Acquires a shared [`RwLock`] read guard, logging the caller location if poisoned before
/// recovering.
#[track_caller]
pub(crate) fn read_rwlock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| {
        let loc = std::panic::Location::caller();
        tracing::error!(
            file = loc.file(),
            line = loc.line(),
            "rwlock read poisoned; recovering inner state"
        );
        poisoned.into_inner()
    })
}

/// Acquires an exclusive [`RwLock`] write guard, logging the caller location if poisoned before
/// recovering.
#[track_caller]
pub(crate) fn write_rwlock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|poisoned| {
        let loc = std::panic::Location::caller();
        tracing::error!(
            file = loc.file(),
            line = loc.line(),
            "rwlock write poisoned; recovering inner state"
        );
        poisoned.into_inner()
    })
}

/// OS-locked sentinel file inside a locked directory (never unlinked so every opener targets the
/// same inode and Windows never hits delete-pending errors).
pub const LOCK_FILE_NAME: &str = ".writer.lock";

/// JSON metadata file naming the process currently holding [`LOCK_FILE_NAME`].
pub const LOCK_OWNER_FILE_NAME: &str = ".writer.lock.owner";

const OWNER_READ_RETRIES: usize = 5;
const OWNER_READ_RETRY_DELAY: Duration = Duration::from_millis(10);

/// Process identity recorded in [`LOCK_OWNER_FILE_NAME`] while a directory lock is held.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockOwner {
    pub pid: u32,
    pub process: String,
    pub since_unix_secs: u64,
}

impl fmt::Display for LockOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "'{}' (pid {}, since unix {})",
            self.process, self.pid, self.since_unix_secs
        )
    }
}

/// Errors returned by [`acquire_dir_lock`].
#[derive(Debug, Error)]
pub enum DirLockError {
    #[error("{}", format_already_locked(.dir, .holder.as_ref()))]
    AlreadyLocked {
        dir: PathBuf,
        holder: Option<LockOwner>,
    },
    #[error("directory lock I/O error at '{}': {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

fn format_already_locked(dir: &Path, holder: Option<&LockOwner>) -> String {
    if dir.file_name().and_then(|name| name.to_str()) == Some(flow_contracts::WORKSPACE_DIR_NAME) {
        let folder = dir.parent().unwrap_or(dir);
        return match holder {
            Some(owner) => format!(
                "another Prometheon instance ({owner}) is using this folder ('{}')",
                folder.display()
            ),
            None => format!(
                "another Prometheon instance is using this folder ('{}')",
                folder.display()
            ),
        };
    }
    match holder {
        Some(owner) => format!(
            "directory '{}' is already locked by process {owner}; stop that process or start with a different --data-dir",
            dir.display()
        ),
        None => format!(
            "directory '{}' is already locked by another process; stop that process or start with a different --data-dir",
            dir.display()
        ),
    }
}

/// RAII guard holding an exclusive single-writer lock on a directory until [`Self::release`] is
/// called or the guard is dropped.
#[derive(Debug)]
pub struct DirectoryLock {
    owner_path: PathBuf,
    lock_file: Mutex<Option<File>>,
    took_over_stale: bool,
}

impl DirectoryLock {
    /// Returns `true` when acquiring this lock replaced a stale [`LOCK_OWNER_FILE_NAME`] left
    /// behind by a dead process.
    #[must_use]
    pub(crate) fn took_over_stale(&self) -> bool {
        self.took_over_stale
    }

    /// Idempotently removes [`LOCK_OWNER_FILE_NAME`] and releases the OS file lock.
    pub fn release(&self) {
        let mut guard = lock_mutex(&self.lock_file);
        let Some(file) = guard.take() else {
            return;
        };

        if let Err(err) = fs::remove_file(&self.owner_path)
            && err.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(
                path = %self.owner_path.display(),
                error = %err,
                "failed to remove directory lock owner file on release"
            );
        }

        if let Err(err) = file.unlock() {
            tracing::warn!(
                path = %self.owner_path.display(),
                error = %err,
                "failed to unlock directory lock file on release"
            );
        }
        drop(file);
    }
}

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        self.release();
    }
}

/// Acquires an exclusive single-writer lock on `dir`, creating `dir` if needed (0700 on Unix
/// when it creates it, for example `<workspace>/.prometheon/`; an existing folder keeps its mode).
///
/// - Refuses immediately with [`DirLockError::AlreadyLocked`] (naming the holding process, PID,
///   and start timestamp) when another live writer holds the lock.
/// - Takes over a stale lock left behind by a crashed/dead process (the OS releases the file lock
///   when the holder exits, and any leftover [`LOCK_OWNER_FILE_NAME`] is logged and replaced).
/// - Removes [`LOCK_OWNER_FILE_NAME`] and releases the OS lock when the returned
///   [`DirectoryLock`] is dropped.
pub fn acquire_dir_lock(dir: &Path) -> Result<DirectoryLock, DirLockError> {
    crate::storage_compat::create_private_dirs(dir).map_err(|source| DirLockError::Io {
        path: dir.to_path_buf(),
        source,
    })?;

    let lock_path = dir.join(LOCK_FILE_NAME);
    let owner_path = dir.join(LOCK_OWNER_FILE_NAME);

    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|source| DirLockError::Io {
            path: lock_path.clone(),
            source,
        })?;

    match lock_file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(DirLockError::AlreadyLocked {
                dir: dir.to_path_buf(),
                holder: read_contending_owner(&owner_path),
            });
        }
        Err(TryLockError::Error(source)) => {
            return Err(DirLockError::Io {
                path: lock_path,
                source,
            });
        }
    }

    let took_over_stale = owner_path.exists();
    if took_over_stale {
        tracing::warn!(
            dir = %dir.display(),
            previous_owner = ?read_owner_file(&owner_path),
            "taking over stale directory lock"
        );
    }

    let owner = LockOwner {
        pid: std::process::id(),
        process: current_process_name(),
        since_unix_secs: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    };
    let bytes = serde_json::to_vec(&owner).map_err(|err| DirLockError::Io {
        path: owner_path.clone(),
        source: io::Error::new(io::ErrorKind::InvalidData, err),
    })?;
    write_owner_atomic(&owner_path, &bytes).map_err(|source| DirLockError::Io {
        path: owner_path.clone(),
        source,
    })?;

    Ok(DirectoryLock {
        owner_path,
        lock_file: Mutex::new(Some(lock_file)),
        took_over_stale,
    })
}

fn write_owner_atomic(owner_path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp_name = owner_path.as_os_str().to_owned();
    tmp_name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let tmp = PathBuf::from(tmp_name);
    let written = (|| -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, owner_path)?;
        crate::storage_compat::make_file_private(owner_path)?;
        crate::storage_compat::sync_parent_dir(owner_path);
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

fn current_process_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "flow-daemon".to_owned())
}

fn read_owner_file(owner_path: &Path) -> Option<LockOwner> {
    fs::read_to_string(owner_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

fn read_contending_owner(owner_path: &Path) -> Option<LockOwner> {
    for attempt in 0..=OWNER_READ_RETRIES {
        if let Some(owner) = read_owner_file(owner_path)
            && is_process_alive(owner.pid)
        {
            return Some(owner);
        }
        if attempt < OWNER_READ_RETRIES {
            std::thread::sleep(OWNER_READ_RETRY_DELAY);
        }
    }
    None
}

/// The app's SQLite index inside a data folder; its lock is keyed by this file's canonical path.
const STATE_DB_FILE: &str = "state.db";
/// Waits for a holder that has just taken the lock to write its payload.
const PAYLOAD_READ_RETRIES: usize = 20;
const PAYLOAD_READ_RETRY_DELAY: Duration = Duration::from_millis(25);

/// The kind of Prometheon process holding a data folder's `state.db`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LockOrigin {
    Daemon,
    Tauri,
}

impl fmt::Display for LockOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Daemon => "daemon",
            Self::Tauri => "desktop app",
        })
    }
}

/// Payload of `<canonical state.db>.lock.owner`, written 0600 once the lock is held.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateDbOwner {
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    pub origin: LockOrigin,
    pub started_at_utc_ms: i64,
}

/// `YYYY-MM-DD HH:MM:SS UTC` for a UTC millisecond timestamp (civil-from-days, proleptic
/// Gregorian), so a lock conflict reads as a date and not as raw milliseconds.
#[must_use]
pub fn format_utc_ms(utc_ms: i64) -> String {
    let (days, secs) = (
        utc_ms.div_euclid(86_400_000),
        utc_ms.rem_euclid(86_400_000) / 1000,
    );
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// The one-line refusal for [`DaemonError::DataDirLocked`]: names the holder when its record was
/// readable and its process alive, and says "another process" otherwise.
#[must_use]
pub fn format_state_db_locked(
    db_path: &Path,
    pid: Option<u32>,
    executable: Option<&str>,
    origin: Option<LockOrigin>,
    started_at_utc_ms: Option<i64>,
) -> String {
    let mut holder = match (origin, pid) {
        (Some(origin), Some(pid)) => format!("the Prometheon {origin} with PID {pid}"),
        (None, Some(pid)) => format!("the process with PID {pid}"),
        (Some(_) | None, None) => "another process".to_owned(),
    };
    let details: Vec<String> = [
        executable.map(str::to_owned),
        started_at_utc_ms.map(|ms| format!("started {}", format_utc_ms(ms))),
    ]
    .into_iter()
    .flatten()
    .collect();
    if pid.is_some() && !details.is_empty() {
        holder = format!("{holder} ({})", details.join(", "));
    }
    format!(
        "{} is in use by {holder}; quit it or start with a different --data-dir",
        db_path.display()
    )
}

/// The lock taken by [`acquire_state_db_lock`] and the canonical data folder it was taken for:
/// open the store through `data_dir`, never through the path the caller passed.
#[derive(Debug)]
pub struct StateDbLock {
    pub data_dir: PathBuf,
    pub guard: DirectoryLock,
}

/// The canonical data folder, the canonical `state.db`, its lock file and its payload file. Both
/// files sit next to the file the SQLite index really is, so an aliased or symlinked data folder,
/// or a symlinked `state.db`, resolves to the same lock. A `state.db` that is a dangling symlink or
/// (on Unix) a hard link is refused: either could let two locks guard one SQLite file.
fn state_db_lock_paths(data_dir: &Path) -> Result<[PathBuf; 4], DaemonError> {
    let dir = fs::canonicalize(data_dir)?;
    let alias = dir.join(STATE_DB_FILE);
    let db = match fs::symlink_metadata(&alias) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => alias,
        Err(err) => return Err(err.into()),
        Ok(meta) => match fs::canonicalize(&alias) {
            Ok(db) => db,
            Err(err) if meta.file_type().is_symlink() && err.kind() == io::ErrorKind::NotFound => {
                return Err(DaemonError::Unprocessable(format!(
                    "{} is a symlink to a file that does not exist; remove it or point it at an existing state.db",
                    alias.display()
                )));
            }
            Err(err) => return Err(err.into()),
        },
    };
    #[cfg(unix)]
    if let Ok(meta) = fs::metadata(&db) {
        refuse_hard_link(&db, &meta)?;
    }
    let mut lock = db.clone().into_os_string();
    lock.push(".lock");
    let mut owner = lock.clone();
    owner.push(".owner");
    Ok([dir, db, PathBuf::from(lock), PathBuf::from(owner)])
}

#[cfg(unix)]
fn refuse_hard_link(path: &Path, meta: &fs::Metadata) -> Result<(), DaemonError> {
    use std::os::unix::fs::MetadataExt;
    if meta.nlink() > 1 {
        return Err(DaemonError::Unprocessable(format!(
            "{} has {} hard links; Prometheon locks one path per database, so remove the other links",
            path.display(),
            meta.nlink()
        )));
    }
    Ok(())
}

/// Opens a lock-owned file 0600 and never through a symlink in its last component; `fresh`
/// creates it and refuses one that exists. On Unix a file with another hard link is refused
/// before its mode is changed.
fn open_private(path: &Path, fresh: bool) -> Result<File, DaemonError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if fresh {
        options.create_new(true);
    } else {
        options.create(true).truncate(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let no_follow = i32::try_from(rustix::fs::OFlags::NOFOLLOW.bits())
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        options.mode(0o600).custom_flags(no_follow);
    }
    #[cfg(windows)]
    {
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, never the file it points at.
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        refuse_hard_link(path, &file.metadata()?)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

/// Whether a Prometheon process holds `data_dir` now. Asks the OS locks themselves (the folder
/// lock and the canonical `state.db` lock), never the owner files, so a daemon that has not yet
/// recorded its address counts and a dead holder whose PID was reused does not. Creates nothing.
#[must_use]
pub fn data_dir_in_use(data_dir: &Path) -> bool {
    let mut locks = vec![data_dir.join(LOCK_FILE_NAME)];
    if let Ok([_, _, db_lock, _]) = state_db_lock_paths(data_dir) {
        locks.push(db_lock);
    }
    locks.iter().any(|path| {
        File::open(path).is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
    })
}

/// Takes the single-writer OS lock on the canonical `state.db` of `data_dir` (an existing folder)
/// before anything connects to, migrates, backs up or prunes it, and records the holder.
///
/// Refuses with [`DaemonError::DataDirLocked`] while another process (or another handle in this
/// one) holds it, naming the holder when its payload names a live process. A holder that died lost
/// the lock with its process, so its stale payload is replaced (temp file plus rename). Released
/// when the returned guard is released or dropped.
///
/// Limits: `O_NOFOLLOW` guards only the last component of each lock path; a folder above it that
/// is swapped for a symlink between canonicalizing and opening is not detected. Hard links are
/// refused on Unix only, and a `state.db` replaced by another link after the lock is taken is not
/// detected. The lock is advisory: it stops other Prometheon processes, not other programs.
pub fn acquire_state_db_lock(
    data_dir: &Path,
    origin: LockOrigin,
) -> Result<StateDbLock, DaemonError> {
    let [dir, db_path, lock_path, owner_path] = state_db_lock_paths(data_dir)?;
    let lock_file = open_private(&lock_path, false)?;
    match lock_file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            let holder = (0..PAYLOAD_READ_RETRIES).find_map(|attempt| {
                if attempt > 0 {
                    std::thread::sleep(PAYLOAD_READ_RETRY_DELAY);
                }
                fs::read_to_string(&owner_path)
                    .ok()
                    .and_then(|raw| serde_json::from_str::<StateDbOwner>(&raw).ok())
                    .filter(|h| is_process_alive(h.pid))
            });
            return Err(match holder {
                Some(h) => DaemonError::DataDirLocked {
                    db_path,
                    pid: Some(h.pid),
                    executable: h.executable,
                    origin: Some(h.origin),
                    started_at_utc_ms: Some(h.started_at_utc_ms),
                },
                None => DaemonError::DataDirLocked {
                    db_path,
                    pid: None,
                    executable: None,
                    origin: None,
                    started_at_utc_ms: None,
                },
            });
        }
        Err(TryLockError::Error(source)) => return Err(source.into()),
    }
    let owner = StateDbOwner {
        pid: std::process::id(),
        executable: std::env::current_exe()
            .ok()
            .map(|p| p.display().to_string()),
        origin,
        started_at_utc_ms: flow_contracts::now_utc_ms(),
    };
    let mut tmp = owner_path.clone().into_os_string();
    tmp.push(format!(".{}.tmp", owner.pid));
    let tmp = PathBuf::from(tmp);
    if let Err(err) = fs::remove_file(&tmp)
        && err.kind() != io::ErrorKind::NotFound
    {
        return Err(err.into());
    }
    let bytes = serde_json::to_vec(&owner)?;
    let written = open_private(&tmp, true).and_then(|mut payload| {
        io::Write::write_all(&mut payload, &bytes)?;
        payload.sync_all()?;
        drop(payload);
        Ok(fs::rename(&tmp, &owner_path)?)
    });
    if let Err(err) = written {
        // Never leave a half-written payload behind; the lock itself is still released on drop.
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    crate::storage_compat::sync_parent_dir(&owner_path);
    Ok(StateDbLock {
        data_dir: dir,
        guard: DirectoryLock {
            owner_path,
            lock_file: Mutex::new(Some(lock_file)),
            took_over_stale: false,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use super::*;

    #[test]
    fn acquire_dir_lock_writes_owner_atomically_and_never_exposes_partial_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let dir = tmp.path().to_path_buf();
        let owner_path = dir.join(LOCK_OWNER_FILE_NAME);
        let done = Arc::new(AtomicBool::new(false));
        let done_reader = Arc::clone(&done);
        let owner_reader = owner_path.clone();

        let reader = std::thread::spawn(move || -> Result<(), String> {
            while !done_reader.load(Ordering::Acquire) {
                match fs::read_to_string(&owner_reader) {
                    Ok(raw) => {
                        serde_json::from_str::<LockOwner>(&raw).map_err(|err| {
                            format!("observed truncated/invalid owner JSON '{raw}': {err}")
                        })?;
                    }
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(format!("unexpected read error: {err}")),
                }
            }
            Ok(())
        });

        for _ in 0..80 {
            let lock = acquire_dir_lock(&dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&owner_path)?.permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "owner file must be private");
            }
            lock.release();
        }
        done.store(true, Ordering::Release);
        reader
            .join()
            .map_err(|_| "reader thread panicked")?
            .map_err(io::Error::other)?;
        // No stale temp files left behind.
        let leftover_tmps: Vec<_> = fs::read_dir(&dir)?
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftover_tmps.is_empty(),
            "leftover tmp files: {leftover_tmps:?}"
        );
        Ok(())
    }
}

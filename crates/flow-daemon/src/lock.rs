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
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use flow_harnesses::is_process_alive;
use serde::{Deserialize, Serialize};
use thiserror::Error;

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
}

impl DirectoryLock {
    /// Idempotently removes [`LOCK_OWNER_FILE_NAME`] and releases the OS file lock.
    pub fn release(&self) {
        let mut guard = match self.lock_file.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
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

    if owner_path.exists() {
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
    fs::write(&owner_path, bytes).map_err(|source| DirLockError::Io {
        path: owner_path.clone(),
        source,
    })?;

    Ok(DirectoryLock {
        owner_path,
        lock_file: Mutex::new(Some(lock_file)),
    })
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

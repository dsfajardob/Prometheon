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
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use flow_harnesses::is_process_alive;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// OS-locked sentinel file inside a locked directory (never unlinked so every opener targets the
/// same inode and Windows never hits delete-pending errors).
pub const LOCK_FILE_NAME: &str = ".writer.lock";

/// JSON metadata file naming the process currently holding [`LOCK_FILE_NAME`].
pub const LOCK_OWNER_FILE_NAME: &str = ".writer.lock.owner";

const LOCK_OWNER_TMP_FILE_NAME: &str = ".writer.lock.owner.tmp";
const OWNER_READ_RETRIES: usize = 5;
const OWNER_READ_RETRY_DELAY: Duration = Duration::from_millis(10);

/// Process identity recorded in [`LOCK_OWNER_FILE_NAME`] while a directory lock is held.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockOwner {
    pub pid: u32,
    pub process: String,
}

impl fmt::Display for LockOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "'{}' (pid {})", self.process, self.pid)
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
    match holder {
        Some(owner) => format!(
            "directory '{}' is already locked by process {owner}",
            dir.display()
        ),
        None => format!(
            "directory '{}' is already locked by another process",
            dir.display()
        ),
    }
}

impl From<DirLockError> for crate::DaemonError {
    fn from(err: DirLockError) -> Self {
        let kind = match &err {
            DirLockError::AlreadyLocked { .. } => io::ErrorKind::AlreadyExists,
            DirLockError::Io { source, .. } => source.kind(),
        };
        Self::Io(io::Error::new(kind, err))
    }
}

/// RAII guard holding an exclusive single-writer lock on a directory until dropped.
#[derive(Debug)]
pub struct DirectoryLock {
    dir: PathBuf,
    owner_path: PathBuf,
    lock_file: File,
}

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_file(&self.owner_path)
            && err.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(
                path = %self.owner_path.display(),
                error = %err,
                "failed to remove directory lock owner file on release"
            );
        }
        if let Err(err) = self.lock_file.unlock() {
            tracing::warn!(
                dir = %self.dir.display(),
                error = %err,
                "failed to unlock directory lock file on release"
            );
        }
    }
}

/// Acquires an exclusive single-writer lock on `dir`, creating `dir` if needed.
///
/// - Refuses immediately with [`DirLockError::AlreadyLocked`] (naming the holding process and PID)
///   when another live writer holds the lock.
/// - Takes over a stale lock left behind by a crashed/dead process (the OS releases the file lock
///   when the holder exits, and any leftover [`LOCK_OWNER_FILE_NAME`] is logged and replaced).
/// - Releases the lock and removes [`LOCK_OWNER_FILE_NAME`] automatically when the returned
///   [`DirectoryLock`] is dropped.
pub fn acquire_dir_lock(dir: &Path) -> Result<DirectoryLock, DirLockError> {
    fs::create_dir_all(dir).map_err(|source| DirLockError::Io {
        path: dir.to_path_buf(),
        source,
    })?;

    let abs_dir = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(dir))
            .unwrap_or_else(|_| dir.to_path_buf())
    };
    let lock_path = abs_dir.join(LOCK_FILE_NAME);
    let owner_path = abs_dir.join(LOCK_OWNER_FILE_NAME);
    let owner_tmp_path = abs_dir.join(LOCK_OWNER_TMP_FILE_NAME);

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
            let holder = read_contending_owner(&owner_path);
            return Err(DirLockError::AlreadyLocked {
                dir: dir.to_path_buf(),
                holder,
            });
        }
        Err(TryLockError::Error(source)) => {
            return Err(DirLockError::Io {
                path: lock_path,
                source,
            });
        }
    }

    match read_owner_file(&owner_path) {
        Ok(Some(stale)) => {
            tracing::warn!(
                dir = %dir.display(),
                stale_pid = stale.pid,
                stale_process = %stale.process,
                pid_alive = is_process_alive(stale.pid),
                "taking over stale directory lock"
            );
        }
        Ok(None) => {}
        Err(err) => {
            tracing::warn!(
                dir = %dir.display(),
                path = %owner_path.display(),
                error = %err,
                "taking over unreadable stale directory lock"
            );
        }
    }

    let owner = LockOwner {
        pid: std::process::id(),
        process: current_process_name(),
    };
    write_owner_file(&owner_path, &owner_tmp_path, &owner).map_err(|source| DirLockError::Io {
        path: owner_path.clone(),
        source,
    })?;

    Ok(DirectoryLock {
        dir: abs_dir,
        owner_path,
        lock_file,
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

fn read_owner_file(owner_path: &Path) -> io::Result<Option<LockOwner>> {
    match fs::read_to_string(owner_path) {
        Ok(raw) => serde_json::from_str::<LockOwner>(&raw)
            .map(Some)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_contending_owner(owner_path: &Path) -> Option<LockOwner> {
    for attempt in 0..=OWNER_READ_RETRIES {
        if let Ok(Some(owner)) = read_owner_file(owner_path)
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

fn write_owner_file(owner_path: &Path, tmp_path: &Path, owner: &LockOwner) -> io::Result<()> {
    let bytes = serde_json::to_vec(owner)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    let _ = fs::remove_file(tmp_path);
    let mut tmp = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp_path)?;
    if let Err(err) = tmp.write_all(&bytes).and_then(|()| tmp.flush()) {
        drop(tmp);
        let _ = fs::remove_file(tmp_path);
        return Err(err);
    }
    drop(tmp);

    if let Err(err) = fs::rename(tmp_path, owner_path) {
        let _ = fs::remove_file(tmp_path);
        return Err(err);
    }
    Ok(())
}

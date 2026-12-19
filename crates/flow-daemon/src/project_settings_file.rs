#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The one writer of a workspace's `.prometheon/settings.json` (`ProjectSettingsFile`): every
//! change reads, merges and writes the file under one lock per file, refuses a file that does not
//! parse instead of replacing it, and secret-scans the merged document before writing it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use flow_contracts::ProjectSettingsFile;

use crate::{
    definitions::{atomic_write_file, ensure_no_secret},
    error::DaemonError,
};

type FileLocks = Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>;

fn lock_for(path: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<FileLocks> = OnceLock::new();
    let mut locks =
        (LOCKS.get_or_init(FileLocks::default).lock()).unwrap_or_else(PoisonError::into_inner);
    Arc::clone(locks.entry(path.to_path_buf()).or_default())
}

/// Applies `edit` to the settings file at `path` (a missing file is an empty one) and writes it.
pub(crate) async fn edit_project_settings_file<R>(
    path: &Path,
    edit: impl FnOnce(&mut ProjectSettingsFile) -> R,
) -> Result<R, DaemonError> {
    let lock = lock_for(path);
    let _held = lock.lock().await;
    let mut file = match tokio::fs::read_to_string(path).await {
        Ok(raw) => serde_json::from_str::<ProjectSettingsFile>(&raw)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => ProjectSettingsFile::default(),
        Err(err) => return Err(DaemonError::Io(err)),
    };
    let out = edit(&mut file);
    ensure_no_secret(&file)?;
    atomic_write_file(path, &format!("{}\n", serde_json::to_string_pretty(&file)?)).await?;
    Ok(out)
}

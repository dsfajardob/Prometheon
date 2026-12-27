#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A removed project's records, deleted only when the person asks for it in Recently Deleted
//! (`PurgeRequest::delete_records`, FIX-018-RECORDS). The 7-day purge never comes here.
//!
//! Only `WorkspacePaths::root` (`<folder>/.prometheon`) goes, and the `.prometheon/` line
//! Prometheon added to `.git/info/exclude`. Nothing else in the folder is touched and no link
//! is followed: a linked `.prometheon`, or a link inside it, loses the link and keeps its target.

use std::path::{Path, PathBuf};

use flow_contracts::{FieldValidationError, WORKSPACE_GIT_EXCLUDE_LINE, WorkspacePaths};

use crate::{
    error::Spec002ApiError,
    lock::{DirLockError, DirectoryLock, acquire_dir_lock},
    projects_db::WorkspaceListEntry,
    routes::AppState,
};

/// The records of one removed project, checked and ready to delete: no run of its folder is
/// active and this daemon holds its folder lock (when `.prometheon` is a real folder).
pub(crate) struct RecordsToDelete {
    paths: WorkspacePaths,
    lock: Option<DirectoryLock>,
}

fn conflict(code: &str, message: String) -> Spec002ApiError {
    let field = FieldValidationError {
        field: "delete_records".to_owned(),
        code: code.to_owned(),
        message: message.clone(),
    };
    Spec002ApiError::conflict(message, vec![field])
}

/// Refuses (409) while a run of the folder of `entry` is active or another daemon holds its
/// folder lock; else closes the cached store and takes the lock. `None` when the folder is gone.
pub(crate) async fn prepare(
    state: &AppState,
    entry: &WorkspaceListEntry,
) -> Result<Option<RecordsToDelete>, Spec002ApiError> {
    let root = &entry.root_path;
    if tokio::fs::symlink_metadata(root).await.is_err() {
        return Ok(None);
    }
    let canonical = tokio::fs::canonicalize(root)
        .await
        .unwrap_or_else(|_| root.clone());
    let active = match state.run_manager.evict_workspace(root).await {
        Err(run_id) => Some(run_id.to_string()),
        Ok(()) => (state.workspaces.has_active_runs(&canonical)
            || state.workspaces.has_active_runs(root))
        .then(|| "a run".to_owned()),
    };
    if let Some(run) = active {
        let why = format!(
            "The records of '{}' cannot be deleted while {run} works in its folder. Wait for it \
             to finish or cancel it, then try again.",
            entry.name
        );
        return Err(conflict("project_has_active_run", why));
    }
    state.workspaces.evict(root).await;
    let paths = WorkspacePaths::of(&canonical);
    let is_folder = tokio::fs::symlink_metadata(&paths.root)
        .await
        .is_ok_and(|meta| meta.is_dir());
    let lock = if is_folder {
        let dir = paths.root.clone();
        let taken = tokio::task::spawn_blocking(move || acquire_dir_lock(&dir))
            .await
            .map_err(|err| Spec002ApiError::internal(format!("lock task failed: {err}")))?;
        match taken {
            Ok(lock) => Some(lock),
            Err(DirLockError::AlreadyLocked { .. }) => {
                let why = format!(
                    "The records of '{}' are in use by another Prometheon. Close it, then try \
                     again.",
                    entry.name
                );
                return Err(conflict("workspace_locked", why));
            }
            Err(err @ DirLockError::Io { .. }) => {
                return Err(Spec002ApiError::internal(err.to_string()));
            }
        }
    } else {
        None
    };
    Ok(Some(RecordsToDelete { paths, lock }))
}

/// Removes `path` without following a link: a link (or a file) goes itself, a real folder with
/// everything in it, its inner links removed as links.
fn remove_no_follow(path: &Path) -> std::io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if meta.is_dir() {
        // `remove_dir_all` does not follow the links it meets inside.
        std::fs::remove_dir_all(path)
    } else {
        // A Windows link to a folder is removed as a folder.
        std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))
    }
}

/// Deletes the checked records, then the `.prometheon/` line of the folder's Git exclude file.
pub(crate) async fn delete(
    state: &AppState,
    entry: &WorkspaceListEntry,
    records: RecordsToDelete,
) -> Result<(), Spec002ApiError> {
    let RecordsToDelete { paths, lock } = records;
    // Freed first: its file is inside, and Windows deletes no open file.
    drop(lock);
    let dir = paths.root.clone();
    tokio::task::spawn_blocking(move || remove_no_follow(&dir))
        .await
        .map_err(|err| Spec002ApiError::internal(format!("delete task failed: {err}")))?
        .map_err(|err| {
            Spec002ApiError::internal(format!(
                "The records in '{}' could not be deleted: {err}",
                paths.root.display()
            ))
        })?;
    if let Err(err) = drop_exclude_line(state, entry, &paths.workspace_root).await {
        tracing::warn!(error = %err, "exclude line kept");
    }
    Ok(())
}

/// `text` without its lines that are exactly [`WORKSPACE_GIT_EXCLUDE_LINE`], or `None` when it
/// has none.
fn without_exclude_line(text: &str) -> Option<String> {
    let ours = |line: &str| line.trim_end_matches('\r') == WORKSPACE_GIT_EXCLUDE_LINE;
    if !text.lines().any(ours) {
        return None;
    }
    let kept: Vec<&str> = text.lines().filter(|line| !ours(line)).collect();
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    Some(out)
}

/// Removes the `.prometheon/` line from the exclude file of the repository holding `root`,
/// unless another project Prometheon knows lives in that repository too.
async fn drop_exclude_line(
    state: &AppState,
    entry: &WorkspaceListEntry,
    root: &Path,
) -> Result<(), String> {
    let args = ["rev-parse", "--show-toplevel", "--git-path", "info/exclude"];
    let Ok(out) = crate::session_driver::git_text(root, &args).await else {
        return Ok(());
    };
    let mut lines = out.lines().map(str::trim);
    let (Some(top), Some(exclude)) = (lines.next(), lines.next()) else {
        return Ok(());
    };
    let top = PathBuf::from(top);
    let mut others = state
        .db
        .list_workspaces()
        .await
        .map_err(|e| e.to_string())?;
    others.extend(
        state
            .db
            .list_removed_workspaces()
            .await
            .map_err(|e| e.to_string())?,
    );
    let shared = others
        .iter()
        .filter(|other| other.id != entry.id)
        .any(|other| other.root_path.starts_with(&top));
    if shared {
        return Ok(());
    }
    let exclude = Path::new(exclude);
    let exclude = if exclude.is_absolute() {
        exclude.to_path_buf()
    } else {
        root.join(exclude)
    };
    let Ok(text) = tokio::fs::read_to_string(&exclude).await else {
        return Ok(());
    };
    let Some(updated) = without_exclude_line(&text) else {
        return Ok(());
    };
    let tmp = exclude.with_extension(format!("tmp.{}", std::process::id()));
    tokio::fs::write(&tmp, updated)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(err) = tokio::fs::rename(&tmp, &exclude).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::without_exclude_line;

    #[test]
    fn only_the_exact_line_goes() {
        let text = "# git ls-files\n*.log\n.prometheon/\n.prometheon/cache\n";
        assert_eq!(
            without_exclude_line(text).as_deref(),
            Some("# git ls-files\n*.log\n.prometheon/cache\n")
        );
        assert_eq!(without_exclude_line("/.prometheon/\n.prometheon\n"), None);
        assert_eq!(without_exclude_line(".prometheon/\n").as_deref(), Some(""));
    }
}

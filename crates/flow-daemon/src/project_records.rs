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
//! Prometheon added to `.git/info/exclude`. Before anything goes the folder is proven to be
//! still this project's (`prepare`); any doubt refuses (409) and deletes nothing. No link is
//! followed: a link inside the records loses the link and keeps its target.

use std::path::{Path, PathBuf};

use flow_contracts::{FieldValidationError, WORKSPACE_GIT_EXCLUDE_LINE, WorkspacePaths};

use crate::{
    error::Spec002ApiError,
    lock::{DirLockError, DirectoryLock, acquire_dir_lock},
    projects_db::WorkspaceListEntry,
    routes::AppState,
};

/// The start of the folder the records are moved to, in one step, before they are deleted: a
/// delete that fails midway leaves no half store in place. Each delete names its own
/// (`<prefix>-<time>-<pid>`) and removes only that one; a leftover is the person's to remove.
const ASIDE_DIR_PREFIX: &str = ".prometheon-deleting";

/// The records of one removed project, proven to be its own and ready to delete: no run of its
/// folder is active and this daemon holds its folder lock.
pub(crate) struct RecordsToDelete {
    paths: WorkspacePaths,
    /// `.prometheon` is there (else only what a failed delete left aside goes).
    present: bool,
    /// The project's folders, where Git may list worktrees that were inside the records.
    folders: Vec<PathBuf>,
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

/// The 409 of a folder that cannot be proven to hold this project's records, with `why`.
fn not_this_project(entry: &WorkspaceListEntry, why: &str) -> Spec002ApiError {
    let message = format!(
        "The records in '{}' were not deleted: {why} Nothing was deleted.",
        entry.root_path.display()
    );
    conflict("records_not_this_project", message)
}

/// Whether `a` and `b` are one folder: the same device and inode (links followed). A path that
/// cannot be read is not the same folder.
#[cfg(unix)]
fn same_folder(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        (Ok(_) | Err(_), _) => false,
    }
}

/// Whether `a` and `b` are one folder: the same canonical path, case aside.
#[cfg(not(unix))]
fn same_folder(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase(),
        (Ok(_) | Err(_), _) => false,
    }
}

/// Whether a folder below `dir` (not following links) looks like an app data folder: it holds
/// `state.db` with its lock file beside it.
fn holds_data_marker(dir: &Path) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        if next.join("state.db").is_file() && next.join("state.db.lock").exists() {
            return true;
        }
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(entry.path());
            }
        }
    }
    false
}

/// Proves the folder of `entry` still holds this project's records, then refuses (409) while a
/// run of it is active or another daemon holds its lock; else closes the cached store and takes
/// the lock. `None` when the folder is gone (nothing to delete).
pub(crate) async fn prepare(
    state: &AppState,
    entry: &WorkspaceListEntry,
) -> Result<Option<RecordsToDelete>, Spec002ApiError> {
    let root = &entry.root_path;
    let meta = match tokio::fs::symlink_metadata(root).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(not_this_project(
                entry,
                &format!("it cannot be read ({err})."),
            ));
        }
    };
    let canonical = tokio::fs::canonicalize(root).await.ok();
    if !root.is_absolute()
        || meta.is_symlink()
        || !meta.is_dir()
        || canonical.as_ref() != Some(root)
    {
        return Err(not_this_project(
            entry,
            "its path now leads somewhere else.",
        ));
    }
    let mut known = state.db.list_workspaces().await?;
    known.extend(state.db.list_removed_workspaces().await?);
    // The same folder, whatever the spelling of its path (another mount path, another case).
    let others: Vec<PathBuf> = (known.into_iter())
        .filter(|o| o.id != entry.id)
        .map(|o| o.root_path)
        .collect();
    let mine = root.clone();
    let shared = tokio::task::spawn_blocking(move || others.iter().any(|o| same_folder(o, &mine)));
    if shared.await.unwrap_or(true) {
        return Err(not_this_project(entry, "another project uses this folder."));
    }
    let data = tokio::fs::canonicalize(&state.data_dir)
        .await
        .unwrap_or_else(|_| state.data_dir.clone());
    if data.starts_with(root) {
        return Err(not_this_project(
            entry,
            "it holds Prometheon's data folder.",
        ));
    }
    let paths = WorkspacePaths::of(root);
    let present = tokio::fs::symlink_metadata(&paths.root).await.is_ok();
    let mut folders = vec![root.clone()];
    if present {
        let inside = tokio::fs::canonicalize(&paths.root).await.ok();
        if inside.as_ref() != Some(&paths.root) {
            return Err(not_this_project(
                entry,
                "its .prometheon leads somewhere else.",
            ));
        }
        // The store must name this folder as one of its project's own.
        let Some(store) = state.workspaces.read_uncached(root).await else {
            return Err(not_this_project(
                entry,
                "its .prometheon holds no store to check.",
            ));
        };
        let record = store.db().get_workspace_project().await;
        store.db().pool().close().await;
        let Ok(Some(record)) = record else {
            return Err(not_this_project(
                entry,
                "its store does not name this project.",
            ));
        };
        if !record.linked_folders.iter().any(|f| &f.path == root) {
            return Err(not_this_project(
                entry,
                "its store belongs to another folder.",
            ));
        }
        folders.extend(record.linked_folders.into_iter().map(|f| f.path));
        let dir = paths.root.clone();
        let marked = tokio::task::spawn_blocking(move || holds_data_marker(&dir)).await;
        if marked.unwrap_or(true) {
            return Err(not_this_project(entry, "it holds an app data folder."));
        }
    }
    let active = match state.run_manager.evict_workspace(root).await {
        Err(run_id) => Some(run_id.to_string()),
        Ok(()) => state
            .workspaces
            .has_active_runs(root)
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
    let lock = if present {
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
    folders.sort();
    folders.dedup();
    Ok(Some(RecordsToDelete {
        paths,
        present,
        folders,
        lock,
    }))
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

/// Moves the records to `aside` in one step, then deletes them; an error says what is left.
/// Only `aside`, named by this delete, is ever removed.
fn move_aside_and_remove(records: &Path, aside: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(aside).is_ok() {
        return Err(format!(
            "nothing was deleted: '{}' is in the way. Try again.",
            aside.display()
        ));
    }
    std::fs::rename(records, aside)
        .map_err(|err| format!("nothing was deleted, they could not be moved aside ({err})."))?;
    remove_no_follow(aside).map_err(|err| {
        // What is left stays out of Git's sight.
        let _ = std::fs::write(aside.join(".gitignore"), "*\n");
        format!(
            "they were moved to '{}' and only part of them is deleted ({err}). Remove that \
             folder yourself. The project stays in Recently Deleted: delete it again to finish.",
            aside.display()
        )
    })
}

/// Deletes the checked records (moved aside first), lets Git forget the worktrees that were
/// inside them, then drops the `.prometheon/` line of the folder's Git exclude file.
pub(crate) async fn delete(
    state: &AppState,
    entry: &WorkspaceListEntry,
    records: RecordsToDelete,
) -> Result<(), Spec002ApiError> {
    let RecordsToDelete {
        paths,
        present,
        folders,
        lock,
    } = records;
    // Freed first: its file is inside, and Windows moves no folder with an open file.
    drop(lock);
    let name = format!(
        "{ASIDE_DIR_PREFIX}-{}-{}",
        flow_contracts::now_utc_ms(),
        std::process::id()
    );
    let (dir, aside) = (paths.root.clone(), paths.workspace_root.join(name));
    // Absent on a retry after a delete that failed midway: nothing is left to move.
    tokio::task::spawn_blocking(move || {
        if present {
            move_aside_and_remove(&dir, &aside)
        } else {
            Ok(())
        }
    })
    .await
    .map_err(|err| Spec002ApiError::internal(format!("delete task failed: {err}")))?
    .map_err(|why| {
        let root = paths.root.display();
        Spec002ApiError::internal(format!(
            "The records in '{root}' were not all deleted: {why}"
        ))
    })?;
    for folder in &folders {
        // Removes only the worktree entries whose folder is gone.
        let _ = crate::session_driver::git_text(folder, &["worktree", "prune"]).await;
    }
    if let Err(err) = drop_exclude_line(state, entry, &paths.workspace_root).await {
        tracing::warn!(error = %err, "exclude line kept");
    }
    Ok(())
}

/// `text` without its lines that are exactly [`WORKSPACE_GIT_EXCLUDE_LINE`], every other line
/// kept byte for byte; `None` when it has none.
fn without_exclude_line(text: &str) -> Option<String> {
    let ours = |line: &&str| {
        line.trim_end_matches('\n').trim_end_matches('\r') == WORKSPACE_GIT_EXCLUDE_LINE
    };
    if !text.split_inclusive('\n').any(|line| ours(&line)) {
        return None;
    }
    Some(text.split_inclusive('\n').filter(|l| !ours(l)).collect())
}

/// The exclude file Git reads for the folder `root` (shared by a repository's worktrees).
async fn exclude_file_of(root: &Path) -> Option<PathBuf> {
    let args = ["rev-parse", "--git-path", "info/exclude"];
    let out = crate::session_driver::git_text(root, &args).await.ok()?;
    let raw = Path::new(out.lines().next()?.trim());
    let path = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root.join(raw)
    };
    // The file may not exist; its folder does in every repository.
    let parent = tokio::fs::canonicalize(path.parent()?).await.ok()?;
    Some(parent.join(path.file_name()?))
}

/// Whether a `.prometheon` folder is left in any work tree of the repository holding `root`
/// (a forgotten project's kept records too). Read while the line still hides them; any doubt
/// answers `true`.
async fn records_left_in_repository(root: &Path) -> bool {
    let list = ["worktree", "list", "--porcelain"];
    let Ok(out) = crate::session_driver::git_text(root, &list).await else {
        return true;
    };
    let ignored = [
        "ls-files",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "-z",
    ];
    for tree in out.lines().filter_map(|l| l.strip_prefix("worktree ")) {
        let Ok(found) = crate::session_driver::git_text(Path::new(tree), &ignored).await else {
            return true;
        };
        let nested = format!("/{WORKSPACE_GIT_EXCLUDE_LINE}");
        // NUL-separated, so a name Git would quote (`diseño/`) is read as it is.
        let mut entries = found.split('\0');
        if entries.any(|l| l == WORKSPACE_GIT_EXCLUDE_LINE || l.ends_with(&nested)) {
            return true;
        }
    }
    false
}

/// Removes the `.prometheon/` line from the exclude file of `root`, unless another project
/// Prometheon knows reads the same file (a folder or a worktree of the same repository).
async fn drop_exclude_line(
    state: &AppState,
    entry: &WorkspaceListEntry,
    root: &Path,
) -> Result<(), String> {
    let Some(exclude) = exclude_file_of(root).await else {
        return Ok(());
    };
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
    for other in others.iter().filter(|o| o.id != entry.id) {
        if exclude_file_of(&other.root_path).await.as_ref() == Some(&exclude) {
            return Ok(());
        }
    }
    if records_left_in_repository(root).await {
        return Ok(());
    }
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
    fn only_the_exact_line_goes_and_the_others_keep_their_bytes() {
        let text = "# git ls-files\n*.log\n.prometheon/\n.prometheon/cache\n";
        assert_eq!(
            without_exclude_line(text).as_deref(),
            Some("# git ls-files\n*.log\n.prometheon/cache\n")
        );
        assert_eq!(without_exclude_line("/.prometheon/\n.prometheon\n"), None);
        assert_eq!(without_exclude_line(".prometheon/\n").as_deref(), Some(""));
        let crlf = "*.log\r\n.prometheon/\r\nbuild";
        assert_eq!(
            without_exclude_line(crlf).as_deref(),
            Some("*.log\r\nbuild")
        );
    }
}

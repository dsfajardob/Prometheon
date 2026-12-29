//! Symlink-safe bounded library walker and host-`git` shallow fetcher (HC2, HC8).

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use flow_contracts::*;
use flow_engine::library_scan::*;
use flow_harnesses::{ProcessTreeGuard, configure_process_group, terminate_process_tree};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    task::AbortHandle,
};

use crate::{error::DaemonError, library_db::LibraryConfigStore};

const GIT_TIMEOUT: Duration = Duration::from_secs(30);
const GIT_TERMINATE_GRACE_MS: u64 = 500;
const GIT_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_GIT_STDOUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_GIT_STDERR_BYTES: usize = 1024 * 1024;

const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

fn verr(f: &str, c: &str, m: impl Into<String>) -> DaemonError {
    DaemonError::FieldValidation(vec![FieldValidationError {
        field: f.into(),
        code: c.into(),
        message: m.into(),
    }])
}
fn esc_err(m: impl Into<String>) -> DaemonError {
    verr("path", "symlink_escape", m)
}
fn loc_err(m: impl Into<String>) -> DaemonError {
    verr("location", "invalid_location", m)
}
struct TempDirGuard(Option<PathBuf>);
impl TempDirGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn path(&self) -> Option<&Path> {
        self.0.as_deref()
    }

    async fn cleanup(mut self) {
        if let Some(path) = self.0.take() {
            let _ = tokio::fs::remove_dir_all(path).await;
        }
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let _ = std::fs::remove_dir_all(path);
                });
            } else {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
}

struct AbortHandlesOnDrop(Vec<AbortHandle>);
impl Drop for AbortHandlesOnDrop {
    fn drop(&mut self) {
        for handle in &self.0 {
            handle.abort();
        }
    }
}

async fn read_stream_bounded<R: AsyncRead + Unpin>(
    pipe: Option<R>,
    max_bytes: usize,
) -> (Vec<u8>, bool) {
    let Some(mut pipe) = pipe else {
        return (Vec::new(), false);
    };
    let mut buf = Vec::new();
    let mut truncated = false;
    // Heap-allocate the scratch chunk to keep the async future frame compact.
    let mut chunk = vec![0_u8; 4096];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                let keep = read.min(remaining);
                if keep > 0
                    && let Some(slice) = chunk.get(..keep)
                {
                    buf.extend_from_slice(slice);
                }
                if read > keep {
                    truncated = true;
                }
            }
        }
    }
    (buf, truncated)
}

pub(crate) enum BoundedGitError {
    TimedOut,
    Spawn(std::io::Error),
    OutputTooLarge,
    Failed(String),
}

/// Runs `git` in its own process group with bounded stdout/stderr capture, timeout, and
/// full process-tree cleanup on timeout or future drop.
pub(crate) async fn run_bounded_git_bytes(
    dir: Option<&Path>,
    args: &[&str],
    timeout: Duration,
    disable_hooks_and_env_config: bool,
) -> Result<Vec<u8>, BoundedGitError> {
    let mut cmd = Command::new("git");
    if let Some(d) = dir {
        cmd.arg("-C").arg(d);
    }
    if disable_hooks_and_env_config {
        cmd.args(["-c", "core.hooksPath=/dev/null"]);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for k in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(k);
    }
    if disable_hooks_and_env_config {
        // No configuration comes in through the environment (`GIT_CONFIG`, `GIT_CONFIG_GLOBAL`,
        // `GIT_CONFIG_COUNT` with its `GIT_CONFIG_KEY_n` / `GIT_CONFIG_VALUE_n`, `GIT_CONFIG_PARAMETERS`).
        let config_vars = std::env::vars_os().map(|(k, _)| k);
        for k in config_vars.filter(|k| k.to_string_lossy().starts_with("GIT_CONFIG")) {
            cmd.env_remove(k);
        }
    }
    configure_process_group(&mut cmd);

    let mut child = cmd.spawn().map_err(BoundedGitError::Spawn)?;
    let mut guard = ProcessTreeGuard::attach(&child).map_err(BoundedGitError::Spawn)?;

    let stdout_task = tokio::spawn(read_stream_bounded(
        child.stdout.take(),
        MAX_GIT_STDOUT_BYTES,
    ));
    let stderr_task = tokio::spawn(read_stream_bounded(
        child.stderr.take(),
        MAX_GIT_STDERR_BYTES,
    ));
    let abort_guard =
        AbortHandlesOnDrop(vec![stdout_task.abort_handle(), stderr_task.abort_handle()]);

    let wait_res = tokio::time::timeout(timeout, child.wait()).await;
    let status = match wait_res {
        Ok(Ok(status)) => status,
        Ok(Err(err)) => {
            terminate_process_tree(&mut child, &mut guard, GIT_TERMINATE_GRACE_MS).await;
            drop(abort_guard);
            return Err(BoundedGitError::Spawn(err));
        }
        Err(_) => {
            terminate_process_tree(&mut child, &mut guard, GIT_TERMINATE_GRACE_MS).await;
            drop(abort_guard);
            return Err(BoundedGitError::TimedOut);
        }
    };

    let (stdout_res, stderr_res) = tokio::join!(
        tokio::time::timeout(GIT_DRAIN_TIMEOUT, stdout_task),
        tokio::time::timeout(GIT_DRAIN_TIMEOUT, stderr_task),
    );
    let stdout_timed_out = stdout_res.is_err();
    let stderr_timed_out = stderr_res.is_err();
    if stdout_timed_out || stderr_timed_out {
        terminate_process_tree(&mut child, &mut guard, GIT_TERMINATE_GRACE_MS).await;
    } else {
        guard.disarm();
    }
    drop(abort_guard);

    let (stdout_bytes, stdout_truncated) = match stdout_res {
        Ok(Ok(pair)) => pair,
        _ => (Vec::new(), false),
    };
    let (stderr_bytes, stderr_truncated) = match stderr_res {
        Ok(Ok(pair)) => pair,
        _ => (Vec::new(), false),
    };

    if !status.success() {
        let mut msg = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
        if stderr_truncated {
            msg.push_str(" [stderr truncated]");
        }
        return Err(BoundedGitError::Failed(msg));
    }
    if stdout_truncated {
        return Err(BoundedGitError::OutputTooLarge);
    }
    Ok(stdout_bytes)
}

struct WalkState<'a> {
    root: &'a Path,
    scan_root: &'a Path,
    visited: HashSet<PathBuf>,
    files: Vec<ScannedFileEntry>,
    truncated: bool,
}

/// Walks `root` (or `root/subpath`) deterministically, rejecting escaping symlinks and capping files/bytes.
pub fn walk_library_files(
    root: &Path,
    subpath: Option<&str>,
) -> Result<(Vec<ScannedFileEntry>, bool), DaemonError> {
    let canon = std::fs::canonicalize(root).map_err(|e| loc_err(format!("Cannot resolve: {e}")))?;
    if !canon.is_dir() {
        return Err(loc_err("Library location is not a directory."));
    }
    let scan_root = match subpath {
        None => canon.clone(),
        Some(sub) => {
            if !is_safe_relative_path(sub) {
                return Err(verr("subpath", "invalid_subpath", "Unsafe subpath."));
            }
            let p = std::fs::canonicalize(canon.join(sub))
                .map_err(|e| verr("subpath", "invalid_subpath", e.to_string()))?;
            if !p.starts_with(&canon) {
                return Err(esc_err(format!("Subpath '{sub}' escapes root.")));
            }
            if !p.is_dir() {
                return Err(verr("subpath", "not_a_directory", "Subpath not a dir."));
            }
            p
        }
    };
    let mut state = WalkState {
        root: &canon,
        scan_root: &scan_root,
        visited: HashSet::from([scan_root.clone()]),
        files: Vec::new(),
        truncated: false,
    };
    visit_dir(&scan_root, &mut state)?;
    Ok((state.files, state.truncated))
}

fn visit_dir(dir: &Path, st: &mut WalkState<'_>) -> Result<(), DaemonError> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        if st.truncated {
            return Ok(());
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        let (is_dir, is_file, resolved) = if meta.file_type().is_symlink() {
            let target =
                std::fs::canonicalize(&path).map_err(|e| esc_err(format!("Bad symlink: {e}")))?;
            if !target.starts_with(st.root) {
                return Err(esc_err(format!(
                    "Symlink '{}' escapes root.",
                    path.display()
                )));
            }
            let tm = std::fs::metadata(&target)?;
            (tm.is_dir(), tm.is_file(), Some(target))
        } else {
            (meta.is_dir(), meta.is_file(), None)
        };
        if is_dir {
            if entry.file_name().to_str().is_some_and(|n| {
                matches!(
                    n,
                    ".git" | "node_modules" | "target" | ".prometheon" | "__pycache__" | ".venv"
                )
            }) {
                continue;
            }
            let canon = match resolved {
                Some(p) => p,
                None => std::fs::canonicalize(&path)?,
            };
            if st.visited.insert(canon) {
                visit_dir(&path, st)?;
            }
        } else if is_file {
            if st.files.len() >= MAX_LIBRARY_SCAN_FILES {
                st.truncated = true;
                return Ok(());
            }
            let rel_path = path
                .strip_prefix(st.scan_root)
                .map_err(|e| DaemonError::Internal(e.to_string()))?
                .to_string_lossy()
                .replace('\\', "/");
            let size_bytes = std::fs::metadata(&path)?.len();
            let content = (size_bytes <= MAX_LIBRARY_FILE_BYTES as u64)
                .then(|| std::fs::read(&path))
                .transpose()?
                .and_then(|b| String::from_utf8(b).ok());
            st.files.push(ScannedFileEntry {
                rel_path,
                size_bytes,
                content,
            });
        }
    }
    Ok(())
}

async fn run_git(dir: Option<&Path>, args: &[&str]) -> Result<String, DaemonError> {
    let stdout = run_bounded_git_bytes(dir, args, GIT_TIMEOUT, true)
        .await
        .map_err(|err| match err {
            BoundedGitError::TimedOut => DaemonError::Unprocessable("Git timed out.".into()),
            BoundedGitError::Spawn(e) => {
                DaemonError::Unprocessable(format!("Git spawn failed: {e}"))
            }
            BoundedGitError::OutputTooLarge => {
                DaemonError::Unprocessable("Git output exceeded size limit.".into())
            }
            BoundedGitError::Failed(stderr) => {
                DaemonError::Unprocessable(format!("Git failed: {stderr}"))
            }
        })?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

async fn git_clone_once(repo: &str, branch: Option<&str>, dest: &str) -> Result<(), DaemonError> {
    let mut args = vec!["clone", "--depth", "1", "--no-recurse-submodules"];
    if let Some(b) = branch {
        args.extend(["--branch", b]);
    }
    args.extend(["--", repo, dest]);
    run_git(None, &args).await.map(|_| ())
}
async fn git_fetch_checkout(dir: &Path, remote: &str, target: &str) -> Result<(), DaemonError> {
    run_git(Some(dir), &["fetch", "--depth", "1", remote, target]).await?;
    run_git(Some(dir), &["checkout", "--detach", "FETCH_HEAD"])
        .await
        .map(|_| ())
}
async fn git_head(dir: &Path) -> Result<String, DaemonError> {
    Ok(run_git(Some(dir), &["rev-parse", "HEAD"])
        .await?
        .trim()
        .to_owned())
}
async fn clone_temp(
    prefix: &str,
    url: &str,
    r: Option<&str>,
) -> Result<(TempDirGuard, PathBuf, String), DaemonError> {
    let root = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&root).await?;
    let temp = TempDirGuard::new(root);
    let dir = temp
        .path()
        .ok_or_else(|| DaemonError::Internal("missing temp directory".into()))?
        .join("repo");
    let commit = shallow_clone_git(url, r, &dir).await?;
    Ok((temp, dir, commit))
}

fn scan_dir(
    id: &LibrarySourceId,
    dir: &Path,
    sub: Option<&str>,
    h: &[HarnessDescriptor],
    caps: &BTreeMap<HarnessId, HarnessCapabilities>,
) -> Result<(Vec<LibraryScannedItem>, Vec<LibraryWarningKind>, bool), DaemonError> {
    let (files, wt) = walk_library_files(dir, sub)?;
    let (items, warnings, st) = scan_library_tree(id, &files, h, caps);
    Ok((items, warnings, wt || st))
}

async fn scan_dir_blocking(
    id: LibrarySourceId,
    dir: PathBuf,
    sub: Option<String>,
    h: Vec<HarnessDescriptor>,
    caps: BTreeMap<HarnessId, HarnessCapabilities>,
) -> Result<(Vec<LibraryScannedItem>, Vec<LibraryWarningKind>, bool), DaemonError> {
    tokio::task::spawn_blocking(move || scan_dir(&id, &dir, sub.as_deref(), &h, &caps))
        .await
        .map_err(|err| DaemonError::Internal(format!("library scan task failed: {err}")))?
}

/// Performs a shallow, hook-disabled host `git` clone to `dest_dir` and returns the 40-hex `HEAD` SHA.
pub async fn shallow_clone_git(
    git_url_or_path: &str,
    git_ref: Option<&str>,
    dest_dir: &Path,
) -> Result<String, DaemonError> {
    let repo = git_url_or_path.trim();
    if repo.is_empty() || repo.starts_with('-') {
        return Err(loc_err("Invalid git location."));
    }
    if let Some(r) = git_ref
        && (r.is_empty() || r.starts_with('-') || r.contains(char::is_whitespace))
    {
        return Err(verr("git_ref", "invalid_ref", "Invalid git ref."));
    }
    if let Some(parent) = dest_dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let dest = dest_dir.to_string_lossy();
    match git_ref {
        None => git_clone_once(repo, None, &dest).await?,
        Some(r) if git_clone_once(repo, Some(r), &dest).await.is_err() => {
            let _ = tokio::fs::remove_dir_all(dest_dir).await;
            git_clone_once(repo, None, &dest).await?;
            git_fetch_checkout(dest_dir, "origin", r).await?;
        }
        Some(_) => {}
    }
    let commit = git_head(dest_dir).await?;
    if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DaemonError::Internal(format!("Bad git HEAD '{commit}'")));
    }
    Ok(commit)
}

/// Previews a local folder or GitHub repository without persisting any workspace clone or config.
pub async fn preview_library_source(
    location: &str,
    h: &[HarnessDescriptor],
    caps: &BTreeMap<HarnessId, HarnessCapabilities>,
    git_url_override: Option<&str>,
) -> Result<LibraryScanPreview, DaemonError> {
    let parsed = parse_library_location(location).map_err(loc_err)?;
    let (dir, sub, pinned_commit, temp) = match parsed.kind {
        LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
            let p = parsed
                .local_path
                .as_deref()
                .ok_or_else(|| loc_err("Missing local path."))?;
            (PathBuf::from(p), None, None, None)
        }
        LibrarySourceKind::GitHub => {
            let url = git_url_override
                .or(parsed.normalized_url.as_deref())
                .ok_or_else(|| loc_err("Missing GitHub URL."))?;
            let (temp, clone_dir, pinned) =
                clone_temp("prometheon-lib-preview", url, parsed.git_ref.as_deref()).await?;
            (clone_dir, parsed.subpath.clone(), Some(pinned), Some(temp))
        }
        LibrarySourceKind::LocalMcp => return Err(loc_err("Local MCP cannot be scanned.")),
    };
    let pid = LibrarySourceId::new("preview");
    let scanned = scan_dir_blocking(pid, dir, sub, h.to_vec(), caps.clone()).await;
    if let Some(temp) = temp {
        temp.cleanup().await;
    }
    let (items, warnings, truncated) = scanned?;
    let (normalized_url, git_ref, subpath) =
        (parsed.normalized_url, parsed.git_ref, parsed.subpath);
    Ok(LibraryScanPreview {
        source_location: location.to_owned(),
        kind: parsed.kind,
        normalized_url,
        git_ref,
        subpath,
        pinned_commit,
        items,
        warnings,
        truncated,
    })
}

fn resolve_git_url(source: &LibrarySourceRecord, git_url_override: Option<&str>) -> String {
    git_url_override.map_or_else(
        || {
            parse_library_location(&source.location)
                .ok()
                .and_then(|p| p.normalized_url)
                .unwrap_or_else(|| source.location.clone())
        },
        str::to_owned,
    )
}

/// Fetches a Git source at its pinned commit into `dest`, a folder that must not exist yet: a
/// fresh repository (hooks off, no configuration from the environment), the one 40-hex commit
/// fetched with `--` before the URL, checked out detached, and its HEAD checked. Never runs Git in
/// a folder it did not create. Returns the commit.
pub async fn fetch_pinned_source(
    src: &LibrarySourceRecord,
    dest: &Path,
) -> Result<String, DaemonError> {
    let commit = src.pinned_commit.as_deref().unwrap_or_default();
    if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(loc_err("The source has no pinned commit."));
    }
    let url = resolve_git_url(src, None);
    let url = url.trim();
    if url.is_empty() || url.starts_with('-') {
        return Err(loc_err("Invalid git location."));
    }
    if tokio::fs::symlink_metadata(dest).await.is_ok() {
        return Err(DaemonError::Internal(format!(
            "'{}' exists",
            dest.display()
        )));
    }
    let dest_s = dest.to_string_lossy();
    run_git(None, &["init", "-q", "--", &dest_s]).await?;
    let fetch = [
        "fetch",
        "-q",
        "--depth",
        "1",
        "--no-tags",
        "--",
        url,
        commit,
    ];
    run_git(Some(dest), &fetch).await?;
    run_git(Some(dest), &["checkout", "-q", "--detach", "FETCH_HEAD"]).await?;
    let head = git_head(dest).await?;
    if head != commit {
        return Err(DaemonError::Unprocessable(format!(
            "The fetched HEAD '{head}' is not the pinned commit."
        )));
    }
    Ok(head)
}

/// Ensures `source` has an accessible directory (in-place or `<workspace>/.prometheon/library/<id>/`, HC8).
pub async fn ensure_workspace_source_dir(
    ws: &WorkspacePaths,
    src: &LibrarySourceRecord,
    git_url_override: Option<&str>,
) -> Result<PathBuf, DaemonError> {
    match src.kind {
        LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
            let dir = PathBuf::from(&src.location);
            dir.is_dir()
                .then_some(dir)
                .ok_or_else(|| DaemonError::NotFound(format!("Missing '{}'", src.location)))
        }
        LibrarySourceKind::LocalMcp => Err(DaemonError::BadRequest("Local MCP has no dir".into())),
        LibrarySourceKind::GitHub => {
            let dest = ws
                .library_source_dir(&src.id)
                .ok_or_else(|| verr("source_id", "invalid_source_id", "Bad source id."))?;
            let url = resolve_git_url(src, git_url_override);
            let target_ref = src.pinned_commit.as_deref().or(src.git_ref.as_deref());
            // Git runs in an existing copy only when its `.git` is a real folder of its own (a
            // `.git` file or link would point Git at another repository).
            let git_dir = tokio::fs::symlink_metadata(dest.join(".git")).await;
            if git_dir.as_ref().is_ok_and(|m| !m.is_dir()) {
                return Err(DaemonError::Unprocessable(
                    "The workspace copy's .git is not a folder of its own.".into(),
                ));
            }
            if git_dir.is_err() {
                if tokio::fs::try_exists(&dest).await.unwrap_or(false) {
                    tokio::fs::remove_dir_all(&dest).await?;
                }
                shallow_clone_git(&url, target_ref, &dest).await?;
            } else if let Some(expected) = src.pinned_commit.as_deref()
                && git_head(&dest).await? != expected
            {
                git_fetch_checkout(&dest, &url, expected).await?;
            }
            Ok(dest)
        }
    }
}

/// Computes an update diff; when `apply` is `true`, advances the workspace clone, `pinned_commit`, and `enabled_item_ids`.
pub async fn compute_source_update_diff(
    store: &LibraryConfigStore,
    ws: &WorkspacePaths,
    src: &mut LibrarySourceRecord,
    apply: bool,
    h: &[HarnessDescriptor],
    caps: &BTreeMap<HarnessId, HarnessCapabilities>,
    git_url_override: Option<&str>,
) -> Result<LibraryUpdateDiff, DaemonError> {
    let old_dir = ensure_workspace_source_dir(ws, src, git_url_override).await?;
    let sub = src.subpath.clone();
    let (old_items, _, _) = scan_dir_blocking(
        src.id.clone(),
        old_dir.clone(),
        sub.clone(),
        h.to_vec(),
        caps.clone(),
    )
    .await?;
    if src.kind != LibrarySourceKind::GitHub {
        return Ok(LibraryUpdateDiff {
            source_id: src.id.clone(),
            old_commit: None,
            new_commit: None,
            added: vec![],
            removed_ids: vec![],
            unchanged_count: u32::try_from(old_items.len()).unwrap_or(u32::MAX),
        });
    }
    let old_commit = match &src.pinned_commit {
        Some(c) => Some(c.clone()),
        None => git_head(&old_dir).await.ok(),
    };
    let url = resolve_git_url(src, git_url_override);
    let (temp, clone_dir, new_commit) =
        clone_temp("prometheon-lib-update", &url, src.git_ref.as_deref()).await?;
    let scanned_new =
        scan_dir_blocking(src.id.clone(), clone_dir, sub, h.to_vec(), caps.clone()).await;
    temp.cleanup().await;
    let (mut new_items, _, _) = scanned_new?;

    let enabled: HashSet<_> = src.enabled_item_ids.iter().collect();
    for item in &mut new_items {
        item.enabled = enabled.contains(&item.id);
    }
    let (old_ids, new_ids): (HashSet<_>, HashSet<_>) = (
        old_items.iter().map(|i| &i.id).collect(),
        new_items.iter().map(|i| &i.id).collect(),
    );
    let removed_ids: Vec<_> = old_items
        .iter()
        .filter(|i| !new_ids.contains(&i.id))
        .map(|i| i.id.clone())
        .collect();
    let unchanged_count =
        u32::try_from(new_items.iter().filter(|i| old_ids.contains(&i.id)).count())
            .unwrap_or(u32::MAX);
    let added: Vec<_> = new_items
        .into_iter()
        .filter(|i| !old_ids.contains(&i.id))
        .collect();
    if apply {
        git_fetch_checkout(&old_dir, &url, &new_commit).await?;
        src.pinned_commit = Some(new_commit.clone());
        src.enabled_item_ids.retain(|id| !removed_ids.contains(id));
        store.upsert_source(src.clone())?;
    }
    let (source_id, new_commit) = (src.id.clone(), Some(new_commit));
    Ok(LibraryUpdateDiff {
        source_id,
        old_commit,
        new_commit,
        added,
        removed_ids,
        unchanged_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn temp_dir_guard_async_cleanup_removes_directory()
    -> Result<(), Box<dyn std::error::Error>> {
        let base = tempfile::tempdir()?;
        let target = base.path().join("staged-clone");
        tokio::fs::create_dir_all(&target).await?;
        tokio::fs::write(target.join("a.txt"), "hi").await?;
        let guard = TempDirGuard::new(target.clone());
        guard.cleanup().await;
        assert!(!target.exists());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_bounded_git_terminates_process_group_on_timeout()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let pid_file = tmp.path().join("child.pid");
        let alias = format!(
            "alias.hang=!sh -c 'sleep 60 & echo $! > \"{}\"; wait'",
            pid_file.display()
        );
        let res = run_bounded_git_bytes(
            Some(tmp.path()),
            &["-c", &alias, "hang"],
            Duration::from_millis(250),
            false,
        )
        .await;
        assert!(matches!(res, Err(BoundedGitError::TimedOut)));
        if let Ok(raw) = std::fs::read_to_string(&pid_file)
            && let Ok(gpid) = raw.trim().parse::<u32>()
        {
            assert!(
                !flow_harnesses::is_process_alive(gpid),
                "git descendant pid {gpid} survived timeout"
            );
        }
        Ok(())
    }
}

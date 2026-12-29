//! Symlink-safe bounded library walker and host-`git` shallow fetcher (HC2, HC8).

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use flow_contracts::*;
use flow_engine::library_scan::*;
use tokio::process::Command;

use crate::{error::DaemonError, library_db::LibraryConfigStore};

const GIT_TIMEOUT: Duration = Duration::from_secs(30);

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
struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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
    let mut cmd = Command::new("git");
    if let Some(d) = dir {
        cmd.arg("-C").arg(d);
    }
    cmd.args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for k in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(k);
    }
    // No configuration comes in through the environment (`GIT_CONFIG`, `GIT_CONFIG_GLOBAL`,
    // `GIT_CONFIG_COUNT` with its `GIT_CONFIG_KEY_n` / `GIT_CONFIG_VALUE_n`, `GIT_CONFIG_PARAMETERS`).
    let config_vars = std::env::vars_os().map(|(k, _)| k);
    for k in config_vars.filter(|k| k.to_string_lossy().starts_with("GIT_CONFIG")) {
        cmd.env_remove(k);
    }
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| DaemonError::Unprocessable("Git timed out.".into()))?
        .map_err(|e| DaemonError::Unprocessable(format!("Git spawn failed: {e}")))?;
    if !out.status.success() {
        return Err(DaemonError::Unprocessable(format!(
            "Git failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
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
    std::fs::create_dir_all(&root)?;
    let temp = TempDirGuard(root);
    let dir = temp.0.join("repo");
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
    let (dir, sub, pinned_commit, _temp) = match parsed.kind {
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
    let (items, warnings, truncated) = scan_dir(&pid, &dir, sub.as_deref(), h, caps)?;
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
    if std::fs::symlink_metadata(dest).is_ok() {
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
            let git_dir = std::fs::symlink_metadata(dest.join(".git"));
            if git_dir.as_ref().is_ok_and(|m| !m.is_dir()) {
                return Err(DaemonError::Unprocessable(
                    "The workspace copy's .git is not a folder of its own.".into(),
                ));
            }
            if git_dir.is_err() {
                if dest.exists() {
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
    let sub = src.subpath.as_deref();
    let (old_items, _, _) = scan_dir(&src.id, &old_dir, sub, h, caps)?;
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
    let (mut new_items, _, _) = scan_dir(&src.id, &clone_dir, sub, h, caps)?;
    drop(temp);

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

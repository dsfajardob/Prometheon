use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    fs::Metadata,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use flow_contracts::{
    APP_BRANCH_PREFIX, FieldValidationError, FolderAccessMode, FolderLinkStatus, LinkedFolder,
    SpecDocument, WorkspacePaths, is_safe_relative_path,
};
use flow_engine::{FolderPreflightFacts, normalize_spec_doc_path};
use flow_git_cas::{IdentityEnv, worktree::ensure_workspace_git_exclude};
use flow_harnesses::platform::paths;
use tokio::{fs::OpenOptions, io::AsyncWriteExt, process::Command};

const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const GIT_AUTO_INIT_TIMEOUT: Duration = Duration::from_secs(30);

const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

/// Result of inspecting a local filesystem directory for Project workspace linking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderInspection {
    pub canonical_path: PathBuf,
    pub is_writable_on_disk: bool,
    pub git_branch: Option<String>,
}

/// Checks OS-level directory write access for the current user without creating files or
/// spawning processes.
#[must_use]
pub fn is_path_writable_readonly(path: &Path, metadata: &Metadata) -> bool {
    paths::may_write(path, metadata)
}

/// Parses a Git `HEAD` file body into an active branch name or short commit hash.
#[must_use]
pub fn parse_git_head_content(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
        let branch_trimmed = branch.trim();
        return if branch_trimmed.is_empty() || branch_trimmed == ".invalid" {
            None
        } else {
            Some(branch_trimmed.to_owned())
        };
    }

    if let Some(other_ref) = trimmed.strip_prefix("ref:") {
        let ref_trimmed = other_ref.trim();
        return if ref_trimmed.is_empty() {
            None
        } else {
            Some(ref_trimmed.to_owned())
        };
    }

    let short_hash: String = trimmed.chars().take(7).collect();
    if short_hash.is_empty() {
        None
    } else {
        Some(short_hash)
    }
}

/// Lightweight Git branch detection for a single directory without spawning subprocesses
/// or walking ancestor directories.
pub async fn detect_git_branch_in_dir(entry_path: &Path) -> Option<String> {
    let dot_git = entry_path.join(".git");
    let Ok(dot_git_meta) = tokio::fs::metadata(&dot_git).await else {
        return None;
    };

    let head_path = if dot_git_meta.is_dir() {
        dot_git.join("HEAD")
    } else if dot_git_meta.is_file() {
        let Ok(dot_git_body) = tokio::fs::read_to_string(&dot_git).await else {
            return None;
        };
        let gitdir_raw = dot_git_body.trim().strip_prefix("gitdir:")?;
        let gitdir_trimmed = gitdir_raw.trim();
        if gitdir_trimmed.is_empty() {
            return None;
        }
        let gitdir = Path::new(gitdir_trimmed);
        if gitdir.is_absolute() {
            gitdir.join("HEAD")
        } else {
            entry_path.join(gitdir).join("HEAD")
        }
    } else {
        return None;
    };

    let Ok(head_body) = tokio::fs::read_to_string(&head_path).await else {
        return None;
    };
    parse_git_head_content(&head_body)
}

/// Detects the current Git branch for `dir` (walking ancestors for `.git`) using file reads only.
/// Stops at the nearest ancestor containing `.git` so a reftable or unreadable inner repository
/// never inherits an enclosing repository's branch.
pub async fn detect_git_branch_readonly(dir: &Path) -> Option<String> {
    for ancestor in dir.ancestors() {
        let dot_git = ancestor.join(".git");
        if let Ok(meta) = tokio::fs::metadata(&dot_git).await
            && (meta.is_dir() || meta.is_file())
        {
            return detect_git_branch_in_dir(ancestor).await;
        }
    }
    None
}

async fn validate_directory_path(
    raw_path: &Path,
    field: &str,
) -> Result<(PathBuf, Metadata), FieldValidationError> {
    let is_blank = raw_path.as_os_str().is_empty()
        || raw_path.to_str().is_some_and(|text| text.trim().is_empty());
    if is_blank {
        return Err(FieldValidationError {
            field: field.to_owned(),
            code: "invalid_directory".to_owned(),
            message: "Folder path is required".to_owned(),
        });
    }

    let canonical_path =
        tokio::fs::canonicalize(raw_path)
            .await
            .map_err(|err| FieldValidationError {
                field: field.to_owned(),
                code: "invalid_directory".to_owned(),
                message: format!(
                    "Directory '{}' does not exist or cannot be accessed: {err}",
                    raw_path.display()
                ),
            })?;

    let metadata =
        tokio::fs::metadata(&canonical_path)
            .await
            .map_err(|err| FieldValidationError {
                field: field.to_owned(),
                code: "invalid_directory".to_owned(),
                message: format!(
                    "Cannot read metadata for directory '{}': {err}",
                    canonical_path.display()
                ),
            })?;

    if !metadata.is_dir() {
        return Err(FieldValidationError {
            field: field.to_owned(),
            code: "invalid_directory".to_owned(),
            message: format!("Path '{}' is not a directory", canonical_path.display()),
        });
    }

    Ok((canonical_path, metadata))
}

/// Canonicalizes `raw_path`, verifies it is a directory, probes write capability without
/// leaving any files behind, and detects its current Git branch (if inside a Git repository).
pub async fn inspect_folder(raw_path: &Path) -> Result<FolderInspection, FieldValidationError> {
    inspect_folder_for_field(raw_path, "root_path").await
}

/// Same as [`inspect_folder`], mapping validation errors to the specified request `field`.
pub async fn inspect_folder_for_field(
    raw_path: &Path,
    field: &str,
) -> Result<FolderInspection, FieldValidationError> {
    let (canonical_path, metadata) = validate_directory_path(raw_path, field).await?;
    let is_writable_on_disk = probe_directory_writable(&canonical_path, &metadata).await;
    let git_branch = detect_git_branch(&canonical_path).await;

    Ok(FolderInspection {
        canonical_path,
        is_writable_on_disk,
        git_branch,
    })
}

/// Like [`inspect_folder`], but probes write capability inside `<workspace>/.prometheon/`
/// (kept out of Git status by `.git/info/exclude`) so the workspace root stays untouched.
pub async fn inspect_workspace_folder(
    raw_path: &Path,
) -> Result<FolderInspection, FieldValidationError> {
    let (canonical_path, metadata) = validate_directory_path(raw_path, "root_path").await?;
    let is_writable_on_disk = probe_workspace_writable(&canonical_path, &metadata).await;
    let git_branch = detect_git_branch(&canonical_path).await;

    Ok(FolderInspection {
        canonical_path,
        is_writable_on_disk,
        git_branch,
    })
}

/// Read-only equivalent of [`inspect_folder_for_field`] for GET routes: writes no probe file
/// and spawns no subprocesses.
pub async fn inspect_folder_readonly_for_field(
    raw_path: &Path,
    field: &str,
) -> Result<FolderInspection, FieldValidationError> {
    let (canonical_path, metadata) = validate_directory_path(raw_path, field).await?;
    let is_writable_on_disk = is_path_writable_readonly(&canonical_path, &metadata);
    let git_branch = detect_git_branch_readonly(&canonical_path).await;

    Ok(FolderInspection {
        canonical_path,
        is_writable_on_disk,
        git_branch,
    })
}

/// Derives [`FolderLinkStatus`] from disk existence, access mode, writability, and Git state.
#[must_use]
pub const fn derive_folder_link_status(
    exists: bool,
    access: FolderAccessMode,
    is_writable: bool,
    is_git_repo: bool,
) -> FolderLinkStatus {
    if !exists {
        FolderLinkStatus::NotFound
    } else if matches!(access, FolderAccessMode::ReadWrite) && !is_writable {
        FolderLinkStatus::NotWritable
    } else if !is_git_repo {
        FolderLinkStatus::NonGit
    } else {
        FolderLinkStatus::Ready
    }
}

struct GitDirsReadonly {
    top: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    is_bare: bool,
    is_linked_worktree: bool,
}

fn resolve_rel(base: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw.trim());
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

fn resolve_git_dirs_readonly(dir: &Path) -> Option<GitDirsReadonly> {
    for anc in dir.ancestors() {
        let dot_git = anc.join(".git");
        let Ok(meta) = std::fs::metadata(&dot_git) else {
            continue;
        };
        let git_dir = if meta.is_dir()
            && (dot_git.join("HEAD").is_file() || dot_git.join("objects").is_dir())
        {
            dot_git
        } else if meta.is_file() {
            let body = std::fs::read_to_string(&dot_git).ok()?;
            let raw = body.trim().strip_prefix("gitdir:")?.trim();
            if raw.is_empty() {
                return None;
            }
            resolve_rel(anc, raw)
        } else {
            continue;
        };
        let common_dir = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .map_or_else(|| git_dir.clone(), |rel| resolve_rel(&git_dir, &rel));
        let linked = std::fs::canonicalize(&git_dir).unwrap_or_else(|_| git_dir.clone())
            != std::fs::canonicalize(&common_dir).unwrap_or_else(|_| common_dir.clone());
        return Some(GitDirsReadonly {
            top: anc.to_path_buf(),
            git_dir,
            common_dir,
            is_bare: false,
            is_linked_worktree: linked,
        });
    }
    (dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").is_dir()).then(
        || {
            let b = dir.to_path_buf();
            GitDirsReadonly {
                top: b.clone(),
                git_dir: b.clone(),
                common_dir: b,
                is_bare: true,
                is_linked_worktree: false,
            }
        },
    )
}

/// Returns `true` when `dir` is inside a Git repository or is a bare Git repository (no subprocesses).
#[must_use]
pub fn detect_git_repo_readonly(dir: &Path) -> bool {
    resolve_git_dirs_readonly(dir).is_some()
}

/// The top folder of the Git repository `dir` is inside (or the bare repository it is), read
/// from the disk alone; `None` outside any repository.
#[must_use]
pub fn git_repo_top_readonly(dir: &Path) -> Option<PathBuf> {
    resolve_git_dirs_readonly(dir).map(|dirs| dirs.top)
}

/// Lists local Git branches (`refs/heads/*` and `packed-refs`) via pure `std::fs` (zero subprocesses).
#[must_use]
pub fn list_branches_readonly(dir: &Path) -> Vec<String> {
    let Some(dirs) = resolve_git_dirs_readonly(dir) else {
        return Vec::new();
    };
    let heads = dirs.common_dir.join("refs/heads");
    let (mut branches, mut stack) = (BTreeSet::new(), vec![heads.clone()]);
    while let Some(cur) = stack.pop() {
        for ent in std::fs::read_dir(&cur).into_iter().flatten().flatten() {
            let Ok(ft) = ent.file_type() else { continue };
            if ft.is_dir() {
                stack.push(ent.path());
            } else if (ft.is_file() || ft.is_symlink())
                && let Ok(rel) = ent.path().strip_prefix(&heads)
            {
                let name = rel.to_string_lossy().replace('\\', "/");
                if !name.is_empty() {
                    branches.insert(name);
                }
            }
        }
    }
    if let Ok(packed) = std::fs::read_to_string(dirs.common_dir.join("packed-refs")) {
        for line in packed
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with(['#', '^']))
        {
            if let Some(r) = line
                .split_whitespace()
                .nth(1)
                .and_then(|r| r.strip_prefix("refs/heads/"))
                && !r.is_empty()
            {
                branches.insert(r.to_owned());
            }
        }
    }
    branches.into_iter().collect()
}

/// The full commit id the local branch `branch` points at (its loose ref, else its line of
/// `packed-refs`), via pure `std::fs` (zero subprocesses); `None` when it does not exist.
#[must_use]
pub fn branch_head_readonly(dir: &Path, branch: &str) -> Option<String> {
    let dirs = resolve_git_dirs_readonly(dir)?;
    let full = format!("refs/heads/{branch}");
    let loose = (is_safe_relative_path(branch) && !branch.contains(".."))
        .then(|| std::fs::read_to_string(dirs.common_dir.join(&full)).ok())
        .flatten();
    let packed = || {
        let packed = std::fs::read_to_string(dirs.common_dir.join("packed-refs")).ok()?;
        let line = packed
            .lines()
            .find(|l| l.split_whitespace().nth(1) == Some(&full))?;
        line.split_whitespace().next().map(str::to_owned)
    };
    let id = loose.map(|s| s.trim().to_owned()).or_else(packed)?;
    (matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}

/// Whether the repository of `dir` stores its refs as a reftable, which
/// [`branch_head_readonly`] cannot read (zero subprocesses).
#[must_use]
pub fn refs_are_reftable(dir: &Path) -> bool {
    resolve_git_dirs_readonly(dir).is_some_and(|dirs| dirs.common_dir.join("reftable").is_dir())
}

/// Refreshes `(is_writable_on_disk, git_branch, is_git_repo, link_status)` on `folder`.
pub async fn probe_existing_folder(folder: &mut LinkedFolder, live: bool) {
    probe_existing_folder_with(folder, live, false).await;
}

async fn same_resolved_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let (Ok(ca), Ok(cb)) = (
        tokio::fs::canonicalize(a).await,
        tokio::fs::canonicalize(b).await,
    ) else {
        return false;
    };
    ca == cb
}

/// Refreshes `(is_writable_on_disk, git_branch, is_git_repo, link_status)` on a project's linked
/// folder when a run starts: only the workspace root itself (compared after path resolution) is
/// write-probed inside its own `<workspace>/.prometheon/`; every other linked folder is probed
/// read-only so a run's start writes nothing into non-root folders.
pub async fn probe_existing_workspace_folder(folder: &mut LinkedFolder, workspace_root: &Path) {
    if same_resolved_path(&folder.path, workspace_root).await {
        probe_existing_folder_with(folder, true, true).await;
    } else {
        probe_existing_folder(folder, false).await;
    }
}

async fn probe_existing_folder_with(folder: &mut LinkedFolder, live: bool, in_workspace_dir: bool) {
    let Some(meta) = tokio::fs::metadata(&folder.path)
        .await
        .ok()
        .filter(Metadata::is_dir)
    else {
        (
            folder.is_writable_on_disk,
            folder.git_branch,
            folder.is_git_repo,
            folder.link_status,
        ) = (false, None, Some(false), Some(FolderLinkStatus::NotFound));
        return;
    };
    let writable =
        if !live || (in_workspace_dir && matches!(folder.access, FolderAccessMode::ReadOnly)) {
            is_path_writable_readonly(&folder.path, &meta)
        } else if in_workspace_dir {
            probe_workspace_writable(&folder.path, &meta).await
        } else {
            probe_directory_writable(&folder.path, &meta).await
        };
    let is_git = detect_git_repo_readonly(&folder.path);
    let branch = if !is_git {
        None
    } else if live {
        match detect_git_branch(&folder.path).await {
            Some(b) => Some(b),
            None => detect_git_branch_readonly(&folder.path).await,
        }
    } else {
        detect_git_branch_readonly(&folder.path).await
    };
    folder.is_writable_on_disk = writable;
    folder.git_branch = branch;
    folder.is_git_repo = Some(is_git);
    folder.link_status = Some(derive_folder_link_status(
        true,
        folder.access,
        writable,
        is_git,
    ));
}

fn scan_tree_facts_readonly(root: &Path, is_git: bool) -> (bool, Option<usize>, bool) {
    let (mut q, mut visited, mut seen) = (
        VecDeque::from([(root.to_path_buf(), 0usize)]),
        0usize,
        HashSet::new(),
    );
    let (mut nested, mut max_len, mut collide) = (false, None::<usize>, false);
    while let Some((dir, depth)) = q.pop_front().filter(|_| visited < 4_000) {
        visited += 1;
        for ent in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            if matches!(
                name.as_str(),
                ".git" | ".prometheon" | "target" | "node_modules"
            ) {
                continue;
            }
            let Ok(ft) = ent.file_type() else { continue };
            let child = ent.path();
            if is_git && let Ok(rel) = child.strip_prefix(root) {
                let s = rel.to_string_lossy();
                max_len = Some(max_len.map_or(s.chars().count(), |m| m.max(s.chars().count())));
                if !collide && !seen.insert(s.to_lowercase()) {
                    collide = true;
                }
            }
            if ft.is_dir() && !ft.is_symlink() && depth < 4 {
                nested |= child.join(".git").exists();
                q.push_back((child, depth + 1));
            }
        }
    }
    (nested, max_len, collide)
}

/// Probes directory and Git facts strictly read-only (zero subprocesses, zero writes) for preflight evaluation.
#[must_use]
pub fn probe_folder_preflight_facts_readonly(folder: &LinkedFolder) -> FolderPreflightFacts {
    let mut facts = FolderPreflightFacts {
        folder_id: Some(folder.id.clone()),
        path: folder.path.to_string_lossy().into_owned(),
        access: Some(folder.access),
        hooks_enabled: folder.hooks_enabled.unwrap_or(false),
        target_branch: folder.default_target_branch.clone(),
        ..Default::default()
    };
    let Some(meta) = std::fs::metadata(&folder.path)
        .ok()
        .filter(Metadata::is_dir)
    else {
        return facts;
    };
    facts.directory_exists = true;
    facts.is_writable = is_path_writable_readonly(&folder.path, &meta);
    facts.free_disk_mb = paths::free_space_mb(&folder.path);
    let Some(dirs) = resolve_git_dirs_readonly(&folder.path) else {
        (facts.has_nested_git_repo, _, _) = scan_tree_facts_readonly(&folder.path, false);
        return facts;
    };
    (
        facts.is_git_repo,
        facts.is_bare_repo,
        facts.is_linked_worktree,
    ) = (true, dirs.is_bare, dirs.is_linked_worktree);
    if !dirs.common_dir.join("reftable").is_dir()
        && let Ok(head) = std::fs::read_to_string(dirs.git_dir.join("HEAD"))
    {
        let t = head.trim();
        if let Some(b) = t
            .strip_prefix("ref: refs/heads/")
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != ".invalid")
        {
            facts.unborn_head = !dirs.common_dir.join("refs/heads").join(b).is_file()
                && !list_branches_readonly(&folder.path).iter().any(|x| x == b);
        } else if !t.is_empty() {
            facts.detached_head = true;
        }
    }
    facts.active_git_operation = [
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
    ]
    .into_iter()
    .find_map(|(m, op)| dirs.git_dir.join(m).exists().then(|| op.to_owned()));
    facts.is_shallow_clone =
        dirs.common_dir.join("shallow").is_file() || dirs.git_dir.join("shallow").is_file();
    facts.has_submodules = dirs.top.join(".gitmodules").is_file();
    facts.uses_git_lfs = dirs.common_dir.join("lfs").is_dir()
        || std::fs::read_to_string(dirs.top.join(".gitattributes"))
            .is_ok_and(|s| s.contains("filter=lfs"));
    let (mut cfg, mut sec) = (std::collections::HashMap::new(), String::new());
    for ln in std::fs::read_to_string(dirs.common_dir.join("config"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
    {
        if ln.starts_with('[') && ln.ends_with(']') {
            sec = ln[1..ln.len() - 1]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
        } else if let Some((k, v)) = ln.split_once('=')
            && !ln.starts_with(['#', ';'])
            && !sec.is_empty()
        {
            cfg.insert(
                format!("{sec}.{}", k.trim().to_ascii_lowercase()),
                v.trim().to_owned(),
            );
        }
    }
    facts.is_sparse_checkout = cfg
        .get("core.sparsecheckout")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        || dirs.git_dir.join("info/sparse-checkout").is_file();
    facts.requires_commit_signing = cfg
        .get("commit.gpgsign")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    facts.has_mixed_line_endings_config = cfg
        .get("core.autocrlf")
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("input"));
    let hooks_dir = cfg.get("core.hookspath").map_or_else(
        || dirs.common_dir.join("hooks"),
        |p| resolve_rel(&dirs.top, p),
    );
    facts.has_active_hooks = std::fs::read_dir(hooks_dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            // Git runs any hook file on Windows; elsewhere only one that may run as a program.
            !e.file_name().to_string_lossy().ends_with(".sample")
                && e.metadata().is_ok_and(|m| m.is_file())
                && (cfg!(windows) || paths::is_executable(&e.path()).unwrap_or(false))
        });
    facts.is_large_repo = std::fs::read_dir(dirs.common_dir.join("objects/pack"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok().map(|m| m.len()))
        .sum::<u64>()
        > 512 * 1024 * 1024;
    (
        facts.has_nested_git_repo,
        facts.max_path_len,
        facts.has_case_insensitive_collisions,
    ) = scan_tree_facts_readonly(&dirs.top, !dirs.is_bare);
    facts
}

/// Refreshes live `(is_writable_on_disk, git_branch)` for an already-linked directory without
/// failing if the folder was deleted or made read-only after creation.
pub async fn probe_existing_folder_status(path: &Path) -> (bool, Option<String>) {
    let Ok(metadata) = tokio::fs::metadata(path).await else {
        return (false, None);
    };
    if !metadata.is_dir() {
        return (false, None);
    }

    let is_writable = probe_directory_writable(path, &metadata).await;
    let git_branch = detect_git_branch(path).await;
    (is_writable, git_branch)
}

/// Some write permission bit is set (on Unix, a folder with none is read-only); Windows
/// folders have no such bits, and their read-only flag does not stop writes.
fn has_write_mode_bit(metadata: &Metadata) -> bool {
    cfg!(windows) || !metadata.permissions().readonly()
}

fn is_workspace_root_writable(workspace_root: &Path, root_metadata: &Metadata) -> bool {
    cfg!(windows)
        || (has_write_mode_bit(root_metadata) && paths::may_write(workspace_root, root_metadata))
}

/// Creates a uniquely named probe file inside `dir` and returns its path when writable.
async fn create_write_probe_in(dir: &Path, metadata: &Metadata) -> Option<PathBuf> {
    if !has_write_mode_bit(metadata) {
        return None;
    }

    let probe_path = dir.join(format!(".prometheon_write_probe_{}", uuid::Uuid::new_v4()));
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)
        .await
    {
        Ok(file) => {
            drop(file);
            Some(probe_path)
        }
        Err(_) => None,
    }
}

async fn remove_write_probe(probe_path: &Path) {
    if let Err(err) = tokio::fs::remove_file(probe_path).await {
        tracing::warn!(
            path = %probe_path.display(),
            error = %err,
            "failed to remove temporary write-probe file"
        );
    }
}

/// Probes whether `dir` can be written to by the current OS user without leaving any files behind.
async fn probe_directory_writable(dir: &Path, metadata: &Metadata) -> bool {
    let Some(probe_path) = create_write_probe_in(dir, metadata).await else {
        return false;
    };
    remove_write_probe(&probe_path).await;
    true
}

/// Creates a write-probe file inside `<workspace>/.prometheon/` (excluding `.prometheon/` via
/// `.git/info/exclude` first) and returns its path, keeping the workspace root untouched.
async fn create_workspace_write_probe(
    workspace_root: &Path,
    root_metadata: &Metadata,
) -> Option<PathBuf> {
    if !is_workspace_root_writable(workspace_root, root_metadata) {
        return None;
    }

    let workspace = WorkspacePaths::of(workspace_root);
    let probe_dir = &workspace.root;
    match tokio::fs::symlink_metadata(probe_dir).await {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => return None,
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }

    if ensure_workspace_git_exclude(&workspace.workspace_root)
        .await
        .is_err()
    {
        return None;
    }
    if tokio::fs::create_dir_all(probe_dir).await.is_err() {
        return None;
    }
    let Ok(probe_meta) = tokio::fs::symlink_metadata(probe_dir).await else {
        return None;
    };
    if probe_meta.file_type().is_symlink() || !probe_meta.is_dir() {
        return None;
    }

    create_write_probe_in(probe_dir, &probe_meta).await
}

/// Probes whether a run workspace is writable via `<workspace>/.prometheon/` without creating
/// any file in the workspace root.
async fn probe_workspace_writable(workspace_root: &Path, root_metadata: &Metadata) -> bool {
    let Some(probe_path) = create_workspace_write_probe(workspace_root, root_metadata).await else {
        return false;
    };
    remove_write_probe(&probe_path).await;
    true
}

async fn run_git_stdout(dir: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");

    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }

    let output = tokio::time::timeout(GIT_PROBE_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Lists selectable local Git branches (excluding app branches under `prometheon/*`) for write
/// routes. Uses [`list_branches_readonly`] for classic `files` refs and falls back to
/// `git for-each-ref` when the repository stores refs in a reftable.
pub async fn list_branches_for_write(dir: &Path) -> Vec<String> {
    if !refs_are_reftable(dir) {
        return list_branches_readonly(dir)
            .into_iter()
            .filter(|b| !b.starts_with(APP_BRANCH_PREFIX))
            .collect();
    }
    let Some(stdout) = run_git_stdout(
        dir,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .await
    else {
        return Vec::new();
    };
    stdout
        .lines()
        .map(str::trim)
        .filter(|b| !b.is_empty() && !b.starts_with(APP_BRANCH_PREFIX))
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Returns `true` when `dir` is a non-bare Git repository whose `HEAD` points at a symbolic
/// branch with no commits yet (an unborn `HEAD`), supporting both `files` and `reftable` backends.
pub async fn is_unborn_git_head_for_write(dir: &Path) -> bool {
    let Some(dirs) = resolve_git_dirs_readonly(dir) else {
        return false;
    };
    if dirs.is_bare {
        return false;
    }
    if refs_are_reftable(dir) {
        let has_symbolic_head = run_git_stdout(dir, &["symbolic-ref", "--quiet", "HEAD"])
            .await
            .is_some();
        let has_head_commit = run_git_stdout(dir, &["rev-parse", "--verify", "--quiet", "HEAD"])
            .await
            .is_some();
        return has_symbolic_head && !has_head_commit;
    }
    let Ok(head) = std::fs::read_to_string(dirs.git_dir.join("HEAD")) else {
        return false;
    };
    let Some(branch) = head
        .trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != ".invalid")
    else {
        return false;
    };
    !dirs.common_dir.join("refs/heads").join(branch).is_file()
        && !list_branches_readonly(dir).iter().any(|b| b == branch)
}

/// Detects the current Git branch for `dir` via `git -C <dir> rev-parse --abbrev-ref HEAD`.
/// Returns `None` cleanly for non-Git directories, detached HEAD, or when `git` is unavailable.
pub async fn detect_git_branch(dir: &Path) -> Option<String> {
    let stdout = run_git_stdout(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    let trimmed = stdout.trim();
    if trimmed.is_empty() || trimmed == "HEAD" {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Outcome of automatic best-effort Git initialization on a newly created or unborn project folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoGitInitOutcome {
    /// Fresh repository initialized on `main` with an empty initial commit.
    Initialized,
    /// Pre-existing unborn repository seeded with an empty initial commit.
    SeededUnbornHead,
    /// Folder (or an enclosing ancestor) is already inside a Git repository with commits.
    AlreadyInGitRepo,
    /// Folder already contains user files, so automatic empty-folder init was skipped.
    NonEmptySkipped,
    /// No Git author/committer identity is configured (D-069); left pristine/untouched.
    MissingIdentitySkipped,
    /// Git binary unavailable or command failed; any newly created `.git` was rolled back.
    FailedSkipped,
}

async fn run_git_with_identity(dir: &Path, args: &[&str], identity_env: &IdentityEnv) -> bool {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");

    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    for (key, value) in identity_env.vars() {
        match value {
            Some(v) => cmd.env(key, v),
            None => cmd.env_remove(key),
        };
    }

    matches!(
        tokio::time::timeout(GIT_AUTO_INIT_TIMEOUT, cmd.status()).await,
        Ok(Ok(status)) if status.success()
    )
}

async fn has_git_identity(dir: &Path, identity_env: &IdentityEnv) -> bool {
    run_git_with_identity(
        dir,
        &["-c", "user.useConfigOnly=true", "var", "GIT_AUTHOR_IDENT"],
        identity_env,
    )
    .await
        && run_git_with_identity(
            dir,
            &[
                "-c",
                "user.useConfigOnly=true",
                "var",
                "GIT_COMMITTER_IDENT",
            ],
            identity_env,
        )
        .await
}

async fn is_dir_empty_ignoring_prometheon(dir: &Path) -> Result<bool, std::io::Error> {
    let mut entries = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_name() != ".prometheon" {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Initializes an empty non-Git folder as a valid Git repository on branch `main` with an empty
/// initial commit (`git commit --allow-empty --only`) and `.prometheon/` excluded via
/// `.git/info/exclude` (never touching `.gitignore`).
///
/// Never nests a repository inside an enclosing Git repo, never stages/commits existing user
/// files, honors `identity_env` (D-069: never fabricates an author or writes `[user]` config),
/// and rolls back `.git` cleanly on any failure so no half-initialized unborn repo is left behind.
#[must_use]
pub async fn init_empty_git_repo(dir: &Path, identity_env: &IdentityEnv) -> AutoGitInitOutcome {
    if detect_git_repo_readonly(dir) {
        return AutoGitInitOutcome::AlreadyInGitRepo;
    }
    match is_dir_empty_ignoring_prometheon(dir).await {
        Ok(true) => {}
        Ok(false) => return AutoGitInitOutcome::NonEmptySkipped,
        Err(_) => return AutoGitInitOutcome::FailedSkipped,
    }
    if !has_git_identity(dir, identity_env).await {
        return AutoGitInitOutcome::MissingIdentitySkipped;
    }

    let git_dir = dir.join(".git");
    if let Err(err) = tokio::fs::create_dir(&git_dir).await {
        return if err.kind() == std::io::ErrorKind::AlreadyExists {
            AutoGitInitOutcome::AlreadyInGitRepo
        } else {
            AutoGitInitOutcome::FailedSkipped
        };
    }

    let initialized = async {
        if !run_git_with_identity(dir, &["init", "-b", "main"], identity_env).await {
            if !run_git_with_identity(dir, &["init"], identity_env).await {
                return false;
            }
            if !run_git_with_identity(
                dir,
                &["symbolic-ref", "HEAD", "refs/heads/main"],
                identity_env,
            )
            .await
            {
                return false;
            }
        }
        if ensure_workspace_git_exclude(dir).await.is_err() {
            return false;
        }
        run_git_with_identity(
            dir,
            &[
                "-c",
                "user.useConfigOnly=true",
                "commit",
                "--allow-empty",
                "--only",
                "-m",
                "Initial commit",
            ],
            identity_env,
        )
        .await
    }
    .await;

    if !initialized {
        let _ = tokio::fs::remove_dir_all(&git_dir).await;
        return AutoGitInitOutcome::FailedSkipped;
    }
    AutoGitInitOutcome::Initialized
}

/// Seeds a clean empty initial commit (`git commit --allow-empty --only`) when `dir` is itself
/// an unborn Git repository root (0 commits), without staging or committing any working-tree or
/// index files. Leaves the repository untouched if Git identity is missing (D-069).
#[must_use]
pub async fn ensure_initial_commit_if_unborn(
    dir: &Path,
    identity_env: &IdentityEnv,
) -> AutoGitInitOutcome {
    if tokio::fs::symlink_metadata(dir.join(".git")).await.is_err() {
        return AutoGitInitOutcome::AlreadyInGitRepo;
    }
    if !is_unborn_git_head_for_write(dir).await {
        return AutoGitInitOutcome::AlreadyInGitRepo;
    }
    if !has_git_identity(dir, identity_env).await {
        return AutoGitInitOutcome::MissingIdentitySkipped;
    }
    let _ = ensure_workspace_git_exclude(dir).await;
    if run_git_with_identity(
        dir,
        &[
            "-c",
            "user.useConfigOnly=true",
            "commit",
            "--allow-empty",
            "--only",
            "-m",
            "Initial commit",
        ],
        identity_env,
    )
    .await
    {
        AutoGitInitOutcome::SeededUnbornHead
    } else {
        AutoGitInitOutcome::FailedSkipped
    }
}

async fn atomic_write_bytes(dest_path: &Path, bytes: &[u8]) -> Result<u64, std::io::Error> {
    let parent = dest_path
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing parent"))?;
    tokio::fs::create_dir_all(parent).await?;
    let temp_path = parent.join(format!(".product-spec.{}.tmp", uuid::Uuid::new_v4()));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .await?;

    if let Err(err) = file.write_all(bytes).await {
        drop(file);
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(err);
    }

    if let Err(err) = file.sync_all().await {
        drop(file);
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(err);
    }

    drop(file);

    if let Err(err) = tokio::fs::rename(&temp_path, dest_path).await {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(err);
    }

    Ok(u64::try_from(bytes.len()).unwrap_or(u64::MAX))
}

/// Atomically writes `markdown` to [`WorkspacePaths::exported_spec_file`], creating its folder if
/// needed and staging through a sibling temp file before `rename`.
pub async fn atomic_write_spec_to_project(
    root_path: &Path,
    markdown: &str,
) -> Result<(PathBuf, u64), std::io::Error> {
    let dest_path = WorkspacePaths::of(root_path).exported_spec_file();
    let bytes_written = atomic_write_bytes(&dest_path, markdown.as_bytes()).await?;
    Ok((dest_path, bytes_written))
}

/// Atomically writes all `documents` under `<target_root>/docs/<doc.path>`, returning the
/// single written file path (for 1 document) or `<target_root>/docs` (for multiple documents)
/// alongside the total byte count.
pub async fn atomic_write_spec_documents_to_folder(
    target_root: &Path,
    documents: &[SpecDocument],
) -> Result<(PathBuf, u64), std::io::Error> {
    if documents.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "spec must contain at least one document",
        ));
    }
    let docs_dir = target_root.join("docs");
    let mut total_bytes = 0u64;
    let mut first_dest: Option<PathBuf> = None;

    for doc in documents {
        let rel = normalize_spec_doc_path(&doc.path);
        if !is_safe_relative_path(&rel) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("unsafe spec document path '{rel}'"),
            ));
        }
        let dest_path = docs_dir.join(&rel);
        let written = atomic_write_bytes(&dest_path, doc.content.as_bytes()).await?;
        total_bytes = total_bytes.saturating_add(written);
        if first_dest.is_none() {
            first_dest = Some(dest_path);
        }
    }

    let written_path = if documents.len() == 1 {
        first_dest.unwrap_or(docs_dir)
    } else {
        docs_dir
    };
    Ok((written_path, total_bytes))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    async fn run_git(dir: &Path, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0");
        for key in ISOLATED_GIT_ENV_KEYS {
            cmd.env_remove(key);
        }
        let output = cmd.output().await?;
        if !output.status.success() {
            return Err(format!(
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        Ok(())
    }

    #[tokio::test]
    async fn inspect_writable_non_git_dir_leaves_zero_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let inspected = inspect_folder(tmp.path())
            .await
            .map_err(|err| err.message)?;

        assert_eq!(
            inspected.canonical_path,
            tokio::fs::canonicalize(tmp.path()).await?
        );
        assert!(inspected.is_writable_on_disk);
        assert_eq!(inspected.git_branch, None);

        let entries: Vec<_> = std::fs::read_dir(tmp.path())?.collect();
        assert!(
            entries.is_empty(),
            "write probe must leave zero files behind"
        );
        Ok(())
    }

    #[tokio::test]
    async fn inspect_git_dir_detects_active_branch() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        run_git(tmp.path(), &["init"]).await?;
        run_git(tmp.path(), &["checkout", "-B", "feat/spec-002-probe"]).await?;
        tokio::fs::write(tmp.path().join("README.md"), "# Probe\n").await?;
        run_git(tmp.path(), &["add", "-A"]).await?;
        run_git(
            tmp.path(),
            &[
                "-c",
                "user.name=Prometheon Test",
                "-c",
                "user.email=test@prometheon.local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--no-verify",
                "-m",
                "init",
            ],
        )
        .await?;

        let inspected = inspect_folder(tmp.path())
            .await
            .map_err(|err| err.message)?;
        assert!(inspected.is_writable_on_disk);
        assert_eq!(inspected.git_branch.as_deref(), Some("feat/spec-002-probe"));
        Ok(())
    }

    #[tokio::test]
    async fn inspect_rejects_missing_path_and_regular_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let missing = tmp.path().join("does-not-exist");
        let missing_err = inspect_folder(&missing)
            .await
            .err()
            .ok_or("expected missing directory to fail")?;
        assert_eq!(missing_err.field, "root_path");
        assert_eq!(missing_err.code, "invalid_directory");

        let file_path = tmp.path().join("plain.txt");
        tokio::fs::write(&file_path, "hello").await?;
        let file_err = inspect_folder_for_field(&file_path, "linked_folders.0.path")
            .await
            .err()
            .ok_or("expected regular file to fail")?;
        assert_eq!(file_err.field, "linked_folders.0.path");
        assert_eq!(file_err.code, "invalid_directory");
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn inspect_detects_read_only_directory_without_error()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new()?;
        let ro_dir = tmp.path().join("readonly");
        tokio::fs::create_dir_all(&ro_dir).await?;
        std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555))?;

        let inspected_res = inspect_folder(&ro_dir).await;
        // Restore permissions before assertions so TempDir cleanup always succeeds.
        std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o755))?;

        let inspected = inspected_res.map_err(|err| err.message)?;
        assert!(!inspected.is_writable_on_disk);
        assert_eq!(inspected.git_branch, None);
        Ok(())
    }

    #[tokio::test]
    async fn atomic_write_spec_creates_docs_and_replaces_atomically()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let (path1, bytes1) = atomic_write_spec_to_project(tmp.path(), "# Spec v1\n").await?;
        assert_eq!(path1, tmp.path().join("docs").join("product-spec.md"));
        assert_eq!(bytes1, 10);
        assert_eq!(tokio::fs::read_to_string(&path1).await?, "# Spec v1\n");

        let (path2, bytes2) =
            atomic_write_spec_to_project(tmp.path(), "# Spec v2\nUpdated body.\n").await?;
        assert_eq!(path2, path1);
        assert_eq!(bytes2, 24);
        assert_eq!(
            tokio::fs::read_to_string(&path2).await?,
            "# Spec v2\nUpdated body.\n"
        );

        let docs_entries: Vec<_> =
            std::fs::read_dir(tmp.path().join("docs"))?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(
            docs_entries.len(),
            1,
            "no temporary files should remain in docs/"
        );
        Ok(())
    }

    #[tokio::test]
    async fn workspace_write_probe_stays_inside_prometheon_dir_even_when_kept()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let canonical = tokio::fs::canonicalize(tmp.path()).await?;
        run_git(&canonical, &["init"]).await?;
        let meta = tokio::fs::metadata(&canonical).await?;

        // Skip removal so the probe file stays on disk while we inspect root and Git status.
        let probe_path = create_workspace_write_probe(&canonical, &meta)
            .await
            .ok_or("expected workspace probe file to be created")?;
        let workspace = WorkspacePaths::of(&canonical);
        assert_eq!(probe_path.parent(), Some(workspace.root.as_path()));
        assert!(probe_path.is_file());

        let root_names: Vec<String> = std::fs::read_dir(&canonical)?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !root_names
                .iter()
                .any(|name| name.starts_with(".prometheon_write_probe_")),
            "workspace root must never contain a probe file: {root_names:?}"
        );

        let mut status_cmd = Command::new("git");
        status_cmd
            .arg("-C")
            .arg(&canonical)
            .args(["status", "--porcelain", "-uall"])
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0");
        for key in ISOLATED_GIT_ENV_KEYS {
            status_cmd.env_remove(key);
        }
        let status_out = status_cmd.output().await?;
        assert!(status_out.status.success());
        assert!(
            String::from_utf8_lossy(&status_out.stdout)
                .trim()
                .is_empty(),
            "held probe file must stay hidden from git status, got: {}",
            String::from_utf8_lossy(&status_out.stdout)
        );

        remove_write_probe(&probe_path).await;
        assert!(!probe_path.exists());

        let inspected = inspect_workspace_folder(&canonical)
            .await
            .map_err(|err| err.message)?;
        assert!(inspected.is_writable_on_disk);
        let store_entries: Vec<_> =
            std::fs::read_dir(&workspace.root)?.collect::<Result<Vec<_>, _>>()?;
        assert!(
            store_entries.is_empty(),
            "workspace probe must clean up its file inside .prometheon/"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            // Read-only .prometheon/ reports unwritable even while the root is writable.
            std::fs::set_permissions(&workspace.root, std::fs::Permissions::from_mode(0o555))?;
            let ro_store = inspect_workspace_folder(&canonical).await;
            std::fs::set_permissions(&workspace.root, std::fs::Permissions::from_mode(0o755))?;
            assert!(!ro_store.map_err(|err| err.message)?.is_writable_on_disk);

            // Read-only workspace root reports unwritable even when .prometheon/ already exists.
            std::fs::set_permissions(&canonical, std::fs::Permissions::from_mode(0o555))?;
            let ro_root = inspect_workspace_folder(&canonical).await;
            std::fs::set_permissions(&canonical, std::fs::Permissions::from_mode(0o755))?;
            assert!(!ro_root.map_err(|err| err.message)?.is_writable_on_disk);
        }

        Ok(())
    }

    #[tokio::test]
    async fn probe_existing_workspace_folder_writes_only_in_root()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let base = tokio::fs::canonicalize(tmp.path()).await?;
        let (ws, extra_git, extra_plain) = (
            base.join("ws"),
            base.join("extra_git"),
            base.join("extra_plain"),
        );
        for dir in [&ws, &extra_git, &extra_plain] {
            tokio::fs::create_dir_all(dir).await?;
        }
        run_git(&ws, &["init", "-b", "main"]).await?;
        run_git(&extra_git, &["init", "-b", "develop"]).await?;
        let exclude = extra_git.join(".git/info/exclude");
        let before_exclude = tokio::fs::read(&exclude).await?;

        let folder = |id: &str, path: PathBuf| LinkedFolder {
            id: id.to_owned(),
            path,
            label: id.to_owned(),
            is_primary_output: false,
            access: FolderAccessMode::ReadWrite,
            is_writable_on_disk: false,
            git_branch: None,
            description: String::new(),
            default_target_branch: None,
            check_command: None,
            junit_report_path: None,
            preview_command: None,
            preview_path: None,
            proposed_preview_command: None,
            preview_command_read_at_utc_ms: None,
            preview_first_start_warned_at_utc_ms: None,
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: None,
            link_status: None,
            asset_rules: None,
        };
        let mut cases = [
            // Non-canonical root path still resolves to `ws`.
            (
                folder("root", ws.join(".")),
                true,
                Some("main"),
                FolderLinkStatus::Ready,
                true,
            ),
            (
                folder("git", extra_git.clone()),
                true,
                Some("develop"),
                FolderLinkStatus::Ready,
                false,
            ),
            (
                folder("plain", extra_plain.clone()),
                false,
                None,
                FolderLinkStatus::NonGit,
                false,
            ),
        ];
        for (f, is_git, branch, status, is_root) in &mut cases {
            probe_existing_workspace_folder(f, &ws).await;
            assert!(f.is_writable_on_disk);
            assert_eq!(f.is_git_repo, Some(*is_git));
            assert_eq!(f.git_branch.as_deref(), *branch);
            assert_eq!(f.link_status, Some(*status));
            assert_eq!(WorkspacePaths::of(&f.path).root.exists(), *is_root);
        }
        assert_eq!(tokio::fs::read(&exclude).await?, before_exclude);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro = base.join("ro_non_root");
            tokio::fs::create_dir_all(&ro).await?;
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555))?;
            let mut f = folder("ro", ro.clone());
            probe_existing_workspace_folder(&mut f, &ws).await;
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755))?;
            assert!(!f.is_writable_on_disk);
            assert_eq!(f.link_status, Some(FolderLinkStatus::NotWritable));
            assert!(!ro.join(".prometheon").exists());
        }
        Ok(())
    }

    #[tokio::test]
    async fn detect_and_list_branches_handle_detached_unborn_app_and_reftable_repos()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(parse_git_head_content("ref: refs/heads/.invalid\n"), None);

        let tmp = TempDir::new()?;
        let base = tokio::fs::canonicalize(tmp.path()).await?;

        // 1. Unborn files repo: 0 commits.
        let unborn = base.join("unborn");
        tokio::fs::create_dir_all(&unborn).await?;
        run_git(&unborn, &["init", "-b", "main"]).await?;
        assert!(list_branches_for_write(&unborn).await.is_empty());
        assert!(is_unborn_git_head_for_write(&unborn).await);

        // 2. Committed files repo with app branch and detached HEAD.
        let repo = base.join("repo");
        tokio::fs::create_dir_all(&repo).await?;
        run_git(&repo, &["init", "-b", "main"]).await?;
        tokio::fs::write(repo.join("README.md"), "# Test\n").await?;
        run_git(&repo, &["add", "-A"]).await?;
        run_git(
            &repo,
            &[
                "-c",
                "user.name=Prometheon Test",
                "-c",
                "user.email=test@prometheon.local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--no-verify",
                "-m",
                "init",
            ],
        )
        .await?;
        run_git(&repo, &["branch", "prometheon/session-test"]).await?;
        assert_eq!(list_branches_for_write(&repo).await, vec!["main"]);
        assert!(!is_unborn_git_head_for_write(&repo).await);

        run_git(&repo, &["checkout", "--detach", "HEAD"]).await?;
        assert_eq!(
            detect_git_branch(&repo).await,
            None,
            "detached HEAD must never be reported as literal 'HEAD'"
        );
        assert!(!is_unborn_git_head_for_write(&repo).await);

        // 3. Reftable repo (unborn -> committed -> app branch excluded, no `.invalid`).
        let reftable = base.join("reftable");
        tokio::fs::create_dir_all(&reftable).await?;
        let mut init_rt = Command::new("git");
        init_rt
            .arg("-C")
            .arg(&reftable)
            .args(["init", "--ref-format=reftable", "-b", "main"])
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0");
        for key in ISOLATED_GIT_ENV_KEYS {
            init_rt.env_remove(key);
        }
        let init_out = init_rt.output().await?;
        if init_out.status.success() {
            assert!(refs_are_reftable(&reftable));
            assert_eq!(detect_git_branch_in_dir(&reftable).await, None);
            assert!(list_branches_for_write(&reftable).await.is_empty());
            assert!(is_unborn_git_head_for_write(&reftable).await);

            tokio::fs::write(reftable.join("README.md"), "# Reftable\n").await?;
            run_git(&reftable, &["add", "-A"]).await?;
            run_git(
                &reftable,
                &[
                    "-c",
                    "user.name=Prometheon Test",
                    "-c",
                    "user.email=test@prometheon.local",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "--no-verify",
                    "-m",
                    "init",
                ],
            )
            .await?;
            run_git(&reftable, &["branch", "prometheon/session-rt"]).await?;
            assert_eq!(detect_git_branch_in_dir(&reftable).await, None);
            assert_eq!(detect_git_branch_readonly(&reftable).await, None);
            assert_eq!(detect_git_branch(&reftable).await.as_deref(), Some("main"));
            assert_eq!(list_branches_for_write(&reftable).await, vec!["main"]);
            assert!(!is_unborn_git_head_for_write(&reftable).await);

            // A nested reftable repo inside an outer `files` repo must not inherit the outer branch.
            let nested_rt = repo.join("nested-reftable");
            tokio::fs::create_dir_all(&nested_rt).await?;
            let mut init_nested = Command::new("git");
            init_nested
                .arg("-C")
                .arg(&nested_rt)
                .args(["init", "--ref-format=reftable", "-b", "inner"])
                .stdin(Stdio::null())
                .env("GIT_TERMINAL_PROMPT", "0");
            for key in ISOLATED_GIT_ENV_KEYS {
                init_nested.env_remove(key);
            }
            assert!(init_nested.output().await?.status.success());
            assert_eq!(
                detect_git_branch_readonly(&nested_rt).await,
                None,
                "nested reftable repo must never leak outer repo branch"
            );

            let linked = LinkedFolder {
                id: "fld_rt".to_owned(),
                path: reftable.clone(),
                label: "Reftable".to_owned(),
                is_primary_output: true,
                access: FolderAccessMode::ReadWrite,
                is_writable_on_disk: true,
                git_branch: Some("main".to_owned()),
                description: String::new(),
                default_target_branch: None,
                check_command: None,
                junit_report_path: None,
                preview_command: None,
                preview_path: None,
                proposed_preview_command: None,
                preview_command_read_at_utc_ms: None,
                preview_first_start_warned_at_utc_ms: None,
                hooks_enabled: None,
                allow_submodule_commits: None,
                ignored_files_to_copy: None,
                is_git_repo: Some(true),
                link_status: Some(FolderLinkStatus::Ready),
                asset_rules: None,
            };
            let facts = probe_folder_preflight_facts_readonly(&linked);
            assert!(facts.is_git_repo);
            assert!(!facts.unborn_head);
            assert!(!facts.detached_head);
        }
        Ok(())
    }

    #[tokio::test]
    async fn auto_git_init_handles_empty_unborn_nested_non_empty_and_missing_identity()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let base = tokio::fs::canonicalize(tmp.path()).await?;

        let with_id_cfg = base.join("gitconfig-with-id");
        tokio::fs::write(
            &with_id_cfg,
            "[user]\n\tname = Test Author\n\temail = test@example.invalid\n[commit]\n\tgpgsign = false\n",
        )
        .await?;
        let env_with_id = IdentityEnv::Sandbox {
            global_config: with_id_cfg,
        };

        let no_id_cfg = base.join("gitconfig-empty");
        tokio::fs::write(&no_id_cfg, "").await?;
        let env_no_id = IdentityEnv::Sandbox {
            global_config: no_id_cfg,
        };

        // 1. Empty folder with valid identity -> initialized on `main` with initial commit.
        let empty_dir = base.join("fresh-empty");
        tokio::fs::create_dir_all(&empty_dir).await?;
        assert_eq!(
            init_empty_git_repo(&empty_dir, &env_with_id).await,
            AutoGitInitOutcome::Initialized
        );
        assert!(empty_dir.join(".git").is_dir());
        assert!(!empty_dir.join(".gitignore").exists());
        assert_eq!(detect_git_branch(&empty_dir).await.as_deref(), Some("main"));
        assert_eq!(list_branches_for_write(&empty_dir).await, vec!["main"]);
        assert!(!is_unborn_git_head_for_write(&empty_dir).await);
        let exclude = tokio::fs::read_to_string(empty_dir.join(".git/info/exclude")).await?;
        assert!(exclude.contains(".prometheon/"));
        let config = tokio::fs::read_to_string(empty_dir.join(".git/config")).await?;
        assert!(!config.contains("[user]"), "must never write [user] config");

        // 2. Subfolder inside an existing Git repo -> skipped (never nested).
        let nested_dir = empty_dir.join("child-folder");
        tokio::fs::create_dir_all(&nested_dir).await?;
        assert_eq!(
            init_empty_git_repo(&nested_dir, &env_with_id).await,
            AutoGitInitOutcome::AlreadyInGitRepo
        );
        assert!(!nested_dir.join(".git").exists());

        // 3. Non-empty non-Git folder -> skipped without touching files.
        let non_empty_dir = base.join("existing-files");
        tokio::fs::create_dir_all(&non_empty_dir).await?;
        tokio::fs::write(non_empty_dir.join("notes.txt"), "keep me\n").await?;
        assert_eq!(
            init_empty_git_repo(&non_empty_dir, &env_with_id).await,
            AutoGitInitOutcome::NonEmptySkipped
        );
        assert!(!non_empty_dir.join(".git").exists());

        // 4. Empty folder without Git identity (D-069) -> graceful fallback, no `.git` left.
        let no_id_dir = base.join("no-identity");
        tokio::fs::create_dir_all(&no_id_dir).await?;
        assert_eq!(
            init_empty_git_repo(&no_id_dir, &env_no_id).await,
            AutoGitInitOutcome::MissingIdentitySkipped
        );
        assert!(!no_id_dir.join(".git").exists());

        // 5. Unborn repo: missing identity leaves unborn untouched; valid identity seeds an empty
        //    initial commit without staging/committing existing working-tree or staged files.
        let unborn_dir = base.join("unborn-repo");
        tokio::fs::create_dir_all(&unborn_dir).await?;
        run_git(&unborn_dir, &["init", "-b", "main"]).await?;
        tokio::fs::write(unborn_dir.join("untracked.txt"), "hello\n").await?;
        tokio::fs::write(unborn_dir.join("staged.txt"), "staged\n").await?;
        run_git(&unborn_dir, &["add", "staged.txt"]).await?;
        assert_eq!(
            ensure_initial_commit_if_unborn(&unborn_dir, &env_no_id).await,
            AutoGitInitOutcome::MissingIdentitySkipped
        );
        assert!(is_unborn_git_head_for_write(&unborn_dir).await);

        assert_eq!(
            ensure_initial_commit_if_unborn(&unborn_dir, &env_with_id).await,
            AutoGitInitOutcome::SeededUnbornHead
        );
        assert!(!is_unborn_git_head_for_write(&unborn_dir).await);
        assert_eq!(list_branches_for_write(&unborn_dir).await, vec!["main"]);
        let head_files = run_git_stdout(&unborn_dir, &["ls-tree", "-r", "--name-only", "HEAD"])
            .await
            .unwrap_or_default();
        assert!(
            head_files.trim().is_empty(),
            "empty initial commit must not commit staged/untracked files, got: {head_files}"
        );
        let status = run_git_stdout(&unborn_dir, &["status", "--porcelain"])
            .await
            .unwrap_or_default();
        assert!(status.contains("A  staged.txt"), "{status}");
        assert!(status.contains("?? untracked.txt"), "{status}");

        // Calling again on now-committed repo is a clean no-op.
        assert_eq!(
            ensure_initial_commit_if_unborn(&unborn_dir, &env_with_id).await,
            AutoGitInitOutcome::AlreadyInGitRepo
        );

        Ok(())
    }
}

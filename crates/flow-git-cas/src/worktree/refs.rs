//! Git ref validation, repository/worktree prefix probing, and `.git/info/exclude` helpers.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use flow_contracts::{ContractError, ContractResult, NodeId, WORKSPACE_GIT_EXCLUDE_LINE};

use crate::git_cmd::{run_git_bytes, run_git_checked as run_git};

pub(super) static EXCLUDE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn has_lock_suffix(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("lock"))
}

fn validate_git_ref_syntax(full_ref: &str) -> ContractResult<usize> {
    if full_ref.contains("..")
        || full_ref.contains("@{")
        || full_ref.contains("//")
        || full_ref.ends_with('/')
        || full_ref.ends_with('.')
        || has_lock_suffix(full_ref)
        || full_ref.bytes().any(|b| {
            b <= 0x20 || b == 0x7f || matches!(b, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        })
    {
        return Err(ContractError::InvalidInput(format!(
            "invalid Git ref name: {full_ref}"
        )));
    }

    let mut segment_count: usize = 0;
    for segment in full_ref.split('/') {
        if segment.is_empty() || segment.starts_with('.') || has_lock_suffix(segment) {
            return Err(ContractError::InvalidInput(format!(
                "invalid segment in Git ref: {full_ref}"
            )));
        }
        segment_count = segment_count.saturating_add(1);
    }
    Ok(segment_count)
}

/// Pure validator for hidden Git references (e.g., `refs/flows/{run_id}/{node_id}/iter_{n}`).
///
/// Rejects local branch references (`refs/heads/*`), flag-like strings, and malformed ref names.
pub fn validate_hidden_ref(hidden_ref: &str) -> ContractResult<()> {
    if !hidden_ref.starts_with("refs/") {
        return Err(ContractError::InvalidInput(format!(
            "hidden ref must start with 'refs/': {hidden_ref}"
        )));
    }
    if hidden_ref.starts_with("refs/heads/") {
        return Err(ContractError::InvalidInput(format!(
            "hidden ref must not target a local branch under 'refs/heads/': {hidden_ref}"
        )));
    }
    let segment_count = validate_git_ref_syntax(hidden_ref)?;
    if segment_count < 3 {
        return Err(ContractError::InvalidInput(format!(
            "hidden ref must include a namespace under 'refs/': {hidden_ref}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_branch_ref(branch_name: &str) -> ContractResult<String> {
    let trimmed = branch_name.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with('-') {
        return Err(ContractError::InvalidInput(format!(
            "invalid branch name: '{branch_name}'"
        )));
    }
    let full_ref = format!("refs/heads/{trimmed}");
    validate_git_ref_syntax(&full_ref)?;
    Ok(full_ref)
}

/// Pure helper extracting the producer `NodeId` from a canonical hidden ref of the form
/// `refs/flows/{run_id}/{node_id}/iter_{n}`. Falls back to `NodeId::from("git-checkpoint")`.
#[must_use]
pub fn parse_producer_node_from_ref(hidden_ref: &str) -> NodeId {
    let mut parts = hidden_ref.split('/');
    let prefix_refs = parts.next();
    let prefix_flows = parts.next();
    let run_segment = parts.next();
    let node_segment = parts.next();
    let iter_segment = parts.next();

    if prefix_refs == Some("refs")
        && prefix_flows == Some("flows")
        && let Some(run_id) = run_segment
        && !run_id.is_empty()
        && let Some(node_id) = node_segment
        && !node_id.is_empty()
        && let Some(iter) = iter_segment
        && !iter.is_empty()
    {
        NodeId::from(node_id)
    } else {
        NodeId::from("git-checkpoint")
    }
}

/// The trailer that names, in a checkpoint commit's message, the hidden ref it was made for.
pub const CHECKPOINT_TRAILER: &str = "Prometheon-Checkpoint";

/// The subject every checkpoint commit opens with: the work a node left uncommitted, saved by
/// the app. Older checkpoints opened with `flow checkpoint <hidden ref>` instead.
pub const CHECKPOINT_SUBJECT: &str = "Checkpoint: ";

/// The message of the commit a checkpoint makes of what a node left in its worktree: a subject
/// a person can read in their history (whose node, which round, handed in or left over) and the
/// hidden ref in a trailer the app reads back ([`checkpoint_ref`]).
#[must_use]
pub fn checkpoint_message(hidden_ref: &str) -> String {
    let mut parts = hidden_ref.splitn(5, '/').skip(3);
    let (node, last) = (parts.next(), parts.next());
    let what = match (node, last.and_then(|l| l.split_once('_'))) {
        (Some(node), Some(("iter", "1"))) => format!("the work {node} left uncommitted"),
        (Some(node), Some(("iter", n))) => {
            format!("the work {node} left uncommitted (round {n})")
        }
        (Some(node), Some(("submit", _))) => format!("the work {node} handed in"),
        (Some(node), Some(("failed", _))) => format!("the work {node} left when it failed"),
        (Some(node), _) => format!("the work of {node}"),
        (None, _) => "the work of a flow step".to_owned(),
    };
    format!("{CHECKPOINT_SUBJECT}{what}\n\n{CHECKPOINT_TRAILER}: {hidden_ref}")
}

/// The hidden ref a checkpoint commit was made for, read from its message: its trailer, or the
/// subject older checkpoints had. `None` for any other commit.
#[must_use]
pub fn checkpoint_ref(message: &str) -> Option<&str> {
    let first = message.lines().next().unwrap_or_default();
    if let Some(old) = first.strip_prefix("flow checkpoint ") {
        return Some(old.trim());
    }
    let trailer = format!("{CHECKPOINT_TRAILER}: ");
    (message.lines().rev())
        .find_map(|l| l.strip_prefix(trailer.as_str()))
        .map(str::trim)
        .filter(|r| r.starts_with("refs/flows/"))
}

/// Pure helper resolving the base revision passed to `git worktree add --detach`.
pub(super) fn resolve_base_ref(commit_sha: &str) -> ContractResult<&str> {
    let trimmed = commit_sha.trim();
    if trimmed.is_empty() {
        return Ok("HEAD");
    }
    if trimmed.starts_with('-') || trimmed.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(ContractError::InvalidInput(format!(
            "invalid base commit_sha: {trimmed}"
        )));
    }
    Ok(trimmed)
}

/// Pure helper combining `git diff --cached --stat` and `git diff --cached` outputs.
pub(super) fn combine_diff_output(stat_bytes: &[u8], patch_bytes: &[u8]) -> Option<Vec<u8>> {
    let stat_empty = stat_bytes.iter().all(u8::is_ascii_whitespace);
    let patch_empty = patch_bytes.iter().all(u8::is_ascii_whitespace);

    match (stat_empty, patch_empty) {
        (true, true) => None,
        (false, true) => Some(stat_bytes.to_vec()),
        (true, false) => Some(patch_bytes.to_vec()),
        (false, false) => {
            let mut combined = Vec::with_capacity(stat_bytes.len() + patch_bytes.len() + 2);
            combined.extend_from_slice(stat_bytes);
            if combined.ends_with(b"\n\n") {
                // Already separated by a blank line.
            } else if combined.ends_with(b"\n") {
                combined.push(b'\n');
            } else {
                combined.extend_from_slice(b"\n\n");
            }
            combined.extend_from_slice(patch_bytes);
            Some(combined)
        }
    }
}

/// Resolved Git working-tree metadata for a directory inside a Git checkout or linked worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitWorkspaceInfo {
    /// Canonical path to `--git-common-dir` (shared across main checkout, subfolders, and worktrees).
    pub common_dir: PathBuf,
    /// Canonical path to `--show-toplevel` of this checkout or worktree.
    pub toplevel: PathBuf,
    /// Relative subfolder prefix (`--show-prefix`) inside `toplevel` (empty at checkout root).
    pub prefix: PathBuf,
    /// Resolved `HEAD` commit SHA when probed.
    pub head_commit: String,
}

fn parse_git_prefix(raw_prefix: &str) -> PathBuf {
    let mut prefix = PathBuf::new();
    for segment in raw_prefix.trim_matches('/').split('/') {
        if !segment.is_empty() {
            prefix.push(segment);
        }
    }
    prefix
}

async fn parse_git_workspace_output(
    cwd: &Path,
    stdout: &[u8],
) -> ContractResult<Option<GitWorkspaceInfo>> {
    let text = String::from_utf8_lossy(stdout);
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("true") {
        return Ok(None);
    }
    let Some(raw_prefix) = lines.next() else {
        return Ok(None);
    };
    let Some(raw_common) = lines.next().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Some(raw_toplevel) = lines.next().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let Some(head_commit) = lines.next().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };

    let common_rel = Path::new(raw_common);
    let abs_common = if common_rel.is_absolute() {
        common_rel.to_path_buf()
    } else {
        cwd.join(common_rel)
    };
    let common_dir = tokio::fs::canonicalize(&abs_common).await.map_err(|err| {
        ContractError::Git(format!(
            "failed to canonicalize git common dir '{}': {err}",
            abs_common.display()
        ))
    })?;

    let top_rel = Path::new(raw_toplevel);
    let abs_top = if top_rel.is_absolute() {
        top_rel.to_path_buf()
    } else {
        cwd.join(top_rel)
    };
    let toplevel = tokio::fs::canonicalize(&abs_top).await.map_err(|err| {
        ContractError::Git(format!(
            "failed to canonicalize git toplevel '{}': {err}",
            abs_top.display()
        ))
    })?;

    Ok(Some(GitWorkspaceInfo {
        common_dir,
        toplevel,
        prefix: parse_git_prefix(raw_prefix.trim_end_matches('\r')),
        head_commit: head_commit.to_owned(),
    }))
}

const REV_PARSE_WORKSPACE_ARGS: [&str; 6] = [
    "rev-parse",
    "--is-inside-work-tree",
    "--show-prefix",
    "--git-common-dir",
    "--show-toplevel",
    "HEAD",
];

pub(super) async fn join_worktree_prefix(
    worktree_path: PathBuf,
    prefix: &Path,
) -> ContractResult<PathBuf> {
    if prefix.as_os_str().is_empty() {
        Ok(worktree_path)
    } else {
        let subdir = worktree_path.join(prefix);
        tokio::fs::create_dir_all(&subdir).await?;
        Ok(subdir)
    }
}

/// Probes whether `dir` lies inside a Git working tree with a valid `HEAD` commit, returning its
/// canonical Git common directory, checkout top-level, and relative subfolder prefix.
pub async fn probe_git_workspace(dir: &Path) -> Option<GitWorkspaceInfo> {
    let stdout = run_git_bytes(dir, &REV_PARSE_WORKSPACE_ARGS).await?;
    parse_git_workspace_output(dir, &stdout)
        .await
        .ok()
        .flatten()
}

pub(super) async fn resolve_git_workspace(dir: &Path) -> ContractResult<GitWorkspaceInfo> {
    let stdout = run_git(dir, REV_PARSE_WORKSPACE_ARGS).await?;
    parse_git_workspace_output(dir, &stdout)
        .await?
        .ok_or_else(|| {
            ContractError::Git(format!(
                "path '{}' is not inside a Git working tree",
                dir.display()
            ))
        })
}

pub(super) async fn is_valid_worktree_for_common_dir(
    worktree_path: &Path,
    expected_common_dir: &Path,
) -> bool {
    if !tokio::fs::try_exists(worktree_path).await.unwrap_or(false) {
        return false;
    }
    probe_git_workspace(worktree_path)
        .await
        .is_some_and(|info| info.common_dir == expected_common_dir)
}

fn append_exclude_lines_once(existing: &str, lines: &[&str]) -> Option<String> {
    let mut updated = existing.to_owned();
    let mut changed = false;
    for &entry in lines {
        if updated
            .lines()
            .any(|line| line.trim_end_matches('\r') == entry)
        {
            continue;
        }
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(entry);
        updated.push('\n');
        changed = true;
    }
    changed.then_some(updated)
}

pub(super) async fn ensure_git_exclude_lines(
    workspace_root: &Path,
    exclude_lines: &[&str],
) -> ContractResult<()> {
    if exclude_lines.is_empty() {
        return Ok(());
    }
    let Some(bytes) = run_git_bytes(
        workspace_root,
        &[
            "rev-parse",
            "--is-inside-work-tree",
            "--git-path",
            "info/exclude",
        ],
    )
    .await
    else {
        return Ok(());
    };
    let stdout = String::from_utf8_lossy(&bytes);
    let mut lines = stdout.lines();
    if lines.next().map(str::trim) != Some("true") {
        return Ok(());
    }
    let Some(raw_exclude) = lines.next().map(str::trim).filter(|line| !line.is_empty()) else {
        return Ok(());
    };

    let rel_or_abs = Path::new(raw_exclude);
    let exclude_path = if rel_or_abs.is_absolute() {
        rel_or_abs.to_path_buf()
    } else {
        workspace_root.join(rel_or_abs)
    };

    let existing = match tokio::fs::read_to_string(&exclude_path).await {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(ContractError::Io(err)),
    };

    let Some(updated) = append_exclude_lines_once(&existing, exclude_lines) else {
        return Ok(());
    };

    if let Some(parent) = exclude_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let seq = EXCLUDE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = exclude_path.with_extension(format!("tmp.{}.{seq}", std::process::id()));
    tokio::fs::write(&tmp_path, updated).await?;
    if let Err(err) = tokio::fs::rename(&tmp_path, &exclude_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(ContractError::Io(err));
    }
    Ok(())
}

/// Appends `.prometheon/` ([`WORKSPACE_GIT_EXCLUDE_LINE`]) once to `<git-dir>/info/exclude`
/// when `workspace_root` is inside a Git working tree (repository root, subfolder, or linked
/// worktree). Never creates or edits `.gitignore`; no-op for non-Git directories.
pub async fn ensure_workspace_git_exclude(workspace_root: &Path) -> ContractResult<()> {
    ensure_git_exclude_lines(workspace_root, &[WORKSPACE_GIT_EXCLUDE_LINE]).await
}

/// Rewrites the repository-root path `path` relative to the subfolder `prefix`.
pub(super) fn relative_to_prefix(path: &str, prefix: &str) -> String {
    let base: Vec<&str> = prefix.split('/').filter(|s| !s.is_empty()).collect();
    let parts: Vec<&str> = path.split('/').collect();
    let common = base
        .iter()
        .zip(&parts)
        .take_while(|(a, b)| a == b)
        .count()
        .min(parts.len().saturating_sub(1));
    let mut out = "../".repeat(base.len().saturating_sub(common));
    out.push_str(&parts.get(common..).unwrap_or_default().join("/"));
    out
}

/// Refuses a revision Git could read as an option.
pub(super) fn plain_rev(rev: &str) -> ContractResult<&str> {
    let rev = rev.trim();
    if rev.is_empty() || rev.starts_with('-') || rev.contains(char::is_whitespace) {
        return Err(ContractError::InvalidInput(format!(
            "'{rev}' is not a Git revision"
        )));
    }
    Ok(rev)
}

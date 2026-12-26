use std::{
    collections::{BTreeMap, HashMap},
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetKind, AssetStore, ContractError, ContractResult, GitSnapshot, NodeId, RunId,
    WORKSPACE_GIT_EXCLUDE_LINE, WorktreeDriver, WorktreeMergeOutcome, WorktreeOptions,
    is_safe_relative_path,
};
use sqlx::SqlitePool;
use tokio::{process::Command, sync::Mutex};
use tracing::{debug, warn};

use crate::{
    identity::IdentityEnv,
    leases::{
        WorktreeLease, delete_lease, delete_lease_by_id, get_lease, init_worktree_leases_schema,
        lease_id_for, list_all_leases, list_expired_leases, now_unix_ms, upsert_lease,
    },
    repo_inspect::{list_active_hooks, repo_uses_lfs, submodule_paths},
};

/// Default worktree lease time-to-live (1 hour in milliseconds).
pub const DEFAULT_LEASE_TTL_MS: u64 = 3_600_000;

const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
static EXCLUDE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Git environment variables that must be cleared when invoking `git -C <path>` so parent
/// git hooks or enclosing worktrees never hijack the target repository.
pub(crate) const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

fn validate_git_ref_syntax(full_ref: &str) -> ContractResult<usize> {
    if full_ref.contains("..")
        || full_ref.contains("@{")
        || full_ref.contains("//")
        || full_ref.ends_with('/')
        || full_ref.ends_with('.')
        || full_ref.ends_with(".lock")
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
        if segment.is_empty() || segment.starts_with('.') || segment.ends_with(".lock") {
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

/// Pure helper resolving the base revision passed to `git worktree add --detach`.
fn resolve_base_ref(commit_sha: &str) -> ContractResult<&str> {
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
fn combine_diff_output(stat_bytes: &[u8], patch_bytes: &[u8]) -> Option<Vec<u8>> {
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

pub(crate) struct GitOutput {
    pub(crate) stdout: Vec<u8>,
}

pub(crate) async fn run_git<I, S>(cwd: &Path, args: I) -> ContractResult<GitOutput>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let arg_list: Vec<OsString> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_os_string())
        .collect();

    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd);
    for arg in &arg_list {
        cmd.arg(arg);
    }
    cmd.stdin(Stdio::null());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }

    let output = cmd.output().await.map_err(|err| {
        ContractError::Git(format!("failed to spawn git in '{}': {err}", cwd.display()))
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let rendered_args: Vec<String> = arg_list
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        return Err(ContractError::Git(format!(
            "git -C {} {} failed (status {:?}): stderr='{}' stdout='{}'",
            cwd.display(),
            rendered_args.join(" "),
            output.status.code(),
            stderr.trim(),
            stdout.trim()
        )));
    }

    Ok(GitOutput {
        stdout: output.stdout,
    })
}

pub(crate) async fn run_git_stdout_trimmed<I, S>(cwd: &Path, args: I) -> ContractResult<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = run_git(cwd, args).await?;
    let text = String::from_utf8(out.stdout)
        .map_err(|err| ContractError::Git(format!("non-UTF-8 git output: {err}")))?;
    Ok(text.trim().to_owned())
}

pub(crate) async fn run_git_bytes(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    run_git_bytes_env(cwd, args, &[]).await
}

/// [`run_git_bytes`] with environment changes: `Some` sets a variable, `None` removes it.
async fn run_git_bytes_env(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, Option<&OsStr>)],
) -> Option<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    apply_envs(&mut cmd, envs);
    match tokio::time::timeout(GIT_PROBE_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => Some(out.stdout),
        _ => None,
    }
}

pub(crate) async fn run_git_probe(cwd: &Path, args: &[&str]) -> Option<String> {
    run_git_probe_env(cwd, args, &[]).await
}

/// [`run_git_probe`] with environment changes, as [`run_git_bytes_env`] takes them.
async fn run_git_probe_env(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, Option<&OsStr>)],
) -> Option<String> {
    Some(
        String::from_utf8_lossy(&run_git_bytes_env(cwd, args, envs).await?)
            .trim()
            .to_owned(),
    )
}

fn apply_envs(cmd: &mut Command, envs: &[(&str, Option<&OsStr>)]) {
    for (key, value) in envs {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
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

async fn join_worktree_prefix(worktree_path: PathBuf, prefix: &Path) -> ContractResult<PathBuf> {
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

async fn resolve_git_workspace(dir: &Path) -> ContractResult<GitWorkspaceInfo> {
    let out = run_git(dir, REV_PARSE_WORKSPACE_ARGS).await?;
    parse_git_workspace_output(dir, &out.stdout)
        .await?
        .ok_or_else(|| {
            ContractError::Git(format!(
                "path '{}' is not inside a Git working tree",
                dir.display()
            ))
        })
}

async fn is_valid_worktree_for_common_dir(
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

async fn ensure_git_exclude_lines(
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

/// Shared per-repository async lock map so multiple workspace drivers never run concurrent
/// `git worktree add/remove/update-ref` commands against the same underlying Git repository.
pub type SharedRepoLocks = Arc<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>>;

/// Host-native Git worktree driver with per-repository locking, crash-safe SQLite lease tracking,
/// and detached hidden-ref checkpoints (`refs/flows/{run_id}/{node_id}/iter_{n}`).
pub struct GitWorktreeDriver {
    pool: SqlitePool,
    asset_store: Arc<dyn AssetStore>,
    lease_ttl_ms: u64,
    repo_locks: SharedRepoLocks,
    worktree_options: Arc<Mutex<HashMap<PathBuf, WorktreeOptions>>>,
    /// The Git configuration of its snapshot commits and merges.
    identity_env: IdentityEnv,
}

impl fmt::Debug for GitWorktreeDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitWorktreeDriver")
            .field("lease_ttl_ms", &self.lease_ttl_ms)
            .finish_non_exhaustive()
    }
}

impl GitWorktreeDriver {
    /// Creates a new `GitWorktreeDriver` writing checkouts only to caller-supplied destinations.
    #[must_use]
    pub fn new(pool: SqlitePool, asset_store: Arc<dyn AssetStore>) -> Self {
        Self::with_repo_locks(pool, asset_store, Arc::new(Mutex::new(HashMap::new())))
    }

    /// Creates a new `GitWorktreeDriver` sharing `repo_locks` with sibling workspace drivers.
    #[must_use]
    pub fn with_repo_locks(
        pool: SqlitePool,
        asset_store: Arc<dyn AssetStore>,
        repo_locks: SharedRepoLocks,
    ) -> Self {
        Self {
            pool,
            asset_store,
            lease_ttl_ms: DEFAULT_LEASE_TTL_MS,
            repo_locks,
            worktree_options: Arc::new(Mutex::new(HashMap::new())),
            identity_env: IdentityEnv::Process,
        }
    }

    /// The same driver committing and merging with the configuration `env` names, never with
    /// an identity from the daemon's environment.
    #[must_use]
    pub fn with_identity_env(mut self, env: IdentityEnv) -> Self {
        self.identity_env = env;
        self
    }

    /// Configures the lease TTL in milliseconds.
    #[must_use]
    pub const fn with_lease_ttl_ms(mut self, ttl_ms: u64) -> Self {
        self.lease_ttl_ms = ttl_ms;
        self
    }

    /// Ensures the `worktree_leases` SQLite table exists.
    pub async fn init_schema(&self) -> ContractResult<()> {
        init_worktree_leases_schema(&self.pool).await
    }

    async fn repo_lock(&self, canonical_repo_root: &Path) -> Arc<Mutex<()>> {
        let mut locks = self.repo_locks.lock().await;
        if let Some(existing) = locks.get(canonical_repo_root) {
            return Arc::clone(existing);
        }
        let created = Arc::new(Mutex::new(()));
        locks.insert(canonical_repo_root.to_path_buf(), Arc::clone(&created));
        created
    }

    fn ttl_ms_i64(&self) -> i64 {
        i64::try_from(self.lease_ttl_ms).unwrap_or(i64::MAX)
    }

    async fn force_remove_worktree_locked(
        repo_root: Option<&Path>,
        worktree_path: &Path,
        remove_empty_parent: bool,
    ) {
        if let Some(root) = repo_root
            && tokio::fs::try_exists(root).await.unwrap_or(false)
        {
            let args: [OsString; 4] = [
                OsString::from("worktree"),
                OsString::from("remove"),
                OsString::from("--force"),
                worktree_path.as_os_str().to_os_string(),
            ];
            if let Err(err) = run_git(root, &args).await {
                debug!(
                    repo_root = %root.display(),
                    worktree = %worktree_path.display(),
                    error = %err,
                    "git worktree remove returned non-zero (continuing cleanup)"
                );
            }
        }

        if tokio::fs::try_exists(worktree_path).await.unwrap_or(false)
            && let Err(err) = tokio::fs::remove_dir_all(worktree_path).await
        {
            warn!(
                worktree = %worktree_path.display(),
                error = %err,
                "failed to remove leftover worktree directory"
            );
        }

        if let Some(root) = repo_root
            && tokio::fs::try_exists(root).await.unwrap_or(false)
            && let Err(err) = run_git(root, ["worktree", "prune"]).await
        {
            warn!(
                repo_root = %root.display(),
                error = %err,
                "git worktree prune returned non-zero"
            );
        }

        if remove_empty_parent && let Some(parent) = worktree_path.parent() {
            let _ = tokio::fs::remove_dir(parent).await;
        }
    }
    async fn resolve_branch_target(
        workspace_root: &Path,
        branch_name: &str,
        commit_sha: &str,
    ) -> ContractResult<(String, String, GitWorkspaceInfo)> {
        let full_ref = validate_branch_ref(branch_name)?;
        let trimmed_sha = commit_sha.trim();
        if trimmed_sha.is_empty() {
            return Err(ContractError::InvalidInput(
                "branch commit_sha must not be empty".to_owned(),
            ));
        }
        let rev = resolve_base_ref(trimmed_sha)?.to_owned();
        let workspace_path = tokio::fs::canonicalize(workspace_root)
            .await
            .map_err(|err| {
                ContractError::Git(format!(
                    "failed to canonicalize workspace_root '{}': {err}",
                    workspace_root.display()
                ))
            })?;
        let git_info = resolve_git_workspace(&workspace_path).await?;
        Ok((full_ref, rev, git_info))
    }

    fn opts_key(p: &Path) -> PathBuf {
        std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
    }

    /// The commit `HEAD` points at in `worktree`.
    ///
    /// # Errors
    /// Fails when `worktree` is not a Git checkout or has no commit.
    pub async fn head_rev(worktree: &Path) -> ContractResult<String> {
        run_git_stdout_trimmed(worktree, ["rev-parse", "--verify", "HEAD^{commit}"]).await
    }

    /// How many commits `HEAD` has that `start_ref` does not.
    ///
    /// # Errors
    /// Fails on an option-like or unknown `start_ref`, or when Git fails.
    pub async fn commits_since(worktree: &Path, start_ref: &str) -> ContractResult<u32> {
        let range = format!("{}..HEAD", plain_rev(start_ref)?);
        let count =
            run_git_stdout_trimmed(worktree, ["rev-list", "--count", range.as_str()]).await?;
        count
            .parse()
            .map_err(|err| ContractError::Git(format!("bad rev-list count '{count}': {err}")))
    }

    /// `true` when at least one commit was made on top of `start_ref`.
    ///
    /// # Errors
    /// See [`Self::commits_since`].
    pub async fn has_new_commit_since(worktree: &Path, start_ref: &str) -> ContractResult<bool> {
        Ok(Self::commits_since(worktree, start_ref).await? > 0)
    }

    /// `true` when no tracked change and no untracked, non-ignored file is left in `worktree`.
    ///
    /// # Errors
    /// Fails when `worktree` is not a Git checkout.
    pub async fn is_clean_worktree(worktree: &Path) -> ContractResult<bool> {
        let out = run_git(worktree, ["status", "--porcelain", "--untracked-files=all"]).await?;
        Ok(out.stdout.iter().all(u8::is_ascii_whitespace))
    }

    /// Paths that differ from `start_ref` anywhere in the repository (committed, staged or
    /// unstaged changes, plus untracked files that are not ignored), sorted and relative to
    /// `worktree`: when it is a subfolder of the repository, a file outside it reads `../...`.
    ///
    /// # Errors
    /// Fails on an option-like or unknown `start_ref`, or when Git fails.
    pub async fn changed_files_since(
        worktree: &Path,
        start_ref: &str,
    ) -> ContractResult<Vec<String>> {
        let rev = plain_rev(start_ref)?;
        let prefix = run_git_stdout_trimmed(worktree, ["rev-parse", "--show-prefix"]).await?;
        let diff = run_git(
            worktree,
            [
                "diff",
                "--name-only",
                "--no-relative",
                "--no-renames",
                "-z",
                rev,
                "--",
            ],
        )
        .await?;
        let untracked = run_git(
            worktree,
            [
                "ls-files",
                "--others",
                "--exclude-standard",
                "--full-name",
                "-z",
                "--",
                ":/",
            ],
        )
        .await?;
        let mut files: Vec<String> = diff
            .stdout
            .split(|b| *b == 0)
            .chain(untracked.stdout.split(|b| *b == 0))
            .filter(|p| !p.is_empty())
            .map(|p| relative_to_prefix(&String::from_utf8_lossy(p), &prefix))
            .collect();
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// The binary patch from `start_ref` to the whole repository as it is now: its commits,
    /// staged and unstaged edits and untracked files that are not ignored. A throwaway index
    /// leaves the real one untouched, so reading the patch changes nothing in the folder.
    /// `None` when nothing changed.
    ///
    /// # Errors
    /// Fails on an option-like or unknown `start_ref`, or when Git fails.
    pub async fn patch_since(worktree: &Path, start_ref: &str) -> ContractResult<Option<Vec<u8>>> {
        let rev = plain_rev(start_ref)?;
        let git_dir = run_git_stdout_trimmed(worktree, ["rev-parse", "--absolute-git-dir"]).await?;
        let seq = EXCLUDE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let index = Path::new(&git_dir).join(format!(
            "prometheon-patch-{}-{seq}.index",
            std::process::id()
        ));
        let mut steps = vec![vec!["read-tree", rev], vec!["add", "-A", "--", ":/"]];
        steps.push(vec!["diff", "--cached", "--binary", "--no-color", rev]);
        let mut patch = Vec::new();
        let mut failed = None;
        for args in steps {
            let mut cmd = Command::new("git");
            cmd.arg("-C").arg(worktree).args(&args).stdin(Stdio::null());
            for key in ISOLATED_GIT_ENV_KEYS {
                cmd.env_remove(key);
            }
            cmd.env("GIT_INDEX_FILE", &index)
                .env("GIT_TERMINAL_PROMPT", "0");
            match cmd.output().await {
                Ok(out) if out.status.success() => patch = out.stdout,
                Ok(out) => failed = Some(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
                Err(err) => failed = Some(err.to_string()),
            }
            if let Some(err) = &failed {
                let _ = tokio::fs::remove_file(&index).await;
                return Err(ContractError::Git(format!(
                    "git {} failed: {err}",
                    args.join(" ")
                )));
            }
        }
        let _ = tokio::fs::remove_file(&index).await;
        Ok((!patch.iter().all(u8::is_ascii_whitespace)).then_some(patch))
    }

    /// Applies the patch file `patch` at the top of the checkout `dir` is in (never from a
    /// subfolder, where Git would skip every path outside it), whole or not at all.
    ///
    /// # Errors
    /// Fails with Git's own words when the patch does not apply.
    pub async fn apply_patch(dir: &Path, patch: &Path) -> ContractResult<()> {
        let top = run_git_stdout_trimmed(dir, ["rev-parse", "--show-toplevel"]).await?;
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&top)
            .args(["apply", "--whitespace=nowarn", "--"]);
        cmd.arg(patch)
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0");
        for key in ISOLATED_GIT_ENV_KEYS {
            cmd.env_remove(key);
        }
        let out = cmd.output().await?;
        if out.status.success() {
            return Ok(());
        }
        Err(ContractError::Git(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ))
    }

    /// Puts an app-managed checkout back at `start_ref`, dropping its commits, edits and
    /// untracked files. Refuses any checkout whose repository lies outside `managed_root`
    /// (`<workspace>/.prometheon/`), so the user's own folder and branches are never reset.
    ///
    /// # Errors
    /// Fails on a folder that is not managed, an option-like `start_ref`, or when Git fails.
    pub async fn reset_managed_to(
        worktree: &Path,
        start_ref: &str,
        managed_root: &Path,
    ) -> ContractResult<()> {
        let rev = plain_rev(start_ref)?;
        let info = resolve_git_workspace(worktree).await?;
        let root = tokio::fs::canonicalize(managed_root).await?;
        let top = tokio::fs::canonicalize(&info.toplevel).await?;
        if top == root || !top.starts_with(&root) {
            return Err(ContractError::InvalidInput(format!(
                "'{}' is not a checkout Prometheon manages",
                worktree.display()
            )));
        }
        run_git(&top, ["reset", "--hard", rev]).await?;
        run_git(&top, ["clean", "-fd"]).await?;
        Ok(())
    }
}

/// Rewrites the repository-root path `path` relative to the subfolder `prefix`
/// (`rev-parse --show-prefix`, empty at the root), going up with `../` where needed.
fn relative_to_prefix(path: &str, prefix: &str) -> String {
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
fn plain_rev(rev: &str) -> ContractResult<&str> {
    let rev = rev.trim();
    if rev.is_empty() || rev.starts_with('-') || rev.contains(char::is_whitespace) {
        return Err(ContractError::InvalidInput(format!(
            "'{rev}' is not a Git revision"
        )));
    }
    Ok(rev)
}

fn normalize_ignored_paths(paths: &[String]) -> ContractResult<Vec<String>> {
    let mut out = Vec::new();
    for raw in paths {
        let t = raw.trim();
        let segs: Vec<&str> = t
            .split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        let bad = segs
            .iter()
            .any(|s| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon"));
        if !is_safe_relative_path(t) || segs.is_empty() || bad {
            return Err(ContractError::InvalidInput(format!(
                "unsafe ignored_files_to_copy path: '{raw}'"
            )));
        }
        let norm = segs.join("/");
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    Ok(out)
}

fn prefix_rels(prefix: &Path, rels: &[String]) -> Vec<String> {
    let pfx = prefix.to_string_lossy().replace('\\', "/");
    let pfx = pfx.trim_matches('/');
    if pfx.is_empty() {
        rels.to_vec()
    } else {
        rels.iter().map(|r| format!("{pfx}/{r}")).collect()
    }
}

fn copy_safe_sync(src_root: &Path, src: &Path, dst: &Path) -> ContractResult<()> {
    let cs = std::fs::canonicalize(src)?;
    if !cs.starts_with(src_root) {
        return Err(ContractError::InvalidInput(format!(
            "ignored path escapes repo: '{}'",
            src.display()
        )));
    }
    let meta = std::fs::metadata(&cs)?;
    if meta.is_file() {
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::copy(&cs, dst)?;
    } else if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        for ent in std::fs::read_dir(&cs)?.flatten() {
            let n = ent.file_name();
            if !matches!(n.to_string_lossy().as_ref(), ".git" | ".prometheon") {
                copy_safe_sync(src_root, &ent.path(), &dst.join(n))?;
            }
        }
    }
    Ok(())
}

async fn apply_ignored(
    ws: &Path,
    wt: &Path,
    target: &Path,
    rels: &[String],
    top_rels: &[String],
) -> ContractResult<()> {
    if rels.is_empty() {
        return Ok(());
    }
    let anchored: Vec<String> = top_rels.iter().map(|p| format!("/{p}")).collect();
    let refs: Vec<&str> = anchored.iter().map(String::as_str).collect();
    ensure_git_exclude_lines(wt, &refs).await?;
    for rel in rels {
        let src = ws.join(rel);
        if src.exists() {
            copy_safe_sync(ws, &src, &target.join(rel))?;
        }
    }
    Ok(())
}

async fn has_git_lfs() -> bool {
    let mut cmd = Command::new("git-lfs");
    cmd.arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    tokio::time::timeout(GIT_PROBE_TIMEOUT, cmd.kill_on_drop(true).status())
        .await
        .is_ok_and(|r| r.is_ok_and(|s| s.success()))
}

async fn check_submodules_clean(top: &Path) -> ContractResult<()> {
    for sub in submodule_paths(top).await {
        let dp = run_git_probe(top, &["status", "--porcelain", "--", &sub])
            .await
            .is_some_and(|s| !s.is_empty());
        let sd = top.join(&sub);
        let di = sd.join(".git").exists()
            && run_git_probe(&sd, &["status", "--porcelain"])
                .await
                .is_some_and(|s| !s.is_empty());
        if dp || di {
            return Err(ContractError::Git(format!(
                "dirty submodule '{sub}' refused when allow_submodule_commits is false"
            )));
        }
    }
    Ok(())
}

async fn ensure_ignored_unstaged(top: &Path, rels: &[String]) -> ContractResult<()> {
    if rels.is_empty() {
        return Ok(());
    }
    for rel in rels {
        let _ = run_git(top, ["reset", "-q", "HEAD", "--", rel]).await;
        let _ = run_git(top, ["reset", "-q", "--", rel]).await;
    }
    let Some(bytes) = run_git_bytes(top, &["diff", "--cached", "--name-only", "-z"]).await else {
        return Ok(());
    };
    for raw in bytes.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let staged = String::from_utf8_lossy(raw);
        if rels
            .iter()
            .any(|r| staged == r.as_str() || staged.starts_with(&format!("{r}/")))
        {
            return Err(ContractError::InvalidInput(format!(
                "ignored file '{staged}' must not be committed"
            )));
        }
    }
    Ok(())
}

/// A git command in `top` with the configuration `env` names and no identity from the
/// daemon's environment; the fallback identity where that configuration has none.
async fn git_cmd_with_identity(top: &Path, env: &IdentityEnv) -> Command {
    let envs = env.vars();
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(top)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    apply_envs(&mut cmd, &envs);
    // IDENTITY-FALLBACK: a snapshot or merge in a repository without an identity is made as
    // "Prometheon <prometheon@local>"; whether to keep that is a separate product decision.
    if run_git_probe_env(top, &["config", "--get", "user.name"], &envs)
        .await
        .is_none()
    {
        cmd.args(["-c", "user.name=Prometheon"]);
    }
    if run_git_probe_env(top, &["config", "--get", "user.email"], &envs)
        .await
        .is_none()
    {
        cmd.args(["-c", "user.email=prometheon@local"]);
    }
    cmd
}

async fn classify_commit_or_merge_err(
    top: &Path,
    stderr: &str,
    stdout: &str,
    hooks_enabled: bool,
    signing: bool,
) -> Option<ContractError> {
    let combined = match (stderr.trim(), stdout.trim()) {
        ("", s) | (s, "") => s.to_owned(),
        (e, o) => format!("{e}\n{o}"),
    };
    let low = combined.to_ascii_lowercase();
    let sign_err = [
        "gpg failed to sign",
        "failed to write commit object",
        "signing failed",
        "signingkey",
        "pinentry",
        "ssh-keygen",
        "secret key",
    ]
    .iter()
    .any(|n| low.contains(n));
    if signing && (sign_err || !hooks_enabled) {
        return Some(ContractError::GitSigningBlocked { reason: combined });
    }
    if hooks_enabled {
        let active = list_active_hooks(top).await;
        let hook = ["commit-msg", "prepare-commit-msg", "pre-commit"]
            .into_iter()
            .find(|n| combined.contains(n))
            .or_else(|| {
                ["pre-commit", "prepare-commit-msg", "commit-msg"]
                    .into_iter()
                    .find(|n| active.iter().any(|h| h == n))
            });
        if let Some(h) = hook {
            return Some(ContractError::GitHookRejected {
                hook: h.to_owned(),
                output: combined,
            });
        }
    }
    None
}

async fn commit_with_options(
    top: &Path,
    msg: &str,
    hooks_enabled: bool,
    env: &IdentityEnv,
) -> ContractResult<()> {
    let gpgsign = ["config", "--bool", "--get", "commit.gpgsign"];
    let signing = run_git_probe_env(top, &gpgsign, &env.vars())
        .await
        .as_deref()
        == Some("true");
    let mut cmd = git_cmd_with_identity(top, env).await;
    cmd.arg("commit");
    if !hooks_enabled {
        cmd.arg("--no-verify");
    }
    cmd.args(["--allow-empty", "-m", msg]);
    let out = cmd.output().await.map_err(|e| {
        ContractError::Git(format!(
            "failed to spawn git commit in '{}': {e}",
            top.display()
        ))
    })?;
    if out.status.success() {
        return Ok(());
    }
    let (se, so) = (
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout),
    );
    if let Some(err) = classify_commit_or_merge_err(top, &se, &so, hooks_enabled, signing).await {
        return Err(err);
    }
    Err(ContractError::Git(format!(
        "git commit in '{}' failed (status {:?}): stderr='{}' stdout='{}'",
        top.display(),
        out.status.code(),
        se.trim(),
        so.trim()
    )))
}

impl GitWorktreeDriver {
    /// The diff of HEAD when HEAD is the same node's submit checkpoint of the same run
    /// (`refs/flows/<run>/<node>/submit_<n>` next to the asked `.../iter_<n>`); `None` otherwise.
    async fn submit_diff(
        &self,
        toplevel: &Path,
        hidden_ref: &str,
    ) -> ContractResult<Option<flow_contracts::AssetHandle>> {
        let Some((node_prefix, _)) = hidden_ref.rsplit_once('/') else {
            return Ok(None);
        };
        let Ok(subject) = run_git_stdout_trimmed(toplevel, ["log", "-1", "--format=%s"]).await
        else {
            return Ok(None);
        };
        if !subject.starts_with(&format!("flow checkpoint {node_prefix}/submit_")) {
            return Ok(None);
        }
        let (Ok(stat), Ok(patch)) = (
            run_git(toplevel, ["diff", "--stat", "HEAD^", "HEAD"]).await,
            run_git(toplevel, ["diff", "HEAD^", "HEAD"]).await,
        ) else {
            return Ok(None);
        };
        let Some(combined) = combine_diff_output(&stat.stdout, &patch.stdout) else {
            return Ok(None);
        };
        let producer = parse_producer_node_from_ref(hidden_ref);
        let handle = self
            .asset_store
            .put_bytes(
                &combined,
                "diff.patch",
                AssetKind::Text,
                "text/x-diff",
                &producer,
            )
            .await?;
        Ok(Some(handle))
    }
}

#[async_trait]
impl WorktreeDriver for GitWorktreeDriver {
    async fn acquire(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base: &GitSnapshot,
        dest: &Path,
        exclusive_handoff: bool,
    ) -> ContractResult<PathBuf> {
        self.acquire_worktree_with_options(
            run_id,
            node_id,
            base,
            dest,
            exclusive_handoff,
            &WorktreeOptions::default(),
        )
        .await
    }

    async fn acquire_worktree_with_options(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base: &GitSnapshot,
        dest: &Path,
        exclusive_handoff: bool,
        options: &WorktreeOptions,
    ) -> ContractResult<PathBuf> {
        if base.repo_root.as_os_str().is_empty() || !base.repo_root.is_absolute() {
            return Err(ContractError::InvalidInput(format!(
                "workspace repo_root must be an explicit absolute path: '{}'",
                base.repo_root.display()
            )));
        }
        if dest.as_os_str().is_empty() || !dest.is_absolute() {
            return Err(ContractError::InvalidInput(format!(
                "worktree destination must be an explicit absolute path: '{}'",
                dest.display()
            )));
        }
        let normalized_ignored = normalize_ignored_paths(&options.ignored_files_to_copy)?;
        let workspace_path = tokio::fs::canonicalize(&base.repo_root)
            .await
            .map_err(|err| {
                ContractError::Git(format!(
                    "failed to canonicalize repo_root '{}': {err}",
                    base.repo_root.display()
                ))
            })?;
        let git_info = resolve_git_workspace(&workspace_path).await?;
        let base_ref = resolve_base_ref(&base.commit_sha)?;
        let worktree_path = dest.to_path_buf();
        let toplevel_ignored = prefix_rels(&git_info.prefix, &normalized_ignored);
        let stored_opts = WorktreeOptions {
            ignored_files_to_copy: toplevel_ignored.clone(),
            ..options.clone()
        };

        let repo_lock = self.repo_lock(&git_info.common_dir).await;
        let _guard = repo_lock.lock().await;

        // A checkout kept inside the repository's folder is kept out of its status; another
        // linked folder's run worktree lives in the workspace's folder, never in its own.
        let kept_inside = [&base.repo_root, &workspace_path, &git_info.toplevel];
        if kept_inside.iter().any(|dir| dest.starts_with(dir)) {
            ensure_workspace_git_exclude(&workspace_path).await?;
        }

        let now_ms = now_unix_ms();
        let expires_at_ms = now_ms.saturating_add(self.ttl_ms_i64());

        if exclusive_handoff
            && is_valid_worktree_for_common_dir(&worktree_path, &git_info.common_dir).await
        {
            let existing = get_lease(&self.pool, run_id, node_id).await?;
            let (id, created_at_ms) = match existing {
                Some(prev) => (prev.id, prev.created_at_ms),
                None => (lease_id_for(run_id, node_id), now_ms),
            };
            let refreshed = WorktreeLease {
                id,
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                repo_root: git_info.common_dir.clone(),
                worktree_path: worktree_path.clone(),
                pid: i64::from(std::process::id()),
                created_at_ms,
                expires_at_ms,
            };
            upsert_lease(&self.pool, &refreshed).await?;
            debug!(
                run_id = %run_id,
                node_id = %node_id,
                worktree = %worktree_path.display(),
                "reused existing worktree via exclusive handoff"
            );
            let target_dir = join_worktree_prefix(worktree_path.clone(), &git_info.prefix).await?;
            apply_ignored(
                &workspace_path,
                &worktree_path,
                &target_dir,
                &normalized_ignored,
                &toplevel_ignored,
            )
            .await?;
            self.worktree_options
                .lock()
                .await
                .insert(Self::opts_key(&worktree_path), stored_opts);
            return Ok(target_dir);
        }

        if let Some(parent) = worktree_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Persist the lease row BEFORE invoking `git worktree add` for crash safety.
        let lease = WorktreeLease {
            id: lease_id_for(run_id, node_id),
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            repo_root: git_info.common_dir.clone(),
            worktree_path: worktree_path.clone(),
            pid: i64::from(std::process::id()),
            created_at_ms: now_ms,
            expires_at_ms,
        };
        upsert_lease(&self.pool, &lease).await?;

        if tokio::fs::try_exists(&worktree_path).await.unwrap_or(false) {
            Self::force_remove_worktree_locked(Some(&git_info.common_dir), &worktree_path, false)
                .await;
        } else if let Err(err) = run_git(&git_info.common_dir, ["worktree", "prune"]).await {
            debug!(
                common_dir = %git_info.common_dir.display(),
                error = %err,
                "pre-acquire git worktree prune returned non-zero"
            );
        }

        let add_args: [OsString; 7] = [
            OsString::from("-c"),
            OsString::from("core.longpaths=true"),
            OsString::from("worktree"),
            OsString::from("add"),
            OsString::from("--detach"),
            worktree_path.as_os_str().to_os_string(),
            OsString::from(base_ref),
        ];

        if let Err(err) = run_git(&workspace_path, &add_args).await {
            let _ = delete_lease(&self.pool, run_id, node_id).await;
            if tokio::fs::try_exists(&worktree_path).await.unwrap_or(false) {
                let _ = tokio::fs::remove_dir_all(&worktree_path).await;
            }
            return Err(err);
        }

        if worktree_path.join(".gitmodules").is_file() {
            run_git(
                &worktree_path,
                [
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "update",
                    "--init",
                    "--recursive",
                ],
            )
            .await?;
        }
        if repo_uses_lfs(&worktree_path, &git_info.common_dir).await && has_git_lfs().await {
            run_git(&worktree_path, ["lfs", "pull"]).await?;
        }

        debug!(
            run_id = %run_id,
            node_id = %node_id,
            common_dir = %git_info.common_dir.display(),
            worktree = %worktree_path.display(),
            base_ref,
            "acquired isolated detached worktree"
        );
        let target_dir = join_worktree_prefix(worktree_path.clone(), &git_info.prefix).await?;
        apply_ignored(
            &workspace_path,
            &worktree_path,
            &target_dir,
            &normalized_ignored,
            &toplevel_ignored,
        )
        .await?;
        self.worktree_options
            .lock()
            .await
            .insert(Self::opts_key(&worktree_path), stored_opts);
        Ok(target_dir)
    }

    async fn checkpoint(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<GitSnapshot> {
        validate_hidden_ref(hidden_ref)?;
        let git_info = resolve_git_workspace(worktree).await?;
        let toplevel = &git_info.toplevel;
        let options = self
            .worktree_options
            .lock()
            .await
            .get(&Self::opts_key(toplevel))
            .cloned()
            .unwrap_or_default();

        if !options.allow_submodule_commits {
            check_submodules_clean(toplevel).await?;
        }

        run_git(toplevel, ["add", "-A"]).await?;
        ensure_ignored_unstaged(toplevel, &options.ignored_files_to_copy).await?;

        let stat_out = run_git(toplevel, ["diff", "--cached", "--stat"]).await?;
        let patch_out = run_git(toplevel, ["diff", "--cached"]).await?;

        let diff_asset =
            if let Some(combined) = combine_diff_output(&stat_out.stdout, &patch_out.stdout) {
                let producer = parse_producer_node_from_ref(hidden_ref);
                let handle = self
                    .asset_store
                    .put_bytes(
                        &combined,
                        "diff.patch",
                        AssetKind::Text,
                        "text/x-diff",
                        &producer,
                    )
                    .await?;
                Some(handle)
            } else {
                None
            };
        // A shell-less agent's work was already committed by its own submit checkpoint, so this
        // one stages nothing: the node keeps that commit's diff, so the Inspector still shows it.
        let diff_asset = match diff_asset {
            Some(handle) => Some(handle),
            None => self.submit_diff(toplevel, hidden_ref).await?,
        };

        let commit_msg = format!("flow checkpoint {hidden_ref}");
        let env = &self.identity_env;
        commit_with_options(toplevel, &commit_msg, options.hooks_enabled, env).await?;

        let commit_sha = run_git_stdout_trimmed(toplevel, ["rev-parse", "HEAD"]).await?;

        {
            let repo_lock = self.repo_lock(&git_info.common_dir).await;
            let _guard = repo_lock.lock().await;
            run_git(
                toplevel,
                ["update-ref", "--no-deref", hidden_ref, &commit_sha],
            )
            .await?;
        }

        debug!(
            repo_root = %toplevel.display(),
            worktree = %worktree.display(),
            hidden_ref,
            commit_sha,
            has_diff = diff_asset.is_some(),
            "checkpointed detached worktree snapshot"
        );

        Ok(GitSnapshot {
            repo_root: git_info.toplevel,
            commit_sha,
            hidden_ref: hidden_ref.to_owned(),
            diff_asset,
            folder_heads: None,
        })
    }

    async fn rollback(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<()> {
        validate_hidden_ref(hidden_ref)?;
        let git_info = resolve_git_workspace(worktree).await?;
        run_git(&git_info.toplevel, ["reset", "--hard", hidden_ref]).await?;
        run_git(&git_info.toplevel, ["clean", "-fd"]).await?;
        if !git_info.prefix.as_os_str().is_empty() {
            tokio::fs::create_dir_all(git_info.toplevel.join(&git_info.prefix)).await?;
        }
        debug!(
            worktree = %worktree.display(),
            hidden_ref,
            "rolled back worktree to hidden ref"
        );
        Ok(())
    }

    async fn release(&self, run_id: &RunId, node_id: &NodeId) -> ContractResult<()> {
        let Some(lease) = get_lease(&self.pool, run_id, node_id).await? else {
            return Ok(());
        };
        let repo_lock = self.repo_lock(&lease.repo_root).await;
        let _guard = repo_lock.lock().await;
        Self::force_remove_worktree_locked(Some(&lease.repo_root), &lease.worktree_path, true)
            .await;
        let mut map = self.worktree_options.lock().await;
        map.remove(&lease.worktree_path);
        map.remove(&Self::opts_key(&lease.worktree_path));
        drop(map);
        delete_lease(&self.pool, run_id, node_id).await?;
        Ok(())
    }

    async fn prune_expired_leases(&self) -> ContractResult<()> {
        let now_ms = now_unix_ms();
        let expired = list_expired_leases(&self.pool, now_ms).await?;
        let all_leases = list_all_leases(&self.pool).await?;

        let mut to_prune: BTreeMap<String, WorktreeLease> = BTreeMap::new();
        for lease in expired {
            to_prune.insert(lease.id.clone(), lease);
        }
        for lease in all_leases {
            if !to_prune.contains_key(&lease.id)
                && !tokio::fs::try_exists(&lease.worktree_path)
                    .await
                    .unwrap_or(false)
            {
                to_prune.insert(lease.id.clone(), lease);
            }
        }

        for lease in to_prune.into_values() {
            let repo_lock = self.repo_lock(&lease.repo_root).await;
            let _guard = repo_lock.lock().await;
            Self::force_remove_worktree_locked(Some(&lease.repo_root), &lease.worktree_path, true)
                .await;
            let mut map = self.worktree_options.lock().await;
            map.remove(&lease.worktree_path);
            map.remove(&Self::opts_key(&lease.worktree_path));
            drop(map);
            delete_lease_by_id(&self.pool, &lease.id).await?;
        }

        Ok(())
    }

    async fn merge_snapshot(
        &self,
        worktree: &Path,
        other: &GitSnapshot,
    ) -> ContractResult<WorktreeMergeOutcome> {
        let git_info = resolve_git_workspace(worktree).await?;
        let options = self
            .worktree_options
            .lock()
            .await
            .get(&Self::opts_key(&git_info.toplevel))
            .cloned()
            .unwrap_or_default();
        let raw_rev = if !other.commit_sha.trim().is_empty() {
            other.commit_sha.as_str()
        } else {
            other.hidden_ref.as_str()
        };
        if raw_rev.trim().is_empty() {
            return Err(ContractError::InvalidInput(
                "cannot merge empty GitSnapshot revision".to_owned(),
            ));
        }
        let rev = resolve_base_ref(raw_rev)?;
        let requires_signing = run_git_probe_env(
            &git_info.toplevel,
            &["config", "--bool", "--get", "commit.gpgsign"],
            &self.identity_env.vars(),
        )
        .await
        .as_deref()
            == Some("true");

        let mut cmd = git_cmd_with_identity(&git_info.toplevel, &self.identity_env).await;
        cmd.args(["merge", "--no-edit"]);
        if !options.hooks_enabled {
            cmd.arg("--no-verify");
        }
        cmd.arg(rev).env("GIT_EDITOR", "true");

        let output = cmd.output().await.map_err(|err| {
            ContractError::Git(format!(
                "failed to spawn git merge in '{}': {err}",
                git_info.toplevel.display()
            ))
        })?;

        if output.status.success() {
            if !git_info.prefix.as_os_str().is_empty() {
                tokio::fs::create_dir_all(git_info.toplevel.join(&git_info.prefix)).await?;
            }
            return Ok(WorktreeMergeOutcome::Clean);
        }

        let unmerged = run_git_stdout_trimmed(&git_info.toplevel, ["ls-files", "-u"])
            .await
            .unwrap_or_default();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let is_conflict = !unmerged.is_empty()
            || stdout.contains("CONFLICT")
            || stderr.contains("Automatic merge failed");
        let _ = run_git(&git_info.toplevel, ["merge", "--abort"]).await;
        if is_conflict {
            return Ok(WorktreeMergeOutcome::Conflict);
        }
        if let Some(err) = classify_commit_or_merge_err(
            &git_info.toplevel,
            &stderr,
            &stdout,
            options.hooks_enabled,
            requires_signing,
        )
        .await
        {
            return Err(err);
        }

        Err(ContractError::Git(format!(
            "git merge {rev} in '{}' failed (status {:?}): stderr='{}' stdout='{}'",
            git_info.toplevel.display(),
            output.status.code(),
            stderr.trim(),
            stdout.trim()
        )))
    }

    async fn publish_branch(
        &self,
        workspace_root: &Path,
        branch_name: &str,
        commit_sha: &str,
    ) -> ContractResult<()> {
        let (full_ref, rev, git_info) =
            Self::resolve_branch_target(workspace_root, branch_name, commit_sha).await?;
        let repo_lock = self.repo_lock(&git_info.common_dir).await;
        let _guard = repo_lock.lock().await;
        run_git(
            &git_info.toplevel,
            [
                "update-ref",
                "--no-deref",
                full_ref.as_str(),
                rev.as_str(),
                "",
            ],
        )
        .await
        .map_err(|err| {
            ContractError::Git(format!("failed to publish branch '{branch_name}': {err}"))
        })?;
        Ok(())
    }

    async fn delete_branch(
        &self,
        workspace_root: &Path,
        branch_name: &str,
        expected_commit_sha: &str,
    ) -> ContractResult<()> {
        let (full_ref, rev, git_info) =
            Self::resolve_branch_target(workspace_root, branch_name, expected_commit_sha).await?;
        let repo_lock = self.repo_lock(&git_info.common_dir).await;
        let _guard = repo_lock.lock().await;
        run_git(
            &git_info.toplevel,
            [
                "update-ref",
                "--no-deref",
                "-d",
                full_ref.as_str(),
                rev.as_str(),
            ],
        )
        .await?;
        Ok(())
    }

    async fn head_differs_from(
        &self,
        worktree: &Path,
        commit: &str,
    ) -> ContractResult<Option<bool>> {
        if commit.trim().is_empty() || commit.starts_with('-') {
            return Ok(None);
        }
        let tree = |rev: String| async move {
            run_git_stdout_trimmed(worktree, ["rev-parse", "--verify", rev.as_str()]).await
        };
        let head = tree("HEAD^{tree}".to_owned()).await?;
        Ok(Some(head != tree(format!("{commit}^{{tree}}")).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cas::FsAssetStore;
    use flow_contracts::WorkspacePaths;
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
    use tempfile::TempDir;

    /// A patch against a start commit keeps the commits made on top of it, and applied from a
    /// subfolder of another checkout it still writes the paths outside that subfolder.
    #[tokio::test]
    async fn a_start_commit_patch_keeps_commits_and_applies_outside_the_subfolder()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let (repo, other) = (tmp.path().join("repo"), tmp.path().join("other"));
        tokio::fs::create_dir_all(repo.join("out")).await?;
        run_git(&repo, ["init", "-q"]).await?;
        let commit = [
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ];
        let commit = [&commit[..], &["commit", "-qm"]].concat();
        run_git(&repo, [&commit[..], &["init", "--allow-empty"]].concat()).await?;
        let base = run_git_stdout_trimmed(&repo, ["rev-parse", "HEAD"]).await?;
        let pin = base.as_str();
        let wt = other.to_string_lossy().into_owned();
        run_git(
            &repo,
            ["worktree", "add", "-q", "--detach", wt.as_str(), pin],
        )
        .await?;
        tokio::fs::write(repo.join("committed.txt"), "c").await?;
        run_git(&repo, ["add", "committed.txt"]).await?;
        run_git(&repo, [&commit[..], &["work"]].concat()).await?;
        tokio::fs::write(repo.join("outside.txt"), "o").await?;
        let patch = GitWorktreeDriver::patch_since(&repo, pin).await?;
        let file = tmp.path().join("cut.patch");
        tokio::fs::write(&file, patch.ok_or("no patch")?).await?;
        tokio::fs::create_dir_all(other.join("out")).await?;
        GitWorktreeDriver::apply_patch(&other.join("out"), &file).await?;
        assert!(other.join("committed.txt").is_file());
        assert!(other.join("outside.txt").is_file());
        let again = GitWorktreeDriver::apply_patch(&other, &file).await;
        assert!(matches!(again, Err(ContractError::Git(msg)) if msg.contains("already exists")));
        Ok(())
    }

    #[tokio::test]
    async fn subfolders_and_linked_worktree_share_lock_key_and_preserve_linked_workspace_root()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let main_repo = tmp.path().join("main-repo");
        let linked_wt = tmp.path().join("linked-wt");
        tokio::fs::create_dir_all(main_repo.join("apps/a")).await?;
        tokio::fs::create_dir_all(main_repo.join("apps/b")).await?;

        run_git(&main_repo, ["init", "-b", "main"]).await?;
        tokio::fs::write(main_repo.join("apps/a/a.txt"), "a").await?;
        tokio::fs::write(main_repo.join("apps/b/b.txt"), "b").await?;
        run_git(&main_repo, ["add", "-A"]).await?;
        run_git(
            &main_repo,
            [
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "init",
            ],
        )
        .await?;
        run_git(
            &main_repo,
            [
                "worktree",
                "add",
                "-b",
                "linked-branch",
                &linked_wt.to_string_lossy(),
                "HEAD",
            ],
        )
        .await?;

        let info_a = probe_git_workspace(&main_repo.join("apps/a"))
            .await
            .ok_or("expected git info for apps/a")?;
        let info_b = probe_git_workspace(&main_repo.join("apps/b"))
            .await
            .ok_or("expected git info for apps/b")?;
        let info_linked = probe_git_workspace(&linked_wt)
            .await
            .ok_or("expected git info for linked worktree")?;
        assert_eq!(info_a.common_dir, info_b.common_dir);
        assert_eq!(info_a.common_dir, info_linked.common_dir);

        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(tmp.path().join("leases.db"))
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal),
            )
            .await?;
        let ws_paths = WorkspacePaths::of(&linked_wt);
        let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws_paths.assets));
        let driver = GitWorktreeDriver::new(pool, store);
        driver.init_schema().await?;

        let lock_a = driver.repo_lock(&info_a.common_dir).await;
        let lock_b = driver.repo_lock(&info_b.common_dir).await;
        let lock_linked = driver.repo_lock(&info_linked.common_dir).await;
        assert!(Arc::ptr_eq(&lock_a, &lock_b));
        assert!(Arc::ptr_eq(&lock_a, &lock_linked));
        assert_eq!(driver.repo_locks.lock().await.len(), 1);

        // Checkpoint from a workspace that is itself a linked worktree keeps the linked worktree
        // as snapshot.repo_root so downstream steps acquire cleanly.
        let run_id = RunId::from("run_linked");
        let n1 = NodeId::from("step1");
        let n2 = NodeId::from("step2");
        let base = GitSnapshot {
            repo_root: linked_wt.clone(),
            commit_sha: info_linked.head_commit,
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        };
        let dest1 = ws_paths.run_worktree(&run_id, &n1).ok_or("dest1")?;
        let wt1 = driver.acquire(&run_id, &n1, &base, &dest1, false).await?;
        tokio::fs::write(wt1.join("from_step1.txt"), "linked-ok").await?;
        let mut snap1 = driver
            .checkpoint(&wt1, "refs/flows/run_linked/step1/iter_1")
            .await?;
        snap1.repo_root = linked_wt.clone();

        let dest2 = ws_paths.run_worktree(&run_id, &n2).ok_or("dest2")?;
        let wt2 = driver.acquire(&run_id, &n2, &snap1, &dest2, false).await?;
        assert_eq!(
            tokio::fs::read_to_string(wt2.join("from_step1.txt")).await?,
            "linked-ok"
        );

        // Publishing refuses an existing branch and leaves it unchanged; delete_branch removes
        // only a branch still at the expected commit.
        driver
            .publish_branch(&linked_wt, "prometheon/test-branch", &snap1.commit_sha)
            .await?;
        let dup_err = driver
            .publish_branch(&linked_wt, "prometheon/test-branch", &base.commit_sha)
            .await
            .err()
            .ok_or("expected duplicate publish_branch to fail")?;
        assert!(
            dup_err.to_string().contains("prometheon/test-branch"),
            "error must name branch: {dup_err}"
        );
        let tip = run_git_stdout_trimmed(
            &main_repo,
            ["rev-parse", "refs/heads/prometheon/test-branch"],
        )
        .await?;
        assert_eq!(tip, snap1.commit_sha);
        driver
            .delete_branch(&linked_wt, "prometheon/test-branch", &snap1.commit_sha)
            .await?;
        assert!(
            run_git(
                &main_repo,
                ["rev-parse", "--verify", "refs/heads/prometheon/test-branch"]
            )
            .await
            .is_err()
        );

        driver.release(&run_id, &n1).await?;
        driver.release(&run_id, &n2).await?;
        Ok(())
    }
}

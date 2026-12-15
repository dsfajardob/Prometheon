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
    WORKSPACE_GIT_EXCLUDE_LINE, WorktreeDriver,
};
use sqlx::SqlitePool;
use tokio::{process::Command, sync::Mutex};
use tracing::{debug, warn};

use crate::leases::{
    WorktreeLease, delete_lease, delete_lease_by_id, get_lease, init_worktree_leases_schema,
    lease_id_for, list_all_leases, list_expired_leases, now_unix_ms, upsert_lease,
};

/// Default worktree lease time-to-live (1 hour in milliseconds).
pub const DEFAULT_LEASE_TTL_MS: u64 = 3_600_000;

const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
static EXCLUDE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Git environment variables that must be cleared when invoking `git -C <path>` so parent
/// git hooks or enclosing worktrees never hijack the target repository.
const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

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
    if hidden_ref.contains("..")
        || hidden_ref.contains("@{")
        || hidden_ref.contains("//")
        || hidden_ref.ends_with('/')
        || hidden_ref.ends_with('.')
        || hidden_ref.ends_with(".lock")
        || hidden_ref.bytes().any(|b| {
            b <= 0x20
                || b == 0x7f
                || matches!(b, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        })
    {
        return Err(ContractError::InvalidInput(format!(
            "invalid Git hidden ref name: {hidden_ref}"
        )));
    }

    let mut segment_count: usize = 0;
    for segment in hidden_ref.split('/') {
        if segment.is_empty() || segment.starts_with('.') {
            return Err(ContractError::InvalidInput(format!(
                "invalid segment in Git hidden ref: {hidden_ref}"
            )));
        }
        segment_count = segment_count.saturating_add(1);
    }

    if segment_count < 3 {
        return Err(ContractError::InvalidInput(format!(
            "hidden ref must include a namespace under 'refs/': {hidden_ref}"
        )));
    }

    Ok(())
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

struct GitOutput {
    stdout: Vec<u8>,
}

async fn run_git<I, S>(cwd: &Path, args: I) -> ContractResult<GitOutput>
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
        ContractError::Git(format!(
            "failed to spawn git in '{}': {err}",
            cwd.display()
        ))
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

async fn run_git_stdout_trimmed<I, S>(cwd: &Path, args: I) -> ContractResult<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = run_git(cwd, args).await?;
    let text = String::from_utf8(out.stdout)
        .map_err(|err| ContractError::Git(format!("non-UTF-8 git output: {err}")))?;
    Ok(text.trim().to_owned())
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

async fn parse_git_workspace_output(cwd: &Path, stdout: &[u8]) -> ContractResult<Option<GitWorkspaceInfo>> {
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
    if lines.next().map(str::trim).is_none_or(str::is_empty) {
        return Ok(None);
    }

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
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(REV_PARSE_WORKSPACE_ARGS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }

    let output = match tokio::time::timeout(GIT_PROBE_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(_)) | Ok(Err(_)) | Err(_) => return None,
    };
    parse_git_workspace_output(dir, &output.stdout)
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

fn main_repo_root_from_common_dir(common_dir: &Path) -> ContractResult<PathBuf> {
    if common_dir.file_name().is_some_and(|name| name == ".git") {
        common_dir
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| {
                ContractError::Git(format!(
                    "git common dir '{}' has no parent directory",
                    common_dir.display()
                ))
            })
    } else {
        Ok(common_dir.to_path_buf())
    }
}

async fn resolve_lock_key(stored_repo_path: &Path) -> PathBuf {
    if let Some(info) = probe_git_workspace(stored_repo_path).await {
        return info.common_dir;
    }
    tokio::fs::canonicalize(stored_repo_path)
        .await
        .unwrap_or_else(|_| stored_repo_path.to_path_buf())
}

async fn is_valid_worktree_for_common_dir(worktree_path: &Path, expected_common_dir: &Path) -> bool {
    if !tokio::fs::try_exists(worktree_path).await.unwrap_or(false) {
        return false;
    }
    probe_git_workspace(worktree_path)
        .await
        .is_some_and(|info| info.common_dir == expected_common_dir)
}

/// Pure helper returning the updated `info/exclude` contents with `WORKSPACE_GIT_EXCLUDE_LINE`
/// appended once, or `None` if the line is already present.
#[must_use]
fn append_exclude_line_once(existing: &str) -> Option<String> {
    if existing
        .lines()
        .any(|line| line.trim_end_matches('\r') == WORKSPACE_GIT_EXCLUDE_LINE)
    {
        return None;
    }
    let mut updated =
        String::with_capacity(existing.len() + WORKSPACE_GIT_EXCLUDE_LINE.len() + 2);
    updated.push_str(existing);
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(WORKSPACE_GIT_EXCLUDE_LINE);
    updated.push('\n');
    Some(updated)
}

/// Appends `.prometheon/` ([`WORKSPACE_GIT_EXCLUDE_LINE`]) once to `<git-dir>/info/exclude`
/// when `workspace_root` is inside a Git working tree (repository root, subfolder, or linked
/// worktree). Never creates or edits `.gitignore`; no-op for non-Git directories.
pub async fn ensure_workspace_git_exclude(workspace_root: &Path) -> ContractResult<()> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(workspace_root)
        .args([
            "rev-parse",
            "--is-inside-work-tree",
            "--git-path",
            "info/exclude",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }

    let output = match tokio::time::timeout(GIT_PROBE_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(_)) | Ok(Err(_)) | Err(_) => return Ok(()),
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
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

    let Some(updated) = append_exclude_line_once(&existing) else {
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
        }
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

        let repo_lock = self.repo_lock(&git_info.common_dir).await;
        let _guard = repo_lock.lock().await;

        ensure_workspace_git_exclude(&workspace_path).await?;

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
                repo_root: git_info.common_dir,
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
            return join_worktree_prefix(worktree_path, &git_info.prefix).await;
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

        debug!(
            run_id = %run_id,
            node_id = %node_id,
            common_dir = %git_info.common_dir.display(),
            worktree = %worktree_path.display(),
            base_ref,
            "acquired isolated detached worktree"
        );
        join_worktree_prefix(worktree_path, &git_info.prefix).await
    }

    async fn checkpoint(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<GitSnapshot> {
        validate_hidden_ref(hidden_ref)?;
        let git_info = resolve_git_workspace(worktree).await?;
        let main_root = main_repo_root_from_common_dir(&git_info.common_dir)?;
        let repo_root = if git_info.prefix.as_os_str().is_empty() {
            main_root
        } else {
            main_root.join(&git_info.prefix)
        };
        let toplevel = &git_info.toplevel;

        run_git(toplevel, ["add", "-A"]).await?;

        let stat_out = run_git(toplevel, ["diff", "--cached", "--stat"]).await?;
        let patch_out = run_git(toplevel, ["diff", "--cached"]).await?;

        let diff_asset = if let Some(combined) =
            combine_diff_output(&stat_out.stdout, &patch_out.stdout)
        {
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

        let commit_msg = format!("flow checkpoint {hidden_ref}");
        run_git(
            toplevel,
            [
                "-c",
                "user.name=Prometheon",
                "-c",
                "user.email=prometheon@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--no-verify",
                "--allow-empty",
                "-m",
                &commit_msg,
            ],
        )
        .await?;

        let commit_sha = run_git_stdout_trimmed(toplevel, ["rev-parse", "HEAD"]).await?;

        {
            let repo_lock = self.repo_lock(&git_info.common_dir).await;
            let _guard = repo_lock.lock().await;
            run_git(toplevel, ["update-ref", hidden_ref, &commit_sha]).await?;
        }

        debug!(
            repo_root = %repo_root.display(),
            worktree = %worktree.display(),
            hidden_ref,
            commit_sha,
            has_diff = diff_asset.is_some(),
            "checkpointed detached worktree snapshot"
        );

        Ok(GitSnapshot {
            repo_root,
            commit_sha,
            hidden_ref: hidden_ref.to_owned(),
            diff_asset,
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
        let lock_key = resolve_lock_key(&lease.repo_root).await;
        let repo_lock = self.repo_lock(&lock_key).await;
        let _guard = repo_lock.lock().await;
        Self::force_remove_worktree_locked(Some(&lock_key), &lease.worktree_path, true).await;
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
            let lock_key = resolve_lock_key(&lease.repo_root).await;
            let repo_lock = self.repo_lock(&lock_key).await;
            let _guard = repo_lock.lock().await;

            Self::force_remove_worktree_locked(Some(&lock_key), &lease.worktree_path, true).await;
            delete_lease_by_id(&self.pool, &lease.id).await?;
        }

        Ok(())
    }
}

//! Local Git delivery driver (GIT-03, DELIVERY-03, DELIVERY-04): session branches, card
//! worktrees, card merges, deliveries into the user's branch, bringing the target in, branch
//! listing and tidying.
//!
//! Every ref it writes is written with a compare-and-swap `git update-ref --no-deref` (a
//! symbolic ref is refused, never followed into the branch it names); merges are computed in
//! memory (`git merge-tree`, `git commit-tree`), so no checkout of the user's is touched. The
//! one exception is a delivery to a branch a checkout has open: that checkout is advanced with
//! `git merge --ff-only` and nothing else. Commits are made as the repository's own Git
//! identity: the driver never writes Git config and has no identity of its own. Every identity
//! read and every commit of the driver goes through its [`IdentityEnv`], so what it reports is
//! what it commits as. The clean-code check before a merge runs in the daemon.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::delivery::card_branch_prefix_of_session_branch;
use flow_contracts::{
    APP_BRANCH_PREFIX, CardWorktree, ChangeSetCommit, CommitAuthorMode, ContractError,
    ContractResult, DeliverRequest, DeliveryDriver, DeliveryOutcome, DiffSummary,
    GitIdentityReading, GitSnapshot, MergeCardRequest, MergeOutcome, SessionBranch, SessionId,
    TakeBackOutcome, TakeBackPreview, TakeBackRequest, UndeliveredBranch, WorktreeDriver,
    session_branch_name,
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    sync::{Mutex, OwnedMutexGuard},
};

use crate::identity::{IdentityEnv, read_global_identity_in, read_identity_in};
use crate::worktree::{ISOLATED_GIT_ENV_KEYS, SharedRepoLocks, validate_branch_ref};

/// The longest any one git process may run; past it the process is killed.
const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// The longest the `git merge --ff-only` that advances the user's open checkout may run: it
/// writes the user's files, which in a large repository takes long.
const CHECKOUT_FF_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// How long a git process that ran too long gets to end after SIGTERM before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// [`DeliveryDriver`] over the local `git` CLI. Shares its per-repository locks with
/// [`crate::GitWorktreeDriver`] so ref writes of both never interleave.
#[derive(Clone)]
pub struct GitDeliveryDriver {
    repo_locks: SharedRepoLocks,
    identity_env: IdentityEnv,
    hook_env: Option<Vec<String>>,
}

impl GitDeliveryDriver {
    /// A driver that reads and commits with the daemon's own Git configuration.
    #[must_use]
    pub fn new(repo_locks: SharedRepoLocks) -> Self {
        Self {
            repo_locks,
            identity_env: IdentityEnv::Process,
            hook_env: None,
        }
    }

    /// The same driver reading and committing with the configuration `env` names.
    #[must_use]
    pub fn with_identity_env(mut self, env: IdentityEnv) -> Self {
        self.identity_env = env;
        self
    }

    /// For commits of this driver that run the repository's hooks, starts `git` from a cleared
    /// environment and inherits only these variable names from the process (before this driver's
    /// own Git and identity settings). Git calls that run no hook are unchanged.
    #[must_use]
    pub fn with_hook_env(mut self, inherit_only: Vec<String>) -> Self {
        self.hook_env = Some(inherit_only);
        self
    }

    /// Fails with the missing-identity error when Git has no identity (author and committer)
    /// to commit with in `repo`, read exactly as this driver's commits are made.
    ///
    /// # Errors
    /// The missing-identity error; when Git cannot be read.
    pub async fn require_identity(&self, repo: &Path) -> ContractResult<()> {
        match read_identity_in(repo, &self.identity_env).await? {
            Some(_) => Ok(()),
            None => Err(missing_identity_error(repo)),
        }
    }

    /// Commits `tree` with `parents` (in order) and `message` verbatim, as the identity this
    /// driver reads, and returns the commit. Moves no ref and takes no lock.
    ///
    /// # Errors
    /// The missing-identity error when Git has no identity there; when git fails.
    pub async fn commit_tree(
        &self,
        repo: &Path,
        tree: &str,
        parents: &[&str],
        message: &str,
    ) -> ContractResult<String> {
        commit_tree(repo, &self.identity_env, tree, parents, message).await
    }

    /// Puts `files` (safe relative paths, never into `.git`) on the branch checked out in the
    /// card worktree `worktree` of `repo`: writes each there (a link on the way is refused,
    /// never written through) and commits only those paths (`--only`, whatever else the
    /// checkout holds) with `message`, as the identity this driver reads, under the
    /// repository's lock; hooks run. `None` when the branch held them already.
    ///
    /// # Errors
    /// An unsafe path or a link on the way, a refused commit, or Git failing.
    pub async fn commit_files_in_worktree(
        &self,
        repo: &Path,
        worktree: &Path,
        files: &BTreeMap<String, Vec<u8>>,
        message: &str,
    ) -> ContractResult<Option<String>> {
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;
        let mut paths = Vec::new();
        for (path, bytes) in files {
            let (path, mut at) = (path.trim(), worktree.to_path_buf());
            let into_git = (Path::new(path).components())
                .any(|part| part.as_os_str().eq_ignore_ascii_case(".git"));
            if !flow_contracts::is_safe_relative_path(path) || into_git {
                let msg = format!("'{path}' is not a file inside the worktree");
                return Err(ContractError::InvalidInput(msg));
            }
            for part in Path::new(path).components() {
                at.push(part);
                let meta = tokio::fs::symlink_metadata(&at).await;
                if meta.is_ok_and(|m| m.file_type().is_symlink()) {
                    let msg = format!("'{path}' goes through a link in the worktree");
                    return Err(ContractError::InvalidInput(msg));
                }
            }
            if let Some(parent) = at.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&at, bytes).await?;
            paths.push(path);
        }
        let literal = |args: &[&str]| -> Vec<String> {
            let lead = ["-c", "user.useConfigOnly=true", "--literal-pathspecs"];
            let all = [&lead[..], args, &["--"], &paths].concat();
            all.into_iter().map(str::to_owned).collect()
        };
        git(worktree, literal(&["add"])).await?;
        let same = git_raw(worktree, literal(&["diff", "--cached", "--quiet", "HEAD"])).await?;
        if same.code == Some(0) {
            return Ok(None);
        }
        let message = format!("--message={message}");
        let commit = literal(&["commit", "-q", "--only", &message]);
        let out = git_with_hooks(
            worktree,
            commit,
            &self.identity_env.vars(),
            self.hook_env.as_deref(),
        )
        .await?;
        if out.code != Some(0) {
            return Err(missing_identity(repo, &out.stderr).unwrap_or_else(|| {
                ContractError::Git(format!(
                    "git commit in '{}' failed: {}",
                    worktree.display(),
                    out.stderr
                ))
            }));
        }
        Ok(Some(git(worktree, ["rev-parse", "HEAD"]).await?))
    }

    async fn repo_lock(&self, repo: &Path) -> ContractResult<Arc<Mutex<()>>> {
        let common_dir = common_dir(repo).await?;
        let mut locks = self.repo_locks.lock().await;
        Ok(Arc::clone(locks.entry(common_dir).or_default()))
    }

    /// Takes the repository's lock (the one every ref write of the app's drivers takes) for
    /// work done outside this driver, such as checking a merge or moving a card's branch. Never
    /// call a method of this driver while holding it: they take it themselves.
    ///
    /// # Errors
    /// When `repo` is not in a Git repository.
    pub async fn lock_repo(&self, repo: &Path) -> ContractResult<OwnedMutexGuard<()>> {
        Ok(self.repo_lock(repo).await?.lock_owned().await)
    }

    /// Whether a node's checkpoint `commit` holds changes its agent left uncommitted: its tree
    /// differs from its parent's (the agent's own last commit). Reads only.
    ///
    /// # Errors
    /// When Git cannot read the commit or its parent.
    pub async fn left_uncommitted(&self, repo: &Path, commit: &str) -> ContractResult<bool> {
        let tree = git(repo, ["rev-parse", &format!("{commit}^{{tree}}")]).await?;
        Ok(git(repo, ["rev-parse", &format!("{commit}^^{{tree}}")]).await? != tree)
    }

    /// Whether a delivery that moved a target branch from `previous` to `delivered` brought
    /// the work of the app branch `card_branch` (the card `code`): its head became an ancestor
    /// of `delivered` (a `--no-ff` card merge), a squash of it (its `Prometheon-Card` trailer)
    /// is in `previous..delivered`, or so is its merge (`Merge <code>:`, two parents). The last
    /// two are read from the history, so a card whose branch a tidy-up deleted is still found.
    /// Reads only.
    ///
    /// # Errors
    /// When `card_branch` is not an app branch or Git cannot read the history.
    pub async fn brought_card(
        &self,
        repo: &Path,
        (card_branch, code): (&str, &str),
        previous: &str,
        delivered: &str,
    ) -> ContractResult<bool> {
        if let Some(head) = ref_head(repo, &app_branch_ref(card_branch)?).await?
            && is_ancestor(repo, &head, delivered).await?
        {
            return Ok(!is_ancestor(repo, &head, previous).await?);
        }
        let format = format!(
            "--format=%P%x1d%s%x1d%(trailers:key={CARD_TRAILER},valueonly,separator=%x1f)%x1e"
        );
        let range = format!("{previous}..{delivered}");
        let log = git(repo, ["log", format.as_str(), range.as_str(), "--"]).await?;
        let merge = format!("Merge {code}:");
        Ok(log.split('\x1e').any(|commit| {
            let mut fields = commit.trim().splitn(3, '\x1d');
            let (parents, subject) = (fields.next().unwrap_or_default(), fields.next());
            let trailers = fields.next().unwrap_or_default();
            let squashed = trailers.split('\x1f').any(|c| c.trim() == card_branch);
            let merged = !code.is_empty()
                && parents.split_whitespace().nth(1).is_some()
                && subject.is_some_and(|s| s.starts_with(&merge));
            squashed || merged
        }))
    }

    /// Whether a delivery that moved a target branch from `previous` to `delivered` brought
    /// `commit` (the head a change set put on the session branch): `delivered` holds it and
    /// `previous` did not. Each must be a full commit id. Reads only, as [`read_only_git`].
    ///
    /// # Errors
    /// An id that is not a full commit id, or Git failing.
    pub async fn brought_commit(
        &self,
        repo: &Path,
        commit: &str,
        previous: &str,
        delivered: &str,
    ) -> ContractResult<bool> {
        require_commit_ids(repo, &[commit, previous, delivered]).await?;
        Ok(holds(repo, delivered, commit).await? && !holds(repo, previous, commit).await?)
    }

    /// The head of each app branch whose name starts with `card_prefix` (a session's
    /// `prometheon/card-<8hex>-`) and of each of `branches` that exists, by short name, from
    /// one `git for-each-ref`. Reads only.
    ///
    /// # Errors
    /// When `card_prefix` is not an app branch prefix, a name is not a branch, or Git cannot
    /// read.
    pub async fn branch_heads(
        &self,
        repo: &Path,
        card_prefix: &str,
        branches: &[&str],
    ) -> ContractResult<BTreeMap<String, String>> {
        let full = app_branch_ref(&format!("{card_prefix}x"))?;
        let mut patterns = vec![format!("{}*", full.trim_end_matches('x'))];
        for branch in branches {
            patterns.push(validate_branch_ref(branch)?);
        }
        let args = ["for-each-ref", "--format=%(refname) %(objectname)"].map(str::to_owned);
        let listing = git(repo, args.into_iter().chain(patterns)).await?;
        Ok((listing.lines())
            .filter_map(|line| line.split_once(' '))
            .map(|(name, head)| (short_name(name).to_owned(), head.to_owned()))
            .collect())
    }

    /// The commit the branch `branch` points at, or `None` when it does not exist. Reads only.
    ///
    /// # Errors
    /// When `branch` is not a valid branch name or Git cannot read.
    pub async fn branch_head(&self, repo: &Path, branch: &str) -> ContractResult<Option<String>> {
        ref_head(repo, &validate_branch_ref(branch)?).await
    }

    /// How many commits reachable from `card_head` (the head of the app branch `card_branch`)
    /// none of `base_heads` reaches. A card squashed into the first base counts only the
    /// commits after the head that squash recorded. Reads only.
    ///
    /// # Errors
    /// When Git cannot read.
    pub async fn commits_not_in(
        &self,
        repo: &Path,
        (card_branch, card_head): (&str, &str),
        base_heads: &[String],
    ) -> ContractResult<u32> {
        let mut not = base_heads.to_vec();
        if let Some(first) = base_heads.first()
            && let Some(squashed) = squashed_card_head(repo, first, card_branch.trim()).await?
        {
            not.push(squashed);
        }
        let args = ["rev-list", "--count", card_head, "--not"].into_iter();
        let count = git(repo, args.chain(not.iter().map(String::as_str))).await?;
        (count.trim().parse::<u32>()).map_err(|e| ContractError::Git(e.to_string()))
    }

    /// The commits after `base` up to `head` (`base..head`), newest first, at most `max` of
    /// them, and how many there are in all. A subject and an author's name are text as Git has
    /// them (one line, cut at [`COMMIT_TEXT_COLUMNS`] columns): the caller masks and cuts them.
    /// Both must be full commit ids. Reads only, as [`read_only_git`].
    ///
    /// # Errors
    /// An id that is not a full commit id; Git failing, taking too long or printing more than
    /// [`COMMIT_READ_BYTES`] for a commit.
    pub async fn commits_between(
        &self,
        repo: &Path,
        base: &str,
        head: &str,
        max: usize,
    ) -> ContractResult<(Vec<ChangeSetCommit>, u32)> {
        require_commit_ids(repo, &[base, head]).await?;
        let range = format!("{base}..{head}");
        let count = ["rev-list", "--count", "--end-of-options", &range, "--"];
        let count = String::from_utf8_lossy(&read_only_git(repo, &count, 64).await?).into_owned();
        let count = (count.trim().parse::<u32>()).map_err(|e| ContractError::Git(e.to_string()))?;
        let shown = max.min(usize::try_from(count).unwrap_or(usize::MAX));
        if shown == 0 {
            return Ok((Vec::new(), count));
        }
        let text = format!("%<({COMMIT_TEXT_COLUMNS},trunc)");
        let format = format!("--format=%H%x00%ct%x00{text}%an%x00{text}%s");
        let limit = format!("--max-count={shown}");
        let log = [
            "log",
            "--no-color",
            "--no-use-mailmap",
            "--encoding=UTF-8",
            "-z",
            &limit,
            &format,
            "--end-of-options",
            &range,
            "--",
        ];
        let log = read_only_git(repo, &log, shown.saturating_mul(COMMIT_READ_BYTES)).await?;
        let log = String::from_utf8_lossy(&log);
        let malformed = || ContractError::Git("git log answered in an unexpected form".to_owned());
        let fields: Vec<&str> = log.strip_suffix('\0').unwrap_or(&log).split('\0').collect();
        // Every field is a field: Git keeps no NUL in a message or a name, and `%s` is one line.
        let commits = fields.chunks(4).map(|commit| match commit {
            [sha, time, author, subject] if is_full_hex(sha) => Ok(ChangeSetCommit {
                sha: (*sha).to_owned(),
                // `%<(n,trunc)` pads with spaces; neither field ends with one of its own.
                subject: subject.trim_end_matches(' ').to_owned(),
                author: author.trim_end_matches(' ').to_owned(),
                committed_at_utc_ms: time
                    .parse::<i64>()
                    .map_err(|_| malformed())?
                    .saturating_mul(1000),
            }),
            _ => Err(malformed()),
        });
        Ok((commits.collect::<ContractResult<Vec<_>>>()?, count))
    }

    /// The head of the app branch `card_branch` and how many of its commits none of the
    /// branches `bases` (those that exist) holds ([`Self::commits_not_in`]), or `None` when
    /// the card branch does not exist. Reads only.
    ///
    /// # Errors
    /// When a name is not a branch (the card's: not an app branch) or Git cannot read.
    pub async fn card_commits(
        &self,
        repo: &Path,
        card_branch: &str,
        bases: &[&str],
    ) -> ContractResult<Option<(String, u32)>> {
        let Some(card_head) = ref_head(repo, &app_branch_ref(card_branch)?).await? else {
            return Ok(None);
        };
        let mut heads = Vec::new();
        for base in bases {
            heads.extend(self.branch_head(repo, base).await?);
        }
        let count = (self.commits_not_in(repo, (card_branch, &card_head), &heads)).await?;
        Ok(Some((card_head, count)))
    }

    /// Deletes the app branch `branch` when it still points at `expected_head`, with a
    /// compare-and-swap on that head (never through a symbolic ref, never while a checkout has
    /// it open).
    ///
    /// # Errors
    /// When `branch` is not an app branch, is symbolic or open, or Git fails.
    pub async fn delete_card_branch(
        &self,
        repo: &Path,
        branch: &str,
        expected_head: &str,
    ) -> ContractResult<CardBranchDeletion> {
        let full = app_branch_ref(branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;
        refuse_symbolic(repo, &full).await?;
        let Some(head) = ref_head(repo, &full).await? else {
            return Ok(CardBranchDeletion::Gone);
        };
        if head != expected_head.trim() {
            return Ok(CardBranchDeletion::Moved);
        }
        let open = worktree_branches(repo).await?;
        if let Some(why) = busy(repo, &full, &open).await? {
            return Err(ContractError::InvalidInput(why));
        }
        let delete = [
            "update-ref",
            "--no-deref",
            "-d",
            full.as_str(),
            head.as_str(),
        ];
        let out = git_raw(repo, delete).await?;
        match out.code {
            Some(0) => Ok(CardBranchDeletion::Deleted),
            _ if ref_head(repo, &full).await?.as_deref() != Some(head.as_str()) => {
                Ok(CardBranchDeletion::Moved)
            }
            _ => Err(ContractError::Git(out.stderr)),
        }
    }

    /// Forgets the worktree Git still lists at `dest`, a folder that is gone, when it had the
    /// app branch `branch` open: `git worktree remove` of that one entry, never a prune of the
    /// others. `false` when Git lists no such worktree.
    ///
    /// # Errors
    /// When `branch` is not an app branch or Git fails.
    pub async fn forget_missing_worktree(
        &self,
        repo: &Path,
        dest: &Path,
        branch: &str,
    ) -> ContractResult<bool> {
        let full = app_branch_ref(branch)?;
        let parent = dest.parent().map(tokio::fs::canonicalize);
        let dest = match (parent, dest.file_name()) {
            (Some(parent), Some(name)) => match parent.await {
                Ok(parent) => parent.join(name),
                Err(_) => dest.to_path_buf(),
            },
            (Some(_) | None, Some(_) | None) => dest.to_path_buf(),
        };
        if tokio::fs::try_exists(&dest).await? {
            return Ok(false);
        }
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;
        let Some(listed) = checked_out_at(repo, &full).await? else {
            return Ok(false);
        };
        if Path::new(&listed) != dest {
            return Ok(false);
        }
        let remove = [
            OsStr::new("worktree"),
            OsStr::new("remove"),
            OsStr::new("--"),
        ];
        git(repo, remove.into_iter().chain([dest.as_os_str()])).await?;
        Ok(true)
    }
}

/// What [`GitDeliveryDriver::delete_card_branch`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardBranchDeletion {
    Deleted,
    /// The branch was already gone.
    Gone,
    /// The branch no longer points at the expected head: it was left as it is.
    Moved,
}

/// `refs/heads/<branch>` of a branch the app owns, or an error for any other name.
fn app_branch_ref(branch: &str) -> ContractResult<String> {
    if !branch.trim().starts_with(APP_BRANCH_PREFIX) {
        return Err(ContractError::InvalidInput(format!(
            "'{branch}' is not a branch of the app ({APP_BRANCH_PREFIX}*)"
        )));
    }
    validate_branch_ref(branch)
}

fn short_name(full_ref: &str) -> &str {
    full_ref.strip_prefix("refs/heads/").unwrap_or(full_ref)
}

/// How one git process ended: its exit code and its trimmed output.
pub struct GitOut {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Runs one git process, bounded by [`GIT_TIMEOUT`], and returns how it ended; a non-zero exit
/// is an answer for the caller to read.
pub(crate) async fn git_raw<I, S>(cwd: &Path, args: I) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_raw_below(cwd, args, None).await
}

/// [`git_raw`]; with `ceiling`, Git never looks above that folder for a repository, so a
/// checkout that lost its `.git` is never taken for the one around it. The one way the app's
/// delivery work runs Git: stdin closed, no terminal prompt, none of the `GIT_*` variables that
/// would point it at another repository, bounded in time.
///
/// # Errors
/// When git cannot be started or takes too long; a non-zero exit is an answer, not an error.
pub async fn git_raw_below<I, S>(
    cwd: &Path,
    args: I,
    ceiling: Option<&Path>,
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_run(cwd, args, ceiling, &[], GIT_TIMEOUT).await
}

/// [`git_raw`] with environment changes for the git process: `Some` sets a variable, `None`
/// removes it.
pub(crate) async fn git_raw_env<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_run(cwd, args, None, envs, GIT_TIMEOUT).await
}

/// The one git runner behind [`git_raw_below`] and [`git_raw_env`], bounded by `timeout`.
async fn git_run<I, S>(
    cwd: &Path,
    args: I,
    ceiling: Option<&Path>,
    envs: &[(&str, Option<&OsStr>)],
    timeout: Duration,
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Ok(
        git_exec(cwd, args, ceiling, envs, timeout, Hooks::Off, None)
            .await?
            .trimmed(),
    )
}

/// How a git process ended, with its stdout exactly as written.
pub(crate) struct GitBytes {
    pub(crate) code: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: String,
}

impl GitBytes {
    fn trimmed(self) -> GitOut {
        GitOut {
            code: self.code,
            stdout: String::from_utf8_lossy(&self.stdout).trim().to_owned(),
            stderr: self.stderr,
        }
    }
}

/// [`git_raw_env`] with stdout untouched (not trimmed, not decoded).
pub(crate) async fn git_bytes<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
) -> ContractResult<GitBytes>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_exec(cwd, args, None, envs, GIT_TIMEOUT, Hooks::Off, None).await
}

/// [`git_bytes`] that reads at most `max` bytes of stdout: past that git is stopped and the
/// answer is `None`, so a huge output is never held in memory.
pub(crate) async fn git_bytes_capped<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
    max: usize,
) -> ContractResult<Option<GitBytes>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    match git_exec(cwd, args, None, envs, GIT_TIMEOUT, Hooks::Off, Some(max)).await {
        Err(ContractError::Io(err)) if err.kind() == std::io::ErrorKind::FileTooLarge => Ok(None),
        other => other.map(Some),
    }
}

/// The bytes of the file at `path` (a safe relative path) on branch `name` of `repo`, untouched,
/// when it is a file of at most `max_bytes`; `None` for a folder, a missing or larger file, or
/// Git failing. The object name always starts with `refs/heads/`, never an option.
pub async fn read_branch_file(
    repo: &Path,
    name: &str,
    path: &str,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    if !flow_contracts::is_safe_relative_path(path) {
        return None;
    }
    let object = format!("refs/heads/{name}:{}", path.trim());
    let ran = |out: GitBytes| (out.code == Some(0)).then_some(out.stdout);
    let size = ran(git_bytes(repo, ["cat-file", "-s", object.as_str()], &[])
        .await
        .ok()?)?;
    let size: u64 = String::from_utf8_lossy(&size).trim().parse().ok()?;
    if size > max_bytes {
        return None;
    }
    ran(git_bytes(repo, ["cat-file", "blob", object.as_str()], &[])
        .await
        .ok()?)
}

/// The paths a unit changed on its branch `name` of `repo` since `base`, the commit it started
/// from (`git diff --name-only -z`: paths as they are, never quoted; a rename lists both paths).
///
/// # Errors
/// A base that is not a commit name, or Git failing.
pub async fn branch_changed_paths(
    repo: &Path,
    base: &str,
    name: &str,
) -> ContractResult<std::collections::BTreeSet<String>> {
    if base.starts_with('-') {
        return Err(ContractError::InvalidInput(format!(
            "'{base}' is not a commit"
        )));
    }
    let head = format!("refs/heads/{name}");
    let args = [
        "diff",
        "--no-renames",
        "--name-only",
        "-z",
        base,
        head.as_str(),
        "--",
    ];
    Ok(git_paths(repo, &args).await?.into_iter().collect())
}

/// Whether a git process runs repository hooks (its own process group, plus an optional list of
/// the only variable names to inherit from the process).
#[derive(Clone, Copy)]
enum Hooks<'a> {
    Off,
    On(Option<&'a [String]>),
}

/// [`git_raw_env`] for a git that runs the user's hooks: on Unix it gets a process group of its
/// own, and the whole group is ended when it runs too long or the call is dropped. With
/// `inherit_only`, starts from a cleared environment and inherits only those variable names.
pub(crate) async fn git_with_hooks<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
    inherit_only: Option<&[String]>,
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Ok(git_exec(
        cwd,
        args,
        None,
        envs,
        GIT_TIMEOUT,
        Hooks::On(inherit_only),
        None,
    )
    .await?
    .trimmed())
}

/// Kills a process group when dropped, unless disarmed once its leader ended normally.
#[cfg(unix)]
struct GroupGuard(Option<rustix::process::Pid>);

#[cfg(unix)]
impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

async fn git_exec<I, S>(
    cwd: &Path,
    args: I,
    ceiling: Option<&Path>,
    envs: &[(&str, Option<&OsStr>)],
    timeout: Duration,
    hooks: Hooks<'_>,
    stdout_cap: Option<usize>,
) -> ContractResult<GitBytes>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let own_group = matches!(hooks, Hooks::On(_));
    let mut cmd = Command::new("git");
    if let Hooks::On(Some(names)) = hooks {
        cmd.env_clear();
        for name in names {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
    }
    if let Some(ceiling) = ceiling {
        cmd.env("GIT_CEILING_DIRECTORIES", ceiling);
    }
    #[cfg(unix)]
    if own_group {
        cmd.process_group(0);
    }
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    for (key, value) in envs {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            ContractError::Git(format!("failed to spawn git in '{}': {err}", cwd.display()))
        })?;
    #[cfg(unix)]
    let mut group = GroupGuard(
        child
            .id()
            .filter(|_| own_group)
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw),
    );
    #[cfg(not(unix))]
    let _ = own_group;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let finished = async {
        tokio::try_join!(
            child.wait(),
            read_pipe(stdout, stdout_cap),
            read_pipe(stderr, None)
        )
    };
    let Ok(finished) = tokio::time::timeout(timeout, finished).await else {
        #[cfg(unix)]
        if let Some(pid) = group.0 {
            // The hooks too: SIGTERM to the group; the guard kills what is left.
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::TERM);
        }
        stop(&mut child).await;
        return Err(ContractError::Git(format!(
            "git in '{}' took longer than {} s and was stopped{}",
            cwd.display(),
            timeout.as_secs(),
            leftover_index_lock(cwd).await
        )));
    };
    let (status, stdout, stderr) = finished?;
    #[cfg(unix)]
    {
        group.0 = None;
    }
    Ok(GitBytes {
        code: status.code(),
        stdout,
        stderr: String::from_utf8_lossy(&stderr).trim().to_owned(),
    })
}

/// All of `pipe`, or with `cap` at most `cap + 1` bytes and a `FileTooLarge` error when there
/// were more than `cap` (the error ends the wait, and the dropped child is killed).
async fn read_pipe<R: tokio::io::AsyncRead + Unpin>(
    pipe: Option<R>,
    cap: Option<usize>,
) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    if let Some(pipe) = pipe {
        let limit = cap.map_or(u64::MAX, |c| {
            u64::try_from(c).unwrap_or(u64::MAX).saturating_add(1)
        });
        pipe.take(limit).read_to_end(&mut buf).await?;
    }
    if cap.is_some_and(|c| buf.len() > c) {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    Ok(buf)
}

/// Stops a git process that ran too long: SIGTERM first, so git removes its lock files, then a
/// kill when it has not ended after [`STOP_GRACE`].
async fn stop(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        if tokio::time::timeout(STOP_GRACE, child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.kill().await;
}

/// Names the index lock a stopped git left behind in `cwd`'s checkout, if there is one.
async fn leftover_index_lock(cwd: &Path) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "index.lock",
        ])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    let Ok(Ok(out)) = tokio::time::timeout(STOP_GRACE, cmd.output()).await else {
        return String::new();
    };
    let lock = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    if out.status.success() && tokio::fs::try_exists(&lock).await.unwrap_or(false) {
        format!(
            "; it left '{}' behind, which must be removed before Git can work there",
            lock.display()
        )
    } else {
        String::new()
    }
}

/// Runs git and returns its trimmed stdout, or an error when it exits non-zero.
pub(crate) async fn git<I, S>(cwd: &Path, args: I) -> ContractResult<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = git_raw(cwd, args).await?;
    if out.code == Some(0) {
        return Ok(out.stdout);
    }
    Err(ContractError::Git(format!(
        "git in '{}' failed (status {:?}): {}",
        cwd.display(),
        out.code,
        out.stderr
    )))
}

/// The canonical common Git directory of a checkout: one key per repository for the locks.
pub(crate) async fn common_dir(dir: &Path) -> ContractResult<PathBuf> {
    let raw = git(
        dir,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    Ok(tokio::fs::canonicalize(raw).await?)
}

/// Refuses unless `path` (canonical) is a checkout of `repo`, at its own top level, with
/// `branch` (its short name) open (Git never looks above it for a repository).
///
/// # Errors
/// When it is not, or Git cannot tell.
pub async fn ensure_card_checkout(repo: &Path, path: &Path, branch: &str) -> ContractResult<()> {
    let open = match tokio::fs::canonicalize(path).await {
        Ok(wt) if tokio::fs::try_exists(wt.join(".git")).await? => {
            let ceiling = wt.parent();
            let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
            let theirs = git_raw_below(&wt, common, ceiling).await?;
            let head = git_raw_below(&wt, ["symbolic-ref", "--short", "HEAD"], ceiling).await?;
            let top = git_raw_below(&wt, ["rev-parse", "--show-toplevel"], ceiling).await?;
            let real = |out: GitOut| async move {
                match out.code {
                    Some(0) => tokio::fs::canonicalize(out.stdout).await.ok(),
                    _ => None,
                }
            };
            let same_repo = real(theirs).await == Some(common_dir(repo).await?);
            let own_top = real(top).await.as_deref() == Some(wt.as_path());
            same_repo && own_top && head.code == Some(0) && head.stdout == branch
        }
        Ok(_) | Err(_) => false,
    };
    if open {
        return Ok(());
    }
    Err(ContractError::InvalidInput(format!(
        "'{}' is not the checkout of card branch '{branch}' in this repository",
        path.display()
    )))
}

/// Refuses `full_ref` when it is a symbolic ref (even a dangling one): a write through it would
/// move, or create, the branch it names.
async fn refuse_symbolic(repo: &Path, full_ref: &str) -> ContractResult<()> {
    let out = git_raw(repo, ["symbolic-ref", "-q", full_ref]).await?;
    if out.code == Some(0) {
        return Err(ContractError::InvalidInput(format!(
            "'{}' is a symbolic ref (to '{}'); the app never writes through it",
            short_name(full_ref),
            out.stdout
        )));
    }
    Ok(())
}

/// Where `full_ref` is checked out, in any worktree of the repository (the user's own
/// included), or `None`.
async fn checked_out_at(repo: &Path, full_ref: &str) -> ContractResult<Option<String>> {
    let listed = git(repo, ["worktree", "list", "--porcelain"]).await?;
    Ok(listed
        .split("\n\n")
        .filter(|block| {
            block
                .lines()
                .any(|l| l.strip_prefix("branch ") == Some(full_ref))
        })
        .find_map(|block| {
            block
                .lines()
                .find_map(|l| l.strip_prefix("worktree "))
                .map(str::to_owned)
        }))
}

/// Refuses a branch the app is about to move when it is symbolic or open in any checkout.
async fn refuse_symbolic_or_checked_out(repo: &Path, full_ref: &str) -> ContractResult<()> {
    refuse_symbolic(repo, full_ref).await?;
    if let Some(at) = checked_out_at(repo, full_ref).await? {
        return Err(ContractError::InvalidInput(format!(
            "'{}' is checked out at {at}; close that checkout or switch it to another branch",
            short_name(full_ref)
        )));
    }
    Ok(())
}

/// The commit a full ref points at, or `None` when the ref does not exist.
async fn ref_head(repo: &Path, full_ref: &str) -> ContractResult<Option<String>> {
    let spec = format!("{full_ref}^{{commit}}");
    let out = git_raw(repo, ["rev-parse", "--verify", "--quiet", spec.as_str()]).await?;
    Ok((out.code == Some(0) && !out.stdout.is_empty()).then_some(out.stdout))
}

pub(crate) async fn require_head(repo: &Path, full_ref: &str) -> ContractResult<String> {
    ref_head(repo, full_ref).await?.ok_or_else(|| {
        ContractError::InvalidInput(format!("branch '{}' does not exist", short_name(full_ref)))
    })
}

/// `commit` when it is the full lowercase id of a commit in `repo` (`<id>^{commit}` is itself),
/// else a sentence: never a branch, a symbolic ref, a short id, a tag or an option.
async fn commit_in(repo: &Path, commit: &str) -> ContractResult<String> {
    let full_id = matches!(commit.len(), 40 | 64)
        && commit
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !full_id {
        return Err(ContractError::InvalidInput(
            "a session inside starts at the full id of a commit, not at a branch or a name"
                .to_owned(),
        ));
    }
    let spec = format!("{commit}^{{commit}}");
    let args = ["rev-parse", "--verify", "--quiet", spec.as_str()];
    let found = git_bytes_capped(repo, args, &[], 128).await?;
    match found {
        Some(out)
            if out.code == Some(0) && String::from_utf8_lossy(&out.stdout).trim() == commit =>
        {
            Ok(commit.to_owned())
        }
        Some(_) | None => Err(ContractError::InvalidInput(format!(
            "commit {commit} is not in this repository"
        ))),
    }
}

async fn is_ancestor(repo: &Path, ancestor: &str, of: &str) -> ContractResult<bool> {
    let out = git_raw(repo, ["merge-base", "--is-ancestor", ancestor, of]).await?;
    Ok(out.code == Some(0))
}

/// The columns of a commit's subject or author's name [`GitDeliveryDriver::commits_between`]
/// reads: far more than a record keeps, so a secret near the start is masked whole before it is
/// cut.
const COMMIT_TEXT_COLUMNS: usize = 1_000;

/// The most bytes [`GitDeliveryDriver::commits_between`] reads for one commit.
const COMMIT_READ_BYTES: usize = 16 * 1024;

fn is_full_hex(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A git that only reads objects of `repo`, the way [`crate::diff`] runs its gits:
/// `core.fsmonitor` off, no config from the daemon's environment, no replaced objects, no
/// signature checked, no remote reachable (a missing object is never fetched), at most `cap`
/// bytes of output. A non-zero exit is an answer for the caller to read.
async fn read_only_raw(repo: &Path, args: &[&str], cap: usize) -> ContractResult<GitBytes> {
    let all = [&SAFE_GIT_LEAD[..], args].concat();
    let what = args.first().copied().unwrap_or_default();
    (git_bytes_capped(repo, &all, &safe_git_env(), cap).await?)
        .ok_or_else(|| ContractError::Git(format!("git {what} printed more than {cap} bytes")))
}

/// The options and the environment of [`read_only_raw`], also for the one ref write
/// (`git branch -D`) of [`DeliveryDriver::delete_app_branches`].
const SAFE_GIT_LEAD: [&str; 4] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "log.showSignature=false",
];

fn safe_git_env() -> [(&'static str, Option<&'static OsStr>); 5] {
    [
        ("GIT_CONFIG_PARAMETERS", None),
        ("GIT_CONFIG_COUNT", None),
        ("GIT_NO_LAZY_FETCH", Some(OsStr::new("1"))),
        ("GIT_NO_REPLACE_OBJECTS", Some(OsStr::new("1"))),
        ("GIT_ALLOW_PROTOCOL", Some(OsStr::new("none"))),
    ]
}

/// [`read_only_raw`] that answers its output when git exits 0, an error otherwise.
async fn read_only_git(repo: &Path, args: &[&str], cap: usize) -> ContractResult<Vec<u8>> {
    let out = read_only_raw(repo, args, cap).await?;
    if out.code == Some(0) {
        return Ok(out.stdout);
    }
    let what = args.first().copied().unwrap_or_default();
    Err(ContractError::Git(format!(
        "git {what} in '{}' failed (status {:?}): {}",
        repo.display(),
        out.code,
        out.stderr
    )))
}

/// Refuses unless each of `ids` is a full hexadecimal id (40 or 64 characters) of a commit of
/// `repo`: a malformed one before Git starts, a tree, blob or tag id like a malformed one.
async fn require_commit_ids(repo: &Path, ids: &[&str]) -> ContractResult<()> {
    let refused =
        || ContractError::InvalidInput("That commit id is not a full commit id.".to_owned());
    if !ids.iter().all(|id| is_full_hex(id)) {
        return Err(refused());
    }
    let peeled: Vec<String> = ids.iter().map(|id| format!("{id}^{{commit}}")).collect();
    // `--revs-only`: a name that is not a commit is left out, never looked up as a file.
    let args = [
        &["rev-parse", "--revs-only"][..],
        &peeled.iter().map(String::as_str).collect::<Vec<_>>(),
    ]
    .concat();
    let out = read_only_raw(repo, &args, 1024).await?;
    let found = String::from_utf8_lossy(&out.stdout).into_owned();
    let lines: Vec<&str> = found.lines().collect();
    let same = lines.len() == ids.len()
        && lines
            .iter()
            .zip(ids)
            .all(|(line, id)| line.eq_ignore_ascii_case(id));
    if out.code == Some(0) && same {
        return Ok(());
    }
    Err(refused())
}

/// Whether `tip` holds `commit` (it is `tip` or one of its ancestors), read as
/// [`read_only_raw`]; Git failing is an error, never a no.
async fn holds(repo: &Path, tip: &str, commit: &str) -> ContractResult<bool> {
    let args = ["merge-base", "--is-ancestor", commit, tip];
    let out = read_only_raw(repo, &args, 1024).await?;
    match out.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        code => Err(ContractError::Git(format!(
            "git merge-base in '{}' failed (status {code:?}): {}",
            repo.display(),
            out.stderr
        ))),
    }
}

/// The NUL-separated paths git printed with `-z`.
pub(crate) fn nul_paths(out: &str) -> impl Iterator<Item = String> + '_ {
    out.split('\0')
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

/// Git's output when it exits 0, as NUL-separated paths.
pub(crate) async fn git_paths(cwd: &Path, args: &[&str]) -> ContractResult<Vec<String>> {
    Ok(nul_paths(&git(cwd, args).await?).collect())
}

/// What merging `theirs` into `ours` in memory gives.
enum Merged {
    Tree(String),
    /// The result is `ours`'s tree: nothing to merge.
    Unchanged,
    /// The files that conflict; nothing was written.
    Conflict(Vec<String>),
}

async fn merge_tree(repo: &Path, ours: &str, theirs: &str) -> ContractResult<Merged> {
    merge_tree_on(repo, None, ours, theirs).await
}

/// [`merge_tree`] with `base` as the merge base instead of the one Git finds.
async fn merge_tree_on(
    repo: &Path,
    base: Option<&str>,
    ours: &str,
    theirs: &str,
) -> ContractResult<Merged> {
    let base = base.map(|base| format!("--merge-base={base}"));
    let mut args = vec!["merge-tree", "--write-tree", "--name-only", "--no-messages"];
    args.extend(base.as_deref());
    args.extend([ours, theirs]);
    let GitOut { code, stdout, .. } = git_raw(repo, args).await?;
    let mut lines = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let tree = lines.next().unwrap_or_default().to_owned();
    match code {
        Some(0) if !tree.is_empty() => {}
        Some(1) => {
            let mut files: Vec<String> = lines.map(str::to_owned).collect();
            files.dedup();
            return Ok(Merged::Conflict(files));
        }
        _ => {
            return Err(ContractError::Git(format!(
                "git merge-tree of '{theirs}' into '{ours}' in '{}' failed",
                repo.display()
            )));
        }
    }
    let ours_tree = format!("{ours}^{{tree}}");
    if git(repo, ["rev-parse", ours_tree.as_str()]).await? == tree {
        return Ok(Merged::Unchanged);
    }
    Ok(Merged::Tree(tree))
}

/// Commits the changes an agent that cannot run Git left in its run worktree `worktree` when it
/// hands its work in, through `driver`'s own checkpoint at `hidden_ref` (the worktree's stored
/// options: submodules clean, copied ignored files never staged; the run's identity). Only a
/// linked worktree under `runs_root` (the workspace's run worktrees) is committed, never the
/// user's checkout: anything else is `None` and nothing is staged.
///
/// # Errors
/// When the checkpoint refuses or Git fails.
pub async fn commit_on_submit(
    driver: &dyn WorktreeDriver,
    runs_root: &Path,
    worktree: &Path,
    hidden_ref: &str,
) -> ContractResult<Option<GitSnapshot>> {
    let dir = tokio::fs::canonicalize(worktree).await;
    let root = tokio::fs::canonicalize(runs_root).await;
    let (Ok(dir), Ok(root)) = (dir, root) else {
        return Ok(None);
    };
    if dir == root || !dir.starts_with(&root) {
        return Ok(None);
    }
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ];
    let out = git_raw(&dir, args).await?;
    let mut dirs = out.stdout.lines();
    let (git_dir, common) = (dirs.next(), dirs.next());
    if out.code != Some(0) || git_dir.is_none() || git_dir == common {
        return Ok(None);
    }
    driver.checkpoint(&dir, hidden_ref).await.map(Some)
}

/// Commits `tree` with `parents` and `message` verbatim as the identity `env` reads (none from
/// the daemon's environment). A repository without an identity is the missing-identity error.
async fn commit_tree(
    repo: &Path,
    env: &IdentityEnv,
    tree: &str,
    parents: &[&str],
    message: &str,
) -> ContractResult<String> {
    // `useConfigOnly` (a flag, never a config write) stops Git from making up an identity
    // from the account and host name when the repository has none.
    let mut args = vec!["-c", "user.useConfigOnly=true", "commit-tree", tree];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    args.extend(["-m", message]);
    let made = git_raw_env(repo, &args, &env.vars()).await?;
    if made.code == Some(0) {
        return Ok(made.stdout);
    }
    Err(missing_identity(repo, &made.stderr).unwrap_or_else(|| {
        ContractError::Git(format!(
            "git commit-tree in '{}' failed: {}",
            repo.display(),
            made.stderr
        ))
    }))
}

/// The parents of a merge commit of `second` onto `first`: `KeepAgentName` keeps `second` as a
/// second parent, `UseGitConfig` squashes.
fn merge_parents<'a>(first: &'a str, second: &'a str, mode: CommitAuthorMode) -> Vec<&'a str> {
    match mode {
        CommitAuthorMode::KeepAgentName => vec![first, second],
        CommitAuthorMode::UseGitConfig => vec![first],
    }
}

/// The missing-identity error when `stderr` of a commit in `repo` says it had none.
pub(crate) fn missing_identity(repo: &Path, stderr: &str) -> Option<ContractError> {
    let missing = [
        "auto-detection is disabled",
        "identity unknown",
        "empty ident",
    ]
    .iter()
    .any(|hint| stderr.contains(hint));
    missing.then(|| missing_identity_error(repo))
}

/// The missing-identity error of `repo`.
fn missing_identity_error(repo: &Path) -> ContractError {
    ContractError::Git(format!(
        "missing Git identity: '{}' has no user.name and user.email to commit with; \
         run git config user.name \"<your name>\" and git config user.email \
         \"<your email>\" there",
        repo.display()
    ))
}

/// The checkout of `repo` (any worktree) that has `full_ref` open, if one does; `Err` with the
/// reason when the branch must not be written now: a worktree is rebasing or bisecting it, or
/// a locked worktree whose folder is gone (a removable disk) has it open.
async fn open_checkout(
    repo: &Path,
    full_ref: &str,
) -> ContractResult<Result<Option<PathBuf>, String>> {
    let common = common_dir(repo).await?;
    let mut git_dirs = vec![common.clone()];
    if let Ok(mut entries) = tokio::fs::read_dir(common.join("worktrees")).await {
        while let Some(entry) = entries.next_entry().await? {
            git_dirs.push(entry.path());
        }
    }
    let branch = short_name(full_ref);
    for dir in git_dirs {
        for (file, names) in [
            ("rebase-merge/head-name", full_ref),
            ("rebase-apply/head-name", full_ref),
            ("BISECT_START", branch),
        ] {
            let text = tokio::fs::read_to_string(dir.join(file))
                .await
                .unwrap_or_default();
            if text.trim() == names {
                return Ok(Err(format!(
                    "branch '{branch}' is being rebased or bisected ('{}'); finish or abort \
                     that first",
                    dir.join(file).display()
                )));
            }
        }
    }

    let listing = git(repo, ["worktree", "list", "--porcelain", "-z"]).await?;
    // Records are separated by an empty field.
    for record in listing.split("\0\0") {
        let fields: Vec<&str> = record.split('\0').collect();
        if !fields
            .iter()
            .any(|f| f.strip_prefix("branch ") == Some(full_ref))
        {
            continue;
        }
        let Some(dir) = fields.iter().find_map(|f| f.strip_prefix("worktree ")) else {
            continue;
        };
        let dir = PathBuf::from(dir);
        if tokio::fs::try_exists(&dir).await? {
            return Ok(Ok(Some(dir)));
        }
        if fields
            .iter()
            .any(|f| *f == "locked" || f.starts_with("locked "))
        {
            return Ok(Err(format!(
                "branch '{branch}' is open in the locked worktree '{}', which cannot be \
                 reached now",
                dir.display()
            )));
        }
        // An unlocked worktree whose folder is gone has no files to keep in step.
    }
    Ok(Ok(None))
}

/// The files in `checkout` (which has `old` open) that advancing it to `new` would overwrite:
/// uncommitted changes, staged or not, to a file the update changes, and untracked or ignored
/// files at a path the update adds or where it needs a folder.
async fn in_the_way(checkout: &Path, old: &str, new: &str) -> ContractResult<Vec<String>> {
    let diff = [
        "--no-optional-locks",
        "diff",
        "--name-only",
        "-z",
        "--no-renames",
    ];
    let changed = git_paths(checkout, &[&diff[..], &[old, new]].concat()).await?;
    let added = git_paths(
        checkout,
        &[&diff[..], &["--diff-filter=A", old, new]].concat(),
    )
    .await?;
    let mut dirty = git_paths(checkout, &[&diff[..], &[old, "--"]].concat()).await?;
    dirty.extend(git_paths(checkout, &[&diff[..], &["--cached", old, "--"]].concat()).await?);
    let mut files = std::collections::BTreeSet::new();
    files.extend(changed.into_iter().filter(|path| dirty.contains(path)));
    // Untracked and ignored files at added paths, asked of Git: a file system that ignores
    // case would otherwise report the old name of a case-only rename.
    files.extend(untracked(checkout, &added).await?);
    // A file where an added path needs a folder (`out.log` for `out.log/f.txt`).
    let folders: std::collections::BTreeSet<String> = added
        .iter()
        .flat_map(|path| {
            path.match_indices('/')
                .map(|(end, _)| path[..end].to_owned())
        })
        .collect();
    let folders: Vec<String> = folders.into_iter().collect();
    files.extend(
        untracked(checkout, &folders)
            .await?
            .into_iter()
            .filter(|path| folders.contains(path)),
    );
    Ok(files.into_iter().collect())
}

/// The untracked and ignored files in `checkout` that `paths` match.
async fn untracked(checkout: &Path, paths: &[String]) -> ContractResult<Vec<String>> {
    let literal = [("GIT_LITERAL_PATHSPECS", Some(OsStr::new("1")))];
    let mut files = Vec::new();
    for chunk in paths.chunks(500) {
        let args = [
            &["ls-files", "-z", "--others", "--directory", "--"][..],
            &chunk.iter().map(String::as_str).collect::<Vec<_>>(),
        ]
        .concat();
        let out = git_raw_env(checkout, &args, &literal).await?;
        if out.code != Some(0) {
            return Err(ContractError::Git(format!(
                "git ls-files in '{}' failed: {}",
                checkout.display(),
                out.stderr
            )));
        }
        files.extend(nul_paths(&out.stdout));
    }
    Ok(files)
}

/// The full refs that the worktrees of `repo` have open, whether their folders exist or not.
pub(crate) async fn worktree_branches(repo: &Path) -> ContractResult<Vec<String>> {
    let listing = git(repo, ["worktree", "list", "--porcelain", "-z"]).await?;
    Ok(listing
        .split('\0')
        .filter_map(|field| field.strip_prefix("branch "))
        .map(str::to_owned)
        .collect())
}

/// Why `full_ref` must not be written or deleted now, if it must not: a worktree has it open
/// (`open`, from [`worktree_branches`]), or one is rebasing or bisecting it.
pub(crate) async fn busy(
    repo: &Path,
    full_ref: &str,
    open: &[String],
) -> ContractResult<Option<String>> {
    if open.iter().any(|branch| branch == full_ref) {
        return Ok(Some(format!(
            "branch '{}' is checked out in a worktree",
            short_name(full_ref)
        )));
    }
    Ok(open_checkout(repo, full_ref).await?.err())
}

const CARD_TRAILER: &str = "Prometheon-Card";
const CARD_HEAD_TRAILER: &str = "Prometheon-Card-Head";

/// The card head the newest squash of `card_branch` on the first-parent line of `session_head`
/// recorded in its `Prometheon-Card-Head` trailer, or `None` when it was never squashed there.
///
/// # Errors
/// When Git cannot read the history.
pub async fn squashed_card_head(
    repo: &Path,
    session_head: &str,
    card_branch: &str,
) -> ContractResult<Option<String>> {
    let format = format!(
        "--format=%(trailers:key={CARD_TRAILER},valueonly,separator=%x1f)%x1d\
         %(trailers:key={CARD_HEAD_TRAILER},valueonly,separator=%x1f)%x1e"
    );
    let grep = format!("--grep={CARD_HEAD_TRAILER}: ");
    // A squash of the card can only come after the card forked from the session branch: look
    // from that fork point on, never through the history before the session.
    let card_ref = format!("refs/heads/{card_branch}");
    let fork = git_raw(repo, ["merge-base", session_head, card_ref.as_str()]).await?;
    if fork.code != Some(0) || fork.stdout.is_empty() {
        return Ok(None);
    }
    let range = format!("{}..{session_head}", fork.stdout);
    let log = git(
        repo,
        [
            "log",
            "--first-parent",
            "-F",
            &grep,
            &format,
            range.as_str(),
            "--",
        ],
    )
    .await?;
    let found = log.split('\x1e').find_map(|record| {
        let (card, head) = record.split_once('\x1d')?;
        (card.trim() == card_branch).then(|| head.trim().to_owned())
    });
    Ok(found.filter(|head| !head.is_empty()))
}

fn unsupported<T>(what: &str) -> ContractResult<T> {
    Err(ContractError::Other(format!(
        "this delivery driver does not {what} yet"
    )))
}

#[async_trait]
impl DeliveryDriver for GitDeliveryDriver {
    async fn identity(&self, repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
        read_identity_in(repo, &self.identity_env).await
    }

    async fn global_identity(&self) -> ContractResult<Option<GitIdentityReading>> {
        read_global_identity_in(&self.identity_env).await
    }

    async fn ensure_session_branch(
        &self,
        repo: &Path,
        session_id: &SessionId,
        base_branch: &str,
        known: Option<&str>,
    ) -> ContractResult<SessionBranch> {
        let name = session_branch_name(session_id);
        let full = validate_branch_ref(&name)?;
        let base_ref = validate_branch_ref(base_branch)?;
        let base_branch = short_name(&base_ref).to_owned();
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        refuse_symbolic(repo, &full).await?;
        let base_head = require_head(repo, &base_ref).await?;
        if let Some(head_commit) = ref_head(repo, &full).await? {
            match known.map(str::trim) {
                Some(bound) if bound == name => {}
                Some(_) => {
                    return Err(ContractError::InvalidInput(format!(
                        "branch '{name}' already exists and is not this session's"
                    )));
                }
                // Made by an earlier start that stopped before its binding was written: taken
                // only while it holds no commit of its own (its head is in the base branch).
                None => {
                    let ancestor = ["merge-base", "--is-ancestor", &head_commit, &base_head];
                    if git_raw(repo, ancestor).await?.code != Some(0) {
                        return Err(ContractError::InvalidInput(format!(
                            "branch {name} was left by an earlier start; delete it to start again"
                        )));
                    }
                }
            }
            return Ok(SessionBranch {
                name,
                head_commit,
                base_branch,
            });
        }
        let head_commit = base_head;
        // An empty old value makes Git refuse when the branch appeared meanwhile.
        let create = [
            "update-ref",
            "--no-deref",
            full.as_str(),
            head_commit.as_str(),
            "",
        ];
        git(repo, create).await?;
        Ok(SessionBranch {
            name,
            head_commit,
            base_branch,
        })
    }

    /// A child session has no branch of the user to start from or deliver to: `base_branch` is
    /// empty, which `deliver` and `bring_target_in` refuse as a branch name.
    async fn ensure_session_branch_at(
        &self,
        repo: &Path,
        session_id: &SessionId,
        base_commit: &str,
        known: Option<&str>,
    ) -> ContractResult<SessionBranch> {
        let name = session_branch_name(session_id);
        let full = validate_branch_ref(&name)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        let base = commit_in(repo, base_commit).await?;
        refuse_symbolic(repo, &full).await?;
        let branch = |head_commit: String| SessionBranch {
            name: name.clone(),
            head_commit,
            base_branch: String::new(),
        };
        if let Some(head_commit) = ref_head(repo, &full).await? {
            // Its folder binding names it, or a start that stopped before writing the binding
            // made it and it holds nothing yet.
            if known.map(str::trim) == Some(name.as_str()) || head_commit == base {
                return Ok(branch(head_commit));
            }
            return Err(ContractError::InvalidInput(format!(
                "branch {name} already exists at another commit and is not this session's; \
                 delete it to start again"
            )));
        }
        // An empty old value makes Git refuse when the branch appeared meanwhile.
        git(repo, ["update-ref", "--no-deref", &full, &base, ""]).await?;
        Ok(branch(base))
    }

    async fn card_worktree(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        branch: &str,
        dest: &Path,
        own_branch: bool,
    ) -> ContractResult<CardWorktree> {
        let full = app_branch_ref(branch)?;
        let session_ref = app_branch_ref(&session_branch.name)?;
        let name = short_name(&full).to_owned();
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        // `dest` is keyed by the card's id: a checkout of the branch there is this card's own.
        if tokio::fs::try_exists(dest.join(".git")).await? {
            ensure_card_checkout(repo, dest, &name).await?;
            return Ok(CardWorktree {
                path: dest.to_path_buf(),
                branch: name,
            });
        }
        refuse_symbolic(repo, &full).await?;
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let add = OsStr::new("worktree");
        if ref_head(repo, &full).await?.is_some() {
            // A branch of that name the caller does not know as this card's (left by a card that
            // was deleted, or made by someone else) is never taken over.
            if !own_branch {
                return Err(ContractError::InvalidInput(format!(
                    "branch '{name}' already exists and is not this card's; delete or rename it \
                     to let the card start"
                )));
            }
            git(
                repo,
                [
                    add,
                    OsStr::new("add"),
                    OsStr::new("--"),
                    dest.as_os_str(),
                    name.as_ref(),
                ],
            )
            .await?;
        } else {
            let start = require_head(repo, &session_ref).await?;
            git(
                repo,
                [
                    add,
                    OsStr::new("add"),
                    OsStr::new("-b"),
                    name.as_ref(),
                    OsStr::new("--"),
                    dest.as_os_str(),
                    start.as_ref(),
                ],
            )
            .await?;
        }
        Ok(CardWorktree {
            path: dest.to_path_buf(),
            branch: name,
        })
    }

    async fn remove_card_worktree(
        &self,
        repo: &Path,
        worktree: &CardWorktree,
    ) -> ContractResult<()> {
        let full = app_branch_ref(&worktree.branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;
        ensure_card_checkout(repo, &worktree.path, short_name(&full)).await?;
        git(
            repo,
            [
                OsStr::new("worktree"),
                OsStr::new("remove"),
                OsStr::new("--force"),
                OsStr::new("--"),
                worktree.path.as_os_str(),
            ],
        )
        .await?;
        Ok(())
    }

    async fn diff(&self, _repo: &Path, _base: &str, _head: &str) -> ContractResult<DiffSummary> {
        unsupported("summarize diffs")
    }

    /// `KeepAgentName` merges the card branch `--no-ff`, so the agent's commits stay in history
    /// under the merge commit; `UseGitConfig` squashes the card into one commit. Either commit
    /// is made as the repository's identity with `req.message` as given (the daemon words it:
    /// `Merge <code>: <title>` or `<code>: <title>`). A squash commit also carries the trailers
    /// `Prometheon-Card: <card branch>` and `Prometheon-Card-Head: <card head>`; squashing a
    /// card again merges only what it gained since that head, and nothing when it gained
    /// nothing. A conflict changes nothing.
    async fn merge_card(&self, req: &MergeCardRequest) -> ContractResult<MergeOutcome> {
        let repo = req.repo.as_path();
        let session_ref = app_branch_ref(&req.session_branch)?;
        let card_ref = app_branch_ref(&req.card_branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        // Under the lock, for every caller: a session branch that is symbolic or open in any
        // checkout (the user's included) is never moved.
        refuse_symbolic_or_checked_out(repo, &session_ref).await?;
        let session_head = require_head(repo, &session_ref).await?;
        if let Some(expected) = &req.expected_session_head
            && expected != &session_head
        {
            return Err(ContractError::InvalidInput(format!(
                "'{}' moved since it was checked; nothing was merged",
                req.session_branch
            )));
        }
        let card_head = require_head(repo, &card_ref).await?;
        let contained = git_raw(
            repo,
            ["merge-base", "--is-ancestor", &card_head, &session_head],
        )
        .await?;
        if contained.code == Some(0) {
            return Ok(MergeOutcome::NothingToMerge);
        }
        let squashed = match req.author_mode {
            CommitAuthorMode::KeepAgentName => None,
            CommitAuthorMode::UseGitConfig => {
                squashed_card_head(repo, &session_head, &req.card_branch).await?
            }
        };
        if squashed.as_deref() == Some(card_head.as_str()) {
            return Ok(MergeOutcome::NothingToMerge);
        }
        let mut args = vec!["merge-tree", "--write-tree", "--name-only", "--no-messages"];
        // From the head its last squash took, so that squash's lines do not conflict.
        if let Some(from) = &squashed {
            let grew = git_raw(repo, ["merge-base", "--is-ancestor", from, &card_head]).await?;
            if grew.code == Some(0) {
                args.extend(["--merge-base", from.as_str()]);
            }
        }
        args.extend([session_head.as_str(), card_head.as_str()]);
        let GitOut { code, stdout, .. } = git_raw(repo, &args).await?;
        let mut lines = stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty());
        let tree = lines.next().unwrap_or_default().to_owned();
        match code {
            Some(0) if !tree.is_empty() => {}
            Some(1) => {
                let mut files: Vec<String> = lines.map(str::to_owned).collect();
                files.dedup();
                return Ok(MergeOutcome::Conflict { files });
            }
            _ => {
                return Err(ContractError::Git(format!(
                    "git merge-tree of '{}' into '{}' failed",
                    req.card_branch, req.session_branch
                )));
            }
        }
        // A squashed card is not an ancestor of the session branch, so a repeated merge is
        // recognised by a result that changes no file.
        let session_tree = format!("{session_head}^{{tree}}");
        if git(repo, ["rev-parse", session_tree.as_str()]).await? == tree {
            return Ok(MergeOutcome::NothingToMerge);
        }
        let message = match req.author_mode {
            CommitAuthorMode::KeepAgentName => req.message.clone(),
            CommitAuthorMode::UseGitConfig => format!(
                "{}\n\n{CARD_TRAILER}: {}\n{CARD_HEAD_TRAILER}: {card_head}",
                req.message.trim_end(),
                req.card_branch
            ),
        };
        let parents = merge_parents(&session_head, &card_head, req.author_mode);
        let commit = self.commit_tree(repo, &tree, &parents, &message).await?;
        git(
            repo,
            [
                "update-ref",
                "--no-deref",
                session_ref.as_str(),
                commit.as_str(),
                session_head.as_str(),
            ],
        )
        .await?;
        Ok(MergeOutcome::Merged { commit })
    }

    /// Computes the result in memory, then advances the target as [`DeliverRequest`] says.
    /// When the target already holds the session's work, nothing changes and the outcome is
    /// `Delivered` with both heads equal.
    async fn deliver(&self, req: &DeliverRequest) -> ContractResult<DeliveryOutcome> {
        let repo = req.repo.as_path();
        let session_ref = app_branch_ref(&req.session_branch)?;
        let target_ref = validate_branch_ref(&req.target_branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        let old = require_head(repo, &target_ref).await?;
        let session_head = require_head(repo, &session_ref).await?;
        let delivered = |delivered_head: String| DeliveryOutcome::Delivered {
            previous_head: old.clone(),
            delivered_head,
        };
        let new = if is_ancestor(repo, &session_head, &old).await? {
            return Ok(delivered(old.clone()));
        } else if is_ancestor(repo, &old, &session_head).await? {
            session_head
        } else {
            match merge_tree(repo, &old, &session_head).await? {
                Merged::Conflict(files) => return Ok(DeliveryOutcome::Conflict { files }),
                Merged::Unchanged => return Ok(delivered(old.clone())),
                Merged::Tree(tree) => {
                    let parents = merge_parents(&old, &session_head, req.author_mode);
                    self.commit_tree(repo, &tree, &parents, &req.message)
                        .await?
                }
            }
        };

        Ok(
            match advance_target(repo, &target_ref, &old, &new, "deliver").await? {
                Some((reason, files)) => DeliveryOutcome::Refused { reason, files },
                None => delivered(new),
            },
        )
    }

    /// Works in memory like `merge_card`: the merge commit has the session head as first and
    /// the target head as second parent, whatever the delivery mode, so the next delivery sees
    /// the target as merged. Refused, changing nothing, while a worktree has the session branch
    /// open. Only a target already contained in the session branch makes no commit.
    async fn bring_target_in(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        message: &str,
    ) -> ContractResult<MergeOutcome> {
        let session_ref = app_branch_ref(&session_branch.name)?;
        let target_ref = validate_branch_ref(&session_branch.base_branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        refuse_symbolic(repo, &session_ref).await?;
        let open = worktree_branches(repo).await?;
        if let Some(reason) = busy(repo, &session_ref, &open).await? {
            return Err(ContractError::InvalidInput(format!(
                "{reason}; nothing was changed"
            )));
        }
        let session_head = require_head(repo, &session_ref).await?;
        let target_head = require_head(repo, &target_ref).await?;
        if is_ancestor(repo, &target_head, &session_head).await? {
            return Ok(MergeOutcome::NothingToMerge);
        }
        // Even a merge that changes no file is committed: the session branch must contain the
        // target's head for later deliveries to go through.
        let tree = match merge_tree(repo, &session_head, &target_head).await? {
            Merged::Conflict(files) => return Ok(MergeOutcome::Conflict { files }),
            Merged::Unchanged => {
                let session_tree = format!("{session_head}^{{tree}}");
                git(repo, ["rev-parse", session_tree.as_str()]).await?
            }
            Merged::Tree(tree) => tree,
        };
        // The target is always the second parent.
        let parents = [session_head.as_str(), target_head.as_str()];
        let commit = self.commit_tree(repo, &tree, &parents, message).await?;
        git(
            repo,
            [
                "update-ref",
                "--no-deref",
                session_ref.as_str(),
                commit.as_str(),
                session_head.as_str(),
            ],
        )
        .await?;
        Ok(MergeOutcome::Merged { commit })
    }

    /// Skips, rather than fails on, every branch it must not delete: one outside the app's
    /// prefix, missing, not contained in the target, checked out (or rebased or bisected) in a
    /// worktree, a session branch whose card checkouts still exist, or one that moved meanwhile
    /// (each deletion is a compare-and-swap `update-ref -d`).
    async fn tidy_branches(
        &self,
        repo: &Path,
        target_branch: &str,
        branches: &[String],
    ) -> ContractResult<Vec<String>> {
        let target_ref = validate_branch_ref(target_branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        let target_head = require_head(repo, &target_ref).await?;
        let open = worktree_branches(repo).await?;
        let mut deleted = Vec::new();
        for branch in branches {
            let Ok(full) = app_branch_ref(branch) else {
                continue;
            };
            let name = short_name(&full);
            let Some(head) = ref_head(repo, &full).await? else {
                continue;
            };
            if full == target_ref
                || refuse_symbolic(repo, &full).await.is_err()
                || !is_ancestor(repo, &head, &target_head).await?
                || busy(repo, &full, &open).await?.is_some()
            {
                continue;
            }
            if let Some(cards) = card_branch_prefix_of_session_branch(name) {
                let cards = format!("refs/heads/{cards}");
                if open.iter().any(|open| open.starts_with(&cards)) {
                    continue;
                }
            }
            let gone = git_raw(
                repo,
                [
                    "update-ref",
                    "--no-deref",
                    "-d",
                    full.as_str(),
                    head.as_str(),
                ],
            )
            .await?;
            if gone.code == Some(0) {
                deleted.push(name.to_owned());
            }
        }
        Ok(deleted)
    }

    async fn list_local_branches(&self, repo: &Path) -> ContractResult<Vec<String>> {
        let listing = git(repo, ["for-each-ref", "--format=%(refname)", "refs/heads/"]).await?;
        let mut names: Vec<String> = listing
            .lines()
            .map(short_name)
            .filter(|name| !name.is_empty() && !name.starts_with(APP_BRANCH_PREFIX))
            .map(str::to_owned)
            .collect();
        names.sort();
        Ok(names)
    }

    /// Reads with [`read_only_git`] only: `for-each-ref` of the app's branches, then one
    /// `rev-list --count <head> --not <target head>` per branch, the count `tidy_branches`
    /// proves zero (`merge-base --is-ancestor`) before it deletes.
    async fn undelivered_branches(
        &self,
        repo: &Path,
        target_branch: &str,
        prefix: &str,
    ) -> ContractResult<Vec<UndeliveredBranch>> {
        let prefix = prefix.trim();
        app_branch_ref(&format!("{prefix}x"))?;
        let target_ref = validate_branch_ref(target_branch)?;
        let target_head = require_head(repo, &target_ref).await?;
        let pattern = format!("refs/heads/{APP_BRANCH_PREFIX}");
        let format = "--format=%(refname)%00%(objectname)%00%(symref)";
        let listing = read_only_git(repo, &["for-each-ref", format, &pattern], 4 << 20).await?;
        let mut found = Vec::new();
        for line in String::from_utf8_lossy(&listing).lines() {
            let mut fields = line.split('\0');
            let (Some(full), Some(head), Some("")) = (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if full == target_ref || !short_name(full).starts_with(prefix) || !is_full_hex(head) {
                continue;
            }
            let count = ["rev-list", "--count", head, "--not", &target_head, "--"];
            let count = read_only_git(repo, &count, 64).await?;
            let count = String::from_utf8_lossy(&count).trim().parse::<u32>();
            let count = count.map_err(|e| ContractError::Git(e.to_string()))?;
            if count > 0 {
                found.push(UndeliveredBranch {
                    folder: repo.to_path_buf(),
                    branch: short_name(full).to_owned(),
                    undelivered_commits: count,
                });
            }
        }
        Ok(found)
    }

    /// Skips every branch it must not delete, as `tidy_branches` does, then runs `git branch
    /// -D` under the repository's lock with [`SAFE_GIT_LEAD`] and [`safe_git_env`]: Git itself
    /// refuses a branch any worktree has open, too.
    async fn delete_app_branches(
        &self,
        repo: &Path,
        branches: &[String],
    ) -> ContractResult<Vec<String>> {
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;
        let open = worktree_branches(repo).await?;
        let mut deleted = Vec::new();
        for branch in branches {
            let Ok(full) = app_branch_ref(branch) else {
                continue;
            };
            let name = short_name(&full);
            if ref_head(repo, &full).await?.is_none()
                || refuse_symbolic(repo, &full).await.is_err()
                || busy(repo, &full, &open).await?.is_some()
            {
                continue;
            }
            if let Some(cards) = card_branch_prefix_of_session_branch(name) {
                let cards = format!("refs/heads/{cards}");
                if open.iter().any(|open| open.starts_with(&cards)) {
                    continue;
                }
            }
            let delete = SAFE_GIT_LEAD
                .into_iter()
                .chain(["branch", "-D", "--", name]);
            if git_raw_env(repo, delete, &safe_git_env()).await?.code == Some(0) {
                deleted.push(name.to_owned());
            }
        }
        Ok(deleted)
    }

    async fn preview_take_back(&self, req: &TakeBackRequest) -> ContractResult<TakeBackPreview> {
        let Some(lock) = self.take_back_lock(req).await? else {
            return Ok(plan_take_back(req, false).await?.preview);
        };
        let _guard = lock.lock().await;
        let is_git_repo = own_repo(&req.record.repo).await?;
        Ok(plan_take_back(req, is_git_repo).await?.preview)
    }

    /// See [`take_back_now`]: one revert commit on the target branch, written as `deliver`
    /// writes it, and one on the session branch, moved by a compare-and-swap `update-ref`.
    /// Both take the same base commit as their second parent ([`shared_base`]), so the next
    /// delivery merges from the code before the delivery: redone and undelivered session
    /// work reaches the target, and the user's own target commits stay.
    async fn take_back(&self, req: &TakeBackRequest) -> ContractResult<TakeBackOutcome> {
        let Some(lock) = self.take_back_lock(req).await? else {
            return take_back_now(req, false, &self.identity_env).await;
        };
        let _guard = lock.lock().await;
        let is_git_repo = own_repo(&req.record.repo).await?;
        take_back_now(req, is_git_repo, &self.identity_env).await
    }

    /// Commits in a throwaway worktree detached at the session head (hooks run there), then
    /// moves the session branch with a compare-and-swap `update-ref`; see `crate::documents`.
    async fn commit_documents_to_session_branch(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        documents: &BTreeMap<String, Vec<u8>>,
        message: &str,
    ) -> ContractResult<Option<String>> {
        let session_ref = app_branch_ref(&session_branch.name)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;
        refuse_symbolic(repo, &session_ref).await?;
        let env = &self.identity_env;
        let hook_env = self.hook_env.as_deref();
        crate::documents::commit_documents(repo, &session_ref, documents, message, env, hook_env)
            .await
    }
}

/// Moves the user's branch `target_ref` from `old` to `new` as [`DeliverRequest`] describes:
/// `merge --ff-only` in the checkout that has it open, else a compare-and-swap `update-ref`.
/// `None` when it moved; else why nothing changed and the files in the way. `action` names
/// what to do again (`deliver`). A target that is a symbolic ref is refused: writing through
/// it would move the branch it points at without the checkout that may have that one open.
async fn advance_target(
    repo: &Path,
    target_ref: &str,
    old: &str,
    new: &str,
    action: &str,
) -> ContractResult<Option<(String, Option<Vec<String>>)>> {
    let branch = short_name(target_ref);
    let refused = |reason: String| Some((reason, None));
    if git_raw(repo, ["symbolic-ref", "-q", target_ref])
        .await?
        .code
        == Some(0)
    {
        return Ok(refused(format!(
            "branch '{branch}' points at another branch; nothing was changed"
        )));
    }
    let checkout = match open_checkout(repo, target_ref).await? {
        Ok(checkout) => checkout,
        Err(reason) => return Ok(refused(reason)),
    };
    let Some(checkout) = checkout else {
        let moved = git_raw(repo, ["update-ref", "--no-deref", target_ref, new, old]).await?;
        if moved.code != Some(0) {
            return Ok(refused(format!(
                "branch '{branch}' moved meanwhile; nothing was changed: {}",
                moved.stderr
            )));
        }
        return Ok(None);
    };
    let files = in_the_way(&checkout, old, new).await?;
    if !files.is_empty() {
        // Ignored files are named: `git status` does not show them to the person.
        let names: Vec<&str> = files.iter().map(String::as_str).collect();
        let ignored = crate::documents::ignored_paths(&checkout, &names).await?;
        let ignored = if ignored.is_empty() {
            String::new()
        } else {
            format!("; Git ignores {}, so move them away", ignored.join(", "))
        };
        return Ok(Some((
            format!(
                "uncommitted changes in '{}', which has branch '{branch}' open, would be \
             overwritten; commit, stash or move these files, then {action} again{ignored}",
                checkout.display(),
            ),
            Some(files),
        )));
    }
    // Compare-and-swap: the checkout must still have the target open at `old`.
    let open = git_raw(&checkout, ["symbolic-ref", "-q", "HEAD"]).await?;
    let head = git_raw(&checkout, ["rev-parse", "HEAD"]).await?;
    if open.stdout != target_ref || head.stdout != old {
        return Ok(refused(format!(
            "'{}' no longer has branch '{branch}' open at {old}; nothing was changed",
            checkout.display(),
        )));
    }
    // Never overwrite ignored files, never stash and re-apply the user's edits.
    let args = [
        "merge",
        "--ff-only",
        "--no-overwrite-ignore",
        "--no-autostash",
        "--quiet",
        new,
    ];
    let ff = git_run(&checkout, args, None, &[], CHECKOUT_FF_TIMEOUT).await?;
    if ff.code != Some(0) {
        return Ok(refused(format!(
            "git merge --ff-only in '{}' refused to advance branch '{branch}'; nothing was \
             changed: {}",
            checkout.display(),
            ff.stderr
        )));
    }
    let after = git(&checkout, ["rev-parse", "HEAD"]).await?;
    if after != new {
        return Err(ContractError::Git(format!(
            "after advancing '{}' to {new}, its HEAD is {after}: something else wrote it",
            checkout.display()
        )));
    }
    Ok(None)
}

// ─── Taking a delivery back (UNDO-01) ───────────────────────────────────────────────────────
//
// A take-back never rewrites history: one revert commit on the target branch, built in memory
// (`git merge-tree --merge-base`, then `git commit-tree` as the repository's identity) and
// written as `deliver` writes it ([`advance_target`]), and the same revert on the session
// branch by a compare-and-swap `update-ref --no-deref`. Both are computed and checked before
// either ref moves. Both reverts also take one shared base commit as their second parent
// ([`shared_base`]): without it the two branches would still meet at the delivered session
// commit, and the next delivery would keep the revert's removal even of work redone since.
// What blocks it is decided by the pure rules of `flow_engine::session_engine::take_back`;
// this code only gathers the facts and acts.

use flow_contracts::{DiffFileStat, DiffFileStatus, TakeBackBlocked};
use flow_engine::session_engine::take_back::{TakeBackFacts, take_back_blocked};

/// The trailer of every take-back commit, followed by the delivery id: a second take-back of
/// the same delivery is recognised from Git alone.
const TAKE_BACK_TRAILER: &str = "Prometheon-Take-Back:";

impl GitDeliveryDriver {
    /// The repository's lock, or `None` when the folder is not a Git repository of its own.
    /// The caller asks [`own_repo`] again once it holds the lock: that answer is the one used.
    async fn take_back_lock(
        &self,
        req: &TakeBackRequest,
    ) -> ContractResult<Option<Arc<Mutex<()>>>> {
        if !own_repo(&req.record.repo).await? {
            return Ok(None);
        }
        Ok(Some(self.repo_lock(&req.record.repo).await?))
    }
}

/// Git with `GIT_CEILING_DIRECTORIES` set to the repository's parent, so it never finds a
/// repository above the folder.
async fn git_ceiled(repo: &Path, args: &[&str]) -> ContractResult<GitOut> {
    git_ceiled_env(repo, args, &[]).await
}

/// [`git_ceiled`] with further environment changes, as [`git_raw_env`] takes them.
async fn git_ceiled_env(
    repo: &Path,
    args: &[&str],
    envs: &[(&str, Option<&OsStr>)],
) -> ContractResult<GitOut> {
    let canonical = tokio::fs::canonicalize(repo).await.ok();
    let parent = canonical
        .as_deref()
        .and_then(Path::parent)
        .map(Path::as_os_str);
    let mut envs = envs.to_vec();
    envs.push(("GIT_CEILING_DIRECTORIES", parent));
    git_raw_env(repo, args, &envs).await
}

/// `repo` is the top folder of a Git repository (not a folder inside another one).
async fn own_repo(repo: &Path) -> ContractResult<bool> {
    let Ok(canonical) = tokio::fs::canonicalize(repo).await else {
        return Ok(false);
    };
    let args = ["rev-parse", "--path-format=absolute", "--show-toplevel"];
    let out = git_ceiled(repo, &args).await?;
    let top = tokio::fs::canonicalize(&out.stdout).await.ok();
    Ok(out.code == Some(0) && top.as_deref() == Some(canonical.as_path()))
}

/// The revert of a delivery (`previous` → `delivered`) applied onto `onto`, in memory: a
/// three-way merge with the delivered head as base and the previous head as theirs. This undoes
/// a squash and a `--no-ff` merge alike (against the first parent, like `git revert -m 1`).
async fn revert_tree(
    repo: &Path,
    delivered: &str,
    onto: &str,
    previous: &str,
) -> ContractResult<Merged> {
    merge_tree_on(repo, Some(delivered), onto, previous).await
}

/// What changed from `old` to `new`, file by file.
async fn diff_stats(repo: &Path, old: &str, new: &str) -> ContractResult<Vec<DiffFileStat>> {
    let diff = ["diff", "--no-renames", "-z"];
    let names = git(repo, [&diff[..], &["--name-status", old, new]].concat()).await?;
    let mut fields = names.split('\0');
    let mut statuses = BTreeMap::new();
    while let (Some(code), Some(path)) = (fields.next(), fields.next()) {
        let status = match code.trim() {
            "A" => DiffFileStatus::Added,
            "D" => DiffFileStatus::Deleted,
            _ => DiffFileStatus::Modified,
        };
        statuses.insert(path.to_owned(), status);
    }
    let counts = git(repo, [&diff[..], &["--numstat", old, new]].concat()).await?;
    Ok(counts
        .split('\0')
        .filter_map(|record| {
            let mut parts = record.trim_start_matches('\n').splitn(3, '\t');
            let (insertions, deletions, path) = (parts.next()?, parts.next()?, parts.next()?);
            Some(DiffFileStat {
                path: path.to_owned(),
                status: statuses
                    .get(path)
                    .copied()
                    .unwrap_or(DiffFileStatus::Modified),
                insertions: insertions.parse().unwrap_or(0),
                deletions: deletions.parse().unwrap_or(0),
            })
        })
        .collect())
}

/// The commit between the delivered head and `target_head` that takes `delivery` back. Only a
/// commit Git would have made for it counts: the trailer block (not any line of the message,
/// which an agent's commit delivered later could carry) names exactly this delivery, it has
/// one parent (or two: the second is the shared base, [`shared_base`]), and its tree is the
/// delivery's revert computed from the first. The whole range is searched, however long:
/// `--grep` (a fixed string) first narrows it to the commits whose message names the delivery.
async fn revert_in(
    repo: &Path,
    target_head: &str,
    delivered: &str,
    previous: &str,
    delivery: &str,
) -> ContractResult<Option<String>> {
    let key = TAKE_BACK_TRAILER.trim_end_matches(':');
    let format = format!("--format=%H%x1f%P%x1f%T%x1f%(trailers:key={key},valueonly)%x1e");
    let range = format!("{delivered}..{target_head}");
    let grep = format!("--grep={TAKE_BACK_TRAILER} {delivery}");
    let args = [
        "log",
        "--fixed-strings",
        grep.as_str(),
        format.as_str(),
        range.as_str(),
        "--",
    ];
    let log = git_ceiled(repo, &args).await?;
    if log.code != Some(0) {
        return Err(ContractError::Git(format!(
            "git log in '{}' failed: {}",
            repo.display(),
            log.stderr
        )));
    }
    for entry in log.stdout.split('\x1e') {
        let mut fields = entry.trim_start_matches('\n').split('\x1f');
        let (Some(commit), Some(parents), Some(tree), Some(values)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if !values.lines().any(|value| value.trim() == delivery) {
            continue;
        }
        let mut parents = parents.split_whitespace();
        let (Some(parent), _, None) = (parents.next(), parents.next(), parents.next()) else {
            continue;
        };
        if let Merged::Tree(reverted) = revert_tree(repo, delivered, parent, previous).await?
            && reverted == tree.trim()
        {
            return Ok(Some(commit.trim().to_owned()));
        }
    }
    Ok(None)
}

/// One branch to move from `head` to a revert commit of `tree`.
struct BranchRevert {
    full_ref: String,
    head: String,
    tree: String,
}

/// The reverts to write: the target's, and the session branch's unless it lacks the work.
struct Reverts {
    target: BranchRevert,
    session: Option<BranchRevert>,
}

struct TakeBackPlan {
    preview: TakeBackPreview,
    /// `Some` only when nothing blocks the take-back.
    reverts: Option<Reverts>,
}

async fn plan_take_back(req: &TakeBackRequest, is_git_repo: bool) -> ContractResult<TakeBackPlan> {
    let record = &req.record;
    let session_ref = app_branch_ref(&req.session_branch)?;
    let target_ref = validate_branch_ref(&record.target_branch)?;
    let mut facts = TakeBackFacts {
        is_git_repo,
        ..TakeBackFacts::default()
    };
    let mut preview = TakeBackPreview {
        delivery_id: record.delivery_id.clone(),
        commits: Vec::new(),
        files: Vec::new(),
        cards: record.cards.clone().unwrap_or_default(),
        blocked: None,
    };
    let mut reverts = None;
    if is_git_repo {
        reverts = gather(req, session_ref, target_ref, &mut facts, &mut preview).await?;
    }
    preview.blocked = take_back_blocked(record, &facts);
    if preview.blocked.is_some() {
        reverts = None;
    }
    Ok(TakeBackPlan { preview, reverts })
}

/// Why `full_ref` cannot be written now: a symbolic ref, or busy as [`busy`] says.
async fn unwritable(
    repo: &Path,
    full_ref: &str,
    open: &[String],
) -> ContractResult<Option<String>> {
    if git_raw(repo, ["symbolic-ref", "-q", full_ref]).await?.code == Some(0) {
        return Ok(Some(format!(
            "branch '{}' points at another branch; nothing was changed",
            short_name(full_ref)
        )));
    }
    busy(repo, full_ref, open).await
}

/// Fills in the facts and the preview; returns both reverts when they could be computed.
async fn gather(
    req: &TakeBackRequest,
    session_ref: String,
    target_ref: String,
    facts: &mut TakeBackFacts,
    preview: &mut TakeBackPreview,
) -> ContractResult<Option<Reverts>> {
    let record = &req.record;
    let repo = record.repo.as_path();
    let (previous, delivered) = (
        record.previous_head.as_str(),
        record.delivered_head.as_str(),
    );
    let Some(target_head) = ref_head(repo, &target_ref).await? else {
        return Ok(None);
    };
    // The record's heads go to Git as arguments: only full commit ids are taken.
    let commit_id = |id: &str| !id.is_empty() && id.chars().all(|ch| ch.is_ascii_hexdigit());
    facts.delivered_on_target = commit_id(previous)
        && commit_id(delivered)
        && is_ancestor(repo, previous, delivered).await?
        && is_ancestor(repo, delivered, &target_head).await?;
    if !facts.delivered_on_target {
        return Ok(None);
    }
    let range = format!("{previous}..{delivered}");
    preview.commits = git(repo, ["rev-list", range.as_str()])
        .await?
        .lines()
        .map(str::to_owned)
        .collect();
    preview.files = diff_stats(repo, previous, delivered).await?;
    let delivery = record.delivery_id.as_str();
    facts.revert_found = revert_in(repo, &target_head, delivered, previous, delivery).await?;

    // A session branch that is gone (a tidy-up deleted it once it was merged) gets no revert:
    // the target is taken back alone.
    let session_head = ref_head(repo, &session_ref).await?;
    // A target open in a checkout is written there with `merge --ff-only`, so only the
    // session branch must not be open anywhere.
    let open = worktree_branches(repo).await?;
    let checkout = match open_checkout(repo, &target_ref).await? {
        Ok(checkout) => checkout,
        Err(reason) => {
            facts.unwritable = Some(reason);
            return Ok(None);
        }
    };
    facts.unwritable = match unwritable(repo, &target_ref, &[]).await? {
        Some(reason) => Some(reason),
        None if session_head.is_some() => unwritable(repo, &session_ref, &open).await?,
        None => None,
    };
    if facts.unwritable.is_some() {
        return Ok(None);
    }

    let target_tree = match revert_tree(repo, delivered, &target_head, previous).await? {
        Merged::Conflict(files) => {
            facts.conflicts.extend(files);
            None
        }
        Merged::Unchanged => {
            facts.nothing_to_revert = true;
            None
        }
        Merged::Tree(tree) => {
            if let Some(checkout) = checkout {
                facts.files_in_the_way = in_the_way(&checkout, &target_head, &tree).await?;
            }
            Some(tree)
        }
    };
    let mut session = None;
    if let Some(head) = session_head {
        match revert_tree(repo, delivered, &head, previous).await? {
            Merged::Conflict(files) => facts.conflicts.extend(files),
            Merged::Unchanged => {}
            Merged::Tree(tree) => {
                session = Some(BranchRevert {
                    full_ref: session_ref,
                    head,
                    tree,
                });
            }
        }
    }
    Ok(target_tree.map(|tree| Reverts {
        target: BranchRevert {
            full_ref: target_ref,
            head: target_head,
            tree,
        },
        session,
    }))
}

/// The revert commit of `revert` with `message`, as the repository's identity, with the shared
/// base `base` ([`shared_base`]) as its second parent when there is one; `Err` with the
/// reason when the repository has no identity.
async fn revert_commit(
    repo: &Path,
    revert: &BranchRevert,
    base: Option<&str>,
    message: &str,
    env: &IdentityEnv,
) -> ContractResult<Result<String, String>> {
    let mut parents = vec![revert.head.as_str()];
    parents.extend(base);
    commit_as(repo, &revert.tree, &parents, message, env).await
}

/// `git commit-tree` of `tree` with `parents` and `message`, as the repository's identity;
/// `Err` with the reason when the repository has no identity.
async fn commit_as(
    repo: &Path,
    tree: &str,
    parents: &[&str],
    message: &str,
    env: &IdentityEnv,
) -> ContractResult<Result<String, String>> {
    // `useConfigOnly` (a flag, never a config write): no identity made up from the host name.
    let mut args = vec!["-c", "user.useConfigOnly=true", "commit-tree", tree];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    args.extend(["-m", message]);
    let made = git_ceiled_env(repo, &args, &env.vars()).await?;
    if made.code == Some(0) {
        return Ok(Ok(made.stdout));
    }
    if let Some(ContractError::Git(reason)) = missing_identity(repo, &made.stderr) {
        return Ok(Err(reason));
    }
    Err(ContractError::Git(format!(
        "git commit-tree in '{}' failed: {}",
        repo.display(),
        made.stderr
    )))
}

/// The session commit the delivery brought (`S1`): the delivered head when the session branch
/// holds it (a fast-forward, or a merge delivery the session brought in since), else the
/// second parent of a merge delivery when the session branch holds that. `None` for a squash:
/// the two branches never met at a session commit, so they still meet where they did before.
async fn delivered_session_commit(
    repo: &Path,
    previous: &str,
    delivered: &str,
    session_head: &str,
) -> ContractResult<Option<String>> {
    if is_ancestor(repo, delivered, session_head).await? {
        return Ok(Some(delivered.to_owned()));
    }
    let line = git(repo, ["rev-list", "--parents", "--max-count=1", delivered]).await?;
    let mut parents = line.split_whitespace().skip(1);
    if let (Some(first), Some(second), None) = (parents.next(), parents.next(), parents.next())
        && first == previous
        && is_ancestor(repo, second, session_head).await?
    {
        return Ok(Some(second.to_owned()));
    }
    Ok(None)
}

/// The shared base of a take-back (`X`): one new commit whose tree is the code before the
/// delivery, the merge base `B` of the previous head and the delivered session commit `S1`
/// (the merge of their two merge bases when they have two),
/// and whose parent is `S1`. Both reverts take it as their second parent, so the target and
/// the session branch then meet at `X`: what the session branch holds beyond `B` (work redone
/// or never delivered) counts as the session's change, the user's commits on the target as the
/// target's, and the delivered work stays removed unless redone. The session revert is never
/// made a child of the target revert: that tree holds the user's commits, which the next
/// delivery would then delete. `Ok(None)` when no base is needed (a squash); `Err` with the
/// reason when the repository has no identity. Nothing is moved.
async fn shared_base(
    req: &TakeBackRequest,
    session_head: &str,
    env: &IdentityEnv,
) -> ContractResult<Result<Option<String>, String>> {
    let record = &req.record;
    let repo = record.repo.as_path();
    let (previous, delivered) = (
        record.previous_head.as_str(),
        record.delivered_head.as_str(),
    );
    let Some(brought) = delivered_session_commit(repo, previous, delivered, session_head).await?
    else {
        return Ok(Ok(None));
    };
    // After the target was brought into the session, the two may have several merge bases:
    // the code before the delivery is then their merge.
    let found = git_ceiled(repo, &["merge-base", "--all", previous, brought.as_str()]).await?;
    let bases: Vec<&str> = (found.stdout.lines())
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .collect();
    let tree_of = |commit: &str| format!("{commit}^{{tree}}");
    let unknown = "the code before this delivery cannot be worked out";
    let tree = match bases.as_slice() {
        [] => return Ok(Ok(None)),
        [one] => git(repo, ["rev-parse", "--verify", tree_of(one).as_str()]).await?,
        [first, second] => match merge_tree(repo, first, second).await? {
            Merged::Tree(tree) => tree,
            Merged::Unchanged => {
                git(repo, ["rev-parse", "--verify", tree_of(first).as_str()]).await?
            }
            Merged::Conflict(files) => {
                let files = files.join(", ");
                return Ok(Err(format!(
                    "{unknown}: its merge bases conflict in {files}; nothing was changed"
                )));
            }
        },
        _ => {
            return Ok(Err(format!(
                "{unknown}: it has more than two merge bases; nothing was changed"
            )));
        }
    };
    let message = format!(
        "Take back {}: the delivered work removed",
        record.delivery_id.as_str()
    );
    let made = commit_as(repo, &tree, &[brought.as_str()], &message, env).await?;
    Ok(made.map(Some))
}

/// The second parent of the target's revert `revert_commit`: its shared base, when it has one.
async fn base_of(repo: &Path, revert_commit: &str) -> ContractResult<Option<String>> {
    if revert_commit.is_empty() || !revert_commit.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let spec = format!("{revert_commit}^2");
    let out = git_ceiled(repo, &["rev-parse", "--verify", "--quiet", spec.as_str()]).await?;
    Ok((out.code == Some(0) && !out.stdout.is_empty()).then_some(out.stdout))
}

/// The message of a take-back commit: the request's, then the trailer naming the delivery.
fn take_back_message(req: &TakeBackRequest) -> String {
    format!(
        "{}\n\n{TAKE_BACK_TRAILER} {}",
        req.message.trim_end(),
        req.record.delivery_id.as_str()
    )
}

/// The delivery was taken back on the target by `revert_commit`. A session branch without that
/// revert (a take-back that stopped between the two refs, or whose session swap failed) gets
/// it now, by a compare-and-swap, with the target revert's shared base ([`shared_base`]) as
/// its second parent too; `SessionBranchNotReverted` says why it could not. A session branch
/// that is gone needs nothing. The target is never touched.
async fn session_after_take_back(
    req: &TakeBackRequest,
    revert_commit: String,
    env: &IdentityEnv,
) -> ContractResult<TakeBackOutcome> {
    let record = &req.record;
    let repo = record.repo.as_path();
    let (previous, delivered) = (
        record.previous_head.as_str(),
        record.delivered_head.as_str(),
    );
    let session_ref = app_branch_ref(&req.session_branch)?;
    let delivery = record.delivery_id.as_str();
    let not_reverted = |reason: String| {
        Ok(TakeBackOutcome::SessionBranchNotReverted {
            revert_commit: revert_commit.clone(),
            reason,
        })
    };
    let Some(head) = ref_head(repo, &session_ref).await? else {
        return Ok(TakeBackOutcome::AlreadyTakenBack { revert_commit });
    };
    // The session branch holds the target revert's shared base only through its own revert
    // (or through the target, brought in since): exact, however long the branch has grown.
    let base = base_of(repo, &revert_commit).await?;
    if let Some(base) = &base
        && is_ancestor(repo, base, &head).await?
    {
        return Ok(TakeBackOutcome::AlreadyTakenBack { revert_commit });
    }
    if revert_in(repo, &head, delivered, previous, delivery)
        .await?
        .is_some()
    {
        return Ok(TakeBackOutcome::AlreadyTakenBack { revert_commit });
    }
    let tree = match revert_tree(repo, delivered, &head, previous).await? {
        Merged::Tree(tree) => tree,
        Merged::Unchanged => return Ok(TakeBackOutcome::AlreadyTakenBack { revert_commit }),
        Merged::Conflict(files) => {
            let branch = &req.session_branch;
            let files = files.join(", ");
            return not_reverted(format!("later commits on '{branch}' change {files}"));
        }
    };
    let open = worktree_branches(repo).await?;
    if let Some(reason) = unwritable(repo, &session_ref, &open).await? {
        return not_reverted(reason);
    }
    let revert = BranchRevert {
        full_ref: session_ref,
        head,
        tree,
    };
    let message = take_back_message(req);
    let commit = match self::revert_commit(repo, &revert, base.as_deref(), &message, env).await? {
        Ok(commit) => commit,
        Err(reason) => return not_reverted(reason),
    };
    let swap = [
        "update-ref",
        "--no-deref",
        &revert.full_ref,
        &commit,
        &revert.head,
    ];
    let moved = git_ceiled(repo, &swap).await?;
    if moved.code != Some(0) {
        return not_reverted(format!(
            "branch '{}' moved meanwhile: {}",
            req.session_branch, moved.stderr
        ));
    }
    Ok(TakeBackOutcome::AlreadyTakenBack { revert_commit })
}

/// Commits the shared base and both reverts, then moves the target as `deliver` does and the
/// session branch by a compare-and-swap, or says why nothing changed. A session branch that
/// is gone gets nothing: the target is taken back alone. The target is never rolled back.
async fn take_back_now(
    req: &TakeBackRequest,
    is_git_repo: bool,
    env: &IdentityEnv,
) -> ContractResult<TakeBackOutcome> {
    let plan = plan_take_back(req, is_git_repo).await?;
    let refused = |reason: String| TakeBackOutcome::Refused {
        reason,
        files: Vec::new(),
    };
    match plan.preview.blocked {
        Some(TakeBackBlocked::Refused { reason, files }) => {
            return Ok(TakeBackOutcome::Refused { reason, files });
        }
        Some(TakeBackBlocked::Conflict { files }) => {
            return Ok(TakeBackOutcome::Conflict { files });
        }
        Some(TakeBackBlocked::AlreadyTakenBack { revert_commit }) => {
            return session_after_take_back(req, revert_commit, env).await;
        }
        None => {}
    }
    let Some(Reverts { target, session }) = plan.reverts else {
        return Ok(refused("there is nothing to take back".to_owned()));
    };
    let repo = req.record.repo.as_path();
    let message = take_back_message(req);
    let base = match &session {
        Some(session) => match shared_base(req, &session.head, env).await? {
            Ok(base) => base,
            Err(reason) => return Ok(refused(reason)),
        },
        None => None,
    };
    let base = base.as_deref();
    let target_commit = match revert_commit(repo, &target, base, &message, env).await? {
        Ok(commit) => commit,
        Err(reason) => return Ok(refused(reason)),
    };
    let session_commit = match &session {
        Some(session) => match revert_commit(repo, session, base, &message, env).await? {
            Ok(commit) => Some((session, commit)),
            Err(reason) => return Ok(refused(reason)),
        },
        None => None,
    };
    let advanced = advance_target(
        repo,
        &target.full_ref,
        &target.head,
        &target_commit,
        "take it back",
    );
    if let Some((reason, files)) = advanced.await? {
        let files = files.unwrap_or_default();
        return Ok(TakeBackOutcome::Refused { reason, files });
    }
    if let Some((session, commit)) = session_commit {
        let swap = [
            "update-ref",
            "--no-deref",
            &session.full_ref,
            &commit,
            &session.head,
        ];
        let moved = git_ceiled(repo, &swap).await?;
        if moved.code != Some(0) {
            return Ok(TakeBackOutcome::SessionBranchNotReverted {
                revert_commit: target_commit,
                reason: format!(
                    "branch '{}' moved meanwhile and keeps the delivery's work: {}",
                    req.session_branch, moved.stderr
                ),
            });
        }
    }
    Ok(TakeBackOutcome::TakenBack {
        revert_commit: target_commit,
    })
}

#[cfg(test)]
mod read_branch_file_tests {
    use super::{branch_changed_paths, read_branch_file};

    /// A rename lists both paths, so a renamed file is seen as gone.
    #[tokio::test]
    async fn a_renamed_file_lists_both_paths() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        std::fs::write(
            dir.path().join("spec.md"),
            "# Spec\nwith enough text to match\n",
        )?;
        let id = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let commit = [&id[..], &["commit", "-q", "-m", "x"]].concat();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "-A"],
            &commit,
            &["mv", "spec.md", "other.md"],
            &commit,
        ] {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()?;
            assert!(out.status.success(), "{out:?}");
        }
        let changed = branch_changed_paths(dir.path(), "main~1", "main").await?;
        assert_eq!(
            changed.into_iter().collect::<Vec<_>>(),
            ["other.md", "spec.md"]
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_file_comes_back_byte_for_byte_and_a_folder_or_a_larger_file_gives_nothing()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        std::fs::create_dir_all(dir.path().join("docs"))?;
        std::fs::write(dir.path().join("docs/spec.md"), " # Spec\n")?;
        let id = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "-A"],
            &[&id[..], &["commit", "-q", "-m", "x"]].concat(),
        ] {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()?;
            assert!(out.status.success(), "{out:?}");
        }
        let read = |path: &'static str, max: u64| read_branch_file(dir.path(), "main", path, max);
        assert_eq!(
            read("docs/spec.md", 1024).await.as_deref(),
            Some(&b" # Spec\n"[..])
        );
        assert_eq!(read("docs", 1024).await, None);
        assert_eq!(read("docs/spec.md", 4).await, None);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn hook_commits_clear_the_environment_and_plain_git_calls_do_not()
    -> Result<(), Box<dyn std::error::Error>> {
        use flow_contracts::{DeliveryDriver, SessionId};
        use std::{collections::BTreeMap, os::unix::fs::PermissionsExt, process::Stdio};

        const SECRET: &str = "ENV07_GIT_CAS_SECRET_TOKEN";
        const SIGN: &str = "GPG_TTY";
        if std::env::var_os(SECRET).is_none() {
            let out = std::process::Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "delivery::read_branch_file_tests::hook_commits_clear_the_environment_and_plain_git_calls_do_not",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(SECRET, "never-printed-env07")
                .env("SSH_AUTH_SOCK", "/tmp/env07-cas.sock")
                .env(SIGN, "/dev/ttys000")
                .stdin(Stdio::null())
                .output()?;
            let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
            assert!(!text.contains("never-printed-env07"));
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return Ok(());
        }

        let dir = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(dir.path())?.join("repo");
        let seen_file = dir.path().join("hook.names");
        std::fs::create_dir_all(repo.join(".githooks"))?;
        std::fs::write(
            repo.join(".githooks/pre-commit"),
            format!(
                "#!/bin/sh\n{{ echo '---RUN---'; awk 'BEGIN {{ for (k in ENVIRON) print k }}'; }} >> '{}'\n",
                seen_file.display()
            ),
        )?;
        std::fs::set_permissions(
            repo.join(".githooks/pre-commit"),
            std::fs::Permissions::from_mode(0o755),
        )?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["add", "-A"],
            &["commit", "-q", "-m", "init"],
            &["config", "core.hooksPath", ".githooks"],
        ] {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(Stdio::null())
                .output()?;
            assert!(out.status.success(), "{out:?}");
        }

        // Plain Git calls without hooks remain unfiltered.
        let plain = super::git_raw(
            &repo,
            [
                "-c",
                "alias.envnames=!sh -c 'awk \"BEGIN { for (k in ENVIRON) print k }\"'",
                "envnames",
            ],
        )
        .await?;
        assert!(plain.stdout.lines().any(|k| k == SECRET));

        let passed = ["PATH", "HOME", "SSH_AUTH_SOCK", SIGN].map(str::to_owned);
        let driver = super::GitDeliveryDriver::new(crate::SharedRepoLocks::default())
            .with_hook_env(passed.to_vec());
        let session = driver
            .ensure_session_branch(&repo, &SessionId::new("s1"), "main", None)
            .await?;
        let docs = BTreeMap::from([("docs/spec.md".to_owned(), b"# Spec\n".to_vec())]);
        let doc_commit = driver
            .commit_documents_to_session_branch(&repo, &session, &docs, "docs")
            .await?;
        assert!(doc_commit.is_some());

        let wt = driver
            .card_worktree(
                &repo,
                &session,
                "prometheon/card-00000001-k1",
                &dir.path().join("wt"),
                false,
            )
            .await?;
        let files = BTreeMap::from([("docs/spec.md".to_owned(), b"# Locked\n".to_vec())]);
        let wt_commit = driver
            .commit_files_in_worktree(&repo, &wt.path, &files, "put back")
            .await?;
        assert!(wt_commit.is_some());

        let runs: Vec<std::collections::BTreeSet<String>> = std::fs::read_to_string(&seen_file)?
            .split("---RUN---\n")
            .filter(|r| !r.trim().is_empty())
            .map(|r| r.lines().map(str::to_owned).collect())
            .collect();
        assert_eq!(runs.len(), 2);
        for ran in &runs {
            for keep in ["PATH", "HOME", "SSH_AUTH_SOCK", SIGN] {
                assert!(ran.contains(keep), "hook missed {keep}");
            }
            assert!(!ran.contains(SECRET), "hook saw {SECRET}");
        }
        Ok(())
    }
}

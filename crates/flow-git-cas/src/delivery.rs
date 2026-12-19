//! Local Git delivery driver (GIT-03): session branches, card worktrees and card merges.
//!
//! Every ref it writes is under [`APP_BRANCH_PREFIX`] and is written with a compare-and-swap
//! `git update-ref --no-deref` (a symbolic ref is refused, never followed into the branch it
//! names); merges are computed in memory (`git merge-tree`, `git commit-tree`), so no
//! checkout of the user's is ever touched. Commits are made as the repository's own Git
//! identity: the driver never writes Git config and has no identity of its own. The clean-code
//! check before a merge runs in the daemon.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    APP_BRANCH_PREFIX, CardWorktree, CommitAuthorMode, ContractError, ContractResult,
    DeliverRequest, DeliveryDriver, DeliveryOutcome, DiffSummary, GitIdentityReading,
    MergeCardRequest, MergeOutcome, SessionBranch, SessionId, TakeBackOutcome, TakeBackPreview,
    TakeBackRequest, session_branch_name,
};
use tokio::{
    process::Command,
    sync::{Mutex, OwnedMutexGuard},
};

use crate::worktree::{ISOLATED_GIT_ENV_KEYS, SharedRepoLocks, validate_branch_ref};

/// The longest any one git process may run; past it the process is killed.
const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// [`DeliveryDriver`] over the local `git` CLI. Shares its per-repository locks with
/// [`crate::GitWorktreeDriver`] so ref writes of both never interleave.
pub struct GitDeliveryDriver {
    repo_locks: SharedRepoLocks,
}

impl GitDeliveryDriver {
    #[must_use]
    pub fn new(repo_locks: SharedRepoLocks) -> Self {
        Self { repo_locks }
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
async fn git_raw<I, S>(cwd: &Path, args: I) -> ContractResult<GitOut>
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
    git_run(cwd, args, ceiling, &[]).await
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
    git_run(cwd, args, None, envs).await
}

/// The one git runner behind [`git_raw_below`] and [`git_raw_env`].
async fn git_run<I, S>(
    cwd: &Path,
    args: I,
    ceiling: Option<&Path>,
    envs: &[(&str, Option<&OsStr>)],
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new("git");
    if let Some(ceiling) = ceiling {
        cmd.env("GIT_CEILING_DIRECTORIES", ceiling);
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
    let out = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            ContractError::Git(format!(
                "git in '{}' took longer than {} s and was stopped",
                cwd.display(),
                GIT_TIMEOUT.as_secs()
            ))
        })?
        .map_err(|err| {
            ContractError::Git(format!("failed to spawn git in '{}': {err}", cwd.display()))
        })?;
    Ok(GitOut {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
    })
}

/// Runs git and returns its trimmed stdout, or an error when it exits non-zero.
async fn git<I, S>(cwd: &Path, args: I) -> ContractResult<String>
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
async fn common_dir(dir: &Path) -> ContractResult<PathBuf> {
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

async fn require_head(repo: &Path, full_ref: &str) -> ContractResult<String> {
    ref_head(repo, full_ref).await?.ok_or_else(|| {
        ContractError::InvalidInput(format!("branch '{}' does not exist", short_name(full_ref)))
    })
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
        crate::identity::read_identity(repo).await
    }

    async fn global_identity(&self) -> ContractResult<Option<GitIdentityReading>> {
        crate::identity::read_global_identity().await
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
        // `useConfigOnly` (a flag, never a config write) stops Git from making up an identity
        // from the account and host name when the repository has none.
        let mut args = vec![
            "-c",
            "user.useConfigOnly=true",
            "commit-tree",
            tree.as_str(),
            "-p",
            session_head.as_str(),
        ];
        let message = match req.author_mode {
            CommitAuthorMode::KeepAgentName => {
                args.extend(["-p", card_head.as_str()]);
                req.message.clone()
            }
            CommitAuthorMode::UseGitConfig => format!(
                "{}\n\n{CARD_TRAILER}: {}\n{CARD_HEAD_TRAILER}: {card_head}",
                req.message.trim_end(),
                req.card_branch
            ),
        };
        args.extend(["-m", message.as_str()]);
        let made = git_raw(repo, &args).await?;
        if made.code != Some(0) {
            let missing = [
                "auto-detection is disabled",
                "identity unknown",
                "empty ident",
            ]
            .iter()
            .any(|hint| made.stderr.contains(hint));
            return Err(ContractError::Git(if missing {
                format!(
                    "missing Git identity: '{}' has no user.name and user.email to commit with; \
                     run git config user.name \"<your name>\" and git config user.email \
                     \"<your email>\" there",
                    repo.display()
                )
            } else {
                format!(
                    "git commit-tree in '{}' failed: {}",
                    repo.display(),
                    made.stderr
                )
            }));
        }
        let commit = made.stdout;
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

    async fn deliver(&self, _req: &DeliverRequest) -> ContractResult<DeliveryOutcome> {
        unsupported("deliver")
    }

    async fn bring_target_in(
        &self,
        _repo: &Path,
        _session_branch: &SessionBranch,
        _message: &str,
    ) -> ContractResult<MergeOutcome> {
        unsupported("bring the target branch in")
    }

    async fn tidy_branches(
        &self,
        _repo: &Path,
        _target_branch: &str,
        _branches: &[String],
    ) -> ContractResult<Vec<String>> {
        unsupported("tidy branches")
    }

    async fn preview_take_back(&self, _req: &TakeBackRequest) -> ContractResult<TakeBackPreview> {
        unsupported("take deliveries back")
    }

    async fn take_back(&self, _req: &TakeBackRequest) -> ContractResult<TakeBackOutcome> {
        unsupported("take deliveries back")
    }
}

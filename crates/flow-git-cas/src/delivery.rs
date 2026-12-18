//! Local Git delivery driver (GIT-03): session branches, card worktrees and card merges.
//!
//! Every ref it writes is under [`APP_BRANCH_PREFIX`] and is written with a compare-and-swap
//! `git update-ref`; merges are computed in memory (`git merge-tree`, `git commit-tree`), so no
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
use tokio::{process::Command, sync::Mutex};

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

struct GitOut {
    code: Option<i32>,
    stdout: String,
    stderr: String,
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
/// checkout that lost its `.git` is never taken for the one around it.
async fn git_raw_below<I, S>(cwd: &Path, args: I, ceiling: Option<&Path>) -> ContractResult<GitOut>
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
/// `branch` open (Git never looks above it for a repository).
async fn ensure_card_checkout(repo: &Path, path: &Path, branch: &str) -> ContractResult<()> {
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

fn unsupported<T>(what: &str) -> ContractResult<T> {
    Err(ContractError::Other(format!(
        "this delivery driver does not {what} yet"
    )))
}

#[async_trait]
impl DeliveryDriver for GitDeliveryDriver {
    async fn identity(&self, _repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
        unsupported("read the Git identity")
    }

    async fn global_identity(&self) -> ContractResult<Option<GitIdentityReading>> {
        unsupported("read the Git identity")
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

        if let Some(head_commit) = ref_head(repo, &full).await? {
            if known.map(str::trim) != Some(name.as_str()) {
                return Err(ContractError::InvalidInput(format!(
                    "branch '{name}' already exists and is not this session's"
                )));
            }
            return Ok(SessionBranch {
                name,
                head_commit,
                base_branch,
            });
        }
        let head_commit = require_head(repo, &base_ref).await?;
        // An empty old value makes Git refuse when the branch appeared meanwhile.
        git(
            repo,
            ["update-ref", full.as_str(), head_commit.as_str(), ""],
        )
        .await?;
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
    ) -> ContractResult<CardWorktree> {
        let full = app_branch_ref(branch)?;
        let session_ref = app_branch_ref(&session_branch.name)?;
        let name = short_name(&full).to_owned();
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        if tokio::fs::try_exists(dest.join(".git")).await? {
            ensure_card_checkout(repo, dest, &name).await?;
            return Ok(CardWorktree {
                path: dest.to_path_buf(),
                branch: name,
            });
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let add = OsStr::new("worktree");
        if ref_head(repo, &full).await?.is_some() {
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
    /// `Merge <code>: <title>` or `<code>: <title>`). A conflict changes nothing.
    async fn merge_card(&self, req: &MergeCardRequest) -> ContractResult<MergeOutcome> {
        let repo = req.repo.as_path();
        let session_ref = app_branch_ref(&req.session_branch)?;
        let card_ref = app_branch_ref(&req.card_branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        let session_head = require_head(repo, &session_ref).await?;
        let card_head = require_head(repo, &card_ref).await?;
        let contained = git_raw(
            repo,
            ["merge-base", "--is-ancestor", &card_head, &session_head],
        )
        .await?;
        if contained.code == Some(0) {
            return Ok(MergeOutcome::NothingToMerge);
        }
        let GitOut { code, stdout, .. } = git_raw(
            repo,
            [
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                &session_head,
                &card_head,
            ],
        )
        .await?;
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
        match req.author_mode {
            CommitAuthorMode::KeepAgentName => args.extend(["-p", card_head.as_str()]),
            CommitAuthorMode::UseGitConfig => {}
        }
        args.extend(["-m", req.message.as_str()]);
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

//! In-memory Git merges, commit creation, card merges, target deliveries, and worktree commits.

use std::{collections::BTreeMap, path::Path};

use flow_contracts::{
    CommitAuthorMode, ContractError, ContractResult, DeliverRequest, DeliveryOutcome,
    MergeCardRequest, MergeOutcome, SessionBranch,
};

use super::{
    GitDeliveryDriver,
    refs::{
        advance_target, app_branch_ref, busy, is_ancestor, refuse_symbolic,
        refuse_symbolic_or_checked_out, require_head, worktree_branches,
    },
};
use crate::{
    git_cmd::{GitOut, git, git_raw, git_raw_env, git_with_hooks},
    identity::IdentityEnv,
    worktree::validate_branch_ref,
};

pub(super) const CARD_TRAILER: &str = "Prometheon-Card";
pub(super) const CARD_HEAD_TRAILER: &str = "Prometheon-Card-Head";

/// What merging `theirs` into `ours` in memory gives.
pub(super) enum Merged {
    Tree(String),
    /// The result is `ours`'s tree: nothing to merge.
    Unchanged,
    /// The files that conflict; nothing was written.
    Conflict(Vec<String>),
}

pub(super) async fn merge_tree(repo: &Path, ours: &str, theirs: &str) -> ContractResult<Merged> {
    merge_tree_on(repo, None, ours, theirs).await
}

/// [`merge_tree`] with `base` as the merge base instead of the one Git finds.
pub(super) async fn merge_tree_on(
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

/// Commits `tree` with `parents` and `message` verbatim as the identity `env` reads (none from
/// the daemon's environment). A repository without an identity is the missing-identity error.
pub(super) async fn commit_tree(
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
pub(super) fn missing_identity_error(repo: &Path) -> ContractError {
    ContractError::Git(format!(
        "missing Git identity: '{}' has no user.name and user.email to commit with; \
         run git config user.name \"<your name>\" and git config user.email \
         \"<your email>\" there",
        repo.display()
    ))
}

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

impl GitDeliveryDriver {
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
            let into_git = Path::new(path)
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case(".git"));
            if !flow_contracts::is_safe_relative_path(path) || into_git {
                return Err(ContractError::InvalidInput(format!(
                    "'{path}' is not a file inside the worktree"
                )));
            }
            for part in Path::new(path).components() {
                at.push(part);
                let meta = tokio::fs::symlink_metadata(&at).await;
                if meta.is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(ContractError::InvalidInput(format!(
                        "'{path}' goes through a link in the worktree"
                    )));
                }
            }
            if let Some(parent) = at.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&at, bytes).await?;
            paths.push(path);
        }
        fn literal_args<'a>(args: &[&'a str], paths: &[&'a str]) -> Vec<&'a str> {
            let mut all = Vec::with_capacity(4 + args.len() + paths.len());
            all.extend(["-c", "user.useConfigOnly=true", "--literal-pathspecs"]);
            all.extend_from_slice(args);
            all.push("--");
            all.extend_from_slice(paths);
            all
        }
        git(worktree, literal_args(&["add"], &paths)).await?;
        let same = git_raw(
            worktree,
            literal_args(&["diff", "--cached", "--quiet", "HEAD"], &paths),
        )
        .await?;
        if same.code == Some(0) {
            return Ok(None);
        }
        let message = format!("--message={message}");
        let commit = literal_args(&["commit", "-q", "--only", &message], &paths);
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

    /// `KeepAgentName` merges the card branch `--no-ff`, so the agent's commits stay in history
    /// under the merge commit; `UseGitConfig` squashes the card into one commit. Either commit
    /// is made as the repository's identity with `req.message` as given (the daemon words it:
    /// `Merge <code>: <title>` or `<code>: <title>`). A squash commit also carries the trailers
    /// `Prometheon-Card: <card branch>` and `Prometheon-Card-Head: <card head>`; squashing a
    /// card again merges only what it gained since that head, and nothing when it gained
    /// nothing. A conflict changes nothing.
    pub(super) async fn merge_card_impl(
        &self,
        req: &MergeCardRequest,
    ) -> ContractResult<MergeOutcome> {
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
        if is_ancestor(repo, &card_head, &session_head).await? {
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
        // From the head its last squash took, so that squash's lines do not conflict.
        let merge_base = match &squashed {
            Some(from) if is_ancestor(repo, from, &card_head).await? => Some(from.as_str()),
            Some(_) | None => None,
        };
        // A squashed card is not an ancestor of the session branch, so a repeated merge is
        // recognised by a result that changes no file (`Merged::Unchanged`).
        let tree = match merge_tree_on(repo, merge_base, &session_head, &card_head).await? {
            Merged::Conflict(files) => return Ok(MergeOutcome::Conflict { files }),
            Merged::Unchanged => return Ok(MergeOutcome::NothingToMerge),
            Merged::Tree(tree) => tree,
        };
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
    pub(super) async fn deliver_impl(
        &self,
        req: &DeliverRequest,
    ) -> ContractResult<DeliveryOutcome> {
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
    pub(super) async fn bring_target_in_impl(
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
}

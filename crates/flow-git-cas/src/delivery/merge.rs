//! In-memory Git merges, commit creation, card merges, target deliveries, and worktree commits.

use std::{collections::BTreeMap, path::Path};

use flow_contracts::{
    BringInOutcome, BringSessionInRequest, CommitAuthorMode, ContractError, ContractResult,
    DeliverRequest, DeliveryOutcome, MergeCardRequest, MergeOutcome, SessionBranch,
    meeting_branch_name,
};

use super::{
    GitDeliveryDriver,
    refs::{
        advance_target, app_branch_ref, busy, holds, is_ancestor, ref_head, refuse_symbolic,
        refuse_symbolic_or_checked_out, require_head, worktree_branches,
    },
};
use crate::{
    git_cmd::{
        GitOut, git, git_raw, git_raw_env_input, git_with_hooks, is_full_hex, read_only_git,
        read_only_raw,
    },
    identity::IdentityEnv,
    worktree::validate_branch_ref,
};

pub(super) const CARD_TRAILER: &str = "Prometheon-Card";
pub(super) const CARD_HEAD_TRAILER: &str = "Prometheon-Card-Head";
/// Names the session a delivery squash brought.
pub(super) const SESSION_TRAILER: &str = "Prometheon-Session";
/// The session tip a delivery squash brought: a later delivery merges from it.
pub(super) const SESSION_HEAD_TRAILER: &str = "Prometheon-Session-Head";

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

/// The longest line of a commit message the app words, in characters, and the whole message's
/// size in bytes, before its trailers.
const MAX_MESSAGE_LINE_CHARS: usize = 1_000;
const MAX_MESSAGE_BYTES: usize = 16 * 1024;

/// The text of Git's cut line, after its comment character: from it on, Git reads no message.
const CUT_LINE: &str = "------------------------ >8 ------------------------";

/// What the repository's Git reads as a comment line's start besides `#` and `;`: its
/// `core.commentString` and `core.commentChar` (Git takes whichever is set last, so both
/// count), unless `auto`. Read-only.
pub(crate) async fn comment_marks(repo: &Path) -> Vec<String> {
    let mut marks = Vec::new();
    for key in ["core.commentString", "core.commentChar"] {
        let read = read_only_git(repo, &["config", "--get", key], 256).await;
        let mark = read
            .ok()
            .map(|b| String::from_utf8_lossy(&b).trim().to_owned());
        if let Some(mark) = mark.filter(|m| !m.is_empty() && m != "auto") {
            marks.push(mark);
        }
    }
    marks
}

/// A message worded from people's and agents' text made safe to commit above trailers: control
/// characters dropped (newlines and tabs kept), each line and the whole capped, and a line Git
/// would read as a comment, a patch divider or a cut line (`#`, `;` or one of the repository's
/// `marks` first, `---` first, or the cut line's text last) indented, so no such line hides the
/// real trailers or lets forged ones above it count.
pub(crate) fn clean_message(text: &str, marks: &[String]) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let line: String = line
            .chars()
            .filter(|c| *c == '\t' || !c.is_control())
            .collect();
        let mut line = line.trim_end().to_owned();
        if line.chars().count() > MAX_MESSAGE_LINE_CHARS {
            line = line
                .chars()
                .take(MAX_MESSAGE_LINE_CHARS - 1)
                .collect::<String>()
                + "…";
        }
        let commented = marks.iter().any(|m| line.starts_with(m.as_str()));
        if commented
            || line.starts_with(['#', ';'])
            || line.starts_with("---")
            || line.ends_with(CUT_LINE)
        {
            line.insert_str(0, "  ");
        }
        if out.len() + line.len() + 1 > MAX_MESSAGE_BYTES {
            out.push_str("\n…");
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line);
    }
    // Trailing space only: the first line keeps the indent it was given.
    let out = out.trim_end().to_owned();
    if out.is_empty() {
        "Prometheon".to_owned()
    } else {
        out
    }
}

/// Commits `tree` with `parents` and `message` verbatim as the identity `env` reads (none from
/// the daemon's environment), the message read on stdin (`-F -`), so no command-line limit
/// applies. A repository without an identity is the missing-identity error.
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
    args.extend(["-F", "-"]);
    // A message read from a file is taken as it is: it ends with a newline, as `-m` gives.
    let mut text = message.to_owned();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let made = git_raw_env_input(repo, &args, &env.vars(), text.as_bytes()).await?;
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

/// The message of a delivery's squash commit: the request's message, then its trailers.
fn squash_message(req: &DeliverRequest, session_head: &str, marks: &[String]) -> String {
    let session = (req.session_id.as_ref()).map_or_else(String::new, |id| {
        format!("{SESSION_TRAILER}: {}\n", id.as_str())
    });
    format!(
        "{}\n\n{session}{SESSION_HEAD_TRAILER}: {session_head}",
        clean_message(&req.message, marks)
    )
}

/// The session tips the delivery squashes in the history of `tip` recorded (their
/// `Prometheon-Session-Head` trailers), newest first; only full commit ids this repository
/// still has. Reads only, as [`read_only_git`].
///
/// # Errors
/// When Git cannot read the history.
pub(crate) async fn squashed_session_heads(repo: &Path, tip: &str) -> ContractResult<Vec<String>> {
    let format =
        format!("--format=%(trailers:key={SESSION_HEAD_TRAILER},valueonly,separator=%x1f)%x1e");
    let grep = format!("--grep={SESSION_HEAD_TRAILER}: ");
    // Only the branch's own line: a squash is always a first-parent commit of the branch it
    // was delivered into, never one that came in with a merged branch.
    let args = [
        "log",
        "--first-parent",
        "--no-merges",
        "-F",
        &grep,
        &format,
        tip,
        "--",
    ];
    let log = read_only_git(repo, &args, 4 << 20).await?;
    let mut heads: Vec<String> = Vec::new();
    for head in String::from_utf8_lossy(&log).split(['\x1e', '\x1f']) {
        let head = head.trim();
        if is_full_hex(head) && !heads.iter().any(|h| h == head) {
            let object = format!("{head}^{{commit}}");
            let there = read_only_raw(repo, &["cat-file", "-e", object.as_str()], 1024).await?;
            if there.code == Some(0) {
                heads.push(head.to_owned());
            }
        }
    }
    Ok(heads)
}

/// The session tip the delivery squash `commit` recorded, when it is one. Reads only.
///
/// # Errors
/// When Git cannot read the commit.
pub(crate) async fn squash_session_head(
    repo: &Path,
    commit: &str,
) -> ContractResult<Option<String>> {
    let format = format!("--format=%(trailers:key={SESSION_HEAD_TRAILER},valueonly)");
    let args = ["log", "-1", format.as_str(), commit, "--"];
    let shown = read_only_git(repo, &args, 4096).await?;
    let head = String::from_utf8_lossy(&shown).trim().to_owned();
    Ok(is_full_hex(&head).then_some(head))
}

/// Where a delivery of `session_head` onto `target` merges from: the newest session tip a
/// squash in the target's history recorded that `session_head` holds (where the session's
/// work last reached the target), unless the two branches met later (a take-back's shared
/// base, the target brought in): then `None`, Git's own merge base.
pub(super) async fn delivery_merge_base(
    repo: &Path,
    target: &str,
    session_head: &str,
) -> ContractResult<Option<String>> {
    let Some(last) = last_squashed_head(repo, target, session_head).await? else {
        return Ok(None);
    };
    let met = git_raw(repo, ["merge-base", target, session_head]).await?;
    if met.code == Some(0)
        && !met.stdout.is_empty()
        && !is_ancestor(repo, &met.stdout, &last).await?
    {
        return Ok(None);
    }
    Ok(Some(last))
}

/// The newest session tip a squash in `target`'s history recorded that `session_head` holds:
/// where the session's work last reached the target.
async fn last_squashed_head(
    repo: &Path,
    target: &str,
    session_head: &str,
) -> ContractResult<Option<String>> {
    for head in squashed_session_heads(repo, target).await? {
        if is_ancestor(repo, &head, session_head).await? {
            return Ok(Some(head));
        }
    }
    Ok(None)
}

/// Whether `tip` holds `commit`: `tip` or an ancestor of it, or of a session tip one of its
/// delivery squashes recorded. Reads only, as [`read_only_git`].
///
/// # Errors
/// When Git cannot read the history.
pub(crate) async fn holds_delivered(repo: &Path, tip: &str, commit: &str) -> ContractResult<bool> {
    if holds(repo, tip, commit).await? {
        return Ok(true);
    }
    for head in squashed_session_heads(repo, tip).await? {
        if holds(repo, &head, commit).await? {
            return Ok(true);
        }
    }
    Ok(false)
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
        if let Some(expected) = &req.expected_card_head
            && expected != &card_head
        {
            return Err(ContractError::InvalidInput(format!(
                "'{}' moved since it was re-tested; nothing was merged",
                req.card_branch
            )));
        }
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
        let text = clean_message(&req.message, &comment_marks(repo).await);
        let message = match req.author_mode {
            CommitAuthorMode::KeepAgentName => text,
            CommitAuthorMode::UseGitConfig => format!(
                "{text}\n\n{CARD_TRAILER}: {}\n{CARD_HEAD_TRAILER}: {card_head}",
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

    /// Computes the result in memory, then advances the target as [`DeliverRequest`] says: one
    /// squash commit (the session tip's tree, merged with what the target gained when it moved;
    /// the target's head its only parent), so no session commit, checkpoints included, becomes
    /// part of the target's history. A target that moved is merged from the session tip its
    /// last squash recorded (else from where the two branches meet). When the target already
    /// holds the session's work, nothing changes and the outcome is `Delivered` with both
    /// heads equal.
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
        if is_ancestor(repo, &session_head, &old).await? {
            return Ok(delivered(old.clone()));
        }
        let tree = if is_ancestor(repo, &old, &session_head).await? {
            let tree = git(repo, ["rev-parse", &format!("{session_head}^{{tree}}")]).await?;
            if tree == git(repo, ["rev-parse", &format!("{old}^{{tree}}")]).await? {
                return Ok(delivered(old.clone()));
            }
            tree
        } else {
            let last = delivery_merge_base(repo, &old, &session_head).await?;
            match merge_tree_on(repo, last.as_deref(), &old, &session_head).await? {
                Merged::Conflict(files) => return Ok(DeliveryOutcome::Conflict { files }),
                Merged::Unchanged => return Ok(delivered(old.clone())),
                Merged::Tree(tree) => tree,
            }
        };
        let marks = comment_marks(repo).await;
        let message = squash_message(req, &session_head, &marks);
        let new = self.commit_tree(repo, &tree, &[&old], &message).await?;

        Ok(
            match advance_target(repo, &target_ref, &old, &new, "deliver").await? {
                Some((reason, files)) => DeliveryOutcome::Refused { reason, files },
                None => delivered(new),
            },
        )
    }

    /// After a conflict bringing the target in: points the session's meeting branch
    /// ([`meeting_branch_name`]) at the target's files with `target_head` and `last` (the
    /// session tip the last squash recorded) as parents, for the fix card to merge; without a
    /// squash in between (`last` is `None`) the fix card merges the target itself, and a meeting
    /// branch left from before is deleted.
    async fn set_meeting_branch(
        &self,
        repo: &Path,
        session_branch: &str,
        target_head: &str,
        last: Option<&str>,
    ) -> ContractResult<()> {
        let Some(name) = meeting_branch_name(session_branch) else {
            return Ok(());
        };
        let full = app_branch_ref(&name)?;
        let Some(last) = last else {
            if let Some(head) = ref_head(repo, &full).await? {
                let args = [
                    "update-ref",
                    "--no-deref",
                    "-d",
                    full.as_str(),
                    head.as_str(),
                ];
                git_raw(repo, args).await?;
            }
            return Ok(());
        };
        refuse_symbolic(repo, &full).await?;
        let tree = git(repo, ["rev-parse", &format!("{target_head}^{{tree}}")]).await?;
        let message = format!("The target as {session_branch} last met it");
        let commit = self
            .commit_tree(repo, &tree, &[target_head, last], &message)
            .await?;
        git(
            repo,
            ["update-ref", "--no-deref", full.as_str(), commit.as_str()],
        )
        .await?;
        Ok(())
    }

    /// Works in memory like `merge_card`, one level down: the session head is merged into the
    /// card's branch (a squashed card from the head its last squash took), committed with the
    /// card head first and the session head second as parents, as the repository's identity in
    /// both author modes, and the card's branch is advanced as a user's branch is on delivery
    /// ([`advance_target`]): `merge --ff-only` in the checkout that has it open (keeping
    /// untracked and ignored files, refusing what is in the way), else a compare-and-swap. A
    /// conflict, changes in the way or a branch that moved since the caller looked change
    /// nothing.
    pub(super) async fn bring_session_in_impl(
        &self,
        req: &BringSessionInRequest,
    ) -> ContractResult<BringInOutcome> {
        let repo = req.repo.as_path();
        let session_ref = app_branch_ref(&req.session_branch)?;
        let card_ref = app_branch_ref(&req.card_branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        refuse_symbolic(repo, &card_ref).await?;
        let session_head = require_head(repo, &session_ref).await?;
        let card_head = require_head(repo, &card_ref).await?;
        let expected = [
            (
                &req.expected_session_head,
                &session_head,
                &req.session_branch,
            ),
            (&req.expected_card_head, &card_head, &req.card_branch),
        ];
        for (expected, head, branch) in expected {
            if expected.as_ref().is_some_and(|e| e != head) {
                return Err(ContractError::InvalidInput(format!(
                    "'{branch}' moved since it was checked; nothing was brought in"
                )));
            }
        }
        if is_ancestor(repo, &session_head, &card_head).await? {
            return Ok(BringInOutcome::UpToDate);
        }
        let squashed = match req.author_mode {
            CommitAuthorMode::KeepAgentName => None,
            CommitAuthorMode::UseGitConfig => {
                squashed_card_head(repo, &session_head, &req.card_branch).await?
            }
        };
        let base = match &squashed {
            Some(from) if is_ancestor(repo, from, &card_head).await? => Some(from.as_str()),
            Some(_) | None => None,
        };
        let tree = match merge_tree_on(repo, base, &card_head, &session_head).await? {
            Merged::Conflict(files) => return Ok(BringInOutcome::Conflict { files }),
            Merged::Unchanged => return Ok(BringInOutcome::Unchanged),
            Merged::Tree(tree) => tree,
        };
        let message = clean_message(&req.message, &comment_marks(repo).await);
        let parents = [card_head.as_str(), session_head.as_str()];
        let commit = self.commit_tree(repo, &tree, &parents, &message).await?;
        match advance_target(repo, &card_ref, &card_head, &commit, "re-test").await? {
            None => Ok(BringInOutcome::Brought { commit }),
            Some((_, Some(files))) => Ok(BringInOutcome::InTheWay { files }),
            Some((reason, None)) => Err(ContractError::InvalidInput(reason)),
        }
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
        // target's head for later deliveries to go through. After a squash delivery the two
        // branches last met at the session tip that squash recorded, not where Git finds.
        let base = delivery_merge_base(repo, &target_head, &session_head).await?;
        let tree = match merge_tree_on(repo, base.as_deref(), &session_head, &target_head).await? {
            Merged::Conflict(files) => {
                self.set_meeting_branch(repo, &session_branch.name, &target_head, base.as_deref())
                    .await?;
                return Ok(MergeOutcome::Conflict { files });
            }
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

#[cfg(test)]
mod tests {
    use super::clean_message;

    /// A line Git could take for a comment, a patch divider or a cut line is indented, the first
    /// line too (its indent kept); other lines, and blank lines between them, stay as written.
    #[test]
    fn a_line_git_could_take_for_a_comment_or_cut_line_is_indented() {
        let marks = ["&".to_owned(), "%".to_owned()];
        let cut = "------------------------ >8 ------------------------";
        let text = format!("# Title\n\n& one\n% two\n@ {cut}\n--- three\n; four\nplain  \n\n\n");
        assert_eq!(
            clean_message(&text, &marks),
            format!("  # Title\n\n  & one\n  % two\n  @ {cut}\n  --- three\n  ; four\nplain")
        );
        assert_eq!(clean_message("\n \n", &[]), "Prometheon");
    }
}

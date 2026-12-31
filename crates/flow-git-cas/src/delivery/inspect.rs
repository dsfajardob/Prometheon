//! Read-only delivery & branch queries, branch tidying, and card branch cleanup.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    path::Path,
};

use flow_contracts::{
    APP_BRANCH_PREFIX, ChangeSetCommit, ContractError, ContractResult, UndeliveredBranch,
    card_branch_prefix_of_session_branch,
};

use super::{
    GitDeliveryDriver,
    merge::{CARD_TRAILER, holds_delivered, squashed_card_head, squashed_session_heads},
    refs::{
        app_branch_ref, busy, checked_out_at, has_open_card_worktree, is_ancestor, ref_head,
        refuse_symbolic, require_commit_ids, require_head, short_name, worktree_branches,
    },
};
use crate::{
    git_cmd::{
        GitBytes, SAFE_GIT_LEAD, git, git_bytes, git_paths, git_raw, git_raw_env, is_full_hex,
        read_only_git, safe_git_env,
    },
    worktree::{checkpoint_ref, validate_branch_ref},
};

/// The columns of a commit's subject or author's name [`GitDeliveryDriver::commits_between`]
/// reads: far more than a record keeps, so a secret near the start is masked whole before it is
/// cut.
const COMMIT_TEXT_COLUMNS: usize = 1_000;

/// The most bytes [`GitDeliveryDriver::commits_between`] reads for one commit.
const COMMIT_READ_BYTES: usize = 16 * 1024;

/// What [`GitDeliveryDriver::delete_card_branch`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardBranchDeletion {
    Deleted,
    /// The branch was already gone.
    Gone,
    /// The branch no longer points at the expected head: it was left as it is.
    Moved,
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
) -> ContractResult<BTreeSet<String>> {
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

impl GitDeliveryDriver {
    /// Whether a node's snapshot `commit` holds changes its agent left uncommitted: it is the
    /// checkpoint of a node's round (not a submit's, which commits what a shell-less agent
    /// handed in, nor the agent's own commit or where it started) and its tree differs from its
    /// parent's (an older, empty checkpoint holds nothing). Reads only.
    ///
    /// # Errors
    /// When Git cannot read the commit or its parent.
    pub async fn left_uncommitted(&self, repo: &Path, commit: &str) -> ContractResult<bool> {
        let message = git(repo, ["log", "-1", "--format=%B", commit, "--"]).await?;
        let round = checkpoint_ref(&message)
            .and_then(|r| r.rsplit_once('/'))
            .is_some_and(|(_, last)| last.starts_with("iter_"));
        if !round {
            return Ok(false);
        }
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
            && holds_delivered(repo, delivered, &head).await?
        {
            return Ok(!holds_delivered(repo, previous, &head).await?);
        }
        let format = format!(
            "--format=%P%x1d%s%x1d%(trailers:key={CARD_TRAILER},valueonly,separator=%x1f)%x1e"
        );
        // What `delivered` holds and `previous` did not, the session commits their delivery
        // squashes brought included.
        let (brought, before) = (
            squashed_session_heads(repo, delivered).await?,
            squashed_session_heads(repo, previous).await?,
        );
        let mut args = vec!["log", format.as_str(), delivered];
        args.extend(brought.iter().map(String::as_str));
        args.extend(["--not", previous]);
        args.extend(before.iter().map(String::as_str));
        args.push("--");
        let log = git(repo, args).await?;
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
        Ok(holds_delivered(repo, delivered, commit).await?
            && !holds_delivered(repo, previous, commit).await?)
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
        count
            .trim()
            .parse::<u32>()
            .map_err(|e| ContractError::Git(e.to_string()))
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
        let count = read_only_git(repo, &count, 64).await?;
        let count = String::from_utf8_lossy(&count)
            .trim()
            .parse::<u32>()
            .map_err(|e| ContractError::Git(e.to_string()))?;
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
        let count = self
            .commits_not_in(repo, (card_branch, &card_head), &heads)
            .await?;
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

    /// Skips, rather than fails on, every branch it must not delete: one outside the app's
    /// prefix, missing, not contained in the target, checked out (or rebased or bisected) in a
    /// worktree, a session branch whose card checkouts still exist, or one that moved meanwhile
    /// (each deletion is a compare-and-swap `update-ref -d`).
    pub(super) async fn tidy_branches_impl(
        &self,
        repo: &Path,
        target_branch: &str,
        branches: &[String],
        asked: bool,
    ) -> ContractResult<Vec<String>> {
        let target_ref = validate_branch_ref(target_branch)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;

        let target_head = require_head(repo, &target_ref).await?;
        let squashed = squashed_session_heads(repo, &target_head).await?;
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
            let mut delivered = is_ancestor(repo, &head, &target_head).await?;
            // A session branch whose work reached the target only as a squash keeps its full
            // history, unless the person asked: the target holds none of its commits. A card
            // branch's commits live on in the session branch.
            let kept = !asked && card_branch_prefix_of_session_branch(name).is_some();
            for tip in squashed.iter().filter(|_| !kept) {
                delivered = delivered || is_ancestor(repo, &head, tip).await?;
            }
            if full == target_ref
                || refuse_symbolic(repo, &full).await.is_err()
                || !delivered
                || busy(repo, &full, &open).await?.is_some()
                || has_open_card_worktree(name, &open)
            {
                continue;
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

    pub(super) async fn list_local_branches_impl(
        &self,
        repo: &Path,
    ) -> ContractResult<Vec<String>> {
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
    /// `rev-list --count <head> --not <target head> <squashed session tips>` per branch (the
    /// session tips the target's delivery squashes recorded), the count `tidy_branches`
    /// proves zero (`merge-base --is-ancestor`) before it deletes.
    pub(super) async fn undelivered_branches_impl(
        &self,
        repo: &Path,
        target_branch: &str,
        prefix: &str,
    ) -> ContractResult<Vec<UndeliveredBranch>> {
        let prefix = prefix.trim();
        app_branch_ref(&format!("{prefix}x"))?;
        let target_ref = validate_branch_ref(target_branch)?;
        let target_head = require_head(repo, &target_ref).await?;
        // The session tips its delivery squashes brought count as delivered.
        let squashed = squashed_session_heads(repo, &target_head).await?;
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
            let mut count = vec!["rev-list", "--count", head, "--not", &target_head];
            count.extend(squashed.iter().map(String::as_str));
            count.push("--");
            let count = read_only_git(repo, &count, 64).await?;
            let count = String::from_utf8_lossy(&count)
                .trim()
                .parse::<u32>()
                .map_err(|e| ContractError::Git(e.to_string()))?;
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
    pub(super) async fn delete_app_branches_impl(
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
                || has_open_card_worktree(name, &open)
            {
                continue;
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
                    "delivery::inspect::read_branch_file_tests::hook_commits_clear_the_environment_and_plain_git_calls_do_not",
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
        let plain = crate::git_cmd::git_raw(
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

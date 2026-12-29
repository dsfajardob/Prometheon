//! Ref validation, worktree checkout guards, compare-and-swap target advancement, and submit
//! checkpoints for [`super::GitDeliveryDriver`].

use std::{
    collections::{BTreeSet, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
};

use flow_contracts::{
    APP_BRANCH_PREFIX, CardWorktree, ContractError, ContractResult, GitSnapshot, SessionBranch,
    SessionId, WorktreeDriver, delivery::card_branch_prefix_of_session_branch, session_branch_name,
};

use super::GitDeliveryDriver;
use crate::{
    git_cmd::{
        CHECKOUT_FF_TIMEOUT, GitOut, git, git_bytes_capped, git_paths, git_raw, git_raw_below,
        git_raw_env, git_run, is_full_hex, nul_paths, read_only_raw,
    },
    worktree::validate_branch_ref,
};

/// `refs/heads/<branch>` of a branch the app owns, or an error for any other name.
pub(super) fn app_branch_ref(branch: &str) -> ContractResult<String> {
    if !branch.trim().starts_with(APP_BRANCH_PREFIX) {
        return Err(ContractError::InvalidInput(format!(
            "'{branch}' is not a branch of the app ({APP_BRANCH_PREFIX}*)"
        )));
    }
    validate_branch_ref(branch)
}

pub(super) fn short_name(full_ref: &str) -> &str {
    full_ref.strip_prefix("refs/heads/").unwrap_or(full_ref)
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
pub(super) async fn refuse_symbolic(repo: &Path, full_ref: &str) -> ContractResult<()> {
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
pub(super) async fn checked_out_at(repo: &Path, full_ref: &str) -> ContractResult<Option<String>> {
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
pub(super) async fn refuse_symbolic_or_checked_out(
    repo: &Path,
    full_ref: &str,
) -> ContractResult<()> {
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
pub(super) async fn ref_head(repo: &Path, full_ref: &str) -> ContractResult<Option<String>> {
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

pub(super) async fn is_ancestor(repo: &Path, ancestor: &str, of: &str) -> ContractResult<bool> {
    let out = git_raw(repo, ["merge-base", "--is-ancestor", ancestor, of]).await?;
    Ok(out.code == Some(0))
}

/// Refuses unless each of `ids` is a full hexadecimal id (40 or 64 characters) of a commit of
/// `repo`: a malformed one before Git starts, a tree, blob or tag id like a malformed one.
pub(super) async fn require_commit_ids(repo: &Path, ids: &[&str]) -> ContractResult<()> {
    let refused =
        || ContractError::InvalidInput("That commit id is not a full commit id.".to_owned());
    if !ids.iter().all(|id| is_full_hex(id)) {
        return Err(refused());
    }
    let peeled: Vec<String> = ids.iter().map(|id| format!("{id}^{{commit}}")).collect();
    // `--revs-only`: a name that is not a commit is left out, never looked up as a file.
    let mut args = Vec::with_capacity(2 + peeled.len());
    args.extend(["rev-parse", "--revs-only"]);
    args.extend(peeled.iter().map(String::as_str));
    let out = read_only_raw(repo, &args, 1024).await?;
    let found = String::from_utf8_lossy(&out.stdout);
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
pub(super) async fn holds(repo: &Path, tip: &str, commit: &str) -> ContractResult<bool> {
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

/// The checkout of `repo` (any worktree) that has `full_ref` open, if one does; `Err` with the
/// reason when the branch must not be written now: a worktree is rebasing or bisecting it, or
/// a locked worktree whose folder is gone (a removable disk) has it open.
pub(super) async fn open_checkout(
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
pub(super) async fn in_the_way(
    checkout: &Path,
    old: &str,
    new: &str,
) -> ContractResult<Vec<String>> {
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
    let mut dirty: HashSet<String> = git_paths(checkout, &[&diff[..], &[old, "--"]].concat())
        .await?
        .into_iter()
        .collect();
    dirty.extend(git_paths(checkout, &[&diff[..], &["--cached", old, "--"]].concat()).await?);

    let mut files = BTreeSet::new();
    files.extend(changed.into_iter().filter(|path| dirty.contains(path)));
    // Untracked and ignored files at added paths, asked of Git: a file system that ignores
    // case would otherwise report the old name of a case-only rename.
    files.extend(untracked(checkout, &added).await?);
    // A file where an added path needs a folder (`out.log` for `out.log/f.txt`).
    let folder_set: BTreeSet<String> = added
        .iter()
        .flat_map(|path| {
            path.match_indices('/')
                .map(|(end, _)| path[..end].to_owned())
        })
        .collect();
    let folder_list: Vec<String> = folder_set.iter().cloned().collect();
    files.extend(
        untracked(checkout, &folder_list)
            .await?
            .into_iter()
            .filter(|path| folder_set.contains(path)),
    );
    Ok(files.into_iter().collect())
}

/// The untracked and ignored files in `checkout` that `paths` match.
async fn untracked(checkout: &Path, paths: &[String]) -> ContractResult<Vec<String>> {
    let literal = [("GIT_LITERAL_PATHSPECS", Some(OsStr::new("1")))];
    let mut files = Vec::new();
    for chunk in paths.chunks(500) {
        let mut args = Vec::with_capacity(5 + chunk.len());
        args.extend(["ls-files", "-z", "--others", "--directory", "--"]);
        args.extend(chunk.iter().map(String::as_str));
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

/// Whether `name` is a session branch whose card branches still have an open worktree.
pub(super) fn has_open_card_worktree(name: &str, open: &[String]) -> bool {
    let Some(cards) = card_branch_prefix_of_session_branch(name) else {
        return false;
    };
    let cards = format!("refs/heads/{cards}");
    open.iter().any(|branch| branch.starts_with(&cards))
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

/// Why `full_ref` cannot be written now: a symbolic ref, or busy as [`busy`] says.
pub(super) async fn unwritable(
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

/// Moves the user's branch `target_ref` from `old` to `new` as `DeliverRequest` describes:
/// `merge --ff-only` in the checkout that has it open, else a compare-and-swap `update-ref`.
/// `None` when it moved; else why nothing changed and the files in the way. `action` names
/// what to do again (`deliver`). A target that is a symbolic ref is refused: writing through
/// it would move the branch it points at without the checkout that may have that one open.
pub(super) async fn advance_target(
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

impl GitDeliveryDriver {
    pub(super) async fn ensure_session_branch_impl(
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
    pub(super) async fn ensure_session_branch_at_impl(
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

    pub(super) async fn card_worktree_impl(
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

    pub(super) async fn remove_card_worktree_impl(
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
}

//! Taking a delivery back (UNDO-01).
//!
//! A take-back never rewrites history: one revert commit on the target branch, built in memory
//! (`git merge-tree --merge-base`, then `git commit-tree` as the repository's identity) and
//! written as `deliver` writes it ([`advance_target`]), and the same revert on the session
//! branch by a compare-and-swap `update-ref --no-deref`. Both are computed and checked before
//! either ref moves. Both reverts also take one shared base commit as their second parent
//! ([`shared_base`]): without it the two branches would still meet at the delivered session
//! commit, and the next delivery would keep the revert's removal even of work redone since.
//! What blocks it is decided by the pure rules of `flow_engine::session_engine::take_back`;
//! this code only gathers the facts and acts.

use std::{collections::BTreeMap, ffi::OsStr, path::Path, sync::Arc};

use flow_contracts::{
    ContractError, ContractResult, DiffFileStat, DiffFileStatus, TakeBackBlocked, TakeBackOutcome,
    TakeBackPreview, TakeBackRequest,
};
use flow_engine::session_engine::take_back::{TakeBackFacts, take_back_blocked};
use tokio::sync::Mutex;

use super::{
    GitDeliveryDriver,
    merge::{
        Merged, delivery_merge_base, merge_tree, merge_tree_on, missing_identity,
        squash_session_head,
    },
    refs::{
        advance_target, app_branch_ref, in_the_way, is_ancestor, open_checkout, ref_head,
        unwritable, worktree_branches,
    },
};
use crate::{
    git_cmd::{GitOut, git, git_raw_env},
    identity::IdentityEnv,
    worktree::validate_branch_ref,
};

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

    pub(super) async fn preview_take_back_impl(
        &self,
        req: &TakeBackRequest,
    ) -> ContractResult<TakeBackPreview> {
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
    pub(super) async fn take_back_impl(
        &self,
        req: &TakeBackRequest,
    ) -> ContractResult<TakeBackOutcome> {
        let Some(lock) = self.take_back_lock(req).await? else {
            return take_back_now(req, false, &self.identity_env).await;
        };
        let _guard = lock.lock().await;
        let is_git_repo = own_repo(&req.record.repo).await?;
        take_back_now(req, is_git_repo, &self.identity_env).await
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
/// holds it (a fast-forward, or a merge delivery the session brought in since), the second
/// parent of a merge delivery when the session branch holds that, or the session tip a
/// delivery squash recorded (its `Prometheon-Session-Head` trailer) when the session branch
/// holds it. `None` for an older squash without that trailer: the two branches never met at a
/// session commit, so they still meet where they did before.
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
    match (parents.next(), parents.next(), parents.next()) {
        (Some(first), Some(second), None)
            if first == previous && is_ancestor(repo, second, session_head).await? =>
        {
            return Ok(Some(second.to_owned()));
        }
        (Some(first), None, None) if first == previous => {
            if let Some(tip) = squash_session_head(repo, delivered).await?
                && is_ancestor(repo, &tip, session_head).await?
            {
                return Ok(Some(tip));
            }
        }
        _ => {}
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
    let tree_of = |commit: &str| format!("{commit}^{{tree}}");
    // After an earlier squash delivery the code before this one is where the session's work
    // last reached the target (the session tip that squash recorded): Git's merge base is from
    // before the first delivery.
    if let Some(last) = delivery_merge_base(repo, previous, &brought).await? {
        let tree = git(repo, ["rev-parse", "--verify", tree_of(&last).as_str()]).await?;
        let message = format!(
            "Take back {}: the delivered work removed",
            record.delivery_id.as_str()
        );
        let made = commit_as(repo, &tree, &[brought.as_str()], &message, env).await?;
        return Ok(made.map(Some));
    }
    // After the target was brought into the session, the two may have several merge bases:
    // the code before the delivery is then their merge.
    let found = git_ceiled(repo, &["merge-base", "--all", previous, brought.as_str()]).await?;
    let bases: Vec<&str> = found
        .stdout
        .lines()
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .collect();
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

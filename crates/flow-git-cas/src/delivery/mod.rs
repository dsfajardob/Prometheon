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

mod inspect;
mod merge;
mod refs;
mod take_back;

use std::{collections::BTreeMap, path::Path, sync::Arc};

use async_trait::async_trait;
use flow_contracts::{
    BringInOutcome, BringSessionInRequest, CardWorktree, ContractError, ContractResult,
    DeliverRequest, DeliveryDriver, DeliveryOutcome, DiffSummary, GitIdentityReading,
    MergeCardRequest, MergeOutcome, SessionBranch, SessionId, TakeBackOutcome, TakeBackPreview,
    TakeBackRequest, UndeliveredBranch,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::identity::{IdentityEnv, read_global_identity_in, read_identity_in};
use crate::worktree::SharedRepoLocks;

pub use crate::git_cmd::{GitOut, git_raw_below};
pub use inspect::{CardBranchDeletion, branch_changed_paths, read_branch_file};
pub use merge::squashed_card_head;
pub use refs::{commit_on_submit, ensure_card_checkout};

pub(crate) use merge::missing_identity;
pub(crate) use refs::{busy, common_dir, require_head, worktree_branches};

/// [`DeliveryDriver`] over the local `git` CLI. Shares its per-repository locks with
/// [`crate::GitWorktreeDriver`] so ref writes of both never interleave.
#[derive(Clone)]
pub struct GitDeliveryDriver {
    repo_locks: SharedRepoLocks,
    identity_env: IdentityEnv,
    hook_env: Option<Vec<String>>,
}

impl GitDeliveryDriver {
    /// [`DeliveryDriver::tidy_branches`], which keeps a session branch whose work reached the
    /// target only as a squash (its history is nowhere else); with `asked` (the person asked
    /// for this tidy-up) such a branch is deleted too.
    ///
    /// # Errors
    /// When Git cannot read or delete the branches.
    pub async fn tidy_branches_asked(
        &self,
        repo: &Path,
        target_branch: &str,
        branches: &[String],
        asked: bool,
    ) -> ContractResult<Vec<String>> {
        self.tidy_branches_impl(repo, target_branch, branches, asked)
            .await
    }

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
            None => Err(merge::missing_identity_error(repo)),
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
        merge::commit_tree(repo, &self.identity_env, tree, parents, message).await
    }

    pub(super) async fn repo_lock(&self, repo: &Path) -> ContractResult<Arc<Mutex<()>>> {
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
        self.ensure_session_branch_impl(repo, session_id, base_branch, known)
            .await
    }

    async fn ensure_session_branch_at(
        &self,
        repo: &Path,
        session_id: &SessionId,
        base_commit: &str,
        known: Option<&str>,
    ) -> ContractResult<SessionBranch> {
        self.ensure_session_branch_at_impl(repo, session_id, base_commit, known)
            .await
    }

    async fn card_worktree(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        branch: &str,
        dest: &Path,
        own_branch: bool,
    ) -> ContractResult<CardWorktree> {
        self.card_worktree_impl(repo, session_branch, branch, dest, own_branch)
            .await
    }

    async fn remove_card_worktree(
        &self,
        repo: &Path,
        worktree: &CardWorktree,
    ) -> ContractResult<()> {
        self.remove_card_worktree_impl(repo, worktree).await
    }

    async fn diff(&self, _repo: &Path, _base: &str, _head: &str) -> ContractResult<DiffSummary> {
        unsupported("summarize diffs")
    }

    async fn merge_card(&self, req: &MergeCardRequest) -> ContractResult<MergeOutcome> {
        self.merge_card_impl(req).await
    }

    async fn bring_session_in(
        &self,
        req: &BringSessionInRequest,
    ) -> ContractResult<BringInOutcome> {
        self.bring_session_in_impl(req).await
    }

    async fn deliver(&self, req: &DeliverRequest) -> ContractResult<DeliveryOutcome> {
        self.deliver_impl(req).await
    }

    async fn bring_target_in(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        message: &str,
    ) -> ContractResult<MergeOutcome> {
        self.bring_target_in_impl(repo, session_branch, message)
            .await
    }

    async fn tidy_branches(
        &self,
        repo: &Path,
        target_branch: &str,
        branches: &[String],
    ) -> ContractResult<Vec<String>> {
        self.tidy_branches_impl(repo, target_branch, branches, false)
            .await
    }

    async fn list_local_branches(&self, repo: &Path) -> ContractResult<Vec<String>> {
        self.list_local_branches_impl(repo).await
    }

    async fn undelivered_branches(
        &self,
        repo: &Path,
        target_branch: &str,
        prefix: &str,
    ) -> ContractResult<Vec<UndeliveredBranch>> {
        self.undelivered_branches_impl(repo, target_branch, prefix)
            .await
    }

    async fn delete_app_branches(
        &self,
        repo: &Path,
        branches: &[String],
    ) -> ContractResult<Vec<String>> {
        self.delete_app_branches_impl(repo, branches).await
    }

    async fn preview_take_back(&self, req: &TakeBackRequest) -> ContractResult<TakeBackPreview> {
        self.preview_take_back_impl(req).await
    }

    async fn take_back(&self, req: &TakeBackRequest) -> ContractResult<TakeBackOutcome> {
        self.take_back_impl(req).await
    }

    async fn commit_documents_to_session_branch(
        &self,
        repo: &Path,
        session_branch: &SessionBranch,
        documents: &BTreeMap<String, Vec<u8>>,
        message: &str,
    ) -> ContractResult<Option<String>> {
        let session_ref = refs::app_branch_ref(&session_branch.name)?;
        let lock = self.repo_lock(repo).await?;
        let _guard = lock.lock().await;
        refs::refuse_symbolic(repo, &session_ref).await?;
        let env = &self.identity_env;
        let hook_env = self.hook_env.as_deref();
        crate::documents::commit_documents(repo, &session_ref, documents, message, env, hook_env)
            .await
    }
}

//! Host-native Git worktree driver, ref validation, checkout lifecycle, and snapshot merging.

mod checkout;
mod merge;
mod refs;

use std::{
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetStore, ContractResult, GitSnapshot, NodeId, RunId, WorktreeDriver, WorktreeMergeOutcome,
    WorktreeOptions,
};
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::{identity::IdentityEnv, leases::init_worktree_leases_schema};

pub(crate) use refs::validate_branch_ref;
pub use refs::{
    CHECKPOINT_SUBJECT, CHECKPOINT_TRAILER, GitWorkspaceInfo, checkpoint_message, checkpoint_ref,
    ensure_workspace_git_exclude, parse_producer_node_from_ref, probe_git_workspace,
    validate_hidden_ref,
};

/// Default worktree lease time-to-live (1 hour in milliseconds).
pub const DEFAULT_LEASE_TTL_MS: u64 = 3_600_000;

/// Shared per-repository async lock map so multiple workspace drivers never run concurrent
/// mutating Git operations against the same `.git` common directory.
pub type SharedRepoLocks = Arc<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>>;

/// Host-native Git worktree driver with per-repository locking, crash-safe SQLite lease tracking,
/// and detached hidden-ref checkpoints (`refs/flows/{run_id}/{node_id}/iter_{n}`).
pub struct GitWorktreeDriver {
    pool: SqlitePool,
    asset_store: Arc<dyn AssetStore>,
    lease_ttl_ms: u64,
    repo_locks: SharedRepoLocks,
    worktree_options: Arc<Mutex<HashMap<PathBuf, WorktreeOptions>>>,
    /// The Git configuration of its snapshot commits and merges.
    identity_env: IdentityEnv,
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
            worktree_options: Arc::new(Mutex::new(HashMap::new())),
            identity_env: IdentityEnv::Process,
        }
    }

    /// The same driver committing and merging with the configuration `env` names, never with
    /// an identity from the daemon's environment.
    #[must_use]
    pub fn with_identity_env(mut self, env: IdentityEnv) -> Self {
        self.identity_env = env;
        self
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
        self.acquire_worktree_with_options(
            run_id,
            node_id,
            base,
            dest,
            exclusive_handoff,
            &WorktreeOptions::default(),
        )
        .await
    }

    async fn acquire_worktree_with_options(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base: &GitSnapshot,
        dest: &Path,
        exclusive_handoff: bool,
        options: &WorktreeOptions,
    ) -> ContractResult<PathBuf> {
        self.acquire_worktree_with_options_impl(
            run_id,
            node_id,
            base,
            dest,
            exclusive_handoff,
            options,
        )
        .await
    }

    async fn checkpoint(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<GitSnapshot> {
        self.checkpoint_impl(worktree, hidden_ref).await
    }

    async fn rollback(&self, worktree: &Path, hidden_ref: &str) -> ContractResult<()> {
        self.rollback_impl(worktree, hidden_ref).await
    }

    async fn release(&self, run_id: &RunId, node_id: &NodeId) -> ContractResult<()> {
        self.release_impl(run_id, node_id).await
    }

    async fn prune_expired_leases(&self) -> ContractResult<()> {
        self.prune_expired_leases_impl().await
    }

    async fn merge_snapshot(
        &self,
        worktree: &Path,
        other: &GitSnapshot,
    ) -> ContractResult<WorktreeMergeOutcome> {
        self.merge_snapshot_impl(worktree, other).await
    }

    async fn publish_branch(
        &self,
        workspace_root: &Path,
        branch_name: &str,
        commit_sha: &str,
    ) -> ContractResult<()> {
        self.publish_branch_impl(workspace_root, branch_name, commit_sha)
            .await
    }

    async fn delete_branch(
        &self,
        workspace_root: &Path,
        branch_name: &str,
        expected_commit_sha: &str,
    ) -> ContractResult<()> {
        self.delete_branch_impl(workspace_root, branch_name, expected_commit_sha)
            .await
    }

    async fn head_differs_from(
        &self,
        worktree: &Path,
        commit: &str,
    ) -> ContractResult<Option<bool>> {
        self.head_differs_from_impl(worktree, commit).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cas::FsAssetStore,
        git_cmd::{run_git_checked as run_git, run_git_stdout_trimmed},
    };
    use flow_contracts::{ContractError, WorkspacePaths};
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
    use tempfile::TempDir;

    /// A patch against a start commit keeps the commits made on top of it, and applied from a
    /// subfolder of another checkout it still writes the paths outside that subfolder.
    #[tokio::test]
    async fn a_start_commit_patch_keeps_commits_and_applies_outside_the_subfolder()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let (repo, other) = (tmp.path().join("repo"), tmp.path().join("other"));
        tokio::fs::create_dir_all(repo.join("out")).await?;
        run_git(&repo, ["init", "-q"]).await?;
        let commit = [
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ];
        let commit = [&commit[..], &["commit", "-qm"]].concat();
        run_git(&repo, [&commit[..], &["init", "--allow-empty"]].concat()).await?;
        let base = run_git_stdout_trimmed(&repo, ["rev-parse", "HEAD"]).await?;
        let pin = base.as_str();
        let wt = other.to_string_lossy().into_owned();
        run_git(
            &repo,
            ["worktree", "add", "-q", "--detach", wt.as_str(), pin],
        )
        .await?;
        tokio::fs::write(repo.join("committed.txt"), "c").await?;
        run_git(&repo, ["add", "committed.txt"]).await?;
        run_git(&repo, [&commit[..], &["work"]].concat()).await?;
        tokio::fs::write(repo.join("outside.txt"), "o").await?;
        let patch = GitWorktreeDriver::patch_since(&repo, pin).await?;
        let file = tmp.path().join("cut.patch");
        tokio::fs::write(&file, patch.ok_or("no patch")?).await?;
        tokio::fs::create_dir_all(other.join("out")).await?;
        GitWorktreeDriver::apply_patch(&other.join("out"), &file).await?;
        assert!(other.join("committed.txt").is_file());
        assert!(other.join("outside.txt").is_file());
        let again = GitWorktreeDriver::apply_patch(&other, &file).await;
        assert!(matches!(again, Err(ContractError::Git(msg)) if msg.contains("already exists")));
        Ok(())
    }

    #[tokio::test]
    async fn subfolders_and_linked_worktree_share_lock_key_and_preserve_linked_workspace_root()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let main_repo = tmp.path().join("main-repo");
        let linked_wt = tmp.path().join("linked-wt");
        tokio::fs::create_dir_all(main_repo.join("apps/a")).await?;
        tokio::fs::create_dir_all(main_repo.join("apps/b")).await?;

        run_git(&main_repo, ["init", "-b", "main"]).await?;
        tokio::fs::write(main_repo.join("apps/a/a.txt"), "a").await?;
        tokio::fs::write(main_repo.join("apps/b/b.txt"), "b").await?;
        run_git(&main_repo, ["add", "-A"]).await?;
        run_git(
            &main_repo,
            [
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@local",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "init",
            ],
        )
        .await?;
        run_git(
            &main_repo,
            [
                "worktree",
                "add",
                "-b",
                "linked-branch",
                &linked_wt.to_string_lossy(),
                "HEAD",
            ],
        )
        .await?;

        let info_a = probe_git_workspace(&main_repo.join("apps/a"))
            .await
            .ok_or("expected git info for apps/a")?;
        let info_b = probe_git_workspace(&main_repo.join("apps/b"))
            .await
            .ok_or("expected git info for apps/b")?;
        let info_linked = probe_git_workspace(&linked_wt)
            .await
            .ok_or("expected git info for linked worktree")?;
        assert_eq!(info_a.common_dir, info_b.common_dir);
        assert_eq!(info_a.common_dir, info_linked.common_dir);

        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(tmp.path().join("leases.db"))
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal),
            )
            .await?;
        let ws_paths = WorkspacePaths::of(&linked_wt);
        let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws_paths.assets));
        let driver = GitWorktreeDriver::new(pool, store);
        driver.init_schema().await?;

        let lock_a = driver.repo_lock(&info_a.common_dir).await;
        let lock_b = driver.repo_lock(&info_b.common_dir).await;
        let lock_linked = driver.repo_lock(&info_linked.common_dir).await;
        assert!(Arc::ptr_eq(&lock_a, &lock_b));
        assert!(Arc::ptr_eq(&lock_a, &lock_linked));
        assert_eq!(driver.repo_locks.lock().await.len(), 1);

        // Checkpoint from a workspace that is itself a linked worktree keeps the linked worktree
        // as snapshot.repo_root so downstream steps acquire cleanly.
        let run_id = RunId::from("run_linked");
        let n1 = NodeId::from("step1");
        let n2 = NodeId::from("step2");
        let base = GitSnapshot {
            repo_root: linked_wt.clone(),
            commit_sha: info_linked.head_commit,
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        };
        let dest1 = ws_paths.run_worktree(&run_id, &n1).ok_or("dest1")?;
        let wt1 = driver.acquire(&run_id, &n1, &base, &dest1, false).await?;
        tokio::fs::write(wt1.join("from_step1.txt"), "linked-ok").await?;
        let mut snap1 = driver
            .checkpoint(&wt1, "refs/flows/run_linked/step1/iter_1")
            .await?;
        snap1.repo_root = linked_wt.clone();

        let dest2 = ws_paths.run_worktree(&run_id, &n2).ok_or("dest2")?;
        let wt2 = driver.acquire(&run_id, &n2, &snap1, &dest2, false).await?;
        assert_eq!(
            tokio::fs::read_to_string(wt2.join("from_step1.txt")).await?,
            "linked-ok"
        );

        // Publishing refuses an existing branch and leaves it unchanged; delete_branch removes
        // only a branch still at the expected commit.
        driver
            .publish_branch(&linked_wt, "prometheon/test-branch", &snap1.commit_sha)
            .await?;
        let dup_err = driver
            .publish_branch(&linked_wt, "prometheon/test-branch", &base.commit_sha)
            .await
            .err()
            .ok_or("expected duplicate publish_branch to fail")?;
        assert!(
            dup_err.to_string().contains("prometheon/test-branch"),
            "error must name branch: {dup_err}"
        );
        let tip = run_git_stdout_trimmed(
            &main_repo,
            ["rev-parse", "refs/heads/prometheon/test-branch"],
        )
        .await?;
        assert_eq!(tip, snap1.commit_sha);
        driver
            .delete_branch(&linked_wt, "prometheon/test-branch", &snap1.commit_sha)
            .await?;
        assert!(
            run_git(
                &main_repo,
                ["rev-parse", "--verify", "refs/heads/prometheon/test-branch"]
            )
            .await
            .is_err()
        );

        driver.release(&run_id, &n1).await?;
        driver.release(&run_id, &n2).await?;
        Ok(())
    }
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    error::Error,
    path::{Path, PathBuf},
    sync::Arc,
};

use flow_contracts::{
    AssetKind, AssetStore, Blake3Hash, ContractError, GitSnapshot, NodeId, RunId, WorkspacePaths,
    WorktreeDriver,
};
use flow_git_cas::{
    FsAssetStore, GitWorktreeDriver, WorktreeLease, get_lease, init_worktree_leases_schema,
    list_expired_leases, list_leases_for_run, now_unix_ms, parse_producer_node_from_ref,
    sanitize_path_segment, upsert_lease, validate_blake3_hash, validate_hidden_ref,
};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};
use tempfile::TempDir;
use tokio::{io::AsyncReadExt, process::Command};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

async fn run_git_test(repo: &Path, args: &[&str]) -> TestResult<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .env_remove("GIT_COMMON_DIR")
        .output()
        .await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "git {:?} in {} failed: stderr='{}' stdout='{}'",
            args,
            repo.display(),
            stderr.trim(),
            stdout.trim()
        )
        .into());
    }

    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

async fn init_temp_git_repo(repo_dir: &Path) -> TestResult<GitSnapshot> {
    tokio::fs::create_dir_all(repo_dir.join("src")).await?;

    run_git_test(repo_dir, &["init", "-b", "main"]).await?;
    run_git_test(repo_dir, &["config", "user.name", "Test Author"]).await?;
    run_git_test(repo_dir, &["config", "user.email", "test@local"]).await?;
    run_git_test(repo_dir, &["config", "commit.gpgsign", "false"]).await?;

    tokio::fs::write(
        repo_dir.join("src/lib.rs"),
        "pub fn value() -> i32 {\n    0\n}\n",
    )
    .await?;

    run_git_test(repo_dir, &["add", "-A"]).await?;
    run_git_test(repo_dir, &["commit", "--no-verify", "-m", "initial commit"]).await?;
    let head_sha = run_git_test(repo_dir, &["rev-parse", "HEAD"]).await?;

    Ok(GitSnapshot {
        repo_root: repo_dir.to_path_buf(),
        commit_sha: head_sha,
        hidden_ref: String::new(),
        diff_asset: None,
    })
}

async fn create_wal_sqlite_pool(db_path: &Path) -> TestResult<SqlitePool> {
    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal);
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(opts)
        .await?;
    init_worktree_leases_schema(&pool).await?;
    Ok(pool)
}

#[tokio::test]
async fn cas_put_dedup_readonly_open_materialize_and_validation() -> TestResult {
    let data_dir = TempDir::new()?;
    let store = FsAssetStore::new(data_dir.path());
    let producer = NodeId::from("producer_node");

    let payload = b"immutable content-addressed payload\nline two\n";
    let src_dir = TempDir::new()?;
    let src_file = src_dir.path().join("report.txt");
    tokio::fs::write(&src_file, payload).await?;

    let handle_file = store
        .put_file(&src_file, AssetKind::Text, "text/plain", &producer)
        .await?;
    let handle_bytes = store
        .put_bytes(payload, "report.txt", AssetKind::Text, "text/plain", &producer)
        .await?;

    assert_eq!(handle_file.hash, handle_bytes.hash);
    assert_eq!(handle_file.size_bytes, u64::try_from(payload.len())?);
    assert_eq!(handle_file.filename, "report.txt");
    assert_eq!(handle_file.producer_node, producer);

    // Concurrent identical put_bytes must deduplicate cleanly with no staging leaks.
    let (c1, c2, c3) = tokio::join!(
        store.put_bytes(payload, "a.txt", AssetKind::Text, "text/plain", &producer),
        store.put_bytes(payload, "b.txt", AssetKind::Text, "text/plain", &producer),
        store.put_file(&src_file, AssetKind::Text, "text/plain", &producer),
    );
    assert_eq!(c1?.hash, handle_file.hash);
    assert_eq!(c2?.hash, handle_file.hash);
    assert_eq!(c3?.hash, handle_file.hash);

    // Verify sharded blob path layout: {data_dir}/cas/blobs/{h[0..2]}/{h[2..4]}/{hash}
    let blob_path = store.blob_path(&handle_file.hash)?;
    let hash_str = handle_file.hash.as_str();
    let expected_path = data_dir
        .path()
        .join("cas")
        .join("blobs")
        .join(&hash_str[0..2])
        .join(&hash_str[2..4])
        .join(hash_str);
    assert_eq!(blob_path, expected_path);
    assert!(blob_path.is_file());

    // Staging tmp directory should contain zero leftover temp files.
    let tmp_dir = data_dir.path().join("cas").join("tmp");
    if tokio::fs::try_exists(&tmp_dir).await? {
        let mut entries = tokio::fs::read_dir(&tmp_dir).await?;
        assert!(entries.next_entry().await?.is_none());
    }

    // Verify read-only 0444 permissions on Unix and readonly flag everywhere.
    let blob_meta = tokio::fs::metadata(&blob_path).await?;
    assert!(blob_meta.permissions().readonly());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(blob_meta.permissions().mode() & 0o777, 0o444);
    }

    // Verify open_read streams exact payload.
    let mut reader = store.open_read(&handle_file.hash).await?;
    let mut read_back = Vec::new();
    reader.read_to_end(&mut read_back).await?;
    assert_eq!(read_back, payload);

    // Verify invalid / traversal hash rejection across all operations.
    let bad_hashes = [
        "",
        "short",
        "../etc/passwd",
        "../../blobs/00/00/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde/",
    ];
    for bad in bad_hashes {
        let h = Blake3Hash::from(bad);
        assert!(matches!(
            validate_blake3_hash(&h),
            Err(ContractError::InvalidInput(_))
        ));
        assert!(matches!(
            store.blob_path(&h),
            Err(ContractError::InvalidInput(_))
        ));
        assert!(matches!(
            store.open_read(&h).await,
            Err(ContractError::InvalidInput(_))
        ));
        assert!(matches!(
            store
                .materialize(&h, &src_dir.path().join("never.txt"))
                .await,
            Err(ContractError::InvalidInput(_))
        ));
    }

    // Missing valid hash returns Cas error.
    let missing = Blake3Hash::from("0".repeat(64));
    assert!(matches!(
        store.blob_path(&missing),
        Err(ContractError::Cas(_))
    ));
    assert!(matches!(
        store.open_read(&missing).await,
        Err(ContractError::Cas(_))
    ));

    // Verify materialize creates a writable CoW/copied file without mutating the read-only blob.
    let dest = src_dir.path().join("nested/materialized/output.txt");
    store.materialize(&handle_file.hash, &dest).await?;
    assert_eq!(tokio::fs::read(&dest).await?, payload);

    let dest_meta = tokio::fs::metadata(&dest).await?;
    assert!(!dest_meta.permissions().readonly());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(dest_meta.permissions().mode() & 0o777, 0o644);
    }

    // Mutate the materialized copy and verify the CAS blob stays untouched and read-only.
    tokio::fs::write(&dest, b"mutated downstream copy").await?;
    assert_eq!(tokio::fs::read(&blob_path).await?, payload);
    let blob_meta_after = tokio::fs::metadata(&blob_path).await?;
    assert!(blob_meta_after.permissions().readonly());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(blob_meta_after.permissions().mode() & 0o777, 0o444);
    }

    // Re-materialization over an existing read-only destination succeeds cleanly.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o444)).await?;
    }
    store.materialize(&handle_file.hash, &dest).await?;
    assert_eq!(tokio::fs::read(&dest).await?, payload);

    // Multi-chunk streaming put_file (> 64 KiB buffer) computes exact digest and preserves content.
    let large_payload: Vec<u8> = (0..200_000_usize)
        .map(|i| u8::try_from(i % 251).unwrap_or(0))
        .collect();
    let large_file = src_dir.path().join("model.glb");
    tokio::fs::write(&large_file, &large_payload).await?;
    let large_handle = store
        .put_file(&large_file, AssetKind::Model3d, "model/gltf-binary", &producer)
        .await?;
    assert_eq!(
        large_handle.hash.as_str(),
        blake3::hash(&large_payload).to_hex().as_str()
    );
    assert_eq!(large_handle.size_bytes, 200_000);
    let mut large_reader = store.open_read(&large_handle.hash).await?;
    let mut streamed = Vec::new();
    large_reader.read_to_end(&mut streamed).await?;
    assert_eq!(streamed, large_payload);

    Ok(())
}

#[tokio::test]
async fn parallel_worktree_isolation_and_hidden_ref_checkpoints() -> TestResult {
    let data_dir = TempDir::new()?;
    let repo_dir = TempDir::new()?;
    let base_snapshot = init_temp_git_repo(repo_dir.path()).await?;

    let pool = create_wal_sqlite_pool(&data_dir.path().join("flow.db")).await?;
    let store = Arc::new(FsAssetStore::new(data_dir.path()));
    let driver = Arc::new(GitWorktreeDriver::new(
        data_dir.path().to_path_buf(),
        pool.clone(),
        Arc::clone(&store) as Arc<dyn AssetStore>,
    ));

    let run_id = RunId::from("run1");
    let node_a = NodeId::from("branch_a");
    let node_b = NodeId::from("branch_b");

    let ws_paths = WorkspacePaths::of(repo_dir.path());
    let dest_a = ws_paths
        .run_worktree(&run_id, &node_a)
        .ok_or("invalid worktree path for branch_a")?;
    let dest_b = ws_paths
        .run_worktree(&run_id, &node_b)
        .ok_or("invalid worktree path for branch_b")?;
    let dest_a_reuse = dest_a.clone();

    let driver_a = Arc::clone(&driver);
    let driver_b = Arc::clone(&driver);
    let base_a = base_snapshot.clone();
    let base_b = base_snapshot.clone();
    let run_a = run_id.clone();
    let run_b = run_id.clone();
    let id_a = node_a.clone();
    let id_b = node_b.clone();

    let task_a = async move {
        let wt = driver_a
            .acquire(&run_a, &id_a, &base_a, &dest_a, false)
            .await?;
        tokio::fs::write(
            wt.join("src/lib.rs"),
            "pub fn value() -> i32 {\n    101\n}\n",
        )
        .await?;
        let snap = driver_a
            .checkpoint(&wt, "refs/flows/run1/branch_a/iter_1")
            .await?;
        Ok::<(PathBuf, GitSnapshot), Box<dyn Error>>((wt, snap))
    };

    let task_b = async move {
        let wt = driver_b
            .acquire(&run_b, &id_b, &base_b, &dest_b, false)
            .await?;
        tokio::fs::write(
            wt.join("src/lib.rs"),
            "pub fn value() -> i32 {\n    202\n}\n",
        )
        .await?;
        let snap = driver_b
            .checkpoint(&wt, "refs/flows/run1/branch_b/iter_1")
            .await?;
        Ok::<(PathBuf, GitSnapshot), Box<dyn Error>>((wt, snap))
    };

    let (res_a, res_b) = tokio::join!(task_a, task_b);
    let (wt_a, snap_a) = res_a?;
    let (wt_b, snap_b) = res_b?;

    assert_ne!(wt_a, wt_b);
    assert_ne!(snap_a.commit_sha, snap_b.commit_sha);
    assert_eq!(snap_a.hidden_ref, "refs/flows/run1/branch_a/iter_1");
    assert_eq!(snap_b.hidden_ref, "refs/flows/run1/branch_b/iter_1");

    // Both hidden refs must exist in the source repo and resolve to the reported commits.
    let resolved_a = run_git_test(
        repo_dir.path(),
        &["rev-parse", "--verify", "refs/flows/run1/branch_a/iter_1"],
    )
    .await?;
    let resolved_b = run_git_test(
        repo_dir.path(),
        &["rev-parse", "--verify", "refs/flows/run1/branch_b/iter_1"],
    )
    .await?;
    assert_eq!(resolved_a, snap_a.commit_sha);
    assert_eq!(resolved_b, snap_b.commit_sha);

    // Both snapshots must have persisted distinct diff assets in CAS attributed to their nodes.
    let Some(diff_a) = snap_a.diff_asset.as_ref() else {
        return Err("expected branch_a diff_asset to be present".into());
    };
    let Some(diff_b) = snap_b.diff_asset.as_ref() else {
        return Err("expected branch_b diff_asset to be present".into());
    };
    assert_eq!(diff_a.producer_node, node_a);
    assert_eq!(diff_b.producer_node, node_b);
    assert_eq!(diff_a.filename, "diff.patch");
    assert_eq!(diff_a.mime, "text/x-diff");
    assert_ne!(diff_a.hash, diff_b.hash);

    let diff_a_text = tokio::fs::read_to_string(store.blob_path(&diff_a.hash)?).await?;
    let diff_b_text = tokio::fs::read_to_string(store.blob_path(&diff_b.hash)?).await?;
    assert!(diff_a_text.contains("+    101"));
    assert!(diff_b_text.contains("+    202"));

    // Source repository branches and working tree MUST remain completely untouched.
    let branches =
        run_git_test(repo_dir.path(), &["branch", "--format=%(refname:short)"]).await?;
    assert_eq!(branches, "main");
    let source_head = run_git_test(repo_dir.path(), &["rev-parse", "HEAD"]).await?;
    assert_eq!(source_head, base_snapshot.commit_sha);
    let source_lib = tokio::fs::read_to_string(repo_dir.path().join("src/lib.rs")).await?;
    assert_eq!(source_lib, "pub fn value() -> i32 {\n    0\n}\n");

    // Exclusive handoff reuses the existing worktree in-place and refreshes lease expiration.
    let Some(before_lease) = get_lease(&pool, &run_id, &node_a).await? else {
        return Err("expected lease for branch_a".into());
    };
    let expired_hand = WorktreeLease {
        expires_at_ms: before_lease.created_at_ms,
        ..before_lease.clone()
    };
    upsert_lease(&pool, &expired_hand).await?;

    let reused = driver
        .acquire(&run_id, &node_a, &base_snapshot, &dest_a_reuse, true)
        .await?;
    assert_eq!(reused, wt_a);
    assert_eq!(
        tokio::fs::read_to_string(reused.join("src/lib.rs")).await?,
        "pub fn value() -> i32 {\n    101\n}\n"
    );
    let Some(after_lease) = get_lease(&pool, &run_id, &node_a).await? else {
        return Err("expected refreshed lease for branch_a".into());
    };
    assert!(after_lease.expires_at_ms > expired_hand.expires_at_ms);

    Ok(())
}

#[tokio::test]
async fn checkpoint_and_rollback_restores_exact_iteration_state() -> TestResult {
    let data_dir = TempDir::new()?;
    let repo_dir = TempDir::new()?;
    let base_snapshot = init_temp_git_repo(repo_dir.path()).await?;

    let pool = create_wal_sqlite_pool(&data_dir.path().join("flow.db")).await?;
    let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(data_dir.path()));
    let driver = GitWorktreeDriver::new(data_dir.path().to_path_buf(), pool, store);

    let run_id = RunId::from("run_rollback");
    let node_id = NodeId::from("coder");
    // Empty commit_sha must resolve cleanly to HEAD.
    let head_snapshot = GitSnapshot {
        repo_root: repo_dir.path().to_path_buf(),
        commit_sha: String::new(),
        hidden_ref: String::new(),
        diff_asset: None,
    };
    let dest = WorkspacePaths::of(repo_dir.path())
        .run_worktree(&run_id, &node_id)
        .ok_or("invalid worktree path")?;
    let wt = driver
        .acquire(&run_id, &node_id, &head_snapshot, &dest, false)
        .await?;
    let _ = base_snapshot;

    // Empty-diff checkpoint still produces a valid detached commit and hidden ref with diff_asset = None.
    let snap0 = driver
        .checkpoint(&wt, "refs/flows/run_rollback/coder/iter_0")
        .await?;
    assert!(snap0.diff_asset.is_none());
    assert!(!snap0.commit_sha.is_empty());

    // Iteration 1 edits + tracked file.
    let iter1_lib = "pub fn value() -> i32 {\n    42\n}\n";
    tokio::fs::write(wt.join("src/lib.rs"), iter1_lib).await?;
    tokio::fs::write(wt.join("notes.txt"), "iteration 1 checkpoint").await?;
    let iter1_ref = "refs/flows/run_rollback/coder/iter_1";
    let snap1 = driver.checkpoint(&wt, iter1_ref).await?;
    assert!(snap1.diff_asset.is_some());

    // Iteration 2 mutates tracked files and adds untracked files/directories.
    tokio::fs::write(wt.join("src/lib.rs"), "pub fn broken() -> i32 { 999 }\n").await?;
    tokio::fs::remove_file(wt.join("notes.txt")).await?;
    tokio::fs::write(wt.join("untracked.tmp"), "temporary garbage").await?;
    tokio::fs::create_dir_all(wt.join("nested_untracked")).await?;
    tokio::fs::write(wt.join("nested_untracked/artifact.bin"), b"junk").await?;

    // Rollback to iter_1 must restore tracked state and clean all untracked files/dirs.
    driver.rollback(&wt, iter1_ref).await?;

    assert_eq!(tokio::fs::read_to_string(wt.join("src/lib.rs")).await?, iter1_lib);
    assert_eq!(
        tokio::fs::read_to_string(wt.join("notes.txt")).await?,
        "iteration 1 checkpoint"
    );
    assert!(!tokio::fs::try_exists(wt.join("untracked.tmp")).await?);
    assert!(!tokio::fs::try_exists(wt.join("nested_untracked")).await?);
    let status = run_git_test(&wt, &["status", "--porcelain"]).await?;
    assert!(status.is_empty());

    Ok(())
}

#[tokio::test]
async fn lease_persistence_release_and_prune_expired_leases() -> TestResult {
    let data_dir = TempDir::new()?;
    let repo_dir = TempDir::new()?;
    let base_snapshot = init_temp_git_repo(repo_dir.path()).await?;

    let pool = create_wal_sqlite_pool(&data_dir.path().join("leases.db")).await?;
    // Schema initialization must be idempotent.
    init_worktree_leases_schema(&pool).await?;

    let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(data_dir.path()));
    let driver = GitWorktreeDriver::new(data_dir.path().to_path_buf(), pool.clone(), store)
        .with_lease_ttl_ms(60_000);

    let run_id = RunId::from("run_leases");
    let node_a = NodeId::from("node_a");
    let node_b = NodeId::from("node_b");
    let node_c = NodeId::from("node_c");
    let node_keep = NodeId::from("node_keep");

    let ws_paths = WorkspacePaths::of(repo_dir.path());
    let dest_for = |node: &NodeId| -> TestResult<PathBuf> {
        Ok(ws_paths
            .run_worktree(&run_id, node)
            .ok_or("invalid worktree path")?)
    };

    let wt_a = driver
        .acquire(&run_id, &node_a, &base_snapshot, &dest_for(&node_a)?, false)
        .await?;
    let wt_b = driver
        .acquire(&run_id, &node_b, &base_snapshot, &dest_for(&node_b)?, false)
        .await?;
    let wt_c = driver
        .acquire(&run_id, &node_c, &base_snapshot, &dest_for(&node_c)?, false)
        .await?;
    let wt_keep = driver
        .acquire(
            &run_id,
            &node_keep,
            &base_snapshot,
            &dest_for(&node_keep)?,
            false,
        )
        .await?;

    assert_eq!(list_leases_for_run(&pool, &run_id).await?.len(), 4);

    // Failed acquire (bad commit SHA) must clean up its pre-inserted lease row.
    let bad_base = GitSnapshot {
        repo_root: repo_dir.path().to_path_buf(),
        commit_sha: "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_owned(),
        hidden_ref: String::new(),
        diff_asset: None,
    };
    let bad_node = NodeId::from("bad_node");
    let bad_dest = dest_for(&bad_node)?;
    assert!(matches!(
        driver
            .acquire(&run_id, &bad_node, &bad_base, &bad_dest, false)
            .await,
        Err(ContractError::Git(_))
    ));
    assert!(get_lease(&pool, &run_id, &bad_node).await?.is_none());

    // Explicit release removes worktree directory and deletes SQLite lease row.
    driver.release(&run_id, &node_a).await?;
    assert!(!tokio::fs::try_exists(&wt_a).await?);
    assert!(get_lease(&pool, &run_id, &node_a).await?.is_none());
    assert_eq!(list_leases_for_run(&pool, &run_id).await?.len(), 3);

    // Mark node_b's lease as expired in SQLite.
    let Some(mut lease_b) = get_lease(&pool, &run_id, &node_b).await? else {
        return Err("expected lease for node_b".into());
    };
    lease_b.expires_at_ms = now_unix_ms().saturating_sub(5_000);
    upsert_lease(&pool, &lease_b).await?;

    // Manually delete node_c's worktree directory on disk to simulate an orphaned non-expired lease.
    tokio::fs::remove_dir_all(&wt_c).await?;

    let expired_before = list_expired_leases(&pool, now_unix_ms()).await?;
    assert_eq!(expired_before.len(), 1);
    assert_eq!(expired_before[0].node_id, node_b);

    // prune_expired_leases must clean up both expired node_b and missing-dir node_c,
    // while preserving active non-expired node_keep.
    driver.prune_expired_leases().await?;

    assert!(!tokio::fs::try_exists(&wt_b).await?);
    assert!(get_lease(&pool, &run_id, &node_b).await?.is_none());
    assert!(get_lease(&pool, &run_id, &node_c).await?.is_none());

    assert!(tokio::fs::try_exists(&wt_keep).await?);
    assert!(get_lease(&pool, &run_id, &node_keep).await?.is_some());

    // Finally release node_keep and verify git worktree list has only the main repository left.
    driver.release(&run_id, &node_keep).await?;
    assert!(list_leases_for_run(&pool, &run_id).await?.is_empty());

    let worktree_list = run_git_test(repo_dir.path(), &["worktree", "list", "--porcelain"]).await?;
    let worktree_count = worktree_list
        .lines()
        .filter(|line| line.starts_with("worktree "))
        .count();
    assert_eq!(worktree_count, 1);

    Ok(())
}

#[test]
fn pure_helpers_sanitize_and_validate_inputs() {
    assert_eq!(sanitize_path_segment("run-1"), "run-1");
    assert_eq!(sanitize_path_segment("branch_a.v2"), "branch_a.v2");

    let escaped = sanitize_path_segment("../escape/path");
    assert!(!escaped.contains(".."));
    assert!(!escaped.contains('/'));
    assert!(!escaped.contains('\\'));

    // Distinct unsafe IDs must not collide.
    assert_ne!(
        sanitize_path_segment("a/b"),
        sanitize_path_segment("a:b")
    );
    assert!(!sanitize_path_segment("").is_empty());
    assert!(!sanitize_path_segment("..").contains(".."));

    assert!(validate_hidden_ref("refs/flows/run1/node_a/iter_1").is_ok());
    assert!(validate_hidden_ref("refs/heads/main").is_err());
    assert!(validate_hidden_ref("heads/main").is_err());
    assert!(validate_hidden_ref("refs/flows/run1/../bad").is_err());
    assert!(validate_hidden_ref("refs/flows/run1/node.lock").is_err());
    assert!(validate_hidden_ref("-evil").is_err());

    assert_eq!(
        parse_producer_node_from_ref("refs/flows/run1/branch_a/iter_1"),
        NodeId::from("branch_a")
    );
    assert_eq!(
        parse_producer_node_from_ref("refs/custom/other"),
        NodeId::from("git-checkpoint")
    );
}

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
    AssetKind, AssetStore, Blake3Hash, CardId, CommitAuthorMode, ContractError, DeliveryDriver,
    DiffFileStatus, GitSnapshot, MergeCardRequest, MergeOutcome, NodeId, RunId, SessionId,
    WorkspacePaths, WorktreeDriver, WorktreeOptions, card_branch_name, session_branch_name,
};
use flow_git_cas::{
    BundleOmitReason, DiffFrom, ExportBundleOutcome, ExportBundleRequest, FsAssetStore,
    GitDeliveryDriver, GitWorktreeDriver, LINE_CUT_MARK, MAX_WINDOW_BYTES, MAX_WINDOW_LINES,
    SharedRepoLocks, WorktreeLease, card_diff, commit_on_submit, confirm_git_init,
    create_export_bundle, file_lines, file_raw, get_lease, init_worktree_leases_schema,
    inspect_repo_facts, is_session_created_repo, list_branches, list_expired_leases,
    list_leases_for_run, now_unix_ms, parse_producer_node_from_ref, preview_git_init, upsert_lease,
    validate_blake3_hash, validate_hidden_ref,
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
        folder_heads: None,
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
    let workspace_dir = TempDir::new()?;
    let assets_root = WorkspacePaths::of(workspace_dir.path()).assets;
    let store = FsAssetStore::new(&assets_root);
    let producer = NodeId::from("producer_node");

    let payload = b"immutable content-addressed payload\nline two\n";
    let src_dir = TempDir::new()?;
    let src_file = src_dir.path().join("report.txt");
    tokio::fs::write(&src_file, payload).await?;

    let handle_file = store
        .put_file(&src_file, AssetKind::Text, "text/plain", &producer)
        .await?;
    let handle_bytes = store
        .put_bytes(
            payload,
            "report.txt",
            AssetKind::Text,
            "text/plain",
            &producer,
        )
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

    // Verify sharded blob path layout: <workspace>/.prometheon/assets/blobs/{h[0..2]}/{h[2..4]}/{hash}
    let blob_path = store.blob_path(&handle_file.hash)?;
    let hash_str = handle_file.hash.as_str();
    let expected_path = assets_root
        .join("blobs")
        .join(&hash_str[0..2])
        .join(&hash_str[2..4])
        .join(hash_str);
    assert_eq!(blob_path, expected_path);
    assert!(blob_path.is_file());
    assert!(!assets_root.join("cas").exists());
    assert!(!workspace_dir.path().join("cas").exists());

    // Staging tmp directory should contain zero leftover temp files.
    let tmp_dir = assets_root.join("tmp");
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
        .put_file(
            &large_file,
            AssetKind::Model3d,
            "model/gltf-binary",
            &producer,
        )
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
    let ws_paths = WorkspacePaths::of(repo_dir.path());
    let store = Arc::new(FsAssetStore::new(&ws_paths.assets));
    let driver = Arc::new(GitWorktreeDriver::new(
        pool.clone(),
        Arc::clone(&store) as Arc<dyn AssetStore>,
    ));

    let run_id = RunId::from("run1");
    let node_a = NodeId::from("branch_a");
    let node_b = NodeId::from("branch_b");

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
    assert!(!data_dir.path().join("cas").exists());

    // Source repository branches and working tree MUST remain completely untouched.
    let branches = run_git_test(repo_dir.path(), &["branch", "--format=%(refname:short)"]).await?;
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
    let ws_paths = WorkspacePaths::of(repo_dir.path());
    let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws_paths.assets));
    let driver = GitWorktreeDriver::new(pool, store);

    let run_id = RunId::from("run_rollback");
    let node_id = NodeId::from("coder");
    // Empty commit_sha must resolve cleanly to HEAD.
    let head_snapshot = GitSnapshot {
        repo_root: repo_dir.path().to_path_buf(),
        commit_sha: String::new(),
        hidden_ref: String::new(),
        diff_asset: None,
        folder_heads: None,
    };
    let dest = ws_paths
        .run_worktree(&run_id, &node_id)
        .ok_or("invalid worktree path")?;
    let wt = driver
        .acquire(&run_id, &node_id, &head_snapshot, &dest, false)
        .await?;
    let _ = base_snapshot;

    // An empty-diff checkpoint makes no commit (none would reach the user's history): its hidden
    // ref names the commit the worktree stands at, with diff_asset = None.
    let started = run_git_test(&wt, &["rev-parse", "HEAD"]).await?;
    let snap0 = driver
        .checkpoint(&wt, "refs/flows/run_rollback/coder/iter_0")
        .await?;
    assert!(snap0.diff_asset.is_none());
    assert_eq!(snap0.commit_sha, started.trim());
    let named = ["rev-parse", "refs/flows/run_rollback/coder/iter_0"];
    assert_eq!(run_git_test(&wt, &named).await?.trim(), started.trim());

    // Iteration 1 edits + tracked file.
    let iter1_lib = "pub fn value() -> i32 {\n    42\n}\n";
    tokio::fs::write(wt.join("src/lib.rs"), iter1_lib).await?;
    tokio::fs::write(wt.join("notes.txt"), "iteration 1 checkpoint").await?;
    let iter1_ref = "refs/flows/run_rollback/coder/iter_1";
    let snap1 = driver.checkpoint(&wt, iter1_ref).await?;
    assert!(snap1.diff_asset.is_some());
    // The work left uncommitted gets a commit a person can read, the ref in its trailer.
    let message = run_git_test(&wt, &["log", "-1", "--format=%B", &snap1.commit_sha]).await?;
    assert_eq!(
        message.trim(),
        format!(
            "Checkpoint: the work coder left uncommitted\n\nPrometheon-Checkpoint: {iter1_ref}"
        )
    );
    assert_eq!(flow_git_cas::checkpoint_ref(&message), Some(iter1_ref));

    // Iteration 2 mutates tracked files and adds untracked files/directories.
    tokio::fs::write(wt.join("src/lib.rs"), "pub fn broken() -> i32 { 999 }\n").await?;
    tokio::fs::remove_file(wt.join("notes.txt")).await?;
    tokio::fs::write(wt.join("untracked.tmp"), "temporary garbage").await?;
    tokio::fs::create_dir_all(wt.join("nested_untracked")).await?;
    tokio::fs::write(wt.join("nested_untracked/artifact.bin"), b"junk").await?;

    // Rollback to iter_1 must restore tracked state and clean all untracked files/dirs.
    driver.rollback(&wt, iter1_ref).await?;

    assert_eq!(
        tokio::fs::read_to_string(wt.join("src/lib.rs")).await?,
        iter1_lib
    );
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

    let ws_paths = WorkspacePaths::of(repo_dir.path());
    let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws_paths.assets));
    let driver = GitWorktreeDriver::new(pool.clone(), store).with_lease_ttl_ms(60_000);

    let run_id = RunId::from("run_leases");
    let node_a = NodeId::from("node_a");
    let node_b = NodeId::from("node_b");
    let node_c = NodeId::from("node_c");
    let node_keep = NodeId::from("node_keep");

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
        folder_heads: None,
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
fn pure_helpers_validate_inputs() {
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

async fn write_executable_hook(hooks_dir: &Path, name: &str, body: &str) -> TestResult {
    tokio::fs::create_dir_all(hooks_dir).await?;
    let hook_path = hooks_dir.join(name);
    tokio::fs::write(&hook_path, body).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755)).await?;
    }
    Ok(())
}

#[tokio::test]
async fn worktree_hooks_enabled_rejects_failing_hook_and_disabled_succeeds() -> TestResult {
    let data_dir = TempDir::new()?;
    let repo_dir = TempDir::new()?;
    let base = init_temp_git_repo(repo_dir.path()).await?;

    write_executable_hook(
        &repo_dir.path().join(".git/hooks"),
        "pre-commit",
        "#!/bin/sh\necho 'hook check stdout'\necho 'lint failed on pre-commit' >&2\nexit 1\n",
    )
    .await?;

    let pool = create_wal_sqlite_pool(&data_dir.path().join("hooks.db")).await?;
    let ws = WorkspacePaths::of(repo_dir.path());
    let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws.assets));
    let driver = GitWorktreeDriver::new(pool, store);

    let run_id = RunId::from("run_hooks");
    let node_on = NodeId::from("hooks_on");
    let node_off = NodeId::from("hooks_off");

    let wt_on = driver
        .acquire_worktree_with_options(
            &run_id,
            &node_on,
            &base,
            &ws.run_worktree(&run_id, &node_on).ok_or("dest")?,
            false,
            &WorktreeOptions {
                hooks_enabled: true,
                ..Default::default()
            },
        )
        .await?;
    tokio::fs::write(wt_on.join("src/lib.rs"), "pub fn value() -> i32 { 7 }\n").await?;
    let err = driver
        .checkpoint(&wt_on, "refs/flows/run_hooks/hooks_on/iter_1")
        .await
        .err()
        .ok_or("expected pre-commit hook to reject checkpoint")?;
    let ContractError::GitHookRejected { hook, output } = err else {
        return Err(format!("expected GitHookRejected, got {err:?}").into());
    };
    assert_eq!(hook, "pre-commit");
    assert!(output.contains("lint failed on pre-commit"));
    assert!(output.contains("hook check stdout"));

    let wt_off = driver
        .acquire_worktree_with_options(
            &run_id,
            &node_off,
            &base,
            &ws.run_worktree(&run_id, &node_off).ok_or("dest")?,
            false,
            &WorktreeOptions {
                hooks_enabled: false,
                ..Default::default()
            },
        )
        .await?;
    tokio::fs::write(wt_off.join("src/lib.rs"), "pub fn value() -> i32 { 8 }\n").await?;
    let snap = driver
        .checkpoint(&wt_off, "refs/flows/run_hooks/hooks_off/iter_1")
        .await?;
    assert!(!snap.commit_sha.is_empty());
    Ok(())
}

#[tokio::test]
async fn worktree_commit_gpgsign_blocked_maps_to_signing_error() -> TestResult {
    let data_dir = TempDir::new()?;
    let repo_dir = TempDir::new()?;
    let base = init_temp_git_repo(repo_dir.path()).await?;

    run_git_test(repo_dir.path(), &["config", "commit.gpgsign", "true"]).await?;
    run_git_test(
        repo_dir.path(),
        &["config", "gpg.program", "/nonexistent-prometheon-gpg"],
    )
    .await?;

    let pool = create_wal_sqlite_pool(&data_dir.path().join("sign.db")).await?;
    let ws = WorkspacePaths::of(repo_dir.path());
    let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws.assets));
    let driver = GitWorktreeDriver::new(pool, store);

    let run_id = RunId::from("run_sign");
    let node_id = NodeId::from("signer");
    let wt = driver
        .acquire_worktree_with_options(
            &run_id,
            &node_id,
            &base,
            &ws.run_worktree(&run_id, &node_id).ok_or("dest")?,
            false,
            &WorktreeOptions::default(),
        )
        .await?;
    tokio::fs::write(wt.join("src/lib.rs"), "pub fn signed() -> bool { true }\n").await?;
    let err = driver
        .checkpoint(&wt, "refs/flows/run_sign/signer/iter_1")
        .await
        .err()
        .ok_or("expected signing failure")?;
    assert!(
        matches!(err, ContractError::GitSigningBlocked { ref reason } if !reason.is_empty()),
        "expected GitSigningBlocked, got {err:?}"
    );
    Ok(())
}

#[tokio::test]
async fn worktree_submodules_init_and_dirty_submodule_refusal() -> TestResult {
    let tmp = TempDir::new()?;
    let sub_repo = tmp.path().join("sub_origin");
    let main_repo = tmp.path().join("main_repo");
    tokio::fs::create_dir_all(&sub_repo).await?;
    tokio::fs::create_dir_all(&main_repo).await?;

    run_git_test(&sub_repo, &["init", "-b", "main"]).await?;
    run_git_test(&sub_repo, &["config", "user.name", "Sub"]).await?;
    run_git_test(&sub_repo, &["config", "user.email", "sub@local"]).await?;
    run_git_test(&sub_repo, &["config", "commit.gpgsign", "false"]).await?;
    tokio::fs::write(sub_repo.join("mod.txt"), "v1\n").await?;
    run_git_test(&sub_repo, &["add", "-A"]).await?;
    run_git_test(&sub_repo, &["commit", "--no-verify", "-m", "sub init"]).await?;

    let base = init_temp_git_repo(&main_repo).await?;
    run_git_test(
        &main_repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &sub_repo.to_string_lossy(),
            "libs/sub",
        ],
    )
    .await?;
    run_git_test(&main_repo, &["commit", "--no-verify", "-m", "add sub"]).await?;
    let head = run_git_test(&main_repo, &["rev-parse", "HEAD"]).await?;
    let base = GitSnapshot {
        commit_sha: head,
        ..base
    };

    let pool = create_wal_sqlite_pool(&tmp.path().join("sub.db")).await?;
    let ws = WorkspacePaths::of(&main_repo);
    let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws.assets));
    let driver = GitWorktreeDriver::new(pool, store);
    let run_id = RunId::from("run_sub");
    let node_disallow = NodeId::from("disallow");

    let wt = driver
        .acquire_worktree_with_options(
            &run_id,
            &node_disallow,
            &base,
            &ws.run_worktree(&run_id, &node_disallow).ok_or("dest")?,
            false,
            &WorktreeOptions {
                allow_submodule_commits: false,
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        tokio::fs::read_to_string(wt.join("libs/sub/mod.txt")).await?,
        "v1\n"
    );

    // Dirtying the submodule must fail checkpoint when allow_submodule_commits is false.
    tokio::fs::write(wt.join("libs/sub/mod.txt"), "dirty\n").await?;
    let err = driver
        .checkpoint(&wt, "refs/flows/run_sub/disallow/iter_1")
        .await
        .err()
        .ok_or("expected dirty submodule refusal")?;
    assert!(matches!(err, ContractError::Git(msg) if msg.contains("libs/sub")));

    // With allow_submodule_commits: true, a moved submodule commit checkpoints cleanly.
    let node_allow = NodeId::from("allow");
    let wt_allow = driver
        .acquire_worktree_with_options(
            &run_id,
            &node_allow,
            &base,
            &ws.run_worktree(&run_id, &node_allow).ok_or("dest")?,
            false,
            &WorktreeOptions {
                allow_submodule_commits: true,
                ..Default::default()
            },
        )
        .await?;
    tokio::fs::write(wt_allow.join("libs/sub/mod.txt"), "v2\n").await?;
    run_git_test(&wt_allow.join("libs/sub"), &["add", "-A"]).await?;
    run_git_test(
        &wt_allow.join("libs/sub"),
        &[
            "-c",
            "user.name=Sub",
            "-c",
            "user.email=sub@local",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--no-verify",
            "-m",
            "sub v2",
        ],
    )
    .await?;
    let snap = driver
        .checkpoint(&wt_allow, "refs/flows/run_sub/allow/iter_1")
        .await?;
    assert!(!snap.commit_sha.is_empty());
    Ok(())
}

#[tokio::test]
async fn worktree_copies_only_named_ignored_files_and_never_commits_them() -> TestResult {
    let data_dir = TempDir::new()?;
    let repo_dir = TempDir::new()?;
    let base = init_temp_git_repo(repo_dir.path()).await?;

    tokio::fs::write(repo_dir.path().join(".gitignore"), ".env*\n*.secret\n").await?;
    run_git_test(repo_dir.path(), &["add", ".gitignore"]).await?;
    run_git_test(
        repo_dir.path(),
        &["commit", "--no-verify", "-m", "add gitignore"],
    )
    .await?;
    let base = GitSnapshot {
        commit_sha: run_git_test(repo_dir.path(), &["rev-parse", "HEAD"]).await?,
        ..base
    };

    tokio::fs::write(repo_dir.path().join(".env.local"), "PORT=9090\n").await?;
    tokio::fs::write(repo_dir.path().join("other.secret"), "skip-me\n").await?;

    let pool = create_wal_sqlite_pool(&data_dir.path().join("ign.db")).await?;
    let ws = WorkspacePaths::of(repo_dir.path());
    let store: Arc<dyn AssetStore> = Arc::new(FsAssetStore::new(&ws.assets));
    let driver = GitWorktreeDriver::new(pool, store);
    let run_id = RunId::from("run_ign");
    let node_id = NodeId::from("ign");
    let dest = ws.run_worktree(&run_id, &node_id).ok_or("dest")?;

    // Unsafe traversal paths must be rejected.
    let bad = driver
        .acquire_worktree_with_options(
            &run_id,
            &node_id,
            &base,
            &dest,
            false,
            &WorktreeOptions {
                ignored_files_to_copy: vec!["../escape.env".to_owned()],
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(bad, Err(ContractError::InvalidInput(_))));

    let wt = driver
        .acquire_worktree_with_options(
            &run_id,
            &node_id,
            &base,
            &dest,
            false,
            &WorktreeOptions {
                ignored_files_to_copy: vec![".env.local".to_owned()],
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        tokio::fs::read_to_string(wt.join(".env.local")).await?,
        "PORT=9090\n"
    );
    assert!(!tokio::fs::try_exists(wt.join("other.secret")).await?);

    tokio::fs::write(wt.join("src/lib.rs"), "pub fn value() -> i32 { 11 }\n").await?;
    let snap = driver
        .checkpoint(&wt, "refs/flows/run_ign/ign/iter_1")
        .await?;
    let committed_files =
        run_git_test(&wt, &["show", "--pretty=", "--name-only", &snap.commit_sha]).await?;
    assert!(committed_files.contains("src/lib.rs"));
    assert!(!committed_files.contains(".env.local"));
    assert_eq!(
        tokio::fs::read_to_string(wt.join(".env.local")).await?,
        "PORT=9090\n"
    );
    Ok(())
}

/// The pure proposal rule as the daemon passes it, kept local so this crate's tests need no
/// engine: build folders found are proposed, files are not.
fn propose_build_dirs(paths: &[String]) -> Vec<String> {
    ["node_modules/", "target/"]
        .into_iter()
        .filter(|c| {
            paths
                .iter()
                .any(|p| p == c || p.ends_with(&format!("/{c}")))
        })
        .map(str::to_owned)
        .collect()
}

const NO_GIT_INIT_IDENTITY_CHILD: &str = "PROMETHEON_TEST_NO_GIT_INIT_IDENTITY_CHILD";

/// Runs itself again with no Git identity anywhere (isolated HOME, no system config), so the
/// missing identity is real and the identity added later lives only in that temporary HOME.
#[tokio::test]
async fn preview_and_confirm_git_init_and_list_branches() -> TestResult {
    let home = TempDir::new()?;
    if std::env::var_os(NO_GIT_INIT_IDENTITY_CHILD).is_none() {
        let mut child = Command::new(std::env::current_exe()?);
        child
            .args(["--exact", "preview_and_confirm_git_init_and_list_branches"])
            .env(NO_GIT_INIT_IDENTITY_CHILD, "1")
            .env("HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null());
        for key in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "EMAIL",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
        ] {
            child.env_remove(key);
        }
        let out = child.output().await?;
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
        return Ok(());
    }
    let dir = TempDir::new()?;
    tokio::fs::create_dir_all(dir.path().join("src")).await?;
    tokio::fs::create_dir_all(dir.path().join(".prometheon")).await?;
    tokio::fs::create_dir_all(dir.path().join("web/node_modules/pkg")).await?;
    tokio::fs::write(dir.path().join("README.md"), "# Hello\n").await?;
    tokio::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").await?;
    tokio::fs::write(dir.path().join("web/node_modules/pkg/i.js"), "x").await?;

    let preview = preview_git_init(dir.path(), propose_build_dirs).await?;
    assert!(
        !dir.path().join(".git").exists(),
        "preview must be read-only"
    );
    assert_eq!(preview.proposed_branch, "main");
    assert_eq!(preview.sample_files, vec!["README.md", "src/main.rs"]);
    assert_eq!((preview.file_count, preview.ignored_count), (2, 2));
    let proposal = preview.proposed_gitignore.unwrap_or_default();
    assert_eq!(proposal, vec!["node_modules/"]);

    // No identity anywhere: refused, naming it, before anything is written.
    let err = confirm_git_init(dir.path(), &proposal)
        .await
        .err()
        .ok_or("initialized without an identity")?;
    assert!(err.to_string().contains("missing Git identity"), "{err}");
    assert!(!dir.path().join(".git").exists());
    assert!(!dir.path().join(".gitignore").exists());

    let id = "[user]\n\tname = Test Author\n\temail = test@example.invalid\n";
    let child_home = PathBuf::from(std::env::var_os("HOME").ok_or("no HOME")?);
    // A commit refused by a failing pre-commit hook (the temporary HOME's core.hooksPath) and a
    // `.gitignore` that already exists in any form both leave the folder exactly as before.
    let hooks = child_home.join("hooks");
    write_executable_hook(&hooks, "pre-commit", "#!/bin/sh\nexit 1\n").await?;
    let with_hook = format!("{id}[core]\n\thooksPath = {}\n", hooks.display());
    tokio::fs::write(child_home.join(".gitconfig"), with_hook).await?;
    assert!(confirm_git_init(dir.path(), &proposal).await.is_err());
    assert!(!dir.path().join(".git").exists() && !dir.path().join(".gitignore").exists());
    let other = TempDir::new()?;
    tokio::fs::create_dir(other.path().join(".gitignore")).await?;
    let err = confirm_git_init(other.path(), &proposal).await.err();
    assert!(err.is_some_and(|e| e.to_string().contains(".gitignore")));
    assert!(!other.path().join(".git").exists());
    let preview = preview_git_init(other.path(), propose_build_dirs).await?;
    assert_eq!(preview.proposed_gitignore, Some(Vec::new()));

    tokio::fs::write(child_home.join(".gitconfig"), id).await?;
    let sha = confirm_git_init(dir.path(), &proposal).await?;
    assert!(!sha.is_empty());
    let exclude = tokio::fs::read_to_string(dir.path().join(".git/info/exclude")).await?;
    assert!(exclude.contains(".prometheon/"));
    let committed = run_git_test(dir.path(), &["ls-files"]).await?;
    assert_eq!(committed, ".gitignore\nREADME.md\nsrc/main.rs");
    assert_eq!(
        run_git_test(dir.path(), &["show", "HEAD:.gitignore"]).await?,
        "node_modules/"
    );
    let repo_config = tokio::fs::read_to_string(dir.path().join(".git/config")).await?;
    assert!(!repo_config.contains("[user]"), "no Git config is written");

    // An empty folder gets an empty initial commit and no .gitignore.
    let empty = TempDir::new()?;
    confirm_git_init(empty.path(), &[]).await?;
    assert_eq!(run_git_test(empty.path(), &["ls-files"]).await?, "");
    assert!(!empty.path().join(".gitignore").exists());

    run_git_test(dir.path(), &["branch", "feature/alpha"]).await?;
    assert_eq!(
        list_branches(dir.path()).await?,
        vec!["feature/alpha".to_owned(), "main".to_owned()]
    );
    Ok(())
}

#[tokio::test]
async fn inspect_repo_facts_probes_detached_merge_and_hooks() -> TestResult {
    let missing = TempDir::new()?;
    let missing_path = missing.path().join("does-not-exist");
    let missing_facts = inspect_repo_facts(&missing_path).await;
    assert!(!missing_facts.directory_exists);

    let repo_dir = TempDir::new()?;
    let base = init_temp_git_repo(repo_dir.path()).await?;
    run_git_test(repo_dir.path(), &["config", "core.autocrlf", "input"]).await?;
    write_executable_hook(
        &repo_dir.path().join(".git/hooks"),
        "pre-commit",
        "#!/bin/sh\nexit 0\n",
    )
    .await?;

    // Create two conflicting branches to simulate an active merge conflict.
    run_git_test(repo_dir.path(), &["checkout", "-b", "side"]).await?;
    tokio::fs::write(
        repo_dir.path().join("src/lib.rs"),
        "pub fn v() -> i32 { 2 }\n",
    )
    .await?;
    run_git_test(repo_dir.path(), &["commit", "-am", "side"]).await?;
    run_git_test(repo_dir.path(), &["checkout", "--detach", &base.commit_sha]).await?;
    tokio::fs::write(
        repo_dir.path().join("src/lib.rs"),
        "pub fn v() -> i32 { 1 }\n",
    )
    .await?;
    run_git_test(repo_dir.path(), &["commit", "-am", "detached"]).await?;

    let merge_out = Command::new("git")
        .arg("-C")
        .arg(repo_dir.path())
        .args(["merge", "side"])
        .output()
        .await?;
    assert!(!merge_out.status.success());

    let facts = inspect_repo_facts(repo_dir.path()).await;
    assert!(facts.directory_exists);
    assert!(facts.is_writable);
    assert!(facts.is_git_repo);
    assert!(!facts.is_bare_repo);
    assert!(facts.detached_head);
    assert!(!facts.unborn_head);
    assert_eq!(facts.active_git_operation.as_deref(), Some("merge"));
    assert!(facts.has_active_hooks);
    assert_eq!(facts.active_hooks, vec!["pre-commit".to_owned()]);
    assert_eq!(facts.core_autocrlf.as_deref(), Some("input"));
    assert!(facts.has_mixed_line_endings_config);
    assert!(facts.object_count.is_some_and(|c| c > 0));
    Ok(())
}

#[tokio::test]
async fn code_probe_detects_commits_dirty_tree_and_changed_files() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    let start = init_temp_git_repo(&repo).await?.commit_sha;
    assert_eq!(GitWorktreeDriver::head_rev(&repo).await?, start);
    assert!(!GitWorktreeDriver::has_new_commit_since(&repo, &start).await?);
    assert!(GitWorktreeDriver::is_clean_worktree(&repo).await?);
    assert!(
        GitWorktreeDriver::changed_files_since(&repo, "--output=x")
            .await
            .is_err()
    );

    tokio::fs::write(repo.join("src/lib.rs"), "pub fn value() -> i32 { 1 }\n").await?;
    tokio::fs::create_dir_all(repo.join("docs")).await?;
    tokio::fs::write(repo.join("docs/notes.md"), "notes\n").await?;
    run_git_test(&repo, &["add", "-A"]).await?;
    run_git_test(&repo, &["commit", "--no-verify", "-m", "agent work"]).await?;
    tokio::fs::write(repo.join("stray.txt"), "left behind\n").await?;

    assert!(GitWorktreeDriver::has_new_commit_since(&repo, &start).await?);
    assert_eq!(GitWorktreeDriver::commits_since(&repo, &start).await?, 1);
    assert!(!GitWorktreeDriver::is_clean_worktree(&repo).await?);
    assert_eq!(
        GitWorktreeDriver::changed_files_since(&repo, &start).await?,
        vec!["docs/notes.md", "src/lib.rs", "stray.txt"]
    );
    tokio::fs::remove_file(repo.join("stray.txt")).await?;
    assert!(GitWorktreeDriver::is_clean_worktree(&repo).await?);
    Ok(())
}

#[tokio::test]
async fn changed_files_are_relative_to_a_subfolder_working_folder() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    let start = init_temp_git_repo(&repo).await?.commit_sha;
    let pkg = repo.join("pkg/app");
    tokio::fs::create_dir_all(pkg.join("src")).await?;
    tokio::fs::write(pkg.join("src/a.rs"), "a\n").await?;
    tokio::fs::write(repo.join("pkg/sibling.txt"), "s\n").await?;
    run_git_test(&repo, &["add", "-A"]).await?;
    run_git_test(&repo, &["commit", "--no-verify", "-m", "work"]).await?;
    // Untracked files inside and outside the subfolder.
    tokio::fs::write(pkg.join("new.md"), "n\n").await?;
    tokio::fs::write(repo.join("root.txt"), "r\n").await?;

    assert_eq!(
        GitWorktreeDriver::changed_files_since(&pkg, &start).await?,
        vec!["../../root.txt", "../sibling.txt", "new.md", "src/a.rs"]
    );
    Ok(())
}

/// A card worktree at `WorkspacePaths::card_worktree` with one commit by an agent author.
async fn card_with_commit(
    driver: &GitDeliveryDriver,
    repo: &Path,
    session: &flow_contracts::SessionBranch,
    sid: &SessionId,
    code: &str,
    file: &str,
    body: &str,
) -> TestResult<PathBuf> {
    let branch = card_branch_name(sid, code).ok_or("card code gives no branch")?;
    let dest = WorkspacePaths::of(repo)
        .card_worktree(sid, "fld_1", &CardId::new(code))
        .ok_or("no card worktree path")?;
    let card = driver
        .card_worktree(repo, session, &branch, &dest, false)
        .await?;
    assert_eq!(
        (card.path.as_path(), card.branch.as_str()),
        (dest.as_path(), branch.as_str())
    );
    tokio::fs::write(dest.join(file), body).await?;
    run_git_test(&dest, &["add", "-A"]).await?;
    let author = format!("--author=Agent {code} <agent@example.invalid>");
    run_git_test(&dest, &["commit", "--no-verify", &author, "-m", code]).await?;
    Ok(dest)
}

#[tokio::test]
async fn parallel_card_worktrees_never_overwrite_each_other_or_user_edits() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    let main_head = init_temp_git_repo(&repo).await?.commit_sha;
    tokio::fs::write(repo.join("src/lib.rs"), "user edit\n").await?;
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let sid = SessionId::new("ses_parallel");
    let name = session_branch_name(&sid);

    let session = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await?;
    assert_eq!(
        (session.name.as_str(), session.head_commit.as_str()),
        (name.as_str(), main_head.as_str())
    );
    // A start that stopped before binding it picks it up while it holds nothing of its own.
    assert_eq!(
        driver
            .ensure_session_branch(&repo, &sid, "main", None)
            .await?,
        session
    );
    assert!(
        driver
            .ensure_session_branch(&repo, &sid, "main", Some("prometheon/other"))
            .await
            .is_err()
    );
    assert_eq!(
        driver
            .ensure_session_branch(&repo, &sid, "main", Some(&name))
            .await?,
        session
    );

    let (a, b) = tokio::join!(
        card_with_commit(
            &driver,
            &repo,
            &session,
            &sid,
            "C-1",
            "src/lib.rs",
            "card one\n"
        ),
        card_with_commit(
            &driver,
            &repo,
            &session,
            &sid,
            "C-2",
            "src/lib.rs",
            "card two\n"
        ),
    );
    let (a, b) = (a?, b?);
    let other = card_branch_name(&sid, "C-2").ok_or("no branch")?;
    assert!(
        driver
            .card_worktree(&repo, &session, &other, &a, true)
            .await
            .is_err()
    );

    for (dir, expected) in [
        (&a, "card one\n"),
        (&b, "card two\n"),
        (&repo, "user edit\n"),
    ] {
        assert_eq!(
            tokio::fs::read_to_string(dir.join("src/lib.rs")).await?,
            expected
        );
    }
    assert_eq!(
        run_git_test(&repo, &["symbolic-ref", "--short", "HEAD"]).await?,
        "main"
    );
    assert_eq!(
        run_git_test(&repo, &["rev-parse", "main"]).await?,
        main_head
    );

    let merge = |code: &str| MergeCardRequest {
        repo: repo.clone(),
        session_branch: name.clone(),
        card_branch: card_branch_name(&sid, code).unwrap_or_default(),
        message: format!("Merge {code}: title"),
        author_mode: CommitAuthorMode::KeepAgentName,
        agent_name: None,
        expected_session_head: None,
        expected_card_head: None,
    };
    assert!(matches!(
        driver.merge_card(&merge("C-1")).await?,
        MergeOutcome::Merged { .. }
    ));
    let merged_head = run_git_test(&repo, &["rev-parse", &name]).await?;
    assert_eq!(
        driver.merge_card(&merge("C-2")).await?,
        MergeOutcome::Conflict {
            files: vec!["src/lib.rs".to_owned()]
        }
    );
    assert_eq!(
        run_git_test(&repo, &["rev-parse", &name]).await?,
        merged_head
    );

    let card_a = flow_contracts::CardWorktree {
        path: a.clone(),
        branch: card_branch_name(&sid, "C-1").unwrap_or_default(),
    };
    // A checkout the user made on another branch is refused and left alone.
    let user_wt = tmp.path().join("user-wt");
    let user_path = user_wt.to_str().ok_or("path")?;
    run_git_test(&repo, &["worktree", "add", "-b", "user-feature", user_path]).await?;
    let foreign = flow_contracts::CardWorktree {
        path: user_wt.clone(),
        branch: card_a.branch.clone(),
    };
    assert!(matches!(
        driver.remove_card_worktree(&repo, &foreign).await,
        Err(ContractError::InvalidInput(_))
    ));
    assert!(user_wt.join("src/lib.rs").exists());
    driver.remove_card_worktree(&repo, &card_a).await?;
    assert!(!a.exists());
    run_git_test(&repo, &["rev-parse", "--verify", &card_a.branch]).await?;
    Ok(())
}

#[tokio::test]
async fn merge_card_keeps_agent_commits_with_no_ff_or_squashes_as_the_repo_identity() -> TestResult
{
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    init_temp_git_repo(&repo).await?;
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let sid = SessionId::new("ses_merge");
    let session = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await?;
    let cases = [
        (
            CommitAuthorMode::KeepAgentName,
            "C-3",
            "Merge C-3: Add a",
            2,
        ),
        (CommitAuthorMode::UseGitConfig, "C-4", "C-4: Add b", 1),
    ];
    for (author_mode, code, message, parents) in cases {
        card_with_commit(&driver, &repo, &session, &sid, code, code, "x\n").await?;
        let req = MergeCardRequest {
            repo: repo.clone(),
            session_branch: session.name.clone(),
            card_branch: card_branch_name(&sid, code).ok_or("no branch")?,
            message: message.to_owned(),
            author_mode,
            agent_name: Some("Agent".to_owned()),
            expected_session_head: None,
            expected_card_head: None,
        };
        let MergeOutcome::Merged { commit } = driver.merge_card(&req).await? else {
            return Err(format!("{code} did not merge").into());
        };
        assert_eq!(
            run_git_test(&repo, &["rev-parse", &session.name]).await?,
            commit
        );
        let shown = run_git_test(&repo, &["show", "-s", "--format=%P|%an|%cn|%s", &commit]).await?;
        let fields: Vec<&str> = shown.split('|').collect();
        assert_eq!(
            fields.first().map(|p| p.split(' ').count()),
            Some(parents),
            "{code}"
        );
        assert_eq!(
            fields.get(1..),
            Some(&["Test Author", "Test Author", message][..]),
            "{code}"
        );
        assert_eq!(
            run_git_test(&repo, &["show", &format!("{commit}:{code}")]).await?,
            "x"
        );
        assert_eq!(driver.merge_card(&req).await?, MergeOutcome::NothingToMerge);
    }
    assert_eq!(
        run_git_test(&repo, &["symbolic-ref", "--short", "HEAD"]).await?,
        "main"
    );
    Ok(())
}

/// A squashed card merged again is a no-op; once it gains a commit (sent back, reworked) only
/// that commit is merged, without conflicting with its own earlier squash. Each squash records
/// the card head it took.
/// A merge checked against one session head refuses, and moves nothing, once the branch moved;
/// one checked against a card head (the head its re-test tested) refuses once the card moved.
#[tokio::test]
async fn a_merge_refuses_when_the_session_branch_moved_since_it_was_checked() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    init_temp_git_repo(&repo).await?;
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let sid = SessionId::new("ses_moved");
    let session = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await?;
    let checked = run_git_test(&repo, &["rev-parse", &session.name]).await?;
    let wt = card_with_commit(&driver, &repo, &session, &sid, "C-7", "g.txt", "g\n").await?;
    // Someone moves the session branch after the check.
    let moved = run_git_test(
        &repo,
        &[
            "commit-tree",
            &format!("{checked}^{{tree}}"),
            "-p",
            &checked,
            "-m",
            "moved",
        ],
    )
    .await?;
    let full = format!("refs/heads/{}", session.name);
    run_git_test(&repo, &["update-ref", &full, &moved, &checked]).await?;
    let req = MergeCardRequest {
        repo: repo.clone(),
        session_branch: session.name.clone(),
        card_branch: card_branch_name(&sid, "C-7").ok_or("no branch")?,
        message: "Merge C-7: Moved".to_owned(),
        author_mode: CommitAuthorMode::KeepAgentName,
        agent_name: None,
        expected_session_head: Some(checked.clone()),
        expected_card_head: None,
    };
    let refused = driver.merge_card(&req).await;
    assert!(
        matches!(refused, Err(ContractError::InvalidInput(_))),
        "{refused:?}"
    );
    assert_eq!(
        run_git_test(&repo, &["rev-parse", &session.name]).await?,
        moved
    );
    // The card's branch holds a commit its re-test never saw: refused, nothing moves.
    let tested = run_git_test(&repo, &["rev-parse", &req.card_branch]).await?;
    tokio::fs::write(wt.join("h.txt"), "h\n").await?;
    run_git_test(&wt, &["add", "-A"]).await?;
    run_git_test(&wt, &["commit", "--no-verify", "-m", "by hand"]).await?;
    let after = MergeCardRequest {
        expected_session_head: Some(moved.clone()),
        expected_card_head: Some(tested.clone()),
        ..req.clone()
    };
    let refused = driver.merge_card(&after).await;
    assert!(
        matches!(&refused, Err(ContractError::InvalidInput(why)) if why.contains("re-tested")),
        "{refused:?}"
    );
    assert_eq!(
        run_git_test(&repo, &["rev-parse", &session.name]).await?,
        moved
    );
    let head = run_git_test(&repo, &["rev-parse", &req.card_branch]).await?;
    let current = MergeCardRequest {
        expected_card_head: Some(head),
        ..after
    };
    assert!(matches!(
        driver.merge_card(&current).await?,
        MergeOutcome::Merged { .. }
    ));
    Ok(())
}

/// Every branch of the repository with the commit it points at (symbolic refs as their target).
async fn all_refs(repo: &Path) -> TestResult<String> {
    run_git_test(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname) %(symref)",
        ],
    )
    .await
}

/// A session branch that is a symbolic ref, to the user's existing branch or to one that does
/// not exist yet, is never written through: making it and merging into it both refuse, and no
/// branch moves or appears.
#[tokio::test]
async fn a_symbolic_session_branch_is_refused_and_moves_or_creates_nothing() -> TestResult {
    for (case, target) in [
        ("existing", "refs/heads/other"),
        ("dangling", "refs/heads/userfeature"),
    ] {
        let tmp = TempDir::new()?;
        let repo = tmp.path().join("repo");
        init_temp_git_repo(&repo).await?;
        run_git_test(&repo, &["branch", "other"]).await?;
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
        let sid = SessionId::new(format!("ses_sym_{case}"));
        // A real session branch to make the card from, then swapped for the symbolic ref.
        let session = driver
            .ensure_session_branch(&repo, &sid, "main", None)
            .await?;
        card_with_commit(&driver, &repo, &session, &sid, "C-1", "s.txt", "s\n").await?;
        let full = format!("refs/heads/{}", session.name);
        run_git_test(&repo, &["update-ref", "-d", &full]).await?;
        run_git_test(&repo, &["symbolic-ref", &full, target]).await?;
        let before = all_refs(&repo).await?;

        let ensured = driver
            .ensure_session_branch(&repo, &sid, "main", Some(&session.name))
            .await;
        assert!(
            matches!(ensured, Err(ContractError::InvalidInput(_))),
            "{case}: {ensured:?}"
        );
        let req = MergeCardRequest {
            repo: repo.clone(),
            session_branch: session.name.clone(),
            card_branch: card_branch_name(&sid, "C-1").ok_or("no branch")?,
            message: "Merge C-1: Sym".to_owned(),
            author_mode: CommitAuthorMode::KeepAgentName,
            agent_name: None,
            expected_session_head: None,
            expected_card_head: None,
        };
        let merged = driver.merge_card(&req).await;
        assert!(
            matches!(merged, Err(ContractError::InvalidInput(_))),
            "{case}: {merged:?}"
        );
        assert_eq!(all_refs(&repo).await?, before, "{case}");
        let created = run_git_test(&repo, &["rev-parse", "--verify", "-q", "userfeature"]).await;
        assert!(created.is_err(), "{case}: userfeature was created");
    }
    Ok(())
}

/// A session branch an earlier start made but never bound is picked up when it holds no
/// commit of its own; once it holds one, it is refused, naming what to do, and stays as it is.
#[tokio::test]
async fn an_unbound_session_branch_with_commits_of_its_own_is_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    let main_head = init_temp_git_repo(&repo).await?.commit_sha;
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let sid = SessionId::new("ses_left_start");
    let name = session_branch_name(&sid);
    run_git_test(&repo, &["branch", &name, "main"]).await?;
    let adopted = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await?;
    assert_eq!(adopted.head_commit, main_head);
    let tree = format!("{main_head}^{{tree}}");
    let foreign = run_git_test(
        &repo,
        &["commit-tree", &tree, "-p", &main_head, "-m", "foreign"],
    )
    .await?;
    let full = format!("refs/heads/{name}");
    run_git_test(&repo, &["update-ref", &full, &foreign, &main_head]).await?;
    let refused = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await;
    assert!(
        matches!(&refused, Err(ContractError::InvalidInput(m)) if m.contains("was left by an earlier start")),
        "{refused:?}"
    );
    assert_eq!(run_git_test(&repo, &["rev-parse", &name]).await?, foreign);
    Ok(())
}

/// A session branch open in any checkout is never merged into, whoever calls the driver.
#[tokio::test]
async fn a_checked_out_session_branch_is_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    init_temp_git_repo(&repo).await?;
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let sid = SessionId::new("ses_busy");
    let session = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await?;
    card_with_commit(&driver, &repo, &session, &sid, "C-1", "b.txt", "b\n").await?;
    let busy = tmp.path().join("busy");
    let busy_path = busy.to_str().ok_or("path")?;
    run_git_test(&repo, &["worktree", "add", "-q", busy_path, &session.name]).await?;
    let head = run_git_test(&repo, &["rev-parse", &session.name]).await?;
    let req = MergeCardRequest {
        repo: repo.clone(),
        session_branch: session.name.clone(),
        card_branch: card_branch_name(&sid, "C-1").ok_or("no branch")?,
        message: "Merge C-1: Busy".to_owned(),
        author_mode: CommitAuthorMode::UseGitConfig,
        agent_name: None,
        expected_session_head: None,
        expected_card_head: None,
    };
    let merged = driver.merge_card(&req).await;
    assert!(
        matches!(&merged, Err(ContractError::InvalidInput(m)) if m.contains("checked out")),
        "{merged:?}"
    );
    assert_eq!(
        run_git_test(&repo, &["rev-parse", &session.name]).await?,
        head
    );
    Ok(())
}

/// A card branch left behind (by a deleted card of the same code) is never adopted by a new
/// checkout unless the caller says it is this card's own; a new code gets a fresh branch from
/// the session head, without the old commits.
#[tokio::test]
async fn a_left_card_branch_is_adopted_only_by_its_own_card() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    init_temp_git_repo(&repo).await?;
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let sid = SessionId::new("ses_left");
    let session = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await?;
    let old = card_with_commit(&driver, &repo, &session, &sid, "C-2", "old.txt", "o\n").await?;
    let old_branch = card_branch_name(&sid, "C-2").ok_or("no branch")?;
    let old_head = run_git_test(&repo, &["rev-parse", &old_branch]).await?;
    // The card is deleted: its checkout goes, its branch stays.
    let gone = flow_contracts::CardWorktree {
        path: old,
        branch: old_branch.clone(),
    };
    driver.remove_card_worktree(&repo, &gone).await?;
    let paths = WorkspacePaths::of(&repo);
    let dest = |card: &str| paths.card_worktree(&sid, "fld_1", &CardId::new(card));
    let new_card = dest("crd_new").ok_or("no path")?;
    let refused = driver
        .card_worktree(&repo, &session, &old_branch, &new_card, false)
        .await;
    assert!(
        matches!(refused, Err(ContractError::InvalidInput(_))),
        "{refused:?}"
    );
    assert!(!new_card.exists());
    assert_eq!(
        run_git_test(&repo, &["rev-parse", &old_branch]).await?,
        old_head
    );
    // Its own card (recorded as the branch's maker) picks it up again.
    let again = dest("C-2").ok_or("no path")?;
    let own = driver
        .card_worktree(&repo, &session, &old_branch, &again, true)
        .await?;
    assert_eq!(
        run_git_test(&own.path, &["rev-parse", "HEAD"]).await?,
        old_head
    );
    // The next code is a fresh branch at the session head.
    let fresh = card_branch_name(&sid, "C-3").ok_or("no branch")?;
    let made = driver
        .card_worktree(&repo, &session, &fresh, &new_card, false)
        .await?;
    assert_eq!(
        run_git_test(&made.path, &["rev-parse", "HEAD"]).await?,
        session.head_commit
    );
    assert!(!made.path.join("old.txt").exists());
    Ok(())
}

#[tokio::test]
async fn squashing_a_card_again_merges_only_what_it_gained() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("repo");
    init_temp_git_repo(&repo).await?;
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let sid = SessionId::new("ses_squash");
    let session = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await?;
    let wt = card_with_commit(&driver, &repo, &session, &sid, "C-5", "f.txt", "one\n").await?;
    let req = MergeCardRequest {
        repo: repo.clone(),
        session_branch: session.name.clone(),
        card_branch: card_branch_name(&sid, "C-5").ok_or("no branch")?,
        message: "C-5: Squash".to_owned(),
        author_mode: CommitAuthorMode::UseGitConfig,
        agent_name: None,
        expected_session_head: None,
        expected_card_head: None,
    };
    // (what the card commits before the merge, its outcome, f.txt on the session branch)
    let cases = [
        (None, true, "one"),
        (None, false, "one"),
        (Some("one\ntwo\n"), true, "one\ntwo"),
    ];
    for (rework, merges, holds) in cases {
        if let Some(body) = rework {
            tokio::fs::write(wt.join("f.txt"), body).await?;
            run_git_test(&wt, &["commit", "--no-verify", "-qam", "rework"]).await?;
        }
        let before = run_git_test(&repo, &["rev-parse", &session.name]).await?;
        let outcome = driver.merge_card(&req).await?;
        let head = run_git_test(&repo, &["rev-parse", &session.name]).await?;
        if merges {
            assert!(
                matches!(outcome, MergeOutcome::Merged { ref commit } if *commit == head),
                "{outcome:?}"
            );
            let card_head = run_git_test(&repo, &["rev-parse", &req.card_branch]).await?;
            let format = "--format=%(trailers:key=Prometheon-Card-Head,valueonly)";
            let shown = run_git_test(&repo, &["show", "-s", format, &head]).await?;
            assert_eq!(shown, card_head);
        } else {
            assert_eq!(outcome, MergeOutcome::NothingToMerge);
            assert_eq!(head, before);
        }
        let file = format!("{}:f.txt", session.name);
        assert_eq!(run_git_test(&repo, &["show", &file]).await?, holds);
    }
    Ok(())
}

const NO_IDENTITY_CHILD: &str = "PROMETHEON_TEST_NO_IDENTITY_CHILD";

/// Runs itself again with no Git identity anywhere (isolated HOME, no system config, no
/// identity variables), since the test process may not change its own environment.
#[tokio::test]
async fn merge_card_without_a_repo_identity_fails_and_changes_nothing() -> TestResult {
    let tmp = TempDir::new()?;
    if std::env::var_os(NO_IDENTITY_CHILD).is_none() {
        let mut child = Command::new(std::env::current_exe()?);
        child
            .args([
                "--exact",
                "merge_card_without_a_repo_identity_fails_and_changes_nothing",
            ])
            .env(NO_IDENTITY_CHILD, "1")
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", tmp.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null());
        for key in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "EMAIL",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
        ] {
            child.env_remove(key);
        }
        let out = child.output().await?;
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
        return Ok(());
    }
    let repo = tmp.path().join("repo");
    tokio::fs::create_dir_all(&repo).await?;
    let id = [
        "-c",
        "user.name=Setup",
        "-c",
        "user.email=setup@example.invalid",
    ];
    run_git_test(&repo, &["init", "-b", "main"]).await?;
    tokio::fs::write(repo.join("a.txt"), "a\n").await?;
    run_git_test(&repo, &["add", "-A"]).await?;
    run_git_test(
        &repo,
        &[&id[..], &["commit", "--no-verify", "-m", "init"]].concat(),
    )
    .await?;
    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let sid = SessionId::new("ses_no_identity");
    let session = driver
        .ensure_session_branch(&repo, &sid, "main", None)
        .await?;
    let card = card_branch_name(&sid, "C-9").ok_or("no branch")?;
    run_git_test(&repo, &["switch", "-c", &card]).await?;
    tokio::fs::write(repo.join("b.txt"), "b\n").await?;
    run_git_test(&repo, &["add", "-A"]).await?;
    run_git_test(
        &repo,
        &[&id[..], &["commit", "--no-verify", "-m", "C-9"]].concat(),
    )
    .await?;
    run_git_test(&repo, &["switch", "main"]).await?;

    let req = MergeCardRequest {
        repo: repo.clone(),
        session_branch: session.name.clone(),
        card_branch: card,
        message: "C-9: title".to_owned(),
        author_mode: CommitAuthorMode::UseGitConfig,
        agent_name: None,
        expected_session_head: None,
        expected_card_head: None,
    };
    let err = driver
        .merge_card(&req)
        .await
        .err()
        .ok_or("merged without an identity")?;
    assert!(err.to_string().contains("missing Git identity"), "{err}");
    assert_eq!(
        run_git_test(&repo, &["rev-parse", &session.name]).await?,
        session.head_commit
    );
    Ok(())
}

/// A shell-less agent's work is committed on submit through the run worktree's checkpoint (a
/// copied ignored file the agent un-ignores stays out), and never in the user's checkout or
/// another repository under the run worktrees folder.
#[tokio::test]
async fn submit_commits_only_run_worktrees_through_their_checkpoint() -> TestResult {
    let (data_dir, repo_dir) = (TempDir::new()?, TempDir::new()?);
    let repo = std::fs::canonicalize(repo_dir.path())?;
    init_temp_git_repo(&repo).await?;
    tokio::fs::write(repo.join(".gitignore"), ".env\n.prometheon/\n").await?;
    tokio::fs::write(repo.join(".env"), "LOCAL=1\n").await?;
    run_git_test(&repo, &["add", ".gitignore"]).await?;
    run_git_test(&repo, &["commit", "--no-verify", "-q", "-m", "ignore"]).await?;
    let head = run_git_test(&repo, &["rev-parse", "HEAD"]).await?;
    let base = GitSnapshot {
        repo_root: repo.clone(),
        commit_sha: head.clone(),
        hidden_ref: String::new(),
        diff_asset: None,
        folder_heads: None,
    };
    let pool = create_wal_sqlite_pool(&data_dir.path().join("submit.db")).await?;
    let ws = WorkspacePaths::of(&repo);
    let driver = GitWorktreeDriver::new(pool, Arc::new(FsAssetStore::new(&ws.assets)));
    let (run, node) = (RunId::from("run_submit"), NodeId::from("web"));
    let opts = WorktreeOptions {
        ignored_files_to_copy: vec![".env".to_owned()],
        ..Default::default()
    };
    let dest = ws.run_worktree(&run, &node).ok_or("dest")?;
    let wt = driver
        .acquire_worktree_with_options(&run, &node, &base, &dest, false, &opts)
        .await?;
    assert!(wt.join(".env").exists(), "the ignored file is copied in");
    tokio::fs::write(wt.join(".gitignore"), ".prometheon/\n!/.env\n").await?;
    tokio::fs::write(wt.join("src/lib.rs"), "pub fn value() -> i32 { 1 }\n").await?;
    let runs = ws.worktrees.join("runs");
    let other = runs.join("plain");
    tokio::fs::create_dir_all(&other).await?;
    run_git_test(&other, &["init", "-q"]).await?;
    for dir in [&repo, &other] {
        tokio::fs::write(dir.join("loose.txt"), "x").await?;
        let got = commit_on_submit(&driver, &runs, dir, "refs/flows/run_submit/web/submit_1");
        assert!(
            got.await?.is_none(),
            "{} is not a run worktree",
            dir.display()
        );
        let staged = run_git_test(dir, &["diff", "--cached", "--name-only"]).await?;
        assert_eq!(staged, "", "nothing is staged in {}", dir.display());
    }
    assert_eq!(run_git_test(&repo, &["rev-parse", "HEAD"]).await?, head);
    let hidden = "refs/flows/run_submit/web/submit_1";
    let snap = commit_on_submit(&driver, &runs, &wt, hidden)
        .await?
        .ok_or("no commit")?;
    let files = run_git_test(&wt, &["show", "--name-only", "--format=", &snap.commit_sha]).await?;
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        [".gitignore", "src/lib.rs"]
    );
    assert_eq!(
        run_git_test(&repo, &["rev-parse", hidden]).await?,
        snap.commit_sha
    );
    // The node's own checkpoint right after stages nothing but keeps the submit's diff;
    // another node's checkpoint after a submit does not take it.
    let own = driver
        .checkpoint(&wt, "refs/flows/run_submit/web/iter_1")
        .await?;
    assert!(snap.diff_asset.is_some());
    assert_eq!(own.diff_asset, snap.diff_asset);
    std::fs::write(wt.join("src/lib.rs"), "pub fn two() {}\n")?;
    commit_on_submit(&driver, &runs, &wt, "refs/flows/run_submit/web/submit_2")
        .await?
        .ok_or("no commit")?;
    let other = driver
        .checkpoint(&wt, "refs/flows/run_submit/qa/iter_1")
        .await?;
    assert_eq!(other.diff_asset, None);
    Ok(())
}

/// Writes `files` (an empty body deletes the file) and commits everything; returns the commit.
async fn commit_files(repo: &Path, files: &[(&str, &[u8])], msg: &str) -> TestResult<String> {
    for (path, body) in files {
        if body.is_empty() {
            tokio::fs::remove_file(repo.join(path)).await?;
        } else {
            tokio::fs::write(repo.join(path), body).await?;
        }
    }
    run_git_test(repo, &["add", "-A"]).await?;
    let id = [
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@local",
        "-c",
        "commit.gpgsign=false",
    ];
    run_git_test(repo, &[&id[..], &["commit", "-q", "-m", msg]].concat()).await?;
    run_git_test(repo, &["rev-parse", "HEAD"]).await
}

/// base on main; the card branch: `first` (every kind of change) then `head` (one more file);
/// then main moves on with a file of its own. Returns (dir, base, first, head, main).
async fn card_diff_repo() -> TestResult<(TempDir, String, String, String, String)> {
    let dir = TempDir::new()?;
    let repo = dir.path();
    run_git_test(repo, &["init", "-q", "-b", "main"]).await?;
    let lines = |word: &str, n: usize| {
        use std::fmt::Write as _;
        (1..=n).fold(String::new(), |mut s, i| {
            let _ = writeln!(s, "{word} {i}");
            s
        })
    };
    let (keep, edit) = (lines("keep", 10), lines("line", 10));
    let base_files: [(&str, &[u8]); 5] = [
        ("modified.txt", b"a\nb\nc\n"),
        ("deleted.txt", b"gone\n"),
        ("keep.txt", keep.as_bytes()),
        ("edit.txt", edit.as_bytes()),
        ("image.png", &[0, 1, 2]),
    ];
    let base = commit_files(repo, &base_files, "base").await?;
    run_git_test(repo, &["checkout", "-q", "-b", "card"]).await?;
    tokio::fs::rename(repo.join("keep.txt"), repo.join("moved.txt")).await?;
    tokio::fs::rename(repo.join("edit.txt"), repo.join("renamed.txt")).await?;
    let (edited, big) = (edit.replace("line 5\n", "line five\n"), lines("big", 1001));
    let card_files: [(&str, &[u8]); 10] = [
        ("modified.txt", b"a\nB\nc\n"),
        ("deleted.txt", b""),
        ("renamed.txt", edited.as_bytes()),
        ("image.png", &[0, 1, 3]),
        ("a b.txt", b"space\n"),
        ("\u{e9}t\u{e9}.txt", b"accent\n"),
        ("-dash.txt", b"dash\n"),
        ("big.txt", big.as_bytes()),
        ("gen.txt", b"generated\n"),
        (".gitattributes", b"gen.txt linguist-generated\n"),
    ];
    let first = commit_files(repo, &card_files, "card 1").await?;
    let head = commit_files(repo, &[("later.txt", b"later\n")], "card 2").await?;
    run_git_test(repo, &["checkout", "-q", "main"]).await?;
    let main = commit_files(repo, &[("main-only.txt", b"main\n")], "main").await?;
    Ok((dir, base, first, head, main))
}

#[tokio::test]
async fn card_diff_lists_every_kind_of_change_from_the_merge_base_or_an_earlier_commit()
-> TestResult {
    use DiffFileStatus::{Added, Deleted, Modified, Renamed};
    let (dir, base, first, head, main) = card_diff_repo().await?;
    let diff = card_diff(dir.path(), DiffFrom::MergeBaseWith(&main), &head).await?;
    assert_eq!(
        (diff.base_sha.as_str(), diff.head_sha.as_str()),
        (base.as_str(), head.as_str())
    );
    // (path, status, old path, insertions, deletions, binary, image, large or generated, hunks)
    let cases = [
        ("-dash.txt", Added, None, 1, 0, false, false, false, true),
        (
            ".gitattributes",
            Added,
            None,
            1,
            0,
            false,
            false,
            false,
            true,
        ),
        ("a b.txt", Added, None, 1, 0, false, false, false, true),
        ("big.txt", Added, None, 1001, 0, false, false, true, false),
        (
            "deleted.txt",
            Deleted,
            None,
            0,
            1,
            false,
            false,
            false,
            true,
        ),
        ("gen.txt", Added, None, 1, 0, false, false, true, false),
        ("image.png", Modified, None, 0, 0, true, true, false, false),
        ("later.txt", Added, None, 1, 0, false, false, false, true),
        (
            "modified.txt",
            Modified,
            None,
            1,
            1,
            false,
            false,
            false,
            true,
        ),
        (
            "moved.txt",
            Renamed,
            Some("keep.txt"),
            0,
            0,
            false,
            false,
            false,
            true,
        ),
        (
            "renamed.txt",
            Renamed,
            Some("edit.txt"),
            1,
            1,
            false,
            false,
            false,
            true,
        ),
        (
            "\u{e9}t\u{e9}.txt",
            Added,
            None,
            1,
            0,
            false,
            false,
            false,
            true,
        ),
    ];
    assert_eq!(diff.files.len(), cases.len(), "{:?}", diff.files);
    for (path, status, old, ins, del, binary, image, large, hunks) in cases {
        let file = diff.files.iter().find(|f| f.path == path).ok_or(path)?;
        let got = (
            file.status,
            file.old_path.as_deref(),
            file.insertions,
            file.deletions,
        );
        assert_eq!(got, (status, old, ins, del), "{path}");
        let flags = (file.is_binary, file.is_image, file.is_large_or_generated);
        assert_eq!(
            (flags, file.hunks.is_some(), file.viewed),
            ((binary, image, large), hunks, false),
            "{path}"
        );
    }
    let modified = diff
        .files
        .iter()
        .find(|f| f.path == "modified.txt")
        .ok_or("modified")?;
    let lines = &modified.hunks.as_ref().ok_or("hunks")?[0].lines;
    let got: Vec<_> = lines
        .iter()
        .map(|l| (l.text.as_str(), l.old_line, l.new_line))
        .collect();
    assert_eq!(
        got,
        vec![
            ("a", Some(1), Some(1)),
            ("b", Some(2), None),
            ("B", None, Some(2)),
            ("c", Some(3), Some(3))
        ]
    );
    let renamed = diff
        .files
        .iter()
        .find(|f| f.path == "moved.txt")
        .ok_or("moved")?;
    assert_eq!(renamed.hunks.as_deref(), Some(&[][..]));
    let narrowed = card_diff(dir.path(), DiffFrom::Commit(&first), &head).await?;
    let paths: Vec<_> = narrowed.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        (narrowed.base_sha.as_str(), paths),
        (first.as_str(), vec!["later.txt"])
    );
    Ok(())
}

#[tokio::test]
async fn a_patch_hash_changes_when_the_patch_changes_and_only_then() -> TestResult {
    let (dir, base, first, head, _) = card_diff_repo().await?;
    let repo = dir.path();
    let hashes = |files: Vec<flow_contracts::CardDiffFile>| {
        let of = |p: &str| {
            files
                .iter()
                .find(|f| f.path == p)
                .map(|f| f.patch_hash.clone())
        };
        (of("modified.txt"), of("image.png"))
    };
    let at_first = hashes(
        card_diff(repo, DiffFrom::Commit(&base), &first)
            .await?
            .files,
    );
    // `head` only adds another file: both patches are the same.
    let at_head = hashes(card_diff(repo, DiffFrom::Commit(&base), &head).await?.files);
    assert_eq!(at_first, at_head);
    run_git_test(repo, &["checkout", "-q", "card"]).await?;
    let files: [(&str, &[u8]); 2] = [("modified.txt", b"a\nC\nc\n"), ("image.png", &[0, 1, 4])];
    let changed = commit_files(repo, &files, "card 3").await?;
    let after = hashes(
        card_diff(repo, DiffFrom::Commit(&base), &changed)
            .await?
            .files,
    );
    assert!(at_head.0.is_some() && at_head.1.is_some());
    assert_ne!(after.0, at_head.0, "a text patch that changed");
    assert_ne!(after.1, at_head.1, "a binary file that changed");
    // The repository's abbreviation length is not part of the patch.
    run_git_test(repo, &["config", "core.abbrev", "12"]).await?;
    let diff = card_diff(repo, DiffFrom::Commit(&base), &changed).await?;
    assert_eq!(
        hashes(diff.files),
        after,
        "the same patch under core.abbrev=12"
    );
    // A mode-only change (made executable) of a text file and of a binary file.
    run_git_test(repo, &["config", "core.fileMode", "false"]).await?;
    let chmod = ["update-index", "--chmod=+x", "modified.txt", "image.png"];
    run_git_test(repo, &chmod).await?;
    let modes = commit_files(repo, &[], "modes").await?;
    let moded = hashes(
        card_diff(repo, DiffFrom::Commit(&base), &modes)
            .await?
            .files,
    );
    assert_ne!(moded.0, after.0, "a text file whose mode changed");
    assert_ne!(moded.1, after.1, "a binary file whose mode changed");
    Ok(())
}

#[tokio::test]
async fn a_diff_end_must_be_a_commit_sharing_history_with_the_other() -> TestResult {
    let (dir, base, _, head, _) = card_diff_repo().await?;
    let repo = dir.path();
    let tree = run_git_test(repo, &["rev-parse", &format!("{head}^{{tree}}")]).await?;
    let blob = run_git_test(repo, &["rev-parse", &format!("{head}:modified.txt")]).await?;
    let id = ["-c", "user.name=T", "-c", "user.email=t@local"];
    run_git_test(
        repo,
        &[&id[..], &["tag", "-a", "-m", "t", "v1", &head]].concat(),
    )
    .await?;
    let tag = run_git_test(repo, &["rev-parse", "v1"]).await?;
    for id in [&tree, &blob, &tag] {
        let refused = card_diff(repo, DiffFrom::Commit(&base), id).await;
        assert!(
            matches!(refused, Err(ContractError::InvalidInput(_))),
            "{id}"
        );
        let refused = file_raw(repo, id, "modified.txt").await;
        assert!(
            matches!(refused, Err(ContractError::InvalidInput(_))),
            "{id}"
        );
    }
    let tree_arg = format!("{head}^{{tree}}");
    let orphan = run_git_test(
        repo,
        &[&id[..], &["commit-tree", &tree_arg, "-m", "o"]].concat(),
    )
    .await?;
    let unrelated = card_diff(repo, DiffFrom::MergeBaseWith(&orphan), &head).await;
    assert!(
        matches!(&unrelated, Err(ContractError::InvalidInput(m)) if m.contains("share no history")),
        "{unrelated:?}"
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn diff_input_never_becomes_an_option_or_runs_a_program() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let (dir, base, _, head, _) = card_diff_repo().await?;
    let repo = dir.path();
    let marker = dir.path().join("ran.marker");
    let script = dir.path().join(".git/evil.sh");
    tokio::fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .await?;
    tokio::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).await?;
    let script = script.to_string_lossy().into_owned();
    for (key, value) in [
        ("diff.external", &script),
        ("diff.evil.textconv", &script),
        ("diff.evil.command", &script),
        ("core.fsmonitor", &script),
    ] {
        run_git_test(repo, &["config", key, value]).await?;
    }
    tokio::fs::write(repo.join(".gitattributes"), "* diff=evil\n").await?;
    card_diff(repo, DiffFrom::Commit(&base), &head).await?;
    file_lines(
        repo,
        &head,
        "modified.txt",
        (1, 3),
        &flow_engine::mask_secrets,
    )
    .await?;
    assert!(
        !marker.exists(),
        "the review diff started the repository's external diff driver"
    );
    run_git_test(repo, &["diff", &base, &head]).await?;
    assert!(
        marker.exists(),
        "the trap would have fired for a plain git diff"
    );
    let short = &head[..12];
    for commit in ["HEAD", "--output=/tmp/x", "-p", short] {
        let refused = card_diff(repo, DiffFrom::MergeBaseWith(&base), commit).await;
        assert!(
            matches!(refused, Err(ContractError::InvalidInput(_))),
            "{commit}"
        );
        let refused = file_raw(repo, commit, "modified.txt").await;
        assert!(
            matches!(refused, Err(ContractError::InvalidInput(_))),
            "{commit}"
        );
    }
    for path in ["../outside.txt", "/etc/passwd", "a/../../x"] {
        let refused = file_raw(repo, &head, path).await;
        assert!(
            matches!(refused, Err(ContractError::InvalidInput(_))),
            "{path}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn line_windows_and_raw_files_are_read_from_git_objects_under_caps() -> TestResult {
    let (dir, _, _, head, _) = card_diff_repo().await?;
    let repo = dir.path();
    let window = file_lines(
        repo,
        &head,
        "big.txt",
        (1000, 10),
        &flow_engine::mask_secrets,
    )
    .await?;
    let got: Vec<_> = window
        .lines
        .iter()
        .map(|l| (l.text.as_str(), l.new_line))
        .collect();
    assert_eq!(
        (window.start_line, got),
        (
            1000,
            vec![("big 1000", Some(1000)), ("big 1001", Some(1001))]
        )
    );
    let capped = file_lines(
        repo,
        &head,
        "big.txt",
        (1, 10_000),
        &flow_engine::mask_secrets,
    )
    .await?;
    assert_eq!(capped.lines.len(), usize::try_from(MAX_WINDOW_LINES)?);
    assert_eq!((window.ended, capped.ended), (Some(true), Some(false)));
    assert!(
        file_lines(repo, &head, "big.txt", (0, 1), &flow_engine::mask_secrets)
            .await
            .is_err()
    );
    // The checkout is on main, where image.png still has its base bytes; the read is the card's.
    tokio::fs::write(repo.join("image.png"), [9, 9]).await?;
    let cases: [(&str, &[u8]); 4] = [
        ("image.png", &[0, 1, 3]),
        ("a b.txt", b"space\n"),
        ("\u{e9}t\u{e9}.txt", b"accent\n"),
        ("-dash.txt", b"dash\n"),
    ];
    for (path, body) in cases {
        assert_eq!(file_raw(repo, &head, path).await?, body, "{path}");
    }
    Ok(())
}

/// A window of lines never follows a link out of the repository and never reads a binary file
/// as text: both are refused with one sentence; the raw bytes of a link stay its own text.
#[tokio::test]
async fn line_windows_refuse_links_and_binary_files() -> TestResult {
    let dir = TempDir::new()?;
    let repo = dir.path();
    run_git_test(repo, &["init", "-q", "-b", "main"]).await?;
    tokio::fs::write(repo.join("text.txt"), b"one\ntwo\n").await?;
    tokio::fs::write(repo.join("blob.bin"), b"head\0tail\n").await?;
    tokio::fs::symlink("../../../etc/hosts", repo.join("out")).await?;
    let head = commit_files(repo, &[], "files").await?;
    let text = file_lines(repo, &head, "text.txt", (1, 10), &flow_engine::mask_secrets).await?;
    assert_eq!(text.lines.len(), 2);
    for (path, needle) in [("out", "is a link"), ("blob.bin", "is a binary file")] {
        let refused = file_lines(repo, &head, path, (1, 10), &flow_engine::mask_secrets).await;
        let Err(ContractError::InvalidInput(msg)) = refused else {
            return Err(format!("{path}: expected a refusal, got {refused:?}").into());
        };
        assert!(msg.contains(needle), "{path}: {msg}");
    }
    assert_eq!(file_raw(repo, &head, "out").await?, b"../../../etc/hosts");
    Ok(())
}

/// A window also ends at a byte budget: a minified line is cut, and `ended` says whether more
/// lines follow, so a short window is never taken for the end of the file.
#[tokio::test]
async fn line_windows_stop_at_a_byte_budget_and_say_when_they_end() -> TestResult {
    let dir = TempDir::new()?;
    let repo = dir.path();
    run_git_test(repo, &["init", "-q", "-b", "main"]).await?;
    // Three-byte characters: the budget falls inside one, so the cut steps back to a boundary.
    let minified = format!("{}\nb\nc\n", "€".repeat(MAX_WINDOW_BYTES / 3 + 1));
    let wide = "x".repeat(1023) + "\n";
    let head = commit_files(
        repo,
        &[
            ("min.js", minified.as_bytes()),
            ("wide.txt", wide.repeat(600).as_bytes()),
        ],
        "files",
    )
    .await?;
    let read = |path: &'static str, start: u32| {
        file_lines(repo, &head, path, (start, 500), &flow_engine::mask_secrets)
    };
    let first = read("min.js", 1).await?;
    let [cut] = first.lines.as_slice() else {
        return Err(format!("one cut line expected, got {}", first.lines.len()).into());
    };
    assert!(cut.text.ends_with(LINE_CUT_MARK));
    let kept = cut.text.trim_end_matches(LINE_CUT_MARK);
    assert!(kept.len() < MAX_WINDOW_BYTES && kept.chars().all(|c| c == '€'));
    assert_eq!(first.ended, Some(false));
    let rest = read("min.js", 2).await?;
    let texts: Vec<_> = rest.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!((texts, rest.ended), (vec!["b", "c"], Some(true)));
    let wide_window = read("wide.txt", 1).await?;
    assert_eq!(wide_window.lines.len(), MAX_WINDOW_BYTES / 1023);
    assert_eq!(wide_window.ended, Some(false));
    Ok(())
}

#[tokio::test]
async fn card_diff_never_refuses_whole_and_enforces_line_budget() -> TestResult {
    use flow_git_cas::diff::{DiffLimits, card_diff_within, one_file};
    let dir = TempDir::new()?;
    let repo = dir.path();
    run_git_test(repo, &["init", "-q", "-b", "main"]).await?;
    let base = commit_files(repo, &[("seed.txt", b"seed\n")], "base").await?;
    let lines = |p: &str, n: usize| {
        use std::fmt::Write as _;
        (1..=n).fold(String::new(), |mut s, i| {
            let _ = writeln!(s, "{p} {i}");
            s
        })
    };

    // One very large text file beside three small ones: lists 4, shows 3, and the large one loads.
    let big = lines("big", 120);
    let head = commit_files(
        repo,
        &[
            ("a_big.txt", big.as_bytes()),
            ("b.txt", b"b1\nb2\n"),
            ("c.txt", b"c1\nc2\n"),
            ("d.txt", b"d1\nd2\n"),
        ],
        "large and small",
    )
    .await?;
    let limits = DiffLimits {
        large_file_changed_lines: 40,
        large_patch_bytes: 400,
        max_diff_lines: 80,
        max_diff_bytes: 100_000,
        max_file_patch_bytes: 4_000,
    };
    let diff = card_diff_within(repo, DiffFrom::Commit(&base), &head, limits, None).await?;
    let shown: Vec<_> = diff
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.is_large_or_generated, f.hunks.is_some()))
        .collect();
    assert_eq!(
        shown,
        vec![
            ("a_big.txt", true, false),
            ("b.txt", false, true),
            ("c.txt", false, true),
            ("d.txt", false, true),
        ]
    );
    let load_limits = DiffLimits {
        max_diff_lines: 200,
        ..limits
    };
    let single = card_diff_within(
        repo,
        DiffFrom::Commit(&base),
        &head,
        load_limits,
        Some("a_big.txt"),
    )
    .await?;
    let loaded = one_file(single.files, "a_big.txt")?.ok_or("missing a_big.txt")?;
    assert_eq!(loaded.patch_hash, diff.files[0].patch_hash);
    assert!(loaded.hunks.is_some());
    let too_big = DiffLimits {
        max_file_patch_bytes: 200,
        ..load_limits
    };
    let single_refused = card_diff_within(
        repo,
        DiffFrom::Commit(&base),
        &head,
        too_big,
        Some("a_big.txt"),
    )
    .await?;
    assert!(matches!(
        one_file(single_refused.files, "a_big.txt"),
        Err(ContractError::InvalidInput(m)) if m.contains("too large")
    ));

    // Over the line budget: fills the first files in order and leaves the rest to load;
    // changing an unfilled file still changes its patch_hash.
    let base2 = head;
    let ten = lines("row", 10);
    let head2 = commit_files(
        repo,
        &[
            ("f1.txt", ten.as_bytes()),
            ("f2.txt", ten.as_bytes()),
            ("f3.txt", ten.as_bytes()),
            ("f4.txt", ten.as_bytes()),
        ],
        "four files",
    )
    .await?;
    let budget = DiffLimits {
        large_file_changed_lines: 50,
        large_patch_bytes: 10_000,
        max_diff_lines: 22,
        max_diff_bytes: 100_000,
        max_file_patch_bytes: 10_000,
    };
    let over = card_diff_within(repo, DiffFrom::Commit(&base2), &head2, budget, None).await?;
    let states: Vec<_> = over
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.is_large_or_generated, f.hunks.is_some()))
        .collect();
    assert_eq!(
        states,
        vec![
            ("f1.txt", false, true),
            ("f2.txt", false, true),
            ("f3.txt", true, false),
            ("f4.txt", true, false),
        ]
    );
    // The byte budget of one answer works like the line budget: nothing fits in one byte, and a
    // file left out for it still loads by itself.
    let tight = DiffLimits {
        max_diff_lines: 1_000,
        max_diff_bytes: 1,
        ..budget
    };
    let none = card_diff_within(repo, DiffFrom::Commit(&base2), &head2, tight, None).await?;
    let left_out = |f: &flow_contracts::CardDiffFile| f.is_large_or_generated && f.hunks.is_none();
    assert!(none.files.len() == 4 && none.files.iter().all(left_out));
    let f1 = card_diff_within(
        repo,
        DiffFrom::Commit(&base2),
        &head2,
        tight,
        Some("f1.txt"),
    );
    assert!(one_file(f1.await?.files, "f1.txt")?.is_some_and(|f| f.hunks.is_some()));
    let f3_single = card_diff_within(
        repo,
        DiffFrom::Commit(&base2),
        &head2,
        budget,
        Some("f3.txt"),
    )
    .await?;
    let f3 = one_file(f3_single.files, "f3.txt")?.ok_or("missing f3.txt")?;
    assert_eq!(f3.patch_hash, over.files[2].patch_hash);
    assert!(f3.hunks.is_some());
    let head3 = commit_files(
        repo,
        &[("f3.txt", format!("{ten}extra\n").as_bytes())],
        "edit f3",
    )
    .await?;
    let after = card_diff_within(repo, DiffFrom::Commit(&base2), &head3, budget, None).await?;
    assert!(after.files[2].hunks.is_none() && after.files[2].is_large_or_generated);
    assert_ne!(after.files[2].patch_hash, over.files[2].patch_hash);
    assert_eq!(after.files[3].patch_hash, over.files[3].patch_hash);
    Ok(())
}

#[tokio::test]
async fn file_raw_and_lines_refuse_missing_path_and_submodule_plainly() -> TestResult {
    let dir = TempDir::new()?;
    let repo = dir.path();
    run_git_test(repo, &["init", "-q", "-b", "main"]).await?;
    let base = commit_files(repo, &[("deleted.txt", b"bye\n")], "base").await?;
    tokio::fs::remove_file(repo.join("deleted.txt")).await?;
    tokio::fs::create_dir_all(repo.join("dir")).await?;
    tokio::fs::write(repo.join("dir/added.txt"), b"hi\n").await?;
    run_git_test(repo, &["add", "-A"]).await?;
    let sub_a = format!("160000,{base},libs/sub");
    run_git_test(repo, &["update-index", "--add", "--cacheinfo", &sub_a]).await?;
    let id = [
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@local",
        "-c",
        "commit.gpgsign=false",
    ];
    run_git_test(repo, &[&id[..], &["commit", "-q", "-m", "head"]].concat()).await?;
    let head = run_git_test(repo, &["rev-parse", "HEAD"]).await?;
    assert_eq!(file_raw(repo, &head, "dir/added.txt").await?, b"hi\n");
    let repo_str = repo.display().to_string();
    let cases = [
        (
            base.as_str(),
            "dir/added.txt",
            "does not exist at that commit.",
        ),
        (
            head.as_str(),
            "deleted.txt",
            "does not exist at that commit.",
        ),
        (head.as_str(), "libs/sub", "submodule"),
        (head.as_str(), "dir", "folder"),
    ];
    for (commit, path, needle) in cases {
        for err in [
            file_raw(repo, commit, path).await.err().ok_or(path)?,
            file_lines(repo, commit, path, (1, 5), &flow_engine::mask_secrets)
                .await
                .err()
                .ok_or(path)?,
        ] {
            let ContractError::InvalidInput(msg) = err else {
                return Err(format!("expected InvalidInput for {path}, got {err:?}").into());
            };
            assert!(msg.contains(needle), "{path}: {msg}");
            assert!(
                !msg.contains("fatal:") && !msg.contains(&repo_str),
                "leaked git stderr or path: {msg}"
            );
        }
    }
    Ok(())
}

/// The prerequisite commits a bundle file names (`-<sha>` lines of its header).
async fn bundle_prerequisites(bundle: &Path) -> TestResult<Vec<String>> {
    let bytes = tokio::fs::read(bundle).await?;
    let header_end = bytes
        .windows(2)
        .position(|w| w == b"\n\n")
        .ok_or("bundle header has no end")?;
    let header = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    Ok(header
        .lines()
        .filter_map(|l| l.strip_prefix('-'))
        .map(|l| l.split_whitespace().next().unwrap_or_default().to_owned())
        .collect())
}

#[tokio::test]
async fn export_bundle_holds_session_commits_only_and_refuses_user_history() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("user-repo");
    let base = init_temp_git_repo(&repo).await?;
    let out = tmp.path().join("workspace.bundle");

    // A session ref that holds nothing of its own, then a user branch asked for: omitted.
    run_git_test(&repo, &["branch", "prometheon/session-0a1b2c3d"]).await?;
    let refs = vec!["prometheon/session-0a1b2c3d".to_owned()];
    let req = ExportBundleRequest {
        repo: &repo,
        session_refs: &refs,
        session_created_repo: false,
        out_file: &out,
    };
    assert_eq!(
        create_export_bundle(req).await?,
        ExportBundleOutcome::Omitted(BundleOmitReason::NoSessionCommits)
    );
    let user = vec!["main".to_owned()];
    let asked_user = ExportBundleRequest {
        session_refs: &user,
        ..req
    };
    assert_eq!(
        create_export_bundle(asked_user).await?,
        ExportBundleOutcome::Omitted(BundleOmitReason::RefNotSessionScoped)
    );
    assert!(!out.exists(), "an omitted bundle writes no file");

    // The session commits on its branch: the bundle holds that commit, cut at the user's head.
    run_git_test(&repo, &["switch", "-q", "prometheon/session-0a1b2c3d"]).await?;
    tokio::fs::write(
        repo.join("src/lib.rs"),
        "pub fn value() -> i32 {\n    1\n}\n",
    )
    .await?;
    run_git_test(&repo, &["commit", "-qam", "session work"]).await?;
    let outcome = create_export_bundle(req).await?;
    assert_eq!(
        outcome,
        ExportBundleOutcome::Bundled {
            refs: vec!["refs/heads/prometheon/session-0a1b2c3d".to_owned()],
            user_history_excluded: true,
        }
    );
    assert_eq!(
        bundle_prerequisites(&out).await?,
        vec![base.commit_sha.clone()]
    );
    let heads = run_git_test(&repo, &["bundle", "list-heads", &out.to_string_lossy()]).await?;
    assert!(!heads.contains("refs/heads/main"), "{heads}");

    // Not a session-created repository: its root commit is older than a session started now.
    assert!(!is_session_created_repo(&repo, i64::MAX / 2).await);
    assert!(is_session_created_repo(&repo, 0).await);
    assert!(!is_session_created_repo(tmp.path(), 0).await);
    Ok(())
}

/// The heads a bundle file holds, as `<sha> <ref>` lines.
async fn bundle_heads(repo: &Path, bundle: &Path) -> TestResult<String> {
    run_git_test(repo, &["bundle", "list-heads", &bundle.to_string_lossy()]).await
}

#[tokio::test]
async fn export_bundle_of_a_session_created_repo_holds_the_session_refs_only() -> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("made-by-session");
    let base = init_temp_git_repo(&repo).await?;
    let out = tmp.path().join("workspace.bundle");
    // The user's refs: a branch with a commit of its own, a tag on it and a stash.
    run_git_test(&repo, &["switch", "-qc", "feature"]).await?;
    tokio::fs::write(repo.join("src/user.rs"), "pub fn user() {}\n").await?;
    run_git_test(&repo, &["add", "-A"]).await?;
    run_git_test(&repo, &["commit", "-qm", "user feature"]).await?;
    run_git_test(&repo, &["tag", "v1"]).await?;
    run_git_test(&repo, &["switch", "-q", "main"]).await?;
    tokio::fs::write(repo.join("src/lib.rs"), "pub fn stashed() {}\n").await?;
    run_git_test(&repo, &["stash", "-q"]).await?;
    let session_branch = "prometheon/session-0a1b2c3d";
    run_git_test(&repo, &["switch", "-qc", session_branch]).await?;
    tokio::fs::write(repo.join("src/lib.rs"), "pub fn session() {}\n").await?;
    run_git_test(&repo, &["commit", "-qam", "session work"]).await?;
    let session_head = run_git_test(&repo, &["rev-parse", "HEAD"]).await?;
    run_git_test(&repo, &["switch", "-q", "main"]).await?;

    let refs = vec![session_branch.to_owned()];
    let req = ExportBundleRequest {
        repo: &repo,
        session_refs: &refs,
        session_created_repo: true,
        out_file: &out,
    };
    assert_eq!(
        create_export_bundle(req).await?,
        ExportBundleOutcome::Bundled {
            refs: vec![format!("refs/heads/{session_branch}")],
            user_history_excluded: true,
        }
    );
    // No user branch, tag, stash or HEAD, and none of their commits: cut at the user's main.
    assert_eq!(
        bundle_heads(&repo, &out).await?,
        format!("{session_head} refs/heads/{session_branch}")
    );
    assert_eq!(bundle_prerequisites(&out).await?, vec![base.commit_sha]);
    let no_refs = ExportBundleRequest {
        session_refs: &[],
        ..req
    };
    assert_eq!(
        create_export_bundle(no_refs).await?,
        ExportBundleOutcome::Omitted(BundleOmitReason::NoSessionRefs),
        "a session-created repository is never bundled whole"
    );

    // A repository with no ref but the session's: the session refs' whole history.
    let solo = tmp.path().join("solo");
    init_temp_git_repo(&solo).await?;
    run_git_test(&solo, &["branch", "-m", "main", session_branch]).await?;
    let solo_req = ExportBundleRequest { repo: &solo, ..req };
    assert_eq!(
        create_export_bundle(solo_req).await?,
        ExportBundleOutcome::Bundled {
            refs: vec![format!("refs/heads/{session_branch}")],
            user_history_excluded: false,
        }
    );
    assert!(bundle_prerequisites(&out).await?.is_empty());
    let users = ExportBundleRequest {
        session_created_repo: false,
        ..solo_req
    };
    assert_eq!(
        create_export_bundle(users).await?,
        ExportBundleOutcome::Omitted(BundleOmitReason::UserRepositoryHistory)
    );

    let plain = tmp.path().join("plain");
    tokio::fs::create_dir_all(&plain).await?;
    let not_git = ExportBundleRequest {
        repo: &plain,
        session_created_repo: false,
        ..req
    };
    assert_eq!(
        create_export_bundle(not_git).await?,
        ExportBundleOutcome::Omitted(BundleOmitReason::NotAGitRepository)
    );
    Ok(())
}

#[tokio::test]
async fn export_bundle_cut_keeps_out_a_commit_a_tag_or_remote_still_reaches_after_an_amend()
-> TestResult {
    let tmp = TempDir::new()?;
    let repo = tmp.path().join("user-repo");
    let root = init_temp_git_repo(&repo).await?;
    let out = tmp.path().join("workspace.bundle");
    tokio::fs::write(repo.join("src/lib.rs"), "pub fn base() {}\n").await?;
    run_git_test(&repo, &["commit", "-qam", "base"]).await?;
    let base = run_git_test(&repo, &["rev-parse", "HEAD"]).await?;
    run_git_test(&repo, &["tag", "v1"]).await?;
    let session_branch = "prometheon/session-0a1b2c3d";
    run_git_test(&repo, &["switch", "-qc", session_branch]).await?;
    tokio::fs::write(repo.join("src/lib.rs"), "pub fn session() {}\n").await?;
    run_git_test(&repo, &["commit", "-qam", "session work"]).await?;
    // The user amends the base: main no longer reaches `base`, the tag still does.
    run_git_test(&repo, &["switch", "-q", "main"]).await?;
    run_git_test(&repo, &["commit", "-q", "--amend", "-m", "base, amended"]).await?;
    assert_ne!(run_git_test(&repo, &["rev-parse", "HEAD"]).await?, base);

    let refs = vec![session_branch.to_owned()];
    let req = ExportBundleRequest {
        repo: &repo,
        session_refs: &refs,
        session_created_repo: false,
        out_file: &out,
    };
    let bundled = ExportBundleOutcome::Bundled {
        refs: vec![format!("refs/heads/{session_branch}")],
        user_history_excluded: true,
    };
    assert_eq!(create_export_bundle(req).await?, bundled);
    assert_eq!(bundle_prerequisites(&out).await?, vec![base.clone()]);

    // The tag goes and a remote-tracking ref holds the old base: still cut there.
    run_git_test(&repo, &["tag", "-d", "v1"]).await?;
    run_git_test(&repo, &["update-ref", "refs/remotes/origin/main", &base]).await?;
    assert_eq!(create_export_bundle(req).await?, bundled);
    assert_eq!(bundle_prerequisites(&out).await?, vec![base]);

    // With neither, only main marks the user's history and the old base rides along.
    run_git_test(&repo, &["update-ref", "-d", "refs/remotes/origin/main"]).await?;
    assert_eq!(create_export_bundle(req).await?, bundled);
    assert_eq!(bundle_prerequisites(&out).await?, vec![root.commit_sha]);
    Ok(())
}

#[tokio::test]
async fn blob_sweep_lists_and_unlinks_only_plain_readonly_blobs_inside_the_store() -> TestResult {
    let dir = TempDir::new()?;
    let store = FsAssetStore::new(dir.path().join("assets"));
    let node = NodeId::from("sweeper");
    let before = now_unix_ms();
    let kept = (store.put_bytes(b"kept", "a.txt", AssetKind::Text, "text/plain", &node)).await?;
    let gone = (store.put_bytes(b"gone!", "b.txt", AssetKind::Text, "text/plain", &node)).await?;
    let after = now_unix_ms();
    let gone_path = store.blob_path(&gone.hash)?;
    assert!(
        tokio::fs::metadata(&gone_path)
            .await?
            .permissions()
            .readonly()
    );

    // Links at a blob's place, and a shard folder that is a link, both lead outside the store.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut links: Vec<(Blake3Hash, PathBuf)> = Vec::new();
    #[cfg(unix)]
    for (bytes, link_the_shard) in [(&b"outside file"[..], false), (b"outside shard", true)] {
        let hash = Blake3Hash::new(blake3::hash(bytes).to_hex().to_string());
        let (a, b) = (&hash.as_str()[0..2], &hash.as_str()[2..4]);
        let outside_dir = dir.path().join(format!("outside-{a}{b}"));
        tokio::fs::create_dir_all(&outside_dir).await?;
        let outside = outside_dir.join(hash.as_str());
        tokio::fs::write(&outside, bytes).await?;
        let shard = store.root_dir().join("blobs").join(a).join(b);
        if link_the_shard {
            tokio::fs::create_dir_all(store.root_dir().join("blobs").join(a)).await?;
            std::os::unix::fs::symlink(&outside_dir, &shard)?;
        } else {
            tokio::fs::create_dir_all(&shard).await?;
            std::os::unix::fs::symlink(&outside, shard.join(hash.as_str()))?;
        }
        links.push((hash, outside));
    }

    let listed = store.list_blobs().await?;
    let mut expected = vec![(kept.hash.clone(), 4), (gone.hash.clone(), 5)];
    expected.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    let seen: Vec<(Blake3Hash, u64)> = (listed.iter())
        .map(|blob| (blob.hash.clone(), blob.size_bytes))
        .collect();
    assert_eq!(seen, expected, "links are never listed");
    for blob in &listed {
        let at = blob.modified_at_utc_ms;
        assert!(
            at >= before - 2_000 && at <= after + 2_000,
            "{at} not in {before}..{after}"
        );
    }

    for (hash, outside) in &links {
        assert!(store.delete_blob(hash).await.is_err(), "a link is refused");
        assert!(
            tokio::fs::try_exists(outside).await?,
            "what a link leads to stays"
        );
    }
    assert!(store.delete_blob(&gone.hash).await?);
    assert!(!tokio::fs::try_exists(&gone_path).await?);
    assert!(
        !store.delete_blob(&gone.hash).await?,
        "a missing blob is no error"
    );
    let shard = gone_path.parent().ok_or("no shard")?;
    assert!(tokio::fs::metadata(shard).await?.is_dir(), "folders stay");
    let left: Vec<Blake3Hash> = (store.list_blobs().await?.into_iter())
        .map(|blob| blob.hash)
        .collect();
    assert_eq!(left, vec![kept.hash.clone()]);
    for (hash, _) in &links {
        let place = store.root_dir().join("blobs");
        let link = place.join(&hash.as_str()[0..2]).join(&hash.as_str()[2..4]);
        assert!(
            tokio::fs::symlink_metadata(link.join(hash.as_str()))
                .await
                .is_ok()
        );
    }
    Ok(())
}

#[tokio::test]
async fn undelivered_app_branches_are_listed_and_only_named_free_ones_deleted() -> TestResult {
    let dir = TempDir::new()?;
    let repo = dir.path().join("repo");
    init_temp_git_repo(&repo).await?;
    let base = run_git_test(&repo, &["rev-parse", "main"]).await?;
    let mut heads = std::collections::BTreeMap::new();
    for (branch, commits) in [
        ("prometheon/session-aaaaaaaa", 2),
        ("prometheon/session-bbbbbbbb", 1),
        ("prometheon/card-aaaaaaaa-done", 0),
        ("prometheon/run-11111111/node", 1),
        ("feature/prometheon/session-cccccccc", 1),
    ] {
        let mut head = base.clone();
        for n in 0..commits {
            let msg = format!("{branch} {n}");
            let args = ["commit-tree", "main^{tree}", "-p", &head, "-m", &msg];
            head = run_git_test(&repo, &args).await?;
        }
        run_git_test(&repo, &["branch", branch, &head]).await?;
        heads.insert(branch, head);
    }
    let open = dir.path().join("open-run");
    let open_arg = open.to_str().ok_or("path")?;
    run_git_test(
        &repo,
        &["worktree", "add", open_arg, "prometheon/run-11111111/node"],
    )
    .await?;

    let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
    let listed = driver
        .undelivered_branches(&repo, "main", "prometheon/")
        .await?;
    let listed: Vec<(&str, u32)> = (listed.iter())
        .map(|b| (b.branch.as_str(), b.undelivered_commits))
        .collect();
    assert_eq!(
        listed,
        [
            ("prometheon/run-11111111/node", 1),
            ("prometheon/session-aaaaaaaa", 2),
            ("prometheon/session-bbbbbbbb", 1),
        ],
        "a delivered app branch and every user branch are left out"
    );
    let one = driver
        .undelivered_branches(&repo, "main", "prometheon/session-b")
        .await?;
    assert_eq!(one.len(), 1);
    assert!(
        (driver.undelivered_branches(&repo, "main", "feature/"))
            .await
            .is_err()
    );

    let named = [
        "prometheon/session-aaaaaaaa",
        "prometheon/run-11111111/node",
        "feature/prometheon/session-cccccccc",
        "main",
    ]
    .map(str::to_owned);
    let deleted = driver.delete_app_branches(&repo, &named).await?;
    assert_eq!(deleted, ["prometheon/session-aaaaaaaa"]);
    let left = run_git_test(&repo, &["for-each-ref", "--format=%(refname:short)"]).await?;
    let left: Vec<&str> = left.lines().collect();
    assert_eq!(
        left,
        [
            "feature/prometheon/session-cccccccc",
            "main",
            "prometheon/card-aaaaaaaa-done",
            "prometheon/run-11111111/node",
            "prometheon/session-bbbbbbbb",
        ],
        "the checked-out, unnamed and user branches stay"
    );
    let gone_head = heads.get("prometheon/session-aaaaaaaa").ok_or("head")?;
    run_git_test(
        &repo,
        &["cat-file", "-e", &format!("{gone_head}^{{commit}}")],
    )
    .await?;
    assert!(tokio::fs::try_exists(open.join("src/lib.rs")).await?);
    assert_eq!(run_git_test(&repo, &["status", "--porcelain"]).await?, "");
    assert_eq!(run_git_test(&repo, &["rev-parse", "main"]).await?, base);
    Ok(())
}

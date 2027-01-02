#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use flow_contracts::{
    HarnessCapabilities, HarnessId, LibraryItemId, LibraryItemKind, LibrarySourceId,
    LibrarySourceKind, LibrarySourceRecord, LocalMcpServerConfig, WorkspacePaths,
};
use flow_daemon::{
    DaemonDb, DaemonError,
    library_db::LibraryConfigStore,
    library_fetch::{
        compute_source_update_diff, ensure_workspace_source_dir, preview_library_source,
        walk_library_files,
    },
};
use flow_engine::library_scan::{MAX_LIBRARY_FILE_BYTES, scan_library_tree};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn test_capabilities() -> BTreeMap<HarnessId, HarnessCapabilities> {
    BTreeMap::from([(
        HarnessId::new("claude"),
        HarnessCapabilities {
            mcp: true,
            system_prompt: true,
            ..HarnessCapabilities::default()
        },
    )])
}

fn run_git_fixture(repo: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=Prometheon Test",
            "-c",
            "user.email=test@prometheon.local",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(unix)]
#[test]
fn symlink_escaping_outside_source_root_is_rejected() -> TestResult {
    let temp = TempDir::new()?;
    let outside = temp.path().join("outside");
    let source = temp.path().join("source");
    std::fs::create_dir_all(&outside)?;
    std::fs::create_dir_all(&source)?;
    std::fs::write(outside.join("secret.txt"), "do-not-read")?;
    std::fs::write(source.join("SKILL.md"), "# Valid Skill\nSafe content")?;

    std::os::unix::fs::symlink(outside.join("secret.txt"), source.join("escape.md"))?;

    let err = match walk_library_files(&source, None) {
        Ok(_) => return Err("expected escaping symlink to be rejected".into()),
        Err(err) => err,
    };
    let DaemonError::FieldValidation(fields) = err else {
        return Err(format!("expected FieldValidation, got {err:?}").into());
    };
    assert_eq!(fields[0].code, "symlink_escape");
    Ok(())
}

#[test]
fn oversized_files_have_none_content_and_builtin_plugins_discover_knowledge() -> TestResult {
    let temp = TempDir::new()?;
    let source_dir = temp.path().join("source");
    std::fs::create_dir_all(&source_dir)?;
    std::fs::write(source_dir.join("SKILL.md"), "# Small Skill\nReadable body.")?;
    let oversized = vec![b'a'; MAX_LIBRARY_FILE_BYTES + 128];
    std::fs::write(source_dir.join("huge-bundle.txt"), oversized)?;

    let (entries, truncated) = walk_library_files(&source_dir, None)?;
    assert!(!truncated);
    let huge = entries
        .iter()
        .find(|e| e.rel_path == "huge-bundle.txt")
        .ok_or("missing huge-bundle.txt")?;
    assert_eq!(huge.size_bytes, (MAX_LIBRARY_FILE_BYTES + 128) as u64);
    assert!(
        huge.content.is_none(),
        "oversized file content must be None"
    );

    let skill = entries
        .iter()
        .find(|e| e.rel_path == "SKILL.md")
        .ok_or("missing SKILL.md")?;
    assert!(skill.content.is_some());

    let data_dir = temp.path().join("data");
    let fixture_plugins_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins");
    let store = LibraryConfigStore::with_plugins_dir(&data_dir, &fixture_plugins_dir);
    let discovered = store.discover_builtin_plugin_sources();
    assert!(!discovered.is_empty(), "expected fixture plugins in dir");

    let caps = test_capabilities();
    let mut found_fixture = false;
    for (record, dir) in &discovered {
        assert_eq!(record.kind, LibrarySourceKind::BuiltinPlugin);
        assert!(record.id.as_str().starts_with("src_builtin_"));
        let (files, _) = walk_library_files(dir, None)?;
        let (items, _, _) = scan_library_tree(&record.id, &files, &[], &caps);
        if let Some(plugin) = items.iter().find(|item| {
            item.kind == LibraryItemKind::Plugin
                && item
                    .plugin_manifest
                    .as_ref()
                    .is_some_and(|m| m.plugin_id == "fixture-notes")
        }) {
            found_fixture = true;
            let mut stored = record.clone();
            stored.enabled_item_ids.push(plugin.id.clone());
            store.upsert_source(stored)?;
            let rediscovered = store.discover_builtin_plugin_sources();
            let merged = rediscovered
                .iter()
                .find(|(r, _)| r.id == record.id)
                .map(|(r, _)| r)
                .ok_or("missing merged builtin plugin")?;
            assert_eq!(merged.enabled_item_ids, vec![plugin.id.clone()]);
        }
    }
    assert!(
        found_fixture,
        "expected tests/fixtures/plugins/fixture-notes/prometheon-plugin.json to be discovered as Plugin"
    );
    Ok(())
}

#[tokio::test]
async fn git_fixture_preview_workspace_clone_diff_and_hc8_store() -> TestResult {
    let temp = TempDir::new()?;
    let fixture_repo = temp.path().join("fixture-repo");
    std::fs::create_dir_all(&fixture_repo)?;
    run_git_fixture(&fixture_repo, &["init", "-b", "main"])?;

    std::fs::write(
        fixture_repo.join("SKILL.md"),
        "---\nname: Fixture Skill\ndescription: Initial skill\n---\n# Fixture Skill\n",
    )?;
    run_git_fixture(&fixture_repo, &["add", "."])?;
    run_git_fixture(&fixture_repo, &["commit", "-m", "initial skill"])?;
    let commit1 = run_git_fixture(&fixture_repo, &["rev-parse", "HEAD"])?;

    let caps = test_capabilities();
    let fake_gh_url = "https://github.com/prometheon-test/fixture-library";
    let repo_override = fixture_repo.to_string_lossy().into_owned();
    let preview1 = preview_library_source(fake_gh_url, &[], &caps, Some(&repo_override)).await?;
    assert_eq!(preview1.kind, LibrarySourceKind::GitHub);
    assert_eq!(preview1.pinned_commit.as_deref(), Some(commit1.as_str()));
    assert_eq!(preview1.items.len(), 1);
    assert_eq!(preview1.items[0].kind, LibraryItemKind::Skill);

    let data_dir = temp.path().join("flow-data");
    let workspace_root = temp.path().join("workspace");
    std::fs::create_dir_all(&workspace_root)?;
    let workspace_paths = WorkspacePaths::of(&workspace_root);
    let store = LibraryConfigStore::new(&data_dir);

    let mut source = LibrarySourceRecord {
        id: LibrarySourceId::new("lsrc_fixture"),
        kind: LibrarySourceKind::GitHub,
        location: fake_gh_url.to_owned(),
        subpath: None,
        git_ref: Some("main".to_owned()),
        pinned_commit: Some(commit1.clone()),
        enabled_item_ids: vec![LibraryItemId::new("lsrc_fixture--Skill--SKILL.md")],
        added_at_utc_ms: 1_700_000_000_000,
    };
    store.upsert_source(source.clone())?;
    store.upsert_local_mcp(LocalMcpServerConfig {
        id: LibraryItemId::new("mcp_local_1"),
        name: "Local MCP".to_owned(),
        command: "node".to_owned(),
        args: vec!["server.mjs".to_owned()],
        env_names: vec!["MY_RUNTIME_VAR".to_owned()],
        enabled: true,
        one_at_a_time: None,
    })?;
    store.set_plugin_settings("knowledge", serde_json::json!({ "note_limit": 20 }))?;

    let clone_dir =
        ensure_workspace_source_dir(&workspace_paths, &source, Some(&repo_override)).await?;
    assert_eq!(
        clone_dir,
        workspace_paths
            .library_source_dir(&source.id)
            .ok_or("missing library_source_dir")?
    );
    assert!(clone_dir.join("SKILL.md").is_file());

    // Commit 2: add a command and remove SKILL.md
    std::fs::remove_file(fixture_repo.join("SKILL.md"))?;
    std::fs::create_dir_all(fixture_repo.join("commands"))?;
    std::fs::write(
        fixture_repo.join("commands/audit.md"),
        "# Audit\nRun audit command.",
    )?;
    run_git_fixture(&fixture_repo, &["add", "-A"])?;
    run_git_fixture(
        &fixture_repo,
        &["commit", "-m", "replace skill with command"],
    )?;
    let commit2 = run_git_fixture(&fixture_repo, &["rev-parse", "HEAD"])?;

    // Preview update (apply: false) leaves workspace clone and config untouched
    let dry_diff = compute_source_update_diff(
        &store,
        &workspace_paths,
        &mut source,
        false,
        &[],
        &caps,
        Some(&repo_override),
    )
    .await?;
    assert_eq!(dry_diff.old_commit.as_deref(), Some(commit1.as_str()));
    assert_eq!(dry_diff.new_commit.as_deref(), Some(commit2.as_str()));
    assert_eq!(dry_diff.added.len(), 1);
    assert_eq!(dry_diff.added[0].kind, LibraryItemKind::Command);
    assert_eq!(
        dry_diff.removed_ids,
        vec![LibraryItemId::new("lsrc_fixture--Skill--SKILL.md")]
    );
    assert_eq!(source.pinned_commit.as_deref(), Some(commit1.as_str()));
    assert!(clone_dir.join("SKILL.md").is_file());

    // Apply update (apply: true) advances clone, updates pinned_commit, prunes removed enabled id
    let applied_diff = compute_source_update_diff(
        &store,
        &workspace_paths,
        &mut source,
        true,
        &[],
        &caps,
        Some(&repo_override),
    )
    .await?;
    assert_eq!(applied_diff.new_commit.as_deref(), Some(commit2.as_str()));
    assert_eq!(source.pinned_commit.as_deref(), Some(commit2.as_str()));
    assert!(source.enabled_item_ids.is_empty());
    assert!(!clone_dir.join("SKILL.md").exists());
    assert!(clone_dir.join("commands/audit.md").is_file());

    // Verify atomic library-sources.json (no leftover .tmp files) and zero library tables in state.db
    let persisted = store.load()?;
    assert_eq!(persisted.sources.len(), 1);
    assert_eq!(
        persisted.sources[0].pinned_commit.as_deref(),
        Some(commit2.as_str())
    );
    assert_eq!(persisted.local_mcp_servers.len(), 1);
    let tmp_leftovers: Vec<_> = std::fs::read_dir(&data_dir)?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(tmp_leftovers.is_empty());
    assert!(!data_dir.join("library").exists());

    let db = DaemonDb::connect(&data_dir).await?;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE '%library%'",
    )
    .fetch_all(db.pool())
    .await?;
    assert!(
        tables.is_empty(),
        "HC8 requires zero library tables in state.db, found: {tables:?}"
    );
    db.pool().close().await;
    Ok(())
}

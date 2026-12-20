#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{collections::BTreeMap, path::Path};

use flow_contracts::{
    BACKUP_ARCHIVE_VERSION, BackupArchiveEntry, BackupArchiveManifest, BackupContentCounts,
    Blake3Hash, ProjectId, StorageUsageCategory, UnknownKeys, WorkspacePaths, now_utc_ms,
};
use flow_daemon::{
    DaemonError, WorkspaceDb,
    backup::{
        ARCHIVE_MAGIC, ArchiveInputEntry, CreateBackupOptions, create_workspace_backup,
        preview_workspace_restore, read_verified_archive, restore_workspace_backup,
        scan_workspace_storage_usage, write_archive,
    },
    db::WORKSPACE_SCHEMA_VERSION,
    secret_scan::detect_secret_pattern,
};
use serde_json::json;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[cfg(unix)]
fn file_mode(path: &Path) -> Result<u32, std::io::Error> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::metadata(path)?.permissions().mode() & 0o777)
}

async fn seed_db(db: &WorkspaceDb, session_id: &str, run_id: &str) -> TestResult {
    let sj =
        json!({ "id": session_id, "cards": [{ "id": "crd_1" }, { "id": "crd_2" }] }).to_string();
    sqlx::query("INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms) VALUES (?1, 'active', ?2, 10, 10)")
        .bind(session_id).bind(sj).execute(db.pool()).await?;
    sqlx::query("INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms) VALUES (?1, 'flw_1', '{}', 'Succeeded', 10)")
        .bind(run_id).execute(db.pool()).await?;
    sqlx::query("INSERT INTO session_checkpoints (session_id, turn_id, card_id, attempt, state, checkpoint_json, updated_at_utc_ms) VALUES (?1, 'trn_1', '', 1, 'succeeded', '{}', 20)")
        .bind(session_id).execute(db.pool()).await?;
    Ok(())
}

fn write_raw(path: &Path, manifest: &BackupArchiveManifest, payload: &[u8]) -> TestResult {
    let hdr = serde_json::to_vec(manifest)?;
    let mut raw = Vec::with_capacity(ARCHIVE_MAGIC.len() + 4 + hdr.len() + payload.len());
    raw.extend_from_slice(ARCHIVE_MAGIC);
    raw.extend_from_slice(&u32::try_from(hdr.len())?.to_be_bytes());
    raw.extend_from_slice(&hdr);
    raw.extend_from_slice(payload);
    std::fs::write(path, raw)?;
    Ok(())
}

#[tokio::test]
async fn round_trip_wal_backup_restore_fallback_and_secret_free_archive() -> TestResult {
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(tmp.path());
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    seed_db(&db, "ses_v1", "run_v1").await?;
    for dir in [
        paths.root.join("agents"),
        paths.documents.clone(),
        paths.assets.join("aa"),
    ] {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(
        &paths.settings_file,
        r#"{"schema_version":1,"env_names":["OPENAI_API_KEY","RUST_LOG"]}"#,
    )?;
    std::fs::write(
        paths.root.join("agents/agt_local.json"),
        r#"{"id":"agt_local","env_names":["GITHUB_TOKEN"]}"#,
    )?;
    std::fs::write(paths.documents.join("spec.md"), "# Spec v1\n")?;
    std::fs::write(paths.assets.join("aa/blob.bin"), b"asset-bytes")?;
    let fake_secret = "sk-test1234567890abcdef123456";
    std::fs::write(
        paths.root.join(".env"),
        format!("OPENAI_API_KEY={fake_secret}\n"),
    )?;

    // Keep WAL-mode db open during backup to verify WAL-safe snapshot.
    let created = create_workspace_backup(
        &paths,
        CreateBackupOptions {
            project_id: Some(ProjectId::new("prj_1")),
            workspace_name: Some("demo".into()),
            destination: None,
        },
    )
    .await?;
    #[cfg(unix)]
    assert_eq!(file_mode(&created.path)?, 0o600);
    assert_eq!(
        (
            created.manifest.counts.sessions,
            created.manifest.counts.runs,
            created.manifest.counts.cards
        ),
        (1, 1, 2)
    );
    assert_eq!(
        created
            .manifest
            .extra
            .get("checkpoints")
            .and_then(|v| v.as_array())
            .map(Vec::len),
        Some(1)
    );
    let raw = String::from_utf8_lossy(&std::fs::read(&created.path)?).into_owned();
    assert_eq!(detect_secret_pattern(&raw), None);
    assert!(
        !raw.contains(fake_secret)
            && !read_verified_archive(&created.path)?
                .files
                .contains_key(".env")
    );

    seed_db(&db, "ses_v2", "run_v2").await?;
    db.pool().close().await;
    std::fs::write(
        &paths.settings_file,
        r#"{"schema_version":1,"env_names":["MUTATED"]}"#,
    )?;
    std::fs::remove_file(paths.documents.join("spec.md"))?;
    std::fs::write(paths.documents.join("extra.md"), "stale")?;

    let preview = preview_workspace_restore(&paths, &created.path).await?;
    assert!(preview.creates_fallback_snapshot && paths.documents.join("extra.md").exists());
    assert_eq!(
        (
            preview.replacements.replaced.sessions,
            preview.replacements.incoming.sessions
        ),
        (2, 1)
    );
    assert_eq!(
        (
            preview.replacements.files_replaced,
            preview.replacements.files_added,
            preview.replacements.files_removed
        ),
        (4, 1, 1)
    );

    let fb = restore_workspace_backup(&paths, &created.path)
        .await?
        .fallback_backup_path
        .ok_or("no fallback")?;
    #[cfg(unix)]
    assert_eq!(file_mode(&fb)?, 0o600);
    assert_eq!(read_verified_archive(&fb)?.manifest.counts.sessions, 2);

    let reopened = WorkspaceDb::connect(&paths.store_db).await?;
    let sessions: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions ORDER BY id")
        .fetch_all(reopened.pool())
        .await?;
    let cps: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM session_checkpoints WHERE session_id = 'ses_v1'")
            .fetch_one(reopened.pool())
            .await?;
    assert_eq!((sessions, cps), (vec!["ses_v1".into()], 1));
    assert_eq!(
        std::fs::read_to_string(paths.documents.join("spec.md"))?,
        "# Spec v1\n"
    );
    assert!(
        !paths.documents.join("extra.md").exists()
            && std::fs::read_to_string(&paths.settings_file)?.contains("OPENAI_API_KEY")
    );

    reopened.pool().close().await;
    std::fs::write(
        &paths.settings_file,
        format!(r#"{{"OPENAI_API_KEY":"{fake_secret}"}}"#),
    )?;
    let blocked = tmp.path().join("blocked.prometheon-backup");
    let err = create_workspace_backup(
        &paths,
        CreateBackupOptions {
            destination: Some(blocked.clone()),
            ..Default::default()
        },
    )
    .await;
    assert!(
        matches!(err, Err(DaemonError::FieldValidation(f)) if f[0].code == "forbidden_secret")
            && !blocked.exists()
    );
    Ok(())
}

#[tokio::test]
async fn invalid_and_newer_archives_are_refused_with_zero_data_modification() -> TestResult {
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(&tmp.path().join("ws"));
    std::fs::create_dir_all(&paths.workspace_root)?;
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    seed_db(&db, "ses_live", "run_live").await?;
    db.pool().close().await;
    std::fs::write(
        &paths.settings_file,
        r#"{"schema_version":1,"env_names":["HOME"]}"#,
    )?;
    let base = create_workspace_backup(
        &paths,
        CreateBackupOptions {
            destination: Some(tmp.path().join("good.bak")),
            ..Default::default()
        },
    )
    .await?;
    let (before_db, before_set) = (
        std::fs::read(&paths.store_db)?,
        std::fs::read(&paths.settings_file)?,
    );
    let ver = read_verified_archive(&base.path)?;
    let payload: Vec<u8> = ver
        .manifest
        .entries
        .iter()
        .flat_map(|e| ver.files[&e.path].clone())
        .collect();

    let (p_arch, p_schema, p_corrupt, p_empty, p_trav) = (
        tmp.path().join("arch.bak"),
        tmp.path().join("schema.bak"),
        tmp.path().join("corrupt.bak"),
        tmp.path().join("empty.bak"),
        tmp.path().join("trav.bak"),
    );
    write_raw(
        &p_arch,
        &BackupArchiveManifest {
            archive_version: BACKUP_ARCHIVE_VERSION + 1,
            ..ver.manifest.clone()
        },
        &payload,
    )?;
    write_raw(
        &p_schema,
        &BackupArchiveManifest {
            schema_version: u32::try_from(WORKSPACE_SCHEMA_VERSION)? + 5,
            ..ver.manifest.clone()
        },
        &payload,
    )?;
    let mut bad_bytes = std::fs::read(&base.path)?;
    if let Some(last) = bad_bytes.last_mut() {
        *last ^= 0xff;
    }
    std::fs::write(&p_corrupt, bad_bytes)?;
    write_raw(
        &p_empty,
        &BackupArchiveManifest {
            entries: Vec::new(),
            total_bytes: 0,
            payload_blake3: Blake3Hash::new(blake3::hash(b"").to_hex().to_string()),
            ..ver.manifest.clone()
        },
        b"",
    )?;
    let hx = Blake3Hash::new(blake3::hash(b"x").to_hex().to_string());
    write_raw(
        &p_trav,
        &BackupArchiveManifest {
            entries: vec![BackupArchiveEntry {
                path: "../escape.txt".into(),
                category: StorageUsageCategory::Other,
                blake3_hash: hx.clone(),
                size_bytes: 1,
            }],
            total_bytes: 1,
            payload_blake3: hx,
            ..ver.manifest.clone()
        },
        b"x",
    )?;

    let mut cases = vec![
        ("newer_archive", p_arch, true),
        ("newer_schema", p_schema, true),
        ("corrupt", p_corrupt, false),
        ("empty", p_empty, false),
        ("traversal", p_trav, false),
    ];
    #[cfg(unix)]
    {
        let sym = tmp.path().join("sym.bak");
        std::os::unix::fs::symlink(&base.path, &sym)?;
        cases.push(("symlink", sym, false));
    }
    for (name, arch, is_newer) in cases {
        let res = restore_workspace_backup(&paths, &arch).await;
        assert!(
            if is_newer {
                matches!(res, Err(DaemonError::NewerStore(_)))
            } else {
                matches!(res, Err(DaemonError::Unprocessable(_)))
            },
            "{name}: {res:?}"
        );
        assert_eq!(
            (
                std::fs::read(&paths.store_db)?,
                std::fs::read(&paths.settings_file)?
            ),
            (before_db.clone(), before_set.clone()),
            "{name}"
        );
        assert!(
            !paths.root.join("backups").exists(),
            "{name}: no fallback before validation"
        );
    }
    Ok(())
}

#[tokio::test]
async fn failed_restore_rolls_back_live_state_from_fallback_snapshot() -> TestResult {
    let tmp = TempDir::new()?;
    let (paths, src) = (
        WorkspacePaths::of(&tmp.path().join("live")),
        WorkspacePaths::of(&tmp.path().join("inc")),
    );
    std::fs::create_dir_all(paths.documents.join("blocker"))?;
    std::fs::create_dir_all(&src.workspace_root)?;
    let (db, sdb) = (
        WorkspaceDb::connect(&paths.store_db).await?,
        WorkspaceDb::connect(&src.store_db).await?,
    );
    seed_db(&db, "ses_live", "run_live").await?;
    seed_db(&sdb, "ses_inc", "run_inc").await?;
    db.pool().close().await;
    sdb.pool().close().await;
    std::fs::write(&paths.settings_file, r#"{"schema_version":1,"live":true}"#)?;
    std::fs::write(paths.documents.join("blocker/nested.txt"), "keep-me")?;

    let incoming = tmp.path().join("incoming.prometheon-backup");
    write_archive(
        &incoming,
        BackupArchiveManifest {
            archive_version: BACKUP_ARCHIVE_VERSION,
            schema_version: u32::try_from(WORKSPACE_SCHEMA_VERSION)?,
            app_version: Some(env!("CARGO_PKG_VERSION").into()),
            created_at_utc_ms: now_utc_ms(),
            project_id: None,
            workspace_name: None,
            payload_blake3: Blake3Hash::new(String::new()),
            total_bytes: 0,
            counts: BackupContentCounts::default(),
            entries: Vec::new(),
            extra: UnknownKeys::new(),
        },
        &[
            ArchiveInputEntry {
                path: "assets/new.bin".into(),
                category: StorageUsageCategory::Assets,
                bytes: b"partial".to_vec(),
            },
            ArchiveInputEntry {
                path: "documents/blocker".into(),
                category: StorageUsageCategory::Documents,
                bytes: b"clash".to_vec(),
            },
            ArchiveInputEntry {
                path: "settings.json".into(),
                category: StorageUsageCategory::Other,
                bytes: br#"{"schema_version":1,"live":false}"#.to_vec(),
            },
            ArchiveInputEntry {
                path: "store.db".into(),
                category: StorageUsageCategory::Database,
                bytes: std::fs::read(&src.store_db)?,
            },
        ],
    )?;

    let err = restore_workspace_backup(&paths, &incoming).await;
    assert!(
        matches!(&err, Err(DaemonError::Internal(m)) if m.contains("rolled back")),
        "{err:?}"
    );
    assert!(!paths.assets.join("new.bin").exists());
    assert_eq!(
        std::fs::read_to_string(&paths.settings_file)?,
        r#"{"schema_version":1,"live":true}"#
    );
    assert_eq!(
        std::fs::read_to_string(paths.documents.join("blocker/nested.txt"))?,
        "keep-me"
    );
    let reopened = WorkspaceDb::connect(&paths.store_db).await?;
    let sessions: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions")
        .fetch_all(reopened.pool())
        .await?;
    assert_eq!(
        (
            sessions,
            std::fs::read_dir(paths.root.join("backups"))?.count()
        ),
        (vec!["ses_live".into()], 1)
    );
    Ok(())
}

#[tokio::test]
async fn usage_scanner_reports_exact_category_bytes_and_skips_symlinks() -> TestResult {
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(&tmp.path().join("ws"));
    std::fs::create_dir_all(&paths.workspace_root)?;
    let empty = scan_workspace_storage_usage(&paths, None).await?;
    assert_eq!(
        (empty.total_bytes, empty.total_files, paths.root.exists()),
        (0, 0, false)
    );

    let fixtures = [
        ("store.db", 128, StorageUsageCategory::Database),
        ("assets/aa/blob.bin", 200, StorageUsageCategory::Assets),
        ("runs/run_1/logs/out.log", 300, StorageUsageCategory::Runs),
        (
            "worktrees/runs/run_1/a.rs",
            400,
            StorageUsageCategory::Worktrees,
        ),
        ("documents/spec.md", 500, StorageUsageCategory::Documents),
        (
            "backups/b1.prometheon-backup",
            600,
            StorageUsageCategory::Backups,
        ),
        ("settings.json", 70, StorageUsageCategory::Other),
    ];
    for (rel, len, _) in fixtures {
        let p = paths.root.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(p, vec![b'x'; len])?;
    }
    #[cfg(unix)]
    {
        let ext = tmp.path().join("outside.bin");
        std::fs::write(&ext, vec![b'z'; 9999])?;
        std::os::unix::fs::symlink(&ext, paths.assets.join("escape_link"))?;
    }
    let usage = scan_workspace_storage_usage(&paths, Some(ProjectId::new("prj_u"))).await?;
    let by_cat: BTreeMap<_, _> = usage
        .categories
        .iter()
        .map(|c| (c.category, (c.bytes, c.file_count)))
        .collect();
    for (_, len, cat) in fixtures {
        assert_eq!(by_cat.get(&cat), Some(&(len as u64, 1)), "{cat:?}");
    }
    assert_eq!((usage.total_bytes, usage.total_files), (2198, 7));
    Ok(())
}

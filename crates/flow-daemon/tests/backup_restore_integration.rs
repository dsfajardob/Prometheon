#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{collections::BTreeMap, path::Path};

use flow_contracts::{
    BACKUP_ARCHIVE_VERSION, BackupArchiveEntry, BackupArchiveManifest, BackupContentCounts,
    Blake3Hash, ProjectId, StorageUsageCategory as Cat, UnknownKeys, WorkspacePaths, now_utc_ms,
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

async fn seed_db(db: &WorkspaceDb, sid: &str, rid: &str) -> TestResult {
    let sj = json!({ "id": sid, "cards": [{ "id": "c1" }, { "id": "c2" }] }).to_string();
    let q1 = "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms) VALUES (?1, 'active', ?2, 10, 10)";
    sqlx::query(q1)
        .bind(sid)
        .bind(sj)
        .execute(db.pool())
        .await?;
    let q2 = "INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms) VALUES (?1, 'flw_1', '{}', 'Succeeded', 10)";
    sqlx::query(q2).bind(rid).execute(db.pool()).await?;
    let q3 = "INSERT INTO session_checkpoints (session_id, turn_id, card_id, attempt, state, checkpoint_json, updated_at_utc_ms) VALUES (?1, 'trn_1', '', 1, 'succeeded', '{}', 20)";
    sqlx::query(q3).bind(sid).execute(db.pool()).await?;
    Ok(())
}

fn write_raw(path: &Path, m: &BackupArchiveManifest, payload: &[u8]) -> TestResult {
    let hdr = serde_json::to_vec(m)?;
    let mut raw = Vec::with_capacity(12 + hdr.len() + payload.len());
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
    let set_v1 = r#"{"schema_version":1,"env_names":["OPENAI_API_KEY","RUST_LOG"]}"#;
    std::fs::write(&paths.settings_file, set_v1)?;
    std::fs::write(
        paths.root.join("agents/a.json"),
        r#"{"id":"a","env_names":["GITHUB_TOKEN"]}"#,
    )?;
    std::fs::write(paths.documents.join("spec.md"), "# Spec v1\n")?;
    std::fs::write(paths.assets.join("aa/blob.bin"), b"asset-bytes")?;
    let secret = "sk-test1234567890abcdef123456";
    std::fs::write(
        paths.root.join(".env"),
        format!("OPENAI_API_KEY={secret}\n"),
    )?;

    // Keep WAL-mode db open during backup to verify WAL-safe snapshot.
    let opts = CreateBackupOptions {
        project_id: Some(ProjectId::new("prj_1")),
        workspace_name: Some("demo".into()),
        destination: None,
    };
    let created = create_workspace_backup(&paths, opts).await?;
    #[cfg(unix)]
    assert_eq!(file_mode(&created.path)?, 0o600);
    let c = created.manifest.counts;
    assert_eq!((c.sessions, c.runs, c.cards), (1, 1, 2));
    let cps = created
        .manifest
        .extra
        .get("checkpoints")
        .and_then(|v| v.as_array());
    assert_eq!(cps.map(Vec::len), Some(1));
    let raw = String::from_utf8_lossy(&std::fs::read(&created.path)?).into_owned();
    assert_eq!(detect_secret_pattern(&raw), None);
    assert!(!raw.contains(secret));
    assert!(
        !read_verified_archive(&created.path)?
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

    let pv = preview_workspace_restore(&paths, &created.path).await?;
    assert!(pv.creates_fallback_snapshot && paths.documents.join("extra.md").exists());
    let r = pv.replacements;
    assert_eq!((r.replaced.sessions, r.incoming.sessions), (2, 1));
    assert_eq!(
        (r.files_replaced, r.files_added, r.files_removed),
        (4, 1, 1)
    );

    let res = restore_workspace_backup(&paths, &created.path).await?;
    let fb = res.fallback_backup_path.ok_or("no fallback")?;
    #[cfg(unix)]
    assert_eq!(file_mode(&fb)?, 0o600);
    assert_eq!(read_verified_archive(&fb)?.manifest.counts.sessions, 2);

    let reopened = WorkspaceDb::connect(&paths.store_db).await?;
    let q_s = "SELECT id FROM sessions ORDER BY id";
    let sessions: Vec<String> = sqlx::query_scalar(q_s).fetch_all(reopened.pool()).await?;
    let q_c = "SELECT COUNT(*) FROM session_checkpoints WHERE session_id = 'ses_v1'";
    let cp_cnt: i64 = sqlx::query_scalar(q_c).fetch_one(reopened.pool()).await?;
    assert_eq!((sessions, cp_cnt), (vec!["ses_v1".into()], 1));
    assert_eq!(
        std::fs::read_to_string(paths.documents.join("spec.md"))?,
        "# Spec v1\n"
    );
    assert!(!paths.documents.join("extra.md").exists());
    assert!(std::fs::read_to_string(&paths.settings_file)?.contains("OPENAI_API_KEY"));

    reopened.pool().close().await;
    std::fs::write(
        &paths.settings_file,
        format!(r#"{{"OPENAI_API_KEY":"{secret}"}}"#),
    )?;
    let blocked = tmp.path().join("blocked.prometheon-backup");
    let b_opts = CreateBackupOptions {
        destination: Some(blocked.clone()),
        ..Default::default()
    };
    let err = create_workspace_backup(&paths, b_opts).await;
    assert!(matches!(err, Err(DaemonError::FieldValidation(f)) if f[0].code == "forbidden_secret"));
    assert!(!blocked.exists());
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
    let opts = CreateBackupOptions {
        destination: Some(tmp.path().join("good.bak")),
        ..Default::default()
    };
    let base = create_workspace_backup(&paths, opts).await?;
    let before = (
        std::fs::read(&paths.store_db)?,
        std::fs::read(&paths.settings_file)?,
    );
    let ver = read_verified_archive(&base.path)?;
    let mut payload = Vec::new();
    for e in &ver.manifest.entries {
        payload.extend_from_slice(&ver.files[&e.path]);
    }
    let (p_arch, p_schema, p_corrupt, p_empty, p_trav) = (
        tmp.path().join("arch.bak"),
        tmp.path().join("schema.bak"),
        tmp.path().join("corrupt.bak"),
        tmp.path().join("empty.bak"),
        tmp.path().join("trav.bak"),
    );
    let mut m = ver.manifest.clone();
    m.archive_version = BACKUP_ARCHIVE_VERSION + 1;
    write_raw(&p_arch, &m, &payload)?;
    let mut m = ver.manifest.clone();
    m.schema_version = u32::try_from(WORKSPACE_SCHEMA_VERSION)? + 5;
    write_raw(&p_schema, &m, &payload)?;
    let mut bad = std::fs::read(&base.path)?;
    if let Some(last) = bad.last_mut() {
        *last ^= 0xff;
    }
    std::fs::write(&p_corrupt, bad)?;
    let mut m = ver.manifest.clone();
    m.entries.clear();
    m.total_bytes = 0;
    m.payload_blake3 = Blake3Hash::new(blake3::hash(b"").to_hex().to_string());
    write_raw(&p_empty, &m, b"")?;
    let hx = Blake3Hash::new(blake3::hash(b"x").to_hex().to_string());
    let mut m = ver.manifest.clone();
    m.entries = vec![BackupArchiveEntry {
        path: "../escape.txt".into(),
        category: Cat::Other,
        blake3_hash: hx.clone(),
        size_bytes: 1,
    }];
    m.total_bytes = 1;
    m.payload_blake3 = hx;
    write_raw(&p_trav, &m, b"x")?;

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
        let ok = if is_newer {
            matches!(res, Err(DaemonError::NewerStore(_)))
        } else {
            matches!(res, Err(DaemonError::Unprocessable(_)))
        };
        assert!(ok, "{name}: {res:?}");
        let after = (
            std::fs::read(&paths.store_db)?,
            std::fs::read(&paths.settings_file)?,
        );
        assert_eq!(after, before, "{name}");
        assert!(!paths.root.join("backups").exists(), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn failed_restore_rolls_back_live_state_from_fallback_snapshot() -> TestResult {
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(&tmp.path().join("live"));
    let src = WorkspacePaths::of(&tmp.path().join("inc"));
    std::fs::create_dir_all(paths.documents.join("blocker"))?;
    std::fs::create_dir_all(&src.workspace_root)?;
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let sdb = WorkspaceDb::connect(&src.store_db).await?;
    seed_db(&db, "ses_live", "run_live").await?;
    seed_db(&sdb, "ses_inc", "run_inc").await?;
    db.pool().close().await;
    sdb.pool().close().await;
    let live_set = r#"{"schema_version":1,"live":true}"#;
    std::fs::write(&paths.settings_file, live_set)?;
    std::fs::write(paths.documents.join("blocker/nested.txt"), "keep-me")?;

    let incoming = tmp.path().join("incoming.prometheon-backup");
    let m = BackupArchiveManifest {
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
    };
    let entry = |p: &str, c: Cat, b: Vec<u8>| ArchiveInputEntry {
        path: p.into(),
        category: c,
        bytes: b,
    };
    let entries = [
        entry("assets/new.bin", Cat::Assets, b"partial".to_vec()),
        entry("documents/blocker", Cat::Documents, b"clash".to_vec()),
        entry(
            "settings.json",
            Cat::Other,
            br#"{"schema_version":1,"live":false}"#.to_vec(),
        ),
        entry("store.db", Cat::Database, std::fs::read(&src.store_db)?),
    ];
    write_archive(&incoming, m, &entries)?;

    let err = restore_workspace_backup(&paths, &incoming).await;
    assert!(
        matches!(&err, Err(DaemonError::Internal(s)) if s.contains("rolled back")),
        "{err:?}"
    );
    assert!(!paths.assets.join("new.bin").exists());
    assert_eq!(std::fs::read_to_string(&paths.settings_file)?, live_set);
    assert_eq!(
        std::fs::read_to_string(paths.documents.join("blocker/nested.txt"))?,
        "keep-me"
    );
    let reopened = WorkspaceDb::connect(&paths.store_db).await?;
    let rows: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions")
        .fetch_all(reopened.pool())
        .await?;
    assert_eq!(rows, vec!["ses_live".to_owned()]);
    assert_eq!(std::fs::read_dir(paths.root.join("backups"))?.count(), 1);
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
        ("store.db", 128, Cat::Database),
        ("assets/aa/blob.bin", 200, Cat::Assets),
        ("runs/run_1/logs/out.log", 300, Cat::Runs),
        ("worktrees/runs/run_1/a.rs", 400, Cat::Worktrees),
        ("documents/spec.md", 500, Cat::Documents),
        ("backups/b1.prometheon-backup", 600, Cat::Backups),
        ("settings.json", 70, Cat::Other),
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
    let map: BTreeMap<_, _> = usage
        .categories
        .iter()
        .map(|c| (c.category, (c.bytes, c.file_count)))
        .collect();
    for (_, len, cat) in fixtures {
        assert_eq!(map.get(&cat), Some(&(len as u64, 1)), "{cat:?}");
    }
    assert_eq!((usage.total_bytes, usage.total_files), (2198, 7));
    Ok(())
}

#[tokio::test]
async fn backup_destination_refuses_live_store_files_directories_and_parent_traversal() -> TestResult
{
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(&tmp.path().join("ws"));
    std::fs::create_dir_all(&paths.root)?;
    std::fs::write(&paths.store_db, b"live-db-sentinel")?;
    let existing_dir = tmp.path().join("existing_dir");
    std::fs::create_dir_all(&existing_dir)?;
    let cases = [
        paths.store_db.clone(),
        paths.root.join("settings.json"),
        existing_dir,
        tmp.path()
            .join("sub")
            .join("..")
            .join("out.prometheon-backup"),
    ];
    for dest in cases {
        let res = create_workspace_backup(
            &paths,
            CreateBackupOptions {
                project_id: None,
                workspace_name: None,
                destination: Some(dest.clone()),
            },
        )
        .await;
        assert!(
            res.is_err(),
            "expected refusal for destination {}",
            dest.display()
        );
    }
    assert_eq!(std::fs::read(&paths.store_db)?, b"live-db-sentinel");
    assert!(!paths.root.join("backups").exists());
    Ok(())
}

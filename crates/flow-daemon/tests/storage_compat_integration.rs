#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use flow_daemon::{
    DaemonDb, DaemonError, WorkspaceDb,
    agent_configs::preconfigured_flow_graph_templates,
    error::error_to_http_parts,
    flow_configs::{flow_config_path, persist_flow_file_first},
    storage_compat::{
        DATA_HOME_DIR_NAME, check_store_version, data_home_for, migrate_with_backup,
        prepare_private_sqlite_file,
    },
};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

async fn sqlite_file(path: &Path, sql: &str) -> Result<SqlitePool, sqlx::Error> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    let pool = SqlitePool::connect_with(options).await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(&pool)
        .await?;
    Ok(pool)
}

async fn user_version(pool: &SqlitePool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await
}

fn backups(dir: &Path) -> Result<Vec<String>, std::io::Error> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.contains(".pre-migration."))
        .collect();
    names.sort();
    Ok(names)
}

#[cfg(unix)]
fn mode(path: &Path) -> Result<u32, std::io::Error> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::metadata(path)?.permissions().mode() & 0o777)
}

#[tokio::test]
async fn data_home_is_the_default_flags_win_and_app_files_are_private() -> TestResult {
    let tmp = TempDir::new()?;
    let home = tmp.path().join("home");
    let (env_dir, flag_dir) = (tmp.path().join("env"), tmp.path().join("flag"));
    let os_default = data_home_for(std::env::consts::OS, |name| {
        ["HOME", "APPDATA"]
            .contains(&name)
            .then(|| OsString::from(&home))
    })
    .ok_or("no data home")?;
    let cases: [(Option<&Path>, Option<&Path>, PathBuf); 3] = [
        (None, None, os_default),
        (Some(&env_dir), None, env_dir.clone()),
        (Some(&env_dir), Some(&flag_dir), flag_dir.clone()),
    ];
    for (env, flag, expected) in cases {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_flow-daemon"));
        cmd.env_clear()
            .env("HOME", &home)
            .env("APPDATA", &home)
            .stdin(Stdio::null());
        if let Some(env) = env {
            cmd.env("FLOW_DATA_DIR", env);
        }
        if let Some(flag) = flag {
            cmd.arg("--data-dir").arg(flag);
        }
        let out = cmd.arg("stop").output()?;
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            said.contains(&format!("'{}'", expected.display())),
            "{said}"
        );
        assert!(!expected.exists(), "stop must not create {expected:?}");
    }
    assert_eq!(
        data_home_for("linux", |n| (n == "XDG_DATA_HOME").then(|| "/x".into())),
        Some(PathBuf::from("/x").join(DATA_HOME_DIR_NAME))
    );
    assert_eq!(data_home_for("macos", |_| Some("relative".into())), None);
    let tauri: serde_json::Value =
        serde_json::from_str(include_str!("../../flow-tauri/tauri.conf.json"))?;
    assert_eq!(tauri["identifier"].as_str(), Some(DATA_HOME_DIR_NAME));

    let data_dir = tmp.path().join("data");
    let db = DaemonDb::connect(&data_dir).await?;
    let graph = preconfigured_flow_graph_templates()
        .into_iter()
        .next()
        .ok_or("no template")?;
    persist_flow_file_first(&db, &data_dir, &graph, None).await?;
    #[cfg(unix)]
    for (path, expected) in [
        (data_dir.clone(), 0o700),
        (data_dir.join("state.db"), 0o600),
        (data_dir.join("state.db-wal"), 0o600),
        (data_dir.join("flows"), 0o700),
        (flow_config_path(&data_dir, &graph.id), 0o600),
    ] {
        assert_eq!(mode(&path)?, expected, "{path:?}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let target = tmp.path().join("elsewhere");
        std::fs::write(&target, "")?;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644))?;
        std::os::unix::fs::symlink(&target, tmp.path().join("linked.db-wal"))?;
        prepare_private_sqlite_file(&tmp.path().join("linked.db"))?;
        assert_eq!(mode(&target)?, 0o644);
        assert_eq!(mode(&tmp.path().join("linked.db"))?, 0o600);
    }
    Ok(())
}

#[tokio::test]
async fn newer_store_is_refused_untouched_and_workspace_reads_stay_open() -> TestResult {
    let tmp = TempDir::new()?;
    let state_db = tmp.path().join("state.db");
    let store_db = tmp.path().join("ws").join("store.db");
    std::fs::create_dir_all(tmp.path().join("ws"))?;
    for path in [&state_db, &store_db] {
        sqlite_file(path, "CREATE TABLE t (x); PRAGMA user_version = 99;")
            .await?
            .close()
            .await;
    }
    let before = (std::fs::read(&state_db)?, std::fs::read(&store_db)?);

    let refusals = [
        DaemonDb::connect(tmp.path()).await.err(),
        WorkspaceDb::connect(&store_db).await.err(),
    ];
    for refusal in refusals {
        let Some(DaemonError::NewerStore(message)) = refusal else {
            return Err(format!("expected a newer-store refusal, got {refusal:?}").into());
        };
        for part in ["schema 99", "read-only", "Install a newer Prometheon"] {
            assert!(message.contains(part), "{message}");
        }
    }
    assert!(WorkspaceDb::connect_readonly(&store_db).await?.is_some());
    assert_eq!(
        before,
        (std::fs::read(&state_db)?, std::fs::read(&store_db)?)
    );
    assert!(!tmp.path().join("state.db-wal").exists());
    Ok(())
}

#[tokio::test]
async fn failed_migration_restores_the_backup_and_five_newest_backups_are_kept() -> TestResult {
    let tmp = TempDir::new()?;
    let path = tmp.path().join("store.db");
    sqlite_file(&path, "CREATE TABLE kept (x); INSERT INTO kept VALUES (1);")
        .await?
        .close()
        .await;
    // Backups dated in the future (clock moved back, or copied from elsewhere).
    let future_ms = u64::MAX / 2;
    for n in 1..=6 {
        let name = format!("store.db.pre-migration.{}.v0.bak", future_ms + n);
        std::fs::write(tmp.path().join(name), "old")?;
    }

    let stored = check_store_version(&path, 3).await?;
    assert_eq!(stored, Some(0));
    let pool = sqlite_file(&path, "").await?;
    let failed = migrate_with_backup(&pool, &path, stored, 3, async |pool: &SqlitePool| {
        sqlx::query("CREATE TABLE half (x)").execute(pool).await?;
        Err(DaemonError::Internal("step 2 failed".into()))
    })
    .await;
    let Err(DaemonError::MigrationFailed { source, note }) = failed else {
        return Err(format!("expected a failed migration, got {failed:?}").into());
    };
    assert!(matches!(*source, DaemonError::Internal(_)));
    assert!(
        note.contains("restored from") && note.contains(".pre-migration."),
        "{note}"
    );
    assert!(!tmp.path().join("store.db.restore.tmp").exists());

    let pool = sqlite_file(&path, "").await?;
    let half: Option<i64> = sqlx::query_scalar("SELECT 1 FROM sqlite_master WHERE name = 'half'")
        .fetch_optional(&pool)
        .await?;
    let kept: i64 = sqlx::query_scalar("SELECT x FROM kept")
        .fetch_one(&pool)
        .await?;
    assert_eq!((half, kept, user_version(&pool).await?), (None, 1, 0));
    // A failed migration prunes the older backups too, never the one it just took: a store whose
    // upgrade keeps failing cannot fill the disk.
    let after_failure = backups(tmp.path())?;
    let planted: Vec<String> = (1..=6)
        .map(|n| format!("store.db.pre-migration.{}.v0.bak", future_ms + n))
        .collect();
    let fresh: Vec<_> = (after_failure.iter())
        .filter(|n| !planted.contains(n))
        .collect();
    assert_eq!(
        (after_failure.len(), fresh.len()),
        (5, 1),
        "{after_failure:?}"
    );
    // And it is not retried (with another full copy) until the daemon starts again.
    let again = migrate_with_backup(&pool, &path, Some(0), 3, async |_: &SqlitePool| Ok(())).await;
    assert!(
        matches!(&again, Err(DaemonError::Internal(m)) if m.contains("failed earlier")),
        "{again:?}"
    );
    assert_eq!(backups(tmp.path())?, after_failure);
    assert_eq!(user_version(&pool).await?, 0);

    // A successful migration of another store keeps the newest five, the one it took among them.
    let other = tmp.path().join("other");
    std::fs::create_dir(&other)?;
    let other_path = other.join("store.db");
    let other_pool = sqlite_file(&other_path, "CREATE TABLE kept (x);").await?;
    for n in 1..=6 {
        let name = format!("store.db.pre-migration.{}.v0.bak", future_ms + n);
        std::fs::write(other.join(name), "old")?;
    }
    let before = backups(&other)?;
    migrate_with_backup(
        &other_pool,
        &other_path,
        Some(0),
        3,
        async |pool: &SqlitePool| {
            sqlx::query("PRAGMA user_version = 3").execute(pool).await?;
            Ok(())
        },
    )
    .await?;
    assert_eq!(user_version(&other_pool).await?, 3);
    let after = backups(&other)?;
    let taken: Vec<_> = after.iter().filter(|n| !before.contains(n)).collect();
    assert_eq!((after.len(), taken.len()), (5, 1), "{after:?}");
    Ok(())
}

#[tokio::test]
async fn prior_version_fixtures_upgrade_and_user_files_keep_unknown_keys() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("ws");
    std::fs::create_dir_all(&data_dir)?;
    std::fs::create_dir_all(&ws_dir)?;
    let cases = [
        (
            data_dir.join("state.db"),
            include_str!("fixtures/storage/state_v0.sql"),
            "SELECT name FROM flows WHERE id = 'flow_old'",
            1,
        ),
        (
            ws_dir.join("store.db"),
            include_str!("fixtures/storage/store_v0.sql"),
            "SELECT status FROM runs WHERE id = 'run_old'",
            26,
        ),
    ];
    for (path, fixture, probe, version) in cases {
        sqlite_file(&path, fixture).await?.close().await;
        let pool = if path.ends_with("state.db") {
            DaemonDb::connect(&data_dir).await?.pool().clone()
        } else {
            WorkspaceDb::connect(&path).await?.pool().clone()
        };
        let kept: String = sqlx::query_scalar(probe).fetch_one(&pool).await?;
        assert!(!kept.is_empty());
        assert_eq!(user_version(&pool).await?, version, "{path:?}");
        let dir = path.parent().ok_or("no parent")?;
        let names = backups(dir)?;
        assert_eq!(names.len(), 1, "{names:?}");
        let backup = sqlite_file(&dir.join(&names[0]), "").await?;
        assert_eq!(user_version(&backup).await?, 0);
    }

    let db = DaemonDb::connect(&data_dir).await?;
    let graph = preconfigured_flow_graph_templates()
        .into_iter()
        .next()
        .ok_or("no template")?;
    persist_flow_file_first(&db, &data_dir, &graph, None).await?;
    let file = flow_config_path(&data_dir, &graph.id);
    let mut raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    let future = serde_json::json!({ "nested": [1, "two"] });
    raw.as_object_mut()
        .ok_or("not an object")?
        .insert("future_key".into(), future.clone());
    std::fs::write(&file, serde_json::to_string(&raw)?)?;
    persist_flow_file_first(&db, &data_dir, &graph, None).await?;
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    assert_eq!(saved.get("future_key"), Some(&future));
    assert_eq!(saved.get("flow_id"), raw.get("flow_id"));

    // A flow file from a newer Prometheon is refused (409) and left byte for byte.
    let mut newer = saved.clone();
    newer["schema_version"] = serde_json::json!(2);
    let newer_text = serde_json::to_string(&newer)?;
    std::fs::write(&file, &newer_text)?;
    let refused = persist_flow_file_first(&db, &data_dir, &graph, None).await;
    let Err(err @ DaemonError::NewerStore(_)) = refused else {
        return Err(format!("expected a newer-file refusal, got {refused:?}").into());
    };
    let (status, body) = error_to_http_parts(&err);
    assert_eq!(
        (status.as_u16(), body.code.as_str()),
        (409, "STORE_NEWER_THAN_APP")
    );
    assert_eq!(std::fs::read_to_string(&file)?, newer_text);
    Ok(())
}

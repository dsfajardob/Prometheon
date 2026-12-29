#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, HarnessDetection, HarnessId, LoginState, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, DaemonDb, DaemonError, RunningDaemon, WorkspaceDb,
    agent_configs::{agent_config_path, preconfigured_flow_graph_templates},
    db::{DAEMON_SCHEMA_VERSION, WORKSPACE_SCHEMA_VERSION},
    error::error_to_http_parts,
    flow_configs::{flow_config_path, persist_flow_file_first},
    storage_compat::{
        DATA_HOME_DIR_NAME, check_store_version, data_home_for, migrate_with_backup,
        prepare_private_sqlite_file,
    },
};
use serde_json::{Value, json};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use tempfile::TempDir;
use tower::ServiceExt;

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
            i64::from(DAEMON_SCHEMA_VERSION),
        ),
        (
            ws_dir.join("store.db"),
            include_str!("fixtures/storage/store_v0.sql"),
            "SELECT status FROM runs WHERE id = 'run_old'",
            WORKSPACE_SCHEMA_VERSION,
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
        let archive = flow_daemon::backup::read_verified_archive(&dir.join(&names[0]))?;
        assert_eq!(archive.manifest.schema_version, 0);
        assert_eq!(archive.manifest.entries.len(), 1);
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

/// Reports every shipped CLI as installed without starting any of them.
struct FakeClis;

#[async_trait]
impl CliProviderDetector for FakeClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        [
            "Antigravity",
            "ClaudeCode",
            "Codex",
            "Hermes",
            "OpenCode",
            "Pi",
        ]
        .into_iter()
        .map(|id| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: true,
            version: Some("1.0.0-test".to_owned()),
            resolved_path: None,
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        })
        .collect()
    }
}

async fn boot(data_dir: &Path) -> Result<RunningDaemon, Box<dyn std::error::Error>> {
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        git_config_global: support::test_git_config(),
        plugin_clone_dir: std::env::temp_dir(),
    };
    Ok(
        flow_daemon::start_daemon_with_detector(support::accepted(config), Arc::new(FakeClis))
            .await?,
    )
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let req = match body {
        Some(val) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&val)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn read_json(path: &Path) -> Result<Value, Box<dyn std::error::Error>> {
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

/// Writes `value` to `path` and returns the bytes written, for the byte-for-byte checks.
fn plant(path: &Path, value: &Value) -> Result<String, Box<dyn std::error::Error>> {
    let text = serde_json::to_string_pretty(value)?;
    std::fs::write(path, &text)?;
    Ok(text)
}

fn assert_newer_refused(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let detail = body["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("newer than this Prometheon"), "{body}");
}

#[tokio::test]
async fn agent_and_settings_files_keep_unknown_keys_and_refuse_newer_files() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot(&data_dir).await?;

    // An agent file: a PUT keeps a future top-level key; a newer file is refused untouched.
    let (status, agents) = send(&daemon, Method::GET, "/api/agents", None).await?;
    assert_eq!(status, StatusCode::OK);
    let agent = (agents.as_array().ok_or("agents is not a list")?.iter())
        .find(|a| a["project_id"].is_null() && a["runtime"]["runtime_kind"] == "cli_harness")
        .ok_or("no global CLI agent")?
        .clone();
    let id = agent["id"].as_str().ok_or("agent has no id")?.to_owned();
    let uri = format!("/api/agents/{id}");
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(agent.clone())).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let file = agent_config_path(&data_dir, &flow_contracts::AgentId::new(id.as_str()));
    let mut raw = read_json(&file)?;
    let future = json!({ "nested": [1, "two"] });
    raw["future_key"] = future.clone();
    plant(&file, &raw)?;
    let mut renamed = agent.clone();
    renamed["name"] = json!("Renamed");
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(renamed.clone())).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved = read_json(&file)?;
    assert_eq!(
        (saved.get("future_key"), saved["name"].as_str()),
        (Some(&future), Some("Renamed"))
    );
    assert_eq!(saved["schema_version"], json!(1));

    // A nested object belongs to whoever writes it: switching the output contract from Data to
    // Text leaves none of the Data variant's fields in the file.
    let mut data = renamed.clone();
    data["output_contract"] = json!({
        "kind": "data", "json_schema": { "type": "object" },
        "fields": [{ "name": "score", "field_type": "number" }],
    });
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(data)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(read_json(&file)?["output_contract"]["kind"], json!("data"));
    let mut text = renamed.clone();
    text["output_contract"] = json!({ "kind": "text", "expected_files": [] });
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(text)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved = read_json(&file)?;
    assert_eq!(
        saved["output_contract"],
        json!({ "kind": "text", "expected_files": [] })
    );
    assert_eq!(saved.get("future_key"), Some(&future));
    raw["schema_version"] = json!(2);
    let newer = plant(&file, &raw)?;
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(renamed)).await?;
    assert_newer_refused(status, &body);
    assert_eq!(std::fs::read_to_string(&file)?, newer);

    // The app settings: a PATCH of one group keeps a nested unknown key in another group and a
    // future top-level key, and stamps the header; a newer file is refused untouched.
    let settings = data_dir.join("settings.json");
    plant(
        &settings,
        &json!({
            "notifications": { "enabled": true, "future_nested": { "a": 1 } },
            "future_top": "kept",
        }),
    )?;
    let patch = json!({ "appearance": { "theme": "dark" } });
    let (status, body) = send(&daemon, Method::PATCH, "/api/settings", Some(patch.clone())).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved = read_json(&settings)?;
    assert_eq!(
        saved["notifications"],
        json!({ "enabled": true, "future_nested": { "a": 1 } })
    );
    assert_eq!(saved["appearance"]["theme"], json!("dark"));
    assert_eq!(saved["future_top"], json!("kept"));
    assert_eq!(saved["schema_version"], json!(1));
    assert_eq!(
        saved["app_version"].as_str(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    // A merge patch whose null deletes a nested unknown key: it stays deleted.
    let delete = json!({ "notifications": { "future_nested": null } });
    let (status, body) = send(&daemon, Method::PATCH, "/api/settings", Some(delete)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved = read_json(&settings)?;
    assert_eq!(saved["notifications"], json!({ "enabled": true }));
    assert_eq!(saved["future_top"], json!("kept"));
    let mut newer = saved.clone();
    newer["schema_version"] = json!(2);
    let newer = plant(&settings, &newer)?;
    let (status, body) = send(&daemon, Method::PATCH, "/api/settings", Some(patch)).await?;
    assert_newer_refused(status, &body);
    assert_eq!(std::fs::read_to_string(&settings)?, newer);
    Ok(())
}

/// An agent file's `definition_version` survives an update through the API (the profile does not
/// carry it), an import that carries one stores it, and the export shows it.
/// `update_available_version` in a file is ignored and never written back.
#[tokio::test]
async fn the_agent_definition_version_survives_every_agent_write() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot(&data_dir).await?;
    let (status, agents) = send(&daemon, Method::GET, "/api/agents", None).await?;
    assert_eq!(status, StatusCode::OK);
    let agent = (agents.as_array().ok_or("agents is not a list")?.iter())
        .find(|a| a["project_id"].is_null() && a["runtime"]["runtime_kind"] == "cli_harness")
        .ok_or("no global CLI agent")?
        .clone();
    let id = agent["id"].as_str().ok_or("agent has no id")?.to_owned();
    let uri = format!("/api/agents/{id}");
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(agent.clone())).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let file = agent_config_path(&data_dir, &flow_contracts::AgentId::new(id.as_str()));
    let mut raw = read_json(&file)?;
    raw["definition_version"] = json!(2);
    raw["update_available_version"] = json!(9);
    plant(&file, &raw)?;

    let mut renamed = agent;
    renamed["name"] = json!("Renamed");
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(renamed)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved = read_json(&file)?;
    let fields = |v: &Value| (v["name"].clone(), v["definition_version"].clone());
    assert_eq!(fields(&saved), (json!("Renamed"), json!(2)));
    assert_eq!(saved.get("update_available_version"), None, "{saved}");

    let mut imported = saved;
    imported["definition_version"] = json!(3);
    let (status, body) = send(&daemon, Method::POST, "/api/agents/import", Some(imported)).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(read_json(&file)?["definition_version"], json!(3));
    let (status, exported) = send(&daemon, Method::GET, &format!("{uri}/export"), None).await?;
    assert_eq!(
        (status, exported["definition_version"].clone()),
        (StatusCode::OK, json!(3))
    );

    let mut bad = exported;
    bad["definition_version"] = json!(0);
    let (status, body) = send(&daemon, Method::POST, "/api/agents/import", Some(bad)).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("definition_version"), "{body}");
    Ok(())
}

#[tokio::test]
async fn a_broken_or_newer_project_settings_file_is_never_written_over() -> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, workspace) = (tmp.path().join("data"), tmp.path().join("ws"));
    std::fs::create_dir_all(&workspace)?;
    let daemon = boot(&data_dir).await?;
    let (status, project) = send(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name": "Durability", "description": "", "root_path": workspace,
            "asset_output_subdir": ".", "core_instruction": "",
        })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let uri = format!(
        "/api/projects/{}/agent-overrides",
        project["id"].as_str().ok_or("project has no id")?
    );
    let write = json!({ "updates": [{
        "agent_id": null, "override_patch": { "env_names": ["RUST_LOG"] },
        "expected_revision": null, "replace": false,
    }] });
    let settings = WorkspacePaths::of(&workspace).settings_file;
    std::fs::create_dir_all(settings.parent().ok_or("no parent")?)?;

    let broken = "{ \"schema_version\": 1, \"env_names\": [";
    std::fs::write(&settings, broken)?;
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(write.clone())).await?;
    assert!(!status.is_success(), "{status} {body}");
    assert!(body.to_string().contains("settings.json"), "{body}");
    assert_eq!(std::fs::read_to_string(&settings)?, broken);

    let newer = plant(&settings, &json!({ "schema_version": 2, "future": true }))?;
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(write.clone())).await?;
    assert_newer_refused(status, &body);
    assert_eq!(std::fs::read_to_string(&settings)?, newer);

    // Neither refusal reached the store: no override row, so the same expected_revision (0)
    // still works once the file is fixed, and the file and the store agree.
    let (status, body) = send(&daemon, Method::GET, &uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["all_agents"].is_null(), "{body}");
    plant(&settings, &json!({ "schema_version": 1, "future": true }))?;
    let mut retry = write;
    retry["updates"][0]["expected_revision"] = json!(0);
    let (status, body) = send(&daemon, Method::PUT, &uri, Some(retry)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["all_agents"]["revision"], json!(1), "{body}");
    let saved = read_json(&settings)?;
    assert_eq!(saved["future"], json!(true));
    assert_eq!(
        saved["agent_overrides"][0]["changes"]["env_names"],
        json!(["RUST_LOG"])
    );

    // A plugin toggle and an overrides write at the same time both survive in the file.
    let plugin_dir = tmp.path().join("sample-notes");
    std::fs::create_dir_all(&plugin_dir)?;
    std::fs::write(
        plugin_dir.join("prometheon-plugin.json"),
        json!({
            "schema_version": 2,
            "plugin_id": "sample-notes",
            "name": "Sample Notes",
            "version": "1.0.0",
            "description": "Fixture plugin",
            "capabilities": [],
            "env_names": [],
            "settings_schema": [{
                "key": "note_limit",
                "label": "Note limit",
                "field_type": "integer",
                "default_value": 15,
                "min": 1,
                "max": 100
            }]
        })
        .to_string(),
    )?;
    let source = json!({ "kind": "local_folder", "path": plugin_dir });
    let (status, shown) = send(
        &daemon,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{shown}");
    let (status, body) = send(
        &daemon,
        Method::POST,
        "/api/plugins/install",
        Some(json!({
            "source": source,
            "approved_review_hash": shown["review_hash"],
            "expected_pin": shown["pin"],
            "confirmed_notice_hash": shown["notice"]["notice_hash"],
        })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let toggle = json!({
        "enabled": true, "settings": { "note_limit": 35 }, "project_id": project["id"],
    });
    let more = json!({ "updates": [{
        "agent_id": null, "override_patch": { "env_names": ["RUST_LOG", "HOME"] },
        "expected_revision": 1, "replace": false,
    }] });
    // Both writers wait for the workspace's settings file lock: while it is held, neither
    // request finishes (and neither touches the file).
    let store = daemon.state().workspaces.open(&workspace).await?;
    let held = store.lock_settings_file().await;
    let before_locked = std::fs::read(&settings)?;
    let waits = |r: Result<_, tokio::time::error::Elapsed>| r.is_err();
    let plugin_waited = waits(
        tokio::time::timeout(
            std::time::Duration::from_millis(300),
            send(
                &daemon,
                Method::PUT,
                "/api/library/plugins/sample-notes/settings",
                Some(toggle.clone()),
            ),
        )
        .await,
    );
    let overrides_waited = waits(
        tokio::time::timeout(
            std::time::Duration::from_millis(300),
            send(&daemon, Method::PUT, &uri, Some(more.clone())),
        )
        .await,
    );
    assert!(
        plugin_waited,
        "the plugin settings write did not wait for the lock"
    );
    assert!(
        overrides_waited,
        "the overrides write did not wait for the lock"
    );
    assert_eq!(std::fs::read(&settings)?, before_locked);
    drop(held);
    let (plugin, overrides) = tokio::join!(
        send(
            &daemon,
            Method::PUT,
            "/api/library/plugins/sample-notes/settings",
            Some(toggle)
        ),
        send(&daemon, Method::PUT, &uri, Some(more)),
    );
    let ((plugin_status, plugin_body), (overrides_status, overrides_body)) = (plugin?, overrides?);
    assert!(plugin_status.is_success(), "{plugin_status} {plugin_body}");
    assert_eq!(overrides_status, StatusCode::OK, "{overrides_body}");
    let saved = read_json(&settings)?;
    assert_eq!(
        saved["plugins"]["sample-notes"]["enabled"],
        json!(true),
        "{saved}"
    );
    assert_eq!(
        saved["plugins"]["sample-notes"]["settings"],
        json!({ "note_limit": 35 })
    );
    assert_eq!(
        saved["agent_overrides"][0]["changes"]["env_names"],
        json!(["RUST_LOG", "HOME"]),
        "{saved}"
    );
    assert_eq!(saved["future"], json!(true));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn an_existing_data_folder_keeps_its_mode() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new()?;
    let existing = tmp.path().join("shared");
    std::fs::create_dir(&existing)?;
    std::fs::set_permissions(&existing, std::fs::Permissions::from_mode(0o755))?;
    DaemonDb::connect(&existing).await?;
    assert_eq!(mode(&existing)?, 0o755);
    assert_eq!(mode(&existing.join("state.db"))?, 0o600);
    Ok(())
}

async fn session_ids(
    daemon: &RunningDaemon,
    uri: &str,
) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let (status, body) = send(daemon, Method::GET, uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids = (body.as_array()).map(|all| all.iter().map(|s| s["id"].clone()).collect());
    Ok(ids.unwrap_or_default())
}

/// EPC-018 epic gate R3: a known workspace whose store is older than this Prometheon (schema 45,
/// before masking) is upgraded once the daemon starts, without any write request, and its
/// session is listed again. While another process holds its folder lock the pass skips it and a
/// GET leaves the store as it was.
#[tokio::test]
async fn an_older_store_is_upgraded_after_start_without_a_write_and_its_session_is_listed()
-> TestResult {
    let tmp = TempDir::new()?;
    let (data_dir, workspace) = (tmp.path().join("data"), tmp.path().join("ws"));
    std::fs::create_dir_all(&workspace)?;
    let daemon = boot(&data_dir).await?;
    let body = json!({ "name": "Old notes", "description": "", "root_path": workspace,
        "asset_output_subdir": ".", "core_instruction": "" });
    let (status, project) = send(&daemon, Method::POST, "/api/projects", Some(body)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let pid = project["id"]
        .as_str()
        .ok_or("project has no id")?
        .to_owned();
    let body = json!({ "project_id": pid, "title": "Old session", "brief": "B",
        "yolo_enabled": false, "turns": [] });
    let (status, session) = send(&daemon, Method::POST, "/api/sessions", Some(body)).await?;
    assert!(status.is_success(), "{status} {session}");
    let sid = session["id"].clone();
    daemon.shutdown().await;

    let paths = WorkspacePaths::of(&workspace);
    let old = "DROP TABLE old_text_scrub; PRAGMA user_version = 45;";
    sqlite_file(&paths.store_db, old).await?.close().await;
    let before = std::fs::read(&paths.store_db)?;
    let uri = format!("/api/sessions?project_id={pid}");

    let held = flow_daemon::acquire_dir_lock(&paths.root)?;
    let daemon = boot(&data_dir).await?;
    daemon.boot_upgrades_done().await;
    assert_eq!(session_ids(&daemon, &uri).await?, Vec::<Value>::new());
    assert_eq!(
        std::fs::read(&paths.store_db)?,
        before,
        "a GET or a held lock upgraded it"
    );
    held.release();
    daemon.shutdown().await;

    let daemon = boot(&data_dir).await?;
    daemon.boot_upgrades_done().await;
    assert_eq!(session_ids(&daemon, &uri).await?, vec![sid]);
    daemon.shutdown().await;
    let pool = sqlite_file(&paths.store_db, "SELECT 1").await?;
    assert_eq!(user_version(&pool).await?, WORKSPACE_SCHEMA_VERSION);
    let state: String = sqlx::query_scalar("SELECT state FROM old_text_scrub WHERE id = 1")
        .fetch_one(&pool)
        .await?;
    assert_eq!(state, "done");
    pool.close().await;
    Ok(())
}

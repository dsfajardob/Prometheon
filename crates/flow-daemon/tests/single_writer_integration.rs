#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! LOCK-01: one writer per canonical `state.db`, whatever path reaches it.

mod support;

use std::{
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use flow_contracts::{CliProviderDetector, HarnessDetection};
use flow_daemon::{
    DaemonConfig, DaemonError, LockOrigin, StateDbOwner, acquire_state_db_lock,
    start_daemon_with_detector,
};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const HOLDER_ENV: &str = "PROMETHEON_TEST_STATE_DB_HOLDER";

struct NoClis;

#[async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

async fn start(data_dir: &Path) -> Result<flow_daemon::RunningDaemon, DaemonError> {
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    start_daemon_with_detector(config, Arc::new(NoClis)).await
}

fn owner(dir: &Path) -> Result<StateDbOwner, Box<dyn std::error::Error>> {
    let raw = std::fs::read_to_string(dir.canonicalize()?.join("state.db.lock.owner"))?;
    Ok(serde_json::from_str(&raw)?)
}

/// The state of a store file: its bytes, its modification time and whether SQLite opened it.
fn snapshot(db: &Path) -> Result<(Vec<u8>, std::time::SystemTime, bool), std::io::Error> {
    let wal =
        db.with_file_name("state.db-wal").exists() || db.with_file_name("state.db-shm").exists();
    Ok((std::fs::read(db)?, std::fs::metadata(db)?.modified()?, wal))
}

#[cfg(unix)]
#[tokio::test]
async fn state_db_lock_refuses_every_alias_untouched_and_releases_cleanly() -> TestResult {
    let tmp = TempDir::new()?;
    let real = tmp.path().join("real");
    std::fs::create_dir_all(&real)?;
    let db = real.join("state.db");
    std::fs::write(&db, b"an existing store")?;
    let alias_dir = tmp.path().join("alias-dir");
    std::os::unix::fs::symlink(&real, &alias_dir)?;
    let alias_db = tmp.path().join("alias-db");
    std::fs::create_dir_all(&alias_db)?;
    std::os::unix::fs::symlink(&db, alias_db.join("state.db"))?;
    let dangling = tmp.path().join("dangling");
    std::fs::create_dir_all(&dangling)?;
    let missing = real.join("missing.db");
    std::os::unix::fs::symlink(&missing, dangling.join("state.db"))?;
    let hard = tmp.path().join("hard");
    std::fs::create_dir_all(&hard)?;
    std::fs::write(tmp.path().join("other.db"), b"x")?;
    std::fs::hard_link(tmp.path().join("other.db"), hard.join("state.db"))?;

    let held = acquire_state_db_lock(&real, LockOrigin::Daemon)?;
    let payload = owner(&real)?;
    let me = (
        std::process::id(),
        Some(std::env::current_exe()?.display().to_string()),
    );
    assert_eq!((payload.pid, payload.executable), me);
    assert!(payload.origin == LockOrigin::Daemon && payload.started_at_utc_ms > 0);
    for file in ["state.db.lock", "state.db.lock.owner"] {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(real.join(file))?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{file}");
    }

    let before = snapshot(&db)?;
    // `locked`: refused by the holder; otherwise refused because the lock could not be keyed safely.
    for (case, dir, locked) in [
        ("direct", &real, true),
        ("symlinked data dir", &alias_dir, true),
        ("symlinked state.db", &alias_db, true),
        ("dangling symlinked state.db", &dangling, false),
        ("hard-linked state.db", &hard, false),
    ] {
        match start(dir).await {
            Err(DaemonError::DataDirLocked {
                pid,
                origin,
                db_path,
                ..
            }) if locked => {
                let want = (Some(std::process::id()), Some(LockOrigin::Daemon));
                assert_eq!((pid, origin), want, "{case}");
                assert_eq!(db_path, db.canonicalize()?, "{case}");
            }
            Err(DaemonError::Unprocessable(why)) if !locked => {
                assert!(why.contains("state.db"), "{case}: {why}");
            }
            Err(other) => return Err(format!("{case}: expected DataDirLocked, got {other}").into()),
            Ok(daemon) => {
                daemon.shutdown().await;
                return Err(format!("{case}: a second writer started").into());
            }
        }
    }
    assert_eq!(
        snapshot(&db)?,
        before,
        "a refused start must leave state.db untouched"
    );
    assert!(
        !missing.exists(),
        "a dangling link is never followed into a new store"
    );

    held.guard.release();
    drop(acquire_state_db_lock(&alias_db, LockOrigin::Tauri)?);

    let fresh = tmp.path().join("fresh");
    start(&fresh).await?.shutdown().await;
    drop(acquire_state_db_lock(&fresh, LockOrigin::Daemon)?);
    Ok(())
}

#[test]
fn cli_names_the_holder_and_exits_without_creating_state_db() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir)?;
    let _held = acquire_state_db_lock(&data_dir, LockOrigin::Tauri)?;
    let out = Command::new(env!("CARGO_BIN_EXE_flow-daemon"))
        .env_clear()
        .env("HOME", tmp.path())
        .env("RUST_LOG", "off")
        .args(["--port", "0", "--data-dir"])
        .arg(&data_dir)
        .stdin(Stdio::null())
        .output()?;
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        said.contains(&format!("PID {}", std::process::id())) && said.contains("desktop app"),
        "{said}"
    );
    assert!(!data_dir.join("state.db").exists());
    assert_eq!(
        flow_daemon::lock::format_utc_ms(1_700_000_000_000),
        "2023-11-14 22:13:20 UTC"
    );
    Ok(())
}

/// Kills and reaps the child on every exit path of the test, the timeout included.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Child half of the crashed-owner test: holds the lock until it is killed.
#[test]
fn state_db_holder_child() -> TestResult {
    let Some(dir) = std::env::var_os(HOLDER_ENV) else {
        return Ok(());
    };
    let _held = acquire_state_db_lock(Path::new(&dir), LockOrigin::Daemon)?;
    std::thread::sleep(Duration::from_secs(60));
    Ok(())
}

#[test]
fn crashed_owner_lock_is_released_by_the_os() -> TestResult {
    let tmp = TempDir::new()?;
    let mut child = KillOnDrop(
        Command::new(std::env::current_exe()?)
            .args(["state_db_holder_child", "--exact", "--test-threads=1"])
            .env(HOLDER_ENV, tmp.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()?,
    );
    let child_pid = child.0.id();
    let deadline = Instant::now() + Duration::from_secs(20);
    while owner(tmp.path()).map(|o| o.pid).ok() != Some(child_pid) {
        if Instant::now() > deadline {
            return Err("the child never took the lock".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let refused = acquire_state_db_lock(tmp.path(), LockOrigin::Daemon);
    assert!(
        matches!(refused, Err(DaemonError::DataDirLocked { pid, .. }) if pid == Some(child_pid))
    );

    child.0.kill()?; // SIGKILL: the child never releases anything itself
    child.0.wait()?;
    let _taken = acquire_state_db_lock(tmp.path(), LockOrigin::Daemon)?;
    assert_eq!(
        owner(tmp.path())?.pid,
        std::process::id(),
        "the stale payload is overwritten"
    );
    Ok(())
}

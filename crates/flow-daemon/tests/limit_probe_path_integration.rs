#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The limit probe ("Try now") on a full test daemon runs the CLI only from where detection found
//! it: with a fake `claude` first on the daemon's `PATH` and detection pointing at another fake,
//! only the detected one runs; when detection did not find the CLI, nothing runs and the hold
//! stays. The daemon runs in a child test process whose `PATH` starts with the shadowing fake, so
//! no real CLI can be reached even by the code this guards against.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, CliProviderDetector, HarnessDetection, HarnessId, LoginState, now_utc_ms,
    session_runtime::LimitHoldSummary,
};
use flow_daemon::{DaemonConfig, start_daemon_with_detector};
use flow_engine::fallback::LimitWhy;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const CHILD_ENV: &str = "PROMETHEON_PROBE_PATH_CHILD";
const DIR_ENV: &str = "PROMETHEON_PROBE_PATH_DIR";

/// Reports ClaudeCode installed at `Some(path)`, or not installed.
struct Detected(Option<PathBuf>);

#[async_trait]
impl CliProviderDetector for Detected {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: self.0.is_some(),
            version: self.0.as_ref().map(|_| "1.0.0-fake".to_owned()),
            resolved_path: self.0.clone(),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

/// A fake `claude` that leaves `marker` behind and answers like a CLI that is clear again.
fn fake_cli(path: &Path, marker: &Path) -> TestResult {
    let script = format!(
        "#!/bin/sh\ntouch '{}'\necho '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"OK\"}}'\n",
        marker.display()
    );
    std::fs::write(path, script)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[tokio::test]
async fn try_now_runs_only_the_detected_cli_and_nothing_when_it_is_not_detected() -> TestResult {
    if std::env::var_os(CHILD_ENV).is_some() {
        return child().await;
    }
    let tmp = TempDir::new()?;
    let (on_path, detected) = (tmp.path().join("on-path"), tmp.path().join("detected"));
    std::fs::create_dir_all(&on_path)?;
    std::fs::create_dir_all(&detected)?;
    fake_cli(&on_path.join("claude"), &tmp.path().join("path-claude-ran"))?;
    fake_cli(
        &detected.join("claude"),
        &tmp.path().join("detected-claude-ran"),
    )?;
    // Never the real PATH: only the shadowing fake and the system folders the fakes' shell needs.
    let path = std::env::join_paths([on_path, PathBuf::from("/usr/bin"), PathBuf::from("/bin")])?;
    let out = std::process::Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "try_now_runs_only_the_detected_cli_and_nothing_when_it_is_not_detected",
            "--nocapture",
        ])
        .env("PATH", path)
        .env(CHILD_ENV, "1")
        .env(DIR_ENV, tmp.path())
        .stdin(std::process::Stdio::null())
        .output()?;
    assert!(
        out.status.success(),
        "child failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

async fn child() -> TestResult {
    let dir = PathBuf::from(std::env::var_os(DIR_ENV).ok_or("missing dir")?);
    let (path_marker, detected_marker) =
        (dir.join("path-claude-ran"), dir.join("detected-claude-ran"));

    // Fails closed: a bare `claude` on this PATH is the shadowing fake, never a real CLI.
    let on_path = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("claude"))
        .find(|candidate| candidate.is_file());
    assert_eq!(on_path, Some(dir.join("on-path").join("claude")));

    // Detected at its own path: Try now runs that fake, clears the hold, and never the one on PATH.
    let holds = try_now(Detected(Some(dir.join("detected").join("claude")))).await?;
    assert!(
        !path_marker.exists(),
        "the probe ran the `claude` on PATH instead of the detected one"
    );
    assert!(detected_marker.exists(), "the detected CLI did not run");
    assert!(holds.is_empty(), "the clear probe left holds: {holds:?}");

    // Not detected: nothing runs and the hold stays.
    std::fs::remove_file(&detected_marker)?;
    let holds = try_now(Detected(None)).await?;
    assert!(
        !path_marker.exists(),
        "the probe ran the `claude` on PATH for a CLI detection did not find"
    );
    assert!(
        !detected_marker.exists(),
        "a CLI ran although none is detected"
    );
    assert_eq!(holds.len(), 1, "{holds:?}");
    assert_eq!(holds[0].harness_id, HarnessId::new("ClaudeCode"));
    assert_eq!(holds[0].tries, 1);
    Ok(())
}

/// Boots a daemon with `detector`, holds ClaudeCode in a fresh workspace, presses Try now and
/// returns the holds it answers with.
async fn try_now(detector: Detected) -> TestResult<Vec<LimitHoldSummary>> {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let root = std::fs::canonicalize(ws.path())?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
    let state = daemon.state().clone();
    state.db.ensure_workspace_registered(&root).await?;
    let store = state.workspaces.open(&root).await?;
    let claude = HarnessId::new("ClaudeCode");
    (state.limit_holds)
        .record_hit(
            &store,
            &AgentId::new("agt_held"),
            &claude,
            LimitWhy::Quota,
            now_utc_ms(),
            None,
        )
        .await;
    assert_eq!(state.limit_holds.list().await.len(), 1);
    let addr = daemon.addr().to_string();
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/limits/ClaudeCode/try-now")
        .header(header::HOST, &addr)
        .header(header::ORIGIN, daemon.origin())
        .body(Body::empty())?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let body = to_bytes(resp.into_body(), 1 << 20).await?;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let holds: Vec<LimitHoldSummary> = serde_json::from_slice(&body)?;
    drop(store);
    daemon.shutdown().await;
    Ok(holds)
}

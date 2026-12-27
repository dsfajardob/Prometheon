//! The facts behind the diagnostics report (`GET /api/diagnostics` and `prometheon doctor`).
//! What they mean is decided by the pure rules in `flow_engine::diagnostics_rules`; this module
//! only gathers them. The route reads what start-up and the harness cache already hold, so a
//! GET starts no process.

use std::{path::Path, process::Stdio, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    routing::{get, post},
};
use flow_contracts::{DiagnosticsReport, HarnessDetection};
use flow_engine::diagnostics_rules::{
    DiagnosticsInputs, HostOs, PortProbe, PortState, evaluate_diagnostics_report, evaluate_git,
};
use tokio_util::sync::CancellationToken;

use crate::routes::AppState;

/// How long `git --version` may take before Git counts as missing.
const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// What the install routes share with the launcher: the Git version read once at start and
/// the request to stop the daemon.
#[derive(Debug, Default)]
pub struct InstallState {
    /// What `git --version` printed at start; `None` when no Git answered.
    pub git_version_output: Option<String>,
    /// Cancelled by `POST /api/daemon/stop` (`prometheon stop`); the launcher then shuts down.
    pub stop_requested: CancellationToken,
}

impl InstallState {
    /// Probes Git once and logs the upgrade steps when it is missing or older than 2.38.
    pub async fn probe() -> Self {
        let git_version_output = probe_git().await;
        let git = evaluate_git(host_os(), git_version_output.as_deref());
        if let Some(fix) = &git.remediation {
            tracing::warn!("{} {fix}", git.summary);
        }
        Self {
            git_version_output,
            stop_requested: CancellationToken::new(),
        }
    }
}

/// The operating system this build runs on.
#[must_use]
pub const fn host_os() -> HostOs {
    if cfg!(target_os = "macos") {
        HostOs::MacOs
    } else if cfg!(windows) {
        HostOs::Windows
    } else {
        HostOs::Linux
    }
}

/// Runs `git --version` from `PATH` with stdin closed, bounded in time: what it printed, or
/// `None` when no Git answered.
pub async fn probe_git() -> Option<String> {
    let mut git = tokio::process::Command::new("git");
    git.arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(GIT_PROBE_TIMEOUT, git.output())
        .await
        .ok()?
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The report over gathered facts; the data folder's write access is read from its metadata,
/// never by writing.
#[must_use]
pub fn report(
    git_version_output: Option<&str>,
    harnesses: &[HarnessDetection],
    ports: &[PortProbe],
    data_dir: &Path,
    server_healthy: bool,
) -> DiagnosticsReport {
    let data_dir_writable = std::fs::metadata(data_dir).is_ok_and(|meta| {
        meta.is_dir() && crate::folder_probe::is_path_writable_readonly(data_dir, &meta)
    });
    evaluate_diagnostics_report(&DiagnosticsInputs {
        os: host_os(),
        git_version_output,
        harnesses,
        ports,
        data_dir,
        data_dir_writable,
        server_healthy,
    })
}

/// `GET /api/diagnostics` and `POST /api/daemon/stop`.
pub fn install_router() -> Router<AppState> {
    Router::new()
        .route("/diagnostics", get(get_diagnostics))
        .route("/daemon/stop", post(stop_daemon))
}

/// The cached harness detection (`POST /api/harnesses/refresh` renews it), the Git version
/// read at start and the port this daemon answers on.
async fn get_diagnostics(State(state): State<AppState>) -> Json<DiagnosticsReport> {
    let harnesses = state.detection_cache.get().await;
    let ports = [PortProbe {
        port: state.listen_addr.port(),
        state: PortState::Ours,
    }];
    Json(report(
        state.install.git_version_output.as_deref(),
        &harnesses,
        &ports,
        &state.data_dir,
        true,
    ))
}

/// Asks the launcher that started this daemon to shut it down as Ctrl-C would.
async fn stop_daemon(State(state): State<AppState>) -> Json<serde_json::Value> {
    state.install.stop_requested.cancel();
    Json(serde_json::json!({ "stopping": true }))
}

//! The facts behind the diagnostics report (`GET /api/diagnostics` and `prometheon doctor`).
//! What they mean is decided by the pure rules in `flow_engine::diagnostics_rules`; this module
//! only gathers them. The route reads what start-up and the harness cache already hold, so a
//! GET starts no process.

use std::{
    path::Path,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    DiagnosticThemePackEntry, DiagnosticsExtensions, DiagnosticsReport, DiagnosticsThemes,
    HarnessDetection, HarnessRegistry, ThemePackRefusal,
};
use flow_engine::diagnostics_rules::{
    DataDirState, DiagnosticsInputs, HarnessFacts, HostOs, PortProbe, ServerState,
    evaluate_diagnostics_report, evaluate_git,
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
    /// Set once the owner of the daemon (the launcher or the desktop app) waits on
    /// [`Self::stop_requested`]; until then the route refuses, as nobody would stop.
    pub stop_listened: AtomicBool,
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
            stop_listened: AtomicBool::new(false),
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

/// The data folder as found, read from metadata and never by writing: a missing folder is judged
/// by the nearest folder above it, as start-up makes it.
fn data_dir_state(data_dir: &Path) -> DataDirState {
    let writable = |dir: &Path| {
        std::fs::metadata(dir).is_ok_and(|meta| {
            meta.is_dir() && crate::folder_probe::is_path_writable_readonly(dir, &meta)
        })
    };
    if std::fs::symlink_metadata(data_dir).is_ok() {
        return if writable(data_dir) {
            DataDirState::Writable
        } else {
            DataDirState::NotWritable
        };
    }
    // A relative folder is walked up from where the command runs, not from the empty path.
    let absolute = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    match absolute.ancestors().skip(1).find(|dir| dir.exists()) {
        Some(parent) if writable(parent) => DataDirState::MadeAtFirstStart,
        Some(_) | None => DataDirState::NotWritable,
    }
}

/// Strips free-text fields that could carry a local path or URL (`DiagnosticThemePackEntry::unusable`).
pub(crate) fn sanitize_refusal(refusal: &ThemePackRefusal) -> ThemePackRefusal {
    let mut out = refusal.clone();
    if let ThemePackRefusal::Unreadable { detail } = &mut out {
        detail.clear();
    } else if let ThemePackRefusal::InvalidManifest { reason, .. }
    | ThemePackRefusal::InvalidValue { reason, .. } = &mut out
    {
        reason.clear();
    }
    out
}

/// Strictly read-only theme pack facts for `DiagnosticsExtensions::themes`.
#[must_use]
pub fn collect_diagnostics_themes(data_dir: &Path) -> DiagnosticsThemes {
    let settings = crate::settings::read_user_settings_best_effort_sync(data_dir);
    let appearance = settings.appearance.as_ref();
    let raw_css_enabled = appearance.and_then(|a| a.raw_theme_css).unwrap_or(false);
    let (active_pack, _) = crate::themes_routes::resolve_effective_theme_pack(
        data_dir,
        appearance.and_then(|a| a.theme_pack.as_ref()),
    );
    let installed =
        crate::themes_routes::list_installed_packs_readonly(data_dir).unwrap_or_default();
    let packs = installed
        .into_iter()
        .map(|pack| {
            let usable = pack.unusable.is_none();
            let raw_css_used = raw_css_enabled
                && usable
                && pack.raw_css.as_ref().is_some_and(|n| {
                    pack.record.confirmed_raw_css_notice_hash.as_ref() == Some(&n.notice_hash)
                });
            DiagnosticThemePackEntry {
                active: usable && pack.manifest.id == active_pack,
                id: pack.manifest.id,
                name: pack.manifest.name,
                version: pack.manifest.version,
                author: pack.manifest.author,
                origin: pack.record.origin,
                compatibility: pack.compatibility,
                touches: pack.manifest.touches,
                raw_css_used,
                unusable: pack.unusable.map(|r| Box::new(sanitize_refusal(&r))),
            }
        })
        .collect();
    DiagnosticsThemes {
        packs,
        raw_css_enabled,
        refused_bundled: crate::bundled_themes::refused_bundled_for(data_dir),
    }
}

/// The report over gathered facts; each CLI is named from its descriptor. `server: None`
/// leaves the server item out.
#[must_use]
pub fn report(
    git_version_output: Option<&str>,
    harnesses: &[HarnessDetection],
    registry: &dyn HarnessRegistry,
    ports: &[PortProbe],
    data_dir: &Path,
    server: Option<ServerState>,
) -> DiagnosticsReport {
    let mut r = report_checks(
        git_version_output,
        harnesses,
        registry,
        ports,
        data_dir,
        server,
    );
    r.extensions = Some(DiagnosticsExtensions {
        plugins: Vec::new(),
        language_packs: Vec::new(),
        themes: collect_diagnostics_themes(data_dir),
    });
    r
}

fn report_checks(
    git_version_output: Option<&str>,
    harnesses: &[HarnessDetection],
    registry: &dyn HarnessRegistry,
    ports: &[PortProbe],
    data_dir: &Path,
    server: Option<ServerState>,
) -> DiagnosticsReport {
    let descriptors: Vec<_> = harnesses
        .iter()
        .map(|h| registry.descriptor(&h.harness_id))
        .collect();
    let facts: Vec<HarnessFacts<'_>> = harnesses
        .iter()
        .zip(&descriptors)
        .map(|(detection, descriptor)| HarnessFacts {
            detection,
            display_name: descriptor
                .as_ref()
                .map_or(detection.harness_id.0.as_str(), |d| d.display_name.as_str()),
            program: descriptor
                .as_ref()
                .map_or(detection.harness_id.0.as_str(), |d| d.binary_name.as_str()),
            install_hint: descriptor.as_ref().and_then(|d| d.install_hint.as_deref()),
        })
        .collect();
    evaluate_diagnostics_report(&DiagnosticsInputs {
        os: host_os(),
        git_version_output,
        harnesses: &facts,
        ports,
        data_dir,
        data_dir_state: data_dir_state(data_dir),
        server,
    })
}

/// `GET /api/diagnostics` and `POST /api/daemon/stop`.
pub fn install_router() -> Router<AppState> {
    Router::new()
        .route("/diagnostics", get(get_diagnostics))
        .route("/daemon/stop", post(stop_daemon))
}

/// The cached harness detection (`POST /api/harnesses/refresh` renews it) and the Git version
/// read at start. The port and the server are left out: the app reading this is answering.
async fn get_diagnostics(State(state): State<AppState>) -> Json<DiagnosticsReport> {
    let harnesses = state.detection_cache.get().await;
    let mut report = report_checks(
        state.install.git_version_output.as_deref(),
        &harnesses,
        state.harness_registry.as_ref(),
        &[],
        &state.data_dir,
        None,
    );
    let data_dir = state.data_dir.clone();
    let themes = tokio::task::spawn_blocking(move || collect_diagnostics_themes(&data_dir))
        .await
        .unwrap_or_default();
    report.extensions = Some(DiagnosticsExtensions {
        plugins: Vec::new(),
        language_packs: Vec::new(),
        themes,
    });
    Json(report)
}

/// Asks the owner that started this daemon to shut it down as Ctrl-C would; 409 when no owner
/// listens (a daemon started inside another program that does not take the request).
async fn stop_daemon(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    if !state.install.stop_listened.load(Ordering::SeqCst) {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "This Prometheon cannot be stopped from here: the program that started it does not take stop requests. Quit that program instead."
            })),
        );
    }
    state.install.stop_requested.cancel();
    (
        StatusCode::OK,
        Json(serde_json::json!({ "stopping": true })),
    )
}

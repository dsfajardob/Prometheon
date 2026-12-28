//! The facts behind the diagnostics report (`GET /api/diagnostics` and `prometheon doctor`).
//! What they mean is decided by the pure rules in `flow_engine::diagnostics_rules`; this module
//! only gathers them. The route reads what start-up and the harness cache already hold, so a
//! GET starts no process.

use std::{
    path::{Path, PathBuf},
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
    HarnessDetection, HarnessRegistry, LanguageTag, LibrarySourceKind, PluginHostGrant,
    PluginListEntry, PluginPin, PluginState, ProjectSettingsFile, ThemePackRefusal,
    WorkspacePaths,
};
use flow_engine::{
    diagnostics_rules::{
        DataDirState, DiagnosticsInputs, HarnessFacts, HostOs, PluginDiagnosticFacts, PortProbe,
        ServerState, count_projects_enabling_plugin, evaluate_diagnostics_extensions,
        evaluate_diagnostics_report, evaluate_git,
    },
    is_safe_language_tag, requested_host_grants,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use tokio_util::sync::CancellationToken;

use crate::{
    languages_routes::list_installed_packs, library_db::LibraryConfigStore, plugins_routes,
    routes::AppState, settings::settings_file_path,
};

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
            let raw_css_used =
                raw_css_enabled && pack.report.raw_css.as_ref().is_some_and(|r| r.used);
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

/// Reads the known, non-removed workspace roots directly from `{data_dir}/state.db` in strictly
/// read-only mode (never creates or migrates the database). Returns empty when no database exists.
pub(crate) async fn read_workspace_roots_readonly(data_dir: &Path) -> Vec<PathBuf> {
    let db_path = data_dir.join("state.db");
    let Ok(meta) = tokio::fs::symlink_metadata(&db_path).await else {
        return Vec::new();
    };
    if !meta.file_type().is_file() {
        return Vec::new();
    }
    let opts = SqliteConnectOptions::new()
        .filename(&db_path)
        .read_only(true)
        .busy_timeout(Duration::from_secs(2));
    let Ok(mut conn) = SqliteConnection::connect_with(&opts).await else {
        return Vec::new();
    };
    let rows: Result<Vec<String>, _> = sqlx::query_scalar(
        "SELECT root_path FROM workspaces WHERE removed_at_utc_ms IS NULL ORDER BY id ASC",
    )
    .fetch_all(&mut conn)
    .await;
    let _ = conn.close().await;
    rows.unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

/// Reads `<workspace>/.prometheon/settings.json` strictly read-only without following a symlink
/// at `.prometheon` or `settings.json`.
fn read_project_settings_readonly(root: &Path) -> Option<ProjectSettingsFile> {
    let paths = WorkspacePaths::of(root);
    let dir_meta = std::fs::symlink_metadata(&paths.root).ok()?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return None;
    }
    let file_meta = std::fs::symlink_metadata(&paths.settings_file).ok()?;
    if file_meta.file_type().is_symlink() || !file_meta.is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(&paths.settings_file).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Reads `locale.language` from `{data_dir}/settings.json` strictly read-only.
fn read_active_language_readonly(data_dir: &Path) -> Option<LanguageTag> {
    let raw = std::fs::read_to_string(settings_file_path(data_dir)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let tag = value.get("locale")?.get("language")?.as_str()?;
    is_safe_language_tag(tag).then(|| LanguageTag::new(tag))
}

/// Gathers every installed plugin, language pack, and theme pack under `data_dir` without
/// modifying any file or starting any process. Carries no path and no URL.
#[must_use]
pub(crate) fn gather_extensions(
    data_dir: &Path,
    workspace_roots: &[PathBuf],
) -> DiagnosticsExtensions {
    let cfg = LibraryConfigStore::new(data_dir).load().unwrap_or_default();
    let projects: Vec<ProjectSettingsFile> = workspace_roots
        .iter()
        .filter_map(|root| read_project_settings_readonly(root))
        .collect();
    let records = cfg.installed_plugins.as_deref().unwrap_or_default();
    let inspected: Vec<(Option<PluginListEntry>, Vec<PluginHostGrant>)> = records
        .iter()
        .map(|record| {
            let entry =
                plugins_routes::listed_in(&cfg, workspace_roots, false, record.plugin_id.as_str());
            let fallback = entry
                .as_ref()
                .map(|e| requested_host_grants(&e.manifest))
                .unwrap_or_default();
            (entry, fallback)
        })
        .collect();
    let plugin_facts: Vec<PluginDiagnosticFacts<'_>> = records
        .iter()
        .zip(&inspected)
        .map(|(record, (entry, fallback))| {
            let source = cfg
                .sources
                .iter()
                .find(|s| s.id == record.source_id)
                .map_or_else(
                    || match &record.pin {
                        PluginPin::Commit { .. } => LibrarySourceKind::GitHub,
                        PluginPin::ContentHash { .. } => LibrarySourceKind::LocalFolder,
                    },
                    |s| s.kind,
                );
            let name = entry
                .as_ref()
                .map(|e| e.manifest.name.as_str())
                .or_else(|| record.manifest.as_ref().map(|m| m.name.as_str()))
                .unwrap_or(record.plugin_id.as_str());
            let version = entry
                .as_ref()
                .map(|e| e.manifest.version.as_str())
                .filter(|v| !v.is_empty())
                .unwrap_or(record.version.as_str());
            let author = entry
                .as_ref()
                .and_then(|e| e.manifest.author.as_deref())
                .or_else(|| record.manifest.as_ref().and_then(|m| m.author.as_deref()));
            let state = entry
                .as_ref()
                .map_or(PluginState::Incompatible, |e| e.state);
            PluginDiagnosticFacts {
                record,
                name,
                version,
                author,
                source,
                state,
                projects_enabled: count_projects_enabling_plugin(&projects, &record.plugin_id),
                fallback_requested_grants: fallback,
            }
        })
        .collect();
    let language_packs = list_installed_packs(data_dir);
    let active_language = read_active_language_readonly(data_dir);
    let mut extensions =
        evaluate_diagnostics_extensions(&plugin_facts, &language_packs, active_language.as_ref());
    extensions.themes = collect_diagnostics_themes(data_dir);
    extensions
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
    let extensions = gather_extensions(data_dir, &[]);
    report_with_extensions(
        git_version_output,
        harnesses,
        registry,
        ports,
        data_dir,
        server,
        Some(&extensions),
    )
}

/// Same as [`report`], attaching a pre-gathered [`DiagnosticsExtensions`] summary.
#[must_use]
pub fn report_with_extensions(
    git_version_output: Option<&str>,
    harnesses: &[HarnessDetection],
    registry: &dyn HarnessRegistry,
    ports: &[PortProbe],
    data_dir: &Path,
    server: Option<ServerState>,
    extensions: Option<&DiagnosticsExtensions>,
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
        extensions,
    })
}

/// `GET /api/diagnostics` and `POST /api/daemon/stop`.
pub fn install_router() -> Router<AppState> {
    Router::new()
        .route("/diagnostics", get(get_diagnostics))
        .route("/daemon/stop", post(stop_daemon))
}

/// The cached harness detection (`POST /api/harnesses/refresh` renews it), the Git version read
/// at start, and the installed plugins and language packs. The port and the server are left out:
/// the app reading this is answering.
async fn get_diagnostics(State(state): State<AppState>) -> Json<DiagnosticsReport> {
    let harnesses = state.detection_cache.get().await;
    let roots: Vec<PathBuf> = state
        .db
        .list_workspaces()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|w| w.root_path)
        .collect();
    let data_dir = state.data_dir.clone();
    let extensions = tokio::task::spawn_blocking(move || gather_extensions(&data_dir, &roots))
        .await
        .unwrap_or_default();
    Json(report_with_extensions(
        state.install.git_version_output.as_deref(),
        &harnesses,
        state.harness_registry.as_ref(),
        &[],
        &state.data_dir,
        None,
        Some(&extensions),
    ))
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

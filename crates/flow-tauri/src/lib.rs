#![deny(unsafe_code)]

//! Thin Tauri v2 desktop shell for Prometheon (Phase C2).
//!
//! This crate intentionally contains zero orchestration IPC handlers so the Desktop
//! and Browser frontends remain 100% identical: it boots `flow-daemon` in-process on
//! `127.0.0.1:0`, injects `window.__PROMETHEON_DAEMON_ORIGIN__` into the WebView before
//! any script executes, exposes only the thin native OS folder-picker command
//! (`pick_folder`), and shuts down the daemon gracefully on exit.

mod app_icon;
mod folder_picker;

pub use folder_picker::{
    DAEMON_PICKER_CAPABILITY_ID, ERR_PICKER_BUSY, ERR_PICKER_FAILED_PREFIX, ERR_PICKER_UNSUPPORTED,
    PICK_FOLDER_COMMAND, PICK_FOLDER_PERMISSION, build_daemon_picker_capability,
    normalize_daemon_origin_pattern, sanitize_initial_path, sanitize_title,
};

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use flow_daemon::{
    DaemonConfig, DaemonError, DirLockError, LockOrigin, RunningDaemon, TAURI_APP_ORIGINS,
    bundled_themes::{BUNDLED_THEMES_DIR_ENV, BUNDLED_THEMES_RESOURCE_DIR},
    start_daemon_as_with_bundled_themes,
};
use tauri::{
    AppHandle, Manager, RunEvent, Runtime, Url, WebviewUrl, WebviewWindowBuilder,
    webview::DownloadEvent,
};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// Default desktop window width matching the Prometheon 1352x780 laptop content target.
pub const DEFAULT_WINDOW_WIDTH: f64 = 1352.0;

/// Default desktop window height matching the Prometheon 1352x780 laptop content target.
pub const DEFAULT_WINDOW_HEIGHT: f64 = 780.0;

/// Minimum desktop window width guaranteeing zero horizontal chrome collapse (`VP-005`).
pub const MIN_WINDOW_WIDTH: f64 = 676.0;

/// Minimum desktop window height guaranteeing usable vertical workspace space (`VP-005`).
pub const MIN_WINDOW_HEIGHT: f64 = 560.0;

/// Default width of the lock refusal / startup notice window.
pub const LOCK_REFUSAL_WINDOW_WIDTH: f64 = 500.0;

/// Default height of the lock refusal / startup notice window.
pub const LOCK_REFUSAL_WINDOW_HEIGHT: f64 = 300.0;

/// Minimum width of the resizable lock refusal / startup notice window.
pub const LOCK_REFUSAL_MIN_WINDOW_WIDTH: f64 = 420.0;

/// Minimum height of the resizable lock refusal / startup notice window.
pub const LOCK_REFUSAL_MIN_WINDOW_HEIGHT: f64 = 260.0;

/// Primary desktop window label matching `capabilities/default.json`.
pub const MAIN_WINDOW_LABEL: &str = "main";

/// Window label for the single-instance lock refusal notice.
pub const LOCK_REFUSAL_WINDOW_LABEL: &str = "lock-refusal";

const NOTICE_SCHEME: &str = "prometheon-notice";
const NOTICE_PAGE_URL: &str = "prometheon-notice://localhost/lock-refusal";

/// Window global property read by `packages/canvas/src/origin.ts`.
pub const DAEMON_ORIGIN_GLOBAL: &str = "__PROMETHEON_DAEMON_ORIGIN__";

/// Environment variable overriding the isolated daemon data directory.
pub const FLOW_DATA_DIR_ENV: &str = "FLOW_DATA_DIR";

/// Environment variable providing comma-separated extra allowed browser origins.
pub const FLOW_ALLOWED_ORIGINS_ENV: &str = "FLOW_ALLOWED_ORIGINS";

/// Desktop launch flag opening the main window on the built-in safe theme (`?theme=safe`).
pub const SAFE_THEME_FLAG: &str = "--safe-theme";

/// Query string activating the safe theme before first paint.
pub const SAFE_THEME_QUERY: &str = "theme=safe";

/// Whether the desktop launch arguments request the safe theme (`--safe-theme`).
/// Stops scanning after `--`.
#[must_use]
pub fn has_safe_theme_flag<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for arg in args.into_iter().skip(1) {
        let text = arg.as_ref();
        if text == "--" {
            return false;
        }
        if text == SAFE_THEME_FLAG {
            return true;
        }
    }
    false
}

/// Managed state holding the embedded daemon handle until application exit.
struct ManagedDaemon(Mutex<Option<RunningDaemon>>);

/// Immutable rendered HTML served to the lock refusal window via [`NOTICE_SCHEME`].
struct ManagedNoticeHtml(String);

/// Structured message shown when a second desktop instance is refused by the data-directory lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockRefusalMessage {
    pub title: String,
    pub summary: String,
    pub holder: String,
    pub data_dir: String,
    pub guidance: String,
}

/// Formats a string as a double-quoted JavaScript/JSON string literal with extra
/// HTML/line-separator escaping (`<`, `>`, `&`, U+2028, U+2029) so injection into a
/// WebView initialization script cannot break out of string context.
fn escape_js_string_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for ch in value.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\u{08}' => escaped.push_str("\\b"),
            '\u{0C}' => escaped.push_str("\\f"),
            '<' => escaped.push_str("\\u003c"),
            '>' => escaped.push_str("\\u003e"),
            '&' => escaped.push_str("\\u0026"),
            '\u{2028}' => escaped.push_str("\\u2028"),
            '\u{2029}' => escaped.push_str("\\u2029"),
            c if (c as u32) <= 0x1F => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped.push('"');
    escaped
}

/// Returns `true` when `path` is empty or contains only Unicode whitespace.
fn is_blank_path(path: &Path) -> bool {
    path.as_os_str().is_empty() || path.to_str().is_some_and(|text| text.trim().is_empty())
}

/// Generates a safe JavaScript initialization snippet that sets
/// `window.__PROMETHEON_DAEMON_ORIGIN__` to the JSON/JS-escaped `origin` string.
#[must_use]
pub fn build_origin_init_script(origin: &str) -> String {
    format!(
        "window.{DAEMON_ORIGIN_GLOBAL} = {};",
        escape_js_string_literal(origin)
    )
}

/// Resolves the isolated daemon data directory with deterministic precedence:
/// 1. Non-blank `FLOW_DATA_DIR` override (`env_override`)
/// 2. Non-blank OS application data directory (`app_data_dir`)
/// 3. Explicit `fallback_dir`
#[must_use]
pub fn resolve_data_dir(
    env_override: Option<PathBuf>,
    app_data_dir: Result<PathBuf, String>,
    fallback_dir: PathBuf,
) -> PathBuf {
    if let Some(override_dir) = env_override
        && !is_blank_path(&override_dir)
    {
        return override_dir;
    }

    if let Ok(os_dir) = app_data_dir
        && !is_blank_path(&os_dir)
    {
        return os_dir;
    }

    fallback_dir
}

/// Builds the ordered list of candidate directories that may hold built static frontend
/// assets (`index.html`), checking bundled resource paths first and then workspace
/// `packages/canvas/dist` relative to `current_dir` and `current_exe`.
#[must_use]
pub fn static_dir_candidates(
    resource_dir: Option<&Path>,
    current_exe: Option<&Path>,
    current_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    let mut push_unique = |path: PathBuf| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };

    if let Some(res_dir) = resource_dir {
        push_unique(res_dir.join("dist"));
        push_unique(res_dir.join("canvas-dist"));
        push_unique(res_dir.to_path_buf());
    }

    if let Some(cwd) = current_dir {
        for ancestor in cwd.ancestors() {
            push_unique(ancestor.join("packages").join("canvas").join("dist"));
        }
    }

    if let Some(exe_path) = current_exe
        && let Some(exe_dir) = exe_path.parent()
    {
        for ancestor in exe_dir.ancestors() {
            push_unique(ancestor.join("packages").join("canvas").join("dist"));
        }
    }

    candidates
}

/// Returns the first candidate directory that exists and contains an `index.html` file.
#[must_use]
pub fn resolve_static_dir(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|dir| dir.is_dir() && dir.join("index.html").is_file())
        .cloned()
}

/// Constructs the embedded [`DaemonConfig`] bound to loopback `127.0.0.1:0` (ephemeral port)
/// with the platform's Tauri WebView origins plus `dev_url` when no static UI is served.
#[must_use]
pub fn build_daemon_config(
    data_dir: PathBuf,
    static_dir: Option<PathBuf>,
    dev_url: Option<&str>,
) -> DaemonConfig {
    let mut allowed_origins: Vec<String> = TAURI_APP_ORIGINS
        .iter()
        .map(|origin| (*origin).to_owned())
        .collect();
    if static_dir.is_none()
        && let Some(url) = dev_url
    {
        allowed_origins.push(url.to_owned());
    }
    DaemonConfig {
        data_dir,
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir,
        allowed_origins,
        git_config_global: None,
        plugin_clone_dir: std::env::temp_dir(),
    }
}

/// Whether a WebView download URL is allowed: only in-memory `blob:` URLs or loopback `http:`/`https:` URLs.
#[must_use]
pub fn is_allowed_download_url(url: &Url) -> bool {
    match url.scheme() {
        "blob" => true,
        "http" | "https" => matches!(
            url.host_str(),
            Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
        ),
        _ => false,
    }
}

/// Resolves a safe download path strictly inside `downloads_dir` using only the basename of
/// `requested`, appending ` (1)`..` (999)` before the extension when a file already exists.
#[must_use]
pub fn resolve_download_destination(
    downloads_dir: &Path,
    requested: &Path,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    let raw_name = requested
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .unwrap_or("prometheon-download");
    let candidate = downloads_dir.join(raw_name);
    if !exists(&candidate) {
        return candidate;
    }
    let name_path = Path::new(raw_name);
    let stem = name_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(raw_name);
    let ext = name_path.extension().and_then(|e| e.to_str());
    for n in 1..=999_u32 {
        let next = match ext {
            Some(ext) if !ext.is_empty() => format!("{stem} ({n}).{ext}"),
            _ => format!("{stem} ({n})"),
        };
        let path = downloads_dir.join(next);
        if !exists(&path) {
            return path;
        }
    }
    candidate
}

/// Where the main WebView loads its HTML shell from on launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitialWebviewSource {
    /// Load the built SPA directly from the embedded daemon's ephemeral HTTP origin.
    StaticDaemon,
    /// Load `index.html` via Tauri (`devUrl` in dev mode or the bundled fallback).
    BundledApp,
}

/// Theme launch mode selected for the main WebView window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeLaunchMode {
    /// Use the user's saved theme configuration.
    Default,
    /// Start on the built-in safe theme (`?theme=safe`) with no pack stylesheet or raw CSS.
    Safe,
}

/// Determines the initial WebView URL for the main window from the chosen [`InitialWebviewSource`]
/// and [`ThemeLaunchMode`].
pub fn resolve_initial_webview_url(
    origin: &str,
    source: InitialWebviewSource,
    theme: ThemeLaunchMode,
) -> Result<WebviewUrl, String> {
    let safe_theme = matches!(theme, ThemeLaunchMode::Safe);
    match source {
        InitialWebviewSource::StaticDaemon => {
            let mut parsed = Url::parse(origin)
                .map_err(|err| format!("invalid embedded daemon origin '{origin}': {err}"))?;
            if safe_theme {
                parsed.set_query(Some(SAFE_THEME_QUERY));
            }
            Ok(WebviewUrl::External(parsed))
        }
        InitialWebviewSource::BundledApp => {
            let path = if safe_theme {
                PathBuf::from(format!("index.html?{SAFE_THEME_QUERY}"))
            } else {
                PathBuf::from("index.html")
            };
            Ok(WebviewUrl::App(path))
        }
    }
}

fn format_started_ago(since_unix_secs: u64, now_unix_secs: u64) -> String {
    let elapsed = now_unix_secs.saturating_sub(since_unix_secs);
    let (n, unit) = match elapsed {
        0..60 => return "started just now".to_owned(),
        60..3_600 => (elapsed / 60, "minute"),
        3_600..86_400 => (elapsed / 3_600, "hour"),
        86_400.. => (elapsed / 86_400, "day"),
    };
    format!("started {n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Notice for a startup error that is not a lock conflict (for example a refused state.db path),
/// so the desktop app never quits without saying why. It has no running-process row.
#[must_use]
pub fn startup_failure_message(err: &DaemonError, data_dir: &Path) -> LockRefusalMessage {
    LockRefusalMessage {
        title: "Prometheon couldn't start".to_owned(),
        summary: err.to_string(),
        holder: String::new(),
        data_dir: data_dir.display().to_string(),
        guidance: "Fix the data folder, or choose another one, and open Prometheon again."
            .to_owned(),
    }
}

/// Pure decision mapping a daemon startup error to a lock refusal notice when the data folder is locked.
#[must_use]
pub fn lock_refusal_message(err: &DaemonError, now_unix_secs: u64) -> Option<LockRefusalMessage> {
    if let DaemonError::DataDirLocked {
        db_path,
        pid,
        executable,
        origin,
        started_at_utc_ms,
    } = err
    {
        let name = executable.as_deref().and_then(|exe| {
            Path::new(exe)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        });
        let since = started_at_utc_ms
            .and_then(|ms| u64::try_from(ms / 1000).ok())
            .filter(|secs| *secs > 0)
            .map(|secs| format_started_ago(secs, now_unix_secs));
        let holder = match *pid {
            None => "Another process (details unavailable)".to_owned(),
            Some(pid) => {
                let (label, kind) = match (name, *origin) {
                    (Some(name), kind) => (name, kind),
                    (None, Some(origin)) => (format!("Prometheon {origin}"), None),
                    (None, None) => ("Unknown process".to_owned(), None),
                };
                let inside =
                    kind.map_or_else(|| format!("PID {pid}"), |k| format!("{k}, PID {pid}"));
                since.map_or_else(
                    || format!("{label} ({inside})"),
                    |since| format!("{label} ({inside}), {since}"),
                )
            }
        };
        return Some(LockRefusalMessage {
            title: "Prometheon is already running".to_owned(),
            summary: "Another Prometheon is using this data folder's database, so this window can't open."
                .to_owned(),
            holder,
            data_dir: db_path.parent().unwrap_or(db_path).display().to_string(),
            guidance: "Switch to the open Prometheon window, or quit it and try again.".to_owned(),
        });
    }
    let DaemonError::Locked(DirLockError::AlreadyLocked { dir, holder }) = err else {
        return None;
    };
    let holder = match holder {
        None => "Another process (details unavailable)".to_owned(),
        Some(owner) => {
            let name = match owner.process.trim() {
                "" => "unknown process",
                process => process,
            };
            if owner.since_unix_secs == 0 {
                format!("{name} (PID {})", owner.pid)
            } else {
                let started = format_started_ago(owner.since_unix_secs, now_unix_secs);
                format!("{name} (PID {}), {started}", owner.pid)
            }
        }
    };
    Some(LockRefusalMessage {
        title: "Prometheon is already running".to_owned(),
        summary: "Another Prometheon is using this data folder, so this window can't open."
            .to_owned(),
        holder,
        data_dir: dir.display().to_string(),
        guidance: "Switch to the open Prometheon window, or quit it and try again.".to_owned(),
    })
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// Renders the compact desktop refusal window HTML using `DESIGN.md` built-in `base` OKLCH tokens.
#[must_use]
pub fn render_lock_refusal_html(notice: &LockRefusalMessage) -> String {
    let title = escape_html(&notice.title);
    let summary = escape_html(&notice.summary);
    let holder_row = if notice.holder.is_empty() {
        String::new()
    } else {
        format!(
            "<div><dt>Running process</dt><dd>{}</dd></div>",
            escape_html(&notice.holder)
        )
    };
    let data_dir = escape_html(&notice.data_dir);
    let guidance = escape_html(&notice.guidance);
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="UTF-8" />
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'" />
<title>{title}</title><style>
:root {{ color-scheme: light dark; --font-sans: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; --font-mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace; --background: oklch(0.985 0 0); --foreground: oklch(0.14 0 0); --muted: oklch(0.935 0 0); --muted-foreground: oklch(0.39 0 0); --primary-solid: oklch(0.2 0 0); --primary-solid-foreground: oklch(0.99 0 0); --ring: oklch(0.2 0 0); --status-warning: oklch(0.5 0.105 70); }}
@media (prefers-color-scheme: dark) {{ :root {{ --background: oklch(0.18 0 0); --foreground: oklch(0.96 0 0); --muted: oklch(0.155 0 0); --muted-foreground: oklch(0.77 0 0); --primary-solid: oklch(0.9 0 0); --primary-solid-foreground: oklch(0.15 0 0); --ring: oklch(0.9 0 0); --status-warning: oklch(0.84 0.135 80); }} }}
* {{ box-sizing: border-box; }}
body {{ margin: 0; height: 100vh; min-height: 100vh; padding: 20px 24px; display: flex; flex-direction: column; gap: 12px; overflow-y: auto; overscroll-behavior: contain; background: var(--background); color: var(--foreground); font-family: var(--font-sans); font-size: 13px; line-height: 1.5; -webkit-font-smoothing: antialiased; }}
.header {{ display: flex; align-items: center; gap: 10px; flex-shrink: 0; }}
.dot {{ width: 8px; height: 8px; border-radius: 999px; background: var(--status-warning); flex-shrink: 0; }}
h1 {{ margin: 0; font-size: 15px; font-weight: 600; letter-spacing: -0.02em; }}
p {{ margin: 0; color: var(--muted-foreground); overflow-wrap: anywhere; }}
dl {{ margin: 0; min-height: 0; max-height: 45vh; overflow-y: auto; overscroll-behavior: contain; padding: 10px 12px; border-radius: 6px; background: var(--muted); display: grid; gap: 8px; }}
dt {{ font-size: 11px; font-weight: 500; color: var(--foreground); }}
dd {{ margin: 2px 0 0; font-size: 12px; font-variant-numeric: tabular-nums; color: var(--muted-foreground); overflow-wrap: anywhere; }}
.path {{ font-family: var(--font-mono); overflow-wrap: anywhere; }}
.actions {{ margin-top: auto; padding-top: 4px; display: flex; justify-content: flex-end; flex-shrink: 0; }}
button {{ min-width: 76px; height: 32px; padding: 0 16px; border: 0; border-radius: 6px; background: var(--primary-solid); color: var(--primary-solid-foreground); font-family: var(--font-sans); font-size: 13px; font-weight: 500; cursor: pointer; transition: opacity 120ms ease; }}
button:hover {{ opacity: 0.92; }}
button:focus-visible {{ outline: 2px solid var(--ring); outline-offset: 2px; }}
@media (prefers-reduced-motion: reduce) {{ button {{ transition: none; }} }}
</style></head><body>
<div class="header"><span class="dot" aria-hidden="true"></span><h1>{title}</h1></div>
<p>{summary}</p>
<dl>{holder_row}<div><dt>Data folder</dt><dd class="path">{data_dir}</dd></div></dl>
<p>{guidance}</p>
<form class="actions" action="/dismiss" method="get"><button type="submit" autofocus>OK</button></form>
<script>window.addEventListener("keydown",function(e){{if(e.key==="Escape"||e.key==="Enter"){{e.preventDefault();window.location.assign("/dismiss");}}}});</script>
</body></html>"#
    )
}

fn show_lock_refusal_window<R: Runtime>(
    app: &tauri::App<R>,
    notice: &LockRefusalMessage,
) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(ManagedNoticeHtml(render_lock_refusal_html(notice)));
    let notice_url = Url::parse(NOTICE_PAGE_URL)?;
    let initial_load = AtomicBool::new(true);
    let dismiss_handle = app.handle().clone();
    WebviewWindowBuilder::new(
        app,
        LOCK_REFUSAL_WINDOW_LABEL,
        WebviewUrl::CustomProtocol(notice_url),
    )
    .title(&notice.title)
    .inner_size(LOCK_REFUSAL_WINDOW_WIDTH, LOCK_REFUSAL_WINDOW_HEIGHT)
    .min_inner_size(
        LOCK_REFUSAL_MIN_WINDOW_WIDTH,
        LOCK_REFUSAL_MIN_WINDOW_HEIGHT,
    )
    .resizable(true)
    .minimizable(false)
    .maximizable(false)
    .center()
    .focused(true)
    .on_navigation(move |_| {
        if initial_load.swap(false, Ordering::SeqCst) {
            return true;
        }
        dismiss_handle.exit(1);
        false
    })
    .build()?;
    Ok(())
}

/// Gracefully shuts down and removes the managed embedded daemon if still running.
fn shutdown_managed_daemon<R: Runtime>(app_handle: &AppHandle<R>) {
    let Some(state) = app_handle.try_state::<ManagedDaemon>() else {
        return;
    };

    let daemon = match state.0.lock() {
        Ok(mut guard) => guard.take(),
        Err(poisoned) => {
            tracing::error!(
                "managed daemon mutex poisoned during shutdown; recovering handle to clean up"
            );
            poisoned.into_inner().take()
        }
    };

    if let Some(running) = daemon {
        tracing::info!(origin = %running.origin(), "shutting down embedded flow-daemon");
        tauri::async_runtime::block_on(running.shutdown());
        tracing::info!("embedded flow-daemon shutdown complete");
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(
            "flow_tauri=info,flow_daemon=info,flow_engine=info,flow_git_cas=info,flow_harnesses=info,tower_http=info",
        )
    });

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer())
        .try_init();
}

pub(crate) fn build_app_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

/// Boots the Prometheon Tauri v2 desktop wrapper, starting `flow-daemon` in-process on an
/// ephemeral loopback port and opening the centered `1352x780` (min `676x560`) main WebView window.
pub fn run() {
    init_tracing();

    let builder = tauri::Builder::default()
        .manage(folder_picker::PickerGate::new())
        .invoke_handler(tauri::generate_handler![folder_picker::pick_folder])
        .register_uri_scheme_protocol(NOTICE_SCHEME, |ctx, _request| {
            let mut response = tauri::http::Response::new(Vec::new());
            if ctx.webview_label() == LOCK_REFUSAL_WINDOW_LABEL
                && let Some(html) = ctx.app_handle().try_state::<ManagedNoticeHtml>()
            {
                *response.body_mut() = html.0.as_bytes().to_vec();
                response.headers_mut().insert(
                    tauri::http::header::CONTENT_TYPE,
                    tauri::http::header::HeaderValue::from_static("text/html; charset=utf-8"),
                );
            } else {
                *response.status_mut() = tauri::http::StatusCode::NOT_FOUND;
            }
            response
        })
        .setup(|app| {
        let env_override = std::env::var_os(FLOW_DATA_DIR_ENV).map(PathBuf::from);
        // The same folder as the standalone daemon's default: <OS data home>/<app identifier>.
        let app_data_dir = flow_daemon::storage_compat::default_data_dir()
            .ok_or_else(|| "the OS data home is unknown".to_owned());
        let fallback_dir = std::env::temp_dir().join("prometheon-data");
        let data_dir = resolve_data_dir(env_override, app_data_dir, fallback_dir);

        let resource_dir = app.path().resource_dir().ok();
        let current_exe = std::env::current_exe().ok();
        let current_dir = std::env::current_dir().ok();
        let candidates = static_dir_candidates(
            resource_dir.as_deref(),
            current_exe.as_deref(),
            current_dir.as_deref(),
        );
        let static_dir = resolve_static_dir(&candidates);
        let has_static_dir = static_dir.is_some();

        let dev_url = cfg!(debug_assertions)
            .then(|| app.config().build.dev_url.as_ref().map(Url::as_str))
            .flatten();
        let shown_data_dir = data_dir.clone();
        let mut config = build_daemon_config(data_dir, static_dir, dev_url);
        if let Ok(extra) = std::env::var(FLOW_ALLOWED_ORIGINS_ENV) {
            config
                .allowed_origins
                .extend(extra.split(',').map(str::to_owned));
        }
        let bundled_themes_dir = std::env::var_os(BUNDLED_THEMES_DIR_ENV)
            .is_none()
            .then(|| {
                resource_dir
                    .as_deref()
                    .map(|dir| dir.join(BUNDLED_THEMES_RESOURCE_DIR))
            })
            .flatten();
        let safe_theme = has_safe_theme_flag(std::env::args());
        let daemon = match tauri::async_runtime::block_on(start_daemon_as_with_bundled_themes(
            config,
            LockOrigin::Tauri,
            bundled_themes_dir,
        )) {
            Ok(daemon) => daemon,
            Err(err) => {
                let now_unix_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                if let Some(notice) = lock_refusal_message(&err, now_unix_secs) {
                    tracing::warn!(
                        error = %err,
                        "second Prometheon desktop instance refused by data directory lock"
                    );
                    eprintln!("{err} (or set {FLOW_DATA_DIR_ENV})");
                    if show_lock_refusal_window(app, &notice).is_err() {
                        std::process::exit(1);
                    }
                    return Ok(());
                }
                tracing::error!(error = %err, "the embedded daemon could not start");
                eprintln!("{err} (or set {FLOW_DATA_DIR_ENV})");
                let notice = startup_failure_message(&err, &shown_data_dir);
                if show_lock_refusal_window(app, &notice).is_err() {
                    return Err(Box::new(err));
                }
                return Ok(());
            }
        };
        let origin = daemon.origin();
        match build_daemon_picker_capability(&origin) {
            Ok(capability) => {
                if let Err(err) = app.add_capability(capability) {
                    tracing::error!(
                        origin = %origin,
                        error = %err,
                        "failed to register embedded-daemon folder picker capability"
                    );
                }
            }
            Err(err) => {
                tracing::error!(
                    origin = %origin,
                    error = %err,
                    "failed to build embedded-daemon folder picker capability"
                );
            }
        }

        let webview_source = if has_static_dir {
            InitialWebviewSource::StaticDaemon
        } else {
            InitialWebviewSource::BundledApp
        };
        let theme_mode = if safe_theme {
            ThemeLaunchMode::Safe
        } else {
            ThemeLaunchMode::Default
        };
        let initial_url = match resolve_initial_webview_url(&origin, webview_source, theme_mode) {
            Ok(url) => url,
            Err(err) => {
                tracing::error!(error = %err, "failed to resolve initial WebView URL; shutting down embedded flow-daemon");
                tauri::async_runtime::block_on(daemon.shutdown());
                return Err(Box::new(std::io::Error::other(err)));
            }
        };

        let init_script = build_origin_init_script(&origin);
        let window_result = WebviewWindowBuilder::new(app, MAIN_WINDOW_LABEL, initial_url)
            .title("Prometheon")
            .inner_size(DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)
            .min_inner_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
            .center()
            .resizable(true)
            .initialization_script(&init_script)
            .on_download(|webview, event| {
                match event {
                    DownloadEvent::Requested { url, destination } => {
                        if !is_allowed_download_url(&url) {
                            tracing::warn!(url = %url, "blocked WebView download from disallowed URL");
                            return false;
                        }
                        if let Ok(dir) = webview.app_handle().path().download_dir()
                            && dir.is_absolute()
                        {
                            let _ = std::fs::create_dir_all(&dir);
                            *destination = resolve_download_destination(&dir, destination, Path::exists);
                        }
                        true
                    }
                    DownloadEvent::Finished { url, path, success } => {
                        if success {
                            tracing::info!(url = %url, path = ?path, "WebView download finished");
                        } else {
                            tracing::warn!(url = %url, path = ?path, "WebView download failed");
                        }
                        true
                    }
                    _ => true,
                }
            })
            .build();

        if let Err(err) = window_result {
            tracing::error!(error = %err, "failed to create main WebView window; shutting down embedded flow-daemon");
            tauri::async_runtime::block_on(daemon.shutdown());
            return Err(Box::new(err));
        }

        tracing::info!(
            origin = %origin,
            serving_static_ui = has_static_dir,
            "Prometheon desktop shell ready"
        );
        // `prometheon stop` (POST /api/daemon/stop) quits the app, which shuts the daemon down.
        let stop = daemon.stop_requested_owned();
        let handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            stop.await;
            handle.exit(0);
        });
        app_icon::spawn_theme_icon_sync(
            app.handle().clone(),
            daemon.watch_theme_icon(),
            theme_mode,
        );
        app.manage(ManagedDaemon(Mutex::new(Some(daemon))));
        Ok(())
    });

    let app = match builder.build(build_app_context()) {
        Ok(app) => app,
        Err(err) => {
            tracing::error!(error = %err, "failed to initialize Prometheon Tauri application");
            eprintln!("failed to initialize Prometheon Tauri application: {err}");
            std::process::exit(1);
        }
    };

    app.run(|app_handle, event| {
        if let RunEvent::ExitRequested {
            code: None, api, ..
        } = &event
            && app_handle.try_state::<ManagedNoticeHtml>().is_some()
        {
            api.prevent_exit();
            app_handle.exit(1);
        } else if let RunEvent::Exit = event {
            shutdown_managed_daemon(app_handle);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    use flow_daemon::{DaemonError, DirLockError, LockOrigin, LockOwner, TAURI_APP_ORIGINS};
    use tauri::WebviewUrl;

    use super::{
        DAEMON_ORIGIN_GLOBAL, DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, InitialWebviewSource,
        LOCK_REFUSAL_MIN_WINDOW_HEIGHT, LOCK_REFUSAL_MIN_WINDOW_WIDTH, LOCK_REFUSAL_WINDOW_HEIGHT,
        LOCK_REFUSAL_WINDOW_WIDTH, LockRefusalMessage, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
        ThemeLaunchMode, build_daemon_config, build_origin_init_script, has_safe_theme_flag,
        is_allowed_download_url, lock_refusal_message, render_lock_refusal_html, resolve_data_dir,
        resolve_download_destination, resolve_initial_webview_url, resolve_static_dir,
        startup_failure_message, static_dir_candidates,
    };

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// Isolated ephemeral test directory cleaned up automatically on drop.
    struct IsolatedTestDir {
        path: PathBuf,
    }

    impl IsolatedTestDir {
        fn new(prefix: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "prometheon-flow-tauri-{prefix}-{}-{nanos}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir)?;
            Ok(Self { path: dir })
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for IsolatedTestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn build_origin_init_script_sets_global_and_escapes_special_characters() {
        let standard = build_origin_init_script("http://127.0.0.1:54321");
        assert_eq!(
            standard,
            format!(r#"window.{DAEMON_ORIGIN_GLOBAL} = "http://127.0.0.1:54321";"#)
        );

        let hostile = "http://127.0.0.1:8080/\"\\</script>\n\r\t&\u{2028}\u{2029}\u{0000}";
        let script = build_origin_init_script(hostile);
        assert!(script.starts_with(&format!("window.{DAEMON_ORIGIN_GLOBAL} = \"")));
        assert!(script.ends_with("\";"));
        assert!(!script.contains("</script>"));
        assert!(!script.contains('\n'));
        assert!(!script.contains('\r'));
        assert!(!script.contains('\u{2028}'));
        assert!(!script.contains('\u{2029}'));
        assert!(script.contains(r#"\"\\"#));
        assert!(script.contains(r"\u003c/script\u003e"));
        assert!(script.contains(r"\n\r\t\u0026\u2028\u2029\u0000"));
    }

    #[test]
    fn resolve_data_dir_honors_env_override_then_app_data_then_fallback() {
        let env_dir = PathBuf::from("/tmp/prometheon-env-override");
        let os_dir = PathBuf::from("/tmp/prometheon-os-app-data");
        let fallback_dir = PathBuf::from("/tmp/prometheon-fallback");

        assert_eq!(
            resolve_data_dir(
                Some(env_dir.clone()),
                Ok(os_dir.clone()),
                fallback_dir.clone()
            ),
            env_dir
        );

        assert_eq!(
            resolve_data_dir(
                Some(PathBuf::from("   ")),
                Ok(os_dir.clone()),
                fallback_dir.clone()
            ),
            os_dir
        );

        assert_eq!(
            resolve_data_dir(None, Ok(os_dir.clone()), fallback_dir.clone()),
            os_dir
        );

        assert_eq!(
            resolve_data_dir(
                None,
                Err("app data dir unavailable".to_owned()),
                fallback_dir.clone()
            ),
            fallback_dir
        );

        assert_eq!(
            resolve_data_dir(None, Ok(PathBuf::new()), fallback_dir.clone()),
            fallback_dir
        );
    }

    #[test]
    fn build_daemon_config_binds_ephemeral_loopback_with_data_dir() {
        let data_dir = PathBuf::from("/isolated/prometheon-data");
        let static_dir = Some(PathBuf::from("/isolated/canvas-dist"));
        let expected_tauri: Vec<String> =
            TAURI_APP_ORIGINS.iter().map(|s| (*s).to_owned()).collect();

        let with_static = build_daemon_config(
            data_dir.clone(),
            static_dir.clone(),
            Some("http://127.0.0.1:5173/"),
        );
        assert_eq!(with_static.host, "127.0.0.1");
        assert_eq!(with_static.port, 0);
        assert_eq!(with_static.data_dir, data_dir);
        assert_eq!(with_static.static_dir, static_dir);
        assert_eq!(with_static.allowed_origins, expected_tauri);

        let dev_config = build_daemon_config(data_dir, None, Some("http://127.0.0.1:5173/"));
        let mut expected_dev = expected_tauri;
        expected_dev.push("http://127.0.0.1:5173/".to_owned());
        assert_eq!(dev_config.allowed_origins, expected_dev);
    }

    #[test]
    fn resolve_static_dir_and_initial_url_selection() -> Result<(), Box<dyn std::error::Error>> {
        let sandbox = IsolatedTestDir::new("static-dir")?;
        let empty_dir = sandbox.path().join("empty");
        let missing_dir = sandbox.path().join("missing");
        let valid_dir = sandbox.path().join("packages").join("canvas").join("dist");
        fs::create_dir_all(&empty_dir)?;
        fs::create_dir_all(&valid_dir)?;
        fs::write(
            valid_dir.join("index.html"),
            "<!doctype html><title>ok</title>",
        )?;

        let candidates = vec![empty_dir, missing_dir, valid_dir.clone()];
        assert_eq!(resolve_static_dir(&candidates), Some(valid_dir.clone()));

        let discovered = static_dir_candidates(None, None, Some(sandbox.path()));
        assert_eq!(resolve_static_dir(&discovered), Some(valid_dir));

        let external = resolve_initial_webview_url(
            "http://127.0.0.1:41234",
            InitialWebviewSource::StaticDaemon,
            ThemeLaunchMode::Default,
        )?;
        let WebviewUrl::External(url) = external else {
            return Err("expected WebviewUrl::External when static_dir is present".into());
        };
        assert_eq!(url.as_str(), "http://127.0.0.1:41234/");

        let app_url = resolve_initial_webview_url(
            "http://127.0.0.1:41234",
            InitialWebviewSource::BundledApp,
            ThemeLaunchMode::Default,
        )?;
        let WebviewUrl::App(path) = app_url else {
            return Err("expected WebviewUrl::App when static_dir is absent".into());
        };
        assert_eq!(path, PathBuf::from("index.html"));

        Ok(())
    }

    #[tokio::test]
    async fn in_process_daemon_boots_on_ephemeral_port_for_tauri_shell()
    -> Result<(), Box<dyn std::error::Error>> {
        let sandbox = IsolatedTestDir::new("ephemeral-daemon")?;
        let mut config = build_daemon_config(sandbox.path().to_path_buf(), None, None);
        // The daemon reads the global Git identity at boot: a fake one in the sandbox, never
        // the developer's.
        let git_home = IsolatedTestDir::new("ephemeral-daemon-git")?;
        let gitconfig = git_home.path().join(".gitconfig");
        fs::write(
            &gitconfig,
            "[user]\n\tname = Test Shell\n\temail = shell@example.invalid\n",
        )?;
        config.git_config_global = Some(gitconfig);
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 0);
        let expected_tauri: Vec<String> =
            TAURI_APP_ORIGINS.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(config.allowed_origins, expected_tauri);

        // No CLI on this computer is detected or started by a test.
        let daemon = flow_daemon::start_daemon_without_clis(config).await?;
        let addr = daemon.addr();
        let origin = daemon.origin();

        assert_ne!(
            addr.port(),
            0,
            "ephemeral port must resolve to a non-zero port"
        );
        assert!(
            origin.starts_with("http://127.0.0.1:"),
            "expected loopback HTTP origin, got {origin}"
        );
        assert!(
            sandbox.path().join("state.db").is_file(),
            "embedded daemon must initialize SQLite database inside isolated data_dir"
        );

        let init_script = build_origin_init_script(&origin);
        assert_eq!(
            init_script,
            format!(r#"window.{DAEMON_ORIGIN_GLOBAL} = "{origin}";"#)
        );

        let external = resolve_initial_webview_url(
            &origin,
            InitialWebviewSource::StaticDaemon,
            ThemeLaunchMode::Default,
        )?;
        let WebviewUrl::External(url) = external else {
            return Err("expected WebviewUrl::External for live daemon origin".into());
        };
        assert_eq!(url.as_str(), format!("{origin}/"));

        daemon.shutdown().await;
        Ok(())
    }

    #[test]
    fn lock_refusal_message_classifies_daemon_errors() -> Result<(), Box<dyn std::error::Error>> {
        let dir = PathBuf::from("/tmp/prometheon-data");
        let now = 1_700_000_000;
        let owner = |pid, name: &str, since| {
            Some(LockOwner {
                pid,
                process: name.to_owned(),
                since_unix_secs: since,
            })
        };

        for (holder, expected_holder) in [
            (
                owner(42, "flow-tauri", now - 10),
                "flow-tauri (PID 42), started just now",
            ),
            (
                owner(42, "flow-tauri", now - 720),
                "flow-tauri (PID 42), started 12 minutes ago",
            ),
            (
                owner(42, "flow-tauri", now - 3_600),
                "flow-tauri (PID 42), started 1 hour ago",
            ),
            (
                owner(7, "flow-daemon", now - 172_800),
                "flow-daemon (PID 7), started 2 days ago",
            ),
            (owner(99, "flow-daemon", 0), "flow-daemon (PID 99)"),
            (
                owner(7, "   ", now - 60),
                "unknown process (PID 7), started 1 minute ago",
            ),
            (None, "Another process (details unavailable)"),
        ] {
            let err = DaemonError::Locked(DirLockError::AlreadyLocked {
                dir: dir.clone(),
                holder,
            });
            assert_eq!(
                lock_refusal_message(&err, now),
                Some(LockRefusalMessage {
                    title: "Prometheon is already running".to_owned(),
                    summary:
                        "Another Prometheon is using this data folder, so this window can't open."
                            .to_owned(),
                    holder: expected_holder.to_owned(),
                    data_dir: dir.display().to_string(),
                    guidance: "Switch to the open Prometheon window, or quit it and try again."
                        .to_owned(),
                }),
            );
        }

        for err in [
            DaemonError::Locked(DirLockError::Io {
                path: dir.join(".writer.lock"),
                source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
            }),
            DaemonError::Io(std::io::Error::other("address in use")),
            DaemonError::Database("sqlite error".to_owned()),
        ] {
            assert_eq!(lock_refusal_message(&err, now), None);
        }

        let exe = "/Applications/Prometheon.app/Contents/MacOS/prometheon";
        let hour_ago = Some(i64::try_from((now - 3_600) * 1000)?);
        for (pid, executable, origin, started_at_utc_ms, expected_holder) in [
            (
                Some(42),
                Some(exe),
                Some(LockOrigin::Tauri),
                hour_ago,
                "prometheon (desktop app, PID 42), started 1 hour ago",
            ),
            (
                Some(42),
                Some(exe),
                Some(LockOrigin::Daemon),
                None,
                "prometheon (daemon, PID 42)",
            ),
            (
                Some(42),
                None,
                Some(LockOrigin::Daemon),
                hour_ago,
                "Prometheon daemon (PID 42), started 1 hour ago",
            ),
            (Some(42), None, None, None, "Unknown process (PID 42)"),
            (
                None,
                None,
                None,
                None,
                "Another process (details unavailable)",
            ),
        ] {
            let err = DaemonError::DataDirLocked {
                db_path: dir.join("state.db"),
                pid,
                executable: executable.map(str::to_owned),
                origin,
                started_at_utc_ms,
            };
            let notice = lock_refusal_message(&err, now).ok_or("expected refusal notice")?;
            assert_eq!(notice.holder, expected_holder);
            assert_eq!(notice.data_dir, dir.display().to_string());
        }
        Ok(())
    }

    #[test]
    fn render_lock_refusal_html_escapes_fields_and_wires_dismiss()
    -> Result<(), Box<dyn std::error::Error>> {
        let now = 1_700_000_000;
        let err = DaemonError::Locked(DirLockError::AlreadyLocked {
            dir: PathBuf::from(r#"/tmp/<prometheon>&"data""#),
            holder: Some(LockOwner {
                pid: 1234,
                process: "<script>alert('x')</script>".to_owned(),
                since_unix_secs: now - 720,
            }),
        });
        let notice = lock_refusal_message(&err, now).ok_or("expected refusal notice")?;
        let html = render_lock_refusal_html(&notice);

        assert!(html.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;"));
        assert!(!html.contains("<script>alert"));
        assert!(
            html.contains(r#"<dd class="path">/tmp/&lt;prometheon&gt;&amp;&quot;data&quot;</dd>"#)
        );
        assert!(!html.contains("border: 1px"));
        assert!(html.contains("color-scheme: light dark;"));
        assert!(html.contains("overflow-y: auto;"));
        assert!(html.contains("overflow-wrap: anywhere;"));
        assert!(html.contains("oklch("));
        assert!(html.contains(r#"action="/dismiss""#));
        assert!(html.contains(r#"e.key==="Escape"||e.key==="Enter""#));
        Ok(())
    }

    #[test]
    fn window_bounds_match_viewport_floor_and_laptop_default_target() {
        const {
            assert!(MIN_WINDOW_WIDTH <= DEFAULT_WINDOW_WIDTH);
            assert!(MIN_WINDOW_HEIGHT <= DEFAULT_WINDOW_HEIGHT);
            assert!(LOCK_REFUSAL_MIN_WINDOW_WIDTH <= LOCK_REFUSAL_WINDOW_WIDTH);
            assert!(LOCK_REFUSAL_MIN_WINDOW_HEIGHT <= LOCK_REFUSAL_WINDOW_HEIGHT);
        }
        assert_eq!(DEFAULT_WINDOW_WIDTH, 1352.0);
        assert_eq!(DEFAULT_WINDOW_HEIGHT, 780.0);
        assert_eq!(MIN_WINDOW_WIDTH, 676.0);
        assert_eq!(MIN_WINDOW_HEIGHT, 560.0);

        assert_eq!(LOCK_REFUSAL_WINDOW_WIDTH, 500.0);
        assert_eq!(LOCK_REFUSAL_WINDOW_HEIGHT, 300.0);
        assert_eq!(LOCK_REFUSAL_MIN_WINDOW_WIDTH, 420.0);
        assert_eq!(LOCK_REFUSAL_MIN_WINDOW_HEIGHT, 260.0);
    }

    #[test]
    fn fallback_web_shell_uses_dual_theme_oklch_tokens_without_hex_literals() {
        let html = include_str!("../web-shell/index.html");
        assert!(html.contains("color-scheme: light dark;"));
        assert!(html.contains("@media (prefers-color-scheme: dark)"));
        assert!(html.contains("oklch("));
        let style_block = html
            .split("<style>")
            .nth(1)
            .and_then(|rest| rest.split("</style>").next())
            .unwrap_or("");
        assert!(!style_block.is_empty());
        assert!(
            !style_block.contains('#'),
            "fallback web-shell styles must use OKLCH tokens, not hex colors"
        );
    }

    #[test]
    fn a_startup_failure_that_is_not_a_lock_still_shows_a_notice() {
        let err = DaemonError::Unprocessable("state.db is a dangling symlink".to_owned());
        assert_eq!(lock_refusal_message(&err, 1_700_000_000), None);
        let notice = startup_failure_message(&err, Path::new("/isolated/<data>"));
        let html = render_lock_refusal_html(&notice);
        assert!(html.contains("Prometheon couldn&#39;t start"));
        assert!(html.contains("state.db is a dangling symlink"));
        assert!(html.contains(r#"<dd class="path">/isolated/&lt;data&gt;</dd>"#));
        assert!(!html.contains("Running process"));
    }

    #[test]
    fn resolve_download_destination_sanitizes_and_deduplicates() {
        let dir = Path::new("/Users/tester/Downloads");
        assert_eq!(
            resolve_download_destination(dir, Path::new("../../evil.json"), |_| false),
            dir.join("evil.json")
        );
        assert_eq!(
            resolve_download_destination(dir, Path::new(".."), |_| false),
            dir.join("prometheon-download")
        );
        assert_eq!(
            resolve_download_destination(dir, Path::new("prometheon-settings.json"), |p| {
                p == dir.join("prometheon-settings.json")
            }),
            dir.join("prometheon-settings (1).json")
        );
        assert_eq!(
            resolve_download_destination(dir, Path::new("export"), |p| {
                p == dir.join("export") || p == dir.join("export (1)")
            }),
            dir.join("export (2)")
        );
    }

    #[test]
    fn is_allowed_download_url_allows_only_blob_and_loopback()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(is_allowed_download_url(&tauri::Url::parse(
            "blob:http://127.0.0.1:41234/abc-123"
        )?));
        assert!(is_allowed_download_url(&tauri::Url::parse(
            "http://127.0.0.1:41234/api/settings/export"
        )?));
        assert!(is_allowed_download_url(&tauri::Url::parse(
            "https://localhost:8443/export"
        )?));
        assert!(!is_allowed_download_url(&tauri::Url::parse(
            "https://evil.example/payload"
        )?));
        assert!(!is_allowed_download_url(&tauri::Url::parse(
            "file:///etc/passwd"
        )?));
        Ok(())
    }

    #[test]
    fn safe_theme_flag_and_initial_url_query() -> Result<(), Box<dyn std::error::Error>> {
        assert!(!has_safe_theme_flag(["prometheon"]));
        assert!(has_safe_theme_flag(["prometheon", "--safe-theme"]));
        assert!(has_safe_theme_flag(["prometheon", "--foo", "--safe-theme"]));
        assert!(!has_safe_theme_flag(["prometheon", "--", "--safe-theme"]));
        assert!(!has_safe_theme_flag(["--safe-theme"]));
        assert!(!has_safe_theme_flag(["prometheon", "--safe-theme=1"]));

        let external = resolve_initial_webview_url(
            "http://127.0.0.1:41234",
            InitialWebviewSource::StaticDaemon,
            ThemeLaunchMode::Safe,
        )?;
        let WebviewUrl::External(url) = external else {
            return Err("expected WebviewUrl::External for safe theme with static_dir".into());
        };
        assert_eq!(url.as_str(), "http://127.0.0.1:41234/?theme=safe");

        let app_url = resolve_initial_webview_url(
            "http://127.0.0.1:41234",
            InitialWebviewSource::BundledApp,
            ThemeLaunchMode::Safe,
        )?;
        let WebviewUrl::App(path) = app_url else {
            return Err("expected WebviewUrl::App for safe theme without static_dir".into());
        };
        assert_eq!(path, PathBuf::from("index.html?theme=safe"));
        Ok(())
    }
}

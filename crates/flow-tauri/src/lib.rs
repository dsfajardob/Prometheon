#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Thin Tauri v2 desktop shell for Prometheon (Phase C2).
//!
//! This crate intentionally contains zero orchestration IPC handlers so the Desktop
//! and Browser frontends remain 100% identical: it boots `flow-daemon` in-process on
//! `127.0.0.1:0`, injects `window.__PROMETHEON_DAEMON_ORIGIN__` into the WebView before
//! any script executes, and shuts down the daemon gracefully on exit.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::Mutex,
};

use flow_daemon::{
    DaemonConfig, DaemonError, DirLockError, LockOwner, RunningDaemon, TAURI_APP_ORIGINS,
    start_daemon,
};
use tauri::{
    AppHandle, Manager, RunEvent, Runtime, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// Default desktop window width matching the Prometheon 1440x900 UI baseline.
pub const DEFAULT_WINDOW_WIDTH: f64 = 1440.0;

/// Default desktop window height matching the Prometheon 1440x900 UI baseline.
pub const DEFAULT_WINDOW_HEIGHT: f64 = 900.0;

/// Default maximum concurrent harness executions for the embedded daemon.
pub const DEFAULT_MAX_CONCURRENCY: usize = 4;

/// Primary desktop window label matching `capabilities/default.json`.
pub const MAIN_WINDOW_LABEL: &str = "main";

/// Window label for the single-instance lock refusal notice.
pub const LOCK_REFUSAL_WINDOW_LABEL: &str = "lock-refusal";

/// Compact width for the lock refusal notice window.
const LOCK_REFUSAL_WINDOW_WIDTH: f64 = 500.0;

/// Compact height for the lock refusal notice window.
const LOCK_REFUSAL_WINDOW_HEIGHT: f64 = 300.0;

/// Internal URI scheme serving the lock refusal notice window without network or filesystem probes.
const NOTICE_SCHEME: &str = "prometheon-notice";
const NOTICE_WINDOWS_HOST: &str = "prometheon-notice.localhost";
const NOTICE_PAGE_PATH: &str = "/lock-refusal";
const NOTICE_DISMISS_PATH: &str = "/dismiss";
const NOTICE_PAGE_URL: &str = "prometheon-notice://localhost/lock-refusal";

/// Window global property read by `packages/canvas/src/origin.ts`.
pub const DAEMON_ORIGIN_GLOBAL: &str = "__PROMETHEON_DAEMON_ORIGIN__";

/// Environment variable overriding the isolated daemon data directory.
pub const FLOW_DATA_DIR_ENV: &str = "FLOW_DATA_DIR";

/// Environment variable providing comma-separated extra allowed browser origins.
pub const FLOW_ALLOWED_ORIGINS_ENV: &str = "FLOW_ALLOWED_ORIGINS";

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
        max_concurrency: DEFAULT_MAX_CONCURRENCY,
        static_dir,
        allowed_origins,
    }
}

/// Determines the initial WebView URL for the main window:
/// - When `has_static_dir` is `true`, loads the built SPA directly from the embedded
///   daemon's ephemeral HTTP origin (`WebviewUrl::External`).
/// - When `has_static_dir` is `false`, loads `index.html` via Tauri (`devUrl` in dev mode
///   or the bundled `web-shell/index.html` fallback), with the daemon origin injected via
///   initialization script.
pub fn resolve_initial_webview_url(
    origin: &str,
    has_static_dir: bool,
) -> Result<WebviewUrl, String> {
    if has_static_dir {
        let parsed = Url::parse(origin)
            .map_err(|err| format!("invalid embedded daemon origin '{origin}': {err}"))?;
        Ok(WebviewUrl::External(parsed))
    } else {
        Ok(WebviewUrl::App(PathBuf::from("index.html")))
    }
}

/// Formats a Unix timestamp (seconds since 1970-01-01T00:00:00Z) as `YYYY-MM-DD HH:MM:SS UTC`.
fn format_utc_timestamp(unix_secs: u64) -> String {
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    let Ok(days) = i64::try_from(unix_secs / 86_400) else {
        return format!("unix {unix_secs}");
    };
    let Some(z) = days.checked_add(719_468) else {
        return format!("unix {unix_secs}");
    };
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn format_lock_holder(owner: &LockOwner) -> String {
    let process = owner.process.trim();
    let name = if process.is_empty() {
        "unknown process"
    } else {
        process
    };
    if owner.since_unix_secs == 0 {
        format!("{name} (PID {}), start time unavailable", owner.pid)
    } else {
        format!(
            "{name} (PID {}), since {}",
            owner.pid,
            format_utc_timestamp(owner.since_unix_secs)
        )
    }
}

/// Pure decision mapping an embedded daemon startup error to a user-facing lock refusal notice.
///
/// Returns `Some` only when startup was refused because another live process holds the data
/// folder lock ([`DirLockError::AlreadyLocked`]); all other startup errors return `None` so
/// the app reports and aborts normally.
#[must_use]
pub fn lock_refusal_message(err: &DaemonError) -> Option<LockRefusalMessage> {
    match err {
        DaemonError::Locked(DirLockError::AlreadyLocked { dir, holder }) => {
            let holder_text = match holder {
                Some(owner) => format_lock_holder(owner),
                None => "Another process (details unavailable)".to_owned(),
            };
            Some(LockRefusalMessage {
                title: "Prometheon is already running".to_owned(),
                summary: "Prometheon is already running on this data folder.".to_owned(),
                holder: holder_text,
                data_dir: dir.display().to_string(),
                guidance: "Switch to the running Prometheon window, stop that process, or launch with a different FLOW_DATA_DIR.".to_owned(),
            })
        }
        DaemonError::Locked(DirLockError::Io { .. })
        | DaemonError::Validation(_)
        | DaemonError::Unprocessable(_)
        | DaemonError::NotFound(_)
        | DaemonError::BadRequest(_)
        | DaemonError::Database(_)
        | DaemonError::Contract(_)
        | DaemonError::Engine(_)
        | DaemonError::Io(_)
        | DaemonError::Serialization(_)
        | DaemonError::Internal(_) => None,
    }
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

/// Renders the compact desktop refusal window HTML using Prometheon's `DESIGN.md` OKLCH tokens
/// and two-font typography.
#[must_use]
pub fn render_lock_refusal_html(notice: &LockRefusalMessage) -> String {
    let title = escape_html(&notice.title);
    let summary = escape_html(&notice.summary);
    let holder = escape_html(&notice.holder);
    let data_dir = escape_html(&notice.data_dir);
    let guidance = escape_html(&notice.guidance);

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'" />
<title>{title}</title>
<style>
:root {{
  color-scheme: light;
  --font-sans: "Geist", "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  --font-mono: "Geist Mono", "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  --background: oklch(0.985 0.003 268);
  --foreground: oklch(0.190 0.012 270);
  --muted: oklch(0.958 0.005 268);
  --muted-foreground: oklch(0.490 0.016 268);
  --border: oklch(0.250 0.020 270 / 0.10);
  --primary-solid: oklch(0.520 0.230 274);
  --primary-solid-foreground: oklch(0.985 0 0);
  --ring: oklch(0.520 0.230 274);
  --status-warning: oklch(0.660 0.165 68);
  --elevation-primary: 0 1px 2px oklch(0.520 0.230 274 / 0.30);
}}
@media (prefers-color-scheme: dark) {{
  :root {{
    color-scheme: dark;
    --background: oklch(0.160 0.014 274);
    --foreground: oklch(0.966 0.005 274);
    --muted: oklch(0.142 0.012 274);
    --muted-foreground: oklch(0.690 0.020 274);
    --border: oklch(1 0 0 / 0.075);
    --primary-solid: oklch(0.560 0.215 277);
    --primary-solid-foreground: oklch(0.990 0 0);
    --ring: oklch(0.730 0.150 278);
    --status-warning: oklch(0.830 0.150 80);
    --elevation-primary: inset 0 1px 0 oklch(1 0 0 / 0.18), 0 1px 2px oklch(0 0 0 / 0.4), 0 4px 14px oklch(0.560 0.215 277 / 0.28);
  }}
}}
* {{ box-sizing: border-box; }}
body {{ margin: 0; min-height: 100vh; padding: 20px 24px; display: flex; flex-direction: column; gap: 12px; background: var(--background); color: var(--foreground); font-family: var(--font-sans); font-size: 13px; line-height: 1.5; -webkit-font-smoothing: antialiased; }}
.header {{ display: flex; align-items: center; gap: 10px; }}
.dot {{ width: 8px; height: 8px; border-radius: 999px; background: var(--status-warning); flex-shrink: 0; }}
h1 {{ margin: 0; font-size: 15px; font-weight: 600; letter-spacing: -0.02em; }}
p {{ margin: 0; color: var(--muted-foreground); }}
dl {{ margin: 0; padding: 12px 14px; border-radius: 6px; background: var(--muted); border: 1px solid var(--border); display: grid; gap: 8px; }}
dt {{ font-size: 11px; color: var(--muted-foreground); }}
dd {{ margin: 2px 0 0; font-family: var(--font-mono); font-size: 12px; font-variant-numeric: tabular-nums; color: var(--foreground); overflow-wrap: anywhere; }}
.actions {{ margin-top: auto; padding-top: 4px; display: flex; justify-content: flex-end; }}
button {{ min-width: 76px; height: 32px; padding: 0 16px; border: 0; border-radius: 6px; background: var(--primary-solid); color: var(--primary-solid-foreground); font-family: var(--font-sans); font-size: 13px; font-weight: 500; box-shadow: var(--elevation-primary); cursor: pointer; transition: opacity 120ms ease; }}
button:hover {{ opacity: 0.92; }}
button:focus-visible {{ outline: 2px solid var(--ring); outline-offset: 2px; }}
@media (prefers-reduced-motion: reduce) {{ button {{ transition: none; }} }}
</style>
</head>
<body>
  <div class="header"><span class="dot" aria-hidden="true"></span><h1>{title}</h1></div>
  <p>{summary}</p>
  <dl>
    <div><dt>Running process</dt><dd>{holder}</dd></div>
    <div><dt>Data folder</dt><dd>{data_dir}</dd></div>
  </dl>
  <p>{guidance}</p>
  <form class="actions" action="{NOTICE_DISMISS_PATH}" method="get"><button type="submit" autofocus>OK</button></form>
  <script>window.addEventListener("keydown",function(e){{if(e.key==="Escape")window.location.assign("{NOTICE_DISMISS_PATH}");}});</script>
</body>
</html>"#
    )
}

fn is_notice_origin(url: &Url) -> bool {
    url.port().is_none()
        && ((url.scheme() == NOTICE_SCHEME && url.host_str() == Some("localhost"))
            || (matches!(url.scheme(), "http" | "https")
                && url.host_str() == Some(NOTICE_WINDOWS_HOST)))
}

fn is_notice_page_url(url: &Url) -> bool {
    is_notice_origin(url) && url.path() == NOTICE_PAGE_PATH
}

fn is_notice_dismiss_url(url: &Url) -> bool {
    is_notice_origin(url) && url.path() == NOTICE_DISMISS_PATH
}

fn notice_http_response(
    status: tauri::http::StatusCode,
    content_type: &str,
    body: Vec<u8>,
) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(status)
        .header(tauri::http::header::CONTENT_TYPE, content_type)
        .body(body)
        .unwrap_or_else(|_| {
            let mut fallback = tauri::http::Response::new(Vec::new());
            *fallback.status_mut() = tauri::http::StatusCode::INTERNAL_SERVER_ERROR;
            fallback
        })
}

fn serve_notice_protocol_request<R: Runtime>(
    app_handle: &AppHandle<R>,
    webview_label: &str,
    path: &str,
) -> tauri::http::Response<Vec<u8>> {
    let Some(html) = (webview_label == LOCK_REFUSAL_WINDOW_LABEL)
        .then(|| app_handle.try_state::<ManagedNoticeHtml>())
        .flatten()
    else {
        return notice_http_response(
            tauri::http::StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
        );
    };

    if path == NOTICE_PAGE_PATH {
        return notice_http_response(
            tauri::http::StatusCode::OK,
            "text/html; charset=utf-8",
            html.0.as_bytes().to_vec(),
        );
    }

    if path == NOTICE_DISMISS_PATH {
        app_handle.exit(1);
        return notice_http_response(
            tauri::http::StatusCode::NO_CONTENT,
            "text/plain; charset=utf-8",
            Vec::new(),
        );
    }

    notice_http_response(
        tauri::http::StatusCode::NOT_FOUND,
        "text/plain; charset=utf-8",
        Vec::new(),
    )
}

fn show_lock_refusal_window<R: Runtime>(
    app: &tauri::App<R>,
    notice: &LockRefusalMessage,
) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(ManagedNoticeHtml(render_lock_refusal_html(notice)));

    let notice_url = Url::parse(NOTICE_PAGE_URL)
        .map_err(|err| std::io::Error::other(format!("invalid notice URL: {err}")))?;
    let dismiss_handle = app.handle().clone();
    let window = WebviewWindowBuilder::new(
        app,
        LOCK_REFUSAL_WINDOW_LABEL,
        WebviewUrl::CustomProtocol(notice_url),
    )
    .title(&notice.title)
    .inner_size(LOCK_REFUSAL_WINDOW_WIDTH, LOCK_REFUSAL_WINDOW_HEIGHT)
    .resizable(false)
    .minimizable(false)
    .maximizable(false)
    .center()
    .focused(true)
    .on_navigation(move |url| {
        if is_notice_dismiss_url(url) {
            dismiss_handle.exit(1);
            return false;
        }
        is_notice_page_url(url)
    })
    .build()?;

    let close_handle = app.handle().clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed = event {
            close_handle.exit(1);
        }
    });

    Ok(())
}

/// Gracefully shuts down and removes the managed embedded daemon if still running.
fn shutdown_managed_daemon<R: Runtime>(app_handle: &AppHandle<R>) {
    let Some(state) = app_handle.try_state::<ManagedDaemon>() else {
        return;
    };

    let daemon = match state.0.lock() {
        Ok(mut guard) => guard.take(),
        Err(poisoned) => poisoned.into_inner().take(),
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

/// Boots the Prometheon Tauri v2 desktop wrapper, starting `flow-daemon` in-process on an
/// ephemeral loopback port and opening the `1440x900` main WebView window.
pub fn run() {
    init_tracing();

    let builder = tauri::Builder::default()
        .register_uri_scheme_protocol(NOTICE_SCHEME, |ctx, request| {
            serve_notice_protocol_request(
                ctx.app_handle(),
                ctx.webview_label(),
                request.uri().path(),
            )
        })
        .setup(|app| {
        let env_override = std::env::var_os(FLOW_DATA_DIR_ENV).map(PathBuf::from);
        let app_data_dir = app.path().app_data_dir().map_err(|err| err.to_string());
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
        let mut config = build_daemon_config(data_dir, static_dir, dev_url);
        if let Ok(extra) = std::env::var(FLOW_ALLOWED_ORIGINS_ENV) {
            config
                .allowed_origins
                .extend(extra.split(',').map(str::to_owned));
        }
        let daemon = match tauri::async_runtime::block_on(start_daemon(config)) {
            Ok(daemon) => daemon,
            Err(err) => {
                if let Some(notice) = lock_refusal_message(&err) {
                    tracing::warn!(
                        error = %err,
                        "second Prometheon desktop instance refused by data directory lock"
                    );
                    eprintln!("{err}");
                    show_lock_refusal_window(app, &notice)?;
                    return Ok(());
                }
                return Err(Box::new(err));
            }
        };
        let origin = daemon.origin();

        let initial_url = match resolve_initial_webview_url(&origin, has_static_dir) {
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
            .resizable(true)
            .initialization_script(&init_script)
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
        app.manage(ManagedDaemon(Mutex::new(Some(daemon))));
        Ok(())
    });

    let app = match builder.build(tauri::generate_context!()) {
        Ok(app) => app,
        Err(err) => {
            tracing::error!(error = %err, "failed to initialize Prometheon Tauri application");
            eprintln!("failed to initialize Prometheon Tauri application: {err}");
            std::process::exit(1);
        }
    };

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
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

    use flow_daemon::{DaemonError, DirLockError, LockOwner, TAURI_APP_ORIGINS};
    use tauri::{Url, WebviewUrl};

    use super::{
        DAEMON_ORIGIN_GLOBAL, DEFAULT_MAX_CONCURRENCY, NOTICE_DISMISS_PATH, build_daemon_config,
        build_origin_init_script, is_notice_dismiss_url, is_notice_page_url, lock_refusal_message,
        render_lock_refusal_html, resolve_data_dir, resolve_initial_webview_url,
        resolve_static_dir, static_dir_candidates,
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
        let expected_tauri: Vec<String> = TAURI_APP_ORIGINS.iter().map(|s| (*s).to_owned()).collect();

        let with_static =
            build_daemon_config(data_dir.clone(), static_dir.clone(), Some("http://127.0.0.1:5173/"));
        assert_eq!(with_static.host, "127.0.0.1");
        assert_eq!(with_static.port, 0);
        assert_eq!(with_static.max_concurrency, DEFAULT_MAX_CONCURRENCY);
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

        let external = resolve_initial_webview_url("http://127.0.0.1:41234", true)?;
        let WebviewUrl::External(url) = external else {
            return Err("expected WebviewUrl::External when static_dir is present".into());
        };
        assert_eq!(url.as_str(), "http://127.0.0.1:41234/");

        let app_url = resolve_initial_webview_url("http://127.0.0.1:41234", false)?;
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
        let config = build_daemon_config(sandbox.path().to_path_buf(), None, None);
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 0);
        let expected_tauri: Vec<String> = TAURI_APP_ORIGINS.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(config.allowed_origins, expected_tauri);

        let daemon = flow_daemon::start_daemon(config).await?;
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

        let external = resolve_initial_webview_url(&origin, true)?;
        let WebviewUrl::External(url) = external else {
            return Err("expected WebviewUrl::External for live daemon origin".into());
        };
        assert_eq!(url.as_str(), format!("{origin}/"));

        daemon.shutdown().await;
        Ok(())
    }

    #[test]
    fn lock_refusal_message_classifies_daemon_errors() {
        let dir = PathBuf::from("/tmp/prometheon-data");

        let refusal_cases = [
            (
                "live owner with timestamp",
                Some(LockOwner {
                    pid: 4242,
                    process: "flow-tauri".to_owned(),
                    since_unix_secs: 1_709_213_445,
                }),
                "flow-tauri (PID 4242), since 2024-02-29 13:30:45 UTC",
            ),
            (
                "live owner with zero timestamp",
                Some(LockOwner {
                    pid: 99,
                    process: "flow-daemon".to_owned(),
                    since_unix_secs: 0,
                }),
                "flow-daemon (PID 99), start time unavailable",
            ),
            (
                "live owner with blank process name",
                Some(LockOwner {
                    pid: 7,
                    process: "   ".to_owned(),
                    since_unix_secs: 1_709_164_800,
                }),
                "unknown process (PID 7), since 2024-02-29 00:00:00 UTC",
            ),
            (
                "missing owner metadata",
                None,
                "Another process (details unavailable)",
            ),
        ];

        for (label, holder, expected_holder) in refusal_cases {
            let err = DaemonError::Locked(DirLockError::AlreadyLocked {
                dir: dir.clone(),
                holder,
            });
            let notice = lock_refusal_message(&err);
            let Some(notice) = notice else {
                panic!("expected lock refusal notice for case '{label}'");
            };
            assert_eq!(notice.title, "Prometheon is already running", "{label}");
            assert!(
                notice
                    .summary
                    .contains("already running on this data folder"),
                "{label}"
            );
            assert_eq!(notice.holder, expected_holder, "{label}");
            assert_eq!(notice.data_dir, dir.display().to_string(), "{label}");
            assert!(notice.guidance.contains("FLOW_DATA_DIR"), "{label}");
        }

        let non_refusal_errors = [
            DaemonError::Locked(DirLockError::Io {
                path: dir.join(".writer.lock"),
                source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
            }),
            DaemonError::Io(std::io::Error::other("address in use")),
            DaemonError::Database("sqlite error".to_owned()),
        ];

        for err in &non_refusal_errors {
            assert_eq!(
                lock_refusal_message(err),
                None,
                "unexpected notice for {err}"
            );
        }
    }

    #[test]
    fn render_lock_refusal_html_escapes_fields_and_recognizes_dismiss_urls()
    -> Result<(), Box<dyn std::error::Error>> {
        let err = DaemonError::Locked(DirLockError::AlreadyLocked {
            dir: PathBuf::from(r#"/tmp/<prometheon>&"data""#),
            holder: Some(LockOwner {
                pid: 1234,
                process: "<script>alert('x')</script>".to_owned(),
                since_unix_secs: 1_709_164_800,
            }),
        });
        let notice =
            lock_refusal_message(&err).ok_or("expected LockRefusalMessage for AlreadyLocked")?;
        let html = render_lock_refusal_html(&notice);

        assert!(html.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;"));
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("/tmp/&lt;prometheon&gt;&amp;&quot;data&quot;"));
        assert!(html.contains(&format!(r#"action="{NOTICE_DISMISS_PATH}""#)));
        assert!(html.contains(">OK</button>"));

        let page_unix = Url::parse("prometheon-notice://localhost/lock-refusal")?;
        let page_win = Url::parse("http://prometheon-notice.localhost/lock-refusal")?;
        let dismiss_unix = Url::parse("prometheon-notice://localhost/dismiss?")?;
        let dismiss_win = Url::parse("http://prometheon-notice.localhost/dismiss")?;
        let dismiss_with_port = Url::parse("http://prometheon-notice.localhost:8080/dismiss")?;
        let foreign = Url::parse("https://example.com/dismiss")?;

        assert!(is_notice_page_url(&page_unix));
        assert!(is_notice_page_url(&page_win));
        assert!(!is_notice_page_url(&foreign));
        assert!(is_notice_dismiss_url(&dismiss_unix));
        assert!(is_notice_dismiss_url(&dismiss_win));
        assert!(!is_notice_dismiss_url(&dismiss_with_port));
        assert!(!is_notice_dismiss_url(&foreign));

        Ok(())
    }
}

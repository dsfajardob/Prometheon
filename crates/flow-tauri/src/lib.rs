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

use flow_daemon::{DaemonConfig, RunningDaemon, TAURI_APP_ORIGINS, start_daemon};
use tauri::{AppHandle, Manager, RunEvent, Runtime, Url, WebviewUrl, WebviewWindowBuilder};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// Default desktop window width matching the Prometheon 1440x900 UI baseline.
pub const DEFAULT_WINDOW_WIDTH: f64 = 1440.0;

/// Default desktop window height matching the Prometheon 1440x900 UI baseline.
pub const DEFAULT_WINDOW_HEIGHT: f64 = 900.0;

/// Default maximum concurrent harness executions for the embedded daemon.
pub const DEFAULT_MAX_CONCURRENCY: usize = 4;

/// Primary desktop window label matching `capabilities/default.json`.
pub const MAIN_WINDOW_LABEL: &str = "main";

/// Window global property read by `packages/canvas/src/origin.ts`.
pub const DAEMON_ORIGIN_GLOBAL: &str = "__PROMETHEON_DAEMON_ORIGIN__";

/// Environment variable overriding the isolated daemon data directory.
pub const FLOW_DATA_DIR_ENV: &str = "FLOW_DATA_DIR";

/// Environment variable providing comma-separated extra allowed browser origins.
pub const FLOW_ALLOWED_ORIGINS_ENV: &str = "FLOW_ALLOWED_ORIGINS";

/// Managed state holding the embedded daemon handle until application exit.
struct ManagedDaemon(Mutex<Option<RunningDaemon>>);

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

    let builder = tauri::Builder::default().setup(|app| {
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
        let daemon = tauri::async_runtime::block_on(start_daemon(config))
            .map_err(|err| Box::new(err) as Box<dyn std::error::Error>)?;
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

    use flow_daemon::TAURI_APP_ORIGINS;
    use tauri::WebviewUrl;

    use super::{
        DAEMON_ORIGIN_GLOBAL, DEFAULT_MAX_CONCURRENCY, build_daemon_config,
        build_origin_init_script, resolve_data_dir, resolve_initial_webview_url,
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
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
// Only the session cases need a Unix shell for their fake CLI.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

//! The daemon over `FakePlatformServices` (PLATFORM-04): the platform routes inside the local
//! boundary, the keep-awake guard a running session holds, notifications through the platform,
//! the launcher's data folder and printed address, and a stored session that reads the same
//! after a restart. No keep-awake, notification or opener command of the OS is started.

mod support;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AppSettings, AttentionKind, CapabilityAvailability, CliProviderDetector,
    FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState, NotificationKind,
    NotificationPreferences, OpenRequest, PlatformCapability, Session,
};
use flow_daemon::{
    DaemonConfig, HostPreviewOpener, PreviewOpener, RunningDaemon,
    agent_configs::persist_global_agent_profile_file_first,
    cli,
    platform_routes::{Notified, PlatformHub},
    start_daemon_with_detector_and_platform,
};
use flow_engine::TurnRoundFlowEngine;
use flow_harnesses::{FakePlatformServices, HostCliProviderDetector, is_process_alive};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn send(
    d: &RunningDaemon,
    (method, uri): (Method, &str),
    body: Value,
    origin: &str,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, origin)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn call(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    Ok(send(d, (method, uri), body, &d.origin()).await?.1)
}

async fn boot(
    data: &Path,
    detector: Arc<dyn CliProviderDetector>,
    fake: &FakePlatformServices,
) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let platform = Arc::new(fake.clone());
    Ok(
        start_daemon_with_detector_and_platform(support::accepted(config), detector, platform)
            .await?,
    )
}

fn no_clis() -> Arc<dyn CliProviderDetector> {
    Arc::new(HostCliProviderDetector::with_options(
        Some(Vec::new()),
        Duration::from_secs(1),
    ))
}

#[tokio::test]
async fn platform_routes_keep_the_settings_and_open_only_local_places() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let settings_file = data.path().join("settings.json");
    std::fs::write(&settings_file, r#"{"future_key":{"kept":1}}"#)?;
    let fake = FakePlatformServices::new();
    let d = boot(data.path(), no_clis(), &fake).await?;

    let caps = call(&d, Method::GET, "/api/platform/capabilities", Value::Null).await?;
    assert_eq!(caps["capabilities"].as_array().map(Vec::len), Some(6));
    let prefs = call(&d, Method::GET, "/api/platform/preferences", Value::Null).await?;
    let want =
        json!({"while_running": false, "held": false, "availability": {"status": "supported"}});
    assert_eq!(prefs, want);
    let on = json!({"while_running": true});
    let foreign = send(
        &d,
        (Method::PATCH, "/api/platform/preferences"),
        on.clone(),
        "http://evil.example",
    );
    assert_eq!(foreign.await?.0, StatusCode::FORBIDDEN);
    let prefs = call(&d, Method::PATCH, "/api/platform/preferences", on).await?;
    assert_eq!(
        (prefs["while_running"].clone(), prefs["held"].clone()),
        (json!(true), json!(false))
    );
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(&settings_file)?)?;
    assert_eq!(stored["future_key"], json!({"kept": 1}));
    assert_eq!(stored["keep_awake_while_running"], json!(true));

    let project = json!({"name": "P", "description": "", "root_path": ws.path()});
    call(&d, Method::POST, "/api/projects", project).await?;
    let sub = ws.path().join("sub");
    std::fs::create_dir(&sub)?;
    // A program or a bundle inside a project is never started (fix 1).
    std::fs::write(ws.path().join("run.command"), "#!/bin/sh\n")?;
    std::fs::create_dir(ws.path().join("Evil.app"))?;
    // A network share is refused before the disk is looked at (F9): on Unix `//x` reads as `/x`.
    let share = format!("/{}", sub.display());
    let path = |p: &Path| json!({"target": "path", "path": p});
    let url = |u: &str| json!({"target": "url", "url": u});
    for (body, status) in [
        (path(data.path()), StatusCode::OK),
        (path(&sub), StatusCode::OK),
        (path(&sub.join("..").join("sub")), StatusCode::OK),
        (path(Path::new("/")), StatusCode::FORBIDDEN),
        (path(&ws.path().join("missing")), StatusCode::FORBIDDEN),
        (path(&ws.path().join("run.command")), StatusCode::FORBIDDEN),
        (path(&ws.path().join("Evil.app")), StatusCode::FORBIDDEN),
        (path(Path::new(&share)), StatusCode::FORBIDDEN),
        (path(Path::new(r"\\host\share\sub")), StatusCode::FORBIDDEN),
        (url("http://127.0.0.1:8421/sessions"), StatusCode::OK),
        (url("http://[::1]:9/"), StatusCode::OK),
        (url("https://example.com/"), StatusCode::FORBIDDEN),
        (url("http://localhost.evil.example/"), StatusCode::FORBIDDEN),
        (url("http://127.0.0.1@evil.example/"), StatusCode::FORBIDDEN),
        (url("file:///etc/passwd"), StatusCode::FORBIDDEN),
        // Read by `http::Uri` (fix 3): a port is needed, and nothing an opener could split.
        (url("http://[::1]evil.example/"), StatusCode::FORBIDDEN),
        (url("http://localhost:80:80/"), StatusCode::FORBIDDEN),
        (url("http://localhost/"), StatusCode::FORBIDDEN),
        (url("http://127.0.0.1:8421/a\"b,c"), StatusCode::FORBIDDEN),
        (url("http://127.0.0.1:8421/a\nb"), StatusCode::FORBIDDEN),
        (url("HTTP://127.0.0.1:8421/"), StatusCode::FORBIDDEN),
    ] {
        let (got, answer) = send(
            &d,
            (Method::POST, "/api/platform/open"),
            body.clone(),
            &d.origin(),
        )
        .await?;
        assert_eq!(got, status, "{body} -> {answer}");
        if status == StatusCode::OK {
            assert_eq!(answer, json!({"outcome": "opened"}), "{body}");
        }
    }
    // Every folder is opened by its canonical path (fix 2).
    let opened = fake.calls().opened;
    assert_eq!(opened.len(), 5);
    let canonical = OpenRequest::Path {
        path: std::fs::canonicalize(&sub)?,
    };
    assert_eq!(opened.get(2), Some(&canonical));
    assert_eq!(opened.get(1), Some(&canonical));
    d.shutdown().await;

    // A preview opens through the platform too (F1).
    let preview = FakePlatformServices::new();
    let opener = HostPreviewOpener::new(Arc::new(preview.clone()));
    opener.open_url("http://127.0.0.1:5173/")?;
    assert!(opener.open_url("http://127.0.0.1:5173/ x").is_err());
    let want = OpenRequest::Url {
        url: "http://127.0.0.1:5173/".into(),
    };
    assert_eq!(preview.calls().opened, [want]);

    // The launcher opens the browser through the platform, unless told not to.
    let origin = "http://127.0.0.1:8421";
    let opener = FakePlatformServices::new();
    assert!(!cli::open_browser(&opener, origin, true));
    let env_off = std::env::var_os(cli::NO_OPEN_ENV).is_some();
    assert_eq!(cli::open_browser(&opener, origin, false), !env_off);
    let manual = CapabilityAvailability::Unsupported {
        manual_guidance: "open it yourself".into(),
    };
    let none = FakePlatformServices::new().with_availability(PlatformCapability::OpenUrl, manual);
    assert!(!cli::open_browser(&none, origin, false));
    assert!(none.calls().opened.is_empty());
    Ok(())
}

/// Notifications follow the user's preferences, go to the desktop when it is supported and to
/// the browser (a fresh "Needs you" read for every tab) when not.
#[test]
fn notifications_follow_the_preferences_and_fall_back_to_the_browser() {
    let prefs = |enabled, kinds: Option<Vec<NotificationKind>>| AppSettings {
        notifications: Some(NotificationPreferences {
            enabled: Some(enabled),
            kinds,
            sound: None,
        }),
        ..AppSettings::default()
    };
    let browser_only = CapabilityAvailability::Fallback {
        note: "browser only".into(),
    };
    for (settings, availability, want, shown) in [
        (
            prefs(true, None),
            CapabilityAvailability::Supported,
            Notified::Desktop,
            1,
        ),
        (
            prefs(false, None),
            CapabilityAvailability::Supported,
            Notified::Off,
            0,
        ),
        (
            prefs(true, Some(vec![NotificationKind::SessionEnded])),
            CapabilityAvailability::Supported,
            Notified::Off,
            0,
        ),
        (prefs(true, None), browser_only, Notified::BrowserOnly, 0),
    ] {
        let fake = FakePlatformServices::new()
            .with_availability(PlatformCapability::Notifications, availability);
        let attention = Arc::default();
        let hub = PlatformHub::new(Arc::new(fake.clone()), Arc::clone(&attention));
        hub.apply_settings(&settings);
        assert_eq!(
            hub.notify_attention(AttentionKind::HumanReviewGate, "Review the plan"),
            want
        );
        assert_eq!(fake.calls().notifications.len(), shown, "{want:?}");
        assert_eq!(
            attention.pokes(),
            u64::from(want == Notified::BrowserOnly),
            "{want:?}"
        );
    }

    // Ruling 2: a kept "session ended" is shown natively, and nothing is while a tab watches.
    let fake = FakePlatformServices::new();
    let attention: Arc<flow_daemon::attention_watch::AttentionWatch> = Arc::default();
    let hub = PlatformHub::new(Arc::new(fake.clone()), Arc::clone(&attention));
    hub.apply_settings(&prefs(true, Some(vec![NotificationKind::SessionEnded])));
    assert_eq!(
        hub.notify(NotificationKind::SessionEnded, "'a' ended"),
        Notified::Desktop
    );
    let tab = attention.subscribe();
    assert_eq!(
        hub.notify(NotificationKind::SessionEnded, "'b' ended"),
        Notified::InTab
    );
    drop(tab);
    let shown = ("A session ended".to_owned(), "'a' ended".to_owned());
    assert_eq!(fake.calls().notifications, [shown]);
}

/// Ruling 1: the folder browser starts at the home folder the platform knows.
#[tokio::test]
async fn the_folder_browser_starts_at_the_platform_home() -> TestResult {
    let (data, home) = (TempDir::new()?, TempDir::new()?);
    let fake = FakePlatformServices::new().with_home_dir(home.path().to_path_buf());
    let d = boot(data.path(), no_clis(), &fake).await?;
    let listed = call(&d, Method::GET, "/api/fs/browse", Value::Null).await?;
    let want = std::fs::canonicalize(home.path())?;
    assert_eq!(listed["current_path"], json!(want), "{listed}");
    let first = listed["shortcuts"].get(0).cloned().unwrap_or_default();
    assert_eq!(first, json!({"label": "Home", "path": want}));
    d.shutdown().await;
    Ok(())
}

/// F7: the fake hub, which notifies nobody, is built only for tests.
#[test]
fn the_fake_hub_is_for_tests_only() -> TestResult {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let routes = std::fs::read_to_string(src.join("platform_routes.rs"))?;
    let gated = "#[cfg(any(test, feature = \"test-support\"))]\nimpl Default for PlatformHub";
    assert!(routes.contains(gated));
    let mut drivers_sources = Vec::new();
    let drivers_dir = src.join("session_driver");
    if drivers_dir.is_dir() {
        for entry in std::fs::read_dir(&drivers_dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                drivers_sources.push(std::fs::read_to_string(path)?);
            }
        }
    } else {
        drivers_sources.push(std::fs::read_to_string(src.join("session_driver.rs"))?);
    }
    let gated = "#[cfg(any(test, feature = \"test-support\"))]\nimpl Default for SessionDrivers";
    assert!(
        drivers_sources.iter().any(|body| body.contains(gated)),
        "SessionDrivers Default impl must be gated behind test/test-support"
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_running_session_keeps_the_computer_awake_until_paused_and_reads_the_same_after_a_restart()
-> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli_path = bin.path().join("hermes");
    let (pids, fast) = (bin.path().join("pids"), bin.path().join("fast"));
    let script = format!(
        "#!/bin/sh\n[ -f '{}' ] && echo done && exit 0\nsleep 60 & echo $! >> '{}'; wait\necho done\n",
        fast.display(),
        pids.display()
    );
    std::fs::write(&cli_path, script)?;
    std::fs::set_permissions(&cli_path, std::fs::Permissions::from_mode(0o755))?;
    // Read at start: the guard is wanted and only "session ended" notifications are on.
    let settings = json!({"keep_awake_while_running": true,
        "notifications": {"enabled": true, "kinds": ["session_ended"]}});
    std::fs::write(data.path().join("settings.json"), settings.to_string())?;
    let fake = FakePlatformServices::new();
    let d = boot(data.path(), Arc::new(FakeHermes(cli_path)), &fake).await?;
    let project = slow_flow(&d, data.path(), ws.path()).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_awake", "title": "a", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let session: Session =
        serde_json::from_value(call(&d, Method::POST, "/api/sessions", req).await?)?;
    let sid = session.id;

    until("the CLI runs and the computer is kept awake", || {
        std::fs::read_to_string(&pids).is_ok_and(|p| !p.is_empty()) && fake.calls().awake_held == 1
    })
    .await?;
    for (on, held, acquired) in [(false, 0, 1), (true, 1, 2)] {
        let body = json!({"while_running": on});
        let prefs = call(&d, Method::PATCH, "/api/platform/preferences", body).await?;
        assert_eq!(prefs["held"], json!(held == 1));
        assert_eq!(
            (fake.calls().awake_held, fake.calls().awake_acquired),
            (held, acquired)
        );
    }

    let uri = format!("/api/sessions/{sid}");
    let store = d.state().workspaces.open(ws.path()).await?;
    let runs = Arc::clone(&d.state().run_manager);
    // Fix 4: a plain pause lets the run finish first, and the computer stays awake for it
    // meanwhile, whatever wakes the driver.
    call(&d, Method::POST, &format!("{uri}/pause"), json!({})).await?;
    let status = call(&d, Method::GET, &uri, Value::Null).await?["status"].clone();
    assert_eq!(status, "Pausing");
    let drivers = &d.state().session_drivers;
    drivers
        .rebuild(Arc::clone(&store), Arc::clone(&runs), sid.clone())
        .await;
    assert_eq!(
        (fake.calls().awake_held, fake.calls().awake_acquired),
        (1, 2)
    );
    // Stop now cuts its run.
    call(&d, Method::POST, &format!("{uri}/stop-now"), json!({})).await?;
    let child: Vec<u32> = std::fs::read_to_string(&pids)?
        .lines()
        .filter_map(|p| p.parse().ok())
        .collect();
    for _ in 0..200 {
        let status = call(&d, Method::GET, &uri, Value::Null).await?["status"].clone();
        if status == "Paused" && !child.iter().any(|pid| is_process_alive(*pid)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    until("the pause lets the computer sleep", || {
        fake.calls().awake_held == 0
    })
    .await?;
    assert_eq!(
        call(&d, Method::GET, &uri, Value::Null).await?["status"],
        "Paused"
    );

    assert!(fake.calls().notifications.is_empty());

    // A session that ends is told natively (no tab watches), and no later pass over it takes a
    // guard (fix 4, ruling 2).
    std::fs::write(&fast, "")?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_awake", "title": "b", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let ended: Session =
        serde_json::from_value(call(&d, Method::POST, "/api/sessions", req).await?)?;
    let shown = ("A session ended".to_owned(), "'b' ended".to_owned());
    until("the ended session is told", || {
        fake.calls().notifications == [shown.clone()]
    })
    .await?;
    let ended_uri = format!("/api/sessions/{}", ended.id);
    let status = call(&d, Method::GET, &ended_uri, Value::Null).await?["status"].clone();
    assert_eq!(status, "Completed");
    until("the ended session holds nothing", || {
        fake.calls().awake_held == 0
    })
    .await?;
    let acquired = fake.calls().awake_acquired;
    for _ in 0..3 {
        let (store, runs) = (Arc::clone(&store), Arc::clone(&runs));
        drivers.ensure(store, runs, ended.id.clone()).await;
    }
    assert_eq!(fake.calls().awake_acquired, acquired);
    assert_eq!(fake.calls().notifications.len(), 1);

    // The stored session, its rounds and the project read the same after a restart.
    let reads = [
        uri.clone(),
        format!("{uri}/rounds"),
        "/api/projects".to_owned(),
    ];
    let mut before = Vec::new();
    for read in &reads {
        before.push(call(&d, Method::GET, read, Value::Null).await?);
    }
    d.shutdown().await;
    let d = boot(data.path(), no_clis(), &fake).await?;
    for (read, was) in reads.iter().zip(before) {
        assert_eq!(
            call(&d, Method::GET, read, Value::Null).await?,
            was,
            "{read}"
        );
    }
    assert_eq!(fake.calls().awake_held, 0);
    d.shutdown().await;
    Ok(())
}

#[cfg(unix)]
async fn until(what: &str, done: impl Fn() -> bool) -> TestResult {
    for _ in 0..300 {
        if done() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!("timed out: {what}").into())
}

#[cfg(unix)]
/// Saves the agent `agt_awake` of Hermes, the one-step flow `flw_awake` running it and a
/// project over `ws`, and returns the project.
async fn slow_flow(d: &RunningDaemon, data: &Path, ws: &Path) -> TestResult<Value> {
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_awake", "project_id": null, "name": "agt_awake", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 120, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_awake", "name": "awake", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "n_one", "label": "n_one", "agent_id": "agt_awake", "turn_id": "one", "parent_loop_id": null, "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e_one", "from_node": "start", "from_port": "out", "to_node": "n_one", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    call(d, Method::POST, "/api/flows", graph).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws});
    call(d, Method::POST, "/api/projects", project).await
}

/// `where` resolves the data folder through the platform rule (`FLOW_DATA_DIR`, else the OS
/// data home), and `start --no-open` prints the address it serves on.
#[test]
fn the_launcher_resolves_the_data_folder_and_prints_its_address() -> TestResult {
    let tmp = TempDir::new()?;
    let (home, empty) = (tmp.path().join("home"), tmp.path().join("bin"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&empty)?;
    let launcher = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_flow-daemon"));
        cmd.env_clear()
            .env("PATH", &empty)
            .env("HOME", &home)
            .env("APPDATA", &home)
            .env("TMPDIR", tmp.path());
        // Windows needs it to open a socket; absent elsewhere.
        if let Some(root) = std::env::var_os("SYSTEMROOT") {
            cmd.env("SYSTEMROOT", root);
        }
        cmd.env("RUST_LOG", "off").args(args).stdin(Stdio::null());
        cmd
    };
    let os_home = flow_harnesses::platform::paths::data_home_for(std::env::consts::OS, |name| {
        matches!(name, "HOME" | "APPDATA").then(|| home.clone().into_os_string())
    });
    let chosen = tmp.path().join("chosen");
    for (env, want) in [(None, os_home), (Some(&chosen), Some(chosen.clone()))] {
        let mut cmd = launcher(&["where"]);
        if let Some(dir) = env {
            cmd.env("FLOW_DATA_DIR", dir);
        }
        let printed = String::from_utf8(cmd.output()?.stdout)?;
        let want = want.ok_or("no OS data home")?;
        assert!(
            printed.contains(&format!("data_dir: {}", want.display())),
            "{printed}"
        );
    }

    let data = tmp.path().join("data");
    let data_arg = data.to_string_lossy().into_owned();
    let args = ["start", "--no-open", "--port", "0", "--data-dir", &data_arg];
    let mut child = launcher(&args).stdout(Stdio::piped()).spawn()?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let first = BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
            .find(|l| l.contains("running at"));
        let _ = tx.send(first);
    });
    let line = rx.recv_timeout(Duration::from_secs(90));
    let _ = child.kill();
    let _ = child.wait();
    let line = line?.ok_or("no address printed")?;
    assert!(
        line.starts_with("Prometheon is running at http://127.0.0.1:"),
        "{line}"
    );
    Ok(())
}

/// The folder probes and the folder browser leave every OS difference to the platform layer.
#[test]
fn folder_probes_hold_no_unix_only_code() -> TestResult {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in ["folder_probe.rs", "fs_browse.rs"] {
        let text = std::fs::read_to_string(src.join(file))?;
        let code = text
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or_default();
        assert!(
            !code.contains("#[cfg(unix)]") && !code.contains("#[cfg(not(unix))]"),
            "{file}"
        );
    }
    Ok(())
}

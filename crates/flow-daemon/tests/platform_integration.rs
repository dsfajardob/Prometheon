#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The daemon over `FakePlatformServices` (PLATFORM-04): the platform routes inside the local
//! boundary, the keep-awake guard a running session holds, notifications through the platform,
//! the launcher's data folder and printed address, and a stored session that reads the same
//! after a restart. No keep-awake, notification or opener command of the OS is started.

mod support;

use std::{
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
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
    NotificationPreferences, PlatformCapability, Session,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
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
    std::fs::create_dir(ws.path().join("sub"))?;
    let path = |p: &Path| json!({"target": "path", "path": p});
    let url = |u: &str| json!({"target": "url", "url": u});
    for (body, status) in [
        (path(data.path()), StatusCode::OK),
        (path(&ws.path().join("sub")), StatusCode::OK),
        (path(Path::new("/")), StatusCode::FORBIDDEN),
        (path(&ws.path().join("missing")), StatusCode::FORBIDDEN),
        (url("http://127.0.0.1:8421/sessions"), StatusCode::OK),
        (url("http://[::1]:9/"), StatusCode::OK),
        (url("https://example.com/"), StatusCode::FORBIDDEN),
        (url("http://localhost.evil.example/"), StatusCode::FORBIDDEN),
        (url("http://127.0.0.1@evil.example/"), StatusCode::FORBIDDEN),
        (url("file:///etc/passwd"), StatusCode::FORBIDDEN),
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
    assert_eq!(fake.calls().opened.len(), 4);
    d.shutdown().await;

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
}

#[tokio::test]
async fn a_running_session_keeps_the_computer_awake_until_paused_and_reads_the_same_after_a_restart()
-> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli_path = bin.path().join("hermes");
    let pids = bin.path().join("pids");
    let script = format!(
        "#!/bin/sh\nsleep 60 & echo $! >> '{}'; wait\necho done\n",
        pids.display()
    );
    std::fs::write(&cli_path, script)?;
    std::fs::set_permissions(&cli_path, std::fs::Permissions::from_mode(0o755))?;
    // Read at start: the guard is wanted and notifications are on.
    let settings = json!({"keep_awake_while_running": true, "notifications": {"enabled": true}});
    std::fs::write(data.path().join("settings.json"), settings.to_string())?;
    let browser_only = CapabilityAvailability::Fallback {
        note: "browser only".into(),
    };
    let fake = FakePlatformServices::new()
        .with_availability(PlatformCapability::Notifications, browser_only);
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
    // Stop now pauses the session and cuts its run (a plain pause lets the run finish first,
    // and the computer stays awake for it meanwhile).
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

    // A notification asked of the session's driver shows in the browser only here.
    let store = d.state().workspaces.open(ws.path()).await?;
    let pokes = d.state().attention.pokes();
    let runs = Arc::clone(&d.state().run_manager);
    let text = "Review the plan".to_owned();
    d.state()
        .session_drivers
        .notify(
            (store, runs),
            sid.clone(),
            AttentionKind::HumanReviewGate,
            text,
        )
        .await
        .map_err(|err| err.0.detail)?;
    assert!(fake.calls().notifications.is_empty());
    assert!(d.state().attention.pokes() > pokes);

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

async fn until(what: &str, done: impl Fn() -> bool) -> TestResult {
    for _ in 0..300 {
        if done() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!("timed out: {what}").into())
}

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
            .env("TMPDIR", tmp.path());
        cmd.env("RUST_LOG", "off").args(args).stdin(Stdio::null());
        cmd
    };
    let os_home = flow_harnesses::platform::paths::data_home_for(std::env::consts::OS, |name| {
        (name == "HOME").then(|| home.clone().into_os_string())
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

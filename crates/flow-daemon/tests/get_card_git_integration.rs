#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! GETGIT-01: no GET starts a process, even for a session whose cards have branches. Each
//! card's Git state (its branch still there, its commits not yet in the session's branches) is
//! stored by whoever changes it: the session driver after it carries out a command, and the
//! daemon's start. The test runs itself again as a child whose `PATH` holds only a logging
//! `git` shim (forwarding to the real git, with a sandboxed config) and the fake CLI.

mod support;

#[cfg(unix)]
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};

#[cfg(unix)]
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
#[cfg(unix)]
use flow_contracts::{CliProviderDetector, HarnessDetection, SessionId};
#[cfg(unix)]
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
#[cfg(unix)]
use serde_json::{Value, json};
#[cfg(unix)]
use tempfile::TempDir;
#[cfg(unix)]
use tower::ServiceExt;

#[cfg(unix)]
type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[cfg(unix)]
const CHILD: &str = "PROMETHEON_GETGIT_CHILD";
#[cfg(unix)]
const SHIM_LOG: &str = "PROMETHEON_GETGIT_LOG";
#[cfg(unix)]
const CLI: &str = "PROMETHEON_GETGIT_CLI";

/// Detects Hermes at the given script, a fake CLI.
#[cfg(unix)]
struct FakeHermes(PathBuf);

#[cfg(unix)]
#[async_trait::async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: flow_contracts::HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: flow_contracts::LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

/// git (through the shim on `PATH`) with the sandbox global config, never the developer's.
#[cfg(unix)]
fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", config.parent().ok_or("no sandbox home")?)
        .stdin(Stdio::null())
        .output()?;
    assert!(out.status.success(), "git {args:?}: {out:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

#[cfg(unix)]
async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin());
    let req = if body.is_null() {
        req.body(Body::empty())?
    } else {
        req.header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body)?))?
    };
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[cfg(unix)]
async fn boot(root: &Path, cli: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(cli.to_path_buf()));
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
}

/// A daemon whose flow plans K-1 and K-2 and gives each a per-card step that commits one
/// file, and the project over the repository `ws`.
#[cfg(unix)]
async fn cards_daemon(root: &Path, ws: &Path, cli: &Path) -> TestResult<(RunningDaemon, Value)> {
    use flow_contracts::FlowEngineBackend as _;
    let d = boot(root, cli).await?;
    let mut ids = Vec::new();
    for name in ["plan", "build"] {
        let agent = json!({"project_id": null, "name": name, "role": "Writer", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default",
                "system_prompt": "", "main_prompt": "Work.",
                "tools": {"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 30}});
        let (status, agent) = send(&d, Method::POST, "/api/agents", agent).await?;
        assert_eq!(status, StatusCode::CREATED, "{agent}");
        ids.push(agent["id"].clone());
    }
    let link = |from: &str, port: &str, to: &str| json!({"id": to, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let flow: flow_contracts::FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_cards", "name": "cards", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"},
            {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "plan", "label": "plan", "agent_id": ids[0], "turn_id": "plan", "position": {"x": 1, "y": 0}},
            {"node_id": "build", "label": "build", "agent_id": ids[1], "turn_id": "build", "position": {"x": 2, "y": 0}}],
        "connections": [link("start", "out", "plan"), link("plan", "text", "build")],
    }))?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&flow)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", project).await?;
    Ok((d, project))
}

/// The card `code` of the session `s`: (its branch, its commits not in the session).
#[cfg(unix)]
fn card_git(s: &Value, code: &str) -> (Option<String>, Option<u64>) {
    let card = (s["cards"].as_array().into_iter().flatten()).find(|c| c["code"] == code);
    card.map_or((None, None), |c| {
        (
            c["branch_name"].as_str().map(str::to_owned),
            c["commits_count"].as_u64(),
        )
    })
}

/// Every session and delivery GET of `sid` (and the project's folder reads) answers without
/// starting a process: the shim logs nothing while they run. Returns the session as read.
#[cfg(unix)]
async fn gets_start_nothing(
    d: &RunningDaemon,
    project: &Value,
    sid: &SessionId,
    log: &Path,
) -> TestResult<Value> {
    // What the app does on its own first ends: the session's driver, and the git a run's
    // cleanup starts in the background (the shim log stays as it is for a while).
    let mut quiet = 0;
    for _ in 0..200 {
        let before = std::fs::metadata(log).map(|m| m.len()).unwrap_or(0);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let after = std::fs::metadata(log).map(|m| m.len()).unwrap_or(0);
        let idle = !d.state().session_drivers.driving(sid) && before == after;
        quiet = if idle { quiet + 1 } else { 0 };
        if quiet >= 6 {
            break;
        }
    }
    assert!(quiet >= 6, "the app kept starting git on its own");
    let _ = std::fs::remove_file(log);
    let (pid, folder) = (
        project["id"].as_str().ok_or("no project")?,
        project["linked_folders"][0]["id"]
            .as_str()
            .ok_or("no folder")?,
    );
    let s = format!("/api/sessions/{sid}");
    let (_, session) = send(d, Method::GET, &s, Value::Null).await?;
    let turn = session["turns"][0]["id"].as_str().ok_or("no turn")?;
    for uri in [
        "/api/sessions".to_owned(),
        "/api/attention".to_owned(),
        s.clone(),
        format!("{s}/turns/{turn}"),
        format!("{s}/breakpoints/held"),
        format!("{s}/deliveries"),
        format!("{s}/delivery-status"),
        format!("{s}/documents"),
        format!("/api/projects/{pid}"),
        format!("/api/projects/{pid}/folders"),
        format!("/api/projects/{pid}/folders/{folder}/branches"),
        format!("/api/folders/{folder}/branches"),
        format!("/api/folders/{folder}/preflight"),
    ] {
        let (status, body) = send(d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    }
    let logged = std::fs::read_to_string(log).unwrap_or_default();
    assert!(logged.is_empty(), "a GET started git:\n{logged}");
    let (_, session) = send(d, Method::GET, &s, Value::Null).await?;
    Ok(session)
}

#[cfg(unix)]
#[tokio::test]
async fn session_and_delivery_gets_start_no_process_and_read_stored_card_git() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os(CHILD).is_none() {
        let real_git = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|dir| dir.join("git"))
            .find(|p| p.is_file())
            .ok_or("no git on PATH")?;
        let tmp = TempDir::new()?;
        let (shim_dir, cli_dir) = (tmp.path().join("shim"), tmp.path().join("cli"));
        std::fs::create_dir_all(&shim_dir)?;
        std::fs::create_dir_all(&cli_dir)?;
        let log = tmp.path().join("git.log");
        let shim = shim_dir.join("git");
        let body = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
            log.display(),
            real_git.display()
        );
        std::fs::write(&shim, body)?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        let cards = r#"[{"code":"K-1","title":"One","brief":"First"},{"code":"K-2","title":"Two","brief":"Second"}]"#;
        let cli = cli_dir.join("hermes");
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *\"Card K-1:\"*) echo one > one.txt ;; *\"Card K-2:\"*) echo two > two.txt ;; *) printf '%s\\n' '{cards}' ;; esac\n"
        );
        std::fs::write(&cli, script)?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "session_and_delivery_gets_start_no_process_and_read_stored_card_git",
                "--nocapture",
            ])
            .env("PATH", std::env::join_paths([&shim_dir, &cli_dir])?)
            .env(CHILD, "1")
            .env(SHIM_LOG, &log)
            .env(CLI, &cli)
            .stdin(Stdio::null())
            .output()?;
        let said = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "child failed:\n{said}");
        assert!(said.contains("1 passed"), "the child ran no test:\n{said}");
        return Ok(());
    }

    let log = PathBuf::from(std::env::var_os(SHIM_LOG).ok_or("no log")?);
    let cli = PathBuf::from(std::env::var_os(CLI).ok_or("no cli")?);
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-m", "init"])?;

    let (d, project) = cards_daemon(&root, &ws, &cli).await?;
    let folder = &project["linked_folders"][0]["id"];
    let req = json!({"project_id": project["id"], "flow_id": "flw_cards", "title": "s", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "delivery_policy": "Manual",
        "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    let (status, created) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let sid = SessionId::new(created["id"].as_str().ok_or("no id")?);
    let uri = format!("/api/sessions/{sid}");
    let mut done = Value::Null;
    for _ in 0..300 {
        (_, done) = send(&d, Method::GET, &uri, Value::Null).await?;
        if done["status"] == "Completed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(done["status"], "Completed", "{done}");
    let branch = |code: &str| flow_contracts::card_branch_name(&sid, code).ok_or("no name");
    let (k1, k2) = (branch("K-1")?, branch("K-2")?);
    // Stored by the driver as the cards were merged: both branches there, nothing left out.
    assert_eq!(card_git(&done, "K-1"), (Some(k1.clone()), Some(0)));
    assert_eq!(card_git(&done, "K-2"), (Some(k2.clone()), Some(0)));

    // One commit on K-2's branch that the session does not hold, made outside the app: a GET
    // keeps answering what is stored, and the session's next write (a delivery) stores it.
    let head = git(&ws, &["rev-parse", &k2])?;
    let tree = format!("{k2}^{{tree}}");
    let more = git(&ws, &["commit-tree", &tree, "-p", &head, "-m", "more"])?;
    git(
        &ws,
        &["update-ref", &format!("refs/heads/{k2}"), &more, &head],
    )?;
    let stale = gets_start_nothing(&d, &project, &sid, &log).await?;
    assert_eq!(card_git(&stale, "K-2"), (Some(k2.clone()), Some(0)));
    let (status, body) = send(&d, Method::POST, &format!("{uri}/deliver"), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let read = gets_start_nothing(&d, &project, &sid, &log).await?;
    assert_eq!(card_git(&read, "K-1"), (Some(k1.clone()), Some(0)));
    assert_eq!(card_git(&read, "K-2"), (Some(k2.clone()), Some(1)));

    // K-1's branch deleted while the daemon is off: its start stores the branch as gone.
    d.shutdown().await;
    git(&ws, &["update-ref", "-d", &format!("refs/heads/{k1}")])?;
    let d = boot(&root, &cli).await?;
    let read = gets_start_nothing(&d, &project, &sid, &log).await?;
    assert_eq!(card_git(&read, "K-1"), (None, Some(0)));
    assert_eq!(card_git(&read, "K-2"), (Some(k2), Some(1)));
    d.shutdown().await;
    Ok(())
}

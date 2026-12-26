#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! GETGIT-01: no GET starts a process, even for a session whose cards have branches. Each
//! card's Git state (its branch still there, its commits not yet in the session's branches) is
//! stored by whoever changes it: the session driver after it carries out a command, and the
//! daemon's start. The one exception is a picture's diff pair, which reads Git read-only: it
//! writes nothing, takes no lock and leaves no process behind. The test runs itself again as a
//! child whose `PATH` holds only a logging `git` shim (forwarding to the real git, with a
//! sandboxed config) and the fake CLI.

mod support;

#[cfg(unix)]
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::SystemTime,
};

#[cfg(unix)]
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
#[cfg(unix)]
use flow_contracts::{
    AssetKind, AssetMadeBy, AssetStore as _, CardId, CliProviderDetector, HarnessDetection, NodeId,
    RunId, SessionId, WorkspacePaths,
};
#[cfg(unix)]
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup, acquire_dir_lock,
    asset_catalog_db::{CollectedFile, CollectedNodeRun},
    start_daemon_with_detector,
};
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
#[cfg(unix)]
const SLOW: &str = "PROMETHEON_GETGIT_SLOW";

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
    // The plan step's file is the session's one change set (CHANGES-04B).
    let (_, changes) = send(d, Method::GET, &format!("{s}/change-sets"), Value::Null).await?;
    let change = changes["change_sets"][0]["record"]["id"].as_str();
    let change = change.ok_or(format!("no change set: {changes}"))?;
    // K-1's diff, stored when its work was put on its branch, a picture of it and its comments,
    // re-anchored then (CHANGES-06).
    let k1 = (session["cards"].as_array().into_iter().flatten()).find(|c| c["code"] == "K-1");
    let k1 = format!(
        "{s}/cards/{}",
        k1.and_then(|c| c["id"].as_str()).ok_or("no K-1")?
    );
    let (status, diff) = send(d, Method::GET, &format!("{k1}/diff"), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{diff}");
    let head = diff["head_sha"].as_str().ok_or("no head")?;
    // K-1's picture, as the catalog keeps it.
    let (_, assets) = send(d, Method::GET, &format!("{s}/assets"), Value::Null).await?;
    let picture = (assets["assets"].as_array().into_iter().flatten())
        .find(|a| a["relative_path"] == "assets/k.png")
        .and_then(|a| a["id"].as_str());
    let pair = format!("{s}/assets/{}/diff-pair", picture.ok_or("no picture")?);
    for uri in [
        "/api/sessions".to_owned(),
        "/api/attention".to_owned(),
        s.clone(),
        format!("{s}/turns/{turn}"),
        format!("{s}/breakpoints/held"),
        format!("{s}/deliveries"),
        format!("{s}/delivery-status"),
        format!("{s}/documents"),
        format!("{s}/change-sets?turn_id={turn}&round=1"),
        format!("{s}/change-sets/{change}/diff"),
        format!("{s}/turns/{turn}/comments?round=1"),
        format!("{k1}/diff?since=last_review"),
        format!("{k1}/diff/raw?path=assets/k.png&commit={head}"),
        format!("{k1}/comments"),
        format!("/api/projects/{pid}"),
        format!("/api/projects/{pid}/folders"),
        format!("/api/projects/{pid}/folders/{folder}/branches"),
        format!("/api/folders/{folder}/branches"),
        format!("/api/folders/{folder}/preflight"),
    ] {
        let (status, body) = send(d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    }
    // More lines of a file are read from Git, by a POST only.
    let lines = format!("{k1}/diff/lines?path=one.txt&commit={head}&start=1");
    let (status, _) = send(d, Method::GET, &lines, Value::Null).await?;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    let logged = std::fs::read_to_string(log).unwrap_or_default();
    assert!(logged.is_empty(), "a GET started git:\n{logged}");
    diff_pair_only_reads_git(d, project, &pair, log).await?;
    let (_, after) = send(d, Method::GET, &s, Value::Null).await?;
    assert_eq!(after["updated_at_utc_ms"], session["updated_at_utc_ms"]);
    Ok(after)
}

/// The diff pair of K-1's picture reads Git (the card's tree, the commit it started from), the
/// one GET that does: with the app's writable store closed first, it changes nothing in the
/// repository, opens the store read-only so its folder lock stays free, and every git it
/// started has ended.
#[cfg(unix)]
async fn diff_pair_only_reads_git(
    d: &RunningDaemon,
    project: &Value,
    uri: &str,
    log: &Path,
) -> TestResult {
    let ws = PathBuf::from(project["root_path"].as_str().ok_or("no root")?);
    assert!(
        d.state().workspaces.release_unused(&ws).await,
        "the store is in use"
    );
    let (repo_before, children) = (repo_tree(&ws)?, own_children()?);
    let (status, pair) = send(d, Method::GET, uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{pair}");
    assert_eq!(pair["after"]["relative_path"], "assets/k.png", "{pair}");
    let logged = std::fs::read_to_string(log).unwrap_or_default();
    assert!(logged.contains("ls-tree"), "no Git was read:\n{logged}");
    for line in logged.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let read = ["ls-tree", "merge-base", "cat-file"]
            .iter()
            .any(|c| words.contains(c));
        assert!(read, "not a read of Git: {line}");
    }
    assert_eq!(
        repo_tree(&ws)?,
        repo_before,
        "the GET changed the repository"
    );
    let left: Vec<String> = (own_children()?.into_iter())
        .filter(|c| !children.contains(c))
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    assert!(!store.is_writable(), "the GET opened the store for writing");
    drop(store);
    drop(acquire_dir_lock(&WorkspacePaths::of(&ws).root)?);
    let _ = std::fs::remove_file(log);
    Ok(())
}

/// Every path below `root` but the app's `.prometheon` folder: its kind, size and time of change.
#[cfg(unix)]
fn repo_tree(root: &Path) -> TestResult<BTreeMap<PathBuf, (bool, u64, SystemTime)>> {
    let (mut out, mut stack) = (BTreeMap::new(), vec![root.to_path_buf()]);
    while let Some(path) = stack.pop() {
        let meta = std::fs::symlink_metadata(&path)?;
        let rel = path.strip_prefix(root)?.to_path_buf();
        out.insert(rel, (meta.is_dir(), meta.len(), meta.modified()?));
        if meta.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                let entry = entry?.path();
                if entry != root.join(".prometheon") {
                    stack.push(entry);
                }
            }
        }
    }
    Ok(out)
}

/// The processes this test process started that are still there, a finished one not yet waited
/// for too, each as `pid command`.
#[cfg(unix)]
fn own_children() -> TestResult<Vec<String>> {
    let ps = (["/bin/ps", "/usr/bin/ps"].into_iter())
        .find(|p| Path::new(p).is_file())
        .ok_or("no ps")?;
    let child = std::process::Command::new(ps)
        .args(["-A", "-o", "ppid=,pid=,command="])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let (ps_pid, me) = (child.id().to_string(), std::process::id().to_string());
    let out = child.wait_with_output()?;
    Ok((String::from_utf8_lossy(&out.stdout).lines())
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some(me.as_str())).then(|| words.collect::<Vec<_>>())
        })
        .filter(|words| words.first() != Some(&ps_pid.as_str()))
        .map(|words| words.join(" "))
        .collect())
}

/// Runs the test `name` again in a child whose `PATH` holds only a logging `git` shim (it
/// forwards to the real git; while the file `PROMETHEON_GETGIT_SLOW` names exists, the reads
/// of card branches first sleep 2 s) and the fake Hermes planning K-1 and K-2. `Some((shim log, fake CLI, slow file))`
/// inside that child; `None` here, once the child passed.
#[cfg(unix)]
fn in_child(name: &str) -> TestResult<Option<(PathBuf, PathBuf, PathBuf)>> {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os(CHILD).is_some() {
        let var = |key: &str| {
            std::env::var_os(key)
                .map(PathBuf::from)
                .ok_or("no child env")
        };
        return Ok(Some((var(SHIM_LOG)?, var(CLI)?, var(SLOW)?)));
    }
    let real_git = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("git"))
        .find(|p| p.is_file())
        .ok_or("no git on PATH")?;
    let tmp = TempDir::new()?;
    let (shim_dir, cli_dir) = (tmp.path().join("shim"), tmp.path().join("cli"));
    std::fs::create_dir_all(&shim_dir)?;
    std::fs::create_dir_all(&cli_dir)?;
    let (log, slow) = (tmp.path().join("git.log"), tmp.path().join("slow"));
    let shim = shim_dir.join("git");
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ -f '{}' ]; then case \"$*\" in *for-each-ref*|*merge-base*|*rev-list*) /bin/sleep 2 ;; esac; fi\nexec '{}' \"$@\"\n",
        log.display(),
        slow.display(),
        real_git.display()
    );
    std::fs::write(&shim, body)?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    let cli = cli_dir.join("hermes");
    std::fs::write(
        &cli,
        cards_script(
            "echo one > one.txt; /bin/mkdir -p assets; printf '\\211PNG\\015\\012\\032\\012\\000\\000' > assets/k.png",
            "echo two > two.txt",
        ),
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let out = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", name, "--nocapture"])
        .env("PATH", std::env::join_paths([&shim_dir, &cli_dir])?)
        .env(CHILD, "1")
        .env(SHIM_LOG, &log)
        .env(CLI, &cli)
        .env(SLOW, &slow)
        .stdin(Stdio::null())
        .output()?;
    let said = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "child failed:\n{said}");
    assert!(said.contains("1 passed"), "the child ran no test:\n{said}");
    Ok(None)
}

/// The fake Hermes: plans K-1 and K-2 (writing `plan.md`, the plan step's change set), and runs
/// `k1` / `k2` for each card (in the child K-1 also draws the picture `assets/k.png`, inside the
/// folder's default asset paths, so the card's binary passes the asset check).
#[cfg(unix)]
fn cards_script(k1: &str, k2: &str) -> String {
    let cards = r#"[{"code":"K-1","title":"One","brief":"First"},{"code":"K-2","title":"Two","brief":"Second"}]"#;
    format!(
        "#!/bin/sh\ncase \"$*\" in *\"Card K-1:\"*) {k1} ;; *\"Card K-2:\"*) {k2} ;; *) echo plan > plan.md; printf '%s\\n' '{cards}' ;; esac\n"
    )
}

/// A Git repository at `ws` with one commit on `main`.
#[cfg(unix)]
fn repo(ws: &Path) -> TestResult {
    std::fs::create_dir_all(ws)?;
    git(ws, &["init", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    git(ws, &["add", "-A"])?;
    git(ws, &["commit", "-m", "init"])?;
    Ok(())
}

/// Launches a session of the cards flow targeting `main` and waits until its driver settled
/// (it ended, or waits for the user). Returns its id and the session then.
#[cfg(unix)]
async fn settled_session(d: &RunningDaemon, project: &Value) -> TestResult<(SessionId, Value)> {
    let folder = &project["linked_folders"][0]["id"];
    let req = json!({"project_id": project["id"], "flow_id": "flw_cards", "title": "s", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "delivery_policy": "Manual",
        "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    let (status, created) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let sid = SessionId::new(created["id"].as_str().ok_or("no id")?);
    let uri = format!("/api/sessions/{sid}");
    for _ in 0..300 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let (_, now) = send(d, Method::GET, &uri, Value::Null).await?;
        let waiting = ["Completed", "Failed", "NeedsYou", "BlockedNeedsYou"]
            .contains(&now["status"].as_str().unwrap_or_default());
        if waiting && !d.state().session_drivers.driving(&sid) {
            return Ok((sid, now));
        }
    }
    let (_, now) = send(d, Method::GET, &uri, Value::Null).await?;
    Err(format!("the session never settled: {now}").into())
}

/// The cards of each `card_git_updated` the session logged, oldest first.
#[cfg(unix)]
async fn card_git_events(d: &RunningDaemon, ws: &Path, sid: &SessionId) -> TestResult<Vec<Value>> {
    use flow_contracts::EventStore as _;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let filter = flow_contracts::EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    let events = events.iter().map(|e| serde_json::to_value(&e.payload));
    let events = events.collect::<Result<Vec<_>, _>>()?;
    Ok((events.into_iter())
        .filter(|p| p["event"]["type"] == "card_git_updated")
        .map(|p| p["event"]["card_ids"].clone())
        .collect())
}

#[cfg(unix)]
#[tokio::test]
async fn session_and_delivery_gets_start_no_process_and_read_stored_card_git() -> TestResult {
    let Some((log, cli, _)) =
        in_child("session_and_delivery_gets_start_no_process_and_read_stored_card_git")?
    else {
        return Ok(());
    };
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;

    let (d, project) = cards_daemon(&root, &ws, &cli).await?;
    let (sid, done) = settled_session(&d, &project).await?;
    assert_eq!(done["status"], "Completed", "{done}");
    let uri = format!("/api/sessions/{sid}");
    let branch = |code: &str| flow_contracts::card_branch_name(&sid, code).ok_or("no name");
    let (k1, k2) = (branch("K-1")?, branch("K-2")?);
    let id_of = |s: &Value, code: &str| {
        (s["cards"].as_array().into_iter().flatten())
            .find(|c| c["code"] == code)
            .map(|c| c["id"].clone())
            .unwrap_or_default()
    };
    let (k1_id, k2_id) = (id_of(&done, "K-1"), id_of(&done, "K-2"));
    // Stored by the driver as the cards were merged: both branches there, nothing left out,
    // and nothing changed since, so nothing was announced.
    assert_eq!(card_git(&done, "K-1"), (Some(k1.clone()), Some(0)));
    assert_eq!(card_git(&done, "K-2"), (Some(k2.clone()), Some(0)));
    assert!(card_git_events(&d, &ws, &sid).await?.is_empty());
    // A comment on K-1's file: its list reads no Git (CHANGES-06).
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let comment = json!({"id": "cmt_get", "session_id": sid, "card_id": k1_id, "folder_id": project["linked_folders"][0]["id"],
        "commit_sha": "abc", "path": "one.txt", "side": "New", "start_line": 1, "end_line": 1, "line_text": "one",
        "body": "Look", "state": "Open", "anchor_status": "Anchored", "created_at_ms": 1, "updated_at_ms": 1});
    store
        .db()
        .insert_review_comment(&serde_json::from_value(comment)?)
        .await?;
    // The picture K-1 drew, as its asset worker would have kept it: its diff pair reads Git.
    let png = b"\x89PNG\r\n\x1a\n\0\0";
    let node = NodeId::new("build");
    let file = (store.asset_store())
        .put_bytes(png, "k.png", AssetKind::Image, "image/png", &node)
        .await?;
    let run = CollectedNodeRun {
        session_id: Some(sid.clone()),
        turn_id: None,
        card_id: Some(CardId::new(k1_id.as_str().ok_or("no K-1")?)),
        run_id: RunId::new("run_k1_picture"),
        node_id: node,
        iteration: 1,
        invocation_id: None,
        agent_id: None,
        folder_id: project["linked_folders"][0]["id"]
            .as_str()
            .map(str::to_owned),
    };
    let picture = CollectedFile {
        relative_path: "assets/k.png".to_owned(),
        file,
        measures: None,
        scene: None,
        description: None,
        made_by: AssetMadeBy::NotReported,
        in_lfs: false,
    };
    let kept = store
        .db()
        .keep_collected_assets(&run, vec![picture])
        .await?;
    assert_eq!(kept.len(), 1);
    drop(store);

    // One commit on K-2's branch that the session does not hold, made outside the app: a GET
    // keeps answering what is stored, and the session's next write (a delivery) stores it,
    // announces it once, and leaves the Completed session Completed.
    let head = git(&ws, &["rev-parse", &k2])?;
    let tree = format!("{k2}^{{tree}}");
    let more = git(&ws, &["commit-tree", &tree, "-p", &head, "-m", "more"])?;
    git(
        &ws,
        &["update-ref", &format!("refs/heads/{k2}"), &more, &head],
    )?;
    let stale = gets_start_nothing(&d, &project, &sid, &log).await?;
    assert_eq!(card_git(&stale, "K-2"), (Some(k2.clone()), Some(0)));
    for _ in 0..2 {
        let (status, body) = send(&d, Method::POST, &format!("{uri}/deliver"), Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let read = gets_start_nothing(&d, &project, &sid, &log).await?;
        assert_eq!(card_git(&read, "K-1"), (Some(k1.clone()), Some(0)));
        assert_eq!(card_git(&read, "K-2"), (Some(k2.clone()), Some(1)));
        assert_eq!(read["status"], "Completed", "{read}");
        // The second delivery changes no count: nothing more is announced.
        assert_eq!(
            card_git_events(&d, &ws, &sid).await?,
            [json!([k2_id.clone()])]
        );
    }

    // K-1's branch deleted while the daemon is off: the pass after its start stores the
    // branch as gone and announces it.
    d.shutdown().await;
    git(&ws, &["update-ref", "-d", &format!("refs/heads/{k1}")])?;
    let d = boot(&root, &cli).await?;
    for _ in 0..100 {
        if card_git_events(&d, &ws, &sid).await?.len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let read = gets_start_nothing(&d, &project, &sid, &log).await?;
    assert_eq!(card_git(&read, "K-1"), (None, Some(0)));
    assert_eq!(card_git(&read, "K-2"), (Some(k2), Some(1)));
    assert_eq!(read["status"], "Completed", "{read}");
    let announced = card_git_events(&d, &ws, &sid).await?;
    assert_eq!(announced, [json!([k2_id]), json!([k1_id])]);
    // The list answers the gone branch the same way.
    let (_, listed) = send(&d, Method::GET, "/api/sessions", Value::Null).await?;
    let listed = (listed.as_array().into_iter().flatten()).find(|s| s["id"] == sid.as_str());
    assert_eq!(
        card_git(listed.ok_or("not listed")?, "K-1"),
        (None, Some(0))
    );
    d.shutdown().await;
    Ok(())
}

/// A card refused at its merge (it conflicts with the card merged before it) keeps commits the
/// session does not hold: the driver stores the count when it settles and announces that card
/// (again each time its count changes); the merged card, whose count never changed, never.
#[cfg(unix)]
#[tokio::test]
async fn a_count_that_changes_at_settle_is_announced() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let cli = root.join("hermes");
    std::fs::write(
        &cli,
        cards_script("echo one > shared.txt", "echo two > shared.txt"),
    )?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let (d, project) = cards_daemon(&root, &ws, &cli).await?;
    let (sid, settled) = settled_session(&d, &project).await?;
    let counts: Vec<_> = (settled["cards"].as_array().into_iter().flatten())
        .map(|c| {
            (
                c["id"].clone(),
                c["column"].clone(),
                c["commits_count"].as_u64(),
            )
        })
        .collect();
    let refused: Vec<_> = counts.iter().filter(|c| c.1 != "Done").collect();
    assert_eq!(refused.len(), 1, "{settled}");
    let (refused_id, _, commits) = refused[0];
    assert!(commits.unwrap_or_default() > 0, "{settled}");
    let announced = card_git_events(&d, &ws, &sid).await?;
    assert!(!announced.is_empty(), "{settled}");
    assert!(
        announced.iter().all(|a| a == &json!([refused_id])),
        "{announced:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// The pass over card branches after a start never holds the start up: with every read of
/// card branches taking 2 s, the daemon is up at once and answers while the pass still reads Git.
#[cfg(unix)]
#[tokio::test]
async fn the_start_up_pass_never_holds_the_daemon_up() -> TestResult {
    let Some((log, cli, slow)) = in_child("the_start_up_pass_never_holds_the_daemon_up")? else {
        return Ok(());
    };
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = cards_daemon(&root, &ws, &cli).await?;
    let (_, done) = settled_session(&d, &project).await?;
    assert_eq!(done["status"], "Completed", "{done}");
    d.shutdown().await;

    std::fs::write(&slow, "")?;
    let _ = std::fs::remove_file(&log);
    let started = std::time::Instant::now();
    let d = boot(&root, &cli).await?;
    let up = started.elapsed();
    let (status, _) = send(&d, Method::GET, "/api/health", Value::Null).await?;
    assert_eq!(status, StatusCode::OK);
    let answered = started.elapsed();
    let reading = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        up < std::time::Duration::from_millis(1500),
        "the start waited {up:?} for:\n{reading}"
    );
    assert!(
        answered < std::time::Duration::from_millis(1500),
        "answered after {answered:?}"
    );
    // The pass is still reading Git meanwhile.
    for _ in 0..40 {
        if std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("for-each-ref")
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let reading = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(reading.contains("for-each-ref"), "no pass ran:\n{reading}");
    std::fs::remove_file(&slow)?;
    d.shutdown().await;
    // A git the stop cut leaves its shim's sleep to run out: wait for it.
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    Ok(())
}

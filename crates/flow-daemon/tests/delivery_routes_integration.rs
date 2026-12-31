#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! DOCUMENTS-04: a session's private documents, their sync with the repository (off unless the
//! project turns it on) and the all-or-nothing copy to the project. Real git with a sandboxed
//! global config; only a fake CLI runs.

mod support;

use std::{path::Path, process::Stdio, sync::Arc};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection, SessionId, WorkspacePaths};
use flow_daemon::{
    DaemonConfig, RunningDaemon, session_storage::SessionStorage, start_daemon_with_detector,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct NoClis;

#[async_trait::async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

/// git with the sandbox global config, never the developer's.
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

fn repo(dir: &Path) -> TestResult {
    std::fs::create_dir_all(dir)?;
    git(dir, &["init", "-b", "main"])?;
    std::fs::write(dir.join("README.md"), "# Repo\n")?;
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-m", "init"])?;
    Ok(())
}

/// What a session must never change in the user's repository, the app's own refs aside (its
/// `prometheon/` branches and the hidden `refs/flows/` run snapshots): every other ref,
/// `.git/config`, the worktrees, the stash, HEAD and the status.
#[cfg(unix)]
fn fingerprint(dir: &Path) -> TestResult<Vec<String>> {
    let refs = git(dir, &["for-each-ref", "--format=%(refname) %(objectname)"])?;
    let ours = |r: &&str| r.starts_with("refs/heads/prometheon/") || r.starts_with("refs/flows/");
    let refs = refs.lines().filter(|r| !ours(r));
    Ok(vec![
        refs.collect::<Vec<_>>().join("\n"),
        std::fs::read_to_string(dir.join(".git/config"))?,
        git(dir, &["worktree", "list", "--porcelain"])?,
        git(dir, &["stash", "list"])?,
        git(dir, &["rev-parse", "HEAD"])?,
        git(dir, &["status", "--porcelain", "--ignored"])?,
    ])
}

/// `git show <rev>`, or `None` when it does not exist.
#[cfg(unix)]
fn shown(dir: &Path, rev: &str) -> TestResult<Option<String>> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["show", rev])
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    Ok(out
        .status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()))
}

/// Detects Hermes at the given script, a fake CLI.
#[cfg(unix)]
struct FakeHermes(std::path::PathBuf);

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

/// A daemon whose fake Hermes writes `notes.md`, a flow of one Text step whose agent declares
/// `notes.md`, and the project over the repository `ws`.
#[cfg(unix)]
async fn writer_daemon(root: &Path, ws: &Path) -> TestResult<(RunningDaemon, Value)> {
    writer_daemon_with(
        root,
        ws,
        "#!/bin/sh\nprintf 'notes v1\\n' > notes.md\necho done\n",
    )
    .await
}

/// [`writer_daemon`] with the fake Hermes running `script`.
#[cfg(unix)]
async fn writer_daemon_with(
    root: &Path,
    ws: &Path,
    script: &str,
) -> TestResult<(RunningDaemon, Value)> {
    use flow_contracts::FlowEngineBackend as _;
    use std::os::unix::fs::PermissionsExt;
    let cli = root.join("hermes");
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let contract = flow_contracts::OutputContract::Text {
        expected_files: vec!["notes.md".to_owned()],
    };
    let agent = add_agent(&d, "writer", contract).await?;
    let flow: flow_contracts::FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_docs", "name": "docs", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "write", "order_index": 1, "title": "write", "description": "", "output_kind": "Text"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "writer", "label": "writer", "agent_id": agent["id"], "turn_id": "write", "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "c", "from_node": "start", "from_port": "out", "to_node": "writer", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&flow)?;
    let graph = serde_json::to_value(graph)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", project).await?;
    Ok((d, project))
}

/// Adds the global agent `name` on the fake Hermes, declaring `contract`.
#[cfg(unix)]
async fn add_agent(
    d: &RunningDaemon,
    name: &str,
    contract: flow_contracts::OutputContract,
) -> TestResult<Value> {
    let agent = flow_contracts::CreateAgentProfileRequest {
        project_id: None,
        name: name.to_owned(),
        role: "Writer".to_owned(),
        avatar_cas_hash: None,
        runtime: flow_contracts::AgentRuntimeConfig::CliHarness {
            provider: flow_contracts::HarnessId::from("Hermes"),
            model: "hermes-default".to_owned(),
            effort: None,
            system_prompt: String::new(),
            main_prompt: "Write the notes.".to_owned(),
            tools: flow_contracts::ToolPermissions {
                read: true,
                edit: true,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: contract,
        budgets: flow_contracts::InvocationBudgets {
            timeout_secs: std::num::NonZeroU32::MIN.saturating_add(29),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let agent = serde_json::to_value(agent)?;
    let (status, agent) = send(d, Method::POST, "/api/agents", agent).await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    Ok(agent)
}

/// Launches a session of the flow targeting `main` (with `extra` fields) and waits until it
/// has completed.
#[cfg(unix)]
async fn completed_session(d: &RunningDaemon, project: &Value, extra: Value) -> TestResult<Value> {
    let folder = &project["linked_folders"][0]["id"];
    let mut req = json!({"project_id": project["id"], "flow_id": "flw_docs", "title": "s", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "delivery_policy": "Manual",
        "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    for (field, value) in extra.as_object().into_iter().flatten() {
        req[field] = value.clone();
    }
    let (status, session) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let uri = format!("/api/sessions/{}", session["id"].as_str().ok_or("no id")?);
    for _ in 0..300 {
        let (_, now) = send(d, Method::GET, &uri, Value::Null).await?;
        if now["status"] == "Completed" {
            return Ok(now);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (_, now) = send(d, Method::GET, &uri, Value::Null).await?;
    Err(format!("the session did not complete: {now}").into())
}

/// An agent cannot turn a declared document into a copy of a file outside its folder: a
/// `notes.md` that is a link to a secret is neither recorded nor captured as a session document.
#[cfg(unix)]
#[tokio::test]
async fn a_declared_document_that_is_a_link_is_never_recorded() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let secret = root.join("secret.txt");
    std::fs::write(&secret, "TOP SECRET\n")?;
    let script = format!(
        "#!/bin/sh\nln -s '{}' notes.md\necho done\n",
        secret.display()
    );
    let (d, project) = writer_daemon_with(&root, &ws, &script).await?;
    let done = completed_session(&d, &project, json!({})).await?;
    let sid = SessionId::new(done["id"].as_str().ok_or("no id")?);
    let docs = SessionStorage::of(&WorkspacePaths::of(&ws), &sid)?
        .read_docs()
        .await?;
    assert!(!docs.contains_key("notes.md"), "{:?}", docs.keys());
    let uri = format!("/api/artifacts?session_id={sid}");
    let (_, artifacts) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert!(!artifacts.to_string().contains("notes.md"), "{artifacts}");
    d.shutdown().await;
    Ok(())
}

#[cfg(unix)]
async fn set_sync(d: &RunningDaemon, project: &Value, on: bool) -> TestResult {
    let uri = format!("/api/projects/{}", project["id"].as_str().ok_or("no id")?);
    let patch = json!({"settings": {"documents_of_record": on}});
    let (status, body) = send(d, Method::PATCH, &uri, patch).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(())
}

/// Sync off (the default): a session keeps its documents private and the repository is
/// byte-identical. Sync on: a step's documents and a spec revision are committed onto the
/// session's own branch only; every other ref, the checkout and the status stay as they were.
#[cfg(unix)]
#[tokio::test]
async fn documents_stay_private_when_off_and_reach_only_the_session_branch_when_on() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = writer_daemon(&root, &ws).await?;
    let before = fingerprint(&ws)?;

    let off = completed_session(&d, &project, json!({})).await?;
    let sid = SessionId::new(off["id"].as_str().ok_or("no id")?);
    let storage = SessionStorage::of(&WorkspacePaths::of(&ws), &sid)?;
    assert_eq!(
        storage.read_docs().await?.get("notes.md"),
        Some(&b"notes v1\n".to_vec())
    );
    let branch = flow_contracts::session_branch_name(&sid);
    assert_eq!(shown(&ws, &format!("{branch}:docs/notes.md"))?, None);
    assert_eq!(fingerprint(&ws)?, before);

    set_sync(&d, &project, true).await?;
    let pid = project["id"].as_str().ok_or("no id")?;
    let spec = json!({"title": "Spec", "markdown_body": "# Spec v1", "author_label": null, "documents": null});
    let uri = format!("/api/projects/{pid}/specs");
    let (status, spec) = send(&d, Method::POST, &uri, spec).await?;
    assert_eq!(status, StatusCode::CREATED, "{spec}");
    let extra = json!({"spec_id": spec["spec"]["id"], "skip_spec_turn": false});
    let on = completed_session(&d, &project, extra).await?;
    let on_id = on["id"].as_str().ok_or("no id")?;
    let branch = flow_contracts::session_branch_name(&SessionId::new(on_id));
    let show = |path: &str| shown(&ws, &format!("{branch}:docs/{path}"));
    assert_eq!(show("notes.md")?.as_deref(), Some("notes v1"));
    assert_eq!(show("product-spec.md")?.as_deref(), Some("# Spec v1"));
    assert_eq!(fingerprint(&ws)?, before);

    // A revised spec is committed onto the session branch by the session's driver.
    let uri = format!("/api/sessions/{on_id}/spec/revise");
    let revise = json!({"markdown_body": "# Spec v2"});
    let (status, body) = send(&d, Method::POST, &uri, revise).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(show("product-spec.md")?.as_deref(), Some("# Spec v2"));
    assert_eq!(fingerprint(&ws)?, before);
    d.shutdown().await;
    Ok(())
}

/// A sync that cannot work (the sessions folder is a link) is said on the turn and never stops
/// the session.
#[cfg(unix)]
#[tokio::test]
async fn a_failing_sync_is_said_on_the_turn_and_the_session_completes() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = writer_daemon(&root, &ws).await?;
    set_sync(&d, &project, true).await?;
    std::fs::create_dir_all(root.join("elsewhere"))?;
    std::os::unix::fs::symlink(root.join("elsewhere"), ws.join(".prometheon/sessions"))?;
    let session = completed_session(&d, &project, json!({})).await?;
    let said = (session["turns"].as_array().into_iter().flatten())
        .flat_map(|t| t["activity"].as_array().into_iter().flatten())
        .filter_map(|a| a["text"].as_str())
        .any(|text| text.starts_with("The documents were not synced"));
    assert!(said, "{session}");
    assert_eq!(std::fs::read_dir(root.join("elsewhere"))?.count(), 0);
    d.shutdown().await;
    Ok(())
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 22).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[tokio::test]
async fn copy_to_project_is_all_or_nothing_and_asks_before_replacing() -> TestResult {
    let (tmp, data) = (TempDir::new()?, TempDir::new()?);
    let root = tmp.path().join("shop");
    repo(&root)?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(NoClis)).await?;
    let body = json!({ "name": "Shop", "description": "", "root_path": root });
    let (_, project) = send(&daemon, Method::POST, "/api/projects", body).await?;
    let folder_id = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?
        .to_owned();
    let body = json!({ "project_id": project["id"], "title": "S", "brief": "B", "yolo_enabled": false, "turns": [] });
    let (_, session) = send(&daemon, Method::POST, "/api/sessions", body).await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session")?);
    let storage = SessionStorage::of(&WorkspacePaths::of(&root), &sid)?;
    storage.write_doc("spec.md", b"# Spec").await?;
    storage.write_doc("notes.md", b"# Notes").await?;
    std::fs::create_dir_all(root.join("docs"))?;
    std::fs::write(root.join("docs/spec.md"), "mine")?;
    let head = git(&root, &["rev-parse", "HEAD"])?;

    let (status, listed) = send(
        &daemon,
        Method::GET,
        &format!("/api/sessions/{sid}/documents"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed.as_array().map(Vec::len), Some(2), "{listed}");

    let uri = format!("/api/sessions/{sid}/copy-to-project");
    for (confirm, expected) in [
        (json!(null), StatusCode::CONFLICT),
        (json!(["docs/notes.md"]), StatusCode::CONFLICT),
        (json!(["docs/spec.md"]), StatusCode::OK),
    ] {
        let first = !root.join("docs/notes.md").exists();
        let body = json!({ "folder_id": folder_id, "confirm_overwrite": confirm });
        let (status, answer) = send(&daemon, Method::POST, &uri, body).await?;
        assert_eq!(status, expected, "{answer}");
        if status == StatusCode::CONFLICT {
            assert!(first, "a refused copy wrote nothing");
            assert_eq!(answer["existing_paths"], json!(["docs/spec.md"]));
            assert_eq!(std::fs::read_to_string(root.join("docs/spec.md"))?, "mine");
            assert!(!root.join("docs/notes.md").exists());
        }
    }
    assert_eq!(
        std::fs::read_to_string(root.join("docs/spec.md"))?,
        "# Spec"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("docs/notes.md"))?,
        "# Notes"
    );
    assert_eq!(
        git(&root, &["rev-parse", "HEAD"])?,
        head,
        "left uncommitted"
    );

    // The app's own storage is never a copy target.
    let body = json!({ "folder_id": folder_id, "target_subdir": ".Prometheon/x" });
    let (status, _) = send(&daemon, Method::POST, &uri, body).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!root.join(".Prometheon/x").exists());

    // A link on the way is refused, and nothing is written through it.
    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside)?;
        std::os::unix::fs::symlink(&outside, root.join("linked"))?;
        let body = json!({ "folder_id": folder_id, "target_subdir": "linked" });
        let (status, _) = send(&daemon, Method::POST, &uri, body).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(std::fs::read_dir(&outside)?.count(), 0);
    }
    daemon.shutdown().await;
    Ok(())
}

/// DELIVERY-06: a target branch chosen at launch is kept when it is one of the folder's local
/// branches; another branch, an app branch or a folder outside the session answers 422 naming
/// `folder_target_branches.<folder>`, and a binding's own unknown branch names
/// `folder_bindings.<n>.target_branch`.
#[tokio::test]
async fn a_launch_target_branch_must_be_a_local_branch_of_a_session_folder() -> TestResult {
    let (tmp, data) = (TempDir::new()?, TempDir::new()?);
    let root = tmp.path().join("shop");
    repo(&root)?;
    git(&root, &["branch", "develop"])?;
    git(&root, &["branch", "prometheon/session-0000aaaa"])?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(NoClis)).await?;
    let body = json!({ "name": "Shop", "description": "", "root_path": root });
    let (_, project) = send(&daemon, Method::POST, "/api/projects", body).await?;
    let folder = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?
        .to_owned();
    let launch = |chosen: Value| {
        json!({ "project_id": project["id"], "title": "S", "brief": "B", "yolo_enabled": false,
            "turns": [], "folder_bindings": [{ "folder_id": folder, "target_branch": "main" }],
            "folder_target_branches": chosen })
    };

    let (status, session) = send(
        &daemon,
        Method::POST,
        "/api/sessions",
        launch(json!({ &folder: "develop" })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    assert_eq!(session["folder_bindings"][0]["target_branch"], "develop");

    for (chosen, field) in [
        (
            json!({ &folder: "nope" }),
            format!("folder_target_branches.{folder}"),
        ),
        (
            json!({ &folder: "prometheon/session-0000aaaa" }),
            format!("folder_target_branches.{folder}"),
        ),
        (
            json!({ "fld_other": "main" }),
            "folder_target_branches.fld_other".to_owned(),
        ),
    ] {
        let (status, body) = send(&daemon, Method::POST, "/api/sessions", launch(chosen)).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["fields"][0]["field"], field.as_str(), "{body}");
    }

    // The folder's own binding is checked the same way (a trigger fire copies it).
    let mut stale = launch(Value::Null);
    stale["folder_bindings"][0]["target_branch"] = json!("gone");
    let (status, body) = send(&daemon, Method::POST, "/api/sessions", stale).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["fields"][0]["field"], "folder_bindings.0.target_branch",
        "{body}"
    );
    assert_eq!(body["fields"][0]["code"], "unknown_target_branch", "{body}");
    daemon.shutdown().await;
    Ok(())
}

/// A daemon whose fake Hermes prints cards K-1 and K-2 and then runs `k1` for K-1 (K-2 writes
/// `two.txt`), the flow `flw_cards` (a Cards step, then a per-card step) and the project.
#[cfg(unix)]
async fn cards_daemon(root: &Path, ws: &Path, k1: &str) -> TestResult<(RunningDaemon, Value)> {
    cards_daemon_with(root, ws, (k1, "echo two > two.txt"), false).await
}

/// [`cards_daemon`] with K-2 running `k2` and, with `check`, a third step that waits for the
/// user before it runs.
#[cfg(unix)]
async fn cards_daemon_with(
    root: &Path,
    ws: &Path,
    (k1, k2): (&str, &str),
    check: bool,
) -> TestResult<(RunningDaemon, Value)> {
    use flow_contracts::FlowEngineBackend as _;
    let cards = r#"[{"code":"K-1","title":"One","brief":"First"},{"code":"K-2","title":"Two","brief":"Second"}]"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *\"Card K-1:\"*) {k1} ;; *\"Card K-2:\"*) {k2} ;; *) printf '%s\\n' '{cards}' ;; esac\n"
    );
    let (d, project) = writer_daemon_with(root, ws, &script).await?;
    let mut ids = Vec::new();
    for name in ["plan", "build", "check"] {
        let agent = add_agent(&d, name, flow_contracts::OutputContract::Any).await?;
        ids.push(agent["id"].clone());
    }
    let link = |from: &str, port: &str, to: &str| json!({"id": to, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let mut flow = json!({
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
    });
    if check {
        let turn = json!({"id": "check", "order_index": 3, "title": "check", "description": "",
            "output_kind": "Any", "gate": {"kind": "pre_turn_wait_for_me"}});
        let node = json!({"node_id": "check", "label": "check", "agent_id": ids[2], "turn_id": "check", "position": {"x": 3, "y": 0}});
        (flow["turns"].as_array_mut().ok_or("turns")?).push(turn);
        (flow["agents"].as_array_mut().ok_or("agents")?).push(node);
        let edge = link("build", "text", "check");
        (flow["connections"].as_array_mut().ok_or("connections")?).push(edge);
    }
    let flow: flow_contracts::FlowConfigFile = serde_json::from_value(flow)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&flow)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok((d, project))
}

/// FIRST-02: a session whose Cards step makes K-1 and K-2 and whose per-card step writes one
/// file each delivers after each card: its first version is recorded once, with one
/// `FirstVersionDelivered`. The cards show their real branches and their commits not yet in
/// the session; Keep is kept; deleting a card with such commits needs the user's confirmation
/// and then removes its branch, and nothing else in the repository changes.
#[cfg(unix)]
#[tokio::test]
async fn first_version_card_git_state_keep_and_confirmed_card_delete() -> TestResult {
    use flow_contracts::{EventFilter, EventPayload, EventStore as _, SessionEvent};
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = cards_daemon(&root, &ws, "echo one > one.txt").await?;
    let before = fingerprint(&ws)?;
    let extra = json!({"flow_id": "flw_cards", "delivery_policy": "AfterEachCard"});
    let done = completed_session(&d, &project, extra).await?;
    let sid = SessionId::new(done["id"].as_str().ok_or("no id")?);
    assert!(done["first_version_at_utc_ms"].is_i64(), "{done}");
    let flow_daemon::WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    let firsts = (events.iter())
        .filter(|e| {
            matches!(
                e.payload,
                EventPayload::Session(SessionEvent::FirstVersionDelivered { .. })
            )
        })
        .count();
    assert_eq!(firsts, 1);
    assert_eq!(store.db().list_session_deliveries(&sid).await?.len(), 2);

    // One commit on K-2's branch that the session does not hold.
    let branch = |code: &str| flow_contracts::card_branch_name(&sid, code).ok_or("no name");
    let (k1, k2) = (branch("K-1")?, branch("K-2")?);
    let head = git(&ws, &["rev-parse", &k2])?;
    let extra_commit = git(
        &ws,
        &[
            "commit-tree",
            &format!("{k2}^{{tree}}"),
            "-p",
            &head,
            "-m",
            "more",
        ],
    )?;
    git(
        &ws,
        &[
            "update-ref",
            &format!("refs/heads/{k2}"),
            &extra_commit,
            &head,
        ],
    )?;
    let uri = format!("/api/sessions/{sid}");
    let card = |s: &Value, code: &str| {
        (s["cards"].as_array().into_iter().flatten())
            .find(|c| c["code"] == code)
            .cloned()
            .unwrap_or_default()
    };
    // GETGIT-01: a GET reads the stored state, never Git; the session's next write (here a
    // delivery, through its driver) stores what Git says.
    let (_, stale) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(card(&stale, "K-2")["commits_count"].as_u64(), Some(0));
    let (status, body) = send(&d, Method::POST, &format!("{uri}/deliver"), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, now) = send(&d, Method::GET, &uri, Value::Null).await?;
    let (c1, c2) = (card(&now, "K-1"), card(&now, "K-2"));
    assert_eq!(
        (c1["branch_name"].as_str(), c1["commits_count"].as_u64()),
        (Some(k1.as_str()), Some(0))
    );
    assert_eq!(
        (c2["branch_name"].as_str(), c2["commits_count"].as_u64()),
        (Some(k2.as_str()), Some(1))
    );

    // Only a Backlog card is edited or deleted: each is put back there first (a completed
    // session finishes its approved cards again on its next pass).
    let c1_id = flow_contracts::CardId::new(c1["id"].as_str().ok_or("no id")?);
    let c2_id = flow_contracts::CardId::new(c2["id"].as_str().ok_or("no id")?);
    to_backlog(&d, &store, &sid, &c1_id).await?;
    let patch = json!({"title": null, "brief": null, "column": null, "group_name": null, "tags": null,
        "depends_on_codes": null, "assigned_agent_name": null, "size": null, "keep_unfinished_branch": true});
    let (status, kept) = send(
        &d,
        Method::PATCH,
        &format!("{uri}/cards/{}", c1["id"].as_str().ok_or("no id")?),
        patch,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(card(&kept, "K-1")["keep_unfinished_branch"], json!(true));

    // K-1's checkout is back, with an untracked file.
    let folder = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?;
    let dest = (WorkspacePaths::of(&ws).card_worktree(&sid, folder, &c1_id)).ok_or("no path")?;
    git(
        &ws,
        &["worktree", "add", "-q", &dest.to_string_lossy(), &k1],
    )?;
    std::fs::write(dest.join("scratch.txt"), "mine\n")?;
    // (card, query, answer, refusal code, its branch and checkout left afterwards)
    let c2_uri = format!("{uri}/cards/{}", c2["id"].as_str().ok_or("no id")?);
    let c1_uri = format!("{uri}/cards/{c1_id}");
    let confirm = "?confirm_delete_commits=true";
    let (refused, ok) = (StatusCode::CONFLICT, StatusCode::OK);
    for (target, query, expected, code, left) in [
        (&c2_uri, "", refused, "card_has_commits", true),
        (
            &c2_uri,
            "?confirm_delete_commits=false",
            refused,
            "card_has_commits",
            true,
        ),
        (&c2_uri, confirm, ok, "", false),
        (
            &c1_uri,
            "",
            refused,
            "uncommitted_changes_would_be_lost",
            true,
        ),
        (&c1_uri, confirm, ok, "", false),
    ] {
        let id = if target == &c2_uri { &c2_id } else { &c1_id };
        to_backlog(&d, &store, &sid, id).await?;
        let (status, body) =
            send(&d, Method::DELETE, &format!("{target}{query}"), Value::Null).await?;
        assert_eq!(status, expected, "{query}: {body}");
        assert!(body.to_string().contains(code), "{query}: {body}");
        let refs = git(
            &ws,
            &[
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads/prometheon/",
            ],
        )?;
        let name = if target == &c2_uri { &k2 } else { &k1 };
        assert_eq!(refs.lines().any(|r| r == name), left, "{query}: {refs}");
        if target == &c1_uri {
            assert_eq!(dest.exists(), left, "{query}");
        }
    }
    let (_, after) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(after["cards"].as_array().map(Vec::len), Some(0), "{after}");
    // Deliveries moved `main` (and its open checkout); the config, the stash, the status and
    // the one worktree are as they were: the card worktrees are gone.
    let now = fingerprint(&ws)?;
    let kept = |f: &[String]| {
        [
            f[1].clone(),
            f[2].lines().count().to_string(),
            f[3].clone(),
            f[5].clone(),
        ]
    };
    assert_eq!(kept(&now), kept(&before));
    d.shutdown().await;
    Ok(())
}

/// Puts the card back on the Backlog in the store once the session's driver is idle (no route
/// moves it there).
async fn to_backlog(
    d: &RunningDaemon,
    store: &flow_daemon::WorkspaceStore,
    sid: &SessionId,
    card: &flow_contracts::CardId,
) -> TestResult {
    for _ in 0..300 {
        if !d.state().session_drivers.driving(sid) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    support::set_card_column(store, sid, card, flow_contracts::BoardColumn::Backlog).await
}

/// FIRST-02: a card its step is running cannot be deleted, even confirmed: 409 `card_running`,
/// and its branch stays.
#[cfg(unix)]
#[tokio::test]
async fn a_running_card_is_not_deleted() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = cards_daemon(&root, &ws, "sleep 20").await?;
    let folder = &project["linked_folders"][0]["id"];
    let req = json!({"project_id": project["id"], "flow_id": "flw_cards", "title": "s", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "delivery_policy": "Manual",
        "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    let (status, session) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let sid = SessionId::new(session["id"].as_str().ok_or("no id")?);
    let flow_daemon::WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let k1 = flow_contracts::card_branch_name(&sid, "K-1").ok_or("no name")?;
    let uri = format!("/api/sessions/{sid}");
    let mut running = None;
    for _ in 0..300 {
        let (_, now) = send(&d, Method::GET, &uri, Value::Null).await?;
        let card = (now["cards"].as_array().into_iter().flatten()).find(|c| c["code"] == "K-1");
        let cps = store.db().list_checkpoints(&sid).await?;
        if let Some(card) = card
            && cps.iter().any(|cp| {
                cp.card_id.as_ref().map(flow_contracts::CardId::as_str) == card["id"].as_str()
                    && cp.state == flow_contracts::CardExecutionState::Running
                    && cp.run_id.is_some()
            })
        {
            running = card["id"].as_str().map(str::to_owned);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let card_id = running.ok_or("K-1 never ran")?;
    let target = format!("{uri}/cards/{card_id}?confirm_delete_commits=true");
    let (status, body) = send(&d, Method::DELETE, &target, Value::Null).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("card_running"), "{body}");
    git(&ws, &["rev-parse", "--verify", &k1])?;
    d.shutdown().await;
    Ok(())
}

/// UNDO-02: K-1 and K-2 are delivered one by one (fast-forwards), in round 1 of 3. The preview changes nothing;
/// each refusal answers 409 with its code and changes nothing; a take-back keeps its revert on
/// the record, reverts `main` and the session branch, marks the card and is logged once; a
/// second one is refused. A stop between the target's revert and the session branch's (so
/// before the record was kept) is reconciled once at the next start: the session branch gets
/// its revert then. Cards that are not taken back are refused; one (its old branch deleted),
/// then the other, go back to Backlog. Each reopens the completed session for a round it has
/// left, in which the card redoes the same lines and is delivered again: its work is on `main`
/// and the status bar counts it delivered; the round limit stays 3 (EPC009-FIX).
#[cfg(unix)]
#[tokio::test]
async fn take_back_preview_refusals_record_restart_and_requeue() -> TestResult {
    take_back_requeue_scenario().await
}

/// The same scenario on a thread with three quarters of a default thread's stack (1.5 MiB of
/// 2), the session driver a task on its current-thread runtime: the deepest call chain the
/// driver is known to take (a route's take back, requeue, reopen, `exec`, start of a run) keeps
/// room in a debug build (WORK-10; it needed about 1.44 MiB when written).
#[cfg(unix)]
#[test]
fn take_back_requeue_fits_in_three_quarters_of_a_thread_stack() -> TestResult {
    let worker =
        std::thread::Builder::new()
            .stack_size(3 << 19)
            .spawn(|| -> Result<(), String> {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                runtime
                    .block_on(take_back_requeue_scenario())
                    .map_err(|e| e.to_string())
            })?;
    match worker.join() {
        Ok(result) => Ok(result?),
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[cfg(unix)]
async fn take_back_requeue_scenario() -> TestResult {
    use flow_contracts::{EventFilter, EventPayload, EventStore as _, SessionEvent};
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = cards_daemon(&root, &ws, "echo one > one.txt").await?;
    let extra =
        json!({"flow_id": "flw_cards", "delivery_policy": "AfterEachCard", "max_rounds": 3});
    let done = completed_session(&d, &project, extra).await?;
    let sid = SessionId::new(done["id"].as_str().ok_or("no id")?);
    let uri = format!("/api/sessions/{sid}");
    let card = |s: &Value, code: &str| {
        (s["cards"].as_array().into_iter().flatten())
            .find(|c| c["code"] == code)
            .cloned()
            .unwrap_or_default()
    };
    let (k1, k2) = (
        card(&done, "K-1")["id"].clone(),
        card(&done, "K-2")["id"].clone(),
    );
    let (_, records) = send(&d, Method::GET, &format!("{uri}/deliveries"), Value::Null).await?;
    let of = |id: &Value| {
        (records.as_array().into_iter().flatten())
            .find(|r| r["cards"] == json!([id]))
            .map(|r| r["delivery_id"].as_str().unwrap_or_default().to_owned())
            .ok_or(format!("no delivery of {id} alone: {records}"))
    };
    let (d1, d2) = (of(&k1)?, of(&k2)?);
    let snapshot = || -> TestResult<String> {
        let refs = git(&ws, &["for-each-ref", "--format=%(refname) %(objectname)"])?;
        let status = git(&ws, &["status", "--porcelain", "--ignored"])?;
        Ok(format!(
            "{refs}\n{status}\n{}",
            std::fs::read_to_string(ws.join("one.txt"))?
        ))
    };
    let taken = |n: &str| format!("{uri}/deliveries/{n}/take-back");

    let before = snapshot()?;
    let (status, preview) = send(
        &d,
        Method::POST,
        &format!("{}/preview", taken(&d1)),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (status, &preview["cards"]),
        (StatusCode::OK, &json!([k1])),
        "{preview}"
    );
    assert!(preview["blocked"].is_null(), "{preview}");
    let (status, _) = send(
        &d,
        Method::POST,
        &format!("{}/preview", taken("dlv_none")),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(snapshot()?, before);

    // (what is in the way of one.txt, committed or not, the refusal code, how it goes away)
    for (text, commit, code, undo) in [
        (
            "mine\n",
            false,
            "changes_in_the_way",
            &["checkout", "--", "one.txt"][..],
        ),
        (
            "later\n",
            true,
            "later_commits_conflict",
            &["reset", "-q", "--hard", "HEAD~1"],
        ),
    ] {
        std::fs::write(ws.join("one.txt"), text)?;
        if commit {
            git(&ws, &["commit", "-qam", "later"])?;
        }
        let before = snapshot()?;
        let (status, body) = send(&d, Method::POST, &taken(&d1), Value::Null).await?;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert!(body.to_string().contains(code), "{body}");
        assert_eq!(snapshot()?, before, "{code}");
        git(&ws, undo)?;
    }
    // A refused take-back is answered before anything is logged: no started take-back is left
    // for every later start to look up in Git again.
    let flow_daemon::WorkspaceLookup::Open(refused) = d.state().workspaces.lookup(&ws).await?
    else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let events = refused
        .db()
        .event_store()
        .replay(&filter, 0, 10_000)
        .await?;
    let started = (events.iter())
        .filter(|e| {
            matches!(
                &e.payload,
                EventPayload::Session(SessionEvent::DeliveryTakeBackStarted { .. })
            )
        })
        .count();
    assert_eq!(started, 0, "refusals log no started take-back");

    let (status, record) = send(&d, Method::POST, &taken(&d1), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{record}");
    let revert = git(&ws, &["rev-parse", "main"])?;
    assert_eq!(record["taken_back"]["revert_commit"], json!(revert));
    assert!(
        record["taken_back"]["taken_back_at_utc_ms"].is_i64(),
        "{record}"
    );
    assert!(!ws.join("one.txt").exists());
    let branch = flow_contracts::session_branch_name(&sid);
    assert_eq!(shown(&ws, &format!("{branch}:one.txt"))?, None);
    let (_, now) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(card(&now, "K-1")["taken_back_delivery_id"], json!(d1));
    let snap = || -> TestResult<String> {
        git(&ws, &["for-each-ref", "--format=%(refname) %(objectname)"])
    };
    let refs = snap()?;
    let (status, body) = send(&d, Method::POST, &taken(&d1), Value::Null).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("already_taken_back"), "{body}");
    assert_eq!(snap()?, refs);

    // The daemon stopped after the target's revert, before the session branch's, the record
    // and the event were kept: the next start finds the revert from `DeliveryTakeBackStarted`,
    // gives the session branch its revert, with the same shared base, and keeps both, once.
    let flow_daemon::WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let mut lost: flow_contracts::DeliveryRecord = serde_json::from_value(record.clone())?;
    lost.taken_back = None;
    store.db().save_delivery(&lost).await?;
    let gone = "DELETE FROM events WHERE kind = 'session.delivery_taken_back'";
    sqlx::query(gone).execute(store.db().pool()).await?;
    let session_revert = git(&ws, &["rev-parse", &branch])?;
    let before_revert = git(&ws, &["rev-parse", &format!("{session_revert}^1")])?;
    let full = format!("refs/heads/{branch}");
    git(&ws, &["update-ref", &full, &before_revert, &session_revert])?;
    assert_eq!(
        shown(&ws, &format!("{branch}:one.txt"))?.as_deref(),
        Some("one")
    );
    d.shutdown().await;

    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let hermes = Arc::new(FakeHermes(root.join("hermes")));
    let d = start_daemon_with_detector(support::accepted(config), hermes).await?;
    let requeue = format!("{uri}/cards/requeue-taken-back");
    let (status, body) = send(&d, Method::POST, &requeue, json!({"card_ids": [k2]})).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.to_string().contains("not_taken_back") && body.to_string().contains("K-2"),
        "{body}"
    );
    assert_eq!(shown(&ws, &format!("{branch}:one.txt"))?, None);
    let redone = git(&ws, &["rev-parse", &branch])?;
    assert_ne!(redone, session_revert);
    let parents = git(&ws, &["log", "-1", "--format=%P", &redone])?;
    let base = git(&ws, &["rev-parse", &format!("{revert}^2")])?;
    assert_eq!(parents, format!("{before_revert} {base}"));
    let (status, body) = send(&d, Method::POST, &taken(&d2), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let flow_daemon::WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    let logged = (events.iter())
        .filter(|e| matches!(&e.payload, EventPayload::Session(SessionEvent::DeliveryTakenBack { delivery_id, .. }) if delivery_id.as_str() == d1))
        .count();
    assert_eq!(logged, 1, "kept again exactly once");
    let marked = store.db().list_session_deliveries(&sid).await?;
    assert!(marked.iter().all(|r| r.taken_back.is_some()), "{marked:?}");
    let reverts = marked.iter().filter_map(|r| r.taken_back.as_ref());
    assert!(
        reverts
            .map(|m| m.revert_commit.as_str())
            .any(|c| c == revert)
    );

    // K-1 goes back alone: its old branch is deleted, and the completed session is reopened
    // for one round in which K-1 redoes `one.txt` on a fresh branch and is delivered again.
    let old = flow_contracts::card_branch_name(&sid, "K-1").ok_or("no name")?;
    let old_head = git(&ws, &["rev-parse", &old])?;
    let (status, one) = send(&d, Method::POST, &requeue, json!({"card_ids": [k1]})).await?;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert!(
        card(&one, "K-1")["taken_back_delivery_id"].is_null(),
        "{one}"
    );
    assert_ne!(card(&one, "K-1")["column"], json!("Done"), "{one}");
    assert_eq!(
        (
            &card(&one, "K-2")["column"],
            card(&one, "K-2")["taken_back_delivery_id"].is_string()
        ),
        (&json!("Done"), true)
    );
    assert!(!snap()?.contains(&format!("refs/heads/{old} {old_head}")));
    let status_uri = format!("{uri}/delivery-status");
    redelivered(&d, &uri, &status_uri, &[&k1]).await?;
    assert_eq!(shown(&ws, "main:one.txt")?.as_deref(), Some("one"));
    assert_eq!(shown(&ws, "main:two.txt")?, None);
    let (status, all) = send(&d, Method::POST, &requeue, json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{all}");
    redelivered(&d, &uri, &status_uri, &[&k1, &k2]).await?;
    assert_eq!(shown(&ws, "main:one.txt")?.as_deref(), Some("one"));
    assert_eq!(shown(&ws, "main:two.txt")?.as_deref(), Some("two"));
    // Each ran in a round the session had left: its limit of 3 was never raised.
    let (_, after) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(after["launch_snapshot"]["max_rounds"], json!(3), "{after}");
    assert_eq!(after["current_round"], json!(3), "{after}");
    d.shutdown().await;
    Ok(())
}

/// Waits until the session at `uri` has completed and its status bar (`status_uri`) counts
/// every one of `cards` delivered.
#[cfg(unix)]
async fn redelivered(
    d: &RunningDaemon,
    uri: &str,
    status_uri: &str,
    cards: &[&Value],
) -> TestResult {
    let mut last = Value::Null;
    for _ in 0..300 {
        let (_, session) = send(d, Method::GET, uri, Value::Null).await?;
        let (_, bar) = send(d, Method::GET, status_uri, Value::Null).await?;
        let delivered = bar[0]["delivered"].as_array().cloned().unwrap_or_default();
        if session["status"] == "Completed" && cards.iter().all(|c| delivered.contains(c)) {
            return Ok(());
        }
        last = json!({"status": session["status"], "bar": bar});
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    Err(format!("not delivered again: {last}").into())
}

/// UNDO-02: while K-2 runs, taking K-1's delivery back is refused `session_busy` and changes
/// nothing. At the gate before `check` it is taken back and K-1 put back; the next round runs
/// K-1 on a fresh branch from the session's head, so its work is on the session branch again.
/// EPC009-FIX: `main` moved after the session started, so K-1's delivery was a merge; the
/// timing turned `Manual` before K-2 was done, so K-2 was never delivered. Delivering after
/// the take-back brings K-1's redone work and K-2's, and keeps the user's commits on `main`.
#[cfg(unix)]
#[tokio::test]
async fn take_back_waits_for_runs_and_a_requeued_card_reruns_on_a_fresh_branch() -> TestResult {
    use flow_contracts::{EventFilter, EventPayload, EventStore as _, SessionEvent};
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    // K-2 runs until the test lets it end (`go`, at most 60 s): it is still running, and has
    // published nothing, at the take-back refused below however loaded the machine is.
    let go = root.join("go");
    let k2 = format!(
        "i=0; while [ ! -f '{}' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; echo two > two.txt",
        go.display()
    );
    let k1 = "sleep 2; echo one > one.txt";
    let (d, project) = cards_daemon_with(&root, &ws, (k1, &k2), true).await?;
    let folder = &project["linked_folders"][0]["id"];
    let req = json!({"project_id": project["id"], "flow_id": "flw_cards", "title": "s", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "delivery_policy": "AfterEachCard", "max_rounds": 2,
        "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    let (status, session) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let sid = SessionId::new(session["id"].as_str().ok_or("no id")?);
    let uri = format!("/api/sessions/{sid}");
    let branch = flow_contracts::session_branch_name(&sid);
    // The user commits on `main` once the session branch exists: K-1's delivery merges it in,
    // as one squash commit on `main`.
    let full = format!("refs/heads/{branch}");
    for _ in 0..300 {
        if shown(&ws, &full)?.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    std::fs::write(ws.join("early.txt"), "early\n")?;
    git(&ws, &["add", "early.txt"])?;
    git(&ws, &["commit", "-qm", "user work before the delivery"])?;
    let mut d1 = None;
    for _ in 0..300 {
        let (_, records) = send(&d, Method::GET, &format!("{uri}/deliveries"), Value::Null).await?;
        d1 = (records.as_array().into_iter().flatten())
            .find_map(|r| Some((r["delivery_id"].as_str()?, r["delivered_head"].as_str()?)))
            .map(|(id, head)| (id.to_owned(), head.to_owned()));
        if d1.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (d1, merge) = d1.ok_or("K-1 was never delivered")?;
    // K-2 still runs: from now on nothing is delivered unless asked.
    let (status, body) = send(
        &d,
        Method::PATCH,
        &uri,
        json!({"delivery_policy": "Manual"}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let parents = git(&ws, &["log", "-1", "--format=%P", &merge])?;
    assert_eq!(
        parents.split(' ').count(),
        1,
        "a squash delivery: {parents}"
    );
    let message = git(&ws, &["log", "-1", "--format=%B", &merge])?;
    assert!(
        message.contains(&format!("Prometheon-Session: {sid}")),
        "{message}"
    );
    assert!(!message.contains("Checkpoint:"), "{message}");
    let taken = format!("{uri}/deliveries/{d1}/take-back");
    let snapshot = || -> TestResult<String> {
        let refs = git(&ws, &["for-each-ref", "--format=%(refname) %(objectname)"])?;
        Ok(format!(
            "{refs}\n{}",
            git(&ws, &["status", "--porcelain", "--ignored"])?
        ))
    };
    let before = snapshot()?;
    let (status, body) = send(&d, Method::POST, &taken, Value::Null).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("session_busy"), "{body}");
    assert_eq!(snapshot()?, before);
    let (_, records) = send(&d, Method::GET, &format!("{uri}/deliveries"), Value::Null).await?;
    assert!(!records.to_string().contains("taken_back"), "{records}");
    let (_, now) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert!(!now.to_string().contains("taken_back_delivery_id"), "{now}");
    let flow_daemon::WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let taken_back = |e: &flow_contracts::StoredEvent| {
        matches!(
            e.payload,
            EventPayload::Session(SessionEvent::DeliveryTakenBack { .. })
        )
    };
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    assert!(!events.iter().any(taken_back));
    std::fs::write(&go, "")?;

    // At the gate before `check` nothing runs: K-1's delivery is taken back and K-1 put back.
    let mut gate = None;
    for _ in 0..300 {
        let (_, items) = send(&d, Method::GET, "/api/attention", Value::Null).await?;
        gate = (items["items"].as_array().into_iter().flatten())
            .find(|i| i["session_id"] == json!(sid) && i["gate"].is_object())
            .map(|i| i["gate"].clone());
        if gate.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let gate = gate.ok_or("check never waited")?;
    let (_, records) = send(&d, Method::GET, &format!("{uri}/deliveries"), Value::Null).await?;
    assert_eq!(
        records.as_array().map(Vec::len),
        Some(1),
        "K-2 is not delivered: {records}"
    );
    // The user's own commit after the delivery, then the take-back.
    std::fs::write(ws.join("late.txt"), "late\n")?;
    git(&ws, &["add", "late.txt"])?;
    git(&ws, &["commit", "-qm", "user work after the delivery"])?;
    let (status, body) = send(&d, Method::POST, &taken, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(shown(&ws, &format!("{branch}:one.txt"))?, None);
    assert_eq!(shown(&ws, "main:one.txt")?, None);
    let (_, now) = send(&d, Method::GET, &uri, Value::Null).await?;
    let k1 = (now["cards"].as_array().into_iter().flatten())
        .find(|c| c["code"] == "K-1")
        .map(|c| c["id"].clone())
        .ok_or("no K-1")?;
    let requeue = format!("{uri}/cards/requeue-taken-back");
    let (status, body) = send(&d, Method::POST, &requeue, json!({"card_ids": [k1]})).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let head = git(&ws, &["rev-parse", &branch])?;
    let gate_id = gate["gate_id"].as_str().ok_or("no gate id")?;
    let approve = json!({"expected_version": 1, "decision": {"decision": "approve"}});
    let decide = format!("{uri}/gates/{gate_id}/decide");
    let (status, body) = send(&d, Method::POST, &decide, approve).await?;
    assert!(status.is_success(), "{body}");

    // The next round: K-1's work is merged again from a branch made from the session's head.
    let k1_branch = flow_contracts::card_branch_name(&sid, "K-1").ok_or("no name")?;
    let mut back = None;
    for _ in 0..300 {
        back = shown(&ws, &format!("{branch}:one.txt"))?;
        if back.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(back.as_deref(), Some("one"));
    let parent = git(&ws, &["rev-parse", &format!("{k1_branch}^")])?;
    git(&ws, &["merge-base", "--is-ancestor", &head, &parent])?;

    // Delivered now: K-1's redone work and K-2's reach `main`, the user's commits stay.
    let k2_id = (now["cards"].as_array().into_iter().flatten())
        .find(|c| c["code"] == "K-2")
        .map(|c| c["id"].clone())
        .ok_or("no K-2")?;
    for _ in 0..300 {
        let (_, now) = send(&d, Method::GET, &uri, Value::Null).await?;
        let k = (now["cards"].as_array().into_iter().flatten()).find(|c| c["code"] == "K-1");
        if k.is_some_and(|c| c["column"] == "Done") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (status, body) = send(&d, Method::POST, &format!("{uri}/deliver"), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    for (path, text) in [
        ("one.txt", "one"),
        ("two.txt", "two"),
        ("early.txt", "early"),
        ("late.txt", "late"),
    ] {
        assert_eq!(
            shown(&ws, &format!("main:{path}"))?.as_deref(),
            Some(text),
            "{path}"
        );
    }
    let (_, bar) = send(
        &d,
        Method::GET,
        &format!("{uri}/delivery-status"),
        Value::Null,
    )
    .await?;
    let delivered = bar[0]["delivered"].as_array().cloned().unwrap_or_default();
    assert!(
        delivered.contains(&k1) && delivered.contains(&k2_id),
        "{bar}"
    );
    d.shutdown().await;
    Ok(())
}

/// EPC009-FIX: a completed session that used all its rounds (one) cannot redo taken-back cards:
/// Back to Backlog answers `no_round_left` before any Git work, and nothing changes.
#[cfg(unix)]
#[tokio::test]
async fn back_to_backlog_with_no_round_left_is_refused_and_changes_nothing() -> TestResult {
    use flow_contracts::{EventFilter, EventPayload, EventStore as _, SessionEvent};
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = cards_daemon(&root, &ws, "echo one > one.txt").await?;
    let extra = json!({"flow_id": "flw_cards", "delivery_policy": "AfterEachCard"});
    let done = completed_session(&d, &project, extra).await?;
    let sid = SessionId::new(done["id"].as_str().ok_or("no id")?);
    let uri = format!("/api/sessions/{sid}");
    let (_, records) = send(&d, Method::GET, &format!("{uri}/deliveries"), Value::Null).await?;
    let d1 = records[0]["delivery_id"].as_str().ok_or("no delivery")?;
    let taken = format!("{uri}/deliveries/{d1}/take-back");
    let (status, body) = send(&d, Method::POST, &taken, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, before) = send(&d, Method::GET, &uri, Value::Null).await?;
    let refs = git(&ws, &["for-each-ref", "--format=%(refname) %(objectname)"])?;

    let requeue = format!("{uri}/cards/requeue-taken-back");
    let (status, body) = send(&d, Method::POST, &requeue, json!({})).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("no_round_left"), "{body}");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let (_, after) = send(&d, Method::GET, &uri, Value::Null).await?;
    let view = |s: &Value| {
        let cards: Vec<Value> = (s["cards"].as_array().into_iter().flatten())
            .map(|c| {
                json!([
                    c["code"],
                    c["column"],
                    c["taken_back_delivery_id"],
                    c["branch_name"]
                ])
            })
            .collect();
        json!([
            s["status"],
            s["current_round"],
            s["launch_snapshot"]["max_rounds"],
            cards
        ])
    };
    assert_eq!(view(&after), view(&before));
    assert_eq!(after["status"], json!("Completed"));
    let refs_after = git(&ws, &["for-each-ref", "--format=%(refname) %(objectname)"])?;
    assert_eq!(refs_after, refs);
    let flow_daemon::WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let events = store.db().event_store().replay(&filter, 0, 10_000).await?;
    let reopened = (events.iter()).any(|e| {
        matches!(
            e.payload,
            EventPayload::Session(SessionEvent::SessionReopened { .. })
        )
    });
    assert!(!reopened);
    d.shutdown().await;
    Ok(())
}

/// EPC009-FIX: a delivered session's branch that is gone (deleted by the person; tidy-up keeps a
/// squashed one). The delivery is still taken back, on `main` alone, with a note on the turn; its
/// cards cannot go back to the Backlog (`session_branch_gone`), and nothing else changes.
#[cfg(unix)]
#[tokio::test]
async fn a_tidied_away_session_branch_takes_back_on_the_target_alone() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = cards_daemon(&root, &ws, "echo one > one.txt").await?;
    let pid = project["id"].as_str().ok_or("no id")?;
    let patch = json!({"settings": {"tidy_up": true}});
    let (status, body) = send(&d, Method::PATCH, &format!("/api/projects/{pid}"), patch).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let extra = json!({"flow_id": "flw_cards", "delivery_policy": "Manual", "max_rounds": 2});
    let done = completed_session(&d, &project, extra).await?;
    let sid = SessionId::new(done["id"].as_str().ok_or("no id")?);
    let uri = format!("/api/sessions/{sid}");
    let (status, body) = send(&d, Method::POST, &format!("{uri}/deliver"), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(shown(&ws, "main:one.txt")?.as_deref(), Some("one"));
    // A squash leaves the session branch's history on it: tidy-up keeps it. The person
    // deletes it here.
    let branch = flow_contracts::session_branch_name(&sid);
    assert!(
        shown(&ws, &format!("refs/heads/{branch}"))?.is_some(),
        "kept"
    );
    git(&ws, &["branch", "-q", "-D", &branch])?;

    let (_, records) = send(&d, Method::GET, &format!("{uri}/deliveries"), Value::Null).await?;
    let d1 = records[0]["delivery_id"].as_str().ok_or("no delivery")?;
    let (status, record) = send(
        &d,
        Method::POST,
        &format!("{uri}/deliveries/{d1}/take-back"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{record}");
    let revert = git(&ws, &["rev-parse", "main"])?;
    assert_eq!(record["taken_back"]["revert_commit"], json!(revert));
    assert_eq!(shown(&ws, "main:one.txt")?, None);
    assert_eq!(shown(&ws, "main:two.txt")?, None);
    assert_eq!(git(&ws, &["status", "--porcelain"])?, "");
    let (_, now) = send(&d, Method::GET, &uri, Value::Null).await?;
    let said = (now["turns"].as_array().into_iter().flatten())
        .flat_map(|t| t["activity"].as_array().into_iter().flatten())
        .filter_map(|a| a["text"].as_str())
        .any(|text| text.contains("was tidied away"));
    assert!(said, "{now}");

    let refs = git(&ws, &["for-each-ref", "--format=%(refname) %(objectname)"])?;
    let requeue = format!("{uri}/cards/requeue-taken-back");
    let (status, body) = send(&d, Method::POST, &requeue, json!({})).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.to_string().contains("session_branch_gone"), "{body}");
    let (_, after) = send(&d, Method::GET, &uri, Value::Null).await?;
    let taken = (after["cards"].as_array().into_iter().flatten())
        .filter(|c| c["column"] == "Done" && c["taken_back_delivery_id"].is_string())
        .count();
    assert_eq!(taken, 2, "{after}");
    let refs_after = git(&ws, &["for-each-ref", "--format=%(refname) %(objectname)"])?;
    assert_eq!(refs_after, refs);
    d.shutdown().await;
    Ok(())
}

/// DELIVERY-07: the delivery status bar's read. Under `Manual` the session's two Done cards
/// wait for the user; after Deliver now they are delivered and nothing waits. An unknown
/// session is 404.
#[cfg(unix)]
#[tokio::test]
async fn delivery_status_counts_cards_and_says_why_they_wait() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = cards_daemon(&root, &ws, "echo one > one.txt").await?;
    let extra = json!({"flow_id": "flw_cards", "delivery_policy": "Manual"});
    let done = completed_session(&d, &project, extra).await?;
    let uri = format!("/api/sessions/{}", done["id"].as_str().ok_or("no id")?);
    let folder = &project["linked_folders"][0]["id"];
    let status_uri = format!("{uri}/delivery-status");
    let (status, before) = send(&d, Method::GET, &status_uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before[0]["folder_id"], *folder, "{before}");
    assert_eq!(before[0]["undelivered"].as_array().map(Vec::len), Some(2));
    assert_eq!(before[0]["delivered"], json!([]));
    assert_eq!(before[0]["waiting"], json!({"wait": "you"}));

    let (status, body) = send(&d, Method::POST, &format!("{uri}/deliver"), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, after) = send(&d, Method::GET, &status_uri, Value::Null).await?;
    assert_eq!(after[0]["delivered"].as_array().map(Vec::len), Some(2));
    assert_eq!(after[0]["undelivered"], json!([]));
    assert!(after[0].get("waiting").is_none(), "{after}");

    let missing = "/api/sessions/ses_missing/delivery-status";
    let (status, _) = send(&d, Method::GET, missing, Value::Null).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    d.shutdown().await;
    Ok(())
}

/// A timing change reaches the session's driver: under `Manual` the two Done cards wait for the
/// user; switching the completed session to `AfterEachCard`, or to `AfterFinalTurn` (due because
/// the session has completed), delivers them without Deliver now, and the status bar's read and
/// the driver agree that nothing waits any more.
#[cfg(unix)]
#[tokio::test]
async fn a_new_timing_delivers_the_cards_it_makes_due() -> TestResult {
    for timing in ["AfterEachCard", "AfterFinalTurn"] {
        new_timing_delivers(timing).await?;
    }
    Ok(())
}

#[cfg(unix)]
async fn new_timing_delivers(timing: &str) -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    repo(&ws)?;
    let (d, project) = cards_daemon(&root, &ws, "echo one > one.txt").await?;
    let extra = json!({"flow_id": "flw_cards", "delivery_policy": "Manual"});
    let done = completed_session(&d, &project, extra).await?;
    let uri = format!("/api/sessions/{}", done["id"].as_str().ok_or("no id")?);
    let status_uri = format!("{uri}/delivery-status");
    let (_, before) = send(&d, Method::GET, &status_uri, Value::Null).await?;
    assert_eq!(before[0]["waiting"], json!({"wait": "you"}), "{before}");

    let patch = json!({"delivery_policy": timing});
    let (status, body) = send(&d, Method::PATCH, &uri, patch).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut after = Value::Null;
    for _ in 0..100 {
        after = send(&d, Method::GET, &status_uri, Value::Null).await?.1;
        if after[0]["delivered"].as_array().map(Vec::len) == Some(2) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let delivered = after[0]["delivered"].as_array().map(Vec::len);
    assert_eq!(delivered, Some(2), "{timing}: {after}");
    assert_eq!(after[0]["undelivered"], json!([]), "{timing}: {after}");
    assert!(after[0].get("waiting").is_none(), "{timing}: {after}");
    d.shutdown().await;
    Ok(())
}

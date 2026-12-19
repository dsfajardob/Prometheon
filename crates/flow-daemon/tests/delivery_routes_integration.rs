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
    let agent = flow_contracts::CreateAgentProfileRequest {
        project_id: None,
        name: "writer".to_owned(),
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
        },
        output_contract: flow_contracts::OutputContract::Text {
            expected_files: vec!["notes.md".to_owned()],
        },
        budgets: flow_contracts::InvocationBudgets {
            timeout_secs: std::num::NonZeroU32::MIN.saturating_add(29),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let agent = serde_json::to_value(agent)?;
    let (status, agent) = send(&d, Method::POST, "/api/agents", agent).await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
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

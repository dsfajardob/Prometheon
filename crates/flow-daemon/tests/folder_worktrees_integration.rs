#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! fix/folder-worktrees: every writable Git folder a run touches gets a run worktree of its own
//! under the workspace's `.prometheon/worktrees/`, named in the prompt by that path; its work
//! goes on that folder's session branch (a session) or result branch (a plain run), never into
//! the user's checkout; a flow step hands back the head of each folder its child changed; a
//! writable folder without Git runs in place, one run at a time; Stop and delete remove the
//! extra worktrees. fix/folder-worktrees-2: a folder of the workspace's own checkout is reached
//! inside the node's worktree and a linked worktree of its repository gets one of its own; code
//! nodes that write code use them too; a run that asks keeps its work in every folder; a rebuilt
//! driver knows where each folder's branch stood. Real git with a sandboxed global config; only
//! fake CLIs run.

mod support;

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, FlowEngineBackend as _, HarnessDetection, RunDetailsResponse, RunId,
    RunStatus, SessionId, session_branch_name,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, start_daemon_with_detector, workspace_stores::WorkspaceLookup,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Detects Hermes and Claude Code at the given scripts, and Antigravity at `agy` beside the
/// first: fake CLIs.
struct FakeClis(PathBuf, PathBuf);

#[async_trait::async_trait]
impl CliProviderDetector for FakeClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let found = |id: &str, path: &PathBuf| HarnessDetection {
            harness_id: flow_contracts::HarnessId::new(id),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(path.clone()),
            login: flow_contracts::LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        };
        let agy = self.0.with_file_name("agy");
        vec![
            found("Hermes", &self.0),
            found("ClaudeCode", &self.1),
            found("Antigravity", &agy),
        ]
    }
}

/// The fake Claude Code (`tests/fixtures/fake-cli-provider.mjs`): its first call that names a
/// `site` folder writes `pre.md` there and then asks the person a question.
const CLAUDE: &str = r#"#!/bin/sh
input=$(cat)
site=$(printf '%s\n' "$* $input" | sed -n "s/.*\*\*site\*\* (\`\([^\`]*\)\`).*/\1/p" | head -n 1)
if [ -n "$site" ] && [ ! -f 'ROOT/asked' ]; then
  touch 'ROOT/asked'
  export FAKE_CLI_PRE_ASK_FILE="$site/pre.md" FAKE_CLI_PRE_ASK_CONTENT='pre'
  export FAKE_CLI_ASK_USER_JSON='{"questions":[{"question":"Which engine?","why":"It decides the schema.","choices":["A","B"],"default_answer":"A"}]}'
fi
printf '%s' "$input" | node 'FIXTURE' --provider claude "$@"
"#;

/// The fake Antigravity: as agy, which is told to leave Git to the app (its sandbox cannot run
/// git in a run's worktree), it keeps its arguments, writes `page.html` where it runs, commits
/// nothing and ends with agy's `result` line. Its probes (`usage`, `models`) print nothing.
const AGY: &str = r#"#!/bin/sh
case "$1" in usage|models|--version) exit 0 ;; esac
printf '%s\n' "$*" >> 'ROOT/agy-args.txt'
echo '<h1>Notes</h1>' > page.html
printf '%s\n' '{"event":"init","conversation_id":"ses_fake_agy"}'
printf '%s\n' '{"event":"result","result":{"conversation_id":"ses_fake_agy","status":"SUCCESS","response":"The page is in page.html.","num_turns":1,"usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15}}}'
"#;

/// The fake CLI: it keeps its arguments, waits (at most a minute) while `ROOT/hold` is there,
/// takes a turn in the folder its prompt names `notes` (an overlap is logged), writes
/// `launch.md` into the folder its prompt names `site` and `game.txt` where it runs.
const SCRIPT: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> 'ROOT/args.txt'
named() { printf '%s\n' "$*" | sed -n "s/.*\*\*$1\*\* (\`\([^\`]*\)\`).*/\1/p" | head -n 1; }
site=$(named site "$*")
notes=$(named notes "$*")
i=0
while [ -f 'ROOT/hold' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done
if [ -n "$notes" ]; then
  [ -f "$notes/busy" ] && echo overlap >> 'ROOT/log'
  touch "$notes/busy"; sleep 1; rm -f "$notes/busy"; echo ran >> 'ROOT/log'
  echo x >> "$notes/out.txt"
fi
if [ -n "$site" ]; then echo launch > "$site/launch.md"; fi
echo game > game.txt
echo done
"#;

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    assert!(out.status.success(), "git {args:?}: {out:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// The output of a Git command that may fail (`None`).
fn try_git(dir: &Path, args: &[&str]) -> TestResult<Option<String>> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()?;
    let text = String::from_utf8(out.stdout)?.trim().to_owned();
    Ok(out.status.success().then_some(text))
}

/// The path the prompts in `args` name the folder `label` by.
fn shown_path(args: &str, label: &str) -> Option<String> {
    let (_, rest) = args.split_once(&format!("**{label}** (`"))?;
    Some(rest.split_once('`')?.0.to_owned())
}

/// A repository at `dir` with one commit on `main`.
fn repo(dir: &Path) -> TestResult {
    std::fs::create_dir_all(dir)?;
    git(dir, &["init", "-b", "main"])?;
    std::fs::write(dir.join("README.md"), "# Repo\n")?;
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-m", "init"])?;
    Ok(())
}

/// HEAD, the open branch, the status and the worktrees of the user's checkout.
fn checkout(dir: &Path) -> TestResult<Vec<String>> {
    let mut state = Vec::new();
    for args in [
        &["rev-parse", "HEAD"][..],
        &["symbolic-ref", "HEAD"],
        &["status", "--porcelain", "-uall"],
        &["worktree", "list", "--porcelain"],
    ] {
        state.push(git(dir, args)?);
    }
    Ok(state)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let response = d.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 22).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn wait_for(what: &str, mut done: impl AsyncFnMut() -> TestResult<bool>) -> TestResult {
    for _ in 0..600 {
        if done().await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("timed out waiting for {what}").into())
}

/// A flow of one step per `steps` entry; each link `(from, to)` hands `from`'s text on.
fn flow(id: &str, steps: Value, agents: Value, subflows: Value, links: &[(&str, &str)]) -> Value {
    let links: Vec<Value> = (links.iter().enumerate())
        .map(|(i, (from, to))| {
            json!({"id": format!("c{i}"), "from_node": from, "from_port": "out", "to_node": to,
            "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
        })
        .collect();
    json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": steps, "inputs": [], "loops": [], "agents": agents, "subflow_nodes": subflows,
        "connections": links,
    })
}

async fn save_flow(d: &RunningDaemon, config: Value) -> TestResult {
    let config: flow_contracts::FlowConfigFile = serde_json::from_value(config)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let graph = serde_json::to_value(graph)?;
    let (status, body) = send(d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(())
}

/// A global agent on the fake Hermes, or on `provider` with `model`; its id.
async fn agent(d: &RunningDaemon, name: &str, on: Option<(&str, &str)>) -> TestResult<Value> {
    agent_with(d, name, on, (false, flow_contracts::OutputContract::Any)).await
}

/// [`agent`] with a shell or not, returning `contract`.
async fn agent_with(
    d: &RunningDaemon,
    name: &str,
    on: Option<(&str, &str)>,
    (shell, contract): (bool, flow_contracts::OutputContract),
) -> TestResult<Value> {
    let (provider, model) = on.unwrap_or(("Hermes", "hermes-default"));
    let agent = flow_contracts::CreateAgentProfileRequest {
        project_id: None,
        name: name.to_owned(),
        role: "Writer".to_owned(),
        avatar_cas_hash: None,
        runtime: flow_contracts::AgentRuntimeConfig::CliHarness {
            provider: flow_contracts::HarnessId::from(provider),
            model: model.to_owned(),
            effort: None,
            system_prompt: String::new(),
            main_prompt: "Do the work.".to_owned(),
            tools: flow_contracts::ToolPermissions {
                read: true,
                edit: true,
                shell,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: contract,
        budgets: flow_contracts::InvocationBudgets {
            timeout_secs: std::num::NonZeroU32::MIN.saturating_add(89),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let (status, agent) =
        send(d, Method::POST, "/api/agents", serde_json::to_value(agent)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    Ok(agent["id"].clone())
}

/// A daemon over `root` with the fake CLIs, the flows `flw_one` (one step of one agent) and
/// `flw_top` (one flow step running `flw_one`), and a project over the repository `root/game`
/// that links each `(path, access)` of `links` at `root/<path>`, labelled by its last part; the
/// project as read back.
async fn setup(root: &Path, links: &[(&str, &str)]) -> TestResult<(RunningDaemon, Value)> {
    use std::os::unix::fs::PermissionsExt;
    let (cli, claude) = (root.join("hermes"), root.join("claude"));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fixture = std::fs::canonicalize(fixture.join("fake-cli-provider.mjs"))?;
    let shim = CLAUDE.replace("FIXTURE", &fixture.display().to_string());
    let agy = root.join("agy");
    for (path, text) in [(&cli, SCRIPT), (&claude, &shim), (&agy, AGY)] {
        std::fs::write(path, text.replace("ROOT", &root.display().to_string()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let found = Arc::new(FakeClis(cli, claude));
    let d = start_daemon_with_detector(support::accepted(config), found).await?;
    let worker = agent(&d, "worker", None).await?;
    let step = |id: &str| json!([{"id": id, "order_index": 1, "title": id, "description": "", "output_kind": "Any"}]);
    let one = json!([{"node_id": "build", "label": "build", "agent_id": worker, "turn_id": "work", "position": {"x": 1, "y": 0}}]);
    save_flow(
        &d,
        flow(
            "flw_one",
            step("work"),
            one,
            json!([]),
            &[("start", "build")],
        ),
    )
    .await?;
    let sub = json!([{"node_id": "sub", "label": "sub", "flow_id": "flw_one", "output_kind": "Any", "turn_id": "outer", "position": {"x": 1, "y": 0}}]);
    save_flow(
        &d,
        flow(
            "flw_top",
            step("outer"),
            json!([]),
            sub,
            &[("start", "sub")],
        ),
    )
    .await?;
    let game = root.join("game");
    let body = json!({"name": "P", "description": "", "root_path": game});
    let (status, project) = send(&d, Method::POST, "/api/projects", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let id = project["id"].as_str().ok_or("no project id")?.to_owned();
    for (path, access) in links {
        let label = path.rsplit('/').next().unwrap_or(path);
        let body = json!({"path": root.join(path), "label": label, "is_primary_output": false,
            "access": access, "description": ""});
        let uri = format!("/api/projects/{id}/folders");
        let (status, linked) = send(&d, Method::POST, &uri, body).await?;
        assert_eq!(status, StatusCode::CREATED, "{linked}");
    }
    let (_, project) = send(&d, Method::GET, &format!("/api/projects/{id}"), Value::Null).await?;
    Ok((d, project))
}

fn folder_id(project: &Value, label: &str) -> TestResult<String> {
    let folders = project["linked_folders"].as_array().ok_or("no folders")?;
    let found = folders.iter().find(|f| f["label"] == label);
    let id = found
        .and_then(|f| f["id"].as_str())
        .ok_or("no such folder")?;
    Ok(id.to_owned())
}

async fn start_session(d: &RunningDaemon, project: &Value, flow_id: &str) -> TestResult<SessionId> {
    let req = json!({"project_id": project["id"], "flow_id": flow_id, "title": "s",
        "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, s) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{s}");
    Ok(SessionId::new(s["id"].as_str().ok_or("no id")?))
}

async fn status_of(d: &RunningDaemon, sid: &SessionId) -> TestResult<Value> {
    let (_, s) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
    Ok(s["status"].clone())
}

async fn completed(d: &RunningDaemon, sid: &SessionId) -> TestResult {
    wait_for("the session to complete", async || {
        let (_, s) = send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
        assert!(
            !matches!(s["status"].as_str(), Some("Failed" | "Cancelled")),
            "{s}"
        );
        Ok(s["status"] == "Completed")
    })
    .await
}

/// The runs of the session's steps, in the order they started.
async fn session_runs(d: &RunningDaemon, ws: &Path, sid: &SessionId) -> TestResult<Vec<RunId>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let checkpoints = store.db().list_checkpoints(sid).await?;
    Ok(checkpoints.into_iter().filter_map(|c| c.run_id).collect())
}

async fn run(d: &RunningDaemon, run_id: &RunId) -> TestResult<RunDetailsResponse> {
    let (_, body) = send(d, Method::GET, &format!("/api/runs/{run_id}"), Value::Null).await?;
    Ok(serde_json::from_value(body)?)
}

/// The worktrees of the workspace's runs kept for another folder (`<node>@<folder>`).
fn folder_worktrees(game: &Path) -> Vec<PathBuf> {
    let runs = game.join(".prometheon/worktrees/runs");
    let dirs = std::fs::read_dir(runs).into_iter().flatten().flatten();
    let nodes = dirs.flat_map(|run| {
        std::fs::read_dir(run.path())
            .into_iter()
            .flatten()
            .flatten()
    });
    (nodes.map(|n| n.path()))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().contains('@'))
        })
        .collect()
}

#[tokio::test]
async fn a_session_works_on_another_writable_folder_in_its_run_worktree_never_in_the_checkout()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site, docs) = (root.join("game"), root.join("site"), root.join("docs"));
    repo(&game)?;
    repo(&site)?;
    std::fs::create_dir_all(&docs)?;
    let before = checkout(&site)?;
    let (d, project) = setup(&root, &[("site", "ReadWrite"), ("docs", "ReadOnly")]).await?;
    let sid = start_session(&d, &project, "flw_one").await?;
    completed(&d, &sid).await?;

    // The user's checkout of `site` is as it was: no file, the same HEAD and branch, no worktree.
    assert_eq!(checkout(&site)?, before);
    assert!(!site.join("launch.md").exists());
    let branch = session_branch_name(&sid);
    assert_eq!(
        git(&site, &["show", &format!("{branch}:launch.md")])?,
        "launch"
    );
    assert_eq!(
        git(&game, &["show", &format!("{branch}:game.txt")])?,
        "game"
    );
    assert_eq!(git(&game, &["status", "--porcelain", "-uall"])?, "");

    // The run lists its work in both folders.
    let runs = session_runs(&d, &game, &sid).await?;
    let run_id = runs.first().ok_or("no run")?;
    let details = run(&d, run_id).await?;
    let listed = details.result_branches.unwrap_or_default();
    let site_id = folder_id(&project, "site")?;
    assert!(listed.iter().any(|b| b.folder_id.is_none()), "{listed:?}");
    assert!(
        listed
            .iter()
            .any(|b| b.folder_id.as_deref() == Some(site_id.as_str())),
        "{listed:?}"
    );

    // The prompt names `site` by the run's worktree and `docs` by its own path, read only.
    let args = std::fs::read_to_string(root.join("args.txt"))?;
    let tree = game.join(format!(".prometheon/worktrees/runs/{run_id}/"));
    let shown = format!("**site** (`{}", tree.display());
    assert!(args.contains(&shown), "{args}");
    assert!(!args.contains(&format!("`{}`", site.display())), "{args}");
    assert!(
        args.contains(&format!("**docs** (`{}`) [ReadOnly]", docs.display())),
        "{args}"
    );
    assert!(folder_worktrees(&game).is_empty());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_flow_step_hands_back_the_head_of_each_folder_its_child_changed() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site) = (root.join("game"), root.join("site"));
    repo(&game)?;
    repo(&site)?;
    let before = checkout(&site)?;
    let (d, project) = setup(&root, &[("site", "ReadWrite")]).await?;
    let sid = start_session(&d, &project, "flw_top").await?;
    completed(&d, &sid).await?;

    // The parent's session branch of each folder holds what its child wrote there.
    let branch = session_branch_name(&sid);
    assert_eq!(
        git(&game, &["show", &format!("{branch}:game.txt")])?,
        "game"
    );
    assert_eq!(
        git(&site, &["show", &format!("{branch}:launch.md")])?,
        "launch"
    );
    let runs = session_runs(&d, &game, &sid).await?;
    let details = run(&d, runs.first().ok_or("no run")?).await?;
    let site_id = folder_id(&project, "site")?;
    let heads = (details.nodes.iter())
        .find_map(
            |n| match n.outputs.get(&flow_contracts::PortId::from("workspace")) {
                Some(flow_contracts::FlowValue::Workspace(snap)) => snap.folder_heads.clone(),
                Some(_) | None => None,
            },
        )
        .ok_or("the step handed back no folder heads")?;
    let site_head = git(&site, &["rev-parse", &branch])?;
    assert_eq!(heads.get(&site_id), Some(&site_head), "{heads:?}");
    assert_eq!(checkout(&site)?, before);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_writable_folder_without_git_runs_in_place_one_run_at_a_time() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site, notes) = (root.join("game"), root.join("site"), root.join("notes"));
    repo(&game)?;
    repo(&site)?;
    std::fs::create_dir_all(&notes)?;
    let before = checkout(&site)?;
    let (d, project) = setup(&root, &[("site", "ReadWrite"), ("notes", "ReadWrite")]).await?;
    let mut started = Vec::new();
    for _ in 0..2 {
        let body = json!({"project_id": project["id"]});
        let (status, run) = send(&d, Method::POST, "/api/flows/flw_one/runs", body).await?;
        assert!(status.is_success(), "{run}");
        started.push(RunId::new(run["run_id"].as_str().ok_or("no run id")?));
    }
    let mut ended = Vec::new();
    for run_id in &started {
        wait_for("the run to end", async || {
            Ok(!matches!(
                run(&d, run_id).await?.summary.status,
                RunStatus::Queued | RunStatus::Running
            ))
        })
        .await?;
        ended.push(run(&d, run_id).await?);
    }

    // Both ran in `notes` itself, never at once, and the prompt said so.
    assert_eq!(std::fs::read_to_string(root.join("log"))?, "ran\nran\n");
    assert_eq!(std::fs::read_to_string(notes.join("out.txt"))?, "x\nx\n");
    let args = std::fs::read_to_string(root.join("args.txt"))?;
    let named = format!(
        "**notes** (`{}`) [ReadWrite] (not a Git repository",
        notes.display()
    );
    assert!(args.contains(&named), "{args}");

    // Each plain run published its work in `site` on a branch of its own there, listed with
    // the folder; the user's checkout of `site` is as it was.
    let site_id = folder_id(&project, "site")?;
    for details in ended {
        assert_eq!(details.summary.status, RunStatus::Succeeded, "{details:?}");
        let listed = details.result_branches.unwrap_or_default();
        let in_site = (listed.iter())
            .find(|b| b.folder_id.as_deref() == Some(site_id.as_str()))
            .ok_or("no branch in site")?;
        let short: String = details.summary.run_id.as_str().chars().take(8).collect();
        assert_eq!(in_site.branch, format!("prometheon/run-{short}/site"));
        assert_eq!(
            git(&site, &["show", &format!("{}:launch.md", in_site.branch)])?,
            "launch"
        );
        assert!(listed.iter().any(|b| b.folder_id.is_none()), "{listed:?}");
    }
    assert_eq!(checkout(&site)?, before);
    assert!(!site.join("launch.md").exists());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn cancel_and_delete_remove_the_worktrees_of_the_other_folders() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site) = (root.join("game"), root.join("site"));
    repo(&game)?;
    repo(&site)?;
    let before = checkout(&site)?;
    std::fs::write(root.join("hold"), "")?;
    let (d, project) = setup(&root, &[("site", "ReadWrite")]).await?;
    for verb in ["cancel", "delete"] {
        let sid = start_session(&d, &project, "flw_one").await?;
        wait_for("the site worktree", async || {
            Ok(!folder_worktrees(&game).is_empty())
        })
        .await?;
        assert_ne!(
            checkout(&site)?,
            before,
            "the run's worktree is listed in site"
        );
        if verb == "cancel" {
            let uri = format!("/api/sessions/{sid}/cancel");
            let (status, body) = send(&d, Method::POST, &uri, json!({})).await?;
            assert!(status.is_success(), "{body}");
            assert_eq!(status_of(&d, &sid).await?, "Cancelled");
        } else {
            let uri = format!("/api/sessions/{sid}");
            let (status, body) = send(&d, Method::DELETE, &uri, Value::Null).await?;
            assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        }
        wait_for("the worktrees to go", async || {
            Ok(folder_worktrees(&game).is_empty() && checkout(&site)? == before)
        })
        .await?;
    }
    d.shutdown().await;
    Ok(())
}

/// A plain run of `flow_id` in `project`, waited for until it ends.
async fn plain_run(
    d: &RunningDaemon,
    project: &Value,
    flow_id: &str,
) -> TestResult<RunDetailsResponse> {
    let body = json!({"project_id": project["id"]});
    let uri = format!("/api/flows/{flow_id}/runs");
    let (status, started) = send(d, Method::POST, &uri, body).await?;
    assert!(status.is_success(), "{started}");
    let run_id = RunId::new(started["run_id"].as_str().ok_or("no run id")?);
    wait_for("the run to end", async || {
        Ok(!matches!(
            run(d, &run_id).await?.summary.status,
            RunStatus::Queued | RunStatus::Running
        ))
    })
    .await?;
    let details = run(d, &run_id).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded, "{details:?}");
    Ok(details)
}

/// The branch the run published in the folder `id`.
fn branch_in(details: &RunDetailsResponse, id: &str) -> TestResult<String> {
    let listed = details.result_branches.clone().unwrap_or_default();
    let found = listed.iter().find(|b| b.folder_id.as_deref() == Some(id));
    Ok(found
        .ok_or(format!("no branch in {id}: {listed:?}"))?
        .branch
        .clone())
}

#[tokio::test]
async fn a_folder_of_the_workspaces_own_checkout_is_reached_inside_the_nodes_worktree() -> TestResult
{
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let game = root.join("game");
    repo(&game)?;
    std::fs::create_dir_all(game.join("site"))?;
    std::fs::write(game.join("site/index.md"), "site\n")?;
    git(&game, &["add", "-A"])?;
    git(&game, &["commit", "-m", "site"])?;
    let (d, project) = setup(&root, &[("game/site", "ReadWrite")]).await?;
    let sid = start_session(&d, &project, "flw_one").await?;
    completed(&d, &sid).await?;

    // The prompt names `site` inside the node's worktree; its work rides the session branch.
    let runs = session_runs(&d, &game, &sid).await?;
    let run_id = runs.first().ok_or("no run")?;
    let args = std::fs::read_to_string(root.join("args.txt"))?;
    let shown = shown_path(&args, "site").ok_or("site is not named")?;
    let tree = game.join(format!(".prometheon/worktrees/runs/{run_id}/"));
    assert!(shown.starts_with(&tree.display().to_string()), "{shown}");
    assert!(shown.ends_with("/site") && !shown.contains('@'), "{shown}");
    let branch = session_branch_name(&sid);
    let file = format!("{branch}:site/launch.md");
    assert_eq!(git(&game, &["show", &file])?, "launch");
    assert!(!game.join("site/launch.md").exists());
    assert_eq!(git(&game, &["status", "--porcelain", "-uall"])?, "");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_linked_worktree_of_the_workspaces_repo_gets_a_run_worktree_and_branch_of_its_own()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site) = (root.join("game"), root.join("site"));
    repo(&game)?;
    let at = site.display().to_string();
    git(&game, &["worktree", "add", &at, "-b", "feature"])?;
    std::fs::write(site.join("feature.md"), "feature\n")?;
    git(&site, &["add", "-A"])?;
    git(&site, &["commit", "-m", "feature"])?;
    let before = checkout(&site)?;
    let (d, project) = setup(&root, &[("site", "ReadWrite")]).await?;
    let details = plain_run(&d, &project, "flw_one").await?;

    // Its work is on a branch of its own beside the run's, from the folder's own branch.
    let short: String = details.summary.run_id.as_str().chars().take(8).collect();
    let branch = branch_in(&details, &folder_id(&project, "site")?)?;
    assert_eq!(branch, format!("prometheon/run-{short}-site"));
    assert_eq!(
        git(&game, &["show", &format!("{branch}:launch.md")])?,
        "launch"
    );
    git(&game, &["merge-base", "--is-ancestor", "feature", &branch])?;
    let args = std::fs::read_to_string(root.join("args.txt"))?;
    let shown = shown_path(&args, "site").ok_or("site is not named")?;
    let runs = game.join(".prometheon/worktrees/runs/");
    assert!(shown.starts_with(&runs.display().to_string()), "{shown}");
    // The user's checkout of `site`: the same HEAD, branch and files.
    assert_eq!(checkout(&site)?[..3], before[..3]);
    assert!(!site.join("launch.md").exists());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_code_node_that_writes_code_works_on_the_other_folders_in_their_worktrees() -> TestResult
{
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site) = (root.join("game"), root.join("site"));
    repo(&game)?;
    repo(&site)?;
    let before = checkout(&site)?;
    let (d, project) = setup(&root, &[("site", "ReadWrite")]).await?;
    // It writes into `folders.site` of its input, else into the folder itself.
    let script = r#"payload=$(cat)
site=$(printf '%s' "$payload" | sed -n 's/.*"folders":{"site":"\([^"]*\)"}.*/\1/p')
[ -n "$site" ] || site='SITE'
echo code > "$site/code.txt"
echo '{"done": true}'
"#
    .replace("SITE", &site.display().to_string());
    let step = json!([{"id": "work", "order_index": 1, "title": "work", "description": "", "output_kind": "Code"}]);
    let mut config = flow("flw_code", step, json!([]), json!([]), &[("start", "code")]);
    config["code_nodes"] = json!([{"node_id": "code", "label": "code", "language": "Shell",
        "script": script, "output_kind": "Code", "writes_code": true, "timeout_secs": 30,
        "env_names": [], "reviewed": true, "turn_id": "work", "position": {"x": 1, "y": 0}}]);
    save_flow(&d, config).await?;
    let details = plain_run(&d, &project, "flw_code").await?;

    let short: String = details.summary.run_id.as_str().chars().take(8).collect();
    let branch = branch_in(&details, &folder_id(&project, "site")?)?;
    assert_eq!(branch, format!("prometheon/run-{short}/site"));
    assert_eq!(
        git(&site, &["show", &format!("{branch}:code.txt")])?,
        "code"
    );
    assert_eq!(checkout(&site)?, before);
    assert!(!site.join("code.txt").exists());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_run_that_asks_keeps_its_work_in_every_folder_on_their_session_branches() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site) = (root.join("game"), root.join("site"));
    repo(&game)?;
    repo(&site)?;
    let before = checkout(&site)?;
    let (d, project) = setup(&root, &[("site", "ReadWrite")]).await?;
    let asker = agent(&d, "asker", Some(("ClaudeCode", "claude-sonnet-4-6"))).await?;
    let step = json!([{"id": "work", "order_index": 1, "title": "work", "description": "", "output_kind": "Any"}]);
    let node = json!([{"node_id": "build", "label": "build", "agent_id": asker, "turn_id": "work", "position": {"x": 1, "y": 0}}]);
    let mut config = flow("flw_ask", step, node, json!([]), &[("start", "build")]);
    config["question_policy"] = json!("when_unclear");
    save_flow(&d, config).await?;
    let sid = start_session(&d, &project, "flw_ask").await?;
    wait_for("the question", async || {
        let status = status_of(&d, &sid).await?;
        assert!(status != "Failed" && status != "Cancelled", "{status}");
        Ok(status == "NeedsYou")
    })
    .await?;

    // What it wrote in `site` before asking is on site's session branch, not in the checkout.
    let file = format!("{}:pre.md", session_branch_name(&sid));
    wait_for("pre.md on site's session branch", async || {
        Ok(try_git(&site, &["show", &file])?.as_deref() == Some("pre"))
    })
    .await?;
    assert_eq!(checkout(&site)?, before);
    assert!(!site.join("pre.md").exists());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_rebuilt_driver_knows_where_each_folders_branch_stood_when_the_run_started() -> TestResult
{
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site) = (root.join("game"), root.join("site"));
    repo(&game)?;
    repo(&site)?;
    std::fs::write(root.join("hold"), "")?;
    let (d, project) = setup(&root, &[("site", "ReadWrite")]).await?;
    let sid = start_session(&d, &project, "flw_one").await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&game).await? else {
        return Err("workspace not open".into());
    };
    wait_for("the run", async || {
        let started = store.db().list_checkpoints(&sid).await?;
        Ok(!folder_worktrees(&game).is_empty() && started.iter().any(|c| c.run_id.is_some()))
    })
    .await?;

    // The person commits on site's session branch while the run works; the driver is rebuilt.
    let branch = session_branch_name(&sid);
    let tree = git(&site, &["rev-parse", &format!("{branch}^{{tree}}")])?;
    let theirs = git(&site, &["commit-tree", &tree, "-p", &branch, "-m", "mine"])?;
    git(
        &site,
        &["update-ref", &format!("refs/heads/{branch}"), &theirs],
    )?;
    let runs = Arc::clone(&d.state().run_manager);
    let drivers = &d.state().session_drivers;
    drivers.rebuild(Arc::clone(&store), runs, sid.clone()).await;
    std::fs::remove_file(root.join("hold"))?;

    // The run's work is refused there as for a branch that moved; the person's commit stays.
    let mut error = String::new();
    wait_for("the attempt to fail", async || {
        let ended = store.db().list_checkpoints(&sid).await?;
        error = ended
            .iter()
            .find_map(|c| c.error.clone())
            .unwrap_or_default();
        Ok(!error.is_empty())
    })
    .await?;
    assert!(error.contains("moved while the run worked"), "{error}");
    assert_eq!(git(&site, &["rev-parse", &branch])?, theirs);
    d.shutdown().await;
    Ok(())
}

/// A Code agent on the fake Hermes, with a shell or not.
async fn coder(d: &RunningDaemon, shell: bool) -> TestResult<Value> {
    let code = flow_contracts::OutputContract::Code {
        check_command: None,
    };
    agent_with(d, "coder", None, (shell, code)).await
}

#[tokio::test]
async fn a_code_agent_without_a_shell_has_its_work_in_every_folder_committed_on_submit()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site) = (root.join("game"), root.join("site"));
    repo(&game)?;
    repo(&site)?;
    let (game_before, site_before) = (checkout(&game)?, checkout(&site)?);
    let (d, project) = setup(&root, &[("site", "ReadWrite")]).await?;
    let coder = coder(&d, false).await?;
    let step = json!([{"id": "work", "order_index": 1, "title": "work", "description": "", "output_kind": "Code"}]);
    let node = json!([{"node_id": "build", "label": "build", "agent_id": coder, "turn_id": "work", "output_kind": "Code", "position": {"x": 1, "y": 0}}]);
    save_flow(
        &d,
        flow("flw_build", step, node, json!([]), &[("start", "build")]),
    )
    .await?;
    let sid = start_session(&d, &project, "flw_build").await?;
    completed(&d, &sid).await?;

    // The step passed its check (nothing left uncommitted) and each folder's session branch
    // holds what it wrote there; the user's checkouts are as they were.
    let branch = session_branch_name(&sid);
    assert_eq!(
        git(&site, &["show", &format!("{branch}:launch.md")])?,
        "launch"
    );
    assert_eq!(
        git(&game, &["show", &format!("{branch}:game.txt")])?,
        "game"
    );
    assert_eq!(checkout(&site)?, site_before);
    assert_eq!(checkout(&game)?[..3], game_before[..3]);
    assert!(!site.join("launch.md").exists() && !game.join("game.txt").exists());
    d.shutdown().await;
    Ok(())
}

/// A Code step whose agent runs on Antigravity, with a shell, edits a file and never commits
/// (its prompt tells it the app keeps the Git history, bug 41): the app commits the work when
/// the agent hands it in, so the step passes its check at once, with no repair, and the work is
/// on the session branch in the app's commit that names the node.
#[tokio::test]
async fn an_antigravity_code_agent_that_never_commits_passes_with_its_work_on_the_branch()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let game = root.join("game");
    repo(&game)?;
    let before = checkout(&game)?;
    let (d, project) = setup(&root, &[]).await?;
    let code = flow_contracts::OutputContract::Code {
        check_command: None,
    };
    let coder = agent_with(&d, "coder", Some(("Antigravity", "")), (true, code)).await?;
    let step = json!([{"id": "work", "order_index": 1, "title": "work", "description": "", "output_kind": "Code"}]);
    let node = json!([{"node_id": "build", "label": "build", "agent_id": coder, "turn_id": "work", "output_kind": "Code", "position": {"x": 1, "y": 0}}]);
    save_flow(
        &d,
        flow("flw_agy", step, node, json!([]), &[("start", "build")]),
    )
    .await?;
    let sid = start_session(&d, &project, "flw_agy").await?;
    completed(&d, &sid).await?;

    let args = std::fs::read_to_string(root.join("agy-args.txt"))?;
    assert_eq!(
        args.matches("--prompt=").count(),
        1,
        "one run, no repair: {args}"
    );
    assert!(args.contains("the app commits your changes"), "{args}");
    let branch = session_branch_name(&sid);
    let page = git(&game, &["show", &format!("{branch}:page.html")])?;
    assert_eq!(page, "<h1>Notes</h1>");
    let subject = git(&game, &["log", "-1", "--format=%s", &branch])?;
    assert!(subject.contains("the work build handed in"), "{subject}");
    let (_, s) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{sid}"),
        Value::Null,
    )
    .await?;
    let said = s["turns"].to_string();
    assert!(!said.contains("Asked for a repair"), "{said}");
    assert_eq!(checkout(&game)?[..3], before[..3]);
    d.shutdown().await;
    Ok(())
}

/// The shipped Antigravity agent (`agt_cli_antigravity`, whose own output is `any`) placed as a
/// Code node: the node's kind, not the agent's, says its work is code, so the app commits what
/// agy wrote when it hands it in and the step passes at once, with the work on the branch.
#[tokio::test]
async fn the_antigravity_agent_as_a_code_node_has_its_work_committed_on_submit() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let game = root.join("game");
    repo(&game)?;
    let (d, project) = setup(&root, &[]).await?;
    let step = json!([{"id": "work", "order_index": 1, "title": "work", "description": "", "output_kind": "Code"}]);
    let node = json!([{"node_id": "build", "label": "build", "agent_id": "agt_cli_antigravity", "turn_id": "work", "output_kind": "Code", "position": {"x": 1, "y": 0}}]);
    save_flow(
        &d,
        flow("flw_agy_any", step, node, json!([]), &[("start", "build")]),
    )
    .await?;
    let sid = start_session(&d, &project, "flw_agy_any").await?;
    completed(&d, &sid).await?;

    let args = std::fs::read_to_string(root.join("agy-args.txt"))?;
    assert_eq!(args.matches("--prompt=").count(), 1, "no repair: {args}");
    let branch = session_branch_name(&sid);
    let page = git(&game, &["show", &format!("{branch}:page.html")])?;
    assert_eq!(page, "<h1>Notes</h1>");
    let subject = git(&game, &["log", "-1", "--format=%s", &branch])?;
    assert!(subject.contains("the work build handed in"), "{subject}");
    d.shutdown().await;
    Ok(())
}

/// The fake Hermes of the repair test: in the `plan` node's worktree it writes `plan.md` into the
/// folder its prompt names `site`; elsewhere, each try writes `launch.md` there and `game.txt`
/// where it runs and commits `game.txt`, and only from its second try on commits `site` too.
const LEAVES_SITE_ONCE: &str = r#"#!/bin/sh
site=$(printf '%s\n' "$*" | sed -n "s/.*\*\*site\*\* (\`\([^\`]*\)\`).*/\1/p" | head -n 1)
case "$PWD" in */plan) echo plan > "$site/plan.md"; echo done; exit 0 ;; esac
n=$(cat 'ROOT/tries' 2>/dev/null || echo 0)
echo $((n + 1)) > 'ROOT/tries'
save() {
  git -C "$1" add -A
  git -C "$1" -c user.name=Coder -c user.email=coder@example.invalid -c commit.gpgsign=false \
    commit -q --no-verify -m "$2"
}
echo "try $n" > "$site/launch.md"
echo "game $n" > game.txt
save . game
[ "$n" = 0 ] || save "$site" site
echo done
"#;

#[tokio::test]
async fn a_repair_starts_each_folder_from_its_session_branch() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (game, site) = (root.join("game"), root.join("site"));
    repo(&game)?;
    repo(&site)?;
    let site_before = checkout(&site)?;
    let (d, project) = setup(&root, &[("site", "ReadWrite")]).await?;
    let cli = root.join("hermes");
    let script = LEAVES_SITE_ONCE.replace("ROOT", &root.display().to_string());
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    // `plan` hands its workspace (its head in `site` too) on to the Code step's `build`.
    let (writer, coder) = (agent(&d, "writer", None).await?, coder(&d, true).await?);
    let steps = json!([
        {"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Any"},
        {"id": "work", "order_index": 2, "title": "work", "description": "", "output_kind": "Code"}]);
    let nodes = json!([
        {"node_id": "plan", "label": "plan", "agent_id": writer, "turn_id": "plan", "position": {"x": 1, "y": 0}},
        {"node_id": "build", "label": "build", "agent_id": coder, "turn_id": "work", "output_kind": "Code", "position": {"x": 2, "y": 0}}]);
    let mut config = flow("flw_repair", steps, nodes, json!([]), &[("start", "plan")]);
    if let Some(links) = config["connections"].as_array_mut() {
        for (id, from, to) in [("ws", "workspace", "workspace"), ("tx", "text", "prompt")] {
            links.push(
                json!({"id": id, "from_node": "plan", "from_port": from, "to_node": "build",
                "to_port": to, "kind": "Forward", "interaction": "OutputHandoff"}),
            );
        }
    }
    save_flow(&d, config).await?;
    let sid = start_session(&d, &project, "flw_repair").await?;
    completed(&d, &sid).await?;

    // The first try left `site` uncommitted and failed its check; the repair started `site` at
    // its session branch (which then held that try), committed there, and its work is on it.
    assert_eq!(std::fs::read_to_string(root.join("tries"))?.trim(), "2");
    let branch = session_branch_name(&sid);
    let show = |file: &str| git(&site, &["show", &format!("{branch}:{file}")]);
    assert_eq!(
        (show("plan.md")?, show("launch.md")?),
        ("plan".into(), "try 1".into())
    );
    assert_eq!(
        git(&game, &["show", &format!("{branch}:game.txt")])?,
        "game 1"
    );
    assert_eq!(checkout(&site)?, site_before);
    d.shutdown().await;
    Ok(())
}

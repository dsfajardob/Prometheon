#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! NESTED-04: a flow step starts one real child session, which works on its own branch from
//! the parent's base; the child's events carry its tree, its work folds onto the parent's branch
//! and the user's `main` never moves. A restart, the resume and the step's new run find the same
//! child. NESTED-04B: a pause, a stop now, a cancel and the emergency stop spread through the
//! tree, and the parent's resume lifts only the pauses it spread. A step before the cards or
//! after the round may run a flow too, and its child stops with the tree (MIXED). Real git with
//! a sandboxed global config; only a fake CLI runs.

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
    CliProviderDetector, EventFilter, EventPayload, EventStore as _, FlowEngineBackend as _,
    HarnessDetection, SessionEvent, SessionId, StoredEvent,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, start_daemon_with_detector, workspace_stores::WorkspaceLookup,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Detects Hermes at the given script, a fake CLI.
struct FakeHermes(PathBuf);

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

async fn start(root: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(root.join("hermes")));
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
}

/// A flow of `steps`; each link `(from, port, to)` hands `from`'s `port` to `to`'s prompt.
fn flow(
    id: &str,
    steps: Value,
    agents: Value,
    subflows: Value,
    links: &[(&str, &str, &str)],
) -> Value {
    let links: Vec<Value> = (links.iter().enumerate())
        .map(|(i, (from, port, to))| {
            json!({"id": format!("c{i}"), "from_node": from,
            "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward",
            "interaction": "OutputHandoff"})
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

async fn save_flow(d: &RunningDaemon, config: Value) -> TestResult<(StatusCode, Value)> {
    let config: flow_contracts::FlowConfigFile = serde_json::from_value(config)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    send(d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await
}

/// The child agent (its prompt says CHILD) counts its call in `calls`, waits while `hold` is
/// there, then writes `kid.txt` and a file of its own; MAKE_CARDS prints two cards; WRITE_SPEC counts in `specs`.
async fn setup(root: &Path, ws: &Path) -> TestResult<(RunningDaemon, Value)> {
    use std::os::unix::fs::PermissionsExt;
    let cards = r#"[{"code":"K-1","title":"A","brief":"x","size":"S"},{"code":"K-2","title":"B","brief":"y","size":"S"}]"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{1}';;\n*WRITE_SPEC*) echo x >> '{0}/specs'; echo spec;;\n*CHILD*)\n  echo x >> '{0}/calls'\n  i=0\n  while [ -f '{0}/hold' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done\n  echo kid > kid.txt\n  echo $$ > kid-$$.txt\n  echo done;;\n*) echo top;;\nesac\n",
        root.display(),
        cards
    );
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    let d = start(root).await?;
    let kid = agent(&d, "kid", "CHILD work.").await?;
    let step = |id: &str| json!([{"id": id, "order_index": 1, "title": id, "description": "", "output_kind": "Any"}]);
    let kid = json!([{"node_id": "kid", "label": "kid", "agent_id": kid, "turn_id": "kid", "position": {"x": 1, "y": 0}}]);
    let (status, body) = save_flow(
        &d,
        flow(
            "flw_child",
            step("kid"),
            kid,
            json!([]),
            &[("start", "out", "kid")],
        ),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let runs = |id: &str| json!([{"node_id": "sub", "label": "sub", "flow_id": id, "output_kind": "Any", "turn_id": "outer", "position": {"x": 1, "y": 0}}]);
    let top = flow(
        "flw_top",
        step("outer"),
        json!([]),
        runs("flw_child"),
        &[("start", "out", "sub")],
    );
    let (status, body) = save_flow(&d, top).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A flow that runs itself is refused when it is saved.
    let circle = flow(
        "flw_self",
        step("outer"),
        json!([]),
        runs("flw_self"),
        &[("start", "out", "sub")],
    );
    let (status, body) = save_flow(&d, circle).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", project).await?;
    Ok((d, project))
}

/// A global agent on the fake Hermes whose prompt is `prompt`; its id.
async fn agent(d: &RunningDaemon, name: &str, prompt: &str) -> TestResult<Value> {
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
            main_prompt: prompt.to_owned(),
            tools: flow_contracts::ToolPermissions {
                read: true,
                edit: true,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: flow_contracts::OutputContract::Any,
        budgets: flow_contracts::InvocationBudgets {
            timeout_secs: std::num::NonZeroU32::MIN.saturating_add(89),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let agent = serde_json::to_value(agent)?;
    let (status, agent) = send(d, Method::POST, "/api/agents", agent).await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    Ok(agent["id"].clone())
}

async fn session(d: &RunningDaemon, sid: &str) -> TestResult<Value> {
    Ok(
        send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null)
            .await?
            .1,
    )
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

async fn log(d: &RunningDaemon, ws: &Path, sid: &SessionId) -> TestResult<Vec<StoredEvent>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    Ok(store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?)
}

#[tokio::test]
async fn a_flow_step_runs_one_child_that_folds_onto_the_parent_branch_across_a_restart()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-m", "init"])?;
    let main_before = git(&ws, &["rev-parse", "main"])?;
    std::fs::write(root.join("hold"), "")?;
    let (d, project) = setup(&root, &ws).await?;

    // A plain run has no session to be the child's parent.
    let run = json!({"project_id": project["id"]});
    let (status, body) = send(&d, Method::POST, "/api/flows/flw_top/runs", run).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let folder = &project["linked_folders"][0]["id"];
    let req = json!({"project_id": project["id"], "flow_id": "flw_top", "title": "s", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "delivery_policy": "Manual",
        "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    let (status, top) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{top}");
    let top_id = SessionId::new(top["id"].as_str().ok_or("no id")?);
    assert_eq!(
        top["launch_snapshot"]["tree_flows"][0]["flow_id"],
        "flw_child"
    );
    wait_for("the child's agent", async || Ok(calls(&root) >= 1)).await?;
    let kids = started(&log(&d, &ws, &top_id).await?);
    let [kid] = kids.as_slice() else {
        return Err(format!("one child expected: {kids:?}").into());
    };
    let kid = kid.clone();

    // A restart while the child works: both are paused; the parent's resume resumes the child
    // too, and the parent's step runs again and finds the same child.
    d.shutdown().await;
    let d = start(&root).await?;
    assert_eq!(ask(&d, &top_id, "resume").await?, StatusCode::ACCEPTED);
    assert_ne!(session(&d, kid.as_str()).await?["status"], "Paused");
    std::fs::remove_file(root.join("hold"))?;
    wait_for("the parent to complete", async || {
        let now = session(&d, top_id.as_str()).await?;
        assert_ne!(now["status"], "Failed", "{now}");
        Ok(now["status"] == "Completed")
    })
    .await?;

    let parent_log = log(&d, &ws, &top_id).await?;
    assert_eq!(started(&parent_log), std::slice::from_ref(&kid));
    let ended = (parent_log.iter()).filter(|e| {
        matches!(&e.payload, EventPayload::Session(SessionEvent::ChildSessionEnded { child_session_id, .. }) if *child_session_id == kid)
    });
    assert_eq!(ended.count(), 1);
    let child = session(&d, kid.as_str()).await?;
    assert_eq!(child["status"], "Completed", "{child}");
    assert_eq!(child["child_of"]["parent_session_id"], top_id.as_str());
    let child_log = log(&d, &ws, &kid).await?;
    assert!(!child_log.is_empty());
    for event in &child_log {
        assert_eq!(event.top_session_id.as_ref(), Some(&top_id), "{event:?}");
        assert_eq!(
            event.session_path.as_deref(),
            Some(&[top_id.clone(), kid.clone()][..])
        );
    }
    // The project dashboard keeps the child's numbers under the child and its own flow, beside
    // its parent's (PROJECTDASH records every session that finishes).
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    for (sid, flow) in [(&kid, "flw_child"), (&top_id, "flw_top")] {
        wait_for("the session's measures", async || {
            let kept: Vec<(Option<String>, f64)> = sqlx::query_as(
                "SELECT flow_id, value FROM session_measures
                 WHERE session_id = ?1 AND name = 'succeeded' AND from_pin = 0",
            )
            .bind(sid.as_str())
            .fetch_all(store.db().pool())
            .await?;
            if let Some(found) = kept.first() {
                assert_eq!(kept, [(Some(flow.to_owned()), 1.0)], "{sid}: {found:?}");
            }
            Ok(!kept.is_empty())
        })
        .await?;
    }
    d.shutdown().await;

    // The child's work is on the parent's branch; the user's branch and checkout are untouched.
    let branch = flow_contracts::session_branch_name(&top_id);
    assert_eq!(git(&ws, &["show", &format!("{branch}:kid.txt")])?, "kid");
    assert_eq!(git(&ws, &["rev-parse", "main"])?, main_before);
    assert_eq!(git(&ws, &["status", "--porcelain"])?, "");
    Ok(())
}

/// How many times the child's agent was called.
fn calls(root: &Path) -> usize {
    std::fs::read_to_string(root.join("calls")).map_or(0, |c| c.lines().count())
}

/// The children the parent's log tells were started.
fn started(log: &[StoredEvent]) -> Vec<SessionId> {
    (log.iter())
        .filter_map(|e| match &e.payload {
            EventPayload::Session(SessionEvent::ChildSessionStarted {
                child_session_id, ..
            }) => Some(child_session_id.clone()),
            EventPayload::Session(_) | EventPayload::Run(_) => None,
        })
        .collect()
}

async fn ask(d: &RunningDaemon, sid: &SessionId, verb: &str) -> TestResult<StatusCode> {
    let uri = format!("/api/sessions/{sid}/{verb}");
    let (status, body) = send(d, Method::POST, &uri, json!({})).await?;
    assert!(
        status.is_success() || status == StatusCode::CONFLICT,
        "{body}"
    );
    Ok(status)
}

async fn wait_status(d: &RunningDaemon, sid: &SessionId, want: &str) -> TestResult {
    wait_for(want, async || {
        Ok(session(d, sid.as_str()).await?["status"] == want)
    })
    .await
}

/// A Git repository with one commit on `main`, its daemon and its project; the child's agent
/// is held.
async fn tree_daemon(root: &Path) -> TestResult<(PathBuf, RunningDaemon, Value)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-m", "init"])?;
    std::fs::write(root.join("hold"), "")?;
    let (d, project) = setup(root, &ws).await?;
    Ok((ws, d, project))
}

/// Starts a top session on `flow_id`, delivering to `main`.
async fn start_session(d: &RunningDaemon, project: &Value, flow_id: &str) -> TestResult<SessionId> {
    let folder = &project["linked_folders"][0]["id"];
    let req = json!({"project_id": project["id"], "flow_id": flow_id, "title": "s",
        "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual",
        "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    let (status, top) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{top}");
    Ok(SessionId::new(top["id"].as_str().ok_or("no id")?))
}

/// Starts a top session on `flw_top` and waits for its child's agent's `n`th call.
async fn launch(
    d: &RunningDaemon,
    (root, ws): (&Path, &Path),
    project: &Value,
    n: usize,
) -> TestResult<(SessionId, SessionId)> {
    let top = start_session(d, project, "flw_top").await?;
    wait_for("the child's agent", async || Ok(calls(root) >= n)).await?;
    let kids = started(&log(d, ws, &top).await?);
    let [kid] = kids.as_slice() else {
        return Err(format!("one child expected: {kids:?}").into());
    };
    Ok((top, kid.clone()))
}

#[tokio::test]
async fn a_parent_pause_waits_for_its_child_and_its_resume_lifts_only_the_pause_it_spread()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    let at = (root.as_path(), ws.as_path());

    // The pause reaches the child; the parent is Pausing while the child's agent still works.
    let (top, kid) = launch(&d, at, &project, 1).await?;
    assert_eq!(ask(&d, &top, "pause").await?, StatusCode::ACCEPTED);
    assert_eq!(session(&d, top.as_str()).await?["status"], "Pausing");
    let child = session(&d, kid.as_str()).await?;
    assert_eq!(child["status"], "Pausing", "{child}");
    assert_eq!(child["child_of"]["paused_with_parent"], true, "{child}");
    std::fs::remove_file(root.join("hold"))?;
    wait_status(&d, &top, "Paused").await?;
    assert_eq!(session(&d, kid.as_str()).await?["status"], "Paused");
    // The parent's resume lifts the pause it spread, and the tree completes.
    assert_eq!(ask(&d, &top, "resume").await?, StatusCode::ACCEPTED);
    wait_status(&d, &top, "Completed").await?;
    let child = session(&d, kid.as_str()).await?;
    assert_eq!(child["status"], "Completed", "{child}");
    assert!(child["child_of"]["paused_with_parent"].is_null(), "{child}");

    // A child stopped on its own stays paused through its parent's pause and resume, and the
    // parent's step waits for it.
    std::fs::write(root.join("hold"), "")?;
    let (top, kid) = launch(&d, at, &project, 2).await?;
    assert_eq!(ask(&d, &kid, "stop-now").await?, StatusCode::ACCEPTED);
    assert_eq!(ask(&d, &top, "pause").await?, StatusCode::ACCEPTED);
    wait_status(&d, &top, "Paused").await?;
    assert_eq!(ask(&d, &top, "resume").await?, StatusCode::ACCEPTED);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(session(&d, top.as_str()).await?["status"], "Running");
    let child = session(&d, kid.as_str()).await?;
    assert_eq!(child["status"], "Paused", "{child}");
    assert!(child["child_of"]["paused_with_parent"].is_null(), "{child}");
    std::fs::remove_file(root.join("hold"))?;
    assert_eq!(ask(&d, &kid, "resume").await?, StatusCode::ACCEPTED);
    wait_status(&d, &top, "Completed").await?;
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn stop_now_cancel_and_the_emergency_stop_reach_the_session_inside() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    let at = (root.as_path(), ws.as_path());

    // Stop now pauses the child with its parent at once; the resume runs its cut work again.
    let (top, kid) = launch(&d, at, &project, 1).await?;
    assert_eq!(ask(&d, &top, "stop-now").await?, StatusCode::ACCEPTED);
    assert_eq!(session(&d, top.as_str()).await?["status"], "Paused");
    let child = session(&d, kid.as_str()).await?;
    assert_eq!(child["status"], "Paused", "{child}");
    assert_eq!(child["child_of"]["paused_with_parent"], true, "{child}");
    assert_eq!(ask(&d, &top, "resume").await?, StatusCode::ACCEPTED);
    wait_for("the child's work again", async || Ok(calls(&root) >= 2)).await?;
    // A cancel ends the whole tree.
    assert_eq!(ask(&d, &top, "cancel").await?, StatusCode::ACCEPTED);
    for sid in [&top, &kid] {
        assert_eq!(session(&d, sid.as_str()).await?["status"], "Cancelled");
    }

    // The emergency stop pauses the tree; the parent's resume lifts the child's pause too.
    let (top, kid) = launch(&d, at, &project, 3).await?;
    let (status, report) = send(&d, Method::POST, "/api/emergency-stop", json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{report}");
    for sid in [&top, &kid] {
        let now = session(&d, sid.as_str()).await?;
        assert_eq!(now["status"], "Paused", "{now}");
        assert_eq!(now["pause_reason"]["reason"], "emergency_stop", "{now}");
    }
    assert_eq!(ask(&d, &top, "resume").await?, StatusCode::ACCEPTED);
    assert_ne!(session(&d, kid.as_str()).await?["status"], "Paused");
    std::fs::remove_file(root.join("hold"))?;
    wait_status(&d, &top, "Completed").await?;
    assert_eq!(session(&d, kid.as_str()).await?["status"], "Completed");
    d.shutdown().await;
    Ok(())
}

const DELIVERED_BY_ITS_STEP: &str =
    "A session inside is delivered by the step that runs it, not on its own.";

async fn checkpoints(
    d: &RunningDaemon,
    ws: &Path,
    sid: &SessionId,
) -> TestResult<Vec<flow_contracts::SessionCheckpoint>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    Ok(store.db().list_checkpoints(sid).await?)
}

#[tokio::test]
async fn a_retry_fails_at_once_on_a_cancelled_child_and_start_it_again_runs_attempt_two()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    let (top, kid) = launch(&d, (root.as_path(), ws.as_path()), &project, 1).await?;
    let restart = format!("/api/sessions/{top}/subflows/sub/restart");
    let (status, body) = send(&d, Method::POST, &restart, json!({})).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // The child cancelled on its own fails the parent's step; a retry fails again at once.
    assert_eq!(ask(&d, &kid, "cancel").await?, StatusCode::ACCEPTED);
    wait_status(&d, &top, "Failed").await?;
    let turn = session(&d, top.as_str()).await?["turns"][0]["id"].clone();
    let uri = format!(
        "/api/sessions/{top}/turns/{}/retry",
        turn.as_str().ok_or("no turn")?
    );
    let (status, retried) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{retried}");
    let attempt = retried[0]["attempt"].as_u64().ok_or("no attempt")?;
    wait_for("the retry to fail", async || {
        let all = checkpoints(&d, &ws, &top).await?;
        let failed = all.iter().find(|c| u64::from(c.attempt.get()) == attempt);
        Ok(failed.is_some_and(|c| c.state == flow_contracts::CardExecutionState::Failed))
    })
    .await?;
    wait_status(&d, &top, "Failed").await?;
    assert_eq!(
        started(&log(&d, &ws, &top).await?),
        std::slice::from_ref(&kid)
    );
    assert_eq!(calls(&root), 1);

    // "Start it again": attempt 2 from the same commits; attempt 1 stays as it ended.
    std::fs::remove_file(root.join("hold"))?;
    let (status, again) = send(&d, Method::POST, &restart, json!({})).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{again}");
    let first = session(&d, kid.as_str()).await?;
    assert_eq!(first["status"], "Cancelled");
    assert_eq!(again["child_of"]["attempt"], 2);
    for part in ["parent_run_key", "start_commits"] {
        assert_eq!(again["child_of"][part], first["child_of"][part]);
    }
    let second = SessionId::new(again["id"].as_str().ok_or("no id")?);
    wait_status(&d, &top, "Completed").await?;
    assert_eq!(
        started(&log(&d, &ws, &top).await?),
        [kid.clone(), second.clone()]
    );
    let branch = flow_contracts::session_branch_name(&top);
    assert_eq!(git(&ws, &["show", &format!("{branch}:kid.txt")])?, "kid");

    // A session inside is never delivered, brought in, tidied, taken back or put back alone.
    let folder = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?;
    for path in [
        "deliver".to_owned(),
        format!("folders/{folder}/bring-target"),
        format!("folders/{folder}/tidy"),
        "deliveries/dlv_none/take-back".to_owned(),
        "cards/requeue-taken-back".to_owned(),
    ] {
        let uri = format!("/api/sessions/{second}/{path}");
        let (status, body) = send(&d, Method::POST, &uri, json!({})).await?;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {body}");
        assert!(body.to_string().contains(DELIVERED_BY_ITS_STEP), "{body}");
    }

    // Delivered, the top's tidy-up takes its children's branches with its own, each attempt's.
    let mut names = Vec::new();
    for sid in [&kid, &second] {
        let child = session(&d, sid.as_str()).await?;
        let name = child["folder_bindings"][0]["session_branch"].as_str();
        let name = name.ok_or("no session branch")?.to_owned();
        assert!(
            !git(&ws, &["branch", "--list", &name])?.is_empty(),
            "{name}"
        );
        names.push(name);
    }
    let uri = format!("/api/sessions/{top}");
    let (status, body) = send(&d, Method::POST, &format!("{uri}/deliver"), json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tidy = format!("{uri}/folders/{folder}/tidy");
    let (status, tidied) = send(&d, Method::POST, &tidy, json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{tidied}");
    for name in names {
        let left = git(&ws, &["branch", "--list", &name])?;
        assert!(left.is_empty(), "{name} is left: {tidied}");
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_flow_step_per_card_runs_a_child_per_card_on_its_branch_without_the_spec() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    std::fs::remove_file(root.join("hold"))?;
    let step = |id: &str, n: u32, extra: Value| {
        let mut step = json!({"id": id, "order_index": n, "title": id, "description": "", "output_kind": "Any"});
        for (key, value) in extra.as_object().into_iter().flatten() {
            step[key] = value.clone();
        }
        step
    };
    let on = |node: &str, agent: Value, turn: &str| json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": turn, "position": {"x": 1, "y": 0}});
    let (spec, kid) = (
        step("spec", 1, json!({"skippable_when": "input_is_spec"})),
        step("kid", 2, json!({})),
    );
    let agents = json!([
        on("sp", agent(&d, "speccer", "WRITE_SPEC").await?, "spec"),
        on("kid", agent(&d, "kid2", "CHILD work.").await?, "kid")
    ]);
    let child = flow(
        "flw_spec_kid",
        json!([spec, kid]),
        agents,
        json!([]),
        &[("start", "out", "sp"), ("sp", "text", "kid")],
    );
    assert_eq!(save_flow(&d, child).await?.0, StatusCode::CREATED);
    let steps = json!([
        step("plan", 1, json!({"output_kind": "Cards"})),
        step(
            "build",
            2,
            json!({"step_mode": "per_card_loop", "max_parallel_cards": 1})
        )
    ]);
    let sub = json!([{"node_id": "sub", "label": "sub", "flow_id": "flw_spec_kid", "output_kind": "Any", "turn_id": "build", "skip_spec_if_card_is_spec": true, "position": {"x": 2, "y": 0}}]);
    let planner = json!([on("pl", agent(&d, "planner", "MAKE_CARDS").await?, "plan")]);
    let cards = flow(
        "flw_cards",
        steps,
        planner,
        sub,
        &[("start", "out", "pl"), ("pl", "text", "sub")],
    );
    assert_eq!(save_flow(&d, cards).await?.0, StatusCode::CREATED);

    let top = start_session(&d, &project, "flw_cards").await?;
    wait_for("the cards to be done", async || {
        let now = session(&d, top.as_str()).await?;
        assert_ne!(now["status"], "Failed", "{now}");
        Ok(now["status"] == "Completed")
    })
    .await?;
    let now = session(&d, top.as_str()).await?;
    let folder = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?;
    let mut codes = Vec::new();
    for kid in started(&log(&d, &ws, &top).await?) {
        let child = session(&d, kid.as_str()).await?;
        assert_eq!(child["status"], "Completed", "{child}");
        assert_eq!(
            child["launch_snapshot"]["skipped_step_ids"],
            json!(["spec"])
        );
        let link = &child["child_of"];
        assert_eq!(link["attempt"], 1);
        assert!(
            link["parent_run_key"]
                .as_str()
                .is_some_and(|k| k.contains("/c="))
        );
        let code = link["card_code"].as_str().ok_or("no card")?;
        let card = (now["cards"].as_array().into_iter().flatten()).find(|c| c["code"] == code);
        let card_branch = card
            .and_then(|c| c["branch_name"].as_str())
            .ok_or("no branch")?;
        // From the card branch's head, and back onto it.
        let head = git(
            &ws,
            &["rev-parse", &flow_contracts::session_branch_name(&kid)],
        )?;
        let start = link["start_commits"][folder].as_str().ok_or("no start")?;
        git(&ws, &["merge-base", "--is-ancestor", start, &head])?;
        git(&ws, &["merge-base", "--is-ancestor", &head, card_branch])?;
        codes.push(code.to_owned());
    }
    codes.sort();
    assert_eq!(codes, ["K-1", "K-2"]);
    assert!(!root.join("specs").exists(), "the spec step ran");

    // A step that asks to only read a folder its session writes in is refused, naming it.
    let ro = json!([{"node_id": "sub", "label": "sub", "flow_id": "flw_child", "output_kind": "Any", "turn_id": "outer", "folder_access": [{"folder_id": folder, "access": "ReadOnly"}], "position": {"x": 1, "y": 0}}]);
    let ro = flow(
        "flw_ro",
        json!([step("outer", 1, json!({}))]),
        json!([]),
        ro,
        &[("start", "out", "sub")],
    );
    assert_eq!(save_flow(&d, ro).await?.0, StatusCode::CREATED);
    let top = start_session(&d, &project, "flw_ro").await?;
    wait_status(&d, &top, "Failed").await?;
    assert!(started(&log(&d, &ws, &top).await?).is_empty());
    let errors = checkpoints(&d, &ws, &top).await?;
    let said = (errors.iter()).filter_map(|c| c.error.as_deref());
    let said: Vec<_> = said.collect();
    assert!(
        said.iter()
            .any(|e| e.contains("cannot be kept from writing in '")),
        "{said:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// The fake CLI as `setup` writes it, but only the first child's agent to start holds (while
/// `hold` is there, its pid in `slow/pid` and in `slow.pid` where it works); every other one
/// finishes at once. MID_WORK counts in `mids`: the first one to start outlives a cut by its
/// grace (its pid in `trapper/pid`) and, cut, lets the others go on (they wait for `midhold`).
fn hold_first_child(root: &Path) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let cards = r#"[{"code":"K-1","title":"A","brief":"x","size":"S"},{"code":"K-2","title":"B","brief":"y","size":"S"}]"#;
    let r = root.display();
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{cards}';;\n*CHILD*)\n  echo x >> '{r}/calls'\n  if mkdir '{r}/slow' 2>/dev/null; then\n    echo $$ > slow.pid\n    echo $$ > '{r}/slow/pid.tmp'\n    mv '{r}/slow/pid.tmp' '{r}/slow/pid'\n    i=0\n    while [ -f '{r}/hold' ] && [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done\n  fi\n  echo kid > kid-$$.txt\n  echo done;;\n*MID_WORK*)\n  echo x >> '{r}/mids'\n  if mkdir '{r}/trapper' 2>/dev/null; then\n    echo $$ > '{r}/trapper/pid'\n    trap \"rm -f '{r}/midhold'\" TERM\n    i=0\n    while [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done\n  fi\n  i=0\n  while [ -f '{r}/midhold' ] && [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done\n  echo mid;;\n*) echo top;;\nesac\n"
    );
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// The pid of the held child's agent, once it started.
async fn held_pid(root: &Path) -> TestResult<String> {
    let file = root.join("slow").join("pid");
    wait_for("the held agent", async || Ok(file.exists())).await?;
    Ok(std::fs::read_to_string(file)?.trim().to_owned())
}

/// Whether a process of the group `pid` leads is still there.
fn group_alive(pid: &str) -> TestResult<bool> {
    let status = std::process::Command::new("sh")
        .args(["-c", "kill -0 -- -\"$1\" 2>/dev/null", "sh", pid])
        .stdin(Stdio::null())
        .status()?;
    Ok(status.success())
}

/// The worktree leases the live runs of `sid` hold now.
async fn leases(
    d: &RunningDaemon,
    ws: &Path,
    sid: &SessionId,
) -> TestResult<Vec<flow_git_cas::WorktreeLease>> {
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let mut all = Vec::new();
    for run in d.state().run_manager.session_runs(sid).await {
        all.extend(flow_git_cas::list_leases_for_run(store.db().pool(), &run).await?);
    }
    Ok(all)
}

/// The process group, the leases and the worktrees of a session inside are gone.
async fn released(
    pid: &str,
    held: &[flow_git_cas::WorktreeLease],
    d: &RunningDaemon,
    ws: &Path,
) -> TestResult {
    wait_for("the held agent's process group to go", async || {
        Ok(!group_alive(pid)?)
    })
    .await?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    for lease in held {
        wait_for("the checkout to be released", async || {
            let left = flow_git_cas::list_leases_for_run(store.db().pool(), &lease.run_id).await?;
            Ok(left.is_empty() && !lease.worktree_path.exists())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_stop_decided_at_another_cards_gate_stops_the_session_inside_with_no_cli_left()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    hold_first_child(&root)?;
    let planner = agent(&d, "planner", "MAKE_CARDS").await?;
    let steps = json!([
        {"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"},
        {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any",
            "step_mode": "per_card_loop", "max_parallel_cards": 2}
    ]);
    let agents = json!([
        {"node_id": "pl", "label": "pl", "agent_id": planner, "turn_id": "plan", "position": {"x": 1, "y": 0}},
        {"node_id": "rv", "label": "rv", "agent_id": planner, "turn_id": "build", "gate_role": "HumanReview", "position": {"x": 3, "y": 0}}
    ]);
    let sub = json!([{"node_id": "sub", "label": "sub", "flow_id": "flw_child", "output_kind": "Any", "turn_id": "build", "position": {"x": 2, "y": 0}}]);
    let config = flow(
        "flw_gate_stop",
        steps,
        agents,
        sub,
        &[
            ("start", "out", "pl"),
            ("pl", "text", "sub"),
            ("sub", "text", "rv"),
        ],
    );
    assert_eq!(save_flow(&d, config).await?.0, StatusCode::CREATED);
    let top = start_session(&d, &project, "flw_gate_stop").await?;

    // One card's child holds its agent; the other's finishes and its run waits at its review.
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let mut gate = None;
    wait_for("a card's gate", async || {
        let open = store.db().list_gates(Some(&top)).await?;
        gate = (open.into_iter()).find_map(|(g, open)| (open && g.node_id.is_some()).then_some(g));
        Ok(gate.is_some())
    })
    .await?;
    let gate = gate.ok_or("no gate")?;
    let pid = held_pid(&root).await?;
    let mut held = None;
    for kid in started(&log(&d, &ws, &top).await?) {
        let checkouts = leases(&d, &ws, &kid).await?;
        if checkouts
            .iter()
            .any(|l| l.worktree_path.join("slow.pid").exists())
        {
            held = Some((kid, checkouts));
        }
    }
    let (held, checkouts) = held.ok_or("no child at work")?;
    assert!(!checkouts.is_empty());

    // Stop at the review: the session ends, and the child still working ends with it.
    let uri = format!("/api/sessions/{top}/gates/{}/decide", gate.gate_id);
    let stop = json!({"expected_version": gate.version, "decision": {"decision": "stop"}});
    let (status, body) = send(&d, Method::POST, &uri, stop).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_status(&d, &top, "Stopped").await?;
    wait_status(&d, &held, "Stopped").await?;
    released(&pid, &checkouts, &d, &ws).await?;
    std::fs::remove_file(root.join("hold"))?;
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn deleting_a_top_session_stops_its_whole_tree_first_and_leaves_no_cli() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    hold_first_child(&root)?;
    std::fs::write(root.join("midhold"), "")?;
    // A card's session inside works, then runs the held child: the first one's agent outlives
    // its cut a while and lets the second's go on meanwhile, so the second starts its child
    // while the tree goes away.
    let worker = agent(&d, "mid", "MID_WORK").await?;
    let planner = agent(&d, "planner", "MAKE_CARDS").await?;
    let step = |id: &str, order: u32| json!({"id": id, "order_index": order, "title": id, "description": "", "output_kind": "Any"});
    let runs = |node: &str, id: &str, turn: &str| json!({"node_id": node, "label": node, "flow_id": id, "output_kind": "Any", "turn_id": turn, "position": {"x": 2, "y": 0}});
    let at = |node: &str, agent: &Value, turn: &str| json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": turn, "position": {"x": 1, "y": 0}});
    let mid = flow(
        "flw_mid",
        json!([step("work", 1), step("then", 2)]),
        json!([at("w", &worker, "work")]),
        json!([runs("sub", "flw_child", "then")]),
        &[("start", "out", "w"), ("w", "text", "sub")],
    );
    let mut build = step("build", 2);
    build["step_mode"] = json!("per_card_loop");
    build["max_parallel_cards"] = json!(2);
    let top = flow(
        "flw_cards_mid",
        json!([{"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"}, build]),
        json!([at("pl", &planner, "plan")]),
        json!([runs("sub", "flw_mid", "build")]),
        &[("start", "out", "pl"), ("pl", "text", "sub")],
    );
    for config in [mid, top] {
        assert_eq!(save_flow(&d, config).await?.0, StatusCode::CREATED);
    }
    let top = start_session(&d, &project, "flw_cards_mid").await?;
    let mids = root.join("mids");
    let both = async || {
        Ok(std::fs::read_to_string(&mids)
            .unwrap_or_default()
            .lines()
            .count()
            == 2)
    };
    wait_for("both agents inside", both).await?;
    let trapper = std::fs::read_to_string(root.join("trapper").join("pid"))?;

    let uri = format!("/api/sessions/{top}");
    let (status, body) = send(&d, Method::DELETE, &uri, json!({})).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        send(&d, Method::GET, &uri, Value::Null).await?.0,
        StatusCode::NOT_FOUND
    );
    // Nothing of the tree runs on: a child started meanwhile was stopped with it.
    let pid = root.join("slow").join("pid");
    wait_for("the tree's agents to go", async || {
        let kid = std::fs::read_to_string(&pid).ok();
        let kid_alive = kid.is_some_and(|p| group_alive(p.trim()).unwrap_or(true));
        Ok(!kid_alive && !group_alive(trapper.trim())?)
    })
    .await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    // The tree waits in Recently Deleted: no session of it is live.
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE deleted_at_utc_ms IS NULL")
            .fetch_one(store.db().pool())
            .await?;
    assert_eq!(left, 0);
    let kid = std::fs::read_to_string(&pid).ok();
    assert!(!kid.is_some_and(|p| group_alive(p.trim()).unwrap_or(true)));
    std::fs::remove_file(root.join("hold"))?;
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_pause_that_comes_while_the_child_is_started_holds_the_child() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    let store = d.state().workspaces.open(&ws).await?;
    let mut events = store.db().event_store().subscribe();
    let top = start_session(&d, &project, "flw_top").await?;
    // The pause comes as soon as the flow step starts, before its child is written.
    loop {
        let event = match tokio::time::timeout(Duration::from_secs(60), events.recv()).await? {
            Ok(event) => event,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(err) => return Err(err.into()),
        };
        if let EventPayload::Run(flow_contracts::RunEvent::NodeStateChanged {
            node_id,
            status: flow_contracts::NodeRunStatus::Running,
            ..
        }) = &event.payload
            && node_id.as_str() == "sub"
        {
            break;
        }
    }
    assert_eq!(ask(&d, &top, "pause").await?, StatusCode::ACCEPTED);
    let mut kids = Vec::new();
    wait_for("the child", async || {
        kids = started(&log(&d, &ws, &top).await?);
        Ok(!kids.is_empty())
    })
    .await?;
    let kid = kids.first().ok_or("no child")?.clone();
    wait_for("the child held with its parent", async || {
        let child = session(&d, kid.as_str()).await?;
        let held = matches!(child["status"].as_str(), Some("Pausing" | "Paused"));
        Ok(held && child["child_of"]["paused_with_parent"] == true)
    })
    .await?;
    // Its agent finishes, the tree pauses, and the parent's resume lifts it.
    std::fs::remove_file(root.join("hold"))?;
    wait_status(&d, &top, "Paused").await?;
    assert_eq!(session(&d, kid.as_str()).await?["status"], "Paused");
    assert_eq!(ask(&d, &top, "resume").await?, StatusCode::ACCEPTED);
    wait_status(&d, &top, "Completed").await?;
    d.shutdown().await;
    Ok(())
}

/// MIXED with NESTED and TREE: a step before the cards and a step after the round that each
/// run a flow. The before step's child runs once and completes before the cards are planned;
/// the after step's child starts once the card is done, and a Stop decided at a gate of the
/// after step ends the session and that child with it, leaving no CLI and no checkout.
#[tokio::test]
async fn before_and_after_steps_that_run_flows_run_their_children_and_stop_with_the_tree()
-> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    let r = root.display();
    let card = r#"[{"code":"K-1","title":"A","brief":"x","size":"S"}]"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{card}';;\n*PRE_WORK*) echo x >> '{r}/pre'; echo pre;;\n*POST_WORK*)\n  echo $$ > slow.pid\n  mkdir -p '{r}/slow'\n  echo $$ > '{r}/slow/pid.tmp'\n  mv '{r}/slow/pid.tmp' '{r}/slow/pid'\n  i=0\n  while [ -f '{r}/hold' ] && [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done\n  echo post;;\n*) echo top;;\nesac\n"
    );
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    let on = |node: &str, agent: &Value, turn: &str| json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": turn, "position": {"x": 1, "y": 0}});
    let one = |id: &str| json!([{"id": id, "order_index": 1, "title": id, "description": "", "output_kind": "Any"}]);
    for (flow_id, prompt) in [("flw_pre", "PRE_WORK"), ("flw_post", "POST_WORK")] {
        let worker = agent(&d, &prompt.to_lowercase(), prompt).await?;
        let child = flow(
            flow_id,
            one("w"),
            json!([on("w", &worker, "w")]),
            json!([]),
            &[("start", "out", "w")],
        );
        assert_eq!(save_flow(&d, child).await?.0, StatusCode::CREATED);
    }
    let step = |id: &str, n: u32, more: Value| {
        let mut step = json!({"id": id, "order_index": n, "title": id, "description": "", "output_kind": "Any"});
        for (key, value) in more.as_object().into_iter().flatten() {
            step[key] = value.clone();
        }
        step
    };
    let steps = json!([
        step("pre", 1, json!({"segment": "before"})),
        step("plan", 2, json!({"output_kind": "Cards"})),
        step("build", 3, json!({"step_mode": "per_card_loop"})),
        step("post", 4, json!({"segment": "after"})),
    ]);
    let (planner, builder) = (
        agent(&d, "planner", "MAKE_CARDS").await?,
        agent(&d, "builder", "BUILD").await?,
    );
    let mut review = on("rv", &builder, "post");
    review["gate_role"] = json!("HumanReview");
    let agents = json!([
        on("pl", &planner, "plan"),
        on("bd", &builder, "build"),
        review
    ]);
    let sub = |node: &str, flow_id: &str, turn: &str| json!({"node_id": node, "label": node, "flow_id": flow_id, "output_kind": "Any", "turn_id": turn, "position": {"x": 2, "y": 0}});
    let subs = json!([
        sub("pre_sub", "flw_pre", "pre"),
        sub("post_sub", "flw_post", "post")
    ]);
    let links = [
        ("start", "out", "pre_sub"),
        ("pre_sub", "text", "pl"),
        ("pl", "text", "bd"),
        ("bd", "text", "post_sub"),
        ("bd", "text", "rv"),
    ];
    let mixed = flow("flw_mixed_tree", steps, agents, subs, &links);
    let (status, body) = save_flow(&d, mixed).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let top = start_session(&d, &project, "flw_mixed_tree").await?;

    // The after step's child holds its agent while the review beside it waits for the person.
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let mut gate = None;
    wait_for("the after step's review", async || {
        let now = session(&d, top.as_str()).await?;
        assert_ne!(now["status"], "Failed", "{now}");
        let open = store.db().list_gates(Some(&top)).await?;
        gate = (open.into_iter()).find_map(|(g, open)| (open && g.node_id.is_some()).then_some(g));
        Ok(gate.is_some())
    })
    .await?;
    let gate = gate.ok_or("no gate")?;
    let pid = held_pid(&root).await?;
    assert_eq!(
        std::fs::read_to_string(root.join("pre"))?.lines().count(),
        1
    );
    let kids = started(&log(&d, &ws, &top).await?);
    assert_eq!(kids.len(), 2, "{kids:?}");
    let mut held = None;
    for kid in &kids {
        let child = session(&d, kid.as_str()).await?;
        let checkouts = leases(&d, &ws, kid).await?;
        if checkouts
            .iter()
            .any(|l| l.worktree_path.join("slow.pid").exists())
        {
            assert_eq!(child["child_of"]["parent_node_id"], "post_sub", "{child}");
            held = Some((kid.clone(), checkouts));
        } else {
            assert_eq!(child["status"], "Completed", "{child}");
        }
    }
    let (held, checkouts) = held.ok_or("no child at work")?;

    // Stop at the review: the session ends, and the after step's child ends with it.
    let uri = format!("/api/sessions/{top}/gates/{}/decide", gate.gate_id);
    let stop = json!({"expected_version": gate.version, "decision": {"decision": "stop"}});
    let (status, body) = send(&d, Method::POST, &uri, stop).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_status(&d, &top, "Stopped").await?;
    wait_status(&d, &held, "Stopped").await?;
    released(&pid, &checkouts, &d, &ws).await?;
    std::fs::remove_file(root.join("hold"))?;
    d.shutdown().await;
    Ok(())
}

/// A flow of one step `turn` whose flow step `sub` runs the flow `inner`.
fn runs_one(id: &str, inner: &str, turn: &str) -> Value {
    let step = json!([{"id": turn, "order_index": 1, "title": turn, "description": "", "output_kind": "Any"}]);
    let sub = json!([{"node_id": "sub", "label": "sub", "flow_id": inner, "output_kind": "Any", "turn_id": turn, "position": {"x": 1, "y": 0}}]);
    flow(id, step, json!([]), sub, &[("start", "out", "sub")])
}

/// A flow that plans two cards, then runs `flw_child` once per card, both at once.
fn per_card_children(id: &str, planner: &Value) -> Value {
    let steps = json!([
        {"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"},
        {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any",
            "step_mode": "per_card_loop", "max_parallel_cards": 2}
    ]);
    let agents = json!([{"node_id": "pl", "label": "pl", "agent_id": planner, "turn_id": "plan", "position": {"x": 1, "y": 0}}]);
    let sub = json!([{"node_id": "sub", "label": "sub", "flow_id": "flw_child", "output_kind": "Any", "turn_id": "build", "position": {"x": 2, "y": 0}}]);
    flow(
        id,
        steps,
        agents,
        sub,
        &[("start", "out", "pl"), ("pl", "text", "sub")],
    )
}

/// Writes `status` on `sid` as stored, as if its end were written and nothing else yet.
async fn write_status(
    store: &flow_daemon::workspace_stores::WorkspaceStore,
    sid: &SessionId,
    status: flow_contracts::SessionStatus,
) -> TestResult {
    let mut session = store
        .db()
        .get_session(sid, None)
        .await?
        .ok_or("no session")?;
    let read = session.updated_at_utc_ms;
    (session.status, session.updated_at_utc_ms) = (status, read.saturating_add(1));
    store.db().update_session(&session, read).await?;
    Ok(())
}

/// A parent whose pass fails while the first of its two children's agent is held: the parent
/// ends `Failed` and that child is the one its failure paused.
struct FailedPass {
    ws: PathBuf,
    d: RunningDaemon,
    store: Arc<flow_daemon::workspace_stores::WorkspaceStore>,
    top: SessionId,
    kid: SessionId,
    child: Value,
    pid: String,
}

async fn fail_a_pass(root: &Path) -> TestResult<FailedPass> {
    let root = root.to_path_buf();
    let (ws, d, project) = tree_daemon(&root).await?;
    hold_first_child(&root)?;
    let planner = agent(&d, "planner", "MAKE_CARDS").await?;
    let config = per_card_children("flw_fail_pass", &planner);
    assert_eq!(save_flow(&d, config).await?.0, StatusCode::CREATED);
    // The parent's pass fails when it records a card's run that succeeded: its store refuses.
    let store = d.state().workspaces.open(&ws).await?;
    for sql in [
        "CREATE TRIGGER refuse_insert BEFORE INSERT ON session_checkpoints WHEN NEW.state =
         'succeeded' AND NEW.card_id <> '' BEGIN SELECT RAISE(ABORT, 'the store refuses'); END",
        "CREATE TRIGGER refuse_update BEFORE UPDATE ON session_checkpoints WHEN NEW.state =
         'succeeded' AND NEW.card_id <> '' BEGIN SELECT RAISE(ABORT, 'the store refuses'); END",
    ] {
        sqlx::query(sql).execute(store.db().pool()).await?;
    }
    let top = start_session(&d, &project, "flw_fail_pass").await?;
    let pid = held_pid(&root).await?;
    wait_status(&d, &top, "Failed").await?;
    let mut held = None;
    wait_for("the held child to follow", async || {
        for kid in started(&log(&d, &ws, &top).await?) {
            let child = session(&d, kid.as_str()).await?;
            if child["status"] != "Completed" && child["status"] != "Running" {
                held = Some((kid, child));
            }
        }
        Ok(held.is_some())
    })
    .await?;
    let (kid, child) = held.ok_or("no held child")?;
    Ok(FailedPass {
        ws,
        d,
        store,
        top,
        kid,
        child,
        pid,
    })
}

/// TREE (a): a parent pass that fails is no end. The session inside is paused, not stopped:
/// its agent finishes its step, and the retry of the parent's step takes the same child up again.
#[tokio::test]
async fn a_failed_pass_pauses_the_session_inside_and_the_retry_resumes_the_same_child() -> TestResult
{
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let FailedPass {
        ws,
        d,
        store,
        top,
        kid,
        child,
        pid,
    } = fail_a_pass(&root).await?;
    assert!(
        matches!(child["status"].as_str(), Some("Pausing" | "Paused")),
        "{child}"
    );
    assert_eq!(child["pause_reason"]["reason"], "failure", "{child}");
    assert_eq!(
        child["pause_reason"]["message"], "the session it belongs to failed",
        "{child}"
    );
    assert_eq!(child["child_of"]["paused_with_parent"], true, "{child}");
    assert!(
        group_alive(&pid)?,
        "the child's agent goes on with its step"
    );

    // The store takes the writes again; the retry finds the same child and resumes it.
    for sql in ["DROP TRIGGER refuse_insert", "DROP TRIGGER refuse_update"] {
        sqlx::query(sql).execute(store.db().pool()).await?;
    }
    std::fs::remove_file(root.join("hold"))?;
    wait_status(&d, &kid, "Paused").await?;
    let now = session(&d, top.as_str()).await?;
    let turns = now["turns"].as_array().ok_or("no turns")?;
    let build = turns
        .iter()
        .find(|t| t["title"] == "build")
        .ok_or("no build turn")?;
    let build = build["id"].as_str().ok_or("no turn id")?;
    let uri = format!("/api/sessions/{top}/turns/{build}/retry");
    let (status, body) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_status(&d, &top, "Completed").await?;
    assert_eq!(session(&d, kid.as_str()).await?["status"], "Completed");
    assert_eq!(started(&log(&d, &ws, &top).await?).len(), 2);
    d.shutdown().await;
    Ok(())
}

/// TREE (a), fix/006-tail (i): the person's Stop of a parent whose pass failed stops the session
/// its failure paused, and that session's agent; the parent stays `Failed`. With nothing live
/// inside any more, a Stop or a Cancel of it is refused as before.
#[tokio::test]
async fn a_stop_of_a_failed_parent_stops_the_session_its_failure_paused() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let FailedPass {
        d, top, kid, pid, ..
    } = fail_a_pass(&root).await?;
    let uri = format!("/api/sessions/{top}/rounds/stop");
    let (status, body) = send(&d, Method::POST, &uri, json!({"when": "now"})).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["status"], "Failed", "{body}");
    wait_status(&d, &kid, "Stopped").await?;
    wait_for("the paused child's agent to go", async || {
        Ok(!group_alive(&pid)?)
    })
    .await?;
    let (status, body) = send(&d, Method::POST, &uri, json!({"when": "now"})).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(ask(&d, &top, "cancel").await?, StatusCode::CONFLICT);
    std::fs::remove_file(root.join("hold"))?;
    d.shutdown().await;
    Ok(())
}

/// TREE (b): a session that completed and is reopened for cards put back on the Backlog is no
/// end any more: when its pass ends paused, the session inside its new round stays paused.
#[tokio::test]
async fn a_reopened_session_keeps_the_session_inside_its_new_round() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    std::fs::remove_file(root.join("hold"))?;
    let planner = agent(&d, "planner", "MAKE_CARDS").await?;
    let config = per_card_children("flw_redo", &planner);
    assert_eq!(save_flow(&d, config).await?.0, StatusCode::CREATED);
    let folder = &project["linked_folders"][0]["id"];
    let req = json!({"project_id": project["id"], "flow_id": "flw_redo", "title": "s",
        "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual",
        "max_rounds": 2, "folder_bindings": [{"folder_id": folder, "target_branch": "main"}]});
    let (status, top) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{top}");
    let top = SessionId::new(top["id"].as_str().ok_or("no id")?);
    wait_status(&d, &top, "Completed").await?;
    let uri = format!("/api/sessions/{top}");
    let (status, body) = send(&d, Method::POST, &format!("{uri}/deliver"), json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, records) = send(&d, Method::GET, &format!("{uri}/deliveries"), Value::Null).await?;
    let delivery = records[0]["delivery_id"].as_str().ok_or("no delivery")?;
    let take = format!("{uri}/deliveries/{delivery}/take-back");
    let (status, body) = send(&d, Method::POST, &take, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, now) = send(&d, Method::GET, &uri, Value::Null).await?;
    let taken: Vec<Value> = (now["cards"].as_array().into_iter().flatten())
        .filter(|c| c["taken_back_delivery_id"].is_string())
        .map(|c| c["id"].clone())
        .collect();
    assert!(!taken.is_empty(), "{now}");

    // Round 2 runs the cards again; the children of their new work hold their agents.
    std::fs::write(root.join("hold"), "")?;
    let before = calls(&root);
    let requeue = format!("{uri}/cards/requeue-taken-back");
    let (status, body) = send(&d, Method::POST, &requeue, json!({"card_ids": taken})).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    wait_for("the new children's agents", async || {
        Ok(calls(&root) > before)
    })
    .await?;
    assert_eq!(ask(&d, &top, "stop-now").await?, StatusCode::ACCEPTED);
    wait_for("the parent's runs to end", async || {
        Ok(d.state().run_manager.session_runs(&top).await.is_empty())
    })
    .await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let kids = started(&log(&d, &ws, &top).await?);
    let (old, new) = kids.split_at(2);
    assert!(!new.is_empty(), "{kids:?}");
    for kid in new {
        let child = session(&d, kid.as_str()).await?;
        assert_eq!(child["status"], "Paused", "{child}");
    }
    for kid in old {
        assert_eq!(session(&d, kid.as_str()).await?["status"], "Completed");
    }
    std::fs::remove_file(root.join("hold"))?;
    assert_eq!(ask(&d, &top, "resume").await?, StatusCode::ACCEPTED);
    wait_status(&d, &top, "Completed").await?;
    d.shutdown().await;
    Ok(())
}

/// TREE (c): a parent whose end was written but not yet spread when the daemon stopped spreads
/// it once its driver is built again: the session inside, paused by the restart, stops.
#[tokio::test]
async fn an_end_written_before_a_restart_still_stops_the_session_inside() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    let (top, kid) = launch(&d, (root.as_path(), ws.as_path()), &project, 1).await?;
    let store = d.state().workspaces.open(&ws).await?;
    let stopped = flow_contracts::SessionStatus::Stopped;
    write_status(&store, &top, stopped).await?;
    let ended = SessionEvent::SessionFinished { status: stopped };
    let event = flow_contracts::NewEvent::session(top.clone(), None, ended);
    store.db().event_store().append(event).await?;
    d.shutdown().await;

    let d = start(&root).await?;
    let store = d.state().workspaces.open(&ws).await?;
    let runs = Arc::clone(&d.state().run_manager);
    d.state()
        .session_drivers
        .ensure(store, runs, top.clone())
        .await;
    wait_status(&d, &kid, "Stopped").await?;
    assert_eq!(session(&d, top.as_str()).await?["status"], "Stopped");
    std::fs::remove_file(root.join("hold"))?;
    d.shutdown().await;
    Ok(())
}

/// TREE (d): cancelling a flow step's run on its own stops the session it waits for.
#[tokio::test]
async fn cancelling_a_flow_steps_run_stops_its_session_inside_with_no_cli_left() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    hold_first_child(&root)?;
    let top = start_session(&d, &project, "flw_top").await?;
    let pid = held_pid(&root).await?;
    let kids = started(&log(&d, &ws, &top).await?);
    let [kid] = kids.as_slice() else {
        return Err(format!("one child expected: {kids:?}").into());
    };
    let checkouts = leases(&d, &ws, kid).await?;
    let runs = d.state().run_manager.session_runs(&top).await;
    let [run] = runs.as_slice() else {
        return Err(format!("one run expected: {runs:?}").into());
    };
    let uri = format!("/api/runs/{run}/cancel");
    let (status, body) = send(&d, Method::POST, &uri, json!({})).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    wait_status(&d, kid, "Stopped").await?;
    released(&pid, &checkouts, &d, &ws).await?;
    std::fs::remove_file(root.join("hold"))?;
    d.shutdown().await;
    Ok(())
}

/// TREE (f): a stop goes on below a session inside that has ended: a session inside that one,
/// still at work, stops too.
#[tokio::test]
async fn a_cancel_reaches_a_live_session_below_one_that_ended() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, d, project) = tree_daemon(&root).await?;
    hold_first_child(&root)?;
    for config in [
        runs_one("flw_mid", "flw_child", "m"),
        runs_one("flw_top3", "flw_mid", "outer"),
    ] {
        assert_eq!(save_flow(&d, config).await?.0, StatusCode::CREATED);
    }
    let top = start_session(&d, &project, "flw_top3").await?;
    let pid = held_pid(&root).await?;
    let mids = started(&log(&d, &ws, &top).await?);
    let [mid] = mids.as_slice() else {
        return Err(format!("one child expected: {mids:?}").into());
    };
    let kids = started(&log(&d, &ws, mid).await?);
    let [kid] = kids.as_slice() else {
        return Err(format!("one grandchild expected: {kids:?}").into());
    };
    // The middle session reads as ended while the one inside it still works.
    let store = d.state().workspaces.open(&ws).await?;
    write_status(&store, mid, flow_contracts::SessionStatus::Stopped).await?;
    assert_eq!(ask(&d, &top, "cancel").await?, StatusCode::ACCEPTED);
    wait_status(&d, kid, "Cancelled").await?;
    wait_for("the agent inside to go", async || Ok(!group_alive(&pid)?)).await?;
    std::fs::remove_file(root.join("hold"))?;
    d.shutdown().await;
    Ok(())
}

/// MIXED (6): a child whose flow has a step after the rounds hands its step the output of its
/// work, not of that report; and the report tells it the step that runs it delivers after.
#[tokio::test]
async fn a_mixed_child_hands_back_its_work_and_its_report_waits_for_its_step() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (_ws, d, project) = tree_daemon(&root).await?;
    std::fs::remove_file(root.join("hold"))?;
    let r = root.display();
    let card = r#"[{"code":"K-1","title":"A","brief":"x","size":"S"}]"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{card}';;\n*BUILD_WORK*) echo BUILT-OUTPUT;;\n*NOTES_WORK*) printf '%s' \"$*\" > '{r}/notes-args'; echo NOTES-OUTPUT;;\n*READ_WORK*) printf '%s' \"$*\" > '{r}/read-args'; echo read;;\n*) echo top;;\nesac\n"
    );
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    let on = |node: &str, agent: &Value, turn: &str| json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": turn, "position": {"x": 1, "y": 0}});
    let step = |id: &str, n: u32, more: Value| {
        let mut step = json!({"id": id, "order_index": n, "title": id, "description": "", "output_kind": "Any"});
        for (key, value) in more.as_object().into_iter().flatten() {
            step[key] = value.clone();
        }
        step
    };
    let planner = agent(&d, "planner", "MAKE_CARDS").await?;
    let builder = agent(&d, "builder", "BUILD_WORK").await?;
    let notes = agent(&d, "notes", "NOTES_WORK").await?;
    let reader = agent(&d, "reader", "READ_WORK").await?;
    let steps = json!([
        step("plan", 1, json!({"output_kind": "Cards"})),
        step("build", 2, json!({"step_mode": "per_card_loop"})),
        step("notes", 3, json!({"segment": "after"})),
    ]);
    let agents = json!([
        on("pl", &planner, "plan"),
        on("bd", &builder, "build"),
        on("nt", &notes, "notes")
    ]);
    let links = [
        ("start", "out", "pl"),
        ("pl", "text", "bd"),
        ("bd", "text", "nt"),
    ];
    let child = flow("flw_kid_mixed", steps, agents, json!([]), &links);
    let (status, body) = save_flow(&d, child).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let steps = json!([step("outer", 1, json!({})), step("read", 2, json!({}))]);
    let sub = json!([{"node_id": "sub", "label": "sub", "flow_id": "flw_kid_mixed", "output_kind": "Any", "turn_id": "outer", "position": {"x": 1, "y": 0}}]);
    let links = [("start", "out", "sub"), ("sub", "text", "rd")];
    let top = flow(
        "flw_top_mixed",
        steps,
        json!([on("rd", &reader, "read")]),
        sub,
        &links,
    );
    let (status, body) = save_flow(&d, top).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let top = start_session(&d, &project, "flw_top_mixed").await?;
    wait_for("the parent to complete", async || {
        let now = session(&d, top.as_str()).await?;
        assert_ne!(now["status"], "Failed", "{now}");
        Ok(now["status"] == "Completed")
    })
    .await?;
    let read = std::fs::read_to_string(root.join("read-args"))?;
    assert!(
        read.contains("BUILT-OUTPUT") && !read.contains("NOTES-OUTPUT"),
        "{read}"
    );
    let told = std::fs::read_to_string(root.join("notes-args"))?;
    assert!(told.contains("Delivery happens after this step."), "{told}");
    assert!(!told.contains("Nothing was delivered."), "{told}");
    d.shutdown().await;
    Ok(())
}

/// MIXED sync (a): a step after the rounds that runs a flow tells its child the round's report,
/// as an agent of that step is told it.
#[tokio::test]
async fn a_flow_step_after_the_rounds_tells_its_child_the_round_report() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (_ws, d, project) = tree_daemon(&root).await?;
    std::fs::remove_file(root.join("hold"))?;
    let r = root.display();
    let card = r#"[{"code":"K-1","title":"Paint the door","brief":"x","size":"S"}]"#;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *MAKE_CARDS*) printf '%s\\n' '{card}';;\n*REPORT_WORK*) printf '%s' \"$*\" > '{r}/report-args'; echo reported;;\n*) echo top;;\nesac\n"
    );
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    let on = |node: &str, agent: &Value, turn: &str| json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": turn, "position": {"x": 1, "y": 0}});
    let step = |id: &str, n: u32, more: Value| {
        let mut step = json!({"id": id, "order_index": n, "title": id, "description": "", "output_kind": "Any"});
        for (key, value) in more.as_object().into_iter().flatten() {
            step[key] = value.clone();
        }
        step
    };
    let writer = agent(&d, "writer", "REPORT_WORK").await?;
    let kid = flow(
        "flw_report_kid",
        json!([step("w", 1, json!({}))]),
        json!([on("w", &writer, "w")]),
        json!([]),
        &[("start", "out", "w")],
    );
    assert_eq!(save_flow(&d, kid).await?.0, StatusCode::CREATED);
    let planner = agent(&d, "planner", "MAKE_CARDS").await?;
    let builder = agent(&d, "builder", "BUILD").await?;
    let steps = json!([
        step("plan", 1, json!({"output_kind": "Cards"})),
        step("build", 2, json!({"step_mode": "per_card_loop"})),
        step("notes", 3, json!({"segment": "after"})),
    ]);
    let agents = json!([on("pl", &planner, "plan"), on("bd", &builder, "build")]);
    let sub = json!([{"node_id": "sub", "label": "sub", "flow_id": "flw_report_kid", "output_kind": "Any", "turn_id": "notes", "position": {"x": 2, "y": 0}}]);
    let links = [
        ("start", "out", "pl"),
        ("pl", "text", "bd"),
        ("bd", "text", "sub"),
    ];
    let top = flow("flw_report_top", steps, agents, sub, &links);
    let (status, body) = save_flow(&d, top).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let top = start_session(&d, &project, "flw_report_top").await?;
    wait_for("the parent to complete", async || {
        let now = session(&d, top.as_str()).await?;
        assert_ne!(now["status"], "Failed", "{now}");
        Ok(now["status"] == "Completed")
    })
    .await?;
    let told = std::fs::read_to_string(root.join("report-args"))?;
    assert!(told.contains("## The finished work in round 1"), "{told}");
    assert!(
        told.contains("Card K-1 (round 1): Paint the door"),
        "{told}"
    );
    d.shutdown().await;
    Ok(())
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Step checks over a fake CLI: the spec step's own checker runs out of the graph after
//! its writers; a failed check revises the step and a pass locks its document, sealed in the CAS,
//! which a later step's edit cannot change (refused once, put back). Checks that run out wait
//! in Needs you even with YOLO, across a restart, until a person goes on anyway or revises.
//! In a Git workspace the checker reads the session branch, and a card merge that changes a
//! locked document is put back, leaves the spec as it was and refuses the card once.

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AssetStore, BoardColumn, CliProviderDetector, EventFilter, EventPayload,
    EventStore, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState,
    Session, SessionEvent, SessionStatus, TurnStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type Dirs = (TempDir, TempDir, TempDir);

struct FakeHermes(std::path::PathBuf);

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
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn ok(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    match send(d, method, uri, body).await? {
        (status, value) if status.is_success() => Ok(value),
        (status, value) => Err(format!("{uri}: {status} {value}").into()),
    }
}

async fn wait_for(
    d: &RunningDaemon,
    sid: &str,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    let mut last = None;
    for _ in 0..300 {
        let s: Session = serde_json::from_value(
            ok(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        if done(&s) {
            return Ok(s);
        }
        last = Some((
            s.status,
            s.turns.iter().map(|t| t.status).collect::<Vec<_>>(),
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the session never got there: {last:?}").into())
}

fn count(dir: &Path, file: &str) -> usize {
    std::fs::read_to_string(dir.join(file)).map_or(0, |s| s.lines().count())
}

/// Boots the daemon (again, on the same folders after a restart). The fake CLI's checker
/// approves from check `pass_at` on (never without it); writers log their prompts.
async fn boot(dirs: &Dirs) -> TestResult<RunningDaemon> {
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*CHECK_SPEC*) echo x >> \"$d/checks\"; n=$(wc -l < \"$d/checks\")\n  \
         if [ -f \"$d/pass_at\" ] && [ \"$n\" -ge \"$(cat \"$d/pass_at\")\" ]; then echo approved; \
         else printf 'rejected\\nacceptance criteria are not measurable\\n'; fi ;;\n\
         *WRITE_SPEC*) echo \"$*\" | tr '\\n' ' ' >> \"$d/spec.log\"; echo >> \"$d/spec.log\"; printf '# Spec\\n' > spec.md; echo written ;;\n\
         *BUILD*) echo build >> \"$d/build.log\"; printf 'changed\\n' > spec.md; echo built ;;\nesac\n",
        dirs.2.path().display()
    );
    boot_with(dirs, &script).await
}

async fn boot_with(dirs: &Dirs, script: &str) -> TestResult<RunningDaemon> {
    let cli = dirs.2.path().join("hermes");
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: dirs.0.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?)
}

/// Adds the agents, the flow (spec, checked by its own checker, then build) and
/// the project, and launches a session.
async fn launch(
    d: &RunningDaemon,
    dirs: &Dirs,
    retries: Option<u32>,
    yolo: bool,
) -> TestResult<String> {
    let text = json!({"kind": "text", "expected_files": ["spec.md"]});
    add_agents(d, dirs, &[("agt_build", "BUILD", &text)]).await?;
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let flow = json!({
        "schema_version": 1, "flow_id": "flw_chk", "name": "chk", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [spec_step(retries),
            {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any"}],
        "agents": [spec_agents()[0].clone(), spec_agents()[1].clone(),
            {"node_id": "n_build", "label": "n_build", "agent_id": "agt_build", "turn_id": "build", "position": {"x": 2, "y": 0}}],
        "connections": [link("e1", "start", "out", "n_spec"), link("e2", "n_spec", "text", "n_check"), link("e3", "n_spec", "text", "n_build")],
        "inputs": [], "loops": [],
    });
    let project = add_flow_and_project(d, dirs, flow).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_chk", "title": "c", "brief": "Goal",
        "yolo_enabled": yolo, "yolo": {"auto_resolve_gates": ["approve_card"]}, "turns": [], "max_rounds": 1});
    let s = ok(d, Method::POST, "/api/sessions", req).await?;
    Ok(s["id"].as_str().ok_or("no session id")?.to_owned())
}

/// The spec step, checked by its own checker `n_check`; a pass locks `spec.md`.
fn spec_step(retries: Option<u32>) -> Value {
    json!({"id": "spec", "order_index": 1, "title": "spec", "description": "", "output_kind": "Text", "check_by": "n_check",
        "max_check_retries": retries, "protected_documents": ["spec.md"], "forbid_protected_doc_edits": true})
}

/// The spec step's writer and checker nodes.
fn spec_agents() -> [Value; 2] {
    [
        json!({"node_id": "n_spec", "label": "n_spec", "agent_id": "agt_spec", "turn_id": "spec", "position": {"x": 1, "y": 0}}),
        json!({"node_id": "n_check", "label": "n_check", "agent_id": "agt_check", "turn_id": "spec", "output_kind": "Verdict", "position": {"x": 1, "y": 1}}),
    ]
}

/// Saves the spec step's agents (writer and checker) and `more` (id, prompt, contract).
async fn add_agents(d: &RunningDaemon, dirs: &Dirs, more: &[(&str, &str, &Value)]) -> TestResult {
    let text = json!({"kind": "text", "expected_files": ["spec.md"]});
    let verdict = json!({"kind": "verdict"});
    let spec = [
        ("agt_spec", "WRITE_SPEC", &text),
        ("agt_check", "CHECK_SPEC", &verdict),
    ];
    for &(id, prompt, contract) in spec.iter().chain(more) {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": contract, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(
            &d.state().db,
            dirs.0.path(),
            &agent,
            registry,
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }
    Ok(())
}

/// Saves `flow` and makes the project of the workspace folder.
async fn add_flow_and_project(d: &RunningDaemon, dirs: &Dirs, flow: Value) -> TestResult<Value> {
    let flow: FlowConfigFile = serde_json::from_value(flow)?;
    ok(
        d,
        Method::POST,
        "/api/flows",
        serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?,
    )
    .await?;
    ok(
        d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": dirs.1.path()}),
    )
    .await
}

fn waits_for_check(s: &Session) -> bool {
    s.status == SessionStatus::NeedsYou
        && s.turns
            .iter()
            .any(|t| t.title == "spec" && t.status == TurnStatus::WaitingForYou)
}

fn spec_turn(s: &Session) -> TestResult<String> {
    Ok(s.turns
        .iter()
        .find(|t| t.title == "spec")
        .ok_or("no spec turn")?
        .id
        .to_string())
}

#[tokio::test]
async fn a_failed_check_revises_then_locks_the_document_a_later_step_may_not_change() -> TestResult
{
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    std::fs::write(dirs.2.path().join("pass_at"), "2")?;
    let d = boot(&dirs).await?;
    let sid = launch(&d, &dirs, None, false).await?;
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let state = dirs.2.path();
    // Revised once with the check's finding, then passed.
    assert_eq!((count(state, "checks"), count(state, "spec.log")), (2, 2));
    let prompts = std::fs::read_to_string(state.join("spec.log"))?;
    assert!(
        prompts
            .lines()
            .nth(1)
            .is_some_and(|p| p.contains("acceptance criteria are not measurable"))
    );
    let spec = s
        .turns
        .iter()
        .find(|t| t.title == "spec")
        .ok_or("no spec turn")?;
    let passed: Vec<bool> = spec
        .spec_checks
        .iter()
        .flatten()
        .map(|c| c.passed)
        .collect();
    assert_eq!(passed, [false, true]);
    // Locked and sealed in the CAS; the build step's edit was put back and refused once.
    let locked = s.protected_documents.clone().unwrap_or_default();
    assert_eq!(
        locked.iter().map(|l| l.path.as_str()).collect::<Vec<_>>(),
        ["spec.md"]
    );
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    assert!(
        store
            .asset_store()
            .blob_path(&locked[0].content_hash)?
            .exists()
    );
    let docs = store.paths().session_docs_dir(&s.id).ok_or("no docs dir")?;
    assert_eq!(std::fs::read_to_string(docs.join("spec.md"))?, "# Spec\n");
    assert_eq!(count(state, "build.log"), 2);
    // Each check was stored in the event log.
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let stored = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    let checks = stored.iter().filter(|e| {
        matches!(
            e.payload,
            EventPayload::Session(SessionEvent::SpecChecked { .. })
        )
    });
    assert_eq!(checks.count(), 2);
    d.shutdown().await;
    Ok(())
}

/// A person changes the build step while the spec step's checker runs: the live session reads
/// the change and goes on, with no second checker and one check in the log (W7-STEP).
#[tokio::test]
async fn a_step_changed_while_a_checker_runs_starts_no_second_checker() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*CHECK_SPEC*) echo x >> \"$d/checks\"; sleep 2; echo approved ;;\n\
         *WRITE_SPEC*) printf '# Spec\\n' > spec.md; echo written ;;\n\
         *BUILD*) echo build >> \"$d/build.log\"; echo built ;;\nesac\n",
        dirs.2.path().display()
    );
    let d = boot_with(&dirs, &script).await?;
    let sid = launch(&d, &dirs, None, false).await?;
    let state = dirs.2.path();
    for _ in 0..300 {
        if count(state, "checks") > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(count(state, "checks"), 1, "the checker never started");
    let uri = format!("/api/sessions/{sid}/steps/build");
    ok(
        &d,
        Method::PATCH,
        &uri,
        json!({"output_name": "built_notes"}),
    )
    .await?;
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!((count(state, "checks"), count(state, "build.log")), (1, 1));
    let build = s
        .turns
        .iter()
        .find(|t| t.title == "build")
        .ok_or("no build turn")?;
    assert!(
        build
            .activity
            .iter()
            .any(|a| a.text.starts_with("Changed before it ran"))
    );
    let snap = s.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let step = snap
        .flow
        .turns
        .iter()
        .find(|t| t.id.as_str() == "build")
        .ok_or("no step")?;
    assert_eq!(step.output_name.as_deref(), Some("built_notes"));
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let stored = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    let checks = stored.iter().filter(|e| {
        matches!(
            e.payload,
            EventPayload::Session(SessionEvent::SpecChecked { .. })
        )
    });
    assert_eq!(checks.count(), 1);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn exhausted_checks_hold_yolo_and_go_on_anyway_after_a_restart() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let d = boot(&dirs).await?;
    let sid = launch(&d, &dirs, None, true).await?;
    let s = wait_for(&d, &sid, waits_for_check).await?;
    assert!(s.yolo_enabled, "YOLO is on, and still the session waits");
    assert_eq!(
        count(dirs.2.path(), "checks"),
        3,
        "one check and two revisions"
    );
    let tid = spec_turn(&s)?;
    let items = ok(&d, Method::GET, "/api/attention", Value::Null).await?;
    let item = items["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["turn_id"] == json!(tid))
        .ok_or("no attention item")?;
    assert_eq!(
        (item["kind"].as_str(), item["action_label"].as_str()),
        (Some("FailedTurn"), Some("Decide"))
    );
    let turn = format!("/api/sessions/{sid}/turns/{tid}");
    let empty = send(
        &d,
        Method::POST,
        &format!("{turn}/retry-with-comment"),
        json!({"comment": " "}),
    )
    .await?;
    assert_eq!(empty.0, StatusCode::UNPROCESSABLE_ENTITY);
    d.shutdown().await;
    let d = boot(&dirs).await?;
    ok(
        &d,
        Method::POST,
        &format!("{turn}/go-on-anyway"),
        Value::Null,
    )
    .await?;
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(s.spec_unchecked, Some(true));
    assert_eq!(
        s.turns
            .iter()
            .find(|t| t.title == "spec")
            .and_then(|t| t.spec_unchecked),
        Some(true)
    );
    let again = send(
        &d,
        Method::POST,
        &format!("{turn}/go-on-anyway"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        (again.0, count(dirs.2.path(), "checks")),
        (StatusCode::CONFLICT, 3)
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_revised_step_that_fails_again_still_waits_after_a_restart() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let state = dirs.2.path();
    let d = boot(&dirs).await?;
    let sid = launch(&d, &dirs, Some(1), false).await?;
    let tid = spec_turn(&wait_for(&d, &sid, waits_for_check).await?)?;
    let turn = format!("/api/sessions/{sid}/turns/{tid}");
    ok(&d, Method::POST, &format!("{turn}/revise"), Value::Null).await?;
    wait_for(&d, &sid, |s| {
        waits_for_check(s) && count(state, "checks") == 4
    })
    .await?;
    // Without a comment the writers got the last check's findings.
    let prompts = std::fs::read_to_string(state.join("spec.log"))?;
    assert!(
        prompts
            .lines()
            .nth(2)
            .is_some_and(|p| p.contains("acceptance criteria are not measurable"))
    );
    d.shutdown().await;
    let d = boot(&dirs).await?;
    // A wake after the restart (YOLO on) neither runs the writers nor the checker again.
    ok(
        &d,
        Method::PATCH,
        &format!("/api/sessions/{sid}/yolo"),
        json!({"yolo": {"auto_resolve_gates": ["approve_card"]}}),
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    wait_for(&d, &sid, waits_for_check).await?;
    assert_eq!((count(state, "checks"), count(state, "spec.log")), (4, 4));
    ok(
        &d,
        Method::POST,
        &format!("{turn}/retry-with-comment"),
        json!({"comment": "Add criteria"}),
    )
    .await?;
    wait_for(&d, &sid, |_| count(state, "checks") == 5).await?;
    let prompts = std::fs::read_to_string(state.join("spec.log"))?;
    assert!(
        prompts
            .lines()
            .nth(4)
            .is_some_and(|p| p.contains("Add criteria"))
    );
    d.shutdown().await;
    Ok(())
}

/// A spec step whose writer's contract is Cards, not Text, captures `docs/product-spec.md` by
/// an exact path and protects it: a pass locks it, sealed in the CAS, and the build step,
/// whose node captures the same file, has its change put back and refused once, as for a
/// declared document.
#[tokio::test]
async fn a_document_the_step_captures_by_an_exact_path_is_locked_like_a_declared_one() -> TestResult
{
    captured_document_is_locked(false).await
}

/// The same in a Git workspace, where the file is read from the step's branch byte for byte.
#[tokio::test]
async fn in_git_a_document_the_step_captures_is_locked_byte_for_byte() -> TestResult {
    captured_document_is_locked(true).await
}

async fn captured_document_is_locked(in_git: bool) -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    if in_git {
        let ws = dirs.1.path();
        git(ws, &["init", "-q", "-b", "main"])?;
        std::fs::write(ws.join("README.md"), "# Repo\n")?;
        git(ws, &["add", "-A"])?;
        git(ws, &["commit", "-q", "-m", "init"])?;
    }
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*CHECK_SPEC*) echo approved ;;\n\
         *WRITE_PLAN*) mkdir -p docs; printf '# Spec\\n' > docs/product-spec.md; echo written ;;\n\
         *BUILD*) echo build >> \"$d/build.log\"; printf 'changed\\n' > docs/product-spec.md; echo built ;;\nesac\n",
        dirs.2.path().display()
    );
    let d = boot_with(&dirs, &script).await?;
    let (cards, any) = (json!({"kind": "cards"}), json!({"kind": "any"}));
    add_agents(
        &d,
        &dirs,
        &[
            ("agt_plan", "WRITE_PLAN", &cards),
            ("agt_build", "BUILD", &any),
        ],
    )
    .await?;
    let doc = "docs/product-spec.md";
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let flow = json!({
        "schema_version": 1, "flow_id": "flw_chk", "name": "chk", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "spec", "order_index": 1, "title": "spec", "description": "", "output_kind": "Text",
                "check_by": "n_check", "protected_documents": [doc], "forbid_protected_doc_edits": true},
            {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any"}],
        "agents": [
            {"node_id": "n_plan", "label": "n_plan", "agent_id": "agt_plan", "turn_id": "spec", "output_kind": "Text", "output_globs": [doc], "position": {"x": 1, "y": 0}},
            spec_agents()[1].clone(),
            {"node_id": "n_build", "label": "n_build", "agent_id": "agt_build", "turn_id": "build", "output_globs": [doc], "position": {"x": 2, "y": 0}}],
        "connections": [link("e1", "start", "out", "n_plan"), link("e2", "n_plan", "text", "n_check"), link("e3", "n_plan", "text", "n_build")],
        "inputs": [], "loops": [],
    });
    let project = add_flow_and_project(&d, &dirs, flow).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_chk", "title": "c", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let s = ok(&d, Method::POST, "/api/sessions", req).await?;
    let sid = s["id"].as_str().ok_or("no session id")?.to_owned();
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let locked = s.protected_documents.clone().unwrap_or_default();
    assert_eq!(
        locked.iter().map(|l| l.path.as_str()).collect::<Vec<_>>(),
        [doc]
    );
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    assert!(
        store
            .asset_store()
            .blob_path(&locked[0].content_hash)?
            .exists()
    );
    let docs = store.paths().session_docs_dir(&s.id).ok_or("no docs dir")?;
    assert_eq!(std::fs::read(docs.join(doc))?, b"# Spec\n");
    assert_eq!(count(dirs.2.path(), "build.log"), 2);
    d.shutdown().await;
    Ok(())
}

fn git_show(dir: &Path, object: &str) -> Result<String, Box<dyn std::error::Error>> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["show", object])
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", config.parent().ok_or("no sandbox home")?)
        .stdin(std::process::Stdio::null())
        .output()?;
    assert!(out.status.success(), "git {args:?}: {out:?}");
    Ok(())
}

/// In a Git workspace with documents synced to the repository and a spec: the checker passes
/// on the `spec.md` the writer committed on the session branch (not in the user's checkout).
/// The card agent then changes the locked document in the repository on its first attempt:
/// its merge brings nothing back (the document is put back, the spec keeps its version) and
/// the card is refused once, then leaves it and passes.
#[tokio::test]
async fn in_git_the_checker_reads_the_session_branch_and_a_card_cannot_change_a_locked_document()
-> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (ws, state) = (dirs.1.path(), dirs.2.path());
    git(ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    git(ws, &["add", "-A"])?;
    git(ws, &["commit", "-q", "-m", "init"])?;
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n\
         *CHECK_SPEC*) echo x >> \"$d/checks\"; if [ -f spec.md ]; then echo approved; else printf 'rejected\\nthere is no spec\\n'; fi ;;\n\
         *BUILD*) if [ ! -f \"$d/build.log\" ]; then mkdir -p docs; printf 'changed\\n' > docs/spec.md; fi; \
         echo build >> \"$d/build.log\"; echo built ;;\n\
         *PLAN*) printf '%s\\n' '[{{\"code\":\"K-1\",\"title\":\"One\",\"brief\":\"First\"}}]' ;;\n\
         *WRITE_SPEC*) printf '# Spec\\n' > spec.md; echo written ;;\nesac\n",
        state.display()
    );
    let d = boot_with(&dirs, &script).await?;
    let any = json!({"kind": "any"});
    add_agents(
        &d,
        &dirs,
        &[("agt_plan", "PLAN", &any), ("agt_build", "BUILD", &any)],
    )
    .await?;
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let [writer, checker] = spec_agents();
    let flow = json!({
        "schema_version": 1, "flow_id": "flw_git", "name": "git", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [spec_step(None),
            {"id": "plan", "order_index": 2, "title": "plan", "description": "", "output_kind": "Cards"},
            {"id": "build", "order_index": 3, "title": "build", "description": "", "output_kind": "Any", "step_mode": "per_card_loop"}],
        "agents": [writer, checker,
            {"node_id": "n_plan", "label": "n_plan", "agent_id": "agt_plan", "turn_id": "plan", "position": {"x": 2, "y": 0}},
            {"node_id": "n_build", "label": "n_build", "agent_id": "agt_build", "turn_id": "build", "position": {"x": 3, "y": 0}}],
        "connections": [link("e1", "start", "out", "n_spec"), link("e2", "n_spec", "text", "n_check"),
            link("e3", "n_spec", "text", "n_plan"), link("e4", "n_plan", "text", "n_build")],
        "inputs": [], "loops": [],
    });
    let project = add_flow_and_project(&d, &dirs, flow).await?;
    let pid = project["id"].as_str().ok_or("no project id")?;
    let sync = json!({"settings": {"documents_of_record": true}});
    ok(&d, Method::PATCH, &format!("/api/projects/{pid}"), sync).await?;
    let spec = json!({"title": "Spec", "markdown_body": "# Draft", "author_label": null,
        "documents": [{"path": "product-spec.md", "content": "# Draft"}, {"path": "spec.md", "content": "draft\n"}]});
    let spec = ok(
        &d,
        Method::POST,
        &format!("/api/projects/{pid}/specs"),
        spec,
    )
    .await?;
    let req = json!({"project_id": pid, "flow_id": "flw_git", "title": "g", "brief": "Goal", "yolo_enabled": false,
        "turns": [], "max_rounds": 1, "delivery_policy": "Manual", "spec_id": spec["spec"]["id"], "skip_spec_turn": false});
    let sid = ok(&d, Method::POST, "/api/sessions", req).await?;
    let sid = sid["id"].as_str().ok_or("no session id")?;
    let s = wait_for(&d, sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(
        count(state, "checks"),
        1,
        "the checker saw the writer's commit"
    );
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    let docs = store.paths().session_docs_dir(&s.id).ok_or("no docs dir")?;
    assert_eq!(std::fs::read_to_string(docs.join("spec.md"))?, "# Spec\n");
    let bindings = s.folder_bindings.clone().unwrap_or_default();
    let branch = (bindings.iter().find_map(|b| b.session_branch.clone())).ok_or("no branch")?;
    assert_eq!(
        git_show(ws, &format!("{branch}:docs/spec.md"))?,
        "# Spec\n",
        "the session branch has the locked document back"
    );
    assert_eq!(
        s.spec_version,
        Some(1),
        "the card's change cut no spec version"
    );
    let build = s
        .turns
        .iter()
        .find(|t| t.title == "build")
        .ok_or("no build turn")?;
    let refused = (build.activity.iter()).filter(|a| a.text.starts_with("Refused once"));
    assert_eq!(
        (refused.count(), count(state, "build.log")),
        (1, 2),
        "{build:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// How the agent of the later step `build` changes the locked document.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    /// Appends to it on every attempt.
    Always,
    /// Moves it away on the first attempt and appends to it after.
    RenameFirst,
    /// Appends to it on the first attempt only: told it is locked, it leaves it after.
    FirstOnly,
}

/// A later Code step `build` (per card when `per_card`, after a plan of one card) whose agent
/// changes the locked `spec.md` at `target` as `edit` says, neither declared nor captured by
/// it, then `other`, which does not touch it; the document sync on when `sync`. Runs the
/// session in a Git workspace until it ends and checks: `build` is refused once with the file
/// named, asked again once and then passes; the session branch holds the locked text at
/// `target`; `other` passes at once.
async fn later_step_changes_the_locked_document(
    per_card: bool,
    sync: bool,
    edit: Edit,
    target: &str,
) -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let state = dirs.2.path();
    let (d, sid) = launch_later_step(&dirs, per_card, sync, edit, target).await?;
    let ws = dirs.1.path();
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let refusals = |title: &str| -> TestResult<Vec<String>> {
        let turn = s.turns.iter().find(|t| t.title == title).ok_or("no turn")?;
        let texts = turn.activity.iter().map(|a| a.text.clone());
        Ok(texts.filter(|t| t.starts_with("Refused once")).collect())
    };
    let build = refusals("build")?;
    assert!(
        build.len() == 1 && build[0].contains("'spec.md' was locked when step 'spec' passed"),
        "{build:?}"
    );
    assert_eq!(count(state, "build.log"), 2, "refused once, then ran again");
    assert_eq!(
        (refusals("other")?.len(), count(state, "other.log")),
        (0, 1)
    );
    let bindings = s.folder_bindings.clone().unwrap_or_default();
    let branch = (bindings.iter().find_map(|b| b.session_branch.clone())).ok_or("no branch")?;
    let held = git_show(ws, &format!("{branch}:{target}"))?;
    assert_eq!(
        held, "# Spec\n",
        "the locked text is back on the session branch"
    );
    d.shutdown().await;
    Ok(())
}

/// Starts the session of [`later_step_changes_the_locked_document`] in a new Git workspace
/// (`dirs`) and answers the daemon and the session's id. The fake CLI's `build` agent logs its
/// prompt to `build.prompt`.
async fn launch_later_step(
    dirs: &Dirs,
    per_card: bool,
    sync: bool,
    edit: Edit,
    target: &str,
) -> TestResult<(RunningDaemon, String)> {
    let (ws, state) = (dirs.1.path(), dirs.2.path());
    git(ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join("README.md"), "# Repo\n")?;
    git(ws, &["add", "-A"])?;
    git(ws, &["commit", "-q", "-m", "init"])?;
    let commit = "git add -A && GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -c user.name=T \
        -c user.email=t@t.invalid -c commit.gpgsign=false commit -q -m work";
    let append = format!("mkdir -p docs; echo changed >> {target}");
    let edit = match edit {
        Edit::Always => append,
        Edit::RenameFirst => {
            format!("if [ -f \"$d/build.log\" ]; then {append}; else git mv {target} moved.md; fi")
        }
        Edit::FirstOnly => format!("if [ ! -f \"$d/build.log\" ]; then {append}; fi"),
    };
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*CHECK_SPEC*) echo approved ;;\n\
         *BUILD*) echo \"$*\" | tr '\\n' ' ' >> \"$d/build.prompt\"; echo >> \"$d/build.prompt\"; \
         {edit}; echo x >> \"$d/build.log\"; echo x >> app.txt; {commit}; echo built ;;\n\
         *OTHER*) echo x >> \"$d/other.log\"; echo y >> other.txt; {commit}; echo done ;;\n\
         *PLAN*) printf '%s\\n' '[{{\"code\":\"K-1\",\"title\":\"One\",\"brief\":\"First\"}}]' ;;\n\
         *WRITE_SPEC*) printf '# Spec\\n' > spec.md; echo written ;;\nesac\n",
        state.display()
    );
    let d = boot_with(dirs, &script).await?;
    let (code, cards) = (json!({"kind": "code"}), json!({"kind": "any"}));
    let more = [
        ("agt_build", "BUILD", &code),
        ("agt_other", "OTHER", &code),
        ("agt_plan", "PLAN", &cards),
    ];
    add_agents(&d, dirs, &more).await?;
    let link = |id: &str, from: &str, to: &str| json!({"id": id, "from_node": from, "from_port": if from == "start" { "out" } else { "text" }, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let step = |id: &str, order: u32, kind: &str| json!({"id": id, "order_index": order, "title": id, "description": "", "output_kind": kind});
    let node = |id: &str, agent: &str, step: &str| json!({"node_id": id, "label": id, "agent_id": agent, "turn_id": step, "position": {"x": 2, "y": 0}});
    let [writer, checker] = spec_agents();
    let mut build = step("build", 3, "Code");
    let (mut turns, mut agents) = (vec![spec_step(None)], vec![writer, checker]);
    let mut connections = vec![
        link("e1", "start", "n_spec"),
        link("e2", "n_spec", "n_check"),
    ];
    if per_card {
        build["step_mode"] = json!("per_card_loop");
        turns.push(step("plan", 2, "Cards"));
        agents.push(node("n_plan", "agt_plan", "plan"));
        connections.extend([
            link("e3", "n_spec", "n_plan"),
            link("e4", "n_plan", "n_build"),
        ]);
    } else {
        connections.push(link("e4", "n_spec", "n_build"));
    }
    turns.extend([build, step("other", 4, "Code")]);
    agents.extend([
        node("n_build", "agt_build", "build"),
        node("n_other", "agt_other", "other"),
    ]);
    connections.push(link("e5", "n_build", "n_other"));
    let flow = json!({
        "schema_version": 1, "flow_id": "flw_lock", "name": "lock", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "agents": agents, "connections": connections, "inputs": [], "loops": [],
    });
    let project = add_flow_and_project(&d, dirs, flow).await?;
    let pid = project["id"].as_str().ok_or("no project id")?;
    if sync {
        let on = json!({"settings": {"documents_of_record": true}});
        ok(&d, Method::PATCH, &format!("/api/projects/{pid}"), on).await?;
    }
    let req = json!({"project_id": pid, "flow_id": "flw_lock", "title": "l", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let sid = ok(&d, Method::POST, "/api/sessions", req).await?;
    let sid = sid["id"].as_str().ok_or("no session id")?;
    Ok((d, sid.to_owned()))
}
/// A card whose agent changes the locked document again after it was put back stops cycling:
/// its agent was told the document is locked, and the second change blocks the card with the
/// conflict in plain words (its move to Blocked says it), with no third attempt, and the
/// person finds it in Needs you. The locked text stays on the session branch.
#[tokio::test]
async fn in_git_a_card_that_changes_a_locked_document_again_waits_for_the_person() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, sid) = launch_later_step(&dirs, true, false, Edit::Always, "spec.md").await?;
    let blocked = |s: &Session| (s.cards.iter()).any(|c| c.column == BoardColumn::Blocked);
    let s = wait_for(&d, &sid, blocked).await?;
    let state = dirs.2.path();
    let prompts = std::fs::read_to_string(state.join("build.prompt"))?;
    assert!(
        prompts.contains("Locked document: `spec.md`."),
        "the card's agent is told the document is locked: {prompts}"
    );
    assert_eq!(count(state, "build.log"), 2, "refused once, then blocked");
    let card = s.cards.iter().find(|c| c.code == "K-1").ok_or("no card")?;
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(dirs.1.path()).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let stored = (store.db().event_store())
        .replay(&filter, 0, u32::MAX)
        .await?;
    let why = stored.iter().rev().find_map(|e| {
        let EventPayload::Session(SessionEvent::CardMoved {
            card_id,
            to,
            comment,
            ..
        }) = &e.payload
        else {
            return None;
        };
        (card_id == &card.id && *to == BoardColumn::Blocked).then(|| comment.clone())
    });
    assert_eq!(
        why.flatten().as_deref(),
        Some(
            "Card K-1 changed the locked 'spec.md' again after it was put back: its work and that \
             document disagree. Decide which is right, then retry the card: change the card so \
             its work follows that document, or revise it in the step that locked it."
        )
    );
    let items = ok(&d, Method::GET, "/api/attention", Value::Null).await?;
    let waiting = (items["items"].as_array().into_iter().flatten())
        .any(|i| i["card_code"] == "K-1" && i["kind"] == "BlockedCard");
    assert!(waiting, "the blocked card is in Needs you: {items}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(count(state, "build.log"), 2, "no attempt after the block");
    d.shutdown().await;
    Ok(())
}

/// Sync off, a whole step: the first attempt moves the locked file away (a rename), the second
/// edits it; each time it is put back on the session branch.
#[tokio::test]
async fn in_git_a_later_step_that_changes_a_locked_document_it_does_not_declare_is_refused()
-> TestResult {
    later_step_changes_the_locked_document(false, false, Edit::RenameFirst, "spec.md").await
}

/// Sync off, a card's unit that changes the document on its first attempt only: put back on its
/// card branch, so its merge brings the locked text.
#[tokio::test]
async fn in_git_a_card_that_changes_a_locked_document_is_refused_and_merges_the_locked_text()
-> TestResult {
    later_step_changes_the_locked_document(true, false, Edit::FirstOnly, "spec.md").await
}

/// Sync on, a whole step that changes the locked document where the sync keeps it (under the
/// documents path) is refused and the document put back there.
#[tokio::test]
async fn with_the_sync_on_a_later_step_that_changes_a_locked_document_is_refused() -> TestResult {
    later_step_changes_the_locked_document(false, true, Edit::Always, "docs/spec.md").await
}

/// A fake CLI whose writer logs its prompts and whose checker runs `checker` (shell).
fn checker_script(dirs: &Dirs, checker: &str) -> String {
    format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*CHECK_SPEC*) echo x >> \"$d/checks\"; {checker} ;;\n\
         *WRITE_SPEC*) echo \"$*\" | tr '\\n' ' ' >> \"$d/spec.log\"; echo >> \"$d/spec.log\"; printf '# Spec\\n' > spec.md; echo written ;;\n\
         *BUILD*) echo built ;;\nesac\n",
        dirs.2.path().display()
    )
}

fn spec_of(s: &Session) -> TestResult<&flow_contracts::SessionTurn> {
    Ok(s.turns
        .iter()
        .find(|t| t.title == "spec")
        .ok_or("no spec turn")?)
}

#[tokio::test]
async fn stop_now_during_a_check_records_no_check_and_resume_runs_the_checker_again() -> TestResult
{
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let state = dirs.2.path();
    std::fs::write(state.join("slow"), "")?;
    let checker = "if [ -f \"$d/slow\" ]; then touch \"$d/checking\"; sleep 30; fi; echo approved";
    let d = boot_with(&dirs, &checker_script(&dirs, checker)).await?;
    let sid = launch(&d, &dirs, None, false).await?;
    for _ in 0..300 {
        if state.join("checking").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(state.join("checking").exists(), "the checker never started");
    let stop = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/stop-now"),
        Value::Null,
    )
    .await?;
    assert_eq!(stop.0, StatusCode::ACCEPTED);
    let stopped = wait_for(&d, &sid, |s| {
        s.status == SessionStatus::Paused
            && spec_of(s).is_ok_and(|t| {
                t.spec_checks.is_some()
                    || t.activity
                        .iter()
                        .any(|a| a.text.starts_with("The check stopped"))
            })
    })
    .await?;
    let spec = spec_of(&stopped)?;
    assert_eq!(spec.spec_checks, None, "no failed check was recorded");
    assert_eq!((count(state, "checks"), count(state, "spec.log")), (1, 1));
    std::fs::remove_file(state.join("slow"))?;
    let resume = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/resume"),
        Value::Null,
    )
    .await?;
    assert_eq!(resume.0, StatusCode::ACCEPTED);
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let passed: Vec<bool> = (spec_of(&s)?.spec_checks.iter().flatten())
        .map(|c| c.passed)
        .collect();
    assert_eq!(passed, [true]);
    // The checker ran again; the writers did not revise.
    assert_eq!((count(state, "checks"), count(state, "spec.log")), (2, 1));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_checker_that_crashes_or_runs_out_of_quota_puts_the_step_in_needs_you_without_a_revise()
-> TestResult {
    for checker in [
        "echo 'the checker crashed' >&2; exit 3",
        "echo 'quota exhausted' >&2; exit 3",
        "printf '%s\\n' '{\"type\":\"quota\",\"status\":\"exhausted\",\"provider\":\"fake-cli\"}'",
    ] {
        checker_fails(checker).await?;
    }
    Ok(())
}

async fn checker_fails(checker: &str) -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let state = dirs.2.path();
    let d = boot_with(&dirs, &checker_script(&dirs, checker)).await?;
    let sid = launch(&d, &dirs, None, false).await?;
    let s = wait_for(&d, &sid, waits_for_check).await?;
    let spec = spec_of(&s)?;
    assert_eq!(spec.spec_checks, None, "no failed check was recorded");
    assert!(
        spec.activity
            .iter()
            .any(|a| a.text.starts_with("The check could not run: ")),
        "{:?}",
        spec.activity
    );
    // Give a wrongly revising driver the time to start the writers again.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!((count(state, "checks"), count(state, "spec.log")), (1, 1));
    // Still waiting after a restart, until a person goes on anyway.
    d.shutdown().await;
    let d = boot_with(&dirs, &checker_script(&dirs, checker)).await?;
    wait_for(&d, &sid, waits_for_check).await?;
    let tid = spec_turn(&s)?;
    let turn = format!("/api/sessions/{sid}/turns/{tid}");
    ok(
        &d,
        Method::POST,
        &format!("{turn}/go-on-anyway"),
        Value::Null,
    )
    .await?;
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(spec_of(&s)?.spec_unchecked, Some(true));
    assert_eq!((count(state, "checks"), count(state, "spec.log")), (1, 1));
    d.shutdown().await;
    Ok(())
}

/// The check could not run, then Retry (a revise with no comment) runs the checker alone again.
#[tokio::test]
async fn retry_after_a_check_that_could_not_run_runs_only_the_checker_again() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let state = dirs.2.path();
    std::fs::write(state.join("crash"), "")?;
    let checker =
        "if [ -f \"$d/crash\" ]; then rm \"$d/crash\"; echo boom >&2; exit 3; fi; echo approved";
    let d = boot_with(&dirs, &checker_script(&dirs, checker)).await?;
    let sid = launch(&d, &dirs, None, false).await?;
    let tid = spec_turn(&wait_for(&d, &sid, waits_for_check).await?)?;
    let turn = format!("/api/sessions/{sid}/turns/{tid}");
    ok(&d, Method::POST, &format!("{turn}/revise"), Value::Null).await?;
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let spec = spec_of(&s)?;
    let passed: Vec<bool> = spec
        .spec_checks
        .iter()
        .flatten()
        .map(|c| c.passed)
        .collect();
    assert_eq!(passed, [true]);
    assert!(spec.activity.iter().any(|a| a.text == "Retry the check"));
    assert_eq!((count(state, "checks"), count(state, "spec.log")), (2, 1));
    d.shutdown().await;
    Ok(())
}

/// A checker run cancelled through the run API (the session going on) waits for a person.
#[tokio::test]
async fn a_checker_cancelled_through_the_run_api_waits_for_a_person() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let state = dirs.2.path();
    let checker = "touch \"$d/checking\"; sleep 30; echo approved";
    let d = boot_with(&dirs, &checker_script(&dirs, checker)).await?;
    let sid = launch(&d, &dirs, None, false).await?;
    for _ in 0..300 {
        if state.join("checking").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let runs = d
        .state()
        .run_manager
        .session_runs(&flow_contracts::SessionId::new(sid.clone()))
        .await;
    let run_id = runs.first().ok_or("the checker never started")?;
    let cancel = send(
        &d,
        Method::POST,
        &format!("/api/runs/{run_id}/cancel"),
        Value::Null,
    )
    .await?;
    assert_eq!(cancel.0, StatusCode::OK);
    let s = wait_for(&d, &sid, waits_for_check).await?;
    let spec = spec_of(&s)?;
    assert_eq!(spec.spec_checks, None, "no failed check was recorded");
    assert!(
        spec.activity.iter().any(|a| a
            .text
            .starts_with("The check could not run: the check was cancelled")),
        "{:?}",
        spec.activity
    );
    assert_eq!((count(state, "checks"), count(state, "spec.log")), (1, 1));
    d.shutdown().await;
    Ok(())
}

/// How the build step's checker of [`launch_locked_spec`] rejects the work.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rejects {
    /// The same finding every time.
    Same,
    /// Another finding each time.
    Other,
}

/// Starts a session whose spec step passes its check (locking `spec.md`) and whose build step,
/// checked by `n_bcheck` with three revisions allowed, follows that locked spec. The build
/// checker rejects as `rejects` says until check `pass_at`; the builder logs each prompt to
/// `build.prompt`.
async fn launch_locked_spec(
    dirs: &Dirs,
    rejects: Rejects,
    pass_at: Option<u32>,
) -> TestResult<(RunningDaemon, String)> {
    let state = dirs.2.path();
    if let Some(n) = pass_at {
        std::fs::write(state.join("bpass_at"), n.to_string())?;
    }
    let finding = match rejects {
        Rejects::Same => "printf 'rejected\\nTests are  missing\\n'",
        Rejects::Other => "printf 'rejected\\ntests are missing in part %s\\n' \"$n\"",
    };
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*CHECK_SPEC*) echo approved ;;\n\
         *CHECK_BUILD*) echo x >> \"$d/bchecks\"; n=$(wc -l < \"$d/bchecks\")\n  \
         if [ -f \"$d/bpass_at\" ] && [ \"$n\" -ge \"$(cat \"$d/bpass_at\")\" ]; then echo approved; \
         else {finding}; fi ;;\n\
         *BUILD*) echo \"$*\" | tr '\\n' ' ' >> \"$d/build.prompt\"; echo >> \"$d/build.prompt\"; \
         echo x >> app.txt; echo built ;;\n\
         *WRITE_SPEC*) printf '# Spec\\n' > spec.md; echo written ;;\nesac\n",
        state.display()
    );
    let d = boot_with(dirs, &script).await?;
    let (any, verdict) = (json!({"kind": "any"}), json!({"kind": "verdict"}));
    let more = [
        ("agt_build", "BUILD", &any),
        ("agt_bcheck", "CHECK_BUILD", &verdict),
    ];
    add_agents(&d, dirs, &more).await?;
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let node = |id: &str, agent: &str, kind: &str| json!({"node_id": id, "label": id, "agent_id": agent, "turn_id": "build", "output_kind": kind, "position": {"x": 2, "y": 0}});
    let [writer, checker] = spec_agents();
    let flow = json!({
        "schema_version": 1, "flow_id": "flw_lspec", "name": "lspec", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [spec_step(None), {"id": "build", "order_index": 2, "title": "build", "description": "",
            "output_kind": "Any", "check_by": "n_bcheck", "max_check_retries": 3}],
        "agents": [writer, checker, node("n_build", "agt_build", "Any"), node("n_bcheck", "agt_bcheck", "Verdict")],
        "connections": [link("e1", "start", "out", "n_spec"), link("e2", "n_spec", "text", "n_check"),
            link("e3", "n_spec", "text", "n_build"), link("e4", "n_build", "text", "n_bcheck")],
        "inputs": [], "loops": [],
    });
    let project = add_flow_and_project(&d, dirs, flow).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_lspec", "title": "l", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let sid = ok(&d, Method::POST, "/api/sessions", req).await?;
    let sid = sid["id"].as_str().ok_or("no session id")?;
    Ok((d, sid.to_owned()))
}

/// The pending questions of session `sid`.
async fn pending_questions(
    d: &RunningDaemon,
    sid: &str,
) -> TestResult<Vec<flow_contracts::UserQuestion>> {
    let uri = format!("/api/sessions/{sid}/questions");
    let listed: flow_contracts::SessionQuestionsResponse =
        serde_json::from_value(ok(d, Method::GET, &uri, Value::Null).await?)?;
    Ok(listed
        .questions
        .into_iter()
        .filter(|q| q.answer.is_none())
        .collect())
}

/// Waits until the build step waits for the person, and answers its one question.
async fn the_locked_spec_question(
    d: &RunningDaemon,
    sid: &str,
) -> TestResult<flow_contracts::UserQuestion> {
    let waits = |s: &Session| {
        s.status == SessionStatus::NeedsYou
            && (s.turns.iter()).any(|t| t.title == "build" && t.status == TurnStatus::WaitingForYou)
    };
    wait_for(d, sid, waits).await?;
    // The question follows the turn's wait.
    let mut asked = Vec::new();
    for _ in 0..50 {
        asked = pending_questions(d, sid).await?;
        if !asked.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(asked.len(), 1, "one question: {asked:?}");
    let q = asked.pop().ok_or("no question")?;
    assert_eq!(q.choices, ["Unlock the spec", "Accept the work"]);
    assert!(
        q.rationale.contains("Tests are  missing") || q.rationale.contains("Tests are missing"),
        "{}",
        q.rationale
    );
    Ok(q)
}

async fn answer(
    d: &RunningDaemon,
    sid: &str,
    q: &flow_contracts::UserQuestion,
    choice: &str,
) -> TestResult {
    let body = json!({"answers": [{"question_id": q.id, "mode": "choice", "answer": choice}]});
    ok(
        d,
        Method::POST,
        &format!("/api/sessions/{sid}/questions/answer"),
        body,
    )
    .await?;
    Ok(())
}

/// UIFIX wave 6, decision 11: a step that follows a locked spec, rejected twice by its check for
/// the same reason, stops revising and asks the person once: "Accept the work" lets the work
/// through with no third check, and the spec stays locked.
#[tokio::test]
async fn a_locked_spec_asks_after_the_second_identical_rejection_and_accept_lets_it_through()
-> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, sid) = launch_locked_spec(&dirs, Rejects::Same, None).await?;
    let q = the_locked_spec_question(&d, &sid).await?;
    let state = dirs.2.path();
    assert_eq!(
        (count(state, "bchecks"), count(state, "build.prompt")),
        (2, 2)
    );
    // Nobody else decides it: "You decide", the default and "you decide the rest" leave it open.
    let uri = format!("/api/sessions/{sid}/questions/answer");
    for mode in ["you_decide", "default"] {
        let body = json!({"answers": [{"question_id": q.id, "mode": mode}]});
        let (status, said) = send(&d, Method::POST, &uri, body).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{mode}: {said}");
    }
    let (status, said) = send(&d, Method::POST, &uri, json!({"you_decide_rest": true})).await?;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
    assert_eq!(pending_questions(&d, &sid).await?.len(), 1);
    answer(&d, &sid, &q, "Accept the work").await?;
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    assert_eq!(
        (count(state, "bchecks"), count(state, "build.prompt")),
        (2, 2)
    );
    assert!(pending_questions(&d, &sid).await?.is_empty());
    let locked = s.protected_documents.clone().unwrap_or_default();
    assert_eq!(
        locked.iter().map(|l| l.path.as_str()).collect::<Vec<_>>(),
        ["spec.md"]
    );
    d.shutdown().await;
    Ok(())
}

/// "Unlock the spec" unlocks it and revises the step with the check's finding; the next check
/// passes and the session completes.
#[tokio::test]
async fn unlocking_the_spec_revises_the_step_with_the_spec_unlocked() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, sid) = launch_locked_spec(&dirs, Rejects::Same, Some(3)).await?;
    let q = the_locked_spec_question(&d, &sid).await?;
    answer(&d, &sid, &q, "Unlock the spec").await?;
    let s = wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let state = dirs.2.path();
    assert_eq!(
        (count(state, "bchecks"), count(state, "build.prompt")),
        (3, 3)
    );
    let prompts = std::fs::read_to_string(state.join("build.prompt"))?;
    let third = prompts.lines().nth(2).ok_or("no third prompt")?;
    assert!(
        third.contains("The spec is unlocked now") && third.contains("missing"),
        "{third}"
    );
    assert!(!third.contains("Locked document"), "{third}");
    assert!(s.protected_documents.unwrap_or_default().is_empty());
    d.shutdown().await;
    Ok(())
}

/// Rejections for different reasons keep revising as before, and no question is asked.
#[tokio::test]
async fn different_rejections_of_a_locked_spec_step_keep_revising() -> TestResult {
    let dirs: Dirs = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let (d, sid) = launch_locked_spec(&dirs, Rejects::Other, Some(3)).await?;
    wait_for(&d, &sid, |s| s.status == SessionStatus::Completed).await?;
    let state = dirs.2.path();
    assert_eq!(
        (count(state, "bchecks"), count(state, "build.prompt")),
        (3, 3)
    );
    let uri = format!("/api/sessions/{sid}/questions");
    let listed: flow_contracts::SessionQuestionsResponse =
        serde_json::from_value(ok(&d, Method::GET, &uri, Value::Null).await?)?;
    assert!(listed.questions.is_empty(), "{:?}", listed.questions);
    d.shutdown().await;
    Ok(())
}

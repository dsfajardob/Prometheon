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

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AssetStore, CliProviderDetector, EventFilter, EventPayload, EventStore,
    FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState, Session,
    SessionEvent, SessionStatus, TurnStatus,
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
    let (state, cli) = (dirs.2.path(), dirs.2.path().join("hermes"));
    let script = format!(
        "#!/bin/sh\nd='{}'\ncase \"$*\" in\n*CHECK_SPEC*) echo x >> \"$d/checks\"; n=$(wc -l < \"$d/checks\")\n  \
         if [ -f \"$d/pass_at\" ] && [ \"$n\" -ge \"$(cat \"$d/pass_at\")\" ]; then echo approved; \
         else echo 'rejected: acceptance criteria are not measurable'; fi ;;\n\
         *WRITE_SPEC*) echo \"$*\" | tr '\\n' ' ' >> \"$d/spec.log\"; echo >> \"$d/spec.log\"; printf '# Spec\\n' > spec.md; echo written ;;\n\
         *BUILD*) echo build >> \"$d/build.log\"; printf 'changed\\n' > spec.md; echo built ;;\nesac\n",
        state.display()
    );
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
    for (id, prompt, contract) in [
        ("agt_spec", "WRITE_SPEC", &text),
        ("agt_check", "CHECK_SPEC", &json!({"kind": "verdict"})),
        ("agt_build", "BUILD", &text),
    ] {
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
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_chk", "name": "chk", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [
            {"id": "spec", "order_index": 1, "title": "spec", "description": "", "output_kind": "Text", "check_by": "n_check",
                "max_check_retries": retries, "protected_documents": ["spec.md"], "forbid_protected_doc_edits": true},
            {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": "Any"}],
        "agents": [
            {"node_id": "n_spec", "label": "n_spec", "agent_id": "agt_spec", "turn_id": "spec", "position": {"x": 1, "y": 0}},
            {"node_id": "n_check", "label": "n_check", "agent_id": "agt_check", "turn_id": "spec", "output_kind": "Verdict", "position": {"x": 1, "y": 1}},
            {"node_id": "n_build", "label": "n_build", "agent_id": "agt_build", "turn_id": "build", "position": {"x": 2, "y": 0}}],
        "connections": [link("e1", "start", "out", "n_spec"), link("e2", "n_spec", "text", "n_check"), link("e3", "n_spec", "text", "n_build")],
        "inputs": [], "loops": [],
    }))?;
    ok(
        d,
        Method::POST,
        "/api/flows",
        serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?,
    )
    .await?;
    let project = ok(
        d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": dirs.1.path()}),
    )
    .await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_chk", "title": "c", "brief": "Goal",
        "yolo_enabled": yolo, "yolo": {"auto_resolve_gates": ["approve_card"]}, "turns": [], "max_rounds": 1});
    let s = ok(d, Method::POST, "/api/sessions", req).await?;
    Ok(s["id"].as_str().ok_or("no session id")?.to_owned())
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
    let item = items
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

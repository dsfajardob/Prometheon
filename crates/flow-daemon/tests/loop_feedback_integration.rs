#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A loop's feedback in a per-card run, over a fake CLI in a temp Git repository: a per-card
//! step whose entry router and whose loop both feed the owner's `feedback` port (the route
//! listed first). The checker rejects once: the owner's next round reads that rejection, as in
//! a whole-flow run, where the loop's value comes last and wins.

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    BoardColumn, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(std::path::PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            version: Some("1.0.0-fake".to_owned()),
            checked_versions: None,
            checked_version_notice: None,
            installed: true,
            login: LoginState::SignedIn,
            resolved_path: Some(self.0.clone()),
        }]
    }
}

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {body}").into());
    }
    Ok(body)
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .status()?
        .success();
    ok.then_some(())
        .ok_or_else(|| format!("git {args:?} failed").into())
}

fn link(id: &str, from: (&str, &str), to: (&str, &str), kind: &str) -> Value {
    json!({"id": id, "from_node": from.0, "from_port": from.1, "to_node": to.0, "to_port": to.1, "kind": kind, "interaction": "OutputHandoff"})
}

/// The fake CLI: the planner gives card K-1; the owner saves each prompt it is given as
/// `<root>/owner.<n>`; the checker logs each call and rejects with a marked sentence once,
/// then approves.
fn fake_cli(root: &Path) -> TestResult<std::path::PathBuf> {
    let (cli, r) = (root.join("hermes"), root.display());
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n\
         *OWNER_WORK*) n=$(ls '{r}' | grep -c '^owner\\.'); printf '%s' \"$*\" > '{r}'/owner.$n; echo built ;;\n\
         *CHECK_WORK*) echo check >> '{r}/checks.log';\n\
           if [ -f '{r}/checked' ]; then echo approved; else touch '{r}/checked'; echo 'rejected: MARK-7731 the login test fails'; fi ;;\n\
         *MAKE_CARDS*) printf '%s\\n' '[{{\"code\":\"K-1\",\"title\":\"One\",\"brief\":\"x\"}}]' ;;\n\
         esac\n"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    Ok(cli)
}

#[tokio::test]
async fn a_checkers_rejection_reaches_the_owner_in_the_next_round_of_a_per_card_loop() -> TestResult
{
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "base"])?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(fake_cli(&root)?));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let project = send(&d, Method::POST, "/api/projects", req).await?;

    let mut agents = Vec::new();
    for (node, step, prompt, parent) in [
        ("n_plan", "plan", "MAKE_CARDS", None),
        (
            "owner",
            "build",
            "OWNER_WORK feedback=[{{feedback}}]",
            Some("rounds"),
        ),
        ("checker", "build", "CHECK_WORK", Some("rounds")),
    ] {
        let tools = json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
        let profile = json!({"project_id": null, "name": format!("Loop test {node}"), "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let body = send(&d, Method::POST, "/api/agents", profile).await?;
        agents.push(json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": step, "parent_loop_id": parent, "position": {"x": 1, "y": 0}}));
    }
    let policy = json!({"max_iterations": 3, "max_duration_ms": null, "max_loop_tokens": null, "max_run_tokens": null,
        "break_on_quota_warning": false, "until_data": [], "exit_when": "approved == true"});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_loop", "name": "loop", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"},
            {"id": "build", "order_index": 2, "title": "build", "description": "", "step_mode": "per_card_loop"}],
        "routers": [{"node_id": "rt", "label": "rt", "turn_id": "build", "position": {"x": 2, "y": 0}, "routes": [{"id": "rest", "is_default": true}]}],
        "loops": [{"node_id": "rounds", "label": "rounds", "turn_id": "build", "member_node_ids": ["owner", "checker"], "policy": policy, "position": {"x": 3, "y": 1}}],
        "agents": agents, "inputs": [], "code_nodes": [],
        // The route into the owner's `feedback` comes before the loop's continue into it.
        "connections": [
            link("e_plan", ("start", "out"), ("n_plan", "prompt"), "Forward"),
            link("e_rt", ("n_plan", "text"), ("rt", "in"), "Forward"),
            link("e_loop", ("n_plan", "text"), ("rounds", "in"), "Forward"),
            link("e_route", ("rt", "rest"), ("owner", "feedback"), "Forward"),
            link("e_continue", ("rounds", "continue"), ("owner", "feedback"), "Forward"),
            link("e_check", ("owner", "text"), ("checker", "prompt"), "Forward"),
            link("e_back", ("checker", "text"), ("rounds", "feedback"), "LoopBack"),
        ],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    send(&d, Method::POST, "/api/flows", graph).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_loop", "title": "l", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();

    let mut done = false;
    for _ in 0..300 {
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?)?;
        if s.cards.len() == 1 && s.cards.iter().all(|c| c.column == BoardColumn::Done) {
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap_or_default();
    let (first, second) = (read("owner.0"), read("owner.1"));
    assert!(
        done,
        "K-1 never finished; owner prompts: {first:?} / {second:?}"
    );
    // Round 1 reads the plan through the route; round 2 the checker's rejection, not the plan.
    let plan = "\"code\":\"K-1\"";
    assert!(
        first.contains(plan) && !first.contains("MARK-7731"),
        "round 1: {first}"
    );
    assert!(
        second.contains("MARK-7731") && !second.contains(plan),
        "round 2: {second}"
    );
    // The approval in round 2 ended the loop: no third round.
    assert_eq!(
        (read("owner.2"), read("checks.log").lines().count()),
        (String::new(), 2)
    );
    Ok(())
}

/// In a session, an agent whose prompt ends in `{{brief}}` is given the answer of the agent
/// connected to its prompt port as well as the session's brief, each once.
#[tokio::test]
async fn a_connected_answer_reaches_a_prompt_that_names_the_brief_in_a_session() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "base"])?;
    let cli = root.join("hermes");
    let r = root.display();
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n\
         *CHECK_SPEC*) printf '%s' \"$*\" > '{r}'/checker.txt; echo approved ;;\n\
         *WRITE_SPEC*) echo 'ARCH-5518 use one table' ;;\n\
         esac\n"
    );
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
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let project = send(&d, Method::POST, "/api/projects", req).await?;
    let mut agents = Vec::new();
    for (node, prompt) in [("arch", "WRITE_SPEC"), ("checker", "CHECK_SPEC {{brief}}")] {
        let tools = json!({"read": true, "edit": false, "shell": false, "web": false, "library_item_ids": []});
        let profile = json!({"project_id": null, "name": format!("Brief test {node}"), "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let body = send(&d, Method::POST, "/api/agents", profile).await?;
        agents.push(json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": "spec", "parent_loop_id": null, "position": {"x": 1, "y": 0}}));
    }
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_brief", "name": "brief", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "spec", "order_index": 1, "title": "spec", "description": ""}],
        "routers": [], "loops": [], "agents": agents, "inputs": [], "code_nodes": [],
        "connections": [
            link("e_arch", ("start", "out"), ("arch", "prompt"), "Forward"),
            link("e_check", ("arch", "text"), ("checker", "prompt"), "Forward"),
        ],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    send(&d, Method::POST, "/api/flows", graph).await?;
    let brief = "BRIEF-2290 add a login page";
    let req = json!({"project_id": project["id"], "flow_id": "flw_brief", "title": "b", "brief": brief, "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    send(&d, Method::POST, "/api/sessions", req).await?;
    let given = root.join("checker.txt");
    for _ in 0..300 {
        if given.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    let prompt = std::fs::read_to_string(&given).unwrap_or_default();
    assert_eq!(prompt.matches("ARCH-5518").count(), 1, "{prompt}");
    assert_eq!(prompt.matches("BRIEF-2290").count(), 1, "{prompt}");
    Ok(())
}

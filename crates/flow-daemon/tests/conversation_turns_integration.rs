#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A step that talks for turns (`conversation_turns`), over a fake CLI: its two agents, joined
//! by a talk line, take three turns in order, each prompt carrying what the other said; the
//! step counts every turn's tokens, an agreement hands on the answer agreed to, and a later
//! turn gets its speaker's session settings.

mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentConfigFile, AgentOverride, CliProviderDetector, ComposedPromptBundle, FlowConfigFile,
    FlowEngineBackend, FlowGraph, HarnessDetection, HarnessId, LoginState, NodeId, Project,
    ProjectId, Session, SessionId, SessionStatus, ToolGrantSet, TurnId,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    agent_executor::{PlannedNode, SessionRunContext, apply_session_context},
    plugin_context::PinnedContext,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(PathBuf);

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

/// The fake CLI (Node): logs one line per run in `turns.log` (its role, its turn, what it heard
/// and how often), reports 100 + 10 tokens, then answers as its role, numbered by how many times
/// that role spoke; at turn 3 of a brief asking `AGREE_AT_3` it agrees instead.
fn fake_cli(root: &Path) -> TestResult<PathBuf> {
    let (cli, r) = (root.join("hermes"), root.display());
    let script = format!(
        r"#!/usr/bin/env node
const fs = require('node:fs');
const p = process.argv.slice(2).join(' ');
const role = p.includes('ROLE_W') ? 'writer' : 'critic';
const log = '{r}/turns.log';
const before = fs.existsSync(log) ? fs.readFileSync(log, 'utf8') : '';
const n = before.split('\n').filter((l) => l.startsWith(role)).length + 1;
const said = p.match(/\w+-SAYS-\d/g) || [];
const heard = (said[0] || '-') + ' x' + said.length;
const turn = (p.match(/turn (\d) of (\d)/) || ['', '1', '-']).slice(1).join('/');
fs.appendFileSync(log, role + ' ' + turn + ' heard ' + heard + '\n');
const usage = {{ input_tokens: 100, output_tokens: 10 }};
console.log(JSON.stringify({{ type: 'usage', scope: 'total', usage }}));
const agree = p.includes('AGREE_AT_3') && turn.startsWith('3/');
console.log(agree ? 'AGREED' : role[0].toUpperCase() + '-SAYS-' + n);
"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    Ok(cli)
}

async fn boot(root: &Path) -> TestResult<(RunningDaemon, Value)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(fake_cli(root)?));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let project = send(&d, Method::POST, "/api/projects", req).await?;
    Ok((d, project))
}

async fn agent(d: &RunningDaemon, node: &str, prompt: &str) -> TestResult<Value> {
    let tools =
        json!({"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []});
    let profile = json!({"project_id": null, "name": format!("Talk {node}"), "role": "Worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": tools},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
    let body = send(d, Method::POST, "/api/agents", profile).await?;
    Ok(
        json!({"node_id": node, "label": node, "agent_id": body["id"], "turn_id": "talk", "output_kind": "Text",
        "output_globs": [], "position": {"x": 1, "y": 0}}),
    )
}

/// Runs the three-turn writer/critic step with `brief`: what `turns.log` holds and the session.
async fn talk(brief: &str) -> TestResult<(String, Session)> {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project) = boot(&root).await?;
    let agents = vec![
        agent(&d, "writer", "ROLE_W {{brief}}").await?,
        agent(&d, "critic", "ROLE_C {{brief}}").await?,
    ];
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_convo", "name": "convo", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "talk", "order_index": 1, "title": "talk", "description": "", "output_kind": "Text", "conversation_turns": 3}],
        "agents": agents, "inputs": [], "loops": [], "code_nodes": [],
        "connections": [{"id": "c1", "from_node": "start", "from_port": "out", "to_node": "writer", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
        "talk_lines": [{"id": "t1", "from_node": "writer", "to_node": "critic", "direction": "two_way", "turn_id": "talk"}],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    send(&d, Method::POST, "/api/flows", graph).await?;
    let req = json!({"project_id": project["id"], "flow_id": "flw_convo", "title": "t", "brief": brief, "yolo_enabled": true, "turns": [], "max_rounds": 1});
    let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();
    let mut last = None;
    for _ in 0..400 {
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?)?;
        let done = matches!(s.status, SessionStatus::Completed | SessionStatus::Failed);
        last = Some(s);
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    let turns = std::fs::read_to_string(root.join("turns.log")).unwrap_or_default();
    Ok((turns, last.ok_or("no session")?))
}

/// The step's output text and its token total, with the reason it failed if it did.
fn outcome(s: &Session) -> (Option<String>, u64, String) {
    let turn = s.turns.first();
    let output = turn
        .and_then(|t| t.outputs.last())
        .map(|o| o.summary.clone());
    let tokens = turn.map_or(0, |t| t.tokens.input_tokens + t.tokens.output_tokens);
    let why = format!(
        "{:?} {:?}",
        s.status,
        turn.map(|t| (&t.failure, &t.activity))
    );
    (output, tokens, why)
}

#[tokio::test]
async fn a_step_that_talks_for_three_turns_runs_them_in_order() -> TestResult {
    let (turns, s) = talk("Goal").await?;
    let (output, tokens, why) = outcome(&s);
    assert_eq!(
        turns,
        "writer 1/- heard - x0\ncritic 2/3 heard W-SAYS-1 x1\nwriter 3/3 heard C-SAYS-1 x1\n",
        "{why}"
    );
    assert_eq!(s.status, SessionStatus::Completed, "{why}");
    // Every turn's run counts in the step's tokens, the later turn's too.
    assert_eq!(tokens, 3 * 110, "{why}");
    assert!(output.is_some_and(|o| o.contains("W-SAYS-2")), "{why}");
    Ok(())
}

#[tokio::test]
async fn an_agreeing_last_turn_hands_on_the_answer_agreed_to() -> TestResult {
    let (turns, s) = talk("Goal AGREE_AT_3").await?;
    let (output, _, why) = outcome(&s);
    assert_eq!(turns.lines().count(), 3, "{turns}");
    assert_eq!(s.status, SessionStatus::Completed, "{why}");
    let output = output.unwrap_or_default();
    assert!(
        output.contains("C-SAYS-1") && !output.contains("AGREED"),
        "{output} {why}"
    );
    Ok(())
}

#[test]
fn a_later_turn_gets_its_speakers_session_settings() -> TestResult {
    let snapshot: AgentConfigFile = serde_json::from_str(include_str!(
        "../../../definitions/agents/agt_cli_codex.json"
    ))?;
    let project = Project {
        id: ProjectId::from("prj_01TESTPROJECT00000000000000"),
        name: "Demo".to_owned(),
        description: String::new(),
        root_path: PathBuf::from("/workspace/demo"),
        asset_output_subdir: ".".to_owned(),
        linked_folders: Vec::new(),
        core_instruction: String::new(),
        created_at_utc_ms: 0,
        updated_at_utc_ms: 0,
        available: None,
        settings: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };
    let (writer, copy) = (NodeId::new("writer"), NodeId::new("writer__turn3"));
    let no_sub_agents = AgentOverride {
        sub_agents: Some(false),
        ..AgentOverride::default()
    };
    let ctx = SessionRunContext {
        session_id: SessionId::new("ses_ctx"),
        turn_id: TurnId::new("trn_ctx"),
        brief: "Build it.".to_owned(),
        card: None,
        repair: None,
        feedback: None,
        no_send_back: BTreeSet::new(),
        resume: None,
        breakpoints: None,
        node_overrides: BTreeMap::from([(writer.clone(), no_sub_agents)]),
        owner_routes: Vec::new(),
        appetite: None,
        no_appetite: BTreeSet::new(),
        given: None,
        node_kinds: BTreeMap::new(),
        key_scope: None,
        handed_in: Default::default(),
        round_report: None,
        session_flow: None,
        folder_bases: Default::default(),
        earlier_tries: Default::default(),
        art_direction: None,
    };
    let kind = json!({ "Harness": { "cli_bin": "codex", "args_template": [], "prompt_template": "Write.", "output_globs": [] } });
    let node = |id: &str| json!({ "id": id, "label": id, "position": { "x": 0.0, "y": 0.0 }, "kind": kind, "inputs": [], "outputs": [] });
    let mut flow: FlowGraph = serde_json::from_value(
        json!({ "id": "f", "name": "f", "description": "", "edges": [],
        "nodes": [node("writer"), node("writer__turn3")] }),
    )?;
    let plan = || PlannedNode {
        snapshot: snapshot.clone(),
        prompt: ComposedPromptBundle::default(),
        consult_system_parts: None,
        grants: ToolGrantSet::default(),
        mcp_servers: Vec::new(),
        sub_agents: None,
        multi_agent: None,
        template: None,
        own_main_prompt: false,
        timeout_secs: None,
    };
    let mut planned = BTreeMap::from([(writer.clone(), plan()), (copy.clone(), plan())]);
    let pin = PinnedContext {
        parts: vec![("echo-plugin/ctx".to_owned(), "pinned facts".to_owned())],
        warnings: Vec::new(),
        files: Vec::new(),
    };
    let pinned = BTreeMap::from([(writer, pin)]);
    apply_session_context(
        &mut flow,
        &mut planned,
        &ctx,
        &project,
        &BTreeMap::new(),
        &pinned,
    );
    let turn3 = planned.get(&copy).ok_or("no plan for the later turn")?;
    assert_eq!(turn3.sub_agents, Some(false));
    let parts = &turn3.prompt.main_parts;
    assert!(
        parts.iter().any(|p| p.content.contains("pinned facts")),
        "{parts:?}"
    );
    Ok(())
}

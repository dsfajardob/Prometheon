#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A step that talks for turns (`conversation_turns`), over a fake CLI: its two agents, joined
//! by a talk line, take three turns in order, each prompt carrying what the other said, and the
//! session ends with the step's output from the last turn.

mod support;

use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId,
    LoginState, Session, SessionStatus,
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

/// The fake CLI (Node): logs one line per run in `turns.log` (its role, its turn, what it heard and how often), then
/// answers as its role, numbered by how many times that role spoke.
fn fake_cli(root: &Path) -> TestResult<std::path::PathBuf> {
    let (cli, r) = (root.join("hermes"), root.display());
    let script = format!(
        r#"#!/usr/bin/env node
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
console.log(role[0].toUpperCase() + '-SAYS-' + n);
"#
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

#[tokio::test]
async fn a_step_that_talks_for_three_turns_runs_them_in_order() -> TestResult {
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
    let req = json!({"project_id": project["id"], "flow_id": "flw_convo", "title": "t", "brief": "Goal", "yolo_enabled": true, "turns": [], "max_rounds": 1});
    let sid = send(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();
    let mut last = None;
    for _ in 0..400 {
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(send(&d, Method::GET, &uri, Value::Null).await?)?;
        if s.status == SessionStatus::Completed {
            last = Some(format!("{:?}", s.status));
            break;
        }
        if s.status == SessionStatus::Failed {
            let why: Vec<_> = s.turns.iter().map(|t| (&t.failure, &t.activity)).collect();
            last = Some(format!("{:?} {why:?}", s.status));
            break;
        }
        last = Some(format!("{:?} {:?}", s.status, s.turns));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    let turns = std::fs::read_to_string(root.join("turns.log")).unwrap_or_default();
    assert_eq!(
        turns,
        "writer 1/- heard - x0\ncritic 2/3 heard W-SAYS-1 x1\nwriter 3/3 heard C-SAYS-1 x1\n",
        "{last:?}"
    );
    assert_eq!(last.as_deref(), Some("Completed"));
    Ok(())
}

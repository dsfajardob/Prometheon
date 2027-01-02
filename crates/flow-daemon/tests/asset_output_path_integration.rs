#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! ASSETPATH-04D: a run works out each asset worker's output path. Fake `codex` CLIs in a
//! folder without Git (its nodes work in the folder itself, one after another): the names of a
//! card put in, the layer that wins, the worker in the root of its folder beside a plain Asset
//! agent in the project's `outputs`, a link on the way, and a name the app does not know.

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentOverride, AssetFolder, BoardColumn, CardSize, EdgeKind, FlowEdge, FlowGraph, FlowId,
    FlowNode, NodeId, NodeKind, NodePosition, OutputKind, PortId, SessionId, TurnId,
    WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, agent_executor::SessionRunContext,
    run_manager::RunLaunch, start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use sqlx::Row as _;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Stands in for the `prometheon-tool` helper: the same call on `/mcp` with the run's ticket.
const HELPER: &str = r"#!/usr/bin/env node
const [command, args = '{}'] = process.argv.slice(2);
const params = { name: command.replaceAll('-', '_'), arguments: JSON.parse(args) };
const body = JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params });
const headers = { authorization: `Bearer ${process.env.PROMETHEON_RUN_TICKET}`, 'content-type': 'application/json' };
(async () => {
  const res = await fetch(process.env.PROMETHEON_TOOL_URL, { method: 'POST', headers, body });
  const reply = await res.json();
  console.log(JSON.stringify(res.status !== 200 ? reply.code : reply.error ?? reply.result.structuredContent));
})();
";
const LINK: &str = "goes through a link. Choose a folder inside the project.";

fn write_exe(path: &Path, text: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text)?;
    Ok(std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(0o755),
    )?)
}

async fn send(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let resp = d.router().oneshot(req).await?;
    let bytes = to_bytes(resp.into_body(), 16 << 20).await?;
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn agent(d: &RunningDaemon, name: &str, output_path: Option<&str>) -> TestResult<String> {
    let worker = output_path.map(|p| json!({ "ways": ["template"], "output_path": p }));
    let runtime = json!({ "runtime_kind": "cli_harness", "provider": "Codex", "model": "gpt-5.4",
        "system_prompt": "", "main_prompt": "Make it.",
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] },
        "asset_worker": worker });
    let body = json!({ "project_id": null, "name": name, "role": "Maker", "avatar_cas_hash": null,
        "runtime": runtime, "output_contract": { "kind": "asset", "accepted_mimes": [] },
        "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": null } });
    let made = send(d, Method::POST, "/api/agents", body).await?;
    Ok(made["id"]
        .as_str()
        .ok_or_else(|| made.to_string())?
        .to_owned())
}

fn path_change(path: &str) -> TestResult<AgentOverride> {
    Ok(AgentOverride {
        asset_output_path: Some(AssetFolder::new(path)?),
        ..AgentOverride::default()
    })
}

fn flow(nodes: &[(&str, &str, Option<AgentOverride>)]) -> FlowGraph {
    let node = |id: &str, kind: NodeKind| {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        let (id, label, position) = (NodeId::from(id), id.to_owned(), NodePosition::default());
        let ui_meta = None;
        FlowNode {
            id,
            label,
            position,
            kind,
            inputs,
            outputs,
            ui_meta,
        }
    };
    let mut all = vec![node("start", NodeKind::Start {})];
    let mut edges = Vec::new();
    for (id, agent, overrides) in nodes {
        let kind = NodeKind::Agent {
            agent_id: Some((*agent).into()),
            overrides: overrides.clone(),
            output_globs: Vec::new(),
            required_output: Some(OutputKind::Text),
        };
        all.push(node(id, kind));
        edges.push(FlowEdge {
            id: format!("e_{id}"),
            source_node: NodeId::from("start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from(*id),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        });
    }
    all.push(node("end", NodeKind::End {}));
    let (id, name, description) = (FlowId::from("flw_paths"), "Paths".to_owned(), String::new());
    FlowGraph {
        id,
        name,
        description,
        nodes: all,
        edges,
        ui_meta: None,
    }
}

fn session(
    card: Option<Value>,
    node_overrides: Vec<(&str, AgentOverride)>,
) -> TestResult<SessionRunContext> {
    Ok(SessionRunContext {
        session_id: SessionId::new("ses_paths"),
        turn_id: TurnId::new("trn_paths"),
        brief: "Make the art.".to_owned(),
        card: card.map(serde_json::from_value).transpose()?,
        repair: None,
        feedback: None,
        no_send_back: Default::default(),
        resume: None,
        breakpoints: None,
        node_overrides: (node_overrides.into_iter())
            .map(|(n, o)| (NodeId::from(n), o))
            .collect(),
        owner_routes: Vec::new(),
        appetite: None,
        no_appetite: Default::default(),
        node_kinds: Default::default(),
        key_scope: None,
        given: None,
        handed_in: Default::default(),
        round_report: None,
        session_flow: None,
        folder_bases: Default::default(),
        art_direction: None,
        earlier_tries: std::collections::BTreeSet::new(),
    })
}

/// Starts `flow` in `ws` and waits for its end: the run's id and its details.
async fn run(
    d: &RunningDaemon,
    ws: &Path,
    flow: FlowGraph,
    session: Option<SessionRunContext>,
) -> TestResult<(String, Value)> {
    let launch = RunLaunch::Graph {
        flow: Box::new(flow),
        workspace_root: Some(ws.to_path_buf()),
        session: session.map(Box::new),
    };
    let started = d.state().run_manager.start_run(launch).await;
    let run = started.map_err(|e| format!("{e:?}"))?.run_id.to_string();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let got = send(d, Method::GET, &format!("/api/runs/{run}"), Value::Null).await?;
        let status = got["summary"]["status"].as_str().unwrap_or("").to_owned();
        if !matches!(status.as_str(), "Queued" | "Running") || std::time::Instant::now() > deadline
        {
            return Ok((run, got));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_run_works_out_each_workers_output_path_and_makes_its_folder_safely() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [bin, helper, rec, ws, data, outside] =
        ["bin", "helper", "rec", "ws", "data", "outside"].map(|d| root.join(d));
    for dir in [&bin, &helper, &rec, &ws, &data, &outside] {
        std::fs::create_dir_all(dir)?;
    }
    write_exe(&helper.join("prometheon-tool"), HELPER)?;
    let fake =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let (r, h, f) = (
        rec.display(),
        helper.display(),
        std::fs::canonicalize(fake)?.display().to_string(),
    );
    let shim = format!(
        "#!/bin/sh\nif [ -n \"$FLOW_NODE_ID\" ]; then\n  printf '%s\\n' \"$@\" >> '{r}'/\"$FLOW_NODE_ID\".args\n  export FAKE_CLI_HELPER_CALLS_FILE='{r}'/\"$FLOW_NODE_ID\".calls\nfi\nPATH='{h}':\"$PATH\" exec node '{f}' --provider codex \"$@\"\n"
    );
    write_exe(&bin.join("codex"), &shim)?;
    let detector =
        HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_millis(1_500));
    let config = DaemonConfig {
        data_dir: data,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
    let project = json!({ "name": "Art", "description": "", "root_path": ws, "asset_output_subdir": "outputs" });
    let project = send(&d, Method::POST, "/api/projects", project).await?;
    let project_id = project["id"]
        .as_str()
        .ok_or_else(|| project.to_string())?
        .to_owned();
    let carder = agent(&d, "Carder", Some("assets/{card}/{round}")).await?;
    let by_node = agent(&d, "Node", Some("own")).await?;
    let by_project = agent(&d, "Project", Some("own")).await?;
    let by_session = agent(&d, "Session", Some("own")).await?;
    let plain = agent(&d, "Plain", None).await?;
    let updates: Vec<Value> = [&by_project, &by_session]
        .iter()
        .map(|id| json!({ "agent_id": id, "override_patch": { "asset_output_path": "project" } }))
        .collect();
    let uri = format!("/api/projects/{project_id}/agent-overrides");
    send(&d, Method::PUT, &uri, json!({ "updates": updates })).await?;
    let fill = json!([["fill-template", { "template_id": "icon", "name": "logo" }]]);
    std::fs::write(rec.join("card_node.calls"), fill.to_string())?;

    // (1, 2, 3) The card's names put in; node < project < session; the worker in the root.
    let card = json!({ "id": "crd_12", "session_id": "ses_paths", "code": "C-12", "title": "Hero",
        "brief": "", "column": serde_json::to_value(BoardColumn::InProgress)?, "group_name": null,
        "tags": [], "depends_on_codes": [], "assigned_agent_name": null, "author_name": "user",
        "round": 2, "iteration": 1, "max_iterations": 3, "size": serde_json::to_value(CardSize::M)?,
        "branch_name": null, "commits_count": 0, "passed_qa_first_try": false, "sent_back_count": 0,
        "total_tokens": 0, "updated_at_utc_ms": 1 });
    let graph = flow(&[
        ("card_node", &carder, None),
        ("node_node", &by_node, Some(path_change("node")?)),
        ("project_node", &by_project, Some(path_change("node")?)),
        ("session_node", &by_session, Some(path_change("node")?)),
        ("plain_node", &plain, None),
    ]);
    let ctx = session(Some(card), vec![("session_node", path_change("session")?)])?;
    let (first, details) = run(&d, &ws, graph, Some(ctx)).await?;
    assert_eq!(details["summary"]["status"], "Succeeded", "{details}");
    let args =
        |id: &str| std::fs::read_to_string(rec.join(format!("{id}.args"))).unwrap_or_default();
    assert!(
        args("card_node").contains("Its file goes into `assets/c-12/2`"),
        "{}",
        args("card_node")
    );
    let told = std::fs::read_to_string(rec.join("card_node.calls.out"))?;
    assert!(
        told.contains(r#"\"path\":\"assets/c-12/2/logo.svg\""#),
        "{told}"
    );
    assert!(ws.join("assets/c-12/2/logo.svg").is_file() && ws.join("agent-output.md").is_file());
    assert!(ws.join("outputs/agent-output.md").is_file() && !ws.join("outputs/assets").exists());

    // (4) A link on the way, in an output path and in the project's subfolder: the node fails
    // before its CLI starts and nothing is written outside.
    std::os::unix::fs::symlink(&outside, ws.join("linked"))?;
    let linker = agent(&d, "Linker", Some("linked/{round}")).await?;
    let (_, details) = run(&d, &ws, flow(&[("link_node", &linker, None)]), None).await?;
    assert_eq!(details["summary"]["status"], "Failed", "{details}");
    let said = format!("The output path 'linked/1' {LINK}");
    assert!(details.to_string().contains(&said), "{details}");
    std::fs::remove_dir_all(ws.join("outputs"))?;
    std::os::unix::fs::symlink(&outside, ws.join("outputs"))?;
    let (_, details) = run(&d, &ws, flow(&[("plain_again", &plain, None)]), None).await?;
    assert_eq!(details["summary"]["status"], "Failed", "{details}");
    assert!(
        details
            .to_string()
            .contains(&format!("The output path 'outputs' {LINK}")),
        "{details}"
    );
    assert_eq!(std::fs::read_dir(&outside)?.count(), 0);
    assert!(args("link_node").is_empty() && args("plain_again").is_empty());

    // (5) A name the app does not know, in a hand-edited agent file, fails the start.
    let odd = agent(&d, "Odd", Some("art")).await?;
    let mut file = send(
        &d,
        Method::GET,
        &format!("/api/agents/{odd}/export"),
        Value::Null,
    )
    .await?;
    file["asset_worker"]["output_path"] = json!("art/{nope}");
    send(&d, Method::POST, "/api/agents/import", file).await?;
    let launch = RunLaunch::Graph {
        flow: Box::new(flow(&[("odd_node", &odd, None)])),
        workspace_root: Some(ws.clone()),
        session: None,
    };
    let refused = d
        .state()
        .run_manager
        .start_run(launch)
        .await
        .err()
        .map(|e| format!("{e:?}"));
    let sentence = "The output path uses a name this app does not know: {nope}. Use {way}, {card}, {round} or {agent}.";
    assert!(
        refused.as_deref().is_some_and(|e| e.contains(sentence)),
        "{refused:?}"
    );
    d.shutdown().await;

    // (1, 2) Each invocation's snapshot holds the path its node got.
    let db = WorkspaceDb::connect(&WorkspacePaths::of(&ws).store_db).await?;
    let rows =
        sqlx::query("SELECT node_id, agent_snapshot_json FROM invocations WHERE run_id = ?1")
            .bind(&first)
            .fetch_all(db.pool())
            .await?;
    let mut got = Vec::new();
    for row in rows {
        let snapshot: Value =
            serde_json::from_str(&row.try_get::<String, _>("agent_snapshot_json")?)?;
        let path = snapshot["asset_worker"]["output_path"]
            .as_str()
            .unwrap_or("-")
            .to_owned();
        got.push((row.try_get::<String, _>("node_id")?, path));
    }
    got.sort();
    let want = [
        ("card_node", "assets/c-12/2"),
        ("node_node", "node"),
        ("plain_node", "-"),
        ("project_node", "project"),
        ("session_node", "session"),
    ];
    assert_eq!(got, want.map(|(n, p)| (n.to_owned(), p.to_owned())));
    Ok(())
}

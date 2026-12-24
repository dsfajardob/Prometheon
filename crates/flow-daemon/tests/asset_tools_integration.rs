#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! ASSET-03D: the asset tools reach an asset worker and nobody else. One session step run of
//! fake `codex` CLIs (no MCP: they call through `prometheon-tool` on `PATH`): a plain CLI agent
//! and an asset worker on a talk line, the worker again in a step whose `app_tools` keep only
//! `list_templates`, and in one whose `app_tools` keep none. Fake CLIs only.

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    ArtifactFilter, AssetSource, EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode, NodeId, NodeKind,
    NodePosition, OutputKind, PortId, RunDetailsResponse, RunStatus, SessionId, TurnId,
    WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, agent_executor::SessionRunContext,
    run_manager::RunLaunch, start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Stands in for the `prometheon-tool` helper, which is not built for the daemon's tests: the
/// same call on `/mcp` with the run's ticket (the helper's own commands are tested in
/// `flow-harnesses`), plus `tools-list`. Prints the answer, or the error code of a refusal.
const HELPER: &str = r#"#!/usr/bin/env node
const [command, args = '{}'] = process.argv.slice(2);
const list = command === 'tools-list';
const params = list ? {} : { name: command === 'ask' ? 'ask_agent' : command.replaceAll('-', '_'), arguments: JSON.parse(args) };
const body = JSON.stringify({ jsonrpc: '2.0', id: 1, method: list ? 'tools/list' : 'tools/call', params });
const headers = { authorization: `Bearer ${process.env.PROMETHEON_RUN_TICKET}`, 'content-type': 'application/json' };
(async () => {
  const res = await fetch(process.env.PROMETHEON_TOOL_URL, { method: 'POST', headers, body });
  const reply = await res.json();
  const out = res.status !== 200 ? reply.code : reply.error ?? (list ? reply.result.tools.map((t) => t.name) : reply.result.structuredContent);
  console.log(JSON.stringify(out));
})();
"#;

/// A person's own template with a text value that has no default.
const BADGE: &str = r##"{"schema_version":1,"id":"badge","name":"Badge","description":"A caption.",
"view_width":120,"view_height":40,"params":[{"kind":"text","name":"caption","max_chars":40}],
"shapes":[{"shape":"rect","x":0,"y":0,"width":120,"height":40,"style":{"fill":{"hex":"#223344"}}},
{"shape":"text","x":60,"y":26,"size":16,"text":{"param":"caption"},"anchor":"middle"}]}"##;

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
    Ok(serde_json::from_slice(
        &to_bytes(resp.into_body(), 16 << 20).await?,
    )?)
}

async fn agent(d: &RunningDaemon, name: &str, asset_worker: Value) -> TestResult<String> {
    let runtime = json!({ "runtime_kind": "cli_harness", "provider": "Codex", "model": "gpt-5.4",
        "system_prompt": "", "main_prompt": "Make it.",
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] },
        "asset_worker": asset_worker });
    let body = json!({ "project_id": null, "name": name, "role": "Maker", "avatar_cas_hash": null,
        "runtime": runtime, "output_contract": { "kind": "asset", "accepted_mimes": [] },
        "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": null } });
    let made = send(d, Method::POST, "/api/agents", body).await?;
    Ok(made["id"]
        .as_str()
        .ok_or_else(|| made.to_string())?
        .to_owned())
}

fn node(id: &str, kind: NodeKind, step: Option<&str>) -> TestResult<FlowNode> {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    let ui_meta = step
        .map(|s| serde_json::from_value(json!({ "turn_id": s })))
        .transpose()?;
    let (id, label, position) = (NodeId::from(id), id.to_owned(), NodePosition::default());
    Ok(FlowNode {
        id,
        label,
        position,
        kind,
        inputs,
        outputs,
        ui_meta,
    })
}

fn agent_node(id: &str, agent: &str, step: &str) -> TestResult<FlowNode> {
    let kind = NodeKind::Agent {
        agent_id: Some(agent.into()),
        overrides: None,
        output_globs: Vec::new(),
        required_output: Some(OutputKind::Text),
    };
    node(id, kind, Some(step))
}

fn edge(to: &str) -> FlowEdge {
    FlowEdge {
        id: format!("e_{to}"),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: NodeId::from(to),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

#[tokio::test]
async fn the_asset_tools_reach_an_asset_worker_and_nobody_else() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [bin, helper, rec, ws, data] = ["bin", "helper", "rec", "ws", "data"].map(|d| root.join(d));
    for dir in [&bin, &helper, &rec, &ws, &data.join("asset-templates")] {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(data.join("asset-templates/badge.json"), BADGE)?;
    write_exe(&helper.join("prometheon-tool"), HELPER)?;
    let fake =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let (r, h, f) = (
        rec.display(),
        helper.display(),
        std::fs::canonicalize(fake)?.display().to_string(),
    );
    let shim = format!(
        "#!/bin/sh\nif [ -n \"$FLOW_NODE_ID\" ]; then\n  printf '%s\\n' \"$@\" >> '{r}'/\"$FLOW_NODE_ID\".args\n  export FAKE_CLI_TOOL_CALLS='{r}'/\"$FLOW_NODE_ID\".calls\nfi\nPATH='{h}':\"$PATH\" exec node '{f}' --provider codex \"$@\"\n"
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
    send(&d, Method::POST, "/api/projects", project).await?;
    let plain = agent(&d, "Plain", Value::Null).await?;
    let worker = agent(
        &d,
        "Worker",
        json!({ "ways": ["template"], "output_path": "art" }),
    )
    .await?;

    let fill = |name: &str, caption: Option<&str>| {
        let values = caption.map_or_else(|| json!({}), |c| json!({ "caption": c }));
        json!(["fill-template", { "template_id": "badge", "name": name, "values": values }])
    };
    let asset_calls: Vec<Value> = [
        "list-templates",
        "fill-template",
        "make-picture",
        "ask-for-picture",
        "save-asset",
    ]
    .iter()
    .map(|c| json!([c, {}]))
    .collect();
    let mut plain_calls = vec![json!(["tools-list"])];
    plain_calls.extend(asset_calls);
    plain_calls.push(json!(["ask", { "agent_id": worker, "question": "Which templates?" }]));
    let worker_calls = vec![
        json!(["tools-list"]),
        json!(["list-templates", {}]),
        json!(["make-picture", { "name": "x", "prompt": "a cat" }]),
        fill("mark", Some("</text><script>")),
        json!(["fill-template", { "template_id": "nope", "name": "logo" }]),
        fill("logo", None),
        fill("a/b", Some("x")),
        fill("logo", Some("one")),
        fill("logo", Some("two")),
        fill("logo", Some("three")),
        fill("logo", Some("four")),
    ];
    let narrow_calls = vec![json!(["tools-list"]), fill("n", Some("x"))];
    for (id, calls) in [
        ("plain_node", plain_calls),
        ("worker_node", worker_calls),
        ("narrow_node", narrow_calls),
    ] {
        std::fs::write(
            rec.join(format!("{id}.calls")),
            Value::from(calls).to_string(),
        )?;
    }
    let ids = [
        ("plain_node", &plain, "stp_build"),
        ("worker_node", &worker, "stp_build"),
        ("narrow_node", &worker, "stp_narrow"),
        ("muted_node", &worker, "stp_muted"),
    ];
    let mut nodes = vec![node("start", NodeKind::Start {}, None)?];
    for (id, agent, step) in ids {
        nodes.push(agent_node(id, agent, step)?);
    }
    nodes.push(node("end", NodeKind::End {}, None)?);
    let step = |id: &str, tools: Value| json!({ "id": id, "order_index": 0, "title": id, "description": "", "app_tools": tools });
    let ui_meta = json!({ "is_template": false, "turns": [step("stp_build", Value::Null), step("stp_narrow", json!(["list_templates"])), step("stp_muted", json!([]))],
        "talk_lines": [{ "id": "tl", "from_node": "plain_node", "to_node": "worker_node", "direction": "two_way" }] });
    let flow = FlowGraph {
        id: FlowId::from("flw_assets"),
        name: "Assets".to_owned(),
        description: String::new(),
        nodes,
        edges: ids.iter().map(|(id, _, _)| edge(id)).collect(),
        ui_meta: Some(serde_json::from_value(ui_meta)?),
    };
    let session = SessionRunContext {
        session_id: SessionId::new("ses_assets"),
        turn_id: TurnId::new("trn_assets"),
        brief: "Make the art.".to_owned(),
        card: None,
        repair: None,
        feedback: None,
        no_send_back: Default::default(),
        resume: None,
        breakpoints: None,
        node_overrides: Default::default(),
        owner_routes: Vec::new(),
        appetite: None,
        no_appetite: Default::default(),
        node_kinds: Default::default(),
    };
    let launch = RunLaunch::Graph {
        flow,
        workspace_root: Some(ws.clone()),
        session: Some(session),
    };
    let run = d
        .state()
        .run_manager
        .start_run(launch)
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let details: RunDetailsResponse = loop {
        let got = send(&d, Method::GET, &format!("/api/runs/{run}"), Value::Null).await?;
        let details: RunDetailsResponse = serde_json::from_value(got)?;
        let busy = matches!(
            details.summary.status,
            RunStatus::Queued | RunStatus::Running
        );
        if !busy || std::time::Instant::now() > deadline {
            break details;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(details.summary.status, RunStatus::Succeeded, "{details:?}");
    d.shutdown().await;

    // What each invocation's helper calls answered, by node: one list per invocation.
    let answers = |id: &str| -> TestResult<Vec<Vec<String>>> {
        let text = std::fs::read_to_string(rec.join(format!("{id}.calls.out")))?;
        let runs = text.lines().map(serde_json::from_str::<Vec<Value>>);
        let out = |run: Vec<Value>| {
            run.iter()
                .map(|a| a["out"].as_str().unwrap_or("").to_owned())
                .collect()
        };
        Ok(runs.map(|run| run.map(out)).collect::<Result<_, _>>()?)
    };
    let no = "\"TOOL_NOT_GRANTED\"".to_owned();
    // (1) A plain CLI agent on a talk line: only ask_agent, and each asset tool is 403.
    let plain = answers("plain_node")?;
    assert_eq!(
        plain[0][..6],
        [
            r#"["ask_agent"]"#.to_owned(),
            no.clone(),
            no.clone(),
            no.clone(),
            no.clone(),
            no.clone()
        ]
    );
    // (2, 6) The worker with a talk line: ask_agent and the template tools; make_picture is 403.
    let worker_runs = answers("worker_node")?;
    let work = worker_runs
        .iter()
        .find(|r| r[0].contains("fill_template"))
        .ok_or("no work run")?;
    assert_eq!(work[0], r#"["ask_agent","list_templates","fill_template"]"#);
    assert!(
        work[1].contains(r#""id":"badge""#) && work[1].contains(r#""id":"icon""#),
        "{}",
        work[1]
    );
    assert_eq!(work[2], no);
    // (3, 4, 5) Filled, refused with their sentences, three tries and no fourth.
    let refused = |i: usize| -> TestResult<String> {
        Ok(serde_json::from_str::<Value>(&work[i])?["reason"]
            .as_str()
            .unwrap_or("")
            .to_owned())
    };
    assert!(
        work[3].contains(r#""path":"art/mark.svg""#) && work[3].contains(r#""try_number":1"#),
        "{}",
        work[3]
    );
    assert!(
        refused(4)?.starts_with("There is no template 'nope'."),
        "{}",
        work[4]
    );
    assert_eq!(refused(5)?, "'caption' is needed and was not given.");
    assert_eq!(
        refused(6)?,
        "An asset name has 1 to 80 letters, digits, '-' or '_'."
    );
    for (i, n) in [(7, 1), (8, 2), (9, 3)] {
        let saved: Value = serde_json::from_str(&work[i])?;
        let counts = (&saved["path"], &saved["try_number"], &saved["tries_left"]);
        assert_eq!(counts, (&json!("art/logo.svg"), &json!(n), &json!(3 - n)));
    }
    assert_eq!(
        refused(10)?,
        "No tries left for 'logo': 3 of 3 are used. Keep the best one you have."
    );
    // (8) A consult of the worker gets list_templates only.
    let consult = worker_runs
        .iter()
        .find(|r| !r[0].contains("fill_template"))
        .ok_or("no consult")?;
    assert_eq!(
        (
            consult[0].as_str(),
            consult[2].as_str(),
            consult[3].as_str()
        ),
        (r#"["list_templates"]"#, no.as_str(), no.as_str())
    );
    // (7) A step whose app_tools leave fill_template out: 403.
    assert_eq!(
        answers("narrow_node")?,
        [vec![r#"["list_templates"]"#.to_owned(), no.clone()]]
    );
    // (9) The words come exactly with a granted tool, and name only the granted ones.
    let args =
        |id: &str| std::fs::read_to_string(rec.join(format!("{id}.args"))).unwrap_or_default();
    assert!(
        args("worker_node").contains("## Making assets")
            && args("worker_node").contains("`fill_template`:")
    );
    assert!(
        args("narrow_node").contains("## Making assets")
            && !args("narrow_node").contains("fill_template")
    );
    assert!(
        !args("plain_node").contains("## Making assets")
            && !args("muted_node").contains("## Making assets")
    );

    // (3, 4, 10) The files are in the worker's own folder (not under the project's `outputs`,
    // where the plain Asset agent still works), escaped; nothing for a refused call.
    let mark = std::fs::read_to_string(ws.join("art/mark.svg"))?;
    assert!(
        mark.contains("&lt;/text&gt;&lt;script&gt;") && !mark.contains("<script"),
        "{mark}"
    );
    assert!(std::fs::read_to_string(ws.join("art/logo.svg"))?.contains(">three<"));
    assert!(
        !ws.join("art/a").exists()
            && !ws.join("art/n.svg").exists()
            && !ws.join("outputs/art").exists()
    );
    assert!(ws.join("outputs/agent-output.md").exists() && ws.join("agent-output.md").exists());
    // (3) In the session's Assets, and each try holds the template id and the values.
    let db = WorkspaceDb::connect(&WorkspacePaths::of(&ws).store_db).await?;
    let filter = ArtifactFilter {
        session_id: Some(SessionId::new("ses_assets")),
        ..ArtifactFilter::default()
    };
    let mut listed: Vec<String> = db
        .list_artifacts(&filter)
        .await?
        .into_iter()
        .filter(|a| a.mime == "image/svg+xml")
        .map(|a| a.relative_path)
        .collect();
    listed.sort();
    assert_eq!(
        listed,
        [
            "art/logo.svg",
            "art/logo.svg",
            "art/logo.svg",
            "art/mark.svg"
        ]
    );
    let tries = db
        .list_session_asset_tries(&SessionId::new("ses_assets"))
        .await?;
    let made: Vec<(&str, u32, Option<&str>)> = (tries.iter())
        .map(|t| match &t.source {
            AssetSource::Template {
                template_id,
                values,
            } if template_id.as_str() == "badge" && t.taken.is_some() => (
                t.name.as_str(),
                t.try_number,
                values.get("caption").map(String::as_str),
            ),
            AssetSource::Template { .. }
            | AssetSource::Picture { .. }
            | AssetSource::ByHand { .. }
            | AssetSource::Code
            | AssetSource::Tool => ("?", 0, None),
        })
        .collect();
    assert_eq!(
        made,
        [
            ("mark", 1, Some("</text><script>")),
            ("logo", 1, Some("one")),
            ("logo", 2, Some("two")),
            ("logo", 3, Some("three"))
        ]
    );
    Ok(())
}

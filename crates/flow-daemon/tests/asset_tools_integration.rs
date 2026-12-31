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
//! `list_templates`, and in one whose `app_tools` keep none. ASSET-03E: in the same run a worker
//! hands in the PNG its CLI wrote, and one whose CLI makes no pictures asks for one; then the
//! tools are called directly for the candidates, the tries and every refusal. ASSETPATH-04G: the
//! path rules, by direct calls. Fake CLIs only.

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ART_REFERENCE_PRODUCER, AgentId, ArtDirection, ArtReference, ArtReferenceId, ArtifactFilter,
    ArtifactRecord, AssetHandle, AssetKind, AssetMadeBy, AssetSource, AssetStore as _, Blake3Hash,
    EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode, GateDecision, GateDecisionRequest, NodeId,
    NodeKind, NodePosition, OutputKind, PortId, RunDetailsResponse, RunId, RunStatus, Session,
    SessionId, SessionStatus, ToolGrantSet, TurnId, WorkspacePaths, default_ports_for_kind, ports,
    session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, WorkspaceStores,
    agent_executor::SessionRunContext,
    asset_catalog_db::{CollectedFile, CollectedNodeRun},
    asset_tools::{AssetWorkerTools, ask_for_picture, fill_template, make_picture, save_asset},
    run_manager::RunLaunch,
    start_daemon_with_detector,
    tool_service::{ToolContext, ToolReply},
};
use flow_git_cas::FsAssetStore;
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Stands in for the `prometheon-tool` helper, which is not built for the daemon's tests: the
/// same call on `/mcp` with the run's ticket (the helper's own commands are tested in
/// `flow-harnesses`), plus `tools-list`. Prints the answer, or the error code of a refusal.
const HELPER: &str = r"#!/usr/bin/env node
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
";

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
    send(&d, Method::POST, "/api/projects", project).await?;
    let plain = agent(&d, "Plain", Value::Null).await?;
    let worker = agent(
        &d,
        "Worker",
        json!({ "ways": ["template"], "output_path": "art" }),
    )
    .await?;
    let coder = agent(
        &d,
        "Coder",
        json!({ "ways": ["code"], "output_path": "art", "candidate_count": 4 }),
    )
    .await?;
    // A hand-edited file may give an agent a way its CLI lacks (Picture on Codex) and both ways
    // of a file the agent makes itself.
    let painter = agent(
        &d,
        "Painter",
        json!({ "ways": ["code"], "output_path": "art" }),
    )
    .await?;
    let uri = format!("/api/agents/{painter}/export");
    let mut file = send(&d, Method::GET, &uri, Value::Null).await?;
    file["asset_worker"]["ways"] = json!(["code", "tool", "picture"]);
    send(&d, Method::POST, "/api/agents/import", file).await?;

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
    let png = |path: &str, mark: &str| json!(["write-png", { "path": path, "mark": mark }]);
    let save = |name: &str, file: &str| json!(["save-asset", { "name": name, "files": [file] }]);
    let coder_calls = vec![
        png("art/one.png", "1"),
        save("hero", "art/one.png"),
        png("art/two.png", "2"),
        save("hero", "art/two.png"),
    ];
    let painter_calls = vec![
        json!(["make-picture", { "name": "sun", "prompt": "A sun ghp_123456789012345678901234567890123456" }]),
        png("art/p.png", "p"),
        save("sun", "art/p.png"),
    ];
    for (id, calls) in [
        ("plain_node", plain_calls),
        ("worker_node", worker_calls),
        ("narrow_node", narrow_calls),
        ("coder_node", coder_calls),
        ("painter_node", painter_calls),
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
        ("coder_node", &coder, "stp_build"),
        ("painter_node", &painter, "stp_build"),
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
        key_scope: None,
        given: None,
        handed_in: Default::default(),
        round_report: None,
        session_flow: None,
        folder_bases: Default::default(),
        art_direction: None,
        earlier_tries: Default::default(),
    };
    let launch = RunLaunch::Graph {
        flow: Box::new(flow),
        workspace_root: Some(ws.clone()),
        session: Some(Box::new(session)),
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
    // The taken files' artifacts serve their bytes: they are in the CAS, not in the row.
    let listed = send(
        &d,
        Method::GET,
        "/api/artifacts?session_id=ses_assets",
        Value::Null,
    )
    .await?;
    let records: Vec<ArtifactRecord> = serde_json::from_value(listed)?;
    let pictures: Vec<_> = (records.iter())
        .filter(|a| a.mime.starts_with("image/"))
        .collect();
    assert!(pictures.len() >= 2, "{records:?}");
    for a in pictures {
        let req = Request::builder()
            .uri(format!("/api/artifacts/{}/content", a.id))
            .header(header::HOST, d.addr().to_string())
            .header(header::ORIGIN, d.origin())
            .body(Body::empty())?;
        let resp = d.router().oneshot(req).await?;
        assert_eq!(resp.status(), StatusCode::OK, "{}", a.relative_path);
        let body = to_bytes(resp.into_body(), 16 << 20).await?;
        assert_eq!(
            u64::try_from(body.len())?,
            a.size_bytes,
            "{}",
            a.relative_path
        );
        let hash = blake3::hash(&body).to_hex();
        assert_eq!(hash.as_str(), a.blake3_hash.as_str(), "{}", a.relative_path);
    }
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
    // Every ticket is also offered the live activity tools, after the granted ones.
    let listed = |granted: &str| {
        format!(r#"[{granted},"task_progress","task_sub_started","task_sub_ended"]"#)
    };
    // (1) A plain CLI agent on a talk line: only ask_agent, and each asset tool is 403.
    let plain = answers("plain_node")?;
    assert_eq!(
        plain[0][..6],
        [
            listed(r#""ask_agent""#),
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
    assert_eq!(
        work[0],
        listed(r#""ask_agent","list_templates","fill_template","save_asset""#)
    );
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
        (
            listed(r#""list_templates""#).as_str(),
            no.as_str(),
            no.as_str()
        )
    );
    // (7) A step whose app_tools leave fill_template out: 403.
    assert_eq!(
        answers("narrow_node")?,
        [vec![listed(r#""list_templates""#), no.clone()]]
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
        .filter(|made| made.0 != "?")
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

    // ASSET-03E (1, 9): the PNG the coder's CLI wrote is at its place, made by code; the second
    // try replaces the file the first one took; the files handed in left the folder.
    let coder = answers("coder_node")?;
    let saved = |i: usize| -> TestResult<Value> { Ok(serde_json::from_str(&coder[0][i])?) };
    let (one, two) = (saved(1)?, saved(3)?);
    let counts = |v: &Value| {
        (
            v["path"].clone(),
            v["try_number"].clone(),
            v["tries_left"].clone(),
        )
    };
    assert_eq!(
        counts(&one),
        (json!("art/hero.png"), json!(1), json!(2)),
        "{one}"
    );
    assert_eq!(
        counts(&two),
        (json!("art/hero.png"), json!(2), json!(1)),
        "{two}"
    );
    assert!(std::fs::read(ws.join("art/hero.png"))?.ends_with(b"2"));
    assert!(!ws.join("art/one.png").exists() && !ws.join("art/two.png").exists());
    let hero: Vec<_> = (tries.iter()).filter(|t| t.name == "hero").collect();
    assert!(
        hero.iter()
            .all(|t| t.source == AssetSource::Code && t.taken.is_some())
    );
    let hash = serde_json::from_value(two["asset"]["hash"].clone())?;
    let assets = WorkspacePaths::of(&ws).assets;
    assert!(FsAssetStore::new(&assets).blob_path(&hash)?.exists());
    let pngs = db
        .list_artifacts(&filter)
        .await?
        .into_iter()
        .filter(|a| a.mime == "image/png");
    assert_eq!(
        pngs.filter(|a| a.relative_path == "art/hero.png").count(),
        2
    );
    let saved_events: Vec<String> = sqlx::query_scalar(
        "SELECT payload_json FROM events WHERE kind = 'session.asset_saved' AND node_id = 'coder_node'",
    )
    .fetch_all(db.pool())
    .await?;
    assert!(
        saved_events
            .iter()
            .any(|e| e.contains(r#""name":"hero""#) && e.contains(r#""try_number":2"#)),
        "{saved_events:?}"
    );
    // (6, 9) No picture from a CLI that makes none, and nothing was started for it; a worker
    // with code and Library must say which way made its file.
    let painter = answers("painter_node")?;
    assert_eq!(
        (reason(&painter[0][0])?, reason(&painter[0][2])?),
        (
            "This agent's CLI cannot make pictures itself. Use another way.".to_owned(),
            "Say which way made the file: code or tool.".to_owned()
        )
    );
    let runs: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM invocations WHERE node_id = 'painter_node'")
            .fetch_one(db.pool())
            .await?;
    assert_eq!(runs, 1);
    // (8) The log keeps a picture's prompt as its size and hash: a key in it is stored nowhere.
    let keys: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM tool_calls WHERE args_json LIKE '%ghp_%')
              + (SELECT COUNT(*) FROM events WHERE payload_json LIKE '%ghp_%')",
    )
    .fetch_one(db.pool())
    .await?;
    assert_eq!(keys, 0);
    assert!(!tries.iter().any(|t| t.name == "sun") && ws.join("art/p.png").exists());
    Ok(())
}

fn reason(answer: &str) -> TestResult<String> {
    let answer: Value = serde_json::from_str(answer)?;
    Ok(answer["reason"].as_str().unwrap_or("").to_owned())
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0";

fn files_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |entries| {
        (entries.flatten())
            .map(|e| match e.file_type() {
                Ok(t) if t.is_dir() => files_in(&e.path()),
                Ok(_) | Err(_) => 1,
            })
            .sum()
    })
}

/// ASSET-03E by direct calls, as the tool service makes them: `make_picture` for a CLI whose
/// class makes pictures (none does yet), the candidates, the tries and each refusal.
#[tokio::test]
async fn handed_in_files_are_checked_kept_and_counted() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let ws = std::fs::canonicalize(tmp.path())?;
    let stores = WorkspaceStores::new();
    let store = stores.open(&ws).await?;
    let config = json!({ "ways": ["picture", "code"], "output_path": "art", "candidate_count": 4 });
    let ctx = ToolContext {
        invocation_id: "inv_direct".into(),
        run_id: RunId::new("run_direct"),
        node_id: NodeId::new("node_direct"),
        kind: InvocationKind::Work,
        session_id: Some(SessionId::new("ses_direct")),
        turn_id: Some(TurnId::new("trn_direct")),
        card_id: None,
        workspace_root: ws.clone(),
        working_dir: ws.clone(),
        asset_worker: Some(AssetWorkerTools {
            agent_id: AgentId::new("agt_direct"),
            config: serde_json::from_value(config)?,
            makes_pictures: true,
            supports_vision: None,
        }),
        grants: ToolGrantSet {
            tools: Vec::new(),
            ask_agents: Vec::new(),
            writable_paths: Vec::new(),
        },
        output_contract: serde_json::from_value(json!({ "kind": "asset", "accepted_mimes": [] }))?,
    };
    let write = |rel: &str, head: &[u8], mark: &str| -> TestResult {
        let at = ws.join(rel);
        std::fs::create_dir_all(at.parent().ok_or("no folder")?)?;
        Ok(std::fs::write(at, [head, mark.as_bytes()].concat())?)
    };
    let said = |r: &ToolReply| r.payload["reason"].as_str().unwrap_or("").to_owned();
    let (st, cx) = (&*store, &ctx);
    let s = move |args: Value| save_asset(st, cx, args);
    let picture = move |args: Value| make_picture(st, cx, args);
    let db = store.db();
    let sid = SessionId::new("ses_direct");

    // (8) A key-shaped prompt and a size out of range: refused, nothing kept.
    let key = "Draw ghp_123456789012345678901234567890123456";
    let out = picture(json!({ "name": "sun", "prompt": key })).await;
    assert_eq!(
        said(&out),
        "The prompt holds what looks like a key or a token. Take it out."
    );
    let out =
        picture(json!({ "name": "sun", "prompt": "A sun", "size": { "width": 8, "height": 64 } }))
            .await;
    assert_eq!(said(&out), "Each side of a picture is 16 to 4096 pixels.");
    assert!(db.list_session_asset_tries(&sid).await?.is_empty());
    // (8b) A reference whose name is key-shaped: the tool reads its arguments raw, but keeps only
    // the masked ones, so no try and no file of the store holds the key.
    let keyed = "ghp_123456789012345678901234567890123456.png";
    write(keyed, PNG, "keyed")?;
    let _ = picture(json!({ "name": "sun", "prompt": "A sun", "references": [keyed] })).await;
    assert!(db.list_session_asset_tries(&sid).await?.is_empty());
    let kept: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM asset_tries WHERE source_json LIKE '%ghp_%')
              + (SELECT COUNT(*) FROM assets WHERE filename LIKE '%ghp_%')",
    )
    .fetch_one(db.pool())
    .await?;
    assert_eq!(kept, 0);
    // (6) The flag on: try 1, no file made, the prompt, size, seed and reference kept.
    write("ref.png", PNG, "ref")?;
    let args = json!({ "name": "sun", "prompt": "A sun", "size": { "width": 64, "height": 64 }, "seed": "7", "references": ["ref.png"] });
    let out = picture(args).await.payload;
    let got = (
        &out["result"],
        &out["try_number"],
        &out["tries_left"],
        &out["candidates"],
        &out["files"],
    );
    assert_eq!(
        got,
        (
            &json!("picture_try"),
            &json!(1),
            &json!(2),
            &json!(4),
            &json!([])
        ),
        "{out}"
    );
    let first = db.list_session_asset_tries(&sid).await?;
    let source = serde_json::to_value(&first[0].source)?;
    assert_eq!(
        (&source["prompt"], &source["size"], &source["seed"]),
        (
            &json!("A sun"),
            &json!({ "width": 64, "height": 64 }),
            &json!("7")
        )
    );
    let ref_hash = blake3::hash(&std::fs::read(ws.join("ref.png"))?)
        .to_hex()
        .to_string();
    assert_eq!(source["references"][0]["hash"], json!(ref_hash));
    // (7) The save ends that try; tries count across both tools, and the fourth is refused.
    write("art/sun_a.png", PNG, "a")?;
    let out = s(json!({ "name": "sun", "files": ["art/sun_a.png"] }))
        .await
        .payload;
    assert_eq!(
        (&out["path"], &out["try_number"]),
        (&json!("art/sun.png"), &json!(1)),
        "{out}"
    );
    assert_eq!(
        picture(json!({ "name": "sun", "prompt": "Again" }))
            .await
            .payload["try_number"],
        json!(2)
    );
    write("art/sun_b.png", PNG, "b")?;
    let out = s(json!({ "name": "sun", "files": ["art/sun_b.png"], "way": "code" }))
        .await
        .payload;
    assert_eq!(
        (&out["try_number"], &out["tries_left"]),
        (&json!(3), &json!(0)),
        "{out}"
    );
    let none_left = "No tries left for 'sun': 3 of 3 are used. Keep the best one you have.";
    assert_eq!(
        said(&picture(json!({ "name": "sun", "prompt": "More" })).await),
        none_left
    );
    write("art/sun_c.png", PNG, "c")?;
    assert_eq!(
        said(&s(json!({ "name": "sun", "files": ["art/sun_c.png"], "way": "code" })).await),
        none_left
    );

    // (9) A handed-in SVG that holds a key: refused as the collector refuses it, nothing kept.
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><desc>ghp_123456789012345678901234567890123456</desc></svg>";
    write("art/badge.svg", svg.as_bytes(), "")?;
    let out = s(json!({ "name": "badge", "files": ["art/badge.svg"], "way": "code" })).await;
    assert_eq!(
        said(&out),
        "'art/badge.svg' holds what looks like a key. Remove it."
    );
    let tries = db.list_session_asset_tries(&sid).await?;
    assert!(tries.iter().all(|t| t.name != "badge"), "{tries:?}");
    let svg_hash = blake3::hash(svg.as_bytes()).to_hex().to_string();
    let blob = store.asset_store().blob_path(&Blake3Hash::new(svg_hash));
    assert!(blob.is_err(), "the key's file was kept");
    std::fs::remove_file(ws.join("art/badge.svg"))?;

    // (2) Four candidates, the third taken: at its place, the four gone, four blobs, one try.
    let four: Vec<String> = (1..=4).map(|n| format!("art/c{n}.png")).collect();
    for (n, rel) in four.iter().enumerate() {
        write(rel, PNG, &n.to_string())?;
    }
    let out = s(json!({ "name": "crest", "files": four, "take": 2, "way": "code" }))
        .await
        .payload;
    assert_eq!(out["path"], json!("art/crest.png"), "{out}");
    assert!(std::fs::read(ws.join("art/crest.png"))?.ends_with(b"2"));
    assert!(four.iter().all(|rel| !ws.join(rel).exists()));
    let tries = db.list_session_asset_tries(&sid).await?;
    let crest = (tries.iter().find(|t| t.name == "crest"))
        .and_then(|t| t.taken.clone())
        .ok_or("no crest")?;
    let blobs = FsAssetStore::new(store.paths().assets.clone());
    assert_eq!((crest.candidates.len(), crest.taken_index), (4, 2));
    assert!(
        crest
            .candidates
            .iter()
            .all(|c| blobs.blob_path(&c.hash).is_ok_and(|p| p.exists()))
    );
    // (3) Five files where four are allowed.
    let five: Vec<String> = (1..=5).map(|n| format!("art/f{n}.png")).collect();
    let out = s(json!({ "name": "many", "files": five, "way": "code" })).await;
    assert_eq!(said(&out), "At most 4 candidates for one picture.");

    // (4, 5, 10) Each refused with its sentence; nothing is written or stored.
    write("art/photo.png", JPEG, "")?;
    write("art/photo.jpg", JPEG, "")?;
    write("art/mine.png", PNG, "the person's")?;
    write("art/new.png", PNG, "new")?;
    std::os::unix::fs::symlink(ws.join("ref.png"), ws.join("art/link.png"))?;
    let big = std::fs::File::create(ws.join("art/big.png"))?;
    big.set_len(50 * 1024 * 1024 + 1)?;
    let stored = files_in(&store.paths().assets);
    let link = format!("{} is a symbolic link", ws.join("art/link.png").display());
    let inside = |rel: &str| format!("'{rel}' must be a relative path inside the folder");
    for (name, rel, sentence) in [
        (
            "bad",
            "art/photo.png",
            "The file's content is image/jpeg but its name ends in '.png'.".to_owned(),
        ),
        ("bad", "art/link.png", link),
        (
            "bad",
            "ref.png",
            "The file must be inside 'art'.".to_owned(),
        ),
        ("bad", "art/../ref.png", inside("art/../ref.png")),
        ("bad", ".prometheon/x.png", inside(".prometheon/x.png")),
        (
            "bad",
            "art/big.png",
            "The file is larger than 50 MB.".to_owned(),
        ),
        (
            "crest",
            "art/photo.jpg",
            "'crest' was made as image/png. A save that changes its type is refused.".to_owned(),
        ),
        (
            "mine",
            "art/new.png",
            "'art/mine.png' already holds a file this app did not put there. Choose another name."
                .to_owned(),
        ),
    ] {
        let out = s(json!({ "name": name, "files": [rel], "way": "code" })).await;
        assert_eq!(said(&out), sentence, "{rel}");
    }
    // Candidates of two types in one try: any may be taken later, under the one name.
    let mixed = json!({ "name": "duo", "files": ["art/new.png", "art/photo.jpg"], "way": "code" });
    assert_eq!(
        said(&s(mixed).await),
        "The candidates of one try are all image/png; this one is image/jpeg."
    );
    assert_eq!(files_in(&store.paths().assets), stored);
    assert_eq!(db.list_session_asset_tries(&sid).await?.len(), tries.len());
    assert!(!ws.join("art/bad.png").exists() && ws.join("art/new.png").exists());
    assert!(std::fs::read(ws.join("art/mine.png"))?.ends_with(b"the person's"));
    Ok(())
}

/// An asset worker making templates and code-made files into `art/{way}`, working in `dir`.
fn rules_ctx(dir: &Path, ws: &Path, session: Option<&str>, run: &str) -> TestResult<ToolContext> {
    let config =
        json!({ "ways": ["template", "code"], "output_path": "art/{way}", "candidate_count": 2 });
    Ok(ToolContext {
        invocation_id: format!("inv_{run}"),
        run_id: RunId::new(run),
        node_id: NodeId::new("node_rules"),
        kind: InvocationKind::Work,
        session_id: session.map(SessionId::new),
        turn_id: session.map(|_| TurnId::new("trn_rules")),
        card_id: None,
        workspace_root: ws.to_path_buf(),
        working_dir: dir.to_path_buf(),
        asset_worker: Some(AssetWorkerTools {
            agent_id: AgentId::new("agt_rules"),
            config: serde_json::from_value(config)?,
            makes_pictures: false,
            supports_vision: None,
        }),
        grants: ToolGrantSet {
            tools: Vec::new(),
            ask_agents: Vec::new(),
            writable_paths: Vec::new(),
        },
        output_contract: serde_json::from_value(json!({ "kind": "asset", "accepted_mimes": [] }))?,
    })
}

/// ASSETPATH-04G by direct calls: a folder below the output path, the way's own folder, the
/// agent's line on the try and on the record, names refused, and when a file at the target may
/// be replaced: in a checkout of the app, and in the person's folder only when the app kept it.
#[tokio::test]
async fn the_asset_tools_follow_the_path_rules() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let (ws, data) = (tmp.path().join("ws"), tmp.path().join("data"));
    std::fs::create_dir_all(data.join("asset-templates"))?;
    std::fs::create_dir_all(&ws)?;
    let ws = std::fs::canonicalize(ws)?;
    std::fs::write(data.join("asset-templates/badge.json"), BADGE)?;
    let stores = WorkspaceStores::new();
    let store = stores.open(&ws).await?;
    let checkout = store.paths().worktrees.join("wt_rules");
    let own = rules_ctx(&ws, &ws, Some("ses_rules"), "run_rules")?;
    let outside = rules_ctx(&ws, &ws, None, "run_kept")?;
    let app = rules_ctx(&checkout, &ws, Some("ses_rules"), "run_app")?;
    let write = |at: &Path, mark: &str| -> TestResult {
        std::fs::create_dir_all(at.parent().ok_or("no folder")?)?;
        Ok(std::fs::write(at, [PNG, mark.as_bytes()].concat())?)
    };
    let said = |r: &ToolReply| r.payload["reason"].as_str().unwrap_or("").to_owned();
    let (st, db) = (&*store, store.db());
    let badge =
        |name: &str| json!({ "template_id": "badge", "name": name, "values": { "caption": "x" } });
    let fill = |args: Value| fill_template(st, &own, Some(data.as_path()), args);

    // (1, 2) Below the way's own folder, in the folder named; (7) the line is kept on the try.
    let mut star = badge("star");
    star["folder"] = json!("icons");
    star["description"] = json!("A gold star.");
    let out = fill(star).await.payload;
    assert_eq!(out["path"], json!("art/template/icons/star.svg"), "{out}");
    assert!(ws.join("art/template/icons/star.svg").exists());
    write(&ws.join("art/code/x.png"), "x")?;
    let args = json!({ "name": "hero", "files": ["art/code/x.png"], "way": "code", "folder": "icons", "description": "  The\nhero.  " });
    let out = save_asset(st, &own, args).await.payload;
    assert_eq!(out["path"], json!("art/code/icons/hero.png"), "{out}");
    assert!(std::fs::read(ws.join("art/code/icons/hero.png"))?.ends_with(b"x"));
    let tries = db
        .list_session_asset_tries(&SessionId::new("ses_rules"))
        .await?;
    let line = |t: &flow_contracts::AssetTry| t.taken.as_ref().and_then(|k| k.description.clone());
    let lines: Vec<_> = tries.iter().map(|t| (t.name.as_str(), line(t))).collect();
    let said_line = |s: &str| Some(s.to_owned());
    assert_eq!(
        lines,
        [
            ("star", said_line("A gold star.")),
            ("hero", said_line("The hero."))
        ]
    );
    // (7) ... and reaches the record kept for the try's file.
    let run = |run: &str| CollectedNodeRun {
        session_id: None,
        turn_id: None,
        card_id: None,
        run_id: RunId::new(run),
        node_id: NodeId::new("node_rules"),
        iteration: 0,
        invocation_id: None,
        agent_id: None,
        folder_id: None,
    };
    let file = |rel: &str, file: AssetHandle, description: Option<String>, made_by| CollectedFile {
        relative_path: rel.to_owned(),
        file,
        measures: None,
        scene: None,
        description,
        made_by,
        in_lfs: false,
    };
    let hero = tries.iter().find(|t| t.name == "hero").ok_or("no hero")?;
    let taken = hero.taken.clone().ok_or("not taken")?;
    let made_by = AssetMadeBy::Try {
        try_id: hero.id.clone(),
    };
    let hero_file = file(
        &taken.relative_path,
        taken.candidates[0].clone(),
        taken.description,
        made_by,
    );
    let kept = db
        .keep_collected_assets(&run("run_rules"), vec![hero_file])
        .await?;
    assert_eq!(kept[0].description.as_deref(), Some("The hero."));

    // (5, 6) A name that differs only by case from one in the target's folder, a reserved name
    // and a key in the line: refused, nothing written.
    write(&ws.join("art/template/Moon.svg"), "the person's")?;
    let mut keyed = badge("keyed");
    keyed["description"] = json!("ghp_123456789012345678901234567890123456");
    for (args, sentence) in [
        (
            badge("moon"),
            "'art/template/moon.svg' differs from 'art/template/Moon.svg' only by upper and lower case. Choose another name.",
        ),
        (
            badge("CON"),
            "'art/template/CON.svg' has a name that does not work on every system: 'CON.svg' is a reserved name on Windows. Choose another name.",
        ),
        (
            keyed,
            "The description holds what looks like a key or a token. Take it out.",
        ),
    ] {
        assert_eq!(said(&fill(args).await), sentence);
    }
    assert!(std::fs::read(ws.join("art/template/Moon.svg"))?.ends_with(b"the person's"));
    assert!(!ws.join("art/template/keyed.svg").exists());

    // (3) In the person's folder a file the app did not keep is refused and stays; once the app
    // has kept those bytes at that path, it is replaced.
    let kept_at = ws.join("art/code/kept.png");
    write(&kept_at, "cli")?;
    write(&ws.join("art/code/k2.png"), "new")?;
    let save_kept = || {
        save_asset(
            st,
            &outside,
            json!({ "name": "kept", "files": ["art/code/k2.png"], "way": "code" }),
        )
    };
    assert_eq!(
        said(&save_kept().await),
        "'art/code/kept.png' already holds a file this app did not put there. Choose another name."
    );
    assert!(std::fs::read(&kept_at)?.ends_with(b"cli"));
    let bytes = std::fs::read(&kept_at)?;
    let node = NodeId::new("node_rules");
    let blob =
        (st.asset_store()).put_bytes(&bytes, "kept.png", AssetKind::Image, "image/png", &node);
    let kept_file = file(
        "art/code/kept.png",
        blob.await?,
        None,
        AssetMadeBy::NotReported,
    );
    db.keep_collected_assets(&run("run_kept"), vec![kept_file])
        .await?;
    let out = save_kept().await.payload;
    assert_eq!(out["path"], json!("art/code/kept.png"), "{out}");
    assert!(std::fs::read(&kept_at)?.ends_with(b"new"));

    // (4) In a checkout of the app the file is replaced: Git holds what was there.
    write(&checkout.join("art/code/theirs.png"), "old")?;
    write(&checkout.join("art/code/t2.png"), "t2")?;
    let args = json!({ "name": "theirs", "files": ["art/code/t2.png"], "way": "code" });
    let out = save_asset(st, &app, args).await.payload;
    assert_eq!(out["path"], json!("art/code/theirs.png"), "{out}");
    assert!(std::fs::read(checkout.join("art/code/theirs.png"))?.ends_with(b"t2"));
    Ok(())
}

/// A template with positional colour params and 1-based `palette_<N>` slots.
const CREST: &str = r##"{"schema_version":1,"id":"crest","name":"Crest","description":"Palette slots.",
"view_width":80,"view_height":40,"params":[{"kind":"color","name":"palette_3","default":"#030303"},
{"kind":"color","name":"bg","default":"#101010"},{"kind":"color","name":"ink","default":"#202020"},
{"kind":"color","name":"palette_1","default":"#010101"}],"shapes":[
{"shape":"rect","x":0,"y":0,"width":80,"height":40,"style":{"fill":{"param":"bg"},"stroke":{"param":"palette_3"}}},
{"shape":"circle","cx":40,"cy":20,"r":10,"style":{"fill":{"param":"ink"},"stroke":{"param":"palette_1"}}}]}"##;

/// ART-04C: `fill_template` via the fake CLI uses the session snapshot's palette (positional and
/// `palette_<N>`, explicit colour overrides without shifting the next slot, recorded in
/// `AssetSource::Template.values`), unaffected by editing the project's palette after launch; and
/// `make_picture` / `ask_for_picture` cap own paths at 4 then append the session snapshot's art
/// references without duplicate hashes (up to 4 + 6 handles).
#[tokio::test]
async fn session_palette_fills_templates_and_pictures_carry_art_references() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [bin, helper, rec, ws, data] = ["bin", "helper", "rec", "ws", "data"].map(|d| root.join(d));
    for dir in [&bin, &helper, &rec, &ws, &data.join("asset-templates")] {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(data.join("asset-templates/crest.json"), CREST)?;
    write_exe(&helper.join("prometheon-tool"), HELPER)?;
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let shim = format!(
        "#!/bin/sh\n[ \"$FLOW_NODE_ID\" = maker ] && export FAKE_CLI_HELPER_CALLS_FILE='{}'/maker.calls\nPATH='{}':\"$PATH\" exec node '{}' --provider codex \"$@\"\n",
        rec.display(),
        helper.display(),
        fake.display()
    );
    write_exe(&bin.join("codex"), &shim)?;
    let calls = json!([
        ["fill-template", { "template_id": "crest", "name": "auto" }],
        ["fill-template", { "template_id": "crest", "name": "override", "values": { "bg": "#abcdef" } }]
    ]);
    std::fs::write(rec.join("maker.calls"), calls.to_string())?;
    let det = HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_millis(1_500));
    let cfg = DaemonConfig {
        data_dir: data,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(cfg), Arc::new(det)).await?;
    let proj = json!({ "name": "Art", "description": "", "root_path": ws });
    let proj = send(&d, Method::POST, "/api/projects", proj).await?;
    let pid = proj["id"].as_str().ok_or("project id")?;
    let store = d.state().workspaces.open(&ws).await?;
    let (cas, prod) = (store.asset_store(), NodeId::new(ART_REFERENCE_PRODUCER));
    let mut art_refs = Vec::new();
    for i in 0..6 {
        let bytes = [PNG, format!("art_{i}").as_bytes()].concat();
        let file = cas
            .put_bytes(&bytes, "r.png", AssetKind::Image, "image/png", &prod)
            .await?;
        let id = ArtReferenceId::new(format!("arf_{i}"));
        art_refs.push(ArtReference {
            id,
            file,
            note: None,
            added_at_utc_ms: 1,
        });
    }
    let ah: Vec<String> = art_refs.iter().map(|r| r.file.hash.to_string()).collect();
    let palette = json!([{ "hex": "#112233" }, { "hex": "#223344" }, { "hex": "#334455" }]);
    let mut art_v1: ArtDirection = serde_json::from_value(json!({ "palette": palette }))?;
    art_v1.references = art_refs;
    store.db().save_art_direction(&art_v1, None).await?;

    let worker = agent(
        &d,
        "Maker",
        json!({ "ways": ["template"], "output_path": "art" }),
    )
    .await?;
    let nodes = vec![
        node("start", NodeKind::Start {}, None)?,
        agent_node("maker", &worker, "stp_fill")?,
        node("end", NodeKind::End {}, None)?,
    ];
    let turn = json!({ "id": "stp_fill", "order_index": 1, "title": "Fill", "description": "",
        "output_kind": "Any", "wait_for_me": true, "gate": { "kind": "approve_output" } });
    let flow = FlowGraph {
        id: FlowId::from("flw_palette"),
        name: "Palette".to_owned(),
        description: String::new(),
        nodes,
        edges: vec![edge("maker")],
        ui_meta: Some(serde_json::from_value(
            json!({ "is_template": false, "turns": [turn] }),
        )?),
    };
    send(&d, Method::POST, "/api/flows", serde_json::to_value(flow)?).await?;
    let req = json!({ "project_id": pid, "flow_id": "flw_palette", "title": "S1", "brief": "Fill.", "yolo_enabled": false, "turns": [] });
    let sid = SessionId::new(
        send(&d, Method::POST, "/api/sessions", req).await?["id"]
            .as_str()
            .ok_or("sid")?,
    );
    let wait_gate = |skip: Option<String>| {
        let (d, db, sid) = (&d, store.db(), &sid);
        async move {
            for _ in 0..600 {
                let s: Session = serde_json::from_value(
                    send(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
                )?;
                let open = (db.list_gates(Some(sid)).await?.into_iter())
                    .find(|(g, open)| *open && skip.as_deref() != Some(g.gate_id.as_str()));
                if s.status == SessionStatus::NeedsYou
                    && let Some((gate, _)) = open
                {
                    return Ok::<_, Box<dyn std::error::Error>>(gate);
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err("timed out waiting for gate".into())
        }
    };
    let pre = wait_gate(None).await?;

    // (2) Edit the project's palette and clear its references after launch, before the step runs.
    let edit = json!({ "style": "Edited", "avoid": [], "sizes": [], "references": [],
        "palette": [{ "hex": "#AA0000" }, { "hex": "#BB0000" }, { "hex": "#CC0000" }] });
    let edited = send(
        &d,
        Method::PUT,
        &format!("/api/projects/{pid}/art-direction"),
        edit,
    )
    .await?;
    assert_eq!(edited["revision"], json!(2), "{edited}");
    let body = serde_json::to_value(GateDecisionRequest {
        expected_version: pre.version,
        decision: GateDecision::Approve,
        confirm_open_comments: None,
        round: None,
    })?;
    send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/gates/{}/decide", pre.gate_id),
        body,
    )
    .await?;
    let _post = wait_gate(Some(pre.gate_id.to_string())).await?;

    // (1, 2) The rendered SVGs and recorded values carry the session snapshot's palette, not the edit.
    for (name, bg) in [("auto", "#112233"), ("override", "#abcdef")] {
        let svg = std::fs::read_to_string(ws.join(format!("art/{name}.svg")))?;
        assert!(
            svg.contains(&format!(r##"fill="{bg}" stroke="#334455""##)),
            "{svg}"
        );
        assert!(svg.contains(r##"fill="#223344" stroke="#112233""##) && !svg.contains("#AA0000"));
        let tries = store.db().list_session_asset_tries(&sid).await?;
        let found = tries.iter().find(|t| t.name == name).ok_or(name)?;
        let want = json!({ "from": "template", "template_id": "crest",
            "values": { "bg": bg, "ink": "#223344", "palette_1": "#112233", "palette_3": "#334455" } });
        assert_eq!(serde_json::to_value(&found.source)?, want, "{name}");
    }

    // (3) make_picture and ask_for_picture cap own paths at 4, then append snapshot references deduped.
    let mut oh = Vec::new();
    for i in 0..5 {
        let bytes = [PNG, format!("own_{i}").as_bytes()].concat();
        oh.push(blake3::hash(&bytes).to_hex().to_string());
        std::fs::write(ws.join(format!("own_{i}.png")), bytes)?;
    }
    std::fs::write(ws.join("dup_own.png"), [PNG, b"own_0"].concat())?;
    std::fs::write(ws.join("dup_art.png"), [PNG, b"art_2"].concat())?;
    let mut ctx = rules_ctx(&ws, &ws, Some(sid.as_str()), "run_art")?;
    ctx.asset_worker = Some(AssetWorkerTools {
        agent_id: AgentId::new(worker),
        config: serde_json::from_value(
            json!({ "ways": ["picture", "by_hand"], "output_path": "art" }),
        )?,
        makes_pictures: true,
        supports_vision: None,
    });
    let five = [
        "own_0.png",
        "own_1.png",
        "own_2.png",
        "own_3.png",
        "own_4.png",
    ];
    let cap = Some("At most 4 references for one picture.");
    for r in [
        make_picture(
            &store,
            &ctx,
            json!({ "name": "fp", "prompt": "Sky", "references": five }),
        )
        .await,
        ask_for_picture(
            &store,
            &ctx,
            json!({ "name": "fa", "prompt": "Sky", "references": five }),
        )
        .await,
    ] {
        assert_eq!((r.is_error, r.payload["reason"].as_str()), (true, cap));
    }
    let ten: Vec<String> = oh[..4].iter().chain(&ah).cloned().collect();
    let seven = vec![
        oh[0].clone(),
        ah[2].clone(),
        ah[0].clone(),
        ah[1].clone(),
        ah[3].clone(),
        ah[4].clone(),
        ah[5].clone(),
    ];
    for (tag, refs, want) in [
        (
            "ten",
            &["own_0.png", "own_1.png", "own_2.png", "own_3.png"][..],
            ten,
        ),
        (
            "dedup",
            &["own_0.png", "dup_art.png", "dup_own.png"][..],
            seven,
        ),
    ] {
        let (pn, an) = (format!("{tag}_p"), format!("{tag}_a"));
        assert!(
            !make_picture(
                &store,
                &ctx,
                json!({ "name": pn, "prompt": "Sky", "references": refs })
            )
            .await
            .is_error
        );
        assert!(
            !ask_for_picture(
                &store,
                &ctx,
                json!({ "name": an, "prompt": "Sky", "references": refs })
            )
            .await
            .is_error
        );
        let tries = store.db().list_session_asset_tries(&sid).await?;
        let src = serde_json::to_value(&tries.iter().find(|t| t.name == pn).ok_or("try")?.source)?;
        let got_p: Vec<_> = (src["references"].as_array().ok_or("refs")?)
            .iter()
            .filter_map(|h| h["hash"].as_str().map(str::to_owned))
            .collect();
        let reqs = store.db().list_session_picture_requests(&sid).await?;
        let req = reqs.iter().find(|r| r.name == an).ok_or("req")?;
        let got_a: Vec<_> = req.references.iter().map(|h| h.hash.to_string()).collect();
        assert_eq!((got_p, got_a), (want.clone(), want), "{tag}");
    }
    d.shutdown().await;
    Ok(())
}

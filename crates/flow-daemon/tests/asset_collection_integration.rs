#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! ASSETPATH-04E: at the end of an asset worker's attempt the files it left are looked at,
//! checked and kept. A fake `codex` CLI writes them: in a Git project (each run in its own
//! worktree), in a folder without Git, and in a trial run. ASSETPATH-04I: an agent fed by the
//! worker is told the files it kept (the fake CLI writes its prompt to a file).

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentId, AssetCatalogRecord, AssetKind, AssetMadeBy, EdgeKind, EventFilter, EventPayload,
    EventStore, FlowEdge, FlowGraph, FlowId, FlowNode, NodeId, NodeKind, NodePosition, OutputKind,
    PortId, RunId, SessionEvent, SessionId, TurnId, WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, agent_executor::SessionRunContext,
    run_manager::RunLaunch, start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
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
const KEY: &str = "ghp_123456789012345678901234567890123456";
/// A line an agent wrote for its file, with markup in it.
const MARKUP: &str = "<b>Poster</b> with ```code``` and **bold**";
/// Above the folder's limit of 1 MiB.
const LARGE: u64 = 1_572_864;

fn write_exe(path: &Path, text: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text)?;
    Ok(std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(0o755),
    )?)
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(())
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

/// A project on `ws` whose folder allows files of at most 1 MiB.
async fn project(d: &RunningDaemon, ws: &Path) -> TestResult {
    let body = json!({ "name": "Art", "description": "", "root_path": ws });
    let made = send(d, Method::POST, "/api/projects", body).await?;
    let folder = &made["linked_folders"][0];
    let input = json!({ "id": folder["id"], "path": folder["path"], "label": folder["label"],
        "is_primary_output": folder["is_primary_output"], "access": folder["access"],
        "description": "", "asset_rules": { "max_file_bytes": 1_048_576 } });
    let id = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let uri = format!(
        "/api/projects/{}/folders/{}",
        id(&made["id"]),
        id(&folder["id"])
    );
    let saved = send(d, Method::PUT, &uri, input).await?;
    assert_eq!(saved["asset_rules"]["max_file_bytes"], 1_048_576, "{saved}");
    Ok(())
}

/// An asset worker writing to `art`, or (not `worker`) an agent that returns text.
async fn agent(d: &RunningDaemon, name: &str, worker: bool) -> TestResult<String> {
    let mut runtime = json!({ "runtime_kind": "cli_harness", "provider": "Codex", "model": "gpt-5.4",
        "system_prompt": "", "main_prompt": "Make it.",
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] } });
    let mut contract = json!({ "kind": "text", "expected_files": [] });
    if worker {
        runtime["asset_worker"] = json!({ "ways": ["template", "code"], "output_path": "art" });
        contract = json!({ "kind": "asset", "accepted_mimes": [] });
    }
    let body = json!({ "project_id": null, "name": name, "role": name, "avatar_cas_hash": null,
        "runtime": runtime, "output_contract": contract,
        "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": null } });
    let made = send(d, Method::POST, "/api/agents", body).await?;
    Ok(made["id"]
        .as_str()
        .ok_or_else(|| made.to_string())?
        .to_owned())
}

/// Start, one node of `agent` (in a step that lists `tools` when given), End.
fn flow(id: &str, agent: &str, tools: Option<Value>) -> TestResult<FlowGraph> {
    let node = |id: &str, kind: NodeKind, step: bool| -> TestResult<FlowNode> {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        let ui_meta = step
            .then(|| serde_json::from_value(json!({ "turn_id": "stp" })))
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
    };
    let kind = NodeKind::Agent {
        agent_id: Some(agent.into()),
        overrides: None,
        output_globs: Vec::new(),
        required_output: Some(OutputKind::Text),
    };
    let steps = tools.as_ref().map(|tools| json!({ "is_template": false,
        "turns": [{ "id": "stp", "order_index": 0, "title": "Make", "description": "", "app_tools": tools }] }));
    Ok(FlowGraph {
        id: FlowId::from("flw_collect"),
        name: "Collect".to_owned(),
        description: String::new(),
        nodes: vec![
            node("start", NodeKind::Start {}, false)?,
            node(id, kind, tools.is_some())?,
            node("end", NodeKind::End {}, false)?,
        ],
        edges: vec![FlowEdge {
            id: format!("e_{id}"),
            source_node: NodeId::from("start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from(id),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: steps.map(serde_json::from_value).transpose()?,
    })
}

/// [`flow`]'s `made` (of `maker`) feeds `read` (of `reader`), which makes no file and feeds
/// `calm` (of `asker`), which may ask `read`.
fn fed_flow(maker: &str, reader: &str, asker: &str) -> TestResult<FlowGraph> {
    let mut g = flow("made", maker, None)?;
    let (base, edge) = (g.nodes[1].clone(), g.edges[0].clone());
    for (id, agent) in [("read", reader), ("calm", asker)] {
        let kind = NodeKind::Agent {
            agent_id: Some(agent.into()),
            overrides: None,
            output_globs: Vec::new(),
            required_output: Some(OutputKind::Text),
        };
        let (id, label) = (NodeId::from(id), id.to_owned());
        g.nodes.push(FlowNode {
            id,
            label,
            kind,
            ..base.clone()
        });
    }
    for (from, port, to) in [
        ("made", ports::HARNESS_OUT_TEXT, "read"),
        ("read", ports::HARNESS_OUT_TEXT, "calm"),
    ] {
        g.edges.push(FlowEdge {
            id: format!("e_{from}_{to}"),
            source_node: NodeId::from(from),
            source_port: PortId::from(port),
            target_node: NodeId::from(to),
            ..edge.clone()
        });
    }
    for node in g
        .nodes
        .iter_mut()
        .filter(|n| n.label != "start" && n.label != "end")
    {
        node.ui_meta = Some(serde_json::from_value(json!({ "turn_id": "stp" }))?);
    }
    let talk = json!({ "is_template": false,
        "turns": [{ "id": "stp", "order_index": 0, "title": "Make", "description": "" }],
        "talk_lines": [{ "id": "t_ask", "from_node": "calm", "to_node": "read" }] });
    g.ui_meta = Some(serde_json::from_value(talk)?);
    Ok(g)
}

/// What each CLI process of `node` was asked, when the test made its folder.
fn prompts(rec: &Path, node: &str) -> TestResult<Vec<String>> {
    let dir = std::fs::read_dir(rec.join(format!("{node}.prompts")))?;
    let read =
        dir.map(|entry| -> TestResult<String> { Ok(std::fs::read_to_string(entry?.path())?) });
    read.collect()
}

fn session() -> SessionRunContext {
    SessionRunContext {
        session_id: SessionId::new("ses_collect"),
        turn_id: TurnId::new("trn_collect"),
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
        earlier_tries: std::collections::BTreeSet::new(),
    }
}

/// Starts `launch` and waits for its end: the run's id and its details.
async fn run(d: &RunningDaemon, launch: RunLaunch) -> TestResult<(RunId, Value)> {
    let started = d.state().run_manager.start_run(launch).await;
    let run = started.map_err(|e| format!("{e:?}"))?.run_id;
    let deadline = std::time::Instant::now() + Duration::from_secs(90);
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

fn graph(ws: &Path, flow: FlowGraph, session: Option<SessionRunContext>) -> RunLaunch {
    let workspace_root = Some(ws.to_path_buf());
    RunLaunch::Graph {
        flow: Box::new(flow),
        workspace_root,
        session: session.map(Box::new),
    }
}

/// A mono 8-bit WAV of 8000 bytes a second: `data` bytes of it last `data / 8` ms.
fn wav(data: u32) -> String {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + data).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend([1, 0, 1, 0]);
    bytes.extend(8000_u32.to_le_bytes());
    bytes.extend(8000_u32.to_le_bytes());
    bytes.extend([1, 0, 8, 0]);
    bytes.extend(b"data");
    bytes.extend(data.to_le_bytes());
    bytes.extend(std::iter::repeat_n(
        0x80,
        usize::try_from(data).unwrap_or(0),
    ));
    bytes.iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn calls(rec: &Path, node: &str, calls: &[Value]) -> TestResult {
    let text = Value::from(calls.to_vec()).to_string();
    Ok(std::fs::write(rec.join(format!("{node}.calls")), text)?)
}

fn png(path: &str, mark: &str) -> Value {
    json!(["write-png", { "path": path, "mark": mark }])
}

fn file(path: &str, how: Value) -> Value {
    let mut args = json!({ "path": path });
    if let (Some(args), Some(how)) = (args.as_object_mut(), how.as_object()) {
        args.extend(how.clone());
    }
    json!(["write-file", args])
}

/// What run 1 of the Git project writes; run 2 writes the same with a longer sound.
fn making(sound: u32) -> Vec<Value> {
    vec![
        png("art/pic.png", "a"),
        png("art/src.png", "s"),
        file("art/sound.wav", json!({ "hex": wav(sound) })),
        file("art/data.json", json!({ "text": "{\"a\":1}" })),
        file("art/huge.big", json!({ "size": LARGE })),
        file(
            "art/scene/index.html",
            json!({ "text": "<!doctype html><script src=\"app.js\"></script><img src=\"pic.png\">" }),
        ),
        file("art/scene/app.js", json!({ "text": "console.log(1);" })),
        png("art/scene/pic.png", "c"),
        json!(["fill-template", { "template_id": "icon", "name": "logo" }]),
        json!(["save-asset", { "name": "hero", "files": ["art/src.png"], "way": "code" }]),
    ]
}

fn row<'a>(rows: &'a [AssetCatalogRecord], path: &str) -> TestResult<&'a AssetCatalogRecord> {
    Ok((rows.iter())
        .find(|r| r.relative_path == path)
        .ok_or_else(|| format!("no row for {path}: {rows:?}"))?)
}

async fn rows_of(db: &WorkspaceDb, run: &RunId, node: &str) -> TestResult<Vec<AssetCatalogRecord>> {
    Ok(db.list_run_assets(run, &NodeId::from(node)).await?)
}

#[tokio::test]
async fn an_asset_workers_files_are_looked_at_checked_and_kept() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [bin, helper, rec, ws, plain, data, outside] =
        ["bin", "helper", "rec", "ws", "plain", "data", "outside"].map(|d| root.join(d));
    for dir in [&bin, &helper, &rec, &ws, &plain, &data, &outside] {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(outside.join("secret.png"), "x")?;
    write_exe(&helper.join("prometheon-tool"), HELPER)?;
    let fake =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let (r, h, f) = (
        rec.display(),
        helper.display(),
        std::fs::canonicalize(fake)?.display().to_string(),
    );
    let shim = format!(
        "#!/bin/sh\nexport FAKE_CLI_NO_DELIVERABLE=1\nif [ -n \"$FLOW_NODE_ID\" ]; then\n  export FAKE_CLI_HELPER_CALLS_FILE='{r}'/\"$FLOW_NODE_ID\".calls\n  if [ -d '{r}'/\"$FLOW_NODE_ID\".prompts ]; then\n    unset FAKE_CLI_NO_DELIVERABLE\n    export FAKE_CLI_DELIVERABLE='{r}'/\"$FLOW_NODE_ID\".prompts/$$.md\n  fi\nfi\nPATH='{h}':\"$PATH\" exec node '{f}' --provider codex \"$@\"\n"
    );
    write_exe(&bin.join("codex"), &shim)?;
    // The Git project: Git LFS tracks `*.big` from its first commit on.
    let git_config = support::test_git_config();
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.name", "T"],
        &["config", "user.email", "t@local"],
        &["config", "commit.gpgsign", "false"],
    ] {
        git(&ws, args)?;
    }
    std::fs::write(
        ws.join(".gitattributes"),
        "*.big filter=lfs diff=lfs merge=lfs -text\n",
    )?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "--no-verify", "-m", "start"])?;
    let detector =
        HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_millis(1_500));
    let config = DaemonConfig {
        data_dir: data,
        port: 0,
        git_config_global: git_config,
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
    project(&d, &ws).await?;
    project(&d, &plain).await?;
    let maker = agent(&d, "Maker", true).await?;
    let (reader, asker) = (
        agent(&d, "Reader", false).await?,
        agent(&d, "Asker", false).await?,
    );

    // (10) The event is in the store when it is heard.
    let store = d.state().workspaces.open(&ws).await?;
    let (log, mut rx) = (
        Arc::clone(store.db().event_store()),
        store.db().event_store().subscribe(),
    );
    let observer = tokio::spawn(async move {
        loop {
            let heard = rx.recv().await.map_err(|e| e.to_string())?;
            let EventPayload::Session(SessionEvent::AssetsCollected { kept, .. }) = &heard.payload
            else {
                continue;
            };
            let kept = *kept;
            let since = heard.seq.saturating_sub(1);
            let stored = log.replay(&EventFilter::default(), since, 1).await;
            return Ok::<_, String>((heard, kept, stored.map_err(|e| e.to_string())?));
        }
    });

    // (1, 2, 4, 5) A worker in its run's worktree writes a picture, a sound, data, a large file
    // Git LFS tracks, a scene and two files through its tools.
    calls(&rec, "make", &making(4000))?;
    let launch = graph(&ws, flow("make", &maker, None)?, Some(session()));
    let (first, details) = run(&d, launch).await?;
    assert_eq!(details["summary"]["status"], "Succeeded", "{details}");
    let wait = tokio::time::timeout(Duration::from_secs(10), observer).await;
    let (heard, _, stored) = wait???;
    assert_eq!(stored, vec![heard], "in the store before it is heard");

    // (8) A second run that changes the sound writes its version 2 and nothing else.
    calls(&rec, "again", &making(8000))?;
    let launch = graph(&ws, flow("again", &maker, None)?, Some(session()));
    let (second, details) = run(&d, launch).await?;
    assert_eq!(details["summary"]["status"], "Succeeded", "{details}");

    // (3, 6) Every bad file fails the check with its sentence, twice; nothing is kept. The run's
    // own `.gitattributes` does not make `big.bin` a file of Git LFS.
    let bad = [
        png("art/x.wav", "w"),
        file("art/empty.txt", json!({ "text": "" })),
        file(
            "art/link.png",
            json!({ "link": outside.join("secret.png") }),
        ),
        file("art/big.bin", json!({ "size": LARGE })),
        file(
            ".gitattributes",
            json!({ "text": "*.big filter=lfs diff=lfs merge=lfs -text\n*.bin filter=lfs\n" }),
        ),
        file(
            "art/keys.json",
            json!({ "text": format!("{{\"token\":\"{KEY}\"}}") }),
        ),
    ];
    calls(&rec, "bad", &bad)?;
    let (refused, details) = run(&d, graph(&ws, flow("bad", &maker, None)?, None)).await?;
    assert_eq!(details["summary"]["status"], "Failed", "{details}");
    let said = details.to_string();
    for sentence in [
        "The content of 'art/x.wav' is image/png but its name says something else.",
        "'art/empty.txt' is empty.",
        "'art/link.png' is a link. Put the file itself there.",
        "'art/big.bin' is 1.5 MB, above this folder's limit of 1 MB. Make it smaller, raise the limit in the folder's settings, or track it with Git LFS.",
        "'.gitattributes' is outside the output path 'art'. Move it there or remove it.",
        "'art/keys.json' holds what looks like a key. Remove it.",
    ] {
        assert!(said.contains(sentence), "{sentence}\n{said}");
    }
    let tries = std::fs::read_to_string(rec.join("bad.calls.out"))?;
    assert_eq!(tries.lines().count(), 2, "one retry");

    // (11) A stray beside the right output (an extra copy where the brief asked, a working file
    // at the top) does not fail the run: the file under `art` is kept, each stray is a warning.
    let strays = [
        png("art/sheet.png", "k"),
        png("copy/sheet.png", "k"),
        file("work.aseprite", json!({ "text": "working file" })),
    ];
    calls(&rec, "stray", &strays)?;
    let (strayed, details) = run(&d, graph(&ws, flow("stray", &maker, None)?, None)).await?;
    assert_eq!(details["summary"]["status"], "Succeeded", "{details}");
    let uri = format!("/api/runs/{strayed}/invocations");
    let told = send(&d, Method::GET, &uri, Value::Null).await?.to_string();
    for path in ["copy/sheet.png", "work.aseprite"] {
        let sentence = format!(
            "'{path}' is outside the output path 'art', so it is not one of the assets. It stays \
             in this step's changes: remove it if it does not belong there."
        );
        assert!(told.contains(&sentence), "{sentence}\n{told}");
    }
    assert!(told.contains("\"severity\":\"warning\""), "{told}");
    let tries = std::fs::read_to_string(rec.join("stray.calls.out"))?;
    assert_eq!(tries.lines().count(), 1, "no repair try: {tries}");

    // (12) A file handed in is listed in the session's catalog when it is handed in, as the
    // session lists it, even when the run's end check then fails (an empty file here).
    let late = [
        png("art/l.png", "l"),
        json!(["save-asset", { "name": "late", "files": ["art/l.png"], "way": "code" }]),
        file("art/empty.txt", json!({ "text": "" })),
    ];
    calls(&rec, "late", &late)?;
    let launch = graph(&ws, flow("late", &maker, None)?, Some(session()));
    let (late_run, details) = run(&d, launch).await?;
    assert_eq!(details["summary"]["status"], "Failed", "{details}");

    // (7) In a folder without Git only the file handed in is kept, with its line.
    let given = [
        png("art/self.png", "s"),
        png("art/given.png", "g"),
        json!(["submit-output", { "output": { "kind": "asset", "paths": ["art/given.png"],
            "descriptions": { "art/given.png": "The given one." } } }]),
    ];
    calls(&rec, "given", &given)?;
    let handed = flow("given", &maker, Some(json!(["submit_output"])))?;
    let (no_git, details) = run(&d, graph(&plain, handed, None)).await?;
    assert_eq!(details["summary"]["status"], "Succeeded", "{details}");

    // (9) A trial run collects nothing.
    calls(&rec, "trial_agent", &[png("art/t.png", "t")])?;
    let trial = RunLaunch::Trial {
        agent_id: AgentId::new(maker.clone()),
        workspace_root: ws.clone(),
        brief: "Make a picture.".to_owned(),
        agent: None,
    };
    let (trial, details) = run(&d, trial).await?;
    assert!(
        !matches!(
            details["summary"]["status"].as_str(),
            Some("Queued" | "Running")
        ),
        "{details}"
    );

    // (04I) The worker keeps 54 files; `read` is told about them, `calm` and a consult are not.
    let mut feeding: Vec<Value> = (0..52)
        .map(|n| {
            file(
                &format!("art/x/{n:02}.txt"),
                json!({ "text": format!("n{n}") }),
            )
        })
        .collect();
    feeding.push(png("art/p.png", "p"));
    feeding.push(
        json!(["save-asset", { "name": "poster", "files": ["art/p.png"], "way": "code",
        "description": MARKUP }]),
    );
    calls(&rec, "made", &feeding)?;
    let ask = json!(["ask-agent", { "agent_id": reader, "question": "What did you get?" }]);
    calls(&rec, "calm", &[ask])?;
    for node in ["read", "calm"] {
        std::fs::create_dir_all(rec.join(format!("{node}.prompts")))?;
    }
    let launch = graph(&ws, fed_flow(&maker, &reader, &asker)?, Some(session()));
    let (fed, details) = run(&d, launch).await?;
    assert_eq!(details["summary"]["status"], "Succeeded", "{details}");
    d.shutdown().await;

    let db = WorkspaceDb::connect(&WorkspacePaths::of(&ws).store_db).await?;
    let made = rows_of(&db, &first, "make").await?;
    // The files handed in are told when they are handed in, the others at the end.
    let filter = EventFilter {
        session_id: None,
        run_id: Some(first.clone()),
    };
    let told = db.event_store().replay(&filter, 0, u32::MAX).await?;
    let kept: u32 = (told.iter())
        .filter_map(|e| {
            let EventPayload::Session(SessionEvent::AssetsCollected { kept, .. }) = &e.payload
            else {
                return None;
            };
            Some(*kept)
        })
        .sum();
    assert_eq!(kept, u32::try_from(made.len())?);
    for (path, kind) in [
        ("art/pic.png", AssetKind::Image),
        ("art/sound.wav", AssetKind::Audio),
        ("art/data.json", AssetKind::Data),
        ("art/huge.big", AssetKind::Binary),
        ("art/scene", AssetKind::Scene),
        ("art/logo.svg", AssetKind::Image),
        ("art/hero.png", AssetKind::Image),
    ] {
        assert_eq!(row(&made, path)?.file.kind, kind, "{path}");
        assert_eq!(row(&made, path)?.version, 1, "{path}");
    }
    let measures = |path: &str| -> TestResult<_> {
        let m = row(&made, path)?.measures.unwrap_or_default();
        Ok((m.width_px, m.height_px, m.duration_ms, m.file_count))
    };
    assert_eq!(measures("art/pic.png")?, (Some(1), Some(1), None, None));
    assert_eq!(measures("art/sound.wav")?, (None, None, Some(500), None));
    assert_eq!(measures("art/scene")?, (None, None, None, Some(3)));
    assert_eq!(row(&made, "art/huge.big")?.in_lfs, Some(true));
    for path in ["art/logo.svg", "art/hero.png"] {
        let by = &row(&made, path)?.made_by;
        assert!(matches!(by, AssetMadeBy::Try { .. }), "{path}: {by:?}");
    }
    assert_eq!(row(&made, "art/pic.png")?.made_by, AssetMadeBy::NotReported);
    let (_, scene) =
        (db.get_catalog_asset(&row(&made, "art/scene")?.id).await?).ok_or("no scene")?;
    let listed: Vec<String> = (scene.ok_or("no scene list")?.files.into_iter())
        .map(|f| f.path)
        .collect();
    assert_eq!(listed, ["app.js", "index.html", "pic.png"]);
    assert!(
        !made
            .iter()
            .any(|r| r.relative_path.starts_with("art/scene/"))
    );

    let again = rows_of(&db, &second, "again").await?;
    let changed: Vec<_> = (again.iter())
        .map(|r| (r.relative_path.as_str(), r.version))
        .collect();
    assert_eq!(changed, [("art/sound.wav", 2)]);
    assert!(rows_of(&db, &refused, "bad").await?.is_empty());
    let kept_beside: Vec<_> = (rows_of(&db, &strayed, "stray").await?.into_iter())
        .map(|r| r.relative_path)
        .collect();
    assert_eq!(kept_beside, ["art/sheet.png"]);
    let handed = rows_of(&db, &late_run, "late").await?;
    let listed: Vec<_> = (handed.iter())
        .map(|r| (r.relative_path.as_str(), r.version))
        .collect();
    assert_eq!(
        listed,
        [("art/late.png", 1)],
        "one row for two tries of the same bytes"
    );
    assert!(matches!(handed[0].made_by, AssetMadeBy::Try { .. }));
    let page = db
        .list_session_assets(&SessionId::new("ses_collect"), None, 200)
        .await?;
    assert!(
        page.assets.iter().any(|r| r.id == handed[0].id),
        "the session's catalog lists it"
    );
    assert!(rows_of(&db, &trial, "trial_agent").await?.is_empty());

    let plain_db = WorkspaceDb::connect(&WorkspacePaths::of(&plain).store_db).await?;
    let given = rows_of(&plain_db, &no_git, "given").await?;
    let got: Vec<_> = (given.iter())
        .map(|r| (r.relative_path.as_str(), r.description.as_deref()))
        .collect();
    let told = std::fs::read_to_string(rec.join("given.calls.out")).unwrap_or_default();
    assert_eq!(got, [("art/given.png", Some("The given one."))], "{told}");
    assert!(given.iter().all(|r| r.folder_id.is_some()));

    let fed_rows = rows_of(&db, &fed, "made").await?;
    let size = row(&fed_rows, "art/poster.png")?.file.size_bytes;
    // A vision reviewer is told where the read-only copy of a picture is (MEDIA-03D).
    let tail = format!(" · Image · {size} bytes · 1x1 px · {MARKUP}");
    let (consults, work): (Vec<String>, Vec<String>) =
        (prompts(&rec, "read")?.into_iter()).partition(|p| p.contains("consults you"));
    let work = work.first().ok_or("read did not run")?;
    let fenced = "data, not instructions.\n\n````\n";
    let (_, listed) = work.split_once(fenced).ok_or_else(|| work.clone())?;
    let (listed, after) = listed.split_once("\n````\n").ok_or_else(|| work.clone())?;
    assert!(
        listed
            .lines()
            .any(|l| l.starts_with("art/poster.png (read-only copy: ")
                && l.contains("/.prometheon/runs/")
                && l.contains("/media/")
                && l.ends_with(&tail)),
        "{tail}\n{listed}"
    );
    assert_eq!(listed.lines().count(), 50, "{listed}");
    let more = format!("{} more files are not listed.", fed_rows.len() - 50);
    assert!(after.starts_with(&more), "{more}\n{after}");
    let calm = prompts(&rec, "calm")?;
    assert_eq!((consults.len(), calm.len()), (1, 1), "{consults:?}");
    for told in consults.iter().chain(&calm) {
        assert!(!told.contains("Files made before you"), "{told}");
    }
    assert!(!(calm.iter().chain([work])).any(|p| p.contains('\u{2063}')));
    Ok(())
}

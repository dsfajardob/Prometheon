#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! STUDIO-02B: what a child flow's asset worker collected reaches its parent. In a Git project
//! the file travels on the child's branch and the next step (`game` -> `site`) is told of it; in
//! a folder without Git it is copied into `sessions/<top>/handover/<child>/` beside its
//! `manifest.json`, which the runs of the tree may only read; a link on the way is refused, and
//! nothing lands in the data folder. Only a fake `codex` CLI runs.

mod support;

use std::{collections::BTreeSet, path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{FlowEngineBackend as _, HandoverAssetManifest, HandoverRecord, SessionId};
use flow_daemon::{DaemonConfig, RunningDaemon, handover_assets, start_daemon_with_detector};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Stands in for the `prometheon-tool` helper: the same call on `/mcp` with the run's ticket.
const HELPER: &str = r#"#!/usr/bin/env node
const [command, args = '{}'] = process.argv.slice(2);
const params = { name: command.replaceAll('-', '_'), arguments: JSON.parse(args) };
const body = JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params });
const headers = { authorization: `Bearer ${process.env.PROMETHEON_RUN_TICKET}`, 'content-type': 'application/json' };
(async () => {
  const res = await fetch(process.env.PROMETHEON_TOOL_URL, { method: 'POST', headers, body });
  console.log(JSON.stringify(await res.json()));
})();
"#;

fn write_exe(path: &Path, text: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text)?;
    Ok(std::fs::set_permissions(
        path,
        std::fs::Permissions::from_mode(0o755),
    )?)
}

fn git(dir: &Path, args: &[&str]) -> TestResult<bool> {
    let config = support::test_git_config().ok_or("no sandbox config")?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    Ok(out.status.success())
}

async fn send(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// An asset worker writing below `art` (`worker`), or an agent that returns text.
async fn agent(d: &RunningDaemon, name: &str, worker: bool) -> TestResult<Value> {
    let mut runtime = json!({ "runtime_kind": "cli_harness", "provider": "Codex", "model": "gpt-5.4",
        "system_prompt": "", "main_prompt": "Make it.",
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] } });
    let mut contract = json!({ "kind": "text", "expected_files": [] });
    if worker {
        runtime["asset_worker"] = json!({ "ways": ["template"], "output_path": "art" });
        contract = json!({ "kind": "asset", "accepted_mimes": [] });
    }
    let body = json!({ "project_id": null, "name": name, "role": name, "avatar_cas_hash": null,
        "runtime": runtime, "output_contract": contract,
        "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": null } });
    let (status, made) = send(d, Method::POST, "/api/agents", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    Ok(made["id"].clone())
}

/// Saves the flow `id` of `steps`, `agents`, flow steps and `(from, port, to)` links.
async fn save(
    d: &RunningDaemon,
    id: &str,
    parts: [Value; 3],
    links: &[(&str, &str, &str)],
) -> TestResult {
    let [turns, agents, subflow_nodes] = parts;
    let links: Vec<Value> = (links.iter().enumerate())
        .map(|(i, (from, out, to))| {
            json!({"id": format!("c{i}"), "from_node": from, "from_port": out,
            "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
        })
        .collect();
    let config = json!({"schema_version": 1, "flow_id": id, "name": id, "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "inputs": [], "loops": [], "agents": agents,
        "subflow_nodes": subflow_nodes, "connections": links});
    let config: flow_contracts::FlowConfigFile = serde_json::from_value(config)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let (status, body) = send(d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
    assert_eq!(status, StatusCode::CREATED, "{id}: {body}");
    Ok(())
}

fn step(id: &str, order: u32, tools: Value) -> Value {
    json!({"id": id, "order_index": order, "title": id, "description": "", "output_kind": "Any", "app_tools": tools})
}

fn one_agent(node: &str, agent: &Value, turn: &str) -> Value {
    json!([{"node_id": node, "label": node, "agent_id": agent, "turn_id": turn, "output_globs": [],
        "position": {"x": 1, "y": 0}}])
}

/// Runs `flw_top` on the project at `root` (its folder bound to `target`) to its end: the top
/// session and what its two flow steps were handed.
async fn run(
    d: &RunningDaemon,
    root: &Path,
    target: Option<&str>,
) -> TestResult<(Value, Vec<HandoverRecord>)> {
    let body = json!({"name": "P", "description": "", "root_path": root});
    let (_, project) = send(d, Method::POST, "/api/projects", body).await?;
    let binding =
        json!([{"folder_id": project["linked_folders"][0]["id"], "target_branch": target}]);
    let req = json!({"project_id": project["id"], "flow_id": "flw_top", "title": "s", "brief": "Goal",
        "yolo_enabled": true, "turns": [], "delivery_policy": "Manual", "folder_bindings": binding});
    let (status, top) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{top}");
    let uri = format!("/api/sessions/{}", top["id"].as_str().ok_or("id")?);
    for _ in 0..900 {
        let (_, now) = send(d, Method::GET, &uri, Value::Null).await?;
        if ["Completed", "Failed", "Stopped", "Cancelled"]
            .iter()
            .any(|s| now["status"] == *s)
        {
            let store = d.state().workspaces.open(root).await?;
            let id = SessionId::new(now["id"].as_str().ok_or("id")?);
            let handed = store.db().list_handovers(&id).await?;
            return Ok((now, handed));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session did not end".into())
}

/// The manifest of `handed`'s handover folder in `root`, and that folder.
fn manifest(
    root: &Path,
    handed: &HandoverRecord,
) -> TestResult<(HandoverAssetManifest, std::path::PathBuf)> {
    let dir = root.join(format!(
        ".prometheon/sessions/{}/handover/{}",
        handed.top_session_id, handed.child_session_id
    ));
    let read: HandoverAssetManifest =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json"))?)?;
    let entries = serde_json::to_value(&read.entries)?;
    assert_eq!(
        handed.values.get("assets"),
        Some(&entries),
        "the assets value"
    );
    Ok((read, dir))
}

/// Every file and folder name below `dir`.
fn names_below(dir: &Path) -> TestResult<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        names.push(entry.file_name().to_string_lossy().into_owned());
        if entry.file_type()?.is_dir() {
            names.extend(names_below(&entry.path())?);
        }
    }
    Ok(names)
}

#[tokio::test]
async fn a_child_flows_collected_assets_travel_on_its_branch_or_are_staged_beside_the_code()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [bin, helper, rec, ws, plain, data, outside] =
        ["bin", "helper", "rec", "ws", "plain", "data", "outside"].map(|d| root.join(d));
    for dir in [
        &bin,
        &helper,
        &rec,
        &ws,
        &plain,
        &data,
        &outside,
        &rec.join("writer.prompts"),
    ] {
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
        "#!/bin/sh\nexport FAKE_CLI_NO_DELIVERABLE=1\nif [ -n \"$FLOW_NODE_ID\" ]; then\n  export FAKE_CLI_HELPER_CALLS_FILE='{r}'/\"$FLOW_NODE_ID\".calls\n  if [ -d '{r}'/\"$FLOW_NODE_ID\".prompts ]; then\n    unset FAKE_CLI_NO_DELIVERABLE\n    export FAKE_CLI_DELIVERABLE='{r}'/\"$FLOW_NODE_ID\".prompts/$$.md\n  fi\nfi\nPATH='{h}':\"$PATH\" exec node '{f}' --provider codex \"$@\"\n"
    );
    write_exe(&bin.join("codex"), &shim)?;
    let calls = json!([["write-png", {"path": "art/logo.png", "mark": "g"}],
        ["submit-output", {"output": {"kind": "asset", "paths": ["art/logo.png"]}}]]);
    std::fs::write(rec.join("maker.calls"), calls.to_string())?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "init"],
    ] {
        assert!(git(&ws, args)?, "git {args:?}");
    }
    let detector =
        HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_millis(1_500));
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
    let (maker, writer) = (
        agent(&d, "Maker", true).await?,
        agent(&d, "Writer", false).await?,
    );
    let tools = json!(["submit_output"]);
    let game = [
        json!([step("make", 1, tools)]),
        one_agent("maker", &maker, "make"),
        json!([]),
    ];
    save(&d, "flw_game", game, &[("start", "out", "maker")]).await?;
    let site = [
        json!([step("build", 1, Value::Null)]),
        one_agent("writer", &writer, "build"),
        json!([]),
    ];
    save(&d, "flw_site", site, &[("start", "out", "writer")]).await?;
    let sub = |node: &str, flow: &str, turn: &str| {
        json!({"node_id": node, "label": node, "flow_id": flow,
        "output_kind": "Data", "turn_id": turn, "position": {"x": 1, "y": 0}})
    };
    let steps = json!([
        step("s_game", 1, Value::Null),
        step("s_site", 2, Value::Null)
    ]);
    let nodes = json!([
        sub("game", "flw_game", "s_game"),
        sub("site", "flw_site", "s_site")
    ]);
    let links = [("start", "out", "game"), ("game", "text", "site")];
    save(&d, "flw_top", [steps, json!([]), nodes], &links).await?;

    // In Git the asset travels on the child's branch, reaches the top's and `site` is told of it.
    let (top, handed) = run(&d, &ws, Some("main")).await?;
    assert_eq!(top["status"], "Completed", "{top}");
    let nodes: Vec<&str> = handed.iter().map(|h| h.parent_node_id.as_str()).collect();
    assert_eq!(nodes, ["game", "site"]);
    let (read, dir) = manifest(&ws, &handed[0])?;
    let [entry] = read.entries.as_slice() else {
        return Err(format!("one entry expected: {read:?}").into());
    };
    assert_eq!(
        (
            entry.record.relative_path.as_str(),
            entry.staged_path.as_deref()
        ),
        ("art/logo.png", None)
    );
    assert!(
        !dir.join("art").exists(),
        "nothing is copied for a file on a branch"
    );
    let branch =
        flow_contracts::session_branch_name(&SessionId::new(top["id"].as_str().ok_or("id")?));
    assert!(git(
        &ws,
        &["cat-file", "-e", &format!("{branch}:art/logo.png")]
    )?);
    let told = names_below(&rec.join("writer.prompts"))?;
    let told = std::fs::read_to_string(
        rec.join("writer.prompts")
            .join(told.first().ok_or("no prompt")?),
    )?;
    assert!(told.contains("art/logo.png"), "{told}");

    // In a folder without Git it is copied beside the code, and the tree's runs may only read it.
    let (top, handed) = run(&d, &plain, None).await?;
    assert_eq!(top["status"], "Completed", "{top}");
    let (read, dir) = manifest(&plain, &handed[0])?;
    let [entry] = read.entries.as_slice() else {
        return Err(format!("one entry expected: {read:?}").into());
    };
    let staged = format!(
        ".prometheon/sessions/{}/handover/{}/art/logo.png",
        top["id"].as_str().ok_or("id")?,
        handed[0].child_session_id
    );
    assert_eq!(entry.staged_path.as_deref(), Some(staged.as_str()));
    assert_eq!(
        std::fs::read(plain.join(&staged))?,
        std::fs::read(plain.join("art/logo.png"))?
    );
    assert!(
        !std::fs::symlink_metadata(plain.join(&staged))?
            .file_type()
            .is_symlink()
    );
    let paths = flow_contracts::WorkspacePaths::of(&plain);
    let top_id = SessionId::new(top["id"].as_str().ok_or("id")?);
    let read_only = handover_assets::tree_handover_read_only(&paths, &top_id).await;
    assert_eq!(
        read_only.first(),
        dir.parent().map(Path::to_path_buf).as_ref()
    );

    // A link on the way to the handover folder, or inside it, is refused: nothing is copied.
    let store = d.state().workspaces.open(&plain).await?;
    let child = &handed[0].child_session_id;
    let sessions = plain.join(".prometheon/sessions");
    std::fs::create_dir_all(sessions.join("ses_linked"))?;
    std::os::unix::fs::symlink(&outside, sessions.join("ses_linked/handover"))?;
    std::fs::create_dir_all(sessions.join(format!("ses_inner/handover/{child}")))?;
    std::os::unix::fs::symlink(
        &outside,
        sessions.join(format!("ses_inner/handover/{child}/art")),
    )?;
    for top in ["ses_linked", "ses_inner"] {
        let top = SessionId::new(top);
        let again = handover_assets::hand_tree_assets(&store, &top, child, &BTreeSet::new()).await;
        assert!(again.entries.is_empty(), "{again:?}");
    }
    let linked =
        handover_assets::tree_handover_read_only(&paths, &SessionId::new("ses_linked")).await;
    assert!(linked.is_empty(), "{linked:?}");
    assert!(names_below(&outside)?.is_empty());
    // Nothing of the work lands in the data folder.
    let in_data = names_below(&data)?;
    let work = ["manifest.json", "logo.png", "handover", ".prometheon"];
    assert!(
        !in_data.iter().any(|n| work.contains(&n.as_str())),
        "{in_data:?}"
    );
    d.shutdown().await;
    Ok(())
}

#[test]
fn a_flows_own_assets_value_is_kept_and_read_item_by_item() -> TestResult {
    use flow_contracts::projects_agents::{DataFieldDef, DataFieldType};
    let record = json!({"id": "asc_1", "run_id": "run_1", "node_id": "pic", "iteration": 1,
        "relative_path": "art/logo.png", "made_by": {"by": "not_reported"}, "version": 1,
        "file": {"hash": "a".repeat(64), "size_bytes": 3, "mime": "image/png", "kind": "Image",
            "filename": "logo.png", "producer_node": "pic"}, "collected_at_utc_ms": 5});
    let entry = flow_contracts::HandoverAssetEntry {
        record: serde_json::from_value(record)?,
        staged_path: None,
    };
    let field = |name: &str| DataFieldDef {
        name: name.to_owned(),
        field_type: DataFieldType::Assets,
        required: false,
        description: None,
    };
    let mut returns = flow_engine::handover::ChildReturns {
        declared: vec![field("assets"), field("art")],
        ..Default::default()
    };
    // Nothing of its own: the manifest's entries are the value.
    let entries = std::slice::from_ref(&entry);
    assert!(handover_assets::attach_assets(&mut returns, entries).is_empty());
    assert_eq!(returns.values.get("assets"), Some(&json!([entry])));
    // Its own value is kept, and each item of a field of type `assets` is read as an asset.
    let own = json!([entry, {"path": "x"}]);
    returns.values = [("assets", own.clone()), ("art", json!("logo"))]
        .map(|(k, v)| (k.to_owned(), v))
        .into();
    let problems = handover_assets::attach_assets(&mut returns, entries);
    assert_eq!(
        problems,
        [
            "Item 2 of 'assets' is not an asset a session inside handed over.",
            "'art' is not a list of assets."
        ]
    );
    assert_eq!(returns.values.get("assets"), Some(&own));
    Ok(())
}

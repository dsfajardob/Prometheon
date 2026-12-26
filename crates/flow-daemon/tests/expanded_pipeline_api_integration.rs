#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! TREE-01E, end to end over the HTTP API with a fake CLI: a tree of three flows exported as
//! one bundle and imported again under new ids and names (a key refused first); the use counts,
//! the delete guard and the archive warning name the parents the import rewrote; a session of
//! the imported tree whose flows change while it runs: the sessions inside run what the top
//! froze, and `/pipeline` and the chat's `session_state` show those pinned flows and the
//! handovers. Temp folders; only a fake CLI written by the test runs.

mod support;

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header, request::Builder},
};
use flow_contracts::{
    AgentId, COORDINATOR_NODE_ID, CliProviderDetector, CoordinatorCommandKind, FlowConfigFile,
    FlowEngineBackend as _, FlowId, HarnessDetection, HarnessId, LoginState, NodeId,
    OutputContract, RunId, SessionId, SessionPipelineResponse, ToolGrantSet,
    session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, ToolContext,
    coordinator_tools::{COORDINATOR_MCP_PATH, CoordinatorScope},
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Detects Hermes at the fake CLI the test writes.
struct FakeHermes(PathBuf);

#[async_trait::async_trait]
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

/// A request as the screens send it; a null body is none.
async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder().method(method).uri(uri);
    answer(d, req.header(header::ORIGIN, d.origin()), body).await
}

async fn answer(d: &RunningDaemon, req: Builder, body: Value) -> TestResult<(StatusCode, Value)> {
    let req = (req.header(header::HOST, d.addr().to_string()))
        .header(header::CONTENT_TYPE, "application/json");
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A step of [`flow`]: an agent node, or a flow step running a flow (at a pinned version).
enum Step<'a> {
    Agent(&'a str),
    Runs(&'a str, Option<u32>),
}

/// Flow `id` named `name`, one step each, each handed the output of the one before.
fn flow(id: &str, name: &str, steps: &[Step<'_>]) -> Value {
    let at = json!({"x": 0, "y": 0});
    let (mut turns, mut agents, mut runs, mut links) = (vec![], vec![], vec![], vec![]);
    for (i, step) in steps.iter().enumerate() {
        let (node, turn) = (format!("n{i}"), format!("step{i}"));
        turns.push(
            json!({"id": turn, "order_index": i + 1, "title": turn, "description": "",
            "output_kind": "Any"}),
        );
        let mut one = json!({"node_id": node, "label": node, "turn_id": turn, "position": at});
        match step {
            Step::Agent(agent) => {
                one["agent_id"] = json!(agent);
                agents.push(one);
            }
            Step::Runs(flow, pin) => {
                (one["flow_id"], one["pinned_version"]) = (json!(flow), json!(pin));
                one["output_kind"] = json!("Any");
                runs.push(one);
            }
        }
        let from = i
            .checked_sub(1)
            .map_or(("start".to_owned(), "out"), |b| (format!("n{b}"), "text"));
        links.push(json!({"id": format!("c{i}"), "from_node": from.0, "from_port": from.1,
            "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
    }
    json!({"schema_version": 1, "flow_id": id, "name": name, "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": at},
        "end_node": {"node_id": "end", "label": "End", "position": at},
        "turns": turns, "inputs": [], "loops": [], "agents": agents, "subflow_nodes": runs,
        "connections": links})
}

/// Creates (`POST`) or changes (`PUT`) the flow of `config`.
async fn save(d: &RunningDaemon, method: Method, config: Value) -> TestResult<Value> {
    let config: FlowConfigFile = serde_json::from_value(config)?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    let uri = if method == Method::PUT {
        format!("/api/flows/{}", config.flow_id)
    } else {
        "/api/flows".to_owned()
    };
    let (status, body) = send(d, method, &uri, graph).await?;
    assert!(status.is_success(), "{status}: {body}");
    Ok(body)
}

/// A global agent on the fake Hermes whose prompt is `prompt`; its id.
async fn agent(d: &RunningDaemon, prompt: &str) -> TestResult<String> {
    let body = json!({"project_id": null, "name": prompt, "role": "Writer", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default",
            "effort": null, "system_prompt": "", "main_prompt": prompt, "tools": {"read": true,
            "edit": true, "shell": false, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "ui_meta": null, "loop_guard": null,
        "budgets": {"timeout_secs": 90, "max_turns": null, "max_consults": null}});
    let (status, made) = send(d, Method::POST, "/api/agents", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    Ok(made["id"].as_str().ok_or("no agent id")?.to_owned())
}

/// A daemon whose Hermes is a script noting each call in `calls`: `hold` (then waiting while
/// the file `hold` is there, at most a minute), `one` or `two`.
async fn start(root: &Path) -> TestResult<RunningDaemon> {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*LEAF_ONE*) echo one >> '{0}/calls';;\n*LEAF_TWO*) echo two >> '{0}/calls';;\n*HOLD_HERE*) echo hold >> '{0}/calls'\n  i=0; while [ -f '{0}/hold' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done;;\nesac\necho done\n",
        root.display()
    );
    let bin = root.join("hermes");
    std::fs::write(&bin, script)?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(bin));
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
}

fn calls(root: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(root.join("calls")).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

async fn wait_for(what: &str, mut done: impl AsyncFnMut() -> TestResult<bool>) -> TestResult {
    for _ in 0..600 {
        if done().await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("timed out waiting for {what}").into())
}

fn sorted_ids(list: &Value) -> Vec<String> {
    let mut ids: Vec<String> = (list.as_array().into_iter().flatten())
        .filter_map(|f| f["flow_id"].as_str().map(str::to_owned))
        .collect();
    ids.sort();
    ids
}

fn want_parents(mid: &str, top: &str) -> Vec<String> {
    let mut want = vec![mid.to_owned(), top.to_owned()];
    want.sort();
    want
}

/// What the chat's `session_state` on `sid` lists inside it, asked as its coordinator.
async fn sessions_inside(d: &RunningDaemon, ws: &Path, sid: &str) -> TestResult<Value> {
    let sid = SessionId::new(sid);
    let ctx = ToolContext {
        invocation_id: "inv_state".to_owned(),
        run_id: RunId::new("run_state"),
        node_id: NodeId::new(COORDINATOR_NODE_ID),
        kind: InvocationKind::Consult,
        session_id: Some(sid.clone()),
        turn_id: None,
        card_id: None,
        workspace_root: ws.to_path_buf(),
        working_dir: ws.to_path_buf(),
        grants: ToolGrantSet::default(),
        output_contract: OutputContract::Any,
        asset_worker: None,
    };
    let scope = CoordinatorScope::new(sid, None, vec![CoordinatorCommandKind::SessionState], 0);
    let ticket = (d.state().tool_service).issue_coordinator(ctx, scope, Duration::from_secs(60));
    let bearer = format!("Bearer {}", ticket.ok_or("no ticket")?.expose());
    let req = Request::builder()
        .method(Method::POST)
        .uri(COORDINATOR_MCP_PATH);
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "session_state", "arguments": {}}});
    let (status, body) = answer(d, req.header(header::AUTHORIZATION, bearer), call).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(body["result"]["structuredContent"]["inside"].clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_imported_tree_runs_on_its_new_ids_and_its_pipeline_keeps_what_it_launched_with()
-> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    std::fs::write(root.join("hold"), "")?;
    let d = start(&root).await?;
    let (hold, one, two) = (
        agent(&d, "HOLD_HERE").await?,
        agent(&d, "LEAF_ONE").await?,
        agent(&d, "LEAF_TWO").await?,
    );
    for config in [
        flow("flw_leaf", "Leaf", &[Step::Agent(&one)]),
        flow("flw_mid", "Mid", &[Step::Runs("flw_leaf", None)]),
        flow(
            "flw_top",
            "Top",
            &[Step::Agent(&hold), Step::Runs("flw_mid", None)],
        ),
    ] {
        save(&d, Method::POST, config).await?;
    }

    // The tree comes back under new ids and names; a key in any of its flows is refused first.
    let uri = "/api/flows/flw_top/export?bundle=true";
    let (status, bundle) = send(&d, Method::GET, uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{bundle}");
    let mut keyed = bundle.clone();
    keyed["flows"][0]["description"] = json!("ghp_0123456789abcdefghijABCDEFGHIJ");
    let (status, refused) = send(&d, Method::POST, "/api/flows/import", keyed).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(
        refused.to_string().contains("flows[0].description"),
        "{refused}"
    );
    let (status, imported) = send(&d, Method::POST, "/api/flows/import", bundle).await?;
    assert_eq!(status, StatusCode::CREATED, "{imported}");
    let entries = imported["flows"].as_array().ok_or("no entries")?;
    let names: Vec<_> = entries.iter().map(|e| e["name"].clone()).collect();
    assert_eq!(names, [json!("Leaf 2"), json!("Mid 2"), json!("Top 2")]);
    let ids: Vec<&str> = entries
        .iter()
        .filter_map(|e| e["flow_id"].as_str())
        .collect();
    let [leaf, mid, top] = ids[..] else {
        return Err(format!("three flows expected: {imported}").into());
    };
    assert!(
        !["flw_leaf", "flw_mid", "flw_top"]
            .iter()
            .any(|old| ids.contains(old)),
        "{ids:?}"
    );

    // Use counts and the delete guard see the parents the import rewrote.
    let (_, counts) = send(&d, Method::GET, "/api/flows/use-counts", Value::Null).await?;
    let row = (counts.as_array().into_iter().flatten()).find(|r| r["flow_id"] == leaf);
    let parents = sorted_ids(&row.ok_or("no leaf row")?["used_by"]);
    assert_eq!(parents, want_parents(mid, top));
    let (status, refused) = send(
        &d,
        Method::DELETE,
        &format!("/api/flows/{leaf}"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let said = refused["detail"].as_str().unwrap_or_default();
    for parent in [format!("Mid 2 ({mid})"), format!("Top 2 ({top})")] {
        assert!(said.contains(&parent), "{said}");
    }

    // The top's flow step pinned at the version the import wrote; a session of it.
    save(
        &d,
        Method::PUT,
        flow(
            top,
            "Top 2",
            &[Step::Agent(&hold), Step::Runs(mid, Some(1))],
        ),
    )
    .await?;
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = send(&d, Method::POST, "/api/projects", project).await?;
    let req = json!({"project_id": project["id"], "flow_id": top, "title": "Run", "brief": "Go",
        "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    let (status, session) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let sid = session["id"].as_str().ok_or("no session id")?.to_owned();

    // While its first step runs, both flows inside change: the middle one (its step's label)
    // and the leaf (another agent). Then it runs to its end.
    wait_for("the first step", async || Ok(!calls(&root).is_empty())).await?;
    let mut edited = flow(mid, "Mid 2", &[Step::Runs(leaf, None)]);
    edited["subflow_nodes"][0]["label"] = json!("edited");
    save(&d, Method::PUT, edited).await?;
    save(&d, Method::PUT, flow(leaf, "Leaf 2", &[Step::Agent(&two)])).await?;
    std::fs::remove_file(root.join("hold"))?;
    wait_for("the session to end", async || {
        let (_, now) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}"),
            Value::Null,
        )
        .await?;
        assert_ne!(now["status"], "Failed", "{now}");
        Ok(now["status"] == "Completed")
    })
    .await?;
    assert_eq!(
        calls(&root),
        ["hold", "one"],
        "the leaf ran as the top froze it"
    );

    // The pipeline reads the same from the top and from the deepest session: the flows as
    // frozen at the launch, the middle one at its pinned version, and each handover.
    let mut seen: Vec<SessionPipelineResponse> = Vec::new();
    for at in 0..2 {
        let from = seen
            .first()
            .and_then(|p| p.nodes.last())
            .map_or(sid.clone(), |n| n.session.session_id.to_string());
        let uri = format!("/api/sessions/{from}/pipeline");
        let (status, body) = send(&d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{at}: {body}");
        seen.push(serde_json::from_value(body)?);
    }
    assert_eq!(seen[0], seen[1]);
    let p = &seen[0];
    let mut frozen: Vec<_> = (p.tree_flows.iter())
        .map(|f| {
            let labels = (f.flow.subflow_nodes.iter().flatten()).map(|s| s.label.as_str());
            let agents =
                (f.flow.agents.iter()).filter_map(|a| a.agent_id.as_ref().map(AgentId::as_str));
            (
                f.flow_id.as_str(),
                f.pinned_version.map(NonZeroU32::get),
                labels.chain(agents).collect::<Vec<_>>(),
            )
        })
        .collect();
    frozen.sort();
    let mut want = vec![(mid, Some(1), vec!["n0"]), (leaf, None, vec![one.as_str()])];
    want.sort();
    assert_eq!(frozen, want);
    let nodes: Vec<_> = (p.nodes.iter())
        .map(|n| {
            let handover = n
                .handover
                .as_ref()
                .map(|h| (h.flow_id.as_str(), h.deterministic_note.lines().next()));
            (
                n.session.flow_id.as_ref().map(FlowId::as_str),
                n.pinned_version.map(NonZeroU32::get),
                n.summary.as_str(),
                handover,
            )
        })
        .collect();
    assert_eq!(
        nodes,
        [
            (Some(top), None, "Completed, 2 of 2 steps done.", None),
            (
                Some(mid),
                Some(1),
                "Completed, 1 of 1 steps done.",
                Some((mid, Some("Mid 2 completed.")))
            ),
            (
                Some(leaf),
                None,
                "Completed, 1 of 1 steps done.",
                Some((leaf, Some("Leaf 2 completed.")))
            ),
        ]
    );

    // The chat on the top lists both sessions inside it with what they handed back.
    let inside = sessions_inside(&d, &ws, &sid).await?;
    let rows: Vec<_> = (inside.as_array().into_iter().flatten())
        .map(|s| (s["session_id"].clone(), s["handover"]["status"].clone()))
        .collect();
    let kids = p
        .nodes
        .iter()
        .skip(1)
        .map(|n| (json!(n.session.session_id), json!("completed")));
    assert_eq!(rows, kids.collect::<Vec<_>>());

    // Archiving a flow others run warns with their names and keeps it.
    let uri = format!("/api/flows/{leaf}/archive");
    let (status, warned) = send(&d, Method::POST, &uri, json!({"archived": true})).await?;
    assert_eq!(
        (status, sorted_ids(&warned["used_by"])),
        (StatusCode::OK, want_parents(mid, top))
    );
    d.shutdown().await;
    Ok(())
}

/// The agent the one step of a flow file `flow` (a `FlowConfigFile` as JSON) runs.
fn first_agent(flow: &Value) -> &Value {
    &flow["agents"][0]["agent_id"]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bundle_whose_step_pins_its_flow_imports_again() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let d = start(&root).await?;
    let (one, two) = (agent(&d, "LEAF_ONE").await?, agent(&d, "LEAF_TWO").await?);
    // The leaf at versions 1 (two), 2 (one) and 3 (two); the top pins version 2.
    save(
        &d,
        Method::POST,
        flow("flw_leaf", "Leaf", &[Step::Agent(&two)]),
    )
    .await?;
    for agent in [&one, &two] {
        save(
            &d,
            Method::PUT,
            flow("flw_leaf", "Leaf", &[Step::Agent(agent)]),
        )
        .await?;
    }
    save(
        &d,
        Method::POST,
        flow("flw_top", "Top", &[Step::Runs("flw_leaf", Some(2))]),
    )
    .await?;
    let uri = "/api/flows/flw_top/export?bundle=true";
    let (status, bundle) = send(&d, Method::GET, uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{bundle}");
    assert_eq!(
        first_agent(&bundle["flows"][0]),
        &json!(one),
        "the pinned version is exported"
    );
    let (status, imported) = send(&d, Method::POST, "/api/flows/import", bundle).await?;
    assert_eq!(status, StatusCode::CREATED, "{imported}");
    // The imported top runs the imported leaf, pinned at the version the import wrote.
    let (top, leaf) = (
        imported["flows"][1]["flow_id"].as_str().ok_or("no top")?,
        imported["flows"][0]["flow_id"].as_str().ok_or("no leaf")?,
    );
    let read = |id: &str| -> TestResult<Value> {
        let file = std::fs::read_to_string(root.join(format!("data/flows/{id}.json")))?;
        Ok(serde_json::from_str(&file)?)
    };
    assert_eq!(first_agent(&read(leaf)?), &json!(one));
    let step = read(top)?["subflow_nodes"][0].clone();
    assert_eq!(
        (&step["flow_id"], &step["pinned_version"]),
        (&json!(leaf), &json!(1))
    );
    let uri = format!("/api/flows/{leaf}/versions/1");
    let (status, version) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{version}");
    assert_eq!(first_agent(&version["definition"]), &json!(one));

    // A bundle holds one version of each flow: a tree running the leaf at two is refused.
    let steps = [
        Step::Runs("flw_leaf", Some(2)),
        Step::Runs("flw_leaf", None),
    ];
    save(&d, Method::POST, flow("flw_mixed", "Mixed", &steps)).await?;
    let uri = "/api/flows/flw_mixed/export?bundle=true";
    let (status, refused) = send(&d, Method::GET, uri, Value::Null).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(refused.to_string().contains("at two versions"), "{refused}");
    d.shutdown().await;
    Ok(())
}

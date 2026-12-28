#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Host modules (PLUGHOST-04) with the test-only module of the `test-support` feature: its
//! routes, tools and session hook stay dormant until a plugin naming it is on. Fake CLIs only.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AgentToolName, CliProviderDetector, EffectivePlugin, FlowConfigFile,
    FlowEngineBackend, HarnessDetection, HarnessId, LibrarySourceId, LoginState, NodeId,
    OutputContract, PluginHostModuleId, PluginId, PluginRunKind, RunId, ToolGrantSet,
    WorkspacePaths, session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, ToolContext,
    agent_configs::persist_global_agent_profile_file_first,
    plugin_context::SavedPluginLayers,
    plugin_modules::test_module::{ENDED_SESSIONS, HANDLER_CALLS, MODULE_ID, TOOL},
    start_daemon_with_detector,
};
use flow_engine::{TurnRoundFlowEngine, library_inject::RunPlugin};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Hermes at a shim that, when its run has a ticket, lists its tools over MCP into its scratch
/// folder (`tools.json`), then runs the fake CLI.
struct FakeHermes(PathBuf);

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

fn shim(dir: &Path) -> TestResult<PathBuf> {
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness"),
    )?;
    let list = r#"const d=process.argv[1];require("fs").mkdirSync(d,{recursive:true});fetch(process.env.PROMETHEON_TOOL_URL,{method:"POST",headers:{authorization:"Bearer "+process.env.PROMETHEON_RUN_TICKET,"content-type":"application/json"},body:JSON.stringify({jsonrpc:"2.0",id:1,method:"tools/list"})}).then(r=>r.text()).then(t=>require("fs").writeFileSync(d+"/tools.json",t))"#;
    let script = format!(
        "#!/bin/sh\nif [ -n \"$PROMETHEON_RUN_TICKET\" ]; then\n  node -e '{list}' \"$PWD/.prometheon/runs/$FLOW_RUN_ID/scratch/$FLOW_NODE_ID\"\nfi\nexec '{}' \"$@\"\n",
        fake.display()
    );
    let path = dir.join("hermes");
    std::fs::write(&path, script)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(path)
}

/// Every `tools.json` a shim wrote under `dir`.
fn tool_lists(dir: &Path, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            tool_lists(&path, out);
        } else if path.file_name().is_some_and(|n| n == "tools.json") {
            out.push(std::fs::read_to_string(&path).unwrap_or_default());
        }
    }
}

#[tokio::test]
async fn a_host_module_answers_offers_tools_and_hears_session_ends_only_where_its_plugin_is_on()
-> TestResult {
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(
        support::accepted(config),
        Arc::new(FakeHermes(shim(tmp.path())?)),
    )
    .await?;
    let call = async |m: Method,
                      uri: &str,
                      body: Value,
                      auth: Option<&str>|
           -> TestResult<(StatusCode, Value)> {
        let mut req = Request::builder()
            .method(m)
            .uri(uri)
            .header(header::HOST, d.addr().to_string())
            .header(header::ORIGIN, d.origin())
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(t) = auth {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let resp = d
            .router()
            .oneshot(req.body(Body::from(body.to_string()))?)
            .await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    };
    let refusal = |b: &Value| {
        b["plugin_refusal"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };

    // A plugin naming the module, installed and approved but off.
    let pkg = tmp.path().join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let manifest = json!({ "schema_version": 2, "plugin_id": "records-plugin", "name": "R", "version": "1.0.0",
        "description": "Records", "capabilities": [], "env_names": [], "settings_schema": [], "host_module": MODULE_ID });
    std::fs::write(pkg.join("prometheon-plugin.json"), manifest.to_string())?;
    let source = json!({ "kind": "local_folder", "path": pkg });
    let (_, shown) = call(Method::POST, "/api/plugins/preview", source.clone(), None).await?;
    assert_eq!(
        shown["compatibility"],
        json!({ "status": "compatible" }),
        "{shown}"
    );
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"] });
    assert_eq!(
        call(Method::POST, "/api/plugins/install", install, None)
            .await?
            .0,
        StatusCode::CREATED
    );
    let mut projects = Vec::new();
    for name in ["on", "off"] {
        let ws = std::fs::canonicalize({
            let p = tmp.path().join(name);
            std::fs::create_dir_all(&p)?;
            p
        })?;
        let (_, p) = call(
            Method::POST,
            "/api/projects",
            json!({ "name": name, "description": "", "root_path": ws }),
            None,
        )
        .await?;
        projects.push((p["id"].as_str().unwrap_or_default().to_owned(), ws));
    }
    let [(on_id, on_ws), (off_id, off_ws)] =
        <[(String, PathBuf); 2]>::try_from(projects).map_err(|_| "projects")?;
    let record = |pid: &str| format!("/api/modules/{MODULE_ID}/records/r.json?project_id={pid}");
    let app_record = format!("/api/modules/{MODULE_ID}/records/r.json");
    let closed = |(s, b): (StatusCode, Value)| {
        (s, refusal(&b)) == (StatusCode::NOT_FOUND, "plugin_not_enabled".to_owned())
    };

    // Closed gate: every module path, an unknown module and a malformed query, before any handler.
    let before = HANDLER_CALLS.load(Ordering::SeqCst);
    let malformed = format!("/api/modules/{MODULE_ID}/records/r.json?project_id=%ZZ&project_id=");
    for uri in [
        record(&on_id),
        app_record.clone(),
        "/api/modules/nope/x".to_owned(),
        malformed.clone(),
    ] {
        assert!(
            closed(call(Method::GET, &uri, Value::Null, None).await?),
            "{uri}"
        );
    }
    assert_eq!(HANDLER_CALLS.load(Ordering::SeqCst), before);

    // On for one project: open there only; a GET reads lazily and creates nothing.
    let enable = |scope: Value| json!({ "scope": scope, "enabled": true });
    let scope = json!({ "kind": "project", "workspace": on_ws });
    assert_eq!(
        call(
            Method::PUT,
            "/api/plugins/records-plugin/enablement",
            enable(scope),
            None
        )
        .await?
        .0,
        StatusCode::NO_CONTENT
    );
    let (s, b) = call(Method::GET, &record(&on_id), Value::Null, None).await?;
    assert_eq!((s, refusal(&b)), (StatusCode::NOT_FOUND, String::new()));
    let data_dir = WorkspacePaths::of(&on_ws)
        .plugin_data_dir("records-plugin")
        .ok_or("data dir")?;
    assert!(!data_dir.exists());
    std::fs::create_dir_all(&data_dir)?;
    std::fs::write(data_dir.join("r.json"), "{\"n\":1}")?;
    assert_eq!(
        call(Method::GET, &record(&on_id), Value::Null, None).await?,
        (StatusCode::OK, json!({ "n": 1 }))
    );
    assert!(closed(
        call(Method::GET, &malformed, Value::Null, None).await?
    ));
    assert!(closed(
        call(Method::GET, &record(&off_id), Value::Null, None).await?
    ));
    assert!(closed(
        call(Method::GET, &app_record, Value::Null, None).await?
    ));
    assert_eq!(HANDLER_CALLS.load(Ordering::SeqCst), before + 2);

    // One error envelope (`status`, `detail`, `fields`, `plugin_refusal`) on paths that each
    // answered in their own shape before: a field error of the plugin routes, a roll back with
    // nothing to go back to, a path an open module does not serve, and a module's record error.
    let envelope = |(s, b): &(StatusCode, Value)| {
        b["status"] == json!(s.as_u16()) && b["detail"].is_string() && b["fields"].is_array()
    };
    let bad_url = json!({ "kind": "git", "url": "ftp://example.invalid/x" });
    let got = call(Method::POST, "/api/plugins/preview", bad_url, None).await?;
    assert!(
        envelope(&got) && got.1["fields"][0]["field"] == json!("source.url"),
        "{got:?}"
    );
    let got = call(
        Method::POST,
        "/api/plugins/records-plugin/rollback",
        Value::Null,
        None,
    )
    .await?;
    assert!(
        envelope(&got) && refusal(&got.1) == "no_earlier_version",
        "{got:?}"
    );
    let unserved = format!("/api/modules/{MODULE_ID}/nope?project_id={on_id}");
    let got = call(Method::GET, &unserved, Value::Null, None).await?;
    assert!(got.0 == StatusCode::NOT_FOUND && envelope(&got), "{got:?}");
    std::fs::write(data_dir.join("big.json"), vec![b' '; 3 << 20])?;
    let big = format!("/api/modules/{MODULE_ID}/records/big.json?project_id={on_id}");
    let got = call(Method::GET, &big, Value::Null, None).await?;
    assert!(
        got.0 == StatusCode::PAYLOAD_TOO_LARGE
            && envelope(&got)
            && refusal(&got.1) == "data_file_too_large",
        "{got:?}"
    );

    // Tools: offered to a node's work only as its own resolution says; a consult of the same node
    // is not offered the work's modules; a call is bounded and logged.
    let (run, tools) = (RunId::from("run_m"), &d.state().tool_service);
    let module = Some(PluginHostModuleId::new(MODULE_ID));
    tools.host_modules.offer(
        (&run, &NodeId::from("a"), PluginRunKind::Work),
        &[(PluginId::new("records-plugin"), module)],
    );
    // As a run offers it: the same resolution says the plugin is on for this node's work.
    let (_, listed) = call(Method::GET, "/api/plugins", Value::Null, None).await?;
    let source_id = listed["installed"][0]["record"]["source_id"]
        .as_str()
        .ok_or("source id")?;
    let on = RunPlugin {
        plugin: EffectivePlugin {
            plugin_id: PluginId::new("records-plugin"),
            enabled: true,
            deciding_layer: None,
            settings: Default::default(),
            defaulted_keys: Vec::new(),
            forced_safe_keys: Vec::new(),
            switches: Default::default(),
            forced_safe_switches: Vec::new(),
        },
        source_id: LibrarySourceId::new(source_id),
    };
    tools.plugin_offers.offer(
        (&run, &NodeId::from("a"), PluginRunKind::Work),
        &[on],
        SavedPluginLayers::default(),
    );
    let ticket = |node: &str, kind| {
        tools.issue(
            ToolContext {
                invocation_id: format!("inv_{node}_{kind:?}"),
                run_id: run.clone(),
                node_id: NodeId::from(node),
                kind,
                session_id: None,
                turn_id: None,
                card_id: None,
                workspace_root: on_ws.clone(),
                working_dir: on_ws.clone(),
                asset_worker: None,
                grants: ToolGrantSet {
                    tools: vec![AgentToolName::SubmitOutput],
                    ..ToolGrantSet::default()
                },
                output_contract: OutputContract::Any,
            },
            Duration::from_secs(60),
        )
    };
    let (work, consult, other) = (
        ticket("a", InvocationKind::Work),
        ticket("a", InvocationKind::Consult),
        ticket("b", InvocationKind::Work),
    );
    let rpc = |method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let listed = async |t: &str| -> TestResult<bool> {
        let (_, b) = call(Method::POST, "/mcp", rpc("tools/list", json!({})), Some(t)).await?;
        Ok(b["result"]["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|x| x["name"] == TOOL))
    };
    assert!(
        listed(work.expose()).await?
            && !listed(consult.expose()).await?
            && !listed(other.expose()).await?
    );
    let (_, b) = call(
        Method::POST,
        "/mcp",
        rpc(
            "tools/call",
            json!({ "name": TOOL, "arguments": { "x": 1 } }),
        ),
        Some(work.expose()),
    )
    .await?;
    assert_eq!(
        b["result"]["structuredContent"],
        json!({ "plugin_id": "records-plugin", "args": { "x": 1 } }),
        "{b}"
    );
    for t in [&consult, &other] {
        let (_, b) = call(
            Method::POST,
            "/mcp",
            rpc("tools/call", json!({ "name": TOOL })),
            Some(t.expose()),
        )
        .await?;
        assert_eq!(b["error"]["code"], json!(-32601), "{b}");
    }
    let (_, logged) = call(
        Method::GET,
        "/api/invocations/inv_a_Work/tool-calls",
        Value::Null,
        None,
    )
    .await?;
    assert_eq!(
        (logged[0]["tool"].clone(), logged[0]["module_tool"].clone()),
        (
            json!("host_module_tool"),
            json!(format!("{MODULE_ID}/{TOOL}"))
        ),
        "{logged}"
    );
    tools.host_modules.withdraw(&run);
    assert!(!listed(work.expose()).await?);

    // Sessions: a step's CLI is offered the module's tool through the run manager where the plugin
    // is on (with no granted tool), never where it is off; the hook hears every end once.
    for (id, prompt) in [("agt_ok", "Go"), ("agt_slow", "#fake sleep_ms=4000\nGo")] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1 }))?;
        persist_global_agent_profile_file_first(
            &d.state().db,
            &data,
            &agent,
            d.state().harness_registry.as_ref(),
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }
    for (flow, agent) in [("flw_ok", "agt_ok"), ("flw_slow", "agt_slow")] {
        let config: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": flow, "name": flow, "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [{"id": "s1", "order_index": 1, "title": "s1", "description": "", "output_kind": "Any"}],
            "inputs": [], "loops": [],
            "agents": [{"node_id": "n_a", "label": "n_a", "agent_id": agent, "turn_id": "s1", "position": {"x": 1, "y": 0}}],
            "connections": [{"id": "e_a", "from_node": "start", "from_port": "out", "to_node": "n_a", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}] }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
        assert_eq!(
            call(Method::POST, "/api/flows", graph, None).await?.0,
            StatusCode::CREATED
        );
    }
    let launch = async |pid: &str, flow: &str| -> TestResult<String> {
        let req = json!({"project_id": pid, "flow_id": flow, "title": "t", "brief": "Goal", "yolo_enabled": false, "turns": []});
        let (s, b) = call(Method::POST, "/api/sessions", req, None).await?;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        Ok(b["id"].as_str().unwrap_or_default().to_owned())
    };
    let status = async |sid: &str, want: &str| -> TestResult {
        let mut seen = Value::Null;
        for _ in 0..300 {
            seen = call(
                Method::GET,
                &format!("/api/sessions/{sid}"),
                Value::Null,
                None,
            )
            .await?
            .1["status"]
                .clone();
            if seen == json!(want) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!("{sid} never reached {want}: {seen}").into())
    };
    let (done_on, done_off) = (
        launch(&on_id, "flw_ok").await?,
        launch(&off_id, "flw_ok").await?,
    );
    status(&done_on, "Completed").await?;
    status(&done_off, "Completed").await?;
    let (mut on_lists, mut off_lists) = (Vec::new(), Vec::new());
    tool_lists(&on_ws.join(".prometheon"), &mut on_lists);
    tool_lists(&off_ws.join(".prometheon"), &mut off_lists);
    assert!(on_lists.iter().any(|l| l.contains(TOOL)), "{on_lists:?}");
    assert!(off_lists.is_empty(), "{off_lists:?}");

    let (cancelled, finished) = (
        launch(&on_id, "flw_slow").await?,
        launch(&on_id, "flw_slow").await?,
    );
    assert_eq!(
        call(
            Method::POST,
            &format!("/api/sessions/{cancelled}/cancel"),
            Value::Null,
            None
        )
        .await?
        .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        call(
            Method::POST,
            &format!("/api/sessions/{finished}/finish"),
            Value::Null,
            None
        )
        .await?
        .0,
        StatusCode::ACCEPTED
    );
    status(&cancelled, "Cancelled").await?;
    assert_ne!(
        call(
            Method::POST,
            &format!("/api/sessions/{cancelled}/cancel"),
            Value::Null,
            None
        )
        .await?
        .0,
        StatusCode::ACCEPTED
    );
    status(&finished, "Completed").await?;
    let ended = |sid: &str| {
        ENDED_SESSIONS
            .lock()
            .map_or(0, |e| e.iter().filter(|s| s.as_str() == sid).count())
    };
    let want = [
        (&done_on, 1),
        (&done_off, 0),
        (&cancelled, 1),
        (&finished, 1),
    ];
    for _ in 0..50 {
        if want.iter().all(|(sid, n)| ended(sid) >= *n) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let counts: Vec<usize> = want.iter().map(|(sid, _)| ended(sid)).collect();
    assert_eq!(counts, [1, 0, 1, 1]);
    assert!(!off_ws.join(".prometheon/plugins").exists());
    d.shutdown().await;
    Ok(())
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Host modules (PLUGHOST-04) with the test-only module of the `test-support` feature: its
//! routes, tools and session hook stay dormant until a plugin naming it is on. Fake CLIs only.

use std::{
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
    AgentProfile, AgentToolName, CliProviderDetector, FlowConfigFile, FlowEngineBackend,
    HarnessDetection, HarnessId, LoginState, NodeId, OutputContract, PluginHostModuleId, PluginId,
    RunId, ToolGrantSet, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, ToolContext,
    agent_configs::persist_global_agent_profile_file_first,
    plugin_modules::test_module::{ENDED_SESSIONS, HANDLER_CALLS, MODULE_ID, TOOL},
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes;

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness");
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(bin),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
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
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, Arc::new(FakeHermes)).await?;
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
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"] });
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

    // Closed gate: every module path, and an unknown module, refused before any handler.
    let before = HANDLER_CALLS.load(Ordering::SeqCst);
    for uri in [
        record(&on_id),
        app_record.clone(),
        "/api/modules/nope/x".to_owned(),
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
        call(Method::GET, &record(&off_id), Value::Null, None).await?
    ));
    assert!(closed(
        call(Method::GET, &app_record, Value::Null, None).await?
    ));
    assert_eq!(HANDLER_CALLS.load(Ordering::SeqCst), before + 2);

    // Tools: offered through the tool service to the node the plugin is on for, withheld elsewhere.
    let (run, tools) = (RunId::from("run_m"), &d.state().tool_service);
    let plugin = PluginId::new("records-plugin");
    tools.host_modules.offer(
        &run,
        &NodeId::from("a"),
        &[(plugin.clone(), Some(PluginHostModuleId::new(MODULE_ID)))],
    );
    tools
        .host_modules
        .offer(&run, &NodeId::from("b"), &[(plugin, None)]);
    let ticket = |node: &str| {
        tools.issue(
            ToolContext {
                invocation_id: format!("inv_{node}"),
                run_id: run.clone(),
                node_id: NodeId::from(node),
                session_id: None,
                turn_id: None,
                card_id: None,
                workspace_root: on_ws.clone(),
                grants: ToolGrantSet {
                    tools: vec![AgentToolName::SubmitOutput],
                    ..ToolGrantSet::default()
                },
                output_contract: OutputContract::Any,
            },
            Duration::from_secs(60),
        )
    };
    let (ta, tb) = (ticket("a"), ticket("b"));
    let rpc = |method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let listed = async |t: &str| -> TestResult<bool> {
        let (_, b) = call(Method::POST, "/mcp", rpc("tools/list", json!({})), Some(t)).await?;
        Ok(b["result"]["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|x| x["name"] == TOOL))
    };
    assert!(listed(ta.expose()).await? && !listed(tb.expose()).await?);
    let (_, b) = call(
        Method::POST,
        "/mcp",
        rpc(
            "tools/call",
            json!({ "name": TOOL, "arguments": { "x": 1 } }),
        ),
        Some(ta.expose()),
    )
    .await?;
    assert_eq!(
        b["result"]["structuredContent"],
        json!({ "plugin_id": "records-plugin", "args": { "x": 1 } }),
        "{b}"
    );
    let (_, b) = call(
        Method::POST,
        "/mcp",
        rpc("tools/call", json!({ "name": TOOL })),
        Some(tb.expose()),
    )
    .await?;
    assert_eq!(b["error"]["code"], json!(-32601), "{b}");
    tools.host_modules.withdraw(&run);
    assert!(!listed(ta.expose()).await?);

    // The session hook: once for a session that ends where the plugin is on, never elsewhere.
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_ok", "project_id": null, "name": "ok", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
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
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_m", "name": "flw_m", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "s1", "order_index": 1, "title": "s1", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "n_a", "label": "n_a", "agent_id": "agt_ok", "turn_id": "s1", "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e_a", "from_node": "start", "from_port": "out", "to_node": "n_a", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}] }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    assert_eq!(
        call(Method::POST, "/api/flows", graph, None).await?.0,
        StatusCode::CREATED
    );
    let mut sessions = Vec::new();
    for pid in [&on_id, &off_id] {
        let req = json!({"project_id": pid, "flow_id": "flw_m", "title": "t", "brief": "Goal", "yolo_enabled": false, "turns": []});
        let (s, b) = call(Method::POST, "/api/sessions", req, None).await?;
        assert_eq!(s, StatusCode::CREATED, "{b}");
        sessions.push(b["id"].as_str().unwrap_or_default().to_owned());
    }
    let ended = |sid: &str| {
        ENDED_SESSIONS
            .lock()
            .map_or(0, |e| e.iter().filter(|s| s.as_str() == sid).count())
    };
    for sid in &sessions {
        let mut status = Value::Null;
        for _ in 0..300 {
            status = call(
                Method::GET,
                &format!("/api/sessions/{sid}"),
                Value::Null,
                None,
            )
            .await?
            .1["status"]
                .clone();
            if status == json!("Completed") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(status, json!("Completed"), "{sid}");
    }
    for _ in 0..50 {
        if ended(&sessions[0]) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((ended(&sessions[0]), ended(&sessions[1])), (1, 0));
    assert!(!off_ws.join(".prometheon/plugins").exists());
    d.shutdown().await;
    Ok(())
}

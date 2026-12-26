#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{collections::BTreeSet, num::NonZeroU32, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentCategory, AgentConfigFile, AgentId, BuilderDraft, CliProviderDetector, FlowConfigFile,
    FlowId, HarnessDetection, HarnessId, InvocationBudgets, LibraryItemId, LocalMcpServerConfig,
    LoginState, OutputContract, ToolPermissions, ValidateFlowResponse,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, builder_db::CreateBuilderChatParams,
    library_db::LibraryConfigStore, start_daemon_with_detector,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeInstalledDetector;

#[async_trait]
impl CliProviderDetector for FakeInstalledDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("2.1.332".to_owned()),
            resolved_path: None,
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn start_test_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(FakeInstalledDetector),
    )
    .await
    .map_err(Into::into)
}

async fn send_mcp_request(
    daemon: &RunningDaemon,
    auth_header: Option<(&str, &str)>,
    extra_header: Option<(&str, &str)>,
    include_origin: bool,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/api/builder/mcp")
        .header(header::HOST, daemon.addr().to_string())
        .header(header::CONTENT_TYPE, "application/json");
    if include_origin {
        builder = builder.header(header::ORIGIN, daemon.origin());
    }
    if let Some((k, v)) = auth_header {
        builder = builder.header(k, v);
    }
    if let Some((k, v)) = extra_header {
        builder = builder.header(k, v);
    }
    let req = builder.body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await?;
    let val: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)?
    };
    Ok((status, val))
}

async fn mcp_tool_call(
    daemon: &RunningDaemon,
    token: &str,
    id: u64,
    tool_name: &str,
    arguments: Value,
) -> TestResult<Value> {
    let (status, body) = send_mcp_request(
        daemon,
        Some(("authorization", &format!("Bearer {token}"))),
        None,
        false,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments
            }
        }),
    )
    .await?;
    assert_eq!(
        status,
        StatusCode::OK,
        "unexpected status for {tool_name}: {body}"
    );
    Ok(body)
}

fn sample_draft_agent(id: &str, name: &str) -> AgentConfigFile {
    AgentConfigFile {
        knowledge_enabled: None,
        definition_version: None,
        extra: Default::default(),
        plugins: None,
        coordinator_commands: None,
        schema_version: 1,
        agent_id: AgentId::new(id),
        name: name.to_owned(),
        role: "Draft planner".to_owned(),
        category: AgentCategory::Dev,
        backing_kind: None,
        harness_class: "ClaudeCodeHarness".to_owned(),
        provider: HarnessId::new("ClaudeCode"),
        model: "claude-opus-4-6".to_owned(),
        effort: None,
        system_prompt: "Plan cleanly.".to_owned(),
        main_prompt: "Produce a step-by-step plan.".to_owned(),
        output_contract: OutputContract::Any,
        tools: ToolPermissions {
            read: true,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        },
        fallback_models: Vec::new(),
        fallback_when_judging: false,
        fallbacks: None,
        capabilities: Vec::new(),
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(299),
            max_turns: NonZeroU32::new(6),
            max_consults: None,
        },
        icon_glyph: None,
        icon_color: None,
        context_mode: None,
        env_names: Some(vec!["SAFE_ENV_NAME".to_owned()]),
        sort_index: None,
        brain_write: None,
        runtime_kind: None,
        source_path: None,
        approved_hash: None,
        recognized_framework: None,
        custom_program_enabled: None,
        library_item_id: None,
        entry_rel_path: None,
        declared_env_names: None,
        declared_timeout_secs: None,
        model_hint: None,
        declaration_hash: None,
        declared_inputs: None,
        declared_outputs: None,
        loop_guard: None,
        asset_worker: None,
    }
}

fn sample_draft_flow_config(flow_id: &str, agent_id: &str) -> TestResult<FlowConfigFile> {
    let raw = json!({
        "schema_version": 1,
        "flow_id": flow_id,
        "name": "Builder Draft Flow",
        "description": "Drafted via MCP",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 20.0, "y": 200.0 } },
        "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 768.0, "y": 200.0 } },
        "rounds": [],
        "turns": [{
            "id": "turn_1_work",
            "order_index": 1,
            "title": "1 Plan",
            "description": "Draft step",
            "output_name": "plan",
            "output_kind": "Any"
        }],
        "inputs": [{
            "node_id": "input-brief",
            "label": "Brief",
            "media_kind": "Text",
            "value": { "Text": "Draft task brief" },
            "turn_id": null,
            "position": { "x": 164.0, "y": 200.0 }
        }],
        "agents": [{
            "node_id": "worker",
            "label": "Draft Planner",
            "agent_id": agent_id,
            "output_kind": "Any",
            "turn_id": "turn_1_work",
            "output_globs": [],
            "position": { "x": 472.0, "y": 172.0 }
        }],
        "loops": [],
        "connections": [
            {
                "id": "edge-start-worker",
                "from_node": "node-start",
                "from_port": "out",
                "to_node": "worker",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "edge-brief-worker",
                "from_node": "input-brief",
                "from_port": "out",
                "to_node": "worker",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            }
        ]
    });
    Ok(serde_json::from_value(raw)?)
}

#[tokio::test]
async fn builder_mcp_auth_revocation_expiry_and_scope_isolation() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws_dir = TempDir::new()?;
    let daemon = start_test_daemon(data_dir.path()).await?;

    let ws_store = daemon.state().workspaces.open(ws_dir.path()).await?;
    let (chat, draft) = ws_store
        .db()
        .create_chat(CreateBuilderChatParams {
            title: "Auth test".to_owned(),
            ..Default::default()
        })
        .await?;

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {}
    });

    // Missing ticket -> 401
    let (st, _) = send_mcp_request(&daemon, None, None, false, init_req.clone()).await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Unknown bearer -> 401
    let (st, _) = send_mcp_request(
        &daemon,
        Some(("authorization", "Bearer bmc_unknown")),
        None,
        false,
        init_req.clone(),
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Unknown x-builder-token -> 401
    let (st, _) = send_mcp_request(
        &daemon,
        Some(("x-builder-token", "bmc_unknown")),
        None,
        false,
        init_req.clone(),
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Issue active ticket
    let ticket = daemon
        .state()
        .builder_tokens
        .issue_ticket(
            ws_dir.path().to_path_buf(),
            chat.id.clone(),
            draft.id.clone(),
            None,
            None,
        )
        .await;

    // Mismatched Authorization + x-builder-token -> 401
    let (st, _) = send_mcp_request(
        &daemon,
        Some(("authorization", &format!("Bearer {ticket}"))),
        Some(("x-builder-token", "bmc_mismatch")),
        false,
        init_req.clone(),
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Active ticket via Bearer without Origin -> 200
    let (st, body) = send_mcp_request(
        &daemon,
        Some(("authorization", &format!("Bearer {ticket}"))),
        None,
        false,
        init_req.clone(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        body["result"]["serverInfo"]["name"],
        "prometheon-builder-mcp"
    );

    // Active ticket via x-builder-token -> 200
    let (st, _) = send_mcp_request(
        &daemon,
        Some(("x-builder-token", &ticket)),
        None,
        false,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // Builder ticket grants ZERO access to non-/api/builder/mcp endpoints
    for (method, uri) in [
        (Method::GET, "/api/flows"),
        (Method::GET, "/api/agents"),
        (Method::POST, "/api/flows"),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, daemon.addr().to_string())
            .header(header::ORIGIN, daemon.origin())
            .header("x-builder-token", &ticket)
            .body(Body::empty())?;
        let resp = daemon.router().oneshot(req).await?;
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "expected 403 on {uri}"
        );

        let req_bearer = Request::builder()
            .method(Method::GET)
            .uri("/api/flows")
            .header(header::HOST, daemon.addr().to_string())
            .header(header::AUTHORIZATION, format!("Bearer {ticket}"))
            .body(Body::empty())?;
        let resp_bearer = daemon.router().oneshot(req_bearer).await?;
        assert_eq!(resp_bearer.status(), StatusCode::FORBIDDEN);
    }

    // Revoke ticket -> 401
    assert!(daemon.state().builder_tokens.revoke_ticket(&ticket).await);
    let (st, _) = send_mcp_request(
        &daemon,
        Some(("authorization", &format!("Bearer {ticket}"))),
        None,
        false,
        init_req.clone(),
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Expired ticket -> 401
    let expired = daemon
        .state()
        .builder_tokens
        .issue_ticket(
            ws_dir.path().to_path_buf(),
            chat.id,
            draft.id,
            None,
            Some(Duration::ZERO),
        )
        .await;
    let (st, _) = send_mcp_request(
        &daemon,
        Some(("x-builder-token", &expired)),
        None,
        false,
        init_req,
    )
    .await?;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Zero builder tables in state.db
    let builder_tables: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name LIKE 'builder%'",
    )
    .fetch_one(daemon.state().db.pool())
    .await?;
    assert_eq!(builder_tables, 0);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn builder_mcp_tools_list_exposes_only_eleven_allowed_tools() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws_dir = TempDir::new()?;
    let daemon = start_test_daemon(data_dir.path()).await?;

    let ws_store = daemon.state().workspaces.open(ws_dir.path()).await?;
    let (chat, draft) = ws_store
        .db()
        .create_chat(CreateBuilderChatParams {
            title: "Tools list".to_owned(),
            ..Default::default()
        })
        .await?;
    let ticket = daemon
        .state()
        .builder_tokens
        .issue_ticket(ws_dir.path().to_path_buf(), chat.id, draft.id, None, None)
        .await;

    let (st, body) = send_mcp_request(
        &daemon,
        Some(("authorization", &format!("Bearer {ticket}"))),
        None,
        false,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    let tools = body["result"]["tools"]
        .as_array()
        .ok_or("tools array missing")?;
    let names: BTreeSet<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    let expected: BTreeSet<&str> = [
        "list_agents",
        "get_agent",
        "list_flows",
        "get_flow",
        "list_templates",
        "list_models",
        "list_library",
        "read_draft",
        "draft_agent",
        "draft_flow",
        "validate_draft",
    ]
    .into_iter()
    .collect();
    assert_eq!(names, expected);
    assert_eq!(tools.len(), 11);

    // Unknown tool returns JSON-RPC error -32601
    let bad = mcp_tool_call(&daemon, &ticket, 2, "save_draft", json!({})).await?;
    assert_eq!(bad["error"]["code"], -32601);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn builder_mcp_read_draft_and_validate_roundtrip_without_mutating_live_state() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws_dir = TempDir::new()?;
    let daemon = start_test_daemon(data_dir.path()).await?;

    // Seed a local MCP server to verify list_library returns env_names only
    LibraryConfigStore::new(data_dir.path()).upsert_local_mcp(LocalMcpServerConfig {
        id: LibraryItemId::new("mcp_docs"),
        name: "Docs MCP".to_owned(),
        command: "npx".to_owned(),
        args: vec!["docs-mcp".to_owned()],
        env_names: vec!["DOCS_TOKEN".to_owned()],
        enabled: true,
        one_at_a_time: Some(false),
    })?;

    let ws_store = daemon.state().workspaces.open(ws_dir.path()).await?;
    let (chat, draft) = ws_store
        .db()
        .create_chat(CreateBuilderChatParams {
            title: "Roundtrip".to_owned(),
            ..Default::default()
        })
        .await?;
    let ticket = daemon
        .state()
        .builder_tokens
        .issue_ticket(
            ws_dir.path().to_path_buf(),
            chat.id,
            draft.id.clone(),
            None,
            None,
        )
        .await;

    let initial_agents = daemon.state().db.list_agents().await?;
    let initial_flows = daemon.state().db.list_flows().await?;
    assert!(!initial_agents.is_empty());

    // Read tools
    let agents_res = mcp_tool_call(&daemon, &ticket, 1, "list_agents", json!({})).await?;
    assert_eq!(agents_res["result"]["isError"], false);
    assert!(
        !agents_res["result"]["structuredContent"]["agents"]
            .as_array()
            .ok_or("agents array")?
            .is_empty()
    );

    let one_agent = mcp_tool_call(
        &daemon,
        &ticket,
        2,
        "get_agent",
        json!({ "agent_id": initial_agents[0].id.as_str() }),
    )
    .await?;
    assert_eq!(one_agent["result"]["isError"], false);
    assert_eq!(
        one_agent["result"]["structuredContent"]["agent"]["id"],
        initial_agents[0].id.as_str()
    );

    let flows_res = mcp_tool_call(&daemon, &ticket, 3, "list_flows", json!({})).await?;
    assert_eq!(flows_res["result"]["isError"], false);

    let tpls_res = mcp_tool_call(&daemon, &ticket, 4, "list_templates", json!({})).await?;
    assert_eq!(tpls_res["result"]["isError"], false);
    assert!(
        !tpls_res["result"]["structuredContent"]["templates"]
            .as_array()
            .ok_or("templates array")?
            .is_empty()
    );

    let models_res = mcp_tool_call(&daemon, &ticket, 5, "list_models", json!({})).await?;
    assert_eq!(models_res["result"]["isError"], false);
    assert!(
        !models_res["result"]["structuredContent"]["harnesses"]
            .as_array()
            .ok_or("harnesses array")?
            .is_empty()
    );

    let lib_res = mcp_tool_call(&daemon, &ticket, 6, "list_library", json!({})).await?;
    assert_eq!(lib_res["result"]["isError"], false);
    let items = lib_res["result"]["structuredContent"]["items"]
        .as_array()
        .ok_or("items array")?;
    assert!(items.iter().any(|i| i["id"] == "mcp_docs"));

    // Initial read_draft
    let read0 = mcp_tool_call(&daemon, &ticket, 7, "read_draft", json!({})).await?;
    let d0: BuilderDraft =
        serde_json::from_value(read0["result"]["structuredContent"]["draft"].clone())?;
    assert!(d0.current.agents.is_empty());
    assert!(d0.current.flows.is_empty());
    assert!(d0.steps.is_empty());

    // Secret rejection on draft_agent (HC2)
    let mut secret_agent = sample_draft_agent("agt_secret", "Secret Agent");
    secret_agent.system_prompt = "Use sk-ant-api03-secretvalue1234567890abcdef".to_owned();
    let bad_draft = mcp_tool_call(
        &daemon,
        &ticket,
        8,
        "draft_agent",
        json!({ "config": secret_agent }),
    )
    .await?;
    assert_eq!(bad_draft["result"]["isError"], true);

    // Valid draft_agent
    let draft_agent_cfg = sample_draft_agent("agt_draft_planner", "Draft Planner");
    let da_res = mcp_tool_call(
        &daemon,
        &ticket,
        9,
        "draft_agent",
        json!({
            "config": draft_agent_cfg,
            "rationale": "Dedicated planner for the drafted flow",
            "label": "Add Draft Planner"
        }),
    )
    .await?;
    assert_eq!(da_res["result"]["isError"], false);
    let da_val: ValidateFlowResponse =
        serde_json::from_value(da_res["result"]["structuredContent"]["validation"].clone())?;
    assert!(
        da_val.valid,
        "expected valid agent draft: {:?}",
        da_val.errors
    );

    // Valid draft_flow referencing the drafted agent
    let draft_flow_cfg = sample_draft_flow_config("flw_draft_plan", "agt_draft_planner")?;
    let df_res = mcp_tool_call(
        &daemon,
        &ticket,
        10,
        "draft_flow",
        json!({
            "config": draft_flow_cfg,
            "rationale": "Single-step flow wired to Draft Planner",
            "label": "Add Draft Flow"
        }),
    )
    .await?;
    assert_eq!(df_res["result"]["isError"], false);
    let df_val: ValidateFlowResponse =
        serde_json::from_value(df_res["result"]["structuredContent"]["validation"].clone())?;
    assert!(
        df_val.valid,
        "expected valid flow draft: {:?}",
        df_val.errors
    );

    // validate_draft
    let val_res = mcp_tool_call(&daemon, &ticket, 11, "validate_draft", json!({})).await?;
    assert_eq!(val_res["result"]["isError"], false);
    let val_only: ValidateFlowResponse =
        serde_json::from_value(val_res["result"]["structuredContent"]["validation"].clone())?;
    assert!(val_only.valid);
    assert!(val_only.errors.is_empty());

    // read_draft and WorkspaceDb show 2 persisted steps, 1 draft agent, 1 draft flow
    let read1 = mcp_tool_call(&daemon, &ticket, 12, "read_draft", json!({})).await?;
    let d1: BuilderDraft =
        serde_json::from_value(read1["result"]["structuredContent"]["draft"].clone())?;
    assert_eq!(d1.current.agents.len(), 1);
    assert_eq!(d1.current.flows.len(), 1);
    assert_eq!(d1.steps.len(), 2);

    let persisted = ws_store
        .db()
        .get_draft(&draft.id)
        .await?
        .ok_or("persisted draft missing")?;
    assert_eq!(persisted.steps.len(), 2);
    assert_eq!(
        persisted.current.agents[0].agent_id.as_str(),
        "agt_draft_planner"
    );
    assert_eq!(
        persisted.current.flows[0].flow_id.as_str(),
        "flw_draft_plan"
    );

    // Zero mutation of live persisted flows or agents in state.db or data_dir
    assert_eq!(daemon.state().db.list_agents().await?, initial_agents);
    assert_eq!(daemon.state().db.list_flows().await?, initial_flows);
    assert!(
        daemon
            .state()
            .db
            .get_agent(&AgentId::new("agt_draft_planner"))
            .await?
            .is_none()
    );
    assert!(
        daemon
            .state()
            .db
            .get_flow(&FlowId::new("flw_draft_plan"))
            .await?
            .is_none()
    );
    assert!(
        !data_dir
            .path()
            .join("agents/agt_draft_planner.json")
            .exists()
    );
    assert!(!data_dir.path().join("flows/flw_draft_plan.json").exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn builder_mcp_enforces_max_tool_rounds_cap() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws_dir = TempDir::new()?;
    let daemon = start_test_daemon(data_dir.path()).await?;

    let ws_store = daemon.state().workspaces.open(ws_dir.path()).await?;
    let (chat, draft) = ws_store
        .db()
        .create_chat(CreateBuilderChatParams {
            title: "Round limit".to_owned(),
            ..Default::default()
        })
        .await?;
    let ticket = daemon
        .state()
        .builder_tokens
        .issue_ticket(
            ws_dir.path().to_path_buf(),
            chat.id,
            draft.id,
            Some(3),
            None,
        )
        .await;

    for idx in 1..=3_u64 {
        let res = mcp_tool_call(&daemon, &ticket, idx, "list_models", json!({})).await?;
        assert!(res["error"].is_null(), "call {idx} should succeed");
    }

    let capped = mcp_tool_call(&daemon, &ticket, 4, "list_models", json!({})).await?;
    assert_eq!(capped["error"]["code"], -32000);
    assert!(
        capped["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("3/3")
    );

    daemon.shutdown().await;
    Ok(())
}

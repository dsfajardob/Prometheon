#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Host Brain grants resolution and `PROMETHEON_PLUGIN_GRANTS_JSON` propagation (STATE-03).

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentToolName, EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode, ImportFlowResponse,
    NodeId, NodeKind, NodePosition, OutputContract, PluginId, PluginRunBatchId, PluginRunRef,
    PortId, RunId, ToolGrantSet, default_ports_for_kind, ports, session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, ToolContext, run_manager::RunLaunch, start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn call(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Option<Value>,
    auth: Option<&str>,
) -> TestResult<(StatusCode, Value)> {
    let mut req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(t) = auth {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn write_echo_plugin(dir: &Path, id: &str, uses_grants: Option<&[&str]>) -> TestResult {
    let src =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/echo-plugin");
    std::fs::create_dir_all(dir)?;
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
        src.join("prometheon-plugin.json"),
    )?)?;
    m["plugin_id"] = json!(id);
    if let Some(grants) = uses_grants {
        m["permissions"] = json!({ "uses_grants": grants });
    }
    std::fs::write(dir.join("prometheon-plugin.json"), m.to_string())?;
    std::fs::copy(src.join("server.mjs"), dir.join("server.mjs"))?;
    Ok(())
}

async fn install_plugin(d: &RunningDaemon, dir: &Path) -> TestResult {
    let source = json!({ "kind": "local_folder", "path": dir });
    let (_, shown) = call(
        d,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
        None,
    )
    .await?;
    let req = json!({
        "source": source,
        "approved_review_hash": shown["review_hash"],
        "expected_pin": shown["pin"], "confirmed_notice_hash": shown["notice"]["notice_hash"],
    });
    let (st, body) = call(d, Method::POST, "/api/plugins/install", Some(req), None).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    Ok(())
}

fn env_answer(v: &Value) -> Option<Value> {
    match v {
        Value::Object(o) if o.contains_key("prometheon") => Some(v.clone()),
        Value::Object(o) => o.values().find_map(env_answer),
        Value::Array(a) => a.iter().find_map(env_answer),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .ok()
            .and_then(|p| env_answer(&p)),
        Value::Null | Value::Bool(_) | Value::Number(_) => None,
    }
}

#[tokio::test]
async fn get_plugins_reports_uses_grants_for_installed_and_bundled_plugins() -> TestResult {
    let tmp = TempDir::new()?;
    let d = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let (with_dir, plain_dir) = (tmp.path().join("with"), tmp.path().join("plain"));
    write_echo_plugin(
        &with_dir,
        "echo-grants",
        Some(&["knowledge_enabled", "brain_write"]),
    )?;
    write_echo_plugin(&plain_dir, "echo-plain", None)?;
    install_plugin(&d, &with_dir).await?;
    install_plugin(&d, &plain_dir).await?;

    let (st, listed) = call(&d, Method::GET, "/api/plugins", None, None).await?;
    assert_eq!(st, StatusCode::OK, "{listed}");
    let find = |arr: &str, id: &str| {
        listed[arr]
            .as_array()
            .into_iter()
            .flatten()
            .find(|e| e["manifest"]["plugin_id"] == json!(id))
            .cloned()
    };
    let with_entry = find("installed", "echo-grants").ok_or("missing echo-grants")?;
    assert_eq!(
        with_entry["trust_review"]["uses_grants"],
        json!(["brain_write", "knowledge_enabled"])
    );
    assert_eq!(
        with_entry["manifest"]["permissions"]["uses_grants"],
        json!(["knowledge_enabled", "brain_write"]),
    );
    let plain_entry = find("installed", "echo-plain").ok_or("missing echo-plain")?;
    assert_eq!(plain_entry["trust_review"]["uses_grants"], json!([]));
    if let Some(knowledge) = find("available", "knowledge") {
        assert_eq!(
            knowledge["trust_review"]["uses_grants"],
            json!(["brain_write", "knowledge_enabled"])
        );
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn grants_json_reflects_work_consult_trial_lab_unapproved_import_and_uses_grants_filter()
-> TestResult {
    let tmp = TempDir::new()?;
    let (bin, rec_base) = (tmp.path().join("bin"), tmp.path().join("rec"));
    std::fs::create_dir_all(&bin)?;
    let fake = std::fs::canonicalize(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    std::fs::write(
        bin.join("claude"),
        format!(
            "#!/usr/bin/env sh\nif [ -z \"$FLOW_NODE_ID\" ]; then exec node '{f}' --provider claude \"$@\"; fi\n\
             r='{rec}.'\"$FLOW_NODE_ID\"; prev=''; for a in \"$@\"; do \
             if [ \"$prev\" = --mcp-config ]; then cp \"$a\" \"$r.mcp\"; fi; prev=\"$a\"; done\n\
             env > \"$r.env\"; cat > \"$r.in\"\n\
             if [ -e \"$r.hold\" ]; then : > \"$r.started\"; while [ ! -e \"$r.go\" ]; do sleep 0.03; done; fi\n\
             exec node '{f}' --provider claude \"$@\" < \"$r.in\"\n",
            f = fake.display(),
            rec = rec_base.display(),
        ),
    )?;
    std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755))?;
    let det = HostCliProviderDetector::with_options(Some(vec![bin]), Duration::from_secs(2));
    let d = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: tmp.path().join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(det),
    )
    .await?;

    let (grants_dir, plain_dir) = (
        tmp.path().join("echo-grants"),
        tmp.path().join("echo-plain"),
    );
    write_echo_plugin(
        &grants_dir,
        "echo-grants",
        Some(&["brain_write", "knowledge_enabled"]),
    )?;
    write_echo_plugin(&plain_dir, "echo-plain", None)?;
    install_plugin(&d, &grants_dir).await?;
    install_plugin(&d, &plain_dir).await?;

    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws)?;
    let ws = std::fs::canonicalize(ws)?;
    let (st, proj) = call(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "P", "description": "", "root_path": ws })),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{proj}");
    let project_id = proj["id"].as_str().ok_or("project id")?.to_owned();

    let (st, agt) = call(
        &d,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "GrantWriter",
            "role": "Writer",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6",
                "system_prompt": "Write.",
                "main_prompt": "{{brief}}",
                "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] }
            },
            "output_contract": { "kind": "any" },
            "budgets": { "timeout_secs": 30 },
            "ui_meta": { "category": "Writer", "archived": false, "brain_write": true, "stop_on_repeat": false, "fallback_models": [], "fallback_when_judging": false, "quota_windows": [] }
        })),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{agt}");
    let agent_id = agt["id"].as_str().ok_or("agent id")?.to_owned();

    // Project override: knowledge_enabled = false, brain_write = true.
    let (st, ov_body) = call(
        &d,
        Method::PUT,
        &format!("/api/projects/{project_id}/agent-overrides"),
        Some(json!({
            "updates": [{ "agent_id": agent_id, "override_patch": { "knowledge_enabled": false, "brain_write": true }, "replace": false }]
        })),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{ov_body}");

    let set_plugin = async |id: &str, enabled: bool| -> TestResult {
        let body = json!({ "scope": { "kind": "project", "workspace": ws }, "enabled": enabled });
        let (s, b) = call(
            &d,
            Method::PUT,
            &format!("/api/plugins/{id}/enablement"),
            Some(body),
            None,
        )
        .await?;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
        Ok(())
    };
    set_plugin("echo-grants", true).await?;

    let wait_run = async |run_id: &RunId| -> TestResult {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (_, b) = call(&d, Method::GET, &format!("/api/runs/{run_id}"), None, None).await?;
            let st = b["summary"]["status"].as_str().unwrap_or_default();
            if matches!(st, "Queued" | "Running") && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(40)).await;
                continue;
            }
            assert_eq!(st, "Succeeded", "{b}");
            return Ok(());
        }
    };
    let read_wired_grants =
        |node: &str, plugin_id: &str| -> TestResult<(Option<Value>, Option<String>)> {
            let mcp_path = PathBuf::from(format!("{}.{node}.mcp", rec_base.display()));
            let env_path = PathBuf::from(format!("{}.{node}.env", rec_base.display()));
            let env_raw = std::fs::read_to_string(&env_path)
                .map_err(|e| format!("missing env file for {node} ({plugin_id}): {e}"))?;
            let mcp: Option<Value> = std::fs::read_to_string(&mcp_path)
                .ok()
                .map(|s| serde_json::from_str(&s))
                .transpose()?;
            let _ = (
                std::fs::remove_file(&mcp_path),
                std::fs::remove_file(&env_path),
            );
            let cli_map: std::collections::BTreeMap<&str, &str> =
                env_raw.lines().filter_map(|l| l.split_once('=')).collect();
            let grants = mcp
                .as_ref()
                .and_then(|m| m["mcpServers"][plugin_id]["env"].as_object())
                .filter(|names| names.contains_key("PROMETHEON_PLUGIN_GRANTS_JSON"))
                .and_then(|_| cli_map.get("PROMETHEON_PLUGIN_GRANTS_JSON").copied())
                .map(serde_json::from_str::<Value>)
                .transpose()?;
            let kind = cli_map
                .get("PROMETHEON_INVOCATION_KIND")
                .map(|s| (*s).to_owned());
            Ok((grants, kind))
        };
    let call_echo_env = async |run_id: &RunId,
                               node: &str,
                               kind: InvocationKind,
                               plugin_id: &str|
           -> TestResult<Value> {
        let ticket = d.state().tool_service.issue(
            ToolContext {
                invocation_id: format!("inv_{run_id}_{node}_{kind:?}"),
                run_id: run_id.clone(),
                node_id: NodeId::from(node),
                kind,
                session_id: None,
                turn_id: None,
                card_id: None,
                workspace_root: ws.clone(),
                working_dir: ws.clone(),
                asset_worker: None,
                grants: ToolGrantSet::default(),
                output_contract: OutputContract::Any,
            },
            Duration::from_secs(60),
        );
        let rpc = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": AgentToolName::PluginTool, "arguments": { "plugin_id": plugin_id, "tool": "env", "arguments": {} } }
        });
        let (_, b) = call(&d, Method::POST, "/mcp", Some(rpc), Some(ticket.expose())).await?;
        Ok(env_answer(&b).ok_or_else(|| format!("missing env answer: {b}"))?["prometheon"].clone())
    };
    let mk_single_flow = |fid: &str, nid: &str, aid: &str| {
        let node = |id: &str, kind: NodeKind| {
            let (inputs, outputs) = default_ports_for_kind(&kind);
            FlowNode {
                id: NodeId::from(id),
                label: id.into(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }
        };
        FlowGraph {
            id: FlowId::from(fid),
            name: fid.into(),
            description: String::new(),
            nodes: vec![
                node("start", NodeKind::Start {}),
                node(
                    nid,
                    NodeKind::Agent {
                        agent_id: Some(AgentId::new(aid)),
                        overrides: None,
                        output_globs: vec![],
                        required_output: None,
                    },
                ),
                node("end", NodeKind::End {}),
            ],
            edges: vec![FlowEdge {
                id: "e1".into(),
                source_node: NodeId::from("start"),
                source_port: PortId::from(ports::START_OUT),
                target_node: NodeId::from(nid),
                target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            }],
            ui_meta: None,
        }
    };

    // 1 & 2. Work vs Consult on the same node: Work has brain_write=true, Consult forces brain_write=false.
    let (hold, started, go) = (
        PathBuf::from(format!("{}.work_node.hold", rec_base.display())),
        PathBuf::from(format!("{}.work_node.started", rec_base.display())),
        PathBuf::from(format!("{}.work_node.go", rec_base.display())),
    );
    std::fs::write(&hold, "")?;
    let work_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: mk_single_flow("flw_work", "work_node", &agent_id),
            workspace_root: Some(ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !started.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(started.exists(), "work_node did not start");

    let work_helper =
        call_echo_env(&work_run, "work_node", InvocationKind::Work, "echo-grants").await?;
    let consult_helper = call_echo_env(
        &work_run,
        "work_node",
        InvocationKind::Consult,
        "echo-grants",
    )
    .await?;
    std::fs::write(&go, "")?;
    wait_run(&work_run).await?;
    let _ = (
        std::fs::remove_file(&hold),
        std::fs::remove_file(&started),
        std::fs::remove_file(&go),
    );

    let (wired_work, wired_work_kind) = read_wired_grants("work_node", "echo-grants")?;
    assert_eq!(wired_work_kind.as_deref(), Some("work"));
    assert_eq!(
        wired_work,
        Some(json!({ "brain_write": true, "knowledge_enabled": false }))
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            work_helper["PROMETHEON_PLUGIN_GRANTS_JSON"]
                .as_str()
                .unwrap_or("{}")
        )?,
        json!({ "brain_write": true, "knowledge_enabled": false }),
    );
    assert_eq!(
        consult_helper["PROMETHEON_INVOCATION_KIND"],
        json!("consult")
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            consult_helper["PROMETHEON_PLUGIN_GRANTS_JSON"]
                .as_str()
                .unwrap_or("{}")
        )?,
        json!({ "brain_write": false, "knowledge_enabled": false }),
    );

    // 3. Trial (`POST /api/agents/{id}/test`) and Prompt Lab (`RunLaunch::Trial` with `lab`): brain_write=false.
    let set_app_plugin = async |id: &str, enabled: bool| -> TestResult {
        let body = json!({ "scope": { "kind": "app" }, "enabled": enabled });
        let (s, b) = call(
            &d,
            Method::PUT,
            &format!("/api/plugins/{id}/enablement"),
            Some(body),
            None,
        )
        .await?;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
        Ok(())
    };
    set_app_plugin("echo-grants", true).await?;
    let (st, trial_resp) = call(
        &d,
        Method::POST,
        &format!("/api/agents/{agent_id}/test"),
        Some(json!({ "workspace_root": ws, "brief": "Try it" })),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::ACCEPTED, "{trial_resp}");
    let trial_run = RunId::new(trial_resp["run_id"].as_str().ok_or("trial run_id")?);
    wait_run(&trial_run).await?;
    let (wired_trial, wired_trial_kind) = read_wired_grants("trial_agent", "echo-grants")?;
    assert_eq!(wired_trial_kind, None, "trials skip plugin injection");
    assert_eq!(wired_trial, None, "trials wire no plugin grants");

    let plugin_run = d
        .state()
        .run_manager
        .start_plugin_trial(
            RunLaunch::Trial {
                agent_id: AgentId::new(agent_id.clone()),
                workspace_root: ws.clone(),
                brief: "Plugin cell".into(),
                agent: None,
            },
            PluginRunRef {
                plugin_id: PluginId::new("echo-grants"),
                batch_id: PluginRunBatchId::new("prb_1"),
                key: "case_1/base".into(),
            },
        )
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&plugin_run).await?;
    let (wired_plug, wired_plug_kind) = read_wired_grants("trial_agent", "echo-grants")?;
    assert_eq!(wired_plug_kind, None, "Plugin trials skip plugin injection");
    assert_eq!(wired_plug, None, "Plugin trials wire no plugin grants");

    // Verify pure resolver + env builder force brain_write=false for Trial and Prompt Lab.
    let all_on = flow_contracts::AgentOverride {
        brain_write: Some(true),
        knowledge_enabled: Some(true),
        ..Default::default()
    };
    let echo_dir = tmp.path().join("echo-grants");
    let echo_manifest: flow_contracts::PrometheonPluginManifest = serde_json::from_str(
        &std::fs::read_to_string(echo_dir.join("prometheon-plugin.json"))?,
    )?;
    for (run_kind, is_lab) in [
        (flow_contracts::PluginRunKind::Trial, false),
        (flow_contracts::PluginRunKind::Work, true),
    ] {
        let grants = flow_engine::plugin_enablement::resolve_host_grants(
            &[(flow_contracts::OverrideLayer::Project, &all_on)],
            run_kind,
            is_lab,
            false,
        );
        let filtered = flow_engine::plugin_enablement::filter_grants_for_manifest(
            &grants,
            echo_manifest
                .permissions
                .as_ref()
                .map_or(&[][..], |p| p.uses_grants.as_slice()),
        );
        let env = flow_engine::library_inject::plugin_server_env(
            &echo_manifest,
            &flow_engine::library_inject::PluginEnvContext {
                plugin_root: Some(&echo_dir),
                workspace_root: &ws,
                data_root: &ws,
                run_id: Some(&plugin_run),
                settings: &std::collections::BTreeMap::new(),
                grants: Some(&filtered),
                node_id: None,
                agent_id: None,
                session_id: None,
                turn_id: None,
                invocation_kind: flow_engine::library_inject::plugin_invocation_kind(run_kind),
                baseline_env_names: &[],
            },
        );
        assert_eq!(
            serde_json::from_str::<Value>(
                env.set
                    .get("PROMETHEON_PLUGIN_GRANTS_JSON")
                    .map_or("{}", String::as_str)
            )?,
            json!({ "brain_write": false, "knowledge_enabled": true }),
        );
    }

    // 4. Unapproved imported flow (`requested_brain_write_node_ids`): brain_write=false despite Agent + Project layers.
    let import_json = json!({
        "schema_version": 1,
        "flow_id": "flw_unapproved_import",
        "name": "Imported Flow",
        "description": "Requests brain_write",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "rounds": [],
        "turns": [{ "id": "step_1", "order_index": 1, "title": "Step 1", "description": "Run" }],
        "inputs": [],
        "agents": [{
            "node_id": "imp_node",
            "label": "GrantWriter",
            "agent_id": agent_id,
            "turn_id": "step_1",
            "position": { "x": 200.0, "y": 0.0 },
            "overrides": { "brain_write": true }
        }],
        "loops": [],
        "connections": [{
            "id": "e_imp",
            "from_node": "node-start",
            "from_port": "out",
            "to_node": "imp_node",
            "to_port": "prompt",
            "kind": "Forward",
            "interaction": "OutputHandoff"
        }]
    });
    let (st, imp_val) = call(
        &d,
        Method::POST,
        "/api/flows/import?include_quarantine=true",
        Some(import_json),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{imp_val}");
    let imported: ImportFlowResponse = serde_json::from_value(imp_val)?;
    assert_eq!(
        imported.quarantine.requested_brain_write_node_ids,
        vec![NodeId::from("imp_node")]
    );

    let imp_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: imported.flow,
            workspace_root: Some(ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&imp_run).await?;
    let (wired_imp, _) = read_wired_grants("imp_node", "echo-grants")?;
    assert_eq!(
        wired_imp,
        Some(json!({ "brain_write": false, "knowledge_enabled": false }))
    );

    // 4b. On a non-imported flow, FlowNode(brain_write: false) loses to Project(brain_write: true).
    let mut normal_flow = mk_single_flow("flw_normal_prec", "prec_node", &agent_id);
    if let Some(n) = normal_flow
        .nodes
        .iter_mut()
        .find(|n| n.id.as_str() == "prec_node")
    {
        n.ui_meta = Some(flow_contracts::FlowNodeUiMeta {
            override_patch: Some(flow_contracts::AgentOverride {
                brain_write: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    let prec_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: normal_flow,
            workspace_root: Some(ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&prec_run).await?;
    let (wired_prec, _) = read_wired_grants("prec_node", "echo-grants")?;
    assert_eq!(
        wired_prec,
        Some(json!({ "brain_write": true, "knowledge_enabled": false }))
    );

    // 4c. SessionRunContext.node_overrides (`OverrideLayer::Session`) beats Project layers.
    let sess_ctx = flow_daemon::agent_executor::SessionRunContext {
        session_id: flow_contracts::SessionId::new("ses_prec"),
        turn_id: flow_contracts::TurnId::new("trn_prec"),
        brief: "Session override".into(),
        card: None,
        repair: None,
        feedback: None,
        no_send_back: std::collections::BTreeSet::new(),
        resume: None,
        breakpoints: None,
        owner_routes: Vec::new(),
        appetite: None,
        no_appetite: std::collections::BTreeSet::new(),
        given: None,
        node_kinds: std::collections::BTreeMap::new(),
        key_scope: None,
        handed_in: Default::default(),
        round_report: None,
        session_flow: None,
        folder_bases: Default::default(),
        art_direction: None,
        node_overrides: std::collections::BTreeMap::from([(
            NodeId::from("sess_node"),
            flow_contracts::AgentOverride {
                brain_write: Some(false),
                knowledge_enabled: Some(true),
                ..Default::default()
            },
        )]),
    };
    let sess_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: mk_single_flow("flw_sess_prec", "sess_node", &agent_id),
            workspace_root: Some(ws.clone()),
            session: Some(sess_ctx),
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&sess_run).await?;
    let (wired_sess, _) = read_wired_grants("sess_node", "echo-grants")?;
    assert_eq!(
        wired_sess,
        Some(json!({ "brain_write": false, "knowledge_enabled": true }))
    );

    // 5. Plugin NOT listing `uses_grants` never receives `PROMETHEON_PLUGIN_GRANTS_JSON`.
    set_plugin("echo-grants", false).await?;
    set_plugin("echo-plain", true).await?;
    let plain_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: mk_single_flow("flw_plain", "plain_node", &agent_id),
            workspace_root: Some(ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&plain_run).await?;
    let (wired_plain, _) = read_wired_grants("plain_node", "echo-plain")?;
    assert_eq!(wired_plain, None);

    d.shutdown().await;
    Ok(())
}

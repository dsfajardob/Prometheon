#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Declared plugin agent switches (`contributes.agent_switches`), `PROMETHEON_AGENT_SWITCHES_JSON`
//! propagation across layers, write-switch safety enforcement, and legacy top-level boolean
//! migration (C11).

mod support;

use std::{
    collections::BTreeMap,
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
    NodeId, NodeKind, NodePosition, OutputContract, PLUGIN_AGENT_SWITCHES_VAR,
    PluginAgentSwitchValues, PluginId, PluginOverride, PluginRunBatchId, PluginRunRef, PortId,
    RunId, ToolGrantSet, default_ports_for_kind, ports, session_runtime::InvocationKind,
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

fn write_echo_plugin(dir: &Path, id: &str, switches: Option<Value>) -> TestResult {
    let src =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/echo-plugin");
    std::fs::create_dir_all(dir)?;
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(
        src.join("prometheon-plugin.json"),
    )?)?;
    m["plugin_id"] = json!(id);
    if let Some(sw) = switches {
        if !m["contributes"].is_object() {
            m["contributes"] = json!({});
        }
        m["contributes"]["agent_switches"] = sw;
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
        "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"],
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

fn sample_switches() -> Value {
    json!([
        { "id": "save_notes", "label": "Save notes", "writes": true },
        { "id": "use_notes", "label": "Use project notes", "default_on": true }
    ])
}

#[tokio::test]
async fn get_plugins_reports_declared_agent_switches() -> TestResult {
    let tmp = TempDir::new()?;
    let d = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let (with_dir, plain_dir) = (tmp.path().join("with"), tmp.path().join("plain"));
    write_echo_plugin(&with_dir, "echo-switches", Some(sample_switches()))?;
    write_echo_plugin(&plain_dir, "echo-plain", None)?;
    install_plugin(&d, &with_dir).await?;
    install_plugin(&d, &plain_dir).await?;

    let (st, listed) = call(&d, Method::GET, "/api/plugins", None, None).await?;
    assert_eq!(st, StatusCode::OK, "{listed}");
    let find = |id: &str| {
        listed["installed"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|e| e["manifest"]["plugin_id"] == json!(id))
            .cloned()
    };
    let with_entry = find("echo-switches").ok_or("missing echo-switches")?;
    assert_eq!(
        with_entry["manifest"]["contributes"]["agent_switches"],
        sample_switches()
    );
    let plain_entry = find("echo-plain").ok_or("missing echo-plain")?;
    assert!(
        plain_entry["manifest"]["contributes"]["agent_switches"].is_null()
            || plain_entry["manifest"]["contributes"]["agent_switches"] == json!([])
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn switches_json_reflects_layers_safety_legacy_files_and_plugin_isolation() -> TestResult {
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
    let data_dir = tmp.path().join("data");
    let d = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(det),
    )
    .await?;

    let (switches_dir, plain_dir) = (
        tmp.path().join("echo-switches"),
        tmp.path().join("echo-plain"),
    );
    write_echo_plugin(&switches_dir, "echo-switches", Some(sample_switches()))?;
    write_echo_plugin(&plain_dir, "echo-plain", None)?;
    install_plugin(&d, &switches_dir).await?;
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

    // Agent declares its switch via ui_meta.plugins["echo-switches"].switches.
    let (st, agt) = call(
        &d,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "SwitchWriter",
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
            "ui_meta": {
                "category": "Writer",
                "archived": false,
                "stop_on_repeat": false,
                "fallback_models": [],
                "fallback_when_judging": false,
                "quota_windows": [],
                "plugins": {
                    "echo-switches": { "switches": { "save_notes": true } }
                }
            }
        })),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{agt}");
    let agent_id = agt["id"].as_str().ok_or("agent id")?.to_owned();

    // Legacy top-level boolean in project override migrates to plugins["echo-switches"].switches
    // and is written back in the new form without the legacy top-level keys.
    let (st, ov_body) = call(
        &d,
        Method::PUT,
        &format!("/api/projects/{project_id}/agent-overrides"),
        Some(json!({
            "updates": [{
                "agent_id": agent_id,
                "override_patch": { "use_notes": false, "save_notes": true },
                "replace": false
            }]
        })),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{ov_body}");
    let patch_out = &ov_body["agent_overrides"][0]["override_patch"];
    assert!(patch_out.get("use_notes").is_none());
    assert!(patch_out.get("save_notes").is_none());
    assert_eq!(
        patch_out["plugins"]["echo-switches"]["switches"],
        json!({ "save_notes": true, "use_notes": false })
    );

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
    set_plugin("echo-switches", true).await?;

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
    let read_wired_switches =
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
            let cli_map: BTreeMap<&str, &str> =
                env_raw.lines().filter_map(|l| l.split_once('=')).collect();
            let switches = mcp
                .as_ref()
                .and_then(|m| m["mcpServers"][plugin_id]["env"].as_object())
                .filter(|names| names.contains_key(PLUGIN_AGENT_SWITCHES_VAR))
                .and_then(|_| cli_map.get(PLUGIN_AGENT_SWITCHES_VAR).copied())
                .map(serde_json::from_str::<Value>)
                .transpose()?;
            let kind = cli_map
                .get("PROMETHEON_INVOCATION_KIND")
                .map(|s| (*s).to_owned());
            Ok((switches, kind))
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

    // 1 & 2. Work vs Consult on the same node: Work has save_notes=true, Consult forces save_notes=false.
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
            flow: Box::new(mk_single_flow("flw_work", "work_node", &agent_id)),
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

    let work_helper = call_echo_env(
        &work_run,
        "work_node",
        InvocationKind::Work,
        "echo-switches",
    )
    .await?;
    let consult_helper = call_echo_env(
        &work_run,
        "work_node",
        InvocationKind::Consult,
        "echo-switches",
    )
    .await?;
    std::fs::write(&go, "")?;
    wait_run(&work_run).await?;
    let _ = (
        std::fs::remove_file(&hold),
        std::fs::remove_file(&started),
        std::fs::remove_file(&go),
    );

    let (wired_work, wired_work_kind) = read_wired_switches("work_node", "echo-switches")?;
    assert_eq!(wired_work_kind.as_deref(), Some("work"));
    assert_eq!(
        wired_work,
        Some(json!({ "save_notes": true, "use_notes": false }))
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            work_helper[PLUGIN_AGENT_SWITCHES_VAR]
                .as_str()
                .unwrap_or("{}")
        )?,
        json!({ "save_notes": true, "use_notes": false }),
    );
    assert_eq!(
        consult_helper["PROMETHEON_INVOCATION_KIND"],
        json!("consult")
    );
    assert_eq!(
        serde_json::from_str::<Value>(
            consult_helper[PLUGIN_AGENT_SWITCHES_VAR]
                .as_str()
                .unwrap_or("{}")
        )?,
        json!({ "save_notes": false, "use_notes": false }),
    );

    // 3. Trial (`POST /api/agents/{id}/test`) and plugin-started trial (`start_plugin_trial`):
    //    never wire write switches.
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
    set_app_plugin("echo-switches", true).await?;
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
    let (wired_trial, wired_trial_kind) = read_wired_switches("trial_agent", "echo-switches")?;
    assert_eq!(wired_trial_kind, None, "trials skip plugin injection");
    assert_eq!(wired_trial, None, "trials wire no plugin switches");

    let plugin_run = d
        .state()
        .run_manager
        .start_plugin_trial(
            RunLaunch::Trial {
                agent_id: AgentId::new(agent_id.clone()),
                workspace_root: ws.clone(),
                brief: "Plugin batch run".into(),
                agent: None,
            },
            PluginRunRef {
                plugin_id: PluginId::new("echo-switches"),
                batch_id: PluginRunBatchId::new("pbt_1"),
                key: "r1".into(),
            },
        )
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&plugin_run).await?;
    let (wired_plugin_trial, wired_plugin_trial_kind) =
        read_wired_switches("trial_agent", "echo-switches")?;
    assert_eq!(
        wired_plugin_trial_kind, None,
        "plugin-started runs skip plugin injection"
    );
    assert_eq!(wired_plugin_trial, None);

    // 4. Unapproved imported flow with BOTH a read-only (`use_notes: true`) and a write
    //    (`save_notes: true`) legacy top-level boolean in overrides: both migrate to
    //    `plugins["echo-switches"].switches`, only `save_notes` is quarantined & forced false,
    //    while read-only `use_notes` stays true on the imported flow.
    let import_json = json!({
        "schema_version": 1,
        "flow_id": "flw_unapproved_import",
        "name": "Imported Flow",
        "description": "Requests save_notes and use_notes via legacy fields",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "rounds": [],
        "turns": [{ "id": "step_1", "order_index": 1, "title": "Step 1", "description": "Run" }],
        "inputs": [],
        "agents": [{
            "node_id": "imp_node",
            "label": "SwitchWriter",
            "agent_id": agent_id,
            "turn_id": "step_1",
            "position": { "x": 200.0, "y": 0.0 },
            "overrides": { "save_notes": true, "use_notes": true }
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
        imported.quarantine.requested_write_switch_node_ids,
        vec![NodeId::from("imp_node")]
    );
    // Persisted imported flow uses the new plugins[*].switches form (no legacy top-level keys);
    // write switch `save_notes` is quarantined to false while read-only `use_notes` stays true.
    let saved_flow_raw =
        std::fs::read_to_string(data_dir.join("flows/flw_unapproved_import.json"))?;
    let saved_flow_val: Value = serde_json::from_str(&saved_flow_raw)?;
    assert!(
        saved_flow_val["agents"][0]["overrides"]
            .get("save_notes")
            .is_none()
    );
    assert!(
        saved_flow_val["agents"][0]["overrides"]
            .get("use_notes")
            .is_none()
    );
    assert_eq!(
        saved_flow_val["agents"][0]["overrides"]["plugins"]["echo-switches"]["switches"]["save_notes"],
        json!(false)
    );
    assert_eq!(
        saved_flow_val["agents"][0]["overrides"]["plugins"]["echo-switches"]["switches"]["use_notes"],
        json!(true)
    );

    // 4a. Importing a flow with ONLY a read-only (`writes: false`) switch stays unquarantined.
    let ro_import_json = json!({
        "schema_version": 1,
        "flow_id": "flw_readonly_import",
        "name": "Read-Only Switch Flow",
        "description": "Only sets use_notes (writes: false)",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "rounds": [],
        "turns": [{ "id": "step_1", "order_index": 1, "title": "Step 1", "description": "Run" }],
        "inputs": [],
        "agents": [{
            "node_id": "ro_node",
            "label": "SwitchReader",
            "agent_id": agent_id,
            "turn_id": "step_1",
            "position": { "x": 200.0, "y": 0.0 },
            "overrides": { "plugins": { "echo-switches": { "switches": { "use_notes": true } } } }
        }],
        "loops": [],
        "connections": [{
            "id": "e_ro",
            "from_node": "node-start",
            "from_port": "out",
            "to_node": "ro_node",
            "to_port": "prompt",
            "kind": "Forward",
            "interaction": "OutputHandoff"
        }]
    });
    let (st, ro_val) = call(
        &d,
        Method::POST,
        "/api/flows/import?include_quarantine=true",
        Some(ro_import_json),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{ro_val}");
    let ro_imported: ImportFlowResponse = serde_json::from_value(ro_val)?;
    assert!(
        ro_imported
            .quarantine
            .requested_write_switch_node_ids
            .is_empty(),
        "read-only switch must not trigger write-switch quarantine"
    );

    let imp_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: Box::new(imported.flow),
            workspace_root: Some(ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&imp_run).await?;
    let (wired_imp, _) = read_wired_switches("imp_node", "echo-switches")?;
    assert_eq!(
        wired_imp,
        Some(json!({ "save_notes": false, "use_notes": false }))
    );

    // 4b. On a non-imported flow, FlowNode(save_notes: false) loses to Project(save_notes: true).
    let mut normal_flow = mk_single_flow("flw_normal_prec", "prec_node", &agent_id);
    if let Some(n) = normal_flow
        .nodes
        .iter_mut()
        .find(|n| n.id.as_str() == "prec_node")
    {
        n.ui_meta = Some(flow_contracts::FlowNodeUiMeta {
            override_patch: Some(flow_contracts::AgentOverride {
                plugins: Some(BTreeMap::from([(
                    PluginId::new("echo-switches"),
                    PluginOverride {
                        switches: Some(PluginAgentSwitchValues(BTreeMap::from([(
                            "save_notes".to_owned(),
                            false,
                        )]))),
                        ..PluginOverride::default()
                    },
                )])),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    let prec_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: Box::new(normal_flow),
            workspace_root: Some(ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&prec_run).await?;
    let (wired_prec, _) = read_wired_switches("prec_node", "echo-switches")?;
    assert_eq!(
        wired_prec,
        Some(json!({ "save_notes": true, "use_notes": false }))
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
        node_kinds: BTreeMap::new(),
        key_scope: None,
        handed_in: Default::default(),
        round_report: None,
        session_flow: None,
        folder_bases: Default::default(),
        art_direction: None,
        earlier_tries: Default::default(),
        node_overrides: BTreeMap::from([(
            NodeId::from("sess_node"),
            flow_contracts::AgentOverride {
                plugins: Some(BTreeMap::from([(
                    PluginId::new("echo-switches"),
                    PluginOverride {
                        switches: Some(PluginAgentSwitchValues(BTreeMap::from([
                            ("save_notes".to_owned(), false),
                            ("use_notes".to_owned(), true),
                        ]))),
                        ..PluginOverride::default()
                    },
                )])),
                ..Default::default()
            },
        )]),
    };
    let sess_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: Box::new(mk_single_flow("flw_sess_prec", "sess_node", &agent_id)),
            workspace_root: Some(ws.clone()),
            session: Some(Box::new(sess_ctx)),
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&sess_run).await?;
    let (wired_sess, _) = read_wired_switches("sess_node", "echo-switches")?;
    assert_eq!(
        wired_sess,
        Some(json!({ "save_notes": false, "use_notes": true }))
    );

    // 5. Plugin declaring no `agent_switches` never receives `PROMETHEON_AGENT_SWITCHES_JSON`.
    set_plugin("echo-switches", false).await?;
    set_plugin("echo-plain", true).await?;
    let plain_run = d
        .state()
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: Box::new(mk_single_flow("flw_plain", "plain_node", &agent_id)),
            workspace_root: Some(ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?
        .run_id;
    wait_run(&plain_run).await?;
    let (wired_plain, _) = read_wired_switches("plain_node", "echo-plain")?;
    assert_eq!(wired_plain, None);

    // 6. Legacy agent file on disk with top-level boolean switch keys is read as
    //    `plugins["echo-switches"].switches` and written back in the new form on update.
    let legacy_agent_path = data_dir.join("agents/agt_legacy_switch.json");
    std::fs::create_dir_all(data_dir.join("agents"))?;
    std::fs::write(
        &legacy_agent_path,
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "agent_id": "agt_legacy_switch",
            "name": "Legacy Switch Agent",
            "role": "Migrated",
            "category": "Dev",
            "harness_class": "ClaudeCodeHarness",
            "provider": "ClaudeCode",
            "model": "claude-sonnet-4-6",
            "system_prompt": "Sys",
            "main_prompt": "Main",
            "output_contract": { "kind": "text", "expected_files": [] },
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
            "fallback_models": [],
            "fallback_when_judging": false,
            "capabilities": [],
            "budgets": { "timeout_secs": 300, "max_turns": null, "max_consults": null },
            "save_notes": true,
            "use_notes": false
        }))?,
    )?;
    flow_daemon::agent_configs::seed_preconfigured_agents(
        &d.state().db,
        &data_dir,
        d.state().harness_registry.as_ref(),
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    let loaded_legacy = d
        .state()
        .db
        .get_agent(&AgentId::new("agt_legacy_switch"))
        .await?
        .ok_or("legacy agent missing from index")?;
    let legacy_switches = loaded_legacy
        .ui_meta
        .as_ref()
        .and_then(|m| m.plugins.as_ref())
        .and_then(|p| p.get(&PluginId::new("echo-switches")))
        .and_then(|ov| ov.switches.as_ref())
        .ok_or("migrated switches missing from indexed legacy agent")?;
    assert_eq!(legacy_switches.0.get("save_notes"), Some(&true));
    assert_eq!(legacy_switches.0.get("use_notes"), Some(&false));
    let _ = flow_daemon::agent_configs::persist_global_agent_profile_file_first(
        &d.state().db,
        &data_dir,
        &loaded_legacy,
        d.state().harness_registry.as_ref(),
        true,
        None,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    let rewritten_legacy: Value =
        serde_json::from_str(&std::fs::read_to_string(&legacy_agent_path)?)?;
    assert!(rewritten_legacy.get("save_notes").is_none());
    assert!(rewritten_legacy.get("use_notes").is_none());
    assert_eq!(
        rewritten_legacy["plugins"]["echo-switches"]["switches"]["save_notes"],
        json!(true)
    );
    assert_eq!(
        rewritten_legacy["plugins"]["echo-switches"]["switches"]["use_notes"],
        json!(false)
    );

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn legacy_agent_and_flow_files_indexed_before_plugin_install_migrate_after_install()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let plugins_dir = tmp.path().join("plugins");
    std::fs::create_dir_all(data_dir.join("agents"))?;
    std::fs::create_dir_all(data_dir.join("flows"))?;

    // Write legacy agent + flow files on disk BEFORE any switch plugin is installed.
    std::fs::write(
        data_dir.join("agents/agt_pre_install.json"),
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "agent_id": "agt_pre_install",
            "name": "Pre-Install Legacy Agent",
            "role": "Worker",
            "category": "Dev",
            "harness_class": "ClaudeCodeHarness",
            "provider": "ClaudeCode",
            "model": "claude-sonnet-4-6",
            "system_prompt": "Sys",
            "main_prompt": "Main",
            "output_contract": { "kind": "text", "expected_files": [] },
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
            "fallback_models": [],
            "fallback_when_judging": false,
            "capabilities": [],
            "budgets": { "timeout_secs": 300, "max_turns": null, "max_consults": null },
            "save_notes": true,
            "use_notes": false
        }))?,
    )?;
    std::fs::write(
        data_dir.join("flows/flw_pre_install.json"),
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "flow_id": "flw_pre_install",
            "name": "Pre-Install Legacy Flow",
            "description": "Has legacy switch on node override",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
            "rounds": [],
            "turns": [{ "id": "step_1", "order_index": 1, "title": "Step 1", "description": "Run" }],
            "inputs": [],
            "agents": [{
                "node_id": "pre_node",
                "label": "PreNode",
                "agent_id": "agt_pre_install",
                "turn_id": "step_1",
                "position": { "x": 200.0, "y": 0.0 },
                "overrides": { "save_notes": true, "use_notes": false }
            }],
            "loops": [],
            "connections": [{
                "id": "e_pre",
                "from_node": "node-start",
                "from_port": "out",
                "to_node": "pre_node",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            }]
        }))?,
    )?;

    // Boot daemon before installing the plugin: both files are indexed without switches yet.
    let d = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data_dir.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let pre_agent = d
        .state()
        .db
        .get_agent(&AgentId::new("agt_pre_install"))
        .await?
        .ok_or("pre-install agent missing")?;
    assert!(
        pre_agent
            .ui_meta
            .as_ref()
            .and_then(|m| m.plugins.as_ref())
            .is_none()
    );

    // Install the switch-declaring plugin: reindex must re-hash and migrate BOTH agent and flow
    // rows in SQLite from their legacy disk files!
    let pkg_dir = plugins_dir.join("echo-switches");
    write_echo_plugin(&pkg_dir, "echo-switches", Some(sample_switches()))?;
    install_plugin(&d, &pkg_dir).await?;

    let post_agent = d
        .state()
        .db
        .get_agent(&AgentId::new("agt_pre_install"))
        .await?
        .ok_or("post-install agent missing")?;
    let agent_sw = post_agent
        .ui_meta
        .as_ref()
        .and_then(|m| m.plugins.as_ref())
        .and_then(|p| p.get(&PluginId::new("echo-switches")))
        .and_then(|ov| ov.switches.as_ref())
        .ok_or("agent legacy switches did not migrate after plugin install")?;
    assert_eq!(agent_sw.0.get("save_notes"), Some(&true));
    assert_eq!(agent_sw.0.get("use_notes"), Some(&false));

    let post_flow = d
        .state()
        .db
        .get_flow(&FlowId::new("flw_pre_install"))
        .await?
        .ok_or("post-install flow missing")?;
    let pre_node = post_flow
        .nodes
        .iter()
        .find(|n| n.id.as_str() == "pre_node")
        .ok_or("pre_node missing")?;
    let NodeKind::Agent { overrides, .. } = &pre_node.kind else {
        return Err(format!("expected Agent node, got {:?}", pre_node.kind).into());
    };
    let flow_sw = overrides
        .as_ref()
        .and_then(|o| o.plugins.as_ref())
        .and_then(|p| p.get(&PluginId::new("echo-switches")))
        .and_then(|ov| ov.switches.as_ref())
        .ok_or("flow legacy switches did not migrate after plugin install")?;
    assert_eq!(flow_sw.0.get("save_notes"), Some(&true));
    assert_eq!(flow_sw.0.get("use_notes"), Some(&false));

    d.shutdown().await;
    Ok(())
}

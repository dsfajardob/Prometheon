#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, CliProviderDetector, EntityVersionDetail, EntityVersionSummary, FlowConfigFile,
    FlowConfigFileDocument, FlowGraph, FlowId, HarnessDetection, HarnessId, ImportFlowResponse,
    LoginState, NodeKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    flow_configs::{flow_config_path, flow_template_config_path},
    start_daemon_with_detector,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 8 * 1024 * 1024;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct StaticDetector;

#[async_trait]
impl CliProviderDetector for StaticDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("1.0.0-test".to_owned()),
            resolved_path: Some("/usr/bin/claude".into()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn boot_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(StaticDetector),
    )
    .await?;
    Ok(daemon)
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let req = match body {
        Some(payload) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            builder.body(Body::from(serde_json::to_vec(&payload)?))?
        }
        None => builder.body(Body::empty())?,
    };
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), MAX_TEST_BODY_BYTES).await?;
    Ok((status, bytes.to_vec()))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, bytes) = send_raw(daemon, method, uri, body).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to decode JSON ({status}): {err}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

fn portable_flow_json(
    flow_id: &str,
    is_template: bool,
    agent_ref: Value,
    write_switch: bool,
) -> Value {
    json!({
        "schema_version": 1,
        "flow_id": flow_id,
        "name": "Portability Flow",
        "description": "Portable workflow",
        "is_template": is_template,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {
            "node_id": "node-start",
            "label": "Start",
            "position": { "x": 40.0, "y": 160.0 }
        },
        "end_node": {
            "node_id": "node-end",
            "label": "End",
            "position": { "x": 860.0, "y": 160.0 }
        },
        "rounds": [],
        "turns": [
            {
                "id": "step_1",
                "order_index": 1,
                "title": "Step 1",
                "description": "Analyze & transform",
                "output_name": "result",
                "output_kind": "Text"
            }
        ],
        "inputs": [
            {
                "node_id": "in-brief",
                "label": "Brief",
                "media_kind": "Text",
                "value": { "Text": "Hello" },
                "turn_id": "step_1",
                "position": { "x": 160.0, "y": 160.0 }
            }
        ],
        "agents": [
            agent_ref
        ],
        "loops": [],
        "code_nodes": [
            {
                "node_id": "code-1",
                "label": "Transform",
                "language": "Python",
                "script": "print('{\"ok\": true}')",
                "output_kind": "Data",
                "writes_code": false,
                "timeout_secs": 30,
                "env_names": ["PATH=legacy_override", "PROMETHEON_MISSING_PORTABILITY_VAR_XYZ"],
                "reviewed": true,
                "turn_id": "step_1",
                "position": { "x": 540.0, "y": 160.0 }
            }
        ],
        "connections": [
            {
                "id": "e1",
                "from_node": "node-start",
                "from_port": "out",
                "to_node": "agent-1",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "e2",
                "from_node": "in-brief",
                "from_port": "out",
                "to_node": "agent-1",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            },
            {
                "id": "e3",
                "from_node": "agent-1",
                "from_port": "text",
                "to_node": "code-1",
                "to_port": "prompt",
                "kind": "Forward",
                "interaction": "OutputHandoff"
            }
        ],
        "__write_switch_marker": write_switch
    })
}

#[tokio::test]
async fn export_sanitizes_env_names_and_surfaces_secret_warnings_read_only() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;

    // Create an initially clean flow via POST /api/flows so SQLite has the row.
    let (put_st, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(json!({
            "id": "flw_canary_export",
            "name": "Canary Export Flow",
            "description": "Initial clean flow"
        })),
    )
    .await?;
    assert_eq!(put_st, StatusCode::CREATED);

    // Overwrite disk flow JSON + a template JSON with canary secrets, env values, and unsafe CLI flags.
    let canary_flow = json!({
        "schema_version": 1,
        "flow_id": "flw_canary_export",
        "name": "Canary Export Flow",
        "description": "Bearer token_secret_abcdef123456",
        "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {
            "node_id": "node-start",
            "label": "Start",
            "position": { "x": 40.0, "y": 160.0 }
        },
        "end_node": {
            "node_id": "node-end",
            "label": "End",
            "position": { "x": 640.0, "y": 160.0 }
        },
        "rounds": [],
        "turns": [
            {
                "id": "step_1",
                "order_index": 1,
                "title": "Step 1",
                "description": "Run"
            }
        ],
        "inputs": [],
        "agents": [
            {
                "node_id": "agent-1",
                "label": "Worker",
                "agent_id": "agt_starter_backend",
                "turn_id": "step_1",
                "position": { "x": 300.0, "y": 160.0 },
                "overrides": {
                    "model": "--dangerously-skip-permissions",
                    "main_prompt": "Use sk-live-a1a1a1a1a1a1a1a1a1a1",
                    "env_names": ["OPENAI_API_KEY=canary_value_should_strip", "INVALID-NAME=1"]
                }
            }
        ],
        "loops": [],
        "code_nodes": [
            {
                "node_id": "code-1",
                "label": "Script",
                "language": "Python",
                "script": "TOKEN = 'ghp_a1a1a1a1a1a1a1a1a1a1'",
                "output_kind": "Text",
                "writes_code": false,
                "timeout_secs": 30,
                "env_names": ["GITHUB_TOKEN=legacy_secret_val"],
                "reviewed": true,
                "turn_id": "step_1",
                "position": { "x": 460.0, "y": 160.0 }
            }
        ],
        "connections": []
    });
    let disk_flow_path = flow_config_path(&data_dir, &FlowId::from("flw_canary_export"));
    let original_disk_body = format!("{}\n", serde_json::to_string_pretty(&canary_flow)?);
    tokio::fs::write(&disk_flow_path, &original_disk_body).await?;

    let mut canary_tpl = canary_flow.clone();
    canary_tpl["flow_id"] = json!("tpl_canary_export");
    canary_tpl["is_template"] = json!(true);
    let disk_tpl_path = flow_template_config_path(&data_dir, &FlowId::from("tpl_canary_export"));
    tokio::fs::write(
        &disk_tpl_path,
        format!("{}\n", serde_json::to_string_pretty(&canary_tpl)?),
    )
    .await?;

    // 1. GET /api/flows/{id}/config-file returns sanitized config + raw_json + secret_warnings.
    let (doc_st, doc): (_, FlowConfigFileDocument) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_canary_export/config-file",
        None,
    )
    .await?;
    assert_eq!(doc_st, StatusCode::OK);
    assert!(!doc.raw_json.contains("canary_value_should_strip"));
    assert!(!doc.raw_json.contains("legacy_secret_val"));
    assert!(!doc.raw_json.contains("--dangerously-skip-permissions"));
    assert_eq!(
        doc.config.agents[0]
            .overrides
            .as_ref()
            .and_then(|o| o.env_names.clone()),
        Some(vec!["OPENAI_API_KEY".to_owned()])
    );
    assert_eq!(
        doc.config
            .code_nodes
            .as_ref()
            .and_then(|c| c.first())
            .map(|c| c.env_names.clone()),
        Some(vec!["GITHUB_TOKEN".to_owned()])
    );
    let warnings = doc
        .secret_warnings
        .as_ref()
        .ok_or("expected secret_warnings on FlowConfigFileDocument")?;
    assert!(
        warnings
            .iter()
            .any(|w| w.location == "description" && w.pattern_id == "bearer-token")
    );
    assert!(warnings.iter().any(|w| {
        w.location == "agents.agent-1.overrides.main_prompt" && w.pattern_id == "sk-*"
    }));
    assert!(
        warnings
            .iter()
            .any(|w| w.location == "code_nodes.code-1.script" && w.pattern_id == "ghp_*")
    );

    // 2. GET /api/flows/{id}/export returns sanitized FlowConfigFile; ?include_warnings=true returns document.
    let (exp_st, exp_cfg): (_, FlowConfigFile) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_canary_export/export",
        None,
    )
    .await?;
    assert_eq!(exp_st, StatusCode::OK);
    assert_eq!(exp_cfg, doc.config);

    let (exp_doc_st, exp_doc): (_, FlowConfigFileDocument) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_canary_export/export?include_warnings=true",
        None,
    )
    .await?;
    assert_eq!(exp_doc_st, StatusCode::OK);
    assert_eq!(exp_doc.secret_warnings, doc.secret_warnings);

    // 3. GET /api/flow-graph-templates/{id}/config-file also sanitizes and emits secret_warnings.
    let (tpl_st, tpl_doc): (_, FlowConfigFileDocument) = send_json(
        &daemon,
        Method::GET,
        "/api/flow-graph-templates/tpl_canary_export/config-file",
        None,
    )
    .await?;
    assert_eq!(tpl_st, StatusCode::OK);
    assert!(tpl_doc.is_template);
    assert!(
        tpl_doc
            .secret_warnings
            .as_ref()
            .is_some_and(|w| !w.is_empty())
    );
    assert!(!tpl_doc.raw_json.contains("legacy_secret_val"));

    // 4. GET routes must remain strictly read-only on disk.
    assert_eq!(
        tokio::fs::read_to_string(&disk_flow_path).await?,
        original_disk_body
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn import_resolves_agent_names_enforces_quarantine_checks_env_presence_and_records_history()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;

    // Create a local agent with a custom name to test case-insensitive name resolution.
    let (agt_st, local_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "Portable Reviewer",
            "role": "Reviewer",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6",
                "system_prompt": "Review code.",
                "main_prompt": "{{brief}}",
                "tools": {
                    "read": true,
                    "edit": false,
                    "shell": false,
                    "web": false,
                    "library_item_ids": []
                }
            },
            "output_contract": { "kind": "text", "expected_files": [] },
            "budgets": { "timeout_secs": 60 }
        })),
    )
    .await?;
    assert_eq!(agt_st, StatusCode::CREATED);

    // 1. Importing a flow with an embedded secret is rejected with 422.
    let mut secret_flow = portable_flow_json(
        "flw_secret_rejected",
        false,
        json!({
            "node_id": "agent-1",
            "label": "Worker",
            "agent_name": "portable reviewer",
            "turn_id": "step_1",
            "position": { "x": 340.0, "y": 160.0 },
            "overrides": {
                "main_prompt": "Token sk-live-a1a1a1a1a1a1a1a1a1a1"
            }
        }),
        false,
    );
    secret_flow
        .as_object_mut()
        .map(|m| m.remove("__write_switch_marker"));
    let (sec_st, _): (_, Value) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(secret_flow),
    )
    .await?;
    assert_eq!(sec_st, StatusCode::UNPROCESSABLE_ENTITY);

    // 2. Import with ?include_quarantine=true: resolves agent by case-insensitive agent_name,
    //    tracks unresolved agent names, forces code reviewed=false & plugin write switches=false,
    //    strips env_names to bare names, checks env presence as booleans only, and writes v1 history.
    let mut payload = portable_flow_json(
        "flw_imported_quarantine",
        false,
        json!({
            "node_id": "agent-1",
            "label": "Node Label",
            "agent_id": "agt_foreign_missing_id",
            "agent_name": "pOrTaBlE rEvIeWeR",
            "turn_id": "step_1",
            "position": { "x": 340.0, "y": 160.0 },
            "overrides": {
                "plugins": { "notes": { "switches": { "save_notes": true } } },
                "env_names": ["PATH=ignored_val", "PROMETHEON_MISSING_AGENT_ENV_XYZ"]
            },
            "override_patch": {
                "plugins": { "notes": { "switches": { "save_notes": true } } }
            }
        }),
        true,
    );
    payload
        .as_object_mut()
        .map(|m| m.remove("__write_switch_marker"));
    if let Some(agents) = payload.get_mut("agents").and_then(Value::as_array_mut) {
        agents.push(json!({
            "node_id": "agent-2",
            "label": "Missing Local Agent",
            "agent_id": "agt_unknown_remote",
            "turn_id": "step_1",
            "position": { "x": 340.0, "y": 280.0 }
        }));
    }

    let (imp_st, imp_bytes) = send_raw(
        &daemon,
        Method::POST,
        "/api/flows/import?include_quarantine=true",
        Some(payload),
    )
    .await?;
    assert_eq!(
        imp_st,
        StatusCode::CREATED,
        "import failed: {}",
        String::from_utf8_lossy(&imp_bytes)
    );
    let body_text = String::from_utf8_lossy(&imp_bytes);
    // HC2: Never leak host PATH value in response!
    if let Ok(path_val) = std::env::var("PATH")
        && !path_val.is_empty()
    {
        assert!(!body_text.contains(&path_val));
    }

    let imported: ImportFlowResponse = serde_json::from_slice(&imp_bytes)?;
    assert_eq!(imported.flow.id, FlowId::from("flw_imported_quarantine"));

    // Agent 1 resolved by case-insensitive agent_name to local_agent.id and switch forced false.
    let node_1 = imported
        .flow
        .nodes
        .iter()
        .find(|n| n.id.as_str() == "agent-1")
        .ok_or("missing agent-1")?;
    let NodeKind::Agent {
        agent_id,
        overrides,
        ..
    } = &node_1.kind
    else {
        return Err(format!("expected Agent node, got {:?}", node_1.kind).into());
    };
    let switch_of = |ov: Option<&flow_contracts::AgentOverride>| {
        ov.and_then(|o| o.plugins.as_ref())
            .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
            .and_then(|p| p.switches.as_ref())
            .and_then(|s| s.0.get("save_notes"))
            .copied()
    };
    assert_eq!(agent_id.as_ref(), Some(&local_agent.id));
    assert_eq!(switch_of(overrides.as_ref()), Some(false));
    assert_eq!(
        overrides.as_ref().and_then(|o| o.env_names.clone()),
        Some(vec![
            "PATH".to_owned(),
            "PROMETHEON_MISSING_AGENT_ENV_XYZ".to_owned(),
        ])
    );
    assert_eq!(
        switch_of(
            node_1
                .ui_meta
                .as_ref()
                .and_then(|m| m.override_patch.as_ref())
        ),
        Some(false)
    );

    // Agent 2 could not be resolved -> agent_id cleared and name recorded.
    let node_2 = imported
        .flow
        .nodes
        .iter()
        .find(|n| n.id.as_str() == "agent-2")
        .ok_or("missing agent-2")?;
    let NodeKind::Agent { agent_id, .. } = &node_2.kind else {
        return Err(format!("expected Agent node, got {:?}", node_2.kind).into());
    };
    assert_eq!(agent_id, &None);

    // Code node forced to reviewed = false and env_names stripped to bare names.
    let code_node = imported
        .flow
        .nodes
        .iter()
        .find(|n| n.id.as_str() == "code-1")
        .ok_or("missing code-1")?;
    let NodeKind::Code {
        reviewed,
        env_names,
        ..
    } = &code_node.kind
    else {
        return Err(format!("expected Code node, got {:?}", code_node.kind).into());
    };
    assert!(!*reviewed);
    assert_eq!(
        env_names,
        &vec![
            "PATH".to_owned(),
            "PROMETHEON_MISSING_PORTABILITY_VAR_XYZ".to_owned(),
        ]
    );

    // Quarantine report matches every check.
    assert_eq!(
        imported.quarantine.unreviewed_code_node_ids,
        vec![flow_contracts::NodeId::from("code-1")]
    );
    assert_eq!(
        imported.quarantine.requested_write_switch_node_ids,
        vec![flow_contracts::NodeId::from("agent-1")]
    );
    assert_eq!(
        imported.quarantine.required_env_names,
        vec![
            "PATH".to_owned(),
            "PROMETHEON_MISSING_AGENT_ENV_XYZ".to_owned(),
            "PROMETHEON_MISSING_PORTABILITY_VAR_XYZ".to_owned(),
        ]
    );
    assert_eq!(
        imported.quarantine.unresolved_agent_names,
        Some(vec!["Missing Local Agent".to_owned()])
    );
    assert_eq!(
        imported.quarantine.missing_env_names,
        Some(vec![
            "PROMETHEON_MISSING_AGENT_ENV_XYZ".to_owned(),
            "PROMETHEON_MISSING_PORTABILITY_VAR_XYZ".to_owned(),
        ])
    );

    // Initial file-backed definition_history version 1 exists with quarantined values.
    let (ver_st, versions): (_, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_imported_quarantine/versions",
        None,
    )
    .await?;
    assert_eq!(ver_st, StatusCode::OK);
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0].revision, 1);

    let (v1_st, v1): (_, EntityVersionDetail) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_imported_quarantine/versions/1",
        None,
    )
    .await?;
    assert_eq!(v1_st, StatusCode::OK);
    assert_eq!(v1.definition["code_nodes"][0]["reviewed"], json!(false));
    assert_eq!(
        v1.definition["agents"][0]["overrides"]["plugins"]["notes"]["switches"]["save_notes"],
        json!(false)
    );

    // 3. Default POST /api/flows/import (without ?include_quarantine=true) returns FlowGraph directly
    //    and still applies agent-name resolution (via label fallback) and quarantine.
    let mut default_payload = portable_flow_json(
        "flw_imported_default_shape",
        false,
        json!({
            "node_id": "agent-1",
            "label": "portable reviewer",
            "turn_id": "step_1",
            "position": { "x": 340.0, "y": 160.0 },
            "overrides": { "plugins": { "notes": { "switches": { "save_notes": true } } } }
        }),
        true,
    );
    default_payload
        .as_object_mut()
        .map(|m| m.remove("__write_switch_marker"));
    let (def_st, def_graph): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(default_payload),
    )
    .await?;
    assert_eq!(def_st, StatusCode::CREATED);
    assert_eq!(def_graph.id, FlowId::from("flw_imported_default_shape"));
    let def_agent = def_graph
        .nodes
        .iter()
        .find(|n| n.id.as_str() == "agent-1")
        .ok_or("missing agent-1")?;
    let NodeKind::Agent {
        agent_id,
        overrides,
        ..
    } = &def_agent.kind
    else {
        return Err(format!("expected Agent node, got {:?}", def_agent.kind).into());
    };
    assert_eq!(agent_id.as_ref(), Some(&local_agent.id));
    assert_eq!(switch_of(overrides.as_ref()), Some(false));

    // 4. Template import also applies quarantine and returns ImportFlowResponse with ?include_quarantine=true.
    let mut tpl_payload = portable_flow_json(
        "tpl_imported_quarantine",
        true,
        json!({
            "node_id": "agent-1",
            "label": "PORTABLE REVIEWER",
            "turn_id": "step_1",
            "position": { "x": 340.0, "y": 160.0 },
            "overrides": { "plugins": { "notes": { "switches": { "save_notes": true } } } }
        }),
        true,
    );
    tpl_payload
        .as_object_mut()
        .map(|m| m.remove("__write_switch_marker"));
    let (tpl_st, tpl_resp): (_, ImportFlowResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flow-graph-templates/import?include_quarantine=true",
        Some(tpl_payload),
    )
    .await?;
    assert_eq!(tpl_st, StatusCode::CREATED);
    assert!(
        tpl_resp
            .quarantine
            .unreviewed_code_node_ids
            .contains(&flow_contracts::NodeId::from("code-1"))
    );
    assert!(
        tpl_resp
            .quarantine
            .requested_write_switch_node_ids
            .contains(&flow_contracts::NodeId::from("agent-1"))
    );

    daemon.shutdown().await;
    Ok(())
}

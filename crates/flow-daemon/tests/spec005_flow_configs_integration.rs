#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, ApiErrorResponse,
    CliProviderDetector, CreateAgentProfileRequest, EdgeInteraction, EdgeKind, EffortId,
    FlowConfigFileDocument, FlowEdge, FlowGraph, FlowGraphUiMeta, FlowId, FlowNode, FlowNodeUiMeta,
    FlowRoundDef, FlowTurnDef, FlowValue, GitSnapshot, HarnessDetection, HarnessId,
    HarnessRegistry, LoginState, NodeId, NodeKind, NodePosition, NodeRunStatus, OutputContract,
    OutputKind, PortId, RunDetailsResponse, RunStatus, StartRunResponse, StepId, ToolPermissions,
    UpdateAgentProfileRequest, ValidationError, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    flow_configs::{FLOW_TEMPLATES_SUBDIR, flow_config_path, flow_template_config_path},
    start_daemon_with_detector,
};
use flow_harnesses::DefaultHarnessRegistry;
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 16 * 1024 * 1024;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeCliDetector {
    bin_dir: PathBuf,
}

#[async_trait]
impl CliProviderDetector for FakeCliDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        DefaultHarnessRegistry::default()
            .descriptors()
            .into_iter()
            .map(|desc| {
                let ext = if cfg!(windows) { ".cmd" } else { "" };
                let bin_path = self.bin_dir.join(format!("{}{ext}", desc.binary_name));
                HarnessDetection {
                    harness_id: desc.harness_id,
                    installed: true,
                    version: Some("1.0.0-fake".to_owned()),
                    resolved_path: Some(bin_path),
                    login: LoginState::Unknown,
                    checked_versions: None,
                    checked_version_notice: None,
                }
            })
            .collect()
    }
}

fn install_fake_cli_shims(bin_dir: &Path) -> TestResult {
    std::fs::create_dir_all(bin_dir)?;
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture =
        std::fs::canonicalize(manifest_dir.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let fixture_str = fixture.to_string_lossy();
    for desc in DefaultHarnessRegistry::default().descriptors() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let shim_path = bin_dir.join(&desc.binary_name);
            let script = format!(
                "#!/usr/bin/env sh\nexec node '{fixture_str}' --provider '{}' \"$@\"\n",
                desc.binary_name
            );
            std::fs::write(&shim_path, script)?;
            std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755))?;
        }
        #[cfg(windows)]
        {
            let shim_path = bin_dir.join(format!("{}.cmd", desc.binary_name));
            let script = format!(
                "@node \"{fixture_str}\" --provider {} %*\r\n",
                desc.binary_name
            );
            std::fs::write(&shim_path, script)?;
        }
    }
    Ok(())
}

async fn start_spec005_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    let bin_dir = data_dir.join("fake-cli-bin");
    install_fake_cli_shims(&bin_dir)?;
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            static_dir: None,
            allowed_origins: Vec::new(),
            plugin_clone_dir: std::env::temp_dir(),
            git_config_global: support::test_git_config(),
        }),
        Arc::new(FakeCliDetector { bin_dir }),
    )
    .await?;
    let (seed_status, _): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::POST, "/api/agents/seed-defaults", None).await?;
    assert_eq!(seed_status, StatusCode::OK);
    Ok(daemon)
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let request = match body {
        Some(payload) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            builder.body(Body::from(serde_json::to_vec(&payload)?))?
        }
        None => builder.body(Body::empty())?,
    };
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), MAX_TEST_BODY_BYTES).await?;
    Ok((status, bytes.to_vec()))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, bytes) = send_raw(daemon, method, uri, body).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to decode JSON response ({status}): {err}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

#[tokio::test]
async fn flow_graph_templates_seed_json_files_with_start_end_rounds_and_turns() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;

    let (status, templates): (_, Vec<FlowGraph>) =
        send_json(&daemon, Method::GET, "/api/flow-graph-templates", None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(templates.len(), 18);

    let templates_dir = data_dir.path().join(FLOW_TEMPLATES_SUBDIR);
    assert!(templates_dir.join(".seeded").exists());

    for template in &templates {
        assert!(
            flow_template_config_path(data_dir.path(), &template.id).exists(),
            "expected config file on disk for template '{}'",
            template.id
        );
        assert!(
            template
                .nodes
                .iter()
                .any(|node| matches!(node.kind, NodeKind::Start {})),
            "template '{}' must include NodeKind::Start",
            template.id
        );
        assert!(
            template
                .nodes
                .iter()
                .any(|node| matches!(node.kind, NodeKind::End {})),
            "template '{}' must include NodeKind::End",
            template.id
        );

        let ui_meta = template
            .ui_meta
            .as_ref()
            .ok_or("template ui_meta must be set")?;
        assert!(ui_meta.is_template);
        assert!(!ui_meta.turns.is_empty());
        assert!(
            ui_meta
                .rounds
                .as_ref()
                .is_none_or(|rounds| rounds.is_empty()),
            "template '{}' outer flow is a Step DAG with empty outer rounds",
            template.id
        );
        for turn in &ui_meta.turns {
            assert!(
                turn.output_name
                    .as_deref()
                    .is_some_and(|name| !name.trim().is_empty()),
                "template '{}' step '{}' must declare output_name",
                template.id,
                turn.id
            );
            assert!(
                turn.output_kind.is_some(),
                "template '{}' step '{}' must declare output_kind",
                template.id,
                turn.id
            );
        }
        assert_eq!(ui_meta.engine_class.as_deref(), Some("TurnRoundFlowEngine"));
    }

    let (doc_status, doc): (_, FlowConfigFileDocument) = send_json(
        &daemon,
        Method::GET,
        "/api/flow-graph-templates/tpl_software_factory/config-file",
        None,
    )
    .await?;
    assert_eq!(doc_status, StatusCode::OK);
    assert!(doc.is_template);
    assert_eq!(doc.engine_class, "TurnRoundFlowEngine");
    assert_eq!(doc.file_path, "flow-templates/tpl_software_factory.json");
    assert_eq!(doc.config.schema_version, 1);
    assert_eq!(doc.config.rounds.len(), 0);
    assert_eq!(doc.config.turns.len(), 5);
    assert_eq!(doc.config.turns[0].output_name.as_deref(), Some("spec"));
    // Spec runs PM then Architect once each, checked by its QA node and locked.
    assert_eq!(doc.config.turns[0].conversation_turns, None);
    assert_eq!(
        doc.config.turns[0].check_by.as_ref().map(|n| n.as_str()),
        Some("agent-qa-spec")
    );
    assert_eq!(doc.config.turns[1].output_name.as_deref(), Some("cards"));
    assert_eq!(doc.config.loops.len(), 2);
    assert_eq!(doc.config.loops[0].node_id.as_str(), "dev-loop");
    assert_eq!(doc.config.loops[1].node_id.as_str(), "int-loop");
    assert!(!doc.config.agents.is_empty());
    assert!(!doc.config.connections.is_empty());

    // A step's conversation turns reach the config file: a flow saved from the template with
    // a four-turn Spec conversation.
    let mut talking = templates
        .iter()
        .find(|t| t.id.as_str() == "tpl_software_factory")
        .ok_or("missing tpl_software_factory template")?
        .clone();
    talking.id = FlowId::from("flw_talking_spec");
    let meta = talking.ui_meta.as_mut().ok_or("template ui_meta")?;
    meta.is_template = false;
    meta.config_file_path = None;
    meta.turns
        .first_mut()
        .ok_or("template has no step")?
        .conversation_turns = Some(4);
    let (put_status, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_talking_spec",
        Some(serde_json::to_value(&talking)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);
    let (talk_status, talk_doc): (_, FlowConfigFileDocument) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_talking_spec/config-file",
        None,
    )
    .await?;
    assert_eq!(talk_status, StatusCode::OK);
    assert_eq!(talk_doc.config.turns[0].conversation_turns, Some(4));

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn duplicate_and_delete_flow_template_persists_on_disk_and_stays_deleted() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;

    let (dup_status, duplicated): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flow-graph-templates/tpl_software_factory/duplicate",
        None,
    )
    .await?;
    assert_eq!(dup_status, StatusCode::CREATED);
    assert_ne!(duplicated.id, FlowId::from("tpl_software_factory"));
    assert_eq!(duplicated.name, "Standard product team Copy");
    assert!(flow_template_config_path(data_dir.path(), &duplicated.id).exists());

    let (list_status, all_templates): (_, Vec<FlowGraph>) =
        send_json(&daemon, Method::GET, "/api/flow-graph-templates", None).await?;
    assert_eq!(list_status, StatusCode::OK);
    assert_eq!(all_templates.len(), 19);
    assert!(all_templates.iter().any(|t| t.id == duplicated.id));

    // Delete the duplicated template and verify it stays deleted across subsequent GETs.
    let (del_status, _): (_, Vec<u8>) = send_raw(
        &daemon,
        Method::DELETE,
        &format!("/api/flow-graph-templates/{}", duplicated.id),
        None,
    )
    .await?;
    assert_eq!(del_status, StatusCode::NO_CONTENT);
    assert!(!flow_template_config_path(data_dir.path(), &duplicated.id).exists());

    // Delete a built-in template too; .seeded prevents re-creation.
    let (del_builtin_status, _): (_, Vec<u8>) = send_raw(
        &daemon,
        Method::DELETE,
        "/api/flow-graph-templates/tpl_direct_cli_harness",
        None,
    )
    .await?;
    assert_eq!(del_builtin_status, StatusCode::NO_CONTENT);

    let (after_del_status, remaining): (_, Vec<FlowGraph>) =
        send_json(&daemon, Method::GET, "/api/flow-graph-templates", None).await?;
    assert_eq!(after_del_status, StatusCode::OK);
    assert_eq!(remaining.len(), 17);
    assert!(!remaining.iter().any(|t| t.id == duplicated.id));
    assert!(
        !remaining
            .iter()
            .any(|t| t.id.as_str() == "tpl_direct_cli_harness")
    );

    let (missing_doc_status, _): (_, Vec<u8>) = send_raw(
        &daemon,
        Method::GET,
        "/api/flow-graph-templates/tpl_direct_cli_harness/config-file",
        None,
    )
    .await?;
    assert_eq!(missing_doc_status, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn created_flow_config_file_duplicate_delete_and_start_harness_end_execution() -> TestResult {
    let data_dir = TempDir::new()?;
    let workspace_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;

    let start_kind = NodeKind::Start {};
    let (s_in, s_out) = default_ports_for_kind(&start_kind);
    let ws_kind = NodeKind::Input {
        value: FlowValue::Workspace(GitSnapshot {
            repo_root: workspace_dir.path().to_path_buf(),
            commit_sha: String::new(),
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        }),
    };
    let (w_in, w_out) = default_ports_for_kind(&ws_kind);
    let text_kind = NodeKind::Input {
        value: FlowValue::Text("UPSTREAM_STEP_INPUT_PAYLOAD".to_owned()),
    };
    let (t_in, t_out) = default_ports_for_kind(&text_kind);
    let harness_kind = NodeKind::Agent {
        agent_id: Some(AgentId::new("agt_cli_claude")),
        overrides: Some(AgentOverride {
            main_prompt: Some("Execute Start -> Agent -> End".to_owned()),
            ..Default::default()
        }),
        output_globs: vec!["agent-output.md".to_owned()],
        required_output: None,
    };
    let (h_in, h_out) = default_ports_for_kind(&harness_kind);
    let end_kind = NodeKind::End {};
    let (e_in, e_out) = default_ports_for_kind(&end_kind);

    let flow = FlowGraph {
        id: FlowId::from("flw_start_agent_end"),
        name: "Start Agent End Flow".to_owned(),
        description: "End-to-end Start -> Harness -> End verification".to_owned(),
        nodes: vec![
            FlowNode {
                id: NodeId::from("node_start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 40.0, y: 200.0 },
                kind: start_kind,
                inputs: s_in,
                outputs: s_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("input_workspace"),
                label: "Workspace".to_owned(),
                position: NodePosition { x: 180.0, y: 80.0 },
                kind: ws_kind,
                inputs: w_in,
                outputs: w_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("input_brief"),
                label: "Brief".to_owned(),
                position: NodePosition { x: 180.0, y: 260.0 },
                kind: text_kind,
                inputs: t_in,
                outputs: t_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("node_worker"),
                label: "Worker".to_owned(),
                position: NodePosition { x: 340.0, y: 200.0 },
                kind: harness_kind,
                inputs: h_in,
                outputs: h_out,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: Some(StepId::from("turn_exec")),
                    round_id: Some("round_1".to_owned()),
                    ..Default::default()
                }),
            },
            FlowNode {
                id: NodeId::from("node_end"),
                label: "End".to_owned(),
                position: NodePosition { x: 640.0, y: 200.0 },
                kind: end_kind,
                inputs: e_in,
                outputs: e_out,
                ui_meta: None,
            },
        ],
        edges: vec![FlowEdge {
            id: "e_brief_worker".to_owned(),
            source_node: NodeId::from("input_brief"),
            source_port: PortId::from(ports::INPUT_OUT),
            target_node: NodeId::from("node_worker"),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::OutputHandoff),
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: Some(FlowGraphUiMeta {
            default_yolo: None,
            unapproved_write_switch_node_ids: None,
            turns: vec![FlowTurnDef {
                wait_for_me: None,
                segment: None,
                after_cadence: None,
                inputs: None,
                allow_subflow: None,
                allow_off_round_consults: None,
                question_policy: None,
                id: StepId::from("turn_exec"),
                order_index: 0,
                title: "Execute".to_owned(),
                description: "Run worker".to_owned(),
                output_name: Some("worker_output".to_owned()),
                output_kind: Some(OutputKind::Text),
                conversation_turns: None,
                gate: None,
                requires: None,
                app_tools: None,
                optional: None,
                parallel_fan_out: None,
                conversations_allowed: None,
                skippable_when: None,
                step_mode: None,
                prerequisite_outputs: None,
                max_parallel_cards: None,
                check_by: None,
                max_check_retries: None,
                protected_documents: None,
                forbid_protected_doc_edits: None,
            }],
            is_template: false,
            template_badge: None,
            rounds: Some(vec![FlowRoundDef {
                id: "round_1".to_owned(),
                order_index: 0,
                short_label: "R1".to_owned(),
                title: "Main Round".to_owned(),
                turn_ids: vec![StepId::from("turn_exec")],
                auto_advance: false,
            }]),
            active_round_id: Some("round_1".to_owned()),
            engine_class: Some("TurnRoundFlowEngine".to_owned()),
            config_file_path: Some("flows/flw_start_agent_end.json".to_owned()),
            talk_lines: None,
            prerequisites: None,
            sort_index: None,
            default_pins: None,
            default_responder_agent_id: None,
            question_policy: None,
            max_questions_per_asking: None,
            repeat: None,
            interface: None,
            archived_at_utc_ms: None,
            given: None,
            deleted_at_utc_ms: None,
        }),
    };

    let (put_status, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_start_agent_end",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);

    let disk_path = flow_config_path(data_dir.path(), &flow.id);
    assert!(disk_path.exists());

    let (cfg_status, cfg_doc): (_, FlowConfigFileDocument) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_start_agent_end/config-file",
        None,
    )
    .await?;
    assert_eq!(cfg_status, StatusCode::OK);
    assert!(!cfg_doc.is_template);
    assert_eq!(cfg_doc.engine_class, "TurnRoundFlowEngine");
    assert_eq!(cfg_doc.file_path, "flows/flw_start_agent_end.json");
    assert_eq!(cfg_doc.config.agents.len(), 1);
    assert_eq!(cfg_doc.config.turns.len(), 1);
    assert_eq!(cfg_doc.config.rounds.len(), 1);
    assert_eq!(cfg_doc.config.inputs.len(), 2);
    assert_eq!(cfg_doc.config.connections.len(), 1);

    // Run Start -> Harness (with non-executable End node) end-to-end and verify Start + Worker succeed and End is not executed.
    let (run_status, started): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_start_agent_end/runs",
        None,
    )
    .await?;
    assert_eq!(run_status, StatusCode::ACCEPTED);

    let deadline = Instant::now() + Duration::from_secs(10);
    let final_details = loop {
        let (details_status, details): (_, RunDetailsResponse) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", started.run_id),
            None,
        )
        .await?;
        assert_eq!(details_status, StatusCode::OK);
        if matches!(
            details.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            break details;
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for Start -> Harness -> End run".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    assert_eq!(final_details.summary.status, RunStatus::Succeeded);
    let worker_deliverable =
        tokio::fs::read_to_string(workspace_dir.path().join("agent-output.md")).await?;
    assert!(
        worker_deliverable.contains("Execute Start -> Agent -> End")
            && worker_deliverable.contains("UPSTREAM_STEP_INPUT_PAYLOAD"),
        "expected step task AND upstream text input in fake CLI deliverable when task has no placeholder:\n{worker_deliverable}"
    );
    for expected_node in ["node_start", "node_worker"] {
        let snap = final_details
            .nodes
            .iter()
            .find(|n| n.node_id.as_str() == expected_node)
            .ok_or_else(|| format!("missing node snapshot '{expected_node}'"))?;
        assert_eq!(snap.status, NodeRunStatus::Succeeded);
    }
    assert!(
        !final_details
            .nodes
            .iter()
            .any(|n| n.node_id.as_str() == "node_end"),
        "NodeKind::End must never be recorded as an executed node snapshot"
    );

    // Duplicate the created flow.
    let (dup_status, duplicated): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_start_agent_end/duplicate",
        None,
    )
    .await?;
    assert_eq!(dup_status, StatusCode::CREATED);
    assert_ne!(duplicated.id, flow.id);
    assert_eq!(duplicated.name, "Start Agent End Flow Copy");
    assert!(flow_config_path(data_dir.path(), &duplicated.id).exists());

    // Delete original flow and verify both SQLite row and disk JSON are removed.
    let (del_status, _): (_, Vec<u8>) = send_raw(
        &daemon,
        Method::DELETE,
        "/api/flows/flw_start_agent_end",
        None,
    )
    .await?;
    assert_eq!(del_status, StatusCode::NO_CONTENT);
    assert!(!disk_path.exists());

    let (after_get_status, _): (_, Vec<u8>) =
        send_raw(&daemon, Method::GET, "/api/flows/flw_start_agent_end", None).await?;
    assert_eq!(after_get_status, StatusCode::NOT_FOUND);

    let (after_cfg_status, _): (_, Vec<u8>) = send_raw(
        &daemon,
        Method::GET,
        "/api/flows/flw_start_agent_end/config-file",
        None,
    )
    .await?;
    assert_eq!(after_cfg_status, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}

async fn wait_for_run_completion(
    daemon: &RunningDaemon,
    run_id: &flow_contracts::RunId,
) -> TestResult<RunDetailsResponse> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, details): (_, RunDetailsResponse) =
            send_json(daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
        assert_eq!(status, StatusCode::OK);
        if matches!(
            details.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            return Ok(details);
        }
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for run {run_id}").into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn build_single_agent_test_flow(
    flow_id: &str,
    workspace_root: &Path,
    agent_id: Option<AgentId>,
    worker_label: &str,
) -> FlowGraph {
    let start_kind = NodeKind::Start {};
    let (s_in, s_out) = default_ports_for_kind(&start_kind);
    let ws_kind = NodeKind::Input {
        value: FlowValue::Workspace(GitSnapshot {
            repo_root: workspace_root.to_path_buf(),
            commit_sha: String::new(),
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        }),
    };
    let (w_in, w_out) = default_ports_for_kind(&ws_kind);
    let agent_kind = NodeKind::Agent {
        agent_id,
        overrides: None,
        output_globs: vec!["agent-output.md".to_owned()],
        required_output: None,
    };
    let (a_in, a_out) = default_ports_for_kind(&agent_kind);
    let end_kind = NodeKind::End {};
    let (e_in, e_out) = default_ports_for_kind(&end_kind);

    FlowGraph {
        id: FlowId::from(flow_id),
        name: "Agent Reference Flow".to_owned(),
        description: String::new(),
        nodes: vec![
            FlowNode {
                id: NodeId::from("node_start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 40.0, y: 200.0 },
                kind: start_kind,
                inputs: s_in,
                outputs: s_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("input_ws"),
                label: "Workspace".to_owned(),
                position: NodePosition { x: 180.0, y: 80.0 },
                kind: ws_kind,
                inputs: w_in,
                outputs: w_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("node_worker"),
                label: worker_label.to_owned(),
                position: NodePosition { x: 360.0, y: 200.0 },
                kind: agent_kind,
                inputs: a_in,
                outputs: a_out,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: Some(StepId::from("turn_1")),
                    ..Default::default()
                }),
            },
            FlowNode {
                id: NodeId::from("node_end"),
                label: "End".to_owned(),
                position: NodePosition { x: 660.0, y: 200.0 },
                kind: end_kind,
                inputs: e_in,
                outputs: e_out,
                ui_meta: None,
            },
        ],
        edges: vec![FlowEdge {
            id: "e_start_worker".to_owned(),
            source_node: NodeId::from("node_start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from("node_worker"),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::OutputHandoff),
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: Some(FlowGraphUiMeta {
            default_yolo: None,
            unapproved_write_switch_node_ids: None,
            turns: vec![FlowTurnDef {
                wait_for_me: None,
                segment: None,
                after_cadence: None,
                inputs: None,
                allow_subflow: None,
                allow_off_round_consults: None,
                question_policy: None,
                id: StepId::from("turn_1"),
                order_index: 1,
                title: "1 Execute".to_owned(),
                description: String::new(),
                output_name: Some("result".to_owned()),
                output_kind: Some(OutputKind::Text),
                conversation_turns: None,
                gate: None,
                requires: None,
                app_tools: None,
                optional: None,
                parallel_fan_out: None,
                conversations_allowed: None,
                skippable_when: None,
                step_mode: None,
                prerequisite_outputs: None,
                max_parallel_cards: None,
                check_by: None,
                max_check_retries: None,
                protected_documents: None,
                forbid_protected_doc_edits: None,
            }],
            is_template: false,
            template_badge: None,
            rounds: Some(Vec::new()),
            active_round_id: None,
            engine_class: Some("TurnRoundFlowEngine".to_owned()),
            config_file_path: Some(format!("flows/{flow_id}.json")),
            talk_lines: None,
            prerequisites: None,
            sort_index: None,
            default_pins: None,
            default_responder_agent_id: None,
            question_policy: None,
            max_questions_per_asking: None,
            repeat: None,
            interface: None,
            archived_at_utc_ms: None,
            given: None,
            deleted_at_utc_ms: None,
        }),
    }
}

#[tokio::test]
async fn direct_flow_run_binds_agent_node_and_editing_agent_prompt_updates_next_run() -> TestResult
{
    let data_dir = TempDir::new()?;
    let workspace_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;

    let create_req = CreateAgentProfileRequest {
        project_id: None,
        name: "Promptable Reviewer".to_owned(),
        role: "Reviewer".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: "claude-sonnet-4-6".to_owned(),
            effort: Some(EffortId::new("medium")),
            system_prompt: "Audit carefully.".to_owned(),
            main_prompt: "FIRST_RUN_PROMPT_V1".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Text {
            expected_files: vec!["agent-output.md".to_owned()],
        },
        budgets: flow_contracts::InvocationBudgets {
            timeout_secs: std::num::NonZeroU32::new(60).unwrap_or(std::num::NonZeroU32::MIN),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let (create_status, agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(&create_req)?),
    )
    .await?;
    assert_eq!(create_status, StatusCode::CREATED);

    let flow = build_single_agent_test_flow(
        "flw_agent_ref_live",
        workspace_dir.path(),
        Some(agent.id.clone()),
        "Promptable Reviewer",
    );
    let (put_status, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_agent_ref_live",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);

    // Run 1: executes fake CLI with the agent's initial main_prompt.
    let (run1_status, run1): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_agent_ref_live/runs",
        None,
    )
    .await?;
    assert_eq!(run1_status, StatusCode::ACCEPTED);
    let details1 = wait_for_run_completion(&daemon, &run1.run_id).await?;
    assert_eq!(details1.summary.status, RunStatus::Succeeded);
    let output1 = tokio::fs::read_to_string(workspace_dir.path().join("agent-output.md")).await?;
    assert!(
        output1.contains("FIRST_RUN_PROMPT_V1"),
        "expected initial agent prompt in fake CLI output, got:\n{output1}"
    );

    // Edit agent's main_prompt without touching the saved flow.
    let update_req = UpdateAgentProfileRequest {
        name: agent.name.clone(),
        role: agent.role.clone(),
        avatar_cas_hash: agent.avatar_cas_hash.clone(),
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: "claude-sonnet-4-6".to_owned(),
            effort: Some(EffortId::new("medium")),
            system_prompt: "Audit carefully.".to_owned(),
            main_prompt: "UPDATED_AGENT_PROMPT_V2".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: agent.output_contract.clone(),
        budgets: agent.budgets.clone(),
        ui_meta: agent.ui_meta.clone(),
        loop_guard: None,
        origin: None,
    };
    let (upd_status, _): (_, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/agents/{}", agent.id),
        Some(serde_json::to_value(&update_req)?),
    )
    .await?;
    assert_eq!(upd_status, StatusCode::OK);

    // Run 2: next direct run picks up the edited agent definition automatically.
    let (run2_status, run2): (_, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_agent_ref_live/runs",
        None,
    )
    .await?;
    assert_eq!(run2_status, StatusCode::ACCEPTED);
    let details2 = wait_for_run_completion(&daemon, &run2.run_id).await?;
    assert_eq!(details2.summary.status, RunStatus::Succeeded);
    let output2 = tokio::fs::read_to_string(workspace_dir.path().join("agent-output.md")).await?;
    assert!(
        output2.contains("UPDATED_AGENT_PROMPT_V2"),
        "expected updated agent prompt in second run output, got:\n{output2}"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn direct_flow_run_with_unchosen_agent_returns_422_naming_node() -> TestResult {
    let data_dir = TempDir::new()?;
    let workspace_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;

    // Saving a draft flow with an unchosen agent succeeds.
    let draft_flow = build_single_agent_test_flow(
        "flw_draft_unchosen",
        workspace_dir.path(),
        None,
        "Architecture Slot",
    );
    let (put_status, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_draft_unchosen",
        Some(serde_json::to_value(&draft_flow)?),
    )
    .await?;
    assert_eq!(put_status, StatusCode::OK);

    // Starting a run fails validation with 422 naming the node before anything spawns.
    let (run_status, err): (_, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_draft_unchosen/runs",
        None,
    )
    .await?;
    assert_eq!(run_status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        err.validation_errors,
        vec![ValidationError::AgentNotChosen {
            node_id: NodeId::from("node_worker"),
        }]
    );
    assert!(
        err.message.contains("node_worker"),
        "expected 422 message naming node_worker, got: {}",
        err.message
    );

    daemon.shutdown().await;
    Ok(())
}

/// A canvas save (graph PUT) over a flow file keeps the settings the graph does not carry
/// (rounds cap, delivery, commit author) and takes the YOLO switches from the graph.
#[tokio::test]
async fn canvas_save_keeps_the_flow_files_settings_and_takes_yolo_from_the_graph() -> TestResult {
    use flow_contracts::{FlowConfigFile, FlowEngineBackend as _, FlowSettings};

    let data_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;
    let file: FlowConfigFile = serde_json::from_value(serde_json::json!({
        "schema_version": 1, "flow_id": "flw_settings", "name": "Settings", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "node_start", "label": "Start", "position": {"x": 0.0, "y": 0.0}},
        "end_node": {"node_id": "node_end", "label": "End", "position": {"x": 600.0, "y": 0.0}},
        "turns": [{"id": "turn_exec", "order_index": 0, "title": "Execute", "description": ""}],
        "inputs": [], "loops": [], "connections": [],
        "agents": [{"node_id": "node_worker", "label": "Worker", "agent_id": "agt_cli_claude",
            "turn_id": "turn_exec", "position": {"x": 300.0, "y": 0.0}}],
        "settings": {"auto_resolve_gates": ["approve_card"], "auto_answer_questions": true,
            "max_rounds": 3, "delivery_policy": "Manual", "commit_author_mode": "UseGitConfig"}
    }))?;
    let path = flow_config_path(data_dir.path(), &file.flow_id);
    std::fs::create_dir_all(path.parent().ok_or("flows dir")?)?;
    std::fs::write(&path, serde_json::to_string_pretty(&file)?)?;

    // The canvas turns off "agents answer questions" and keeps the auto-approved gates.
    let mut graph =
        serde_json::to_value(flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&file)?)?;
    graph["ui_meta"]["default_yolo"] = serde_json::json!({"auto_resolve_gates": ["approve_card"]});
    let (status, _) =
        send_raw(&daemon, Method::PUT, "/api/flows/flw_settings", Some(graph)).await?;
    assert_eq!(status, StatusCode::OK);

    let saved: FlowConfigFile = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
    let expected: FlowSettings = serde_json::from_value(serde_json::json!({
        "auto_resolve_gates": ["approve_card"],
        "max_rounds": 3, "delivery_policy": "Manual", "commit_author_mode": "UseGitConfig"
    }))?;
    assert_eq!(saved.settings, Some(expected));
    daemon.shutdown().await;
    Ok(())
}

/// Importing a flow file keeps all its settings, and duplicating the flow copies them.
#[tokio::test]
async fn import_and_duplicate_keep_every_flow_setting() -> TestResult {
    use flow_contracts::FlowConfigFile;

    let data_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;
    let settings = serde_json::json!({"auto_resolve_gates": ["approve_card"],
        "max_rounds": 4, "delivery_policy": "AfterFinalTurn", "commit_author_mode": "KeepAgentName"});
    let file = serde_json::json!({
        "schema_version": 1, "flow_id": "flw_imported", "name": "Imported", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "node_start", "label": "Start", "position": {"x": 0.0, "y": 0.0}},
        "end_node": {"node_id": "node_end", "label": "End", "position": {"x": 600.0, "y": 0.0}},
        "turns": [{"id": "turn_exec", "order_index": 1, "title": "Execute", "description": ""}],
        "inputs": [], "loops": [], "connections": [],
        "agents": [{"node_id": "node_worker", "label": "Worker", "agent_id": "agt_cli_claude",
            "turn_id": "turn_exec", "position": {"x": 300.0, "y": 0.0}}],
        "settings": settings
    });
    let (status, imported): (_, FlowGraph) =
        send_json(&daemon, Method::POST, "/api/flows/import", Some(file)).await?;
    assert_eq!(status, StatusCode::CREATED);
    let (status, copy): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/flows/{}/duplicate", imported.id),
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    for id in [&imported.id, &copy.id] {
        let path = flow_config_path(data_dir.path(), id);
        let saved: FlowConfigFile = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        assert_eq!(
            serde_json::to_value(&saved.settings)?,
            settings,
            "flow {id}"
        );
    }
    daemon.shutdown().await;
    Ok(())
}

/// A small flow file with `settings`, for the settings tests below.
fn settings_flow_file(flow_id: &str, settings: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "schema_version": 1, "flow_id": flow_id, "name": flow_id, "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "node_start", "label": "Start", "position": {"x": 0.0, "y": 0.0}},
        "end_node": {"node_id": "node_end", "label": "End", "position": {"x": 600.0, "y": 0.0}},
        "turns": [{"id": "turn_exec", "order_index": 1, "title": "Execute", "description": ""}],
        "inputs": [], "loops": [], "connections": [],
        "agents": [{"node_id": "node_worker", "label": "Worker", "agent_id": "agt_cli_claude",
            "turn_id": "turn_exec", "position": {"x": 300.0, "y": 0.0}}],
        "settings": settings
    })
}

fn saved_settings(data_dir: &Path, id: &FlowId) -> TestResult<serde_json::Value> {
    let text = std::fs::read_to_string(flow_config_path(data_dir, id))?;
    let file: serde_json::Value = serde_json::from_str(&text)?;
    Ok(file
        .get("settings")
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}

/// Restoring a version brings back all its settings as the version had them, not the YOLO
/// part of the version mixed with the settings the file has today.
#[tokio::test]
async fn restoring_a_flow_version_brings_back_every_setting_it_had() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;
    let first = serde_json::json!({"auto_resolve_gates": ["approve_card"],
        "max_rounds": 4, "delivery_policy": "AfterFinalTurn", "commit_author_mode": "KeepAgentName"});
    let (status, imported): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(settings_flow_file("flw_restore", &first)),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);

    // The file is edited to other settings, then the canvas saves over it: a second version.
    let later = serde_json::json!({"auto_answer_questions": true,
        "max_rounds": 9, "delivery_policy": "Manual", "commit_author_mode": "UseGitConfig"});
    let path = flow_config_path(data_dir.path(), &imported.id);
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&settings_flow_file("flw_restore", &later))?,
    )?;
    let mut graph = serde_json::to_value(&imported)?;
    graph["ui_meta"]["default_yolo"] = serde_json::json!({"auto_answer_questions": true});
    let (status, _) = send_raw(&daemon, Method::PUT, "/api/flows/flw_restore", Some(graph)).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved_settings(data_dir.path(), &imported.id)?, later);

    let (status, _) = send_raw(
        &daemon,
        Method::POST,
        "/api/flows/flw_restore/versions/1/restore",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved_settings(data_dir.path(), &imported.id)?, first);
    daemon.shutdown().await;
    Ok(())
}

/// The appetite policy and the definition version travel with the flow file like its settings:
/// an import takes the imported file's, a canvas save keeps the stored file's, a duplicate copies
/// the source's and a restored version brings back the one it had. `update_available_version` is
/// never written to the file.
#[tokio::test]
async fn the_appetite_policy_survives_every_flow_write() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;
    let policy = serde_json::json!([{"small_minutes": 20, "medium_minutes": 90,
        "large_minutes": 480, "overflow_ratio": 1.25}, 2]);
    let later = serde_json::json!([{"small_minutes": 30, "medium_minutes": 120,
        "large_minutes": 600, "overflow_ratio": 2.0}, 3]);
    // The appetite policy and the definition version of the stored file.
    let saved_appetite = |id: &FlowId| -> TestResult<serde_json::Value> {
        let text = std::fs::read_to_string(flow_config_path(data_dir.path(), id))?;
        let file: serde_json::Value = serde_json::from_str(&text)?;
        assert_eq!(file.get("update_available_version"), None, "{text}");
        let field = |key: &str| file.get(key).cloned().unwrap_or_default();
        Ok(serde_json::json!([
            field("appetite"),
            field("definition_version")
        ]))
    };
    let mut file = settings_flow_file("flw_appetite", &serde_json::json!({"max_rounds": 2}));
    file["appetite"] = policy[0].clone();
    file["definition_version"] = policy[1].clone();
    file["update_available_version"] = serde_json::json!(9);

    let (status, imported): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(file.clone()),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let mut checks = vec![("import", saved_appetite(&imported.id)?, policy.clone())];

    let graph = serde_json::to_value(&imported)?;
    let (status, _) = send_raw(
        &daemon,
        Method::PUT,
        "/api/flows/flw_appetite",
        Some(graph.clone()),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    checks.push(("graph save", saved_appetite(&imported.id)?, policy.clone()));

    let (status, copy): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_appetite/duplicate",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    checks.push(("duplicate", saved_appetite(&copy.id)?, policy.clone()));

    // The file gets another policy, a canvas save keeps it; then version 1 comes back.
    file["appetite"] = later[0].clone();
    file["definition_version"] = later[1].clone();
    let path = flow_config_path(data_dir.path(), &imported.id);
    std::fs::write(&path, serde_json::to_string_pretty(&file)?)?;
    let (status, _) =
        send_raw(&daemon, Method::PUT, "/api/flows/flw_appetite", Some(graph)).await?;
    assert_eq!(status, StatusCode::OK);
    checks.push((
        "graph save over an edited file",
        saved_appetite(&imported.id)?,
        later,
    ));
    let (status, _) = send_raw(
        &daemon,
        Method::POST,
        "/api/flows/flw_appetite/versions/1/restore",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    checks.push(("version restore", saved_appetite(&imported.id)?, policy));

    for (write, saved, want) in checks {
        assert_eq!(saved, want, "{write}");
    }
    daemon.shutdown().await;
    Ok(())
}

/// A flow made from a template keeps every setting of the template, not only its YOLO part.
#[tokio::test]
async fn instantiating_a_template_keeps_every_setting_of_the_template() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = start_spec005_daemon(data_dir.path()).await?;
    let settings = serde_json::json!({"auto_resolve_gates": ["approve_output"],
        "max_rounds": 5, "delivery_policy": "Manual", "commit_author_mode": "UseGitConfig"});
    let shipped =
        flow_template_config_path(data_dir.path(), &FlowId::from("tpl_direct_cli_harness"));
    let mut template: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(shipped)?)?;
    template["flow_id"] = serde_json::json!("tpl_settings");
    template["settings"] = settings.clone();
    template["definition_version"] = serde_json::json!(4);
    std::fs::write(
        flow_template_config_path(data_dir.path(), &FlowId::from("tpl_settings")),
        serde_json::to_string_pretty(&template)?,
    )?;

    let (status, created): (_, serde_json::Value) = send_json(
        &daemon,
        Method::POST,
        "/api/flow-graph-templates/tpl_settings/instantiate",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let flow_id = created["flow"]["id"].as_str().ok_or("flow id")?;
    assert_eq!(
        saved_settings(data_dir.path(), &FlowId::from(flow_id))?,
        settings
    );
    let path = flow_config_path(data_dir.path(), &FlowId::from(flow_id));
    let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    assert_eq!(file["definition_version"], serde_json::json!(4));
    daemon.shutdown().await;
    Ok(())
}

/// A row indexed before graphs carried the default YOLO switches gets them from its file at the
/// next start, so the next canvas save keeps the file's YOLO settings.
#[tokio::test]
async fn an_index_row_from_before_default_yolo_gets_it_at_start() -> TestResult {
    let data_dir = TempDir::new()?;
    let settings = serde_json::json!({"auto_resolve_gates": ["approve_card"], "max_rounds": 2});
    let daemon = start_spec005_daemon(data_dir.path()).await?;
    let (status, imported): (_, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/import",
        Some(settings_flow_file("flw_stale", &settings)),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);

    // What an older daemon left: the row without the YOLO switches, hashed from the bare file.
    let file_text = std::fs::read_to_string(flow_config_path(data_dir.path(), &imported.id))?;
    let mut stale = imported.clone();
    if let Some(meta) = stale.ui_meta.as_mut() {
        meta.default_yolo = None;
    }
    sqlx::query("UPDATE flows SET graph_json = ?1, content_hash = ?2 WHERE id = 'flw_stale'")
        .bind(serde_json::to_string(&stale)?)
        .bind(flow_daemon::definitions::content_hash(&file_text))
        .execute(daemon.state().db.pool())
        .await?;
    daemon.shutdown().await;

    let daemon = start_spec005_daemon(data_dir.path()).await?;
    let (status, graph): (_, FlowGraph) =
        send_json(&daemon, Method::GET, "/api/flows/flw_stale", None).await?;
    assert_eq!(status, StatusCode::OK);
    let yolo = graph.ui_meta.as_ref().and_then(|m| m.default_yolo.clone());
    assert_eq!(
        serde_json::to_value(yolo)?,
        serde_json::json!({"auto_resolve_gates": ["approve_card"]})
    );
    let (status, _) = send_raw(
        &daemon,
        Method::PUT,
        "/api/flows/flw_stale",
        Some(serde_json::to_value(&graph)?),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved_settings(data_dir.path(), &imported.id)?, settings);
    daemon.shutdown().await;
    Ok(())
}

/// The shipped team template carries the Breaker off by default, between the developers and QA
/// in the Card Rounds loop: their workspace reaches it, and its workspace and its report reach
/// QA. Off, it is a clean bypass: the developers' work reaches QA exactly as it did before the
/// Breaker was added, and nothing reaches the port its report was handed on.
#[test]
fn the_team_templates_breaker_is_off_by_default_and_a_clean_bypass() -> TestResult {
    use flow_contracts::{DisabledImpactSeverity, FlowConfigFile, FlowEngineBackend};
    use flow_engine::{
        TurnRoundFlowEngine, bypass_disabled_nodes, predict_disabled_node_effects, validate_flow,
    };
    use std::collections::BTreeSet;

    let text = include_str!("../../../definitions/flows/tpl_software_factory.json");
    let cfg: FlowConfigFile = serde_json::from_str(text)?;
    let breaker = (cfg.agents.iter())
        .find(|a| a.node_id.as_str() == "agent-breaker")
        .ok_or("no Breaker node")?;
    assert_eq!(
        breaker.agent_id.as_ref().map(|id| id.as_str()),
        Some("agt_starter_breaker")
    );
    assert_eq!(breaker.enabled, Some(false));
    assert_eq!(
        breaker.parent_loop_id.as_ref().map(NodeId::as_str),
        Some("dev-loop")
    );
    let dev_loop = (cfg.loops.iter())
        .find(|l| l.node_id.as_str() == "dev-loop")
        .ok_or("no dev-loop")?;
    let members: Vec<&str> = dev_loop
        .member_node_ids
        .iter()
        .map(NodeId::as_str)
        .collect();
    assert_eq!(
        members,
        [
            "agent-backend-dev",
            "agent-frontend-dev",
            "agent-breaker",
            "agent-qa"
        ]
    );
    let links: Vec<(&str, &str, &str, &str)> = (cfg.connections.iter())
        .filter(|c| c.from_node == breaker.node_id || c.to_node == breaker.node_id)
        .map(|c| {
            assert_eq!(c.handoff_mode, None, "{}", c.id);
            let ends = (c.from_node.as_str(), c.from_port.as_str());
            (ends.0, ends.1, c.to_node.as_str(), c.to_port.as_str())
        })
        .collect();
    assert_eq!(
        links,
        [
            (
                "agent-backend-dev",
                "workspace",
                "agent-breaker",
                "workspace"
            ),
            (
                "agent-frontend-dev",
                "workspace",
                "agent-breaker",
                "workspace"
            ),
            ("agent-breaker", "workspace", "agent-qa", "workspace"),
            ("agent-breaker", "text", "agent-qa", "feedback"),
        ]
    );

    let graph = TurnRoundFlowEngine
        .compile_config_to_graph(&cfg)
        .map_err(|e| format!("{e:?}"))?;
    validate_flow(&graph).map_err(|e| format!("{e:?}"))?;
    let off = BTreeSet::from([breaker.node_id.clone()]);
    let effects = predict_disabled_node_effects(&graph, &off);
    assert_eq!(effects.len(), 1);
    assert!(
        effects
            .iter()
            .all(|e| e.severity != DisabledImpactSeverity::BreaksFlow
                && e.validation_errors.is_empty()),
        "{effects:?}"
    );

    let run = bypass_disabled_nodes(&graph, &BTreeSet::new());
    assert!(run.nodes.iter().all(|n| n.id != breaker.node_id));
    let into_qa: Vec<(&str, &str, &str)> = (run.edges.iter())
        .filter(|e| e.target_node.as_str() == "agent-qa" && e.kind == EdgeKind::Forward)
        .filter(|e| e.interaction != Some(EdgeInteraction::Conversation))
        .map(|e| {
            let (src, port) = (e.source_node.as_str(), e.source_port.as_str());
            (src, port, e.target_port.as_str())
        })
        .collect();
    assert_eq!(
        into_qa,
        [
            ("agent-backend-dev", "workspace", "workspace"),
            ("agent-frontend-dev", "workspace", "workspace"),
            ("agent-backend-dev", "text", "prompt"),
            ("agent-frontend-dev", "text", "prompt"),
        ]
    );
    Ok(())
}

/// Turning a card owner of the game template off leaves its cards with the owners they had
/// before values were passed on by port type: the agent the off owner handed on to takes them.
/// Game Dev off: a card with no tag or tagged `game` goes to QA. An art sub-flow off: its tags
/// go to QA. The router's value reaches QA only on a port that takes it.
#[test]
fn a_game_card_owner_turned_off_hands_its_cards_on_as_before() -> TestResult {
    use flow_contracts::{FlowConfigFile, FlowEngineBackend, PortDataType};
    use flow_engine::{
        TurnRoundFlowEngine, bypass_disabled_nodes, session_engine::routing::available_routes,
    };
    use std::collections::BTreeSet;

    let text = include_str!("../../../definitions/flows/tpl_game_dev.json");
    let cfg: FlowConfigFile = serde_json::from_str(text)?;
    let graph = TurnRoundFlowEngine
        .compile_config_to_graph(&cfg)
        .map_err(|e| format!("{e:?}"))?;
    let build = [StepId::from("turn_2_build")];
    let routes = |off: &[&str]| -> Vec<(Option<String>, String)> {
        let off: BTreeSet<NodeId> = off.iter().map(|n| NodeId::from(*n)).collect();
        let run = bypass_disabled_nodes(&graph, &off);
        for e in (run.edges.iter()).filter(|e| e.source_node.as_str() == "build-router") {
            let target = run.nodes.iter().find(|n| n.id == e.target_node);
            let port = target.and_then(|n| n.inputs.iter().find(|p| p.id == e.target_port));
            assert_eq!(
                port.map(|p| p.data_type),
                Some(PortDataType::Any),
                "{}",
                e.id
            );
        }
        (available_routes(&run, &build, None).into_iter())
            .map(|r| (r.tag, r.node_id.as_str().to_owned()))
            .collect()
    };
    let owned = |pairs: &[(Option<&str>, &str)]| -> Vec<(Option<String>, String)> {
        (pairs.iter())
            .map(|(tag, node)| (tag.map(str::to_owned), (*node).to_owned()))
            .collect()
    };
    let with = |owner: &str, tags: &[Option<&str>]| {
        let base: [(Option<&str>, &str); 6] = [
            (None, "agent-game-dev"),
            (Some("code"), "flow-art-code"),
            (Some("model"), "flow-art-tool"),
            (Some("picture"), "flow-art-picture"),
            (Some("sprite"), "flow-art-tool"),
            (Some("template"), "flow-art-template"),
        ];
        let moved = base.map(|(tag, node)| (tag, if tags.contains(&tag) { owner } else { node }));
        owned(&moved)
    };
    assert_eq!(routes(&[]), with("", &[]));
    assert_eq!(routes(&["agent-game-dev"]), with("agent-qa", &[None]));
    let art: [(&str, &[Option<&str>]); 4] = [
        ("flow-art-template", &[Some("template")]),
        ("flow-art-code", &[Some("code")]),
        ("flow-art-picture", &[Some("picture")]),
        ("flow-art-tool", &[Some("model"), Some("sprite")]),
    ];
    for (node, tags) in art {
        assert_eq!(routes(&[node]), with("agent-qa", tags), "{node} off");
    }
    Ok(())
}

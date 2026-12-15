#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    EdgeInteraction, EdgeKind, FlowConfigFileDocument, FlowEdge, FlowGraph, FlowGraphUiMeta,
    FlowId, FlowNode, FlowNodeUiMeta, FlowRoundDef, FlowTurnDef, NodeId, NodeKind, NodePosition,
    NodeRunStatus, OutputKind, PortId, RunDetailsResponse, RunStatus, StartRunResponse,
    default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    flow_configs::{FLOW_TEMPLATES_SUBDIR, flow_config_path, flow_template_config_path},
    start_daemon,
};
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 16 * 1024 * 1024;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fake_harness_bin() -> TestResult<String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let script_name = if cfg!(windows) {
        "fake-harness.cmd"
    } else {
        "fake-harness"
    };
    let path = manifest_dir.join("../../tests/fixtures").join(script_name);
    let canonical = std::fs::canonicalize(&path)?;
    canonical
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| "fake-harness path is not valid UTF-8".into())
}

async fn start_spec005_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    let daemon = start_daemon(DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        max_concurrency: 4,
        static_dir: None,
        allowed_origins: Vec::new(),
    })
    .await?;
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
    assert_eq!(templates.len(), 7);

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
        assert_eq!(
            ui_meta.engine_class.as_deref(),
            Some("TurnRoundFlowEngine")
        );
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
    assert_eq!(doc.config.turns[0].conversation_turns, Some(4));
    assert_eq!(doc.config.turns[1].output_name.as_deref(), Some("cards"));
    assert_eq!(doc.config.loops.len(), 1);
    assert_eq!(doc.config.loops[0].node_id.as_str(), "dev-loop");
    assert!(!doc.config.agents.is_empty());
    assert!(!doc.config.connections.is_empty());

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
    assert_eq!(duplicated.name, "Software Factory Copy");
    assert!(flow_template_config_path(data_dir.path(), &duplicated.id).exists());

    let (list_status, all_templates): (_, Vec<FlowGraph>) =
        send_json(&daemon, Method::GET, "/api/flow-graph-templates", None).await?;
    assert_eq!(list_status, StatusCode::OK);
    assert_eq!(all_templates.len(), 8);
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
    assert_eq!(remaining.len(), 6);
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
    let fake_bin = fake_harness_bin()?;

    let start_kind = NodeKind::Start {};
    let (s_in, s_out) = default_ports_for_kind(&start_kind);
    let ws_kind = NodeKind::Input {
        value: flow_contracts::FlowValue::Workspace(flow_contracts::GitSnapshot {
            repo_root: workspace_dir.path().to_path_buf(),
            commit_sha: String::new(),
            hidden_ref: String::new(),
            diff_asset: None,
        }),
    };
    let (w_in, w_out) = default_ports_for_kind(&ws_kind);
    let harness_kind = NodeKind::Harness {
        cli_bin: fake_bin,
        args_template: vec![
            "--tokens-in".to_owned(),
            "25".to_owned(),
            "--tokens-out".to_owned(),
            "10".to_owned(),
        ],
        prompt_template: "Execute Start -> Agent -> End".to_owned(),
        output_globs: Vec::new(),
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
                id: NodeId::from("node_worker"),
                label: "Worker".to_owned(),
                position: NodePosition { x: 340.0, y: 200.0 },
                kind: harness_kind,
                inputs: h_in,
                outputs: h_out,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: Some("turn_exec".to_owned()),
                    round_id: Some("round_1".to_owned()),
                    agent_name: Some("Worker".to_owned()),
                    agent_role: Some("Executor".to_owned()),
                    agent_output_kind: Some(OutputKind::Text),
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
            id: "e_start_worker".to_owned(),
            source_node: NodeId::from("node_start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from("node_worker"),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::OutputHandoff),
        }],
        ui_meta: Some(FlowGraphUiMeta {
            turns: vec![FlowTurnDef {
                id: "turn_exec".to_owned(),
                order_index: 0,
                title: "Execute".to_owned(),
                description: "Run worker".to_owned(),
                output_name: Some("worker_output".to_owned()),
                output_kind: Some(OutputKind::Text),
                conversation_turns: None,
                gate: None, requires: None, app_tools: None,
            }],
            is_template: false,
            template_badge: None,
            rounds: Some(vec![FlowRoundDef {
                id: "round_1".to_owned(),
                order_index: 0,
                short_label: "R1".to_owned(),
                title: "Main Round".to_owned(),
                turn_ids: vec!["turn_exec".to_owned()],
                auto_advance: false,
            }]),
            active_round_id: Some("round_1".to_owned()),
            engine_class: Some("TurnRoundFlowEngine".to_owned()),
            config_file_path: Some("flows/flw_start_agent_end.json".to_owned()),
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

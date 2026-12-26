#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentOverride, CliProviderDetector, DisabledImpactSeverity, DisabledNodeEffect,
    EdgeInteraction, EdgeKind, EffortId, FlowEdge, FlowGraph, FlowGraphUiMeta, FlowId, FlowNode,
    FlowNodeUiMeta, FlowTurnDef, HarnessDetection, HarnessId, LoginState, NodeId, NodeKind,
    NodePosition, OutputKind, OverrideLayer, PortDataType, PortId, PortSpec,
    PredictDisabledEffectsRequest, Project, ProjectAgentOverrideUpdate,
    ProjectAgentOverridesResponse, ProjectSettingsFile, ResolvedAgentSettings, StepId,
    UpsertProjectAgentOverridesRequest, WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeDetector {
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl CliProviderDetector for FakeDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        vec![HarnessDetection {
            harness_id: HarnessId::from("ClaudeCode"),
            installed: true,
            version: Some("1.0.0".to_owned()),
            resolved_path: None,
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn boot_daemon(data_dir: &Path) -> TestResult<(RunningDaemon, Arc<AtomicUsize>)> {
    let calls = Arc::new(AtomicUsize::new(0));
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        git_config_global: support::test_git_config(),
        plugin_clone_dir: std::env::temp_dir(),
    };
    let daemon = start_daemon_with_detector(
        support::accepted(config),
        Arc::new(FakeDetector {
            calls: Arc::clone(&calls),
        }),
    )
    .await?;
    Ok((daemon, calls))
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let req = match body {
        Some(val) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&val)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = daemon.router().oneshot(req).await?;
    Ok((
        resp.status(),
        to_bytes(resp.into_body(), 8 * 1024 * 1024).await?.to_vec(),
    ))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, bytes) = send_raw(daemon, method, uri, body).await?;
    let parsed = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to decode {uri} ({status}): {err}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

async fn create_project(daemon: &RunningDaemon, workspace: &Path) -> TestResult<Project> {
    let (status, project): (_, Project) = send_json(
        daemon,
        Method::POST,
        "/api/projects",
        Some(json!({
            "name": "Overrides Test Project",
            "description": "",
            "root_path": workspace,
            "asset_output_subdir": ".",
            "core_instruction": "Keep it clean",
        })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    Ok(project)
}

fn make_agent_node(
    id: &str,
    agent_id: Option<&str>,
    turn_id: Option<&str>,
    override_patch: Option<AgentOverride>,
    enabled: Option<bool>,
) -> FlowNode {
    let kind = NodeKind::Agent {
        agent_id: agent_id.map(AgentId::from),
        overrides: None,
        output_globs: Vec::new(),
        required_output: Some(OutputKind::Text),
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: id.to_owned(),
        position: NodePosition { x: 200.0, y: 120.0 },
        kind,
        inputs,
        outputs,
        ui_meta: Some(FlowNodeUiMeta {
            turn_id: turn_id.map(StepId::from),
            override_patch,
            enabled,
            ..FlowNodeUiMeta::default()
        }),
    }
}

#[tokio::test]
async fn get_agent_overrides_is_readonly_and_returns_resolved_defaults() -> TestResult {
    let data_dir = TempDir::new()?;
    let workspace_dir = TempDir::new()?;
    let (daemon, detect_calls) = boot_daemon(data_dir.path()).await?;

    let project = create_project(&daemon, workspace_dir.path()).await?;
    let ws_paths = WorkspacePaths::of(workspace_dir.path());
    // Reset workspace to untouched state while keeping workspace registered in state.db
    daemon.state().workspaces.close_all().await;
    if ws_paths.root.exists() {
        std::fs::remove_dir_all(&ws_paths.root)?;
    }
    assert!(!ws_paths.root.exists());

    // Wait for boot warmup to populate cache, then snapshot detect_calls
    let _ = daemon.state().detection_cache.get().await;
    let calls_before = detect_calls.load(Ordering::SeqCst);

    let (status, resp): (_, ProjectAgentOverridesResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/agent-overrides", project.id),
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(resp.all_agents.is_none());
    assert!(resp.agent_overrides.is_empty());
    assert!(!resp.resolved_agents.is_empty());
    assert!(
        !ws_paths.root.exists(),
        "GET agent-overrides must not create .prometheon/"
    );
    assert!(!ws_paths.store_db.exists());
    assert_eq!(
        detect_calls.load(Ordering::SeqCst),
        calls_before,
        "GET agent-overrides must read detection_cache and never spawn detector.detect()"
    );

    // Read-only fallback when <workspace>/.prometheon/settings.json is pre-populated without store.db
    std::fs::create_dir_all(&ws_paths.root)?;
    let seeded_settings = ProjectSettingsFile {
        schema_version: Some(1),
        agent_overrides: Some(vec![flow_contracts::ProjectAgentOverride {
            agent_id: AgentId::from("__all__"),
            changes: AgentOverride {
                env_names: Some(vec!["RUST_LOG".to_owned()]),
                ..AgentOverride::default()
            },
        }]),
        ..ProjectSettingsFile::default()
    };
    std::fs::write(
        &ws_paths.settings_file,
        serde_json::to_string_pretty(&seeded_settings)?,
    )?;

    let (status2, resp2): (_, ProjectAgentOverridesResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/projects/{}/agent-overrides", project.id),
        None,
    )
    .await?;
    assert_eq!(status2, StatusCode::OK);
    assert!(resp2.all_agents.is_some());
    assert!(!ws_paths.store_db.exists());
    assert!(!ws_paths.root.join(".writer.lock").exists());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn put_agent_overrides_sparse_merges_syncs_settings_and_resolves_provenance() -> TestResult {
    let data_dir = TempDir::new()?;
    let workspace_dir = TempDir::new()?;
    let (daemon, _) = boot_daemon(data_dir.path()).await?;

    let project = create_project(&daemon, workspace_dir.path()).await?;
    let ws_paths = WorkspacePaths::of(workspace_dir.path());

    // Pick a seeded agent id
    let (agents_st, agents): (_, Vec<flow_contracts::AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None).await?;
    assert_eq!(agents_st, StatusCode::OK);
    let target_agent = agents
        .iter()
        .find(|a| {
            matches!(
                &a.runtime,
                flow_contracts::AgentRuntimeConfig::CliHarness { .. }
            )
        })
        .ok_or("expected seeded CliHarness agent")?;

    // Reject secret-shaped override payloads with 422
    let (secret_st, secret_bytes) = send_raw(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/agent-overrides", project.id),
        Some(serde_json::to_value(UpsertProjectAgentOverridesRequest {
            updates: vec![ProjectAgentOverrideUpdate {
                agent_id: None,
                override_patch: AgentOverride {
                    system_prompt: Some("use sk-1234567890abcdefghij12345".to_owned()),
                    ..AgentOverride::default()
                },
                expected_revision: Some(0),
                replace: false,
            }],
        })?),
    )
    .await?;
    assert_eq!(secret_st, StatusCode::UNPROCESSABLE_ENTITY);
    let secret_body = String::from_utf8_lossy(&secret_bytes);
    assert!(
        secret_body.contains("system_prompt"),
        "expected offending field in 422 body: {secret_body}"
    );

    // 1. Save initial __all__ and per-agent overrides
    let (put_st, put_resp): (_, ProjectAgentOverridesResponse) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/agent-overrides", project.id),
        Some(serde_json::to_value(UpsertProjectAgentOverridesRequest {
            updates: vec![
                ProjectAgentOverrideUpdate {
                    agent_id: None,
                    override_patch: AgentOverride {
                        env_names: Some(vec!["RUST_LOG".to_owned()]),
                        knowledge_enabled: Some(true),
                        ..AgentOverride::default()
                    },
                    expected_revision: Some(0),
                    replace: false,
                },
                ProjectAgentOverrideUpdate {
                    agent_id: Some(target_agent.id.clone()),
                    override_patch: AgentOverride {
                        temperature: Some(0.25),
                        ..AgentOverride::default()
                    },
                    expected_revision: Some(0),
                    replace: false,
                },
            ],
        })?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);
    let all_row = put_resp.all_agents.as_ref().ok_or("missing all_agents")?;
    assert_eq!(all_row.revision, 1);
    assert_eq!(put_resp.agent_overrides.len(), 1);
    assert_eq!(put_resp.agent_overrides[0].revision, 1);

    // Sparse update on per-agent keeps temperature and adds brain_write, incrementing revision to 2
    let (put_st2, put_resp2): (_, ProjectAgentOverridesResponse) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/projects/{}/agent-overrides", project.id),
        Some(serde_json::to_value(UpsertProjectAgentOverridesRequest {
            updates: vec![ProjectAgentOverrideUpdate {
                agent_id: Some(target_agent.id.clone()),
                override_patch: AgentOverride {
                    brain_write: Some(true),
                    ..AgentOverride::default()
                },
                expected_revision: Some(1),
                replace: false,
            }],
        })?),
    )
    .await?;
    assert_eq!(put_st2, StatusCode::OK);
    assert_eq!(put_resp2.agent_overrides[0].revision, 2);
    assert_eq!(
        put_resp2.agent_overrides[0].override_patch.temperature,
        Some(0.25)
    );
    assert_eq!(
        put_resp2.agent_overrides[0].override_patch.brain_write,
        Some(true)
    );

    // Verify HC8: settings.json written in workspace, ZERO files in FLOW_DATA_DIR/projects/
    assert!(ws_paths.settings_file.is_file());
    let settings_raw = std::fs::read_to_string(&ws_paths.settings_file)?;
    let settings: ProjectSettingsFile = serde_json::from_str(&settings_raw)?;
    assert_eq!(settings.agent_overrides.as_ref().map(Vec::len), Some(2));
    assert!(
        !data_dir.path().join("projects").exists(),
        "HC8 forbids writing under FLOW_DATA_DIR/projects/"
    );

    // Create a flow with FlowNode override_patch to verify Agent -> FlowNode -> ProjectAllAgents -> Project provenance
    let (start_in, start_out) = default_ports_for_kind(&NodeKind::Start {});
    let (end_in, end_out) = default_ports_for_kind(&NodeKind::End {});
    let flow = FlowGraph {
        id: FlowId::from("flw_overrides_prov"),
        name: "Provenance Flow".to_owned(),
        description: String::new(),
        nodes: vec![
            FlowNode {
                id: NodeId::from("node_start"),
                label: "Start".to_owned(),
                position: NodePosition::default(),
                kind: NodeKind::Start {},
                inputs: start_in,
                outputs: start_out,
                ui_meta: None,
            },
            make_agent_node(
                "node_agent",
                Some(target_agent.id.as_str()),
                Some("step_1"),
                Some(AgentOverride {
                    main_prompt: Some("Flow node task prompt".to_owned()),
                    ..AgentOverride::default()
                }),
                Some(true),
            ),
            FlowNode {
                id: NodeId::from("node_end"),
                label: "End".to_owned(),
                position: NodePosition::default(),
                kind: NodeKind::End {},
                inputs: end_in,
                outputs: end_out,
                ui_meta: None,
            },
        ],
        edges: vec![FlowEdge {
            id: "e1".to_owned(),
            source_node: NodeId::from("node_start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from("node_agent"),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::OutputHandoff),
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: Some(FlowGraphUiMeta {
            turns: vec![FlowTurnDef {
                wait_for_me: None,
                segment: None,
                after_cadence: None,
                inputs: None,
                allow_subflow: None,
                allow_off_round_consults: None,
                question_policy: None,
                id: StepId::from("step_1"),
                order_index: 0,
                title: "Step 1".to_owned(),
                description: String::new(),
                output_name: Some("out".to_owned()),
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
            ..FlowGraphUiMeta::default()
        }),
    };
    let (put_flow_st, round_tripped_flow): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_overrides_prov",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_flow_st, StatusCode::OK);
    let rt_node = round_tripped_flow
        .nodes
        .iter()
        .find(|n| n.id.as_str() == "node_agent")
        .ok_or("missing node_agent")?;
    assert_eq!(
        rt_node
            .ui_meta
            .as_ref()
            .and_then(|m| m.override_patch.as_ref())
            .and_then(|o| o.main_prompt.as_deref()),
        Some("Flow node task prompt")
    );
    assert_eq!(rt_node.ui_meta.as_ref().and_then(|m| m.enabled), Some(true));

    let (res_st, resolved): (_, ResolvedAgentSettings) = send_json(
        &daemon,
        Method::GET,
        &format!(
            "/api/projects/{}/agents/{}/resolved?flow_id=flw_overrides_prov&node_id=node_agent",
            project.id, target_agent.id
        ),
        None,
    )
    .await?;
    assert_eq!(res_st, StatusCode::OK);
    assert_eq!(resolved.main_prompt, "Flow node task prompt");
    assert_eq!(resolved.temperature, Some(0.25));
    assert!(resolved.knowledge_enabled);
    assert!(resolved.brain_write);
    assert_eq!(resolved.env_names, vec!["RUST_LOG".to_owned()]);
    assert_eq!(
        resolved.provenance.get("model").map(|p| p.layer),
        Some(OverrideLayer::Agent)
    );
    assert_eq!(
        resolved.provenance.get("main_prompt").map(|p| p.layer),
        Some(OverrideLayer::FlowNode)
    );
    assert_eq!(
        resolved.provenance.get("env_names").map(|p| p.layer),
        Some(OverrideLayer::ProjectAllAgents)
    );
    assert_eq!(
        resolved.provenance.get("temperature").map(|p| p.layer),
        Some(OverrideLayer::Project)
    );
    assert_eq!(
        resolved.provenance.get("brain_write").map(|p| p.layer),
        Some(OverrideLayer::Project)
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn put_agent_overrides_stale_revision_returns_409_and_replace_empty_deletes() -> TestResult {
    let data_dir = TempDir::new()?;
    let workspace_dir = TempDir::new()?;
    let (daemon, _) = boot_daemon(data_dir.path()).await?;

    let project = create_project(&daemon, workspace_dir.path()).await?;
    let uri = format!("/api/projects/{}/agent-overrides", project.id);

    let (st1, _): (_, ProjectAgentOverridesResponse) = send_json(
        &daemon,
        Method::PUT,
        &uri,
        Some(serde_json::to_value(UpsertProjectAgentOverridesRequest {
            updates: vec![ProjectAgentOverrideUpdate {
                agent_id: None,
                override_patch: AgentOverride {
                    effort: Some(EffortId::new("high")),
                    ..AgentOverride::default()
                },
                expected_revision: Some(0),
                replace: false,
            }],
        })?),
    )
    .await?;
    assert_eq!(st1, StatusCode::OK);

    // Stale expected_revision: 0 when current is 1 -> 409 Conflict with current_row
    let (conflict_st, conflict_bytes) = send_raw(
        &daemon,
        Method::PUT,
        &uri,
        Some(serde_json::to_value(UpsertProjectAgentOverridesRequest {
            updates: vec![ProjectAgentOverrideUpdate {
                agent_id: None,
                override_patch: AgentOverride {
                    effort: Some(EffortId::new("low")),
                    ..AgentOverride::default()
                },
                expected_revision: Some(0),
                replace: false,
            }],
        })?),
    )
    .await?;
    assert_eq!(conflict_st, StatusCode::CONFLICT);
    let conflict_json: Value = serde_json::from_slice(&conflict_bytes)?;
    assert_eq!(conflict_json["current_revision"], 1);
    assert_eq!(conflict_json["current_row"]["revision"], 1);

    // Replace with empty override deletes the row
    let (del_st, del_resp): (_, ProjectAgentOverridesResponse) = send_json(
        &daemon,
        Method::PUT,
        &uri,
        Some(serde_json::to_value(UpsertProjectAgentOverridesRequest {
            updates: vec![ProjectAgentOverrideUpdate {
                agent_id: None,
                override_patch: AgentOverride::default(),
                expected_revision: Some(1),
                replace: true,
            }],
        })?),
    )
    .await?;
    assert_eq!(del_st, StatusCode::OK);
    assert!(del_resp.all_agents.is_none());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn post_disabled_effects_and_flow_override_roundtrip() -> TestResult {
    let data_dir = TempDir::new()?;
    let (daemon, _) = boot_daemon(data_dir.path()).await?;

    let (start_in, start_out) = default_ports_for_kind(&NodeKind::Start {});
    let (end_in, end_out) = default_ports_for_kind(&NodeKind::End {});
    let rev1 = make_agent_node(
        "rev1",
        Some("agt_starter_reviewer"),
        Some("step_review"),
        None,
        None,
    );
    let rev2 = make_agent_node(
        "rev2",
        Some("agt_starter_reviewer"),
        Some("step_review"),
        None,
        None,
    );
    let writer = make_agent_node(
        "writer",
        Some("agt_starter_architect"),
        Some("step_write"),
        Some(AgentOverride {
            main_prompt: Some("Write spec".to_owned()),
            ..AgentOverride::default()
        }),
        Some(false),
    );
    let mut consumer = make_agent_node(
        "consumer",
        Some("agt_starter_backend"),
        Some("step_final"),
        None,
        None,
    );
    consumer.inputs.push(PortSpec {
        id: PortId::from("required_spec"),
        label: "Required Spec".to_owned(),
        data_type: PortDataType::Text,
        required: true,
        is_loop_feedback: false,
    });
    let isolated = make_agent_node("isolated", Some("agt_starter_backend"), None, None, None);

    let flow = FlowGraph {
        id: FlowId::from("flw_disabled_effects"),
        name: "Disabled Effects Flow".to_owned(),
        description: String::new(),
        nodes: vec![
            FlowNode {
                id: NodeId::from("start"),
                label: "Start".to_owned(),
                position: NodePosition::default(),
                kind: NodeKind::Start {},
                inputs: start_in,
                outputs: start_out,
                ui_meta: None,
            },
            rev1,
            rev2,
            writer,
            consumer,
            isolated,
            FlowNode {
                id: NodeId::from("end"),
                label: "End".to_owned(),
                position: NodePosition::default(),
                kind: NodeKind::End {},
                inputs: end_in,
                outputs: end_out,
                ui_meta: None,
            },
        ],
        edges: vec![
            FlowEdge {
                id: "e1".to_owned(),
                source_node: NodeId::from("rev1"),
                source_port: PortId::from(ports::HARNESS_OUT_TEXT),
                target_node: NodeId::from("consumer"),
                target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                kind: EdgeKind::Forward,
                interaction: Some(EdgeInteraction::OutputHandoff),
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            },
            FlowEdge {
                id: "e2".to_owned(),
                source_node: NodeId::from("writer"),
                source_port: PortId::from(ports::HARNESS_OUT_TEXT),
                target_node: NodeId::from("consumer"),
                target_port: PortId::from("required_spec"),
                kind: EdgeKind::Forward,
                interaction: Some(EdgeInteraction::OutputHandoff),
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            },
        ],
        ui_meta: Some(FlowGraphUiMeta {
            turns: vec![
                FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: StepId::from("step_review"),
                    order_index: 0,
                    title: "Review".to_owned(),
                    description: String::new(),
                    output_name: Some("review".to_owned()),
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
                },
                FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: StepId::from("step_write"),
                    order_index: 1,
                    title: "Write".to_owned(),
                    description: String::new(),
                    output_name: Some("spec".to_owned()),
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
                },
                FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: StepId::from("step_final"),
                    order_index: 2,
                    title: "Final".to_owned(),
                    description: String::new(),
                    output_name: None,
                    output_kind: None,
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
                },
            ],
            ..FlowGraphUiMeta::default()
        }),
    };

    let (put_st, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_disabled_effects",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);

    // Verify GET /api/flows/{id} preserves override_patch + enabled
    let (get_st, loaded_flow): (_, FlowGraph) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_disabled_effects",
        None,
    )
    .await?;
    assert_eq!(get_st, StatusCode::OK);
    let writer_node = loaded_flow
        .nodes
        .iter()
        .find(|n| n.id.as_str() == "writer")
        .ok_or("missing writer node")?;
    assert_eq!(
        writer_node.ui_meta.as_ref().and_then(|m| m.enabled),
        Some(false)
    );
    assert_eq!(
        writer_node
            .ui_meta
            .as_ref()
            .and_then(|m| m.override_patch.as_ref())
            .and_then(|o| o.main_prompt.as_deref()),
        Some("Write spec")
    );

    // Predict disabled effects for isolated (NoEffect), rev1 (ChangesFlow), writer (BreaksFlow)
    let (eff_st, effects): (_, Vec<DisabledNodeEffect>) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_disabled_effects/disabled-effects",
        Some(serde_json::to_value(PredictDisabledEffectsRequest {
            disabled_node_ids: vec![
                NodeId::from("isolated"),
                NodeId::from("rev1"),
                NodeId::from("writer"),
            ],
        })?),
    )
    .await?;
    assert_eq!(eff_st, StatusCode::OK);
    assert_eq!(effects.len(), 3);
    let by_id: std::collections::BTreeMap<_, _> = effects
        .into_iter()
        .map(|e| (e.node_id.as_str().to_owned(), e))
        .collect();
    assert_eq!(by_id["isolated"].severity, DisabledImpactSeverity::NoEffect);
    assert_eq!(by_id["rev1"].severity, DisabledImpactSeverity::ChangesFlow);
    assert_eq!(by_id["writer"].severity, DisabledImpactSeverity::BreaksFlow);

    // Missing flow returns 404
    let (missing_st, _) = send_raw(
        &daemon,
        Method::POST,
        "/api/flows/flw_does_not_exist/disabled-effects",
        Some(serde_json::to_value(PredictDisabledEffectsRequest {
            disabled_node_ids: vec![NodeId::from("rev1")],
        })?),
    )
    .await?;
    assert_eq!(missing_st, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}

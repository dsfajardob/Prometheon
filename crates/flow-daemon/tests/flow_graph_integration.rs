#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    num::NonZeroU32,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, ApiErrorEnvelope, CliProviderDetector, CodeLanguage, EdgeInteraction, EdgeKind,
    FlowEdge, FlowGraph, FlowGraphUiMeta, FlowId, FlowNode, FlowNodeUiMeta, FlowOverviewResponse,
    FlowRoundDef, FlowSummary, FlowTalkLineDef, FlowTurnDef, FlowValue, HarnessDetection,
    HarnessId, LoginState, LoopPolicy, NodeId, NodeKind, NodePosition, NodeRunStatus, OutputKind,
    PortId, Project, RouterBranchRule, RunDetailsResponse, RunStatus, Session, StartRunResponse,
    StepId, TalkDirection, WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, LOCK_OWNER_FILE_NAME, RunningDaemon, flow_configs::flow_config_path,
    start_daemon_with_detector,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct NoopDetector;

#[async_trait]
impl CliProviderDetector for NoopDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("1.0.0-test".to_owned()),
            resolved_path: Some("/usr/bin/true".into()),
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
        Arc::new(NoopDetector),
    )
    .await?;
    Ok(daemon)
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    payload: Option<Value>,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let body = match payload {
        Some(v) => serde_json::to_vec(&v)?,
        None => Vec::new(),
    };
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    if !body.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    let resp = daemon
        .router()
        .oneshot(builder.body(Body::from(body))?)
        .await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await?.to_vec();
    Ok((status, headers, bytes))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    payload: Option<Value>,
) -> TestResult<(StatusCode, HeaderMap, T)> {
    let (status, headers, bytes) = send(daemon, method, uri, payload).await?;
    let parsed = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to decode response from {uri} (status {status}): {err}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, headers, parsed))
}

fn node(id: &str, label: &str, x: f64, y: f64, kind: NodeKind, turn_id: Option<&str>) -> FlowNode {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        position: NodePosition { x, y },
        kind,
        inputs,
        outputs,
        ui_meta: turn_id.map(|tid| FlowNodeUiMeta {
            turn_id: Some(StepId::from(tid)),
            ..Default::default()
        }),
    }
}

fn rich_router_loop_graph(flow_id: &str) -> FlowGraph {
    let step_1 = StepId::from("turn_1");
    let step_2 = StepId::from("turn_2");
    let mut loop_node = node(
        "loop_1",
        "Refine Loop",
        520.0,
        160.0,
        NodeKind::LoopController {
            policy: LoopPolicy {
                max_iterations: NonZeroU32::new(2).unwrap_or(NonZeroU32::MIN),
                max_duration_ms: None,
                max_loop_tokens: None,
                max_run_tokens: None,
                break_on_quota_warning: false,
                until_data: Vec::new(),
                exit_when: None,
            },
        },
        Some(step_2.as_str()),
    );
    if let Some(ref mut meta) = loop_node.ui_meta {
        meta.round_id = Some("round_1".to_owned());
        meta.loop_member_ids = Some(vec![NodeId::from("agent_a")]);
    }
    let mut agent_a = node(
        "agent_a",
        "Architect",
        300.0,
        100.0,
        NodeKind::Agent {
            agent_id: Some(AgentId::from("architect")),
            overrides: None,
            output_globs: Vec::new(),
            required_output: Some(OutputKind::Verdict),
        },
        Some(step_1.as_str()),
    );
    if let Some(ref mut meta) = agent_a.ui_meta {
        meta.round_id = Some("round_1".to_owned());
        meta.parent_loop_id = Some(NodeId::from("loop_1"));
    }
    let mut agent_b = node(
        "agent_b",
        "Reviewer",
        300.0,
        240.0,
        NodeKind::Agent {
            agent_id: Some(AgentId::from("reviewer")),
            overrides: None,
            output_globs: Vec::new(),
            required_output: Some(OutputKind::Text),
        },
        Some(step_1.as_str()),
    );
    if let Some(ref mut meta) = agent_b.ui_meta {
        meta.round_id = Some("round_1".to_owned());
    }

    let router_node = node(
        "router_verdict",
        "Verdict Router",
        720.0,
        160.0,
        NodeKind::Router {
            route_field: Some("verdict".to_owned()),
            routes: vec![
                RouterBranchRule {
                    id: "approve".to_owned(),
                    label: Some("Approve".to_owned()),
                    when: Some("verdict == 'approved'".to_owned()),
                    is_default: false,
                    target_port: Some(PortId::from("port_approve")),
                },
                RouterBranchRule {
                    id: "fallback".to_owned(),
                    label: Some("Fallback".to_owned()),
                    when: None,
                    is_default: true,
                    target_port: Some(PortId::from("port_fallback")),
                },
            ],
        },
        Some(step_2.as_str()),
    );

    FlowGraph {
        id: FlowId::from(flow_id),
        name: "Rich Overview Flow".to_owned(),
        description: "Flow with router, loop, and talk line".to_owned(),
        nodes: vec![
            node("start", "Start", 40.0, 160.0, NodeKind::Start {}, None),
            node(
                "input_payload",
                "Payload",
                160.0,
                160.0,
                NodeKind::Input {
                    value: FlowValue::Json(json!({ "verdict": "approved" })),
                },
                None,
            ),
            agent_a,
            agent_b,
            loop_node,
            router_node,
            node("end", "End", 920.0, 160.0, NodeKind::End {}, None),
        ],
        edges: vec![FlowEdge {
            id: "e_talk_ab".to_owned(),
            source_node: NodeId::from("agent_a"),
            source_port: PortId::from(ports::HARNESS_OUT_TEXT),
            target_node: NodeId::from("agent_b"),
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::Conversation),
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: Some(FlowGraphUiMeta {
            default_yolo: None,
            unapproved_write_switch_node_ids: None,
            turns: vec![
                FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: step_1.clone(),
                    order_index: 1,
                    title: "Step 1".to_owned(),
                    description: "Draft".to_owned(),
                    output_name: Some("spec".to_owned()),
                    output_kind: Some(OutputKind::Text),
                    conversation_turns: Some(2),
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
                    id: step_2.clone(),
                    order_index: 2,
                    title: "Step 2".to_owned(),
                    description: "Route".to_owned(),
                    output_name: Some("decision".to_owned()),
                    output_kind: Some(OutputKind::Verdict),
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
            is_template: false,
            template_badge: None,
            rounds: Some(vec![FlowRoundDef {
                id: "round_1".to_owned(),
                order_index: 1,
                short_label: "R1".to_owned(),
                title: "Round 1".to_owned(),
                turn_ids: vec![step_1.clone(), step_2],
                auto_advance: true,
            }]),
            active_round_id: Some("round_1".to_owned()),
            engine_class: Some("TurnRoundFlowEngine".to_owned()),
            config_file_path: None,
            talk_lines: Some(vec![FlowTalkLineDef {
                id: "tl_explicit".to_owned(),
                from_node: NodeId::from("agent_b"),
                to_node: NodeId::from("agent_a"),
                direction: Some(TalkDirection::TwoWay),
                turn_id: Some(step_1),
                enabled: None,
                max_messages: None,
                purpose: None,
                step_overrides: None,
            }]),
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

async fn wait_for_run_completion(
    daemon: &RunningDaemon,
    run_id: &flow_contracts::RunId,
) -> TestResult<RunDetailsResponse> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, _, details): (_, _, RunDetailsResponse) =
            send_json(daemon, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
        assert_eq!(status, StatusCode::OK);
        if matches!(
            details.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            return Ok(details);
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for run {run_id}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn post_flows_creates_prefixed_flow_with_v1_history_and_put_increments_to_v2() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let daemon = boot_daemon(&data_dir).await?;

    let (secret_st, _, _): (_, _, Value) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(json!({ "name": "Leak", "description": "sk-ant-api03-1234567890abcdef1234567890abcdef" })),
    )
    .await?;
    assert_eq!(secret_st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, headers, created): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(json!({ "name": "Starter Flow", "description": "Initial 1-step graph" })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert!(
        created.id.as_str().starts_with("flw_"),
        "expected prefixed flw_* id, got {}",
        created.id
    );
    assert_eq!(
        headers.get(header::ETAG).and_then(|v| v.to_str().ok()),
        Some("\"1\"")
    );
    assert_eq!(created.name, "Starter Flow");
    assert_eq!(created.description, "Initial 1-step graph");
    assert!(
        created
            .nodes
            .iter()
            .any(|n| matches!(n.kind, NodeKind::Start {}))
    );
    assert!(
        created
            .nodes
            .iter()
            .any(|n| matches!(n.kind, NodeKind::End {}))
    );

    let disk_path = flow_config_path(&data_dir, &created.id);
    assert!(disk_path.is_file(), "expected {}", disk_path.display());
    let history_v1 = data_dir
        .join("flows/.history")
        .join(created.id.as_str())
        .join("1.json");
    assert!(history_v1.is_file(), "expected {}", history_v1.display());

    let (_, _, listed_v1): (_, _, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None).await?;
    let summary_v1 = listed_v1
        .iter()
        .find(|f| f.id == created.id)
        .ok_or("missing created flow in GET /api/flows")?;
    assert_eq!(summary_v1.current_version_id.as_deref(), Some("v1"));

    let mut updated = created.clone();
    updated.description = "Updated description v2".to_owned();
    let (put_st, put_headers, saved): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{}", created.id),
        Some(serde_json::to_value(&updated)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);
    assert_eq!(saved.description, "Updated description v2");
    assert_eq!(
        put_headers.get(header::ETAG).and_then(|v| v.to_str().ok()),
        Some("\"2\"")
    );

    let history_v2 = data_dir
        .join("flows/.history")
        .join(created.id.as_str())
        .join("2.json");
    assert!(history_v2.is_file(), "expected {}", history_v2.display());

    let (_, _, listed_v2): (_, _, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None).await?;
    let summary_v2 = listed_v2
        .iter()
        .find(|f| f.id == created.id)
        .ok_or("missing updated flow in GET /api/flows")?;
    assert_eq!(summary_v2.current_version_id.as_deref(), Some("v2"));

    // What the flow takes and returns is saved with it, and a secret in its description is
    // refused with the field named (HANDOVER-01).
    let interface = json!({
        "takes": [{ "name": "way", "field_type": "text", "required": true, "description": "How" }],
        "returns": [{ "name": "brief", "source": "input", "field_type": "text", "description": "What" }],
    });
    let secret = "sk-ant-api03-1234567890abcdef1234567890abcdef";
    for field in ["takes", "returns"] {
        let mut leaking = serde_json::to_value(&saved)?;
        leaking["ui_meta"]["interface"] = interface.clone();
        leaking["ui_meta"]["interface"][field][0]["description"] = json!(secret);
        let uri = format!("/api/flows/{}", created.id);
        let (st, _, err): (_, _, Value) =
            send_json(&daemon, Method::PUT, &uri, Some(leaking)).await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{err}");
        let named = format!("ui_meta.interface.{field}[0].description");
        assert_eq!(err["fields"][0]["field"].as_str(), Some(named.as_str()));
    }
    let mut with_interface = serde_json::to_value(&saved)?;
    with_interface["ui_meta"]["interface"] = interface.clone();
    let uri = format!("/api/flows/{}", created.id);
    let (st, _, kept): (_, _, Value) =
        send_json(&daemon, Method::PUT, &uri, Some(with_interface)).await?;
    assert_eq!(st, StatusCode::OK, "{kept}");
    assert_eq!(kept["ui_meta"]["interface"], interface);
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&disk_path)?)?;
    assert_eq!(on_disk["interface"], interface);
    assert_eq!(on_disk["schema_version"], 1);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn get_flow_overview_and_flows_enrichment_are_accurate_and_never_lock_untouched_workspaces()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let active_ws = tmp.path().join("active-ws");
    let untouched_ws = tmp.path().join("untouched-ws");
    tokio::fs::create_dir_all(&active_ws).await?;
    tokio::fs::create_dir_all(&untouched_ws).await?;

    let daemon = boot_daemon(&data_dir).await?;

    let rich = rich_router_loop_graph("flw_rich_overview");
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(&rich)?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    // Overview route returns turns, router_node_ids, loop_node_ids, and talk_lines.
    let (ov_st, _, overview): (_, _, FlowOverviewResponse) = send_json(
        &daemon,
        Method::GET,
        "/api/flows/flw_rich_overview/overview",
        None,
    )
    .await?;
    assert_eq!(ov_st, StatusCode::OK);
    assert_eq!(overview.flow_id, FlowId::from("flw_rich_overview"));
    assert_eq!(overview.turns.len(), 2);
    assert_eq!(
        overview.router_node_ids,
        vec![NodeId::from("router_verdict")]
    );
    assert_eq!(overview.loop_node_ids, vec![NodeId::from("loop_1")]);
    assert_eq!(overview.talk_lines.len(), 2);

    // Register two workspaces: one active (with a session + run) and one completely untouched.
    let (p1_st, _, proj_active): (_, _, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Active WS", "description": "", "root_path": active_ws })),
    )
    .await?;
    assert_eq!(p1_st, StatusCode::CREATED);
    let (p2_st, _, _proj_untouched): (_, _, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Untouched WS", "description": "", "root_path": untouched_ws })),
    )
    .await?;
    assert_eq!(p2_st, StatusCode::CREATED);

    // Remove .prometheon from untouched_ws if project creation touched it? Wait: POST /api/projects
    // creates store.db in active_ws, let's verify we also have an untouched workspace with NO store.db:
    // Register a workspace with store.db deleted, and another where store.db exists & lock is closed.
    let untouched_paths = WorkspacePaths::of(&untouched_ws);
    daemon.state().workspaces.close_all().await;
    let _ = tokio::fs::remove_dir_all(&untouched_paths.root).await;
    assert!(!untouched_paths.root.exists());

    // Create a session referencing flw_rich_overview in active_ws.
    let (ses_st, _, _ses): (_, _, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": proj_active.id,
            "flow_id": "flw_rich_overview",
            "title": "Overview Session",
            "brief": "Track flw_rich_overview",
            "yolo_enabled": false,
            // A hand-written turn: this flow's agents are unknown, so a flow launch is refused.
            "turns": [{
                "title": "Track", "round": 1, "requires": "", "human_gate": false, "agent_names": [],
                "output_spec": { "requirement": "Optional", "expected_kind": "Text", "description": "" }
            }]
        })),
    )
    .await?;
    assert_eq!(ses_st, StatusCode::CREATED);

    // Also create and run a router flow in active_ws so `runs` has a finished run for `flw_router_run`.
    let router_only = FlowGraph {
        id: FlowId::from("flw_router_run"),
        name: "Router Run Flow".to_owned(),
        description: "Runs Input -> Router".to_owned(),
        nodes: vec![
            node("start", "Start", 40.0, 120.0, NodeKind::Start {}, None),
            node(
                "in_json",
                "Verdict Input",
                180.0,
                120.0,
                NodeKind::Input {
                    value: FlowValue::Json(json!({ "verdict": "approved" })),
                },
                None,
            ),
            node(
                "router_main",
                "Main Router",
                360.0,
                120.0,
                NodeKind::Router {
                    route_field: Some("verdict".to_owned()),
                    routes: vec![RouterBranchRule {
                        id: "approve".to_owned(),
                        label: Some("Approve".to_owned()),
                        when: Some("verdict == 'approved'".to_owned()),
                        is_default: false,
                        target_port: Some(PortId::from("port_approve")),
                    }],
                },
                None,
            ),
            node("end", "End", 540.0, 120.0, NodeKind::End {}, None),
        ],
        edges: vec![FlowEdge {
            id: "e_in_router".to_owned(),
            source_node: NodeId::from("in_json"),
            source_port: PortId::from(ports::INPUT_OUT),
            target_node: NodeId::from("router_main"),
            target_port: PortId::from(ports::ROUTER_IN),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: None,
    };
    let (rf_st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(&router_only)?),
    )
    .await?;
    assert_eq!(rf_st, StatusCode::CREATED);

    let (run_st, _, started): (_, _, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_router_run/runs",
        Some(json!({ "workspace_root": active_ws })),
    )
    .await?;
    assert_eq!(run_st, StatusCode::ACCEPTED);
    let details = wait_for_run_completion(&daemon, &started.run_id).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded);

    // Close open stores and drop lock owner file on active_ws to assert GET /api/flows takes NO locks.
    daemon.state().workspaces.close_all().await;
    let active_paths = WorkspacePaths::of(&active_ws);
    let _ = tokio::fs::remove_file(active_paths.root.join(LOCK_OWNER_FILE_NAME)).await;

    let (list_st, _, summaries): (_, _, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None).await?;
    assert_eq!(list_st, StatusCode::OK);

    let rich_summary = summaries
        .iter()
        .find(|f| f.id.as_str() == "flw_rich_overview")
        .ok_or("missing flw_rich_overview")?;
    assert_eq!(rich_summary.current_version_id.as_deref(), Some("v1"));
    assert_eq!(rich_summary.session_count, Some(1));
    assert_eq!(rich_summary.last_run_at_utc_ms, None);

    let run_summary = summaries
        .iter()
        .find(|f| f.id.as_str() == "flw_router_run")
        .ok_or("missing flw_router_run")?;
    assert_eq!(run_summary.current_version_id.as_deref(), Some("v1"));
    assert_eq!(run_summary.session_count, Some(0));
    assert!(
        run_summary.last_run_at_utc_ms.is_some_and(|ts| ts > 0),
        "expected last_run_at_utc_ms > 0, got {:?}",
        run_summary.last_run_at_utc_ms
    );

    assert!(
        !untouched_paths.root.exists(),
        "GET /api/flows created .prometheon in untouched workspace"
    );
    assert!(
        !active_paths.root.join(LOCK_OWNER_FILE_NAME).exists(),
        "GET /api/flows acquired write lock on active workspace"
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn delete_flow_returns_409_when_referenced_by_session_and_succeeds_after_session_deleted()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("ws");
    tokio::fs::create_dir_all(&ws_dir).await?;

    let daemon = boot_daemon(&data_dir).await?;

    let (flw_st, _, created): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(json!({ "name": "Guarded Flow", "description": "Cannot delete while in use" })),
    )
    .await?;
    assert_eq!(flw_st, StatusCode::CREATED);

    // A session starts only on a flow whose every step has a node that returns something.
    let mut launchable = created.clone();
    let code = NodeKind::Code {
        language: CodeLanguage::Shell,
        script: "echo ok".to_owned(),
        output_kind: OutputKind::Text,
        writes_code: false,
        timeout_secs: 30,
        env_names: Vec::new(),
        reviewed: true,
        data_fields: None,
        program: None,
    };
    let step = launchable.ui_meta.as_ref().and_then(|m| m.turns.first());
    let step_id = step.ok_or("the new flow has no step")?.id.clone();
    (launchable.nodes).push(node(
        "code_1",
        "Check",
        360.0,
        180.0,
        code,
        Some(step_id.as_str()),
    ));
    launchable.edges.push(FlowEdge {
        id: "e_start_code".to_owned(),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: NodeId::from("code_1"),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    });
    let (put_st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{}", created.id),
        Some(serde_json::to_value(&launchable)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);

    let (proj_st, _, proj): (_, _, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Guard WS", "description": "", "root_path": ws_dir })),
    )
    .await?;
    assert_eq!(proj_st, StatusCode::CREATED);

    let (ses_st, _, session): (_, _, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": proj.id,
            "flow_id": created.id,
            "title": "Active Session Guard",
            "brief": "References Guarded Flow",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    assert_eq!(ses_st, StatusCode::CREATED);

    let (del_conflict_st, _, err_env): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::DELETE,
        &format!("/api/flows/{}", created.id),
        None,
    )
    .await?;
    assert_eq!(del_conflict_st, StatusCode::CONFLICT);
    assert!(
        err_env.detail.contains(session.id.as_str()) || err_env.detail.contains(&session.title),
        "expected referencing session in 409 detail, got: {}",
        err_env.detail
    );

    let (ses_del_st, _, _): (_, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/sessions/{}", session.id),
        None,
    )
    .await?;
    assert_eq!(ses_del_st, StatusCode::NO_CONTENT);

    let (del_ok_st, _, _): (_, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/flows/{}", created.id),
        None,
    )
    .await?;
    assert_eq!(del_ok_st, StatusCode::NO_CONTENT);

    let (after_get_st, _, _): (_, _, _) = send(
        &daemon,
        Method::GET,
        &format!("/api/flows/{}", created.id),
        None,
    )
    .await?;
    assert_eq!(after_get_st, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn end_to_end_flow_run_executes_router_branching_without_real_cli() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("ws-router");
    tokio::fs::create_dir_all(&ws_dir).await?;

    let daemon = boot_daemon(&data_dir).await?;

    let flow = FlowGraph {
        id: FlowId::from("flw_router_e2e"),
        name: "Router Branching E2E".to_owned(),
        description: "Executes RouterExecutor without any real CLI".to_owned(),
        nodes: vec![
            node("start", "Start", 40.0, 160.0, NodeKind::Start {}, None),
            node(
                "in_verdict",
                "Verdict",
                180.0,
                160.0,
                NodeKind::Input {
                    value: FlowValue::Json(json!({ "verdict": "approved" })),
                },
                None,
            ),
            node(
                "router_main",
                "Main Router",
                360.0,
                160.0,
                NodeKind::Router {
                    route_field: Some("verdict".to_owned()),
                    routes: vec![
                        RouterBranchRule {
                            id: "approve".to_owned(),
                            label: Some("Approve".to_owned()),
                            when: Some("verdict == 'approved'".to_owned()),
                            is_default: false,
                            target_port: Some(PortId::from("port_approve")),
                        },
                        RouterBranchRule {
                            id: "fallback".to_owned(),
                            label: Some("Fallback".to_owned()),
                            when: None,
                            is_default: true,
                            target_port: Some(PortId::from("port_fallback")),
                        },
                    ],
                },
                None,
            ),
            node(
                "branch_approved",
                "Approved Downstream",
                580.0,
                80.0,
                NodeKind::Router {
                    route_field: None,
                    routes: Vec::new(),
                },
                None,
            ),
            node(
                "branch_fallback",
                "Fallback Downstream",
                580.0,
                240.0,
                NodeKind::Router {
                    route_field: None,
                    routes: Vec::new(),
                },
                None,
            ),
            node("end", "End", 780.0, 160.0, NodeKind::End {}, None),
        ],
        edges: vec![
            FlowEdge {
                id: "e_in_to_router".to_owned(),
                source_node: NodeId::from("in_verdict"),
                source_port: PortId::from(ports::INPUT_OUT),
                target_node: NodeId::from("router_main"),
                target_port: PortId::from(ports::ROUTER_IN),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            },
            FlowEdge {
                id: "e_router_approved".to_owned(),
                source_node: NodeId::from("router_main"),
                source_port: PortId::from("port_approve"),
                target_node: NodeId::from("branch_approved"),
                target_port: PortId::from(ports::ROUTER_IN),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            },
            FlowEdge {
                id: "e_router_fallback".to_owned(),
                source_node: NodeId::from("router_main"),
                source_port: PortId::from("port_fallback"),
                target_node: NodeId::from("branch_fallback"),
                target_port: PortId::from(ports::ROUTER_IN),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            },
        ],
        ui_meta: None,
    };

    let (create_st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(create_st, StatusCode::CREATED);

    let (run_st, _, started): (_, _, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_router_e2e/runs",
        Some(json!({ "workspace_root": ws_dir })),
    )
    .await?;
    assert_eq!(run_st, StatusCode::ACCEPTED);

    let details = wait_for_run_completion(&daemon, &started.run_id).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded);

    let main_snap = details
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "router_main")
        .ok_or("missing router_main snapshot")?;
    assert_eq!(main_snap.status, NodeRunStatus::Succeeded);
    assert!(matches!(
        main_snap.outputs.get(&PortId::from("port_approve")),
        Some(FlowValue::Json(_))
    ));
    assert_eq!(
        main_snap.outputs.get(&PortId::from("port_fallback")),
        Some(&FlowValue::Skip)
    );

    let approved_snap = details
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "branch_approved")
        .ok_or("missing branch_approved snapshot")?;
    assert_eq!(approved_snap.status, NodeRunStatus::Succeeded);
    assert!(matches!(
        approved_snap.outputs.get(&PortId::from(ports::ROUTER_OUT)),
        Some(FlowValue::Json(_))
    ));

    let fallback_snap = details
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == "branch_fallback")
        .ok_or("missing branch_fallback snapshot")?;
    assert_eq!(fallback_snap.status, NodeRunStatus::Skipped);

    daemon.shutdown().await;
    Ok(())
}

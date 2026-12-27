#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, ApiErrorResponse,
    CliProviderDetector, DataPredicate, DisabledNodeRef, EdgeKind, FlowEdge, FlowGraph,
    FlowGraphUiMeta, FlowId, FlowNode, FlowNodeUiMeta, FlowRoundDef, FlowTurnDef, FlowValue,
    GitSnapshot, HarnessDetection, HarnessId, InvocationBudgets, LoginState, LoopPolicy, NodeId,
    NodeKind, NodePosition, OutputContract, PortId, ProjectSettingsFile, RouterBranchRule,
    RunDetailsResponse, RunStatus, StartRunResponse, StepId, ToolPermissions, ValidateFlowRequest,
    ValidateFlowResponse, ValidationError, WorkspacePaths, default_ports_for_kind, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FAKE_HERMES_AGENT_ID: &str = "agt_val_fake_hermes";
const UNINSTALLED_CODEX_AGENT_ID: &str = "agt_val_uninstalled_codex";

fn nz(v: u32) -> NonZeroU32 {
    NonZeroU32::new(v).unwrap_or(NonZeroU32::MIN)
}

fn fake_harness_bin() -> TestResult<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let script_name = if cfg!(windows) {
        "fake-harness.cmd"
    } else {
        "fake-harness"
    };
    let canonical =
        std::fs::canonicalize(manifest_dir.join("../../tests/fixtures").join(script_name))?;
    Ok(canonical)
}

struct CountingDetector {
    resolved_path: PathBuf,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl CliProviderDetector for CountingDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.resolved_path.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

fn mk_agent_profile(id: &str, name: &str, provider: &str, model: &str) -> AgentProfile {
    AgentProfile {
        id: AgentId::new(id),
        project_id: None,
        name: name.to_owned(),
        role: "Engineer".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new(provider),
            model: model.to_owned(),
            effort: None,
            system_prompt: String::new(),
            main_prompt: String::new(),
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: nz(60),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        created_at_utc_ms: 1,
        updated_at_utc_ms: 1,
        loop_guard: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    }
}

async fn boot_validation_daemon(data_dir: &Path) -> TestResult<(RunningDaemon, Arc<AtomicUsize>)> {
    let calls = Arc::new(AtomicUsize::new(0));
    let detector = Arc::new(CountingDetector {
        resolved_path: fake_harness_bin()?,
        calls: Arc::clone(&calls),
    });
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        detector,
    )
    .await?;
    for profile in [
        mk_agent_profile(
            FAKE_HERMES_AGENT_ID,
            "Val Fake Hermes",
            "Hermes",
            "hermes-default",
        ),
        mk_agent_profile(
            UNINSTALLED_CODEX_AGENT_ID,
            "Val Uninstalled Codex",
            "Codex",
            "gpt-5",
        ),
    ] {
        if daemon.state().db.get_agent(&profile.id).await?.is_none() {
            let _ = persist_global_agent_profile_file_first(
                &daemon.state().db,
                data_dir,
                &profile,
                daemon.state().harness_registry.as_ref(),
                false,
                None,
            )
            .await
            .map_err(|err| format!("failed to seed agent {}: {err:?}", profile.id))?;
        }
    }
    Ok((daemon, calls))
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

fn node(id: &str, kind: NodeKind, turn: Option<&str>) -> FlowNode {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: id.to_owned(),
        position: NodePosition::default(),
        kind,
        inputs,
        outputs,
        ui_meta: turn.map(|tid| FlowNodeUiMeta {
            turn_id: Some(StepId::from(tid)),
            ..Default::default()
        }),
    }
}

fn edge(id: &str, src: &str, sp: &str, dst: &str, dp: &str, kind: EdgeKind) -> FlowEdge {
    FlowEdge {
        id: id.to_owned(),
        source_node: NodeId::from(src),
        source_port: PortId::from(sp),
        target_node: NodeId::from(dst),
        target_port: PortId::from(dp),
        kind,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

fn turn_meta(turn_id: &str) -> FlowGraphUiMeta {
    let sid = StepId::from(turn_id);
    FlowGraphUiMeta {
        turns: vec![FlowTurnDef {
            wait_for_me: None,
            segment: None,
            after_cadence: None,
            inputs: None,
            allow_subflow: None,
            allow_off_round_consults: None,
            question_policy: None,
            id: sid.clone(),
            order_index: 1,
            title: "Step 1".to_owned(),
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
        }],
        rounds: Some(vec![FlowRoundDef {
            id: "round_1".to_owned(),
            order_index: 1,
            short_label: "R1".to_owned(),
            title: "Round 1".to_owned(),
            turn_ids: vec![sid],
            auto_advance: true,
        }]),
        active_round_id: Some("round_1".to_owned()),
        ..Default::default()
    }
}

fn valid_authored_flow(flow_id: &str, ws_root: &Path, max_iterations: u32) -> FlowGraph {
    let mut loop_node = node(
        "loop_1",
        NodeKind::LoopController {
            policy: LoopPolicy {
                max_iterations: nz(max_iterations),
                max_duration_ms: None,
                max_loop_tokens: None,
                max_run_tokens: None,
                break_on_quota_warning: false,
                until_data: vec![DataPredicate::JsonPointerTruthy {
                    port: PortId::from(ports::HARNESS_OUT_RESULT),
                    pointer: "/tests_passed".to_owned(),
                }],
                exit_when: None,
            },
        },
        Some("turn_1"),
    );
    if let Some(m) = loop_node.ui_meta.as_mut() {
        m.loop_member_ids = Some(vec![NodeId::from("worker")]);
    }

    let mut worker = node(
        "worker",
        NodeKind::Agent {
            agent_id: Some(AgentId::new(FAKE_HERMES_AGENT_ID)),
            overrides: Some(AgentOverride {
                main_prompt: Some("#fake pass_on_iteration=1\nok".to_owned()),
                ..AgentOverride::default()
            }),
            output_globs: Vec::new(),
            required_output: None,
        },
        Some("turn_1"),
    );
    if let Some(m) = worker.ui_meta.as_mut() {
        m.parent_loop_id = Some(NodeId::from("loop_1"));
    }

    FlowGraph {
        id: FlowId::from(flow_id),
        name: "Valid Authored Flow".to_owned(),
        description: String::new(),
        nodes: vec![
            node("start", NodeKind::Start {}, None),
            node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root: ws_root.to_path_buf(),
                        commit_sha: String::new(),
                        hidden_ref: "refs/heads/main".to_owned(),
                        diff_asset: None,
                        folder_heads: None,
                    }),
                },
                None,
            ),
            loop_node,
            worker,
            node("end", NodeKind::End {}, None),
        ],
        edges: vec![
            edge(
                "e_ws_loop",
                "ws_in",
                ports::INPUT_OUT,
                "loop_1",
                ports::LOOP_IN,
                EdgeKind::Forward,
            ),
            edge(
                "e_cont",
                "loop_1",
                ports::LOOP_CONTINUE,
                "worker",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            ),
            edge(
                "e_back",
                "worker",
                ports::HARNESS_OUT_RESULT,
                "loop_1",
                ports::LOOP_FEEDBACK,
                EdgeKind::LoopBack,
            ),
        ],
        ui_meta: Some(turn_meta("turn_1")),
    }
}

#[tokio::test]
async fn draft_validate_checks_unsaved_and_stored_without_persistence_or_probes() -> TestResult {
    let tmp = TempDir::new()?;
    let ws_dir = tmp.path().join("ws_validate");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let (daemon, detect_calls) = boot_validation_daemon(&tmp.path().join("data")).await?;

    let stored = valid_authored_flow("flw_val_stored", &ws_dir, 4);
    let (put_st, put_headers, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_val_stored",
        Some(serde_json::to_value(&stored)?),
    )
    .await?;
    assert_eq!(put_st, StatusCode::OK);
    let initial_etag = put_headers.get(header::ETAG).cloned();

    // Missing flow returns 404 when graph is omitted.
    let (missing_st, _, _): (_, _, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_does_not_exist/validate",
        None,
    )
    .await?;
    assert_eq!(missing_st, StatusCode::NOT_FOUND);

    // Empty body and `{}` validate the stored flow.
    let (ok_empty_st, _, ok_empty): (_, _, ValidateFlowResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_val_stored/validate",
        None,
    )
    .await?;
    assert_eq!(ok_empty_st, StatusCode::OK);
    assert!(ok_empty.valid, "errors: {:?}", ok_empty.errors);

    let calls_after_warmup = detect_calls.load(Ordering::SeqCst);
    let (ok_obj_st, _, ok_obj): (_, _, ValidateFlowResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_val_stored/validate",
        Some(json!({})),
    )
    .await?;
    assert_eq!(ok_obj_st, StatusCode::OK);
    assert!(ok_obj.valid);
    assert_eq!(
        detect_calls.load(Ordering::SeqCst),
        calls_after_warmup,
        "validate endpoint must use cached detections without spawning new CLI probes"
    );

    // Draft body validates unsaved errors without persisting or bumping revision.
    let draft = FlowGraph {
        id: FlowId::from("flw_val_stored"),
        name: "Unsaved Draft".to_owned(),
        description: String::new(),
        nodes: vec![
            node(
                "ws_in",
                NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root: ws_dir.clone(),
                        commit_sha: String::new(),
                        hidden_ref: String::new(),
                        diff_asset: None,
                        folder_heads: None,
                    }),
                },
                None,
            ),
            node(
                "missing_agt",
                NodeKind::Agent {
                    agent_id: None,
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                Some("turn_1"),
            ),
            node(
                "codex_node",
                NodeKind::Agent {
                    agent_id: Some(AgentId::new(UNINSTALLED_CODEX_AGENT_ID)),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                Some("turn_1"),
            ),
        ],
        edges: Vec::new(),
        ui_meta: Some(turn_meta("turn_1")),
    };
    let (draft_st, _, draft_res): (_, _, ValidateFlowResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_val_stored/validate",
        Some(serde_json::to_value(ValidateFlowRequest {
            graph: Some(draft.clone()),
        })?),
    )
    .await?;
    assert_eq!(draft_st, StatusCode::OK);
    assert!(!draft_res.valid);
    for code in [
        "missing_start_node",
        "agent_not_chosen",
        "harness_not_installed",
    ] {
        assert!(
            draft_res.errors.iter().any(|d| d.code == code),
            "expected '{code}' in {:?}",
            draft_res.errors
        );
    }

    // Stored flow and version ETag remain untouched, and untouched workspace has no store.db.
    let (get_st, get_headers, fetched): (_, _, FlowGraph) =
        send_json(&daemon, Method::GET, "/api/flows/flw_val_stored", None).await?;
    assert_eq!(get_st, StatusCode::OK);
    assert_eq!(fetched.name, stored.name);
    assert_eq!(get_headers.get(header::ETAG), initial_etag.as_ref());
    assert!(!WorkspacePaths::of(&ws_dir).store_db.exists());

    // Workspace settings disabled_nodes suppresses harness_not_installed on disabled node.
    let ws_paths = WorkspacePaths::of(&ws_dir);
    tokio::fs::create_dir_all(&ws_paths.root).await?;
    let settings = ProjectSettingsFile {
        disabled_nodes: Some(vec![DisabledNodeRef {
            flow_id: FlowId::from("flw_val_stored"),
            node_id: NodeId::from("codex_node"),
        }]),
        ..Default::default()
    };
    tokio::fs::write(
        &ws_paths.settings_file,
        serde_json::to_vec_pretty(&settings)?,
    )
    .await?;
    let (dis_st, _, dis_res): (_, _, ValidateFlowResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_val_stored/validate",
        Some(serde_json::to_value(ValidateFlowRequest {
            graph: Some(draft),
        })?),
    )
    .await?;
    assert_eq!(dis_st, StatusCode::OK);
    assert!(
        !dis_res
            .errors
            .iter()
            .any(|d| d.code == "harness_not_installed"),
        "disabled node must not report harness_not_installed: {:?}",
        dis_res.errors
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn wip_put_allows_semantic_errors_while_rejecting_end_connections_and_duplicates()
-> TestResult {
    let tmp = TempDir::new()?;
    let (daemon, _) = boot_validation_daemon(&tmp.path().join("data")).await?;

    // Semantic errors (missing Start, missing agent, uninstalled harness, router without default,
    // missing node turn) are permitted on WIP PUT /api/flows/{id}.
    let wip_graph = FlowGraph {
        id: FlowId::from("flw_wip_draft"),
        name: "WIP Draft".to_owned(),
        description: String::new(),
        nodes: vec![
            node(
                "unassigned",
                NodeKind::Agent {
                    agent_id: None,
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                None,
            ),
            node(
                "uninstalled",
                NodeKind::Agent {
                    agent_id: Some(AgentId::new(UNINSTALLED_CODEX_AGENT_ID)),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                None,
            ),
            node(
                "router_no_default",
                NodeKind::Router {
                    route_field: Some("tag".to_owned()),
                    routes: vec![RouterBranchRule {
                        id: "only".to_owned(),
                        label: None,
                        when: Some("tag == 'fast'".to_owned()),
                        is_default: false,
                        target_port: None,
                    }],
                },
                None,
            ),
        ],
        edges: Vec::new(),
        ui_meta: Some(turn_meta("turn_1")),
    };
    let (wip_st, _, saved_wip): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_wip_draft",
        Some(serde_json::to_value(&wip_graph)?),
    )
    .await?;
    assert_eq!(wip_st, StatusCode::OK);
    assert_eq!(saved_wip.nodes.len(), 3);

    // End connection still rejected with 422 InvalidEndConnection.
    let end_err_graph = FlowGraph {
        id: FlowId::from("flw_bad_end"),
        name: "Bad End".to_owned(),
        description: String::new(),
        nodes: vec![
            node("start", NodeKind::Start {}, None),
            node("end", NodeKind::End {}, None),
        ],
        edges: vec![edge(
            "e_end",
            "start",
            ports::START_OUT,
            "end",
            ports::END_IN,
            EdgeKind::Forward,
        )],
        ui_meta: None,
    };
    let (end_st, _, end_err): (_, _, ApiErrorResponse) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_bad_end",
        Some(serde_json::to_value(&end_err_graph)?),
    )
    .await?;
    assert_eq!(end_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        end_err.validation_errors,
        vec![ValidationError::InvalidEndConnection {
            edge_id: "e_end".to_owned(),
            node_id: NodeId::from("end"),
        }]
    );

    // Duplicate node ID and duplicate edge ID still rejected with 422.
    let dup_node_graph = FlowGraph {
        id: FlowId::from("flw_dup_node"),
        name: "Dup Node".to_owned(),
        description: String::new(),
        nodes: vec![
            node("dup", NodeKind::Start {}, None),
            node("dup", NodeKind::End {}, None),
        ],
        edges: Vec::new(),
        ui_meta: None,
    };
    let (dn_st, _, dn_err): (_, _, ApiErrorResponse) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_dup_node",
        Some(serde_json::to_value(&dup_node_graph)?),
    )
    .await?;
    assert_eq!(dn_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        dn_err.validation_errors,
        vec![ValidationError::DuplicateNodeId {
            node_id: NodeId::from("dup"),
        }]
    );

    let dup_edge_graph = FlowGraph {
        id: FlowId::from("flw_dup_edge"),
        name: "Dup Edge".to_owned(),
        description: String::new(),
        nodes: vec![
            node(
                "in_1",
                NodeKind::Input {
                    value: FlowValue::Text("hi".to_owned()),
                },
                None,
            ),
            node(
                "a_1",
                NodeKind::Agent {
                    agent_id: None,
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                None,
            ),
        ],
        edges: vec![
            edge(
                "e_same",
                "in_1",
                ports::INPUT_OUT,
                "a_1",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            ),
            edge(
                "e_same",
                "in_1",
                ports::INPUT_OUT,
                "a_1",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            ),
        ],
        ui_meta: None,
    };
    let (de_st, _, de_err): (_, _, ApiErrorResponse) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_dup_edge",
        Some(serde_json::to_value(&dup_edge_graph)?),
    )
    .await?;
    assert_eq!(de_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        de_err.validation_errors,
        vec![ValidationError::DuplicateEdgeId {
            edge_id: "e_same".to_owned(),
        }]
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn launch_allows_warning_only_flow_and_rejects_semantic_errors_with_422() -> TestResult {
    let tmp = TempDir::new()?;
    let ws_dir = tmp.path().join("ws_launch");
    tokio::fs::create_dir_all(&ws_dir).await?;
    let (daemon, _) = boot_validation_daemon(&tmp.path().join("data")).await?;

    // 1. Warning-only flow (loop max_iterations = 12 > 10) validates with valid=true and launches.
    let warn_flow = valid_authored_flow("flw_warn_launch", &ws_dir, 12);
    let (put_warn_st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_warn_launch",
        Some(serde_json::to_value(&warn_flow)?),
    )
    .await?;
    assert_eq!(put_warn_st, StatusCode::OK);

    let (val_st, _, val_res): (_, _, ValidateFlowResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_warn_launch/validate",
        None,
    )
    .await?;
    assert_eq!(val_st, StatusCode::OK);
    assert!(val_res.valid, "errors: {:?}", val_res.errors);
    assert!(
        val_res
            .warnings
            .iter()
            .any(|w| w.code == "loop_max_iterations_high")
    );

    let (launch_ok_st, _, started): (_, _, StartRunResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_warn_launch/runs",
        Some(json!({ "workspace_root": ws_dir })),
    )
    .await?;
    assert_eq!(launch_ok_st, StatusCode::ACCEPTED);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (det_st, _, details): (_, _, RunDetailsResponse) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", started.run_id),
            None,
        )
        .await?;
        assert_eq!(det_st, StatusCode::OK);
        if matches!(
            details.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            assert_eq!(details.summary.status, RunStatus::Succeeded);
            break;
        }
        if Instant::now() > deadline {
            return Err("timed out waiting for warning-only flow run".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 2. WIP invalid flow saves via PUT, then fails launch with 422 + structured diagnostics.
    let invalid_flow = FlowGraph {
        id: FlowId::from("flw_err_launch"),
        name: "Invalid Launch".to_owned(),
        description: String::new(),
        nodes: vec![
            node("start", NodeKind::Start {}, None),
            node(
                "unassigned",
                NodeKind::Agent {
                    agent_id: None,
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                Some("turn_1"),
            ),
            node(
                "router_bad",
                NodeKind::Router {
                    route_field: Some("tag".to_owned()),
                    routes: vec![RouterBranchRule {
                        id: "fast".to_owned(),
                        label: None,
                        when: Some("tag == 'fast'".to_owned()),
                        is_default: false,
                        target_port: None,
                    }],
                },
                Some("turn_1"),
            ),
            node("end", NodeKind::End {}, None),
        ],
        edges: Vec::new(),
        ui_meta: Some(turn_meta("turn_1")),
    };
    let (put_inv_st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_err_launch",
        Some(serde_json::to_value(&invalid_flow)?),
    )
    .await?;
    assert_eq!(put_inv_st, StatusCode::OK);

    let (launch_err_st, _, launch_err): (_, _, ApiErrorResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flows/flw_err_launch/runs",
        Some(json!({ "workspace_root": ws_dir })),
    )
    .await?;
    assert_eq!(launch_err_st, StatusCode::UNPROCESSABLE_ENTITY);
    let fields = launch_err.fields.unwrap_or_default();
    assert!(
        fields.iter().any(|f| f.code == "agent_not_chosen"),
        "expected agent_not_chosen in {fields:?}"
    );
    assert!(
        fields
            .iter()
            .any(|f| f.code == "non_exhaustive_conditional_branches"),
        "expected non_exhaustive_conditional_branches in {fields:?}"
    );

    daemon.shutdown().await;
    Ok(())
}

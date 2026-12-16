#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{collections::BTreeSet, num::NonZeroU32, path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentCategory, AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, ApiErrorEnvelope,
    CliProviderDetector, ConcurrencyConflictPayload, CreateAgentProfileRequest,
    CreateProjectRequest, EdgeInteraction, EdgeKind, EntityVersionDetail, EntityVersionSummary,
    FlowEdge, FlowGraph, FlowGraphUiMeta, FlowId, FlowNode, FlowNodeUiMeta, FlowRoundDef,
    FlowSummary, FlowTurnDef, FlowValue, HarnessDetection, HarnessId, InvocationBudgets,
    LoginState, MAX_KEPT_VERSIONS, NodeId, NodeKind, NodePosition, OutputContract, OutputKind,
    PlanQuotaWindow, PortId, Project, RecentlyDeletedItem, StepId, ToolPermissions,
    UpdateAgentProfileRequest, VersionDiffResponse, VersionedEntityKind, WorkspacePaths,
    default_ports_for_kind, now_utc_ms, ports,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    definition_trash::{TRASH_RETENTION_MS, sweep_expired_trash},
    start_daemon_with_detector,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sqlx::Row;
use tempfile::TempDir;
use tower::ServiceExt;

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
        }]
    }
}

async fn boot_daemon(data_dir: &Path) -> TestResult<RunningDaemon> {
    let daemon = start_daemon_with_detector(
        DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            port: 0,
            max_concurrency: 2,
            ..DaemonConfig::default()
        },
        Arc::new(StaticDetector),
    )
    .await?;
    Ok(daemon)
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    if_match: Option<&str>,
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
    if let Some(etag) = if_match {
        builder = builder.header(header::IF_MATCH, etag);
    }
    let resp = daemon
        .router()
        .oneshot(builder.body(Body::from(body))?)
        .await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await?.to_vec();
    Ok((status, headers, bytes))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    if_match: Option<&str>,
    payload: Option<Value>,
) -> TestResult<(StatusCode, HeaderMap, T)> {
    let (status, headers, bytes) = send(daemon, method.clone(), uri, if_match, payload).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "{method} {uri} -> {status}: parse error ({err}): {}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, headers, parsed))
}

fn etag_str(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::ETAG).and_then(|v| v.to_str().ok())
}

fn default_tools() -> ToolPermissions {
    ToolPermissions {
        read: true,
        edit: false,
        shell: false,
        web: false,
        library_item_ids: vec![],
    }
}

fn default_budgets() -> InvocationBudgets {
    InvocationBudgets {
        timeout_secs: NonZeroU32::new(60).unwrap_or(NonZeroU32::MIN),
        max_turns: None,
        max_consults: None,
    }
}

fn agent_create_req(name: &str, system_prompt: &str, model: &str) -> CreateAgentProfileRequest {
    CreateAgentProfileRequest {
        project_id: None,
        name: name.to_owned(),
        role: "Builder".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: model.to_owned(),
            effort: None,
            system_prompt: system_prompt.to_owned(),
            main_prompt: "Execute the task.".to_owned(),
            tools: default_tools(),
        },
        output_contract: OutputContract::Any,
        budgets: default_budgets(),
        ui_meta: None,
    }
}

fn agent_update_req(name: &str, system_prompt: &str, model: &str) -> UpdateAgentProfileRequest {
    UpdateAgentProfileRequest {
        name: name.to_owned(),
        role: "Builder".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: model.to_owned(),
            effort: None,
            system_prompt: system_prompt.to_owned(),
            main_prompt: "Execute the task.".to_owned(),
            tools: default_tools(),
        },
        output_contract: OutputContract::Any,
        budgets: default_budgets(),
        ui_meta: None,
    }
}

fn sample_flow(id: &str, name: &str, turn_title: &str) -> FlowGraph {
    let start_kind = NodeKind::Start {};
    let brief_kind = NodeKind::Input {
        value: FlowValue::Text("Brief".to_owned()),
    };
    let worker_kind = NodeKind::Agent {
        agent_id: Some(AgentId::new("agt_cli_claude")),
        overrides: None,
        output_globs: Vec::new(),
        required_output: None,
    };
    let end_kind = NodeKind::End {};
    let (s_in, s_out) = default_ports_for_kind(&start_kind);
    let (b_in, b_out) = default_ports_for_kind(&brief_kind);
    let (w_in, w_out) = default_ports_for_kind(&worker_kind);
    let (e_in, e_out) = default_ports_for_kind(&end_kind);

    FlowGraph {
        id: FlowId::new(id),
        name: name.to_owned(),
        description: "Versioned flow".to_owned(),
        nodes: vec![
            FlowNode {
                id: NodeId::from("node_start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 0.0, y: 0.0 },
                kind: start_kind,
                inputs: s_in,
                outputs: s_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("input_brief"),
                label: "Brief".to_owned(),
                position: NodePosition { x: 160.0, y: 0.0 },
                kind: brief_kind,
                inputs: b_in,
                outputs: b_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("node_worker"),
                label: "Worker".to_owned(),
                position: NodePosition { x: 320.0, y: 0.0 },
                kind: worker_kind,
                inputs: w_in,
                outputs: w_out,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: Some(StepId::from("step_1")),
                    round_id: Some("round_1".to_owned()),
                    ..Default::default()
                }),
            },
            FlowNode {
                id: NodeId::from("node_end"),
                label: "End".to_owned(),
                position: NodePosition { x: 560.0, y: 0.0 },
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
        }],
        ui_meta: Some(FlowGraphUiMeta {
            turns: vec![FlowTurnDef {
                id: StepId::from("step_1"),
                order_index: 0,
                title: turn_title.to_owned(),
                description: "Run worker".to_owned(),
                output_name: Some("worker_output".to_owned()),
                output_kind: Some(OutputKind::Text),
                conversation_turns: None,
                gate: None,
                requires: None,
                app_tools: None,
            }],
            is_template: false,
            template_badge: None,
            rounds: Some(vec![FlowRoundDef {
                id: "round_1".to_owned(),
                order_index: 0,
                short_label: "R1".to_owned(),
                title: "Main Round".to_owned(),
                turn_ids: vec![StepId::from("step_1")],
                auto_advance: false,
            }]),
            active_round_id: Some("round_1".to_owned()),
            engine_class: Some("TurnRoundFlowEngine".to_owned()),
            config_file_path: Some(format!("flows/{id}.json")),
        }),
    }
}

async fn sqlite_table_names(daemon: &RunningDaemon) -> TestResult<BTreeSet<String>> {
    let rows = sqlx::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(daemon.state().db.pool())
    .await?;
    let mut names = BTreeSet::new();
    for row in rows {
        names.insert(row.try_get::<String, _>("name")?);
    }
    Ok(names)
}

#[tokio::test]
async fn agent_and_flow_edit_twice_then_restore_v1_as_v4() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    // --- Global agent: save v1, edit twice (v2, v3), restore v1 -> v4 ---
    let (st, hdrs, created): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Versioned Worker",
            "v1 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(etag_str(&hdrs), Some("\"1\""));
    let agent_url = format!("/api/agents/{}", created.id);

    let (st, hdrs, _): (_, _, AgentProfile) =
        send_json(&daemon, Method::GET, &agent_url, None, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"1\""));

    let (st, hdrs, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Versioned Worker",
            "v2 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));

    let (st, hdrs, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"2\""),
        Some(serde_json::to_value(agent_update_req(
            "Versioned Worker",
            "v2 prompt",
            "claude-opus-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"3\""));

    // Corrupt file in .history is skipped with warning, does not break reads.
    let hist_dir = data_dir
        .path()
        .join("agents")
        .join(".history")
        .join(created.id.as_str());
    std::fs::write(hist_dir.join("99.json"), "{not-valid-json")?;

    let (st, _, versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
    assert_eq!(versions[2].summary, "First kept version.");
    assert!(
        versions[1].summary.contains("system prompt"),
        "{}",
        versions[1].summary
    );
    assert!(
        versions[0].summary.contains("model"),
        "{}",
        versions[0].summary
    );

    let (st, _, detail_v1): (_, _, EntityVersionDetail) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions/1"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail_v1.version.revision, 1);
    assert_eq!(detail_v1.definition["system_prompt"], "v1 prompt");

    let (st, _, diff): (_, _, VersionDiffResponse) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions/diff?from=1&to=3"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!((diff.from, diff.to), (1, 3));
    let diff_fields: BTreeSet<&str> = diff.entries.iter().map(|e| e.field.as_str()).collect();
    assert!(diff_fields.contains("system_prompt") && diff_fields.contains("model"));

    // Set app-only state (avatar_file, archived, quota_windows) on the current row before restore.
    let expected_quota = vec![PlanQuotaWindow {
        label: "5h".to_owned(),
        used_percent: 42,
        reset_note: "resets soon".to_owned(),
    }];
    let mut row_with_state = daemon
        .state()
        .db
        .get_agent(&created.id)
        .await?
        .ok_or("missing agent before restore")?;
    let meta = row_with_state
        .ui_meta
        .get_or_insert_with(|| AgentUiMetadata {
            category: AgentCategory::Dev,
            archived: false,
            icon_glyph: None,
            icon_color: None,
            brain_write: false,
            stop_on_repeat: false,
            fallback_models: Vec::new(),
            fallback_when_judging: false,
            quota_windows: Vec::new(),
            backing_kind: None,
            harness_class: None,
            config_file_path: None,
            capabilities: None,
            context_mode: None,
            env_names: None,
            sort_index: None,
            avatar_file: None,
        });
    meta.avatar_file = Some("worker.png".to_owned());
    meta.archived = true;
    meta.quota_windows.clone_from(&expected_quota);
    let _ = daemon
        .state()
        .db
        .update_agent_with_hash(&row_with_state, "test-hash")
        .await?;

    // Restore revision 1 -> revision 4 with revisions 2 and 3 intact
    let (st, hdrs, restored): (_, _, EntityVersionDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("{agent_url}/versions/1/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"4\""));
    assert_eq!(restored.version.revision, 4);
    assert_eq!(restored.version.restored_from, Some(1));

    let (st, hdrs, current_agent): (_, _, AgentProfile) =
        send_json(&daemon, Method::GET, &agent_url, None, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"4\""));
    let restored_meta = current_agent
        .ui_meta
        .as_ref()
        .ok_or("missing ui_meta after restore")?;
    assert_eq!(restored_meta.avatar_file.as_deref(), Some("worker.png"));
    assert!(restored_meta.archived);
    assert_eq!(restored_meta.quota_windows, expected_quota);
    match current_agent.runtime {
        AgentRuntimeConfig::CliHarness {
            system_prompt,
            model,
            ..
        } => {
            assert_eq!(system_prompt, "v1 prompt");
            assert_eq!(model, "claude-sonnet-4-6");
        }
        AgentRuntimeConfig::CustomProgram { .. } => return Err("unexpected runtime".into()),
    }

    let (_, _, after_restore): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        after_restore.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![4, 3, 2, 1]
    );
    assert_eq!(after_restore[0].restored_from, Some(1));

    // Unknown agent or revision -> 404
    let (st, _, _) = send(
        &daemon,
        Method::GET,
        "/api/agents/agt_missing/versions",
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = send(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions/77"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // --- Flow: save v1, edit twice (v2, v3), restore v1 -> v4 ---
    let flow_url = "/api/flows/flw_ver_demo";
    let (st, hdrs, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        None,
        Some(serde_json::to_value(sample_flow(
            "flw_ver_demo",
            "Flow V1",
            "Plan",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"1\""));

    let (st, hdrs, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        Some("\"1\""),
        Some(serde_json::to_value(sample_flow(
            "flw_ver_demo",
            "Flow V1",
            "Design",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));

    let (st, hdrs, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        Some("\"2\""),
        Some(serde_json::to_value(sample_flow(
            "flw_ver_demo",
            "Flow V3",
            "Build",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"3\""));

    let (st, hdrs, restored_flow): (_, _, EntityVersionDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("{flow_url}/versions/1/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"4\""));
    assert_eq!(restored_flow.version.revision, 4);
    assert_eq!(restored_flow.version.restored_from, Some(1));

    let (_, hdrs, fetched_flow): (_, _, FlowGraph) =
        send_json(&daemon, Method::GET, flow_url, None, None).await?;
    assert_eq!(etag_str(&hdrs), Some("\"4\""));
    assert_eq!(fetched_flow.name, "Flow V1");

    let (_, _, flow_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{flow_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        flow_versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![4, 3, 2, 1]
    );
    assert_eq!(flow_versions[3].summary, "First kept version.");
    assert_eq!(flow_versions[0].restored_from, Some(1));

    daemon.shutdown().await;
    Ok(())
}

const TINY_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde";

async fn send_bytes(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await?.to_vec();
    Ok((status, bytes))
}

#[tokio::test]
async fn trash_delete_list_restore_with_history_and_avatar_and_restart_isolation() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;
    let tables_before = sqlite_table_names(&daemon).await?;

    // 1. Global agent with two versions and an avatar picture
    let (st, _, agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Trashable Agent",
            "v1 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let agent_url = format!("/api/agents/{}", agent.id);
    let (st, _) = send_bytes(
        &daemon,
        Method::POST,
        &format!("{agent_url}/avatar"),
        "image/png",
        TINY_PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Trashable Agent",
            "v2 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // 2. Flow with two versions
    let flow_id = "flw_trash_roundtrip";
    let flow_url = format!("/api/flows/{flow_id}");
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &flow_url,
        None,
        Some(serde_json::to_value(sample_flow(
            flow_id,
            "Trashable Flow",
            "Step One",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &flow_url,
        Some("\"1\""),
        Some(serde_json::to_value(sample_flow(
            flow_id,
            "Trashable Flow",
            "Step Two",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // Delete agent first, then flow (ensure distinct timestamps for newest-first check)
    let (st, _, _) = send(&daemon, Method::DELETE, &agent_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (st, _, _) = send(&daemon, Method::DELETE, &flow_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let agent_trash = data_dir
        .path()
        .join("agents/.trash")
        .join(agent.id.as_str());
    let flow_trash = data_dir.path().join("flows/.trash").join(flow_id);
    assert!(agent_trash.join("definition.json").is_file());
    assert!(agent_trash.join("deleted.json").is_file());
    assert!(agent_trash.join("history/2.json").is_file());
    assert!(
        agent_trash
            .join(format!("{}.avatar.png", agent.id))
            .is_file()
    );
    assert!(
        !data_dir
            .path()
            .join("agents")
            .join(format!("{}.json", agent.id))
            .exists()
    );
    assert!(flow_trash.join("definition.json").is_file());
    assert!(flow_trash.join("history/2.json").is_file());

    // Malformed trash entry must be skipped without breaking GET /api/deleted-items
    let corrupt_dir = data_dir.path().join("agents/.trash/agt_corrupt");
    std::fs::create_dir_all(&corrupt_dir)?;
    std::fs::write(corrupt_dir.join("definition.json"), "{}")?;
    std::fs::write(corrupt_dir.join("deleted.json"), "not-json")?;

    // Neither trashed definition appears in live lists, even after a daemon restart
    daemon.shutdown().await;
    let daemon = boot_daemon(data_dir.path()).await?;

    let (_, _, agents): (_, _, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None, None).await?;
    assert!(!agents.iter().any(|a| a.id == agent.id));
    let (_, _, flows): (_, _, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None, None).await?;
    assert!(!flows.iter().any(|f| f.id.as_str() == flow_id));

    let (st, _, deleted): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[0].kind, VersionedEntityKind::Flow);
    assert_eq!(deleted[0].id, flow_id);
    assert_eq!(deleted[1].kind, VersionedEntityKind::Agent);
    assert_eq!(deleted[1].id, agent.id.as_str());

    // Restore agent: profile, both versions (no new version), and avatar bytes all return
    let (st, hdrs, restored_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/agent/{}/restore", agent.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    assert_eq!(restored_agent.name, "Trashable Agent");
    assert_eq!(
        restored_agent
            .ui_meta
            .as_ref()
            .and_then(|m| m.avatar_file.as_deref()),
        Some(format!("{}.avatar.png", agent.id).as_str())
    );
    let (_, _, agent_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        agent_versions
            .iter()
            .map(|v| v.revision)
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
    let (st, _, avatar_bytes) = send(
        &daemon,
        Method::GET,
        &format!("{agent_url}/avatar"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(avatar_bytes, TINY_PNG);

    // Restore flow: graph and both versions return without recording a new version
    let (st, hdrs, restored_flow): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/flow/{flow_id}/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    assert_eq!(restored_flow.name, "Trashable Flow");
    let (_, _, flow_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{flow_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        flow_versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![2, 1]
    );

    let (_, _, remaining): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert!(remaining.is_empty());

    assert_eq!(sqlite_table_names(&daemon).await?, tables_before);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn trash_conflicts_purge_sweep_and_project_agent_bypass() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    // 1. Name taken in between (case-insensitive) refuses restore with 409, then purge removes it
    let (_, _, orig): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Unique Name",
            "prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", orig.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let (st, _, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "unique name",
            "other prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, conflict): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/agent/{}/restore", orig.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(conflict.fields.iter().any(|f| f.field == "name"));

    // Flow id taken in between refuses restore with 409
    let flow_id = "flw_conflict_id";
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        None,
        Some(serde_json::to_value(sample_flow(flow_id, "Flow A", "T1"))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/flows/{flow_id}"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        None,
        Some(serde_json::to_value(sample_flow(flow_id, "Flow B", "T1"))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, id_conflict): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/flow/{flow_id}/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(id_conflict.fields.iter().any(|f| f.field == "id"));

    // Purge permanently deletes the entry (204) and second purge is 404
    let purge_url = format!("/api/deleted-items/agent/{}", orig.id);
    let (st, _, _) = send(&daemon, Method::DELETE, &purge_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(
        !data_dir
            .path()
            .join("agents/.trash")
            .join(orig.id.as_str())
            .exists()
    );
    let (st, _, _) = send(&daemon, Method::DELETE, &purge_url, None, None).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/deleted-items/flow/{flow_id}"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // 2. Project agent delete leaves no trash and removes its workspace history folder
    let (st, _, project): (_, _, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        None,
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Trash WS".to_owned(),
            root_path: ws_dir.path().to_string_lossy().into_owned(),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let mut proj_req = agent_create_req("Scoped Bot", "p1", "claude-sonnet-4-6");
    proj_req.project_id = Some(project.id);
    let (st, _, proj_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(proj_req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let Some(ws_history) = WorkspacePaths::of(ws_dir.path()).agent_history_dir(&proj_agent.id)
    else {
        return Err("expected project agent history path".into());
    };
    assert!(ws_history.join("1.json").is_file());
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", proj_agent.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(!ws_history.exists());
    assert!(
        !data_dir
            .path()
            .join("agents/.trash")
            .join(proj_agent.id.as_str())
            .exists()
    );

    // 3. 30-day sweep: GET changes no state; startup sweep drops 31-day-old entry, keeps fresh
    let (_, _, old_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Old One",
            "p",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let (_, _, fresh_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Fresh One",
            "p",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let _ = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", old_agent.id),
        None,
        None,
    )
    .await?;
    let _ = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", fresh_agent.id),
        None,
        None,
    )
    .await?;

    let old_meta_path = data_dir
        .path()
        .join("agents/.trash")
        .join(old_agent.id.as_str())
        .join("deleted.json");
    let expired_ts = now_utc_ms() - TRASH_RETENTION_MS - (24 * 60 * 60 * 1000);
    std::fs::write(
        &old_meta_path,
        serde_json::to_string(&serde_json::json!({
            "deleted_at_utc_ms": expired_ts,
            "name": "Old One"
        }))?,
    )?;

    // GET must not mutate or sweep expired items
    let (_, _, before_restart): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(before_restart.len(), 2);
    assert!(old_meta_path.is_file());

    // Restart runs the startup sweep: 31-day-old entry removed, fresh entry kept
    daemon.shutdown().await;
    let daemon = boot_daemon(data_dir.path()).await?;
    let (_, _, after_restart): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(after_restart.len(), 1);
    assert_eq!(after_restart[0].id, fresh_agent.id.as_str());
    assert!(!old_meta_path.exists());

    // Direct clock-injected sweep removes the fresh entry once 31 days have passed
    let removed = sweep_expired_trash(
        data_dir.path(),
        now_utc_ms() + TRASH_RETENTION_MS + (24 * 60 * 60 * 1000),
    )
    .await?;
    assert_eq!(removed, 1);
    let (_, _, after_sweep): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert!(after_sweep.is_empty());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn two_writers_if_match_conflict_and_unconditional_put() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    // Agent two-writer conflict
    let (_, _, created): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Shared Worker",
            "initial prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let agent_url = format!("/api/agents/{}", created.id);

    // Writer A saves with If-Match: "1"
    let (st, hdrs, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Shared Worker",
            "writer A prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));

    // Writer B saves with stale If-Match: "1" -> 409 ConcurrencyConflictPayload, nothing written
    let (st, _, conflict): (_, _, ConcurrencyConflictPayload) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Shared Worker",
            "writer B prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(conflict.current_revision, 2);
    assert!(
        conflict.summary.contains("system prompt"),
        "{}",
        conflict.summary
    );
    assert!(conflict.changes.iter().any(|c| c.field == "system_prompt"));

    let (_, hdrs, still_a): (_, _, AgentProfile) =
        send_json(&daemon, Method::GET, &agent_url, None, None).await?;
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    match still_a.runtime {
        AgentRuntimeConfig::CliHarness { system_prompt, .. } => {
            assert_eq!(system_prompt, "writer A prompt")
        }
        AgentRuntimeConfig::CustomProgram { .. } => return Err("unexpected runtime".into()),
    }

    // PUT without If-Match succeeds
    let (st, hdrs, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        None,
        Some(serde_json::to_value(agent_update_req(
            "Shared Worker",
            "unconditional prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"3\""));

    // Flow two-writer conflict
    let flow_url = "/api/flows/flw_conflict";
    let (_, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        None,
        Some(serde_json::to_value(sample_flow(
            "flw_conflict",
            "Shared Flow",
            "Draft",
        ))?),
    )
    .await?;
    let (st, hdrs, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        Some("\"1\""),
        Some(serde_json::to_value(sample_flow(
            "flw_conflict",
            "Shared Flow",
            "Review",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));

    let (st, _, flow_conflict): (_, _, ConcurrencyConflictPayload) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        Some("\"1\""),
        Some(serde_json::to_value(sample_flow(
            "flw_conflict",
            "Shared Flow",
            "Stale",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(flow_conflict.current_revision, 2);
    assert!(
        flow_conflict
            .changes
            .iter()
            .any(|c| c.field == "turns[step_1].title")
    );

    let (st, hdrs, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        None,
        Some(serde_json::to_value(sample_flow(
            "flw_conflict",
            "Shared Flow",
            "Forced",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"3\""));

    // If-Match: * counts as a match
    let (st, hdrs, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        Some("*"),
        Some(serde_json::to_value(sample_flow(
            "flw_conflict",
            "Shared Flow",
            "Star Match",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"4\""));

    // Malformed If-Match returns 400 Bad Request, not 409 Conflict
    let (st, _, bad_body) = send(
        &daemon,
        Method::PUT,
        flow_url,
        Some("\"not-a-rev\""),
        Some(serde_json::to_value(sample_flow(
            "flw_conflict",
            "Shared Flow",
            "Malformed",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let bad_text = String::from_utf8_lossy(&bad_body);
    assert!(
        bad_text.contains("If-Match"),
        "expected clear error: {bad_text}"
    );

    daemon.shutdown().await;
    Ok(())
}

const TINY_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde";

async fn send_bytes(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await?.to_vec();
    Ok((status, bytes))
}

#[tokio::test]
async fn trash_delete_list_restore_with_history_and_avatar_and_restart_isolation() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;
    let tables_before = sqlite_table_names(&daemon).await?;

    // 1. Global agent with two versions and an avatar picture
    let (st, _, agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Trashable Agent",
            "v1 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let agent_url = format!("/api/agents/{}", agent.id);
    let (st, _) = send_bytes(
        &daemon,
        Method::POST,
        &format!("{agent_url}/avatar"),
        "image/png",
        TINY_PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Trashable Agent",
            "v2 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // 2. Flow with two versions
    let flow_id = "flw_trash_roundtrip";
    let flow_url = format!("/api/flows/{flow_id}");
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &flow_url,
        None,
        Some(serde_json::to_value(sample_flow(
            flow_id,
            "Trashable Flow",
            "Step One",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &flow_url,
        Some("\"1\""),
        Some(serde_json::to_value(sample_flow(
            flow_id,
            "Trashable Flow",
            "Step Two",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // Delete agent first, then flow (ensure distinct timestamps for newest-first check)
    let (st, _, _) = send(&daemon, Method::DELETE, &agent_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (st, _, _) = send(&daemon, Method::DELETE, &flow_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let agent_trash = data_dir
        .path()
        .join("agents/.trash")
        .join(agent.id.as_str());
    let flow_trash = data_dir.path().join("flows/.trash").join(flow_id);
    assert!(agent_trash.join("definition.json").is_file());
    assert!(agent_trash.join("deleted.json").is_file());
    assert!(agent_trash.join("history/2.json").is_file());
    assert!(
        agent_trash
            .join(format!("{}.avatar.png", agent.id))
            .is_file()
    );
    assert!(
        !data_dir
            .path()
            .join("agents")
            .join(format!("{}.json", agent.id))
            .exists()
    );
    assert!(flow_trash.join("definition.json").is_file());
    assert!(flow_trash.join("history/2.json").is_file());

    // Malformed trash entry must be skipped without breaking GET /api/deleted-items
    let corrupt_dir = data_dir.path().join("agents/.trash/agt_corrupt");
    std::fs::create_dir_all(&corrupt_dir)?;
    std::fs::write(corrupt_dir.join("definition.json"), "{}")?;
    std::fs::write(corrupt_dir.join("deleted.json"), "not-json")?;

    // Neither trashed definition appears in live lists, even after a daemon restart
    daemon.shutdown().await;
    let daemon = boot_daemon(data_dir.path()).await?;

    let (_, _, agents): (_, _, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None, None).await?;
    assert!(!agents.iter().any(|a| a.id == agent.id));
    let (_, _, flows): (_, _, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None, None).await?;
    assert!(!flows.iter().any(|f| f.id.as_str() == flow_id));

    let (st, _, deleted): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[0].kind, VersionedEntityKind::Flow);
    assert_eq!(deleted[0].id, flow_id);
    assert_eq!(deleted[1].kind, VersionedEntityKind::Agent);
    assert_eq!(deleted[1].id, agent.id.as_str());

    // Restore agent: profile, both versions (no new version), and avatar bytes all return
    let (st, hdrs, restored_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/agent/{}/restore", agent.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    assert_eq!(restored_agent.name, "Trashable Agent");
    assert_eq!(
        restored_agent
            .ui_meta
            .as_ref()
            .and_then(|m| m.avatar_file.as_deref()),
        Some(format!("{}.avatar.png", agent.id).as_str())
    );
    let (_, _, agent_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        agent_versions
            .iter()
            .map(|v| v.revision)
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
    let (st, _, avatar_bytes) = send(
        &daemon,
        Method::GET,
        &format!("{agent_url}/avatar"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(avatar_bytes, TINY_PNG);

    // Restore flow: graph and both versions return without recording a new version
    let (st, hdrs, restored_flow): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/flow/{flow_id}/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    assert_eq!(restored_flow.name, "Trashable Flow");
    let (_, _, flow_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{flow_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        flow_versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![2, 1]
    );

    let (_, _, remaining): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert!(remaining.is_empty());

    assert_eq!(sqlite_table_names(&daemon).await?, tables_before);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn trash_conflicts_purge_sweep_and_project_agent_bypass() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    // 1. Name taken in between (case-insensitive) refuses restore with 409, then purge removes it
    let (_, _, orig): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Unique Name",
            "prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", orig.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let (st, _, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "unique name",
            "other prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, conflict): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/agent/{}/restore", orig.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(conflict.fields.iter().any(|f| f.field == "name"));

    // Flow id taken in between refuses restore with 409
    let flow_id = "flw_conflict_id";
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        None,
        Some(serde_json::to_value(sample_flow(flow_id, "Flow A", "T1"))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/flows/{flow_id}"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        None,
        Some(serde_json::to_value(sample_flow(flow_id, "Flow B", "T1"))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, id_conflict): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/flow/{flow_id}/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(id_conflict.fields.iter().any(|f| f.field == "id"));

    // Purge permanently deletes the entry (204) and second purge is 404
    let purge_url = format!("/api/deleted-items/agent/{}", orig.id);
    let (st, _, _) = send(&daemon, Method::DELETE, &purge_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(
        !data_dir
            .path()
            .join("agents/.trash")
            .join(orig.id.as_str())
            .exists()
    );
    let (st, _, _) = send(&daemon, Method::DELETE, &purge_url, None, None).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/deleted-items/flow/{flow_id}"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // 2. Project agent delete leaves no trash and removes its workspace history folder
    let (st, _, project): (_, _, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        None,
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Trash WS".to_owned(),
            root_path: ws_dir.path().to_string_lossy().into_owned(),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let mut proj_req = agent_create_req("Scoped Bot", "p1", "claude-sonnet-4-6");
    proj_req.project_id = Some(project.id);
    let (st, _, proj_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(proj_req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let Some(ws_history) = WorkspacePaths::of(ws_dir.path()).agent_history_dir(&proj_agent.id)
    else {
        return Err("expected project agent history path".into());
    };
    assert!(ws_history.join("1.json").is_file());
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", proj_agent.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(!ws_history.exists());
    assert!(
        !data_dir
            .path()
            .join("agents/.trash")
            .join(proj_agent.id.as_str())
            .exists()
    );

    // 3. 30-day sweep: GET changes no state; startup sweep drops 31-day-old entry, keeps fresh
    let (_, _, old_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Old One",
            "p",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let (_, _, fresh_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Fresh One",
            "p",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let _ = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", old_agent.id),
        None,
        None,
    )
    .await?;
    let _ = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", fresh_agent.id),
        None,
        None,
    )
    .await?;

    let old_meta_path = data_dir
        .path()
        .join("agents/.trash")
        .join(old_agent.id.as_str())
        .join("deleted.json");
    let expired_ts = now_utc_ms() - TRASH_RETENTION_MS - (24 * 60 * 60 * 1000);
    std::fs::write(
        &old_meta_path,
        serde_json::to_string(&serde_json::json!({
            "deleted_at_utc_ms": expired_ts,
            "name": "Old One"
        }))?,
    )?;

    // GET must not mutate or sweep expired items
    let (_, _, before_restart): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(before_restart.len(), 2);
    assert!(old_meta_path.is_file());

    // Restart runs the startup sweep: 31-day-old entry removed, fresh entry kept
    daemon.shutdown().await;
    let daemon = boot_daemon(data_dir.path()).await?;
    let (_, _, after_restart): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(after_restart.len(), 1);
    assert_eq!(after_restart[0].id, fresh_agent.id.as_str());
    assert!(!old_meta_path.exists());

    // Direct clock-injected sweep removes the fresh entry once 31 days have passed
    let removed = sweep_expired_trash(
        data_dir.path(),
        now_utc_ms() + TRASH_RETENTION_MS + (24 * 60 * 60 * 1000),
    )
    .await?;
    assert_eq!(removed, 1);
    let (_, _, after_sweep): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert!(after_sweep.is_empty());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn history_caps_at_20_project_agent_uses_workspace_and_no_db_tables_or_scan_leak()
-> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    let tables_before = sqlite_table_names(&daemon).await?;

    // 1. Cap at MAX_KEPT_VERSIONS (20) across 25 saves
    let (_, _, created): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Capped Worker",
            "prompt 1",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let agent_url = format!("/api/agents/{}", created.id);
    for rev in 2..=25u32 {
        let (st, hdrs, _): (_, _, AgentProfile) = send_json(
            &daemon,
            Method::PUT,
            &agent_url,
            None,
            Some(serde_json::to_value(agent_update_req(
                "Capped Worker",
                &format!("prompt {rev}"),
                "claude-sonnet-4-6",
            ))?),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(etag_str(&hdrs), Some(format!("\"{rev}\"").as_str()));
    }
    let hist_dir = data_dir
        .path()
        .join("agents")
        .join(".history")
        .join(created.id.as_str());
    let disk_files: Vec<String> = std::fs::read_dir(&hist_dir)?
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect();
    assert_eq!(disk_files.len(), MAX_KEPT_VERSIONS as usize);
    assert!(!hist_dir.join("5.json").exists());
    assert!(hist_dir.join("6.json").exists());
    assert!(hist_dir.join("25.json").exists());

    let (_, _, versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(versions.len(), MAX_KEPT_VERSIONS as usize);
    assert_eq!(versions[0].revision, 25);
    assert_eq!(versions[19].revision, 6);
    assert_eq!(versions[19].summary, "First kept version.");

    // Pruned client revision falls back to oldest kept (rev 6) for conflict diff
    let (st, _, conflict): (_, _, ConcurrencyConflictPayload) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Capped Worker",
            "stale",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(conflict.current_revision, 25);
    assert!(conflict.changes.iter().any(|c| c.field == "system_prompt"));

    // 2. Project agent history lands in workspace (.prometheon/agents/.history/<id>/), never data_dir
    let ws_dir = TempDir::new()?;
    let (st, _, project): (_, _, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        None,
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Ver Project".to_owned(),
            root_path: ws_dir.path().to_path_buf(),
            description: String::new(),
            asset_output_subdir: None,
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let mut proj_req = agent_create_req("Project Worker", "proj v1", "claude-sonnet-4-6");
    proj_req.project_id = Some(project.id.clone());
    let (st, hdrs, proj_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(proj_req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(etag_str(&hdrs), Some("\"1\""));

    let proj_url = format!("/api/agents/{}", proj_agent.id);
    let (st, hdrs, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &proj_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Project Worker",
            "proj v2",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));

    let ws_hist = WorkspacePaths::of(ws_dir.path())
        .agent_history_dir(&proj_agent.id)
        .ok_or("missing agent_history_dir")?;
    assert!(ws_hist.join("1.json").exists());
    assert!(ws_hist.join("2.json").exists());
    assert!(
        !data_dir
            .path()
            .join("agents")
            .join(".history")
            .join(proj_agent.id.as_str())
            .exists()
    );

    let (st, hdrs, proj_restored): (_, _, EntityVersionDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("{proj_url}/versions/1/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"3\""));
    assert_eq!(proj_restored.version.restored_from, Some(1));
    assert!(ws_hist.join("3.json").exists());

    // 3. GET changes no state on an untouched shipped agent
    let shipped_hist = data_dir
        .path()
        .join("agents")
        .join(".history")
        .join("agt_cli_claude");
    assert!(!shipped_hist.exists());
    let (st, hdrs, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::GET,
        "/api/agents/agt_cli_claude",
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"0\""));
    let (st, _, empty_vers): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        "/api/agents/agt_cli_claude/versions",
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(empty_vers.is_empty());
    assert!(!shipped_hist.exists());

    // 4. state.db gains no tables
    let tables_after = sqlite_table_names(&daemon).await?;
    assert_eq!(tables_before, tables_after);

    // 5. Definition scans ignore .history (on live list AND across restart reconcile)
    let (_, _, flow_saved): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_scan_check",
        None,
        Some(serde_json::to_value(sample_flow(
            "flw_scan_check",
            "Scan Flow",
            "Step",
        ))?),
    )
    .await?;
    assert_eq!(flow_saved.id, FlowId::new("flw_scan_check"));
    let (_, _, agents_before): (_, _, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None, None).await?;
    let (_, _, flows_before): (_, _, Vec<Value>) =
        send_json(&daemon, Method::GET, "/api/flows", None, None).await?;
    daemon.shutdown().await;

    let daemon2 = boot_daemon(data_dir.path()).await?;
    let (_, _, agents_after): (_, _, Vec<AgentProfile>) =
        send_json(&daemon2, Method::GET, "/api/agents", None, None).await?;
    let (_, _, flows_after): (_, _, Vec<Value>) =
        send_json(&daemon2, Method::GET, "/api/flows", None, None).await?;
    assert_eq!(agents_before.len(), agents_after.len());
    assert_eq!(flows_before.len(), flows_after.len());
    // Restart reconcile must not record extra versions
    let (_, hdrs, _): (_, _, FlowGraph) = send_json(
        &daemon2,
        Method::GET,
        "/api/flows/flw_scan_check",
        None,
        None,
    )
    .await?;
    assert_eq!(etag_str(&hdrs), Some("\"1\""));
    daemon2.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn concurrent_puts_with_same_if_match_serialize_to_one_ok_and_one_conflict() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    let (st, hdrs, created): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Race Agent",
            "initial prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(etag_str(&hdrs), Some("\"1\""));
    let agent_url = format!("/api/agents/{}", created.id);

    let body_a = serde_json::to_value(agent_update_req(
        "Race Agent",
        "writer A prompt",
        "claude-sonnet-4-6",
    ))?;
    let body_b = serde_json::to_value(agent_update_req(
        "Race Agent",
        "writer B prompt",
        "claude-opus-4-6",
    ))?;

    let (res_a, res_b) = tokio::join!(
        send(
            &daemon,
            Method::PUT,
            &agent_url,
            Some("\"1\""),
            Some(body_a)
        ),
        send(
            &daemon,
            Method::PUT,
            &agent_url,
            Some("\"1\""),
            Some(body_b)
        ),
    );
    let (st_a, _, _) = res_a?;
    let (st_b, _, _) = res_b?;
    let mut statuses = vec![st_a, st_b];
    statuses.sort_by_key(|s| s.as_u16());
    assert_eq!(statuses, vec![StatusCode::OK, StatusCode::CONFLICT]);

    let (_, _, versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![2, 1]
    );

    // Same concurrency check for flows
    let flow_url = "/api/flows/flw_race";
    let (st, hdrs, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        flow_url,
        None,
        Some(serde_json::to_value(sample_flow(
            "flw_race",
            "Race Flow",
            "Initial",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED.min(StatusCode::OK));
    assert_eq!(etag_str(&hdrs), Some("\"1\""));

    let flow_a = serde_json::to_value(sample_flow("flw_race", "Race Flow", "Turn A"))?;
    let flow_b = serde_json::to_value(sample_flow("flw_race", "Race Flow", "Turn B"))?;
    let (f_a, f_b) = tokio::join!(
        send(&daemon, Method::PUT, flow_url, Some("\"1\""), Some(flow_a)),
        send(&daemon, Method::PUT, flow_url, Some("\"1\""), Some(flow_b)),
    );
    let (fst_a, _, _) = f_a?;
    let (fst_b, _, _) = f_b?;
    let mut flow_statuses = vec![fst_a, fst_b];
    flow_statuses.sort_by_key(|s| s.as_u16());
    assert_eq!(flow_statuses, vec![StatusCode::OK, StatusCode::CONFLICT]);

    let (_, _, flow_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{flow_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        flow_versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![2, 1]
    );

    daemon.shutdown().await;
    Ok(())
}

const TINY_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde";

async fn send_bytes(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await?.to_vec();
    Ok((status, bytes))
}

#[tokio::test]
async fn trash_delete_list_restore_with_history_and_avatar_and_restart_isolation() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;
    let tables_before = sqlite_table_names(&daemon).await?;

    // 1. Global agent with two versions and an avatar picture
    let (st, _, agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Trashable Agent",
            "v1 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let agent_url = format!("/api/agents/{}", agent.id);
    let (st, _) = send_bytes(
        &daemon,
        Method::POST,
        &format!("{agent_url}/avatar"),
        "image/png",
        TINY_PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Trashable Agent",
            "v2 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // 2. Flow with two versions
    let flow_id = "flw_trash_roundtrip";
    let flow_url = format!("/api/flows/{flow_id}");
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &flow_url,
        None,
        Some(serde_json::to_value(sample_flow(
            flow_id,
            "Trashable Flow",
            "Step One",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &flow_url,
        Some("\"1\""),
        Some(serde_json::to_value(sample_flow(
            flow_id,
            "Trashable Flow",
            "Step Two",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // Delete agent first, then flow (ensure distinct timestamps for newest-first check)
    let (st, _, _) = send(&daemon, Method::DELETE, &agent_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (st, _, _) = send(&daemon, Method::DELETE, &flow_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let agent_trash = data_dir
        .path()
        .join("agents/.trash")
        .join(agent.id.as_str());
    let flow_trash = data_dir.path().join("flows/.trash").join(flow_id);
    assert!(agent_trash.join("definition.json").is_file());
    assert!(agent_trash.join("deleted.json").is_file());
    assert!(agent_trash.join("history/2.json").is_file());
    assert!(
        agent_trash
            .join(format!("{}.avatar.png", agent.id))
            .is_file()
    );
    assert!(
        !data_dir
            .path()
            .join("agents")
            .join(format!("{}.json", agent.id))
            .exists()
    );
    assert!(flow_trash.join("definition.json").is_file());
    assert!(flow_trash.join("history/2.json").is_file());

    // Malformed trash entry must be skipped without breaking GET /api/deleted-items
    let corrupt_dir = data_dir.path().join("agents/.trash/agt_corrupt");
    std::fs::create_dir_all(&corrupt_dir)?;
    std::fs::write(corrupt_dir.join("definition.json"), "{}")?;
    std::fs::write(corrupt_dir.join("deleted.json"), "not-json")?;

    // Neither trashed definition appears in live lists, even after a daemon restart
    daemon.shutdown().await;
    let daemon = boot_daemon(data_dir.path()).await?;

    let (_, _, agents): (_, _, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None, None).await?;
    assert!(!agents.iter().any(|a| a.id == agent.id));
    let (_, _, flows): (_, _, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None, None).await?;
    assert!(!flows.iter().any(|f| f.id.as_str() == flow_id));

    let (st, _, deleted): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[0].kind, VersionedEntityKind::Flow);
    assert_eq!(deleted[0].id, flow_id);
    assert_eq!(deleted[1].kind, VersionedEntityKind::Agent);
    assert_eq!(deleted[1].id, agent.id.as_str());

    // Restore agent: profile, both versions (no new version), and avatar bytes all return
    let (st, hdrs, restored_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/agent/{}/restore", agent.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    assert_eq!(restored_agent.name, "Trashable Agent");
    assert_eq!(
        restored_agent
            .ui_meta
            .as_ref()
            .and_then(|m| m.avatar_file.as_deref()),
        Some(format!("{}.avatar.png", agent.id).as_str())
    );
    let (_, _, agent_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        agent_versions
            .iter()
            .map(|v| v.revision)
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
    let (st, _, avatar_bytes) = send(
        &daemon,
        Method::GET,
        &format!("{agent_url}/avatar"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(avatar_bytes, TINY_PNG);

    // Restore flow: graph and both versions return without recording a new version
    let (st, hdrs, restored_flow): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/flow/{flow_id}/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    assert_eq!(restored_flow.name, "Trashable Flow");
    let (_, _, flow_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{flow_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        flow_versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![2, 1]
    );

    let (_, _, remaining): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert!(remaining.is_empty());

    assert_eq!(sqlite_table_names(&daemon).await?, tables_before);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn trash_conflicts_purge_sweep_and_project_agent_bypass() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    // 1. Name taken in between (case-insensitive) refuses restore with 409, then purge removes it
    let (_, _, orig): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Unique Name",
            "prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", orig.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let (st, _, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "unique name",
            "other prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, conflict): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/agent/{}/restore", orig.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(conflict.fields.iter().any(|f| f.field == "name"));

    // Flow id taken in between refuses restore with 409
    let flow_id = "flw_conflict_id";
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        None,
        Some(serde_json::to_value(sample_flow(flow_id, "Flow A", "T1"))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/flows/{flow_id}"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        None,
        Some(serde_json::to_value(sample_flow(flow_id, "Flow B", "T1"))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, id_conflict): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/flow/{flow_id}/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(id_conflict.fields.iter().any(|f| f.field == "id"));

    // Purge permanently deletes the entry (204) and second purge is 404
    let purge_url = format!("/api/deleted-items/agent/{}", orig.id);
    let (st, _, _) = send(&daemon, Method::DELETE, &purge_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(
        !data_dir
            .path()
            .join("agents/.trash")
            .join(orig.id.as_str())
            .exists()
    );
    let (st, _, _) = send(&daemon, Method::DELETE, &purge_url, None, None).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/deleted-items/flow/{flow_id}"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // 2. Project agent delete leaves no trash and removes its workspace history folder
    let (st, _, project): (_, _, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        None,
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Trash WS".to_owned(),
            root_path: ws_dir.path().to_string_lossy().into_owned(),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let mut proj_req = agent_create_req("Scoped Bot", "p1", "claude-sonnet-4-6");
    proj_req.project_id = Some(project.id);
    let (st, _, proj_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(proj_req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let Some(ws_history) = WorkspacePaths::of(ws_dir.path()).agent_history_dir(&proj_agent.id)
    else {
        return Err("expected project agent history path".into());
    };
    assert!(ws_history.join("1.json").is_file());
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", proj_agent.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(!ws_history.exists());
    assert!(
        !data_dir
            .path()
            .join("agents/.trash")
            .join(proj_agent.id.as_str())
            .exists()
    );

    // 3. 30-day sweep: GET changes no state; startup sweep drops 31-day-old entry, keeps fresh
    let (_, _, old_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Old One",
            "p",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let (_, _, fresh_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Fresh One",
            "p",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let _ = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", old_agent.id),
        None,
        None,
    )
    .await?;
    let _ = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", fresh_agent.id),
        None,
        None,
    )
    .await?;

    let old_meta_path = data_dir
        .path()
        .join("agents/.trash")
        .join(old_agent.id.as_str())
        .join("deleted.json");
    let expired_ts = now_utc_ms() - TRASH_RETENTION_MS - (24 * 60 * 60 * 1000);
    std::fs::write(
        &old_meta_path,
        serde_json::to_string(&serde_json::json!({
            "deleted_at_utc_ms": expired_ts,
            "name": "Old One"
        }))?,
    )?;

    // GET must not mutate or sweep expired items
    let (_, _, before_restart): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(before_restart.len(), 2);
    assert!(old_meta_path.is_file());

    // Restart runs the startup sweep: 31-day-old entry removed, fresh entry kept
    daemon.shutdown().await;
    let daemon = boot_daemon(data_dir.path()).await?;
    let (_, _, after_restart): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(after_restart.len(), 1);
    assert_eq!(after_restart[0].id, fresh_agent.id.as_str());
    assert!(!old_meta_path.exists());

    // Direct clock-injected sweep removes the fresh entry once 31 days have passed
    let removed = sweep_expired_trash(
        data_dir.path(),
        now_utc_ms() + TRASH_RETENTION_MS + (24 * 60 * 60 * 1000),
    )
    .await?;
    assert_eq!(removed, 1);
    let (_, _, after_sweep): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert!(after_sweep.is_empty());

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn identical_saves_do_not_create_duplicate_versions_or_evict_history() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    let (_, _, created): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Noop Saver",
            "real v1 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let agent_url = format!("/api/agents/{}", created.id);

    let unchanged_req = agent_update_req("Noop Saver", "real v2 prompt", "claude-sonnet-4-6");
    let (st, hdrs, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(&unchanged_req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));

    // Press Save 25 times without changing anything: revision stays at 2 and v1 is not evicted.
    for _ in 0..25 {
        let (st, hdrs, _): (_, _, AgentProfile) = send_json(
            &daemon,
            Method::PUT,
            &agent_url,
            Some("\"2\""),
            Some(serde_json::to_value(&unchanged_req)?),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(etag_str(&hdrs), Some("\"2\""));
    }

    let (_, _, versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![2, 1]
    );

    daemon.shutdown().await;
    Ok(())
}

const TINY_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde";

async fn send_bytes(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await?.to_vec();
    Ok((status, bytes))
}

#[tokio::test]
async fn trash_delete_list_restore_with_history_and_avatar_and_restart_isolation() -> TestResult {
    let data_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;
    let tables_before = sqlite_table_names(&daemon).await?;

    // 1. Global agent with two versions and an avatar picture
    let (st, _, agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Trashable Agent",
            "v1 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let agent_url = format!("/api/agents/{}", agent.id);
    let (st, _) = send_bytes(
        &daemon,
        Method::POST,
        &format!("{agent_url}/avatar"),
        "image/png",
        TINY_PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::PUT,
        &agent_url,
        Some("\"1\""),
        Some(serde_json::to_value(agent_update_req(
            "Trashable Agent",
            "v2 prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // 2. Flow with two versions
    let flow_id = "flw_trash_roundtrip";
    let flow_url = format!("/api/flows/{flow_id}");
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &flow_url,
        None,
        Some(serde_json::to_value(sample_flow(
            flow_id,
            "Trashable Flow",
            "Step One",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &flow_url,
        Some("\"1\""),
        Some(serde_json::to_value(sample_flow(
            flow_id,
            "Trashable Flow",
            "Step Two",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // Delete agent first, then flow (ensure distinct timestamps for newest-first check)
    let (st, _, _) = send(&daemon, Method::DELETE, &agent_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let (st, _, _) = send(&daemon, Method::DELETE, &flow_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let agent_trash = data_dir
        .path()
        .join("agents/.trash")
        .join(agent.id.as_str());
    let flow_trash = data_dir.path().join("flows/.trash").join(flow_id);
    assert!(agent_trash.join("definition.json").is_file());
    assert!(agent_trash.join("deleted.json").is_file());
    assert!(agent_trash.join("history/2.json").is_file());
    assert!(
        agent_trash
            .join(format!("{}.avatar.png", agent.id))
            .is_file()
    );
    assert!(
        !data_dir
            .path()
            .join("agents")
            .join(format!("{}.json", agent.id))
            .exists()
    );
    assert!(flow_trash.join("definition.json").is_file());
    assert!(flow_trash.join("history/2.json").is_file());

    // Malformed trash entry must be skipped without breaking GET /api/deleted-items
    let corrupt_dir = data_dir.path().join("agents/.trash/agt_corrupt");
    std::fs::create_dir_all(&corrupt_dir)?;
    std::fs::write(corrupt_dir.join("definition.json"), "{}")?;
    std::fs::write(corrupt_dir.join("deleted.json"), "not-json")?;

    // Neither trashed definition appears in live lists, even after a daemon restart
    daemon.shutdown().await;
    let daemon = boot_daemon(data_dir.path()).await?;

    let (_, _, agents): (_, _, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None, None).await?;
    assert!(!agents.iter().any(|a| a.id == agent.id));
    let (_, _, flows): (_, _, Vec<FlowSummary>) =
        send_json(&daemon, Method::GET, "/api/flows", None, None).await?;
    assert!(!flows.iter().any(|f| f.id.as_str() == flow_id));

    let (st, _, deleted): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[0].kind, VersionedEntityKind::Flow);
    assert_eq!(deleted[0].id, flow_id);
    assert_eq!(deleted[1].kind, VersionedEntityKind::Agent);
    assert_eq!(deleted[1].id, agent.id.as_str());

    // Restore agent: profile, both versions (no new version), and avatar bytes all return
    let (st, hdrs, restored_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/agent/{}/restore", agent.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    assert_eq!(restored_agent.name, "Trashable Agent");
    assert_eq!(
        restored_agent
            .ui_meta
            .as_ref()
            .and_then(|m| m.avatar_file.as_deref()),
        Some(format!("{}.avatar.png", agent.id).as_str())
    );
    let (_, _, agent_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{agent_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        agent_versions
            .iter()
            .map(|v| v.revision)
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
    let (st, _, avatar_bytes) = send(
        &daemon,
        Method::GET,
        &format!("{agent_url}/avatar"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(avatar_bytes, TINY_PNG);

    // Restore flow: graph and both versions return without recording a new version
    let (st, hdrs, restored_flow): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/flow/{flow_id}/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(etag_str(&hdrs), Some("\"2\""));
    assert_eq!(restored_flow.name, "Trashable Flow");
    let (_, _, flow_versions): (_, _, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("{flow_url}/versions"),
        None,
        None,
    )
    .await?;
    assert_eq!(
        flow_versions.iter().map(|v| v.revision).collect::<Vec<_>>(),
        vec![2, 1]
    );

    let (_, _, remaining): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert!(remaining.is_empty());

    assert_eq!(sqlite_table_names(&daemon).await?, tables_before);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn trash_conflicts_purge_sweep_and_project_agent_bypass() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws_dir = TempDir::new()?;
    let daemon = boot_daemon(data_dir.path()).await?;

    // 1. Name taken in between (case-insensitive) refuses restore with 409, then purge removes it
    let (_, _, orig): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Unique Name",
            "prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", orig.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let (st, _, _): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "unique name",
            "other prompt",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, conflict): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/agent/{}/restore", orig.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(conflict.fields.iter().any(|f| f.field == "name"));

    // Flow id taken in between refuses restore with 409
    let flow_id = "flw_conflict_id";
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        None,
        Some(serde_json::to_value(sample_flow(flow_id, "Flow A", "T1"))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/flows/{flow_id}"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _, _): (_, _, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        &format!("/api/flows/{flow_id}"),
        None,
        Some(serde_json::to_value(sample_flow(flow_id, "Flow B", "T1"))?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, id_conflict): (_, _, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/deleted-items/flow/{flow_id}/restore"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(id_conflict.fields.iter().any(|f| f.field == "id"));

    // Purge permanently deletes the entry (204) and second purge is 404
    let purge_url = format!("/api/deleted-items/agent/{}", orig.id);
    let (st, _, _) = send(&daemon, Method::DELETE, &purge_url, None, None).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(
        !data_dir
            .path()
            .join("agents/.trash")
            .join(orig.id.as_str())
            .exists()
    );
    let (st, _, _) = send(&daemon, Method::DELETE, &purge_url, None, None).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/deleted-items/flow/{flow_id}"),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // 2. Project agent delete leaves no trash and removes its workspace history folder
    let (st, _, project): (_, _, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        None,
        Some(serde_json::to_value(CreateProjectRequest {
            name: "Trash WS".to_owned(),
            root_path: ws_dir.path().to_string_lossy().into_owned(),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let mut proj_req = agent_create_req("Scoped Bot", "p1", "claude-sonnet-4-6");
    proj_req.project_id = Some(project.id);
    let (st, _, proj_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(proj_req)?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let Some(ws_history) = WorkspacePaths::of(ws_dir.path()).agent_history_dir(&proj_agent.id)
    else {
        return Err("expected project agent history path".into());
    };
    assert!(ws_history.join("1.json").is_file());
    let (st, _, _) = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", proj_agent.id),
        None,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(!ws_history.exists());
    assert!(
        !data_dir
            .path()
            .join("agents/.trash")
            .join(proj_agent.id.as_str())
            .exists()
    );

    // 3. 30-day sweep: GET changes no state; startup sweep drops 31-day-old entry, keeps fresh
    let (_, _, old_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Old One",
            "p",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let (_, _, fresh_agent): (_, _, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        None,
        Some(serde_json::to_value(agent_create_req(
            "Fresh One",
            "p",
            "claude-sonnet-4-6",
        ))?),
    )
    .await?;
    let _ = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", old_agent.id),
        None,
        None,
    )
    .await?;
    let _ = send(
        &daemon,
        Method::DELETE,
        &format!("/api/agents/{}", fresh_agent.id),
        None,
        None,
    )
    .await?;

    let old_meta_path = data_dir
        .path()
        .join("agents/.trash")
        .join(old_agent.id.as_str())
        .join("deleted.json");
    let expired_ts = now_utc_ms() - TRASH_RETENTION_MS - (24 * 60 * 60 * 1000);
    std::fs::write(
        &old_meta_path,
        serde_json::to_string(&serde_json::json!({
            "deleted_at_utc_ms": expired_ts,
            "name": "Old One"
        }))?,
    )?;

    // GET must not mutate or sweep expired items
    let (_, _, before_restart): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(before_restart.len(), 2);
    assert!(old_meta_path.is_file());

    // Restart runs the startup sweep: 31-day-old entry removed, fresh entry kept
    daemon.shutdown().await;
    let daemon = boot_daemon(data_dir.path()).await?;
    let (_, _, after_restart): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert_eq!(after_restart.len(), 1);
    assert_eq!(after_restart[0].id, fresh_agent.id.as_str());
    assert!(!old_meta_path.exists());

    // Direct clock-injected sweep removes the fresh entry once 31 days have passed
    let removed = sweep_expired_trash(
        data_dir.path(),
        now_utc_ms() + TRASH_RETENTION_MS + (24 * 60 * 60 * 1000),
    )
    .await?;
    assert_eq!(removed, 1);
    let (_, _, after_sweep): (_, _, Vec<RecentlyDeletedItem>) =
        send_json(&daemon, Method::GET, "/api/deleted-items", None, None).await?;
    assert!(after_sweep.is_empty());

    daemon.shutdown().await;
    Ok(())
}

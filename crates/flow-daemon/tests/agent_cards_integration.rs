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
    AgentCardMove, AgentId, AgentPerformanceCardPayload, AgentProfile, CliProviderDetector,
    FlowGraph, FlowId, FlowNode, HarnessDetection, HarnessId, LoginState, NodeId, NodeKind,
    NodePosition, OutputContract, Project, SampledMetric, WorkspacePaths, default_ports_for_kind,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceDb, start_daemon_with_detector};
use serde::de::DeserializeOwned;
use serde_json::json;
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

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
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
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, bytes) = send_raw(daemon, method, uri, body).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).map_err(|err| {
            format!(
                "{uri} ({status}): {err}; body={}",
                String::from_utf8_lossy(&bytes)
            )
        })?,
    ))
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

fn agent_flow_snapshot_json(
    flow_id: &str,
    node_id: &str,
    agent_id: &AgentId,
    mark_snapshot_demo: bool,
) -> TestResult<String> {
    let kind = NodeKind::Agent {
        agent_id: Some(agent_id.clone()),
        overrides: None,
        output_globs: Vec::new(),
        required_output: None,
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    let flow = FlowGraph {
        id: FlowId::from(flow_id),
        name: "Test Flow".to_owned(),
        description: String::new(),
        nodes: vec![FlowNode {
            id: NodeId::from(node_id),
            label: "Agent".to_owned(),
            kind,
            inputs,
            outputs,
            position: NodePosition { x: 0.0, y: 0.0 },
            ui_meta: None,
        }],
        edges: Vec::new(),
        ui_meta: None,
    };
    let mut val = serde_json::to_value(&flow)?;
    if mark_snapshot_demo && let Some(obj) = val.as_object_mut() {
        obj.insert("is_demo".to_owned(), json!(true));
    }
    Ok(serde_json::to_string(&val)?)
}

#[allow(clippy::too_many_arguments)]
async fn seed_run_row(
    db: &WorkspaceDb,
    run_id: &str,
    flow_id: &str,
    agent_id: &AgentId,
    status: &str,
    started_at_ms: i64,
    finished_at_ms: i64,
    input_tokens: i64,
    output_tokens: i64,
    mark_snapshot_demo: bool,
) -> TestResult {
    let node_id = "node_agent_1";
    let snapshot_json = agent_flow_snapshot_json(flow_id, node_id, agent_id, mark_snapshot_demo)?;
    sqlx::query(
        "INSERT INTO runs (
            id, flow_id, flow_snapshot_json, status, started_at_ms, finished_at_ms,
            input_tokens, output_tokens, error, result_branches_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL)",
    )
    .bind(run_id)
    .bind(flow_id)
    .bind(&snapshot_json)
    .bind(status)
    .bind(started_at_ms)
    .bind(finished_at_ms)
    .bind(input_tokens)
    .bind(output_tokens)
    .execute(db.pool())
    .await?;

    sqlx::query(
        "INSERT INTO node_runs (
            run_id, node_id, status, iteration, input_tokens, output_tokens,
            quota_json, break_reason_json, outputs_json, log_asset_json, error
         ) VALUES (?1, ?2, ?3, 0, ?4, ?5, '{\"Healthy\":null}', NULL, '{}', NULL, NULL)",
    )
    .bind(run_id)
    .bind(node_id)
    .bind(status)
    .bind(input_tokens)
    .bind(output_tokens)
    .execute(db.pool())
    .await?;

    Ok(())
}

#[tokio::test]
async fn untouched_workspace_cards_are_readonly_and_populate_moves_without_fake_quota() -> TestResult
{
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let untouched_ws = tmp.path().join("untouched-ws");
    tokio::fs::create_dir_all(&untouched_ws).await?;
    let canonical_ws = tokio::fs::canonicalize(&untouched_ws).await?;

    let daemon = start_test_daemon(&data_dir).await?;
    daemon
        .state()
        .db
        .ensure_workspace_registered(&canonical_ws)
        .await?;

    let (mcp_st, _) = send_raw(
        &daemon,
        Method::PUT,
        "/api/library/local-mcp",
        Some(json!([{
            "id": "mcp_github",
            "name": "mcp_github",
            "command": "npx",
            "args": ["-y", "@modelcontextprotocol/server-github"],
            "env_names": ["GITHUB_TOKEN"],
            "enabled": true
        }])),
    )
    .await?;
    assert_eq!(mcp_st, StatusCode::OK);

    let (st, agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "Card Tester",
            "role": "Verifier",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6",
                "effort": "high",
                "system_prompt": "sys",
                "main_prompt": "{{brief}}",
                "tools": {
                    "read": true,
                    "edit": true,
                    "shell": false,
                    "web": true,
                    "library_item_ids": ["mcp_github"]
                }
            },
            "output_contract": OutputContract::Code { check_command: None },
            "budgets": { "timeout_secs": 60 },
            "ui_meta": {
                "category": "Dev",
                "archived": false,
                "icon_glyph": "terminal",
                "icon_color": "amber",
                "brain_write": false,
                "stop_on_repeat": false,
                "fallback_models": ["claude-opus-4-6"],
                "fallback_when_judging": false,
                "quota_windows": []
            }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    let (list_st, cards): (_, Vec<AgentPerformanceCardPayload>) =
        send_json(&daemon, Method::GET, "/api/agents/cards", None).await?;
    assert_eq!(list_st, StatusCode::OK);

    let listed_card = cards
        .iter()
        .find(|card| card.agent_id == agent.id)
        .ok_or("missing created agent in GET /api/agents/cards")?;

    let (single_st, single_card): (_, AgentPerformanceCardPayload) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/card", agent.id),
        None,
    )
    .await?;
    assert_eq!(single_st, StatusCode::OK);
    assert_eq!(listed_card, &single_card);

    // Strictly read-only on untouched workspace.
    assert!(!canonical_ws.join(".prometheon").exists());
    assert!(!canonical_ws.join(".prometheon/store.db").exists());
    assert!(!canonical_ws.join(".prometheon/.writer.lock").exists());

    // Never fabricate plan health percentages when quota_windows is empty.
    assert!(!single_card.plan_health.reported);
    assert_eq!(single_card.plan_health.remaining_percent, None);
    assert_eq!(single_card.plan_health.window_label, None);
    assert_eq!(single_card.plan_health.resets_at_label, None);

    // 5-run threshold not met.
    assert!(!single_card.record.threshold_met);
    assert_eq!(single_card.record.total_real_runs, 0);
    assert_eq!(single_card.record.min_runs_threshold, 5);
    assert_eq!(single_card.level_info.level, 1);
    assert_eq!(single_card.level_info.title, "Rookie");

    assert_eq!(
        single_card.moves,
        vec![
            AgentCardMove {
                id: "read".to_owned(),
                label: "Read files".to_owned(),
                kind: "tool".to_owned(),
            },
            AgentCardMove {
                id: "edit".to_owned(),
                label: "Edit files".to_owned(),
                kind: "tool".to_owned(),
            },
            AgentCardMove {
                id: "web".to_owned(),
                label: "Web search".to_owned(),
                kind: "tool".to_owned(),
            },
            AgentCardMove {
                id: "mcp_github".to_owned(),
                label: "mcp_github".to_owned(),
                kind: "library".to_owned(),
            },
        ]
    );
    assert_eq!(single_card.fallback_models, vec!["claude-opus-4-6"]);
    assert_eq!(single_card.provider_label, "Claude Code");

    // Unknown agent ID returns 404.
    let (missing_st, _) =
        send_raw(&daemon, Method::GET, "/api/agents/agt_missing/card", None).await?;
    assert_eq!(missing_st, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn demo_runs_excluded_and_five_real_runs_unlock_stats_and_level_regular() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_a = tmp.path().join("ws-a");
    let ws_b = tmp.path().join("ws-b");
    tokio::fs::create_dir_all(&ws_a).await?;
    tokio::fs::create_dir_all(&ws_b).await?;

    let daemon = start_test_daemon(&data_dir).await?;

    let (p_a_st, proj_a): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Proj A", "description": "", "root_path": ws_a })),
    )
    .await?;
    assert_eq!(p_a_st, StatusCode::CREATED);

    let (p_b_st, proj_b): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Proj B", "description": "", "root_path": ws_b })),
    )
    .await?;
    assert_eq!(p_b_st, StatusCode::CREATED);

    let (a_st, agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "Score Agent",
            "role": "Builder",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6",
                "system_prompt": "sys",
                "main_prompt": "{{brief}}",
                "tools": {
                    "read": true,
                    "edit": false,
                    "shell": true,
                    "web": false,
                    "library_item_ids": []
                }
            },
            "output_contract": { "kind": "text", "expected_files": [] },
            "budgets": { "timeout_secs": 60 },
            "ui_meta": {
                "category": "Dev",
                "archived": false,
                "icon_glyph": null,
                "icon_color": null,
                "brain_write": false,
                "stop_on_repeat": false,
                "fallback_models": [],
                "fallback_when_judging": false,
                "quota_windows": [
                    { "label": "Weekly", "used_percent": 30, "reset_note": "resets in 4d" },
                    { "label": "5h Window", "used_percent": 82, "reset_note": "resets in 1h" }
                ]
            }
        })),
    )
    .await?;
    assert_eq!(a_st, StatusCode::CREATED);

    // Close cached stores so we can seed store.db directly, then reopen read-only via GET.
    daemon.state().workspaces.close_all().await;
    let db_a = WorkspaceDb::connect(&WorkspacePaths::of(&proj_a.root_path).store_db).await?;

    // 3 demo runs via all three demo signals:
    // 1) flow_id starts with "demo"
    seed_run_row(
        &db_a,
        "run_demo_1",
        "demo_onboarding",
        &agent.id,
        "Succeeded",
        1_000,
        2_000,
        100,
        50,
        false,
    )
    .await?;
    // 2) flow_snapshot_json marks "is_demo": true
    seed_run_row(
        &db_a,
        "run_demo_2",
        "flw_custom",
        &agent.id,
        "Succeeded",
        1_000,
        2_000,
        100,
        50,
        true,
    )
    .await?;
    // 3) session referencing linked_run_id has "is_demo": true
    seed_run_row(
        &db_a,
        "run_demo_3",
        "flw_custom",
        &agent.id,
        "Succeeded",
        1_000,
        2_000,
        100,
        50,
        false,
    )
    .await?;
    sqlx::query(
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
         VALUES ('ses_demo', 'Completed', ?1, 1000, 2000)",
    )
    .bind(
        json!({
            "id": "ses_demo",
            "linked_run_id": "run_demo_3",
            "is_demo": true
        })
        .to_string(),
    )
    .execute(db_a.pool())
    .await?;

    // 4 real runs (3 Succeeded, 1 Failed).
    seed_run_row(
        &db_a,
        "run_real_1",
        "flw_prod",
        &agent.id,
        "Succeeded",
        1_000,
        2_000,
        100,
        50,
        false,
    )
    .await?; // dur=1000, tok=150
    seed_run_row(
        &db_a,
        "run_real_2",
        "flw_prod",
        &agent.id,
        "Succeeded",
        1_000,
        4_000,
        200,
        100,
        false,
    )
    .await?; // dur=3000, tok=300
    seed_run_row(
        &db_a,
        "run_real_3",
        "flw_prod",
        &agent.id,
        "Failed",
        1_000,
        6_000,
        400,
        100,
        false,
    )
    .await?; // dur=5000, tok=500
    seed_run_row(
        &db_a,
        "run_real_4",
        "flw_prod",
        &agent.id,
        "Succeeded",
        1_000,
        3_000,
        150,
        50,
        false,
    )
    .await?; // dur=2000, tok=200

    // Seed an invocations row that duplicates run_real_1 to verify zero double-counting.
    sqlx::query(
        "INSERT INTO invocations (
            id, run_id, node_id, iteration, agent_id, is_demo, succeeded,
            started_at_utc_ms, duration_ms, input_tokens, output_tokens, cost_usd
         ) VALUES ('inv_dup_1', 'run_real_1', 'node_agent_1', 0, ?1, 0, 1, 1000, 1000, 100, 50, NULL)",
    )
    .bind(agent.id.as_str())
    .execute(db_a.pool())
    .await?;

    db_a.pool().close().await;
    drop(db_a);

    // Also verify project_id scoping against ws_b (0 runs).
    let (pb_st, pb_card): (_, AgentPerformanceCardPayload) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/card?project_id={}", agent.id, proj_b.id),
        None,
    )
    .await?;
    assert_eq!(pb_st, StatusCode::OK);
    assert_eq!(pb_card.record.total_real_runs, 0);

    // At 4 real runs + 3 demo runs: stats remain withheld.
    let (four_st, four_card): (_, AgentPerformanceCardPayload) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/card", agent.id),
        None,
    )
    .await?;
    assert_eq!(four_st, StatusCode::OK);
    assert_eq!(four_card.record.excluded_demo_runs, 3);
    assert_eq!(four_card.record.total_real_runs, 4);
    assert!(!four_card.record.threshold_met);
    assert_eq!(four_card.record.success_rate_pct, None);
    assert_eq!(four_card.record.median_duration_ms, None);
    assert_eq!(four_card.record.median_total_tokens, None);
    assert_eq!(four_card.record.median_cost_usd, None);
    assert_eq!(four_card.level_info.level, 1);
    assert_eq!(four_card.level_info.title, "Rookie");
    assert!(four_card.plan_health.reported);
    assert_eq!(
        four_card.plan_health.window_label.as_deref(),
        Some("5h Window")
    );
    assert_eq!(four_card.plan_health.remaining_percent, Some(18.0));

    // Add 5th real run (Succeeded, dur=4000, tok=400).
    daemon.state().workspaces.close_all().await;
    let db_a_more = WorkspaceDb::connect(&WorkspacePaths::of(&proj_a.root_path).store_db).await?;
    seed_run_row(
        &db_a_more,
        "run_real_5",
        "flw_prod",
        &agent.id,
        "Succeeded",
        1_000,
        5_000,
        300,
        100,
        false,
    )
    .await?;
    db_a_more.pool().close().await;
    drop(db_a_more);

    let (five_st, five_card): (_, AgentPerformanceCardPayload) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/agents/{}/card", agent.id),
        None,
    )
    .await?;
    assert_eq!(five_st, StatusCode::OK);
    assert_eq!(five_card.record.excluded_demo_runs, 3);
    assert_eq!(five_card.record.total_real_runs, 5);
    assert!(five_card.record.threshold_met);

    // 4 Succeeded out of 5 = 80.0%
    assert_eq!(
        five_card.record.success_rate_pct,
        Some(SampledMetric {
            value: 80.0,
            sample_count: 5,
        })
    );
    // Durations: [1000, 2000, 3000, 4000, 5000] -> median 3000.0
    assert_eq!(
        five_card.record.median_duration_ms,
        Some(SampledMetric {
            value: 3000.0,
            sample_count: 5,
        })
    );
    // Tokens: [150, 200, 300, 400, 500] -> median 300.0
    assert_eq!(
        five_card.record.median_total_tokens,
        Some(SampledMetric {
            value: 300.0,
            sample_count: 5,
        })
    );
    assert_eq!(five_card.level_info.level, 2);
    assert_eq!(five_card.level_info.title, "Regular");
    assert_eq!(five_card.level_info.completed_real_runs, 5);

    daemon.shutdown().await;
    Ok(())
}

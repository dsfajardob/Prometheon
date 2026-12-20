#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AgentToolName, CliProviderDetector, DashboardPointRecord, DashboardValueKind,
    FlowConfigFile, FlowEngineBackend, FlowGraph, HarnessDetection, HarnessId, LoginState, NodeId,
    OutputContract, Project, RunId, RunTicket, Session, SessionDashboardResponse, SessionId,
    SessionStatus, ToolGrantSet, TurnId, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, ToolContext, WorkspaceDb,
    agent_configs::persist_global_agent_profile_file_first, db::WORKSPACE_SCHEMA_VERSION,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes;

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness");
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(bin),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    auth: Option<&str>,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(t) = auth {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    if uri.starts_with("/api") {
        req = req.header(header::ORIGIN, d.origin());
    }
    let resp = d
        .router()
        .oneshot(req.body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))?)
        .await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn pins_flow() -> TestResult<FlowGraph> {
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_pins", "name": "Pins Flow", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "work", "order_index": 1, "title": "Work", "description": "", "output_kind": "Any"}],
        "inputs": [{"node_id": "in_ws", "label": "Goal", "media_kind": "Workspace", "position": {"x": 1, "y": 1},
            "value": {"Workspace": {"repo_root": ".", "commit_sha": "HEAD", "hidden_ref": "HEAD", "diff_asset": null}}}],
        "loops": [],
        "agents": [{"node_id": "a1", "label": "Worker", "agent_id": "agt_pins", "turn_id": "work", "position": {"x": 3, "y": 0}}],
        "connections": [{"id": "e1", "from_node": "start", "from_port": "out", "to_node": "a1", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
        "default_pins": [
            {"name": "coverage", "label": "Coverage", "unit": "%", "source": {"kind": "kpi", "kpi_name": "coverage"}},
            {"name": "round.tokens", "label": "Tokens", "unit": "tokens", "source": {"kind": "kpi", "kpi_name": "round.tokens"}}
        ]
    }))?;
    Ok(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)
}

async fn boot(data: &Path, ws: &Path) -> TestResult<(RunningDaemon, Session)> {
    let cfg = support::accepted(DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let d = start_daemon_with_detector(cfg, Arc::new(FakeHermes)).await?;
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_pins", "project_id": null, "name": "Worker", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Work", "tools": {"read": true, "edit": false, "shell": false, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 30, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1
    }))?;
    persist_global_agent_profile_file_first(
        &d.state().db,
        data,
        &agent,
        d.state().harness_registry.as_ref(),
        false,
        None,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        send(
            &d,
            Method::POST,
            "/api/flows",
            None,
            Some(serde_json::to_value(pins_flow()?)?)
        )
        .await?
        .0,
        StatusCode::CREATED
    );
    let (st, proj) = send(
        &d,
        Method::POST,
        "/api/projects",
        None,
        Some(json!({"name": "PinsRepo", "description": "", "root_path": ws})),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{proj}");
    let project: Project = serde_json::from_value(proj)?;
    let (st, sess) = send(&d, Method::POST, "/api/sessions", None, Some(json!({"project_id": project.id, "flow_id": "flw_pins", "title": "Dash", "brief": "Run", "yolo_enabled": false, "turns": []}))).await?;
    assert_eq!(st, StatusCode::CREATED, "{sess}");
    Ok((d, serde_json::from_value(sess)?))
}

fn pt(
    sid: &SessionId,
    round: u32,
    name: &str,
    val: &str,
    unit: Option<&str>,
) -> DashboardPointRecord {
    DashboardPointRecord {
        session_id: sid.clone(),
        round,
        pin_name: name.to_owned(),
        value_json: val.to_owned(),
        value_kind: DashboardValueKind::Number,
        unit: unit.map(str::to_owned),
        flow_version_id: Some("v1".to_owned()),
        recorded_at_utc_ms: i64::from(round) * 1000,
    }
}

#[tokio::test]
async fn workspace_storage_default_pins_round_zero_guard_and_20_round_window() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session) = boot(data.path(), ws.path()).await?;

    let app_tables: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('dashboard_points','session_pins','unpinned_kpis')",
    )
    .fetch_one(d.state().db.pool())
    .await?;
    assert_eq!(app_tables, 0);

    let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws.path()).store_db).await?;
    let ver: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(ws_db.pool())
        .await?;
    assert_eq!(ver, WORKSPACE_SCHEMA_VERSION);
    assert!(
        ws_db
            .record_reported_kpi(&pt(&session.id, 0, "x", "1", None))
            .await
            .is_err()
    );
    assert!(
        ws_db
            .record_round_dashboard_points(&session.id, 0, &[])
            .await
            .is_err()
    );
    assert!(
        ws_db
            .list_round_reported_kpis(&session.id, 0)
            .await
            .is_err()
    );

    let initial = ws_db.get_session_dashboard(&session.id).await?;
    assert_eq!(
        initial
            .pins
            .iter()
            .map(|p| p.pin_name.as_str())
            .collect::<Vec<_>>(),
        vec!["coverage", "round.tokens"]
    );
    assert!(initial.pins.iter().all(|p| p.is_default));

    for r in 1..=25 {
        ws_db
            .record_round_dashboard_points(
                &session.id,
                r,
                &[
                    pt(&session.id, r, "coverage", &r.to_string(), Some("%")),
                    pt(&session.id, r, "build_secs", &r.to_string(), Some("s")),
                ],
            )
            .await?;
    }
    let dash = ws_db.get_session_dashboard(&session.id).await?;
    assert_eq!(
        dash.points
            .iter()
            .filter(|p| p.pin_name == "coverage")
            .map(|p| p.round)
            .collect::<Vec<_>>(),
        (1..=25).collect::<Vec<_>>()
    );
    let kept: Vec<i64> = sqlx::query_scalar("SELECT round FROM unpinned_kpis WHERE session_id = ?1 AND kpi_name = 'build_secs' ORDER BY round ASC").bind(session.id.as_str()).fetch_all(ws_db.pool()).await?;
    assert_eq!(kept, (6..=25).map(i64::from).collect::<Vec<_>>());
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn report_kpi_tool_and_session_driver_record_round_snapshots() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session) = boot(data.path(), ws.path()).await?;

    let mut done = false;
    for _ in 0..80 {
        let (_, val) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{}", session.id),
            None,
            None,
        )
        .await?;
        if serde_json::from_value::<Session>(val)?.status == SessionStatus::Completed {
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(done, "session did not complete");
    let (_, body) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}/dashboard", session.id),
        None,
        None,
    )
    .await?;
    let dash: SessionDashboardResponse = serde_json::from_value(body)?;
    assert!(
        dash.points
            .iter()
            .any(|p| p.pin_name == "round.tokens" && p.round == 1)
    );
    assert!(
        dash.available_unpinned_kpis
            .contains(&"round.seconds".to_owned())
    );

    let mk_ticket = |id: &str, tools: Vec<AgentToolName>| {
        d.state().tool_service.issue(
            ToolContext {
                invocation_id: id.into(),
                run_id: RunId::new(id),
                node_id: NodeId::new("a1"),
                kind: flow_contracts::session_runtime::InvocationKind::Work,
                session_id: Some(session.id.clone()),
                turn_id: Some(TurnId::new("trn_1")),
                card_id: None,
                workspace_root: ws.path().to_path_buf(),
                grants: ToolGrantSet {
                    tools,
                    ..ToolGrantSet::default()
                },
                output_contract: OutputContract::Any,
            },
            Duration::from_secs(60),
        )
    };
    let ticket = mk_ticket("inv_kpi", vec![AgentToolName::ReportKpi]);
    let no_grant = mk_ticket("inv_no", Vec::new());
    let (st, list) = send(
        &d,
        Method::POST,
        "/mcp",
        Some(ticket.expose()),
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(list["result"]["tools"].to_string().contains("report_kpi"));

    let cases: &[(Option<&RunTicket>, Value, StatusCode, bool)] = &[
        (
            None,
            json!({"name": "k", "value": 1}),
            StatusCode::UNAUTHORIZED,
            false,
        ),
        (
            Some(&no_grant),
            json!({"name": "k", "value": 1}),
            StatusCode::FORBIDDEN,
            false,
        ),
        (
            Some(&ticket),
            json!({"name": "  ", "value": 1}),
            StatusCode::OK,
            true,
        ),
        (
            Some(&ticket),
            json!({"name": "k", "value": null}),
            StatusCode::OK,
            true,
        ),
        (
            Some(&ticket),
            json!({"name": "coverage", "value": 88.5, "unit": "%"}),
            StatusCode::OK,
            false,
        ),
        (
            Some(&ticket),
            json!({"name": "coverage", "value": 92.0, "unit": "%"}),
            StatusCode::OK,
            false,
        ),
        (
            Some(&ticket),
            json!({"name": "warnings", "value": ["w1", "w2"]}),
            StatusCode::OK,
            false,
        ),
    ];
    for (idx, (tok, args, exp_st, exp_err)) in cases.iter().enumerate() {
        let rpc = json!({"jsonrpc": "2.0", "id": idx + 2, "method": "tools/call", "params": {"name": "report_kpi", "arguments": args}});
        let (st, res) = send(
            &d,
            Method::POST,
            "/mcp",
            tok.map(RunTicket::expose),
            Some(rpc),
        )
        .await?;
        assert_eq!(st, *exp_st, "case {idx}");
        if st == StatusCode::OK {
            assert_eq!(
                res["result"]["isError"],
                json!(*exp_err),
                "case {idx}: {res}"
            );
        }
    }
    let (_, after) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}/dashboard", session.id),
        None,
        None,
    )
    .await?;
    let dash: SessionDashboardResponse = serde_json::from_value(after)?;
    assert_eq!(
        dash.points
            .iter()
            .find(|p| p.pin_name == "coverage" && p.round == 1)
            .map(|p| p.value_json.as_str()),
        Some("92.0")
    );
    assert!(
        dash.available_unpinned_kpis
            .contains(&"warnings".to_owned())
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn dashboard_get_and_put_pins_support_dynamic_pin_unpin_with_backfill() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session) = boot(data.path(), ws.path()).await?;
    let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(ws.path()).store_db).await?;
    for r in 1..=25 {
        ws_db
            .record_round_dashboard_points(
                &session.id,
                r,
                &[
                    pt(&session.id, r, "coverage", "90", Some("%")),
                    pt(&session.id, r, "build_secs", &r.to_string(), Some("s")),
                ],
            )
            .await?;
    }

    let pins_url = format!("/api/sessions/{}/pins", session.id);
    let (st, pinned) = send(
        &d,
        Method::PUT,
        &pins_url,
        None,
        Some(json!({"pin_name": "build_secs", "label": "Build Time"})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let dash: SessionDashboardResponse = serde_json::from_value(pinned)?;
    assert_eq!(
        dash.points
            .iter()
            .filter(|p| p.pin_name == "build_secs")
            .map(|p| p.round)
            .collect::<Vec<_>>(),
        (6..=25).collect::<Vec<_>>()
    );
    assert!(
        !dash
            .available_unpinned_kpis
            .contains(&"build_secs".to_owned())
    );

    let (st, unpinned) = send(
        &d,
        Method::PUT,
        &pins_url,
        None,
        Some(json!({"pins": [{"pin_name": "coverage", "label": "Coverage", "unit": "%"}]})),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let dash: SessionDashboardResponse = serde_json::from_value(unpinned)?;
    assert_eq!(dash.pins.len(), 1);
    assert!(dash.points.iter().all(|p| p.pin_name == "coverage"));
    assert!(
        dash.available_unpinned_kpis
            .contains(&"build_secs".to_owned())
    );

    assert_eq!(
        send(
            &d,
            Method::PUT,
            &pins_url,
            None,
            Some(json!({"pin_name": "  "}))
        )
        .await?
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        send(
            &d,
            Method::PUT,
            &pins_url,
            None,
            Some(json!({"pin_name": "x".repeat(129)}))
        )
        .await?
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let fake_key = ["sk", "-", &"a1".repeat(14)].concat();
    assert_eq!(
        send(
            &d,
            Method::PUT,
            &pins_url,
            None,
            Some(json!({"pin_name": "leaked", "label": fake_key}))
        )
        .await?
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        send(
            &d,
            Method::GET,
            "/api/sessions/ses_missing/dashboard",
            None,
            None
        )
        .await?
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &d,
            Method::PUT,
            "/api/sessions/ses_missing/pins",
            None,
            Some(json!({"pins": []}))
        )
        .await?
        .0,
        StatusCode::NOT_FOUND
    );
    d.shutdown().await;
    Ok(())
}

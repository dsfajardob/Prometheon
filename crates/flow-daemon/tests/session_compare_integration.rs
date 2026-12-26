#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! COMPARE-02: a session keeps its resolved settings from launch, and two sessions of one flow
//! compare with only the settings that differ; sessions of different flows answer 400.

mod support;

use std::{path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Project, Session, SessionCompareResponse,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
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
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(serde_json::to_vec(&body)?)
        })?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn flow(id: &str) -> TestResult<Value> {
    let agent = |node: &str| json!({"node_id": node, "label": node, "agent_id": format!("agt_{node}"), "turn_id": "build", "position": {"x": 0, "y": 0}});
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "build", "order_index": 1, "title": "Build", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": [], "agents": [agent("dev"), agent("qa")],
        "repeat": {"mode": {"kind": "rounds", "count": 3}},
        "connections": [
            {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "dev", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
            {"id": "e2", "from_node": "dev", "from_port": "text", "to_node": "qa", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
        ],
    }))?;
    Ok(serde_json::to_value(
        TurnRoundFlowEngine.compile_config_to_graph(&config)?,
    )?)
}

async fn boot(data: &Path, ws: &Path) -> TestResult<(RunningDaemon, Project)> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes)).await?;
    for (id, name) in [("agt_dev", "Builder"), ("agt_qa", "Checker")] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": name, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "Be careful.", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    for id in ["flw_cmp", "flw_other"] {
        let (st, body) = send(&d, Method::POST, "/api/flows", flow(id)?).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");
    }
    let (st, project) = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws}),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    Ok((d, serde_json::from_value(project)?))
}

async fn launch(
    d: &RunningDaemon,
    project: &Project,
    flow_id: &str,
    overrides: Value,
    delivery: &str,
) -> TestResult<Session> {
    let req = json!({"project_id": project.id, "flow_id": flow_id, "title": flow_id, "brief": "Goal", "yolo_enabled": false,
        "turns": [], "node_overrides": overrides, "delivery_policy": delivery});
    let (st, body) = send(d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    Ok(serde_json::from_value(body)?)
}

#[tokio::test]
async fn two_sessions_of_a_flow_compare_by_their_launch_settings() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path()).await?;
    let plain = launch(
        &d,
        &project,
        "flw_cmp",
        json!([]),
        "AfterEachRoundIntegration",
    )
    .await?;
    // A project-wide model change set between the two launches: every run of the later session
    // takes it (OVERRIDES-02: agent, node, project for all agents, project for one, session),
    // so its snapshot records it and the comparison shows it on each agent.
    let all = json!({"updates": [{"agent_id": null, "override_patch": {"model": "other-model"},
        "expected_revision": null, "replace": false}]});
    let uri = format!("/api/projects/{}/agent-overrides", project.id);
    // The override write opens a deferred transaction that reads, then writes
    // (`overrides_db.rs`), so a write the launch left running can answer SQLITE_BUSY at once;
    // reported to Line A. Retried here so this test is about the snapshot only.
    let mut put = send(&d, Method::PUT, &uri, all.clone()).await?;
    for _ in 0..5 {
        if put.0.is_success() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        put = send(&d, Method::PUT, &uri, all.clone()).await?;
    }
    assert!(put.0.is_success(), "{}: {}", put.0, put.1);
    let changed = launch(
        &d,
        &project,
        "flw_cmp",
        json!([{"node_id": "qa", "changes": {"main_prompt": "Check twice"}}]),
        "Manual",
    )
    .await?;
    let other = launch(
        &d,
        &project,
        "flw_other",
        json!([]),
        "AfterEachRoundIntegration",
    )
    .await?;

    let snapshot = plain
        .settings_snapshot
        .as_ref()
        .ok_or("no settings snapshot")?;
    let dev = snapshot
        .agents
        .iter()
        .find(|a| a.node_id.as_str() == "dev")
        .ok_or("no dev agent")?;
    assert_eq!(
        (dev.harness.as_deref(), dev.model.as_deref()),
        (Some("Hermes"), Some("hermes-default"))
    );
    assert_eq!(dev.prompt.as_deref(), Some("Be careful.\n\nGo"));
    // The flow repeats 3 rounds: its repeat plan counts the rounds, not the flow's max_rounds.
    assert_eq!(
        snapshot.flow_settings.get("max_rounds").map(String::as_str),
        Some("3")
    );
    let setting = |name: &str| snapshot.flow_settings.get(name).map(String::as_str);
    assert_eq!(
        setting("repeat"),
        Some(r#"{"mode":{"kind":"rounds","count":3}}"#)
    );
    // The launch named no commit author: the session's default, as its own field holds.
    assert_eq!(setting("commit_author"), Some(r#""KeepAgentName""#));
    assert_eq!(setting("delivery"), Some(r#""AfterEachRoundIntegration""#));

    let uri = format!(
        "/api/sessions/compare?left={}&right={}",
        plain.id, changed.id
    );
    let (st, body) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let cmp: SessionCompareResponse = serde_json::from_value(body)?;
    assert!(!cmp.settings_unknown);
    let keys: Vec<&str> = cmp
        .setting_differences
        .iter()
        .map(|s| s.key.as_str())
        .collect();
    assert_eq!(
        keys,
        [
            "agent.dev.model",
            "agent.qa.model",
            "agent.qa.prompt",
            "flow.delivery"
        ],
        "the project's model change, the changed instructions and the launch's delivery differ"
    );
    let value = |key: &str| {
        cmp.setting_differences
            .iter()
            .find(|s| s.key == key)
            .map(|s| (s.left.as_deref(), s.right.as_deref()))
    };
    assert_eq!(
        value("agent.dev.model"),
        Some((Some("hermes-default"), Some("other-model")))
    );
    assert_eq!(
        value("agent.qa.prompt"),
        Some((
            Some("Be careful.\n\nGo"),
            Some("Be careful.\n\nCheck twice")
        ))
    );

    let uri = format!("/api/sessions/compare?left={}&right={}", plain.id, other.id);
    let (st, body) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
    let uri = format!("/api/sessions/compare?left={}&right=ses_missing", plain.id);
    assert_eq!(
        send(&d, Method::GET, &uri, Value::Null).await?.0,
        StatusCode::NOT_FOUND
    );
    Ok(())
}

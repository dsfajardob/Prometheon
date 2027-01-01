#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Changing a step of a running session over fake CLIs: a step that runs is refused, a step that
//! has not started takes the change (the driver runs it with it), a handoff from a later step is
//! refused, and a finished session changes nothing.

mod support;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, Session, SessionStatus, TurnStatus,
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
        let bin: PathBuf =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness");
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
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// `s1` (slow) → `s2` → `s3`, each step's agent fed by the one before.
fn flow() -> TestResult<Value> {
    let steps = [("s1", "agt_slow"), ("s2", "agt_ok"), ("s3", "agt_ok")];
    let (mut turns, mut agents, mut links) = (Vec::new(), Vec::new(), Vec::new());
    let mut from = ("start".to_owned(), "out");
    for (i, (step, agent)) in steps.iter().enumerate() {
        let node = format!("n_{step}");
        turns.push(json!({"id": step, "order_index": i + 1, "title": step, "description": "", "output_name": format!("out_{step}"), "output_kind": "Any"}));
        agents.push(json!({"node_id": node, "label": node, "agent_id": agent, "turn_id": step, "position": {"x": i, "y": 0}}));
        links.push(json!({"id": format!("e_{step}"), "from_node": from.0, "from_port": from.1, "to_node": node, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}));
        from = (node, "text");
    }
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_edit", "name": "edit", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": turns, "inputs": [], "loops": [], "agents": agents, "connections": links,
    }))?;
    Ok(serde_json::to_value(
        TurnRoundFlowEngine.compile_config_to_graph(&config)?,
    )?)
}

async fn boot(data: &Path, ws: &Path) -> TestResult<(RunningDaemon, Value)> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes)).await?;
    for (id, prompt) in [("agt_ok", "Go"), ("agt_slow", "#fake sleep_ms=2500\nGo")] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    assert_eq!(
        send(&d, Method::POST, "/api/flows", flow()?).await?.0,
        StatusCode::CREATED
    );
    let body = json!({"name": "P", "description": "", "root_path": ws});
    let (st, project) = send(&d, Method::POST, "/api/projects", body).await?;
    assert_eq!(st, StatusCode::CREATED);
    Ok((d, project["id"].clone()))
}

async fn read(d: &RunningDaemon, s: &Session) -> TestResult<Session> {
    let (_, body) = send(
        d,
        Method::GET,
        &format!("/api/sessions/{}", s.id),
        Value::Null,
    )
    .await?;
    Ok(serde_json::from_value(body)?)
}

async fn wait_for(
    d: &RunningDaemon,
    s: &Session,
    done: impl Fn(&Session) -> bool,
) -> TestResult<Session> {
    for _ in 0..300 {
        let now = read(d, s).await?;
        if done(&now) {
            return Ok(now);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!(
        "the session never got there: {:?}",
        read(d, s)
            .await?
            .turns
            .iter()
            .map(|t| t.status)
            .collect::<Vec<_>>()
    )
    .into())
}

#[tokio::test]
async fn a_step_that_has_not_started_changes_and_the_driver_runs_it_so() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path()).await?;
    let req = json!({"project_id": project, "flow_id": "flw_edit", "title": "edit", "brief": "Goal", "yolo_enabled": false, "turns": []});
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let s: Session = serde_json::from_value(body)?;
    wait_for(&d, &s, |s| {
        s.turns
            .first()
            .is_some_and(|t| t.status == TurnStatus::Running)
    })
    .await?;
    let uri = |step: &str| format!("/api/sessions/{}/steps/{step}", s.id);

    // The step that runs keeps what it runs with.
    let (st, body) = send(
        &d,
        Method::PATCH,
        &uri("s1"),
        json!({"conversation_turns": 3}),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["fields"][0]["code"], "step_locked", "{body}");

    // A later step never feeds an earlier one.
    let back = json!({"add_links": [{"from_node": "n_s3", "to_node": "n_s2"}]});
    let (st, body) = send(&d, Method::PATCH, &uri("s2"), back).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    // A change of nothing writes nothing.
    let (st, body) = send(&d, Method::PATCH, &uri("s2"), json!({})).await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["fields"][0]["code"], "nothing_to_change", "{body}");

    // s2 names its output anew; s3 also takes s1's output. Both before they start.
    let (st, body) = send(
        &d,
        Method::PATCH,
        &uri("s2"),
        json!({"output_name": "notes", "output_kind": "Text"}),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let more = json!({"add_links": [{"from_node": "n_s1", "to_node": "n_s3", "handoff_mode": "pass_through"}]});
    let (st, body) = send(&d, Method::PATCH, &uri("s3"), more).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let changed: Session = serde_json::from_value(body)?;
    let flow = changed
        .launch_snapshot
        .as_ref()
        .map(|l| &l.flow)
        .ok_or("no snapshot")?;
    assert!(
        flow.connections
            .iter()
            .any(|c| c.from_node.as_str() == "n_s1" && c.to_node.as_str() == "n_s3")
    );
    let s2 = changed.turns.get(1).ok_or("no s2")?;
    assert!(
        s2.activity
            .iter()
            .any(|a| a.text.starts_with("Changed before it ran")),
        "{:?}",
        s2.activity
    );

    // The driver ran s2 with its new output name.
    let done = wait_for(&d, &s, |s| s.status == SessionStatus::Completed).await?;
    let label = done
        .turns
        .get(1)
        .and_then(|t| t.outputs.first())
        .map(|o| o.label.clone());
    assert_eq!(label.as_deref(), Some("notes"));
    let (st, _) = send(
        &d,
        Method::PATCH,
        &uri("s3"),
        json!({"conversation_turns": 0}),
    )
    .await?;
    assert_eq!(st, StatusCode::CONFLICT);
    d.shutdown().await;
    Ok(())
}

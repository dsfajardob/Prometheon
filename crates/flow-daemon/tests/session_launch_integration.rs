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
    AgentProfile, CliProviderDetector, EventFilter, EventPayload, EventStore, FlowConfigFile,
    FlowEngineBackend, FlowGraph, FolderPreflightStatus, HarnessDetection, HarnessId, LoginState,
    NodeId, Project, Session, SessionEvent, SessionPreflightResponse, StepId, TurnStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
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
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn launch_flow() -> TestResult<FlowGraph> {
    let step = |id: &str, i: u32, skip: Value| json!({"id": id, "order_index": i, "title": id, "description": "", "output_kind": "Any", "skippable_when": skip});
    let agent = |node: &str, step: &str| json!({"node_id": node, "label": node, "agent_id": "agt_launch", "turn_id": step, "position": {"x": 0, "y": 0}});
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_launch", "name": "Launch", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [step("spec", 1, json!("input_is_spec")), step("build", 2, Value::Null)],
        "inputs": [{"node_id": "input-goal", "label": "Goal", "media_kind": "Workspace", "position": {"x": 1, "y": 1},
            "value": {"Workspace": {"repo_root": ".", "commit_sha": "HEAD", "hidden_ref": "HEAD", "diff_asset": null}}}],
        "loops": [], "agents": [agent("a1", "spec"), agent("a2", "build")],
        "connections": [link("e1", "start", "out", "a1"), link("e2", "a1", "text", "a2")],
    }))?;
    Ok(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)
}

async fn boot(data: &Path, ws: &Path) -> TestResult<(RunningDaemon, Project)> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes)).await?;
    let agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_launch", "project_id": null, "name": "Builder", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    persist_global_agent_profile_file_first(&d.state().db, data, &agent, registry, false, None)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let (st, _) = send(
        &d,
        Method::POST,
        "/api/flows",
        serde_json::to_value(launch_flow()?)?,
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let body = json!({"name": "P", "description": "", "root_path": ws});
    let (st, project) = send(&d, Method::POST, "/api/projects", body).await?;
    assert_eq!(st, StatusCode::CREATED);
    Ok((d, serde_json::from_value(project)?))
}

fn blob_count(ws: &Path) -> usize {
    walk(&ws.join(".prometheon/assets"))
}

fn walk(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .map(|e| {
                if e.path().is_dir() {
                    walk(&e.path())
                } else {
                    1
                }
            })
            .sum()
    })
}

#[tokio::test]
async fn preflight_reports_defaults_impacts_cli_alerts_shell_and_inputs() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path()).await?;
    let base = json!({"project_id": project.id, "flow_id": "flw_launch", "title": "T", "brief": "Goal", "yolo_enabled": true, "turns": []});
    let mut first = base.clone();
    first["cards_by"] = json!("user");
    let (st, _) = send(&d, Method::POST, "/api/sessions", first).await?;
    assert_eq!(st, StatusCode::CREATED);

    let mut req = base.clone();
    req["disabled_node_ids"] = json!(["a1"]);
    req["node_overrides"] = json!([{"node_id": "a2", "changes": {"provider": "Codex"}}]);
    let (st, body) = send(&d, Method::POST, "/api/sessions/preflight", req).await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let resp: SessionPreflightResponse = serde_json::from_value(body)?;
    let find = |code: &str| {
        resp.report
            .checks
            .iter()
            .find(|c| c.id.starts_with(code))
            .map(|c| c.status)
    };
    assert_eq!(find("node_turned_off"), Some(FolderPreflightStatus::Warn));
    assert_eq!(
        find("harness_not_installed"),
        Some(FolderPreflightStatus::Fail)
    );
    assert!(!resp.report.can_launch);
    assert_eq!(resp.defaults.cards_by, Some(flow_contracts::CardsBy::User));
    assert_eq!(resp.inputs.len(), 1);

    let (_, body) = send(&d, Method::POST, "/api/sessions/preflight", base).await?;
    let resp: SessionPreflightResponse = serde_json::from_value(body)?;
    assert!(resp.report.can_launch);
    assert!(
        resp.report
            .checks
            .iter()
            .any(|c| c.id.starts_with("shell_unattended"))
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn launch_stores_snapshot_blobs_and_events_and_invalid_launches_write_nothing() -> TestResult
{
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path()).await?;
    let base = json!({"project_id": project.id, "flow_id": "flw_launch", "title": "T", "brief": "# Spec\nDo it", "yolo_enabled": false, "turns": []});

    let over_cap = format!(
        "data:image/png;base64,{}",
        "A".repeat((10 << 20) / 3 * 4 + 8)
    );
    let turn = json!({"title": "x", "round": 1, "requires": "", "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
        "human_gate": false, "loop_label": null, "agent_names": []});
    let change =
        |changes: Value| json!({"node_overrides": [{"node_id": "a2", "changes": changes}]});
    for (patch, field) in [
        (
            json!({"attachments": [{"name": "../x.png", "path": "aGVsbG8=", "kind": "Image"}]}),
            "attachments.0.name",
        ),
        (
            json!({"attachments": [{"name": "x.png", "path": "not base64!", "kind": "Image"}]}),
            "attachments.0.path",
        ),
        (
            json!({"attachments": [{"name": "x.png", "path": over_cap, "kind": "Image"}]}),
            "attachments.0.path",
        ),
        (
            json!({"node_overrides": [{"node_id": "ghost", "changes": {}}]}),
            "node_overrides.0.node_id",
        ),
        (change(json!({"provider": "Codex"})), "nodes.a2"),
        (
            change(json!({"model": "--dangerously-skip-permissions"})),
            "node_overrides.0.changes",
        ),
        (
            change(json!({"system_prompt": "use sk-ant-api03-abcdef0123456789xyz"})),
            "node_overrides.0.changes.system_prompt",
        ),
        (
            json!({"repeat": {"mode": {"kind": "once"}, "rules": [{"when": "round >= 2",
                "ends": "session", "reason": "use sk-ant-api03-abcdef0123456789xyz"}]}}),
            "repeat.rules",
        ),
        (json!({"flow_id": "flw_ghost"}), "flow_id"),
        (
            json!({"turns": [turn], "attachments": [{"name": "x.png", "path": "aGVsbG8=", "kind": "Image"}]}),
            "attachments",
        ),
    ] {
        let mut req = base.clone();
        for (key, value) in patch.as_object().ok_or("patch")? {
            req[key] = value.clone();
        }
        let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let named = body["fields"][0]["field"].as_str().unwrap_or_default();
        assert!(named.starts_with(field), "{field}: {body}");
    }
    let (_, sessions) = send(&d, Method::GET, "/api/sessions", Value::Null).await?;
    assert_eq!(sessions.as_array().map(Vec::len), Some(0));
    assert_eq!(blob_count(ws.path()), 0);

    let mut req = base.clone();
    req["input_is_spec"] = json!(true);
    req["attachments"] =
        json!([{"name": "mock.png", "path": "data:image/png;base64,aGVsbG8=", "kind": "Image"}]);
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let session: Session = serde_json::from_value(body)?;
    let statuses: Vec<_> = session.turns.iter().map(|t| t.status).collect();
    assert_eq!(statuses, [TurnStatus::Skipped, TurnStatus::Pending]);
    let snap = session.launch_snapshot.clone().ok_or("no snapshot")?;
    assert_eq!(snap.skipped_step_ids, [StepId::from("spec")]);
    let files = snap.attachments.clone().unwrap_or_default();
    let names: Vec<_> = files.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["mock.png", "spec.md"]);
    assert!(files.iter().all(|a| a.hash.is_some()));
    assert_eq!(blob_count(ws.path()), 3, "flow, attachment, spec");

    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws.path()).await? else {
        return Err("workspace not open".into());
    };
    let filter = EventFilter {
        session_id: Some(session.id.clone()),
        run_id: None,
    };
    let events: Vec<_> = store.db().event_store().replay(&filter, 0, 50).await?;
    let kinds: Vec<_> = events
        .iter()
        .filter_map(|e| match &e.payload {
            EventPayload::Session(SessionEvent::SessionStarted { .. }) => {
                Some("started".to_owned())
            }
            EventPayload::Session(SessionEvent::TurnStarted { step_id, .. }) => {
                Some(step_id.to_string())
            }
            EventPayload::Session(_) | EventPayload::Run(_) => None,
        })
        .collect();
    assert_eq!(kinds, ["started", "build"]);

    let mut graph = launch_flow()?;
    graph.name = "Renamed".to_owned();
    let (st, _) = send(
        &d,
        Method::PUT,
        "/api/flows/flw_launch",
        serde_json::to_value(graph)?,
    )
    .await?;
    assert!(st.is_success());
    let (_, body) = send(
        &d,
        Method::GET,
        &format!("/api/sessions/{}", session.id),
        Value::Null,
    )
    .await?;
    let reread: Session = serde_json::from_value(body)?;
    assert_eq!(reread.launch_snapshot, Some(snap));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn launch_takes_files_over_two_megabytes_and_freezes_the_nodes_turned_off() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path()).await?;
    let big = format!("data:text/plain;base64,{}", "QUJD".repeat(800_000));
    let req = json!({"project_id": project.id, "flow_id": "flw_launch", "title": "", "brief": "Ship it\nmore", "yolo_enabled": false,
        "turns": [], "input_is_spec": true, "disabled_node_ids": ["a1"], "attachments": [{"name": "big.txt", "path": big, "kind": "Text"}]});
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let session: Session = serde_json::from_value(body)?;
    assert_eq!(session.title, "Ship it");
    assert!(session.turns[0].agents.is_empty(), "a1 is off");
    let snap = session.launch_snapshot.ok_or("no snapshot")?;
    assert_eq!(snap.disabled_node_ids, Some(vec![NodeId::new("a1")]));

    let pre = json!({"project_id": project.id, "flow_id": "flw_launch", "title": "T", "brief": "", "yolo_enabled": false, "turns": []});
    let (_, body) = send(&d, Method::POST, "/api/sessions/preflight", pre).await?;
    let resp: SessionPreflightResponse = serde_json::from_value(body)?;
    assert_eq!(
        resp.defaults.disabled_node_ids,
        Some(vec![NodeId::new("a1")])
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn launch_honours_flow_offs_and_serves_active_files_as_downloads() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, project) = boot(data.path(), ws.path()).await?;
    let mut graph = launch_flow()?;
    for node in graph.nodes.iter_mut().filter(|n| n.id == NodeId::new("a1")) {
        node.ui_meta.get_or_insert_with(Default::default).enabled = Some(false);
    }
    let (st, body) = send(
        &d,
        Method::PUT,
        "/api/flows/flw_launch",
        serde_json::to_value(graph)?,
    )
    .await?;
    assert!(st.is_success(), "{body}");
    let base = json!({"project_id": project.id, "flow_id": "flw_launch", "title": "T", "brief": "b", "yolo_enabled": false,
        "turns": [], "input_is_spec": true});

    // The flow file turns a1 off: left out of its turn, frozen, but not seeded as the user's choice.
    let mut req = base.clone();
    req["attachments"] = json!([{"name": "page.html", "path": "data:text/html;base64,PHNjcmlwdD4=", "kind": "Text"}]);
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let session: Session = serde_json::from_value(body)?;
    assert!(session.turns[0].agents.is_empty(), "a1 is off in the flow");
    let snap = session.launch_snapshot.ok_or("no snapshot")?;
    assert_eq!(snap.disabled_node_ids, Some(vec![NodeId::new("a1")]));
    assert_eq!(snap.chosen_disabled_node_ids, None);
    let page = snap
        .attachments
        .iter()
        .flatten()
        .find(|a| a.name == "page.html");
    let hash = page
        .and_then(|a| a.hash.clone())
        .ok_or("no html attachment")?;
    let get = Request::builder()
        .uri(format!("/api/assets/{hash}"))
        .header(header::HOST, d.addr().to_string())
        .body(Body::empty())?;
    let resp = d.router().oneshot(get).await?;
    assert_eq!(resp.status(), StatusCode::OK);
    let h = resp.headers();
    let value = |name: header::HeaderName| {
        h.get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(value(header::CONTENT_TYPE), "application/octet-stream");
    assert_eq!(value(header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert_eq!(value(header::CONTENT_SECURITY_POLICY), "sandbox");
    assert_eq!(value(header::CONTENT_DISPOSITION), "attachment");

    // Off only in its file, a1 is the flow's design: no warning (the form reads its off state
    // from the flow's node). Turned off by the project as well, it is warned of.
    for (project_off, warned) in [(vec![], vec![]), (vec!["a1"], vec![NodeId::new("a1")])] {
        let settings = json!({"settings": {"disabled_node_ids": project_off}});
        let uri = format!("/api/projects/{}", project.id);
        let (st, body) = send(&d, Method::PATCH, &uri, settings).await?;
        assert!(st.is_success(), "{body}");
        let (_, body) = send(&d, Method::POST, "/api/sessions/preflight", base.clone()).await?;
        let resp: SessionPreflightResponse = serde_json::from_value(body)?;
        assert_eq!(resp.defaults.disabled_node_ids, None);
        let off: Vec<_> = resp
            .report
            .checks
            .iter()
            .filter(|c| c.id.starts_with("node_turned_off"))
            .filter_map(|c| c.node_id.clone())
            .collect();
        assert_eq!(off, warned, "project off: {project_off:?}");
    }
    let settings = json!({"settings": {"disabled_node_ids": []}});
    let uri = format!("/api/projects/{}", project.id);
    send(&d, Method::PATCH, &uri, settings).await?;

    // The session turns a1 back on through its node changes.
    let mut req = base;
    req["node_overrides"] = json!([{"node_id": "a1", "changes": {"enabled": true}}]);
    let (st, body) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    let session: Session = serde_json::from_value(body)?;
    assert_eq!(session.turns[0].agents.len(), 1, "a1 is back on");
    let snap = session.launch_snapshot.ok_or("no snapshot")?;
    assert_eq!(snap.disabled_node_ids, Some(vec![]));
    d.shutdown().await;
    Ok(())
}

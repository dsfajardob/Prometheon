#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A session's run takes its agent's settings in the order OVERRIDES-02 gives the layers: the
//! flow node's change, the project's change for every agent, the project's change for this
//! agent, then the session's change, each above the one before (over a fake CLI that logs its
//! arguments).

mod support;

use std::{
    collections::BTreeMap, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, DiscoveredModels, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, HarnessModelDef, LoginState,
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

/// One CLI found installed: its harness and the fake that stands for it.
struct FakeCli(&'static str, PathBuf);

#[async_trait]
impl CliProviderDetector for FakeCli {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new(self.0),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.1.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn call(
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

/// Starts `launch` as a session and waits for it to end: the last line its CLI logged.
async fn session_args(d: &RunningDaemon, launch: Value, bin: &TempDir) -> TestResult<String> {
    let (status, session) = call(d, Method::POST, "/api/sessions", launch).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let uri = format!(
        "/api/sessions/{}",
        session["id"].as_str().unwrap_or_default()
    );
    let mut last = Value::Null;
    for _ in 0..300 {
        let (_, body) = call(d, Method::GET, &uri, Value::Null).await?;
        if body["status"] == "Completed" {
            let calls = std::fs::read_to_string(bin.path().join("calls"))?;
            return Ok(calls.lines().last().unwrap_or_default().to_owned());
        }
        last = body;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let said: Vec<&Value> = (last["turns"].as_array().into_iter().flatten())
        .flat_map(|t| t["activity"].as_array().into_iter().flatten())
        .map(|a| &a["text"])
        .collect();
    Err(format!("{uri} did not complete: {} {said:?}", last["status"]).into())
}

#[tokio::test]
async fn a_run_lays_the_project_between_the_flow_node_and_the_session() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli = bin.path().join("hermes");
    // One line per call: its model and effort (the prompts it is given span lines).
    let script = format!(
        "#!/bin/sh\nout=''\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in --model|--effort) out=\"$out $1 $2\";; esac\n  shift\ndone\necho \"$out\" >> '{}/calls'\necho done\n",
        bin.path().display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeCli("Hermes", cli)))
        .await?;

    let agent = serde_json::from_value(json!({
        "id": "agt_a", "project_id": null, "name": "agt_a", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    persist_global_agent_profile_file_first(
        &d.state().db,
        data.path(),
        &agent,
        registry,
        false,
        None,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    // The flow node runs the agent at a low effort.
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_layers", "name": "layers", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": "", "output_kind": "Text"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "a", "label": "a", "agent_id": "agt_a", "turn_id": "one", "position": {"x": 1, "y": 0},
            "overrides": {"effort": "low"}}],
        "connections": [{"id": "e_a", "from_node": "start", "from_port": "out", "to_node": "a", "to_port": "prompt",
            "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = call(&d, Method::POST, "/api/flows", graph).await?;
    assert!(status.is_success(), "{status} {body}");

    // The project raises the effort of every agent, and of this one more.
    let body = json!({"name": "P", "description": "", "root_path": ws.path()});
    let project = call(&d, Method::POST, "/api/projects", body).await?.1;
    let pid = project["id"].as_str().unwrap_or_default();
    let updates = json!({"updates": [
        {"agent_id": null, "override_patch": {"effort": "medium"}, "expected_revision": 0, "replace": false},
        {"agent_id": "agt_a", "override_patch": {"effort": "high"}, "expected_revision": 0, "replace": false},
    ]});
    let uri = format!("/api/projects/{pid}/agent-overrides");
    let (status, body) = call(&d, Method::PUT, &uri, updates).await?;
    assert_eq!(status, StatusCode::OK, "{body}");

    let launch = json!({"project_id": pid, "flow_id": "flw_layers", "title": "layers", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let args = session_args(&d, launch.clone(), &bin).await?;
    assert!(
        args.contains("--effort high"),
        "the project's changes lie over the flow node's: {args}"
    );

    // The session's change lies over the project's.
    let mut launch = launch;
    launch["node_overrides"] = json!([{"node_id": "a", "changes": {"effort": "low"}}]);
    let args = session_args(&d, launch, &bin).await?;
    assert!(
        args.contains("--effort low"),
        "the session's change lies over the project's: {args}"
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_runs_sub_agents_follow_the_projects_switch() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let cli = bin.path().join("claude");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fixture = std::fs::canonicalize(fixture.join("fake-cli-provider.mjs"))?;
    // One line per call: the tools it is given.
    let script = format!(
        "#!/bin/sh\nexport FAKE_CLI_NO_DELIVERABLE=1\nprev=''\nfor a in \"$@\"; do\n  if [ \"$prev\" = --tools ]; then echo \"$a\" >> '{}/calls'; fi\n  prev=\"$a\"\ndone\nexec node '{}' --provider claude \"$@\"\n",
        bin.path().display(),
        fixture.display()
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeCli("ClaudeCode", cli));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let agent = serde_json::from_value(json!({
        "id": "agt_c", "project_id": null, "name": "agt_c", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6", "effort": null,
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    let saved = persist_global_agent_profile_file_first(
        &d.state().db,
        data.path(),
        &agent,
        registry,
        false,
        None,
    );
    saved.await.map_err(|e| format!("{e:?}"))?;
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_subs", "name": "subs", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": "", "output_kind": "Text"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "a", "label": "a", "agent_id": "agt_c", "turn_id": "one", "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e_a", "from_node": "start", "from_port": "out", "to_node": "a", "to_port": "prompt",
            "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = call(&d, Method::POST, "/api/flows", graph).await?;
    assert!(status.is_success(), "{status} {body}");
    // The project turns the CLI's own sub-agents off for every agent.
    let body = json!({"name": "P", "description": "", "root_path": ws.path()});
    let project = call(&d, Method::POST, "/api/projects", body).await?.1;
    let pid = project["id"].as_str().unwrap_or_default();
    let updates = json!({"updates": [{"agent_id": null, "override_patch": {"sub_agents": false},
        "expected_revision": 0, "replace": false}]});
    let uri = format!("/api/projects/{pid}/agent-overrides");
    let (status, body) = call(&d, Method::PUT, &uri, updates).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let launch = json!({"project_id": pid, "flow_id": "flw_subs", "title": "subs", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    let (status, session) = call(&d, Method::POST, "/api/sessions", launch).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let calls = bin.path().join("calls");
    let mut tools = String::new();
    for _ in 0..300 {
        tools = std::fs::read_to_string(&calls).unwrap_or_default();
        if !tools.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        tools.contains("Read") && !tools.contains("Task"),
        "{tools:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// Claude Code and Codex both found installed, each standing for itself.
struct TwoClis(PathBuf, PathBuf);

#[async_trait]
impl CliProviderDetector for TwoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let found = |(id, path): (&str, &PathBuf)| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(path.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        };
        [("ClaudeCode", &self.0), ("Codex", &self.1)]
            .into_iter()
            .map(found)
            .collect()
    }
}

/// FINDINGS #1: a session that moves a Claude Code agent to Codex runs Codex, with Codex's
/// own default model (never the agent's Claude model); a model of another CLI for it is refused
/// before anything runs, with both CLIs named.
#[tokio::test]
async fn a_sessions_change_of_cli_runs_that_cli_and_refuses_a_model_it_cannot_run() -> TestResult {
    let (data, ws, bin) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let fixture = std::fs::canonicalize(fixture.join("fake-cli-provider.mjs"))?;
    // One line per call: which CLI ran, and the model and effort it was given.
    for name in ["claude", "codex"] {
        let script = format!(
            "#!/bin/sh\nout='{name}'\nprev=''\nfor a in \"$@\"; do\n  if [ \"$prev\" = --model ]; then out=\"$out --model $a\"; fi\n  if [ \"$prev\" = --effort ]; then out=\"$out --effort $a\"; fi\n  case \"$a\" in model_reasoning_effort=*) out=\"$out -c $a\";; esac\n  prev=\"$a\"\ndone\necho \"$out\" >> '{calls}/calls'\nexport FAKE_CLI_NO_DELIVERABLE=1 FAKE_CLI_RESULT_TEXT=Done.\nexec node '{fixture}' --provider {name} \"$@\"\n",
            calls = bin.path().display(),
            fixture = fixture.display()
        );
        std::fs::write(bin.path().join(name), script)?;
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(bin.path().join(name), mode)?;
    }
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(TwoClis(bin.path().join("claude"), bin.path().join("codex")));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    // What each CLI reports it can run.
    let models =
        |id: &str, model: &str, efforts: &[&str]| -> TestResult<(HarnessId, DiscoveredModels)> {
            let def: HarnessModelDef =
                serde_json::from_value(json!({"id": model, "label": model, "efforts": efforts}))?;
            let found = DiscoveredModels {
                models: vec![def],
                default_model: Some(model.to_owned()),
            };
            Ok((HarnessId::new(id), found))
        };
    d.state()
        .harness_registry
        .set_discovered_models(BTreeMap::from([
            models("ClaudeCode", "claude-opus-5-5", &["high", "max"])?,
            models("Codex", "gpt-6-codex", &["low", "high"])?,
        ]));
    let agent = serde_json::from_value(json!({
        "id": "agt_m", "project_id": null, "name": "agt_m", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-opus-5-5", "effort": "max",
            "system_prompt": "", "main_prompt": "Go", "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
    }))?;
    let registry = d.state().harness_registry.as_ref();
    let saved = persist_global_agent_profile_file_first(
        &d.state().db,
        data.path(),
        &agent,
        registry,
        false,
        None,
    );
    saved.await.map_err(|e| format!("{e:?}"))?;
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_move", "name": "move", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "one", "order_index": 1, "title": "one", "description": "", "output_kind": "Text"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "a", "label": "Writer", "agent_id": "agt_m", "turn_id": "one", "position": {"x": 1, "y": 0}}],
        "connections": [{"id": "e_a", "from_node": "start", "from_port": "out", "to_node": "a", "to_port": "prompt",
            "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = call(&d, Method::POST, "/api/flows", graph).await?;
    assert!(status.is_success(), "{status} {body}");
    let body = json!({"name": "P", "description": "", "root_path": ws.path()});
    let project = call(&d, Method::POST, "/api/projects", body).await?.1;
    let pid = project["id"].as_str().unwrap_or_default();
    let mut launch = json!({"project_id": pid, "flow_id": "flw_move", "title": "move", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});

    launch["node_overrides"] = json!([{"node_id": "a", "changes": {"provider": "Codex"}}]);
    let ran = session_args(&d, launch.clone(), &bin).await?;
    assert_eq!(
        ran, "codex --model gpt-6-codex",
        "Codex runs, with its own model and none of Claude's effort"
    );
    let with_effort = json!({"provider": "Codex", "effort": "high"});
    launch["node_overrides"] = json!([{"node_id": "a", "changes": with_effort}]);
    let ran = session_args(&d, launch.clone(), &bin).await?;
    assert_eq!(
        ran, "codex --model gpt-6-codex -c model_reasoning_effort=\"high\"",
        "an effort the session names goes to Codex"
    );

    let foreign = json!({"provider": "Codex", "model": "claude-opus-5-5"});
    launch["node_overrides"] = json!([{"node_id": "a", "changes": foreign}]);
    let (status, body) = call(&d, Method::POST, "/api/sessions", launch).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let text = body.to_string();
    for part in [
        "model_of_other_cli",
        "claude-opus-5-5",
        "Claude Code",
        "Codex",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    let calls = std::fs::read_to_string(bin.path().join("calls"))?;
    assert!(!calls.contains("claude"), "Claude Code never ran: {calls}");
    d.shutdown().await;
    Ok(())
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A step whose CLI fails records why, once, where it failed: the turn and the agent whose run
//! failed carry a failure of the right kind in the CLI's own words (its exit status, its last
//! error line, a refused sign-in), an agent of the step that never ran carries none, and
//! "Needs you" names the failure on its row.

mod support;

use std::{
    fmt::Write as _,
    os::unix::fs::PermissionsExt,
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
    AgentProfile, AttentionKind, AttentionSnapshot, CliProviderDetector, FailureKind,
    FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState, Session, SessionId,
    TurnStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn send(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn ok(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    match send(d, m, uri, body).await? {
        (status, value) if status.is_success() => Ok(value),
        (status, value) => Err(format!("{uri}: {status} {value}").into()),
    }
}

/// A fake Hermes CLI that runs the shell lines of the first marker its prompt holds, an agent
/// per marker (`agt_<marker>`), a daemon over `root/data` and the project of `root/ws`.
async fn boot(root: &Path, answers: &[(&str, &str)]) -> TestResult<(RunningDaemon, Value)> {
    let dir = root.display();
    let mut cases = String::new();
    for (marker, lines) in answers {
        std::fs::write(root.join(format!("{marker}.sh")), lines)?;
        let _ = writeln!(cases, "*{marker}*) exec sh '{dir}/{marker}.sh' \"$p\" ;;");
    }
    let script = format!("#!/bin/sh\np=\"$*\"\ncase \"$p\" in\n{cases}*) echo done ;;\nesac\n");
    std::fs::write(root.join("hermes"), script)?;
    std::fs::set_permissions(root.join("hermes"), std::fs::Permissions::from_mode(0o755))?;
    std::fs::create_dir_all(root.join("ws"))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(root.join("hermes")));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    for (marker, _) in answers {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": format!("agt_{}", marker.to_lowercase()), "project_id": null, "name": marker, "role": "worker",
            "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": marker, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        persist_global_agent_profile_file_first(
            &d.state().db,
            &root.join("data"),
            &agent,
            registry,
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }
    let project = json!({"name": "P", "description": "", "root_path": root.join("ws")});
    let project = ok(&d, Method::POST, "/api/projects", project).await?;
    Ok((d, project["id"].clone()))
}

/// Saves flow `id`: one step "Build" whose first agent (`marker`) hands its text to `then`.
async fn save_flow(d: &RunningDaemon, id: &str, marker: &str, then: &str) -> TestResult {
    let agent = |node: &str, marker: &str, x: u32| {
        json!({"node_id": node, "label": node, "turn_id": "s_build",
            "agent_id": format!("agt_{}", marker.to_lowercase()), "position": {"x": x, "y": 0}})
    };
    let link = |from: &str, to: &str| {
        let out = if from == "start" { "out" } else { "text" };
        json!({"id": format!("{from}-{to}"), "from_node": from, "from_port": out, "to_node": to,
            "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
    };
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 99, "y": 0}},
        "turns": [{"id": "s_build", "order_index": 1, "title": "Build", "description": ""}],
        "agents": [agent("n_first", marker, 1), agent("n_then", then, 2)],
        "connections": [link("start", "n_first"), link("n_first", "n_then")],
        "inputs": [], "loops": [],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    ok(d, Method::POST, "/api/flows", graph).await.map(drop)
}

async fn launch(d: &RunningDaemon, project: &Value, flow: &str) -> TestResult<SessionId> {
    let req = json!({"project_id": project, "flow_id": flow, "title": flow, "brief": "Ship it",
        "yolo_enabled": false, "turns": [], "max_rounds": 1, "delivery_policy": "Manual"});
    let s = ok(d, Method::POST, "/api/sessions", req).await?;
    Ok(SessionId::new(s["id"].as_str().ok_or("no id")?))
}

/// Reads the session until its step "Build" failed (at most 60 s).
async fn failed(d: &RunningDaemon, sid: &SessionId) -> TestResult<Session> {
    let mut last = String::new();
    for _ in 0..600 {
        let s: Session = serde_json::from_value(
            ok(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?,
        )?;
        let build = s.turns.iter().find(|t| t.title == "Build");
        if build.is_some_and(|t| t.status == TurnStatus::Failed) {
            return Ok(s);
        }
        last = format!(
            "{:?} {:?}",
            s.status,
            build.map(|t| (t.status, &t.activity))
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the step never failed: {last}").into())
}

#[tokio::test]
async fn a_failed_cli_run_records_its_kind_and_words_on_its_turn_and_agent_only() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let answers = [
        (
            "CRASH_STEP",
            "echo 'working on it'\necho 'Error: the build tool crashed' >&2\nexit 3",
        ),
        (
            "LOGIN_STEP",
            "echo 'Invalid API key · Please run /login' >&2\nexit 1",
        ),
        ("NEXT_STEP", "echo fine"),
    ];
    let (d, project) = boot(&root, &answers).await?;
    let outcome = async {
        save_flow(&d, "flw_crash", "CRASH_STEP", "NEXT_STEP").await?;
        save_flow(&d, "flw_login", "LOGIN_STEP", "NEXT_STEP").await?;
        let crash = launch(&d, &project, "flw_crash").await?;
        let login = launch(&d, &project, "flw_login").await?;

        let s = failed(&d, &crash).await?;
        let build = s
            .turns
            .iter()
            .find(|t| t.title == "Build")
            .ok_or("no Build")?;
        let failure = build
            .failure
            .as_ref()
            .ok_or("the turn recorded no failure")?;
        assert_eq!(failure.kind, FailureKind::CliExit, "{failure:?}");
        assert_eq!(failure.exit_code, Some(3), "{failure:?}");
        assert!(
            failure.summary.contains("the build tool crashed"),
            "{failure:?}"
        );
        assert_eq!(failure.agent_name.as_deref(), Some("CRASH_STEP"));
        assert!(failure.run_id.is_some() && failure.node_id.is_some());
        let agent = |name: &str| build.agents.iter().find(|a| a.agent_name == name);
        let crashed = agent("CRASH_STEP").ok_or("no CRASH_STEP")?;
        assert_eq!(
            crashed.failure.as_ref().map(|f| f.kind),
            Some(FailureKind::CliExit)
        );
        let next = agent("NEXT_STEP").ok_or("no NEXT_STEP")?;
        assert!(
            next.failure.is_none(),
            "an agent that never ran failed nothing"
        );

        let s = failed(&d, &login).await?;
        let build = s
            .turns
            .iter()
            .find(|t| t.title == "Build")
            .ok_or("no Build")?;
        let kind = build.failure.as_ref().map(|f| f.kind);
        assert_eq!(kind, Some(FailureKind::CliAuth), "{:?}", build.failure);

        let snap: AttentionSnapshot =
            serde_json::from_value(ok(&d, Method::GET, "/api/attention", Value::Null).await?)?;
        let row = (snap.items.iter())
            .find(|i| i.kind == AttentionKind::FailedTurn && i.session_id == crash)
            .ok_or("no Needs you row")?;
        assert_eq!(
            row.failure.as_ref().map(|f| f.kind),
            Some(FailureKind::CliExit)
        );
        assert!(
            row.reason.as_deref().is_some_and(|r| r.contains("crashed")),
            "{row:?}"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

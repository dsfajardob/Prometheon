#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The prompt follows the node (TEAM-07D), over a fake Hermes CLI that logs each prompt: in a
//! checked specification step a Cards agent whose node asks for Text is told to write text to
//! the node's file and to start with the Size line; the writer it hands to is asked for neither
//! cards nor a size, and the session's size is read from the first writer's document.

mod support;

use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentProfile, AppetiteChoice, CliProviderDetector, FlowConfigFile, FlowEngineBackend,
    HarnessDetection, HarnessId, LoginState, Session, SessionStatus,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, agent_configs::persist_global_agent_profile_file_first,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeHermes(std::path::PathBuf);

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

async fn ok(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {value}").into());
    }
    Ok(value)
}

/// How the specification step of the fixture is shaped.
#[derive(Clone, Copy)]
enum Shape {
    /// The first writer captures and protects `docs/spec.md` (beginning `Size: L`); checked.
    Checked,
    /// Neither checked nor protected (the spec step as the one skipped for a given spec): the
    /// first writer only answers `Size: L`, the second writes `docs/arch.md` (its agent's
    /// declared document, without a Size line).
    Unchecked,
}

/// Runs a two-writer specification step (the first writer's agent has a Cards contract, its
/// node asks for Text; it hands to the second) over a fake Hermes that logs each writer's
/// prompt, in a session that chose `appetite`; returns the ended session and both prompts.
async fn run(shape: Shape, appetite: Option<&str>) -> TestResult<(Session, String, String)> {
    let (data, ws, logs) = (
        tempfile::TempDir::new()?,
        tempfile::TempDir::new()?,
        tempfile::TempDir::new()?,
    );
    let (doc, dir) = ("docs/spec.md", logs.path().display());
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*CHECK_SPEC*) echo approved ;;\n\
         *WRITE_SPEC*) printf '%s' \"$*\" > '{dir}/first.log'; mkdir -p docs; printf 'Size: L\\n# Spec\\n' > {doc}; echo written ;;\n\
         *ANSWER_SPEC*) printf '%s' \"$*\" > '{dir}/first.log'; printf 'Size: L\\n# Spec\\n' ;;\n\
         *REFINE_SPEC*) printf '%s' \"$*\" > '{dir}/second.log'; mkdir -p docs; printf '# Arch\\n' > docs/arch.md; echo refined ;;\nesac\n"
    );
    let cli = logs.path().join("hermes");
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let (first_prompt, second_contract, step, first_extra) = match shape {
        Shape::Checked => (
            "WRITE_SPEC",
            json!({"kind": "any"}),
            json!({"check_by": "n_check", "protected_documents": [doc]}),
            json!({"output_kind": "Text", "output_globs": [doc]}),
        ),
        Shape::Unchecked => (
            "ANSWER_SPEC",
            json!({"kind": "text", "expected_files": ["docs/arch.md"]}),
            json!({"skippable_when": "input_is_spec"}),
            json!({"output_kind": "Text"}),
        ),
    };
    let agents = [
        ("agt_first", first_prompt, json!({"kind": "cards"})),
        ("agt_second", "REFINE_SPEC", second_contract),
        ("agt_check", "CHECK_SPEC", json!({"kind": "verdict"})),
    ];
    for (id, prompt, contract) in agents {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": contract, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        }))?;
        let registry = d.state().harness_registry.as_ref();
        let db = &d.state().db;
        persist_global_agent_profile_file_first(db, data.path(), &agent, registry, false, None)
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    let link = |from: &str, port: &str, to: &str| json!({"id": format!("{from}-{to}"), "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let with = |mut v: Value, extra: &Value| {
        if let (Some(v), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            v.extend(e.clone());
        }
        v
    };
    let node = |id: &str, agent: &str, x: u32, extra: Value| {
        with(
            json!({"node_id": id, "label": id, "agent_id": agent, "turn_id": "spec", "position": {"x": x, "y": 0}}),
            &extra,
        )
    };
    let (mut agents, mut connections) = (
        vec![
            node("n_first", "agt_first", 1, first_extra),
            node("n_second", "agt_second", 2, json!({})),
        ],
        vec![
            link("start", "out", "n_first"),
            link("n_first", "text", "n_second"),
        ],
    );
    if matches!(shape, Shape::Checked) {
        agents.push(node(
            "n_check",
            "agt_check",
            3,
            json!({"output_kind": "Verdict"}),
        ));
        connections.push(link("n_second", "text", "n_check"));
    }
    let turn = json!({"id": "spec", "order_index": 1, "title": "spec", "description": "", "output_kind": "Text"});
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_node", "name": "node", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [with(turn, &step)], "agents": agents, "connections": connections, "inputs": [], "loops": [],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    ok(&d, Method::POST, "/api/flows", graph).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws.path()});
    let project = ok(&d, Method::POST, "/api/projects", project).await?;
    let mut req = json!({"project_id": project["id"], "flow_id": "flw_node", "title": "n", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1});
    if let Some(size) = appetite {
        req = with(req, &json!({"appetite": size}));
    }
    let sid = ok(&d, Method::POST, "/api/sessions", req).await?["id"]
        .as_str()
        .ok_or("no session id")?
        .to_owned();
    let mut session = None;
    for _ in 0..300 {
        let uri = format!("/api/sessions/{sid}");
        let s: Session = serde_json::from_value(ok(&d, Method::GET, &uri, Value::Null).await?)?;
        if matches!(s.status, SessionStatus::Completed | SessionStatus::Failed) {
            session = Some(s);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    let session = session.ok_or("the session never ended")?;
    assert_eq!(session.status, SessionStatus::Completed);
    let first = std::fs::read_to_string(logs.path().join("first.log"))?;
    let second = std::fs::read_to_string(logs.path().join("second.log"))?;
    Ok((session, first, second))
}

#[tokio::test]
async fn the_first_writer_is_asked_for_its_file_and_the_size_the_second_for_neither() -> TestResult
{
    let (session, first, second) = run(Shape::Checked, None).await?;
    assert!(
        first.contains("Expected output: text, written to docs/spec.md."),
        "{first}"
    );
    assert!(
        first.contains("Start your answer with one line `Size: Small`"),
        "{first}"
    );
    for prompt in [&first, &second] {
        assert!(!prompt.to_lowercase().contains("cards"), "{prompt}");
    }
    assert!(!second.contains("Size:"), "{second}");
    assert!(!second.contains("## Appetite"), "{second}");
    assert_eq!(session.resolved_appetite, Some(AppetiteChoice::Large));
    Ok(())
}

/// Held to a size, the second writer still hears the limit, and no writer is asked for a size.
#[tokio::test]
async fn held_to_a_size_the_second_writer_still_hears_the_limit() -> TestResult {
    let (_, first, second) = run(Shape::Checked, Some("small")).await?;
    for prompt in [&first, &second] {
        assert!(
            prompt.contains("This session's appetite is Small"),
            "{prompt}"
        );
        assert!(!prompt.contains("`Size:"), "{prompt}");
    }
    Ok(())
}

/// Unchecked and unprotected, the size is the first writer's answer, not the second's document.
#[tokio::test]
async fn the_size_is_read_from_the_first_writers_answer() -> TestResult {
    let (session, first, second) = run(Shape::Unchecked, None).await?;
    assert!(first.contains("`Size: Small`"), "{first}");
    assert!(!second.contains("`Size:"), "{second}");
    assert_eq!(session.resolved_appetite, Some(AppetiteChoice::Large));
    Ok(())
}

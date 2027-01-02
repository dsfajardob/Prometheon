#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A file an agent was asked to write, over a fake CLI: when its run ends well without it, the
//! step is still Done and says so in plain words, as a warning on its run's output check and in
//! the step's activity. A file it wrote, or no file asked for, says nothing; nor does the
//! agent's own file when its node asks for another one.

mod support;

use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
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

async fn ok(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(m)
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

/// Four Text steps, one agent each: `wrote` is asked for `docs/a.md` (its contract) and any
/// `docs/*.md` (its node) and writes it, `skipped` is asked for `docs/fix-plan.md` and only
/// answers, `plain` is asked for no file, and `notes` runs a writer whose own file is
/// `docs/guide.md` in a node that asks for `RELEASE_NOTES.md` instead, which it writes.
fn flow_file() -> Value {
    let link = |i: u32, from: (&str, &str), to: &str| json!({"id": format!("e{i}"), "from_node": from.0, "from_port": from.1, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let step = |id: &str, n: u32| json!({"id": id, "order_index": n, "title": id, "description": "", "output_kind": "Text"});
    json!({
        "schema_version": 1, "flow_id": "flw_files", "name": "files", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [step("wrote", 1), step("skipped", 2), step("plain", 3), step("notes", 4)],
        "agents": [
            {"node_id": "n_w", "label": "n_w", "agent_id": "agt_wrote", "turn_id": "wrote", "position": {"x": 1, "y": 0}, "output_globs": ["docs/*.md"]},
            {"node_id": "n_s", "label": "n_s", "agent_id": "agt_skipped", "turn_id": "skipped", "position": {"x": 2, "y": 0}},
            {"node_id": "n_p", "label": "n_p", "agent_id": "agt_plain", "turn_id": "plain", "position": {"x": 3, "y": 0}},
            {"node_id": "n_n", "label": "n_n", "agent_id": "agt_notes", "turn_id": "notes", "output_kind": "Text", "position": {"x": 4, "y": 0}, "output_globs": ["RELEASE_NOTES.md"]}],
        "connections": [link(0, ("start", "out"), "n_w"), link(1, ("n_w", "text"), "n_s"), link(2, ("n_s", "text"), "n_p"), link(3, ("n_p", "text"), "n_n")],
        "inputs": [], "loops": [],
    })
}

#[tokio::test]
async fn a_file_asked_for_and_not_written_is_a_warning_and_the_step_is_done() -> TestResult {
    let (data, root, state) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let script = "#!/bin/sh\ncase \"$*\" in\n\
        *WRITE_IT*) mkdir -p docs && echo plan > docs/a.md && echo wrote ;;\n\
        *SKIP_IT*) echo 'The plan is to fix the parser.' ;;\n\
        *NOTES_IT*) echo '# Release notes' > RELEASE_NOTES.md && echo wrote ;;\n\
        *) echo done ;;\nesac\n";
    let cli = state.path().join("hermes");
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
    let text = |files: &[&str]| json!({"kind": "text", "expected_files": files});
    for (id, name, prompt, contract) in [
        ("agt_wrote", "Doc Writer", "WRITE_IT", text(&["docs/a.md"])),
        (
            "agt_skipped",
            "Bug Planner",
            "SKIP_IT",
            text(&["docs/fix-plan.md"]),
        ),
        ("agt_plain", "Quiet One", "PLAIN", json!({"kind": "any"})),
        // As the shipped `agt_starter_writer`: its own file is `docs/guide.md`.
        (
            "agt_notes",
            "Release Writer",
            "NOTES_IT",
            text(&["docs/guide.md"]),
        ),
    ] {
        let agent: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": name, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null,
                "system_prompt": "", "main_prompt": prompt, "tools": {"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []}},
            "output_contract": contract, "budgets": {"timeout_secs": 120, "max_turns": null, "max_consults": null},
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
    }
    let flow: FlowConfigFile = serde_json::from_value(flow_file())?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    ok(&d, Method::POST, "/api/flows", graph).await?;
    let body = json!({"name": "P", "description": "", "root_path": root.path()});
    let project = ok(&d, Method::POST, "/api/projects", body).await?;
    let launch = json!({"project_id": project["id"], "flow_id": "flw_files", "title": "a", "brief": "Goal",
        "yolo_enabled": false, "turns": [], "max_rounds": 1, "delivery_policy": "Manual"});
    let sid = ok(&d, Method::POST, "/api/sessions", launch).await?["id"].clone();
    let uri = format!("/api/sessions/{}", sid.as_str().ok_or("no id")?);
    let mut session = None;
    // Four steps of fake CLIs; under a full gate's parallel load a minute was not always enough.
    for _ in 0..1800 {
        let now: Session = serde_json::from_value(ok(&d, Method::GET, &uri, Value::Null).await?)?;
        if !matches!(now.status, SessionStatus::Running | SessionStatus::Pausing) {
            session = Some(now);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let session = session.ok_or("the session never ended")?;
    assert_eq!(session.status, SessionStatus::Completed, "{session:?}");
    let sentence =
        "Bug Planner was asked to write docs/fix-plan.md, but the file is not in its work.";
    let said = |turn: &str| -> TestResult<Vec<String>> {
        let t = (session.turns.iter())
            .find(|t| t.title == turn)
            .ok_or(format!("no turn {turn}"))?;
        assert_eq!(t.status, TurnStatus::Done, "{turn}: {t:?}");
        Ok((t.activity.iter())
            .filter(|a| a.text.contains("was asked to write"))
            .map(|a| a.text.clone())
            .collect())
    };
    assert_eq!(said("skipped")?, vec![sentence.to_owned()]);
    assert!(said("wrote")?.is_empty());
    assert!(said("plain")?.is_empty());
    assert!(said("notes")?.is_empty(), "the node's file wins");

    // The run's Inspect shows it with its output check, as a warning that passed.
    let invocations = ok(&d, Method::GET, &format!("{uri}/invocations"), Value::Null).await?;
    let told = invocations.to_string();
    assert!(told.contains(sentence), "{told}");
    assert!(told.contains("\"severity\":\"warning\""), "{told}");
    assert_eq!(told.matches("was asked to write").count(), 1, "{told}");
    d.shutdown().await;
    Ok(())
}

#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! HANDOVER-03C, fake CLIs only: "Used by" lists the created flows whose steps run a flow;
//! `/validate` warns of a value a step hands that its flow does not take; the handover reads
//! answer 404 for what is not there; "Write it as text" runs the parent's answering agent once,
//! read-only and with no commands, keeps the scrubbed prose beside the app's note, echoes it in
//! the parent's default chat, and answers 404, 409 and 422 without keeping anything.

mod support;

use std::{collections::BTreeMap, num::NonZeroU32, path::Path, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ChatMessage, ChatRole, ChildHandoverStatus, FlowConfigFile, FlowEngineBackend as _, FlowId,
    HandoverRecord, NodeId, SessionId,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::{TurnRoundFlowEngine, default_chat_id};
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const KEY: &str = "ghp_0123456789abcdefghijABCDEFGHIJ";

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
        .header(header::CONTENT_TYPE, "application/json");
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A fake `claude` in `<tmp>/bin`: a run records its arguments and whether it has a ticket in
/// `<tmp>/rec`, its stdin in `<tmp>/rec.stdin`, and prints `<tmp>/reply.jsonl`.
fn install_claude(tmp: &Path) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let fixture = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let (fixture, tmp_s) = (fixture.display(), tmp.display());
    let script = format!(
        r#"#!/usr/bin/env sh
if [ -z "$FLOW_NODE_ID" ]; then exec node '{fixture}' --provider claude "$@"; fi
export FAKE_CLI_NO_DELIVERABLE=1 FAKE_CLI_STREAM_FIXTURE='{tmp_s}/reply.jsonl'
cat > '{tmp_s}/rec.stdin'
{{ for a in "$@"; do echo "ARG $a"; done
  if [ -n "$PROMETHEON_RUN_TICKET" ]; then echo "TICKET set"; else echo "TICKET unset"; fi
}} > '{tmp_s}/rec'
exec node '{fixture}' --provider claude "$@" < '{tmp_s}/rec.stdin'
"#
    );
    let shim = tmp.join("bin/claude");
    std::fs::write(&shim, script)?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn get(d: &RunningDaemon, uri: &str) -> TestResult<(StatusCode, Value)> {
    send(d, Method::GET, uri, Value::Null).await
}

async fn write_text(d: &RunningDaemon, child: &str) -> TestResult<(StatusCode, Value)> {
    let uri = format!("/api/sessions/{child}/handover/text");
    send(d, Method::POST, &uri, Value::Null).await
}

fn reply(tmp: &Path, text: &str) -> TestResult {
    let result = json!({ "type": "result", "subtype": "success", "is_error": false,
        "result": text, "usage": { "input_tokens": 10, "output_tokens": 5 } });
    Ok(std::fs::write(
        tmp.join("reply.jsonl"),
        format!("{result}\n"),
    )?)
}

/// A daemon with the fake `claude`, a project on `<tmp>/ws`, a read-only agent on it and a
/// session; their ids.
async fn fixture(tmp: &Path) -> TestResult<(RunningDaemon, Value, String, SessionId)> {
    for dir in ["data", "bin", "ws"] {
        std::fs::create_dir_all(tmp.join(dir))?;
    }
    install_claude(tmp)?;
    let detector =
        HostCliProviderDetector::with_options(Some(vec![tmp.join("bin")]), Duration::from_secs(2));
    let config = DaemonConfig {
        data_dir: tmp.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(detector)).await?;
    let project = json!({ "name": "P", "description": "", "root_path": tmp.join("ws") });
    let (_, project) = send(&d, Method::POST, "/api/projects", project).await?;
    let tools =
        json!({ "read": true, "edit": true, "shell": true, "web": false, "library_item_ids": [] });
    let agent = json!({ "name": "Writer", "role": "Writer", "runtime": { "runtime_kind": "cli_harness",
        "provider": "ClaudeCode", "model": "claude-sonnet-4-6", "system_prompt": "You write.",
        "main_prompt": "{{brief}}", "tools": tools }, "output_contract": { "kind": "text",
        "expected_files": [] }, "budgets": { "timeout_secs": 60 } });
    let (status, agent) = send(&d, Method::POST, "/api/agents", agent).await?;
    assert!(status.is_success(), "{agent}");
    let agent = agent["id"].as_str().ok_or("no agent id")?.to_owned();
    let session = json!({ "project_id": project["id"], "title": "S", "brief": "B",
        "yolo_enabled": false, "turns": [] });
    let (_, session) = send(&d, Method::POST, "/api/sessions", session).await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session id")?);
    Ok((d, project, agent, sid))
}

/// A created flow of one step `step` holding `agents` and `subflows`, saved through the API.
async fn save_flow(d: &RunningDaemon, id: &str, agents: Value, subflows: Value) -> TestResult {
    let at = json!({ "x": 0, "y": 0 });
    let first = agents[0]["node_id"]
        .as_str()
        .or(subflows[0]["node_id"].as_str());
    let config = json!({ "schema_version": 1, "flow_id": id, "name": id, "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "start", "label": "Start", "position": at },
        "end_node": { "node_id": "end", "label": "End", "position": at },
        "turns": [{ "id": "step", "order_index": 1, "title": "step", "description": "", "output_kind": "Any" }],
        "inputs": [], "loops": [], "agents": agents, "subflow_nodes": subflows,
        "connections": [{ "id": "c0", "from_node": "start", "from_port": "out", "to_node": first,
            "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" }] });
    let config: FlowConfigFile = serde_json::from_value(config)?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    let (status, body) = send(d, Method::POST, "/api/flows", graph).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn used_by_lists_the_steps_that_run_a_flow_and_validate_warns_of_an_unknown_given()
-> TestResult {
    let tmp = TempDir::new()?;
    let (d, _, agent, _) = fixture(tmp.path()).await?;
    let pos = json!({ "x": 1, "y": 0 });
    let kid = json!([{ "node_id": "kid", "label": "kid", "agent_id": agent, "turn_id": "step", "position": pos }]);
    save_flow(&d, "flw_child", kid, json!([])).await?;
    let sub = json!([{ "node_id": "sub", "label": "Art", "flow_id": "flw_child", "output_kind": "Any",
        "turn_id": "step", "position": pos,
        "given_bindings": [{ "name": "tone", "value": { "from": "text", "text": "calm" } }] }]);
    save_flow(&d, "flw_top", json!([]), sub).await?;

    let used = |id: &str| format!("/api/flows/{id}/used-by");
    let (status, by) = get(&d, &used("flw_child")).await?;
    let want = json!([{ "flow_id": "flw_top", "flow_name": "flw_top", "node_id": "sub", "node_label": "Art" }]);
    assert_eq!((status, by), (StatusCode::OK, want));
    let (status, by) = get(&d, &used("flw_top")).await?;
    assert_eq!((status, by), (StatusCode::OK, json!([])));

    let uri = "/api/flows/flw_top/validate";
    let (status, checked) = send(&d, Method::POST, uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{checked}");
    let codes = |list: &str| -> Vec<Value> {
        let items = checked[list].as_array().cloned().unwrap_or_default();
        items.iter().map(|d| d["code"].clone()).collect()
    };
    assert_eq!(codes("warnings"), vec![json!("subflow_unknown_given")]);
    assert!(!codes("errors").contains(&json!("subflow_unknown_given")));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_it_as_text_keeps_the_scrubbed_prose_beside_the_note_and_echoes_it() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, _, agent, sid) = fixture(tmp.path()).await?;
    let store = d.state().workspaces.open(&tmp.path().join("ws")).await?;
    let note = "Built the board.\n```\nB-1 done\n```";
    let record = HandoverRecord {
        child_session_id: SessionId::new("ses_kid"),
        parent_session_id: sid.clone(),
        top_session_id: sid.clone(),
        parent_node_id: NodeId::new("art"),
        parent_round: 1,
        parent_iteration: 1,
        attempt: NonZeroU32::MIN,
        flow_id: FlowId::new("flw_child"),
        status: ChildHandoverStatus::Completed,
        reason: None,
        values: BTreeMap::from([("spec".to_owned(), json!("calm"))]),
        deliveries: Vec::new(),
        assets: Vec::new(),
        deterministic_note: note.to_owned(),
        open_items: Vec::new(),
        note_text: None,
        note_attribution: None,
        created_at_utc_ms: 1,
    };
    assert!(store.db().insert_handover_with_event(&record, None).await?);
    let (status, listed) = get(&d, &format!("/api/sessions/{sid}/handovers")).await?;
    assert_eq!(
        (status, listed),
        (StatusCode::OK, serde_json::to_value([&record])?)
    );
    for uri in [
        "/api/sessions/ses_none/handovers",
        "/api/sessions/ses_none/handover",
    ] {
        assert_eq!(get(&d, uri).await?.0, StatusCode::NOT_FOUND, "{uri}");
    }
    assert_eq!(write_text(&d, "ses_none").await?.0, StatusCode::NOT_FOUND);
    // Nobody can answer (the app's coordinator is an agent that is gone): no CLI starts.
    let settings = tmp.path().join("data/settings.json");
    let text = std::fs::read_to_string(&settings).unwrap_or_else(|_| "{}".to_owned());
    let mut file: Value = serde_json::from_str(&text)?;
    file["coordinator"] = json!({ "agent_id": "agt_missing_coordinator" });
    std::fs::write(&settings, file.to_string())?;
    let (status, refused) = write_text(&d, "ses_kid").await?;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(!tmp.path().join("rec").exists());
    // The flow's default responder answers for the parent session.
    let anchor = |id: &str| json!({ "node_id": id, "label": id, "position": { "x": 0, "y": 0 } });
    let flow = json!({ "schema_version": 1, "flow_id": "flw_top", "name": "Top", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine", "start_node": anchor("start"),
        "end_node": anchor("end"), "turns": [], "inputs": [], "loops": [], "connections": [],
        "agents": [], "default_responder_agent_id": agent });
    let launch = json!({ "flow": flow, "skipped_step_ids": [], "launched_at_utc_ms": 1 });
    sqlx::query("UPDATE sessions SET launch_snapshot_json = ?1 WHERE id = ?2")
        .bind(launch.to_string())
        .bind(sid.as_str())
        .execute(store.db().pool())
        .await?;
    reply(tmp.path(), " \u{7} ")?;
    assert_eq!(
        write_text(&d, "ses_kid").await?.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (_, kept) = get(&d, "/api/sessions/ses_kid/handover").await?;
    assert_eq!(kept, serde_json::to_value(&record)?);

    reply(tmp.path(), &format!("Prose\u{7} note with {KEY}."))?;
    let (status, written) = write_text(&d, "ses_kid").await?;
    assert_eq!(status, StatusCode::OK, "{written}");
    let written: HandoverRecord = serde_json::from_value(written)?;
    let text = "Prose note with [secret removed].";
    assert_eq!(written.note_text.as_deref(), Some(text));
    let who = written.note_attribution.clone().ok_or("no attribution")?;
    assert_eq!(
        (who.agent_id.as_str(), who.harness_id.as_str()),
        (agent.as_str(), "ClaudeCode")
    );
    // The app's note and the rest stay as they were.
    let unchanged = HandoverRecord {
        note_text: None,
        note_attribution: None,
        ..written.clone()
    };
    assert_eq!(unchanged, record);
    let (_, read) = get(&d, "/api/sessions/ses_kid/handover").await?;
    assert_eq!(read, serde_json::to_value(&written)?);
    // One read-only run with no commands and no ticket, the note fenced as data.
    let got = std::fs::read_to_string(tmp.path().join("rec"))?
        + &std::fs::read_to_string(tmp.path().join("rec.stdin"))?;
    assert!(
        got.contains("TICKET unset") && got.contains("````\nBuilt the board."),
        "{got}"
    );
    for refused in ["--mcp-config", "Bash", "Edit"] {
        let args = got.lines().filter(|l| l.starts_with("ARG"));
        assert!(
            !args.clone().any(|l| l.contains(refused)),
            "{refused}: {got}"
        );
    }
    let uri = format!("/api/chats/{}/messages", default_chat_id(&sid));
    let (_, chat) = get(&d, &uri).await?;
    let chat: Vec<ChatMessage> = serde_json::from_value(chat["messages"].clone())?;
    let echo = chat
        .iter()
        .find(|m| m.role == ChatRole::Orchestrator)
        .ok_or("no echo")?;
    assert!(echo.content.ends_with(text), "{}", echo.content);
    assert_eq!(echo.attribution.as_ref(), Some(&who));
    Ok(())
}

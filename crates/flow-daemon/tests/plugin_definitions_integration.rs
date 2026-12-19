#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Agents, flows and session templates a plugin contributes (PLUGDEF-01): validated at preview
//! and install, a read-only layer between shipped and user files while the plugin is on, removed
//! when it is turned off or uninstalled unless a flow still names them. No CLI is run.

use std::{path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection, HarnessId, LoginState};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Claude Code reported installed (nothing is probed or run), so the agent edit is accepted.
struct FakeClaude;
#[async_trait]
impl CliProviderDetector for FakeClaude {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: None,
            resolved_path: None,
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn call(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn shipped(rel: &str) -> TestResult<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../definitions")
        .join(rel);
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

fn agent(id: &str) -> TestResult<Value> {
    let mut a = shipped("agents/agt_starter_writer.json")?;
    a["agent_id"] = json!(id);
    a["name"] = json!(format!("Plugin {id}"));
    a["brain_write"] = json!(true);
    Ok(a)
}

/// A plugin package in `dir` whose files are `files` (relative path, JSON).
fn package(dir: &Path, id: &str, files: &[(&str, Value)]) -> TestResult<Value> {
    let mut contributes = json!({ "agents": [], "flows": [], "session_templates": [] });
    for (rel, body) in files {
        let kind = match rel.split('/').next() {
            Some("sessions") => "session_templates",
            other => other.unwrap_or_default(),
        };
        if let Some(list) = contributes[kind].as_array_mut() {
            list.push(json!(rel));
        }
        std::fs::create_dir_all(dir.join(rel).parent().unwrap_or(dir))?;
        std::fs::write(dir.join(rel), body.to_string())?;
    }
    let manifest = json!({ "schema_version": 2, "plugin_id": id, "name": id, "version": "1.0.0",
        "description": "Test plugin", "capabilities": [], "env_names": [], "settings_schema": [],
        "contributes": contributes });
    std::fs::write(dir.join("prometheon-plugin.json"), manifest.to_string())?;
    Ok(json!({ "kind": "local_folder", "path": dir }))
}

async fn install(d: &RunningDaemon, source: &Value) -> TestResult<(StatusCode, Value)> {
    let (status, preview) = call(
        d,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
    )
    .await?;
    if status != StatusCode::OK {
        return Ok((status, preview));
    }
    let req = json!({ "source": source, "approved_review_hash": preview["review_hash"],
                      "expected_pin": preview["pin"] });
    call(d, Method::POST, "/api/plugins/install", Some(req)).await
}

async fn turn(d: &RunningDaemon, id: &str, on: bool) -> TestResult<(StatusCode, Value)> {
    let req = json!({ "scope": { "kind": "app" }, "enabled": on });
    call(
        d,
        Method::PUT,
        &format!("/api/plugins/{id}/enablement"),
        Some(req),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn contributed_definitions_are_a_read_only_layer_while_the_plugin_is_on() -> TestResult {
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        plugin_clone_dir: data.join("clones"),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, Arc::new(FakeClaude)).await?;

    let mut flow = shipped("flows/flw_single_agent.json")?;
    flow["flow_id"] = json!("flw_plug");
    flow["agents"][0]["agent_id"] = json!("agt_plug");
    let mut session = shipped("sessions/tpl_session_direct_harness.json")?;
    session["template_id"] = json!("tpl_plug");
    let files = [
        ("agents/agt_plug.json", agent("agt_plug")?),
        ("flows/flw_plug.json", flow.clone()),
        ("sessions/tpl_plug.json", session),
    ];
    let source = package(&tmp.path().join("plug"), "plug", &files)?;
    // Installs off: nothing is in the index yet.
    assert_eq!(install(&d, &source).await?.0, StatusCode::CREATED);
    assert_eq!(
        call(&d, Method::GET, "/api/agents/agt_plug", None).await?.0,
        StatusCode::NOT_FOUND
    );

    // On: the agent, the flow and the template are there, with no grant and no YOLO.
    assert_eq!(turn(&d, "plug", true).await?.0, StatusCode::NO_CONTENT);
    let (status, a) = call(&d, Method::GET, "/api/agents/agt_plug", None).await?;
    assert_eq!(status, StatusCode::OK, "{a}");
    assert_eq!(
        (
            a["ui_meta"]["source_plugin_id"].as_str(),
            a["ui_meta"]["brain_write"].as_bool()
        ),
        (Some("plug"), Some(false))
    );
    assert_eq!(
        call(&d, Method::GET, "/api/flows/flw_plug", None).await?.0,
        StatusCode::OK
    );
    let (_, templates) = call(&d, Method::GET, "/api/session-templates", None).await?;
    let tpl = templates
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t["template_id"] == "tpl_plug")
        .cloned()
        .unwrap_or_default();
    assert_eq!(tpl["config"]["yolo_default"], json!(false));

    // A created flow names the plugin's agent: turning off answers 409 and changes nothing.
    flow["flow_id"] = json!("flw_mine");
    assert_eq!(
        call(&d, Method::POST, "/api/flows/import", Some(flow))
            .await?
            .0,
        StatusCode::CREATED
    );
    let (status, body) = turn(&d, "plug", false).await?;
    assert_eq!(
        (status, &body["plugin_refusal"]["code"]),
        (StatusCode::CONFLICT, &json!("in_use")),
        "{body}"
    );
    assert_eq!(body["plugin_refusal"]["flows"], json!(["flw_mine"]));
    assert_eq!(
        call(&d, Method::GET, "/api/agents/agt_plug", None).await?.0,
        StatusCode::OK
    );
    assert_eq!(
        call(&d, Method::DELETE, "/api/flows/flw_mine", None)
            .await?
            .0,
        StatusCode::NO_CONTENT
    );

    // An edit writes the user's own copy, which wins by id; the plugin's file is untouched.
    let mut edit = a.clone();
    edit["role"] = json!("Mine now");
    let (status, saved) = call(&d, Method::PUT, "/api/agents/agt_plug", Some(edit)).await?;
    assert_eq!(
        (status, saved["ui_meta"].get("source_plugin_id")),
        (StatusCode::OK, None),
        "{saved}"
    );
    assert!(data.join("agents/agt_plug.json").is_file());
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("plug/agents/agt_plug.json"))?,
        files[0].1.to_string()
    );

    // Off removes the layer; the user's own copy stays, also after uninstall.
    assert_eq!(turn(&d, "plug", false).await?.0, StatusCode::NO_CONTENT);
    assert_eq!(
        call(&d, Method::GET, "/api/flows/flw_plug", None).await?.0,
        StatusCode::NOT_FOUND
    );
    let (_, templates) = call(&d, Method::GET, "/api/session-templates", None).await?;
    assert!(!templates.to_string().contains("tpl_plug"));
    let (_, a) = call(&d, Method::GET, "/api/agents/agt_plug", None).await?;
    assert_eq!(a["role"], "Mine now");
    assert_eq!(
        call(&d, Method::DELETE, "/api/plugins/plug", None).await?.0,
        StatusCode::NO_CONTENT
    );
    assert!(data.join("agents/agt_plug.json").is_file());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contributed_file_that_collides_or_fails_validation_refuses_the_install() -> TestResult {
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    std::fs::create_dir_all(data.join("agents"))?;
    std::fs::write(
        data.join("agents/agt_mine.json"),
        agent("agt_mine")?.to_string(),
    )?;
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        plugin_clone_dir: data.join("clones"),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(config, Arc::new(FakeClaude)).await?;
    let mut secret = agent("agt_secret")?;
    secret["system_prompt"] = json!("use sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789");
    let cases = [
        (
            "shipped",
            "agents/agt_starter_writer.json",
            agent("agt_starter_writer")?,
            "agt_starter_writer",
        ),
        (
            "user",
            "agents/agt_mine.json",
            agent("agt_mine")?,
            "agt_mine",
        ),
        (
            "stem",
            "agents/other_name.json",
            agent("agt_other")?,
            "agt_other",
        ),
        ("secret", "agents/agt_secret.json", secret, "secret"),
    ];
    for (name, rel, body, says) in cases {
        let source = package(&tmp.path().join(name), name, &[(rel, body)])?;
        let (status, refusal) = install(&d, &source).await?;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{name}: {refusal}"
        );
        assert!(refusal.to_string().contains(says), "{name}: {refusal}");
        let req = json!({ "source": source, "approved_review_hash": "x", "expected_pin": null });
        let (status, _) = call(&d, Method::POST, "/api/plugins/install", Some(req)).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}: install");
    }
    let (_, list) = call(&d, Method::GET, "/api/plugins", None).await?;
    assert_eq!(list["installed"], json!([]));
    Ok(())
}

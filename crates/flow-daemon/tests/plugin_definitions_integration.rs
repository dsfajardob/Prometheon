#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Agents, flows and session templates a plugin contributes (PLUGDEF-01): validated at preview
//! and install, a read-only layer between shipped and user files while the plugin is on, removed
//! when it is turned off or uninstalled unless a flow or session still names them. No CLI is run.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{CliProviderDetector, HarnessDetection, HarnessId, LoginState, Session};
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

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let plugin_clone_dir = data.join("clones");
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        plugin_clone_dir,
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(config, Arc::new(FakeClaude)).await?)
}

/// The shipped single-agent flow as `id`, naming the agent `agent_id`.
fn flow(id: &str, agent_id: &str) -> TestResult<Value> {
    let mut f = shipped("flows/flw_single_agent.json")?;
    f["flow_id"] = json!(id);
    f["agents"][0]["agent_id"] = json!(agent_id);
    Ok(f)
}

fn ids(list: &Value) -> Vec<String> {
    let all = list.as_array().into_iter().flatten();
    all.filter_map(|v| {
        v["id"]
            .as_str()
            .or(v["template_id"].as_str())
            .map(str::to_owned)
    })
    .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn contributed_definitions_are_a_read_only_layer_while_the_plugin_is_on() -> TestResult {
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    let d = boot(&data).await?;
    let mut session = shipped("sessions/tpl_session_direct_harness.json")?;
    session["template_id"] = json!("tpl_plug");
    let files = [
        ("agents/agt_plug.json", agent("agt_plug")?),
        ("flows/flw_plug.json", flow("flw_plug", "agt_plug")?),
        ("sessions/tpl_plug.json", session),
    ];
    let source = package(&tmp.path().join("plug"), "plug", &files)?;
    // Installs off: nothing is in the definitions yet.
    assert_eq!(install(&d, &source).await?.0, StatusCode::CREATED);
    assert_eq!(
        call(&d, Method::GET, "/api/agents/agt_plug", None).await?.0,
        StatusCode::NOT_FOUND
    );

    // On: the agent, the flow (as a template) and the session template, with no grant, no YOLO.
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
    assert!(
        ids(&call(&d, Method::GET, "/api/flow-graph-templates", None)
            .await?
            .1)
        .contains(&"flw_plug".to_owned())
    );
    assert_eq!(
        call(&d, Method::GET, "/api/flows/flw_plug", None).await?.0,
        StatusCode::NOT_FOUND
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

    // The template is not deleted in place; a duplicate is the user's own.
    let tpl_uri = "/api/flow-graph-templates/flw_plug";
    assert_eq!(
        call(&d, Method::DELETE, tpl_uri, None).await?.0,
        StatusCode::NOT_FOUND
    );
    let (status, copy) = call(&d, Method::POST, &format!("{tpl_uri}/duplicate"), None).await?;
    assert_eq!(status, StatusCode::CREATED, "{copy}");
    let copy_id = copy["id"].as_str().unwrap_or_default().to_owned();
    assert!(
        data.join(format!("flow-templates/{copy_id}.json"))
            .is_file()
    );

    // A created flow and the copied template name the plugin's agent: off answers 409 naming
    // only that agent, and changes nothing.
    let mine = flow("flw_mine", "agt_plug")?;
    assert_eq!(
        call(&d, Method::POST, "/api/flows/import", Some(mine))
            .await?
            .0,
        StatusCode::CREATED
    );
    let (status, body) = turn(&d, "plug", false).await?;
    let r = &body["plugin_refusal"];
    assert_eq!(
        (status, &r["code"], &r["agents"]),
        (StatusCode::CONFLICT, &json!("in_use"), &json!(["agt_plug"])),
        "{body}"
    );
    let mut flows = vec![copy_id.clone(), "flw_mine".to_owned()];
    flows.sort();
    assert_eq!(r["flows"], json!(flows));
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
    let copy_uri = format!("/api/flow-graph-templates/{copy_id}");
    assert_eq!(
        call(&d, Method::DELETE, &copy_uri, None).await?.0,
        StatusCode::NO_CONTENT
    );

    // Edits write the user's own copies, which win by id; the plugin's files are untouched.
    let mut edit = a.clone();
    edit["role"] = json!("Mine now");
    let (status, saved) = call(&d, Method::PUT, "/api/agents/agt_plug", Some(edit)).await?;
    assert_eq!(
        (status, saved["ui_meta"].get("source_plugin_id")),
        (StatusCode::OK, None),
        "{saved}"
    );
    let mut tpl_edit = flow("flw_plug", "agt_plug")?;
    tpl_edit["name"] = json!("My template");
    let (status, body) = call(
        &d,
        Method::POST,
        "/api/flow-graph-templates/import",
        Some(tpl_edit),
    )
    .await?;
    assert!(status.is_success(), "{body}");
    assert!(
        data.join("agents/agt_plug.json").is_file()
            && data.join("flow-templates/flw_plug.json").is_file()
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("plug/agents/agt_plug.json"))?,
        files[0].1.to_string()
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("plug/flows/flw_plug.json"))?,
        files[1].1.to_string()
    );

    // Off removes the layer; the user's own copies stay, also after uninstall.
    assert_eq!(turn(&d, "plug", false).await?.0, StatusCode::NO_CONTENT);
    let (_, templates) = call(&d, Method::GET, "/api/session-templates", None).await?;
    assert!(!ids(&templates).contains(&"tpl_plug".to_owned()));
    let (_, doc) = call(&d, Method::GET, &format!("{tpl_uri}/config-file"), None).await?;
    assert_eq!(doc["config"]["name"], "My template");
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
async fn an_unfinished_session_naming_a_contributed_agent_blocks_off_and_uninstall() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data")).await?;
    let source = package(
        &tmp.path().join("plug"),
        "plug",
        &[("agents/agt_s.json", agent("agt_s")?)],
    )?;
    assert_eq!(install(&d, &source).await?.0, StatusCode::CREATED);
    assert_eq!(turn(&d, "plug", true).await?.0, StatusCode::NO_CONTENT);
    let root = tmp.path().join("project");
    std::fs::create_dir_all(&root)?;
    let req =
        json!({ "name": "P", "description": "", "root_path": root, "asset_output_subdir": null });
    let (status, project) = call(&d, Method::POST, "/api/projects", Some(req)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let session: Session = serde_json::from_value(json!({
        "id": "ses_plug", "project_id": project["id"], "project_name": "P", "title": "Uses agt_s",
        "brief": "", "status": "Running", "yolo_enabled": false, "delivered_round": 0,
        "current_round": 1, "delivery_policy": "Manual", "commit_author_mode": "UseGitConfig",
        "launch_snapshot": { "flow": flow("flw_x", "agt_s")?, "skipped_step_ids": [], "launched_at_utc_ms": 1 },
        "turns": [], "cards": [], "timeline": [], "assets": [],
        "created_at_utc_ms": 1, "updated_at_utc_ms": 1 }))?;
    let root = PathBuf::from(project["root_path"].as_str().unwrap_or_default());
    d.state()
        .workspaces
        .open(&root)
        .await?
        .db()
        .create_session(&session)
        .await?;

    let refusal = json!({ "code": "in_use", "agents": ["agt_s"], "flows": [],
        "sessions": [{ "workspace": root, "session_id": "ses_plug", "title": "Uses agt_s" }] });
    let (status, body) = turn(&d, "plug", false).await?;
    assert_eq!(
        (status, &body["plugin_refusal"]),
        (StatusCode::CONFLICT, &refusal),
        "{body}"
    );
    let (status, body) = call(&d, Method::DELETE, "/api/plugins/plug", None).await?;
    assert_eq!(
        (status, &body["plugin_refusal"]),
        (StatusCode::CONFLICT, &refusal),
        "{body}"
    );
    assert_eq!(
        call(&d, Method::GET, "/api/agents/agt_s", None).await?.0,
        StatusCode::OK
    );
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
    let d = boot(&data).await?;
    let first = package(
        &tmp.path().join("first"),
        "first",
        &[("agents/agt_shared.json", agent("agt_shared")?)],
    )?;
    assert_eq!(install(&d, &first).await?.0, StatusCode::CREATED);
    let mut secret = agent("agt_secret")?;
    secret["system_prompt"] = json!("use sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789");
    let mut program = agent("agt_program")?;
    let host_code = json!({ "runtime_kind": "custom_program", "source_path": "a.py", "approved_hash": "abc", "declaration_hash": "abc" });
    program
        .as_object_mut()
        .into_iter()
        .for_each(|o| o.extend(host_code.as_object().cloned().unwrap_or_default()));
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
            "your own definition",
        ),
        (
            "plugin",
            "agents/agt_shared.json",
            agent("agt_shared")?,
            "the plugin 'first'",
        ),
        (
            "stem",
            "agents/other_name.json",
            agent("agt_other")?,
            "agt_other",
        ),
        ("secret", "agents/agt_secret.json", secret, "secret"),
        (
            "program",
            "agents/agt_program.json",
            program,
            "custom program",
        ),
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
    assert_eq!(list["installed"].as_array().map(Vec::len), Some(1));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_project_blocks_off_only_when_there_is_something_to_check() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data")).await?;
    std::fs::create_dir_all(tmp.path().join("bare"))?;
    let bare = package(&tmp.path().join("bare"), "bare", &[])?;
    let named = package(
        &tmp.path().join("named"),
        "named",
        &[("agents/agt_n.json", agent("agt_n")?)],
    )?;
    for (id, source) in [("bare", &bare), ("named", &named)] {
        assert_eq!(install(&d, source).await?.0, StatusCode::CREATED);
        assert_eq!(turn(&d, id, true).await?.0, StatusCode::NO_CONTENT);
    }
    let root = tmp.path().join("gone");
    std::fs::create_dir_all(&root)?;
    let req =
        json!({ "name": "G", "description": "", "root_path": root, "asset_output_subdir": null });
    let (status, project) = call(&d, Method::POST, "/api/projects", Some(req)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    std::fs::remove_dir_all(&root)?;

    // Nothing contributed: the safety switch never depends on the projects being readable.
    assert_eq!(turn(&d, "bare", false).await?.0, StatusCode::NO_CONTENT);
    // A contributed agent must be checked, and a project that cannot be read is never skipped.
    let (status, body) = turn(&d, "named", false).await?;
    assert_eq!(
        (status, &body["plugin_refusal"]["code"]),
        (StatusCode::CONFLICT, &json!("project_unavailable")),
        "{body}"
    );
    Ok(())
}

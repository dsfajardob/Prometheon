#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Agents, flows and session templates a plugin contributes (PLUGDEF-01): validated at preview
//! and install, a read-only layer between shipped and user files while the plugin is on, removed
//! when it is turned off or uninstalled unless a flow or session still names them. No CLI is run.

mod support;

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
            // A path where nothing is: a run that got past its checks would fail to start it.
            resolved_path: Some("/nonexistent/prometheon-test/claude".into()),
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
    a["plugins"] = json!({ "notes_plugin": { "switches": { "save_notes": true } } });
    Ok(a)
}

fn named(id: &str, name: &str) -> TestResult<Value> {
    let mut a = agent(id)?;
    a["name"] = json!(name);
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
                      "expected_pin": preview["pin"],
                      "confirmed_notice_hash": preview["notice"]["notice_hash"] });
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
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(FakeClaude)).await?)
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
            a["ui_meta"]["plugins"]["notes_plugin"]["switches"]["save_notes"].as_bool()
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
    assert_eq!(tpl["source_plugin_id"], json!("plug"));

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
        // Names too, trimmed and case ignored: the shipped agt_starter_reviewer is "Code Reviewer".
        (
            "shipped_name",
            "agents/agt_aaa.json",
            named("agt_aaa", " code REVIEWER ")?,
            "the agent 'agt_starter_reviewer' (a shipped definition)",
        ),
        (
            "user_name",
            "agents/agt_bbb.json",
            named("agt_bbb", "plugin AGT_MINE")?,
            "the agent 'agt_mine' (your own definition)",
        ),
        (
            "plugin_name",
            "agents/agt_ccc.json",
            named("agt_ccc", "Plugin agt_shared")?,
            "the agent 'agt_shared' (the plugin 'first')",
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

/// A project at `tmp/<name>`, created through the API: its id and root.
async fn project(d: &RunningDaemon, tmp: &Path, name: &str) -> TestResult<(String, PathBuf)> {
    let root = tmp.join(name);
    std::fs::create_dir_all(&root)?;
    let req =
        json!({ "name": name, "description": "", "root_path": root, "asset_output_subdir": null });
    let (status, project) = call(d, Method::POST, "/api/projects", Some(req)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let id = project["id"].as_str().unwrap_or_default().to_owned();
    Ok((
        id,
        PathBuf::from(project["root_path"].as_str().unwrap_or_default()),
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contributed_agent_never_takes_a_name_from_a_user_file_in_the_index() -> TestResult {
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    let d = boot(&data).await?;
    let files = [("agents/agt_aaa.json", named("agt_aaa", "Taken Later")?)];
    let source = package(&tmp.path().join("late"), "late", &files)?;
    assert_eq!(install(&d, &source).await?.0, StatusCode::CREATED);
    assert_eq!(turn(&d, "late", true).await?.0, StatusCode::NO_CONTENT);
    d.shutdown().await;
    // A user file with that name appears while the app is closed (the API would refuse it).
    std::fs::create_dir_all(data.join("agents"))?;
    std::fs::write(
        data.join("agents/agt_zzz.json"),
        named("agt_zzz", "Taken Later")?.to_string(),
    )?;
    let shown = |d: &RunningDaemon, id: &'static str| {
        let uri = format!("/api/agents/{id}");
        let router = d.router();
        let (host, origin) = (d.addr().to_string(), d.origin());
        async move {
            let req = Request::builder()
                .uri(uri)
                .header(header::HOST, host)
                .header(header::ORIGIN, origin)
                .body(Body::empty())?;
            Ok::<_, Box<dyn std::error::Error>>(router.oneshot(req).await?.status())
        }
    };
    // The index already holds the contributed agent under the name: it gives the name up.
    let d = boot(&data).await?;
    assert_eq!(shown(&d, "agt_zzz").await?, StatusCode::OK);
    assert_eq!(shown(&d, "agt_aaa").await?, StatusCode::NOT_FOUND);
    d.shutdown().await;
    // A fresh index seeds the user file first.
    for f in ["state.db", "state.db-wal", "state.db-shm"] {
        let _ = std::fs::remove_file(data.join(f));
    }
    let d = boot(&data).await?;
    assert_eq!(shown(&d, "agt_zzz").await?, StatusCode::OK);
    assert_eq!(shown(&d, "agt_aaa").await?, StatusCode::NOT_FOUND);
    d.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_template_naming_a_contributed_agent_blocks_off() -> TestResult {
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    let d = boot(&data).await?;
    let mut own = shipped("sessions/tpl_session_direct_harness.json")?;
    own["template_id"] = json!("tpl_own");
    own["turns"][0]["agent_ids"] = json!(["agt_t"]);
    let files = [
        ("agents/agt_t.json", agent("agt_t")?),
        ("sessions/tpl_own.json", own.clone()),
    ];
    let source = package(&tmp.path().join("plug"), "plug", &files)?;
    assert_eq!(install(&d, &source).await?.0, StatusCode::CREATED);
    assert_eq!(turn(&d, "plug", true).await?.0, StatusCode::NO_CONTENT);
    // The plugin's own template leaves with it; the user's copy under another id stays.
    let mut mine = own;
    mine["template_id"] = json!("tpl_mine");
    std::fs::create_dir_all(data.join("session-templates"))?;
    std::fs::write(
        data.join("session-templates/tpl_mine.json"),
        mine.to_string(),
    )?;
    let (status, body) = turn(&d, "plug", false).await?;
    let refusal = json!({ "code": "in_use", "agents": ["agt_t"], "flows": [],
                          "session_templates": ["tpl_mine"] });
    assert_eq!(
        (status, &body["plugin_refusal"]),
        (StatusCode::CONFLICT, &refusal),
        "{body}"
    );
    assert!(
        body["detail"]
            .to_string()
            .contains("session template 'tpl_mine'")
    );
    std::fs::remove_file(data.join("session-templates/tpl_mine.json"))?;
    assert_eq!(turn(&d, "plug", false).await?.0, StatusCode::NO_CONTENT);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_binding_to_a_contributed_flow_template_blocks_uninstall() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data")).await?;
    let files = [("flows/flw_b.json", flow("flw_b", "agt_starter_writer")?)];
    let source = package(&tmp.path().join("plug"), "plug", &files)?;
    assert_eq!(install(&d, &source).await?.0, StatusCode::CREATED);
    assert_eq!(turn(&d, "plug", true).await?.0, StatusCode::NO_CONTENT);
    let (pid, _) = project(&d, tmp.path(), "bound").await?;
    let uri = format!("/api/projects/{pid}/flows/flw_b");
    let req = json!({ "slot_assignments": {} });
    let (status, body) = call(&d, Method::PUT, &uri, Some(req)).await?;
    assert!(status.is_success(), "{body}");
    let (status, body) = call(&d, Method::DELETE, "/api/plugins/plug", None).await?;
    let refusal = json!({ "code": "in_use", "agents": [], "flows": ["flw_b"] });
    assert_eq!(
        (status, &body["plugin_refusal"]),
        (StatusCode::CONFLICT, &refusal),
        "{body}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_of_a_plugin_whose_files_changed_are_hidden_and_never_run() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data")).await?;
    let dir = tmp.path().join("plug");
    let source = package(&dir, "plug", &[("agents/agt_h.json", agent("agt_h")?)])?;
    assert_eq!(install(&d, &source).await?.0, StatusCode::CREATED);
    assert_eq!(turn(&d, "plug", true).await?.0, StatusCode::NO_CONTENT);
    assert_eq!(
        call(&d, Method::GET, "/api/agents/agt_h", None).await?.0,
        StatusCode::OK
    );
    // The local folder changes: the plugin needs approval again, and no GET reindexes.
    let mut changed = agent("agt_h")?;
    changed["role"] = json!("Changed on disk");
    std::fs::write(dir.join("agents/agt_h.json"), changed.to_string())?;
    let (_, list) = call(&d, Method::GET, "/api/agents", None).await?;
    assert!(!ids(&list).contains(&"agt_h".to_owned()), "{list}");
    assert!(!ids(&list).is_empty());
    assert_eq!(
        call(&d, Method::GET, "/api/agents/agt_h", None).await?.0,
        StatusCode::NOT_FOUND
    );
    // Every list of agents leaves it out, not only this route (here the agent cards).
    let (_, cards) = call(&d, Method::GET, "/api/agents/cards", None).await?;
    let card_ids: Vec<&str> = (cards.as_array().into_iter().flatten())
        .filter_map(|c| c["agent_id"].as_str())
        .collect();
    assert!(
        !card_ids.is_empty() && !card_ids.contains(&"agt_h"),
        "{cards}"
    );
    assert!(d.state().db.get_agent(&"agt_h".into()).await?.is_some());
    let (_, root) = project(&d, tmp.path(), "ws").await?;
    let req = json!({ "workspace_root": root, "brief": "Say hello" });
    let (status, body) = call(&d, Method::POST, "/api/agents/agt_h/test", Some(req)).await?;
    assert_eq!(
        (status, &body["fields"][0]["code"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!("plugin_not_on")),
        "{body}"
    );
    assert!(body["detail"].to_string().contains("'plug'"), "{body}");
    Ok(())
}

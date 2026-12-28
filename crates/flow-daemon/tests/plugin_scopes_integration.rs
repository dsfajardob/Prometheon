#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A project's and an agent's plugin layers read back (PLUGAPI-01): `GET /api/plugins/scopes`
//! answers each layer's own change and the effective result outside a run, reading only; a flow
//! template a plugin contributes names that plugin. No CLI is run.

mod support;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, HarnessDetection, HarnessId, LoginState, WorkspacePaths,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const ID: &str = "plug";

/// Claude Code reported installed (nothing is probed or run).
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

struct Env {
    tmp: TempDir,
    d: RunningDaemon,
}

impl Env {
    async fn boot() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let config = DaemonConfig {
            data_dir: tmp.path().join("data"),
            port: 0,
            plugin_clone_dir: tmp.path().join("clones"),
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let d = start_daemon_with_detector(support::accepted(config), Arc::new(FakeClaude)).await?;
        Ok(Self { tmp, d })
    }

    async fn call(
        &self,
        m: Method,
        uri: &str,
        body: Option<Value>,
    ) -> TestResult<(StatusCode, Value)> {
        let req = Request::builder()
            .method(m)
            .uri(uri)
            .header(header::HOST, self.d.addr().to_string())
            .header(header::ORIGIN, self.d.origin())
            .header(header::CONTENT_TYPE, "application/json");
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let resp = self.d.router().oneshot(req.body(body)?).await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    }

    /// Installs (approved, off) a local plugin `ID` contributing `files` (relative path, JSON).
    async fn install(&self, files: &[(&str, Value)]) -> TestResult {
        let dir = self.tmp.path().join("pkg");
        let mut contributes = json!({ "agents": [], "flows": [], "session_templates": [] });
        for (rel, body) in files {
            let kind = rel.split('/').next().unwrap_or_default();
            if let Some(list) = contributes[kind].as_array_mut() {
                list.push(json!(rel));
            }
            std::fs::create_dir_all(dir.join(rel).parent().unwrap_or(&dir))?;
            std::fs::write(dir.join(rel), body.to_string())?;
        }
        let manifest = json!({ "schema_version": 2, "plugin_id": ID, "name": ID, "version": "1.0.0",
            "description": "Test plugin", "capabilities": [], "env_names": [],
            "settings_schema": [{ "key": "limit", "label": "Limit", "field_type": "integer",
                                  "default_value": 5, "min": 1, "max": 9 }],
            "contributes": contributes });
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("prometheon-plugin.json"), manifest.to_string())?;
        let source = json!({ "kind": "local_folder", "path": dir });
        let (status, shown) = self
            .call(Method::POST, "/api/plugins/preview", Some(source.clone()))
            .await?;
        assert_eq!(status, StatusCode::OK, "{shown}");
        let req = json!({ "source": source, "approved_review_hash": shown["review_hash"],
                          "expected_pin": shown["pin"],
                          "confirmed_notice_hash": shown["notice"]["notice_hash"] });
        let (status, body) = self
            .call(Method::POST, "/api/plugins/install", Some(req))
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Ok(())
    }

    async fn turn(&self, scope: Value, on: bool) -> TestResult {
        let uri = format!("/api/plugins/{ID}/enablement");
        let req = json!({ "scope": scope, "enabled": on });
        let (status, body) = self.call(Method::PUT, &uri, Some(req)).await?;
        assert!(status.is_success(), "{status} {body}");
        Ok(())
    }

    /// A project folder; its id and canonical path.
    async fn project(&self, name: &str) -> TestResult<(String, PathBuf)> {
        let ws = self.tmp.path().join(name);
        std::fs::create_dir_all(&ws)?;
        let ws = std::fs::canonicalize(ws)?;
        let body = json!({ "name": name, "description": "", "root_path": ws });
        let (status, body) = self.call(Method::POST, "/api/projects", Some(body)).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        Ok((body["id"].as_str().unwrap_or_default().to_owned(), ws))
    }

    /// The scopes answer; with `Ok` status, the one entry of `ID`.
    async fn scopes(&self, project: &str, agent: Option<&str>) -> TestResult<(StatusCode, Value)> {
        let agent = agent.map(|a| format!("&agent_id={a}")).unwrap_or_default();
        let uri = format!("/api/plugins/scopes?project_id={project}{agent}");
        let (status, body) = self.call(Method::GET, &uri, None).await?;
        if status != StatusCode::OK {
            return Ok((status, body));
        }
        let entry = (body["plugins"].as_array().into_iter().flatten())
            .find(|p| p["plugin_id"] == ID)
            .cloned()
            .ok_or_else(|| format!("no entry for {ID}: {body}"))?;
        Ok((status, entry))
    }
}

fn shipped(rel: &str) -> TestResult<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../definitions")
        .join(rel);
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

/// Every file under `root` with its length and modification time.
fn snapshot(root: &Path) -> TestResult<BTreeMap<PathBuf, (u64, SystemTime)>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                out.insert(entry.path(), (meta.len(), meta.modified()?));
            }
        }
    }
    Ok(out)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_reads_back_each_layer_and_the_effective_result() -> TestResult {
    let e = Env::boot().await?;
    e.install(&[]).await?;
    let (project, ws) = e.project("acme").await?;

    // Installed, approved, off everywhere: listed, off, no layer.
    let (status, entry) = e.scopes(&project, None).await?;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["effective"]["enabled"], json!(false));
    assert_eq!(entry["effective"]["settings"]["limit"], json!(5));
    for layer in [
        "app",
        "project",
        "project_all_agents",
        "agent",
        "agent_file",
    ] {
        assert!(entry.get(layer).is_none(), "{layer}: {entry}");
    }

    // On for the app, off for the project: off, decided by the project.
    e.turn(json!({ "kind": "app" }), true).await?;
    e.turn(json!({ "kind": "project", "workspace": ws }), false)
        .await?;
    let settings = WorkspacePaths::of(&ws).settings_file;
    let mut ps: Value = serde_json::from_str(&std::fs::read_to_string(&settings)?)?;
    ps["agent_overrides"] = json!([
        { "agent_id": "__all__", "changes": { "plugins": { ID: { "settings": { "limit": 7 } } } } }
    ]);
    std::fs::write(&settings, ps.to_string())?;

    let before = snapshot(&ws)?;
    let (status, entry) = e.scopes(&project, None).await?;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(
        (
            &entry["effective"]["enabled"],
            &entry["effective"]["deciding_layer"]
        ),
        (&json!(false), &json!("project")),
        "{entry}"
    );
    assert_eq!(entry["effective"]["settings"]["limit"], json!(7));
    assert_eq!(entry["app"], json!({ "enabled": true }));
    assert_eq!(entry["project"], json!({ "enabled": false }));
    assert_eq!(
        entry["project_all_agents"],
        json!({ "settings": { "limit": 7 } })
    );
    assert!(entry.get("agent").is_none(), "{entry}");
    // The GET changed nothing in the project.
    assert_eq!(snapshot(&ws)?, before);

    // A settings file that cannot be read: 409 project_unavailable.
    std::fs::write(&settings, "{ not json")?;
    let (status, body) = e.scopes(&project, None).await?;
    assert_eq!(
        (status, &body["plugin_refusal"]["code"]),
        (StatusCode::CONFLICT, &json!("project_unavailable")),
        "{body}"
    );

    // A project folder that is gone: 409 too, never the app layer alone (a run there fails).
    std::fs::remove_dir_all(&ws)?;
    let (status, body) = e.scopes(&project, None).await?;
    assert_eq!(
        (status, &body["plugin_refusal"]["code"]),
        (StatusCode::CONFLICT, &json!("project_unavailable")),
        "{body}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_layer_applies_on_top_as_in_a_run() -> TestResult {
    let e = Env::boot().await?;
    e.install(&[]).await?;
    let (project, ws) = e.project("acme").await?;

    // An agent whose profile turns the plugin on.
    let mut file = shipped("agents/agt_starter_writer.json")?;
    file["agent_id"] = json!("agt_scoped");
    file["name"] = json!("Scoped");
    file["plugins"] = json!({ ID: { "enabled": true } });
    let (status, body) = e
        .call(Method::POST, "/api/agents/import", Some(file))
        .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // The profile's layer is shown; like a run, a definition layer alone does not turn it on.
    let (status, entry) = e.scopes(&project, Some("agt_scoped")).await?;
    assert_eq!(status, StatusCode::OK, "{entry}");
    assert_eq!(entry["agent_file"], json!({ "enabled": true }));
    assert_eq!(entry["effective"]["enabled"], json!(false), "{entry}");
    // Without the agent, its layers are not read.
    let (_, entry) = e.scopes(&project, None).await?;
    assert!(entry.get("agent_file").is_none(), "{entry}");

    // The project turns it on for this agent: on, decided by the agent layer.
    let settings = WorkspacePaths::of(&ws).settings_file;
    let mut ps: Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap_or("{}".into()))?;
    ps["agent_overrides"] = json!([
        { "agent_id": "agt_scoped", "changes": { "plugins": { ID: { "enabled": true } } } }
    ]);
    std::fs::write(&settings, ps.to_string())?;
    let (_, entry) = e.scopes(&project, Some("agt_scoped")).await?;
    assert_eq!(
        (
            &entry["effective"]["enabled"],
            &entry["effective"]["deciding_layer"]
        ),
        (&json!(true), &json!("agent")),
        "{entry}"
    );
    assert_eq!(entry["agent"], json!({ "enabled": true }));
    assert!(entry.get("project_all_agents").is_none(), "{entry}");

    // An unknown agent or project: 404.
    let (status, _) = e.scopes(&project, Some("agt_missing")).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = e.scopes("prj_missing", None).await?;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["status"], json!(404));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contributed_flow_template_names_its_plugin_until_a_user_file_wins() -> TestResult {
    let e = Env::boot().await?;
    let mut agent = shipped("agents/agt_starter_writer.json")?;
    agent["agent_id"] = json!("agt_plug");
    agent["name"] = json!("Plugin agent");
    let mut flow = shipped("flows/flw_single_agent.json")?;
    flow["flow_id"] = json!("flw_plug");
    flow["agents"][0]["agent_id"] = json!("agt_plug");
    e.install(&[
        ("agents/agt_plug.json", agent),
        ("flows/flw_plug.json", flow.clone()),
    ])
    .await?;
    e.turn(json!({ "kind": "app" }), true).await?;

    let source_of = |list: &Value| {
        (list.as_array().into_iter().flatten())
            .find(|t| t["id"] == "flw_plug")
            .map(|t| t.get("source_plugin_id").cloned())
    };
    let (_, list) = e
        .call(Method::GET, "/api/flow-graph-templates", None)
        .await?;
    assert_eq!(source_of(&list), Some(Some(json!(ID))), "{list}");
    let doc_uri = "/api/flow-graph-templates/flw_plug/config-file";
    let (_, doc) = e.call(Method::GET, doc_uri, None).await?;
    assert_eq!(doc["source_plugin_id"], json!(ID), "{doc}");

    // The user's own file with the same id wins and names no plugin.
    flow["name"] = json!("Mine");
    let (status, body) = e
        .call(Method::POST, "/api/flow-graph-templates/import", Some(flow))
        .await?;
    assert!(status.is_success(), "{body}");
    let (_, list) = e
        .call(Method::GET, "/api/flow-graph-templates", None)
        .await?;
    assert_eq!(source_of(&list), Some(None), "{list}");
    let (_, doc) = e.call(Method::GET, doc_uri, None).await?;
    assert_eq!(
        (doc["config"]["name"].as_str(), doc.get("source_plugin_id")),
        (Some("Mine"), None),
        "{doc}"
    );
    Ok(())
}

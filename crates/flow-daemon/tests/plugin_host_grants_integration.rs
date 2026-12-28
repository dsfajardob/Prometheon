#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The user's answers to a plugin's host grants (Line C, C3): `GET` and `PUT
//! /api/plugins/{id}/grants` with a `PluginGrantScope`, every answer kept on the installed
//! plugin's record and nowhere else, a grant the manifest does not ask for refused, and the
//! answers ended by an uninstall, cut by an update and dropped with a project the app forgets.
//! Fake CLIs only: no plugin server is started.

mod support;

use std::path::{Path, PathBuf};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ID: &str = "grants-fixture";

struct App {
    d: RunningDaemon,
    data: TempDir,
    tmp: TempDir,
}

impl App {
    async fn boot() -> TestResult<Self> {
        let (data, tmp) = (TempDir::new()?, TempDir::new()?);
        let config = DaemonConfig {
            data_dir: data.path().to_path_buf(),
            port: 0,
            plugin_clone_dir: data.path().join("clones"),
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let d = support::start_daemon_without_clis(support::accepted(config)).await?;
        Ok(Self { d, data, tmp })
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

    /// Writes the fixture plugin's folder asking for `grants` at `version`: its source.
    fn write_plugin(&self, grants: &[&str], version: &str) -> TestResult<Value> {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/plugins/fixture-notes");
        let dest = self.tmp.path().join("plugin");
        std::fs::create_dir_all(&dest)?;
        let raw = std::fs::read_to_string(src.join("prometheon-plugin.json"))?;
        let mut manifest: Value = serde_json::from_str(&raw)?;
        manifest["plugin_id"] = json!(ID);
        manifest["version"] = json!(version);
        manifest["permissions"]["uses_grants"] = json!(grants);
        std::fs::write(dest.join("prometheon-plugin.json"), manifest.to_string())?;
        std::fs::copy(src.join("server.mjs"), dest.join("server.mjs"))?;
        Ok(json!({ "kind": "local_folder", "path": dest }))
    }

    /// Writes the fixture plugin asking for `grants` at `version`, and installs or updates it
    /// with every value its preview showed, the notice's hash included.
    async fn put_plugin(&self, grants: &[&str], version: &str) -> TestResult<Value> {
        let source = self.write_plugin(grants, version)?;
        let (_, list) = self.call(Method::GET, "/api/plugins", None).await?;
        let installed = (list["installed"].as_array().into_iter().flatten())
            .any(|e| e["manifest"]["plugin_id"] == ID);
        let (status, body) = if installed {
            let uri = format!("/api/plugins/{ID}/update");
            let (_, diff) = self
                .call(Method::POST, &uri, Some(json!({ "apply": false })))
                .await?;
            let apply = json!({ "apply": true, "approved_review_hash": diff["review_hash"],
                                "expected_pin": diff["to_pin"],
                                "confirmed_notice_hash": diff["notice"]["notice_hash"] });
            self.call(Method::POST, &uri, Some(apply)).await?
        } else {
            let (_, shown) = self
                .call(Method::POST, "/api/plugins/preview", Some(source.clone()))
                .await?;
            let req = json!({ "source": source, "approved_review_hash": shown["review_hash"],
                              "expected_pin": shown["pin"],
                              "confirmed_notice_hash": shown["notice"]["notice_hash"] });
            self.call(Method::POST, "/api/plugins/install", Some(req))
                .await?
        };
        assert!(status.is_success(), "{status} {body}");
        Ok(body)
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

    async fn grants(&self, project: Option<&str>) -> TestResult<Value> {
        let query = project.map_or_else(String::new, |p| format!("?project_id={p}"));
        let uri = format!("/api/plugins/{ID}/grants{query}");
        let (status, body) = self.call(Method::GET, &uri, None).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        Ok(body)
    }

    async fn answer(&self, scope: Value, grants: Value) -> TestResult<(StatusCode, Value)> {
        let uri = format!("/api/plugins/{ID}/grants");
        let req = json!({ "scope": scope, "grants": grants });
        self.call(Method::PUT, &uri, Some(req)).await
    }

    /// The plugin's record as `library-sources.json` keeps it.
    fn record(&self) -> TestResult<Value> {
        let raw = std::fs::read_to_string(self.data.path().join("library-sources.json"))?;
        let saved: Value = serde_json::from_str(&raw)?;
        let records = saved["installed_plugins"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        Ok(records
            .into_iter()
            .find(|r| r["plugin_id"] == ID)
            .unwrap_or(Value::Null))
    }
}

fn yes(grant: &str) -> Value {
    json!({ "grant": grant, "allowed": true })
}

fn no(grant: &str) -> Value {
    json!({ "grant": grant, "allowed": false })
}

fn app() -> Value {
    json!({ "kind": "app" })
}

fn project(id: &str) -> Value {
    json!({ "kind": "project", "project_id": id })
}

fn refusal(body: &Value) -> &str {
    body.pointer("/plugin_refusal/code")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// Writes `extra` into the project's `.prometheon/settings.json`, other keys kept.
fn edit_settings(ws: &Path, extra: (&str, Value)) -> TestResult {
    let path = ws.join(".prometheon").join("settings.json");
    let mut settings = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    settings[extra.0] = extra.1;
    std::fs::create_dir_all(ws.join(".prometheon"))?;
    std::fs::write(path, settings.to_string())?;
    Ok(())
}

#[tokio::test]
async fn grants_are_answered_per_scope_and_kept_on_the_install_record_only() -> TestResult {
    let a = App::boot().await?;
    let (one, one_ws) = a.project("one").await?;
    let (two, two_ws) = a.project("two").await?;
    a.put_plugin(&["runs.start", "records.read"], "1.0.0")
        .await?;

    // Installing gives none.
    let view = a.grants(None).await?;
    assert_eq!(view["requested"], json!(["runs.start", "records.read"]));
    assert_eq!(view["effective"], json!([]));
    assert!(view.get("project").is_none(), "{view}");

    let (status, body) = a.answer(app(), json!([yes("runs.start")])).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["effective"], json!(["runs.start"]));
    // The documented project body: a project's answer wins over the app's, either way.
    let answers = json!([no("runs.start"), yes("records.read")]);
    let (status, body) = a.answer(project(&one), answers.clone()).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["project"], answers);
    assert_eq!(body["effective"], json!(["records.read"]));
    let view = a.grants(Some(&one)).await?;
    assert_eq!(view["app"], json!([yes("runs.start")]));
    assert_eq!(view["effective"], json!(["records.read"]));
    assert_eq!(
        a.grants(Some(&two)).await?["effective"],
        json!(["runs.start"])
    );

    // A body naming a folder, a grant the manifest does not ask for, a grant answered twice
    // and a project the app does not list are refused, and nothing changes.
    let before = a.record()?;
    let folder = json!({ "kind": "project", "workspace": one_ws });
    let (status, body) = a.answer(folder, json!([yes("runs.start")])).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    // A key the scope does not know is refused, never dropped: a project body that also names
    // a folder, and an app body that names a project (which would answer for every project).
    for scope in [
        json!({ "kind": "project", "project_id": one, "workspace": one_ws }),
        json!({ "kind": "app", "project_id": one }),
    ] {
        let (status, body) = a.answer(scope, json!([yes("records.read")])).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["fields"][0]["field"], "body", "{body}");
    }
    let (status, body) = a.answer(app(), json!([yes("definitions.propose")])).await?;
    assert_eq!(
        (status, refusal(&body)),
        (StatusCode::UNPROCESSABLE_ENTITY, "grant_not_requested"),
        "{body}"
    );
    assert_eq!(body["plugin_refusal"]["grant"], "definitions.propose");
    let twice = json!([yes("runs.start"), no("runs.start")]);
    let (status, body) = a.answer(app(), twice).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = a.answer(project("prj_unknown"), json!([])).await?;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(a.record()?, before);

    // The answers sit on the install record, and the project's folder holds none.
    assert_eq!(before["grants"], json!([yes("runs.start")]));
    assert_eq!(before["project_grants"][&one], answers);
    let settings =
        std::fs::read_to_string(one_ws.join(".prometheon/settings.json")).unwrap_or_default();
    assert!(!settings.contains("runs.start"), "{settings}");

    // A workspace file cannot give a grant: the second project's settings.json says yes to
    // records.read, and records.read is not given there.
    let grants = json!({ ID: [yes("runs.start"), yes("records.read")] });
    edit_settings(&two_ws, ("plugin_grants", grants))?;
    let view = a.grants(Some(&two)).await?;
    assert_eq!(view["project"], json!([]));
    assert_eq!(view["effective"], json!(["runs.start"]));

    // The list words the grants of the manifest the user reviewed: one edited on disk since
    // asks for nothing more until it is approved again.
    a.write_plugin(
        &["runs.start", "records.read", "definitions.propose"],
        "1.0.0",
    )?;
    let (_, list) = a.call(Method::GET, "/api/plugins", None).await?;
    let entry = (list["installed"].as_array().into_iter().flatten())
        .find(|e| e["manifest"]["plugin_id"] == ID)
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(entry["state"], "needs_approval", "{entry}");
    assert_eq!(
        entry["grants"]["requested"],
        json!(["runs.start", "records.read"])
    );
    a.write_plugin(&["runs.start", "records.read"], "1.0.0")?;

    // An empty list clears a scope's answers.
    let (status, body) = a.answer(project(&one), json!([])).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["effective"], json!(["runs.start"]));
    assert!(a.record()?.get("project_grants").is_none());
    Ok(())
}

#[tokio::test]
async fn uninstall_update_and_forgetting_a_project_drop_answers() -> TestResult {
    let a = App::boot().await?;
    let (one, _) = a.project("one").await?;
    let (two, _) = a.project("two").await?;
    let all = ["runs.start", "records.read", "definitions.propose"];
    a.put_plugin(&all, "1.0.0").await?;
    let answers = [
        (
            app(),
            json!([yes("runs.start"), yes("definitions.propose")]),
        ),
        (
            project(&one),
            json!([yes("records.read"), no("definitions.propose")]),
        ),
        (project(&two), json!([no("runs.start")])),
    ];
    for (scope, grants) in answers {
        let (status, body) = a.answer(scope, grants).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    // An update keeps the answers to the grants it still asks for and drops the others.
    a.put_plugin(&["runs.start", "records.read"], "1.1.0")
        .await?;
    let record = a.record()?;
    assert_eq!(record["version"], "1.1.0");
    assert_eq!(record["grants"], json!([yes("runs.start")]));
    assert_eq!(record["project_grants"][&one], json!([yes("records.read")]));
    assert_eq!(record["project_grants"][&two], json!([no("runs.start")]));
    assert_eq!(
        a.grants(Some(&one)).await?["effective"],
        json!(["runs.start", "records.read"])
    );

    // Removing a project drops its answers (a removed project added again comes back as
    // itself), and so does forgetting one.
    let remove = format!("/api/projects/{two}");
    let (status, body) = a.call(Method::DELETE, &remove, None).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(a.record()?["project_grants"].get(&two).is_none());
    // Answers left on a removed project (a grant answered while it was being removed) do not
    // come back with it when its folder is added again, nor stay once it is forgotten.
    let path = a.data.path().join("library-sources.json");
    let leave_answers = || -> TestResult {
        let mut saved: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
        saved["installed_plugins"][0]["project_grants"][&two] = json!([yes("runs.start")]);
        std::fs::write(&path, saved.to_string())?;
        Ok(())
    };
    leave_answers()?;
    let (again, _) = a.project("two").await?;
    assert_eq!(again, two, "the folder comes back as itself");
    assert!(a.record()?["project_grants"].get(&two).is_none());
    let (status, body) = a.call(Method::DELETE, &remove, None).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    leave_answers()?;
    let uri = format!("/api/projects/{two}/forget");
    let (status, body) = a.call(Method::POST, &uri, None).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let record = a.record()?;
    assert!(record["project_grants"].get(&two).is_none(), "{record}");
    assert_eq!(record["project_grants"][&one], json!([yes("records.read")]));

    // An uninstall ends every answer: the same plugin installed again starts with none.
    let uri = format!("/api/plugins/{ID}");
    let (status, body) = a.call(Method::DELETE, &uri, None).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    a.put_plugin(&all, "1.1.0").await?;
    let view = a.grants(Some(&one)).await?;
    assert!(view.get("app").is_none(), "{view}");
    assert_eq!(view["project"], json!([]));
    assert_eq!(view["effective"], json!([]));
    let record = a.record()?;
    assert!(record.get("grants").is_none() && record.get("project_grants").is_none());
    Ok(())
}

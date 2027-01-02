//! ASSET-03: an asset worker is saved, read back from its file and keeps its kind for good, as a
//! global agent and as a project agent. No CLI is started: the one CLI is "installed" at a path
//! that does not exist, and nothing here runs an agent.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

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
use flow_contracts::{
    AgentConfigFile, AgentId, CliProviderDetector, HarnessDetection, HarnessId, LoginState,
    WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    agent_configs::{agent_config_path, agent_profile_from_config_file},
    start_daemon_with_detector,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct ClaudeOnly;

#[async_trait]
impl CliProviderDetector for ClaudeOnly {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: None,
            resolved_path: Some("/nonexistent/prometheon-test/ClaudeCode".into()),
            login: LoginState::Unknown,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn boot(data_dir: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(start_daemon_with_detector(config, Arc::new(ClaudeOnly)).await?)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn block(ways: &[&str], tries: u32) -> Value {
    json!({ "ways": ways, "output_path": "art/ui", "max_tries": tries, "candidate_count": 1 })
}

fn agent_body(name: &str, project: Option<&str>, asset_worker: Option<Value>) -> Value {
    let mut runtime = json!({
        "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
        "system_prompt": "s", "main_prompt": "{{brief}}",
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] }
    });
    if let Some(asset_worker) = asset_worker {
        runtime["asset_worker"] = asset_worker;
    }
    json!({
        "name": name, "role": "Artist", "project_id": project, "avatar_cas_hash": null,
        "runtime": runtime, "output_contract": { "kind": "asset", "accepted_mimes": [] },
        "budgets": { "timeout_secs": 60 }
    })
}

fn add_block(file: &mut Value) {
    file["asset_worker"] = block(&["template"], 3);
}

fn as_custom_program(file: &mut Value) {
    file["runtime_kind"] = json!("custom_program");
    file["source_path"] = json!("worker.py");
    file["harness_class"] = json!("CustomProgram");
    if let Some(object) = file.as_object_mut() {
        object.remove("asset_worker");
    }
}

/// Where an agent lives: globally (no project) or in a project whose root is `ws_root`.
struct Scope {
    project: Option<String>,
    ws_root: Option<PathBuf>,
}

impl Scope {
    fn history(&self, data_dir: &Path, id: &str) -> PathBuf {
        match &self.ws_root {
            Some(root) => {
                (WorkspacePaths::of(root).agent_history_dir(&AgentId::new(id))).unwrap_or_default()
            }
            None => data_dir.join("agents").join(".history").join(id),
        }
    }
}

async fn scopes(d: &RunningDaemon, tmp: &Path) -> TestResult<[Scope; 2]> {
    let ws = tmp.join("ws");
    std::fs::create_dir_all(&ws)?;
    let body = json!({ "name": "Art", "description": "", "root_path": ws });
    let (status, project) = send(d, Method::POST, "/api/projects", Some(body)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let global = Scope {
        project: None,
        ws_root: None,
    };
    let in_project = Scope {
        project: project["id"].as_str().map(str::to_owned),
        ws_root: project["root_path"].as_str().map(PathBuf::from),
    };
    Ok([global, in_project])
}

async fn create(
    d: &RunningDaemon,
    scope: &Scope,
    name: &str,
    aw: Option<Value>,
) -> TestResult<String> {
    let body = agent_body(name, scope.project.as_deref(), aw);
    let (status, agent) = send(d, Method::POST, "/api/agents", Some(body)).await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    Ok(agent["id"].as_str().unwrap_or_default().to_owned())
}

async fn get(d: &RunningDaemon, id: &str) -> TestResult<Value> {
    let (status, agent) = send(d, Method::GET, &format!("/api/agents/{id}"), None).await?;
    assert_eq!(status, StatusCode::OK, "{agent}");
    Ok(agent)
}

async fn put(d: &RunningDaemon, id: &str, body: Value) -> TestResult<(StatusCode, Value)> {
    send(d, Method::PUT, &format!("/api/agents/{id}"), Some(body)).await
}

/// Writes the agent's latest recorded version, changed by `change`, as the next version.
fn add_version(dir: &Path, change: fn(&mut Value)) -> TestResult<u32> {
    let (mut last, mut definition) = (0, Value::Null);
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let rev = path
            .file_stem()
            .and_then(|s| s.to_str()?.parse::<u32>().ok());
        if let Some(rev) = rev.filter(|rev| *rev > last) {
            last = rev;
            definition =
                serde_json::from_str::<Value>(&std::fs::read_to_string(&path)?)?["definition"]
                    .take();
        }
    }
    change(&mut definition);
    let next = last + 1;
    let file = json!({ "revision": next, "saved_at_utc_ms": 1, "definition": definition });
    std::fs::write(dir.join(format!("{next}.json")), file.to_string())?;
    Ok(next)
}

fn assert_refused((status, body): (StatusCode, Value), field: &str, code: &str) {
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let fields = body["fields"].as_array().cloned().unwrap_or_default();
    let named = |f: &Value| f["field"] == field && f["code"] == code;
    assert!(fields.iter().any(named), "{field} {code}: {body}");
}

#[tokio::test]
async fn an_asset_worker_is_saved_read_back_from_its_file_and_the_same_after_a_restart()
-> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let d = boot(&data_dir).await?;
    let mut kept = Vec::new();
    for (n, scope) in scopes(&d, tmp.path()).await?.iter().enumerate() {
        let name = format!("Icon maker {n}");
        let id = create(&d, scope, &name, Some(block(&["template"], 3))).await?;
        let read = get(&d, &id).await?;
        assert_eq!(read["runtime"]["asset_worker"], block(&["template"], 3));

        // An update without the block keeps it; one with other ways saves them.
        let (status, same) = put(&d, &id, agent_body(&name, None, None)).await?;
        assert_eq!(status, StatusCode::OK, "{same}");
        assert_eq!(same["runtime"], read["runtime"]);
        let other = block(&["template", "code"], 5);
        let (status, changed) = put(&d, &id, agent_body(&name, None, Some(other.clone()))).await?;
        assert_eq!(status, StatusCode::OK, "{changed}");
        assert_eq!(get(&d, &id).await?["runtime"]["asset_worker"], other);

        if scope.project.is_none() {
            let raw = std::fs::read_to_string(agent_config_path(&data_dir, &AgentId::new(&id)))?;
            let file: Value = serde_json::from_str(&raw)?;
            assert_eq!(file["asset_worker"], other);
            assert!(file.get("runtime_kind").is_none(), "{file}");
            let cfg: AgentConfigFile = serde_json::from_value(file)?;
            let registry = d.state().harness_registry.as_ref();
            let from_file = agent_profile_from_config_file(&cfg, registry, 0)?;
            assert_eq!(
                serde_json::to_value(&from_file.runtime)?,
                changed["runtime"]
            );
        }
        kept.push((id.clone(), get(&d, &id).await?));
    }
    d.shutdown().await;
    let d = boot(&data_dir).await?;
    for (id, before) in kept {
        assert_eq!(get(&d, &id).await?, before);
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn another_kind_by_update_import_or_restore_is_refused_and_nothing_changes() -> TestResult {
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let d = boot(&data_dir).await?;
    for (n, scope) in scopes(&d, tmp.path()).await?.iter().enumerate() {
        let (worker_name, plain_name) = (format!("Worker {n}"), format!("Plain {n}"));
        let worker = create(&d, scope, &worker_name, Some(block(&["template"], 3))).await?;
        let plain = create(&d, scope, &plain_name, None).await?;
        let (worker_before, plain_before) = (get(&d, &worker).await?, get(&d, &plain).await?);

        let mut custom = agent_body(&worker_name, None, None);
        custom["runtime"] = json!({ "runtime_kind": "custom_program", "source_path": "worker.py",
            "approved_hash": null, "recognized_framework": null, "enabled": false });
        let with_block = agent_body(&plain_name, None, Some(block(&["template"], 3)));
        let mut refusals = vec![
            put(&d, &plain, with_block).await?,
            put(&d, &worker, custom).await?,
        ];
        for (id, change) in [
            (&plain, add_block as fn(&mut Value)),
            (&worker, as_custom_program),
        ] {
            let rev = add_version(&scope.history(&data_dir, id), change)?;
            let uri = format!("/api/agents/{id}/versions/{rev}/restore");
            refusals.push(send(&d, Method::POST, &uri, None).await?);
            if scope.project.is_none() {
                let uri = format!("/api/agents/{id}/export");
                let (_, mut file) = send(&d, Method::GET, &uri, None).await?;
                change(&mut file);
                refusals.push(send(&d, Method::POST, "/api/agents/import", Some(file)).await?);
            }
        }
        assert_eq!(refusals.len(), if scope.project.is_none() { 6 } else { 4 });
        for refusal in refusals {
            assert_refused(refusal, "runtime.runtime_kind", "agent_kind_fixed");
        }
        assert_eq!(get(&d, &worker).await?, worker_before);
        assert_eq!(get(&d, &plain).await?, plain_before);
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn eleven_tries_and_a_picture_way_its_cli_lacks_are_refused_naming_the_field() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data")).await?;
    let cases = [
        (
            &["template"][..],
            11,
            "runtime.asset_worker.max_tries",
            "out_of_range",
        ),
        (
            &["picture"][..],
            3,
            "runtime.asset_worker.ways",
            "picture_not_supported",
        ),
    ];
    for (n, scope) in scopes(&d, tmp.path()).await?.iter().enumerate() {
        for (ways, tries, field, code) in cases {
            let body = agent_body(
                &format!("Bad {n}"),
                scope.project.as_deref(),
                Some(block(ways, tries)),
            );
            assert_refused(
                send(&d, Method::POST, "/api/agents", Some(body)).await?,
                field,
                code,
            );
        }
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_custom_program_file_with_the_block_is_refused_at_import() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data")).await?;
    let [global, _] = scopes(&d, tmp.path()).await?;
    let worker = create(&d, &global, "Worker", Some(block(&["template"], 3))).await?;
    let uri = format!("/api/agents/{worker}/export");
    let (_, mut file) = send(&d, Method::GET, &uri, None).await?;
    as_custom_program(&mut file);
    add_block(&mut file);
    file["agent_id"] = json!("agt_custom_with_block");
    let refused = send(&d, Method::POST, "/api/agents/import", Some(file)).await?;
    assert_refused(refused, "asset_worker", "unsupported_runtime_kind");
    let (status, _) = send(&d, Method::GET, "/api/agents/agt_custom_with_block", None).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    d.shutdown().await;
    Ok(())
}

//! ASSETPATH-04B: a linked folder's asset rules are checked, kept and read back after a restart,
//! and an override's output path is checked wherever one is written and resolved with its layer.
//! No CLI is started: the one CLI is "installed" at a path that does not exist.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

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
    CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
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
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(ClaudeOnly)).await?)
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

fn assert_refused((status, body): &(StatusCode, Value), field: &str, code: &str) {
    assert_eq!(*status, StatusCode::UNPROCESSABLE_ENTITY, "{field}: {body}");
    let mut named = body["fields"].as_array().into_iter().flatten();
    let found = named.any(|f| f["field"] == field && f["code"] == code);
    assert!(found, "{field} {code}: {body}");
}

async fn project(d: &RunningDaemon, ws: &Path) -> TestResult<(String, Value)> {
    let body = json!({ "name": "Art", "description": "", "root_path": ws });
    let (status, project) = send(d, Method::POST, "/api/projects", Some(body)).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let id = project["id"].as_str().unwrap_or_default().to_owned();
    Ok((id, project["linked_folders"][0].clone()))
}

/// The folder as an input, with `asset_rules` set when given and left out otherwise.
fn folder_input(folder: &Value, description: &str, rules: Option<Value>) -> Value {
    let mut input = json!({ "id": folder["id"], "path": folder["path"], "label": folder["label"],
        "is_primary_output": folder["is_primary_output"], "access": folder["access"], "description": description });
    if let Some(rules) = rules {
        input["asset_rules"] = rules;
    }
    input
}

/// Files and their sizes and times; the sidecars an open store changes on a read are left out.
fn snapshot(root: &Path) -> TestResult<BTreeMap<PathBuf, Option<(u64, SystemTime)>>> {
    let (mut out, mut stack) = (BTreeMap::new(), vec![root.to_path_buf()]);
    while let Some(path) = stack.pop() {
        let meta = std::fs::symlink_metadata(&path)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if [".writer.lock", ".writer.lock.owner"].contains(&name)
            || name.ends_with("-wal")
            || name.ends_with("-shm")
        {
            continue;
        }
        if meta.is_dir() {
            stack.extend(
                std::fs::read_dir(&path)?
                    .map(|e| e.map(|e| e.path()))
                    .collect::<Result<Vec<_>, _>>()?,
            );
        }
        out.insert(
            path.strip_prefix(root)?.to_path_buf(),
            (!meta.is_dir()).then(|| {
                (
                    meta.len(),
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                )
            }),
        );
    }
    Ok(out)
}

#[tokio::test]
async fn folder_asset_rules_are_checked_kept_and_read_back_after_a_restart() -> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let mut d = boot(data.path()).await?;
    let (pid, folder) = project(&d, tmp.path()).await?;
    let fid = folder["id"].as_str().unwrap_or_default().to_owned();
    let folder_uri = format!("/api/projects/{pid}/folders/{fid}");
    let project_uri = format!("/api/projects/{pid}");
    let rules = json!({ "asset_paths": ["art/**", "media/*.png"], "max_file_bytes": 2_097_152 });

    let saved = send(
        &d,
        Method::PUT,
        &folder_uri,
        Some(folder_input(&folder, "", Some(rules.clone()))),
    )
    .await?;
    assert_eq!(saved.0, StatusCode::OK, "{}", saved.1);
    assert_eq!(saved.1["asset_rules"], rules);

    // A save that leaves the rules out keeps them: through the project and through the folder.
    let patch = json!({ "linked_folders": [folder_input(&folder, "kept", None)] });
    let (status, body) = send(&d, Method::PATCH, &project_uri, Some(patch)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["linked_folders"][0]["asset_rules"], rules);
    let (status, body) = send(
        &d,
        Method::PUT,
        &folder_uri,
        Some(folder_input(&folder, "again", None)),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["asset_rules"], rules);

    let many: Vec<String> = (0..21).map(|i| format!("art{i}/**")).collect();
    for (bad, field, code) in [
        (
            json!({ "max_file_bytes": 10 }),
            "asset_rules.max_file_bytes",
            "out_of_range",
        ),
        (
            json!({ "asset_paths": many }),
            "asset_rules.asset_paths",
            "too_many",
        ),
        (
            json!({ "asset_paths": ["art/**", "../out/**"] }),
            "asset_rules.asset_paths[1]",
            "unsafe_pattern",
        ),
    ] {
        let by_folder = send(
            &d,
            Method::PUT,
            &folder_uri,
            Some(folder_input(&folder, "", Some(bad.clone()))),
        )
        .await?;
        assert_refused(&by_folder, field, code);
        let patch = json!({ "linked_folders": [folder_input(&folder, "", Some(bad))] });
        let by_project = send(&d, Method::PATCH, &project_uri, Some(patch)).await?;
        assert_refused(&by_project, &format!("linked_folders.0.{field}"), code);
    }

    d.shutdown().await;
    d = boot(data.path()).await?;
    let (status, folders) = send(
        &d,
        Method::GET,
        &format!("/api/projects/{pid}/folders"),
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{folders}");
    assert_eq!(folders[0]["asset_rules"], rules);
    let (_, body) = send(&d, Method::GET, &project_uri, None).await?;
    assert_eq!(body["linked_folders"][0]["asset_rules"], rules);

    // An empty list of asset paths is a state of its own (no check), not the defaults.
    let none = json!({ "asset_paths": [] });
    let patch = json!({ "linked_folders": [folder_input(&folder, "", Some(none.clone()))] });
    let (status, body) = send(&d, Method::PATCH, &project_uri, Some(patch)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, folders) = send(
        &d,
        Method::GET,
        &format!("/api/projects/{pid}/folders"),
        None,
    )
    .await?;
    assert_eq!(folders[0]["asset_rules"], none);
    d.shutdown().await;
    Ok(())
}

fn asset_worker(name: &str) -> Value {
    json!({
        "name": name, "role": "Artist", "project_id": null, "avatar_cas_hash": null,
        "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
            "system_prompt": "s", "main_prompt": "{{brief}}",
            "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] },
            "asset_worker": { "ways": ["template"], "output_path": "art/ui", "max_tries": 1, "candidate_count": 1 } },
        "output_contract": { "kind": "asset", "accepted_mimes": [] }, "budgets": { "timeout_secs": 60 }
    })
}

/// A flow of one step whose node `a1` is `agent_id`, with `overrides` on that node.
fn flow(agent_id: &str, overrides: Option<Value>) -> TestResult<Value> {
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_art", "name": "Art", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [{"id": "make", "order_index": 1, "title": "make", "description": "", "output_kind": "Any"}],
        "inputs": [], "loops": [],
        "agents": [{"node_id": "a1", "label": "a1", "agent_id": agent_id, "turn_id": "make", "position": {"x": 0, "y": 0}, "overrides": overrides}],
        "connections": [{"id": "e1", "from_node": "start", "from_port": "out", "to_node": "a1", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
    }))?;
    Ok(serde_json::to_value(
        TurnRoundFlowEngine.compile_config_to_graph(&config)?,
    )?)
}

#[tokio::test]
async fn an_output_path_with_an_unknown_name_is_refused_and_the_resolved_path_names_its_layer()
-> TestResult {
    let (data, tmp) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let (pid, _) = project(&d, tmp.path()).await?;
    let (status, agent) = send(
        &d,
        Method::POST,
        "/api/agents",
        Some(asset_worker("Painter")),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{agent}");
    let aid = agent["id"].as_str().unwrap_or_default().to_owned();
    let unknown = json!({ "asset_output_path": "art/{nope}" });

    let graph = flow(&aid, Some(unknown.clone()))?;
    let node = graph["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .position(|n| n["id"] == "a1")
        .unwrap_or_default();
    let by_flow = send(&d, Method::PUT, "/api/flows/flw_art", Some(graph)).await?;
    assert_refused(
        &by_flow,
        &format!("nodes[{node}].overrides.asset_output_path"),
        "unknown_output_path_name",
    );
    let (status, body) = send(
        &d,
        Method::PUT,
        "/api/flows/flw_art",
        Some(flow(
            &aid,
            Some(json!({ "asset_output_path": "art/node" })),
        )?),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");

    let overrides_uri = format!("/api/projects/{pid}/agent-overrides");
    let put_override =
        |patch: Value| json!({ "updates": [{ "agent_id": aid, "override_patch": patch }] });
    let by_project = send(
        &d,
        Method::PUT,
        &overrides_uri,
        Some(put_override(unknown.clone())),
    )
    .await?;
    assert_refused(
        &by_project,
        "updates[0].override_patch.asset_output_path",
        "unknown_output_path_name",
    );
    let start = json!({ "project_id": pid, "flow_id": "flw_art", "title": "T", "brief": "Go", "yolo_enabled": false, "turns": [],
        "node_overrides": [{ "node_id": "a1", "changes": unknown }] });
    let by_start = send(&d, Method::POST, "/api/sessions", Some(start)).await?;
    assert_refused(
        &by_start,
        "node_overrides.0.changes.asset_output_path",
        "unknown_output_path_name",
    );

    let resolved = format!("/api/projects/{pid}/agents/{aid}/resolved");
    let at_node = format!("{resolved}?flow_id=flw_art&node_id=a1");
    let check = |(status, body): (StatusCode, Value), path: &str, layer: &str| {
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["asset_output_path"], path, "{body}");
        assert_eq!(
            body["provenance"]["asset_output_path"]["layer"], layer,
            "{body}"
        );
    };
    check(
        send(&d, Method::GET, &resolved, None).await?,
        "art/ui",
        "agent",
    );
    check(
        send(&d, Method::GET, &at_node, None).await?,
        "art/node",
        "flow_node",
    );
    let (status, body) = send(
        &d,
        Method::PUT,
        &overrides_uri,
        Some(put_override(
            json!({ "asset_output_path": "art/{card}/{round}" }),
        )),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");

    // No GET writes: the project, its folders, its overrides and the resolved settings are read.
    let before = (snapshot(tmp.path())?, snapshot(data.path())?);
    for uri in [
        format!("/api/projects/{pid}"),
        format!("/api/projects/{pid}/folders"),
        overrides_uri.clone(),
        resolved.clone(),
        at_node.clone(),
    ] {
        let (status, body) = send(&d, Method::GET, &uri, None).await?;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    }
    check(
        send(&d, Method::GET, &at_node, None).await?,
        "art/{card}/{round}",
        "project",
    );
    assert_eq!(before, (snapshot(tmp.path())?, snapshot(data.path())?));
    d.shutdown().await;
    Ok(())
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The shipped Code node example "Pokémon team" (`tpl_pokemon_team`) compiles in Rust to its
//! golden file, keeps its programs and passes the daemon's checks with no error or warning. Its
//! programs reach the network, so they are not run here.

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
    CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const POKEMON: &str = "tpl_pokemon_team";

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

fn read(path: &str) -> TestResult<Value> {
    Ok(serde_json::from_str(&std::fs::read_to_string(repo(path))?)?)
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// A compiled flow as `packages/domain/src/testing/compiledFlowGolden.ts` reduces it.
fn golden(graph: &Value) -> Value {
    let mut nodes: Vec<Value> = list(&graph["nodes"])
        .map(|n| {
            let (tag, body) = (n["kind"].as_object().and_then(|k| k.iter().next()))
                .map_or(("", &Value::Null), |(t, b)| (t.as_str(), b));
            let agent = matches!(tag, "Agent" | "Harness");
            let agent_id = (body["agent_id"].as_str().map(str::trim))
                .filter(|id| agent && !id.is_empty());
            let meta = &n["ui_meta"];
            let mut members: Vec<&str> = list(&meta["loop_member_ids"])
                .filter_map(Value::as_str)
                .collect();
            members.sort_unstable();
            let kind = if agent { "Agent" } else { tag };
            let output = if tag == "Agent" {
                body["required_output"].clone()
            } else {
                Value::Null
            };
            json!({"id": n["id"], "kind": kind, "agent_id": agent_id, "required_output": output,
                "step_id": meta["turn_id"], "parent_loop_id": meta["parent_loop_id"], "loop_member_ids": members})
        })
        .collect();
    nodes.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let keys = [
        "source_node",
        "source_port",
        "target_node",
        "target_port",
        "kind",
        "interaction",
    ];
    let mut edges: Vec<Vec<String>> = list(&graph["edges"])
        .map(|e| {
            (keys.iter())
                .map(|k| match (*k, e[*k].as_str()) {
                    (_, Some(v)) => v.to_owned(),
                    ("interaction", None) => "OutputHandoff".to_owned(),
                    (_, None) => String::new(),
                })
                .collect()
        })
        .collect();
    edges.sort();
    let edges: Vec<Value> = (edges.into_iter())
        .map(|row| {
            let names = keys.iter().map(|k| (*k).to_owned());
            Value::Object(names.zip(row.into_iter().map(Value::from)).collect())
        })
        .collect();
    let steps: Vec<&Value> = list(&graph["ui_meta"]["turns"]).map(|t| &t["id"]).collect();
    json!({"flow_id": graph["id"], "step_ids": steps, "nodes": nodes, "edges": edges})
}

fn compiled(id: &str) -> TestResult<Value> {
    let config: FlowConfigFile =
        serde_json::from_value(read(&format!("definitions/flows/{id}.json"))?)?;
    Ok(serde_json::to_value(
        TurnRoundFlowEngine.compile_config_to_graph(&config)?,
    )?)
}

/// The `program` of the Code node `id` in the compiled `graph`.
fn program_of<'a>(graph: &'a Value, id: &str) -> &'a Value {
    (list(&graph["nodes"]).find(|n| n["id"] == id))
        .map_or(&Value::Null, |n| &n["kind"]["Code"]["program"])
}

#[tokio::test]
async fn the_code_example_compiles_to_its_golden_file_and_passes_the_checks() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let d = daemon(tmp.path(), PathBuf::new()).await?;
    for id in [POKEMON] {
        let graph = compiled(id)?;
        let want = read(&format!("tests/fixtures/compiled-flows/{id}.json"))?;
        assert_eq!(
            golden(&graph),
            want,
            "{id}: run node scripts/export-compiled-flows.mjs"
        );
        let uri = format!("/api/flows/{id}/validate");
        let (status, checked) = send(&d, Method::POST, &uri, json!({"graph": graph})).await?;
        assert_eq!(status, StatusCode::OK, "{id}: {checked}");
        assert_eq!(checked["errors"], json!([]), "{id}: {checked}");
        assert_eq!(checked["warnings"], json!([]), "{id}: {checked}");
    }
    // The Pokémon programs are the nodes' own text, in Python.
    let pokemon = compiled(POKEMON)?;
    for node in ["code-fetch-one", "code-write-team"] {
        let program = program_of(&pokemon, node);
        assert_eq!(
            (&program["runner"], &program["file"]),
            (&json!("Python"), &Value::Null),
            "{node}"
        );
    }
    d.shutdown().await;
    Ok(())
}

struct FakeTeam(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeTeam {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let found = |id: &str| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        };
        vec![found("ClaudeCode"), found("Codex")]
    }
}

async fn daemon(root: &Path, cli: PathBuf) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeTeam(cli));
    Ok(start_daemon_with_detector(support::accepted(config), detector).await?)
}

async fn send(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

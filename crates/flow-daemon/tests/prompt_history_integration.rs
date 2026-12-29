#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Prompt history (PVER-01, FTR-PROMPTVER-FIX): versions labelled with their origin, the version
//! list reduced to one prompt's changes, restore recorded as such, origins a generic save may not
//! forge, and the Prompt Lab's adopt route recording the experiment over the original of a
//! never-saved agent, with an Undo that needs the revision adopt answered.

mod support;

use std::{num::NonZeroU32, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AgentOverride, AgentRuntimeConfig, CliProviderDetector, CreateAgentProfileRequest,
    FlowGraph, FlowId, FlowNode, HarnessDetection, HarnessId, InvocationBudgets, LoginState,
    NodeId, NodeKind, NodePosition, OutputContract, ToolPermissions, default_ports_for_kind,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const FLOW_URL: &str = "/api/flows/flw_prompts";

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct StaticDetector;

#[async_trait]
impl CliProviderDetector for StaticDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("1.0.0-test".to_owned()),
            resolved_path: Some("/usr/bin/claude".into()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let (status, body, _) = send_if(d, method, uri, body, None).await?;
    Ok((status, body))
}

/// [`send`] with `If-Match: "<if_match>"` when given; also answers the `ETag`.
async fn send_if(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
    if_match: Option<u64>,
) -> TestResult<(StatusCode, Value, String)> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(rev) = if_match {
        req = req.header(header::IF_MATCH, format!("\"{rev}\""));
    }
    let req = req.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let etag = (resp.headers().get(header::ETAG))
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        etag,
    ))
}

fn agent(system_prompt: &str, model: &str) -> TestResult<Value> {
    Ok(serde_json::to_value(CreateAgentProfileRequest {
        project_id: None,
        name: "Prompted".to_owned(),
        role: "Builder".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("ClaudeCode"),
            model: model.to_owned(),
            effort: None,
            system_prompt: system_prompt.to_owned(),
            main_prompt: "Do it.".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: vec![],
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN,
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    })?)
}

fn flow(task: &str, name: &str) -> TestResult<Value> {
    let node = |id: &str, kind: NodeKind| {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition { x: 0.0, y: 0.0 },
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    };
    let overrides = AgentOverride {
        main_prompt: Some(task.to_owned()),
        ..AgentOverride::default()
    };
    Ok(serde_json::to_value(FlowGraph {
        id: FlowId::new("flw_prompts"),
        name: name.to_owned(),
        description: String::new(),
        nodes: vec![
            node("node_start", NodeKind::Start {}),
            node(
                "node_worker",
                NodeKind::Agent {
                    agent_id: Some(AgentId::new("agt_cli_claude")),
                    overrides: Some(overrides),
                    output_globs: Vec::new(),
                    required_output: None,
                },
            ),
            node("node_end", NodeKind::End {}),
        ],
        edges: Vec::new(),
        ui_meta: None,
    })?)
}

/// `(revision, origin kind, prompt before, prompt after)` of each listed version.
fn rows(list: &Value) -> Vec<(u64, Value, Value, Value)> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            let c = &v["prompt_change"];
            (
                v["revision"].as_u64().unwrap_or(0),
                v["origin"]["kind"].clone(),
                c["before"].clone(),
                c["after"].clone(),
            )
        })
        .collect()
}

#[tokio::test]
async fn origins_prompt_histories_and_restore() -> TestResult {
    let data_dir = TempDir::new()?;
    let d = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.path().to_path_buf(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(StaticDetector),
    )
    .await?;

    let with = |mut body: Value, origin: Value| {
        body["origin"] = origin;
        body
    };
    let lab = json!({"kind": "lab_experiment", "experiment_id": "exp_1"});
    let proposal = json!({"kind": "accepted_proposal", "proposal_id": "prop_1"});
    let restore = json!({"kind": "restore"});
    let original = json!({"kind": "original"});

    // Agent: v1 creates, v2 (an experiment) changes only the model, v3 the system prompt.
    let (st, created) = send(
        &d,
        Method::POST,
        "/api/agents",
        Some(agent("s1", "claude-sonnet-4-6")?),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().unwrap_or_default().to_owned();
    let url = format!("/api/agents/{id}");
    // v1 as a version saved before origins existed.
    let v1 = data_dir
        .path()
        .join("agents/.history")
        .join(&id)
        .join("1.json");
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&v1)?)?;
    file.as_object_mut().map(|o| o.remove("origin"));
    std::fs::write(&v1, file.to_string())?;
    // A generic save may name only a manual edit: every other origin is refused naming `origin`.
    let forged = |body: &dyn Fn() -> TestResult<Value>| -> TestResult<Vec<Value>> {
        [
            lab.clone(),
            proposal.clone(),
            restore.clone(),
            original.clone(),
        ]
        .into_iter()
        .map(|o| body().map(|b| with(b, o)))
        .collect()
    };
    let mut writes = Vec::new();
    for body in forged(&|| agent("s9", "claude-opus-4-6"))? {
        writes.push((url.clone(), body, StatusCode::UNPROCESSABLE_ENTITY));
    }
    writes.extend([
        (
            url.clone(),
            with(
                agent("s1", "claude-opus-4-6")?,
                json!({"kind": "manual_edit"}),
            ),
            StatusCode::OK,
        ),
        (url.clone(), agent("s2", "claude-opus-4-6")?, StatusCode::OK),
        // Flow: v1, v2 renames the flow, v3 changes the node's task.
        (FLOW_URL.to_owned(), flow("t1", "F")?, StatusCode::OK),
        (FLOW_URL.to_owned(), flow("t1", "F2")?, StatusCode::OK),
    ]);
    for body in forged(&|| flow("t9", "F2"))? {
        writes.push((FLOW_URL.to_owned(), body, StatusCode::UNPROCESSABLE_ENTITY));
    }
    writes.push((FLOW_URL.to_owned(), flow("t2", "F2")?, StatusCode::OK));
    for (uri, body, status) in writes {
        let (st, answer) = send(&d, Method::PUT, &uri, Some(body)).await?;
        assert_eq!(st, status, "{uri}: {answer}");
        if st == StatusCode::UNPROCESSABLE_ENTITY {
            assert_eq!(answer["fields"][0]["field"], "origin", "{answer}");
        }
    }
    let (_, all) = send(&d, Method::GET, &format!("{url}/versions"), None).await?;
    let manual = json!("manual_edit");
    assert_eq!(
        rows(&all).iter().map(|r| r.1.clone()).collect::<Vec<_>>(),
        [manual.clone(), manual.clone(), Value::Null]
    );
    let old_keys: Vec<_> = all[2]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    assert_eq!(
        old_keys,
        ["revision", "saved_at_utc_ms", "summary"],
        "an old version reads unchanged"
    );

    let (st, restored) = send(&d, Method::POST, &format!("{url}/versions/1/restore"), None).await?;
    assert_eq!(
        (st, restored["version"]["origin"]["kind"].clone()),
        (StatusCode::OK, json!("restore"))
    );

    let s = |t: &str| json!(t);
    let cases = [
        (
            format!("{url}/versions?prompt_target=agent_system_prompt"),
            StatusCode::OK,
            vec![
                (4, json!("restore"), s("s2"), s("s1")),
                (3, manual.clone(), s("s1"), s("s2")),
                (1, Value::Null, Value::Null, s("s1")),
            ],
        ),
        (
            format!("{url}/versions?prompt_target=agent_main_prompt"),
            StatusCode::OK,
            vec![(1, Value::Null, Value::Null, s("Do it."))],
        ),
        (
            format!("{FLOW_URL}/versions?prompt_target=flow_node_task&node_id=node_worker"),
            StatusCode::OK,
            vec![
                (3, manual.clone(), s("t1"), s("t2")),
                (1, manual.clone(), Value::Null, s("t1")),
            ],
        ),
        (
            format!("{FLOW_URL}/versions?prompt_target=flow_node_task"),
            StatusCode::BAD_REQUEST,
            vec![],
        ),
        (
            format!("{url}/versions?prompt_target=flow_node_task&node_id=n"),
            StatusCode::BAD_REQUEST,
            vec![],
        ),
    ];
    for (uri, status, want) in cases {
        let (st, list) = send(&d, Method::GET, &uri, None).await?;
        assert_eq!((st, rows(&list)), (status, want), "{uri}: {list}");
    }
    d.shutdown().await;
    Ok(())
}

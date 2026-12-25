//! STUDIO-02: a start turns off the asset workers that cannot work on this computer (their CLI
//! cannot make pictures, their Library tool is off or its program is missing), refuses values
//! given that route a step only to nodes that are off, runs the rest, and refuses given values
//! that hold a key or pass the bounds. No CLI is started: the one CLI is "installed" at a path
//! that does not exist, and a Library tool's program is only looked up.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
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

/// Antigravity (makes pictures; installed while `.0` holds) and ClaudeCode (does not), at
/// paths that do not exist.
struct Nowhere(Arc<AtomicBool>);

#[async_trait]
impl CliProviderDetector for Nowhere {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let agy = self.0.load(Ordering::SeqCst);
        (["Antigravity", "ClaudeCode"].into_iter())
            .map(|id| HarnessDetection {
                harness_id: HarnessId::new(id),
                installed: agy || id != "Antigravity",
                version: None,
                resolved_path: Some(format!("/nonexistent/prometheon-test/{id}").into()),
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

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
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

type Booted = (RunningDaemon, String, [String; 3], Arc<AtomicBool>);

/// A daemon with a project in `ws` and the agents `plain`, `pic` (makes pictures on a CLI that
/// can) and `tool` (uses the Library tool `mcp-art`), by name; Antigravity is installed until
/// the flag is cleared and the CLIs are detected again.
async fn boot(data: &Path, ws: &Path) -> TestResult<Booted> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let agy = Arc::new(AtomicBool::new(true));
    let detector = Arc::new(Nowhere(Arc::clone(&agy)));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let body = json!({ "name": "Art", "description": "", "root_path": ws });
    let (status, project) = send(&d, Method::POST, "/api/projects", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    set_tool(&d, "/nonexistent/prometheon-test/art-mcp", true).await?;
    let mut ids = Vec::new();
    for (name, (cli, model), ways, tools) in [
        (
            "Plain",
            ("ClaudeCode", "claude-sonnet-4-6"),
            None,
            json!([]),
        ),
        (
            "Pic",
            ("Antigravity", "gemini-3-flash"),
            Some("picture"),
            json!([]),
        ),
        (
            "Tool",
            ("ClaudeCode", "claude-sonnet-4-6"),
            Some("tool"),
            json!(["mcp-art"]),
        ),
    ] {
        let mut runtime = json!({ "runtime_kind": "cli_harness", "provider": cli, "model": model,
            "system_prompt": "s", "main_prompt": "{{brief}}",
            "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": tools } });
        let mut output = json!({ "kind": "any" });
        if let Some(way) = ways {
            runtime["asset_worker"] = json!({ "ways": [way], "output_path": "art/out", "max_tries": 1, "candidate_count": 1 });
            output = json!({ "kind": "asset", "accepted_mimes": [] });
        }
        let agent = json!({ "name": name, "role": "Artist", "project_id": null, "avatar_cas_hash": null, "runtime": runtime,
            "output_contract": output, "budgets": { "timeout_secs": 60 } });
        let (status, agent) = send(&d, Method::POST, "/api/agents", agent).await?;
        assert_eq!(status, StatusCode::CREATED, "{agent}");
        ids.push(agent["id"].as_str().unwrap_or_default().to_owned());
    }
    let pid = project["id"].as_str().unwrap_or_default().to_owned();
    let [plain, pic, tool] = <[String; 3]>::try_from(ids).map_err(|_| "three agents")?;
    Ok((d, pid, [plain, pic, tool], agy))
}

/// Saves `flw_way`: step Make routes `given.way` to `tpl` (plain) or `pic` (picture, run on a
/// CLI that cannot make pictures when `plain_cli`), both defaults; step Review (`rev`, plain,
/// and `tool`) takes either.
async fn save_flow(
    d: &RunningDaemon,
    [plain, pic, tool]: &[String; 3],
    plain_cli: bool,
) -> TestResult {
    let way = |w: &str| json!({ "id": w, "label": w, "when": format!("given.way == '{w}' or given.way == 'all'"), "is_default": true });
    let agent = |node: &str, id: &str, step: &str| json!({ "node_id": node, "label": node, "agent_id": id, "turn_id": step, "position": { "x": 0, "y": 0 } });
    let link = |id: &str, (from, port): (&str, &str), (to, to_port): (&str, &str)| {
        json!({ "id": id,
        "from_node": from, "from_port": port, "to_node": to, "to_port": to_port, "kind": "Forward", "interaction": "OutputHandoff" })
    };
    let mut pic_node = agent("pic", pic, "make");
    if plain_cli {
        pic_node["overrides"] = json!({ "provider": "ClaudeCode", "model": "claude-sonnet-4-6" });
    }
    let step = |id: &str, i: u32| json!({ "id": id, "order_index": i, "title": id, "description": "", "output_kind": "Any" });
    let config: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_way", "name": "Way", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0, "y": 0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 9, "y": 0 } },
        "turns": [step("make", 1), step("review", 2)], "inputs": [], "loops": [],
        "agents": [agent("tpl", plain, "make"), pic_node, agent("rev", plain, "review"), agent("tool", tool, "review")],
        "routers": [{ "node_id": "rt", "label": "Way", "turn_id": "make", "routes": [way("tpl"), way("pic")], "position": { "x": 0, "y": 0 } }],
        "connections": [link("e1", ("start", "out"), ("rt", "in")), link("e2", ("rt", "tpl"), ("tpl", "feedback")),
            link("e3", ("rt", "pic"), ("pic", "feedback")), link("e4", ("tpl", "text"), ("rev", "prompt")),
            link("e5", ("pic", "text"), ("rev", "prompt")), link("e6", ("tpl", "text"), ("tool", "prompt")),
            link("e7", ("pic", "text"), ("tool", "prompt"))],
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
    let (status, body) = send(d, Method::PUT, "/api/flows/flw_way", graph).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(())
}

/// The local MCP server `mcp-art`, running `command`.
async fn set_tool(d: &RunningDaemon, command: &str, enabled: bool) -> TestResult {
    let mcp = json!([{ "id": "mcp-art", "name": "Art", "command": command, "args": [], "env_names": [], "enabled": enabled }]);
    let (status, body) = send(d, Method::PUT, "/api/library/local-mcp", mcp).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(())
}

fn start(pid: &str, given: Value) -> Value {
    json!({ "project_id": pid, "flow_id": "flw_way", "title": "T", "brief": "Go", "yolo_enabled": false,
        "turns": [], "given_values": given })
}

fn ids(list: &Value, key: &str) -> Vec<String> {
    let all = list.as_array().into_iter().flatten();
    all.filter_map(|v| v.get(key).unwrap_or(v).as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_start_turns_off_what_cannot_work_here_refuses_a_way_to_it_alone_and_runs_the_rest()
-> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, pid, agents, _) = boot(data.path(), ws.path()).await?;
    save_flow(&d, &agents, true).await?;
    let present = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness");
    let present = std::fs::canonicalize(present)?
        .to_string_lossy()
        .into_owned();

    // (the Library tool's program, whether it is on, the nodes the start turns off)
    let tools: [(&str, bool, &[&str]); 3] = [
        (
            "/nonexistent/prometheon-test/art-mcp",
            true,
            &["pic", "tool"],
        ),
        (&present, false, &["pic", "tool"]),
        (&present, true, &["pic"]),
    ];
    for (command, enabled, off) in tools {
        set_tool(&d, command, enabled).await?;
        let (status, pre) = send(
            &d,
            Method::POST,
            "/api/sessions/preflight",
            start(&pid, json!({ "way": "all" })),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{pre}");
        let auto = &pre["report"]["auto_disabled_nodes"];
        assert_eq!(ids(auto, "node_id"), *off, "{command} {enabled}: {pre}");
        assert_eq!(pre["report"]["can_launch"], true, "{pre}");
    }
    let reasons = |pre: &Value| ids(&pre["report"]["auto_disabled_nodes"][0]["reasons"], "");
    let (_, pre) = send(
        &d,
        Method::POST,
        "/api/sessions/preflight",
        start(&pid, json!({})),
    )
    .await?;
    assert_eq!(reasons(&pre), ["no_picture_maker"], "{pre}");

    // One way to the picture maker alone is refused; `all` launches without it.
    let (status, body) = send(
        &d,
        Method::POST,
        "/api/sessions",
        start(&pid, json!({ "way": "pic" })),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        ids(&body["fields"], "code").contains(&"routed_only_disabled".to_owned()),
        "{body}"
    );
    let (status, session) = send(
        &d,
        Method::POST,
        "/api/sessions",
        start(&pid, json!({ "way": "all" })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let snap = &session["launch_snapshot"];
    assert_eq!(ids(&snap["disabled_node_ids"], ""), ["pic"], "{snap}");
    assert_eq!(snap["given_values"], json!({ "way": "all" }));
    assert!(
        snap.get("chosen_disabled_node_ids")
            .is_none_or(Value::is_null),
        "{snap}"
    );
    Ok(())
}

#[tokio::test]
async fn given_values_that_hold_a_key_or_pass_the_bounds_are_refused() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, pid, agents, _) = boot(data.path(), ws.path()).await?;
    save_flow(&d, &agents, true).await?;
    let many: serde_json::Map<String, Value> =
        (0..33).map(|i| (format!("k{i}"), json!("v"))).collect();
    let rows = [
        (
            json!({ "way": "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789" }),
            "given_values.way",
            "forbidden_secret",
        ),
        (Value::Object(many), "given_values", "too_many_given_values"),
        (
            json!({ "way": "é".repeat(2_001) }),
            "given_values.way",
            "given_value_too_long",
        ),
    ];
    for (given, field, code) in rows {
        for uri in ["/api/sessions/preflight", "/api/sessions"] {
            let (status, body) = send(&d, Method::POST, uri, start(&pid, given.clone())).await?;
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{uri} {field}: {body}"
            );
            let mut named = body["fields"].as_array().into_iter().flatten();
            assert!(
                named.any(|f| f["field"] == field && f["code"] == code),
                "{uri} {code}: {body}"
            );
        }
    }
    let (status, sessions) = send(
        &d,
        Method::GET,
        &format!("/api/sessions?project_id={pid}"),
        Value::Null,
    )
    .await?;
    assert_eq!((status, sessions), (StatusCode::OK, json!([])));
    Ok(())
}

#[tokio::test]
async fn a_picture_worker_whose_cli_is_not_installed_here_is_turned_off_at_the_start() -> TestResult
{
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, pid, agents, agy) = boot(data.path(), ws.path()).await?;
    save_flow(&d, &agents, false).await?;
    agy.store(false, Ordering::SeqCst);
    let (status, body) = send(&d, Method::POST, "/api/harnesses/refresh", Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (_, pre) = send(
        &d,
        Method::POST,
        "/api/sessions/preflight",
        start(&pid, json!({ "way": "all" })),
    )
    .await?;
    let pic = &pre["report"]["auto_disabled_nodes"][0];
    assert_eq!(
        (&pic["node_id"], ids(&pic["reasons"], "")),
        (&json!("pic"), vec!["no_picture_maker".to_owned()]),
        "{pre}"
    );
    assert!(
        pic["summary"]
            .as_str()
            .is_some_and(|s| s.contains("Antigravity")),
        "{pic}"
    );
    // (the way given, the answer)
    for (way, want) in [
        ("pic", StatusCode::UNPROCESSABLE_ENTITY),
        ("all", StatusCode::CREATED),
    ] {
        let (status, body) = send(
            &d,
            Method::POST,
            "/api/sessions",
            start(&pid, json!({ "way": way })),
        )
        .await?;
        assert_eq!(status, want, "{way}: {body}");
        let off = ids(&body["launch_snapshot"]["disabled_node_ids"], "");
        assert!(
            status != StatusCode::CREATED || off.contains(&"pic".to_owned()),
            "{body}"
        );
        let codes = ids(&body["fields"], "code");
        assert!(
            status == StatusCode::CREATED || codes.contains(&"routed_only_disabled".to_owned()),
            "{body}"
        );
    }
    Ok(())
}

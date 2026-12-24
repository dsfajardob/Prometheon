#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{path::Path, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentToolName, NodeId, OutputContract, RunId, RunTicket, SessionId, ToolCallRecord,
    ToolGrantSet, TurnId, WorkspacePaths,
};
use flow_daemon::{DaemonConfig, RunningDaemon, ToolContext};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fixture {
    _data: TempDir,
    ws: TempDir,
    daemon: RunningDaemon,
}

async fn fixture() -> TestResult<Fixture> {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    Ok(Fixture {
        _data: data,
        ws,
        daemon,
    })
}

fn issue(f: &Fixture, tools: Vec<AgentToolName>, writable: &[&str], ttl: Duration) -> RunTicket {
    let ctx = context(f, tools, writable, OutputContract::Verdict);
    f.daemon.state().tool_service.issue(ctx, ttl)
}

fn context(
    f: &Fixture,
    tools: Vec<AgentToolName>,
    writable: &[&str],
    output_contract: OutputContract,
) -> ToolContext {
    ToolContext {
        invocation_id: "inv_1".into(),
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("node_1"),
        kind: flow_contracts::session_runtime::InvocationKind::Work,
        session_id: Some(SessionId("ses_1".into())),
        turn_id: Some(TurnId("turn_1".into())),
        card_id: None,
        workspace_root: f.ws.path().to_path_buf(),
        working_dir: f.ws.path().to_path_buf(),
        asset_worker: None,
        grants: ToolGrantSet {
            tools,
            ask_agents: Vec::new(),
            writable_paths: writable.iter().map(|s| (*s).to_owned()).collect(),
        },
        output_contract,
    }
}

async fn send(
    f: &Fixture,
    method: Method,
    uri: &str,
    auth: Option<&str>,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, f.daemon.addr().to_string())
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(ticket) = auth {
        req = req.header(header::AUTHORIZATION, format!("Bearer {ticket}"));
    }
    if uri.starts_with("/api") {
        req = req.header(header::ORIGIN, f.daemon.origin());
    }
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let resp = f.daemon.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn call(
    f: &Fixture,
    ticket: Option<&RunTicket>,
    tool: &str,
    args: Value,
) -> TestResult<(StatusCode, Value)> {
    let rpc = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } });
    send(
        f,
        Method::POST,
        "/mcp",
        ticket.map(RunTicket::expose),
        Some(rpc),
    )
    .await
}

fn is_error(body: &Value) -> bool {
    body["result"]["isError"] == json!(true)
}

#[tokio::test]
async fn tickets_expire_and_unauthorized_or_ungranted_calls_are_rejected() -> TestResult {
    let f = fixture().await?;
    let args = json!({ "path": "a.md" });
    assert_eq!(
        call(&f, None, "get_artifact", args.clone()).await?.0,
        StatusCode::UNAUTHORIZED
    );
    let bogus = RunTicket::new("ptk_not_issued");
    assert_eq!(
        call(&f, Some(&bogus), "get_artifact", args.clone())
            .await?
            .0,
        StatusCode::UNAUTHORIZED
    );
    let short = issue(
        &f,
        vec![AgentToolName::GetArtifact],
        &[],
        Duration::from_millis(1),
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        call(&f, Some(&short), "get_artifact", args.clone())
            .await?
            .0,
        StatusCode::UNAUTHORIZED
    );
    let live = issue(
        &f,
        vec![AgentToolName::SubmitOutput],
        &[],
        Duration::from_secs(60),
    );
    assert_eq!(
        call(
            &f,
            Some(&live),
            "save_artifact",
            json!({ "path": "a.md", "text": "x" })
        )
        .await?
        .0,
        StatusCode::FORBIDDEN
    );
    assert!(!f.ws.path().join("a.md").exists());
    let _ = f.daemon.state().tool_service.revoke(&live);
    assert_eq!(
        call(&f, Some(&live), "submit_output", json!({})).await?.0,
        StatusCode::UNAUTHORIZED
    );
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn save_artifact_blocks_paths_and_symlinks_leaving_the_workspace() -> TestResult {
    let f = fixture().await?;
    let outside = TempDir::new()?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), f.ws.path().join("docs_link"))?;
    std::fs::create_dir_all(f.ws.path().join("docs"))?;
    std::fs::create_dir_all(f.ws.path().join(".prometheon"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        f.ws.path().join(".prometheon"),
        f.ws.path().join("prom_link"),
    )?;
    let t = issue(
        &f,
        vec![AgentToolName::SaveArtifact],
        &["./docs/", "docs_link"],
        Duration::from_secs(60),
    );
    let whole = issue(
        &f,
        vec![AgentToolName::SaveArtifact],
        &["."],
        Duration::from_secs(60),
    );
    let mut cases = vec![
        (&t, "../escape.md"),
        (&t, "/etc/escape.md"),
        (&t, "src/not_granted.md"),
        (&t, "docs_link/escape.md"),
        (&whole, ".prometheon/store.md"),
        (&whole, ".PROMETHEON/store.db"),
        (&whole, ".prometheon./x"),
        (&whole, "docs/notes. "),
    ];
    #[cfg(unix)]
    cases.push((&whole, "prom_link/store.db"));
    for (ticket, bad) in cases {
        let (status, body) = call(
            &f,
            Some(ticket),
            "save_artifact",
            json!({ "path": bad, "text": "x" }),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{bad}");
        assert!(is_error(&body), "{bad} was accepted: {body}");
    }
    let (_, top) = call(
        &f,
        Some(&whole),
        "save_artifact",
        json!({ "path": "top.md", "text": "Top" }),
    )
    .await?;
    assert!(
        !is_error(&top),
        "a '.' grant covers the whole workspace: {top}"
    );
    assert!(!outside.path().join("escape.md").exists());
    let (_, body) = call(
        &f,
        Some(&t),
        "save_artifact",
        json!({ "path": "docs/plan.md", "text": "Plan", "type": "plan" }),
    )
    .await?;
    assert!(!is_error(&body), "{body}");
    assert_eq!(
        std::fs::read_to_string(f.ws.path().join("docs/plan.md"))?,
        "Plan"
    );
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn submit_output_answers_live_check_errors_then_accepts() -> TestResult {
    let f = fixture().await?;
    let t = issue(
        &f,
        vec![AgentToolName::SubmitOutput],
        &[],
        Duration::from_secs(60),
    );
    let (_, wrong) = call(
        &f,
        Some(&t),
        "submit_output",
        json!({ "output": { "kind": "text", "text": "done" } }),
    )
    .await?;
    assert!(is_error(&wrong));
    let record = &wrong["result"]["structuredContent"];
    assert_eq!(record["passed"], json!(false));
    assert!(
        !record["errors"].as_array().ok_or("errors")?.is_empty(),
        "{record}"
    );
    let (_, ok) = call(
        &f,
        Some(&t),
        "submit_output",
        json!({ "output": { "kind": "verdict", "passed": true, "reason": "fine" } }),
    )
    .await?;
    assert!(!is_error(&ok), "{ok}");
    assert!(f.daemon.state().tool_service.revoke(&t).is_some());

    let code = context(
        &f,
        vec![AgentToolName::SubmitOutput],
        &[],
        OutputContract::Code {
            check_command: None,
        },
    );
    let t = f
        .daemon
        .state()
        .tool_service
        .issue(code, Duration::from_secs(60));
    let (_, provisional) = call(
        &f,
        Some(&t),
        "submit_output",
        json!({ "output": { "kind": "code", "summary": "Fixed it" } }),
    )
    .await?;
    assert!(!is_error(&provisional), "{provisional}");
    let result = &provisional["result"]["structuredContent"];
    assert_eq!(result["result"], json!("accepted"));
    assert!(
        result["note"]
            .as_str()
            .is_some_and(|n| n.contains("when the run ends")),
        "{result}"
    );
    assert!(f.daemon.state().tool_service.revoke(&t).is_some());
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn tools_list_gives_every_served_tool_a_description_and_schema() -> TestResult {
    let f = fixture().await?;
    let tools = vec![
        AgentToolName::SubmitOutput,
        AgentToolName::SaveArtifact,
        AgentToolName::GetArtifact,
    ];
    let t = issue(&f, tools, &[], Duration::from_secs(60));
    let rpc = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    let (status, body) = send(&f, Method::POST, "/mcp", Some(t.expose()), Some(rpc)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["result"]["tools"].as_array().ok_or("tools")?;
    assert_eq!(listed.len(), 3, "{body}");
    for tool in listed {
        let description = tool["description"].as_str().unwrap_or_default();
        assert!(description.len() > 20, "{tool}");
        let schema = &tool["inputSchema"];
        assert!(
            schema["properties"]
                .as_object()
                .is_some_and(|p| !p.is_empty()),
            "{tool}"
        );
        assert!(
            schema["required"].as_array().is_some_and(|r| !r.is_empty()),
            "{tool}"
        );
    }
    f.daemon.shutdown().await;
    Ok(())
}

/// The asset tool not served yet (`ask_for_picture`) is offered to no run, not even one granted
/// all five, and a call to it is answered with a refusal; the other four are offered.
#[tokio::test]
async fn asset_tools_not_served_yet_are_offered_to_nobody_and_a_call_is_refused() -> TestResult {
    let f = fixture().await?;
    let asset_tools = [(AgentToolName::AskForPicture, "ask_for_picture")];
    let mut granted = vec![
        AgentToolName::GetArtifact,
        AgentToolName::ListTemplates,
        AgentToolName::FillTemplate,
        AgentToolName::MakePicture,
        AgentToolName::SaveAsset,
    ];
    granted.extend(asset_tools.iter().map(|(tool, _)| *tool));
    let t = issue(&f, granted, &[], Duration::from_secs(60));
    let rpc = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    let (status, body) = send(&f, Method::POST, "/mcp", Some(t.expose()), Some(rpc)).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let listed = body["result"]["tools"].as_array().ok_or("tools")?;
    let listed: Vec<&str> = listed.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(
        listed,
        [
            "get_artifact",
            "list_templates",
            "fill_template",
            "make_picture",
            "save_asset"
        ],
        "{body}"
    );
    for (_, name) in asset_tools {
        let (status, body) = call(&f, Some(&t), name, json!({})).await?;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
        assert!(is_error(&body), "{name}: {body}");
        assert_eq!(
            body["result"]["structuredContent"]["reason"],
            json!("This tool is not served by this daemon yet."),
            "{name}"
        );
    }
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn tool_calls_are_logged_and_large_results_offloaded_to_the_cas() -> TestResult {
    let f = fixture().await?;
    let root = f.ws.path().to_string_lossy().into_owned();
    let (status, created) = send(
        &f,
        Method::POST,
        "/api/projects",
        None,
        Some(json!({ "name": "Tools", "description": "", "root_path": root })),
    )
    .await?;
    assert!(status.is_success(), "{status} {created}");
    std::fs::write(f.ws.path().join("big.txt"), "z".repeat(70 * 1024))?;
    std::fs::write(f.ws.path().join("huge.txt"), "z".repeat(1024 * 1024 + 1))?;
    std::fs::write(f.ws.path().join(".env.local"), "TOKEN=1")?;
    let t = issue(
        &f,
        vec![AgentToolName::GetArtifact, AgentToolName::SaveArtifact],
        &[],
        Duration::from_secs(60),
    );
    let (_, small) = call(
        &f,
        Some(&t),
        "get_artifact",
        json!({ "path": "missing.txt" }),
    )
    .await?;
    assert!(is_error(&small));
    let (_, big) = call(&f, Some(&t), "get_artifact", json!({ "path": "big.txt" })).await?;
    assert!(!is_error(&big));
    for refused in ["huge.txt", ".env.local"] {
        let (_, body) = call(&f, Some(&t), "get_artifact", json!({ "path": refused })).await?;
        assert!(is_error(&body), "{refused} was read: {body}");
    }
    let body_text = "y".repeat(10 * 1024);
    let (_, saved) = call(
        &f,
        Some(&t),
        "save_artifact",
        json!({ "path": "notes.md", "text": body_text }),
    )
    .await?;
    assert!(!is_error(&saved), "{saved}");
    let (status, body) = send(
        &f,
        Method::GET,
        "/api/invocations/inv_1/tool-calls",
        None,
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let calls: Vec<ToolCallRecord> = serde_json::from_value(body)?;
    assert_eq!(
        calls.iter().map(|c| c.seq).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    assert!(calls[0].is_error && calls[0].result_blob_hash.is_none());
    // File bodies are logged as size and hash only, never their text.
    assert!(calls[1].result_blob_hash.is_none() && !calls[1].result_preview.contains("zzzz"));
    assert!(calls[1].result_preview.contains("\"bytes\":71680"));
    assert!(calls[4].args_json.len() <= 4 * 1024 && !calls[4].args_json.contains("yyyy"));
    assert!(calls[4].args_json.contains("\"bytes\":10240"));

    // A result above 64 KB keeps a prefix in the row and its full bytes in the CAS.
    let store = f.daemon.state().workspaces.open(f.ws.path()).await?;
    let ctx = context(&f, Vec::new(), &[], OutputContract::Verdict);
    let large = format!("\"{}\"", "r".repeat(70 * 1024));
    store
        .db()
        .insert_tool_call(
            &store.paths().assets,
            &ctx,
            AgentToolName::SubmitOutput,
            "{}",
            &large,
            true,
            0,
            1,
        )
        .await?;
    let calls = store.db().list_tool_calls("inv_1").await?;
    let last = calls.last().ok_or("no call")?;
    let hash = last
        .result_blob_hash
        .clone()
        .ok_or("large result was not offloaded")?;
    assert!(last.result_preview.len() <= 64 * 1024);
    let blobs = WorkspacePaths::of(f.ws.path()).assets.join("blobs");
    assert!(
        contains_file(&blobs, hash.as_str())?,
        "blob {hash:?} missing"
    );
    f.daemon.shutdown().await;
    Ok(())
}

fn contains_file(dir: &Path, name: &str) -> TestResult<bool> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() && contains_file(&path, name)?
            || path.file_name().is_some_and(|n| n == name)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

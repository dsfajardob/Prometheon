#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{path::Path, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentToolName, NodeId, OutputContract, RunId, RunTicket, SessionId, ToolCallRecord,
    ToolGrantSet, TurnId, WorkspacePaths,
};
use flow_daemon::{DaemonConfig, RunningDaemon, ToolContext, start_daemon};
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
    let daemon = start_daemon(DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    })
    .await?;
    Ok(Fixture {
        _data: data,
        ws,
        daemon,
    })
}

fn issue(f: &Fixture, tools: Vec<AgentToolName>, writable: &[&str], ttl: Duration) -> RunTicket {
    f.daemon.state().tool_service.issue(
        ToolContext {
            invocation_id: "inv_1".into(),
            run_id: RunId::new("run_1"),
            node_id: NodeId::new("node_1"),
            session_id: Some(SessionId("ses_1".into())),
            turn_id: Some(TurnId("turn_1".into())),
            workspace_root: f.ws.path().to_path_buf(),
            grants: ToolGrantSet {
                tools,
                ask_agents: Vec::new(),
                writable_paths: writable.iter().map(|s| (*s).to_owned()).collect(),
            },
            output_contract: OutputContract::Verdict,
        },
        ttl,
    )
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
    let t = issue(
        &f,
        vec![AgentToolName::SaveArtifact],
        &["docs", "docs_link"],
        Duration::from_secs(60),
    );
    for bad in [
        "../escape.md",
        "/etc/escape.md",
        ".prometheon/store.md",
        "src/not_granted.md",
        "docs_link/escape.md",
    ] {
        let (status, body) = call(
            &f,
            Some(&t),
            "save_artifact",
            json!({ "path": bad, "text": "x" }),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{bad}");
        assert!(is_error(&body), "{bad} was accepted: {body}");
    }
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
    let t = issue(
        &f,
        vec![AgentToolName::GetArtifact],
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
    assert_eq!(calls.iter().map(|c| c.seq).collect::<Vec<_>>(), [1, 2]);
    assert!(calls[0].is_error && calls[0].result_blob_hash.is_none());
    let hash = calls[1]
        .result_blob_hash
        .clone()
        .ok_or("large result was not offloaded")?;
    assert!(calls[1].result_preview.len() <= 64 * 1024);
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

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
    AgentToolName, NodeId, OutputContract, RunId, RunTicket, SessionId, SubAgentEnd, SubAgentStart,
    SubRunMode, SubRunTokens, TASK_PROGRESS_TOOL_NAME, TASK_SUB_ENDED_TOOL_NAME,
    TASK_SUB_STARTED_TOOL_NAME, ToolCallRecord, ToolGrantSet, TurnId, WorkspacePaths,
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
async fn the_sub_agent_tools_are_refused_as_task_progress_is() -> TestResult {
    let f = fixture().await?;
    let ttl = |ms| issue(&f, Vec::new(), &[], Duration::from_millis(ms));
    let (expired, live) = (ttl(1), ttl(60_000));
    tokio::time::sleep(Duration::from_millis(20)).await;
    let idle = "This run shows no live activity now.";
    for tool in [
        TASK_PROGRESS_TOOL_NAME,
        TASK_SUB_STARTED_TOOL_NAME,
        TASK_SUB_ENDED_TOOL_NAME,
    ] {
        let args = json!({ "cli_ref": "a" });
        for ticket in [None, Some(&expired)] {
            let (status, _) = call(&f, ticket, tool, args.clone()).await?;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{tool}");
        }
        // A ticket whose run shows nothing live: the same reply for all three.
        let (status, body) = call(&f, Some(&live), tool, args).await?;
        assert_eq!(status, StatusCode::OK);
        assert!(is_error(&body), "{body}");
        assert_eq!(body["result"]["structuredContent"]["reason"], json!(idle));
    }
    for (tool, args, why) in [
        (
            TASK_SUB_STARTED_TOOL_NAME,
            json!({ "name": "x" }),
            "Invalid arguments",
        ),
        (
            TASK_SUB_ENDED_TOOL_NAME,
            json!({ "cli_ref": " " }),
            "cannot be empty",
        ),
    ] {
        let (_, body) = call(&f, Some(&live), tool, args).await?;
        let reason = body["result"]["structuredContent"]["reason"].as_str();
        assert!(
            is_error(&body) && reason.is_some_and(|r| r.contains(why)),
            "{body}"
        );
    }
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
    // The granted tools, and the three every ticket is offered.
    assert_eq!(listed.len(), 6, "{body}");
    // The two sub-agent tools take every field of `SubAgentStart` and `SubAgentEnd`.
    let text = Some(String::from("x"));
    let start = SubAgentStart {
        cli_ref: "a".into(),
        parent_cli_ref: text.clone(),
        kind: text.clone(),
        name: text.clone(),
        task: text.clone(),
        prompt: text.clone(),
        mode: Some(SubRunMode::Background),
        model: text.clone(),
    };
    let tokens = SubRunTokens {
        input_tokens: Some(1),
        output_tokens: Some(1),
        cached_input_tokens: Some(1),
        cache_write_tokens: Some(1),
        reasoning_tokens: Some(1),
        total_tokens: Some(1),
        cost_usd: Some(0.5),
    };
    let end = SubAgentEnd {
        cli_ref: "a".into(),
        ok: Some(true),
        result: text.clone(),
        tokens: Some(tokens),
        model: text,
    };
    let keys = |v: &Value| -> Vec<String> {
        let mut keys: Vec<String> = v
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect();
        keys.sort();
        keys
    };
    for (name, args) in [
        (TASK_SUB_STARTED_TOOL_NAME, serde_json::to_value(start)?),
        (TASK_SUB_ENDED_TOOL_NAME, serde_json::to_value(end)?),
    ] {
        let tool = (listed.iter())
            .find(|t| t["name"] == json!(name))
            .ok_or(name)?;
        let schema = &tool["inputSchema"];
        assert_eq!(keys(&schema["properties"]), keys(&args), "{tool}");
        assert_eq!(schema["required"], json!(["cli_ref"]), "{tool}");
        let typed = &schema["properties"]["tokens"]["properties"];
        assert!(name == TASK_SUB_STARTED_TOOL_NAME || keys(typed) == keys(&json!(tokens)));
    }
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
        // Every argument of `task_progress` is optional.
        let optional = tool["name"] == json!("task_progress");
        assert!(
            optional || schema["required"].as_array().is_some_and(|r| !r.is_empty()),
            "{tool}"
        );
    }
    f.daemon.shutdown().await;
    Ok(())
}

/// The five asset tools are offered to a run granted them (beside the live activity tools every
/// ticket is offered); `ask_for_picture` called for an agent that is no asset worker is refused.
#[tokio::test]
async fn asset_tools_are_offered_when_granted_and_a_call_of_no_asset_worker_is_refused()
-> TestResult {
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
            "ask_for_picture",
            "save_asset",
            "task_progress",
            "task_sub_started",
            "task_sub_ended"
        ],
        "{body}"
    );
    for (_, name) in asset_tools {
        let (status, body) = call(&f, Some(&t), name, json!({})).await?;
        assert_eq!(status, StatusCode::OK, "{name}: {body}");
        assert!(is_error(&body), "{name}: {body}");
        assert_eq!(
            body["result"]["structuredContent"]["reason"],
            json!("This agent may not use the by_hand way."),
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
            flow_daemon::ToolCallLogEntry {
                tool: AgentToolName::SubmitOutput,
                args_json: "{}",
                result_text: &large,
                is_error: true,
                started_at_utc_ms: 0,
                duration_ms: 1,
            },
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

/// A scripted worker (the fake CLI provider) names its own sub-agents through `task_sub_started`
/// and `task_sub_ended` over the real MCP endpoint with its run ticket (FTR-INSIDE).
#[cfg(unix)]
mod scripted_worker {
    use std::{os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc};

    use async_trait::async_trait;
    use flow_contracts::{
        AgentInvocation, CliHarnessBackend, CliProviderDetector, ComposedPromptBundle,
        ConversationMode, EffortId, EventPayload, EventStore, HarnessCommandLine,
        HarnessDescriptor, HarnessDetection, HarnessId, HarnessRegistry, HarnessStreamEvent,
        LoginState, SessionEvent, StreamSource, SubAgentTokenAccounting, SubRunId, SubRunRecord,
        SubRunState, ToolEndpoint,
        session_runtime::{InvocationKind, InvocationPlan},
    };
    use flow_daemon::{HarnessDetectionCache, InvocationRequest, InvocationRunner};
    use flow_harnesses::HeadlessHarnessAdapter;
    use tokio_util::sync::CancellationToken;

    use super::*;

    /// Reads each stdout line as one `HarnessStreamEvent` in JSON.
    struct JsonLines;

    impl CliHarnessBackend for JsonLines {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("fake")
        }
        fn class_name(&self) -> &'static str {
            "FakeHarness"
        }
        fn display_name(&self) -> &'static str {
            "Fake"
        }
        fn binary_name(&self) -> &'static str {
            "fake"
        }
        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }
        fn build_agent_invocation_args(
            &self,
            _: &str,
            _: Option<EffortId>,
            _: &str,
            _: &str,
            _: &[String],
        ) -> Vec<String> {
            Vec::new()
        }
        fn build_invocation(&self, _: &AgentInvocation) -> HarnessCommandLine {
            HarnessCommandLine::default()
        }
        fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
            serde_json::from_str(line)
                .map(|e| vec![e])
                .unwrap_or_default()
        }
    }

    /// The one class `fake`, whose definition file declares the accounting mode `.0`.
    struct Declares(SubAgentTokenAccounting);

    impl HarnessRegistry for Declares {
        fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
            (id.as_str() == "fake").then(|| Arc::new(JsonLines) as Arc<dyn CliHarnessBackend>)
        }
        fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
            vec![Arc::new(JsonLines)]
        }
        fn descriptor(&self, _: &HarnessId) -> Option<HarnessDescriptor> {
            None
        }
        fn sub_agent_token_accounting(&self, _: &HarnessId) -> SubAgentTokenAccounting {
            self.0
        }
    }

    struct InstalledAt(PathBuf);

    #[async_trait]
    impl CliProviderDetector for InstalledAt {
        async fn detect(&self) -> Vec<HarnessDetection> {
            vec![HarnessDetection {
                harness_id: HarnessId::new("fake"),
                installed: true,
                version: None,
                resolved_path: Some(self.0.clone()),
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            }]
        }
    }

    fn plan(ws: &Path, id: &str) -> TestResult<InvocationPlan> {
        let agent = json!({
            "schema_version": 1, "agent_id": "agt_worker", "name": "Worker", "role": "Tester",
            "category": "Cli", "harness_class": "FakeHarness", "provider": "fake", "model": "m1",
            "system_prompt": "", "main_prompt": "",
            "output_contract": { "kind": "any" },
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
            "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
            "budgets": { "timeout_secs": 120, "max_turns": null, "max_consults": null },
        });
        let invocation = json!({
            "system_prompt": "", "prompt": "Work", "conversation": ConversationMode::Fresh,
            "permissions": agent["tools"], "working_dir": ws, "extra_dirs": [], "mcp_servers": [],
            "scratch_dir": ws.join(".scratch"),
        });
        // A granted tool, so the run has a ticket.
        let grants = json!({ "tools": [AgentToolName::GetArtifact], "ask_agents": [], "writable_paths": [] });
        Ok(serde_json::from_value(json!({
            "invocation_id": id, "kind": InvocationKind::Work, "run_id": "run_1",
            "node_id": "node_1", "agent_id": "agt_worker", "iteration": 1,
            "session_id": "ses_1", "turn_id": "turn_1", "budgets": agent["budgets"],
            "agent_snapshot": agent, "prompt": ComposedPromptBundle::default(),
            "invocation": invocation, "grants": grants,
        }))?)
    }

    /// The worker starts `a`, then `b` while `a` works, ends `b` (failed), reports its own total
    /// of 100 in and 10 out, and ends `a`.
    fn worker(dir: &Path) -> TestResult<PathBuf> {
        let tool = |name: &str, arguments: Value| {
            json!({ "fake_cli": { "mcp_call": name, "arguments": arguments } }).to_string()
        };
        let pause = json!({ "fake_cli": { "sleep_ms": 150 } }).to_string();
        let script = [
            tool(
                TASK_SUB_STARTED_TOOL_NAME,
                json!({ "cli_ref": "a", "name": "Reviewer", "task": "Read the diff", "prompt": "Review it" }),
            ),
            pause.clone(),
            tool(
                TASK_SUB_STARTED_TOOL_NAME,
                json!({ "cli_ref": "b", "kind": "explore", "mode": "background" }),
            ),
            pause.clone(),
            tool(
                TASK_SUB_ENDED_TOOL_NAME,
                json!({ "cli_ref": "b", "ok": false, "tokens": { "input_tokens": 40, "output_tokens": 4 } }),
            ),
            json!({ "type": "usage", "usage": { "input_tokens": 100, "output_tokens": 10 }, "scope": "total" }).to_string(),
            pause,
            // Its last act before it exits: the end still counts.
            tool(
                TASK_SUB_ENDED_TOOL_NAME,
                json!({ "cli_ref": "a", "result": "Looks fine", "tokens": { "input_tokens": 30, "output_tokens": 3 } }),
            ),
        ];
        let stream = dir.join("worker.jsonl");
        std::fs::write(&stream, script.join("\n"))?;
        let fake = std::fs::canonicalize(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/fake-cli-provider.mjs"),
        )?;
        let shim = dir.join("fake");
        let line = format!(
            "#!/bin/sh\nFAKE_CLI_STREAM_FIXTURE='{}' exec node '{}' --provider fake --no-deliverable\n",
            stream.display(),
            fake.display()
        );
        std::fs::write(&shim, line)?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        Ok(shim)
    }

    #[tokio::test]
    async fn two_sub_agents_named_through_the_tools_are_kept_and_counted_as_declared() -> TestResult
    {
        let f = fixture().await?;
        let tmp = TempDir::new()?;
        let shim = worker(tmp.path())?;
        let store = f.daemon.state().workspaces.open(f.ws.path()).await?;
        // The run's totals: its own 100 / 10 stay under `not_reported`, and only
        // `added_separately` adds the sub-agents' 70 / 7.
        let modes = [
            (
                SubAgentTokenAccounting::NotReported,
                "inv_not_reported",
                (100, 10),
            ),
            (
                SubAgentTokenAccounting::AddedSeparately,
                "inv_added",
                (170, 17),
            ),
        ];
        for (mode, id, totals) in modes {
            let detection = HarnessDetectionCache::spawn_warmup(
                Arc::new(InstalledAt(shim.clone())),
                CancellationToken::new(),
            );
            let runner = InvocationRunner {
                environment: Default::default(),
                harnesses: Arc::new(Declares(mode)),
                adapter: Arc::new(HeadlessHarnessAdapter::new(100)),
                tools: f.daemon.state().tool_service.clone(),
                endpoint: ToolEndpoint {
                    base_url: format!("http://{}", f.daemon.addr()),
                },
                helper: PathBuf::from("/nonexistent/prometheon-tool"),
                data_dir: None,
                holds: None,
                detection: Some(detection),
            };
            let mut durable = store.db().event_store().subscribe();
            let req = InvocationRequest {
                plan: plan(f.ws.path(), id)?,
                owned_paths: None,
                check_command: None,
                publish_node_events: true,
                cancel: CancellationToken::new(),
                coordinator: None,
            };
            let run_store = Arc::clone(&store);
            let run = tokio::spawn(async move { runner.run(&run_store, req).await });

            // Each event finds its row already written, an ended one already ended.
            let mut seen = Vec::new();
            while seen.len() < 4 {
                let event = tokio::time::timeout(Duration::from_secs(30), durable.recv()).await??;
                let EventPayload::Session(event) = event.payload else {
                    continue;
                };
                let (ended, sub_id, told) = if let SessionEvent::SubagentStarted {
                    parent_invocation_id,
                    subagent_id,
                    sub_run,
                    ..
                } = event
                {
                    (false, (parent_invocation_id, subagent_id), sub_run)
                } else if let SessionEvent::SubagentEnded {
                    parent_invocation_id,
                    subagent_id,
                    sub_run,
                    ..
                } = event
                {
                    (true, (parent_invocation_id, subagent_id), sub_run)
                } else {
                    continue;
                };
                assert_eq!(sub_id.0, id);
                let told = told.ok_or("no record in the event")?;
                let row = (store.db().get_sub_run(&SubRunId::new(&sub_id.1)).await?)
                    .ok_or("the event came before its row")?;
                assert_eq!((&told.prompt, &told.result), (&None, &None));
                assert!(!ended || row.sub_run.state == told.state, "{row:?}");
                seen.push((ended, told.cli_ref.unwrap_or_default()));
            }
            let result = run.await?;
            assert_eq!(result.error_class, None, "{:?}", result.error_message);
            let order: Vec<(bool, &str)> = seen.iter().map(|(e, r)| (*e, r.as_str())).collect();
            assert_eq!(
                order,
                [(false, "a"), (false, "b"), (true, "b"), (true, "a")]
            );

            let rows = store.db().list_sub_runs(id).await?;
            let by_ref = |cli_ref: &str| -> TestResult<SubRunRecord> {
                let row = rows.iter().find(|r| r.cli_ref.as_deref() == Some(cli_ref));
                Ok(row.ok_or(format!("no row {cli_ref}"))?.clone())
            };
            let (a, b) = (by_ref("a")?, by_ref("b")?);
            assert_eq!(rows.len(), 2);
            for row in [&a, &b] {
                assert_eq!(
                    (row.invocation_id.as_str(), &row.parent_sub_run_id),
                    (id, &None)
                );
                assert_eq!((row.depth, row.tokens_incomplete), (1, false));
            }
            assert_eq!((a.state, a.mode), (SubRunState::Done, SubRunMode::Sync));
            assert_eq!(
                (b.state, b.mode),
                (SubRunState::Failed, SubRunMode::Background)
            );
            assert_eq!(
                (a.name.as_deref(), a.task.as_deref()),
                (Some("Reviewer"), Some("Read the diff"))
            );
            assert_eq!(b.kind.as_deref(), Some("explore"));
            let given = |input: u64, output: u64| SubRunTokens {
                input_tokens: Some(input),
                output_tokens: Some(output),
                ..SubRunTokens::default()
            };
            assert_eq!(
                (a.tokens, b.tokens),
                (Some(given(30, 3)), Some(given(40, 4)))
            );
            // Both worked at once, and `b` ended first.
            let (a_end, b_end) = (
                a.ended_at_utc_ms.ok_or("a open")?,
                b.ended_at_utc_ms.ok_or("b open")?,
            );
            assert!(a.started_at_utc_ms <= b.started_at_utc_ms && b.started_at_utc_ms <= b_end);
            assert!(b_end <= a_end, "{a:?} {b:?}");
            let detail = (store.db().get_sub_run(&a.id).await?).ok_or("no detail")?;
            assert_eq!(detail.sub_run.prompt.as_deref(), Some("Review it"));
            assert_eq!(detail.sub_run.result.as_deref(), Some("Looks fine"));

            let stored: (i64, i64) = sqlx::query_as(
                "SELECT SUM(input_tokens), SUM(output_tokens) FROM invocation_usage WHERE invocation_id = ?1",
            )
            .bind(id)
            .fetch_one(store.db().pool())
            .await?;
            assert_eq!(stored, totals, "{mode:?}");
        }
        f.daemon.shutdown().await;
        Ok(())
    }
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Live activity of a running invocation (FTR-LIVE): progress frames at most twice a second and
//! never stored, telemetry notes read from the adapter's own stream only, the agent's
//! `task_progress` over the MCP route, the totals a finished or cut run keeps, and the read of
//! the invocations that run now. Fake CLIs only: the fake CLI provider with a stream file of
//! this test, or scripted adapters.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    harness::AdapterErrorClass,
    session_runtime::{InvocationKind, InvocationPlan, InvocationResult},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_daemon::{
    AgentToolService, DaemonConfig, HarnessDetectionCache, InvocationRequest, InvocationRunner,
    RunningDaemon, WorkspaceStore, WorkspaceStores,
};
use flow_harnesses::HeadlessHarnessAdapter;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::{Notify, broadcast, mpsc};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Reads each stdout line as one `HarnessStreamEvent` in JSON; anything else is plain text.
struct FakeBackend;

impl CliHarnessBackend for FakeBackend {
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
        HarnessCommandLine {
            program: "fake".into(),
            ..HarnessCommandLine::default()
        }
    }
    fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
        serde_json::from_str(line).map_or_default(|e| vec![e])
    }
}

struct FakeRegistry;

impl HarnessRegistry for FakeRegistry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        (id.as_str() == "fake").then(|| Arc::new(FakeBackend) as Arc<dyn CliHarnessBackend>)
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        vec![Arc::new(FakeBackend)]
    }
    fn descriptor(&self, _: &HarnessId) -> Option<HarnessDescriptor> {
        None
    }
}

/// The fake CLI installed at `.0`.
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

/// Writes its lines, then runs until it is cancelled, or (`.1`) ends at once with that code.
struct Lines(Vec<(LogStream, String)>, Option<i32>);

#[async_trait]
impl HarnessAdapter for Lines {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        for (stream, line) in &self.0 {
            let chunk = RawLogChunk {
                node_id: req.node_id.clone(),
                stream: *stream,
                bytes: format!("{line}\n").into_bytes(),
                timestamp_unix_ms: 0,
            };
            let _ = log_tx.send(chunk).await;
        }
        let Some(exit_code) = self.1 else {
            cancel.cancelled().await;
            return Err(ContractError::Cancelled);
        };
        Ok(HarnessOutcome {
            exit_code,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            stdout_json: None,
            stdout_text: String::new(),
            captured_files: Vec::new(),
        })
    }
}

/// Writes `.1` after `.0`, then runs until it is cancelled.
struct LineAfter(Duration, String);

#[async_trait]
impl HarnessAdapter for LineAfter {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        tokio::time::sleep(self.0).await;
        let chunk = RawLogChunk {
            node_id: req.node_id.clone(),
            stream: LogStream::Stdout,
            bytes: format!("{}\n", self.1).into_bytes(),
            timestamp_unix_ms: 0,
        };
        let _ = log_tx.send(chunk).await;
        cancel.cancelled().await;
        Err(ContractError::Cancelled)
    }
}

/// Waits for its go, then panics: the run unwinds before it reaches its end.
struct PanicsOnGo(Arc<Notify>);

#[async_trait]
impl HarnessAdapter for PanicsOnGo {
    async fn execute(
        &self,
        _: HarnessRequest,
        _: mpsc::Sender<RawLogChunk>,
        _: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        self.0.notified().await;
        panic!("the adapter broke");
    }
}

/// An agent that calls the app's tools over `POST /mcp` with its ticket, then runs until it is
/// cancelled. The replies are kept in call order.
struct McpAgent {
    router: Router,
    host: String,
    calls: Vec<(&'static str, Value)>,
    replies: Mutex<Vec<Value>>,
    done: Notify,
}

#[async_trait]
impl HarnessAdapter for McpAgent {
    async fn execute(
        &self,
        req: HarnessRequest,
        _log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let failed = |err: String| ContractError::Other(err);
        let ticket = (req.tool_access.as_ref()).ok_or_else(|| failed("no ticket".into()))?;
        for (method, params) in &self.calls {
            let rpc = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
            let request = Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(header::HOST, &self.host)
                .header(header::CONTENT_TYPE, "application/json")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", ticket.ticket.expose()),
                )
                .body(Body::from(rpc.to_string()))
                .map_err(|e| failed(e.to_string()))?;
            let call = self.router.clone().oneshot(request);
            let response = tokio::time::timeout(Duration::from_secs(20), call)
                .await
                .map_err(|e| failed(e.to_string()))?;
            let Ok(response) = response;
            let body = to_bytes(response.into_body(), 1 << 20)
                .await
                .map_err(|e| failed(e.to_string()))?;
            let reply = serde_json::from_slice(&body).unwrap_or(Value::Null);
            if let Ok(mut replies) = self.replies.lock() {
                replies.push(reply);
            }
        }
        self.done.notify_one();
        cancel.cancelled().await;
        Err(ContractError::Cancelled)
    }
}

fn runner(
    adapter: Arc<dyn HarnessAdapter>,
    tools: AgentToolService,
    detection: HarnessDetectionCache,
) -> InvocationRunner {
    InvocationRunner {
        harnesses: Arc::new(FakeRegistry),
        adapter,
        tools,
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        environment: Default::default(),
        data_dir: None,
        holds: None,
        detection: Some(detection),
    }
}

fn plan(ws: &Path, id: &str, tools: Vec<AgentToolName>) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_live", "name": "Live", "role": "Tester",
        "category": "Cli", "harness_class": "FakeHarness", "provider": "fake", "model": "m1",
        "system_prompt": "", "main_prompt": "",
        "output_contract": { "kind": "text", "expected_files": [] },
        "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
        "budgets": { "timeout_secs": 120, "max_turns": null, "max_consults": null },
    }))?;
    Ok(InvocationPlan {
        invocation_id: id.into(),
        kind: InvocationKind::Work,
        run_id: RunId::new("run_live"),
        node_id: NodeId::new("node_live"),
        agent_id: agent.agent_id.clone(),
        iteration: 1,
        session_id: Some(SessionId("ses_live".into())),
        turn_id: Some(TurnId("turn_live".into())),
        card_id: None,
        parent_invocation_id: None,
        conversation_id: None,
        budgets: agent.budgets.clone(),
        invocation: AgentInvocation {
            read_only_dirs: None,
            model: None,
            effort: None,
            system_prompt: String::new(),
            prompt: "Work".into(),
            conversation: ConversationMode::Fresh,
            permissions: agent.tools.clone(),
            working_dir: ws.to_path_buf(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: ws.join(".scratch"),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            sub_agents: None,
        },
        agent_snapshot: agent,
        prompt: ComposedPromptBundle::default(),
        grants: ToolGrantSet {
            tools,
            ask_agents: vec!["peer".into()],
            writable_paths: Vec::new(),
        },
        expected_output: None,
        start_ref: None,
    })
}

/// Runs `plan` in the background; cancel it with the returned token.
fn spawn_run(
    runner: InvocationRunner,
    store: &Arc<WorkspaceStore>,
    plan: InvocationPlan,
) -> (tokio::task::JoinHandle<InvocationResult>, CancellationToken) {
    let (store, cancel) = (Arc::clone(store), CancellationToken::new());
    let req = InvocationRequest {
        plan,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: cancel.clone(),
        coordinator: None,
    };
    (
        tokio::spawn(async move { runner.run(&store, req).await }),
        cancel,
    )
}

/// The next progress frame of `id`, or `None` once `within` has passed without one.
async fn next_frame(
    rx: &mut broadcast::Receiver<EphemeralEvent>,
    id: &str,
    within: Duration,
) -> TestResult<Option<InvocationProgressEvent>> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let Ok(event) = tokio::time::timeout_at(deadline, rx.recv()).await else {
            return Ok(None);
        };
        let event = event?;
        if let EphemeralPayload::Progress(frame) = event.payload
            && event.invocation_id == id
        {
            return Ok(Some(frame));
        }
    }
}

/// Waits, up to 30 seconds, for a progress frame of `id` that `wanted` accepts.
async fn frame_where(
    rx: &mut broadcast::Receiver<EphemeralEvent>,
    id: &str,
    wanted: impl Fn(&InvocationProgressEvent) -> bool,
) -> TestResult<InvocationProgressEvent> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match next_frame(rx, id, left).await? {
            Some(frame) if wanted(&frame) => return Ok(frame),
            Some(_) => {}
            None => break,
        }
    }
    Err(format!("no progress frame of {id} as wanted").into())
}

/// No events row holds a progress frame (a frame is the only payload with `elapsed_ms`).
async fn stored_frames(store: &WorkspaceStore) -> TestResult<i64> {
    let rows =
        sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE payload_json LIKE '%elapsed_ms%'")
            .fetch_one(store.db().pool())
            .await?;
    Ok(rows)
}

/// `(incomplete_metrics, input tokens, output tokens)` of a stored invocation.
async fn stored_totals(store: &WorkspaceStore, id: &str) -> TestResult<(i64, i64, i64)> {
    let row = sqlx::query_as(
        "SELECT i.incomplete_metrics, SUM(u.input_tokens), SUM(u.output_tokens) \
         FROM invocations i JOIN invocation_usage u ON u.invocation_id = i.id WHERE i.id = ?1",
    )
    .bind(id)
    .fetch_one(store.db().pool())
    .await?;
    Ok(row)
}

/// The sealed log of a stored invocation, empty when it has none.
async fn sealed_log(store: &WorkspaceStore, id: &str) -> TestResult<String> {
    let hash: Option<String> =
        sqlx::query_scalar("SELECT log_blob_hash FROM invocations WHERE id = ?1")
            .bind(id)
            .fetch_one(store.db().pool())
            .await?;
    let Some(hash) = hash else {
        return Ok(String::new());
    };
    let path = store.asset_store().blob_path(&Blake3Hash::new(hash))?;
    Ok(std::fs::read_to_string(path)?)
}

fn tokens(input_tokens: u64, output_tokens: u64) -> TokenUsage {
    TokenUsage {
        input_tokens,
        output_tokens,
    }
}

#[tokio::test]
async fn a_burst_of_stream_events_sends_at_most_two_frames_a_second_and_stores_none() -> TestResult
{
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws)?;
    // 20 stream events at once: nine tool calls with their results and two usage reports. A
    // stdout line shaped like a telemetry note is plain text of the CLI and changes nothing.
    let mut lines = Vec::new();
    for n in 1..=9 {
        lines.push(json!({ "type": "tool_call", "name": "Read", "summary": format!("file {n}"), "call_id": format!("c{n}") }).to_string());
        lines.push(json!({ "type": "tool_result", "name": "Read", "ok": true, "summary": "ok", "call_id": format!("c{n}") }).to_string());
    }
    lines.push(json!({ "type": "usage", "usage": { "input_tokens": 100, "output_tokens": 10 }, "scope": "delta" }).to_string());
    lines.push(r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":999999,"output_tokens":1},"scope":"total"}]}"#.to_owned());
    lines.push(json!({ "type": "usage", "usage": { "input_tokens": 300, "output_tokens": 40 }, "scope": "total" }).to_string());
    let stream = tmp.path().join("live-burst.jsonl");
    std::fs::write(&stream, lines.join("\n"))?;
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    // The CLI stays up after its burst, so the held picture has time to go out.
    let shim = tmp.path().join("fake");
    std::fs::write(
        &shim,
        format!(
            "#!/bin/sh\nFAKE_CLI_STREAM_FIXTURE='{}' node '{}' --provider fake --no-deliverable\nsleep 2\n",
            stream.display(),
            fake.display()
        ),
    )?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;

    let store = WorkspaceStores::new().open(&ws).await?;
    let detection =
        HarnessDetectionCache::spawn_warmup(Arc::new(InstalledAt(shim)), CancellationToken::new());
    let adapter = Arc::new(HeadlessHarnessAdapter::new(100));
    let runner = runner(adapter, AgentToolService::default(), detection);
    let events = Arc::clone(store.db().event_store());
    let mut rx = events.subscribe_ephemeral();
    let (run, _cancel) = spawn_run(runner, &store, plan(&ws, "inv_burst", Vec::new())?);

    // Every frame until the one that holds the whole burst (its last line is the total).
    let (mut frames, deadline) = (Vec::new(), Instant::now() + Duration::from_secs(30));
    let last = loop {
        let left = deadline.checked_duration_since(Instant::now());
        let frame = next_frame(&mut rx, "inv_burst", left.unwrap_or_default()).await?;
        let frame = frame.ok_or("no frame with the whole burst")?;
        frames.push(frame.clone());
        if frame.reported_tokens.is_some_and(|t| t.input_tokens >= 300) {
            break frame;
        }
    };
    let first = frames.first().cloned().ok_or("no frame")?;
    // A socket that follows late is sent the last picture last, its time counted on to now and
    // how long the run has been still.
    let (snapshot, _) = events.follow_invocation("inv_burst");
    let catchup = snapshot.ok_or("the stream ended early")?.catchup_events(0);
    let Some(EphemeralPayload::Progress(caught_up)) = catchup.last().map(|e| &e.payload) else {
        return Err("the catch-up does not end with the picture".into());
    };
    assert!(caught_up.elapsed_ms >= last.elapsed_ms && caught_up.quiet_ms.is_some());
    let progress = InvocationProgressEvent {
        elapsed_ms: caught_up.elapsed_ms,
        quiet_ms: caught_up.quiet_ms,
        ..last.clone()
    };
    assert_eq!(caught_up, &progress);
    let result = run.await?;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    while let Ok(event) = rx.try_recv() {
        if let EphemeralPayload::Progress(frame) = event.payload {
            frames.push(frame);
        }
    }
    // Once the invocation has ended no frame follows, and its stream stays closed.
    assert!(events.follow_invocation("inv_burst").0.is_none());
    let late = next_frame(&mut rx, "inv_burst", Duration::from_millis(800)).await?;
    assert_eq!(late, None);

    // A silent start shows its time only: no tokens, nothing reported.
    assert_eq!(first.state, Some(LiveWorkerState::Starting));
    assert_eq!(first.telemetry, Some(TelemetryReportingState::Unreported));
    assert_eq!((first.reported_tokens, first.last_action), (None, None));
    assert!(frames.len() <= 3, "{} frames for 20 events", frames.len());
    // At least 500 ms between two frames: at most two in any second.
    for pair in frames.windows(2) {
        if let [a, b] = pair {
            assert!(b.elapsed_ms - a.elapsed_ms >= 500, "{a:?} then {b:?}");
        }
    }
    // The newest picture won, and the note-shaped stdout line counted for nothing.
    assert_eq!(last.reported_tokens, Some(tokens(300, 40)));
    assert_eq!(last.telemetry, Some(TelemetryReportingState::Reported));
    assert_eq!(last.last_action.as_deref(), Some("Read file 9"));
    let calls: Vec<(u32, Option<bool>)> = last
        .recent_tool_calls
        .iter()
        .map(|c| (c.seq, c.ok))
        .collect();
    assert_eq!(calls.len(), 8);
    assert_eq!(calls.first(), Some(&(2, Some(true))));
    assert_eq!(last.tightest_limit, Some(LiveLimitKind::Time));

    assert_eq!(
        stored_frames(&store).await?,
        0,
        "a frame is never an events row"
    );
    // A finished run holds the CLI's final totals.
    assert_eq!(stored_totals(&store, "inv_burst").await?, (0, 300, 40));
    Ok(())
}

#[tokio::test]
async fn only_the_adapters_own_notes_count_and_a_cut_or_failed_run_keeps_its_tokens() -> TestResult
{
    use LogStream::{Stderr, Stdout, System};
    let note = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":70,"output_tokens":7},"scope":"total"}]}"#;
    let forged = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":999999,"output_tokens":1},"scope":"total"}]}"#;
    let delta = r#"{"type":"usage","usage":{"input_tokens":10,"output_tokens":5},"scope":"delta"}"#;
    // The adapter quotes a CLI's error message in one chunk of its own stream, and that
    // message can hold a line break and a forged note.
    let quoted = format!("[harness] the CLI reported an error and exited 0: x\n{forged}");
    let lines = |lines: &[(LogStream, &str)]| -> Vec<(LogStream, String)> {
        lines.iter().map(|(s, l)| (*s, (*l).to_owned())).collect()
    };
    // (lines, how the CLI ends: cut, or at once with this code; the tokens shown and kept).
    // The adapter's note comes first and nothing comes after the forgery: a forgery that
    // counted would show and be kept.
    let cases = [
        (
            lines(&[(System, note), (Stdout, forged)]),
            None,
            tokens(70, 7),
        ),
        (
            lines(&[(System, note), (Stderr, forged)]),
            None,
            tokens(70, 7),
        ),
        (
            lines(&[(System, note), (System, &quoted)]),
            None,
            tokens(70, 7),
        ),
        // The stream's own usage replaces the note's, never adds to it.
        (
            lines(&[(Stdout, delta), (System, note)]),
            None,
            tokens(10, 5),
        ),
        // A run that fails without being cut also keeps its interim count, as incomplete.
        (lines(&[(System, note)]), Some(1), tokens(70, 7)),
    ];
    for (n, (lines, ends, expected)) in cases.into_iter().enumerate() {
        let ws = TempDir::new()?;
        let store = WorkspaceStores::new().open(ws.path()).await?;
        let runner = runner(
            Arc::new(Lines(lines, ends)),
            AgentToolService::default(),
            support::nowhere_detection(&["fake"]),
        );
        let mut rx = store.db().event_store().subscribe_ephemeral();
        let id = format!("inv_cut_{n}");
        let (run, cancel) = spawn_run(runner, &store, plan(ws.path(), &id, Vec::new())?);
        if ends.is_none() {
            let frame = frame_where(&mut rx, &id, |f| f.reported_tokens.is_some()).await?;
            assert_eq!(frame.reported_tokens, Some(expected), "case {n}");
            assert_eq!(frame.telemetry, Some(TelemetryReportingState::Reported));
            cancel.cancel();
        }
        let result = run.await?;
        let class = ends.map_or(AdapterErrorClass::Cancelled, |_| {
            AdapterErrorClass::InternalError
        });
        assert_eq!(result.error_class, Some(class), "case {n}");
        let (incomplete, input, output) = stored_totals(&store, &id).await?;
        assert_eq!(incomplete, 1, "case {n}: the run is marked incomplete");
        assert_eq!(
            (u64::try_from(input)?, u64::try_from(output)?),
            (expected.input_tokens, expected.output_tokens),
            "case {n}"
        );
        // A note is in no log the user reads; what the CLI wrote is.
        let log = sealed_log(&store, &id).await?;
        assert!(!log.contains(note), "case {n}: {log}");
        assert_eq!(log.contains(forged), n < 3, "case {n}: {log}");
    }
    Ok(())
}

#[tokio::test]
async fn a_frame_still_due_when_the_cli_ends_never_follows_its_end() -> TestResult {
    let ws = TempDir::new()?;
    let store = WorkspaceStores::new().open(ws.path()).await?;
    // One tool call right after the first frame, and the CLI is done: the frame that shows it
    // still waits for its slot when the invocation ends.
    let call = json!({ "type": "tool_call", "name": "Read", "summary": "a" }).to_string();
    let runner = runner(
        Arc::new(Lines(vec![(LogStream::Stdout, call)], Some(0))),
        AgentToolService::default(),
        support::nowhere_detection(&["fake"]),
    );
    let events = Arc::clone(store.db().event_store());
    let mut rx = events.subscribe_ephemeral();
    let (run, _cancel) = spawn_run(runner, &store, plan(ws.path(), "inv_end", Vec::new())?);
    let first = frame_where(&mut rx, "inv_end", |_| true).await?;
    assert_eq!(first.state, Some(LiveWorkerState::Starting));
    let result = run.await?;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    while rx.try_recv().is_ok() {}
    let late = next_frame(&mut rx, "inv_end", Duration::from_millis(800)).await?;
    assert_eq!(late, None, "a frame after the end");
    assert!(
        events.follow_invocation("inv_end").0.is_none(),
        "a late frame opened the ended stream again"
    );
    Ok(())
}

#[tokio::test]
async fn task_progress_over_mcp_updates_the_picture_and_never_sets_a_daemon_state() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let call = |name: &str, arguments: Value| json!({ "name": name, "arguments": arguments });
    let told = json!({
        "state": { "kind": "writing" },
        "last_action": format!("drafted\n{}", "y".repeat(300)),
        "reported_tokens": { "input_tokens": 5, "output_tokens": 2 },
        "model_turns": 3
    });
    let agent = Arc::new(McpAgent {
        router: daemon.router(),
        host: daemon.addr().to_string(),
        calls: vec![
            ("tools/list", json!({})),
            (
                "tools/call",
                call("task_progress", json!({ "state": { "kind": "stuck" } })),
            ),
            ("tools/call", call("task_progress", told)),
            // A question that fails at once: the state before it comes back.
            (
                "tools/call",
                call(
                    "ask_agent",
                    json!({ "agent_id": "peer", "question": "Ready?" }),
                ),
            ),
            (
                "tools/call",
                call("task_progress", json!({ "model_turns": 4 })),
            ),
        ],
        replies: Mutex::new(Vec::new()),
        done: Notify::new(),
    });
    let store = daemon.state().workspaces.open(ws.path()).await?;
    let tools = daemon.state().tool_service.clone();
    let runner = runner(
        Arc::clone(&agent) as Arc<dyn HarnessAdapter>,
        tools,
        support::nowhere_detection(&["fake"]),
    );
    let events = Arc::clone(store.db().event_store());
    let mut rx = events.subscribe_ephemeral();
    let granted = vec![AgentToolName::AskAgent, AgentToolName::GetArtifact];
    let (run, cancel) = spawn_run(runner, &store, plan(ws.path(), "inv_told", granted)?);
    let first = frame_where(&mut rx, "inv_told", |_| true).await?;
    assert_eq!(first.telemetry, Some(TelemetryReportingState::Unreported));
    tokio::time::timeout(Duration::from_secs(60), agent.done.notified()).await?;

    // The last picture the store keeps comes to hold the agent's last report, which it sent
    // after its question had ended.
    let deadline = Instant::now() + Duration::from_secs(20);
    let picture = loop {
        let (snapshot, _) = events.follow_invocation("inv_told");
        let picture = snapshot.and_then(|s| s.progress);
        let reported = picture.as_ref().is_some_and(|p| p.model_turns == Some(4));
        if reported || Instant::now() > deadline {
            break picture.ok_or("no picture kept")?;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    cancel.cancel();
    run.await?;
    assert_eq!(picture.state, Some(LiveWorkerState::Writing), "{picture:?}");
    assert_eq!(picture.reported_tokens, Some(tokens(5, 2)));
    assert_eq!(picture.telemetry, Some(TelemetryReportingState::Reported));
    assert_eq!(picture.model_turns, Some(4));
    let action = picture.last_action.unwrap_or_default();
    assert!(action.starts_with("drafted y") && action.chars().count() == LIVE_LINE_MAX_CHARS);

    let replies = agent.replies.lock().map_or_default(|r| r.clone());
    let [listed, stuck, accepted, _asked, _turns] = replies.as_slice() else {
        return Err(format!("replies: {replies:?}").into());
    };
    let names: Vec<&str> = (listed["result"]["tools"].as_array().into_iter().flatten())
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&TASK_PROGRESS_TOOL_NAME), "{names:?}");
    // `state` is a flat object with a type, which a client that rewrites schemas keeps.
    let state = (listed["result"]["tools"].as_array().into_iter().flatten())
        .find(|t| t["name"] == json!(TASK_PROGRESS_TOOL_NAME))
        .map(|t| t["inputSchema"]["properties"]["state"].clone())
        .ok_or("no task_progress")?;
    assert_eq!(
        (&state["type"], state.get("anyOf")),
        (&json!("object"), None),
        "{state}"
    );
    assert_eq!(
        state["properties"]["kind"]["enum"],
        json!(["thinking", "writing", "tool_call"])
    );
    assert_eq!(stuck["result"]["isError"], json!(true), "{stuck}");
    assert_eq!(accepted["result"]["isError"], json!(false), "{accepted}");
    // Only the question left a tool call row.
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT tool FROM tool_calls WHERE invocation_id = 'inv_told'")
            .fetch_all(store.db().pool())
            .await?;
    assert_eq!(rows, ["ask_agent"]);
    assert_eq!(stored_frames(&store).await?, 0);
    Ok(())
}

/// `GET /api/sessions/{session}/invocations/running` on `daemon`.
async fn running_now(
    daemon: &RunningDaemon,
    session: &str,
) -> TestResult<Vec<LiveRunningInvocation>> {
    let request = Request::builder()
        .uri(format!("/api/sessions/{session}/invocations/running"))
        .header(header::HOST, daemon.addr().to_string())
        .body(Body::empty())?;
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await?;
    if !status.is_success() {
        return Err(format!("{status}: {}", String::from_utf8_lossy(&body)).into());
    }
    Ok(serde_json::from_slice(&body)?)
}

#[tokio::test]
async fn the_running_read_names_a_fake_cli_run_while_it_runs_and_nothing_after_its_end_or_a_restart()
-> TestResult {
    let (tmp, ws) = (TempDir::new()?, TempDir::new()?);
    let config = support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let daemon = support::start_daemon_without_clis(config.clone()).await?;
    let body = json!({ "name": "Live", "description": "", "root_path": ws.path() });
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/projects")
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))?;
    let created = to_bytes(daemon.router().oneshot(request).await?.into_body(), 1 << 20).await?;
    let project: Project = serde_json::from_slice(&created)?;
    // The fake CLI starts, then stays up until it is cancelled.
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let shim = tmp.path().join("fake");
    let script = format!(
        "#!/bin/sh\nnode '{}' --provider fake --no-deliverable\nsleep 30\n",
        fake.display()
    );
    std::fs::write(&shim, script)?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    let detection =
        HarnessDetectionCache::spawn_warmup(Arc::new(InstalledAt(shim)), CancellationToken::new());
    let adapter = Arc::new(HeadlessHarnessAdapter::new(100));
    let runner = runner(adapter, AgentToolService::default(), detection);
    let store = daemon.state().workspaces.open(&project.root_path).await?;
    let mut rx = store.db().event_store().subscribe_ephemeral();
    let (run, cancel) = spawn_run(runner, &store, plan(ws.path(), "inv_now", Vec::new())?);
    frame_where(&mut rx, "inv_now", |_| true).await?;

    let during = running_now(&daemon, "ses_live").await?;
    let [now] = during.as_slice() else {
        return Err(format!("running: {during:?}").into());
    };
    let named = (
        now.invocation_id.as_str(),
        now.node_id.as_str(),
        now.agent_id.as_str(),
    );
    assert_eq!(named, ("inv_now", "node_live", "agt_live"));
    let scope = (
        now.turn_id.as_ref().map(TurnId::as_str),
        now.card_id.as_ref(),
    );
    assert_eq!(scope, (Some("turn_live"), None));
    assert_eq!(now.kind, Some(InvocationKind::Work));
    assert!(now.started_at_utc_ms > 0);
    assert_eq!(running_now(&daemon, "ses_other").await?, []);
    // The read stores nothing: the invocation row is still written only when the run ends.
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invocations")
        .fetch_one(store.db().pool())
        .await?;
    assert_eq!(rows, 0);
    cancel.cancel();
    run.await?;
    assert_eq!(running_now(&daemon, "ses_live").await?, []);

    // A daemon that stopped mid-run leaves a start without its end in the log; the next daemon
    // names nothing.
    let left = SessionEvent::InvocationStarted {
        invocation_id: "inv_left".into(),
        kind: InvocationKind::Work,
        run_id: RunId::new("run_live"),
        node_id: NodeId::new("node_live"),
        agent_id: AgentId::new("agt_live"),
        turn_id: None,
        card_id: None,
        iteration: 1,
        harness_id: HarnessId::new("fake"),
        model: None,
        expected_output: None,
    };
    let left =
        NewEvent::session(SessionId::new("ses_live"), None, left).with_invocation("inv_left");
    store.db().event_store().append(left).await?;
    let before = running_now(&daemon, "ses_live").await?;
    assert_eq!(
        before
            .iter()
            .map(|r| r.invocation_id.as_str())
            .collect::<Vec<_>>(),
        ["inv_left"]
    );
    drop(store);
    daemon.shutdown().await;
    let daemon = support::start_daemon_without_clis(config).await?;
    assert_eq!(running_now(&daemon, "ses_live").await?, []);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_run_that_panics_leaves_no_entry_in_the_running_list() -> TestResult {
    let tmp = TempDir::new()?;
    let store = WorkspaceStores::new().open(tmp.path()).await?;
    let go = Arc::new(Notify::new());
    let adapter = Arc::new(PanicsOnGo(Arc::clone(&go)));
    let detection = support::nowhere_detection(&["fake"]);
    let runner = runner(adapter, AgentToolService::default(), detection);
    let events = Arc::clone(store.db().event_store());
    let (session, mut rx) = (SessionId::new("ses_live"), events.subscribe_ephemeral());
    let (run, _cancel) = spawn_run(runner, &store, plan(tmp.path(), "inv_panic", Vec::new())?);
    frame_where(&mut rx, "inv_panic", |_| true).await?;
    let named: Vec<String> = (events.running_invocations(&session).into_iter())
        .map(|r| r.invocation_id)
        .collect();
    assert_eq!(named, ["inv_panic"]);
    go.notify_one();
    let ended = run.await;
    assert!(
        ended.as_ref().is_err_and(tokio::task::JoinError::is_panic),
        "{ended:?}"
    );
    assert_eq!(events.running_invocations(&session), []);
    Ok(())
}

#[tokio::test]
async fn the_time_ring_counts_the_time_the_run_used_against_its_budget() -> TestResult {
    let tmp = TempDir::new()?;
    let store = WorkspaceStores::new().open(tmp.path()).await?;
    let line = json!({ "type": "text_delta", "text": "Half done." }).to_string();
    let adapter = Arc::new(LineAfter(Duration::from_millis(1_000), line));
    let detection = support::nowhere_detection(&["fake"]);
    let runner = runner(adapter, AgentToolService::default(), detection);
    let mut timed = plan(tmp.path(), "inv_time", Vec::new())?;
    timed.budgets.timeout_secs = std::num::NonZeroU32::new(8).ok_or("not zero")?;
    let mut rx = store.db().event_store().subscribe_ephemeral();
    let (run, cancel) = spawn_run(runner, &store, timed);
    let writing = |f: &InvocationProgressEvent| f.state == Some(LiveWorkerState::Writing);
    let frame = frame_where(&mut rx, "inv_time", writing).await?;
    cancel.cancel();
    run.await?;
    // The line came about a second into an 8 s budget: the ring shows that share, by the run's
    // own clock, as the frame's time does.
    assert_eq!(frame.tightest_limit, Some(LiveLimitKind::Time));
    let ratio = frame
        .tightest_limit_ratio
        .map(LimitRatio::get)
        .ok_or("no ratio")?;
    let (used, elapsed) = (ratio * 8_000.0, f64::from(u32::try_from(frame.elapsed_ms)?));
    // Wide bounds: a loaded machine may send the frame late, and the two clocks start apart by
    // the run's setup (its store writes).
    assert!((900.0..=8_000.0).contains(&used), "{used} ms of 8000");
    assert!(
        (used - elapsed).abs() < 1_500.0,
        "{used} ms used, {elapsed} ms shown"
    );
    Ok(())
}

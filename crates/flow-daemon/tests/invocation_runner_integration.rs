#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The invocation runner over scripted fake adapters: never a real CLI, never a real server.

mod support;

use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    harness::AdapterErrorClass,
    session_runtime::{InvocationKind, InvocationPlan, InvocationResult},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_daemon::{
    AgentToolService, HarnessDetectionCache, InvocationRequest, InvocationRunner, WorkspaceStore,
    WorkspaceStores,
    agent_executor::{InvocationBridge, PlannedNode},
};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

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
    fn build_invocation(&self, inv: &AgentInvocation) -> HarnessCommandLine {
        let resume = inv.resume_session_id.clone().unwrap_or_default();
        HarnessCommandLine {
            program: "fake".into(),
            args: vec![inv.prompt.clone(), resume],
            ..HarnessCommandLine::default()
        }
    }
    fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
        serde_json::from_str(line)
            .map(|e| vec![e])
            .unwrap_or_default()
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

/// What one scripted attempt does after reporting its session and usage.
#[derive(Clone, Copy)]
enum Step {
    /// Writes the expected file and calls `submit_output`.
    Write,
    /// Ends without any output.
    Idle,
    /// Runs until it is cancelled.
    Hang,
    /// Calls 13 tools, one more than a shipped agent's 12 turns.
    Busy,
}

struct Scripted {
    steps: Mutex<VecDeque<Step>>,
    /// Per attempt: the command line's arguments and the ticket's granted tools.
    seen: Mutex<Vec<(Vec<String>, Vec<AgentToolName>)>>,
    /// Per attempt: the program the command line starts.
    programs: Mutex<Vec<String>>,
    tools: AgentToolService,
    stores: WorkspaceStores,
}

#[async_trait]
impl HarnessAdapter for Scripted {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let step = self.steps.lock().map_or(None, |mut s| s.pop_front());
        let ticket = req.tool_access.as_ref().map(|a| a.ticket.clone());
        let ctx = ticket.as_ref().and_then(|t| self.tools.context(t.expose()));
        let grants = ctx.map(|c| c.grants.tools.clone()).unwrap_or_default();
        if let Ok(mut seen) = self.seen.lock() {
            seen.push((req.command_line.args.clone(), grants));
        }
        if let Ok(mut programs) = self.programs.lock() {
            programs.push(req.command_line.program.clone());
        }
        for line in [
            json!({ "type": "session_started", "session_id": "cli-1" }),
            json!({ "type": "usage", "usage": { "input_tokens": 10, "output_tokens": 5 },
                    "scope": "delta", "model": "m1" }),
        ] {
            let bytes = format!("{line}\n").into_bytes();
            let (node_id, stream) = (req.node_id.clone(), LogStream::Stdout);
            let chunk = RawLogChunk {
                node_id,
                stream,
                bytes,
                timestamp_unix_ms: 0,
            };
            let _ = log_tx.send(chunk).await;
        }
        match step {
            Some(Step::Hang) => {
                cancel.cancelled().await;
                return Err(ContractError::Cancelled);
            }
            Some(Step::Write) => {
                tokio::fs::write(req.workdir.join("notes.md"), "# Notes\n").await?;
                if let Some(t) = &ticket {
                    let args = json!({ "output": { "kind": "text", "text": "done" } });
                    let tool = AgentToolName::SubmitOutput;
                    let called = self.tools.call(&self.stores, t.expose(), tool, args).await;
                    called.map_err(|_| ContractError::Other("tool call failed".into()))?;
                }
            }
            Some(Step::Busy) => {
                for n in 0..13 {
                    let call = json!({ "type": "tool_call", "name": "Edit", "summary": format!("call {n}") });
                    let (node_id, stream) = (req.node_id.clone(), LogStream::Stdout);
                    let bytes = format!("{call}\n").into_bytes();
                    let chunk = RawLogChunk {
                        node_id,
                        stream,
                        bytes,
                        timestamp_unix_ms: 0,
                    };
                    let _ = log_tx.send(chunk).await;
                }
            }
            Some(Step::Idle) | None => {}
        }
        Ok(HarnessOutcome {
            exit_code: 0,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            stdout_json: None,
            stdout_text: String::new(),
            captured_files: Vec::new(),
        })
    }
}

/// Steps, expected class, validation passes per attempt, summed input tokens.
type Case = (
    &'static [Step],
    Option<AdapterErrorClass>,
    &'static [bool],
    u64,
);

struct Fx {
    _dirs: (TempDir, TempDir),
    ws: PathBuf,
    scratch: PathBuf,
    store: Arc<WorkspaceStore>,
    adapter: Arc<Scripted>,
    runner: InvocationRunner,
}

async fn fixture(steps: &[Step]) -> TestResult<Fx> {
    let (ws, scratch) = (TempDir::new()?, TempDir::new()?);
    let (stores, tools) = (WorkspaceStores::new(), AgentToolService::default());
    let store = stores.open(ws.path()).await?;
    let adapter = Arc::new(Scripted {
        steps: Mutex::new(steps.iter().copied().collect()),
        seen: Mutex::new(Vec::new()),
        programs: Mutex::new(Vec::new()),
        tools: tools.clone(),
        stores,
    });
    let runner = InvocationRunner {
        environment: Default::default(),
        harnesses: Arc::new(FakeRegistry),
        adapter: Arc::clone(&adapter) as Arc<dyn HarnessAdapter>,
        tools,
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        data_dir: None,
        holds: None,
        detection: Some(support::nowhere_detection(&["fake"])),
    };
    Ok(Fx {
        ws: ws.path().to_path_buf(),
        scratch: scratch.path().to_path_buf(),
        _dirs: (ws, scratch),
        store,
        adapter,
        runner,
    })
}

fn plan(
    fx: &Fx,
    id: &str,
    kind: InvocationKind,
    budgets: serde_json::Value,
) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_test", "name": "Test", "role": "Tester",
        "category": "Cli", "harness_class": "FakeHarness", "provider": "fake", "model": "m1",
        "system_prompt": "", "main_prompt": "",
        "output_contract": { "kind": "text", "expected_files": ["notes.md"] },
        "tools": { "read": true, "edit": true, "shell": true, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
        "budgets": budgets,
    }))?;
    Ok(InvocationPlan {
        invocation_id: id.into(),
        kind,
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("node_1"),
        agent_id: agent.agent_id.clone(),
        iteration: 1,
        session_id: Some(SessionId("ses_1".into())),
        turn_id: Some(TurnId("turn_1".into())),
        card_id: None,
        parent_invocation_id: None,
        conversation_id: None,
        budgets: agent.budgets.clone(),
        invocation: AgentInvocation {
            read_only_dirs: None,
            model: None,
            effort: None,
            system_prompt: String::new(),
            prompt: "Write the notes".into(),
            conversation: ConversationMode::Fresh,
            permissions: agent.tools.clone(),
            working_dir: fx.ws.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: fx.scratch.clone(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            sub_agents: None,
        },
        agent_snapshot: agent,
        prompt: ComposedPromptBundle::default(),
        grants: ToolGrantSet {
            tools: vec![
                AgentToolName::SubmitOutput,
                AgentToolName::AskAgent,
                AgentToolName::GetArtifact,
            ],
            ask_agents: vec!["peer".into()],
            writable_paths: Vec::new(),
        },
        expected_output: (kind == InvocationKind::Work).then_some(OutputKind::Text),
        start_ref: None,
    })
}

async fn run(fx: &Fx, plan: InvocationPlan, cancel: CancellationToken) -> InvocationResult {
    let req = InvocationRequest {
        plan,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel,
        coordinator: None,
    };
    fx.runner.run(&fx.store, req).await
}

fn seen(fx: &Fx) -> Vec<(Vec<String>, Vec<AgentToolName>)> {
    fx.adapter
        .seen
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default()
}

fn budgets(timeout_secs: u32, max_consults: Option<u32>) -> serde_json::Value {
    json!({ "timeout_secs": timeout_secs, "max_turns": null, "max_consults": max_consults })
}

#[tokio::test]
async fn completion_repair_and_exhaustion_are_recorded() -> TestResult {
    let cases: [Case; 3] = [
        (&[Step::Write], None, &[true], 10),
        (&[Step::Idle, Step::Write], None, &[false, true], 20),
        (
            &[Step::Idle, Step::Idle],
            Some(AdapterErrorClass::InvalidOutput),
            &[false, false],
            20,
        ),
    ];
    for (steps, class, passes, input) in cases {
        let fx = fixture(steps).await?;
        let plan = plan(&fx, "inv_1", InvocationKind::Work, budgets(60, None))?;
        let result = run(&fx, plan, CancellationToken::new()).await;
        assert_eq!(result.error_class, class);
        let got: Vec<bool> = result.output_validation.iter().map(|r| r.passed).collect();
        assert_eq!(got, passes);
        assert_eq!(result.cli_session_id.as_deref(), Some("cli-1"));
        let usage: Vec<(&str, u64)> = result
            .usage
            .iter()
            .map(|u| (u.model.as_str(), u.usage.input_tokens))
            .collect();
        assert_eq!(usage, [("m1", input)]);

        let pool = fx.store.db().pool();
        let (succeeded, validation): (i64, String) = sqlx::query_as(
            "SELECT succeeded, output_validation_json FROM invocations WHERE id = 'inv_1'",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(succeeded == 1, class.is_none());
        assert_eq!(
            serde_json::from_str::<Vec<OutputValidationRecord>>(&validation)?.len(),
            passes.len()
        );
        let tokens: i64 = sqlx::query_scalar(
            "SELECT input_tokens FROM invocation_usage WHERE invocation_id = 'inv_1' AND model = 'm1'",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(u64::try_from(tokens)?, input);
        // Its usage record (FTR-USAGE), written with it: no CLI reported a cached count, so it
        // stays NULL ("not reported"), never 0.
        type Usage = (Option<i64>, Option<i64>, Option<i64>, Option<i64>, i64);
        let record: Usage = sqlx::query_as(
            "SELECT input_tokens, output_tokens, cached_tokens, valid_output, limit_hit
             FROM usage_records WHERE invocation_id = 'inv_1'",
        )
        .fetch_one(pool)
        .await?;
        let valid = passes.last().map(|p| i64::from(*p));
        assert_eq!(
            record,
            (
                Some(i64::try_from(input)?),
                Some(i64::try_from(input / 2)?),
                None,
                valid,
                0
            )
        );
        let logs: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM assets WHERE filename = 'inv_1.log'")
                .fetch_one(pool)
                .await?;
        assert_eq!(logs, 1, "the raw log is kept in the CAS");
        let calls = fx.store.db().list_tool_calls("inv_1").await?;
        let writes = steps.iter().filter(|s| matches!(s, Step::Write)).count();
        assert_eq!(calls.len(), writes, "submit_output calls are logged");
        let filter = ArtifactFilter {
            invocation_id: Some("inv_1".into()),
            ..ArtifactFilter::default()
        };
        let artifacts = fx.store.db().list_artifacts(&filter).await?;
        assert_eq!(
            artifacts.len(),
            usize::from(class.is_none()),
            "a passed text file is an artifact"
        );

        let attempts = seen(&fx);
        if let Some((args, _)) = attempts.get(1) {
            assert_eq!(
                args.get(1).map(String::as_str),
                Some("cli-1"),
                "the repair resumes the session"
            );
            assert!(
                args.first().is_some_and(|p| p.contains("contract")),
                "{args:?}"
            );
        }
        let events = fx
            .store
            .db()
            .event_store()
            .replay(&EventFilter::default(), 0, 100)
            .await?;
        // Each state names the invocation, so the UI reads this invocation's record.
        let states: Vec<(NodeRunStatus, Option<&str>)> = events
            .iter()
            .filter_map(|e| match &e.payload {
                EventPayload::Run(RunEvent::NodeStateChanged {
                    status,
                    invocation_id,
                    ..
                }) => Some((*status, invocation_id.as_deref())),
                EventPayload::Run(_) | EventPayload::Session(_) => None,
            })
            .collect();
        assert!(
            states.iter().all(|(_, id)| *id == Some("inv_1")),
            "{states:?}"
        );
        let last_state = states.last().map(|(status, _)| *status);
        let expected = if class.is_none() {
            NodeRunStatus::Succeeded
        } else {
            NodeRunStatus::Failed
        };
        assert_eq!(last_state, Some(expected));
        let usage_events = events
            .iter()
            .filter(|e| {
                matches!(
                    e.payload,
                    EventPayload::Session(SessionEvent::UsageRecorded { .. })
                )
            })
            .count();
        assert_eq!(usage_events, 1);
    }
    Ok(())
}

#[tokio::test]
async fn timeout_and_cancellation_end_the_attempt() -> TestResult {
    let fx = fixture(&[Step::Hang]).await?;
    let result = run(
        &fx,
        plan(&fx, "inv_t", InvocationKind::Work, budgets(1, None))?,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(result.error_class, Some(AdapterErrorClass::Timeout));
    assert_eq!(result.usage_incomplete, Some(true));

    let fx = fixture(&[Step::Hang]).await?;
    let cancel = CancellationToken::new();
    let later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        later.cancel();
    });
    let result = run(
        &fx,
        plan(&fx, "inv_c", InvocationKind::Work, budgets(60, None))?,
        cancel,
    )
    .await;
    assert_eq!(result.error_class, Some(AdapterErrorClass::Cancelled));
    let error_class: Option<String> =
        sqlx::query_scalar("SELECT error_class FROM invocations WHERE id = 'inv_c'")
            .fetch_one(fx.store.db().pool())
            .await?;
    assert_eq!(error_class.as_deref(), Some("cancelled"));
    Ok(())
}

/// The fake CLI detected at `Some(path)`, or not installed.
struct FakeAt(Option<PathBuf>);

#[async_trait]
impl CliProviderDetector for FakeAt {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("fake"),
            installed: self.0.is_some(),
            version: None,
            resolved_path: self.0.clone(),
            login: LoginState::Unknown,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

#[tokio::test]
async fn an_invocation_runs_its_cli_from_the_detected_path_or_not_at_all() -> TestResult {
    let detected = PathBuf::from("/nonexistent/prometheon-test/fake");
    // (detection: none at all, or what it found; kind)
    for (detection, kind) in [
        (Some(Some(detected.clone())), InvocationKind::Consult),
        (Some(None), InvocationKind::Consult),
        (Some(Some(detected.clone())), InvocationKind::Work),
        (None, InvocationKind::Work),
    ] {
        let mut fx = fixture(&[Step::Write]).await?;
        let stop = CancellationToken::new();
        fx.runner.detection = detection.clone().map(|found| {
            HarnessDetectionCache::spawn_warmup(Arc::new(FakeAt(found)), stop.clone())
        });
        let result = run(
            &fx,
            plan(&fx, "inv_where", kind, budgets(60, None))?,
            stop.clone(),
        )
        .await;
        stop.cancel();
        let programs = fx
            .adapter
            .programs
            .lock()
            .map(|p| p.clone())
            .unwrap_or_default();
        match detection.flatten() {
            // Never the bare binary name, which the OS would look up on the daemon's PATH.
            Some(path) => assert_eq!(programs, [path.to_string_lossy()], "{kind:?}"),
            // Not detected, or no detection at all: nothing runs.
            None => {
                assert!(
                    programs.is_empty(),
                    "a CLI detection did not find ran: {programs:?}"
                );
                let class = result.error_class;
                assert_eq!(class, Some(AdapterErrorClass::ProviderNotSupported));
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn consults_are_capped_and_read_only() -> TestResult {
    let fx = fixture(&[Step::Write, Step::Write, Step::Idle]).await?;
    // A consult already made for `inv_cap` uses up its cap of one.
    let mut earlier = plan(&fx, "inv_prev", InvocationKind::Consult, budgets(60, None))?;
    earlier.parent_invocation_id = Some("inv_cap".into());
    let done: InvocationResult = serde_json::from_value(
        json!({ "invocation_id": "inv_prev", "started_at_utc_ms": 0, "duration_ms": 1 }),
    )?;
    fx.store.db().record_invocation(&earlier, &done).await?;

    let none = CancellationToken::new;
    run(
        &fx,
        plan(&fx, "inv_cap", InvocationKind::Work, budgets(60, Some(1)))?,
        none(),
    )
    .await;
    run(
        &fx,
        plan(&fx, "inv_free", InvocationKind::Work, budgets(60, Some(1)))?,
        none(),
    )
    .await;
    let consult = run(
        &fx,
        plan(&fx, "inv_ask", InvocationKind::Consult, budgets(60, None))?,
        none(),
    )
    .await;
    assert_eq!(consult.error_class, None);

    let grants: Vec<Vec<AgentToolName>> = seen(&fx).into_iter().map(|(_, g)| g).collect();
    let (submit, ask, get) = (
        AgentToolName::SubmitOutput,
        AgentToolName::AskAgent,
        AgentToolName::GetArtifact,
    );
    assert_eq!(
        grants,
        [vec![submit, get], vec![submit, ask, get], vec![get]]
    );
    // Only the two work invocations seal a node log: the consult runs under the peer's node.
    let events = fx
        .store
        .db()
        .event_store()
        .replay(&EventFilter::default(), 0, 100)
        .await?;
    let sealed = (events.iter())
        .filter(|e| {
            matches!(
                &e.payload,
                EventPayload::Run(RunEvent::NodeLogSealed { .. })
            )
        })
        .count();
    assert_eq!(sealed, 2);
    Ok(())
}

#[tokio::test]
async fn flow_nodes_are_not_cut_by_the_agents_session_budgets() -> TestResult {
    let shipped = json!({ "timeout_secs": 300, "max_turns": 12, "max_consults": null });
    // A session invocation of the agent stops at its 12 turns...
    let fx = fixture(&[Step::Busy]).await?;
    let session = plan(&fx, "inv_s", InvocationKind::Work, shipped.clone())?;
    let result = run(&fx, session, CancellationToken::new()).await;
    assert_eq!(result.error_class, Some(AdapterErrorClass::Timeout));

    // ...while a flow node of the same agent runs its 13 tool calls to the end.
    let fx = fixture(&[Step::Busy]).await?;
    let snapshot = plan(&fx, "unused", InvocationKind::Work, shipped)?.agent_snapshot;
    let node = PlannedNode {
        snapshot,
        prompt: ComposedPromptBundle::default(),
        consult_system_parts: None,
        grants: ToolGrantSet::default(),
        mcp_servers: Vec::new(),
        sub_agents: None,
        template: None,
    };
    let nodes = BTreeMap::from([(NodeId::new("node_1"), node)]);
    let bridge = InvocationBridge::new(fx.runner.clone(), Arc::clone(&fx.store), nodes);
    let (log_tx, mut log_rx) = mpsc::channel(256);
    let drain = tokio::spawn(async move { while log_rx.recv().await.is_some() {} });
    let req = HarnessRequest {
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("node_1"),
        iteration: 1,
        harness_id: Some(HarnessId::new("fake")),
        command_line: HarnessCommandLine::default(),
        output_globs: Vec::new(),
        workdir: fx.ws.clone(),
        scratch_dir: fx.scratch.clone(),
        log_file: fx.scratch.join("node.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let outcome = bridge
        .execute(req, log_tx, CancellationToken::new())
        .await?;
    drain.await?;
    assert_eq!(outcome.exit_code, 0);
    let pool = fx.store.db().pool();
    let succeeded: i64 = sqlx::query_scalar("SELECT succeeded FROM invocations")
        .fetch_one(pool)
        .await?;
    assert_eq!(succeeded, 1);
    // No tool ticket without grants, and the node's events and log are the coordinator's.
    assert_eq!(seen(&fx), [(Vec::new(), Vec::new())]);
    let events = (fx.store.db().event_store())
        .replay(&EventFilter::default(), 0, 100)
        .await?;
    assert!(events.is_empty(), "{events:?}");
    let logs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM assets")
        .fetch_one(pool)
        .await?;
    assert_eq!(logs, 0);
    Ok(())
}

#[tokio::test]
async fn a_step_set_to_start_another_cli_than_its_agent_runs_is_refused_and_nothing_starts()
-> TestResult {
    let fx = fixture(&[Step::Write]).await?;
    let budgets = json!({ "timeout_secs": 300, "max_turns": 12, "max_consults": null });
    let snapshot = plan(&fx, "unused", InvocationKind::Work, budgets)?.agent_snapshot;
    let node = PlannedNode {
        snapshot,
        prompt: ComposedPromptBundle::default(),
        consult_system_parts: None,
        grants: ToolGrantSet::default(),
        mcp_servers: Vec::new(),
        sub_agents: None,
        template: None,
    };
    let nodes = BTreeMap::from([(NodeId::new("node_1"), node)]);
    let bridge = InvocationBridge::new(fx.runner.clone(), Arc::clone(&fx.store), nodes);
    let (log_tx, _log_rx) = mpsc::channel(256);
    // Made by hand: the bound command is another CLI's than the planned agent's.
    let req = HarnessRequest {
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("node_1"),
        iteration: 1,
        harness_id: Some(HarnessId::new("other")),
        command_line: HarnessCommandLine::default(),
        output_globs: Vec::new(),
        workdir: fx.ws.clone(),
        scratch_dir: fx.scratch.clone(),
        log_file: fx.scratch.join("node.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let refused = bridge.execute(req, log_tx, CancellationToken::new()).await;
    let Err(ContractError::Harness(message)) = refused else {
        return Err("the step was not refused".into());
    };
    let expected = "This step would start other, but its agent runs Fake; it was not started.";
    assert_eq!(message, expected);
    assert!(seen(&fx).is_empty(), "a CLI started");
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invocations")
        .fetch_one(fx.store.db().pool())
        .await?;
    assert_eq!(rows, 0, "an invocation was recorded");
    Ok(())
}

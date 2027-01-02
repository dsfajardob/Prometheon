#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The live loop and stall guard in the invocation runner, over scripted fake adapters (silence
//! on paused time) and a temporary Git repo: never a real CLI. A stuck run warns first, keeps its patch,
//! retries once with a hint, then moves to a fallback (never a judge) or ends as stuck. Silence
//! stops only a harness whose stream shows tool calls when they start; `quiet` (agy-like) does not.
//! A silence stop says so in plain words ("<CLI> printed nothing for N minutes") and reads as a
//! timeout.

mod support;

use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    harness::AdapterErrorClass as Class,
    session_runtime::{
        InvocationKind, InvocationPlan, InvocationResult, StuckDetails, StuckReason,
    },
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_daemon::{
    AgentToolService, InvocationRequest, InvocationRunner, WorkspaceStore, WorkspaceStores,
    agent_executor::{InvocationBridge, PlannedNode},
};
use flow_engine::failure_rules::{FailureSignals, classify_failure};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A harness whose stream lines are `HarnessStreamEvent` JSON.
struct Fake(&'static str);

impl CliHarnessBackend for Fake {
    fn harness_id(&self) -> HarnessId {
        HarnessId::new(self.0)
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
    fn harness_capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            structured_stream: true,
            live_tool_events: self.0 != "quiet",
            ..HarnessCapabilities::default()
        }
    }
    fn build_invocation(&self, inv: &AgentInvocation) -> HarnessCommandLine {
        HarnessCommandLine {
            program: "fake".into(),
            args: vec![inv.prompt.clone()],
            ..HarnessCommandLine::default()
        }
    }
    fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
        serde_json::from_str(line).map_or_default(|e| vec![e])
    }
}

struct Registry;

impl HarnessRegistry for Registry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        let id = ["fake", "alt", "quiet"]
            .into_iter()
            .find(|h| *h == id.as_str())?;
        Some(Arc::new(Fake(id)))
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        Vec::new()
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        let backend = self.get(id)?;
        Some(HarnessDescriptor {
            multi_agent: None,
            harness_id: id.clone(),
            harness_class: "FakeHarness".into(),
            display_name: "Fake".into(),
            binary_name: "fake".into(),
            capabilities: backend.harness_capabilities(),
            commands: Vec::new(),
            models: Vec::new(),
            default_model: None,
            install_hint: None,
            checked_versions: None,
            polling_tools: vec!["wait_*".into()],
        })
    }
}

#[derive(Clone, Copy)]
enum Step {
    /// Leaves a new file, reports usage, then reads the same file until stopped.
    Repeat,
    /// Says nothing until stopped.
    Silent,
    /// Says nothing for 20 minutes, then succeeds.
    SilentThenOk,
    /// Waits on a background process with the same poll, then succeeds.
    Poll,
    /// Repeats a call up to a warning, edits a file, then succeeds.
    Recover,
    Ok,
}

#[derive(Default)]
struct Scripted {
    steps: Mutex<VecDeque<Step>>,
    seen: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl HarnessAdapter for Scripted {
    async fn execute(
        &self,
        req: HarnessRequest,
        log: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let step = self.steps.lock().map_or(None, |mut s| s.pop_front());
        let harness = req.harness_id.map_or_default(|h| h.0);
        let prompt = req.command_line.args.join(" ");
        if let Ok(mut seen) = self.seen.lock() {
            seen.push((harness, prompt));
        }
        let send = |event: serde_json::Value| RawLogChunk {
            node_id: req.node_id.clone(),
            stream: LogStream::Stdout,
            bytes: format!("{event}\n").into_bytes(),
            timestamp_unix_ms: 0,
        };
        match step {
            Some(Step::Repeat) => {
                let _ = std::fs::write(req.workdir.join("dirty.txt"), "stuck work\n");
                let usage = json!({"type": "usage", "scope": "delta",
                    "usage": {"input_tokens": 7, "output_tokens": 3}});
                let _ = log.send(send(usage)).await;
                while !cancel.is_cancelled() {
                    let call = json!({"type": "tool_call", "name": "read", "summary": "a.rs"});
                    let done =
                        json!({"type": "tool_result", "name": "read", "ok": true, "summary": "x"});
                    let _ = log.send(send(call)).await;
                    let _ = log.send(send(done)).await;
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
            Some(Step::Silent) => {
                // Paused time runs the silent minutes at once.
                tokio::time::pause();
                cancel.cancelled().await;
                tokio::time::resume();
            }
            Some(Step::SilentThenOk) => {
                tokio::time::pause();
                tokio::time::sleep(Duration::from_mins(20)).await;
                tokio::time::resume();
            }
            Some(step @ (Step::Poll | Step::Recover)) => {
                let (name, calls) = match step {
                    Step::Poll => ("wait_process", 12),
                    Step::Repeat | Step::Silent | Step::SilentThenOk | Step::Recover | Step::Ok => {
                        ("read", 4)
                    }
                };
                for _ in 0..calls {
                    let call = json!({"type": "tool_call", "name": name, "summary": "build"});
                    let done =
                        json!({"type": "tool_result", "name": name, "ok": true, "summary": "-"});
                    let _ = log.send(send(call)).await;
                    let _ = log.send(send(done)).await;
                }
                let edit = json!({"type": "tool_result", "name": "edit", "ok": true,
                    "summary": "", "call_id": "e1"});
                let _ = log.send(send(edit)).await;
            }
            Some(Step::Ok) | None => {}
        }
        let exit_code = if cancel.is_cancelled() { 137 } else { 0 };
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

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

struct Fx {
    _tmp: TempDir,
    managed: PathBuf,
    start: String,
    store: Arc<WorkspaceStore>,
    adapter: Arc<Scripted>,
    runner: InvocationRunner,
    plan: InvocationPlan,
}

impl Fx {
    /// Runs the plan again as a new invocation whose CLI succeeds.
    async fn again(&self) -> InvocationResult {
        if let Ok(mut steps) = self.adapter.steps.lock() {
            *steps = VecDeque::from([Step::Ok]);
        }
        let mut plan = self.plan.clone();
        plan.invocation_id = "inv_2".into();
        let req = InvocationRequest {
            plan,
            owned_paths: None,
            check_command: None,
            publish_node_events: true,
            cancel: CancellationToken::new(),
            coordinator: None,
        };
        self.runner.run(&self.store, req).await
    }
}

/// Runs `steps` in a managed worktree, the stall stop at 2 minutes, and returns the result.
async fn run(steps: &[Step], judge: bool) -> TestResult<(Fx, InvocationResult)> {
    run_on("fake", steps, judge).await
}

async fn run_on(provider: &str, steps: &[Step], judge: bool) -> TestResult<(Fx, InvocationResult)> {
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws)?;
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "t@example.invalid"],
    ] {
        git(&ws, args)?;
    }
    git(&ws, &["config", "user.name", "T"])?;
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "start"])?;
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data)?;
    std::fs::write(
        data.join("settings.json"),
        r#"{"stall_warn_minutes":1,"stall_stop_minutes":2}"#,
    )?;
    let store = WorkspaceStores::new().open(&ws).await?;
    let (run_id, node_id) = (RunId::new("run_1"), NodeId::new("node_1"));
    let managed = store
        .paths()
        .run_worktree(&run_id, &node_id)
        .ok_or("no path")?;
    let managed_str = managed.to_string_lossy().into_owned();
    git(
        &ws,
        &["worktree", "add", "-q", "--detach", &managed_str, "HEAD"],
    )?;
    let start = git(&ws, &["rev-parse", "HEAD"])?;
    let adapter = Arc::new(Scripted {
        steps: Mutex::new(steps.iter().copied().collect()),
        ..Scripted::default()
    });
    let runner = InvocationRunner {
        environment: Default::default(),
        harnesses: Arc::new(Registry),
        adapter: Arc::clone(&adapter) as Arc<dyn HarnessAdapter>,
        tools: AgentToolService::default(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        data_dir: Some(data),
        holds: None,
        detection: Some(support::nowhere_detection(&["fake", "alt", "quiet"])),
    };
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_test", "name": "Test", "role": "Tester",
        "category": "Cli", "harness_class": "FakeHarness", "provider": provider, "model": "m1",
        "system_prompt": "", "main_prompt": "", "output_contract": { "kind": "any" },
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": true, "capabilities": [],
        "fallbacks": [{ "harness_id": "alt", "model": "a1" }],
        "budgets": { "timeout_secs": 7200 },
    }))?;
    let plan = InvocationPlan {
        invocation_id: "inv_1".into(),
        kind: InvocationKind::Work,
        run_id,
        node_id,
        agent_id: agent.agent_id.clone(),
        iteration: 1,
        session_id: None,
        turn_id: None,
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
            working_dir: managed.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: ws.join(".prometheon"),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            sub_agents: None,
        },
        agent_snapshot: agent,
        prompt: ComposedPromptBundle::default(),
        grants: ToolGrantSet::default(),
        expected_output: judge.then_some(OutputKind::Verdict),
        start_ref: Some(start.clone()),
    };
    let req = InvocationRequest {
        plan: plan.clone(),
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: CancellationToken::new(),
        coordinator: None,
    };
    let result = runner.run(&store, req).await;
    let fx = Fx {
        _tmp: tmp,
        managed,
        start,
        store,
        adapter,
        runner,
        plan,
    };
    Ok((fx, result))
}

fn seen(fx: &Fx) -> Vec<(String, String)> {
    fx.adapter.seen.lock().map_or_default(|s| s.clone())
}

#[tokio::test]
async fn a_stuck_run_warns_keeps_its_patch_and_recovers_with_a_hint() -> TestResult {
    let (fx, result) = run(&[Step::Repeat, Step::Ok], false).await?;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    let seen = seen(&fx);
    assert_eq!(
        seen.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(),
        ["fake", "fake"]
    );
    assert!(!seen[0].1.contains("previous try"));
    assert!(seen[1].1.contains("previous try was stopped") && seen[1].1.contains("read a.rs"));
    let tokens: u64 = result.usage.iter().map(|u| u.usage.total()).sum();
    assert_eq!(tokens, 10, "the stopped try's usage counts");
    let id = result.cut_patch_artifact_id.ok_or("no patch")?;
    let art = fx
        .store
        .db()
        .get_artifact(&id)
        .await?
        .ok_or("artifact missing")?;
    assert!(art.content_text.contains("dirty.txt"));
    assert!(
        !fx.managed.join("dirty.txt").exists(),
        "the worktree went back"
    );
    assert_eq!(git(&fx.managed, &["rev-parse", "HEAD"])?, fx.start);
    let warnings: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE kind = 'run.guard_warning'")
            .fetch_one(fx.store.db().pool())
            .await?;
    assert!(warnings >= 1, "a warning shows before the trip");
    Ok(())
}

#[tokio::test]
async fn stuck_twice_moves_to_a_fallback_unless_judging_and_silence_stops() -> TestResult {
    let cases = [
        (Step::Repeat, false, &["fake", "fake", "alt"][..], None),
        (
            Step::Repeat,
            true,
            &["fake", "fake"][..],
            Some(StuckReason::RepeatedCalls),
        ),
        (
            Step::Silent,
            true,
            &["fake", "fake"][..],
            Some(StuckReason::Silence),
        ),
    ];
    for (step, judge, ran, stuck) in cases {
        let (fx, result) = run(&[step, step, Step::Ok], judge).await?;
        let harnesses: Vec<String> = seen(&fx).into_iter().map(|s| s.0).collect();
        assert_eq!(harnesses, ran);
        assert_eq!(result.error_class, stuck.map(|_| Class::Stuck));
        assert_eq!(result.stuck.as_ref().map(|s| s.reason), stuck);
        let (moved, stored): (Option<String>, Option<String>) =
            sqlx::query_as("SELECT moved_reason, stuck_json FROM invocations WHERE id = 'inv_1'")
                .fetch_one(fx.store.db().pool())
                .await?;
        let stored: Option<StuckDetails> = stored.map(|s| serde_json::from_str(&s)).transpose()?;
        assert_eq!(stored, result.stuck, "the record keeps its stuck details");
        if stuck.is_none() {
            assert_eq!(result.moved_reason, Some(Class::Stuck));
            assert_eq!(moved.as_deref(), Some("stuck"));
            let holds: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM limit_events")
                .fetch_one(fx.store.db().pool())
                .await?;
            assert_eq!(holds, 0, "a stuck move holds no CLI");
            assert_eq!(fx.again().await.error_class, None);
            assert_eq!(seen(&fx).last().map(|s| s.0.as_str()), Some("fake"));
        } else {
            assert_eq!(result.usage_incomplete, Some(true));
        }
        if stuck == Some(StuckReason::Silence) {
            // Said in plain words, and read as running out of time, never as a fault of the app.
            let said = result.error_message.as_deref().unwrap_or_default();
            assert_eq!(
                said,
                "Fake printed nothing for 2 minutes, so it was stopped."
            );
            let error = format!("harness execution failed: {said}");
            let info = classify_failure(&FailureSignals {
                error: Some(&error),
                at_utc_ms: 1,
                ..FailureSignals::default()
            });
            assert_eq!(info.kind, FailureKind::Timeout);
            assert_eq!(info.summary, said);
        }
        if stuck == Some(StuckReason::RepeatedCalls) {
            let details = result.stuck.ok_or("no details")?;
            assert!(!details.repeated_calls.is_empty() && details.patch_artifact_id.is_some());
            assert_eq!(
                details.previous_patch_artifact_ids.len(),
                1,
                "the first try's patch stays reachable"
            );
        }
    }
    Ok(())
}

async fn guard_warnings(fx: &Fx) -> TestResult<Vec<u64>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT payload_json FROM events WHERE kind = 'run.guard_warning' ORDER BY seq",
    )
    .fetch_all(fx.store.db().pool())
    .await?;
    let counts = rows.iter().map(|raw| {
        let v: serde_json::Value = serde_json::from_str(raw)?;
        let count = v.pointer("/event/GuardWarning/count");
        Ok(count
            .and_then(serde_json::Value::as_u64)
            .ok_or("no count")?)
    });
    counts.collect()
}

#[tokio::test]
async fn silence_warns_only_without_live_tool_starts_and_polls_or_progress_never_trip() -> TestResult
{
    // An agy-like harness silent past the stop is never stopped: it only warns.
    let (fx, result) = run_on("quiet", &[Step::SilentThenOk], false).await?;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    assert_eq!(seen(&fx).len(), 1);
    // Repeated polls of a background process (the harness's polling tools) never trip.
    let (fx, result) = run(&[Step::Poll], false).await?;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    assert_eq!(seen(&fx).len(), 1);
    // A warning that ends in progress is withdrawn with `count: 0`.
    let (fx, result) = run(&[Step::Recover], false).await?;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    assert_eq!(guard_warnings(&fx).await?, [4, 0]);
    Ok(())
}

#[tokio::test]
async fn a_stuck_flow_node_ends_stuck_without_an_identical_rerun() -> TestResult {
    let (fx, _) = run(&[Step::Ok], false).await?;
    if let Ok(mut steps) = fx.adapter.steps.lock() {
        *steps = VecDeque::from([Step::Repeat, Step::Ok]);
    }
    let node = PlannedNode {
        snapshot: fx.plan.agent_snapshot.clone(),
        prompt: ComposedPromptBundle::default(),
        consult_system_parts: None,
        grants: ToolGrantSet::default(),
        mcp_servers: Vec::new(),
        sub_agents: None,
        multi_agent: None,
        template: None,
        own_main_prompt: false,
        timeout_secs: None,
    };
    let nodes = BTreeMap::from([(fx.plan.node_id.clone(), node)]);
    let bridge = InvocationBridge::new(fx.runner.clone(), Arc::clone(&fx.store), nodes);
    let (log_tx, mut log_rx) = mpsc::channel(256);
    let drain = tokio::spawn(async move { while log_rx.recv().await.is_some() {} });
    let req = HarnessRequest {
        run_id: fx.plan.run_id.clone(),
        node_id: fx.plan.node_id.clone(),
        iteration: 1,
        harness_id: Some(HarnessId::new("fake")),
        command_line: HarnessCommandLine::default(),
        output_globs: Vec::new(),
        workdir: fx.managed.clone(),
        scratch_dir: fx.plan.invocation.scratch_dir.clone(),
        log_file: fx.plan.invocation.scratch_dir.join("node.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let outcome = bridge
        .execute(req, log_tx, CancellationToken::new())
        .await?;
    drain.await?;
    assert_ne!(outcome.exit_code, 0);
    assert_eq!(
        seen(&fx).len(),
        2,
        "one run before, then the stuck node once"
    );
    let stuck: Option<String> = sqlx::query_scalar(
        "SELECT stuck_json FROM invocations WHERE id <> 'inv_1' ORDER BY rowid DESC LIMIT 1",
    )
    .fetch_one(fx.store.db().pool())
    .await?;
    assert!(stuck.is_some_and(|s| s.contains("repeated_calls")));
    Ok(())
}

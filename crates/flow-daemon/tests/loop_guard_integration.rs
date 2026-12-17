#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The live loop and stall guard in the invocation runner, over scripted fake adapters (silence
//! on paused time) and a temporary Git repo: never a real CLI. A stuck run warns first, keeps its patch,
//! retries once with a hint, then moves to a fallback (never a judge) or ends as stuck.

use std::{
    collections::VecDeque,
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
};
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
        serde_json::from_str(line)
            .map(|e| vec![e])
            .unwrap_or_default()
    }
}

struct Registry;

impl HarnessRegistry for Registry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        let id = ["fake", "alt"].into_iter().find(|h| *h == id.as_str())?;
        Some(Arc::new(Fake(id)))
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        Vec::new()
    }
    fn descriptor(&self, _: &HarnessId) -> Option<HarnessDescriptor> {
        None
    }
}

#[derive(Clone, Copy)]
enum Step {
    /// Leaves a new file, reports usage, then reads the same file until stopped.
    Repeat,
    /// Says nothing until stopped.
    Silent,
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
        let harness = req.harness_id.map(|h| h.0).unwrap_or_default();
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
        };
        self.runner.run(&self.store, req).await
    }
}

/// Runs `steps` in a managed worktree, the stall stop at 2 minutes, and returns the result.
async fn run(steps: &[Step], judge: bool) -> TestResult<(Fx, InvocationResult)> {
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
        harnesses: Arc::new(Registry),
        adapter: Arc::clone(&adapter) as Arc<dyn HarnessAdapter>,
        tools: AgentToolService::default(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        data_dir: Some(data),
        holds: None,
        detection: None,
    };
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_test", "name": "Test", "role": "Tester",
        "category": "Cli", "harness_class": "FakeHarness", "provider": "fake", "model": "m1",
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
    fx.adapter
        .seen
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default()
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
        if stuck == Some(StuckReason::RepeatedCalls) {
            let details = result.stuck.ok_or("no details")?;
            assert!(!details.repeated_calls.is_empty() && details.patch_artifact_id.is_some());
        }
    }
    Ok(())
}

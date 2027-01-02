#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `ask_agent` through the tool service and the consultation service, over a scripted fake
//! adapter: never a real CLI, never a real server.

mod support;

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    session_runtime::{EventPayload, InvocationKind, InvocationPlan, SessionEvent},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_daemon::{
    AgentToolService, ConsultScope, InvocationRequest, InvocationRunner, ScopeGuard, ToolContext,
    WorkspaceStore, WorkspaceStores, agent_executor::PlannedNode, consultations::CANCELLED_MESSAGE,
};
use flow_engine::consultations::ResolvedTalkLine;
use flow_harnesses::ClaudeCodeHarness;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::{Barrier, mpsc};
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
    fn harness_capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            sub_agents: ClaudeCodeHarness.harness_capabilities().sub_agents,
            ..HarnessCapabilities::default()
        }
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
    fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
        serde_json::from_str(line).map_or_else(|_| Vec::new(), |e| vec![e])
    }
    /// What a consult's command line was told: its write tools and its read-only folders, then
    /// the command line a Claude peer would get for the same consult.
    fn build_invocation(&self, inv: &AgentInvocation) -> HarnessCommandLine {
        let p = &inv.permissions;
        let mut args = vec![format!("edit={} shell={}", p.edit, p.shell)];
        args.extend(
            inv.read_only_dirs
                .iter()
                .flatten()
                .map(|d| d.display().to_string()),
        );
        args.extend(ClaudeCodeHarness.build_invocation(inv).args);
        HarnessCommandLine {
            program: "fake".into(),
            args,
            ..HarnessCommandLine::default()
        }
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

#[derive(Clone)]
enum Mode {
    Answer,
    Hang,
    Meet(Arc<Barrier>),
}

/// A consult answers per `mode`; a work invocation (it has a ticket) submits `submit`.
struct Fake {
    mode: Mutex<Mode>,
    running: AtomicUsize,
    /// Each consult's working folder and arguments.
    consults: Mutex<Vec<(PathBuf, Vec<String>)>>,
    submit: Mutex<Value>,
    tools: AgentToolService,
    stores: Arc<WorkspaceStores>,
}

#[async_trait]
impl HarnessAdapter for Fake {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        if let Some(access) = &req.tool_access {
            let args = self.submit.lock().map_or(Value::Null, |v| v.clone());
            let tool = AgentToolName::SubmitOutput;
            let called = self
                .tools
                .call(&self.stores, access.ticket.expose(), tool, args);
            called
                .await
                .map_err(|_| ContractError::Other("tool".into()))?;
        } else {
            self.running.fetch_add(1, Ordering::SeqCst);
            if let Ok(mut seen) = self.consults.lock() {
                seen.push((req.workdir.clone(), req.command_line.args.clone()));
            }
            let mode = self.mode.lock().map_or(Mode::Answer, |m| m.clone());
            match mode {
                Mode::Hang => {
                    cancel.cancelled().await;
                    return Err(ContractError::Cancelled);
                }
                Mode::Meet(barrier) => {
                    barrier.wait().await;
                }
                Mode::Answer => {}
            }
            let line = json!({ "type": "text", "text": format!("answer from {}", req.node_id) });
            let bytes = format!("{line}\n").into_bytes();
            let chunk = RawLogChunk {
                node_id: req.node_id.clone(),
                stream: LogStream::Stdout,
                bytes,
                timestamp_unix_ms: 0,
            };
            let _ = log_tx.send(chunk).await;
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

struct Fx {
    _dirs: (TempDir, TempDir),
    ws: PathBuf,
    scratch: PathBuf,
    store: Arc<WorkspaceStore>,
    fake: Arc<Fake>,
    runner: InvocationRunner,
}

async fn fixture(mode: Mode) -> TestResult<Fx> {
    let (ws, scratch) = (TempDir::new()?, TempDir::new()?);
    let (stores, tools) = (
        Arc::new(WorkspaceStores::new()),
        AgentToolService::default(),
    );
    let store = stores.open(ws.path()).await?;
    let fake = Arc::new(Fake {
        mode: Mutex::new(mode),
        running: AtomicUsize::new(0),
        consults: Mutex::new(Vec::new()),
        submit: Mutex::new(Value::Null),
        tools: tools.clone(),
        stores,
    });
    let runner = InvocationRunner {
        environment: Default::default(),
        harnesses: Arc::new(FakeRegistry),
        adapter: Arc::clone(&fake) as Arc<dyn HarnessAdapter>,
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
        fake,
        runner,
    })
}

fn agent(id: &str) -> TestResult<AgentConfigFile> {
    Ok(serde_json::from_value(json!({
        "schema_version": 1, "agent_id": format!("agt_{id}"), "name": id, "role": "Peer",
        "category": "Cli", "harness_class": "FakeHarness", "provider": "fake", "model": "m1",
        "system_prompt": "", "main_prompt": "Do the main task",
        "output_contract": { "kind": "any" },
        "tools": { "read": true, "edit": true, "shell": true, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
        "budgets": { "timeout_secs": 60 },
    }))?)
}

fn line(peer: &str, max: u32) -> ResolvedTalkLine {
    ResolvedTalkLine {
        line_id: "t_ab".into(),
        step_id: Some(StepId::from("s1")),
        peer: NodeId::new(peer),
        purpose: None,
        max_messages: max,
    }
}

/// Registers the scope of the asking invocation `inv` and issues its ticket.
fn asker(
    fx: &Fx,
    inv: &str,
    chain: &[&str],
    lines: Vec<ResolvedTalkLine>,
    cancel: &CancellationToken,
    max_consults: Option<u32>,
) -> TestResult<(ScopeGuard, RunTicket)> {
    let mut peers = BTreeMap::new();
    for l in &lines {
        let snapshot = agent(l.peer.as_str())?;
        let prompt = ComposedPromptBundle::default();
        peers.insert(
            l.peer.clone(),
            PlannedNode {
                snapshot,
                prompt,
                consult_system_parts: None,
                grants: ToolGrantSet::default(),
                mcp_servers: Vec::new(),
                sub_agents: None,
                multi_agent: None,
                template: None,
                own_main_prompt: false,
                timeout_secs: None,
            },
        );
    }
    let me = chain.last().copied().unwrap_or("a");
    let guard = fx.fake.tools.consultations.register(
        inv,
        ConsultScope {
            chain: chain.iter().map(|c| NodeId::new(*c)).collect(),
            asker_agent_id: AgentId(format!("agt_{me}")),
            lines,
            max_consults,
            peers,
            working_dir: fx.scratch.clone(),
            read_only_dirs: Some(vec![fx.ws.join("ro")]),
            runner: fx.runner.clone(),
            cancel: cancel.clone(),
        },
    );
    let ctx = ToolContext {
        invocation_id: inv.into(),
        run_id: RunId::new("run_1"),
        node_id: NodeId::new(me),
        kind: InvocationKind::Work,
        session_id: Some(SessionId("ses_1".into())),
        turn_id: Some(TurnId("turn_1".into())),
        card_id: None,
        workspace_root: fx.ws.clone(),
        working_dir: fx.ws.clone(),
        asset_worker: None,
        grants: ToolGrantSet {
            tools: vec![AgentToolName::AskAgent],
            ..ToolGrantSet::default()
        },
        output_contract: OutputContract::Any,
    };
    Ok((guard, fx.fake.tools.issue(ctx, Duration::from_secs(60))))
}

/// One `ask_agent` call: whether it was answered, and the answer or the refusal.
async fn ask(
    tools: AgentToolService,
    stores: Arc<WorkspaceStores>,
    t: RunTicket,
    to: &str,
) -> (bool, String) {
    let args = json!({ "agent_id": to, "question": "Is the API stable?" });
    match tools
        .call(&stores, t.expose(), AgentToolName::AskAgent, args)
        .await
    {
        Ok(reply) => {
            let field = if reply.is_error { "reason" } else { "text" };
            let text = reply.payload[field].as_str().unwrap_or_default().to_owned();
            (!reply.is_error, text)
        }
        Err(err) => (false, format!("{err:?}")),
    }
}

fn caller(
    fx: &Fx,
    t: &RunTicket,
    to: &'static str,
) -> impl Future<Output = (bool, String)> + use<> {
    ask(
        fx.fake.tools.clone(),
        Arc::clone(&fx.fake.stores),
        t.clone(),
        to,
    )
}

async fn used(fx: &Fx) -> TestResult<i64> {
    let used = sqlx::query_scalar("SELECT COALESCE(SUM(used), 0) FROM conversations");
    Ok(used.fetch_one(fx.store.db().pool()).await?)
}

const DEADLINE: Duration = Duration::from_secs(20);

#[tokio::test]
async fn mutual_consults_run_concurrently_and_are_recorded() -> TestResult {
    let fx = fixture(Mode::Meet(Arc::new(Barrier::new(2)))).await?;
    let cancel = CancellationToken::new();
    let (_ga, ta) = asker(&fx, "inv_a", &["a"], vec![line("b", 4)], &cancel, None)?;
    let (_gb, tb) = asker(&fx, "inv_b", &["b"], vec![line("a", 4)], &cancel, None)?;
    // Each consult waits for the other one: both must run at the same time.
    let both = async { tokio::join!(caller(&fx, &ta, "b"), caller(&fx, &tb, "agt_a")) };
    let (a, b) = tokio::time::timeout(DEADLINE, both).await?;
    assert_eq!(a, (true, "answer from b".to_owned()));
    assert_eq!(b, (true, "answer from a".to_owned()));
    assert_eq!(used(&fx).await?, 2, "one shared conversation, two messages");
    let mut listed = ConversationsResponse::default();
    let db = fx.store.db();
    db.list_conversations("ses_1", Some("turn_1"), None, &mut listed)
        .await?;
    assert_eq!(listed.conversations.len(), 1);
    assert_eq!(listed.messages.len(), 4, "two questions and two answers");
    let mut none = ConversationsResponse::default();
    db.list_conversations("ses_1", Some("turn_x"), None, &mut none)
        .await?;
    assert!(none.conversations.is_empty());
    // Each consult's own usage record names who asked, though neither asker has finished.
    let askers: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT agent_id, asker_agent_id FROM usage_records
         WHERE consult_target IS NOT NULL ORDER BY agent_id",
    )
    .fetch_all(db.pool())
    .await?;
    let want = [("agt_a", "agt_b"), ("agt_b", "agt_a")];
    let want = want.map(|(t, a)| (t.to_owned(), Some(a.to_owned())));
    assert_eq!(askers, want);
    Ok(())
}

#[tokio::test]
async fn a_consult_runs_read_only_in_the_askers_folder() -> TestResult {
    let fx = fixture(Mode::Answer).await?;
    let cancel = CancellationToken::new();
    let (_g, t) = asker(&fx, "inv_a", &["a"], vec![line("b", 4)], &cancel, None)?;
    let answered = tokio::time::timeout(DEADLINE, caller(&fx, &t, "b")).await?;
    assert!(answered.0, "{answered:?}");
    let seen = fx.fake.consults.lock().map_or_default(|s| s.clone());
    let ro = fx.ws.join("ro").display().to_string();
    let want = ["edit=false shell=false".to_owned(), ro];
    let [(dir, args)] = &seen[..] else {
        return Err(format!("one consult expected: {seen:?}").into());
    };
    assert_eq!((dir, args.get(..2)), (&fx.scratch, Some(&want[..])));
    // A Claude peer that may read starts no sub-agent from a consult: `Task` is not listed.
    let claude = args.get(2..).unwrap_or_default();
    assert!(
        claude
            .windows(2)
            .any(|w| w == ["--tools", "Read,Glob,Grep"]),
        "{claude:?}"
    );
    assert!(!claude.iter().any(|a| a.contains("Task")), "{claude:?}");
    Ok(())
}

#[tokio::test]
async fn fifth_consult_is_refused_at_once_and_cancel_refunds() -> TestResult {
    let fx = fixture(Mode::Hang).await?;
    let cancel = CancellationToken::new();
    let (_g, t) = asker(&fx, "inv_a", &["a"], vec![line("b", 6)], &cancel, None)?;
    let running: Vec<_> = (0..4).map(|_| tokio::spawn(caller(&fx, &t, "b"))).collect();
    let started = async {
        while fx.fake.running.load(Ordering::SeqCst) < 4 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(DEADLINE, started).await?;
    assert_eq!(used(&fx).await?, 4);
    let fifth = tokio::time::timeout(Duration::from_secs(2), caller(&fx, &t, "b")).await?;
    assert!(!fifth.0 && fifth.1.contains("already running"), "{fifth:?}");
    cancel.cancel();
    for handle in running {
        let (answered, reason) = tokio::time::timeout(DEADLINE, handle).await??;
        assert!(!answered);
        assert_eq!(reason, CANCELLED_MESSAGE);
    }
    assert_eq!(
        used(&fx).await?,
        0,
        "every cancelled question gave its message back"
    );
    Ok(())
}

#[tokio::test]
async fn last_slot_goes_to_one_asker_and_limit_is_emitted_once() -> TestResult {
    let fx = fixture(Mode::Answer).await?;
    let cancel = CancellationToken::new();
    let (_g, t) = asker(&fx, "inv_a", &["a"], vec![line("b", 1)], &cancel, None)?;
    let race = async { tokio::join!(caller(&fx, &t, "b"), caller(&fx, &t, "b")) };
    let (x, y) = tokio::time::timeout(DEADLINE, race).await?;
    assert!(x.0 != y.0, "exactly one answer: {x:?} {y:?}");
    let refused = if x.0 { y } else { x };
    assert!(refused.1.contains("no messages left"), "{refused:?}");
    assert_eq!(used(&fx).await?, 1);
    let events = fx.store.db().event_store();
    let all = events.replay(&EventFilter::default(), 0, 1000).await?;
    let limits = all.iter().filter(|e| {
        matches!(
            &e.payload,
            EventPayload::Session(SessionEvent::LimitReached {
                kind: LimitKind::Conversation,
                ..
            })
        )
    });
    assert_eq!(limits.count(), 1);
    Ok(())
}

#[tokio::test]
async fn depth_and_cycle_guards_refuse_before_any_message() -> TestResult {
    let fx = fixture(Mode::Answer).await?;
    let cancel = CancellationToken::new();
    // (invocation, chain, target, refusal)
    let cases: [(&str, &[&str], &'static str, &str); 4] = [
        ("inv_deep", &["x", "y", "a"], "b", "levels deep"),
        ("inv_cycle", &["b", "a"], "b", "already waiting"),
        ("inv_unlisted", &["a"], "c", "You can consult: b."),
        ("inv_none", &[], "b", "No one can be consulted"),
    ];
    for (inv, chain, target, refusal) in cases {
        let (guard, t) = asker(&fx, inv, chain, vec![line("b", 3)], &cancel, None)?;
        if chain.is_empty() {
            drop(guard);
        }
        let (answered, reason) = caller(&fx, &t, target).await;
        assert!(!answered && reason.contains(refusal), "{inv}: {reason}");
    }
    assert_eq!(used(&fx).await?, 0);
    Ok(())
}

#[tokio::test]
async fn parallel_asks_never_pass_max_consults() -> TestResult {
    let fx = fixture(Mode::Answer).await?;
    let cancel = CancellationToken::new();
    let (_g, t) = asker(&fx, "inv_a", &["a"], vec![line("b", 6)], &cancel, Some(1))?;
    let race = async { tokio::join!(caller(&fx, &t, "b"), caller(&fx, &t, "b")) };
    let (x, y) = tokio::time::timeout(DEADLINE, race).await?;
    assert!(x.0 != y.0, "exactly one consult runs: {x:?} {y:?}");
    let refused = if x.0 { y } else { x };
    assert!(refused.1.contains("all 1 consultations"), "{refused:?}");
    assert_eq!(fx.fake.running.load(Ordering::SeqCst), 1);
    assert_eq!(used(&fx).await?, 1);
    Ok(())
}

/// Waits until `n` consults are running.
async fn running(fx: &Fx, n: usize) -> TestResult {
    let started = async {
        while fx.fake.running.load(Ordering::SeqCst) < n {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    Ok(tokio::time::timeout(DEADLINE, started).await?)
}

#[tokio::test]
async fn a_running_consult_is_listed_by_turn_with_both_agents() -> TestResult {
    let fx = fixture(Mode::Hang).await?;
    let cancel = CancellationToken::new();
    let (_g, t) = asker(&fx, "inv_a", &["a"], vec![line("b", 3)], &cancel, None)?;
    let pending = tokio::spawn(caller(&fx, &t, "b"));
    running(&fx, 1).await?;
    let mut listed = ConversationsResponse::default();
    let db = fx.store.db();
    db.list_conversations("ses_1", Some("turn_1"), None, &mut listed)
        .await?;
    let [conversation] = listed.conversations.as_slice() else {
        return Err(format!("one conversation: {listed:?}").into());
    };
    assert_eq!(conversation.from_agent_id, Some(AgentId("agt_a".into())));
    assert_eq!(conversation.to_agent_id, Some(AgentId("agt_b".into())));
    assert_eq!(listed.messages.len(), 1, "the question, before its answer");
    cancel.cancel();
    tokio::time::timeout(DEADLINE, pending).await??;
    Ok(())
}

#[tokio::test]
async fn a_dropped_request_still_refunds_its_cancelled_question() -> TestResult {
    let fx = fixture(Mode::Hang).await?;
    let cancel = CancellationToken::new();
    let (_g, t) = asker(&fx, "inv_a", &["a"], vec![line("b", 3)], &cancel, None)?;
    let pending = tokio::spawn(caller(&fx, &t, "b"));
    running(&fx, 1).await?;
    assert_eq!(used(&fx).await?, 1);
    // The asker's connection goes away: the tool request future is dropped.
    pending.abort();
    let _ = pending.await;
    cancel.cancel();
    let refunded = async {
        while used(&fx).await.unwrap_or(1) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(DEADLINE, refunded).await?;
    Ok(())
}

#[tokio::test]
async fn submitted_decisions_are_kept_in_output_json() -> TestResult {
    let fx = fixture(Mode::Answer).await?;
    let decided = json!([{ "summary": "kept the API" }]);
    for (id, decisions, expect) in [
        ("inv_dec", decided, Some("kept the API")),
        ("inv_empty", json!([]), None),
    ] {
        let submit =
            json!({ "output": { "kind": "text", "text": "done" }, "decisions": decisions });
        if let Ok(mut s) = fx.fake.submit.lock() {
            *s = submit;
        }
        let snapshot = agent("a")?;
        let plan = InvocationPlan {
            invocation_id: id.into(),
            kind: InvocationKind::Work,
            run_id: RunId::new("run_1"),
            node_id: NodeId::new("a"),
            agent_id: snapshot.agent_id.clone(),
            iteration: 1,
            session_id: Some(SessionId("ses_1".into())),
            turn_id: None,
            card_id: None,
            parent_invocation_id: None,
            conversation_id: None,
            budgets: snapshot.budgets.clone(),
            invocation: AgentInvocation {
                read_only_dirs: None,
                model: None,
                effort: None,
                system_prompt: String::new(),
                prompt: "Work".into(),
                conversation: ConversationMode::Fresh,
                permissions: snapshot.tools.clone(),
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
            agent_snapshot: snapshot,
            prompt: ComposedPromptBundle::default(),
            grants: ToolGrantSet {
                tools: vec![AgentToolName::SubmitOutput],
                ..ToolGrantSet::default()
            },
            expected_output: None,
            start_ref: None,
        };
        let req = InvocationRequest {
            plan,
            owned_paths: None,
            check_command: None,
            publish_node_events: true,
            cancel: CancellationToken::new(),
            coordinator: None,
        };
        let result = fx.runner.run(&fx.store, req).await;
        assert_eq!(result.error_class, None, "{:?}", result.error_message);
        let output: Option<String> =
            sqlx::query_scalar("SELECT output_json FROM invocations WHERE id = ?1")
                .bind(id)
                .fetch_one(fx.store.db().pool())
                .await?;
        let output: Value = serde_json::from_str(&output.unwrap_or_default())?;
        assert_eq!(
            output["decisions"][0]["summary"].as_str(),
            expect,
            "{output}"
        );
        assert_eq!(output.get("decisions").is_some(), expect.is_some());
    }
    Ok(())
}

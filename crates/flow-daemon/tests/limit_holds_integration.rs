#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! CLI limit holds over scripted fake probes and adapters, never a real CLI: holds survive a
//! restart, one probe clears them and wakes waiting work, Try now probes at once, and a waiting
//! invocation moves to the model the user picks.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    session_runtime::{InvocationKind, InvocationPlan, LimitHoldSummary},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_daemon::{
    DaemonConfig, DaemonDb, InvocationRequest, InvocationRunner, LimitHoldScheduler, LimitProbe,
    OriginPolicy, ProbeResult, Resume, WorkspaceStore, WorkspaceStores, build_router,
    start_daemon_with_detector,
};
use flow_engine::fallback::{LimitHit, LimitWhy};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Answers from a script (then `Clear`) and counts its probes.
#[derive(Default)]
struct FakeProbe(Mutex<VecDeque<ProbeResult>>, AtomicUsize);

#[async_trait]
impl LimitProbe for FakeProbe {
    async fn probe(&self, _: &HarnessId, _: &WorkspacePaths) -> ProbeResult {
        self.1.fetch_add(1, Ordering::SeqCst);
        let next = self.0.lock().map_or(None, |mut q| q.pop_front());
        next.unwrap_or(ProbeResult::Clear)
    }
}

fn probe(script: &[ProbeResult]) -> Arc<FakeProbe> {
    Arc::new(FakeProbe(
        Mutex::new(script.iter().copied().collect()),
        AtomicUsize::new(0),
    ))
}

/// Hits its quota first, then succeeds; records which harness each run used.
#[derive(Default)]
struct Scripted(AtomicUsize, Mutex<Vec<String>>);

#[async_trait]
impl HarnessAdapter for Scripted {
    async fn execute(
        &self,
        req: HarnessRequest,
        _: mpsc::Sender<RawLogChunk>,
        _: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let quota = self.0.fetch_add(1, Ordering::SeqCst) == 0;
        let harness = req
            .harness_id
            .map(|h| h.as_str().to_owned())
            .unwrap_or_default();
        if let Ok(mut seen) = self.1.lock() {
            seen.push(harness.clone());
        }
        Ok(HarnessOutcome {
            exit_code: i32::from(quota),
            token_usage: TokenUsage::default(),
            quota_status: if quota {
                QuotaStatus::Exhausted {
                    provider: harness,
                    reset_unix_ms: None,
                }
            } else {
                QuotaStatus::Healthy
            },
            stdout_json: None,
            stdout_text: String::new(),
            captured_files: Vec::new(),
        })
    }
}

struct NoDetect;

#[async_trait]
impl CliProviderDetector for NoDetect {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

fn hit(harness: &str, started: i64, at: i64) -> LimitHit {
    let (harness_id, why) = (HarnessId::new(harness), LimitWhy::Quota);
    LimitHit {
        harness_id,
        why,
        reset_at_utc_ms: None,
        started_at_utc_ms: started,
        at_utc_ms: at,
    }
}

async fn active(store: &WorkspaceStore) -> TestResult<i64> {
    let sql = "SELECT COUNT(*) FROM limit_events WHERE active = 1";
    Ok(sqlx::query_scalar(sql).fetch_one(store.db().pool()).await?)
}

async fn eventually(what: &str, mut done: impl AsyncFnMut() -> bool) -> TestResult {
    for _ in 0..100 {
        if done().await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!("timed out waiting for {what}").into())
}

#[tokio::test]
async fn holds_survive_a_restart_and_one_probe_clears_them() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let root = std::fs::canonicalize(ws.path())?;
    let db = DaemonDb::connect(data.path()).await?;
    db.ensure_workspace_registered(&root).await?;
    let (agent_a, agent_b) = (AgentId::new("agt_a"), AgentId::new("agt_b"));

    let workspaces = Arc::new(WorkspaceStores::new());
    let store = workspaces.open(&root).await?;
    let first = LimitHoldScheduler::new(db.clone(), Arc::clone(&workspaces), probe(&[]));
    let now = now_utc_ms();
    first
        .record_hit(&store, &agent_a, hit("fake", now - 10, now))
        .await;
    // Started before the hold was written: the same hit, counted once.
    first
        .record_hit(&store, &agent_b, hit("fake", now - 5, now + 1))
        .await;
    let holds = first.list().await;
    assert_eq!(holds.len(), 1);
    assert_eq!((holds[0].tries, holds[0].affected_agents.len()), (0, 2));
    first.shutdown();
    drop(store);
    workspaces.close_all().await;

    // A new daemon: fresh caches, the same stores. The hold is due shortly.
    let workspaces = Arc::new(WorkspaceStores::new());
    let store = workspaces.open(&root).await?;
    let soon = now_utc_ms() + 300;
    sqlx::query("UPDATE limit_events SET next_try_at_utc_ms = ?1")
        .bind(soon)
        .execute(store.db().pool())
        .await?;
    let fake = probe(&[]);
    let second = LimitHoldScheduler::new(db, Arc::clone(&workspaces), fake.clone());
    second.reload().await;
    second.reload().await;
    let listed = second.list().await;
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].next_try_at_utc_ms, listed[0].tries), (soon, 0));
    let (cancel, fake_id) = (CancellationToken::new(), HarnessId::new("fake"));
    let waiting = second.wait(&store, "inv_wait", &agent_a, &fake_id, &cancel);
    let resumed = tokio::time::timeout(Duration::from_secs(5), waiting).await?;
    assert_eq!(resumed, Some(Resume::Primary));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(fake.1.load(Ordering::SeqCst), 1, "exactly one probe");
    assert_eq!(active(&store).await?, 0);
    assert!(second.list().await.is_empty());
    Ok(())
}

async fn call(
    router: &Router,
    addr: &str,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let builder = Request::builder().method(method).uri(uri);
    let builder = builder
        .header(header::HOST, addr)
        .header(header::ORIGIN, format!("http://{addr}"));
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = router.clone().oneshot(req).await?;
    Ok((
        resp.status(),
        to_bytes(resp.into_body(), 1 << 20).await?.to_vec(),
    ))
}

fn plan(root: &Path) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_held", "name": "Held", "role": "Tester",
        "category": "Cli", "harness_class": "ClaudeCodeHarness", "provider": "ClaudeCode",
        "model": "m1", "system_prompt": "", "main_prompt": "", "output_contract": { "kind": "any" },
        "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
        "budgets": { "timeout_secs": 60 },
    }))?;
    let invocation: AgentInvocation = serde_json::from_value(json!({
        "system_prompt": "", "prompt": "Work", "conversation": { "mode": "fresh" },
        "permissions": agent.tools, "working_dir": root, "extra_dirs": [], "mcp_servers": [],
        "scratch_dir": root.join(".prometheon"),
    }))?;
    Ok(InvocationPlan {
        invocation_id: "inv_held".into(),
        kind: InvocationKind::Work,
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
        invocation,
        agent_snapshot: agent,
        prompt: ComposedPromptBundle::default(),
        grants: ToolGrantSet::default(),
        expected_output: None,
        start_ref: None,
    })
}

#[tokio::test]
async fn try_now_probes_at_once_and_a_waiting_run_moves_to_the_picked_model() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let root = std::fs::canonicalize(ws.path())?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(config, Arc::new(NoDetect)).await?;
    let mut state = daemon.state().clone();
    state.db.ensure_workspace_registered(&root).await?;
    let store = state.workspaces.open(&root).await?;
    let fake = probe(&[ProbeResult::Held {
        reset_at_utc_ms: None,
    }]);
    let holds = LimitHoldScheduler::new(
        state.db.clone(),
        Arc::clone(&state.workspaces),
        fake.clone(),
    );
    state.limit_holds = holds.clone();
    let addr = daemon.addr().to_string();
    let router = build_router(state.clone(), None, OriginPolicy::new(daemon.addr(), &[]));

    // A run whose CLI hits its quota and has nowhere to move waits for it.
    let adapter = Arc::new(Scripted::default());
    let runner = InvocationRunner {
        harnesses: Arc::clone(&state.harness_registry),
        adapter: adapter.clone(),
        tools: state.tool_service.clone(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        holds: Some(holds.clone()),
    };
    let req = InvocationRequest {
        plan: plan(&root)?,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: CancellationToken::new(),
    };
    let (run_store, run_runner) = (Arc::clone(&store), runner.clone());
    let run = tokio::spawn(async move { run_runner.run(&run_store, req).await });
    eventually("the run to wait", async || {
        let listed = holds.list().await;
        listed.first().is_some_and(|h| h.waiting.len() == 1)
    })
    .await?;
    let (status, body) = call(&router, &addr, Method::GET, "/api/limits", None).await?;
    let listed: Vec<LimitHoldSummary> = serde_json::from_slice(&body)?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed[0].harness_id, HarnessId::new("ClaudeCode"));
    assert_eq!(listed[0].affected_agents, [AgentId::new("agt_held")]);
    assert_eq!(listed[0].waiting[0].invocation_id, "inv_held");
    assert!(listed[0].retry_in_ms > 0);

    // Try now: the CLI is still held, so it backs off; then it clears.
    let try_now = "/api/limits/ClaudeCode/try-now";
    let (status, body) = call(&router, &addr, Method::POST, try_now, None).await?;
    let listed: Vec<LimitHoldSummary> = serde_json::from_slice(&body)?;
    assert_eq!((status, listed[0].tries), (StatusCode::OK, 1));
    assert_eq!(fake.1.load(Ordering::SeqCst), 1);

    // The user moves the waiting run to another model; a flag-like model is refused.
    let switch = "/api/invocations/inv_held/switch-model";
    let bad = json!({ "harness_id": "Codex", "model": "-x" });
    let (status, _) = call(&router, &addr, Method::POST, switch, Some(bad)).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let pick = json!({ "harness_id": "Codex", "model": "m2" });
    let (status, _) = call(&router, &addr, Method::POST, switch, Some(pick.clone())).await?;
    assert_eq!(status, StatusCode::ACCEPTED);
    let result = tokio::time::timeout(Duration::from_secs(10), run).await??;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    let seen = adapter.1.lock().map(|s| s.clone()).unwrap_or_default();
    assert_eq!(seen, ["ClaudeCode", "Codex"]);
    let (status, _) = call(&router, &addr, Method::POST, switch, Some(pick)).await?;
    assert_eq!(status, StatusCode::NOT_FOUND, "no longer waiting");
    assert_eq!(
        holds.list().await[0].moved_agents,
        [AgentId::new("agt_held")]
    );

    let (status, body) = call(&router, &addr, Method::POST, try_now, None).await?;
    assert_eq!(
        (status, body.as_slice()),
        (StatusCode::OK, b"[]".as_slice())
    );
    assert_eq!(
        (fake.1.load(Ordering::SeqCst), active(&store).await?),
        (2, 0)
    );
    daemon.shutdown().await;
    Ok(())
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! CLI limit holds over scripted fake probes and adapters, never a real CLI: holds survive a
//! restart, one probe clears them and wakes waiting work, Try now probes at once, and a waiting
//! invocation moves to the model the user picks (and says so), a reported reset sets the next
//! try, a cancelled wait ends as cancelled, a dropped Try now never blocks later probes, the probe
//! runs read-only, and typed fallbacks are checked when an agent is saved.

mod support;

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
    harness::AdapterErrorClass,
    session_runtime::{InvocationKind, InvocationPlan, LimitHoldSummary},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_daemon::{
    DaemonConfig, DaemonDb, InvocationRequest, InvocationRunner, OriginPolicy, WorkspaceStore,
    WorkspaceStores, build_router,
    limit_holds::{AdapterProbe, LimitHoldScheduler, LimitProbe, ProbeResult, Resume},
    start_daemon_with_detector,
};
use flow_engine::fallback::LimitWhy;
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

/// Hits its quota first (saying it resets at `.2`), then succeeds; records which harness each
/// run used and its command line's arguments (`.3`).
#[derive(Default)]
struct Scripted(
    AtomicUsize,
    Mutex<Vec<String>>,
    Option<u64>,
    Mutex<Vec<Vec<String>>>,
);

#[async_trait]
impl HarnessAdapter for Scripted {
    async fn execute(
        &self,
        req: HarnessRequest,
        _: mpsc::Sender<RawLogChunk>,
        _: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let quota = self.0.fetch_add(1, Ordering::SeqCst) == 0;
        let harness = req.harness_id.map_or_default(|h| h.as_str().to_owned());
        if let Ok(mut seen) = self.1.lock() {
            seen.push(harness.clone());
        }
        if let Ok(mut args) = self.3.lock() {
            args.push(req.command_line.args);
        }
        Ok(HarnessOutcome {
            exit_code: i32::from(quota),
            token_usage: TokenUsage::default(),
            quota_status: if quota {
                QuotaStatus::Exhausted {
                    provider: harness,
                    reset_unix_ms: self.2,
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

/// Codex installed at `.0`.
struct CodexAt(PathBuf);

#[async_trait]
impl CliProviderDetector for CodexAt {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Codex"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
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
    let fake_id = HarnessId::new("fake");

    let workspaces = Arc::new(WorkspaceStores::new());
    let store = workspaces.open(&root).await?;
    let first = LimitHoldScheduler::new(db.clone(), Arc::clone(&workspaces), probe(&[]));
    let now = now_utc_ms();
    first
        .record_hit(&store, &agent_a, &fake_id, LimitWhy::Quota, now - 10, None)
        .await;
    // Started before the hold was written: the same hit, counted once.
    first
        .record_hit(&store, &agent_b, &fake_id, LimitWhy::Quota, now - 5, None)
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
    let second =
        LimitHoldScheduler::new(db, Arc::clone(&workspaces), Arc::<FakeProbe>::clone(&fake));
    second.reload().await;
    second.reload().await;
    // Start-up evicts the stores it read; open the workspace again as a run would.
    let store = workspaces.open(&root).await?;
    let listed = second.list().await;
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].next_try_at_utc_ms, listed[0].tries), (soon, 0));
    let cancel = CancellationToken::new();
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
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(NoDetect)).await?;
    let mut state = daemon.state().clone();
    state.db.ensure_workspace_registered(&root).await?;
    let store = state.workspaces.open(&root).await?;
    let fake = probe(&[ProbeResult::Held {
        reset_at_utc_ms: None,
    }]);
    let holds = LimitHoldScheduler::new(
        state.db.clone(),
        Arc::clone(&state.workspaces),
        Arc::<FakeProbe>::clone(&fake),
    );
    state.limit_holds = holds.clone();
    let addr = daemon.addr().to_string();
    let router = build_router(state.clone(), None, OriginPolicy::new(daemon.addr(), &[]));

    // A run whose CLI hits its quota and has nowhere to move waits for it.
    let adapter = Arc::new(Scripted::default());
    let runner = InvocationRunner {
        environment: Arc::clone(&state.environment),
        harnesses: Arc::clone(&state.harness_registry),
        adapter: Arc::<Scripted>::clone(&adapter),
        tools: state.tool_service.clone(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        holds: Some(holds.clone()),
        detection: Some(support::nowhere_detection(&[
            "ClaudeCode",
            "Codex",
            "Hermes",
            "fake",
        ])),
        data_dir: None,
    };
    let req = InvocationRequest {
        plan: plan(&root)?,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: CancellationToken::new(),
        coordinator: None,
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
    assert_eq!(result.meant_harness_id, Some(HarnessId::new("ClaudeCode")));
    assert_eq!(result.meant_model.as_deref(), Some("m1"));
    assert_eq!(result.moved_reason, Some(AdapterErrorClass::RateLimit));
    let seen = adapter.1.lock().map_or_default(|s| s.clone());
    assert_eq!(seen, ["ClaudeCode", "Codex"]);
    // The stored record says where it moved: the node badge reads it.
    let (status, body) = call(
        &router,
        &addr,
        Method::GET,
        "/api/invocations/inv_held",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let record: serde_json::Value = serde_json::from_slice(&body)?;
    assert_eq!(
        record.pointer("/moved/model").and_then(|m| m.as_str()),
        Some("m2"),
        "{record}"
    );
    assert_eq!(record.pointer("/moved/meant_model"), Some(&json!("m1")));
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

/// Holds its first probe until released, answering `Held`; then `Clear`. Counts its probes.
#[derive(Default)]
struct GateProbe(tokio::sync::Notify, AtomicUsize);

#[async_trait]
impl LimitProbe for GateProbe {
    async fn probe(&self, _: &HarnessId, _: &WorkspacePaths) -> ProbeResult {
        if self.1.fetch_add(1, Ordering::SeqCst) == 0 {
            self.0.notified().await;
            return ProbeResult::Held {
                reset_at_utc_ms: None,
            };
        }
        ProbeResult::Clear
    }
}

#[tokio::test]
async fn a_dropped_try_now_never_blocks_later_probes() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let root = std::fs::canonicalize(ws.path())?;
    let db = DaemonDb::connect(data.path()).await?;
    db.ensure_workspace_registered(&root).await?;
    let workspaces = Arc::new(WorkspaceStores::new());
    let store = workspaces.open(&root).await?;
    let gate = Arc::new(GateProbe::default());
    let holds =
        LimitHoldScheduler::new(db, Arc::clone(&workspaces), Arc::<GateProbe>::clone(&gate));
    let fake_id = HarnessId::new("fake");
    let agent = AgentId::new("agt_a");
    let started = now_utc_ms();
    holds
        .record_hit(&store, &agent, &fake_id, LimitWhy::Quota, started, None)
        .await;

    // The page that asked to try now goes away while the probe runs.
    let (me, id) = (holds.clone(), fake_id.clone());
    let request = tokio::spawn(async move { me.try_now(&id).await });
    eventually("the first probe", async || {
        gate.1.load(Ordering::SeqCst) == 1
    })
    .await?;
    request.abort();
    drop(request.await);
    gate.0.notify_one();
    eventually("a later probe", async || {
        holds.try_now(&fake_id).await;
        gate.1.load(Ordering::SeqCst) >= 2
    })
    .await?;
    assert_eq!(active(&store).await?, 0);
    holds.shutdown();
    Ok(())
}

#[tokio::test]
async fn a_reported_reset_sets_the_next_try_and_a_cancelled_wait_is_cancelled() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let root = std::fs::canonicalize(ws.path())?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(NoDetect)).await?;
    let state = daemon.state().clone();
    state.db.ensure_workspace_registered(&root).await?;
    let store = state.workspaces.open(&root).await?;
    let holds =
        LimitHoldScheduler::new(state.db.clone(), Arc::clone(&state.workspaces), probe(&[]));
    let reset = now_utc_ms() + 2 * 60 * 60 * 1000;
    let adapter = Arc::new(Scripted(
        AtomicUsize::new(0),
        Mutex::default(),
        Some(u64::try_from(reset)?),
        Mutex::default(),
    ));
    let runner = InvocationRunner {
        environment: Arc::clone(&state.environment),
        harnesses: Arc::clone(&state.harness_registry),
        adapter: Arc::<Scripted>::clone(&adapter),
        tools: state.tool_service.clone(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        holds: Some(holds.clone()),
        detection: Some(support::nowhere_detection(&[
            "ClaudeCode",
            "Codex",
            "Hermes",
            "fake",
        ])),
        data_dir: None,
    };
    let cancel = CancellationToken::new();
    let req = InvocationRequest {
        plan: plan(&root)?,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: cancel.clone(),
        coordinator: None,
    };
    let run_store = Arc::clone(&store);
    let run = tokio::spawn(async move { runner.run(&run_store, req).await });
    eventually("the run to wait", async || {
        let listed = holds.list().await;
        listed.first().is_some_and(|h| h.waiting.len() == 1)
    })
    .await?;
    let listed = holds.list().await;
    assert_eq!(listed[0].reset_at_utc_ms, Some(reset));
    assert_eq!(listed[0].next_try_at_utc_ms, reset + 60_000);

    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(10), run).await??;
    assert_eq!(
        result.error_class,
        Some(AdapterErrorClass::Cancelled),
        "{:?}",
        result.error_message
    );
    assert!(holds.list().await[0].waiting.is_empty());
    holds.shutdown();
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_probe_runs_read_only_and_typed_fallbacks_are_checked_on_save() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let root = std::fs::canonicalize(ws.path())?;
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    // Codex detected at a path the scripted adapter never starts.
    let detector = Arc::new(CodexAt(PathBuf::from("/nonexistent/prometheon-test/codex")));
    let daemon = start_daemon_with_detector(support::accepted(config), detector).await?;
    let state = daemon.state().clone();

    let adapter = Arc::new(Scripted::default());
    let probe = AdapterProbe {
        environment: Arc::clone(&state.environment),
        harnesses: Arc::clone(&state.harness_registry),
        adapter: Arc::<Scripted>::clone(&adapter),
        detection: state.detection_cache.clone(),
        loose_clis: state.emergency_stop.loose_clis(),
    };
    let held = probe
        .probe(&HarnessId::new("Codex"), &WorkspacePaths::of(&root))
        .await;
    assert!(matches!(held, ProbeResult::Held { .. }));
    let args = adapter.3.lock().map_or_default(|a| a.concat());
    let read_only = ["--sandbox".to_owned(), "read-only".to_owned()];
    assert!(args.windows(2).any(|w| w == read_only), "{args:?}");

    let addr = daemon.addr().to_string();
    let router = build_router(state, None, OriginPolicy::new(daemon.addr(), &[]));
    let agent = |fallback: serde_json::Value| {
        json!({
            "name": "Fb", "role": "Engineer",
            "runtime": {
                "runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default",
                "effort": null, "system_prompt": "", "main_prompt": "ok",
                "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] }
            },
            "output_contract": { "kind": "any" }, "budgets": { "timeout_secs": 30 },
            "ui_meta": {
                "category": "Dev", "archived": false, "icon_glyph": null, "icon_color": null,
                "stop_on_repeat": true, "fallback_models": [],
                "fallback_when_judging": false, "quota_windows": [], "fallbacks": [fallback]
            }
        })
    };
    for (fallback, field) in [
        (
            json!({ "harness_id": "Codex", "model": "-x" }),
            "ui_meta.fallbacks[0].model",
        ),
        (
            json!({ "harness_id": "Codex", "model": "m", "effort": "high extra" }),
            "ui_meta.fallbacks[0].effort",
        ),
        (
            json!({ "harness_id": "nope", "model": "m" }),
            "ui_meta.fallbacks[0]",
        ),
    ] {
        let body = Some(agent(fallback));
        let (status, body) = call(&router, &addr, Method::POST, "/api/agents", body).await?;
        let body = String::from_utf8_lossy(&body);
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(body.contains(&format!("\"{field}\"")), "{field}: {body}");
    }
    daemon.shutdown().await;
    Ok(())
}

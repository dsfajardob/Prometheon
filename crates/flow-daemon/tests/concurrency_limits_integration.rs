#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! FTR-QUEUE: the daemon-wide pool under a cap of 2, behind a run's gated harness, and its
//! live settings route.

mod support;

use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    CliProviderDetector, ContractResult, EventPayload, EventStore, HarnessAdapter,
    HarnessDetection, HarnessId, HarnessOutcome, HarnessRequest, NodeId, RawLogChunk, RunId,
    SessionId,
    session_runtime::{ConcurrencySettings, ExecutionLane, PermitBypassReason, SessionEvent},
    traits::{ExecutionPermit, ExecutionPermitPool, ExecutionPermitRequest},
};
use flow_daemon::{
    DaemonConfig, WorkspaceDb, concurrency_pool::GlobalConcurrencyPool, start_daemon_with_detector,
};
use flow_engine::coordinator::{NodePermitFacts, PermitGatedHarness};
use serde_json::{Value, json};
use tokio::{sync::mpsc, time::sleep};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const TICK: Duration = Duration::from_millis(40);

fn cap(global: u32) -> ConcurrencySettings {
    ConcurrencySettings {
        global_max_workers: NonZeroU32::new(global).unwrap_or(NonZeroU32::MIN),
        ..ConcurrencySettings::default()
    }
}

fn ask(session: &str, node: &str, lane: ExecutionLane) -> ExecutionPermitRequest {
    ExecutionPermitRequest {
        run_id: RunId::new(format!("run-{session}")),
        node_id: NodeId::new(node),
        session_id: Some(SessionId::new(session)),
        top_session_id: None,
        harness_id: HarnessId::new("Fake"),
        local_model: false,
        lane,
        bypass: None,
    }
}

async fn take(
    pool: &GlobalConcurrencyPool,
    req: ExecutionPermitRequest,
) -> ContractResult<ExecutionPermit> {
    tokio::time::timeout(Duration::from_secs(5), pool.acquire(req))
        .await
        .map_err(|_| flow_contracts::ContractError::Other("no place in time".to_owned()))?
}

/// No CLI is installed: the daemon probes nothing.
struct NoClis;

#[async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

/// Records when its "process" starts and runs it for one tick.
struct Fake(Arc<Mutex<Vec<NodeId>>>);

#[async_trait]
impl HarnessAdapter for Fake {
    async fn execute(
        &self,
        req: HarnessRequest,
        _log: mpsc::Sender<RawLogChunk>,
        _cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        self.0
            .lock()
            .map_err(|e| flow_contracts::ContractError::Other(e.to_string()))?
            .push(req.node_id);
        sleep(TICK).await;
        Ok(HarnessOutcome {
            exit_code: 0,
            token_usage: Default::default(),
            quota_status: Default::default(),
            stdout_json: None,
            stdout_text: String::new(),
            captured_files: Vec::new(),
        })
    }
}

#[tokio::test]
async fn cap_two_is_fair_lets_judges_first_never_blocks_consults_and_keeps_waits_out() -> TestResult
{
    let dir = tempfile::tempdir()?;
    let db = WorkspaceDb::connect(&dir.path().join("store.db")).await?;
    let mut live = db.event_store().subscribe();
    let pool = Arc::new(GlobalConcurrencyPool::new(cap(2)));
    let events = Arc::clone(db.event_store()) as Arc<dyn EventStore>;
    let _a = pool.watch_run(
        RunId::new("run-a"),
        SessionId::new("a"),
        Arc::clone(&events),
    );
    let _b = pool.watch_run(RunId::new("run-b"), SessionId::new("b"), events);

    // Session a fills both places and queues two more; b queues one, then a judge.
    let a1 = take(&pool, ask("a", "a1", ExecutionLane::Normal)).await?;
    let a2 = take(&pool, ask("a", "a2", ExecutionLane::Normal)).await?;
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut waiting = Vec::new();
    for (session, node, lane) in [
        ("a", "a3", ExecutionLane::Normal),
        ("a", "a4", ExecutionLane::Normal),
        ("b", "b1", ExecutionLane::Normal),
        ("b", "judge", ExecutionLane::Judge),
    ] {
        let (pool, order) = (Arc::clone(&pool), Arc::clone(&order));
        waiting.push(tokio::spawn(async move {
            let permit = take(&pool, ask(session, node, lane)).await?;
            order
                .lock()
                .map_err(|e| flow_contracts::ContractError::Other(e.to_string()))?
                .push(node);
            ContractResult::Ok(permit.waited())
        }));
        sleep(Duration::from_millis(5)).await;
    }

    // A consultation runs inside its asker's place: it never waits, even with the cap full.
    let mut consult = ask("b", "peer", ExecutionLane::Normal);
    consult.bypass = Some(PermitBypassReason::Consultation);
    let consulted = take(&pool, consult).await?;
    assert_eq!(consulted.bypass(), Some(PermitBypassReason::Consultation));

    sleep(TICK).await;
    drop(a1);
    for task in waiting {
        assert!(
            task.await?? >= TICK,
            "the time in line is the permit's, not the work's"
        );
    }
    drop(a2);
    let admitted = order.lock().map_err(|e| e.to_string())?.clone();
    assert_eq!(
        admitted,
        ["judge", "a3", "b1", "a4"],
        "judge first, then turn by turn"
    );

    // The wait is stored for the timeline: a queue place, then the admission with its wait.
    // The pool stores its events in the background: read them until a4's admission is stored.
    let (mut placed, mut waited) = (false, None);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while waited.is_none() {
        let stored = match tokio::time::timeout_at(deadline, live.recv()).await {
            Ok(Ok(stored)) => stored,
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(err)) => return Err(err.into()),
            Err(_) => break,
        };
        match stored.payload {
            EventPayload::Session(SessionEvent::NodeQueueUpdated { .. }) => placed = true,
            EventPayload::Session(SessionEvent::NodeQueueAdmitted {
                node_id, waited_ms, ..
            }) if node_id.as_str() == "a4" => waited = Some(waited_ms),
            EventPayload::Session(_) | EventPayload::Run(_) => {}
        }
    }
    let waited = waited.ok_or("a4's admission was never stored")?;
    assert!(
        placed && waited >= 40,
        "queue events stored, waited {waited} ms"
    );

    // Behind the gated harness the process starts only once it has its place, and a trial
    // run never waits at all.
    let started = Arc::new(Mutex::new(Vec::new()));
    for (bypass, expect_wait) in [(None, true), (Some(PermitBypassReason::Trial), false)] {
        let holder = take(&pool, ask("c", "c1", ExecutionLane::Normal)).await?;
        let other = take(&pool, ask("c", "c2", ExecutionLane::Normal)).await?;
        let gated = PermitGatedHarness {
            inner: Arc::new(Fake(Arc::clone(&started))),
            pool: Arc::clone(&pool) as Arc<dyn ExecutionPermitPool>,
            session_id: Some(SessionId::new("d")),
            top_session_id: None,
            bypass,
            nodes: BTreeMap::from([(NodeId::new("d1"), NodePermitFacts::default())]),
            waits: Arc::default(),
        };
        let req = HarnessRequest {
            run_id: RunId::new("run-d"),
            node_id: NodeId::new("d1"),
            iteration: 1,
            harness_id: Some(HarnessId::new("Fake")),
            command_line: Default::default(),
            output_globs: Vec::new(),
            workdir: dir.path().to_path_buf(),
            scratch_dir: dir.path().to_path_buf(),
            log_file: dir.path().join("log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (tx, _rx) = mpsc::channel(8);
        let run =
            tokio::spawn(async move { gated.execute(req, tx, CancellationToken::new()).await });
        sleep(TICK).await;
        let ran = started.lock().map_err(|e| e.to_string())?.len();
        assert_eq!(ran == 0, expect_wait, "bypass {bypass:?}");
        drop((holder, other));
        run.await??;
        started.lock().map_err(|e| e.to_string())?.clear();
    }
    Ok(())
}

async fn send(
    daemon: &flow_daemon::RunningDaemon,
    method: Method,
    body: Option<Value>,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    send_to(daemon, "/api/settings/concurrency", method, body).await
}

async fn send_to(
    daemon: &flow_daemon::RunningDaemon,
    uri: &str,
    method: Method,
    body: Option<Value>,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))?;
    let resp = daemon.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await?;
    Ok((status, serde_json::from_slice(&bytes)?))
}

#[tokio::test]
async fn patching_the_caps_saves_them_and_wakes_waiters_at_once() -> TestResult {
    let dir = tempfile::tempdir()?;
    let config = DaemonConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(NoClis)).await?;
    let (status, _) = send(
        &daemon,
        Method::PATCH,
        Some(json!({ "global_max_workers": 1 })),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let pool = Arc::clone(&daemon.state().concurrency);
    let held = take(&pool, ask("a", "a1", ExecutionLane::Normal)).await?;
    let next =
        tokio::spawn(async move { take(&pool, ask("b", "b1", ExecutionLane::Normal)).await });
    sleep(TICK).await;
    assert!(!next.is_finished(), "one place, already taken");

    let (status, body) = send(
        &daemon,
        Method::PATCH,
        Some(json!({ "global_max_workers": 2 })),
    )
    .await?;
    assert_eq!(
        (status, body["global_max_workers"].clone()),
        (StatusCode::OK, json!(2))
    );
    let woken = tokio::time::timeout(Duration::from_secs(1), next).await???;
    assert_eq!(woken.lane(), ExecutionLane::Normal);
    drop((held, woken));

    let (status, body) = send(&daemon, Method::GET, None).await?;
    assert_eq!(
        (status, body["global_max_workers"].clone()),
        (StatusCode::OK, json!(2))
    );
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("settings.json"))?)?;
    assert_eq!(saved["concurrency"]["global_max_workers"], json!(2));
    let (status, _) = send(&daemon, Method::PATCH, Some(json!({ "global_max": 2 }))).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_general_settings_route_applies_new_caps_at_once_and_writes_never_lose_one()
-> TestResult {
    let dir = tempfile::tempdir()?;
    let config = DaemonConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(NoClis)).await?;
    let caps = json!({ "concurrency": { "global_max_workers": 1 } });
    let (status, _) = send_to(&daemon, "/api/settings", Method::PUT, Some(caps)).await?;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = send(&daemon, Method::GET, None).await?;
    assert_eq!(body["global_max_workers"], json!(1));
    // The live pool took the new cap too: its branch cap, and a second place now waits.
    let pool = Arc::clone(&daemon.state().concurrency);
    assert_eq!(*pool.branch_cap().borrow(), 1);
    let held = take(&pool, ask("a", "a1", ExecutionLane::Normal)).await?;
    let second = tokio::time::timeout(TICK, pool.acquire(ask("b", "b1", ExecutionLane::Normal)));
    assert!(second.await.is_err(), "the pool runs one at a time");
    drop(held);

    // Two writes at once: neither loses the other's cap.
    let (a, b) = tokio::join!(
        send(
            &daemon,
            Method::PATCH,
            Some(json!({ "global_max_workers": 3 }))
        ),
        send(
            &daemon,
            Method::PATCH,
            Some(json!({ "local_model_max_workers": 2 }))
        ),
    );
    assert_eq!((a?.0, b?.0), (StatusCode::OK, StatusCode::OK));
    let (_, body) = send(&daemon, Method::GET, None).await?;
    assert_eq!(
        (
            body["global_max_workers"].clone(),
            body["local_model_max_workers"].clone()
        ),
        (json!(3), json!(2))
    );
    assert_eq!(*pool.branch_cap().borrow(), 3);
    daemon.shutdown().await;
    Ok(())
}

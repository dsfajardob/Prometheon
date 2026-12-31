#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! INSIDE-06B: `GET /api/invocations/{id}/inside` and `GET /api/sub-runs/{id}` over rows the
//! test writes through `inside_db`. No CLI is found or started.

mod support;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, CliHarnessBackend, EffortId, EventStore, HarnessDescriptor, HarnessId,
    HarnessRegistry, InvocationInsideResponse, LiveToolCall, NewEvent, NodeId, ProcessEndedBy,
    ProcessKind, RunId, RunProcessRecord, SessionEvent, SessionId, SessionSummaryResponse,
    SubAgentTokenAccounting, SubRunDetailResponse, SubRunId, SubRunRecord, SubRunState,
    SubRunTokens, SummaryLeftRunningProcess, SummaryRunInside, SummarySubAgentLine, WorkspacePaths,
    session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, LOCK_OWNER_FILE_NAME, OriginPolicy, RunningDaemon, WorkspaceDb, build_router,
    inside_db::InvocationInsideColumns,
};
use flow_engine::reconcile_sub_agent_usage;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const TRANSCRIPT: &str = "TRANSCRIPT: thought, then read the spec";

/// A class that says it reports its sub-agents. Every other id is the shipped registry's.
struct Reporter;

impl CliHarnessBackend for Reporter {
    fn harness_id(&self) -> HarnessId {
        HarnessId::new("Reporter")
    }
    fn class_name(&self) -> &'static str {
        "ReporterHarness"
    }
    fn display_name(&self) -> &'static str {
        "Reporter"
    }
    fn binary_name(&self) -> &'static str {
        "reporter"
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
    fn reports_sub_agents(&self) -> bool {
        true
    }
}

struct WithReporter(Arc<dyn HarnessRegistry>);

impl HarnessRegistry for WithReporter {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        if id.as_str() == "Reporter" {
            return Some(Arc::new(Reporter));
        }
        self.0.get(id)
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        self.0.all()
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        self.0.descriptor(id)
    }
}

struct Fixture {
    _tmp: TempDir,
    cfg: DaemonConfig,
    ws: PathBuf,
}

/// The daemon over `cfg` with a router whose registry also holds [`Reporter`].
async fn boot(cfg: &DaemonConfig) -> TestResult<(RunningDaemon, Router)> {
    let daemon = support::start_daemon_without_clis(cfg.clone()).await?;
    let mut state = daemon.state().clone();
    state.harness_registry = Arc::new(WithReporter(Arc::clone(&state.harness_registry)));
    let router = build_router(state, None, OriginPolicy::new(daemon.addr(), &[]));
    Ok((daemon, router))
}

/// A daemon with one known project whose store is closed, so the test writes its rows.
async fn project() -> TestResult<(Fixture, RunningDaemon, Router, WorkspaceDb)> {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let cfg = support::accepted(DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let (daemon, router) = boot(&cfg).await?;
    let body = json!({ "name": "Inside", "description": "", "root_path": ws });
    let (status, raw) = send(
        &router,
        daemon.addr(),
        Method::POST,
        "/api/projects",
        Some(body),
    )
    .await?;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&raw)
    );
    daemon.state().workspaces.close_all().await;
    let db = WorkspaceDb::connect(&WorkspacePaths::of(&ws).store_db).await?;
    Ok((Fixture { _tmp: tmp, cfg, ws }, daemon, router, db))
}

async fn send(
    router: &Router,
    addr: SocketAddr,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, addr.to_string())
        .header(header::ORIGIN, format!("http://{addr}"));
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = router.clone().oneshot(req).await?;
    let status = resp.status();
    Ok((status, to_bytes(resp.into_body(), 8 << 20).await?.to_vec()))
}

async fn get(
    router: &Router,
    daemon: &RunningDaemon,
    uri: &str,
) -> TestResult<(StatusCode, Vec<u8>)> {
    send(router, daemon.addr(), Method::GET, uri, None).await
}

async fn inside(
    router: &Router,
    daemon: &RunningDaemon,
    id: &str,
) -> TestResult<InvocationInsideResponse> {
    let (status, raw) = get(router, daemon, &format!("/api/invocations/{id}/inside")).await?;
    assert_eq!(
        status,
        StatusCode::OK,
        "{id}: {}",
        String::from_utf8_lossy(&raw)
    );
    Ok(serde_json::from_slice(&raw)?)
}

/// An ended invocation's row, its agent snapshot naming `harness`.
async fn invocation(db: &WorkspaceDb, id: &str, harness: &str, parent: Option<&str>) -> TestResult {
    sqlx::query(
        "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms,
            parent_invocation_id, agent_definition_snapshot_json)
         VALUES (?1, 'run_a', 'node_a', 'agent_a', 1, ?2, ?3)",
    )
    .bind(id)
    .bind(parent)
    .bind(json!({ "harness_id": harness }).to_string())
    .execute(db.pool())
    .await?;
    Ok(())
}

async fn columns(
    db: &WorkspaceDb,
    id: &str,
    count: u32,
    setting: Option<bool>,
    more: u32,
) -> TestResult {
    let columns = InvocationInsideColumns {
        sub_agent_count: Some(count),
        accounting: Some(SubAgentTokenAccounting::IncludedInParent),
        sub_agents_setting: setting,
        processes_more: Some(more),
    };
    assert!(db.record_invocation_inside(id, &columns).await?);
    Ok(())
}

fn sub_run(
    id: &str,
    invocation: &str,
    parent: Option<&str>,
    at: i64,
    state: SubRunState,
) -> SubRunRecord {
    let mut r = SubRunRecord::started(SubRunId::new(id), invocation, at);
    r.parent_sub_run_id = parent.map(SubRunId::new);
    r.depth = if parent.is_some() { 2 } else { 1 };
    (r.state, r.name, r.task) = (
        state,
        Some(format!("{id} reader")),
        Some("Read the spec".to_owned()),
    );
    (r.prompt, r.result) = (
        Some(format!("PROMPT of {id}")),
        Some(format!("RESULT of {id}")),
    );
    r
}

fn calls() -> Vec<LiveToolCall> {
    vec![LiveToolCall {
        seq: 1,
        name: "CALL-Read".to_owned(),
        summary: Some("spec.md".to_owned()),
        ok: Some(true),
    }]
}

async fn write(db: &WorkspaceDb, ws: &Path, record: &SubRunRecord) -> TestResult {
    let assets = WorkspacePaths::of(ws).assets;
    db.upsert_sub_run(
        Some(&assets),
        &NodeId::new("node_a"),
        record,
        &calls(),
        Some(TRANSCRIPT),
    )
    .await?;
    Ok(())
}

fn tokens(input: u64, output: u64) -> SubRunTokens {
    SubRunTokens {
        input_tokens: Some(input),
        output_tokens: Some(output),
        ..SubRunTokens::default()
    }
}

fn process(pid: u32, first_seen: i64) -> RunProcessRecord {
    RunProcessRecord {
        pid,
        parent_pid: Some(1),
        start_token: Some(format!("tok_{pid}")),
        kind: ProcessKind::Shell,
        command: "zsh".to_owned(),
        first_seen_utc_ms: first_seen,
        last_seen_utc_ms: first_seen + 9,
        left_running: false,
        ended_by: None,
    }
}

#[tokio::test]
async fn an_ended_run_answers_its_stored_tree_usage_questions_and_processes_after_a_restart_too()
-> TestResult {
    let (fx, daemon, router, db) = project().await?;
    invocation(&db, "inv_done", "Reporter", None).await?;
    invocation(&db, "inv_ask", "Hermes", Some("inv_done")).await?;
    let mut a = sub_run("sub_a", "inv_done", None, 10, SubRunState::Done);
    a.tokens = Some(tokens(100, 20));
    let mut b = sub_run("sub_b", "inv_done", None, 15, SubRunState::Failed);
    b.tokens = Some(tokens(7, 3));
    let child = sub_run(
        "sub_a1",
        "inv_done",
        Some("sub_a"),
        20,
        SubRunState::Working,
    );
    for record in [
        &child,
        &b,
        &a,
        &sub_run("sub_x", "inv_ask", None, 5, SubRunState::Done),
    ] {
        write(&db, &fx.ws, record).await?;
    }
    db.upsert_run_processes("inv_done", &[process(42, 6), process(41, 5)])
        .await?;
    columns(&db, "inv_done", 4, None, 3).await?;
    sqlx::query(
        "INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms)
         VALUES ('run_a', 'flw_a', '{}', 'Succeeded', 1)",
    )
    .execute(db.pool())
    .await?;
    db.pool().close().await;

    let paths = WorkspacePaths::of(&fx.ws);
    let before = std::fs::read(&paths.store_db)?;
    // A finished run's record carries its recorded count, for a node that reads nothing more.
    let (status, raw) = get(&router, &daemon, "/api/runs/run_a/invocations").await?;
    assert_eq!(status, StatusCode::OK);
    let records: Vec<Value> = serde_json::from_slice(&raw)?;
    let counts: Vec<(&str, Option<u64>)> = (records.iter())
        .map(|r| {
            (
                r["id"].as_str().unwrap_or(""),
                r["sub_agent_count"].as_u64(),
            )
        })
        .collect();
    assert_eq!(counts, [("inv_ask", None), ("inv_done", Some(4))]);
    let (status, raw) = get(&router, &daemon, "/api/invocations/inv_done/inside").await?;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8(raw.clone())?;
    for long in ["PROMPT", "RESULT", "TRANSCRIPT", "CALL-"] {
        assert!(
            !text.contains(long),
            "the list holds a long text ({long}): {text}"
        );
    }
    let first: InvocationInsideResponse = serde_json::from_slice(&raw)?;
    let bare: Vec<SubRunRecord> = [a, b, child]
        .into_iter()
        .map(|mut r| {
            (r.prompt, r.result) = (None, None);
            r
        })
        .collect();
    assert_eq!(
        first.sub_runs, bare,
        "parents first, in start order, only this invocation's"
    );
    assert_eq!(
        (
            first.recorded,
            first.cli_reports_sub_agents,
            first.started_while_off
        ),
        (true, true, false)
    );
    let usage = first.usage.ok_or("usage")?;
    assert_eq!(
        (usage.sub_agents, usage.reported),
        (4, 2),
        "one seen and not kept"
    );
    assert_eq!(usage.accounting, SubAgentTokenAccounting::IncludedInParent);
    assert_eq!(
        usage.tokens,
        Some(tokens(107, 23)),
        "a count nobody gave stays absent"
    );
    let reconciled = reconcile_sub_agent_usage(usage.accounting, &bare, 1, "").usage;
    assert_eq!(usage, reconciled);
    assert_eq!(first.consult_invocation_ids, ["inv_ask"]);
    assert_eq!(
        (first.processes.clone(), first.processes_more),
        (vec![process(41, 5), process(42, 6)], 3)
    );
    // A store opened for writing would hold the folder lock and leave its owner file.
    assert_eq!(std::fs::read(&paths.store_db)?, before, "a GET wrote");
    assert!(!paths.root.join(LOCK_OWNER_FILE_NAME).exists());

    daemon.shutdown().await;
    let (daemon, router) = boot(&fx.cfg).await?;
    assert_eq!(
        inside(&router, &daemon, "inv_done").await?,
        first,
        "the same after a restart"
    );
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_run_from_before_tracing_is_not_recorded_and_only_an_explicit_off_with_sub_agents_warns()
-> TestResult {
    let (fx, daemon, router, db) = project().await?;
    invocation(&db, "inv_old", "Reporter", None).await?;
    invocation(&db, "inv_quiet", "Hermes", None).await?;
    columns(&db, "inv_quiet", 0, None, 0).await?;
    let cases = [
        ("inv_none", Some(false), 0),
        ("inv_off", Some(false), 1),
        ("inv_unset", None, 1),
        ("inv_on", Some(true), 1),
    ];
    for (id, setting, count) in cases {
        invocation(&db, id, "Reporter", None).await?;
        if count > 0 {
            write(
                &db,
                &fx.ws,
                &sub_run(&format!("sub_{id}"), id, None, 1, SubRunState::Done),
            )
            .await?;
        }
        columns(&db, id, count, setting, 0).await?;
    }
    db.pool().close().await;

    let not_recorded = InvocationInsideResponse {
        invocation_id: "inv_old".to_owned(),
        cli_reports_sub_agents: true,
        ..InvocationInsideResponse::default()
    };
    assert_eq!(
        inside(&router, &daemon, "inv_old").await?,
        not_recorded,
        "empty lists, recorded: false"
    );
    let quiet = inside(&router, &daemon, "inv_quiet").await?;
    assert_eq!(
        (quiet.recorded, quiet.cli_reports_sub_agents, quiet.usage),
        (true, false, None)
    );
    for (id, setting, count) in cases {
        let answer = inside(&router, &daemon, id).await?;
        let warns = setting == Some(false) && count > 0;
        assert_eq!(
            (answer.recorded, answer.started_while_off),
            (true, warns),
            "{id}"
        );
        assert_eq!(
            answer.usage.map(|u| u.sub_agents),
            (count > 0).then_some(count),
            "{id}"
        );
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn one_sub_agent_answers_its_texts_and_blob_and_an_id_no_known_workspace_holds_is_404()
-> TestResult {
    let (fx, daemon, router, db) = project().await?;
    invocation(&db, "inv_done", "Reporter", None).await?;
    let mut a = sub_run("sub_a", "inv_done", None, 10, SubRunState::Done);
    let long = "r".repeat(70 * 1024);
    a.result = Some(long.clone());
    write(&db, &fx.ws, &a).await?;
    db.pool().close().await;
    // A sub-agent in the store of a folder the daemon does not know.
    let stranger = fx.ws.with_file_name("stranger");
    std::fs::create_dir_all(WorkspacePaths::of(&stranger).root)?;
    let other = WorkspaceDb::connect(&WorkspacePaths::of(&stranger).store_db).await?;
    write(
        &other,
        &stranger,
        &sub_run("sub_far", "inv_far", None, 1, SubRunState::Done),
    )
    .await?;
    other.pool().close().await;

    let (status, raw) = get(&router, &daemon, "/api/sub-runs/sub_a").await?;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
    let detail: SubRunDetailResponse = serde_json::from_slice(&raw)?;
    assert_eq!(detail.sub_run.prompt.as_deref(), Some("PROMPT of sub_a"));
    let prefix = detail.sub_run.result.as_deref().ok_or("result")?;
    assert!(
        prefix.len() < long.len() && long.starts_with(prefix),
        "the row keeps a prefix"
    );
    assert_eq!(
        (detail.tool_calls, detail.transcript.as_deref()),
        (calls(), Some(TRANSCRIPT))
    );
    let blob = detail.result_blob.ok_or("a blob for the long result")?;
    assert_eq!(
        (blob.size_bytes, blob.truncated),
        (u64::try_from(long.len())?, true)
    );
    let (status, whole) = get(&router, &daemon, &blob.download_url).await?;
    assert_eq!(
        (status, whole.len()),
        (StatusCode::OK, long.len()),
        "the whole text is the blob"
    );
    for uri in [
        "/api/sub-runs/sub_missing",
        "/api/sub-runs/sub_far",
        "/api/invocations/inv_far/inside",
    ] {
        assert_eq!(
            get(&router, &daemon, uri).await?.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_run_still_going_answers_what_the_store_holds_of_it_and_with_nothing_stored_404()
-> TestResult {
    let (fx, daemon, router, db) = project().await?;
    for id in ["inv_live", "inv_started"] {
        let started = SessionEvent::InvocationStarted {
            invocation_id: id.to_owned(),
            kind: InvocationKind::Work,
            run_id: RunId::new("run_a"),
            node_id: NodeId::new("node_a"),
            agent_id: AgentId::new("agent_a"),
            turn_id: None,
            card_id: None,
            iteration: 1,
            harness_id: HarnessId::new("Reporter"),
            model: None,
            expected_output: None,
        };
        let event = NewEvent::session(SessionId::new("ses_a"), Some(RunId::new("run_a")), started);
        db.event_store().append(event).await?;
    }
    let parent = sub_run("sub_l", "inv_live", None, 10, SubRunState::Working);
    let child = sub_run(
        "sub_l1",
        "inv_live",
        Some("sub_l"),
        11,
        SubRunState::Starting,
    );
    for record in [
        &parent,
        &child,
        &sub_run("sub_f", "inv_flow", None, 1, SubRunState::Working),
    ] {
        write(&db, &fx.ws, record).await?;
    }
    db.upsert_run_processes("inv_live", &[process(7, 1)])
        .await?;
    db.pool().close().await;

    let live = inside(&router, &daemon, "inv_live").await?;
    let states: Vec<_> = live
        .sub_runs
        .iter()
        .map(|r| (r.id.as_str(), r.state))
        .collect();
    assert_eq!(
        states,
        [
            ("sub_l", SubRunState::Working),
            ("sub_l1", SubRunState::Starting)
        ]
    );
    assert_eq!(
        (
            live.recorded,
            live.cli_reports_sub_agents,
            live.started_while_off
        ),
        (true, true, false)
    );
    let usage = live.usage.ok_or("usage")?;
    assert_eq!(
        (usage.sub_agents, usage.reported, usage.tokens),
        (2, 0, None)
    );
    assert_eq!(usage.accounting, SubAgentTokenAccounting::NotReported);
    assert_eq!(
        (live.processes, live.processes_more),
        (vec![process(7, 1)], 0)
    );
    let started = inside(&router, &daemon, "inv_started").await?;
    assert_eq!(
        (started.recorded, started.cli_reports_sub_agents),
        (true, true)
    );
    assert_eq!(
        (
            started.sub_runs.len(),
            started.usage,
            started.processes.len()
        ),
        (0, None, 0)
    );
    let flow = inside(&router, &daemon, "inv_flow").await?;
    assert_eq!(
        (flow.sub_runs.len(), flow.cli_reports_sub_agents),
        (1, false),
        "no start event: no harness"
    );
    let (status, _) = get(&router, &daemon, "/api/invocations/inv_missing/inside").await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_store_older_than_the_inside_tables_answers_not_recorded_and_is_left_as_it_was()
-> TestResult {
    let (fx, daemon, router, db) = project().await?;
    sqlx::raw_sql(
        "DROP TABLE sub_runs; DROP TABLE run_processes;
         ALTER TABLE invocations DROP COLUMN sub_agent_count;
         ALTER TABLE invocations DROP COLUMN sub_agent_accounting;
         ALTER TABLE invocations DROP COLUMN sub_agents_setting;
         ALTER TABLE invocations DROP COLUMN processes_more;
         INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms,
             agent_snapshot_json)
         VALUES ('inv_old', 'run_old', 'node_old', 'agent_old', 1, '{\"provider\":\"Reporter\"}');
         PRAGMA user_version = 37;",
    )
    .execute(db.pool())
    .await?;
    db.pool().close().await;
    let paths = WorkspacePaths::of(&fx.ws);
    let before = std::fs::read(&paths.store_db)?;

    let expected = InvocationInsideResponse {
        invocation_id: "inv_old".to_owned(),
        cli_reports_sub_agents: true,
        ..InvocationInsideResponse::default()
    };
    assert_eq!(inside(&router, &daemon, "inv_old").await?, expected);
    for uri in ["/api/invocations/inv_nope/inside", "/api/sub-runs/sub_a"] {
        assert_eq!(
            get(&router, &daemon, uri).await?.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    assert_eq!(
        std::fs::read(&paths.store_db)?,
        before,
        "a GET upgraded or wrote the older store"
    );
    assert!(!paths.root.join(LOCK_OWNER_FILE_NAME).exists());
    daemon.shutdown().await;
    Ok(())
}

/// INSIDE-06C: live sub-agent folding during `InvocationRunner` execution, `HarnessInsideNote`
/// interception, ordered `sub_runs` persistence before `SubagentStarted` / `SubagentEnded`
/// events, 500 ms `InsideChanged` throttling, partial tree closure on cancellation, fallback
/// multi-attempt joining, single-count token reconciliation across accounting modes, and merged
/// explicit `sub_agents` settings.
mod inside_06c {
    use std::{
        collections::{BTreeMap, VecDeque},
        num::NonZeroU32,
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    };

    use async_trait::async_trait;
    use axum::{Router, http::Method, http::StatusCode};
    use flow_contracts::{
        AgentConfigFile, AgentId, AgentInvocation, AgentOverride, AgentProfile, AssetStore,
        Blake3Hash, CliHarnessBackend, ComposedPromptBundle, ContractError, ContractResult,
        ConversationMode, EffortId, EphemeralEvent, EphemeralPayload, EventFilter, EventPayload,
        EventStore, FallbackList, FlowGraph, FlowId, FlowNode, HARNESS_INSIDE_LINE_PREFIX,
        HarnessAdapter, HarnessCapabilities, HarnessCommandLine, HarnessDescriptor, HarnessId,
        HarnessInsideNote, HarnessRegistry, HarnessStreamEvent, InsideChangedEvent, LogStream,
        NodeId, NodeKind, NodePosition, QuotaStatus, RawLogChunk, RunId, SessionEvent, SessionId,
        StreamSource, SubAgentEnd, SubAgentStart, SubAgentStreamEvent, SubAgentTokenAccounting,
        SubRunDetailResponse, SubRunId, SubRunMode, SubRunState, TokenUsage, ToolEndpoint,
        ToolGrantSet, TurnId, UsageScope,
        harness::AdapterErrorClass,
        session_runtime::{InvocationKind, InvocationPlan, InvocationResult},
        traits::{HarnessOutcome, HarnessRequest},
    };
    use flow_daemon::{
        AgentToolService, DaemonConfig, InvocationRequest, InvocationRunner, OriginPolicy,
        RunningDaemon, WorkspaceStore,
        agent_executor::{InvocationBridge, plan_nodes},
        build_router,
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    use super::{TestResult, get, inside, send, support, tokens};

    /// Test harness class with configurable capabilities, `reports_sub_agents`, and accounting.
    /// Parses `{"stream": <HarnessStreamEvent>}` in `parse_stream_line` and
    /// `{"sub": <SubAgentStreamEvent>}` in `parse_sub_agent_line`, recording every
    /// `invocation.sub_agents` passed to `build_invocation`.
    struct TestHarness {
        id: &'static str,
        offers_switch: bool,
        seen_sub_agents: Arc<Mutex<Vec<Option<bool>>>>,
    }

    impl CliHarnessBackend for TestHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new(self.id)
        }
        fn class_name(&self) -> &'static str {
            "TestHarness"
        }
        fn display_name(&self) -> &'static str {
            self.id
        }
        fn binary_name(&self) -> &'static str {
            self.id
        }
        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }
        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                structured_stream: true,
                live_tool_events: true,
                sub_agents: self.offers_switch,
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
        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            if let Ok(mut seen) = self.seen_sub_agents.lock() {
                seen.push(invocation.sub_agents);
            }
            HarnessCommandLine {
                program: self.id.to_owned(),
                ..HarnessCommandLine::default()
            }
        }
        fn reports_sub_agents(&self) -> bool {
            true
        }
        fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
            serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .and_then(|mut v| serde_json::from_value(v.get_mut("stream")?.take()).ok())
                .into_iter()
                .collect()
        }
        fn parse_sub_agent_line(&self, line: &str, _: StreamSource) -> Vec<SubAgentStreamEvent> {
            serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .and_then(|mut v| serde_json::from_value(v.get_mut("sub")?.take()).ok())
                .into_iter()
                .collect()
        }
    }

    pub(super) type SeenSubAgents = Arc<Mutex<Vec<Option<bool>>>>;
    type RegistryEntry = (&'static str, bool, SubAgentTokenAccounting, SeenSubAgents);

    #[derive(Clone, Default)]
    pub(super) struct TestRegistry {
        entries: Vec<RegistryEntry>,
    }

    impl TestRegistry {
        pub(super) fn with(
            mut self,
            id: &'static str,
            offers_switch: bool,
            accounting: SubAgentTokenAccounting,
        ) -> (Self, SeenSubAgents) {
            let seen = Arc::new(Mutex::new(Vec::new()));
            self.entries
                .push((id, offers_switch, accounting, Arc::clone(&seen)));
            (self, seen)
        }
    }

    impl HarnessRegistry for TestRegistry {
        fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
            let &(hid, offers, _, ref seen) = self.entries.iter().find(|e| e.0 == id.as_str())?;
            Some(Arc::new(TestHarness {
                id: hid,
                offers_switch: offers,
                seen_sub_agents: Arc::clone(seen),
            }))
        }
        fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
            self.entries
                .iter()
                .map(|&(hid, offers, _, ref seen)| {
                    Arc::new(TestHarness {
                        id: hid,
                        offers_switch: offers,
                        seen_sub_agents: Arc::clone(seen),
                    }) as Arc<dyn CliHarnessBackend>
                })
                .collect()
        }
        fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
            let &(hid, offers, _, _) = self.entries.iter().find(|e| e.0 == id.as_str())?;
            serde_json::from_value(json!({
                "harness_id": hid,
                "harness_class": "TestHarness",
                "display_name": hid,
                "binary_name": hid,
                "capabilities": [],
                "harness_capabilities": { "sub_agents": offers, "structured_stream": true, "live_tool_events": true },
                "commands": [],
                "models": [
                    { "id": "m-main", "label": "Main", "efforts": [] },
                    { "id": "m-fast", "label": "Fast", "efforts": [] }
                ],
                "sort_index": 1
            }))
            .ok()
        }
        fn sub_agent_token_accounting(&self, id: &HarnessId) -> SubAgentTokenAccounting {
            self.entries
                .iter()
                .find(|e| e.0 == id.as_str())
                .map_or(SubAgentTokenAccounting::NotReported, |e| e.2)
        }
    }

    pub(super) enum Step {
        Line(LogStream, String),
        Sleep(Duration),
        SignalAndWait(Arc<Notify>, Arc<Notify>),
        WaitCancel,
    }

    pub(super) enum Ending {
        Exit(i32),
        Quota(i32),
    }

    pub(super) struct ScriptedAttempts {
        attempts: Mutex<VecDeque<(Vec<Step>, Ending)>>,
    }

    impl ScriptedAttempts {
        pub(super) fn one(steps: Vec<Step>, ending: Ending) -> Arc<Self> {
            Self::many(vec![(steps, ending)])
        }

        pub(super) fn many(attempts: Vec<(Vec<Step>, Ending)>) -> Arc<Self> {
            Arc::new(Self {
                attempts: Mutex::new(attempts.into()),
            })
        }
    }

    #[async_trait]
    impl HarnessAdapter for ScriptedAttempts {
        async fn execute(
            &self,
            req: HarnessRequest,
            log_tx: tokio::sync::mpsc::Sender<RawLogChunk>,
            cancel: CancellationToken,
        ) -> ContractResult<HarnessOutcome> {
            let next = self
                .attempts
                .lock()
                .ok()
                .and_then(|mut q| q.pop_front())
                .ok_or_else(|| ContractError::Other("no scripted attempt left".into()))?;
            for step in next.0 {
                match step {
                    Step::Line(stream, text) => {
                        let chunk = RawLogChunk {
                            node_id: req.node_id.clone(),
                            stream,
                            bytes: format!("{text}\n").into_bytes(),
                            timestamp_unix_ms: 0,
                        };
                        let _ = log_tx.send(chunk).await;
                    }
                    Step::Sleep(dur) => tokio::time::sleep(dur).await,
                    Step::SignalAndWait(ready, resume) => {
                        ready.notify_waiters();
                        tokio::select! {
                            () = resume.notified() => {}
                            () = cancel.cancelled() => return Err(ContractError::Cancelled),
                        }
                    }
                    Step::WaitCancel => {
                        cancel.cancelled().await;
                        return Err(ContractError::Cancelled);
                    }
                }
            }
            let (exit_code, quota_status) = match next.1 {
                Ending::Exit(code) => (code, QuotaStatus::Healthy),
                Ending::Quota(code) => (
                    code,
                    QuotaStatus::Exhausted {
                        provider: "test".to_owned(),
                        reset_unix_ms: None,
                    },
                ),
            };
            Ok(HarnessOutcome {
                exit_code,
                token_usage: TokenUsage::default(),
                quota_status,
                stdout_json: None,
                stdout_text: String::new(),
                captured_files: Vec::new(),
            })
        }
    }

    pub(super) fn stream_line(ev: &HarnessStreamEvent) -> TestResult<String> {
        Ok(json!({ "stream": ev }).to_string())
    }

    fn sub_line(ev: &SubAgentStreamEvent) -> TestResult<String> {
        Ok(json!({ "sub": ev }).to_string())
    }

    async fn project_id(router: &Router, daemon: &RunningDaemon) -> TestResult<serde_json::Value> {
        let (_, raw) = get(router, daemon, "/api/projects").await?;
        let projects: serde_json::Value = serde_json::from_slice(&raw)?;
        Ok(projects[0]["id"].clone())
    }

    pub(super) fn make_plan(
        ws: &Path,
        id: &str,
        provider: &str,
        session_id: Option<&str>,
    ) -> TestResult<InvocationPlan> {
        let agent: AgentConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "agent_id": "agt_inside", "name": "Inside", "role": "Tester",
            "category": "Cli", "harness_class": "TestHarness", "provider": provider, "model": "m-main",
            "system_prompt": "", "main_prompt": "",
            "output_contract": { "kind": "any" },
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
            "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
            "budgets": { "timeout_secs": 120, "max_turns": null, "max_consults": null },
        }))?;
        Ok(InvocationPlan {
            invocation_id: id.to_owned(),
            kind: InvocationKind::Work,
            run_id: RunId::new("run_inside"),
            node_id: NodeId::new("node_inside"),
            agent_id: agent.agent_id.clone(),
            iteration: 1,
            session_id: session_id.map(SessionId::new),
            turn_id: session_id.map(|_| TurnId::new("turn_inside")),
            card_id: None,
            parent_invocation_id: None,
            conversation_id: None,
            budgets: agent.budgets.clone(),
            invocation: AgentInvocation {
                read_only_dirs: None,
                model: Some("m-main".to_owned()),
                effort: None,
                system_prompt: String::new(),
                prompt: "Work".to_owned(),
                conversation: ConversationMode::Fresh,
                permissions: agent.tools.clone(),
                working_dir: ws.to_path_buf(),
                extra_dirs: Vec::new(),
                mcp_servers: Vec::new(),
                scratch_dir: ws.join(".scratch"),
                resume_session_id: None,
                fork_session: None,
                stdin_prompt: None,
                workspace_root: Some(ws.to_path_buf()),
                sub_agents: None,
            },
            agent_snapshot: agent,
            prompt: ComposedPromptBundle::default(),
            grants: ToolGrantSet::default(),
            expected_output: None,
            start_ref: None,
        })
    }

    pub(super) async fn setup_daemon_with_registry(
        registry: impl HarnessRegistry + 'static,
    ) -> TestResult<(TempDir, PathBuf, RunningDaemon, Router, Arc<WorkspaceStore>)> {
        let tmp = TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = root.join("ws");
        std::fs::create_dir_all(&ws)?;
        let cfg = support::accepted(DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        });
        let daemon = support::start_daemon_without_clis(cfg).await?;
        let mut state = daemon.state().clone();
        state.harness_registry = Arc::new(registry);
        let router = build_router(state.clone(), None, OriginPolicy::new(daemon.addr(), &[]));
        let body = json!({ "name": "Inside06C", "description": "", "root_path": ws });
        let (status, raw) = send(
            &router,
            daemon.addr(),
            Method::POST,
            "/api/projects",
            Some(body),
        )
        .await?;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&raw)
        );
        let store = state.workspaces.open(&ws).await?;
        Ok((tmp, ws, daemon, router, store))
    }

    pub(super) fn make_runner(
        registry: Arc<dyn HarnessRegistry>,
        adapter: Arc<dyn HarnessAdapter>,
        ids: &[&str],
    ) -> InvocationRunner {
        InvocationRunner {
            environment: Default::default(),
            harnesses: registry,
            adapter,
            tools: AgentToolService::default(),
            endpoint: ToolEndpoint {
                base_url: "http://127.0.0.1:9".to_owned(),
            },
            helper: PathBuf::from("/nonexistent/prometheon-tool"),
            data_dir: None,
            holds: None,
            detection: Some(support::nowhere_detection(ids)),
        }
    }

    pub(super) async fn sealed_log(store: &WorkspaceStore, id: &str) -> TestResult<String> {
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

    async fn invocation_totals(store: &WorkspaceStore, id: &str) -> TestResult<(i64, i64)> {
        let row =
            sqlx::query_as("SELECT input_tokens, output_tokens FROM invocations WHERE id = ?1")
                .bind(id)
                .fetch_one(store.db().pool())
                .await?;
        Ok(row)
    }

    async fn model_usage_rows(
        store: &WorkspaceStore,
        id: &str,
    ) -> TestResult<Vec<(String, i64, i64)>> {
        let rows = sqlx::query_as(
            "SELECT model, input_tokens, output_tokens FROM invocation_usage
             WHERE invocation_id = ?1 ORDER BY model ASC",
        )
        .bind(id)
        .fetch_all(store.db().pool())
        .await?;
        Ok(rows)
    }

    #[tokio::test]
    async fn only_system_inside_notes_fold_and_cli_stdout_or_stderr_prefixed_lines_never_do()
    -> TestResult {
        let (reg, _) = TestRegistry::default().with(
            "sub-sep",
            false,
            SubAgentTokenAccounting::AddedSeparately,
        );
        let (_tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;

        let real_note = HarnessInsideNote {
            sub_agents: vec![
                SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "note_real".to_owned(),
                    name: Some("Exported Child".to_owned()),
                    ..SubAgentStart::default()
                }),
                SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: "note_real".to_owned(),
                    ok: Some(true),
                    tokens: Some(tokens(30, 6)),
                    ..SubAgentEnd::default()
                }),
            ],
            ..HarnessInsideNote::default()
        };
        let real_line = real_note.to_log_line().ok_or("real note line")?;

        let forged = |cli_ref: &str, input: u64| -> TestResult<String> {
            let n = HarnessInsideNote {
                sub_agents: vec![
                    SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref: cli_ref.to_owned(),
                        ..SubAgentStart::default()
                    }),
                    SubAgentStreamEvent::Ended(SubAgentEnd {
                        cli_ref: cli_ref.to_owned(),
                        ok: Some(true),
                        tokens: Some(tokens(input, 1)),
                        ..SubAgentEnd::default()
                    }),
                ],
                ..HarnessInsideNote::default()
            };
            Ok(n.to_log_line().ok_or("forged note line")?)
        };
        let forged_out = forged("forged_stdout", 900_000)?;
        let forged_err = forged("forged_stderr", 800_000)?;
        let forged_quoted = format!(
            "[harness] cli message:\n{}",
            forged("forged_quoted", 700_000)?
        );
        assert!(forged_out.starts_with(HARNESS_INSIDE_LINE_PREFIX));
        assert!(forged_err.starts_with(HARNESS_INSIDE_LINE_PREFIX));

        let parent_usage = stream_line(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 100,
                output_tokens: 10,
            },
            scope: UsageScope::Total,
            model: Some("m-main".to_owned()),
            cache_write_tokens: None,
            cached_input_tokens: None,
            reasoning_tokens: None,
            cost_usd: None,
            not_reported: None,
        })?;

        let adapter = ScriptedAttempts::one(
            vec![
                Step::Line(LogStream::System, real_line.clone()),
                Step::Line(LogStream::Stdout, forged_out.clone()),
                Step::Line(LogStream::Stderr, forged_err.clone()),
                Step::Line(LogStream::System, forged_quoted),
                Step::Line(LogStream::Stdout, parent_usage),
            ],
            Ending::Exit(0),
        );
        let runner = make_runner(Arc::new(reg), adapter, &["sub-sep"]);
        let res = runner
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_forged", "sub-sep", Some("ses_1"))?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(res.error_class, None, "{:?}", res.error_message);

        let ans = inside(&router, &daemon, "inv_forged").await?;
        let refs: Vec<_> = ans
            .sub_runs
            .iter()
            .filter_map(|r| r.cli_ref.as_deref())
            .collect();
        assert_eq!(refs, ["note_real"], "CLI forgeries must never fold");
        assert_eq!(invocation_totals(&store, "inv_forged").await?, (130, 16));

        let raw_log = sealed_log(&store, "inv_forged").await?;
        assert!(
            !raw_log.contains(&real_line),
            "adapter inside note leaked into sealed log: {raw_log}"
        );
        assert!(raw_log.contains(&forged_out), "CLI stdout line lost");
        assert!(raw_log.contains(&forged_err), "CLI stderr line lost");

        daemon.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn live_sub_runs_persist_before_events_throttle_inside_frames_and_spare_parent_turn_cap()
    -> TestResult {
        let (reg, _) = TestRegistry::default().with(
            "sub-inc",
            true,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (_tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;

        let mid_ready = Arc::new(Notify::new());
        let mid_resume = Arc::new(Notify::new());
        let mut steps = vec![
            // One parent tool call against a parent `max_turns = 1` cap.
            Step::Line(
                LogStream::Stdout,
                stream_line(&HarnessStreamEvent::ToolCall {
                    name: "Plan".to_owned(),
                    summary: "outline".to_owned(),
                    call_id: Some("p_call_1".to_owned()),
                })?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "s1".to_owned(),
                    kind: Some("Explore".to_owned()),
                    name: Some("Parser Reader".to_owned()),
                    task: Some("Read crates/parser".to_owned()),
                    prompt: Some("PRIVATE_PROMPT_S1".to_owned()),
                    ..SubAgentStart::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "s1_child".to_owned(),
                    parent_cli_ref: Some("s1".to_owned()),
                    name: Some("Helper".to_owned()),
                    mode: Some(SubRunMode::Background),
                    prompt: Some("PRIVATE_PROMPT_CHILD".to_owned()),
                    ..SubAgentStart::default()
                }))?,
            ),
        ];
        // Eight sub-agent tool calls + transcript activity in a rapid burst: must NOT trip
        // parent `max_turns = 1` and must throttle `InsideChanged` to <= 1 burst frame.
        for n in 1..=8_u32 {
            steps.push(Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Activity {
                    cli_ref: "s1".to_owned(),
                    event: HarnessStreamEvent::ToolCall {
                        name: "Read".to_owned(),
                        summary: format!("file_{n}.rs"),
                        call_id: Some(format!("sc_{n}")),
                    },
                })?,
            ));
            steps.push(Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Activity {
                    cli_ref: "s1".to_owned(),
                    event: HarnessStreamEvent::ToolResult {
                        name: "Read".to_owned(),
                        ok: true,
                        summary: "ok".to_owned(),
                        call_id: Some(format!("sc_{n}")),
                    },
                })?,
            ));
        }
        steps.push(Step::Line(
            LogStream::Stdout,
            sub_line(&SubAgentStreamEvent::Activity {
                cli_ref: "s1".to_owned(),
                event: HarnessStreamEvent::Reasoning {
                    text: "Checked AST nodes.".to_owned(),
                },
            })?,
        ));
        steps.push(Step::SignalAndWait(
            Arc::clone(&mid_ready),
            Arc::clone(&mid_resume),
        ));
        steps.push(Step::Sleep(Duration::from_millis(550)));
        steps.push(Step::Line(
            LogStream::Stdout,
            sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                cli_ref: "s1_child".to_owned(),
                ok: Some(true),
                result: Some("PRIVATE_RESULT_CHILD".to_owned()),
                tokens: Some(tokens(25, 5)),
                ..SubAgentEnd::default()
            }))?,
        ));
        steps.push(Step::Line(
            LogStream::Stdout,
            sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                cli_ref: "s1".to_owned(),
                ok: Some(true),
                result: Some("PRIVATE_RESULT_S1".to_owned()),
                tokens: Some(tokens(75, 15)),
                ..SubAgentEnd::default()
            }))?,
        ));
        steps.push(Step::Line(
            LogStream::Stdout,
            stream_line(&HarnessStreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 400,
                    output_tokens: 50,
                },
                scope: UsageScope::Total,
                model: Some("m-main".to_owned()),
                cache_write_tokens: None,
                cached_input_tokens: None,
                reasoning_tokens: None,
                cost_usd: None,
                not_reported: None,
            })?,
        ));
        steps.push(Step::Sleep(Duration::from_millis(550)));

        let runner = make_runner(
            Arc::new(reg.clone()),
            ScriptedAttempts::one(steps, Ending::Exit(0)),
            &["sub-inc"],
        );
        let mut plan = make_plan(&ws, "inv_live_06c", "sub-inc", Some("ses_live"))?;
        plan.budgets.max_turns = NonZeroU32::new(1);

        let events = Arc::clone(store.db().event_store());
        let mut durable_rx = events.subscribe();
        let mut eph_rx = events.subscribe_ephemeral();

        let store_for_run = Arc::clone(&store);
        let handle = tokio::spawn(async move {
            runner
                .run(
                    &store_for_run,
                    InvocationRequest {
                        plan,
                        owned_paths: None,
                        check_command: None,
                        publish_node_events: true,
                        cancel: CancellationToken::new(),
                        coordinator: None,
                    },
                )
                .await
        });

        // Wait until the burst has run and Verify DB rows were ALREADY persisted when
        // `SubagentStarted` arrived on the broadcast stream.
        tokio::time::timeout(Duration::from_secs(15), mid_ready.notified()).await?;
        let mut started_ids = Vec::new();
        while started_ids.len() < 2 {
            let ev = tokio::time::timeout(Duration::from_secs(5), durable_rx.recv()).await??;
            if let EventPayload::Session(SessionEvent::SubagentStarted {
                parent_invocation_id,
                subagent_id,
                sub_run,
                ..
            }) = ev.payload
            {
                assert_eq!(parent_invocation_id, "inv_live_06c");
                let bare = sub_run.ok_or("missing sub_run on SubagentStarted")?;
                assert_eq!((&bare.prompt, &bare.result), (&None, &None));
                let stored_row = store
                    .db()
                    .get_sub_run(&SubRunId::new(&subagent_id))
                    .await?
                    .ok_or("DB row must exist BEFORE SubagentStarted is broadcast")?;
                assert!(stored_row.sub_run.prompt.is_some());
                started_ids.push(subagent_id);
            }
        }
        let mid_inside = inside(&router, &daemon, "inv_live_06c").await?;
        assert_eq!(mid_inside.sub_runs.len(), 2);
        assert_eq!(mid_inside.sub_runs[0].state, SubRunState::Working);

        mid_resume.notify_waiters();
        let result: InvocationResult =
            tokio::time::timeout(Duration::from_secs(15), handle).await??;
        assert_eq!(result.error_class, None, "{:?}", result.error_message);

        // Verify `SubagentEnded` events also see their ended DB rows and omit prompt/result,
        // and verify durable event ordering.
        let replayed = events
            .replay(
                &EventFilter {
                    session_id: Some(SessionId::new("ses_live")),
                    run_id: None,
                },
                0,
                200,
            )
            .await?;
        let mut tags = Vec::new();
        for ev in &replayed {
            if let EventPayload::Session(sev) = &ev.payload {
                if matches!(sev, SessionEvent::InvocationStarted { .. }) {
                    tags.push("inv_started");
                } else if let SessionEvent::SubagentStarted { sub_run, .. } = sev {
                    let r = sub_run.as_ref().ok_or("started sub_run")?;
                    assert!(r.prompt.is_none() && r.result.is_none());
                    tags.push("sub_started");
                } else if let SessionEvent::SubagentEnded {
                    succeeded, sub_run, ..
                } = sev
                {
                    assert!(*succeeded);
                    let r = sub_run.as_ref().ok_or("ended sub_run")?;
                    assert!(r.prompt.is_none() && r.result.is_none());
                    assert_eq!(r.state, SubRunState::Done);
                    tags.push("sub_ended");
                } else if matches!(sev, SessionEvent::UsageRecorded { .. }) {
                    tags.push("usage");
                } else if matches!(sev, SessionEvent::InvocationFinished { .. }) {
                    tags.push("inv_finished");
                }
            }
        }
        assert_eq!(
            tags,
            [
                "inv_started",
                "sub_started",
                "sub_started",
                "sub_ended",
                "sub_ended",
                "usage",
                "inv_finished"
            ]
        );

        // Ephemeral `InsideChanged` frames: throttled across the 18-event burst and never stored.
        let mut inside_frames: Vec<(i64, InsideChangedEvent)> = Vec::new();
        while let Ok(frame) = eph_rx.try_recv() {
            let EphemeralEvent {
                invocation_id,
                ts_utc_ms,
                payload: EphemeralPayload::InsideChanged(body),
                ..
            } = frame
            else {
                continue;
            };
            if invocation_id == "inv_live_06c" {
                inside_frames.push((ts_utc_ms, body));
            }
        }
        assert!(
            inside_frames.len() >= 2 && inside_frames.len() <= 4,
            "expected 2..=4 throttled InsideChanged frames for 21 sub-agent events, got {inside_frames:?}"
        );
        assert!(inside_frames[0].1.active_subagents >= 1);
        assert_eq!(
            inside_frames.last().map(|(_, b)| b.active_subagents),
            Some(0)
        );
        let stored_inside_frames: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE payload_json LIKE '%inside_changed%'
             OR payload_json LIKE '%active_subagents%'",
        )
        .fetch_one(store.db().pool())
        .await?;
        assert_eq!(
            stored_inside_frames, 0,
            "InsideChanged must never be stored"
        );

        // Full detail route returns prompt, result, tool_calls and transcript.
        let s1_id = &started_ids[0];
        let (status, raw) = get(&router, &daemon, &format!("/api/sub-runs/{s1_id}")).await?;
        assert_eq!(status, StatusCode::OK);
        let detail: SubRunDetailResponse = serde_json::from_slice(&raw)?;
        assert_eq!(detail.sub_run.prompt.as_deref(), Some("PRIVATE_PROMPT_S1"));
        assert_eq!(detail.sub_run.result.as_deref(), Some("PRIVATE_RESULT_S1"));
        assert_eq!(detail.tool_calls.len(), 8);
        assert_eq!(detail.transcript.as_deref(), Some("Checked AST nodes."));

        // Standalone flow run (`session_id: None`) writes `sub_runs` and emits ephemeral
        // `InsideChanged` without emitting any durable `SessionEvent`.
        let before_seq = events.last_seq().await?;
        let standalone_runner = make_runner(
            Arc::new(reg),
            ScriptedAttempts::one(
                vec![
                    Step::Line(
                        LogStream::Stdout,
                        sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                            cli_ref: "solo".to_owned(),
                            ..SubAgentStart::default()
                        }))?,
                    ),
                    Step::Line(
                        LogStream::Stdout,
                        sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                            cli_ref: "solo".to_owned(),
                            ok: Some(true),
                            ..SubAgentEnd::default()
                        }))?,
                    ),
                ],
                Ending::Exit(0),
            ),
            &["sub-inc"],
        );
        let solo_res = standalone_runner
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_solo", "sub-inc", None)?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: false,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(solo_res.error_class, None);
        assert_eq!(
            events.last_seq().await?,
            before_seq,
            "standalone run outside a session must emit no session events"
        );
        let solo_inside = inside(&router, &daemon, "inv_solo").await?;
        assert_eq!(
            (solo_inside.recorded, solo_inside.sub_runs.len()),
            (true, 1)
        );

        daemon.shutdown().await;
        Ok(())
    }

    /// A sub-agent's tool name and input are masked in its `inside_changed` frame as the
    /// parent's are in its progress frame, and the reads of its inside carry no key either.
    #[tokio::test]
    async fn a_key_in_a_sub_agent_action_reaches_no_inside_frame_and_no_read() -> TestResult {
        use flow_contracts::LiveWorkerState;

        // The `sk-` key shape of definitions/secret-patterns.json.
        const KEY: &str = "sk-ant-api03-InsideFrameKey0123456789";
        let leaks = |text: &str| text.contains(KEY) || text.contains("InsideFrameKey");
        let (reg, _) = TestRegistry::default().with(
            "sub-key",
            false,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (_tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;
        let (ready, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let cli_ref = format!("task {KEY}");
        let steps = vec![
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: cli_ref.clone(),
                    name: Some(format!("Reader {KEY}")),
                    ..SubAgentStart::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Activity {
                    cli_ref,
                    event: HarnessStreamEvent::ToolCall {
                        name: KEY.to_owned(),
                        summary: format!("curl -H 'Authorization: Bearer {KEY}'"),
                        call_id: Some("k1".to_owned()),
                    },
                })?,
            ),
            // Past the 500 ms pacing: the frame with the action goes out before the pause.
            Step::Sleep(Duration::from_millis(700)),
            Step::SignalAndWait(Arc::clone(&ready), Arc::clone(&resume)),
        ];
        let runner = make_runner(
            Arc::new(reg),
            ScriptedAttempts::one(steps, Ending::Exit(0)),
            &["sub-key"],
        );
        let plan = make_plan(&ws, "inv_key", "sub-key", None)?;
        let mut eph_rx = store.db().event_store().subscribe_ephemeral();
        let store_for_run = Arc::clone(&store);
        let handle = tokio::spawn(async move {
            runner
                .run(
                    &store_for_run,
                    InvocationRequest {
                        plan,
                        owned_paths: None,
                        check_command: None,
                        publish_node_events: true,
                        cancel: CancellationToken::new(),
                        coordinator: None,
                    },
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(15), ready.notified()).await?;

        let mut actions = Vec::new();
        while let Ok(frame) = eph_rx.try_recv() {
            if frame.invocation_id != "inv_key" {
                continue;
            }
            let encoded = serde_json::to_string(&frame)?;
            assert!(!leaks(&encoded), "a frame carries the key: {encoded}");
            if let EphemeralPayload::InsideChanged(body) = frame.payload {
                actions.extend(body.working.into_iter().filter_map(|w| {
                    let tool = matches!(w.state, LiveWorkerState::ToolCall { .. });
                    w.last_action.filter(|_| tool)
                }));
            }
        }
        // The action reached the frame, masked rather than left out.
        assert!(
            actions.iter().any(|a| a.contains("curl")),
            "no inside frame with the action: {actions:?}"
        );
        let (status, mid) = get(&router, &daemon, "/api/invocations/inv_key/inside").await?;
        assert_eq!(status, StatusCode::OK);
        let mid_text = String::from_utf8_lossy(&mid);
        assert!(!leaks(&mid_text), "GET inside carries the key: {mid_text}");
        let tree: flow_contracts::InvocationInsideResponse = serde_json::from_slice(&mid)?;
        let sub_id = tree
            .sub_runs
            .first()
            .map(|r| r.id.clone())
            .ok_or("no sub-agent")?;
        let (status, detail) = get(&router, &daemon, &format!("/api/sub-runs/{sub_id}")).await?;
        assert_eq!(status, StatusCode::OK);
        assert!(!leaks(&String::from_utf8_lossy(&detail)));

        resume.notify_waiters();
        let result: InvocationResult =
            tokio::time::timeout(Duration::from_secs(15), handle).await??;
        assert_eq!(result.error_class, None, "{:?}", result.error_message);
        let (_, ended) = get(&router, &daemon, "/api/invocations/inv_key/inside").await?;
        assert!(!leaks(&String::from_utf8_lossy(&ended)));
        daemon.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_cancelled_run_closes_its_partial_tree_as_stopped_with_run_and_fallbacks_join_attempts()
    -> TestResult {
        let (reg, _) = TestRegistry::default().with(
            "primary-sep",
            false,
            SubAgentTokenAccounting::AddedSeparately,
        );
        let (reg, _) = reg.with(
            "fallback-inc",
            true,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (_tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;

        // 1. Cancelled run with a partial nested tree: p1 (open, partial delta tokens),
        // c_done (already ended Done), c_live (open, no tokens).
        let ready = Arc::new(Notify::new());
        let never = Arc::new(Notify::new());
        let cancel_steps = vec![
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "p1".to_owned(),
                    name: Some("Parent".to_owned()),
                    ..SubAgentStart::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Activity {
                    cli_ref: "p1".to_owned(),
                    event: HarnessStreamEvent::Usage {
                        usage: TokenUsage {
                            input_tokens: 40,
                            output_tokens: 10,
                        },
                        scope: UsageScope::Delta,
                        model: None,
                        cache_write_tokens: None,
                        cached_input_tokens: None,
                        reasoning_tokens: None,
                        cost_usd: None,
                        not_reported: None,
                    },
                })?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "c_done".to_owned(),
                    parent_cli_ref: Some("p1".to_owned()),
                    ..SubAgentStart::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: "c_done".to_owned(),
                    ok: Some(true),
                    tokens: Some(tokens(20, 5)),
                    ..SubAgentEnd::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "c_live".to_owned(),
                    parent_cli_ref: Some("p1".to_owned()),
                    ..SubAgentStart::default()
                }))?,
            ),
            Step::SignalAndWait(Arc::clone(&ready), never),
            Step::WaitCancel,
        ];
        let runner = make_runner(
            Arc::new(reg.clone()),
            ScriptedAttempts::one(cancel_steps, Ending::Exit(0)),
            &["primary-sep", "fallback-inc"],
        );
        let cancel = CancellationToken::new();
        let store_run = Arc::clone(&store);
        let plan = make_plan(&ws, "inv_cancel_tree", "primary-sep", Some("ses_cancel"))?;
        let cancel_child = cancel.clone();
        let handle = tokio::spawn(async move {
            runner
                .run(
                    &store_run,
                    InvocationRequest {
                        plan,
                        owned_paths: None,
                        check_command: None,
                        publish_node_events: true,
                        cancel: cancel_child,
                        coordinator: None,
                    },
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(15), ready.notified()).await?;
        cancel.cancel();
        let cancelled = tokio::time::timeout(Duration::from_secs(15), handle).await??;
        assert_eq!(cancelled.error_class, Some(AdapterErrorClass::Cancelled));

        let tree = inside(&router, &daemon, "inv_cancel_tree").await?;
        assert!(tree.recorded);
        let mut summary: Vec<_> = tree
            .sub_runs
            .iter()
            .map(|r| {
                (
                    r.cli_ref.as_deref(),
                    r.depth,
                    r.state,
                    r.tokens_incomplete,
                    r.tokens,
                    r.ended_at_utc_ms.is_some(),
                )
            })
            .collect();
        summary.sort_by_key(|r| (r.1, r.0));
        assert_eq!(
            summary,
            [
                (
                    Some("p1"),
                    1,
                    SubRunState::StoppedWithRun,
                    true,
                    Some(tokens(40, 10)),
                    true
                ),
                (
                    Some("c_done"),
                    2,
                    SubRunState::Done,
                    false,
                    Some(tokens(20, 5)),
                    true
                ),
                (
                    Some("c_live"),
                    2,
                    SubRunState::StoppedWithRun,
                    true,
                    None,
                    true
                ),
            ]
        );

        // 2. Fallback across two attempts: attempt 1 (`primary-sep`, AddedSeparately) starts `t1`
        // (30/10) + parent 100/20 then hits quota; attempt 2 (`fallback-inc`, IncludedInParent)
        // starts `t1` (50/15) + parent 200/40 and exits 0.
        let attempt_1 = (
            vec![
                Step::Line(
                    LogStream::Stdout,
                    sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref: "t1".to_owned(),
                        ..SubAgentStart::default()
                    }))?,
                ),
                Step::Line(
                    LogStream::Stdout,
                    sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                        cli_ref: "t1".to_owned(),
                        ok: Some(true),
                        tokens: Some(tokens(30, 10)),
                        ..SubAgentEnd::default()
                    }))?,
                ),
                Step::Line(
                    LogStream::Stdout,
                    stream_line(&HarnessStreamEvent::Usage {
                        usage: TokenUsage {
                            input_tokens: 100,
                            output_tokens: 20,
                        },
                        scope: UsageScope::Total,
                        model: Some("m-main".to_owned()),
                        cache_write_tokens: None,
                        cached_input_tokens: None,
                        reasoning_tokens: None,
                        cost_usd: None,
                        not_reported: None,
                    })?,
                ),
            ],
            Ending::Quota(1),
        );
        let attempt_2 = (
            vec![
                Step::Line(
                    LogStream::Stdout,
                    sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref: "t1".to_owned(),
                        ..SubAgentStart::default()
                    }))?,
                ),
                Step::Line(
                    LogStream::Stdout,
                    sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                        cli_ref: "t1".to_owned(),
                        ok: Some(true),
                        tokens: Some(tokens(50, 15)),
                        ..SubAgentEnd::default()
                    }))?,
                ),
                Step::Line(
                    LogStream::Stdout,
                    stream_line(&HarnessStreamEvent::Usage {
                        usage: TokenUsage {
                            input_tokens: 200,
                            output_tokens: 40,
                        },
                        scope: UsageScope::Total,
                        model: Some("m-main".to_owned()),
                        cache_write_tokens: None,
                        cached_input_tokens: None,
                        reasoning_tokens: None,
                        cost_usd: None,
                        not_reported: None,
                    })?,
                ),
            ],
            Ending::Exit(0),
        );
        let fb_runner = make_runner(
            Arc::new(reg),
            ScriptedAttempts::many(vec![attempt_1, attempt_2]),
            &["primary-sep", "fallback-inc"],
        );
        let mut fb_plan = make_plan(&ws, "inv_fb_join", "primary-sep", Some("ses_fb"))?;
        fb_plan.agent_snapshot.fallbacks = Some(serde_json::from_value::<FallbackList>(json!([
            { "harness_id": "fallback-inc", "model": "m-main" }
        ]))?);
        let fb_res = fb_runner
            .run(
                &store,
                InvocationRequest {
                    plan: fb_plan,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(fb_res.error_class, None, "{:?}", fb_res.error_message);
        // Attempt 1: 100/20 + 30/10 (added separately) = 130/30; Attempt 2: 200/40 (included) = 330/70.
        assert_eq!(invocation_totals(&store, "inv_fb_join").await?, (330, 70));
        let fb_inside = inside(&router, &daemon, "inv_fb_join").await?;
        assert_eq!(fb_inside.sub_runs.len(), 2);
        let fb_usage = fb_inside.usage.ok_or("joined usage")?;
        assert_eq!(
            (
                fb_usage.sub_agents,
                fb_usage.reported,
                fb_usage.accounting,
                fb_usage.tokens
            ),
            (
                2,
                2,
                SubAgentTokenAccounting::AddedSeparately,
                Some(tokens(80, 25))
            )
        );

        daemon.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn token_reconciliation_counts_every_token_once_across_all_accounting_modes() -> TestResult
    {
        let (reg, _) = TestRegistry::default().with(
            "mode-inc",
            true,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (reg, _) = reg.with("mode-sep", false, SubAgentTokenAccounting::AddedSeparately);
        let (reg, _) = reg.with("mode-unrep", false, SubAgentTokenAccounting::NotReported);
        let (_tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;
        let reg_arc: Arc<dyn HarnessRegistry> = Arc::new(reg);
        let all_ids = ["mode-inc", "mode-sep", "mode-unrep"];

        // 1. IncludedInParent: earlier model-named delta + unnamed whole-run Total + sub-agent
        // tokens -> neither the earlier delta nor the sub-agent is double-counted.
        let inc_steps = vec![
            Step::Line(
                LogStream::Stdout,
                stream_line(&HarnessStreamEvent::Usage {
                    usage: TokenUsage {
                        input_tokens: 200,
                        output_tokens: 20,
                    },
                    scope: UsageScope::Delta,
                    model: Some("m-dated".to_owned()),
                    cache_write_tokens: None,
                    cached_input_tokens: None,
                    reasoning_tokens: None,
                    cost_usd: None,
                    not_reported: None,
                })?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "s1".to_owned(),
                    model: Some("m-fast".to_owned()),
                    ..SubAgentStart::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: "s1".to_owned(),
                    ok: Some(true),
                    tokens: Some(tokens(100, 20)),
                    ..SubAgentEnd::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                stream_line(&HarnessStreamEvent::Usage {
                    usage: TokenUsage {
                        input_tokens: 600,
                        output_tokens: 70,
                    },
                    scope: UsageScope::Total,
                    model: None,
                    cache_write_tokens: None,
                    cached_input_tokens: None,
                    reasoning_tokens: None,
                    cost_usd: None,
                    not_reported: None,
                })?,
            ),
        ];
        let r_inc = make_runner(
            Arc::clone(&reg_arc),
            ScriptedAttempts::one(inc_steps, Ending::Exit(0)),
            &all_ids,
        );
        let res = r_inc
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_mode_inc", "mode-inc", Some("ses_m"))?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(res.error_class, None);
        assert_eq!(invocation_totals(&store, "inv_mode_inc").await?, (600, 70));
        assert_eq!(
            model_usage_rows(&store, "inv_mode_inc").await?,
            vec![("m-main".to_owned(), 600, 70)]
        );
        let inc_inside = inside(&router, &daemon, "inv_mode_inc").await?;
        let inc_u = inc_inside.usage.ok_or("inc usage")?;
        assert_eq!(
            (inc_u.accounting, inc_u.tokens),
            (
                SubAgentTokenAccounting::IncludedInParent,
                Some(tokens(100, 20))
            )
        );

        // 2. AddedSeparately (all sub-agents reported): each sub-agent added once at end.
        let sep_steps = vec![
            Step::Line(
                LogStream::Stdout,
                stream_line(&HarnessStreamEvent::Usage {
                    usage: TokenUsage {
                        input_tokens: 500,
                        output_tokens: 50,
                    },
                    scope: UsageScope::Total,
                    model: Some("m-main".to_owned()),
                    cache_write_tokens: None,
                    cached_input_tokens: None,
                    reasoning_tokens: None,
                    cost_usd: None,
                    not_reported: None,
                })?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: "a".to_owned(),
                    ok: Some(true),
                    model: Some("m-fast".to_owned()),
                    tokens: Some(tokens(100, 20)),
                    ..SubAgentEnd::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: "b".to_owned(),
                    ok: Some(true),
                    tokens: Some(tokens(40, 10)),
                    ..SubAgentEnd::default()
                }))?,
            ),
        ];
        let r_sep = make_runner(
            Arc::clone(&reg_arc),
            ScriptedAttempts::one(sep_steps, Ending::Exit(0)),
            &all_ids,
        );
        r_sep
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_mode_sep", "mode-sep", Some("ses_m"))?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(invocation_totals(&store, "inv_mode_sep").await?, (640, 80));
        assert_eq!(
            model_usage_rows(&store, "inv_mode_sep").await?,
            vec![
                ("m-fast".to_owned(), 100, 20),
                ("m-main".to_owned(), 540, 60),
            ]
        );
        let sep_inside = inside(&router, &daemon, "inv_mode_sep").await?;
        let sep_u = sep_inside.usage.ok_or("sep usage")?;
        assert_eq!(
            (sep_u.accounting, sep_u.tokens),
            (
                SubAgentTokenAccounting::AddedSeparately,
                Some(tokens(140, 30))
            )
        );

        // 3. NotReported: nothing added even if a sub-agent gave tokens or stayed open.
        let unrep_steps = vec![
            Step::Line(
                LogStream::Stdout,
                stream_line(&HarnessStreamEvent::Usage {
                    usage: TokenUsage {
                        input_tokens: 400,
                        output_tokens: 40,
                    },
                    scope: UsageScope::Total,
                    model: None,
                    cache_write_tokens: None,
                    cached_input_tokens: None,
                    reasoning_tokens: None,
                    cost_usd: None,
                    not_reported: None,
                })?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "u1".to_owned(),
                    ..SubAgentStart::default()
                }))?,
            ),
        ];
        let r_unrep = make_runner(
            Arc::clone(&reg_arc),
            ScriptedAttempts::one(unrep_steps, Ending::Exit(0)),
            &all_ids,
        );
        r_unrep
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_mode_unrep", "mode-unrep", Some("ses_m"))?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(
            invocation_totals(&store, "inv_mode_unrep").await?,
            (400, 40)
        );
        let unrep_inside = inside(&router, &daemon, "inv_mode_unrep").await?;
        assert_eq!(
            unrep_inside.sub_runs.first().map(|r| r.state),
            Some(SubRunState::EndNotReported)
        );
        assert_eq!(
            unrep_inside.usage.map(|u| u.accounting),
            Some(SubAgentTokenAccounting::NotReported)
        );

        // 4. AddedSeparately with a silent sub-agent: adds the reported sub-agent once and
        // lowers the invocation's `sub_agent_accounting` to `NotReported`.
        let sep_silent_steps = vec![
            Step::Line(
                LogStream::Stdout,
                stream_line(&HarnessStreamEvent::Usage {
                    usage: TokenUsage {
                        input_tokens: 500,
                        output_tokens: 50,
                    },
                    scope: UsageScope::Total,
                    model: Some("m-main".to_owned()),
                    cache_write_tokens: None,
                    cached_input_tokens: None,
                    reasoning_tokens: None,
                    cost_usd: None,
                    not_reported: None,
                })?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: "loud".to_owned(),
                    ok: Some(true),
                    tokens: Some(tokens(100, 20)),
                    ..SubAgentEnd::default()
                }))?,
            ),
            Step::Line(
                LogStream::Stdout,
                sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: "silent".to_owned(),
                    ok: Some(true),
                    tokens: None,
                    ..SubAgentEnd::default()
                }))?,
            ),
        ];
        let r_silent = make_runner(
            Arc::clone(&reg_arc),
            ScriptedAttempts::one(sep_silent_steps, Ending::Exit(0)),
            &all_ids,
        );
        r_silent
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_mode_sep_silent", "mode-sep", Some("ses_m"))?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(
            invocation_totals(&store, "inv_mode_sep_silent").await?,
            (600, 70)
        );
        let silent_inside = inside(&router, &daemon, "inv_mode_sep_silent").await?;
        let silent_u = silent_inside.usage.ok_or("silent usage")?;
        assert_eq!(
            (silent_u.sub_agents, silent_u.reported, silent_u.accounting),
            (2, 1, SubAgentTokenAccounting::NotReported)
        );

        daemon.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn explicit_sub_agents_off_passes_cli_switch_only_when_supported_and_records_started_while_off()
    -> TestResult {
        let (reg, seen_noswitch) = TestRegistry::default().with(
            "cli-noswitch",
            false,
            SubAgentTokenAccounting::NotReported,
        );
        let (reg, seen_switch) = reg.with(
            "cli-switch",
            true,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (_tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;
        let reg_arc: Arc<dyn HarnessRegistry> = Arc::new(reg);

        let profile = |id: &str, provider: &str| -> TestResult<AgentProfile> {
            Ok(serde_json::from_value(json!({
                "id": id, "project_id": null, "name": id, "role": "Dev", "avatar_cas_hash": null,
                "runtime": {
                    "runtime_kind": "cli_harness", "provider": provider, "model": "m-main",
                    "system_prompt": "", "main_prompt": "Work",
                    "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] }
                },
                "output_contract": { "kind": "any" },
                "budgets": { "timeout_secs": 120, "max_turns": null, "max_consults": null },
                "created_at_utc_ms": 1, "updated_at_utc_ms": 1
            }))?)
        };

        // Plan a bound flow node on `cli-noswitch` (`harness_capabilities().sub_agents == false`)
        // with explicit `AgentOverride.sub_agents = Some(false)` through `plan_nodes` +
        // `InvocationBridge`: `build_invocation` must receive `None`, yet the stored invocation
        // must record `sub_agents_setting = Some(false)` and `started_while_off = true` without
        // failing the run.
        let flow = FlowGraph {
            id: FlowId::from("flow_off"),
            name: "Off".to_owned(),
            description: String::new(),
            nodes: vec![FlowNode {
                id: NodeId::new("n_off"),
                label: "Off".to_owned(),
                position: NodePosition::default(),
                kind: NodeKind::Harness {
                    cli_bin: "/nonexistent/prometheon-test/cli-noswitch".to_owned(),
                    args_template: Vec::new(),
                    prompt_template: "Work".to_owned(),
                    output_globs: Vec::new(),
                    agent_id: Some(AgentId::new("agt_noswitch")),
                    harness_id: Some(HarnessId::new("cli-noswitch")),
                    env: None,
                    stdin: None,
                    scratch_files: None,
                    static_vars: None,
                },
                inputs: Vec::new(),
                outputs: Vec::new(),
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };
        let agents = BTreeMap::from([(
            AgentId::new("agt_noswitch"),
            profile("agt_noswitch", "cli-noswitch")?,
        )]);
        let overrides = BTreeMap::from([(
            NodeId::new("n_off"),
            AgentOverride {
                sub_agents: Some(false),
                ..AgentOverride::default()
            },
        )]);
        let changes = flow_engine::RunAgentChanges::default();
        let planned = plan_nodes(&flow, &agents, &overrides, reg_arc.as_ref(), changes);
        assert_eq!(
            planned
                .get(&NodeId::new("n_off"))
                .and_then(|p| p.sub_agents),
            Some(false)
        );

        let sub_steps = || -> TestResult<Vec<Step>> {
            Ok(vec![
                Step::Line(
                    LogStream::Stdout,
                    sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref: "rogue".to_owned(),
                        ..SubAgentStart::default()
                    }))?,
                ),
                Step::Line(
                    LogStream::Stdout,
                    sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
                        cli_ref: "rogue".to_owned(),
                        ok: Some(true),
                        ..SubAgentEnd::default()
                    }))?,
                ),
            ])
        };

        let bridge_runner = make_runner(
            Arc::clone(&reg_arc),
            ScriptedAttempts::one(sub_steps()?, Ending::Exit(0)),
            &["cli-noswitch", "cli-switch"],
        );
        let bridge = InvocationBridge::new(bridge_runner, Arc::clone(&store), planned);
        let (log_tx, _log_rx) = tokio::sync::mpsc::channel(16);
        let outcome = bridge
            .execute(
                HarnessRequest {
                    run_id: RunId::new("run_bridge_off"),
                    node_id: NodeId::new("n_off"),
                    iteration: 1,
                    harness_id: Some(HarnessId::new("cli-noswitch")),
                    command_line: HarnessCommandLine {
                        program: "/nonexistent/prometheon-test/cli-noswitch".to_owned(),
                        ..HarnessCommandLine::default()
                    },
                    output_globs: Vec::new(),
                    workdir: ws.clone(),
                    scratch_dir: ws.join(".scratch"),
                    log_file: ws.join("bridge.log"),
                    inputs: BTreeMap::new(),
                    tool_access: None,
                },
                log_tx,
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(outcome.exit_code, 0);

        let bridge_inv_id: String = sqlx::query_scalar(
            "SELECT id FROM invocations WHERE run_id = 'run_bridge_off' LIMIT 1",
        )
        .fetch_one(store.db().pool())
        .await?;
        let bridge_inside = inside(&router, &daemon, &bridge_inv_id).await?;
        // The CLI offers no switch, so it was asked nothing: the record says so (EPC-012 R2).
        assert_eq!(
            (
                bridge_inside.recorded,
                bridge_inside.started_while_off,
                bridge_inside.sub_runs.len()
            ),
            (true, false, 1)
        );
        // `cli-noswitch` has `harness_capabilities().sub_agents == false`, so `build_invocation`
        // receives `None` both for an explicit `Work + Some(false)` layer and for `Consult`. A
        // consult's plan says off (as every consult and chat reply does), its CLI starts one
        // anyway, and nothing reads "turned off for this agent".
        let mut consult_noswitch =
            make_plan(&ws, "inv_nosw_consult", "cli-noswitch", Some("ses_sw"))?;
        consult_noswitch.kind = InvocationKind::Consult;
        consult_noswitch.invocation.sub_agents = Some(false);
        let runner_nosw = make_runner(
            Arc::clone(&reg_arc),
            ScriptedAttempts::one(sub_steps()?, Ending::Exit(0)),
            &["cli-noswitch", "cli-switch"],
        );
        let res_nosw = runner_nosw
            .run(
                &store,
                InvocationRequest {
                    plan: consult_noswitch,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(res_nosw.error_class, None);
        assert_eq!(
            seen_noswitch.lock().map_or_default(|v| v.clone()),
            vec![None, None]
        );
        let consult_inside = inside(&router, &daemon, "inv_nosw_consult").await?;
        assert_eq!(
            (
                consult_inside.started_while_off,
                consult_inside.sub_runs.len()
            ),
            (false, 1)
        );

        // Now verify `cli-switch` (`harness_capabilities().sub_agents == true`) across
        // `(Work + Some(false))`, `(Work + None)`, `(Work + Some(true))`, and `(Consult + None)`.
        let cases = [
            ("inv_sw_off", InvocationKind::Work, Some(false), true),
            ("inv_sw_unset", InvocationKind::Work, None, false),
            ("inv_sw_on", InvocationKind::Work, Some(true), false),
            ("inv_sw_consult", InvocationKind::Consult, None, false),
        ];
        for (id, kind, setting, warns) in cases {
            let mut p = make_plan(&ws, id, "cli-switch", Some("ses_sw"))?;
            p.kind = kind;
            p.invocation.sub_agents = setting;
            let steps = if kind == InvocationKind::Consult {
                Vec::new()
            } else {
                sub_steps()?
            };
            let runner = make_runner(
                Arc::clone(&reg_arc),
                ScriptedAttempts::one(steps, Ending::Exit(0)),
                &["cli-noswitch", "cli-switch"],
            );
            let res = runner
                .run(
                    &store,
                    InvocationRequest {
                        plan: p,
                        owned_paths: None,
                        check_command: None,
                        publish_node_events: true,
                        cancel: CancellationToken::new(),
                        coordinator: None,
                    },
                )
                .await;
            assert_eq!(res.error_class, None, "{id}");
            let ans = inside(&router, &daemon, id).await?;
            assert_eq!(ans.started_while_off, warns, "{id}");
        }
        assert_eq!(
            seen_switch.lock().map_or_default(|v| v.clone()),
            vec![Some(false), None, Some(true), Some(false)]
        );

        daemon.shutdown().await;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_spawned_fake_cli_process_folds_its_sub_agent_stream_end_to_end() -> TestResult {
        use std::os::unix::fs::PermissionsExt;

        use flow_contracts::{CliProviderDetector, HarnessDetection, LoginState};
        use flow_daemon::HarnessDetectionCache;
        use flow_harnesses::HeadlessHarnessAdapter;

        struct At(PathBuf);

        #[async_trait]
        impl CliProviderDetector for At {
            async fn detect(&self) -> Vec<HarnessDetection> {
                vec![HarnessDetection {
                    harness_id: HarnessId::new("sub-proc"),
                    installed: true,
                    version: None,
                    resolved_path: Some(self.0.clone()),
                    login: LoginState::Unknown,
                    checked_versions: None,
                    checked_version_notice: None,
                }]
            }
        }

        let (reg, _) = TestRegistry::default().with(
            "sub-proc",
            false,
            SubAgentTokenAccounting::AddedSeparately,
        );
        let (tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;
        let line_start = sub_line(&SubAgentStreamEvent::Started(SubAgentStart {
            cli_ref: "proc_1".to_owned(),
            name: Some("Shell Subagent".to_owned()),
            ..SubAgentStart::default()
        }))?;
        let line_end = sub_line(&SubAgentStreamEvent::Ended(SubAgentEnd {
            cli_ref: "proc_1".to_owned(),
            ok: Some(true),
            tokens: Some(tokens(15, 5)),
            ..SubAgentEnd::default()
        }))?;
        let line_parent = stream_line(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 85,
                output_tokens: 15,
            },
            scope: UsageScope::Total,
            model: Some("m-main".to_owned()),
            cache_write_tokens: None,
            cached_input_tokens: None,
            reasoning_tokens: None,
            cost_usd: None,
            not_reported: None,
        })?;
        let stream_file = tmp.path().join("proc.jsonl");
        std::fs::write(
            &stream_file,
            [line_start, line_end, line_parent].join("\n") + "\n",
        )?;
        let shim = tmp.path().join("sub-proc");
        std::fs::write(
            &shim,
            format!("#!/bin/sh\ncat '{}'\n", stream_file.display()),
        )?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;

        let reg_arc: Arc<dyn HarnessRegistry> = Arc::new(reg);
        let detection =
            HarnessDetectionCache::spawn_warmup(Arc::new(At(shim)), CancellationToken::new());
        let deadline = Instant::now() + Duration::from_secs(10);
        while detection
            .binary(&HarnessId::new("sub-proc"))
            .await
            .is_none()
            && Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let runner = InvocationRunner {
            environment: Default::default(),
            harnesses: Arc::clone(&reg_arc),
            adapter: Arc::new(HeadlessHarnessAdapter::with_registry(reg_arc)),
            tools: AgentToolService::default(),
            endpoint: ToolEndpoint {
                base_url: "http://127.0.0.1:9".to_owned(),
            },
            helper: PathBuf::from("/nonexistent/prometheon-tool"),
            data_dir: None,
            holds: None,
            detection: Some(detection),
        };
        // CONSUMPTION-06B: the run belongs to a real session, whose usage then names its sub-agent.
        let body = json!({"project_id": project_id(&router, &daemon).await?, "title": "Proc", "brief": "", "yolo_enabled": false, "turns": []});
        let (status, raw) = send(
            &router,
            daemon.addr(),
            Method::POST,
            "/api/sessions",
            Some(body),
        )
        .await?;
        assert!(status.is_success(), "{}", String::from_utf8_lossy(&raw));
        let session: serde_json::Value = serde_json::from_slice(&raw)?;
        let sid = session["id"].as_str().ok_or("no session id")?.to_owned();
        let res = runner
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_proc_e2e", "sub-proc", Some(&sid))?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(res.error_class, None, "{:?}", res.error_message);
        assert_eq!(invocation_totals(&store, "inv_proc_e2e").await?, (100, 20));
        let ans = inside(&router, &daemon, "inv_proc_e2e").await?;
        assert_eq!(ans.sub_runs.len(), 1);
        assert_eq!(ans.sub_runs[0].name.as_deref(), Some("Shell Subagent"));
        let (status, raw) = get(&router, &daemon, &format!("/api/sessions/{sid}/usage")).await?;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
        let report: flow_contracts::SessionUsageReport = serde_json::from_slice(&raw)?;
        // Added once to the run (100 + 20 = the run's 120 tokens), never counted again here.
        let share = report.sub_agents.ok_or("no sub-agent share")?;
        assert_eq!(
            (
                share.runs,
                share.sub_agents,
                share.added_tokens,
                share.included_tokens,
                share.not_reported_runs
            ),
            (1, 1, Some(20), None, 0)
        );
        // A run whose sub-agent reported nothing is "not reported", never 0 tokens.
        sqlx::query("UPDATE sub_runs SET tokens_reported = 0, input_tokens = NULL, output_tokens = NULL WHERE invocation_id = 'inv_proc_e2e'")
            .execute(store.db().pool())
            .await?;
        let (_, raw) = get(&router, &daemon, &format!("/api/sessions/{sid}/usage")).await?;
        let report: flow_contracts::SessionUsageReport = serde_json::from_slice(&raw)?;
        let share = report.sub_agents.ok_or("no sub-agent share")?;
        assert_eq!((share.added_tokens, share.not_reported_runs), (None, 1));

        daemon.shutdown().await;
        Ok(())
    }
}

/// UIFIX-SUBAGENTS: the fake Claude run with three sub-agents that the fake CLIs and the screen
/// captures play (`tests/fixtures/streams/claude-sub-agents.script.jsonl`), read by the real
/// Claude class: its sub-agents are stored as they ended (one failed), served with their tool
/// calls and answers, named in the live frames, and counted on the run's record.
mod sub_agents_shown {
    use std::sync::Arc;

    use flow_contracts::{
        EphemeralPayload, EventStore, HarnessDefinitionFile, HarnessRegistry, InvocationRecord,
        LogStream, SessionEvent, SubRunDetailResponse, SubRunMode, SubRunState,
    };
    use flow_harnesses::DefaultHarnessRegistry;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::inside_06c::{
        Ending, ScriptedAttempts, Step, make_plan, make_runner, setup_daemon_with_registry,
    };
    use super::{TestResult, get, inside, send};
    use axum::http::{Method, StatusCode};
    use flow_daemon::InvocationRequest;

    const SCRIPT: &str =
        include_str!("../../../tests/fixtures/streams/claude-sub-agents.script.jsonl");

    #[tokio::test]
    async fn the_fake_claude_run_stores_and_serves_its_three_sub_agents() -> TestResult {
        let claude = || -> TestResult<DefaultHarnessRegistry> {
            let file: HarnessDefinitionFile = serde_json::from_str(include_str!(
                "../../../definitions/harnesses/ClaudeCode.json"
            ))?;
            Ok(DefaultHarnessRegistry::new(vec![file]))
        };
        let reg: Arc<dyn HarnessRegistry> = Arc::new(claude()?);
        let (_tmp, ws, daemon, router, store) = setup_daemon_with_registry(claude()?).await?;
        let (_, raw) = get(&router, &daemon, "/api/projects").await?;
        let projects: serde_json::Value = serde_json::from_slice(&raw)?;
        let body = json!({"project_id": projects[0]["id"], "title": "Survey", "brief": "", "yolo_enabled": false, "turns": []});
        let (status, raw) = send(
            &router,
            daemon.addr(),
            Method::POST,
            "/api/sessions",
            Some(body),
        )
        .await?;
        assert!(status.is_success(), "{}", String::from_utf8_lossy(&raw));
        let sid = serde_json::from_slice::<serde_json::Value>(&raw)?["id"]
            .as_str()
            .ok_or("no session id")?
            .to_owned();
        // The CLI's lines as it prints them; the script's pauses (the fake CLI's own lines) are
        // played ten times faster, so the live frames (at most one each 500 ms) can follow.
        let steps: Vec<Step> = (SCRIPT.lines())
            .filter_map(|l| {
                let value: serde_json::Value = serde_json::from_str(l).ok()?;
                Some(match value["fake_cli"]["sleep_ms"].as_u64() {
                    Some(ms) => Step::Sleep(std::time::Duration::from_millis(ms / 10)),
                    None if value.get("fake_cli").is_some() => return None,
                    None => Step::Line(LogStream::Stdout, l.to_owned()),
                })
            })
            .collect();
        assert!(steps.len() > 40);
        let adapter = ScriptedAttempts::one(steps, Ending::Exit(0));
        let mut live = store.db().event_store().subscribe_ephemeral();
        let mut plan = make_plan(&ws, "inv_helpers", "ClaudeCode", Some(&sid))?;
        plan.agent_snapshot.harness_class = "ClaudeCodeHarness".to_owned();
        let runner = make_runner(reg, adapter, &["ClaudeCode"]);
        let res = runner
            .run(
                &store,
                InvocationRequest {
                    plan,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(res.error_class, None, "{:?}", res.error_message);

        let ans = inside(&router, &daemon, "inv_helpers").await?;
        assert!(ans.recorded && ans.cli_reports_sub_agents);
        let by_task = |task: &str| {
            (ans.sub_runs.iter())
                .find(|r| r.task.as_deref() == Some(task))
                .cloned()
                .ok_or(format!("no sub-agent '{task}' in {:?}", ans.sub_runs))
        };
        let map = by_task("Map the level files")?;
        let art = by_task("Check the sprite sizes")?;
        let snd = by_task("List the sound cues")?;
        assert_eq!(ans.sub_runs.len(), 3);
        let shape = |r: &flow_contracts::SubRunRecord| {
            (
                r.kind.clone(),
                r.state,
                r.mode,
                r.tool_calls,
                r.depth,
                r.ended_at_utc_ms.is_some(),
            )
        };
        assert_eq!(
            shape(&map),
            (
                Some("Explore".to_owned()),
                SubRunState::Done,
                SubRunMode::Sync,
                Some(3),
                1,
                true
            )
        );
        assert_eq!(
            shape(&art),
            (
                Some("general-purpose".to_owned()),
                SubRunState::Failed,
                SubRunMode::Sync,
                Some(3),
                1,
                true
            )
        );
        assert_eq!(
            shape(&snd),
            (
                Some("Explore".to_owned()),
                SubRunState::Done,
                SubRunMode::Background,
                Some(4),
                1,
                true
            )
        );
        // A list leaves the texts out; one sub-agent in full has its calls, prompt and answer.
        assert!(map.prompt.is_none() && map.result.is_none());
        let (status, raw) = get(
            &router,
            &daemon,
            &format!("/api/sub-runs/{}", art.id.as_str()),
        )
        .await?;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
        let detail: SubRunDetailResponse = serde_json::from_slice(&raw)?;
        let calls: Vec<(String, Option<bool>)> = (detail.tool_calls.iter())
            .map(|c| (c.name.clone(), c.ok))
            .collect();
        assert_eq!(
            calls,
            [
                ("Glob".to_owned(), Some(true)),
                ("Read".to_owned(), Some(true)),
                ("Read".to_owned(), Some(false))
            ]
        );
        assert!(
            (detail.tool_calls.iter()).any(|c| c
                .summary
                .as_deref()
                .is_some_and(|s| s.contains("slime.png"))),
            "{:?}",
            detail.tool_calls
        );
        assert!(
            detail
                .sub_run
                .result
                .as_deref()
                .is_some_and(|r| r.starts_with("Could not finish"))
        );
        assert!(
            detail
                .sub_run
                .prompt
                .as_deref()
                .is_some_and(|p| p.contains("32 by 32"))
        );

        // The run's record counts them, and the one that failed.
        let (_, raw) = get(
            &router,
            &daemon,
            &format!("/api/sessions/{sid}/invocations"),
        )
        .await?;
        let records: Vec<InvocationRecord> = serde_json::from_slice(&raw)?;
        let record = (records.iter())
            .find(|r| r.id == "inv_helpers")
            .ok_or("no record")?;
        assert_eq!(
            (record.sub_agent_count, record.sub_agents_failed),
            (Some(3), Some(1))
        );

        // The live frames name each sub-agent at work and count every one seen.
        let mut frames = Vec::new();
        while let Ok(ev) = live.try_recv() {
            if let EphemeralPayload::InsideChanged(frame) = ev.payload {
                frames.push(frame);
            }
        }
        assert!(
            (frames.iter()).any(|f| f.total_subagents == Some(3)
                && f.failed_subagents == Some(1)
                && f.active_subagents == 1),
            "{frames:?}"
        );
        assert!(
            (frames.iter())
                .flat_map(|f| &f.working)
                .any(|w| w.label.as_deref() == Some("Explore")
                    && w.task.as_deref() == Some("List the sound cues")
                    && w.started_at_utc_ms.is_some()),
            "{frames:?}"
        );

        // The session's events carry each start and end, the failed one as failed.
        let filter = flow_contracts::EventFilter {
            session_id: Some(flow_contracts::SessionId::new(sid.as_str())),
            run_id: None,
        };
        let events = store.db().event_store().replay(&filter, 0, 500).await?;
        let ended: Vec<bool> = (events.iter())
            .filter_map(|e| {
                if let flow_contracts::EventPayload::Session(SessionEvent::SubagentEnded {
                    succeeded,
                    ..
                }) = &e.payload
                {
                    Some(*succeeded)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ended.iter().filter(|ok| !**ok).count(), 1, "{ended:?}");
        assert_eq!(ended.len(), 3);
        daemon.shutdown().await;
        Ok(())
    }
}

/// INSIDE-06D: `AppSettings.process_watch`, `DaemonProcessWatchPolicy`, `run_processes` &
/// `processes_more` folding (skipping invalid command rows and preserving falling `processes_more`
/// values), post-cleanup `SessionEvent::ProcessLeftRunning` identity confirmation, program-name
/// zero-argument/env guarantee (HC2), and zero watched-process overhead without a policy.
mod inside_06d {
    use std::{
        path::{Path, PathBuf},
        sync::Arc,
        time::{Duration, Instant},
    };

    use async_trait::async_trait;
    use axum::http::{Method, StatusCode};
    use flow_contracts::{
        AppSettings, CliProviderDetector, EphemeralPayload, EventFilter, EventPayload, EventStore,
        HarnessDetection, HarnessId, HarnessInsideNote, HarnessRegistry, HarnessStreamEvent,
        LogStream, LoginState, ProcessEndedBy, ProcessKind, ProcessWatchPolicy,
        ProcessWatchSettings, RunProcessRecord, SessionEvent, SessionId, SubAgentTokenAccounting,
        TokenUsage, ToolEndpoint, UsageScope,
    };
    use flow_daemon::{
        AgentToolService, DaemonProcessWatchPolicy, HarnessDetectionCache, InvocationRequest,
        InvocationRunner,
        limit_holds::{AdapterProbe, LimitProbe, ProbeResult},
        settings::{MAX_PROCESS_WATCH_PER_RUN, load_live_process_watch_settings},
    };
    use flow_harnesses::{HeadlessHarnessAdapter, inspect_process_identity, is_process_alive};
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::{
        TestResult, inside,
        inside_06c::{
            Ending, ScriptedAttempts, Step, TestRegistry, make_plan, make_runner, sealed_log,
            setup_daemon_with_registry, stream_line,
        },
        send,
    };

    #[tokio::test]
    async fn settings_process_watch_round_trips_defaults_clamps_and_updates_live_policy()
    -> TestResult {
        let (reg, _) = TestRegistry::default().with(
            "pw-cli",
            false,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (_tmp, _ws, daemon, router, _store) = setup_daemon_with_registry(reg).await?;
        let live = load_live_process_watch_settings(&daemon.state().data_dir).await;
        let policy = DaemonProcessWatchPolicy::new(live);
        assert_eq!(policy.settings(), ProcessWatchSettings::default());

        let (st, raw) = send(&router, daemon.addr(), Method::GET, "/api/settings", None).await?;
        assert_eq!(st, StatusCode::OK);
        let initial: AppSettings = serde_json::from_slice(&raw)?;
        assert_eq!(initial.process_watch, None);

        // `{}` yields defaults (poll_secs = 2, min_duration_secs = 5, max_per_run = 200).
        let (st, raw) = send(
            &router,
            daemon.addr(),
            Method::PATCH,
            "/api/settings",
            Some(json!({ "process_watch": {} })),
        )
        .await?;
        assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
        let defaulted: AppSettings = serde_json::from_slice(&raw)?;
        assert_eq!(
            defaulted.process_watch,
            Some(ProcessWatchSettings::default())
        );

        // Custom values clamp `max_per_run` and immediately update the live policy handle.
        let (st, raw) = send(
            &router,
            daemon.addr(),
            Method::PATCH,
            "/api/settings",
            Some(json!({
                "process_watch": { "poll_secs": 1, "min_duration_secs": 1, "max_per_run": 99_999 }
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
        let updated: AppSettings = serde_json::from_slice(&raw)?;
        let pw = updated.process_watch_or_default();
        assert_eq!(
            (pw.poll_secs.get(), pw.min_duration_secs, pw.max_per_run),
            (1, 1, MAX_PROCESS_WATCH_PER_RUN)
        );
        assert_eq!(policy.settings(), pw);

        // Invalid `poll_secs: 0` and unknown nested keys are refused with 422.
        for bad in [
            json!({ "process_watch": { "poll_secs": 0 } }),
            json!({ "process_watch": { "bogus": 1 } }),
        ] {
            let (st, _) = send(
                &router,
                daemon.addr(),
                Method::PATCH,
                "/api/settings",
                Some(bad),
            )
            .await?;
            assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
        }

        daemon.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn process_notes_skip_invalid_commands_keep_falling_processes_more_and_confirm_live_tokens()
    -> TestResult {
        let (reg, _) = TestRegistry::default().with(
            "pw-notes",
            false,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (_tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;
        let reg_arc: Arc<dyn HarnessRegistry> = Arc::new(reg);

        let self_pid = std::process::id();
        let self_token = inspect_process_identity(self_pid)
            .and_then(|id| id.start_token)
            .ok_or("current test process must have an OS start_token")?;

        let row = |pid: u32,
                   cmd: &str,
                   first: i64,
                   token: Option<String>,
                   left: bool,
                   ended_by: Option<ProcessEndedBy>| {
            RunProcessRecord {
                pid,
                parent_pid: Some(1),
                start_token: token,
                kind: ProcessKind::Program,
                command: cmd.to_owned(),
                first_seen_utc_ms: first,
                last_seen_utc_ms: first + 1_000,
                left_running: left,
                ended_by,
            }
        };

        // Note 1: mixed valid and invalid commands in one batch, plus `processes_more = Some(9)`.
        let note_1 = HarnessInsideNote {
            processes: vec![
                row(101, "cargo", 10, Some("t101".into()), false, None),
                row(102, "", 11, Some("t102".into()), false, None),
                row(103, "/usr/bin/node", 12, Some("t103".into()), false, None),
                row(
                    104,
                    "node --secret-flag=bad_marker",
                    13,
                    Some("t104".into()),
                    false,
                    None,
                ),
                row(105, "-zsh", 14, Some("t105".into()), false, None),
                row(106, "sh\n-c", 15, Some("t106".into()), false, None),
                row(107, &"x".repeat(301), 16, Some("t107".into()), false, None),
                row(
                    108,
                    "Code Helper (Renderer)",
                    17,
                    Some("t108".into()),
                    false,
                    None,
                ),
            ],
            processes_more: Some(9),
            ..HarnessInsideNote::default()
        };

        // Note 2: `processes_more` FALLS to `Some(2)`, plus four `left_running: true` candidates:
        // - ended_by = Some(Run) (even with live PID + matching token -> must NOT emit)
        // - dead PID (999_991 -> must NOT emit)
        // - live PID with wrong start_token (recycled PID simulation -> must NOT emit)
        // - live PID with matching start_token (confirmed survivor -> MUST emit once)
        let note_2 = HarnessInsideNote {
            processes: vec![
                row(
                    self_pid,
                    "group-ended",
                    20,
                    Some(self_token.clone()),
                    true,
                    Some(ProcessEndedBy::Run),
                ),
                row(
                    999_991,
                    "already-exited",
                    21,
                    Some("dead_token".into()),
                    true,
                    None,
                ),
                row(
                    self_pid,
                    "recycled-pid",
                    22,
                    Some("mismatched_token".into()),
                    true,
                    None,
                ),
                row(
                    self_pid,
                    "surviving-daemon",
                    23,
                    Some(self_token.clone()),
                    true,
                    None,
                ),
            ],
            processes_more: Some(2),
            ..HarnessInsideNote::default()
        };

        // Note 3: repeats the confirmed survivor with `processes_more: None` (unchanged from 2).
        let note_3 = HarnessInsideNote {
            processes: vec![row(
                self_pid,
                "surviving-daemon",
                23,
                Some(self_token.clone()),
                true,
                None,
            )],
            processes_more: None,
            ..HarnessInsideNote::default()
        };

        let steps = vec![
            Step::Line(
                LogStream::System,
                note_1.to_log_line().ok_or("note_1 line")?,
            ),
            Step::Line(
                LogStream::System,
                note_2.to_log_line().ok_or("note_2 line")?,
            ),
            Step::Line(
                LogStream::System,
                note_3.to_log_line().ok_or("note_3 line")?,
            ),
        ];
        let runner = make_runner(
            Arc::clone(&reg_arc),
            ScriptedAttempts::one(steps, Ending::Exit(0)),
            &["pw-notes"],
        );
        let mut eph_rx = store.db().event_store().subscribe_ephemeral();
        let res = runner
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_pw_traps", "pw-notes", Some("ses_pw_traps"))?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(res.error_class, None, "{:?}", res.error_message);

        let ans = inside(&router, &daemon, "inv_pw_traps").await?;
        assert_eq!(
            ans.processes_more, 2,
            "newest Some(more) must win when processes_more falls"
        );
        let commands: Vec<&str> = ans.processes.iter().map(|p| p.command.as_str()).collect();
        assert_eq!(
            commands,
            [
                "cargo",
                "",
                "-zsh",
                "Code Helper (Renderer)",
                "group-ended",
                "already-exited",
                "recycled-pid",
                "surviving-daemon",
            ],
            "invalid commands must be skipped individually while keeping unnamed and login-shell rows"
        );
        assert!(!serde_json::to_string(&ans)?.contains("bad_marker"));
        // A newly kept process tells `inside.changed` with no sub-agent at all (CR-D5-0302-03).
        let mut kept_frames = Vec::new();
        while let Ok(frame) = eph_rx.try_recv() {
            if let EphemeralPayload::InsideChanged(body) = frame.payload
                && frame.invocation_id == "inv_pw_traps"
            {
                kept_frames.push((body.active_subagents, body.processes_kept));
            }
        }
        assert_eq!(kept_frames.first(), Some(&(0, Some(4))), "{kept_frames:?}");

        let replayed = store
            .db()
            .event_store()
            .replay(
                &EventFilter {
                    session_id: Some(SessionId::new("ses_pw_traps")),
                    run_id: None,
                },
                0,
                100,
            )
            .await?;
        let left_events: Vec<&RunProcessRecord> = replayed
            .iter()
            .filter_map(|ev| {
                if let EventPayload::Session(SessionEvent::ProcessLeftRunning {
                    invocation_id,
                    process,
                }) = &ev.payload
                    && invocation_id == "inv_pw_traps"
                {
                    return Some(process.as_ref());
                }
                None
            })
            .collect();
        assert_eq!(
            left_events.len(),
            1,
            "only the confirmed live token-matched survivor may emit ProcessLeftRunning once: {left_events:?}"
        );
        assert_eq!(left_events[0].command, "surviving-daemon");
        assert_eq!(
            left_events[0].start_token.as_deref(),
            Some(self_token.as_str())
        );

        // Also verify falling all the way to `Some(0)` stores `Some(0)` (not `Some(4)`).
        let fall_zero_steps = vec![
            Step::Line(
                LogStream::System,
                HarnessInsideNote {
                    processes_more: Some(4),
                    ..HarnessInsideNote::default()
                }
                .to_log_line()
                .ok_or("n1")?,
            ),
            Step::Line(
                LogStream::System,
                HarnessInsideNote {
                    processes_more: Some(0),
                    ..HarnessInsideNote::default()
                }
                .to_log_line()
                .ok_or("n2")?,
            ),
        ];
        let runner_zero = make_runner(
            reg_arc,
            ScriptedAttempts::one(fall_zero_steps, Ending::Exit(0)),
            &["pw-notes"],
        );
        let res_zero = runner_zero
            .run(
                &store,
                InvocationRequest {
                    plan: make_plan(&ws, "inv_pw_zero", "pw-notes", Some("ses_pw_traps"))?,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(res_zero.error_class, None);
        assert_eq!(
            inside(&router, &daemon, "inv_pw_zero")
                .await?
                .processes_more,
            0
        );
        let cols = store
            .db()
            .invocation_inside_columns("inv_pw_zero")
            .await?
            .ok_or("columns")?;
        assert_eq!(cols.processes_more, Some(0));

        daemon.shutdown().await;
        Ok(())
    }

    #[cfg(unix)]
    struct SingleCliDetector {
        id: &'static str,
        bin: PathBuf,
    }

    #[cfg(unix)]
    #[async_trait]
    impl CliProviderDetector for SingleCliDetector {
        async fn detect(&self) -> Vec<HarnessDetection> {
            vec![HarnessDetection {
                harness_id: HarnessId::new(self.id),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(self.bin.clone()),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            }]
        }
    }

    /// RAII guard that captures `(pid, start_token)` of test-spawned background children and
    /// terminates any still matching its original `start_token` on drop so no orphan ever leaks.
    #[cfg(unix)]
    struct EndChildOnDrop(Vec<(u32, Option<String>)>);

    #[cfg(unix)]
    impl EndChildOnDrop {
        fn track(&mut self, pid: u32) {
            let tok = inspect_process_identity(pid).and_then(|id| id.start_token);
            self.0.push((pid, tok));
        }

        fn matches_alive(&self, pid: u32) -> bool {
            let Some((_, expected)) = self.0.iter().find(|(p, _)| *p == pid) else {
                return false;
            };
            match expected.as_deref() {
                Some(tok) => {
                    inspect_process_identity(pid)
                        .and_then(|id| id.start_token)
                        .as_deref()
                        == Some(tok)
                }
                None => is_process_alive(pid),
            }
        }

        fn kill_all(&self) {
            for &(pid, _) in &self.0 {
                if self.matches_alive(pid) {
                    let s = pid.to_string();
                    let _ = std::process::Command::new("kill")
                        .args(["-KILL", &s])
                        .status();
                }
            }
        }

        async fn wait_ended(&self, pid: u32) -> bool {
            for _ in 0..300 {
                if !self.matches_alive(pid) {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            false
        }
    }

    #[cfg(unix)]
    impl Drop for EndChildOnDrop {
        fn drop(&mut self) {
            self.kill_all();
        }
    }

    #[cfg(unix)]
    async fn wait_pid_file(path: &Path) -> Result<u32, String> {
        for _ in 0..500 {
            if let Ok(raw) = std::fs::read_to_string(path)
                && let Ok(pid) = raw.trim().parse::<u32>()
                && pid > 0
            {
                return Ok(pid);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Err(format!("timed out waiting for pid in {}", path.display()))
    }

    #[cfg(unix)]
    fn write_detached_cli_script(
        dir: &Path,
        name: &str,
        grouped_pid_file: &Path,
        detached_pid_file: &Path,
        marker: &str,
        usage_line: &str,
    ) -> TestResult<PathBuf> {
        use std::os::unix::fs::PermissionsExt;

        let script_path = dir.join(name);
        let script = format!(
            r#"#!/usr/bin/env python3
import os, subprocess, time

marker = {marker:?}
child_env = dict(os.environ)
child_env["WATCH_SECRET_ENV"] = marker

grouped = subprocess.Popen(
    ["node", "-e", "setTimeout(() => {{}}, 30000)", marker],
    stdin=subprocess.DEVNULL,
    stdout=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
    env=child_env,
)
with open({grouped_file:?}, "w", encoding="utf-8") as fh:
    fh.write(f"{{grouped.pid}}\n")

detached = subprocess.Popen(
    ["node", "-e", "setTimeout(() => {{}}, 30000)", marker],
    stdin=subprocess.DEVNULL,
    stdout=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
    env=child_env,
    start_new_session=True,
)
with open({detached_file:?}, "w", encoding="utf-8") as fh:
    fh.write(f"{{detached.pid}}\n")

time.sleep(2.4)
print({usage_line:?}, flush=True)
"#,
            marker = marker,
            grouped_file = grouped_pid_file.to_string_lossy(),
            detached_file = detached_pid_file.to_string_lossy(),
            usage_line = usage_line,
        );
        std::fs::write(&script_path, script)?;
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755))?;
        Ok(script_path)
    }

    #[cfg(unix)]
    async fn warm_single_cli(id: &'static str, bin: PathBuf) -> HarnessDetectionCache {
        let cache = HarnessDetectionCache::spawn_warmup(
            Arc::new(SingleCliDetector { id, bin }),
            CancellationToken::new(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while cache.binary(&HarnessId::new(id)).await.is_none() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        cache
    }

    #[cfg(unix)]
    fn assert_no_marker_in_dir(dir: &Path, marker: &str) -> TestResult {
        if !dir.exists() {
            return Ok(());
        }
        let mut stack = vec![dir.to_path_buf()];
        while let Some(cur) = stack.pop() {
            for entry in std::fs::read_dir(&cur)? {
                let entry = entry?;
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    let text = String::from_utf8_lossy(&bytes);
                    assert!(
                        !text.contains(marker) && !text.contains("WATCH_SECRET_ENV"),
                        "marker leaked into file {}",
                        path.display()
                    );
                }
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn detached_child_outliving_run_records_row_emits_left_running_once_and_leaks_zero_args_or_env()
    -> TestResult {
        const MARKER: &str = "watch_secret_marker_9b4e1c";

        let (reg, _) = TestRegistry::default().with(
            "watch-e2e",
            false,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;
        let reg_arc: Arc<dyn HarnessRegistry> = Arc::new(reg);

        // Configure 1s polling & 1s min duration through `/api/settings`.
        let (st, _) = send(
            &router,
            daemon.addr(),
            Method::PATCH,
            "/api/settings",
            Some(json!({
                "process_watch": { "poll_secs": 1, "min_duration_secs": 1, "max_per_run": 200 }
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);

        let script_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&script_dir)?;
        let grouped_file = script_dir.join("grouped.pid");
        let detached_file = script_dir.join("detached.pid");
        let usage = stream_line(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 50,
                output_tokens: 10,
            },
            scope: UsageScope::Total,
            model: Some("m-main".to_owned()),
            cache_write_tokens: None,
            cached_input_tokens: None,
            reasoning_tokens: None,
            cost_usd: None,
            not_reported: None,
        })?;
        let shim = write_detached_cli_script(
            &script_dir,
            "watch-e2e",
            &grouped_file,
            &detached_file,
            MARKER,
            &usage,
        )?;
        let detection = warm_single_cli("watch-e2e", shim).await;

        let policy: Arc<dyn ProcessWatchPolicy> = Arc::new(DaemonProcessWatchPolicy::new(
            load_live_process_watch_settings(&daemon.state().data_dir).await,
        ));
        let adapter = Arc::new(HeadlessHarnessAdapter::new(150).with_process_watch(policy));
        let runner = InvocationRunner {
            environment: Default::default(),
            harnesses: Arc::clone(&reg_arc),
            adapter,
            tools: AgentToolService::default(),
            endpoint: ToolEndpoint {
                base_url: "http://127.0.0.1:9".to_owned(),
            },
            helper: PathBuf::from("/nonexistent/prometheon-tool"),
            data_dir: Some(daemon.state().data_dir.clone()),
            holds: None,
            detection: Some(detection),
        };

        let mut guard = EndChildOnDrop(Vec::new());
        let store_run = Arc::clone(&store);
        let plan = make_plan(&ws, "inv_detached_e2e", "watch-e2e", Some("ses_detached"))?;
        let run_handle = tokio::spawn(async move {
            runner
                .run(
                    &store_run,
                    InvocationRequest {
                        plan,
                        owned_paths: None,
                        check_command: None,
                        publish_node_events: true,
                        cancel: CancellationToken::new(),
                        coordinator: None,
                    },
                )
                .await
        });

        let grouped_pid = wait_pid_file(&grouped_file).await?;
        guard.track(grouped_pid);
        let detached_pid = wait_pid_file(&detached_file).await?;
        guard.track(detached_pid);

        let res = tokio::time::timeout(Duration::from_secs(20), run_handle).await??;
        assert_eq!(res.error_class, None, "{:?}", res.error_message);

        // Grouped child was terminated by run cleanup; detached child survived in its own session.
        assert!(
            guard.wait_ended(grouped_pid).await,
            "run cleanup must end processes in the run group"
        );
        assert!(
            guard.matches_alive(detached_pid),
            "detached setsid child must still be alive right after run end"
        );

        // Verify `GET /api/invocations/{id}/inside` and workspace `run_processes` rows.
        let ans = inside(&router, &daemon, "inv_detached_e2e").await?;
        assert!(ans.recorded);
        assert!(
            ans.processes.iter().any(|p| p.kind == ProcessKind::Cli),
            "CLI process row expected: {:?}",
            ans.processes
        );
        let grouped_row = ans
            .processes
            .iter()
            .find(|p| p.pid == grouped_pid)
            .ok_or_else(|| format!("missing grouped row {grouped_pid} in {:?}", ans.processes))?;
        assert_eq!(
            (
                grouped_row.kind,
                grouped_row.command.as_str(),
                grouped_row.left_running,
                grouped_row.ended_by,
            ),
            (
                ProcessKind::Program,
                "node",
                true,
                Some(ProcessEndedBy::Run),
            )
        );
        let detached_row = ans
            .processes
            .iter()
            .find(|p| p.pid == detached_pid)
            .ok_or_else(|| format!("missing detached row {detached_pid} in {:?}", ans.processes))?;
        assert_eq!(
            (
                detached_row.kind,
                detached_row.command.as_str(),
                detached_row.left_running,
                detached_row.ended_by,
            ),
            (ProcessKind::Program, "node", true, None)
        );
        assert!(detached_row.start_token.is_some());

        // Verify durable session events: `ProcessLeftRunning` emitted once for `detached_pid`
        // and never for `grouped_pid`.
        let replayed = store
            .db()
            .event_store()
            .replay(
                &EventFilter {
                    session_id: Some(SessionId::new("ses_detached")),
                    run_id: None,
                },
                0,
                100,
            )
            .await?;
        let left_events: Vec<&RunProcessRecord> = replayed
            .iter()
            .filter_map(|ev| {
                if let EventPayload::Session(SessionEvent::ProcessLeftRunning {
                    invocation_id,
                    process,
                }) = &ev.payload
                    && invocation_id == "inv_detached_e2e"
                {
                    return Some(process.as_ref());
                }
                None
            })
            .collect();
        assert_eq!(left_events.len(), 1, "{left_events:?}");
        assert_eq!(left_events[0], detached_row);

        // AC4 & HC2/HC8: marker word in CLI argument and environment variable appears in NO
        // `run_processes` row, NO stored event, NO log line, and NO file in `ws/.prometheon` or `data_dir`.
        let inside_json = serde_json::to_string(&ans)?;
        assert!(!inside_json.contains(MARKER) && !inside_json.contains("WATCH_SECRET_ENV"));
        let all_events_json: Vec<String> = sqlx::query_scalar("SELECT payload_json FROM events")
            .fetch_all(store.db().pool())
            .await?;
        for payload in &all_events_json {
            assert!(
                !payload.contains(MARKER) && !payload.contains("WATCH_SECRET_ENV"),
                "marker leaked into event: {payload}"
            );
        }
        let log_text = sealed_log(&store, "inv_detached_e2e").await?;
        assert!(!log_text.contains(MARKER) && !log_text.contains("WATCH_SECRET_ENV"));
        assert_no_marker_in_dir(&store.paths().root, MARKER)?;
        assert_no_marker_in_dir(&daemon.state().data_dir, MARKER)?;

        // Explicitly terminate and reap the surviving detached child before finishing.
        guard.kill_all();
        assert!(
            guard.wait_ended(detached_pid).await,
            "detached child must be terminated cleanly by test teardown"
        );

        daemon.shutdown().await;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn adapter_without_process_watch_and_limit_probe_record_zero_watched_processes()
    -> TestResult {
        let (reg, _) = TestRegistry::default().with(
            "unwatched-cli",
            false,
            SubAgentTokenAccounting::IncludedInParent,
        );
        let (tmp, ws, daemon, router, store) = setup_daemon_with_registry(reg.clone()).await?;
        let reg_arc: Arc<dyn HarnessRegistry> = Arc::new(reg);

        let script_dir = tmp.path().join("unwatched_bin");
        std::fs::create_dir_all(&script_dir)?;
        let grouped_1 = script_dir.join("g1.pid");
        let detached_1 = script_dir.join("d1.pid");
        let usage = stream_line(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
            },
            scope: UsageScope::Total,
            model: Some("m-main".to_owned()),
            cache_write_tokens: None,
            cached_input_tokens: None,
            reasoning_tokens: None,
            cost_usd: None,
            not_reported: None,
        })?;
        let shim = write_detached_cli_script(
            &script_dir,
            "unwatched-cli",
            &grouped_1,
            &detached_1,
            "unwatched_marker",
            &usage,
        )?;
        let detection = warm_single_cli("unwatched-cli", shim).await;

        let mut guard = EndChildOnDrop(Vec::new());

        // 1. `HeadlessHarnessAdapter` WITHOUT `with_process_watch`: records zero `run_processes`
        // rows and emits zero `ProcessLeftRunning` events even when a detached child outlives the run.
        let unwatched_adapter = Arc::new(HeadlessHarnessAdapter::new(150));
        let runner = InvocationRunner {
            environment: Default::default(),
            harnesses: Arc::clone(&reg_arc),
            adapter: Arc::clone(&unwatched_adapter) as Arc<dyn flow_contracts::HarnessAdapter>,
            tools: AgentToolService::default(),
            endpoint: ToolEndpoint {
                base_url: "http://127.0.0.1:9".to_owned(),
            },
            helper: PathBuf::from("/nonexistent/prometheon-tool"),
            data_dir: Some(daemon.state().data_dir.clone()),
            holds: None,
            detection: Some(detection.clone()),
        };
        let store_run = Arc::clone(&store);
        let plan = make_plan(&ws, "inv_unwatched", "unwatched-cli", Some("ses_unwatched"))?;
        let handle = tokio::spawn(async move {
            runner
                .run(
                    &store_run,
                    InvocationRequest {
                        plan,
                        owned_paths: None,
                        check_command: None,
                        publish_node_events: true,
                        cancel: CancellationToken::new(),
                        coordinator: None,
                    },
                )
                .await
        });
        let g1 = wait_pid_file(&grouped_1).await?;
        guard.track(g1);
        let d1 = wait_pid_file(&detached_1).await?;
        guard.track(d1);
        let res = tokio::time::timeout(Duration::from_secs(20), handle).await??;
        assert_eq!(res.error_class, None, "{:?}", res.error_message);
        guard.kill_all();
        assert!(guard.wait_ended(d1).await);

        let ans = inside(&router, &daemon, "inv_unwatched").await?;
        assert!(ans.processes.is_empty(), "{:?}", ans.processes);
        assert_eq!(ans.processes_more, 0);
        assert!(
            store
                .db()
                .list_run_processes("inv_unwatched")
                .await?
                .is_empty()
        );
        let left_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE kind = 'session.process_left_running'",
        )
        .fetch_one(store.db().pool())
        .await?;
        assert_eq!(left_count, 0);

        // 2. `AdapterProbe` (wired with the unwatched adapter as in `lib.rs`): records zero
        // `run_processes` rows in the workspace store.
        let _ = std::fs::remove_file(&grouped_1);
        let _ = std::fs::remove_file(&detached_1);
        let probe = AdapterProbe {
            harnesses: reg_arc,
            adapter: unwatched_adapter,
            detection,
            loose_clis: daemon.state().emergency_stop.loose_clis(),
            environment: Arc::clone(&daemon.state().environment),
        };
        let store_paths = store.paths().clone();
        let probe_handle = tokio::spawn(async move {
            probe
                .probe(&HarnessId::new("unwatched-cli"), &store_paths)
                .await
        });
        let g2 = wait_pid_file(&grouped_1).await?;
        guard.track(g2);
        let d2 = wait_pid_file(&detached_1).await?;
        guard.track(d2);
        let probe_res = tokio::time::timeout(Duration::from_secs(20), probe_handle).await??;
        assert_eq!(probe_res, ProbeResult::Clear);
        guard.kill_all();
        assert!(guard.wait_ended(d2).await);

        let total_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM run_processes")
            .fetch_one(store.db().pool())
            .await?;
        assert_eq!(total_rows, 0);

        daemon.shutdown().await;
        Ok(())
    }
}

/// Bytes of every file below `dir` that hold `needle`, by path.
fn files_holding(dir: &Path, needle: &[u8]) -> TestResult<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(files_holding(&path, needle)?);
        } else if std::fs::read(&path)?
            .windows(needle.len())
            .any(|w| w == needle)
        {
            found.push(path);
        }
    }
    Ok(found)
}

#[derive(Clone, Default)]
struct LogCapture(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut log = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        log.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `POST /api/invocations/{id}/processes/command`: status, `Cache-Control`, `detail` or body.
async fn command_of(
    router: &Router,
    daemon: &RunningDaemon,
    id: &str,
    pid: u32,
    first_seen: i64,
) -> TestResult<(StatusCode, Option<String>, Value)> {
    let body = json!({ "pid": pid, "first_seen_utc_ms": first_seen });
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/invocations/{id}/processes/command"))
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, format!("http://{}", daemon.addr()))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = router.clone().oneshot(req).await?;
    let (status, headers) = (resp.status(), resp.headers().clone());
    let cache = headers
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok());
    let raw = to_bytes(resp.into_body(), 1 << 20).await?;
    Ok((
        status,
        cache.map(str::to_owned),
        serde_json::from_slice(&raw)?,
    ))
}

#[tokio::test]
async fn a_running_process_command_is_read_masked_answered_and_kept_nowhere() -> TestResult {
    // The daemon's log: global, as `main` sets it (a scoped one misses events of a callsite
    // that another test thread saw first). No other test of this file logs.
    let log = LogCapture::default();
    let writer = log.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .try_init()
        .map_err(|err| err.to_string())?;
    let (fx, daemon, router, db) = project().await?;
    let marker = "inside06g-marker-8c1f";
    let secrets = ["tok-hidden-6g1", "sk-ant-api03-AbCdEfGhIj0123456789"];
    let mut child = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "sleep 30; :",
            marker,
            "--token",
            secrets[0],
            secrets[1],
            "end",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let pid = child.id();
    let token = flow_harnesses::inspect_process_identity(pid).and_then(|id| id.start_token);
    let row = |first_seen: i64, start_token: Option<&str>| RunProcessRecord {
        start_token: start_token.map(str::to_owned),
        command: "sh".to_owned(),
        ..process(pid, first_seen)
    };
    let ended = RunProcessRecord {
        ended_by: Some(ProcessEndedBy::Run),
        ..row(200, token.as_deref())
    };
    let rows = [
        row(100, token.as_deref()),
        ended,
        row(300, None),
        row(400, Some("tok_another_process")),
        process(std::process::id(), 600),
        process(1, 700),
    ];
    db.upsert_run_processes("inv_cmd", &rows).await?;
    db.upsert_run_processes("inv_other", &[process(77_001, 1)])
        .await?;

    let (status, cache, body) = command_of(&router, &daemon, "inv_cmd", pid, 100).await?;
    assert_eq!(cache.as_deref(), Some("no-store"));
    if cfg!(target_os = "macos") {
        assert_eq!(status, StatusCode::OK, "{body}");
        let shown = [
            "/bin/sh",
            "-c",
            "sleep 30; :",
            marker,
            "--token",
            "…",
            "…",
            "end",
        ];
        assert_eq!(body, json!({ "arguments": shown, "cut": false, "more": 0 }));
    } else {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    for (id, first_seen, pid, want) in [
        ("inv_cmd", 200, pid, StatusCode::NOT_FOUND),
        ("inv_cmd", 300, pid, StatusCode::NOT_FOUND),
        ("inv_cmd", 400, pid, StatusCode::NOT_FOUND),
        ("inv_other", 100, pid, StatusCode::NOT_FOUND),
        ("inv_unknown", 100, pid, StatusCode::NOT_FOUND),
        ("inv_cmd", 600, std::process::id(), StatusCode::FORBIDDEN),
        ("inv_cmd", 700, 1, StatusCode::FORBIDDEN),
    ] {
        let (status, cache, body) = command_of(&router, &daemon, id, pid, first_seen).await?;
        assert_eq!(
            (status, cache.as_deref()),
            (want, Some("no-store")),
            "{id} {first_seen}"
        );
        let detail = body["detail"].as_str().unwrap_or_default();
        assert!(
            detail.ends_with('.') && detail.matches(". ").count() == 0,
            "{detail}"
        );
    }
    let uri = "/api/invocations/inv_cmd/processes/command";
    let (status, _) = get(&router, &daemon, uri).await?;
    assert_eq!(
        status,
        StatusCode::METHOD_NOT_ALLOWED,
        "no GET reads a process"
    );

    let _ = child.kill();
    let _ = child.wait();
    let logged = log.0.lock().map_or_default(|l| l.clone());
    assert!(
        String::from_utf8_lossy(&logged).contains("processes/command"),
        "the log was read"
    );
    for needle in [marker, secrets[0], secrets[1]] {
        assert!(
            !String::from_utf8_lossy(&logged).contains(needle),
            "{needle} in the log"
        );
        let stored = files_holding(&WorkspacePaths::of(&fx.ws).root, needle.as_bytes())?;
        assert!(stored.is_empty(), "{needle} in {stored:?}");
        assert!(
            files_holding(&fx.cfg.data_dir, needle.as_bytes())?.is_empty(),
            "{needle}"
        );
    }
    daemon.shutdown().await;
    Ok(())
}

/// A session of the project whose ended runs are `runs` (agent `agent_a`), its store closed.
async fn summary_session(
    router: &Router,
    daemon: &RunningDaemon,
    db: &WorkspaceDb,
    runs: &[&str],
) -> TestResult<String> {
    let (_, raw) = get(router, daemon, "/api/projects").await?;
    let projects: Value = serde_json::from_slice(&raw)?;
    let body = json!({"project_id": projects[0]["id"], "title": "Inside", "brief": "", "yolo_enabled": false, "turns": []});
    let (status, raw) = send(
        router,
        daemon.addr(),
        Method::POST,
        "/api/sessions",
        Some(body),
    )
    .await?;
    let session: Value = serde_json::from_slice(&raw)?;
    assert!(status.is_success(), "{status} {session}");
    let sid = session["id"].as_str().ok_or("no session id")?.to_owned();
    daemon.state().workspaces.close_all().await;
    for id in runs {
        invocation(db, id, "Reporter", None).await?;
        sqlx::query("UPDATE invocations SET session_id = ?1 WHERE id = ?2")
            .bind(&sid)
            .bind(id)
            .execute(db.pool())
            .await?;
    }
    Ok(sid)
}

/// The summary's body and the shareable report's HTML of session `sid`.
async fn summary_and_report(
    router: &Router,
    daemon: &RunningDaemon,
    sid: &str,
) -> TestResult<(Vec<u8>, String)> {
    let (status, summary) = get(router, daemon, &format!("/api/sessions/{sid}/summary")).await?;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&summary)
    );
    let uri = format!("/api/sessions/{sid}/shareable-report");
    let (status, html) = send(router, daemon.addr(), Method::POST, &uri, Some(json!({}))).await?;
    assert_eq!(status, StatusCode::OK);
    Ok((summary, String::from_utf8(html)?))
}

/// INSIDE-06E: the summary names each run's sub-agents as lines of the tree with their end and
/// each process it left running that nothing ended, by kind and program name only, redacted;
/// the report shows the same lines escaped. A run from before tracing adds nothing.
#[tokio::test]
async fn the_session_summary_and_its_report_name_sub_agents_and_processes_left_running()
-> TestResult {
    let (fx, daemon, router, db) = project().await?;
    let sid = summary_session(&router, &daemon, &db, &["inv_tree", "inv_old"]).await?;
    let home = std::env::var("HOME")?;
    let mut checker = sub_run("sub_a1", "inv_tree", Some("sub_a"), 20, SubRunState::Failed);
    checker.name = Some(format!("{home}/checker"));
    let mut deep = sub_run(
        "sub_a1x",
        "inv_tree",
        Some("sub_a1"),
        30,
        SubRunState::EndNotReported,
    );
    (deep.depth, deep.name, deep.kind) = (3, None, Some("<Explore>".to_owned()));
    for record in [
        sub_run("sub_a", "inv_tree", None, 10, SubRunState::Done),
        sub_run("sub_b", "inv_tree", None, 15, SubRunState::StoppedWithRun),
        checker,
        deep,
    ] {
        write(&db, &fx.ws, &record).await?;
    }
    columns(&db, "inv_tree", 4, None, 0).await?;
    let left = |pid, kind, command: &str, ended_by| RunProcessRecord {
        kind,
        command: command.to_owned(),
        left_running: true,
        ended_by,
        ..process(pid, i64::from(pid))
    };
    let processes = [
        process(4101, 100),
        left(4102, ProcessKind::Server, "node", None),
        left(4103, ProcessKind::Git, "git", None),
        left(
            4104,
            ProcessKind::Tests,
            "pytest",
            Some(ProcessEndedBy::Run),
        ),
        left(
            4105,
            ProcessKind::Build,
            "cargo",
            Some(ProcessEndedBy::OrphanCleanup),
        ),
    ];
    db.upsert_run_processes("inv_tree", &processes).await?;

    let (raw, html) = summary_and_report(&router, &daemon, &sid).await?;
    let summary: SessionSummaryResponse = serde_json::from_slice(&raw)?;
    let line = |path: &[&str], state| SummarySubAgentLine {
        path: path.iter().map(|p| (*p).to_owned()).collect(),
        state,
    };
    let named = |kind, program: &str| SummaryLeftRunningProcess {
        kind,
        program: program.to_owned(),
    };
    let tree = ["sub_a reader", "~/checker"];
    assert_eq!(
        summary.inside,
        Some(vec![SummaryRunInside {
            invocation_id: "inv_tree".to_owned(),
            agent_name: "agent_a".to_owned(),
            sub_agents: vec![
                line(&tree[..1], SubRunState::Done),
                line(&tree, SubRunState::Failed),
                line(
                    &[tree[0], tree[1], "<Explore>"],
                    SubRunState::EndNotReported
                ),
                line(&["sub_b reader"], SubRunState::StoppedWithRun),
            ],
            left_running: vec![
                named(ProcessKind::Server, "node"),
                named(ProcessKind::Git, "git")
            ],
        }])
    );
    for want in [
        "<h2>Sub-agents and processes</h2><ul><li>agent_a &gt; sub_a reader: Done</li>",
        "<li>agent_a &gt; sub_a reader &gt; ~/checker: Failed</li>",
        "<li>agent_a &gt; sub_a reader &gt; ~/checker &gt; &lt;Explore&gt;: End not reported</li>",
        "<li>agent_a &gt; sub_b reader: Stopped with its run</li>",
        "<li>agent_a &gt; server (node): Left running</li><li>agent_a &gt; git: Left running</li></ul>",
    ] {
        assert!(html.contains(want), "{want} not in {html}");
    }
    let text = String::from_utf8_lossy(&raw);
    for leak in [home.as_str(), "tok_41", "pytest", "<Explore>"] {
        assert!(!html.contains(leak), "the report holds {leak}");
    }
    assert!(!text.contains(&home) && !text.contains("tok_41"), "{text}");
    daemon.shutdown().await;
    Ok(())
}

/// INSIDE-06E: runs with nothing to name (one from before tracing; one with no sub-agent whose
/// processes ended or were not left running) give the summary they gave before, with no new
/// field, and a report with no such part.
#[tokio::test]
async fn a_session_with_nothing_inside_to_name_gives_the_summary_it_gave_before() -> TestResult {
    let (_fx, daemon, router, db) = project().await?;
    let sid = summary_session(&router, &daemon, &db, &["inv_old", "inv_quiet"]).await?;
    let (before, _) = summary_and_report(&router, &daemon, &sid).await?;
    columns(&db, "inv_quiet", 0, None, 0).await?;
    let ended = RunProcessRecord {
        left_running: true,
        ended_by: Some(ProcessEndedBy::Run),
        ..process(4202, 110)
    };
    db.upsert_run_processes("inv_quiet", &[process(4201, 100), ended])
        .await?;
    let (after, html) = summary_and_report(&router, &daemon, &sid).await?;
    assert_eq!(
        String::from_utf8_lossy(&after),
        String::from_utf8_lossy(&before)
    );
    let body: Value = serde_json::from_slice(&after)?;
    let mut fields: Vec<&str> = body
        .as_object()
        .map_or_default(|o| o.keys().map(String::as_str).collect());
    fields.sort_unstable();
    assert_eq!(fields, ["markdown", "report"], "{body}");
    assert!(!html.contains("Sub-agents and processes"), "{html}");
    daemon.shutdown().await;
    Ok(())
}

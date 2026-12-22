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
    HarnessRegistry, InvocationInsideResponse, LiveToolCall, NewEvent, NodeId, ProcessKind, RunId,
    RunProcessRecord, SessionEvent, SessionId, SubAgentTokenAccounting, SubRunDetailResponse,
    SubRunId, SubRunRecord, SubRunState, SubRunTokens, WorkspacePaths,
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
    db.pool().close().await;

    let paths = WorkspacePaths::of(&fx.ws);
    let before = std::fs::read(&paths.store_db)?;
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

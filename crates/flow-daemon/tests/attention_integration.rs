//! `GET /api/attention` (ATTENTION-02): one snapshot of what waits for the person, derived by
//! the engine from the facts the daemon reads. Every fact here is written straight into the
//! stores (no CLI, no flow runs); the read is checked for its rows, its one order across
//! workspaces, only the unreadable part of a project left out, a hanging workspace left out in
//! time, a 503 when the app's own list is unreadable, and for leaving every folder as it was.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ACTIVITY_FEED_WINDOW_MS, ActivityKind, Actor, AgentId, AgentProfile, AgentRuntimeConfig,
    AssetHandle, AssetKind, AttentionKind, AttentionSnapshot, Blake3Hash, BoardColumn, CardId,
    CliProviderDetector, CodeLanguage, DeliveryId, DeliveryOutcome, EventStore, FlowGraph, FlowId,
    FlowNode, GateDecision, GateId, GateKind, HarnessDetection, HarnessId, HarnessRegistry,
    InvocationBudgets, LoginState, NewEvent, NodeId, NodeKind, NodePosition, OpenGate,
    OutputContract, OutputKind, PictureHandedInBy, ProjectId, QuestionId, RunId, Session,
    SessionEvent, SessionStatus, TurnStatus, UserQuestion, default_ports_for_kind, now_utc_ms,
    session_runtime::{BreakpointTarget, HeldBreakpointState},
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceStore,
    attention_routes::{
        AttentionRead, LeftOutReason, WORKSPACE_READ_BOUND, read_attention, read_attention_within,
    },
    breakpoints_routes::{HoldUnit, SessionBreakpoints},
    picture_requests_db::NewPictureRequest,
    start_daemon_with_detector,
};
use flow_harnesses::DefaultHarnessRegistry;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Every shipped CLI installed at a path that does not exist: an agent may name one, and
/// nothing real could ever start.
struct Nowhere;

#[async_trait]
impl CliProviderDetector for Nowhere {
    async fn detect(&self) -> Vec<HarnessDetection> {
        (DefaultHarnessRegistry::default().descriptors().into_iter())
            .map(|desc| HarnessDetection {
                resolved_path: Some(
                    format!("/nonexistent/prometheon-test/{}", desc.binary_name).into(),
                ),
                harness_id: desc.harness_id,
                installed: true,
                version: None,
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        plugin_clone_dir: std::env::temp_dir(),
        git_config_global: support::test_git_config(),
    };
    Ok(start_daemon_with_detector(support::accepted(config), Arc::new(Nowhere)).await?)
}

async fn call(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let request = if body.is_null() {
        request.body(Body::empty())?
    } else {
        request.body(Body::from(serde_json::to_vec(&body)?))?
    };
    let response = d.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn send(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, value) = call(d, method, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri}: {status} {value}").into());
    }
    Ok(value)
}

async fn attention(d: &RunningDaemon) -> TestResult<AttentionSnapshot> {
    let body = send(d, Method::GET, "/api/attention", Value::Null).await?;
    for part in ["items", "notices", "activity"] {
        assert!(body[part].is_array(), "{part}: {body}");
    }
    Ok(serde_json::from_value(body)?)
}

/// A project over `root`: its id, and its store opened for writing.
async fn project(
    d: &RunningDaemon,
    name: &str,
    root: &Path,
) -> TestResult<(String, Arc<WorkspaceStore>)> {
    let body = json!({"name": name, "description": "", "root_path": root});
    let created = send(d, Method::POST, "/api/projects", body).await?;
    let id = created["id"].as_str().ok_or("no project id")?.to_owned();
    Ok((id, d.state().workspaces.open(root).await?))
}

/// A session of one turn in `project`, then `edit` written straight to its store.
async fn session(
    d: &RunningDaemon,
    (project, store): &(String, Arc<WorkspaceStore>),
    title: &str,
    edit: impl FnOnce(&mut Session),
) -> TestResult<Session> {
    let turns = json!([{"title": format!("{title} turn"), "round": 1, "requires": "",
        "output_spec": {"requirement": "Optional", "expected_kind": "Text", "description": ""},
        "human_gate": false, "agent_names": []}]);
    let body = json!({"project_id": project, "title": title, "brief": "B",
        "yolo_enabled": false, "turns": turns});
    let created: Session =
        serde_json::from_value(send(d, Method::POST, "/api/sessions", body).await?)?;
    let db = store.db();
    let mut s = db
        .get_session(&created.id, None)
        .await?
        .ok_or("no session")?;
    let read = s.updated_at_utc_ms;
    edit(&mut s);
    Ok(db.update_session(&s, read).await?.ok_or("not written")?)
}

/// Sets every turn of a session to `turn` and the session to `status`.
fn turns_to(turn: TurnStatus, status: SessionStatus) -> impl FnOnce(&mut Session) {
    move |s| {
        s.turns.iter_mut().for_each(|t| t.status = turn);
        s.status = status;
    }
}

fn gate(id: &str, s: &Session, kind: GateKind, card_id: Option<CardId>) -> TestResult<OpenGate> {
    Ok(OpenGate {
        gate_id: GateId::new(id),
        session_id: s.id.clone(),
        kind,
        version: NonZeroU32::MIN,
        prompt: format!("Decide on {id}"),
        turn_id: Some(s.turns.first().ok_or("no turn")?.id.clone()),
        card_id,
        node_id: None,
        opened_at_utc_ms: now_utc_ms(),
        closed_note: None,
        run_id: None,
        sends_back: None,
    })
}

/// Every file under `root` with its bytes.
fn files(root: &Path) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
    let (mut out, mut stack) = (BTreeMap::new(), vec![root.to_path_buf()]);
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                stack.push(entry?.path());
            }
        } else {
            out.insert(
                path.strip_prefix(root)?.to_path_buf(),
                std::fs::read(&path)?,
            );
        }
    }
    Ok(out)
}

/// Two workspaces with each kind of fact the route reads, the first also with a trigger it
/// cannot parse, and a third with a session row it cannot read. After a restart one read lists
/// exactly what waits, in one order, the same at every read; it leaves out only the part it
/// cannot read, and leaves every workspace folder byte for byte as it was.
#[tokio::test]
async fn one_read_lists_every_workspace_in_one_order_leaves_out_only_an_unreadable_part_and_writes_nothing()
-> TestResult {
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    let roots = ["a", "b", "c"].map(|n| tmp.path().join(n));
    for root in &roots {
        std::fs::create_dir_all(root)?;
    }
    let d = boot(&data).await?;
    let a = project(&d, "Alpha", &roots[0]).await?;
    let b = project(&d, "Beta", &roots[1]).await?;
    let c = project(&d, "Gamma", &roots[2]).await?;
    let waiting = || turns_to(TurnStatus::WaitingForYou, SessionStatus::NeedsYou);

    // Alpha: a turn that waits, and a turn with a card in review whose gate stands for both.
    let waits = session(&d, &a, "Waits", waiting()).await?;
    let gated = session(&d, &a, "Gated", waiting()).await?;
    let card = json!({"title": "Login", "brief": "", "column": "Backlog", "tags": [],
        "depends_on_codes": []});
    let uri = format!("/api/sessions/{}/cards", gated.id);
    let with_card: Session = serde_json::from_value(send(&d, Method::POST, &uri, card).await?)?;
    let card_id = with_card.cards.first().ok_or("no card")?.id.clone();
    support::set_card_column(&a.1, &gated.id, &card_id, BoardColumn::HumanReview).await?;
    let review = gate("gat_review", &gated, GateKind::ApproveCard, Some(card_id))?;
    a.1.db().open_gate(&review).await?;
    // A trigger this build cannot parse: Alpha loses its trigger rows only.
    sqlx::query(
        "INSERT INTO triggers VALUES ('trg_bad', ?1, 'Bad', 1, 'local_call', 5, '{', 1, 1)",
    )
    .bind(&a.0)
    .execute(a.1.db().pool())
    .await?;

    // Beta: a failed session whose gate no longer holds it, a stopped one, and a trigger
    // whose newest firing failed after a check held it (and after a start that cleared an
    // older hold).
    let failed = turns_to(TurnStatus::Failed, SessionStatus::Failed);
    let failed = session(&d, &b, "Broke", failed).await?;
    let lost = gate("gat_failed", &failed, GateKind::ApproveOutput, None)?;
    b.1.db().open_gate(&lost).await?;
    let halted = turns_to(TurnStatus::WaitingForYou, SessionStatus::Stopped);
    session(&d, &b, "Halted", halted).await?;
    let turn = json!({"title": "x", "round": 1, "requires": "", "output_spec": {
        "requirement": "Optional", "expected_kind": null, "description": ""},
        "human_gate": false, "loop_label": null, "agent_names": []});
    let launch = json!({"project_id": null, "project_name": null, "flow_id": null,
        "title": "Run", "brief": "{call}", "yolo_enabled": false, "turns": [turn]});
    let body = json!({"name": "Nightly", "enabled": true, "kind": {"kind": "local_call"},
        "daily_ceiling": 5, "overlap": "queue", "launch": launch});
    let uri = format!("/api/projects/{}/triggers", b.0);
    let trigger = send(&d, Method::POST, &uri, body).await?;
    let trigger_id = trigger["id"].as_str().ok_or("no trigger id")?.to_owned();
    let firings = [
        ("k0", "blocked_ceiling", Some("Ceiling"), 500),
        ("k1", "started", None, 1_000),
        ("k2", "blocked_preflight", Some("Checks failed"), 2_000),
        ("k3", "skipped_overlap", None, 2_500),
        ("k4", "failed", Some("It broke"), 3_000),
    ];
    for (key, outcome, detail, at) in firings {
        sqlx::query(
            "INSERT INTO trigger_runs (trigger_id, idempotency_key, outcome, detail, \
             fired_at_utc_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(&trigger_id)
        .bind(key)
        .bind(outcome)
        .bind(detail)
        .bind(at)
        .execute(b.1.db().pool())
        .await?;
    }

    // A global agent of a model its CLI's catalog no longer lists (no shipped agent uses it).
    let catalog = json!({"schema_version": 1, "harnesses": {"ClaudeCode": {
        "harness_id": "ClaudeCode", "refreshed_at_utc_ms": 5}}});
    send(&d, Method::PUT, "/api/catalog", catalog).await?;
    let agent = json!({"project_id": null, "name": "Stale Model", "role": "Dev",
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode",
            "model": "retired-test-model", "system_prompt": "t", "main_prompt": "{{brief}}",
            "tools": {"read": true, "edit": false, "shell": false, "web": false,
                "library_item_ids": []}},
        "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 30}});
    let agent = send(&d, Method::POST, "/api/agents", agent).await?;
    let agent_id = agent["id"].as_str().ok_or("no agent id")?.to_owned();

    // Gamma: a session row the store cannot read.
    sqlx::query(
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms) \
         VALUES ('ses_broken', 'Running', '{not json', 1, 1)",
    )
    .execute(c.1.db().pool())
    .await?;
    drop((a, b, c));
    d.shutdown().await;

    let d = boot(&data).await?;
    let claude = (d.state().harness_registry).descriptor(&HarnessId::new("ClaudeCode"));
    let cli = claude.ok_or("no descriptor")?.display_name;
    // The first read opens each store read-only, and SQLite makes its two side files then
    // (`get_readonly_integration` checks a read with no store open); the second changes nothing.
    let first = attention(&d).await?;
    let before: Vec<_> = roots.iter().map(|r| files(r)).collect::<TestResult<_>>()?;
    let snapshot = attention(&d).await?;
    let after: Vec<_> = roots.iter().map(|r| files(r)).collect::<TestResult<_>>()?;
    assert_eq!(first, snapshot, "the same facts give the same snapshot");
    for ((root, was), now) in roots.iter().zip(&before).zip(&after) {
        let changed: Vec<_> = (was.keys().chain(now.keys()).collect::<BTreeSet<_>>())
            .into_iter()
            .filter(|p| was.get(*p) != now.get(*p))
            .collect();
        assert!(changed.is_empty(), "{}: {changed:?}", root.display());
        // The owner of a folder's lock is written while the lock is held: nobody holds one.
        let owner = root
            .join(".prometheon")
            .join(flow_daemon::LOCK_OWNER_FILE_NAME);
        assert!(!owner.exists(), "{}", owner.display());
    }
    let read = read_attention(d.state()).await.map_err(|e| e.0.detail)?;
    d.shutdown().await;
    let mut left: Vec<_> = (read.left_out.iter())
        .map(|l| (l.project_name.as_str(), l.why))
        .collect();
    left.sort_unstable_by_key(|(name, _)| *name);
    let failed_part = LeftOutReason::ReadFailed;
    let want = [
        ("Alpha", failed_part("triggers")),
        ("Gamma", failed_part("sessions")),
    ];
    assert_eq!(
        (left.as_slice(), &read.snapshot),
        (want.as_slice(), &snapshot)
    );

    let turn = |s: &Session| {
        s.turns
            .first()
            .map(|t| t.id.to_string())
            .unwrap_or_default()
    };
    let ids: BTreeSet<&str> = snapshot.items.iter().map(|i| i.id.as_str()).collect();
    let want = BTreeSet::from([
        format!("att_turn_{}", turn(&waits)),
        "att_gate_gat_review".to_owned(),
        format!("att_turn_failed_{}", turn(&failed)),
        format!("att_trigger_{trigger_id}"),
        format!("att_model_removed_{agent_id}"),
    ]);
    assert_eq!(
        ids,
        want.iter().map(String::as_str).collect(),
        "{snapshot:#?}"
    );
    assert!(
        (snapshot.notices.is_empty() && snapshot.activity.is_empty()),
        "{snapshot:#?}"
    );
    // Newest first, then by id, whichever workspace a row comes from.
    let order = |i: &flow_contracts::AttentionItem| (-i.waiting_since_utc_ms, i.id.clone());
    assert!(snapshot.items.is_sorted_by_key(order), "{snapshot:#?}");
    let row = |id: &str| snapshot.items.iter().find(|i| i.id.ends_with(id));

    let review = row("gat_review").ok_or("no gate row")?;
    let shown = (
        review.kind,
        review.action_label.as_str(),
        review.sentence.as_str(),
    );
    assert_eq!(
        shown,
        (
            AttentionKind::HumanReviewGate,
            "Review",
            "Decide on gat_review"
        )
    );
    assert_eq!(
        (review.card_code.as_deref(), &review.project_name),
        (Some("C-1"), &"Alpha".to_owned())
    );
    assert!(review.gate.is_some());

    let trigger = row(&trigger_id).ok_or("no trigger row")?;
    let shown = (
        trigger.waiting_since_utc_ms,
        trigger.reason.as_deref(),
        &trigger.project_name,
    );
    assert_eq!(shown, (2_000, Some("It broke"), &"Beta".to_owned()));

    let model = row(&agent_id).ok_or("no model row")?;
    assert!(
        model
            .sentence
            .contains(&format!("which {cli} no longer lists")),
        "{}",
        model.sentence
    );
    assert_eq!(
        (model.waiting_since_utc_ms, model.action_label.as_str()),
        (5, "Choose another")
    );
    Ok(())
}

/// A node held at a breakpoint is listed while it waits, under its hold's id.
#[tokio::test]
async fn a_node_held_at_a_breakpoint_is_listed_while_it_waits() -> TestResult {
    let (data, root) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let store = project(&d, "Alpha", root.path()).await?;
    let s = session(&d, &store, "Held", |_| {}).await?;
    let turn_id = s.turns.first().ok_or("no turn")?.id.clone();
    let node_id = flow_contracts::NodeId::new("node_a");
    let mut planned = s.clone();
    planned.breakpoints = Some(vec![BreakpointTarget::Node {
        node_id: node_id.clone(),
    }]);
    let unit = HoldUnit {
        turn_id: &turn_id,
        card_id: None,
        round: 1,
        attempt: NonZeroU32::MIN,
    };
    let held = Arc::clone(&d.state().session_drivers.held);
    let plan = SessionBreakpoints::for_step(&planned, &unit, &[], None, (&held, &store.1)).await;
    let run = plan.ok_or("no hold planned")?.for_run(
        &RunId::new("run_held"),
        (CancellationToken::new(), CancellationToken::new()),
    );
    let state = HeldBreakpointState {
        session_id: s.id.clone(),
        target: BreakpointTarget::Node {
            node_id: node_id.clone(),
        },
        node_id,
        turn_id: Some(turn_id.clone()),
        brief: String::new(),
        named_values: BTreeMap::new(),
        resolved_prompt: String::new(),
        expected_output_kind: OutputKind::Text,
        can_manual_replace: true,
        held_at_utc_ms: 7_000,
    };
    let hold = tokio::spawn(async move { run.handler.breakpoint_hit(&state, None).await });
    let mut found = None;
    for _ in 0..100 {
        let snapshot = attention(&d).await?;
        found = snapshot
            .items
            .into_iter()
            .find(|i| i.kind == AttentionKind::BreakpointReached);
        if found.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    hold.abort();
    d.shutdown().await;
    let row = found.ok_or("the hold was never listed")?;
    let id = row.breakpoint_id.clone().ok_or("no breakpoint id")?;
    assert_eq!(row.id, format!("att_bkp_{id}"));
    assert_eq!((row.session_id, row.turn_id), (s.id, Some(turn_id)));
    assert_eq!(
        (row.waiting_since_utc_ms, row.action_label.as_str()),
        (7_000, "Look")
    );
    assert_eq!(
        row.sentence,
        "'Held turn' waits at a breakpoint before it runs"
    );
    Ok(())
}

/// A workspace whose read hangs (every connection of its store is held) is left out once the
/// bound passes; the others are listed without waiting for it, and it shows again once freed.
#[tokio::test]
async fn a_workspace_whose_read_hangs_is_left_out_in_time_and_the_others_still_show() -> TestResult
{
    let (data, roots) = (TempDir::new()?, [TempDir::new()?, TempDir::new()?]);
    let d = boot(data.path()).await?;
    let a = project(&d, "Alpha", roots[0].path()).await?;
    let b = project(&d, "Beta", roots[1].path()).await?;
    let waiting = || turns_to(TurnStatus::WaitingForYou, SessionStatus::NeedsYou);
    let (shows, hangs) = (
        session(&d, &a, "Shows", waiting()).await?,
        session(&d, &b, "Hangs", waiting()).await?,
    );
    let pool = b.1.db().pool();
    let mut held = Vec::new();
    for _ in 0..pool.options().get_max_connections() {
        held.push(pool.acquire().await?);
    }
    // Long enough for a healthy read on a loaded machine, far below the real bound.
    let started = Instant::now();
    let read = read_attention_within(d.state(), Duration::from_millis(250)).await;
    let (took, read) = (started.elapsed(), read.map_err(|e| e.0.detail)?);
    let shown = |read: &AttentionRead| -> Vec<String> {
        let mut ids: Vec<_> = (read.snapshot.items.iter())
            .map(|i| i.session_id.0.clone())
            .collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(shown(&read), [shows.id.0.as_str()], "{:#?}", read.snapshot);
    let left: Vec<_> = (read.left_out.iter())
        .map(|l| (l.project_name.as_str(), l.why))
        .collect();
    assert_eq!(left, [("Beta", LeftOutReason::TimedOut)]);
    assert!(took < WORKSPACE_READ_BOUND, "the read took {took:?}");
    drop(held);
    let read = read_attention(d.state()).await.map_err(|e| e.0.detail)?;
    d.shutdown().await;
    let mut want = [shows.id.0.as_str(), hangs.id.0.as_str()];
    want.sort_unstable();
    assert_eq!(shown(&read), want, "freed, it shows again");
    assert!(read.left_out.is_empty(), "{:?}", read.left_out);
    Ok(())
}

/// The app's own list of workspaces unreadable answers 503 with one code and a plain sentence:
/// an empty snapshot would tell the page that nothing waits.
#[tokio::test]
async fn an_unreadable_list_of_workspaces_answers_503_not_an_empty_snapshot() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;
    sqlx::query("DROP TABLE workspaces")
        .execute(d.state().db.pool())
        .await?;
    let (status, body) = call(&d, Method::GET, "/api/attention", Value::Null).await?;
    d.shutdown().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["fields"][0]["code"], "attention_unavailable", "{body}");
    assert!(
        !body.to_string().contains("workspaces"),
        "no raw error: {body}"
    );
    Ok(())
}

/// Reader 1 (`QuotaExhausted`): an active CLI hold lists since it was first recorded (never its
/// latest try and never `now`), with a project-keyed id (no filesystem path) and read-only stores.
#[tokio::test]
async fn a_cli_limit_hold_lists_since_it_was_first_recorded() -> TestResult {
    let (data, root) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let (project_id, store) = project(&d, "Alpha", root.path()).await?;
    sqlx::query(
        "INSERT INTO limit_events (id, harness_id, why, reset_at_utc_ms, next_try_at_utc_ms,
         tries, active, created_at_utc_ms, updated_at_utc_ms)
         VALUES ('lim_1', 'Codex', 'quota', 25_000, 20_000, 3, 1, 1_500, 9_000)",
    )
    .execute(store.db().pool())
    .await?;
    let cli = (d.state().harness_registry)
        .descriptor(&HarnessId::new("Codex"))
        .ok_or("no Codex descriptor")?
        .display_name;
    drop(store);
    d.shutdown().await;

    let d = boot(data.path()).await?;
    // The start-up pass that upgrades older stores writes too: wait for it.
    d.boot_upgrades_done().await;
    let _ = attention(&d).await?;
    // At start the daemon tries the held CLI once (it cannot start) and writes the hold's next
    // try; under load that write may land after the read above: wait for it too.
    for _ in 0..200 {
        let lookup = d.state().workspaces.lookup(root.path()).await?;
        let flow_daemon::WorkspaceLookup::Open(store) = lookup else {
            break;
        };
        let tries: i64 = sqlx::query_scalar("SELECT tries FROM limit_events WHERE id = 'lim_1'")
            .fetch_one(store.db().pool())
            .await?;
        if tries > 3 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // The daemon's own start-up write may still be releasing the folder lock: wait for it, so
    // the two pictures compare only what the GET could change.
    let owner = root.path().join(".prometheon/.writer.lock.owner");
    for _ in 0..100 {
        if !owner.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let before = files(root.path())?;
    let snapshot = attention(&d).await?;
    let after = files(root.path())?;
    d.shutdown().await;

    assert_eq!(
        before, after,
        "GET /api/attention must leave store byte-identical"
    );
    assert!(
        !root
            .path()
            .join(".prometheon")
            .join(flow_daemon::LOCK_OWNER_FILE_NAME)
            .exists()
    );
    assert_eq!(snapshot.items.len(), 1, "{snapshot:#?}");
    let item = &snapshot.items[0];
    assert_eq!(item.id, format!("att_quota_{project_id}_Codex"));
    assert!(!item.id.contains('/'), "no path in id: {}", item.id);
    assert_eq!(
        (
            item.kind,
            item.waiting_since_utc_ms,
            item.action_label.as_str(),
            item.harness_id.as_ref(),
            item.project_name.as_str(),
        ),
        (
            AttentionKind::QuotaExhausted,
            1_500,
            "Try now",
            Some(&HarnessId::new("Codex")),
            "Alpha",
        )
    );
    assert_eq!(item.sentence, format!("{cli} is out of quota in 'Alpha'"));
    Ok(())
}

/// Reader 2 (`DeliveryWaiting`): a delivery conflict of an ended session lists while it is the
/// folder's latest outcome (an unknown folder is skipped), and clears once a later delivery lands.
#[tokio::test]
async fn a_delivery_conflict_of_an_ended_session_waits_until_a_later_delivery_clears_it()
-> TestResult {
    let (data, root) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let a = project(&d, "Alpha", root.path()).await?;
    let completed = turns_to(TurnStatus::Done, SessionStatus::Completed);
    let shipped = session(&d, &a, "Shipped", completed).await?;
    let log = a.1.db().event_store();

    // A DeliveryFinished without a matching DeliveryStarted has an unknown folder and is skipped.
    log.append(NewEvent::session(
        shipped.id.clone(),
        None,
        SessionEvent::DeliveryFinished {
            delivery_id: DeliveryId::new("dlv_orphan"),
            outcome: DeliveryOutcome::Refused {
                reason: "Dirty worktree".to_owned(),
                files: None,
            },
        },
    ))
    .await?;

    // Delivery 1 into `fld_main` conflicts on 2 files.
    log.append(NewEvent::session(
        shipped.id.clone(),
        None,
        SessionEvent::DeliveryStarted {
            delivery_id: DeliveryId::new("dlv_1"),
            folder_id: "fld_main".to_owned(),
            target_branch: "main".to_owned(),
        },
    ))
    .await?;
    let conflict = log
        .append(NewEvent::session(
            shipped.id.clone(),
            None,
            SessionEvent::DeliveryFinished {
                delivery_id: DeliveryId::new("dlv_1"),
                outcome: DeliveryOutcome::Conflict {
                    files: vec!["src/lib.rs".to_owned(), "Cargo.toml".to_owned()],
                },
            },
        ))
        .await?;

    let first = attention(&d).await?;
    assert_eq!(first.items.len(), 1, "{first:#?}");
    let row = &first.items[0];
    assert_eq!(row.id, format!("att_delivery_{}_fld_main", shipped.id));
    assert_eq!(
        (
            row.kind,
            &row.session_id,
            row.project_name.as_str(),
            row.waiting_since_utc_ms,
            row.action_label.as_str(),
        ),
        (
            AttentionKind::DeliveryWaiting,
            &shipped.id,
            "Alpha",
            conflict.ts_utc_ms,
            "Look",
        )
    );
    assert_eq!(
        row.sentence,
        "The work of 'Shipped' could not be delivered: 2 files conflict"
    );

    // Delivery 2 into `fld_main` succeeds -> clears `DeliveryWaiting` and informs under `activity`.
    log.append(NewEvent::session(
        shipped.id.clone(),
        None,
        SessionEvent::DeliveryStarted {
            delivery_id: DeliveryId::new("dlv_2"),
            folder_id: "fld_main".to_owned(),
            target_branch: "main".to_owned(),
        },
    ))
    .await?;
    log.append(NewEvent::session(
        shipped.id.clone(),
        None,
        SessionEvent::DeliveryFinished {
            delivery_id: DeliveryId::new("dlv_2"),
            outcome: DeliveryOutcome::Delivered {
                previous_head: "1111111".to_owned(),
                delivered_head: "2222222".to_owned(),
            },
        },
    ))
    .await?;

    let second = attention(&d).await?;
    d.shutdown().await;
    assert!(second.items.is_empty(), "{second:#?}");
    assert!(
        second.activity.iter().any(|a| {
            a.kind == ActivityKind::Delivered && a.sentence == "The work of 'Shipped' was delivered"
        }),
        "{second:#?}"
    );
    Ok(())
}

/// Reader 3 (`UnreadProgram`): an unapproved custom program and one changed on disk after approval
/// are listed (global and project-scoped); an approved unchanged program and an unreadable file are not.
#[tokio::test]
async fn unapproved_and_modified_custom_programs_are_listed_and_unreadable_ones_are_not()
-> TestResult {
    let tmp = TempDir::new()?;
    let (data, root, scripts) = (
        tmp.path().join("data"),
        tmp.path().join("ws"),
        tmp.path().join("scripts"),
    );
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(&scripts)?;
    let d = boot(&data).await?;
    let (project_id, store) = project(&d, "Alpha", &root).await?;
    let pid = ProjectId::new(project_id);

    let unapproved_py = scripts.join("unapproved.py");
    let modified_py = scripts.join("modified.py");
    let missing_py = scripts.join("missing.py");
    std::fs::write(&unapproved_py, "print('v1')\n")?;
    let v1 = b"print('approved v1')\n";
    std::fs::write(&modified_py, v1)?;
    let v1_hash = blake3::hash(v1).to_hex().to_string();

    let custom_agent = |id: &str,
                        name: &str,
                        proj: Option<ProjectId>,
                        path: PathBuf,
                        approved_hash: Option<String>,
                        at: i64| AgentProfile {
        id: AgentId::new(id),
        project_id: proj,
        name: name.to_owned(),
        role: "Helper".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CustomProgram {
            source_path: path,
            approved_hash,
            recognized_framework: None,
            enabled: true,
            library_item_id: None,
            entry_rel_path: None,
            declared_env_names: None,
            declared_timeout_secs: None,
            model_hint: None,
            declaration_hash: None,
            declared_inputs: None,
            declared_outputs: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN,
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        created_at_utc_ms: at,
        updated_at_utc_ms: at,
        loop_guard: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };

    d.state()
        .db
        .create_agent_with_hash(
            &custom_agent(
                "agt_unapproved",
                "New Helper",
                None,
                unapproved_py,
                None,
                2_000,
            ),
            "h_unapproved",
        )
        .await?;
    d.state()
        .db
        .create_agent_with_hash(
            &custom_agent("agt_missing", "Ghost", None, missing_py, None, 3_000),
            "h_missing",
        )
        .await?;
    store
        .db()
        .create_agent(&custom_agent(
            "agt_modified",
            "Checker",
            Some(pid),
            modified_py.clone(),
            Some(v1_hash),
            4_000,
        ))
        .await?;

    // Before modifying `modified.py`: only `agt_unapproved` waits (`agt_modified` matches, `agt_missing` unreadable).
    let before_edit = attention(&d).await?;
    assert_eq!(before_edit.items.len(), 1, "{before_edit:#?}");
    assert_eq!(before_edit.items[0].id, "att_program_agt_unapproved");
    assert_eq!(
        (
            before_edit.items[0].kind,
            before_edit.items[0].sentence.as_str(),
            before_edit.items[0].action_label.as_str(),
            before_edit.items[0].waiting_since_utc_ms,
        ),
        (
            AttentionKind::UnreadProgram,
            "Nobody has read the program of agent 'New Helper'",
            "Read",
            2_000,
        )
    );

    // Edit `modified.py` on disk -> now listed with `changed: true` sentence and project metadata.
    std::fs::write(&modified_py, "print('edited v2')\n")?;
    let after_edit = attention(&d).await?;
    d.shutdown().await;
    let ids: Vec<&str> = after_edit.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        ["att_program_agt_modified", "att_program_agt_unapproved"],
        "{after_edit:#?}"
    );
    let changed = &after_edit.items[0];
    assert_eq!(
        (
            changed.kind,
            changed.sentence.as_str(),
            changed.project_name.as_str(),
            changed.waiting_since_utc_ms,
        ),
        (
            AttentionKind::UnreadProgram,
            "The program of agent 'Checker' changed since you approved it",
            "Alpha",
            4_000,
        )
    );
    Ok(())
}

/// Reader 4 (`UnreadCodeNode`): a created flow with unreviewed `NodeKind::Code` scripts lists one
/// row naming how many scripts are unreviewed; a flow whose scripts are all reviewed gives no row.
#[tokio::test]
async fn a_created_flow_with_unreviewed_scripts_lists_its_count() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;
    let code_node = |id: &str, reviewed: bool| {
        let kind = NodeKind::Code {
            language: CodeLanguage::Python,
            script: "print('ok')".to_owned(),
            output_kind: OutputKind::Text,
            writes_code: false,
            timeout_secs: 30,
            env_names: Vec::new(),
            reviewed,
            data_fields: None,
        };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::new(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    };
    let unread_flow = FlowGraph {
        id: FlowId::new("flw_deploy"),
        name: "Deploy".to_owned(),
        description: String::new(),
        nodes: vec![
            code_node("c1", false),
            code_node("c2", false),
            code_node("c3", true),
        ],
        edges: Vec::new(),
        ui_meta: None,
    };
    let clean_flow = FlowGraph {
        id: FlowId::new("flw_clean"),
        name: "Clean".to_owned(),
        description: String::new(),
        nodes: vec![code_node("c4", true)],
        edges: Vec::new(),
        ui_meta: None,
    };
    let summary = d
        .state()
        .db
        .upsert_flow_with_hash(&unread_flow, "h_deploy")
        .await?;
    d.state()
        .db
        .upsert_flow_with_hash(&clean_flow, "h_clean")
        .await?;

    let snapshot = attention(&d).await?;
    d.shutdown().await;
    assert_eq!(snapshot.items.len(), 1, "{snapshot:#?}");
    let row = &snapshot.items[0];
    assert_eq!(row.id, "att_code_flw_deploy");
    assert_eq!(
        (
            row.kind,
            row.flow_id.as_ref(),
            row.action_label.as_str(),
            row.sentence.as_str(),
            u64::try_from(row.waiting_since_utc_ms).unwrap_or(0),
        ),
        (
            AttentionKind::UnreadCodeNode,
            Some(&FlowId::new("flw_deploy")),
            "Read",
            "Flow 'Deploy' has 2 scripts nobody has read",
            summary.updated_at_ms,
        )
    );
    Ok(())
}

/// Reader 5 (`AgentQuestion`): pending questions read via `list_pending_questions(None)` produce
/// one row per card, else per turn, and ignore ended sessions.
#[tokio::test]
async fn pending_questions_group_by_card_else_by_turn_and_ignore_ended_sessions() -> TestResult {
    let (data, root) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let a = project(&d, "Alpha", root.path()).await?;
    let live = session(&d, &a, "Planning", |_| {}).await?;
    let card_req = json!({"title": "Auth", "brief": "", "column": "Backlog", "tags": [],
        "depends_on_codes": []});
    let uri = format!("/api/sessions/{}/cards", live.id);
    let live: Session = serde_json::from_value(send(&d, Method::POST, &uri, card_req).await?)?;
    let turn_id = live.turns.first().ok_or("no turn")?.id.clone();
    let card_id = live.cards.first().ok_or("no card")?.id.clone();

    let ended = session(&d, &a, "Halted", |_| {}).await?;
    let ended_turn = ended.turns.first().ok_or("no turn")?.id.clone();

    let make_q = |id: &str,
                  s: &Session,
                  turn: &flow_contracts::TurnId,
                  card: Option<CardId>,
                  inv: &str,
                  prompt: &str,
                  at: i64| UserQuestion {
        id: QuestionId::new(id),
        session_id: s.id.clone(),
        turn_id: turn.clone(),
        card_id: card,
        node_id: NodeId::new("node_1"),
        invocation_id: inv.to_owned(),
        round_number: 1,
        dedup_key: id.to_owned(),
        prompt_text: prompt.to_owned(),
        rationale: String::new(),
        choices: vec!["Yes".to_owned(), "No".to_owned()],
        default_answer: "Yes".to_owned(),
        asked_at_utc_ms: at,
        answer: None,
        answer_mode: None,
        answered_by: None,
        answer_reason: None,
        attribution: None,
        answered_at_utc_ms: None,
        ask_more: None,
    };

    let asker = AgentId::new("agt_dev");
    flow_daemon::questions_db::record_asking(
        &a.1,
        &live,
        &asker,
        vec![
            make_q(
                "qst_c1",
                &live,
                &turn_id,
                Some(card_id.clone()),
                "inv_card",
                "Use OAuth or session cookies?",
                3_000,
            ),
            make_q(
                "qst_c2",
                &live,
                &turn_id,
                Some(card_id.clone()),
                "inv_card",
                "Allow refresh tokens?",
                4_000,
            ),
        ],
    )
    .await?;
    flow_daemon::questions_db::record_asking(
        &a.1,
        &live,
        &asker,
        vec![make_q(
            "qst_turn",
            &live,
            &turn_id,
            None,
            "inv_turn",
            "Target Postgres 17?",
            5_000,
        )],
    )
    .await?;
    flow_daemon::questions_db::record_asking(
        &a.1,
        &ended,
        &asker,
        vec![make_q(
            "qst_ended",
            &ended,
            &ended_turn,
            None,
            "inv_ended",
            "Ignored?",
            6_000,
        )],
    )
    .await?;
    // Stop `ended` so its pending question must be excluded.
    let mut stopped =
        a.1.db()
            .get_session(&ended.id, None)
            .await?
            .ok_or("no ended")?;
    let ver = stopped.updated_at_utc_ms;
    stopped.status = SessionStatus::Stopped;
    a.1.db().update_session(&stopped, ver).await?;

    let snapshot = attention(&d).await?;
    d.shutdown().await;
    let ids: Vec<&str> = snapshot.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            format!("att_question_{turn_id}").as_str(),
            format!("att_question_{card_id}").as_str(),
        ],
        "{snapshot:#?}"
    );
    let turn_row = &snapshot.items[0];
    assert_eq!(
        (
            turn_row.kind,
            turn_row.sentence.as_str(),
            turn_row.reason.as_deref(),
            turn_row.action_label.as_str(),
            turn_row.waiting_since_utc_ms,
        ),
        (
            AttentionKind::AgentQuestion,
            "Turn 'Planning turn' waits for your answer",
            Some("Target Postgres 17?"),
            "Answer",
            5_000,
        )
    );
    let card_row = &snapshot.items[1];
    assert_eq!(
        (
            card_row.kind,
            card_row.sentence.as_str(),
            card_row.reason.as_deref(),
            card_row.card_code.as_deref(),
            card_row.waiting_since_utc_ms,
        ),
        (
            AttentionKind::AgentQuestion,
            "Card C-1 'Auth' waits for 2 answers",
            Some("Use OAuth or session cookies?"),
            Some("C-1"),
            3_000,
        )
    );
    Ok(())
}

/// Reader 6 (`activity` / "What happened"): recent informing events within the 3-day window appear
/// with their session titles (and prompts from `gate_opened` of any age), while older ones drop off.
#[tokio::test]
async fn what_happened_lists_recent_events_of_the_last_three_days_only() -> TestResult {
    let (data, root) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let a = project(&d, "Alpha", root.path()).await?;
    let done = || turns_to(TurnStatus::Done, SessionStatus::Completed);
    let release = session(&d, &a, "Release", done()).await?;
    let ancient = session(&d, &a, "Ancient", done()).await?;
    let log = a.1.db().event_store();
    let old_ts = now_utc_ms() - ACTIVITY_FEED_WINDOW_MS - 120_000;

    // A gate opened > 3 days ago, resolved automatically right now: its prompt still shows.
    let opened = log
        .append(NewEvent::session(
            release.id.clone(),
            None,
            SessionEvent::GateOpened {
                gate_id: GateId::new("gat_ship"),
                kind: GateKind::ApproveOutput,
                prompt: "Approve release bundle".to_owned(),
                turn_id: None,
                card_id: None,
            },
        ))
        .await?;
    sqlx::query("UPDATE events SET ts_utc_ms = ?1 WHERE seq = ?2")
        .bind(old_ts)
        .bind(i64::try_from(opened.seq)?)
        .execute(a.1.db().pool())
        .await?;
    log.append(NewEvent::session(
        release.id.clone(),
        None,
        SessionEvent::GateResolved {
            gate_id: GateId::new("gat_ship"),
            decision: GateDecision::Approve,
            by: Actor::System,
            turn_id: None,
            version: Some(NonZeroU32::MIN),
        },
    ))
    .await?;
    log.append(NewEvent::session(
        release.id.clone(),
        None,
        SessionEvent::SessionFinished {
            status: SessionStatus::Completed,
        },
    ))
    .await?;

    // A finished session older than 3 days is excluded from "What happened".
    let old_end = log
        .append(NewEvent::session(
            ancient.id.clone(),
            None,
            SessionEvent::SessionFinished {
                status: SessionStatus::Completed,
            },
        ))
        .await?;
    sqlx::query("UPDATE events SET ts_utc_ms = ?1 WHERE seq = ?2")
        .bind(old_ts)
        .bind(i64::try_from(old_end.seq)?)
        .execute(a.1.db().pool())
        .await?;

    let snapshot = attention(&d).await?;
    d.shutdown().await;
    let sentences: Vec<(&str, ActivityKind)> = snapshot
        .activity
        .iter()
        .map(|item| (item.sentence.as_str(), item.kind))
        .collect();
    assert!(
        sentences.contains(&("'Release' finished", ActivityKind::SessionEnded)),
        "{snapshot:#?}"
    );
    assert!(
        sentences.contains(&(
            "Approved for you in 'Release': Approve release bundle",
            ActivityKind::DecidedForYou,
        )),
        "{snapshot:#?}"
    );
    assert!(
        snapshot
            .activity
            .iter()
            .all(|item| item.session_title != "Ancient" && item.project_name == "Alpha"),
        "{snapshot:#?}"
    );
    Ok(())
}

/// A picture an agent asked for is one row (ASSET-04D) with its session, turn, card and agent;
/// the turn and the card it stands for give none, the rows keep the one order, the row is gone
/// once the picture is handed in, and a workspace whose requests cannot be read still shows
/// its other rows.
#[tokio::test]
async fn a_wanted_picture_waits_until_it_is_handed_in_and_an_unreadable_one_hides_nothing_else()
-> TestResult {
    let tmp = TempDir::new()?;
    let roots = ["a", "b"].map(|n| tmp.path().join(n));
    for root in &roots {
        std::fs::create_dir_all(root)?;
    }
    let d = boot(&tmp.path().join("data")).await?;
    let a = project(&d, "Alpha", &roots[0]).await?;
    let b = project(&d, "Beta", &roots[1]).await?;
    let waiting = || turns_to(TurnStatus::WaitingForYou, SessionStatus::NeedsYou);

    // Alpha: a waiting turn with a blocked card; one picture for the turn, one for the card.
    let art = session(&d, &a, "Art", waiting()).await?;
    let card = json!({"title": "Logo", "brief": "", "column": "Backlog", "tags": [],
        "depends_on_codes": []});
    let uri = format!("/api/sessions/{}/cards", art.id);
    let art: Session = serde_json::from_value(send(&d, Method::POST, &uri, card).await?)?;
    let card_id = art.cards.first().ok_or("no card")?.id.clone();
    support::set_card_column(&a.1, &art.id, &card_id, BoardColumn::Blocked).await?;
    let turn_id = art.turns.first().ok_or("no turn")?.id.clone();
    let ask = |name: &str, card_id: Option<CardId>| NewPictureRequest {
        session_id: art.id.clone(),
        turn_id: turn_id.clone(),
        card_id,
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("nod_art"),
        invocation_id: "inv_1".to_owned(),
        agent_id: AgentId::new("agt_painter"),
        name: name.to_owned(),
        prompt: "A red fox".to_owned(),
        size: None,
        references: Vec::new(),
        watch_folder: None,
        target_stem: format!("assets/{name}"),
    };
    let hero = a.1.db().record_picture_request(ask("hero", None)).await?;
    let logo = (a.1.db())
        .record_picture_request(ask("logo", Some(card_id.clone())))
        .await?;

    // Beta: a waiting turn, and a request row this build cannot read.
    let other = session(&d, &b, "Other", waiting()).await?;
    sqlx::query(
        "INSERT INTO picture_requests (id, session_id, turn_id, run_id, node_id, invocation_id, \
         agent_id, try_id, name, scope_key, request_json, asked_at_utc_ms, state) \
         VALUES ('pic_bad', ?1, 'trn_x', 'run_x', 'nod_x', 'inv_x', 'agt_x', 'atr_x', 'bad', \
         'trn_x', '{', 1, 'pending')",
    )
    .bind(other.id.as_str())
    .execute(b.1.db().pool())
    .await?;

    let read = read_attention(d.state()).await.map_err(|e| e.0.detail)?;
    let left: Vec<_> = (read.left_out.iter())
        .map(|l| (l.project_name.as_str(), l.why))
        .collect();
    assert_eq!(left, [("Beta", LeftOutReason::ReadFailed("pictures"))]);
    let snapshot = attention(&d).await?;
    assert_eq!(snapshot, read.snapshot);
    let ids = |s: &AttentionSnapshot| -> BTreeSet<String> {
        s.items.iter().map(|i| i.id.clone()).collect()
    };
    let waits = format!("att_turn_{}", other.turns.first().ok_or("no turn")?.id);
    let (hero_row, logo_row) = (
        format!("att_pic_{}", hero.id),
        format!("att_pic_{}", logo.id),
    );
    let want = BTreeSet::from([hero_row.clone(), logo_row.clone(), waits.clone()]);
    assert_eq!(ids(&snapshot), want, "{snapshot:#?}");
    let order = |i: &flow_contracts::AttentionItem| (-i.waiting_since_utc_ms, i.id.clone());
    assert!(snapshot.items.is_sorted_by_key(order), "{snapshot:#?}");
    let row = (snapshot.items.iter())
        .find(|i| i.id == logo_row)
        .ok_or("no picture row")?;
    let shown = (
        row.kind,
        row.sentence.as_str(),
        row.action_label.as_str(),
        row.waiting_since_utc_ms,
    );
    let sentence = "Make this picture: logo";
    let want = (
        AttentionKind::PictureWanted,
        sentence,
        "Hand in",
        logo.asked_at_utc_ms,
    );
    assert_eq!(shown, want);
    let about = (&row.session_id, &row.turn_id, &row.card_id, &row.card_code);
    let want = (
        &art.id,
        &Some(turn_id),
        &Some(card_id),
        &Some("C-1".to_owned()),
    );
    assert_eq!(about, want);
    assert_eq!(row.agent_id, Some(AgentId::new("agt_painter")));

    // The hand-in: its row is gone from the next snapshot, the card's picture still waits and
    // still stands for the turn.
    let file = AssetHandle {
        hash: Blake3Hash::new("hero"),
        kind: AssetKind::Image,
        mime: "image/png".to_owned(),
        size_bytes: 10,
        filename: "hero.png".to_owned(),
        producer_node: NodeId::new("nod_art"),
    };
    let by = PictureHandedInBy::Upload;
    let name = "hero.png".to_owned();
    a.1.db()
        .fulfil_picture_request(&hero.id, file, by, name)
        .await?;
    let after = attention(&d).await?;
    assert_eq!(ids(&after), BTreeSet::from([logo_row, waits]), "{after:#?}");
    d.shutdown().await;
    Ok(())
}

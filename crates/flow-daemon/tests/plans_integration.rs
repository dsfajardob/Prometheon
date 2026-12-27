//! METER-03: plan windows a CLI printed are kept passively (latest, changes only, 60 days),
//! limit hits are recorded, and `GET /api/plans` serves them with the facts around them
//! (tokens between hits, staleness, resets) without starting or asking any CLI.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    session_runtime::{InvocationKind, InvocationPlan},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_daemon::{
    AgentToolService, DaemonConfig, InvocationRequest, InvocationRunner, RunningDaemon,
    WorkspaceStores, plans_db, start_daemon_with_detector,
};
use flow_harnesses::{DefaultHarnessRegistry, HeadlessHarnessAdapter};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const DAY_MS: i64 = 24 * 60 * 60_000;

fn window(used: f64) -> String {
    let info = json!({"status": "allowed", "unifiedWindows": {"five_hour": {"utilization": used}}});
    json!({"type": "rate_limit_event", "rate_limit_info": info}).to_string()
}

/// Prints its lines on stdout as Claude Code would, then ends at its limit when `.1`.
struct Printed(Mutex<Vec<String>>, bool, AtomicUsize);

#[async_trait]
impl HarnessAdapter for Printed {
    async fn execute(
        &self,
        req: HarnessRequest,
        logs: mpsc::Sender<RawLogChunk>,
        _: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        self.2.fetch_add(1, Ordering::SeqCst);
        let lines = self.0.lock().map(|l| l.clone()).unwrap_or_default();
        for line in lines {
            let chunk = RawLogChunk {
                node_id: req.node_id.clone(),
                stream: LogStream::Stdout,
                bytes: format!("{line}\n").into_bytes(),
                timestamp_unix_ms: 0,
            };
            let _ = logs.send(chunk).await;
        }
        let quota = if self.1 {
            QuotaStatus::Exhausted {
                provider: "ClaudeCode".into(),
                reset_unix_ms: None,
            }
        } else {
            QuotaStatus::Healthy
        };
        Ok(HarnessOutcome {
            exit_code: i32::from(self.1),
            token_usage: TokenUsage::default(),
            quota_status: quota,
            stdout_json: None,
            stdout_text: String::new(),
            captured_files: Vec::new(),
        })
    }
}

/// A local model server that does not answer: an outage, never a limit.
struct Unreachable;

#[async_trait]
impl HarnessAdapter for Unreachable {
    async fn execute(
        &self,
        _: HarnessRequest,
        _: mpsc::Sender<RawLogChunk>,
        _: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        Err(ContractError::Harness(
            "local_server_unreachable: no answer".into(),
        ))
    }
}

/// Codex's own command line, played by the fake CLI with `script`, its home in `home`.
struct FakeCodex(PathBuf, PathBuf);

#[async_trait]
impl HarnessAdapter for FakeCodex {
    async fn execute(
        &self,
        mut req: HarnessRequest,
        logs: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let fake = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-cli-provider.mjs");
        let cl = &mut req.command_line;
        let mut args = vec![
            fake.to_string_lossy().into_owned(),
            "--provider".into(),
            "codex".into(),
        ];
        args.append(&mut cl.args);
        (cl.program, cl.args) = ("node".into(), args);
        let set = &mut cl.env.set;
        set.insert("FAKE_CLI_NO_DELIVERABLE".into(), "1".into());
        set.insert(
            "FAKE_CLI_STREAM_FIXTURE".into(),
            self.0.to_string_lossy().into_owned(),
        );
        set.insert("CODEX_HOME".into(), self.1.to_string_lossy().into_owned());
        HeadlessHarnessAdapter::new(200)
            .execute(req, logs, cancel)
            .await
    }
}

fn runner(adapter: Arc<dyn HarnessAdapter>, cli: &str) -> InvocationRunner {
    InvocationRunner {
        environment: Default::default(),
        harnesses: Arc::new(DefaultHarnessRegistry::default()),
        adapter,
        tools: AgentToolService::default(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        data_dir: None,
        holds: None,
        detection: Some(support::nowhere_detection(&[cli])),
    }
}

/// As every run of a flow or a session step asks: no node events of its own.
fn request(plan: InvocationPlan) -> InvocationRequest {
    InvocationRequest {
        plan,
        owned_paths: None,
        check_command: None,
        publish_node_events: false,
        cancel: CancellationToken::new(),
        coordinator: None,
    }
}

fn plan(ws: &std::path::Path) -> TestResult<InvocationPlan> {
    plan_on(ws, "ClaudeCode", "claude-opus-4-6")
}

fn plan_on(ws: &std::path::Path, cli: &str, model: &str) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_dev", "name": "Dev", "role": "Dev",
        "category": "Cli", "harness_class": format!("{cli}Harness"), "provider": cli,
        "model": model, "system_prompt": "", "main_prompt": "",
        "output_contract": { "kind": "any" },
        "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
        "budgets": { "timeout_secs": 60 },
    }))?;
    let invocation: AgentInvocation = serde_json::from_value(json!({
        "system_prompt": "", "prompt": "Work", "conversation": {"mode": "fresh"},
        "permissions": agent.tools, "working_dir": ws, "extra_dirs": [], "mcp_servers": [],
        "scratch_dir": ws.join(".prometheon"),
    }))?;
    Ok(InvocationPlan {
        invocation_id: format!("inv_{}", uuid::Uuid::new_v4().simple()),
        kind: InvocationKind::Work,
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("node_1"),
        agent_id: agent.agent_id.clone(),
        iteration: 1,
        session_id: Some(SessionId("ses_1".into())),
        turn_id: None,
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

/// A run's stream: a window read, the same again (no new row), a change, then the limit hit
/// on that window, recorded though the run (as a flow's or a session step's) publishes no node
/// events. A local server that does not answer is no limit. All kept in the workspace store,
/// nothing asked of the CLI.
#[tokio::test]
async fn windows_a_run_printed_are_kept_on_change_and_its_limit_hit_recorded() -> TestResult {
    let tmp = TempDir::new()?;
    let store = WorkspaceStores::new().open(tmp.path()).await?;
    let rejected = json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected",
        "rateLimitType": "five_hour", "unifiedWindows": {"five_hour": {"utilization": 1.0}}}});
    let lines = vec![
        window(0.42),
        window(0.42),
        window(0.5),
        rejected.to_string(),
    ];
    let adapter = Arc::new(Printed(Mutex::new(lines), true, AtomicUsize::new(0)));
    let printed = Arc::clone(&adapter) as Arc<dyn HarnessAdapter>;
    runner(printed, "ClaudeCode")
        .run(&store, request(plan(tmp.path())?))
        .await;
    assert_eq!(adapter.2.load(Ordering::SeqCst), 1, "one run, no probe");
    let down = runner(Arc::new(Unreachable), "ClaudeCode");
    down.run(&store, request(plan(tmp.path())?)).await;
    let pool = store.db().pool();
    let history: Vec<(Option<f64>, String)> = sqlx::query_as(
        "SELECT used_percent, source FROM plan_readings WHERE harness_id = 'ClaudeCode'
         ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    let kept = [
        (Some(42.0), "stream"),
        (Some(50.0), "stream"),
        (Some(100.0), "stream"),
    ];
    let kept = kept.map(|(u, s)| (u, s.to_owned()));
    assert_eq!(history, kept);
    let (windows, hits) = plans_db::read_plans(pool, now_utc_ms()).await?;
    let latest: Vec<_> = windows
        .iter()
        .map(|(h, s, _)| (h.as_str(), s.used_percent))
        .collect();
    assert_eq!(latest, [("ClaudeCode", Some(100.0))]);
    let hit: Vec<_> = (hits.iter())
        .map(|h| {
            (
                h.harness_id.as_str(),
                h.window_key.as_deref(),
                h.session_id.is_some(),
            )
        })
        .collect();
    assert_eq!(hit, [("ClaudeCode", Some("five_hour"), true)]);
    Ok(())
}

/// A refusal that names no window holds the CLI as a whole: the runner stores it with no
/// window (never as a window called "rate_limit"), and `GET /api/plans` says the CLI is at its
/// limit. So does a hit on a window the CLI never printed a reading of (LANEB-FOLLOWUPS take 1).
#[tokio::test]
async fn a_refusal_no_window_can_show_holds_the_cli_itself() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let store = WorkspaceStores::new().open(ws.path()).await?;
    let now = now_utc_ms();
    let hour = 3_600_000;
    let unnamed = json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected",
        "resetsAt": (now + hour) / 1000}});
    let adapter = Arc::new(Printed(
        Mutex::new(vec![unnamed.to_string()]),
        true,
        AtomicUsize::new(0),
    ));
    runner(adapter, "ClaudeCode")
        .run(&store, request(plan(ws.path())?))
        .await;
    let pool = store.db().pool();
    let (_, hits) = plans_db::read_plans(pool, now_utc_ms()).await?;
    let stored: Vec<_> = (hits.iter())
        .map(|h| (h.harness_id.as_str(), h.window_key.as_deref()))
        .collect();
    assert_eq!(stored, [("ClaudeCode", None)]);
    // Codex printed only its 5-hour window, then was refused on a window it never showed.
    let reading = PlanWindowReading {
        harness_id: HarnessId::new("Codex"),
        sample: PlanWindowSample {
            window_key: "5h".into(),
            label: "5h".into(),
            used_percent: Some(40.0),
            resets_at_utc_ms: Some(now + 4 * hour),
        },
        read_at_utc_ms: now - 60_000,
        source: PlanReadingSource::PostRun,
        invocation_id: None,
    };
    plans_db::save_readings(pool, &[reading], now).await?;
    let hit = ProviderLimitEvent {
        harness_id: HarnessId::new("Codex"),
        window_key: Some("weekly_opus".into()),
        message: None,
        resets_at_utc_ms: Some(now + hour),
        hit_at_utc_ms: now - 30_000,
        invocation_id: None,
        session_id: None,
        tokens_before: None,
    };
    plans_db::record_limit(pool, &hit).await?;
    drop(store);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let detector = Arc::new(Counting(Arc::new(AtomicUsize::new(0))));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let project = json!({"name": "Shop", "description": "", "root_path": ws.path()});
    let (status, _) = send(&d, Method::POST, "/api/projects", project).await?;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = send(&d, Method::GET, "/api/plans", Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let until = |cli: &str| {
        (body["clis"].as_array().into_iter().flatten())
            .find(|c| c["harness_id"] == json!(cli))
            .map(|c| c["at_limit_until_utc_ms"].clone())
    };
    assert!(
        until("ClaudeCode")
            .and_then(|v| v.as_i64())
            .is_some_and(|t| t > now),
        "Claude is at its limit: {body}"
    );
    assert_eq!(until("Codex"), Some(json!(now + hour)), "{body}");
    Ok(())
}

/// Codex's windows come from its session record, at the end of a run that ended by itself,
/// through the fake CLI: they reach the store.
#[tokio::test]
async fn codex_windows_from_its_record_reach_the_store() -> TestResult {
    let tmp = TempDir::new()?;
    let store = WorkspaceStores::new().open(tmp.path()).await?;
    let home = tmp.path().join("codex-home");
    let record = home.join("sessions/2026/12/26/rollout-2026-12-26T10-00-00-thr_w.jsonl");
    let limits = json!({"primary": {"used_percent": 64.0, "window_minutes": 300, "resets_at": 1_797_916_375}});
    let payload = json!({"type": "token_count", "info": {"total_token_usage": {"input_tokens": 10, "output_tokens": 1}}, "rate_limits": limits});
    let line =
        json!({"timestamp": "2026-12-26T10:00:05Z", "type": "event_msg", "payload": payload});
    let script = [
        json!({"type": "thread.started", "thread_id": "thr_w"}),
        json!({"fake_cli": {"append_file": record, "line": line.to_string()}}),
        json!({"type": "turn.completed", "usage": {"input_tokens": 10, "cached_input_tokens": 0, "output_tokens": 1}}),
    ];
    let fixture = tmp.path().join("stream.jsonl");
    let lines: Vec<String> = script.iter().map(Value::to_string).collect();
    std::fs::write(&fixture, lines.join("\n"))?;
    let codex = runner(Arc::new(FakeCodex(fixture, home)), "Codex");
    codex
        .run(
            &store,
            request(plan_on(tmp.path(), "Codex", "gpt-6.2-sol")?),
        )
        .await;
    let (windows, _) = plans_db::read_plans(store.db().pool(), now_utc_ms()).await?;
    let kept: Vec<_> = (windows.iter())
        .map(|(h, s, _)| {
            (
                h.as_str(),
                s.window_key.as_str(),
                s.used_percent,
                s.resets_at_utc_ms,
            )
        })
        .collect();
    assert_eq!(kept, [("Codex", "5h", Some(64.0), Some(1_797_916_375_000))]);
    Ok(())
}

/// History and limit hits older than 60 days are pruned on the next write.
#[tokio::test]
async fn history_older_than_sixty_days_is_pruned() -> TestResult {
    let tmp = TempDir::new()?;
    let store = WorkspaceStores::new().open(tmp.path()).await?;
    let pool = store.db().pool();
    let now = now_utc_ms();
    let reading = |used: f64, at: i64| PlanWindowReading {
        harness_id: HarnessId::new("Codex"),
        sample: PlanWindowSample {
            window_key: "weekly".into(),
            label: "7 days".into(),
            used_percent: Some(used),
            resets_at_utc_ms: None,
        },
        read_at_utc_ms: at,
        source: PlanReadingSource::PostRun,
        invocation_id: None,
    };
    let hit = |at: i64| ProviderLimitEvent {
        harness_id: HarnessId::new("Codex"),
        window_key: None,
        message: Some("quota".into()),
        resets_at_utc_ms: None,
        hit_at_utc_ms: at,
        invocation_id: None,
        session_id: None,
        tokens_before: None,
    };
    plans_db::record_limit(pool, &hit(now - 61 * DAY_MS)).await?;
    plans_db::save_readings(pool, &[reading(10.0, now - 61 * DAY_MS)], now - 61 * DAY_MS).await?;
    plans_db::save_readings(pool, &[reading(20.0, now - DAY_MS)], now).await?;
    let ages: Vec<i64> = sqlx::query_scalar("SELECT read_at_utc_ms FROM plan_readings")
        .fetch_all(pool)
        .await?;
    assert_eq!(ages, [now - DAY_MS]);
    let hits: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM provider_limit_events")
        .fetch_one(pool)
        .await?;
    assert_eq!(hits, 0);
    Ok(())
}

/// Counts how often the daemon asked which CLIs are installed.
struct Counting(Arc<AtomicUsize>);

#[async_trait]
impl CliProviderDetector for Counting {
    async fn detect(&self) -> Vec<HarnessDetection> {
        self.0.fetch_add(1, Ordering::SeqCst);
        vec![HarnessDetection {
            harness_id: HarnessId::new("Codex"),
            installed: true,
            version: None,
            resolved_path: Some("/nonexistent/prometheon-test/codex".into()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(serde_json::to_vec(&body)?)
        })?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// `GET /api/plans`: each window's level, staleness and reset, the tokens between two hits and
/// since the last, the sign-in the boot detection found, and no CLI asked again; then the
/// thresholds are checked and kept.
#[tokio::test]
async fn the_plans_page_serves_facts_and_never_asks_a_cli() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let asked = Arc::new(AtomicUsize::new(0));
    let detector = Arc::new(Counting(Arc::clone(&asked)));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let store = WorkspaceStores::new().open(ws.path()).await?;
    let pool = store.db().pool();
    let now = now_utc_ms();
    let sample = |key: &str, used: f64, resets: Option<i64>| PlanWindowSample {
        window_key: key.into(),
        label: key.into(),
        used_percent: Some(used),
        resets_at_utc_ms: resets,
    };
    let readings = [
        (sample("5h", 85.0, Some(now + DAY_MS)), now - 60_000),
        (sample("weekly", 30.0, Some(now - 60_000)), now - DAY_MS),
        // Read 61 days ago: no longer served (a read never prunes).
        (sample("monthly", 97.0, None), now - 61 * DAY_MS),
    ]
    .map(|(sample, at)| PlanWindowReading {
        harness_id: HarnessId::new("Codex"),
        sample,
        read_at_utc_ms: at,
        source: PlanReadingSource::PostRun,
        invocation_id: None,
    });
    plans_db::save_readings(pool, &readings, now).await?;
    // Two hits on the 5-hour window before its reading, then one that names no window, its
    // reset an hour ahead: the CLI itself is at its limit until then. An older one that names
    // no window, read past since, holds nothing.
    let hour = 3_600_000;
    for (at, key, resets) in [
        (now - 3 * DAY_MS, Some("5h"), None),
        (now - DAY_MS, Some("5h"), None),
        (now - 120_000, None, Some(now + 2 * hour)),
        (now - 60_000, None, Some(now + hour)),
    ] {
        let hit = ProviderLimitEvent {
            harness_id: HarnessId::new("Codex"),
            window_key: key.map(Into::into),
            message: None,
            resets_at_utc_ms: resets,
            hit_at_utc_ms: at,
            invocation_id: None,
            session_id: None,
            tokens_before: None,
        };
        plans_db::record_limit(pool, &hit).await?;
    }
    // Runs: one before both hits, one between them, one after the last (and a demo, never summed).
    for (id, at, tokens, demo) in [
        ("a", now - 4 * DAY_MS, 1, 0),
        ("b", now - 2 * DAY_MS, 300, 0),
        ("c", now - 3_600_000, 40, 0),
        ("d", now - 3_600_000, 9_000, 1),
    ] {
        sqlx::query(
            "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id,
             input_tokens, output_tokens, started_at_utc_ms, is_demo)
             VALUES (?, 'run', 'node', 'agt', 'Codex', ?, 2, ?, ?)",
        )
        .bind(id)
        .bind(tokens)
        .bind(at)
        .bind(demo)
        .execute(pool)
        .await?;
    }
    // The store is closed before the daemon opens the folder (one writer holds its lock).
    drop(store);
    let project = json!({"name": "Shop", "description": "", "root_path": ws.path()});
    let (status, _) = send(&d, Method::POST, "/api/projects", project).await?;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = send(&d, Method::GET, "/api/plans", Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let _ = send(&d, Method::GET, "/api/plans", Value::Null).await?;
    let windows: Vec<_> = (body["windows"].as_array().ok_or("no windows")?.iter())
        .map(|w| {
            (
                w["sample"]["window_key"].clone(),
                w["level"].clone(),
                w["stale"].clone(),
                w["reset_since"].clone(),
            )
        })
        .collect();
    assert_eq!(
        windows,
        [
            (json!("5h"), json!("warning"), json!(false), json!(false)),
            (json!("weekly"), json!("unknown"), json!(true), json!(true)),
        ]
    );
    let before: Vec<_> = (body["limit_events"].as_array().ok_or("no hits")?.iter())
        .map(|h| h["tokens_before"].clone())
        .collect();
    assert_eq!(before, [Value::Null, json!(302), json!(42), json!(0)]);
    let cli = &body["clis"][0];
    assert_eq!(
        (
            &cli["harness_id"],
            &cli["login"],
            &cli["tokens_since_last_limit"],
            &cli["at_limit_until_utc_ms"],
        ),
        (
            &json!("Codex"),
            &json!("signed_in"),
            &json!(0),
            &json!(now + hour)
        )
    );
    assert_eq!(body["stores_left_out"], json!(0));
    assert_eq!(
        asked.load(Ordering::SeqCst),
        1,
        "only the boot detection, never a GET"
    );
    for (bad, status) in [
        (
            json!({"warn_percent": 0, "critical_percent": 90}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            json!({"warn_percent": 90, "critical_percent": 90}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            json!({"warn_percent": 70, "critical_percent": 101}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            json!({"warn_percent": 70, "critical_percent": 90}),
            StatusCode::OK,
        ),
    ] {
        let (got, body) = send(&d, Method::PUT, "/api/plans/thresholds", bad).await?;
        assert_eq!(got, status, "{body}");
    }
    let (_, body) = send(&d, Method::GET, "/api/plans", Value::Null).await?;
    assert_eq!(
        body["thresholds"],
        json!({"warn_percent": 70, "critical_percent": 90})
    );
    assert_eq!(body["windows"][0]["level"], json!("warning"));
    Ok(())
}

/// A socket on `/ws/global`, upgraded.
async fn global(d: &RunningDaemon) -> TestResult<TcpStream> {
    let mut stream = TcpStream::connect(d.addr()).await?;
    let req = format!(
        "GET /ws/global HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        d.addr(),
        d.origin()
    );
    stream.write_all(req.as_bytes()).await?;
    let (mut head, mut byte) = (Vec::new(), [0_u8; 1]);
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await? == 0 {
            return Err("closed during the upgrade".into());
        }
        head.push(byte[0]);
    }
    if !head.starts_with(b"HTTP/1.1 101") {
        return Err(String::from_utf8_lossy(&head).into_owned().into());
    }
    Ok(stream)
}

/// The next text frame with a `plans_changed` field, within 20 seconds (a server's frames are
/// not masked).
async fn plans_frame(stream: &mut TcpStream) -> TestResult<PlansChangedFrame> {
    let until = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let mut head = [0_u8; 2];
        tokio::time::timeout_at(until, stream.read_exact(&mut head))
            .await
            .map_err(|_| "no plans_changed frame within 20 s")??;
        let len = match head[1] & 0x7f {
            126 => usize::from(stream.read_u16().await?),
            127 => usize::try_from(stream.read_u64().await?)?,
            n => usize::from(n),
        };
        let mut payload = vec![0_u8; len];
        stream.read_exact(&mut payload).await?;
        if head[0] & 0x0f == 0x1 {
            let frame: Value = serde_json::from_slice(&payload)?;
            if frame.get("plans_changed").is_some() {
                return Ok(serde_json::from_value(frame)?);
            }
        }
    }
}

/// A run that prints a window, with the daemon's limit holds: every open `/ws/global` is sent
/// one `plans_changed` frame (the contract's frame, `seq` 0) once the reading is saved.
#[tokio::test]
async fn a_saved_reading_reaches_the_global_stream_as_its_frame() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let detector = Arc::new(Counting(Arc::new(AtomicUsize::new(0))));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let mut tab = global(&d).await?;
    let store = WorkspaceStores::new().open(ws.path()).await?;
    let adapter = Arc::new(Printed(
        Mutex::new(vec![window(0.3)]),
        false,
        AtomicUsize::new(0),
    ));
    let mut run = runner(adapter, "ClaudeCode");
    run.holds = Some(d.state().limit_holds.clone());
    let started = now_utc_ms();
    run.run(&store, request(plan(ws.path())?)).await;
    let frame = plans_frame(&mut tab).await?;
    assert_eq!((frame.seq, frame.plans_changed), (0, true));
    assert!(frame.ts_utc_ms >= started, "{frame:?}");
    Ok(())
}

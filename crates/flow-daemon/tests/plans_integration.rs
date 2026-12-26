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
use flow_harnesses::DefaultHarnessRegistry;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;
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

fn plan(ws: &std::path::Path) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_dev", "name": "Dev", "role": "Dev",
        "category": "Cli", "harness_class": "ClaudeCodeHarness", "provider": "ClaudeCode",
        "model": "claude-opus-4-6", "system_prompt": "", "main_prompt": "",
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
/// on that window. All kept in the workspace store, nothing asked of the CLI.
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
    let runner = InvocationRunner {
        environment: Default::default(),
        harnesses: Arc::new(DefaultHarnessRegistry::default()),
        adapter: Arc::clone(&adapter) as Arc<dyn HarnessAdapter>,
        tools: AgentToolService::default(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        data_dir: None,
        holds: None,
        detection: Some(support::nowhere_detection(&["ClaudeCode"])),
    };
    let req = InvocationRequest {
        plan: plan(tmp.path())?,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: CancellationToken::new(),
        coordinator: None,
    };
    runner.run(&store, req).await;
    assert_eq!(adapter.2.load(Ordering::SeqCst), 1, "one run, no probe");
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
    ]
    .map(|(sample, at)| PlanWindowReading {
        harness_id: HarnessId::new("Codex"),
        sample,
        read_at_utc_ms: at,
        source: PlanReadingSource::PostRun,
        invocation_id: None,
    });
    plans_db::save_readings(pool, &readings, now).await?;
    for at in [now - 3 * DAY_MS, now - DAY_MS] {
        let hit = ProviderLimitEvent {
            harness_id: HarnessId::new("Codex"),
            window_key: Some("5h".into()),
            message: None,
            resets_at_utc_ms: None,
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
    assert_eq!(before, [Value::Null, json!(302)]);
    let cli = &body["clis"][0];
    assert_eq!(
        (
            &cli["harness_id"],
            &cli["login"],
            &cli["tokens_since_last_limit"]
        ),
        (&json!("Codex"), &json!("signed_in"), &json!(42))
    );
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

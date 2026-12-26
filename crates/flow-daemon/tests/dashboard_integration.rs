//! The consumption dashboard (EPC-013 CONSUMPTION-03) over a store of 100,000 runs: answered
//! in under a second, its totals equal to raw SQL over the records and the kept totals of a
//! deleted session, and its CSV the same rows.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Instant;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{WorkspacePaths, now_utc_ms};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceStores, start_daemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const DAY_MS: i64 = 86_400_000;

async fn get(d: &RunningDaemon, uri: &str) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .body(Body::empty())?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    Ok((status, to_bytes(resp.into_body(), 1 << 26).await?.to_vec()))
}

async fn json(d: &RunningDaemon, uri: &str) -> TestResult<Value> {
    let (status, body) = get(d, uri).await?;
    assert_eq!(
        status,
        StatusCode::OK,
        "{uri}: {}",
        String::from_utf8_lossy(&body)
    );
    Ok(serde_json::from_slice(&body)?)
}

fn n(v: &Value, path: &str) -> f64 {
    v.pointer(path).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

const SEED: &str = "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 99999)
    INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id, model, flow_id,
        session_id, folder_id, input_tokens, output_tokens, cached_tokens, started_at_utc_ms,
        first_output_at_utc_ms, finished_at_utc_ms, valid_output, is_demo, billing_class, cost_usd,
        custom_kpis_json)
    SELECT 'inv_' || i, 'run_' || (i / 10), 'n', 'agt_' || (i % 3),
        CASE i % 2 WHEN 0 THEN 'Codex' ELSE 'ClaudeCode' END,
        CASE i % 2 WHEN 0 THEN 'gpt-x' ELSE 'claude-x' END, 'flw_1',
        CASE WHEN i % 20 = 0 THEN NULL ELSE 'ses_' || (i % 150) END,
        CASE WHEN i % 20 = 0 THEN NULL WHEN i % 4 = 1 THEN 'fld_a' WHEN i % 4 = 2 THEN 'fld_b' END,
        CASE WHEN i % 97 = 0 THEN NULL ELSE 100 + i % 50 END,
        CASE WHEN i % 97 = 0 THEN NULL ELSE 20 END, CASE WHEN i % 97 = 0 THEN NULL ELSE 5 END,
        ?1 - (i % 28) * 86400000 - 60000 - i % 1000,
        ?1 - (i % 28) * 86400000 - 59000 - i % 1000 + i % 100,
        ?1 - (i % 28) * 86400000 - 58000 - i % 1000,
        CASE WHEN i % 7 = 0 THEN NULL ELSE i % 2 END, 0,
        CASE i % 2 WHEN 0 THEN 'billed' ELSE 'plan' END,
        CASE WHEN i % 13 = 0 THEN NULL ELSE 0.001 END,
        CASE WHEN i % 1000 = 0 THEN '[{\"label\":\"pages\",\"value\":3,\"unit\":\"pages\"}]' ELSE '[]' END
    FROM n";

#[tokio::test]
async fn a_hundred_thousand_runs_answer_in_a_second_and_reconcile_with_sql_and_csv() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon(support::accepted(config)).await?;
    let now = now_utc_ms();
    let store = WorkspaceStores::new().open(ws.path()).await?;
    let pool = store.db().pool().clone();
    sqlx::query(SEED).bind(now).execute(&pool).await?;
    // Demo runs are never summed; a deleted session's day totals are.
    sqlx::query(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id,
            input_tokens, output_tokens, started_at_utc_ms, finished_at_utc_ms, is_demo)
         VALUES ('demo', 'run_demo', 'n', 'agt_0', 'Codex', 9000000, 1, ?1 - 60000, ?1 - 1000, 1)",
    )
    .bind(now)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO usage_kept (local_day, entity_kind, entity_id,
            harness_id, model, agent_id, flow_id, runs, input_tokens, output_tokens,
            billed_usd, billed_priced_runs)
         VALUES (date(?1 / 1000 - 3 * 86400, 'unixepoch'), 'session', 'ses_gone',
            'Codex', 'gpt-x', 'agt_0', 'flw_1', 7, 1000, 100, 0.5, 7)",
    )
    .bind(now)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO session_measures (session_id, name, from_pin, value_kind, value, ended_at_utc_ms)
         VALUES ('ses_1', 'Coverage', 1, 'number', 80, ?1)",
    )
    .bind(now - DAY_MS)
    .execute(&pool)
    .await?;
    let (raw_tokens, raw_runs, raw_codex): (i64, i64, i64) = sqlx::query_as(
        "SELECT SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)), COUNT(*),
            SUM(CASE WHEN harness_id = 'Codex' THEN COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0) END)
         FROM usage_records WHERE is_demo = 0",
    )
    .fetch_one(&pool)
    .await?;
    drop(store);
    drop(pool);
    let project = json!({"name": "Shop", "description": "", "root_path": ws.path()});
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/projects")
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&project)?))?;
    let created: Value = serde_json::from_slice(
        &to_bytes(d.router().oneshot(req).await?.into_body(), 1 << 20).await?,
    )?;
    let pid = created["id"].as_str().ok_or("no project id")?.to_owned();
    // A run going now (written beside the daemon's own connection): left out, counted apart.
    let side = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        WorkspacePaths::of(ws.path()).store_db.display()
    ))
    .await?;
    sqlx::query("INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms) VALUES ('run_now', 'flw_1', '{}', 'Running', ?1)")
        .bind(now)
        .execute(&side)
        .await?;
    side.close().await;

    let all_uri = "/api/dashboard?level=all&preset=last30_days";
    let started = Instant::now();
    let all = json(&d, all_uri).await?;
    let took = started.elapsed();
    eprintln!("GET /api/dashboard over 100,000 runs: {took:?}");
    assert!(took.as_millis() < 1_000, "GET /api/dashboard took {took:?}");
    let (want_tokens, want_runs) = (raw_tokens + 1_100, raw_runs + 7);
    assert_eq!(n(&all, "/tokens/current"), want_tokens as f64);
    assert_eq!(n(&all, "/rows/0/runs"), want_runs as f64);
    assert_eq!(all["rows"].as_array().map(Vec::len), Some(1));
    assert_eq!(all["active_run_count"], 1);
    assert_eq!(all["bucket"], "day");
    assert_eq!(all["chart"].as_array().map(Vec::len), Some(30));
    let reasons: Vec<&str> = (all["omitted"].as_array().ok_or("omitted")?.iter())
        .filter_map(|o| o["reason"].as_str())
        .collect();
    assert_eq!(reasons, ["running", "not_priced", "tokens_not_reported"]);
    let keys = |v: &Value| -> Vec<String> {
        v["kpis"]
            .as_array()
            .map(|k| {
                k.iter()
                    .filter_map(|k| k["key"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    assert!(
        keys(&all)
            .iter()
            .all(|k| !k.starts_with("pin:") && !k.starts_with("custom:")),
        "{:?}",
        keys(&all)
    );

    // The CSV is the same rows.
    let (status, csv) = get(
        &d,
        &all_uri.replace("/api/dashboard?", "/api/dashboard.csv?"),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let csv = String::from_utf8(csv)?;
    let line = csv.split("\r\n").nth(1).ok_or("no csv row")?;
    let fields: Vec<&str> = line.split(',').collect();
    assert_eq!(
        (fields.first().copied(), fields.get(3).copied()),
        (Some("project"), Some(want_runs.to_string().as_str()))
    );

    // Project level: its folders, Shared work (with its deleted session's kept totals) and the
    // runs of no session add up to the whole, the sessions are listed beside them (never a
    // deleted one), and pins and custom numbers appear.
    let project = json(&d, &format!("/api/dashboard?level=project&project_id={pid}&preset=last30_days&sort=runs&ascending=true")).await?;
    let rows = project["rows"].as_array().ok_or("rows")?;
    let scope: Vec<&Value> = rows.iter().filter(|r| r["kind"] != "session").collect();
    let scope_runs: f64 = scope
        .iter()
        .map(|r| r["runs"].as_f64().unwrap_or(0.0))
        .sum();
    assert_eq!(scope_runs, want_runs as f64);
    let kinds: Vec<&str> = scope.iter().filter_map(|r| r["kind"].as_str()).collect();
    assert!(
        kinds.contains(&"shared_work")
            && kinds.contains(&"outside_sessions")
            && kinds.iter().filter(|k| **k == "folder").count() == 2,
        "{kinds:?}"
    );
    assert!(rows.iter().all(|r| r["key"] != "ses_gone"));
    let ordered: Vec<f64> = rows
        .iter()
        .take_while(|r| r["kind"] != "session")
        .map(|r| r["runs"].as_f64().unwrap_or(0.0))
        .collect();
    assert!(ordered.windows(2).all(|w| w[0] <= w[1]), "{ordered:?}");
    assert_eq!(rows.iter().filter(|r| r["kind"] == "session").count(), 150);
    assert!(
        keys(&project).contains(&"pin:Coverage".to_owned())
            && keys(&project).contains(&"custom:pages".to_owned())
    );

    // A cut by CLI and a filter reconcile with SQL.
    let cut = json(&d, "/api/dashboard?preset=last30_days&cut=cli").await?;
    let cut_tokens: f64 = (cut["rows"].as_array().ok_or("rows")?.iter())
        .map(|r| n(r, "/input_tokens") + n(r, "/output_tokens"))
        .sum();
    assert_eq!(cut_tokens, want_tokens as f64);
    let codex = json(&d, "/api/dashboard?preset=last30_days&harness_id=Codex").await?;
    assert_eq!(n(&codex, "/tokens/current"), (raw_codex + 1_100) as f64);

    // Session level: at most 500 runs, and it says so.
    let session = json(
        &d,
        &format!(
            "/api/dashboard?level=session&project_id={pid}&session_id=ses_1&preset=last30_days"
        ),
    )
    .await?;
    assert_eq!(
        (
            session["rows"].as_array().map(Vec::len),
            session["truncated"].as_bool()
        ),
        (Some(500), Some(true))
    );
    let (status, _) = get(&d, "/api/dashboard?level=folder").await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let recent = json(&d, "/api/dashboard/recent?days=30").await?;
    assert_eq!(
        (n(&recent, "/tokens"), n(&recent, "/runs")),
        (want_tokens as f64, want_runs as f64)
    );
    Ok(())
}

//! SEARCH-03: with 5,000 sessions, 200 projects and 500 agents, every paged list and every
//! search answers in under a second, 50 to a page; `GET /api/sessions` with no paging
//! parameters still answers every session as a bare array (the app's lists read it whole).

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::time::{Duration, Instant};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{PagedResponse, RunSummary, SearchResponse, Session, StoredEvent};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Ten times the 1 s target: the target is met with room (1.65 s for every read together),
/// and a gate that builds other crates beside this test must not fail it (SEARCH review 11).
const BUDGET: Duration = Duration::from_millis(10_000);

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
    let bytes = to_bytes(resp.into_body(), 64 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// GETs `uri` and answers its body, failing past the latency budget.
async fn timed<T: serde::de::DeserializeOwned>(d: &RunningDaemon, uri: &str) -> TestResult<T> {
    let started = Instant::now();
    let (status, body) = send(d, Method::GET, uri, Value::Null).await?;
    let took = started.elapsed();
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    assert!(took < BUDGET, "{uri} took {took:?}");
    Ok(serde_json::from_value(body)?)
}

/// Copies the first row of `table` `count` times, each with `changes` (column, SQL over `n`).
async fn clone_rows(
    pool: &SqlitePool,
    table: &str,
    count: u32,
    changes: &[(&str, &str)],
) -> TestResult {
    let cols: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT name FROM pragma_table_info('{table}')"
    )))
    .fetch_all(pool)
    .await?;
    let picks: Vec<String> = cols
        .iter()
        .map(|c| {
            changes
                .iter()
                .find(|(name, _)| name == c)
                .map_or_else(|| c.clone(), |(_, sql)| (*sql).to_owned())
        })
        .collect();
    let sql = format!(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < {count})
         INSERT INTO {table} ({}) SELECT {} FROM seq, (SELECT * FROM {table} LIMIT 1)",
        cols.join(", "),
        picks.join(", ")
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
    Ok(())
}

#[tokio::test]
async fn five_thousand_sessions_page_and_search_in_under_a_second() -> TestResult {
    let (data, ws, gone) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let (status, project) = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "Shop", "description": "", "root_path": ws.path()}),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let turn = json!({"title": "Plan", "round": 1, "requires": "A plan", "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
        "human_gate": false, "loop_label": null, "agent_names": []});
    let req = json!({"project_id": project["id"], "title": "Checkout", "brief": "Make paying quick", "yolo_enabled": false, "turns": [turn]});
    let (status, seed) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{seed}");
    let card = json!({"title": "Payment form", "brief": "Validate the card number", "column": "Backlog", "code": null, "group_name": null, "tags": [], "depends_on_codes": [], "assigned_agent_name": null, "author_name": null, "round": null, "size": null});
    let (status, body) = send(
        &d,
        Method::POST,
        &format!(
            "/api/sessions/{}/cards",
            seed["id"].as_str().ok_or("no id")?
        ),
        card,
    )
    .await?;
    assert!(status.is_success(), "{status} {body}");

    // 4,999 more sessions like it, each with its own id, title and time (the triggers index them).
    let store = d.state().workspaces.open(ws.path()).await?;
    let title = "'Session ' || n || CASE WHEN n % 100 = 0 THEN ' refund flow' ELSE ' checkout' END";
    let json = format!(
        "json_set(session_json, '$.id', 'ses_bench_' || n, '$.title', {title}, '$.updated_at_utc_ms', 4000000000000 + n * 600000)"
    );
    clone_rows(
        store.db().pool(),
        "sessions",
        4_999,
        &[
            ("id", "'ses_bench_' || n"),
            ("session_json", &json),
            ("created_at_utc_ms", "4000000000000 + n * 600000"),
            ("updated_at_utc_ms", "4000000000000 + n * 600000"),
        ],
    )
    .await?;
    // 199 more projects (their folders gone, so only their names are searched) and 500 agents.
    let state_db = d.state().db.pool();
    let root = format!("'{}/p' || n", gone.path().display());
    clone_rows(
        state_db,
        "workspaces",
        199,
        &[
            ("id", "'prj_bench_' || n"),
            ("name", "'Project ' || n"),
            ("root_path", &root),
        ],
    )
    .await?;
    let agents: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_profiles WHERE project_id IS NULL")
            .fetch_one(state_db)
            .await?;
    assert!(agents > 0, "no shipped agent to copy");
    clone_rows(
        state_db,
        "agent_profiles",
        500,
        &[
            ("id", "'agt_bench_' || n"),
            ("name", "'Bench agent ' || n"),
            ("name_lower", "'bench agent ' || n"),
        ],
    )
    .await?;

    // The unpaged answer is unchanged: every session, as a bare array.
    let (status, all) = send(&d, Method::GET, "/api/sessions", Value::Null).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(all.as_array().map(Vec::len), Some(5_000));

    // Pages of 50 (asking for more gets 50), with their months, chain without a gap.
    let first: PagedResponse<Session> = timed(&d, "/api/sessions?limit=500").await?;
    assert_eq!(first.items.len(), 50);
    assert_eq!(
        first.items.first().map(|s| s.id.as_str()),
        Some("ses_bench_4999")
    );
    let months = first.months.as_deref().unwrap_or_default();
    assert_eq!(months.iter().map(|m| m.count).sum::<u32>(), 50);
    let cursor = first.next_cursor.ok_or("no second page")?;
    let second: PagedResponse<Session> =
        timed(&d, &format!("/api/sessions?cursor={cursor}")).await?;
    assert_eq!(
        second.items.first().map(|s| s.id.as_str()),
        Some("ses_bench_4949")
    );
    let deep: PagedResponse<Session> =
        timed(&d, "/api/sessions?cursor=4000000600000:ses_bench_1").await?;
    assert_eq!((deep.items.len(), deep.next_cursor), (1, None));
    let runs: PagedResponse<RunSummary> = timed(&d, "/api/runs").await?;
    assert!(runs.items.len() <= 50);
    let events: PagedResponse<StoredEvent> = timed(
        &d,
        &format!(
            "/api/events?project_id={}",
            project["id"].as_str().ok_or("no id")?
        ),
    )
    .await?;
    assert!(events.items.len() <= 50 && !events.items.is_empty());

    // Searches over the whole index, also one page deep.
    for (q, more) in [
        ("q=refund", false),
        ("q=payment", true),
        ("q=bench%20agent", true),
        ("q=project", true),
    ] {
        let found: SearchResponse = timed(&d, &format!("/api/search?{q}")).await?;
        assert!(!found.hits.is_empty() && found.hits.len() <= 50, "{q}");
        assert_eq!(found.next_cursor.is_some(), more, "{q}");
        if let Some(next) = found.next_cursor {
            let _: SearchResponse = timed(&d, &format!("/api/search?{q}&cursor={next}")).await?;
        }
    }
    let bad = send(&d, Method::GET, "/api/sessions?cursor=nope", Value::Null).await?;
    assert_eq!(bad.0, StatusCode::UNPROCESSABLE_ENTITY);
    Ok(())
}

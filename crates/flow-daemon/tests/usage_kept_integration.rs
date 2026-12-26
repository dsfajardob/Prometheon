//! What deleting leaves of usage (EPC-013 CONSUMPTION-04): a deleted session's tree is kept as
//! day totals and its run rows go, a removed project stays summed until it is forgotten for
//! good, and the month's total never moves or counts a run twice on the way.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{SessionId, now_utc_ms};
use flow_daemon::{DaemonConfig, DaemonDb, RunningDaemon, WorkspaceStores, start_daemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn call(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin());
    if body.is_some() {
        req = req.header(header::CONTENT_TYPE, "application/json");
    }
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn month(d: &RunningDaemon, uri: &str) -> TestResult<Value> {
    let (status, v) = call(d, Method::GET, uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{uri}: {v}");
    Ok(v)
}

fn tokens(v: &Value) -> f64 {
    v.pointer("/tokens/current")
        .and_then(Value::as_f64)
        .unwrap_or(f64::NAN)
}

const ALL: &str = "/api/dashboard?level=all&preset=last30_days";

#[tokio::test]
async fn deleting_a_session_then_its_project_keeps_the_month_total_and_counts_nothing_twice()
-> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let now = now_utc_ms();
    let store = WorkspaceStores::new().open(ws.path()).await?;
    let pool = store.db().pool().clone();
    for (id, top) in [
        ("ses_top", None),
        ("ses_kid", Some("ses_top")),
        ("ses_other", None),
    ] {
        sqlx::query(
            "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms,
                top_session_id) VALUES (?1, 'Completed', json_object('title', ?1 || ' title'), 1, 1, ?2)",
        )
        .bind(id)
        .bind(top)
        .execute(&pool)
        .await?;
    }
    // Two runs of the top session on one day and CLI, one of the session inside it, one of
    // another session, and a demo run of the top session (removed, never kept).
    for (inv, session, input, demo) in [
        ("inv_1", "ses_top", 100, 0),
        ("inv_2", "ses_top", 200, 0),
        ("inv_3", "ses_kid", 400, 0),
        ("inv_4", "ses_other", 800, 0),
        ("inv_demo", "ses_top", 9_000_000, 1),
    ] {
        sqlx::query(
            "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id, model,
                session_id, input_tokens, output_tokens, started_at_utc_ms, finished_at_utc_ms,
                is_demo, billing_class, cost_usd)
             VALUES (?1, 'run_' || ?1, 'n', 'agt_0', 'Codex', 'gpt-x', ?2, ?3, 10, ?4, ?4 + 1000, ?5,
                'billed', 0.25)",
        )
        .bind(inv)
        .bind(session)
        .bind(input)
        .bind(now - 2 * 86_400_000)
        .bind(demo)
        .execute(&pool)
        .await?;
    }
    let want = f64::from(100 + 200 + 400 + 800 + 4 * 10);

    assert!(
        store
            .db()
            .delete_session(&SessionId::new("ses_top"), (0, now))
            .await?
    );
    let kept: Vec<(String, String, i64, i64, i64, f64, i64)> = sqlx::query_as(
        "SELECT entity_id, entity_label, runs, input_tokens, output_tokens, billed_usd,
            billed_priced_runs FROM usage_kept",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(
        kept,
        [(
            "ses_top".into(),
            "ses_top title".into(),
            3,
            700,
            30,
            0.75,
            3
        )]
    );
    let left: Vec<String> = sqlx::query_scalar("SELECT invocation_id FROM usage_records")
        .fetch_all(&pool)
        .await?;
    assert_eq!(
        left,
        ["inv_4"],
        "the tree's rows, demo included, are gone; the other stays"
    );
    drop(store);
    drop(pool);

    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon(support::accepted(config)).await?;
    let project = json!({"name": "Shop", "description": "", "root_path": ws.path()});
    let (status, created) = call(&d, Method::POST, "/api/projects", Some(project.clone())).await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let pid = created["id"].as_str().ok_or("no project id")?.to_owned();
    let all = month(&d, ALL).await?;
    assert_eq!(tokens(&all), want);
    let at_project = month(
        &d,
        &format!("/api/dashboard?level=project&project_id={pid}"),
    )
    .await?;
    let deleted = (at_project["rows"].as_array().ok_or("rows")?.iter())
        .find(|r| r["kind"] == "deleted")
        .ok_or("a deleted sessions row")?;
    assert_eq!(
        (deleted["runs"].as_f64(), deleted["removed"].as_bool()),
        (Some(3.0), Some(true))
    );

    // Removing the project keeps it summed, marked; it leaves the projects list.
    let (status, _) = call(&d, Method::DELETE, &format!("/api/projects/{pid}"), None).await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, listed) = call(&d, Method::GET, "/api/projects", None).await?;
    assert!(
        !listed.to_string().contains(&pid),
        "a removed project is not listed: {listed}"
    );
    let all = month(&d, ALL).await?;
    assert_eq!(tokens(&all), want);
    assert_eq!(
        (
            all["rows"][0]["removed"].as_bool(),
            all["rows"][0]["runs"].as_f64()
        ),
        (Some(true), Some(4.0))
    );

    // Adding the folder again brings back the same project with its totals.
    let (status, again) = call(&d, Method::POST, "/api/projects", Some(project)).await?;
    assert_eq!(status, StatusCode::CREATED, "{again}");
    assert_eq!(again["id"].as_str(), Some(pid.as_str()));
    let all = month(&d, ALL).await?;
    assert_eq!(
        (tokens(&all), all["rows"][0]["removed"].as_bool()),
        (want, Some(false))
    );

    // Forgetting for good is only for a removed project, and takes its totals with it.
    let forget = format!("/api/projects/{pid}/forget");
    assert_eq!(
        call(&d, Method::POST, &forget, None).await?.0,
        StatusCode::NOT_FOUND
    );
    call(&d, Method::DELETE, &format!("/api/projects/{pid}"), None).await?;
    assert_eq!(
        call(&d, Method::POST, &forget, None).await?.0,
        StatusCode::NO_CONTENT
    );
    let all = month(&d, ALL).await?;
    assert_eq!(
        (tokens(&all), all["rows"].as_array().map(Vec::len)),
        (0.0, Some(0))
    );
    Ok(())
}

#[tokio::test]
async fn a_live_project_whose_store_cannot_be_read_is_counted_apart_and_the_others_still_sum()
-> TestResult {
    let (data, good, broken) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let now = now_utc_ms();
    let store = WorkspaceStores::new().open(good.path()).await?;
    sqlx::query(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id,
            input_tokens, output_tokens, started_at_utc_ms, finished_at_utc_ms)
         VALUES ('inv_1', 'run_1', 'n', 'agt_0', 'Codex', 70, 5, ?1, ?1 + 1000)",
    )
    .bind(now - 86_400_000)
    .execute(store.db().pool())
    .await?;
    drop(store);
    // A live project whose store.db is not a database.
    let dot = broken.path().join(".prometheon");
    std::fs::create_dir_all(&dot)?;
    std::fs::write(
        dot.join("store.db"),
        b"this is not a SQLite database, not at all",
    )?;
    let db = DaemonDb::connect(data.path()).await?;
    for (id, root) in [("prj_good", good.path()), ("prj_broken", broken.path())] {
        sqlx::query(
            "INSERT INTO workspaces (id, name, root_path, created_at_utc_ms, updated_at_utc_ms)
             VALUES (?1, ?1, ?2, 1, 1)",
        )
        .bind(id)
        .bind(std::fs::canonicalize(root)?.to_string_lossy().into_owned())
        .execute(db.pool())
        .await?;
    }
    db.pool().close().await;

    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon(support::accepted(config)).await?;
    let all = month(&d, ALL).await?;
    assert_eq!(tokens(&all), 75.0);
    let omitted: Vec<(String, f64)> = (all["omitted"].as_array().ok_or("omitted")?.iter())
        .map(|o| {
            (
                o["reason"].as_str().unwrap_or("").to_owned(),
                o["runs"].as_f64().unwrap_or(0.0),
            )
        })
        .collect();
    assert!(
        omitted.contains(&("store_unavailable".to_owned(), 1.0)),
        "the unreadable project is counted apart: {omitted:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_state_db_at_1_takes_the_removed_mark_and_keeps_its_projects() -> TestResult {
    let data = TempDir::new()?;
    let db = DaemonDb::connect(data.path()).await?;
    sqlx::query(
        "INSERT INTO workspaces (id, name, root_path, created_at_utc_ms, updated_at_utc_ms)
         VALUES ('prj_old', 'Old', '/somewhere/old', 1, 1)",
    )
    .execute(db.pool())
    .await?;
    sqlx::raw_sql("ALTER TABLE workspaces DROP COLUMN removed_at_utc_ms; PRAGMA user_version = 1")
        .execute(db.pool())
        .await?;
    db.pool().close().await;

    let db = DaemonDb::connect(data.path()).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(db.pool())
        .await?;
    assert_eq!(version, 2);
    let listed = db.list_workspaces().await?;
    assert_eq!(
        listed.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["prj_old"]
    );
    let id = listed[0].id.clone();
    assert!(db.mark_workspace_removed(&id, 5).await?);
    assert!(db.list_workspaces().await?.is_empty());
    assert_eq!(db.list_removed_workspaces().await?.len(), 1);
    Ok(())
}

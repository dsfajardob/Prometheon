//! USAGE-01: the store's usage_records table and its views: a count no record reported sums to
//! NULL ("not reported"), a reported 0 stays 0, and demo records are never counted.

use flow_contracts::{UsageGroupBy, WorkspacePaths};
use flow_daemon::WorkspaceDb;
use sqlx::Row;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type N = Option<i64>;
/// (id, agent, round, turn, input, output, cached, started, finished, tools, valid, limit, demo)
type Row13 = (
    &'static str,
    &'static str,
    i64,
    &'static str,
    N,
    N,
    N,
    i64,
    N,
    N,
    N,
    i64,
    i64,
);

#[tokio::test]
async fn usage_views_keep_not_reported_apart_from_zero_and_skip_demos() -> TestResult {
    let ws = TempDir::new()?;
    let paths = WorkspacePaths::of(ws.path());
    std::fs::create_dir_all(&paths.root)?;
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let pool = db.pool();
    let rows: [Row13; 4] = [
        (
            "inv_a",
            "agt_a",
            1,
            "trn_1",
            Some(100),
            Some(50),
            None,
            1000,
            Some(3000),
            Some(2),
            Some(1),
            0,
            0,
        ),
        (
            "inv_b",
            "agt_a",
            2,
            "trn_2",
            None,
            Some(0),
            Some(10),
            0,
            Some(500),
            None,
            Some(0),
            1,
            0,
        ),
        (
            "inv_c", "agt_b", 1, "trn_1", None, None, None, 0, None, None, None, 0, 0,
        ),
        (
            "inv_d",
            "agt_a",
            1,
            "trn_1",
            Some(999),
            Some(999),
            Some(999),
            0,
            Some(9),
            Some(9),
            Some(1),
            0,
            1,
        ),
    ];
    for (
        id,
        agent,
        round,
        turn,
        input,
        output,
        cached,
        started,
        finished,
        tools,
        valid,
        limit,
        demo,
    ) in rows
    {
        sqlx::query(
            "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id,
                 flow_id, session_id, turn_id, round, input_tokens, output_tokens, cached_tokens,
                 started_at_utc_ms, finished_at_utc_ms, tool_calls, valid_output, limit_hit, is_demo)
             VALUES (?1, 'run_1', 'build', ?2, 'ClaudeCode', 'flw_1', 'ses_1', ?3, ?4, ?5, ?6, ?7,
                 ?8, ?9, ?10, ?11, ?12, ?13)",
        )
        .bind(id).bind(agent).bind(turn).bind(round).bind(input).bind(output).bind(cached)
        .bind(started).bind(finished).bind(tools).bind(valid).bind(limit).bind(demo)
        .execute(pool)
        .await?;
    }
    let by_agent = sqlx::query("SELECT * FROM usage_by_agent ORDER BY key")
        .fetch_all(pool)
        .await?;
    let read = |i: usize, col: &str| -> Result<Option<i64>, sqlx::Error> {
        by_agent
            .get(i)
            .ok_or(sqlx::Error::RowNotFound)?
            .try_get(col)
    };
    let cols = [
        "invocations",
        "input_tokens",
        "output_tokens",
        "cached_tokens",
        "input_not_reported",
        "output_not_reported",
        "cached_not_reported",
        "duration_ms",
        "tool_calls",
        "checked_outputs",
        "valid_outputs",
        "limit_hits",
    ];
    let a: Vec<_> = cols.iter().map(|c| read(0, c)).collect::<Result<_, _>>()?;
    let b: Vec<_> = cols.iter().map(|c| read(1, c)).collect::<Result<_, _>>()?;
    assert_eq!(
        a,
        [2, 100, 50, 10, 1, 0, 1, 2500, 2, 2, 1, 1]
            .map(Some)
            .to_vec(),
        "agt_a: the demo is not counted"
    );
    assert_eq!(
        b,
        [
            Some(1),
            None,
            None,
            None,
            Some(1),
            Some(1),
            Some(1),
            Some(0),
            None,
            Some(0),
            Some(0),
            Some(0)
        ]
        .to_vec(),
        "agt_b reported nothing: its sums are NULL, not 0"
    );
    // Every group's view counts the same three records.
    for group in UsageGroupBy::ALL {
        let sql = format!("SELECT SUM(invocations) AS n FROM {}", group.view());
        let n: i64 = sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_one(pool)
            .await?
            .try_get("n")?;
        assert_eq!(n, 3, "{group:?}");
    }
    let rounds: Vec<String> = sqlx::query_scalar("SELECT key FROM usage_by_round ORDER BY key")
        .fetch_all(pool)
        .await?;
    assert_eq!(rounds, ["ses_1:1", "ses_1:2"]);
    let indexes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'usage_records'
             AND name LIKE 'idx_usage_records_%'",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(indexes, 8);
    Ok(())
}

/// PRICING-01: a usage record's cost is set once and then frozen; the user's plan prices are
/// one per CLI and day.
#[tokio::test]
async fn a_run_cost_is_frozen_once_set_and_plan_prices_are_one_per_day() -> TestResult {
    let ws = TempDir::new()?;
    let paths = WorkspacePaths::of(ws.path());
    std::fs::create_dir_all(&paths.root)?;
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let pool = db.pool();
    sqlx::query(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, started_at_utc_ms)
         VALUES ('inv_p', 'run_p', 'n', 'agt_a', 0)",
    )
    .execute(pool)
    .await?;
    let used: (i64, Option<f64>) =
        sqlx::query_as("SELECT used_library_tool, cost_usd FROM usage_records")
            .fetch_one(pool)
            .await?;
    assert_eq!(used, (0, None));
    let set = "UPDATE usage_records SET cost_usd = ?1, cost_source = ?2, price_date = '2026-12-01',
        billing_class = 'plan' WHERE invocation_id = 'inv_p'";
    sqlx::query(set)
        .bind(0.42)
        .bind("catalog")
        .execute(pool)
        .await?;
    // The same cost again changes nothing; another one is refused.
    sqlx::query(set)
        .bind(0.42)
        .bind("catalog")
        .execute(pool)
        .await?;
    let changed = sqlx::query(set)
        .bind(0.5)
        .bind("catalog")
        .execute(pool)
        .await;
    assert!(changed.is_err_and(|e| e.to_string().contains("does not change")));
    // Other columns still change.
    sqlx::query("UPDATE usage_records SET used_library_tool = 1")
        .execute(pool)
        .await?;
    let bad =
        sqlx::query("UPDATE usage_records SET billing_class = 'free' WHERE cost_source IS NULL")
            .execute(pool)
            .await;
    assert!(bad.is_ok(), "no row without a cost: nothing to check");
    let unknown = sqlx::query(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, started_at_utc_ms,
            billing_class) VALUES ('inv_q', 'run_p', 'n', 'agt_a', 0, 'free')",
    )
    .execute(pool)
    .await;
    assert!(unknown.is_err(), "a billing class is plan or billed");

    let plan = "INSERT INTO plan_prices (harness_id, plan_name, monthly_usd, effective_from,
        created_at_utc_ms) VALUES ('ClaudeCode', 'Max', ?1, ?2, 0)";
    sqlx::query(plan)
        .bind(100.0)
        .bind("2026-12-01")
        .execute(pool)
        .await?;
    sqlx::query(plan)
        .bind(200.0)
        .bind("2027-01-01")
        .execute(pool)
        .await?;
    assert!(
        sqlx::query(plan)
            .bind(90.0)
            .bind("2026-12-01")
            .execute(pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query(plan)
            .bind(-1.0)
            .bind("2027-02-01")
            .execute(pool)
            .await
            .is_err()
    );
    Ok(())
}

//! USAGE-01: the store's usage_records table and its totals: a count no record reported sums to
//! NULL ("not reported"), a reported 0 stays 0, and demo records are never counted.

use flow_contracts::{UsageGroupBy, UsageTotals, WorkspacePaths};
use flow_daemon::{
    WorkspaceDb,
    usage_db::{UsageFilter, groups},
};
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
async fn usage_totals_keep_not_reported_apart_from_zero_and_skip_demos() -> TestResult {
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
    let all = UsageFilter::default();
    let by_agent = groups(pool, &all, UsageGroupBy::Agent, None, false)
        .await?
        .kept;
    let cols = |t: &UsageTotals| -> Vec<Option<i64>> {
        let n = |v: u32| Some(i64::from(v));
        let tok = |v: Option<u64>| v.and_then(|v| i64::try_from(v).ok());
        vec![
            n(t.invocations),
            tok(t.tokens.input_tokens),
            tok(t.tokens.output_tokens),
            tok(t.tokens.cached_tokens),
            n(t.input_not_reported),
            n(t.output_not_reported),
            n(t.cached_not_reported),
            i64::try_from(t.duration_ms).ok(),
            t.tool_calls.map(i64::from),
            n(t.checked_outputs),
            n(t.valid_outputs),
            n(t.limit_hits),
        ]
    };
    let (a, b) = match by_agent.as_slice() {
        [a, b] => (cols(a), cols(b)),
        other => return Err(format!("{} agents", other.len()).into()),
    };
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
    // Every grouping counts the same three records; past a limit, the rest are one row.
    for group in UsageGroupBy::ALL {
        let read = groups(pool, &all, group, Some(1), false).await?;
        let rest = read.rest.as_ref().map_or(0, |r| r.invocations);
        let n: u32 = read.kept.iter().map(|g| g.invocations).sum::<u32>() + rest;
        assert_eq!((n, read.kept.len() <= 1), (3, true), "{group:?}");
    }
    let rounds = groups(pool, &all, UsageGroupBy::Round, None, false)
        .await?
        .kept;
    let mut keys: Vec<_> = rounds.iter().filter_map(|r| r.key.clone()).collect();
    keys.sort();
    assert_eq!(keys, ["ses_1:1", "ses_1:2"]);
    let indexes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'usage_records'
             AND name LIKE 'idx_usage_records_%'",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(indexes, 9);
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

/// USAGE review 1: a store at 55 holding invocations takes step 56 with their usage records
/// filled once: an old row's counts are reported only where it counted some, the rest is NULL,
/// and a second pass changes nothing.
#[tokio::test]
async fn a_store_at_55_with_invocations_upgrades_with_their_usage_kept() -> TestResult {
    use flow_daemon::usage_db::{UsageFilter, totals};
    let ws = TempDir::new()?;
    let paths = WorkspacePaths::of(ws.path());
    std::fs::create_dir_all(&paths.root)?;
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    let snapshot = r#"{"provider":"ClaudeCode","model":"m1","effort":"high"}"#;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
            VALUES ('ses_1', 'Running', '{{\"turns\":[{{\"id\":\"trn_1\",\"round\":2}}]}}', 0, 0);
         INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms)
            VALUES ('run_1', 'flw_1', '{{}}', 'Succeeded', 0), ('run_t', 'flw_t', '{{}}', 'Succeeded', 0);
         INSERT INTO trial_runs (run_id, agent_id, brief) VALUES ('run_t', 'agt_a', 'Try it');
         INSERT INTO invocations (id, run_id, node_id, agent_id, iteration, is_demo, succeeded,
            started_at_utc_ms, duration_ms, input_tokens, output_tokens, incomplete_metrics, kind,
            session_id, turn_id, agent_snapshot_json, output_validation_json, error_class)
         VALUES
            ('inv_1', 'run_1', 'dev', 'agt_a', 1, 0, 1, 1000, 500, 100, 40, 0, 'work', 'ses_1',
                'trn_1', '{snapshot}', '[{{\"passed\":false}},{{\"passed\":true}}]', NULL),
            ('inv_2', 'run_1', 'qa', 'agt_b', 1, 0, 0, 2000, 300, 0, 0, 0, 'consult', 'ses_1',
                'trn_1', '{snapshot}', '[]', 'rate_limit'),
            ('inv_3', 'run_t', 'dev', 'agt_a', 1, 0, 1, 3000, 100, 5, 5, 0, 'work', NULL, NULL,
                '{snapshot}', '[]', NULL);
         INSERT INTO invocation_usage (invocation_id, model, input_tokens, output_tokens,
            cached_input_tokens) VALUES ('inv_1', 'm1', 100, 40, 7), ('inv_3', 'm1', 5, 5, 0);
         DROP TABLE usage_records;
         PRAGMA user_version = 55"
    )))
    .execute(db.pool())
    .await?;
    db.pool().close().await;
    drop(db);

    type Kept = (
        String,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<String>,
        Option<i64>,
    );
    let read = |pool: sqlx::SqlitePool| async move {
        let rows: Vec<Kept> = sqlx::query_as(
            "SELECT invocation_id || ':' || source || ':' || COALESCE(harness_id, '-') || ':'
                || COALESCE(model, '-') || ':' || COALESCE(flow_id, '-') || ':'
                || COALESCE(round, '-') || ':' || limit_hit,
                input_tokens, output_tokens, cached_tokens, consult_target, valid_output
             FROM usage_records ORDER BY invocation_id",
        )
        .fetch_all(&pool)
        .await?;
        Ok::<_, sqlx::Error>(rows)
    };
    let upgraded = WorkspaceDb::connect(&paths.store_db).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(upgraded.pool())
        .await?;
    assert!(version >= 56, "{version}");
    let kept = read(upgraded.pool().clone()).await?;
    assert_eq!(
        kept,
        [
            (
                "inv_1:run:ClaudeCode:m1:flw_1:2:0".to_owned(),
                Some(100),
                Some(40),
                Some(7),
                None,
                Some(1)
            ),
            // It counted none: not reported, never 0.
            (
                "inv_2:run:ClaudeCode:m1:flw_1:2:1".to_owned(),
                None,
                None,
                None,
                Some("qa".to_owned()),
                None
            ),
            // Its old cached count of 0 is how a row without one read: not reported.
            (
                "inv_3:trial:ClaudeCode:m1:flw_t:-:0".to_owned(),
                Some(5),
                Some(5),
                None,
                None,
                None
            ),
        ]
    );
    // What the session report reads: the old counts, a missing count apart.
    let filter = UsageFilter {
        session_id: Some(flow_contracts::SessionId::new("ses_1")),
        ..UsageFilter::default()
    };
    let session = totals(upgraded.pool(), &filter).await?;
    assert_eq!(
        (
            session.invocations,
            session.tokens.input_tokens,
            session.input_not_reported,
            session.limit_hits
        ),
        (2, Some(100), 1, 1)
    );
    upgraded.pool().close().await;
    drop(upgraded);

    // A second pass changes nothing.
    let again = WorkspaceDb::connect(&paths.store_db).await?;
    assert_eq!(read(again.pool().clone()).await?, kept);
    Ok(())
}

/// PRICING-01 (Line A): a populated store at 56 takes step 57 with its rows kept: their cost is
/// not set yet, no library tool is counted, an invocation without a record does not get one
/// (step 56 filled them once), and the frozen-cost trigger guards the new columns.
#[tokio::test]
async fn a_populated_store_at_56_upgrades_to_57_with_its_rows_kept() -> TestResult {
    let ws = TempDir::new()?;
    let paths = WorkspacePaths::of(ws.path());
    std::fs::create_dir_all(&paths.root)?;
    let db = WorkspaceDb::connect(&paths.store_db).await?;
    sqlx::raw_sql(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, input_tokens,
            output_tokens, started_at_utc_ms, source)
         VALUES ('inv_a', 'run_1', 'dev', 'agt_a', 100, 40, 1, 'run'),
            ('inv_b', 'run_1', 'qa', 'agt_b', NULL, NULL, 2, 'trial');
         INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, input_tokens,
            output_tokens) VALUES ('inv_late', 'run_1', 'dev', 'agt_a', 3, 5, 5);
         DROP TRIGGER usage_records_cost_frozen;
         DROP TABLE plan_prices;
         ALTER TABLE usage_records DROP COLUMN cost_usd;
         ALTER TABLE usage_records DROP COLUMN cost_source;
         ALTER TABLE usage_records DROP COLUMN price_date;
         ALTER TABLE usage_records DROP COLUMN billing_class;
         ALTER TABLE usage_records DROP COLUMN used_library_tool;
         PRAGMA user_version = 56",
    )
    .execute(db.pool())
    .await?;
    db.pool().close().await;
    drop(db);

    let upgraded = WorkspaceDb::connect(&paths.store_db).await?;
    let pool = upgraded.pool();
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await?;
    assert_eq!(version, 57);
    type Kept = (
        String,
        Option<i64>,
        Option<i64>,
        String,
        Option<f64>,
        Option<String>,
        i64,
    );
    let rows: Vec<Kept> = sqlx::query_as(
        "SELECT invocation_id, input_tokens, output_tokens, source, cost_usd, cost_source,
            used_library_tool FROM usage_records ORDER BY invocation_id",
    )
    .fetch_all(pool)
    .await?;
    assert_eq!(
        rows,
        [
            (
                "inv_a".to_owned(),
                Some(100),
                Some(40),
                "run".to_owned(),
                None,
                None,
                0
            ),
            (
                "inv_b".to_owned(),
                None,
                None,
                "trial".to_owned(),
                None,
                None,
                0
            ),
        ]
    );
    let prices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM plan_prices")
        .fetch_one(pool)
        .await?;
    assert_eq!(prices, 0);
    // The cost is set once, then frozen.
    sqlx::query("UPDATE usage_records SET cost_usd = 0.5, cost_source = 'catalog' WHERE invocation_id = 'inv_a'")
        .execute(pool)
        .await?;
    let refrozen =
        sqlx::query("UPDATE usage_records SET cost_usd = 0.9 WHERE invocation_id = 'inv_a'")
            .execute(pool)
            .await;
    assert!(refrozen.is_err());
    Ok(())
}

//! Usage records of a workspace (FTR-USAGE): one row per finished invocation, written in the
//! same transaction as its `invocations` row, and the SQL totals the usage routes read. A count
//! the CLI did not report is NULL ("not reported"), never 0; demo records are never summed.

use flow_contracts::{
    AgentId, ConsultCell, InvocationRecord, NodeId, ReportedTokens, RunId, SessionId, UsageGroupBy,
    UsageTotals,
    harness::AdapterErrorClass,
    session_runtime::{InvocationKind, InvocationPlan, InvocationResult},
};
use sqlx::{Row, SqliteConnection, SqlitePool, sqlite::SqliteRow};

fn int(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn count(row: &SqliteRow, col: &str) -> Result<u32, sqlx::Error> {
    let n: Option<i64> = row.try_get(col)?;
    Ok(u32::try_from(n.unwrap_or(0)).unwrap_or(u32::MAX))
}

fn tokens(row: &SqliteRow, col: &str) -> Result<Option<u64>, sqlx::Error> {
    let n: Option<i64> = row.try_get(col)?;
    Ok(n.map(|n| u64::try_from(n).unwrap_or(0)))
}

/// Stores the usage record of a finished invocation, replacing an earlier one of the same id.
/// Its flow comes from its run, its round from its turn as the session holds it now.
pub(crate) async fn insert_record(
    conn: &mut SqliteConnection,
    plan: &InvocationPlan,
    result: &InvocationResult,
) -> Result<(), sqlx::Error> {
    let reported = result.reported.unwrap_or_default();
    let finished = result
        .started_at_utc_ms
        .saturating_add(int(result.duration_ms));
    let consult_target = (plan.kind == InvocationKind::Consult).then_some(plan.node_id.as_str());
    let valid = (result.output_validation.last()).map(|check| i64::from(check.passed));
    let limit_hit = result.error_class == Some(AdapterErrorClass::RateLimit);
    let snapshot = &plan.agent_snapshot;
    sqlx::query(
        "INSERT OR REPLACE INTO usage_records (invocation_id, run_id, node_id, agent_id,
            harness_id, model, effort, flow_id, session_id, turn_id, card_id, round, iteration,
            parent_invocation_id, consult_target, input_tokens, output_tokens, cached_tokens,
            started_at_utc_ms, first_output_at_utc_ms, finished_at_utc_ms, agent_turns,
            tool_calls, valid_output, limit_hit, is_demo, source)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, (SELECT flow_id FROM runs WHERE id = ?2), ?8, ?9,
            ?10,
            (SELECT json_extract(t.value, '$.round') FROM sessions AS s,
                json_each(s.session_json, '$.turns') AS t
             WHERE s.id = ?8 AND json_valid(s.session_json)
                AND json_extract(t.value, '$.id') = ?9),
            ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, 0,
            CASE WHEN EXISTS (SELECT 1 FROM trial_runs WHERE run_id = ?2) THEN 'trial'
                ELSE 'run' END)",
    )
    .bind(&plan.invocation_id)
    .bind(plan.run_id.as_str())
    .bind(plan.node_id.as_str())
    .bind(plan.agent_id.as_str())
    .bind(snapshot.provider.as_str())
    .bind(Some(snapshot.model.as_str()).filter(|m| !m.is_empty()))
    .bind(snapshot.effort.as_ref().map(|e| e.as_str()))
    .bind(plan.session_id.as_ref().map(|s| s.0.as_str()))
    .bind(plan.turn_id.as_ref().map(|t| t.0.as_str()))
    .bind(plan.card_id.as_ref().map(|c| c.0.as_str()))
    .bind(i64::from(plan.iteration))
    .bind(plan.parent_invocation_id.as_deref())
    .bind(consult_target)
    .bind(reported.tokens.input_tokens.map(int))
    .bind(reported.tokens.output_tokens.map(int))
    .bind(reported.tokens.cached_tokens.map(int))
    .bind(result.started_at_utc_ms)
    .bind(result.first_output_at_utc_ms)
    .bind(finished)
    .bind(reported.agent_turns.map(i64::from))
    .bind(reported.tool_calls.map(i64::from))
    .bind(valid)
    .bind(i64::from(limit_hit))
    .execute(conn)
    .await?;
    Ok(())
}

/// Stores the usage record of a custom program's test run (FTR-USAGE: test runs spend real
/// tokens). Its record counts none when it reported none.
pub(crate) async fn insert_trial_record(
    pool: &SqlitePool,
    inv: &InvocationRecord,
    kpis_json: &str,
) -> Result<(), sqlx::Error> {
    let unreported = inv.incomplete_metrics && inv.input_tokens == 0 && inv.output_tokens == 0;
    let count = |n: u64| (!unreported).then_some(int(n));
    sqlx::query(
        "INSERT OR REPLACE INTO usage_records (invocation_id, run_id, node_id, agent_id,
            iteration, input_tokens, output_tokens, started_at_utc_ms, finished_at_utc_ms,
            custom_kpis_json, is_demo, source)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'trial')",
    )
    .bind(&inv.id)
    .bind(inv.run_id.as_str())
    .bind(inv.node_id.as_str())
    .bind(inv.agent_id.as_str())
    .bind(i64::from(inv.iteration))
    .bind(count(inv.input_tokens))
    .bind(count(inv.output_tokens))
    .bind(inv.started_at_utc_ms)
    .bind(inv.started_at_utc_ms.saturating_add(int(inv.duration_ms)))
    .bind(kpis_json)
    .bind(i64::from(inv.is_demo))
    .execute(pool)
    .await?;
    Ok(())
}

/// The totals columns, as each `usage_by_<group>` view has them.
const TOTALS: &str = "COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, COALESCE(SUM(limit_hit), 0) AS limit_hits";

/// Which records a read counts: those of one session and/or one flow (never demos).
#[derive(Clone, Debug, Default)]
pub(crate) struct UsageFilter {
    pub session_id: Option<SessionId>,
    pub flow_id: Option<String>,
}

impl UsageFilter {
    /// `WHERE` over `?1` (session) and `?2` (flow): a filter that is not set matches all.
    const WHERE: &'static str =
        "is_demo = 0 AND (?1 IS NULL OR session_id = ?1) AND (?2 IS NULL OR flow_id = ?2)";
}

const fn key_of(group: UsageGroupBy) -> &'static str {
    match group {
        UsageGroupBy::Agent => "agent_id",
        UsageGroupBy::Harness => "harness_id",
        UsageGroupBy::Card => "card_id",
        UsageGroupBy::Turn => "turn_id",
        UsageGroupBy::Round => "session_id || ':' || round",
        UsageGroupBy::Session => "session_id",
        UsageGroupBy::Flow => "flow_id",
        UsageGroupBy::Source => "source",
    }
}

fn totals_of(row: &SqliteRow) -> Result<UsageTotals, sqlx::Error> {
    let duration: i64 = row.try_get("duration_ms")?;
    let calls: Option<i64> = row.try_get("tool_calls")?;
    Ok(UsageTotals {
        key: row.try_get("key")?,
        invocations: count(row, "invocations")?,
        tokens: ReportedTokens {
            input_tokens: tokens(row, "input_tokens")?,
            output_tokens: tokens(row, "output_tokens")?,
            cached_tokens: tokens(row, "cached_tokens")?,
        },
        input_not_reported: count(row, "input_not_reported")?,
        output_not_reported: count(row, "output_not_reported")?,
        cached_not_reported: count(row, "cached_not_reported")?,
        duration_ms: u64::try_from(duration).unwrap_or(0),
        tool_calls: calls.map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        checked_outputs: count(row, "checked_outputs")?,
        valid_outputs: count(row, "valid_outputs")?,
        limit_hits: count(row, "limit_hits")?,
    })
}

/// The totals of the records `filter` matches.
pub(crate) async fn totals(
    pool: &SqlitePool,
    filter: &UsageFilter,
) -> Result<UsageTotals, sqlx::Error> {
    let sql = format!(
        "SELECT NULL AS key, {TOTALS} FROM usage_records WHERE {}",
        UsageFilter::WHERE
    );
    let row = (sqlx::query(sqlx::AssertSqlSafe(sql)))
        .bind(filter.session_id.as_ref().map(|s| s.0.as_str()))
        .bind(filter.flow_id.as_deref())
        .fetch_one(pool)
        .await?;
    totals_of(&row)
}

/// One row per group of the records `filter` matches, most tokens first; with `limit`, only
/// that many, and only groups with a key.
pub(crate) async fn groups(
    pool: &SqlitePool,
    filter: &UsageFilter,
    group: UsageGroupBy,
    limit: Option<u32>,
) -> Result<Vec<UsageTotals>, sqlx::Error> {
    let key = key_of(group);
    let keyed = if limit.is_some() {
        format!(" AND {key} IS NOT NULL")
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT {key} AS key, {TOTALS} FROM usage_records WHERE {}{keyed} GROUP BY {key}
         ORDER BY COALESCE(SUM(input_tokens), 0) + COALESCE(SUM(output_tokens), 0) DESC, key
         LIMIT ?3",
        UsageFilter::WHERE
    );
    let rows = (sqlx::query(sqlx::AssertSqlSafe(sql)))
        .bind(filter.session_id.as_ref().map(|s| s.0.as_str()))
        .bind(filter.flow_id.as_deref())
        .bind(limit.map_or(-1, i64::from))
        .fetch_all(pool)
        .await?;
    rows.iter().map(totals_of).collect()
}

/// The agents of a session with a record whose input or output count was not reported, or
/// that never finished.
pub(crate) async fn incomplete_agents(
    pool: &SqlitePool,
    session: &SessionId,
) -> Result<Vec<AgentId>, sqlx::Error> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT agent_id FROM usage_records
         WHERE is_demo = 0 AND session_id = ?1
            AND (input_tokens IS NULL OR output_tokens IS NULL OR finished_at_utc_ms IS NULL)
         ORDER BY agent_id",
    )
    .bind(session.0.as_str())
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().map(AgentId::new).collect())
}

/// A session's consult matrix: who asked whom, how often, with the consults' tokens.
pub(crate) async fn consults(
    pool: &SqlitePool,
    session: &SessionId,
) -> Result<Vec<ConsultCell>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT asker.agent_id AS asker, c.agent_id AS target, COUNT(*) AS n,
            SUM(c.input_tokens) AS input_tokens, SUM(c.output_tokens) AS output_tokens,
            SUM(c.cached_tokens) AS cached_tokens
         FROM usage_records AS c JOIN usage_records AS asker
            ON asker.invocation_id = c.parent_invocation_id
         WHERE c.is_demo = 0 AND c.session_id = ?1 AND c.consult_target IS NOT NULL
         GROUP BY asker.agent_id, c.agent_id ORDER BY asker.agent_id, c.agent_id",
    )
    .bind(session.0.as_str())
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ConsultCell {
                asker_agent_id: AgentId::new(row.try_get::<String, _>("asker")?),
                target_agent_id: AgentId::new(row.try_get::<String, _>("target")?),
                consults: count(row, "n")?,
                tokens: ReportedTokens {
                    input_tokens: tokens(row, "input_tokens")?,
                    output_tokens: tokens(row, "output_tokens")?,
                    cached_tokens: tokens(row, "cached_tokens")?,
                },
            })
        })
        .collect()
}

/// The reported counts of one run per node, to put on the session's turn.
pub(crate) async fn reported_by_node(
    pool: &SqlitePool,
    run_id: &RunId,
) -> Result<Vec<(NodeId, ReportedTokens)>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT node_id, SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
            SUM(cached_tokens) AS cached_tokens
         FROM usage_records WHERE run_id = ?1 AND is_demo = 0
         GROUP BY node_id ORDER BY node_id",
    )
    .bind(run_id.as_str())
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            let tokens = ReportedTokens {
                input_tokens: tokens(row, "input_tokens")?,
                output_tokens: tokens(row, "output_tokens")?,
                cached_tokens: tokens(row, "cached_tokens")?,
            };
            Ok((NodeId::new(row.try_get::<String, _>("node_id")?), tokens))
        })
        .collect()
}

//! Usage records of a workspace (FTR-USAGE): one row per finished invocation, written in the
//! same transaction as its `invocations` row, and the SQL totals the usage routes read. A count
//! the CLI did not report is NULL ("not reported"), never 0; demo records are never summed.

use flow_contracts::{
    AgentId, ConsultCell, InvocationRecord, MoneyBreakdown, NodeId, ReportedTokens, RunId,
    SessionId, UsageGroupBy, UsageTotals,
    harness::AdapterErrorClass,
    session_runtime::{InvocationKind, InvocationPlan, InvocationResult},
};
use flow_engine::mask_secrets;
use flow_engine::time_figures::RunSpan;
use sqlx::{Row, SqliteConnection, SqlitePool, sqlite::SqliteRow};

fn int(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub(crate) fn count(row: &SqliteRow, col: &str) -> Result<u32, sqlx::Error> {
    let n: Option<i64> = row.try_get(col)?;
    Ok(u32::try_from(n.unwrap_or(0)).unwrap_or(u32::MAX))
}

pub(crate) fn tokens(row: &SqliteRow, col: &str) -> Result<Option<u64>, sqlx::Error> {
    let n: Option<i64> = row.try_get(col)?;
    Ok(n.map(|n| u64::try_from(n).unwrap_or(0)))
}

/// The round of a record's turn, as its session holds it now (`?s` session, `?t` turn).
const ROUND_OF: &str = "(SELECT json_extract(t.value, '$.round') FROM sessions AS s,
    json_each(s.session_json, '$.turns') AS t
    WHERE s.id = {s} AND json_valid(s.session_json) AND json_extract(t.value, '$.id') = {t})";

/// The columns a usage record's later write replaces; its cost (FTR-PRICING) is kept once set.
const UPSERT_TAIL: &str = "ON CONFLICT (invocation_id) DO UPDATE SET run_id = excluded.run_id,
    node_id = excluded.node_id, agent_id = excluded.agent_id, harness_id = excluded.harness_id,
    model = excluded.model, effort = excluded.effort, flow_id = excluded.flow_id,
    session_id = excluded.session_id, turn_id = excluded.turn_id, card_id = excluded.card_id,
    round = excluded.round, iteration = excluded.iteration,
    parent_invocation_id = excluded.parent_invocation_id,
    consult_target = excluded.consult_target, input_tokens = excluded.input_tokens,
    output_tokens = excluded.output_tokens, cached_tokens = excluded.cached_tokens,
    started_at_utc_ms = excluded.started_at_utc_ms,
    first_output_at_utc_ms = excluded.first_output_at_utc_ms,
    finished_at_utc_ms = excluded.finished_at_utc_ms, agent_turns = excluded.agent_turns,
    tool_calls = excluded.tool_calls, valid_output = excluded.valid_output,
    limit_hit = excluded.limit_hit, source = excluded.source, folder_id = excluded.folder_id,
    trigger_id = excluded.trigger_id,
    asker_agent_id = COALESCE(excluded.asker_agent_id, usage_records.asker_agent_id),
    used_library_tool = MAX(usage_records.used_library_tool, excluded.used_library_tool),
    cost_usd = CASE WHEN usage_records.cost_source IS NULL THEN excluded.cost_usd
        ELSE usage_records.cost_usd END,
    price_date = CASE WHEN usage_records.cost_source IS NULL THEN excluded.price_date
        ELSE usage_records.price_date END,
    billing_class = CASE WHEN usage_records.cost_source IS NULL THEN excluded.billing_class
        ELSE usage_records.billing_class END,
    cost_partial = CASE WHEN usage_records.cost_source IS NULL THEN excluded.cost_partial
        ELSE usage_records.cost_partial END,
    cost_source = COALESCE(usage_records.cost_source, excluded.cost_source)";

/// Stores the usage record of a finished invocation. A later write of the same id (a retry, a
/// requeue) updates its counts and keeps the cost it was first given, so no catalog edit or
/// second pass reprices a past run. Its flow comes from its run, its round from its turn as
/// the session holds it now; it used a library tool when one of its sub-runs was a library
/// item.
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
    let model = Some(mask_secrets(&snapshot.model)).filter(|m| !m.is_empty());
    let cost = result.cost.as_ref();
    let round = ROUND_OF.replace("{s}", "?8").replace("{t}", "?9");
    let sql = format!(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id,
            harness_id, model, effort, flow_id, session_id, turn_id, card_id, round, iteration,
            parent_invocation_id, consult_target, input_tokens, output_tokens, cached_tokens,
            started_at_utc_ms, first_output_at_utc_ms, finished_at_utc_ms, agent_turns,
            tool_calls, valid_output, limit_hit, is_demo, source, cost_usd, cost_source,
            price_date, billing_class, cost_partial, used_library_tool, folder_id, trigger_id,
            asker_agent_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, (SELECT flow_id FROM runs WHERE id = ?2), ?8, ?9,
            ?10, {round}, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, 0,
            CASE WHEN EXISTS (SELECT 1 FROM trial_runs WHERE run_id = ?2) THEN 'trial'
                ELSE 'run' END, ?24, ?25, ?26, ?27, ?28,
            EXISTS (SELECT 1 FROM sub_runs WHERE invocation_id = ?1
                AND library_item_id IS NOT NULL), ?29,
            (SELECT json_extract(session_json, '$.trigger_attribution.trigger_id')
                FROM sessions WHERE id = ?8 AND json_valid(session_json)),
            (SELECT CASE WHEN to_node = ?3 THEN from_agent_id ELSE to_agent_id END
                FROM conversations WHERE id = ?30))
         {UPSERT_TAIL}"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(&plan.invocation_id)
        .bind(plan.run_id.as_str())
        .bind(plan.node_id.as_str())
        .bind(plan.agent_id.as_str())
        .bind(snapshot.provider.as_str())
        .bind(model.as_deref())
        .bind(
            snapshot
                .effort
                .as_ref()
                .map(flow_contracts::EffortId::as_str),
        )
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
        .bind(cost.and_then(|c| c.cost_usd))
        .bind(cost.and_then(|c| wire_word(&c.source)))
        .bind(cost.and_then(|c| c.price_date).map(|d| d.to_string()))
        .bind(cost.and_then(|c| wire_word(&c.billing_class)))
        .bind(i64::from(cost.is_some_and(|c| c.partial == Some(true))))
        .bind(card_worktree_folder(&plan.invocation.working_dir))
        // A consult's asker: the other end of its conversation (written before the consult
        // starts), whichever of the two opened it.
        .bind(
            consult_target
                .and(plan.parent_invocation_id.as_ref())
                .and(plan.conversation_id.as_deref()),
        )
        .execute(conn)
        .await?;
    Ok(())
}

/// The linked folder a card's run worked in, read from its worktree
/// (`.prometheon/worktrees/sessions/<session>/<folder_id>/<card>`); `None` for a run in the
/// project folder itself or a flow run's own worktree (Shared work).
fn card_worktree_folder(working_dir: &std::path::Path) -> Option<String> {
    let parts: Vec<&str> = (working_dir.components())
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str(),
            std::path::Component::Prefix(_)
            | std::path::Component::RootDir
            | std::path::Component::CurDir
            | std::path::Component::ParentDir => None,
        })
        .collect();
    (parts.windows(6)).rev().find_map(|w| match w {
        [".prometheon", "worktrees", "sessions", _, folder, _] => Some((*folder).to_owned()),
        _ => None,
    })
}

/// The snake-case word a unit enum variant is on the wire and in the store.
fn wire_word<T: serde::Serialize>(value: &T) -> Option<String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => Some(word),
        Ok(_) | Err(_) => None,
    }
}

/// Stores the usage record of a custom program's test run (FTR-USAGE: test runs spend real
/// tokens), in the transaction of its invocation row. A count the program did not report is
/// NULL.
pub(crate) async fn insert_trial_record(
    conn: &mut SqliteConnection,
    inv: &InvocationRecord,
    kpis_json: &str,
) -> Result<(), sqlx::Error> {
    let reported = inv.reported_tokens.unwrap_or_default();
    sqlx::query(
        "INSERT OR REPLACE INTO usage_records (invocation_id, run_id, node_id, agent_id, flow_id,
            iteration, input_tokens, output_tokens, started_at_utc_ms, finished_at_utc_ms,
            custom_kpis_json, is_demo, source)
         VALUES (?1, ?2, ?3, ?4, (SELECT flow_id FROM runs WHERE id = ?2), ?5, ?6, ?7, ?8, ?9,
            ?10, ?11, 'trial')",
    )
    .bind(&inv.id)
    .bind(inv.run_id.as_str())
    .bind(inv.node_id.as_str())
    .bind(inv.agent_id.as_str())
    .bind(i64::from(inv.iteration))
    .bind(reported.input_tokens.map(int))
    .bind(reported.output_tokens.map(int))
    .bind(inv.started_at_utc_ms)
    .bind(inv.started_at_utc_ms.saturating_add(int(inv.duration_ms)))
    .bind(kpis_json)
    .bind(i64::from(inv.is_demo))
    .execute(conn)
    .await?;
    Ok(())
}

/// Fills the usage records once from the invocations a store held before it had them (step
/// 56). An old row's counts are reported only where it counted some: a row that counted none
/// keeps both NULL ("not reported"), never 0. An old cached count of 0 is how a row without one
/// read, so it is NULL too. A record already there is left as it is.
pub(crate) async fn backfill_from_invocations(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    let round = ROUND_OF
        .replace("{s}", "i.session_id")
        .replace("{t}", "i.turn_id");
    let snapshot = |path: &str| {
        format!(
            "CASE WHEN json_valid(i.agent_snapshot_json) THEN NULLIF(json_extract(i.agent_snapshot_json, '$.{path}'), '') END"
        )
    };
    let counted = "i.input_tokens + i.output_tokens > 0";
    let sql = format!(
        "INSERT OR IGNORE INTO usage_records (invocation_id, run_id, node_id, agent_id,
            harness_id, model, effort, flow_id, session_id, turn_id, card_id, round, iteration,
            parent_invocation_id, consult_target, input_tokens, output_tokens, cached_tokens,
            started_at_utc_ms, first_output_at_utc_ms, finished_at_utc_ms, valid_output,
            limit_hit, is_demo, custom_kpis_json, source)
         SELECT i.id, i.run_id, i.node_id, i.agent_id, {harness}, {model}, {effort},
            (SELECT r.flow_id FROM runs AS r WHERE r.id = i.run_id), i.session_id, i.turn_id,
            i.card_id, {round}, i.iteration, i.parent_invocation_id,
            CASE WHEN i.kind = 'consult' THEN i.node_id END,
            CASE WHEN {counted} THEN i.input_tokens END,
            CASE WHEN {counted} THEN i.output_tokens END,
            CASE WHEN {counted} THEN (SELECT NULLIF(SUM(u.cached_input_tokens), 0)
                FROM invocation_usage AS u WHERE u.invocation_id = i.id) END,
            i.started_at_utc_ms, i.first_output_at_utc_ms, i.started_at_utc_ms + i.duration_ms,
            CASE WHEN json_valid(i.output_validation_json)
                AND json_array_length(i.output_validation_json) > 0
                THEN json_extract(i.output_validation_json, '$[#-1].passed') END,
            COALESCE(i.error_class = 'rate_limit', 0), i.is_demo,
            COALESCE(i.custom_kpis_json, '[]'),
            CASE WHEN EXISTS (SELECT 1 FROM trial_runs AS tr WHERE tr.run_id = i.run_id)
                THEN 'trial' ELSE 'run' END
         FROM invocations AS i",
        harness = snapshot("provider"),
        model = snapshot("model"),
        effort = snapshot("effort"),
    );
    let done = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
    Ok(done.rows_affected())
}

/// The money columns of a group: billed and API-equivalent dollars and the runs with and
/// without a figure (also read by the consumption dashboard).
macro_rules! money_sums {
    () => {
        "COALESCE(SUM(CASE WHEN billing_class = 'billed' THEN cost_usd END), 0.0) AS billed_usd,
    COALESCE(SUM(CASE WHEN billing_class IN ('plan', 'unknown') THEN cost_usd END), 0.0)
        AS api_equivalent_usd,
    COALESCE(SUM((cost_usd IS NULL OR cost_partial = 1) AND billing_class IS NOT 'local'), 0)
        AS unpriced_runs,
    COALESCE(SUM(billing_class = 'billed' AND cost_usd IS NOT NULL AND cost_partial = 0), 0)
        AS billed_priced_runs,
    COALESCE(SUM(billing_class = 'billed' AND (cost_usd IS NULL OR cost_partial = 1)), 0)
        AS billed_unpriced_runs,
    COALESCE(SUM(billing_class IN ('plan', 'unknown') AND cost_usd IS NOT NULL
        AND cost_partial = 0), 0) AS plan_priced_runs,
    COALESCE(SUM((billing_class IS NULL OR billing_class IN ('plan', 'unknown'))
        AND (cost_usd IS NULL OR cost_partial = 1)), 0) AS plan_unpriced_runs"
    };
}
pub(crate) const MONEY_SUMS: &str = money_sums!();

/// The totals columns of a group.
const TOTALS: &str = concat!("COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, COALESCE(SUM(limit_hit), 0) AS limit_hits,
    ", money_sums!(), ",
    COALESCE(SUM(billing_class = 'unknown'), 0) AS unknown_billing,
    COALESCE(SUM(used_library_tool), 0) AS library_tool_runs, MAX(price_date) AS priced_as_of");

/// The same columns summed over group rows (the rest of the groups past a limit).
const TOTALS_OF_GROUPS: &str = "SUM(invocations) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens, SUM(input_not_reported) AS input_not_reported,
    SUM(output_not_reported) AS output_not_reported, SUM(cached_not_reported) AS cached_not_reported,
    SUM(duration_ms) AS duration_ms, SUM(tool_calls) AS tool_calls,
    SUM(checked_outputs) AS checked_outputs, SUM(valid_outputs) AS valid_outputs,
    SUM(limit_hits) AS limit_hits, SUM(billed_usd) AS billed_usd,
    SUM(api_equivalent_usd) AS api_equivalent_usd, SUM(unpriced_runs) AS unpriced_runs,
    SUM(billed_priced_runs) AS billed_priced_runs, SUM(billed_unpriced_runs) AS billed_unpriced_runs,
    SUM(plan_priced_runs) AS plan_priced_runs, SUM(plan_unpriced_runs) AS plan_unpriced_runs,
    SUM(unknown_billing) AS unknown_billing, SUM(library_tool_runs) AS library_tool_runs,
    MAX(priced_as_of) AS priced_as_of";

/// Which records a read counts (never demos): those of one session and/or one flow, started
/// in `[since, until)`. Only the filters that are set reach the SQL, so each read uses its index.
#[derive(Clone, Debug, Default)]
pub struct UsageFilter {
    pub session_id: Option<SessionId>,
    pub flow_id: Option<String>,
    pub since_utc_ms: Option<i64>,
    pub until_utc_ms: Option<i64>,
}

/// A value bound to a filter's SQL.
enum Arg<'a> {
    Text(&'a str),
    Int(i64),
}

impl UsageFilter {
    /// The `WHERE` text and its values, numbered from `?1`.
    fn sql(&self) -> (String, Vec<Arg<'_>>) {
        let set = [
            (
                "session_id =",
                self.session_id.as_ref().map(|s| Arg::Text(s.as_str())),
            ),
            ("flow_id =", self.flow_id.as_deref().map(Arg::Text)),
            ("started_at_utc_ms >=", self.since_utc_ms.map(Arg::Int)),
            ("started_at_utc_ms <", self.until_utc_ms.map(Arg::Int)),
        ];
        let mut parts = vec!["is_demo = 0".to_owned()];
        let mut args = Vec::new();
        for (cond, arg) in set {
            if let Some(arg) = arg {
                args.push(arg);
                parts.push(format!("{cond} ?{}", args.len()));
            }
        }
        (parts.join(" AND "), args)
    }
}

fn bind_all<'q>(
    mut query: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    args: Vec<Arg<'q>>,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    for arg in args {
        query = match arg {
            Arg::Text(text) => query.bind(text),
            Arg::Int(n) => query.bind(n),
        };
    }
    query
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

/// The money of a row with the [`MONEY_SUMS`] columns.
pub(crate) fn money_of(row: &SqliteRow) -> Result<MoneyBreakdown, sqlx::Error> {
    Ok(MoneyBreakdown {
        billed_usd: row.try_get::<Option<f64>, _>("billed_usd")?.unwrap_or(0.0),
        plan_api_equivalent_usd: (row.try_get::<Option<f64>, _>("api_equivalent_usd")?)
            .unwrap_or(0.0),
        unpriced_runs: count(row, "unpriced_runs")?,
        billed_priced_runs: count(row, "billed_priced_runs")?,
        billed_unpriced_runs: count(row, "billed_unpriced_runs")?,
        plan_priced_runs: count(row, "plan_priced_runs")?,
        plan_unpriced_runs: count(row, "plan_unpriced_runs")?,
    })
}

fn totals_of(row: &SqliteRow) -> Result<UsageTotals, sqlx::Error> {
    let duration: Option<i64> = row.try_get("duration_ms")?;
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
        duration_ms: u64::try_from(duration.unwrap_or(0)).unwrap_or(0),
        tool_calls: calls.map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        checked_outputs: count(row, "checked_outputs")?,
        valid_outputs: count(row, "valid_outputs")?,
        limit_hits: count(row, "limit_hits")?,
        money: money_of(row)?,
        unknown_billing: count(row, "unknown_billing")?,
        library_tool_runs: count(row, "library_tool_runs")?,
        priced_as_of: row.try_get("priced_as_of")?,
    })
}

/// The totals of the records `filter` matches.
pub async fn totals(pool: &SqlitePool, filter: &UsageFilter) -> Result<UsageTotals, sqlx::Error> {
    let (cond, args) = filter.sql();
    let sql = format!("SELECT NULL AS key, {TOTALS} FROM usage_records WHERE {cond}");
    let row = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql)), args)
        .fetch_one(pool)
        .await?;
    totals_of(&row)
}

/// The groups a read keeps, most tokens first, and the rest of them summed as one row.
#[derive(Clone, Debug, Default)]
pub struct Groups {
    pub kept: Vec<UsageTotals>,
    /// The groups past the limit, summed; `None` when none were left out.
    pub rest: Option<UsageTotals>,
}

/// The groups of the records `filter` matches, most tokens first: `limit` of them (all when
/// `None`), the rest summed as one row. `keyed` leaves out the records without a key.
pub async fn groups(
    pool: &SqlitePool,
    filter: &UsageFilter,
    group: UsageGroupBy,
    limit: Option<u32>,
    keyed: bool,
) -> Result<Groups, sqlx::Error> {
    let key = key_of(group);
    let (cond, args) = filter.sql();
    let keyed = if keyed {
        format!(" AND {key} IS NOT NULL")
    } else {
        String::new()
    };
    let limit = limit.map_or(i64::MAX, i64::from);
    let sql = format!(
        "WITH g AS (SELECT {key} AS key, {TOTALS} FROM usage_records WHERE {cond}{keyed}
                GROUP BY {key}),
            r AS (SELECT *, ROW_NUMBER() OVER (ORDER BY COALESCE(input_tokens, 0)
                + COALESCE(output_tokens, 0) DESC, key) AS rn FROM g)
         SELECT * FROM (SELECT key, invocations, input_tokens, output_tokens, cached_tokens,
                input_not_reported, output_not_reported, cached_not_reported, duration_ms,
                tool_calls, checked_outputs, valid_outputs, limit_hits, billed_usd,
                api_equivalent_usd, unpriced_runs, billed_priced_runs, billed_unpriced_runs,
                plan_priced_runs, plan_unpriced_runs, unknown_billing, library_tool_runs,
                priced_as_of, rn
                FROM r WHERE rn <= {limit}
            UNION ALL
            SELECT NULL AS key, {TOTALS_OF_GROUPS}, {rest} AS rn FROM r WHERE rn > {limit})
         ORDER BY rn",
        rest = i64::MAX,
    );
    let rows = bind_all(sqlx::query(sqlx::AssertSqlSafe(sql)), args)
        .fetch_all(pool)
        .await?;
    let mut out = Groups::default();
    for row in &rows {
        let rn: i64 = row.try_get("rn")?;
        let totals = totals_of(row)?;
        if rn == i64::MAX {
            out.rest = Some(totals).filter(|t| t.invocations > 0);
        } else {
            out.kept.push(totals);
        }
    }
    Ok(out)
}

/// The spans of time of the records a query groups by agent as `agent_id` and `spans`
/// (`start:end` pairs joined with commas): read as one text per agent, so many runs cost few
/// rows. A record that never finished counts no time.
pub(crate) const SPANS_BY_AGENT: &str = "agent_id, group_concat(started_at_utc_ms || ':'
    || COALESCE(finished_at_utc_ms, started_at_utc_ms)) AS spans";

/// The runs of rows read with [`SPANS_BY_AGENT`] (and an `inside` column where the query has
/// one: the runs of the sessions inside a session).
pub(crate) fn spans_of(rows: &[SqliteRow]) -> Result<Vec<RunSpan>, sqlx::Error> {
    let mut out = Vec::new();
    for row in rows {
        let agent = AgentId::new(row.try_get::<String, _>("agent_id")?);
        let inside = row.try_get::<i64, _>("inside").is_ok_and(|n| n != 0);
        let joined: Option<String> = row.try_get("spans")?;
        for pair in joined.unwrap_or_default().split(',') {
            let Some((start, end)) = pair.split_once(':') else {
                continue;
            };
            if let (Ok(start), Ok(end)) = (start.parse(), end.parse()) {
                out.push(RunSpan {
                    agent_id: agent.clone(),
                    start,
                    end: Some(end),
                    inside,
                    held_ms: 0,
                });
            }
        }
    }
    Ok(out)
}

/// The records of `session` and of the sessions inside it (`inside`) as spans of time, and
/// which of `running` already have a record: read in one transaction, so a run that ends
/// during the read is counted once, either by its record or as running.
pub(crate) async fn session_spans(
    pool: &SqlitePool,
    session: &SessionId,
    inside: &[SessionId],
    running: &[&str],
) -> Result<(Vec<RunSpan>, std::collections::HashSet<String>), sqlx::Error> {
    let marks = |from: usize, n: usize| {
        (from..from + n)
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let sql = format!(
        "SELECT {SPANS_BY_AGENT}, session_id <> ?1 AS inside FROM usage_records
         WHERE is_demo = 0 AND session_id IN (?1{}{})
         GROUP BY session_id <> ?1, agent_id",
        if inside.is_empty() { "" } else { ", " },
        marks(2, inside.len())
    );
    let mut tx = pool.begin().await?;
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(session.as_str());
    for id in inside {
        query = query.bind(id.as_str());
    }
    let spans = spans_of(&query.fetch_all(&mut *tx).await?)?;
    let mut recorded = std::collections::HashSet::new();
    if !running.is_empty() {
        let sql = format!(
            "SELECT invocation_id FROM usage_records WHERE invocation_id IN ({})",
            marks(1, running.len())
        );
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql));
        for id in running {
            query = query.bind(*id);
        }
        recorded.extend(query.fetch_all(&mut *tx).await?);
    }
    tx.commit().await?;
    Ok((spans, recorded))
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

/// A session's consult matrix: who asked whom, how often, with the consults' tokens. The asker
/// is on the consult's own record; one written before step 66 names it through the asker's
/// record, which exists once the asker has finished.
pub(crate) async fn consults(
    pool: &SqlitePool,
    session: &SessionId,
) -> Result<Vec<ConsultCell>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT COALESCE(c.asker_agent_id, asker.agent_id) AS asker_id, c.agent_id AS target,
            COUNT(*) AS n, SUM(c.input_tokens) AS input_tokens,
            SUM(c.output_tokens) AS output_tokens, SUM(c.cached_tokens) AS cached_tokens
         FROM usage_records AS c LEFT JOIN usage_records AS asker
            ON asker.invocation_id = c.parent_invocation_id
         WHERE c.is_demo = 0 AND c.session_id = ?1 AND c.consult_target IS NOT NULL
            AND COALESCE(c.asker_agent_id, asker.agent_id) IS NOT NULL
         GROUP BY asker_id, c.agent_id ORDER BY asker_id, c.agent_id",
    )
    .bind(session.0.as_str())
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ConsultCell {
                asker_agent_id: AgentId::new(row.try_get::<String, _>("asker_id")?),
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn a_card_worktree_names_its_folder_and_other_runs_are_shared_work() {
        let card = Path::new("/w/.prometheon/worktrees/sessions/ses_1/fld_app/crd_1");
        let run = Path::new("/w/.prometheon/worktrees/runs/run_1/node");
        let folder = Path::new("/w");
        assert_eq!(
            super::card_worktree_folder(card).as_deref(),
            Some("fld_app")
        );
        assert_eq!(
            (
                super::card_worktree_folder(run),
                super::card_worktree_folder(folder)
            ),
            (None, None)
        );
    }
}

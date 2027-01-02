//! The consumption dashboard's SQL over one workspace store (EPC-013 FTR-CONSUMPTION). Every
//! figure is summed on request from `usage_records` (finished, non-demo) and `usage_kept` (the
//! day totals of deleted sessions); nothing is summed ahead. The columns a query groups by
//! come from a fixed list, never from the request.

use flow_contracts::{DashboardCut, DashboardLevel, DashboardQueryParams, MoneyBreakdown};
use flow_engine::consumption::ROWS_SHOWN;
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};

use crate::usage_db::{MONEY_SUMS, SPANS_BY_AGENT, count, money_of, spans_of, tokens};

/// The key of the Shared work row (a session's runs in the project folder itself).
pub const SHARED_WORK: &str = "shared";
/// The key of the deleted sessions' kept totals.
pub const DELETED: &str = "deleted";
/// The key prefix of runs of no session at Project level, before their `source` (`run`: a flow
/// run from the canvas; `trial`: an agent's test run).
pub const SOURCE: &str = "source:";

/// Which records one store's query reads and how it groups them.
pub struct StoreQuery<'a> {
    pub params: &'a DashboardQueryParams,
    /// `[start, end)` in UTC ms, and the same days written `YYYY-MM-DD` for `usage_kept`.
    pub range_ms: (i64, i64),
    pub days: (String, String),
    /// Bars: the first day number, days per bar and the local offset in ms.
    pub bars: (i64, i64, i64),
}

/// One group of records: a row key (a folder scope, a cut value or the whole store), a session
/// and a bar. `kept`: a deleted session's kept day totals, never listed as a session's row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub key: String,
    pub kept: bool,
    pub session_id: Option<String>,
    pub bar: i64,
    pub runs: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub tokens_not_reported: u32,
    /// Runs whose CLI reported no cached count (those with no count at all included).
    pub cached_not_reported: u32,
    pub runs_checked: u32,
    pub runs_valid: u32,
    pub money: MoneyBreakdown,
    pub last_run_at_utc_ms: Option<i64>,
}

const fn cut_column(cut: DashboardCut) -> &'static str {
    match cut {
        DashboardCut::Agent => "agent_id",
        DashboardCut::Model => "model",
        DashboardCut::Cli => "harness_id",
        DashboardCut::Flow => "flow_id",
    }
}

/// The row key of a record: the cut's value, else the level's children.
fn key_expr(p: &DashboardQueryParams) -> String {
    match (p.cut, p.level) {
        (Some(cut), _) => format!("COALESCE(NULLIF({}, ''), '')", cut_column(cut)),
        // The folder, or where a run of no session started; which row it makes is
        // `consumption::attribute_run_scope`'s rule.
        (None, DashboardLevel::Project) => format!(
            "CASE WHEN session_id IS NULL THEN '{SOURCE}' || source ELSE COALESCE(folder_id, '') END"
        ),
        (None, DashboardLevel::All | DashboardLevel::Folder | DashboardLevel::Session) => {
            "''".to_owned()
        }
    }
}

/// The filters of `p` and the level's scope, as `AND ...` with their values in order.
fn filters(p: &DashboardQueryParams, kept: bool) -> (String, Vec<String>) {
    let mut sql = String::new();
    let mut binds = Vec::new();
    let eqs = [
        (
            "harness_id",
            p.harness_id.as_ref().map(flow_contracts::HarnessId::as_str),
        ),
        ("model", p.model.as_deref()),
        (
            "flow_id",
            p.flow_id.as_ref().map(flow_contracts::FlowId::as_str),
        ),
        (
            "agent_id",
            p.agent_id.as_ref().map(flow_contracts::AgentId::as_str),
        ),
        ("trigger_id", p.trigger_id.as_ref().map(|t| t.0.as_str())),
    ];
    let folder = p
        .folder_id
        .as_deref()
        .filter(|_| p.level == DashboardLevel::Folder);
    let session = (p.session_id.as_ref())
        .filter(|_| p.level == DashboardLevel::Session && !kept)
        .map(|s| s.0.as_str());
    let scoped = [
        ("folder_id", folder.filter(|f| *f != SHARED_WORK)),
        ("session_id", session),
    ];
    for (col, value) in eqs.into_iter().chain(scoped) {
        if let Some(v) = value {
            sql.push_str(" AND ");
            sql.push_str(col);
            sql.push_str(" = ?");
            binds.push(v.to_owned());
        }
    }
    match (folder, kept) {
        (Some(SHARED_WORK), true) => sql.push_str(" AND folder_id = ''"),
        (Some(SHARED_WORK), false) => {
            sql.push_str(" AND folder_id IS NULL AND session_id IS NOT NULL");
        }
        _ => {}
    }
    if kept && p.level == DashboardLevel::Session {
        sql.push_str(" AND 0");
    }
    (sql, binds)
}

async fn fetch(
    pool: &SqlitePool,
    sql: String,
    binds: &[String],
) -> Result<Vec<SqliteRow>, sqlx::Error> {
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
    for b in binds {
        query = query.bind(b.as_str());
    }
    query.fetch_all(pool).await
}

/// The finished, non-demo records of the period, grouped by row key, session and bar.
pub async fn record_groups(
    pool: &SqlitePool,
    q: &StoreQuery<'_>,
) -> Result<Vec<Group>, sqlx::Error> {
    let (from_day, step, offset_ms) = q.bars;
    let (where_more, binds) = filters(q.params, false);
    let sql = format!(
        "SELECT {key} AS k, session_id, ((started_at_utc_ms + {offset_ms}) / 86400000 - {from_day}) / {step} AS bar,
            COUNT(*) AS runs, SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
            SUM(cached_tokens) AS cached_tokens,
            SUM(input_tokens IS NULL AND output_tokens IS NULL AND cached_tokens IS NULL) AS not_reported,
            SUM(cached_tokens IS NULL) AS cached_not_reported,
            SUM(valid_output IS NOT NULL) AS checked, SUM(valid_output = 1) AS valid,
            MAX(started_at_utc_ms) AS last_at, {MONEY_SUMS}
         FROM usage_records
         WHERE is_demo = 0 AND started_at_utc_ms >= {start} AND started_at_utc_ms < {end}{where_more}
         GROUP BY k, session_id, bar",
        key = key_expr(q.params),
        start = q.range_ms.0,
        end = q.range_ms.1,
    );
    (fetch(pool, sql, &binds).await?.iter())
        .map(|row| {
            Ok(Group {
                key: row.try_get("k")?,
                session_id: row.try_get("session_id")?,
                bar: row.try_get("bar")?,
                runs: count(row, "runs")?,
                input_tokens: tokens(row, "input_tokens")?.unwrap_or(0),
                output_tokens: tokens(row, "output_tokens")?.unwrap_or(0),
                cached_tokens: tokens(row, "cached_tokens")?.unwrap_or(0),
                tokens_not_reported: count(row, "not_reported")?,
                cached_not_reported: count(row, "cached_not_reported")?,
                runs_checked: count(row, "checked")?,
                runs_valid: count(row, "valid")?,
                money: money_of(row)?,
                last_run_at_utc_ms: row.try_get("last_at")?,
                ..Group::default()
            })
        })
        .collect()
}

/// The kept day totals of deleted sessions in the period, grouped like the records (their
/// session is the deleted one, their bar from their local day). At Project level they are in
/// their folder's row ('' is Shared work), the same as one level down; below it, one row.
pub async fn kept_groups(pool: &SqlitePool, q: &StoreQuery<'_>) -> Result<Vec<Group>, sqlx::Error> {
    let (where_more, mut binds) = filters(q.params, true);
    let key = match (q.params.cut, q.params.level) {
        (Some(cut), _) => cut_column(cut).to_owned(),
        (None, DashboardLevel::Project) => "folder_id".to_owned(),
        (None, DashboardLevel::All | DashboardLevel::Folder | DashboardLevel::Session) => {
            format!("'{DELETED}'")
        }
    };
    let sql = format!(
        "SELECT {key} AS k, entity_id, local_day, SUM(runs) AS runs, SUM(input_tokens) AS input_tokens,
            SUM(output_tokens) AS output_tokens, SUM(cached_tokens) AS cached_tokens,
            SUM(tokens_not_reported_runs) AS not_reported,
            SUM(cached_not_reported_runs) AS cached_not_reported, SUM(billed_usd) AS billed_usd,
            SUM(plan_api_equivalent_usd) AS api_equivalent_usd,
            SUM(billed_unpriced_runs + plan_unpriced_runs) AS unpriced_runs,
            SUM(billed_priced_runs) AS billed_priced_runs,
            SUM(billed_unpriced_runs) AS billed_unpriced_runs,
            SUM(plan_priced_runs) AS plan_priced_runs, SUM(plan_unpriced_runs) AS plan_unpriced_runs
         FROM usage_kept WHERE local_day >= ? AND local_day <= ?{where_more}
         GROUP BY k, entity_id, local_day"
    );
    binds.splice(0..0, [q.days.0.clone(), q.days.1.clone()]);
    let (from_day, step, _) = q.bars;
    (fetch(pool, sql, &binds).await?.iter())
        .map(|row| {
            let day: String = row.try_get("local_day")?;
            let day = flow_engine::activity_calendar::parse_day_iso(&day).unwrap_or(from_day);
            Ok(Group {
                key: row.try_get("k")?,
                kept: true,
                session_id: row.try_get("entity_id")?,
                bar: (day - from_day) / step,
                runs: count(row, "runs")?,
                input_tokens: tokens(row, "input_tokens")?.unwrap_or(0),
                output_tokens: tokens(row, "output_tokens")?.unwrap_or(0),
                cached_tokens: tokens(row, "cached_tokens")?.unwrap_or(0),
                tokens_not_reported: count(row, "not_reported")?,
                cached_not_reported: count(row, "cached_not_reported")?,
                money: money_of(row)?,
                ..Group::default()
            })
        })
        .collect()
}

/// Milliseconds from start to first output of the period's records, for the median: read as
/// one text (SQLite joins them), so a long period costs one row, not one per run.
pub async fn first_output_waits(
    pool: &SqlitePool,
    q: &StoreQuery<'_>,
) -> Result<Vec<i64>, sqlx::Error> {
    let (where_more, binds) = filters(q.params, false);
    let sql = format!(
        "SELECT group_concat(first_output_at_utc_ms - started_at_utc_ms) AS waits FROM usage_records
         WHERE is_demo = 0 AND first_output_at_utc_ms IS NOT NULL
            AND started_at_utc_ms >= {} AND started_at_utc_ms < {}{where_more}",
        q.range_ms.0, q.range_ms.1
    );
    let joined: Option<String> = match fetch(pool, sql, &binds).await?.first() {
        Some(row) => row.try_get("waits")?,
        None => None,
    };
    Ok((joined.unwrap_or_default().split(','))
        .filter_map(|w| w.parse().ok())
        .collect())
}

/// The period's finished records as spans of time, for the time figures.
pub async fn run_spans(
    pool: &SqlitePool,
    q: &StoreQuery<'_>,
) -> Result<Vec<flow_engine::time_figures::RunSpan>, sqlx::Error> {
    let (where_more, binds) = filters(q.params, false);
    let sql = format!(
        "SELECT {SPANS_BY_AGENT} FROM usage_records
         WHERE is_demo = 0 AND started_at_utc_ms >= {} AND started_at_utc_ms < {}{where_more}
         GROUP BY agent_id",
        q.range_ms.0, q.range_ms.1
    );
    spans_of(&fetch(pool, sql, &binds).await?)
}

/// One number averaged over the records (or sessions) that reported it: `(label, mean, unit, n)`.
pub type Averaged = (String, f64, Option<String>, u32);

fn averaged(rows: &[SqliteRow]) -> Result<Vec<Averaged>, sqlx::Error> {
    rows.iter()
        .map(|r| {
            Ok((
                r.try_get("label")?,
                r.try_get("mean")?,
                r.try_get("unit")?,
                count(r, "n")?,
            ))
        })
        .collect()
}

/// The numbers custom agents reported on the period's records, by label.
pub async fn custom_agent_kpis(
    pool: &SqlitePool,
    q: &StoreQuery<'_>,
) -> Result<Vec<Averaged>, sqlx::Error> {
    let (where_more, binds) = filters(q.params, false);
    let sql = format!(
        "SELECT json_extract(k.value, '$.label') AS label, AVG(json_extract(k.value, '$.value')) AS mean,
            MAX(json_extract(k.value, '$.unit')) AS unit, COUNT(*) AS n
         FROM usage_records, json_each(usage_records.custom_kpis_json) AS k
         WHERE is_demo = 0 AND custom_kpis_json != '[]' AND json_valid(custom_kpis_json)
            AND started_at_utc_ms >= {} AND started_at_utc_ms < {}{where_more}
         GROUP BY label HAVING label IS NOT NULL ORDER BY label",
        q.range_ms.0, q.range_ms.1
    );
    averaged(&fetch(pool, sql, &binds).await?)
}

/// The project's pinned session numbers of sessions that ended in the period, by name; only the
/// sessions of the level (a folder's, or one) when it has them.
pub async fn pinned_measures(
    pool: &SqlitePool,
    range_ms: (i64, i64),
    sessions: Option<&[String]>,
) -> Result<Vec<Averaged>, sqlx::Error> {
    let only = sessions.map_or(String::new(), |ids| {
        format!(
            " AND session_id IN ({})",
            vec!["?"; ids.len().max(1)].join(", ")
        )
    });
    let sql = format!(
        "SELECT name AS label, AVG(value) AS mean, MAX(unit) AS unit, COUNT(*) AS n FROM session_measures
         WHERE from_pin = 1 AND ended_at_utc_ms >= {} AND ended_at_utc_ms < {}{only}
         GROUP BY name ORDER BY name",
        range_ms.0, range_ms.1
    );
    let binds: Vec<String> = sessions.map_or_else(Vec::new, |ids| {
        if ids.is_empty() {
            vec![String::new()]
        } else {
            ids.to_vec()
        }
    });
    averaged(&fetch(pool, sql, &binds).await?)
}

/// The store's runs going now (queued or running), left out of every figure until they finish,
/// as far as the runs table can scope them: a session's runs are those of its invocations or
/// run events, a flow filter is the run's flow. At Folder level, or with a filter the runs cannot
/// answer (CLI, model, agent, trigger), none are counted.
pub async fn active_runs(
    pool: &SqlitePool,
    p: &DashboardQueryParams,
) -> Result<Vec<String>, sqlx::Error> {
    let unanswerable = p.level == DashboardLevel::Folder
        || p.harness_id.is_some()
        || p.model.is_some()
        || p.agent_id.is_some()
        || p.trigger_id.is_some();
    if unanswerable {
        return Ok(Vec::new());
    }
    let mut sql = "SELECT id FROM runs WHERE status IN ('Queued', 'Running')".to_owned();
    let mut binds = Vec::new();
    // A run's session as `find_session_for_run` reads it: an ended invocation's, else its run
    // events' (they carry it from the first one, while the first agent still runs).
    if let (DashboardLevel::Session, Some(session)) = (p.level, &p.session_id) {
        sql.push_str(
            " AND COALESCE(
                (SELECT session_id FROM invocations WHERE run_id = runs.id AND session_id IS NOT NULL LIMIT 1),
                (SELECT session_id FROM events WHERE run_id = runs.id AND session_id IS NOT NULL LIMIT 1)
            ) = ?",
        );
        binds.push(session.0.clone());
    }
    if let Some(flow) = &p.flow_id {
        sql.push_str(" AND flow_id = ?");
        binds.push(flow.as_str().to_owned());
    }
    sql.push_str(" ORDER BY started_at_ms");
    (fetch(pool, sql, &binds).await?.iter())
        .map(|r| r.try_get("id"))
        .collect()
}

/// The distinct runs of the period left out of the dollars (no price) and of the tokens (none
/// reported): how many, and up to `limit` of them, for the disclosures.
#[derive(Debug, Default)]
pub struct LeftOutRuns {
    pub unpriced: (u32, Vec<String>),
    pub unreported: (u32, Vec<String>),
}

pub async fn unpriced_and_unreported_runs(
    pool: &SqlitePool,
    q: &StoreQuery<'_>,
    limit: usize,
) -> Result<LeftOutRuns, sqlx::Error> {
    let (where_more, binds) = filters(q.params, false);
    let (start, end) = q.range_ms;
    let pick = async |cond: &str| -> Result<(u32, Vec<String>), sqlx::Error> {
        let from = format!(
            "FROM usage_records WHERE is_demo = 0 AND {cond}
                AND started_at_utc_ms >= {start} AND started_at_utc_ms < {end}{where_more}"
        );
        let n = match fetch(
            pool,
            format!("SELECT COUNT(DISTINCT run_id) AS n {from}"),
            &binds,
        )
        .await?
        .first()
        {
            Some(row) => count(row, "n")?,
            None => 0,
        };
        let ids = fetch(
            pool,
            format!("SELECT DISTINCT run_id {from} LIMIT {limit}"),
            &binds,
        )
        .await?
        .iter()
        .map(|r| r.try_get("run_id"))
        .collect::<Result<_, _>>()?;
        Ok((n, ids))
    };
    Ok(LeftOutRuns {
        unpriced: pick("(cost_usd IS NULL OR cost_partial = 1) AND billing_class IS NOT 'local'")
            .await?,
        unreported: pick(
            "input_tokens IS NULL AND output_tokens IS NULL AND cached_tokens IS NULL",
        )
        .await?,
    })
}

/// The store's first record (UTC ms) and its first kept day (`YYYY-MM-DD`, of a deleted
/// session), for "all time".
pub async fn first_record_at(
    pool: &SqlitePool,
) -> Result<(Option<i64>, Option<String>), sqlx::Error> {
    sqlx::query_as(
        "SELECT (SELECT MIN(started_at_utc_ms) FROM usage_records WHERE is_demo = 0),
                (SELECT MIN(local_day) FROM usage_kept)",
    )
    .fetch_one(pool)
    .await
}

/// The Session level's runs (at most [`ROWS_SHOWN`], newest first) and whether more exist.
pub async fn session_runs(
    pool: &SqlitePool,
    q: &StoreQuery<'_>,
) -> Result<(Vec<Group>, Vec<String>, bool), sqlx::Error> {
    let (where_more, binds) = filters(q.params, false);
    let sql = format!(
        "SELECT invocation_id AS k, node_id || ' · ' || COALESCE(model, harness_id, 'CLI not reported') AS label,
            session_id, 0 AS bar, 1 AS runs, input_tokens, output_tokens, cached_tokens,
            (input_tokens IS NULL AND output_tokens IS NULL AND cached_tokens IS NULL) AS not_reported,
            (cached_tokens IS NULL) AS cached_not_reported, started_at_utc_ms AS last_at, {MONEY_SUMS}
         FROM usage_records
         WHERE is_demo = 0 AND started_at_utc_ms >= {} AND started_at_utc_ms < {}{where_more}
         GROUP BY invocation_id ORDER BY started_at_utc_ms DESC LIMIT {}",
        q.range_ms.0,
        q.range_ms.1,
        ROWS_SHOWN + 1
    );
    let rows = fetch(pool, sql, &binds).await?;
    let more = rows.len() > ROWS_SHOWN;
    let mut groups = Vec::new();
    let mut labels = Vec::new();
    for row in rows.iter().take(ROWS_SHOWN) {
        labels.push(row.try_get("label")?);
        groups.push(Group {
            key: row.try_get("k")?,
            session_id: row.try_get("session_id")?,
            runs: 1,
            input_tokens: tokens(row, "input_tokens")?.unwrap_or(0),
            output_tokens: tokens(row, "output_tokens")?.unwrap_or(0),
            cached_tokens: tokens(row, "cached_tokens")?.unwrap_or(0),
            tokens_not_reported: count(row, "not_reported")?,
            cached_not_reported: count(row, "cached_not_reported")?,
            money: money_of(row)?,
            last_run_at_utc_ms: row.try_get("last_at")?,
            ..Group::default()
        });
    }
    Ok((groups, labels, more))
}

/// Labels of the store's folders and sessions.
pub async fn labels(
    pool: &SqlitePool,
) -> Result<(Vec<(String, String)>, Vec<(String, String)>), sqlx::Error> {
    let folders = sqlx::query_as("SELECT id, label FROM project_linked_folders")
        .fetch_all(pool)
        .await?;
    let sessions = sqlx::query_as(
        "SELECT id, COALESCE(CASE WHEN json_valid(session_json) THEN json_extract(session_json, '$.title') END, id)
         FROM sessions",
    )
    .fetch_all(pool)
    .await?;
    Ok((folders, sessions))
}

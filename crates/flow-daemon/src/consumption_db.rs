//! The consumption dashboard's SQL over one workspace store (EPC-013 FTR-CONSUMPTION). Every
//! figure is summed on request from `usage_records` (finished, non-demo) and `usage_kept` (the
//! day totals of deleted sessions); nothing is summed ahead. The columns a query groups by
//! come from a fixed list, never from the request.

use flow_contracts::{DashboardCut, DashboardLevel, DashboardQueryParams, MoneyBreakdown};
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};

/// The key of the Shared work row (a session's runs in the project folder itself).
pub const SHARED_WORK: &str = "shared";
/// The key of the deleted sessions' kept totals.
pub const DELETED: &str = "deleted";
/// The Session level lists at most this many runs.
pub const SESSION_RUNS_SHOWN: usize = 500;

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
/// and a bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub key: String,
    pub session_id: Option<String>,
    pub bar: i64,
    pub runs: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub tokens_not_reported: u32,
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
        (None, DashboardLevel::Project) => format!(
            "CASE WHEN folder_id IS NOT NULL AND folder_id != '' THEN folder_id \
             WHEN session_id IS NOT NULL THEN '{SHARED_WORK}' ELSE '' END"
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
        ("harness_id", p.harness_id.as_ref().map(|h| h.as_str())),
        ("model", p.model.as_deref()),
        ("flow_id", p.flow_id.as_ref().map(|f| f.as_str())),
        ("agent_id", p.agent_id.as_ref().map(|a| a.as_str())),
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

const MONEY: &str = "COALESCE(SUM(CASE WHEN billing_class = 'billed' THEN cost_usd END), 0.0) AS billed_usd,
    COALESCE(SUM(CASE WHEN billing_class IN ('plan', 'unknown') THEN cost_usd END), 0.0) AS api_usd,
    COALESCE(SUM((cost_usd IS NULL OR cost_partial = 1) AND billing_class IS NOT 'local'), 0) AS unpriced,
    COALESCE(SUM(billing_class = 'billed' AND cost_usd IS NOT NULL AND cost_partial = 0), 0) AS billed_priced,
    COALESCE(SUM(billing_class = 'billed' AND (cost_usd IS NULL OR cost_partial = 1)), 0) AS billed_unpriced,
    COALESCE(SUM(billing_class IN ('plan', 'unknown') AND cost_usd IS NOT NULL AND cost_partial = 0), 0)
        AS plan_priced,
    COALESCE(SUM((billing_class IS NULL OR billing_class IN ('plan', 'unknown'))
        AND (cost_usd IS NULL OR cost_partial = 1)), 0) AS plan_unpriced";

fn count(row: &SqliteRow, col: &str) -> Result<u32, sqlx::Error> {
    let n: Option<i64> = row.try_get(col)?;
    Ok(u32::try_from(n.unwrap_or(0)).unwrap_or(u32::MAX))
}

fn tokens(row: &SqliteRow, col: &str) -> Result<u64, sqlx::Error> {
    let n: Option<i64> = row.try_get(col)?;
    Ok(u64::try_from(n.unwrap_or(0)).unwrap_or(0))
}

fn money(row: &SqliteRow) -> Result<MoneyBreakdown, sqlx::Error> {
    Ok(MoneyBreakdown {
        billed_usd: row.try_get("billed_usd")?,
        plan_api_equivalent_usd: row.try_get("api_usd")?,
        unpriced_runs: count(row, "unpriced")?,
        billed_priced_runs: count(row, "billed_priced")?,
        billed_unpriced_runs: count(row, "billed_unpriced")?,
        plan_priced_runs: count(row, "plan_priced")?,
        plan_unpriced_runs: count(row, "plan_unpriced")?,
    })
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
            SUM(valid_output IS NOT NULL) AS checked, SUM(valid_output = 1) AS valid,
            MAX(started_at_utc_ms) AS last_at, {MONEY}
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
                input_tokens: tokens(row, "input_tokens")?,
                output_tokens: tokens(row, "output_tokens")?,
                cached_tokens: tokens(row, "cached_tokens")?,
                tokens_not_reported: count(row, "not_reported")?,
                runs_checked: count(row, "checked")?,
                runs_valid: count(row, "valid")?,
                money: money(row)?,
                last_run_at_utc_ms: row.try_get("last_at")?,
            })
        })
        .collect()
}

/// The kept day totals of deleted sessions in the period, grouped like the records (their
/// session is the deleted one, their bar from their local day).
pub async fn kept_groups(pool: &SqlitePool, q: &StoreQuery<'_>) -> Result<Vec<Group>, sqlx::Error> {
    let (where_more, mut binds) = filters(q.params, true);
    let key = match q.params.cut {
        Some(cut) => cut_column(cut).to_owned(),
        None => format!("'{DELETED}'"),
    };
    let sql = format!(
        "SELECT {key} AS k, entity_id, local_day, SUM(runs) AS runs, SUM(input_tokens) AS input_tokens,
            SUM(output_tokens) AS output_tokens, SUM(cached_tokens) AS cached_tokens,
            SUM(tokens_not_reported_runs) AS not_reported, SUM(billed_usd) AS billed_usd,
            SUM(plan_api_equivalent_usd) AS api_usd,
            SUM(billed_unpriced_runs + plan_unpriced_runs) AS unpriced,
            SUM(billed_priced_runs) AS billed_priced, SUM(billed_unpriced_runs) AS billed_unpriced,
            SUM(plan_priced_runs) AS plan_priced, SUM(plan_unpriced_runs) AS plan_unpriced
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
                session_id: row.try_get("entity_id")?,
                bar: (day - from_day) / step,
                runs: count(row, "runs")?,
                input_tokens: tokens(row, "input_tokens")?,
                output_tokens: tokens(row, "output_tokens")?,
                cached_tokens: tokens(row, "cached_tokens")?,
                tokens_not_reported: count(row, "not_reported")?,
                money: money(row)?,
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

/// The store's runs going now (queued or running): left out of every figure until they finish.
pub async fn active_runs(pool: &SqlitePool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM runs WHERE status IN ('Queued', 'Running') ORDER BY started_at_ms",
    )
    .fetch_all(pool)
    .await
}

/// Up to `limit` runs of the period left out of the dollars (no price) or of the tokens (none
/// reported), for the disclosures.
pub async fn unpriced_and_unreported_runs(
    pool: &SqlitePool,
    q: &StoreQuery<'_>,
    limit: usize,
) -> Result<(Vec<String>, Vec<String>), sqlx::Error> {
    let (where_more, binds) = filters(q.params, false);
    let pick = |cond: &str| {
        format!(
            "SELECT DISTINCT run_id FROM usage_records WHERE is_demo = 0 AND {cond}
                AND started_at_utc_ms >= {} AND started_at_utc_ms < {}{where_more} LIMIT {limit}",
            q.range_ms.0, q.range_ms.1
        )
    };
    let ids = |rows: Vec<SqliteRow>| -> Result<Vec<String>, sqlx::Error> {
        rows.iter().map(|r| r.try_get("run_id")).collect()
    };
    let unpriced = pick("(cost_usd IS NULL OR cost_partial = 1) AND billing_class IS NOT 'local'");
    let unreported =
        pick("input_tokens IS NULL AND output_tokens IS NULL AND cached_tokens IS NULL");
    Ok((
        ids(fetch(pool, unpriced, &binds).await?)?,
        ids(fetch(pool, unreported, &binds).await?)?,
    ))
}

/// The day of the store's first record, for "all time".
pub async fn first_record_at(pool: &SqlitePool) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT MIN(started_at_utc_ms) FROM usage_records WHERE is_demo = 0")
        .fetch_one(pool)
        .await
}

/// The Session level's runs (at most [`SESSION_RUNS_SHOWN`], newest first) and whether more exist.
pub async fn session_runs(
    pool: &SqlitePool,
    q: &StoreQuery<'_>,
) -> Result<(Vec<Group>, Vec<String>, bool), sqlx::Error> {
    let (where_more, binds) = filters(q.params, false);
    let sql = format!(
        "SELECT invocation_id AS k, node_id || ' · ' || COALESCE(model, harness_id, 'CLI not reported') AS label,
            session_id, 0 AS bar, 1 AS runs, input_tokens, output_tokens, cached_tokens,
            (input_tokens IS NULL AND output_tokens IS NULL AND cached_tokens IS NULL) AS not_reported,
            started_at_utc_ms AS last_at, {MONEY}
         FROM usage_records
         WHERE is_demo = 0 AND started_at_utc_ms >= {} AND started_at_utc_ms < {}{where_more}
         GROUP BY invocation_id ORDER BY started_at_utc_ms DESC LIMIT {}",
        q.range_ms.0,
        q.range_ms.1,
        SESSION_RUNS_SHOWN + 1
    );
    let rows = fetch(pool, sql, &binds).await?;
    let more = rows.len() > SESSION_RUNS_SHOWN;
    let mut groups = Vec::new();
    let mut labels = Vec::new();
    for row in rows.iter().take(SESSION_RUNS_SHOWN) {
        labels.push(row.try_get("label")?);
        groups.push(Group {
            key: row.try_get("k")?,
            session_id: row.try_get("session_id")?,
            runs: 1,
            input_tokens: tokens(row, "input_tokens")?,
            output_tokens: tokens(row, "output_tokens")?,
            cached_tokens: tokens(row, "cached_tokens")?,
            tokens_not_reported: count(row, "not_reported")?,
            money: money(row)?,
            last_run_at_utc_ms: row.try_get("last_at")?,
            ..Group::default()
        });
    }
    Ok((groups, labels, more))
}

/// Labels of the store's folders and sessions among `keys`.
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

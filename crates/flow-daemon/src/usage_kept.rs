//! What a deleted session leaves behind (EPC-013 FTR-CONSUMPTION): its tree's finished runs
//! summed into `usage_kept` by the daemon's local day, CLI, model, agent, flow, folder and
//! trigger, in the transaction that deletes it, and its run rows removed, so the consumption
//! dashboard counts it once, as the workspace's "Deleted sessions". Demo records are removed
//! and never kept.

use flow_contracts::SessionId;
use sqlx::SqliteConnection;

use crate::usage_db::MONEY_SUMS;

/// Keeps the day totals of the tree under `top` and removes its usage records. `top` names the
/// kept rows; its title is their label.
pub(crate) async fn keep_tree_usage(
    conn: &mut SqliteConnection,
    top: &SessionId,
    offset_minutes: i32,
    deleted_at_utc_ms: i64,
) -> Result<(), sqlx::Error> {
    const TREE: &str =
        "session_id IN (SELECT id FROM sessions WHERE id = ?1 OR top_session_id = ?1)";
    let sql = format!(
        "INSERT INTO usage_kept (local_day, entity_kind, entity_id, entity_label, deleted_at_utc_ms,
            folder_id, trigger_id, harness_id, model, agent_id, flow_id, runs, input_tokens,
            output_tokens, cached_tokens, tokens_not_reported_runs, billed_usd,
            plan_api_equivalent_usd, billed_priced_runs, billed_unpriced_runs, plan_priced_runs,
            plan_unpriced_runs)
         SELECT day, 'session', ?1,
            COALESCE((SELECT json_extract(session_json, '$.title') FROM sessions
                WHERE id = ?1 AND json_valid(session_json)), ?1),
            ?2, folder, trig, cli, model, agent, flow, runs, input, output, cached, not_reported,
            billed_usd, api_equivalent_usd, billed_priced_runs, billed_unpriced_runs,
            plan_priced_runs, plan_unpriced_runs
         FROM (SELECT date((started_at_utc_ms + ?3) / 1000, 'unixepoch') AS day,
                COALESCE(folder_id, '') AS folder, COALESCE(trigger_id, '') AS trig,
                COALESCE(harness_id, '') AS cli, COALESCE(model, '') AS model, agent_id AS agent,
                COALESCE(flow_id, '') AS flow, COUNT(*) AS runs,
                COALESCE(SUM(input_tokens), 0) AS input, COALESCE(SUM(output_tokens), 0) AS output,
                COALESCE(SUM(cached_tokens), 0) AS cached,
                SUM(input_tokens IS NULL AND output_tokens IS NULL AND cached_tokens IS NULL)
                    AS not_reported, {MONEY_SUMS}
            FROM usage_records WHERE is_demo = 0 AND {TREE}
            GROUP BY day, folder, trig, cli, model, agent, flow)"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(top.as_str())
        .bind(deleted_at_utc_ms)
        .bind(i64::from(offset_minutes) * 60_000)
        .execute(&mut *conn)
        .await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM usage_records WHERE {TREE}"
    )))
    .bind(top.as_str())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

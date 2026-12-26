#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The plan windows a workspace's runs read (FTR-METER), in its store: the latest reading of
//! each window, every change for 60 days, and the limits its CLIs reported hitting. Only what a
//! CLI printed is kept: nothing here starts a process or asks a CLI anything.

use flow_contracts::{
    HarnessId, PlanReadingSource, PlanWindowReading, PlanWindowSample, ProviderLimitEvent,
    SessionId,
};
use flow_engine::plan_meter::is_change;
use sqlx::{Row, SqlitePool};

/// How long history and limit hits are kept.
pub const KEEP_MS: i64 = 60 * 24 * 60 * 60_000;

const fn source_word(source: PlanReadingSource) -> &'static str {
    match source {
        PlanReadingSource::Stream => "stream",
        PlanReadingSource::PostRun => "post_run",
        PlanReadingSource::LimitHit => "limit_hit",
    }
}

/// Keeps `readings`: each window's latest always, a history row only when it says something
/// the latest did not, and nothing older than 60 days before `now_utc_ms`.
pub async fn save_readings(
    pool: &SqlitePool,
    readings: &[PlanWindowReading],
    now_utc_ms: i64,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for r in readings {
        let s = &r.sample;
        let latest = sqlx::query(
            "SELECT label, used_percent, resets_at_utc_ms FROM plan_windows
             WHERE harness_id = ? AND window_key = ?",
        )
        .bind(r.harness_id.as_str())
        .bind(&s.window_key)
        .fetch_optional(&mut *tx)
        .await?;
        let latest = latest.map(|row| PlanWindowSample {
            window_key: s.window_key.clone(),
            label: row.get("label"),
            used_percent: row.get("used_percent"),
            resets_at_utc_ms: row.get("resets_at_utc_ms"),
        });
        if is_change(latest.as_ref(), s) {
            sqlx::query(
                "INSERT INTO plan_readings (harness_id, window_key, label, used_percent,
                 resets_at_utc_ms, read_at_utc_ms, source, invocation_id)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(r.harness_id.as_str())
            .bind(&s.window_key)
            .bind(&s.label)
            .bind(s.used_percent)
            .bind(s.resets_at_utc_ms)
            .bind(r.read_at_utc_ms)
            .bind(source_word(r.source))
            .bind(r.invocation_id.as_deref())
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "INSERT INTO plan_windows (harness_id, window_key, label, used_percent,
             resets_at_utc_ms, read_at_utc_ms) VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (harness_id, window_key) DO UPDATE SET label = excluded.label,
             used_percent = excluded.used_percent, resets_at_utc_ms = excluded.resets_at_utc_ms,
             read_at_utc_ms = excluded.read_at_utc_ms
             WHERE excluded.read_at_utc_ms >= plan_windows.read_at_utc_ms",
        )
        .bind(r.harness_id.as_str())
        .bind(&s.window_key)
        .bind(&s.label)
        .bind(s.used_percent)
        .bind(s.resets_at_utc_ms)
        .bind(r.read_at_utc_ms)
        .execute(&mut *tx)
        .await?;
    }
    prune(&mut tx, now_utc_ms).await?;
    tx.commit().await
}

async fn prune(tx: &mut sqlx::SqliteConnection, now_utc_ms: i64) -> Result<(), sqlx::Error> {
    let cut = now_utc_ms.saturating_sub(KEEP_MS);
    sqlx::query("DELETE FROM plan_readings WHERE read_at_utc_ms < ?")
        .bind(cut)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM provider_limit_events WHERE hit_at_utc_ms < ?")
        .bind(cut)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Keeps a limit hit a CLI reported.
pub async fn record_limit(pool: &SqlitePool, hit: &ProviderLimitEvent) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO provider_limit_events (harness_id, window_key, message, resets_at_utc_ms,
         hit_at_utc_ms, invocation_id, session_id) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(hit.harness_id.as_str())
    .bind(hit.window_key.as_deref())
    .bind(hit.message.as_deref())
    .bind(hit.resets_at_utc_ms)
    .bind(hit.hit_at_utc_ms)
    .bind(hit.invocation_id.as_deref())
    .bind(hit.session_id.as_ref().map(SessionId::as_str))
    .execute(&mut *tx)
    .await?;
    prune(&mut tx, hit.hit_at_utc_ms).await?;
    tx.commit().await
}

/// The latest windows of a workspace: CLI, reading, read time.
pub type LatestWindows = Vec<(HarnessId, PlanWindowSample, i64)>;

/// One workspace's latest windows and its limit hits of the 60 days before `now_utc_ms`, oldest
/// first (a read never prunes, so older ones are left out here). Reads only.
pub async fn read_plans(
    pool: &SqlitePool,
    now_utc_ms: i64,
) -> Result<(LatestWindows, Vec<ProviderLimitEvent>), sqlx::Error> {
    let rows = sqlx::query(
        "SELECT harness_id, window_key, label, used_percent, resets_at_utc_ms, read_at_utc_ms
         FROM plan_windows",
    )
    .fetch_all(pool)
    .await?;
    let windows = (rows.iter())
        .map(|row| {
            let sample = PlanWindowSample {
                window_key: row.get("window_key"),
                label: row.get("label"),
                used_percent: row.get("used_percent"),
                resets_at_utc_ms: row.get("resets_at_utc_ms"),
            };
            let harness = HarnessId::new(row.get::<String, _>("harness_id"));
            (harness, sample, row.get("read_at_utc_ms"))
        })
        .collect();
    let rows = sqlx::query(
        "SELECT harness_id, window_key, message, resets_at_utc_ms, hit_at_utc_ms, invocation_id,
         session_id FROM provider_limit_events WHERE hit_at_utc_ms >= ? ORDER BY hit_at_utc_ms",
    )
    .bind(now_utc_ms.saturating_sub(KEEP_MS))
    .fetch_all(pool)
    .await?;
    let hits = (rows.iter())
        .map(|row| ProviderLimitEvent {
            harness_id: HarnessId::new(row.get::<String, _>("harness_id")),
            window_key: row.get("window_key"),
            message: row.get("message"),
            resets_at_utc_ms: row.get("resets_at_utc_ms"),
            hit_at_utc_ms: row.get("hit_at_utc_ms"),
            invocation_id: row.get("invocation_id"),
            session_id: row
                .get::<Option<String>, _>("session_id")
                .map(SessionId::new),
            tokens_before: None,
        })
        .collect();
    Ok((windows, hits))
}

/// The tokens (input and output, as reported) of `harness`'s runs that started in
/// `[from, until)` in this workspace; demo runs are never counted.
pub async fn tokens_between(
    pool: &SqlitePool,
    harness: &HarnessId,
    from_utc_ms: i64,
    until_utc_ms: Option<i64>,
) -> Result<u64, sqlx::Error> {
    let sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)), 0)
         FROM usage_records WHERE harness_id = ? AND is_demo = 0 AND started_at_utc_ms >= ?
         AND (? IS NULL OR started_at_utc_ms < ?)",
    )
    .bind(harness.as_str())
    .bind(from_utc_ms)
    .bind(until_utc_ms)
    .bind(until_utc_ms)
    .fetch_one(pool)
    .await?;
    Ok(u64::try_from(sum).unwrap_or(0))
}

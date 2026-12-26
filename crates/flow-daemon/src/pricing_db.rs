#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! What runs cost (EPC-013 FTR-PRICING), at the edge: a finished run's cost from the harness
//! files as they are when it ends, frozen on its usage record; a session's billed spend and the
//! limit a person set for it, in the workspace store (HC8).

use std::path::PathBuf;

use flow_contracts::{
    BillingClass, EnvAuditSummary, RunCostSnapshot, SessionId, now_utc_ms,
    session_runtime::{InvocationModelUsage, InvocationPlan, InvocationResult},
};
use flow_engine::pricing::{BillingFacts, classify_billing, compute_run_cost};
use sqlx::SqlitePool;

use crate::definitions::harness_pricing;

/// A finished run's cost. How it was paid comes from names and statements only (HC2): the
/// user's `billing_mode`, what the CLI said, whether a billing variable was passed on. Plan
/// windows join with FTR-METER.
pub(crate) async fn run_cost(
    data_dir: Option<PathBuf>,
    plan: &InvocationPlan,
    result: &InvocationResult,
    cli_says: Option<BillingClass>,
    env: Option<&EnvAuditSummary>,
) -> RunCostSnapshot {
    let snapshot = &plan.agent_snapshot;
    let model = Some(snapshot.model.clone()).filter(|m| !m.is_empty());
    let pricing = harness_pricing(data_dir, snapshot.provider.clone(), model).await;
    let facts = BillingFacts {
        mode: pricing.mode,
        local: pricing.local,
        cli_says,
        billing_variable_passed: env.is_some_and(|e| !e.billing_passed.is_empty()),
        last_plan_window_utc_ms: None,
        now_utc_ms: now_utc_ms(),
    };
    let tokens = result.reported.map(|r| r.tokens).unwrap_or_default();
    let billing = classify_billing(&facts);
    compute_run_cost(
        reported_cost(&result.usage),
        tokens,
        pricing.price.as_ref(),
        billing,
    )
}

/// The cost the CLI reported, when it reported one for every model it used.
fn reported_cost(usage: &[InvocationModelUsage]) -> Option<f64> {
    (!usage.is_empty())
        .then(|| usage.iter().map(|u| u.cost_usd).sum::<Option<f64>>())
        .flatten()
}

/// What the session's billed runs cost so far, from their frozen records.
async fn session_billed_usd(pool: &SqlitePool, sid: &SessionId) -> Result<f64, sqlx::Error> {
    let sum: Option<f64> = sqlx::query_scalar(
        "SELECT SUM(cost_usd) FROM usage_records WHERE session_id = ?1
            AND billing_class = 'billed' AND is_demo = 0",
    )
    .bind(sid.0.as_str())
    .fetch_one(pool)
    .await?;
    Ok(sum.unwrap_or(0.0))
}

/// The billed cost limit a person set for the session, over the app's.
async fn session_cost_limit(
    pool: &SqlitePool,
    sid: &SessionId,
) -> Result<Option<f64>, sqlx::Error> {
    sqlx::query_scalar("SELECT max_billed_usd FROM session_cost_limits WHERE session_id = ?1")
        .bind(sid.0.as_str())
        .fetch_optional(pool)
        .await
}

/// Sets the session's own billed cost limit (more than 0).
pub(crate) async fn set_session_cost_limit(
    pool: &SqlitePool,
    sid: &SessionId,
    max_billed_usd: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO session_cost_limits (session_id, max_billed_usd, set_at_utc_ms)
         VALUES (?1, ?2, ?3) ON CONFLICT (session_id) DO UPDATE
         SET max_billed_usd = excluded.max_billed_usd, set_at_utc_ms = excluded.set_at_utc_ms",
    )
    .bind(sid.0.as_str())
    .bind(max_billed_usd)
    .bind(now_utc_ms())
    .execute(pool)
    .await?;
    Ok(())
}

/// Whether the session's billed runs reached its limit: the one a person set for it, else the
/// app's `cost_limits.max_session_billed_usd` in the settings of `data_dir`.
pub(crate) async fn over_cost_limit(
    pool: &SqlitePool,
    data_dir: Option<&std::path::Path>,
    sid: &SessionId,
) -> Result<bool, sqlx::Error> {
    let max = match session_cost_limit(pool, sid).await? {
        Some(max) => Some(max),
        None => match data_dir {
            Some(dir) => (crate::settings::read_user_settings(dir).await.ok())
                .and_then(|s| s.cost_limits)
                .and_then(|l| l.max_session_billed_usd),
            None => None,
        },
    };
    if max.is_none() {
        return Ok(false);
    }
    let billed = session_billed_usd(pool, sid).await?;
    Ok(flow_engine::pricing::over_cost_limit(billed, max))
}

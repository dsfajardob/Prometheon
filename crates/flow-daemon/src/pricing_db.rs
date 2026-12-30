//! What runs cost (EPC-013 FTR-PRICING), at the edge: a finished run's cost from the harness
//! files as they are when it ends, frozen on its usage record; a session's billed spend and the
//! limit a person set for it, in the workspace store (HC8).

use std::path::PathBuf;

use flow_contracts::{
    BillingClass, EnvAuditSummary, ReportedTokens, RunCostSnapshot, SessionCostLimitView,
    SessionId, now_utc_ms,
    session_runtime::{InvocationModelUsage, InvocationPlan, InvocationResult},
};
use flow_engine::pricing::{BillingFacts, classify_billing, compute_run_cost, price_moved_run};
use sqlx::SqlitePool;

use crate::{definitions::harness_pricing, error::DaemonError};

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
    let (pricing, billing) = run_billing(data_dir, plan, cli_says, env).await;
    let tokens = result.reported.map_or_default(|r| r.tokens);
    compute_run_cost(
        reported_cost(&result.usage),
        tokens,
        pricing.price.as_ref(),
        billing,
    )
}

/// One attempt of a run: the CLI and model it ran on, what that CLI said about billing, and
/// the usage it reported.
#[derive(Clone, Debug)]
pub(crate) struct AttemptUsage {
    pub harness: flow_contracts::HarnessId,
    pub model: String,
    pub cli_says: Option<BillingClass>,
    /// A ticked billing variable was passed to this attempt's CLI.
    pub billing_variable: bool,
    pub usage: Vec<InvocationModelUsage>,
}

/// The figure of a run whose attempts ran on more than one CLI or model: each attempt classed
/// by its own CLI (with the billing variables passed to it) and priced at
/// its own model, or by the cost its CLI reported ([`price_moved_run`]).
pub(crate) async fn run_cost_by_attempt(
    data_dir: Option<PathBuf>,
    attempts: &[AttemptUsage],
) -> RunCostSnapshot {
    let mut priced = Vec::with_capacity(attempts.len());
    for attempt in attempts {
        let model = (!attempt.model.is_empty()).then(|| attempt.model.clone());
        let pricing = harness_pricing(data_dir.clone(), attempt.harness.clone(), model).await;
        let class = classify_billing(&BillingFacts {
            mode: pricing.mode,
            local: pricing.local,
            cli_says: attempt.cli_says,
            billing_variable_passed: attempt.billing_variable,
            last_plan_window_utc_ms: None,
            now_utc_ms: now_utc_ms(),
        });
        if attempt.usage.is_empty() {
            priced.push((class, None));
            continue;
        }
        let sum = |f: fn(&InvocationModelUsage) -> u64| {
            Some(attempt.usage.iter().map(f).fold(0_u64, u64::saturating_add))
        };
        let tokens = ReportedTokens {
            input_tokens: sum(|u| u.usage.input_tokens),
            output_tokens: sum(|u| u.usage.output_tokens),
            cached_tokens: sum(|u| u.cached_input_tokens),
        };
        let reported = reported_cost(&attempt.usage);
        let cost = compute_run_cost(reported, tokens, pricing.price.as_ref(), class);
        priced.push((class, Some(cost)));
    }
    price_moved_run(&priced)
}

/// The price and mode of the run's (last) CLI and model, and how the run was paid.
async fn run_billing(
    data_dir: Option<PathBuf>,
    plan: &InvocationPlan,
    cli_says: Option<BillingClass>,
    env: Option<&EnvAuditSummary>,
) -> (crate::definitions::HarnessPricing, BillingClass) {
    let snapshot = &plan.agent_snapshot;
    let model = (!snapshot.model.is_empty()).then(|| snapshot.model.clone());
    let pricing = harness_pricing(data_dir, snapshot.provider.clone(), model).await;
    let facts = BillingFacts {
        mode: pricing.mode,
        local: pricing.local,
        cli_says,
        billing_variable_passed: env.is_some_and(|e| !e.billing_passed.is_empty()),
        last_plan_window_utc_ms: None,
        now_utc_ms: now_utc_ms(),
    };
    let billing = classify_billing(&facts);
    (pricing, billing)
}

/// The cost the CLI reported, when it reported one for every model it used.
fn reported_cost(usage: &[InvocationModelUsage]) -> Option<f64> {
    (!usage.is_empty())
        .then(|| usage.iter().map(|u| u.cost_usd).sum::<Option<f64>>())
        .flatten()
}

/// What the session's billed runs cost so far, from their frozen records (a floor counts), and
/// how many of them have no whole figure.
async fn session_billed(pool: &SqlitePool, sid: &SessionId) -> Result<(f64, u32), sqlx::Error> {
    let (sum, unpriced): (Option<f64>, i64) = sqlx::query_as(
        "SELECT SUM(cost_usd), COALESCE(SUM(cost_usd IS NULL OR cost_partial = 1), 0)
            FROM usage_records
            WHERE session_id = ?1 AND billing_class = 'billed' AND is_demo = 0",
    )
    .bind(sid.0.as_str())
    .fetch_one(pool)
    .await?;
    Ok((
        sum.unwrap_or(0.0),
        u32::try_from(unpriced).unwrap_or(u32::MAX),
    ))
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

/// The limit the session's billed runs are held to (the one a person set for it, else the
/// app's `cost_limits.max_session_billed_usd` in the settings of `data_dir`) and what they cost.
/// Settings that cannot be read are an error: a broken file never lifts the limit.
pub(crate) async fn cost_limit_view(
    pool: &SqlitePool,
    data_dir: Option<&std::path::Path>,
    sid: &SessionId,
) -> Result<SessionCostLimitView, DaemonError> {
    let own = session_cost_limit(pool, sid).await?;
    let max = match (own, data_dir) {
        (Some(max), _) => Some(max),
        (None, Some(dir)) => (crate::settings::read_user_settings(dir).await)
            .map_err(|e| {
                DaemonError::Unprocessable(format!(
                    "The settings could not be read: {}",
                    e.0.detail
                ))
            })?
            .cost_limits
            .and_then(|l| l.max_session_billed_usd),
        (None, None) => None,
    };
    let (billed_usd, billed_unpriced_runs) = session_billed(pool, sid).await?;
    Ok(SessionCostLimitView {
        max_billed_usd: max,
        own: own.is_some(),
        billed_usd,
        billed_unpriced_runs,
    })
}

/// Whether the session's billed runs reached the limit of [`cost_limit_view`].
pub(crate) async fn over_cost_limit(
    pool: &SqlitePool,
    data_dir: Option<&std::path::Path>,
    sid: &SessionId,
) -> Result<bool, DaemonError> {
    let view = cost_limit_view(pool, data_dir, sid).await?;
    Ok(flow_engine::pricing::over_cost_limit(
        view.billed_usd,
        view.max_billed_usd,
    ))
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        BillingClass, CostSource, HarnessId, TokenUsage, session_runtime::InvocationModelUsage,
    };

    use super::{AttemptUsage, run_cost_by_attempt};

    fn attempt(harness: &str, model: &str, says: Option<BillingClass>, var: bool) -> AttemptUsage {
        let usage = InvocationModelUsage {
            model: model.to_owned(),
            usage: TokenUsage {
                input_tokens: 1_000_000,
                output_tokens: 0,
            },
            cached_input_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            cost_usd: None,
        };
        AttemptUsage {
            harness: HarnessId::new(harness),
            model: model.to_owned(),
            cli_says: says,
            billing_variable: var,
            usage: vec![usage],
        }
    }

    /// Each attempt is classed with the billing variables passed to it: Claude Code billed by
    /// its ticked variable ($5 for a million Opus input tokens), cut, then Codex saying billed
    /// ($1.75 for a million): billed $6.75.
    #[tokio::test]
    async fn each_attempt_is_classed_with_its_own_billing_variable()
    -> Result<(), Box<dyn std::error::Error>> {
        let data = tempfile::TempDir::new()?;
        let harnesses_dir = data.path().join("harnesses");
        std::fs::create_dir_all(&harnesses_dir)?;
        std::fs::write(
            harnesses_dir.join("ClaudeCode.json"),
            r#"{"models":[{"id":"claude-opus-5-5","label":"Claude Opus 5.5","efforts":[],"price_per_mtok":{"input":5.0,"output":25.0,"cached_input":0.5,"effective_date":"2026-12-25","source":"provider_list"}}]}"#,
        )?;
        std::fs::write(
            harnesses_dir.join("Codex.json"),
            r#"{"models":[{"id":"gpt-6.3-astra","label":"GPT-6.3 Astra","efforts":[],"price_per_mtok":{"input":1.75,"output":14.0,"cached_input":0.175,"effective_date":"2026-12-25","source":"provider_list"}}]}"#,
        )?;
        let attempts = [
            attempt("ClaudeCode", "claude-opus-5-5", None, true),
            attempt("Codex", "gpt-6.3-astra", Some(BillingClass::Billed), false),
        ];
        let cost = run_cost_by_attempt(Some(data.path().to_path_buf()), &attempts).await;
        assert_eq!(
            (cost.billing_class, cost.source, cost.partial),
            (BillingClass::Billed, CostSource::Catalog, None)
        );
        assert!(
            cost.cost_usd.is_some_and(|usd| (usd - 6.75).abs() < 1e-9),
            "{cost:?}"
        );
        // Without the variable the Claude attempt is not known: only Codex's $1.75, a floor.
        let first = attempt("ClaudeCode", "claude-opus-5-5", None, false);
        let attempts = [first, attempts[1].clone()];
        let cost = run_cost_by_attempt(Some(data.path().to_path_buf()), &attempts).await;
        assert_eq!((cost.cost_usd, cost.partial), (Some(1.75), Some(true)));
        Ok(())
    }
}

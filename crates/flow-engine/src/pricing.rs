//! What runs cost (EPC-013 FTR-PRICING), as pure rules: how a run was paid, read without any
//! credential (HC2: the user's `billing_mode`, the CLI's own statement, the NAMES of the billing
//! variables passed on, when a plan window was last seen); its dollar figure, frozen once; and
//! what a plan was worth over whole past months. Money of billed runs and the API-equivalent of
//! plan runs are never added together.

use flow_contracts::{
    BillingClass, BillingMode, CostSource, HarnessId, ModelPrice, MoneyBreakdown, PlanPriceEntry,
    PlanWorthOmitted, PlanWorthSummary, PriceDate, ReportedTokens, RunCostSnapshot,
};

/// How recently a plan window must have been seen for a run to count as on the plan (CON-009).
pub const PLAN_WINDOW_DAYS: i64 = 7;
const DAY_MS: i64 = 86_400_000;
const TOKENS_PER_MTOK: f64 = 1_000_000.0;

/// What is known about how one run was paid. Names and words only, never a value of a variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BillingFacts {
    /// The `billing_mode` of the CLI's harness file (`Auto` when left out).
    pub mode: BillingMode,
    /// The run used a model server on the user's own machine.
    pub local: bool,
    /// What the CLI's own stream said, as its class derived it.
    pub cli_says: Option<BillingClass>,
    /// A variable that bills another account (`billing_env_vars`) was passed on to the run.
    pub billing_variable_passed: bool,
    /// When a plan window of this CLI was last seen.
    pub last_plan_window_utc_ms: Option<i64>,
    pub now_utc_ms: i64,
}

/// How a run was paid. A local model is free whatever else is said; the user's own
/// `billing_mode` comes next, then what the CLI said, then a billing variable passed on. Left
/// with none, a run is on the plan only when a plan window was seen in the last
/// [`PLAN_WINDOW_DAYS`] days (CON-009); otherwise it is `Unknown`, never a guess.
#[must_use]
pub fn classify_billing(facts: &BillingFacts) -> BillingClass {
    if facts.local {
        return BillingClass::Local;
    }
    match facts.mode {
        BillingMode::Plan => return BillingClass::Plan,
        BillingMode::Billed => return BillingClass::Billed,
        BillingMode::Auto => {}
    }
    match facts.cli_says {
        Some(said @ (BillingClass::Plan | BillingClass::Billed | BillingClass::Local)) => {
            return said;
        }
        Some(BillingClass::Unknown) | None => {}
    }
    if facts.billing_variable_passed {
        return BillingClass::Billed;
    }
    let recent = facts.last_plan_window_utc_ms.is_some_and(|seen| {
        seen <= facts.now_utc_ms && facts.now_utc_ms - seen <= PLAN_WINDOW_DAYS * DAY_MS
    });
    if recent {
        BillingClass::Plan
    } else {
        BillingClass::Unknown
    }
}

/// A run's dollar figure, frozen when it finishes. A local run costs 0. A cost the CLI reported
/// comes first; else its tokens at the catalog price (the cached tokens at the cached rate, the
/// input rate when there is none), dated by the price. A run whose input or output count was not
/// reported, or whose model has no price, has no figure (never a made-up 0).
#[must_use]
pub fn compute_run_cost(
    reported_cost_usd: Option<f64>,
    tokens: ReportedTokens,
    price: Option<&ModelPrice>,
    billing: BillingClass,
) -> RunCostSnapshot {
    let snapshot = |cost_usd, source, price_date| RunCostSnapshot {
        cost_usd,
        source,
        price_date,
        billing_class: billing,
        partial: None,
    };
    if billing == BillingClass::Local {
        return snapshot(Some(0.0), CostSource::Local, None);
    }
    if let Some(cost) = reported_cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
        return snapshot(Some(cost), CostSource::CliReported, None);
    }
    let (Some(input), Some(output)) = (tokens.input_tokens, tokens.output_tokens) else {
        return snapshot(None, CostSource::NotReported, None);
    };
    let Some(price) = price else {
        return snapshot(None, CostSource::NoPrice, None);
    };
    // Known limits of a catalog price (shown beside the prices): cache writes are in `input`
    // and priced at the input rate, and all of it is priced at the model it was started with,
    // also work the CLI gave to another model. A CLI that bills them otherwise reports its own
    // cost, which is taken first above.
    let cached = tokens.cached_tokens.unwrap_or(0) as f64;
    let usd = (input as f64 * price.input
        + cached * price.cached_input.unwrap_or(price.input)
        + output as f64 * price.output)
        / TOKENS_PER_MTOK;
    snapshot(Some(usd), CostSource::Catalog, price.effective_date)
}

/// The figure of a run that moved to another CLI or model, from each attempt's own figure
/// ([`compute_run_cost`] at that attempt's model): their sum, dated by the latest price. An
/// attempt without a figure leaves the others' sum as a floor (`partial`); none with a figure
/// leaves the run without one, said by the first unpriced attempt's source.
#[must_use]
pub fn combine_attempt_costs(
    attempts: impl IntoIterator<Item = RunCostSnapshot>,
    billing: BillingClass,
) -> RunCostSnapshot {
    let mut out = RunCostSnapshot {
        cost_usd: Some(0.0),
        source: CostSource::Local,
        price_date: None,
        billing_class: billing,
        partial: None,
    };
    let (mut priced, mut missing) = (false, None);
    for attempt in attempts {
        let Some(usd) = attempt.cost_usd else {
            missing = missing.or(Some(attempt.source));
            continue;
        };
        priced = true;
        out.cost_usd = out.cost_usd.map(|sum| sum + usd);
        out.price_date = out.price_date.max(attempt.price_date);
        out.source = match (out.source, attempt.source) {
            (CostSource::Catalog, _) | (_, CostSource::Catalog) => CostSource::Catalog,
            (CostSource::CliReported, _) | (_, CostSource::CliReported) => CostSource::CliReported,
            (other, _) => other,
        };
    }
    match missing {
        Some(source) if !priced => RunCostSnapshot {
            cost_usd: None,
            source,
            price_date: None,
            billing_class: billing,
            partial: None,
        },
        Some(_) => RunCostSnapshot {
            partial: Some(true),
            ..out
        },
        None => out,
    }
}

/// The figure of a run that moved to another CLI or model, from each attempt's own class and
/// figure (`None`: the attempt reported no usage). The run is billed when an attempt was, and
/// then costs only the billed attempts' dollars (never another attempt's API-equivalent): a
/// floor when an attempt that was or may have been billed (`Unknown`) has no figure. With no
/// billed attempt it is plan when one was, local only when every attempt was, else unknown,
/// and costs the sum of its attempts (local ones 0). No usage at all: not reported, no figure.
#[must_use]
pub fn price_moved_run(attempts: &[(BillingClass, Option<RunCostSnapshot>)]) -> RunCostSnapshot {
    let used: Vec<(BillingClass, &RunCostSnapshot)> = (attempts.iter())
        .filter_map(|(class, cost)| cost.as_ref().map(|c| (*class, c)))
        .collect();
    let classes: Vec<BillingClass> = if used.is_empty() {
        attempts.iter().map(|(class, _)| *class).collect()
    } else {
        used.iter().map(|(class, _)| *class).collect()
    };
    let run_class = if classes.contains(&BillingClass::Billed) {
        BillingClass::Billed
    } else if classes.contains(&BillingClass::Plan) {
        BillingClass::Plan
    } else if !classes.is_empty() && classes.iter().all(|c| *c == BillingClass::Local) {
        BillingClass::Local
    } else {
        BillingClass::Unknown
    };
    if used.is_empty() {
        return RunCostSnapshot {
            cost_usd: None,
            source: CostSource::NotReported,
            price_date: None,
            billing_class: run_class,
            partial: None,
        };
    }
    if run_class != BillingClass::Billed {
        return combine_attempt_costs(used.iter().map(|(_, c)| (*c).clone()), run_class);
    }
    let billed = (used.iter()).filter(|(class, _)| *class == BillingClass::Billed);
    let mut out = combine_attempt_costs(billed.map(|(_, c)| (*c).clone()), run_class);
    // An attempt that may have been billed stays out of the sum, with a figure or without:
    // what is shown is then at least the billed cost (Line A ruling, note 2).
    let maybe_billed = (used.iter()).any(|(class, _)| *class == BillingClass::Unknown);
    if out.cost_usd.is_some() && maybe_billed {
        out.partial = Some(true);
    }
    out
}

/// The money of a set of runs, kept apart by how they were paid: billed runs' cost, the
/// API-equivalent of the plan runs and of those not known (local runs are free and add
/// nothing), and how many runs that are not local have no figure.
#[must_use]
pub fn split_money<'a>(runs: impl IntoIterator<Item = &'a RunCostSnapshot>) -> MoneyBreakdown {
    let mut out = MoneyBreakdown::default();
    let add = |n: &mut u32| *n = n.saturating_add(1);
    for run in runs {
        // A floor is summed and still counted as not priced.
        let whole = run.cost_usd.is_some() && run.partial != Some(true);
        match run.billing_class {
            BillingClass::Local => continue,
            BillingClass::Billed => {
                out.billed_usd += run.cost_usd.unwrap_or(0.0);
                add(if whole {
                    &mut out.billed_priced_runs
                } else {
                    &mut out.billed_unpriced_runs
                });
            }
            BillingClass::Plan | BillingClass::Unknown => {
                out.plan_api_equivalent_usd += run.cost_usd.unwrap_or(0.0);
                add(if whole {
                    &mut out.plan_priced_runs
                } else {
                    &mut out.plan_unpriced_runs
                });
            }
        }
        if !whole {
            add(&mut out.unpriced_runs);
        }
    }
    out
}

/// Whether a session's billed runs reached its limit: `max` is the session's own when a person
/// raised it, else the app's `max_session_billed_usd`. No limit is never reached.
#[must_use]
pub fn over_cost_limit(billed_usd: f64, max: Option<f64>) -> bool {
    max.is_some_and(|max| billed_usd >= max)
}

/// What one CLI's plan was worth over `[from, to)`: shown only for whole calendar months (UTC)
/// that are over, for one CLI (`filtered` is a view filtered by more than that), and with a
/// plan price for every month. `money` is that of this CLI's runs in the period.
///
/// # Errors
/// Why it is not shown, in words the screen can say ([`PlanWorthOmitted`]).
pub fn compute_plan_worth(
    harness_id: &HarnessId,
    prices: &[PlanPriceEntry],
    money: &MoneyBreakdown,
    (from_utc_ms, to_utc_ms): (i64, i64),
    now_utc_ms: i64,
    filtered: bool,
) -> Result<PlanWorthSummary, PlanWorthOmitted> {
    if filtered {
        return Err(PlanWorthOmitted::Filtered);
    }
    let (from, to) = plan_worth_months((from_utc_ms, to_utc_ms), now_utc_ms)?;
    let mut plan_usd = 0.0;
    let (mut year, mut month) = from;
    while (year, month) < to {
        let first = PriceDate::parse(&format!("{year:04}-{month:02}-01"));
        let price = (prices.iter())
            .filter(|p| &p.harness_id == harness_id && first.is_some_and(|d| p.effective_from <= d))
            .max_by_key(|p| p.effective_from)
            .ok_or(PlanWorthOmitted::NoPlanPrice)?;
        plan_usd += price.monthly_usd;
        (year, month) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
    }
    // A worth worked out from no figure is no worth; from some, it is a floor (no ratio).
    if money.plan_priced_runs == 0 && money.plan_api_equivalent_usd <= 0.0 {
        return Err(PlanWorthOmitted::NotPriced);
    }
    let api = money.plan_api_equivalent_usd;
    let whole = money.plan_unpriced_runs == 0;
    Ok(PlanWorthSummary {
        harness_id: harness_id.clone(),
        plan_usd: Some(plan_usd),
        api_equivalent_usd: api,
        unpriced_runs: money.plan_unpriced_runs,
        period_from_utc_ms: from_utc_ms,
        period_to_utc_ms: to_utc_ms,
        multiplier: (whole && plan_usd > 0.0).then(|| api / plan_usd),
    })
}

/// A calendar month (UTC): its year and its month, 1 to 12.
pub type YearMonth = (i64, u32);

/// The whole calendar months (UTC) of `[from, to)`, first and past the last, when the period
/// is whole months that are over, between 1970 and 9999. Checked before any record is read.
///
/// # Errors
/// [`PlanWorthOmitted::NotWholeMonths`] or [`PlanWorthOmitted::MonthNotOver`].
pub fn plan_worth_months(
    (from_utc_ms, to_utc_ms): (i64, i64),
    now_utc_ms: i64,
) -> Result<(YearMonth, YearMonth), PlanWorthOmitted> {
    let (Some(from), Some(to)) = (month_start(from_utc_ms), month_start(to_utc_ms)) else {
        return Err(PlanWorthOmitted::NotWholeMonths);
    };
    if from >= to || from.0 < 1970 || to.0 > 9999 {
        return Err(PlanWorthOmitted::NotWholeMonths);
    }
    if start_of_month_ms(now_utc_ms).is_none_or(|this_month| to_utc_ms > this_month) {
        return Err(PlanWorthOmitted::MonthNotOver);
    }
    Ok((from, to))
}

/// The day (UTC) `utc_ms` falls in, as prices are dated.
#[must_use]
pub fn price_date_of(utc_ms: i64) -> Option<PriceDate> {
    let (year, month, day) = civil(utc_ms.div_euclid(DAY_MS));
    PriceDate::parse(&format!("{year:04}-{month:02}-{day:02}"))
}

/// The (year, month) a time is the first instant of, `None` when it is not a month's start.
fn month_start(utc_ms: i64) -> Option<(i64, u32)> {
    (Some(utc_ms) == start_of_month_ms(utc_ms)).then(|| {
        let (year, month, _) = civil(utc_ms.div_euclid(DAY_MS));
        (year, month)
    })
}

/// The first instant (UTC) of the month `utc_ms` falls in; `None` past what an i64 holds.
fn start_of_month_ms(utc_ms: i64) -> Option<i64> {
    let days = utc_ms.div_euclid(DAY_MS);
    let (_, _, day) = civil(days);
    (days - i64::from(day) + 1).checked_mul(DAY_MS)
}

/// The civil date of a day count since 1970-01-01 (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_000_000_000;

    fn facts(
        mode: BillingMode,
        local: bool,
        said: Option<BillingClass>,
        var: bool,
        seen_days_ago: Option<i64>,
    ) -> BillingFacts {
        BillingFacts {
            mode,
            local,
            cli_says: said,
            billing_variable_passed: var,
            last_plan_window_utc_ms: seen_days_ago.map(|d| NOW - d * DAY_MS),
            now_utc_ms: NOW,
        }
    }

    #[test]
    fn a_run_is_on_the_plan_only_with_a_window_in_the_last_7_days_unless_something_says_more() {
        use BillingClass::{Billed, Local, Plan, Unknown};
        use BillingMode::{Auto, Billed as ModeBilled, Plan as ModePlan};
        let cases = [
            (facts(Auto, true, Some(Billed), true, Some(0)), Local),
            (facts(ModePlan, false, Some(Billed), true, None), Plan),
            (facts(ModeBilled, false, Some(Plan), false, Some(0)), Billed),
            (facts(Auto, false, Some(Plan), true, None), Plan),
            (facts(Auto, false, Some(Billed), false, Some(0)), Billed),
            (facts(Auto, false, Some(Unknown), true, Some(0)), Billed),
            (facts(Auto, false, None, false, Some(7)), Plan),
            (facts(Auto, false, None, false, Some(8)), Unknown),
            (facts(Auto, false, Some(Unknown), false, None), Unknown),
        ];
        for (i, (given, class)) in cases.iter().enumerate() {
            assert_eq!(classify_billing(given), *class, "case {i}");
        }
    }

    #[test]
    fn a_run_cost_prefers_the_cli_then_the_catalog_and_never_makes_up_a_figure() {
        let date = PriceDate::parse("2026-12-01");
        let price = ModelPrice {
            input: 3.0,
            output: 15.0,
            cached_input: Some(0.3),
            effective_date: date,
            source: None,
        };
        let tokens = |i, o, c| ReportedTokens {
            input_tokens: i,
            output_tokens: o,
            cached_tokens: c,
        };
        let plan = BillingClass::Plan;
        let cases = [
            (
                Some(0.5),
                tokens(None, None, None),
                None,
                plan,
                Some(0.5),
                CostSource::CliReported,
                None,
            ),
            (
                None,
                tokens(Some(1_000_000), Some(100_000), Some(1_000_000)),
                Some(&price),
                plan,
                Some(3.0 + 1.5 + 0.3),
                CostSource::Catalog,
                date,
            ),
            (
                None,
                tokens(Some(1_000_000), Some(0), None),
                Some(&price),
                plan,
                Some(3.0),
                CostSource::Catalog,
                date,
            ),
            (
                None,
                tokens(Some(10), None, None),
                Some(&price),
                plan,
                None,
                CostSource::NotReported,
                None,
            ),
            (
                None,
                tokens(Some(10), Some(10), None),
                None,
                plan,
                None,
                CostSource::NoPrice,
                None,
            ),
            (
                Some(9.0),
                tokens(Some(10), Some(10), None),
                Some(&price),
                BillingClass::Local,
                Some(0.0),
                CostSource::Local,
                None,
            ),
        ];
        for (i, (cli, t, p, billing, usd, source, price_date)) in cases.into_iter().enumerate() {
            let got = compute_run_cost(cli, t, p, billing);
            let close = match (got.cost_usd, usd) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                (a, b) => a == b,
            };
            assert!(close, "case {i}: {got:?}");
            assert_eq!(
                (got.source, got.price_date, got.billing_class),
                (source, price_date, billing),
                "case {i}"
            );
        }
    }

    #[test]
    fn money_is_kept_apart_by_how_runs_were_paid() {
        let run = |billing, cost_usd| RunCostSnapshot {
            cost_usd,
            source: CostSource::Catalog,
            price_date: None,
            billing_class: billing,
            partial: None,
        };
        let runs = [
            run(BillingClass::Billed, Some(2.0)),
            run(BillingClass::Plan, Some(1.0)),
            run(BillingClass::Unknown, Some(0.5)),
            run(BillingClass::Local, Some(0.0)),
            run(BillingClass::Plan, None),
        ];
        let money = split_money(&runs);
        assert_eq!(
            (
                money.billed_usd,
                money.plan_api_equivalent_usd,
                money.unpriced_runs
            ),
            (2.0, 1.5, 1)
        );
        // A run that moved: a reported $4 attempt and one with no price give a $4 floor, summed
        // in its class and counted there as not priced.
        let attempt = |cost_usd, source| RunCostSnapshot {
            cost_usd,
            source,
            price_date: None,
            billing_class: BillingClass::Billed,
            partial: None,
        };
        let moved = combine_attempt_costs(
            [
                attempt(Some(4.0), CostSource::CliReported),
                attempt(None, CostSource::NoPrice),
            ],
            BillingClass::Billed,
        );
        assert_eq!((moved.cost_usd, moved.partial), (Some(4.0), Some(true)));
        let floor = split_money([&moved]);
        assert_eq!(
            (
                floor.billed_usd,
                floor.billed_priced_runs,
                floor.billed_unpriced_runs
            ),
            (4.0, 0, 1)
        );
        // A moved run is classed by each attempt's own CLI (Line A's ruling on finding 4).
        let of = |class, cost_usd, source| {
            let cost = RunCostSnapshot {
                billing_class: class,
                ..attempt(cost_usd, source)
            };
            (class, Some(cost))
        };
        let (billed, unknown) = (BillingClass::Billed, BillingClass::Unknown);
        // C: billed $4, then a CLI that said nothing and has no price: billed $4, a floor.
        let c = price_moved_run(&[
            of(billed, Some(4.0), CostSource::CliReported),
            of(unknown, None, CostSource::NoPrice),
        ]);
        assert_eq!(
            (c.billing_class, c.cost_usd, c.partial),
            (billed, Some(4.0), Some(true))
        );
        // Note 2: an attempt not known with a figure stays out of the sum, and still makes it
        // a floor.
        let known = price_moved_run(&[
            of(billed, Some(4.0), CostSource::CliReported),
            of(unknown, Some(1.75), CostSource::Catalog),
        ]);
        assert_eq!((known.cost_usd, known.partial), (Some(4.0), Some(true)));
        // Never a plan attempt's API-equivalent in a billed cost.
        let plan = of(BillingClass::Plan, Some(9.0), CostSource::Catalog);
        let p = price_moved_run(&[of(billed, Some(4.0), CostSource::CliReported), plan]);
        assert_eq!((p.cost_usd, p.partial), (Some(4.0), None));
        // A: billed $4, then a local model: billed $4, not $0 local.
        let local = of(BillingClass::Local, Some(0.0), CostSource::Local);
        let a = price_moved_run(&[
            of(billed, Some(4.0), CostSource::CliReported),
            local.clone(),
        ]);
        assert_eq!((a.billing_class, a.cost_usd), (billed, Some(4.0)));
        let all_local = price_moved_run(&[local.clone(), local]);
        assert_eq!(all_local.billing_class, BillingClass::Local);
        // B: no attempt reported usage: not reported, no figure, never $0.
        let b = price_moved_run(&[(billed, None), (unknown, None)]);
        assert_eq!(
            (b.cost_usd, b.source, b.billing_class),
            (None, CostSource::NotReported, billed)
        );
        let none =
            combine_attempt_costs([attempt(None, CostSource::NoPrice)], BillingClass::Billed);
        assert_eq!((none.cost_usd, none.source), (None, CostSource::NoPrice));
        // Each class keeps its own priced and unpriced counts: a billed run without a figure
        // is never hidden behind a priced plan run.
        assert_eq!(
            (
                money.billed_priced_runs,
                money.billed_unpriced_runs,
                money.plan_unpriced_runs
            ),
            (1, 0, 1)
        );
    }

    /// Days since 1970-01-01 of a civil date (the inverse of [`civil`]).
    fn days(year: i64, month: i64, day: i64) -> i64 {
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let mp = if month > 2 { month - 3 } else { month + 9 };
        let doy = (153 * mp + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    #[test]
    fn a_plans_worth_is_shown_only_over_whole_past_months_of_one_cli_with_a_price()
    -> Result<(), String> {
        let ms = |y: i64, m: i64| days(y, m, 1) * DAY_MS;
        assert_eq!(civil(days(2028, 2, 29)), (2028, 2, 29));
        assert!(over_cost_limit(5.0, Some(5.0)) && !over_cost_limit(4.9, Some(5.0)));
        assert!(!over_cost_limit(1e9, None));
        assert_eq!(
            price_date_of(ms(2026, 11) + DAY_MS + 5),
            PriceDate::parse("2026-11-02")
        );
        let claude = HarnessId::new("ClaudeCode");
        let price = |from: &str, usd| -> Result<PlanPriceEntry, String> {
            Ok(PlanPriceEntry {
                harness_id: claude.clone(),
                plan_name: "Max".to_owned(),
                monthly_usd: usd,
                effective_from: PriceDate::parse(from).ok_or("date")?,
            })
        };
        let prices = [price("2026-09-15", 100.0)?, price("2026-11-01", 200.0)?];
        let runs = [RunCostSnapshot {
            cost_usd: Some(900.0),
            source: CostSource::Catalog,
            price_date: None,
            billing_class: BillingClass::Plan,
            partial: None,
        }];
        let now = ms(2026, 12) + 5 * DAY_MS;
        let worth = |from: i64, to: i64, filtered| {
            compute_plan_worth(
                &claude,
                &prices,
                &split_money(&runs),
                (from, to),
                now,
                filtered,
            )
        };
        // October at 100 (the price from September 15th), November at 200.
        let two = worth(ms(2026, 10), ms(2026, 12), false);
        assert_eq!(
            two.as_ref()
                .map(|w| (w.plan_usd, w.api_equivalent_usd, w.multiplier)),
            Ok((Some(300.0), 900.0, Some(3.0)))
        );
        let omitted = [
            (
                worth(ms(2026, 9), ms(2026, 10), false),
                PlanWorthOmitted::NoPlanPrice,
            ),
            (
                worth(ms(2026, 11), ms(2027, 1), false),
                PlanWorthOmitted::MonthNotOver,
            ),
            (
                worth(ms(2026, 11), ms(2026, 11), false),
                PlanWorthOmitted::NotWholeMonths,
            ),
            (
                worth(ms(2026, 11) + DAY_MS, ms(2026, 12), false),
                PlanWorthOmitted::NotWholeMonths,
            ),
            (
                worth(ms(2026, 10), ms(2026, 12), true),
                PlanWorthOmitted::Filtered,
            ),
            // The far ends of an i64 are refused before any arithmetic can overflow.
            (
                worth(i64::MIN, ms(2026, 12), false),
                PlanWorthOmitted::NotWholeMonths,
            ),
            (
                worth(ms(2026, 10), i64::MAX, false),
                PlanWorthOmitted::NotWholeMonths,
            ),
        ];
        for (i, (got, why)) in omitted.into_iter().enumerate() {
            assert_eq!(got.err(), Some(why), "case {i}");
        }
        // No priced plan run: no figure. Some unpriced: a floor, with no ratio.
        let unpriced = RunCostSnapshot {
            cost_usd: None,
            ..runs[0].clone()
        };
        let period = (ms(2026, 10), ms(2026, 12));
        let of = |runs: &[RunCostSnapshot]| {
            compute_plan_worth(&claude, &prices, &split_money(runs), period, now, false)
        };
        assert_eq!(
            of(std::slice::from_ref(&unpriced)).err(),
            Some(PlanWorthOmitted::NotPriced)
        );
        let part = of(&[runs[0].clone(), unpriced]);
        assert_eq!(
            part.map(|w| (w.api_equivalent_usd, w.unpriced_runs, w.multiplier)),
            Ok((900.0, 1, None))
        );
        Ok(())
    }
}

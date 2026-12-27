//! What runs cost (EPC-013 FTR-PRICING): how a run was paid, where its dollar figure came from,
//! the figure frozen on its usage record, the user's plan prices and the ceilings that pause a
//! session. Zero credentials (HC2): a run is classed as billed or on the plan from the names of
//! the variables it was given, never from a key; plan prices are what the user typed.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::HarnessId;

/// How the user says a CLI's runs are paid, in their harness file (`billing_mode`). `Auto`
/// (the default) reads it from each run: billed when a billing variable was passed to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BillingMode {
    #[default]
    Auto,
    /// Always on the user's plan (a subscription): no run is billed per token.
    Plan,
    /// Always billed per token.
    Billed,
}

/// How one run was paid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BillingClass {
    /// On the user's plan: its dollar figure is what the same tokens would cost on the API.
    Plan,
    /// Billed per token to the account a billing variable named.
    Billed,
    /// On a model server on the user's own machine: free.
    Local,
    /// Nothing says how it was paid (no plan window seen in the last 7 days, no billing
    /// variable, no statement of the CLI it recognises): its dollar figure counts with the
    /// plan's API-equivalent, and the screen says "billing not confirmed".
    Unknown,
}

/// Where a run's dollar figure came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CostSource {
    /// The CLI reported the cost of the run itself.
    CliReported,
    /// The run's tokens at the model's price in the harness file.
    Catalog,
    /// The model has no price: no figure.
    NoPrice,
    /// The CLI did not report the tokens to price: no figure.
    NotReported,
    /// A local model ran it: it cost nothing.
    Local,
}

/// A run's cost as it was when the run finished, never computed again (a later price change
/// leaves it as it was).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RunCostSnapshot {
    /// `None` when `source` is `NoPrice` or `NotReported`: never a made-up 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cost_usd: Option<f64>,
    pub source: CostSource,
    /// The `effective_date` of the price used, when it came from the catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<String>)]
    pub price_date: Option<PriceDate>,
    pub billing_class: BillingClass,
    /// `cost_usd` is a floor: the run moved to another CLI or model and one of its attempts has
    /// no figure. Summed as it is, and counted as not priced in its class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<bool>,
}

/// What the user pays for one CLI's plan each month, from a day on (`AppSettings.plan_prices`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlanPriceEntry {
    pub harness_id: HarnessId,
    /// The plan's name as the user wrote it ("Max", "Pro").
    pub plan_name: String,
    #[specta(type = specta_typescript::Number)]
    pub monthly_usd: f64,
    /// The first day this price holds; the next entry's day ends it.
    #[specta(type = String)]
    pub effective_from: PriceDate,
}

/// What one CLI's plan was worth over a period: the API price of the tokens its plan runs used,
/// beside what the plan cost.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlanWorthSummary {
    pub harness_id: HarnessId,
    /// What the plan cost over the period; `None` when the user gave no plan price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub plan_usd: Option<f64>,
    /// The API price of the plan runs that have one.
    #[specta(type = specta_typescript::Number)]
    pub api_equivalent_usd: f64,
    /// Plan runs left out of `api_equivalent_usd`: no price, or tokens not reported.
    pub unpriced_runs: u32,
    #[specta(type = specta_typescript::Number)]
    pub period_from_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub period_to_utc_ms: i64,
    /// How many times the plan's price its API-equivalent was: only over whole past months with
    /// a plan price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub multiplier: Option<f64>,
}

/// One CLI's plan worth over a period (`GET /api/plans/worth`): the summary, or why it is not
/// shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlanWorthRow {
    pub harness_id: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<PlanWorthSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<PlanWorthOmitted>,
}

/// `GET /api/plans/worth`: each CLI's row, and how many known workspaces could not be read
/// (outdated, unavailable or not made yet), whose runs the rows leave out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PlanWorthResponse {
    pub rows: Vec<PlanWorthRow>,
    pub workspaces_left_out: u32,
}

/// `GET /api/sessions/{id}/cost-limit`: the limit a session's billed runs are held to, and what
/// they cost so far. `billed_usd` holds the floors of runs priced in part; `billed_unpriced_runs`
/// counts those and the billed runs with no figure, which the limit can see only in part or not
/// at all, and the screen says so.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionCostLimitView {
    /// The limit in force: the session's own when a person set one, else the app's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_billed_usd: Option<f64>,
    /// The limit is the session's own (a person raised it), not the app's.
    pub own: bool,
    #[specta(type = specta_typescript::Number)]
    pub billed_usd: f64,
    pub billed_unpriced_runs: u32,
}

/// Why a plan's worth is not shown for a period, in words the screen can say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlanWorthOmitted {
    /// The period is not whole calendar months (UTC).
    NotWholeMonths,
    /// The period reaches into the month that is not over yet.
    MonthNotOver,
    /// The view is filtered by more than one CLI: a plan is one CLI's.
    Filtered,
    /// The user gave no plan price for this CLI in the period.
    NoPlanPrice,
    /// None of the CLI's plan runs in the period has a figure.
    NotPriced,
}

/// Money over a set of runs, kept apart by how they were paid.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct MoneyBreakdown {
    /// What the billed runs cost.
    #[specta(type = specta_typescript::Number)]
    pub billed_usd: f64,
    /// What the plan runs would have cost on the API.
    #[specta(type = specta_typescript::Number)]
    pub plan_api_equivalent_usd: f64,
    /// Runs without a figure (no price, or tokens not reported): the sums leave them out.
    pub unpriced_runs: u32,
    /// Billed runs with a figure, and without one (in `unpriced_runs` too).
    #[serde(default)]
    pub billed_priced_runs: u32,
    #[serde(default)]
    pub billed_unpriced_runs: u32,
    /// Plan runs and runs not known to be billed, with a figure and without one.
    #[serde(default)]
    pub plan_priced_runs: u32,
    #[serde(default)]
    pub plan_unpriced_runs: u32,
}

/// The billed cost limit a person sets for one session (`PUT /api/sessions/{id}/cost-limit`),
/// over the app's `max_session_billed_usd`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionCostLimit {
    #[specta(type = specta_typescript::Number)]
    pub max_billed_usd: f64,
}

/// The default cap on the bytes of one file a run keeps (an artifact): 200 MB.
pub const DEFAULT_ARTIFACT_LIMIT_BYTES: u64 = 200 * 1024 * 1024;

const fn default_artifact_limit() -> u64 {
    DEFAULT_ARTIFACT_LIMIT_BYTES
}

/// The ceilings that pause a session before it spends more (a person resumes it). Each `None`
/// is no ceiling.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CostCeilingSettings {
    /// Billed dollars one session may spend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_session_billed_usd: Option<f64>,
    /// Bytes one file a run keeps may take (an artifact over it is refused).
    #[serde(default = "default_artifact_limit")]
    #[specta(type = specta_typescript::Number)]
    pub artifact_limit_bytes: u64,
}

impl Default for CostCeilingSettings {
    fn default() -> Self {
        Self {
            max_session_billed_usd: None,
            artifact_limit_bytes: DEFAULT_ARTIFACT_LIMIT_BYTES,
        }
    }
}

/// A calendar day, written `YYYY-MM-DD` on the wire and in files (price and plan dates).
/// Ordered by time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PriceDate {
    year: u16,
    month: u8,
    day: u8,
}

impl PriceDate {
    /// The day `text` names, when it is a real calendar day written `YYYY-MM-DD`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let b = text.as_bytes();
        let shape = b.len() == 10
            && b.get(4) == Some(&b'-')
            && b.get(7) == Some(&b'-')
            && b.iter()
                .enumerate()
                .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
        if !shape {
            return None;
        }
        let year: u16 = text.get(0..4)?.parse().ok()?;
        let month: u8 = text.get(5..7)?.parse().ok()?;
        let day: u8 = text.get(8..10)?.parse().ok()?;
        let leap =
            (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        (1..=days)
            .contains(&day)
            .then_some(Self { year, month, day })
    }
}

impl std::fmt::Display for PriceDate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl Serialize for PriceDate {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PriceDate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| {
            serde::de::Error::custom(format!("'{text}' is not a day written YYYY-MM-DD"))
        })
    }
}

/// Where a model's price was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PriceSource {
    /// The provider's published price list, as shipped in the harness file.
    ProviderList,
    /// The user set it.
    User,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceilings_default_to_a_200_mb_artifact_limit_and_dates_are_checked() {
        let read: CostCeilingSettings = serde_json::from_str("{}").unwrap_or_default();
        assert_eq!(read.artifact_limit_bytes, 209_715_200);
        assert_eq!(read, CostCeilingSettings::default());
        let dates = [
            "2026-02-28",
            "2024-02-29",
            "2026-02-29",
            "2026-13-01",
            "2026-1-01",
            "2026-04-31",
        ];
        let ok: Vec<bool> = dates
            .iter()
            .map(|d| PriceDate::parse(d).is_some())
            .collect();
        assert_eq!(ok, [true, true, false, false, false, false]);
        let day: Option<PriceDate> = serde_json::from_str("\"2026-03-01\"").ok();
        assert_eq!(day.map(|d| d.to_string()).as_deref(), Some("2026-03-01"));
        assert!(serde_json::from_str::<PriceDate>("\"2026-3-1\"").is_err());
        assert!(PriceDate::parse("2025-12-31") < PriceDate::parse("2026-01-01"));
    }
}

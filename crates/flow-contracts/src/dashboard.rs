//! The consumption dashboard (EPC-013 FTR-CONSUMPTION): what runs used, summed live from the
//! usage records of the known workspaces (a removed project's store included, read-only) and
//! the day totals each workspace kept of its deleted sessions. No running totals are stored
//! anywhere: every figure is summed on request. Days are the daemon's local calendar days.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, DashboardBucket, FlowId, HarnessId, MoneyBreakdown, PriceDate, ProjectId, RunId,
    SessionId, TriggerId,
};

/// How far down the dashboard looks: every project, one project (its folders and sessions),
/// one folder, or one session (its runs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DashboardLevel {
    #[default]
    All,
    Project,
    Folder,
    Session,
}

/// The period, on the local clock. `Custom` takes `from_day` and `to_day` (both included).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DashboardTimePreset {
    Today,
    Last7Days,
    #[default]
    Last30Days,
    Last90Days,
    ThisMonth,
    LastMonth,
    AllTime,
    Custom,
}

/// What the rows are cut by, besides the level's own children.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DashboardCut {
    Agent,
    Model,
    Cli,
    Flow,
}

/// The one series the chart stacks. Billed dollars and API-equivalent dollars are never drawn
/// together: they are different money.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DashboardChartMetric {
    #[default]
    Tokens,
    BilledUsd,
    ApiEquivalentUsd,
    Sessions,
}

/// `GET /api/dashboard` (and `/api/dashboard.csv`, the same rows): the query string.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct DashboardQueryParams {
    #[serde(default)]
    pub level: DashboardLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default)]
    pub preset: DashboardTimePreset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<String>)]
    pub from_day: Option<PriceDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<String>)]
    pub to_day: Option<PriceDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<TriggerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<DashboardCut>,
    #[serde(default)]
    pub metric: DashboardChartMetric,
    /// A column of [`DashboardRow`] by its wire name; the default is the most tokens first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    #[serde(default)]
    pub ascending: bool,
    /// Adds `times` to the answer (the Dashboard page's own read): left out of a read for a
    /// filter's choices, a CSV or a project's numbers, which show no time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_times: bool,
}

/// A big number of the period beside the same-length period before it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BigNumberDelta {
    #[specta(type = specta_typescript::Number)]
    pub current: f64,
    /// `None` when the period before has nothing in it (or comes before the first record).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub previous: Option<f64>,
    /// `None` when there is no `previous`, or it was 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub change_percent: Option<f64>,
}

/// A rate over runs: said only from five runs (or sessions) up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KpiValue {
    Value {
        #[specta(type = specta_typescript::Number)]
        value: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        items: u32,
    },
    TooFewToSay {
        items: u32,
    },
}

/// One KPI tile: built in (success rate, time to first output, ...) or, from Project level
/// down, a project pin or a custom agent's own number. Never summed at All.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DashboardKpi {
    pub key: String,
    pub label: String,
    pub value: KpiValue,
}

/// Why runs of the period are not in a figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum OmittedRunReason {
    /// Still running: counted once it finishes.
    Running,
    /// Its model has no price: in the tokens, not in the dollars.
    NotPriced,
    /// The CLI reported no tokens: in the run count only.
    TokensNotReported,
    /// A removed project whose folder or store is no longer on disk.
    StoreMissing,
    /// A project whose store could not be read (unreadable, locked past the read timeout, a
    /// failing query, or of a version this daemon cannot read): never left out without saying so.
    StoreUnavailable,
}

/// A disclosure under the big numbers: how many runs a figure leaves out, and why. `runs`
/// counts distinct runs (and, for deleted sessions, their kept run counts); `run_ids` holds at
/// most the first 50, to open them. For the store reasons `runs` counts projects.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct OmittedRunSummary {
    pub reason: OmittedRunReason,
    pub runs: u32,
    #[serde(default)]
    pub run_ids: Vec<RunId>,
}

/// One part of a stacked bar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DashboardSeriesValue {
    pub key: String,
    pub label: String,
    #[specta(type = specta_typescript::Number)]
    pub value: f64,
}

/// One bar: every bucket of the period is listed, an empty one with no parts (a gap, not 0).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DashboardBucketPoint {
    #[specta(type = String)]
    pub start_day: PriceDate,
    pub parts: Vec<DashboardSeriesValue>,
}

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DashboardRowKind {
    Project,
    Folder,
    /// Session runs in the project folder itself (no worktree): never split across folders.
    SharedWork,
    /// Runs of no session, by where they started (`key` `source:run`: flow runs from the
    /// canvas; `source:trial`: agent test runs).
    OutsideSessions,
    Session,
    Run,
    /// Deleted sessions' kept day totals (per workspace).
    Deleted,
    /// A row of the chosen cut (agent, model, CLI or flow).
    Cut,
}

/// One row of the table, the CSV and the chart's backing table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DashboardRow {
    pub key: String,
    pub label: String,
    pub kind: DashboardRowKind,
    /// The level a click on the row opens, with `key` as its id; `None` for a leaf.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<DashboardLevel>,
    pub runs: u32,
    pub sessions: u32,
    #[specta(type = specta_typescript::Number)]
    pub input_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub output_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub cached_tokens: u64,
    /// Runs (of `runs`) whose CLI reported no tokens: the token sums leave them out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_not_reported: Option<u32>,
    /// Runs (of `runs`) whose CLI reported no cached count: `cached_tokens` leaves them out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_not_reported: Option<u32>,
    pub money: MoneyBreakdown,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub last_run_at_utc_ms: Option<i64>,
    /// A removed project, a deleted session or kept totals.
    #[serde(default)]
    pub removed: bool,
}

/// `GET /api/dashboard`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DashboardResponse {
    pub level: DashboardLevel,
    #[specta(type = String)]
    pub from_day: PriceDate,
    #[specta(type = String)]
    pub to_day: PriceDate,
    /// A bar is a day up to 90 days, a week beyond (the project dashboard's bucket).
    pub bucket: DashboardBucket,
    pub tokens: BigNumberDelta,
    pub billed_usd: BigNumberDelta,
    pub api_equivalent_usd: BigNumberDelta,
    pub sessions: BigNumberDelta,
    pub kpis: Vec<DashboardKpi>,
    pub chart: Vec<DashboardBucketPoint>,
    pub rows: Vec<DashboardRow>,
    pub omitted: Vec<OmittedRunSummary>,
    /// Runs going now, left out of every figure (the Watch link). Counted at All, Project and
    /// Session level (with a flow filter, that flow's); 0 at Folder level and with a filter the
    /// runs cannot answer (CLI, model, agent or trigger).
    pub active_run_count: u32,
    /// `rows` holds at most 500 rows (the Session level: its newest 500 runs).
    #[serde(default)]
    pub truncated: bool,
    /// The period's money as summed (to say "at least" or "not priced" under the tiles).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub money: Option<MoneyBreakdown>,
    /// The period's runs, and those whose CLI reported no tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_not_reported: Option<u32>,
    /// Where the period's finished runs spent their time (the worked time, every run's time
    /// added up, each agent's), over the same place and filters; no wall or step times across
    /// sessions. Only asked `with_times`; absent from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<crate::usage::TimeFigures>,
}

/// `GET /api/dashboard/recent`: the last days' totals for Home, a project or a folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct RecentConsumptionSummary {
    pub days: u32,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
    pub money: MoneyBreakdown,
    pub sessions: u32,
    pub runs: u32,
    /// Runs (of `runs`) whose CLI reported no tokens: `tokens` leaves them out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_not_reported: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wire_shapes_the_dashboard_reads() -> Result<(), serde_json::Error> {
        // An empty query is every project over the last 30 days, in tokens.
        let q: DashboardQueryParams = serde_json::from_str("{}")?;
        assert_eq!(
            (q.level, q.preset, q.metric),
            (
                DashboardLevel::All,
                DashboardTimePreset::Last30Days,
                DashboardChartMetric::Tokens
            )
        );
        let q: DashboardQueryParams = serde_json::from_str(
            r#"{"level":"folder","preset":"custom","from_day":"2026-12-01","to_day":"2026-12-26","cut":"cli"}"#,
        )?;
        assert_eq!(
            q.from_day.map(|d| d.to_string()).as_deref(),
            Some("2026-12-01")
        );
        assert_eq!(q.cut, Some(DashboardCut::Cli));
        // A rate over too few runs is said as such, never a number.
        assert_eq!(
            serde_json::to_value(KpiValue::TooFewToSay { items: 3 })?,
            serde_json::json!({"kind": "too_few_to_say", "items": 3})
        );
        Ok(())
    }
}

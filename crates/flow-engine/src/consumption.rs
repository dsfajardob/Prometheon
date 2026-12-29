//! The consumption dashboard's rules (EPC-013 FTR-CONSUMPTION), pure: the period a preset
//! names on the local clock and the period before it, the bars it is cut into, which row a run
//! belongs to, the rates said only over enough runs, the disclosures under the big numbers and
//! the CSV. The caller passes the time, the local UTC offset and what the stores hold.

use flow_contracts::{
    DashboardBucket, DashboardKpi, DashboardRow, DashboardRowKind, DashboardTimePreset, KpiValue,
    OmittedRunReason, OmittedRunSummary, PriceDate, RunId,
};

use crate::activity_calendar::{civil_from_days, day_iso, day_of, days_from_civil};

const DAY_MS: i64 = 86_400_000;
/// A rate is said from this many runs (or sessions) up; under it, "too few to say".
pub const KPI_MIN_ITEMS: u32 = 5;
/// Bars are days up to this many days, weeks beyond.
pub const DAILY_BARS_UP_TO_DAYS: i64 = 90;
/// A disclosure lists at most this many runs to open.
pub const OMITTED_RUN_IDS_SHOWN: usize = 50;
/// The table shows at most this many rows (the Session level: its newest runs).
pub const ROWS_SHOWN: usize = 500;
/// The chart stacks at most this many series, the largest of the period; the rest are one
/// "Other".
pub const CHART_SERIES_SHOWN: usize = 8;

/// A period of whole local days, `from_day..=to_day` (days since 1970-01-01).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DayRange {
    pub from_day: i64,
    pub to_day: i64,
}

impl DayRange {
    #[must_use]
    pub const fn days(self) -> i64 {
        self.to_day - self.from_day + 1
    }

    /// `[start, end)` in UTC milliseconds, at `offset_minutes` from UTC.
    #[must_use]
    pub fn utc_ms(self, offset_minutes: i32) -> (i64, i64) {
        let shift = i64::from(offset_minutes) * 60_000;
        (
            self.from_day * DAY_MS - shift,
            (self.to_day + 1) * DAY_MS - shift,
        )
    }
}

/// The period the dashboard sums, the same-length one before it (none for all time) and its bars.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeWindow {
    pub range: DayRange,
    pub prior: Option<DayRange>,
    pub bucket: DashboardBucket,
}

impl TimeWindow {
    /// The first day of every bar, in order: each day, or every seventh from the first.
    #[must_use]
    pub fn bar_starts(&self) -> Vec<i64> {
        let step = match self.bucket {
            DashboardBucket::Day => 1,
            DashboardBucket::Week => 7,
        };
        (self.range.from_day..=self.range.to_day)
            .step_by(step)
            .collect()
    }
}

/// Why a custom period is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WindowError {
    #[error("a custom period needs its first and its last day")]
    CustomNeedsBothDays,
    #[error("a custom period's first day comes after its last")]
    CustomReversed,
}

/// The day number of a [`PriceDate`].
#[must_use]
pub fn day_number(day: PriceDate) -> Option<i64> {
    crate::activity_calendar::parse_day_iso(&day.to_string())
}

/// The [`PriceDate`] of a day number.
#[must_use]
pub fn price_date(day: i64) -> Option<PriceDate> {
    PriceDate::parse(&day_iso(day))
}

/// The period `preset` names at `now_utc_ms` on the local clock (`offset_minutes` from UTC).
/// `first_record_day` starts "all time" (today without a record).
///
/// # Errors
/// A custom period without both days, or with its days reversed.
pub fn resolve_time_window(
    preset: DashboardTimePreset,
    custom: (Option<PriceDate>, Option<PriceDate>),
    now_utc_ms: i64,
    offset_minutes: i32,
    first_record_day: Option<i64>,
) -> Result<TimeWindow, WindowError> {
    let today = day_of(now_utc_ms, offset_minutes);
    let (year, month, _) = civil_from_days(today);
    let last = |n: i64| DayRange {
        from_day: today - (n - 1),
        to_day: today,
    };
    let range = match preset {
        DashboardTimePreset::Today => last(1),
        DashboardTimePreset::Last7Days => last(7),
        DashboardTimePreset::Last30Days => last(30),
        DashboardTimePreset::Last90Days => last(90),
        DashboardTimePreset::ThisMonth => DayRange {
            from_day: days_from_civil(year, month, 1),
            to_day: today,
        },
        DashboardTimePreset::LastMonth => {
            let first_this = days_from_civil(year, month, 1);
            let (y, m, _) = civil_from_days(first_this - 1);
            DayRange {
                from_day: days_from_civil(y, m, 1),
                to_day: first_this - 1,
            }
        }
        DashboardTimePreset::AllTime => DayRange {
            from_day: first_record_day.map_or(today, |d| d.min(today)),
            to_day: today,
        },
        DashboardTimePreset::Custom => {
            let (Some(from), Some(to)) =
                (custom.0.and_then(day_number), custom.1.and_then(day_number))
            else {
                return Err(WindowError::CustomNeedsBothDays);
            };
            if from > to {
                return Err(WindowError::CustomReversed);
            }
            DayRange {
                from_day: from,
                to_day: to,
            }
        }
    };
    let prior = (preset != DashboardTimePreset::AllTime).then(|| DayRange {
        from_day: range.from_day - range.days(),
        to_day: range.from_day - 1,
    });
    let bucket = if range.days() <= DAILY_BARS_UP_TO_DAYS {
        DashboardBucket::Day
    } else {
        DashboardBucket::Week
    };
    Ok(TimeWindow {
        range,
        prior,
        bucket,
    })
}

/// What a usage record says about where its run worked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunPlace<'a> {
    /// The workspace's project.
    pub project_id: &'a str,
    pub in_session: bool,
    /// The linked folder a worktree run worked in; `None` for the project folder itself (and
    /// for records from before the column).
    pub folder_id: Option<&'a str>,
}

/// The row of the Project level a run is summed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunScope<'a> {
    /// A worktree run, in the folder it worked in.
    Folder {
        project_id: &'a str,
        folder_id: &'a str,
    },
    /// A session's run in the project folder itself: one row, never split across folders.
    SharedWork { project_id: &'a str },
    /// A run of no session (a flow run from the canvas or an agent's test run), in its project.
    OutsideSessions { project_id: &'a str },
}

#[must_use]
pub const fn attribute_run_scope(place: RunPlace<'_>) -> RunScope<'_> {
    let project_id = place.project_id;
    match (place.folder_id, place.in_session) {
        (Some(folder_id), _) => RunScope::Folder {
            project_id,
            folder_id,
        },
        (None, true) => RunScope::SharedWork { project_id },
        (None, false) => RunScope::OutsideSessions { project_id },
    }
}

/// What the built-in rates are worked out from, over the period's finished runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KpiFacts {
    /// Runs whose output was checked, and those that passed.
    pub runs_checked: u32,
    pub runs_valid: u32,
    /// Milliseconds from start to first output, one per run that has both.
    pub first_output_ms: Vec<i64>,
    pub sessions: u32,
    pub tokens: u64,
}

/// A rate over `items`: said from [`KPI_MIN_ITEMS`] up, "too few to say" under it.
#[must_use]
pub fn gated(value: f64, unit: &str, items: u32) -> KpiValue {
    if items < KPI_MIN_ITEMS {
        return KpiValue::TooFewToSay { items };
    }
    KpiValue::Value {
        value,
        unit: Some(unit.to_owned()),
        items,
    }
}

/// The built-in KPI tiles, each gated on its own count.
#[must_use]
pub fn compute_kpis(facts: &KpiFacts) -> Vec<DashboardKpi> {
    let share = if facts.runs_checked == 0 {
        0.0
    } else {
        f64::from(facts.runs_valid) * 100.0 / f64::from(facts.runs_checked)
    };
    let mut waits = facts.first_output_ms.clone();
    waits.sort_unstable();
    let median = match waits.len() {
        0 => 0.0,
        n if n % 2 == 1 => waits.get(n / 2).copied().unwrap_or(0) as f64,
        n => {
            let (a, b) = (
                waits.get(n / 2 - 1).copied().unwrap_or(0),
                waits.get(n / 2).copied().unwrap_or(0),
            );
            f64::midpoint(a as f64, b as f64)
        }
    };
    let per_session = if facts.sessions == 0 {
        0.0
    } else {
        facts.tokens as f64 / f64::from(facts.sessions)
    };
    let kpi = |key: &str, label: &str, value| DashboardKpi {
        key: key.to_owned(),
        label: label.to_owned(),
        value,
    };
    vec![
        kpi(
            "success_rate",
            "Output passed its check",
            gated(share, "%", facts.runs_checked),
        ),
        kpi(
            "first_output",
            "Time to first output (median)",
            gated(median, "ms", u32::try_from(waits.len()).unwrap_or(u32::MAX)),
        ),
        kpi(
            "tokens_per_session",
            "Tokens per session",
            gated(per_session, "tokens", facts.sessions),
        ),
    ]
}

/// One disclosure per reason that leaves runs out, in a fixed order, each listing at most
/// [`OMITTED_RUN_IDS_SHOWN`] runs. For [`OmittedRunReason::StoreMissing`] and
/// [`OmittedRunReason::StoreUnavailable`] the caller counts projects (`stores`: removed ones
/// gone from disk, stores that could not be read), which have no run ids.
#[must_use]
pub fn omitted_summaries(
    left_out: &[(OmittedRunReason, RunId)],
    (stores_missing, stores_unavailable): (u32, u32),
) -> Vec<OmittedRunSummary> {
    let reasons = [
        OmittedRunReason::Running,
        OmittedRunReason::NotPriced,
        OmittedRunReason::TokensNotReported,
    ];
    let mut out: Vec<OmittedRunSummary> = reasons
        .into_iter()
        .filter_map(|reason| {
            let ids: Vec<&RunId> = left_out
                .iter()
                .filter(|(r, _)| *r == reason)
                .map(|(_, id)| id)
                .collect();
            (!ids.is_empty()).then(|| OmittedRunSummary {
                reason,
                runs: u32::try_from(ids.len()).unwrap_or(u32::MAX),
                run_ids: ids
                    .into_iter()
                    .take(OMITTED_RUN_IDS_SHOWN)
                    .cloned()
                    .collect(),
            })
        })
        .collect();
    for (reason, n) in [
        (OmittedRunReason::StoreMissing, stores_missing),
        (OmittedRunReason::StoreUnavailable, stores_unavailable),
    ] {
        if n > 0 {
            out.push(OmittedRunSummary {
                reason,
                runs: n,
                run_ids: Vec::new(),
            });
        }
    }
    out
}

/// One CSV field (RFC 4180): quoted when it holds a comma, a quote or a line break, its quotes
/// doubled. A text that a spreadsheet would read as a formula starts with `'`.
#[must_use]
pub fn csv_field(text: &str) -> String {
    let text = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if text.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

const CSV_HEADER: &str = "kind,key,label,runs,sessions,input_tokens,output_tokens,cached_tokens,tokens_not_reported_runs,billed_usd,api_equivalent_usd,unpriced_runs,last_run_at_utc";

/// Dollars with four decimals; empty when every run of that kind has no figure, or no run of
/// the row has one at all (never a $0).
fn csv_money(usd: f64, priced: u32, unpriced: u32, none_priced: bool) -> String {
    if none_priced || (priced == 0 && unpriced > 0) {
        String::new()
    } else {
        format!("{usd:.4}")
    }
}

fn csv_time(utc_ms: i64) -> String {
    let (day, ms) = (utc_ms.div_euclid(DAY_MS), utc_ms.rem_euclid(DAY_MS) / 1000);
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        day_iso(day),
        ms / 3600,
        ms / 60 % 60,
        ms % 60
    )
}

const fn kind_word(kind: DashboardRowKind) -> &'static str {
    match kind {
        DashboardRowKind::Project => "project",
        DashboardRowKind::Folder => "folder",
        DashboardRowKind::SharedWork => "shared_work",
        DashboardRowKind::OutsideSessions => "outside_sessions",
        DashboardRowKind::Session => "session",
        DashboardRowKind::Run => "run",
        DashboardRowKind::Deleted => "deleted",
        DashboardRowKind::Cut => "cut",
    }
}

/// The table as CSV: a header and one line per row, lines ended by CRLF (RFC 4180).
#[must_use]
pub fn dashboard_csv(rows: &[DashboardRow]) -> String {
    let mut out = format!("{CSV_HEADER}\r\n");
    for r in rows {
        let m = &r.money;
        // No run of the row gave a count, or a figure: an empty cell, never 0.
        let not_reported = r.tokens_not_reported.unwrap_or(0);
        let count = |n: u64, silent: u32| {
            if r.runs > 0 && silent >= r.runs {
                String::new()
            } else {
                n.to_string()
            }
        };
        let cached_silent = r.cached_not_reported.unwrap_or(0).max(not_reported);
        let none_priced = r.runs > 0
            && m.unpriced_runs >= r.runs
            && m.billed_usd <= 0.0
            && m.plan_api_equivalent_usd <= 0.0;
        let fields = [
            kind_word(r.kind).to_owned(),
            csv_field(&r.key),
            csv_field(&r.label),
            r.runs.to_string(),
            r.sessions.to_string(),
            count(r.input_tokens, not_reported),
            count(r.output_tokens, not_reported),
            count(r.cached_tokens, cached_silent),
            not_reported.to_string(),
            csv_money(
                m.billed_usd,
                m.billed_priced_runs,
                m.billed_unpriced_runs,
                none_priced,
            ),
            csv_money(
                m.plan_api_equivalent_usd,
                m.plan_priced_runs,
                m.plan_unpriced_runs,
                none_priced,
            ),
            m.unpriced_runs.to_string(),
            r.last_run_at_utc_ms.map(csv_time).unwrap_or_default(),
        ];
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::MoneyBreakdown;

    // 2026-12-26 12:00 UTC.
    const NOW: i64 = 1_798_286_400_000;

    fn window(preset: DashboardTimePreset) -> TimeWindow {
        resolve_time_window(preset, (None, None), NOW, 0, None).unwrap_or_else(|e| panic!("{e}"))
    }
    fn iso(r: DayRange) -> (String, String) {
        (day_iso(r.from_day), day_iso(r.to_day))
    }

    #[test]
    fn presets_name_local_days_with_an_equal_period_before_and_daily_bars_up_to_90_days() {
        let w = window(DashboardTimePreset::Last7Days);
        assert_eq!(iso(w.range), ("2026-12-20".into(), "2026-12-26".into()));
        assert_eq!(
            w.prior.map(iso),
            Some(("2026-12-13".into(), "2026-12-19".into()))
        );
        assert_eq!(
            iso(window(DashboardTimePreset::ThisMonth).range),
            ("2026-12-01".into(), "2026-12-26".into())
        );
        let last = window(DashboardTimePreset::LastMonth);
        assert_eq!(iso(last.range), ("2026-11-01".into(), "2026-11-30".into()));
        assert_eq!(last.prior.map(|p| p.days()), Some(30));
        assert_eq!(window(DashboardTimePreset::AllTime).prior, None);
        // 90 days are 90 daily bars; 91 days are 13 weekly bars.
        let ninety = window(DashboardTimePreset::Last90Days);
        assert_eq!(
            (ninety.bucket, ninety.bar_starts().len()),
            (DashboardBucket::Day, 90)
        );
        let day = |s: &str| PriceDate::parse(s);
        let custom = |from, to| {
            resolve_time_window(
                DashboardTimePreset::Custom,
                (day(from), day(to)),
                NOW,
                0,
                None,
            )
        };
        let w91 = custom("2026-09-27", "2026-12-26").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            (w91.range.days(), w91.bucket, w91.bar_starts().len()),
            (91, DashboardBucket::Week, 13)
        );
        assert_eq!(
            custom("2026-12-26", "2026-12-01"),
            Err(WindowError::CustomReversed)
        );
        assert_eq!(
            resolve_time_window(
                DashboardTimePreset::Custom,
                (day("2026-12-01"), None),
                NOW,
                0,
                None
            ),
            Err(WindowError::CustomNeedsBothDays)
        );
    }

    #[test]
    fn a_local_day_starts_at_local_midnight() {
        // 23:30 UTC on the 26th is already the 27th at UTC+1, still the 26th at UTC-5.
        let late = NOW + 11 * 3_600_000 + 30 * 60_000;
        let east = resolve_time_window(DashboardTimePreset::Today, (None, None), late, 60, None)
            .unwrap_or_else(|e| panic!("{e}"));
        let west = resolve_time_window(DashboardTimePreset::Today, (None, None), late, -300, None)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            (day_iso(east.range.from_day), day_iso(west.range.from_day)),
            ("2026-12-27".into(), "2026-12-26".into())
        );
        // The 27th at UTC+1 is [26th 23:00 UTC, 27th 23:00 UTC).
        let (start, end) = east.range.utc_ms(60);
        assert_eq!((start, end - start), (NOW + 11 * 3_600_000, DAY_MS));
    }

    #[test]
    fn worktree_runs_go_to_their_folder_and_project_folder_runs_to_shared_work() {
        let place = |in_session, folder_id| RunPlace {
            project_id: "prj",
            in_session,
            folder_id,
        };
        let cases = [
            (
                place(true, Some("fld_app")),
                RunScope::Folder {
                    project_id: "prj",
                    folder_id: "fld_app",
                },
            ),
            (
                place(true, None),
                RunScope::SharedWork { project_id: "prj" },
            ),
            (
                place(false, None),
                RunScope::OutsideSessions { project_id: "prj" },
            ),
        ];
        for (p, scope) in cases {
            assert_eq!(attribute_run_scope(p), scope, "{p:?}");
        }
    }

    #[test]
    fn a_rate_needs_five_items_and_disclosures_and_csv_are_deterministic() {
        let facts = |n: u32| KpiFacts {
            runs_checked: n,
            runs_valid: n - 1,
            first_output_ms: vec![100; n as usize],
            sessions: n,
            tokens: 1_000,
        };
        let four = compute_kpis(&facts(4));
        assert!(
            four.iter()
                .all(|k| matches!(k.value, KpiValue::TooFewToSay { items: 4 })),
            "{four:?}"
        );
        let five = compute_kpis(&facts(5));
        assert_eq!(
            five.first().map(|k| &k.value),
            Some(&KpiValue::Value {
                value: 80.0,
                unit: Some("%".into()),
                items: 5
            })
        );
        let ids: Vec<(OmittedRunReason, RunId)> = (0..60)
            .map(|i| (OmittedRunReason::NotPriced, RunId(format!("run_{i}"))))
            .chain([(OmittedRunReason::Running, RunId("run_x".into()))])
            .collect();
        let shown = omitted_summaries(&ids, (2, 1));
        let summary: Vec<_> = shown
            .iter()
            .map(|s| (s.reason, s.runs, s.run_ids.len()))
            .collect();
        assert_eq!(
            summary,
            [
                (OmittedRunReason::Running, 1, 1),
                (OmittedRunReason::NotPriced, 60, 50),
                (OmittedRunReason::StoreMissing, 2, 0),
                (OmittedRunReason::StoreUnavailable, 1, 0)
            ]
        );
        let row = DashboardRow {
            key: "ses_1".into(),
            label: "Fix \"login\", then ship\n=SUM(A1)".into(),
            kind: DashboardRowKind::Session,
            opens: None,
            runs: 3,
            sessions: 1,
            input_tokens: 10,
            output_tokens: 2,
            cached_tokens: 0,
            tokens_not_reported: Some(0),
            cached_not_reported: Some(0),
            money: MoneyBreakdown {
                billed_usd: 0.0,
                plan_api_equivalent_usd: 1.5,
                unpriced_runs: 1,
                billed_unpriced_runs: 1,
                plan_priced_runs: 2,
                ..MoneyBreakdown::default()
            },
            last_run_at_utc_ms: Some(NOW),
            removed: false,
        };
        // A row whose runs reported no tokens and had no price: empty cells, never 0.
        let silent = DashboardRow {
            key: "ses_2".into(),
            runs: 2,
            input_tokens: 0,
            output_tokens: 0,
            tokens_not_reported: Some(2),
            cached_not_reported: Some(2),
            money: MoneyBreakdown {
                unpriced_runs: 2,
                plan_unpriced_runs: 2,
                ..MoneyBreakdown::default()
            },
            last_run_at_utc_ms: None,
            ..row.clone()
        };
        // Input and output reported, no cached count: only the cached cell is empty.
        let no_cache = DashboardRow {
            key: "ses_3".into(),
            label: "No cache".into(),
            cached_not_reported: Some(3),
            ..row.clone()
        };
        let csv = dashboard_csv(&[row, silent, no_cache]);
        let lines: Vec<&str> = csv.split("\r\n").skip(1).take(3).collect();
        assert!(
            lines
                .get(2)
                .is_some_and(|l| l.starts_with("session,ses_3,No cache,3,1,10,2,,0,")),
            "{lines:?}"
        );
        assert_eq!(
            lines.first().copied(),
            Some(
                "session,ses_1,\"Fix \"\"login\"\", then ship\n=SUM(A1)\",3,1,10,2,0,0,,1.5000,1,2026-12-26T12:00:00Z"
            )
        );
        assert!(
            lines.get(1).is_some_and(|l| l.ends_with(",2,1,,,,2,,,2,")),
            "{lines:?}"
        );
        assert_eq!(csv_field("=cmd"), "'=cmd");
        assert!(csv.ends_with("\r\n"));
    }
}

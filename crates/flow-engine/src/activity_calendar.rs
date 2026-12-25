//! The Home activity calendar (FTR-CALENDAR): what happened on each calendar day of the last
//! months, and how strongly to shade it. Pure: the same facts give the same days every time.

use std::collections::BTreeMap;

use flow_contracts::{ActivityCalendarResponse, ActivityDay, ActivityLevels, SessionId};

const DAY_MS: i64 = 86_400_000;
/// The longest window asked for, in months.
pub const MAX_CALENDAR_MONTHS: u32 = 24;

/// One thing that happened, at a time, for a session.
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityFact {
    pub session_id: SessionId,
    pub at_utc_ms: i64,
    pub kind: ActivityFactKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ActivityFactKind {
    Started,
    Delivered {
        cards: u32,
    },
    Tokens {
        tokens: u64,
    },
    /// A CLI's report of the share of its plan window used, 0 to 1.
    PlanShare {
        share: f64,
    },
}

/// The day number (days since 1970-01-01) of a time, at `offset_minutes` from UTC.
#[must_use]
pub fn day_of(at_utc_ms: i64, offset_minutes: i32) -> i64 {
    (at_utc_ms + i64::from(offset_minutes) * 60_000).div_euclid(DAY_MS)
}

/// `(year, month, day)` of a day number (Howard Hinnant's civil_from_days).
#[must_use]
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(m <= 2);
    (
        year,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// The day number of `(year, month, day)` (Howard Hinnant's days_from_civil).
#[must_use]
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `YYYY-MM-DD` of a day number.
#[must_use]
pub fn day_iso(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The day number of a `YYYY-MM-DD` text; `None` when it is not a real date.
#[must_use]
pub fn parse_day_iso(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let (y, m, d): (i64, u32, u32) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    let days = days_from_civil(y, m, d);
    (civil_from_days(days) == (y, m, d)).then_some(days)
}

/// The window's first day (the 1st of the month `months - 1` back) and last day (today).
#[must_use]
pub fn calendar_window(now_utc_ms: i64, months: u32, offset_minutes: i32) -> (i64, i64) {
    let today = day_of(now_utc_ms, offset_minutes);
    let (y, m, _) = civil_from_days(today);
    let back = i64::from(months.clamp(1, MAX_CALENDAR_MONTHS)) - 1;
    let index = y * 12 + i64::from(m) - 1 - back;
    let month = u32::try_from(index.rem_euclid(12) + 1).unwrap_or(1);
    (days_from_civil(index.div_euclid(12), month, 1), today)
}

/// 0 for nothing, else 1 to 4 by quartile among the days that had any: the same values give
/// the same levels, and the busiest quarter of the active days is 4.
#[must_use]
pub fn intensity_levels(values: &[f64]) -> Vec<u8> {
    let mut active: Vec<f64> = values.iter().copied().filter(|v| *v > 0.0).collect();
    active.sort_by(f64::total_cmp);
    let rank = |q: usize| -> f64 {
        // Nearest rank of the q-th quartile (q of 4).
        let n = active.len();
        let index = (q * n).div_ceil(4).saturating_sub(1);
        active.get(index).copied().unwrap_or(0.0)
    };
    let (q1, q2, q3) = (rank(1), rank(2), rank(3));
    values
        .iter()
        .map(|v| match *v {
            v if v <= 0.0 => 0,
            v if v <= q1 => 1,
            v if v <= q2 => 2,
            v if v <= q3 => 3,
            _ => 4,
        })
        .collect()
}

#[derive(Default)]
struct Totals {
    sessions: u32,
    delivered_cards: u32,
    tokens: u64,
    plan_share: Option<f64>,
}

fn add(totals: &mut Totals, kind: ActivityFactKind) {
    match kind {
        ActivityFactKind::Started => totals.sessions = totals.sessions.saturating_add(1),
        ActivityFactKind::Delivered { cards } => {
            totals.delivered_cards = totals.delivered_cards.saturating_add(cards);
        }
        ActivityFactKind::Tokens { tokens } => totals.tokens = totals.tokens.saturating_add(tokens),
        // A share is a reading, not an amount: the day keeps its highest.
        ActivityFactKind::PlanShare { share } => {
            totals.plan_share = Some(totals.plan_share.map_or(share, |s| s.max(share)));
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn as_f64(value: u64) -> f64 {
    value as f64
}

/// The calendar: every day from the Monday on or before the window's first day to the Sunday
/// on or after today, with each day's totals and levels; facts outside the window are left out.
#[must_use]
pub fn activity_calendar(
    facts: &[ActivityFact],
    now_utc_ms: i64,
    months: u32,
    offset_minutes: i32,
) -> ActivityCalendarResponse {
    let months = months.clamp(1, MAX_CALENDAR_MONTHS);
    let (first, last) = calendar_window(now_utc_ms, months, offset_minutes);
    // Day 0 (1970-01-01) was a Thursday: Monday is weekday 0 after shifting by 3.
    let grid_start = first - (first + 3).rem_euclid(7);
    let grid_end = last + 6 - (last + 3).rem_euclid(7);
    let mut by_day: BTreeMap<i64, Totals> = BTreeMap::new();
    for fact in facts {
        let day = day_of(fact.at_utc_ms, offset_minutes);
        if (first..=last).contains(&day) {
            add(by_day.entry(day).or_default(), fact.kind);
        }
    }
    let days: Vec<i64> = (grid_start..=grid_end).collect();
    let empty = Totals::default();
    let totals: Vec<&Totals> = days
        .iter()
        .map(|d| by_day.get(d).unwrap_or(&empty))
        .collect();
    let levels = |f: &dyn Fn(&Totals) -> f64| {
        intensity_levels(&totals.iter().map(|t| f(t)).collect::<Vec<_>>())
    };
    let sessions = levels(&|t| f64::from(t.sessions));
    let cards = levels(&|t| f64::from(t.delivered_cards));
    let tokens = levels(&|t| as_f64(t.tokens));
    let share = levels(&|t| t.plan_share.unwrap_or(0.0));
    let at = |v: &[u8], i: usize| v.get(i).copied().unwrap_or(0);
    ActivityCalendarResponse {
        months,
        offset_minutes,
        from_day_iso: day_iso(first),
        to_day_iso: day_iso(last),
        days: days
            .iter()
            .zip(&totals)
            .enumerate()
            .map(|(i, (day, t))| ActivityDay {
                day_iso: day_iso(*day),
                in_range: (first..=last).contains(day),
                sessions: t.sessions,
                delivered_cards: t.delivered_cards,
                tokens: t.tokens,
                plan_share_used: t.plan_share,
                levels: ActivityLevels {
                    sessions: at(&sessions, i),
                    delivered_cards: at(&cards, i),
                    tokens: at(&tokens, i),
                    plan_share: at(&share, i),
                },
            })
            .collect(),
    }
}

/// Per session, what it did on `day` (local to the offset): whether it started, cards
/// delivered and tokens. These add up to the day's numbers.
#[must_use]
pub fn day_sessions(
    facts: &[ActivityFact],
    day: i64,
    offset_minutes: i32,
) -> BTreeMap<SessionId, (bool, u32, u64)> {
    let mut out: BTreeMap<SessionId, (bool, u32, u64)> = BTreeMap::new();
    for fact in facts
        .iter()
        .filter(|f| day_of(f.at_utc_ms, offset_minutes) == day)
    {
        let entry = out.entry(fact.session_id.clone()).or_default();
        match fact.kind {
            ActivityFactKind::Started => entry.0 = true,
            ActivityFactKind::Delivered { cards } => entry.1 = entry.1.saturating_add(cards),
            ActivityFactKind::Tokens { tokens } => entry.2 = entry.2.saturating_add(tokens),
            ActivityFactKind::PlanShare { .. } => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(session: &str, day: i64, kind: ActivityFactKind) -> ActivityFact {
        ActivityFact {
            session_id: SessionId::new(session),
            at_utc_ms: day * DAY_MS + 3_600_000,
            kind,
        }
    }

    #[test]
    fn dates_round_trip_and_bad_dates_are_refused() {
        assert_eq!(day_iso(0), "1970-01-01");
        assert_eq!(
            parse_day_iso("2024-02-29"),
            Some(days_from_civil(2024, 2, 29))
        );
        assert_eq!(parse_day_iso("2023-02-29"), None);
        assert_eq!(parse_day_iso("2024-2-1"), None);
        for days in [-1_000, 0, 19_000, 20_812] {
            assert_eq!(parse_day_iso(&day_iso(days)), Some(days));
        }
    }

    #[test]
    fn three_months_bucket_by_local_day_with_whole_weeks_and_zero_days() {
        // Now: 2026-12-25 01:00 UTC; at UTC-5 it is still the 24th.
        let today = days_from_civil(2026, 12, 25);
        let now = today * DAY_MS + 3_600_000;
        let oct_1 = days_from_civil(2026, 10, 1);
        let facts = [
            fact("s1", oct_1, ActivityFactKind::Started),
            fact("s1", oct_1, ActivityFactKind::Tokens { tokens: 500 }),
            fact(
                "s2",
                days_from_civil(2026, 9, 30),
                ActivityFactKind::Started,
            ),
            fact("s3", today, ActivityFactKind::Delivered { cards: 2 }),
            fact("s3", today, ActivityFactKind::PlanShare { share: 0.4 }),
            fact("s3", today, ActivityFactKind::PlanShare { share: 0.7 }),
        ];
        let cal = activity_calendar(&facts, now, 3, 0);
        assert_eq!(
            (cal.from_day_iso.as_str(), cal.to_day_iso.as_str()),
            ("2026-10-01", "2026-12-25")
        );
        assert_eq!(
            cal.days.first().map(|d| d.day_iso.as_str()),
            Some("2026-09-28"),
            "the Monday before Oct 1"
        );
        assert_eq!(
            cal.days.last().map(|d| d.day_iso.as_str()),
            Some("2026-12-27"),
            "the Sunday after today"
        );
        assert_eq!(cal.days.len() % 7, 0);
        let day = |iso: &str| cal.days.iter().find(|d| d.day_iso == iso);
        assert_eq!(
            day("2026-09-30").map(|d| (d.in_range, d.sessions)),
            Some((false, 0)),
            "before the window: filler"
        );
        assert_eq!(
            day("2026-10-01").map(|d| (d.sessions, d.tokens)),
            Some((1, 500))
        );
        assert_eq!(
            day("2026-12-25").map(|d| (d.delivered_cards, d.plan_share_used)),
            Some((2, Some(0.7)))
        );
        assert_eq!(
            day("2026-11-11").map(|d| (d.sessions, d.plan_share_used, d.levels)),
            Some((0, None, ActivityLevels::default()))
        );

        let west = activity_calendar(&facts, now, 3, -300);
        assert_eq!(west.to_day_iso, "2026-12-24");
        assert_eq!(
            west.days
                .iter()
                .find(|d| d.day_iso == "2026-12-24")
                .map(|d| d.delivered_cards),
            Some(2)
        );
        let on_day = day_sessions(&facts, today, 0);
        assert_eq!(on_day.get(&SessionId::new("s3")), Some(&(false, 2, 0)));
    }

    #[test]
    fn levels_are_quartiles_of_the_active_days() {
        let values = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        assert_eq!(intensity_levels(&values), [0, 1, 1, 2, 2, 3, 3, 4, 4]);
        assert_eq!(intensity_levels(&[0.0, 0.0]), [0, 0]);
        assert_eq!(
            intensity_levels(&[5.0, 5.0, 0.0]),
            [1, 1, 0],
            "equal days share a level"
        );
    }
}

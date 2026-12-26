//! Pure trigger rules: when a schedule fires next, which slots a sleep or a stopped daemon
//! missed, how a trigger's launch text is filled in, the key that keeps one firing from starting
//! two sessions, and whether a firing may start a session now (daily ceilings, overlap, checks).
//!
//! No clock and no I/O: the caller passes the time, the local UTC offset and what the store holds.
//! Times are UTC milliseconds; local times are UTC plus `utc_offset_minutes`.

use std::num::NonZeroU64;

use flow_contracts::{
    CreateSessionRequest, FolderPreflightStatus, SessionPreflightReport, TriggerConfig,
    TriggerKind, TriggerOverlapPolicy, TriggerRunOutcome, TriggerRunRecord, TriggerSchedule,
    Weekday, is_safe_relative_path,
};

/// How many upcoming starts the trigger editor shows.
pub const NEXT_FIRE_COUNT: usize = 5;
/// The most text a placeholder may put into a launch (`{file.text}`, `{call}`).
pub const TRIGGER_TEXT_MAX_BYTES: usize = 256 * 1024;
/// The most missed slots [`detect_missed_runs`] reports.
pub const MAX_MISSED_SLOTS: usize = 100;
/// The longest key a caller may give a local call.
pub const MAX_CALL_KEY_CHARS: usize = 128;

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TriggerRuleError {
    #[error("The start time `{0}` is not a 24-hour HH:MM time.")]
    BadTime(String),
    #[error("The watched folder `{0}` must be a folder inside the project.")]
    BadFolder(String),
    #[error("The call key must be 1 to 128 visible characters without spaces.")]
    BadCallKey,
}

/// `HH:MM` (24-hour) as minutes after midnight.
fn parse_local_time(raw: &str) -> Result<i64, TriggerRuleError> {
    let bad = || TriggerRuleError::BadTime(raw.to_owned());
    let (h, m) = raw.split_once(':').ok_or_else(bad)?;
    let digits = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || !digits(m) {
        return Err(bad());
    }
    let (h, m) = (
        h.parse::<i64>().map_err(|_| bad())?,
        m.parse::<i64>().map_err(|_| bad())?,
    );
    if h > 23 || m > 59 {
        return Err(bad());
    }
    Ok(h * 60 + m)
}

/// Monday is 0. Day 0 (1970-01-01) was a Thursday.
fn weekday_of_day(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

fn weekday_index(day: Weekday) -> i64 {
    match day {
        Weekday::Mon => 0,
        Weekday::Tue => 1,
        Weekday::Wed => 2,
        Weekday::Thu => 3,
        Weekday::Fri => 4,
        Weekday::Sat => 5,
        Weekday::Sun => 6,
    }
}

fn local_day(utc_ms: i64, offset_ms: i64) -> i64 {
    (utc_ms + offset_ms).div_euclid(DAY_MS)
}

/// The local time's offsets from UTC over a short stretch of time (a day and the days either
/// side of it): one offset, or one change of it (summer time beginning or ending).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneOffsets {
    Fixed(i32),
    /// `before_minutes` until `at_utc_ms`, `after_minutes` from it on.
    Change {
        before_minutes: i32,
        after_minutes: i32,
        at_utc_ms: i64,
    },
}

impl ZoneOffsets {
    /// The offset in minutes at `utc_ms`.
    #[must_use]
    pub const fn minutes_at(&self, utc_ms: i64) -> i32 {
        match *self {
            Self::Fixed(minutes) => minutes,
            Self::Change {
                before_minutes,
                after_minutes,
                at_utc_ms,
            } => {
                if utc_ms < at_utc_ms {
                    before_minutes
                } else {
                    after_minutes
                }
            }
        }
    }

    fn ms_at(&self, utc_ms: i64) -> i64 {
        i64::from(self.minutes_at(utc_ms)) * MINUTE_MS
    }
}

/// The UTC instant of a local wall time (`local_ms`: milliseconds since 1970-01-01 00:00 local).
/// A time the clocks pass twice (summer time ending) is its first instant; a time they skip
/// (summer time beginning) is the first instant after it, the moment of the change. Each side
/// of the change uses its own offset, never the offset of now.
#[must_use]
pub fn local_time_to_utc(local_ms: i64, zone: &ZoneOffsets) -> i64 {
    match *zone {
        ZoneOffsets::Fixed(minutes) => local_ms - i64::from(minutes) * MINUTE_MS,
        ZoneOffsets::Change {
            before_minutes,
            after_minutes,
            at_utc_ms,
        } => {
            let before = local_ms - i64::from(before_minutes) * MINUTE_MS;
            let after = local_ms - i64::from(after_minutes) * MINUTE_MS;
            if before < at_utc_ms {
                before
            } else if after >= at_utc_ms {
                after
            } else {
                at_utc_ms
            }
        }
    }
}

/// The offsets of each day a caller looks at: `zones(d)` covers day `d` (UTC days since
/// 1970-01-01) with the day before and the day after it, so local day `d` too.
pub type DayZones<'a> = &'a dyn Fn(i64) -> ZoneOffsets;

/// The offset in milliseconds at `utc_ms`.
fn offset_ms_at(zones: DayZones<'_>, utc_ms: i64) -> i64 {
    zones(utc_ms.div_euclid(DAY_MS)).ms_at(utc_ms)
}

/// The schedule's slots in `(after, until]`, oldest first, at most `limit`. With no `until`,
/// the next `limit` slots. `anchor_utc_ms` is when the trigger was turned on (intervals count
/// from it).
fn slots_after(
    schedule: &TriggerSchedule,
    anchor_utc_ms: i64,
    after: i64,
    until: Option<i64>,
    zones: DayZones<'_>,
    limit: usize,
) -> Result<Vec<i64>, TriggerRuleError> {
    let within = |slot: i64| until.is_none_or(|u| slot <= u);
    let mut slots = Vec::new();
    match schedule {
        TriggerSchedule::Interval { minutes } => {
            let step = i64::from(minutes.get()) * MINUTE_MS;
            let mut slot =
                anchor_utc_ms + ((after - anchor_utc_ms).div_euclid(step) + 1).max(1) * step;
            while slots.len() < limit && within(slot) {
                slots.push(slot);
                slot += step;
            }
        }
        TriggerSchedule::Daily { at_local, weekdays } => {
            let at_ms = parse_local_time(at_local)? * MINUTE_MS;
            let first = local_day(after, offset_ms_at(zones, after));
            let horizon = i64::try_from(limit).unwrap_or(i64::MAX).saturating_mul(7);
            let last = until.map_or(first.saturating_add(horizon), |u| {
                local_day(u, offset_ms_at(zones, u))
            });
            let wanted: Vec<i64> = weekdays.iter().copied().map(weekday_index).collect();
            for day in first..=last {
                // Each day's slot with the offsets of that day, never those of now.
                let slot = local_time_to_utc(day * DAY_MS + at_ms, &zones(day));
                let on_day = wanted.is_empty() || wanted.contains(&weekday_of_day(day));
                if slot > after && within(slot) && on_day {
                    slots.push(slot);
                }
                if slots.len() >= limit {
                    break;
                }
            }
        }
    }
    Ok(slots)
}

/// The next [`NEXT_FIRE_COUNT`] starts after `now_utc_ms`, for an interval counted from
/// `anchor_utc_ms` or a local time on some weekdays. The caller recomputes after each firing,
/// so a later change of the local offset (summer time) is taken up at the next start.
pub fn compute_next_fire_times(
    schedule: &TriggerSchedule,
    anchor_utc_ms: i64,
    now_utc_ms: i64,
    zones: DayZones<'_>,
) -> Result<Vec<i64>, TriggerRuleError> {
    slots_after(
        schedule,
        anchor_utc_ms,
        now_utc_ms,
        None,
        zones,
        NEXT_FIRE_COUNT,
    )
}

/// Slots that fell between the last time the daemon looked (`last_tick_utc_ms`) and now and are
/// older than `grace_ms`: the computer slept, the clock jumped or the daemon was stopped. Oldest
/// first, at most [`MAX_MISSED_SLOTS`]. A clock that went back misses nothing.
pub fn detect_missed_runs(
    schedule: &TriggerSchedule,
    anchor_utc_ms: i64,
    last_tick_utc_ms: i64,
    now_utc_ms: i64,
    zones: DayZones<'_>,
    grace_ms: i64,
) -> Result<Vec<i64>, TriggerRuleError> {
    let until = now_utc_ms - grace_ms.max(0);
    if until <= last_tick_utc_ms {
        return Ok(Vec::new());
    }
    slots_after(
        schedule,
        anchor_utc_ms,
        last_tick_utc_ms,
        Some(until),
        zones,
        MAX_MISSED_SLOTS,
    )
}

/// Checks a trigger before it is saved or turned on. The daily session ceiling is required by
/// its type (`NonZeroU32`), so a trigger always has at least one ceiling.
pub fn validate_trigger_config(config: &TriggerConfig) -> Result<(), TriggerRuleError> {
    match &config.kind {
        TriggerKind::Schedule {
            schedule: TriggerSchedule::Daily { at_local, .. },
        } => parse_local_time(at_local).map(|_| ()),
        TriggerKind::Schedule {
            schedule: TriggerSchedule::Interval { .. },
        }
        | TriggerKind::LocalCall => Ok(()),
        TriggerKind::FileWatch { folder, .. } if is_safe_relative_path(folder) => Ok(()),
        TriggerKind::FileWatch { folder, .. } => Err(TriggerRuleError::BadFolder(folder.clone())),
    }
}

/// The key of a schedule slot.
#[must_use]
pub fn schedule_idempotency_key(slot_utc_ms: i64) -> String {
    format!("schedule:{slot_utc_ms}")
}

/// The key of a dropped file: the same file, unchanged, never fires twice; a new version does.
#[must_use]
pub fn file_idempotency_key(relative_path: &str, size_bytes: u64, modified_utc_ms: i64) -> String {
    format!("file:{relative_path}:{size_bytes}:{modified_utc_ms}")
}

/// The key of a local call: the caller's own, so a retried call starts nothing new, else one
/// per call.
pub fn call_idempotency_key(
    given: Option<&str>,
    now_utc_ms: i64,
) -> Result<String, TriggerRuleError> {
    match given {
        None => Ok(format!("call:{now_utc_ms}")),
        Some(key)
            if (1..=MAX_CALL_KEY_CHARS).contains(&key.chars().count())
                && key.chars().all(|c| !c.is_whitespace() && !c.is_control()) =>
        {
            Ok(format!("call:key:{key}"))
        }
        Some(_) => Err(TriggerRuleError::BadCallKey),
    }
}

/// What a firing knows, for its placeholders. Values are filled in as text only.
#[derive(Clone, Copy, Debug, Default)]
pub struct TriggerRenderContext<'a> {
    pub now_utc_ms: i64,
    pub utc_offset_minutes: i32,
    pub file_name: Option<&'a str>,
    pub file_path: Option<&'a str>,
    pub file_text: Option<&'a str>,
    pub call: Option<&'a str>,
}

fn truncate_utf8(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Local `YYYY-MM-DD HH:MM`.
fn format_local_time(utc_ms: i64, offset_minutes: i32) -> String {
    let local_minutes = (utc_ms + i64::from(offset_minutes) * MINUTE_MS).div_euclid(MINUTE_MS);
    let (days, minute_of_day) = (
        local_minutes.div_euclid(1440),
        local_minutes.rem_euclid(1440),
    );
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm).
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        minute_of_day / 60,
        minute_of_day % 60
    )
}

/// Fills `{time}`, `{file.name}`, `{file.path}`, `{file.text}` and `{call}` in one pass: text
/// put in is never read again for placeholders. Unknown placeholders stay as written; a known
/// one with nothing to fill becomes empty. `{file.text}` and `{call}` are cut at
/// [`TRIGGER_TEXT_MAX_BYTES`]; the others are kept to one line.
#[must_use]
pub fn render_trigger_input(template: &str, ctx: &TriggerRenderContext<'_>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let (before, from_brace) = rest.split_at(open);
        out.push_str(before);
        let value = from_brace.find('}').and_then(|close| {
            let name = from_brace.get(1..close)?;
            let text = match name {
                "time" => format_local_time(ctx.now_utc_ms, ctx.utc_offset_minutes),
                "file.name" => one_line(ctx.file_name.unwrap_or_default()),
                "file.path" => one_line(ctx.file_path.unwrap_or_default()),
                "file.text" => {
                    truncate_utf8(ctx.file_text.unwrap_or_default(), TRIGGER_TEXT_MAX_BYTES)
                        .to_owned()
                }
                "call" => {
                    truncate_utf8(ctx.call.unwrap_or_default(), TRIGGER_TEXT_MAX_BYTES).to_owned()
                }
                _ => return None,
            };
            Some((text, close + 1))
        });
        match value {
            Some((text, used)) => {
                out.push_str(&text);
                rest = from_brace.get(used..).unwrap_or_default();
            }
            None => {
                out.push('{');
                rest = from_brace.get(1..).unwrap_or_default();
            }
        }
    }
    out.push_str(rest);
    out
}

/// The session a firing starts: only the title (kept to one line) and the brief are filled in.
/// The flow, agents and every other choice stay exactly as the trigger saved them.
#[must_use]
pub fn render_trigger_launch(
    launch: &CreateSessionRequest,
    ctx: &TriggerRenderContext<'_>,
) -> CreateSessionRequest {
    CreateSessionRequest {
        title: one_line(&render_trigger_input(&launch.title, ctx))
            .trim()
            .to_owned(),
        brief: render_trigger_input(&launch.brief, ctx),
        ..launch.clone()
    }
}

/// What the store and the session checks say when a trigger fires.
#[derive(Clone, Copy, Debug)]
pub struct TriggerFireFacts<'a> {
    pub idempotency_key: &'a str,
    /// This trigger's runs, at least those of today. A queued run's record turns `Started`
    /// when its session starts.
    pub history: &'a [TriggerRunRecord],
    /// Sessions this trigger started that are still going.
    pub active_sessions: u32,
    pub tokens_used_today: u64,
    pub daily_token_ceiling: Option<NonZeroU64>,
    /// The launch checks of the session the trigger would start.
    pub preflight: &'a SessionPreflightReport,
    pub now_utc_ms: i64,
    pub utc_offset_minutes: i32,
}

/// What to do with one firing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerFireDecision {
    /// The trigger is off: nothing is recorded.
    Disabled,
    /// This slot, file or call already fired: nothing is recorded.
    AlreadyFired,
    /// Record the firing with this outcome; `Started` means start the session now.
    Record {
        outcome: TriggerRunOutcome,
        detail: Option<String>,
    },
}

fn record(outcome: TriggerRunOutcome, detail: Option<String>) -> TriggerFireDecision {
    TriggerFireDecision::Record { outcome, detail }
}

/// Whether a firing starts a session, in this order: off, repeat, daily ceilings, overlap with a
/// session still going (`Queue` keeps at most one waiting), failed launch checks, a CLI resting
/// after hitting its plan limit.
#[must_use]
pub fn evaluate_trigger_fire(
    config: &TriggerConfig,
    f: &TriggerFireFacts<'_>,
) -> TriggerFireDecision {
    use TriggerRunOutcome::{BlockedCeiling, BlockedPreflight, Queued, SkippedOverlap, Started};
    if !config.enabled {
        return TriggerFireDecision::Disabled;
    }
    if f.history
        .iter()
        .any(|r| r.idempotency_key == f.idempotency_key)
    {
        return TriggerFireDecision::AlreadyFired;
    }
    let offset_ms = i64::from(f.utc_offset_minutes) * MINUTE_MS;
    let today = local_day(f.now_utc_ms, offset_ms);
    let started_today = f
        .history
        .iter()
        .filter(|r| matches!(r.outcome, Started | Queued))
        .filter(|r| local_day(r.fired_at_utc_ms, offset_ms) == today)
        .count();
    if started_today >= usize::try_from(config.daily_ceiling.get()).unwrap_or(usize::MAX) {
        let detail = format!("Reached its {} sessions for today.", config.daily_ceiling);
        return record(BlockedCeiling, Some(detail));
    }
    if let Some(ceiling) = f.daily_token_ceiling
        && f.tokens_used_today >= ceiling.get()
    {
        let detail = format!("Used its {ceiling} tokens for today.");
        return record(BlockedCeiling, Some(detail));
    }
    if f.active_sessions > 0 {
        let waiting = f.history.iter().any(|r| r.outcome == Queued);
        return match config.overlap {
            TriggerOverlapPolicy::Queue if !waiting => record(Queued, None),
            TriggerOverlapPolicy::Queue | TriggerOverlapPolicy::Skip => record(
                SkippedOverlap,
                Some("An earlier session is still going.".into()),
            ),
        };
    }
    let blocking = f
        .preflight
        .checks
        .iter()
        .find(|c| c.status == FolderPreflightStatus::Fail || c.id.starts_with("limit_held"));
    if let Some(check) = blocking {
        return record(BlockedPreflight, Some(check.summary.clone()));
    }
    if !f.preflight.can_launch {
        return record(BlockedPreflight, Some("The launch checks failed.".into()));
    }
    record(Started, None)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{AppetiteChoice, FlowId, ProjectId, SessionPreflightCheck, TriggerId};

    use super::*;

    const H: i64 = 60 * MINUTE_MS;
    /// 2026-12-14 00:00 UTC, a Monday.
    const MON: i64 = 20_801 * DAY_MS;

    fn daily(at: &str, weekdays: Vec<Weekday>) -> TriggerSchedule {
        TriggerSchedule::Daily {
            at_local: at.into(),
            weekdays,
        }
    }

    fn every(minutes: u32) -> TriggerSchedule {
        TriggerSchedule::Interval {
            minutes: NonZeroU32::new(minutes).unwrap_or(NonZeroU32::MIN),
        }
    }

    #[test]
    fn next_fire_times_follow_interval_and_local_weekday_schedules() {
        let days = |ds: [i64; 5], at: i64| ds.map(|d| MON + d * DAY_MS + at).to_vec();
        let cases = [
            // (schedule, anchor, now, UTC offset in minutes, the next five starts)
            (
                every(90),
                MON,
                MON + 2 * H,
                0,
                (2..=6).map(|k| MON + k * 90 * MINUTE_MS).collect(),
            ),
            (
                every(90),
                MON,
                MON - H,
                0,
                (1..=5).map(|k| MON + k * 90 * MINUTE_MS).collect(),
            ),
            // Local 09:00 Monday at UTC+1: the next 07:30 is Tuesday's (06:30 UTC).
            (
                daily("07:30", vec![]),
                0,
                MON + 8 * H,
                60,
                days([1, 2, 3, 4, 5], 6 * H + H / 2),
            ),
            // Sunday 19:00 local at UTC-5: Monday and Friday at 09:00 local (14:00 UTC).
            (
                daily("09:00", vec![Weekday::Fri, Weekday::Mon]),
                0,
                MON,
                -300,
                days([0, 4, 7, 11, 14], 14 * H),
            ),
        ];
        for (i, (schedule, anchor, now, offset, expected)) in cases.into_iter().enumerate() {
            assert_eq!(
                compute_next_fire_times(&schedule, anchor, now, &|_| ZoneOffsets::Fixed(offset)),
                Ok(expected),
                "case {i}"
            );
        }
        for bad in ["24:00", "7:30", "07:60", "0730"] {
            assert!(
                compute_next_fire_times(&daily(bad, vec![]), 0, MON, &|_| ZoneOffsets::Fixed(0))
                    .is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            format_local_time(MON + 13 * H + 5 * MINUTE_MS, 90),
            "2026-12-14 14:35"
        );
    }

    #[test]
    fn a_local_time_resolves_with_the_offset_of_its_own_side_of_a_change() {
        // Berlin: summer time begins 2027-03-28 at 01:00 UTC (02:00 local becomes 03:00) and
        // ends 2026-10-25 at 01:00 UTC (03:00 local becomes 02:00).
        let (spring, autumn) = (20_905 * DAY_MS, 20_751 * DAY_MS);
        let begins = ZoneOffsets::Change {
            before_minutes: 60,
            after_minutes: 120,
            at_utc_ms: spring + H,
        };
        let ends = ZoneOffsets::Change {
            before_minutes: 120,
            after_minutes: 60,
            at_utc_ms: autumn + H,
        };
        let local = |day: i64, minutes: i64| day + minutes * MINUTE_MS;
        let cases = [
            // (local time, zone, UTC instant)
            // A normal day, and the hours either side of each change.
            (local(MON, 450), ZoneOffsets::Fixed(60), MON + 6 * H + H / 2),
            (local(spring, 90), begins, spring + H / 2),
            (local(spring, 210), begins, spring + H + H / 2),
            (local(autumn, 210), ends, autumn + 2 * H + H / 2),
            // 02:30 is skipped: it starts at the change, 03:00 local.
            (local(spring, 150), begins, spring + H),
            (local(spring, 120), begins, spring + H),
            // 02:30 happens twice: the first one, still in summer time.
            (local(autumn, 150), ends, autumn + H / 2),
        ];
        for (i, (at, zone, expected)) in cases.into_iter().enumerate() {
            assert_eq!(local_time_to_utc(at, &zone), expected, "case {i}");
        }
        // Over the whole day of each change a daily 02:30 starts once, at that instant.
        let at_0230 = daily("02:30", vec![]);
        for (day, zone, expected) in [(spring, begins, spring + H), (autumn, ends, autumn + H / 2)]
        {
            let slots = detect_missed_runs(&at_0230, 0, day - 2 * H, day + DAY_MS, &|_| zone, 0);
            assert_eq!(slots, Ok(vec![expected]));
        }
    }

    #[test]
    fn missed_runs_are_found_after_sleep_or_downtime_only() {
        let cases = [
            // (schedule, last tick, now, missed slots)
            (
                every(60),
                MON + 30 * MINUTE_MS,
                MON + 4 * H + 10 * MINUTE_MS,
                (1..=4).map(|h| MON + h * H).collect(),
            ),
            // A regular tick: the slot is due now, not missed.
            (
                every(60),
                MON + 59 * MINUTE_MS,
                MON + 61 * MINUTE_MS,
                vec![],
            ),
            // The clock went back.
            (every(60), MON + 5 * H, MON + H, vec![]),
            (
                daily("07:30", vec![]),
                MON + 6 * H,
                MON + 3 * DAY_MS + 12 * H,
                (0..=3).map(|d| MON + d * DAY_MS + 7 * H + H / 2).collect(),
            ),
        ];
        for (i, (schedule, last, now, expected)) in cases.into_iter().enumerate() {
            assert_eq!(
                detect_missed_runs(
                    &schedule,
                    MON,
                    last,
                    now,
                    &|_| ZoneOffsets::Fixed(0),
                    2 * MINUTE_MS
                ),
                Ok(expected),
                "case {i}"
            );
        }
        let year = detect_missed_runs(
            &every(1),
            MON,
            MON,
            MON + 365 * DAY_MS,
            &|_| ZoneOffsets::Fixed(0),
            0,
        );
        assert_eq!(year.map(|s| s.len()), Ok(MAX_MISSED_SLOTS));
    }

    #[test]
    fn rendering_fills_known_placeholders_once_and_caps_text_at_256_kib() {
        let big = "é".repeat(TRIGGER_TEXT_MAX_BYTES);
        let ctx = TriggerRenderContext {
            now_utc_ms: MON + 9 * H,
            utc_offset_minutes: 0,
            file_name: Some("a\nb.md"),
            file_path: Some("inbox/a.md"),
            file_text: Some(&big),
            call: Some("{file.path} --yolo"),
        };
        let cases = [
            ("{time} {file.name}", "2026-12-14 09:00 a b.md".to_owned()),
            (
                "{call} {file.path}",
                "{file.path} --yolo inbox/a.md".to_owned(),
            ),
            ("{nope} {file.path", "{nope} {file.path".to_owned()),
            ("{{call}}", "{{file.path} --yolo}".to_owned()),
        ];
        for (template, expected) in cases {
            assert_eq!(render_trigger_input(template, &ctx), expected, "{template}");
        }
        let capped = render_trigger_input("{file.text}", &ctx);
        assert_eq!(capped.len(), TRIGGER_TEXT_MAX_BYTES);
        assert!(capped.chars().all(|c| c == 'é'));
        let launch = CreateSessionRequest {
            flow_id: Some(FlowId::new("flow_1")),
            title: "New: {file.name}".into(),
            brief: "Read {file.path}".into(),
            appetite: Some(AppetiteChoice::Large),
            ..CreateSessionRequest::default()
        };
        let rendered = render_trigger_launch(&launch, &ctx);
        assert_eq!(
            (rendered.title.as_str(), rendered.brief.as_str()),
            ("New: a b.md", "Read inbox/a.md")
        );
        assert_eq!(rendered.flow_id, launch.flow_id);
        assert_eq!(rendered.appetite, Some(AppetiteChoice::Large));
    }

    #[test]
    fn idempotency_keys_are_stable_per_slot_file_and_call() {
        assert_eq!(schedule_idempotency_key(MON), schedule_idempotency_key(MON));
        assert_ne!(
            file_idempotency_key("in/a", 3, 1),
            file_idempotency_key("in/a", 4, 1)
        );
        assert_ne!(
            file_idempotency_key("in/a", 3, 1),
            file_idempotency_key("in/a", 3, 2)
        );
        let long = "k".repeat(MAX_CALL_KEY_CHARS + 1);
        let cases = [
            (None, Ok("call:7".to_owned())),
            (Some("job-42"), Ok("call:key:job-42".to_owned())),
            (Some(""), Err(TriggerRuleError::BadCallKey)),
            (Some("a b"), Err(TriggerRuleError::BadCallKey)),
            (Some(long.as_str()), Err(TriggerRuleError::BadCallKey)),
        ];
        for (given, expected) in cases {
            assert_eq!(call_idempotency_key(given, 7), expected, "{given:?}");
        }
    }

    /// (enabled, overlap, key, history, active sessions, tokens used, checks, outcome)
    type FireCase<'a> = (
        bool,
        TriggerOverlapPolicy,
        &'a str,
        &'a [TriggerRunRecord],
        u32,
        u64,
        &'a SessionPreflightReport,
        Option<TriggerRunOutcome>,
    );

    fn run(key: &str, outcome: TriggerRunOutcome, at: i64) -> TriggerRunRecord {
        TriggerRunRecord {
            trigger_id: TriggerId::new("trg_1"),
            idempotency_key: key.into(),
            outcome,
            session_id: None,
            detail: None,
            fired_at_utc_ms: at,
        }
    }

    #[test]
    fn firing_enforces_ceilings_overlap_and_launch_checks() {
        use TriggerRunOutcome::{
            BlockedCeiling, BlockedPreflight, Queued, SkippedOverlap, Started,
        };
        let ok = SessionPreflightReport {
            can_launch: true,
            skipped_step_ids: vec![],
            checks: vec![],
            auto_disabled_nodes: None,
        };
        let held = SessionPreflightReport {
            checks: vec![SessionPreflightCheck {
                id: "limit_held:n1".into(),
                status: FolderPreflightStatus::Warn,
                summary: "resting".into(),
                step_id: None,
                node_id: None,
                remediation: None,
            }],
            ..ok.clone()
        };
        let failed = SessionPreflightReport {
            can_launch: false,
            ..ok.clone()
        };
        let now = MON + 12 * H;
        let yesterday = [
            run("a", Started, now - DAY_MS),
            run("b", Started, now - DAY_MS),
        ];
        let today = [run("a", Started, now - H), run("b", Started, now - 2 * H)];
        let waiting = [run("a", Queued, now - H)];
        let tokens = NonZeroU64::new(1_000);
        let outcome = |d: TriggerFireDecision| match d {
            TriggerFireDecision::Record { outcome, .. } => Some(outcome),
            TriggerFireDecision::Disabled | TriggerFireDecision::AlreadyFired => None,
        };
        let cases: [FireCase<'_>; 11] = [
            (
                true,
                TriggerOverlapPolicy::Queue,
                "c",
                &yesterday,
                0,
                0,
                &ok,
                Some(Started),
            ),
            (
                false,
                TriggerOverlapPolicy::Queue,
                "c",
                &[],
                0,
                0,
                &ok,
                None,
            ),
            (
                true,
                TriggerOverlapPolicy::Queue,
                "a",
                &yesterday,
                0,
                0,
                &ok,
                None,
            ),
            (
                true,
                TriggerOverlapPolicy::Queue,
                "c",
                &today,
                0,
                0,
                &ok,
                Some(BlockedCeiling),
            ),
            (
                true,
                TriggerOverlapPolicy::Queue,
                "c",
                &[],
                0,
                1_000,
                &ok,
                Some(BlockedCeiling),
            ),
            (
                true,
                TriggerOverlapPolicy::Queue,
                "c",
                &[],
                1,
                0,
                &ok,
                Some(Queued),
            ),
            (
                true,
                TriggerOverlapPolicy::Queue,
                "c",
                &waiting,
                1,
                0,
                &ok,
                Some(SkippedOverlap),
            ),
            (
                true,
                TriggerOverlapPolicy::Skip,
                "c",
                &[],
                1,
                0,
                &ok,
                Some(SkippedOverlap),
            ),
            (
                true,
                TriggerOverlapPolicy::Skip,
                "c",
                &[],
                0,
                0,
                &held,
                Some(BlockedPreflight),
            ),
            (
                true,
                TriggerOverlapPolicy::Skip,
                "c",
                &[],
                0,
                0,
                &failed,
                Some(BlockedPreflight),
            ),
            (
                true,
                TriggerOverlapPolicy::Skip,
                "c",
                &[],
                0,
                999,
                &ok,
                Some(Started),
            ),
        ];
        for (i, (enabled, overlap, key, history, active, used, preflight, expected)) in
            cases.into_iter().enumerate()
        {
            let config = TriggerConfig {
                id: TriggerId::new("trg_1"),
                project_id: ProjectId::new("prj_1"),
                name: "Nightly".into(),
                enabled,
                kind: TriggerKind::LocalCall,
                launch: CreateSessionRequest::default(),
                overlap,
                daily_ceiling: NonZeroU32::MIN.saturating_add(1),
                created_at_utc_ms: 0,
                updated_at_utc_ms: 0,
            };
            let facts = TriggerFireFacts {
                idempotency_key: key,
                history,
                active_sessions: active,
                tokens_used_today: used,
                daily_token_ceiling: tokens,
                preflight,
                now_utc_ms: now,
                utc_offset_minutes: 0,
            };
            assert_eq!(
                outcome(evaluate_trigger_fire(&config, &facts)),
                expected,
                "case {i}"
            );
        }
        let watch = |folder: &str| TriggerKind::FileWatch {
            folder: folder.into(),
            pattern: None,
            include_existing: None,
        };
        for (kind, ok) in [
            (watch("inbox"), true),
            (watch("../out"), false),
            (
                TriggerKind::Schedule {
                    schedule: daily("25:00", vec![]),
                },
                false,
            ),
        ] {
            let config = TriggerConfig {
                id: TriggerId::new("trg_1"),
                project_id: ProjectId::new("prj_1"),
                name: "n".into(),
                enabled: true,
                kind,
                launch: CreateSessionRequest::default(),
                overlap: TriggerOverlapPolicy::Queue,
                daily_ceiling: NonZeroU32::MIN,
                created_at_utc_ms: 0,
                updated_at_utc_ms: 0,
            };
            assert_eq!(validate_trigger_config(&config).is_ok(), ok);
        }
    }
}

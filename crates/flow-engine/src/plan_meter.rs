//! How full a CLI's plan windows are (FTR-METER), as pure rules over the readings a CLI printed:
//! when a reading is stale, when its window has reset since, which readings are changes worth
//! keeping, each window's level and the ring a flow node shows for the tightest window.

use flow_contracts::{PlanMeterThresholds, PlanWindowLevel, PlanWindowSample, PlanWindowState};

/// A reading older than this is stale: the screen says how old it is.
pub const STALE_AFTER_MS: i64 = 15 * 60_000;

/// The reading was taken more than [`STALE_AFTER_MS`] ago.
#[must_use]
pub fn is_stale(read_at_utc_ms: i64, now_utc_ms: i64) -> bool {
    now_utc_ms.saturating_sub(read_at_utc_ms) > STALE_AFTER_MS
}

/// The window's reset time has passed: its share is no longer known.
#[must_use]
pub fn has_reset(sample: &PlanWindowSample, now_utc_ms: i64) -> bool {
    sample.resets_at_utc_ms.is_some_and(|at| at <= now_utc_ms)
}

/// Whether `next` says something `previous` did not: a share that moved by a tenth of a point
/// or more, a share that came or went, or another reset time. A repeat is not kept.
#[must_use]
pub fn is_change(previous: Option<&PlanWindowSample>, next: &PlanWindowSample) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    let share_moved = match (previous.used_percent, next.used_percent) {
        // A tenth of a point, with room for how decimals are stored.
        (Some(a), Some(b)) => (a - b).abs() >= 0.1 - 1e-9,
        (None, None) => false,
        (Some(_), None) | (None, Some(_)) => true,
    };
    share_moved || previous.resets_at_utc_ms != next.resets_at_utc_ms
}

/// Until when a limit hit at `hit_at` holds: its own reset when it gave one, else the window's
/// reset when that comes after the hit, else [`STALE_AFTER_MS`] after the later of the hit and
/// the reading (for a hit that named no window, pass no window reset and the hit as reading).
#[must_use]
pub fn limit_holds_until(
    hit_at: i64,
    hit_reset: Option<i64>,
    window_reset: Option<i64>,
    read_at: i64,
) -> i64 {
    let after_hit = |at: &i64| *at > hit_at;
    match hit_reset
        .filter(after_hit)
        .or(window_reset.filter(after_hit))
    {
        Some(at) => at,
        None => hit_at.max(read_at).saturating_add(STALE_AFTER_MS),
    }
}

/// A window's level: exhausted before its hit's [`limit_holds_until`], unknown once it reset or
/// when the CLI named it without a share, else by the user's thresholds.
#[must_use]
pub fn window_level(
    sample: &PlanWindowSample,
    exhausted_until: Option<i64>,
    now_utc_ms: i64,
    thresholds: PlanMeterThresholds,
) -> PlanWindowLevel {
    if exhausted_until.is_some_and(|until| now_utc_ms < until) {
        return PlanWindowLevel::Exhausted;
    }
    if has_reset(sample, now_utc_ms) {
        return PlanWindowLevel::Unknown;
    }
    match sample.used_percent {
        None => PlanWindowLevel::Unknown,
        Some(used) if used >= f64::from(thresholds.critical_percent) => PlanWindowLevel::Critical,
        Some(used) if used >= f64::from(thresholds.warn_percent) => PlanWindowLevel::Warning,
        Some(_) => PlanWindowLevel::Ok,
    }
}

/// The ring a flow node shows for its CLI: the tightest window that has a share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingSeverity {
    /// No window with a share was reported (or every one has reset): no ring.
    None,
    /// Under the warning threshold.
    Calm,
    /// At or over the warning threshold: the share is shown.
    Amber { percent: u8 },
    /// At or over the critical threshold, or exhausted: the share and an icon are shown.
    Red { percent: u8 },
}

/// The ring for `windows` (one CLI's): the highest share among the windows that have one and
/// have not reset; an exhausted window is red at 100.
#[must_use]
pub fn ring_severity(
    windows: &[PlanWindowState],
    now_utc_ms: i64,
    thresholds: PlanMeterThresholds,
) -> RingSeverity {
    let live = (windows.iter())
        .filter(|w| w.level == PlanWindowLevel::Exhausted || !has_reset(&w.sample, now_utc_ms));
    let tightest = live
        .filter_map(|w| match w.level {
            PlanWindowLevel::Exhausted => Some(100.0),
            PlanWindowLevel::Ok
            | PlanWindowLevel::Warning
            | PlanWindowLevel::Critical
            | PlanWindowLevel::Unknown => w.sample.used_percent,
        })
        .fold(None, |max: Option<f64>, used| {
            Some(max.map_or(used, |m| m.max(used)))
        });
    let Some(used) = tightest else {
        return RingSeverity::None;
    };
    // Shares are clamped to 0..100 when read, so this fits a u8.
    let percent = u8::try_from(used.clamp(0.0, 100.0).round() as i64).unwrap_or(100);
    if used >= f64::from(thresholds.critical_percent) {
        RingSeverity::Red { percent }
    } else if used >= f64::from(thresholds.warn_percent) {
        RingSeverity::Amber { percent }
    } else {
        RingSeverity::Calm
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::HarnessId;

    use super::*;

    fn sample(used: Option<f64>, resets: Option<i64>) -> PlanWindowSample {
        PlanWindowSample {
            window_key: "five_hour".to_owned(),
            label: "5 hours".to_owned(),
            used_percent: used,
            resets_at_utc_ms: resets,
        }
    }

    fn state(used: Option<f64>, level: PlanWindowLevel) -> PlanWindowState {
        PlanWindowState {
            harness_id: HarnessId::new("ClaudeCode"),
            sample: sample(used, None),
            read_at_utc_ms: 0,
            level,
            stale: false,
            reset_since: false,
            exhausted_until_utc_ms: None,
        }
    }

    #[test]
    fn stale_reset_and_repeats() {
        assert!(!is_stale(0, STALE_AFTER_MS) && is_stale(0, STALE_AFTER_MS + 1));
        assert!(has_reset(&sample(Some(10.0), Some(5)), 5));
        assert!(!has_reset(&sample(Some(10.0), Some(6)), 5) && !has_reset(&sample(None, None), 5));
        let before = sample(Some(10.0), Some(9));
        let cases = [
            (sample(Some(10.05), Some(9)), false),
            (sample(Some(10.1), Some(9)), true),
            (sample(None, Some(9)), true),
            (sample(Some(10.0), Some(10)), true),
        ];
        for (i, (next, kept)) in cases.into_iter().enumerate() {
            assert_eq!(is_change(Some(&before), &next), kept, "case {i}");
        }
        assert!(is_change(None, &before));
    }

    /// How long a hit holds: by its own reset (even when the reading gave none), by the window's
    /// when only that comes after the hit, else 15 minutes after the later of hit and reading;
    /// a window that reset before the hit is still exhausted; a hit naming no window holds the
    /// CLI by its own reset.
    #[test]
    fn a_limit_holds_until_its_reset_or_for_a_stale_span() {
        let (min, t) = (60_000, PlanMeterThresholds::default());
        let day = 24 * 60 * min;
        // Its own reset passed 29 days ago, the reading has none: no longer exhausted.
        let until = limit_holds_until(-29 * day, Some(-29 * day + 5 * 60 * min), None, -29 * day);
        assert_eq!(
            window_level(&sample(Some(100.0), None), Some(until), 0, t),
            PlanWindowLevel::Critical
        );
        // No reset anywhere: exhausted for 15 minutes after the later of hit and reading.
        let until = limit_holds_until(-10 * min, None, None, -12 * min);
        assert_eq!(until, 5 * min);
        assert_eq!(
            window_level(&sample(Some(40.0), None), Some(until), 0, t),
            PlanWindowLevel::Exhausted
        );
        assert_eq!(
            window_level(&sample(Some(40.0), None), Some(until), 6 * min, t),
            PlanWindowLevel::Ok
        );
        // The reading's reset passed before the hit; the hit gives its own an hour ahead.
        let until = limit_holds_until(-min, Some(60 * min), Some(-2 * min), -3 * min);
        assert_eq!(
            window_level(&sample(Some(12.0), Some(-2 * min)), Some(until), 0, t),
            PlanWindowLevel::Exhausted
        );
        // Only the window's reset after the hit: it holds until then.
        assert_eq!(
            limit_holds_until(-min, None, Some(30 * min), -3 * min),
            30 * min
        );
        // A hit that named no window: the CLI is at its limit until the hit's reset.
        assert_eq!(
            limit_holds_until(-min, Some(60 * min), None, -min),
            60 * min
        );
        // A hit reset that is not after the hit (a 0 or a past time) is no reset: 15 minutes.
        assert_eq!(
            limit_holds_until(10 * min, Some(0), None, 10 * min),
            25 * min
        );
    }

    #[test]
    fn levels_and_the_tightest_window_ring() {
        let t = PlanMeterThresholds::default();
        let level = |used, hit| window_level(&sample(used, Some(100)), hit, 50, t);
        assert_eq!(level(Some(79.9), None), PlanWindowLevel::Ok);
        assert_eq!(level(Some(80.0), None), PlanWindowLevel::Warning);
        assert_eq!(level(Some(95.0), None), PlanWindowLevel::Critical);
        assert_eq!(level(None, None), PlanWindowLevel::Unknown);
        assert_eq!(level(Some(10.0), Some(100)), PlanWindowLevel::Exhausted);
        // A hit that no longer holds counts for nothing; once reset, nothing is known.
        assert_eq!(level(Some(10.0), Some(50)), PlanWindowLevel::Ok);
        let reset = window_level(&sample(Some(99.0), Some(10)), None, 50, t);
        assert_eq!(reset, PlanWindowLevel::Unknown);

        use PlanWindowLevel as L;
        let ring = |ws: &[PlanWindowState]| ring_severity(ws, 0, t);
        assert_eq!(ring(&[]), RingSeverity::None);
        assert_eq!(ring(&[state(None, L::Unknown)]), RingSeverity::None);
        assert_eq!(ring(&[state(Some(79.0), L::Ok)]), RingSeverity::Calm);
        let two = [state(Some(20.0), L::Ok), state(Some(80.0), L::Warning)];
        assert_eq!(ring(&two), RingSeverity::Amber { percent: 80 });
        assert_eq!(
            ring(&[state(Some(95.0), L::Critical)]),
            RingSeverity::Red { percent: 95 }
        );
        assert_eq!(
            ring(&[state(None, L::Exhausted)]),
            RingSeverity::Red { percent: 100 }
        );
    }
}

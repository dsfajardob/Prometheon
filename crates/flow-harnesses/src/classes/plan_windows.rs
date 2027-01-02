//! Plan windows as a CLI prints them on its own (FTR-METER), read passively: never a probe,
//! never an internal endpoint, never a guessed share. A share outside 0..100 is clamped.

use flow_contracts::{
    HarnessReportSection, HarnessStreamEvent, PlanWindowSample, ReportMeter, ReportTone,
};
use serde_json::{Map, Value};

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses an RFC 3339 timestamp with either `Z`/`z` or a numeric `±HH:MM` offset into Unix UTC
/// milliseconds.
pub(super) fn parse_rfc3339_utc_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let (body, offset_secs) = if let Some(b) = trimmed
        .strip_suffix('Z')
        .or_else(|| trimmed.strip_suffix('z'))
    {
        (b, 0_i64)
    } else {
        let split_at = trimmed.len().checked_sub(6)?;
        let (head, tz) = trimmed.split_at(split_at);
        let mut tz_bytes = tz.bytes();
        let sign = match tz_bytes.next()? {
            b'+' => 1_i64,
            b'-' => -1_i64,
            _ => return None,
        };
        let (hh_str, mm_str) = tz.get(1..)?.split_once(':')?;
        let tz_h: i64 = hh_str.parse().ok()?;
        let tz_m: i64 = mm_str.parse().ok()?;
        if tz_h > 23 || tz_m > 59 {
            return None;
        }
        (head, sign * (tz_h * 3_600 + tz_m * 60))
    };

    let (date_part, time_part) = body.split_once('T').or_else(|| body.split_once('t'))?;
    let mut date_it = date_part.splitn(3, '-');
    let year: i64 = date_it.next()?.parse().ok()?;
    let month: u32 = date_it.next()?.parse().ok()?;
    let day: u32 = date_it.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }

    let (hms_part, frac_ms) = match time_part.split_once('.') {
        Some((hms, frac)) => {
            if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let padded = format!("{frac:0<3}");
            let ms: i64 = padded.get(..3)?.parse().ok()?;
            (hms, ms)
        }
        None => (time_part, 0),
    };

    let mut time_it = hms_part.splitn(3, ':');
    let hour: u32 = time_it.next()?.parse().ok()?;
    let minute: u32 = time_it.next()?.parse().ok()?;
    let second: u32 = time_it.next()?.parse().ok()?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let local_secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second))?;
    let utc_secs = local_secs.checked_sub(offset_secs)?;
    utc_secs.checked_mul(1_000)?.checked_add(frac_ms)
}

/// Converts normalized [`PlanWindowSample`] entries into a [`HarnessReportSection::Meters`] block
/// for `/usage` command reports.
pub(crate) fn report_meters_from_windows(
    title: &str,
    windows: &[PlanWindowSample],
) -> Vec<HarnessReportSection> {
    let meters: Vec<ReportMeter> = windows
        .iter()
        .filter_map(|w| {
            let used = w.used_percent?.round().clamp(0.0, 100.0) as u8;
            let tone = if used >= 95 {
                ReportTone::Critical
            } else if used >= 80 {
                ReportTone::Warning
            } else {
                ReportTone::Good
            };
            Some(ReportMeter {
                label: w.label.clone(),
                used_percent: used,
                resets_at_utc_ms: w.resets_at_utc_ms,
                note: None,
                tone,
            })
        })
        .collect();
    if meters.is_empty() {
        return Vec::new();
    }
    vec![HarnessReportSection::Meters {
        title: title.to_owned(),
        meters,
    }]
}

/// Parses Claude Code's `control_request: get_usage` `rate_limits` object into normalized plan
/// window samples (`five_hour` and `seven_day` windows). Percentages in `get_usage` are already
/// on the `0..=100` scale.
pub(crate) fn claude_usage_windows(rate_limits: &Map<String, Value>) -> Vec<PlanWindowSample> {
    let mut out: Vec<PlanWindowSample> = Vec::new();
    let mut push_slot = |key: &str, obj: &Map<String, Value>| {
        if out.iter().any(|w| w.window_key == key) {
            return;
        }
        let used = percent(
            obj.get("utilization_precise")
                .or_else(|| obj.get("utilization"))
                .or_else(|| obj.get("percent_precise"))
                .or_else(|| obj.get("percent")),
            1.0,
        );
        let resets = obj
            .get("resets_at")
            .or_else(|| obj.get("resetsAt"))
            .and_then(|v| {
                v.as_str()
                    .and_then(parse_rfc3339_utc_ms)
                    .or_else(|| reset_ms(Some(v)))
            });
        if used.is_some() || resets.is_some() {
            out.push(PlanWindowSample {
                window_key: key.to_owned(),
                label: claude_label(key),
                used_percent: used,
                resets_at_utc_ms: resets,
            });
        }
    };

    for key in ["five_hour", "seven_day"] {
        if let Some(obj) = rate_limits.get(key).and_then(Value::as_object) {
            push_slot(key, obj);
        }
    }

    // Supplement from `limits[]` if `five_hour` or `seven_day` was absent from the named fields.
    if let Some(limits) = rate_limits.get("limits").and_then(Value::as_array) {
        for item in limits.iter().filter_map(Value::as_object) {
            let kind = item.get("kind").and_then(Value::as_str).unwrap_or_default();
            let key = match kind {
                "five_hour" | "five_hour_all" | "session" => "five_hour",
                "weekly_all" | "seven_day" => "seven_day",
                _ => continue,
            };
            push_slot(key, item);
        }
    }

    out
}

/// Parses Codex `app-server` `account/rateLimits/read` `rateLimits` object (`primary` and
/// `secondary`, camelCase fields `usedPercent`, `windowDurationMins`, `resetsAt`) into the same
/// normalized window keys as [`codex_windows`].
pub(crate) fn codex_rate_limits_windows(rate_limits: &Map<String, Value>) -> Vec<PlanWindowSample> {
    let mut keys: Vec<String> = Vec::new();
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|slot| {
            let w = rate_limits.get(slot)?.as_object()?;
            let minutes = w
                .get("windowDurationMins")
                .or_else(|| w.get("window_minutes"))
                .and_then(Value::as_u64);
            let (key, label) = match minutes {
                Some(300) => ("5h".to_owned(), "5 hours".to_owned()),
                Some(10_080) => ("weekly".to_owned(), "7 days".to_owned()),
                Some(m) => (format!("{m}m"), span_label(m)),
                None => (slot.to_owned(), slot.to_owned()),
            };
            let key = if keys.contains(&key) {
                format!("{key}_{slot}")
            } else {
                key
            };
            keys.push(key.clone());
            let used = percent(w.get("usedPercent").or_else(|| w.get("used_percent")), 1.0);
            let resets = reset_ms(w.get("resetsAt").or_else(|| w.get("resets_at")));
            Some(PlanWindowSample {
                window_key: key,
                label,
                used_percent: used,
                resets_at_utc_ms: resets,
            })
        })
        .collect()
}

/// A share in percent, kept to 0..100; `None` for a value that is not a number.
fn percent(value: Option<&Value>, scale: f64) -> Option<f64> {
    let v = value?.as_f64()? * scale;
    v.is_finite().then(|| v.clamp(0.0, 100.0))
}

/// A reset time since 1970, as milliseconds: in seconds (a decimal too), or already in
/// milliseconds from 1e11 up; 0 or less is no time.
pub(super) fn reset_ms(value: Option<&Value>) -> Option<i64> {
    let at = value?.as_f64().filter(|v| v.is_finite() && *v > 0.0)?;
    let ms = if at >= 1e11 { at } else { at * 1000.0 };
    // A real time fits easily: anything past i64 is no time.
    (ms < 9.0e18).then(|| ms.round() as i64)
}

fn event(
    window_key: String,
    label: String,
    used: Option<f64>,
    resets: Option<i64>,
) -> HarnessStreamEvent {
    HarnessStreamEvent::PlanWindow {
        sample: PlanWindowSample {
            window_key,
            label,
            used_percent: used,
            resets_at_utc_ms: resets,
        },
    }
}

fn claude_label(key: &str) -> String {
    match key {
        "five_hour" => "5 hours".to_owned(),
        "seven_day" => "7 days".to_owned(),
        other => other.replace('_', " "),
    }
}

/// One Claude window from its `utilization` and `resetsAt`. UNCONFIRMED scale: read as a share
/// of 1, since the recorded run is zeroed; a value over 1.0 is taken as already a percent. Pin
/// this when a recorded run with a non-zero share exists (never a real CLI run for it).
fn claude_window(key: &str, w: &Map<String, Value>) -> HarnessStreamEvent {
    let raw = w.get("utilization").and_then(Value::as_f64);
    let scale = if raw.is_some_and(|v| v > 1.0) {
        1.0
    } else {
        100.0
    };
    let used = percent(w.get("utilization"), scale);
    event(
        key.to_owned(),
        claude_label(key),
        used,
        reset_ms(w.get("resetsAt")),
    )
}

/// Claude Code's `rate_limit_event.rate_limit_info.unifiedWindows`: one window per key
/// (`five_hour`, `seven_day`, ...). Without them, the event's own `rateLimitType` is the window
/// when it states a `utilization` or is a refusal that stops the run (a refused window with no
/// share is still the window the hit holds). A run paid per token gets neither, so it gives none.
pub(crate) fn claude_windows(info: &Map<String, Value>) -> Vec<HarnessStreamEvent> {
    let Some(windows) = info.get("unifiedWindows").and_then(Value::as_object) else {
        let key = info
            .get("rateLimitType")
            .and_then(Value::as_str)
            .map(str::trim);
        // A refusal while the run goes on with extra usage holds nothing.
        let refused = info.get("status").and_then(Value::as_str) == Some("rejected")
            && info.get("isUsingOverage").and_then(Value::as_bool) != Some(true);
        let stated = info.get("utilization").is_some_and(Value::is_number) || refused;
        return match key {
            Some(key) if !key.is_empty() && stated => vec![claude_window(key, info)],
            Some(_) | None => Vec::new(),
        };
    };
    (windows.iter())
        .filter_map(|(key, w)| Some(claude_window(key, w.as_object()?)))
        .collect()
}

/// A window's length in words: whole days, else whole hours, else minutes.
fn span_label(minutes: u64) -> String {
    let plural = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    if minutes.is_multiple_of(1440) {
        plural(minutes / 1440, "day")
    } else if minutes.is_multiple_of(60) {
        plural(minutes / 60, "hour")
    } else {
        plural(minutes, "minute")
    }
}

/// Codex's `rate_limits` in a `token_count` line of its session record: `primary` and
/// `secondary`, each `used_percent` (in percent), `window_minutes` and `resets_at` (seconds),
/// or in older records `resets_in_seconds` from the line's own time `line_at_ms`. Two slots of
/// the same length keep a key each.
pub(crate) fn codex_windows(
    limits: &Map<String, Value>,
    line_at_ms: Option<i64>,
) -> Vec<HarnessStreamEvent> {
    let mut keys: Vec<String> = Vec::new();
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|slot| {
            let w = limits.get(slot)?.as_object()?;
            let minutes = w.get("window_minutes").and_then(Value::as_u64);
            let (key, label) = match minutes {
                Some(300) => ("5h".to_owned(), "5 hours".to_owned()),
                Some(10_080) => ("weekly".to_owned(), "7 days".to_owned()),
                Some(m) => (format!("{m}m"), span_label(m)),
                None => (slot.to_owned(), slot.to_owned()),
            };
            let key = if keys.contains(&key) {
                format!("{key}_{slot}")
            } else {
                key
            };
            keys.push(key.clone());
            let used = percent(w.get("used_percent"), 1.0);
            let in_secs = (w.get("resets_in_seconds").and_then(Value::as_f64))
                .filter(|s| s.is_finite() && *s >= 0.0 && *s < 1e12);
            let resets = reset_ms(w.get("resets_at")).or_else(|| {
                // Bounded above, so the product fits.
                Some(line_at_ms?.saturating_add((in_secs? * 1000.0).round() as i64))
            });
            Some(event(key, label, used, resets))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use flow_contracts::{CliHarnessBackend, HarnessStreamEvent, PlanWindowSample, StreamSource};

    use crate::classes::{
        antigravity::AntigravityHarness, claude::ClaudeCodeHarness, codex::CodexHarness,
        opencode::OpenCodeHarness,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn windows(events: Vec<HarnessStreamEvent>) -> Vec<PlanWindowSample> {
        (events.into_iter())
            .filter_map(|e| {
                if let HarnessStreamEvent::PlanWindow { sample } = e {
                    Some(sample)
                } else {
                    None
                }
            })
            .collect()
    }

    fn fixture(name: &str) -> Result<String, std::io::Error> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        std::fs::read_to_string(root.join(name))
    }

    fn sample(key: &str, label: &str, used: Option<f64>, resets: Option<i64>) -> PlanWindowSample {
        PlanWindowSample {
            window_key: key.to_owned(),
            label: label.to_owned(),
            used_percent: used,
            resets_at_utc_ms: resets,
        }
    }

    #[test]
    fn claude_streams_its_windows_and_a_per_token_run_none() -> TestResult {
        let claude = ClaudeCodeHarness;
        let parse = |line: &str| windows(claude.parse_stream_line(line, StreamSource::Stdout));
        // The recorded run (numbers zeroed when it was recorded): one weekly window, no time.
        let recorded = fixture("subagents/claude-first.stdout.jsonl")?;
        let seen: Vec<PlanWindowSample> = recorded.lines().flat_map(parse).collect();
        assert_eq!(
            seen.first(),
            Some(&sample("seven_day", "7 days", Some(0.0), None))
        );
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","unifiedWindows":{"five_hour":{"utilization":0.42,"resetsAt":1797916375},"seven_day":{"utilization":1.0},"opus":{"utilization":130}}}}"#;
        assert_eq!(
            parse(line),
            [
                sample("five_hour", "5 hours", Some(42.0), Some(1_797_916_375_000)),
                sample("opus", "opus", Some(100.0), None),
                sample("seven_day", "7 days", Some(100.0), None),
            ]
        );
        // A reset time in milliseconds is taken as it is, a decimal one in seconds is read.
        let ms = r#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":1797916375000}}}}"#;
        assert_eq!(
            parse(ms),
            [sample(
                "five_hour",
                "5 hours",
                Some(50.0),
                Some(1_797_916_375_000)
            )]
        );
        let decimal = r#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":1797916375.5}}}}"#;
        assert_eq!(
            parse(decimal),
            [sample(
                "five_hour",
                "5 hours",
                Some(50.0),
                Some(1_797_916_375_500)
            )]
        );
        // A run paid per token: limit information without unified windows gives none.
        let per_token = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"five_hour"}}"#;
        assert!(parse(per_token).is_empty());
        // Without unified windows: the event's own window, with its share or refused without one.
        let own = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","rateLimitType":"five_hour","utilization":0.9,"resetsAt":1797916375}}"#;
        let refused = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"seven_day"}}"#;
        assert_eq!(
            (parse(own), parse(refused)),
            (
                vec![sample(
                    "five_hour",
                    "5 hours",
                    Some(90.0),
                    Some(1_797_916_375_000)
                )],
                vec![sample("seven_day", "7 days", None, None)]
            )
        );
        Ok(())
    }

    #[test]
    fn codex_reads_its_two_windows_from_its_session_record() -> TestResult {
        let codex = CodexHarness;
        let record = fixture("subagents/codex-session-record-parent.jsonl")?;
        let seen: Vec<PlanWindowSample> = (record.lines())
            .flat_map(|line| windows(codex.parse_session_record_line(line)))
            .collect();
        assert_eq!(
            seen.get(..2),
            Some(
                &[
                    sample("5h", "5 hours", Some(0.0), Some(1_797_916_375_000)),
                    sample("weekly", "7 days", Some(0.0), Some(1_798_503_175_000)),
                ][..]
            )
        );
        // Its stdout carries none: the windows come only from the record after the fact.
        let stdout = fixture("subagents/codex-first.stdout.jsonl")?;
        let streamed = (stdout.lines())
            .flat_map(|line| windows(codex.parse_stream_line(line, StreamSource::Stdout)));
        assert_eq!(streamed.count(), 0);
        // An older record: a reset in seconds from the line's time; two slots of one length keep
        // a key each; a 30-day window reads in days.
        let older = r#"{"timestamp":"2026-12-22T00:00:00.000Z","type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":12.5,"window_minutes":43200,"resets_in_seconds":60},"secondary":{"used_percent":3,"window_minutes":43200}}}}"#;
        assert_eq!(
            windows(codex.parse_session_record_line(older)),
            [
                sample("43200m", "30 days", Some(12.5), Some(1_797_897_660_000)),
                sample("43200m_secondary", "30 days", Some(3.0), None),
            ]
        );
        Ok(())
    }

    #[test]
    fn antigravity_and_opencode_print_no_windows_before_a_limit() -> TestResult {
        let agy = fixture("subagents/agy-first.stdout.jsonl")?;
        let open = fixture("subagents/opencode-first.stdout.jsonl")?;
        let count = |backend: &dyn CliHarnessBackend, text: &str| -> usize {
            (text.lines())
                .map(|line| windows(backend.parse_stream_line(line, StreamSource::Stdout)).len())
                .sum()
        };
        assert_eq!(count(&AntigravityHarness, &agy), 0);
        assert_eq!(count(&OpenCodeHarness, &open), 0);
        Ok(())
    }
}

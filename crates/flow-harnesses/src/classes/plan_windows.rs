//! Plan windows as a CLI prints them on its own (FTR-METER), read passively: never a probe,
//! never an internal endpoint, never a guessed share. A share outside 0..100 is clamped.

use flow_contracts::{HarnessStreamEvent, PlanWindowSample};
use serde_json::{Map, Value};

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

/// Claude Code's `rate_limit_event.rate_limit_info.unifiedWindows`: one window per key
/// (`five_hour`, `seven_day`, ...), its `utilization` a share of 1 (over 1.0: a percent). A run
/// paid per token gets
/// no unified windows, so it gives none.
pub(crate) fn claude_windows(info: &Map<String, Value>) -> Vec<HarnessStreamEvent> {
    let Some(windows) = info.get("unifiedWindows").and_then(Value::as_object) else {
        return Vec::new();
    };
    (windows.iter())
        .filter_map(|(key, w)| {
            let w = w.as_object()?;
            let label = match key.as_str() {
                "five_hour" => "5 hours".to_owned(),
                "seven_day" => "7 days".to_owned(),
                other => other.replace('_', " "),
            };
            // UNCONFIRMED scale: read as a share of 1, since the recorded run is zeroed. A value
            // over 1.0 is taken as already a percent. Pin this when a recorded run with a
            // non-zero share exists (never a real CLI run for it).
            let raw = w.get("utilization").and_then(Value::as_f64);
            let scale = if raw.is_some_and(|v| v > 1.0) {
                1.0
            } else {
                100.0
            };
            let used = percent(w.get("utilization"), scale);
            Some(event(key.clone(), label, used, reset_ms(w.get("resetsAt"))))
        })
        .collect()
}

/// Codex's `rate_limits` in a `token_count` line of its session record: `primary` and
/// `secondary`, each `used_percent` (in percent), `window_minutes` and `resets_at` (seconds).
pub(crate) fn codex_windows(limits: &Map<String, Value>) -> Vec<HarnessStreamEvent> {
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|slot| {
            let w = limits.get(slot)?.as_object()?;
            let minutes = w.get("window_minutes").and_then(Value::as_u64);
            let (key, label) = match minutes {
                Some(300) => ("5h".to_owned(), "5 hours".to_owned()),
                Some(10_080) => ("weekly".to_owned(), "7 days".to_owned()),
                Some(m) => (format!("{m}m"), format!("{m} minutes")),
                None => (slot.to_owned(), slot.to_owned()),
            };
            let used = percent(w.get("used_percent"), 1.0);
            Some(event(key, label, used, reset_ms(w.get("resets_at"))))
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

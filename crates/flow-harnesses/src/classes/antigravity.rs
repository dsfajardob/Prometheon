use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine,
    HarnessCommandOutput, HarnessCommandSpec, HarnessId, HarnessReportSection, HarnessStreamEvent,
    ReportMeter, ReportTone, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    ev_conversation, impl_cli_harness_backend, parse_structured_or_text_line, push_optional_flags,
};
use crate::parser::{
    error_events, first_non_empty_str, map_usage_fields, parse_generic_json_events,
};

/// Concrete `CliHarnessBackend` implementation for Antigravity (`agy`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AntigravityHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for AntigravityHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("Antigravity")
        }

        fn class_name(&self) -> &'static str {
            "AntigravityHarness"
        }

        fn display_name(&self) -> &'static str {
            "Antigravity"
        }

        fn binary_name(&self) -> &'static str {
            "agy"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "nano-banana".to_owned(),
                "worktree-aware".to_owned(),
                "subagents".to_owned(),
            ]
        }

        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                structured_stream: true,
                system_prompt: true,
                plan_windows: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec![
                "--print".to_owned(),
                "--output-format".to_owned(),
                "json".to_owned(),
            ];
            push_optional_flags(&mut args, invocation, "--effort", "--system-prompt");
            args.push(invocation.prompt.clone());

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_antigravity_json)
        }

        fn output_parsers(&self) -> &'static [&'static str] {
            &["usage"]
        }

        fn parse_command_output(
            &self,
            spec: &HarnessCommandSpec,
            output: &HarnessCommandOutput,
        ) -> Vec<HarnessReportSection> {
            if output.timed_out
                || output.exit_code.is_some_and(|code| code != 0)
                || spec.output_parser.as_deref() != Some("usage")
            {
                return Vec::new();
            }
            parse_antigravity_usage(&output.stdout)
        }
    }
}

fn parse_antigravity_usage(stdout: &str) -> Vec<HarnessReportSection> {
    let mut meters = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Some(meter) = parse_usage_meter_line(line) else {
            return Vec::new();
        };
        meters.push(meter);
    }
    if meters.is_empty() {
        Vec::new()
    } else {
        vec![HarnessReportSection::Meters {
            title: "Usage".to_owned(),
            meters,
        }]
    }
}

fn strip_ascii_case_suffix<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    let split_at = value.len().checked_sub(suffix.len())?;
    let (head, tail) = value.split_at(split_at);
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

fn parse_usage_meter_line(line: &str) -> Option<ReportMeter> {
    let cols: Vec<&str> = line.split('\t').collect();
    if cols.len() != 3 && cols.len() != 4 {
        return None;
    }
    let group = cols.first()?.trim();
    let window = cols.get(1)?.trim();
    if group.is_empty() || window.is_empty() {
        return None;
    }
    let pct_num: u8 = cols.get(2)?.trim().strip_suffix('%')?.parse().ok()?;
    if pct_num > 100 {
        return None;
    }

    let (label, used_percent, base_note) =
        if let Some(window_base) = strip_ascii_case_suffix(window, " Remaining") {
            (
                format!("{group} · {}", window_base.trim()),
                100_u8.saturating_sub(pct_num),
                Some(format!("{pct_num}% remaining")),
            )
        } else {
            (format!("{group} · {window}"), pct_num, None)
        };

    let reset_raw = cols.get(3).map(|s| s.trim()).unwrap_or("");
    let (resets_at_utc_ms, note) = if reset_raw.is_empty() {
        (None, base_note)
    } else if let Some(ms) = parse_rfc3339_utc_ms(reset_raw) {
        (Some(ms), base_note)
    } else {
        let combined = match base_note {
            Some(prefix) => format!("{prefix} · {reset_raw}"),
            None => reset_raw.to_owned(),
        };
        (None, Some(combined))
    };

    let tone = if used_percent >= 95 {
        ReportTone::Critical
    } else if used_percent >= 85 {
        ReportTone::Warning
    } else {
        ReportTone::Good
    };

    Some(ReportMeter {
        label,
        used_percent,
        resets_at_utc_ms,
        note,
        tone,
    })
}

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

fn parse_rfc3339_utc_ms(raw: &str) -> Option<i64> {
    let body = raw
        .strip_suffix('Z')
        .or_else(|| raw.strip_suffix('z'))?;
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
    let total_secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second))?;
    total_secs.checked_mul(1_000)?.checked_add(frac_ms)
}

fn parse_antigravity_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    if map.contains_key("type")
        || (!map.contains_key("status")
            && !map.contains_key("response")
            && !map.contains_key("conversation_id"))
    {
        return parse_generic_json_events(map, trimmed, source);
    }

    let mut events = ev_conversation(first_non_empty_str(map, &["conversation_id"]));
    if let Some(u) = map.get("usage").and_then(Value::as_object) {
        events.extend(map_usage_fields(
            u,
            UsageScope::Total,
            ("input_tokens", "output_tokens"),
            u.get("cache_read_tokens").and_then(Value::as_u64),
            u.get("thinking_tokens").and_then(Value::as_u64),
            None,
        ));
    }

    if map
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| status != "SUCCESS")
    {
        events.extend(error_events(map, trimmed));
    } else if source == StreamSource::Stdout {
        let text = map
            .get("response")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        events.push(HarnessStreamEvent::Result {
            text,
            json: Some(Value::Object(map.clone())),
        });
    }
    events
}

#[cfg(test)]
mod tests {
    use flow_contracts::{ConversationMode, McpServerSpec};

    use super::*;
    use crate::classes::legacy_invocation;

    #[test]
    fn antigravity_capabilities_match_behavior() {
        let h = AntigravityHarness;
        let caps = h.harness_capabilities();
        let base = legacy_invocation("", None, "", "task");
        let cmd = h.build_invocation(&base);
        let sys = h.build_invocation(&legacy_invocation("", None, "rules", "task"));
        let evs: Vec<_> = include_str!("../../../../tests/fixtures/streams/agy.jsonl")
            .lines()
            .flat_map(|l| h.parse_stream_line(l, StreamSource::Stdout))
            .collect();
        let resume = h.build_invocation(&AgentInvocation {
            conversation: ConversationMode::Resume { conversation_id: "c1".into() },
            ..base.clone()
        });
        let fork = h.build_invocation(&AgentInvocation {
            conversation: ConversationMode::Fork { conversation_id: "c1".into() },
            ..base.clone()
        });
        let mcp = h.build_invocation(&AgentInvocation {
            mcp_servers: vec![McpServerSpec {
                name: "s".into(),
                command: "c".into(),
                args: Vec::new(),
                env_names: Vec::new(),
            }],
            ..base
        });
        let usage_spec = HarnessCommandSpec {
            command: "/usage".into(),
            label: String::new(),
            description: String::new(),
            cli_args_preview: String::new(),
            args: Some(vec!["usage".into()]),
            output_parser: Some("usage".into()),
        };
        let usage_out = HarnessCommandOutput {
            exit_code: Some(0),
            timed_out: false,
            stdout: include_str!("../../../../tests/fixtures/command-output/agy-usage.txt").into(),
            stderr: String::new(),
        };

        let has_json = cmd.args.windows(2).any(|w| w == ["--output-format", "json"])
            && evs.iter().any(|e| matches!(e, HarnessStreamEvent::Result { .. }));
        let has_sys = sys.args.windows(2).any(|w| w == ["--system-prompt", "rules"])
            && sys.args.iter().any(|a| a == "task");
        let has_reason = evs.iter().any(|e| matches!(e, HarnessStreamEvent::Reasoning { .. }));
        let has_asset = evs.iter().any(|e| matches!(e, HarnessStreamEvent::Asset { .. }));
        let has_meters = h.output_parsers().contains(&"usage")
            && h.parse_command_output(&usage_spec, &usage_out).iter().any(|s| {
                matches!(s, HarnessReportSection::Meters { meters, .. } if !meters.is_empty())
            });

        let checks = [
            ("structured_stream", caps.structured_stream, has_json),
            ("system_prompt", caps.system_prompt, has_sys),
            ("resume", caps.resume, resume != cmd),
            ("fork", caps.fork, fork != cmd),
            ("reasoning_stream", caps.reasoning_stream, has_reason),
            ("mcp", caps.mcp, mcp != cmd),
            ("sub_agents", caps.sub_agents, false),
            ("plan_windows", caps.plan_windows, has_meters),
            ("list_models", caps.list_models, h.output_parsers().iter().any(|p| p.contains("model"))),
            ("asset_generation", caps.asset_generation, has_asset),
        ];
        for (flag, declared, justified) in checks {
            assert_eq!(declared, justified, "AntigravityHarness.{flag}");
        }
    }
}

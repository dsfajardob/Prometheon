use std::path::{Path, PathBuf};

use flow_contracts::{
    AgentInvocation, AssetKind, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine,
    HarnessCommandOutput, HarnessCommandSpec, HarnessId, HarnessReportSection, HarnessStreamEvent,
    ReportMeter, ReportTone, StreamSource, SubAgentStart, SubAgentStreamEvent,
    TelemetryReportingState, UsageScope, live_line,
};
use serde_json::{Map, Value};

use super::{
    build_usage_event, combine_system_and_task, ev_conversation, ev_reasoning, ev_session_started,
    ev_text, ev_unknown_event, finalize_result_events, impl_cli_harness_backend,
    parse_structured_or_text_line, push_optional_flags,
};
use crate::parser::{error_events, first_non_empty_str, parse_generic_json_events};

/// Concrete `CliHarnessBackend` implementation for Antigravity (`agy`).
///
/// Read-only folders (`read_only_dirs`) are not passed: `agy --help` shows no write-deny form at the
/// checked version, so the class does not advertise read-only folders. Even with one, a shell tool
/// could still write there.
///
/// Clean runs: no switch is passed. `agy --help` (1.6.4) shows none that keeps the CLI's memory,
/// the user's own settings or instruction files out of a run, so they may all reach it; its
/// `--disable-slash-commands` (skill expansion off) is not passed yet. See
/// `docs/cli-isolation-limits.md`.
///
/// An agent run asks for `--output-format stream-json`, which `agy --help` lists at the checked
/// version (1.6.4): it prints the run's steps, its sub-agents among them, and ends with the
/// object `--output-format json` prints alone (`tests/fixtures/subagents/README.md`). The class
/// offers no sub-agent switch (`sub_agents` stays false in [`HarnessCapabilities`]): agy starts
/// sub-agents with its `invoke_subagent` tool and the class knows no flag of 1.6.4 that takes
/// that tool away, so a run asks it nothing about them. Image generation is built into agy's
/// tools (`image-generator` / `generate_image`) with no extra CLI flag in `agy 1.6.4 --help`;
/// generated image paths are reported as `file:///` links in the final `result.response`
/// (`tests/fixtures/streams/agy.jsonl`).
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
            // `system_prompt` stays false: `agy` has no `--system-prompt` flag, so
            // `build_invocation` folds it into `--prompt=...`.
            HarnessCapabilities {
                structured_stream: true,
                plan_windows: true,
                asset_generation: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["--output-format".to_owned(), "stream-json".to_owned()];
            push_optional_flags(&mut args, invocation, Some("--effort"), None);
            // `agy 1.6.4 --help` lists no `--allowed-tools` flag, so `invocation.permissions` is
            // not forwarded as a CLI option.
            // `agy --help` documents `--prompt` as an alias for `--print`, which takes the prompt
            // string as its flag value; `--flag=value` prevents dash-prefixed prompts from being
            // parsed as options.
            let combined_prompt =
                combine_system_and_task(&invocation.system_prompt, &invocation.prompt);
            args.push(format!("--prompt={combined_prompt}"));

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_antigravity_json)
        }

        /// The tokens come once, as the last `result` line's total. In the recording it is the
        /// sum of the run's `agent_response` steps, every count of it; the `usage` of those steps
        /// is not read, so no token counts before the end or twice.
        fn live_usage_reporting(&self) -> TelemetryReportingState {
            TelemetryReportingState::NotReportedUntilEnd
        }

        fn reports_sub_agents(&self) -> bool {
            true
        }

        fn parse_sub_agent_line(&self, line: &str, _source: StreamSource) -> Vec<SubAgentStreamEvent> {
            let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line.trim()) else {
                return Vec::new();
            };
            antigravity_sub_agent_event(&map).into_iter().collect()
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
    let mut families: Vec<(String, Vec<ReportMeter>)> = Vec::new();
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Some((family, meter)) = parse_usage_meter_line(line) else {
            return Vec::new();
        };
        if let Some((_, meters)) = families.iter_mut().find(|(title, _)| title == &family) {
            meters.push(meter);
        } else {
            families.push((family, vec![meter]));
        }
    }
    families
        .into_iter()
        .map(|(title, meters)| HarnessReportSection::Meters { title, meters })
        .collect()
}

fn strip_ascii_case_suffix<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    let split_at = value.len().checked_sub(suffix.len())?;
    let (head, tail) = value.split_at(split_at);
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

fn parse_usage_meter_line(line: &str) -> Option<(String, ReportMeter)> {
    let cols: Vec<&str> = line.split('\t').collect();
    if cols.len() != 3 && cols.len() != 4 {
        return None;
    }
    let family = cols.first()?.trim();
    let window = cols.get(1)?.trim();
    if family.is_empty() || window.is_empty() {
        return None;
    }
    let pct_num: u8 = cols.get(2)?.trim().strip_suffix('%')?.parse().ok()?;
    if pct_num > 100 {
        return None;
    }

    let (label, used_percent) =
        if let Some(window_base) = strip_ascii_case_suffix(window, " Remaining") {
            (window_base.trim(), 100_u8.saturating_sub(pct_num))
        } else {
            (window, pct_num)
        };

    let reset_raw = cols.get(3).map_or("", |s| s.trim());
    let (resets_at_utc_ms, note) = if reset_raw.is_empty() {
        (None, None)
    } else if let Some(ms) = parse_rfc3339_utc_ms(reset_raw) {
        (Some(ms), None)
    } else {
        (None, Some(reset_raw.to_owned()))
    };

    let tone = if used_percent >= 95 {
        ReportTone::Critical
    } else if used_percent >= 85 {
        ReportTone::Warning
    } else {
        ReportTone::Good
    };

    Some((
        family.to_owned(),
        ReportMeter {
            label: label.to_owned(),
            used_percent,
            resets_at_utc_ms,
            note,
            tone,
        },
    ))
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

pub(super) fn parse_rfc3339_utc_ms(raw: &str) -> Option<i64> {
    let body = raw.strip_suffix('Z').or_else(|| raw.strip_suffix('z'))?;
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

fn antigravity_usage_from_obj(
    u: &Map<String, Value>,
    model: Option<String>,
) -> Option<HarnessStreamEvent> {
    let cache_write = u
        .get("cache_write_tokens")
        .or_else(|| u.get("cache_creation_input_tokens"))
        .and_then(Value::as_u64);
    let cache_read = u
        .get("cache_read_tokens")
        .or_else(|| u.get("cached_input_tokens"))
        .and_then(Value::as_u64);
    let reasoning = u
        .get("thinking_tokens")
        .or_else(|| u.get("reasoning_tokens"))
        .and_then(Value::as_u64);
    build_usage_event(
        u.get("input_tokens").and_then(Value::as_u64),
        u.get("output_tokens").and_then(Value::as_u64),
        cache_write,
        cache_read,
        reasoning,
        u.get("cost_usd").and_then(Value::as_f64),
        model,
        UsageScope::Total,
    )
}

fn parse_antigravity_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    if let Some(kind) = map.get("type").and_then(Value::as_str) {
        return match kind {
            "init" | "session_start" | "session.started" | "system" => {
                if let Some(id) = first_non_empty_str(map, &["session_id", "conversation_id"]) {
                    ev_session_started(Some(id), first_non_empty_str(map, &["model"]))
                } else if kind == "system" {
                    vec![HarnessStreamEvent::LogLine {
                        line: trimmed.to_owned(),
                        source: Some(source),
                    }]
                } else {
                    ev_unknown_event(kind, trimmed)
                }
            }
            "text" => ev_text(first_non_empty_str(map, &["text", "response"])),
            "reasoning" | "thinking" => {
                ev_reasoning(first_non_empty_str(map, &["text", "thinking"]))
            }
            "result" => {
                let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
                let usage = map
                    .get("usage")
                    .and_then(Value::as_object)
                    .and_then(|u| antigravity_usage_from_obj(u, model));
                let is_error = map.get("is_error").and_then(Value::as_bool) == Some(true)
                    || map
                        .get("status")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s == "FAILED");
                finalize_result_events(map, trimmed, source, usage, is_error)
            }
            "usage" | "quota" | "error" => parse_generic_json_events(map, trimmed, source),
            other => ev_unknown_event(other, trimmed),
        };
    }
    if let Some(kind) = map.get("event").and_then(Value::as_str) {
        return parse_antigravity_stream_line(kind, map, trimmed, source);
    }
    parse_antigravity_object(map, trimmed, source)
}

/// One line of `--output-format stream-json` (1.6.4). `init` names the conversation. `result`
/// holds the object `--output-format json` prints alone, with the same keys, and is read as that
/// object. A `step_update` gives the run nothing: the `usage` of an `agent_response` step is
/// inside the result's total, its `text_delta` pieces make the result's `response`, and a
/// sub-agent's step is read by [`antigravity_sub_agent_event`].
fn parse_antigravity_stream_line(
    kind: &str,
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match kind {
        "init" => ev_session_started(first_non_empty_str(map, &["conversation_id"]), None),
        "step_update" => Vec::new(),
        "result" => match map.get("result").and_then(Value::as_object) {
            Some(result) => parse_antigravity_object(result, trimmed, source),
            None => ev_unknown_event(kind, trimmed),
        },
        other => ev_unknown_event(other, trimmed),
    }
}

/// The run's answer, usage and status: the one object `--output-format json` prints when the
/// run ends, or the `result` of the stream's last line.
fn parse_antigravity_object(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    if !map.contains_key("status")
        && !map.contains_key("response")
        && !map.contains_key("conversation_id")
    {
        return parse_generic_json_events(map, trimmed, source);
    }

    if map
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| matches!(status, "STARTED" | "INIT"))
    {
        return ev_session_started(
            first_non_empty_str(map, &["conversation_id", "session_id"]),
            first_non_empty_str(map, &["model"]),
        );
    }

    let mut events = ev_conversation(first_non_empty_str(map, &["conversation_id"]));
    let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
    if let Some(u) = map.get("usage").and_then(Value::as_object) {
        events.extend(antigravity_usage_from_obj(u, model));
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
        for path in extract_image_file_uri_paths(&text) {
            events.push(HarnessStreamEvent::Asset {
                path,
                kind: Some(AssetKind::Image),
            });
        }
        let json = Some(Value::Object(map.clone()));
        events.push(HarnessStreamEvent::Result {
            text: text.clone(),
            json: json.clone(),
        });
        events.push(HarnessStreamEvent::Final { text, json });
    }
    events
}

fn is_image_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "avif" | "bmp" | "heic" | "heif"
    )
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes.get(idx) == Some(&b'%')
            && let (Some(&hi), Some(&lo)) = (bytes.get(idx + 1), bytes.get(idx + 2))
            && let (Some(h), Some(l)) = (hex_nibble(hi), hex_nibble(lo))
        {
            out.push((h << 4) | l);
            idx += 3;
            continue;
        }
        if let Some(&b) = bytes.get(idx) {
            out.push(b);
        }
        idx += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

fn decode_file_uri_path(raw_uri: &str) -> Option<PathBuf> {
    let after_scheme = raw_uri.strip_prefix("file://")?;
    if !after_scheme.starts_with('/') {
        return None;
    }
    let without_frag = after_scheme
        .split_once('#')
        .map_or(after_scheme, |(head, _)| head);
    let without_query = without_frag
        .split_once('?')
        .map_or(without_frag, |(head, _)| head);
    let trimmed = without_query.trim_end_matches(['.', ',', ';', ':']);
    let decoded = percent_decode(trimmed);
    let normalized = match decoded.as_bytes() {
        [b'/', drive, b':', b'/', ..] if drive.is_ascii_alphabetic() => {
            decoded.get(1..).unwrap_or(&decoded)
        }
        _ => decoded.as_str(),
    };
    let path = Path::new(normalized);
    let ext = path.extension().and_then(|e| e.to_str())?;
    is_image_extension(ext).then(|| path.to_path_buf())
}

/// Pure extractor for local `file:///` image links reported in `agy`'s `result.response`
/// (`tests/fixtures/streams/agy.jsonl`), deduplicated in first-seen order.
fn extract_image_file_uri_paths(text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut rest = text;
    while let Some(pos) = rest.find("file:///") {
        let candidate = rest.get(pos..).unwrap_or_default();
        let end = candidate
            .find(|ch: char| ch.is_whitespace() || matches!(ch, ')' | ']' | '>' | '"' | '\'' | '`'))
            .unwrap_or(candidate.len());
        let uri = candidate.get(..end).unwrap_or_default();
        if let Some(path) = decode_file_uri_path(uri)
            && !paths.contains(&path)
        {
            paths.push(path);
        }
        let advance = pos.saturating_add(end.max(1));
        rest = rest.get(advance..).unwrap_or_default();
    }
    paths
}

/// What one line says about a sub-agent, as 1.6.1 prints it with `--output-format stream-json`
/// (`tests/fixtures/subagents/agy-first.stdout.jsonl`). A `step_update` of `step_type`
/// `subagent` (an `invoke_subagent` call) is one sub-agent, known by its `step_index` in the
/// run's `conversation_id`. `ACTIVE` starts it with the `type_name`, `role` and `initial_prompt`
/// of its `subagent_info.subagents` entry (read only when there is exactly one). Nothing ends
/// it: the step's `DONE` (0.97 s and 0.75 s in the recording, while the run went on) is the
/// return of the call that started it, not the end of its work, which the stream never states;
/// the fold closes it when the run ends. It works in a conversation of its own whose steps the
/// stream does not print, so nothing of its activity and none of its tokens are known here.
fn antigravity_sub_agent_event(map: &Map<String, Value>) -> Option<SubAgentStreamEvent> {
    if map.get("event").and_then(Value::as_str) != Some("step_update") {
        return None;
    }
    let step = map.get("step_update")?.as_object()?;
    let field = |key: &str| step.get(key).and_then(Value::as_str);
    if field("step_type") != Some("subagent") || field("state") != Some("ACTIVE") {
        return None;
    }
    let cli_ref = live_line(&format!(
        "{}#{}",
        first_non_empty_str(step, &["conversation_id"])?,
        step.get("step_index")?.as_u64()?
    ));
    let only = step
        .get("subagent_info")
        .and_then(|info| info.get("subagents"))
        .and_then(Value::as_array)
        .and_then(|list| match list.as_slice() {
            [only] => only.as_object(),
            _ => None,
        });
    let text = |key: &str| only.and_then(|entry| first_non_empty_str(entry, &[key]));
    Some(SubAgentStreamEvent::Started(SubAgentStart {
        cli_ref,
        kind: text("type_name").map(live_line),
        name: text("role").map(live_line),
        prompt: text("initial_prompt").map(str::to_owned),
        ..SubAgentStart::default()
    }))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flow_contracts::{
        AgentInvocation, AssetKind, CliHarnessBackend, ConversationMode, EffortId,
        HarnessCommandSpec, HarnessStreamEvent, StreamSource, TokenUsage, ToolPermissions,
        UsageScope,
    };

    use super::AntigravityHarness;
    use crate::classes::tests::assert_caps_match;

    #[test]
    fn antigravity_invocation_only_emits_confirmed_flags_without_allowed_tools() {
        let invocation = AgentInvocation {
            model: Some("gemini-4-neon".to_owned()),
            effort: Some(EffortId::new("high")),
            system_prompt: "sys".to_owned(),
            prompt: "-dash".to_owned(),
            conversation: ConversationMode::Fresh,
            permissions: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: true,
                library_item_ids: Vec::new(),
            },
            working_dir: PathBuf::from("."),
            extra_dirs: Vec::new(),
            read_only_dirs: None,
            mcp_servers: Vec::new(),
            scratch_dir: PathBuf::from("scratch"),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            sub_agents: None,
        };
        let cmd = AntigravityHarness.build_invocation(&invocation);
        assert_eq!(cmd.program, "agy");
        assert!(
            !cmd.args.iter().any(|arg| arg.contains("allowed-tools")),
            "unexpected --allowed-tools flag in {:?}",
            cmd.args
        );
        assert_eq!(
            cmd.args,
            vec![
                "--output-format",
                "stream-json",
                "--model",
                "gemini-4-neon",
                "--effort",
                "high",
                "--prompt=sys\n\n-dash",
            ]
        );
        // Only the agent run changed: a command runs as its definition says, and there is
        // still no sign-in probe.
        let usage = HarnessCommandSpec {
            command: "/usage".to_owned(),
            label: String::new(),
            description: String::new(),
            cli_args_preview: String::new(),
            args: Some(vec!["usage".to_owned()]),
            output_parser: Some("usage".to_owned()),
        };
        let run = AntigravityHarness.command_invocation(&usage, &[]);
        assert_eq!(
            run.map(|c| (c.program, c.args)),
            Some(("agy".to_owned(), vec!["usage".to_owned()]))
        );
        assert!(AntigravityHarness.login_probe().is_none());
    }

    #[test]
    fn antigravity_capabilities_match_behavior() {
        assert_caps_match(
            &AntigravityHarness,
            include_str!("../../../../tests/fixtures/streams/agy.jsonl"),
            &[(
                "usage",
                include_str!("../../../../tests/fixtures/command-output/agy-usage.txt"),
            )],
        );
    }

    #[test]
    fn antigravity_stream_parser_handles_start_usage_unknown_and_terminal_exclusivity() {
        let init = AntigravityHarness.parse_stream_line(
            r#"{"type":"session_start","session_id":"ses_agy_1","model":"gemini-4-carbon"}"#,
            StreamSource::Stdout,
        );
        assert!(init.contains(&HarnessStreamEvent::SessionStarted {
            session_id: "ses_agy_1".to_owned(),
            model: Some("gemini-4-carbon".to_owned()),
            billing: None,
        }));

        let ok = AntigravityHarness.parse_stream_line(
            r#"{"conversation_id":"ses_agy_1","status":"SUCCESS","response":"ok","usage":{"input_tokens":100,"cache_write_tokens":25,"cache_read_tokens":40,"output_tokens":50,"thinking_tokens":10}}"#,
            StreamSource::Stdout,
        );
        assert!(ok.contains(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 125,
                output_tokens: 50,
            },
            scope: UsageScope::Total,
            model: None,
            cache_write_tokens: Some(25),
            cached_input_tokens: Some(40),
            reasoning_tokens: Some(10),
            cost_usd: None,
            not_reported: None,
        }));
        assert!(
            ok.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { text, .. } if text == "ok"))
        );
        assert!(
            !ok.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );

        let err = AntigravityHarness.parse_stream_line(
            r#"{"conversation_id":"ses_agy_1","status":"FAILED","response":"crashed"}"#,
            StreamSource::Stdout,
        );
        assert!(
            err.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );
        assert!(
            !err.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { .. }))
        );

        let unknown = AntigravityHarness
            .parse_stream_line(r#"{"type":"agy_custom_ping"}"#, StreamSource::Stdout);
        assert_eq!(
            unknown,
            vec![HarnessStreamEvent::UnknownEvent {
                kind: "agy_custom_ping".to_owned(),
                raw: Some(r#"{"type":"agy_custom_ping"}"#.to_owned()),
            }]
        );
    }

    #[test]
    fn recorded_picture_run_emits_asset_events_and_filters_non_image_links() {
        assert!(AntigravityHarness.harness_capabilities().asset_generation);

        let recorded = include_str!("../../../../tests/fixtures/streams/agy.jsonl");
        let events: Vec<HarnessStreamEvent> = recorded
            .lines()
            .flat_map(|line| AntigravityHarness.parse_stream_line(line, StreamSource::Stdout))
            .collect();
        assert!(
            !events.iter().any(|ev| matches!(
                ev,
                HarnessStreamEvent::Unknown { .. } | HarnessStreamEvent::UnknownEvent { .. }
            )),
            "unexpected unknown event in recorded agy fixture"
        );
        let assets: Vec<(&std::path::Path, Option<AssetKind>)> = events
            .iter()
            .filter_map(|ev| {
                if let HarnessStreamEvent::Asset { path, kind } = ev {
                    Some((path.as_path(), *kind))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            assets,
            vec![
                (
                    std::path::Path::new(
                        "/Users/user/.gemini/antigravity-cli/brain/ses_agy_rec_01/green_leaf_icon_64.png"
                    ),
                    Some(AssetKind::Image),
                ),
                (
                    std::path::Path::new(
                        "/Users/user/.gemini/antigravity-cli/brain/ses_agy_rec_01/green_leaf_icon_64_1798170054032.jpg"
                    ),
                    Some(AssetKind::Image),
                ),
            ]
        );

        let cases: &[(&str, &[&str])] = &[
            (
                r#"{"conversation_id":"c1","status":"SUCCESS","response":"See [code](file:///work/main.rs#L1) and [pic](file:///work/my%20leaf.PNG?v=1) and [pic](file:///work/my%20leaf.PNG)."}"#,
                &["/work/my leaf.PNG"],
            ),
            (
                r#"{"conversation_id":"c1","status":"SUCCESS","response":"[win](file:///C:/art/icon.webp) and file://remote.host/ignore.png"}"#,
                &["C:/art/icon.webp"],
            ),
            (
                r#"{"conversation_id":"c1","status":"FAILED","response":"[pic](file:///work/fail.png)"}"#,
                &[],
            ),
        ];
        for (line, expected_paths) in cases {
            let got: Vec<PathBuf> = AntigravityHarness
                .parse_stream_line(line, StreamSource::Stdout)
                .into_iter()
                .filter_map(|ev| {
                    if let HarnessStreamEvent::Asset {
                        path,
                        kind: Some(AssetKind::Image),
                    } = ev
                    {
                        Some(path)
                    } else {
                        None
                    }
                })
                .collect();
            let expected: Vec<PathBuf> = expected_paths.iter().map(PathBuf::from).collect();
            assert_eq!(got, expected, "line: {line}");
        }
    }
}

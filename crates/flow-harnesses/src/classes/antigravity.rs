use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentInvocation, AssetKind, CliHarnessBackend, DiscoveredModels, HarnessCapabilities,
    HarnessCommandLine, HarnessCommandOutput, HarnessCommandSpec, HarnessId, HarnessModelDef,
    HarnessReportSection, HarnessStreamEvent, PlanWindowSample, ReportMeter, ReportTone,
    StreamSource, SubAgentStart, SubAgentStreamEvent, TelemetryReportingState, UsageScope,
    live_line,
};
use serde_json::{Map, Value};

use super::{
    UsageFields, build_usage_event, combine_system_and_task, ev_conversation, ev_init_or_system,
    ev_reasoning, ev_result_and_final, ev_session_started, ev_text, ev_unknown_event,
    finalize_result_events, first_f64, first_u64, impl_cli_harness_backend, is_safe_model_id,
    models_table_section, parse_structured_or_text_line, parse_sub_agent_object,
    push_optional_flags,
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
                list_models: true,
                asset_generation: true,
                ..HarnessCapabilities::default()
            }
        }

        /// agy's terminal sandbox cannot run git in a run's worktree (`AGY_GIT_NOTE`), so the
        /// app commits the work of its code agents when they hand it in.
        fn commits_own_work(&self) -> bool {
            false
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["--output-format".to_owned(), "stream-json".to_owned()];
            push_optional_flags(&mut args, invocation, Some("--effort"), None);
            // `agy 1.6.7 --help` lists no `--allowed-tools` flag, so `invocation.permissions` is
            // not forwarded as a CLI option, and no `--settings` is passed (`AGY_GIT_NOTE`).
            // `agy --help` documents `--prompt` as an alias for `--print`, which takes the prompt
            // string as its flag value; `--flag=value` prevents dash-prefixed prompts from being
            // parsed as options.
            let combined_prompt =
                combine_system_and_task(&invocation.system_prompt, &invocation.prompt);
            args.push(format!("--prompt={AGY_GIT_NOTE}\n\n{combined_prompt}"));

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

        /// Asked in words to use its `invoke_subagent` tool, the one its sub-agents page names
        /// and the recording shows (1.6.1). Its `/swarm` is not used: no headless run of it was
        /// recorded. The page says sub-agents "run in the background" and not that the run waits
        /// for them, so the line asks it to.
        fn multi_agent_way(&self) -> Option<flow_contracts::MultiAgentWay> {
            Some(flow_contracts::MultiAgentWay {
                prompt_line: "Split this task into independent parts and hand each to its own \
                    subagent with your invoke_subagent tool, then wait for all of them and \
                    combine their results."
                    .to_owned(),
                quota_heavy: false,
            })
        }

        fn parse_sub_agent_line(&self, line: &str, _source: StreamSource) -> Vec<SubAgentStreamEvent> {
            parse_sub_agent_object(line, |map| {
                antigravity_sub_agent_event(map).into_iter().collect()
            })
        }

        fn output_parsers(&self) -> &'static [&'static str] {
            &["usage", "models"]
        }

        fn parse_command_output(
            &self,
            spec: &HarnessCommandSpec,
            output: &HarnessCommandOutput,
        ) -> Vec<HarnessReportSection> {
            if output.timed_out || output.exit_code.is_some_and(|code| code != 0) {
                return Vec::new();
            }
            match spec.output_parser.as_deref() {
                Some("usage") => parse_antigravity_usage(&output.stdout),
                Some("models") => models_table_section(&parse_antigravity_models(&output.stdout)),
                Some(_) | None => Vec::new(),
            }
        }

        fn models_probe(&self) -> Option<HarnessCommandLine> {
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: vec!["models".to_owned()],
                ..HarnessCommandLine::default()
            })
        }

        fn parse_models_probe(&self, output: &HarnessCommandOutput) -> DiscoveredModels {
            if output.timed_out || output.exit_code != Some(0) {
                return DiscoveredModels::default();
            }
            DiscoveredModels {
                models: parse_antigravity_models(&output.stdout),
                default_model: None,
            }
        }

        fn quota_probe(&self) -> Option<HarnessCommandLine> {
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: vec!["usage".to_owned(), "--json".to_owned()],
                ..HarnessCommandLine::default()
            })
        }

        fn parse_quota_probe(&self, output: &HarnessCommandOutput) -> Vec<PlanWindowSample> {
            if output.timed_out || output.exit_code != Some(0) {
                return Vec::new();
            }
            parse_antigravity_quota_windows(&output.stdout)
        }
    }
}

/// The line every agy prompt starts with, before the agent's own words (FINDINGS #27).
///
/// A run works in a Git worktree whose `.git` file points into the repository's `.git` folder,
/// outside the run's folder. agy's terminal sandbox does not mount that folder, so git fails
/// there ("not a git repository"); agy asks before its own `read_file` of `.git`, and a run in
/// the background cannot ask, so the refusal ended the run with no answer. Allow rules for both
/// work, but only through `--settings`, whose `permissions` key replaces the user's own allow,
/// ask and deny rules for the session (agy 1.6.7, `AGY-PROBE.md` of night-20261230), and no
/// other settings key adds rules or sandbox folders. So the brief says it instead, and the app
/// keeps that promise: a code agent's work is committed when it hands it in
/// (`commits_own_work`), so an instruction below that asks it to commit is already met.
const AGY_GIT_NOTE: &str = "This folder's Git history is managed by the app: do not run git or \
                            open `.git`, even where the instructions below ask you to commit; \
                            just edit the files, and the app commits your changes when you finish.";

/// What a CLI class puts in front of every prompt it sends, by the CLI's id: agy's
/// [`AGY_GIT_NOTE`], nothing for any other CLI. The class adds the bytes itself
/// (`build_invocation`); the daemon records them as the prompt's first part, so a run's record
/// holds the prompt the CLI got.
#[must_use]
pub fn sent_before_prompt(harness_id: &HarnessId) -> Option<&'static str> {
    (*harness_id == AntigravityHarness.harness_id()).then_some(AGY_GIT_NOTE)
}

/// The tools agy refused (`denied_actions`, by `action`, first seen first), as a result lists
/// them when a headless run needed a permission it could not ask for.
fn denied_actions(map: &Map<String, Value>) -> Vec<&str> {
    let mut actions: Vec<&str> = Vec::new();
    let listed = map.get("denied_actions").and_then(Value::as_array);
    for entry in listed.into_iter().flatten() {
        let name = entry
            .get("action")
            .and_then(Value::as_str)
            .or_else(|| entry.as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty());
        if let Some(name) = name
            && !actions.contains(&name)
        {
            actions.push(name);
        }
    }
    actions
}

fn parse_antigravity_models(stdout: &str) -> Vec<HarnessModelDef> {
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        // `agy models` prints `<id>\t<Display Name>` on stdout (spinner goes to stderr).
        let (id, label) = if let Some((id, label)) = line.split_once('\t') {
            (id.trim(), label.trim())
        } else if let Some((id, label)) = line.split_once("  ") {
            (id.trim(), label.trim())
        } else {
            continue;
        };
        if !is_safe_model_id(id) || !seen.insert(id.to_owned()) {
            continue;
        }
        let label = if label.is_empty() { id } else { label };
        models.push(HarnessModelDef {
            id: id.to_owned(),
            label: label.to_owned(),
            efforts: Vec::new(),
            default_effort: None,
            price_per_mtok: None,
            supports_vision: None,
            local: None,
            tokenizer: None,
        });
    }
    models
}

fn short_agy_group_name(group: &str) -> &str {
    match group.trim() {
        "Gemini Models" => "Gemini",
        "Claude and GPT models" => "Claude & GPT",
        other => other,
    }
}

fn short_agy_window_span(window: &str, name: &str) -> String {
    match window.trim() {
        "5h" => "5 hours".to_owned(),
        "weekly" => "7 days".to_owned(),
        _ => strip_ascii_case_suffix(name.trim(), " Remaining")
            .map_or_else(|| name.trim().to_owned(), |s| s.trim().to_owned()),
    }
}

fn parse_antigravity_usage_json(stdout: &str) -> Option<Vec<HarnessReportSection>> {
    let Value::Object(root) = serde_json::from_str::<Value>(stdout.trim()).ok()? else {
        return None;
    };
    if let Some(groups) = root
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .and_then(Value::as_array)
    {
        let mut sections = Vec::new();
        for group in groups.iter().filter_map(Value::as_object) {
            let title = group
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Quota")
                .to_owned();
            let mut meters = Vec::new();
            if let Some(buckets) = group.get("buckets").and_then(Value::as_array) {
                for bucket in buckets.iter().filter_map(Value::as_object) {
                    let Some(rem) = bucket.get("remaining_fraction").and_then(Value::as_f64) else {
                        continue;
                    };
                    if !rem.is_finite() {
                        continue;
                    }
                    let used = ((1.0 - rem) * 100.0).round().clamp(0.0, 100.0) as u8;
                    let raw_name = bucket
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("Limit");
                    let label = strip_ascii_case_suffix(raw_name.trim(), " Remaining")
                        .map_or_else(|| raw_name.trim().to_owned(), |s| s.trim().to_owned());
                    let resets_at_utc_ms = bucket
                        .get("reset_time")
                        .and_then(Value::as_str)
                        .and_then(parse_rfc3339_utc_ms);
                    let tone = if used >= 95 {
                        ReportTone::Critical
                    } else if used >= 85 {
                        ReportTone::Warning
                    } else {
                        ReportTone::Good
                    };
                    meters.push(ReportMeter {
                        label,
                        used_percent: used,
                        resets_at_utc_ms,
                        note: None,
                        tone,
                    });
                }
            }
            if !meters.is_empty() {
                sections.push(HarnessReportSection::Meters { title, meters });
            }
        }
        if !sections.is_empty() {
            return Some(sections);
        }
    }
    if let Some(response) = root.get("response").and_then(Value::as_str) {
        let parsed = parse_antigravity_usage_tsv(response);
        if !parsed.is_empty() {
            return Some(parsed);
        }
    }
    None
}

fn parse_antigravity_quota_windows(stdout: &str) -> Vec<PlanWindowSample> {
    if let Ok(Value::Object(root)) = serde_json::from_str::<Value>(stdout.trim()) {
        if let Some(groups) = root
            .get("command")
            .and_then(|c| c.get("data"))
            .and_then(|d| d.get("groups"))
            .and_then(Value::as_array)
        {
            let multi_group = groups.len() > 1;
            let mut windows = Vec::new();
            for group in groups.iter().filter_map(Value::as_object) {
                let group_name = group
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let short_group = short_agy_group_name(group_name);
                if let Some(buckets) = group.get("buckets").and_then(Value::as_array) {
                    for bucket in buckets.iter().filter_map(Value::as_object) {
                        let Some(rem) = bucket.get("remaining_fraction").and_then(Value::as_f64)
                        else {
                            continue;
                        };
                        if !rem.is_finite() {
                            continue;
                        }
                        let used = (((1.0 - rem).clamp(0.0, 1.0)) * 10_000.0).round() / 100.0;
                        let window_kind =
                            bucket.get("window").and_then(Value::as_str).unwrap_or("");
                        let raw_name = bucket
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("Limit");
                        let key = bucket
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map_or_else(
                                || {
                                    format!(
                                        "{}_{}",
                                        short_group.to_ascii_lowercase().replace(' ', "_"),
                                        window_kind
                                    )
                                },
                                str::to_owned,
                            );
                        let span = short_agy_window_span(window_kind, raw_name);
                        let label = if multi_group && !short_group.is_empty() {
                            format!("{short_group} · {span}")
                        } else {
                            span
                        };
                        let resets_at_utc_ms = bucket
                            .get("reset_time")
                            .and_then(Value::as_str)
                            .and_then(parse_rfc3339_utc_ms);
                        windows.push(PlanWindowSample {
                            window_key: key,
                            label,
                            used_percent: Some(used),
                            resets_at_utc_ms,
                        });
                    }
                }
            }
            if !windows.is_empty() {
                return windows;
            }
        }
        if let Some(response) = root.get("response").and_then(Value::as_str) {
            return parse_antigravity_quota_tsv(response);
        }
    }
    parse_antigravity_quota_tsv(stdout)
}

fn parse_antigravity_quota_tsv(text: &str) -> Vec<PlanWindowSample> {
    let mut windows = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Some((family, meter)) = parse_usage_meter_line(line) else {
            continue;
        };
        let short_group = short_agy_group_name(&family);
        let lower_label = meter.label.to_ascii_lowercase();
        let (window_kind, span) = if lower_label.contains("five hour") || lower_label.contains("5h")
        {
            ("5h", "5 hours")
        } else if lower_label.contains("weekly") || lower_label.contains("7 day") {
            ("weekly", "7 days")
        } else {
            ("limit", meter.label.as_str())
        };
        let key = format!(
            "{}-{}",
            short_group
                .to_ascii_lowercase()
                .replace(|c: char| !c.is_ascii_alphanumeric(), ""),
            window_kind
        );
        windows.push(PlanWindowSample {
            window_key: key,
            label: format!("{short_group} · {span}"),
            used_percent: Some(f64::from(meter.used_percent)),
            resets_at_utc_ms: meter.resets_at_utc_ms,
        });
    }
    windows
}

fn parse_antigravity_usage(stdout: &str) -> Vec<HarnessReportSection> {
    if let Some(sections) = parse_antigravity_usage_json(stdout) {
        return sections;
    }
    parse_antigravity_usage_tsv(stdout)
}

fn parse_antigravity_usage_tsv(stdout: &str) -> Vec<HarnessReportSection> {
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

pub(super) fn parse_rfc3339_utc_ms(raw: &str) -> Option<i64> {
    super::plan_windows::parse_rfc3339_utc_ms(raw)
}

fn antigravity_usage_from_obj(
    u: &Map<String, Value>,
    model: Option<String>,
) -> Option<HarnessStreamEvent> {
    build_usage_event(
        UsageFields {
            fresh_input: first_u64(u, &["input_tokens"]),
            output_tokens: first_u64(u, &["output_tokens"]),
            cache_write_tokens: first_u64(
                u,
                &["cache_write_tokens", "cache_creation_input_tokens"],
            ),
            cached_input_tokens: first_u64(u, &["cache_read_tokens", "cached_input_tokens"]),
            reasoning_tokens: first_u64(u, &["thinking_tokens", "reasoning_tokens"]),
            cost_usd: first_f64(u, &["cost_usd"]),
            model,
        },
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
                ev_init_or_system(kind, map, trimmed, source)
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
/// object. A `step_update` gives the run its messages ([`antigravity_message_events`]).
fn parse_antigravity_stream_line(
    kind: &str,
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match kind {
        "init" => ev_session_started(first_non_empty_str(map, &["conversation_id"]), None),
        "step_update" => antigravity_message_events(map),
        "result" => match map.get("result").and_then(Value::as_object) {
            Some(result) => parse_antigravity_object(result, trimmed, source),
            None => ev_unknown_event(kind, trimmed),
        },
        other => ev_unknown_event(other, trimmed),
    }
}

/// What a `step_update` gives the run: each `agent_response` step is one message of the run's
/// own conversation, its `text_delta` pieces the message's text and its `DONE` the message's end.
/// The result's `response` joins every message, progress notes too ("Waiting for both to
/// finish…", 1.6.7, `tests/fixtures/subagents/agy-messages.stdout.jsonl`), so the end of each
/// tells the runner where the last one starts ([`HarnessStreamEvent::MessageEnded`]). No other
/// step gives anything here: the `usage` of a step is inside the result's total, and a
/// sub-agent's step is read by [`antigravity_sub_agent_event`].
fn antigravity_message_events(map: &Map<String, Value>) -> Vec<HarnessStreamEvent> {
    let Some(step) = map.get("step_update").and_then(Value::as_object) else {
        return Vec::new();
    };
    let field = |key: &str| step.get(key).and_then(Value::as_str);
    if field("step_type") != Some("agent_response") {
        return Vec::new();
    }
    // A piece is kept as printed, the `\n` that ends a message too: the pieces joined are the
    // result's `response`, byte for byte.
    let mut events: Vec<HarnessStreamEvent> = (field("text_delta"))
        .filter(|piece| !piece.is_empty())
        .map(|piece| HarnessStreamEvent::TextDelta {
            text: piece.to_owned(),
        })
        .into_iter()
        .collect();
    if field("state") == Some("DONE") {
        events.push(HarnessStreamEvent::MessageEnded);
    }
    events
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

    let text = map
        .get("response")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let denied = denied_actions(map);
    if map
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| status != "SUCCESS")
    {
        events.extend(error_events(map, trimmed));
    } else if text.trim().is_empty() && !denied.is_empty() {
        // agy reports `SUCCESS` when a refused permission stopped it before it answered: the run
        // did nothing, and says why.
        events.push(HarnessStreamEvent::Error {
            message: format!(
                "Antigravity stopped without an answer: it was not allowed to use {}, and a run \
                 in the background cannot ask you to allow it.",
                denied.join(", ")
            ),
        });
    } else if source == StreamSource::Stdout {
        for path in extract_image_file_uri_paths(&text) {
            events.push(HarnessStreamEvent::Asset {
                path,
                kind: Some(AssetKind::Image),
            });
        }
        events.extend(ev_result_and_final(text, Some(Value::Object(map.clone()))));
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
        HarnessCommandSpec, HarnessId, HarnessStreamEvent, StreamSource, TokenUsage,
        ToolPermissions, UsageScope,
    };

    use super::AntigravityHarness;
    use crate::classes::ClaudeCodeHarness;
    use crate::classes::tests::assert_caps_match;

    /// FINDINGS #27: a `SUCCESS` whose empty answer comes from a refused permission is an error
    /// naming the refused tools; an answer given despite a refusal still stands.
    #[test]
    fn an_agy_result_with_no_answer_and_denied_actions_is_an_error() {
        let line = |response: &str| {
            format!(
                r#"{{"event":"result","result":{{"conversation_id":"c1","status":"SUCCESS","response":"{response}","usage":{{"input_tokens":10,"output_tokens":2}},"denied_actions":[{{"action":"read_file","display_name":"ReadFile"}},{{"action":"read_file"}},{{"action":"run_command"}}]}}}}"#
            )
        };
        let refused = AntigravityHarness.parse_stream_line(&line(""), StreamSource::Stdout);
        let errors: Vec<&str> = (refused.iter())
            .filter_map(|e| {
                if let HarnessStreamEvent::Error { message } = e {
                    Some(message.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            errors,
            vec![
                "Antigravity stopped without an answer: it was not allowed to use read_file, \
                 run_command, and a run in the background cannot ask you to allow it."
            ]
        );
        assert!(
            refused
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Usage { .. }))
        );
        assert!(!refused.iter().any(|e| matches!(
            e,
            HarnessStreamEvent::Result { .. } | HarnessStreamEvent::Final { .. }
        )));
        let answered = AntigravityHarness.parse_stream_line(&line("Done."), StreamSource::Stdout);
        assert!(
            answered
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { .. }))
        );
        assert!(
            !answered
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );
    }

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
                &format!("--prompt={}\n\nsys\n\n-dash", super::AGY_GIT_NOTE),
            ]
        );
        assert!(cmd.scratch_files.is_empty());
        // FINDINGS #27: as the daemon builds a flow node (no folder yet, the prompt a template),
        // the brief still says to leave git alone, and no `--settings` replaces the user's
        // own allow, ask and deny rules.
        let node = AntigravityHarness.build_invocation(&AgentInvocation {
            system_prompt: String::new(),
            prompt: "{{prompt}}".to_owned(),
            working_dir: PathBuf::new(),
            scratch_dir: PathBuf::new(),
            ..invocation
        });
        assert_eq!(
            node.args.last().map(String::as_str),
            Some(format!("--prompt={}\n\n{{{{prompt}}}}", super::AGY_GIT_NOTE).as_str())
        );
        assert!(!node.args.iter().any(|a| a.starts_with("--settings")));
        assert!(node.scratch_files.is_empty());
        // m3: the note the record keeps as the prompt's first part is the one sent, so the
        // record's parts, joined as the daemon joins them, are the CLI's prompt byte for byte.
        let note = super::sent_before_prompt(&AntigravityHarness.harness_id());
        let note = note.unwrap_or_default();
        assert!(note.starts_with("This folder's Git history is managed by the app"));
        let recorded = [note, "sys", "-dash"].join("\n\n");
        assert_eq!(cmd.args.last(), Some(&format!("--prompt={recorded}")));
        let others = [ClaudeCodeHarness.harness_id(), HarnessId::new("Pi")];
        assert!(
            others
                .iter()
                .all(|id| super::sent_before_prompt(id).is_none())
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
            &[
                (
                    "usage",
                    include_str!("../../../../tests/fixtures/command-output/agy-usage.txt"),
                ),
                ("models", "gemini-4-neon-high\tGemini Neon (High)\n"),
            ],
        );
    }

    #[test]
    fn antigravity_models_and_json_usage_probes_parse_live_1_6_6_shapes() {
        let models_out = flow_contracts::HarnessCommandOutput {
            exit_code: Some(0),
            stdout: "gemini-4-neon-high\tGemini Neon (High)\ngemini-4-carbon-high\tGemini Carbon (High)\n-bad-flag\tIgnored\n".to_owned(),
            ..flow_contracts::HarnessCommandOutput::default()
        };
        let discovered = AntigravityHarness.parse_models_probe(&models_out);
        assert_eq!(discovered.models.len(), 2);
        assert_eq!(discovered.models[0].id, "gemini-4-neon-high");
        assert_eq!(discovered.models[0].label, "Gemini Neon (High)");
        assert_eq!(discovered.models[1].id, "gemini-4-carbon-high");

        let usage_json = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.74,"reset_time":"2027-01-03T01:32:29Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.88,"reset_time":"2026-12-30T23:48:51Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.51,"reset_time":"2027-01-04T14:42:51Z"}]}]}}}"#;
        let quota_out = flow_contracts::HarnessCommandOutput {
            exit_code: Some(0),
            stdout: usage_json.to_owned(),
            ..flow_contracts::HarnessCommandOutput::default()
        };
        let windows = AntigravityHarness.parse_quota_probe(&quota_out);
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].window_key, "gemini-weekly");
        assert_eq!(windows[0].label, "Gemini · 7 days");
        assert!((windows[0].used_percent.unwrap_or_default() - 26.0).abs() < 0.01);
        assert!(windows[0].resets_at_utc_ms.is_some());
        assert_eq!(windows[1].window_key, "gemini-5h");
        assert_eq!(windows[1].label, "Gemini · 5 hours");
        assert!((windows[1].used_percent.unwrap_or_default() - 12.0).abs() < 0.01);
        assert_eq!(windows[2].window_key, "3p-weekly");
        assert_eq!(windows[2].label, "Claude & GPT · 7 days");

        let spec = HarnessCommandSpec {
            command: "/usage".to_owned(),
            label: String::new(),
            description: String::new(),
            cli_args_preview: String::new(),
            args: Some(vec!["usage".to_owned(), "--json".to_owned()]),
            output_parser: Some("usage".to_owned()),
        };
        let sections = AntigravityHarness.parse_command_output(&spec, &quota_out);
        assert_eq!(sections.len(), 2);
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

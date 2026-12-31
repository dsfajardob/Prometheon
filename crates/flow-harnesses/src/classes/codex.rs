use std::collections::BTreeSet;

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, DiscoveredModels, EffortId, HarnessCapabilities,
    HarnessCommandLine, HarnessCommandOutput, HarnessCommandSpec, HarnessId, HarnessModelDef,
    HarnessReportSection, HarnessStreamEvent, LoginState, PlanWindowSample, SessionRecordLocator,
    StreamSource, SubAgentEnd, SubAgentStart, SubAgentStreamEvent, TelemetryReportingState,
    UsageScope, live_line,
};
use serde_json::{Map, Value};

use super::{
    combine_system_and_task, ev_reasoning, ev_result_and_final, ev_session_started, ev_text,
    ev_unknown_event, finalize_result_events, impl_cli_harness_backend, is_safe_model_id,
    models_table_section, parse_structured_or_text_line, parse_sub_agent_object, resolve_resume_id,
    trimmed_effort, trimmed_model,
};
pub use crate::codex_session::{
    codex_sub_run_tokens, parse_codex_child_session_events, parse_codex_child_session_tokens,
    parse_codex_parent_session_sub_agent_line, parse_codex_session_turn_usages,
};
use crate::codex_session::{codex_usage_event_from_obj, parse_sub_agent_activity_item};
use crate::parser::{error_events, first_non_empty_str, parse_generic_json_events, value_summary};

/// Concrete `CliHarnessBackend` implementation for Codex (`codex`).
///
/// Read-only folders (`read_only_dirs`) are never passed: `codex exec --help` has `--add-dir` only
/// to make a folder writable, and no write-deny form, so the class does not advertise read-only
/// folders. A shell tool can still write there unless the `--sandbox` mode already keeps the
/// folder out of the writable ones.
///
/// Clean runs: every run passes `--disable memories --disable hooks --disable plugins`, before
/// `resume` too (`codex exec [OPTIONS] <COMMAND>`). `codex exec --help` and `codex features list`
/// at 0.179.0 confirm the flag and the three features; `-c` is deprecated there, and both it and
/// `--disable` fail on a feature name the CLI does not know. Not held: instruction files
/// (`AGENTS.md`) in the working folder and above it, and the user's own `config.toml` (its MCP
/// servers among them), since the class passes no switch for either. See
/// `docs/cli-isolation-limits.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodexHarness;

/// The Codex features every run switches off with `--disable <name>`, as `codex features list`
/// names them at 0.179.0: the CLI's own memories, the user's hooks and plugins.
const CODEX_CLEAN_RUN_DISABLED: [&str; 3] = ["memories", "hooks", "plugins"];

impl_cli_harness_backend! {
    impl CliHarnessBackend for CodexHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("Codex")
        }

        fn class_name(&self) -> &'static str {
            "CodexHarness"
        }

        fn display_name(&self) -> &'static str {
            "Codex"
        }

        fn binary_name(&self) -> &'static str {
            "codex"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "sandbox-exec".to_owned(),
                "worktree-aware".to_owned(),
            ]
        }

        fn harness_capabilities(&self) -> HarnessCapabilities {
            // `system_prompt` stays false: `build_invocation` folds it into the task prompt
            // rather than passing a system prompt separately. `sub_agents` stays false:
            // `codex exec --help` confirms no flag that turns collaboration (`spawn_agent`) off,
            // so the class offers no switch and asks nothing of it.
            HarnessCapabilities {
                structured_stream: true,
                live_tool_events: true,
                reasoning_stream: true,
                resume: true,
                plan_windows: true,
                list_models: true,
                reasoning: true,
                session_resume: true,
                permission_rules: true,
                // Decision 2: `build_invocation` always passes `--sandbox read-only` (or
                // `-c sandbox_mode="read-only"` on resume) when neither `edit` nor `shell` is
                // granted, holding model shell commands to read-only. Local Codex MCP servers
                // and plugins configured in the user's `config.toml` remain reachable and are
                // disclosed in Settings > Orchestrator and the session chat drawer.
                holds_tool_limits: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["exec".to_owned()];
            for feature in CODEX_CLEAN_RUN_DISABLED {
                args.push("--disable".to_owned());
                args.push(feature.to_owned());
            }
            let resume_id = resolve_resume_id(invocation, false);
            if let Some(session_id) = resume_id {
                args.push("resume".to_owned());
                args.push("--json".to_owned());
                args.push(session_id.to_owned());
            } else {
                args.push("--json".to_owned());
            }
            if let Some(model) = trimmed_model(invocation) {
                args.push("--model".to_owned());
                args.push(model.to_owned());
            }
            if let Some(level) = trimmed_effort(invocation) {
                args.push("-c".to_owned());
                args.push(format!("model_reasoning_effort=\"{level}\""));
            }
            // Always a sandbox, so the user's own config never decides: read-only unless edit or
            // shell is on.
            let p = &invocation.permissions;
            let mode = if p.edit || p.shell {
                "workspace-write"
            } else {
                "read-only"
            };
            // `codex exec resume` has no `--sandbox`; a config override works on both.
            if resume_id.is_some() {
                args.push("-c".to_owned());
                args.push(format!("sandbox_mode=\"{mode}\""));
            } else {
                args.push("--sandbox".to_owned());
                args.push(mode.to_owned());
            }
            // No MCP flag: `codex exec --help` offers none, and its `-c` keys for MCP servers are
            // not confirmed, so `mcp` stays false and runs reach the tools through the helper.
            let combined_prompt =
                combine_system_and_task(&invocation.system_prompt, &invocation.prompt);
            args.push("--".to_owned());
            args.push(combined_prompt);

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_codex_json)
        }

        /// `codex exec --json` prints usage only with `turn.completed`, at the end. While it
        /// runs, its counts come from the session record (`session_record_locator`).
        fn live_usage_reporting(&self) -> TelemetryReportingState {
            TelemetryReportingState::NotReportedUntilEnd
        }

        /// Codex keeps each session as `sessions/YYYY/MM/DD/rollout-<time>-<thread id>.jsonl`
        /// below `CODEX_HOME`, or below `~/.codex` when that is not set.
        fn session_record_locator(&self, session_id: &str) -> Option<SessionRecordLocator> {
            Some(SessionRecordLocator {
                search_dirs: vec!["$CODEX_HOME/sessions".to_owned(), "~/.codex/sessions".to_owned()],
                file_name_suffix: format!("-{session_id}.jsonl"),
            })
        }

        /// Reads only `token_count` lines, and of them only the session's running total and its
        /// plan windows: every other line of the record holds prompts, answers or tool output
        /// and is never parsed.
        fn parse_session_record_line(&self, line: &str) -> Vec<HarnessStreamEvent> {
            if !line.contains(r#""token_count""#) {
                return Vec::new();
            }
            let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line) else {
                return Vec::new();
            };
            let payload = map.get("payload").and_then(Value::as_object);
            if payload.and_then(|p| p.get("type")).and_then(Value::as_str) != Some("token_count") {
                return Vec::new();
            }
            let usage = payload
                .and_then(|p| p.get("info"))
                .and_then(|info| info.get("total_token_usage"))
                .and_then(Value::as_object)
                .and_then(|u| codex_usage_event_from_obj(u, None, UsageScope::Total));
            // The same line states the plan's two windows (FTR-METER): read here, after the
            // fact, never probed.
            let line_at = (map.get("timestamp").and_then(Value::as_str))
                .and_then(super::antigravity::parse_rfc3339_utc_ms);
            let windows = payload
                .and_then(|p| p.get("rate_limits"))
                .and_then(Value::as_object)
                .map_or_else(Vec::new, |limits| {
                    super::plan_windows::codex_windows(limits, line_at)
                });
            usage.into_iter().chain(windows).collect()
        }

        fn reports_sub_agents(&self) -> bool {
            true
        }

        /// Asked in words, as Codex's sub-agents page asks ("Spawn one agent per point, wait for
        /// all of them, and summarize the result for each point."); no flag is passed. The page
        /// warns that "subagent workflows consume more tokens than comparable single-agent runs".
        fn multi_agent_way(&self) -> Option<flow_contracts::MultiAgentWay> {
            Some(flow_contracts::MultiAgentWay {
                prompt_line: "Split this task into independent points. Spawn one agent per \
                    point, wait for all of them and combine their results."
                    .to_owned(),
                quota_heavy: true,
            })
        }

        fn parse_sub_agent_line(&self, line: &str, _source: StreamSource) -> Vec<SubAgentStreamEvent> {
            parse_sub_agent_object(line, codex_sub_agent_events)
        }

        fn output_parsers(&self) -> &'static [&'static str] {
            &["models", "usage"]
        }

        fn command_invocation(
            &self,
            spec: &HarnessCommandSpec,
            extra_args: &[String],
        ) -> Option<HarnessCommandLine> {
            match spec.output_parser.as_deref() {
                Some("models") if extra_args.is_empty() => self.models_probe(),
                Some("usage") if extra_args.is_empty() => self.quota_probe(),
                _ => {
                    let args = spec.args.as_ref()?;
                    Some(HarnessCommandLine {
                        program: self.binary_name().to_owned(),
                        args: args.iter().chain(extra_args).cloned().collect(),
                        ..HarnessCommandLine::default()
                    })
                }
            }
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
                Some("models") => models_table_section(&self.parse_models_probe(output).models),
                Some("usage") => super::plan_windows::report_meters_from_windows(
                    "Codex Plan",
                    &self.parse_quota_probe(output),
                ),
                Some(_) | None => Vec::new(),
            }
        }

        fn models_probe(&self) -> Option<HarnessCommandLine> {
            Some(codex_app_server_probe(
                self.binary_name(),
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"clientInfo\":{\"name\":\"prometheon\",\"version\":\"0.1.0\"}}}\n\
                 {\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}\n\
                 {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"model/list\",\"params\":{}}\n",
            ))
        }

        fn parse_models_probe(&self, output: &HarnessCommandOutput) -> DiscoveredModels {
            if output.timed_out || output.exit_code.is_some_and(|code| code != 0) {
                return DiscoveredModels::default();
            }
            parse_codex_models_stdout(&output.stdout)
        }

        fn quota_probe(&self) -> Option<HarnessCommandLine> {
            Some(codex_app_server_probe(
                self.binary_name(),
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"clientInfo\":{\"name\":\"prometheon\",\"version\":\"0.1.0\"}}}\n\
                 {\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}\n\
                 {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"account/rateLimits/read\",\"params\":{}}\n",
            ))
        }

        fn parse_quota_probe(&self, output: &HarnessCommandOutput) -> Vec<PlanWindowSample> {
            if output.timed_out || output.exit_code.is_some_and(|code| code != 0) {
                return Vec::new();
            }
            parse_codex_rate_limits_stdout(&output.stdout)
        }

        fn login_probe(&self) -> Option<HarnessCommandLine> {
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: vec!["login".to_owned(), "status".to_owned()],
                ..HarnessCommandLine::default()
            })
        }

        /// `codex login status` exits 0 when signed in and prints `Not logged in` otherwise.
        fn parse_login_probe(&self, output: &HarnessCommandOutput) -> LoginState {
            let text = format!("{}\n{}", output.stdout, output.stderr).to_ascii_lowercase();
            match output.exit_code {
                Some(0) if !output.timed_out => LoginState::SignedIn,
                Some(_) if text.contains("not logged in") => LoginState::SignedOut,
                Some(_) | None => LoginState::Unknown,
            }
        }
    }
}

fn codex_app_server_probe(binary: &str, stdin: &str) -> HarnessCommandLine {
    HarnessCommandLine {
        program: binary.to_owned(),
        args: vec!["app-server".to_owned(), "--stdio".to_owned()],
        stdin: Some(stdin.to_owned()),
        ..HarnessCommandLine::default()
    }
}

fn parse_codex_models_stdout(stdout: &str) -> DiscoveredModels {
    for line in stdout.lines() {
        let Ok(Value::Object(msg)) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(data) = msg
            .get("result")
            .and_then(|r| r.get("data"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        let mut seen = BTreeSet::new();
        let mut models = Vec::new();
        let mut default_model: Option<String> = None;

        for item in data.iter().filter_map(Value::as_object) {
            if item.get("hidden").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(id) = item
                .get("model")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| is_safe_model_id(s))
            else {
                continue;
            };
            if !seen.insert(id.to_owned()) {
                continue;
            }
            let label = item
                .get("displayName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_owned();
            let efforts: Vec<EffortId> = item
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_object)
                .filter_map(|opt| opt.get("reasoningEffort").and_then(Value::as_str))
                .map(str::trim)
                .filter(|e| is_safe_model_id(e))
                .map(EffortId::new)
                .collect();
            let default_effort = item
                .get("defaultReasoningEffort")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|e| is_safe_model_id(e))
                .map(EffortId::new)
                .filter(|e| efforts.contains(e));
            let supports_vision = item
                .get("inputModalities")
                .and_then(Value::as_array)
                .map(|mods| mods.iter().any(|m| m.as_str() == Some("image")));
            if item.get("isDefault").and_then(Value::as_bool) == Some(true) {
                default_model = Some(id.to_owned());
            }
            models.push(HarnessModelDef {
                id: id.to_owned(),
                label,
                efforts,
                default_effort,
                price_per_mtok: None,
                supports_vision,
                local: None,
                tokenizer: None,
            });
        }

        if !models.is_empty() {
            return DiscoveredModels {
                models,
                default_model,
            };
        }
    }
    DiscoveredModels::default()
}

fn parse_codex_rate_limits_stdout(stdout: &str) -> Vec<PlanWindowSample> {
    for line in stdout.lines() {
        let Ok(Value::Object(msg)) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(rate_limits) = msg
            .get("result")
            .and_then(|r| r.get("rateLimits"))
            .and_then(Value::as_object)
        else {
            continue;
        };
        let windows = super::plan_windows::codex_rate_limits_windows(rate_limits);
        if !windows.is_empty() {
            return windows;
        }
    }
    Vec::new()
}

fn parse_codex_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match map.get("type").and_then(Value::as_str) {
        Some("thread.started") => ev_session_started(
            first_non_empty_str(map, &["thread_id", "session_id"]),
            first_non_empty_str(map, &["model"]),
        ),
        Some("turn.started" | "item.updated") => Vec::new(),
        Some("item.started") => parse_codex_item(map, trimmed, false),
        Some("item.completed") => parse_codex_item(map, trimmed, true),
        Some("turn.completed") => {
            let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
            let mut events: Vec<HarnessStreamEvent> = map
                .get("usage")
                .and_then(Value::as_object)
                .and_then(|u| codex_usage_event_from_obj(u, model, UsageScope::Delta))
                .into_iter()
                .collect();
            let is_error = map.get("status").and_then(Value::as_str) == Some("failed")
                || map.get("is_error").and_then(Value::as_bool) == Some(true);
            if is_error {
                events.extend(error_events(map, trimmed));
            } else if source == StreamSource::Stdout {
                // The turn's end carries usage and no answer: never the `result` port's value.
                // Its `Result` says the turn succeeded, which clears an error it recovered from.
                let text = first_non_empty_str(map, &["result", "text"])
                    .unwrap_or_default()
                    .to_owned();
                events.extend(ev_result_and_final(text, None));
            }
            events
        }
        Some("turn.failed" | "error") => error_events(map, trimmed),
        Some("result") => {
            let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
            let usage = map
                .get("usage")
                .and_then(Value::as_object)
                .and_then(|u| codex_usage_event_from_obj(u, model, UsageScope::Delta));
            let is_error = map.get("is_error").and_then(Value::as_bool) == Some(true);
            finalize_result_events(map, trimmed, source, usage, is_error)
        }
        Some("usage" | "quota") | None => parse_generic_json_events(map, trimmed, source),
        Some(other) => ev_unknown_event(other, trimmed),
    }
}

fn parse_codex_item(
    map: &Map<String, Value>,
    trimmed: &str,
    completed: bool,
) -> Vec<HarnessStreamEvent> {
    let Some(item) = map.get("item").and_then(Value::as_object) else {
        return Vec::new();
    };
    let call_id = first_non_empty_str(item, &["id"]).map(str::to_owned);
    match item.get("type").and_then(Value::as_str) {
        Some("agent_message") if completed => ev_text(first_non_empty_str(item, &["text"])),
        Some("reasoning") if completed => ev_reasoning(first_non_empty_str(item, &["text"])),
        Some("agent_message" | "reasoning" | "todo_list" | "sub_agent_activity" | "tool_call") => {
            Vec::new()
        }
        Some(
            kind @ ("command_execution" | "mcp_tool_call" | "file_change" | "web_search"
            | "collab_tool_call"),
        ) => {
            let name = first_non_empty_str(item, &["tool", "name"])
                .unwrap_or(kind)
                .to_owned();
            let summary = first_non_empty_str(item, &["command", "prompt"]).map_or_else(
                || {
                    value_summary(
                        item.get("arguments")
                            .or_else(|| item.get("query"))
                            .or_else(|| item.get("changes"))
                            .or_else(|| item.get("receiver_thread_ids")),
                    )
                },
                str::to_owned,
            );
            if completed {
                let ok = if kind == "command_execution" {
                    item.get("exit_code").and_then(Value::as_i64) == Some(0)
                } else {
                    item.get("status").and_then(Value::as_str) != Some("failed")
                        && item.get("error").is_none_or(Value::is_null)
                };
                // The command's output, so the same command answering differently shows.
                let summary = item
                    .get("aggregated_output")
                    .and_then(Value::as_str)
                    .map_or(summary, str::to_owned);
                vec![HarnessStreamEvent::ToolResult {
                    name,
                    ok,
                    summary,
                    call_id,
                }]
            } else {
                vec![HarnessStreamEvent::ToolCall {
                    name,
                    summary,
                    call_id,
                }]
            }
        }
        Some("error") if completed => error_events(item, trimmed),
        Some(other) => ev_unknown_event(
            &format!(
                "{}:{other}",
                if completed {
                    "item.completed"
                } else {
                    "item.started"
                }
            ),
            trimmed,
        ),
        None => Vec::new(),
    }
}

/// What one `codex exec --json` line says about sub-agents (`tests/fixtures/subagents/`):
/// - `item.started` of `collab_tool_call` `spawn_agent` (or `resume_agent`) starts each thread
///   in `receiver_thread_ids`. `item.completed` of `spawn_agent` with empty `agents_states` is
///   only the return of the spawn call (30 ms in `codex-first.stdout.jsonl` while the threads
///   ran on) and ends nothing unless the spawn call itself failed (`status == "failed"`).
/// - `send_input` on `item.started` and running entries in `agents_states` emit `Activity`.
/// - `agents_states` on `item.completed` (from `wait`, `close_agent`, etc.) and completed
///   `close_agent` calls emit `Started`, `Activity`, or `Ended` per agent state, carrying
///   `tokens` only when the stream object includes usage (never `0` when unreported).
/// - `sub_agent_activity` on `item.completed` emits `Started` / `Ended` only when it names
///   `agent_thread_id` (absent on stdout in 0.179.0; present in the session record).
fn codex_sub_agent_events(map: &Map<String, Value>) -> Vec<SubAgentStreamEvent> {
    let (started, completed) = match map.get("type").and_then(Value::as_str) {
        Some("item.started") => (true, false),
        Some("item.completed") => (false, true),
        Some(_) | None => return Vec::new(),
    };
    let Some(item) = map.get("item").and_then(Value::as_object) else {
        return Vec::new();
    };
    match item.get("type").and_then(Value::as_str) {
        Some("collab_tool_call") => parse_collab_sub_agent_events(item, started, completed),
        Some("sub_agent_activity") if completed => parse_sub_agent_activity_item(item, None),
        Some(_) | None => Vec::new(),
    }
}

fn parse_collab_sub_agent_events(
    item: &Map<String, Value>,
    started: bool,
    completed: bool,
) -> Vec<SubAgentStreamEvent> {
    let receivers: Vec<String> = item
        .get("receiver_thread_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(live_line)
        .filter(|id| !id.is_empty())
        .collect();
    let prompt = first_non_empty_str(item, &["prompt"]).map(str::to_owned);
    let tool = first_non_empty_str(item, &["tool"]);

    if started {
        return match tool {
            Some("spawn_agent" | "resume_agent") => receivers
                .into_iter()
                .map(|cli_ref| {
                    SubAgentStreamEvent::Started(SubAgentStart {
                        cli_ref,
                        prompt: prompt.clone(),
                        ..SubAgentStart::default()
                    })
                })
                .collect(),
            Some("send_input") => receivers
                .into_iter()
                .map(|cli_ref| SubAgentStreamEvent::Activity {
                    cli_ref,
                    event: HarnessStreamEvent::Reasoning {
                        text: prompt.clone().unwrap_or_default(),
                    },
                })
                .collect(),
            Some(_) | None => Vec::new(),
        };
    }

    if !completed {
        return Vec::new();
    }

    let mut events = Vec::new();
    let mut covered = Vec::new();
    if let Some(states) = item.get("agents_states").and_then(Value::as_object) {
        for (raw_id, state_val) in states {
            let cli_ref = live_line(raw_id);
            if cli_ref.is_empty() {
                continue;
            }
            if let Some(ev) = parse_collab_agent_state(cli_ref.clone(), state_val) {
                covered.push(cli_ref);
                events.push(ev);
            }
        }
    }

    let call_failed = item.get("status").and_then(Value::as_str) == Some("failed");
    for cli_ref in receivers {
        if covered.iter().any(|id| id == &cli_ref) {
            continue;
        }
        match tool {
            Some("spawn_agent" | "resume_agent") if call_failed => {
                events.push(SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref,
                    ok: Some(false),
                    ..SubAgentEnd::default()
                }));
            }
            Some("close_agent") if !call_failed => {
                events.push(SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref,
                    ok: None,
                    ..SubAgentEnd::default()
                }));
            }
            Some(_) | None => {}
        }
    }
    events
}

fn parse_collab_agent_state(cli_ref: String, state_val: &Value) -> Option<SubAgentStreamEvent> {
    let (status, message, tokens) = if let Value::String(s) = state_val {
        (Some(s.as_str()), None, None)
    } else if let Value::Object(obj) = state_val {
        let status = first_non_empty_str(obj, &["status", "state"]);
        let message = first_non_empty_str(obj, &["message", "result", "error"]).map(str::to_owned);
        let tokens = obj
            .get("usage")
            .or_else(|| obj.get("token_usage"))
            .and_then(Value::as_object)
            .and_then(codex_sub_run_tokens);
        (status, message, tokens)
    } else {
        (None, None, None)
    };
    match status {
        Some("pending_init") => Some(SubAgentStreamEvent::Started(SubAgentStart {
            cli_ref,
            ..SubAgentStart::default()
        })),
        Some("running" | "in_progress") => {
            let event = match message {
                Some(text) => HarnessStreamEvent::Text { text },
                None => HarnessStreamEvent::Reasoning {
                    text: String::new(),
                },
            };
            Some(SubAgentStreamEvent::Activity { cli_ref, event })
        }
        Some(
            kind @ ("completed" | "errored" | "failed" | "not_found" | "shutdown" | "closed"
            | "cancelled"),
        ) => {
            let ok = match kind {
                "completed" => Some(true),
                "errored" | "failed" | "not_found" => Some(false),
                _ => None,
            };
            Some(SubAgentStreamEvent::Ended(SubAgentEnd {
                cli_ref,
                ok,
                result: message,
                tokens,
                ..SubAgentEnd::default()
            }))
        }
        Some(_) | None => None,
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AgentInvocation, CliHarnessBackend, ConversationMode, HarnessStreamEvent, StreamSource,
        TokenUsage, UsageScope,
    };

    use super::CodexHarness;
    use crate::classes::{preview_invocation, tests::assert_caps_match};

    #[test]
    fn codex_capabilities_match_behavior() {
        let models_resp = r#"{"id":2,"result":{"data":[{"model":"gpt-6.3-astra","displayName":"GPT-6.3-Astra","isDefault":true,"hidden":false,"defaultReasoningEffort":"low","supportedReasoningEfforts":[{"reasoningEffort":"low","description":""},{"reasoningEffort":"high","description":""}],"inputModalities":["text","image"]}]}}"#;
        let usage_resp = r#"{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":12,"windowDurationMins":300,"resetsAt":1798677353},"secondary":{"usedPercent":4,"windowDurationMins":10080,"resetsAt":1799264153}}}}"#;
        assert_caps_match(
            &CodexHarness,
            include_str!("../../../../tests/fixtures/streams/codex.jsonl"),
            &[("models", models_resp), ("usage", usage_resp)],
        );
    }

    #[test]
    fn codex_app_server_models_and_rate_limits_probes_parse_rpc_responses() {
        let models_out = flow_contracts::HarnessCommandOutput {
            exit_code: Some(0),
            stdout: concat!(
                "{\"id\":1,\"result\":{\"userAgent\":\"test\"}}\n",
                "{\"id\":2,\"result\":{\"data\":[",
                "{\"model\":\"gpt-6.3-astra\",\"displayName\":\"GPT-6.3-Astra\",\"isDefault\":true,\"hidden\":false,\"defaultReasoningEffort\":\"low\",\"supportedReasoningEfforts\":[{\"reasoningEffort\":\"low\",\"description\":\"\"},{\"reasoningEffort\":\"xhigh\",\"description\":\"\"}],\"inputModalities\":[\"text\",\"image\"]},",
                "{\"model\":\"gpt-reserve\",\"displayName\":\"GPT-Reserve\",\"isDefault\":false,\"hidden\":true,\"defaultReasoningEffort\":\"medium\",\"supportedReasoningEfforts\":[]}",
                "]}}\n"
            )
            .to_owned(),
            ..flow_contracts::HarnessCommandOutput::default()
        };
        let discovered = CodexHarness.parse_models_probe(&models_out);
        assert_eq!(discovered.default_model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(discovered.models.len(), 1);
        assert_eq!(discovered.models[0].id, "gpt-6.3-astra");
        assert_eq!(discovered.models[0].label, "GPT-6.3-Astra");
        assert_eq!(discovered.models[0].supports_vision, Some(true));
        assert_eq!(
            discovered.models[0].default_effort,
            Some(flow_contracts::EffortId::new("low"))
        );

        let quota_out = flow_contracts::HarnessCommandOutput {
            exit_code: Some(0),
            stdout: r#"{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":1,"windowDurationMins":300,"resetsAt":1798677353},"secondary":{"usedPercent":0,"windowDurationMins":10080,"resetsAt":1799264153}}}}"#.to_owned(),
            ..flow_contracts::HarnessCommandOutput::default()
        };
        let windows = CodexHarness.parse_quota_probe(&quota_out);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].window_key, "5h");
        assert_eq!(windows[0].label, "5 hours");
        assert_eq!(windows[0].used_percent, Some(1.0));
        assert_eq!(windows[0].resets_at_utc_ms, Some(1_798_677_353_000));
        assert_eq!(windows[1].window_key, "weekly");
        assert_eq!(windows[1].label, "7 days");
        assert_eq!(windows[1].used_percent, Some(0.0));
    }

    #[test]
    fn codex_invocation_supports_exec_json_and_exec_resume() {
        // The clean-run switches lead every path, fresh and resumed alike.
        const CLEAN: &[&str] = &[
            "exec",
            "--disable",
            "memories",
            "--disable",
            "hooks",
            "--disable",
            "plugins",
        ];
        let base = preview_invocation(None, None, String::new(), "Fix bug".to_owned());
        let fresh = CodexHarness.build_invocation(&base);
        // Every tool off is read-only, never the user's own config.
        assert_eq!(
            fresh.args,
            [
                CLEAN,
                &["--json", "--sandbox", "read-only", "--", "Fix bug"]
            ]
            .concat()
        );

        let via_field = CodexHarness.build_invocation(&AgentInvocation {
            resume_session_id: Some("thr_123".to_owned()),
            ..base.clone()
        });
        assert_eq!(
            via_field.args,
            [
                CLEAN,
                &[
                    "resume",
                    "--json",
                    "thr_123",
                    "-c",
                    "sandbox_mode=\"read-only\"",
                    "--",
                    "Fix bug"
                ]
            ]
            .concat()
        );

        let via_mode = CodexHarness.build_invocation(&AgentInvocation {
            conversation: ConversationMode::Resume {
                conversation_id: "thr_456".to_owned(),
            },
            ..base.clone()
        });
        assert_eq!(
            via_mode.args,
            [
                CLEAN,
                &[
                    "resume",
                    "--json",
                    "thr_456",
                    "-c",
                    "sandbox_mode=\"read-only\"",
                    "--",
                    "Fix bug"
                ]
            ]
            .concat()
        );

        let mut with_tools = base;
        with_tools.permissions.read = true;
        with_tools.permissions.edit = true;
        let fresh_tools = CodexHarness.build_invocation(&with_tools);
        assert_eq!(
            fresh_tools.args,
            [
                CLEAN,
                &["--json", "--sandbox", "workspace-write", "--", "Fix bug"]
            ]
            .concat()
        );
        with_tools.resume_session_id = Some("thr_789".to_owned());
        let resumed_tools = CodexHarness.build_invocation(&with_tools);
        assert_eq!(
            resumed_tools.args,
            [
                CLEAN,
                &[
                    "resume",
                    "--json",
                    "thr_789",
                    "-c",
                    "sandbox_mode=\"workspace-write\"",
                    "--",
                    "Fix bug"
                ]
            ]
            .concat()
        );
    }

    #[test]
    fn codex_stream_parser_handles_start_usage_unknown_and_terminal_exclusivity() {
        let start = CodexHarness.parse_stream_line(
            r#"{"type":"thread.started","thread_id":"thr_1","model":"gpt-5.4"}"#,
            StreamSource::Stdout,
        );
        assert!(start.contains(&HarnessStreamEvent::SessionStarted {
            session_id: "thr_1".to_owned(),
            model: Some("gpt-5.4".to_owned()),
            billing: None,
        }));

        let done = CodexHarness.parse_stream_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":320,"cached_input_tokens":120,"cache_creation_input_tokens":15,"output_tokens":90}}"#,
            StreamSource::Stdout,
        );
        assert!(done.contains(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 215,
                output_tokens: 90,
            },
            scope: UsageScope::Delta,
            model: None,
            cache_write_tokens: Some(15),
            cached_input_tokens: Some(120),
            reasoning_tokens: None,
            cost_usd: None,
            not_reported: None,
        }));
        assert!(
            done.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { .. }))
        );
        assert!(
            !done
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );

        let failed = CodexHarness.parse_stream_line(
            r#"{"type":"turn.failed","error":{"message":"sandbox denied"}}"#,
            StreamSource::Stdout,
        );
        assert!(
            failed
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );
        assert!(
            !failed
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { .. }))
        );

        let unknown =
            CodexHarness.parse_stream_line(r#"{"type":"codex.ping"}"#, StreamSource::Stdout);
        assert_eq!(
            unknown,
            vec![HarnessStreamEvent::UnknownEvent {
                kind: "codex.ping".to_owned(),
                raw: Some(r#"{"type":"codex.ping"}"#.to_owned()),
            }]
        );
    }

    /// Folds a stream as the runner does, and keeps the usage events it read.
    fn fold(lines: &[&str]) -> (crate::runner::StreamSummary, Vec<HarnessStreamEvent>) {
        let mut summary = crate::runner::StreamSummary::default();
        let mut usage = Vec::new();
        for line in lines {
            let events = CodexHarness.parse_stream_line(line, StreamSource::Stdout);
            usage.extend(
                (events.iter())
                    .filter(|e| matches!(e, HarnessStreamEvent::Usage { .. }))
                    .cloned(),
            );
            summary.fold_events(StreamSource::Stdout, events);
        }
        (summary, usage)
    }

    #[test]
    fn codex_recorded_stream_gives_its_answer_and_no_result_object() {
        let stream = include_str!("../../../../tests/fixtures/streams/codex.jsonl");
        let (summary, usage) = fold(&stream.lines().collect::<Vec<_>>());
        assert_eq!(
            (
                summary.text.as_str(),
                summary.result_json,
                summary.stream_error
            ),
            ("All tests green.", None, None)
        );
        let tokens = TokenUsage {
            input_tokens: 200,
            output_tokens: 90,
        };
        assert_eq!(summary.token_usage, tokens.clone());
        assert_eq!(
            usage,
            vec![HarnessStreamEvent::Usage {
                usage: tokens,
                scope: UsageScope::Delta,
                model: None,
                cache_write_tokens: None,
                cached_input_tokens: Some(120),
                reasoning_tokens: None,
                cost_usd: None,
                not_reported: None,
            }]
        );
    }

    #[test]
    fn a_codex_turn_that_recovers_from_an_error_succeeds() {
        let answer =
            r#"{"type":"item.completed","item":{"id":"m1","type":"agent_message","text":"Done."}}"#;
        let end = r#"{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":2}}"#;
        for error in [
            r#"{"type":"error","message":"Reconnecting... 1/5"}"#,
            r#"{"type":"item.completed","item":{"id":"e1","type":"error","message":"Retrying"}}"#,
        ] {
            let (summary, _) = fold(&[error, answer, end]);
            assert_eq!(
                (
                    summary.text.as_str(),
                    summary.result_json,
                    summary.stream_error
                ),
                ("Done.", None, None),
                "{error}"
            );
        }
    }

    #[test]
    fn a_codex_error_with_no_successful_end_still_fails() {
        let answer = r#"{"type":"item.completed","item":{"id":"m1","type":"agent_message","text":"Partial."}}"#;
        for error in [
            r#"{"type":"error","message":"stream disconnected"}"#,
            r#"{"type":"item.completed","item":{"id":"e1","type":"error","message":"Retrying"}}"#,
        ] {
            let (summary, _) = fold(&[error, answer]);
            assert!(summary.stream_error.is_some(), "{error}");
        }
    }
}

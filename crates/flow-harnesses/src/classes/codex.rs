use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine,
    HarnessCommandOutput, HarnessId, HarnessStreamEvent, LoginState, SessionRecordLocator,
    StreamSource, TelemetryReportingState, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    build_usage_event, combine_system_and_task, ev_reasoning, ev_session_started, ev_text,
    ev_unknown_event, finalize_result_events, impl_cli_harness_backend,
    parse_structured_or_text_line, resolve_resume_id, trimmed_effort, trimmed_model,
};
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
            // rather than passing a system prompt separately.
            HarnessCapabilities {
                structured_stream: true,
                live_tool_events: true,
                reasoning_stream: true,
                resume: true,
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

        /// Reads only `token_count` lines, and of them only the session's running total: every
        /// other line of the record holds prompts, answers or tool output and is never parsed.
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
            payload
                .and_then(|p| p.get("info"))
                .and_then(|info| info.get("total_token_usage"))
                .and_then(Value::as_object)
                .and_then(|u| codex_usage_from_obj(u, None, UsageScope::Total))
                .into_iter()
                .collect()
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

fn codex_usage_from_obj(
    u: &Map<String, Value>,
    model: Option<String>,
    scope: UsageScope,
) -> Option<HarnessStreamEvent> {
    let cached = u.get("cached_input_tokens").and_then(Value::as_u64);
    let cache_write = u
        .get("cache_creation_input_tokens")
        .or_else(|| u.get("cache_write_tokens"))
        .and_then(Value::as_u64);
    let fresh_input = u
        .get("input_tokens")
        .and_then(Value::as_u64)
        .map(|raw| raw.saturating_sub(cached.unwrap_or(0)));
    let reasoning = u
        .get("reasoning_tokens")
        .or_else(|| u.get("reasoning_output_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| {
            u.get("output_tokens_details")
                .and_then(Value::as_object)
                .and_then(|d| d.get("reasoning_tokens"))
                .and_then(Value::as_u64)
        });
    build_usage_event(
        fresh_input,
        u.get("output_tokens").and_then(Value::as_u64),
        cache_write,
        cached,
        reasoning,
        u.get("cost_usd").and_then(Value::as_f64),
        model,
        scope,
    )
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
                .and_then(|u| codex_usage_from_obj(u, model, UsageScope::Delta))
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
                events.push(HarnessStreamEvent::Result {
                    text: text.clone(),
                    json: None,
                });
                events.push(HarnessStreamEvent::Final { text, json: None });
            }
            events
        }
        Some("turn.failed" | "error") => error_events(map, trimmed),
        Some("result") => {
            let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
            let usage = map
                .get("usage")
                .and_then(Value::as_object)
                .and_then(|u| codex_usage_from_obj(u, model, UsageScope::Delta));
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
        Some("agent_message" | "reasoning" | "todo_list") => Vec::new(),
        Some(kind @ ("command_execution" | "mcp_tool_call" | "file_change" | "web_search")) => {
            let name = first_non_empty_str(item, &["tool", "name"])
                .unwrap_or(kind)
                .to_owned();
            let summary = first_non_empty_str(item, &["command"])
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    value_summary(
                        item.get("arguments")
                            .or_else(|| item.get("query"))
                            .or_else(|| item.get("changes")),
                    )
                });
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
        assert_caps_match(
            &CodexHarness,
            include_str!("../../../../tests/fixtures/streams/codex.jsonl"),
            &[],
        );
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

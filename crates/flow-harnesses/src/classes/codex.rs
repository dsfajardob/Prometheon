use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    command_spec, effort_cli_value, ev_conversation, ev_reasoning, ev_text,
    impl_cli_harness_backend, parse_structured_or_text_line, trimmed_model,
};
use crate::parser::{
    error_events, first_non_empty_str, map_usage_fields, parse_generic_json_events, value_summary,
};

/// Concrete `CliHarnessBackend` implementation for Codex (`codex`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodexHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for CodexHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::Codex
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

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            vec![
                command_spec(
                    "/status",
                    "Codex Status",
                    "Inspect active Codex model, reasoning effort, and session state",
                    "codex status",
                    true,
                ),
                command_spec(
                    "/usage",
                    "Usage & Quota",
                    "Show Codex CLI usage and subscription quota status",
                    "codex usage",
                    true,
                ),
                command_spec(
                    "/diff",
                    "Worktree Diff",
                    "Inspect pending git worktree diff produced by Codex",
                    "codex diff",
                    true,
                ),
                command_spec(
                    "/approvals",
                    "Approval Policy",
                    "Inspect Codex sandbox execution and approval posture",
                    "codex approvals",
                    true,
                ),
                command_spec(
                    "/compact",
                    "Compact Context",
                    "Summarize active Codex thread history",
                    "codex compact",
                    true,
                ),
            ]
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["exec".to_owned(), "--json".to_owned()];
            if let Some(model) = trimmed_model(invocation) {
                args.push("--model".to_owned());
                args.push(model.to_owned());
            }
            if let Some(level) = invocation.effort {
                args.push("-c".to_owned());
                args.push(format!(
                    "model_reasoning_effort=\"{}\"",
                    effort_cli_value(level)
                ));
            }
            let combined_prompt = if invocation.system_prompt.trim().is_empty() {
                invocation.prompt.clone()
            } else {
                format!("{}\n\n{}", invocation.system_prompt, invocation.prompt)
            };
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
    }
}

fn parse_codex_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match map.get("type").and_then(Value::as_str) {
        Some("thread.started") => ev_conversation(first_non_empty_str(map, &["thread_id", "session_id"])),
        Some("turn.started" | "item.updated") => Vec::new(),
        Some("item.started") => parse_codex_item(map, trimmed, false),
        Some("item.completed") => parse_codex_item(map, trimmed, true),
        Some("turn.completed") => map
            .get("usage")
            .and_then(Value::as_object)
            .and_then(|u| {
                let cached = u.get("cached_input_tokens").and_then(Value::as_u64);
                let mut ev = map_usage_fields(
                    u,
                    UsageScope::Delta,
                    ("input_tokens", "output_tokens"),
                    cached,
                    None,
                    None,
                )?;
                if let HarnessStreamEvent::Usage { ref mut usage, .. } = ev {
                    usage.input_tokens = usage.input_tokens.saturating_sub(cached.unwrap_or(0));
                }
                Some(ev)
            })
            .into_iter()
            .collect(),
        Some("turn.failed") => error_events(map, trimmed),
        Some(_) | None => parse_generic_json_events(map, trimmed, source),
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
                vec![HarnessStreamEvent::ToolResult { name, ok, summary, call_id }]
            } else {
                vec![HarnessStreamEvent::ToolCall { name, summary, call_id }]
            }
        }
        Some("error") if completed => error_events(item, trimmed),
        Some(other) => vec![HarnessStreamEvent::Unknown {
            kind: format!(
                "{}:{other}",
                if completed { "item.completed" } else { "item.started" }
            ),
        }],
        None => Vec::new(),
    }
}

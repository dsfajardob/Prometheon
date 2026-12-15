use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    command_spec, ev_conversation, ev_reasoning, ev_text, impl_cli_harness_backend,
    parse_structured_or_text_line, push_optional_flags,
};
use crate::parser::{
    extract_json_usage_event, first_non_empty_str, parse_generic_json_events, result_events,
    value_summary,
};

/// Concrete `CliHarnessBackend` implementation for Claude Code (`claude`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClaudeCodeHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for ClaudeCodeHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::ClaudeCode
        }

        fn class_name(&self) -> &'static str {
            "ClaudeCodeHarness"
        }

        fn display_name(&self) -> &'static str {
            "Claude Code"
        }

        fn binary_name(&self) -> &'static str {
            "claude"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "mcp".to_owned(),
                "worktree-aware".to_owned(),
            ]
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            vec![
                command_spec(
                    "/status",
                    "Session & Auth Status",
                    "Inspect active Claude Code session, model, and subscription status",
                    "claude status",
                    true,
                ),
                command_spec(
                    "/usage",
                    "Usage & Rate Windows",
                    "Show current Claude subscription usage and rolling limits",
                    "claude usage",
                    true,
                ),
                command_spec(
                    "/cost",
                    "Session Token Cost",
                    "Display token usage breakdown for the active session",
                    "claude cost",
                    true,
                ),
                command_spec(
                    "/doctor",
                    "Environment Doctor",
                    "Run Claude Code host environment and CLI health diagnostics",
                    "claude doctor",
                    true,
                ),
                command_spec(
                    "/compact",
                    "Compact Context",
                    "Summarize and compact the active conversation window",
                    "claude compact",
                    true,
                ),
                command_spec(
                    "/mcp",
                    "MCP Servers",
                    "Inspect connected Model Context Protocol servers",
                    "claude mcp list",
                    true,
                ),
            ]
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec![
                "--print".to_owned(),
                "--output-format".to_owned(),
                "json".to_owned(),
            ];
            push_optional_flags(&mut args, invocation, "--effort", "--append-system-prompt");
            args.push(invocation.prompt.clone());

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_claude_json)
        }
    }
}

fn parse_claude_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match map.get("type").and_then(Value::as_str) {
        Some("system") => ev_conversation(first_non_empty_str(map, &["session_id"])),
        Some("assistant") => {
            let mut events = Vec::new();
            if let Some(blocks) = map
                .get("message")
                .and_then(Value::as_object)
                .and_then(|msg| msg.get("content"))
                .and_then(Value::as_array)
            {
                for block in blocks.iter().filter_map(Value::as_object) {
                    match block.get("type").and_then(Value::as_str) {
                        Some("thinking") => {
                            events.extend(ev_reasoning(first_non_empty_str(block, &["thinking", "text"])));
                        }
                        Some("text") => events.extend(ev_text(first_non_empty_str(block, &["text"]))),
                        Some("tool_use") => events.push(HarnessStreamEvent::ToolCall {
                            name: first_non_empty_str(block, &["name"]).unwrap_or("tool").to_owned(),
                            summary: value_summary(block.get("input")),
                            call_id: first_non_empty_str(block, &["id"]).map(str::to_owned),
                        }),
                        Some(other) => events.push(HarnessStreamEvent::Unknown {
                            kind: format!("assistant.{other}"),
                        }),
                        None => {}
                    }
                }
            }
            events.extend(extract_json_usage_event(map, UsageScope::Delta));
            events
        }
        Some("user") => {
            let mut events = Vec::new();
            if let Some(blocks) = map
                .get("message")
                .and_then(Value::as_object)
                .and_then(|msg| msg.get("content"))
                .and_then(Value::as_array)
            {
                for block in blocks.iter().filter_map(Value::as_object) {
                    match block.get("type").and_then(Value::as_str) {
                        Some("tool_result") => events.push(HarnessStreamEvent::ToolResult {
                            name: first_non_empty_str(block, &["name"]).unwrap_or("tool").to_owned(),
                            ok: !block.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                            summary: value_summary(block.get("content")),
                            call_id: first_non_empty_str(block, &["tool_use_id", "id"])
                                .map(str::to_owned),
                        }),
                        Some("text") | None => {}
                        Some(other) => events.push(HarnessStreamEvent::Unknown {
                            kind: format!("user.{other}"),
                        }),
                    }
                }
            }
            events
        }
        Some("result") => result_events(map, trimmed, source, UsageScope::Total),
        _ => parse_generic_json_events(map, trimmed, source),
    }
}

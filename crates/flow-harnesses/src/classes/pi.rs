use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    command_spec, ev_reasoning, ev_text, impl_cli_harness_backend, parse_common_agent_json_event,
    parse_structured_or_text_line, push_optional_flags,
};
use crate::parser::{
    detect_quota_in_text, extract_json_usage_event, first_non_empty_str, parse_generic_json_events,
    value_summary,
};

/// Concrete `CliHarnessBackend` implementation for Pi (`pi`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PiHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for PiHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::Pi
        }

        fn class_name(&self) -> &'static str {
            "PiHarness"
        }

        fn display_name(&self) -> &'static str {
            "Pi"
        }

        fn binary_name(&self) -> &'static str {
            "pi"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "minimal-agent".to_owned(),
            ]
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            vec![
                command_spec(
                    "/status",
                    "Pi Session Status",
                    "Inspect active Pi minimal-agent session and model",
                    "pi status",
                    true,
                ),
                command_spec(
                    "/usage",
                    "Usage & Tokens",
                    "Show Pi token usage and quota state",
                    "pi usage",
                    true,
                ),
                command_spec(
                    "/model",
                    "Select Model",
                    "Inspect or switch the active Pi model configuration",
                    "pi model",
                    true,
                ),
                command_spec(
                    "/session",
                    "Session Info",
                    "Show active Pi session metadata and checkpoint status",
                    "pi session",
                    true,
                ),
                command_spec(
                    "/tree",
                    "Session Tree",
                    "Inspect Pi conversation branching tree",
                    "pi tree",
                    true,
                ),
            ]
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["--print".to_owned()];
            push_optional_flags(&mut args, invocation, "--thinking", "--system-prompt");
            args.push(invocation.prompt.clone());

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_pi_json)
        }
    }
}

fn parse_pi_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match map.get("type").and_then(Value::as_str) {
        Some("agent_start" | "turn_start" | "message_start" | "agent_end" | "tool_execution_update") => {
            Vec::new()
        }
        Some("message_update") => {
            let Some(ev) = map
                .get("assistantMessageEvent")
                .and_then(Value::as_object)
            else {
                return Vec::new();
            };
            match ev.get("type").and_then(Value::as_str) {
                Some("text_delta") => ev_text(first_non_empty_str(ev, &["delta", "text"])),
                Some("thinking_delta") => ev_reasoning(first_non_empty_str(ev, &["delta", "thinking"])),
                Some(
                    "start" | "text_start" | "text_end" | "thinking_start" | "thinking_end"
                    | "toolcall_start" | "toolcall_delta" | "toolcall_end" | "done" | "error",
                )
                | None => Vec::new(),
                Some(other) => vec![HarnessStreamEvent::Unknown {
                    kind: format!("message_update:{other}"),
                }],
            }
        }
        Some("message_end" | "turn_end") => {
            let mut events = Vec::new();
            if let Some(msg) = map.get("message").and_then(Value::as_object)
                && msg.get("role").and_then(Value::as_str) == Some("assistant")
            {
                events.extend(extract_json_usage_event(map, UsageScope::Delta));
                if let Some(err_msg) = first_non_empty_str(msg, &["errorMessage"]) {
                    events.push(HarnessStreamEvent::Error {
                        message: err_msg.to_owned(),
                    });
                    if let Some(status) = detect_quota_in_text(err_msg) {
                        events.push(HarnessStreamEvent::Quota { status });
                    }
                }
            }
            events
        }
        Some("tool_execution_start") => vec![HarnessStreamEvent::ToolCall {
            name: first_non_empty_str(map, &["toolName", "name"])
                .unwrap_or("tool")
                .to_owned(),
            summary: value_summary(map.get("args")),
            call_id: first_non_empty_str(map, &["toolCallId", "id"]).map(str::to_owned),
        }],
        Some("tool_execution_end") => {
            let is_error = map.get("isError").and_then(Value::as_bool).unwrap_or(false);
            vec![HarnessStreamEvent::ToolResult {
                name: first_non_empty_str(map, &["toolName", "name"])
                    .unwrap_or("tool")
                    .to_owned(),
                ok: !is_error,
                summary: value_summary(map.get("result")),
                call_id: first_non_empty_str(map, &["toolCallId", "id"]).map(str::to_owned),
            }]
        }
        Some(kind) => parse_common_agent_json_event(kind, map)
            .unwrap_or_else(|| parse_generic_json_events(map, trimmed, source)),
        None => parse_generic_json_events(map, trimmed, source),
    }
}

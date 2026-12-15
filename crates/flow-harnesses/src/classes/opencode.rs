use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    command_spec, ev_conversation, ev_text, impl_cli_harness_backend,
    parse_structured_or_text_line, push_optional_flags,
};
use crate::parser::{
    first_non_empty_str, map_usage_fields, parse_generic_json_events, value_summary,
};

/// Concrete `CliHarnessBackend` implementation for OpenCode (`opencode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenCodeHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for OpenCodeHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::OpenCode
        }

        fn class_name(&self) -> &'static str {
            "OpenCodeHarness"
        }

        fn display_name(&self) -> &'static str {
            "OpenCode"
        }

        fn binary_name(&self) -> &'static str {
            "opencode"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "local-models".to_owned(),
                "sessions".to_owned(),
            ]
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            vec![
                command_spec(
                    "/status",
                    "OpenCode Status",
                    "Inspect active OpenCode session and local model runtime",
                    "opencode status",
                    true,
                ),
                command_spec(
                    "/usage",
                    "Usage & Tokens",
                    "Show OpenCode token consumption and quota windows",
                    "opencode usage",
                    true,
                ),
                command_spec(
                    "/models",
                    "Available Models",
                    "List OpenCode local and host-configured models",
                    "opencode models",
                    true,
                ),
                command_spec(
                    "/sessions",
                    "List Sessions",
                    "Inspect stored OpenCode sessions",
                    "opencode sessions",
                    true,
                ),
                command_spec(
                    "/share",
                    "Export Session",
                    "Preview or export local OpenCode session summary",
                    "opencode share",
                    true,
                ),
            ]
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["run".to_owned(), "--format".to_owned(), "json".to_owned()];
            push_optional_flags(&mut args, invocation, "--effort", "--system-prompt");
            args.push(invocation.prompt.clone());

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_opencode_json)
        }
    }
}

fn parse_opencode_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    let part = map.get("part").and_then(Value::as_object).unwrap_or(map);
    match map.get("type").and_then(Value::as_str) {
        Some("step_start") => {
            ev_conversation(first_non_empty_str(map, &["sessionID", "session_id"]))
        }
        Some("text") => ev_text(
            first_non_empty_str(part, &["text"]).or_else(|| first_non_empty_str(map, &["text"])),
        ),
        Some("tool_use") => {
            let name = first_non_empty_str(part, &["tool", "name"])
                .unwrap_or("tool")
                .to_owned();
            let call_id =
                first_non_empty_str(part, &["callID", "call_id", "id"]).map(str::to_owned);
            let state = part.get("state").and_then(Value::as_object);
            let status = state.and_then(|s| s.get("status")).and_then(Value::as_str);
            let call_summary = state
                .and_then(|s| {
                    first_non_empty_str(s, &["title"])
                        .map(str::to_owned)
                        .or_else(|| s.get("input").map(|v| value_summary(Some(v))))
                })
                .unwrap_or_else(|| value_summary(part.get("input")));
            let mut events = vec![HarnessStreamEvent::ToolCall {
                name: name.clone(),
                summary: call_summary.clone(),
                call_id: call_id.clone(),
            }];
            if matches!(status, Some("completed" | "error")) {
                let result_summary = state
                    .and_then(|s| first_non_empty_str(s, &["output", "error", "title"]))
                    .map(str::to_owned)
                    .unwrap_or(call_summary);
                events.push(HarnessStreamEvent::ToolResult {
                    name,
                    ok: status == Some("completed"),
                    summary: result_summary,
                    call_id,
                });
            }
            events
        }
        Some("step_finish") => part
            .get("tokens")
            .and_then(Value::as_object)
            .and_then(|t| {
                let cache = t.get("cache").and_then(Value::as_object);
                let cached = cache.and_then(|c| c.get("read")).and_then(Value::as_u64);
                let cache_write = cache
                    .and_then(|c| c.get("write"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let mut ev = map_usage_fields(
                    t,
                    UsageScope::Delta,
                    ("input", "output"),
                    cached,
                    t.get("reasoning").and_then(Value::as_u64),
                    part.get("cost").and_then(Value::as_f64),
                )?;
                if let HarnessStreamEvent::Usage { ref mut usage, .. } = ev {
                    usage.input_tokens = usage.input_tokens.saturating_add(cache_write);
                }
                Some(ev)
            })
            .into_iter()
            .collect(),
        Some(_) | None => parse_generic_json_events(map, trimmed, source),
    }
}

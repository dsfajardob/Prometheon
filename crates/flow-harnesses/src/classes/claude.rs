use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    command_spec, impl_cli_harness_backend, parse_structured_or_text_line, push_optional_flags,
};
use crate::parser::{map_usage_fields, parse_generic_json_events, result_events};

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
        Some("result") => {
            let cost_usd = map.get("total_cost_usd").and_then(Value::as_f64);
            let usage_event = map.get("usage").and_then(Value::as_object).and_then(|u| {
                let cache_write = u
                    .get("cache_creation_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let mut ev = map_usage_fields(
                    u,
                    UsageScope::Total,
                    ("input_tokens", "output_tokens"),
                    u.get("cache_read_input_tokens").and_then(Value::as_u64),
                    None,
                    cost_usd,
                )?;
                if let HarnessStreamEvent::Usage { ref mut usage, .. } = ev {
                    usage.input_tokens = usage.input_tokens.saturating_add(cache_write);
                }
                Some(ev)
            });
            result_events(map, trimmed, source, usage_event)
        }
        Some(_) | None => parse_generic_json_events(map, trimmed, source),
    }
}

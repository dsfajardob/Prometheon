use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine, HarnessId,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{impl_cli_harness_backend, parse_structured_or_text_line, push_optional_flags};
use crate::parser::{map_usage_fields, parse_generic_json_events, result_events};

/// Concrete `CliHarnessBackend` implementation for Claude Code (`claude`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClaudeCodeHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for ClaudeCodeHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("ClaudeCode")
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

        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                structured_stream: true,
                system_prompt: true,
                ..HarnessCapabilities::default()
            }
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

#[cfg(test)]
mod tests {
    use flow_contracts::{ConversationMode, McpServerSpec};

    use super::*;
    use crate::classes::legacy_invocation;

    #[test]
    fn claude_capabilities_match_behavior() {
        let h = ClaudeCodeHarness;
        let caps = h.harness_capabilities();
        let base = legacy_invocation("", None, "", "task");
        let cmd = h.build_invocation(&base);
        let sys = h.build_invocation(&legacy_invocation("", None, "rules", "task"));
        let evs: Vec<_> = include_str!("../../../../tests/fixtures/streams/claude.jsonl")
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

        let has_json = cmd.args.windows(2).any(|w| w == ["--output-format", "json"])
            && evs.iter().any(|e| matches!(e, HarnessStreamEvent::Result { .. }));
        let has_sys = sys.args.windows(2).any(|w| w == ["--append-system-prompt", "rules"])
            && sys.args.iter().any(|a| a == "task");
        let has_reason = evs.iter().any(|e| matches!(e, HarnessStreamEvent::Reasoning { .. }));
        let has_asset = evs.iter().any(|e| matches!(e, HarnessStreamEvent::Asset { .. }));
        let has_parser = !h.output_parsers().is_empty();

        let checks = [
            ("structured_stream", caps.structured_stream, has_json),
            ("system_prompt", caps.system_prompt, has_sys),
            ("resume", caps.resume, resume != cmd),
            ("fork", caps.fork, fork != cmd),
            ("reasoning_stream", caps.reasoning_stream, has_reason),
            ("mcp", caps.mcp, mcp != cmd),
            ("sub_agents", caps.sub_agents, false),
            ("plan_windows", caps.plan_windows, has_parser),
            ("list_models", caps.list_models, has_parser),
            ("asset_generation", caps.asset_generation, has_asset),
        ];
        for (flag, declared, justified) in checks {
            assert_eq!(declared, justified, "ClaudeCodeHarness.{flag}");
        }
    }
}

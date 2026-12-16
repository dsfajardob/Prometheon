use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine, HarnessId,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    build_mcp_json_scratch_file, impl_cli_harness_backend, parse_structured_or_text_line,
    push_optional_flags,
};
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
                mcp: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec![
                "--print".to_owned(),
                "--output-format".to_owned(),
                "json".to_owned(),
            ];
            push_optional_flags(
                &mut args,
                invocation,
                Some("--effort"),
                Some("--append-system-prompt"),
            );
            let p = &invocation.permissions;
            if p.read || p.edit || p.shell || p.web {
                let mut tools = Vec::new();
                if p.read {
                    tools.extend(["Read", "Glob", "Grep"]);
                }
                if p.edit {
                    tools.extend(["Edit", "Write"]);
                }
                if p.shell {
                    tools.push("Bash");
                }
                if p.web {
                    tools.extend(["WebFetch", "WebSearch"]);
                }
                args.push("--allowedTools".to_owned());
                args.push(tools.join(","));
            }
            let mut scratch_files = Vec::new();
            if !invocation.mcp_servers.is_empty() {
                scratch_files.push(build_mcp_json_scratch_file(&invocation.mcp_servers));
                args.push("--mcp-config".to_owned());
                args.push(
                    invocation
                        .scratch_dir
                        .join("mcp.json")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            args.push("--".to_owned());
            args.push(invocation.prompt.clone());

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                scratch_files,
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
    use super::ClaudeCodeHarness;
    use crate::classes::tests::assert_caps_match;

    #[test]
    fn claude_capabilities_match_behavior() {
        assert_caps_match(
            &ClaudeCodeHarness,
            include_str!("../../../../tests/fixtures/streams/claude.jsonl"),
            &[],
        );
    }
}

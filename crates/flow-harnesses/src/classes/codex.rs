use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine, HarnessId,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    build_mcp_json_scratch_file, combine_system_and_task, ev_conversation, ev_reasoning, ev_text,
    impl_cli_harness_backend, parse_structured_or_text_line, trimmed_effort, trimmed_model,
};
use crate::parser::{
    error_events, first_non_empty_str, map_usage_fields, parse_generic_json_events, value_summary,
};

/// Concrete `CliHarnessBackend` implementation for Codex (`codex`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodexHarness;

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
                reasoning_stream: true,
                mcp: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["exec".to_owned(), "--json".to_owned()];
            if let Some(model) = trimmed_model(invocation) {
                args.push("--model".to_owned());
                args.push(model.to_owned());
            }
            if let Some(level) = trimmed_effort(invocation) {
                args.push("-c".to_owned());
                args.push(format!("model_reasoning_effort=\"{level}\""));
            }
            let p = &invocation.permissions;
            if p.read || p.edit || p.shell || p.web {
                args.push("--sandbox".to_owned());
                args.push(if p.edit || p.shell {
                    "workspace-write".to_owned()
                } else {
                    "read-only".to_owned()
                });
            }
            let mut scratch_files = Vec::new();
            if !invocation.mcp_servers.is_empty() {
                scratch_files.push(build_mcp_json_scratch_file(&invocation.mcp_servers));
                let mcp_path = invocation.scratch_dir.join("mcp.json");
                let escaped = serde_json::to_string(&mcp_path.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| "\"mcp.json\"".to_owned());
                args.push("-c".to_owned());
                args.push(format!("mcp_config={escaped}"));
            }
            let combined_prompt =
                combine_system_and_task(&invocation.system_prompt, &invocation.prompt);
            args.push("--".to_owned());
            args.push(combined_prompt);

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                scratch_files,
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
        Some("thread.started") => {
            ev_conversation(first_non_empty_str(map, &["thread_id", "session_id"]))
        }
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
        Some(other) => vec![HarnessStreamEvent::Unknown {
            kind: format!(
                "{}:{other}",
                if completed {
                    "item.completed"
                } else {
                    "item.started"
                }
            ),
        }],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::CodexHarness;
    use crate::classes::tests::assert_caps_match;

    #[test]
    fn codex_capabilities_match_behavior() {
        assert_caps_match(
            &CodexHarness,
            include_str!("../../../../tests/fixtures/streams/codex.jsonl"),
            &[],
        );
    }
}

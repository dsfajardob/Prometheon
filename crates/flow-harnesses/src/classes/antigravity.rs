use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    command_spec, ev_conversation, impl_cli_harness_backend, parse_structured_or_text_line,
    push_optional_flags,
};
use crate::parser::{error_events, first_non_empty_str, map_usage_fields, parse_generic_json_events};

/// Concrete `CliHarnessBackend` implementation for Antigravity (`agy`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AntigravityHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for AntigravityHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::Antigravity
        }

        fn class_name(&self) -> &'static str {
            "AntigravityHarness"
        }

        fn display_name(&self) -> &'static str {
            "Antigravity"
        }

        fn binary_name(&self) -> &'static str {
            "agy"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "nano-banana".to_owned(),
                "worktree-aware".to_owned(),
                "subagents".to_owned(),
            ]
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            vec![
                command_spec(
                    "/status",
                    "Session & Quota Status",
                    "Inspect active Antigravity workspace, model, and subscription status",
                    "agy status",
                    true,
                ),
                command_spec(
                    "/usage",
                    "Usage & Rolling Windows",
                    "Show 5h and weekly token/quota usage windows",
                    "agy usage",
                    true,
                ),
                command_spec(
                    "/nano-banana",
                    "Nano Banana Asset Gen",
                    "Generate or edit visual assets via Nano Banana",
                    "agy --skill image-generator",
                    true,
                ),
                command_spec(
                    "/compact",
                    "Compact Context",
                    "Summarize and compact active conversation context",
                    "agy compact",
                    true,
                ),
                command_spec(
                    "/plan",
                    "Step-by-Step Plan",
                    "Draft an execution plan before modifying files",
                    "agy plan",
                    true,
                ),
                command_spec(
                    "/boost",
                    "Deep Review Boost",
                    "Multi-perspective architectural analysis and verification",
                    "agy boost",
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
            push_optional_flags(&mut args, invocation, "--effort", "--system-prompt");
            args.push(invocation.prompt.clone());

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_antigravity_json)
        }
    }
}

fn parse_antigravity_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    if map.contains_key("type")
        || (!map.contains_key("status")
            && !map.contains_key("response")
            && !map.contains_key("conversation_id"))
    {
        return parse_generic_json_events(map, trimmed, source);
    }

    let mut events = ev_conversation(first_non_empty_str(map, &["conversation_id"]));
    if let Some(u) = map.get("usage").and_then(Value::as_object) {
        events.extend(map_usage_fields(
            u,
            UsageScope::Total,
            ("input_tokens", "output_tokens"),
            u.get("cache_read_tokens").and_then(Value::as_u64),
            u.get("thinking_tokens").and_then(Value::as_u64),
            None,
        ));
    }

    if map
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| status != "SUCCESS")
    {
        events.extend(error_events(map, trimmed));
    } else if source == StreamSource::Stdout {
        let text = map
            .get("response")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        events.push(HarnessStreamEvent::Result {
            text,
            json: Some(Value::Object(map.clone())),
        });
    }
    events
}

use std::path::PathBuf;

use flow_contracts::{
    AgentInvocation, AssetKind, CliHarnessBackend, CliProviderId, HarnessCommandLine,
    HarnessCommandSpec, HarnessStreamEvent, StreamSource,
};
use serde_json::{Map, Value};

use super::{
    command_spec, impl_cli_harness_backend, parse_common_agent_json_event,
    parse_structured_or_text_line, push_optional_flags,
};
use crate::parser::{first_non_empty_str, parse_generic_json_events};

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
            let mut args = vec!["--print".to_owned()];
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
    match map.get("type").and_then(Value::as_str) {
        Some("asset") => first_non_empty_str(map, &["path", "file"])
            .map(|path| HarnessStreamEvent::Asset {
                path: PathBuf::from(path),
                kind: map.get("kind").and_then(Value::as_str).and_then(parse_asset_kind),
            })
            .into_iter()
            .collect(),
        Some("assistant") => first_non_empty_str(map, &["text", "content"])
            .map(|text| HarnessStreamEvent::Text {
                text: text.to_owned(),
            })
            .into_iter()
            .collect(),
        Some(kind) => {
            parse_common_agent_json_event(kind, map)
                .unwrap_or_else(|| parse_generic_json_events(map, trimmed, source))
        }
        None => parse_generic_json_events(map, trimmed, source),
    }
}

fn parse_asset_kind(raw: &str) -> Option<AssetKind> {
    match raw.to_ascii_lowercase().as_str() {
        "image" => Some(AssetKind::Image),
        "video" => Some(AssetKind::Video),
        "model3d" | "model_3d" => Some(AssetKind::Model3d),
        "text" => Some(AssetKind::Text),
        "code" => Some(AssetKind::Code),
        "log" => Some(AssetKind::Log),
        "binary" => Some(AssetKind::Binary),
        _ => None,
    }
}

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
    HarnessStreamEvent, StreamSource,
};

use super::{command_spec, impl_cli_harness_backend, push_optional_flags};
use crate::parser::parse_generic_stream_line;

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
            parse_generic_stream_line(line, source)
        }
    }
}

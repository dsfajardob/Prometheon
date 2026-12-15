use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
    HarnessStreamEvent, StreamSource,
};

use super::{command_spec, impl_cli_harness_backend, push_optional_flags};
use crate::parser::parse_generic_stream_line;

/// Concrete `CliHarnessBackend` implementation for Hermes (`hermes`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HermesHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for HermesHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::Hermes
        }

        fn class_name(&self) -> &'static str {
            "HermesHarness"
        }

        fn display_name(&self) -> &'static str {
            "Hermes"
        }

        fn binary_name(&self) -> &'static str {
            "hermes"
        }

        fn capabilities(&self) -> Vec<String> {
            vec!["raw-cli".to_owned(), "slash-commands".to_owned()]
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            vec![
                command_spec(
                    "/status",
                    "Hermes Status",
                    "Inspect active Hermes session and model configuration",
                    "hermes status",
                    true,
                ),
                command_spec(
                    "/usage",
                    "Usage & Quota",
                    "Show Hermes token usage and rate limits",
                    "hermes usage",
                    true,
                ),
                command_spec(
                    "/doctor",
                    "Hermes Doctor",
                    "Check Hermes host binary and workspace prerequisites",
                    "hermes doctor",
                    true,
                ),
            ]
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["chat".to_owned()];
            push_optional_flags(&mut args, invocation, "--effort", "--system-prompt");
            args.push("--query".to_owned());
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

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, impl_cli_harness_backend, push_optional_flags};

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
    }
}

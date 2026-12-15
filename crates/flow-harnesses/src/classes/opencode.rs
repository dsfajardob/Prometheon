use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
};

use super::{impl_cli_harness_backend, push_optional_flags};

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
            Vec::new()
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

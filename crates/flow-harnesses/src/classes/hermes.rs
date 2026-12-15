use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
};

use super::{impl_cli_harness_backend, push_optional_flags};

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
            Vec::new()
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
    }
}

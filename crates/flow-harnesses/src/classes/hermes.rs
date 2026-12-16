use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine, HarnessId,
    HarnessStreamEvent, StreamSource,
};

use super::{collect_tool_permission_labels, impl_cli_harness_backend, push_optional_flags};
use crate::parser::parse_generic_stream_line;

/// Concrete `CliHarnessBackend` implementation for Hermes (`hermes`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HermesHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for HermesHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("Hermes")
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

        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                system_prompt: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["chat".to_owned()];
            push_optional_flags(
                &mut args,
                invocation,
                Some("--effort"),
                Some("--system-prompt"),
            );
            let tools = collect_tool_permission_labels(&invocation.permissions, "shell");
            if !tools.is_empty() {
                args.push("--tools".to_owned());
                args.push(tools.join(","));
            }
            args.push(format!("--query={}", invocation.prompt));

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

#[cfg(test)]
mod tests {
    use super::HermesHarness;
    use crate::classes::tests::assert_caps_match;

    #[test]
    fn hermes_capabilities_match_behavior() {
        assert_caps_match(
            &HermesHarness,
            include_str!("../../../../tests/fixtures/streams/hermes.txt"),
            &[],
        );
    }
}

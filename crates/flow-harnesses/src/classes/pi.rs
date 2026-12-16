use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine, HarnessId,
    HarnessStreamEvent, StreamSource,
};

use super::{collect_tool_permission_labels, impl_cli_harness_backend, push_optional_flags};
use crate::parser::parse_generic_stream_line;

/// Concrete `CliHarnessBackend` implementation for Pi (`pi`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PiHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for PiHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("Pi")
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

        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                system_prompt: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["--print".to_owned()];
            push_optional_flags(
                &mut args,
                invocation,
                Some("--thinking"),
                Some("--system-prompt"),
            );
            let tools = collect_tool_permission_labels(&invocation.permissions, "bash");
            if !tools.is_empty() {
                args.push("--tools".to_owned());
                args.push(tools.join(","));
            }

            // Pi parses `@...` positional arguments as file references even after `--`;
            // in `--print` mode it reads piped stdin verbatim as the prompt message.
            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                stdin: Some(invocation.prompt.clone()),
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
    use super::PiHarness;
    use crate::classes::tests::assert_caps_match;

    #[test]
    fn pi_capabilities_match_behavior() {
        assert_caps_match(
            &PiHarness,
            include_str!("../../../../tests/fixtures/streams/pi.txt"),
            &[],
        );
    }
}

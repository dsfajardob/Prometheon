use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine, HarnessId,
    HarnessStreamEvent, StreamSource,
};

use super::{impl_cli_harness_backend, push_optional_flags};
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

#[cfg(test)]
mod tests {
    use flow_contracts::{ConversationMode, McpServerSpec};

    use super::*;
    use crate::classes::legacy_invocation;

    #[test]
    fn pi_capabilities_match_behavior() {
        let h = PiHarness;
        let caps = h.harness_capabilities();
        let base = legacy_invocation("", None, "", "task");
        let cmd = h.build_invocation(&base);
        let sys = h.build_invocation(&legacy_invocation("", None, "rules", "task"));
        let evs: Vec<_> = include_str!("../../../../tests/fixtures/streams/pi.txt")
            .lines()
            .flat_map(|l| h.parse_stream_line(l, StreamSource::Stdout))
            .collect();
        let resume = h.build_invocation(&AgentInvocation {
            conversation: ConversationMode::Resume { conversation_id: "c1".into() },
            ..base.clone()
        });
        let fork = h.build_invocation(&AgentInvocation {
            conversation: ConversationMode::Fork { conversation_id: "c1".into() },
            ..base.clone()
        });
        let mcp = h.build_invocation(&AgentInvocation {
            mcp_servers: vec![McpServerSpec {
                name: "s".into(),
                command: "c".into(),
                args: Vec::new(),
                env_names: Vec::new(),
            }],
            ..base
        });

        let has_json = cmd.args.iter().any(|a| a == "--json" || a == "json")
            && evs.iter().any(|e| !matches!(e, HarnessStreamEvent::Text { .. }));
        let has_sys = sys.args.windows(2).any(|w| w == ["--system-prompt", "rules"])
            && sys.args.iter().any(|a| a == "task");
        let has_reason = evs.iter().any(|e| matches!(e, HarnessStreamEvent::Reasoning { .. }));
        let has_asset = evs.iter().any(|e| matches!(e, HarnessStreamEvent::Asset { .. }));
        let has_parser = !h.output_parsers().is_empty();

        let checks = [
            ("structured_stream", caps.structured_stream, has_json),
            ("system_prompt", caps.system_prompt, has_sys),
            ("resume", caps.resume, resume != cmd),
            ("fork", caps.fork, fork != cmd),
            ("reasoning_stream", caps.reasoning_stream, has_reason),
            ("mcp", caps.mcp, mcp != cmd),
            ("sub_agents", caps.sub_agents, false),
            ("plan_windows", caps.plan_windows, has_parser),
            ("list_models", caps.list_models, has_parser),
            ("asset_generation", caps.asset_generation, has_asset),
        ];
        for (flag, declared, justified) in checks {
            assert_eq!(declared, justified, "PiHarness.{flag}");
        }
    }
}

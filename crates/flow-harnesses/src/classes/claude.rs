use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
};

use super::{impl_cli_harness_backend, push_optional_flags};

/// Concrete `CliHarnessBackend` implementation for Claude Code (`claude`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClaudeCodeHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for ClaudeCodeHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::ClaudeCode
        }

        fn class_name(&self) -> &'static str {
            "ClaudeCodeHarness"
        }

        fn display_name(&self) -> &'static str {
            "Claude Code"
        }

        fn binary_name(&self) -> &'static str {
            "claude"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "mcp".to_owned(),
                "worktree-aware".to_owned(),
            ]
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            Vec::new()
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec![
                "--print".to_owned(),
                "--output-format".to_owned(),
                "json".to_owned(),
            ];
            push_optional_flags(&mut args, invocation, "--effort", "--append-system-prompt");
            args.push(invocation.prompt.clone());

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }
    }
}

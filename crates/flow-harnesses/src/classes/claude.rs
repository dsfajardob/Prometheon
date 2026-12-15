use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, impl_cli_harness_backend, push_optional_flags};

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
            vec![
                command_spec(
                    "/status",
                    "Session & Auth Status",
                    "Inspect active Claude Code session, model, and subscription status",
                    "claude status",
                    true,
                ),
                command_spec(
                    "/usage",
                    "Usage & Rate Windows",
                    "Show current Claude subscription usage and rolling limits",
                    "claude usage",
                    true,
                ),
                command_spec(
                    "/cost",
                    "Session Token Cost",
                    "Display token usage breakdown for the active session",
                    "claude cost",
                    true,
                ),
                command_spec(
                    "/doctor",
                    "Environment Doctor",
                    "Run Claude Code host environment and CLI health diagnostics",
                    "claude doctor",
                    true,
                ),
                command_spec(
                    "/compact",
                    "Compact Context",
                    "Summarize and compact the active conversation window",
                    "claude compact",
                    true,
                ),
                command_spec(
                    "/mcp",
                    "MCP Servers",
                    "Inspect connected Model Context Protocol servers",
                    "claude mcp list",
                    true,
                ),
            ]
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

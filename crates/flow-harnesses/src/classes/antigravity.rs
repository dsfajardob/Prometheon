use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, impl_cli_harness_backend, push_optional_flags};

/// Concrete `CliHarnessBackend` implementation for Antigravity (`agy`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AntigravityHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for AntigravityHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::Antigravity
        }

        fn class_name(&self) -> &'static str {
            "AntigravityHarness"
        }

        fn display_name(&self) -> &'static str {
            "Antigravity"
        }

        fn binary_name(&self) -> &'static str {
            "agy"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "nano-banana".to_owned(),
                "worktree-aware".to_owned(),
                "subagents".to_owned(),
            ]
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            vec![
                command_spec(
                    "/status",
                    "Session & Quota Status",
                    "Inspect active Antigravity workspace, model, and subscription status",
                    "agy status",
                    true,
                ),
                command_spec(
                    "/usage",
                    "Usage & Rolling Windows",
                    "Show 5h and weekly token/quota usage windows",
                    "agy usage",
                    true,
                ),
                command_spec(
                    "/nano-banana",
                    "Nano Banana Asset Gen",
                    "Generate or edit visual assets via Nano Banana",
                    "agy --skill image-generator",
                    true,
                ),
                command_spec(
                    "/compact",
                    "Compact Context",
                    "Summarize and compact active conversation context",
                    "agy compact",
                    true,
                ),
                command_spec(
                    "/plan",
                    "Step-by-Step Plan",
                    "Draft an execution plan before modifying files",
                    "agy plan",
                    true,
                ),
                command_spec(
                    "/boost",
                    "Deep Review Boost",
                    "Multi-perspective architectural analysis and verification",
                    "agy boost",
                    true,
                ),
            ]
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["--print".to_owned()];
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

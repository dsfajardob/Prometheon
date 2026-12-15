use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderId, HarnessCommandLine, HarnessCommandSpec,
};

use super::{effort_cli_value, impl_cli_harness_backend, trimmed_model};

/// Concrete `CliHarnessBackend` implementation for Codex (`codex`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodexHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for CodexHarness {
        fn provider_id(&self) -> CliProviderId {
            CliProviderId::Codex
        }

        fn class_name(&self) -> &'static str {
            "CodexHarness"
        }

        fn display_name(&self) -> &'static str {
            "Codex"
        }

        fn binary_name(&self) -> &'static str {
            "codex"
        }

        fn capabilities(&self) -> Vec<String> {
            vec![
                "raw-cli".to_owned(),
                "slash-commands".to_owned(),
                "sandbox-exec".to_owned(),
                "worktree-aware".to_owned(),
            ]
        }

        fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
            Vec::new()
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["exec".to_owned(), "--json".to_owned()];
            if let Some(model) = trimmed_model(invocation) {
                args.push("--model".to_owned());
                args.push(model.to_owned());
            }
            if let Some(level) = invocation.effort {
                args.push("-c".to_owned());
                args.push(format!(
                    "model_reasoning_effort=\"{}\"",
                    effort_cli_value(level)
                ));
            }
            let combined_prompt = if invocation.system_prompt.trim().is_empty() {
                invocation.prompt.clone()
            } else {
                format!("{}\n\n{}", invocation.system_prompt, invocation.prompt)
            };
            args.push(combined_prompt);

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }
    }
}

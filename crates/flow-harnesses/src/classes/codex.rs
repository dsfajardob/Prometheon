use std::path::Path;

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentInvocation, CliHarnessBackend, CliProviderId, ContractResult, EffortLevel,
    ExecuteHarnessCommandResponse, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, effort_cli_value, execute_backend_command, legacy_invocation};

/// Concrete `CliHarnessBackend` implementation for Codex (`codex`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodexHarness;

#[async_trait]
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
        vec![
            command_spec(
                "/status",
                "Codex Status",
                "Inspect active Codex model, reasoning effort, and session state",
                "codex status",
                true,
            ),
            command_spec(
                "/usage",
                "Usage & Quota",
                "Show Codex CLI usage and subscription quota status",
                "codex usage",
                true,
            ),
            command_spec(
                "/diff",
                "Worktree Diff",
                "Inspect pending git worktree diff produced by Codex",
                "codex diff",
                true,
            ),
            command_spec(
                "/approvals",
                "Approval Policy",
                "Inspect Codex sandbox execution and approval posture",
                "codex approvals",
                true,
            ),
            command_spec(
                "/compact",
                "Compact Context",
                "Summarize active Codex thread history",
                "codex compact",
                true,
            ),
        ]
    }

    fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
        let mut args = vec!["exec".to_owned(), "--json".to_owned()];
        if let Some(model) = invocation
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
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
        args.extend(invocation.extra_args.iter().cloned());

        HarnessCommandLine {
            program: self.binary_name().to_owned(),
            args,
            ..HarnessCommandLine::default()
        }
    }

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortLevel>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        _capabilities: &[String],
    ) -> Vec<String> {
        self.build_invocation(&legacy_invocation(
            model,
            effort,
            system_prompt,
            rendered_main_prompt,
        ))
        .args
    }

    async fn execute_personalized_command(
        &self,
        agent_id: &AgentId,
        command: &str,
        extra_args: Option<&str>,
        resolved_binary: Option<&Path>,
    ) -> ContractResult<ExecuteHarnessCommandResponse> {
        execute_backend_command(self, agent_id, command, extra_args, resolved_binary).await
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::EnvChanges;

    use super::*;

    #[test]
    fn golden_invocation_preserves_codex_args_byte_for_byte() {
        let cmd = CodexHarness.build_invocation(&legacy_invocation(
            " gpt-5.4 ",
            Some(EffortLevel::Medium),
            "Keep functions pure.",
            "Refactor scheduler.",
        ));

        assert_eq!(
            cmd,
            HarnessCommandLine {
                program: "codex".to_owned(),
                args: vec![
                    "exec".to_owned(),
                    "--json".to_owned(),
                    "--model".to_owned(),
                    "gpt-5.4".to_owned(),
                    "-c".to_owned(),
                    "model_reasoning_effort=\"medium\"".to_owned(),
                    "Keep functions pure.\n\nRefactor scheduler.".to_owned(),
                ],
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
                stdin: None,
            }
        );
    }

    #[test]
    fn golden_invocation_omits_optional_codex_flags_when_blank() {
        let cmd = CodexHarness.build_invocation(&legacy_invocation("", None, "  ", "Write tests"));

        assert_eq!(cmd.program, "codex");
        assert_eq!(cmd.args, vec!["exec", "--json", "Write tests"]);
    }
}

use std::path::Path;

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentInvocation, CliHarnessBackend, CliProviderId, ContractResult, EffortLevel,
    ExecuteHarnessCommandResponse, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, effort_cli_value, execute_backend_command, legacy_invocation};

/// Concrete `CliHarnessBackend` implementation for Antigravity (`agy`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AntigravityHarness;

#[async_trait]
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
            args.push("--effort".to_owned());
            args.push(effort_cli_value(level).to_owned());
        }
        if !invocation.system_prompt.trim().is_empty() {
            args.push("--system-prompt".to_owned());
            args.push(invocation.system_prompt.clone());
        }
        args.push(invocation.prompt.clone());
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
    fn golden_invocation_preserves_antigravity_args_byte_for_byte() {
        let cmd = AntigravityHarness.build_invocation(&legacy_invocation(
            " gemini-4-carbon ",
            Some(EffortLevel::Max),
            "Follow DESIGN.md.\n",
            "Generate hero banner.",
        ));

        assert_eq!(
            cmd,
            HarnessCommandLine {
                program: "agy".to_owned(),
                args: vec![
                    "--print".to_owned(),
                    "--model".to_owned(),
                    "gemini-4-carbon".to_owned(),
                    "--effort".to_owned(),
                    "max".to_owned(),
                    "--system-prompt".to_owned(),
                    "Follow DESIGN.md.\n".to_owned(),
                    "Generate hero banner.".to_owned(),
                ],
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
                stdin: None,
            }
        );
    }

    #[test]
    fn golden_invocation_omits_optional_antigravity_flags_when_blank() {
        let cmd =
            AntigravityHarness.build_invocation(&legacy_invocation("  ", None, " \n\t ", "Ping"));

        assert_eq!(cmd.program, "agy");
        assert_eq!(cmd.args, vec!["--print", "Ping"]);
    }
}

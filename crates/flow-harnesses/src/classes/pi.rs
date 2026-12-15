use std::path::Path;

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentInvocation, CliHarnessBackend, CliProviderId, ContractResult, EffortLevel,
    ExecuteHarnessCommandResponse, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, effort_cli_value, execute_backend_command, legacy_invocation};

/// Concrete `CliHarnessBackend` implementation for Pi (`pi`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PiHarness;

#[async_trait]
impl CliHarnessBackend for PiHarness {
    fn provider_id(&self) -> CliProviderId {
        CliProviderId::Pi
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

    fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
        vec![
            command_spec(
                "/status",
                "Pi Session Status",
                "Inspect active Pi minimal-agent session and model",
                "pi status",
                true,
            ),
            command_spec(
                "/usage",
                "Usage & Tokens",
                "Show Pi token usage and quota state",
                "pi usage",
                true,
            ),
            command_spec(
                "/model",
                "Select Model",
                "Inspect or switch the active Pi model configuration",
                "pi model",
                true,
            ),
            command_spec(
                "/session",
                "Session Info",
                "Show active Pi session metadata and checkpoint status",
                "pi session",
                true,
            ),
            command_spec(
                "/tree",
                "Session Tree",
                "Inspect Pi conversation branching tree",
                "pi tree",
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
            args.push("--thinking".to_owned());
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
    fn golden_invocation_preserves_pi_args_byte_for_byte() {
        let cmd = PiHarness.build_invocation(&legacy_invocation(
            " pi-default ",
            Some(EffortLevel::Low),
            "Be concise.",
            "Audit module.",
        ));

        assert_eq!(
            cmd,
            HarnessCommandLine {
                program: "pi".to_owned(),
                args: vec![
                    "--print".to_owned(),
                    "--model".to_owned(),
                    "pi-default".to_owned(),
                    "--thinking".to_owned(),
                    "low".to_owned(),
                    "--system-prompt".to_owned(),
                    "Be concise.".to_owned(),
                    "Audit module.".to_owned(),
                ],
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
                stdin: None,
            }
        );
    }

    #[test]
    fn golden_invocation_omits_optional_pi_flags_when_blank() {
        let cmd = PiHarness.build_invocation(&legacy_invocation(" ", None, "", "Audit module."));

        assert_eq!(cmd.program, "pi");
        assert_eq!(cmd.args, vec!["--print", "Audit module."]);
    }
}

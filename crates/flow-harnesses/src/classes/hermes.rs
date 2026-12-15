use std::path::Path;

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentInvocation, CliHarnessBackend, CliProviderId, ContractResult, EffortLevel,
    ExecuteHarnessCommandResponse, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, effort_cli_value, execute_backend_command, legacy_invocation};

/// Concrete `CliHarnessBackend` implementation for Hermes (`hermes`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HermesHarness;

#[async_trait]
impl CliHarnessBackend for HermesHarness {
    fn provider_id(&self) -> CliProviderId {
        CliProviderId::Hermes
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

    fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
        vec![
            command_spec(
                "/status",
                "Hermes Status",
                "Inspect active Hermes session and model configuration",
                "hermes status",
                true,
            ),
            command_spec(
                "/usage",
                "Usage & Quota",
                "Show Hermes token usage and rate limits",
                "hermes usage",
                true,
            ),
            command_spec(
                "/doctor",
                "Hermes Doctor",
                "Check Hermes host binary and workspace prerequisites",
                "hermes doctor",
                true,
            ),
        ]
    }

    fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
        let mut args = vec!["chat".to_owned()];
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
        args.push("--query".to_owned());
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
    fn golden_invocation_preserves_hermes_args_byte_for_byte() {
        let cmd = HermesHarness.build_invocation(&legacy_invocation(
            " hermes-4 ",
            Some(EffortLevel::High),
            "Stay deterministic.",
            "Check invariants.",
        ));

        assert_eq!(
            cmd,
            HarnessCommandLine {
                program: "hermes".to_owned(),
                args: vec![
                    "chat".to_owned(),
                    "--model".to_owned(),
                    "hermes-4".to_owned(),
                    "--effort".to_owned(),
                    "high".to_owned(),
                    "--system-prompt".to_owned(),
                    "Stay deterministic.".to_owned(),
                    "--query".to_owned(),
                    "Check invariants.".to_owned(),
                ],
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
                stdin: None,
            }
        );
    }

    #[test]
    fn golden_invocation_omits_optional_hermes_flags_when_blank() {
        let cmd = HermesHarness.build_invocation(&legacy_invocation(
            "  ",
            None,
            "\t",
            "Check invariants.",
        ));

        assert_eq!(cmd.program, "hermes");
        assert_eq!(cmd.args, vec!["chat", "--query", "Check invariants."]);
    }
}

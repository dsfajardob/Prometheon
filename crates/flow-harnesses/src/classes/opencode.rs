use std::path::Path;

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentInvocation, CliHarnessBackend, CliProviderId, ContractResult, EffortLevel,
    ExecuteHarnessCommandResponse, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, effort_cli_value, execute_backend_command, legacy_invocation};

/// Concrete `CliHarnessBackend` implementation for OpenCode (`opencode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenCodeHarness;

#[async_trait]
impl CliHarnessBackend for OpenCodeHarness {
    fn provider_id(&self) -> CliProviderId {
        CliProviderId::OpenCode
    }

    fn class_name(&self) -> &'static str {
        "OpenCodeHarness"
    }

    fn display_name(&self) -> &'static str {
        "OpenCode"
    }

    fn binary_name(&self) -> &'static str {
        "opencode"
    }

    fn capabilities(&self) -> Vec<String> {
        vec![
            "raw-cli".to_owned(),
            "slash-commands".to_owned(),
            "local-models".to_owned(),
            "sessions".to_owned(),
        ]
    }

    fn supported_commands(&self) -> Vec<HarnessCommandSpec> {
        vec![
            command_spec(
                "/status",
                "OpenCode Status",
                "Inspect active OpenCode session and local model runtime",
                "opencode status",
                true,
            ),
            command_spec(
                "/usage",
                "Usage & Tokens",
                "Show OpenCode token consumption and quota windows",
                "opencode usage",
                true,
            ),
            command_spec(
                "/models",
                "Available Models",
                "List OpenCode local and host-configured models",
                "opencode models",
                true,
            ),
            command_spec(
                "/sessions",
                "List Sessions",
                "Inspect stored OpenCode sessions",
                "opencode sessions",
                true,
            ),
            command_spec(
                "/share",
                "Export Session",
                "Preview or export local OpenCode session summary",
                "opencode share",
                true,
            ),
        ]
    }

    fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
        let mut args = vec!["run".to_owned(), "--format".to_owned(), "json".to_owned()];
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
    fn golden_invocation_preserves_opencode_args_byte_for_byte() {
        let cmd = OpenCodeHarness.build_invocation(&legacy_invocation(
            " qwen3.5-coder ",
            Some(EffortLevel::High),
            "Prefer small functions.",
            "Implement parser.",
        ));

        assert_eq!(
            cmd,
            HarnessCommandLine {
                program: "opencode".to_owned(),
                args: vec![
                    "run".to_owned(),
                    "--format".to_owned(),
                    "json".to_owned(),
                    "--model".to_owned(),
                    "qwen3.5-coder".to_owned(),
                    "--effort".to_owned(),
                    "high".to_owned(),
                    "--system-prompt".to_owned(),
                    "Prefer small functions.".to_owned(),
                    "Implement parser.".to_owned(),
                ],
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
                stdin: None,
            }
        );
    }

    #[test]
    fn golden_invocation_omits_optional_opencode_flags_when_blank() {
        let cmd = OpenCodeHarness.build_invocation(&legacy_invocation(
            "",
            None,
            "  ",
            "Implement parser.",
        ));

        assert_eq!(cmd.program, "opencode");
        assert_eq!(
            cmd.args,
            vec!["run", "--format", "json", "Implement parser."]
        );
    }
}

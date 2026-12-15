use std::path::Path;

use async_trait::async_trait;
use flow_contracts::{
    AgentId, AgentInvocation, CliHarnessBackend, CliProviderId, ContractResult, EffortLevel,
    ExecuteHarnessCommandResponse, HarnessCommandLine, HarnessCommandSpec,
};

use super::{command_spec, effort_cli_value, execute_backend_command, legacy_invocation};

/// Concrete `CliHarnessBackend` implementation for Claude Code (`claude`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClaudeCodeHarness;

#[async_trait]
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
            args.push("--append-system-prompt".to_owned());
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
    fn golden_invocation_preserves_claude_args_byte_for_byte() {
        let cmd = ClaudeCodeHarness.build_invocation(&legacy_invocation(
            " claude-sonnet-4-6 ",
            Some(EffortLevel::High),
            "You are a disciplined Rust engineer.\n",
            "Generate a concise summary deliverable.",
        ));

        assert_eq!(
            cmd,
            HarnessCommandLine {
                program: "claude".to_owned(),
                args: vec![
                    "--print".to_owned(),
                    "--output-format".to_owned(),
                    "json".to_owned(),
                    "--model".to_owned(),
                    "claude-sonnet-4-6".to_owned(),
                    "--effort".to_owned(),
                    "high".to_owned(),
                    "--append-system-prompt".to_owned(),
                    "You are a disciplined Rust engineer.\n".to_owned(),
                    "Generate a concise summary deliverable.".to_owned(),
                ],
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
                stdin: None,
            }
        );
    }

    #[test]
    fn golden_invocation_omits_optional_claude_flags_when_blank() {
        let cmd = ClaudeCodeHarness.build_invocation(&legacy_invocation(
            "   ",
            None,
            "  \n ",
            "Write tests",
        ));

        assert_eq!(cmd.program, "claude");
        assert_eq!(
            cmd.args,
            vec!["--print", "--output-format", "json", "Write tests"]
        );
    }
}

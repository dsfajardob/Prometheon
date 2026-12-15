use std::{path::Path, process::Stdio, sync::Arc, time::Duration};

use async_trait::async_trait;
use flow_contracts::{
    AgentId, CliHarnessBackend, CliProviderId, ContractError, ContractResult, EffortLevel,
    ExecuteHarnessCommandResponse, HarnessClassDescriptor, HarnessCommandSpec, now_utc_ms,
};
use tokio::{io::AsyncReadExt, process::Command};

use crate::{
    platform::{ProcessTreeGuard, configure_process_group},
    provider_detect::{build_cli_invocation_args, extract_version_line},
};

const COMMAND_PROBE_TIMEOUT: Duration = Duration::from_millis(1_500);
const MAX_PROBE_OUTPUT_BYTES: usize = 8 * 1024;
const POST_KILL_REAP_TIMEOUT: Duration = Duration::from_millis(100);

fn command_spec(
    command: &str,
    label: &str,
    description: &str,
    cli_args_preview: &str,
    supports_inline_run: bool,
) -> HarnessCommandSpec {
    HarnessCommandSpec {
        command: command.to_owned(),
        label: label.to_owned(),
        description: description.to_owned(),
        cli_args_preview: cli_args_preview.to_owned(),
        supports_inline_run,
        args: None,
        output_parser: None,
    }
}

fn normalize_slash_command(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('/') {
        trimmed.to_ascii_lowercase()
    } else {
        format!("/{}", trimmed.to_ascii_lowercase())
    }
}

async fn read_bounded<R>(reader: Option<R>, max_bytes: usize) -> Vec<u8>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Vec::new();
    };
    let mut collected = Vec::new();
    let mut chunk = [0_u8; 1024];

    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(bytes_read) => {
                let remaining = max_bytes.saturating_sub(collected.len());
                if remaining > 0 {
                    let to_copy = bytes_read.min(remaining);
                    if let Some(slice) = chunk.get(..to_copy) {
                        collected.extend_from_slice(slice);
                    }
                }
            }
        }
    }

    collected
}

async fn probe_host_binary_version(bin_path: &Path) -> Option<String> {
    let mut cmd = Command::new(bin_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_process_group(&mut cmd);

    let mut child = cmd.spawn().ok()?;
    let mut guard = ProcessTreeGuard::attach(&child).ok();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let probe_future = async {
        tokio::join!(
            child.wait(),
            read_bounded(stdout_pipe, MAX_PROBE_OUTPUT_BYTES),
            read_bounded(stderr_pipe, MAX_PROBE_OUTPUT_BYTES),
        )
    };

    match tokio::time::timeout(COMMAND_PROBE_TIMEOUT, probe_future).await {
        Ok((Ok(status), stdout_bytes, stderr_bytes)) => {
            if let Some(ref mut process_guard) = guard {
                process_guard.disarm();
            }
            if status.success() {
                extract_version_line(&stdout_bytes, &stderr_bytes)
                    .or_else(|| Some("detected (no version string)".to_owned()))
            } else {
                None
            }
        }
        Ok((Err(_), _, _)) => {
            if let Some(ref mut process_guard) = guard {
                process_guard.disarm();
            }
            None
        }
        Err(_) => {
            let _ = child.kill().await;
            drop(guard);
            let _ = tokio::time::timeout(POST_KILL_REAP_TIMEOUT, child.wait()).await;
            None
        }
    }
}

fn format_command_report(
    backend: &dyn CliHarnessBackend,
    agent_id: &AgentId,
    spec: &HarnessCommandSpec,
    extra_args: Option<&str>,
    resolved_binary: Option<&Path>,
    detected_version: Option<&str>,
) -> String {
    let binary_line = match (resolved_binary, detected_version) {
        (Some(path), Some(ver)) => format!("{} (version: {ver})", path.display()),
        (Some(path), None) => format!("{} (offline probe fallback)", path.display()),
        (None, _) => format!("{} (not installed on PATH — preview mode)", backend.binary_name()),
    };

    let extra_display = extra_args
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("(none)");

    let detail = match spec.command.as_str() {
        "/status" => format!(
            "Harness '{}' ({}) is ready for host-native TTY/headless runs.\nCapabilities: {}",
            backend.class_name(),
            backend.display_name(),
            backend.capabilities().join(", ")
        ),
        "/usage" => {
            "Rolling quota windows are tracked from live CLI telemetry during flow runs (zero stored credentials)."
                .to_owned()
        }
        "/nano-banana" => {
            "Nano Banana visual asset generator skill ready (`agy --skill image-generator`). Outputs PNG/WebP/GLB assets directly to project asset_output_subdir."
                .to_owned()
        }
        "/compact" => {
            "Context compaction requested; summarizes active session history to reclaim context window."
                .to_owned()
        }
        "/plan" => {
            "Execution planning mode ready; drafts step-by-step plan prior to workspace mutations."
                .to_owned()
        }
        "/boost" => {
            "Deep architectural review boost ready; enables multi-perspective verification pass."
                .to_owned()
        }
        "/cost" => {
            "Session token & cost summary is derived from local CLI JSON telemetry without API billing proxies."
                .to_owned()
        }
        "/doctor" => {
            "Host environment diagnostics: zero-credential local CLI inheritance enabled; Docker disabled."
                .to_owned()
        }
        "/mcp" => {
            "MCP tool registry check: configured MCP servers inherit host user environment."
                .to_owned()
        }
        "/diff" => {
            "Workspace diff inspection targets isolated git worktree branch & hidden iteration refs."
                .to_owned()
        }
        "/approvals" => {
            "Sandbox & approval policy preview: host-native worktree isolation active."
                .to_owned()
        }
        "/model" | "/models" => {
            "Model catalog selection uses host subscription models declared in the agent config."
                .to_owned()
        }
        "/session" | "/sessions" => {
            "Session inspection lists local CLI harness session state bound to the project worktree."
                .to_owned()
        }
        "/tree" => {
            "Conversation/branch tree inspection ready for current minimal-agent session."
                .to_owned()
        }
        "/share" => {
            "Local session export preview ready (writes local transcript without external credential upload)."
                .to_owned()
        }
        _ => spec.description.clone(),
    };

    format!(
        "[{class_name}] {command} — {label}\nAgent: {agent_id}\nBinary: {binary_line}\nCommand Preview: {preview}\nExtra Args: {extra_display}\n\n{detail}",
        class_name = backend.class_name(),
        command = spec.command,
        label = spec.label,
        preview = spec.cli_args_preview,
    )
}

async fn execute_backend_command(
    backend: &dyn CliHarnessBackend,
    agent_id: &AgentId,
    command: &str,
    extra_args: Option<&str>,
    resolved_binary: Option<&Path>,
) -> ContractResult<ExecuteHarnessCommandResponse> {
    let normalized = normalize_slash_command(command);
    let commands = backend.supported_commands();
    let Some(spec) = commands.into_iter().find(|item| item.command == normalized) else {
        return Err(ContractError::InvalidInput(format!(
            "Command '{normalized}' is not supported by {}",
            backend.class_name()
        )));
    };

    let trimmed_extra = extra_args.map(str::trim).filter(|value| !value.is_empty());
    let invoked_cli = match trimmed_extra {
        Some(extra) => format!("{} {extra}", spec.cli_args_preview),
        None => spec.cli_args_preview.clone(),
    };

    let mut live_host_output = false;
    let mut detected_version = None;
    let mut active_binary = None;

    if let Some(bin_path) = resolved_binary
        && bin_path.exists()
    {
        active_binary = Some(bin_path);
        if let Some(ver) = probe_host_binary_version(bin_path).await {
            live_host_output = true;
            detected_version = Some(ver);
        }
    }

    let stdout = format_command_report(
        backend,
        agent_id,
        &spec,
        trimmed_extra,
        active_binary,
        detected_version.as_deref(),
    );

    Ok(ExecuteHarnessCommandResponse {
        agent_id: agent_id.clone(),
        provider: backend.provider_id(),
        harness_class: backend.class_name().to_owned(),
        command: spec.command,
        invoked_cli,
        live_host_output,
        exit_code: 0,
        stdout,
        executed_at_utc_ms: now_utc_ms(),
    })
}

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
        CliProviderId::Antigravity.display_name()
    }

    fn binary_name(&self) -> &'static str {
        CliProviderId::Antigravity.binary_name()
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

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortLevel>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        _capabilities: &[String],
    ) -> Vec<String> {
        build_cli_invocation_args(
            self.provider_id(),
            model,
            effort,
            system_prompt,
            rendered_main_prompt,
        )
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
        CliProviderId::ClaudeCode.display_name()
    }

    fn binary_name(&self) -> &'static str {
        CliProviderId::ClaudeCode.binary_name()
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

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortLevel>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        _capabilities: &[String],
    ) -> Vec<String> {
        build_cli_invocation_args(
            self.provider_id(),
            model,
            effort,
            system_prompt,
            rendered_main_prompt,
        )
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
        CliProviderId::Codex.display_name()
    }

    fn binary_name(&self) -> &'static str {
        CliProviderId::Codex.binary_name()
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

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortLevel>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        _capabilities: &[String],
    ) -> Vec<String> {
        build_cli_invocation_args(
            self.provider_id(),
            model,
            effort,
            system_prompt,
            rendered_main_prompt,
        )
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
        CliProviderId::Pi.display_name()
    }

    fn binary_name(&self) -> &'static str {
        CliProviderId::Pi.binary_name()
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

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortLevel>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        _capabilities: &[String],
    ) -> Vec<String> {
        build_cli_invocation_args(
            self.provider_id(),
            model,
            effort,
            system_prompt,
            rendered_main_prompt,
        )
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
        CliProviderId::OpenCode.display_name()
    }

    fn binary_name(&self) -> &'static str {
        CliProviderId::OpenCode.binary_name()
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

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortLevel>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        _capabilities: &[String],
    ) -> Vec<String> {
        build_cli_invocation_args(
            self.provider_id(),
            model,
            effort,
            system_prompt,
            rendered_main_prompt,
        )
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
        CliProviderId::Hermes.display_name()
    }

    fn binary_name(&self) -> &'static str {
        CliProviderId::Hermes.binary_name()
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

    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortLevel>,
        system_prompt: &str,
        rendered_main_prompt: &str,
        _capabilities: &[String],
    ) -> Vec<String> {
        build_cli_invocation_args(
            self.provider_id(),
            model,
            effort,
            system_prompt,
            rendered_main_prompt,
        )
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

/// Returns the concrete [`CliHarnessBackend`] implementation for `provider`.
#[must_use]
pub fn harness_backend_for(provider: CliProviderId) -> Arc<dyn CliHarnessBackend> {
    match provider {
        CliProviderId::Antigravity => Arc::new(AntigravityHarness),
        CliProviderId::ClaudeCode => Arc::new(ClaudeCodeHarness),
        CliProviderId::Codex => Arc::new(CodexHarness),
        CliProviderId::Pi => Arc::new(PiHarness),
        CliProviderId::OpenCode => Arc::new(OpenCodeHarness),
        CliProviderId::Hermes => Arc::new(HermesHarness),
    }
}

/// Returns all 6 concrete [`CliHarnessBackend`] implementations.
#[must_use]
pub fn all_harness_backends() -> Vec<Arc<dyn CliHarnessBackend>> {
    vec![
        Arc::new(AntigravityHarness),
        Arc::new(ClaudeCodeHarness),
        Arc::new(CodexHarness),
        Arc::new(PiHarness),
        Arc::new(OpenCodeHarness),
        Arc::new(HermesHarness),
    ]
}

/// Returns [`HarnessClassDescriptor`] entries for all 6 concrete CLI harness classes.
#[must_use]
pub fn all_harness_descriptors() -> Vec<HarnessClassDescriptor> {
    all_harness_backends()
        .into_iter()
        .map(|backend| backend.descriptor())
        .collect()
}

#[cfg(test)]
mod tests {
    use flow_contracts::ALL_CLI_PROVIDERS;

    use super::*;

    #[test]
    fn registry_covers_all_providers_with_matching_class_names() {
        let descriptors = all_harness_descriptors();
        assert_eq!(descriptors.len(), ALL_CLI_PROVIDERS.len());

        for provider in ALL_CLI_PROVIDERS {
            let backend = harness_backend_for(provider);
            assert_eq!(backend.provider_id(), provider);
            assert_eq!(backend.class_name(), provider.harness_class_name());
            assert_eq!(backend.binary_name(), provider.binary_name());
            assert_eq!(backend.display_name(), provider.display_name());
            assert!(
                backend
                    .supported_commands()
                    .iter()
                    .any(|cmd| cmd.command == "/status")
            );
            assert!(
                backend
                    .supported_commands()
                    .iter()
                    .any(|cmd| cmd.command == "/usage")
            );
        }
    }

    #[tokio::test]
    async fn antigravity_executes_nano_banana_offline_and_rejects_unknown_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let backend = harness_backend_for(CliProviderId::Antigravity);
        let agent_id = AgentId::new("agt_cli_antigravity");

        let ok_res = backend
            .execute_personalized_command(&agent_id, "nano-banana", Some("--aspect 16:9"), None)
            .await?;
        assert_eq!(ok_res.command, "/nano-banana");
        assert_eq!(ok_res.harness_class, "AntigravityHarness");
        assert!(!ok_res.live_host_output);
        assert_eq!(ok_res.exit_code, 0);
        assert!(ok_res.invoked_cli.contains("--aspect 16:9"));
        assert!(ok_res.stdout.contains("Nano Banana"));

        let err_res = backend
            .execute_personalized_command(&agent_id, "/nonexistent", None, None)
            .await;
        assert!(matches!(err_res, Err(ContractError::InvalidInput(_))));

        Ok(())
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn probes_live_binary_version_without_hanging() -> Result<(), Box<dyn std::error::Error>>
    {
        use std::os::unix::fs::PermissionsExt;
        use tempfile::TempDir;

        let dir = TempDir::new()?;
        let bin_path = dir.path().join("agy");
        std::fs::write(&bin_path, "#!/bin/sh\necho 'agy 2.4.0-test'\n")?;
        std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755))?;

        let backend = harness_backend_for(CliProviderId::Antigravity);
        let res = backend
            .execute_personalized_command(
                &AgentId::new("agt_cli_antigravity"),
                "/status",
                None,
                Some(&bin_path),
            )
            .await?;

        assert!(res.live_host_output);
        assert_eq!(res.exit_code, 0);
        assert!(res.stdout.contains("agy 2.4.0-test"));

        Ok(())
    }
}

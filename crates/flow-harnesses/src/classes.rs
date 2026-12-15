use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use flow_contracts::{
    AgentId, AgentInvocation, CliHarnessBackend, CliProviderId, ContractError, ContractResult,
    ConversationMode, EffortLevel, ExecuteHarnessCommandResponse, HarnessClassDescriptor,
    HarnessCommandSpec, HarnessStreamEvent, StreamSource, ToolPermissions, now_utc_ms,
};
use serde_json::{Map, Value};
use tokio::{io::AsyncReadExt, process::Command};

use crate::{
    parser::parse_non_json_stream_line,
    platform::{ProcessTreeGuard, configure_process_group},
    provider_detect::extract_version_line,
};

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod hermes;
pub mod opencode;
pub mod pi;

pub use antigravity::AntigravityHarness;
pub use claude::ClaudeCodeHarness;
pub use codex::CodexHarness;
pub use hermes::HermesHarness;
pub use opencode::OpenCodeHarness;
pub use pi::PiHarness;

const COMMAND_PROBE_TIMEOUT: Duration = Duration::from_millis(1_500);
const MAX_PROBE_OUTPUT_BYTES: usize = 8 * 1024;
const POST_KILL_REAP_TIMEOUT: Duration = Duration::from_millis(100);

pub(crate) const fn effort_cli_value(effort: EffortLevel) -> &'static str {
    match effort {
        EffortLevel::Low => "low",
        EffortLevel::Medium => "medium",
        EffortLevel::High => "high",
        EffortLevel::Max => "max",
    }
}

pub(crate) fn trimmed_model(invocation: &AgentInvocation) -> Option<&str> {
    invocation
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

pub(crate) fn push_optional_flags(
    args: &mut Vec<String>,
    invocation: &AgentInvocation,
    effort_flag: &str,
    system_prompt_flag: &str,
) {
    if let Some(model) = trimmed_model(invocation) {
        args.push("--model".to_owned());
        args.push(model.to_owned());
    }
    if let Some(level) = invocation.effort {
        args.push(effort_flag.to_owned());
        args.push(effort_cli_value(level).to_owned());
    }
    if !invocation.system_prompt.trim().is_empty() {
        args.push(system_prompt_flag.to_owned());
        args.push(invocation.system_prompt.clone());
    }
}

macro_rules! impl_cli_harness_backend {
    (
        impl CliHarnessBackend for $ty:ty {
            $($body:tt)*
        }
    ) => {
        #[async_trait::async_trait]
        impl CliHarnessBackend for $ty {
            $($body)*

            fn build_agent_invocation_args(
                &self,
                model: &str,
                effort: Option<flow_contracts::EffortLevel>,
                system_prompt: &str,
                rendered_main_prompt: &str,
                _capabilities: &[String],
            ) -> Vec<String> {
                self.build_invocation(&$crate::classes::legacy_invocation(
                    model,
                    effort,
                    system_prompt,
                    rendered_main_prompt,
                ))
                .args
            }

            async fn execute_personalized_command(
                &self,
                agent_id: &flow_contracts::AgentId,
                command: &str,
                extra_args: Option<&str>,
                resolved_binary: Option<&std::path::Path>,
            ) -> flow_contracts::ContractResult<flow_contracts::ExecuteHarnessCommandResponse> {
                $crate::classes::execute_backend_command(
                    self,
                    agent_id,
                    command,
                    extra_args,
                    resolved_binary,
                )
                .await
            }
        }
    };
}

pub(crate) use impl_cli_harness_backend;

pub(crate) fn legacy_invocation(
    model: &str,
    effort: Option<EffortLevel>,
    system_prompt: &str,
    rendered_main_prompt: &str,
) -> AgentInvocation {
    AgentInvocation {
        model: Some(model.to_owned()),
        effort,
        system_prompt: system_prompt.to_owned(),
        prompt: rendered_main_prompt.to_owned(),
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            read: false,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        },
        working_dir: PathBuf::new(),
        extra_dirs: Vec::new(),
        mcp_servers: Vec::new(),
        scratch_dir: PathBuf::new(),
        extra_args: Vec::new(),
    }
}

pub(crate) fn ev_conversation(id: Option<&str>) -> Vec<HarnessStreamEvent> {
    id.map(|val| HarnessStreamEvent::Conversation { conversation_id: val.to_owned() })
        .into_iter()
        .collect()
}

pub(crate) fn ev_text(text: Option<&str>) -> Vec<HarnessStreamEvent> {
    text.map(|val| HarnessStreamEvent::Text { text: val.to_owned() }).into_iter().collect()
}

pub(crate) fn ev_reasoning(text: Option<&str>) -> Vec<HarnessStreamEvent> {
    text.map(|val| HarnessStreamEvent::Reasoning { text: val.to_owned() }).into_iter().collect()
}

pub(crate) fn parse_structured_or_text_line<F>(
    line: &str,
    source: StreamSource,
    parse_object: F,
) -> Vec<HarnessStreamEvent>
where
    F: FnOnce(&Map<String, Value>, &str, StreamSource) -> Vec<HarnessStreamEvent>,
{
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) else {
        return parse_non_json_stream_line(line, trimmed, source);
    };
    parse_object(&map, trimmed, source)
}

pub(crate) fn command_spec(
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
        (None, _) => format!(
            "{} (not installed on PATH — preview mode)",
            backend.binary_name()
        ),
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
            "Sandbox & approval policy preview: host-native worktree isolation active.".to_owned()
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

pub(crate) async fn execute_backend_command(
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

/// Resolves the concrete [`CliHarnessBackend`] whose binary name matches `cli_bin`
/// (accepting bare binary names, full paths, and Windows `.exe`/`.cmd`/`.bat` shims).
#[must_use]
pub fn harness_backend_for_binary(cli_bin: &str) -> Option<Arc<dyn CliHarnessBackend>> {
    let trimmed = cli_bin.trim();
    let filename = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let lower = filename.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .unwrap_or(&lower);
    if stem.is_empty() {
        return None;
    }
    all_harness_backends()
        .into_iter()
        .find(|backend| backend.binary_name().eq_ignore_ascii_case(stem))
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
    use flow_contracts::{
        ALL_CLI_PROVIDERS, EnvChanges, HarnessCommandLine, QuotaStatus, TokenUsage,
    };

    use super::*;
    use crate::runner::StreamSummary;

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

    #[test]
    fn all_harness_classes_build_credential_free_invocations_and_match_legacy_wrapper() {
        for backend in all_harness_backends() {
            let invocation = legacy_invocation(
                "custom-model-1",
                Some(EffortLevel::High),
                "Follow strict typing.",
                "Implement feature X.",
            );
            let cmd = backend.build_invocation(&invocation);

            assert_eq!(cmd.program, backend.binary_name());
            assert!(
                cmd.args.iter().any(|arg| arg == "custom-model-1"),
                "model missing for {}: {:?}",
                backend.class_name(),
                cmd.args
            );
            assert!(
                cmd.args.iter().any(|arg| arg.contains("high")),
                "effort missing for {}: {:?}",
                backend.class_name(),
                cmd.args
            );
            assert!(
                cmd.args
                    .iter()
                    .any(|arg| arg.contains("Follow strict typing.")),
                "system prompt missing for {}: {:?}",
                backend.class_name(),
                cmd.args
            );
            assert!(
                cmd.args
                    .iter()
                    .any(|arg| arg.contains("Implement feature X.")),
                "main prompt missing for {}: {:?}",
                backend.class_name(),
                cmd.args
            );

            for forbidden in ["--api-key", "--token", "API_KEY", "SECRET", "Bearer"] {
                assert!(
                    !cmd.args.iter().any(|arg| arg.contains(forbidden)),
                    "credential flag '{forbidden}' must never appear in args for {}",
                    backend.class_name()
                );
            }

            let legacy_args = backend.build_agent_invocation_args(
                "custom-model-1",
                Some(EffortLevel::High),
                "Follow strict typing.",
                "Implement feature X.",
                &[],
            );
            assert_eq!(legacy_args, cmd.args);
        }
    }

    #[test]
    fn golden_invocations_preserve_args_byte_for_byte_across_all_harnesses() {
        struct GoldenCase {
            backend: Arc<dyn CliHarnessBackend>,
            expected_program: &'static str,
            model: &'static str,
            effort: EffortLevel,
            system_prompt: &'static str,
            blank_model: &'static str,
            blank_system_prompt: &'static str,
            prompt: &'static str,
            expected_full_args: &'static [&'static str],
            expected_minimal_args: &'static [&'static str],
        }

        let cases = [
            GoldenCase {
                backend: Arc::new(AntigravityHarness),
                expected_program: "agy",
                model: " model-a ",
                effort: EffortLevel::Max,
                system_prompt: "Follow DESIGN.md.\n",
                blank_model: "  ",
                blank_system_prompt: " \n\t ",
                prompt: "Generate hero banner.",
                expected_full_args: &[
                    "--print",
                    "--output-format",
                    "json",
                    "--model",
                    "model-a",
                    "--effort",
                    "max",
                    "--system-prompt",
                    "Follow DESIGN.md.\n",
                    "Generate hero banner.",
                ],
                expected_minimal_args: &[
                    "--print",
                    "--output-format",
                    "json",
                    "Generate hero banner.",
                ],
            },
            GoldenCase {
                backend: Arc::new(ClaudeCodeHarness),
                expected_program: "claude",
                model: " model-b ",
                effort: EffortLevel::High,
                system_prompt: "You are a disciplined Rust engineer.\n",
                blank_model: "   ",
                blank_system_prompt: "  \n ",
                prompt: "Generate a concise summary deliverable.",
                expected_full_args: &[
                    "--print",
                    "--output-format",
                    "json",
                    "--model",
                    "model-b",
                    "--effort",
                    "high",
                    "--append-system-prompt",
                    "You are a disciplined Rust engineer.\n",
                    "Generate a concise summary deliverable.",
                ],
                expected_minimal_args: &[
                    "--print",
                    "--output-format",
                    "json",
                    "Generate a concise summary deliverable.",
                ],
            },
            GoldenCase {
                backend: Arc::new(CodexHarness),
                expected_program: "codex",
                model: " model-c ",
                effort: EffortLevel::Medium,
                system_prompt: "Keep functions pure.",
                blank_model: "",
                blank_system_prompt: "  ",
                prompt: "Refactor scheduler.",
                expected_full_args: &[
                    "exec",
                    "--json",
                    "--model",
                    "model-c",
                    "-c",
                    "model_reasoning_effort=\"medium\"",
                    "Keep functions pure.\n\nRefactor scheduler.",
                ],
                expected_minimal_args: &["exec", "--json", "Refactor scheduler."],
            },
            GoldenCase {
                backend: Arc::new(PiHarness),
                expected_program: "pi",
                model: " model-d ",
                effort: EffortLevel::Low,
                system_prompt: "Be concise.",
                blank_model: " ",
                blank_system_prompt: "",
                prompt: "Audit module.",
                expected_full_args: &[
                    "--print",
                    "--model",
                    "model-d",
                    "--thinking",
                    "low",
                    "--system-prompt",
                    "Be concise.",
                    "Audit module.",
                ],
                expected_minimal_args: &["--print", "Audit module."],
            },
            GoldenCase {
                backend: Arc::new(OpenCodeHarness),
                expected_program: "opencode",
                model: " model-e ",
                effort: EffortLevel::High,
                system_prompt: "Prefer small functions.",
                blank_model: "",
                blank_system_prompt: "  ",
                prompt: "Implement parser.",
                expected_full_args: &[
                    "run",
                    "--format",
                    "json",
                    "--model",
                    "model-e",
                    "--effort",
                    "high",
                    "--system-prompt",
                    "Prefer small functions.",
                    "Implement parser.",
                ],
                expected_minimal_args: &["run", "--format", "json", "Implement parser."],
            },
            GoldenCase {
                backend: Arc::new(HermesHarness),
                expected_program: "hermes",
                model: " model-f ",
                effort: EffortLevel::High,
                system_prompt: "Stay deterministic.",
                blank_model: "  ",
                blank_system_prompt: "\t",
                prompt: "Check invariants.",
                expected_full_args: &[
                    "chat",
                    "--model",
                    "model-f",
                    "--effort",
                    "high",
                    "--system-prompt",
                    "Stay deterministic.",
                    "--query",
                    "Check invariants.",
                ],
                expected_minimal_args: &["chat", "--query", "Check invariants."],
            },
        ];

        assert_eq!(cases.len(), ALL_CLI_PROVIDERS.len());

        for case in cases {
            let full_cmd = case.backend.build_invocation(&legacy_invocation(
                case.model,
                Some(case.effort),
                case.system_prompt,
                case.prompt,
            ));
            let expected_full: Vec<String> = case
                .expected_full_args
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect();
            assert_eq!(
                full_cmd,
                HarnessCommandLine {
                    program: case.expected_program.to_owned(),
                    args: expected_full,
                    env: EnvChanges::default(),
                    scratch_files: Vec::new(),
                    stdin: None,
                },
                "full golden invocation mismatch for {}",
                case.backend.class_name()
            );

            let minimal_cmd = case.backend.build_invocation(&legacy_invocation(
                case.blank_model,
                None,
                case.blank_system_prompt,
                case.prompt,
            ));
            let expected_minimal: Vec<String> = case
                .expected_minimal_args
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect();
            assert_eq!(
                minimal_cmd,
                HarnessCommandLine {
                    program: case.expected_program.to_owned(),
                    args: expected_minimal,
                    env: EnvChanges::default(),
                    scratch_files: Vec::new(),
                    stdin: None,
                },
                "minimal golden invocation mismatch for {}",
                case.backend.class_name()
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

    #[test]
    fn parses_recorded_fixture_lines_for_every_harness() -> Result<(), Box<dyn std::error::Error>> {
        type FixtureRow = (
            Arc<dyn CliHarnessBackend>,
            &'static str,
            Option<&'static str>,
            &'static str,
            (u64, u64),
            Option<(Option<u64>, Option<u64>)>,
            Option<&'static str>,
        );
        let cases: [FixtureRow; 6] = [
            (
                Arc::new(AntigravityHarness),
                "agy.jsonl",
                Some("ses_agy_rec_01"),
                "Generated hero banner asset.",
                (190, 60),
                Some((Some(40), Some(25))),
                None,
            ),
            (
                Arc::new(ClaudeCodeHarness),
                "claude.jsonl",
                Some("ses_claude_rec_01"),
                "Applied parser patch.",
                (150, 55),
                Some((Some(80), None)),
                None,
            ),
            (
                Arc::new(CodexHarness),
                "codex.jsonl",
                Some("thr_codex_rec_01"),
                "All tests green.",
                (200, 90),
                Some((Some(120), None)),
                Some("item.completed:future_widget"),
            ),
            (
                Arc::new(PiHarness),
                "pi.txt",
                None,
                "Inspecting module boundaries (took 429ms).\nPi audit complete.",
                (0, 0),
                None,
                None,
            ),
            (
                Arc::new(OpenCodeHarness),
                "opencode.jsonl",
                Some("ses_opencode_rec_01"),
                "OpenCode stream parsed.",
                (140, 45),
                Some((Some(60), Some(12))),
                Some("telemetry_heartbeat"),
            ),
            (
                Arc::new(HermesHarness),
                "hermes.txt",
                None,
                "Checking invariant checklist.\nHermes verification finished cleanly.",
                (0, 0),
                None,
                None,
            ),
        ];
        assert_eq!(cases.len(), ALL_CLI_PROVIDERS.len());
        let fixtures_dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/streams");

        for (backend, file, conv, text, (tok_in, tok_out), usage_meta, unknown_in_fixture) in cases {
            let label = backend.class_name();
            let raw = std::fs::read_to_string(fixtures_dir.join(file))?;
            let mut summary = StreamSummary::default();
            let mut all_events = Vec::new();
            for line in raw.lines() {
                let events = backend.parse_stream_line(line, StreamSource::Stdout);
                summary.fold_events(StreamSource::Stdout, events.clone());
                all_events.extend(events);
            }
            assert_eq!(summary.quota_status, QuotaStatus::Healthy, "unexpected stdout quota for {label}");

            let expected_unknown = unknown_in_fixture.unwrap_or_else(|| {
                let probe = backend.parse_stream_line(r#"{"type":"unmapped_probe"}"#, StreamSource::Stdout);
                summary.fold_events(StreamSource::Stdout, probe);
                "unmapped_probe"
            });
            summary.fold_events(
                StreamSource::Stderr,
                backend.parse_stream_line("HTTP 429: rate limit exceeded", StreamSource::Stderr),
            );

            let got_conv = all_events.iter().find_map(|ev| {
                if let HarnessStreamEvent::Conversation { conversation_id } = ev {
                    Some(conversation_id.as_str())
                } else {
                    None
                }
            });
            let got_meta = all_events.iter().find_map(|ev| {
                if let HarnessStreamEvent::Usage { cached_input_tokens, reasoning_tokens, .. } = ev {
                    Some((*cached_input_tokens, *reasoning_tokens))
                } else {
                    None
                }
            });
            assert_eq!(got_conv, conv, "Conversation mismatch for {label}");
            assert_eq!(got_meta, usage_meta, "usage meta mismatch for {label}");
            assert_eq!(summary.text, text, "text mismatch for {label}");
            assert_eq!(summary.token_usage, TokenUsage { input_tokens: tok_in, output_tokens: tok_out });
            assert_eq!(summary.unknown_event_count, 1);
            assert_eq!(summary.unknown_event_kinds.get(expected_unknown), Some(&1));
            assert!(matches!(summary.quota_status, QuotaStatus::Exhausted { .. }));
        }

        let agy_failed = AntigravityHarness.parse_stream_line(
            r#"{"conversation_id":"conv-429","status":"FAILED","response":"Tool crashed"}"#,
            StreamSource::Stdout,
        );
        assert!(agy_failed.iter().any(|ev| matches!(ev, HarnessStreamEvent::Error { message } if message == "Tool crashed")));
        assert!(!agy_failed.iter().any(|ev| matches!(ev, HarnessStreamEvent::Quota { .. })));
        Ok(())
    }
}

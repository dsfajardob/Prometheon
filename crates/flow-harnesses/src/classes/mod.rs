use std::path::PathBuf;

use flow_contracts::{
    AgentInvocation, ConversationMode, EffortId, HarnessCommandLine, HarnessModelDef,
    HarnessReportSection, HarnessStreamEvent, McpServerSpec, ScratchFile, StreamSource, TokenUsage,
    ToolPermissions, UnreportedTokens, UsageScope,
};
use serde_json::{Map, Value};

use crate::parser::{error_events, first_non_empty_str, parse_non_json_stream_line};

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod hermes;
pub mod opencode;
pub mod pi;
mod plan_windows;

pub use antigravity::AntigravityHarness;
pub use claude::ClaudeCodeHarness;
pub use codex::CodexHarness;
pub use hermes::HermesHarness;
pub use opencode::OpenCodeHarness;
pub use pi::PiHarness;

fn safe_cli_id<'a>(kind: &'static str, raw: Option<&'a str>) -> Option<&'a str> {
    let trimmed = raw.map(str::trim).filter(|value| !value.is_empty())?;
    if trimmed.starts_with('-') || trimmed.chars().any(char::is_whitespace) {
        tracing::warn!(
            kind,
            value = %trimmed,
            "skipping unsafe CLI id starting with '-' or containing whitespace"
        );
        return None;
    }
    Some(trimmed)
}

/// Validates a model id reported by a CLI before exposing it: non-empty, no leading `-`, no
/// whitespace (D-058).
pub(crate) fn is_safe_model_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-') && !id.chars().any(char::is_whitespace)
}

/// Converts discovered models into a `/models` command report table with model id in column 0
/// (the contract `MODEL_LIST_OUTPUT_PARSER` expects).
pub(crate) fn models_table_section(models: &[HarnessModelDef]) -> Vec<HarnessReportSection> {
    if models.is_empty() {
        return Vec::new();
    }
    let has_labels = models.iter().any(|m| m.label != m.id);
    if has_labels {
        vec![HarnessReportSection::Table {
            title: "Models".to_owned(),
            columns: vec!["Model".to_owned(), "Name".to_owned()],
            rows: models
                .iter()
                .map(|m| vec![m.id.clone(), m.label.clone()])
                .collect(),
        }]
    } else {
        vec![HarnessReportSection::Table {
            title: "Models".to_owned(),
            columns: vec!["Model".to_owned()],
            rows: models.iter().map(|m| vec![m.id.clone()]).collect(),
        }]
    }
}

pub(crate) fn trimmed_model(invocation: &AgentInvocation) -> Option<&str> {
    safe_cli_id("model", invocation.model.as_deref())
}

pub(crate) fn trimmed_effort(invocation: &AgentInvocation) -> Option<&str> {
    safe_cli_id("effort", invocation.effort.as_ref().map(EffortId::as_str))
}

/// The folders the agent may read but must not change; empty when the run names none.
pub(crate) fn read_only_paths(invocation: &AgentInvocation) -> &[PathBuf] {
    invocation.read_only_dirs.as_deref().unwrap_or_default()
}

pub(crate) fn resolve_resume_id(
    invocation: &AgentInvocation,
    allow_fork_conversation: bool,
) -> Option<&str> {
    let from_field = safe_cli_id("session_id", invocation.resume_session_id.as_deref());
    if from_field.is_some() {
        return from_field;
    }
    match &invocation.conversation {
        ConversationMode::Resume { conversation_id } => {
            safe_cli_id("session_id", Some(conversation_id))
        }
        ConversationMode::Fork { conversation_id } if allow_fork_conversation => {
            safe_cli_id("session_id", Some(conversation_id))
        }
        ConversationMode::Fresh | ConversationMode::Fork { .. } => None,
    }
}

pub(crate) fn push_optional_flags(
    args: &mut Vec<String>,
    invocation: &AgentInvocation,
    effort_flag: Option<&str>,
    system_prompt_flag: Option<&str>,
) {
    if let Some(model) = trimmed_model(invocation) {
        args.push("--model".to_owned());
        args.push(model.to_owned());
    }
    if let Some(flag) = effort_flag
        && let Some(level) = trimmed_effort(invocation)
    {
        args.push(flag.to_owned());
        args.push(level.to_owned());
    }
    if let Some(flag) = system_prompt_flag
        && !invocation.system_prompt.trim().is_empty()
    {
        args.push(flag.to_owned());
        args.push(invocation.system_prompt.clone());
    }
}

pub(crate) fn is_fork_requested(invocation: &AgentInvocation) -> bool {
    invocation.fork_session == Some(true)
        || matches!(invocation.conversation, ConversationMode::Fork { .. })
}

pub(crate) fn effective_stdin_prompt(invocation: &AgentInvocation) -> String {
    invocation
        .stdin_prompt
        .clone()
        .unwrap_or_else(|| invocation.prompt.clone())
}

pub(crate) fn first_u64(map: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|key| map.get(*key).and_then(Value::as_u64))
}

pub(crate) fn first_f64(map: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| map.get(*key).and_then(Value::as_f64))
}

pub(crate) fn combine_system_and_task(system_prompt: &str, prompt: &str) -> String {
    if system_prompt.trim().is_empty() {
        prompt.to_owned()
    } else {
        format!("{system_prompt}\n\n{prompt}")
    }
}

pub(crate) fn collect_tool_permission_labels(
    permissions: &ToolPermissions,
    shell_label: &'static str,
) -> Vec<&'static str> {
    let mut labels = Vec::new();
    if permissions.read {
        labels.push("read");
    }
    if permissions.edit {
        labels.push("edit");
    }
    if permissions.shell {
        labels.push(shell_label);
    }
    if permissions.web {
        labels.push("web");
    }
    labels
}

pub(crate) fn build_mcp_json_scratch_file(servers: &[McpServerSpec]) -> ScratchFile {
    let mut mcp_servers = Map::new();
    for srv in servers {
        let mut entry = Map::new();
        entry.insert("command".to_owned(), Value::String(srv.command.clone()));
        entry.insert(
            "args".to_owned(),
            Value::Array(srv.args.iter().cloned().map(Value::String).collect()),
        );
        if !srv.env_names.is_empty() {
            let env_map: Map<String, Value> = srv
                .env_names
                .iter()
                .map(|name| (name.clone(), Value::String(format!("${{{name}}}"))))
                .collect();
            entry.insert("env".to_owned(), Value::Object(env_map));
        }
        mcp_servers.insert(srv.name.clone(), Value::Object(entry));
    }
    let mut root = Map::new();
    root.insert("mcpServers".to_owned(), Value::Object(mcp_servers));
    let contents = serde_json::to_string_pretty(&Value::Object(root))
        .unwrap_or_else(|_| "{\"mcpServers\":{}}".to_owned());
    ScratchFile {
        relative_path: "mcp.json".to_owned(),
        contents,
    }
}

/// Pure. Takes the MCP server `name` out of a built command line's MCP config (the files
/// [`build_mcp_json_scratch_file`] and [`pi::pi_mcp_extension`] write), given every server the
/// command was built with: each such file is written again with the other servers (an empty
/// list leaves the CLI with no server of the run's own). `false` when no file carried servers,
/// so the caller can refuse to start a command it could not change.
#[must_use]
pub fn drop_mcp_server(
    cmd: &mut HarnessCommandLine,
    servers: &[McpServerSpec],
    name: &str,
) -> bool {
    let rest: Vec<McpServerSpec> = servers.iter().filter(|s| s.name != name).cloned().collect();
    let mut changed = false;
    for file in &mut cmd.scratch_files {
        let rebuilt = if file.relative_path == "mcp.json" {
            build_mcp_json_scratch_file(&rest)
        } else if file.relative_path == pi::PI_MCP_EXTENSION_FILE {
            pi::pi_mcp_extension(&rest)
        } else {
            continue;
        };
        *file = rebuilt;
        changed = true;
    }
    changed
}

macro_rules! impl_cli_harness_backend {
    (
        impl CliHarnessBackend for $ty:ty {
            $($body:tt)*
        }
    ) => {
        impl CliHarnessBackend for $ty {
            $($body)*

            fn build_agent_invocation_args(
                &self,
                model: &str,
                effort: Option<flow_contracts::EffortId>,
                system_prompt: &str,
                rendered_main_prompt: &str,
                _capabilities: &[String],
            ) -> Vec<String> {
                self.build_invocation(&$crate::classes::preview_invocation(
                    Some(model.to_owned()),
                    effort,
                    system_prompt.to_owned(),
                    rendered_main_prompt.to_owned(),
                ))
                .args
            }
        }
    };
}

pub(crate) use impl_cli_harness_backend;

pub fn preview_invocation(
    model: Option<String>,
    effort: Option<EffortId>,
    system_prompt: String,
    prompt: String,
) -> AgentInvocation {
    AgentInvocation {
        read_only_dirs: None,
        model,
        effort,
        system_prompt,
        prompt,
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
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: None,
        sub_agents: None,
    }
}

pub(crate) fn ev_conversation(id: Option<&str>) -> Vec<HarnessStreamEvent> {
    id.map(|val| HarnessStreamEvent::Conversation {
        conversation_id: val.to_owned(),
    })
    .into_iter()
    .collect()
}

pub(crate) fn ev_session_started(
    session_id: Option<&str>,
    model: Option<&str>,
) -> Vec<HarnessStreamEvent> {
    let Some(id) = session_id.map(str::trim).filter(|val| !val.is_empty()) else {
        return Vec::new();
    };
    let model = model
        .map(str::trim)
        .filter(|val| !val.is_empty())
        .map(str::to_owned);
    vec![
        HarnessStreamEvent::SessionStarted {
            session_id: id.to_owned(),
            model,
            billing: None,
        },
        HarnessStreamEvent::Conversation {
            conversation_id: id.to_owned(),
        },
    ]
}

pub(crate) fn ev_unknown_event(kind: &str, raw_trimmed: &str) -> Vec<HarnessStreamEvent> {
    let clean = if kind.trim().is_empty() {
        "unknown"
    } else {
        kind.trim()
    };
    vec![HarnessStreamEvent::UnknownEvent {
        kind: clean.to_owned(),
        raw: Some(raw_trimmed.to_owned()),
    }]
}

#[derive(Default)]
pub(crate) struct UsageFields {
    pub(crate) fresh_input: Option<u64>,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) cache_write_tokens: Option<u64>,
    pub(crate) cached_input_tokens: Option<u64>,
    pub(crate) reasoning_tokens: Option<u64>,
    pub(crate) cost_usd: Option<f64>,
    pub(crate) model: Option<String>,
}

pub(crate) fn build_usage_event(
    fields: UsageFields,
    scope: UsageScope,
) -> Option<HarnessStreamEvent> {
    let UsageFields {
        fresh_input,
        output_tokens,
        cache_write_tokens,
        cached_input_tokens,
        reasoning_tokens,
        cost_usd,
        model,
    } = fields;
    if fresh_input.is_none()
        && output_tokens.is_none()
        && cache_write_tokens.is_none()
        && cached_input_tokens.is_none()
        && reasoning_tokens.is_none()
    {
        return None;
    }
    // A count the CLI left out stays "not reported" (FTR-USAGE): input counts as reported when
    // either of its parts is.
    let not_reported = UnreportedTokens::of(fresh_input.or(cache_write_tokens), output_tokens);
    let input_tokens = fresh_input
        .unwrap_or(0)
        .saturating_add(cache_write_tokens.unwrap_or(0));
    Some(HarnessStreamEvent::Usage {
        usage: TokenUsage {
            input_tokens,
            output_tokens: output_tokens.unwrap_or(0),
        },
        scope,
        model: model.map(|m| m.trim().to_owned()).filter(|m| !m.is_empty()),
        cache_write_tokens,
        cached_input_tokens,
        reasoning_tokens,
        cost_usd,
        not_reported,
    })
}

pub(crate) fn ev_init_or_system(
    kind: &str,
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    if let Some(id) = first_non_empty_str(map, &["session_id", "conversation_id"]) {
        ev_session_started(Some(id), first_non_empty_str(map, &["model"]))
    } else if kind == "system" {
        vec![HarnessStreamEvent::LogLine {
            line: trimmed.to_owned(),
            source: Some(source),
        }]
    } else {
        ev_unknown_event(kind, trimmed)
    }
}

pub(crate) fn ev_result_and_final(text: String, json: Option<Value>) -> Vec<HarnessStreamEvent> {
    vec![
        HarnessStreamEvent::Result {
            text: text.clone(),
            json: json.clone(),
        },
        HarnessStreamEvent::Final { text, json },
    ]
}

pub(crate) fn finalize_result_events(
    map: &Map<String, Value>,
    raw_trimmed: &str,
    source: StreamSource,
    usage_event: Option<HarnessStreamEvent>,
    is_error: bool,
) -> Vec<HarnessStreamEvent> {
    let mut events = Vec::new();
    if let Some(id) = first_non_empty_str(map, &["session_id", "conversation_id"]) {
        events.push(HarnessStreamEvent::Conversation {
            conversation_id: id.to_owned(),
        });
    }
    if let Some(usage) = usage_event {
        events.push(usage);
    }
    if is_error {
        events.extend(error_events(map, raw_trimmed));
    } else if source == StreamSource::Stdout {
        let text = first_non_empty_str(map, &["result", "response", "text"])
            .unwrap_or_default()
            .to_owned();
        events.extend(ev_result_and_final(text, Some(Value::Object(map.clone()))));
    }
    events
}

pub(crate) fn ev_text(text: Option<&str>) -> Vec<HarnessStreamEvent> {
    text.map(|val| HarnessStreamEvent::Text {
        text: val.to_owned(),
    })
    .into_iter()
    .collect()
}

pub(crate) fn ev_text_delta(text: Option<&str>) -> Vec<HarnessStreamEvent> {
    text.map(|val| HarnessStreamEvent::TextDelta {
        text: val.to_owned(),
    })
    .into_iter()
    .collect()
}

pub(crate) fn ev_reasoning(text: Option<&str>) -> Vec<HarnessStreamEvent> {
    text.map(|val| HarnessStreamEvent::Reasoning {
        text: val.to_owned(),
    })
    .into_iter()
    .collect()
}

pub(crate) fn ev_reasoning_delta(text: Option<&str>) -> Vec<HarnessStreamEvent> {
    text.map(|val| HarnessStreamEvent::ReasoningDelta {
        text: val.to_owned(),
    })
    .into_iter()
    .collect()
}

pub(crate) fn parse_sub_agent_object<F>(
    line: &str,
    parse: F,
) -> Vec<flow_contracts::SubAgentStreamEvent>
where
    F: FnOnce(&Map<String, Value>) -> Vec<flow_contracts::SubAgentStreamEvent>,
{
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    parse(&map)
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

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};

    use flow_contracts::{
        CliHarnessBackend, HarnessCapabilities, HarnessCommandOutput, HarnessCommandSpec,
        HarnessId, HarnessRegistry, HarnessReportSection, McpServerSpec, QuotaStatus, TokenUsage,
    };

    use super::*;
    use crate::{registry::DefaultHarnessRegistry, runner::StreamSummary};

    #[test]
    fn registry_covers_all_providers_with_matching_class_names()
    -> Result<(), Box<dyn std::error::Error>> {
        let registry = DefaultHarnessRegistry::default();
        let expected = [
            ("ClaudeCode", "ClaudeCodeHarness", "claude", "Claude Code"),
            ("Codex", "CodexHarness", "codex", "Codex"),
            ("Antigravity", "AntigravityHarness", "agy", "Antigravity"),
            ("Pi", "PiHarness", "pi", "Pi"),
            ("Hermes", "HermesHarness", "hermes", "Hermes"),
            ("OpenCode", "OpenCodeHarness", "opencode", "OpenCode"),
        ];
        assert_eq!(registry.descriptors().len(), expected.len());

        for (id_str, class_name, binary_name, display_name) in expected {
            let id = HarnessId::new(id_str);
            let backend = registry.get(&id).ok_or("missing backend")?;
            let desc = registry.descriptor(&id).ok_or("missing descriptor")?;
            assert_eq!(backend.harness_id(), id);
            assert_eq!(backend.class_name(), class_name);
            assert_eq!(backend.binary_name(), binary_name);
            assert_eq!(backend.display_name(), display_name);
            assert_eq!(desc.harness_class, class_name);
            assert_eq!(desc.binary_name, binary_name);
            assert_eq!(desc.display_name, display_name);
        }
        Ok(())
    }

    #[test]
    fn all_harness_classes_build_credential_free_invocations_and_match_legacy_wrapper() {
        let registry = DefaultHarnessRegistry::default();
        for backend in registry.all() {
            let invocation = preview_invocation(
                Some("custom-model-1".to_owned()),
                Some(EffortId::new("High")),
                "Follow strict typing.".to_owned(),
                "Implement feature X.".to_owned(),
            );
            let cmd = backend.build_invocation(&invocation);

            assert_eq!(cmd.program, backend.binary_name());
            assert!(
                cmd.args.iter().any(|arg| arg == "custom-model-1"),
                "model missing for {}: {:?}",
                backend.class_name(),
                cmd.args
            );
            if backend.harness_id().as_str() == "OpenCode" {
                assert!(
                    !cmd.args.iter().any(|arg| arg == "--effort"),
                    "opencode run has no --effort flag: {:?}",
                    cmd.args
                );
            } else {
                assert!(
                    cmd.args.iter().any(|arg| arg.contains("high")),
                    "effort missing for {}: {:?}",
                    backend.class_name(),
                    cmd.args
                );
            }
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
                    .any(|arg| arg.contains("Implement feature X."))
                    || cmd
                        .stdin
                        .as_deref()
                        .is_some_and(|stdin| stdin.contains("Implement feature X.")),
                "main prompt missing for {}: args={:?}, stdin={:?}",
                backend.class_name(),
                cmd.args,
                cmd.stdin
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
                Some(EffortId::new("high")),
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
            effort: &'static str,
            system_prompt: &'static str,
            blank_model: &'static str,
            blank_system_prompt: &'static str,
            prompt: &'static str,
            expected_full_args: &'static [&'static str],
            expected_minimal_args: &'static [&'static str],
            expected_stdin: Option<&'static str>,
            expected_env_keys: &'static [&'static str],
            expected_scratch_paths: &'static [&'static str],
            /// Appended to the full args when the run names the read-only folders below; empty
            /// for a class whose CLI help confirms no write-deny form.
            expected_read_only_args: &'static [&'static str],
        }
        let read_only_dirs = vec![PathBuf::from("/srv/-ro"), PathBuf::from("/srv/shared docs")];

        let cases = [
            GoldenCase {
                backend: Arc::new(AntigravityHarness),
                expected_program: "agy",
                model: " model-a ",
                effort: "max",
                system_prompt: "Follow DESIGN.md.\n",
                blank_model: "  ",
                blank_system_prompt: " \n\t ",
                prompt: "Generate hero banner.",
                expected_full_args: &[
                    "--output-format",
                    "stream-json",
                    "--model",
                    "model-a",
                    "--effort",
                    "max",
                    "--prompt=This folder's Git history is managed by the app: do not run git or open `.git`, even where the instructions below ask you to commit; just edit the files, and the app commits your changes when you finish.\n\nFollow DESIGN.md.\n\n\nGenerate hero banner.",
                ],
                expected_minimal_args: &[
                    "--output-format",
                    "stream-json",
                    "--prompt=This folder's Git history is managed by the app: do not run git or open `.git`, even where the instructions below ask you to commit; just edit the files, and the app commits your changes when you finish.\n\nGenerate hero banner.",
                ],
                expected_stdin: None,
                expected_env_keys: &[],
                expected_scratch_paths: &[],
                expected_read_only_args: &[],
            },
            GoldenCase {
                backend: Arc::new(ClaudeCodeHarness),
                expected_program: "claude",
                model: " model-b ",
                effort: "high",
                system_prompt: "You are a disciplined Rust engineer.\n",
                blank_model: "   ",
                blank_system_prompt: "  \n ",
                prompt: "Generate a concise summary deliverable.",
                expected_full_args: &[
                    "--print",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--setting-sources",
                    "",
                    "--strict-mcp-config",
                    "--disable-slash-commands",
                    "--permission-mode",
                    "bypassPermissions",
                    "--model",
                    "model-b",
                    "--effort",
                    "high",
                    "--system-prompt",
                    "You are a disciplined Rust engineer.\n",
                    "--tools",
                    "",
                ],
                expected_minimal_args: &[
                    "--print",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--setting-sources",
                    "",
                    "--strict-mcp-config",
                    "--disable-slash-commands",
                    "--permission-mode",
                    "bypassPermissions",
                    "--tools",
                    "",
                ],
                expected_stdin: Some("Generate a concise summary deliverable."),
                expected_env_keys: &[],
                expected_scratch_paths: &[],
                expected_read_only_args: &[
                    "--add-dir=/srv/-ro",
                    "--add-dir=/srv/shared docs",
                    "--disallowedTools=Edit(//srv/-ro/**)",
                    "--disallowedTools=Write(//srv/-ro/**)",
                    "--disallowedTools=Edit(//srv/shared docs/**)",
                    "--disallowedTools=Write(//srv/shared docs/**)",
                ],
            },
            GoldenCase {
                backend: Arc::new(CodexHarness),
                expected_program: "codex",
                model: " model-c ",
                effort: "xhigh",
                system_prompt: "Keep functions pure.",
                blank_model: "",
                blank_system_prompt: "  ",
                prompt: "Refactor scheduler.",
                expected_full_args: &[
                    "exec",
                    "--disable",
                    "memories",
                    "--disable",
                    "hooks",
                    "--disable",
                    "plugins",
                    "--json",
                    "--model",
                    "model-c",
                    "-c",
                    "model_reasoning_effort=\"xhigh\"",
                    "--sandbox",
                    "read-only",
                    "--",
                    "Keep functions pure.\n\nRefactor scheduler.",
                ],
                expected_minimal_args: &[
                    "exec",
                    "--disable",
                    "memories",
                    "--disable",
                    "hooks",
                    "--disable",
                    "plugins",
                    "--json",
                    "--sandbox",
                    "read-only",
                    "--",
                    "Refactor scheduler.",
                ],
                expected_stdin: None,
                expected_env_keys: &[],
                expected_scratch_paths: &[],
                expected_read_only_args: &[],
            },
            GoldenCase {
                backend: Arc::new(PiHarness),
                expected_program: "pi",
                model: " model-d ",
                effort: "low",
                system_prompt: "Be concise.",
                blank_model: " ",
                blank_system_prompt: "",
                prompt: "Audit module.",
                expected_full_args: &[
                    "--print",
                    "--mode",
                    "json",
                    "--model",
                    "model-d",
                    "--append-system-prompt",
                    "Be concise.",
                    "--thinking",
                    "low",
                    "--no-session",
                    "--no-tools",
                    "--no-mcp",
                    "--no-skills",
                    "--no-prompt-templates",
                    "--no-context-files",
                ],
                expected_minimal_args: &[
                    "--print",
                    "--mode",
                    "json",
                    "--no-session",
                    "--no-tools",
                    "--no-mcp",
                    "--no-skills",
                    "--no-prompt-templates",
                    "--no-context-files",
                ],
                expected_stdin: Some("Audit module."),
                expected_env_keys: &[],
                expected_scratch_paths: &[],
                expected_read_only_args: &[],
            },
            GoldenCase {
                backend: Arc::new(OpenCodeHarness),
                expected_program: "opencode",
                model: " model-e ",
                effort: "high",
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
                    "--",
                    "Prefer small functions.\n\nImplement parser.",
                ],
                expected_minimal_args: &["run", "--format", "json", "--", "Implement parser."],
                expected_stdin: None,
                expected_env_keys: &["OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR"],
                expected_scratch_paths: &["opencode.json"],
                expected_read_only_args: &[],
            },
            GoldenCase {
                backend: Arc::new(HermesHarness),
                expected_program: "hermes",
                model: " model-f ",
                effort: "high",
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
                    "--query=Check invariants.",
                ],
                expected_minimal_args: &["chat", "--query=Check invariants."],
                expected_stdin: None,
                expected_env_keys: &[],
                expected_scratch_paths: &[],
                expected_read_only_args: &[],
            },
        ];

        assert_eq!(cases.len(), DefaultHarnessRegistry::default().all().len());

        for case in cases {
            let full_cmd = case.backend.build_invocation(&preview_invocation(
                Some(case.model.to_owned()),
                Some(EffortId::new(case.effort)),
                case.system_prompt.to_owned(),
                case.prompt.to_owned(),
            ));
            let expected_full: Vec<String> = case
                .expected_full_args
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect();
            assert_eq!(full_cmd.program, case.expected_program);
            assert_eq!(
                full_cmd.args,
                expected_full,
                "full golden args mismatch for {}",
                case.backend.class_name()
            );
            assert_eq!(full_cmd.stdin.as_deref(), case.expected_stdin);
            assert_eq!(
                full_cmd
                    .env
                    .set
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                case.expected_env_keys
            );
            assert_eq!(
                full_cmd
                    .scratch_files
                    .iter()
                    .map(|f| f.relative_path.as_str())
                    .collect::<Vec<_>>(),
                case.expected_scratch_paths
            );

            let mut read_only = preview_invocation(
                Some(case.model.to_owned()),
                Some(EffortId::new(case.effort)),
                case.system_prompt.to_owned(),
                case.prompt.to_owned(),
            );
            read_only.read_only_dirs = Some(read_only_dirs.clone());
            let read_only_cmd = case.backend.build_invocation(&read_only);
            let expected_read_only: Vec<String> = case
                .expected_full_args
                .iter()
                .chain(case.expected_read_only_args)
                .map(|arg| (*arg).to_owned())
                .collect();
            assert_eq!(
                read_only_cmd.args,
                expected_read_only,
                "read-only golden args mismatch for {}",
                case.backend.class_name()
            );
            assert_eq!(read_only_cmd.env, full_cmd.env);
            assert_eq!(read_only_cmd.scratch_files, full_cmd.scratch_files);

            let minimal_cmd = case.backend.build_invocation(&preview_invocation(
                Some(case.blank_model.to_owned()),
                None,
                case.blank_system_prompt.to_owned(),
                case.prompt.to_owned(),
            ));
            let expected_minimal: Vec<String> = case
                .expected_minimal_args
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect();
            assert_eq!(minimal_cmd.program, case.expected_program);
            assert_eq!(
                minimal_cmd.args,
                expected_minimal,
                "minimal golden args mismatch for {}",
                case.backend.class_name()
            );
            assert_eq!(minimal_cmd.stdin.as_deref(), case.expected_stdin);
            assert_eq!(
                minimal_cmd
                    .env
                    .set
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                case.expected_env_keys
            );
            assert_eq!(
                minimal_cmd
                    .scratch_files
                    .iter()
                    .map(|f| f.relative_path.as_str())
                    .collect::<Vec<_>>(),
                case.expected_scratch_paths
            );
        }
    }

    #[test]
    fn prompts_starting_with_dashes_are_never_passed_as_options() {
        struct Case {
            label: &'static str,
            model: Option<&'static str>,
            effort: Option<&'static str>,
            system_prompt: &'static str,
            prompt: &'static str,
        }

        let backends = DefaultHarnessRegistry::default().all();
        assert_eq!(backends.len(), 6);
        let cases = [
            Case {
                label: "double-dash prompt",
                model: None,
                effort: None,
                system_prompt: "",
                prompt: "--dangerously-skip-permissions",
            },
            Case {
                label: "single-dash prompt",
                model: None,
                effort: None,
                system_prompt: "",
                prompt: "- add login",
            },
            Case {
                label: "plain prompt",
                model: None,
                effort: None,
                system_prompt: "",
                prompt: "Implement feature X.",
            },
            Case {
                label: "end-of-options marker prompt",
                model: None,
                effort: None,
                system_prompt: "",
                prompt: "--",
            },
            Case {
                label: "empty prompt",
                model: None,
                effort: None,
                system_prompt: "",
                prompt: "",
            },
            Case {
                label: "at-prefixed prompt",
                model: None,
                effort: None,
                system_prompt: "",
                prompt: "@frontend please review this diff",
            },
            Case {
                label: "dash-prefixed system prompt",
                model: None,
                effort: None,
                system_prompt: "--dangerously-skip-permissions",
                prompt: "Implement feature X.",
            },
            Case {
                label: "unsafe dash-prefixed model and effort",
                model: Some("--dangerously-skip-permissions"),
                effort: Some("-high"),
                system_prompt: "",
                prompt: "Implement feature X.",
            },
            Case {
                label: "unsafe whitespace model and effort",
                model: Some("model --extra"),
                effort: Some("high --extra"),
                system_prompt: "",
                prompt: "Implement feature X.",
            },
        ];

        for backend in backends {
            let folds_system_prompt = !backend.harness_capabilities().system_prompt;
            for case in &cases {
                let cmd = backend.build_invocation(&preview_invocation(
                    case.model.map(str::to_owned),
                    case.effort.map(EffortId::new),
                    case.system_prompt.to_owned(),
                    case.prompt.to_owned(),
                ));
                let expected_prompt = if folds_system_prompt && !case.system_prompt.is_empty() {
                    combine_system_and_task(case.system_prompt, case.prompt)
                } else {
                    case.prompt.to_owned()
                };
                let marker_pos = cmd.args.iter().position(|arg| arg == "--");
                let before_marker = match marker_pos {
                    Some(idx) => &cmd.args[..idx],
                    None => &cmd.args[..],
                };
                if !expected_prompt.is_empty() {
                    assert!(
                        !before_marker.iter().any(|arg| arg == &expected_prompt),
                        "{} ({}): prompt '{expected_prompt}' appeared unprotected before '--' in {:?}",
                        backend.class_name(),
                        case.label,
                        cmd.args
                    );
                }

                let after_marker = marker_pos.is_some_and(|idx| {
                    cmd.args
                        .get(idx + 1..)
                        .is_some_and(|tail| tail.iter().any(|arg| arg == &expected_prompt))
                });
                // A class may put its own paragraph first (agy's git note): the prompt is then
                // the flag value's last paragraph.
                let last_paragraph = format!("\n\n{expected_prompt}");
                let inline_flag = before_marker.iter().any(|arg| {
                    arg.starts_with("--")
                        && arg.split_once('=').is_some_and(|(flag, val)| {
                            flag.len() > 2
                                && (val == expected_prompt || val.ends_with(&last_paragraph))
                        })
                });
                let via_stdin = cmd.stdin.as_deref() == Some(expected_prompt.as_str());

                assert!(
                    after_marker || inline_flag || via_stdin,
                    "{} ({}): prompt '{expected_prompt}' not carried in protected form (args={:?}, stdin={:?})",
                    backend.class_name(),
                    case.label,
                    cmd.args,
                    cmd.stdin
                );

                // Pi parses `@...` positional arguments as file references even after `--`, so its
                // prompt must travel on stdin rather than in `args`.
                if backend.harness_id().as_str() == "Pi" {
                    assert!(via_stdin, "Pi ({}) must carry prompt on stdin", case.label);
                    assert!(
                        !cmd.args.iter().any(|arg| arg == &expected_prompt),
                        "Pi ({}) must not place prompt in args: {:?}",
                        case.label,
                        cmd.args
                    );
                }

                if !case.system_prompt.is_empty() && !folds_system_prompt {
                    assert!(
                        before_marker.windows(2).any(|pair| {
                            matches!(
                                pair[0].as_str(),
                                "--system-prompt" | "--append-system-prompt"
                            ) && pair[1] == case.system_prompt
                        }),
                        "{} ({}): system prompt must be paired with its flag in {:?}",
                        backend.class_name(),
                        case.label,
                        cmd.args
                    );
                }

                if case.model.is_some() {
                    assert!(
                        !cmd.args.iter().any(|arg| arg == "--model"),
                        "{} ({}): unsafe model id must be skipped, got {:?}",
                        backend.class_name(),
                        case.label,
                        cmd.args
                    );
                }
                if case.effort.is_some() {
                    assert!(
                        !cmd.args
                            .iter()
                            .any(|arg| matches!(arg.as_str(), "--effort" | "--thinking" | "-c")),
                        "{} ({}): unsafe effort id must be skipped, got {:?}",
                        backend.class_name(),
                        case.label,
                        cmd.args
                    );
                }
            }
        }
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
                // Its last message only: the progress note before it ("Image generation is
                // running…") is one message of its own (bug 45).
                "I made a 64×64 PNG icon of a flat green leaf on a white background, and checked that it's exactly 64×64:\n\n**[green_leaf_icon_64.png](file:///Users/user/.gemini/antigravity-cli/brain/ses_agy_rec_01/green_leaf_icon_64.png)**\n`/Users/user/.gemini/antigravity-cli/brain/ses_agy_rec_01/green_leaf_icon_64.png`\n\nThe image generator only makes large images, so I shrank its output to 64×64 and saved it as PNG. The full-size original JPG is in the same folder: [green_leaf_icon_64_1798170054032.jpg](file:///Users/user/.gemini/antigravity-cli/brain/ses_agy_rec_01/green_leaf_icon_64_1798170054032.jpg).\n",
                (19813, 1062),
                Some((Some(89780), Some(0))),
                None,
            ),
            (
                Arc::new(ClaudeCodeHarness),
                "claude.jsonl",
                Some("ses_claude_rec_01"),
                "Applied parser patch.",
                (170, 55),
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
                "pi.jsonl",
                Some("ses_pi_rec_01@1f92008dc8753ba3"),
                "Pi audit complete.",
                (150, 45),
                Some((Some(50), None)),
                None,
            ),
            (
                Arc::new(OpenCodeHarness),
                "opencode.jsonl",
                Some("ses_opencode_rec_01"),
                "OpenCode stream parsed.",
                (150, 45),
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
        assert_eq!(cases.len(), DefaultHarnessRegistry::default().all().len());
        let fixtures_dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/streams");

        for (backend, file, conv, text, (tok_in, tok_out), usage_meta, unknown_in_fixture) in cases
        {
            let label = backend.class_name();
            let raw = std::fs::read_to_string(fixtures_dir.join(file))?;
            let mut summary = StreamSummary::default();
            let mut all_events = Vec::new();
            for line in raw.lines() {
                let events = backend.parse_stream_line(line, StreamSource::Stdout);
                summary.fold_events(StreamSource::Stdout, events.clone());
                all_events.extend(events);
            }
            assert_eq!(
                summary.quota_status,
                QuotaStatus::Healthy,
                "unexpected stdout quota for {label}"
            );

            let expected_unknown = unknown_in_fixture.unwrap_or_else(|| {
                let probe =
                    backend.parse_stream_line(r#"{"type":"unmapped_probe"}"#, StreamSource::Stdout);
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
                if let HarnessStreamEvent::Usage {
                    cached_input_tokens,
                    reasoning_tokens,
                    ..
                } = ev
                {
                    Some((*cached_input_tokens, *reasoning_tokens))
                } else {
                    None
                }
            });
            assert_eq!(got_conv, conv, "Conversation mismatch for {label}");
            assert_eq!(got_meta, usage_meta, "usage meta mismatch for {label}");
            assert_eq!(summary.text, text, "text mismatch for {label}");
            assert_eq!(
                summary.token_usage,
                TokenUsage {
                    input_tokens: tok_in,
                    output_tokens: tok_out
                }
            );
            assert_eq!(summary.unknown_event_count, 1);
            assert_eq!(summary.unknown_event_kinds.get(expected_unknown), Some(&1));
            assert!(matches!(
                summary.quota_status,
                QuotaStatus::Exhausted { .. }
            ));
        }

        let agy_failed = AntigravityHarness.parse_stream_line(
            r#"{"conversation_id":"conv-429","status":"FAILED","response":"Tool crashed"}"#,
            StreamSource::Stdout,
        );
        assert!(agy_failed.iter().any(
            |ev| matches!(ev, HarnessStreamEvent::Error { message } if message == "Tool crashed")
        ));
        assert!(
            !agy_failed
                .iter()
                .any(|ev| matches!(ev, HarnessStreamEvent::Quota { .. }))
        );
        Ok(())
    }

    pub(super) fn assert_caps_match(
        h: &dyn CliHarnessBackend,
        stream_fixture: &str,
        command_fixtures: &[(&str, &str)],
    ) {
        // A workspace is known, as in a flow run, so classes that keep sessions only there can
        // show that they resume.
        let base = AgentInvocation {
            workspace_root: Some("/ws".into()),
            ..preview_invocation(None, None, String::new(), "task".to_owned())
        };
        let cmd = h.build_invocation(&base);
        let mut all = base.clone();
        (all.permissions.read, all.permissions.edit) = (true, true);
        (all.permissions.shell, all.permissions.web) = (true, true);
        let limits_passed = h.build_invocation(&all) != cmd;
        let sys = h.build_invocation(&preview_invocation(
            None,
            None,
            "rules".to_owned(),
            "task".to_owned(),
        ));
        let resume = h.build_invocation(&AgentInvocation {
            conversation: ConversationMode::Resume {
                conversation_id: "c1".into(),
            },
            ..base.clone()
        });
        let fork = h.build_invocation(&AgentInvocation {
            conversation: ConversationMode::Fork {
                conversation_id: "c1".into(),
            },
            ..base.clone()
        });
        let mcp = h.build_invocation(&AgentInvocation {
            mcp_servers: vec![McpServerSpec {
                name: "s".into(),
                command: "c".into(),
                args: Vec::new(),
                env_names: Vec::new(),
            }],
            ..base
        });
        let evs: Vec<_> = stream_fixture
            .lines()
            .flat_map(|line| h.parse_stream_line(line, StreamSource::Stdout))
            .collect();
        // A parser without a fixture could not be checked for meters, so a class cannot add
        // one silently.
        assert!(
            h.output_parsers()
                .iter()
                .all(|parser| command_fixtures.iter().any(|(name, _)| name == parser)),
            "{}: every output parser needs a command fixture",
            h.class_name()
        );
        let has_meters = command_fixtures.iter().any(|(parser, stdout)| {
            h.output_parsers().contains(parser) && {
                let spec = HarnessCommandSpec {
                    command: format!("/{parser}"),
                    label: String::new(),
                    description: String::new(),
                    cli_args_preview: String::new(),
                    args: Some(vec![(*parser).to_owned()]),
                    output_parser: Some((*parser).to_owned()),
                };
                let out = HarnessCommandOutput {
                    exit_code: Some(0),
                    stdout: (*stdout).to_owned(),
                    ..HarnessCommandOutput::default()
                };
                h.parse_command_output(&spec, &out).iter().any(|section| {
                    matches!(section, HarnessReportSection::Meters { meters, .. } if !meters.is_empty())
                })
            }
        });

        let actual = h.harness_capabilities();
        let expected = HarnessCapabilities {
            structured_stream: cmd.args.iter().any(|a| a.contains("json"))
                && evs.iter().any(|e| {
                    !matches!(
                        e,
                        HarnessStreamEvent::Text { .. }
                            | HarnessStreamEvent::Unknown { .. }
                            | HarnessStreamEvent::UnknownEvent { .. }
                    )
                }),
            system_prompt: sys.args.iter().any(|a| a == "rules")
                && (sys.args.iter().any(|a| a == "task" || a.ends_with("=task"))
                    || sys.stdin.as_deref() == Some("task")),
            resume: resume != cmd,
            fork: fork != cmd,
            reasoning_stream: evs
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Reasoning { .. })),
            mcp: mcp.args != cmd.args
                || mcp
                    .scratch_files
                    .iter()
                    .any(|f| f.relative_path == "mcp.json"),
            // A class offers the switch for its CLI's sub-agents (a run with it off starts none)
            // only when it reads them; one that reads them but cannot keep its CLI from starting
            // them offers no switch.
            sub_agents: actual.sub_agents && h.reports_sub_agents(),
            plan_windows: has_meters,
            list_models: h.output_parsers().iter().any(|p| p.contains("model")),
            asset_generation: evs
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Asset { .. })),
            reasoning: actual.reasoning,
            session_resume: resume != cmd,
            session_fork: fork != cmd,
            cost_reporting: actual.cost_reporting,
            web_tools: actual.web_tools,
            permission_rules: actual.permission_rules,
            local_model_server: actual.local_model_server,
            // A line that opens a tool call without closing it: the start shows live.
            live_tool_events: stream_fixture.lines().any(|line| {
                let evs = h.parse_stream_line(line, StreamSource::Stdout);
                evs.iter()
                    .any(|e| matches!(e, HarnessStreamEvent::ToolCall { .. }))
                    && !evs
                        .iter()
                        .any(|e| matches!(e, HarnessStreamEvent::ToolResult { .. }))
            }),
            // Confirmed per checked version, not derived; a class that claims it must at least
            // pass a run with every tool off differently from one with every tool on.
            holds_tool_limits: actual.holds_tool_limits && limits_passed,
        };
        assert_eq!(actual, expected, "{}", h.class_name());
    }
}

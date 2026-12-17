use std::path::{Path, PathBuf};

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, ConversationMode, HarnessCapabilities, HarnessCommandLine,
    HarnessCommandOutput, HarnessCommandSpec, HarnessId, HarnessReportSection, HarnessStreamEvent,
    LoginState, McpServerSpec, ReportFact, ReportTone, ScratchFile, StreamSource, ToolPermissions,
    UsageScope, WORKSPACE_DIR_NAME,
};
use serde_json::{Map, Value};

use super::{
    build_usage_event, ev_reasoning, ev_unknown_event, impl_cli_harness_backend,
    parse_structured_or_text_line, push_optional_flags, resolve_resume_id, trimmed_effort,
};
use crate::parser::{detect_quota_in_text, first_non_empty_str, parse_generic_json_events};

/// The thinking levels `pi --help` documents for `--thinking`.
const PI_THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Pi's built-in tools, grouped by the permission that grants them.
const PI_READ_TOOLS: [&str; 4] = ["read", "grep", "find", "ls"];
const PI_EDIT_TOOLS: [&str; 2] = ["edit", "write"];
const PI_SHELL_TOOLS: [&str; 1] = ["bash"];

/// The extension that registers a run's MCP servers with Pi (`--extension`), before generation.
const PI_MCP_EXTENSION: &str = include_str!("../assets/pi_mcp.ts");
/// The spot in [`PI_MCP_EXTENSION`] that generation replaces with the run's servers.
const PI_MCP_SERVERS_SLOT: &str = "[] /* __PROMETHEON_MCP_SERVERS__ */";
/// File name of the generated extension in the run's scratch folder.
pub const PI_MCP_EXTENSION_FILE: &str = "pi_mcp.ts";

/// Output parser of the command that runs `pi --list-models`.
const MODELS_PARSER: &str = "models";
/// Output parser of the command that runs `pi auth check --json`.
const AUTH_PARSER: &str = "auth";

/// How the user pays for the model Pi runs, as `pi auth check` reveals it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PiBillingMode {
    /// Signed in with an account (OAuth): the user's subscription plan pays.
    Plan,
    /// An API key: every token is billed.
    Billed,
    Unknown,
}

/// Concrete `CliHarnessBackend` implementation for Pi (`pi`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PiHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for PiHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("Pi")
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
                "sessions".to_owned(),
            ]
        }

        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                structured_stream: true,
                system_prompt: true,
                resume: true,
                fork: true,
                reasoning_stream: true,
                list_models: true,
                reasoning: true,
                session_resume: true,
                session_fork: true,
                cost_reporting: true,
                permission_rules: true,
                mcp: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            // Pi takes the value after each of these flags verbatim, even when it starts with `-`.
            let mut args = vec!["--print".to_owned(), "--mode".to_owned(), "json".to_owned()];
            push_optional_flags(&mut args, invocation, None, Some("--append-system-prompt"));
            if let Some(level) = trimmed_effort(invocation)
                .filter(|level| PI_THINKING_LEVELS.contains(level))
            {
                args.push("--thinking".to_owned());
                args.push(level.to_owned());
            }
            args.push("--session-dir".to_owned());
            args.push(pi_session_dir(&invocation.scratch_dir).to_string_lossy().into_owned());
            let (allowed, denied) = pi_tool_lists(&invocation.permissions);
            // An `mcp__` entry in `--tools` keeps only the MCP tools it names, so the user's own
            // MCP servers stay out of a run that has servers of its own.
            let tools: Vec<String> = allowed
                .iter()
                .map(|tool| (*tool).to_owned())
                .chain(invocation.mcp_servers.iter().map(|s| pi_mcp_tool_pattern(&s.name)))
                .collect();
            if !tools.is_empty() {
                args.push("--tools".to_owned());
                args.push(tools.join(","));
            }
            if !denied.is_empty() {
                args.push("--exclude-tools".to_owned());
                args.push(denied.join(","));
            }
            let mut scratch_files = Vec::new();
            if invocation.mcp_servers.is_empty() {
                // No server of the run's own: the user's MCP servers are off as well.
                args.push("--no-mcp".to_owned());
            } else {
                scratch_files.push(pi_mcp_extension(&invocation.mcp_servers));
                args.push("--extension".to_owned());
                args.push(
                    invocation
                        .scratch_dir
                        .join(PI_MCP_EXTENSION_FILE)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            // The user's extensions stay on; their skills, prompt templates and context files
            // (AGENTS.md, CLAUDE.md) stay out of the run.
            args.extend(
                ["--no-skills", "--no-prompt-templates", "--no-context-files"].map(str::to_owned),
            );
            if let Some(conversation) = resolve_resume_id(invocation, true) {
                let (session_id, folder_key) = split_conversation_id(conversation);
                let forked = invocation.fork_session == Some(true)
                    || matches!(invocation.conversation, ConversationMode::Fork { .. })
                    || folder_key.is_some_and(|key| key != folder_key_of(&invocation.working_dir));
                // A Pi session belongs to the folder it was recorded in: in another folder it is
                // forked into the current one instead of reopened.
                args.push(if forked { "--fork" } else { "--session" }.to_owned());
                args.push(session_id.to_owned());
            }

            // Pi parses `@...` positional arguments as file references even after `--`; in
            // print mode it reads piped stdin verbatim as the prompt message.
            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                stdin: Some(
                    invocation
                        .stdin_prompt
                        .clone()
                        .unwrap_or_else(|| invocation.prompt.clone()),
                ),
                scratch_files,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_pi_json)
        }

        fn output_parsers(&self) -> &'static [&'static str] {
            &[MODELS_PARSER, AUTH_PARSER]
        }

        fn parse_command_output(
            &self,
            spec: &HarnessCommandSpec,
            output: &HarnessCommandOutput,
        ) -> Vec<HarnessReportSection> {
            if output.timed_out {
                return Vec::new();
            }
            match spec.output_parser.as_deref() {
                Some(MODELS_PARSER) if output.exit_code == Some(0) => {
                    parse_pi_model_list(&output.stdout)
                }
                Some(AUTH_PARSER) => pi_auth_report(output),
                Some(_) | None => Vec::new(),
            }
        }

        fn login_probe(&self) -> Option<HarnessCommandLine> {
            // `--no-refresh`: the probe reads the stored state and never renews a credential.
            let args = ["auth", "check", "--json", "--no-refresh"];
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: args.map(str::to_owned).to_vec(),
                ..HarnessCommandLine::default()
            })
        }

        fn parse_login_probe(&self, output: &HarnessCommandOutput) -> LoginState {
            if output.timed_out {
                return LoginState::Unknown;
            }
            match pi_auth_status(&output.stdout).as_deref() {
                Some("ready") => LoginState::SignedIn,
                Some("not_ready" | "invalid") => LoginState::SignedOut,
                Some(_) | None => LoginState::Unknown,
            }
        }
    }
}

/// Where Pi keeps its sessions: inside the workspace's `.prometheon` folder that holds the run's
/// scratch folder, so a later run of any folder of the workspace finds them. Falls back to the
/// scratch folder itself when it lies outside a workspace.
fn pi_session_dir(scratch_dir: &Path) -> PathBuf {
    scratch_dir
        .ancestors()
        .find(|dir| {
            dir.file_name()
                .is_some_and(|name| name == WORKSPACE_DIR_NAME)
        })
        .map_or_else(
            || scratch_dir.join("pi-sessions"),
            |root| root.join("harness-sessions").join("pi"),
        )
}

/// Pure. The bundled Pi extension with the run's MCP servers written in, to stage in the run's
/// scratch folder. It holds server commands and environment variable names, never their values.
#[must_use]
pub fn pi_mcp_extension(servers: &[McpServerSpec]) -> ScratchFile {
    let servers = serde_json::to_string(servers).unwrap_or_else(|_| "[]".to_owned());
    ScratchFile {
        relative_path: PI_MCP_EXTENSION_FILE.to_owned(),
        contents: PI_MCP_EXTENSION.replacen(PI_MCP_SERVERS_SLOT, &servers, 1),
    }
}

/// The `--tools` pattern of every tool of one MCP server: Pi names them `mcp__<server>__<tool>`
/// with each character other than a letter, a digit or `_` replaced by `_`.
fn pi_mcp_tool_pattern(server: &str) -> String {
    let name: String = server
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("mcp__{name}__*")
}

/// Allowed and denied built-in tools. Only built-in names are denied, so MCP tools stay.
fn pi_tool_lists(p: &ToolPermissions) -> (Vec<&'static str>, Vec<&'static str>) {
    let groups: [(bool, &[&'static str]); 3] = [
        (p.read, &PI_READ_TOOLS),
        (p.edit, &PI_EDIT_TOOLS),
        (p.shell, &PI_SHELL_TOOLS),
    ];
    let mut allowed = Vec::new();
    let mut denied = Vec::new();
    for (granted, tools) in groups {
        if granted { &mut allowed } else { &mut denied }.extend_from_slice(tools);
    }
    (allowed, denied)
}

/// A stable short key of a folder path (FNV-1a), so a conversation id records where its
/// session was made without carrying the path itself.
fn folder_key_of(path: &Path) -> String {
    let hash = path
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |acc, byte| {
            (acc ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    format!("{hash:016x}")
}

/// `<session id>@<folder key>` back into its parts. An id without a key is taken as is.
fn split_conversation_id(conversation: &str) -> (&str, Option<&str>) {
    match conversation.rsplit_once('@') {
        Some((id, key)) if !id.is_empty() && !key.is_empty() => (id, Some(key)),
        Some(_) | None => (conversation, None),
    }
}

fn parse_pi_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match map.get("type").and_then(Value::as_str) {
        Some("session") => {
            let Some(id) = first_non_empty_str(map, &["id"]) else {
                return Vec::new();
            };
            let conversation_id = match first_non_empty_str(map, &["cwd"]) {
                Some(cwd) => format!("{id}@{}", folder_key_of(Path::new(cwd))),
                None => id.to_owned(),
            };
            vec![
                HarnessStreamEvent::SessionStarted {
                    session_id: id.to_owned(),
                    model: None,
                },
                HarnessStreamEvent::Conversation { conversation_id },
            ]
        }
        Some("message_update") => {
            let Some(event) = map.get("assistantMessageEvent").and_then(Value::as_object) else {
                return Vec::new();
            };
            match event.get("type").and_then(Value::as_str) {
                Some("text_delta") => first_non_empty_str(event, &["delta"])
                    .map(|text| HarnessStreamEvent::TextDelta {
                        text: text.to_owned(),
                    })
                    .into_iter()
                    .collect(),
                Some("thinking_end") => ev_reasoning(first_non_empty_str(event, &["content"])),
                Some(_) | None => Vec::new(),
            }
        }
        Some("message_end") => map
            .get("message")
            .and_then(Value::as_object)
            .filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
            .map(|message| pi_assistant_message_end(message, source))
            .unwrap_or_default(),
        Some("tool_execution_start") => vec![HarnessStreamEvent::ToolCall {
            name: pi_tool_name(map),
            summary: crate::parser::value_summary(map.get("args")),
            call_id: first_non_empty_str(map, &["toolCallId"]).map(str::to_owned),
        }],
        Some("tool_execution_end") => vec![HarnessStreamEvent::ToolResult {
            name: pi_tool_name(map),
            ok: map.get("isError").and_then(Value::as_bool) != Some(true),
            summary: crate::parser::value_summary(map.get("result")),
            call_id: first_non_empty_str(map, &["toolCallId"]).map(str::to_owned),
        }],
        // `agent_end` can be followed by an automatic retry or compaction; only `agent_settled`
        // says the run is over.
        Some("agent_settled") if source == StreamSource::Stdout => {
            vec![HarnessStreamEvent::Final {
                text: String::new(),
                json: Some(Value::Object(map.clone())),
            }]
        }
        Some(
            "agent_start"
            | "agent_end"
            | "agent_settled"
            | "turn_start"
            | "turn_end"
            | "message_start"
            | "tool_execution_update"
            | "auto_retry_start"
            | "auto_retry_end"
            | "auto_compaction_start"
            | "auto_compaction_end",
        ) => Vec::new(),
        Some("error") | None => parse_generic_json_events(map, trimmed, source),
        Some(other) => ev_unknown_event(other, trimmed),
    }
}

fn pi_tool_name(map: &Map<String, Value>) -> String {
    first_non_empty_str(map, &["toolName"])
        .unwrap_or("tool")
        .to_owned()
}

/// Usage of one assistant message (input includes cache writes; cached = cache reads), its
/// answer when it ended the turn normally, or an error when it stopped on a failure.
fn pi_assistant_message_end(
    message: &Map<String, Value>,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    let usage = message.get("usage").and_then(Value::as_object);
    let field = |key: &str| usage.and_then(|u| u.get(key)).and_then(Value::as_u64);
    let cost = usage
        .and_then(|u| u.get("cost"))
        .and_then(|cost| cost.get("total"))
        .and_then(Value::as_f64);
    let model = first_non_empty_str(message, &["model"]).map(str::to_owned);
    let mut events: Vec<HarnessStreamEvent> = build_usage_event(
        field("input"),
        field("output"),
        field("cacheWrite"),
        field("cacheRead"),
        None,
        cost,
        model,
        UsageScope::Delta,
    )
    .into_iter()
    .collect();
    match message.get("stopReason").and_then(Value::as_str) {
        Some(reason @ ("error" | "aborted")) => {
            let text = first_non_empty_str(message, &["errorMessage"])
                .map_or_else(|| format!("pi stopped: {reason}"), str::to_owned);
            events.extend(
                detect_quota_in_text(&text).map(|status| HarnessStreamEvent::Quota { status }),
            );
            events.insert(0, HarnessStreamEvent::Error { message: text });
        }
        Some("stop") if source == StreamSource::Stdout => {
            let text = message
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("");
            events.push(HarnessStreamEvent::Result { text, json: None });
        }
        Some(_) | None => {}
    }
    events
}

/// One model id per row as `--model` takes it (`provider/id`), from `pi --list-models`.
fn parse_pi_model_list(stdout: &str) -> Vec<HarnessReportSection> {
    let rows: Vec<Vec<String>> = stdout
        .lines()
        .filter_map(|line| {
            let mut cols = line.split_whitespace();
            let (provider, model) = (cols.next()?, cols.next()?);
            (!provider.eq_ignore_ascii_case("provider"))
                .then(|| vec![format!("{provider}/{model}")])
        })
        .collect();
    if rows.is_empty() {
        return Vec::new();
    }
    vec![HarnessReportSection::Table {
        title: "Models".to_owned(),
        columns: vec!["Model".to_owned()],
        rows,
    }]
}

/// The objects of a `pi auth check --json` answer that describe a provider: the answer itself,
/// the entries of an array answer, or those under `providers`. Credential fields are never read.
fn pi_auth_entries(stdout: &str) -> Vec<Map<String, Value>> {
    let Ok(value) = serde_json::from_str::<Value>(stdout) else {
        return Vec::new();
    };
    let nested = match value.get("providers") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(by_name)) => by_name.values().cloned().collect(),
        Some(_) | None => Vec::new(),
    };
    let top = match value {
        Value::Array(items) => items,
        other @ Value::Object(_) => vec![other],
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    };
    top.into_iter()
        .chain(nested)
        .filter_map(|item| match item {
            Value::Object(map) => Some(map),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_) => None,
        })
        .collect()
}

/// `ready` when any provider is ready, else the first status reported.
fn pi_auth_status(stdout: &str) -> Option<String> {
    let statuses: Vec<String> = pi_auth_entries(stdout)
        .iter()
        .filter_map(|entry| first_non_empty_str(entry, &["status"]).map(str::to_ascii_lowercase))
        .collect();
    statuses
        .iter()
        .find(|status| *status == "ready")
        .or_else(|| statuses.first())
        .cloned()
}

/// Pure. `oauth` means the user's plan pays, `api_key` means tokens are billed.
#[must_use]
pub fn pi_billing_mode(stdout: &str) -> PiBillingMode {
    let kinds = pi_auth_entries(stdout).into_iter().filter_map(|entry| {
        first_non_empty_str(
            &entry,
            &["type", "authType", "auth_type", "credentialType", "source"],
        )
        .map(str::to_ascii_lowercase)
    });
    for kind in kinds {
        match kind.as_str() {
            "oauth" => return PiBillingMode::Plan,
            "api_key" | "apikey" | "api-key" => return PiBillingMode::Billed,
            _ => {}
        }
    }
    PiBillingMode::Unknown
}

fn pi_auth_report(output: &HarnessCommandOutput) -> Vec<HarnessReportSection> {
    let (signed_in, tone) = match pi_auth_status(&output.stdout).as_deref() {
        Some("ready") => ("Yes", ReportTone::Good),
        Some("not_ready" | "invalid") => ("No", ReportTone::Warning),
        Some(_) | None => return Vec::new(),
    };
    let billing = match pi_billing_mode(&output.stdout) {
        PiBillingMode::Plan => "Plan",
        PiBillingMode::Billed => "Billed per token",
        PiBillingMode::Unknown => "Unknown",
    };
    vec![HarnessReportSection::Facts {
        title: "Sign-in".to_owned(),
        items: vec![
            ReportFact {
                label: "Signed in".to_owned(),
                value: signed_in.to_owned(),
                tone,
            },
            ReportFact {
                label: "Billing".to_owned(),
                value: billing.to_owned(),
                tone: ReportTone::Neutral,
            },
        ],
    }]
}

#[cfg(test)]
mod tests {
    use std::{path::Path, process::Stdio, time::Duration};

    use flow_contracts::{
        AgentInvocation, CliHarnessBackend, ConversationMode, EffortId, HarnessCommandOutput,
        HarnessCommandSpec, HarnessReportSection, HarnessStreamEvent, LoginState, StreamSource,
        TokenUsage, ToolPermissions,
    };
    use tokio::io::AsyncWriteExt;

    use super::{PiBillingMode, PiHarness, pi_billing_mode};
    use crate::{
        classes::{preview_invocation, tests::assert_caps_match},
        runner::StreamSummary,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn spec(parser: &str) -> HarnessCommandSpec {
        HarnessCommandSpec {
            command: format!("/{parser}"),
            label: String::new(),
            description: String::new(),
            cli_args_preview: String::new(),
            args: None,
            output_parser: Some(parser.to_owned()),
        }
    }

    fn output(code: i32, stdout: &str) -> HarnessCommandOutput {
        HarnessCommandOutput {
            exit_code: Some(code),
            stdout: stdout.to_owned(),
            ..HarnessCommandOutput::default()
        }
    }

    #[test]
    fn pi_capabilities_match_behavior() {
        assert_caps_match(
            &PiHarness,
            include_str!("../../../../tests/fixtures/streams/pi.jsonl"),
            &[
                ("models", "provider model\nanthropic claude-x\n"),
                ("auth", r#"{"status":"ready","type":"oauth"}"#),
            ],
        );
    }

    #[test]
    fn pi_invocation_passes_json_mode_model_thinking_prompt_session_dir_and_tools() {
        let mut inv = preview_invocation(
            Some("anthropic/claude-x".to_owned()),
            Some(EffortId::new("max")),
            "- rules".to_owned(),
            "task".to_owned(),
        );
        inv.scratch_dir = "/ws/.prometheon/runs/r1/scratch/n1".into();
        inv.permissions = ToolPermissions {
            read: true,
            edit: false,
            shell: true,
            web: false,
            library_item_ids: Vec::new(),
        };
        let cmd = PiHarness.build_invocation(&inv);
        let joined = cmd.args.join(" ");
        for expected in [
            "--print --mode json",
            "--model anthropic/claude-x",
            "--append-system-prompt - rules",
            "--thinking max",
            "--session-dir /ws/.prometheon/harness-sessions/pi",
            "--tools read,grep,find,ls,bash",
            "--exclude-tools edit,write",
            "--no-skills",
        ] {
            assert!(joined.contains(expected), "{expected} missing in {joined}");
        }
        assert_eq!(cmd.stdin.as_deref(), Some("task"));
        inv.effort = Some(EffortId::new("ultra"));
        assert!(
            !PiHarness
                .build_invocation(&inv)
                .args
                .contains(&"--thinking".to_owned())
        );
    }

    #[test]
    fn pi_probes_read_login_billing_and_models_without_credentials() {
        for (stdout, login, billing) in [
            (
                r#"{"status":"ready","type":"oauth"}"#,
                LoginState::SignedIn,
                PiBillingMode::Plan,
            ),
            (
                r#"[{"status":"ready","type":"api_key"}]"#,
                LoginState::SignedIn,
                PiBillingMode::Billed,
            ),
            (
                r#"{"providers":{"x":{"status":"not_ready"}}}"#,
                LoginState::SignedOut,
                PiBillingMode::Unknown,
            ),
            ("not json", LoginState::Unknown, PiBillingMode::Unknown),
        ] {
            assert_eq!(
                PiHarness.parse_login_probe(&output(0, stdout)),
                login,
                "{stdout}"
            );
            assert_eq!(pi_billing_mode(stdout), billing, "{stdout}");
        }
        let probe = PiHarness.login_probe().map(|c| c.args.join(" "));
        assert_eq!(probe.as_deref(), Some("auth check --json --no-refresh"));
        let models = PiHarness.parse_command_output(
            &spec("models"),
            &output(
                0,
                "provider  model    context\nanthropic claude-x 200K\nopenai gpt-y 128K\n",
            ),
        );
        assert!(
            matches!(models.as_slice(), [HarnessReportSection::Table { rows, .. }]
            if rows == &[vec!["anthropic/claude-x".to_owned()], vec!["openai/gpt-y".to_owned()]])
        );
    }

    /// Runs the fake Pi with the command line the class builds and parses what it prints.
    async fn run_fake(
        inv: &AgentInvocation,
    ) -> Result<(Option<i32>, Vec<HarnessStreamEvent>), Box<dyn std::error::Error>> {
        let cmd = PiHarness.build_invocation(inv);
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-pi.mjs");
        let mut child = tokio::process::Command::new("node")
            .arg(script)
            .args(&cmd.args)
            .current_dir(&inv.working_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(cmd.stdin.unwrap_or_default().as_bytes())
                .await?;
        }
        let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output()).await??;
        let events = String::from_utf8_lossy(&out.stdout)
            .lines()
            .flat_map(|line| PiHarness.parse_stream_line(line, StreamSource::Stdout))
            .collect();
        Ok((out.status.code(), events))
    }

    fn conversation_of(events: &[HarnessStreamEvent]) -> Option<String> {
        events.iter().find_map(|e| {
            if let HarnessStreamEvent::Conversation { conversation_id } = e {
                Some(conversation_id.clone())
            } else {
                None
            }
        })
    }

    #[tokio::test]
    async fn fake_pi_streams_tokens_settles_fails_on_stop_reason_and_resumes_or_forks() -> TestResult
    {
        let tmp = tempfile::TempDir::new()?;
        let ws = tmp.path().canonicalize()?;
        let (a, b) = (ws.join("a"), ws.join("b"));
        std::fs::create_dir_all(&a)?;
        std::fs::create_dir_all(&b)?;
        let mut inv = preview_invocation(None, None, String::new(), "work".to_owned());
        inv.scratch_dir = ws.join(".prometheon/runs/r1/scratch/n1");
        inv.working_dir = a.clone();

        let (code, events) = run_fake(&inv).await?;
        assert_eq!(code, Some(0));
        let mut summary = StreamSummary::default();
        summary.fold_events(StreamSource::Stdout, events.clone());
        // input = fresh + cache writes, summed over both assistant messages.
        assert_eq!(
            summary.token_usage,
            TokenUsage {
                input_tokens: 115,
                output_tokens: 27
            }
        );
        assert_eq!(summary.text, "Done.");
        let last_final = events
            .iter()
            .rposition(|e| matches!(e, HarnessStreamEvent::Final { .. }));
        assert_eq!(
            last_final,
            Some(events.len() - 1),
            "Final only at agent_settled"
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, HarnessStreamEvent::Final { .. }))
                .count(),
            1
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Reasoning { .. }))
        );

        let conversation = conversation_of(&events).ok_or("no conversation id")?;
        inv.conversation = ConversationMode::Resume {
            conversation_id: conversation.clone(),
        };
        let (code, same) = run_fake(&inv).await?;
        assert_eq!(code, Some(0), "same folder reopens with --session");
        assert_eq!(conversation_of(&same), Some(conversation.clone()));

        inv.working_dir = b;
        assert!(
            PiHarness
                .build_invocation(&inv)
                .args
                .contains(&"--fork".to_owned())
        );
        let (code, moved) = run_fake(&inv).await?;
        assert_eq!(code, Some(0), "moved folder forks");
        assert_ne!(conversation_of(&moved), Some(conversation));

        inv.conversation = ConversationMode::Fresh;
        inv.prompt = "please fail".to_owned();
        let (code, failed) = run_fake(&inv).await?;
        assert_eq!(code, Some(0));
        assert!(failed.iter().any(|e| matches!(e, HarnessStreamEvent::Error { message } if message == "provider overloaded")));
        Ok(())
    }
}

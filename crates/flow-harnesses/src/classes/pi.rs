use std::{collections::BTreeSet, path::Path};

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, DiscoveredModels, HarnessCapabilities, HarnessCommandLine,
    HarnessCommandOutput, HarnessCommandSpec, HarnessId, HarnessModelDef, HarnessReportSection,
    HarnessStreamEvent, McpServerSpec, ReportFact, ReportTone, ScratchFile, StreamSource,
    TelemetryReportingState, ToolPermissions, UsageScope, WorkspacePaths,
};
use serde_json::{Map, Value};

use super::{
    UsageFields, build_usage_event, effective_stdin_prompt, ev_reasoning, ev_text_delta,
    ev_unknown_event, impl_cli_harness_backend, is_fork_requested, is_safe_model_id,
    parse_structured_or_text_line, push_optional_flags, resolve_resume_id, trimmed_effort,
};
use crate::parser::{detect_quota_in_text, first_non_empty_str, parse_generic_json_events};

/// The thinking levels `pi --help` documents for `--thinking`.
const PI_THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

const PI_HARNESS_ID: &str = "Pi";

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
///
/// Sign-in: `pi auth check` answers only for one provider or model, so there is no sign-in
/// probe (detection reports Unknown), and `/login` runs only when its arguments name a
/// `--provider` or `--model`.
///
/// shortcut: when a run has MCP servers of its own, the user's `mcp.json` servers still connect
/// (their tools stay hidden through `--tools mcp__<server>__*`). Pi 1.8.0 has no flag that turns
/// off only the file-configured servers (`--no-mcp` also drops the ones the run's extension
/// registers), and a `mcp.json` server with the same name as the run's takes precedence over it.
///
/// Clean runs: every run passes `--no-skills --no-prompt-templates --no-context-files` (the last
/// one keeps `AGENTS.md` and `CLAUDE.md` out), and `--no-mcp` when the run has no MCP server of
/// its own, all read in `pi --help` 1.8.0. Not held: the user's own extensions, which stay on,
/// and Pi's own folder of settings and sign-in, which every run reads. See
/// `docs/cli-isolation-limits.md`.
///
/// Sub-agents: Pi 1.8.0 has none. Asked to start two, it said it has no sub-agent tool and ran
/// the work with its own `bash` (`tests/fixtures/subagents/pi-first.stdout.jsonl`), so the class
/// reads none (`reports_sub_agents` stays false).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PiHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for PiHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new(PI_HARNESS_ID)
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
                live_tool_events: true,
                system_prompt: true,
                resume: true,
                fork: true,
                reasoning_stream: true,
                list_models: true,
                reasoning: true,
                session_resume: true,
                session_fork: true,
                cost_reporting: true,
                mcp: true,
                // `--tools`, `--exclude-tools` and `--no-mcp` hold the limits (confirmed for 1.8.0).
                holds_tool_limits: true,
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
            // Sessions are kept only inside a known workspace; without one each run is fresh.
            let session_dir = invocation
                .workspace_root
                .as_deref()
                .and_then(|root| WorkspacePaths::of(root).harness_sessions_dir(PI_HARNESS_ID));
            match &session_dir {
                Some(dir) => {
                    args.push("--session-dir".to_owned());
                    args.push(dir.to_string_lossy().into_owned());
                }
                None => args.push("--no-session".to_owned()),
            }
            let (allowed, denied) = pi_tool_lists(&invocation.permissions);
            // An `mcp__` entry in `--tools` keeps only the MCP tools it names, so the user's own
            // MCP servers stay out of a run that has servers of its own.
            let tools: Vec<String> = allowed
                .iter()
                .map(|tool| (*tool).to_owned())
                .chain(invocation.mcp_servers.iter().map(|s| pi_mcp_tool_pattern(&s.name)))
                .collect();
            if tools.is_empty() {
                // Nothing allowed: `--no-tools` turns the person's extension tools off too,
                // where a denylist of the built-ins would leave them on (confirmed for 1.8.0).
                args.push("--no-tools".to_owned());
            } else {
                args.push("--tools".to_owned());
                args.push(tools.join(","));
                if !denied.is_empty() {
                    args.push("--exclude-tools".to_owned());
                    args.push(denied.join(","));
                }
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
            if session_dir.is_some()
                && let Some(conversation) = resolve_resume_id(invocation, true)
            {
                let (session_id, folder_key) = split_conversation_id(conversation);
                let forked = is_fork_requested(invocation)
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
                stdin: Some(effective_stdin_prompt(invocation)),
                scratch_files,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_pi_json)
        }

        /// Each assistant `message_end` carries the usage of its message (`Delta`).
        fn live_usage_reporting(&self) -> TelemetryReportingState {
            TelemetryReportingState::Reported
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

        fn command_invocation(
            &self,
            spec: &HarnessCommandSpec,
            extra_args: &[String],
        ) -> Option<HarnessCommandLine> {
            let args: Vec<String> = spec.args.as_ref()?.iter().chain(extra_args).cloned().collect();
            // `pi auth check` fails without a provider or model: nothing runs until one is named.
            let names_target = args.iter().any(|arg| {
                ["--provider", "--model"]
                    .iter()
                    .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
            });
            if spec.output_parser.as_deref() == Some(AUTH_PARSER) && !names_target {
                return None;
            }
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            })
        }

        fn models_probe(&self) -> Option<HarnessCommandLine> {
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: vec!["--list-models".to_owned()],
                ..HarnessCommandLine::default()
            })
        }

        fn parse_models_probe(&self, output: &HarnessCommandOutput) -> DiscoveredModels {
            if output.timed_out || output.exit_code != Some(0) {
                return DiscoveredModels::default();
            }
            let mut seen = BTreeSet::new();
            let models = parse_pi_model_ids(&output.stdout)
                .into_iter()
                .filter(|id| is_safe_model_id(id) && seen.insert(id.clone()))
                .map(|id| HarnessModelDef {
                    label: id.clone(),
                    id,
                    efforts: Vec::new(),
                    default_effort: None,
                    price_per_mtok: None,
                    supports_vision: None,
                    local: None,
                    tokenizer: None,
                })
                .collect();
            DiscoveredModels {
                models,
                default_model: None,
            }
        }
    }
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
                    billing: None,
                },
                HarnessStreamEvent::Conversation { conversation_id },
            ]
        }
        Some("message_update") => {
            let Some(event) = map.get("assistantMessageEvent").and_then(Value::as_object) else {
                return Vec::new();
            };
            match event.get("type").and_then(Value::as_str) {
                Some("text_delta") => ev_text_delta(first_non_empty_str(event, &["delta"])),
                Some("thinking_end") => ev_reasoning(first_non_empty_str(event, &["content"])),
                Some(_) | None => Vec::new(),
            }
        }
        Some("message_end") => map
            .get("message")
            .and_then(Value::as_object)
            .filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
            .map_or_else(Vec::new, |message| {
                pi_assistant_message_end(message, source)
            }),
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
            // No JSON: the run's answer is the last `Result`, and a failure stays a failure.
            vec![HarnessStreamEvent::Final {
                text: String::new(),
                json: None,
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
        UsageFields {
            fresh_input: field("input"),
            output_tokens: field("output"),
            cache_write_tokens: field("cacheWrite"),
            cached_input_tokens: field("cacheRead"),
            cost_usd: cost,
            model,
            ..UsageFields::default()
        },
        UsageScope::Delta,
    )
    .into_iter()
    .collect();
    match message.get("stopReason").and_then(Value::as_str) {
        // `length` is a failure too, as Pi's own text mode treats it.
        Some(reason @ ("error" | "aborted" | "length")) => {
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

fn parse_pi_model_ids(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .skip_while(|line| {
            !line
                .split_whitespace()
                .next()
                .is_some_and(|first| first.eq_ignore_ascii_case("provider"))
        })
        .skip(1)
        .filter_map(|line| {
            let mut cols = line.split_whitespace();
            let (provider, model) = (cols.next()?, cols.next()?);
            Some(format!("{provider}/{model}"))
        })
        .collect()
}

/// One model id per row as `--model` takes it (`provider/id`), from `pi --list-models`. Only
/// rows after the `provider model` header count, so a notice such as "No models available" is
/// never taken for a model.
fn parse_pi_model_list(stdout: &str) -> Vec<HarnessReportSection> {
    let rows: Vec<Vec<String>> = parse_pi_model_ids(stdout)
        .into_iter()
        .map(|id| vec![id])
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

/// The answer of `pi auth check --json`: one object `{status, provider, reason?, authType?}`.
/// Only `status` and `authType` are read; credential fields are never looked at.
fn pi_auth_answer(stdout: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(stdout.trim()).ok()? {
        Value::Object(map) => Some(map),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            None
        }
    }
}

/// Pure. `oauth` means the user's plan pays, `api_key` means tokens are billed.
#[must_use]
pub fn pi_billing_mode(stdout: &str) -> PiBillingMode {
    match pi_auth_answer(stdout)
        .as_ref()
        .and_then(|answer| first_non_empty_str(answer, &["authType"]))
    {
        Some("oauth") => PiBillingMode::Plan,
        Some("api_key") => PiBillingMode::Billed,
        Some(_) | None => PiBillingMode::Unknown,
    }
}

fn pi_auth_report(output: &HarnessCommandOutput) -> Vec<HarnessReportSection> {
    let answer = pi_auth_answer(&output.stdout);
    let status = answer
        .as_ref()
        .and_then(|answer| first_non_empty_str(answer, &["status"]));
    let (signed_in, tone) = match status {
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
    use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};

    use flow_contracts::{
        AgentInvocation, CliHarnessBackend, ConversationMode, EffortId, HarnessAdapter,
        HarnessCommandOutput, HarnessCommandSpec, HarnessId, HarnessOutcome, HarnessReportSection,
        HarnessRequest, HarnessStreamEvent, NodeId, RawLogChunk, ReportFact, RunId, StreamSource,
        TokenUsage, ToolPermissions,
    };
    use tokio::{io::AsyncWriteExt, sync::mpsc};
    use tokio_util::sync::CancellationToken;

    use super::{PiBillingMode, PiHarness, pi_billing_mode};
    use crate::{
        classes::{preview_invocation, tests::assert_caps_match},
        runner::{HeadlessHarnessAdapter, StreamSummary},
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn spec(parser: &str, args: Option<&[&str]>) -> HarnessCommandSpec {
        HarnessCommandSpec {
            command: format!("/{parser}"),
            label: String::new(),
            description: String::new(),
            cli_args_preview: String::new(),
            args: args.map(|items| items.iter().map(|s| (*s).to_owned()).collect()),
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

    fn fake_pi_script() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-pi.mjs")
    }

    #[test]
    fn pi_capabilities_match_behavior() {
        assert_caps_match(
            &PiHarness,
            include_str!("../../../../tests/fixtures/streams/pi.jsonl"),
            &[
                ("models", "provider model\nanthropic claude-x\n"),
                (
                    "auth",
                    r#"{"status":"ready","provider":"x","authType":"oauth"}"#,
                ),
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
        inv.workspace_root = Some("/ws".into());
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
            "--session-dir /ws/.prometheon/harness-sessions/Pi",
            "--tools read,grep,find,ls,bash",
            "--exclude-tools edit,write",
            "--no-skills",
        ] {
            assert!(joined.contains(expected), "{expected} missing in {joined}");
        }
        assert_eq!(cmd.stdin.as_deref(), Some("task"));
        inv.effort = Some(EffortId::new("ultra"));
        inv.model = None;
        let args = PiHarness.build_invocation(&inv).args;
        assert!(!args.contains(&"--thinking".to_owned()));
        assert!(
            !args.contains(&"--model".to_owned()),
            "no model: Pi's own default"
        );
    }

    #[test]
    fn pi_without_a_workspace_keeps_no_session_and_never_resumes() {
        let mut inv = preview_invocation(None, None, String::new(), "task".to_owned());
        inv.conversation = ConversationMode::Resume {
            conversation_id: "ses-1@abc".to_owned(),
        };
        let args = PiHarness.build_invocation(&inv).args;
        assert!(args.contains(&"--no-session".to_owned()));
        for absent in ["--session-dir", "--session", "--fork"] {
            assert!(!args.contains(&absent.to_owned()), "{absent} in {args:?}");
        }
    }

    #[test]
    fn pi_auth_and_models_parsers_read_pi_1_8_output_without_credentials() {
        assert_eq!(PiHarness.login_probe(), None, "no provider known: Unknown");
        let login = spec("auth", Some(&["auth", "check", "--json", "--no-refresh"]));
        assert_eq!(PiHarness.command_invocation(&login, &[]), None);
        let named = PiHarness.command_invocation(&login, &["--provider=anthropic".to_owned()]);
        assert!(named.is_some_and(|c| c.args.contains(&"--no-refresh".to_owned())));

        let fact = |label: &str, value: &str| (label.to_owned(), value.to_owned());
        for (stdout, code, expected) in [
            (
                r#"{"status":"ready","provider":"anthropic","authType":"oauth"}"#,
                0,
                vec![fact("Signed in", "Yes"), fact("Billing", "Plan")],
            ),
            (
                r#"{"status":"ready","provider":"openai","authType":"api_key"}"#,
                0,
                vec![
                    fact("Signed in", "Yes"),
                    fact("Billing", "Billed per token"),
                ],
            ),
            (
                r#"{"status":"not_ready","provider":"x","reason":"credentials_not_configured"}"#,
                1,
                vec![fact("Signed in", "No"), fact("Billing", "Unknown")],
            ),
            ("Auth checks require --provider", 1, Vec::new()),
        ] {
            let got: Vec<(String, String)> = PiHarness
                .parse_command_output(&login, &output(code, stdout))
                .into_iter()
                .flat_map(|section| match section {
                    HarnessReportSection::Facts { items, .. } => items,
                    HarnessReportSection::Table { .. }
                    | HarnessReportSection::Meters { .. }
                    | HarnessReportSection::Diff { .. }
                    | HarnessReportSection::Text { .. } => Vec::new(),
                })
                .map(|ReportFact { label, value, .. }| (label, value))
                .collect();
            assert_eq!(got, expected, "{stdout}");
        }
        assert_eq!(pi_billing_mode("[]"), PiBillingMode::Unknown);

        let models = spec("models", Some(&["--list-models"]));
        let table = PiHarness.parse_command_output(
            &models,
            &output(
                0,
                "provider  model    context\nanthropic claude-x 200K\nopenai gpt-y 128K\n",
            ),
        );
        assert!(
            matches!(table.as_slice(), [HarnessReportSection::Table { rows, .. }]
            if rows == &[vec!["anthropic/claude-x".to_owned()], vec!["openai/gpt-y".to_owned()]])
        );
        let none = output(0, "No models available. Run pi auth login <provider>.\n");
        assert!(PiHarness.parse_command_output(&models, &none).is_empty());
    }

    /// Runs the fake Pi with the command line the class builds and parses what it prints.
    async fn run_fake(
        inv: &AgentInvocation,
    ) -> Result<(Option<i32>, Vec<HarnessStreamEvent>), Box<dyn std::error::Error>> {
        let cmd = PiHarness.build_invocation(inv);
        let mut child = tokio::process::Command::new("node")
            .arg(fake_pi_script())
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

    /// Runs the fake Pi through the real adapter, as a flow node does.
    async fn execute_fake(prompt: &str) -> Result<HarnessOutcome, Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let (workdir, scratch_dir) = (tmp.path().join("work"), tmp.path().join("scratch"));
        std::fs::create_dir_all(&workdir)?;
        std::fs::create_dir_all(&scratch_dir)?;
        let mut inv = preview_invocation(None, None, String::new(), prompt.to_owned());
        inv.workspace_root = Some(tmp.path().to_path_buf());
        let mut command_line = PiHarness.build_invocation(&inv);
        command_line
            .args
            .insert(0, fake_pi_script().to_string_lossy().into_owned());
        command_line.program = "node".to_owned();
        let req = HarnessRequest {
            run_id: RunId::from("run-pi"),
            node_id: NodeId::from("pi-node"),
            iteration: 1,
            harness_id: Some(HarnessId::new("Pi")),
            command_line,
            output_globs: Vec::new(),
            workdir,
            scratch_dir,
            log_file: tmp.path().join("pi.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
        let drain = tokio::spawn(async move { while log_rx.recv().await.is_some() {} });
        let outcome = tokio::time::timeout(
            Duration::from_secs(15),
            HeadlessHarnessAdapter::default().execute(req, log_tx, CancellationToken::new()),
        )
        .await??;
        drain.await?;
        Ok(outcome)
    }

    #[tokio::test]
    async fn an_exit_0_pi_run_fails_on_an_error_or_length_stop_and_passes_after_a_retry()
    -> TestResult {
        let failed = execute_fake("please fail").await?;
        assert_eq!(failed.exit_code, 1);
        assert_eq!(failed.stdout_json, None);
        assert!(failed.stdout_text.contains("provider overloaded"));

        let cut = execute_fake("stop on length").await?;
        assert_eq!(cut.exit_code, 1);
        assert!(cut.stdout_text.contains("length"));

        let retried = execute_fake("retry once").await?;
        assert_eq!(retried.exit_code, 0);
        assert_eq!(retried.stdout_text, "Recovered.");
        Ok(())
    }

    #[tokio::test]
    async fn fake_pi_streams_tokens_settles_and_resumes_or_forks() -> TestResult {
        let tmp = tempfile::TempDir::new()?;
        let ws = tmp.path().canonicalize()?;
        let (a, b) = (ws.join("a"), ws.join("b"));
        std::fs::create_dir_all(&a)?;
        std::fs::create_dir_all(&b)?;
        let mut inv = preview_invocation(None, None, String::new(), "work".to_owned());
        inv.workspace_root = Some(ws.clone());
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
        assert_eq!(summary.result_json, None, "agent_settled carries no JSON");
        let finals: Vec<usize> = events
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, HarnessStreamEvent::Final { .. }))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(
            finals,
            vec![events.len() - 1],
            "Final only at agent_settled"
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
        assert_ne!(conversation_of(&moved), Some(conversation.clone()));

        // Without a workspace (the flow builder's temporary folders) every turn starts fresh.
        inv.workspace_root = None;
        let (code, fresh) = run_fake(&inv).await?;
        assert_eq!(code, Some(0), "no session folder: no resume, no failure");
        assert_ne!(conversation_of(&fresh), Some(conversation));
        Ok(())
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
}

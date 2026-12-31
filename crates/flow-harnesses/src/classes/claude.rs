use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path},
};

use flow_contracts::{
    AgentInvocation, BillingClass, CliHarnessBackend, ContractError, DiscoveredModels, EffortId,
    EnvChanges, HarnessCapabilities, HarnessCommandLine, HarnessCommandOutput, HarnessCommandSpec,
    HarnessId, HarnessModelDef, HarnessReportSection, HarnessStreamEvent, LoginState,
    PlanWindowSample, QuotaStatus, StreamSource, SubAgentEnd, SubAgentStart, SubAgentStreamEvent,
    SubRunMode, TelemetryReportingState, UsageScope, live_line,
};

use serde_json::{Map, Value};

use super::{
    UsageFields, build_mcp_json_scratch_file, build_usage_event, effective_stdin_prompt,
    ev_reasoning_delta, ev_session_started, ev_text_delta, ev_unknown_event,
    finalize_result_events, first_u64, impl_cli_harness_backend, is_fork_requested,
    is_safe_model_id, models_table_section, parse_structured_or_text_line, parse_sub_agent_object,
    push_optional_flags, read_only_paths, resolve_resume_id,
};
use crate::parser::{first_non_empty_str, parse_generic_json_events, value_summary};

const CLAUDE_MCP_TOOL_TIMEOUT_MS: &str = "300000";

/// The sub-agent tool as the CLI's `system` `init` line lists it under `--tools default`
/// (2.1.352). Its calls are named `Agent` on the stream.
const CLAUDE_SUB_AGENT_TOOL: &str = "Task";

/// Concrete `CliHarnessBackend` implementation for Claude Code (`claude`).
///
/// Read-only folders (`read_only_dirs`) are passed as `--add-dir=<dir>` plus one
/// `--disallowedTools=Edit(<dir>/**)` and `--disallowedTools=Write(<dir>/**)` deny rule each, the
/// forms `claude --help` documents at the checked version. They bind Claude's file tools only: a
/// shell tool (`Bash`) can still write there. A folder the rule syntax cannot hold exactly fails
/// closed: `validate_invocation` refuses it by name, and `build_invocation` drops `Edit` and
/// `Write` rather than run without its deny rule. `claude --help` at the checked version
/// (2.1.352) lists every flag this class passes (`tests/fixtures/subagents/README.md`).
///
/// Clean runs: `--setting-sources ""` loads none of the user, project and local settings files,
/// `--strict-mcp-config` keeps every MCP server but the run's own out, `--disable-slash-commands`
/// turns skills and commands off (all three read in `claude --help` 2.1.352), and every run and
/// personalized command gets `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` (`clean_run_env`; a variable,
/// so the help cannot confirm it). What `--setting-sources ""` does not stop: settings the user's
/// organization manages (not one of the three sources), and possibly `CLAUDE.md` files in the
/// working folder and above it, whose discovery the help says only `--bare` and `--safe-mode`
/// switch off. `--bare` is not used: it never reads the plan sign-in. See
/// `docs/cli-isolation-limits.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClaudeCodeHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for ClaudeCodeHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("ClaudeCode")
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
                "read-only-folders".to_owned(),
            ]
        }

        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                structured_stream: true,
                live_tool_events: true,
                system_prompt: true,
                resume: true,
                fork: true,
                mcp: true,
                plan_windows: true,
                list_models: true,
                reasoning: true,
                session_resume: true,
                session_fork: true,
                cost_reporting: true,
                web_tools: true,
                permission_rules: true,
                // `--tools` names every built-in tool the run keeps (confirmed for 2.1.345).
                holds_tool_limits: true,
                sub_agents: true,
                ..HarnessCapabilities::default()
            }
        }

        fn clean_run_env(&self) -> EnvChanges {
            EnvChanges {
                set: BTreeMap::from([(
                    "CLAUDE_CODE_DISABLE_AUTO_MEMORY".to_owned(),
                    "1".to_owned(),
                )]),
                ..EnvChanges::default()
            }
        }

        fn validate_invocation(&self, invocation: &AgentInvocation) -> Result<(), ContractError> {
            self.read_only_args(invocation).map(drop)
        }

        fn read_only_args(&self, invocation: &AgentInvocation) -> Result<Vec<String>, ContractError> {
            let dirs = read_only_paths(invocation)
                .iter()
                .map(|dir| claude_rule_path(dir))
                .collect::<Result<Vec<_>, _>>()
                .map_err(ContractError::InvalidInput)?;
            Ok(read_only_rules(&dirs))
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let read_only = self.read_only_args(invocation);
            let mut args = vec![
                "--print".to_owned(),
                "--output-format".to_owned(),
                "stream-json".to_owned(),
                "--verbose".to_owned(),
                "--setting-sources".to_owned(),
                String::new(),
                "--strict-mcp-config".to_owned(),
                "--disable-slash-commands".to_owned(),
                "--permission-mode".to_owned(),
                "bypassPermissions".to_owned(),
            ];
            push_optional_flags(
                &mut args,
                invocation,
                Some("--effort"),
                Some("--system-prompt"),
            );

            let tools = self.tool_names(invocation);
            args.push("--tools".to_owned());
            args.push(tools.join(","));
            args.extend(read_only.unwrap_or_default());
            args.extend(sub_agent_deny_rules(&tools));

            let is_fork = is_fork_requested(invocation);
            if let Some(session_id) = resolve_resume_id(invocation, true) {
                args.push("--resume".to_owned());
                args.push(session_id.to_owned());
                if is_fork {
                    args.push("--fork-session".to_owned());
                }
            } else if invocation.fork_session == Some(true) {
                args.push("--fork-session".to_owned());
            }

            let mut scratch_files = Vec::new();
            let mut env = EnvChanges::default();
            if !invocation.mcp_servers.is_empty() {
                scratch_files.push(build_mcp_json_scratch_file(&invocation.mcp_servers));
                args.push("--mcp-config".to_owned());
                args.push(
                    invocation
                        .scratch_dir
                        .join("mcp.json")
                        .to_string_lossy()
                        .into_owned(),
                );
                env.set.insert(
                    "MCP_TOOL_TIMEOUT".to_owned(),
                    CLAUDE_MCP_TOOL_TIMEOUT_MS.to_owned(),
                );
            }

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                env,
                scratch_files,
                stdin: Some(effective_stdin_prompt(invocation)),
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_claude_json)
        }

        /// Every `assistant` line carries its message's usage (`Delta`) as the run goes; the
        /// `result` line's total replaces them at the end.
        fn live_usage_reporting(&self) -> TelemetryReportingState {
            TelemetryReportingState::Reported
        }

        fn reports_sub_agents(&self) -> bool {
            true
        }

        /// Asked in words, as Claude Code's sub-agents page asks ("Research the authentication,
        /// database, and API modules in parallel using separate subagents"): its `Task` tool is
        /// listed unless the agent's sub-agents are off. The page warns that "each subagent
        /// spends tokens of its own while it runs".
        fn multi_agent_way(&self) -> Option<flow_contracts::MultiAgentWay> {
            Some(flow_contracts::MultiAgentWay {
                prompt_line: "Split this task into independent parts and work on them in \
                    parallel using separate subagents, then wait for all of them and combine \
                    their results."
                    .to_owned(),
                quota_heavy: true,
            })
        }

        fn parse_sub_agent_line(&self, line: &str, _source: StreamSource) -> Vec<SubAgentStreamEvent> {
            parse_sub_agent_object(line, claude_sub_agent_events)
        }

        fn output_parsers(&self) -> &'static [&'static str] {
            &["models", "usage"]
        }

        fn command_invocation(
            &self,
            spec: &HarnessCommandSpec,
            extra_args: &[String],
        ) -> Option<HarnessCommandLine> {
            match spec.output_parser.as_deref() {
                Some("models") if extra_args.is_empty() => self.models_probe(),
                Some("usage") if extra_args.is_empty() => self.quota_probe(),
                _ => {
                    let args = spec.args.as_ref()?;
                    Some(HarnessCommandLine {
                        program: self.binary_name().to_owned(),
                        args: args.iter().chain(extra_args).cloned().collect(),
                        ..HarnessCommandLine::default()
                    })
                }
            }
        }

        fn parse_command_output(
            &self,
            spec: &HarnessCommandSpec,
            output: &HarnessCommandOutput,
        ) -> Vec<HarnessReportSection> {
            if output.timed_out || output.exit_code.is_some_and(|code| code != 0) {
                return Vec::new();
            }
            match spec.output_parser.as_deref() {
                Some("models") => models_table_section(&self.parse_models_probe(output).models),
                Some("usage") => super::plan_windows::report_meters_from_windows(
                    "Claude Plan",
                    &self.parse_quota_probe(output),
                ),
                Some(_) | None => Vec::new(),
            }
        }

        fn models_probe(&self) -> Option<HarnessCommandLine> {
            Some(claude_control_probe(
                self.binary_name(),
                self.clean_run_env(),
                "{\"type\":\"control_request\",\"request_id\":\"prometheon-models\",\"request\":{\"subtype\":\"initialize\"}}\n",
            ))
        }

        fn parse_models_probe(&self, output: &HarnessCommandOutput) -> DiscoveredModels {
            if output.timed_out || output.exit_code.is_some_and(|code| code != 0) {
                return DiscoveredModels::default();
            }
            parse_claude_models_stdout(&output.stdout)
        }

        fn quota_probe(&self) -> Option<HarnessCommandLine> {
            Some(claude_control_probe(
                self.binary_name(),
                self.clean_run_env(),
                "{\"type\":\"control_request\",\"request_id\":\"prometheon-init\",\"request\":{\"subtype\":\"initialize\"}}\n\
                 {\"type\":\"control_request\",\"request_id\":\"prometheon-usage\",\"request\":{\"subtype\":\"get_usage\"}}\n",
            ))
        }

        fn parse_quota_probe(&self, output: &HarnessCommandOutput) -> Vec<PlanWindowSample> {
            if output.timed_out || output.exit_code.is_some_and(|code| code != 0) {
                return Vec::new();
            }
            parse_claude_usage_stdout(&output.stdout)
        }

        fn login_probe(&self) -> Option<HarnessCommandLine> {
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: vec!["auth".to_owned(), "status".to_owned()],
                ..HarnessCommandLine::default()
            })
        }

        /// Reads `loggedIn` only: the account details next to it are never kept.
        fn parse_login_probe(&self, output: &HarnessCommandOutput) -> LoginState {
            let logged_in = serde_json::from_str::<Value>(&output.stdout)
                .ok()
                .and_then(|value| value.get("loggedIn").and_then(Value::as_bool));
            match logged_in {
                Some(true) => LoginState::SignedIn,
                Some(false) => LoginState::SignedOut,
                None => LoginState::Unknown,
            }
        }
    }
}

fn claude_control_probe(binary: &str, env: EnvChanges, stdin: &str) -> HarnessCommandLine {
    HarnessCommandLine {
        program: binary.to_owned(),
        args: vec![
            "--print".to_owned(),
            "--input-format".to_owned(),
            "stream-json".to_owned(),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
            "--verbose".to_owned(),
            "--no-session-persistence".to_owned(),
            "--setting-sources".to_owned(),
            String::new(),
            "--strict-mcp-config".to_owned(),
            "--disable-slash-commands".to_owned(),
        ],
        env,
        scratch_files: Vec::new(),
        stdin: Some(stdin.to_owned()),
    }
}

fn claude_control_success_payload(line: &str) -> Option<Map<String, Value>> {
    let Value::Object(msg) = serde_json::from_str::<Value>(line.trim()).ok()? else {
        return None;
    };
    if msg.get("type").and_then(Value::as_str) != Some("control_response") {
        return None;
    }
    let resp = msg.get("response").and_then(Value::as_object)?;
    if resp.get("subtype").and_then(Value::as_str) != Some("success") {
        return None;
    }
    resp.get("response").and_then(Value::as_object).cloned()
}

fn parse_claude_models_stdout(stdout: &str) -> DiscoveredModels {
    for line in stdout.lines() {
        let Some(payload) = claude_control_success_payload(line) else {
            continue;
        };
        let Some(raw_models) = payload.get("models").and_then(Value::as_array) else {
            continue;
        };
        let mut default_model: Option<String> = None;
        let mut non_default_entries = Vec::new();
        let mut default_fallback: Option<HarnessModelDef> = None;
        let mut seen = BTreeSet::new();

        for item in raw_models.iter().filter_map(Value::as_object) {
            let value_key = item.get("value").and_then(Value::as_str).map(str::trim);
            let resolved = item
                .get("resolvedModel")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| is_safe_model_id(s));
            let Some(id) = resolved.or_else(|| value_key.filter(|s| is_safe_model_id(s))) else {
                continue;
            };
            let label = item
                .get("displayName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_owned();
            let efforts: Vec<EffortId> = item
                .get("supportedEffortLevels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|e| is_safe_model_id(e))
                .map(EffortId::new)
                .collect();
            let model_def = HarnessModelDef {
                id: id.to_owned(),
                label,
                efforts,
                default_effort: None,
                price_per_mtok: None,
                supports_vision: None,
                local: None,
                tokenizer: None,
            };
            if value_key == Some("default") {
                default_model = Some(id.to_owned());
                default_fallback = Some(model_def);
                continue;
            }
            if seen.insert(id.to_owned()) {
                non_default_entries.push(model_def);
            }
        }

        if let Some(fallback) = default_fallback
            && seen.insert(fallback.id.clone())
        {
            non_default_entries.insert(0, fallback);
        }
        return DiscoveredModels {
            models: non_default_entries,
            default_model,
        };
    }
    DiscoveredModels::default()
}

fn parse_claude_usage_stdout(stdout: &str) -> Vec<PlanWindowSample> {
    for line in stdout.lines() {
        let Some(payload) = claude_control_success_payload(line) else {
            continue;
        };
        if payload
            .get("rate_limits_available")
            .and_then(Value::as_bool)
            == Some(false)
        {
            continue;
        }
        let Some(rate_limits) = payload.get("rate_limits").and_then(Value::as_object) else {
            continue;
        };
        let windows = super::plan_windows::claude_usage_windows(rate_limits);
        if !windows.is_empty() {
            return windows;
        }
    }
    Vec::new()
}

impl ClaudeCodeHarness {
    /// The `--tools` list of a run: the tools its permissions allow, and the sub-agent tool as
    /// [`lists_sub_agent_tool`] decides from the agent's switch (`AgentInvocation::sub_agents`).
    #[must_use]
    pub fn tool_names(&self, invocation: &AgentInvocation) -> Vec<&'static str> {
        let p = &invocation.permissions;
        let mut tools = Vec::new();
        if p.read {
            tools.extend(["Read", "Glob", "Grep"]);
        }
        if p.edit && self.read_only_args(invocation).is_ok() {
            tools.extend(["Edit", "Write"]);
        }
        if p.shell {
            tools.push("Bash");
        }
        if p.web {
            tools.extend(["WebFetch", "WebSearch"]);
        }
        if lists_sub_agent_tool(invocation.sub_agents, tools.len()) {
            tools.push(CLAUDE_SUB_AGENT_TOOL);
        }
        tools
    }
}

/// Whether a run lists the sub-agent tool beside its `other_tools`. A sub-agent keeps its run's
/// `--tools` list and deny rules, as recorded at the checked version only
/// (`tests/fixtures/subagents/claude-limits.stdout.jsonl`; record it again before a version is
/// added to `checked_versions`), so it can do nothing its run may not, and in a run without tools
/// it could do nothing at all. Only the switch turned off removes it: nothing set allows it (the
/// user's ruling, 2026-12-21).
const fn lists_sub_agent_tool(setting: Option<bool>, other_tools: usize) -> bool {
    !matches!(setting, Some(false)) && other_tools > 0
}

/// The tool families a run may not hold: the name [`ClaudeCodeHarness::tool_names`] lists each
/// under, and every tool of it as the init line of 2.1.352 names them (`Monitor` runs a command).
const TOOL_FAMILIES: [(&str, &[&str]); 3] = [
    ("Bash", &["Bash", "Monitor"]),
    ("Edit", &["Edit", "Write", "NotebookEdit"]),
    ("WebFetch", &["WebFetch", "WebSearch"]),
];

/// For a run that lists the sub-agent tool, one deny rule per tool of each family it does not
/// list. A sub-agent type declares its own tools and no recording shows a typed one cut down to
/// its run's `--tools`; a deny rule binds every sub-agent (`claude-limits.stdout.jsonl`, lines 7
/// and 8). A run that cannot start a sub-agent needs none.
fn sub_agent_deny_rules(tools: &[&str]) -> Vec<String> {
    if !tools.contains(&CLAUDE_SUB_AGENT_TOOL) {
        return Vec::new();
    }
    TOOL_FAMILIES
        .iter()
        .filter(|(listed, _)| !tools.contains(listed))
        .flat_map(|(_, family)| family.iter().map(|t| format!("--disallowedTools={t}")))
        .collect()
}

/// Every path is user data, so it only ever travels inside `--flag=value`. `--add-dir` and the
/// deny rules use the same normalised absolute path, so they always name the same folder.
fn read_only_rules(dirs: &[String]) -> Vec<String> {
    let mut args: Vec<String> = dirs.iter().map(|dir| format!("--add-dir={dir}")).collect();
    for dir in dirs {
        for tool in ["Edit", "Write"] {
            // `//path` is absolute in Claude's permission rules (a single `/` is project-relative).
            args.push(format!("--disallowedTools={tool}(/{dir}/**)"));
        }
    }
    args
}

/// The folder as one normalised absolute path (`/a/b`, no `.`, `..`, doubled or trailing
/// slashes), or why Claude's permission rules cannot hold it exactly. A rule that does not match
/// the path Claude resolves an edit to would leave the folder writable, so anything ambiguous is
/// refused: relative paths (they resolve against the agent's folder, and `~`, `!` and `#` change
/// meaning in rules), `.` and `..` segments, Windows drive and UNC paths (no confirmed rule form),
/// rule syntax characters, quotes, control characters and whitespace other than a plain space.
fn claude_rule_path(dir: &Path) -> Result<String, String> {
    let refuse = |why: &str| {
        Err(format!(
            "Claude Code cannot keep the read-only folder '{}' read-only: {why}",
            dir.to_string_lossy()
        ))
    };
    let Some(raw) = dir.to_str() else {
        return refuse("its path is not valid UTF-8");
    };
    let mut chars = raw.chars();
    if chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.next() == Some(':') {
        return refuse("a Windows drive path has no confirmed rule form");
    }
    if let Some(c) = raw.chars().find(|c| {
        c.is_control() || (c.is_whitespace() && *c != ' ') || "(),*?[]{}\\\"'".contains(*c)
    }) {
        return refuse(&format!("its path contains {c:?}"));
    }
    if !raw.starts_with('/') {
        return refuse("it is not an absolute path");
    }
    let mut parts = Vec::new();
    for component in dir.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(part) => match part.to_str() {
                Some(part) => parts.push(part),
                None => return refuse("its path is not valid UTF-8"),
            },
            Component::CurDir | Component::ParentDir => {
                return refuse("its path has a '.' or '..' segment");
            }
            Component::Prefix(_) => return refuse("a Windows path has no confirmed rule form"),
        }
    }
    // `Path::components` drops a `.` in the middle (`/a/./b`); refuse it like `..`.
    if raw.split('/').any(|seg| seg == "." || seg == "..") {
        return refuse("its path has a '.' or '..' segment");
    }
    if parts.is_empty() {
        return refuse("the root folder cannot be a read-only folder");
    }
    Ok(format!("/{}", parts.join("/")))
}

fn claude_usage_from_obj(
    u: &Map<String, Value>,
    scope: UsageScope,
    model: Option<String>,
    cost_usd: Option<f64>,
) -> Option<HarnessStreamEvent> {
    build_usage_event(
        UsageFields {
            fresh_input: first_u64(u, &["input_tokens"]),
            output_tokens: first_u64(u, &["output_tokens"]),
            cache_write_tokens: first_u64(u, &["cache_creation_input_tokens"]),
            cached_input_tokens: first_u64(u, &["cache_read_input_tokens"]),
            cost_usd,
            model,
            ..UsageFields::default()
        },
        scope,
    )
}

/// The `apiKeySource` words that name a key billed per use (FTR-PRICING). Not confirmed against
/// the CLI (`billing_signal` in its harness file has no checked version).
const CLAUDE_BILLED_KEY_SOURCES: [&str; 2] = ["ANTHROPIC_API_KEY", "apiKeyHelper"];

/// How the init line says the run is paid: `none` is the user's plan, a known key source is
/// billed, anything else (missing or a word not known) is `Unknown`, never a guess. Only this
/// class is kept, never the word.
fn claude_billing(map: &Map<String, Value>) -> BillingClass {
    match map.get("apiKeySource").and_then(Value::as_str) {
        Some("none") => BillingClass::Plan,
        Some(word) if CLAUDE_BILLED_KEY_SOURCES.contains(&word) => BillingClass::Billed,
        Some(_) | None => BillingClass::Unknown,
    }
}

fn parse_claude_assistant(map: &Map<String, Value>) -> Vec<HarnessStreamEvent> {
    let Some(msg) = map.get("message").and_then(Value::as_object) else {
        return Vec::new();
    };
    let model = first_non_empty_str(msg, &["model"]).map(str::to_owned);
    let mut events = Vec::new();
    if let Some(items) = msg.get("content").and_then(Value::as_array) {
        for item in items.iter().filter_map(Value::as_object) {
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = first_non_empty_str(item, &["text"]) {
                        events.push(HarnessStreamEvent::Text {
                            text: text.to_owned(),
                        });
                    }
                }
                Some("thinking") => {
                    if let Some(text) = first_non_empty_str(item, &["thinking", "text"]) {
                        events.push(HarnessStreamEvent::Reasoning {
                            text: text.to_owned(),
                        });
                    }
                }
                Some("tool_use") => {
                    let name = first_non_empty_str(item, &["name"])
                        .unwrap_or("tool")
                        .to_owned();
                    let call_id = first_non_empty_str(item, &["id"]).map(str::to_owned);
                    let summary = value_summary(item.get("input"));
                    events.push(HarnessStreamEvent::ToolCall {
                        name,
                        summary,
                        call_id,
                    });
                }
                Some(_) | None => {}
            }
        }
    }
    if let Some(usage) = msg
        .get("usage")
        .and_then(Value::as_object)
        .and_then(|u| claude_usage_from_obj(u, UsageScope::Delta, model, None))
    {
        events.push(usage);
    }
    events
}

fn parse_claude_user(map: &Map<String, Value>) -> Vec<HarnessStreamEvent> {
    let Some(items) = map
        .get("message")
        .and_then(Value::as_object)
        .and_then(|msg| msg.get("content"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(Value::as_object)
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("tool_result"))
        .map(|item| {
            let ok = item.get("is_error").and_then(Value::as_bool) != Some(true);
            let name = first_non_empty_str(item, &["tool_name", "name"])
                .unwrap_or("tool")
                .to_owned();
            let call_id = first_non_empty_str(item, &["tool_use_id", "id"]).map(str::to_owned);
            let summary = value_summary(item.get("content"));
            HarnessStreamEvent::ToolResult {
                name,
                ok,
                summary,
                call_id,
            }
        })
        .collect()
}

fn parse_claude_stream_event(map: &Map<String, Value>) -> Vec<HarnessStreamEvent> {
    let Some(ev) = map.get("event").and_then(Value::as_object) else {
        return Vec::new();
    };
    match ev.get("type").and_then(Value::as_str) {
        Some("content_block_delta") => {
            let Some(delta) = ev.get("delta").and_then(Value::as_object) else {
                return Vec::new();
            };
            match delta.get("type").and_then(Value::as_str) {
                Some("text_delta") => ev_text_delta(delta.get("text").and_then(Value::as_str)),
                Some("thinking_delta") => {
                    ev_reasoning_delta(delta.get("thinking").and_then(Value::as_str))
                }
                Some(_) | None => Vec::new(),
            }
        }
        Some("message_start") => ev
            .get("message")
            .and_then(Value::as_object)
            .and_then(|msg| {
                let model = first_non_empty_str(msg, &["model"]).map(str::to_owned);
                msg.get("usage")
                    .and_then(Value::as_object)
                    .and_then(|u| claude_usage_from_obj(u, UsageScope::Delta, model, None))
            })
            .into_iter()
            .collect(),
        Some("message_delta") => ev
            .get("usage")
            .and_then(Value::as_object)
            .and_then(|u| claude_usage_from_obj(u, UsageScope::Delta, None, None))
            .into_iter()
            .collect(),
        Some(_) | None => Vec::new(),
    }
}

fn parse_claude_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    // A line with a parent id is a sub-agent's work (`claude_sub_agent_events`): none of its
    // tool calls, text or tokens is the run's own, and the `result` line's total holds its tokens.
    // It gives the run nothing: the stall guard sees every raw chunk before it is parsed, and its
    // session id must never become the run's.
    if first_non_empty_str(map, &["parent_tool_use_id"]).is_some() {
        return Vec::new();
    }
    match map.get("type").and_then(Value::as_str) {
        Some("system") => {
            let session_id = first_non_empty_str(map, &["session_id"]);
            let init = map.get("subtype").and_then(Value::as_str) == Some("init");
            if init || session_id.is_some() {
                let mut events =
                    ev_session_started(session_id, first_non_empty_str(map, &["model"]));
                if init {
                    for event in &mut events {
                        if let HarnessStreamEvent::SessionStarted { billing, .. } = event {
                            *billing = Some(claude_billing(map));
                        }
                    }
                }
                events
            } else {
                vec![HarnessStreamEvent::LogLine {
                    line: trimmed.to_owned(),
                    source: Some(source),
                }]
            }
        }
        Some("assistant") => parse_claude_assistant(map),
        Some("user") => parse_claude_user(map),
        Some("stream_event") => parse_claude_stream_event(map),
        Some("rate_limit_event") => {
            let info = map
                .get("rate_limit_info")
                .and_then(Value::as_object)
                .unwrap_or(map);
            // The window refused; a refusal that names none holds the CLI ("rate_limit").
            let kind = first_non_empty_str(info, &["rateLimitType", "kind"])
                .unwrap_or(flow_contracts::plans::UNNAMED_LIMIT_KIND)
                .to_owned();
            let message = first_non_empty_str(info, &["message", "status"]).map(str::to_owned);
            // Seconds or milliseconds, as the plan windows read them; 0 is no time.
            let reset_unix_ms = super::plan_windows::reset_ms(info.get("resetsAt"))
                .or_else(|| super::plan_windows::reset_ms(info.get("reset_unix_ms")))
                .and_then(|ms| u64::try_from(ms).ok());
            // Sent whenever the plan's limit information changes: only a refusal is a hit, and a
            // status word this class does not know is none. A refusal while the run goes on with
            // extra usage is a warning.
            let overage = info.get("isUsingOverage").and_then(Value::as_bool) == Some(true);
            let mut events = match info.get("status").and_then(Value::as_str) {
                Some("rejected") if !overage => vec![
                    HarnessStreamEvent::LimitHit {
                        kind,
                        message,
                        reset_unix_ms,
                    },
                    HarnessStreamEvent::Quota {
                        status: QuotaStatus::Exhausted {
                            provider: "cli".to_owned(),
                            reset_unix_ms,
                        },
                    },
                ],
                Some("rejected" | "allowed_warning") => vec![HarnessStreamEvent::Quota {
                    status: QuotaStatus::Warning {
                        message: message.unwrap_or(kind),
                    },
                }],
                Some(_) | None => Vec::new(),
            };
            // The plan windows it states, apart from any hit (FTR-METER).
            events.extend(super::plan_windows::claude_windows(info));
            events
        }
        Some("result") => {
            let usage_event = claude_result_usage(map);
            let is_error = map.get("is_error").and_then(Value::as_bool) == Some(true)
                || map
                    .get("subtype")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.starts_with("error"));
            finalize_result_events(map, trimmed, source, usage_event, is_error)
        }
        Some("usage" | "quota" | "error") | None => parse_generic_json_events(map, trimmed, source),
        Some(other) => ev_unknown_event(other, trimmed),
    }
}

/// The run's own usage, its sub-agents' included, from `model_usage_since_last_result` (one
/// total over its models). Only when that key is missing are `usage` (the run's own messages,
/// its sub-agents left out) and `total_cost_usd` (the whole session's on a resumed run, 2.1.352)
/// read; `modelUsage` (the whole session's too) never is. One model names the total, so it
/// replaces that model's reports. `thinkingTokens` are inside `outputTokens` (the recorded cost
/// proves it), so as reasoning tokens they add nothing.
fn claude_result_usage(map: &Map<String, Value>) -> Option<HarnessStreamEvent> {
    let Some(models) = map
        .get("model_usage_since_last_result")
        .and_then(Value::as_object)
        .filter(|models| !models.is_empty())
    else {
        let cost_usd = map.get("total_cost_usd").and_then(Value::as_f64);
        let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
        return map
            .get("usage")
            .and_then(Value::as_object)
            .and_then(|u| claude_usage_from_obj(u, UsageScope::Total, model, cost_usd));
    };
    let sum = |key: &str| {
        models
            .values()
            .filter_map(|m| m.get(key)?.as_u64())
            .reduce(u64::saturating_add)
    };
    let cost_usd = models
        .values()
        .filter_map(|m| m.get("costUSD")?.as_f64())
        .reduce(|a, b| a + b);
    let model = (models.len() == 1)
        .then(|| models.keys().next().cloned())
        .flatten();
    build_usage_event(
        UsageFields {
            fresh_input: sum("inputTokens"),
            output_tokens: sum("outputTokens"),
            cache_write_tokens: sum("cacheCreationInputTokens"),
            cached_input_tokens: sum("cacheReadInputTokens"),
            reasoning_tokens: sum("thinkingTokens"),
            cost_usd,
            model,
        },
        UsageScope::Total,
    )
}

/// What one line says about a sub-agent, as 2.1.352 prints it (`tests/fixtures/subagents/`):
/// `task_started` starts one under its `tool_use_id`, the reference of every later line; a line
/// with that id as `parent_tool_use_id` is its own work; `task_notification` ends it. A
/// background command prints `task_*` lines too (`task_type` `local_bash`, no `usage`) and is
/// not a sub-agent. `task_progress`, `task_updated` and `background_tasks_changed` repeat those
/// lines (the last two by task id only) and are not read. Its activity carries no tokens: a
/// message's `usage` is repeated on each of its content-block lines, the output count there is
/// partial and the last message of a foreground sub-agent is never printed, so its true figure
/// stands only inside the run's `result` total. The end's `total_tokens` is the size of its last
/// call, not what it spent, and is not read. No recording holds a nested sub-agent
/// (`max_depth: 1`), so `parent_cli_ref` is never set from them.
///
/// The `task_*` lines are not the only witness: the call itself (an `assistant` `tool_use` named
/// `Agent`, or `Task` as older builds name it, with `description`, `prompt`, `subagent_type` and
/// `run_in_background` in its input) starts the sub-agent at once, and the `tool_use_result` of a
/// call that waited for it (`status` `completed`, with `agentId`) ends it. So a build that prints
/// no `task_*` line still shows its sub-agents, and a recorded run reads the same: a second start
/// only fills in what the first left out, a second end changes no state. A background call's
/// result (`async_launched`) ends nothing. A call made by a sub-agent starts one below it.
fn claude_sub_agent_events(map: &Map<String, Value>) -> Vec<SubAgentStreamEvent> {
    if let Some(parent) = first_non_empty_str(map, &["parent_tool_use_id"]) {
        let cli_ref = live_line(parent);
        let events = match map.get("type").and_then(Value::as_str) {
            Some("assistant") => parse_claude_assistant(map),
            Some("user") => parse_claude_user(map),
            Some(_) | None => Vec::new(),
        };
        let nested = claude_sub_agent_calls(map, Some(&cli_ref));
        return events
            .into_iter()
            .filter(|event| !matches!(event, HarnessStreamEvent::Usage { .. }))
            .map(|event| SubAgentStreamEvent::Activity {
                cli_ref: cli_ref.clone(),
                event,
            })
            .chain(nested)
            .collect();
    }
    match map.get("type").and_then(Value::as_str) {
        Some("assistant") => return claude_sub_agent_calls(map, None),
        Some("user") => return claude_sub_agent_result(map).into_iter().collect(),
        Some(_) | None => {}
    }
    let agent_task = map.get("task_type").and_then(Value::as_str) == Some("local_agent")
        || map.get("usage").is_some_and(Value::is_object);
    let is_system = map.get("type").and_then(Value::as_str) == Some("system");
    let Some(cli_ref) = first_non_empty_str(map, &["tool_use_id"])
        .filter(|_| is_system && agent_task)
        .map(live_line)
    else {
        return Vec::new();
    };
    let text = |key: &str| first_non_empty_str(map, &[key]).map(str::to_owned);
    match map.get("subtype").and_then(Value::as_str) {
        Some("task_started") => vec![SubAgentStreamEvent::Started(SubAgentStart {
            cli_ref,
            kind: text("subagent_type").map(|kind| live_line(&kind)),
            task: text("description").map(|task| live_line(&task)),
            prompt: text("prompt"),
            mode: map
                .get("is_backgrounded")
                .and_then(Value::as_bool)
                .map(|bg| {
                    if bg {
                        SubRunMode::Background
                    } else {
                        SubRunMode::Sync
                    }
                }),
            ..SubAgentStart::default()
        })],
        Some("task_notification") => vec![SubAgentStreamEvent::Ended(SubAgentEnd {
            cli_ref,
            ok: map
                .get("status")
                .and_then(Value::as_str)
                .map(|status| status == "completed"),
            result: text("summary")
                .filter(|_| map.get("summary_is_report").and_then(Value::as_bool) != Some(false)),
            ..SubAgentEnd::default()
        })],
        Some(_) | None => Vec::new(),
    }
}

/// The content blocks of an `assistant` or `user` line's message.
fn claude_content_blocks(map: &Map<String, Value>) -> impl Iterator<Item = &Map<String, Value>> {
    map.get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

/// The sub-agents an `assistant` line starts: each `tool_use` block of the sub-agent tool, under
/// `parent` when a sub-agent made the call.
fn claude_sub_agent_calls(
    map: &Map<String, Value>,
    parent: Option<&str>,
) -> Vec<SubAgentStreamEvent> {
    if map.get("type").and_then(Value::as_str) != Some("assistant") {
        return Vec::new();
    }
    claude_content_blocks(map)
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"))
        .filter(|block| {
            matches!(
                block.get("name").and_then(Value::as_str),
                Some("Agent" | CLAUDE_SUB_AGENT_TOOL)
            )
        })
        .filter_map(|block| {
            let cli_ref = live_line(first_non_empty_str(block, &["id"])?);
            let input = block.get("input").and_then(Value::as_object);
            let text = |key: &str| input.and_then(|i| first_non_empty_str(i, &[key]));
            Some(SubAgentStreamEvent::Started(SubAgentStart {
                parent_cli_ref: parent.filter(|p| *p != cli_ref).map(str::to_owned),
                kind: text("subagent_type").map(live_line),
                task: text("description").map(live_line),
                prompt: text("prompt").map(str::to_owned),
                mode: input
                    .and_then(|i| i.get("run_in_background"))
                    .and_then(Value::as_bool)
                    .map(|bg| {
                        if bg {
                            SubRunMode::Background
                        } else {
                            SubRunMode::Sync
                        }
                    }),
                cli_ref,
                ..SubAgentStart::default()
            }))
        })
        .collect()
}

/// The end a `user` line of the run's own gives a sub-agent its starter waited for: the result
/// of the call, told from any other tool's by its `tool_use_result` (`agentId`, or the totals an
/// agent result carries). `None`: no such result, or the sub-agent runs on in the background.
fn claude_sub_agent_result(map: &Map<String, Value>) -> Option<SubAgentStreamEvent> {
    let meta = map.get("tool_use_result").and_then(Value::as_object)?;
    let is_agent = ["agentId", "totalToolUseCount"]
        .iter()
        .any(|key| meta.contains_key(*key));
    let status = meta.get("status").and_then(Value::as_str);
    let launched = status == Some("async_launched")
        || meta.get("isAsync").and_then(Value::as_bool) == Some(true);
    if !is_agent || launched {
        return None;
    }
    let block = claude_content_blocks(map)
        .find(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))?;
    let cli_ref = live_line(first_non_empty_str(block, &["tool_use_id"])?);
    let is_error = block.get("is_error").and_then(Value::as_bool) == Some(true);
    let ok = !is_error && status.is_none_or(|s| s == "completed");
    // The answer is the last text block of the result's own content, where a harness note
    // stands apart before it; else of the message the run was given back.
    let last_text = |content: Option<&Value>| match content {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .rfind(|text| !text.trim().is_empty())
            .map(str::to_owned),
        Some(_) | None => None,
    };
    let answer = last_text(meta.get("content")).or_else(|| last_text(block.get("content")));
    Some(SubAgentStreamEvent::Ended(SubAgentEnd {
        cli_ref,
        ok: Some(ok),
        result: answer.filter(|text| !text.trim().is_empty()),
        model: first_non_empty_str(meta, &["resolvedModel"]).map(live_line),
        ..SubAgentEnd::default()
    }))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use flow_contracts::BillingClass;

    use flow_contracts::{
        AgentInvocation, CliHarnessBackend, ContractError, ConversationMode, HarnessStreamEvent,
        McpServerSpec, QuotaStatus, StreamSource, TokenUsage, ToolPermissions, UsageScope,
    };

    use super::ClaudeCodeHarness;
    use crate::classes::{preview_invocation, tests::assert_caps_match};

    #[test]
    fn claude_capabilities_match_behavior() {
        let models_resp = r#"{"type":"control_response","response":{"subtype":"success","request_id":"prometheon-models","response":{"models":[{"value":"default","resolvedModel":"claude-opus-5-5","displayName":"Default (recommended)","supportedEffortLevels":["low","medium","high","xhigh","max"]},{"value":"opus","resolvedModel":"claude-opus-5-5","displayName":"Opus 5.5","supportedEffortLevels":["low","medium","high","xhigh","max"]}]}}}"#;
        let usage_resp = r#"{"type":"control_response","response":{"subtype":"success","request_id":"prometheon-usage","response":{"rate_limits_available":true,"rate_limits":{"five_hour":{"utilization":22,"resets_at":"2027-01-04T18:00:00+00:00"},"seven_day":{"utilization":15,"resets_at":"2027-01-10T18:00:00+00:00"}}}}}"#;
        assert_caps_match(
            &ClaudeCodeHarness,
            include_str!("../../../../tests/fixtures/streams/claude.jsonl"),
            &[("models", models_resp), ("usage", usage_resp)],
        );
    }

    #[test]
    fn claude_models_and_quota_probes_parse_control_responses() {
        let models_out = flow_contracts::HarnessCommandOutput {
            exit_code: Some(0),
            stdout: concat!(
                "{\"type\":\"system\",\"subtype\":\"hook_started\"}\n",
                "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"prometheon-models\",\"response\":{\"models\":[",
                "{\"value\":\"default\",\"resolvedModel\":\"claude-opus-5-5\",\"displayName\":\"Default (recommended)\",\"supportedEffortLevels\":[\"low\",\"medium\",\"high\",\"xhigh\",\"max\"]},",
                "{\"value\":\"opus\",\"resolvedModel\":\"claude-opus-5-5\",\"displayName\":\"Opus 5.5\",\"supportedEffortLevels\":[\"low\",\"medium\",\"high\",\"xhigh\",\"max\"]},",
                "{\"value\":\"claude-haiku-4-5-20251001\",\"resolvedModel\":\"claude-haiku-4-5-20251001\",\"displayName\":\"Haiku 4.5\",\"supportedEffortLevels\":null}",
                "]}}}\n"
            )
            .to_owned(),
            ..flow_contracts::HarnessCommandOutput::default()
        };
        let discovered = ClaudeCodeHarness.parse_models_probe(&models_out);
        assert_eq!(discovered.default_model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(discovered.models.len(), 2);
        assert_eq!(discovered.models[0].id, "claude-opus-5-5");
        assert_eq!(discovered.models[0].label, "Opus 5.5");
        assert_eq!(discovered.models[0].efforts.len(), 5);
        assert_eq!(discovered.models[1].id, "claude-haiku-4-5-20251001");
        assert!(discovered.models[1].efforts.is_empty());

        let quota_out = flow_contracts::HarnessCommandOutput {
            exit_code: Some(0),
            stdout: r#"{"type":"control_response","response":{"subtype":"success","request_id":"prometheon-usage","response":{"rate_limits_available":true,"rate_limits":{"five_hour":null,"seven_day":{"utilization":12,"utilization_precise":12.5,"resets_at":"2027-01-04T18:00:00+00:00"},"limits":[{"kind":"weekly_all","percent":12,"resets_at":"2027-01-04T18:00:00+00:00"}]}}}}"#.to_owned(),
            ..flow_contracts::HarnessCommandOutput::default()
        };
        let windows = ClaudeCodeHarness.parse_quota_probe(&quota_out);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].window_key, "seven_day");
        assert_eq!(windows[0].label, "7 days");
        assert_eq!(windows[0].used_percent, Some(12.5));
        assert!(windows[0].resets_at_utc_ms.is_some());
    }

    #[test]
    fn claude_invocation_emits_isolation_tools_resume_fork_mcp_timeout_and_stdin() {
        let mut inv = preview_invocation(
            Some("claude-sonnet-4-6".to_owned()),
            None,
            "Be strict.".to_owned(),
            "Run task".to_owned(),
        );
        inv.permissions = ToolPermissions {
            read: true,
            edit: false,
            shell: true,
            web: false,
            library_item_ids: Vec::new(),
        };
        inv.scratch_dir = PathBuf::from("/tmp/scratch");
        inv.mcp_servers = vec![McpServerSpec {
            name: "rag".to_owned(),
            command: "node".to_owned(),
            args: vec!["srv.mjs".to_owned()],
            env_names: Vec::new(),
        }];
        inv.resume_session_id = Some("ses_abc".to_owned());
        inv.fork_session = Some(true);
        inv.stdin_prompt = Some("Piped override".to_owned());

        let cmd = ClaudeCodeHarness.build_invocation(&inv);
        assert!(cmd.args.windows(2).any(|w| w == ["--setting-sources", ""]));
        assert!(cmd.args.iter().any(|a| a == "--strict-mcp-config"));
        assert!(cmd.args.iter().any(|a| a == "--disable-slash-commands"));
        assert!(
            cmd.args
                .windows(2)
                .any(|w| w == ["--permission-mode", "bypassPermissions"])
        );
        assert!(
            cmd.args
                .windows(2)
                .any(|w| w == ["--output-format", "stream-json"])
        );
        assert!(cmd.args.iter().any(|a| a == "--verbose"));
        assert!(cmd.args.iter().any(|a| a == "--print"));
        assert!(
            cmd.args
                .windows(2)
                .any(|w| w == ["--system-prompt", "Be strict."])
        );
        assert!(
            cmd.args
                .windows(2)
                .any(|w| w == ["--tools", "Read,Glob,Grep,Bash,Task"])
        );
        assert!(cmd.args.windows(2).any(|w| w == ["--resume", "ses_abc"]));
        assert!(cmd.args.iter().any(|a| a == "--fork-session"));
        assert!(
            cmd.args
                .windows(2)
                .any(|w| w == ["--mcp-config", "/tmp/scratch/mcp.json"])
        );
        assert!(cmd.env.set.contains_key("MCP_TOOL_TIMEOUT"));
        assert_eq!(cmd.stdin.as_deref(), Some("Piped override"));

        let no_tools = ClaudeCodeHarness.build_invocation(&AgentInvocation {
            permissions: ToolPermissions {
                read: false,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            conversation: ConversationMode::Resume {
                conversation_id: "conv_1".to_owned(),
            },
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            mcp_servers: Vec::new(),
            ..inv
        });
        assert!(no_tools.args.windows(2).any(|w| w == ["--tools", ""]));
        assert!(
            no_tools
                .args
                .windows(2)
                .any(|w| w == ["--resume", "conv_1"])
        );
        assert!(!no_tools.args.iter().any(|a| a == "--fork-session"));
        assert!(!no_tools.env.set.contains_key("MCP_TOOL_TIMEOUT"));
        assert_eq!(no_tools.stdin.as_deref(), Some("Run task"));
    }

    #[test]
    fn read_only_folders_the_rule_syntax_cannot_hold_fail_closed() {
        let held = [
            ("/srv/shared docs", "/srv/shared docs"),
            ("/srv/ro/", "/srv/ro"),
            ("/srv//x", "/srv/x"),
            ("/srv/-ro", "/srv/-ro"),
        ];
        for (dir, path) in held {
            assert_eq!(super::claude_rule_path(Path::new(dir)).as_deref(), Ok(path));
        }
        // `read_only_args` is the one source of the rules `build_invocation` passes.
        let mut inv = preview_invocation(None, None, String::new(), "Go".to_owned());
        inv.read_only_dirs = Some(vec![PathBuf::from("/srv/ro/")]);
        let rules = [
            "--add-dir=/srv/ro",
            "--disallowedTools=Edit(//srv/ro/**)",
            "--disallowedTools=Write(//srv/ro/**)",
        ];
        let args = ClaudeCodeHarness.read_only_args(&inv).unwrap_or_default();
        assert_eq!(args, rules);
        let cmd = ClaudeCodeHarness.build_invocation(&inv).args;
        assert!(cmd.windows(rules.len()).any(|w| w == rules), "{cmd:?}");
        let refused = [
            "/a(b",
            "/a)b",
            "/a,b",
            "/a*b",
            "/a?b",
            "/a[b",
            "/a]b",
            "/a{b",
            "/a}b",
            "/a\nb",
            "/a\u{7}b",
            "/a\\b",
            "C:\\x\\y",
            "c:/x/y",
            "/a\tb",
            "/a\u{a0}b",
            "/a\u{2028}b",
            "/a\"b",
            "/a'b",
            "-ro",
            "ro",
            "~/x",
            "!x",
            "#x",
            "/srv/a/../b",
            "/srv/./b",
            "/",
            "//",
        ];
        for dir in refused {
            let mut inv = preview_invocation(None, None, String::new(), "Go".to_owned());
            inv.permissions.edit = true;
            inv.read_only_dirs = Some(vec![PathBuf::from("/ok"), PathBuf::from(dir)]);
            let err = ClaudeCodeHarness.validate_invocation(&inv);
            assert!(
                matches!(&err, Err(ContractError::InvalidInput(m)) if m.contains(dir)),
                "{dir:?} must be refused by name, got {err:?}"
            );
            let cmd = ClaudeCodeHarness.build_invocation(&inv);
            assert!(cmd.args.windows(2).any(|w| w == ["--tools", ""]), "{dir:?}");
            assert!(
                !cmd.args.iter().any(|a| a.starts_with("--add-dir")),
                "{dir:?}"
            );
        }
    }

    /// FTR-PRICING (Line A): the init line's `apiKeySource` gives only a billing class: `none`
    /// is the plan, a known key source is billed, a missing or unexpected word is `Unknown`.
    #[test]
    fn the_init_line_says_how_a_run_is_paid_only_by_words_it_knows() {
        let cases = [
            (r#","apiKeySource":"none""#, BillingClass::Plan),
            (
                r#","apiKeySource":"ANTHROPIC_API_KEY""#,
                BillingClass::Billed,
            ),
            ("", BillingClass::Unknown),
            (r#","apiKeySource":"something new""#, BillingClass::Unknown),
        ];
        for (field, class) in cases {
            let line = format!(r#"{{"type":"system","subtype":"init","session_id":"s"{field}}}"#);
            let events = ClaudeCodeHarness.parse_stream_line(&line, StreamSource::Stdout);
            let billing = events.iter().find_map(|e| {
                let HarnessStreamEvent::SessionStarted { billing, .. } = e else {
                    return None;
                };
                *billing
            });
            assert_eq!(billing, Some(class), "{line}");
            assert!(
                !format!("{events:?}").contains("ANTHROPIC_API_KEY"),
                "the word is not kept"
            );
        }
    }

    #[test]
    fn claude_stream_parser_handles_init_usage_unknown_and_terminal_exclusivity() {
        let init_evs = ClaudeCodeHarness.parse_stream_line(
            r#"{"type":"system","subtype":"init","session_id":"ses_1","model":"claude-opus-4-6"}"#,
            StreamSource::Stdout,
        );
        assert!(init_evs.contains(&HarnessStreamEvent::SessionStarted {
            session_id: "ses_1".to_owned(),
            model: Some("claude-opus-4-6".to_owned()),
            billing: Some(BillingClass::Unknown),
        }));

        let delta_evs = ClaudeCodeHarness.parse_stream_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hi"}}}"#,
            StreamSource::Stdout,
        );
        assert_eq!(
            delta_evs,
            vec![HarnessStreamEvent::TextDelta {
                text: "hi".to_owned()
            }]
        );

        let result_evs = ClaudeCodeHarness.parse_stream_line(
            r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"ses_1","total_cost_usd":0.02,"usage":{"input_tokens":100,"cache_creation_input_tokens":30,"cache_read_input_tokens":50,"output_tokens":20}}"#,
            StreamSource::Stdout,
        );
        assert!(result_evs.contains(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 130,
                output_tokens: 20,
            },
            scope: UsageScope::Total,
            model: None,
            cache_write_tokens: Some(30),
            cached_input_tokens: Some(50),
            reasoning_tokens: None,
            cost_usd: Some(0.02),
            not_reported: None,
        }));
        assert!(
            result_evs
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { text, .. } if text == "done"))
        );
        assert!(
            !result_evs
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );

        let err_evs = ClaudeCodeHarness.parse_stream_line(
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom"}"#,
            StreamSource::Stdout,
        );
        assert!(
            err_evs
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { message } if message == "boom"))
        );
        assert!(
            !err_evs
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { .. }))
        );

        // A limit event is sent on every change of the plan's limits: only a refusal is a hit.
        let limit = |status: &str| {
            ClaudeCodeHarness.parse_stream_line(
                &format!(
                    r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"{status}","rateLimitType":"five_hour","resetsAt":1700000000}}}}"#
                ),
                StreamSource::Stdout,
            )
        };
        let reset_unix_ms = Some(1_700_000_000_000);
        assert_eq!(
            limit("rejected"),
            vec![
                HarnessStreamEvent::LimitHit {
                    kind: "five_hour".to_owned(),
                    message: Some("rejected".to_owned()),
                    reset_unix_ms,
                },
                HarnessStreamEvent::Quota {
                    status: QuotaStatus::Exhausted {
                        provider: "cli".to_owned(),
                        reset_unix_ms,
                    },
                },
                // The refused window, with no share: the window the hit holds.
                HarnessStreamEvent::PlanWindow {
                    sample: flow_contracts::PlanWindowSample {
                        window_key: "five_hour".to_owned(),
                        label: "5 hours".to_owned(),
                        used_percent: None,
                        resets_at_utc_ms: Some(1_700_000_000_000),
                    },
                },
            ]
        );
        // A refusal that names no window holds the CLI, never a window called "rejected".
        let unnamed = ClaudeCodeHarness.parse_stream_line(
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected"}}"#,
            StreamSource::Stdout,
        );
        assert!(matches!(
            unnamed.first(),
            Some(HarnessStreamEvent::LimitHit { kind, .. }) if kind == "rate_limit"
        ));
        assert_eq!(
            limit("allowed_warning"),
            vec![HarnessStreamEvent::Quota {
                status: QuotaStatus::Warning {
                    message: "allowed_warning".to_owned(),
                },
            }]
        );
        // A reset in milliseconds is kept as it is, and 0 is no reset time.
        let hit_reset = |at: &str| {
            let line = format!(
                r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"rejected","rateLimitType":"five_hour","resetsAt":{at}}}}}"#
            );
            ClaudeCodeHarness
                .parse_stream_line(&line, StreamSource::Stdout)
                .into_iter()
                .find_map(|e| {
                    if let HarnessStreamEvent::LimitHit { reset_unix_ms, .. } = e {
                        Some(reset_unix_ms)
                    } else {
                        None
                    }
                })
        };
        assert_eq!(hit_reset("1700000000000"), Some(reset_unix_ms));
        assert_eq!(hit_reset("0"), Some(None));
        for quiet in ["allowed", "a_word_from_a_later_version"] {
            assert_eq!(limit(quiet), Vec::new(), "{quiet}");
        }
        // Refused, but the run goes on with extra usage: a warning.
        let on_extra = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"five_hour","isUsingOverage":true}}"#;
        assert_eq!(
            ClaudeCodeHarness.parse_stream_line(on_extra, StreamSource::Stdout),
            vec![HarnessStreamEvent::Quota {
                status: QuotaStatus::Warning {
                    message: "rejected".to_owned(),
                },
            }]
        );

        let unknown_evs = ClaudeCodeHarness
            .parse_stream_line(r#"{"type":"future_claude_ev","x":1}"#, StreamSource::Stdout);
        assert_eq!(
            unknown_evs,
            vec![HarnessStreamEvent::UnknownEvent {
                kind: "future_claude_ev".to_owned(),
                raw: Some(r#"{"type":"future_claude_ev","x":1}"#.to_owned()),
            }]
        );
    }
}

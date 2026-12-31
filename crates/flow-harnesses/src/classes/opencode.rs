use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, DiscoveredModels, EnvChanges, HarnessCapabilities,
    HarnessCommandLine, HarnessCommandOutput, HarnessCommandSpec, HarnessId, HarnessModelDef,
    HarnessReportSection, HarnessStreamEvent, LoginState, ScratchFile, StreamSource, SubAgentEnd,
    SubAgentStart, SubAgentStreamEvent, SubRunMode, SubRunTokens, TelemetryReportingState,
    UsageScope,
};
use serde_json::{Map, Value, json};

use super::{
    UsageFields, build_usage_event, combine_system_and_task, ev_reasoning, ev_result_and_final,
    ev_session_started, ev_text, ev_unknown_event, finalize_result_events, first_u64,
    impl_cli_harness_backend, is_safe_model_id, models_table_section,
    parse_structured_or_text_line, parse_sub_agent_object, push_optional_flags,
};
use crate::parser::{error_events, first_non_empty_str, parse_generic_json_events, value_summary};

/// Concrete `CliHarnessBackend` implementation for OpenCode (`opencode`).
///
/// Read-only folders (`read_only_dirs`) are not passed: `opencode --help` and `opencode run --help`
/// show no write-deny form at the checked version, so the class does not advertise read-only
/// folders. Even with one, a shell tool could still write there.
///
/// Clean runs: every run's configuration folder is its own scratch folder
/// (`OPENCODE_CONFIG_DIR`), and every run and personalized command gets
/// `OPENCODE_DISABLE_PROJECT_CONFIG=1` (`clean_run_env`). Both are variables the product names;
/// `opencode --help` (2.6.5) cannot confirm them, so what they keep out is unchecked. Nothing
/// else keeps the user's global settings, MCP servers or instruction files out, and `run` is not
/// given `--standalone`, the private-server flag `opencode --help` shows. See
/// `docs/cli-isolation-limits.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenCodeHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for OpenCodeHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("OpenCode")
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

        fn harness_capabilities(&self) -> HarnessCapabilities {
            // `system_prompt` stays false: `opencode run` has no `--system-prompt` flag, so
            // `build_invocation` folds it into the task prompt. `holds_tool_limits` stays false:
            // `opencode run` 2.6.7 has no `--tools` flag, and the scratch config that denies
            // what a run may not use is merged with the user's own config, whose agent rules
            // can still allow it.
            HarnessCapabilities {
                structured_stream: true,
                list_models: true,
                cost_reporting: true,
                permission_rules: true,
                local_model_server: true,
                ..HarnessCapabilities::default()
            }
        }

        fn clean_run_env(&self) -> EnvChanges {
            EnvChanges {
                set: BTreeMap::from([(
                    "OPENCODE_DISABLE_PROJECT_CONFIG".to_owned(),
                    "1".to_owned(),
                )]),
                ..EnvChanges::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["run".to_owned(), "--format".to_owned(), "json".to_owned()];
            // `opencode run --help` (2.6.7) documents `--model` and `--format`, and no
            // `--effort`, `--system-prompt` or `--tools` (it refuses an unknown flag): the run's
            // tool limits go in its scratch config below.
            push_optional_flags(&mut args, invocation, None, None);
            args.push("--".to_owned());
            args.push(combine_system_and_task(
                &invocation.system_prompt,
                &invocation.prompt,
            ));

            let mut env = EnvChanges::default();
            env.set.insert(
                "OPENCODE_CONFIG_DIR".to_owned(),
                invocation.scratch_dir.to_string_lossy().into_owned(),
            );
            let mut scratch_files = Vec::new();
            // A run that may not use every tool gets a scratch `opencode.json`, referenced by
            // `OPENCODE_CONFIG`, that denies the ones it may not use.
            if let Some(rules) = opencode_permission_rules(invocation) {
                let cfg = json!({ "permission": rules });
                let contents = serde_json::to_string_pretty(&cfg)
                    .unwrap_or_else(|_| r#"{"permission":{"task":"deny"}}"#.to_owned());
                scratch_files.push(ScratchFile {
                    relative_path: "opencode.json".to_owned(),
                    contents,
                });
                env.set.insert(
                    "OPENCODE_CONFIG".to_owned(),
                    invocation
                        .scratch_dir
                        .join("opencode.json")
                        .to_string_lossy()
                        .into_owned(),
                );
            }

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                env,
                scratch_files,
                stdin: None,
            }
        }

        fn attach_local_model_server(
            &self,
            cmd: &mut HarnessCommandLine,
            scratch_dir: &Path,
            server_url: &str,
            model_id: &str,
        ) {
            // The run's private `opencode.json` gains an OpenAI-compatible provider named `local`,
            // so `--model local/<id>` reaches the user's server. Address only: no key field.
            let existing = cmd
                .scratch_files
                .iter()
                .position(|f| f.relative_path == OPENCODE_CONFIG_FILE);
            let mut cfg = existing
                .and_then(|i| cmd.scratch_files.get(i))
                .and_then(|f| serde_json::from_str::<Map<String, Value>>(&f.contents).ok())
                .unwrap_or_default();
            let mut providers = cfg
                .remove("provider")
                .and_then(|v| match v {
                    Value::Object(map) => Some(map),
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => None,
                })
                .unwrap_or_default();
            providers.insert(
                "local".to_owned(),
                json!({
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "Local model server",
                    "options": { "baseURL": server_url },
                    "models": { model_id: { "name": model_id } },
                }),
            );
            cfg.insert("provider".to_owned(), Value::Object(providers));
            let contents = serde_json::to_string_pretty(&Value::Object(cfg)).unwrap_or_default();
            let file = ScratchFile {
                relative_path: OPENCODE_CONFIG_FILE.to_owned(),
                contents,
            };
            match existing.and_then(|i| cmd.scratch_files.get_mut(i)) {
                Some(slot) => *slot = file,
                None => cmd.scratch_files.push(file),
            }
            cmd.env.set.insert(
                "OPENCODE_CONFIG".to_owned(),
                scratch_dir.join(OPENCODE_CONFIG_FILE).to_string_lossy().into_owned(),
            );
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            parse_structured_or_text_line(line, source, parse_opencode_json)
        }

        /// Each `step_finish` carries the usage of its step (`Delta`): the run's count is their sum.
        fn live_usage_reporting(&self) -> TelemetryReportingState {
            TelemetryReportingState::Reported
        }

        fn reports_sub_agents(&self) -> bool {
            true
        }

        /// Asked in words, as OpenCode's agents page asks ("Use the reviewer subagent to review
        /// my current changes."), naming its `subagent` tool and its built-in `general`
        /// sub-agent. The page says sub-agents "always run in the background", so the line asks
        /// the run to wait for them.
        fn multi_agent_way(&self) -> Option<flow_contracts::MultiAgentWay> {
            Some(flow_contracts::MultiAgentWay {
                prompt_line: "Split this task into independent parts and hand each to its own \
                    general subagent with the subagent tool, then wait for all of them and \
                    combine their results."
                    .to_owned(),
                quota_heavy: false,
            })
        }

        fn parse_sub_agent_line(&self, line: &str, _: StreamSource) -> Vec<SubAgentStreamEvent> {
            parse_sub_agent_object(line, opencode_sub_agent_stream_events)
        }

        fn sub_agent_export_command(&self, sub_agent_ref: &str) -> Option<HarnessCommandLine> {
            let sid = validate_opencode_session_id(sub_agent_ref)?;
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: ["session", "export", sid].map(str::to_owned).to_vec(),
                ..HarnessCommandLine::default()
            })
        }

        fn parse_sub_agent_export(
            &self,
            sub_agent_ref: &str,
            parent_session_id: Option<&str>,
            output: &HarnessCommandOutput,
        ) -> Vec<SubAgentStreamEvent> {
            if output.timed_out || output.exit_code != Some(0) {
                return Vec::new();
            }
            validate_opencode_session_id(sub_agent_ref).map_or_else(Vec::new, |id| {
                parse_opencode_export_for_session(&output.stdout, Some(id), parent_session_id)
            })
        }

        fn output_parsers(&self) -> &'static [&'static str] {
            &["models"]
        }

        fn parse_command_output(
            &self,
            spec: &HarnessCommandSpec,
            output: &HarnessCommandOutput,
        ) -> Vec<HarnessReportSection> {
            if output.timed_out
                || output.exit_code != Some(0)
                || spec.output_parser.as_deref() != Some("models")
            {
                return Vec::new();
            }
            models_table_section(&parse_opencode_models(&output.stdout))
        }

        fn models_probe(&self) -> Option<HarnessCommandLine> {
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: vec!["models".to_owned(), "--standalone".to_owned()],
                ..HarnessCommandLine::default()
            })
        }

        fn parse_models_probe(&self, output: &HarnessCommandOutput) -> DiscoveredModels {
            if output.timed_out || output.exit_code != Some(0) {
                return DiscoveredModels::default();
            }
            DiscoveredModels {
                models: parse_opencode_models(&output.stdout),
                default_model: None,
            }
        }

        fn login_probe(&self) -> Option<HarnessCommandLine> {
            let args = ["auth", "list", "--standalone", "--format", "json"];
            Some(HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: args.map(str::to_owned).to_vec(),
                ..HarnessCommandLine::default()
            })
        }

        /// Presence only: signed in when any provider lists a connection. No id, label or
        /// method of a connection is read.
        fn parse_login_probe(&self, output: &HarnessCommandOutput) -> LoginState {
            if output.exit_code != Some(0) {
                return LoginState::Unknown;
            }
            let Ok(Value::Array(providers)) = serde_json::from_str::<Value>(&output.stdout) else {
                return LoginState::Unknown;
            };
            let connected = providers.iter().any(|provider| {
                provider
                    .get("connections")
                    .and_then(Value::as_array)
                    .is_some_and(|connections| !connections.is_empty())
            });
            if connected {
                LoginState::SignedIn
            } else {
                LoginState::SignedOut
            }
        }
    }
}

const OPENCODE_CONFIG_FILE: &str = "opencode.json";
const SUBAGENT_PROMPT_PREAMBLE: &str = "You are a subagent spawned by another session.\n";

/// The `permission` rules of a run's scratch `opencode.json`, or `None` when the run may use
/// every tool. Each tool the run's permissions leave out is denied, by the names OpenCode 2.6.7
/// reads in its config: `read`, `grep` and `glob` (read); `edit`, which also holds its `write`
/// and `patch` tools (edit); `bash` and `execute` (shell); `webfetch` and `websearch` (web). A
/// run that may neither edit nor run commands has its `task` sub-agents denied too, or held to
/// `ask` when it has MCP servers and is not a fork: `opencode run` answers an `ask` with a
/// refusal, as it does for every request a person would have to approve (without `--auto`).
fn opencode_permission_rules(invocation: &AgentInvocation) -> Option<Map<String, Value>> {
    let p = &invocation.permissions;
    let mut rules = Map::new();
    let mut deny = |tools: &[&str]| {
        for tool in tools {
            rules.insert((*tool).to_owned(), Value::String("deny".to_owned()));
        }
    };
    if !p.read {
        deny(&["read", "grep", "glob"]);
    }
    if !p.edit {
        deny(&["edit"]);
    }
    if !p.shell {
        deny(&["bash", "execute"]);
    }
    if !p.web {
        deny(&["webfetch", "websearch"]);
    }
    if !p.edit && !p.shell {
        let is_consult = invocation.fork_session == Some(true) || invocation.mcp_servers.is_empty();
        let task_policy = if is_consult { "deny" } else { "ask" };
        rules.insert("task".to_owned(), Value::String(task_policy.to_owned()));
    }
    (!rules.is_empty()).then_some(rules)
}

fn parse_opencode_models(stdout: &str) -> Vec<HarnessModelDef> {
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for raw_line in stdout.lines() {
        let id = raw_line.trim();
        if !is_safe_model_id(id) || !id.contains('/') || !seen.insert(id.to_owned()) {
            continue;
        }
        models.push(HarnessModelDef {
            id: id.to_owned(),
            label: id.to_owned(),
            efforts: Vec::new(),
            default_effort: None,
            price_per_mtok: None,
            supports_vision: None,
            local: None,
            tokenizer: None,
        });
    }
    models
}

/// Validates an OpenCode `<session>` id for `opencode session export <session>` (D-058).
#[must_use]
pub fn validate_opencode_session_id(raw: &str) -> Option<&str> {
    (!raw.is_empty() && !raw.starts_with('-') && raw.bytes().all(|b| (0x21..=0x7E).contains(&b)))
        .then_some(raw)
}

fn valid_session_field<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| map.get(*k)?.as_str().and_then(validate_opencode_session_id))
}

/// Pure. Reads an OpenCode `tokens` object into [`SubRunTokens`]; omitted counts stay `None`.
#[must_use]
pub fn opencode_sub_run_tokens(t: &Map<String, Value>, cost: Option<f64>) -> Option<SubRunTokens> {
    let cache = t.get("cache").and_then(Value::as_object);
    let cached = cache.and_then(|c| c.get("read")).and_then(Value::as_u64);
    let cache_write = cache.and_then(|c| c.get("write")).and_then(Value::as_u64);
    let input_tokens = (t.get("input").and_then(Value::as_u64))
        .map(|fresh| fresh.saturating_add(cache_write.unwrap_or(0)));
    let output_tokens = t.get("output").and_then(Value::as_u64);
    let reasoning_tokens = t.get("reasoning").and_then(Value::as_u64);
    let total_tokens = (input_tokens.is_none() && output_tokens.is_none())
        .then(|| t.get("total").and_then(Value::as_u64))
        .flatten();
    let any = input_tokens
        .or(output_tokens)
        .or(cached)
        .or(cache_write)
        .or(reasoning_tokens)
        .or(total_tokens);
    any.map(|_| SubRunTokens {
        input_tokens,
        output_tokens,
        cached_input_tokens: cached,
        cache_write_tokens: cache_write,
        reasoning_tokens,
        total_tokens,
        cost_usd: cost,
    })
}

fn extract_tool_state_output(state: &Map<String, Value>) -> Option<String> {
    first_non_empty_str(state, &["output", "error"])
        .map(str::to_owned)
        .or_else(|| {
            state
                .get("content")?
                .as_array()?
                .iter()
                .filter_map(Value::as_object)
                .find_map(|i| first_non_empty_str(i, &["text"]))
                .map(str::to_owned)
        })
}

fn opencode_tool_events(part: &Map<String, Value>) -> Vec<HarnessStreamEvent> {
    let name = first_non_empty_str(part, &["tool", "name"])
        .unwrap_or("tool")
        .to_owned();
    let call_id = first_non_empty_str(part, &["callID", "call_id", "id"]).map(str::to_owned);
    let state = part.get("state").and_then(Value::as_object);
    let status = state.and_then(|s| s.get("status")).and_then(Value::as_str);
    let summary = state
        .and_then(|s| {
            first_non_empty_str(s, &["title"])
                .map(str::to_owned)
                .or_else(|| s.get("input").map(|v| value_summary(Some(v))))
        })
        .unwrap_or_else(|| value_summary(part.get("input")));
    let mut events = vec![HarnessStreamEvent::ToolCall {
        name: name.clone(),
        summary: summary.clone(),
        call_id: call_id.clone(),
    }];
    if matches!(status, Some("completed" | "error" | "failed")) {
        let out = state
            .and_then(|s| {
                extract_tool_state_output(s)
                    .or_else(|| first_non_empty_str(s, &["title"]).map(str::to_owned))
            })
            .unwrap_or(summary);
        events.push(HarnessStreamEvent::ToolResult {
            name,
            ok: status == Some("completed"),
            summary: out,
            call_id,
        });
    }
    events
}

fn parse_opencode_subagent_tool(
    tool_obj: &Map<String, Value>,
    parent_cli_ref: Option<&str>,
) -> Vec<SubAgentStreamEvent> {
    if first_non_empty_str(tool_obj, &["tool", "name"]) != Some("subagent") {
        return Vec::new();
    }
    let Some(state) = tool_obj.get("state").and_then(Value::as_object) else {
        return Vec::new();
    };
    let input = state.get("input").and_then(Value::as_object);
    let outer = state.get("metadata").and_then(Value::as_object);
    let meta = outer
        .and_then(|m| m.get("metadata").and_then(Value::as_object))
        .or(outer);
    let input_sid = input.and_then(|i| valid_session_field(i, &["sessionID", "session_id"]));
    let meta_sid =
        meta.and_then(|m| valid_session_field(m, &["sessionID", "session_id", "childID"]));
    let Some(cli_ref) = meta_sid
        .or(input_sid)
        .filter(|id| parent_cli_ref != Some(*id))
    else {
        return Vec::new();
    };
    let (state_status, meta_status) = (
        first_non_empty_str(state, &["status"]),
        meta.and_then(|m| first_non_empty_str(m, &["status", "state"])),
    );
    let str_in = |k| {
        input
            .and_then(|i| first_non_empty_str(i, &[k]))
            .map(str::to_owned)
    };
    let mut events = Vec::new();
    if input_sid.is_some() {
        if let Some(text) = str_in("prompt") {
            events.push(SubAgentStreamEvent::Activity {
                cli_ref: cli_ref.to_owned(),
                event: HarnessStreamEvent::Reasoning { text },
            });
        }
    } else {
        let mode = match meta_status {
            Some("running") => Some(SubRunMode::Background),
            Some("completed" | "succeeded") => Some(SubRunMode::Sync),
            Some(_) | None => None,
        };
        events.push(SubAgentStreamEvent::Started(SubAgentStart {
            cli_ref: cli_ref.to_owned(),
            parent_cli_ref: parent_cli_ref.map(str::to_owned),
            kind: str_in("agent"),
            task: str_in("description"),
            prompt: str_in("prompt"),
            mode,
            ..SubAgentStart::default()
        }));
    }
    let failed = matches!(state_status, Some("error" | "failed"))
        || matches!(
            meta_status,
            Some("failed" | "error" | "errored" | "cancelled" | "aborted")
        );
    let sync_ok =
        state_status == Some("completed") && matches!(meta_status, Some("completed" | "succeeded"));
    if failed || sync_ok {
        events.push(SubAgentStreamEvent::Ended(SubAgentEnd {
            cli_ref: cli_ref.to_owned(),
            ok: Some(!failed),
            result: extract_tool_state_output(state),
            ..SubAgentEnd::default()
        }));
    }
    events
}

fn opencode_sub_agent_stream_events(map: &Map<String, Value>) -> Vec<SubAgentStreamEvent> {
    if map.get("type").and_then(Value::as_str) != Some("tool_use") {
        return Vec::new();
    }
    map.get("part")
        .and_then(Value::as_object)
        .map_or_else(Vec::new, |p| parse_opencode_subagent_tool(p, None))
}

/// Pure. Reads an OpenCode child session export JSON for its [`SubRunTokens`] (`None` when absent).
#[must_use]
pub fn parse_opencode_child_session_tokens(export_json: &str) -> Option<SubRunTokens> {
    parse_opencode_child_session_export(export_json, None)
        .into_iter()
        .find_map(|ev| match ev {
            SubAgentStreamEvent::Ended(e) => e.tokens,
            SubAgentStreamEvent::Started(_) | SubAgentStreamEvent::Activity { .. } => None,
        })
}

/// Pure. Reads an OpenCode child session export JSON into [`SubAgentStreamEvent`]s.
#[must_use]
pub fn parse_opencode_child_session_export(
    export_json: &str,
    parent_session_id: Option<&str>,
) -> Vec<SubAgentStreamEvent> {
    parse_opencode_export_for_session(export_json, None, parent_session_id)
}

fn parse_export_assistant_block(
    cli_ref: &str,
    block: &Map<String, Value>,
    last_answer: &mut Option<String>,
) -> Vec<SubAgentStreamEvent> {
    let act = |event| SubAgentStreamEvent::Activity {
        cli_ref: cli_ref.to_owned(),
        event,
    };
    match block.get("type").and_then(Value::as_str) {
        Some("reasoning") => first_non_empty_str(block, &["text"])
            .map(|t| act(HarnessStreamEvent::Reasoning { text: t.to_owned() }))
            .into_iter()
            .collect(),
        Some("text") => first_non_empty_str(block, &["text"])
            .map(|t| {
                *last_answer = Some(t.trim().to_owned()).filter(|s| !s.is_empty());
                act(HarnessStreamEvent::Text { text: t.to_owned() })
            })
            .into_iter()
            .collect(),
        Some("tool") => opencode_tool_events(block)
            .into_iter()
            .map(act)
            .chain(parse_opencode_subagent_tool(block, Some(cli_ref)))
            .collect(),
        Some(_) | None => Vec::new(),
    }
}

fn parse_opencode_export_for_session(
    export_json: &str,
    expected_session_id: Option<&str>,
    run_session_id: Option<&str>,
) -> Vec<SubAgentStreamEvent> {
    let Ok(root) = serde_json::from_str::<Map<String, Value>>(export_json.trim()) else {
        return Vec::new();
    };
    let Some(info) = root.get("info").and_then(Value::as_object) else {
        return Vec::new();
    };
    let (Some(cli_ref), Some(parent_id)) = (
        valid_session_field(info, &["id"]).map(str::to_owned),
        valid_session_field(info, &["parentID", "parent_id"]).map(str::to_owned),
    ) else {
        return Vec::new();
    };
    if expected_session_id.is_some_and(|exp| exp != cli_ref) {
        return Vec::new();
    }
    let parent_cli_ref = run_session_id
        .filter(|root_id| *root_id != parent_id && parent_id != cli_ref)
        .map(|_| parent_id);

    let (mut user_prompt, mut model, mut last_answer, mut idle_outcome) = (None, None, None, None);
    let mut activities = Vec::new();
    for msg in root
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        match msg.get("type").and_then(Value::as_str) {
            Some("user") if user_prompt.is_none() => {
                user_prompt = first_non_empty_str(msg, &["text"]).map(|raw| {
                    raw.strip_prefix(SUBAGENT_PROMPT_PREAMBLE)
                        .unwrap_or(raw)
                        .to_owned()
                });
            }
            Some("assistant") => {
                if model.is_none() {
                    let m_val = msg.get("model");
                    model = m_val
                        .and_then(Value::as_str)
                        .or_else(|| {
                            m_val
                                .and_then(Value::as_object)
                                .and_then(|m| first_non_empty_str(m, &["id", "modelID", "name"]))
                        })
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                }
                for block in msg
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_object)
                {
                    activities.extend(parse_export_assistant_block(
                        &cli_ref,
                        block,
                        &mut last_answer,
                    ));
                }
            }
            Some("idle") => {
                idle_outcome = first_non_empty_str(msg, &["outcome"]).map(str::to_owned);
            }
            Some(_) | None => {}
        }
    }

    let mut events = Vec::with_capacity(activities.len() + 2);
    events.push(SubAgentStreamEvent::Started(SubAgentStart {
        cli_ref: cli_ref.clone(),
        parent_cli_ref,
        kind: first_non_empty_str(info, &["agent"]).map(str::to_owned),
        task: first_non_empty_str(info, &["title"]).map(str::to_owned),
        prompt: user_prompt,
        model: model.clone(),
        ..SubAgentStart::default()
    }));
    events.extend(activities);

    let terminal_ok = match first_non_empty_str(info, &["outcome"]).or(idle_outcome.as_deref()) {
        Some("succeeded" | "completed") => Some(Some(true)),
        Some("failed" | "error" | "errored" | "cancelled" | "aborted") => Some(Some(false)),
        Some(_) | None => None,
    };
    if let Some(ok) = terminal_ok {
        let tokens = info
            .get("tokens")
            .and_then(Value::as_object)
            .and_then(|t| opencode_sub_run_tokens(t, info.get("cost").and_then(Value::as_f64)));
        events.push(SubAgentStreamEvent::Ended(SubAgentEnd {
            cli_ref,
            ok,
            result: last_answer,
            tokens,
            model,
        }));
    }
    events
}

fn opencode_usage_from_tokens(
    t: &Map<String, Value>,
    cost: Option<f64>,
    model: Option<String>,
) -> Option<HarnessStreamEvent> {
    let cache = t.get("cache").and_then(Value::as_object);
    build_usage_event(
        UsageFields {
            fresh_input: first_u64(t, &["input"]),
            output_tokens: first_u64(t, &["output"]),
            cache_write_tokens: cache.and_then(|c| first_u64(c, &["write"])),
            cached_input_tokens: cache.and_then(|c| first_u64(c, &["read"])),
            reasoning_tokens: first_u64(t, &["reasoning"]),
            cost_usd: cost,
            model,
        },
        UsageScope::Delta,
    )
}

fn parse_opencode_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    let part = map.get("part").and_then(Value::as_object).unwrap_or(map);
    match map.get("type").and_then(Value::as_str) {
        Some("step_start") => ev_session_started(
            first_non_empty_str(map, &["sessionID", "session_id"]),
            first_non_empty_str(part, &["model"]).or_else(|| first_non_empty_str(map, &["model"])),
        ),
        Some("text") => ev_text(
            first_non_empty_str(part, &["text"]).or_else(|| first_non_empty_str(map, &["text"])),
        ),
        Some("reasoning") => ev_reasoning(
            first_non_empty_str(part, &["text"])
                .or_else(|| first_non_empty_str(map, &["text", "thinking"])),
        ),
        Some("tool_use") => opencode_tool_events(part),
        Some("step_finish") => {
            let model = first_non_empty_str(part, &["model"])
                .or_else(|| first_non_empty_str(map, &["model"]))
                .map(str::to_owned);
            let mut events: Vec<HarnessStreamEvent> = part
                .get("tokens")
                .and_then(Value::as_object)
                .and_then(|t| {
                    opencode_usage_from_tokens(t, part.get("cost").and_then(Value::as_f64), model)
                })
                .into_iter()
                .collect();
            let has_error = part.get("error").is_some_and(|v| !v.is_null())
                || map.get("error").is_some_and(|v| !v.is_null());
            if has_error {
                events.extend(error_events(map, trimmed));
            } else if source == StreamSource::Stdout
                && part.get("reason").and_then(Value::as_str) != Some("tool-calls")
            {
                let text = first_non_empty_str(part, &["text"])
                    .or_else(|| first_non_empty_str(map, &["text"]))
                    .unwrap_or_default()
                    .to_owned();
                // The step's end carries usage and no answer: never the `result` port's value.
                // Its `Result` says the answer ended well, which clears an error it recovered from.
                events.extend(ev_result_and_final(text, None));
            }
            events
        }
        Some("result") => {
            let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
            let usage = part
                .get("tokens")
                .or_else(|| map.get("usage"))
                .and_then(Value::as_object)
                .and_then(|t| {
                    opencode_usage_from_tokens(t, part.get("cost").and_then(Value::as_f64), model)
                });
            let is_error = map.get("is_error").and_then(Value::as_bool) == Some(true);
            finalize_result_events(map, trimmed, source, usage, is_error)
        }
        Some("usage" | "quota" | "error") | None => parse_generic_json_events(map, trimmed, source),
        Some(other) => ev_unknown_event(other, trimmed),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flow_contracts::{
        AgentInvocation, CliHarnessBackend, HarnessStreamEvent, McpServerSpec, StreamSource,
        TokenUsage, ToolPermissions, UsageScope,
    };
    use serde_json::Value;

    use super::OpenCodeHarness;
    use crate::classes::{preview_invocation, tests::assert_caps_match};

    #[test]
    fn opencode_capabilities_match_behavior_and_declare_local_model_server() {
        assert!(OpenCodeHarness.harness_capabilities().local_model_server);
        assert_caps_match(
            &OpenCodeHarness,
            include_str!("../../../../tests/fixtures/streams/opencode.jsonl"),
            &[("models", "opencode/big-pickle\nopencode/flint-v1.1-free\n")],
        );
    }

    #[test]
    fn opencode_models_probe_parses_provider_slash_ids_and_ignores_noise() {
        let out = flow_contracts::HarnessCommandOutput {
            exit_code: Some(0),
            stdout: "opencode/big-pickle\nopencode/deepseek-v4.1-flash-free\n-bad\nnot a model\nopencode/big-pickle\n".to_owned(),
            ..flow_contracts::HarnessCommandOutput::default()
        };
        let discovered = OpenCodeHarness.parse_models_probe(&out);
        let ids: Vec<&str> = discovered.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["opencode/big-pickle", "opencode/deepseek-v4.1-flash-free"]
        );
    }

    #[test]
    fn opencode_restricts_subagents_on_readonly_and_denies_on_consult()
    -> Result<(), serde_json::Error> {
        let mut base = preview_invocation(None, None, String::new(), "Inspect".to_owned());
        base.scratch_dir = PathBuf::from("/tmp/oc-scratch");

        // Consult invocation (read-only + no MCP) -> denies `task` sub-agents completely.
        base.permissions = ToolPermissions {
            read: true,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        };
        let consult = OpenCodeHarness.build_invocation(&base);
        assert_eq!(
            consult.env.set.get("OPENCODE_CONFIG").map(String::as_str),
            Some("/tmp/oc-scratch/opencode.json")
        );
        assert_eq!(consult.scratch_files.len(), 1);
        let consult_cfg: Value = serde_json::from_str(&consult.scratch_files[0].contents)?;
        assert_eq!(consult_cfg["permission"]["task"], "deny");
        assert_eq!(consult_cfg["permission"]["edit"], "deny");
        assert_eq!(consult_cfg["permission"]["bash"], "deny");

        // Read-only with MCP attached (non-fork) -> restricts `task` to `"ask"`.
        let ro_mcp = OpenCodeHarness.build_invocation(&AgentInvocation {
            mcp_servers: vec![McpServerSpec {
                name: "rag".to_owned(),
                command: "node".to_owned(),
                args: Vec::new(),
                env_names: Vec::new(),
            }],
            ..base.clone()
        });
        let ro_cfg: Value = serde_json::from_str(&ro_mcp.scratch_files[0].contents)?;
        assert_eq!(ro_cfg["permission"]["task"], "ask");

        // Edit and shell but no web: only the web tools are denied, and `task` is left alone.
        let no_web = OpenCodeHarness.build_invocation(&AgentInvocation {
            permissions: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: false,
                library_item_ids: Vec::new(),
            },
            ..base.clone()
        });
        let no_web_cfg: Value = serde_json::from_str(&no_web.scratch_files[0].contents)?;
        assert_eq!(
            no_web_cfg["permission"],
            serde_json::json!({"webfetch": "deny", "websearch": "deny"})
        );

        // Full edit/shell permissions -> no restrictive opencode.json generated.
        let full = OpenCodeHarness.build_invocation(&AgentInvocation {
            permissions: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: true,
                library_item_ids: Vec::new(),
            },
            ..base
        });
        assert!(full.scratch_files.is_empty());
        assert!(!full.env.set.contains_key("OPENCODE_CONFIG"));
        Ok(())
    }

    /// Every flag a run passes is one `opencode run --help` lists at the checked version
    /// (recorded in `tests/fixtures/command-output/OpenCode/run-help-2.6.7.txt`): `opencode run`
    /// refuses an unknown flag and exits 1 before doing anything (`--tools` did).
    #[test]
    fn opencode_runs_pass_only_flags_its_run_help_lists() {
        let help =
            include_str!("../../../../tests/fixtures/command-output/OpenCode/run-help-2.6.7.txt");
        let listed: Vec<&str> = help
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|w| w.starts_with("--") && w.len() > 2)
            .collect();
        assert!(listed.contains(&"--format") && listed.contains(&"--model"));
        let mut base = preview_invocation(
            Some("opencode/big-pickle".to_owned()),
            None,
            "sys".to_owned(),
            "--tools read".to_owned(),
        );
        base.scratch_dir = PathBuf::from("/tmp/oc-scratch");
        for bits in 0u8..16 {
            for mcp in [false, true] {
                let invocation = AgentInvocation {
                    permissions: ToolPermissions {
                        read: bits & 1 != 0,
                        edit: bits & 2 != 0,
                        shell: bits & 4 != 0,
                        web: bits & 8 != 0,
                        library_item_ids: Vec::new(),
                    },
                    mcp_servers: if mcp {
                        vec![McpServerSpec {
                            name: "rag".to_owned(),
                            command: "node".to_owned(),
                            args: Vec::new(),
                            env_names: Vec::new(),
                        }]
                    } else {
                        Vec::new()
                    },
                    ..base.clone()
                };
                let cmd = OpenCodeHarness.build_invocation(&invocation);
                let end = cmd.args.iter().position(|a| a == "--");
                assert_eq!(end, cmd.args.len().checked_sub(2), "{:?}", cmd.args);
                let options = cmd.args.get(..end.unwrap_or_default()).unwrap_or_default();
                for flag in options.iter().filter(|a| a.starts_with('-')) {
                    let name = flag.split_once('=').map_or(flag.as_str(), |(name, _)| name);
                    assert!(
                        listed.contains(&name),
                        "{name} is not in `opencode run --help`"
                    );
                }
            }
        }
    }

    #[test]
    fn opencode_stream_parser_handles_start_usage_unknown_and_terminal_exclusivity() {
        let start = OpenCodeHarness.parse_stream_line(
            r#"{"type":"step_start","sessionID":"ses_oc_1","part":{"type":"step-start","model":"qwen3.5"}}"#,
            StreamSource::Stdout,
        );
        assert!(start.contains(&HarnessStreamEvent::SessionStarted {
            session_id: "ses_oc_1".to_owned(),
            model: Some("qwen3.5".to_owned()),
            billing: None,
        }));

        let finish = OpenCodeHarness.parse_stream_line(
            r#"{"type":"step_finish","sessionID":"ses_oc_1","part":{"type":"step-finish","cost":0.0042,"tokens":{"input":140,"output":45,"reasoning":12,"cache":{"read":60,"write":10}}}}"#,
            StreamSource::Stdout,
        );
        assert!(finish.contains(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 150,
                output_tokens: 45,
            },
            scope: UsageScope::Delta,
            model: None,
            cache_write_tokens: Some(10),
            cached_input_tokens: Some(60),
            reasoning_tokens: Some(12),
            cost_usd: Some(0.0042),
            not_reported: None,
        }));
        assert!(
            finish
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { .. }))
        );
        assert!(
            !finish
                .iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );

        let err = OpenCodeHarness.parse_stream_line(
            r#"{"type":"error","error":{"message":"local server unreachable"}}"#,
            StreamSource::Stdout,
        );
        assert!(
            err.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );
        assert!(
            !err.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { .. }))
        );

        let unknown = OpenCodeHarness.parse_stream_line(
            r#"{"type":"telemetry_heartbeat","sessionID":"ses_oc_1"}"#,
            StreamSource::Stdout,
        );
        assert_eq!(
            unknown,
            vec![HarnessStreamEvent::UnknownEvent {
                kind: "telemetry_heartbeat".to_owned(),
                raw: Some(r#"{"type":"telemetry_heartbeat","sessionID":"ses_oc_1"}"#.to_owned()),
            }]
        );
    }

    /// Folds a stream as the runner does, and keeps the usage events it read.
    fn fold(lines: &[&str]) -> (crate::runner::StreamSummary, Vec<HarnessStreamEvent>) {
        let mut summary = crate::runner::StreamSummary::default();
        let mut usage = Vec::new();
        for line in lines {
            let events = OpenCodeHarness.parse_stream_line(line, StreamSource::Stdout);
            usage.extend(
                (events.iter())
                    .filter(|e| matches!(e, HarnessStreamEvent::Usage { .. }))
                    .cloned(),
            );
            summary.fold_events(StreamSource::Stdout, events);
        }
        (summary, usage)
    }

    #[test]
    fn opencode_recorded_stream_gives_its_answer_and_no_result_object() {
        let stream = include_str!("../../../../tests/fixtures/streams/opencode.jsonl");
        let (summary, usage) = fold(&stream.lines().collect::<Vec<_>>());
        assert_eq!(
            (
                summary.text.as_str(),
                summary.result_json,
                summary.stream_error
            ),
            ("OpenCode stream parsed.", None, None)
        );
        let tokens = TokenUsage {
            input_tokens: 150,
            output_tokens: 45,
        };
        assert_eq!(summary.token_usage, tokens.clone());
        assert_eq!(
            usage,
            vec![HarnessStreamEvent::Usage {
                usage: tokens,
                scope: UsageScope::Delta,
                model: None,
                cache_write_tokens: Some(10),
                cached_input_tokens: Some(60),
                reasoning_tokens: Some(12),
                cost_usd: Some(0.0042),
                not_reported: None,
            }]
        );
    }

    const OC_ERROR: &str = r#"{"type":"error","error":{"message":"local server unreachable"}}"#;
    const OC_ANSWER: &str = r#"{"type":"text","part":{"type":"text","text":"Recovered."}}"#;

    #[test]
    fn an_opencode_step_that_recovers_from_an_error_succeeds() {
        let end = r#"{"type":"step_finish","part":{"type":"step-finish","reason":"stop","tokens":{"input":1,"output":1}}}"#;
        let (summary, _) = fold(&[OC_ERROR, OC_ANSWER, end]);
        assert_eq!(
            (
                summary.text.as_str(),
                summary.result_json,
                summary.stream_error
            ),
            ("Recovered.", None, None)
        );
    }

    #[test]
    fn an_opencode_error_with_no_successful_end_still_fails() {
        // A step that goes on to a tool call does not end the answer.
        let tool_step = r#"{"type":"step_finish","part":{"type":"step-finish","reason":"tool-calls","tokens":{"input":1,"output":1}}}"#;
        for lines in [
            &[OC_ERROR, OC_ANSWER][..],
            &[OC_ERROR, OC_ANSWER, tool_step],
        ] {
            let (summary, _) = fold(lines);
            assert!(summary.stream_error.is_some(), "{lines:?}");
        }
    }
}

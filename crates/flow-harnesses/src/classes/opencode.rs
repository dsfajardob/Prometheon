use std::{collections::BTreeMap, path::Path};

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, EnvChanges, HarnessCapabilities, HarnessCommandLine,
    HarnessCommandOutput, HarnessId, HarnessStreamEvent, LoginState, ScratchFile, StreamSource,
    TelemetryReportingState, UsageScope,
};
use serde_json::{Map, Value, json};

use super::{
    build_usage_event, collect_tool_permission_labels, combine_system_and_task, ev_reasoning,
    ev_session_started, ev_text, ev_unknown_event, finalize_result_events,
    impl_cli_harness_backend, parse_structured_or_text_line, push_optional_flags,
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
            // `opencode run` 2.6.5 has no `--tools` flag, and the scratch config alone denies
            // edit, bash and task but not web fetch, merged with the user's own config.
            HarnessCapabilities {
                structured_stream: true,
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
            // `opencode run` documents `--model` and `--format`, not `--effort` or `--system-prompt`.
            push_optional_flags(&mut args, invocation, None, None);
            let tools = collect_tool_permission_labels(&invocation.permissions, "bash");
            if !tools.is_empty() {
                args.push("--tools".to_owned());
                args.push(tools.join(","));
            }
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
            let p = &invocation.permissions;
            // Read-only runs restrict `task` sub-agent execution via a scratch `opencode.json`
            // referenced by `OPENCODE_CONFIG`; consult runs (no edit/shell and no MCP or forked)
            // deny `task` sub-agents completely.
            if !p.edit && !p.shell {
                let is_consult =
                    invocation.fork_session == Some(true) || invocation.mcp_servers.is_empty();
                let task_policy = if is_consult { "deny" } else { "ask" };
                let cfg = json!({
                    "permission": {
                        "edit": "deny",
                        "bash": "deny",
                        "task": task_policy,
                    }
                });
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

fn opencode_usage_from_tokens(
    t: &Map<String, Value>,
    cost: Option<f64>,
    model: Option<String>,
) -> Option<HarnessStreamEvent> {
    let cache = t.get("cache").and_then(Value::as_object);
    let cached = cache.and_then(|c| c.get("read")).and_then(Value::as_u64);
    let cache_write = cache.and_then(|c| c.get("write")).and_then(Value::as_u64);
    build_usage_event(
        t.get("input").and_then(Value::as_u64),
        t.get("output").and_then(Value::as_u64),
        cache_write,
        cached,
        t.get("reasoning").and_then(Value::as_u64),
        cost,
        model,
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
        Some("tool_use") => {
            let name = first_non_empty_str(part, &["tool", "name"])
                .unwrap_or("tool")
                .to_owned();
            let call_id =
                first_non_empty_str(part, &["callID", "call_id", "id"]).map(str::to_owned);
            let state = part.get("state").and_then(Value::as_object);
            let status = state.and_then(|s| s.get("status")).and_then(Value::as_str);
            let call_summary = state
                .and_then(|s| {
                    first_non_empty_str(s, &["title"])
                        .map(str::to_owned)
                        .or_else(|| s.get("input").map(|v| value_summary(Some(v))))
                })
                .unwrap_or_else(|| value_summary(part.get("input")));
            let mut events = vec![HarnessStreamEvent::ToolCall {
                name: name.clone(),
                summary: call_summary.clone(),
                call_id: call_id.clone(),
            }];
            if matches!(status, Some("completed" | "error")) {
                let result_summary = state
                    .and_then(|s| first_non_empty_str(s, &["output", "error", "title"]))
                    .map(str::to_owned)
                    .unwrap_or(call_summary);
                events.push(HarnessStreamEvent::ToolResult {
                    name,
                    ok: status == Some("completed"),
                    summary: result_summary,
                    call_id,
                });
            }
            events
        }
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
                events.push(HarnessStreamEvent::Result {
                    text: text.clone(),
                    json: None,
                });
                events.push(HarnessStreamEvent::Final { text, json: None });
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
            &[],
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

    #[test]
    fn opencode_stream_parser_handles_start_usage_unknown_and_terminal_exclusivity() {
        let start = OpenCodeHarness.parse_stream_line(
            r#"{"type":"step_start","sessionID":"ses_oc_1","part":{"type":"step-start","model":"qwen3.5"}}"#,
            StreamSource::Stdout,
        );
        assert!(start.contains(&HarnessStreamEvent::SessionStarted {
            session_id: "ses_oc_1".to_owned(),
            model: Some("qwen3.5".to_owned()),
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

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, HarnessCapabilities, HarnessCommandLine, HarnessId,
    HarnessStreamEvent, StreamSource, UsageScope,
};
use serde_json::{Map, Value};

use super::{
    build_usage_event, collect_tool_permission_labels, ev_reasoning, ev_session_started, ev_text,
    ev_unknown_event, finalize_result_events, impl_cli_harness_backend,
    parse_structured_or_text_line, push_optional_flags,
};
use crate::parser::{error_events, first_non_empty_str, parse_generic_json_events};

/// Concrete `CliHarnessBackend` implementation for Hermes (`hermes`).
///
/// Clean runs: no switch is passed. Hermes was not installed where this class was checked, so
/// nothing about what its runs read from the machine is known. See
/// `docs/cli-isolation-limits.md`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HermesHarness;

impl_cli_harness_backend! {
    impl CliHarnessBackend for HermesHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("Hermes")
        }

        fn class_name(&self) -> &'static str {
            "HermesHarness"
        }

        fn display_name(&self) -> &'static str {
            "Hermes"
        }

        fn binary_name(&self) -> &'static str {
            "hermes"
        }

        fn capabilities(&self) -> Vec<String> {
            vec!["raw-cli".to_owned(), "slash-commands".to_owned()]
        }

        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                system_prompt: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut args = vec!["chat".to_owned()];
            push_optional_flags(
                &mut args,
                invocation,
                Some("--effort"),
                Some("--system-prompt"),
            );
            let tools = collect_tool_permission_labels(&invocation.permissions, "shell");
            if !tools.is_empty() {
                args.push("--tools".to_owned());
                args.push(tools.join(","));
            }
            args.push(format!("--query={}", invocation.prompt));

            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args,
                ..HarnessCommandLine::default()
            }
        }

        fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
            let events = parse_structured_or_text_line(line, source, parse_hermes_json);
            // `hermes chat --query=…` prints its answer as plain text: a stdout line that looks
            // like an error object is part of the answer, never an error event.
            let error = |e: &HarnessStreamEvent| matches!(e, HarnessStreamEvent::Error { .. });
            if source == StreamSource::Stdout && events.iter().any(error) {
                return vec![HarnessStreamEvent::Text {
                    text: line.to_owned(),
                }];
            }
            events
        }
    }
}

fn hermes_usage_from_obj(
    u: &Map<String, Value>,
    scope: UsageScope,
    model: Option<String>,
    cost_usd: Option<f64>,
) -> Option<HarnessStreamEvent> {
    let fresh_input = u
        .get("input_tokens")
        .or_else(|| u.get("prompt_tokens"))
        .and_then(Value::as_u64);
    let output_tokens = u
        .get("output_tokens")
        .or_else(|| u.get("completion_tokens"))
        .and_then(Value::as_u64);
    let cache_write = u
        .get("cache_write_tokens")
        .or_else(|| u.get("cache_creation_input_tokens"))
        .and_then(Value::as_u64);
    let cache_read = u
        .get("cached_input_tokens")
        .or_else(|| u.get("cache_read_input_tokens"))
        .or_else(|| u.get("cache_read_tokens"))
        .and_then(Value::as_u64);
    let reasoning = u
        .get("reasoning_tokens")
        .or_else(|| u.get("thinking_tokens"))
        .and_then(Value::as_u64);
    build_usage_event(
        fresh_input,
        output_tokens,
        cache_write,
        cache_read,
        reasoning,
        cost_usd.or_else(|| u.get("cost_usd").and_then(Value::as_f64)),
        model,
        scope,
    )
}

fn parse_hermes_json(
    map: &Map<String, Value>,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match map.get("type").and_then(Value::as_str) {
        Some(kind @ ("init" | "session_start" | "session.started" | "system")) => {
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
        Some("text") => ev_text(first_non_empty_str(map, &["text", "content"])),
        Some("text_delta") => first_non_empty_str(map, &["delta", "text"])
            .map(|text| {
                vec![HarnessStreamEvent::TextDelta {
                    text: text.to_owned(),
                }]
            })
            .unwrap_or_default(),
        Some("reasoning" | "thinking") => {
            ev_reasoning(first_non_empty_str(map, &["text", "thinking"]))
        }
        Some("usage") => {
            let obj = map.get("usage").and_then(Value::as_object).unwrap_or(map);
            let scope = if map.get("scope").and_then(Value::as_str) == Some("total") {
                UsageScope::Total
            } else {
                UsageScope::Delta
            };
            let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
            let cost_usd = map.get("cost_usd").and_then(Value::as_f64);
            hermes_usage_from_obj(obj, scope, model, cost_usd)
                .into_iter()
                .collect()
        }
        Some("quota") => parse_generic_json_events(map, trimmed, source),
        Some("error") => error_events(map, trimmed),
        Some("result" | "final" | "done") => {
            let model = first_non_empty_str(map, &["model"]).map(str::to_owned);
            let cost_usd = map.get("cost_usd").and_then(Value::as_f64);
            let usage = map
                .get("usage")
                .and_then(Value::as_object)
                .and_then(|u| hermes_usage_from_obj(u, UsageScope::Total, model, cost_usd));
            let is_error = map.get("is_error").and_then(Value::as_bool) == Some(true)
                || map.get("error").is_some_and(|v| !v.is_null());
            finalize_result_events(map, trimmed, source, usage, is_error)
        }
        Some(other) => ev_unknown_event(other, trimmed),
        None => parse_generic_json_events(map, trimmed, source),
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        CliHarnessBackend, HarnessStreamEvent, StreamSource, TokenUsage, UsageScope,
    };

    use super::HermesHarness;
    use crate::classes::tests::assert_caps_match;
    use crate::runner::StreamSummary;

    #[test]
    fn hermes_capabilities_match_behavior() {
        assert_caps_match(
            &HermesHarness,
            include_str!("../../../../tests/fixtures/streams/hermes.txt"),
            &[],
        );
    }

    #[test]
    fn hermes_stream_parser_handles_start_usage_unknown_and_terminal_exclusivity() {
        let start = HermesHarness.parse_stream_line(
            r#"{"type":"session_start","session_id":"ses_hermes_1","model":"hermes-default"}"#,
            StreamSource::Stdout,
        );
        assert!(start.contains(&HarnessStreamEvent::SessionStarted {
            session_id: "ses_hermes_1".to_owned(),
            model: Some("hermes-default".to_owned()),
            billing: None,
        }));

        let ok = HermesHarness.parse_stream_line(
            r#"{"type":"result","result":"verified","usage":{"input_tokens":80,"cache_write_tokens":20,"cache_read_tokens":15,"output_tokens":30}}"#,
            StreamSource::Stdout,
        );
        assert!(ok.contains(&HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 100,
                output_tokens: 30,
            },
            scope: UsageScope::Total,
            model: None,
            cache_write_tokens: Some(20),
            cached_input_tokens: Some(15),
            reasoning_tokens: None,
            cost_usd: None,
            not_reported: None,
        }));
        assert!(
            ok.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { text, .. } if text == "verified"))
        );
        assert!(
            !ok.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );

        let err = HermesHarness.parse_stream_line(
            r#"{"type":"result","is_error":true,"error":"failed check"}"#,
            StreamSource::Stderr,
        );
        assert!(
            err.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );
        assert!(
            !err.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Final { .. }))
        );

        let unknown =
            HermesHarness.parse_stream_line(r#"{"type":"hermes_heartbeat"}"#, StreamSource::Stdout);
        assert_eq!(
            unknown,
            vec![HarnessStreamEvent::UnknownEvent {
                kind: "hermes_heartbeat".to_owned(),
                raw: Some(r#"{"type":"hermes_heartbeat"}"#.to_owned()),
            }]
        );
    }

    #[test]
    fn hermes_answer_lines_that_look_like_errors_do_not_fail_an_exit_zero_run() {
        let answer = [
            r#"{"status":"ok","error":null}"#,
            r#"{"type":"error","message":"this is part of the answer"}"#,
            r#"{"error":"also part of the answer"}"#,
        ];
        let mut summary = StreamSummary::default();
        for line in answer {
            let events = HermesHarness.parse_stream_line(line, StreamSource::Stdout);
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e, HarnessStreamEvent::Error { .. })),
                "{line}: {events:?}"
            );
            summary.fold_events(StreamSource::Stdout, events);
        }
        assert_eq!(summary.stream_error, None);
    }
}

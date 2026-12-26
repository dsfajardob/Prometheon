use flow_contracts::{
    HarnessStreamEvent, QuotaStatus, StreamSource, TokenUsage, UnreportedTokens, UsageScope,
};
use serde_json::{Map, Value};

const QUOTA_EXHAUSTED_PHRASES: &[&str] = &[
    "http 429",
    "429 too many requests",
    "api error: 429",
    "status 429",
    "status: 429",
    "too many requests",
    "rate_limit_exceeded",
    "rate limit exceeded",
    "rate_limit_error",
    "rate limit reached",
    "resource_exhausted",
    "usage limit",
    "hour limit reached",
    "weekly limit",
    "quota exhausted",
    "quota exceeded",
    "subscription limit",
];

const QUOTA_WARNING_PHRASES: &[&str] =
    &["quota warning", "approaching usage limit", "80% of quota"];

/// Pure shared stream-line parser for generic JSON usage/quota/result/error envelopes and plain text.
#[must_use]
pub fn parse_generic_stream_line(line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        return parse_generic_json_events(&map, trimmed, source);
    }
    parse_non_json_stream_line(line, trimmed, source)
}

/// Pure shared parser for non-JSON stdout/stderr lines (preserves stdout text; checks quota on stderr only).
#[must_use]
pub fn parse_non_json_stream_line(
    line: &str,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match source {
        StreamSource::Stdout => vec![HarnessStreamEvent::Text {
            text: line.to_owned(),
        }],
        StreamSource::Stderr => detect_quota_in_text(trimmed)
            .map(|status| HarnessStreamEvent::Quota { status })
            .into_iter()
            .collect(),
    }
}

/// Pure helper building `Error` (and optional `Quota` checked on `error.data.statusCode == 429`
/// or the extracted error message only).
#[must_use]
pub fn error_events(map: &Map<String, Value>, raw_trimmed: &str) -> Vec<HarnessStreamEvent> {
    let extracted = try_extract_error_message(map);
    let quota = if has_error_status_code_429(map) {
        Some(QuotaStatus::Exhausted {
            provider: "cli".to_owned(),
            reset_unix_ms: None,
        })
    } else {
        extracted.as_deref().and_then(detect_quota_in_text)
    };
    let mut events = vec![HarnessStreamEvent::Error {
        message: extracted.unwrap_or_else(|| raw_trimmed.to_owned()),
    }];
    if let Some(status) = quota {
        events.push(HarnessStreamEvent::Quota { status });
    }
    events
}

fn has_error_status_code_429(map: &Map<String, Value>) -> bool {
    map.get("error")
        .and_then(Value::as_object)
        .and_then(|err| err.get("data"))
        .and_then(Value::as_object)
        .and_then(|data| data.get("statusCode"))
        .and_then(Value::as_u64)
        == Some(429)
}

/// Pure helper parsing a `"type": "result"` envelope with a pre-extracted optional `Usage` event.
#[must_use]
pub fn result_events(
    map: &Map<String, Value>,
    raw_trimmed: &str,
    source: StreamSource,
    usage_event: Option<HarnessStreamEvent>,
) -> Vec<HarnessStreamEvent> {
    let mut events = Vec::new();
    if let Some(id) = first_non_empty_str(map, &["session_id"]) {
        events.push(HarnessStreamEvent::Conversation {
            conversation_id: id.to_owned(),
        });
    }
    if let Some(usage) = usage_event {
        events.push(usage);
    }
    if map.get("is_error").and_then(Value::as_bool) == Some(true) {
        events.extend(error_events(map, raw_trimmed));
    } else if source == StreamSource::Stdout {
        let text = first_non_empty_str(map, &["result", "text"])
            .unwrap_or_default()
            .to_owned();
        events.push(HarnessStreamEvent::Result {
            text,
            json: Some(Value::Object(map.clone())),
        });
    }
    events
}

/// Pure shared parser for JSON objects not handled by a CLI's bespoke event schema.
#[must_use]
pub fn parse_generic_json_events(
    map: &Map<String, Value>,
    raw_trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    match map.get("type").and_then(Value::as_str) {
        Some("usage") => generic_usage_from_envelope(map).into_iter().collect(),
        Some("quota") => extract_quota_envelope(map)
            .map(|status| HarnessStreamEvent::Quota { status })
            .into_iter()
            .collect(),
        Some("error") => error_events(map, raw_trimmed),
        Some("result") => {
            let usage = map.get("usage").and_then(Value::as_object).and_then(|u| {
                map_usage_fields(
                    u,
                    UsageScope::Delta,
                    ("input_tokens", "output_tokens"),
                    generic_cached_tokens(u),
                    None,
                    None,
                )
            });
            result_events(map, raw_trimmed, source, usage)
        }
        Some(other_kind) => {
            let kind = if other_kind.trim().is_empty() {
                "unknown"
            } else {
                other_kind
            };
            vec![HarnessStreamEvent::Unknown {
                kind: kind.to_owned(),
            }]
        }
        None => {
            let usage_event = generic_usage_from_envelope(map);
            if usage_event.is_some() && is_pure_usage_object(map) {
                return usage_event.into_iter().collect();
            }
            let mut events: Vec<HarnessStreamEvent> = usage_event.into_iter().collect();
            if map.get("error").is_some_and(|v| !v.is_null()) {
                events.extend(error_events(map, raw_trimmed));
            } else if source == StreamSource::Stdout {
                events.push(HarnessStreamEvent::Result {
                    text: String::new(),
                    json: Some(Value::Object(map.clone())),
                });
            }
            events
        }
    }
}

/// Pure key-mapping helper turning a known usage JSON object into [`HarnessStreamEvent::Usage`].
#[must_use]
pub fn map_usage_fields(
    usage_obj: &Map<String, Value>,
    scope: UsageScope,
    io_keys: (&str, &str),
    cached_input_tokens: Option<u64>,
    reasoning_tokens: Option<u64>,
    cost_usd: Option<f64>,
) -> Option<HarnessStreamEvent> {
    let raw_input = usage_obj.get(io_keys.0).and_then(Value::as_u64);
    let raw_output = usage_obj.get(io_keys.1).and_then(Value::as_u64);
    if raw_input.is_none()
        && raw_output.is_none()
        && cached_input_tokens.is_none()
        && reasoning_tokens.is_none()
    {
        return None;
    }

    Some(HarnessStreamEvent::Usage {
        usage: TokenUsage {
            input_tokens: raw_input.unwrap_or(0),
            output_tokens: raw_output.unwrap_or(0),
        },
        scope,
        model: None,
        cache_write_tokens: None,
        cached_input_tokens,
        reasoning_tokens,
        cost_usd,
        not_reported: UnreportedTokens::of(raw_input, raw_output),
    })
}

fn generic_usage_from_envelope(map: &Map<String, Value>) -> Option<HarnessStreamEvent> {
    let obj = map.get("usage").and_then(Value::as_object).unwrap_or(map);
    let scope = if map.get("scope").and_then(Value::as_str) == Some("total") {
        UsageScope::Total
    } else {
        UsageScope::Delta
    };
    let io_keys = if obj.contains_key("prompt_tokens") || obj.contains_key("completion_tokens") {
        ("prompt_tokens", "completion_tokens")
    } else {
        ("input_tokens", "output_tokens")
    };
    map_usage_fields(obj, scope, io_keys, generic_cached_tokens(obj), None, None)
}

/// Input served from the prompt cache, under the names CLIs use for it.
fn generic_cached_tokens(obj: &Map<String, Value>) -> Option<u64> {
    [
        "cached_tokens",
        "cache_read_input_tokens",
        "cached_input_tokens",
    ]
    .iter()
    .find_map(|key| obj.get(*key).and_then(Value::as_u64))
    .or_else(|| {
        (obj.get("prompt_tokens_details").and_then(Value::as_object))
            .and_then(|d| d.get("cached_tokens"))
            .and_then(Value::as_u64)
    })
}

/// Returns the first non-empty string field found in `map` among `keys`.
#[must_use]
pub fn first_non_empty_str<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        map.get(*key)
            .and_then(Value::as_str)
            .filter(|val| !val.trim().is_empty())
    })
}

/// Formats an optional JSON value as a short summary string for tool calls and results.
#[must_use]
pub fn value_summary(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

fn try_extract_error_message(map: &Map<String, Value>) -> Option<String> {
    if let Some(err_val) = map.get("error") {
        if let Some(err_str) = err_val.as_str().filter(|val| !val.trim().is_empty()) {
            return Some(err_str.to_owned());
        }
        if let Some(err_obj) = err_val.as_object() {
            if let Some(data_msg) = err_obj
                .get("data")
                .and_then(Value::as_object)
                .and_then(|data| first_non_empty_str(data, &["message"]))
            {
                return Some(data_msg.to_owned());
            }
            if let Some(msg) = first_non_empty_str(err_obj, &["message", "type"]) {
                return Some(msg.to_owned());
            }
        }
    }
    first_non_empty_str(map, &["message", "result", "response", "subtype", "status"])
        .map(str::to_owned)
}

const TOOL_SERVER_FAILURE_PHRASES: &[&str] = &[
    "failed to connect",
    "failed to start",
    "connection failed",
    "connection refused",
    "could not connect",
    "unreachable",
];

fn mentions_tool_server_failure(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("mcp")
        && TOOL_SERVER_FAILURE_PHRASES
            .iter()
            .any(|phrase| lower.contains(phrase))
}

/// Pure detector for a CLI reporting that a per-run MCP tool server did not attach: a JSON
/// `mcp_servers` list with a `failed` entry, a JSON error naming MCP, or such a stderr line.
/// Returns a short reason; stdout prose is never matched because the agent may discuss MCP.
#[must_use]
pub fn detect_tool_server_failure(line: &str, source: StreamSource) -> Option<String> {
    let trimmed = line.trim();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        let failed_server = map
            .get("mcp_servers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .find(|server| server.get("status").and_then(Value::as_str) == Some("failed"));
        if let Some(server) = failed_server {
            let name = first_non_empty_str(server, &["name"]).unwrap_or("unnamed");
            return Some(format!("MCP server '{name}' failed to attach"));
        }
        let is_error =
            map.contains_key("error") || map.get("type").and_then(Value::as_str) == Some("error");
        return try_extract_error_message(&map)
            .filter(|message| is_error && mentions_tool_server_failure(message));
    }
    (source == StreamSource::Stderr && mentions_tool_server_failure(trimmed))
        .then(|| trimmed.chars().take(240).collect())
}

fn is_pure_usage_object(map: &Map<String, Value>) -> bool {
    if map.len() == 1 && map.contains_key("usage") {
        return true;
    }

    !map.is_empty()
        && map.keys().all(|key| {
            matches!(
                key.as_str(),
                "input_tokens"
                    | "output_tokens"
                    | "prompt_tokens"
                    | "completion_tokens"
                    | "total_tokens"
            )
        })
}

fn extract_quota_envelope(map: &Map<String, Value>) -> Option<QuotaStatus> {
    let status = map.get("status").and_then(Value::as_str)?;
    if status.eq_ignore_ascii_case("exhausted") {
        let provider = map
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("cli")
            .to_owned();
        let reset_unix_ms = map.get("reset_unix_ms").and_then(Value::as_u64);
        Some(QuotaStatus::Exhausted {
            provider,
            reset_unix_ms,
        })
    } else if status.eq_ignore_ascii_case("warning") {
        let message = map
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Approaching subscription quota")
            .to_owned();
        Some(QuotaStatus::Warning { message })
    } else if status.eq_ignore_ascii_case("healthy") {
        Some(QuotaStatus::Healthy)
    } else {
        None
    }
}

/// Detects anchored HTTP 429, rate-limit, and subscription quota notices in stderr or error messages.
#[must_use]
pub fn detect_quota_in_text(trimmed: &str) -> Option<QuotaStatus> {
    let lower = trimmed.to_ascii_lowercase();
    let without_warnings = QUOTA_WARNING_PHRASES
        .iter()
        .fold(lower.clone(), |acc, phrase| acc.replace(phrase, " "));

    if QUOTA_EXHAUSTED_PHRASES
        .iter()
        .any(|phrase| without_warnings.contains(phrase))
    {
        return Some(QuotaStatus::Exhausted {
            provider: "cli".to_owned(),
            reset_unix_ms: None,
        });
    }

    if QUOTA_WARNING_PHRASES
        .iter()
        .any(|phrase| lower.contains(phrase))
    {
        return Some(QuotaStatus::Warning {
            message: trimmed.to_owned(),
        });
    }

    None
}

/// Merges two [`QuotaStatus`] values keeping the highest severity (`Exhausted > Warning > Healthy`).
///
/// When both sides are [`QuotaStatus::Exhausted`], richer structured metadata (such as a specific
/// provider name or `reset_unix_ms`) is preserved deterministically regardless of stream ordering.
#[must_use]
pub fn merge_quota_status(current: QuotaStatus, next: QuotaStatus) -> QuotaStatus {
    match (current, next) {
        (
            QuotaStatus::Exhausted {
                provider,
                reset_unix_ms,
            },
            QuotaStatus::Healthy | QuotaStatus::Warning { .. },
        )
        | (
            QuotaStatus::Healthy | QuotaStatus::Warning { .. },
            QuotaStatus::Exhausted {
                provider,
                reset_unix_ms,
            },
        ) => QuotaStatus::Exhausted {
            provider,
            reset_unix_ms,
        },
        (
            QuotaStatus::Exhausted {
                provider: cur_provider,
                reset_unix_ms: cur_reset,
            },
            QuotaStatus::Exhausted {
                provider: next_provider,
                reset_unix_ms: next_reset,
            },
        ) => {
            let provider = if cur_provider != "cli" && next_provider == "cli" {
                cur_provider
            } else {
                next_provider
            };
            let reset_unix_ms = next_reset.or(cur_reset);
            QuotaStatus::Exhausted {
                provider,
                reset_unix_ms,
            }
        }
        (QuotaStatus::Warning { message }, QuotaStatus::Healthy)
        | (QuotaStatus::Healthy | QuotaStatus::Warning { .. }, QuotaStatus::Warning { message }) => {
            QuotaStatus::Warning { message }
        }
        (QuotaStatus::Healthy, QuotaStatus::Healthy) => QuotaStatus::Healthy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classes::{AntigravityHarness, ClaudeCodeHarness, CodexHarness, OpenCodeHarness};
    use flow_contracts::CliHarnessBackend;
    use serde_json::json;

    #[test]
    fn a_null_error_key_is_no_error() {
        let ok = parse_generic_stream_line(r#"{"status":"ok","error":null}"#, StreamSource::Stdout);
        assert!(
            !ok.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );
        let err = parse_generic_stream_line(r#"{"error":"boom"}"#, StreamSource::Stdout);
        assert!(
            err.iter()
                .any(|e| matches!(e, HarnessStreamEvent::Error { .. }))
        );
    }

    #[test]
    fn parses_usage_envelopes_for_claude_openai_and_generic() {
        let cases = [
            (
                r#"{"type":"usage","usage":{"input_tokens":120,"output_tokens":45}}"#,
                (120, 45),
            ),
            (
                r#"{"usage":{"input_tokens":10,"output_tokens":20}}"#,
                (10, 20),
            ),
            (
                r#"{"usage":{"prompt_tokens":300,"completion_tokens":75}}"#,
                (300, 75),
            ),
            (r#"{"input_tokens":7,"output_tokens":9}"#, (7, 9)),
        ];

        for (line, (input_tokens, output_tokens)) in cases {
            assert_eq!(
                parse_generic_stream_line(line, StreamSource::Stdout),
                vec![HarnessStreamEvent::Usage {
                    usage: TokenUsage {
                        input_tokens,
                        output_tokens,
                    },
                    scope: UsageScope::Delta,
                    model: None,
                    cache_write_tokens: None,
                    cached_input_tokens: None,
                    reasoning_tokens: None,
                    cost_usd: None,
                    not_reported: None,
                }]
            );
        }
    }

    #[test]
    fn parses_quota_envelopes_and_rejects_stdout_or_unanchored_429_false_positives() {
        assert_eq!(
            parse_generic_stream_line(
                r#"{"type":"quota","status":"warning","message":"Approaching subscription quota"}"#,
                StreamSource::Stdout,
            ),
            vec![HarnessStreamEvent::Quota {
                status: QuotaStatus::Warning {
                    message: "Approaching subscription quota".to_owned(),
                },
            }]
        );
        assert_eq!(
            parse_generic_stream_line(
                r#"{"type":"quota","status":"exhausted","provider":"fake-cli","reset_unix_ms":1799999999000}"#,
                StreamSource::Stdout,
            ),
            vec![HarnessStreamEvent::Quota {
                status: QuotaStatus::Exhausted {
                    provider: "fake-cli".to_owned(),
                    reset_unix_ms: Some(1_799_999_999_000),
                },
            }]
        );

        let cli_exhausted = Some(QuotaStatus::Exhausted {
            provider: "cli".to_owned(),
            reset_unix_ms: None,
        });
        let stderr_cases: &[(&str, Option<QuotaStatus>)] = &[
            (
                "HTTP 429: subscription quota exhausted",
                cli_exhausted.clone(),
            ),
            ("429 Too Many Requests", cli_exhausted.clone()),
            (
                "ERROR: RATE_LIMIT_EXCEEDED for current tier",
                cli_exhausted.clone(),
            ),
            (
                "Error: rate limit exceeded, retry later",
                cli_exhausted.clone(),
            ),
            (
                "Notice: you have consumed 80% of quota today",
                Some(QuotaStatus::Warning {
                    message: "Notice: you have consumed 80% of quota today".to_owned(),
                }),
            ),
            (
                "Warning: approaching usage limit",
                Some(QuotaStatus::Warning {
                    message: "Warning: approaching usage limit".to_owned(),
                }),
            ),
            // False positives on stderr: standalone numbers, durations, line numbers, and IDs.
            ("Request completed, took 429ms", None),
            ("spawned worker pid=14290 successfully", None),
            ("warning at src/parser.rs:429:12", None),
            ("closing session ses-429-abc", None),
        ];
        for (line, expected) in stderr_cases {
            let got = parse_generic_stream_line(line, StreamSource::Stderr)
                .into_iter()
                .find_map(|ev| {
                    if let HarnessStreamEvent::Quota { status } = ev {
                        Some(status)
                    } else {
                        None
                    }
                });
            assert_eq!(&got, expected, "stderr quota mismatch for '{line}'");
        }

        let cli_quota_cases: &[(
            &dyn CliHarnessBackend,
            StreamSource,
            &str,
            Option<QuotaStatus>,
        )] = &[
            (
                &ClaudeCodeHarness,
                StreamSource::Stdout,
                r#"{"type":"result","subtype":"success","is_error":true,"result":"Claude AI usage limit reached|1700000000"}"#,
                cli_exhausted.clone(),
            ),
            (
                &ClaudeCodeHarness,
                StreamSource::Stdout,
                r#"{"type":"result","subtype":"success","is_error":true,"result":"5-hour limit reached"}"#,
                cli_exhausted.clone(),
            ),
            (
                &CodexHarness,
                StreamSource::Stdout,
                r#"{"type":"turn.failed","error":{"message":"You've hit your usage limit"}}"#,
                cli_exhausted.clone(),
            ),
            (
                &AntigravityHarness,
                StreamSource::Stdout,
                r#"{"conversation_id":"ses_01","status":"FAILED","error":"RESOURCE_EXHAUSTED"}"#,
                cli_exhausted.clone(),
            ),
            (
                &OpenCodeHarness,
                StreamSource::Stdout,
                r#"{"type":"error","sessionID":"ses_01","error":{"name":"APIError","data":{"statusCode":429,"message":"Too Many Requests"}}}"#,
                cli_exhausted.clone(),
            ),
        ];
        for (backend, source, line, expected) in cli_quota_cases {
            let got = backend
                .parse_stream_line(line, *source)
                .into_iter()
                .find_map(|ev| {
                    if let HarnessStreamEvent::Quota { status } = ev {
                        Some(status)
                    } else {
                        None
                    }
                });
            assert_eq!(
                &got,
                expected,
                "CLI quota mismatch for {} on '{line}'",
                backend.class_name()
            );
        }

        // Plain stdout lines never trigger free-text quota checks (even with "429" or "HTTP 429").
        for stdout_line in [
            "Answer took 429ms.",
            "HTTP 429 Too Many Requests means retry later.",
        ] {
            assert_eq!(
                parse_generic_stream_line(stdout_line, StreamSource::Stdout),
                vec![HarnessStreamEvent::Text {
                    text: stdout_line.to_owned(),
                }]
            );
        }

        // JSON error envelopes check only the extracted error message, ignoring IDs on the raw line.
        assert_eq!(
            parse_generic_stream_line(
                r#"{"type":"error","session_id":"ses-http-429","message":"Compilation failed"}"#,
                StreamSource::Stdout,
            ),
            vec![HarnessStreamEvent::Error {
                message: "Compilation failed".to_owned(),
            }]
        );
        assert_eq!(
            parse_generic_stream_line(
                r#"{"type":"error","session_id":"ses-01","message":"429 Too Many Requests"}"#,
                StreamSource::Stdout,
            ),
            vec![
                HarnessStreamEvent::Error {
                    message: "429 Too Many Requests".to_owned(),
                },
                HarnessStreamEvent::Quota {
                    status: QuotaStatus::Exhausted {
                        provider: "cli".to_owned(),
                        reset_unix_ms: None,
                    },
                },
            ]
        );
    }

    #[test]
    fn extracts_result_json_and_combined_usage_result() {
        assert_eq!(
            parse_generic_stream_line(
                r#"{"tests_passed":true,"iteration":2}"#,
                StreamSource::Stdout
            ),
            vec![HarnessStreamEvent::Result {
                text: String::new(),
                json: Some(json!({ "tests_passed": true, "iteration": 2 })),
            }]
        );

        assert_eq!(
            parse_generic_stream_line(
                r#"{"type":"result","ok":true,"usage":{"input_tokens":50,"output_tokens":25}}"#,
                StreamSource::Stdout,
            ),
            vec![
                HarnessStreamEvent::Usage {
                    usage: TokenUsage {
                        input_tokens: 50,
                        output_tokens: 25,
                    },
                    scope: UsageScope::Delta,
                    model: None,
                    cache_write_tokens: None,
                    cached_input_tokens: None,
                    reasoning_tokens: None,
                    cost_usd: None,
                    not_reported: None,
                },
                HarnessStreamEvent::Result {
                    text: String::new(),
                    json: Some(json!({
                        "type": "result",
                        "ok": true,
                        "usage": { "input_tokens": 50, "output_tokens": 25 }
                    })),
                },
            ]
        );
    }

    #[test]
    fn merges_quota_severity_and_preserves_rich_metadata() {
        let healthy = QuotaStatus::Healthy;
        let warning = QuotaStatus::Warning {
            message: "80%".to_owned(),
        };
        let generic_exhausted = QuotaStatus::Exhausted {
            provider: "cli".to_owned(),
            reset_unix_ms: None,
        };
        let rich_exhausted = QuotaStatus::Exhausted {
            provider: "fake-cli".to_owned(),
            reset_unix_ms: Some(1_799_999_999_000),
        };

        assert_eq!(
            merge_quota_status(healthy.clone(), warning.clone()),
            warning
        );
        assert_eq!(
            merge_quota_status(warning.clone(), healthy.clone()),
            warning
        );
        assert_eq!(
            merge_quota_status(warning.clone(), rich_exhausted.clone()),
            rich_exhausted
        );
        assert_eq!(
            merge_quota_status(rich_exhausted.clone(), warning),
            rich_exhausted
        );
        // Order-independent metadata preservation when stdout JSON and stderr 429 both arrive.
        assert_eq!(
            merge_quota_status(rich_exhausted.clone(), generic_exhausted.clone()),
            rich_exhausted
        );
        assert_eq!(
            merge_quota_status(generic_exhausted, rich_exhausted.clone()),
            rich_exhausted
        );
    }

    #[test]
    fn detects_tool_server_attach_failures_without_matching_agent_prose() {
        let cases: &[(&str, StreamSource, Option<&str>)] = &[
            (
                r#"{"type":"system","subtype":"init","mcp_servers":[{"name":"ok","status":"connected"},{"name":"prometheon-tools","status":"failed"}]}"#,
                StreamSource::Stdout,
                Some("MCP server 'prometheon-tools' failed to attach"),
            ),
            (
                r#"{"type":"error","error":{"message":"MCP client failed to start: spawn ENOENT"}}"#,
                StreamSource::Stdout,
                Some("MCP client failed to start: spawn ENOENT"),
            ),
            (
                "ERROR mcp server `tools` connection refused",
                StreamSource::Stderr,
                Some("ERROR mcp server `tools` connection refused"),
            ),
            (
                r#"{"mcp_servers":[{"name":"ok","status":"connected"}]}"#,
                StreamSource::Stdout,
                None,
            ),
            (
                "The MCP server was unreachable last week.",
                StreamSource::Stdout,
                None,
            ),
            (
                r#"{"type":"error","error":{"message":"boom"}}"#,
                StreamSource::Stdout,
                None,
            ),
        ];
        for (line, source, expected) in cases {
            assert_eq!(
                detect_tool_server_failure(line, *source).as_deref(),
                *expected,
                "line: {line}"
            );
        }
    }
}

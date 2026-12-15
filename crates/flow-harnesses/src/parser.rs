use std::collections::BTreeMap;

use flow_contracts::{HarnessStreamEvent, QuotaStatus, StreamSource, TokenUsage, UsageScope};
use serde_json::{Map, Value};

/// Structured telemetry and result fields parsed from a single harness stdout/stderr line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedLine {
    pub token_usage: Option<TokenUsage>,
    pub quota_status: Option<QuotaStatus>,
    pub result_json: Option<Value>,
}

/// Pure telemetry & structured output parser for a single line emitted by a CLI harness.
#[must_use]
pub fn parse_telemetry_line(line: &str) -> ParsedLine {
    let mut parsed = ParsedLine::default();
    for event in parse_generic_stream_line(line, StreamSource::Stdout) {
        match event {
            HarnessStreamEvent::Usage { usage, .. } => parsed.token_usage = Some(usage),
            HarnessStreamEvent::Quota { status } => parsed.quota_status = Some(status),
            HarnessStreamEvent::Result {
                json: Some(json), ..
            } => parsed.result_json = Some(json),
            HarnessStreamEvent::Text { .. }
            | HarnessStreamEvent::Reasoning { .. }
            | HarnessStreamEvent::ToolCall { .. }
            | HarnessStreamEvent::ToolResult { .. }
            | HarnessStreamEvent::Asset { .. }
            | HarnessStreamEvent::Conversation { .. }
            | HarnessStreamEvent::Result { json: None, .. }
            | HarnessStreamEvent::Error { .. }
            | HarnessStreamEvent::Unknown { .. } => {}
        }
    }
    parsed
}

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

/// Pure shared parser for non-JSON stdout/stderr lines (preserves stdout text and detects 429/quota notices).
#[must_use]
pub fn parse_non_json_stream_line(
    line: &str,
    trimmed: &str,
    source: StreamSource,
) -> Vec<HarnessStreamEvent> {
    let mut events = Vec::new();
    if source == StreamSource::Stdout {
        events.push(HarnessStreamEvent::Text { text: line.to_owned() });
    }
    if let Some(status) = detect_quota_in_text(trimmed) {
        events.push(HarnessStreamEvent::Quota { status });
    }
    events
}

/// Pure helper building `Error` (and optional `Quota` when 429/rate-limit text is present).
#[must_use]
pub fn error_events(map: &Map<String, Value>, raw_trimmed: &str) -> Vec<HarnessStreamEvent> {
    let mut events = vec![HarnessStreamEvent::Error {
        message: extract_error_message(map, raw_trimmed),
    }];
    if let Some(status) = detect_quota_in_text(raw_trimmed) {
        events.push(HarnessStreamEvent::Quota { status });
    }
    events
}

/// Pure helper parsing a `"type": "result"` envelope with the caller's [`UsageScope`].
#[must_use]
pub fn result_events(
    map: &Map<String, Value>,
    raw_trimmed: &str,
    source: StreamSource,
    usage_scope: UsageScope,
) -> Vec<HarnessStreamEvent> {
    let mut events = Vec::new();
    if let Some(id) = first_non_empty_str(map, &["session_id"]) {
        events.push(HarnessStreamEvent::Conversation {
            conversation_id: id.to_owned(),
        });
    }
    if let Some(usage_event) = extract_json_usage_event(map, usage_scope) {
        events.push(usage_event);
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
        Some("usage") => extract_json_usage_event(map, UsageScope::Delta).into_iter().collect(),
        Some("quota") => extract_quota_envelope(map)
            .map(|status| HarnessStreamEvent::Quota { status })
            .into_iter()
            .collect(),
        Some("error") => error_events(map, raw_trimmed),
        Some("result") => result_events(map, raw_trimmed, source, UsageScope::Delta),
        Some(other_kind) => {
            let kind = if other_kind.trim().is_empty() { "unknown" } else { other_kind };
            vec![HarnessStreamEvent::Unknown { kind: kind.to_owned() }]
        }
        None => {
            let usage_event = extract_json_usage_event(map, UsageScope::Delta);
            if usage_event.is_some() && is_pure_usage_object(map) {
                return usage_event.into_iter().collect();
            }
            let mut events: Vec<HarnessStreamEvent> = usage_event.into_iter().collect();
            if map.contains_key("error") {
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

/// Pure helper extracting a [`HarnessStreamEvent::Usage`] from CLI JSON token structures.
#[must_use]
pub fn extract_json_usage_event(
    map: &Map<String, Value>,
    default_scope: UsageScope,
) -> Option<HarnessStreamEvent> {
    let nested_obj = map
        .get("usage")
        .and_then(Value::as_object)
        .or_else(|| {
            map.get("message")
                .and_then(Value::as_object)
                .and_then(|msg| msg.get("usage"))
                .and_then(Value::as_object)
        })
        .or_else(|| {
            map.get("part")
                .and_then(Value::as_object)
                .and_then(|part| part.get("tokens"))
                .and_then(Value::as_object)
        })
        .or_else(|| map.get("tokens").and_then(Value::as_object));

    let (usage_obj, allow_short_keys) = match nested_obj {
        Some(obj) if has_token_fields(obj, true) => (obj, true),
        _ if has_token_fields(map, false) => (map, false),
        _ => return None,
    };

    let raw_input = first_u64(
        usage_obj,
        if allow_short_keys {
            &["input_tokens", "prompt_tokens", "input"]
        } else {
            &["input_tokens", "prompt_tokens"]
        },
    );
    let output = first_u64(
        usage_obj,
        if allow_short_keys {
            &["output_tokens", "completion_tokens", "output"]
        } else {
            &["output_tokens", "completion_tokens"]
        },
    );
    let cache_obj = usage_obj.get("cache").and_then(Value::as_object);
    let cache_write = first_u64(usage_obj, &["cache_creation_input_tokens", "cacheWrite"])
        .or_else(|| cache_obj.and_then(|c| c.get("write")).and_then(Value::as_u64));
    let cache_read = first_u64(usage_obj, &["cache_read_input_tokens", "cacheRead"])
        .or_else(|| cache_obj.and_then(|c| c.get("read")).and_then(Value::as_u64));
    let cached_subset = usage_obj.get("cached_input_tokens").and_then(Value::as_u64);

    let input_tokens = raw_input
        .unwrap_or(0)
        .saturating_add(cache_write.unwrap_or(0))
        .saturating_add(cache_read.unwrap_or(0));
    let scope = match map.get("scope").and_then(Value::as_str) {
        Some("total") => UsageScope::Total,
        Some("delta") => UsageScope::Delta,
        _ => default_scope,
    };
    let model = first_non_empty_str(map, &["model"])
        .or_else(|| {
            map.get("message")
                .and_then(Value::as_object)
                .and_then(|msg| first_non_empty_str(msg, &["model"]))
        })
        .or_else(|| {
            map.get("part")
                .and_then(Value::as_object)
                .and_then(|part| first_non_empty_str(part, &["model"]))
        })
        .map(str::to_owned);
    let reasoning_tokens = first_u64(
        usage_obj,
        &["reasoning_tokens", "reasoning_output_tokens", "reasoning"],
    )
    .filter(|&n| n > 0);
    let cost_usd = map
        .get("total_cost_usd")
        .or_else(|| map.get("cost_usd"))
        .or_else(|| usage_obj.get("cost_usd"))
        .or_else(|| {
            map.get("part")
                .and_then(Value::as_object)
                .and_then(|p| p.get("cost"))
        })
        .or_else(|| {
            usage_obj
                .get("cost")
                .and_then(Value::as_object)
                .and_then(|c| c.get("total"))
        })
        .and_then(Value::as_f64);

    Some(HarnessStreamEvent::Usage {
        usage: TokenUsage {
            input_tokens,
            output_tokens: output.unwrap_or(0),
        },
        scope,
        model,
        cached_input_tokens: cache_read.or(cached_subset),
        reasoning_tokens,
        cost_usd,
    })
}

fn first_u64(obj: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| obj.get(*key).and_then(Value::as_u64))
}

const LONG_TOKEN_KEYS: &[&str] = &[
    "input_tokens",
    "prompt_tokens",
    "output_tokens",
    "completion_tokens",
    "cache_creation_input_tokens",
    "cache_read_input_tokens",
];

fn has_token_fields(obj: &Map<String, Value>, allow_short_keys: bool) -> bool {
    first_u64(obj, LONG_TOKEN_KEYS).is_some()
        || (allow_short_keys && first_u64(obj, &["input", "output", "cacheRead", "cacheWrite"]).is_some())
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

/// Extracts a human-readable error message from common JSON error envelopes.
#[must_use]
pub fn extract_error_message(map: &Map<String, Value>, fallback: &str) -> String {
    if let Some(err_val) = map.get("error") {
        if let Some(err_str) = err_val.as_str().filter(|val| !val.trim().is_empty()) {
            return err_str.to_owned();
        }
        if let Some(err_obj) = err_val.as_object() {
            if let Some(data_msg) = err_obj
                .get("data")
                .and_then(Value::as_object)
                .and_then(|data| first_non_empty_str(data, &["message"]))
            {
                return data_msg.to_owned();
            }
            if let Some(msg) = first_non_empty_str(err_obj, &["message", "type"]) {
                return msg.to_owned();
            }
        }
    }
    first_non_empty_str(map, &["message", "result", "subtype"])
        .unwrap_or(fallback)
        .to_owned()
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

/// Detects HTTP 429, rate-limit, and subscription quota warnings/exhaustion in free text.
#[must_use]
pub fn detect_quota_in_text(trimmed: &str) -> Option<QuotaStatus> {
    let lower = trimmed.to_ascii_lowercase();

    if contains_status_429(&lower)
        || lower.contains("rate_limit_exceeded")
        || lower.contains("quota exhausted")
        || lower.contains("rate limit exceeded")
        || lower.contains("subscription limit")
    {
        return Some(QuotaStatus::Exhausted {
            provider: "cli".to_owned(),
            reset_unix_ms: None,
        });
    }

    if lower.contains("quota warning")
        || lower.contains("approaching limit")
        || lower.contains("80% of quota")
    {
        return Some(QuotaStatus::Warning {
            message: trimmed.to_owned(),
        });
    }

    None
}

fn contains_status_429(text: &str) -> bool {
    let bytes = text.as_bytes();
    let needle_len = 3;
    let mut search_from = 0;

    while let Some(rel) = text.get(search_from..).and_then(|slice| slice.find("429")) {
        let start = search_from + rel;
        let end = start + needle_len;

        let before_ok = start == 0
            || bytes
                .get(start - 1)
                .is_none_or(|byte| !byte.is_ascii_digit());
        let after_ok = bytes.get(end).is_none_or(|byte| !byte.is_ascii_digit());

        if before_ok && after_ok {
            return true;
        }
        search_from = start + 1;
    }

    false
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

/// Pure single-pass `{{key}}` template renderer.
///
/// Unknown placeholders are preserved verbatim and substituted values are never re-scanned.
#[must_use]
pub fn render_template(template: &str, vars: &BTreeMap<String, String>) -> String {
    let mut output = String::with_capacity(template.len());
    let mut pos = 0;

    while let Some(tail) = template.get(pos..) {
        let Some(open_rel) = tail.find("{{") else {
            output.push_str(tail);
            break;
        };

        let open = pos + open_rel;
        if let Some(prefix) = template.get(pos..open) {
            output.push_str(prefix);
        }

        if template.get(open..).is_some_and(|rest| rest.starts_with("{{{")) {
            output.push('{');
            pos = open + 1;
            continue;
        }

        let after_open = open + 2;
        let Some(close_rel) = template.get(after_open..).and_then(|rest| rest.find("}}")) else {
            if let Some(rest) = template.get(open..) {
                output.push_str(rest);
            }
            break;
        };

        let close = after_open + close_rel;
        if let Some(inner) = template.get(after_open..close) {
            if let Some(nested_open_rel) = inner.find("{{") {
                let nested_open = after_open + nested_open_rel;
                if let Some(literal) = template.get(open..nested_open) {
                    output.push_str(literal);
                }
                pos = nested_open;
                continue;
            }

            let key = inner.trim();
            if let Some(value) = vars.get(key) {
                output.push_str(value);
            } else if let Some(raw_placeholder) = template.get(open..close + 2) {
                output.push_str(raw_placeholder);
            }
        }

        pos = close + 2;
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_usage_envelopes_for_claude_openai_and_generic() {
        let claude = parse_telemetry_line(
            r#"{"type":"usage","usage":{"input_tokens":120,"output_tokens":45}}"#,
        );
        assert_eq!(
            claude.token_usage,
            Some(TokenUsage {
                input_tokens: 120,
                output_tokens: 45,
            })
        );
        assert_eq!(claude.quota_status, None);
        assert_eq!(claude.result_json, None);

        let wrapped = parse_telemetry_line(r#"{"usage":{"input_tokens":10,"output_tokens":20}}"#);
        assert_eq!(
            wrapped.token_usage,
            Some(TokenUsage {
                input_tokens: 10,
                output_tokens: 20,
            })
        );
        assert_eq!(wrapped.result_json, None);

        let openai =
            parse_telemetry_line(r#"{"usage":{"prompt_tokens":300,"completion_tokens":75}}"#);
        assert_eq!(
            openai.token_usage,
            Some(TokenUsage {
                input_tokens: 300,
                output_tokens: 75,
            })
        );
        assert_eq!(openai.result_json, None);

        let flat = parse_telemetry_line(r#"{"input_tokens":7,"output_tokens":9}"#);
        assert_eq!(
            flat.token_usage,
            Some(TokenUsage {
                input_tokens: 7,
                output_tokens: 9,
            })
        );
        assert_eq!(flat.result_json, None);
    }

    #[test]
    fn parses_quota_warning_and_exhausted_json_and_text() {
        let warning_json = parse_telemetry_line(
            r#"{"type":"quota","status":"warning","message":"Approaching subscription quota"}"#,
        );
        assert_eq!(
            warning_json.quota_status,
            Some(QuotaStatus::Warning {
                message: "Approaching subscription quota".to_owned(),
            })
        );
        assert_eq!(warning_json.result_json, None);

        let exhausted_json = parse_telemetry_line(
            r#"{"type":"quota","status":"exhausted","provider":"fake-cli","reset_unix_ms":1799999999000}"#,
        );
        assert_eq!(
            exhausted_json.quota_status,
            Some(QuotaStatus::Exhausted {
                provider: "fake-cli".to_owned(),
                reset_unix_ms: Some(1_799_999_999_000),
            })
        );
        assert_eq!(exhausted_json.result_json, None);

        let http_429 = parse_telemetry_line("HTTP 429: subscription quota exhausted");
        assert_eq!(
            http_429.quota_status,
            Some(QuotaStatus::Exhausted {
                provider: "cli".to_owned(),
                reset_unix_ms: None,
            })
        );

        let rate_limit = parse_telemetry_line("ERROR: RATE_LIMIT_EXCEEDED for current tier");
        assert!(matches!(
            rate_limit.quota_status,
            Some(QuotaStatus::Exhausted { .. })
        ));

        let text_warning = parse_telemetry_line("Notice: you have consumed 80% of quota today");
        assert_eq!(
            text_warning.quota_status,
            Some(QuotaStatus::Warning {
                message: "Notice: you have consumed 80% of quota today".to_owned(),
            })
        );

        // Numeric substrings containing "429" inside larger numbers must not falsely trigger 429.
        let pid_line = parse_telemetry_line("spawned worker pid=14290 successfully");
        assert_eq!(pid_line.quota_status, None);
    }

    #[test]
    fn extracts_result_json_and_combined_usage_result() {
        let result = parse_telemetry_line(r#"{"tests_passed":true,"iteration":2}"#);
        assert_eq!(result.token_usage, None);
        assert_eq!(result.quota_status, None);
        assert_eq!(
            result.result_json,
            Some(json!({ "tests_passed": true, "iteration": 2 }))
        );

        let combined = parse_telemetry_line(
            r#"{"type":"result","ok":true,"usage":{"input_tokens":50,"output_tokens":25}}"#,
        );
        assert_eq!(
            combined.token_usage,
            Some(TokenUsage {
                input_tokens: 50,
                output_tokens: 25,
            })
        );
        assert_eq!(
            combined.result_json,
            Some(json!({
                "type": "result",
                "ok": true,
                "usage": { "input_tokens": 50, "output_tokens": 25 }
            }))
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

        assert_eq!(merge_quota_status(healthy.clone(), warning.clone()), warning);
        assert_eq!(merge_quota_status(warning.clone(), healthy.clone()), warning);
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
    fn renders_templates_in_single_pass() {
        let mut vars = BTreeMap::new();
        vars.insert("prompt".to_owned(), "Keep {{iteration}} literal".to_owned());
        vars.insert("iteration".to_owned(), "3".to_owned());
        vars.insert("node_id".to_owned(), "coder".to_owned());

        assert_eq!(
            render_template("run {{node_id}} iter={{iteration}}: {{prompt}}", &vars),
            "run coder iter=3: Keep {{iteration}} literal"
        );
        assert_eq!(
            render_template("keep {{unknown}} and {{{node_id}}}", &vars),
            "keep {{unknown}} and {coder}"
        );
    }
}

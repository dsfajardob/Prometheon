use std::collections::BTreeMap;

use flow_contracts::{QuotaStatus, TokenUsage};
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
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return ParsedLine::default();
    }

    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        return parse_json_object(map, trimmed);
    }

    ParsedLine {
        token_usage: None,
        quota_status: detect_quota_in_text(trimmed),
        result_json: None,
    }
}

fn parse_json_object(map: Map<String, Value>, raw_trimmed: &str) -> ParsedLine {
    let envelope_type = map.get("type").and_then(Value::as_str);

    match envelope_type {
        Some("usage") => ParsedLine {
            token_usage: extract_token_usage(&map),
            quota_status: None,
            result_json: None,
        },
        Some("quota") => ParsedLine {
            token_usage: None,
            quota_status: extract_quota_envelope(&map),
            result_json: None,
        },
        Some(_) | None => {
            let token_usage = extract_token_usage(&map);
            let pure_usage = token_usage.is_some() && is_pure_usage_object(&map);

            if pure_usage {
                return ParsedLine {
                    token_usage,
                    quota_status: None,
                    result_json: None,
                };
            }

            let is_error_envelope =
                envelope_type == Some("error") || map.contains_key("error");
            let quota_status = if is_error_envelope {
                detect_quota_in_text(raw_trimmed)
            } else {
                None
            };

            ParsedLine {
                token_usage,
                quota_status,
                result_json: Some(Value::Object(map)),
            }
        }
    }
}

fn extract_token_usage(map: &Map<String, Value>) -> Option<TokenUsage> {
    if let Some(usage_obj) = map.get("usage").and_then(Value::as_object)
        && let Some(usage) = extract_usage_fields(usage_obj)
    {
        return Some(usage);
    }

    if let Some(usage) = extract_usage_fields(map) {
        return Some(usage);
    }

    if let Some(message_obj) = map.get("message").and_then(Value::as_object)
        && let Some(usage_obj) = message_obj.get("usage").and_then(Value::as_object)
    {
        return extract_usage_fields(usage_obj);
    }

    None
}

fn extract_usage_fields(obj: &Map<String, Value>) -> Option<TokenUsage> {
    let input = obj
        .get("input_tokens")
        .or_else(|| obj.get("prompt_tokens"))
        .and_then(Value::as_u64);
    let output = obj
        .get("output_tokens")
        .or_else(|| obj.get("completion_tokens"))
        .and_then(Value::as_u64);

    if input.is_some() || output.is_some() {
        Some(TokenUsage {
            input_tokens: input.unwrap_or(0),
            output_tokens: output.unwrap_or(0),
        })
    } else {
        None
    }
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

fn detect_quota_in_text(trimmed: &str) -> Option<QuotaStatus> {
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

//! Answers to consultations: an agent that was consulted must say something. And what a
//! verdict says.

use flow_contracts::{FlowValue, OutputCheckResult};
use serde_json::Value;

use super::one;

/// Checks the answer a consulted agent gave. A blank answer is an error.
#[must_use]
pub fn check_consult_answer(answer: &str) -> OutputCheckResult {
    if answer.trim().is_empty() {
        one("The consulted agent gave an empty answer.", None)
    } else {
        OutputCheckResult::default()
    }
}

/// Whether a verdict approves: `Some(true)` approves, `Some(false)` rejects or sends back,
/// `None` cannot be read (and is no approval). Reads a bare word or boolean, or the
/// `verdict`, `approved` or `passed` field of an object.
#[must_use]
pub fn verdict_approval(value: &FlowValue) -> Option<bool> {
    match value {
        FlowValue::Text(s) => word_approval(s),
        FlowValue::Json(json) => json_approval(json),
        FlowValue::Skip | FlowValue::Asset(_) | FlowValue::Workspace(_) => None,
    }
}

/// Whether a node's answer approves, as a loop or router condition reads it (`approved`):
/// the answer `text` first (its leading word, or a JSON verdict when the whole text is
/// JSON), else a JSON `result` that is not a CLI's raw result envelope. `None` cannot be read.
#[must_use]
pub fn answer_approval(text: Option<&FlowValue>, result: Option<&FlowValue>) -> Option<bool> {
    let read = |value: &FlowValue| match value {
        FlowValue::Text(s) => serde_json::from_str::<Value>(s.trim())
            .map_or_else(|_| word_approval(s), |json| answer_json_approval(&json)),
        FlowValue::Json(json) => answer_json_approval(json),
        FlowValue::Skip | FlowValue::Asset(_) | FlowValue::Workspace(_) => None,
    };
    text.and_then(read).or_else(|| result.and_then(read))
}

/// Whether `json` is a CLI's raw result envelope (an object whose `type` is `result`) rather
/// than an answer.
#[must_use]
pub fn is_result_envelope(json: &Value) -> bool {
    json.get("type").and_then(Value::as_str) == Some("result")
}

fn answer_json_approval(json: &Value) -> Option<bool> {
    if is_result_envelope(json) {
        None
    } else {
        json_approval(json)
    }
}

fn json_approval(json: &Value) -> Option<bool> {
    match json {
        Value::Bool(b) => Some(*b),
        Value::String(s) => word_approval(s),
        Value::Object(map) => ["verdict", "approved", "passed"]
            .iter()
            .find_map(|k| map.get(*k).and_then(json_approval)),
        Value::Null | Value::Number(_) | Value::Array(_) => None,
    }
}

fn word_approval(text: &str) -> Option<bool> {
    let word: String = text
        .trim()
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .collect::<String>()
        .to_lowercase()
        .replace('-', "_");
    match word.as_str() {
        "approved" | "approve" | "accepted" | "accept" | "passed" | "pass" | "lgtm" | "yes"
        | "true" | "ok" => Some(true),
        "rejected" | "reject" | "failed" | "fail" | "changes_requested" | "send_back"
        | "sent_back" | "revise" | "no" | "false" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn verdict_approval_reads_words_booleans_and_fields() {
        let text = |s: &str| FlowValue::Text(s.to_owned());
        for (value, want) in [
            (text("Approved: looks good"), Some(true)),
            (text("rejected"), Some(false)),
            (text("Send-back, tests fail"), Some(false)),
            (text("Looks fine to me"), None),
            (FlowValue::Json(json!(true)), Some(true)),
            (FlowValue::Json(json!({"verdict": "rejected"})), Some(false)),
            (
                FlowValue::Json(json!({"passed": true, "reason": "ok"})),
                Some(true),
            ),
            (FlowValue::Json(json!({"score": 3})), None),
        ] {
            assert_eq!(verdict_approval(&value), want, "{value:?}");
        }
    }

    #[test]
    fn answer_approval_reads_the_text_first_and_never_an_envelope() {
        let text = |s: &str| Some(FlowValue::Text(s.to_owned()));
        let envelope = Some(FlowValue::Json(
            json!({"type": "result", "result": "approved", "is_error": false}),
        ));
        for (text_port, result_port, want) in [
            (text("approved\nAll 12 tests pass."), None, Some(true)),
            (text("Approved"), None, Some(true)),
            (text("rejected: the login test fails"), None, Some(false)),
            (text("**Approved**"), None, None),
            (text(""), None, None),
            (text(r#"{"verdict":"approved"}"#), None, Some(true)),
            (
                None,
                Some(FlowValue::Json(json!({"verdict": "approved"}))),
                Some(true),
            ),
            (text("approved"), envelope.clone(), Some(true)),
            (None, envelope.clone(), None),
            (
                text(&json!({"type": "result", "result": "approved"}).to_string()),
                None,
                None,
            ),
        ] {
            assert_eq!(
                answer_approval(text_port.as_ref(), result_port.as_ref()),
                want,
                "{text_port:?} / {result_port:?}"
            );
        }
    }
}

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

/// Whether a node's answer approves, as a loop or router condition and a session's verdict
/// check read it (`approved`): [`verdict_approval`] of [`answer_verdict`]. `None` cannot be read.
#[must_use]
pub fn answer_approval(text: Option<&FlowValue>, result: Option<&FlowValue>) -> Option<bool> {
    answer_verdict(text, result)
        .as_ref()
        .and_then(verdict_approval)
}

/// The part of a node's answer that holds its verdict: the answer `text` when it is not blank
/// (as JSON when the whole text is JSON), else a JSON `result`. A text that cannot be read is
/// still the answer: the `result` port, which in a loop can be another node's, is read only
/// when the text is blank. A CLI's raw result envelope is no answer unless it carries a
/// `verdict` field.
#[must_use]
pub fn answer_verdict(text: Option<&FlowValue>, result: Option<&FlowValue>) -> Option<FlowValue> {
    let answer = |value: &FlowValue| match value {
        FlowValue::Text(s) if s.trim().is_empty() => None,
        FlowValue::Text(s) => Some(match serde_json::from_str::<Value>(s.trim()) {
            Ok(json) if !is_bare_envelope(&json) => FlowValue::Json(json),
            Ok(_) | Err(_) => value.clone(),
        }),
        FlowValue::Json(json) if !is_bare_envelope(json) => Some(value.clone()),
        FlowValue::Json(_) | FlowValue::Skip | FlowValue::Asset(_) | FlowValue::Workspace(_) => {
            None
        }
    };
    text.and_then(answer).or_else(|| result.and_then(answer))
}

/// Whether `json` is a CLI's raw result envelope (an object whose `type` is `result`) rather
/// than an answer.
#[must_use]
pub fn is_result_envelope(json: &Value) -> bool {
    json.get("type").and_then(Value::as_str) == Some("result")
}

fn is_bare_envelope(json: &Value) -> bool {
    is_result_envelope(json) && json.get("verdict").is_none()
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

/// A verdict in words: the first line, trimmed, its closing punctuation removed and its case
/// ignored, is exactly one approval or rejection word or phrase. Anything else ("Ok, but the
/// tests fail") is no verdict.
fn word_approval(text: &str) -> Option<bool> {
    let line = text.trim().lines().next().unwrap_or_default();
    let line = line.trim_end_matches(['.', '!', '?', ',', ';', ':']).trim();
    let words: Vec<String> = (line.split(|c: char| c.is_whitespace() || c == '-'))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    match words.join("_").as_str() {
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
            (text("Approved: looks good"), None),
            (text("Ok, but the tests fail"), None),
            (text("rejected"), Some(false)),
            (text("Send back."), Some(false)),
            (text("  LGTM!\nShip it"), Some(true)),
            (text("Changes-requested"), Some(false)),
            (text("Send-back, tests fail"), None),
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
    fn answer_approval_reads_the_text_first_never_a_bare_envelope_nor_a_result_behind_text() {
        let text = |s: &str| Some(FlowValue::Text(s.to_owned()));
        let envelope = Some(FlowValue::Json(
            json!({"type": "result", "result": "approved", "is_error": false}),
        ));
        for (text_port, result_port, want) in [
            (text("approved\nAll 12 tests pass."), None, Some(true)),
            (text("Approved"), None, Some(true)),
            (text("rejected: the login test fails"), None, None),
            (text("rejected.\nThe login test fails"), None, Some(false)),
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
            (
                text("Looks fine"),
                Some(FlowValue::Json(json!({"verdict": "approved"}))),
                None,
            ),
            (
                text(" "),
                Some(FlowValue::Json(json!({"verdict": "approved"}))),
                Some(true),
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

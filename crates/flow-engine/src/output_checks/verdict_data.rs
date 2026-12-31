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

/// How an agent is asked to state a verdict in words, in a repair and in a step's prompt: the
/// rule [`verdict_approval`] reads, in one sentence.
pub const VERDICT_RULE: &str =
    "Answer with the verdict word first, e.g. `Approved` or `Rejected: <reason>`";

/// A verdict in words: the first line, with its markdown emphasis and a leading `#`, `>` or `-`
/// removed and its case ignored, starts with an approval or rejection word or phrase that is
/// alone or followed by `.`, `!`, `:`, ` -` or ` —` and then anything ("Approved: all good").
/// A weak word (ok, okay, yes, no, fine, sure) counts only alone on the line, at most with a
/// closing `.` or `!`. A comma after the word, or any other text, is no verdict ("Ok, but the
/// tests fail", "Approved, but…").
///
/// A CLI that writes a note before its answer keeps that note on the first line (Codex: "I'll
/// inspect the changes…", then "approved" on the next, FINDINGS #29). So when the first line
/// holds no verdict word at all, the first later line that starts with a strong word (approved,
/// accepted, lgtm, rejected, changes requested, send back, revise) is the verdict, read by the
/// same rule; a weak word or pass/fail on a later line is no verdict. A first line that starts
/// with a verdict word but does not read as one stays no verdict.
fn word_approval(text: &str) -> Option<bool> {
    let mut lines = text.trim().lines();
    match line_verdict(lines.next().unwrap_or_default()) {
        LineVerdict::Reads { approves, .. } => Some(approves),
        LineVerdict::Unclear { .. } => None,
        LineVerdict::Silent => lines.find_map(|line| match line_verdict(line) {
            LineVerdict::Reads {
                approves,
                strong: true,
            } => Some(Some(approves)),
            LineVerdict::Unclear { strong: true } => Some(None),
            LineVerdict::Reads { strong: false, .. }
            | LineVerdict::Unclear { strong: false }
            | LineVerdict::Silent => None,
        })?,
    }
}

/// What one line says as a verdict ([`word_approval`]).
enum LineVerdict {
    /// It reads as a verdict; `strong` when its word is not a weak word nor pass/fail/true/false.
    Reads { approves: bool, strong: bool },
    /// It starts with a verdict word but does not read as a verdict ("Approved, but…"); `strong`
    /// as for `Reads`.
    Unclear { strong: bool },
    /// It holds no verdict, nor a strong word at its start.
    Silent,
}

/// The words that start a strong verdict, as [`line_verdict`] joins a line's words.
const STRONG_VERDICT_WORDS: [&str; 11] = [
    "approved",
    "approve",
    "accepted",
    "accept",
    "lgtm",
    "rejected",
    "reject",
    "changes_requested",
    "send_back",
    "sent_back",
    "revise",
];

fn line_verdict(raw: &str) -> LineVerdict {
    let line = without_emphasis(raw.trim().trim_start_matches(['#', '>', '-', ' ', '\t']));
    let line = line.trim().to_lowercase();
    let end = [".", "!", ":", " -", " \u{2014}", ","]
        .iter()
        .filter_map(|t| line.find(t).map(|at| (at, *t)))
        .min_by_key(|(at, _)| *at);
    let (head, rest) = end.map_or((line.as_str(), ""), |(at, _)| line.split_at(at));
    let words: Vec<&str> = (head.split(|c: char| c.is_whitespace() || c == '-' || c == '_'))
        .filter(|w| !w.is_empty())
        .collect();
    let joined = words.join("_");
    let starts_strong = STRONG_VERDICT_WORDS.iter().any(|word| {
        joined
            .strip_prefix(word)
            .is_some_and(|after| after.is_empty() || after.starts_with('_'))
    });
    // (what the word says, whether it is a weak word)
    let (approves, weak) = match joined.as_str() {
        "approved" | "approve" | "accepted" | "accept" | "passed" | "pass" | "lgtm" | "true" => {
            (true, false)
        }
        "rejected" | "reject" | "failed" | "fail" | "changes_requested" | "send_back"
        | "sent_back" | "revise" | "false" => (false, false),
        "ok" | "okay" | "yes" | "fine" | "sure" => (true, true),
        "no" => (false, true),
        _ if starts_strong => return LineVerdict::Unclear { strong: true },
        _ => return LineVerdict::Silent,
    };
    let reads = if weak {
        matches!(rest, "" | "." | "!")
    } else {
        !rest.starts_with(',')
    };
    if reads {
        LineVerdict::Reads {
            approves,
            strong: starts_strong,
        }
    } else {
        LineVerdict::Unclear {
            strong: starts_strong,
        }
    }
}

/// `line` without markdown emphasis: every `*` and `~`, and each `_` not inside a word.
fn without_emphasis(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let inside = |at: usize| {
        let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
        at > 0 && word(chars.get(at - 1)) && word(chars.get(at + 1))
    };
    (chars.iter().enumerate())
        .filter(|(at, c)| !matches!(c, '*' | '~') && (**c != '_' || inside(*at)))
        .map(|(_, c)| *c)
        .collect()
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
            (text("APPROVED - looks good"), Some(true)),
            (text("Rejected: X"), Some(false)),
            (text("## **Approved** \u{2014} ship it"), Some(true)),
            (text("> __Changes requested__."), Some(false)),
            (text("- changes_requested"), Some(false)),
            (text("Ok, but the tests fail"), None),
            (text("Approved, but the tests fail"), None),
            (text("Ok: the tests fail"), None),
            (text("Okay."), Some(true)),
            (text("NO"), Some(false)),
            (text("Approved all good"), None),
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

    /// FINDINGS #29: Codex wrote a note before its verdict ("I'll inspect…" then "approved"),
    /// and a first-line-only reading never saw the approval, so the review loop ran all rounds.
    #[test]
    fn a_verdict_after_a_cli_note_is_read_but_a_hedged_or_weak_one_is_not() {
        for (text, want) in [
            (
                "I\u{2019}ll inspect the Git changes and check the HTML.\napproved\n\n### Evidence",
                Some(true),
            ),
            (
                "I'll check the diff.\n\n**Rejected**: the title is wrong",
                Some(false),
            ),
            ("Checking.\n- Changes requested.\nApproved", Some(false)),
            // The note's verdict word decides, not a later one.
            ("Approved, but the tests fail.\nApproved", None),
            ("Rejected the old title.\nApproved", None),
            // A later line that does not read as a verdict ends the search.
            ("Checking.\nApproved, but the tests fail.\nApproved", None),
            // On a later line a weak word, pass/fail or a table cell is no verdict.
            ("Checking.\nOk.", None),
            ("Checking.\nNo.", None),
            ("Checking.\nPassed", None),
            ("Checking.\n| Approved | yes |", None),
            ("Looks fine to me.\nThe tests pass.", None),
        ] {
            assert_eq!(word_approval(text), want, "{text:?}");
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
            (text("rejected: the login test fails"), None, Some(false)),
            (text("rejected.\nThe login test fails"), None, Some(false)),
            (text("**Approved**"), None, Some(true)),
            (text(""), None, None),
            (text(r#"{"verdict":"approved"}"#), None, Some(true)),
            (
                None,
                Some(FlowValue::Json(json!({"verdict": "approved"}))),
                Some(true),
            ),
            (text("approved"), envelope.clone(), Some(true)),
            (None, envelope, None),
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

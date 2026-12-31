//! Turns what is known when work fails into one [`FailureInfo`]: pure, over the error text the
//! engine or the session gave, the quota state the CLI's stream reported and the last lines of
//! the run's log (the CLI's own stream plus the runner's `[harness]` lines).
//!
//! The kind is the first that matches, in order: a used-up quota, a CLI that could not start, a
//! stop, a refused sign-in, a rate limit, a provider that did not answer, a time limit, a tool
//! that failed, work not put on its branch, a conflict, another Git refusal, a CLI stopped by a
//! permission it could not ask for (a CLI exit, though its log says "no output"), a missing
//! output, an output that failed its check, any CLI exit, and else a problem inside the app. The CLI's
//! own error message, when its log holds one, is the summary: it says more than the engine's
//! "exited with status 1". Every text kept is masked of secrets and clipped.

use flow_contracts::{
    FAILURE_DETAIL_MAX_CHARS, FAILURE_LOG_TAIL_LINES, FAILURE_SUMMARY_MAX_CHARS, FailureInfo,
    FailureKind, QuotaStatus, Session, SessionTurn, TurnId, TurnStatus,
};
use serde_json::Value;

use crate::secret_mask::mask_secrets;

/// What is known about one failure.
#[derive(Clone, Copy, Debug, Default)]
pub struct FailureSignals<'a> {
    /// The error text the engine, the runner or the session gave.
    pub error: Option<&'a str>,
    /// The quota state the CLI's stream reported, when a run failed.
    pub quota: Option<&'a QuotaStatus>,
    /// The run log's last lines, oldest first, as written.
    pub log_tail: &'a [String],
    /// When it failed.
    pub at_utc_ms: i64,
}

/// The longest line kept in `FailureInfo::log_tail`, in characters.
const TAIL_LINE_MAX_CHARS: usize = 300;

/// Prefixes the engine puts before a node's own words; the screen does not need them.
const ENGINE_PREFIXES: [&str; 5] = [
    "flow execution failed: ",
    "harness execution failed: ",
    "node execution failed: ",
    "Interrupted: ",
    "invalid input: ",
];

/// The failure that `signals` describe. `run_id`, `node_id` and `agent_name` stay unset: the
/// caller knows them.
#[must_use]
pub fn classify_failure(signals: &FailureSignals<'_>) -> FailureInfo {
    let error = signals.error.map(str::trim).filter(|e| !e.is_empty());
    let cli_message = cli_error_message(signals.log_tail);
    let exit_code = error.and_then(exit_code_in);
    let mut hay = String::new();
    for part in [error, cli_message.as_deref()].into_iter().flatten() {
        hay.push_str(&part.to_lowercase());
        hay.push('\n');
    }
    for line in signals.log_tail.iter().rev().take(6) {
        let line = line.trim_start();
        if !line.starts_with('{') && !line.starts_with("[harness]") {
            hay.push_str(&line.to_lowercase());
            hay.push('\n');
        }
    }
    let quota_reset = match signals.quota {
        Some(QuotaStatus::Exhausted { reset_unix_ms, .. }) => Some(*reset_unix_ms),
        Some(QuotaStatus::Healthy | QuotaStatus::Warning { .. }) | None => None,
    };
    let kind = quota_reset.map_or_else(
        || kind_from_text(&hay, exit_code),
        |_| FailureKind::RateLimit,
    );
    let reset_at_utc_ms = quota_reset
        .flatten()
        .and_then(|ms| i64::try_from(ms).ok())
        .or_else(|| {
            (kind == FailureKind::RateLimit)
                .then(|| reset_in_text(&hay))
                .flatten()
        });
    let hint = hint_for(kind, &hay, error);
    // A CLI that refused (a sign-in, a limit, its provider, a tool) said so in its last plain line.
    let refused = matches!(
        kind,
        FailureKind::CliAuth
            | FailureKind::RateLimit
            | FailureKind::ProviderUnavailable
            | FailureKind::ToolError
    );
    let cli_message =
        cli_message.or_else(|| refused.then(|| last_plain_line(signals.log_tail)).flatten());
    let summary = match (cli_message.as_deref(), kind, exit_code, hint.as_deref()) {
        (Some(said), ..) => first_line(strip_engine_prefix(said)),
        (None, FailureKind::CliExit, Some(code), _) => {
            format!("The CLI stopped with exit status {code}.")
        }
        (None, FailureKind::CliNotFound, _, Some(program)) => {
            format!("The program '{program}' could not be started.")
        }
        (None, FailureKind::ToolError, _, Some(TOOL_BRIDGE)) => {
            format!("The app's tool bridge ({TOOL_BRIDGE}) did not start for the agent.")
        }
        (None, ..) => error.map_or_else(
            || fallback_summary(kind),
            |e| first_line(strip_engine_prefix(e)),
        ),
    };
    let detail = [error, cli_message.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
    let detail = (!detail.is_empty() && detail.trim() != summary.trim())
        .then(|| clip(&mask_secrets(&detail), FAILURE_DETAIL_MAX_CHARS));
    let tail = readable_tail(signals.log_tail);
    FailureInfo {
        kind,
        summary: clip(&mask_secrets(&summary), FAILURE_SUMMARY_MAX_CHARS),
        detail,
        exit_code,
        log_tail: (!tail.is_empty()).then_some(tail),
        retryable: kind.retryable(),
        hint,
        reset_at_utc_ms,
        run_id: None,
        node_id: None,
        agent_name: None,
        keeps_files: None,
        at_utc_ms: signals.at_utc_ms,
    }
}

/// The program of the app's tool bridge (`flow_harnesses::tool_transport::HELPER_NAME`): a
/// `tool_error` that names the app's own MCP server carries it as its hint, which the daemon
/// turns into the place it looks for it, the folder of its own program (FINDINGS #18).
pub const TOOL_BRIDGE: &str = "prometheon-tool";

/// The app's own MCP server (`flow_harnesses::tool_transport::MCP_SERVER_NAME`) as the CLIs
/// quote it when it does not attach.
const APP_SERVER_QUOTED: [&str; 3] = ["'prometheon'", "`prometheon`", "\"prometheon\""];

/// Activity lines that say a turn waits, not why it failed.
const WAITING_PREFIX: &str = "On hold:";

/// Why a turn that is `Failed` failed: its recorded failure, else one derived from its last
/// activity line that is not a hold note (a turn that failed before failures were recorded).
/// `None` for a turn that is not `Failed`.
#[must_use]
pub fn failure_of_turn(turn: &SessionTurn) -> Option<FailureInfo> {
    if turn.status != TurnStatus::Failed {
        return None;
    }
    Some(
        turn.failure
            .clone()
            .unwrap_or_else(|| failure_from_activity(turn)),
    )
}

/// Whether a turn's activity says anything besides hold notes.
#[must_use]
pub fn said_anything(turn: &SessionTurn) -> bool {
    (turn.activity.iter()).any(|a| !a.text.trim_start().starts_with(WAITING_PREFIX))
}

/// The failure its activity tells of a failed turn that recorded none.
#[must_use]
pub fn failure_from_activity(turn: &SessionTurn) -> FailureInfo {
    let said =
        (turn.activity.iter().rev()).find(|a| !a.text.trim_start().starts_with(WAITING_PREFIX));
    let at = said
        .map(|a| a.timestamp_utc_ms)
        .or(turn.ended_at_utc_ms)
        .unwrap_or_default();
    classify_failure(&FailureSignals {
        error: said.map(|a| a.text.as_str()),
        at_utc_ms: at,
        ..FailureSignals::default()
    })
}

/// The first failed turn of `session` in step order, with why it failed.
#[must_use]
pub fn failure_of_session(session: &Session) -> Option<(TurnId, FailureInfo)> {
    let mut failed: Vec<&SessionTurn> = (session.turns.iter())
        .filter(|t| t.status == TurnStatus::Failed)
        .collect();
    failed.sort_by_key(|t| (t.round, t.order_index));
    let turn = failed.first()?;
    Some((turn.id.clone(), failure_of_turn(turn)?))
}

/// The kind the words in `hay` (lower case) point to.
fn kind_from_text(hay: &str, exit_code: Option<i32>) -> FailureKind {
    let has = |words: &[&str]| {
        words.iter().any(|w| {
            if w.bytes().all(|b| b.is_ascii_digit()) {
                has_code(hay, w)
            } else {
                hay.contains(w)
            }
        })
    };
    if has(&["failed to spawn harness binary", "command not found"])
        && has(&["not found", "no such file", "os error 2"])
    {
        FailureKind::CliNotFound
    } else if has(&[
        "execution cancelled",
        "was cancelled",
        "cut by stop now",
        "paused before the step finished",
        "stopped: ",
        "the daemon stopped",
    ]) || hay.starts_with("cancelled")
    {
        FailureKind::Cancelled
    } else if has(&[
        "invalid api key",
        "/login",
        "not logged in",
        "authentication_error",
        "authentication failed",
        "unauthorized",
        "401",
        "please log in",
        "sign in again",
        "oauth token",
        "credentials",
    ]) {
        FailureKind::CliAuth
    } else if has(&[
        "429",
        "rate limit",
        "rate_limit",
        "usage limit",
        "quota",
        "too many requests",
        "limit reached",
        "hit your limit",
    ]) {
        FailureKind::RateLimit
    } else if has(&[
        "529",
        "overloaded",
        "503",
        "502",
        "service unavailable",
        "econnrefused",
        "econnreset",
        "enotfound",
        "connection error",
        "network error",
        "api error: 5",
    ]) {
        FailureKind::ProviderUnavailable
    } else if has(&[
        "timed out",
        "timeout",
        "time limit",
        "deadline exceeded",
        // The guard stopped a CLI that printed nothing for too long.
        "printed nothing for",
        "stayed silent for too long",
    ]) {
        FailureKind::Timeout
    } else if has(&[
        "tool_server_unreachable",
        "local_server_unreachable",
        "plugin server",
        "mcp server",
        "tool server",
    ]) {
        FailureKind::ToolError
    } else if has(&["does not follow", "was not put on", "could not be put on"]) {
        FailureKind::IntegrationRefused
    } else if has(&["conflict"]) {
        FailureKind::MergeConflict
    } else if has(&[
        "git operation failed",
        "git hook",
        "git signing",
        "could not be merged",
    ]) {
        FailureKind::GitError
    } else if has(&["not allowed to use", "auto-denied"]) {
        // A run in the background that needed a permission stopped before its work was done.
        FailureKind::CliExit
    } else if has(&[
        "is missing",
        "was provided",
        "were provided",
        "nothing was delivered",
        "no output",
        "did not hand",
        "no git evidence",
        "made no commit",
        "no non-empty text",
        "missing from evidence",
        "no data value",
        "no verdict value",
        "no produced asset",
        "gave an empty answer",
    ]) {
        FailureKind::OutputMissing
    } else if has(&[
        "contract mismatch",
        "does not meet",
        "must be a",
        "must carry",
        "must not be empty",
        "check of your output failed",
        "checker rejected",
        "uncommitted changes",
        "changed outside the paths",
        "check command",
        "clean-code pattern",
        "not a file inside",
        "lack size evidence",
        "lack mime",
        "no asset matches",
        "duplicate card",
        "unknown card dependency",
        "card cycle",
        "no owner route",
        "is empty",
    ]) {
        FailureKind::OutputInvalid
    } else if exit_code.is_some() || has(&["exited with", "the cli reported an error"]) {
        FailureKind::CliExit
    } else {
        FailureKind::Internal
    }
}

/// Whether `code` (an HTTP status) stands in `hay` as a number of its own, not inside a longer
/// one (a token count).
fn has_code(hay: &str, code: &str) -> bool {
    hay.match_indices(code).any(|(at, _)| {
        let before = hay.get(..at).and_then(|b| b.chars().next_back());
        let after = hay
            .get(at.saturating_add(code.len())..)
            .and_then(|a| a.chars().next());
        !before.is_some_and(|c| c.is_ascii_digit()) && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

/// The CLI's own error message, newest first: the runner's note on an error result that exited
/// 0, an error result or error event of the CLI's stream (Claude's `result` with `is_error`,
/// Codex's and OpenCode's `error` events), else the last plain line that names an error.
fn cli_error_message(tail: &[String]) -> Option<String> {
    const NOTE: &str = "[harness] the CLI reported an error and exited 0: ";
    for line in tail.iter().rev() {
        let line = line.trim();
        if let Some(message) = line.strip_prefix(NOTE) {
            return Some(message.to_owned());
        }
        if line.starts_with('{') {
            if let Ok(value) = serde_json::from_str::<Value>(line)
                && let Some(message) = stream_error(&value)
            {
                return Some(message);
            }
            continue;
        }
        if line.starts_with("[harness]") {
            continue;
        }
        let lower = line.to_lowercase();
        if lower.contains("error") || lower.contains("http 4") || lower.contains("http 5") {
            return Some(line.to_owned());
        }
    }
    None
}

/// The last line of `tail` that is the CLI's own plain words (no stream event, no harness note).
fn last_plain_line(tail: &[String]) -> Option<String> {
    tail.iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| !line.is_empty() && !line.starts_with('{') && !line.starts_with("[harness]"))
        .map(str::to_owned)
}

/// The message of one stream event that reports an error, if it is one.
fn stream_error(value: &Value) -> Option<String> {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let text = |v: Option<&Value>| {
        v.and_then(|v| v.as_str().map(str::to_owned).or_else(|| text_of(v)))
            .filter(|t| !t.trim().is_empty())
    };
    match kind {
        "result" if value.get("is_error").and_then(Value::as_bool) == Some(true) => {
            text(value.get("result")).or_else(|| text(value.get("subtype")))
        }
        "error" | "turn.failed" | "session.error" => text(value.get("message"))
            .or_else(|| text(value.get("error")))
            .or_else(|| Some(kind.to_owned())),
        _ => None,
    }
}

/// The message inside an error object (`{"message": …}`, `{"error": {"message": …}}`).
fn text_of(value: &Value) -> Option<String> {
    let message = value
        .get("message")
        .or_else(|| value.get("data")?.get("message"));
    match message {
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => text_of(other),
        None => value.get("error").and_then(text_of),
    }
}

/// The exit status in an engine error ("… exited with status 1").
fn exit_code_in(error: &str) -> Option<i32> {
    let (_, after) = error.split_once("exited with status ")?;
    let digits: String = after
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    digits.parse().ok()
}

/// A reset time a CLI wrote after its usage-limit message (`…limit reached|1767225600`), in
/// seconds or milliseconds since the epoch.
fn reset_in_text(hay: &str) -> Option<i64> {
    let (_, after) = hay.split_once("limit reached|")?;
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    let n: i64 = digits.parse().ok()?;
    Some(if n < 100_000_000_000 {
        n.saturating_mul(1000)
    } else {
        n
    })
}

/// What the catalog's next step needs to name: the program not found, the branch to resolve.
fn hint_for(kind: FailureKind, hay: &str, error: Option<&str>) -> Option<String> {
    match kind {
        FailureKind::CliNotFound => {
            let (_, after) = error?.split_once("binary '")?;
            // The program's name, not where the app looked for it (that stays in the detail).
            let (path, _) = after.split_once('\'')?;
            path.rsplit(['/', '\\']).next().map(str::to_owned)
        }
        // The app's own tool bridge did not attach: named so the person knows what is missing.
        FailureKind::ToolError => (hay.contains("mcp")
            && APP_SERVER_QUOTED.iter().any(|name| hay.contains(name)))
        .then(|| TOOL_BRIDGE.to_owned()),
        FailureKind::IntegrationRefused | FailureKind::MergeConflict | FailureKind::GitError => hay
            .split(|c: char| c.is_whitespace() || c == ',' || c == '\'' || c == '"')
            .find(|w| w.starts_with("prometheon/"))
            .map(|w| w.trim_end_matches(['.', ':', ';']).to_owned()),
        FailureKind::CliExit
        | FailureKind::CliAuth
        | FailureKind::RateLimit
        | FailureKind::ProviderUnavailable
        | FailureKind::Timeout
        | FailureKind::Cancelled
        | FailureKind::OutputMissing
        | FailureKind::OutputInvalid
        | FailureKind::Internal => None,
    }
}

/// A summary when nothing was said: the kind's own words.
fn fallback_summary(kind: FailureKind) -> String {
    match kind {
        FailureKind::RateLimit => "The CLI's plan limit is used up for now.",
        FailureKind::Cancelled => "The work was stopped.",
        FailureKind::CliExit
        | FailureKind::CliNotFound
        | FailureKind::CliAuth
        | FailureKind::ProviderUnavailable
        | FailureKind::Timeout
        | FailureKind::IntegrationRefused
        | FailureKind::MergeConflict
        | FailureKind::GitError
        | FailureKind::OutputMissing
        | FailureKind::OutputInvalid
        | FailureKind::ToolError
        | FailureKind::Internal => "The step's run did not succeed.",
    }
    .to_owned()
}

fn strip_engine_prefix(text: &str) -> &str {
    let mut text = text.trim();
    loop {
        let before = text;
        for prefix in ENGINE_PREFIXES {
            text = text.strip_prefix(prefix).unwrap_or(text);
        }
        if text == before {
            return text;
        }
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// `text` cut to `max` characters, an ellipsis marking the cut.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The log's last lines as a person reads them: plain lines as written, stream events as their
/// text (an event with nothing to read is left out), each masked and clipped.
fn readable_tail(tail: &[String]) -> Vec<String> {
    let readable = tail.iter().filter_map(|line| {
        let line = line.trim_end();
        if line.trim().is_empty() {
            return None;
        }
        if !line.trim_start().starts_with('{') {
            return Some(line.to_owned());
        }
        let value: Value = serde_json::from_str(line).ok()?;
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("event");
        let said = stream_error(&value)
            .or_else(|| {
                value
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| assistant_text(&value))?;
        Some(format!("{kind}: {said}"))
    });
    let kept: Vec<String> = readable.collect();
    let from = kept.len().saturating_sub(FAILURE_LOG_TAIL_LINES);
    kept.get(from..)
        .unwrap_or_default()
        .iter()
        .map(|l| clip(&mask_secrets(l), TAIL_LINE_MAX_CHARS))
        .collect()
}

/// The text an assistant message of a Claude stream says.
fn assistant_text(value: &Value) -> Option<String> {
    let content = value.get("message")?.get("content")?.as_array()?;
    let text: Vec<&str> = content
        .iter()
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect();
    (!text.is_empty()).then(|| text.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(error: &str, tail: &[&str], quota: Option<&QuotaStatus>) -> FailureInfo {
        let tail: Vec<String> = tail.iter().map(|l| (*l).to_owned()).collect();
        classify_failure(&FailureSignals {
            error: Some(error),
            quota,
            log_tail: &tail,
            at_utc_ms: 7,
        })
    }

    #[test]
    fn an_exit_with_the_clis_own_error_result_says_the_clis_words() {
        let result = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"The model refused the edit"}"#;
        let info = classify(
            "flow execution failed: harness node agent-build exited with status 1",
            &["plain progress", result],
            None,
        );
        assert_eq!(info.kind, FailureKind::CliExit);
        assert_eq!(info.exit_code, Some(1));
        assert_eq!(info.summary, "The model refused the edit");
        assert!(
            info.detail
                .as_deref()
                .is_some_and(|d| d.contains("status 1"))
        );
        assert!(info.retryable);
        let tail = info.log_tail.unwrap_or_default();
        assert_eq!(
            tail.last().map(String::as_str),
            Some("result: The model refused the edit")
        );
    }

    #[test]
    fn a_silence_stop_is_a_timeout_in_its_own_words() {
        let said = "Claude Code printed nothing for 10 minutes, so it was stopped.";
        for error in [
            format!("flow execution failed: harness execution failed: {said}"),
            "harness execution failed: It stayed silent for too long.".to_owned(),
        ] {
            let info = classify(&error, &[], None);
            assert_eq!(info.kind, FailureKind::Timeout, "{error}");
        }
        let info = classify(&format!("harness execution failed: {said}"), &[], None);
        assert_eq!(info.summary, said);
    }

    #[test]
    fn each_known_cause_gets_its_kind() {
        let cases: [(&str, &[&str], FailureKind); 16] = [
            (
                "harness execution failed: failed to spawn harness binary 'claude': No such file or directory (os error 2)",
                &[],
                FailureKind::CliNotFound,
            ),
            (
                "harness node a exited with status 1",
                &[
                    r#"{"type":"result","is_error":true,"result":"Invalid API key · Please run /login"}"#,
                ],
                FailureKind::CliAuth,
            ),
            (
                "harness node a exited with status 1",
                &["HTTP 429: subscription quota exhausted"],
                FailureKind::RateLimit,
            ),
            (
                "harness node a exited with status 1",
                &[r#"{"type":"error","message":"API Error: 529 Overloaded"}"#],
                FailureKind::ProviderUnavailable,
            ),
            ("the run timed out after 600 s", &[], FailureKind::Timeout),
            (
                "Cut by stop now; it runs again when the session resumes",
                &[],
                FailureKind::Cancelled,
            ),
            (
                "The run's work does not follow prometheon/session-adb7a3bd, so it was not put on it",
                &[],
                FailureKind::IntegrationRefused,
            ),
            (
                "The run started from 1a2b3c4 and prometheon/session-t moved on to 5d6e7f8 meanwhile \
                 (2 commits); both changed a.txt, so the run's work (9a8b7c6) was not put on \
                 prometheon/session-t. Retry the step to run it again from prometheon/session-t's \
                 latest work",
                &[],
                FailureKind::IntegrationRefused,
            ),
            (
                "The run's work (9a8b7c6) shares no history with prometheon/session-t (5d6e7f8), \
                 so it was not put on it; retry the step to run it again from prometheon/session-t",
                &[],
                FailureKind::IntegrationRefused,
            ),
            (
                "the work of a and b conflicts",
                &[],
                FailureKind::MergeConflict,
            ),
            (
                "The run's work could not be merged into prometheon/session-t: CONFLICT (content): \
                 Merge conflict in a.txt",
                &[],
                FailureKind::MergeConflict,
            ),
            (
                "The run's work could not be merged into prometheon/session-t: fatal: bad object",
                &[],
                FailureKind::GitError,
            ),
            (
                "No cards were provided in the output evidence.",
                &[],
                FailureKind::OutputMissing,
            ),
            (
                "Contract mismatch: expected Text, got Data.",
                &[],
                FailureKind::OutputInvalid,
            ),
            (
                "Uncommitted changes are left in the working folder.",
                &[],
                FailureKind::OutputInvalid,
            ),
            ("The agent made no commit.", &[], FailureKind::OutputMissing),
        ];
        for (error, tail, want) in cases {
            assert_eq!(classify(error, tail, None).kind, want, "{error}");
        }
        assert_eq!(
            classify("something odd", &[], None).kind,
            FailureKind::Internal
        );
    }

    /// FINDINGS #27: agy's own line says "no output", but the run stopped on a permission it
    /// could not ask for: a CLI exit that names the refused tool, not a missing output.
    #[test]
    fn a_cli_stopped_by_a_refused_permission_says_which() {
        let info = classify(
            "flow execution failed: harness node worker exited with status 1",
            &[
                "agy: no output produced — a tool required the \"read_file\" permission that \
                 headless mode cannot prompt for, so it was auto-denied.",
                "[harness] the CLI reported an error and exited 0: Antigravity stopped without an \
                 answer: it was not allowed to use read_file, and a run in the background cannot \
                 ask you to allow it.",
            ],
            None,
        );
        assert_eq!(info.kind, FailureKind::CliExit);
        assert_eq!(
            info.summary,
            "Antigravity stopped without an answer: it was not allowed to use read_file, and a \
             run in the background cannot ask you to allow it."
        );
    }

    #[test]
    fn a_used_up_quota_is_a_rate_limit_with_its_reset_and_hints_name_what_to_fix() {
        let quota = QuotaStatus::Exhausted {
            provider: "claude".to_owned(),
            reset_unix_ms: Some(1_799_999_999_000),
        };
        let info = classify("harness node a exited with status 1", &[], Some(&quota));
        assert_eq!(info.kind, FailureKind::RateLimit);
        assert_eq!(info.reset_at_utc_ms, Some(1_799_999_999_000));
        let refused = classify(
            "The run's work does not follow prometheon/session-adb7a3bd, so it was not put on it",
            &[],
            None,
        );
        assert_eq!(refused.hint.as_deref(), Some("prometheon/session-adb7a3bd"));
        assert!(refused.detail.is_none(), "the summary already says it all");
        let missing = classify(
            "harness execution failed: failed to spawn harness binary 'codex': not found, and this run is given no PATH to look it up in",
            &[],
            None,
        );
        assert_eq!(missing.hint.as_deref(), Some("codex"));
        assert!(!missing.retryable);
        let away = classify(
            "harness execution failed: failed to spawn harness binary '/work/bin/pi': No such file or directory",
            &[],
            None,
        );
        assert_eq!(away.hint.as_deref(), Some("pi"));
        assert_eq!(away.summary, "The program 'pi' could not be started.");
        // A CLI that refused says why in its own last plain line.
        let login = classify(
            "harness node a exited with status 1",
            &["Invalid API key · Please run /login"],
            None,
        );
        assert_eq!(login.kind, FailureKind::CliAuth);
        let bridge = classify(
            "harness execution failed: tool_server_unreachable: MCP server 'prometheon' failed to attach",
            &[],
            None,
        );
        assert_eq!(bridge.kind, FailureKind::ToolError);
        assert_eq!(bridge.hint.as_deref(), Some(TOOL_BRIDGE));
        // #18: what happened in plain words, not the engine's class name.
        assert_eq!(
            bridge.summary,
            "The app's tool bridge (prometheon-tool) did not start for the agent."
        );
        // However the CLI quotes the app's server, the bridge is named; another server is not.
        let codex = classify(
            "tool_server_unreachable: MCP client for `prometheon` failed to start",
            &[],
            None,
        );
        assert_eq!(codex.hint.as_deref(), Some(TOOL_BRIDGE));
        let other = classify(
            "tool_server_unreachable: MCP server 'figma' failed to attach",
            &[],
            None,
        );
        assert_eq!((other.kind, other.hint), (FailureKind::ToolError, None));
        assert_eq!(login.summary, "Invalid API key · Please run /login");
        let limit = classify("x", &["Claude AI usage limit reached|1767225600"], None);
        assert_eq!(limit.kind, FailureKind::RateLimit);
        assert_eq!(limit.reset_at_utc_ms, Some(1_767_225_600_000));
    }

    #[test]
    fn numbers_inside_token_counts_are_not_status_codes() {
        let tail =
            [r#"[harness] telemetry {"partial":{"input_tokens":21401,"output_tokens":4290}}"#];
        let info = classify("harness node a exited with status 1", &tail, None);
        assert_eq!(info.kind, FailureKind::CliExit);
        assert_eq!(info.summary, "The CLI stopped with exit status 1.");
        assert!(info.detail.is_some_and(|d| d.contains("harness node a")));
    }

    #[test]
    fn kept_text_is_masked_and_clipped() {
        let secret = format!("sk-ant-api03-{}", "a".repeat(40));
        let long = format!("{secret} {}", "x".repeat(400));
        let info = classify(&long, &[], None);
        assert!(!info.summary.contains(&secret));
        assert!(info.summary.chars().count() <= FAILURE_SUMMARY_MAX_CHARS);
    }
}

//! Live activity contracts (FTR-LIVE, spec v4 §3): what a run looks like while it runs.
//!
//! Three parties share these types:
//! - A harness class (`CliHarnessBackend`) reports by returning [`HarnessStreamEvent`]s from
//!   `parse_stream_line`. [`LiveWorkerState::after`] and [`live_last_action`] are the one
//!   reading of those events, for the adapter and the daemon alike.
//! - The adapter that runs the CLI adds what no stream line carries (the token counts of a
//!   session record, the totals of a run that was cut) as [`HarnessTelemetryNote`] lines on its
//!   log channel.
//! - The daemon folds both into an [`InvocationProgressEvent`] and sends it as the ephemeral
//!   frame `EphemeralPayload::Progress` (the spec's `invocation.progress`).
//!
//! Nothing here is stored. A progress frame is never written to the events table or to a file.
//! What a run ends with stays on its invocation record in the workspace store
//! (`<workspace>/.prometheon/store.db`): the usage rows and `incomplete_metrics`.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::harness::HarnessStreamEvent;
use crate::{AgentId, CardId, NodeId, QuotaStatus, TokenUsage, TurnId};

/// The shortest time between two progress frames of one invocation, in milliseconds: at most
/// two a second. The daemon sends the first frame at once, then holds every later change until
/// this long after the frame before it, and sends only the newest picture.
pub const INVOCATION_PROGRESS_MIN_INTERVAL_MS: u64 = 500;

/// How many of the latest tool calls one progress frame carries.
pub const LIVE_TOOL_CALL_WINDOW: usize = 8;

/// The longest `last_action` or tool call summary of a frame, in characters.
pub const LIVE_LINE_MAX_CHARS: usize = 160;

/// The name of the progress tool on the agent tool transport (the helper's `task.progress`).
/// Its arguments are [`TaskProgressToolArgs`]. It is not an `AgentToolName`: it needs no grant,
/// leaves no tool call row and no stored event, and only describes the caller's own invocation.
pub const TASK_PROGRESS_TOOL_NAME: &str = "task_progress";

/// Start of a log line that carries a [`HarnessTelemetryNote`]. Only a line of the adapter's
/// own stream (`LogStream::System`) is read as one, so a CLI cannot forge it in its output.
pub const HARNESS_TELEMETRY_LINE_PREFIX: &str = "[harness] telemetry ";

/// What a running worker is doing, in a word. Written by the daemon, one per progress frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveWorkerState {
    /// The process is up and has shown nothing yet.
    Starting,
    /// Reasoning, or reading the result of a tool.
    Thinking,
    /// Text of its answer is coming.
    Writing,
    /// A tool of the CLI or of the app is running. `tool_name` is the name the CLI gives it.
    ToolCall { tool_name: String },
    /// It asked another agent or the user and the answer is not there yet. Set by the daemon
    /// while an `ask_agent` or `ask_user` call of this invocation is open.
    WaitingAnswer,
    /// The CLI's plan window is used up and the run waits for it to reset.
    WaitingPlan,
    /// It gave its final answer and the app is checking it against the output contract.
    CheckingOutput,
    /// The loop guard found it stuck. Set by the daemon only, never by a CLI or a program.
    Stuck,
}

impl LiveWorkerState {
    /// The state a worker is in right after `event`. `None`: the event changes nothing.
    /// [`Self::Starting`], [`Self::WaitingAnswer`] and [`Self::Stuck`] never come from a stream.
    #[must_use]
    pub fn after(event: &HarnessStreamEvent) -> Option<Self> {
        match event {
            HarnessStreamEvent::Reasoning { .. }
            | HarnessStreamEvent::ReasoningDelta { .. }
            | HarnessStreamEvent::ToolResult { .. } => Some(Self::Thinking),
            HarnessStreamEvent::Text { .. } | HarnessStreamEvent::TextDelta { .. } => {
                Some(Self::Writing)
            }
            HarnessStreamEvent::ToolCall { name, .. } => Some(Self::ToolCall {
                tool_name: name.clone(),
            }),
            HarnessStreamEvent::LimitHit { .. } => Some(Self::WaitingPlan),
            HarnessStreamEvent::Quota { status } => match status {
                QuotaStatus::Exhausted { .. } => Some(Self::WaitingPlan),
                QuotaStatus::Healthy | QuotaStatus::Warning { .. } => None,
            },
            HarnessStreamEvent::Result { .. } | HarnessStreamEvent::Final { .. } => {
                Some(Self::CheckingOutput)
            }
            HarnessStreamEvent::LogLine { .. }
            | HarnessStreamEvent::MessageEnded
            | HarnessStreamEvent::Usage { .. }
            | HarnessStreamEvent::Asset { .. }
            | HarnessStreamEvent::Conversation { .. }
            | HarnessStreamEvent::SessionStarted { .. }
            | HarnessStreamEvent::PlanWindow { .. }
            | HarnessStreamEvent::Error { .. }
            | HarnessStreamEvent::Unknown { .. }
            | HarnessStreamEvent::UnknownEvent { .. } => None,
        }
    }
}

/// The last action a stream event stands for, in one line: a tool call reads as its name and
/// the class's own summary (`Read docs/architecture.md`). `None` for every other event. The
/// line is text of the CLI's own output: whatever is done to a log line of the run before it
/// leaves the daemon is done to this line too.
#[must_use]
pub fn live_last_action(event: &HarnessStreamEvent) -> Option<String> {
    if let HarnessStreamEvent::ToolCall { name, summary, .. } = event {
        Some(live_line(&format!("{name} {summary}")))
    } else {
        None
    }
}

/// `text` as one line: runs of white space become one space and the line ends after
/// [`LIVE_LINE_MAX_CHARS`] characters.
#[must_use]
pub fn live_line(text: &str) -> String {
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if let Some((cut, _)) = line.char_indices().nth(LIVE_LINE_MAX_CHARS) {
        line.truncate(cut);
    }
    line
}

/// Whether the token counts of a run can be believed, kept apart from the number zero. A
/// screen shows a token number only next to [`Self::Reported`] or [`Self::Incomplete`], and
/// only when the count itself is there; it never prints 0 for a count that was not given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryReportingState {
    /// The CLI reports usage as it goes. The counts are right up to its last report.
    Reported,
    /// The CLI reports usage only when it ends, and nothing is known before that (Codex when
    /// its session record cannot be found). Only a running invocation has this state.
    NotReportedUntilEnd,
    /// Nothing reports usage: a program that stays silent, a CLI with plain text output. Only
    /// the time is known.
    Unreported,
    /// The run was cancelled, timed out or was cut. The counts are what was collected until
    /// then, a lower bound.
    Incomplete,
}

impl TelemetryReportingState {
    /// The state once a usage report has arrived: [`Self::Reported`], unless the run was cut.
    #[must_use]
    pub const fn on_usage(self) -> Self {
        match self {
            Self::Incomplete => Self::Incomplete,
            Self::Reported | Self::NotReportedUntilEnd | Self::Unreported => Self::Reported,
        }
    }

    /// The state of an invocation that has ended. `cut`: it was cancelled, timed out or cut
    /// (`InvocationRecord::incomplete_metrics`). `any_usage`: at least one usage report was
    /// collected. Never [`Self::NotReportedUntilEnd`].
    #[must_use]
    pub const fn at_end(cut: bool, any_usage: bool) -> Self {
        match (cut, any_usage) {
            (_, false) => Self::Unreported,
            (false, true) => Self::Reported,
            (true, true) => Self::Incomplete,
        }
    }
}

/// How much of a limit is used: used divided by the limit. 0.0 is nothing, 1.0 is the limit
/// itself, and it can pass 1.0. Always finite and never negative, which is what makes two
/// frames comparable. On the wire it is a plain number.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct LimitRatio(f64);

impl Eq for LimitRatio {}

impl LimitRatio {
    /// `None` when `value` is not a finite number or is negative.
    #[must_use]
    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && value >= 0.0).then_some(Self(value))
    }

    /// `used` of `limit`, in the same unit. `None` when `limit` is 0: there is no limit.
    #[must_use]
    pub fn of(used: u64, limit: u64) -> Option<Self> {
        if limit == 0 {
            None
        } else {
            Self::new(used as f64 / limit as f64)
        }
    }

    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for LimitRatio {
    type Error = String;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        Self::new(value).ok_or_else(|| format!("{value} is not a ratio of a limit"))
    }
}

impl From<LimitRatio> for f64 {
    fn from(ratio: LimitRatio) -> Self {
        ratio.0
    }
}

/// Which limit [`InvocationProgressEvent::tightest_limit_ratio`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LiveLimitKind {
    /// The agent's own time (`InvocationBudgets::timeout_secs`).
    Time,
    /// The agent's own model round trips (`InvocationBudgets::max_turns`).
    Turns,
    /// The agent's own questions to other agents (`InvocationBudgets::max_consults`).
    Questions,
    /// A plan window of the CLI. Not written before the meter of EPC-013 exists.
    PlanWindow,
}

/// One tool call of a running invocation, as its CLI or the app reported it. Tool calls of a
/// CLI are not stored events, so the growing list of a screen is fed by the progress frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LiveToolCall {
    /// Position of the call within its invocation, from 1. A screen keys its list on this: a
    /// call comes again in later frames, with `ok` filled in once it has finished.
    pub seq: u32,
    /// The tool's name as the CLI gives it.
    pub name: String,
    /// One line about the call, at most [`LIVE_LINE_MAX_CHARS`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// How it ended. `None`: still running, or the CLI reports no result for its tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

/// The live picture of one invocation: the body of the ephemeral frame `invocation.progress`
/// (`EphemeralEvent` with `payload.type == "progress"`). Written by the daemon, at most once
/// every [`INVOCATION_PROGRESS_MIN_INTERVAL_MS`] per invocation, sent to the sockets that
/// follow the invocation and never stored. Every frame is the whole picture, not a change, so
/// a screen replaces what it had. A missing field means not known, never zero.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InvocationProgressEvent {
    /// What the worker is doing. `None` only in a frame of a sender older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<LiveWorkerState>,
    /// Whether `reported_tokens` can be believed. `None` only from an older sender.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<TelemetryReportingState>,
    /// Tokens counted so far, over all models and attempts of the invocation. `None`: no
    /// usage report has arrived, which is not the same as zero tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_tokens: Option<TokenUsage>,
    /// The last thing the worker did, in one line of at most [`LIVE_LINE_MAX_CHARS`]
    /// characters. `None`: nothing yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action: Option<String>,
    /// Milliseconds since the invocation started, on the daemon's clock, when the frame was
    /// made. A screen counts on from here by itself between frames.
    #[specta(type = specta_typescript::Number)]
    pub elapsed_ms: u64,
    /// Model round trips so far: the count that `InvocationBudgets::max_turns` limits. `None`:
    /// the CLI's stream does not show them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_turns: Option<u32>,
    /// How far the tightest limit is used. Until EPC-013 adds the plan windows this covers the
    /// agent's own limits only (time, turns, questions). `None`: nothing to show, no ring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub tightest_limit_ratio: Option<LimitRatio>,
    /// Which limit `tightest_limit_ratio` is about. `None` exactly when the ratio is `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tightest_limit: Option<LiveLimitKind>,
    /// The card the worker is on right now. `None`: the work belongs to no card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_card_id: Option<CardId>,
    /// The latest tool calls, oldest first, at most [`LIVE_TOOL_CALL_WINDOW`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_tool_calls: Vec<LiveToolCall>,
    /// Tool calls so far, including those that have left `recent_tool_calls`. `None`: the CLI
    /// reports no tool calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls_total: Option<u32>,
    /// How long the picture had not changed, in milliseconds, when this copy of the last frame
    /// sent was read: set on a late follow's catch-up and on the list of what runs now, so a
    /// screen opened during a silence can say how long it lasts. `None`: a frame sent at the
    /// change itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub quiet_ms: Option<u64>,
}

impl InvocationProgressEvent {
    /// A frame that knows the time only. Build every frame from this one
    /// (`..InvocationProgressEvent::at(ms)`), so that a field added later breaks no caller.
    #[must_use]
    pub fn at(elapsed_ms: u64) -> Self {
        Self {
            elapsed_ms,
            ..Self::default()
        }
    }
}

/// An invocation of a session that runs now: one entry of
/// `GET /api/sessions/{id}/invocations/running`, so a screen opened in the middle of a run knows
/// at once what to follow. The daemon answers from what it holds in memory for the invocations
/// it runs, from their stored `invocation_started` until their stream is closed. Nothing is
/// stored for it, so after a restart the list is empty and never names a run that a stopped
/// daemon left behind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LiveRunningInvocation {
    pub invocation_id: String,
    pub node_id: NodeId,
    pub agent_id: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    /// When its `invocation_started` was stored, in Unix milliseconds.
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    /// The `kind` of its `invocation_started`: a screen shows the work run where a consult of
    /// the same agent runs too. Absent from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<crate::session_runtime::InvocationKind>,
    /// The CLI it runs on (its `invocation_started`'s `harness_id`): the one the run's layers
    /// chose, which may differ from its agent's own. Absent from an older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<crate::HarnessId>,
    /// The time it spent held on a CLI limit in holds that ended: no work, and left out of its
    /// record's time when it finishes. Absent when it was never held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub held_ms: Option<u64>,
    /// Since when it is held on a CLI limit, in Unix milliseconds; absent while it works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub held_since_utc_ms: Option<i64>,
}

/// One agent at work now, in any session: an entry of `GET /api/watch/active`, the Watch wall.
/// Read from what the daemon holds in memory for the invocations it runs; nothing is stored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct WatchActiveInvocation {
    pub session_id: crate::SessionId,
    pub session_title: String,
    pub project_name: String,
    pub running: LiveRunningInvocation,
    /// The agent's name as shown; its id when the agent is gone.
    pub agent_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<String>,
    /// The card it works on now (the live frame's, else the run's), with its code and title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_card_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_card_title: Option<String>,
    /// What it is doing; `None` before its first live frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<LiveWorkerState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action: Option<String>,
    /// Milliseconds since it started, when the answer was made.
    #[specta(type = specta_typescript::Number)]
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub tightest_limit_ratio: Option<LimitRatio>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tightest_limit: Option<LiveLimitKind>,
}

/// `GET /api/watch/active`: every agent at work now across the known workspaces, the longest
/// running first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct WatchActiveResponse {
    pub invocations: Vec<WatchActiveInvocation>,
}

/// Arguments of the progress tool ([`TASK_PROGRESS_TOOL_NAME`]): what a custom program, or any
/// agent, says about its own run. Every field is optional and a missing field keeps what the
/// daemon had. The daemon takes the call into the next progress frame of the caller's
/// invocation, under the same rate limit, and stores nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TaskProgressToolArgs {
    /// What the program is doing. Only thinking, writing and a tool call are taken from a
    /// program; every other state is the daemon's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<LiveWorkerState>,
    /// Its last action, in one line. The daemon shortens it with [`live_line`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action: Option<String>,
    /// Tokens used so far in this run: the running total, not what was used since the call
    /// before. A program that never sends it stays [`TelemetryReportingState::Unreported`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_tokens: Option<TokenUsage>,
    /// Model round trips so far: the running total.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_turns: Option<u32>,
}

/// What the adapter that runs a CLI tells the consumer of its log channel besides the CLI's
/// own lines. Written as one `LogStream::System` log line, [`HARNESS_TELEMETRY_LINE_PREFIX`]
/// followed by this as JSON, so it reaches every consumer in order with the CLI's output and
/// through every wrapper of the adapter. Not a wire type of the HTTP API.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HarnessTelemetryNote {
    /// Events that did not come from the CLI's stream: what
    /// `CliHarnessBackend::parse_session_record_line` read from the session record. Their
    /// usage is interim: the consumer keeps it apart, shows it while the CLI's own stream has
    /// reported none and keeps it when the run is cut. Usage of the stream replaces it and is
    /// never added to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<HarnessStreamEvent>,
    /// Set in the last note of a run that was cancelled, timed out or cut, when at least one
    /// usage report was folded: the adapter's own totals at that moment, which its error
    /// result cannot carry. Being there marks them [`TelemetryReportingState::Incomplete`]. A
    /// consumer that folded the same events itself must not add it to its totals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<TokenUsage>,
    /// When the adapter took the run, started the CLI, read its first output and saw it exit
    /// (FTR-USAGE). Set in the note the adapter writes once the CLI has exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<HarnessRunTimes>,
}

/// The times of one CLI run as its adapter saw them, in UTC milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessRunTimes {
    /// The adapter took the run (before its scratch files and the CLI's start).
    pub queued_at_utc_ms: i64,
    /// The CLI's process started; `None` when it never did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_utc_ms: Option<i64>,
    /// The CLI's first output on stdout or stderr.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_output_at_utc_ms: Option<i64>,
    pub finished_at_utc_ms: i64,
}

impl HarnessTelemetryNote {
    /// The log line for this note, without a line end.
    #[must_use]
    pub fn to_log_line(&self) -> Option<String> {
        serde_json::to_string(self)
            .ok()
            .map(|json| format!("{HARNESS_TELEMETRY_LINE_PREFIX}{json}"))
    }

    /// Reads a log line of the adapter's own stream. `None`: the line is not a note.
    #[must_use]
    pub fn from_log_line(line: &str) -> Option<Self> {
        let json = line
            .trim_end()
            .strip_prefix(HARNESS_TELEMETRY_LINE_PREFIX)?;
        serde_json::from_str(json).ok()
    }
}

/// Where a CLI keeps the record of one of its own sessions, for a CLI whose stream holds no
/// token counts before the end. Pure data from the harness class; the adapter finds the file,
/// follows it read-only and hands each new line to
/// `CliHarnessBackend::parse_session_record_line`. The file belongs to the CLI: the app never
/// writes, copies or stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRecordLocator {
    /// Folders to search, the first that holds a match wins. Each is absolute, or starts with
    /// `~/` (the user's home folder) or with `$NAME/` (an environment variable of the CLI's
    /// process, given by its name only).
    pub search_dirs: Vec<String>,
    /// The record is the newest file below one of `search_dirs` whose name ends with this. It
    /// holds the session id the stream gave, so no other session's record can match.
    pub file_name_suffix: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_runtime::EphemeralPayload;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Decodes `json` and checks that it encodes back to the very same text.
    fn round_trip<T>(json: &str) -> Result<T, serde_json::Error>
    where
        T: Serialize + for<'de> Deserialize<'de>,
    {
        let value: T = serde_json::from_str(json)?;
        assert_eq!(serde_json::to_string(&value)?, json);
        Ok(value)
    }

    #[test]
    fn live_worker_state_encodes_every_state_and_reads_stream_events() -> TestResult {
        for json in [
            r#"{"kind":"starting"}"#,
            r#"{"kind":"thinking"}"#,
            r#"{"kind":"writing"}"#,
            r#"{"kind":"tool_call","tool_name":"Read"}"#,
            r#"{"kind":"waiting_answer"}"#,
            r#"{"kind":"waiting_plan"}"#,
            r#"{"kind":"checking_output"}"#,
            r#"{"kind":"stuck"}"#,
        ] {
            round_trip::<LiveWorkerState>(json)?;
        }

        let call = r#"{"type":"tool_call","name":"Read","summary":"docs/a.md\n  lines 1-40"}"#;
        let full =
            r#"{"type":"quota","status":{"Exhausted":{"provider":"x","reset_unix_ms":null}}}"#;
        let tool_done = r#"{"type":"tool_result","name":"Read","ok":true,"summary":"ok"}"#;
        let (thinking, checking) = (r#"{"kind":"thinking"}"#, r#"{"kind":"checking_output"}"#);
        for (event, state) in [
            (call, r#"{"kind":"tool_call","tool_name":"Read"}"#),
            (tool_done, thinking),
            (r#"{"type":"reasoning_delta","text":"hm"}"#, thinking),
            (
                r#"{"type":"text_delta","text":"Hi"}"#,
                r#"{"kind":"writing"}"#,
            ),
            (r#"{"type":"final","text":"done"}"#, checking),
            (full, r#"{"kind":"waiting_plan"}"#),
            (
                r#"{"type":"limit_hit","kind":"five_hour"}"#,
                r#"{"kind":"waiting_plan"}"#,
            ),
            (
                r#"{"type":"quota","status":{"Warning":{"message":"80% used"}}}"#,
                "null",
            ),
            (r#"{"type":"quota","status":"Healthy"}"#, "null"),
            (r#"{"type":"conversation","conversation_id":"c1"}"#, "null"),
        ] {
            let event: HarnessStreamEvent = serde_json::from_str(event)?;
            let after = LiveWorkerState::after(&event);
            assert_eq!(serde_json::to_string(&after)?, state, "{event:?}");
        }
        let call: HarnessStreamEvent = serde_json::from_str(call)?;
        let action = live_last_action(&call);
        assert_eq!(action.as_deref(), Some("Read docs/a.md lines 1-40"));
        let long = live_line(&"é".repeat(LIVE_LINE_MAX_CHARS + 5));
        assert_eq!(long.chars().count(), LIVE_LINE_MAX_CHARS);
        Ok(())
    }

    #[test]
    fn telemetry_state_is_explicit_and_never_a_zero() -> TestResult {
        use TelemetryReportingState::{Incomplete, NotReportedUntilEnd, Reported, Unreported};
        for (json, state, after_usage) in [
            (r#""reported""#, Reported, Reported),
            (r#""not_reported_until_end""#, NotReportedUntilEnd, Reported),
            (r#""unreported""#, Unreported, Reported),
            (r#""incomplete""#, Incomplete, Incomplete),
        ] {
            assert_eq!(round_trip::<TelemetryReportingState>(json)?, state);
            assert_eq!(state.on_usage(), after_usage);
        }
        for (cut, any_usage, state) in [
            (false, true, Reported),
            (true, true, Incomplete),
            (false, false, Unreported),
            (true, false, Unreported),
        ] {
            assert_eq!(TelemetryReportingState::at_end(cut, any_usage), state);
        }

        // No report and a report of zero tokens are two different frames on the wire.
        let silent: InvocationProgressEvent =
            round_trip(r#"{"telemetry":"unreported","elapsed_ms":1000}"#)?;
        let zero: InvocationProgressEvent = round_trip(concat!(
            r#"{"telemetry":"reported","reported_tokens":{"input_tokens":0,"output_tokens":0},"#,
            r#""elapsed_ms":1000}"#
        ))?;
        assert_eq!(silent.reported_tokens, None);
        assert_eq!(zero.reported_tokens, Some(TokenUsage::default()));
        Ok(())
    }

    #[test]
    fn progress_frame_round_trips_and_an_old_payload_still_decodes() -> TestResult {
        let old = r#"{"type":"progress","last_action":"edit","elapsed_ms":400}"#;
        let expected = InvocationProgressEvent {
            last_action: Some("edit".to_owned()),
            ..InvocationProgressEvent::at(400)
        };
        let old = round_trip::<EphemeralPayload>(old)?;
        assert_eq!(old, EphemeralPayload::Progress(expected));

        let payload = round_trip::<EphemeralPayload>(concat!(
            r#"{"type":"progress","state":{"kind":"tool_call","tool_name":"Bash"},"#,
            r#""telemetry":"reported","reported_tokens":{"input_tokens":1200,"output_tokens":340},"#,
            r#""last_action":"Bash pytest","elapsed_ms":61500,"model_turns":4,"#,
            r#""tightest_limit_ratio":0.8,"tightest_limit":"turns","active_card_id":"crd_7","#,
            r#""recent_tool_calls":[{"seq":4,"name":"Bash","summary":"pytest"}],"#,
            r#""tool_calls_total":4}"#
        ))?;
        let EphemeralPayload::Progress(progress) = &payload else {
            return Err("not a progress payload".into());
        };
        assert_eq!(progress.tightest_limit_ratio, LimitRatio::of(4, 5));
        assert_eq!(progress.active_card_id, Some(CardId::new("crd_7")));
        assert_eq!(progress.recent_tool_calls.first().map(|c| c.ok), Some(None));

        // A ratio is finite and not negative; a whole number on the wire is still a ratio.
        assert_eq!(LimitRatio::of(1, 0), None);
        assert_eq!(LimitRatio::new(f64::NAN), None);
        assert_eq!(LimitRatio::of(3, 2).map(LimitRatio::get), Some(1.5));
        let negative = r#"{"type":"progress","elapsed_ms":1,"tightest_limit_ratio":-0.5}"#;
        assert!(serde_json::from_str::<EphemeralPayload>(negative).is_err());
        let whole = r#"{"type":"progress","elapsed_ms":1,"tightest_limit_ratio":1}"#;
        let whole = serde_json::to_string(&serde_json::from_str::<EphemeralPayload>(whole)?)?;
        assert!(whole.ends_with(r#""tightest_limit_ratio":1.0}"#), "{whole}");

        // An entry of the running list: no `kind` from an older daemon, the start's word when given.
        let entry =
            r#"{"invocation_id":"inv_1","node_id":"n1","agent_id":"agt_1","started_at_utc_ms":5"#;
        let old: LiveRunningInvocation = round_trip(&format!("{entry}}}"))?;
        let consult: LiveRunningInvocation = round_trip(&format!(r#"{entry},"kind":"consult"}}"#))?;
        assert_eq!(
            (old.kind, consult.kind),
            (None, Some(crate::session_runtime::InvocationKind::Consult))
        );
        Ok(())
    }

    #[test]
    fn task_progress_args_and_telemetry_notes_round_trip() -> TestResult {
        round_trip::<TaskProgressToolArgs>("{}")?;
        let args: TaskProgressToolArgs = round_trip(concat!(
            r#"{"state":{"kind":"writing"},"last_action":"wrote plan.md","#,
            r#""reported_tokens":{"input_tokens":10,"output_tokens":2}}"#
        ))?;
        assert_eq!(args.state, Some(LiveWorkerState::Writing));
        assert_eq!(args.reported_tokens.map(|t| t.total()), Some(12));

        let line = concat!(
            r#"[harness] telemetry {"events":[{"type":"usage","#,
            r#""usage":{"input_tokens":900,"output_tokens":80},"scope":"total"}],"#,
            r#""partial":{"input_tokens":900,"output_tokens":80}}"#
        );
        let note = HarnessTelemetryNote::from_log_line(&format!("{line}\n")).ok_or("no note")?;
        assert_eq!(note.events.len(), 1);
        assert_eq!(note.partial.map(|t| t.total()), Some(980));
        assert_eq!(note.to_log_line().as_deref(), Some(line));
        assert_eq!(
            HarnessTelemetryNote::from_log_line("[harness] telemetry {"),
            None
        );
        Ok(())
    }
}

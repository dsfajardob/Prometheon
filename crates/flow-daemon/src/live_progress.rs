#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The live picture of one running invocation (FTR-LIVE): a pure fold of its CLI's stream, its
//! adapter's telemetry notes and its agent's `task_progress` calls, sent as a frame at most once
//! every [`INVOCATION_PROGRESS_MIN_INTERVAL_MS`]. No clock is read and nothing is stored: the
//! caller passes the times. One fold lives across the invocation's attempts. An agent reports
//! only thinking, writing or a tool call; only the daemon's `stuck` and `checking` stick.

use std::collections::VecDeque;

use flow_contracts::{
    HarnessStreamEvent, HarnessTelemetryNote, INVOCATION_PROGRESS_MIN_INTERVAL_MS,
    InvocationProgressEvent, LIVE_TOOL_CALL_WINDOW, LimitRatio, LiveLimitKind as Limit,
    LiveToolCall, LiveWorkerState,
    LiveWorkerState::{CheckingOutput, Starting, Stuck},
    LogStream, RawLogChunk, SubAgentStreamEvent, TaskProgressToolArgs, TelemetryReportingState,
    TokenUsage, UnreportedTokens, UsageScope, live_line,
    projects_agents::InvocationBudgets,
    session_runtime::InvocationModelUsage,
};

/// How many inputs from outside its log a running attempt holds: a report that finds them
/// all taken is dropped.
pub const LIVE_INPUT_SLOTS: usize = 16;

/// What reaches the fold of a running attempt from outside its log.
#[derive(Debug)]
pub enum LiveInput {
    /// A `task_progress` call of the attempt's agent that [`refusal`] let through, [`cleaned`].
    Report(TaskProgressToolArgs),
    /// The attempt put a question (`ask_agent`).
    AskOpened,
    /// It ended, answered or not; `counted`: it made a consult, which `max_consults` counts.
    AskClosed { counted: bool },
    /// A `task_sub_started` or `task_sub_ended` call of the attempt's agent: one sub-agent
    /// event, which the run's inside fold takes as it takes a line of the CLI.
    SubAgent(Box<SubAgentStreamEvent>),
}

/// Why a `task_progress` call is refused, or `None` when it is taken. Every other state is
/// the daemon's to set.
#[must_use]
pub fn refusal(args: &TaskProgressToolArgs) -> Option<&'static str> {
    use LiveWorkerState as S;
    match &args.state {
        None | Some(S::Thinking | S::Writing | S::ToolCall { .. }) => None,
        Some(S::Starting | S::WaitingAnswer | S::WaitingPlan | S::CheckingOutput | S::Stuck) => {
            Some("A run can only report that it is thinking, writing or calling a tool.")
        }
    }
}

/// `text` as one line of the live picture: [`live_line`], without control characters. A text
/// that holds a key-shaped value is withheld, as every preview is; the check comes before the
/// cut, since half a key no longer has a key's shape.
#[must_use]
pub fn clean_line(text: &str) -> String {
    let kept: String = (text.chars())
        .filter(|c| c.is_whitespace() || !c.is_control())
        .collect();
    live_line(&crate::event_store::preview_240(&kept))
}

fn clean_state(mut state: LiveWorkerState) -> LiveWorkerState {
    if let LiveWorkerState::ToolCall { tool_name } = &mut state {
        *tool_name = clean_line(tool_name);
    }
    state
}

/// A report with its text cut to clean lines, as it is handed to the fold.
#[must_use]
pub fn cleaned(args: TaskProgressToolArgs) -> TaskProgressToolArgs {
    TaskProgressToolArgs {
        state: args.state.map(clean_state),
        last_action: args.last_action.as_deref().map(clean_line),
        ..args
    }
}

/// The telemetry note a log chunk is, or `None`. A note is a whole chunk of the adapter's own
/// stream holding one line, as the adapter writes it: a line a CLI printed, and a line inside a
/// longer chunk (the adapter quoting a CLI's message), never is.
#[must_use]
pub fn telemetry_note(chunk: &RawLogChunk) -> Option<HarnessTelemetryNote> {
    let text = std::str::from_utf8(&chunk.bytes).ok()?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    if chunk.stream != LogStream::System || line.contains(['\n', '\r']) {
        return None;
    }
    HarnessTelemetryNote::from_log_line(line)
}

/// The fold of one invocation. See the module notes.
#[derive(Debug, Default)]
pub struct LiveProgress {
    state: Option<LiveWorkerState>,
    /// The daemon set `state` and it holds until the attempt ends.
    fixed: bool,
    /// The state to come back to once the open questions have ended.
    before_ask: Option<LiveWorkerState>,
    asks_open: u32,
    /// Questions that made a consult: what `InvocationBudgets::max_consults` limits.
    questions: u32,
    telemetry: Option<TelemetryReportingState>,
    usage_seen: bool,
    /// Whether this attempt's own stream reported usage: then its interim count is not shown.
    stream_usage: bool,
    /// This attempt's usage read from its adapter's notes: interim, never added to the stream's.
    interim: Option<TokenUsage>,
    /// Which counts of the interim usage the notes reported (input, output): a count a note
    /// left out is "not reported" also when it is kept (FTR-USAGE).
    interim_reported: (bool, bool),
    /// An attempt's interim count was kept as its usage.
    interim_kept: bool,
    /// The running totals the agent gave through `task_progress`.
    told_tokens: Option<TokenUsage>,
    told_turns: Option<u32>,
    last_action: Option<String>,
    /// The latest tool calls with the CLI's call id, which matches a result to its call.
    tools: VecDeque<(Option<String>, LiveToolCall)>,
    tools_total: u32,
    origin_ms: Option<u64>,
    sent_at_ms: Option<u64>,
    /// Something changed since the last frame.
    dirty: bool,
}

impl LiveProgress {
    /// An attempt of the invocation starts at `now_ms`: `Starting`, with the telemetry its
    /// harness class promises until a first usage report arrives.
    pub fn begin(&mut self, now_ms: u64, reporting: TelemetryReportingState) {
        self.origin_ms.get_or_insert(now_ms);
        (self.state, self.fixed) = (Some(Starting), false);
        (self.before_ask, self.asks_open) = (None, 0);
        (self.stream_usage, self.interim) = (false, None);
        self.interim_reported = (false, false);
        if !self.usage_seen {
            self.telemetry = Some(reporting);
        }
        self.dirty = true;
    }

    /// One event of the CLI's own stream.
    pub fn observe(&mut self, event: &HarnessStreamEvent) {
        use HarnessStreamEvent as E;
        if let Some(state) = LiveWorkerState::after(event) {
            self.set_state(state);
        }
        if let E::ToolCall { name, summary, .. } = event {
            // Checked whole for a key, then cut (`live_last_action` cuts first).
            let action = clean_line(&format!("{name} {summary}"));
            (self.last_action, self.dirty) = (Some(action), true);
        }
        if let E::ToolCall {
            name,
            summary,
            call_id,
        } = event
        {
            self.tools_total = self.tools_total.saturating_add(1);
            let call = LiveToolCall {
                seq: self.tools_total,
                name: clean_line(name),
                summary: Some(clean_line(summary)).filter(|s| !s.is_empty()),
                ok: None,
            };
            self.tools.push_back((call_id.clone(), call));
            if self.tools.len() > LIVE_TOOL_CALL_WINDOW {
                self.tools.pop_front();
            }
        } else if let E::ToolResult {
            name, ok, call_id, ..
        } = event
        {
            let name = clean_line(name);
            let mut open = self.tools.iter_mut().rev().filter(|(_, c)| c.ok.is_none());
            let call = match call_id {
                Some(id) => open.find(|(cid, _)| cid.as_ref() == Some(id)),
                None => open.find(|(_, c)| c.name == name),
            };
            if let Some((_, call)) = call {
                (call.ok, self.dirty) = (Some(*ok), true);
            }
        } else if let E::Usage { .. } = event {
            self.stream_usage = true;
            self.on_usage();
        }
    }

    /// A telemetry note of the attempt's adapter (see [`telemetry_note`]).
    pub fn observe_note(&mut self, note: &HarnessTelemetryNote) {
        for event in &note.events {
            if let HarnessStreamEvent::Usage {
                usage,
                scope,
                not_reported,
                ..
            } = event
            {
                let delta = matches!(scope, UsageScope::Delta);
                let (base, (input, output)) = if delta {
                    (self.interim.unwrap_or_default(), self.interim_reported)
                } else {
                    (TokenUsage::default(), (false, false))
                };
                let left_out = |f: fn(UnreportedTokens) -> bool| not_reported.is_some_and(f);
                self.interim = Some(base.saturating_add(usage));
                self.interim_reported = (
                    input || !left_out(UnreportedTokens::input),
                    output || !left_out(UnreportedTokens::output),
                );
                self.on_usage();
            } else if let Some(state) = LiveWorkerState::after(event) {
                self.set_state(state);
            }
        }
        if note.partial.is_some() {
            self.telemetry = Some(TelemetryReportingState::Incomplete);
            self.dirty = true;
        }
    }

    /// A `task_progress` call, or a question of the attempt that opened or ended.
    pub fn input(&mut self, input: LiveInput) {
        match input {
            LiveInput::Report(args) if refusal(&args).is_none() => {
                let args = cleaned(args);
                if let Some(state) = args.state {
                    self.set_state(state);
                }
                if let Some(action) = args.last_action.filter(|a| !a.is_empty()) {
                    self.last_action = Some(action);
                }
                if let Some(tokens) = args.reported_tokens {
                    self.told_tokens = Some(tokens);
                    self.on_usage();
                }
                self.told_turns = args.model_turns.or(self.told_turns);
                self.dirty = true;
            }
            LiveInput::Report(_) => {}
            LiveInput::AskOpened if !self.fixed => {
                if self.asks_open == 0 {
                    self.before_ask = self.state.replace(LiveWorkerState::WaitingAnswer);
                }
                (self.asks_open, self.dirty) = (self.asks_open.saturating_add(1), true);
            }
            LiveInput::AskOpened => {}
            LiveInput::AskClosed { counted } => {
                self.questions = self.questions.saturating_add(u32::from(counted));
                self.dirty |= counted;
                if self.asks_open > 0 {
                    self.asks_open -= 1;
                    if self.asks_open == 0 {
                        (self.state, self.dirty) = (self.before_ask.take(), true);
                    }
                }
            }
            // The inside fold's, never the live picture's: the runner hands it there.
            LiveInput::SubAgent(_) => {}
        }
    }

    /// The loop guard found the attempt stuck. It stays so until the attempt ends.
    pub fn stuck(&mut self) {
        self.fix(Stuck);
    }

    /// The CLI has ended and its output is being checked. It stays so until the attempt ends.
    pub fn checking(&mut self) {
        if self.state != Some(Stuck) {
            self.fix(CheckingOutput);
        }
    }

    fn fix(&mut self, state: LiveWorkerState) {
        (self.asks_open, self.before_ask, self.fixed) = (0, None, true);
        if self.state.as_ref() != Some(&state) {
            (self.state, self.dirty) = (Some(state), true);
        }
    }

    /// The interim usage of an attempt whose stream reported none, as its usage entry for
    /// `model`, with which of its counts (input, output) the notes reported: the count the
    /// attempt showed is kept when it ends, also when it was cut. Its cached count is never
    /// reported by a note, so it stays 0 here and "not reported" in the usage record.
    pub fn take_interim(&mut self, model: &str) -> Option<(InvocationModelUsage, (bool, bool))> {
        let usage = self.interim.take().filter(|_| !self.stream_usage)?;
        self.interim_kept = true;
        let reported = std::mem::take(&mut self.interim_reported);
        let entry = InvocationModelUsage {
            model: model.to_owned(),
            usage,
            cached_input_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            cost_usd: None,
        };
        Some((entry, reported))
    }

    /// Whether the usage of an attempt holds an interim count, which may fall short.
    #[must_use]
    pub const fn interim_kept(&self) -> bool {
        self.interim_kept
    }

    /// How long a change waits for its frame at `now_ms`, `Some(0)` when it goes out now;
    /// `None` when nothing changed since the last frame (no heartbeat).
    #[must_use]
    pub fn wait_ms(&self, now_ms: u64) -> Option<u64> {
        let next = |at: u64| at.saturating_add(INVOCATION_PROGRESS_MIN_INTERVAL_MS);
        self.dirty.then(|| {
            self.sent_at_ms
                .map_or(0, |at| next(at).saturating_sub(now_ms))
        })
    }

    /// Whether a frame goes out at `now_ms`: the first at once, then at least
    /// [`INVOCATION_PROGRESS_MIN_INTERVAL_MS`] after the one before, and only after a change.
    #[must_use]
    pub fn due(&self, now_ms: u64) -> bool {
        self.wait_ms(now_ms) == Some(0)
    }

    /// The whole picture at `now_ms`, which counts as sent then. `time_used_ms`: what the
    /// time budget has used, on its own clock; `stream`: the usage the CLI's own stream
    /// reported over all attempts; `turns`: the attempt's tool turns, which `max_turns` limits.
    pub fn frame(
        &mut self,
        now_ms: u64,
        time_used_ms: u64,
        stream: Option<TokenUsage>,
        turns: u32,
        budgets: &InvocationBudgets,
    ) -> InvocationProgressEvent {
        (self.sent_at_ms, self.dirty) = (Some(now_ms), false);
        let elapsed_ms = now_ms.saturating_sub(self.origin_ms.unwrap_or(now_ms));
        let interim = self.interim.filter(|_| !self.stream_usage);
        let tokens = match (stream, interim) {
            (Some(stream), Some(interim)) => Some(stream.saturating_add(&interim)),
            (stream, interim) => stream.or(interim),
        };
        let timeout = u64::from(budgets.timeout_secs.get()).saturating_mul(1000);
        let turn_cap = budgets.max_turns.map(|c| u64::from(c.get()));
        let (turns_used, asked) = (u64::from(turns), u64::from(self.questions));
        let limits = [
            (time_used_ms, Some(timeout), Limit::Time),
            (turns_used, turn_cap, Limit::Turns),
            (asked, budgets.max_consults.map(u64::from), Limit::Questions),
        ];
        let ratios = limits
            .into_iter()
            .filter_map(|(used, cap, kind)| LimitRatio::of(used, cap?).map(|ratio| (ratio, kind)));
        let tightest = ratios.max_by(|a, b| a.0.get().total_cmp(&b.0.get()));
        InvocationProgressEvent {
            state: self.state.clone(),
            telemetry: self.telemetry,
            reported_tokens: tokens.or(self.told_tokens),
            last_action: self.last_action.clone(),
            model_turns: (turns > 0).then_some(turns).or(self.told_turns),
            tightest_limit_ratio: tightest.map(|(ratio, _)| ratio),
            tightest_limit: tightest.map(|(_, kind)| kind),
            recent_tool_calls: self.tools.iter().map(|(_, call)| call.clone()).collect(),
            tool_calls_total: (self.tools_total > 0).then_some(self.tools_total),
            ..InvocationProgressEvent::at(elapsed_ms)
        }
    }

    fn on_usage(&mut self) {
        let before = self.telemetry.unwrap_or(TelemetryReportingState::Reported);
        (self.telemetry, self.usage_seen, self.dirty) = (Some(before.on_usage()), true, true);
    }

    /// A state from the stream or a report; while a question is open it is what comes back
    /// after it. The next one replaces it, unless the daemon has fixed the state.
    fn set_state(&mut self, next: LiveWorkerState) {
        if self.fixed {
            return;
        }
        let next = clean_state(next);
        let slot = if self.asks_open > 0 {
            &mut self.before_ask
        } else {
            &mut self.state
        };
        if slot.as_ref() != Some(&next) {
            *slot = Some(next);
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{LiveLimitKind, NodeId};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn event(json: &str) -> Result<HarnessStreamEvent, serde_json::Error> {
        serde_json::from_str(json)
    }

    fn budgets(max_turns: Option<u32>, max_consults: Option<u32>) -> InvocationBudgets {
        InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(99),
            max_turns: max_turns.and_then(NonZeroU32::new),
            max_consults,
        }
    }

    fn tokens(input_tokens: u64, output_tokens: u64) -> TokenUsage {
        TokenUsage {
            input_tokens,
            output_tokens,
        }
    }

    fn report(state: LiveWorkerState) -> LiveInput {
        LiveInput::Report(TaskProgressToolArgs {
            state: Some(state),
            ..TaskProgressToolArgs::default()
        })
    }

    #[test]
    fn the_fold_reads_the_stream_notes_and_program_reports() -> TestResult {
        use LiveWorkerState as S;
        let mut live = LiveProgress::default();
        live.begin(1_000, TelemetryReportingState::Unreported);
        let silent = live.frame(1_000, 0, None, 0, &budgets(None, None));
        assert_eq!(silent.state, Some(S::Starting));
        assert_eq!(silent.telemetry, Some(TelemetryReportingState::Unreported));
        assert_eq!(
            (silent.reported_tokens, silent.tool_calls_total),
            (None, None)
        );

        // An interim count is shown while the stream reported none, and never added to it.
        let note = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":70,"output_tokens":7},"scope":"delta"}]}"#;
        live.observe_note(&HarnessTelemetryNote::from_log_line(note).ok_or("no note")?);
        let frame = live.frame(1_600, 600, None, 0, &budgets(None, None));
        assert_eq!(frame.reported_tokens, Some(tokens(70, 7)));
        assert_eq!(frame.telemetry, Some(TelemetryReportingState::Reported));
        assert_eq!(frame.elapsed_ms, 600);
        for n in 1..=9 {
            let call = format!(
                r#"{{"type":"tool_call","name":"Read","summary":"f{n}","call_id":"c{n}"}}"#
            );
            live.observe(&event(&call)?);
        }
        live.observe(&event(
            r#"{"type":"tool_result","name":"Read","ok":false,"summary":"","call_id":"c4"}"#,
        )?);
        live.observe(&event(
            r#"{"type":"usage","usage":{"input_tokens":5,"output_tokens":1},"scope":"delta"}"#,
        )?);
        let frame = live.frame(
            2_200,
            1_200,
            Some(tokens(5, 1)),
            9,
            &budgets(Some(10), None),
        );
        assert_eq!(
            frame.reported_tokens,
            Some(tokens(5, 1)),
            "stream usage wins"
        );
        assert_eq!(
            frame.state,
            Some(S::Thinking),
            "a tool result is being read"
        );
        assert_eq!(frame.last_action.as_deref(), Some("Read f9"));
        assert_eq!(
            (frame.tool_calls_total, frame.model_turns),
            (Some(9), Some(9))
        );
        let seqs: Vec<(u32, Option<bool>)> = frame
            .recent_tool_calls
            .iter()
            .map(|c| (c.seq, c.ok))
            .collect();
        assert_eq!(seqs.first(), Some(&(2, None)));
        assert_eq!(seqs.get(2), Some(&(4, Some(false))), "{seqs:?}");
        assert_eq!(seqs.len(), LIVE_TOOL_CALL_WINDOW);
        assert_eq!(frame.tightest_limit, Some(LiveLimitKind::Turns));
        assert_eq!(live.take_interim("m"), None, "the stream reported usage");

        // A program's report: its line is bounded and clean.
        let long = TaskProgressToolArgs {
            state: Some(S::Writing),
            last_action: Some(format!("wrote\n\u{1b}[31m{}", "x".repeat(400))),
            reported_tokens: Some(tokens(9, 9)),
            model_turns: Some(3),
        };
        live.input(LiveInput::Report(long));
        let frame = live.frame(2_800, 1_800, Some(tokens(5, 1)), 0, &budgets(None, None));
        assert_eq!(frame.state, Some(S::Writing));
        let action = frame.last_action.ok_or("no action")?;
        assert!(action.starts_with("wrote [31mx") && action.chars().count() == 160);
        assert_eq!(frame.model_turns, Some(3));

        // A cut attempt keeps the count it showed; a partial note marks it incomplete.
        live.begin(3_000, TelemetryReportingState::Unreported);
        let partial = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":40,"output_tokens":4},"scope":"total"}],"partial":{"input_tokens":40,"output_tokens":4}}"#;
        live.observe_note(&HarnessTelemetryNote::from_log_line(partial).ok_or("no note")?);
        live.stuck();
        live.observe(&event(r#"{"type":"text_delta","text":"more"}"#)?);
        let frame = live.frame(3_500, 2_500, Some(tokens(5, 1)), 0, &budgets(None, None));
        assert_eq!(
            (frame.state, frame.telemetry),
            (Some(S::Stuck), Some(TelemetryReportingState::Incomplete))
        );
        assert_eq!(frame.reported_tokens, Some(tokens(45, 5)));
        assert!(!live.interim_kept());
        let (kept, reported) = live.take_interim("m").ok_or("interim not kept")?;
        assert_eq!((kept.model.as_str(), kept.usage), ("m", tokens(40, 4)));
        assert_eq!(reported, (true, true));
        assert!(live.interim_kept());

        // A count a note left out stays not reported when the interim count is kept.
        live.begin(3_600, TelemetryReportingState::Unreported);
        let no_output = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":9,"output_tokens":0},"scope":"total","not_reported":"output"}]}"#;
        live.observe_note(&HarnessTelemetryNote::from_log_line(no_output).ok_or("no note")?);
        let (_, reported) = live.take_interim("m").ok_or("interim not kept")?;
        assert_eq!(reported, (true, false));

        // After a long wait for the plan, the time ring shows what the budget used, not the
        // time since the start.
        let hours = 3 * 3_600_000;
        let frame = live.frame(hours, 60_000, None, 0, &budgets(None, None));
        assert_eq!(frame.elapsed_ms, hours - 1_000);
        assert_eq!(frame.tightest_limit, Some(LiveLimitKind::Time));
        assert_eq!(frame.tightest_limit_ratio, LimitRatio::of(60_000, 100_000));
        Ok(())
    }

    #[test]
    fn a_line_that_holds_a_key_is_withheld_before_it_is_cut() -> TestResult {
        use LiveWorkerState as S;
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../../../definitions/secret-patterns.json"))?;
        let prefix = doc["key_shapes"][0]["prefix"]
            .as_str()
            .ok_or("missing prefix")?;
        let key = format!("{prefix}{}", "A1b2C3d4E5".repeat(4));
        let mark = flow_engine::SECRET_REMOVED_MARK;
        let mut live = LiveProgress::default();
        live.begin(0, TelemetryReportingState::Unreported);
        let call = serde_json::json!({"type": "tool_call", "name": "Bash", "summary": format!("curl -H 'Authorization: token {key}' https://example.test")});
        live.observe(&serde_json::from_value(call)?);
        let frame = live.frame(500, 500, None, 0, &budgets(None, None));
        assert_eq!(
            frame.last_action.as_deref(),
            Some("Bash curl -H 'Authorization: token [secret removed]' https://example.test")
        );
        let summaries: Vec<Option<&str>> = (frame.recent_tool_calls.iter())
            .map(|c| c.summary.as_deref())
            .collect();
        assert_eq!(
            summaries,
            [Some(
                "curl -H 'Authorization: token [secret removed]' https://example.test"
            )]
        );
        let encoded = serde_json::to_string(&frame)?;
        assert!(!encoded.contains(&key) && encoded.contains(mark));
        assert!(flow_engine::collect_secret_pattern_hits(&encoded).is_empty());
        // A key of a tool call that crosses the cut to one line, at character 160.
        let summary = format!("curl {} -H 'Authorization: Bearer {key}'", "x".repeat(110));
        let call = serde_json::json!({"type": "tool_call", "name": "Bash", "summary": summary});
        live.observe(&serde_json::from_value(call)?);
        let frame = live.frame(700, 700, None, 0, &budgets(None, None));
        let want_action = format!(
            "Bash curl {} -H 'Authorization: Bearer [secret remov",
            "x".repeat(110)
        );
        assert_eq!(frame.last_action.as_deref(), Some(want_action.as_str()));
        assert_eq!(
            frame
                .recent_tool_calls
                .last()
                .and_then(|c| c.summary.as_deref()),
            Some(
                format!(
                    "curl {} -H 'Authorization: Bearer [secret removed]'",
                    "x".repeat(110)
                )
                .as_str()
            )
        );
        let encoded = serde_json::to_string(&frame)?;
        assert!(!encoded.contains(&key));
        assert!(flow_engine::collect_secret_pattern_hits(&encoded).is_empty());

        // A key that the cut to one line would halve is still found: the mask comes first.
        live.input(LiveInput::Report(TaskProgressToolArgs {
            state: Some(S::Writing),
            last_action: Some(format!("{} {key}", "x".repeat(150))),
            ..TaskProgressToolArgs::default()
        }));
        let frame = live.frame(1_000, 1_000, None, 0, &budgets(None, None));
        let want_prefix = format!("{} [secret ", "x".repeat(150));
        assert!(
            frame
                .last_action
                .as_deref()
                .is_some_and(|a| a.starts_with(&want_prefix) && !a.contains(&key))
        );
        let encoded = serde_json::to_string(&frame)?;
        assert!(!encoded.contains(&key));
        assert!(flow_engine::collect_secret_pattern_hits(&encoded).is_empty());
        Ok(())
    }

    #[test]
    fn an_agent_reports_only_its_own_states_and_only_the_daemon_fixes_one() -> TestResult {
        use LiveWorkerState as S;
        let tool = || S::ToolCall {
            tool_name: "Bash".into(),
        };
        for state in [S::Thinking, S::Writing, tool()] {
            assert_eq!(
                refusal(&TaskProgressToolArgs {
                    state: Some(state),
                    ..Default::default()
                }),
                None
            );
        }
        let daemons = [
            S::Starting,
            S::WaitingAnswer,
            S::WaitingPlan,
            S::CheckingOutput,
            S::Stuck,
        ];
        let mut live = LiveProgress::default();
        live.begin(0, TelemetryReportingState::Reported);
        for state in daemons {
            let args = TaskProgressToolArgs {
                state: Some(state.clone()),
                ..Default::default()
            };
            assert!(refusal(&args).is_some(), "{state:?}");
            live.input(LiveInput::Report(args));
            assert_eq!(
                live.frame(0, 0, None, 0, &budgets(None, None)).state,
                Some(S::Starting)
            );
        }
        // What an agent says, and a result in the stream, give way to the next stream state.
        let state = |live: &mut LiveProgress| live.frame(0, 0, None, 0, &budgets(None, None)).state;
        live.input(report(S::Writing));
        live.observe(&event(
            r#"{"type":"tool_call","name":"Read\u001b[0m\nnow","summary":"a"}"#,
        )?);
        assert_eq!(
            state(&mut live),
            Some(S::ToolCall {
                tool_name: "Read[0m now".into()
            })
        );
        live.observe(&event(r#"{"type":"result","text":"done"}"#)?);
        assert_eq!(state(&mut live), Some(S::CheckingOutput));
        live.observe(&event(r#"{"type":"text_delta","text":"more"}"#)?);
        assert_eq!(state(&mut live), Some(S::Writing));
        // The daemon's check holds against the stream and the agent.
        live.checking();
        live.observe(&event(r#"{"type":"reasoning_delta","text":"hm"}"#)?);
        live.input(report(tool()));
        assert_eq!(state(&mut live), Some(S::CheckingOutput));
        Ok(())
    }

    #[test]
    fn a_question_shows_waiting_and_the_state_before_it_comes_back() -> TestResult {
        use LiveWorkerState as S;
        let mut live = LiveProgress::default();
        live.begin(0, TelemetryReportingState::Reported);
        live.observe(&event(r#"{"type":"text_delta","text":"Hi"}"#)?);
        live.input(LiveInput::AskOpened);
        let open = live.frame(500, 500, None, 0, &budgets(None, Some(2)));
        assert_eq!(open.state, Some(S::WaitingAnswer));
        assert_eq!(
            open.tightest_limit,
            Some(LiveLimitKind::Time),
            "nothing asked yet"
        );
        // What the stream says meanwhile is what comes back once the question has ended.
        live.observe(&event(r#"{"type":"reasoning_delta","text":"hm"}"#)?);
        live.input(LiveInput::AskOpened);
        live.input(LiveInput::AskClosed { counted: false });
        assert_eq!(
            live.frame(1_000, 0, None, 0, &budgets(None, Some(2))).state,
            Some(S::WaitingAnswer)
        );
        live.input(LiveInput::AskClosed { counted: true });
        live.input(LiveInput::AskClosed { counted: false });
        let closed = live.frame(1_500, 0, None, 0, &budgets(None, Some(2)));
        assert_eq!(closed.state, Some(S::Thinking));
        // Only the question that made a consult counts against the limit.
        assert_eq!(closed.tightest_limit, Some(LiveLimitKind::Questions));
        assert_eq!(closed.tightest_limit_ratio, LimitRatio::of(1, 2));
        live.input(LiveInput::AskOpened);
        live.checking();
        live.input(LiveInput::AskClosed { counted: false });
        live.input(LiveInput::AskOpened);
        assert_eq!(
            live.frame(2_000, 0, None, 0, &budgets(None, None)).state,
            Some(S::CheckingOutput)
        );
        Ok(())
    }

    #[test]
    fn a_note_is_a_whole_one_line_chunk_of_the_adapters_own_stream() {
        let note = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":9,"output_tokens":1},"scope":"total"}]}"#;
        let chunk = |stream: LogStream, text: String| RawLogChunk {
            node_id: NodeId::from("n"),
            stream,
            bytes: text.into_bytes(),
            timestamp_unix_ms: 0,
        };
        assert!(telemetry_note(&chunk(LogStream::System, format!("{note}\n"))).is_some());
        for (stream, text) in [
            (LogStream::Stdout, format!("{note}\n")),
            (LogStream::Stderr, format!("{note}\n")),
            (
                LogStream::System,
                format!("[harness] the CLI said: x\n{note}\n"),
            ),
            (LogStream::System, format!("{note}\n{note}\n")),
        ] {
            assert!(
                telemetry_note(&chunk(stream, text.clone())).is_none(),
                "{stream:?} {text}"
            );
        }
    }

    #[test]
    fn frames_go_out_at_once_then_at_most_every_500_ms_and_only_after_a_change() -> TestResult {
        let mut live = LiveProgress::default();
        assert_eq!(live.wait_ms(0), None, "nothing to send before the start");
        live.begin(10_000, TelemetryReportingState::Unreported);
        assert!(live.due(10_000), "the first frame goes out at once");
        live.frame(10_000, 0, None, 0, &budgets(None, None));
        assert_eq!(live.wait_ms(10_100), None, "no heartbeat");
        let mut sent = vec![];
        // A burst of 20 events within a second: one more frame, and the newest change waits
        // for its slot.
        for n in 0..20_u64 {
            let now = 10_020 + n * 50;
            live.observe(&event(&format!(
                r#"{{"type":"tool_call","name":"Bash","summary":"{n}"}}"#
            ))?);
            if live.due(now) {
                sent.push(live.frame(now, 0, None, 0, &budgets(None, None)).elapsed_ms);
            }
            assert!(live.wait_ms(now).is_none_or(|w| w <= 500));
        }
        assert_eq!(sent, [520]);
        assert_eq!(live.wait_ms(11_000), Some(20));
        assert!(live.due(11_020));
        Ok(())
    }
}

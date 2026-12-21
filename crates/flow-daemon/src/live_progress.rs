#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The live picture of one running invocation (FTR-LIVE): a pure fold of what its CLI's stream,
//! its adapter's telemetry notes and its agent's `task_progress` calls said, and the rule that
//! sends the picture as an `invocation.progress` frame at most once every
//! [`INVOCATION_PROGRESS_MIN_INTERVAL_MS`]. No clock is read and nothing is stored here: the
//! caller passes the time and publishes the frame. One fold lives as long as its invocation,
//! across its attempts. The daemon alone sets `Starting`, `WaitingAnswer`, `CheckingOutput` and
//! `Stuck`.

use std::collections::VecDeque;

use flow_contracts::{
    HarnessStreamEvent, HarnessTelemetryNote, INVOCATION_PROGRESS_MIN_INTERVAL_MS,
    InvocationProgressEvent, LIVE_TOOL_CALL_WINDOW, LimitRatio, LiveLimitKind as Limit,
    LiveToolCall, LiveWorkerState,
    LiveWorkerState::{CheckingOutput, Starting, Stuck},
    TaskProgressToolArgs, TelemetryReportingState, TokenUsage, UsageScope, live_last_action,
    live_line,
    projects_agents::InvocationBudgets,
    session_runtime::InvocationModelUsage,
};

/// What reaches the fold of a running attempt from outside its log.
#[derive(Debug)]
pub enum LiveInput {
    /// A `task_progress` call of the attempt's agent that [`refusal`] let through.
    Report(TaskProgressToolArgs),
    /// An `ask_agent` (`to_agent`) or `ask_user` call of the attempt opened.
    AskOpened { to_agent: bool },
    /// One of those calls ended, answered or not.
    AskClosed,
}

/// Why a `task_progress` call is refused, or `None` when it is taken. An agent never says that
/// its run is starting or stuck: the daemon alone does.
#[must_use]
pub fn refusal(args: &TaskProgressToolArgs) -> Option<&'static str> {
    let daemons = matches!(args.state, Some(Starting | Stuck));
    daemons.then_some("Only the app says that a run is starting or stuck.")
}

/// The fold of one invocation. See the module notes.
#[derive(Debug, Default)]
pub struct LiveProgress {
    state: Option<LiveWorkerState>,
    /// The state to come back to once the open questions have ended.
    before_ask: Option<LiveWorkerState>,
    asks_open: u32,
    /// `ask_agent` calls so far: what `InvocationBudgets::max_consults` limits.
    questions: u32,
    telemetry: Option<TelemetryReportingState>,
    usage_seen: bool,
    /// Whether this attempt's own stream reported usage: then its interim count is not shown.
    stream_usage: bool,
    /// This attempt's usage read from its adapter's notes: interim, never added to the stream's.
    interim: Option<TokenUsage>,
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
        (self.state, self.before_ask, self.asks_open) = (Some(Starting), None, 0);
        (self.stream_usage, self.interim) = (false, None);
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
        if let Some(action) = live_last_action(event) {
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
                name: live_line(name),
                summary: Some(live_line(summary)).filter(|s| !s.is_empty()),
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
            let name = live_line(name);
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

    /// A telemetry note of the attempt's adapter (a `LogStream::System` line).
    pub fn observe_note(&mut self, note: &HarnessTelemetryNote) {
        for event in &note.events {
            if let HarnessStreamEvent::Usage { usage, scope, .. } = event {
                let base = if matches!(scope, UsageScope::Delta) {
                    self.interim.unwrap_or_default()
                } else {
                    TokenUsage::default()
                };
                self.interim = Some(base.saturating_add(usage));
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
                if let Some(mut state) = args.state {
                    if let LiveWorkerState::ToolCall { tool_name } = &mut state {
                        *tool_name = live_line(tool_name);
                    }
                    self.set_state(state);
                }
                let action = args.last_action.as_deref().map(live_line);
                if let Some(action) = action.filter(|a| !a.is_empty()) {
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
            LiveInput::AskOpened { to_agent } => {
                if self.asks_open == 0 {
                    self.before_ask = self.state.replace(LiveWorkerState::WaitingAnswer);
                }
                self.asks_open = self.asks_open.saturating_add(1);
                self.questions = self.questions.saturating_add(u32::from(to_agent));
                self.dirty = true;
            }
            LiveInput::AskClosed if self.asks_open > 0 => {
                self.asks_open -= 1;
                if self.asks_open == 0 {
                    self.state = self.before_ask.take();
                    self.dirty = true;
                }
            }
            LiveInput::AskClosed => {}
        }
    }

    /// The loop guard found the attempt stuck. It stays so until the attempt ends.
    pub fn stuck(&mut self) {
        (self.asks_open, self.before_ask) = (0, None);
        if self.state != Some(Stuck) {
            (self.state, self.dirty) = (Some(Stuck), true);
        }
    }

    /// The CLI has ended and its output is being checked. It stays so until the attempt ends.
    pub fn checking(&mut self) {
        (self.asks_open, self.before_ask) = (0, None);
        if !matches!(self.state, Some(Stuck | CheckingOutput)) {
            (self.state, self.dirty) = (Some(CheckingOutput), true);
        }
    }

    /// The interim usage of an attempt whose stream reported none, as its usage entry for
    /// `model`: the count the attempt showed is kept when it ends, also when it was cut.
    pub fn take_interim(&mut self, model: &str) -> Option<InvocationModelUsage> {
        let usage = self.interim.take().filter(|_| !self.stream_usage)?;
        Some(InvocationModelUsage {
            model: model.to_owned(),
            usage,
            cached_input_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            cost_usd: None,
        })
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

    /// The whole picture at `now_ms`, which counts as sent then. `stream`: the usage the CLI's
    /// own stream reported over all attempts; `turns`: the attempt's tool turns, the count
    /// `max_turns` limits.
    pub fn frame(
        &mut self,
        now_ms: u64,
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
        let timeout_ms = u64::from(budgets.timeout_secs.get()).saturating_mul(1000);
        let limits = [
            (elapsed_ms, Some(timeout_ms), Limit::Time),
            (
                u64::from(turns),
                budgets.max_turns.map(|c| u64::from(c.get())),
                Limit::Turns,
            ),
            (
                u64::from(self.questions),
                budgets.max_consults.map(u64::from),
                Limit::Questions,
            ),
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

    /// A stream or program state; while a question is open it is what comes back after it.
    /// `Stuck` and `CheckingOutput` stay until the attempt ends.
    fn set_state(&mut self, next: LiveWorkerState) {
        let slot = if self.asks_open > 0 {
            &mut self.before_ask
        } else {
            &mut self.state
        };
        if !matches!(slot, Some(Stuck | CheckingOutput)) && slot.as_ref() != Some(&next) {
            *slot = Some(next);
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::LiveLimitKind;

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

    #[test]
    fn the_fold_reads_the_stream_notes_and_program_reports() -> TestResult {
        use LiveWorkerState as S;
        let mut live = LiveProgress::default();
        live.begin(1_000, TelemetryReportingState::Unreported);
        let silent = live.frame(1_000, None, 0, &budgets(None, None));
        assert_eq!(silent.state, Some(S::Starting));
        assert_eq!(silent.telemetry, Some(TelemetryReportingState::Unreported));
        assert_eq!(
            (silent.reported_tokens, silent.tool_calls_total),
            (None, None)
        );

        // An interim count is shown while the stream reported none, and never added to it.
        let note = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":70,"output_tokens":7},"scope":"delta"}]}"#;
        live.observe_note(&HarnessTelemetryNote::from_log_line(note).ok_or("no note")?);
        let frame = live.frame(1_600, None, 0, &budgets(None, None));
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
        let frame = live.frame(2_200, Some(tokens(5, 1)), 9, &budgets(Some(10), None));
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

        // A program's report: its line is bounded, `Stuck` is never taken from it.
        let long = TaskProgressToolArgs {
            state: Some(S::Writing),
            last_action: Some(format!("wrote\n{}", "x".repeat(400))),
            reported_tokens: Some(tokens(9, 9)),
            model_turns: Some(3),
        };
        live.input(LiveInput::Report(long));
        let stuck = TaskProgressToolArgs {
            state: Some(S::Stuck),
            ..TaskProgressToolArgs::default()
        };
        assert!(refusal(&stuck).is_some());
        live.input(LiveInput::Report(stuck));
        let frame = live.frame(2_800, Some(tokens(5, 1)), 0, &budgets(None, None));
        assert_eq!(frame.state, Some(S::Writing));
        let action = frame.last_action.ok_or("no action")?;
        assert!(action.starts_with("wrote x") && action.chars().count() == 160);
        assert_eq!(frame.model_turns, Some(3));

        // A cut attempt keeps the count it showed; a partial note marks it incomplete.
        live.begin(3_000, TelemetryReportingState::Unreported);
        let partial = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":40,"output_tokens":4},"scope":"total"}],"partial":{"input_tokens":40,"output_tokens":4}}"#;
        live.observe_note(&HarnessTelemetryNote::from_log_line(partial).ok_or("no note")?);
        live.stuck();
        live.observe(&event(r#"{"type":"text_delta","text":"more"}"#)?);
        let frame = live.frame(3_500, Some(tokens(5, 1)), 0, &budgets(None, None));
        assert_eq!(
            (frame.state, frame.telemetry),
            (Some(S::Stuck), Some(TelemetryReportingState::Incomplete))
        );
        assert_eq!(frame.reported_tokens, Some(tokens(45, 5)));
        let kept = live.take_interim("m").ok_or("interim not kept")?;
        assert_eq!((kept.model.as_str(), kept.usage), ("m", tokens(40, 4)));
        Ok(())
    }

    #[test]
    fn a_question_shows_waiting_and_the_state_before_it_comes_back() -> TestResult {
        use LiveWorkerState as S;
        let mut live = LiveProgress::default();
        live.begin(0, TelemetryReportingState::Reported);
        live.observe(&event(r#"{"type":"text_delta","text":"Hi"}"#)?);
        live.input(LiveInput::AskOpened { to_agent: true });
        let open = live.frame(500, None, 0, &budgets(None, Some(2)));
        assert_eq!(open.state, Some(S::WaitingAnswer));
        assert_eq!(open.tightest_limit, Some(LiveLimitKind::Questions));
        // What the stream says meanwhile is what comes back once the question has ended.
        live.observe(&event(r#"{"type":"reasoning_delta","text":"hm"}"#)?);
        live.input(LiveInput::AskOpened { to_agent: false });
        live.input(LiveInput::AskClosed);
        assert_eq!(
            live.frame(1_000, None, 0, &budgets(None, None)).state,
            Some(S::WaitingAnswer)
        );
        live.input(LiveInput::AskClosed);
        live.input(LiveInput::AskClosed);
        assert_eq!(
            live.frame(1_500, None, 0, &budgets(None, None)).state,
            Some(S::Thinking)
        );
        live.input(LiveInput::AskOpened { to_agent: false });
        live.checking();
        live.input(LiveInput::AskClosed);
        assert_eq!(
            live.frame(2_000, None, 0, &budgets(None, None)).state,
            Some(S::CheckingOutput)
        );
        Ok(())
    }

    #[test]
    fn frames_go_out_at_once_then_at_most_every_500_ms_and_only_after_a_change() -> TestResult {
        let mut live = LiveProgress::default();
        assert_eq!(live.wait_ms(0), None, "nothing to send before the start");
        live.begin(10_000, TelemetryReportingState::Unreported);
        assert!(live.due(10_000), "the first frame goes out at once");
        live.frame(10_000, None, 0, &budgets(None, None));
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
                sent.push(live.frame(now, None, 0, &budgets(None, None)).elapsed_ms);
            }
            assert!(live.wait_ms(now).is_none_or(|w| w <= 500));
        }
        assert_eq!(sent, [520]);
        assert_eq!(live.wait_ms(11_000), Some(20));
        assert!(live.due(11_020));
        Ok(())
    }
}

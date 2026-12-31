//! Live stream consumption, loop/stall watch, plan-window metering, secret masking,
//! prompt-part accounting, and workspace persistence for invocations.

use std::{borrow::Cow, num::NonZeroU32, path::PathBuf, sync::Arc, time::Duration};

use flow_contracts::{session_runtime::*, *};
use flow_engine::{
    SubRunChange,
    loop_guard::{GuardSignal, GuardVerdict, LoopGuardSettings, LoopGuardTracker},
    mask_json_text, mask_secrets, measure_prompt_bundle,
    secret_mask::MaskedStream,
};
use flow_harnesses::runner::StreamSummary;
use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    WorkspaceStore,
    asset_collector::{self, AssetLook},
    event_store::WorkspaceEventStore,
    inside_db::InvocationInsideColumns,
    inside_fold::{InsidePersistContext, InsideTracker, inside_note, new_sub_run_id},
    limit_holds::LimitHoldScheduler,
    live_progress::{LiveInput, LiveProgress, telemetry_note},
    prompt_parts_db::PromptPartsWrite,
    trial_runs::classify_file,
};

use super::InvocationRequest;

/// The largest declared document a work invocation records.
const MAX_DOCUMENT_BYTES: u64 = 1024 * 1024;
/// How often the guard looks at a silent attempt.
const GUARD_TICK: Duration = Duration::from_secs(10);
/// How long a CLI that accepted `ask_user` is given to emit its final stream lines and exit on its
/// own before its attempt is stopped cleanly.
const ASK_STOP_GRACE: Duration = Duration::from_secs(3);
/// A window read again without a change is kept once more after this, so its read time (and
/// whether it is stale) stays true on a long run without a row per line.
const WINDOW_REFRESH_MS: i64 = 5 * 60_000;

/// Where one attempt starts in the usage list, the CLI and model it ran on, the billing word its
/// CLI said and whether a ticked billing variable was passed to it.
pub(super) struct AttemptStart {
    pub(super) from: usize,
    pub(super) harness: HarnessId,
    pub(super) model: String,
    pub(super) cli_says: Option<BillingClass>,
    pub(super) billing_variable: bool,
}

/// Everything an invocation's streams said, across its attempts (`turns*`: this attempt only).
#[derive(Default)]
pub(super) struct Trace {
    pub(super) raw: Vec<u8>,
    pub(super) summary: StreamSummary,
    pub(super) usage: Vec<InvocationModelUsage>,
    pub(super) session_id: Option<String>,
    pub(super) reasoning: String,
    pub(super) first_output_at: Option<i64>,
    pub(super) turns: u32,
    pub(super) turns_exceeded: bool,
    /// Where the current attempt's entries start in `usage`: a Total report replaces only these.
    pub(super) attempt_usage_from: usize,
    pub(super) records: Vec<OutputValidationRecord>,
    /// Why the guard stopped this attempt.
    pub(super) stuck: Option<StuckDetails>,
    /// When the last attempt's CLI said its quota comes back, if it said.
    pub(super) reset_at: Option<i64>,
    /// Which of the user's variables the last started CLI was given and which were held back.
    pub(super) env_audit: Option<EnvAuditSummary>,
    /// How the CLI said the run is paid (FTR-PRICING), its class only: the current CLI's, as
    /// a switch to another CLI forgets what the one before said.
    pub(super) billing: Option<BillingClass>,
    /// Where each attempt's entries start in `usage`, with the CLI and model it ran on and
    /// what that CLI said about billing.
    pub(super) attempt_starts: Vec<AttemptStart>,
    /// The changes a chat reply's commands made so far, across its attempts.
    pub(super) coordinator_changes: u32,
    /// Whether the chat was told that the reply runs without its commands.
    pub(super) commands_unreached: bool,
    /// Whether the CLI exited cleanly on its own after recording an `ask_user` asking.
    pub(super) asked_clean_exit: bool,
    /// The live picture of the invocation, sent as progress frames (FTR-LIVE).
    pub(super) live: Box<LiveProgress>,
    /// The sub-agents of the invocation across attempts (FTR-INSIDE).
    pub(super) inside: Box<InsideTracker>,
    /// What the last look under an asset worker's output paths found, kept once it passed.
    pub(super) asset_look: Option<AssetLook>,
    /// Which counts (input, output) the CLI's session record gave when its interim usage was
    /// kept: those were reported, even when its stream gave none.
    pub(super) record_reported: (bool, bool),
    /// The plan windows read and not kept yet, and the last one taken of each (FTR-METER).
    pub(super) windows: (Vec<PlanWindowReading>, Vec<PlanWindowReading>),
    /// The window the CLI named in its last limit hit (its own name for it).
    pub(super) limit_window: Option<String>,
}

/// What the CLI reported of the invocation's usage (FTR-USAGE). The counts are the sums kept in
/// `usage` (sub-agents' tokens in them once, per their accounting); a count stays "not reported"
/// when neither the stream nor the session record held it. Sub-agents' counts alone do not make
/// it reported: without the CLI's own count the sum would fall short, and must not read as whole.
pub(super) fn reported_usage<'a>(
    trace: &Trace,
    usage: impl Iterator<Item = &'a InvocationModelUsage>,
    tool_calls_seen: bool,
) -> ReportedUsage {
    let (mut input, mut output, mut cached) = (0_u64, 0_u64, 0_u64);
    for u in usage {
        input = input.saturating_add(u.usage.input_tokens);
        output = output.saturating_add(u.usage.output_tokens);
        cached = cached.saturating_add(u.cached_input_tokens);
    }
    let (stream, (record_input, record_output)) =
        (trace.summary.reported_tokens, trace.record_reported);
    ReportedUsage {
        tokens: ReportedTokens {
            input_tokens: (stream.input_tokens.is_some() || record_input).then_some(input),
            output_tokens: (stream.output_tokens.is_some() || record_output).then_some(output),
            // A session record never holds a cached count: only the stream reports one.
            cached_tokens: stream.cached_tokens.is_some().then_some(cached),
        },
        agent_turns: trace.summary.agent_turns(),
        // A CLI with no machine-readable stream reports no tool calls: unknown, not 0.
        tool_calls: tool_calls_seen.then_some(trace.summary.tool_calls),
    }
}

/// How an incoming usage entry replaces earlier entries of the current attempt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UsageReplace {
    /// Append as a delta (`UsageScope::Delta` and reconciled sub-agent deltas).
    None,
    /// Replace current-attempt entries of `entry.model` (`UsageScope::Total` naming a model).
    Model,
    /// Replace all current-attempt entries (`UsageScope::Total` with no model name).
    Attempt,
}

/// The monotonic clock (ms) of the live picture's 500 ms rule; the wall clock only stamps frames.
fn live_now() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let since = EPOCH.get_or_init(std::time::Instant::now).elapsed();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// What the guard makes of one stream event.
pub(crate) fn guard_signal(event: &HarnessStreamEvent) -> GuardSignal<'_> {
    use HarnessStreamEvent as E;
    match event {
        E::ToolCall {
            name,
            summary,
            call_id,
        } => GuardSignal::ToolStarted {
            call_id: call_id.as_deref().unwrap_or(name),
            name,
            args: summary,
        },
        E::ToolResult {
            name,
            summary,
            call_id,
            ..
        } => GuardSignal::ToolFinished {
            call_id: call_id.as_deref().unwrap_or(name),
            result: summary,
        },
        E::Asset { .. } => GuardSignal::FileChanged,
        E::Text { .. }
        | E::TextDelta { .. }
        | E::MessageEnded
        | E::Reasoning { .. }
        | E::ReasoningDelta { .. }
        | E::LogLine { .. }
        | E::Usage { .. }
        | E::Quota { .. }
        | E::PlanWindow { .. }
        | E::LimitHit { .. }
        | E::Conversation { .. }
        | E::SessionStarted { .. }
        | E::Result { .. }
        | E::Final { .. }
        | E::Error { .. }
        | E::Unknown { .. }
        | E::UnknownEvent { .. } => GuardSignal::Output,
    }
}

/// The live loop and stall guard of one attempt, and where its warnings go.
pub(super) struct Watch {
    pub(super) tracker: LoopGuardTracker,
    pub(super) guard_settings: Option<LoopGuardSettings>,
    pub(super) db: crate::WorkspaceDb,
    pub(super) assets_dir: PathBuf,
    pub(super) events: Arc<WorkspaceEventStore>,
    pub(super) plan: (RunId, NodeId, String, Option<SessionId>),
    pub(super) scope: (Option<TurnId>, Option<CardId>),
    pub(super) started: Instant,
    pub(super) last: Option<(StuckReason, u32, NonZeroU32, Option<String>)>,
    /// The live picture's limits and time budget clock, whether an output check follows the
    /// CLI, and the `task_progress` calls and open questions of the attempt's ticket.
    pub(super) budgets: (InvocationBudgets, Instant),
    pub(super) checks: bool,
    pub(super) live: mpsc::Receiver<LiveInput>,
    /// Told after plan readings are saved; `None` without a hold scheduler (some tests).
    pub(super) plans: Option<LimitHoldScheduler>,
}

impl Watch {
    fn now(&self) -> i64 {
        i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX)
    }

    /// Stores a new pre-trip warning (`count: 0` once it is over), or stops the attempt once
    /// it is stuck.
    async fn check(&mut self, trace: &mut Trace, cancel: &CancellationToken) {
        match self.tracker.check(self.now()) {
            GuardVerdict::Clear => {
                if let Some((reason, _, limit, _)) = self.last.take() {
                    self.warn(reason, 0, limit, None).await;
                }
            }
            GuardVerdict::Warning {
                reason,
                count,
                limit,
                tool_name,
            } => {
                let changed = self.last.as_ref().is_none_or(|(r, c, l, t)| {
                    (*r, *c, *l) != (reason, count, limit) || *t != tool_name
                });
                if changed {
                    self.warn(reason, count, limit, tool_name.as_deref()).await;
                    self.last = Some((reason, count, limit, tool_name));
                }
            }
            GuardVerdict::Stuck(details) => {
                if trace.stuck.is_none() {
                    trace.stuck = Some(details);
                    cancel.cancel();
                }
            }
        }
    }

    async fn warn(
        &self,
        reason: StuckReason,
        count: u32,
        limit: NonZeroU32,
        tool_name: Option<&str>,
    ) {
        let (run_id, node_id, invocation_id, session) = &self.plan;
        let warning = GuardWarningEvent {
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            invocation_id: invocation_id.clone(),
            reason,
            count,
            limit,
            at_utc_ms: now_utc_ms(),
            tool_name: tool_name.map(str::to_owned),
        };
        let event = NewEvent::run(
            run_id.clone(),
            session.clone(),
            RunEvent::GuardWarning(warning),
        );
        if let Err(err) = emit(self.events.as_ref(), event).await {
            tracing::warn!(error = %err, "guard warning not stored");
        }
    }

    fn ephemeral(&self, payload: EphemeralPayload) -> EphemeralEvent {
        let (run_id, node_id, inv_id, sid) = &self.plan;
        let mut f = EphemeralEvent::new(now_utc_ms(), inv_id.as_str(), payload);
        (f.session_id, f.run_id, f.node_id) =
            (sid.clone(), Some(run_id.clone()), Some(node_id.clone()));
        (f.turn_id, f.card_id) = self.scope.clone();
        f
    }

    fn publish_ephemeral(&self, payload: EphemeralPayload) {
        self.events.publish_ephemeral(self.ephemeral(payload));
    }

    /// The live picture `ahead` ms from now, as a progress frame; it counts as sent then.
    fn live_frame(&self, trace: &mut Trace, ahead: u64) -> EphemeralPayload {
        let stream = trace.usage.iter().map(|u| u.usage);
        let stream = stream.reduce(|a, b| a.saturating_add(&b));
        let (budgets, clock) = &self.budgets;
        let used = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (now, used) = (live_now().saturating_add(ahead), used.saturating_add(ahead));
        let frame = trace.live.frame(now, used, stream, trace.turns, budgets);
        EphemeralPayload::Progress(InvocationProgressEvent {
            active_card_id: self.scope.1.clone(),
            ..frame
        })
    }

    /// Sends the live picture when a frame is due; the guard's verdict comes first.
    fn progress(&self, trace: &mut Trace) {
        if trace.stuck.is_some() {
            trace.live.stuck();
        }
        if trace.live.due(live_now()) {
            let frame = self.live_frame(trace, 0);
            self.publish_ephemeral(frame);
        }
    }

    /// Sends `inside.changed` when the live sub-agent picture differs and 500 ms have passed.
    fn inside_progress(&self, trace: &mut Trace) {
        let now = live_now();
        if trace.inside.due(now) {
            let frame = EphemeralPayload::InsideChanged(trace.inside.frame(now));
            self.publish_ephemeral(frame);
        }
    }

    /// Keeps the plan windows read since the last call in the workspace store (FTR-METER). A
    /// failed write loses only those readings: the run goes on.
    async fn keep_windows(&self, trace: &mut Trace) {
        if trace.windows.0.is_empty() {
            return;
        }
        let mut readings = std::mem::take(&mut trace.windows.0);
        for r in &mut readings {
            r.invocation_id = Some(self.plan.2.clone());
        }
        let saved = crate::plans_db::save_readings(self.db.pool(), &readings, now_utc_ms()).await;
        match saved {
            Ok(()) => self
                .plans
                .iter()
                .for_each(LimitHoldScheduler::plans_changed),
            Err(err) => tracing::warn!(error = %err, "plan windows not kept"),
        }
    }

    async fn persist_inside(&self, inside: &InsideTracker, changes: &[SubRunChange]) {
        if changes.is_empty() {
            return;
        }
        let (run_id, node_id, inv_id, sid) = &self.plan;
        let ctx = InsidePersistContext {
            run_id,
            node_id,
            invocation_id: inv_id,
            session_id: sid.as_ref(),
            turn_id: self.scope.0.as_ref(),
            card_id: self.scope.1.as_ref(),
        };
        inside
            .persist_changes(
                &self.db,
                &self.assets_dir,
                self.events.as_ref(),
                &ctx,
                changes,
            )
            .await;
    }

    async fn observe_sub_events(&mut self, trace: &mut Trace, events: Vec<SubAgentStreamEvent>) {
        if events.is_empty() {
            return;
        }
        let (now_utc, guard_now) = (now_utc_ms(), self.now());
        let mut changes = Vec::new();
        for event in events {
            changes.extend(trace.inside.observe(
                event,
                now_utc,
                guard_now,
                &mut self.tracker,
                &mut new_sub_run_id,
            ));
        }
        self.persist_inside(&trace.inside, &changes).await;
        self.inside_progress(trace);
    }

    /// One input of the attempt's ticket: a sub-agent its agent named goes to the inside fold,
    /// as a line of its CLI would; the rest to the live picture.
    async fn input(&mut self, trace: &mut Trace, input: LiveInput) {
        if let LiveInput::SubAgent(event) = input {
            self.observe_sub_events(trace, vec![*event]).await;
        } else {
            trace.live.input(input);
        }
    }

    async fn observe_inside_note(&mut self, trace: &mut Trace, note: HarnessInsideNote) {
        self.observe_sub_events(trace, note.sub_agents).await;
        trace
            .inside
            .observe_processes(&self.db, &self.plan.2, note.processes, note.processes_more)
            .await;
        // A newly kept process changes the live picture's count: a page of processes reads again.
        self.inside_progress(trace);
    }

    fn publish_stream(&self, event: &HarnessStreamEvent) {
        use HarnessStreamEvent as E;
        if let E::Text { text } | E::TextDelta { text } = event
            && !text.is_empty()
        {
            self.publish_ephemeral(EphemeralPayload::TextDelta { text: text.clone() });
        } else if let E::Reasoning { text } | E::ReasoningDelta { text } = event
            && !text.is_empty()
        {
            self.publish_ephemeral(EphemeralPayload::ReasoningDelta { text: text.clone() });
        }
    }
}

impl Trace {
    /// Takes a plan window the current attempt's CLI printed: kept when it says something new,
    /// or to refresh its read time; a repeat is dropped.
    fn note_window(&mut self, sample: &PlanWindowSample, source: PlanReadingSource) {
        let Some(harness) = self.attempt_starts.last().map(|a| &a.harness) else {
            return;
        };
        let now = now_utc_ms();
        let same = |r: &PlanWindowReading, h: &HarnessId| {
            r.harness_id == *h && r.sample.window_key == sample.window_key
        };
        let (pending, taken) = &mut self.windows;
        let last = taken.iter().find(|r| same(r, harness));
        let fresh = last.is_some_and(|r| now.saturating_sub(r.read_at_utc_ms) < WINDOW_REFRESH_MS);
        if fresh && !flow_engine::plan_meter::is_change(last.map(|r| &r.sample), sample) {
            return;
        }
        let reading = PlanWindowReading {
            harness_id: harness.clone(),
            sample: sample.clone(),
            read_at_utc_ms: now,
            source,
            invocation_id: None,
        };
        taken.retain(|r| !same(r, &reading.harness_id));
        pending.retain(|r| !same(r, &reading.harness_id));
        taken.push(reading.clone());
        pending.push(reading);
    }

    /// Each attempt's usage with the CLI and model it ran on, oldest first, moving owned
    /// attempt metadata and usage slices out of `self` once the run has finished.
    pub(super) fn take_attempts_usage(&mut self) -> Vec<crate::pricing_db::AttemptUsage> {
        let starts = std::mem::take(&mut self.attempt_starts);
        let mut usage = std::mem::take(&mut self.usage);
        let total_len = usage.len();
        let mut out = Vec::with_capacity(starts.len());
        let mut starts_iter = starts.into_iter().peekable();
        let mut offset = 0;
        while let Some(a) = starts_iter.next() {
            let next_from = starts_iter.peek().map_or(total_len, |n| n.from);
            let skip = a.from.saturating_sub(offset).min(usage.len());
            if skip > 0 {
                usage.drain(..skip);
                offset += skip;
            }
            let take = if a.from <= next_from && next_from <= total_len {
                next_from.saturating_sub(offset).min(usage.len())
            } else {
                0
            };
            let chunk: Vec<_> = usage.drain(..take).collect();
            offset += chunk.len();
            out.push(crate::pricing_db::AttemptUsage {
                harness: a.harness,
                model: a.model,
                cli_says: a.cli_says,
                billing_variable: a.billing_variable,
                usage: chunk,
            });
        }
        out
    }

    /// A Total report replaces what the current attempt said (for that model when named, or for
    /// the whole attempt when unnamed), never what an earlier attempt used.
    pub(super) fn record_usage(&mut self, entry: InvocationModelUsage, replace: UsageReplace) {
        let from = self.attempt_usage_from.min(self.usage.len());
        match replace {
            UsageReplace::None => {}
            UsageReplace::Model => {
                let mut current = self.usage.split_off(from);
                current.retain(|u| u.model != entry.model);
                self.usage.extend(current);
            }
            UsageReplace::Attempt => self.usage.truncate(from),
        }
        self.usage.push(entry);
    }

    fn line(
        &mut self,
        b: &dyn CliHarnessBackend,
        line: &str,
        src: StreamSource,
        model: &str,
        watch: &mut Watch,
    ) {
        use HarnessStreamEvent as E;
        let log_s = if src == StreamSource::Stdout {
            LogStream::Stdout
        } else {
            LogStream::Stderr
        };
        watch.publish_ephemeral(EphemeralPayload::Log {
            stream: log_s,
            line: line.to_owned(),
        });
        let events = b.parse_stream_line(line.trim_end(), src);
        let now = watch.now();
        for event in &events {
            watch.tracker.observe(guard_signal(event), now);
            watch.publish_stream(event);
            self.live.observe(event);
            if let E::Usage {
                usage,
                scope,
                model: reported,
                cache_write_tokens,
                cached_input_tokens,
                reasoning_tokens,
                cost_usd,
                ..
            } = event
            {
                let entry = InvocationModelUsage {
                    model: reported.as_deref().unwrap_or(model).to_owned(),
                    usage: *usage,
                    cached_input_tokens: cached_input_tokens.unwrap_or(0),
                    cache_write_tokens: cache_write_tokens.unwrap_or(0),
                    reasoning_tokens: reasoning_tokens.unwrap_or(0),
                    cost_usd: *cost_usd,
                };
                let replace = match (scope, reported.is_some()) {
                    (UsageScope::Delta, _) => UsageReplace::None,
                    (UsageScope::Total, true) => UsageReplace::Model,
                    (UsageScope::Total, false) => UsageReplace::Attempt,
                };
                self.record_usage(entry, replace);
            } else if let E::SessionStarted {
                session_id: id,
                billing,
                ..
            } = event
            {
                self.session_id
                    .get_or_insert_with(String::new)
                    .clone_from(id);
                self.billing = billing.or(self.billing);
                if let Some(attempt) = self.attempt_starts.last_mut() {
                    attempt.cli_says = billing.or(attempt.cli_says);
                }
            } else if let E::Conversation { conversation_id } = event {
                self.session_id
                    .get_or_insert_with(String::new)
                    .clone_from(conversation_id);
            } else if let E::PlanWindow { sample } = event {
                self.note_window(sample, PlanReadingSource::Stream);
            } else if let E::LimitHit { kind, .. } = event {
                // A hit that names no window holds the CLI itself: it keeps no window.
                if kind == plans::UNNAMED_LIMIT_KIND {
                    self.limit_window = None;
                } else {
                    self.limit_window
                        .get_or_insert_with(String::new)
                        .clone_from(kind);
                }
            } else if let E::Reasoning { text } | E::ReasoningDelta { text } = event {
                self.reasoning.push_str(text);
            } else if let E::ToolCall { .. } = event {
                self.turns = self.turns.saturating_add(1);
            }
        }
        self.summary.fold_events(src, events);
    }
}

/// Reads one attempt's log into `trace` under the guard; cancels it once it used more tool
/// turns than allowed or the guard finds it stuck.
pub(super) async fn consume(
    mut rx: mpsc::Receiver<RawLogChunk>,
    backend: Arc<dyn CliHarnessBackend>,
    max_turns: Option<NonZeroU32>,
    cancel: CancellationToken,
    (model, declared_accounting): (String, SubAgentTokenAccounting),
    (mut trace, mut watch): (Trace, Watch),
) -> Trace {
    let (mut out, mut err) = (String::new(), String::new());
    let mut tick = tokio::time::interval(GUARD_TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut events_rx = watch.events.subscribe();
    let mut events_closed = false;
    let mut asked_stop: Option<Instant> = None;
    trace.live.begin(live_now(), backend.live_usage_reporting());
    if let Some(guard_settings) = watch.guard_settings.take() {
        trace.inside.begin_attempt(&watch.plan.2, guard_settings);
    }
    watch.progress(&mut trace);
    loop {
        let now = live_now();
        let wait = match (trace.live.wait_ms(now), trace.inside.wait_ms(now)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let chunk = tokio::select! {
            chunk = rx.recv() => match chunk {
                Some(chunk) => chunk,
                None => break,
            },
            _ = tick.tick() => {
                watch.check(&mut trace, &cancel).await;
                watch.inside_progress(&mut trace);
                watch.progress(&mut trace);
                continue;
            }
            Some(input) = watch.live.recv() => {
                watch.input(&mut trace, input).await;
                watch.progress(&mut trace);
                continue;
            }
            ev = events_rx.recv(), if !events_closed && asked_stop.is_none() => {
                match ev {
                    Ok(stored) => {
                        if stored.invocation_id.as_deref() == Some(watch.plan.2.as_str())
                            && matches!(
                                stored.payload,
                                EventPayload::Session(
                                    SessionEvent::QuestionAsked { .. }
                                        | SessionEvent::PictureRequested { .. }
                                )
                            )
                        {
                            asked_stop = Some(Instant::now() + ASK_STOP_GRACE);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        events_closed = true;
                    }
                }
                continue;
            }
            () = tokio::time::sleep_until(asked_stop.unwrap_or_else(Instant::now)), if asked_stop.is_some() => {
                asked_stop = None;
                cancel.cancel();
                continue;
            }
            () = tokio::time::sleep(Duration::from_millis(wait.unwrap_or(0))), if wait.is_some() => {
                watch.inside_progress(&mut trace);
                watch.progress(&mut trace);
                continue;
            }
        };
        // Telemetry and inside notes feed live state only, never the sealed log.
        if let Some(note) = telemetry_note(&chunk) {
            trace.live.observe_note(&note);
            // The windows a CLI's session record states, read after the fact (FTR-METER).
            for event in &note.events {
                if let HarnessStreamEvent::PlanWindow { sample } = event {
                    trace.note_window(sample, PlanReadingSource::PostRun);
                }
            }
            watch.keep_windows(&mut trace).await;
            watch.progress(&mut trace);
            continue;
        }
        if let Some(note) = inside_note(&chunk) {
            watch.observe_inside_note(&mut trace, note).await;
            watch.check(&mut trace, &cancel).await;
            watch.progress(&mut trace);
            continue;
        }
        trace.raw.extend_from_slice(&chunk.bytes);
        let (pending, src) = match chunk.stream {
            LogStream::Stdout => (&mut out, StreamSource::Stdout),
            LogStream::Stderr => (&mut err, StreamSource::Stderr),
            LogStream::System => continue,
        };
        trace.first_output_at.get_or_insert_with(now_utc_ms);
        watch.tracker.observe(GuardSignal::Output, watch.now());
        pending.push_str(&String::from_utf8_lossy(&chunk.bytes));
        while let Some(pos) = pending.find('\n') {
            let line: String = pending.drain(..=pos).collect();
            trace.line(backend.as_ref(), &line, src, &model, &mut watch);
            let sub_events = backend.parse_sub_agent_line(line.trim_end(), src);
            watch.observe_sub_events(&mut trace, sub_events).await;
        }
        watch.keep_windows(&mut trace).await;
        watch.check(&mut trace, &cancel).await;
        if max_turns.is_some_and(|cap| trace.turns > cap.get()) && !trace.turns_exceeded {
            trace.turns_exceeded = true;
            cancel.cancel();
        }
        watch.progress(&mut trace);
    }
    // A sub-agent named in a call answered before the CLI ended is in the channel by now.
    while let Ok(input) = watch.live.try_recv() {
        if let LiveInput::SubAgent(event) = input {
            watch.observe_sub_events(&mut trace, vec![*event]).await;
        }
    }
    for (rest, src) in [(out, StreamSource::Stdout), (err, StreamSource::Stderr)] {
        if !rest.trim().is_empty() {
            trace.line(backend.as_ref(), &rest, src, &model, &mut watch);
            let sub_events = backend.parse_sub_agent_line(rest.trim_end(), src);
            watch.observe_sub_events(&mut trace, sub_events).await;
        }
    }
    watch.keep_windows(&mut trace).await;
    if watch.checks && !cancel.is_cancelled() {
        trace.live.checking();
    }
    if let Some((interim, reported)) = trace.live.take_interim(&model) {
        trace.record_reported = reported;
        trace.record_usage(interim, UsageReplace::Model);
    }
    let run_was_cut = cancel.is_cancelled()
        || trace.turns_exceeded
        || trace.stuck.is_some()
        || matches!(trace.summary.quota_status, QuotaStatus::Exhausted { .. });
    let (ended, sub_deltas) =
        trace
            .inside
            .finish_attempt(run_was_cut, now_utc_ms(), declared_accounting, &model);
    watch.persist_inside(&trace.inside, &ended).await;
    for delta in sub_deltas {
        trace.record_usage(delta, UsageReplace::None);
    }
    watch.inside_progress(&mut trace);
    watch.progress(&mut trace);
    if let Some(wait) = trace.inside.wait_ms(live_now()) {
        let inside = trace.inside.frame(live_now().saturating_add(wait));
        let (mut frame, events) = (
            watch.ephemeral(EphemeralPayload::InsideChanged(inside)),
            Arc::clone(&watch.events),
        );
        frame.ts_utc_ms = frame.ts_utc_ms.saturating_add_unsigned(wait);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            events.publish_ephemeral_if_open(frame);
        });
    }
    // The newest picture still goes out when it is due, unless the invocation has ended first.
    if let Some(wait) = trace.live.wait_ms(live_now()) {
        let frame = watch.live_frame(&mut trace, wait);
        let (mut frame, events) = (watch.ephemeral(frame), Arc::clone(&watch.events));
        frame.ts_utc_ms = frame.ts_utc_ms.saturating_add_unsigned(wait);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            events.publish_ephemeral_if_open(frame);
        });
    }
    trace
}

/// Masks secrets inside a JSON-serializable value by value, avoiding cloning when no secret
/// patterns are present (the common path).
pub(super) fn mask_serde<T: serde::Serialize + serde::de::DeserializeOwned>(val: T) -> T {
    let Ok(raw) = serde_json::to_string(&val) else {
        return val;
    };
    match mask_json_text(&raw) {
        Cow::Borrowed(_) => val,
        Cow::Owned(masked) => serde_json::from_str(&masked).unwrap_or(val),
    }
}

fn mask_raw_bytes(bytes: &[u8]) -> Cow<'_, [u8]> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return match mask_secrets(text) {
            Cow::Borrowed(_) => Cow::Borrowed(bytes),
            Cow::Owned(masked) => Cow::Owned(masked.into_bytes()),
        };
    }
    let mut stream = MaskedStream::default();
    let mut out = stream.push(bytes);
    out.extend(stream.finish());
    if stream.take_removed() {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(bytes)
    }
}

pub(super) async fn emit(events: &dyn EventStore, event: NewEvent) -> Result<(), String> {
    let stored = events.append(event).await;
    stored
        .map(drop)
        .map_err(|err| format!("An event could not be stored: {err}"))
}

/// The node's state, for published work invocations only: a consult runs for another node's
/// question, and a flow node's state is the coordinator's.
pub(super) async fn node_state(
    events: &dyn EventStore,
    req: &InvocationRequest,
    status: NodeRunStatus,
    error: Option<&str>,
) -> Result<(), String> {
    let plan = &req.plan;
    if plan.kind == InvocationKind::Consult || !req.publish_node_events {
        return Ok(());
    }
    let event = RunEvent::NodeStateChanged {
        run_id: plan.run_id.clone(),
        node_id: plan.node_id.clone(),
        status,
        iteration: plan.iteration,
        timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or(0),
        error: error.map(str::to_owned),
        invocation_id: Some(plan.invocation_id.clone()),
    };
    let session = plan.session_id.clone();
    emit(events, NewEvent::run(plan.run_id.clone(), session, event)).await
}

/// Counts each part of the plan's prompts by source and stores it (EPC-021 FTR-SEEN): by the
/// tokenizer the model's definition names when one is registered, else estimated. A part's
/// text is not stored again. A failed write loses only these counts.
pub(super) async fn record_prompt_parts(
    store: &WorkspaceStore,
    harnesses: &dyn HarnessRegistry,
    plan: &InvocationPlan,
) {
    let model = plan.invocation.model.as_deref();
    let hint = model.and_then(|m| {
        let descriptor = harnesses.descriptor(&plan.agent_snapshot.provider)?;
        descriptor.models.into_iter().find(|d| d.id == m)?.tokenizer
    });
    let tokenizer = hint
        .as_deref()
        .and_then(|id| harnesses.prompt_tokenizer(id));
    let registered: Vec<&dyn PromptTokenizer> = tokenizer.iter().map(AsRef::as_ref).collect();
    // Counted as the CLI got it: with what its class puts in front of every prompt.
    let sent = crate::invocations_db::prompt_as_sent(&plan.prompt, &plan.agent_snapshot.provider);
    let parts = measure_prompt_bundle(&sent, hint.as_deref(), &registered);
    let counted = tokenizer.as_ref().map(|t| t.id().to_owned());
    let write = PromptPartsWrite {
        plan,
        model,
        tokenizer: counted.as_deref(),
        parts: &parts,
        now_utc_ms: now_utc_ms(),
    };
    if let Err(err) = store.db().record_prompt_parts(&write).await {
        tracing::warn!(invocation_id = %plan.invocation_id, error = %err, "prompt parts not counted");
    }
}

/// Keeps the raw log (CAS), the row (with the environment audit) and usage, a passed text
/// output's files as artifacts, a passed asset worker's files in the catalog, events.
/// The raw log and the sealed log event only when the runner publishes the node's events for
/// work: a flow node's log is the coordinator's, and a consult runs under the peer's node id,
/// whose own sealed log it must not replace. A lost event is returned as the error.
pub(super) async fn persist(
    store: &WorkspaceStore,
    events: &dyn EventStore,
    req: &InvocationRequest,
    contract: Option<&OutputContract>,
    result: &InvocationResult,
    (raw_log, env_audit, look): (&[u8], Option<&EnvAuditSummary>, Option<&AssetLook>),
    inside_columns: &InvocationInsideColumns,
) -> Result<(), String> {
    let plan = &req.plan;
    let (run_id, node_id, session) = (&plan.run_id, &plan.node_id, &plan.session_id);
    let work = plan.kind == InvocationKind::Work;
    let mut sealed_log = None;
    if req.publish_node_events && work && !raw_log.is_empty() {
        let name = format!("{}.log", plan.invocation_id);
        let assets = store.asset_store();
        let masked_log = mask_raw_bytes(raw_log);
        let put = assets.put_bytes(&masked_log, &name, AssetKind::Log, "text/plain", node_id);
        match put.await {
            Ok(log_asset) => {
                sealed_log = Some(log_asset.clone());
                let event = RunEvent::NodeLogSealed {
                    run_id: run_id.clone(),
                    node_id: node_id.clone(),
                    log_asset,
                };
                let new = NewEvent::run(run_id.clone(), session.clone(), event);
                emit(events, new).await?;
            }
            Err(err) => tracing::warn!(error = %err, "invocation log not stored"),
        }
    }
    if let Err(err) = store
        .db()
        .record_invocation_with_assets(
            Some(&store.paths().assets),
            sealed_log.as_ref(),
            plan,
            result,
            env_audit,
        )
        .await
    {
        tracing::warn!(invocation_id = %plan.invocation_id, error = %err, "invocation not recorded");
    }
    if let Err(err) = store
        .db()
        .record_invocation_inside(&plan.invocation_id, inside_columns)
        .await
    {
        tracing::warn!(
            invocation_id = %plan.invocation_id,
            error = %err,
            "invocation inside columns not recorded"
        );
    }
    let a_store = (sealed_log.is_none() && (session.is_some() || req.publish_node_events))
        .then(|| (store.asset_store().as_ref() as &dyn AssetStore, node_id));
    let _ = store
        .db()
        .event_store()
        .finish_invocation_stream(&plan.invocation_id, a_store)
        .await;
    // An asset worker's files are kept once its check passed (never for a trial run).
    if let (true, None, Some(look)) = (work, result.error_class, look) {
        asset_collector::keep(store, plan, look).await?;
    }
    let Some(session_id) = session else {
        return Ok(());
    };
    // A flow node's work asks for no output kind: its agent's own Text files are still the
    // session's documents (DOCUMENTS-04).
    let contract = contract.or(work.then_some(&plan.agent_snapshot.output_contract));
    if let (Some(turn_id), Some(OutputContract::Text { expected_files }), None) =
        (&plan.turn_id, contract, result.error_class)
    {
        for rel in expected_files.iter().filter(|r| is_safe_relative_path(r)) {
            // Never through a link, never .git or .prometheon, only a plain file of a sane size:
            // an agent must not be able to turn a declared document into a copy of a secret.
            let path =
                match crate::session_storage::checked(&plan.invocation.working_dir, rel).await {
                    Ok(path) => path,
                    Err(why) => {
                        tracing::warn!(%rel, %why, "declared document not recorded");
                        continue;
                    }
                };
            match tokio::fs::symlink_metadata(&path).await {
                Ok(meta) if meta.is_file() && meta.len() <= MAX_DOCUMENT_BYTES => {}
                Ok(_) => {
                    tracing::warn!(%rel, "declared document is not a plain file under 1 MiB; not recorded");
                    continue;
                }
                Err(_) => continue,
            }
            let Ok(text) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            let record = ArtifactRecord {
                id: format!("art_{}", uuid::Uuid::new_v4().simple()),
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                card_id: plan.card_id.clone(),
                chat_id: None,
                invocation_id: Some(plan.invocation_id.clone()),
                producer: node_id.to_string(),
                iteration: plan.iteration,
                name: rel.rsplit('/').next().unwrap_or(rel).to_owned(),
                relative_path: rel.clone(),
                artifact_type: ArtifactType::Document,
                mime: classify_file(&path).1.to_owned(),
                blake3_hash: Blake3Hash::new(String::new()),
                size_bytes: 0,
                created_at_utc_ms: now_utc_ms(),
            };
            let (db, assets) = (store.db(), &store.paths().assets);
            match db.store_text_with_64k_offload(assets, record, &text).await {
                Ok(s) => {
                    emit(
                        events,
                        scoped_inv_ev(
                            session_id,
                            plan,
                            SessionEvent::ArtifactCreated { artifact: s.record },
                        ),
                    )
                    .await?;
                }
                Err(err) => tracing::warn!(error = %err, "text output artifact not stored"),
            }
        }
    }
    for u in &result.usage {
        let event = SessionEvent::UsageRecorded {
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            harness_id: plan.agent_snapshot.provider.clone(),
            usage: u.usage,
            agent_id: Some(plan.agent_id.clone()),
            model: Some(u.model.clone()),
            cached_input_tokens: Some(u.cached_input_tokens),
            reasoning_tokens: Some(u.reasoning_tokens),
            cost_usd: u.cost_usd,
        };
        let new = scoped_inv_ev(session_id, plan, event);
        emit(events, new).await?;
    }
    let raw_out = result
        .final_text
        .as_deref()
        .or(result.error_message.as_deref());
    let summary = raw_out
        .map(crate::event_store::preview_240)
        .filter(|s| !s.is_empty());
    let finished = SessionEvent::InvocationFinished {
        invocation_id: plan.invocation_id.clone(),
        run_id: run_id.clone(),
        node_id: node_id.clone(),
        succeeded: result.error_class.is_none(),
        duration_ms: result.duration_ms,
        error_class: result.error_class,
        output_summary: summary,
    };
    emit(events, scoped_inv_ev(session_id, plan, finished)).await
}

pub(super) fn scoped_inv_ev(sid: &SessionId, p: &InvocationPlan, ev: SessionEvent) -> NewEvent {
    let sc = (Some(&p.run_id), p.turn_id.as_ref(), p.card_id.as_ref());
    crate::event_store::scoped_ev(sid, sc, ev)
        .with_node(p.node_id.clone())
        .with_invocation(&p.invocation_id)
}

#[cfg(test)]
mod tests {
    use flow_contracts::TokenUsage;
    use flow_contracts::projects_agents::LoopGuardConfig;
    use flow_harnesses::classes::CodexHarness;

    use super::*;

    /// Feeds codex exec lines through its parser into a guard and returns the verdict.
    fn codex_guard(rounds: usize, edit: bool, output: impl Fn(usize) -> String) -> GuardVerdict {
        let caps = CodexHarness.harness_capabilities();
        let app = AppSettings::default();
        let cfg = LoopGuardConfig::default();
        let mut t = LoopGuardTracker::new(LoopGuardSettings::new(&cfg, &app, vec![], &caps), 0);
        for i in 0..rounds {
            let item = |kind: &str, extra: &str| {
                format!(
                    r#"{{"type":"item.{kind}","item":{{"id":"c{i}","type":"command_execution","command":"cargo test"{extra}}}}}"#
                )
            };
            let done = format!(r#","aggregated_output":"{}","exit_code":1"#, output(i));
            let mut lines = vec![item("started", ""), item("completed", &done)];
            if edit {
                lines.push(format!(r#"{{"type":"item.completed","item":{{"id":"f{i}","type":"file_change","changes":[{{"path":"src/lib.rs","kind":"update"}}],"status":"completed"}}}}"#));
            }
            for line in lines {
                for event in CodexHarness.parse_stream_line(&line, StreamSource::Stdout) {
                    t.observe(guard_signal(&event), 0);
                }
            }
        }
        t.check(0)
    }

    #[test]
    fn a_total_usage_report_keeps_earlier_attempts_usage() {
        let entry = |model: &str, input_tokens| InvocationModelUsage {
            model: model.to_owned(),
            usage: TokenUsage {
                input_tokens,
                output_tokens: 1,
            },
            cached_input_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            cost_usd: None,
        };
        let mut trace = Trace::default();
        trace.record_usage(entry("m", 5), UsageReplace::Model);
        trace.record_usage(entry("m", 10), UsageReplace::Model);
        // The second attempt starts here: an unnamed whole-attempt Total replaces all models
        // of the second attempt without touching the first attempt.
        trace.attempt_usage_from = trace.usage.len();
        trace.record_usage(entry("m-sub", 20), UsageReplace::None);
        trace.record_usage(entry("m", 30), UsageReplace::Attempt);
        let sum: u64 = trace.usage.iter().map(|u| u.usage.input_tokens).sum();
        assert_eq!(sum, 40);
    }

    #[test]
    fn a_codex_test_edit_loop_never_trips_but_identical_runs_do() {
        assert_eq!(
            codex_guard(8, true, |_| "1 failed".into()),
            GuardVerdict::Clear
        );
        // Same command, new output each time: the run moved.
        let changing = codex_guard(8, false, |i| format!("{} failed", 8 - i));
        assert_eq!(changing, GuardVerdict::Clear);
        let same = codex_guard(6, false, |_| "1 failed".into());
        assert!(matches!(same, GuardVerdict::Stuck(_)), "{same:?}");
    }

    #[test]
    fn mask_serde_by_value_preserves_clean_values_and_redacts_secrets() {
        let clean = vec!["plain output".to_owned()];
        assert_eq!(mask_serde(clean.clone()), clean);
        let secret = format!("{}{}", "sk-", "a1".repeat(12));
        let masked = mask_serde(vec![format!("token={secret}")]);
        assert!(!masked[0].contains(&secret), "{masked:?}");
    }

    #[test]
    fn take_attempts_usage_splits_multi_and_empty_attempts_without_cloning() {
        let entry = |model: &str, input_tokens| InvocationModelUsage {
            model: model.to_owned(),
            usage: TokenUsage {
                input_tokens,
                output_tokens: 1,
            },
            cached_input_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            cost_usd: None,
        };
        let mut trace = Trace::default();
        trace.attempt_starts.push(AttemptStart {
            from: 0,
            harness: HarnessId::new("claude"),
            model: "m1".to_owned(),
            cli_says: None,
            billing_variable: false,
        });
        trace.record_usage(entry("m1", 10), UsageReplace::None);
        trace.record_usage(entry("m1", 20), UsageReplace::None);
        // Empty attempt (0 usage entries recorded).
        trace.attempt_starts.push(AttemptStart {
            from: trace.usage.len(),
            harness: HarnessId::new("codex"),
            model: "m2".to_owned(),
            cli_says: None,
            billing_variable: true,
        });
        // Third attempt records 1 entry.
        trace.attempt_starts.push(AttemptStart {
            from: trace.usage.len(),
            harness: HarnessId::new("gemini"),
            model: "m3".to_owned(),
            cli_says: None,
            billing_variable: false,
        });
        trace.record_usage(entry("m3", 30), UsageReplace::None);

        let attempts = trace.take_attempts_usage();
        assert_eq!(attempts.len(), 3);
        assert_eq!(attempts[0].usage.len(), 2);
        assert_eq!(attempts[1].usage.len(), 0);
        assert_eq!(attempts[2].usage.len(), 1);
        assert_eq!(attempts[2].usage[0].usage.input_tokens, 30);
        assert!(trace.usage.is_empty());
        assert!(trace.attempt_starts.is_empty());
    }
}

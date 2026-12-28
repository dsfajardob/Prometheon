#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The one place a work or consult invocation runs: capped tools and budgets, a tool ticket per
//! attempt, a final output check with one same-session repair, and the trace kept in the
//! workspace store and CAS (HC8). Failures end as an error class, never as an `Err`. A live
//! loop and stall guard stops an attempt that is stuck: it is tried once more with a hint, then
//! moved to a fallback (never for a judge) or ended as stuck.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use flow_contracts::catalog::LoginProbeStatus;
use flow_contracts::{
    harness::{AdapterErrorClass as Class, HarnessDetection, LoginState},
    projects_agents::SubmitOutputPayload,
    session_runtime::*,
    traits::ToolAccess,
    *,
};
use flow_engine::{
    SubRunChange,
    asset_collection::asset_problem_findings,
    fallback::{
        FallbackAction, FallbackChoice, FallbackContext, FallbackHarnessFacts, FallbackNeeds,
        FallbackSignal, LimitWhy, decide_fallback_action, limit_why_for,
    },
    invocation_rules::{
        aggregate_usage_by_model, classify_invocation_outcome, effective_tool_grants,
        effective_tool_permissions, may_consult, remaining_timeout,
    },
    loop_guard::{GuardSignal, GuardVerdict, LoopGuardSettings, LoopGuardTracker},
    mask_json_text, mask_secrets, measure_prompt_bundle,
    output_checks::{RepairDecision, decide_repair},
    secret_mask::MaskedStream,
};
use flow_git_cas::GitWorktreeDriver;
use flow_harnesses::{
    runner::StreamSummary,
    tool_transport::{ToolRunPlan, plan_coordinator_run, plan_tool_run},
};
use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{
    AgentToolService, HarnessDetectionCache, ToolContext, WorkspaceStore,
    asset_collector::{self, AssetLook, AssetScope},
    coordinator_tools::{CoordinatorChatRef, CoordinatorScope},
    env_policy::{EnvFor, StartupEnvironment, workspace_process_env},
    event_store::WorkspaceEventStore,
    inside_db::InvocationInsideColumns,
    inside_fold::{InsidePersistContext, InsideTracker, inside_note, new_sub_run_id},
    limit_holds::{LimitHoldScheduler, Resume},
    live_progress::{LIVE_INPUT_SLOTS, LiveInput, LiveProgress, telemetry_note},
    output_probe::{OutputProbeAdapter, OutputProbeRequest},
    prompt_parts_db::PromptPartsWrite,
    settings::settings_file_path,
    trial_runs::classify_file,
};

/// The largest declared document a work invocation records.
const MAX_DOCUMENT_BYTES: u64 = 1024 * 1024;

/// How long the linked folder's check command may run in the final output check.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the ticket outlives the time budget, so a late tool call is refused, not lost.
const TICKET_GRACE: Duration = Duration::from_secs(30);
/// How often the guard looks at a silent attempt.
const GUARD_TICK: Duration = Duration::from_secs(10);
/// How long a CLI that accepted `ask_user` is given to emit its final stream lines and exit on its
/// own before its attempt is stopped cleanly.
const ASK_STOP_GRACE: Duration = Duration::from_secs(3);

/// What the caller knows about the node besides the plan.
#[derive(Clone, Debug)]
pub struct InvocationRequest {
    pub plan: InvocationPlan,
    /// The node's owned paths, handed to the Code check as evidence.
    pub owned_paths: Option<Vec<String>>,
    /// The linked folder's check command.
    pub check_command: Option<String>,
    /// Whether the runner publishes the node's state and sealed log itself (sessions and
    /// consults). A flow run's coordinator owns its nodes' events, so its bridge passes `false`.
    pub publish_node_events: bool,
    pub cancel: CancellationToken,
    /// A session chat reply: its CLI is given the coordinator's tool server when it declares
    /// commands. `None` for every other run.
    pub coordinator: Option<CoordinatorReply>,
}

/// A coordinator run's session, the served commands its agent declares and, for a chat reply,
/// the message it answers (`None`: its commands' notes go to no chat).
#[derive(Clone, Debug)]
pub struct CoordinatorReply {
    pub session_id: SessionId,
    pub commands: Vec<CoordinatorCommandKind>,
    pub chat: Option<CoordinatorChatRef>,
}

/// Runs invocations. Harness classes come from a swappable [`HarnessRegistry`] and processes
/// from a swappable [`HarnessAdapter`], so tests run scripted fakes through the same path.
#[derive(Clone)]
pub struct InvocationRunner {
    pub harnesses: Arc<dyn HarnessRegistry>,
    pub adapter: Arc<dyn HarnessAdapter>,
    pub tools: AgentToolService,
    pub endpoint: ToolEndpoint,
    pub helper: PathBuf,
    /// The app's data folder, read for the stall thresholds; `None` uses the defaults.
    pub data_dir: Option<PathBuf>,
    /// Records limit hits and lets held work wait for its CLI; `None`: held work fails at once.
    pub holds: Option<LimitHoldScheduler>,
    /// The daemon's detected CLIs: every CLI runs from the path detection found for it (one not
    /// found does not run), and a fallback that is not installed or is signed out is never
    /// chosen. `None`: no CLI runs at all.
    pub detection: Option<HarnessDetectionCache>,
    /// The run environment catalog in effect: with the project's rules, read at each attempt,
    /// it decides which of the user's variables the CLI and a check command inherit.
    pub environment: Arc<StartupEnvironment>,
}

type Failure = (Class, String);

/// Where one attempt starts in the usage list, the CLI and model it ran on, the billing word its
/// CLI said and whether a ticked billing variable was passed to it.
struct AttemptStart {
    from: usize,
    harness: HarnessId,
    model: String,
    cli_says: Option<BillingClass>,
    billing_variable: bool,
}

/// Everything an invocation's streams said, across its attempts (`turns*`: this attempt only).
#[derive(Default)]
struct Trace {
    raw: Vec<u8>,
    summary: StreamSummary,
    usage: Vec<InvocationModelUsage>,
    session_id: Option<String>,
    reasoning: String,
    first_output_at: Option<i64>,
    turns: u32,
    turns_exceeded: bool,
    /// Where the current attempt's entries start in `usage`: a Total report replaces only these.
    attempt_usage_from: usize,
    records: Vec<OutputValidationRecord>,
    /// Why the guard stopped this attempt.
    stuck: Option<StuckDetails>,
    /// When the last attempt's CLI said its quota comes back, if it said.
    reset_at: Option<i64>,
    /// Which of the user's variables the last started CLI was given and which were held back.
    env_audit: Option<EnvAuditSummary>,
    /// How the CLI said the run is paid (FTR-PRICING), its class only: the current CLI's, as
    /// a switch to another CLI forgets what the one before said.
    billing: Option<BillingClass>,
    /// Where each attempt's entries start in `usage`, with the CLI and model it ran on and
    /// what that CLI said about billing.
    attempt_starts: Vec<AttemptStart>,
    /// The changes a chat reply's commands made so far, across its attempts.
    coordinator_changes: u32,
    /// Whether the chat was told that the reply runs without its commands.
    commands_unreached: bool,
    /// Whether the CLI exited cleanly on its own after recording an `ask_user` asking.
    asked_clean_exit: bool,
    /// The live picture of the invocation, sent as progress frames (FTR-LIVE).
    live: Box<LiveProgress>,
    /// The sub-agents of the invocation across attempts (FTR-INSIDE).
    inside: Box<InsideTracker>,
    /// What the last look under an asset worker's output paths found, kept once it passed.
    asset_look: Option<AssetLook>,
    /// Which counts (input, output) the CLI's session record gave when its interim usage was
    /// kept: those were reported, even when its stream gave none.
    record_reported: (bool, bool),
    /// The plan windows read and not kept yet, and the last one taken of each (FTR-METER).
    windows: (Vec<PlanWindowReading>, Vec<PlanWindowReading>),
    /// The window the CLI named in its last limit hit (its own name for it).
    limit_window: Option<String>,
}

/// What the CLI reported of the invocation's usage (FTR-USAGE). The counts are the sums kept in
/// `usage` (sub-agents' tokens in them once, per their accounting); a count stays "not reported"
/// when neither the stream nor the session record held it. Sub-agents' counts alone do not make
/// it reported: without the CLI's own count the sum would fall short, and must not read as whole.
fn reported_usage<'a>(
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
enum UsageReplace {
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
struct Watch {
    tracker: LoopGuardTracker,
    guard_settings: LoopGuardSettings,
    db: crate::WorkspaceDb,
    assets_dir: PathBuf,
    events: Arc<WorkspaceEventStore>,
    plan: (RunId, NodeId, String, Option<SessionId>),
    scope: (Option<TurnId>, Option<CardId>),
    started: Instant,
    last: Option<(StuckReason, u32, NonZeroU32, Option<String>)>,
    /// The live picture's limits and time budget clock, whether an output check follows the
    /// CLI, and the `task_progress` calls and open questions of the attempt's ticket.
    budgets: (InvocationBudgets, Instant),
    checks: bool,
    live: mpsc::Receiver<LiveInput>,
    /// Told after plan readings are saved; `None` without a hold scheduler (some tests).
    plans: Option<LimitHoldScheduler>,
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
                let now = (reason, count, limit, tool_name);
                if self.last.as_ref() != Some(&now) {
                    let (reason, count, limit, tool_name) = now.clone();
                    self.last = Some(now);
                    self.warn(reason, count, limit, tool_name).await;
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
        tool_name: Option<String>,
    ) {
        let (run_id, node_id, invocation_id, session) = self.plan.clone();
        let warning = GuardWarningEvent {
            run_id: run_id.clone(),
            node_id,
            invocation_id,
            reason,
            count,
            limit,
            at_utc_ms: now_utc_ms(),
            tool_name,
        };
        let event = NewEvent::run(run_id, session, RunEvent::GuardWarning(warning));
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

/// A window read again without a change is kept once more after this, so its read time (and
/// whether it is stale) stays true on a long run without a row per line.
const WINDOW_REFRESH_MS: i64 = 5 * 60_000;

impl Trace {
    /// Takes a plan window the current attempt's CLI printed: kept when it says something new,
    /// or to refresh its read time; a repeat is dropped.
    fn note_window(&mut self, sample: &PlanWindowSample, source: PlanReadingSource) {
        let Some(harness) = self.attempt_starts.last().map(|a| a.harness.clone()) else {
            return;
        };
        let now = now_utc_ms();
        let same = |r: &PlanWindowReading, harness: &HarnessId| {
            r.harness_id == *harness && r.sample.window_key == sample.window_key
        };
        let (pending, taken) = &mut self.windows;
        let last = taken.iter().find(|r| same(r, &harness));
        let fresh = last.is_some_and(|r| now.saturating_sub(r.read_at_utc_ms) < WINDOW_REFRESH_MS);
        if fresh && !flow_engine::plan_meter::is_change(last.map(|r| &r.sample), sample) {
            return;
        }
        let reading = PlanWindowReading {
            harness_id: harness,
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

    /// Each attempt's usage with the CLI and model it ran on, oldest first.
    fn attempts_usage(&self) -> Vec<crate::pricing_db::AttemptUsage> {
        let ends = (self.attempt_starts.iter().skip(1).map(|a| a.from))
            .chain(std::iter::once(self.usage.len()));
        (self.attempt_starts.iter().zip(ends))
            .map(|(a, to)| crate::pricing_db::AttemptUsage {
                harness: a.harness.clone(),
                model: a.model.clone(),
                cli_says: a.cli_says,
                billing_variable: a.billing_variable,
                usage: self
                    .usage
                    .get(a.from..to)
                    .map(<[_]>::to_vec)
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// A Total report replaces what the current attempt said (for that model when named, or for
    /// the whole attempt when unnamed), never what an earlier attempt used.
    fn record_usage(&mut self, entry: InvocationModelUsage, replace: UsageReplace) {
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
                    model: reported.clone().unwrap_or_else(|| model.to_owned()),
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
                self.session_id = Some(id.clone());
                self.billing = billing.or(self.billing);
                if let Some(attempt) = self.attempt_starts.last_mut() {
                    attempt.cli_says = billing.or(attempt.cli_says);
                }
            } else if let E::Conversation { conversation_id } = event {
                self.session_id = Some(conversation_id.clone());
            } else if let E::PlanWindow { sample } = event {
                self.note_window(sample, PlanReadingSource::Stream);
            } else if let E::LimitHit { kind, .. } = event {
                // A hit that names no window holds the CLI itself: it keeps no window.
                self.limit_window =
                    (kind != flow_contracts::plans::UNNAMED_LIMIT_KIND).then(|| kind.clone());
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
async fn consume(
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
    trace
        .inside
        .begin_attempt(&watch.plan.2, watch.guard_settings.clone());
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

/// The sub-agents setting a run's CLI is sent, and so the one its record keeps: a consult (a
/// question or a chat reply) asks for none, a work run what its layers say; either only when the
/// CLI offers the switch, else nothing is asked (`None`).
const fn sent_sub_agents(
    kind: InvocationKind,
    layers_say: Option<bool>,
    cli_offers_switch: bool,
) -> Option<bool> {
    let desired = match kind {
        InvocationKind::Consult => Some(false),
        InvocationKind::Work => layers_say,
    };
    flow_engine::invocation_sub_agents(desired, cli_offers_switch)
}

/// The agent's own contract when it is of the expected kind, else the plain one of that kind.
fn output_contract(plan: &InvocationPlan) -> Option<OutputContract> {
    let kind = plan.expected_output?;
    let own = &plan.agent_snapshot.output_contract;
    if own.kind() == kind {
        return Some(own.clone());
    }
    let plain = serde_json::json!({ "kind": kind, "expected_files": [], "accepted_mimes": [] });
    serde_json::from_value(plain).ok()
}

fn mask_serde<T: serde::Serialize + serde::de::DeserializeOwned + Clone>(val: &T) -> T {
    let Ok(raw) = serde_json::to_string(val) else {
        return val.clone();
    };
    match mask_json_text(&raw) {
        Cow::Borrowed(_) => val.clone(),
        Cow::Owned(masked) => serde_json::from_str(&masked).unwrap_or_else(|_| val.clone()),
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

fn classify_error(err: &ContractError) -> Class {
    let msg = err.to_string();
    if matches!(err, ContractError::Cancelled) {
        Class::Cancelled
    } else if msg.contains("local_server_unreachable") {
        Class::LocalServerUnreachable
    } else if msg.contains("tool_server_unreachable") {
        Class::ToolServerUnreachable
    } else {
        Class::InternalError
    }
}

async fn emit(events: &dyn EventStore, event: NewEvent) -> Result<(), String> {
    let stored = events.append(event).await;
    stored
        .map(drop)
        .map_err(|err| format!("An event could not be stored: {err}"))
}

/// The node's state, for published work invocations only: a consult runs for another node's
/// question, and a flow node's state is the coordinator's.
async fn node_state(
    events: &dyn EventStore,
    req: &InvocationRequest,
    status: NodeRunStatus,
    error: Option<String>,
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
        error,
        invocation_id: Some(plan.invocation_id.clone()),
    };
    let session = plan.session_id.clone();
    emit(events, NewEvent::run(plan.run_id.clone(), session, event)).await
}

/// Takes the invocation out of the store's running list when `run` ends, however it ends: a
/// panic or an early return never reaches the end of its stream, which does it otherwise.
struct ForgetRunning<'a>(&'a crate::event_store::WorkspaceEventStore, String);

impl Drop for ForgetRunning<'_> {
    fn drop(&mut self) {
        self.0.forget_running(&self.1);
    }
}

impl InvocationRunner {
    /// Runs `req.plan` once (plus at most one same-session repair) and records it in `store`.
    /// A quota or outage cut moves the work to the agent's next usable fallback (a consult once),
    /// keeping what the cut run changed as a patch; a judge waits for its CLI unless told not to.
    /// A stuck run keeps its patch and is tried once more on the same model with a hint; stuck
    /// again, it moves like a cut run (a judge never does) or ends as stuck. A flow node runs its
    /// prepared command line, which cannot carry the hint, so it ends as stuck at once.
    pub async fn run(&self, store: &WorkspaceStore, req: InvocationRequest) -> InvocationResult {
        let mut req = req;
        let _running = ForgetRunning(store.db().event_store(), req.plan.invocation_id.clone());
        let events: &dyn EventStore = store.db().event_store().as_ref();
        let (started_at, mut clock) = (now_utc_ms(), Instant::now());
        let mut tried_at = started_at;
        // The prompt is known before anything names the invocation: its parts are kept now, so
        // a live invocation answers them; the end counts them again for the model it ended on.
        record_prompt_parts(store, self.harnesses.as_ref(), &req.plan).await;
        let started = node_state(events, &req, NodeRunStatus::Running, None).await;
        let contract = output_contract(&req.plan);
        // An asset worker's files are looked at after each attempt: read before its CLI starts.
        let scope = asset_collector::scope_of(store, &req.plan).await;
        let (mut trace, mut output) = (Trace::default(), None);
        let mut execution = started.map_err(|msg| (Class::InternalError, msg));
        if execution.is_ok()
            && let Some(sid) = &req.plan.session_id
        {
            let p = &req.plan;
            let m = p
                .invocation
                .model
                .as_deref()
                .unwrap_or(&p.agent_snapshot.model);
            let ev = SessionEvent::InvocationStarted {
                invocation_id: p.invocation_id.clone(),
                kind: p.kind,
                run_id: p.run_id.clone(),
                node_id: p.node_id.clone(),
                agent_id: p.agent_id.clone(),
                turn_id: p.turn_id.clone(),
                card_id: p.card_id.clone(),
                iteration: p.iteration,
                harness_id: p.agent_snapshot.provider.clone(),
                model: (!m.is_empty()).then(|| m.to_owned()),
                expected_output: contract.as_ref().map(OutputContract::kind),
            };
            execution = emit(events, NewEvent::session(sid.clone(), None, ev))
                .await
                .map_err(|msg| (Class::InternalError, msg));
        }
        let mut moves = Moves::new(store, &req.plan).await;
        if execution.is_ok() {
            execution = moves.held_at_start(&req.plan);
        }
        if execution.is_ok() {
            self.resume_or_restart(store, &mut req, &mut moves).await;
        }
        let mut hinted = false;
        loop {
            if execution.is_ok() {
                let (c, out) = ((contract.as_ref(), scope.as_ref()), &mut output);
                tried_at = now_utc_ms();
                execution = self.attempts(store, &req, c, &mut trace, out, clock).await;
            }
            let Err((class, _)) = &execution else { break };
            let class = *class;
            let stuck = class == Class::Stuck;
            if stuck && req.publish_node_events && !std::mem::replace(&mut hinted, true) {
                moves.keep_patch(cut_back(store, &req.plan).await);
                retry_with_hint(&mut req.plan.invocation, trace.stuck.as_ref());
            } else {
                let (cut_on, agent) =
                    (req.plan.agent_snapshot.provider.clone(), &req.plan.agent_id);
                let found = limit_why_for(class);
                let why = found.filter(|_| req.publish_node_events);
                // The hit as the CLI reported it, for the Plans page (FTR-METER): a quota limit
                // of an attempt that ran, whoever started it. A server that did not answer is
                // no limit.
                if let (Some(LimitWhy::Quota), false) = (found, moves.starting) {
                    let hit = ProviderLimitEvent {
                        harness_id: cut_on.clone(),
                        window_key: trace.limit_window.take(),
                        message: Some("quota".to_owned()),
                        resets_at_utc_ms: trace.reset_at,
                        hit_at_utc_ms: now_utc_ms(),
                        invocation_id: Some(req.plan.invocation_id.to_string()),
                        session_id: req.plan.session_id.clone(),
                        tokens_before: None,
                    };
                    match crate::plans_db::record_limit(store.db().pool(), &hit).await {
                        Ok(()) => self
                            .holds
                            .iter()
                            .for_each(LimitHoldScheduler::plans_changed),
                        Err(err) => {
                            tracing::warn!(error = %err, "limit hit not kept for the Plans page")
                        }
                    }
                }
                if let (Some(holds), Some(why), false) = (&self.holds, why, moves.starting) {
                    let reset = trace.reset_at.take();
                    holds
                        .record_hit(store, agent, &cut_on, why, tried_at, reset)
                        .await;
                    if let Some(sid) = &req.plan.session_id {
                        let ev = SessionEvent::LimitHit {
                            harness_id: cut_on.clone(),
                            reset_at_utc_ms: reset,
                            detail: Some(format!("{why:?}").to_lowercase()),
                        };
                        let _ = emit(events, scoped_inv_ev(sid, &req.plan, ev)).await;
                    }
                }
                if let (None, Some(cache)) = (&moves.detected, &self.detection) {
                    moves.detected = Some(cache.get().await);
                }
                let next = self.next_target(&req, &mut moves, class);
                if next.is_none() && stuck {
                    moves.keep_patch(cut_back(store, &req.plan).await);
                }
                let Some((to, entry)) = next else {
                    let work = why.is_some() && req.plan.kind == InvocationKind::Work;
                    let Some(holds) = self.holds.as_ref().filter(|_| work) else {
                        break;
                    };
                    let (id, waited) = (&req.plan.invocation_id, Instant::now());
                    let resume = holds.wait(store, id, agent, &cut_on, &req.cancel).await;
                    match resume {
                        None => {
                            let msg = "Cancelled while waiting for its CLI.".to_owned();
                            execution = Err((Class::Cancelled, msg));
                            break;
                        }
                        Some(Resume::Primary) => {}
                        Some(Resume::Switch(entry)) => {
                            moves.reason = Some(class);
                            moves.count = moves.count.saturating_add(1);
                            let fallbacks = (req.plan.agent_snapshot.fallbacks.as_ref())
                                .map_or(&[][..], FallbackList::entries);
                            moves.current =
                                choice_of(&moves.meant, fallbacks, &entry).unwrap_or(moves.current);
                            (trace.session_id, trace.billing) = (None, None);
                            self.switch_to(&mut req.plan, entry);
                        }
                    }
                    clock += waited.elapsed();
                    moves.keep_patch(cut_back(store, &req.plan).await);
                    (execution, output) = (Ok(()), None);
                    trace.records.clear();
                    continue;
                };
                if let (Some(holds), Some(_)) = (&self.holds, why) {
                    holds.note_moved(&cut_on, &req.plan.agent_id);
                }
                moves.keep_patch(cut_back(store, &req.plan).await);
                (moves.reason, moves.current) = (Some(class), to);
                moves.count = moves.count.saturating_add(1);
                trace.billing = None;
                self.switch_to(&mut req.plan, entry);
            }
            (execution, output) = (Ok(()), None);
            trace.session_id = None;
            trace.records.clear();
        }
        let plan = &req.plan;
        let class = execution.as_ref().map_err(|(class, _)| *class).copied();
        // An asset worker is held to its look even where nothing else is expected of it.
        let expected = (plan.expected_output).or(scope.as_ref().map(|_| OutputKind::Asset));
        let outcome = classify_invocation_outcome(class, expected, &trace.records);
        let error_message = match &execution {
            Err((_, message)) => Some(message.clone()),
            Ok(()) => outcome.error_class().map(|_| {
                let last = trace
                    .records
                    .last()
                    .map_or(&[][..], |r| r.errors.as_slice());
                let errors: Vec<&str> = last.iter().map(|f| f.message.as_str()).collect();
                format!("Output contract not met: {}", errors.join("; "))
            }),
        };
        let harness_id = &plan.agent_snapshot.provider;
        let usage = aggregate_usage_by_model(trace.usage.iter().map(|u| (harness_id, u)));
        let structured = (self.harnesses.get(harness_id))
            .is_some_and(|b| b.harness_capabilities().structured_stream);
        let reported = reported_usage(&trace, usage.iter().map(|(_, u)| u), structured);
        // A cut run's usage, and a failed run's that holds an interim count, may fall short.
        let incomplete = (!trace.asked_clean_exit
            && matches!(
                outcome.error_class(),
                Some(Class::Timeout | Class::Cancelled | Class::Stuck)
            ))
            || (outcome.error_class().is_some() && trace.live.interim_kept());
        let stuck = (outcome.error_class() == Some(Class::Stuck))
            .then(|| trace.stuck.clone())
            .flatten()
            .map(|details| StuckDetails {
                patch_artifact_id: moves.patch.clone(),
                previous_patch_artifact_ids: moves.previous_patches.clone(),
                ..details
            })
            .map(|s| mask_serde(&s));
        let mut result = InvocationResult {
            invocation_id: plan.invocation_id.clone(),
            error_class: outcome.error_class(),
            error_message: error_message.map(|m| mask_secrets(&m).into_owned()),
            started_at_utc_ms: started_at,
            first_output_at_utc_ms: trace.first_output_at,
            duration_ms: u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX),
            cli_session_id: trace
                .session_id
                .as_deref()
                .map(|s| mask_secrets(s).into_owned()),
            final_text: Some(trace.summary.text.clone())
                .filter(|t| !t.is_empty())
                .map(|t| mask_secrets(&t).into_owned()),
            reasoning_text: Some(trace.reasoning.clone())
                .filter(|t| !t.is_empty())
                .map(|t| mask_secrets(&t).into_owned()),
            output_validation: mask_serde(&trace.records),
            usage: usage
                .into_iter()
                .map(|(_, mut u)| {
                    u.model = mask_secrets(&u.model).into_owned();
                    u
                })
                .collect(),
            meant_harness_id: moves.reason.map(|_| moves.meant.harness_id.clone()),
            meant_model: moves
                .reason
                .map(|_| mask_secrets(&moves.meant.model).into_owned()),
            moved_reason: moves.reason,
            attempt: None,
            usage_incomplete: incomplete.then_some(true),
            cut_patch_artifact_id: moves.patch.clone(),
            stuck,
            reported: Some(reported),
            cost: None,
        };
        let audit = trace.env_audit.as_ref();
        let dir = self.data_dir.clone();
        let attempts = trace.attempts_usage();
        let moved = (attempts.iter()).any(|a| {
            a.harness != plan.agent_snapshot.provider || a.model != plan.agent_snapshot.model
        });
        result.cost = Some(if moved {
            crate::pricing_db::run_cost_by_attempt(dir, &attempts).await
        } else {
            crate::pricing_db::run_cost(dir, plan, &result, trace.billing, audit).await
        });
        let inside_ctx = InsidePersistContext {
            run_id: &plan.run_id,
            node_id: &plan.node_id,
            invocation_id: &plan.invocation_id,
            session_id: plan.session_id.as_ref(),
            turn_id: plan.turn_id.as_ref(),
            card_id: plan.card_id.as_ref(),
        };
        trace
            .inside
            .emit_left_running_events(events, &inside_ctx)
            .await;
        let inside_usage = trace
            .inside
            .usage_or_default(self.harnesses.sub_agent_token_accounting(harness_id));
        let inside_columns = InvocationInsideColumns {
            sub_agent_count: Some(inside_usage.sub_agents),
            accounting: Some(inside_usage.accounting),
            // What the CLI was asked, not the raw plan: a CLI with no switch was asked nothing.
            sub_agents_setting: sent_sub_agents(
                plan.kind,
                plan.invocation.sub_agents,
                (self.harnesses.get(harness_id))
                    .is_some_and(|b| b.harness_capabilities().sub_agents),
            ),
            processes_more: trace.inside.processes_more(),
        };
        let traced = (
            trace.raw.as_slice(),
            trace.env_audit.as_ref(),
            trace.asset_look.as_ref(),
        );
        let mut stored = persist(
            store,
            events,
            &req,
            contract.as_ref(),
            &result,
            traced,
            &inside_columns,
        )
        .await;
        record_prompt_parts(store, self.harnesses.as_ref(), plan).await;
        if let Some(payload) = &output
            && let Err(err) = store
                .db()
                .record_invocation_output(&plan.invocation_id, payload)
                .await
        {
            tracing::warn!(invocation_id = %plan.invocation_id, error = %err, "output not recorded");
        }
        let status = match result.error_class {
            None => NodeRunStatus::Succeeded,
            Some(Class::Cancelled) => NodeRunStatus::Cancelled,
            Some(_) => NodeRunStatus::Failed,
        };
        if stored.is_ok() {
            stored = node_state(events, &req, status, result.error_message.clone()).await;
        }
        if let Err(message) = stored {
            // A lost event fails the invocation, as a lost event fails a flow run.
            result.error_class = Some(Class::InternalError);
            result.error_message = Some(mask_secrets(&message).into_owned());
        }
        result
    }

    /// The attempts on the current target: the first and, when its output (or an asset
    /// worker's look) fails the check, one same-session repair.
    async fn attempts(
        &self,
        store: &WorkspaceStore,
        req: &InvocationRequest,
        (contract, scope): (Option<&OutputContract>, Option<&AssetScope>),
        trace: &mut Trace,
        output: &mut Option<SubmitOutputPayload>,
        clock: Instant,
    ) -> Result<(), Failure> {
        let mut repair = None;
        // The check command inherits what the project's rules for checks pass, read now.
        let check_env = match req.check_command.as_deref().map(str::trim) {
            Some(cmd) if !cmd.is_empty() && contract.is_some() => {
                let check = EnvFor {
                    scope: EnvScope::Check,
                    agent_id: None,
                    keep_names: &[],
                    own_names: &[],
                    harness: None,
                    only: None,
                };
                Box::pin(self.process_env(store, check)).await?.passed
            }
            Some(_) | None => Vec::new(),
        };
        for attempt in [1, 2].into_iter().filter_map(NonZeroU32::new) {
            let fix = repair.take();
            let submitted = match self.attempt(store, req, contract, fix, trace, clock).await {
                Ok(submitted) => submitted,
                Err(err) => {
                    if invocation_asked(store.db(), &req.plan.invocation_id).await {
                        *output = None;
                        trace.records.clear();
                    }
                    return Err(err);
                }
            };
            *output = submitted.clone().or(output.take());
            if contract.is_none() && scope.is_none() {
                break;
            }
            let checked = (submitted.as_ref(), check_env.as_slice());
            let (record, look) = final_check(req, (contract, scope), checked, attempt).await;
            trace.asset_look = look;
            let decision = decide_repair(&record);
            trace.records.push(record);
            match decision {
                RepairDecision::Retry { message } => repair = Some(message),
                RepairDecision::Accept | RepairDecision::InvalidOutput { .. } => break,
            }
        }
        Ok(())
    }

    /// Which of the user's variables a process for `target` in `store`'s workspace inherits,
    /// under the project's rules read now. Boxed: it lives across the attempt's awaits.
    async fn process_env(
        &self,
        store: &WorkspaceStore,
        target: EnvFor<'_>,
    ) -> Result<Box<EnvAuditSummary>, Failure> {
        let (catalog, root) = (&self.environment.catalog, &store.paths().workspace_root);
        let registry = Some(self.harnesses.as_ref());
        let audit = workspace_process_env(catalog, registry, root, &target).await;
        audit
            .map(Box::new)
            .map_err(|msg| (Class::InternalError, msg))
    }

    /// What the fallback rules know about one harness. Without `detected`, a registered harness
    /// counts as installed and its sign-in as unknown.
    fn facts(
        &self,
        id: &HarnessId,
        held: &[(HarnessId, LimitWhy)],
        detected: Option<&[HarnessDetection]>,
    ) -> FallbackHarnessFacts {
        let backend = self.harnesses.get(id);
        let found = detected.map(|all| all.iter().find(|d| &d.harness_id == id));
        let login = match found.flatten().map(|d| d.login) {
            Some(LoginState::SignedIn) => LoginProbeStatus::LoggedIn,
            Some(LoginState::SignedOut) => LoginProbeStatus::LoggedOut,
            Some(LoginState::Unknown) | None => LoginProbeStatus::Unknown,
        };
        let installed = found.is_none_or(|d| d.is_some_and(|d| d.installed));
        FallbackHarnessFacts {
            harness_id: id.clone(),
            capabilities: (backend.as_ref())
                .map(|b| b.harness_capabilities())
                .unwrap_or_default(),
            models: (self.harnesses.descriptor(id))
                .map(|d| d.models)
                .unwrap_or_default(),
            installed: installed && backend.is_some(),
            login,
            held: held.iter().find(|(h, _)| h == id).map(|(_, why)| *why),
        }
    }

    /// The target the work moves to after `class` cut it, or `None` when it stays (it was no
    /// limit, a judge waits, nothing usable is left, or the moves are spent). A run stuck again
    /// moves without holding its CLI; a judge never moves for it. A flow node runs its own
    /// prepared command line through the bridge, so it never moves here.
    fn next_target(
        &self,
        req: &InvocationRequest,
        moves: &mut Moves,
        class: Class,
    ) -> Option<(FallbackChoice, FallbackEntry)> {
        let (plan, snap) = (&req.plan, &req.plan.agent_snapshot);
        let fallbacks = snap
            .fallbacks
            .as_ref()
            .map_or(&[][..], FallbackList::entries);
        let signal = if std::mem::take(&mut moves.starting) {
            FallbackSignal::Starting {
                window_input_pct: None,
            }
        } else if class == Class::Stuck {
            FallbackSignal::Stuck
        } else {
            let why = limit_why_for(class)?;
            moves.held.push((snap.provider.clone(), why));
            FallbackSignal::Failed(class)
        };
        let cap = match plan.kind {
            InvocationKind::Consult => 1,
            InvocationKind::Work => fallbacks.len(),
        };
        if !req.publish_node_events || moves.count >= cap {
            return None;
        }
        let ids =
            std::iter::once(&moves.meant.harness_id).chain(fallbacks.iter().map(|e| &e.harness_id));
        let detected = moves.detected.as_deref();
        let facts: Vec<_> = ids
            .map(|id| self.facts(id, &moves.held, detected))
            .collect();
        let ctx = FallbackContext {
            primary_harness: &moves.meant.harness_id,
            fallbacks,
            current: moves.current,
            output_kind: (plan.expected_output).unwrap_or_else(|| snap.output_contract.kind()),
            fallback_when_judging: snap.fallback_when_judging,
            needs: FallbackNeeds {
                shell: plan.invocation.permissions.shell,
                agent_tools: !effective_tool_grants(plan.kind, &plan.grants)
                    .tools
                    .is_empty(),
                mcp_servers: !plan.invocation.mcp_servers.is_empty(),
            },
            harnesses: &facts,
        };
        match decide_fallback_action(&ctx, signal) {
            FallbackAction::Switch { to, .. } => {
                let entry = match to {
                    FallbackChoice::Primary => moves.meant.clone(),
                    FallbackChoice::Entry(i) => fallbacks.get(i)?.clone(),
                };
                Some((to, entry))
            }
            FallbackAction::Continue | FallbackAction::Hold { .. } => None,
        }
    }

    /// Points the plan at `entry`: its harness, model and effort, in a fresh CLI conversation
    /// (a session id of one CLI means nothing to another).
    fn switch_to(&self, plan: &mut InvocationPlan, entry: FallbackEntry) {
        let snap = &mut plan.agent_snapshot;
        if let Some(backend) = self.harnesses.get(&entry.harness_id) {
            snap.harness_class = backend.class_name().to_owned();
        }
        snap.provider = entry.harness_id;
        snap.model.clone_from(&entry.model);
        snap.effort.clone_from(&entry.effort);
        let inv = &mut plan.invocation;
        inv.model = Some(entry.model).filter(|m| !m.is_empty());
        inv.effort = entry.effort;
        inv.conversation = ConversationMode::Fresh;
        (inv.resume_session_id, inv.fork_session) = (None, None);
    }

    /// A held run that waited on the same CLI comes back with its CLI session: it resumes that
    /// session on the files as they were when the CLI can, otherwise it starts again cleanly
    /// from `start_ref` (its changes kept as a patch).
    async fn resume_or_restart(
        &self,
        store: &WorkspaceStore,
        req: &mut InvocationRequest,
        moves: &mut Moves,
    ) {
        let inv = &req.plan.invocation;
        if inv.resume_session_id.is_none()
            || !matches!(inv.conversation, ConversationMode::Resume { .. })
        {
            return;
        }
        let backend = self.harnesses.get(&req.plan.agent_snapshot.provider);
        let caps = backend
            .map(|b| b.harness_capabilities())
            .unwrap_or_default();
        if caps.session_resume || caps.resume {
            return;
        }
        moves.patch = cut_back(store, &req.plan).await;
        let inv = &mut req.plan.invocation;
        inv.conversation = ConversationMode::Fresh;
        (inv.resume_session_id, inv.fork_session) = (None, None);
    }

    /// One run of the harness: its tools capped, its ticket issued and revoked, its stream read.
    async fn attempt(
        &self,
        store: &WorkspaceStore,
        req: &InvocationRequest,
        contract: Option<&OutputContract>,
        repair: Option<String>,
        trace: &mut Trace,
        clock: Instant,
    ) -> Result<Option<SubmitOutputPayload>, Failure> {
        let (plan, budgets) = (&req.plan, &req.plan.budgets);
        let Some(remaining) = remaining_timeout(budgets, clock.elapsed()) else {
            let msg = format!("The {}s time budget is spent.", budgets.timeout_secs);
            return Err((Class::Timeout, msg));
        };
        let provider = &plan.agent_snapshot.provider;
        let Some(backend) = self.harnesses.get(provider) else {
            let msg = format!("No harness '{provider}' is registered.");
            return Err((Class::ProviderNotSupported, msg));
        };
        let consults = store.db().count_consults(&plan.invocation_id).await;
        let consults = consults.unwrap_or(u32::MAX); // fail closed
        let mut grants = effective_tool_grants(plan.kind, &plan.grants);
        if !may_consult(budgets, consults) {
            grants.tools.retain(|tool| *tool != AgentToolName::AskAgent);
            grants.ask_agents.clear();
        }
        let mut invocation = plan.invocation.clone();
        invocation.permissions = effective_tool_permissions(plan.kind, &invocation.permissions);
        invocation.sub_agents = sent_sub_agents(
            plan.kind,
            invocation.sub_agents,
            backend.harness_capabilities().sub_agents,
        );
        if let Some(message) = repair {
            invocation.prompt = match trace.session_id.clone() {
                Some(conversation_id) => {
                    invocation.resume_session_id = Some(conversation_id.clone());
                    invocation.conversation = ConversationMode::Resume { conversation_id };
                    message
                }
                None => format!("{}\n\n{message}", invocation.prompt),
            };
            let prompt = &invocation.prompt;
            invocation.stdin_prompt = invocation.stdin_prompt.as_ref().map(|_| prompt.clone());
        }
        let (b, ep) = (&*backend, &self.endpoint);
        // The CLI runs from where detection found it, never by its bare name from `PATH`; with
        // no detection at all, nothing runs.
        let detected = match &self.detection {
            Some(cache) => cache.binary(provider).await,
            None => None,
        };
        let Some(program) = detected else {
            let msg = format!(
                "{} is not installed on this computer. Install it, then refresh CLIs in Settings.",
                b.display_name()
            );
            return Err((Class::ProviderNotSupported, msg));
        };
        // An asset worker hands its files in as for an asset contract: checked when it ends.
        let own = &plan.agent_snapshot.output_contract;
        let worker = plan.kind == InvocationKind::Work
            && plan.agent_snapshot.asset_worker.is_some()
            && own.kind() == OutputKind::Asset;
        let catalog = match &self.data_dir {
            Some(dir) => crate::catalog_routes::read_catalog(dir).await.ok(),
            None => None,
        };
        let eff_model = invocation
            .model
            .as_deref()
            .unwrap_or(&plan.agent_snapshot.model);
        let supports_vision = crate::run_media::resolve_model_supports_vision(
            catalog.as_ref(),
            self.harnesses.as_ref(),
            provider,
            eff_model,
        );
        let ctx = ToolContext {
            invocation_id: plan.invocation_id.clone(),
            run_id: plan.run_id.clone(),
            node_id: plan.node_id.clone(),
            kind: plan.kind,
            session_id: plan.session_id.clone(),
            turn_id: plan.turn_id.clone(),
            card_id: plan.card_id.clone(),
            workspace_root: store.paths().workspace_root.clone(),
            working_dir: invocation.working_dir.clone(),
            asset_worker: (plan.agent_snapshot.asset_worker.clone()).map(|config| {
                let (agent_id, makes_pictures) = (
                    plan.agent_id.clone(),
                    b.harness_capabilities().asset_generation,
                );
                crate::asset_tools::AssetWorkerTools {
                    agent_id,
                    config,
                    makes_pictures,
                    supports_vision,
                }
            }),
            grants: grants.clone(),
            output_contract: (contract.cloned())
                .or_else(|| worker.then(|| own.clone()))
                .unwrap_or(OutputContract::Any),
        };
        let ttl = remaining.saturating_add(TICKET_GRACE);
        // A chat reply declaring commands gets the coordinator's tool server and ticket; when
        // neither can be had it runs without commands, its prompt says so and so does the chat.
        let reply = req.coordinator.as_ref().filter(|r| !r.commands.is_empty());
        let coordinated = reply.and_then(|reply| {
            let at = trace.coordinator_changes;
            self.coordinated(b, &invocation, reply, ctx.clone(), ttl, at)
        });
        if let (Some(reply), None) = (reply, &coordinated) {
            let note = crate::coordinator_runner::NO_COMMANDS_THIS_REPLY;
            invocation.system_prompt = format!("{}\n\n{note}", invocation.system_prompt);
            if !std::mem::replace(&mut trace.commands_unreached, true) {
                let id = &plan.invocation_id;
                Box::pin(crate::coordinator_runner::note_no_commands(
                    store, reply, id,
                ))
                .await;
            }
        }
        let (mut run, chat_ticket, scope) = match coordinated {
            Some((run, ticket, scope)) => (run, Some(ticket), Some(scope)),
            None => {
                let run = plan_tool_run(b, plan.kind, &invocation, &grants, ep, &self.helper);
                (run, None, None)
            }
        };
        run.command_line.program = program.to_string_lossy().into_owned();
        // Only the names the run environment filter passes reach the CLI; the run's own
        // variables (ids, scratch folder, tool server and ticket) are set after them. Kept: the
        // agent's own names and those the MCP servers wired into its work declare.
        let work = matches!(plan.kind, InvocationKind::Work);
        let servers = work
            .then_some(&invocation.mcp_servers)
            .into_iter()
            .flatten();
        // A plugin's server also lists the OS basics: those meet the project's rules instead.
        let keep: Vec<String> = (servers.flat_map(|server| &server.env_names))
            .filter(|name| !flow_harnesses::is_os_baseline_env(name))
            .cloned()
            .collect();
        let agent = EnvFor {
            scope: EnvScope::Agent,
            agent_id: Some(&plan.agent_id),
            keep_names: &keep,
            own_names: plan.agent_snapshot.env_names.as_deref().unwrap_or_default(),
            harness: Some(provider),
            only: None,
        };
        let env_audit = Box::pin(self.process_env(store, agent)).await?;
        run.command_line.env.inherit_only = Some(env_audit.passed.clone());
        // A ticket only when the run has a tool it could call with it: a granted one, a host
        // module's offered to this node for this kind of invocation, or a plugin's. A chat
        // reply has the coordinator's ticket or none.
        let kind = crate::plugin_modules::run_kind(plan.kind);
        let offered = (self.tools.host_modules).has_offers(&plan.run_id, &plan.node_id, kind);
        // A CLI without MCP reaches the plugins on for it through the helper, with this ticket.
        let plugins = !b.harness_capabilities().mcp
            && (self.tools.plugin_offers).has_offers(&plan.run_id, &plan.node_id, kind);
        let has_tools = !run.grants.tools.is_empty() || offered || plugins;
        let worker = has_tools && req.coordinator.is_none();
        let ticket = chat_ticket.or_else(|| worker.then(|| self.tools.issue(ctx, ttl)));
        let logs = store.paths().run_logs_dir(&plan.run_id);
        let hex = blake3::hash(plan.invocation_id.as_bytes()).to_hex();
        let log_name = format!("{}.{}.log", &hex[..16], trace.records.len() + 1);
        (trace.turns, trace.turns_exceeded, trace.stuck) = (0, false, None);
        trace.attempt_usage_from = trace.usage.len();
        let snap = &plan.agent_snapshot;
        trace.attempt_starts.push(AttemptStart {
            from: trace.usage.len(),
            harness: snap.provider.clone(),
            model: snap.model.clone(),
            cli_says: None,
            billing_variable: !env_audit.billing_passed.is_empty(),
        });
        let watch = self.watch(store, plan, backend.as_ref(), clock).await;
        let cancel = req.cancel.child_token();
        let (log_tx, log_rx) = mpsc::channel(256);
        let model = invocation.model.clone();
        let model = model.unwrap_or_else(|| plan.agent_snapshot.model.clone());
        let declared_accounting = self.harnesses.sub_agent_token_accounting(provider);
        let consumer = tokio::spawn(consume(
            log_rx,
            Arc::clone(&backend),
            budgets.max_turns,
            cancel.clone(),
            (model, declared_accounting),
            (std::mem::take(trace), watch),
        ));
        let harness_req = HarnessRequest {
            run_id: plan.run_id.clone(),
            node_id: plan.node_id.clone(),
            iteration: plan.iteration,
            harness_id: Some(provider.clone()),
            command_line: run.command_line,
            output_globs: Vec::new(),
            workdir: invocation.working_dir.clone(),
            scratch_dir: invocation.scratch_dir.clone(),
            log_file: logs
                .unwrap_or_else(|| invocation.scratch_dir.clone())
                .join(log_name),
            inputs: BTreeMap::new(),
            tool_access: ticket.clone().map(|ticket| ToolAccess {
                wiring: run.wiring,
                ticket,
            }),
        };
        let exec = self.adapter.execute(harness_req, log_tx, cancel.clone());
        tokio::pin!(exec);
        let mut timed_out = false;
        let executed = match tokio::time::timeout(remaining, &mut exec).await {
            Ok(executed) => executed,
            Err(_elapsed) => {
                timed_out = true;
                cancel.cancel();
                exec.await
            }
        };
        let submitted = ticket.and_then(|ticket| self.tools.revoke(&ticket));
        *trace = consumer.await.unwrap_or_default();
        trace.env_audit = Some(*env_audit);
        if let Some(scope) = scope {
            trace.coordinator_changes = scope.changes_made();
        }
        trace.reset_at = match &executed {
            Ok(HarnessOutcome {
                quota_status: QuotaStatus::Exhausted { reset_unix_ms, .. },
                ..
            }) => reset_unix_ms.and_then(|r| i64::try_from(r).ok()),
            Ok(_) | Err(_) => None,
        };
        if invocation_asked(store.db(), &plan.invocation_id).await {
            trace.asked_clean_exit = matches!(&executed, Ok(HarnessOutcome { exit_code: 0, .. }))
                && !cancel.is_cancelled();
            return Err((
                Class::Cancelled,
                "Asked the person and stopped for the answers.".to_owned(),
            ));
        }
        if timed_out {
            let msg = format!("Ran past its {}s time budget.", budgets.timeout_secs);
            Err((Class::Timeout, msg))
        } else if let Some(stuck) = &trace.stuck {
            let msg = match stuck.reason {
                StuckReason::RepeatedCalls => "It repeated the same tool calls without progress.",
                StuckReason::Silence => "It stayed silent for too long.",
            };
            Err((Class::Stuck, msg.to_owned()))
        } else if trace.turns_exceeded {
            let cap = budgets.max_turns.map_or(0, NonZeroU32::get);
            Err((Class::Timeout, format!("Used more than its {cap} turns.")))
        } else if req.cancel.is_cancelled() {
            Err((Class::Cancelled, "The invocation was cancelled.".to_owned()))
        } else {
            match executed {
                Ok(HarnessOutcome { exit_code: 0, .. }) => Ok(submitted),
                Ok(out) => {
                    let quota = matches!(out.quota_status, QuotaStatus::Exhausted { .. });
                    let class = if quota {
                        Class::RateLimit
                    } else {
                        Class::InternalError
                    };
                    let msg = format!("The CLI exited with status {}.", out.exit_code);
                    Err((class, msg))
                }
                Err(err) => Err((classify_error(&err), err.to_string())),
            }
        }
    }

    /// A chat reply's tool server and ticket, its scope starting at `changes` made; `None`
    /// when the CLI takes no MCP server or no ticket is issued (the session is not the run's).
    fn coordinated(
        &self,
        backend: &dyn CliHarnessBackend,
        invocation: &AgentInvocation,
        reply: &CoordinatorReply,
        ctx: ToolContext,
        ttl: Duration,
        changes: u32,
    ) -> Option<(ToolRunPlan, RunTicket, Arc<CoordinatorScope>)> {
        let base = self.endpoint.base_url.trim_end_matches('/');
        let url = format!("{base}{}", crate::coordinator_tools::COORDINATOR_MCP_PATH);
        let run = plan_coordinator_run(backend, invocation, &url, &self.helper)?;
        let scope = CoordinatorScope::new(
            reply.session_id.clone(),
            reply.chat.clone(),
            reply.commands.clone(),
            changes,
        );
        let ticket = self.tools.issue_coordinator(ctx, scope, ttl)?;
        let Some((_, scope)) = self.tools.coordinator_context(ticket.expose()) else {
            self.tools.revoke(&ticket);
            return None;
        };
        Some((run, ticket, scope))
    }

    /// The guard of one attempt, from the agent's loop guard and the app's stall settings.
    async fn watch(
        &self,
        store: &WorkspaceStore,
        plan: &InvocationPlan,
        backend: &dyn CliHarnessBackend,
        clock: Instant,
    ) -> Watch {
        let app = app_settings(self.data_dir.as_deref()).await;
        let config = plan.agent_snapshot.loop_guard.unwrap_or_default();
        let polling = (self.harnesses.descriptor(&backend.harness_id()))
            .map(|d| d.polling_tools)
            .unwrap_or_default();
        let caps = backend.harness_capabilities();
        let settings = LoopGuardSettings::new(&config, &app, polling, &caps);
        let (live_tx, live) = mpsc::channel(LIVE_INPUT_SLOTS);
        self.tools.attach_live(&plan.invocation_id, &live_tx);
        Watch {
            tracker: LoopGuardTracker::new(settings.clone(), 0),
            guard_settings: settings,
            db: store.db().clone(),
            assets_dir: store.paths().assets.clone(),
            events: Arc::clone(store.db().event_store()),
            plan: (
                plan.run_id.clone(),
                plan.node_id.clone(),
                plan.invocation_id.clone(),
                plan.session_id.clone(),
            ),
            scope: (plan.turn_id.clone(), plan.card_id.clone()),
            started: Instant::now(),
            last: None,
            budgets: (plan.budgets.clone(), clock),
            checks: plan.expected_output.is_some(),
            live,
            plans: self.holds.clone(),
        }
    }
}

/// The app settings in `data_dir`, or the defaults.
async fn app_settings(data_dir: Option<&Path>) -> AppSettings {
    let Some(dir) = data_dir else {
        return AppSettings::default();
    };
    let raw = tokio::fs::read_to_string(settings_file_path(dir)).await;
    raw.ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Points a stuck invocation's one retry at a fresh conversation, told why the last try stopped.
fn retry_with_hint(inv: &mut AgentInvocation, stuck: Option<&StuckDetails>) {
    let calls: Vec<String> = stuck
        .map_or(&[][..], |s| s.repeated_calls.as_slice())
        .iter()
        .map(|c| format!("{} {} ({}x)", c.name, c.summary, c.count))
        .collect();
    let why = match stuck.map(|s| s.reason) {
        Some(StuckReason::Silence) => "it stayed silent for too long".to_owned(),
        Some(StuckReason::RepeatedCalls) | None => format!(
            "it repeated the same tool calls without progress: {}",
            calls.join("; ")
        ),
    };
    inv.prompt = format!(
        "{}\n\nYour previous try was stopped because {why}. Its changes were saved aside and \
         the folder may be back where it started. Do not repeat that; take a different approach.",
        inv.prompt
    );
    let prompt = &inv.prompt;
    inv.stdin_prompt = inv.stdin_prompt.as_ref().map(|_| prompt.clone());
    inv.conversation = ConversationMode::Fresh;
    (inv.resume_session_id, inv.fork_session) = (None, None);
}

/// Which target a picked entry is, by its CLI: the one the work was meant for, or one of its
/// fallbacks. `None` for a CLI outside both.
fn choice_of(
    meant: &FallbackEntry,
    fallbacks: &[FallbackEntry],
    entry: &FallbackEntry,
) -> Option<FallbackChoice> {
    if entry.harness_id == meant.harness_id {
        return Some(FallbackChoice::Primary);
    }
    (fallbacks.iter())
        .position(|f| f.harness_id == entry.harness_id)
        .map(FallbackChoice::Entry)
}

/// Where the work runs across moves: the target it was meant for, the CLIs held or cut so far,
/// and what the last move recorded.
struct Moves {
    meant: FallbackEntry,
    current: FallbackChoice,
    held: Vec<(HarnessId, LimitWhy)>,
    /// The meant CLI was already held when the work was about to start.
    starting: bool,
    count: usize,
    reason: Option<Class>,
    patch: Option<String>,
    /// Patches of earlier cut tries that a later patch replaced, oldest first.
    previous_patches: Vec<String>,
    /// The daemon's detected CLIs, read once when a move is first weighed.
    detected: Option<Vec<HarnessDetection>>,
}

impl Moves {
    /// Reads the workspace's active limit holds.
    async fn new(store: &WorkspaceStore, plan: &InvocationPlan) -> Self {
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT harness_id, why FROM limit_events WHERE active = 1",
        )
        .fetch_all(store.db().pool())
        .await;
        let held = (rows.unwrap_or_default().into_iter())
            .map(|(harness, why)| {
                let why = match why.as_str() {
                    "outage" => LimitWhy::Outage,
                    "login_gone" => LimitWhy::LoginGone,
                    _ => LimitWhy::Quota,
                };
                (HarnessId::new(harness), why)
            })
            .collect();
        let snap = &plan.agent_snapshot;
        Self {
            meant: FallbackEntry {
                harness_id: snap.provider.clone(),
                model: snap.model.clone(),
                effort: snap.effort.clone(),
            },
            current: FallbackChoice::Primary,
            held,
            starting: false,
            count: 0,
            reason: None,
            patch: None,
            previous_patches: Vec::new(),
            detected: None,
        }
    }

    /// Makes `patch`, when there is one, the latest patch, keeping the one it replaces.
    fn keep_patch(&mut self, patch: Option<String>) {
        if let Some(old) = patch.and_then(|new| self.patch.replace(new)) {
            self.previous_patches.push(old);
        }
    }

    /// Fails before anything starts when the meant CLI is held, so a held CLI (in a trial too)
    /// is reported and never started.
    fn held_at_start(&mut self, plan: &InvocationPlan) -> Result<(), Failure> {
        let provider = &plan.agent_snapshot.provider;
        let Some((_, why)) = self.held.iter().find(|(h, _)| h == provider) else {
            return Ok(());
        };
        self.starting = true;
        let (class, what) = match why {
            LimitWhy::Quota => (Class::RateLimit, "its quota is used up"),
            LimitWhy::Outage => (Class::LocalServerUnreachable, "it is unreachable"),
            LimitWhy::LoginGone => (Class::RateLimit, "its sign-in is gone"),
        };
        let msg = format!("{provider} is held because {what}: nothing was started.");
        Err((class, msg))
    }
}

/// Saves what a cut run changed since `start_ref` (commits, edits, new files) as a code_diff
/// patch artifact in the workspace store, then resets the folder to `start_ref` only when it is
/// a checkout Prometheon manages: a user's own folder is never reset. Nothing is reset when the
/// patch could not be kept.
async fn cut_back(store: &WorkspaceStore, plan: &InvocationPlan) -> Option<String> {
    let start = plan.start_ref.as_deref()?;
    let dir = &plan.invocation.working_dir;
    let patch = match GitWorktreeDriver::patch_since(dir, start).await {
        Ok(patch) => patch,
        Err(err) => {
            tracing::warn!(error = %err, "cut-run patch not read; folder left as is");
            return None;
        }
    };
    let mut id = None;
    if let Some(bytes) = patch {
        let name = format!("{}.cut.patch", plan.invocation_id);
        let record = ArtifactRecord {
            id: format!("art_{}", uuid::Uuid::new_v4().simple()),
            session_id: plan
                .session_id
                .clone()
                .unwrap_or_else(|| SessionId(String::new())),
            turn_id: plan
                .turn_id
                .clone()
                .unwrap_or_else(|| TurnId(String::new())),
            card_id: plan.card_id.clone(),
            chat_id: None,
            invocation_id: Some(plan.invocation_id.clone()),
            producer: plan.node_id.to_string(),
            iteration: plan.iteration,
            relative_path: name.clone(),
            name,
            artifact_type: ArtifactType::CodeDiff,
            mime: "text/x-diff".to_owned(),
            blake3_hash: Blake3Hash::new(String::new()),
            size_bytes: 0,
            created_at_utc_ms: now_utc_ms(),
        };
        let (db, assets) = (store.db(), &store.paths().assets);
        let text = String::from_utf8_lossy(&bytes);
        match db.store_text_with_64k_offload(assets, record, &text).await {
            Ok(stored) => id = Some(stored.record.id),
            Err(err) => {
                tracing::warn!(error = %err, "cut-run patch not stored; folder left as is");
                return None;
            }
        }
    }
    let root = &store.paths().root;
    if let Err(err) = GitWorktreeDriver::reset_managed_to(dir, start, root).await {
        tracing::debug!(error = %err, "folder not reset after a cut run");
    }
    id
}

/// The real check at the end of an attempt, with the folder's files, Git and check command
/// (which inherits only `check_env` of the user's variables). An asset worker's files are looked
/// at first; without a contract its look alone is the check.
async fn final_check(
    req: &InvocationRequest,
    (contract, scope): (Option<&OutputContract>, Option<&AssetScope>),
    (submitted, check_env): (Option<&SubmitOutputPayload>, &[String]),
    attempt: NonZeroU32,
) -> (OutputValidationRecord, Option<AssetLook>) {
    let plan = &req.plan;
    use OutputContract as C;
    let output = submitted.map(|p| &p.output);
    let record = |errors: Vec<OutputFinding>| OutputValidationRecord {
        expected_kind: contract.map_or(OutputKind::Asset, C::kind),
        delivered_kind: output.map(SubmittedOutput::kind),
        passed: errors.is_empty(),
        errors,
        attempt,
    };
    let failed = |err: ContractError| {
        record(vec![OutputFinding {
            severity: FindingSeverity::Error,
            message: format!("The output could not be checked: {err}"),
            path: None,
        }])
    };
    let mut look = None;
    if let Some(scope) = scope {
        let (paths, lines) = match output {
            Some(SubmittedOutput::Asset {
                paths,
                descriptions,
            }) => (paths.as_slice(), descriptions.clone().unwrap_or_default()),
            Some(_) | None => (&[][..], BTreeMap::new()),
        };
        let dir = &plan.invocation.working_dir;
        look = match asset_collector::look(dir, scope, paths).await {
            Ok(evidence) => Some(AssetLook {
                scope: scope.clone(),
                evidence,
                descriptions: lines,
            }),
            Err(err) => return (failed(err), None),
        };
    }
    let Some(contract) = contract else {
        let errors = (look.as_ref()).map_or_else(Vec::new, |l| asset_problem_findings(&l.evidence));
        return (record(errors), look);
    };
    let expected_files: &[String] = match contract {
        C::Text { expected_files } => expected_files,
        C::Any | C::Code { .. } | C::Data { .. } | C::Verdict | C::Asset { .. } => &[],
        C::Cards { .. } => &[],
    };
    let probe = OutputProbeRequest {
        folder: &plan.invocation.working_dir,
        node_id: &plan.node_id,
        start_ref: plan.start_ref.as_deref(),
        expected_files,
        owned_paths: req.owned_paths.clone(),
        check_command: req.check_command.as_deref(),
        check_env,
        check_timeout: CHECK_TIMEOUT,
        asset_output: look.as_ref().map(|l| l.evidence.clone()),
    };
    let checked = OutputProbeAdapter::check(contract, output, &probe, attempt).await;
    (checked.unwrap_or_else(failed), look)
}

/// Keeps the raw log (CAS), the row (with the environment audit) and usage, a passed text
/// output's files as artifacts, a passed asset worker's files in the catalog, events.
/// The raw log and the sealed log event only when the runner publishes the node's events for
/// work: a flow node's log is the coordinator's, and a consult runs under the peer's node id,
/// whose own sealed log it must not replace. A lost event is returned as the error.
/// Counts each part of the plan's prompts by source and stores it (EPC-021 FTR-SEEN): by the
/// tokenizer the model's definition names when one is registered, else estimated. A part's
/// text is not stored again. A failed write loses only these counts.
async fn record_prompt_parts(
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
    let parts = measure_prompt_bundle(&plan.prompt, hint.as_deref(), &registered);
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

async fn persist(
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
                    .await?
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

fn scoped_inv_ev(sid: &SessionId, p: &InvocationPlan, ev: SessionEvent) -> NewEvent {
    let sc = (Some(&p.run_id), p.turn_id.as_ref(), p.card_id.as_ref());
    crate::event_store::scoped_ev(sid, sc, ev)
        .with_node(p.node_id.clone())
        .with_invocation(&p.invocation_id)
}

/// Whether `invocation_id` asked the person: at least one `user_questions` row via `ask_user`,
/// or one picture request it stored via `ask_for_picture` (a request it was only answered with
/// was asked by an earlier run). Such a run ends without a repair and its unit waits.
pub(crate) async fn invocation_asked(db: &crate::WorkspaceDb, invocation_id: &str) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM user_questions WHERE invocation_id = ?1)
             OR EXISTS(SELECT 1 FROM picture_requests WHERE invocation_id = ?1)",
    )
    .bind(invocation_id)
    .fetch_one(db.pool())
    .await
    .unwrap_or(0)
        != 0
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
    fn a_model_picked_while_waiting_becomes_the_current_target() {
        let entry = |harness: &str| FallbackEntry {
            harness_id: HarnessId::new(harness),
            model: "m".to_owned(),
            effort: None,
        };
        let (meant, fallbacks) = (entry("A"), [entry("B"), entry("C")]);
        assert_eq!(
            choice_of(&meant, &fallbacks, &entry("C")),
            Some(FallbackChoice::Entry(1))
        );
        assert_eq!(
            choice_of(&meant, &fallbacks, &entry("A")),
            Some(FallbackChoice::Primary)
        );
        assert_eq!(choice_of(&meant, &fallbacks, &entry("D")), None);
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
}

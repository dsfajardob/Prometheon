//! The sub-agents of one invocation (FTR-INSIDE): a pure fold of what a CLI and its adapter say
//! about them ([`SubAgentStreamEvent`]) into [`SubRunRecord`]s, the live picture of those at
//! work ([`InsideChangedEvent`]), and the reconciler that says how their tokens stand to the
//! invocation's own usage, so that no token is counted twice.
//!
//! Nothing is read from a clock and nothing is stored: the caller passes the times and the ids
//! and writes what [`SubRunChange`] names. Everything a CLI can make grow is bounded: the depth
//! ([`SUB_RUN_MAX_DEPTH`]), the sub-agents kept ([`SUB_RUNS_MAX_PER_INVOCATION`]), the tool
//! calls kept ([`SUB_RUN_TOOL_CALLS_KEPT`]), labels and the task (one line of
//! `LIVE_LINE_MAX_CHARS`) and the prompt and result ([`SUB_RUN_TEXT_MAX_BYTES`]).

use std::collections::{BTreeSet, VecDeque};

use flow_contracts::session_runtime::InvocationModelUsage;
use flow_contracts::{
    HarnessStreamEvent, INSIDE_LIVE_WINDOW, InsideChangedEvent, InvocationSubAgentUsage,
    LiveToolCall, LiveWorkerState, SubAgentEnd, SubAgentShare, SubAgentStart, SubAgentStreamEvent,
    SubAgentTokenAccounting, SubRunId, SubRunLive, SubRunMode, SubRunRecord, SubRunState,
    SubRunTokens, TokenUsage, UsageScope, live_last_action, live_line,
};

/// The deepest a kept sub-agent can be: one started by a sub-agent of this depth is not kept,
/// and nor is anything it starts.
pub const SUB_RUN_MAX_DEPTH: u32 = 8;

/// The most sub-agents kept for one invocation. Further ones are counted only
/// ([`SubRunFold::omitted`]), and at most this many of them are told apart.
pub const SUB_RUNS_MAX_PER_INVOCATION: usize = 200;

/// The latest tool calls kept for one sub-agent. Its record counts all of them.
pub const SUB_RUN_TOOL_CALLS_KEPT: usize = 256;

/// The longest prompt or result kept for one sub-agent, in bytes. The store moves a text over
/// its inline size to the workspace CAS; this only bounds what a CLI can make the fold hold.
pub const SUB_RUN_TEXT_MAX_BYTES: usize = 1024 * 1024;

/// What one event did to the records, for the caller to store and then announce.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubRunChange {
    /// A record was made (`SessionEvent::SubagentStarted`).
    Started(SubRunId),
    /// A record learned more.
    Changed(SubRunId),
    /// A record ended (`SessionEvent::SubagentEnded`).
    Ended(SubRunId),
}

/// What the live picture shows of one sub-agent, beside its record.
#[derive(Debug)]
struct Live {
    state: LiveWorkerState,
    last_action: Option<String>,
    /// The latest tool calls with the CLI's call id, which matches a result to its call.
    calls: VecDeque<(Option<String>, LiveToolCall)>,
}

/// The sub-agents of one attempt of an invocation (one CLI process), folded from its events in
/// the order they arrive. Make one fold for each attempt, [`Self::finish`] it when that attempt
/// ends (it takes nothing more after), reconcile its records with that attempt's mode and model,
/// and join the attempts' usage with [`join_sub_agent_usage`].
#[derive(Debug)]
pub struct SubRunFold {
    invocation_id: String,
    /// In the order they were first seen; a parent is always shallower than its children.
    records: Vec<SubRunRecord>,
    /// One per record, at the same index.
    live: Vec<Live>,
    /// The CLI's ids of sub-agents not kept, so that their later lines are not taken for new
    /// ones.
    omitted: BTreeSet<String>,
    finished: bool,
}

impl SubRunFold {
    #[must_use]
    pub fn new(invocation_id: impl Into<String>) -> Self {
        Self {
            invocation_id: invocation_id.into(),
            records: Vec::new(),
            live: Vec::new(),
            omitted: BTreeSet::new(),
            finished: false,
        }
    }

    /// Every kept sub-agent, the one seen first first. Sorted by depth, parents come before
    /// their children.
    #[must_use]
    pub fn records(&self) -> &[SubRunRecord] {
        &self.records
    }

    /// Sub-agents seen and not kept, past [`SUB_RUN_MAX_DEPTH`] or
    /// [`SUB_RUNS_MAX_PER_INVOCATION`].
    #[must_use]
    pub fn omitted(&self) -> u32 {
        u32::try_from(self.omitted.len()).unwrap_or(u32::MAX)
    }

    /// The kept tool calls of one sub-agent, oldest first.
    #[must_use]
    pub fn tool_calls(&self, id: &SubRunId) -> Vec<LiveToolCall> {
        let at = self.records.iter().position(|r| &r.id == id);
        at.and_then(|at| self.live.get(at))
            .map_or_default(|l| l.calls.iter().map(|(_, call)| call.clone()).collect())
    }

    /// Takes one event seen at `now_ms`. A new record's id comes from `new_id`. A line for a
    /// sub-agent never started starts it first, and so does a parent named before its start.
    pub fn observe(
        &mut self,
        event: SubAgentStreamEvent,
        now_ms: i64,
        new_id: &mut impl FnMut() -> SubRunId,
    ) -> Vec<SubRunChange> {
        let mut changes = Vec::new();
        if self.finished {
            return changes;
        }
        match event {
            SubAgentStreamEvent::Started(start) => {
                self.on_start(start, now_ms, new_id, &mut changes);
            }
            SubAgentStreamEvent::Activity { cli_ref, event } => {
                let at =
                    self.find_or_start(&one_line(&cli_ref), None, now_ms, new_id, &mut changes);
                if let Some(at) = at
                    && self.on_activity(at, &event)
                    && let Some(record) = self.records.get(at)
                {
                    changes.push(SubRunChange::Changed(record.id.clone()));
                }
            }
            SubAgentStreamEvent::Ended(end) => self.on_end(end, now_ms, new_id, &mut changes),
        }
        changes
    }

    /// The run is over at `now_ms`: every sub-agent still at work takes
    /// [`SubRunState::at_run_end`] and its tokens are marked incomplete. Later events change
    /// nothing, so the records stay what was stored and added at the end.
    pub fn finish(&mut self, run_was_cut: bool, now_ms: i64) -> Vec<SubRunChange> {
        if std::mem::replace(&mut self.finished, true) {
            return Vec::new();
        }
        let open = self.records.iter_mut().filter(|r| r.state.is_active());
        open.map(|record| {
            record.state = record.state.at_run_end(run_was_cut);
            record.ended_at_utc_ms = Some(now_ms);
            record.tokens_incomplete = true;
            SubRunChange::Ended(record.id.clone())
        })
        .collect()
    }

    /// The live picture: how many are at work and, the one seen first first, at most
    /// [`INSIDE_LIVE_WINDOW`] of them.
    #[must_use]
    pub fn live(&self) -> InsideChangedEvent {
        let active =
            || (self.records.iter().zip(&self.live)).filter(|(record, _)| record.state.is_active());
        let working = active()
            .take(INSIDE_LIVE_WINDOW)
            .map(|(record, live)| SubRunLive {
                sub_run_id: record.id.clone(),
                state: live.state.clone(),
                last_action: live.last_action.clone(),
                label: record.name.clone().or_else(|| record.kind.clone()),
                task: record.task.clone(),
                started_at_utc_ms: Some(record.started_at_utc_ms),
                tool_calls: record.tool_calls,
            });
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let total = count(self.records.len()).saturating_add(self.omitted());
        let failed = count(
            (self.records.iter())
                .filter(|r| r.state == SubRunState::Failed)
                .count(),
        );
        InsideChangedEvent {
            active_subagents: count(active().count()),
            working: working.collect(),
            processes_kept: None,
            total_subagents: (total > 0).then_some(total),
            failed_subagents: (failed > 0).then_some(failed),
        }
    }

    fn position(&self, cli_ref: &str) -> Option<usize> {
        self.records
            .iter()
            .position(|r| r.cli_ref.as_deref() == Some(cli_ref))
    }

    fn omit(&mut self, cli_ref: &str) {
        if self.omitted.len() < SUB_RUNS_MAX_PER_INVOCATION {
            self.omitted.insert(cli_ref.to_owned());
        }
    }

    /// The record of `cli_ref`, made now when it is new, under `parent_ref` (made first when it
    /// is new too). `None`: it is not kept.
    fn find_or_start(
        &mut self,
        cli_ref: &str,
        parent_ref: Option<&str>,
        now_ms: i64,
        new_id: &mut impl FnMut() -> SubRunId,
        changes: &mut Vec<SubRunChange>,
    ) -> Option<usize> {
        if let Some(at) = self.position(cli_ref) {
            return Some(at);
        }
        if cli_ref.is_empty() || self.omitted.contains(cli_ref) {
            return None;
        }
        let parent = match parent_ref.filter(|p| *p != cli_ref) {
            None => None,
            Some(p) => {
                let at = self.find_or_start(p, None, now_ms, new_id, changes);
                let Some(parent) = at.and_then(|at| self.records.get(at)) else {
                    self.omit(cli_ref);
                    return None;
                };
                Some((parent.id.clone(), parent.depth))
            }
        };
        let depth = parent.as_ref().map_or(1, |(_, d)| d.saturating_add(1));
        if depth > SUB_RUN_MAX_DEPTH || self.records.len() >= SUB_RUNS_MAX_PER_INVOCATION {
            self.omit(cli_ref);
            return None;
        }
        let id = new_id();
        self.records.push(SubRunRecord {
            parent_sub_run_id: parent.map(|(id, _)| id),
            depth,
            cli_ref: Some(cli_ref.to_owned()),
            ..SubRunRecord::started(id.clone(), self.invocation_id.clone(), now_ms)
        });
        self.live.push(Live {
            state: LiveWorkerState::Starting,
            last_action: None,
            calls: VecDeque::new(),
        });
        changes.push(SubRunChange::Started(id));
        Some(self.records.len() - 1)
    }

    /// A start, or a second start that fills in what the first left out.
    fn on_start(
        &mut self,
        start: SubAgentStart,
        now_ms: i64,
        new_id: &mut impl FnMut() -> SubRunId,
        changes: &mut Vec<SubRunChange>,
    ) {
        let cli_ref = one_line(&start.cli_ref);
        let parent_ref = label(start.parent_cli_ref);
        let known = self.position(&cli_ref);
        let at = if let Some(at) = known {
            if let Some(parent_ref) = &parent_ref {
                self.adopt(at, parent_ref, now_ms, new_id, changes);
            }
            at
        } else {
            match self.find_or_start(&cli_ref, parent_ref.as_deref(), now_ms, new_id, changes) {
                Some(at) => at,
                None => return,
            }
        };
        let Some(record) = self.records.get_mut(at) else {
            return;
        };
        fill(&mut record.kind, label(start.kind));
        fill(&mut record.name, label(start.name));
        fill(&mut record.task, label(start.task));
        fill(&mut record.prompt, start.prompt.map(cut_text));
        fill(&mut record.model, label(start.model));
        if let (SubRunMode::Sync, Some(mode)) = (record.mode, start.mode) {
            record.mode = mode;
        }
        if known.is_some() {
            changes.push(SubRunChange::Changed(record.id.clone()));
        }
    }

    /// A record first seen without its parent gets the parent its start names, as long as
    /// nothing hangs below it yet (so no depth below it changes).
    fn adopt(
        &mut self,
        at: usize,
        parent_ref: &str,
        now_ms: i64,
        new_id: &mut impl FnMut() -> SubRunId,
        changes: &mut Vec<SubRunChange>,
    ) {
        let Some(record) = self.records.get(at) else {
            return;
        };
        let has_children =
            (self.records.iter()).any(|r| r.parent_sub_run_id.as_ref() == Some(&record.id));
        if record.parent_sub_run_id.is_some()
            || has_children
            || record.cli_ref.as_deref() == Some(parent_ref)
        {
            return;
        }
        let parent_at = self.find_or_start(parent_ref, None, now_ms, new_id, changes);
        let parent = parent_at.and_then(|p| self.records.get(p));
        let Some((parent_id, depth)) = parent.map(|p| (p.id.clone(), p.depth.saturating_add(1)))
        else {
            return;
        };
        if depth <= SUB_RUN_MAX_DEPTH
            && let Some(record) = self.records.get_mut(at)
        {
            (record.parent_sub_run_id, record.depth) = (Some(parent_id), depth);
        }
    }

    /// Something a sub-agent did, read as LIVE reads the run's own stream. An ended sub-agent
    /// takes nothing more from its activity: its end stated its whole usage. True: what is kept
    /// of it changed (a streamed line that keeps its state changes nothing).
    fn on_activity(&mut self, at: usize, event: &HarnessStreamEvent) -> bool {
        use HarnessStreamEvent as E;
        let (Some(record), Some(live)) = (self.records.get_mut(at), self.live.get_mut(at)) else {
            return false;
        };
        if !record.state.is_active() {
            return false;
        }
        let mut changed = record.state == SubRunState::Starting;
        record.state = SubRunState::Working;
        if let Some(mut state) = LiveWorkerState::after(event) {
            if let LiveWorkerState::ToolCall { tool_name } = &mut state {
                *tool_name = one_line(tool_name);
            }
            changed |= state != live.state;
            live.state = state;
        }
        if let Some(action) = live_last_action(event) {
            live.last_action = Some(one_line(&action));
        }
        if let E::ToolCall {
            name,
            summary,
            call_id,
        } = event
        {
            let seq = record.tool_calls.unwrap_or(0).saturating_add(1);
            record.tool_calls = Some(seq);
            let call = LiveToolCall {
                seq,
                name: one_line(name),
                summary: Some(one_line(summary)).filter(|s| !s.is_empty()),
                ok: None,
            };
            live.calls.push_back((call_id.clone(), call));
            if live.calls.len() > SUB_RUN_TOOL_CALLS_KEPT {
                live.calls.pop_front();
            }
            changed = true;
        } else if let E::ToolResult {
            name, ok, call_id, ..
        } = event
        {
            let name = one_line(name);
            let mut open = live.calls.iter_mut().rev().filter(|(_, c)| c.ok.is_none());
            let call = match call_id {
                Some(id) => open.find(|(cid, _)| cid.as_ref() == Some(id)),
                None => open.find(|(_, c)| c.name == name),
            };
            if let Some((_, call)) = call {
                (call.ok, changed) = (Some(*ok), true);
            }
        } else if let E::Usage {
            usage,
            scope,
            model,
            cache_write_tokens,
            cached_input_tokens,
            reasoning_tokens,
            cost_usd,
            not_reported,
        } = event
        {
            let missing = |left_out: fn(flow_contracts::UnreportedTokens) -> bool| {
                not_reported.is_some_and(left_out)
            };
            let report = SubRunTokens {
                // A count the CLI left out stays "not reported" (FTR-USAGE).
                input_tokens: (!missing(flow_contracts::UnreportedTokens::input))
                    .then_some(usage.input_tokens),
                output_tokens: (!missing(flow_contracts::UnreportedTokens::output))
                    .then_some(usage.output_tokens),
                cached_input_tokens: *cached_input_tokens,
                cache_write_tokens: *cache_write_tokens,
                reasoning_tokens: *reasoning_tokens,
                total_tokens: None,
                cost_usd: *cost_usd,
            };
            let seen = record.tokens.filter(|_| *scope == UsageScope::Delta);
            let tokens = Some(seen.map_or(report, |seen| sum(seen, report, true)));
            changed |= tokens != record.tokens;
            record.tokens = tokens;
            fill(&mut record.model, label(model.clone()));
        }
        changed
    }

    /// An end. Its tokens replace what the activity summed; a second end changes no state and
    /// its tokens, the last report, replace those of the first.
    fn on_end(
        &mut self,
        end: SubAgentEnd,
        now_ms: i64,
        new_id: &mut impl FnMut() -> SubRunId,
        changes: &mut Vec<SubRunChange>,
    ) {
        let at = self.find_or_start(&one_line(&end.cli_ref), None, now_ms, new_id, changes);
        let Some(record) = at.and_then(|at| self.records.get_mut(at)) else {
            return;
        };
        let first = record.state.is_active();
        if first {
            record.state = match end.ok {
                Some(false) => SubRunState::Failed,
                Some(true) | None => SubRunState::Done,
            };
            record.ended_at_utc_ms = Some(now_ms);
        }
        if let Some(tokens) = end.tokens.filter(|t| *t != SubRunTokens::default()) {
            record.tokens = Some(tokens);
        }
        fill(&mut record.result, end.result.map(cut_text));
        fill(&mut record.model, label(end.model));
        let id = record.id.clone();
        changes.push(if first {
            SubRunChange::Ended(id)
        } else {
            SubRunChange::Changed(id)
        });
    }
}

/// How the sub-agents' tokens of one invocation stand to its own usage.
#[derive(Clone, Debug, PartialEq)]
pub struct SubAgentReconciliation {
    /// What the invocation keeps and a usage screen reads.
    pub usage: InvocationSubAgentUsage,
    /// What the daemon adds to the invocation's usage, once, as `Delta` entries after the
    /// run's last line: one per sub-agent that reported, under `AddedSeparately` only.
    pub add: Vec<InvocationModelUsage>,
}

/// The standing of one attempt's sub-agents under the mode its CLI's definition declares.
/// `omitted`: sub-agents seen and not kept ([`SubRunFold::omitted`]), which reported nothing
/// here. A sub-agent's report is its own usage without that of the sub-agents it started, so
/// every depth is added and summed once: a class whose CLI reports a parent with its children
/// takes theirs out before it emits the end, or gives tokens at depth 1 only.
/// Under `AddedSeparately` each report with an input or output count is added once; one
/// without (silent, or a total alone) adds nothing, and it or one whose end was never reported
/// (it may have used more) lowers the standing to `NotReported`. The two other modes add
/// nothing. A count nobody gave stays `None`; a breakdown that mixes a report without a split
/// with split ones is given as a total alone.
#[must_use]
pub fn reconcile_sub_agent_usage(
    declared: SubAgentTokenAccounting,
    records: &[SubRunRecord],
    omitted: u32,
    run_model: &str,
) -> SubAgentReconciliation {
    let separately = declared == SubAgentTokenAccounting::AddedSeparately;
    let kept = u32::try_from(records.len()).unwrap_or(u32::MAX);
    let mut usage = InvocationSubAgentUsage {
        sub_agents: kept.saturating_add(omitted),
        accounting: declared,
        ..InvocationSubAgentUsage::default()
    };
    let (mut add, mut all_added) = (Vec::new(), omitted == 0);
    for record in records {
        let tokens = record.tokens.filter(|t| *t != SubRunTokens::default());
        if let Some(tokens) = tokens {
            usage.reported = usage.reported.saturating_add(1);
            let all = usage
                .tokens
                .map_or(tokens, |all| add_breakdowns(all, tokens, true));
            usage.tokens = Some(all);
        }
        if !separately {
            continue;
        }
        all_added &= record.state != SubRunState::EndNotReported;
        match tokens.filter(has_split) {
            Some(t) => add.push(InvocationModelUsage {
                model: record.model.clone().unwrap_or_else(|| run_model.to_owned()),
                usage: TokenUsage {
                    input_tokens: t.input_tokens.unwrap_or(0),
                    output_tokens: t.output_tokens.unwrap_or(0),
                },
                cached_input_tokens: t.cached_input_tokens.unwrap_or(0),
                cache_write_tokens: t.cache_write_tokens.unwrap_or(0),
                reasoning_tokens: t.reasoning_tokens.unwrap_or(0),
                cost_usd: t.cost_usd,
            }),
            None => all_added = false,
        }
    }
    if separately && !all_added {
        usage.accounting = SubAgentTokenAccounting::NotReported;
    }
    SubAgentReconciliation { usage, add }
}

/// A session's runs' sub-agents together, from each run's usage as
/// [`reconcile_sub_agent_usage`] gave it under its stored standing: the tokens of a run whose
/// total has them are "included", those of one that added them "added", and a run whose
/// sub-agents reported nothing, or whose standing is `NotReported`, counts as not reported, its
/// tokens in neither figure. `None` when no run started a sub-agent.
#[must_use]
pub fn session_sub_agent_share(runs: &[InvocationSubAgentUsage]) -> Option<SubAgentShare> {
    let mut share = SubAgentShare::default();
    for run in runs.iter().filter(|r| r.sub_agents > 0) {
        share.runs = share.runs.saturating_add(1);
        share.sub_agents = share.sub_agents.saturating_add(run.sub_agents);
        let tokens = run.tokens.map(|t| {
            if has_split(&t) {
                t.input_tokens
                    .unwrap_or(0)
                    .saturating_add(t.output_tokens.unwrap_or(0))
            } else {
                t.total_tokens.unwrap_or(0)
            }
        });
        let slot = match (run.accounting, tokens) {
            (SubAgentTokenAccounting::IncludedInParent, Some(n)) => {
                Some((&mut share.included_tokens, n))
            }
            (SubAgentTokenAccounting::AddedSeparately, Some(n)) => {
                Some((&mut share.added_tokens, n))
            }
            (SubAgentTokenAccounting::NotReported, _) | (_, None) => None,
        };
        match slot {
            Some((sum, n)) => *sum = Some(sum.unwrap_or(0).saturating_add(n)),
            None => share.not_reported_runs = share.not_reported_runs.saturating_add(1),
        }
    }
    (share.runs > 0).then_some(share)
}

/// The usage of two attempts of one invocation together. The counts add; the breakdowns add
/// where both gave a count, and a count one of them did not give is not given (never 0). The
/// standing is `NotReported` when either is, else `AddedSeparately` when either is (the stored
/// total then holds both attempts' sub-agents and something was added), else
/// `IncludedInParent`. An attempt that saw no sub-agent changes nothing.
#[must_use]
pub fn join_sub_agent_usage(
    a: InvocationSubAgentUsage,
    b: InvocationSubAgentUsage,
) -> InvocationSubAgentUsage {
    use SubAgentTokenAccounting as M;
    if a.sub_agents == 0 {
        return b;
    }
    if b.sub_agents == 0 {
        return a;
    }
    let accounting = match (a.accounting, b.accounting) {
        (M::NotReported, _) | (_, M::NotReported) => M::NotReported,
        (M::AddedSeparately, _) | (_, M::AddedSeparately) => M::AddedSeparately,
        (M::IncludedInParent, M::IncludedInParent) => M::IncludedInParent,
    };
    let tokens = join(a.tokens, b.tokens, false, |x, y| {
        add_breakdowns(x, y, false)
    });
    InvocationSubAgentUsage {
        sub_agents: a.sub_agents.saturating_add(b.sub_agents),
        reported: a.reported.saturating_add(b.reported),
        accounting,
        tokens: tokens.filter(|t| *t != SubRunTokens::default()),
    }
}

/// Whether the agent started sub-agents although a layer of its settings turned them off in so
/// many words. Nothing set is no warning; it is a fact of the run, never a failure.
#[must_use]
pub fn started_while_off(sub_agents_setting: Option<bool>, records: &[SubRunRecord]) -> bool {
    sub_agents_setting == Some(false) && !records.is_empty()
}

/// `x` and `y` added. `lenient`: a count only one of them gave is that count; otherwise it is
/// not given. A count nobody gave is never 0.
fn join<T>(x: Option<T>, y: Option<T>, lenient: bool, add: impl FnOnce(T, T) -> T) -> Option<T> {
    match (x, y) {
        (Some(x), Some(y)) => Some(add(x, y)),
        (x, None) | (None, x) => x.filter(|_| lenient),
    }
}

/// Two reports added field by field (see [`join`]).
fn sum(a: SubRunTokens, b: SubRunTokens, lenient: bool) -> SubRunTokens {
    let count = |x, y| join(x, y, lenient, u64::saturating_add);
    SubRunTokens {
        input_tokens: count(a.input_tokens, b.input_tokens),
        output_tokens: count(a.output_tokens, b.output_tokens),
        cached_input_tokens: count(a.cached_input_tokens, b.cached_input_tokens),
        cache_write_tokens: count(a.cache_write_tokens, b.cache_write_tokens),
        reasoning_tokens: count(a.reasoning_tokens, b.reasoning_tokens),
        total_tokens: count(a.total_tokens, b.total_tokens),
        cost_usd: join(a.cost_usd, b.cost_usd, lenient, |x, y| x + y),
    }
}

/// Two breakdowns added as [`sum`] does, except that one without a split beside one with a
/// split gives a total alone, so that no total is lost.
fn add_breakdowns(a: SubRunTokens, b: SubRunTokens, lenient: bool) -> SubRunTokens {
    if has_split(&a) == has_split(&b) {
        return sum(a, b, lenient);
    }
    SubRunTokens {
        total_tokens: join(a.total(), b.total(), lenient, u64::saturating_add),
        cost_usd: join(a.cost_usd, b.cost_usd, lenient, |x, y| x + y),
        ..SubRunTokens::default()
    }
}

fn has_split(t: &SubRunTokens) -> bool {
    t.input_tokens.is_some() || t.output_tokens.is_some()
}

fn fill(slot: &mut Option<String>, value: Option<String>) {
    if slot.is_none() {
        *slot = value;
    }
}

/// `text` as one line of the live picture ([`live_line`]), without control characters.
fn one_line(text: &str) -> String {
    let kept: String = (text.chars())
        .filter(|c| c.is_whitespace() || !c.is_control())
        .collect();
    live_line(&kept)
}

/// A label as one line; an empty one is none.
fn label(text: Option<String>) -> Option<String> {
    text.map(|t| one_line(&t)).filter(|t| !t.is_empty())
}

/// `text` cut to [`SUB_RUN_TEXT_MAX_BYTES`] at a character boundary.
fn cut_text(mut text: String) -> String {
    let mut end = SUB_RUN_TEXT_MAX_BYTES.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use flow_contracts::LIVE_LINE_MAX_CHARS;

    use super::*;
    use SubAgentStreamEvent as Ev;
    use SubAgentTokenAccounting as Mode;

    fn ids() -> impl FnMut() -> SubRunId {
        let mut n = 0;
        move || {
            n += 1;
            SubRunId::new(format!("sub_{n}"))
        }
    }

    fn start(cli_ref: &str, parent: Option<&str>) -> Ev {
        Ev::Started(SubAgentStart {
            cli_ref: cli_ref.to_owned(),
            parent_cli_ref: parent.map(str::to_owned),
            ..SubAgentStart::default()
        })
    }

    fn act(cli_ref: &str, event: HarnessStreamEvent) -> Ev {
        Ev::Activity {
            cli_ref: cli_ref.to_owned(),
            event,
        }
    }

    fn end(cli_ref: &str, ok: Option<bool>, tokens: Option<SubRunTokens>) -> Ev {
        Ev::Ended(SubAgentEnd {
            cli_ref: cli_ref.to_owned(),
            ok,
            tokens,
            ..SubAgentEnd::default()
        })
    }

    fn tokens(input: u64, output: u64) -> SubRunTokens {
        SubRunTokens {
            input_tokens: Some(input),
            output_tokens: Some(output),
            ..SubRunTokens::default()
        }
    }

    fn usage(input: u64, output: u64) -> HarnessStreamEvent {
        usage_of(UsageScope::Delta, input, output)
    }

    fn usage_of(scope: UsageScope, input: u64, output: u64) -> HarnessStreamEvent {
        HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: input,
                output_tokens: output,
            },
            scope,
            model: None,
            cache_write_tokens: None,
            cached_input_tokens: None,
            reasoning_tokens: None,
            cost_usd: None,
            not_reported: None,
        }
    }

    fn tool(name: &str, call_id: &str) -> HarnessStreamEvent {
        HarnessStreamEvent::ToolCall {
            name: name.to_owned(),
            summary: "src/lib.rs".to_owned(),
            call_id: Some(call_id.to_owned()),
        }
    }

    fn text() -> HarnessStreamEvent {
        HarnessStreamEvent::Text {
            text: "ok".to_owned(),
        }
    }

    /// Folds `events`, the n-th at time n.
    fn fold_all(events: impl IntoIterator<Item = Ev>) -> (SubRunFold, Vec<SubRunChange>) {
        let (mut fold, mut new_id, mut changes) = (SubRunFold::new("inv_1"), ids(), Vec::new());
        for (t, event) in (0..).zip(events) {
            changes.extend(fold.observe(event, t, &mut new_id));
        }
        (fold, changes)
    }

    fn by_ref<'a>(fold: &'a SubRunFold, cli_ref: &str) -> &'a SubRunRecord {
        let mut records = fold.records().iter();
        records
            .find(|r| r.cli_ref.as_deref() == Some(cli_ref))
            .expect(cli_ref)
    }

    fn record(id: &str, tokens: Option<SubRunTokens>, model: Option<&str>) -> SubRunRecord {
        SubRunRecord {
            tokens,
            model: model.map(str::to_owned),
            ..SubRunRecord::started(SubRunId::new(id), "inv_1", 0)
        }
    }

    fn entry(model: &str, t: SubRunTokens) -> InvocationModelUsage {
        InvocationModelUsage {
            model: model.to_owned(),
            usage: TokenUsage {
                input_tokens: t.input_tokens.unwrap_or(0),
                output_tokens: t.output_tokens.unwrap_or(0),
            },
            cached_input_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            cost_usd: t.cost_usd,
        }
    }

    #[test]
    fn a_sessions_sub_agents_sum_by_each_runs_standing_and_none_reported_is_not_zero() {
        use SubAgentTokenAccounting as M;
        let run = |sub_agents, accounting, tokens: Option<SubRunTokens>| InvocationSubAgentUsage {
            sub_agents,
            reported: u32::from(tokens.is_some()),
            accounting,
            tokens,
        };
        let split = |i, o| {
            Some(SubRunTokens {
                input_tokens: Some(i),
                output_tokens: Some(o),
                ..SubRunTokens::default()
            })
        };
        let total = |n| {
            Some(SubRunTokens {
                total_tokens: Some(n),
                ..SubRunTokens::default()
            })
        };
        let share = session_sub_agent_share(&[
            run(2, M::IncludedInParent, split(100, 20)),
            run(1, M::IncludedInParent, total(30)),
            run(1, M::AddedSeparately, split(5, 5)),
            run(3, M::NotReported, split(9, 9)),
            run(0, M::IncludedInParent, None),
        ]);
        assert_eq!(
            share,
            Some(SubAgentShare {
                runs: 4,
                sub_agents: 7,
                included_tokens: Some(150),
                added_tokens: Some(10),
                not_reported_runs: 1
            })
        );
        let silent = session_sub_agent_share(&[run(2, M::IncludedInParent, None)]);
        assert_eq!(
            silent.map(|s| (s.included_tokens, s.not_reported_runs)),
            Some((None, 1))
        );
        assert_eq!(
            session_sub_agent_share(&[run(0, M::AddedSeparately, None)]),
            None
        );
    }

    #[test]
    fn a_nested_tree_folds_with_ids_depths_one_line_tasks_and_tool_calls() {
        let reader = Ev::Started(SubAgentStart {
            cli_ref: "t1".to_owned(),
            kind: Some("Explore".to_owned()),
            name: Some("reader".to_owned()),
            task: Some(format!("Read\n\n the   parser {}", "x".repeat(300))),
            prompt: Some("Read crates/parser\nand list its entry points.".to_owned()),
            ..SubAgentStart::default()
        });
        let checker = Ev::Started(SubAgentStart {
            cli_ref: "t2".to_owned(),
            parent_cli_ref: Some("t1".to_owned()),
            mode: Some(SubRunMode::Background),
            ..SubAgentStart::default()
        });
        let result = |ok, call_id: Option<&str>| HarnessStreamEvent::ToolResult {
            name: "Read".to_owned(),
            ok,
            summary: String::new(),
            call_id: call_id.map(str::to_owned),
        };
        let (fold, changes) = fold_all([
            reader,
            checker,
            act("t2", tool("Read", "c1")),
            act("t2", tool("Read", "c2")),
            act("t2", result(false, Some("c1"))),
            act("t2", result(true, None)),
            end("t2", Some(true), Some(tokens(5, 1))),
            end("t1", Some(false), None),
        ]);
        let [reader, checker] = fold.records() else {
            panic!("{:?}", fold.records());
        };
        let (s1, s2) = (SubRunId::new("sub_1"), SubRunId::new("sub_2"));
        assert_eq!(
            (&reader.id, reader.depth, &reader.parent_sub_run_id),
            (&s1, 1, &None)
        );
        assert_eq!(
            (reader.state, reader.mode),
            (SubRunState::Failed, SubRunMode::Sync)
        );
        assert_eq!(
            (reader.kind.as_deref(), reader.name.as_deref()),
            (Some("Explore"), Some("reader"))
        );
        let task = reader.task.as_deref().unwrap_or_default();
        assert!(task.starts_with("Read the parser xx"), "{task}");
        assert_eq!(task.chars().count(), LIVE_LINE_MAX_CHARS);
        assert_eq!(
            reader.prompt.as_deref(),
            Some("Read crates/parser\nand list its entry points.")
        );
        assert_eq!(
            (
                &checker.id,
                checker.depth,
                checker.parent_sub_run_id.as_ref()
            ),
            (&s2, 2, Some(&s1))
        );
        assert_eq!(
            (checker.state, checker.mode),
            (SubRunState::Done, SubRunMode::Background)
        );
        let times = (checker.started_at_utc_ms, checker.ended_at_utc_ms);
        assert_eq!(
            (times, checker.tool_calls, checker.tokens),
            ((1, Some(6)), Some(2), Some(tokens(5, 1)))
        );
        let call = |seq, ok| LiveToolCall {
            seq,
            name: "Read".to_owned(),
            summary: Some("src/lib.rs".to_owned()),
            ok: Some(ok),
        };
        // The result with a call id finds its call; the one without finds the latest open one.
        assert_eq!(fold.tool_calls(&s2), vec![call(1, false), call(2, true)]);
        use SubRunChange::{Changed, Ended, Started};
        let mut expected = vec![Started(s1.clone()), Started(s2.clone())];
        expected.extend([
            Changed(s2.clone()),
            Changed(s2.clone()),
            Changed(s2.clone()),
            Changed(s2.clone()),
        ]);
        expected.extend([Ended(s2), Ended(s1)]);
        assert_eq!(changes, expected);
    }

    #[test]
    fn events_out_of_order_lose_no_record_and_never_count_twice() {
        let (mut fold, mut new_id) = (SubRunFold::new("inv_1"), ids());
        let mut changes = Vec::new();
        let events = [
            end("b", Some(true), Some(tokens(7, 2))), // an end with no start
            end("b", Some(false), Some(tokens(8, 2))), // a second end: the last report wins
            start("b", Some("a")),                    // its start names a parent not seen yet
            act("a", text()),
            start("a", None), // a duplicate start
            start("a", None),
            act("c", usage(3, 1)), // work before its start
            start("c", Some("a")),
        ];
        for (t, event) in (0..).zip(events) {
            changes.extend(fold.observe(event, t, &mut new_id));
        }
        // Work said after an end adds nothing: the end stated the whole usage.
        assert_eq!(
            fold.observe(act("b", usage(100, 100)), 9, &mut new_id),
            vec![]
        );
        let starts = changes
            .iter()
            .filter(|c| matches!(c, SubRunChange::Started(_)));
        assert_eq!(starts.count(), 3);
        assert_eq!(fold.records().len(), 3);
        let (a, b, c) = (by_ref(&fold, "a"), by_ref(&fold, "b"), by_ref(&fold, "c"));
        assert_eq!(
            (b.state, b.tokens, b.ended_at_utc_ms),
            (SubRunState::Done, Some(tokens(8, 2)), Some(0))
        );
        assert_eq!(
            (a.depth, a.parent_sub_run_id.as_ref(), a.state),
            (1, None, SubRunState::Working)
        );
        for child in [b, c] {
            assert_eq!(
                (child.depth, child.parent_sub_run_id.as_ref()),
                (2, Some(&a.id))
            );
        }
        assert_eq!(
            (c.state, c.tokens),
            (SubRunState::Working, Some(tokens(3, 1)))
        );
        let ended: Vec<_> = (changes.iter())
            .filter(|c| matches!(c, SubRunChange::Ended(_)))
            .collect();
        assert_eq!(ended, vec![&SubRunChange::Ended(b.id.clone())]);
    }

    #[test]
    fn the_live_picture_and_both_ends_of_a_run() {
        let mut events: Vec<_> = (0..20).map(|n| start(&format!("s{n}"), None)).collect();
        events.extend([end("s0", Some(true), None), act("s1", tool("Read", "c1"))]);
        let (fold, _) = fold_all(events);
        let live = fold.live();
        assert_eq!(
            (live.active_subagents, live.working.len()),
            (19, INSIDE_LIVE_WINDOW)
        );
        // Every sub-agent seen is counted, at work or ended; none failed yet.
        assert_eq!(
            (live.total_subagents, live.failed_subagents),
            (Some(20), None)
        );
        let first = live.working.first().unwrap();
        assert_eq!(first.sub_run_id, SubRunId::new("sub_2"));
        // A frame names each one by itself: its start and its calls.
        assert_eq!(
            (first.started_at_utc_ms, first.tool_calls),
            (Some(1), Some(1))
        );
        let reading = LiveWorkerState::ToolCall {
            tool_name: "Read".to_owned(),
        };
        assert_eq!(
            (&first.state, first.last_action.as_deref()),
            (&reading, Some("Read src/lib.rs"))
        );
        assert_eq!(
            live.working.get(1).map(|w| &w.state),
            Some(&LiveWorkerState::Starting)
        );

        for (cut, state) in [
            (true, SubRunState::StoppedWithRun),
            (false, SubRunState::EndNotReported),
        ] {
            let (mut fold, _) = fold_all([
                start("a", None),
                start("b", None),
                end("b", None, None),
                act("a", usage(4, 1)),
            ]);
            let a = by_ref(&fold, "a").id.clone();
            assert_eq!(fold.finish(cut, 99), vec![SubRunChange::Ended(a)]);
            let closed = by_ref(&fold, "a").clone();
            let got = (
                closed.state,
                closed.ended_at_utc_ms,
                closed.tokens_incomplete,
                closed.tokens,
            );
            assert_eq!(
                got,
                (state, Some(99), true, Some(tokens(4, 1))),
                "cut={cut}"
            );
            let b = by_ref(&fold, "b");
            assert_eq!((b.state, b.tokens_incomplete), (SubRunState::Done, false));
            // An end after the run was over changes nothing, and nor does a second finish.
            assert_eq!(
                fold.observe(end("a", Some(true), Some(tokens(9, 9))), 100, &mut ids()),
                vec![]
            );
            assert_eq!(
                (fold.finish(false, 101), by_ref(&fold, "a")),
                (vec![], &closed)
            );
            // Nobody works any more; the two it saw stay counted.
            let after = fold.live();
            assert_eq!(
                (
                    after.active_subagents,
                    after.working.len(),
                    after.total_subagents
                ),
                (0, 0, Some(2))
            );
        }
        let named = Ev::Started(SubAgentStart {
            cli_ref: "a".to_owned(),
            kind: Some("Explore".to_owned()),
            task: Some("Map the level files".to_owned()),
            ..SubAgentStart::default()
        });
        let (fold, _) = fold_all([named, start("b", None), end("b", Some(false), None)]);
        let live = fold.live();
        assert_eq!((live.active_subagents, live.failed_subagents), (1, Some(1)));
        let a = live.working.first().unwrap();
        assert_eq!(
            (a.label.as_deref(), a.task.as_deref()),
            (Some("Explore"), Some("Map the level files"))
        );
        assert_eq!(
            SubRunFold::new("inv_none").live(),
            InsideChangedEvent::default()
        );
    }

    #[test]
    fn included_in_parent_adds_nothing_and_shows_of_which_sub_agents() {
        let a = SubRunTokens {
            reasoning_tokens: Some(1),
            ..tokens(10, 2)
        };
        let silent = record("c", None, None);
        let reporting = vec![
            record("a", Some(a), Some("small")),
            record("b", Some(tokens(5, 1)), None),
        ];
        let with_silent = [reporting.clone(), vec![silent]].concat();
        for (records, sub_agents) in [(reporting, 2), (with_silent, 3)] {
            let got = reconcile_sub_agent_usage(Mode::IncludedInParent, &records, 0, "run-model");
            assert_eq!(got.add, vec![]);
            let sum = SubRunTokens {
                reasoning_tokens: Some(1),
                ..tokens(15, 3)
            };
            let want = InvocationSubAgentUsage {
                sub_agents,
                reported: 2,
                accounting: Mode::IncludedInParent,
                tokens: Some(sum),
            };
            // Counts nobody gave (cached, cache writes, cost) stay absent in the sum.
            assert_eq!(got.usage, want);
        }
    }

    #[test]
    fn added_separately_adds_each_last_report_once_and_a_silent_one_reads_not_reported() {
        let a = SubRunTokens {
            cost_usd: Some(0.5),
            ..tokens(10, 2)
        };
        let total_only = SubRunTokens {
            total_tokens: Some(900),
            ..SubRunTokens::default()
        };
        // A sub-agent of a sub-agent reports its own usage: it is added as one more entry.
        let nested = SubRunTokens {
            cached_input_tokens: Some(3),
            cache_write_tokens: Some(4),
            reasoning_tokens: Some(5),
            ..tokens(2, 1)
        };
        let nested_sum = SubRunTokens {
            input_tokens: Some(17),
            output_tokens: Some(4),
            ..nested
        };
        let child = SubRunRecord {
            parent_sub_run_id: Some(SubRunId::new("a")),
            depth: 2,
            ..record("e", Some(nested), None)
        };
        let unended = SubRunRecord {
            state: SubRunState::EndNotReported,
            tokens_incomplete: true,
            ..record("f", Some(tokens(1, 1)), None)
        };
        let reporting = vec![
            record("a", Some(a), Some("small")),
            record("b", Some(tokens(5, 1)), None),
        ];
        let with = |extra: SubRunRecord| [reporting.clone(), vec![extra]].concat();
        let both = vec![entry("small", a), entry("run-model", tokens(5, 1))];
        let nested_entry = InvocationModelUsage {
            cached_input_tokens: 3,
            cache_write_tokens: 4,
            reasoning_tokens: 5,
            ..entry("run-model", tokens(2, 1))
        };
        let paid = |t: SubRunTokens| {
            Some(SubRunTokens {
                cost_usd: Some(0.5),
                ..t
            })
        };
        let split = paid(tokens(15, 3));
        let total = SubRunTokens {
            total_tokens: Some(918), // 12 + 6 + 900
            cost_usd: Some(0.5),
            ..SubRunTokens::default()
        };
        let cases = [
            (vec![], 0, (0, 0, Mode::AddedSeparately, None), vec![]),
            (
                reporting.clone(),
                0,
                (2, 2, Mode::AddedSeparately, split),
                both.clone(),
            ),
            (
                with(record("c", None, None)),
                0,
                (3, 2, Mode::NotReported, split),
                both.clone(),
            ),
            // A total alone is added nowhere, and the breakdown keeps it whole.
            (
                with(record("d", Some(total_only), None)),
                0,
                (3, 3, Mode::NotReported, Some(total)),
                both.clone(),
            ),
            (
                reporting.clone(),
                1,
                (3, 2, Mode::NotReported, split),
                both.clone(),
            ),
            (
                with(child),
                0,
                (3, 3, Mode::AddedSeparately, paid(nested_sum)),
                [both.clone(), vec![nested_entry]].concat(),
            ),
            // Its last report is added and shown, but it may have used more.
            (
                with(unended),
                0,
                (3, 3, Mode::NotReported, paid(tokens(16, 4))),
                [both, vec![entry("run-model", tokens(1, 1))]].concat(),
            ),
        ];
        for (records, omitted, (sub_agents, reported, accounting, tokens), add) in cases {
            let got =
                reconcile_sub_agent_usage(Mode::AddedSeparately, &records, omitted, "run-model");
            let u = got.usage;
            assert_eq!(
                (u.sub_agents, u.reported, u.accounting, u.tokens),
                (sub_agents, reported, accounting, tokens),
                "{records:?}"
            );
            assert_eq!(got.add, add, "{records:?}");
        }
    }

    #[test]
    fn a_total_replaces_an_end_without_counts_keeps_the_sum_and_a_streamed_answer_changes_once() {
        let deltas = (0..50).map(|_| {
            let delta = HarnessStreamEvent::TextDelta {
                text: "x".to_owned(),
            };
            act("w", delta)
        });
        let (_, changes) = fold_all([start("w", None)].into_iter().chain(deltas));
        let w = SubRunId::new("sub_1");
        assert_eq!(
            changes,
            vec![SubRunChange::Started(w.clone()), SubRunChange::Changed(w)]
        );

        let (fold, _) = fold_all([
            act("t", usage(10, 1)),
            act("t", usage(5, 1)),
            act("t", usage_of(UsageScope::Total, 100, 9)),
            act("t", usage(1, 1)),
            act("n", usage(4, 1)),
            end("n", Some(true), None),
            act("z", usage(4, 1)),
            end("z", Some(true), Some(SubRunTokens::default())),
        ]);
        let got = ["t", "n", "z"].map(|r| by_ref(&fold, r).tokens);
        assert_eq!(
            got,
            [
                Some(tokens(101, 10)),
                Some(tokens(4, 1)),
                Some(tokens(4, 1))
            ]
        );
    }

    #[test]
    fn two_attempts_join_their_counts_breakdowns_and_standing() {
        let of = |sub_agents, reported, accounting, tokens| InvocationSubAgentUsage {
            sub_agents,
            reported,
            accounting,
            tokens,
        };
        let rich = SubRunTokens {
            reasoning_tokens: Some(1),
            ..tokens(10, 2)
        };
        let total = |n| SubRunTokens {
            total_tokens: Some(n),
            ..SubRunTokens::default()
        };
        let (inc, sep, not) = (
            Mode::IncludedInParent,
            Mode::AddedSeparately,
            Mode::NotReported,
        );
        let (one, two, three) = (Some(tokens(1, 1)), Some(tokens(2, 2)), Some(tokens(3, 3)));
        let cases = [
            // The same mode: the counts add, and a count one side did not give is not given.
            (
                of(2, 2, inc, Some(rich)),
                of(1, 1, inc, Some(tokens(5, 1))),
                of(3, 3, inc, Some(tokens(15, 3))),
            ),
            (of(1, 1, sep, one), of(1, 1, sep, two), of(2, 2, sep, three)),
            // A fallback onto a CLI of the other mode: something was added.
            (of(1, 1, inc, one), of(1, 1, sep, two), of(2, 2, sep, three)),
            // Either side not reported: the whole is not; a side without a breakdown leaves none.
            (of(1, 1, not, one), of(1, 1, sep, two), of(2, 2, not, three)),
            (of(1, 0, inc, None), of(1, 1, not, two), of(2, 1, not, None)),
            // A total alone beside a split: the totals add.
            (
                of(1, 1, inc, Some(total(900))),
                of(1, 1, inc, Some(tokens(5, 1))),
                of(2, 2, inc, Some(total(906))),
            ),
        ];
        for (a, b, want) in cases {
            assert_eq!(join_sub_agent_usage(a, b), want, "{a:?} + {b:?}");
            assert_eq!(join_sub_agent_usage(b, a), want, "{b:?} + {a:?}");
        }
        // An attempt that saw no sub-agent changes nothing, whatever its mode.
        let seen = of(2, 1, sep, Some(rich));
        for empty in [InvocationSubAgentUsage::default(), of(0, 0, inc, None)] {
            let both_ways = (
                join_sub_agent_usage(seen, empty),
                join_sub_agent_usage(empty, seen),
            );
            assert_eq!(both_ways, (seen, seen));
        }
    }

    #[test]
    fn not_reported_adds_nothing_and_keeps_the_breakdown() {
        let records = [
            record("a", Some(tokens(3, 4)), None),
            record("b", None, None),
        ];
        for records in [&records[..1], &records[..]] {
            let got = reconcile_sub_agent_usage(Mode::NotReported, records, 0, "run-model");
            assert_eq!(got.add, vec![]);
            assert_eq!(
                (got.usage.reported, got.usage.accounting, got.usage.tokens),
                (1, Mode::NotReported, Some(tokens(3, 4)))
            );
        }
    }

    #[test]
    fn started_while_off_only_when_a_layer_says_off() {
        let one = [record("a", None, None)];
        let cases: [(Option<bool>, &[SubRunRecord], bool); 6] = [
            (None, &[], false),
            (None, &one, false),
            (Some(true), &one, false),
            (Some(false), &[], false),
            (Some(false), &one, true),
            (Some(true), &[], false),
        ];
        for (setting, records, want) in cases {
            assert_eq!(
                started_while_off(setting, records),
                want,
                "{setting:?} {}",
                records.len()
            );
        }
    }

    #[test]
    fn nesting_stops_at_the_depth_bound_with_everything_below() {
        let max = SUB_RUN_MAX_DEPTH;
        let mut events = vec![start("r1", None)];
        for n in 2..=max + 2 {
            events.push(start(&format!("r{n}"), Some(&format!("r{}", n - 1))));
        }
        let past = format!("r{}", max + 1);
        events.extend([
            act(&past, text()),
            end(&past, Some(true), Some(tokens(1, 1))),
        ]);
        let (fold, changes) = fold_all(events);
        assert_eq!(fold.records().len(), usize::try_from(max).unwrap());
        assert_eq!(by_ref(&fold, &format!("r{max}")).depth, max);
        assert_eq!(
            (fold.omitted(), changes.len()),
            (2, usize::try_from(max).unwrap())
        );
        let got =
            reconcile_sub_agent_usage(Mode::AddedSeparately, fold.records(), fold.omitted(), "m");
        assert_eq!(
            (got.usage.sub_agents, got.usage.accounting),
            (max + 2, Mode::NotReported)
        );
    }

    #[test]
    fn what_a_cli_can_make_grow_is_bounded() {
        let many = (0..450).map(|n| start(&format!("s{n}"), None));
        let (mut fold, _) = fold_all(many.chain([act("s300", text())]));
        assert_eq!(fold.records().len(), SUB_RUNS_MAX_PER_INVOCATION);
        assert_eq!(
            fold.omitted(),
            u32::try_from(SUB_RUNS_MAX_PER_INVOCATION).unwrap()
        );
        assert_eq!(fold.observe(act("s201", text()), 0, &mut ids()), vec![]);

        let long = Ev::Started(SubAgentStart {
            cli_ref: "big".to_owned(),
            name: Some("re\u{1b}[31mader\n".to_owned()),
            task: Some("é ".repeat(400)),
            prompt: Some("€".repeat(SUB_RUN_TEXT_MAX_BYTES / 3 + 10)),
            ..SubAgentStart::default()
        });
        let calls = (0..300).map(|n| act("big", tool("Read", &format!("c{n}"))));
        let (fold, _) = fold_all([long].into_iter().chain(calls));
        let big = by_ref(&fold, "big");
        assert_eq!(big.name.as_deref(), Some("re[31mader"));
        assert_eq!(
            big.task.as_deref().map(|t| t.chars().count()),
            Some(LIVE_LINE_MAX_CHARS)
        );
        let prompt = big.prompt.as_deref().unwrap_or_default();
        assert_eq!(
            prompt.len(),
            SUB_RUN_TEXT_MAX_BYTES - SUB_RUN_TEXT_MAX_BYTES % 3
        );
        let kept = fold.tool_calls(&big.id);
        assert_eq!(
            (kept.len(), big.tool_calls),
            (SUB_RUN_TOOL_CALLS_KEPT, Some(300))
        );
        assert_eq!(kept.first().map(|c| c.seq), Some(300 - 255));

        let long = format!("Re\u{1b}ad {}", "x".repeat(300));
        let (fold, _) = fold_all([
            act("q", tool(&long, "c1")),
            act("", text()),
            start("", Some("q")),
            start("p", Some("")),
        ]);
        let live = fold.live();
        let state = live.working.first().map(|w| &w.state);
        let Some(LiveWorkerState::ToolCall { tool_name }) = state else {
            panic!("{live:?}");
        };
        assert!(tool_name.starts_with("Read x"), "{tool_name}");
        assert_eq!(tool_name.chars().count(), LIVE_LINE_MAX_CHARS);
        // An empty reference names no sub-agent, and an empty parent is no parent.
        assert_eq!((fold.records().len(), by_ref(&fold, "p").depth), (2, 1));
    }

    fn permutations(n: usize) -> Vec<Vec<usize>> {
        let Some(last) = n.checked_sub(1) else {
            return vec![vec![]];
        };
        let mut out = Vec::new();
        for p in permutations(last) {
            for at in 0..=p.len() {
                let mut q = p.clone();
                q.insert(at, last);
                out.push(q);
            }
        }
        out
    }

    #[test]
    fn no_order_of_reports_counts_a_sub_agent_twice() {
        let events = [
            act("a", usage(10, 1)),
            end("a", Some(true), Some(tokens(40, 4))),
            end("a", None, Some(tokens(40, 4))),
            start("b", Some("a")),
            end("b", Some(true), Some(tokens(7, 2))),
            act("c", usage(3, 0)),
            act("c", usage(2, 1)),
        ];
        for order in permutations(events.len()) {
            let (mut fold, _) = fold_all(order.iter().map(|&i| events[i].clone()));
            fold.finish(false, 100);
            assert_eq!(fold.records().len(), 3, "{order:?}");
            let (a, b) = (by_ref(&fold, "a"), by_ref(&fold, "b"));
            assert_eq!(
                (b.depth, b.parent_sub_run_id.as_ref()),
                (2, Some(&a.id)),
                "{order:?}"
            );
            let separately =
                reconcile_sub_agent_usage(Mode::AddedSeparately, fold.records(), 0, "m");
            let added = separately
                .add
                .iter()
                .fold(TokenUsage::default(), |all, e| all.saturating_add(&e.usage));
            assert_eq!(
                (separately.add.len(), added),
                (
                    3,
                    TokenUsage {
                        input_tokens: 52,
                        output_tokens: 7
                    }
                ),
                "{order:?}"
            );
            // `c` never said its end: it is added, and the run may have used more.
            assert_eq!(separately.usage.accounting, Mode::NotReported, "{order:?}");
            let included =
                reconcile_sub_agent_usage(Mode::IncludedInParent, fold.records(), 0, "m");
            assert_eq!(
                (included.add.len(), included.usage.tokens),
                (0, Some(tokens(52, 7))),
                "{order:?}"
            );
        }
    }

    #[test]
    fn the_module_does_no_io_reads_no_clock_and_names_no_harness() {
        let source = include_str!("sub_runs.rs");
        let code = source
            .split("#[cfg(test)]")
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let needles = [
            "std::fs",
            "std::io",
            "std::net",
            "std::process",
            "std::time",
            "std::env",
            "tokio",
            "systemtime",
            "instant",
            "claude",
            "codex",
            "opencode",
            "antigravity",
            "agy",
            "hermes",
        ];
        for needle in needles {
            assert!(!code.contains(needle), "{needle}");
        }
    }
}

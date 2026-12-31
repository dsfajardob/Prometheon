//! Rates read from usage records (FTR-USAGE): QA pass rates by iteration, the valid-output rate
//! and the incomplete-metrics flag. A rate is the counts it comes from; it has a percentage only
//! when something was checked, and none is made up. Demo records are never counted. Also what
//! each agent of a step spent there, from its own runs ([`agent_step_figures`]).

use std::collections::BTreeMap;

use flow_contracts::{
    AgentId, BoardColumn, CardId, ColumnDuration, GateId, GateWaitTime, MoneyBreakdown, NodeId,
    ReportedTokens, SessionEvent, TokenUsage, UsageRecord, UsageTotals, harness::AdapterErrorClass,
    session_runtime::InvocationKind,
};

/// How many checked outputs passed, of how many were checked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassRate {
    pub passed: u32,
    pub checked: u32,
}

impl PassRate {
    /// The share that passed, 0 to 100; `None` when nothing was checked.
    #[must_use]
    pub fn percent(&self) -> Option<f64> {
        (self.checked > 0).then(|| f64::from(self.passed) * 100.0 / f64::from(self.checked))
    }

    fn add(&mut self, valid: Option<bool>) {
        if let Some(valid) = valid {
            self.checked = self.checked.saturating_add(1);
            self.passed = self.passed.saturating_add(u32::from(valid));
        }
    }
}

fn counted(records: &[UsageRecord]) -> impl Iterator<Item = &UsageRecord> {
    records.iter().filter(|r| !r.is_demo)
}

/// The share of checked outputs that passed their check.
#[must_use]
pub fn valid_output_rate(records: &[UsageRecord]) -> PassRate {
    let mut rate = PassRate::default();
    for record in counted(records) {
        rate.add(record.valid_output);
    }
    rate
}

/// The pass rate of each loop iteration that ran: an iteration whose outputs no check read has a
/// rate with nothing checked (no percentage).
#[must_use]
pub fn qa_pass_rate_by_iteration(records: &[UsageRecord]) -> BTreeMap<u32, PassRate> {
    let mut by_iteration: BTreeMap<u32, PassRate> = BTreeMap::new();
    for record in counted(records) {
        by_iteration
            .entry(record.iteration)
            .or_default()
            .add(record.valid_output);
    }
    by_iteration
}

/// A record whose input or output count was not reported, or that never finished: its totals
/// fall short of what it used.
#[must_use]
pub const fn has_incomplete_metrics(record: &UsageRecord) -> bool {
    !record.tokens.is_complete() || record.finished_at_utc_ms.is_none()
}

/// The records of `records` that fall short, demos left out, in order.
#[must_use]
pub fn incomplete_records(records: &[UsageRecord]) -> Vec<&UsageRecord> {
    counted(records)
        .filter(|r| has_incomplete_metrics(r))
        .collect()
}

fn add_count(into: &mut Option<u64>, other: Option<u64>) {
    if let Some(other) = other {
        *into = Some(into.unwrap_or(0).saturating_add(other));
    }
}

/// Adds reported counts: a count stays "not reported" while neither side reported it.
pub fn add_reported(into: &mut ReportedTokens, other: &ReportedTokens) {
    add_count(&mut into.input_tokens, other.input_tokens);
    add_count(&mut into.output_tokens, other.output_tokens);
    add_count(&mut into.cached_tokens, other.cached_tokens);
}

/// Adds one workspace's totals of a group to another's (usage is summed over the known
/// workspaces on request: there is no central table).
pub fn add_totals(into: &mut UsageTotals, other: &UsageTotals) {
    into.invocations = into.invocations.saturating_add(other.invocations);
    add_reported(&mut into.tokens, &other.tokens);
    into.input_not_reported = into
        .input_not_reported
        .saturating_add(other.input_not_reported);
    into.output_not_reported = into
        .output_not_reported
        .saturating_add(other.output_not_reported);
    into.cached_not_reported = into
        .cached_not_reported
        .saturating_add(other.cached_not_reported);
    into.duration_ms = into.duration_ms.saturating_add(other.duration_ms);
    if let Some(calls) = other.tool_calls {
        into.tool_calls = Some(into.tool_calls.unwrap_or(0).saturating_add(calls));
    }
    into.checked_outputs = into.checked_outputs.saturating_add(other.checked_outputs);
    into.valid_outputs = into.valid_outputs.saturating_add(other.valid_outputs);
    into.limit_hits = into.limit_hits.saturating_add(other.limit_hits);
    add_money(&mut into.money, &other.money);
    into.unknown_billing = into.unknown_billing.saturating_add(other.unknown_billing);
    into.library_tool_runs = (into.library_tool_runs).saturating_add(other.library_tool_runs);
    if other.priced_as_of > into.priced_as_of {
        into.priced_as_of.clone_from(&other.priced_as_of);
    }
}

/// Adds `other`'s money to `into`: dollars by class, and each class's run counts.
pub fn add_money(into: &mut MoneyBreakdown, other: &MoneyBreakdown) {
    into.billed_usd += other.billed_usd;
    into.plan_api_equivalent_usd += other.plan_api_equivalent_usd;
    let counts = [
        (&mut into.unpriced_runs, other.unpriced_runs),
        (&mut into.billed_priced_runs, other.billed_priced_runs),
        (&mut into.billed_unpriced_runs, other.billed_unpriced_runs),
        (&mut into.plan_priced_runs, other.plan_priced_runs),
        (&mut into.plan_unpriced_runs, other.plan_unpriced_runs),
    ];
    for (n, more) in counts {
        *n = n.saturating_add(more);
    }
}

/// The tokens of a group, for ordering: the counts reported (a count not reported adds none).
#[must_use]
pub fn reported_sum(tokens: &ReportedTokens) -> u64 {
    tokens
        .input_tokens
        .unwrap_or(0)
        .saturating_add(tokens.output_tokens.unwrap_or(0))
}

/// One card move: when, which card, from which column to which.
pub type CardMove = (i64, CardId, BoardColumn, BoardColumn);

/// The time the cards spent in each column, from their moves (oldest first): a card is in a
/// column from the move into it to its next move, or to `now` for the column it is in. Its
/// time before its first move is not known and is not counted. Columns in board order.
#[must_use]
pub fn column_durations(moves: &[CardMove], now: i64) -> Vec<ColumnDuration> {
    let mut at: BTreeMap<&CardId, (BoardColumn, i64)> = BTreeMap::new();
    let mut spent: BTreeMap<u8, ColumnSpent<'_>> = BTreeMap::new();
    let mut cards: Vec<&CardId> = Vec::new();
    for (ts, card, _from, to) in moves {
        if let Some((column, since)) = at.insert(card, (*to, *ts)) {
            add_spent(&mut spent, column, card, since, *ts);
        } else {
            cards.push(card);
        }
    }
    for card in cards {
        if let Some((column, since)) = at.get(card) {
            add_spent(&mut spent, *column, card, *since, now.max(*since));
        }
    }
    (spent.into_values())
        .map(|(column, duration_ms, cards)| ColumnDuration {
            column,
            duration_ms,
            cards: u32::try_from(cards.len()).unwrap_or(u32::MAX),
        })
        .collect()
}

/// A column's time so far and the cards that spent it.
type ColumnSpent<'a> = (BoardColumn, u64, Vec<&'a CardId>);

fn add_spent<'a>(
    spent: &mut BTreeMap<u8, ColumnSpent<'a>>,
    column: BoardColumn,
    card: &'a CardId,
    from: i64,
    to: i64,
) {
    let entry = (spent.entry(column_order(column))).or_insert((column, 0, Vec::new()));
    entry.1 = entry
        .1
        .saturating_add(u64::try_from(to.saturating_sub(from)).unwrap_or(0));
    if !entry.2.contains(&card) {
        entry.2.push(card);
    }
}

const fn column_order(column: BoardColumn) -> u8 {
    match column {
        BoardColumn::Backlog => 0,
        BoardColumn::InProgress => 1,
        BoardColumn::ToTest => 2,
        BoardColumn::HumanReview => 3,
        BoardColumn::Done => 4,
        BoardColumn::Blocked => 5,
    }
}

/// How long each gate waited for a person, from the session's events (with their times,
/// oldest first): from its opening to its decision, or to `now` while it is open. Opening order.
#[must_use]
pub fn gate_waits(events: &[(i64, &SessionEvent)], now: i64) -> Vec<GateWaitTime> {
    let mut out: Vec<GateWaitTime> = Vec::new();
    let mut open: BTreeMap<&GateId, (usize, i64)> = BTreeMap::new();
    let waited = |from: i64, to: i64| u64::try_from(to.saturating_sub(from)).unwrap_or(0);
    for (ts, event) in events {
        if let SessionEvent::GateOpened {
            gate_id,
            turn_id,
            card_id,
            ..
        } = event
        {
            open.insert(gate_id, (out.len(), *ts));
            out.push(GateWaitTime {
                gate_id: gate_id.clone(),
                turn_id: turn_id.clone(),
                card_id: card_id.clone(),
                waited_ms: 0,
                open: true,
            });
        } else if let SessionEvent::GateResolved { gate_id, .. } = event
            && let Some((index, since)) = open.remove(gate_id)
            && let Some(wait) = out.get_mut(index)
        {
            (wait.waited_ms, wait.open) = (waited(since, *ts), false);
        }
    }
    for (index, since) in open.into_values() {
        if let Some(wait) = out.get_mut(index) {
            wait.waited_ms = waited(since, now);
        }
    }
    out
}

/// One run of an agent in a step, as its invocation record keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRun {
    pub invocation_id: String,
    pub agent_id: AgentId,
    pub node_id: NodeId,
    pub card_id: Option<CardId>,
    /// The round of the node's loop, from 1.
    pub iteration: u32,
    /// `None` on a record kept before kinds: a work run.
    pub kind: Option<InvocationKind>,
    pub succeeded: bool,
    pub error_class: Option<AdapterErrorClass>,
    pub started_at_utc_ms: i64,
    pub duration_ms: u64,
    pub tokens: TokenUsage,
    /// The counts its CLI reported (FTR-USAGE); `None` when it has no usage record.
    pub reported: Option<ReportedTokens>,
}

impl StepRun {
    /// It stopped to wait for the person's answers: the run after it goes on with its try.
    fn waited_for_answers(&self) -> bool {
        !self.succeeded && self.error_class == Some(AdapterErrorClass::Cancelled)
    }
}

/// What one agent spent in a step: its time, its tokens and the runs they count.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentStepFigures {
    pub duration_ms: u64,
    pub tokens: TokenUsage,
    /// The counted runs' reported counts; `None` when none of them has a usage record.
    pub reported: Option<ReportedTokens>,
    pub runs: u32,
}

/// What each agent of a step spent there, from its own runs in it (FINDINGS #42), never the
/// step's wall time or every attempt's tokens: the latest try of each piece of its work (per
/// node, card and loop round). A run after one that ended, done or failed, starts a new try; a
/// run after one that stopped for the person's answers goes on with that try. A round tried
/// again after later rounds ran starts a new attempt of the step: those later rounds were the
/// earlier attempt's and no longer count (as the Graph's per-agent figures read them). The
/// pieces add up; consultations are other agents' questions and count for none. What the step
/// spent counts every try and is read elsewhere, never from these figures.
#[must_use]
pub fn agent_step_figures(runs: &[StepRun]) -> BTreeMap<AgentId, AgentStepFigures> {
    let mut work: Vec<&StepRun> = (runs.iter())
        .filter(|r| r.kind != Some(InvocationKind::Consult))
        .collect();
    work.sort_by(|a, b| {
        (a.started_at_utc_ms, &a.invocation_id).cmp(&(b.started_at_utc_ms, &b.invocation_id))
    });
    // Per agent, node and card, the latest try of each round.
    type Rounds<'a> = BTreeMap<u32, Vec<&'a StepRun>>;
    let mut works: BTreeMap<(&AgentId, &NodeId, Option<&CardId>), Rounds<'_>> = BTreeMap::new();
    for run in work {
        let key = (&run.agent_id, &run.node_id, run.card_id.as_ref());
        let rounds = works.entry(key).or_default();
        let tried = rounds.entry(run.iteration).or_default();
        if tried.last().is_some_and(|last| last.waited_for_answers()) {
            tried.push(run);
            continue;
        }
        *tried = vec![run];
        rounds.retain(|round, _| *round <= run.iteration);
    }
    let mut out: BTreeMap<AgentId, AgentStepFigures> = BTreeMap::new();
    for ((agent_id, ..), rounds) in works {
        let figures = out.entry(agent_id.clone()).or_default();
        for run in rounds.into_values().flatten() {
            figures.duration_ms = figures.duration_ms.saturating_add(run.duration_ms);
            figures.tokens = figures.tokens.saturating_add(&run.tokens);
            if let Some(reported) = &run.reported {
                add_reported(figures.reported.get_or_insert_default(), reported);
            }
            figures.runs = figures.runs.saturating_add(1);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use flow_contracts::{AgentId, NodeId, ReportedTokens, RunId};

    use super::*;

    fn record(iteration: u32, valid: Option<bool>, input: Option<u64>, demo: bool) -> UsageRecord {
        UsageRecord {
            invocation_id: format!("inv_{iteration}_{valid:?}_{input:?}_{demo}"),
            run_id: RunId::from("run_1"),
            node_id: NodeId::from("qa"),
            agent_id: AgentId::new("agt_qa"),
            harness_id: None,
            source: flow_contracts::UsageSource::Run,
            model: None,
            effort: None,
            flow_id: None,
            session_id: None,
            turn_id: None,
            card_id: None,
            round: None,
            iteration,
            parent_invocation_id: None,
            consult_target: None,
            tokens: ReportedTokens {
                input_tokens: input,
                output_tokens: Some(1),
                cached_tokens: None,
            },
            queued_at_utc_ms: None,
            started_at_utc_ms: 0,
            first_output_at_utc_ms: None,
            finished_at_utc_ms: Some(10),
            agent_turns: None,
            tool_calls: None,
            valid_output: valid,
            limit_hit: false,
            is_demo: demo,
            custom_kpis: Vec::new(),
            used_library_tool: false,
            cost: None,
        }
    }

    #[test]
    fn rates_come_from_counts_and_none_is_made_up() {
        let records = [
            record(1, Some(false), Some(5), false),
            record(1, Some(true), Some(5), false),
            record(2, Some(true), None, false),
            record(3, None, Some(5), false),
            record(3, Some(false), Some(5), true),
        ];
        let rate = |passed, checked| PassRate { passed, checked };
        assert_eq!(valid_output_rate(&records), rate(2, 3));
        let by_iteration = qa_pass_rate_by_iteration(&records);
        assert_eq!(
            by_iteration.into_iter().collect::<Vec<_>>(),
            [(1, rate(1, 2)), (2, rate(1, 1)), (3, rate(0, 0))]
        );
        assert_eq!(rate(1, 2).percent(), Some(50.0));
        assert_eq!(rate(0, 0).percent(), None, "nothing checked: no percentage");
        assert_eq!(valid_output_rate(&[]).percent(), None);
        // The input count was not reported on iteration 2's record; the demo is not counted.
        let short: Vec<_> = incomplete_records(&records)
            .iter()
            .map(|r| r.iteration)
            .collect();
        assert_eq!(short, [2]);
        let mut unfinished = record(4, None, Some(1), false);
        unfinished.finished_at_utc_ms = None;
        assert!(has_incomplete_metrics(&unfinished));
    }

    #[test]
    fn sums_keep_not_reported_and_times_come_from_moves_and_gates() {
        use flow_contracts::{Actor, GateDecision, GateKind};
        let tokens = |i, o| ReportedTokens {
            input_tokens: i,
            output_tokens: o,
            cached_tokens: None,
        };
        let mut sum = tokens(None, Some(0));
        add_reported(&mut sum, &tokens(None, Some(4)));
        assert_eq!(
            sum,
            tokens(None, Some(4)),
            "nobody reported input: it stays None"
        );
        add_reported(&mut sum, &tokens(Some(0), None));
        assert_eq!((sum, reported_sum(&sum)), (tokens(Some(0), Some(4)), 4));

        let (a, b) = (CardId("crd_a".to_owned()), CardId("crd_b".to_owned()));
        use BoardColumn::{Backlog, Done, InProgress};
        let moves = [
            (100, a.clone(), Backlog, InProgress),
            (150, b, Backlog, InProgress),
            (400, a, InProgress, Done),
        ];
        let spent: Vec<_> = column_durations(&moves, 1000)
            .into_iter()
            .map(|c| (c.column, c.duration_ms, c.cards))
            .collect();
        // a: 300 in progress, then 600 in Done; b: 850 in progress so far. Before the first
        // move nothing is counted.
        assert_eq!(spent, [(InProgress, 1150, 2), (Done, 600, 1)]);

        let gate = |id: &str| GateId(id.to_owned());
        let opened = |id: &str| SessionEvent::GateOpened {
            gate_id: gate(id),
            kind: GateKind::ApproveOutput,
            turn_id: None,
            card_id: None,
            prompt: "Ship it?".to_owned(),
        };
        let resolved = SessionEvent::GateResolved {
            gate_id: gate("g1"),
            decision: GateDecision::Approve,
            by: Actor::User,
            turn_id: None,
            version: None,
        };
        let (o1, o2) = (opened("g1"), opened("g2"));
        let events = [(10, &o1), (40, &o2), (70, &resolved)];
        let waits: Vec<_> = gate_waits(&events, 100)
            .into_iter()
            .map(|w| (w.gate_id.0, w.waited_ms, w.open))
            .collect();
        assert_eq!(
            waits,
            [("g1".to_owned(), 60, false), ("g2".to_owned(), 60, true)]
        );
    }

    fn run(id: &str, agent: &str, at: i64, ms: u64, tokens: (u64, u64)) -> StepRun {
        StepRun {
            invocation_id: id.to_owned(),
            agent_id: AgentId::new(agent),
            node_id: NodeId::from(format!("node-{agent}")),
            card_id: None,
            iteration: 1,
            kind: Some(InvocationKind::Work),
            succeeded: true,
            error_class: None,
            started_at_utc_ms: at,
            duration_ms: ms,
            tokens: TokenUsage {
                input_tokens: tokens.0,
                output_tokens: tokens.1,
            },
            reported: None,
        }
    }

    fn failed(mut run: StepRun, class: AdapterErrorClass) -> StepRun {
        (run.succeeded, run.error_class) = (false, Some(class));
        run
    }

    fn figures_of(runs: &[StepRun], agent: &str) -> Option<(u64, (u64, u64), u32)> {
        let all = agent_step_figures(runs);
        let f = all.get(&AgentId::new(agent))?;
        Some((
            f.duration_ms,
            (f.tokens.input_tokens, f.tokens.output_tokens),
            f.runs,
        ))
    }

    #[test]
    fn an_agent_counts_its_own_runs_of_its_latest_try_not_the_step_or_every_attempt() {
        // The step's agents each ran once (29 s and 24 s): each has its own time. Systems Dev
        // failed once, then its retry asked the person and went on after the answers: the
        // failed try counts for nothing, the asked run and the one after it add up.
        let pm = run("inv_pm", "agt_pm", 1_000, 29_000, (300, 30));
        let qa = run("inv_qa", "agt_qa", 2_000, 24_000, (15_600, 2_700));
        let dev_failed = failed(
            run("inv_dev_1", "agt_dev", 3_000, 60_000, (20_000, 2_000)),
            AdapterErrorClass::InternalError,
        );
        let dev_asked = failed(
            run("inv_dev_2", "agt_dev", 70_000, 94_000, (4_000, 400)),
            AdapterErrorClass::Cancelled,
        );
        let dev_after = run("inv_dev_3", "agt_dev", 200_000, 80_000, (5_000, 500));
        let mut consult = run("inv_dev_consult", "agt_dev", 210_000, 7_000, (50, 5));
        consult.kind = Some(InvocationKind::Consult);
        let runs = [dev_after, consult, qa, dev_asked, pm, dev_failed];
        assert_eq!(figures_of(&runs, "agt_pm"), Some((29_000, (300, 30), 1)));
        assert_eq!(
            figures_of(&runs, "agt_qa"),
            Some((24_000, (15_600, 2_700), 1))
        );
        assert_eq!(
            figures_of(&runs, "agt_dev"),
            Some((94_000 + 80_000, (9_000, 900), 2))
        );
        assert_eq!(figures_of(&runs, "agt_none"), None);

        // A run after a done one starts a new try too (a step run again after a failed check).
        let again = [
            run("inv_1", "agt_qa", 1, 5_000, (100, 10)),
            run("inv_2", "agt_qa", 9, 3_000, (70, 7)),
        ];
        assert_eq!(figures_of(&again, "agt_qa"), Some((3_000, (70, 7), 1)));
    }

    #[test]
    fn a_round_run_again_drops_the_earlier_attempts_later_rounds_and_keeps_each_node_apart() {
        let round = |mut r: StepRun, iteration| {
            r.iteration = iteration;
            r
        };
        // The first attempt ran rounds 1 to 3 and timed out in round 3; the retry starts again
        // in round 1, asks the person there, goes on after the answers and runs round 2.
        // Another node of the agent ran its own round 1 meanwhile.
        let mut other_node = run("inv_other_node", "agt_qa", 5_000, 300, (3, 3));
        other_node.node_id = NodeId::from("node-agt_qa-revise");
        let runs = [
            run("inv_a1_r1", "agt_qa", 1_000, 1_000, (10, 10)),
            round(run("inv_a1_r2", "agt_qa", 2_000, 2_000, (20, 20)), 2),
            round(
                failed(
                    run("inv_a1_r3", "agt_qa", 4_000, 4_000, (40, 40)),
                    AdapterErrorClass::Timeout,
                ),
                3,
            ),
            other_node,
            failed(
                run("inv_a2_r1_asked", "agt_qa", 10_000, 500, (5, 5)),
                AdapterErrorClass::Cancelled,
            ),
            run("inv_a2_r1_after", "agt_qa", 11_000, 600, (6, 6)),
            round(run("inv_a2_r2", "agt_qa", 12_000, 700, (7, 7)), 2),
        ];
        assert_eq!(
            figures_of(&runs, "agt_qa"),
            Some((300 + 500 + 600 + 700, (21, 21), 4))
        );
        // Without the retry, every round of the attempt counts.
        assert_eq!(
            figures_of(&runs[..4], "agt_qa"),
            Some((1_000 + 2_000 + 4_000 + 300, (73, 73), 4))
        );
    }

    #[test]
    fn each_card_round_and_node_is_a_piece_of_its_own_and_reported_counts_follow_the_runs() {
        let card = |mut r: StepRun, card: &str| {
            r.card_id = Some(CardId(card.to_owned()));
            r
        };
        let mut round_2 = run("inv_round_2", "agt_qa", 40, 1_000, (1, 1));
        round_2.iteration = 2;
        let mut other_node = run("inv_revise", "agt_qa", 50, 2_000, (2, 2));
        other_node.node_id = NodeId::from("node-agt_qa-revise");
        let mut old_kind = card(run("inv_c2", "agt_qa", 30, 5_000, (5, 5)), "crd_2");
        old_kind.kind = None;
        let runs = [
            card(
                failed(
                    run("inv_c1_1", "agt_qa", 10, 9_000, (9, 9)),
                    AdapterErrorClass::Timeout,
                ),
                "crd_1",
            ),
            card(run("inv_c1_2", "agt_qa", 20, 4_000, (4, 4)), "crd_1"),
            old_kind,
            round_2,
            other_node,
        ];
        assert_eq!(
            figures_of(&runs, "agt_qa"),
            Some((4_000 + 5_000 + 1_000 + 2_000, (12, 12), 4))
        );

        let reported = |input| ReportedTokens {
            input_tokens: input,
            output_tokens: None,
            cached_tokens: None,
        };
        let mut first = run("inv_1", "agt_qa", 1, 1, (0, 0));
        first.reported = Some(reported(Some(99)));
        let mut second = run("inv_2", "agt_qa", 2, 1, (0, 0));
        second.reported = Some(reported(None));
        let all = agent_step_figures(&[first.clone(), second.clone()]);
        let got = all.get(&AgentId::new("agt_qa")).map(|f| f.reported);
        assert_eq!(
            got,
            Some(Some(reported(None))),
            "the earlier try's count is gone"
        );
        second.reported = None;
        let all = agent_step_figures(&[first, second]);
        let got = all.get(&AgentId::new("agt_qa")).map(|f| f.reported);
        assert_eq!(got, Some(None), "no counted run has a usage record");
    }
}

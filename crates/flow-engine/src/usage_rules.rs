//! Rates read from usage records (FTR-USAGE): QA pass rates by iteration, the valid-output rate
//! and the incomplete-metrics flag. A rate is the counts it comes from; it has a percentage only
//! when something was checked, and none is made up. Demo records are never counted.

use std::collections::BTreeMap;

use flow_contracts::{
    BoardColumn, CardId, ColumnDuration, GateId, GateWaitTime, MoneyBreakdown, ReportedTokens,
    SessionEvent, UsageRecord, UsageTotals,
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
            (150, b.clone(), Backlog, InProgress),
            (400, a.clone(), InProgress, Done),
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
}

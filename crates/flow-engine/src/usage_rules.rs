//! Rates read from usage records (FTR-USAGE): QA pass rates by iteration, the valid-output rate
//! and the incomplete-metrics flag. A rate is the counts it comes from; it has a percentage only
//! when something was checked, and none is made up. Demo records are never counted.

use std::collections::BTreeMap;

use flow_contracts::UsageRecord;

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
}

//! How long Code nodes take, from stored events alone: a node's time is the gap between its
//! `Running` state event and the state it ended in. The session Timeline pairs them with
//! [`code_node_spans`] too, so the Timeline and the estimate cannot disagree.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    CardId, EventPayload, NodeId, NodeRunStatus, RunEvent, RunId, StoredEvent, TurnId,
};

/// How many of the latest successful runs [`typical_ms`] reads.
pub const TYPICAL_SAMPLES: usize = 10;

/// One run of one node: from its `Running` event to the state it ended in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeSpan {
    pub run_id: RunId,
    pub node_id: NodeId,
    /// The round of the `Running` event.
    pub iteration: u32,
    pub start_utc_ms: i64,
    /// `None` while it still runs.
    pub end_utc_ms: Option<i64>,
    /// The state it ended in; `None` while it still runs.
    pub ended: Option<NodeRunStatus>,
    /// The work invocation behind the `Running` event, when one ran it.
    pub invocation_id: Option<String>,
    /// The turn and card of the event that ended it; `None` while it still runs.
    pub turn_id: Option<TurnId>,
    pub card_id: Option<CardId>,
}

impl NodeSpan {
    /// Milliseconds from start to end; `None` while it still runs.
    #[must_use]
    pub fn duration_ms(&self) -> Option<u64> {
        let end = self.end_utc_ms?;
        Some(u64::try_from(end.saturating_sub(self.start_utc_ms)).unwrap_or(0))
    }
}

/// The spans of `nodes` in `events` (sequence order): each `Running` event of a run and node is
/// paired with the next other state of the same run and node. Ended spans come in the order
/// they ended, then the ones still open, by run and node.
#[must_use]
pub fn code_node_spans(events: &[StoredEvent], nodes: &BTreeSet<NodeId>) -> Vec<NodeSpan> {
    let mut open: BTreeMap<(&RunId, &NodeId), NodeSpan> = BTreeMap::new();
    let mut spans = Vec::new();
    for event in events {
        let EventPayload::Run(RunEvent::NodeStateChanged {
            run_id,
            node_id,
            status,
            iteration,
            invocation_id,
            ..
        }) = &event.payload
        else {
            continue;
        };
        if !nodes.contains(node_id) {
            continue;
        }
        if *status == NodeRunStatus::Running {
            let span = NodeSpan {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                iteration: *iteration,
                start_utc_ms: event.ts_utc_ms,
                end_utc_ms: None,
                ended: None,
                invocation_id: invocation_id.clone(),
                turn_id: None,
                card_id: None,
            };
            open.insert((run_id, node_id), span);
        } else if let Some(mut span) = open.remove(&(run_id, node_id)) {
            span.end_utc_ms = Some(event.ts_utc_ms);
            span.ended = Some(*status);
            span.turn_id.clone_from(&event.turn_id);
            span.card_id.clone_from(&event.card_id);
            spans.push(span);
        }
    }
    spans.extend(open.into_values());
    spans
}

/// The times of the last [`TYPICAL_SAMPLES`] spans that succeeded, oldest first.
fn last_succeeded(spans: &[NodeSpan]) -> Vec<u64> {
    let succeeded: Vec<u64> = (spans.iter())
        .filter(|s| s.ended == Some(NodeRunStatus::Succeeded))
        .filter_map(NodeSpan::duration_ms)
        .collect();
    let from = succeeded.len().saturating_sub(TYPICAL_SAMPLES);
    succeeded.into_iter().skip(from).collect()
}

/// The median time of the last [`TYPICAL_SAMPLES`] spans that succeeded (of two middle values,
/// their mean rounded down); `None` when none succeeded.
#[must_use]
pub fn typical_ms(spans: &[NodeSpan]) -> Option<u64> {
    let mut last = last_succeeded(spans);
    last.sort_unstable();
    let mid = last.len() / 2;
    let high = *last.get(mid)?;
    if last.len() % 2 == 1 {
        return Some(high);
    }
    let low = *last.get(mid.checked_sub(1)?)?;
    Some(low + (high - low) / 2)
}

/// How many spans [`typical_ms`] reads.
#[must_use]
pub fn typical_samples(spans: &[NodeSpan]) -> u32 {
    u32::try_from(last_succeeded(spans).len()).unwrap_or(u32::MAX)
}

/// The most time a loop may still take: `typical` for each round of `cap` not done yet.
#[must_use]
pub fn rounds_left_ms(typical: u64, cap: u32, rounds_done: u32) -> u64 {
    typical.saturating_mul(u64::from(cap.saturating_sub(rounds_done)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(
        seq: u64,
        at: i64,
        run: &str,
        node: &str,
        status: NodeRunStatus,
        round: u32,
    ) -> StoredEvent {
        StoredEvent {
            seq,
            ts_utc_ms: at,
            session_id: None,
            run_id: Some(RunId::from(run)),
            turn_id: Some(TurnId::new("trn_fetch")),
            card_id: None,
            node_id: Some(NodeId::from(node)),
            invocation_id: None,
            top_session_id: None,
            session_path: None,
            payload: EventPayload::Run(RunEvent::NodeStateChanged {
                run_id: RunId::from(run),
                node_id: NodeId::from(node),
                status,
                iteration: round,
                timestamp_unix_ms: 0,
                error: None,
                invocation_id: None,
            }),
        }
    }

    fn span(ms: i64, ended: NodeRunStatus) -> NodeSpan {
        NodeSpan {
            run_id: RunId::from("r"),
            node_id: NodeId::from("fetch"),
            iteration: 1,
            start_utc_ms: 0,
            end_utc_ms: Some(ms),
            ended: Some(ended),
            invocation_id: None,
            turn_id: None,
            card_id: None,
        }
    }

    #[test]
    fn each_round_of_a_loop_is_one_span_and_a_running_node_stays_open() {
        use NodeRunStatus::{Failed, Running, Succeeded};
        let events = [
            state(1, 100, "run_1", "fetch", Running, 1),
            state(2, 150, "run_1", "agent", Running, 1),
            state(3, 400, "run_1", "fetch", Succeeded, 1),
            state(4, 500, "run_1", "fetch", Running, 2),
            state(5, 900, "run_1", "fetch", Failed, 2),
            state(6, 1000, "run_1", "fetch", Running, 3),
        ];
        let spans = code_node_spans(&events, &BTreeSet::from([NodeId::from("fetch")]));
        let rows: Vec<_> = (spans.iter())
            .map(|s| (s.iteration, s.start_utc_ms, s.end_utc_ms, s.ended))
            .collect();
        assert_eq!(
            rows,
            [
                (1, 100, Some(400), Some(Succeeded)),
                (2, 500, Some(900), Some(Failed)),
                (3, 1000, None, None),
            ]
        );
        assert_eq!(spans[0].turn_id, Some(TurnId::new("trn_fetch")));
        assert_eq!(spans[0].duration_ms(), Some(300));
        assert_eq!(spans[2].turn_id, None, "an open span has no ending event");
    }

    #[test]
    fn the_typical_time_is_the_median_of_the_last_ten_successful_runs() {
        use NodeRunStatus::{Failed, Succeeded};
        assert_eq!(typical_ms(&[]), None);
        assert_eq!(
            typical_ms(&[span(50_000, Failed)]),
            None,
            "failed runs are left out"
        );
        let three = [
            span(300, Succeeded),
            span(90_000, Failed),
            span(100, Succeeded),
            span(200, Succeeded),
        ];
        assert_eq!(typical_ms(&three), Some(200));
        assert_eq!(typical_samples(&three), 3);
        let two = [span(100, Succeeded), span(301, Succeeded)];
        assert_eq!(typical_ms(&two), Some(200));
        // Twelve runs: the two oldest (slow ones) are no longer read.
        let mut many = vec![span(60_000, Succeeded), span(60_000, Succeeded)];
        many.extend((1..=10).map(|i| span(i * 1000, Succeeded)));
        assert_eq!(typical_ms(&many), Some(5500));
        assert_eq!(typical_samples(&many), 10);
    }

    #[test]
    fn what_a_loop_may_still_take_counts_the_rounds_not_done() {
        assert_eq!(rounds_left_ms(4000, 7, 3), 16_000);
        assert_eq!(rounds_left_ms(4000, 7, 9), 0);
    }
}

//! What a session read derives about its card work and never stores: the flow's nodes that
//! work on cards now, how many of a round's selected cards moved on, and the check that a
//! card selection leaves out no prerequisite still to do. Pure.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    ActiveNodeState, BoardColumn, CardExecutionState, CardId, CardMoveReason, GateDecision, NodeId,
    NodeKind, RunId, SessionCard, SessionCheckpoint, SessionEvent, TurnCardProgress, TurnId,
};

use super::delivery::fix_cards_to_select;

/// The run of each card whose current attempt (the latest checkpoint of its unit) is running.
#[must_use]
pub fn running_card_runs(checkpoints: &[SessionCheckpoint]) -> Vec<(CardId, RunId)> {
    let mut latest: BTreeMap<(&TurnId, &CardId), &SessionCheckpoint> = BTreeMap::new();
    for cp in checkpoints {
        if let Some(card_id) = &cp.card_id {
            let slot = latest.entry((&cp.turn_id, card_id)).or_insert(cp);
            if cp.attempt >= slot.attempt {
                *slot = cp;
            }
        }
    }
    let running = latest
        .into_iter()
        .filter(|(_, cp)| cp.state == CardExecutionState::Running);
    running
        .filter_map(|((_, card_id), cp)| Some((card_id.clone(), cp.run_id.clone()?)))
        .collect()
}

/// Whether a card can be "at work" on a node of this kind. A run also passes through Start
/// and an entry Input, each for an instant; a read that falls in that instant must not show a
/// card at work there.
#[must_use]
pub const fn works_on_cards(kind: &NodeKind) -> bool {
    match kind {
        NodeKind::Start {} | NodeKind::End {} | NodeKind::Input { .. } => false,
        NodeKind::Agent { .. }
        | NodeKind::Code { .. }
        | NodeKind::Harness { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. }
        | NodeKind::SubFlow { .. } => true,
    }
}

/// Per node, the cards whose current attempt's run has that node running now (`card_runs`
/// from [`running_card_runs`], `node_runs`: the running nodes of those runs). A node with no
/// card is left out; nodes and cards come sorted.
#[must_use]
pub fn active_nodes(
    card_runs: &[(CardId, RunId)],
    node_runs: &[(RunId, NodeId)],
) -> Vec<ActiveNodeState> {
    let mut by_node: BTreeMap<&NodeId, BTreeSet<CardId>> = BTreeMap::new();
    for (card_id, run_id) in card_runs {
        for (_, node_id) in node_runs.iter().filter(|(run, _)| run == run_id) {
            by_node.entry(node_id).or_default().insert(card_id.clone());
        }
    }
    let nodes = by_node.into_iter().map(|(node_id, cards)| ActiveNodeState {
        node_id: node_id.clone(),
        active_count: u32::try_from(cards.len()).unwrap_or(u32::MAX),
        card_ids: cards.into_iter().collect(),
    });
    nodes.collect()
}

/// The cards chosen for the current round. Where the flow has a selection gate (`gated`):
/// the item ids of the latest selection decided after the round began, `None` until there is
/// one; else every card. With the conflict-fix cards the log selects again, less the cards
/// returned to the Backlog in this round and the cards that were Done before it began. `log`
/// holds the session's rounds, card moves, gates and fix cards, oldest first.
#[must_use]
pub fn round_selection(
    cards: &[SessionCard],
    gated: bool,
    log: &[SessionEvent],
) -> Option<Vec<CardId>> {
    let began = log
        .iter()
        .rposition(|e| matches!(e, SessionEvent::RoundStarted { .. }));
    let this_round = log.get(began.unwrap_or(0)..).unwrap_or_default();
    let chosen = this_round.iter().rev().find_map(|e| {
        if let SessionEvent::GateResolved {
            decision: GateDecision::Select { item_ids },
            ..
        } = e
        {
            Some(item_ids)
        } else {
            None
        }
    });
    if gated && chosen.is_none() {
        return None;
    }
    let fix = fix_cards_to_select(log);
    let (mut returned, mut done_now) = (BTreeSet::new(), BTreeSet::new());
    for event in this_round {
        if let SessionEvent::CardMoved {
            card_id,
            to,
            reason,
            ..
        } = event
        {
            if *reason == Some(CardMoveReason::Returned) {
                returned.insert(card_id);
            }
            if *to == BoardColumn::Done {
                done_now.insert(card_id);
            }
        }
    }
    let selected = cards.iter().filter(|c| {
        (!gated || chosen.is_some_and(|ids| ids.contains(&c.id.0)) || fix.contains(&c.id))
            && !returned.contains(&c.id)
            && (c.column != BoardColumn::Done || done_now.contains(&c.id))
    });
    Some(selected.map(|c| c.id.clone()).collect())
}

/// How many of `selected_ids` moved on (Human review, Done or Blocked), of how many are on the
/// board. `None` when none is.
#[must_use]
pub fn turn_card_progress(
    cards: &[SessionCard],
    selected_ids: &[CardId],
) -> Option<TurnCardProgress> {
    let selected: Vec<&SessionCard> = (cards.iter())
        .filter(|c| selected_ids.contains(&c.id))
        .collect();
    let moved_on = selected.iter().filter(|c| {
        matches!(
            c.column,
            BoardColumn::HumanReview | BoardColumn::Done | BoardColumn::Blocked
        )
    });
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    (!selected.is_empty()).then(|| TurnCardProgress {
        moved_on: count(moved_on.count()),
        selected: count(selected.len()),
    })
}

/// The first chosen card (by its id in `chosen`) with a direct prerequisite that a card of
/// the board has, that is not Done and that is not chosen too, with that prerequisite. A
/// chain is caught at each chosen link.
#[must_use]
pub fn unchosen_prerequisite<'a>(
    cards: &'a [SessionCard],
    chosen: &[String],
) -> Option<(&'a SessionCard, &'a SessionCard)> {
    let picked = |c: &SessionCard| chosen.contains(&c.id.0);
    let done = |code: &str| (cards.iter()).any(|c| c.code == code && c.column == BoardColumn::Done);
    cards.iter().filter(|c| picked(c)).find_map(|card| {
        let deps = card.depends_on_codes.iter().filter(|code| !done(code));
        let waits = deps.filter_map(|code| {
            let mut holders = cards.iter().filter(|d| &d.code == code);
            let first = holders.clone().next()?;
            (!holders.any(picked)).then_some(first)
        });
        waits.map(|prerequisite| (card, prerequisite)).next()
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{
        decide::tests::Res,
        waves::{YoloPick, yolo_pick},
    };
    use super::*;

    fn card(code: &str, column: &str, deps: &[&str], later: bool) -> Res<SessionCard> {
        serde_json::from_value(json!({
            "id": format!("crd_{code}"), "session_id": "ses_1", "code": code, "title": code,
            "brief": "", "column": column, "group_name": null, "tags": [], "depends_on_codes": deps,
            "author_name": "u", "round": 0, "iteration": 0, "max_iterations": 1, "size": "M",
            "branch_name": null, "commits_count": 0, "passed_qa_first_try": false,
            "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 0, "later": later,
        }))
        .map_err(|e| e.to_string())
    }

    fn ids(codes: &[&str]) -> Vec<CardId> {
        codes
            .iter()
            .map(|c| CardId::new(format!("crd_{c}")))
            .collect()
    }

    fn cp(
        turn: &str,
        code: &str,
        attempt: u32,
        state: &str,
        run: Option<&str>,
    ) -> Res<SessionCheckpoint> {
        serde_json::from_value(json!({
            "session_id": "ses_1", "turn_id": turn, "card_id": format!("crd_{code}"),
            "attempt": attempt, "state": state, "run_id": run, "output_validation": [],
            "updated_at_utc_ms": 0,
        }))
        .map_err(|e| e.to_string())
    }

    #[test]
    fn a_card_is_at_work_only_on_a_node_that_does_work() {
        // A run passes through Start too; a read in that instant shows no card there.
        assert!(!works_on_cards(&NodeKind::Start {}));
        assert!(!works_on_cards(&NodeKind::End {}));
        let router = NodeKind::Router {
            route_field: None,
            routes: Vec::new(),
        };
        assert!(works_on_cards(&router));
    }

    #[test]
    fn active_nodes_count_the_cards_whose_current_attempt_runs_the_node() -> Res<()> {
        let checkpoints = [
            cp("trn_b", "A", 1, "running", Some("run_a"))?,
            cp("trn_b", "B", 1, "failed", Some("run_b1"))?,
            cp("trn_b", "B", 2, "running", Some("run_b2"))?,
            // Its earlier attempt's run is not its current one.
            cp("trn_b", "C", 1, "running", Some("run_c1"))?,
            cp("trn_b", "C", 2, "pending", None)?,
        ];
        let pair = |run: &str, node: &str| (RunId::new(run), NodeId(node.to_owned()));
        let node_runs = [
            pair("run_b2", "dev"),
            pair("run_a", "dev"),
            pair("run_a", "check"),
            pair("run_b1", "lint"),
            pair("run_c1", "lint"),
        ];
        let card_runs = running_card_runs(&checkpoints);
        let got = active_nodes(&card_runs, &node_runs);
        let got: Vec<_> = (got.iter())
            .map(|n| (n.node_id.0.as_str(), n.card_ids.clone(), n.active_count))
            .collect();
        assert_eq!(
            got,
            vec![("check", ids(&["A"]), 1), ("dev", ids(&["A", "B"]), 2)]
        );
        assert_eq!(active_nodes(&card_runs, &[]), Vec::new());
        Ok(())
    }

    #[test]
    fn progress_counts_the_selected_cards_that_moved_on_and_drops_a_returned_one() -> Res<()> {
        let cards = [
            card("A", "Done", &[], false)?,
            card("B", "Backlog", &[], false)?,
            card("C", "HumanReview", &[], false)?,
            card("D", "Done", &[], false)?,
            card("E", "InProgress", &[], false)?,
            card("F", "Blocked", &[], false)?,
        ];
        let log: Vec<SessionEvent> = serde_json::from_value(json!([
            {"type": "card_moved", "card_id": "crd_D", "from": "ToTest", "to": "Done", "by": {"kind": "system"}},
            {"type": "round_started", "round": 2},
            {"type": "card_moved", "card_id": "crd_A", "from": "ToTest", "to": "Done", "by": {"kind": "system"}},
            {"type": "card_moved", "card_id": "crd_B", "from": "ToTest", "to": "Backlog", "by": {"kind": "user"}, "reason": "returned"},
        ]))
        .map_err(|e| e.to_string())?;
        // No selection gate: every card open when the round began, less B (returned this round)
        // and D (Done before it).
        let all = round_selection(&cards, false, &log).unwrap_or_default();
        assert_eq!(all, ids(&["A", "C", "E", "F"]));
        let progress = turn_card_progress(&cards, &all);
        assert_eq!(
            progress,
            Some(TurnCardProgress {
                moved_on: 3,
                selected: 4
            })
        );
        // A selection gate: nothing is selected until this round's choice is made, then
        // exactly the cards chosen at it (less B, returned this round). Round 2 starts before
        // its gate, as it does after a reopening.
        let event = |e: Value| serde_json::from_value::<SessionEvent>(e).map_err(|e| e.to_string());
        let open = json!({"type": "gate_opened", "gate_id": "g2", "kind": "select_items", "prompt": "Choose"});
        let chose = |gate: &str, ids: &[&str]| {
            json!({"type": "gate_resolved", "gate_id": gate,
            "decision": {"decision": "select", "item_ids": ids}, "by": {"kind": "user"}})
        };
        let round_1 = [event(open.clone())?];
        assert_eq!(round_selection(&cards, true, &round_1), None);
        let mut gated = vec![event(chose("g1", &["crd_A", "crd_B"]))?];
        gated.extend(log);
        gated.push(event(open)?);
        assert_eq!(round_selection(&cards, true, &gated), None);
        gated.push(event(chose("g2", &["crd_B", "crd_E"]))?);
        let chosen = round_selection(&cards, true, &gated).unwrap_or_default();
        assert_eq!(chosen, ids(&["E"]));
        let progress = turn_card_progress(&cards, &chosen);
        let (moved_on, selected) = (0, 1);
        assert_eq!(progress, Some(TurnCardProgress { moved_on, selected }));
        assert_eq!(turn_card_progress(&cards, &[]), None);
        Ok(())
    }

    #[test]
    fn a_choice_without_a_prerequisite_still_to_do_is_refused_and_yolo_never_makes_one() -> Res<()>
    {
        let cards = [
            card("A", "Backlog", &[], false)?,
            card("B", "Backlog", &["A"], false)?,
            card("C", "Backlog", &["B"], false)?,
            card("D", "Done", &[], false)?,
            card("E", "Backlog", &["D"], false)?,
            card("F", "Backlog", &[], true)?,
            card("G", "Backlog", &["F"], false)?,
            card("H", "Backlog", &["X"], false)?,
        ];
        let codes = |found: Option<(&SessionCard, &SessionCard)>| {
            found.map(|(c, p)| (c.code.clone(), p.code.clone()))
        };
        let strs =
            |codes: &[&str]| -> Vec<String> { codes.iter().map(|c| format!("crd_{c}")).collect() };
        for (chosen, refused) in [
            (strs(&["A", "B", "C", "E"]), None),
            (strs(&["C"]), Some(("C", "B"))),
            (strs(&["A", "C"]), Some(("C", "B"))),
            (strs(&["G", "H"]), Some(("G", "F"))),
            // A code no card has keeps the sentence it has today.
            (strs(&["H"]), None),
        ] {
            let want = refused.map(|(c, p)| (c.to_owned(), p.to_owned()));
            assert_eq!(
                codes(unchosen_prerequisite(&cards, &chosen)),
                want,
                "{chosen:?}"
            );
        }
        let YoloPick::Cards(picked) = yolo_pick(&cards) else {
            return Err("YOLO picked no cards".into());
        };
        let picked: Vec<String> = picked.into_iter().map(|id| id.0).collect();
        assert_eq!(picked, strs(&["A", "B", "C", "E", "H"]));
        assert_eq!(codes(unchosen_prerequisite(&cards, &picked)), None);
        Ok(())
    }
}

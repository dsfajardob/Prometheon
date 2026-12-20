//! What a session read derives about its card work and never stores: the flow's nodes that
//! work on cards now, how many of a round's selected cards moved on, and the check that a
//! card selection leaves out no prerequisite still to do. Pure.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    ActiveNodeState, BoardColumn, CardExecutionState, CardId, CardMoveReason, GateDecisionRecord,
    NodeId, OpenGate, RunId, SessionCard, SessionCheckpoint, SessionEvent, TurnCardProgress,
    TurnId,
};

use super::{
    delivery::{fix_cards_to_select, select_fix_card},
    state::{EngineCard, EngineEvent, SessionState, apply},
};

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

/// Per node, the cards whose current attempt's run has that node running now
/// (`node_runs`: the running nodes of those runs). A node with no card is left out; nodes and
/// cards come sorted.
#[must_use]
pub fn active_nodes(
    checkpoints: &[SessionCheckpoint],
    node_runs: &[(RunId, NodeId)],
) -> Vec<ActiveNodeState> {
    let mut by_node: BTreeMap<&NodeId, BTreeSet<CardId>> = BTreeMap::new();
    for (card_id, run_id) in running_card_runs(checkpoints) {
        for (_, node_id) in node_runs.iter().filter(|(run, _)| run == &run_id) {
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

/// The cards chosen for the current round, as the engine's state folds them: the latest
/// choice at a selection gate (`gates` with their `decisions`) and the conflict-fix cards the
/// log selects again, else every card; less the cards returned to the Backlog in this round
/// and the cards that were Done before it began. `log` holds the session's rounds, card moves,
/// gates and fix cards, oldest first.
#[must_use]
pub fn round_selection(
    cards: &[SessionCard],
    gates: Vec<OpenGate>,
    decisions: &[GateDecisionRecord],
    log: &[SessionEvent],
) -> Vec<CardId> {
    let mut state = SessionState::new(Vec::new(), NonZeroU32::MIN);
    state.cards = (cards.iter())
        .map(|c| EngineCard {
            id: c.id.clone(),
            code: c.code.clone(),
            depends_on_codes: c.depends_on_codes.clone(),
            column: c.column,
            selected: true,
        })
        .collect();
    let fold =
        |state: SessionState, event: EngineEvent| apply(state.clone(), &event).unwrap_or(state);
    // Only the choice of cards is read here: a gate's turn is not needed for it.
    for mut gate in gates.into_iter().filter(|g| g.closed_note.is_none()) {
        (gate.turn_id, gate.version) = (None, NonZeroU32::MIN);
        let gate_id = gate.gate_id.clone();
        state = fold(state, EngineEvent::GateOpened { gate });
        for d in decisions.iter().filter(|d| d.gate_id == gate_id) {
            let (version, decision) = (d.version, d.decision.clone());
            let gate_id = gate_id.clone();
            let decided = EngineEvent::GateDecided {
                gate_id,
                version,
                decision,
            };
            state = fold(state, decided);
        }
    }
    for card_id in fix_cards_to_select(log) {
        state = select_fix_card(state.clone(), &card_id).unwrap_or(state);
    }
    let began = log
        .iter()
        .rposition(|e| matches!(e, SessionEvent::RoundStarted { .. }));
    let mut done_now = BTreeSet::new();
    for event in log.get(began.unwrap_or(0)..).unwrap_or_default() {
        if let SessionEvent::CardMoved {
            card_id,
            to,
            reason,
            ..
        } = event
        {
            if *reason == Some(CardMoveReason::Returned) {
                let card_id = card_id.clone();
                state = fold(state, EngineEvent::CardReturned { card_id });
            }
            if *to == BoardColumn::Done {
                done_now.insert(card_id);
            }
        }
    }
    let selected = state.cards.iter().filter(|c| {
        c.selected
            && !state.returned.contains(&c.id)
            && (c.column != BoardColumn::Done || done_now.contains(&c.id))
    });
    selected.map(|c| c.id.clone()).collect()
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
        waits
            .into_iter()
            .next()
            .map(|prerequisite| (card, prerequisite))
    })
}

#[cfg(test)]
mod tests {
    use flow_contracts::GateKind;
    use serde_json::json;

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
    fn active_nodes_count_the_cards_whose_current_attempt_runs_the_node() -> Res<()> {
        let checkpoints = [
            cp("trn_b", "A", 1, "running", Some("run_a"))?,
            cp("trn_b", "B", 1, "failed", Some("run_b1"))?,
            cp("trn_b", "B", 2, "running", Some("run_b2"))?,
            // Its earlier attempt's run is not its current one; a finished one runs nothing.
            cp("trn_b", "C", 1, "running", Some("run_c1"))?,
            cp("trn_b", "C", 2, "pending", None)?,
            cp("trn_b", "D", 1, "succeeded", Some("run_d"))?,
        ];
        let pair = |run: &str, node: &str| (RunId::new(run), NodeId(node.to_owned()));
        let node_runs = [
            pair("run_b2", "dev"),
            pair("run_a", "dev"),
            pair("run_a", "check"),
            pair("run_b1", "lint"),
            pair("run_c1", "lint"),
            pair("run_d", "lint"),
        ];
        let got = active_nodes(&checkpoints, &node_runs);
        let got: Vec<_> = (got.iter())
            .map(|n| (n.node_id.0.as_str(), n.card_ids.clone(), n.active_count))
            .collect();
        assert_eq!(
            got,
            vec![("check", ids(&["A"]), 1), ("dev", ids(&["A", "B"]), 2)]
        );
        assert_eq!(active_nodes(&checkpoints, &[]), Vec::new());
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
        let all = round_selection(&cards, Vec::new(), &[], &log);
        assert_eq!(all, ids(&["A", "C", "E", "F"]));
        let progress = turn_card_progress(&cards, &all);
        assert_eq!(
            progress,
            Some(TurnCardProgress {
                moved_on: 3,
                selected: 4
            })
        );
        // A selection gate keeps exactly the cards chosen at it.
        let gate: OpenGate = serde_json::from_value(json!({
            "gate_id": "gate_1", "session_id": "ses_1", "kind": GateKind::SelectItems,
            "version": 3, "prompt": "Choose", "turn_id": "trn_gone", "opened_at_utc_ms": 0,
        }))
        .map_err(|e| e.to_string())?;
        let decision: GateDecisionRecord = serde_json::from_value(json!({
            "gate_id": "gate_1", "session_id": "ses_1", "version": 1, "by": {"kind": "user"},
            "decision": {"decision": "select", "item_ids": ["crd_B", "crd_E"]}, "decided_at_utc_ms": 0,
        }))
        .map_err(|e| e.to_string())?;
        let chosen = round_selection(&cards, vec![gate], &[decision], &log);
        assert_eq!(chosen, ids(&["E"]));
        let progress = turn_card_progress(&cards, &chosen);
        assert_eq!(
            progress,
            Some(TurnCardProgress {
                moved_on: 0,
                selected: 1
            })
        );
        assert_eq!(turn_card_progress(&cards, &ids(&["B"])[..0]), None);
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

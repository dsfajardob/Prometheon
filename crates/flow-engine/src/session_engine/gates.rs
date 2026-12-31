//! Human gates in the session engine: whether a decision fits the gate it names, what a
//! decision does to the session, and where a turn's declared gate stands. Pure; the driver
//! gives each gate its id and time and feeds it back as [`EngineEvent::GateOpened`].
//!
//! [`EngineEvent::GateOpened`]: super::state::EngineEvent::GateOpened

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    BoardColumn, CardExecutionState, CardId, EdgeKind, FlowGraph, GateKind, NodeId,
    SessionCheckpoint, StepId, TurnId,
    session_runtime::{GateDecision, GateId, OpenGate},
};

use super::state::{ApplyError, PlannedTurn, SessionState, UnitPhase};

/// A gate the session opened and, once decided, what the user chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineGate {
    pub gate: OpenGate,
    /// The round the gate opened in.
    pub round: u32,
    /// `None` while the gate is open.
    pub decision: Option<GateDecision>,
}

/// Why a decision is refused; the daemon answers it with 409.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateConflictError {
    /// The gate was already decided.
    Closed(GateId),
    /// The decision was made against another version of the gate.
    StaleVersion {
        gate_id: GateId,
        current: NonZeroU32,
        got: NonZeroU32,
    },
    /// A selection sent to a gate that does not choose items.
    WrongDecision(GateId),
}

/// Whether `decision`, made against `expected_version`, may close `gate`.
pub fn evaluate_gate_decision(
    gate: &OpenGate,
    is_open: bool,
    expected_version: NonZeroU32,
    decision: &GateDecision,
) -> Result<(), GateConflictError> {
    if !is_open {
        return Err(GateConflictError::Closed(gate.gate_id.clone()));
    }
    if expected_version != gate.version {
        return Err(GateConflictError::StaleVersion {
            gate_id: gate.gate_id.clone(),
            current: gate.version,
            got: expected_version,
        });
    }
    let wrong = match decision {
        GateDecision::Select { .. } => gate.kind != GateKind::SelectItems,
        GateDecision::SendBack { .. } => !sends_back(gate.kind) || gate.sends_back == Some(false),
        GateDecision::Approve | GateDecision::Stop => false,
    };
    if wrong {
        return Err(GateConflictError::WrongDecision(gate.gate_id.clone()));
    }
    Ok(())
}

/// Whether a gate of `kind` can send its turn back to run again.
#[must_use]
pub const fn sends_back(kind: GateKind) -> bool {
    match kind {
        GateKind::ApproveOutput
        | GateKind::ApproveCard
        | GateKind::ApproveFix
        | GateKind::NodeHumanReview => true,
        GateKind::SelectItems
        | GateKind::ConfirmDelivery
        | GateKind::LimitDecision
        | GateKind::PreTurnWaitForMe => false,
    }
}

/// The steps whose output reaches the review node `node` directly (a forward edge from one of
/// their nodes, its own step included): a send back at its gate runs them again before it.
#[must_use]
pub fn review_feeders(graph: &FlowGraph, node: &NodeId) -> BTreeSet<StepId> {
    let step_of = |id: &NodeId| {
        let found = graph.nodes.iter().find(|n| &n.id == id);
        found.and_then(|n| n.ui_meta.as_ref()?.turn_id.clone())
    };
    (graph.edges.iter())
        .filter(|e| &e.target_node == node && e.kind == EdgeKind::Forward)
        .filter_map(|e| step_of(&e.source_node))
        .collect()
}

/// Closes the gate `gate_id` with `decision`: a selection picks the session's cards, a send
/// back runs the turn again, a stop ends the session.
pub(super) fn apply_gate_decision(
    state: &mut SessionState,
    gate_id: &GateId,
    version: NonZeroU32,
    decision: &GateDecision,
) -> Result<(), ApplyError> {
    let entry = state
        .gates
        .iter_mut()
        .find(|g| &g.gate.gate_id == gate_id)
        .ok_or_else(|| ApplyError::UnknownGate(gate_id.clone()))?;
    evaluate_gate_decision(&entry.gate, entry.decision.is_none(), version, decision)
        .map_err(ApplyError::Gate)?;
    entry.gate.version = entry.gate.version.saturating_add(1);
    entry.decision = Some(decision.clone());
    match decision {
        GateDecision::Approve => {}
        GateDecision::SendBack { .. } => {
            let turn_id = entry.gate.turn_id.as_ref();
            let card_id = entry.gate.card_id.as_ref();
            let every_step = every_step(&entry.gate);
            let round = state.round;
            // A gate on one card sends back only that card's unit; a card's own review gate
            // sends back its unit of every per-card step (their turns open again).
            let units = state.units.iter_mut().filter(|((t, c), u)| {
                (every_step || Some(t) == turn_id)
                    && card_id.is_none_or(|id| Some(id) == c.as_ref())
                    && u.round == round
                    && u.phase == UnitPhase::Succeeded
            });
            for (_, unit) in units {
                unit.phase = UnitPhase::Retry;
            }
        }
        GateDecision::Select { item_ids } => {
            for card in &mut state.cards {
                card.selected = !card.chat_draft && item_ids.contains(&card.id.0);
            }
        }
        GateDecision::Stop => state.stopped = true,
    }
    Ok(())
}

/// Whether a send back at `gate` runs the card's unit of every per-card step again: the gate
/// is the card's own review gate.
fn every_step(gate: &OpenGate) -> bool {
    gate.kind == GateKind::ApproveCard && gate.card_id.is_some()
}

/// The cards a card review gate approves: the card it names, else every selected card still
/// open or that passed the gate's turn this round.
#[must_use]
pub fn cards_under_review(state: &SessionState, gate: &OpenGate) -> Vec<CardId> {
    if let Some(card_id) = &gate.card_id {
        return vec![card_id.clone()];
    }
    let passed = |id| {
        let turn = gate.turn_id.as_ref();
        turn.is_some_and(|t| state.succeeded(t, Some(id)))
    };
    let cards = state.cards.iter().filter(|c| c.selected);
    cards
        .filter(|c| c.column != BoardColumn::Done || passed(&c.id))
        .map(|c| c.id.clone())
        .collect()
}

/// The gate a turn's step waits for before it starts ("wait for me", in either spelling:
/// [`flow_contracts::FlowTurnDef::waits_for_me`]) and the one it waits for once its output is
/// in (its `gate`, unless that is the old spelling of "wait for me"). A step may have both: the
/// first opens before each round's start, the second after that round's output; one "wait for
/// me" gate per start however it is spelt.
#[must_use]
pub fn declared_gates(turn: &PlannedTurn) -> (Option<GateKind>, Option<GateKind>) {
    let before = turn
        .step
        .waits_for_me()
        .then_some(GateKind::PreTurnWaitForMe);
    let after = (turn.step.gate.as_ref().map(|g| g.kind))
        .filter(|kind| *kind != GateKind::PreTurnWaitForMe);
    (before, after)
}

/// Where a turn's gate of one kind stands this round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateStep {
    /// The gate has to open: it never did this round, or the last one was sent back.
    Open(GateKind),
    /// The gate is open and waits for its decision.
    Waiting(GateId),
    Passed,
}

/// Where the gate of `kind` on `turn_id` stands, read from its latest opening this round.
#[must_use]
pub fn gate_step(state: &SessionState, turn_id: &TurnId, kind: GateKind) -> GateStep {
    let latest = state.gates.iter().rev().find(|g| {
        g.round == state.round
            && g.gate.kind == kind
            && g.gate.turn_id.as_ref() == Some(turn_id)
            && g.gate.card_id.is_none()
    });
    step_of(latest, kind)
}

/// Where the review gate of `card_id` at `turn_id` stands this round.
#[must_use]
pub fn card_gate_step(state: &SessionState, turn_id: &TurnId, card_id: &CardId) -> GateStep {
    step_of(state.card_gate(turn_id, card_id), GateKind::ApproveCard)
}

fn step_of(latest: Option<&EngineGate>, kind: GateKind) -> GateStep {
    match latest.map(|g| (g, g.decision.as_ref())) {
        None | Some((_, Some(GateDecision::SendBack { .. }))) => GateStep::Open(kind),
        Some((g, None)) => GateStep::Waiting(g.gate.gate_id.clone()),
        Some((
            _,
            Some(GateDecision::Approve | GateDecision::Select { .. } | GateDecision::Stop),
        )) => GateStep::Passed,
    }
}

/// The next attempts a send back of `gate` starts: one `Pending` checkpoint after each unit of
/// its turn (of every per-card step, for a card's own review gate) whose latest attempt passed
/// in `round`, the way a retry asks for one, so a restarted driver still runs it. A gate whose turn has not run yet ("wait for me") or whose
/// kind is never sent back starts none.
#[must_use]
pub fn send_back_checkpoints(
    gate: &OpenGate,
    checkpoints: &[SessionCheckpoint],
    round: u32,
    now: i64,
) -> Vec<SessionCheckpoint> {
    let Some(turn_id) = gate.turn_id.as_ref().filter(|_| sends_back(gate.kind)) else {
        return Vec::new();
    };
    let mut latest: BTreeMap<(&TurnId, Option<&CardId>), &SessionCheckpoint> = BTreeMap::new();
    let (card, every_step) = (gate.card_id.as_ref(), every_step(gate));
    let ours = |cp: &&SessionCheckpoint| {
        (every_step || &cp.turn_id == turn_id)
            && card.is_none_or(|id| cp.card_id.as_ref() == Some(id))
    };
    for cp in checkpoints.iter().filter(ours) {
        latest.insert((&cp.turn_id, cp.card_id.as_ref()), cp);
    }
    next_attempts(latest.into_values(), round, now)
}

/// The next attempt a candidate pick starts: one `Pending` checkpoint after the card's unit of
/// the step that made the picked file (`turn_id`; `card_id` `None` for the round's integration
/// step), when its latest attempt passed in `round`. Unlike a send back at the card's own gate,
/// the card's other per-card steps keep the attempt that passed: a pick runs none of them.
#[must_use]
pub fn pick_checkpoint(
    turn_id: &TurnId,
    card_id: Option<&CardId>,
    checkpoints: &[SessionCheckpoint],
    round: u32,
    now: i64,
) -> Option<SessionCheckpoint> {
    let latest = (checkpoints.iter())
        .filter(|cp| &cp.turn_id == turn_id && cp.card_id.as_ref() == card_id)
        .max_by_key(|cp| cp.attempt);
    next_attempts(latest, round, now).pop()
}

/// The `Pending` next attempt of each of `latest` (one checkpoint per unit) that passed in
/// `round`.
fn next_attempts<'a>(
    latest: impl IntoIterator<Item = &'a SessionCheckpoint>,
    round: u32,
    now: i64,
) -> Vec<SessionCheckpoint> {
    latest
        .into_iter()
        .filter(|cp| cp.state == CardExecutionState::Succeeded && cp.round == Some(round))
        .map(|cp| SessionCheckpoint {
            attempt: cp.attempt.saturating_add(1),
            state: CardExecutionState::Pending,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            verdict_approved: None,
            ended_by: None,
            updated_at_utc_ms: now,
            ..cp.clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use flow_contracts::SessionId;

    use super::*;

    fn cp(card: &str, attempt: u32, state: CardExecutionState, round: u32) -> SessionCheckpoint {
        SessionCheckpoint {
            session_id: SessionId::new("ses_1"),
            turn_id: TurnId::new("trn_1"),
            card_id: Some(CardId::new(card)),
            attempt: NonZeroU32::new(attempt).unwrap_or(NonZeroU32::MIN),
            state,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            failure: None,
            verdict_approved: None,
            ended_by: None,
            round: Some(round),
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: 1,
        }
    }

    #[test]
    fn a_send_back_reruns_only_this_rounds_passed_units_of_the_turn() {
        let mut gate = OpenGate {
            gate_id: GateId::new("gat_1"),
            session_id: SessionId::new("ses_1"),
            kind: GateKind::ApproveOutput,
            version: NonZeroU32::MIN,
            prompt: String::new(),
            turn_id: Some(TurnId::new("trn_1")),
            card_id: None,
            node_id: None,
            opened_at_utc_ms: 1,
            closed_note: None,
            run_id: None,
            sends_back: None,
        };
        let cps = [
            cp("crd_old", 1, CardExecutionState::Succeeded, 1),
            cp("crd_a", 1, CardExecutionState::Failed, 2),
            cp("crd_a", 2, CardExecutionState::Succeeded, 2),
            cp("crd_b", 1, CardExecutionState::Failed, 2),
        ];
        let next = send_back_checkpoints(&gate, &cps, 2, 9);
        let picked: Vec<_> = next
            .iter()
            .map(|c| (c.card_id.clone(), c.attempt.get()))
            .collect();
        assert_eq!(picked, [(Some(CardId::new("crd_a")), 3)]);
        assert_eq!(
            next.first().map(|c| (c.state, c.round)),
            Some((CardExecutionState::Pending, Some(2)))
        );
        gate.kind = GateKind::PreTurnWaitForMe;
        assert!(send_back_checkpoints(&gate, &cps, 2, 9).is_empty());
    }
    /// A send back at a card's own gate writes the next attempt of that card's passed unit of
    /// every per-card step this round, and of no other card.
    #[test]
    fn a_card_gate_send_back_reruns_every_unit_of_its_card() {
        let at = |turn: &str, card: &str| SessionCheckpoint {
            turn_id: TurnId::new(turn),
            ..cp(card, 1, CardExecutionState::Succeeded, 1)
        };
        let cps = [
            at("trn_1", "crd_a"),
            at("trn_2", "crd_a"),
            at("trn_1", "crd_b"),
        ];
        let gate = OpenGate {
            gate_id: GateId::new("gat_1"),
            session_id: SessionId::new("ses_1"),
            kind: GateKind::ApproveCard,
            version: NonZeroU32::MIN,
            prompt: String::new(),
            turn_id: Some(TurnId::new("trn_2")),
            card_id: Some(CardId::new("crd_a")),
            node_id: None,
            opened_at_utc_ms: 1,
            closed_note: None,
            run_id: None,
            sends_back: None,
        };
        let next = send_back_checkpoints(&gate, &cps, 1, 9);
        let picked: Vec<_> = (next.iter())
            .map(|c| (c.turn_id.as_str(), c.card_id.clone(), c.attempt.get()))
            .collect();
        let a = Some(CardId::new("crd_a"));
        assert_eq!(picked, [("trn_1", a.clone(), 2), ("trn_2", a.clone(), 2)]);
        // A candidate pick on the card runs only its unit of the step that made the file.
        let crd_a = CardId::new("crd_a");
        let pick = pick_checkpoint(&TurnId::new("trn_1"), Some(&crd_a), &cps, 1, 9);
        let pick = pick.map(|c| {
            (
                c.turn_id.as_str().to_owned(),
                c.card_id,
                c.attempt.get(),
                c.state,
            )
        });
        assert_eq!(
            pick,
            Some(("trn_1".to_owned(), a, 2, CardExecutionState::Pending))
        );
        assert_eq!(
            pick_checkpoint(&TurnId::new("trn_1"), Some(&crd_a), &cps, 2, 9),
            None
        );
    }

    /// A card gate rebuilt after a restart stands as it did live: the decision folded after
    /// the round's units (live) or before them (rebuilt from the gates, then the checkpoints).
    #[test]
    fn a_card_gate_decision_rebuilds_in_either_order() -> Result<(), String> {
        use super::super::decide::{
            EngineCommand, HoldReason, decide,
            tests::{card, card_opened, decided, key, pass, run, sess, turn},
        };
        use super::super::restore::checkpoint_unit;
        use serde_json::json;
        let gated = json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } });
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("review", 2, gated)?,
        ];
        let back = GateDecision::SendBack {
            note: "again".into(),
        };
        // `None`: the gate is still open at the restart.
        for decision in [Some(GateDecision::Approve), Some(back), None] {
            let mut gate_events = vec![card_opened("g1", "review", "A")?];
            if let Some(d) = decision.clone() {
                gate_events.push(decided("g1", 1, d)?);
            }
            let s = sess(plan.clone(), &[card("A", &[])])?;
            let s = pass(s, &key("impl", Some("A"), 1)?)?;
            let live = pass(s, &key("review", Some("A"), 1)?)?;
            let live = run(live, &gate_events)?;
            let rebuilt = run(sess(plan.clone(), &[card("A", &[])])?, &gate_events)?;
            let mut cps = vec![at_turn("trn_impl"), at_turn("trn_review")];
            // The decide route writes a send back's next attempts with its decision.
            let gate = (rebuilt.gates.first()).ok_or("no gate")?.gate.clone();
            if matches!(decision, Some(GateDecision::SendBack { .. })) {
                cps.extend(send_back_checkpoints(&gate, &cps, 1, 9));
            }
            let mut rebuilt = rebuilt;
            for (seq, cp) in (0u64..).zip(&cps) {
                let unit = checkpoint_unit(cp, seq, false);
                rebuilt
                    .units
                    .insert((cp.turn_id.clone(), cp.card_id.clone()), unit);
            }
            assert_eq!(decide(&rebuilt), decide(&live), "{decision:?}");
            assert!(!decide(&live).is_empty(), "{decision:?}");
            let holds = decide(&live).iter().any(|c| {
                matches!(c, EngineCommand::Hold { reason: HoldReason::Gate(g), .. } if g.as_str() == "g1")
            });
            assert_eq!(
                holds,
                decision.is_none(),
                "an open gate holds after the rebuild"
            );
        }
        Ok(())
    }

    fn at_turn(turn: &str) -> SessionCheckpoint {
        SessionCheckpoint {
            turn_id: TurnId::new(turn),
            ..cp("crd_A", 1, CardExecutionState::Succeeded, 1)
        }
    }

    #[test]
    fn a_selection_keeps_out_cards_added_after_it_live_and_when_replayed() -> Result<(), String> {
        use super::super::state::{EngineCard, EngineEvent, apply};
        use flow_contracts::BoardColumn;
        let card = |id: &str| EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new(id),
                code: id.to_owned(),
                depends_on_codes: Vec::new(),
                column: BoardColumn::Backlog,
                selected: true,
                kind: flow_contracts::CardKind::Work,
                chat_draft: false,
            },
        };
        let opened = EngineEvent::GateOpened {
            gate: OpenGate {
                gate_id: GateId::new("gat_1"),
                session_id: SessionId::new("ses_1"),
                kind: GateKind::SelectItems,
                version: NonZeroU32::MIN,
                prompt: String::new(),
                turn_id: None,
                card_id: None,
                node_id: None,
                opened_at_utc_ms: 1,
                closed_note: None,
                run_id: None,
                sends_back: None,
            },
        };
        let chose = EngineEvent::GateDecided {
            gate_id: GateId::new("gat_1"),
            version: NonZeroU32::MIN,
            decision: GateDecision::Select {
                item_ids: vec!["crd_a".to_owned()],
            },
        };
        let fold = |events: &[&EngineEvent]| -> Result<Vec<(String, bool)>, String> {
            let mut s = SessionState::new(Vec::new(), NonZeroU32::MIN);
            for e in events {
                s = apply(s, e).map_err(|e| format!("{e:?}"))?;
            }
            Ok(s.cards
                .iter()
                .map(|c| (c.id.0.clone(), c.selected))
                .collect())
        };
        let (a, b, late) = (card("crd_a"), card("crd_b"), card("crd_late"));
        // Live: the late card arrives after the decision. Rebuilt: every card comes first.
        let live = fold(&[&a, &b, &opened, &chose, &late])?;
        let rebuilt = fold(&[&a, &b, &late, &opened, &chose])?;
        let want = [("crd_a", true), ("crd_b", false), ("crd_late", false)];
        let want: Vec<_> = want.iter().map(|(i, s)| ((*i).to_owned(), *s)).collect();
        assert_eq!((live, rebuilt), (want.clone(), want));
        Ok(())
    }

    #[test]
    fn send_back_is_refused_on_a_gate_that_cannot_send_back() {
        let gate = |kind| OpenGate {
            gate_id: GateId::new("gat_1"),
            session_id: SessionId::new("ses_1"),
            kind,
            version: NonZeroU32::MIN,
            prompt: String::new(),
            turn_id: Some(TurnId::new("trn_1")),
            card_id: None,
            node_id: None,
            opened_at_utc_ms: 1,
            closed_note: None,
            run_id: None,
            sends_back: None,
        };
        let back = GateDecision::SendBack {
            note: "again".to_owned(),
        };
        let wrong = Err(GateConflictError::WrongDecision(GateId::new("gat_1")));
        for (kind, want) in [
            (GateKind::ApproveOutput, Ok(())),
            (GateKind::PreTurnWaitForMe, wrong.clone()),
            (GateKind::SelectItems, wrong.clone()),
            (GateKind::LimitDecision, wrong),
        ] {
            let got = evaluate_gate_decision(&gate(kind), true, NonZeroU32::MIN, &back);
            assert_eq!(got, want, "{kind:?}");
        }
    }
}

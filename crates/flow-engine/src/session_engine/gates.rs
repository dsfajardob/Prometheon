//! Human gates in the session engine: whether a decision fits the gate it names, what a
//! decision does to the session, and where a turn's declared gate stands. Pure; the driver
//! gives each gate its id and time and feeds it back as [`EngineEvent::GateOpened`].
//!
//! [`EngineEvent::GateOpened`]: super::state::EngineEvent::GateOpened

use std::num::NonZeroU32;

use flow_contracts::{
    BoardColumn, CardId, GateKind, TurnId,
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
    let select = matches!(decision, GateDecision::Select { .. });
    if select && gate.kind != GateKind::SelectItems {
        return Err(GateConflictError::WrongDecision(gate.gate_id.clone()));
    }
    Ok(())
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
    let turn_id = entry.gate.turn_id.clone();
    match decision {
        GateDecision::Approve => {}
        GateDecision::SendBack { .. } => {
            let round = state.round;
            let units = state.units.iter_mut().filter(|((t, _), u)| {
                Some(t) == turn_id.as_ref() && u.round == round && u.phase == UnitPhase::Succeeded
            });
            for (_, unit) in units {
                unit.phase = UnitPhase::Retry;
            }
        }
        GateDecision::Select { item_ids } => {
            for card in &mut state.cards {
                card.selected = item_ids.contains(&card.id.0);
            }
        }
        GateDecision::Stop => state.stopped = true,
    }
    Ok(())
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

/// The gate a turn's step declares before it starts ("wait for me") and the one it waits for
/// once its output is in.
#[must_use]
pub fn declared_gates(turn: &PlannedTurn) -> (Option<GateKind>, Option<GateKind>) {
    match turn.step.gate.as_ref().map(|g| g.kind) {
        Some(GateKind::PreTurnWaitForMe) => (Some(GateKind::PreTurnWaitForMe), None),
        after => (None, after),
    }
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
        g.round == state.round && g.gate.kind == kind && g.gate.turn_id.as_ref() == Some(turn_id)
    });
    match latest.map(|g| (g, g.decision.as_ref())) {
        None | Some((_, Some(GateDecision::SendBack { .. }))) => GateStep::Open(kind),
        Some((g, None)) => GateStep::Waiting(g.gate.gate_id.clone()),
        Some((
            _,
            Some(GateDecision::Approve | GateDecision::Select { .. } | GateDecision::Stop),
        )) => GateStep::Passed,
    }
}

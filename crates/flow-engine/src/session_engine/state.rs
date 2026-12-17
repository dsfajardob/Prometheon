//! The session engine's state and [`apply`]: a pure fold of engine events over the ordered,
//! declarative turns of a flow. No clock and no I/O; the driver records what happened and
//! feeds it back here.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    BoardColumn, CardId, FlowTurnDef, OutputKind, OutputValidationRecord, StepMode, TurnId,
};

use crate::output_checks::{RepairDecision, decide_repair};

/// One attempt at one unit of a turn's work: the checkpoint key without its session.
/// `card_id` is `None` when the step runs once over its whole input.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnitKey {
    pub turn_id: TurnId,
    pub card_id: Option<CardId>,
    pub attempt: NonZeroU32,
}

/// Where the latest attempt of a unit stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnitPhase {
    Running,
    /// The run ended; its output has not been checked yet.
    AwaitingCheck,
    /// The first check failed; the agent is asked once more with `message`.
    Repairing {
        message: String,
    },
    /// The output passed its check.
    Succeeded,
    Failed,
    /// The user asked for the failed unit again; it starts as the next attempt.
    Retry,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub attempt: NonZeroU32,
    /// The round the attempt ran in.
    pub round: u32,
    /// How many output checks this attempt has had.
    pub checks: u32,
    pub phase: UnitPhase,
}

/// A flow step bound to the turn that runs it in this session.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedTurn {
    pub turn_id: TurnId,
    pub step: FlowTurnDef,
}

impl PlannedTurn {
    #[must_use]
    pub fn per_card(&self) -> bool {
        self.step.step_mode == Some(StepMode::PerCardLoop)
    }

    /// Whether the step hands in a verdict: its pass is an approval only when the verdict
    /// says so.
    #[must_use]
    pub fn reviews(&self) -> bool {
        self.step.output_kind == Some(OutputKind::Verdict)
    }
}

/// What the engine knows of one board card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineCard {
    pub id: CardId,
    pub code: String,
    pub depends_on_codes: Vec<String>,
    pub column: BoardColumn,
    /// Whether the user picked this card for the session's per-card steps.
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    /// The flow's steps in `order_index` order.
    pub turns: Vec<PlannedTurn>,
    pub max_rounds: NonZeroU32,
    /// The current round; 0 before the first one starts.
    pub round: u32,
    /// The round in which each turn last completed.
    pub completed: BTreeMap<TurnId, u32>,
    /// The named step outputs (`output_name`) that exist.
    pub outputs: BTreeSet<String>,
    pub cards: Vec<EngineCard>,
    /// The latest attempt of each unit.
    pub units: BTreeMap<(TurnId, Option<CardId>), Unit>,
    /// What the verdict of a reviewing attempt said: `true` approves.
    pub verdicts: BTreeMap<UnitKey, bool>,
}

/// Something that happened, as the engine needs to know it.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    CardAdded {
        card: EngineCard,
    },
    CardMoved {
        card_id: CardId,
        to: BoardColumn,
    },
    RoundStarted {
        round: u32,
    },
    TurnStarted {
        key: UnitKey,
    },
    /// The run of an attempt (or its repair) ended and its output is ready to check.
    RunFinished {
        key: UnitKey,
    },
    OutputChecked {
        key: UnitKey,
        record: OutputValidationRecord,
    },
    TurnCompleted {
        turn_id: TurnId,
    },
    /// The user asked to run the failed units of a turn again.
    TurnRetried {
        turn_id: TurnId,
    },
    /// A reviewing attempt that passed its output check gave this verdict.
    VerdictGiven {
        key: UnitKey,
        approved: bool,
    },
}

/// Why an event does not fit the state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyError {
    UnknownTurn(TurnId),
    UnknownCard(CardId),
    OutOfOrderRound {
        expected: u32,
        got: u32,
    },
    PrerequisitesMissing {
        turn_id: TurnId,
        missing: Vec<String>,
    },
    /// A finished checkpoint key was used again; a new attempt needs a higher number.
    KeyReused(UnitKey),
    /// The event names an attempt that is not current or not in the right phase.
    UnexpectedUnit(UnitKey),
    /// Some unit of the turn has no passing output check.
    OutputNotChecked(TurnId),
}

impl SessionState {
    /// A session that has not started, running `turns` (sorted here by `order_index`).
    #[must_use]
    pub fn new(mut turns: Vec<PlannedTurn>, max_rounds: NonZeroU32) -> Self {
        turns.sort_by_key(|t| t.step.order_index);
        Self {
            turns,
            max_rounds,
            round: 0,
            completed: BTreeMap::new(),
            outputs: BTreeSet::new(),
            cards: Vec::new(),
            units: BTreeMap::new(),
            verdicts: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn turn(&self, turn_id: &TurnId) -> Option<&PlannedTurn> {
        self.turns.iter().find(|t| &t.turn_id == turn_id)
    }

    #[must_use]
    pub fn is_completed(&self, turn: &PlannedTurn) -> bool {
        self.completed.get(&turn.turn_id) == Some(&self.round)
    }

    /// The prerequisite outputs of `turn` that do not exist yet.
    #[must_use]
    pub fn missing_outputs(&self, turn: &PlannedTurn) -> Vec<String> {
        let wanted = turn.step.prerequisite_outputs.iter().flatten();
        wanted
            .filter(|name| !self.outputs.contains(*name))
            .cloned()
            .collect()
    }

    /// The unit's attempt in the current round, if it has one.
    #[must_use]
    pub fn current_unit(&self, turn_id: &TurnId, card_id: Option<&CardId>) -> Option<&Unit> {
        self.units
            .get(&(turn_id.clone(), card_id.cloned()))
            .filter(|u| u.round == self.round)
    }

    #[must_use]
    pub fn succeeded(&self, turn_id: &TurnId, card_id: Option<&CardId>) -> bool {
        self.current_unit(turn_id, card_id)
            .is_some_and(|u| u.phase == UnitPhase::Succeeded)
    }

    /// Whether the unit passed and, for a reviewing turn, its verdict approved it. Passing
    /// the output check alone is no approval.
    #[must_use]
    pub fn approved(&self, turn: &PlannedTurn, card_id: Option<&CardId>) -> bool {
        self.current_unit(&turn.turn_id, card_id).is_some_and(|u| {
            let key = UnitKey {
                turn_id: turn.turn_id.clone(),
                card_id: card_id.cloned(),
                attempt: u.attempt,
            };
            u.phase == UnitPhase::Succeeded
                && (!turn.reviews() || self.verdicts.get(&key) == Some(&true))
        })
    }

    /// The steps that run once over all cards after the first per-card step and review them.
    pub fn whole_reviews(&self) -> impl Iterator<Item = &PlannedTurn> {
        let first = self.turns.iter().position(PlannedTurn::per_card);
        let after = first.map_or(self.turns.len(), |p| p.saturating_add(1));
        let later = self.turns.iter().skip(after);
        later.filter(|t| !t.per_card() && t.reviews())
    }

    /// Whether every step that covers the card approved it this round: it may go to `Done`.
    #[must_use]
    pub fn card_approved(&self, card_id: &CardId) -> bool {
        let mut per_card = self.turns.iter().filter(|t| t.per_card()).peekable();
        per_card.peek().is_some()
            && per_card.all(|t| self.approved(t, Some(card_id)))
            && self.whole_reviews().all(|t| self.approved(t, None))
    }

    /// Whether a per-card step before `turn` passed the card this round without approving it:
    /// the card goes back and waits for the next round.
    #[must_use]
    pub fn sent_back(&self, card_id: &CardId, before: u32) -> bool {
        let earlier = self
            .turns
            .iter()
            .filter(|t| t.per_card() && t.step.order_index < before);
        earlier
            .filter(|t| self.succeeded(&t.turn_id, Some(card_id)))
            .any(|t| !self.approved(t, Some(card_id)))
    }

    /// Whether the card can still reach `Done` this round. A dependency cycle counts as
    /// possible, so it shows as blocked rather than as waiting for the next round.
    fn can_finish(&self, card: &EngineCard, depth: usize) -> bool {
        if card.column == BoardColumn::Done || self.card_approved(&card.id) {
            return true;
        }
        let Some(depth) = depth.checked_sub(1) else {
            return true;
        };
        card.selected
            && self.whole_reviews().next().is_none()
            && !self.sent_back(&card.id, u32::MAX)
            && card.depends_on_codes.iter().all(|code| {
                self.code_done(code)
                    || self
                        .cards
                        .iter()
                        .any(|d| &d.code == code && self.can_finish(d, depth))
            })
    }

    /// Whether the card waits for a dependency that cannot reach `Done` this round.
    #[must_use]
    pub fn deferred(&self, card: &EngineCard) -> bool {
        let depth = self.cards.len();
        card.depends_on_codes.iter().any(|code| {
            !self.code_done(code)
                && self.cards.iter().any(|d| &d.code == code)
                && self
                    .cards
                    .iter()
                    .filter(|d| &d.code == code)
                    .all(|d| !self.can_finish(d, depth))
        })
    }

    /// Whether the user picked any card for the per-card steps.
    #[must_use]
    pub fn has_cards(&self) -> bool {
        self.cards.iter().any(|c| c.selected)
    }

    /// Whether a card with this code is on the board and `Done`.
    #[must_use]
    pub fn code_done(&self, code: &str) -> bool {
        self.cards
            .iter()
            .any(|c| c.code == code && c.column == BoardColumn::Done)
    }

    /// The selected cards that still have per-card work, `Done` cards left out.
    pub fn open_cards(&self) -> impl Iterator<Item = &EngineCard> {
        self.cards
            .iter()
            .filter(|c| c.selected && c.column != BoardColumn::Done)
    }

    /// Whether every unit of `turn` passed its output check this round. A per-card turn
    /// needs cards, and leaves out the cards that go back or wait for the next round.
    #[must_use]
    pub fn turn_done(&self, turn: &PlannedTurn) -> bool {
        if turn.per_card() {
            let order = turn.step.order_index;
            self.has_cards()
                && self.open_cards().all(|c| {
                    self.succeeded(&turn.turn_id, Some(&c.id))
                        || self.sent_back(&c.id, order)
                        || self.deferred(c)
                })
        } else {
            self.succeeded(&turn.turn_id, None)
        }
    }
}

/// Folds one event into the state, refusing an event the state does not allow.
pub fn apply(mut state: SessionState, event: &EngineEvent) -> Result<SessionState, ApplyError> {
    match event {
        EngineEvent::CardAdded { card } => state.cards.push(card.clone()),
        EngineEvent::CardMoved { card_id, to } => {
            let card = state.cards.iter_mut().find(|c| &c.id == card_id);
            card.ok_or_else(|| ApplyError::UnknownCard(card_id.clone()))?
                .column = *to;
        }
        EngineEvent::RoundStarted { round } => {
            let expected = state.round.saturating_add(1);
            if *round != expected {
                return Err(ApplyError::OutOfOrderRound {
                    expected,
                    got: *round,
                });
            }
            state.round = *round;
        }
        EngineEvent::TurnStarted { key } => {
            let turn = state
                .turn(&key.turn_id)
                .ok_or_else(|| ApplyError::UnknownTurn(key.turn_id.clone()))?;
            let missing = state.missing_outputs(turn);
            if !missing.is_empty() {
                return Err(ApplyError::PrerequisitesMissing {
                    turn_id: key.turn_id.clone(),
                    missing,
                });
            }
            let slot = (key.turn_id.clone(), key.card_id.clone());
            if state
                .units
                .get(&slot)
                .is_some_and(|u| key.attempt <= u.attempt)
            {
                return Err(ApplyError::KeyReused(key.clone()));
            }
            let unit = Unit {
                attempt: key.attempt,
                round: state.round,
                checks: 0,
                phase: UnitPhase::Running,
            };
            state.units.insert(slot, unit);
        }
        EngineEvent::RunFinished { key } => {
            let unit = unit_mut(&mut state, key)?;
            match unit.phase {
                UnitPhase::Running | UnitPhase::Repairing { .. } => {
                    unit.phase = UnitPhase::AwaitingCheck;
                }
                UnitPhase::AwaitingCheck
                | UnitPhase::Succeeded
                | UnitPhase::Failed
                | UnitPhase::Retry => return Err(ApplyError::UnexpectedUnit(key.clone())),
            }
        }
        EngineEvent::OutputChecked { key, record } => {
            let unit = unit_mut(&mut state, key)?;
            if unit.phase != UnitPhase::AwaitingCheck {
                return Err(ApplyError::UnexpectedUnit(key.clone()));
            }
            unit.checks = unit.checks.saturating_add(1);
            unit.phase = match decide_repair(record) {
                RepairDecision::Accept => UnitPhase::Succeeded,
                RepairDecision::Retry { message } => UnitPhase::Repairing { message },
                RepairDecision::InvalidOutput { .. } => UnitPhase::Failed,
            };
        }
        EngineEvent::TurnCompleted { turn_id } => {
            let turn = state
                .turn(turn_id)
                .ok_or_else(|| ApplyError::UnknownTurn(turn_id.clone()))?;
            if !state.turn_done(turn) {
                return Err(ApplyError::OutputNotChecked(turn_id.clone()));
            }
            let output = turn.step.output_name.clone();
            state.completed.insert(turn_id.clone(), state.round);
            state.outputs.extend(output);
        }
        EngineEvent::TurnRetried { turn_id } => {
            let round = state.round;
            let failed = state.units.iter_mut().filter(|((t, _), u)| {
                t == turn_id && u.round == round && u.phase == UnitPhase::Failed
            });
            for (_, unit) in failed {
                unit.phase = UnitPhase::Retry;
            }
        }
        EngineEvent::VerdictGiven { key, approved } => {
            if unit_mut(&mut state, key)?.phase != UnitPhase::Succeeded {
                return Err(ApplyError::UnexpectedUnit(key.clone()));
            }
            state.verdicts.insert(key.clone(), *approved);
        }
    }
    Ok(state)
}

fn unit_mut<'a>(state: &'a mut SessionState, key: &UnitKey) -> Result<&'a mut Unit, ApplyError> {
    let round = state.round;
    state
        .units
        .get_mut(&(key.turn_id.clone(), key.card_id.clone()))
        .filter(|u| u.attempt == key.attempt && u.round == round)
        .ok_or_else(|| ApplyError::UnexpectedUnit(key.clone()))
}

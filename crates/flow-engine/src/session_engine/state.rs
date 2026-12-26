//! The session engine's state and [`apply`]: a pure fold of engine events over the ordered,
//! declarative turns of a flow. No clock and no I/O; the driver records what happened and
//! feeds it back here.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    BoardColumn, CardId, CardKind, FindingSeverity, FlowGraph, FlowTurnDef, FlowValue, GateKind,
    HarnessId, OutputFinding, OutputKind, OutputValidationRecord, QuotaStatus, RoundEnding, StepId,
    StepMode, StepSegment, TurnId,
    session_runtime::{GateDecision, GateId, OpenGate},
};

use super::{
    gates::{EngineGate, GateConflictError, apply_gate_decision},
    integration::{IntegrationEnd, all_settled, integration_due, integration_step},
    rounds::{RoundPlan, fold_round_end},
};
use crate::output_checks::{RepairDecision, decide_repair, verdict_approval};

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
    /// The run asked the person and ended: the unit waits for the answers, as long as they
    /// take. It is no work going on, so its card's place among the cards run at once is free.
    Asked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub attempt: NonZeroU32,
    /// The round the attempt ran in.
    pub round: u32,
    /// How many output checks this attempt has had.
    pub checks: u32,
    pub phase: UnitPhase,
    /// When the attempt started, relative to the others: a review covers the cards whose
    /// per-card work started before it.
    pub seq: u64,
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

    /// Whether the step holds each card at a review gate of its own: a per-card step that
    /// declares `gate: approve_card`.
    #[must_use]
    pub fn gates_cards(&self) -> bool {
        self.per_card()
            && (self.step.gate.as_ref()).is_some_and(|g| g.kind == GateKind::ApproveCard)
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
    /// What kind of card this is (`Work` by default).
    pub kind: CardKind,
    /// Waiting on the Backlog as an unaccepted chat draft until a person clicks Accept.
    pub chat_draft: bool,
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
    /// Every gate the session opened, oldest first.
    pub gates: Vec<EngineGate>,
    /// The user chose "Stop here" at a gate.
    pub stopped: bool,
    /// What the verdict of a reviewing attempt said: `true` approves.
    pub verdicts: BTreeMap<UnitKey, bool>,
    /// The cards a per-card step runs at once when it sets none, from the launch snapshot.
    pub default_max_parallel_cards: Option<NonZeroU32>,
    /// A `Completed` session went on again to fix a delivery conflict: nothing runs in the
    /// round it was given until its selection gate is decided again.
    pub reopened: Option<Reopened>,
    /// The cards a person returned to the Backlog in this round: the round goes on without
    /// them (none is started again in it) and a later round may take them up.
    pub returned: BTreeSet<CardId>,
    /// The turn of this flow's integration step (found by shape), when the flow has one.
    pub integration_turn: Option<TurnId>,
    /// Each round's Integration card, keyed by round number.
    pub integration_cards: BTreeMap<u32, CardId>,
    /// How each integration attempt ended, once its run finished and was classified.
    pub integration_ends: BTreeMap<UnitKey, IntegrationEnd>,
    /// How the session repeats its rounds (set by the driver after [`Self::new`]); `None` runs
    /// as a session always did. Read through [`Self::repeating`].
    pub repeat: Option<RoundPlan>,
    /// The round a `RoundEnded` ended: the rest of its steps are left out.
    pub ended_round: Option<u32>,
    /// The round after which the person asked the session to stop.
    pub stop_after: Option<u32>,
    /// Rounds in a row that ended `Failed`.
    pub failed_in_a_row: u32,
    /// The latest plan status of each CLI the session's runs use, when it is not healthy.
    pub quotas: BTreeMap<HarnessId, QuotaStatus>,
    /// What the session's billed runs cost so far (FTR-PRICING); plan runs are not in it.
    pub billed_usd: f64,
    /// The billed dollars after which the session starts no more work (`max_session_billed_usd`).
    pub max_billed_usd: Option<f64>,
}

/// The round a reopened session was given and the turn whose selection gate opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reopened {
    pub turn_id: TurnId,
    pub round: u32,
}

/// Something that happened, as the engine needs to know it.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    CardAdded {
        card: EngineCard,
    },
    /// A CLI's plan status changed (its runs said so, or a plan window did).
    QuotaChanged {
        harness_id: HarnessId,
        status: QuotaStatus,
    },
    /// A billed run of the session finished with this cost (frozen on its usage record).
    BilledCost {
        usd: f64,
    },
    /// A person accepted a chat draft card on the Board so it may now join the session's work.
    CardAccepted {
        card_id: CardId,
    },
    CardMoved {
        card_id: CardId,
        to: BoardColumn,
    },
    /// A person returned the card to the Backlog: its work of this round that had not passed
    /// was cut, and the round goes on without it.
    CardReturned {
        card_id: CardId,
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
    /// The run of an attempt (or its repair) asked the person and ended without output.
    QuestionsAsked {
        key: UnitKey,
    },
    /// No question of the unit's asking waits any more: it starts again as its next attempt.
    QuestionsAnswered {
        turn_id: TurnId,
        card_id: Option<CardId>,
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
    /// The driver opened a gate the engine asked for; its version is 1.
    GateOpened {
        gate: OpenGate,
    },
    /// The user (or an automatic rule) decided a gate, against its `version`.
    GateDecided {
        gate_id: GateId,
        version: NonZeroU32,
        decision: GateDecision,
    },
    /// A reviewing attempt that passed its output check gave this verdict.
    VerdictGiven {
        key: UnitKey,
        approved: bool,
    },
    /// Ties an existing Integration card to `round` (for live runs and log replay).
    IntegrationCardLinked {
        round: u32,
        card_id: CardId,
    },
    /// The integration unit's passing run was classified as `Clean`, `FixesToReview`, or
    /// `NotFixed`.
    IntegrationEnded {
        key: UnitKey,
        end: IntegrationEnd,
    },
    /// A round's Integration card was not fixed and became a selected `Backlog` `Regression`
    /// card for the next round.
    CardBecameRegression {
        card_id: CardId,
    },
    /// The round ended before its steps were done (a rule or a stop), or the driver logged how
    /// it ended: the rest of its steps are left out.
    RoundEnded {
        round: u32,
        ending: RoundEnding,
    },
    /// The person asked a session that repeats to stop once `round` is over.
    StopAsked {
        round: u32,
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
    UnknownGate(GateId),
    /// The decision does not fit the gate: stale, repeated or of the wrong kind.
    Gate(GateConflictError),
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
            gates: Vec::new(),
            stopped: false,
            verdicts: BTreeMap::new(),
            default_max_parallel_cards: None,
            reopened: None,
            returned: BTreeSet::new(),
            integration_turn: None,
            integration_cards: BTreeMap::new(),
            integration_ends: BTreeMap::new(),
            repeat: None,
            ended_round: None,
            stop_after: None,
            failed_in_a_row: 0,
            quotas: BTreeMap::new(),
            billed_usd: 0.0,
            max_billed_usd: None,
        }
    }

    /// Whether the billed runs reached the session's cost ceiling.
    #[must_use]
    pub fn over_cost_ceiling(&self) -> bool {
        self.max_billed_usd
            .is_some_and(|max| self.billed_usd >= max)
    }

    /// The plan of a session that repeats its rounds. A flow with a per-card step does not
    /// (its rounds go on while cards are left), whatever `repeat` holds.
    #[must_use]
    pub fn repeating(&self) -> Option<&RoundPlan> {
        (self.repeat.as_ref()).filter(|_| !self.turns.iter().any(PlannedTurn::per_card))
    }

    /// Marks the turn whose step id is `step_id` as this session's integration step (`None`
    /// clears it).
    pub fn set_integration_step(&mut self, step_id: Option<&StepId>) {
        self.integration_turn = step_id.and_then(|id| {
            self.turns
                .iter()
                .find(|t| &t.step.id == id)
                .map(|t| t.turn_id.clone())
        });
    }

    /// Finds the integration step by its shape in `graph` (`integration_step`) and marks its
    /// turn on this state.
    pub fn set_integration_from_graph(&mut self, graph: &FlowGraph) {
        let steps: Vec<FlowTurnDef> = self.turns.iter().map(|t| t.step.clone()).collect();
        let step_id = integration_step(graph, &steps).map(|s| s.step_id);
        self.set_integration_step(step_id.as_ref());
    }

    #[must_use]
    pub fn is_integration_turn(&self, turn: &PlannedTurn) -> bool {
        self.integration_turn.as_ref() == Some(&turn.turn_id)
    }

    /// The card linked as the current round's Integration card, if any.
    #[must_use]
    pub fn round_integration_card(&self) -> Option<&EngineCard> {
        let id = self.integration_cards.get(&self.round)?;
        self.cards.iter().find(|c| &c.id == id)
    }

    /// How the current round's latest attempt of `turn_id` ended, if classified.
    #[must_use]
    pub fn integration_end_for(&self, turn_id: &TurnId) -> Option<&IntegrationEnd> {
        let unit = self.current_unit(turn_id, None)?;
        let key = UnitKey {
            turn_id: turn_id.clone(),
            card_id: None,
            attempt: unit.attempt,
        };
        self.integration_ends.get(&key)
    }

    /// The current round's Integration card when the integration step approved it (ended
    /// `Clean` or its fixes gate was approved) and it is not `Done` yet.
    #[must_use]
    pub fn integration_card_to_done(&self) -> Option<CardId> {
        let turn_id = self.integration_turn.as_ref()?;
        if self.completed_this_round(turn_id) || !self.succeeded(turn_id, None) {
            return None;
        }
        let card = self.round_integration_card()?;
        if card.kind != CardKind::Integration || card.column == BoardColumn::Done {
            return None;
        }
        let ready = match self.integration_end_for(turn_id) {
            Some(IntegrationEnd::Clean) => true,
            Some(IntegrationEnd::FixesToReview) => {
                self.card_gate(turn_id, &card.id).map(|g| &g.decision)
                    == Some(&Some(GateDecision::Approve))
            }
            Some(IntegrationEnd::NotFixed { .. }) | None => false,
        };
        ready.then(|| card.id.clone())
    }

    #[must_use]
    pub fn turn(&self, turn_id: &TurnId) -> Option<&PlannedTurn> {
        self.turns.iter().find(|t| &t.turn_id == turn_id)
    }

    /// Whether the turn completed this round. A Cards (planning) step that completed once
    /// stays completed: later rounds work on its cards and do not plan them again. So does a
    /// step marked `Before`: it runs once, ahead of the first round's cards. A per-card
    /// turn with a unit to run again this round (a card sent back at its gate), or one whose
    /// rework waits for answers, is open again, unless [`Self::turn_done`] leaves that card out:
    /// not open (Done, returned to the Backlog, deferred) or sent back by an earlier step to the
    /// next round. It will not run this round.
    /// In a session that repeats every step runs again in each round, a Cards step included.
    #[must_use]
    pub fn is_completed(&self, turn: &PlannedTurn) -> bool {
        let once = turn.step.output_kind == Some(OutputKind::Cards)
            || turn.step.effective_segment() == StepSegment::Before;
        let once = once && self.repeating().is_none();
        let reopened = turn.per_card()
            && (self.units.iter()).any(|((t, c), u)| {
                t == &turn.turn_id
                    && u.round == self.round
                    && matches!(u.phase, UnitPhase::Retry | UnitPhase::Asked)
                    && (self.open_cards()).any(|o| {
                        c.as_ref() == Some(&o.id)
                            && !self.deferred(o)
                            && !self.sent_back(&o.id, turn.step.order_index)
                    })
            });
        !reopened
            && self
                .completed
                .get(&turn.turn_id)
                .is_some_and(|r| *r == self.round || once)
    }

    /// Whether the turn's completion is already recorded this round: completing it again
    /// changes nothing (the driver counts it as no progress), also while a unit reopens it.
    #[must_use]
    pub fn completed_this_round(&self, turn_id: &TurnId) -> bool {
        self.completed.get(turn_id) == Some(&self.round)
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

    /// Whether the turn approved the unit. On a step that holds each card at a gate of its
    /// own: its unit succeeded and the card's latest gate this round approved it, whatever its
    /// checks said. Elsewhere: [`Self::checks_passed`].
    #[must_use]
    pub fn approved(&self, turn: &PlannedTurn, card_id: Option<&CardId>) -> bool {
        match card_id.filter(|_| turn.gates_cards()) {
            Some(card) => {
                let decision = self.card_gate(&turn.turn_id, card).map(|g| &g.decision);
                self.succeeded(&turn.turn_id, Some(card))
                    && decision == Some(&Some(GateDecision::Approve))
            }
            None => self.checks_passed(turn, card_id),
        }
    }

    /// The latest review gate of this round on `card_id` at `turn_id`.
    #[must_use]
    pub fn card_gate(&self, turn_id: &TurnId, card_id: &CardId) -> Option<&EngineGate> {
        self.gates.iter().rev().find(|g| {
            g.round == self.round
                && g.gate.kind == GateKind::ApproveCard
                && g.gate.turn_id.as_ref() == Some(turn_id)
                && g.gate.card_id.as_ref() == Some(card_id)
        })
    }

    /// Whether a per-card step after `turn` holds each card at a gate: a card `turn` passed
    /// without approving goes on to wait there instead of waiting for the next round.
    #[must_use]
    pub fn gate_after(&self, turn: &PlannedTurn) -> bool {
        (self.turns.iter()).any(|t| t.gates_cards() && t.step.order_index > turn.step.order_index)
    }

    /// Whether the unit passed and, for a reviewing turn, its verdict approved it. Passing
    /// the output check alone is no approval. A per-card unit of a turn that hands in no
    /// verdict is approved unless a verdict on it rejected (its loop ended not passed).
    #[must_use]
    pub fn checks_passed(&self, turn: &PlannedTurn, card_id: Option<&CardId>) -> bool {
        self.current_unit(&turn.turn_id, card_id).is_some_and(|u| {
            let key = UnitKey {
                turn_id: turn.turn_id.clone(),
                card_id: card_id.cloned(),
                attempt: u.attempt,
            };
            let verdict = self.verdicts.get(&key).copied();
            let rejected = card_id.is_some() && verdict == Some(false);
            u.phase == UnitPhase::Succeeded
                && if turn.reviews() {
                    verdict == Some(true)
                } else {
                    !rejected
                }
        })
    }

    /// The steps that run once over all cards after the first per-card step and review them
    /// (excluding the flow's integration step, which has its own rules). A step marked before
    /// or after the rounds is none: its verdict is a plain value.
    pub fn whole_reviews(&self) -> impl Iterator<Item = &PlannedTurn> {
        let first = self.turns.iter().position(PlannedTurn::per_card);
        let after = first.map_or(self.turns.len(), |p| p.saturating_add(1));
        let later = self.turns.iter().skip(after);
        later.filter(|t| {
            !t.per_card()
                && t.reviews()
                && !self.is_integration_turn(t)
                && t.step.effective_segment() == StepSegment::Main
        })
    }

    #[must_use]
    pub fn is_whole_review(&self, turn: &PlannedTurn) -> bool {
        self.whole_reviews().any(|t| t.turn_id == turn.turn_id)
    }

    /// The per-card steps that run in an unbroken line from the first one.
    #[must_use]
    pub fn card_line(&self) -> Vec<&PlannedTurn> {
        let line = self.turns.iter().skip_while(|t| !t.per_card());
        line.take_while(|t| t.per_card()).collect()
    }

    /// Whether every per-card step approved the card this round. A step with a card gate after
    /// it counts once the card's unit there succeeded: the later gate's approval decides.
    #[must_use]
    pub fn passed(&self, card_id: &CardId) -> bool {
        let mut per_card = self.turns.iter().filter(|t| t.per_card()).peekable();
        per_card.peek().is_some()
            && per_card.all(|t| {
                self.approved(t, Some(card_id))
                    || (self.gate_after(t) && self.succeeded(&t.turn_id, Some(card_id)))
            })
    }

    /// Whether the current attempt of the whole review `review` looks at the card: the card
    /// passed its per-card steps before that attempt started.
    #[must_use]
    pub fn covered(&self, review: &PlannedTurn, card_id: &CardId) -> bool {
        let per_card = self.turns.iter().filter(|t| t.per_card());
        let last = per_card
            .filter_map(|t| self.current_unit(&t.turn_id, Some(card_id)))
            .map(|u| u.seq)
            .max();
        let started = self.current_unit(&review.turn_id, None).map(|u| u.seq);
        self.passed(card_id) && started > last
    }

    /// Whether every step that covers the card approved it this round: it may go to `Done`.
    #[must_use]
    pub fn card_approved(&self, card_id: &CardId) -> bool {
        self.passed(card_id)
            && self
                .whole_reviews()
                .all(|t| self.approved(t, None) && self.covered(t, card_id))
    }

    /// Whether the turn's verdict this round rejected: a whole review that rejects ends the
    /// round and sends the cards it covers back.
    #[must_use]
    pub fn rejected(&self, turn: &PlannedTurn) -> bool {
        self.succeeded(&turn.turn_id, None) && !self.approved(turn, None)
    }

    /// The cards a whole review that approved still waits for before it completes: those in
    /// the per-card line, about to start it, or passed it since the review's attempt started.
    /// A Blocked card is awaited by no step.
    #[must_use]
    pub fn awaited_by_review(&self, review: &PlannedTurn) -> Vec<&EngineCard> {
        let line = self.card_line();
        let first = line.first().map(|t| &t.turn_id);
        self.open_cards()
            .filter(|c| !self.blocked_out(c))
            .filter(|c| {
                let ran = first.and_then(|t| self.current_unit(t, Some(&c.id)));
                let ready = c.depends_on_codes.iter().all(|code| self.code_done(code));
                match ran {
                    None => ready,
                    Some(_) => !self.sent_back(&c.id, u32::MAX) && !self.covered(review, &c.id),
                }
            })
            .collect()
    }

    /// Whether a per-card step before `turn` passed the card this round without approving it:
    /// the card goes back and waits for the next round. A card that waits at a card gate, or
    /// goes on to one, is not sent back.
    #[must_use]
    pub fn sent_back(&self, card_id: &CardId, before: u32) -> bool {
        let earlier = self.turns.iter().filter(|t| {
            t.per_card() && t.step.order_index < before && !t.gates_cards() && !self.gate_after(t)
        });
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
            && !card.chat_draft
            && !self.returned.contains(&card.id)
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

    /// Whether `card` is an unaccepted chat draft itself or transitively waits on a non-Done
    /// unaccepted chat draft card on the board.
    #[must_use]
    pub fn waits_on_chat_draft(&self, card: &EngineCard) -> bool {
        if card.chat_draft {
            return true;
        }
        let mut seen = BTreeSet::new();
        let mut stack: Vec<&str> = card.depends_on_codes.iter().map(String::as_str).collect();
        while let Some(code) = stack.pop() {
            if self.code_done(code) || !seen.insert(code) {
                continue;
            }
            for dep in self.cards.iter().filter(|d| d.code == code) {
                if dep.chat_draft {
                    return true;
                }
                stack.extend(dep.depends_on_codes.iter().map(String::as_str));
            }
        }
        false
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

    /// The selected cards to move to Blocked, each with the code of the prerequisite it waits
    /// for, in card order: a card not Done, not Blocked and not returned whose prerequisite can
    /// no longer finish this round. That is a prerequisite not Done whose every card on the board
    /// is [`Self::blocked_out`] (not one whose merge only waits), was returned to the Backlog
    /// this round or is named here (each card waiting on a named card, in turn), or a code no
    /// card on the board has any more (deleted).
    #[must_use]
    pub fn prerequisites_lost(&self) -> Vec<(CardId, String)> {
        let mut named: Vec<(CardId, String)> = Vec::new();
        loop {
            let is_named = |id: &CardId| named.iter().any(|(n, _)| n == id);
            let lost = |code: &String| {
                let blocked = |d: &EngineCard| self.blocked_out(d) && !self.card_approved(&d.id);
                let mut holders = self.cards.iter().filter(|d| &d.code == code);
                !self.code_done(code)
                    && holders
                        .all(|d| blocked(d) || self.returned.contains(&d.id) || is_named(&d.id))
            };
            let waiting = self
                .open_cards()
                .filter(|c| c.column != BoardColumn::Blocked);
            let more: Vec<_> = (waiting.filter(|c| !is_named(&c.id)))
                .filter_map(|c| Some((c.id.clone(), c.depends_on_codes.iter().find(|d| lost(d))?)))
                .map(|(id, code)| (id, code.clone()))
                .collect();
            if more.is_empty() {
                break;
            }
            named.extend(more);
        }
        let at = |id: &CardId| self.cards.iter().position(|c| &c.id == id);
        named.sort_by_key(|(id, _)| at(id));
        named
    }

    /// Whether the card is Blocked and none of its units is asked to run again this round (a
    /// person's retry, a send back at a review node): it holds no step and is left for no
    /// round; it waits for the person, who takes it up again by returning it to the Backlog.
    #[must_use]
    pub fn blocked_out(&self, card: &EngineCard) -> bool {
        card.column == BoardColumn::Blocked
            && !(self.units.iter()).any(|((_, c), u)| {
                c.as_ref() == Some(&card.id) && u.round == self.round && u.phase == UnitPhase::Retry
            })
    }

    /// Whether the user picked any card for the per-card steps.
    #[must_use]
    pub fn has_cards(&self) -> bool {
        self.cards
            .iter()
            .any(|c| c.selected && !c.chat_draft && c.kind != CardKind::Integration)
    }

    /// Whether a card with this code is on the board and `Done`.
    #[must_use]
    pub fn code_done(&self, code: &str) -> bool {
        self.cards
            .iter()
            .any(|c| c.code == code && c.column == BoardColumn::Done)
    }

    /// The selected cards that still have per-card work, `Done` cards, `Integration` cards,
    /// unaccepted chat drafts and the cards returned to the Backlog this round left out.
    pub fn open_cards(&self) -> impl Iterator<Item = &EngineCard> {
        self.cards.iter().filter(|c| {
            c.selected
                && !c.chat_draft
                && c.kind != CardKind::Integration
                && c.column != BoardColumn::Done
                && !self.returned.contains(&c.id)
        })
    }

    /// Whether every unit of `turn` passed its output check this round. A per-card turn
    /// needs cards, and leaves out the cards that go back or wait for the next round.
    #[must_use]
    /// A select-cards gate of this round was decided with no card chosen.
    fn selected_nothing(&self) -> bool {
        self.gates.iter().any(|g| {
            g.round == self.round
                && matches!(&g.decision, Some(GateDecision::Select { item_ids }) if item_ids.is_empty())
        })
    }

    fn integration_turn_done(&self, turn: &PlannedTurn) -> bool {
        let Some(unit) = self.current_unit(&turn.turn_id, None) else {
            return all_settled(self) && integration_due(self).is_none();
        };
        if unit.phase != UnitPhase::Succeeded {
            return false;
        }
        let card = self.round_integration_card();
        match self.integration_end_for(&turn.turn_id) {
            Some(IntegrationEnd::NotFixed { .. }) => true,
            Some(IntegrationEnd::FixesToReview) => match card {
                Some(c) => {
                    c.column == BoardColumn::Done
                        && self.card_gate(&turn.turn_id, &c.id).map(|g| &g.decision)
                            == Some(&Some(GateDecision::Approve))
                }
                None => true,
            },
            Some(IntegrationEnd::Clean) => card.is_none_or(|c| c.column == BoardColumn::Done),
            None => false,
        }
    }

    pub fn turn_done(&self, turn: &PlannedTurn) -> bool {
        if self.is_integration_turn(turn) {
            self.integration_turn_done(turn)
        } else if self.is_whole_review(turn) {
            self.approved(turn, None)
                && !self.open_cards().any(|c| self.card_approved(&c.id))
                && self.awaited_by_review(turn).is_empty()
        } else if turn.per_card() {
            let order = turn.step.order_index;
            // With no cards it is done only when a selection this round chose none.
            if !self.has_cards() {
                return self.selected_nothing();
            }
            // A step that holds each card at a gate is done with a card once it approved it. A
            // card Blocked for good (its unit failed, its prerequisite can no longer finish, and
            // nothing of it runs again this round) holds no step: it waits for the person.
            self.open_cards().all(|c| {
                (if turn.gates_cards() {
                    self.approved(turn, Some(&c.id))
                } else {
                    self.succeeded(&turn.turn_id, Some(&c.id))
                }) || self.blocked_out(c)
                    || self.sent_back(&c.id, order)
                    || (self.deferred(c) && !self.waits_on_chat_draft(c))
            })
        } else {
            self.succeeded(&turn.turn_id, None)
        }
    }
}

/// Folds one event into the state, refusing an event the state does not allow.
pub fn apply(mut state: SessionState, event: &EngineEvent) -> Result<SessionState, ApplyError> {
    match event {
        EngineEvent::CardAdded { card } => {
            // A selection keeps exactly the cards chosen: a card added after it is not in it.
            let chosen = state.gates.iter().rev().find_map(|g| {
                if let Some(GateDecision::Select { item_ids }) = &g.decision {
                    Some(item_ids)
                } else {
                    None
                }
            });
            let mut card = card.clone();
            if card.chat_draft {
                card.selected = false;
            } else {
                match card.kind {
                    CardKind::Integration => {
                        card.selected = false;
                        if state.round > 0 {
                            state.integration_cards.insert(state.round, card.id.clone());
                        }
                    }
                    CardKind::FollowUp => {
                        // A FollowUp card is never selected by a round on its own; only an explicit
                        // selection decision that names it selects it.
                        card.selected = chosen.is_some_and(|ids| ids.contains(&card.id.0));
                    }
                    CardKind::Work | CardKind::Regression | CardKind::ConflictFix => {
                        card.selected &= chosen.is_none_or(|ids| ids.contains(&card.id.0));
                    }
                }
            }
            state.cards.push(card);
        }
        EngineEvent::CardAccepted { card_id } => {
            let chosen = state.gates.iter().rev().find_map(|g| {
                if let Some(GateDecision::Select { item_ids }) = &g.decision {
                    Some(item_ids)
                } else {
                    None
                }
            });
            let card = state
                .cards
                .iter_mut()
                .find(|c| &c.id == card_id)
                .ok_or_else(|| ApplyError::UnknownCard(card_id.clone()))?;
            if card.chat_draft {
                card.chat_draft = false;
                card.selected = match card.kind {
                    CardKind::Integration => false,
                    CardKind::FollowUp => chosen.is_some_and(|ids| ids.contains(&card.id.0)),
                    CardKind::Work | CardKind::Regression | CardKind::ConflictFix => {
                        chosen.is_none_or(|ids| ids.contains(&card.id.0))
                    }
                };
            }
        }
        EngineEvent::CardMoved { card_id, to } => {
            let card = state.cards.iter_mut().find(|c| &c.id == card_id);
            card.ok_or_else(|| ApplyError::UnknownCard(card_id.clone()))?
                .column = *to;
        }
        EngineEvent::CardReturned { card_id } => {
            let card = state.cards.iter_mut().find(|c| &c.id == card_id);
            card.ok_or_else(|| ApplyError::UnknownCard(card_id.clone()))?
                .column = BoardColumn::Backlog;
            // Its attempts of this round no longer count in it, as attempts of an earlier round
            // (the unfinished ones failed): none is retried, checked or waited for, and a later
            // round starts the next attempt.
            let round = state.round;
            let cut = (state.units.iter_mut())
                .filter(|((_, c), u)| c.as_ref() == Some(card_id) && u.round == round);
            for (_, unit) in cut {
                if unit.phase != UnitPhase::Succeeded {
                    unit.phase = UnitPhase::Failed;
                }
                unit.round = 0;
            }
            state.returned.insert(card_id.clone());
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
            state.returned.clear();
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
            let last = state.units.values().map(|u| u.seq).max();
            let unit = Unit {
                attempt: key.attempt,
                round: state.round,
                checks: 0,
                phase: UnitPhase::Running,
                seq: last.map_or(0, |s| s.saturating_add(1)),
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
                | UnitPhase::Retry
                | UnitPhase::Asked => return Err(ApplyError::UnexpectedUnit(key.clone())),
            }
        }
        EngineEvent::QuestionsAsked { key } => {
            let unit = unit_mut(&mut state, key)?;
            if !matches!(unit.phase, UnitPhase::Running | UnitPhase::Repairing { .. }) {
                return Err(ApplyError::UnexpectedUnit(key.clone()));
            }
            unit.phase = UnitPhase::Asked;
        }
        EngineEvent::QuestionsAnswered { turn_id, card_id } => {
            let round = state.round;
            let unit = (state.units.get_mut(&(turn_id.clone(), card_id.clone())))
                .filter(|u| u.round == round);
            match unit {
                Some(unit) if unit.phase == UnitPhase::Asked => unit.phase = UnitPhase::Retry,
                other => {
                    return Err(ApplyError::UnexpectedUnit(UnitKey {
                        turn_id: turn_id.clone(),
                        card_id: card_id.clone(),
                        attempt: other.map_or(NonZeroU32::MIN, |u| u.attempt),
                    }));
                }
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
        EngineEvent::GateOpened { gate } => {
            if let Some(turn_id) = &gate.turn_id {
                state
                    .turn(turn_id)
                    .ok_or_else(|| ApplyError::UnknownTurn(turn_id.clone()))?;
            }
            let round = state.round;
            state.gates.push(EngineGate {
                gate: gate.clone(),
                round,
                decision: None,
            });
        }
        EngineEvent::GateDecided {
            gate_id,
            version,
            decision,
        } => {
            apply_gate_decision(&mut state, gate_id, *version, decision)?;
            match decision {
                GateDecision::Select { .. } => {
                    for card in &mut state.cards {
                        if card.kind == CardKind::Integration || card.chat_draft {
                            card.selected = false;
                        }
                    }
                }
                GateDecision::SendBack { .. } => {
                    let is_int = state.gates.iter().any(|g| {
                        &g.gate.gate_id == gate_id
                            && g.gate.turn_id.is_some()
                            && g.gate.turn_id == state.integration_turn
                    });
                    if is_int
                        && let Some(turn_id) = state.integration_turn.clone()
                        && let Some(unit) = state.units.get_mut(&(turn_id, None))
                        && unit.round == state.round
                        && unit.phase == UnitPhase::Succeeded
                    {
                        unit.phase = UnitPhase::Retry;
                    }
                }
                GateDecision::Approve | GateDecision::Stop => {}
            }
        }
        EngineEvent::VerdictGiven { key, approved } => {
            if unit_mut(&mut state, key)?.phase != UnitPhase::Succeeded {
                return Err(ApplyError::UnexpectedUnit(key.clone()));
            }
            state.verdicts.insert(key.clone(), *approved);
        }
        EngineEvent::IntegrationCardLinked { round, card_id } => {
            if !state.cards.iter().any(|c| &c.id == card_id) {
                return Err(ApplyError::UnknownCard(card_id.clone()));
            }
            state.integration_cards.insert(*round, card_id.clone());
        }
        EngineEvent::IntegrationEnded { key, end } => {
            if unit_mut(&mut state, key)?.phase != UnitPhase::Succeeded {
                return Err(ApplyError::UnexpectedUnit(key.clone()));
            }
            state.integration_ends.insert(key.clone(), end.clone());
            if matches!(end, IntegrationEnd::NotFixed { .. })
                && let Some(card_id) = state.integration_cards.get(&state.round).cloned()
                && let Some(card) = state.cards.iter_mut().find(|c| c.id == card_id)
                && card.kind == CardKind::Integration
            {
                card.kind = CardKind::Regression;
                card.column = BoardColumn::Backlog;
                card.selected = true;
            }
        }
        EngineEvent::CardBecameRegression { card_id } => {
            let card = state
                .cards
                .iter_mut()
                .find(|c| &c.id == card_id)
                .ok_or_else(|| ApplyError::UnknownCard(card_id.clone()))?;
            card.kind = CardKind::Regression;
            card.column = BoardColumn::Backlog;
            card.selected = true;
        }
        EngineEvent::RoundEnded { round, ending } => {
            if *round != state.round {
                return Err(ApplyError::OutOfOrderRound {
                    expected: state.round,
                    got: *round,
                });
            }
            let (ended, failed) = (&mut state.ended_round, &mut state.failed_in_a_row);
            fold_round_end(ended, failed, *round, *ending);
        }
        EngineEvent::StopAsked { round } => state.stop_after = Some(*round),
        EngineEvent::QuotaChanged { harness_id, status } => {
            if *status == QuotaStatus::Healthy {
                state.quotas.remove(harness_id);
            } else {
                state.quotas.insert(harness_id.clone(), status.clone());
            }
        }
        EngineEvent::BilledCost { usd } => {
            if usd.is_finite() && *usd > 0.0 {
                state.billed_usd += usd;
            }
        }
    }
    Ok(state)
}

/// What a reviewing step's passing output says: an unreadable verdict is an output-check
/// finding (the agent gets its one repair), never a rejection.
pub fn read_verdict(value: Option<&FlowValue>) -> Result<bool, OutputFinding> {
    value
        .and_then(verdict_approval)
        .ok_or_else(|| OutputFinding {
            severity: FindingSeverity::Error,
            message: "The verdict could not be read: answer approved or rejected first.".to_owned(),
            path: None,
        })
}

fn unit_mut<'a>(state: &'a mut SessionState, key: &UnitKey) -> Result<&'a mut Unit, ApplyError> {
    let round = state.round;
    state
        .units
        .get_mut(&(key.turn_id.clone(), key.card_id.clone()))
        .filter(|u| u.attempt == key.attempt && u.round == round)
        .ok_or_else(|| ApplyError::UnexpectedUnit(key.clone()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::decide::{
        EngineCommand, HoldReason, decide,
        tests::{Res, card, key, pass, run, turn},
    };
    use super::*;

    fn starts(s: &SessionState) -> Vec<UnitKey> {
        let commands = decide(s).into_iter();
        let start = |c| {
            if let EngineCommand::StartTurn { key, .. } = c {
                Some(key)
            } else {
                None
            }
        };
        commands.filter_map(start).collect()
    }

    /// A rejecting verdict on a per-card unit of a step that hands in no verdict (its loop
    /// ended not passed) is no approval: the card is sent back and never moved to Done. An
    /// approving verdict, or none, approves it as a passing output check does.
    #[test]
    fn a_rejecting_verdict_on_a_code_card_is_no_approval() -> Res<()> {
        let code = json!({"step_mode": "per_card_loop", "output_kind": "Code"});
        for verdict in [Some(false), Some(true), None] {
            let rounds = NonZeroU32::MIN;
            let s = SessionState::new(vec![turn("build", 1, code.clone())?], rounds);
            let s = run(s, &[card("A", &[]), EngineEvent::RoundStarted { round: 1 }])?;
            let k = key("build", Some("A"), 1)?;
            let mut s = pass(s, &k)?;
            if let Some(approved) = verdict {
                s = run(
                    s,
                    &[EngineEvent::VerdictGiven {
                        key: k.clone(),
                        approved,
                    }],
                )?;
            }
            let card_id = k.card_id.clone().ok_or("A")?;
            let to_done = EngineCommand::MoveCard {
                card_id: card_id.clone(),
                to: BoardColumn::Done,
            };
            let approves = verdict != Some(false);
            assert_eq!(s.sent_back(&card_id, u32::MAX), !approves, "{verdict:?}");
            assert_eq!(decide(&s).contains(&to_done), approves, "{verdict:?}");
        }
        Ok(())
    }

    /// A step marked before stays completed, as a Cards step does: round 2 goes on with the
    /// cards. Unmarked or marked main, the step runs again in round 2.
    #[test]
    fn a_before_step_completed_in_round_one_is_not_handed_out_in_round_two() -> Res<()> {
        for (segment, again) in [(Some("before"), false), (Some("main"), true), (None, true)] {
            let plan = vec![
                turn("research", 1, json!({ "segment": segment }))?,
                turn("build", 2, json!({ "step_mode": "per_card_loop" }))?,
            ];
            let s = SessionState::new(plan, NonZeroU32::new(2).ok_or("rounds")?);
            let s = run(s, &[card("A", &[]), EngineEvent::RoundStarted { round: 1 }])?;
            let s = pass(s, &key("research", None, 1)?)?;
            let research = TurnId::new("trn_research");
            let done = EngineEvent::TurnCompleted {
                turn_id: research.clone(),
            };
            let s = run(s, &[done, EngineEvent::RoundStarted { round: 2 }])?;
            let turns: Vec<_> = starts(&s).into_iter().map(|k| k.turn_id).collect();
            let want = if again {
                research
            } else {
                TurnId::new("trn_build")
            };
            assert_eq!(turns, [want], "{segment:?}");
        }
        Ok(())
    }

    /// A Verdict step marked after the rounds is no whole review: a rejection completes it as
    /// any value would and the round does not end. Unmarked, the rejection ends the round.
    #[test]
    fn an_after_step_that_rejects_does_not_end_the_round() -> Res<()> {
        for (segment, after) in [(Some("after"), true), (None, false)] {
            let plan = vec![
                turn("build", 1, json!({ "step_mode": "per_card_loop" }))?,
                turn(
                    "qa",
                    2,
                    json!({ "output_kind": "Verdict", "segment": segment }),
                )?,
            ];
            let s = SessionState::new(plan, NonZeroU32::new(2).ok_or("rounds")?);
            let s = run(s, &[card("A", &[]), EngineEvent::RoundStarted { round: 1 }])?;
            let mut s = pass(s, &key("build", Some("A"), 1)?)?;
            for command in decide(&s) {
                if let EngineCommand::MoveCard { card_id, to } = command {
                    s = run(s, &[EngineEvent::CardMoved { card_id, to }])?;
                }
            }
            let build = TurnId::new("trn_build");
            let s = run(s, &[EngineEvent::TurnCompleted { turn_id: build }])?;
            let qa = key("qa", None, 1)?;
            let reject = EngineEvent::VerdictGiven {
                key: qa.clone(),
                approved: false,
            };
            let s = run(pass(s, &qa)?, &[reject])?;
            assert_eq!(
                s.whole_reviews().count(),
                usize::from(!after),
                "{segment:?}"
            );
            let want = if after {
                EngineCommand::CompleteTurn {
                    turn_id: qa.turn_id,
                }
            } else {
                EngineCommand::StartRound { round: 2 }
            };
            assert_eq!(decide(&s), [want], "{segment:?}");
        }
        Ok(())
    }

    /// A card returned while its unit runs leaves the round: its place goes to the next card,
    /// it is never started, checked or waited for again in the round, the step completes
    /// without it, and the next round starts its next attempt.
    #[test]
    fn a_returned_card_leaves_the_round_and_a_later_round_takes_it_up() -> Res<()> {
        let one_at_a_time = json!({"step_mode": "per_card_loop", "max_parallel_cards": 1});
        let build = turn("build", 1, one_at_a_time)?;
        let rounds = NonZeroU32::new(2).ok_or("two rounds")?;
        let started = [
            card("A", &[]),
            card("B", &[]),
            EngineEvent::RoundStarted { round: 1 },
        ];
        let s = run(SessionState::new(vec![build], rounds), &started)?;
        let (a, b) = (key("build", Some("A"), 1)?, key("build", Some("B"), 1)?);
        let s = run(s, &[EngineEvent::TurnStarted { key: a.clone() }])?;
        assert!(starts(&s).is_empty(), "one card at a time");
        let a_id = a.card_id.clone().ok_or("A")?;
        let s = run(
            s,
            &[EngineEvent::CardReturned {
                card_id: a_id.clone(),
            }],
        )?;
        let a_card = s.cards.iter().find(|c| c.id == a_id).ok_or("A")?;
        assert_eq!(
            (a_card.column, a_card.selected),
            (BoardColumn::Backlog, true)
        );
        assert_eq!(
            starts(&s),
            std::slice::from_ref(&b),
            "B takes A's place; A is not started again"
        );
        let late = apply(s.clone(), &EngineEvent::RunFinished { key: a.clone() });
        assert_eq!(late, Err(ApplyError::UnexpectedUnit(a.clone())));
        let s = pass(s, &b)?;
        let b_id = b.card_id.clone().ok_or("B")?;
        let done = EngineCommand::MoveCard {
            card_id: b_id.clone(),
            to: BoardColumn::Done,
        };
        let complete = EngineCommand::CompleteTurn {
            turn_id: b.turn_id.clone(),
        };
        assert_eq!(decide(&s), [done, complete]);
        let s = run(
            s,
            &[
                EngineEvent::CardMoved {
                    card_id: b_id,
                    to: BoardColumn::Done,
                },
                EngineEvent::TurnCompleted {
                    turn_id: b.turn_id.clone(),
                },
                EngineEvent::RoundStarted { round: 2 },
            ],
        )?;
        assert!(s.returned.is_empty());
        assert_eq!(starts(&s), [key("build", Some("A"), 2)?]);
        Ok(())
    }

    /// The rule names each chosen card whose prerequisite can no longer finish (Blocked,
    /// returned, deleted) and each card waiting on it in turn, with the code it waits for; a
    /// prerequisite still to do, Done or Blocked only for its merge names none. `decide` asks
    /// for each named card's move to Blocked.
    #[test]
    fn a_chosen_card_whose_prerequisite_can_no_longer_finish_is_blocked() -> Res<()> {
        let moved = |code: &str, to| EngineEvent::CardMoved {
            card_id: CardId::new(format!("crd_{code}")),
            to,
        };
        let returned = EngineEvent::CardReturned {
            card_id: CardId::new("crd_P"),
        };
        let chain = vec![("A", "P"), ("B", "A")];
        // (the prerequisite P on the board, what happens to it, the cards named)
        for (on_board, events, merged, want) in [
            (
                true,
                vec![moved("P", BoardColumn::Blocked)],
                false,
                chain.clone(),
            ),
            (true, vec![returned], false, chain.clone()),
            (false, vec![], false, chain.clone()),
            (true, vec![], false, vec![]),
            (true, vec![moved("P", BoardColumn::Done)], false, vec![]),
            (true, vec![moved("P", BoardColumn::Blocked)], true, vec![]),
            (
                true,
                vec![moved("A", BoardColumn::Blocked)],
                false,
                vec![("B", "A")],
            ),
        ] {
            let build = turn("build", 1, json!({"step_mode": "per_card_loop"}))?;
            let mut cards = vec![card("A", &["P"]), card("B", &["A"]), card("C", &[])];
            if on_board {
                cards.insert(0, card("P", &[]));
            }
            cards.push(EngineEvent::RoundStarted { round: 1 });
            let s = run(SessionState::new(vec![build], NonZeroU32::MIN), &cards)?;
            let s = if merged {
                pass(s, &key("build", Some("P"), 1)?)?
            } else {
                s
            };
            let s = run(s, &events)?;
            let got: Vec<(String, String)> = (s.prerequisites_lost().into_iter())
                .map(|(id, code)| (id.0, code))
                .collect();
            let want: Vec<(String, String)> = (want.iter())
                .map(|(c, p)| (format!("crd_{c}"), (*p).to_owned()))
                .collect();
            assert_eq!(got, want, "{on_board} {events:?} {merged}");
            let blocks = decide(&s).into_iter().filter_map(|c| {
                let EngineCommand::MoveCard {
                    card_id,
                    to: BoardColumn::Blocked,
                } = c
                else {
                    return None;
                };
                Some(card_id.0)
            });
            let named: Vec<String> = want.into_iter().map(|(id, _)| id).collect();
            assert_eq!(blocks.collect::<Vec<_>>(), named);
        }
        Ok(())
    }

    /// A card waiting on a returned card cannot run this round: it is Blocked with its
    /// prerequisite named (WORK-06) and the per-card steps complete without both (nothing stalls
    /// on the returned card), every attempt of the returned card leaves the round, and the next
    /// round takes the returned card up again while the Blocked one waits for the person: once
    /// nothing else is left the session waits naming it, and after the person returns it the
    /// following round builds it.
    #[test]
    fn a_card_waiting_on_a_returned_card_is_blocked_and_the_round_goes_on() -> Res<()> {
        let per_card = json!({"step_mode": "per_card_loop"});
        let turns = vec![
            turn("build", 1, per_card.clone())?,
            turn("check", 2, per_card)?,
        ];
        let rounds = NonZeroU32::new(3).ok_or("three rounds")?;
        let started = [
            card("A", &[]),
            card("B", &["A"]),
            EngineEvent::RoundStarted { round: 1 },
        ];
        let s = run(SessionState::new(turns, rounds), &started)?;
        let (build_a, check_a) = (key("build", Some("A"), 1)?, key("check", Some("A"), 1)?);
        let s = pass(s, &build_a)?;
        let s = run(
            s,
            &[EngineEvent::TurnStarted {
                key: check_a.clone(),
            }],
        )?;
        let a_id = build_a.card_id.clone().ok_or("A")?;
        let s = run(
            s,
            &[EngineEvent::CardReturned {
                card_id: a_id.clone(),
            }],
        )?;
        let in_round = |t: &UnitKey| s.current_unit(&t.turn_id, Some(&a_id)).is_some();
        assert!(
            !in_round(&build_a) && !in_round(&check_a),
            "no attempt of A is left in it"
        );
        let complete = |t: &UnitKey| EngineCommand::CompleteTurn {
            turn_id: t.turn_id.clone(),
        };
        let (b_id, blocked) = (CardId::new("crd_B"), BoardColumn::Blocked);
        let block_b = EngineCommand::MoveCard {
            card_id: b_id.clone(),
            to: blocked,
        };
        assert_eq!(
            decide(&s),
            [block_b, complete(&build_a), complete(&check_a)]
        );
        let s = run(
            s,
            &[
                EngineEvent::CardMoved {
                    card_id: b_id.clone(),
                    to: blocked,
                },
                EngineEvent::TurnCompleted {
                    turn_id: build_a.turn_id.clone(),
                },
                EngineEvent::TurnCompleted {
                    turn_id: check_a.turn_id.clone(),
                },
                EngineEvent::RoundStarted { round: 2 },
            ],
        )?;
        let open: Vec<_> = s
            .open_cards()
            .map(|c| (c.code.as_str(), c.column))
            .collect();
        assert_eq!(open, [("A", BoardColumn::Backlog), ("B", blocked)]);
        assert_eq!(starts(&s), [key("build", Some("A"), 2)?]);
        // B stays Blocked: nothing names or starts it again once A is Done.
        let s = pass(s, &key("build", Some("A"), 2)?)?;
        let s = run(
            s,
            &[EngineEvent::CardMoved {
                card_id: a_id,
                to: BoardColumn::Done,
            }],
        )?;
        assert!(s.prerequisites_lost().is_empty() && starts(&s).is_empty());
        let s = run(
            s,
            &[
                EngineEvent::TurnCompleted {
                    turn_id: build_a.turn_id.clone(),
                },
                EngineEvent::TurnCompleted {
                    turn_id: check_a.turn_id.clone(),
                },
            ],
        )?;
        let held = EngineCommand::Hold {
            turn_id: Some(check_a.turn_id.clone()),
            reason: HoldReason::BlockedCards(vec!["B".into()]),
        };
        assert_eq!(decide(&s), [held]);
        let s = run(s, &[EngineEvent::CardReturned { card_id: b_id }])?;
        assert_eq!(decide(&s), [EngineCommand::StartRound { round: 3 }]);
        let s = run(s, &[EngineEvent::RoundStarted { round: 3 }])?;
        assert_eq!(starts(&s), [key("build", Some("B"), 1)?]);
        Ok(())
    }

    /// An integration attempt whose end was never classified never counts as clean: it neither
    /// moves the round's Integration card to `Done` nor completes the integration turn until
    /// `IntegrationEnded` classifies it.
    #[test]
    fn unclassified_integration_end_neither_finishes_its_card_nor_completes_its_turn() -> Res<()> {
        let turns = vec![
            turn("build", 1, json!({"step_mode": "per_card_loop"}))?,
            turn("int", 2, json!({"output_kind": "Verdict"}))?,
        ];
        let mut s = SessionState::new(turns, NonZeroU32::MIN);
        s.set_integration_step(Some(&StepId::from("int")));
        let int_card = EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new("crd_I1"),
                code: "I1".to_owned(),
                depends_on_codes: Vec::new(),
                column: BoardColumn::InProgress,
                selected: false,
                kind: CardKind::Integration,
                chat_draft: false,
            },
        };
        let s = run(
            s,
            &[
                card("A", &[]),
                EngineEvent::RoundStarted { round: 1 },
                int_card,
            ],
        )?;
        let s = pass(s, &key("build", Some("A"), 1)?)?;
        let s = run(
            s,
            &[
                EngineEvent::CardMoved {
                    card_id: CardId::new("crd_A"),
                    to: BoardColumn::Done,
                },
                EngineEvent::TurnCompleted {
                    turn_id: TurnId::new("trn_build"),
                },
            ],
        )?;
        let int_key = key("int", None, 1)?;
        let unclassified = pass(s, &int_key)?;
        let int_turn = unclassified.turn(&int_key.turn_id).ok_or("int")?;
        assert_eq!(unclassified.integration_card_to_done(), None);
        assert!(!unclassified.turn_done(int_turn));
        assert!(
            !decide(&unclassified).iter().any(|c| matches!(
                c,
                EngineCommand::MoveCard { .. } | EngineCommand::CompleteTurn { .. }
            )),
            "unclassified integration must not move Done or complete: {:?}",
            decide(&unclassified)
        );

        let classified = run(
            unclassified,
            &[EngineEvent::IntegrationEnded {
                key: int_key.clone(),
                end: IntegrationEnd::Clean,
            }],
        )?;
        assert_eq!(
            classified.integration_card_to_done(),
            Some(CardId::new("crd_I1"))
        );
        let done = run(
            classified,
            &[EngineEvent::CardMoved {
                card_id: CardId::new("crd_I1"),
                to: BoardColumn::Done,
            }],
        )?;
        let int_turn = done.turn(&int_key.turn_id).ok_or("int")?;
        assert!(done.turn_done(int_turn));
        Ok(())
    }

    /// Accepting a dependent card `C-2` while its prerequisite `C-1` is still an unaccepted
    /// `chat_draft` must keep `C-2` waiting calmly in `Backlog` (`HoldReason::NoCards`) rather
    /// than vacuous-truth moving `C-2` to `Blocked` or finishing the turn prematurely; accepting
    /// `C-1` afterwards runs `C-1` and then `C-2`.
    #[test]
    fn accepting_a_dependent_card_before_its_chat_draft_prerequisite_defers_cleanly_until_prerequisite_is_accepted()
    -> Res<()> {
        let build = turn("build", 1, json!({"step_mode": "per_card_loop"}))?;
        let rounds = NonZeroU32::new(2).ok_or("two rounds")?;
        let draft = |code: &str, deps: &[&str]| EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new(format!("crd_{code}")),
                code: code.to_owned(),
                kind: CardKind::Work,
                column: BoardColumn::Backlog,
                depends_on_codes: deps.iter().map(|s| (*s).to_owned()).collect(),
                selected: false,
                chat_draft: true,
            },
        };
        let s = run(
            SessionState::new(vec![build], rounds),
            &[
                draft("C-1", &[]),
                draft("C-2", &["C-1"]),
                EngineEvent::RoundStarted { round: 1 },
            ],
        )?;
        assert!(s.prerequisites_lost().is_empty());
        assert!(matches!(
            decide(&s).as_slice(),
            [EngineCommand::Hold {
                reason: HoldReason::NoCards,
                ..
            }]
        ));

        // User accepts C-2 first while C-1 is still a chat_draft.
        let s = run(
            s,
            &[EngineEvent::CardAccepted {
                card_id: CardId::new("crd_C-2"),
            }],
        )?;
        let c2 = s
            .cards
            .iter()
            .find(|c| c.code == "C-2")
            .ok_or("C-2 missing")?;
        assert!(!c2.chat_draft && c2.selected);
        assert!(
            s.prerequisites_lost().is_empty(),
            "unaccepted chat_draft prerequisite C-1 must NOT falsely block C-2"
        );
        assert!(
            matches!(
                decide(&s).as_slice(),
                [EngineCommand::Hold {
                    reason: HoldReason::NoCards,
                    ..
                }]
            ),
            "accepted C-2 waiting on chat_draft C-1 must hold on NoCards without completing the turn: {:?}",
            decide(&s)
        );

        // User now accepts C-1: C-1 becomes selected and runs first, followed by C-2.
        let s = run(
            s,
            &[EngineEvent::CardAccepted {
                card_id: CardId::new("crd_C-1"),
            }],
        )?;
        let k1 = key("build", Some("C-1"), 1)?;
        let k2 = key("build", Some("C-2"), 1)?;
        assert_eq!(starts(&s), std::slice::from_ref(&k1));

        let s = pass(s, &k1)?;
        let s = run(
            s,
            &[EngineEvent::CardMoved {
                card_id: CardId::new("crd_C-1"),
                to: BoardColumn::Done,
            }],
        )?;
        assert_eq!(starts(&s), std::slice::from_ref(&k2));
        Ok(())
    }
}

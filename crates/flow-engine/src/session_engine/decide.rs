//! [`decide`]: what the session should do next, read from [`SessionState`] alone. Deciding
//! twice without a new event gives the same commands, each naming its checkpoint key, so the
//! driver can tell a repeat from a new request.
//!
//! Turns run in `order_index` order. A run of consecutive per-card turns overlaps: a card
//! goes on to the next per-card turn as soon as it passed the one before, while other cards
//! are still in that one. A card is `Done` only once every step that reviews it approved
//! it; a card sent back, or waiting on one, runs again in the next round. A whole-step review
//! that rejects ends the round; one that approves releases its cards, and the cards waiting on
//! them go through the per-card steps (and that review) again in the same round.

use std::num::NonZeroU32;

use flow_contracts::{
    AfterCadence, BoardColumn, CardId, CardKind, GateKind, HarnessId, QuotaStatus, SessionStatus,
    StepId, TurnId,
    session_runtime::{GateId, PauseReason},
};

use super::{
    gates::{GateStep, card_gate_step, declared_gates, gate_step},
    integration::{IntegrationEnd, all_settled, done_in_round, integration_due},
    rounds::{after_round, go_on_after_failure},
    state::{PlannedTurn, SessionState, UnitKey, UnitPhase},
};

/// How many cards a per-card turn runs at once when its step leaves it out.
pub use flow_contracts::settings::DEFAULT_MAX_PARALLEL_CARDS;

/// How many cards a per-card step runs at once: the step's own `max_parallel_cards`, else the
/// session's launch default, else [`DEFAULT_MAX_PARALLEL_CARDS`].
#[must_use]
pub fn cards_at_once(step: Option<NonZeroU32>, session: Option<NonZeroU32>) -> NonZeroU32 {
    step.or(session)
        .or(NonZeroU32::new(DEFAULT_MAX_PARALLEL_CARDS))
        .unwrap_or(NonZeroU32::MIN)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineCommand {
    StartRound {
        round: u32,
    },
    /// Start one attempt of one unit of a turn (the whole step, or one card).
    StartTurn {
        key: UnitKey,
        step_id: StepId,
        round: u32,
    },
    /// Check the output the attempt handed in; `check_attempt` is the record's `attempt`.
    CheckOutput {
        key: UnitKey,
        check_attempt: NonZeroU32,
    },
    /// Ask the same agent session once more to fix its output.
    RepairOutput {
        key: UnitKey,
        message: String,
    },
    /// Every unit of the turn passed its output check.
    CompleteTurn {
        turn_id: TurnId,
    },
    /// To `Done` once every step that covers the card approved it; to `Blocked` when a
    /// prerequisite can no longer finish ([`SessionState::prerequisites_lost`]).
    MoveCard {
        card_id: CardId,
        to: BoardColumn,
    },
    /// Nothing can go on until the reason is resolved.
    Hold {
        turn_id: Option<TurnId>,
        reason: HoldReason,
    },
    /// Open the gate the turn's step declares (on one card, for a card's own review gate);
    /// the driver answers with `GateOpened`.
    OpenGate {
        turn_id: TurnId,
        kind: GateKind,
        card_id: Option<CardId>,
    },
    /// Every turn is done: the session is `Completed`.
    FinishSession,
    /// The session ends before its work is done: `Stopped` at a gate or `StoppedAtLimit`.
    EndSession {
        status: SessionStatus,
    },
    /// YOLO cannot go on by itself: the session is `BlockedNeedsYou` on these cards (sorted).
    BlockSession {
        blocked_by: Vec<CardId>,
    },
    /// Hand the pending questions of one asking (the run `invocation_id`) to the agent that
    /// answers for the person: one per asking [`super::yolo::askings_to_auto_answer`] names.
    DispatchAutoAnswer {
        invocation_id: String,
    },
    /// Pause the session's runs on one CLI: its plan is used up (FTR-PRICING).
    PauseRuns {
        harness_id: HarnessId,
        reason: PauseReason,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoldReason {
    /// Prerequisite outputs the turn needs and that do not exist yet.
    MissingOutputs(Vec<String>),
    /// A unit failed its output check; the turn waits for a retry.
    Failed,
    /// Codes of cards whose dependencies can never be `Done`.
    BlockedCards(Vec<String>),
    /// Cards are left but the session used all its rounds.
    RoundLimit,
    /// The turn waits for the user's decision on this gate.
    Gate(GateId),
    /// YOLO starts no new round while delivered work waits for the user.
    WaitingDelivery,
    /// YOLO starts no model work while a plan limit holds.
    PlanLimit,
    /// The session's billed runs reached its cost ceiling: no more work starts.
    CostCeiling,
    /// A per-card turn has no cards to work on yet.
    NoCards,
    /// Units of the turn wait for the person's answers: the codes of its cards that asked,
    /// none for the turn's own questions.
    Answers(Vec<String>),
}

/// The commands that move the session on from `state`.
#[must_use]
pub fn decide(state: &SessionState) -> Vec<EngineCommand> {
    // Each CLI whose plan is used up has its runs paused; a session over its cost ceiling starts
    // nothing more (its running work ends as it would).
    let mut out: Vec<EngineCommand> = (state.quotas.iter())
        .filter(|(_, status)| matches!(status, QuotaStatus::Exhausted { .. }))
        .map(|(harness_id, status)| EngineCommand::PauseRuns {
            harness_id: harness_id.clone(),
            reason: PauseReason::Quota {
                status: status.clone(),
            },
        })
        .collect();
    if state.over_cost_ceiling() && !state.stopped {
        out.push(EngineCommand::Hold {
            turn_id: None,
            reason: HoldReason::CostCeiling,
        });
        return out;
    }
    out.extend(decide_work(state));
    out
}

/// What the session's work does next, its plan and cost limits apart.
fn decide_work(state: &SessionState) -> Vec<EngineCommand> {
    if state.stopped {
        return vec![EngineCommand::EndSession {
            status: SessionStatus::Stopped,
        }];
    }
    if state.round == 0 {
        return vec![EngineCommand::StartRound { round: 1 }];
    }
    if let Some(wait) = reopened_wait(state) {
        return vec![wait];
    }
    // A rule or a stop ended this round of a session that repeats: its other steps are left out.
    if state.repeating().is_some() && state.ended_round == Some(state.round) {
        return vec![round_over(state)];
    }
    let mut out = Vec::new();
    for ((turn_id, card_id), unit) in &state.units {
        if unit.round != state.round {
            continue;
        }
        let key = UnitKey {
            turn_id: turn_id.clone(),
            card_id: card_id.clone(),
            attempt: unit.attempt,
        };
        match &unit.phase {
            UnitPhase::AwaitingCheck => out.push(EngineCommand::CheckOutput {
                key,
                check_attempt: NonZeroU32::MIN.saturating_add(unit.checks),
            }),
            UnitPhase::Repairing { message } => out.push(EngineCommand::RepairOutput {
                key,
                message: message.clone(),
            }),
            UnitPhase::Running
            | UnitPhase::Succeeded
            | UnitPhase::Failed
            | UnitPhase::Retry
            | UnitPhase::Asked => {}
        }
    }
    for card in state.open_cards().filter(|c| state.card_approved(&c.id)) {
        out.push(EngineCommand::MoveCard {
            card_id: card.id.clone(),
            to: BoardColumn::Done,
        });
    }
    if let Some(card_id) = state.integration_card_to_done() {
        out.push(EngineCommand::MoveCard {
            card_id,
            to: BoardColumn::Done,
        });
    }
    // Once the round's selection holds (every step before the per-card ones completed), a
    // chosen card whose prerequisite can no longer finish goes to Blocked.
    let line = state.turns.iter().position(PlannedTurn::per_card);
    let chosen = line.is_some_and(|p| (state.turns.iter().take(p)).all(|t| state.is_completed(t)));
    for (card_id, _) in state.prerequisites_lost().into_iter().filter(|_| chosen) {
        let to = BoardColumn::Blocked;
        out.push(EngineCommand::MoveCard { card_id, to });
    }
    let open = open_turns(state);
    for turn in &open {
        if state.is_completed(turn) {
            continue;
        }
        let (_, after) = declared_gates(turn);
        // A step that holds each card at a gate of its own (or the round's integration step)
        // opens no gate for the whole turn.
        let after = after.filter(|_| !turn.gates_cards() && !state.is_integration_turn(turn));
        let holds = card_gates(state, turn, &mut out);
        if state.turn_done(turn) {
            let gate = after.and_then(|kind| gate_command(state, turn, kind));
            out.push(gate.unwrap_or_else(|| EngineCommand::CompleteTurn {
                turn_id: turn.turn_id.clone(),
            }));
            continue;
        }
        if state.is_whole_review(turn) && state.rejected(turn) {
            out.push(round_over(state));
            continue;
        }
        if state.is_whole_review(turn) && state.approved(turn, None) {
            reenter(state, turn, &mut out);
            continue;
        }
        let missing = state.missing_outputs(turn);
        if !missing.is_empty() {
            out.push(hold(Some(turn), HoldReason::MissingOutputs(missing)));
            continue;
        }
        if turn.per_card() && !state.has_cards() {
            out.push(hold(Some(turn), HoldReason::NoCards));
            continue;
        }
        let started = state
            .units
            .iter()
            .any(|((t, _), u)| t == &turn.turn_id && u.round == state.round);
        // The round's integration step starts only once `integration_due` holds.
        if state.is_integration_turn(turn) && !started && integration_due(state).is_none() {
            continue;
        }
        // The step just before this one in plan order, also once it completed: a card it
        // runs again (sent back at a later card gate) goes on only after it passes there.
        let earlier = state.turns.iter().take_while(|t| t.turn_id != turn.turn_id);
        let previous = earlier.last().filter(|p| p.per_card() && turn.per_card());
        if let Some(wait) = wait_before(state, turn, previous) {
            out.push(wait);
            continue;
        }
        dispatch_then_hold(state, turn, previous, holds, &mut out);
    }
    if open.is_empty() {
        out.push(round_over(state));
    }
    // A unit to run again that cannot start now (the step before it has not passed it) is no
    // work going on: the failure that stops it is shown, beside the card gates that wait. Cards
    // that wait at their gates or for answers are never reported as blocked cards.
    let active = (state.units.values()).any(|u| u.round == state.round && in_flight(&u.phase));
    let card_holds = (out.iter())
        .filter(|c| {
            matches!(c, EngineCommand::Hold { reason: HoldReason::Gate(id), .. }
            if state.gates.iter().any(|g| &g.gate.gate_id == id && g.gate.card_id.is_some()))
                || matches!(
                    c,
                    EngineCommand::Hold {
                        reason: HoldReason::Answers(_),
                        ..
                    }
                )
        })
        .count();
    if let (true, false, Some(turn)) = (out.len() == card_holds, active, open.first()) {
        let stall = stalled(state, turn);
        let failed = if let EngineCommand::Hold {
            turn_id: Some(t),
            reason: HoldReason::Failed,
        } = &stall
        {
            Some(t.clone())
        } else {
            None
        };
        // One hold per turn: the failure wins over the gate holds of its own turn.
        if let Some(t) = &failed {
            out.retain(|c| !matches!(c, EngineCommand::Hold { turn_id: Some(h), .. } if h == t));
        }
        if card_holds == 0 || failed.is_some() {
            out.push(stall);
        }
    }
    out
}

/// Work going on: a run, or the check or repair of its output.
fn in_flight(phase: &UnitPhase) -> bool {
    matches!(
        phase,
        UnitPhase::Running | UnitPhase::AwaitingCheck | UnitPhase::Repairing { .. }
    )
}

/// A reopened session first starts the round it was given (when a restart came before it was
/// logged), then waits for its selection gate in that round; `None` once the gate passed.
fn reopened_wait(state: &SessionState) -> Option<EngineCommand> {
    let reopened = state.reopened.as_ref()?;
    if state.round < reopened.round {
        return Some(EngineCommand::StartRound {
            round: state.round.saturating_add(1),
        });
    }
    if state.round != reopened.round {
        return None;
    }
    let turn = state.turn(&reopened.turn_id);
    match gate_step(state, &reopened.turn_id, GateKind::SelectItems) {
        GateStep::Open(kind) => Some(EngineCommand::OpenGate {
            turn_id: reopened.turn_id.clone(),
            kind,
            card_id: None,
        }),
        GateStep::Waiting(gate_id) => Some(hold(turn, HoldReason::Gate(gate_id))),
        GateStep::Passed => None,
    }
}

/// The round has nothing left to run: when a card is left (one returned to the Backlog this
/// round included) the next round starts, or the session stops at its round limit. A card
/// Blocked for good ([`SessionState::blocked_out`]) is left for no round; when nothing else is
/// left the session waits for the person on the last per-card step, naming every such card of
/// the board (also one Blocked in an earlier round), and never finishes over it. A session that
/// repeats goes on as its plan says ([`after_round`]).
fn round_over(state: &SessionState) -> EngineCommand {
    if let Some(plan) = state.repeating() {
        return after_round(state, plan);
    }
    let last = state.turns.iter().rev().find(|t| t.per_card());
    let left = (state.open_cards()).any(|c| !state.blocked_out(c) && !state.card_approved(&c.id))
        || (state.cards.iter()).any(|c| {
            c.selected && c.kind != CardKind::Integration && state.returned.contains(&c.id)
        });
    let blocked: Vec<String> = (state.cards.iter())
        .filter(|c| {
            c.kind != CardKind::Integration && state.blocked_out(c) && !state.card_approved(&c.id)
        })
        .map(|c| c.code.clone())
        .collect();
    match (last, left, state.round < state.max_rounds.get()) {
        (Some(_), true, true) => EngineCommand::StartRound {
            round: state.round.saturating_add(1),
        },
        (Some(_), true, false) => EngineCommand::EndSession {
            status: SessionStatus::StoppedAtLimit,
        },
        (Some(turn), false, _) if !blocked.is_empty() => {
            hold(Some(turn), HoldReason::BlockedCards(blocked))
        }
        (Some(_), false, _) | (None, _, _) => EngineCommand::FinishSession,
    }
}

/// After a whole review approved: the cards it released let the cards that wait on them
/// through the per-card line; once the line is idle the review looks at what passed since.
/// Each card enters the line once a round, so this ends within the number of cards.
fn reenter(state: &SessionState, review: &PlannedTurn, out: &mut Vec<EngineCommand>) {
    let line = state.card_line();
    let before = out.len();
    for (pos, turn) in line.iter().enumerate() {
        let previous = pos.checked_sub(1).and_then(|p| line.get(p)).copied();
        let holds = card_gates(state, turn, out);
        if let Some(wait) = wait_before(state, turn, previous) {
            out.push(wait);
            continue;
        }
        dispatch_then_hold(state, turn, previous, holds, out);
    }
    let busy = state.units.iter().any(|((t, _), u)| {
        u.round == state.round && line.iter().any(|l| &l.turn_id == t) && in_flight(&u.phase)
    });
    let uncovered = state
        .open_cards()
        .any(|c| state.passed(&c.id) && !state.covered(review, &c.id));
    if out.len() == before && !busy && uncovered {
        let attempt = state.current_unit(&review.turn_id, None).map(|u| u.attempt);
        out.push(EngineCommand::StartTurn {
            key: UnitKey {
                turn_id: review.turn_id.clone(),
                card_id: None,
                attempt: attempt.map_or(NonZeroU32::MIN, |a| a.saturating_add(1)),
            },
            step_id: review.step.id.clone(),
            round: state.round,
        });
    }
}

/// The gate a step's "Wait for me" asks before the step starts, or `None` when it may start;
/// every way into a step asks here. Continue lets the step run for that round, reruns included
/// (a repair, a review's re-entry, a card sent back, a resume after a cut): none asks again; a
/// new round always asks. So a step already started this round never waits mid-turn (ticked
/// on a running step, it waits from the next round). After `previous`, the per-card step
/// before it in a card line, the gate opens once a card passed `previous`; once open it holds.
fn wait_before(
    state: &SessionState,
    turn: &PlannedTurn,
    previous: Option<&PlannedTurn>,
) -> Option<EngineCommand> {
    let started =
        (state.units.iter()).any(|((t, _), u)| t == &turn.turn_id && u.round == state.round);
    let (before, _) = declared_gates(turn);
    let wait = before
        .filter(|_| !started)
        .and_then(|k| gate_command(state, turn, k))?;
    let can_enter = previous.is_none_or(|p| state.open_cards().any(|c| goes_on(state, p, &c.id)));
    (can_enter || !matches!(wait, EngineCommand::OpenGate { .. })).then_some(wait)
}

/// The first turn not completed this round, followed by the per-card turns that run in an
/// unbroken line after it when it is per-card itself. A step after each round is left out of a
/// round with nothing to report ([`nothing_to_report`]), a step at the session's end of every
/// round that does not finish it ([`not_the_end`]).
fn open_turns(state: &SessionState) -> Vec<&PlannedTurn> {
    let mut rest = (state.turns.iter()).skip_while(|t| {
        state.is_completed(t) || nothing_to_report(state, t) || not_the_end(state, t)
    });
    let Some(first) = rest.next() else {
        return Vec::new();
    };
    // A rejected whole review ends the round's work, but a step after each round still runs
    // for the cards that went Done in it (else they would reach no round's report).
    if state.is_whole_review(first) && state.rejected(first) {
        let went_done = (state.cards.iter())
            .any(|c| c.column == BoardColumn::Done && done_in_round(state, &c.id));
        let each_round =
            |t: &&PlannedTurn| t.step.effective_after_cadence() == Some(AfterCadence::EachRound);
        let after = rest.filter(each_round).find(|t| !state.is_completed(t));
        return vec![after.filter(|_| went_done).unwrap_or(first)];
    }
    let mut open = vec![first];
    if first.per_card() {
        open.extend(rest.take_while(|t| t.per_card()));
    }
    open
}

/// Whether `turn` runs after each round and has not started in this one, whose selected cards
/// all settled with none going `Done`: it neither opens its gate nor completes this round.
fn nothing_to_report(state: &SessionState, turn: &PlannedTurn) -> bool {
    turn.step.effective_after_cadence() == Some(AfterCadence::EachRound)
        && state.current_unit(&turn.turn_id, None).is_none()
        && !asked_this_round(state, turn)
        && all_settled(state)
        && integration_due(state).is_none()
}

/// Whether the step's "Wait for me" gate opened this round: from then on the step is open (it
/// waits for the person, or they let it go) whatever the round's cards do, as a started step is.
fn asked_this_round(state: &SessionState, turn: &PlannedTurn) -> bool {
    let (before, _) = declared_gates(turn);
    before.is_some_and(|kind| gate_step(state, &turn.turn_id, kind) != GateStep::Open(kind))
}

/// Whether `turn` runs once when the session ends and has not started in this round, while the
/// round would not finish the session ([`round_over`]): a card is left for another round, the
/// round limit stops it or Blocked cards hold it. It neither opens its gate nor completes; once
/// the session would finish as completed it is open as any step, in the round's own number,
/// and a reopened session runs it again when its new round would finish it.
fn not_the_end(state: &SessionState, turn: &PlannedTurn) -> bool {
    turn.step.effective_after_cadence() == Some(AfterCadence::SessionEnd)
        && state.current_unit(&turn.turn_id, None).is_none()
        && !asked_this_round(state, turn)
        && round_over(state) != EngineCommand::FinishSession
}

/// Starts the units of `turn` that may run now: the whole step once, or each selected card
/// whose dependencies are `Done` (and that `previous`, the per-card turn before it, approved),
/// up to [`cards_at_once`] at once.
fn dispatch(
    state: &SessionState,
    turn: &PlannedTurn,
    previous: Option<&PlannedTurn>,
    out: &mut Vec<EngineCommand>,
) {
    let cap = if turn.per_card() {
        cards_at_once(
            turn.step.max_parallel_cards,
            state.default_max_parallel_cards,
        )
        .get()
    } else {
        1
    };
    let mut active = state
        .units
        .iter()
        .filter(|((t, _), u)| t == &turn.turn_id && u.round == state.round && in_flight(&u.phase))
        .count();
    // A Blocked card starts only when a person asked for its failed unit again this round.
    let retried = |c: &CardId| {
        (state.current_unit(&turn.turn_id, Some(c))).is_some_and(|u| u.phase == UnitPhase::Retry)
    };
    let candidates: Vec<Option<CardId>> = if turn.per_card() {
        state
            .open_cards()
            .filter(|c| c.column != BoardColumn::Blocked || retried(&c.id))
            .filter(|c| c.depends_on_codes.iter().all(|code| state.code_done(code)))
            .filter(|c| previous.is_none_or(|p| goes_on(state, p, &c.id)))
            .map(|c| Some(c.id.clone()))
            .collect()
    } else {
        vec![None]
    };
    for card_id in candidates {
        let slot = (turn.turn_id.clone(), card_id.clone());
        let unit = state.units.get(&slot);
        if unit.is_some_and(|u| u.round == state.round && u.phase != UnitPhase::Retry) {
            continue;
        }
        if active >= usize::try_from(cap).unwrap_or(usize::MAX) {
            break;
        }
        active = active.saturating_add(1);
        out.push(EngineCommand::StartTurn {
            key: UnitKey {
                turn_id: turn.turn_id.clone(),
                card_id,
                attempt: unit.map_or(NonZeroU32::MIN, |u| u.attempt.saturating_add(1)),
            },
            step_id: turn.step.id.clone(),
            round: state.round,
        });
    }
}

/// Whether the card goes on from the per-card step `previous`: it approved the card, or the
/// card left it (even not passed) and a later step holds it at a card gate.
fn goes_on(state: &SessionState, previous: &PlannedTurn, card_id: &CardId) -> bool {
    state.approved(previous, Some(card_id))
        || (!previous.gates_cards()
            && state.gate_after(previous)
            && state.succeeded(&previous.turn_id, Some(card_id)))
}

/// Opens one review gate per card whose unit of `turn` succeeded this round, whatever its
/// checks said, on a step that holds each card at a gate of its own; gives the holds of the
/// gates that wait. With two such steps, a send back at the later gate runs the card's unit of
/// the earlier step again but does not ask the earlier gate again in that round: its approval
/// of this round stands.
fn card_gates(
    state: &SessionState,
    turn: &PlannedTurn,
    out: &mut Vec<EngineCommand>,
) -> Vec<EngineCommand> {
    let mut holds = Vec::new();
    if state.is_integration_turn(turn) {
        if state.succeeded(&turn.turn_id, None)
            && matches!(
                state.integration_end_for(&turn.turn_id),
                Some(IntegrationEnd::FixesToReview)
            )
            && let Some(card) = state.round_integration_card()
            && card.kind == CardKind::Integration
            && card.column != BoardColumn::Done
        {
            match card_gate_step(state, &turn.turn_id, &card.id) {
                GateStep::Open(kind) => out.push(EngineCommand::OpenGate {
                    turn_id: turn.turn_id.clone(),
                    kind,
                    card_id: Some(card.id.clone()),
                }),
                GateStep::Waiting(gate_id) => {
                    holds.push(hold(Some(turn), HoldReason::Gate(gate_id)));
                }
                GateStep::Passed => {}
            }
        }
        return holds;
    }
    let left = state.open_cards().filter(|_| turn.gates_cards());
    for card in left.filter(|c| state.succeeded(&turn.turn_id, Some(&c.id))) {
        match card_gate_step(state, &turn.turn_id, &card.id) {
            GateStep::Open(kind) => out.push(EngineCommand::OpenGate {
                turn_id: turn.turn_id.clone(),
                kind,
                card_id: Some(card.id.clone()),
            }),
            GateStep::Waiting(gate_id) => holds.push(hold(Some(turn), HoldReason::Gate(gate_id))),
            GateStep::Passed => {}
        }
    }
    holds
}

/// [`dispatch`], then the `holds` of the turn's waiting card gates and its wait for answers,
/// only when it starts nothing and none of its units is in flight: a turn whose other cards
/// still run is not shown as waiting, while one whose unit only waits to start (on a rework in
/// an earlier step) is.
fn dispatch_then_hold(
    state: &SessionState,
    turn: &PlannedTurn,
    previous: Option<&PlannedTurn>,
    holds: Vec<EngineCommand>,
    out: &mut Vec<EngineCommand>,
) {
    let before = out.len();
    dispatch(state, turn, previous, out);
    let busy = (state.units.iter())
        .any(|((t, _), u)| t == &turn.turn_id && u.round == state.round && in_flight(&u.phase));
    if out.len() == before && !busy {
        out.extend(holds);
        out.extend(answers_hold(state, turn));
    }
}

/// The turn's wait for answers, when a unit of it asked: the codes of its cards that asked, in
/// board order, or none for the turn's own questions.
fn answers_hold(state: &SessionState, turn: &PlannedTurn) -> Option<EngineCommand> {
    let asked = |card: Option<&CardId>| {
        (state.current_unit(&turn.turn_id, card)).is_some_and(|u| u.phase == UnitPhase::Asked)
    };
    let codes: Vec<String> = (state.cards.iter())
        .filter(|c| asked(Some(&c.id)))
        .map(|c| c.code.clone())
        .collect();
    (asked(None) || !codes.is_empty()).then(|| hold(Some(turn), HoldReason::Answers(codes)))
}

/// Why nothing runs and nothing can start in `turn`.
fn stalled(state: &SessionState, turn: &PlannedTurn) -> EngineCommand {
    // A failed unit holds its own turn, also one the per-card line runs again for a review;
    // one whose card is Blocked holds nothing.
    let blocked = |c: &Option<CardId>| {
        let card = c
            .as_ref()
            .and_then(|id| state.cards.iter().find(|k| &k.id == id));
        card.is_some_and(|k| state.blocked_out(k))
    };
    let failed = (state.units.iter())
        .find(|((_, c), u)| u.round == state.round && u.phase == UnitPhase::Failed && !blocked(c));
    if let Some(failed) = failed.and_then(|((t, _), _)| state.turn(t)) {
        return go_on_after_failure(state)
            .unwrap_or_else(|| hold(Some(failed), HoldReason::Failed));
    }
    let pending: Vec<&super::state::EngineCard> = state
        .open_cards()
        .filter(|c| !state.succeeded(&turn.turn_id, Some(&c.id)) && !state.blocked_out(c))
        .collect();
    if !pending.is_empty() && pending.iter().all(|c| state.waits_on_chat_draft(c)) {
        return hold(Some(turn), HoldReason::NoCards);
    }
    let blocked = state
        .open_cards()
        .filter(|c| !state.succeeded(&turn.turn_id, Some(&c.id)))
        .map(|c| c.code.clone())
        .collect();
    hold(Some(turn), HoldReason::BlockedCards(blocked))
}

/// What the gate of `kind` on `turn` asks for, or `None` once it passed.
fn gate_command(state: &SessionState, turn: &PlannedTurn, kind: GateKind) -> Option<EngineCommand> {
    match gate_step(state, &turn.turn_id, kind) {
        GateStep::Open(kind) => Some(EngineCommand::OpenGate {
            turn_id: turn.turn_id.clone(),
            kind,
            card_id: None,
        }),
        GateStep::Waiting(gate_id) => Some(hold(Some(turn), HoldReason::Gate(gate_id))),
        GateStep::Passed => None,
    }
}

fn hold(turn: Option<&PlannedTurn>, reason: HoldReason) -> EngineCommand {
    EngineCommand::Hold {
        turn_id: turn.map(|t| t.turn_id.clone()),
        reason,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use flow_contracts::{FlowTurnDef, OutputKind, OutputValidationRecord};
    use serde_json::json;

    use flow_contracts::session_runtime::GateDecision;

    use super::super::{
        gates::GateConflictError,
        state::{ApplyError, EngineCard, EngineEvent, apply},
    };
    use super::*;

    pub(crate) type Res<T> = Result<T, String>;

    pub(crate) fn turn(id: &str, order: u32, extra: serde_json::Value) -> Res<PlannedTurn> {
        let mut def = json!({ "id": id, "order_index": order, "title": id, "description": "" });
        if let (Some(d), Some(e)) = (def.as_object_mut(), extra.as_object()) {
            d.extend(e.clone());
        }
        let step: FlowTurnDef = serde_json::from_value(def).map_err(|e| e.to_string())?;
        Ok(PlannedTurn {
            turn_id: TurnId::new(format!("trn_{id}")),
            step,
        })
    }

    pub(crate) fn card(code: &str, deps: &[&str]) -> EngineEvent {
        EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new(format!("crd_{code}")),
                code: code.to_owned(),
                depends_on_codes: deps.iter().map(|d| (*d).to_owned()).collect(),
                column: BoardColumn::Backlog,
                selected: true,
                kind: CardKind::Work,
                chat_draft: false,
            },
        }
    }

    pub(crate) fn key(turn: &str, card: Option<&str>, attempt: u32) -> Res<UnitKey> {
        Ok(UnitKey {
            turn_id: TurnId::new(format!("trn_{turn}")),
            card_id: card.map(|c| CardId::new(format!("crd_{c}"))),
            attempt: NonZeroU32::new(attempt).ok_or("attempt 0")?,
        })
    }

    fn checked(key: &UnitKey, passed: bool, check: u32) -> Res<EngineEvent> {
        let record = OutputValidationRecord {
            expected_kind: OutputKind::Text,
            delivered_kind: None,
            passed,
            errors: Vec::new(),
            attempt: NonZeroU32::new(check).ok_or("check 0")?,
        };
        Ok(EngineEvent::OutputChecked {
            key: key.clone(),
            record,
        })
    }

    pub(crate) fn run(mut s: SessionState, events: &[EngineEvent]) -> Res<SessionState> {
        for e in events {
            s = apply(s, e).map_err(|e| format!("{e:?}"))?;
        }
        Ok(s)
    }

    /// Starts, finishes and checks one attempt.
    pub(crate) fn pass(s: SessionState, k: &UnitKey) -> Res<SessionState> {
        let started = EngineEvent::TurnStarted { key: k.clone() };
        let finished = EngineEvent::RunFinished { key: k.clone() };
        run(s, &[started, finished, checked(k, true, 1)?])
    }

    fn started(cmds: &[EngineCommand]) -> Vec<(String, Option<String>, u32)> {
        let mut keys: Vec<_> = cmds
            .iter()
            .filter_map(|c| {
                let EngineCommand::StartTurn { key, .. } = c else {
                    return None;
                };
                let card = key.card_id.as_ref().map(|c| c.0.clone());
                Some((key.turn_id.0.clone(), card, key.attempt.get()))
            })
            .collect();
        keys.sort();
        keys
    }

    pub(crate) fn sess(turns: Vec<PlannedTurn>, cards: &[EngineEvent]) -> Res<SessionState> {
        let s = SessionState::new(turns, NonZeroU32::MIN);
        let s = run(s, cards)?;
        run(s, &[EngineEvent::RoundStarted { round: 1 }])
    }

    /// FTR-PRICING: a used-up plan pauses that CLI's runs (one command per CLI, also while work
    /// goes on); billed runs at the session's ceiling start nothing more; a stopped session
    /// still ends.
    #[test]
    fn a_used_up_plan_pauses_its_cli_and_a_cost_ceiling_stops_new_work() -> Res<()> {
        let quota = |h: &str, status: QuotaStatus| EngineEvent::QuotaChanged {
            harness_id: HarnessId::new(h),
            status,
        };
        let exhausted = QuotaStatus::Exhausted {
            provider: "claude".to_owned(),
            reset_unix_ms: None,
        };
        let warning = QuotaStatus::Warning {
            message: "80%".to_owned(),
        };
        let start = sess(vec![turn("build", 1, json!({}))?], &[])?;
        let starts = |cmds: &[EngineCommand]| {
            cmds.iter()
                .any(|c| matches!(c, EngineCommand::StartTurn { .. }))
        };
        let paused = |cmds: &[EngineCommand]| -> Vec<String> {
            cmds.iter()
                .filter_map(|c| {
                    let EngineCommand::PauseRuns { harness_id, .. } = c else {
                        return None;
                    };
                    Some(harness_id.0.clone())
                })
                .collect()
        };
        let ceiling = |cmds: &[EngineCommand]| {
            cmds.iter().any(|c| {
                matches!(
                    c,
                    EngineCommand::Hold {
                        reason: HoldReason::CostCeiling,
                        turn_id: None
                    }
                )
            })
        };
        // Events, ceiling, CLIs paused, held at the ceiling, a turn started.
        type Case<'a> = (&'a [EngineEvent], Option<f64>, &'a [&'a str], bool, bool);
        let cases: [Case<'_>; 6] = [
            (&[], None, &[], false, true),
            (&[quota("Codex", warning.clone())], None, &[], false, true),
            (
                &[
                    quota("ClaudeCode", exhausted.clone()),
                    quota("Codex", exhausted.clone()),
                ],
                None,
                &["ClaudeCode", "Codex"],
                false,
                true,
            ),
            (
                &[
                    quota("ClaudeCode", exhausted.clone()),
                    quota("ClaudeCode", QuotaStatus::Healthy),
                ],
                None,
                &[],
                false,
                true,
            ),
            (
                &[
                    EngineEvent::BilledCost { usd: 3.0 },
                    EngineEvent::BilledCost { usd: 2.0 },
                ],
                Some(5.0),
                &[],
                true,
                false,
            ),
            (
                &[
                    EngineEvent::BilledCost { usd: 4.0 },
                    EngineEvent::BilledCost { usd: f64::NAN },
                ],
                Some(5.0),
                &[],
                false,
                true,
            ),
        ];
        for (i, (events, max, pauses, held, started)) in cases.into_iter().enumerate() {
            let mut s = run(start.clone(), events)?;
            s.max_billed_usd = max;
            let cmds = decide(&s);
            assert_eq!(paused(&cmds), pauses, "case {i}: {cmds:?}");
            assert_eq!(
                (ceiling(&cmds), starts(&cmds)),
                (held, started),
                "case {i}: {cmds:?}"
            );
        }
        let mut stopped = run(start, &[EngineEvent::BilledCost { usd: 9.0 }])?;
        (stopped.max_billed_usd, stopped.stopped) = (Some(1.0), true);
        assert!(matches!(
            decide(&stopped).as_slice(),
            [EngineCommand::EndSession { .. }]
        ));
        Ok(())
    }

    #[test]
    fn prerequisite_hold_and_output_check_gate_turns() -> Res<()> {
        let plan = vec![
            turn(
                "design",
                2,
                json!({ "prerequisite_outputs": ["brief", "spec"] }),
            )?,
            turn("spec", 1, json!({ "output_name": "spec" }))?,
        ];
        let s = SessionState::new(plan, NonZeroU32::MIN);
        assert_eq!(decide(&s), vec![EngineCommand::StartRound { round: 1 }]);
        let s = run(s, &[EngineEvent::RoundStarted { round: 1 }])?;
        assert_eq!(started(&decide(&s)), [("trn_spec".into(), None, 1)]);
        // Output-check failure: one repair, then the turn fails and never completes.
        let k = key("spec", None, 1)?;
        let s = run(
            s,
            &[
                EngineEvent::TurnStarted { key: k.clone() },
                EngineEvent::RunFinished { key: k.clone() },
            ],
        )?;
        let check = |n| EngineCommand::CheckOutput {
            key: k.clone(),
            check_attempt: NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN),
        };
        assert_eq!(decide(&s), [check(1)]);
        let s = run(s, &[checked(&k, false, 1)?])?;
        assert!(matches!(
            decide(&s).as_slice(),
            [EngineCommand::RepairOutput { .. }]
        ));
        let done = EngineEvent::TurnCompleted {
            turn_id: k.turn_id.clone(),
        };
        assert_eq!(
            apply(s.clone(), &done),
            Err(ApplyError::OutputNotChecked(k.turn_id.clone()))
        );
        let s = run(s, &[EngineEvent::RunFinished { key: k.clone() }])?;
        assert_eq!(decide(&s), [check(2)]);
        let failed = run(s.clone(), &[checked(&k, false, 2)?])?;
        assert_eq!(
            decide(&failed),
            [hold(failed.turn(&k.turn_id), HoldReason::Failed)]
        );
        // A passing repair completes the turn; the next one holds on its missing prerequisite.
        let s = run(s, &[checked(&k, true, 2)?])?;
        assert_eq!(
            decide(&s),
            [EngineCommand::CompleteTurn {
                turn_id: k.turn_id.clone()
            }]
        );
        let s = run(s, &[done])?;
        let design = s.turns.get(1).cloned().ok_or("design")?;
        assert_eq!(
            decide(&s),
            [hold(
                Some(&design),
                HoldReason::MissingOutputs(vec!["brief".into()])
            )]
        );
        let early = EngineEvent::TurnStarted {
            key: key("design", None, 1)?,
        };
        assert!(matches!(
            apply(s, &early),
            Err(ApplyError::PrerequisitesMissing { .. })
        ));
        Ok(())
    }

    #[test]
    fn card_waves_follow_dependencies_and_parallel_cap() -> Res<()> {
        let cards = [
            card("C1", &[]),
            card("C2", &["C1"]),
            card("C3", &[]),
            card("C4", &[]),
        ];
        // The step's own cap, else the session's launch default, else the app's 2.
        for (cap, session, first_wave) in [
            (json!(null), None, vec!["C1", "C3"]),
            (json!(3), None, vec!["C1", "C3", "C4"]),
            (json!(null), NonZeroU32::new(3), vec!["C1", "C3", "C4"]),
            (json!(null), NonZeroU32::new(1), vec!["C1"]),
            (json!(1), NonZeroU32::new(3), vec!["C1"]),
            (json!(3), NonZeroU32::new(1), vec!["C1", "C3", "C4"]),
        ] {
            let impl_turn = turn(
                "impl",
                1,
                json!({ "step_mode": "per_card_loop", "max_parallel_cards": cap }),
            )?;
            let mut s = sess(vec![impl_turn], &cards)?;
            s.default_max_parallel_cards = session;
            let wave: Vec<_> = started(&decide(&s))
                .into_iter()
                .filter_map(|(_, c, _)| c)
                .collect();
            let want: Vec<String> = first_wave.iter().map(|c| format!("crd_{c}")).collect();
            assert_eq!(wave, want, "cap {cap}, session {session:?}");
        }
        // Overlap: a card passing implementation goes to review while others still implement.
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("review", 2, json!({ "step_mode": "per_card_loop" }))?,
        ];
        let s = sess(plan, &cards)?;
        let s = pass(s, &key("impl", Some("C1"), 1)?)?;
        let s = run(
            s,
            &[EngineEvent::TurnStarted {
                key: key("impl", Some("C3"), 1)?,
            }],
        )?;
        let cmds = decide(&s);
        let want = [
            ("trn_impl".into(), Some("crd_C4".into()), 1),
            ("trn_review".into(), Some("crd_C1".into()), 1),
        ];
        assert_eq!(started(&cmds), want);
        // C2 waits for C1 to be Done: after its review C1 moves to Done and C2 starts.
        let s = pass(s, &key("review", Some("C1"), 1)?)?;
        let c1 = CardId::new("crd_C1");
        assert!(decide(&s).contains(&EngineCommand::MoveCard {
            card_id: c1.clone(),
            to: BoardColumn::Done
        }));
        assert!(
            started(&decide(&s))
                .iter()
                .all(|(_, c, _)| c.as_deref() != Some("crd_C2"))
        );
        let s = run(
            s,
            &[EngineEvent::CardMoved {
                card_id: c1,
                to: BoardColumn::Done,
            }],
        )?;
        assert_eq!(
            started(&decide(&s)),
            [("trn_impl".into(), Some("crd_C2".into()), 1)]
        );
        Ok(())
    }

    #[test]
    fn a_per_card_turn_without_cards_holds_until_cards_exist() -> Res<()> {
        let plan = vec![
            turn(
                "impl",
                1,
                json!({ "step_mode": "per_card_loop", "output_name": "code" }),
            )?,
            turn("ship", 2, json!({ "prerequisite_outputs": ["code"] }))?,
        ];
        let s = sess(plan, &[])?;
        let impl_turn = s.turns.first().cloned().ok_or("impl")?;
        assert_eq!(decide(&s), [hold(Some(&impl_turn), HoldReason::NoCards)]);
        let done = EngineEvent::TurnCompleted {
            turn_id: impl_turn.turn_id.clone(),
        };
        assert!(apply(s.clone(), &done).is_err());
        let s = run(s, &[card("C1", &[])])?;
        assert_eq!(
            started(&decide(&s)),
            [("trn_impl".into(), Some("crd_C1".into()), 1)]
        );
        Ok(())
    }

    #[test]
    fn only_an_approving_verdict_moves_a_card_to_done() -> Res<()> {
        let per_card = json!({ "step_mode": "per_card_loop", "output_kind": "Verdict" });
        let whole = json!({ "output_kind": "Verdict" });
        let c1 = CardId::new("crd_C1");
        let to_done = EngineCommand::MoveCard {
            card_id: c1.clone(),
            to: BoardColumn::Done,
        };
        for (review, verdict) in [
            (&per_card, None),
            (&per_card, Some(false)),
            (&per_card, Some(true)),
            (&whole, None),
            (&whole, Some(false)),
            (&whole, Some(true)),
        ] {
            let plan = vec![
                turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
                turn("qa", 2, review.clone())?,
            ];
            let cards = [card("C1", &[]), card("C2", &["C1"])];
            let s = pass(sess(plan, &cards)?, &key("impl", Some("C1"), 1)?)?;
            assert!(!decide(&s).contains(&to_done), "passing is no approval");
            let qa_card = (review == &per_card).then_some("C1");
            let s = if qa_card.is_some() {
                s
            } else {
                // C2 waits on C1, which the later review holds: it goes to the next round.
                let impl_done = EngineEvent::TurnCompleted {
                    turn_id: TurnId::new("trn_impl"),
                };
                assert!(decide(&s).contains(&EngineCommand::CompleteTurn {
                    turn_id: TurnId::new("trn_impl")
                }));
                run(s, &[impl_done])?
            };
            let k = key("qa", qa_card, 1)?;
            let mut s = pass(s, &k)?;
            if let Some(approved) = verdict {
                s = run(s, &[EngineEvent::VerdictGiven { key: k, approved }])?;
            }
            let cmds = decide(&s);
            let case = format!("{review} {verdict:?}");
            assert_eq!(cmds.contains(&to_done), verdict == Some(true), "{case}");
            let c2 = started(&cmds).into_iter().filter_map(|(_, c, _)| c);
            assert!(c2.filter(|c| c == "crd_C2").count() == 0, "{case}");
        }
        Ok(())
    }

    #[test]
    fn retry_increments_attempt_and_never_reuses_a_finished_key() -> Res<()> {
        let s = sess(vec![turn("build", 1, json!({}))?], &[])?;
        let k1 = key("build", None, 1)?;
        let s = run(
            s,
            &[
                EngineEvent::TurnStarted { key: k1.clone() },
                EngineEvent::RunFinished { key: k1.clone() },
            ],
        )?;
        let s = run(
            s,
            &[
                checked(&k1, false, 1)?,
                EngineEvent::RunFinished { key: k1.clone() },
                checked(&k1, false, 2)?,
            ],
        )?;
        let s = run(
            s,
            &[EngineEvent::TurnRetried {
                turn_id: k1.turn_id.clone(),
            }],
        )?;
        assert_eq!(started(&decide(&s)), [("trn_build".into(), None, 2)]);
        let reused = EngineEvent::TurnStarted { key: k1.clone() };
        assert_eq!(apply(s.clone(), &reused), Err(ApplyError::KeyReused(k1)));
        let s = pass(s, &key("build", None, 2)?)?;
        let s = run(
            s,
            &[EngineEvent::TurnCompleted {
                turn_id: TurnId::new("trn_build"),
            }],
        )?;
        assert_eq!(decide(&s), [EngineCommand::FinishSession]);
        Ok(())
    }

    pub(crate) fn opened(id: &str, turn: &str, kind: GateKind) -> Res<EngineEvent> {
        let gate = serde_json::from_value(json!({ "gate_id": id, "session_id": "ses_1",
            "kind": kind, "version": 1, "prompt": "?", "turn_id": format!("trn_{turn}"),
            "opened_at_utc_ms": 0 }))
        .map_err(|e| e.to_string())?;
        Ok(EngineEvent::GateOpened { gate })
    }

    /// A card's own review gate `id` opened on `card` at `turn`.
    pub(crate) fn card_opened(id: &str, turn: &str, card: &str) -> Res<EngineEvent> {
        let gate = serde_json::from_value(json!({ "gate_id": id, "session_id": "ses_1",
            "kind": GateKind::ApproveCard, "version": 1, "prompt": "?",
            "turn_id": format!("trn_{turn}"), "card_id": format!("crd_{card}"),
            "opened_at_utc_ms": 0 }))
        .map_err(|e| e.to_string())?;
        Ok(EngineEvent::GateOpened { gate })
    }

    pub(crate) fn decided(id: &str, version: u32, decision: GateDecision) -> Res<EngineEvent> {
        let version = NonZeroU32::new(version).ok_or("version 0")?;
        let gate_id = GateId::new(id);
        Ok(EngineEvent::GateDecided {
            gate_id,
            version,
            decision,
        })
    }

    #[test]
    fn stale_closed_and_misfit_decisions_are_refused() -> Res<()> {
        let s = sess(
            vec![turn(
                "plan",
                1,
                json!({ "gate": { "kind": "select_items" } }),
            )?],
            &[],
        )?;
        let s = run(s, &[opened("g1", "plan", GateKind::SelectItems)?])?;
        let conflict = |e: Res<EngineEvent>| -> Res<Option<GateConflictError>> {
            match apply(s.clone(), &e?) {
                Ok(_) => Ok(None),
                Err(ApplyError::Gate(c)) => Ok(Some(c)),
                Err(other) => Err(format!("{other:?}")),
            }
        };
        let (g, v1, v2) = (
            GateId::new("g1"),
            NonZeroU32::MIN,
            NonZeroU32::MIN.saturating_add(1),
        );
        let stale = GateConflictError::StaleVersion {
            gate_id: g.clone(),
            current: v1,
            got: v2,
        };
        assert_eq!(conflict(decided("g1", 1, GateDecision::Approve))?, None);
        assert_eq!(
            conflict(decided("g1", 2, GateDecision::Approve))?,
            Some(stale)
        );
        let mut wrong = s.clone();
        if let Some(entry) = wrong.gates.first_mut() {
            entry.gate.kind = GateKind::ApproveOutput;
        }
        let select = decided("g1", 1, GateDecision::Select { item_ids: vec![] })?;
        assert_eq!(
            apply(wrong, &select),
            Err(ApplyError::Gate(GateConflictError::WrongDecision(
                g.clone()
            )))
        );
        // A repeated decision on the same version finds the gate closed.
        let s = run(s, &[decided("g1", 1, GateDecision::Approve)?])?;
        let again = apply(s, &decided("g1", 1, GateDecision::Approve)?);
        assert_eq!(again, Err(ApplyError::Gate(GateConflictError::Closed(g))));
        Ok(())
    }

    #[test]
    fn select_cards_gate_launches_only_the_chosen_cards() -> Res<()> {
        let plan = vec![
            turn("plan", 1, json!({ "gate": { "kind": "select_items" } }))?,
            turn(
                "impl",
                2,
                json!({ "step_mode": "per_card_loop", "max_parallel_cards": 3 }),
            )?,
        ];
        let s = sess(plan, &[card("C1", &[]), card("C2", &[]), card("C3", &[])])?;
        let s = pass(s, &key("plan", None, 1)?)?;
        let plan_id = TurnId::new("trn_plan");
        let open = EngineCommand::OpenGate {
            turn_id: plan_id.clone(),
            kind: GateKind::SelectItems,
            card_id: None,
        };
        assert_eq!(decide(&s), [open]);
        let s = run(s, &[opened("g1", "plan", GateKind::SelectItems)?])?;
        assert!(matches!(
            decide(&s).as_slice(),
            [EngineCommand::Hold {
                reason: HoldReason::Gate(_),
                ..
            }]
        ));
        let chosen = GateDecision::Select {
            item_ids: vec!["crd_C1".into(), "crd_C3".into()],
        };
        let s = run(s, &[decided("g1", 1, chosen)?])?;
        assert_eq!(
            decide(&s),
            [EngineCommand::CompleteTurn {
                turn_id: plan_id.clone()
            }]
        );
        let s = run(s, &[EngineEvent::TurnCompleted { turn_id: plan_id }])?;
        let want = [
            ("trn_impl".into(), Some("crd_C1".into()), 1),
            ("trn_impl".into(), Some("crd_C3".into()), 1),
        ];
        assert_eq!(started(&decide(&s)), want);
        Ok(())
    }

    #[test]
    fn wait_for_me_pauses_until_approved_and_stop_here_ends_the_session() -> Res<()> {
        let plan = vec![turn(
            "build",
            1,
            json!({ "gate": { "kind": "pre_turn_wait_for_me" } }),
        )?];
        let s = sess(plan, &[])?;
        let build = TurnId::new("trn_build");
        let open = EngineCommand::OpenGate {
            turn_id: build,
            kind: GateKind::PreTurnWaitForMe,
            card_id: None,
        };
        assert_eq!(decide(&s), [open]);
        let s = run(s, &[opened("g1", "build", GateKind::PreTurnWaitForMe)?])?;
        assert!(started(&decide(&s)).is_empty());
        let approved = run(s.clone(), &[decided("g1", 1, GateDecision::Approve)?])?;
        assert_eq!(started(&decide(&approved)), [("trn_build".into(), None, 1)]);
        let stopped = run(s, &[decided("g1", 1, GateDecision::Stop)?])?;
        let end = EngineCommand::EndSession {
            status: SessionStatus::Stopped,
        };
        assert_eq!(decide(&stopped), [end]);
        Ok(())
    }

    #[test]
    fn wait_for_me_ticked_on_a_running_turn_waits_from_the_next_round() -> Res<()> {
        let plan = |gated: bool| -> Res<Vec<PlannedTurn>> {
            let extra = json!({ "step_mode": "per_card_loop", "max_parallel_cards": 1 });
            let mut impl_turn = turn("impl", 1, extra)?;
            impl_turn.step.gate = gated.then_some(flow_contracts::StepGateDef {
                kind: GateKind::PreTurnWaitForMe,
                prompt: None,
            });
            Ok(vec![impl_turn])
        };
        let s = sess(plan(false)?, &[card("C1", &[]), card("C2", &[])])?;
        let s = run(
            s,
            &[EngineEvent::TurnStarted {
                key: key("impl", Some("C1"), 1)?,
            }],
        )?;
        // The rebuild after the tick plans the turn with its gate: C2 still starts, no gate.
        let mut ticked = SessionState::new(plan(true)?, s.max_rounds);
        ticked.round = s.round;
        ticked.cards = s.cards.clone();
        ticked.units = s.units.clone();
        let ticked = pass(ticked, &key("impl", Some("C2"), 1)?)?;
        let cmds = decide(&ticked);
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, EngineCommand::OpenGate { .. })),
            "{cmds:?}"
        );
        // In the next round the gate opens before the turn starts.
        let mut next = ticked;
        next.units.clear();
        next.round = next.round.saturating_add(1);
        let open = EngineCommand::OpenGate {
            turn_id: TurnId::new("trn_impl"),
            kind: GateKind::PreTurnWaitForMe,
            card_id: None,
        };
        assert_eq!(decide(&next), [open]);
        Ok(())
    }

    /// The gates `decide` asks to open.
    fn opens(s: &SessionState) -> Vec<GateKind> {
        let opened = |c: &EngineCommand| {
            let EngineCommand::OpenGate { kind, .. } = c else {
                return None;
            };
            Some(*kind)
        };
        decide(s).iter().filter_map(opened).collect()
    }

    /// Completes `turn` with card `C<round>` Done, then starts the next round with a new card.
    pub(crate) fn next_round(s: SessionState, turn: &str, round: u32) -> Res<SessionState> {
        let completed = EngineEvent::TurnCompleted {
            turn_id: TurnId::new(format!("trn_{turn}")),
        };
        let done = EngineEvent::CardMoved {
            card_id: CardId::new(format!("crd_C{round}")),
            to: BoardColumn::Done,
        };
        let (next, round) = (card(&format!("C{}", round + 1), &[]), round + 1);
        run(
            s,
            &[completed, done, next, EngineEvent::RoundStarted { round }],
        )
    }

    /// "Wait for me" beside an approval: the step waits before it starts and after its output
    /// in every round of its loop. A retry runs again the attempt the person let start this
    /// round, asking nothing; the next round waits again.
    #[test]
    fn wait_for_me_beside_an_approval_waits_before_and_after_in_every_round() -> Res<()> {
        let extra = json!({ "step_mode": "per_card_loop", "wait_for_me": true,
            "gate": { "kind": "approve_output" } });
        let mut s = sess(vec![turn("build", 1, extra)?], &[card("C1", &[])])?;
        let unit = |round: u32, attempt| {
            let card = Some(format!("crd_C{round}"));
            ("trn_build".to_owned(), card, attempt)
        };
        for round in 1..=3u32 {
            let (wait, review, code) = (
                format!("w{round}"),
                format!("r{round}"),
                format!("C{round}"),
            );
            assert_eq!(opens(&s), [GateKind::PreTurnWaitForMe], "round {round}");
            s = run(s, &[opened(&wait, "build", GateKind::PreTurnWaitForMe)?])?;
            assert!(started(&decide(&s)).is_empty(), "round {round}");
            s = run(s, &[decided(&wait, 1, GateDecision::Approve)?])?;
            assert_eq!(started(&decide(&s)), [unit(round, 1)], "round {round}");
            let mut k = key("build", Some(&code), 1)?;
            if round == 2 {
                // Its checks fail twice; the person's retry runs it again at once.
                let (go, end) = (
                    EngineEvent::TurnStarted { key: k.clone() },
                    EngineEvent::RunFinished { key: k.clone() },
                );
                s = run(
                    s,
                    &[
                        go,
                        end.clone(),
                        checked(&k, false, 1)?,
                        end,
                        checked(&k, false, 2)?,
                    ],
                )?;
                s = run(
                    s,
                    &[EngineEvent::TurnRetried {
                        turn_id: k.turn_id.clone(),
                    }],
                )?;
                assert_eq!(
                    (opens(&s), started(&decide(&s))),
                    (vec![], vec![unit(round, 2)])
                );
                k = key("build", Some(&code), 2)?;
            }
            s = pass(s, &k)?;
            assert_eq!(opens(&s), [GateKind::ApproveOutput], "round {round}");
            s = run(s, &[opened(&review, "build", GateKind::ApproveOutput)?])?;
            assert!(opens(&s).is_empty() && started(&decide(&s)).is_empty());
            s = run(s, &[decided(&review, 1, GateDecision::Approve)?])?;
            s = next_round(s, "build", round)?;
        }
        Ok(())
    }

    /// In a line of per-card steps, `qa`'s "Wait for me" opens once the first card passed
    /// `build`, never before (also when `qa` is all that is left); Continue lets every card of
    /// the round in, a later one with no new gate; the next round asks again.
    #[test]
    fn a_later_step_of_a_card_line_asks_once_the_first_card_can_enter() -> Res<()> {
        let plan = vec![
            turn("build", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn(
                "qa",
                2,
                json!({ "step_mode": "per_card_loop", "wait_for_me": true }),
            )?,
        ];
        let s = sess(plan, &[card("C1", &[]), card("C2", &[])])?;
        let unit = |t: &str, c: &str| (format!("trn_{t}"), Some(format!("crd_{c}")), 1);
        assert_eq!(opens(&s), []);
        let (c1, c2) = (key("build", Some("C1"), 1)?, key("build", Some("C2"), 1)?);
        let go = |k: &UnitKey| EngineEvent::TurnStarted { key: k.clone() };
        let s = run(s, &[go(&c1), go(&c2)])?;
        // Nothing to show while build works on both.
        assert_eq!(decide(&s), []);
        let s = run(
            s,
            &[
                EngineEvent::RunFinished { key: c1.clone() },
                checked(&c1, true, 1)?,
            ],
        )?;
        assert_eq!(
            (opens(&s), started(&decide(&s))),
            (vec![GateKind::PreTurnWaitForMe], vec![])
        );
        let s = run(s, &[opened("g1", "qa", GateKind::PreTurnWaitForMe)?])?;
        let held = |id: &str| EngineCommand::Hold {
            turn_id: Some(TurnId::new("trn_qa")),
            reason: HoldReason::Gate(GateId::new(id)),
        };
        assert_eq!(decide(&s), [held("g1")]);
        let s = run(s, &[decided("g1", 1, GateDecision::Approve)?])?;
        assert_eq!(started(&decide(&s)), [unit("qa", "C1")]);
        let s = pass(s, &key("qa", Some("C1"), 1)?)?;
        let s = run(
            s,
            &[
                EngineEvent::RunFinished { key: c2.clone() },
                checked(&c2, true, 1)?,
            ],
        )?;
        assert_eq!(
            (opens(&s), started(&decide(&s))),
            (vec![], vec![unit("qa", "C2")])
        );
        let s = pass(s, &key("qa", Some("C2"), 1)?)?;
        let complete = |t: &str| EngineEvent::TurnCompleted {
            turn_id: TurnId::new(format!("trn_{t}")),
        };
        let done = |c: &str| EngineEvent::CardMoved {
            card_id: CardId::new(format!("crd_{c}")),
            to: BoardColumn::Done,
        };
        let s = run(
            s,
            &[complete("build"), complete("qa"), done("C1"), done("C2")],
        )?;
        let s = run(
            s,
            &[card("C3", &[]), EngineEvent::RoundStarted { round: 2 }],
        )?;
        assert_eq!(
            (opens(&s), started(&decide(&s))),
            (vec![], vec![unit("build", "C3")])
        );
        let s = pass(s, &key("build", Some("C3"), 1)?)?;
        let s = run(s, &[complete("build")])?;
        assert_eq!(opens(&s), [GateKind::PreTurnWaitForMe]);
        let s = run(s, &[opened("g2", "qa", GateKind::PreTurnWaitForMe)?])?;
        assert_eq!(decide(&s), [held("g2")]);
        Ok(())
    }

    /// A whole review's re-entry asks `qa`'s "Wait for me" like any other way in. Card A leaves
    /// the line before `qa` ran it (returned to the Backlog once the gate opened, or not passed
    /// by `build`), so `qa` completes; card C, added while the review runs, re-enters the line
    /// after the approval and waits at `qa`'s gate of this round until Continue.
    #[test]
    fn a_review_re_entry_waits_at_the_gate_of_a_step_that_waits_for_me() -> Res<()> {
        let build = json!({ "step_mode": "per_card_loop", "output_kind": "Verdict" });
        let qa = json!({ "step_mode": "per_card_loop", "wait_for_me": true });
        let unit = |t: &str, c: &str| (format!("trn_{t}"), Some(format!("crd_{c}")), 1);
        let complete = |t: &str| EngineEvent::TurnCompleted {
            turn_id: TurnId::new(format!("trn_{t}")),
        };
        let held = EngineCommand::Hold {
            turn_id: Some(TurnId::new("trn_qa")),
            reason: HoldReason::Gate(GateId::new("g1")),
        };
        for returned in [true, false] {
            let plan = vec![
                turn("build", 1, build.clone())?,
                turn("qa", 2, qa.clone())?,
                turn("review", 3, json!({ "output_kind": "Verdict" }))?,
            ];
            let s = sess(plan, &[card("A", &[])])?;
            assert_eq!(
                (opens(&s), started(&decide(&s))),
                (vec![], vec![unit("build", "A")])
            );
            let mut s = verdict(s, &key("build", Some("A"), 1)?, returned)?;
            if returned {
                assert_eq!(opens(&s), [GateKind::PreTurnWaitForMe]);
                let back = EngineEvent::CardReturned {
                    card_id: CardId::new("crd_A"),
                };
                s = run(s, &[opened("g1", "qa", GateKind::PreTurnWaitForMe)?, back])?;
            }
            assert_eq!(opens(&s), [], "returned {returned}");
            let k = key("review", None, 1)?;
            s = run(
                s,
                &[
                    complete("build"),
                    complete("qa"),
                    EngineEvent::TurnStarted { key: k.clone() },
                    card("C", &[]),
                    EngineEvent::RunFinished { key: k.clone() },
                    checked(&k, true, 1)?,
                    EngineEvent::VerdictGiven {
                        key: k,
                        approved: true,
                    },
                ],
            )?;
            assert_eq!(
                (opens(&s), started(&decide(&s))),
                (vec![], vec![unit("build", "C")])
            );
            s = verdict(s, &key("build", Some("C"), 1)?, true)?;
            if !returned {
                assert_eq!(opens(&s), [GateKind::PreTurnWaitForMe]);
                s = run(s, &[opened("g1", "qa", GateKind::PreTurnWaitForMe)?])?;
            }
            assert_eq!(
                decide(&s),
                std::slice::from_ref(&held),
                "returned {returned}"
            );
            s = run(s, &[decided("g1", 1, GateDecision::Approve)?])?;
            assert_eq!(
                started(&decide(&s)),
                [unit("qa", "C")],
                "returned {returned}"
            );
        }
        Ok(())
    }

    /// A rerun asks nothing in the round the person let its step in; in a new round the gate
    /// comes first. Here a resume after a cut brought back a retry (a pending checkpoint).
    #[test]
    fn a_resumed_retry_waits_only_behind_a_new_round_gate() -> Res<()> {
        for (ran_in, asks) in [(1, true), (2, false)] {
            let mut s = sess(vec![turn("build", 1, json!({ "wait_for_me": true }))?], &[])?;
            s.round = 2;
            let retry = super::super::state::Unit {
                attempt: NonZeroU32::MIN,
                round: ran_in,
                checks: 1,
                phase: UnitPhase::Retry,
                seq: 0,
            };
            s.units.insert((TurnId::new("trn_build"), None), retry);
            let want = if asks {
                (vec![GateKind::PreTurnWaitForMe], vec![])
            } else {
                (vec![], vec![("trn_build".into(), None, 2)])
            };
            let got = (opens(&s), started(&decide(&s)));
            assert_eq!(got, want, "ran in round {ran_in}");
        }
        Ok(())
    }

    #[test]
    fn round_limit_stops_at_limit_or_completes() -> Res<()> {
        let end = |status| Some(EngineCommand::EndSession { status });
        for (max_rounds, late_card, want) in [
            (1, true, end(SessionStatus::StoppedAtLimit)),
            (2, true, Some(EngineCommand::StartRound { round: 2 })),
            (1, false, Some(EngineCommand::FinishSession)),
        ] {
            let plan = vec![turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?];
            let s = SessionState::new(plan, NonZeroU32::new(max_rounds).ok_or("0")?);
            let s = run(
                s,
                &[card("C1", &[]), EngineEvent::RoundStarted { round: 1 }],
            )?;
            let s = pass(s, &key("impl", Some("C1"), 1)?)?;
            let mut s = run(
                s,
                &[EngineEvent::TurnCompleted {
                    turn_id: TurnId::new("trn_impl"),
                }],
            )?;
            if late_card {
                s = run(s, &[card("C2", &[])])?;
            }
            assert_eq!(
                decide(&s).last().cloned(),
                want,
                "max {max_rounds}, late {late_card}"
            );
        }
        Ok(())
    }

    /// A step after each round is left out of a round whose cards all settled with none going
    /// Done: its gate does not open, it does not complete and the next round starts. Once a card
    /// went Done it opens its gate; an unmarked step opens it in either round.
    #[test]
    fn an_after_each_round_step_is_skipped_when_no_card_went_done() -> Res<()> {
        let wait = EngineCommand::OpenGate {
            turn_id: TurnId::new("trn_notes"),
            kind: GateKind::PreTurnWaitForMe,
            card_id: None,
        };
        let next = EngineCommand::StartRound { round: 2 };
        for (segment, approved, want) in [
            (Some("after"), false, next),
            (Some("after"), true, wait.clone()),
            (None, false, wait),
        ] {
            let plan = vec![
                turn("build", 1, json!({ "step_mode": "per_card_loop" }))?,
                turn(
                    "notes",
                    2,
                    json!({ "segment": segment, "wait_for_me": true }),
                )?,
            ];
            let s = SessionState::new(plan, NonZeroU32::new(2).ok_or("rounds")?);
            let s = run(s, &[card("A", &[]), EngineEvent::RoundStarted { round: 1 }])?;
            let k = key("build", Some("A"), 1)?;
            let verdict = EngineEvent::VerdictGiven {
                key: k.clone(),
                approved,
            };
            let mut s = run(pass(s, &k)?, &[verdict])?;
            for command in decide(&s) {
                if let EngineCommand::MoveCard { card_id, to } = command {
                    s = run(s, &[EngineEvent::CardMoved { card_id, to }])?;
                }
            }
            let build = TurnId::new("trn_build");
            let s = run(s, &[EngineEvent::TurnCompleted { turn_id: build }])?;
            assert_eq!(decide(&s), [want], "{segment:?}, approved {approved}");
        }
        Ok(())
    }

    /// Applies every card move and turn completion `decide` asks for, until it asks none.
    fn settle(mut s: SessionState) -> Res<SessionState> {
        for _ in 0..4 {
            let events: Vec<_> = (decide(&s).into_iter())
                .filter_map(|c| {
                    if let EngineCommand::MoveCard { card_id, to } = c {
                        Some(EngineEvent::CardMoved { card_id, to })
                    } else if let EngineCommand::CompleteTurn { turn_id } = c {
                        Some(EngineEvent::TurnCompleted { turn_id })
                    } else {
                        None
                    }
                })
                .collect();
            s = run(s, &events)?;
        }
        Ok(s)
    }

    /// A step `id` that runs once when the session ends.
    fn at_end(id: &str, order: u32, extra: serde_json::Value) -> Res<PlannedTurn> {
        let mut def = json!({ "segment": "after", "after_cadence": "session_end" });
        if let (Some(d), Some(e)) = (def.as_object_mut(), extra.as_object()) {
            d.extend(e.clone());
        }
        turn(id, order, def)
    }

    /// A step at the session's end is not handed out while a card is left for another round,
    /// nor when the round limit stops the session or a Blocked card holds it. Once the session
    /// would finish it is: its "Wait for me" opens.
    #[test]
    fn a_session_end_step_waits_until_the_session_would_finish() -> Res<()> {
        let wait = EngineCommand::OpenGate {
            turn_id: TurnId::new("trn_notes"),
            kind: GateKind::PreTurnWaitForMe,
            card_id: None,
        };
        let held = EngineCommand::Hold {
            turn_id: Some(TurnId::new("trn_build")),
            reason: HoldReason::BlockedCards(vec!["B".to_owned()]),
        };
        let limit = EngineCommand::EndSession {
            status: SessionStatus::StoppedAtLimit,
        };
        for (rounds, approved, blocked, want) in [
            (2, false, false, EngineCommand::StartRound { round: 2 }),
            (1, false, false, limit),
            (2, true, true, held),
            (2, true, false, wait),
        ] {
            let plan = vec![
                turn("build", 1, json!({ "step_mode": "per_card_loop" }))?,
                at_end("notes", 2, json!({ "wait_for_me": true }))?,
            ];
            let s = SessionState::new(plan, NonZeroU32::new(rounds).ok_or("rounds")?);
            let mut events = vec![card("A", &[]), EngineEvent::RoundStarted { round: 1 }];
            if blocked {
                let (card_id, to) = (CardId::new("crd_B"), BoardColumn::Blocked);
                events.insert(1, card("B", &[]));
                events.push(EngineEvent::CardMoved { card_id, to });
            }
            let k = key("build", Some("A"), 1)?;
            let verdict = EngineEvent::VerdictGiven {
                key: k.clone(),
                approved,
            };
            let s = settle(run(pass(run(s, &events)?, &k)?, &[verdict])?)?;
            let case = format!("{rounds} rounds, approved {approved}, blocked {blocked}");
            assert_eq!(decide(&s), [want], "{case}");
        }
        Ok(())
    }

    /// Once the session would finish, its end steps run one after another in `order_index`
    /// order, each at its own "Wait for me" and gate, and the session finishes after the last.
    /// A stop at the wait ends the session and runs none.
    #[test]
    fn session_end_steps_run_in_order_at_their_gates_then_the_session_finishes() -> Res<()> {
        let plan = vec![
            at_end("close", 3, json!({ "gate": { "kind": "approve_output" } }))?,
            turn("build", 1, json!({ "step_mode": "per_card_loop" }))?,
            at_end("notes", 2, json!({ "wait_for_me": true }))?,
        ];
        let s = SessionState::new(plan, NonZeroU32::new(2).ok_or("rounds")?);
        let s = run(s, &[card("A", &[]), EngineEvent::RoundStarted { round: 1 }])?;
        let k = key("build", Some("A"), 1)?;
        let reject = EngineEvent::VerdictGiven {
            key: k.clone(),
            approved: false,
        };
        // Round 1 leaves its card to round 2, the final one: no end step waits in round 1.
        let s = settle(run(pass(s, &k)?, &[reject])?)?;
        assert_eq!(decide(&s), [EngineCommand::StartRound { round: 2 }]);
        let s = run(s, &[EngineEvent::RoundStarted { round: 2 }])?;
        let s = settle(pass(s, &key("build", Some("A"), 2)?)?)?;
        assert_eq!(opens(&s), [GateKind::PreTurnWaitForMe]);
        let s = run(s, &[opened("w", "notes", GateKind::PreTurnWaitForMe)?])?;
        assert!(started(&decide(&s)).is_empty());
        let stop = run(s.clone(), &[decided("w", 1, GateDecision::Stop)?])?;
        let stopped = EngineCommand::EndSession {
            status: SessionStatus::Stopped,
        };
        assert_eq!(decide(&stop), [stopped]);
        let s = run(s, &[decided("w", 1, GateDecision::Approve)?])?;
        assert_eq!(started(&decide(&s)), [("trn_notes".to_owned(), None, 1)]);
        let s = settle(pass(s, &key("notes", None, 1)?)?)?;
        assert_eq!(started(&decide(&s)), [("trn_close".to_owned(), None, 1)]);
        let s = pass(s, &key("close", None, 1)?)?;
        assert_eq!(opens(&s), [GateKind::ApproveOutput]);
        let approve = decided("r", 1, GateDecision::Approve)?;
        let s = run(
            s,
            &[opened("r", "close", GateKind::ApproveOutput)?, approve],
        )?;
        assert_eq!(decide(&settle(s)?), [EngineCommand::FinishSession]);
        Ok(())
    }

    /// A restart cut the end step's run in round 2: rebuilt from the store, it runs again once
    /// in that round and the session finishes. Reopened for one more round, it waits for that
    /// round's card and then runs once more.
    #[test]
    fn a_session_end_step_runs_again_once_after_a_restart_and_in_a_reopened_round() -> Res<()> {
        use super::super::{delivery::reopen_for_requeued, restore::checkpoint_unit};
        use flow_contracts::{CardExecutionState, SessionCheckpoint, SessionId};
        let plan = || -> Res<Vec<PlannedTurn>> {
            let build = turn("build", 1, json!({ "step_mode": "per_card_loop" }))?;
            Ok(vec![build, at_end("notes", 2, json!({}))?])
        };
        let rounds = NonZeroU32::new(3).ok_or("rounds")?;
        let s = SessionState::new(plan()?, rounds);
        let s = run(s, &[card("A", &[]), EngineEvent::RoundStarted { round: 1 }])?;
        let k = key("build", Some("A"), 1)?;
        let reject = EngineEvent::VerdictGiven {
            key: k.clone(),
            approved: false,
        };
        let s = settle(run(pass(s, &k)?, &[reject])?)?;
        assert_eq!(decide(&s), [EngineCommand::StartRound { round: 2 }]);
        let s = run(s, &[EngineEvent::RoundStarted { round: 2 }])?;
        let s = settle(pass(s, &key("build", Some("A"), 2)?)?)?;
        let notes = key("notes", None, 1)?;
        let live = run(s, &[EngineEvent::TurnStarted { key: notes.clone() }])?;
        let cut = SessionCheckpoint {
            session_id: SessionId::new("ses_1"),
            turn_id: notes.turn_id.clone(),
            card_id: None,
            attempt: notes.attempt,
            state: CardExecutionState::Failed,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            verdict_approved: None,
            ended_by: None,
            round: Some(2),
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: 0,
        };
        // What the store keeps: the round, the completions, the board and the checkpoints.
        let mut s = SessionState::new(plan()?, rounds);
        (s.round, s.completed, s.cards, s.units) =
            (live.round, live.completed, live.cards, live.units);
        s.units.insert(
            (notes.turn_id.clone(), None),
            checkpoint_unit(&cut, 9, false),
        );
        let retry = EngineEvent::TurnRetried {
            turn_id: notes.turn_id,
        };
        let s = run(s, &[retry])?;
        assert_eq!(started(&decide(&s)), [("trn_notes".to_owned(), None, 2)]);
        let s = settle(pass(s, &key("notes", None, 2)?)?)?;
        assert_eq!(decide(&s), [EngineCommand::FinishSession]);
        let reopened = reopen_for_requeued(s).map_err(|e| format!("{e:?}"))?;
        let (s, _) = reopened.ok_or("no round left")?;
        let s = run(s, &[card("B", &[])])?;
        let b = ("trn_build".to_owned(), Some("crd_B".to_owned()), 1);
        assert_eq!(started(&decide(&s)), [b]);
        let s = settle(pass(s, &key("build", Some("B"), 1)?)?)?;
        assert_eq!(started(&decide(&s)), [("trn_notes".to_owned(), None, 3)]);
        let s = settle(pass(s, &key("notes", None, 3)?)?)?;
        assert_eq!(decide(&s), [EngineCommand::FinishSession]);
        Ok(())
    }

    #[test]
    fn a_whole_review_rejection_ends_the_round_and_an_approval_releases_dependents() -> Res<()> {
        let plan = |rounds: u32| -> Res<SessionState> {
            let turns = vec![
                turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
                turn("qa", 2, json!({ "output_kind": "Verdict" }))?,
                turn("ship", 3, json!({}))?,
            ];
            let s = SessionState::new(turns, NonZeroU32::new(rounds).ok_or("rounds")?);
            let s = run(s, &[card("C1", &[]), card("C2", &["C1"])])?;
            let s = run(s, &[EngineEvent::RoundStarted { round: 1 }])?;
            let s = pass(s, &key("impl", Some("C1"), 1)?)?;
            let impl_done = EngineEvent::TurnCompleted {
                turn_id: TurnId::new("trn_impl"),
            };
            run(s, &[impl_done])
        };
        let review = |s: SessionState, attempt: u32, approved: bool| -> Res<SessionState> {
            let k = key("qa", None, attempt)?;
            let s = pass(s, &k)?;
            run(s, &[EngineEvent::VerdictGiven { key: k, approved }])
        };
        // A rejection never completes the review: ship waits, the round ends.
        let next = EngineCommand::StartRound { round: 2 };
        let limit = EngineCommand::EndSession {
            status: SessionStatus::StoppedAtLimit,
        };
        for (rounds, want) in [(1, limit), (2, next)] {
            let s = review(plan(rounds)?, 1, false)?;
            assert_eq!(decide(&s), [want], "{rounds} rounds");
        }
        // An approval releases C1; C2 then runs impl and the review again in the same round.
        let s = review(plan(1)?, 1, true)?;
        let moved = |code: &str| EngineCommand::MoveCard {
            card_id: CardId::new(format!("crd_{code}")),
            to: BoardColumn::Done,
        };
        assert_eq!(decide(&s), [moved("C1")]);
        let to_done = |code: &str| EngineEvent::CardMoved {
            card_id: CardId::new(format!("crd_{code}")),
            to: BoardColumn::Done,
        };
        let s = run(s, &[to_done("C1")])?;
        let impl_c2 = ("trn_impl".into(), Some("crd_C2".into()), 1);
        assert_eq!(started(&decide(&s)), [impl_c2]);
        let s = pass(s, &key("impl", Some("C2"), 1)?)?;
        assert_eq!(started(&decide(&s)), [("trn_qa".into(), None, 2)]);
        let s = review(s, 2, true)?;
        assert_eq!(decide(&s), [moved("C2")]);
        let s = run(s, &[to_done("C2")])?;
        let qa_done = EngineCommand::CompleteTurn {
            turn_id: TurnId::new("trn_qa"),
        };
        assert_eq!(decide(&s), [qa_done]);
        Ok(())
    }

    #[test]
    fn a_rejected_whole_review_still_runs_the_step_after_each_round_for_its_done_cards() -> Res<()>
    {
        let turns = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("qa", 2, json!({ "output_kind": "Verdict" }))?,
            turn("notes", 3, json!({ "segment": "after" }))?,
        ];
        let s = SessionState::new(turns, NonZeroU32::new(2).ok_or("rounds")?);
        let s = run(s, &[card("C1", &[]), card("C2", &["C1"])])?;
        let s = run(s, &[EngineEvent::RoundStarted { round: 1 }])?;
        let s = pass(s, &key("impl", Some("C1"), 1)?)?;
        let impl_done = EngineEvent::TurnCompleted {
            turn_id: TurnId::new("trn_impl"),
        };
        let s = run(s, &[impl_done])?;
        let review = |s: SessionState, attempt: u32, approved: bool| -> Res<SessionState> {
            let k = key("qa", None, attempt)?;
            let s = pass(s, &k)?;
            run(s, &[EngineEvent::VerdictGiven { key: k, approved }])
        };
        // The review passes C1, which goes Done; it rejects C2 on its second look.
        let s = review(s, 1, true)?;
        let to_done = EngineEvent::CardMoved {
            card_id: CardId::new("crd_C1"),
            to: BoardColumn::Done,
        };
        let s = run(s, &[to_done])?;
        let s = pass(s, &key("impl", Some("C2"), 1)?)?;
        let s = review(s, 2, false)?;
        // The round's notes still run for C1 before the next round starts.
        assert_eq!(started(&decide(&s)), [("trn_notes".into(), None, 1)]);
        let s = pass(s, &key("notes", None, 1)?)?;
        let notes_done = EngineEvent::TurnCompleted {
            turn_id: TurnId::new("trn_notes"),
        };
        let s = run(s, &[notes_done])?;
        assert_eq!(decide(&s), [EngineCommand::StartRound { round: 2 }]);
        Ok(())
    }

    #[test]
    fn a_step_at_the_end_waiting_for_the_person_holds_the_round_when_a_card_comes() -> Res<()> {
        let end =
            json!({ "segment": "after", "after_cadence": "session_end", "wait_for_me": true });
        let turns = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("wrap", 2, end)?,
        ];
        let s = SessionState::new(turns, NonZeroU32::new(3).ok_or("rounds")?);
        let s = run(s, &[card("C1", &[])])?;
        let s = run(s, &[EngineEvent::RoundStarted { round: 1 }])?;
        let s = pass(s, &key("impl", Some("C1"), 1)?)?;
        let to_done = EngineEvent::CardMoved {
            card_id: CardId::new("crd_C1"),
            to: BoardColumn::Done,
        };
        let impl_done = EngineEvent::TurnCompleted {
            turn_id: TurnId::new("trn_impl"),
        };
        let s = run(s, &[to_done, impl_done])?;
        let asks = EngineCommand::OpenGate {
            turn_id: TurnId::new("trn_wrap"),
            kind: GateKind::PreTurnWaitForMe,
            card_id: None,
        };
        assert!(decide(&s).contains(&asks), "{:?}", decide(&s));
        let s = run(s, &[opened("g1", "wrap", GateKind::PreTurnWaitForMe)?])?;
        // A card put on the board meanwhile starts no round past the open question.
        let s = run(s, &[card("C2", &[])])?;
        let next = decide(&s);
        let round = |c: &EngineCommand| matches!(c, EngineCommand::StartRound { .. });
        assert!(!next.iter().any(round), "{next:?}");
        Ok(())
    }

    #[test]
    fn an_unreadable_verdict_is_repaired_once_and_never_a_rejection() -> Res<()> {
        use super::super::state::read_verdict;
        use flow_contracts::FlowValue;
        let text = |t: &str| FlowValue::Text(t.to_owned());
        assert_eq!(read_verdict(Some(&text("approved"))), Ok(true));
        assert_eq!(read_verdict(Some(&text("rejected"))), Ok(false));
        let finding = read_verdict(Some(&text("Looks fine to me"))).err();
        let finding = finding.ok_or("an unreadable verdict was read")?;
        let s = sess(
            vec![turn("qa", 1, json!({ "output_kind": "Verdict" }))?],
            &[],
        )?;
        let k = key("qa", None, 1)?;
        let s = run(s, &[EngineEvent::TurnStarted { key: k.clone() }])?;
        let s = run(s, &[EngineEvent::RunFinished { key: k.clone() }])?;
        let unreadable = |check: u32| -> Res<EngineEvent> {
            let record = OutputValidationRecord {
                expected_kind: OutputKind::Verdict,
                delivered_kind: Some(OutputKind::Verdict),
                passed: false,
                errors: vec![finding.clone()],
                attempt: NonZeroU32::new(check).ok_or("check 0")?,
            };
            Ok(EngineEvent::OutputChecked {
                key: k.clone(),
                record,
            })
        };
        let s = run(s, &[unreadable(1)?])?;
        assert!(matches!(
            decide(&s).as_slice(),
            [EngineCommand::RepairOutput { .. }]
        ));
        assert!(s.verdicts.is_empty(), "no verdict was given");
        let s = run(
            s,
            &[EngineEvent::RunFinished { key: k.clone() }, unreadable(2)?],
        )?;
        assert_eq!(decide(&s), [hold(s.turn(&k.turn_id), HoldReason::Failed)]);
        Ok(())
    }

    fn verdict(s: SessionState, k: &UnitKey, approved: bool) -> Res<SessionState> {
        let s = pass(s, k)?;
        run(
            s,
            &[EngineEvent::VerdictGiven {
                key: k.clone(),
                approved,
            }],
        )
    }

    fn gate_open(turn: &str, code: &str) -> EngineCommand {
        EngineCommand::OpenGate {
            turn_id: TurnId::new(format!("trn_{turn}")),
            kind: GateKind::ApproveCard,
            card_id: Some(CardId::new(format!("crd_{code}"))),
        }
    }

    fn to_done(code: &str) -> EngineCommand {
        EngineCommand::MoveCard {
            card_id: CardId::new(format!("crd_{code}")),
            to: BoardColumn::Done,
        }
    }

    /// A step that declares a card gate opens one gate per card as soon as its unit succeeded,
    /// whatever its loop said, and never one for the whole turn; the card stays off Done until
    /// its gate approves it (also when its loop did not pass); the step completes once each
    /// card was approved.
    #[test]
    fn a_card_gate_holds_each_card_off_done_until_approved() -> Res<()> {
        let gated = json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } });
        let s = sess(
            vec![turn("impl", 1, gated.clone())?],
            &[card("C1", &[]), card("C2", &[])],
        )?;
        let s = verdict(s, &key("impl", Some("C1"), 1)?, true)?;
        let cmds = decide(&s);
        assert!(cmds.contains(&gate_open("impl", "C1")), "{cmds:?}");
        assert!(!cmds.contains(&to_done("C1")), "QA approved is not Done");
        let s = run(s, &[card_opened("g1", "impl", "C1")?])?;
        let s = verdict(s, &key("impl", Some("C2"), 1)?, false)?;
        let impl_turn = s.turns.first().cloned().ok_or("impl")?;
        let held = hold(Some(&impl_turn), HoldReason::Gate(GateId::new("g1")));
        assert_eq!(decide(&s), [gate_open("impl", "C2"), held]);
        let s = run(s, &[card_opened("g2", "impl", "C2")?])?;
        let s = run(s, &[decided("g1", 1, GateDecision::Approve)?])?;
        let held = hold(Some(&impl_turn), HoldReason::Gate(GateId::new("g2")));
        assert_eq!(decide(&s), [to_done("C1"), held]);
        let s = run(s, &[decided("g2", 1, GateDecision::Approve)?])?;
        let complete = EngineCommand::CompleteTurn {
            turn_id: impl_turn.turn_id.clone(),
        };
        assert_eq!(decide(&s), [to_done("C1"), to_done("C2"), complete.clone()]);
        // A card deferred behind a card left out of the session does not keep the step open.
        let left_out = EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new("crd_D"),
                code: "D".into(),
                depends_on_codes: Vec::new(),
                column: BoardColumn::Backlog,
                selected: false,
                kind: CardKind::Work,
                chat_draft: false,
            },
        };
        let cards = [card("C1", &[]), left_out, card("C3", &["D"])];
        let s = sess(vec![turn("impl", 1, gated)?], &cards)?;
        let s = pass(s, &key("impl", Some("C1"), 1)?)?;
        let approve = decided("g1", 1, GateDecision::Approve)?;
        let s = run(s, &[card_opened("g1", "impl", "C1")?, approve])?;
        assert_eq!(decide(&s), [to_done("C1"), complete]);
        Ok(())
    }

    /// A card its loop did not pass still goes on to the step that declares the card gate; the
    /// step before completes once every card left it; a send back at one card's gate runs every
    /// per-card unit of that card again (its turns open again) and touches no other card.
    #[test]
    fn a_card_not_passed_waits_at_the_later_card_gate_and_a_send_back_reruns_only_it() -> Res<()> {
        let gated = json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } });
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("review", 2, gated)?,
        ];
        let s = sess(plan, &[card("C1", &[]), card("C2", &[])])?;
        let s = verdict(s, &key("impl", Some("C1"), 1)?, false)?;
        let review_c1 = ("trn_review".into(), Some("crd_C1".into()), 1);
        assert!(
            started(&decide(&s)).contains(&review_c1),
            "not passed goes on"
        );
        let s = verdict(s, &key("impl", Some("C2"), 1)?, true)?;
        let impl_id = TurnId::new("trn_impl");
        let complete = EngineCommand::CompleteTurn {
            turn_id: impl_id.clone(),
        };
        assert!(decide(&s).contains(&complete));
        let s = run(s, &[EngineEvent::TurnCompleted { turn_id: impl_id }])?;
        let s = pass(s, &key("review", Some("C1"), 1)?)?;
        let s = pass(s, &key("review", Some("C2"), 1)?)?;
        let opened = [
            card_opened("g1", "review", "C1")?,
            card_opened("g2", "review", "C2")?,
        ];
        let s = run(s, &opened)?;
        let back = GateDecision::SendBack {
            note: "again".into(),
        };
        let s = run(s, &[decided("g1", 1, back)?])?;
        let impl_turn = s.turns.first().cloned().ok_or("impl")?;
        assert!(!s.is_completed(&impl_turn), "the turn opens again");
        let phase = |t: &str, c: &str| {
            let card = CardId::new(format!("crd_{c}"));
            s.current_unit(&TurnId::new(format!("trn_{t}")), Some(&card))
                .map(|u| u.phase.clone())
        };
        assert_eq!(phase("impl", "C1"), Some(UnitPhase::Retry));
        assert_eq!(phase("review", "C1"), Some(UnitPhase::Retry));
        assert_eq!(phase("impl", "C2"), Some(UnitPhase::Succeeded));
        assert_eq!(phase("review", "C2"), Some(UnitPhase::Succeeded));
        // The gated step waits for the rework: no start for C1 and no new gate meanwhile; C2's
        // gate is shown waiting, also while the rework runs (in another step).
        let rework = key("impl", Some("C1"), 2)?;
        let review_turn = s.turns.get(1).cloned().ok_or("review")?;
        let g2 = hold(Some(&review_turn), HoldReason::Gate(GateId::new("g2")));
        let start = EngineCommand::StartTurn {
            key: rework.clone(),
            step_id: impl_turn.step.id.clone(),
            round: 1,
        };
        assert_eq!(decide(&s), [start, g2.clone()]);
        let s = run(
            s,
            &[EngineEvent::TurnStarted {
                key: rework.clone(),
            }],
        )?;
        assert_eq!(decide(&s), [g2]);
        // The rework ends not passed again; only then the gated step runs C1 again.
        let s = run(
            s,
            &[
                EngineEvent::RunFinished {
                    key: rework.clone(),
                },
                checked(&rework, true, 1)?,
                EngineEvent::VerdictGiven {
                    key: rework,
                    approved: false,
                },
            ],
        )?;
        let cmds = decide(&s);
        assert_eq!(
            started(&cmds),
            [("trn_review".into(), Some("crd_C1".into()), 2)]
        );
        assert!(!cmds.contains(&gate_open("review", "C1")), "{cmds:?}");
        let s = pass(s, &key("review", Some("C1"), 2)?)?;
        assert!(decide(&s).contains(&gate_open("review", "C1")));
        // Approving the card its loop did not pass approves it: it goes Done.
        let approve = decided("g3", 1, GateDecision::Approve)?;
        let s = run(s, &[card_opened("g3", "review", "C1")?, approve])?;
        assert!(decide(&s).contains(&to_done("C1")));
        Ok(())
    }

    /// A per-card step starts only the cards the step before it approved, also once that step
    /// completed: when a person retries a card of the later step after a whole review let other
    /// cards in, and while another card still runs in the later step.
    #[test]
    fn a_later_per_card_step_starts_only_cards_the_step_before_approved() -> Res<()> {
        let per_card = json!({ "step_mode": "per_card_loop" });
        let review = json!({ "output_kind": "Verdict" });
        let plan = vec![
            turn("impl", 1, per_card.clone())?,
            turn("test", 2, per_card.clone())?,
            turn("review", 3, review)?,
        ];
        let s = sess(
            plan,
            &[card("A", &[]), card("B", &["A"]), card("C", &["A"])],
        )?;
        let s = pass(s, &key("impl", Some("A"), 1)?)?;
        let s = pass(s, &key("test", Some("A"), 1)?)?;
        let complete = |t: &str| EngineEvent::TurnCompleted {
            turn_id: TurnId::new(format!("trn_{t}")),
        };
        let s = run(s, &[complete("impl"), complete("test")])?;
        let s = verdict(s, &key("review", None, 1)?, true)?;
        let a_done = EngineEvent::CardMoved {
            card_id: CardId::new("crd_A"),
            to: BoardColumn::Done,
        };
        let s = run(s, &[a_done])?;
        let s = pass(s, &key("impl", Some("B"), 1)?)?;
        let s = verdict(s, &key("impl", Some("C"), 1)?, false)?;
        let t = key("test", Some("B"), 1)?;
        let finished = EngineEvent::RunFinished { key: t.clone() };
        let failing = [
            EngineEvent::TurnStarted { key: t.clone() },
            finished.clone(),
            checked(&t, false, 1)?,
            finished,
            checked(&t, false, 2)?,
            EngineEvent::TurnRetried {
                turn_id: t.turn_id.clone(),
            },
        ];
        let s = run(s, &failing)?;
        assert_eq!(
            started(&decide(&s)),
            [("trn_test".into(), Some("crd_B".into()), 2)]
        );
        // With no review: C1 not passed in impl never starts test once impl completed.
        let plan = vec![
            turn("impl", 1, per_card.clone())?,
            turn("test", 2, per_card)?,
        ];
        let s = sess(plan, &[card("C1", &[]), card("C2", &[])])?;
        let s = verdict(s, &key("impl", Some("C1"), 1)?, false)?;
        let s = pass(s, &key("impl", Some("C2"), 1)?)?;
        let c2 = key("test", Some("C2"), 1)?;
        let s = run(s, &[EngineEvent::TurnStarted { key: c2 }, complete("impl")])?;
        assert_eq!(started(&decide(&s)), []);
        Ok(())
    }

    /// Starts one attempt and fails its output check twice: it fails for good.
    fn fail(s: SessionState, k: &UnitKey) -> Res<SessionState> {
        let started = EngineEvent::TurnStarted { key: k.clone() };
        let finished = EngineEvent::RunFinished { key: k.clone() };
        let (first, second) = (checked(k, false, 1)?, checked(k, false, 2)?);
        run(s, &[started, finished.clone(), first, finished, second])
    }

    /// A card whose run asked frees its place at once and the other card goes on; the turn
    /// waits for the answers only when nothing else of it starts or runs (a failure of its own
    /// is shown instead), a step's own questions hold it too, and the answers start the unit's
    /// next attempt.
    #[test]
    fn a_unit_that_asked_frees_its_place_waits_only_when_nothing_moves_and_resumes() -> Res<()> {
        let one_at_once = json!({ "step_mode": "per_card_loop", "max_parallel_cards": 1 });
        let plan = vec![turn("impl", 1, one_at_once)?];
        let s = sess(plan.clone(), &[card("C1", &[]), card("C2", &[])])?;
        let (c1, c2) = (key("impl", Some("C1"), 1)?, key("impl", Some("C2"), 1)?);
        let asked = |k: &UnitKey| EngineEvent::QuestionsAsked { key: k.clone() };
        let s = run(
            s,
            &[EngineEvent::TurnStarted { key: c1.clone() }, asked(&c1)],
        )?;
        let start =
            |card: &str, attempt| vec![("trn_impl".to_owned(), Some(card.to_owned()), attempt)];
        assert_eq!(started(&decide(&s)), start("crd_C2", 1));
        let waits = hold(plan.first(), HoldReason::Answers(vec!["C1".to_owned()]));
        let done = EngineEvent::CardMoved {
            card_id: CardId::new("crd_C2"),
            to: BoardColumn::Done,
        };
        let c2_done = run(pass(s.clone(), &c2)?, &[done])?;
        // (what C2 did, what the session does)
        for (state, want) in [
            (
                run(s.clone(), &[EngineEvent::TurnStarted { key: c2.clone() }])?,
                vec![],
            ),
            (c2_done.clone(), vec![waits]),
            (fail(s, &c2)?, vec![hold(plan.first(), HoldReason::Failed)]),
        ] {
            assert_eq!(decide(&state), want);
        }
        let spec = sess(vec![turn("spec", 1, json!({}))?], &[])?;
        let k = key("spec", None, 1)?;
        let spec = run(
            spec,
            &[EngineEvent::TurnStarted { key: k.clone() }, asked(&k)],
        )?;
        let own = hold(spec.turns.first(), HoldReason::Answers(Vec::new()));
        assert_eq!(decide(&spec), [own]);
        // Only a unit that waits takes answers, and only a run going on can ask.
        let answered = EngineEvent::QuestionsAnswered {
            turn_id: c1.turn_id.clone(),
            card_id: c1.card_id.clone(),
        };
        let s = run(c2_done, std::slice::from_ref(&answered))?;
        assert_eq!(started(&decide(&s)), start("crd_C1", 2));
        assert_eq!(
            apply(s, &answered),
            Err(ApplyError::UnexpectedUnit(c1.clone()))
        );
        let s = pass(sess(plan.clone(), &[card("C1", &[])])?, &c1)?;
        assert_eq!(
            apply(s, &asked(&c1)),
            Err(ApplyError::UnexpectedUnit(c1.clone()))
        );
        // A repair run may ask too.
        let finished = EngineEvent::RunFinished { key: c1.clone() };
        let to_repair = [EngineEvent::TurnStarted { key: c1.clone() }, finished];
        let s = run(sess(plan, &[card("C1", &[])])?, &to_repair)?;
        let s = run(s, &[checked(&c1, false, 1)?, asked(&c1)])?;
        let phase = s.current_unit(&c1.turn_id, c1.card_id.as_ref());
        assert_eq!(phase.map(|u| &u.phase), Some(&UnitPhase::Asked));
        Ok(())
    }

    /// After a send back at a card's gate, the rework fails for good: the session shows the
    /// failure beside the other card's gate that waits (both gates waiting before is no stop).
    /// A rework that asks opens its step again: it waits for the answer, and is never blocked.
    #[test]
    fn a_failed_rework_after_a_card_gate_send_back_is_shown() -> Res<()> {
        let gated = json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } });
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("review", 2, gated)?,
        ];
        let s = sess(plan, &[card("C1", &[]), card("C2", &[])])?;
        let s = pass(s, &key("impl", Some("C1"), 1)?)?;
        let s = pass(s, &key("impl", Some("C2"), 1)?)?;
        let impl_id = TurnId::new("trn_impl");
        let s = run(s, &[EngineEvent::TurnCompleted { turn_id: impl_id }])?;
        let s = pass(s, &key("review", Some("C1"), 1)?)?;
        let s = pass(s, &key("review", Some("C2"), 1)?)?;
        let opened = [
            card_opened("g1", "review", "C1")?,
            card_opened("g2", "review", "C2")?,
        ];
        let s = run(s, &opened)?;
        let (impl_turn, review) = (s.turns.first().cloned(), s.turns.get(1).cloned());
        let gate = |id: &str| hold(review.as_ref(), HoldReason::Gate(GateId::new(id)));
        assert_eq!(decide(&s), [gate("g1"), gate("g2")]);
        let back = GateDecision::SendBack {
            note: "again".into(),
        };
        let s = run(s, &[decided("g2", 1, back)?])?;
        let rework = key("impl", Some("C2"), 2)?;
        let failed = hold(impl_turn.as_ref(), HoldReason::Failed);
        let started = EngineEvent::TurnStarted {
            key: rework.clone(),
        };
        let asked = EngineEvent::QuestionsAsked {
            key: rework.clone(),
        };
        let waits = hold(impl_turn.as_ref(), HoldReason::Answers(vec!["C2".into()]));
        let c1 = CardId::new("crd_C1");
        let approve = decided("g1", 1, GateDecision::Approve)?;
        let to_done = EngineEvent::CardMoved {
            card_id: c1,
            to: BoardColumn::Done,
        };
        // (the rework's end, the session while C1's gate waits, and once C1 is Done)
        for (s, waiting, alone) in [
            (
                fail(s.clone(), &rework)?,
                [gate("g1"), failed.clone()],
                failed,
            ),
            (
                run(s, &[started, asked])?,
                [waits.clone(), gate("g1")],
                waits,
            ),
        ] {
            assert_eq!(decide(&s), waiting);
            let s = run(s, &[approve.clone(), to_done.clone()])?;
            assert_eq!(decide(&s), [alone]);
        }
        Ok(())
    }

    /// A unit of the gated step that fails for good while another card waits at that step's
    /// gate: the turn gets one hold, the failure, and deciding again gives the same answer.
    #[test]
    fn a_failure_and_a_card_gate_on_one_turn_give_one_hold() -> Res<()> {
        let gated = json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } });
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("review", 2, gated)?,
        ];
        let s = sess(plan, &[card("C1", &[]), card("C2", &[])])?;
        let s = pass(s, &key("impl", Some("C1"), 1)?)?;
        let s = pass(s, &key("impl", Some("C2"), 1)?)?;
        let impl_id = TurnId::new("trn_impl");
        let s = run(s, &[EngineEvent::TurnCompleted { turn_id: impl_id }])?;
        let s = pass(s, &key("review", Some("C1"), 1)?)?;
        let s = run(s, &[card_opened("g1", "review", "C1")?])?;
        let s = fail(s, &key("review", Some("C2"), 1)?)?;
        let failed = hold(s.turns.get(1), HoldReason::Failed);
        assert_eq!(decide(&s), [failed]);
        assert_eq!(decide(&s), decide(&s));
        Ok(())
    }

    /// A card whose unit failed holds its step for a retry until it is Blocked; once Blocked it
    /// holds nothing: the step completes and the whole review covers the other card only. With
    /// nothing else left the session never finishes over it: it waits, naming it, on the last
    /// per-card step (asked the same on every pass) until the person returns it to the Backlog,
    /// and the next round takes it up. With every card Blocked, the hold names them all.
    #[test]
    fn a_blocked_card_leaves_its_step_and_the_session_goes_on() -> Res<()> {
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("qa", 2, json!({ "output_kind": "Verdict" }))?,
        ];
        let rounds = NonZeroU32::new(2).ok_or("two rounds")?;
        let cards = [
            card("C1", &[]),
            card("C2", &[]),
            EngineEvent::RoundStarted { round: 1 },
        ];
        let s = run(SessionState::new(plan, rounds), &cards)?;
        let s = pass(s, &key("impl", Some("C1"), 1)?)?;
        let s = fail(s, &key("impl", Some("C2"), 1)?)?;
        assert_eq!(decide(&s), [hold(s.turns.first(), HoldReason::Failed)]);
        let blocked = EngineEvent::CardMoved {
            card_id: CardId::new("crd_C2"),
            to: BoardColumn::Blocked,
        };
        let s = run(s, &[blocked])?;
        let impl_id = TurnId::new("trn_impl");
        // Asked to run again (a retry, a send back at a review node), it holds the step.
        let retried = EngineEvent::TurnRetried {
            turn_id: impl_id.clone(),
        };
        let again = run(s.clone(), &[retried])?;
        assert_eq!(
            started(&decide(&again)),
            [("trn_impl".into(), Some("crd_C2".into()), 2)]
        );
        let complete = |t: &TurnId| EngineCommand::CompleteTurn { turn_id: t.clone() };
        assert_eq!(decide(&s), [complete(&impl_id)]);
        let s = run(s, &[EngineEvent::TurnCompleted { turn_id: impl_id }])?;
        assert_eq!(started(&decide(&s)), [("trn_qa".into(), None, 1)]);
        let s = verdict(s, &key("qa", None, 1)?, true)?;
        assert_eq!(decide(&s), [to_done("C1")]);
        let c1_done = EngineEvent::CardMoved {
            card_id: CardId::new("crd_C1"),
            to: BoardColumn::Done,
        };
        let s = run(s, &[c1_done])?;
        let qa = TurnId::new("trn_qa");
        assert_eq!(decide(&s), [complete(&qa)]);
        let s = run(s, &[EngineEvent::TurnCompleted { turn_id: qa }])?;
        let named = |codes: &[&str]| {
            let codes = codes.iter().map(|c| (*c).to_owned()).collect();
            hold(s.turns.first(), HoldReason::BlockedCards(codes))
        };
        assert_eq!(decide(&s), [named(&["C2"])]);
        assert_eq!(decide(&s), [named(&["C2"])]);
        let c2 = CardId::new("crd_C2");
        let s = run(s, &[EngineEvent::CardReturned { card_id: c2 }])?;
        assert_eq!(decide(&s), [EngineCommand::StartRound { round: 2 }]);
        let s = run(s, &[EngineEvent::RoundStarted { round: 2 }])?;
        assert_eq!(
            started(&decide(&s)),
            [("trn_impl".into(), Some("crd_C2".into()), 2)]
        );
        // Every card Blocked: the step completes, then the hold names both.
        let impl_turn = turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?;
        let s = sess(vec![impl_turn], &[card("C1", &[]), card("C2", &[])])?;
        let s = fail(s, &key("impl", Some("C1"), 1)?)?;
        let s = fail(s, &key("impl", Some("C2"), 1)?)?;
        let to_blocked = |code: &str| EngineEvent::CardMoved {
            card_id: CardId::new(format!("crd_{code}")),
            to: BoardColumn::Blocked,
        };
        let s = run(s, &[to_blocked("C1"), to_blocked("C2")])?;
        let impl_id = TurnId::new("trn_impl");
        assert_eq!(decide(&s), [complete(&impl_id)]);
        let s = run(s, &[EngineEvent::TurnCompleted { turn_id: impl_id }])?;
        let both = HoldReason::BlockedCards(vec!["C1".into(), "C2".into()]);
        assert_eq!(decide(&s), [hold(s.turns.first(), both)]);
        Ok(())
    }

    /// With no card gate, a review node sends work back (what the driver's `rerun_sent_back`
    /// does: the units fed to it and its own unit wait to run again, the feeding turn opens
    /// again) and the rework fails for good: its turn is held as failed, never left silent.
    #[test]
    fn a_failed_rework_after_a_review_node_send_back_is_shown() -> Res<()> {
        let per_card = json!({ "step_mode": "per_card_loop" });
        // The reviewing step: a whole review, or a second per-card step reviewing C1.
        for (review, card_id) in [
            (json!({ "output_kind": "Verdict" }), None),
            (per_card.clone(), Some("C1")),
        ] {
            let plan = vec![
                turn("impl", 1, per_card.clone())?,
                turn("review", 2, review)?,
            ];
            let s = pass(
                sess(plan, &[card("C1", &[])])?,
                &key("impl", Some("C1"), 1)?,
            )?;
            let impl_id = TurnId::new("trn_impl");
            let s = run(
                s,
                &[EngineEvent::TurnCompleted {
                    turn_id: impl_id.clone(),
                }],
            )?;
            let mut s = fail(s, &key("review", card_id, 1)?)?;
            s.completed.remove(&impl_id);
            let fed = [
                (impl_id, Some(CardId::new("crd_C1"))),
                (
                    TurnId::new("trn_review"),
                    card_id.map(|c| CardId::new(format!("crd_{c}"))),
                ),
            ];
            for slot in &fed {
                let unit = s.units.get_mut(slot).ok_or("unit")?;
                unit.phase = UnitPhase::Retry;
            }
            assert_eq!(
                started(&decide(&s)),
                [("trn_impl".into(), Some("crd_C1".into()), 2)]
            );
            let s = fail(s, &key("impl", Some("C1"), 2)?)?;
            let failed = hold(s.turns.first(), HoldReason::Failed);
            assert_eq!(decide(&s), [failed], "review card {card_id:?}");
        }
        Ok(())
    }

    /// A card went Done after the per-card step; then a review node of a whole step that hands
    /// in no verdict sends work back, and the Done card's unit is left waiting to run again (as
    /// an older driver did). The per-card turn completes once and `decide` settles: the review
    /// step runs again, never a second completion of the per-card turn.
    #[test]
    fn a_send_back_after_a_card_went_done_settles() -> Res<()> {
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("review", 2, json!({}))?,
        ];
        let s = pass(
            sess(plan, &[card("C1", &[])])?,
            &key("impl", Some("C1"), 1)?,
        )?;
        let impl_id = TurnId::new("trn_impl");
        let done = EngineEvent::CardMoved {
            card_id: CardId::new("crd_C1"),
            to: BoardColumn::Done,
        };
        let completed = EngineEvent::TurnCompleted {
            turn_id: impl_id.clone(),
        };
        let s = run(s, &[done, completed.clone()])?;
        let mut s = fail(s, &key("review", None, 1)?)?;
        s.completed.remove(&impl_id);
        for slot in [
            (impl_id.clone(), Some(CardId::new("crd_C1"))),
            (TurnId::new("trn_review"), None),
        ] {
            s.units.get_mut(&slot).ok_or("unit")?.phase = UnitPhase::Retry;
        }
        let complete = EngineCommand::CompleteTurn { turn_id: impl_id };
        assert_eq!(decide(&s), std::slice::from_ref(&complete));
        let s = run(s, &[completed])?;
        let again = decide(&s);
        assert!(!again.contains(&complete), "completed twice: {again:?}");
        assert_eq!(
            started(&again),
            [("trn_review".into(), None, 2)],
            "{again:?}"
        );
        assert_eq!(decide(&s), again);
        Ok(())
    }

    /// What the driver's `exec` reads before completing a turn: a completion already recorded
    /// this round, also while a card sent back at a later gate reopens the turn, is no
    /// progress; a turn whose completion was taken back (a review node's send back) is not.
    #[test]
    fn a_completion_already_recorded_is_no_progress() -> Res<()> {
        let gated = json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } });
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("review", 2, gated)?,
        ];
        let s = pass(
            sess(plan, &[card("C1", &[])])?,
            &key("impl", Some("C1"), 1)?,
        )?;
        let impl_id = TurnId::new("trn_impl");
        assert!(!s.completed_this_round(&impl_id));
        let completed = EngineEvent::TurnCompleted {
            turn_id: impl_id.clone(),
        };
        let s = pass(run(s, &[completed])?, &key("review", Some("C1"), 1)?)?;
        let back = GateDecision::SendBack {
            note: "again".into(),
        };
        let mut s = run(
            s,
            &[card_opened("g1", "review", "C1")?, decided("g1", 1, back)?],
        )?;
        let impl_turn = s.turns.first().cloned().ok_or("impl")?;
        assert!(!s.is_completed(&impl_turn), "the open card reopens it");
        assert!(s.completed_this_round(&impl_id));
        s.completed.remove(&impl_id);
        assert!(!s.completed_this_round(&impl_id));
        Ok(())
    }

    /// A per-card check (verdict), then a per-card build whose review node the check feeds, then
    /// a whole review. C2 (which needs C1) runs through both on re-entry while the build stays
    /// completed; a person sends C2 back at the build's node (the check reopens, the build's unit
    /// of C2 waits to run again) and the check's rerun rejects C2. The build does not reopen for
    /// a card the next round takes: the review completes, then the round ends at its limit.
    #[test]
    fn a_card_the_check_rejects_after_a_send_back_does_not_reopen_the_build() -> Res<()> {
        let per_card = json!({ "step_mode": "per_card_loop" });
        let plan = vec![
            turn(
                "qa",
                1,
                json!({ "step_mode": "per_card_loop", "output_kind": "Verdict" }),
            )?,
            turn("build", 2, per_card)?,
            turn("review", 3, json!({ "output_kind": "Verdict" }))?,
        ];
        let s = sess(plan, &[card("C1", &[]), card("C2", &["C1"])])?;
        let s = verdict(s, &key("qa", Some("C1"), 1)?, true)?;
        let s = pass(s, &key("build", Some("C1"), 1)?)?;
        let (qa, build) = (TurnId::new("trn_qa"), TurnId::new("trn_build"));
        let complete = |t: &TurnId| EngineEvent::TurnCompleted { turn_id: t.clone() };
        let s = run(s, &[complete(&qa), complete(&build)])?;
        let s = verdict(s, &key("review", None, 1)?, true)?;
        assert_eq!(decide(&s), [to_done("C1")]);
        let c1_done = EngineEvent::CardMoved {
            card_id: CardId::new("crd_C1"),
            to: BoardColumn::Done,
        };
        let s = run(s, &[c1_done])?;
        let s = verdict(s, &key("qa", Some("C2"), 1)?, true)?;
        let mut s = pass(s, &key("build", Some("C2"), 1)?)?;
        // What `rerun_sent_back` writes for the send back of C2 at the build's node.
        s.completed.remove(&qa);
        for t in [&qa, &build] {
            let slot = (t.clone(), Some(CardId::new("crd_C2")));
            s.units.get_mut(&slot).ok_or("unit")?.phase = UnitPhase::Retry;
        }
        assert_eq!(
            started(&decide(&s)),
            [("trn_qa".into(), Some("crd_C2".into()), 2)]
        );
        let s = verdict(s, &key("qa", Some("C2"), 2)?, false)?;
        assert_eq!(
            decide(&s),
            [EngineCommand::CompleteTurn {
                turn_id: qa.clone()
            }]
        );
        let s = run(s, &[complete(&qa)])?;
        let review = TurnId::new("trn_review");
        let out = decide(&s);
        assert_eq!(
            out,
            [EngineCommand::CompleteTurn {
                turn_id: review.clone()
            }]
        );
        assert_eq!(decide(&s), out);
        let s = run(s, &[complete(&review)])?;
        let end = EngineCommand::EndSession {
            status: SessionStatus::StoppedAtLimit,
        };
        assert_eq!(decide(&s), [end]);
        Ok(())
    }

    fn int_card(code: &str) -> EngineEvent {
        EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new(format!("crd_{code}")),
                code: code.to_owned(),
                depends_on_codes: Vec::new(),
                column: BoardColumn::InProgress,
                selected: true,
                kind: CardKind::Integration,
                chat_draft: false,
            },
        }
    }

    fn follow_up(code: &str) -> EngineEvent {
        EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new(format!("crd_{code}")),
                code: code.to_owned(),
                depends_on_codes: Vec::new(),
                column: BoardColumn::Backlog,
                selected: true,
                kind: CardKind::FollowUp,
                chat_draft: false,
            },
        }
    }

    fn int_sess(
        rounds: u32,
        int_extra: serde_json::Value,
        cards: &[EngineEvent],
    ) -> Res<SessionState> {
        let plan = vec![
            turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
            turn("int", 2, int_extra)?,
        ];
        let mut s = SessionState::new(plan, NonZeroU32::new(rounds).ok_or("rounds")?);
        s.set_integration_step(Some(&StepId::from("int")));
        let s = run(s, cards)?;
        run(s, &[EngineEvent::RoundStarted { round: 1 }])
    }

    #[test]
    fn integration_step_waits_for_due_passes_over_without_done_and_cleans_its_card() -> Res<()> {
        let impl_id = TurnId::new("trn_impl");
        let int_id = TurnId::new("trn_int");
        let complete = |t: &TurnId| EngineEvent::TurnCompleted { turn_id: t.clone() };
        // Verdict integration step does not block per-card work from going Done; an Integration
        // card on the board never enters the per-card line.
        let s = int_sess(
            1,
            json!({ "output_kind": "Verdict" }),
            &[card("C1", &[]), int_card("PRE")],
        )?;
        assert_eq!(
            started(&decide(&s)),
            [("trn_impl".into(), Some("crd_C1".into()), 1)]
        );
        let s = pass(s, &key("impl", Some("C1"), 1)?)?;
        let s = run(s, &[complete(&impl_id)])?;
        // C1 is not Done yet: integration neither starts nor passes over.
        assert_eq!(decide(&s), [to_done("C1")]);
        let s = run(
            s,
            &[EngineEvent::CardMoved {
                card_id: CardId::new("crd_C1"),
                to: BoardColumn::Done,
            }],
        )?;
        // Once C1 is Done, integration starts as a whole unit.
        assert_eq!(started(&decide(&s)), [("trn_int".into(), None, 1)]);
        let k = key("int", None, 1)?;
        let s = run(s, &[int_card("I1")])?;
        let s = pass(s, &k)?;
        // Without IntegrationEnded, a succeeded integration unit never counts as Clean.
        assert!(!decide(&s).contains(&to_done("I1")));
        let s_clean = run(
            s,
            &[EngineEvent::IntegrationEnded {
                key: k,
                end: IntegrationEnd::Clean,
            }],
        )?;
        assert_eq!(decide(&s_clean), [to_done("I1")]);
        let done_i1 = EngineEvent::CardMoved {
            card_id: CardId::new("crd_I1"),
            to: BoardColumn::Done,
        };
        let state = run(s_clean, &[done_i1])?;
        assert_eq!(
            decide(&state),
            [EngineCommand::CompleteTurn {
                turn_id: int_id.clone()
            }]
        );
        let state = run(state, &[complete(&int_id)])?;
        assert_eq!(decide(&state), [EngineCommand::FinishSession]);
        // Round where no card went Done (returned to Backlog): integration is passed over.
        let s = int_sess(
            2,
            json!({ "output_kind": "Verdict", "gate": { "kind": "approve_output" } }),
            &[card("C1", &[])],
        )?;
        let s = run(
            s,
            &[
                EngineEvent::CardReturned {
                    card_id: CardId::new("crd_C1"),
                },
                complete(&impl_id),
            ],
        )?;
        assert_eq!(
            decide(&s),
            [EngineCommand::CompleteTurn {
                turn_id: int_id.clone()
            }]
        );
        let s = run(s, &[complete(&int_id)])?;
        assert_eq!(decide(&s), [EngineCommand::StartRound { round: 2 }]);
        Ok(())
    }

    #[test]
    fn integration_fixes_open_card_gate_support_send_back_approval_and_yolo() -> Res<()> {
        use super::super::yolo::{YoloContext, auto_decide};
        use flow_contracts::YoloConfig;
        let impl_id = TurnId::new("trn_impl");
        let int_id = TurnId::new("trn_int");
        let complete = |t: &TurnId| EngineEvent::TurnCompleted { turn_id: t.clone() };
        // Whatever gate the integration step declares, FixesToReview opens ApproveCard on I1.
        for extra in [
            json!({ "output_kind": "Verdict" }),
            json!({ "output_kind": "Verdict", "gate": { "kind": "approve_output" } }),
            json!({ "output_kind": "Verdict", "gate": { "kind": "approve_fix" } }),
        ] {
            let s = int_sess(1, extra, &[card("C1", &[])])?;
            let s = pass(s, &key("impl", Some("C1"), 1)?)?;
            let s = run(
                s,
                &[
                    EngineEvent::CardMoved {
                        card_id: CardId::new("crd_C1"),
                        to: BoardColumn::Done,
                    },
                    complete(&impl_id),
                    int_card("I1"),
                ],
            )?;
            let k1 = key("int", None, 1)?;
            let s = pass(s, &k1)?;
            let s = run(
                s,
                &[
                    EngineEvent::IntegrationEnded {
                        key: k1,
                        end: IntegrationEnd::FixesToReview,
                    },
                    EngineEvent::CardMoved {
                        card_id: CardId::new("crd_I1"),
                        to: BoardColumn::HumanReview,
                    },
                ],
            )?;
            assert_eq!(decide(&s), [gate_open("int", "I1")]);
            let s = run(s, &[card_opened("g1", "int", "I1")?])?;
            let int_turn = s.turns.get(1).cloned().ok_or("int")?;
            assert_eq!(
                decide(&s),
                [hold(Some(&int_turn), HoldReason::Gate(GateId::new("g1")))]
            );
            // Send back starts attempt 2 of the integration whole unit (per-card stays done).
            let back = GateDecision::SendBack {
                note: "fix lint".into(),
            };
            let sent = run(s.clone(), &[decided("g1", 1, back)?])?;
            assert_eq!(started(&decide(&sent)), [("trn_int".into(), None, 2)]);
            // Approval moves I1 to Done and completes the step only once I1 is Done.
            let approved = run(s.clone(), &[decided("g1", 1, GateDecision::Approve)?])?;
            assert_eq!(decide(&approved), [to_done("I1")]);
            let done = run(
                approved,
                &[EngineEvent::CardMoved {
                    card_id: CardId::new("crd_I1"),
                    to: BoardColumn::Done,
                }],
            )?;
            assert_eq!(
                decide(&done),
                [EngineCommand::CompleteTurn {
                    turn_id: int_id.clone()
                }]
            );
            // YOLO resolves the integration gate as any card gate.
            let cfg = YoloConfig {
                auto_resolve_gates: Some(vec![GateKind::ApproveCard]),
                auto_answer_questions: None,
            };
            let blocked_ctx = YoloContext {
                config: cfg.clone(),
                ..YoloContext::default()
            };
            let blocked = auto_decide(s.clone(), &blocked_ctx).map_err(|e| format!("{e:?}"))?;
            assert_eq!(blocked.held, [CardId::new("crd_I1")]);
            assert_eq!(
                blocked.commands,
                [EngineCommand::BlockSession {
                    blocked_by: vec![CardId::new("crd_I1")]
                }]
            );
            let pass_ctx = YoloContext {
                config: cfg,
                qa_passed: [CardId::new("crd_I1")].into_iter().collect(),
                ..YoloContext::default()
            };
            let ok = auto_decide(s, &pass_ctx).map_err(|e| format!("{e:?}"))?;
            assert_eq!(ok.auto_approved, [CardId::new("crd_I1")]);
            assert_eq!(ok.commands, [to_done("I1")]);
        }
        Ok(())
    }

    #[test]
    fn integration_not_fixed_leaves_regression_for_next_round_stops_at_limit_and_follow_ups_wait()
    -> Res<()> {
        let impl_id = TurnId::new("trn_impl");
        let int_id = TurnId::new("trn_int");
        let complete = |t: &TurnId| EngineEvent::TurnCompleted { turn_id: t.clone() };
        let run_not_fixed = |max_rounds: u32| -> Res<SessionState> {
            let s = int_sess(
                max_rounds,
                json!({ "output_kind": "Verdict" }),
                &[card("C1", &[]), follow_up("F1")],
            )?;
            // FollowUp is never selected by itself, so only C1 starts in round 1.
            assert_eq!(
                started(&decide(&s)),
                [("trn_impl".into(), Some("crd_C1".into()), 1)]
            );
            let s = pass(s, &key("impl", Some("C1"), 1)?)?;
            let s = run(
                s,
                &[
                    EngineEvent::CardMoved {
                        card_id: CardId::new("crd_C1"),
                        to: BoardColumn::Done,
                    },
                    complete(&impl_id),
                    int_card("I1"),
                ],
            )?;
            let k1 = key("int", None, 1)?;
            let s = pass(s, &k1)?;
            let s = run(
                s,
                &[EngineEvent::IntegrationEnded {
                    key: k1,
                    end: IntegrationEnd::NotFixed {
                        finding: Some("checkout 500".into()),
                    },
                }],
            )?;
            // Integration completes for round 1; I1 is now a selected Backlog Regression card.
            assert_eq!(
                decide(&s),
                [EngineCommand::CompleteTurn {
                    turn_id: int_id.clone()
                }]
            );
            let reg = s
                .cards
                .iter()
                .find(|c| c.id == CardId::new("crd_I1"))
                .ok_or("I1")?;
            assert_eq!(
                (reg.kind, reg.column, reg.selected),
                (CardKind::Regression, BoardColumn::Backlog, true)
            );
            run(s, &[complete(&int_id)])
        };
        // At round limit, stops as today with StoppedAtLimit.
        let at_limit = run_not_fixed(1)?;
        assert_eq!(
            decide(&at_limit),
            [EngineCommand::EndSession {
                status: SessionStatus::StoppedAtLimit
            }]
        );
        // With another round left, starts Round 2 where the Regression card runs in the per-card
        // line and the FollowUp card stays unselected.
        let s = run_not_fixed(2)?;
        assert_eq!(decide(&s), [EngineCommand::StartRound { round: 2 }]);
        let s = run(s, &[EngineEvent::RoundStarted { round: 2 }])?;
        assert_eq!(
            started(&decide(&s)),
            [("trn_impl".into(), Some("crd_I1".into()), 1)]
        );
        let s = pass(s, &key("impl", Some("I1"), 1)?)?;
        let s = run(
            s,
            &[
                EngineEvent::CardMoved {
                    card_id: CardId::new("crd_I1"),
                    to: BoardColumn::Done,
                },
                complete(&impl_id),
            ],
        )?;
        // Round 2 integration runs on its own Integration card I2, ends Clean, and finishes
        // despite the unselected FollowUp card F1 still in Backlog.
        assert_eq!(started(&decide(&s)), [("trn_int".into(), None, 2)]);
        let s = run(s, &[int_card("I2")])?;
        let k2 = key("int", None, 2)?;
        let s = pass(s, &k2)?;
        let s = run(
            s,
            &[
                EngineEvent::IntegrationEnded {
                    key: k2,
                    end: IntegrationEnd::Clean,
                },
                EngineEvent::CardMoved {
                    card_id: CardId::new("crd_I2"),
                    to: BoardColumn::Done,
                },
                complete(&int_id),
            ],
        )?;
        assert_eq!(decide(&s), [EngineCommand::FinishSession]);
        Ok(())
    }
}

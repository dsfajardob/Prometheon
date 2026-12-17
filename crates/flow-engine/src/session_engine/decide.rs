//! [`decide`]: what the session should do next, read from [`SessionState`] alone. Deciding
//! twice without a new event gives the same commands, each naming its checkpoint key, so the
//! driver can tell a repeat from a new request.
//!
//! Turns run in `order_index` order. A run of consecutive per-card turns overlaps: a card
//! goes on to the next per-card turn as soon as it passed the one before, while other cards
//! are still in that one.

use std::num::NonZeroU32;

use flow_contracts::{
    BoardColumn, CardId, GateKind, SessionStatus, StepId, TurnId, session_runtime::GateId,
};

use super::{
    gates::{GateStep, declared_gates, gate_step},
    state::{PlannedTurn, SessionState, UnitKey, UnitPhase},
};

/// How many cards a per-card turn runs at once when its step leaves it out.
pub const DEFAULT_MAX_PARALLEL_CARDS: u32 = 2;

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
    MoveCard {
        card_id: CardId,
        to: BoardColumn,
    },
    /// Nothing can go on until the reason is resolved.
    Hold {
        turn_id: Option<TurnId>,
        reason: HoldReason,
    },
    /// Open the gate the turn's step declares; the driver answers with `GateOpened`.
    OpenGate {
        turn_id: TurnId,
        kind: GateKind,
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
}

/// The commands that move the session on from `state`.
#[must_use]
pub fn decide(state: &SessionState) -> Vec<EngineCommand> {
    if state.stopped {
        return vec![EngineCommand::EndSession {
            status: SessionStatus::Stopped,
        }];
    }
    if state.round == 0 {
        return vec![EngineCommand::StartRound { round: 1 }];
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
            UnitPhase::Running | UnitPhase::Succeeded | UnitPhase::Failed | UnitPhase::Retry => {}
        }
    }
    let per_card: Vec<&PlannedTurn> = state.turns.iter().filter(|t| t.per_card()).collect();
    let finished_round = |id: &CardId| {
        !per_card.is_empty()
            && per_card
                .iter()
                .all(|t| state.succeeded(&t.turn_id, Some(id)))
    };
    for card in state.open_cards().filter(|c| finished_round(&c.id)) {
        out.push(EngineCommand::MoveCard {
            card_id: card.id.clone(),
            to: BoardColumn::Done,
        });
    }
    let open = open_turns(state);
    for (pos, turn) in open.iter().enumerate() {
        if state.is_completed(turn) {
            continue;
        }
        let (before, after) = declared_gates(turn);
        if state.turn_done(turn) {
            let gate = after.and_then(|kind| gate_command(state, turn, kind));
            out.push(gate.unwrap_or_else(|| EngineCommand::CompleteTurn {
                turn_id: turn.turn_id.clone(),
            }));
            continue;
        }
        let missing = state.missing_outputs(turn);
        if !missing.is_empty() {
            out.push(hold(Some(turn), HoldReason::MissingOutputs(missing)));
            continue;
        }
        if let Some(wait) = before.and_then(|kind| gate_command(state, turn, kind)) {
            out.push(wait);
            continue;
        }
        let previous = pos.checked_sub(1).and_then(|p| open.get(p)).copied();
        dispatch(state, turn, previous, &mut out);
    }
    if open.is_empty() {
        let left = state.open_cards().any(|c| !finished_round(&c.id));
        out.push(
            match (
                per_card.is_empty() || !left,
                state.round < state.max_rounds.get(),
            ) {
                (true, _) => EngineCommand::FinishSession,
                (false, true) => EngineCommand::StartRound {
                    round: state.round.saturating_add(1),
                },
                (false, false) => EngineCommand::EndSession {
                    status: SessionStatus::StoppedAtLimit,
                },
            },
        );
    }
    let active = state.units.values().any(|u| {
        u.round == state.round && matches!(u.phase, UnitPhase::Running | UnitPhase::Retry)
    });
    if let (true, false, Some(turn)) = (out.is_empty(), active, open.first()) {
        out.push(stalled(state, turn));
    }
    out
}

/// The first turn not completed this round, followed by the per-card turns that run in an
/// unbroken line after it when it is per-card itself.
fn open_turns(state: &SessionState) -> Vec<&PlannedTurn> {
    let mut rest = state.turns.iter().skip_while(|t| state.is_completed(t));
    let Some(first) = rest.next() else {
        return Vec::new();
    };
    let mut open = vec![first];
    if first.per_card() {
        open.extend(rest.take_while(|t| t.per_card()));
    }
    open
}

/// Starts the units of `turn` that may run now: the whole step once, or each selected card
/// whose dependencies are `Done` (and that passed `previous`, the per-card turn before it),
/// up to the step's `max_parallel_cards` at once.
fn dispatch(
    state: &SessionState,
    turn: &PlannedTurn,
    previous: Option<&PlannedTurn>,
    out: &mut Vec<EngineCommand>,
) {
    let cap = if turn.per_card() {
        turn.step
            .max_parallel_cards
            .map_or(DEFAULT_MAX_PARALLEL_CARDS, NonZeroU32::get)
    } else {
        1
    };
    let in_flight = |phase: &UnitPhase| {
        matches!(
            phase,
            UnitPhase::Running | UnitPhase::AwaitingCheck | UnitPhase::Repairing { .. }
        )
    };
    let mut active = state
        .units
        .iter()
        .filter(|((t, _), u)| t == &turn.turn_id && u.round == state.round && in_flight(&u.phase))
        .count();
    let candidates: Vec<Option<CardId>> = if turn.per_card() {
        state
            .open_cards()
            .filter(|c| c.depends_on_codes.iter().all(|code| state.code_done(code)))
            .filter(|c| previous.is_none_or(|p| state.succeeded(&p.turn_id, Some(&c.id))))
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

/// Why nothing runs and nothing can start in `turn`.
fn stalled(state: &SessionState, turn: &PlannedTurn) -> EngineCommand {
    let failed = state.units.iter().any(|((t, _), u)| {
        t == &turn.turn_id && u.round == state.round && u.phase == UnitPhase::Failed
    });
    if failed {
        return hold(Some(turn), HoldReason::Failed);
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
        for (cap, first_wave) in [
            (json!(null), vec!["C1", "C3"]),
            (json!(3), vec!["C1", "C3", "C4"]),
        ] {
            let impl_turn = turn(
                "impl",
                1,
                json!({ "step_mode": "per_card_loop", "max_parallel_cards": cap }),
            )?;
            let s = sess(vec![impl_turn], &cards)?;
            let wave: Vec<_> = started(&decide(&s))
                .into_iter()
                .filter_map(|(_, c, _)| c)
                .collect();
            let want: Vec<String> = first_wave.iter().map(|c| format!("crd_{c}")).collect();
            assert_eq!(wave, want, "cap {cap}");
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

    fn decided(id: &str, version: u32, decision: GateDecision) -> Res<EngineEvent> {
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
}

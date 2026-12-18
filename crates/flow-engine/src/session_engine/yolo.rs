//! YOLO: which open gates resolve without the user, and when an automatic session has to
//! stop and ask. Every automatic decision is a [`EngineEvent::GateDecided`] folded by
//! [`apply`], the same gate logic as a click. Pure; the driver records the decisions as made
//! by the system and marks the cards this returns.

use std::{collections::BTreeSet, num::NonZeroU32};

use flow_contracts::{
    BoardColumn, CardId, GateKind, YoloConfig,
    session_runtime::{GateDecision, GateId, OpenGate},
};

use super::{
    decide::{EngineCommand, HoldReason, decide},
    gates::cards_under_review,
    state::{ApplyError, EngineEvent, SessionState, UnitPhase, apply},
};

/// The rounds a YOLO session runs when its launch left `max_rounds` out.
pub const DEFAULT_YOLO_MAX_ROUNDS: NonZeroU32 = NonZeroU32::MIN.saturating_add(4);

/// The YOLO switches of the most specific scope that sets any (session, then project, then
/// flow, then the user's default), taken whole: switches are never mixed across scopes.
#[must_use]
pub fn resolve_yolo_config(
    session: Option<&YoloConfig>,
    project: Option<&YoloConfig>,
    flow: Option<&YoloConfig>,
    user: Option<&YoloConfig>,
) -> YoloConfig {
    [session, project, flow, user]
        .into_iter()
        .flatten()
        .find(|c| **c != YoloConfig::default())
        .cloned()
        .unwrap_or_default()
}

/// What YOLO decides with, besides the session state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct YoloContext {
    pub config: YoloConfig,
    /// Cards whose latest QA verdict passed (`SessionCard::qa_passed == Some(true)`).
    pub qa_passed: BTreeSet<CardId>,
    /// Delivered work waits for the user: no new round starts.
    pub waiting_delivery: bool,
    /// A plan limit holds: no new round and no model work starts.
    pub plan_limit_hold: bool,
    /// Gates the store closed with no decision (their turn or session went away): left alone.
    pub gone: BTreeSet<GateId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AutoOutcome {
    pub state: SessionState,
    /// The decisions YOLO applied, in order, for the driver to record.
    pub decided: Vec<EngineEvent>,
    /// Cards whose review YOLO approved (`SessionCard::auto_approved`).
    pub auto_approved: Vec<CardId>,
    /// Cards whose review waits for the user because QA did not pass (`qa_not_passed_flag`).
    pub held: Vec<CardId>,
    /// What to do next.
    pub commands: Vec<EngineCommand>,
}

/// Decides every open gate YOLO may decide, then says what to do next: [`decide`] with the
/// safety stops of `ctx`, or [`EngineCommand::BlockSession`] when nothing can go on alone.
pub fn auto_decide(mut state: SessionState, ctx: &YoloContext) -> Result<AutoOutcome, ApplyError> {
    let switches = ctx.config.auto_resolve_gates.as_deref().unwrap_or_default();
    let (mut decided, mut auto_approved, mut held) = (Vec::new(), Vec::new(), Vec::new());
    let mut held_gates = BTreeSet::new();
    let open: Vec<OpenGate> = state
        .gates
        .iter()
        .filter(|g| g.decision.is_none() && !ctx.gone.contains(&g.gate.gate_id))
        .map(|g| g.gate.clone())
        .collect();
    for gate in open {
        let on = switches.contains(&gate.kind);
        let decision = match (gate.kind, on) {
            (GateKind::ApproveCard, _) => {
                let cards = cards_under_review(&state, &gate);
                let failing: Vec<CardId> = cards
                    .iter()
                    .filter(|c| !ctx.qa_passed.contains(*c))
                    .cloned()
                    .collect();
                if cards.is_empty() {
                    Some(GateDecision::Approve)
                } else if !on {
                    None
                } else if failing.is_empty() {
                    auto_approved.extend(cards);
                    Some(GateDecision::Approve)
                } else {
                    held.extend(failing);
                    held_gates.insert(gate.gate_id.clone());
                    None
                }
            }
            (GateKind::SelectItems, true) => Some(GateDecision::Select {
                item_ids: state
                    .cards
                    .iter()
                    .filter(|c| c.column == BoardColumn::Backlog)
                    .map(|c| c.id.0.clone())
                    .collect(),
            }),
            (
                GateKind::ApproveOutput
                | GateKind::ApproveFix
                | GateKind::PreTurnWaitForMe
                | GateKind::NodeHumanReview,
                true,
            ) => Some(GateDecision::Approve),
            // Delivery and limits always wait for the user.
            (GateKind::ConfirmDelivery | GateKind::LimitDecision, _)
            | (
                GateKind::SelectItems
                | GateKind::ApproveOutput
                | GateKind::ApproveFix
                | GateKind::PreTurnWaitForMe
                | GateKind::NodeHumanReview,
                false,
            ) => None,
        };
        if let Some(decision) = decision {
            let event = EngineEvent::GateDecided {
                gate_id: gate.gate_id,
                version: gate.version,
                decision,
            };
            state = apply(state, &event)?;
            decided.push(event);
        }
    }
    // A card held for its review stays off `Done`.
    let mut commands = decide(&state);
    commands.retain(
        |c| !matches!(c, EngineCommand::MoveCard { card_id, .. } if held.contains(card_id)),
    );
    let mut commands = safety_stops(commands, ctx);
    if let Some(blocked_by) = deadlock(&state, &commands, &held, &held_gates) {
        commands = vec![EngineCommand::BlockSession { blocked_by }];
    }
    Ok(AutoOutcome {
        state,
        decided,
        auto_approved,
        held,
        commands,
    })
}

/// Delivered work waits for the user while a delivery gate is open (YOLO's delivery stop).
#[must_use]
pub fn delivery_waits(state: &SessionState) -> bool {
    (state.gates.iter()).any(|g| g.decision.is_none() && g.gate.kind == GateKind::ConfirmDelivery)
}

/// Withholds new rounds while delivery waits or a plan limit holds, and model work while a
/// plan limit holds; gates, checks and card moves go on.
fn safety_stops(commands: Vec<EngineCommand>, ctx: &YoloContext) -> Vec<EngineCommand> {
    let mut halted = None;
    let mut out: Vec<EngineCommand> = commands
        .into_iter()
        .filter(|c| {
            let round = matches!(c, EngineCommand::StartRound { .. });
            let model = matches!(
                c,
                EngineCommand::StartTurn { .. } | EngineCommand::RepairOutput { .. }
            );
            let reason = if ctx.plan_limit_hold && (round || model) {
                Some(HoldReason::PlanLimit)
            } else if ctx.waiting_delivery && round {
                Some(HoldReason::WaitingDelivery)
            } else {
                None
            };
            let keep = reason.is_none();
            halted = halted.take().or(reason);
            keep
        })
        .collect();
    if let Some(reason) = halted {
        out.push(EngineCommand::Hold {
            turn_id: None,
            reason,
        });
    }
    out
}

/// The cards that keep the session from going on, sorted, when every command is a hold
/// only the user can lift; `None` while anything can still proceed.
fn deadlock(
    state: &SessionState,
    commands: &[EngineCommand],
    held: &[CardId],
    held_gates: &BTreeSet<GateId>,
) -> Option<Vec<CardId>> {
    let mut blocked: BTreeSet<CardId> = held.iter().cloned().collect();
    for command in commands {
        let EngineCommand::Hold { reason, .. } = command else {
            return None;
        };
        match reason {
            HoldReason::Gate(gate_id) if held_gates.contains(gate_id) => {}
            HoldReason::Gate(_) | HoldReason::WaitingDelivery | HoldReason::PlanLimit => {
                return None;
            }
            // Only the user can add cards to a plan that made none.
            HoldReason::MissingOutputs(_) | HoldReason::RoundLimit | HoldReason::NoCards => {}
            HoldReason::Failed => {
                blocked.extend(state.units.iter().filter_map(|((_, card), u)| {
                    (u.round == state.round && u.phase == UnitPhase::Failed)
                        .then(|| card.clone())
                        .flatten()
                }))
            }
            HoldReason::BlockedCards(codes) => blocked.extend(
                state
                    .cards
                    .iter()
                    .filter(|c| codes.contains(&c.code))
                    .map(|c| c.id.clone()),
            ),
        }
    }
    (!commands.is_empty()).then(|| blocked.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use flow_contracts::{SessionStatus, TurnId};
    use serde_json::json;

    use super::super::decide::tests::{Res, card, key, opened, pass, run, sess, turn};
    use super::*;

    fn yolo(kinds: &[GateKind]) -> YoloConfig {
        YoloConfig {
            auto_resolve_gates: Some(kinds.to_vec()),
            auto_answer_questions: None,
        }
    }

    fn ids(codes: &[&str]) -> Vec<CardId> {
        codes
            .iter()
            .map(|c| CardId::new(format!("crd_{c}")))
            .collect()
    }

    #[test]
    fn resolve_yolo_config_takes_the_most_specific_non_empty_scope_whole() {
        let (s, p, f, u) = (
            yolo(&[GateKind::ApproveCard]),
            yolo(&[GateKind::SelectItems]),
            yolo(&[]),
            yolo(&[GateKind::ApproveFix]),
        );
        let empty = YoloConfig::default();
        for (session, project, flow, want) in [
            (Some(&s), Some(&p), Some(&f), &s),
            (Some(&empty), Some(&p), Some(&f), &p),
            (None, None, Some(&f), &f),
            (None, Some(&empty), Some(&f), &f),
            // The user's default only when the launch, the project and the flow set none.
            (None, None, None, &u),
            (Some(&empty), Some(&empty), Some(&empty), &u),
            (None, Some(&p), None, &p),
        ] {
            let got = resolve_yolo_config(session, project, flow, Some(&u));
            assert_eq!(&got, want);
        }
        assert_eq!(resolve_yolo_config(None, None, None, None), empty);
    }

    #[test]
    fn each_switch_decides_through_the_manual_gate_logic_and_qa_holds_cards() -> Res<()> {
        let approve = Some(GateDecision::Approve);
        let all = Some(GateDecision::Select {
            item_ids: vec!["crd_C1".into(), "crd_C2".into()],
        });
        // (gate, switch on, QA passed, decision, auto-approved, held)
        let cases = [
            (GateKind::SelectItems, true, &[][..], all, &[][..], &[][..]),
            (GateKind::SelectItems, false, &[], None, &[], &[]),
            (
                GateKind::ApproveCard,
                true,
                &["C1", "C2"],
                approve.clone(),
                &["C1", "C2"],
                &[],
            ),
            (GateKind::ApproveCard, true, &["C1"], None, &[], &["C2"]),
            (GateKind::ApproveCard, false, &["C1", "C2"], None, &[], &[]),
            (GateKind::ApproveFix, true, &[], approve.clone(), &[], &[]),
            (
                GateKind::PreTurnWaitForMe,
                true,
                &[],
                approve.clone(),
                &[],
                &[],
            ),
            (GateKind::NodeHumanReview, true, &[], approve, &[], &[]),
            (GateKind::ConfirmDelivery, true, &[], None, &[], &[]),
            (GateKind::LimitDecision, true, &[], None, &[], &[]),
        ];
        for (kind, on, qa, want, approved, held) in cases {
            let plan = vec![turn("t", 1, json!({ "step_mode": "per_card_loop" }))?];
            let s = sess(plan, &[card("C1", &[]), card("C2", &[])])?;
            let s = run(s, &[opened("g1", "t", kind)?])?;
            let ctx = YoloContext {
                config: yolo(&[kind][..usize::from(on)]),
                qa_passed: ids(qa).into_iter().collect(),
                ..YoloContext::default()
            };
            let out = auto_decide(s.clone(), &ctx).map_err(|e| format!("{e:?}"))?;
            let got = out.state.gates.first().and_then(|g| g.decision.clone());
            assert_eq!(got, want, "{kind:?} on {on}");
            assert_eq!((out.auto_approved, out.held), (ids(approved), ids(held)));
            // The same decision clicked by the user gives the same state.
            assert_eq!(run(s, &out.decided)?, out.state, "{kind:?}");
        }
        Ok(())
    }

    #[test]
    fn safety_stops_halt_rounds_and_model_work_skip_empty_reviews_and_finish() -> Res<()> {
        assert_eq!(DEFAULT_YOLO_MAX_ROUNDS.get(), 5);
        let hold = |reason| EngineCommand::Hold {
            turn_id: None,
            reason,
        };
        let next = EngineCommand::StartRound { round: 2 };
        let limit = EngineCommand::EndSession {
            status: SessionStatus::StoppedAtLimit,
        };
        // (max rounds, waiting delivery, plan limit, last command)
        for (max, delivery, plan_limit, want) in [
            (2, false, false, next),
            (2, true, false, hold(HoldReason::WaitingDelivery)),
            (2, false, true, hold(HoldReason::PlanLimit)),
            (1, false, false, limit),
        ] {
            let plan = vec![turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?];
            let mut s = sess(plan, &[card("C1", &[])])?;
            s.max_rounds = NonZeroU32::new(max).ok_or("0")?;
            let s = pass(s, &key("impl", Some("C1"), 1)?)?;
            let done = EngineEvent::TurnCompleted {
                turn_id: TurnId::new("trn_impl"),
            };
            let s = run(s, &[done, card("C2", &[])])?;
            let ctx = YoloContext {
                waiting_delivery: delivery,
                plan_limit_hold: plan_limit,
                ..YoloContext::default()
            };
            let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
            let last = out.commands.last();
            assert_eq!(last, Some(&want), "max {max} {delivery} {plan_limit}");
        }
        // A plan limit still lets YOLO pass a wait-for-me gate, but the turn does not start.
        let plan = vec![turn(
            "b",
            1,
            json!({ "gate": { "kind": "pre_turn_wait_for_me" } }),
        )?];
        let s = run(
            sess(plan, &[])?,
            &[opened("g1", "b", GateKind::PreTurnWaitForMe)?],
        )?;
        let ctx = YoloContext {
            config: yolo(&[GateKind::PreTurnWaitForMe]),
            plan_limit_hold: true,
            ..YoloContext::default()
        };
        let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
        assert_eq!(out.decided.len(), 1);
        assert_eq!(out.commands, [hold(HoldReason::PlanLimit)]);
        // An empty Backlog selects nothing, the empty review is skipped and the session ends.
        let plan = vec![
            turn("plan", 1, json!({ "gate": { "kind": "select_items" } }))?,
            turn(
                "impl",
                2,
                json!({ "step_mode": "per_card_loop",
                "gate": { "kind": "approve_card" } }),
            )?,
        ];
        let mut s = pass(sess(plan, &[])?, &key("plan", None, 1)?)?;
        let ctx = YoloContext {
            config: yolo(&[GateKind::SelectItems]),
            ..YoloContext::default()
        };
        for gate in 1..=4 {
            let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
            s = out.state;
            let events: Vec<EngineEvent> = out
                .commands
                .iter()
                .map(|c| {
                    if let EngineCommand::OpenGate { turn_id, kind } = c {
                        let turn = turn_id.0.strip_prefix("trn_").unwrap_or_default();
                        return opened(&format!("g{gate}"), turn, *kind);
                    }
                    let EngineCommand::CompleteTurn { turn_id } = c else {
                        return Err(format!("{c:?}"));
                    };
                    let turn_id = turn_id.clone();
                    Ok(EngineEvent::TurnCompleted { turn_id })
                })
                .collect::<Res<_>>()?;
            s = run(s, &events)?;
        }
        let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
        assert_eq!(out.commands, [EngineCommand::FinishSession]);
        Ok(())
    }

    #[test]
    fn an_open_delivery_gate_keeps_yolo_from_starting_a_new_round() -> Res<()> {
        for open in [false, true] {
            let plan = vec![turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?];
            let mut s = sess(plan, &[card("C1", &[])])?;
            s.max_rounds = NonZeroU32::new(2).ok_or("0")?;
            let s = pass(s, &key("impl", Some("C1"), 1)?)?;
            let done = EngineEvent::TurnCompleted {
                turn_id: TurnId::new("trn_impl"),
            };
            let mut s = run(s, &[done, card("C2", &[])])?;
            if open {
                s = run(s, &[opened("g1", "impl", GateKind::ConfirmDelivery)?])?;
            }
            assert_eq!(delivery_waits(&s), open);
            let ctx = YoloContext {
                config: yolo(&[GateKind::ConfirmDelivery]),
                waiting_delivery: delivery_waits(&s),
                ..YoloContext::default()
            };
            let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
            let starts =
                (out.commands.iter()).any(|c| matches!(c, EngineCommand::StartRound { .. }));
            assert_eq!((out.decided.len(), starts), (0, !open));
        }
        Ok(())
    }

    #[test]
    fn deadlock_blocks_with_sorted_card_ids_only_when_nothing_can_proceed() -> Res<()> {
        // (QA passed, commands)
        let blocked = EngineCommand::BlockSession {
            blocked_by: ids(&["C1", "C2"]),
        };
        let complete = EngineCommand::CompleteTurn {
            turn_id: TurnId::new("trn_impl"),
        };
        for (qa, want) in [(&[][..], blocked), (&["C1", "C2"], complete)] {
            let plan = vec![turn(
                "impl",
                1,
                json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } }),
            )?];
            let s = sess(plan, &[card("C2", &[]), card("C1", &[])])?;
            let s = pass(s, &key("impl", Some("C2"), 1)?)?;
            let s = pass(s, &key("impl", Some("C1"), 1)?)?;
            let s = run(s, &[opened("g1", "impl", GateKind::ApproveCard)?])?;
            let ctx = YoloContext {
                config: yolo(&[GateKind::ApproveCard]),
                qa_passed: ids(qa).into_iter().collect(),
                ..YoloContext::default()
            };
            let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
            assert_eq!(out.commands.last(), Some(&want), "qa {qa:?}");
            assert_eq!(
                out.commands.len() == 1,
                qa.is_empty(),
                "held cards stay off Done"
            );
        }
        Ok(())
    }
}

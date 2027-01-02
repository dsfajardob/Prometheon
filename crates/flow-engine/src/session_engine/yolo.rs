//! YOLO: which open gates resolve without the user, and when an automatic session has to
//! stop and ask. Every automatic decision is a [`EngineEvent::GateDecided`] folded by
//! [`apply`], the same gate logic as a click. Pure; the driver records the decisions as made
//! by the system and marks the cards this returns.

use std::{collections::BTreeSet, num::NonZeroU32};

use flow_contracts::{
    CardId, FlowSettings, GateKind, QuestionId, UserQuestion, YoloConfig,
    session_runtime::{GateDecision, GateId, OpenGate},
};

use super::{
    decide::{EngineCommand, HoldReason, decide},
    gates::cards_under_review,
    state::{ApplyError, EngineEvent, SessionState, UnitPhase, apply},
    waves::YoloPick,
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
    /// What a select-cards gate chooses (`waves::yolo_pick` of the session's cards).
    pub pick: YoloPick,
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
    /// The session blocked because only cards put off for later remain: what to tell the user.
    pub later_summary: Option<String>,
}

/// Decides every open gate YOLO may decide, then says what to do next: [`decide`] with the
/// safety stops of `ctx`, or [`EngineCommand::BlockSession`] when nothing can go on alone.
pub fn auto_decide(mut state: SessionState, ctx: &YoloContext) -> Result<AutoOutcome, ApplyError> {
    let switches = ctx.config.auto_resolve_gates.as_deref().unwrap_or_default();
    let (mut decided, mut auto_approved, mut held) = (Vec::new(), Vec::new(), Vec::new());
    let mut held_gates = BTreeSet::new();
    let (mut later, mut later_summary) = (Vec::new(), None);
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
            (GateKind::SelectItems, true) => match &ctx.pick {
                YoloPick::Cards(ids) => Some(GateDecision::Select {
                    item_ids: ids.iter().map(|c| c.0.clone()).collect(),
                }),
                // Only cards put off for later remain: the gate waits for the user.
                YoloPick::OnlyLaterLeft {
                    later_codes,
                    summary,
                } => {
                    let cards = state.cards.iter().filter(|c| later_codes.contains(&c.code));
                    later.extend(cards.map(|c| c.id.clone()));
                    later_summary = Some(summary.clone());
                    held_gates.insert(gate.gate_id.clone());
                    None
                }
            },
            (GateKind::ApproveOutput | GateKind::ApproveFix | GateKind::NodeHumanReview, true) => {
                Some(GateDecision::Approve)
            }
            // Delivery, limits and "wait for me" always wait for the user: a "wait for me" an
            // old flow file or the API lists among the switches is ignored there.
            (
                GateKind::ConfirmDelivery | GateKind::LimitDecision | GateKind::PreTurnWaitForMe,
                _,
            )
            | (
                GateKind::SelectItems
                | GateKind::ApproveOutput
                | GateKind::ApproveFix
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
    let blocked_on = [held.as_slice(), &later].concat();
    match deadlock(&state, &commands, &blocked_on, &held_gates) {
        Some(blocked_by) => commands = vec![EngineCommand::BlockSession { blocked_by }],
        None => later_summary = None,
    }
    Ok(AutoOutcome {
        state,
        decided,
        auto_approved,
        held,
        commands,
        later_summary,
    })
}

/// The askings (by the run that asked, oldest first) to hand to the agent that answers for the
/// person, each once: those with a pending question, none of whose pending questions was handed
/// to it already (`routed`, also those it left to the person). None unless the session's
/// `auto_answer_questions` is on. A step check's question about its locked spec is the
/// person's alone (its `invocation_id` starts with `LOCKED_SPEC_ASKING`).
#[must_use]
pub fn askings_to_auto_answer(
    pending: &[UserQuestion],
    settings: &FlowSettings,
    routed: &BTreeSet<QuestionId>,
) -> Vec<String> {
    use super::spec_check::LOCKED_SPEC_ASKING;
    let mut askings: Vec<(&str, bool)> = Vec::new();
    let on = settings.auto_answer_questions == Some(true);
    let open = |q: &&UserQuestion| on && q.answered_by.is_none();
    let others = |q: &&UserQuestion| !q.invocation_id.starts_with(LOCKED_SPEC_ASKING);
    for q in pending.iter().filter(open).filter(others) {
        let handed = routed.contains(&q.id);
        match askings.iter_mut().find(|(id, _)| *id == q.invocation_id) {
            Some((_, seen)) => *seen |= handed,
            None => askings.push((&q.invocation_id, handed)),
        }
    }
    let fresh = askings.into_iter().filter(|(_, handed)| !handed);
    fresh.map(|(id, _)| id.to_owned()).collect()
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
            // A question waits for its answer, from the person or the agent answering for them.
            HoldReason::Gate(_)
            | HoldReason::WaitingDelivery
            | HoldReason::PlanLimit
            | HoldReason::Answers(_) => {
                return None;
            }
            // Only the user can add cards to a plan that made none.
            HoldReason::MissingOutputs(_) | HoldReason::RoundLimit | HoldReason::NoCards => {}
            HoldReason::Failed => {
                blocked.extend(state.units.iter().filter_map(|((_, card), u)| {
                    (u.round == state.round && u.phase == UnitPhase::Failed)
                        .then(|| card.clone())
                        .flatten()
                }));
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

    use super::super::decide::tests::{
        Res, card, card_opened, decided, key, next_round, opened, pass, run, sess, turn,
    };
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
        let select = |c: &[&str]| {
            let item_ids = c.iter().map(|c| format!("crd_{c}")).collect();
            Some(GateDecision::Select { item_ids })
        };
        let (pick, none) = (|c: &[&str]| YoloPick::Cards(ids(c)), YoloPick::default());
        let later = YoloPick::OnlyLaterLeft {
            later_codes: vec!["C2".into()],
            summary: "Only C2 is left.".into(),
        };
        // (gate, switch on, YOLO's pick, QA passed, decision, auto-approved, held)
        let cases = [
            (
                GateKind::SelectItems,
                true,
                pick(&["C1", "C2"]),
                &[][..],
                select(&["C1", "C2"]),
                &[][..],
                &[][..],
            ),
            (
                GateKind::SelectItems,
                true,
                pick(&["C1"]),
                &[],
                select(&["C1"]),
                &[],
                &[],
            ),
            // Only a later card is left: the gate stays open and the session blocks on it. The
            // pick is given directly here (waves::yolo_pick decides it and is tested there).
            (GateKind::SelectItems, true, later, &[], None, &[], &[]),
            (
                GateKind::SelectItems,
                false,
                pick(&["C1"]),
                &[],
                None,
                &[],
                &[],
            ),
            (
                GateKind::ApproveCard,
                true,
                none.clone(),
                &["C1", "C2"],
                approve.clone(),
                &["C1", "C2"],
                &[],
            ),
            (
                GateKind::ApproveCard,
                true,
                none.clone(),
                &["C1"],
                None,
                &[],
                &["C2"],
            ),
            (
                GateKind::ApproveCard,
                false,
                none.clone(),
                &["C1", "C2"],
                None,
                &[],
                &[],
            ),
            (
                GateKind::ApproveFix,
                true,
                none.clone(),
                &[],
                approve.clone(),
                &[],
                &[],
            ),
            // "Wait for me" is never YOLO's, also with its kind among the switches.
            (
                GateKind::PreTurnWaitForMe,
                true,
                none.clone(),
                &[],
                None,
                &[],
                &[],
            ),
            (
                GateKind::NodeHumanReview,
                true,
                none.clone(),
                &[],
                approve,
                &[],
                &[],
            ),
            (
                GateKind::ConfirmDelivery,
                true,
                none.clone(),
                &[],
                None,
                &[],
                &[],
            ),
            (GateKind::LimitDecision, true, none, &[], None, &[], &[]),
        ];
        for (kind, on, pick, qa, want, approved, held) in cases {
            let cards = [card("C1", &[]), card("C2", &[])];
            let per_card = json!({ "step_mode": "per_card_loop" });
            // A select-cards gate follows the output of the step that wrote the cards.
            let s = if kind == GateKind::SelectItems {
                let gate = json!({ "gate": { "kind": "select_items" } });
                let plan = vec![turn("t", 1, gate)?, turn("impl", 2, per_card)?];
                pass(sess(plan, &cards)?, &key("t", None, 1)?)?
            } else {
                sess(vec![turn("t", 1, per_card)?], &cards)?
            };
            let s = run(s, &[opened("g1", "t", kind)?])?;
            let only_later = matches!(pick, YoloPick::OnlyLaterLeft { .. }) && on;
            let ctx = YoloContext {
                config: yolo(&[kind][..usize::from(on)]),
                qa_passed: ids(qa).into_iter().collect(),
                pick,
                ..YoloContext::default()
            };
            let out = auto_decide(s.clone(), &ctx).map_err(|e| format!("{e:?}"))?;
            let got = out.state.gates.first().and_then(|g| g.decision.clone());
            assert_eq!(got, want, "{kind:?} on {on}");
            assert_eq!((out.auto_approved, out.held), (ids(approved), ids(held)));
            let blocked = EngineCommand::BlockSession {
                blocked_by: ids(&["C2"]),
            };
            assert_eq!(out.later_summary.is_some(), only_later);
            assert_eq!(out.commands == [blocked], only_later, "{kind:?}");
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
        // A plan limit with its switch on leaves a wait-for-me gate to the person: it holds.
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
        assert!(out.decided.is_empty());
        let waits = EngineCommand::Hold {
            turn_id: Some(TurnId::new("trn_b")),
            reason: HoldReason::Gate(GateId::new("g1")),
        };
        assert_eq!(out.commands, [waits]);
        // An empty Backlog selects nothing, the step that reviews each card opens no gate and
        // completes, and the session ends.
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
        for gate in 1..=3 {
            let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
            s = out.state;
            let events: Vec<EngineEvent> = out
                .commands
                .iter()
                .map(|c| {
                    if let EngineCommand::OpenGate { turn_id, kind, .. } = c {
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

    /// With the session's auto answer on, each asking with a pending question is handed to the
    /// answering agent once, oldest first; off, none is.
    #[test]
    fn askings_go_to_the_answering_agent_once_and_only_with_auto_answer_on() -> Res<()> {
        let q = |id: &str, invocation: &str, answered: bool| -> Res<UserQuestion> {
            let mut raw = json!({ "id": id, "session_id": "ses_1", "turn_id": "trn_t",
                "node_id": "n", "invocation_id": invocation, "round_number": 1, "dedup_key": id,
                "prompt_text": "Which?", "rationale": "Why.", "choices": [],
                "default_answer": "A", "asked_at_utc_ms": 1 });
            if answered {
                raw["answer_mode"] = json!("default");
                raw["answered_by"] = json!("human");
            }
            serde_json::from_value(raw).map_err(|e| e.to_string())
        };
        let pending = [
            q("q1", "inv_1", false)?,
            q("q2", "inv_1", false)?,
            q("q3", "inv_2", false)?,
            q("q4", "inv_3", true)?,
        ];
        // (auto answer, handed to the agent already, askings to hand)
        for (auto, routed, want) in [
            (None, &[][..], &[][..]),
            (Some(false), &[], &[]),
            (Some(true), &[], &["inv_1", "inv_2"]),
            (Some(true), &["q2"], &["inv_2"]),
            (Some(true), &["q1", "q3"], &[]),
        ] {
            let settings = FlowSettings {
                auto_answer_questions: auto,
                ..FlowSettings::default()
            };
            let routed: BTreeSet<QuestionId> = routed.iter().map(|i| QuestionId::new(*i)).collect();
            let got = askings_to_auto_answer(&pending, &settings, &routed);
            assert_eq!(got, want, "{auto:?} {routed:?}");
        }
        Ok(())
    }

    /// An old flow file that lists "wait for me" among its YOLO switches reads as before; with
    /// every switch on, the step still waits for the person before it starts in each round of
    /// its loop, while YOLO passes the approval after its output.
    #[test]
    fn every_switch_on_leaves_wait_for_me_to_the_person_in_every_round() -> Res<()> {
        use flow_contracts::{FlowConfigFile, FlowEngineBackend};
        let file: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_old", "name": "Old", "description": "",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "s", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "e", "label": "End", "position": { "x": 9.0, "y": 0.0 } },
            "turns": [], "inputs": [], "agents": [], "loops": [], "connections": [],
            "settings": { "auto_resolve_gates": ["select_items", "approve_output", "approve_card",
                "approve_fix", "confirm_delivery", "limit_decision", "pre_turn_wait_for_me",
                "node_human_review"] }
        }))
        .map_err(|e| e.to_string())?;
        let engine = crate::default_flow_engine();
        let graph = engine
            .compile_config_to_graph(&file)
            .map_err(|e| e.to_string())?;
        let flow = graph.ui_meta.and_then(|m| m.default_yolo);
        let config = resolve_yolo_config(None, None, flow.as_ref(), None);
        let listed = config.auto_resolve_gates.as_deref().unwrap_or_default();
        assert!(listed.contains(&GateKind::PreTurnWaitForMe), "{listed:?}");
        let ctx = YoloContext {
            config,
            ..YoloContext::default()
        };
        let step = json!({ "step_mode": "per_card_loop", "wait_for_me": true,
            "gate": { "kind": "approve_output" } });
        let mut s = sess(vec![turn("b", 1, step)?], &[card("C1", &[])])?;
        let auto = |s: SessionState| auto_decide(s, &ctx).map_err(|e| format!("{e:?}"));
        let open = |kind| EngineCommand::OpenGate {
            turn_id: TurnId::new("trn_b"),
            kind,
            card_id: None,
        };
        for round in 1..=3u32 {
            let wait = format!("w{round}");
            let out = auto(s)?;
            assert_eq!(
                out.commands,
                [open(GateKind::PreTurnWaitForMe)],
                "round {round}"
            );
            let out = auto(run(
                out.state,
                &[opened(&wait, "b", GateKind::PreTurnWaitForMe)?],
            )?)?;
            let waits = EngineCommand::Hold {
                turn_id: Some(TurnId::new("trn_b")),
                reason: HoldReason::Gate(GateId::new(wait.as_str())),
            };
            assert_eq!(
                (out.decided.len(), out.commands),
                (0, vec![waits]),
                "round {round}"
            );
            // Only the person's Continue lets the step start.
            let s1 = run(out.state, &[decided(&wait, 1, GateDecision::Approve)?])?;
            let out = auto(pass(s1, &key("b", Some(&format!("C{round}")), 1)?)?)?;
            assert!(out.commands.contains(&open(GateKind::ApproveOutput)));
            let review = opened(&format!("r{round}"), "b", GateKind::ApproveOutput)?;
            let out = auto(run(out.state, &[review])?)?;
            assert_eq!(
                out.decided.len(),
                1,
                "YOLO passes the approval after the output"
            );
            s = next_round(out.state, "b", round)?;
        }
        Ok(())
    }

    /// A step that waits for answers is no deadlock: YOLO keeps the hold and never blocks.
    #[test]
    fn a_wait_for_answers_never_blocks_a_yolo_session() -> Res<()> {
        let k = key("spec", None, 1)?;
        let events = [
            EngineEvent::TurnStarted { key: k.clone() },
            EngineEvent::QuestionsAsked { key: k },
        ];
        let s = run(sess(vec![turn("spec", 1, json!({}))?], &[])?, &events)?;
        let out = auto_decide(s, &YoloContext::default()).map_err(|e| format!("{e:?}"))?;
        let waits = EngineCommand::Hold {
            turn_id: Some(TurnId::new("trn_spec")),
            reason: HoldReason::Answers(Vec::new()),
        };
        assert_eq!(out.commands, [waits]);
        Ok(())
    }

    /// One gate per card: YOLO approves the card QA passed and holds the other, which stays
    /// off Done; the session blocks only once nothing but held cards is left.
    #[test]
    fn deadlock_blocks_with_sorted_card_ids_only_when_nothing_can_proceed() -> Res<()> {
        let blocked = |c: &[&str]| EngineCommand::BlockSession { blocked_by: ids(c) };
        let complete = EngineCommand::CompleteTurn {
            turn_id: TurnId::new("trn_impl"),
        };
        // (QA passed, held in gate order, commands, commands once the approved cards are Done)
        for (qa, held, want, then) in [
            (&[][..], &["C2", "C1"][..], 1, blocked(&["C1", "C2"])),
            (&["C1"], &["C2"], 2, blocked(&["C2"])),
            (&["C1", "C2"], &[], 3, complete),
        ] {
            let plan = vec![turn(
                "impl",
                1,
                json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } }),
            )?];
            let s = sess(plan, &[card("C2", &[]), card("C1", &[])])?;
            let s = pass(s, &key("impl", Some("C2"), 1)?)?;
            let s = pass(s, &key("impl", Some("C1"), 1)?)?;
            let s = run(
                s,
                &[
                    card_opened("g1", "impl", "C2")?,
                    card_opened("g2", "impl", "C1")?,
                ],
            )?;
            let ctx = YoloContext {
                config: yolo(&[GateKind::ApproveCard]),
                qa_passed: ids(qa).into_iter().collect(),
                ..YoloContext::default()
            };
            let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
            assert_eq!(out.held, ids(held), "qa {qa:?}");
            let mut moved: Vec<_> = (out.commands.iter())
                .filter_map(|c| {
                    let EngineCommand::MoveCard { card_id, .. } = c else {
                        return None;
                    };
                    Some(card_id.clone())
                })
                .collect();
            moved.sort();
            assert_eq!(moved, ids(qa), "held cards stay off Done");
            assert_eq!(out.commands.len(), want, "qa {qa:?}: {:?}", out.commands);
            let done = moved.into_iter().map(|card_id| EngineEvent::CardMoved {
                card_id,
                to: flow_contracts::BoardColumn::Done,
            });
            let s = run(out.state, &done.collect::<Vec<_>>())?;
            let out = auto_decide(s, &ctx).map_err(|e| format!("{e:?}"))?;
            assert_eq!(out.commands.last(), Some(&then), "qa {qa:?}");
        }
        Ok(())
    }
}

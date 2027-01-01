//! A card's loop inside a per-card step, read from the flow's graph, and what each of its
//! rounds and its end mean for the card (HC7, zero I/O). The loop is found by the graph's shape
//! only: a checker is a member of the step with a `LoopBack` edge into the step's loop node,
//! a writer any other agent member of the step that has no gate role.

use std::num::NonZeroU32;

use flow_contracts::{
    BoardColumn, BreakReason, CardId, CardMoveReason, EdgeKind, FlowGraph, FlowNode, FlowTurnDef,
    NodeExecutionSnapshot, NodeId, NodeKind, PortId, StepId, StepMode, ports,
};

use super::state::{PlannedTurn, SessionState};
use crate::output_checks::answer_approval;

/// The loop of one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardLoop {
    /// The step's `LoopController` node.
    pub loop_node: NodeId,
    /// Its policy's round limit.
    pub max_iterations: u32,
    /// The members whose answer goes back into the loop node, in graph order.
    pub checkers: Vec<NodeId>,
    /// The step's other agent members without a gate role, in graph order.
    pub writers: Vec<NodeId>,
}

/// What a loop member that starts means for its card: a move, if any, and the round it is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundMove {
    pub reason: Option<CardMoveReason>,
    pub iteration: u32,
}

/// How a card's loop ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoopOutcome {
    /// The checker's last answer approved the card.
    Approved { rounds: u32 },
    /// The loop ended without an approving last answer; `reason` is the loop node's break
    /// (`None` when it recorded none).
    NotPassed {
        rounds: u32,
        reason: Option<BreakReason>,
    },
    /// The loop has no checker: nothing checked the card.
    NoChecker,
}

fn in_step(node: &FlowNode, step_id: &StepId) -> bool {
    node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(step_id)
}

/// Whether a `LoopBack` edge's source port carries a check answer rather than a workspace or
/// asset handoff.
#[must_use]
pub(crate) fn is_checker_loopback_port(port: &PortId) -> bool {
    !matches!(
        port.as_str(),
        ports::HARNESS_OUT_WORKSPACE | ports::HARNESS_OUT_ASSET
    )
}

/// The loop of `step_id` in `graph`; `None` when the step has no loop node. In a step with more
/// than one loop the first loop node is read and the other loop's members count as writers.
#[must_use]
pub fn card_loop(graph: &FlowGraph, step_id: &StepId) -> Option<CardLoop> {
    let members: Vec<&FlowNode> = graph.nodes.iter().filter(|n| in_step(n, step_id)).collect();
    let (loop_node, policy) = members.iter().find_map(|n| {
        if let NodeKind::LoopController { policy } = &n.kind {
            Some((&n.id, policy))
        } else {
            None
        }
    })?;
    let feeds_back = |id: &NodeId| {
        (graph.edges.iter()).any(|e| {
            e.kind == EdgeKind::LoopBack
                && &e.source_node == id
                && &e.target_node == loop_node
                && is_checker_loopback_port(&e.source_port)
        })
    };
    let checkers: Vec<NodeId> = (members.iter())
        .filter(|n| feeds_back(&n.id))
        .map(|n| n.id.clone())
        .collect();
    let writers = (members.iter())
        .filter(|n| matches!(n.kind, NodeKind::Agent { .. } | NodeKind::Harness { .. }))
        .filter(|n| n.ui_meta.as_ref().is_none_or(|m| m.gate_role.is_none()))
        .filter(|n| !checkers.contains(&n.id))
        .map(|n| n.id.clone())
        .collect();
    Some(CardLoop {
        loop_node: loop_node.clone(),
        max_iterations: policy.max_iterations.get(),
        checkers,
        writers,
    })
}

/// The round limit of a card: the `max_iterations` of the first per-card step's loop, 1 when
/// that step has none (or no step runs per card). It does not know about
/// [`once_without_checker`]: a caller that runs a card's unit reads that unit's own
/// `card_loop(..).max_iterations`.
#[must_use]
pub fn loop_limit(graph: &FlowGraph, steps: &[FlowTurnDef]) -> u32 {
    let per_card = steps
        .iter()
        .filter(|s| s.step_mode == Some(StepMode::PerCardLoop));
    let first = per_card.min_by_key(|s| s.order_index);
    first
        .and_then(|s| card_loop(graph, &s.id))
        .map_or(1, |l| l.max_iterations)
}

/// What the start of `node_id` in round `iteration` means for a card in `column`: a checker
/// that starts while the card is In progress moves it to To test (`checking`); a writer that
/// starts in round 2 or later while the card is in To test brings the findings back
/// (`findings_returned`); any other start moves nothing and gives only the round.
#[must_use]
pub fn round_move(
    card_loop: &CardLoop,
    node_id: &NodeId,
    iteration: u32,
    column: BoardColumn,
) -> RoundMove {
    let checker = card_loop.checkers.contains(node_id);
    let writer = card_loop.writers.contains(node_id);
    let reason = if checker && column == BoardColumn::InProgress {
        Some(CardMoveReason::Checking)
    } else if writer && iteration >= 2 && column == BoardColumn::ToTest {
        Some(CardMoveReason::FindingsReturned)
    } else {
        None
    };
    RoundMove { reason, iteration }
}

/// The move a card in `column` asks for when a unit of its per-card step starts: `verdict_step`
/// says the step hands in a verdict, `sent_back` that this attempt follows a send back at a
/// gate. A card in the Backlog or Blocked is `started`; one In progress is `checking` when the
/// step hands in a verdict, else it starts again where it stood; one in To test is `started`
/// again by a writing step (a unit that starts over, or the next writing step of the card); one
/// in Human review goes back to work only after a send back (`sent_back`). Done moves nothing.
#[must_use]
pub const fn start_move(
    column: BoardColumn,
    verdict_step: bool,
    sent_back: bool,
) -> Option<CardMoveReason> {
    match column {
        BoardColumn::Backlog | BoardColumn::Blocked => Some(CardMoveReason::Started),
        BoardColumn::InProgress if verdict_step => Some(CardMoveReason::Checking),
        BoardColumn::ToTest if !verdict_step => Some(CardMoveReason::Started),
        BoardColumn::HumanReview if sent_back => Some(CardMoveReason::SentBack),
        BoardColumn::InProgress
        | BoardColumn::ToTest
        | BoardColumn::HumanReview
        | BoardColumn::Done => None,
    }
}

/// How the loop ended in a run whose node snapshots are `nodes`, with the loop node's rounds.
/// A loop is approved when every checker's last answer approves ([`answer_approval`] of its text,
/// else its result), or when it broke on its data condition (`DataConditionMet`) and no checker's
/// last answer explicitly rejected. Any other break (round limit, time, tokens, quota, none
/// recorded) without every checker approving is not passed with that break. A loop with no
/// checker is `NoChecker`. It is called only for a run that succeeded; with no snapshot of the
/// loop node it gives `NotPassed { rounds: 0, reason: None }`.
#[must_use]
pub fn loop_outcome(card_loop: &CardLoop, nodes: &[NodeExecutionSnapshot]) -> LoopOutcome {
    if card_loop.checkers.is_empty() {
        return LoopOutcome::NoChecker;
    }
    let snapshot = |id: &NodeId| nodes.iter().find(|n| &n.node_id == id);
    let looped = snapshot(&card_loop.loop_node);
    let rounds = looped.map_or(0, |n| n.iteration);
    let (text, result) = (
        PortId::from(ports::HARNESS_OUT_TEXT),
        PortId::from(ports::HARNESS_OUT_RESULT),
    );
    let verdict = |id: &NodeId| {
        snapshot(id).and_then(|n| answer_approval(n.outputs.get(&text), n.outputs.get(&result)))
    };
    let reason = looped.and_then(|n| n.break_reason.clone());
    let met = matches!(reason, Some(BreakReason::DataConditionMet { .. }));
    let any_rejected = card_loop
        .checkers
        .iter()
        .any(|id| verdict(id) == Some(false));
    if every_checker_approved(card_loop, nodes) || (met && !any_rejected) {
        LoopOutcome::Approved { rounds }
    } else {
        LoopOutcome::NotPassed { rounds, reason }
    }
}

/// Whether every checker of the loop gave a last answer that reads as an approval
/// ([`answer_approval`] of its text, else its result): an explicit verdict of each, not a data
/// condition met while one of them said nothing readable. `false` for a loop with no checker.
#[must_use]
pub fn every_checker_approved(card_loop: &CardLoop, nodes: &[NodeExecutionSnapshot]) -> bool {
    let (text, result) = (
        PortId::from(ports::HARNESS_OUT_TEXT),
        PortId::from(ports::HARNESS_OUT_RESULT),
    );
    let approved = |id: &NodeId| {
        let snapshot = nodes.iter().find(|n| &n.node_id == id);
        snapshot.and_then(|n| answer_approval(n.outputs.get(&text), n.outputs.get(&result)))
            == Some(true)
    };
    !card_loop.checkers.is_empty() && card_loop.checkers.iter().all(approved)
}

/// The members of step `step_id` that write its work: its loop's writers, or, in a step with no
/// loop, every agent member without a gate role.
#[must_use]
pub fn step_writers(graph: &FlowGraph, step_id: &StepId) -> Vec<NodeId> {
    if let Some(found) = card_loop(graph, step_id) {
        return found.writers;
    }
    (graph.nodes.iter())
        .filter(|n| in_step(n, step_id))
        .filter(|n| matches!(n.kind, NodeKind::Agent { .. } | NodeKind::Harness { .. }))
        .filter(|n| n.ui_meta.as_ref().is_none_or(|m| m.gate_role.is_none()))
        .map(|n| n.id.clone())
        .collect()
}

/// The move of a card that left its per-card line: `passed_checks` when the checks of its
/// per-card steps passed and a later step or a card gate still reviews it, `checks_not_passed`
/// when they did not and a per-card step declares a card gate, else `next_round`. `None` when
/// nothing still reviews it: it goes Done.
#[must_use]
pub fn left_line_move(state: &SessionState, card_id: &CardId) -> Option<CardMoveReason> {
    if state.card_approved(card_id) {
        return None;
    }
    let per_card = state.turns.iter().filter(|t| t.per_card());
    if per_card
        .clone()
        .all(|t| state.checks_passed(t, Some(card_id)))
    {
        return Some(CardMoveReason::PassedChecks);
    }
    let gated = per_card.clone().any(PlannedTurn::gates_cards);
    Some(if gated {
        CardMoveReason::ChecksNotPassed
    } else {
        CardMoveReason::NextRound
    })
}

/// Whether the card is off its per-card line with every check passed: approved, or waiting
/// only for a card gate or a later review. A card that passes its line is re-tested with the
/// work that landed meanwhile before anyone reviews it.
#[must_use]
pub fn passes_line(state: &SessionState, card_id: &CardId) -> bool {
    if state.card_approved(card_id) {
        return true;
    }
    let mut per_card = state.turns.iter().filter(|t| t.per_card()).peekable();
    per_card.peek().is_some() && per_card.all(|t| state.checks_passed(t, Some(card_id)))
}

/// `graph` with the loop of `step_id` limited to one round when no checker is left in it (the
/// checker is off for the session): the writer is not run again for nothing. Any other graph
/// is returned as it is.
#[must_use]
pub fn once_without_checker(mut graph: FlowGraph, step_id: &StepId) -> FlowGraph {
    let unchecked = card_loop(&graph, step_id).filter(|l| l.checkers.is_empty());
    let Some(found) = unchecked else {
        return graph;
    };
    for node in &mut graph.nodes {
        if node.id == found.loop_node
            && let NodeKind::LoopController { policy } = &mut node.kind
        {
            policy.max_iterations = NonZeroU32::MIN;
        }
    }
    graph
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use flow_contracts::{
        FlowConfigFile, FlowEngineBackend as _, FlowValue, NodeRunStatus, QuotaStatus, TokenUsage,
    };
    use serde_json::json;

    use super::super::decide::tests::{Res, card, key, pass, run, sess, turn};
    use super::super::state::EngineEvent;
    use super::*;
    use crate::disabled_effects::bypass_disabled_nodes;

    fn team() -> Res<FlowGraph> {
        let text = include_str!("../../../../definitions/flows/tpl_software_factory.json");
        let cfg: FlowConfigFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
        crate::TurnRoundFlowEngine
            .compile_config_to_graph(&cfg)
            .map_err(|e| format!("{e:?}"))
    }

    fn ids(names: &[&str]) -> Vec<NodeId> {
        names.iter().map(|n| NodeId::from(*n)).collect()
    }

    fn steps(graph: &FlowGraph) -> Vec<FlowTurnDef> {
        (graph.ui_meta.iter())
            .flat_map(|m| m.turns.clone())
            .collect()
    }

    const IMPL: &str = "turn_3_impl";

    #[test]
    fn card_loop_reads_the_loop_its_checkers_and_writers_from_the_graph() -> Res<()> {
        let graph = team()?;
        let found = card_loop(&graph, &StepId::from(IMPL)).ok_or("no loop")?;
        let expected = CardLoop {
            loop_node: NodeId::from("dev-loop"),
            max_iterations: 3,
            checkers: ids(&["agent-qa"]),
            // The Breaker is off in the template but still a member: the run graph drops it.
            writers: ids(&["agent-backend-dev", "agent-frontend-dev", "agent-breaker"]),
        };
        assert_eq!(found, expected);
        assert_eq!(card_loop(&graph, &StepId::from("turn_1_spec")), None);
        // A node with a gate role in the step is no writer.
        let mut gated = graph;
        let front = (gated.nodes.iter_mut()).find(|n| n.id.as_str() == "agent-frontend-dev");
        let meta = front
            .and_then(|n| n.ui_meta.as_mut())
            .ok_or("no frontend dev")?;
        meta.gate_role = Some(flow_contracts::FlowGateRole::HumanReview);
        let found = card_loop(&gated, &StepId::from(IMPL)).ok_or("no loop")?;
        assert_eq!(found.writers, ids(&["agent-backend-dev", "agent-breaker"]));
        Ok(())
    }

    #[test]
    fn loop_limit_is_the_first_per_card_steps_round_limit_or_one() -> Res<()> {
        let graph = team()?;
        let all = steps(&graph);
        assert_eq!(loop_limit(&graph, &all), 3);
        assert_eq!(loop_limit(&graph, &[]), 1);
        let mut no_loop = (all.into_iter())
            .find(|s| s.id.as_str() == "turn_1_spec")
            .ok_or("no spec step")?;
        no_loop.step_mode = Some(StepMode::PerCardLoop);
        assert_eq!(loop_limit(&graph, &[no_loop]), 1);
        Ok(())
    }

    #[test]
    fn round_move_says_what_a_starting_member_means() {
        use BoardColumn::{InProgress, ToTest};
        use CardMoveReason::{Checking, FindingsReturned};
        let l = CardLoop {
            loop_node: NodeId::from("loop"),
            max_iterations: 3,
            checkers: ids(&["check"]),
            writers: ids(&["dev"]),
        };
        for (node, iteration, column, reason) in [
            ("check", 1, InProgress, Some(Checking)),
            ("check", 2, ToTest, None),
            ("dev", 1, InProgress, None),
            ("dev", 2, ToTest, Some(FindingsReturned)),
            ("dev", 1, ToTest, None),
            ("dev", 2, InProgress, None),
            ("other", 2, ToTest, None),
        ] {
            let got = round_move(&l, &NodeId::from(node), iteration, column);
            assert_eq!(
                got,
                RoundMove { reason, iteration },
                "{node} {iteration} {column:?}"
            );
        }
    }

    #[test]
    fn start_move_says_what_a_starting_unit_asks_of_its_card() {
        use BoardColumn::{Backlog, Blocked, Done, HumanReview, InProgress, ToTest};
        use CardMoveReason::{Checking, SentBack, Started};
        // (column, the step hands in a verdict, after a send back, the move)
        for (column, verdict, sent_back, reason) in [
            (Backlog, false, false, Some(Started)),
            (Backlog, true, false, Some(Started)),
            (Blocked, false, false, Some(Started)),
            (Blocked, true, true, Some(Started)),
            (InProgress, false, false, None),
            (InProgress, true, false, Some(Checking)),
            (ToTest, false, false, Some(Started)),
            (ToTest, true, false, None),
            (HumanReview, false, true, Some(SentBack)),
            (HumanReview, true, true, Some(SentBack)),
            (HumanReview, false, false, None),
            (Done, false, true, None),
            (Done, true, false, None),
        ] {
            let got = start_move(column, verdict, sent_back);
            assert_eq!(got, reason, "{column:?} {verdict} {sent_back}");
        }
    }

    /// A daemon restart in the middle of a loop leaves the card in To test and starts the
    /// unit's run again at round 1: the start puts the card back In progress, so the checker's
    /// first start moves it to To test again and the writer's second round brings it back.
    #[test]
    fn a_unit_started_again_in_the_middle_of_its_loop_moves_its_card_as_a_first_run() {
        use super::super::cards::{Mover, check_move};
        let l = CardLoop {
            loop_node: NodeId::from("loop"),
            max_iterations: 3,
            checkers: ids(&["check"]),
            writers: ids(&["dev"]),
        };
        let mut column = ToTest;
        let mut moves = Vec::new();
        let mut apply = |column: &mut BoardColumn, reason: Option<CardMoveReason>| {
            if let Some(reason) = reason
                && let Ok(to) = check_move(reason, Mover::Run, *column)
            {
                moves.push((reason, to));
                *column = to;
            }
        };
        let first = start_move(column, false, false);
        apply(&mut column, first);
        for (node, iteration) in [("dev", 1), ("check", 1), ("dev", 2), ("check", 2)] {
            let found = round_move(&l, &NodeId::from(node), iteration, column).reason;
            apply(&mut column, found);
        }
        use BoardColumn::{InProgress, ToTest};
        use CardMoveReason::{Checking, FindingsReturned, Started};
        let want = [
            (Started, InProgress),
            (Checking, ToTest),
            (FindingsReturned, InProgress),
            (Checking, ToTest),
        ];
        assert_eq!(moves, want);
    }

    fn snapshot(
        id: &str,
        iteration: u32,
        outputs: BTreeMap<PortId, FlowValue>,
    ) -> NodeExecutionSnapshot {
        NodeExecutionSnapshot {
            node_id: NodeId::from(id),
            status: NodeRunStatus::Succeeded,
            iteration,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            break_reason: None,
            outputs,
            log_asset: None,
            error: None,
            composed_prompt: None,
        }
    }

    /// The answers of `coordinator.rs`'s `loop_exit_when_approved_ends_on_a_checker_that_approves`.
    #[test]
    fn loop_outcome_reads_the_break_and_the_checkers_last_answer() {
        let tests_passed = json!({"tests_passed": true});
        let data = BreakReason::DataConditionMet { predicate_index: 0 };
        let limit = BreakReason::MaxIterationsReached;
        let not = |rounds, reason: &BreakReason| LoopOutcome::NotPassed {
            rounds,
            reason: Some(reason.clone()),
        };
        let l = CardLoop {
            loop_node: NodeId::from("loop_ctrl"),
            max_iterations: 3,
            checkers: ids(&["check"]),
            writers: ids(&["dev"]),
        };
        for (text, result, rounds, reason, outcome) in [
            (
                "approved\nAll tests pass.",
                None,
                1,
                &data,
                LoopOutcome::Approved { rounds: 1 },
            ),
            (
                "rejected: the login test fails",
                None,
                3,
                &limit,
                not(3, &limit),
            ),
            (
                "approved",
                None,
                3,
                &limit,
                LoopOutcome::Approved { rounds: 3 },
            ),
            (
                "rejected",
                None,
                2,
                &BreakReason::TimeoutReached,
                not(2, &BreakReason::TimeoutReached),
            ),
            (
                "**Approved**",
                None,
                1,
                &data,
                LoopOutcome::Approved { rounds: 1 },
            ),
            (
                "All checks ran.",
                Some(&tests_passed),
                2,
                &data,
                LoopOutcome::Approved { rounds: 2 },
            ),
        ] {
            let mut looped = snapshot("loop_ctrl", rounds, BTreeMap::new());
            looped.break_reason = Some(reason.clone());
            let mut outputs = BTreeMap::from([(
                PortId::from(ports::HARNESS_OUT_TEXT),
                FlowValue::Text(text.to_owned()),
            )]);
            if let Some(json) = result {
                outputs.insert(
                    PortId::from(ports::HARNESS_OUT_RESULT),
                    FlowValue::Json(json.clone()),
                );
            }
            let nodes = [looped, snapshot("check", rounds, outputs)];
            assert_eq!(loop_outcome(&l, &nodes), outcome, "{text:?} / {result:?}");
            // Only a verdict the checker wrote counts as its approval: a condition met while
            // its answer reads as none ("All checks ran.") passes the loop and is no approval.
            let explicit = text.starts_with("approved") || text == "**Approved**";
            assert_eq!(every_checker_approved(&l, &nodes), explicit, "{text:?}");
        }
        let no_snapshot = LoopOutcome::NotPassed {
            rounds: 0,
            reason: None,
        };
        assert_eq!(loop_outcome(&l, &[]), no_snapshot);
        let unchecked = CardLoop {
            checkers: Vec::new(),
            ..l
        };
        assert_eq!(loop_outcome(&unchecked, &[]), LoopOutcome::NoChecker);
    }

    #[test]
    fn left_line_move_says_where_a_card_that_left_its_line_goes() -> Res<()> {
        use CardMoveReason::{ChecksNotPassed, NextRound, PassedChecks};
        let gate = json!({"step_mode": "per_card_loop", "gate": {"kind": "approve_card"}});
        let per_card = json!({"step_mode": "per_card_loop"});
        let review = json!({"output_kind": "Verdict"});
        for (impl_step, reviewed, verdict, expected) in [
            (&per_card, false, None, None),
            (&per_card, true, None, Some(PassedChecks)),
            (&per_card, false, Some(false), Some(NextRound)),
            (&gate, false, Some(false), Some(ChecksNotPassed)),
            // Its card gate still reviews a card that passed: it does not go Done yet.
            (&gate, false, Some(true), Some(PassedChecks)),
            (&gate, false, None, Some(PassedChecks)),
        ] {
            let mut turns = vec![turn("impl", 1, impl_step.clone())?];
            if reviewed {
                turns.push(turn("review", 2, review.clone())?);
            }
            let k = key("impl", Some("C1"), 1)?;
            let mut s = pass(sess(turns, &[card("C1", &[])])?, &k)?;
            if let Some(approved) = verdict {
                s = run(
                    s,
                    &[EngineEvent::VerdictGiven {
                        key: k.clone(),
                        approved,
                    }],
                )?;
            }
            let card_id = k.card_id.ok_or("card")?;
            assert_eq!(
                left_line_move(&s, &card_id),
                expected,
                "{impl_step} {reviewed} {verdict:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn once_without_checker_runs_an_unchecked_loop_once() -> Res<()> {
        let graph = team()?;
        let step = StepId::from(IMPL);
        let limit =
            |g: &FlowGraph| card_loop(g, &step).map(|l| (l.checkers.len(), l.max_iterations));
        assert_eq!(
            limit(&once_without_checker(graph.clone(), &step)),
            Some((1, 3))
        );
        let off = BTreeSet::from([NodeId::from("agent-qa")]);
        let unchecked = bypass_disabled_nodes(&graph, &off);
        assert_eq!(limit(&unchecked), Some((0, 3)));
        assert_eq!(limit(&once_without_checker(unchecked, &step)), Some((0, 1)));
        Ok(())
    }

    #[test]
    fn card_loop_excludes_workspace_and_asset_loopback_sources_from_checkers() -> Res<()> {
        let mut graph = team()?;
        graph.edges.push(flow_contracts::FlowEdge {
            id: "edge-ws-back".to_owned(),
            source_node: NodeId::from("agent-backend-dev"),
            source_port: PortId::from(ports::HARNESS_OUT_WORKSPACE),
            target_node: NodeId::from("dev-loop"),
            target_port: PortId::from(ports::LOOP_FEEDBACK),
            kind: EdgeKind::LoopBack,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        });
        graph.edges.push(flow_contracts::FlowEdge {
            id: "edge-asset-back".to_owned(),
            source_node: NodeId::from("agent-frontend-dev"),
            source_port: PortId::from(ports::HARNESS_OUT_ASSET),
            target_node: NodeId::from("dev-loop"),
            target_port: PortId::from(ports::LOOP_FEEDBACK),
            kind: EdgeKind::LoopBack,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        });
        let found = card_loop(&graph, &StepId::from(IMPL)).ok_or("no loop")?;
        assert_eq!(found.checkers, ids(&["agent-qa"]));
        assert_eq!(
            found.writers,
            ids(&["agent-backend-dev", "agent-frontend-dev", "agent-breaker"])
        );
        Ok(())
    }

    #[test]
    fn loop_outcome_with_two_checkers_requires_both_to_approve() {
        let data = BreakReason::DataConditionMet { predicate_index: 0 };
        let limit = BreakReason::MaxIterationsReached;
        let not = |rounds, reason: &BreakReason| LoopOutcome::NotPassed {
            rounds,
            reason: Some(reason.clone()),
        };
        let l = CardLoop {
            loop_node: NodeId::from("loop_ctrl"),
            max_iterations: 3,
            checkers: ids(&["check_a", "check_b"]),
            writers: ids(&["dev"]),
        };
        let text_out = |s: &str| {
            BTreeMap::from([(
                PortId::from(ports::HARNESS_OUT_TEXT),
                FlowValue::Text(s.to_owned()),
            )])
        };
        for (a_text, b_text, rounds, reason, expected) in [
            (
                "rejected\nmissing tests",
                "approved",
                1,
                &data,
                not(1, &data),
            ),
            (
                "approved",
                "rejected\nsecurity issue",
                1,
                &data,
                not(1, &data),
            ),
            (
                "rejected\nmissing tests",
                "approved",
                3,
                &limit,
                not(3, &limit),
            ),
            ("approved", "Looks fine to me", 3, &limit, not(3, &limit)),
            (
                "approved",
                "approved",
                2,
                &data,
                LoopOutcome::Approved { rounds: 2 },
            ),
            (
                "approved",
                "approved",
                3,
                &limit,
                LoopOutcome::Approved { rounds: 3 },
            ),
        ] {
            let mut looped = snapshot("loop_ctrl", rounds, BTreeMap::new());
            looped.break_reason = Some(reason.clone());
            let nodes = [
                looped,
                snapshot("check_a", rounds, text_out(a_text)),
                snapshot("check_b", rounds, text_out(b_text)),
            ];
            assert_eq!(
                loop_outcome(&l, &nodes),
                expected,
                "a={a_text:?} b={b_text:?} reason={reason:?}"
            );
        }
    }
}

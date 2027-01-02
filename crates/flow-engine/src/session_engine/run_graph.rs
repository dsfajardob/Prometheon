//! The graph a session runs and the step each of its turns runs, out of its launch snapshot.
//! The session driver and card planning (owner routes) both build them here, so the owners a
//! card is checked against are the agents its run starts. Pure.

use std::collections::BTreeSet;

use flow_contracts::{
    ContractResult, EdgeInteraction, EdgeKind, FlowEdge, FlowEngineBackend, FlowGraph, FlowNode,
    FlowTurnDef, FlowValue, NodeId, NodeKind, SessionLaunchSnapshot, SessionTurn, StepInputDef,
};

use super::custom_turns::strictness;
use crate::{TurnRoundFlowEngine, disabled_effects::bypass_disabled_nodes};

/// The graph a session launched as `snap` runs: its flow compiled, with the nodes off for the
/// session passed over ([`bypass_disabled_nodes`]: their downstream is handed what they would
/// have been handed), the launch values of its text inputs and the values it was given
/// (`ui_meta.given`, read as `given.<name>`). The set START froze at launch is exact (the
/// flow's own off flags are already in it, less the nodes the session turned back on, plus the
/// nodes the start turned off because they cannot work here); older snapshots fall back to the
/// session's own switches on top of the flow's flags.
///
/// # Errors
/// The flow does not compile.
pub fn session_run_graph(snap: &SessionLaunchSnapshot) -> ContractResult<FlowGraph> {
    let mut compiled = TurnRoundFlowEngine.compile_config_to_graph(&snap.flow)?;
    let off: BTreeSet<NodeId> = match &snap.disabled_node_ids {
        Some(exact) => {
            compiled.nodes.iter_mut().for_each(clear_off_flags);
            exact.iter().cloned().collect()
        }
        None => (snap.node_overrides.iter().flatten())
            .filter(|o| o.changes.enabled == Some(false))
            .map(|o| o.node_id.clone())
            .collect(),
    };
    let mut graph = bypass_disabled_nodes(&compiled, &off);
    carry_inputs(&compiled, &mut graph);
    // Launch values of text inputs, keyed by the Input node's id.
    if let Some(named) = &snap.named_inputs {
        for node in &mut graph.nodes {
            if let (NodeKind::Input { value }, Some(text)) =
                (&mut node.kind, named.get(node.id.as_str()))
                && matches!(value, FlowValue::Text(_))
            {
                *value = FlowValue::Text(text.clone());
            }
        }
    }
    if let Some(given) = &snap.given_values {
        graph.ui_meta.get_or_insert_with(Default::default).given = Some(given.clone());
    }
    Ok(graph)
}

/// Each step's `inputs` entry for a node that is off narrows the nodes that stand in for it:
/// "Nothing of `build`" with `build` off takes nothing of what replaces it. A step keeps one
/// entry per node, as the launch check asks: of two the stricter ([`strictness`]), and on a
/// tie the one it had.
fn carry_inputs(compiled: &FlowGraph, graph: &mut FlowGraph) {
    let on: BTreeSet<NodeId> = graph.nodes.iter().map(|n| n.id.clone()).collect();
    let steps = graph.ui_meta.iter_mut().flat_map(|m| &mut m.turns);
    for inputs in steps.filter_map(|t| t.inputs.as_mut()) {
        let off = |i: &&StepInputDef| !on.contains(&NodeId::from(i.source()));
        let moved: Vec<StepInputDef> = inputs.iter().filter(off).cloned().collect();
        for entry in &moved {
            let from = NodeId::from(entry.source());
            for to in stand_ins(compiled, &on, &from, compiled.nodes.len()) {
                let carried = with_source(entry, to.to_string());
                match inputs.iter_mut().find(|i| i.source() == to.as_str()) {
                    Some(own) if strictness(&carried) < strictness(own) => *own = carried,
                    Some(_) => {}
                    None => inputs.push(carried),
                }
            }
        }
    }
}

/// The nodes that are on and whose output reaches `id` through nodes that are off, at most
/// `depth` nodes up.
fn stand_ins(graph: &FlowGraph, on: &BTreeSet<NodeId>, id: &NodeId, depth: usize) -> Vec<NodeId> {
    let handoff = |e: &&FlowEdge| {
        e.kind == EdgeKind::Forward && e.interaction != Some(EdgeInteraction::Conversation)
    };
    let ins = (graph.edges.iter()).filter(|e| &e.target_node == id && depth > 0 && handoff(e));
    ins.flat_map(|e| {
        if on.contains(&e.source_node) {
            vec![e.source_node.clone()]
        } else {
            stand_ins(graph, on, &e.source_node, depth.saturating_sub(1))
        }
    })
    .collect()
}

fn with_source(entry: &StepInputDef, to: String) -> StepInputDef {
    let mut entry = entry.clone();
    let (StepInputDef::Whole { source }
    | StepInputDef::SelectedFields { source, .. }
    | StepInputDef::None { source }) = &mut entry;
    *source = to;
    entry
}

/// Clears a node's own off flags: the launch snapshot's set decides which nodes are off.
fn clear_off_flags(node: &mut FlowNode) {
    if let Some(meta) = node.ui_meta.as_mut() {
        meta.enabled = None;
        if let Some(patch) = meta.override_patch.as_mut() {
            patch.enabled = None;
        }
    }
    if let NodeKind::Agent {
        overrides: Some(ov),
        ..
    } = &mut node.kind
    {
        ov.enabled = None;
    }
}

/// Each of `turns` in order, with the step of `steps` it runs, found by the step's id. A
/// session launched before turns named their step (no turn names one) pairs them by position.
/// `None`: the turn runs no step.
#[must_use]
pub fn turn_steps<'a>(
    turns: &'a [SessionTurn],
    steps: &'a [FlowTurnDef],
) -> Vec<(&'a SessionTurn, Option<&'a FlowTurnDef>)> {
    let by_position = turns.iter().all(|t| t.step_id.is_none());
    let mut ordered: Vec<&FlowTurnDef> = steps.iter().collect();
    ordered.sort_by_key(|s| s.order_index);
    let mut sorted: Vec<&SessionTurn> = turns.iter().collect();
    sorted.sort_by_key(|t| t.order_index);
    (sorted.into_iter().enumerate())
        .map(|(index, turn)| {
            let step = match &turn.step_id {
                Some(id) => steps.iter().find(|s| &s.id == id),
                None => ordered.get(index).copied().filter(|_| by_position),
            };
            (turn, step)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use flow_contracts::{PortId, ports};
    use serde_json::{Value, json};

    use super::*;
    use crate::session_engine::slice_compiler::{EntryInputs, compile_turn_slice};

    /// `review` takes Nothing (or some fields) of `build`; `build` is off for the session, so
    /// `plan` hands its output to `review` in its place, and the entry applies to it. The step
    /// keeps one entry for `plan` (the stricter; on a tie its own), so the launch check passes:
    /// (a) `review` also has its own entry for `plan`, (b) `plan` hands to `build` twice, (c)
    /// `refine`, off too, also stands on `plan`.
    #[test]
    fn the_entry_of_a_node_that_is_off_narrows_its_stand_in() -> Result<(), String> {
        let step = |id: &str, i: u32, inputs: Value| {
            json!({ "id": id, "order_index": i, "title": id, "description": "",
                "inputs": inputs })
        };
        let agent = |id: &str, step: &str| {
            json!({ "node_id": id, "label": id, "agent_id": "agt", "turn_id": step,
                "position": { "x": 0, "y": 0 } })
        };
        let link = |id: &str, (from, port): (&str, &str), to: &str| {
            json!({ "id": id, "from_node": from, "from_port": port, "to_node": to,
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" })
        };
        let object = json!({ "keep": 1, "drop": "MARKER" });
        let entry = EntryInputs::from([(
            (NodeId::from("plan"), PortId::from(ports::HARNESS_OUT_TEXT)),
            FlowValue::Text(object.to_string()),
        )]);
        let some = |source: &str, field: &str| {
            let fields = [field];
            json!({ "mode": "selected_fields", "source": source, "fields": fields })
        };
        let none = |source: &str| json!({ "mode": "none", "source": source });
        let whole = json!({ "mode": "whole", "source": "plan" });
        let (text, build, refine) = (("plan", "text"), ("build", "text"), ("refine", "text"));
        let base = [link("e1", text, "build"), link("e2", build, "review")];
        let direct = link("e3", text, "review");
        let twice = json!({ "id": "e4", "from_node": "plan", "from_port": "text",
            "to_node": "build", "to_port": "feedback", "kind": "Forward",
            "interaction": "OutputHandoff" });
        let shared = [link("e5", text, "refine"), link("e6", refine, "review")];
        let kept = json!({ "keep": 1 }).to_string();
        // (row; review's entries; more hand-offs; what `plan` hands on; review's entry for plan)
        let rows = [
            ("nothing", vec![none("build")], vec![], "", none("plan")),
            (
                "some",
                vec![some("build", "keep")],
                vec![],
                &kept,
                some("plan", "keep"),
            ),
            (
                "(a) own, stricter moved",
                vec![whole, none("build")],
                vec![direct.clone()],
                "",
                none("plan"),
            ),
            (
                "(a) own, tie",
                vec![some("plan", "keep"), some("build", "drop")],
                vec![direct],
                &kept,
                some("plan", "keep"),
            ),
            (
                "(b) fed twice",
                vec![none("build")],
                vec![twice],
                "",
                none("plan"),
            ),
            (
                "(c) shared",
                vec![some("refine", "keep"), none("build")],
                shared.to_vec(),
                "",
                none("plan"),
            ),
        ];
        let mut wrong = Vec::new();
        for (row, takes, more, want, own) in rows {
            let snap: SessionLaunchSnapshot = serde_json::from_value(json!({
                "flow": { "schema_version": 1, "flow_id": "flw_t", "name": "T",
                    "description": "", "is_template": false,
                    "engine_class": "TurnRoundFlowEngine",
                    "start_node": { "node_id": "start", "label": "Start",
                        "position": { "x": 0, "y": 0 } },
                    "end_node": { "node_id": "end", "label": "End",
                        "position": { "x": 9, "y": 0 } },
                    "turns": [step("s1", 1, Value::Null), step("s2", 2, Value::Null),
                        step("s3", 3, json!(takes))],
                    "inputs": [], "loops": [],
                    "agents": [agent("plan", "s1"), agent("build", "s2"), agent("refine", "s2"),
                        agent("review", "s3")],
                    "connections": base.iter().chain(&more).collect::<Vec<_>>() },
                "skipped_step_ids": [], "disabled_node_ids": ["build", "refine"],
                "launched_at_utc_ms": 0
            }))
            .map_err(|e| e.to_string())?;
            let graph = session_run_graph(&snap).map_err(|e| e.to_string())?;
            // The driver hands the launch step, as the flow file has it.
            let review = snap.flow.turns.get(2).ok_or("no review step")?;
            let slice = compile_turn_slice(&graph, review, &[], &entry, None);
            let slice = slice.map_err(|e| format!("{row}: {e:?}"))?;
            let held = (slice.graph.nodes.iter())
                .find(|n| n.id.as_str() == "entry__plan__text")
                .map(|n| n.kind.clone());
            let steps = slice.graph.ui_meta.iter().flat_map(|m| &m.turns);
            let entries = steps.flat_map(|t| t.inputs.iter().flatten());
            let for_plan: Vec<Value> = (entries.filter(|i| i.source() == "plan"))
                .map(|i| serde_json::to_value(i).unwrap_or_default())
                .collect();
            let problems = crate::custom_turns::step_problems(&slice.graph, &|_| false);
            let errors: Vec<_> = (problems.iter())
                .filter(|p| p.severity == flow_contracts::ValidationSeverity::Error)
                .map(|p| p.message.clone())
                .collect();
            let value = FlowValue::Text(want.to_owned());
            if held != Some(NodeKind::Input { value }) || for_plan != [own] || !errors.is_empty() {
                wrong.push(format!("{row}: {held:?} {for_plan:?} {errors:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        Ok(())
    }

    /// A node the start turned off (in the frozen set) is passed over like any node that is off,
    /// and the values the session was given reach the graph it runs.
    #[test]
    fn the_run_graph_passes_over_nodes_the_start_turned_off_and_holds_what_it_was_given()
    -> Result<(), String> {
        let agent = |id: &str| {
            json!({ "node_id": id, "label": id, "agent_id": "agt",
            "turn_id": "s1", "position": { "x": 0, "y": 0 } })
        };
        let link = |id: &str, from: &str, to: &str| {
            json!({ "id": id, "from_node": from,
            "from_port": if from == "start" { "out" } else { "text" }, "to_node": to,
            "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" })
        };
        let given = json!({ "way": "picture" });
        for (given_values, want) in [(given.clone(), Some(given)), (Value::Null, None)] {
            let snap: SessionLaunchSnapshot = serde_json::from_value(json!({
                "flow": { "schema_version": 1, "flow_id": "flw_t", "name": "T",
                    "description": "", "is_template": false,
                    "engine_class": "TurnRoundFlowEngine",
                    "start_node": { "node_id": "start", "label": "Start",
                        "position": { "x": 0, "y": 0 } },
                    "end_node": { "node_id": "end", "label": "End",
                        "position": { "x": 9, "y": 0 } },
                    "turns": [{ "id": "s1", "order_index": 1, "title": "Make",
                        "description": "" }],
                    "inputs": [], "loops": [], "agents": [agent("pic"), agent("rev")],
                    "connections": [link("e1", "start", "pic"), link("e2", "pic", "rev")] },
                "skipped_step_ids": [], "disabled_node_ids": ["pic"],
                "given_values": given_values, "launched_at_utc_ms": 0
            }))
            .map_err(|e| e.to_string())?;
            let graph = session_run_graph(&snap).map_err(|e| e.to_string())?;
            let ids = |n: &FlowNode| n.id.to_string();
            assert!(!graph.nodes.iter().map(ids).any(|id| id == "pic"));
            let edges: Vec<(&str, &str)> = (graph.edges.iter())
                .map(|e| (e.source_node.as_str(), e.target_node.as_str()))
                .collect();
            assert!(edges.contains(&("start", "rev")), "{edges:?}");
            let got = graph.ui_meta.and_then(|m| m.given);
            assert_eq!(
                serde_json::to_value(got).map_err(|e| e.to_string())?,
                json!(want)
            );
        }
        Ok(())
    }
}

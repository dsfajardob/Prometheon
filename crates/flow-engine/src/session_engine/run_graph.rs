//! The graph a session runs and the step each of its turns runs, out of its launch snapshot.
//! The session driver and card planning (owner routes) both build them here, so the owners a
//! card is checked against are the agents its run starts. Pure.

use std::collections::BTreeSet;

use flow_contracts::{
    ContractResult, EdgeInteraction, EdgeKind, FlowEdge, FlowEngineBackend, FlowGraph, FlowNode,
    FlowTurnDef, FlowValue, NodeId, NodeKind, SessionLaunchSnapshot, SessionTurn, StepInputDef,
};

use crate::{TurnRoundFlowEngine, disabled_effects::bypass_disabled_nodes};

/// The graph a session launched as `snap` runs: its flow compiled, with the nodes off for the
/// session passed over ([`bypass_disabled_nodes`]: their downstream is handed what they would
/// have been handed) and the launch values of its text inputs. The set START froze at launch
/// is exact (the flow's own off flags are already in it, less the nodes the session turned
/// back on); older snapshots fall back to the session's own switches on top of the flow's
/// flags.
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
    Ok(graph)
}

/// Each step's `inputs` entry for a node that is off narrows the nodes that stand in for it:
/// "Nothing of `build`" with `build` off takes nothing of what replaces it. Of two entries for
/// one node the stricter wins ([`super::custom_turns::step_input`]).
fn carry_inputs(compiled: &FlowGraph, graph: &mut FlowGraph) {
    let on: BTreeSet<NodeId> = graph.nodes.iter().map(|n| n.id.clone()).collect();
    let steps = graph.ui_meta.iter_mut().flat_map(|m| &mut m.turns);
    for inputs in steps.filter_map(|t| t.inputs.as_mut()) {
        let mut carried = Vec::new();
        for entry in inputs
            .iter()
            .filter(|i| !on.contains(&NodeId::from(i.source())))
        {
            let depth = compiled.nodes.len();
            let to = stand_ins(compiled, &on, &NodeId::from(entry.source()), depth);
            carried.extend(to.into_iter().map(|to| with_source(entry, to.to_string())));
        }
        inputs.extend(carried);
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
    /// `plan` hands its output to `review` in its place, and the entry applies to it.
    #[test]
    fn the_entry_of_a_node_that_is_off_narrows_its_stand_in() -> Result<(), String> {
        let step = |id: &str, i: u32, inputs: Value| json!({ "id": id, "order_index": i, "title": id, "description": "", "inputs": inputs });
        let agent = |id: &str, step: &str| {
            json!({ "node_id": id, "label": id, "agent_id": "agt", "turn_id": step,
                "position": { "x": 0, "y": 0 } })
        };
        let link = |id: &str, from: &str, to: &str| {
            json!({ "id": id, "from_node": from, "from_port": "text", "to_node": to,
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" })
        };
        let object = json!({ "keep": 1, "drop": "MARKER" });
        let entry = EntryInputs::from([(
            (NodeId::from("plan"), PortId::from(ports::HARNESS_OUT_TEXT)),
            FlowValue::Text(object.to_string()),
        )]);
        let some = json!({ "mode": "selected_fields", "source": "build", "fields": ["keep"] });
        let none = json!({ "mode": "none", "source": "build" });
        for (takes, want) in [
            (none, String::new()),
            (some, json!({ "keep": 1 }).to_string()),
        ] {
            let snap: SessionLaunchSnapshot = serde_json::from_value(json!({
                "flow": { "schema_version": 1, "flow_id": "flw_t", "name": "T",
                    "description": "", "is_template": false,
                    "engine_class": "TurnRoundFlowEngine",
                    "start_node": { "node_id": "start", "label": "Start",
                        "position": { "x": 0, "y": 0 } },
                    "end_node": { "node_id": "end", "label": "End", "position": { "x": 9, "y": 0 } },
                    "turns": [step("s1", 1, Value::Null), step("s2", 2, Value::Null),
                        step("s3", 3, json!([takes]))],
                    "inputs": [], "loops": [],
                    "agents": [agent("plan", "s1"), agent("build", "s2"), agent("review", "s3")],
                    "connections": [link("e1", "plan", "build"), link("e2", "build", "review")] },
                "skipped_step_ids": [], "disabled_node_ids": ["build"], "launched_at_utc_ms": 0
            }))
            .map_err(|e| e.to_string())?;
            let graph = session_run_graph(&snap).map_err(|e| e.to_string())?;
            // The driver hands the launch step, as the flow file has it.
            let review = snap.flow.turns.get(2).ok_or("no review step")?;
            let slice = compile_turn_slice(&graph, review, &[], &entry, None);
            let slice = slice.map_err(|e| format!("{e:?}"))?;
            let held = (slice.graph.nodes.iter())
                .find(|n| n.id.as_str() == "entry__plan__text")
                .map(|n| n.kind.clone());
            let want = NodeKind::Input {
                value: FlowValue::Text(want),
            };
            assert_eq!(held, Some(want), "{:?}", review.inputs);
        }
        Ok(())
    }
}

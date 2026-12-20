//! The graph a session runs and the step each of its turns runs, out of its launch snapshot.
//! The session driver and card planning (owner routes) both build them here, so the owners a
//! card is checked against are the agents its run starts. Pure.

use std::collections::BTreeSet;

use flow_contracts::{
    ContractResult, FlowEngineBackend, FlowGraph, FlowNode, FlowTurnDef, FlowValue, NodeId,
    NodeKind, SessionLaunchSnapshot, SessionTurn,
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

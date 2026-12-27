//! Pure graph impact predictor for disabled flow nodes (HC7, zero I/O).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use flow_contracts::{
    DisabledImpactSeverity as Sev, DisabledNodeEffect, EdgeInteraction, EdgeKind, FlowEdge,
    FlowGraph, FlowNode, FlowTurnDef, NodeId, NodeKind, PortDataType, PortId, StepId,
};

use crate::{custom_turns::step_last_nodes, validator::validate_flow};

pub(crate) fn is_disabled(node: &FlowNode) -> bool {
    let ui = node.ui_meta.as_ref();
    ui.and_then(|m| m.enabled) == Some(false)
        || ui
            .and_then(|m| m.override_patch.as_ref())
            .and_then(|o| o.enabled)
            == Some(false)
        || match &node.kind {
            NodeKind::Agent {
                overrides: Some(ov),
                ..
            } => ov.enabled == Some(false),
            NodeKind::Agent {
                overrides: None, ..
            }
            | NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => false,
        }
}

fn turn_id(node: &FlowNode) -> Option<&StepId> {
    node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref())
}

/// A node that does a step's work: an agent or a flow step.
const fn is_worker(node: &FlowNode) -> bool {
    matches!(node.kind, NodeKind::Agent { .. } | NodeKind::SubFlow { .. })
}

fn agent_count(graph: &FlowGraph) -> usize {
    graph.nodes.iter().filter(|n| is_worker(n)).count()
}

fn affected_downstream(graph: &FlowGraph, start_id: &NodeId) -> Vec<NodeId> {
    let ends: BTreeSet<&NodeId> = graph
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::End {}))
        .map(|n| &n.id)
        .collect();
    let (mut visited, mut out, mut q) = (
        BTreeSet::from([start_id.clone()]),
        BTreeSet::new(),
        VecDeque::from([start_id.clone()]),
    );
    while let Some(cur) = q.pop_front() {
        for e in &graph.edges {
            if e.source_node != cur {
                continue;
            }
            let keep = match e.interaction.unwrap_or_default() {
                EdgeInteraction::OutputHandoff | EdgeInteraction::Conversation => true,
                EdgeInteraction::NextRound => false,
            };
            if keep && visited.insert(e.target_node.clone()) {
                if !ends.contains(&e.target_node) {
                    out.insert(e.target_node.clone());
                }
                q.push_back(e.target_node.clone());
            }
        }
    }
    out.into_iter().collect()
}

pub(crate) fn reduce_graph(graph: &FlowGraph, disabled: &BTreeSet<NodeId>) -> FlowGraph {
    let mut reduced = graph.clone();
    reduced.nodes.retain(|n| !disabled.contains(&n.id));
    for n in &mut reduced.nodes {
        if matches!(n.kind, NodeKind::LoopController { .. })
            && let Some(ms) = n.ui_meta.as_mut().and_then(|m| m.loop_member_ids.as_mut())
        {
            ms.retain(|id| !disabled.contains(id));
        }
    }
    reduced
        .edges
        .retain(|e| !disabled.contains(&e.source_node) && !disabled.contains(&e.target_node));
    reduced
}

fn turn_agent_counts(graph: &FlowGraph) -> BTreeMap<&StepId, usize> {
    let mut counts = BTreeMap::new();
    for node in &graph.nodes {
        if is_worker(node)
            && let Some(tid) = turn_id(node)
        {
            *counts.entry(tid).or_insert(0) += 1;
        }
    }
    counts
}

fn check_ports_and_loops(
    graph: &FlowGraph,
    reduced: &FlowGraph,
    disabled: &BTreeSet<NodeId>,
    node: &FlowNode,
    errors: &mut Vec<String>,
) {
    let red_nodes: BTreeMap<&NodeId, &FlowNode> =
        reduced.nodes.iter().map(|n| (&n.id, n)).collect();
    for e in &graph.edges {
        if e.source_node == node.id
            && e.kind == EdgeKind::Forward
            && e.interaction.unwrap_or_default() == EdgeInteraction::OutputHandoff
            && !disabled.contains(&e.target_node)
            && let Some(target) = red_nodes.get(&e.target_node)
            && target
                .inputs
                .iter()
                .any(|p| p.id == e.target_port && p.required)
            && !reduced
                .edges
                .iter()
                .any(|re| re.target_node == e.target_node && re.target_port == e.target_port)
        {
            errors.push(format!(
                "Downstream '{}' required port '{}' has no remaining incoming edges",
                e.target_node, e.target_port
            ));
        }
    }

    let node_parent = node
        .ui_meta
        .as_ref()
        .and_then(|m| m.parent_loop_id.as_ref());
    for lc in reduced
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::LoopController { .. }))
    {
        let rem_explicit = lc
            .ui_meta
            .as_ref()
            .and_then(|m| m.loop_member_ids.as_ref())
            .map_or(0, Vec::len);
        let rem_parent = reduced
            .nodes
            .iter()
            .filter(|n| n.ui_meta.as_ref().and_then(|m| m.parent_loop_id.as_ref()) == Some(&lc.id))
            .count();
        if rem_explicit > 0 || rem_parent > 0 {
            continue;
        }
        let orig_member = graph
            .nodes
            .iter()
            .find(|n| n.id == lc.id)
            .and_then(|o| o.ui_meta.as_ref())
            .and_then(|m| m.loop_member_ids.as_ref())
            .is_some_and(|ms| ms.contains(&node.id));
        if orig_member || node_parent == Some(&lc.id) {
            errors.push(format!("Loop '{}' has no remaining member nodes", lc.id));
        }
    }
}

fn broken(
    node_id: &NodeId,
    msg: String,
    downstream: Vec<NodeId>,
    errors: Vec<String>,
) -> DisabledNodeEffect {
    DisabledNodeEffect {
        node_id: node_id.clone(),
        severity: Sev::BreaksFlow,
        summary: msg,
        affected_downstream: downstream,
        validation_errors: errors,
    }
}

/// The step of `node` when turning `node` off leaves that step, which declares an output or a
/// gate, with no node that returns its value in `run`, the graph a session runs
/// ([`bypass_disabled_nodes`]: what a node turned off was handed goes on to its downstream).
/// A run takes a step's value from one of the step's nodes that returned something
/// (`session_driver::finish_run`), so a step keeps a value while one of the nodes that can give
/// it ([`step_last_nodes`]) is on, whatever was passed through; a step without one does not
/// start (`turn_missing_active_node`).
fn step_left_without_value<'a>(
    run: &FlowGraph,
    node: &FlowNode,
    turns: &'a [FlowTurnDef],
) -> Option<&'a FlowTurnDef> {
    let returns = matches!(
        node.kind,
        NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::SubFlow { .. }
    );
    let tid = turn_id(node).filter(|_| returns)?;
    turns.iter().find(|t| {
        t.id == *tid
            && (t.output_name.is_some() || t.gate.is_some())
            && step_last_nodes(run, &t.id, &|_| false).is_empty()
    })
}

/// Predicts the structural and downstream impact of disabling each node in `disabled_node_ids`
/// (in deterministic [`NodeId`] order) combined with any nodes already disabled in `graph`.
#[must_use]
pub fn predict_disabled_node_effects(
    graph: &FlowGraph,
    disabled_node_ids: &BTreeSet<NodeId>,
) -> Vec<DisabledNodeEffect> {
    let mut disabled: BTreeSet<NodeId> = graph
        .nodes
        .iter()
        .filter(|n| is_disabled(n))
        .map(|n| n.id.clone())
        .collect();
    disabled.extend(disabled_node_ids.iter().cloned());

    let reduced = reduce_graph(graph, &disabled);
    let run = bypass_disabled_nodes(graph, &disabled);
    let (orig_agents, rem_agents) = (agent_count(graph), agent_count(&reduced));
    let (orig_turns, rem_turns) = (turn_agent_counts(graph), turn_agent_counts(&reduced));
    let turns: &[FlowTurnDef] = graph.ui_meta.as_ref().map_or(&[], |m| m.turns.as_slice());

    let orig_errors = validate_flow(graph).err().unwrap_or_default();
    let new_errors: Vec<String> = validate_flow(&reduced)
        .err()
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !orig_errors.contains(e))
        .map(|e| format!("{e:?}"))
        .collect();

    disabled_node_ids
        .iter()
        .map(|node_id| {
            let Some(node) = graph.nodes.iter().find(|n| n.id == *node_id) else {
                let msg = format!("Node '{node_id}' does not exist in flow graph");
                return broken(node_id, msg.clone(), Vec::new(), vec![msg]);
            };
            if matches!(node.kind, NodeKind::Start {} | NodeKind::End {}) {
                let msg = "Start and End anchor nodes cannot be disabled".to_owned();
                return broken(node_id, msg.clone(), Vec::new(), vec![msg]);
            }

            let downstream = affected_downstream(graph, node_id);
            let mut errors = Vec::new();
            if orig_agents > 0 && rem_agents == 0 && is_worker(node) {
                errors.push("Disabling leaves zero executable agent nodes in the flow".to_owned());
            }
            // One sentence a step, by its name. A step whose agents are all off still runs while
            // a code node gives its value (the launch check agrees), so that case says nothing.
            if let Some(step) = step_left_without_value(&run, node, turns) {
                let agents =
                    |counts: &BTreeMap<&StepId, usize>| counts.get(&step.id).copied().unwrap_or(0);
                let last_agent_off =
                    is_worker(node) && agents(&orig_turns) > 0 && agents(&rem_turns) == 0;
                let missing = if last_agent_off {
                    "agents"
                } else {
                    "node that returns its value"
                };
                errors.push(format!(
                    "Step '{}' requires an output or gate and has no remaining {missing}",
                    step.title.trim()
                ));
            }
            check_ports_and_loops(graph, &reduced, &disabled, node, &mut errors);
            errors.extend(new_errors.iter().cloned());

            if !errors.is_empty() {
                return broken(node_id, errors.join("; "), downstream, errors);
            }

            let multi_step = turn_id(node).is_some_and(|tid| {
                graph
                    .nodes
                    .iter()
                    .filter(|n| turn_id(n) == Some(tid))
                    .count()
                    > 1
            });
            let conv_or_loop = graph.edges.iter().any(|e| {
                (e.source_node == *node_id || e.target_node == *node_id)
                    && (e.kind == EdgeKind::LoopBack
                        || e.interaction == Some(EdgeInteraction::Conversation))
            });
            let (severity, summary) = if !downstream.is_empty() || multi_step || conv_or_loop {
                (
                    Sev::ChangesFlow,
                    format!(
                        "Disabling '{}' changes flow execution ({} downstream)",
                        node.label,
                        downstream.len()
                    ),
                )
            } else {
                (
                    Sev::NoEffect,
                    format!("Disabling '{}' has no effect on the flow", node.label),
                )
            };
            DisabledNodeEffect {
                node_id: node_id.clone(),
                severity,
                summary,
                affected_downstream: downstream,
                validation_errors: Vec::new(),
            }
        })
        .collect()
}

/// The graph without its disabled nodes (those `graph` disables and those in `extra`). Each
/// forward handoff into a disabled node is carried on to every target of its forward handoffs
/// that leaves a port of the type it came in on (`Any` matches every type) and that takes what
/// it carries, so the downstream gets what the disabled node would have been handed; its other
/// edges go. A workspace handed to an off node never becomes a text in the next prompt. A
/// router's route into an off node still reaches every node the off node hands on to, so the
/// owners of a card do not change: where no output carries it, it lands on the port it came in
/// on, or else on the first input that takes what the router sends. A replacement takes the
/// place of the edge it replaces, so the edges keep the flow's order.
#[must_use]
pub fn bypass_disabled_nodes(graph: &FlowGraph, extra: &BTreeSet<NodeId>) -> FlowGraph {
    let anchor = |n: &FlowNode| matches!(n.kind, NodeKind::Start {} | NodeKind::End {});
    let disabled: Vec<NodeId> = (graph.nodes.iter())
        .filter(|n| !anchor(n) && (is_disabled(n) || extra.contains(&n.id)))
        .map(|n| n.id.clone())
        .collect();
    let handoff = |e: &FlowEdge| {
        e.kind == EdgeKind::Forward && e.interaction != Some(EdgeInteraction::Conversation)
    };
    let port_type = |node: &NodeId, port: &PortId, output: bool| {
        let node = graph.nodes.iter().find(|n| &n.id == node)?;
        let ports = if output { &node.outputs } else { &node.inputs };
        ports.iter().find(|p| &p.id == port).map(|p| p.data_type)
    };
    let same_kind = |a: Option<PortDataType>, b: Option<PortDataType>| match (a, b) {
        (Some(a), Some(b)) => a == b || a == PortDataType::Any || b == PortDataType::Any,
        (None, _) | (_, None) => true,
    };
    // `incoming` (into the off node) may stand in for `outgoing` (out of it).
    let carries = |incoming: &FlowEdge, outgoing: &FlowEdge| {
        let came_in = port_type(&incoming.target_node, &incoming.target_port, false);
        let goes_out = port_type(&outgoing.source_node, &outgoing.source_port, true);
        let sent = port_type(&incoming.source_node, &incoming.source_port, true);
        let taken = port_type(&outgoing.target_node, &outgoing.target_port, false);
        same_kind(came_in, goes_out)
            && match (sent, taken) {
                (Some(sent), Some(taken)) => sent.is_compatible_with(taken),
                (None, _) | (_, None) => true,
            }
    };
    let is_router = |id: &NodeId| {
        (graph.nodes.iter()).any(|n| &n.id == id && matches!(n.kind, NodeKind::Router { .. }))
    };
    // The port of `target` a route `incoming` lands on when no output of the off node carries it.
    let landing = |incoming: &FlowEdge, target: &NodeId| {
        let sent = port_type(&incoming.source_node, &incoming.source_port, true);
        let node = graph.nodes.iter().find(|n| &n.id == target)?;
        let takes =
            |p: &&flow_contracts::PortSpec| sent.is_none_or(|s| s.is_compatible_with(p.data_type));
        let came_in = (node.inputs.iter()).find(|p| p.id == incoming.target_port && takes(p));
        came_in
            .or_else(|| node.inputs.iter().find(takes))
            .map(|p| p.id.clone())
    };
    let mut out = graph.clone();
    for id in &disabled {
        let ins: Vec<FlowEdge> = (out.edges.iter())
            .filter(|e| &e.target_node == id && handoff(e))
            .cloned()
            .collect();
        let outs: Vec<FlowEdge> = (out.edges.iter())
            .filter(|e| &e.source_node == id && handoff(e))
            .cloned()
            .collect();
        // A route `i` that no output carries to `o`'s node goes there in the place of the
        // first output into that node.
        let rerouted = |i: &FlowEdge, o: &FlowEdge| {
            let into = |x: &&FlowEdge| x.target_node == o.target_node;
            let first = outs.iter().find(into).is_some_and(|x| x.id == o.id);
            let carried = outs.iter().filter(into).any(|x| carries(i, x));
            (is_router(&i.source_node) && first && !carried)
                .then(|| landing(i, &o.target_node))
                .flatten()
        };
        // Each outgoing hand-off gives way, in its own place, to one edge per incoming hand-off:
        // the last value on a port wins, so the bypass keeps the order of the flow's edges.
        out.edges = (out.edges.iter())
            .flat_map(|e| {
                let replaced = (&e.source_node == id && handoff(e)).then_some(e);
                let replacements = replaced.into_iter().flat_map(|o| {
                    ins.iter().filter_map(move |i| {
                        let target_port = if carries(i, o) {
                            o.target_port.clone()
                        } else {
                            rerouted(i, o)?
                        };
                        Some(FlowEdge {
                            id: format!("{}~{}", i.id, o.id),
                            source_node: i.source_node.clone(),
                            source_port: i.source_port.clone(),
                            target_port,
                            ..o.clone()
                        })
                    })
                });
                let kept = (&e.source_node != id && &e.target_node != id).then(|| e.clone());
                kept.into_iter().chain(replacements)
            })
            .collect();
    }
    let gone: BTreeSet<NodeId> = disabled.into_iter().collect();
    reduce_graph(&out, &gone)
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AgentId, CodeLanguage, DisabledImpactSeverity, FlowEdge, FlowGraphUiMeta, FlowId,
        FlowNodeUiMeta, GateKind, NodePosition, OutputKind, PortDataType, PortId, PortSpec,
        StepGateDef, default_ports_for_kind, ports,
    };

    use super::*;

    fn agent_node(id: &str, turn_id: Option<&str>) -> FlowNode {
        let kind = NodeKind::Agent {
            agent_id: Some(AgentId::from(format!("agt_{id}"))),
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: turn_id.map(|tid| FlowNodeUiMeta {
                turn_id: Some(StepId::from(tid)),
                ..FlowNodeUiMeta::default()
            }),
        }
    }

    fn turn_def(id: &str, output_name: Option<&str>) -> FlowTurnDef {
        FlowTurnDef {
            wait_for_me: None,
            segment: None,
            after_cadence: None,
            inputs: None,
            allow_subflow: None,
            allow_off_round_consults: None,
            question_policy: None,
            id: StepId::from(id),
            order_index: 0,
            title: id.to_owned(),
            description: String::new(),
            output_name: output_name.map(str::to_owned),
            output_kind: output_name.map(|_| OutputKind::Text),
            conversation_turns: None,
            gate: None,
            requires: None,
            app_tools: None,
            optional: None,
            parallel_fan_out: None,
            conversations_allowed: None,
            skippable_when: None,
            step_mode: None,
            prerequisite_outputs: None,
            max_parallel_cards: None,
            check_by: None,
            max_check_retries: None,
            protected_documents: None,
            forbid_protected_doc_edits: None,
        }
    }

    fn forward_edge(id: &str, src: &str, src_port: &str, dst: &str, dst_port: &str) -> FlowEdge {
        FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(src),
            source_port: PortId::from(src_port),
            target_node: NodeId::from(dst),
            target_port: PortId::from(dst_port),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::OutputHandoff),
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    fn code_node(id: &str, turn_id: &str) -> FlowNode {
        let kind = NodeKind::Code {
            language: CodeLanguage::Shell,
            script: "true".to_owned(),
            output_kind: OutputKind::Text,
            writes_code: false,
            timeout_secs: 60,
            env_names: Vec::new(),
            reviewed: true,
            data_fields: None,
        };
        FlowNode {
            kind,
            ..agent_node(id, Some(turn_id))
        }
    }

    /// A run takes a step's value from one of its nodes that returned something: turning the
    /// last node off breaks the flow only when the step keeps none of them, whatever is passed
    /// through. The sentence names the step; a step with no agent left keeps its own, once, and
    /// says nothing while a code node still gives its value.
    #[test]
    fn a_step_left_with_no_node_that_returns_its_value_breaks_the_flow() {
        let e = |src: &str, dst: &str| {
            let (out, inp) = (ports::HARNESS_OUT_TEXT, ports::HARNESS_IN_PROMPT);
            forward_edge(&format!("{src}>{dst}"), src, out, dst, inp)
        };
        let no_value = "Step 'Build' requires an output or gate and has no remaining node that \
                        returns its value";
        let no_agent = "Step 'Build' requires an output or gate and has no remaining agents";
        let (a, b) = (agent_node("a", Some("s")), agent_node("b", Some("s")));
        let [k, k1, k2] = ["k", "k1", "k2"].map(|id| code_node(id, "s"));
        let flow_step = FlowNode {
            kind: NodeKind::SubFlow {
                flow_id: FlowId::from("flw_child"),
                pinned_version: None,
                output_kind: OutputKind::Asset,
                input_template: None,
                given_bindings: None,
                folder_access: None,
                yolo: None,
                limits: None,
                skip_spec_if_card_is_spec: None,
            },
            ..agent_node("f", Some("s"))
        };
        // (case, the nodes of step `s`, edges, what `s` declares, the node off, its errors)
        let cases = vec![
            (
                "the agent before the last one passes its value on",
                vec![a.clone(), b],
                vec![e("a", "b"), e("b", "next")],
                "output",
                "b",
                vec![],
            ),
            (
                "the only last node off, the node before it passes its value on",
                vec![k1.clone(), k2.clone()],
                vec![e("k1", "k2"), e("k2", "next")],
                "output",
                "k2",
                vec![],
            ),
            (
                "two last nodes, one off",
                vec![k1, k2],
                vec![e("k1", "next"), e("k2", "next")],
                "output",
                "k2",
                vec![],
            ),
            (
                "the last node off, nothing passed through",
                vec![k.clone()],
                vec![e("k", "next")],
                "output",
                "k",
                vec![no_value],
            ),
            (
                "a gate and no output",
                vec![k.clone()],
                vec![e("k", "next")],
                "gate",
                "k",
                vec![no_value],
            ),
            (
                "the only agent off, the code node after it still gives the value",
                vec![a.clone(), k.clone()],
                vec![e("a", "k"), e("k", "next")],
                "output",
                "a",
                vec![],
            ),
            (
                "no output and no gate",
                vec![k],
                vec![e("k", "next")],
                "nothing",
                "k",
                vec![],
            ),
            (
                "no agent left",
                vec![a],
                vec![e("a", "next")],
                "output",
                "a",
                vec![no_agent],
            ),
            (
                "the only flow step off",
                vec![flow_step],
                vec![e("f", "next")],
                "output",
                "f",
                vec![no_agent],
            ),
        ];
        for (case, mut nodes, edges, declares, off, want) in cases {
            nodes.push(agent_node("next", Some("t")));
            let mut build = turn_def("s", (declares == "output").then_some("build"));
            build.title = "Build".to_owned();
            build.gate = (declares == "gate").then_some(StepGateDef {
                kind: GateKind::ApproveOutput,
                prompt: None,
            });
            let graph = FlowGraph {
                id: FlowId::from("flow_steps"),
                name: "Steps".to_owned(),
                description: String::new(),
                nodes,
                edges,
                ui_meta: Some(FlowGraphUiMeta {
                    turns: vec![build, turn_def("t", None)],
                    ..FlowGraphUiMeta::default()
                }),
            };
            let off = BTreeSet::from([NodeId::from(off)]);
            let effects = predict_disabled_node_effects(&graph, &off);
            let got: Vec<&str> = (effects.iter().flat_map(|e| &e.validation_errors))
                .map(String::as_str)
                .collect();
            assert_eq!(got, want, "{case}");
            let breaks = effects.iter().any(|e| e.severity == Sev::BreaksFlow);
            assert_eq!(breaks, !want.is_empty(), "{case}");
        }
    }

    /// The last value on a port wins, so a bypass keeps the order of the flow's edges: each
    /// replacement stands where the edge it replaces stood, one per incoming edge, in order.
    #[test]
    fn a_bypass_keeps_the_order_of_the_flows_edges() {
        let fb = ports::HARNESS_IN_FEEDBACK;
        let e = |id: &str, src: &str, dst: &str| {
            forward_edge(id, src, ports::HARNESS_OUT_TEXT, dst, fb)
        };
        let cases: &[(&[&str], Vec<FlowEdge>, &[&str])] = &[
            (
                &["b"],
                vec![
                    e("ab", "a", "b"),
                    e("xd", "x", "d"),
                    e("bd", "b", "d"),
                    e("yd", "y", "d"),
                ],
                &["xd", "ab~bd", "yd"],
            ),
            (
                &["b"],
                vec![
                    e("bd", "b", "d"),
                    e("ab", "a", "b"),
                    e("cb", "c", "b"),
                    e("yd", "y", "d"),
                ],
                &["ab~bd", "cb~bd", "yd"],
            ),
            (
                &["b", "c"],
                vec![
                    e("ab", "a", "b"),
                    e("xd", "x", "d"),
                    e("bc", "b", "c"),
                    e("cd", "c", "d"),
                    e("yd", "y", "d"),
                ],
                &["xd", "ab~bc~cd", "yd"],
            ),
        ];
        for (off, edges, want) in cases {
            let graph = FlowGraph {
                id: FlowId::from("flow_order"),
                name: "Order".to_owned(),
                description: String::new(),
                nodes: ["a", "b", "c", "d", "x", "y"]
                    .iter()
                    .map(|id| agent_node(id, None))
                    .collect(),
                edges: edges.clone(),
                ui_meta: None,
            };
            let extra: BTreeSet<NodeId> = off.iter().map(|id| NodeId::from(*id)).collect();
            let run = bypass_disabled_nodes(&graph, &extra);
            let got: Vec<&str> = run.edges.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(&got, want, "disabled {off:?}");
        }
    }

    /// An off node hands each value on through the outputs of its kind only: its workspace
    /// goes on as the workspace, and never into a text or feedback port downstream.
    #[test]
    fn a_bypass_hands_each_value_on_through_its_own_kind_of_port() {
        let (ws_in, ws_out) = (ports::HARNESS_IN_WORKSPACE, ports::HARNESS_OUT_WORKSPACE);
        let (text, prompt, fb) = (
            ports::HARNESS_OUT_TEXT,
            ports::HARNESS_IN_PROMPT,
            ports::HARNESS_IN_FEEDBACK,
        );
        let graph = FlowGraph {
            id: FlowId::from("flow_kinds"),
            name: "Kinds".to_owned(),
            description: String::new(),
            nodes: ["a", "b", "d"]
                .iter()
                .map(|id| agent_node(id, None))
                .collect(),
            edges: vec![
                forward_edge("a_ws", "a", ws_out, "b", ws_in),
                forward_edge("a_text", "a", text, "b", prompt),
                forward_edge("b_ws", "b", ws_out, "d", ws_in),
                forward_edge("b_text", "b", text, "d", fb),
            ],
            ui_meta: None,
        };
        let run = bypass_disabled_nodes(&graph, &BTreeSet::from([NodeId::from("b")]));
        let got: Vec<(&str, &str, &str)> = (run.edges.iter())
            .map(|e| {
                (
                    e.id.as_str(),
                    e.source_port.as_str(),
                    e.target_port.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [("a_ws~b_ws", ws_out, ws_in), ("a_text~b_text", text, fb)]
        );
    }

    #[test]
    fn predicts_no_effect_changes_flow_and_breaks_flow() {
        let (start_in, start_out) = default_ports_for_kind(&NodeKind::Start {});
        let start = FlowNode {
            id: NodeId::from("start"),
            label: "Start".to_owned(),
            position: NodePosition::default(),
            kind: NodeKind::Start {},
            inputs: start_in,
            outputs: start_out,
            ui_meta: None,
        };
        let (end_in, end_out) = default_ports_for_kind(&NodeKind::End {});
        let end = FlowNode {
            id: NodeId::from("end"),
            label: "End".to_owned(),
            position: NodePosition::default(),
            kind: NodeKind::End {},
            inputs: end_in,
            outputs: end_out,
            ui_meta: None,
        };

        let rev1 = agent_node("rev1", Some("step_review"));
        let rev2 = agent_node("rev2", Some("step_review"));
        let writer = agent_node("writer", Some("step_write"));
        let mut consumer = agent_node("consumer", Some("step_final"));
        consumer.inputs.push(PortSpec {
            id: PortId::from("required_spec"),
            label: "Required Spec".to_owned(),
            data_type: PortDataType::Text,
            required: true,
            is_loop_feedback: false,
        });
        let isolated = agent_node("isolated", None);

        let graph = FlowGraph {
            id: FlowId::from("flow_1"),
            name: "Review".to_owned(),
            description: String::new(),
            nodes: vec![start, rev1, rev2, writer, consumer, isolated, end],
            edges: vec![
                forward_edge(
                    "e1",
                    "rev1",
                    ports::HARNESS_OUT_TEXT,
                    "consumer",
                    ports::HARNESS_IN_PROMPT,
                ),
                forward_edge(
                    "e2",
                    "writer",
                    ports::HARNESS_OUT_TEXT,
                    "consumer",
                    "required_spec",
                ),
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    turn_def("step_review", Some("review")),
                    turn_def("step_write", Some("spec")),
                    turn_def("step_final", None),
                ],
                ..FlowGraphUiMeta::default()
            }),
        };

        let no_eff =
            predict_disabled_node_effects(&graph, &BTreeSet::from([NodeId::from("isolated")]));
        assert_eq!(no_eff.len(), 1);
        assert_eq!(no_eff[0].severity, DisabledImpactSeverity::NoEffect);

        let chg = predict_disabled_node_effects(&graph, &BTreeSet::from([NodeId::from("rev1")]));
        assert_eq!(chg.len(), 1);
        assert_eq!(chg[0].severity, DisabledImpactSeverity::ChangesFlow);
        assert_eq!(chg[0].affected_downstream, vec![NodeId::from("consumer")]);

        let brk = predict_disabled_node_effects(&graph, &BTreeSet::from([NodeId::from("writer")]));
        assert_eq!(brk.len(), 1);
        assert_eq!(brk[0].severity, DisabledImpactSeverity::BreaksFlow);
        assert!(brk[0].validation_errors.len() >= 2);

        let anchor =
            predict_disabled_node_effects(&graph, &BTreeSet::from([NodeId::from("start")]));
        assert_eq!(anchor[0].severity, DisabledImpactSeverity::BreaksFlow);
        assert_eq!(
            anchor[0].validation_errors,
            vec!["Start and End anchor nodes cannot be disabled".to_owned()]
        );
    }
}

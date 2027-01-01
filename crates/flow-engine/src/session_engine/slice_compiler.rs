//! Compiles the runnable subgraph of one flow Step (a turn) from the session's immutable
//! launch graph: the Step's own nodes and inner edges, the session's node overrides, and one
//! entry `Input` node per upstream output that feeds the Step.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    AgentId, AgentOverride, EdgeInteraction, EdgeKind, FlowEdge, FlowGraph, FlowNode,
    FlowTalkLineDef, FlowTurnDef, FlowValue, NodeId, NodeKind, PortDataType, PortId,
    SessionNodeOverride, StepId, StepMode, ValidationError, default_ports_for_kind, ports,
};

use crate::{
    conditions::ConditionError,
    consultations::resolve_talk_line,
    disabled_effects::is_disabled,
    session_engine::{
        custom_turns::{missing_fields, step_input, take_input},
        decide::CardsAtOnce,
    },
    validator::{validate_conditions, validate_flow},
};

/// An agent of the flow that does not run in a slice (another step's agent, or another owner
/// of the same step) but may answer `ask_agent` questions from an agent that does.
#[derive(Clone, Debug, PartialEq)]
pub struct AnswerOnlyPeer {
    pub node_id: NodeId,
    pub agent_id: Option<AgentId>,
    pub overrides: Option<AgentOverride>,
}

/// The talk lines usable by a slice's running agents to peers outside the slice, together with
/// those answer-only peers (never added to the slice's graph).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternalTalk {
    pub lines: Vec<FlowTalkLineDef>,
    pub peers: Vec<AnswerOnlyPeer>,
}

/// One Step ready to run.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnSlice {
    pub step_id: StepId,
    /// The Step's nodes with overrides applied, the flow's Start anchor and its entry inputs.
    pub graph: FlowGraph,
    pub step_mode: StepMode,
    /// How many cards of a `PerCardLoop` step run at once ([`CardsAtOnce::for_step`]).
    pub max_parallel_cards: NonZeroU32,
    /// The fields the step asked for (`StepInputDef::SelectedFields`) that a value handed to it
    /// does not have, by the node and port that produced the value: left out, and the step
    /// still runs. Field names only, never a value.
    pub missing_fields: BTreeMap<(NodeId, PortId), Vec<String>>,
}

/// Why a Step could not be compiled.
#[derive(Clone, Debug, PartialEq)]
pub enum SliceError {
    /// No node of the graph belongs to the Step.
    EmptyStep {
        step_id: StepId,
    },
    /// An edge from an earlier Step feeds a required port and its output is not in yet.
    MissingEntryInput {
        edge_id: String,
    },
    /// A session override names a node of this Step that is not an agent.
    OverrideOnNonAgent {
        node_id: NodeId,
    },
    InvalidCondition {
        at: String,
        error: ConditionError,
    },
    Invalid(Vec<ValidationError>),
}

/// The outputs of earlier Steps, keyed by the node and port that produced them.
pub type EntryInputs = BTreeMap<(NodeId, PortId), FlowValue>;

/// Compiles `step` out of `graph` without changing `graph`. Edges inside the Step are kept,
/// edges leaving it are dropped, and each forward edge entering it is fed by the flow's own
/// `Start`/`Input` node or by an entry `Input` node holding the upstream output from `entry`.
/// A handoff to the next round (`NextRound`, also from a node of the Step) is always fed from
/// `entry`, as a plain handoff, and left out while `entry` holds nothing of its source yet.
/// Each value an `Input` node holds is what the step takes of it ([`take_input`] under the
/// step's `inputs` entry for the node that handed it on); its port stays fed, typed as before.
/// `cards_at_once` is how many cards the session runs at once in this step
/// ([`CardsAtOnce::for_step`]); `None` takes the step's own number, else the app's default.
pub fn compile_turn_slice(
    graph: &FlowGraph,
    step: &FlowTurnDef,
    overrides: &[SessionNodeOverride],
    entry: &EntryInputs,
    cards_at_once: Option<NonZeroU32>,
) -> Result<TurnSlice, SliceError> {
    let in_step = |n: &FlowNode| {
        n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id)
            && !matches!(n.kind, NodeKind::Start {} | NodeKind::End {})
    };
    let by_id: BTreeMap<&NodeId, &FlowNode> = graph.nodes.iter().map(|n| (&n.id, n)).collect();
    let mut nodes: Vec<FlowNode> = graph
        .nodes
        .iter()
        .filter(|n| in_step(n) || matches!(n.kind, NodeKind::Start {}))
        .cloned()
        .collect();
    if !nodes.iter().any(&in_step) {
        return Err(SliceError::EmptyStep {
            step_id: step.id.clone(),
        });
    }
    let member = |id: &NodeId| by_id.get(id).is_some_and(|n| in_step(n));
    let mut edges = Vec::new();
    let mut missing = BTreeMap::new();
    // What the step takes is read from the graph's own copy of it, when the graph has one: a
    // session's run graph carries an entry of a node that is off to its stand-ins.
    let takes = (graph.ui_meta.iter().flat_map(|m| &m.turns)).find(|t| t.id == step.id);
    let takes = takes.unwrap_or(step);
    for edge in &graph.edges {
        if !member(&edge.target_node) {
            continue;
        }
        let next_round =
            edge.kind == EdgeKind::Forward && edge.interaction == Some(EdgeInteraction::NextRound);
        if member(&edge.source_node) && !next_round {
            edges.push(edge.clone());
            continue;
        }
        let crosses_forward = edge.kind == EdgeKind::Forward
            && edge.interaction != Some(EdgeInteraction::Conversation);
        let Some(source) = by_id.get(&edge.source_node).filter(|_| crosses_forward) else {
            continue;
        };
        if matches!(source.kind, NodeKind::Start {} | NodeKind::Input { .. }) {
            if !nodes.iter().any(|n| n.id == source.id) {
                let mut own = (*source).clone();
                if let NodeKind::Input { value } = &mut own.kind {
                    let out = (&source.id, &PortId::from(ports::INPUT_OUT));
                    *value = narrow(takes, out, value, &mut missing);
                }
                nodes.push(own);
            }
            edges.push(edge.clone());
            continue;
        }
        let key = (edge.source_node.clone(), edge.source_port.clone());
        let Some(value) = entry.get(&key) else {
            let required = !next_round
                && by_id
                    .get(&edge.target_node)
                    .and_then(|n| n.inputs.iter().find(|p| p.id == edge.target_port))
                    .is_some_and(|p| p.required);
            if required {
                return Err(SliceError::MissingEntryInput {
                    edge_id: edge.id.clone(),
                });
            }
            continue;
        };
        let entry_id = NodeId::from(format!("entry__{}__{}", key.0, key.1));
        if !nodes.iter().any(|n| n.id == entry_id) {
            let taken = narrow(takes, (&key.0, &key.1), value, &mut missing);
            nodes.push(entry_node(entry_id.clone(), source, value, taken));
        }
        // What an earlier round handed on is, in this round's slice, a plain handoff.
        let interaction = if next_round {
            Some(EdgeInteraction::OutputHandoff)
        } else {
            edge.interaction
        };
        edges.push(FlowEdge {
            source_node: entry_id,
            source_port: PortId::from(ports::INPUT_OUT),
            interaction,
            when: None,
            is_default: None,
            ..edge.clone()
        });
    }
    apply_session_overrides(&mut nodes, overrides)?;
    let mut slice = FlowGraph {
        id: graph.id.clone(),
        name: graph.name.clone(),
        description: graph.description.clone(),
        nodes,
        edges,
        ui_meta: graph.ui_meta.clone(),
    };
    // The slice is a flow of its own: only its step, whose earlier steps are done.
    if let Some(meta) = slice.ui_meta.as_mut() {
        meta.turns.retain(|t| t.id == step.id);
        for t in &mut meta.turns {
            (t.requires, t.prerequisite_outputs) = (None, None);
        }
    }
    keep_usable_talk_lines(&mut slice);
    // A step that talks for several turns runs them in this one run, each turn hearing the last.
    super::conversation::unroll(&mut slice, step);
    if let Err(mut errors) = validate_conditions(&slice) {
        let (at, error) = errors.remove(0);
        return Err(SliceError::InvalidCondition { at, error });
    }
    validate_flow(&slice).map_err(SliceError::Invalid)?;
    Ok(TurnSlice {
        step_id: step.id.clone(),
        graph: slice,
        step_mode: step.step_mode.unwrap_or_default(),
        max_parallel_cards: cards_at_once
            .unwrap_or_else(|| CardsAtOnce::default().for_step(step.max_parallel_cards)),
        missing_fields: missing,
    })
}

/// What `step` takes of `value`, handed on by `node`'s `port`; the fields it asked for and did
/// not get go into `missing`.
fn narrow(
    step: &FlowTurnDef,
    (node, port): (&NodeId, &PortId),
    value: &FlowValue,
    missing: &mut BTreeMap<(NodeId, PortId), Vec<String>>,
) -> FlowValue {
    let entry = step_input(step, node.as_str());
    let absent = missing_fields(entry, value);
    if !absent.is_empty() {
        missing.insert((node.clone(), port.clone()), absent);
    }
    take_input(entry, value)
}

/// Keeps on `graph` only the talk lines whose both ends are agent nodes of `graph` and that
/// name no step or a step `graph` has, so a slice can be validated as a flow of its own.
/// Lines from agents of `graph` to agents outside it (another step, or another owner of the
/// same step) are collected separately by [`external_talk_peers`]. A whole flow is never
/// trimmed.
pub fn keep_usable_talk_lines(graph: &mut FlowGraph) {
    let agents: BTreeSet<&NodeId> = (graph.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::Agent { .. }))
        .map(|n| &n.id)
        .collect();
    let Some(meta) = graph.ui_meta.as_mut() else {
        return;
    };
    let steps: BTreeSet<&StepId> = meta.turns.iter().map(|t| &t.id).collect();
    if let Some(lines) = meta.talk_lines.as_mut() {
        lines.retain(|l| {
            agents.contains(&l.from_node)
                && agents.contains(&l.to_node)
                && l.turn_id.as_ref().is_none_or(|s| steps.contains(s))
        });
    }
}

/// Talk lines from running agent nodes of `slice` to enabled agent nodes of `source` that are
/// not in `slice` (another step's agent, or another owner of the same step omitted from a
/// card's run). A line whose peer is absent from `source`, is not an agent, or is disabled (in
/// `source` or by `overrides`) is dropped; lines whose both ends are in `slice` stay on
/// `slice` via [`keep_usable_talk_lines`].
#[must_use]
pub fn external_talk_peers(
    slice: &FlowGraph,
    source: &FlowGraph,
    overrides: &[SessionNodeOverride],
) -> ExternalTalk {
    let in_slice: BTreeSet<&NodeId> = slice
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Agent { .. }))
        .map(|n| &n.id)
        .collect();
    let Some(source_lines) = source
        .ui_meta
        .as_ref()
        .and_then(|m| m.talk_lines.as_deref())
    else {
        return ExternalTalk::default();
    };
    let steps = slice
        .ui_meta
        .as_ref()
        .map_or(&[][..], |m| m.turns.as_slice());
    let slice_nodes: BTreeMap<&NodeId, &FlowNode> =
        slice.nodes.iter().map(|n| (&n.id, n)).collect();
    let source_agents: BTreeMap<&NodeId, &FlowNode> = source
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Agent { .. }))
        .map(|n| (&n.id, n))
        .collect();
    let session_ov = |id: &NodeId| -> Option<AgentOverride> {
        let mut merged: Option<AgentOverride> = None;
        for ov in overrides.iter().filter(|o| &o.node_id == id) {
            merged = Some(layer_override(merged.as_ref(), &ov.changes));
        }
        merged
    };
    let mut kept_lines = Vec::new();
    let mut kept_line_ids: BTreeSet<&str> = BTreeSet::new();
    let mut peers: BTreeMap<&NodeId, AnswerOnlyPeer> = BTreeMap::new();
    for line in source_lines {
        let mut matched_external = false;
        for asker_id in &in_slice {
            let step = slice_nodes
                .get(asker_id)
                .and_then(|n| n.ui_meta.as_ref())
                .and_then(|m| m.turn_id.as_ref())
                .and_then(|tid| steps.iter().find(|s| &s.id == tid));
            let Some(resolved) = resolve_talk_line(line, step, asker_id) else {
                continue;
            };
            if in_slice.contains(&resolved.peer) {
                continue;
            }
            let Some(peer_node) = source_agents.get(&resolved.peer) else {
                continue;
            };
            let ov = session_ov(&peer_node.id);
            let disabled = match ov.as_ref().and_then(|o| o.enabled) {
                Some(enabled) => !enabled,
                None => is_disabled(peer_node),
            };
            if disabled {
                continue;
            }
            let NodeKind::Agent {
                agent_id,
                overrides: node_ov,
                ..
            } = &peer_node.kind
            else {
                continue;
            };
            peers.entry(&peer_node.id).or_insert_with(|| {
                let layered = match (node_ov.as_ref(), ov) {
                    (Some(base), Some(top)) => Some(layer_override(Some(base), &top)),
                    (Some(base), None) => Some(base.clone()),
                    (None, Some(top)) => Some(top),
                    (None, None) => None,
                };
                AnswerOnlyPeer {
                    node_id: peer_node.id.clone(),
                    agent_id: agent_id.clone(),
                    overrides: layered,
                }
            });
            matched_external = true;
        }
        if matched_external && kept_line_ids.insert(line.id.as_str()) {
            kept_lines.push(line.clone());
        }
    }
    ExternalTalk {
        lines: kept_lines,
        peers: peers.into_values().collect(),
    }
}

/// An entry `Input` node holding `taken`, what the step takes of `value`; its port is typed by
/// `value`, so a narrowed handoff still feeds the port it fed.
// No `ui_meta.input_media_kind` here: the binder tells a stand-in from an authored Input by it.
fn entry_node(id: NodeId, source: &FlowNode, value: &FlowValue, taken: FlowValue) -> FlowNode {
    let kind = NodeKind::Input { value: taken };
    let (inputs, mut outputs) = default_ports_for_kind(&kind);
    let data_type = value.data_type().unwrap_or(PortDataType::Any);
    for p in &mut outputs {
        p.data_type = data_type;
    }
    FlowNode {
        id,
        label: source.label.clone(),
        position: source.position,
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

/// Lays the session's changes over each agent node's own `overrides`, in order: what a turn of
/// the session runs each agent with. Also what a session's settings snapshot records.
pub fn apply_session_overrides(
    nodes: &mut [FlowNode],
    overrides: &[SessionNodeOverride],
) -> Result<(), SliceError> {
    for ov in overrides {
        let Some(node) = nodes.iter_mut().find(|n| n.id == ov.node_id) else {
            continue;
        };
        let NodeKind::Agent { overrides, .. } = &mut node.kind else {
            return Err(SliceError::OverrideOnNonAgent {
                node_id: ov.node_id.clone(),
            });
        };
        *overrides = Some(layer_override(overrides.as_ref(), &ov.changes));
    }
    Ok(())
}

/// `top` over `base`, field by field: a field `top` sets replaces the one below it.
fn layer_override(base: Option<&AgentOverride>, top: &AgentOverride) -> AgentOverride {
    let to_map = |ov: &AgentOverride| match serde_json::to_value(ov) {
        Ok(serde_json::Value::Object(map)) => map,
        Ok(_) | Err(_) => serde_json::Map::new(),
    };
    let mut merged = base.map_or_default(to_map);
    merged.extend(to_map(top));
    serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_else(|_| top.clone())
}

#[cfg(test)]
mod tests {
    use flow_contracts::{FlowGraphUiMeta, FlowId, FlowNodeUiMeta, NodePosition, TalkDirection};
    use serde_json::json;

    use super::*;

    fn node(id: &str, kind: NodeKind, step: Option<&str>) -> FlowNode {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: step.map(|s| FlowNodeUiMeta {
                turn_id: Some(StepId::from(s)),
                ..FlowNodeUiMeta::default()
            }),
        }
    }

    fn agent(id: &str, step: &str) -> FlowNode {
        let kind = NodeKind::Agent {
            agent_id: None,
            overrides: Some(AgentOverride {
                model: Some("flow-model".to_owned()),
                main_prompt: Some("from the flow".to_owned()),
                ..AgentOverride::default()
            }),
            output_globs: Vec::new(),
            required_output: None,
        };
        node(id, kind, Some(step))
    }

    fn edge(id: &str, from: (&str, &str), to: (&str, &str), when: Option<&str>) -> FlowEdge {
        FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(from.0),
            source_port: PortId::from(from.1),
            target_node: NodeId::from(to.0),
            target_port: PortId::from(to.1),
            kind: EdgeKind::Forward,
            interaction: None,
            when: when.map(str::to_owned),
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    fn step(id: &str, mode: Option<StepMode>) -> Result<FlowTurnDef, serde_json::Error> {
        let mut def: FlowTurnDef = serde_json::from_value(
            json!({"id": id, "order_index": 0, "title": id, "description": ""}),
        )?;
        def.step_mode = mode;
        def.max_parallel_cards = NonZeroU32::new(2);
        Ok(def)
    }

    /// Start → brief (Input) → plan → {build_a, build_b} → review → End.
    fn flow() -> FlowGraph {
        let text = ("text", "prompt");
        FlowGraph {
            id: FlowId::from("flow"),
            name: "Flow".to_owned(),
            description: String::new(),
            nodes: vec![
                node("start", NodeKind::Start {}, None),
                node(
                    "brief",
                    NodeKind::Input {
                        value: FlowValue::Text("go".into()),
                    },
                    None,
                ),
                agent("plan", "s_plan"),
                agent("build_a", "s_build"),
                agent("build_b", "s_build"),
                agent("review", "s_review"),
                node("end", NodeKind::End {}, None),
            ],
            edges: vec![
                edge("e0", ("brief", "out"), ("plan", "prompt"), None),
                edge(
                    "e1",
                    ("plan", text.0),
                    ("build_a", text.1),
                    Some("tag == 'go'"),
                ),
                edge("e2", ("plan", text.0), ("build_b", text.1), None),
                edge("e3", ("build_a", text.0), ("review", text.1), None),
                edge("e4", ("build_b", text.0), ("review", text.1), None),
                edge(
                    "e5",
                    ("build_a", "result"),
                    ("build_b", "feedback"),
                    Some("verdict == 'ok'"),
                ),
            ],
            ui_meta: None,
        }
    }

    fn ids<T>(items: &[T], id: impl Fn(&T) -> String) -> Vec<String> {
        items.iter().map(id).collect()
    }

    #[test]
    fn compiles_fan_out_slice_with_entry_inputs_and_overrides() -> Result<(), serde_json::Error> {
        let graph = flow();
        let snapshot = graph.clone();
        let entry = EntryInputs::from([(
            (NodeId::from("plan"), PortId::from("text")),
            FlowValue::Text("the plan".into()),
        )]);
        let ov = SessionNodeOverride {
            node_id: NodeId::from("build_b"),
            changes: AgentOverride {
                model: Some("session-model".to_owned()),
                ..AgentOverride::default()
            },
        };
        let slice = compile_turn_slice(
            &graph,
            &step("s_build", Some(StepMode::PerCardLoop))?,
            &[ov],
            &entry,
            NonZeroU32::new(5),
        );
        let Ok(slice) = slice else {
            panic!("slice: {slice:?}");
        };
        assert_eq!(graph, snapshot, "the launch graph is never changed");
        assert_eq!(
            ids(&slice.graph.nodes, |n| n.id.to_string()),
            ["start", "build_a", "build_b", "entry__plan__text"]
        );
        // Both fan-out targets read the one entry input; the inner edge keeps its condition.
        assert_eq!(
            ids(&slice.graph.edges, |e| e.id.clone()),
            ["e1", "e2", "e5"]
        );
        for e in &slice.graph.edges[..2] {
            assert_eq!(e.source_node, NodeId::from("entry__plan__text"));
            assert_eq!(e.when, None);
        }
        assert_eq!(
            slice.graph.edges[2].when.as_deref(),
            Some("verdict == 'ok'")
        );
        let NodeKind::Agent {
            overrides: Some(ov),
            ..
        } = &slice.graph.nodes[2].kind
        else {
            panic!("build_b is an agent");
        };
        assert_eq!(ov.model.as_deref(), Some("session-model"));
        assert_eq!(ov.main_prompt.as_deref(), Some("from the flow"));
        // The slice runs as many cards at once as the session resolved for its step.
        assert_eq!(
            (slice.step_mode, slice.max_parallel_cards.get()),
            (StepMode::PerCardLoop, 5)
        );

        // The first step pulls the flow's own entry Input; an unknown step is empty.
        let first = compile_turn_slice(
            &graph,
            &step("s_plan", None)?,
            &[],
            &EntryInputs::new(),
            None,
        );
        let first_nodes = first.map(|s| ids(&s.graph.nodes, |n| n.id.to_string()));
        assert_eq!(
            first_nodes,
            Ok(vec!["start".into(), "plan".into(), "brief".into()])
        );
        assert!(matches!(
            compile_turn_slice(&graph, &step("nope", None)?, &[], &entry, None),
            Err(SliceError::EmptyStep { .. })
        ));
        let on_start = SessionNodeOverride {
            node_id: NodeId::from("start"),
            changes: AgentOverride::default(),
        };
        assert_eq!(
            compile_turn_slice(&graph, &step("s_build", None)?, &[on_start], &entry, None),
            Err(SliceError::OverrideOnNonAgent {
                node_id: NodeId::from("start")
            })
        );
        let mut bad = graph;
        bad.edges[5].when = Some("shell('ls')".to_owned());
        assert!(matches!(
            compile_turn_slice(&bad, &step("s_build", None)?, &[], &entry, None),
            Err(SliceError::InvalidCondition { at, .. }) if at == "e5"
        ));
        Ok(())
    }

    /// A step takes only what it asks for of each source that feeds it (two outputs of earlier
    /// steps and the flow's own Input), every port still fed in the same edge order; an entry
    /// for a source that does not feed it is ignored; what is left out is nowhere in the slice.
    #[test]
    fn a_slice_takes_only_what_its_step_asks_for() -> Result<(), serde_json::Error> {
        let mut graph = flow();
        let more = [
            ("e6", ("brief", "out"), ("review", "prompt")),
            ("e7", ("build_b", "result"), ("review", "feedback")),
        ];
        graph
            .edges
            .extend(more.map(|(id, from, to)| edge(id, from, to, None)));
        graph.nodes[1].kind = NodeKind::Input {
            value: FlowValue::Text("MARKER brief".into()),
        };
        let object = json!({ "keep": 1, "drop": "MARKER" });
        let at = |node: &str, port: &str| (NodeId::from(node), PortId::from(port));
        let entry = EntryInputs::from([
            (at("build_a", "text"), FlowValue::Text(object.to_string())),
            (
                at("build_b", "text"),
                FlowValue::Text("MARKER plain".into()),
            ),
            (at("build_b", "result"), FlowValue::Json(object)),
            (at("plan", "text"), FlowValue::Text("the plan".into())),
        ]);
        let compile = |step_id: &str, inputs: serde_json::Value| -> Result<_, serde_json::Error> {
            let mut def = step(step_id, None)?;
            def.inputs = serde_json::from_value(inputs)?;
            Ok(compile_turn_slice(&graph, &def, &[], &entry, None))
        };
        let some =
            |s: &str| json!({ "mode": "selected_fields", "source": s, "fields": ["keep", "gone"] });
        let none = |s: &str| json!({ "mode": "none", "source": s });
        let (a, c) = (
            r#"text {"drop":"MARKER","keep":1}"#,
            r#"json {"drop":"MARKER","keep":1}"#,
        );
        let (b, brief, empty) = ("text MARKER plain", "text MARKER brief", "text ");
        let (some_a, some_c) = (r#"text {"keep":1}"#, r#"json {"keep":1}"#);
        // (inputs; what build_a.text, build_b.text, build_b.result and brief hand on; the fields
        // missing, by node and port; whether every value holding the marker was left out)
        let cases = [
            (json!(null), [a, b, c, brief], vec![], false),
            (
                json!([{ "mode": "whole", "source": "build_a" }]),
                [a, b, c, brief],
                vec![],
                false,
            ),
            (
                json!([none("build_b"), none("brief")]),
                [a, empty, empty, empty],
                vec![],
                false,
            ),
            (
                json!([some("build_a"), some("build_b"), none("brief")]),
                [some_a, empty, some_c, empty],
                vec![
                    ("build_a", "text", &["gone"][..]),
                    ("build_b", "result", &["gone"]),
                    ("build_b", "text", &["keep", "gone"]),
                ],
                true,
            ),
            (
                json!([some("brief")]),
                [a, b, c, empty],
                vec![("brief", "out", &["keep", "gone"][..])],
                false,
            ),
            (
                json!([none("ghost"), none("plan")]),
                [a, b, c, brief],
                vec![],
                false,
            ),
        ];
        let edge_ids = |s: &TurnSlice| ids(&s.graph.edges, |e| e.id.clone());
        let Ok(base) = compile("s_review", json!(null))?.map(|s| edge_ids(&s)) else {
            panic!("the review step compiles");
        };
        for (inputs, values, missing, left_out) in cases {
            let Ok(slice) = compile("s_review", inputs.clone())? else {
                panic!("{inputs}");
            };
            let held = |id: &str| {
                let node = slice.graph.nodes.iter().find(|n| n.id.as_str() == id)?;
                let NodeKind::Input { value } = &node.kind else {
                    return None;
                };
                Some(match value {
                    FlowValue::Text(t) => format!("text {t}"),
                    FlowValue::Json(j) => format!("json {j}"),
                    FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => {
                        format!("{value:?}")
                    }
                })
            };
            let nodes = [
                "entry__build_a__text",
                "entry__build_b__text",
                "entry__build_b__result",
                "brief",
            ];
            assert_eq!(
                nodes.map(held),
                values.map(|v| Some(v.to_owned())),
                "{inputs}"
            );
            let missing: BTreeMap<_, _> = (missing.iter())
                .map(|(n, p, f)| (at(n, p), f.iter().map(|f| (*f).to_owned()).collect()))
                .collect();
            assert_eq!(
                (slice.missing_fields.clone(), edge_ids(&slice)),
                (missing, base.clone()),
                "{inputs}"
            );
            assert_eq!(
                !format!("{slice:?}").contains("MARKER"),
                left_out,
                "{inputs}"
            );
            // A narrowed value still feeds the port its type fed.
            let result = slice
                .graph
                .nodes
                .iter()
                .find(|n| n.id.as_str() == "entry__build_b__result");
            let port = result.and_then(|n| n.outputs.first()).map(|p| p.data_type);
            assert_eq!(port, Some(PortDataType::Json), "{inputs}");
        }
        // A skipped value stays skipped under "Nothing": the node that did not run still shows.
        let mut skipped = entry.clone();
        skipped.insert(at("build_b", "result"), FlowValue::Skip);
        let mut def = step("s_review", None)?;
        def.inputs = serde_json::from_value(json!([none("build_b")]))?;
        let Ok(slice) = compile_turn_slice(&graph, &def, &[], &skipped, None) else {
            panic!("a skipped value compiles");
        };
        let result = (slice.graph.nodes.iter()).find(|n| n.id.as_str() == "entry__build_b__result");
        let value = FlowValue::Skip;
        assert_eq!(result.map(|n| &n.kind), Some(&NodeKind::Input { value }));
        // An entry for a later step's node, or for no node, changes nothing.
        let later = json!([none("review"), none("ghost")]);
        assert_eq!(compile("s_build", later)?, compile("s_build", json!(null))?);
        Ok(())
    }

    /// Each step's slice keeps only the lines between its own agents, scoped to no step or to
    /// it; a check run (its own step, not in the flow) keeps none.
    /// A "Next round" edge, back to an earlier step or from a node to itself, is fed from
    /// `entry` as a plain handoff once its source returned something, and is left out before
    /// that, even into a port that needs a value.
    #[test]
    fn a_next_round_edge_is_fed_from_an_earlier_round() -> Result<(), serde_json::Error> {
        let (text, prompt) = (ports::HARNESS_OUT_TEXT, ports::HARNESS_IN_PROMPT);
        let next = |id: &str, from: &str, to: &str| FlowEdge {
            interaction: Some(EdgeInteraction::NextRound),
            ..edge(id, (from, text), (to, prompt), None)
        };
        let mut graph = FlowGraph {
            nodes: vec![
                node("start", NodeKind::Start {}, None),
                agent("a", "s_one"),
                agent("b", "s_two"),
            ],
            edges: vec![
                edge("e0", ("start", "out"), ("a", prompt), None),
                edge("e1", ("a", text), ("b", prompt), None),
                next("back", "b", "a"),
                next("own", "b", "b"),
            ],
            ..flow()
        };
        for port in graph.nodes.iter_mut().flat_map(|n| &mut n.inputs) {
            port.required |= port.id.as_str() == prompt;
        }
        let at = |n: &str| (NodeId::from(n), PortId::from(text));
        let round_1 = EntryInputs::from([(at("a"), FlowValue::Text("a".into()))]);
        let mut round_2 = round_1.clone();
        round_2.insert(at("b"), FlowValue::Text("b of round 1".into()));
        let fed = |step_id: &str, entry: &EntryInputs| -> Result<_, serde_json::Error> {
            let slice = compile_turn_slice(&graph, &step(step_id, None)?, &[], entry, None);
            let Ok(slice) = slice else {
                panic!("{step_id}: {slice:?}");
            };
            Ok(ids(&slice.graph.edges, |e| {
                format!("{} {} {:?}", e.id, e.source_node, e.interaction)
            }))
        };
        // Round 1: `b` returned nothing yet, so no edge of the next round is there.
        assert_eq!(fed("s_one", &round_1)?, ["e0 start None"]);
        assert_eq!(fed("s_two", &round_1)?, ["e1 entry__a__text None"]);
        // Round 2: both hand on what `b` returned in round 1, as plain handoffs.
        let back = "back entry__b__text Some(OutputHandoff)";
        assert_eq!(fed("s_one", &round_2)?, ["e0 start None", back]);
        let own = "own entry__b__text Some(OutputHandoff)";
        assert_eq!(fed("s_two", &round_2)?, ["e1 entry__a__text None", own]);
        Ok(())
    }

    #[test]
    fn a_step_that_talks_for_three_turns_compiles_them_into_its_slice()
    -> Result<(), serde_json::Error> {
        let mut graph = flow();
        let mut talks = step("s_build", None)?;
        talks.conversation_turns = Some(3);
        let line = json!({"id": "pair", "from_node": "build_a", "to_node": "build_b"});
        graph.ui_meta = Some(FlowGraphUiMeta {
            turns: vec![step("s_plan", None)?, talks.clone()],
            talk_lines: Some(vec![serde_json::from_value(line)?]),
            ..FlowGraphUiMeta::default()
        });
        let entry = EntryInputs::from([(
            (NodeId::from("plan"), PortId::from("text")),
            FlowValue::Text("the plan".into()),
        )]);
        let slice = compile_turn_slice(&graph, &talks, &[], &entry, None);
        let Ok(slice) = slice else {
            panic!("{slice:?}");
        };
        let nodes = ids(&slice.graph.nodes, |n| n.id.to_string());
        assert!(nodes.contains(&"build_a__turn3".to_owned()), "{nodes:?}");
        let said = ids(&slice.graph.edges, |e| {
            format!("{} {}", e.source_node, e.target_node)
        });
        assert!(
            said.contains(&"build_b build_a__turn3".to_owned()),
            "{said:?}"
        );
        Ok(())
    }

    #[test]
    fn a_slice_keeps_only_the_talk_lines_it_can_use() -> Result<(), serde_json::Error> {
        let line = |id: &str, from: &str, to: &str, step: Option<&str>| -> FlowTalkLineDef {
            let line = json!({"id": id, "from_node": from, "to_node": to, "turn_id": step});
            serde_json::from_value(line).unwrap_or_else(|e| panic!("{e}"))
        };
        let mut graph = flow();
        graph.ui_meta = Some(FlowGraphUiMeta {
            turns: vec![step("s_plan", None)?, step("s_build", None)?],
            talk_lines: Some(vec![
                line("in_step", "build_a", "build_b", Some("s_build")),
                line("unscoped", "build_b", "build_a", None),
                line("cross", "plan", "build_a", None),
                line("other_step", "build_a", "build_b", Some("s_plan")),
                line("gone_step", "build_a", "build_b", Some("s_old")),
            ]),
            ..FlowGraphUiMeta::default()
        });
        let entry = EntryInputs::from([(
            (NodeId::from("plan"), PortId::from("text")),
            FlowValue::Text("the plan".into()),
        )]);
        let check = step("s_build__check", None)?;
        for (step, want) in [
            (step("s_build", None)?, &["in_step", "unscoped"][..]),
            (step("s_plan", None)?, &[]),
            (check, &[]),
        ] {
            let mut g = graph.clone();
            for n in &mut g.nodes {
                let meta = n.ui_meta.get_or_insert_with(FlowNodeUiMeta::default);
                if step.id.as_str().ends_with("__check") && n.id.as_str() == "review" {
                    meta.turn_id = Some(step.id.clone());
                }
            }
            let slice = compile_turn_slice(&g, &step, &[], &entry, None);
            let lines = slice.map(|s| {
                let meta = s.graph.ui_meta.unwrap_or_default();
                ids(&meta.talk_lines.unwrap_or_default(), |l| l.id.clone())
            });
            assert_eq!(lines, Ok(want.iter().map(|s| (*s).to_owned()).collect()));
        }
        Ok(())
    }

    #[test]
    fn external_talk_peers_keeps_cross_step_and_other_owner_lines_and_drops_disabled()
    -> Result<(), serde_json::Error> {
        let line = |id: &str,
                    from: &str,
                    to: &str,
                    step: Option<&str>,
                    dir: TalkDirection|
         -> FlowTalkLineDef {
            serde_json::from_value(json!({
                "id": id, "from_node": from, "to_node": to, "turn_id": step, "direction": dir
            }))
            .unwrap_or_else(|e| panic!("{e}"))
        };
        let mut source = flow();
        source.ui_meta = Some(FlowGraphUiMeta {
            turns: vec![
                step("s_plan", None)?,
                step("s_build", Some(StepMode::PerCardLoop))?,
                step("s_review", None)?,
            ],
            talk_lines: Some(vec![
                line("cross_plan", "plan", "build_a", None, TalkDirection::TwoWay),
                line(
                    "same_step_other_owner",
                    "build_a",
                    "build_b",
                    Some("s_build"),
                    TalkDirection::TwoWay,
                ),
                line(
                    "one_way_blocked",
                    "review",
                    "build_a",
                    None,
                    TalkDirection::OneWay,
                ),
                line(
                    "wrong_step",
                    "plan",
                    "build_a",
                    Some("s_plan"),
                    TalkDirection::TwoWay,
                ),
                line(
                    "other_agents_only",
                    "plan",
                    "review",
                    None,
                    TalkDirection::TwoWay,
                ),
            ]),
            ..FlowGraphUiMeta::default()
        });
        // Simulate a card run where only `build_a` runs in `s_build` (`build_b` is the other owner).
        let mut card_writers = source.clone();
        card_writers.nodes.retain(|n| n.id.as_str() != "build_b");
        card_writers
            .edges
            .retain(|e| e.source_node.as_str() != "build_b" && e.target_node.as_str() != "build_b");
        let entry = EntryInputs::from([(
            (NodeId::from("plan"), PortId::from("text")),
            FlowValue::Text("the plan".into()),
        )]);
        let slice = compile_turn_slice(&card_writers, &step("s_build", None)?, &[], &entry, None)
            .unwrap_or_else(|e| panic!("slice: {e:?}"));

        struct Case<'a> {
            label: &'a str,
            src: FlowGraph,
            ovs: Vec<SessionNodeOverride>,
            want_lines: &'a [&'a str],
            want_peers: &'a [&'a str],
        }
        let cases = [
            Case {
                label: "cross-step and other owner kept; one-way wrong dir and wrong step dropped",
                src: source.clone(),
                ovs: vec![SessionNodeOverride {
                    node_id: NodeId::from("plan"),
                    changes: AgentOverride {
                        model: Some("peer-session-model".to_owned()),
                        ..AgentOverride::default()
                    },
                }],
                want_lines: &["cross_plan", "same_step_other_owner"],
                want_peers: &["build_b", "plan"],
            },
            Case {
                label: "peer removed from source (turned off at session launch) is dropped",
                src: {
                    let mut g = source.clone();
                    g.nodes.retain(|n| n.id.as_str() != "plan");
                    g
                },
                ovs: vec![],
                want_lines: &["same_step_other_owner"],
                want_peers: &["build_b"],
            },
            Case {
                label: "peer turned off by session override is dropped",
                src: source.clone(),
                ovs: vec![SessionNodeOverride {
                    node_id: NodeId::from("build_b"),
                    changes: AgentOverride {
                        enabled: Some(false),
                        ..AgentOverride::default()
                    },
                }],
                want_lines: &["cross_plan"],
                want_peers: &["plan"],
            },
            Case {
                label: "peer marked disabled in source graph is dropped",
                src: {
                    let mut g = source;
                    if let Some(n) = g.nodes.iter_mut().find(|n| n.id.as_str() == "plan") {
                        n.ui_meta
                            .get_or_insert_with(FlowNodeUiMeta::default)
                            .enabled = Some(false);
                    }
                    g
                },
                ovs: vec![],
                want_lines: &["same_step_other_owner"],
                want_peers: &["build_b"],
            },
        ];
        for Case {
            label,
            src,
            ovs,
            want_lines,
            want_peers,
        } in cases
        {
            let ext = external_talk_peers(&slice.graph, &src, &ovs);
            assert_eq!(
                ids(&ext.lines, |l| l.id.clone()),
                want_lines
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect::<Vec<_>>(),
                "{label}"
            );
            assert_eq!(
                ids(&ext.peers, |p| p.node_id.to_string()),
                want_peers
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect::<Vec<_>>(),
                "{label}"
            );
            if label.starts_with("cross-step") {
                let plan_peer = ext.peers.iter().find(|p| p.node_id.as_str() == "plan");
                assert_eq!(
                    plan_peer
                        .and_then(|p| p.overrides.as_ref())
                        .and_then(|o| o.model.as_deref()),
                    Some("peer-session-model")
                );
            }
        }
        Ok(())
    }

    /// A flow step is a node of its step like an agent: the slice keeps it, fed by the entry
    /// input of what the earlier step handed on and by its sibling.
    #[test]
    fn a_slice_keeps_a_step_that_runs_another_flow() -> Result<(), serde_json::Error> {
        let mut graph = flow();
        let art = NodeKind::SubFlow {
            flow_id: FlowId::from("flw_art"),
            pinned_version: None,
            output_kind: flow_contracts::OutputKind::Text,
            input_template: Some("Draw {plan.text}".to_owned()),
            given_bindings: None,
            folder_access: None,
            yolo: None,
            limits: None,
            skip_spec_if_card_is_spec: None,
        };
        graph.nodes[4] = node("build_b", art.clone(), Some("s_build"));
        let entry = EntryInputs::from([(
            (NodeId::from("plan"), PortId::from("text")),
            FlowValue::Text("the plan".into()),
        )]);
        let slice = compile_turn_slice(&graph, &step("s_build", None)?, &[], &entry, None)
            .unwrap_or_else(|e| panic!("slice: {e:?}"));
        let kept = slice
            .graph
            .nodes
            .iter()
            .find(|n| n.id.as_str() == "build_b");
        assert_eq!(kept.map(|n| &n.kind), Some(&art));
        let fed: Vec<_> = (slice.graph.edges.iter())
            .filter(|e| e.target_node.as_str() == "build_b")
            .map(|e| (e.source_node.to_string(), e.target_port.to_string()))
            .collect();
        let want = [("entry__plan__text", "prompt"), ("build_a", "feedback")];
        assert_eq!(fed, want.map(|(n, p)| (n.to_owned(), p.to_owned())));
        Ok(())
    }
}

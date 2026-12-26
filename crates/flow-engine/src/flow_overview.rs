use std::{collections::BTreeSet, num::NonZeroU32};

use flow_contracts::{
    EdgeInteraction, EdgeKind, FlowGraph, FlowId, FlowInterfaceDef, FlowNode, FlowOverviewResponse,
    FlowOverviewSubFlowSummary, FlowOverviewTurnSummary, FlowTalkLineDef, NodeId, NodeKind, StepId,
    TalkDirection,
};

fn is_disabled(node: &FlowNode) -> bool {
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

fn is_active_work_node(node: &FlowNode) -> bool {
    !is_disabled(node) && !matches!(node.kind, NodeKind::Start {} | NodeKind::End {})
}

fn node_belongs_to_turn(node: &FlowNode, turn_id: &StepId) -> bool {
    let Some(meta) = node.ui_meta.as_ref() else {
        return false;
    };
    if meta.turn_id.as_ref() == Some(turn_id) {
        return true;
    }
    meta.turn_tasks
        .as_ref()
        .is_some_and(|tasks| tasks.iter().any(|task| &task.turn_id == turn_id))
}

fn compute_entry_nodes(graph: &FlowGraph, active_ids: &[NodeId]) -> Vec<NodeId> {
    let active_set: BTreeSet<&NodeId> = active_ids.iter().collect();
    let has_internal_incoming: BTreeSet<&NodeId> = graph
        .edges
        .iter()
        .filter(|edge| {
            edge.kind == EdgeKind::Forward
                && edge.interaction.unwrap_or_default() != EdgeInteraction::Conversation
                && edge.source_node != edge.target_node
                && active_set.contains(&edge.source_node)
                && active_set.contains(&edge.target_node)
        })
        .map(|edge| &edge.target_node)
        .collect();

    active_ids
        .iter()
        .filter(|id| !has_internal_incoming.contains(*id))
        .cloned()
        .collect()
}

/// Pure function summarizing a [`FlowGraph`] into turns, active/entry node lists, typed
/// node buckets (`input`, `loop`, `router`), combined `talk_lines`, and its flow steps with what
/// the flow each runs takes and returns (`interface_of` a flow at a pinned version, if found).
#[must_use]
pub fn build_flow_overview(
    graph: &FlowGraph,
    interface_of: &dyn Fn(&FlowId, Option<NonZeroU32>) -> Option<FlowInterfaceDef>,
) -> FlowOverviewResponse {
    let mut active_node_ids = Vec::new();
    let mut input_node_ids = Vec::new();
    let mut loop_node_ids = Vec::new();
    let mut router_node_ids = Vec::new();
    let mut subflow_nodes = Vec::new();

    for node in &graph.nodes {
        if is_active_work_node(node) {
            active_node_ids.push(node.id.clone());
        }
        match &node.kind {
            NodeKind::Input { .. } => input_node_ids.push(node.id.clone()),
            NodeKind::LoopController { .. } => loop_node_ids.push(node.id.clone()),
            NodeKind::Router { .. } => router_node_ids.push(node.id.clone()),
            NodeKind::SubFlow {
                flow_id,
                pinned_version,
                output_kind,
                ..
            } => subflow_nodes.push(FlowOverviewSubFlowSummary {
                node_id: node.id.clone(),
                label: node.label.clone(),
                flow_id: flow_id.clone(),
                pinned_version: *pinned_version,
                turn_id: node.ui_meta.as_ref().and_then(|m| m.turn_id.clone()),
                output_kind: *output_kind,
                interface: interface_of(flow_id, *pinned_version),
            }),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. } => {}
        }
    }

    let entry_node_ids = compute_entry_nodes(graph, &active_node_ids);

    let mut turn_defs = graph
        .ui_meta
        .as_ref()
        .map_or_else(Vec::new, |meta| meta.turns.clone());
    turn_defs.sort_by(|a, b| {
        a.order_index
            .cmp(&b.order_index)
            .then_with(|| a.id.cmp(&b.id))
    });

    let turns = turn_defs
        .into_iter()
        .map(|turn| {
            let turn_active: Vec<NodeId> = graph
                .nodes
                .iter()
                .filter(|node| is_active_work_node(node) && node_belongs_to_turn(node, &turn.id))
                .map(|node| node.id.clone())
                .collect();
            let turn_entries = compute_entry_nodes(graph, &turn_active);
            FlowOverviewTurnSummary {
                turn_id: turn.id,
                title: turn.title,
                active_node_ids: turn_active,
                entry_node_ids: turn_entries,
                output_name: turn.output_name,
                output_kind: turn.output_kind,
                gate: turn.gate,
            }
        })
        .collect();

    let mut talk_lines = Vec::new();
    let mut seen_talk_ids = BTreeSet::new();
    let mut seen_pairs = BTreeSet::new();

    if let Some(meta_talks) = graph.ui_meta.as_ref().and_then(|m| m.talk_lines.as_ref()) {
        for talk in meta_talks {
            seen_talk_ids.insert(talk.id.clone());
            seen_pairs.insert((talk.from_node.clone(), talk.to_node.clone()));
            talk_lines.push(talk.clone());
        }
    }

    for edge in &graph.edges {
        if edge.interaction != Some(EdgeInteraction::Conversation) {
            continue;
        }
        let pair = (edge.source_node.clone(), edge.target_node.clone());
        if seen_talk_ids.contains(&edge.id) || seen_pairs.contains(&pair) {
            continue;
        }
        seen_talk_ids.insert(edge.id.clone());
        seen_pairs.insert(pair);

        let turn_id = graph
            .nodes
            .iter()
            .find(|node| node.id == edge.source_node)
            .and_then(|node| node.ui_meta.as_ref())
            .and_then(|meta| meta.turn_id.clone());

        talk_lines.push(FlowTalkLineDef {
            id: edge.id.clone(),
            from_node: edge.source_node.clone(),
            to_node: edge.target_node.clone(),
            direction: Some(TalkDirection::OneWay),
            turn_id,
            enabled: None,
            max_messages: None,
            purpose: None,
            step_overrides: None,
        });
    }

    FlowOverviewResponse {
        flow_id: graph.id.clone(),
        name: graph.name.clone(),
        description: graph.description.clone(),
        turns,
        active_node_ids,
        entry_node_ids,
        input_node_ids,
        loop_node_ids,
        router_node_ids,
        talk_lines,
        subflow_nodes: (!subflow_nodes.is_empty()).then_some(subflow_nodes),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentId, FlowEdge, FlowGraphUiMeta, FlowId, FlowNodeTurnTask, FlowNodeUiMeta, FlowTurnDef,
        FlowValue, GateKind, LoopPolicy, NodePosition, OutputKind, PortId, RouterBranchRule,
        StepGateDef, default_ports_for_kind, ports,
    };

    use super::*;

    fn make_node(id: &str, kind: NodeKind, ui_meta: Option<FlowNodeUiMeta>) -> FlowNode {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta,
        }
    }

    #[test]
    fn builds_overview_across_multi_turn_tasks_routers_loops_and_talk_lines() {
        let graph = FlowGraph {
            id: FlowId::from("flw_overview"),
            name: "Overview".to_owned(),
            description: "Desc".to_owned(),
            nodes: vec![
                make_node("start", NodeKind::Start {}, None),
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Text("repo".to_owned()),
                    },
                    Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("turn_1")),
                        ..Default::default()
                    }),
                ),
                make_node(
                    "shared_lead",
                    NodeKind::Agent {
                        agent_id: Some(AgentId::new("agt_lead")),
                        overrides: None,
                        output_globs: Vec::new(),
                        required_output: Some(OutputKind::Cards),
                    },
                    Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("turn_1")),
                        turn_tasks: Some(vec![
                            FlowNodeTurnTask {
                                turn_id: StepId::from("turn_1"),
                                task_prompt: Some("Plan".to_owned()),
                                output_kind: Some(OutputKind::Cards),
                                position: None,
                                parent_loop_id: None,
                            },
                            FlowNodeTurnTask {
                                turn_id: StepId::from("turn_2"),
                                task_prompt: Some("Review".to_owned()),
                                output_kind: Some(OutputKind::Verdict),
                                position: None,
                                parent_loop_id: None,
                            },
                        ]),
                        ..Default::default()
                    }),
                ),
                make_node(
                    "disabled_agent",
                    NodeKind::Agent {
                        agent_id: Some(AgentId::new("agt_off")),
                        overrides: None,
                        output_globs: Vec::new(),
                        required_output: None,
                    },
                    Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("turn_2")),
                        enabled: Some(false),
                        ..Default::default()
                    }),
                ),
                make_node(
                    "router_1",
                    NodeKind::Router {
                        route_field: Some("verdict".to_owned()),
                        routes: vec![RouterBranchRule {
                            id: "go".to_owned(),
                            label: None,
                            when: None,
                            is_default: true,
                            target_port: None,
                        }],
                    },
                    Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("turn_2")),
                        ..Default::default()
                    }),
                ),
                make_node(
                    "loop_1",
                    NodeKind::LoopController {
                        policy: LoopPolicy {
                            max_iterations: NonZeroU32::MIN,
                            max_duration_ms: None,
                            max_loop_tokens: None,
                            max_run_tokens: None,
                            break_on_quota_warning: false,
                            until_data: Vec::new(),
                            exit_when: None,
                        },
                    },
                    Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("turn_2")),
                        ..Default::default()
                    }),
                ),
                make_node("end", NodeKind::End {}, None),
            ],
            edges: vec![
                FlowEdge {
                    id: "e_in".to_owned(),
                    source_node: NodeId::from("input_ws"),
                    source_port: PortId::from(ports::INPUT_OUT),
                    target_node: NodeId::from("shared_lead"),
                    target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                    kind: EdgeKind::Forward,
                    interaction: Some(EdgeInteraction::OutputHandoff),
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
                FlowEdge {
                    id: "e_route".to_owned(),
                    source_node: NodeId::from("shared_lead"),
                    source_port: PortId::from(ports::HARNESS_OUT_RESULT),
                    target_node: NodeId::from("router_1"),
                    target_port: PortId::from(ports::ROUTER_IN),
                    kind: EdgeKind::Forward,
                    interaction: Some(EdgeInteraction::OutputHandoff),
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
                FlowEdge {
                    id: "e_talk_edge".to_owned(),
                    source_node: NodeId::from("shared_lead"),
                    source_port: PortId::from(ports::HARNESS_OUT_TEXT),
                    target_node: NodeId::from("loop_1"),
                    target_port: PortId::from(ports::LOOP_IN),
                    kind: EdgeKind::Forward,
                    interaction: Some(EdgeInteraction::Conversation),
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    FlowTurnDef {
                        wait_for_me: None,
                        segment: None,
                        after_cadence: None,
                        inputs: None,
                        allow_subflow: None,
                        allow_off_round_consults: None,
                        question_policy: None,
                        id: StepId::from("turn_2"),
                        order_index: 2,
                        title: "Verify".to_owned(),
                        description: String::new(),
                        output_name: Some("verdict".to_owned()),
                        output_kind: Some(OutputKind::Verdict),
                        conversation_turns: None,
                        gate: Some(StepGateDef {
                            kind: GateKind::ApproveOutput,
                            prompt: None,
                        }),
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
                    },
                    FlowTurnDef {
                        wait_for_me: None,
                        segment: None,
                        after_cadence: None,
                        inputs: None,
                        allow_subflow: None,
                        allow_off_round_consults: None,
                        question_policy: None,
                        id: StepId::from("turn_1"),
                        order_index: 1,
                        title: "Plan".to_owned(),
                        description: String::new(),
                        output_name: Some("cards".to_owned()),
                        output_kind: Some(OutputKind::Cards),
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
                    },
                ],
                talk_lines: Some(vec![FlowTalkLineDef {
                    id: "talk_meta".to_owned(),
                    from_node: NodeId::from("shared_lead"),
                    to_node: NodeId::from("router_1"),
                    direction: Some(TalkDirection::TwoWay),
                    turn_id: Some(StepId::from("turn_1")),
                    enabled: None,
                    max_messages: None,
                    purpose: None,
                    step_overrides: None,
                }]),
                ..Default::default()
            }),
        };

        let overview = build_flow_overview(&graph, &|_, _| None);
        assert_eq!(overview.subflow_nodes, None);
        assert_eq!(overview.input_node_ids, vec![NodeId::from("input_ws")]);
        assert_eq!(overview.loop_node_ids, vec![NodeId::from("loop_1")]);
        assert_eq!(overview.router_node_ids, vec![NodeId::from("router_1")]);
        assert_eq!(
            overview.active_node_ids,
            vec![
                NodeId::from("input_ws"),
                NodeId::from("shared_lead"),
                NodeId::from("router_1"),
                NodeId::from("loop_1"),
            ]
        );
        assert_eq!(
            overview.entry_node_ids,
            vec![NodeId::from("input_ws"), NodeId::from("loop_1")]
        );
        assert_eq!(overview.turns.len(), 2);
        assert_eq!(overview.turns[0].turn_id, StepId::from("turn_1"));
        assert_eq!(
            overview.turns[0].active_node_ids,
            vec![NodeId::from("input_ws"), NodeId::from("shared_lead")]
        );
        assert_eq!(
            overview.turns[0].entry_node_ids,
            vec![NodeId::from("input_ws")]
        );
        assert_eq!(overview.turns[1].turn_id, StepId::from("turn_2"));
        assert_eq!(
            overview.turns[1].active_node_ids,
            vec![
                NodeId::from("shared_lead"),
                NodeId::from("router_1"),
                NodeId::from("loop_1"),
            ]
        );
        assert_eq!(
            overview.turns[1].entry_node_ids,
            vec![NodeId::from("shared_lead"), NodeId::from("loop_1")]
        );
        assert_eq!(overview.talk_lines.len(), 2);
        assert_eq!(overview.talk_lines[0].id, "talk_meta");
        assert_eq!(overview.talk_lines[1].id, "e_talk_edge");
    }

    #[test]
    fn each_flow_step_says_what_its_flow_takes_and_returns() -> Result<(), serde_json::Error> {
        let step = |id: &str, flow: &str, pinned: Option<u32>| {
            let kind = serde_json::json!({ "SubFlow": { "flow_id": flow,
                "pinned_version": pinned, "output_kind": "Asset" } });
            serde_json::json!({ "id": id, "label": id, "position": { "x": 0.0, "y": 0.0 },
                "kind": kind, "inputs": [], "outputs": [], "ui_meta": { "turn_id": "draw" } })
        };
        let graph: FlowGraph = serde_json::from_value(serde_json::json!({
            "id": "flw_studio", "name": "Studio", "description": "", "edges": [],
            "nodes": [step("art", "flw_art", Some(2)), step("gone", "flw_gone", None)] }))?;
        let interface: FlowInterfaceDef = serde_json::from_value(serde_json::json!({
            "takes": [{ "name": "way", "field_type": "text", "required": true }],
            "returns": [{ "name": "picture", "source": "input", "field_type": "text" }] }))?;
        let found = |id: &FlowId, at: Option<NonZeroU32>| {
            (id.as_str() == "flw_art" && at == NonZeroU32::new(2)).then(|| interface.clone())
        };
        let summary = |node: &str, flow: &str, pinned, interface| FlowOverviewSubFlowSummary {
            node_id: NodeId::from(node),
            label: node.to_owned(),
            flow_id: FlowId::from(flow),
            pinned_version: NonZeroU32::new(pinned),
            turn_id: Some(StepId::from("draw")),
            output_kind: OutputKind::Asset,
            interface,
        };
        assert_eq!(
            build_flow_overview(&graph, &found).subflow_nodes,
            Some(vec![
                summary("art", "flw_art", 2, Some(interface.clone())),
                summary("gone", "flw_gone", 0, None),
            ])
        );
        Ok(())
    }
}

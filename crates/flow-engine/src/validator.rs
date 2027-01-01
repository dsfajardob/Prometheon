use std::collections::{BTreeMap, BTreeSet};

use crate::{
    conditions::{ConditionError, parse_condition},
    session_engine::advice::may_carry_stops_yolo,
};
use flow_contracts::{
    EdgeInteraction, EdgeKind, FlowGraph, FlowNode, NodeId, NodeKind, PortDirection,
    ValidationError, is_safe_relative_path,
};
use petgraph::{
    algo::tarjan_scc,
    graph::{DiGraph, NodeIndex},
};

/// Whether `edge` hands its value on within the round, so that it may close a cycle: a forward
/// handoff. A talk line (`Conversation`) feeds a conversation and a `NextRound` edge the next
/// round (also from a node to itself), so neither does; a `LoopBack` edge is a loop's own.
#[must_use]
pub fn hands_on_within_round(edge: &flow_contracts::FlowEdge) -> bool {
    edge.kind == EdgeKind::Forward
        && edge.interaction.unwrap_or_default() == EdgeInteraction::OutputHandoff
}

/// Whether a plain run (no session, so no rounds and no conversations) of a flow with these
/// forward links `(source, target, interaction)` would miss what the flow means: a `NextRound`
/// link, or a talk line that leads back to where it starts, is an input that never comes there
/// (the coordinator waits on neither, see [`hands_on_within_round`]).
#[must_use]
pub fn plain_run_waits_forever(links: &[(&NodeId, &NodeId, EdgeInteraction)]) -> bool {
    if links
        .iter()
        .any(|(_, _, i)| *i == EdgeInteraction::NextRound)
    {
        return true;
    }
    let mut graph = DiGraph::<&NodeId, ()>::new();
    let mut index = BTreeMap::new();
    for &(from, to, _) in links {
        let a = *index.entry(from).or_insert_with(|| graph.add_node(from));
        let b = *index.entry(to).or_insert_with(|| graph.add_node(to));
        graph.add_edge(a, b, ());
    }
    petgraph::algo::is_cyclic_directed(&graph)
}

/// Validates a `FlowGraph` for structural integrity, port type compatibility,
/// `LoopBack` target constraints, and absence of unguarded cycles. A cycle is one of handoffs
/// within one round: a talk line (`Conversation`) and a handoff to the next round (`NextRound`,
/// also from a node to itself) never close one.
///
/// Pure function over immutable graph data: collects all detected errors
/// deterministically rather than halting on the first violation.
pub fn validate_flow(graph: &FlowGraph) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();
    let mut nodes_by_id: BTreeMap<&NodeId, &FlowNode> = BTreeMap::new();
    // Node ids name files and refs on case-insensitive file systems: `QA` and `qa` collide.
    let mut folded_ids: BTreeSet<String> = BTreeSet::new();

    for node in &graph.nodes {
        if folded_ids.insert(node.id.as_str().to_lowercase()) {
            nodes_by_id.insert(&node.id, node);
        } else {
            errors.push(ValidationError::DuplicateNodeId {
                node_id: node.id.clone(),
            });
        }
    }

    let mut seen_edge_ids: BTreeSet<&str> = BTreeSet::new();
    let mut forward_graph: DiGraph<&NodeId, ()> = DiGraph::new();
    let mut node_indices: BTreeMap<&NodeId, NodeIndex> = BTreeMap::new();

    for &node_id in nodes_by_id.keys() {
        let idx = forward_graph.add_node(node_id);
        node_indices.insert(node_id, idx);
    }

    let mut forward_self_loops: BTreeSet<&NodeId> = BTreeSet::new();

    for edge in &graph.edges {
        if !seen_edge_ids.insert(edge.id.as_str()) {
            errors.push(ValidationError::DuplicateEdgeId {
                edge_id: edge.id.clone(),
            });
        }

        let source_node = nodes_by_id.get(&edge.source_node).copied();
        if source_node.is_none() {
            errors.push(ValidationError::MissingNode {
                edge_id: edge.id.clone(),
                node_id: edge.source_node.clone(),
            });
        }

        let target_node = nodes_by_id.get(&edge.target_node).copied();
        if target_node.is_none() {
            errors.push(ValidationError::MissingNode {
                edge_id: edge.id.clone(),
                node_id: edge.target_node.clone(),
            });
        }

        if matches!(source_node.map(|n| &n.kind), Some(NodeKind::End {})) {
            errors.push(ValidationError::InvalidEndConnection {
                edge_id: edge.id.clone(),
                node_id: edge.source_node.clone(),
            });
            continue;
        }

        if matches!(target_node.map(|n| &n.kind), Some(NodeKind::End {})) {
            errors.push(ValidationError::InvalidEndConnection {
                edge_id: edge.id.clone(),
                node_id: edge.target_node.clone(),
            });
            continue;
        }

        let source_port = source_node.and_then(|node| {
            let found = node.outputs.iter().find(|p| p.id == edge.source_port);
            if found.is_none() {
                errors.push(ValidationError::MissingPort {
                    edge_id: edge.id.clone(),
                    node_id: edge.source_node.clone(),
                    port_id: edge.source_port.clone(),
                    direction: PortDirection::Output,
                });
            }
            found
        });

        let target_port = target_node.and_then(|node| {
            let found = node.inputs.iter().find(|p| p.id == edge.target_port);
            if found.is_none() {
                errors.push(ValidationError::MissingPort {
                    edge_id: edge.id.clone(),
                    node_id: edge.target_node.clone(),
                    port_id: edge.target_port.clone(),
                    direction: PortDirection::Input,
                });
            }
            found
        });

        if let (Some(src_port), Some(dst_port)) = (source_port, target_port)
            && !src_port.data_type.is_compatible_with(dst_port.data_type)
        {
            errors.push(ValidationError::IncompatiblePortTypes {
                edge_id: edge.id.clone(),
                source_type: src_port.data_type,
                target_type: dst_port.data_type,
            });
        }

        match edge.kind {
            EdgeKind::Forward => {
                if let (true, Some(&src_idx), Some(&dst_idx)) = (
                    hands_on_within_round(edge),
                    node_indices.get(&edge.source_node),
                    node_indices.get(&edge.target_node),
                ) {
                    if edge.source_node == edge.target_node {
                        forward_self_loops.insert(&edge.source_node);
                    }
                    forward_graph.add_edge(src_idx, dst_idx, ());
                }
            }
            EdgeKind::LoopBack => {
                if let Some(dst_node) = target_node {
                    let is_loop_controller = match dst_node.kind {
                        NodeKind::LoopController { .. } => true,
                        NodeKind::Start {}
                        | NodeKind::End {}
                        | NodeKind::Input { .. }
                        | NodeKind::Agent { .. }
                        | NodeKind::Code { .. }
                        | NodeKind::Harness { .. }
                        | NodeKind::Router { .. }
                        | NodeKind::SubFlow { .. } => false,
                    };
                    let invalid_feedback_port =
                        target_port.is_some_and(|port| !port.is_loop_feedback);
                    if !is_loop_controller || invalid_feedback_port {
                        errors.push(ValidationError::InvalidLoopBackTarget {
                            edge_id: edge.id.clone(),
                            target_node: edge.target_node.clone(),
                            target_port: edge.target_port.clone(),
                        });
                    }
                }
            }
        }
    }

    let mut unguarded_cycles: Vec<Vec<NodeId>> = Vec::new();
    for scc in tarjan_scc(&forward_graph) {
        if scc.len() > 1 {
            let mut cycle_nodes: Vec<NodeId> = scc
                .into_iter()
                .map(|idx| forward_graph[idx].clone())
                .collect();
            cycle_nodes.sort();
            unguarded_cycles.push(cycle_nodes);
        } else if let Some(&only_idx) = scc.first() {
            let node_id = forward_graph[only_idx];
            if forward_self_loops.contains(node_id) {
                unguarded_cycles.push(vec![node_id.clone()]);
            }
        }
    }

    unguarded_cycles.sort();
    for nodes in unguarded_cycles {
        errors.push(ValidationError::UnguardedCycle { nodes });
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Validates an authored [`FlowGraph`]: enforces all structural rules of [`validate_flow`],
/// rejects any [`NodeKind::Harness`] raw command node with [`ValidationError::RawCommandNode`],
/// rejects any agent `output_globs` entry or node `owned_paths` entry outside the
/// workspace with [`ValidationError::InvalidOutputGlob`], and rejects `stops_yolo` on any node
/// that is not an adviser, switched on or off, with [`ValidationError::InvalidStopsYolo`].
pub fn validate_authored_flow(graph: &FlowGraph) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();
    for node in &graph.nodes {
        let owned = node.ui_meta.as_ref().and_then(|m| m.owned_paths.as_deref());
        for path in owned.unwrap_or(&[]) {
            // `.` owns the whole working folder.
            if path.trim() != "." && !is_safe_relative_path(path) {
                errors.push(ValidationError::InvalidOutputGlob {
                    node_id: node.id.clone(),
                    pattern: path.clone(),
                });
            }
        }
        if node
            .ui_meta
            .as_ref()
            .is_some_and(|m| m.stops_yolo.is_some())
            && !may_carry_stops_yolo(graph, node)
        {
            errors.push(ValidationError::InvalidStopsYolo {
                node_id: node.id.clone(),
            });
        }
        match &node.kind {
            NodeKind::Harness { .. } => errors.push(ValidationError::RawCommandNode {
                node_id: node.id.clone(),
            }),
            NodeKind::Agent { output_globs, .. } => {
                for pattern in output_globs {
                    if !is_safe_relative_path(pattern) {
                        errors.push(ValidationError::InvalidOutputGlob {
                            node_id: node.id.clone(),
                            pattern: pattern.clone(),
                        });
                    }
                }
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => {}
        }
    }

    if let Err(structural) = validate_flow(graph) {
        errors.extend(structural);
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Checks every condition of the graph (edge `when`, router route `when`, loop `exit_when`)
/// against the whitelisted grammar of [`crate::conditions`], naming where each refusal sits
/// (an edge id or a node id). A blank condition means "always" and passes.
pub fn validate_conditions(graph: &FlowGraph) -> Result<(), Vec<(String, ConditionError)>> {
    let mut errors = Vec::new();
    let mut check = |at: &str, raw: &str| {
        if !raw.trim().is_empty()
            && let Err(err) = parse_condition(raw)
        {
            errors.push((at.to_owned(), err));
        }
    };
    for edge in &graph.edges {
        if let Some(raw) = edge.when.as_deref() {
            check(&edge.id, raw);
        }
    }
    for node in &graph.nodes {
        match &node.kind {
            NodeKind::Router { routes, .. } => {
                for raw in routes.iter().filter_map(|r| r.when.as_deref()) {
                    check(node.id.as_str(), raw);
                }
            }
            NodeKind::LoopController { policy } => {
                if let Some(raw) = policy.exit_when.as_deref() {
                    check(node.id.as_str(), raw);
                }
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::SubFlow { .. } => {}
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU32, path::PathBuf};

    use flow_contracts::{
        FlowEdge, FlowId, FlowValue, GitSnapshot, LoopPolicy, NodePosition, PortDataType, PortId,
        default_ports_for_kind, ports,
    };

    use super::*;

    fn make_node(id: &str, kind: NodeKind) -> FlowNode {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    }

    fn make_harness_node(id: &str) -> FlowNode {
        make_node(
            id,
            NodeKind::Harness {
                cli_bin: "fake-cli".to_owned(),
                args_template: Vec::new(),
                prompt_template: "run".to_owned(),
                output_globs: Vec::new(),
                agent_id: None,
                harness_id: None,
                env: None,
                scratch_files: None,
                stdin: None,
                static_vars: None,
            },
        )
    }

    fn make_loop_node(id: &str) -> FlowNode {
        let max_iterations = NonZeroU32::MIN.saturating_add(4);
        make_node(
            id,
            NodeKind::LoopController {
                policy: LoopPolicy {
                    max_iterations,
                    max_duration_ms: None,
                    max_loop_tokens: None,
                    max_run_tokens: None,
                    break_on_quota_warning: false,
                    until_data: Vec::new(),
                    exit_when: None,
                },
            },
        )
    }

    fn make_graph(nodes: Vec<FlowNode>, edges: Vec<FlowEdge>) -> FlowGraph {
        FlowGraph {
            id: FlowId::from("flow-test"),
            name: "Test Flow".to_owned(),
            description: String::new(),
            nodes,
            edges,
            ui_meta: None,
        }
    }

    fn edge(
        id: &str,
        src_node: &str,
        src_port: &str,
        dst_node: &str,
        dst_port: &str,
        kind: EdgeKind,
    ) -> FlowEdge {
        FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(src_node),
            source_port: PortId::from(src_port),
            target_node: NodeId::from(dst_node),
            target_port: PortId::from(dst_port),
            kind,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    #[test]
    fn validate_conditions_rejects_unknown_identifiers_and_operators() {
        let mut ok = edge("e_ok", "a", "text", "b", "prompt", EdgeKind::Forward);
        ok.when = Some("verdict == 'approved' && iteration < 3".to_owned());
        let mut blank = edge("e_blank", "a", "text", "b", "prompt", EdgeKind::Forward);
        blank.when = Some("  ".to_owned());
        let graph = make_graph(
            vec![make_harness_node("a"), make_harness_node("b")],
            vec![ok.clone(), blank],
        );
        assert_eq!(validate_conditions(&graph), Ok(()));
        let mut unknown = edge("e_bad", "a", "text", "b", "prompt", EdgeKind::Forward);
        unknown.when = Some("env.HOME == 'x'".to_owned());
        let mut loop_node = make_loop_node("lp");
        if let NodeKind::LoopController { policy } = &mut loop_node.kind {
            policy.exit_when = Some("tag ~= 'x'".to_owned());
        }
        let graph = make_graph(vec![make_harness_node("a"), loop_node], vec![ok, unknown]);
        assert_eq!(
            validate_conditions(&graph),
            Err(vec![
                (
                    "e_bad".to_owned(),
                    ConditionError::UnknownIdentifier {
                        name: "env".to_owned()
                    }
                ),
                (
                    "lp".to_owned(),
                    ConditionError::UnknownOperator { op: "~".to_owned() }
                ),
            ])
        );
    }

    #[test]
    fn valid_dag_passes() {
        let input = make_node(
            "in_1",
            NodeKind::Input {
                value: FlowValue::Text("hello".to_owned()),
            },
        );
        let h1 = make_harness_node("h_1");
        let h2 = make_harness_node("h_2");

        let graph = make_graph(
            vec![input, h1, h2],
            vec![
                edge(
                    "e1",
                    "in_1",
                    ports::INPUT_OUT,
                    "h_1",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                edge(
                    "e2",
                    "h_1",
                    ports::HARNESS_OUT_TEXT,
                    "h_2",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
            ],
        );

        assert_eq!(validate_flow(&graph), Ok(()));
    }

    #[test]
    fn valid_loop_controller_cycle_passes() {
        let input = make_node(
            "in_ws",
            NodeKind::Input {
                value: FlowValue::Workspace(GitSnapshot {
                    repo_root: PathBuf::from("/tmp/repo"),
                    commit_sha: "abc123".to_owned(),
                    hidden_ref: "refs/heads/main".to_owned(),
                    diff_asset: None,
                    folder_heads: None,
                }),
            },
        );
        let loop_ctrl = make_loop_node("loop_1");
        let body = make_harness_node("body_1");
        let post = make_harness_node("post_1");

        let graph = make_graph(
            vec![input, loop_ctrl, body, post],
            vec![
                edge(
                    "e_entry",
                    "in_ws",
                    ports::INPUT_OUT,
                    "loop_1",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                edge(
                    "e_cont",
                    "loop_1",
                    ports::LOOP_CONTINUE,
                    "body_1",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                edge(
                    "e_back",
                    "body_1",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_1",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                edge(
                    "e_exit",
                    "loop_1",
                    ports::LOOP_EXIT,
                    "post_1",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
            ],
        );

        assert_eq!(validate_flow(&graph), Ok(()));
    }

    #[test]
    fn rejects_incompatible_text_to_workspace_edge() {
        let input = make_node(
            "in_text",
            NodeKind::Input {
                value: FlowValue::Text("not a repo".to_owned()),
            },
        );
        let h1 = make_harness_node("h_1");

        let graph = make_graph(
            vec![input, h1],
            vec![edge(
                "e_bad_type",
                "in_text",
                ports::INPUT_OUT,
                "h_1",
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            )],
        );

        let Err(errs) = validate_flow(&graph) else {
            panic!("expected incompatible port type error");
        };
        assert_eq!(
            errs,
            vec![ValidationError::IncompatiblePortTypes {
                edge_id: "e_bad_type".to_owned(),
                source_type: PortDataType::Text,
                target_type: PortDataType::Workspace,
            }]
        );
    }

    #[test]
    fn rejects_loopback_to_non_loop_controller() {
        let h1 = make_harness_node("h_1");
        let h2 = make_harness_node("h_2");

        let graph = make_graph(
            vec![h1, h2],
            vec![
                edge(
                    "e_fwd",
                    "h_1",
                    ports::HARNESS_OUT_TEXT,
                    "h_2",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                edge(
                    "e_bad_loopback",
                    "h_2",
                    ports::HARNESS_OUT_TEXT,
                    "h_1",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
        );

        let Err(errs) = validate_flow(&graph) else {
            panic!("expected InvalidLoopBackTarget error");
        };
        assert_eq!(
            errs,
            vec![ValidationError::InvalidLoopBackTarget {
                edge_id: "e_bad_loopback".to_owned(),
                target_node: NodeId::from("h_1"),
                target_port: PortId::from(ports::HARNESS_IN_FEEDBACK),
            }]
        );
    }

    #[test]
    fn rejects_loopback_to_non_feedback_port_on_loop_controller() {
        let loop_ctrl = make_loop_node("loop_1");
        let body = make_harness_node("body_1");

        let graph = make_graph(
            vec![loop_ctrl, body],
            vec![
                edge(
                    "e_cont",
                    "loop_1",
                    ports::LOOP_CONTINUE,
                    "body_1",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                edge(
                    "e_bad_port",
                    "body_1",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_1",
                    ports::LOOP_IN,
                    EdgeKind::LoopBack,
                ),
            ],
        );

        let Err(errs) = validate_flow(&graph) else {
            panic!("expected InvalidLoopBackTarget error");
        };
        assert_eq!(
            errs,
            vec![ValidationError::InvalidLoopBackTarget {
                edge_id: "e_bad_port".to_owned(),
                target_node: NodeId::from("loop_1"),
                target_port: PortId::from(ports::LOOP_IN),
            }]
        );
    }

    #[test]
    fn rejects_unguarded_two_node_cycle() {
        let h_b = make_harness_node("node_b");
        let h_a = make_harness_node("node_a");

        let graph = make_graph(
            vec![h_b, h_a],
            vec![
                edge(
                    "e1",
                    "node_a",
                    ports::HARNESS_OUT_TEXT,
                    "node_b",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                edge(
                    "e2",
                    "node_b",
                    ports::HARNESS_OUT_TEXT,
                    "node_a",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
            ],
        );

        let Err(errs) = validate_flow(&graph) else {
            panic!("expected UnguardedCycle error");
        };
        assert_eq!(
            errs,
            vec![ValidationError::UnguardedCycle {
                nodes: vec![NodeId::from("node_a"), NodeId::from("node_b")],
            }]
        );
    }

    #[test]
    fn rejects_unguarded_self_loop() {
        let h1 = make_harness_node("solo");

        let graph = make_graph(
            vec![h1],
            vec![edge(
                "e_self",
                "solo",
                ports::HARNESS_OUT_TEXT,
                "solo",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
        );

        let Err(errs) = validate_flow(&graph) else {
            panic!("expected UnguardedCycle error for self-loop");
        };
        assert_eq!(
            errs,
            vec![ValidationError::UnguardedCycle {
                nodes: vec![NodeId::from("solo")],
            }]
        );
    }

    /// A handoff to the next round, back to an earlier node or to the node itself, and a talk
    /// line close no cycle; the same edges as handoffs within the round still do.
    #[test]
    fn next_round_and_talk_edges_close_no_cycle() {
        use EdgeInteraction::{Conversation, NextRound, OutputHandoff};
        let link = |(from, to, interaction): (&str, &str, Option<EdgeInteraction>)| {
            let (out, prompt) = (ports::HARNESS_OUT_TEXT, ports::HARNESS_IN_PROMPT);
            let mut e = edge(
                &format!("{from}{to}"),
                from,
                out,
                to,
                prompt,
                EdgeKind::Forward,
            );
            e.interaction = interaction;
            e
        };
        let cycle = |ids: &[&str]| {
            Err(vec![ValidationError::UnguardedCycle {
                nodes: ids.iter().map(|id| NodeId::from(*id)).collect(),
            }])
        };
        let cases = [
            (("b", "a", Some(NextRound)), Ok(())),
            (("b", "b", Some(NextRound)), Ok(())),
            (("b", "a", Some(Conversation)), Ok(())),
            (("b", "a", Some(OutputHandoff)), cycle(&["a", "b"])),
            (("b", "b", None), cycle(&["b"])),
        ];
        for (back, expected) in cases {
            let edges = vec![link(("a", "b", None)), link(back)];
            let graph = make_graph(vec![make_harness_node("a"), make_harness_node("b")], edges);
            assert_eq!(validate_flow(&graph), expected, "{back:?}");
        }
    }

    #[test]
    fn rejects_duplicate_node_and_edge_ids_and_missing_ports() {
        let h1 = make_harness_node("h_1");
        let h1_dup = make_harness_node("h_1");
        let h2 = make_harness_node("h_2");
        let h2_case = make_harness_node("H_2");

        let graph = make_graph(
            vec![h1, h1_dup, h2, h2_case],
            vec![
                edge(
                    "dup_edge",
                    "h_1",
                    ports::HARNESS_OUT_TEXT,
                    "h_2",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                edge(
                    "dup_edge",
                    "h_1",
                    "nonexistent_out",
                    "h_2",
                    "nonexistent_in",
                    EdgeKind::Forward,
                ),
                edge(
                    "missing_node_edge",
                    "ghost",
                    ports::HARNESS_OUT_TEXT,
                    "h_2",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
            ],
        );

        let Err(errs) = validate_flow(&graph) else {
            panic!("expected validation errors");
        };

        for dup in ["h_1", "H_2"] {
            assert!(errs.contains(&ValidationError::DuplicateNodeId {
                node_id: NodeId::from(dup),
            }));
        }
        assert!(errs.contains(&ValidationError::DuplicateEdgeId {
            edge_id: "dup_edge".to_owned(),
        }));
        assert!(errs.contains(&ValidationError::MissingPort {
            edge_id: "dup_edge".to_owned(),
            node_id: NodeId::from("h_1"),
            port_id: PortId::from("nonexistent_out"),
            direction: PortDirection::Output,
        }));
        assert!(errs.contains(&ValidationError::MissingPort {
            edge_id: "dup_edge".to_owned(),
            node_id: NodeId::from("h_2"),
            port_id: PortId::from("nonexistent_in"),
            direction: PortDirection::Input,
        }));
        assert!(errs.contains(&ValidationError::MissingNode {
            edge_id: "missing_node_edge".to_owned(),
            node_id: NodeId::from("ghost"),
        }));
    }

    #[test]
    fn rejects_edges_targeting_or_sourcing_end_node() {
        let start = make_node("node_start", NodeKind::Start {});
        let worker = make_harness_node("h_1");
        let end = make_node("node_end", NodeKind::End {});

        // Standalone End node with no edges passes.
        let valid_graph = make_graph(
            vec![start.clone(), worker.clone(), end.clone()],
            vec![edge(
                "e_start_worker",
                "node_start",
                ports::START_OUT,
                "h_1",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
        );
        assert_eq!(validate_flow(&valid_graph), Ok(()));

        // Edge targeting End node fails with InvalidEndConnection.
        let target_end_graph = make_graph(
            vec![start.clone(), worker.clone(), end.clone()],
            vec![
                edge(
                    "e_start_worker",
                    "node_start",
                    ports::START_OUT,
                    "h_1",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                edge(
                    "e_to_end",
                    "h_1",
                    ports::HARNESS_OUT_TEXT,
                    "node_end",
                    ports::END_IN,
                    EdgeKind::Forward,
                ),
            ],
        );
        let Err(target_errs) = validate_flow(&target_end_graph) else {
            panic!("expected InvalidEndConnection for edge targeting End");
        };
        assert_eq!(
            target_errs,
            vec![ValidationError::InvalidEndConnection {
                edge_id: "e_to_end".to_owned(),
                node_id: NodeId::from("node_end"),
            }]
        );

        // Edge sourcing from End node fails with InvalidEndConnection.
        let source_end_graph = make_graph(
            vec![start, worker, end],
            vec![edge(
                "e_from_end",
                "node_end",
                ports::START_OUT,
                "h_1",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
        );
        let Err(source_errs) = validate_flow(&source_end_graph) else {
            panic!("expected InvalidEndConnection for edge sourcing from End");
        };
        assert_eq!(
            source_errs,
            vec![ValidationError::InvalidEndConnection {
                edge_id: "e_from_end".to_owned(),
                node_id: NodeId::from("node_end"),
            }]
        );
    }

    #[test]
    fn validate_authored_flow_rejects_raw_command_node_naming_node_id() {
        let graph = make_graph(vec![make_harness_node("raw_worker")], Vec::new());
        assert_eq!(
            validate_authored_flow(&graph),
            Err(vec![ValidationError::RawCommandNode {
                node_id: NodeId::from("raw_worker"),
            }])
        );
    }

    #[test]
    fn validate_authored_flow_refuses_stops_yolo_on_non_adviser() {
        use flow_contracts::{
            CodeLanguage, FlowGraphUiMeta, FlowNodeUiMeta, FlowTurnDef, OutputKind, StepId,
        };
        use serde_json::json;

        let mk_step = |id: &str, extra: serde_json::Value| -> FlowTurnDef {
            let mut v = json!({
                "id": id, "order_index": 1, "title": id, "description": "", "output_kind": "Verdict"
            });
            if let (Some(dst), Some(src)) = (v.as_object_mut(), extra.as_object()) {
                dst.extend(src.clone());
            }
            serde_json::from_value(v).unwrap_or_else(|e| panic!("step fixture: {e}"))
        };
        let ui_meta = Some(FlowGraphUiMeta {
            turns: vec![
                mk_step(
                    "s_gate",
                    json!({ "step_mode": "per_card_loop", "gate": { "kind": "approve_card" } }),
                ),
                mk_step("s_plain", json!({ "step_mode": "per_card_loop" })),
                mk_step("s_whole", json!({ "gate": { "kind": "approve_card" } })),
            ],
            ..Default::default()
        });
        let mk_agent = |id: &str,
                        turn: Option<&str>,
                        out: Option<OutputKind>,
                        enabled: Option<bool>,
                        stops_yolo: Option<bool>| {
            let mut node = make_node(
                id,
                NodeKind::Agent {
                    agent_id: None,
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: out,
                },
            );
            node.ui_meta = Some(FlowNodeUiMeta {
                turn_id: turn.map(StepId::from),
                enabled,
                stops_yolo,
                ..Default::default()
            });
            node
        };
        let mut code_node = make_node(
            "n_code",
            NodeKind::Code {
                language: CodeLanguage::Python,
                script: String::new(),
                output_kind: OutputKind::Verdict,
                writes_code: false,
                timeout_secs: 30,
                env_names: Vec::new(),
                reviewed: true,
                data_fields: None,
                program: None,
            },
        );
        code_node.ui_meta = Some(FlowNodeUiMeta {
            turn_id: Some(StepId::from("s_gate")),
            stops_yolo: Some(false),
            ..Default::default()
        });

        let cases = [
            (
                "adviser false passes",
                mk_agent(
                    "a_ok_f",
                    Some("s_gate"),
                    Some(OutputKind::Verdict),
                    None,
                    Some(false),
                ),
                true,
            ),
            (
                "adviser true passes",
                mk_agent(
                    "a_ok_t",
                    Some("s_gate"),
                    Some(OutputKind::Verdict),
                    None,
                    Some(true),
                ),
                true,
            ),
            (
                "non-adviser unset passes",
                mk_agent(
                    "a_unset",
                    Some("s_plain"),
                    Some(OutputKind::Text),
                    None,
                    None,
                ),
                true,
            ),
            (
                "non-verdict agent refused",
                mk_agent(
                    "a_text",
                    Some("s_gate"),
                    Some(OutputKind::Text),
                    None,
                    Some(false),
                ),
                false,
            ),
            (
                "adviser switched off keeps its switch",
                mk_agent(
                    "a_off",
                    Some("s_gate"),
                    Some(OutputKind::Verdict),
                    Some(false),
                    Some(false),
                ),
                true,
            ),
            (
                "ungated step refused",
                mk_agent(
                    "a_plain",
                    Some("s_plain"),
                    Some(OutputKind::Verdict),
                    None,
                    Some(true),
                ),
                false,
            ),
            (
                "non-per-card step refused",
                mk_agent(
                    "a_whole",
                    Some("s_whole"),
                    Some(OutputKind::Verdict),
                    None,
                    Some(false),
                ),
                false,
            ),
            (
                "no step refused",
                mk_agent(
                    "a_orphan",
                    None,
                    Some(OutputKind::Verdict),
                    None,
                    Some(false),
                ),
                false,
            ),
            ("non-agent code node refused", code_node, false),
        ];
        for (label, node, ok) in cases {
            let mut graph = make_graph(vec![node.clone()], Vec::new());
            graph.ui_meta = ui_meta.clone();
            let want = if ok {
                Ok(())
            } else {
                Err(vec![ValidationError::InvalidStopsYolo { node_id: node.id }])
            };
            assert_eq!(validate_authored_flow(&graph), want, "{label}");
        }
    }
}

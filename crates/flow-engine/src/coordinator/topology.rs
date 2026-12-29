use std::collections::{BTreeMap, BTreeSet, VecDeque};

use flow_contracts::{
    EdgeKind, FlowEdge, FlowGraph, FlowNode, LoopPolicy, NodeId, ports,
    session_runtime::NodeContinuationMode,
};

use crate::{
    executors::{is_visual_only_kind, loop_policy},
    validator::hands_on_within_round,
};

use super::types::{RunCheckpoint, finished_snapshot};

/// Pure map from each `LoopController` node ID in `graph` to the set of member node IDs inside
/// that loop's body.
#[must_use]
pub fn loop_body_nodes_map(graph: &FlowGraph) -> BTreeMap<NodeId, BTreeSet<NodeId>> {
    GraphTopology::from_graph(graph).loop_body_nodes
}

/// The cut nodes of `checkpoint` that start fresh because they rerun with an unfinished loop
/// from round 1, so the caller can say so where the person reads it.
#[must_use]
pub fn continuations_restarting_with_loop(
    graph: &FlowGraph,
    checkpoint: &RunCheckpoint,
) -> Vec<NodeId> {
    let carried = carried_continuations(&GraphTopology::from_graph(graph), checkpoint);
    checkpoint
        .continuations
        .keys()
        .filter(|id| !carried.contains_key(*id))
        .cloned()
        .collect()
}

/// The continuations a resumed run hands on. A node inside a loop the earlier run had not
/// finished reruns with that loop from round 1, so it starts fresh: work cut in a later round
/// was made against that round's base and never carries over to round 1.
pub(super) fn carried_continuations(
    topology: &GraphTopology,
    checkpoint: &RunCheckpoint,
) -> BTreeMap<NodeId, NodeContinuationMode> {
    let loop_finished = |loop_id: &NodeId| {
        checkpoint
            .completed
            .get(loop_id)
            .is_some_and(finished_snapshot)
    };
    let mut carried = BTreeMap::new();
    for (node_id, mode) in &checkpoint.continuations {
        let reruns_with_loop = topology
            .loop_body_nodes
            .iter()
            .any(|(loop_id, body)| body.contains(node_id) && !loop_finished(loop_id));
        if reruns_with_loop {
            tracing::info!(
                node = %node_id,
                "the node reruns with its loop from round 1, so its cut work starts afresh"
            );
            continue;
        }
        carried.insert(node_id.clone(), mode.clone());
    }
    carried
}

/// Static adjacency and loop-body index of a validated [`FlowGraph`].
///
/// Each active edge is stored once in `edges` and referenced by its dense `usize` index in the
/// adjacency lists so runtime edge delivery state can be indexed in `O(1)` without cloning edge
/// IDs or doing `BTreeMap<String, _>` lookups on every scheduler step.
pub(super) struct GraphTopology {
    pub(super) nodes: BTreeMap<NodeId, FlowNode>,
    pub(super) edges: Vec<FlowEdge>,
    pub(super) forward_in_edges: BTreeMap<NodeId, Vec<usize>>,
    pub(super) forward_out_edges: BTreeMap<NodeId, Vec<usize>>,
    pub(super) loopback_in_edges: BTreeMap<NodeId, Vec<usize>>,
    pub(super) loopback_out_edges: BTreeMap<NodeId, Vec<usize>>,
    /// For each loop controller node, the set of nodes reachable from its `continue` port via `Forward` edges.
    pub(super) loop_body_nodes: BTreeMap<NodeId, BTreeSet<NodeId>>,
    /// The values the session was given (`given.<name>`), read by every condition of the run.
    pub(super) given: BTreeMap<String, String>,
}

impl GraphTopology {
    pub(super) fn from_graph(graph: &FlowGraph) -> Self {
        let mut nodes = BTreeMap::new();
        let mut forward_in_edges: BTreeMap<NodeId, Vec<usize>> = BTreeMap::new();
        let mut forward_out_edges: BTreeMap<NodeId, Vec<usize>> = BTreeMap::new();
        let mut loopback_in_edges: BTreeMap<NodeId, Vec<usize>> = BTreeMap::new();
        let mut loopback_out_edges: BTreeMap<NodeId, Vec<usize>> = BTreeMap::new();
        let mut edges = Vec::with_capacity(graph.edges.len());

        let mut visual_only_ids = BTreeSet::new();
        for node in &graph.nodes {
            if is_visual_only_kind(&node.kind) {
                visual_only_ids.insert(&node.id);
                continue;
            }
            nodes.insert(node.id.clone(), node.clone());
        }

        for edge in &graph.edges {
            // A talk line or a handoff to the next round hands nothing on within the run, as the
            // validator's cycle check reads them: no node waits for one (a session hands them on).
            if visual_only_ids.contains(&edge.source_node)
                || visual_only_ids.contains(&edge.target_node)
                || (edge.kind == EdgeKind::Forward && !hands_on_within_round(edge))
            {
                continue;
            }
            let edge_idx = edges.len();
            match edge.kind {
                EdgeKind::Forward => {
                    forward_out_edges
                        .entry(edge.source_node.clone())
                        .or_default()
                        .push(edge_idx);
                    forward_in_edges
                        .entry(edge.target_node.clone())
                        .or_default()
                        .push(edge_idx);
                }
                EdgeKind::LoopBack => {
                    loopback_out_edges
                        .entry(edge.source_node.clone())
                        .or_default()
                        .push(edge_idx);
                    loopback_in_edges
                        .entry(edge.target_node.clone())
                        .or_default()
                        .push(edge_idx);
                }
            }
            edges.push(edge.clone());
        }

        let mut loop_body_nodes = BTreeMap::new();
        for (node_id, node) in &nodes {
            if loop_policy(&node.kind).is_some() {
                let body = compute_loop_body_nodes(node_id, &nodes, &edges, &forward_out_edges);
                loop_body_nodes.insert(node_id.clone(), body);
            }
        }

        Self {
            nodes,
            edges,
            forward_in_edges,
            forward_out_edges,
            loopback_in_edges,
            loopback_out_edges,
            loop_body_nodes,
            given: graph
                .ui_meta
                .as_ref()
                .and_then(|m| m.given.clone())
                .unwrap_or_default(),
        }
    }

    pub(super) fn loop_policy_for(&self, node_id: &NodeId) -> Option<&LoopPolicy> {
        self.nodes
            .get(node_id)
            .and_then(|node| loop_policy(&node.kind))
    }

    pub(super) fn forward_in(&self, node_id: &NodeId) -> &[usize] {
        self.forward_in_edges
            .get(node_id)
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn loopback_in(&self, node_id: &NodeId) -> &[usize] {
        self.loopback_in_edges
            .get(node_id)
            .map_or(&[], Vec::as_slice)
    }
}

fn compute_loop_body_nodes(
    loop_id: &NodeId,
    nodes: &BTreeMap<NodeId, FlowNode>,
    edges: &[FlowEdge],
    forward_out_edges: &BTreeMap<NodeId, Vec<usize>>,
) -> BTreeSet<NodeId> {
    let mut declared = BTreeSet::new();
    if let Some(member_ids) = nodes
        .get(loop_id)
        .and_then(|n| n.ui_meta.as_ref())
        .and_then(|m| m.loop_member_ids.as_ref())
    {
        for id in member_ids {
            if id != loop_id && nodes.contains_key(id) {
                declared.insert(id.clone());
            }
        }
    }
    for (id, node) in nodes {
        if id != loop_id
            && node
                .ui_meta
                .as_ref()
                .and_then(|m| m.parent_loop_id.as_ref())
                == Some(loop_id)
        {
            declared.insert(id.clone());
        }
    }
    if !declared.is_empty() {
        return declared;
    }

    let mut from_exit: BTreeSet<&NodeId> = BTreeSet::new();
    let mut exit_queue: VecDeque<&NodeId> = VecDeque::new();
    if let Some(out_edges) = forward_out_edges.get(loop_id) {
        for &edge_idx in out_edges {
            let edge = &edges[edge_idx];
            if edge.source_port.as_str() != ports::LOOP_CONTINUE
                && &edge.target_node != loop_id
                && from_exit.insert(&edge.target_node)
            {
                exit_queue.push_back(&edge.target_node);
            }
        }
    }
    while let Some(current) = exit_queue.pop_front() {
        if let Some(out_edges) = forward_out_edges.get(current) {
            for &edge_idx in out_edges {
                let edge = &edges[edge_idx];
                if &edge.target_node != loop_id && from_exit.insert(&edge.target_node) {
                    exit_queue.push_back(&edge.target_node);
                }
            }
        }
    }

    let mut visited: BTreeSet<&NodeId> = BTreeSet::new();
    let mut queue: VecDeque<&NodeId> = VecDeque::new();
    if let Some(out_edges) = forward_out_edges.get(loop_id) {
        for &edge_idx in out_edges {
            let edge = &edges[edge_idx];
            if edge.source_port.as_str() == ports::LOOP_CONTINUE
                && !from_exit.contains(&edge.target_node)
                && visited.insert(&edge.target_node)
            {
                queue.push_back(&edge.target_node);
            }
        }
    }
    while let Some(current) = queue.pop_front() {
        if let Some(out_edges) = forward_out_edges.get(current) {
            for &edge_idx in out_edges {
                let edge = &edges[edge_idx];
                if &edge.target_node != loop_id
                    && !from_exit.contains(&edge.target_node)
                    && visited.insert(&edge.target_node)
                {
                    queue.push_back(&edge.target_node);
                }
            }
        }
    }
    visited.into_iter().cloned().collect()
}

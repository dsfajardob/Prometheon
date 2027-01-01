use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    EdgeKind, FlowEdge, FlowGraph, FlowValue, GitSnapshot, NodeExecutionSnapshot, NodeId, NodeKind,
    NodeRunStatus, PortId, RunId, RunResultBranch, ports,
};

use crate::{executors::RunFolder, validator::hands_on_within_round};

/// Pure computation of the terminal published branches for a succeeded Git run: selects the last
/// snapshot of every agent/harness node, code node that writes into its folder (whatever it
/// outputs: its checkpoint holds the work it was handed, so the work of an asset worker before
/// it travels on) and flow step (the head of its child session's branch) whose `workspace`
/// output no other executed node consumes (a code node that writes nothing passes it through),
/// naming the branch `prometheon/run-<first8>` when there is one such node and
/// `prometheon/run-<first8>/<node_id>` when there are several.
#[must_use]
pub fn compute_result_branches(
    run_id: &RunId,
    graph: &FlowGraph,
    nodes: &BTreeMap<NodeId, NodeExecutionSnapshot>,
) -> Vec<RunResultBranch> {
    let heads = unconsumed_workspaces(graph, nodes)
        .into_iter()
        .filter(|(_, snap)| !snap.commit_sha.trim().is_empty())
        .map(|(node_id, snap)| (node_id.clone(), snap.commit_sha.clone()))
        .collect();
    name_result_branches(run_id, None, heads)
}

/// [`compute_result_branches`] in each of the run's other folders: the head each such node left
/// there (its snapshot's `folder_heads`) when it moved from the folder's base, on
/// `prometheon/run-<first8>/<folder slug>` in that folder's repository (`-<folder slug>` in the
/// workspace's own), with `/<node_id>` after it when several nodes left one there.
#[must_use]
pub fn compute_folder_result_branches(
    run_id: &RunId,
    graph: &FlowGraph,
    nodes: &BTreeMap<NodeId, NodeExecutionSnapshot>,
    folders: &[RunFolder],
) -> Vec<RunResultBranch> {
    let last = unconsumed_workspaces(graph, nodes);
    let in_folder = |folder: &RunFolder| {
        let heads = last
            .iter()
            .filter_map(|(node_id, snap)| {
                let head = snap.folder_heads.as_ref()?.get(&folder.id)?;
                (*head != folder.base).then(|| ((*node_id).clone(), head.clone()))
            })
            .collect();
        name_result_branches(run_id, Some(folder), heads)
    };
    folders.iter().flat_map(in_folder).collect()
}

fn name_result_branches(
    run_id: &RunId,
    folder: Option<&RunFolder>,
    heads: Vec<(NodeId, String)>,
) -> Vec<RunResultBranch> {
    let short_run: String = run_id.as_str().chars().take(8).collect();
    let base = match folder {
        Some(f) if f.in_workspace_repo => format!("prometheon/run-{short_run}-{}", f.slug),
        Some(f) => format!("prometheon/run-{short_run}/{}", f.slug),
        None => format!("prometheon/run-{short_run}"),
    };
    let multi = heads.len() > 1;
    heads
        .into_iter()
        .map(|(node_id, commit)| RunResultBranch {
            branch: if multi {
                format!("{base}/{node_id}")
            } else {
                base.clone()
            },
            node_id,
            commit,
            folder_id: folder.map(|f| f.id.clone()),
        })
        .collect()
}

/// The last snapshot of every agent/harness node, code node that writes code and flow step
/// whose `workspace` output no other executed node consumes. A code node that writes nothing
/// is never a result and passes its input through: an edge into it consumes its source only
/// when what it hands on is consumed in turn, so the writer before a reader (an agent whose
/// tests it runs) stays the result.
fn unconsumed_workspaces<'a>(
    graph: &FlowGraph,
    nodes: &'a BTreeMap<NodeId, NodeExecutionSnapshot>,
) -> Vec<(&'a NodeId, &'a GitSnapshot)> {
    let agent_node_ids: BTreeSet<&NodeId> = graph
        .nodes
        .iter()
        .filter(|n| {
            matches!(
                n.kind,
                NodeKind::Agent { .. }
                    | NodeKind::Harness { .. }
                    | NodeKind::SubFlow { .. }
                    | NodeKind::Code {
                        writes_code: true,
                        ..
                    }
            )
        })
        .map(|n| &n.id)
        .collect();
    let work = WorkEdges::of(graph, nodes);
    let consumed_sources: BTreeSet<&NodeId> = (work.out.iter())
        .filter(|edge| work.consumes(edge, &mut BTreeSet::new()))
        .map(|edge| &edge.source_node)
        .collect();

    let workspace_port = PortId::from(ports::HARNESS_OUT_WORKSPACE);
    let mut unconsumed = Vec::new();
    for (node_id, snap) in nodes {
        if !agent_node_ids.contains(node_id)
            || consumed_sources.contains(node_id)
            || !matches!(
                snap.status,
                NodeRunStatus::Succeeded | NodeRunStatus::RolledBack
            )
        {
            continue;
        }
        if let Some(FlowValue::Workspace(ws_snap)) = snap.outputs.get(&workspace_port) {
            unconsumed.push((node_id, ws_snap));
        }
    }
    unconsumed
}

/// Where the work of a run goes: its `workspace` edges, the nodes that ran and the code nodes
/// that only read it.
struct WorkEdges<'g> {
    /// Every edge out of a `workspace` port.
    out: Vec<&'g FlowEdge>,
    /// The nodes that ran (not skipped).
    ran: BTreeSet<&'g NodeId>,
    /// Code nodes that write nothing: they hand on what they were handed.
    readers: BTreeSet<&'g NodeId>,
    /// Each loop's exit targets that ran.
    exits: BTreeMap<&'g NodeId, Vec<&'g NodeId>>,
}

impl<'g> WorkEdges<'g> {
    fn of(graph: &'g FlowGraph, nodes: &'g BTreeMap<NodeId, NodeExecutionSnapshot>) -> Self {
        let ran: BTreeSet<&NodeId> = (nodes.iter())
            .filter(|(_, snap)| snap.status != NodeRunStatus::Skipped)
            .map(|(id, _)| id)
            .collect();
        let readers = (graph.nodes.iter())
            .filter(|n| {
                matches!(
                    n.kind,
                    NodeKind::Code {
                        writes_code: false,
                        ..
                    }
                )
            })
            .map(|n| &n.id)
            .collect();
        let mut exits: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::new();
        for edge in &graph.edges {
            if edge.kind == EdgeKind::Forward
                && edge.source_port.as_str() == ports::LOOP_EXIT
                && ran.contains(&edge.target_node)
            {
                exits
                    .entry(&edge.source_node)
                    .or_default()
                    .push(&edge.target_node);
            }
        }
        let out = (graph.edges.iter())
            .filter(|e| e.source_port.as_str() == ports::HARNESS_OUT_WORKSPACE)
            .collect();
        Self {
            out,
            ran,
            readers,
            exits,
        }
    }

    /// Whether the work `edge` hands on is taken in: by a node that ran at its end (within the
    /// round), or by a node that ran after the loop it goes back to.
    fn consumes(&self, edge: &FlowEdge, seen: &mut BTreeSet<&'g NodeId>) -> bool {
        let within = hands_on_within_round(edge)
            && edge.target_node != edge.source_node
            && self.takes(&edge.target_node, seen);
        within
            || (edge.kind == EdgeKind::LoopBack
                && self.exits.get(&edge.target_node).is_some_and(|targets| {
                    (targets.iter()).any(|&t| *t != edge.source_node && self.takes(t, seen))
                }))
    }

    /// Whether `node` takes in the work handed to it: it ran and is no reader, or it is a
    /// reader whose own `workspace` output is taken in.
    fn takes(&self, node: &NodeId, seen: &mut BTreeSet<&'g NodeId>) -> bool {
        let Some(&node) = self.ran.get(node) else {
            return false;
        };
        if !self.readers.contains(node) {
            return true;
        }
        seen.insert(node)
            && (self.out.iter())
                .filter(|e| e.source_node == *node)
                .any(|e| self.consumes(e, seen))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flow_contracts::{
        FlowEdge, FlowId, FlowNode, NodePosition, TokenUsage, default_ports_for_kind,
    };

    use super::*;

    fn test_node(id: &str, kind: NodeKind) -> FlowNode {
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

    /// A node of [`results`]: its id and what it is.
    type Node<'a> = (&'a str, &'a str);
    /// An edge of [`results`]: from, its port, to, whether it goes back to a loop.
    type Edge<'a> = (&'a str, &'a str, &'a str, bool);
    /// A case of the table below: its name, its nodes and edges, the nodes that publish.
    type Case<'a> = (&'a str, &'a [Node<'a>], &'a [Edge<'a>], &'a [&'a str]);

    /// Which nodes publish a result in a small run: `nodes` by id and kind (`agent`, `writer` for
    /// a code node that writes, `reader` for one that writes nothing, `loop`), each leaving the
    /// commit `<id>_1`, joined by `edges` (`from`, its port, `to`, whether it goes back to a
    /// loop). The published node ids.
    fn results(nodes: &[Node<'_>], edges: &[Edge<'_>]) -> Vec<String> {
        let kind = |what: &str| match what {
            "loop" => NodeKind::LoopController {
                policy: flow_contracts::LoopPolicy {
                    max_iterations: std::num::NonZeroU32::MIN,
                    max_duration_ms: None,
                    max_loop_tokens: None,
                    max_run_tokens: None,
                    break_on_quota_warning: false,
                    until_data: Vec::new(),
                    exit_when: None,
                },
            },
            "writer" | "reader" => NodeKind::Code {
                language: flow_contracts::CodeLanguage::Shell,
                script: "true".to_owned(),
                output_kind: flow_contracts::OutputKind::Text,
                writes_code: what == "writer",
                timeout_secs: 60,
                env_names: Vec::new(),
                reviewed: true,
                data_fields: None,
                program: None,
            },
            _ => NodeKind::Harness {
                cli_bin: "mock-cli".to_owned(),
                args_template: vec!["--run".to_owned()],
                prompt_template: "work".to_owned(),
                output_globs: Vec::new(),
                agent_id: None,
                harness_id: None,
                env: None,
                scratch_files: None,
                stdin: None,
                static_vars: None,
            },
        };
        let edge = |(n, &(from, port, to, back)): (usize, &Edge<'_>)| FlowEdge {
            id: format!("e{n}"),
            source_node: NodeId::from(from),
            source_port: PortId::from(port),
            target_node: NodeId::from(to),
            target_port: PortId::from(ports::HARNESS_IN_WORKSPACE),
            kind: if back {
                EdgeKind::LoopBack
            } else {
                EdgeKind::Forward
            },
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        };
        let graph = FlowGraph {
            id: FlowId::from("work"),
            name: "Work".to_owned(),
            description: String::new(),
            nodes: (nodes.iter())
                .map(|&(id, what)| test_node(id, kind(what)))
                .collect(),
            edges: edges.iter().enumerate().map(edge).collect(),
            ui_meta: None,
        };
        let snap = |&(id, _): &Node<'_>| {
            let outputs = BTreeMap::from([(
                PortId::from(ports::HARNESS_OUT_WORKSPACE),
                FlowValue::Workspace(GitSnapshot {
                    repo_root: PathBuf::from("/ws"),
                    commit_sha: format!("{id}_1"),
                    hidden_ref: format!("refs/flows/run/{id}/iter_1"),
                    diff_asset: None,
                    folder_heads: None,
                }),
            )]);
            let snapshot = NodeExecutionSnapshot {
                node_id: NodeId::from(id),
                status: NodeRunStatus::Succeeded,
                iteration: 1,
                token_usage: TokenUsage::default(),
                quota_status: flow_contracts::QuotaStatus::Healthy,
                break_reason: None,
                outputs,
                log_asset: None,
                error: None,
                composed_prompt: None,
            };
            (NodeId::from(id), snapshot)
        };
        let snaps = nodes.iter().map(snap).collect();
        let got = compute_result_branches(&RunId::from("run-work-01"), &graph, &snaps);
        for b in &got {
            assert_eq!(b.commit, format!("{}_1", b.node_id), "{b:?}");
        }
        got.into_iter().map(|b| b.node_id.to_string()).collect()
    }

    /// A code node that writes into the folder is the result of what it was handed (the asset
    /// worker's checkpoint before it travels on in the code node's). One that writes nothing
    /// passes the work through: the writer before it stays the result, unless a node after it
    /// takes the work on.
    #[test]
    fn a_code_node_that_writes_nothing_passes_the_work_through() {
        let ws = ports::HARNESS_OUT_WORKSPACE;
        let exit = ports::LOOP_EXIT;
        let cases: &[Case<'_>] = &[
            (
                "a writer after an agent",
                &[("a", "agent"), ("w", "writer")],
                &[("a", ws, "w", false)],
                &["w"],
            ),
            (
                "a reader after an agent",
                &[("a", "agent"), ("r", "reader")],
                &[("a", ws, "r", false)],
                &["a"],
            ),
            (
                "an agent handing on to a reader and an agent",
                &[("a", "agent"), ("r", "reader"), ("b", "agent")],
                &[("a", ws, "r", false), ("a", ws, "b", false)],
                &["b"],
            ),
            (
                "an agent after a reader",
                &[("a", "agent"), ("r", "reader"), ("b", "agent")],
                &[("a", ws, "r", false), ("r", ws, "b", false)],
                &["b"],
            ),
            (
                "a reader after a loop",
                &[("l", "loop"), ("a", "agent"), ("r", "reader")],
                &[("a", ws, "l", true), ("l", exit, "r", false)],
                &["a"],
            ),
            (
                "an agent after a loop",
                &[("l", "loop"), ("a", "agent"), ("b", "agent")],
                &[("a", ws, "l", true), ("l", exit, "b", false)],
                &["b"],
            ),
            (
                "a reader after a reader",
                &[("a", "agent"), ("r", "reader"), ("s", "reader")],
                &[("a", ws, "r", false), ("r", ws, "s", false)],
                &["a"],
            ),
            (
                "an agent after two readers",
                &[
                    ("a", "agent"),
                    ("r", "reader"),
                    ("s", "reader"),
                    ("b", "agent"),
                ],
                &[
                    ("a", ws, "r", false),
                    ("r", ws, "s", false),
                    ("s", ws, "b", false),
                ],
                &["b"],
            ),
            (
                // The calculator example: tests, a first run, then a loop of the implementer
                // and the run that hands its text back.
                "the calculator",
                &[
                    ("tests", "agent"),
                    ("first", "reader"),
                    ("l", "loop"),
                    ("impl", "agent"),
                    ("run", "reader"),
                ],
                &[
                    ("tests", ws, "first", false),
                    ("first", ws, "impl", false),
                    ("impl", ws, "run", false),
                    ("run", ports::HARNESS_OUT_TEXT, "l", true),
                ],
                &["impl"],
            ),
        ];
        for &(case, nodes, edges, want) in cases {
            assert_eq!(results(nodes, edges), want, "{case}");
        }
    }
}

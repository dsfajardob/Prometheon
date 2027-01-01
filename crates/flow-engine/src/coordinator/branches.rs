use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    EdgeKind, FlowGraph, FlowValue, GitSnapshot, NodeExecutionSnapshot, NodeId, NodeKind,
    NodeRunStatus, PortId, RunId, RunResultBranch, ports,
};

use crate::{executors::RunFolder, validator::hands_on_within_round};

/// Pure computation of the terminal published branches for a succeeded Git run: selects the last
/// snapshot of every agent/harness node, code node that writes into its folder (whatever it
/// outputs: its checkpoint holds the work it was handed, so the work of an asset worker before
/// it travels on) and flow step (the head of its child session's branch) whose `workspace`
/// output no other executed node consumes,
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
/// counts too when an executed node hands it a workspace: it hands on what it was handed, so
/// the work of a writer before it (an agent whose tests it runs) is not lost behind it.
fn unconsumed_workspaces<'a>(
    graph: &FlowGraph,
    nodes: &'a BTreeMap<NodeId, NodeExecutionSnapshot>,
) -> Vec<(&'a NodeId, &'a GitSnapshot)> {
    let is_active_target = |target: &NodeId| -> bool {
        nodes
            .get(target)
            .is_some_and(|snap| snap.status != NodeRunStatus::Skipped)
    };
    let handed_a_workspace = |id: &NodeId| {
        (graph.edges.iter()).any(|e| {
            e.target_node == *id
                && e.source_node != *id
                && e.source_port.as_str() == ports::HARNESS_OUT_WORKSPACE
                && is_active_target(&e.source_node)
        })
    };
    let agent_node_ids: BTreeSet<&NodeId> = graph
        .nodes
        .iter()
        .filter(|n| match &n.kind {
            NodeKind::Agent { .. } | NodeKind::Harness { .. } | NodeKind::SubFlow { .. } => true,
            NodeKind::Code { writes_code, .. } => *writes_code || handed_a_workspace(&n.id),
            NodeKind::Start {}
            | NodeKind::Input { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::End {} => false,
        })
        .map(|n| &n.id)
        .collect();

    // Pre-index active `LOOP_EXIT` targets and consumed workspace sources in `O(E)`.
    let mut active_loop_exit_targets: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::new();
    for edge in &graph.edges {
        if edge.kind == EdgeKind::Forward
            && edge.source_port.as_str() == ports::LOOP_EXIT
            && is_active_target(&edge.target_node)
        {
            active_loop_exit_targets
                .entry(&edge.source_node)
                .or_default()
                .push(&edge.target_node);
        }
    }

    let mut consumed_sources: BTreeSet<&NodeId> = BTreeSet::new();
    for edge in &graph.edges {
        if edge.source_port.as_str() != ports::HARNESS_OUT_WORKSPACE {
            continue;
        }
        if hands_on_within_round(edge)
            && edge.target_node != edge.source_node
            && is_active_target(&edge.target_node)
        {
            consumed_sources.insert(&edge.source_node);
        }
        if edge.kind == EdgeKind::LoopBack
            && active_loop_exit_targets
                .get(&edge.target_node)
                .is_some_and(|targets| targets.iter().any(|&target| target != &edge.source_node))
        {
            consumed_sources.insert(&edge.source_node);
        }
    }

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

    /// An asset worker's checkpoint that a code node writing into the folder takes in (with a
    /// text output, as the SVG-to-PNG step) travels on in the code node's: it is never lost. A
    /// code node that writes nothing (tests run on an agent's work) hands on the snapshot it was
    /// handed; one handed no workspace publishes nothing.
    #[test]
    fn a_code_node_of_any_output_carries_the_work_it_was_handed() {
        for (writes_code, handed, want) in [
            (true, true, Some(("render", "render_1"))),
            (false, true, Some(("render", "maker_1"))),
            (false, false, Some(("maker", "maker_1"))),
        ] {
            let got = code_after_a_maker(writes_code, handed);
            let want = want.map(|(node, commit)| RunResultBranch {
                node_id: NodeId::from(node),
                branch: "prometheon/run-run-asse".to_owned(),
                commit: commit.to_owned(),
                folder_id: None,
            });
            assert_eq!(
                got,
                Vec::from_iter(want),
                "writes {writes_code}, handed {handed}"
            );
        }
    }

    /// The result branches of a run where `maker` (commit `maker_1`) may hand its workspace to
    /// the code node `render`, which leaves `render_1` when it writes and hands on what it was
    /// handed when it does not.
    fn code_after_a_maker(writes_code: bool, handed: bool) -> Vec<RunResultBranch> {
        let maker = test_node(
            "maker",
            NodeKind::Harness {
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
        );
        let render = test_node(
            "render",
            NodeKind::Code {
                language: flow_contracts::CodeLanguage::Shell,
                script: "true".to_owned(),
                output_kind: flow_contracts::OutputKind::Text,
                writes_code,
                timeout_secs: 60,
                env_names: Vec::new(),
                reviewed: true,
                data_fields: None,
                program: None,
            },
        );
        let ws = ports::HARNESS_OUT_WORKSPACE;
        let graph = FlowGraph {
            id: FlowId::from("assets"),
            name: "Assets".to_owned(),
            description: String::new(),
            nodes: vec![maker, render],
            edges: Vec::from_iter(handed.then(|| FlowEdge {
                id: "e_ws".to_owned(),
                source_node: NodeId::from("maker"),
                source_port: PortId::from(ws),
                target_node: NodeId::from("render"),
                target_port: PortId::from(ports::HARNESS_IN_WORKSPACE),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            })),
            ui_meta: None,
        };
        let snap = |id: &str, commit: &str| {
            let outputs = BTreeMap::from([(
                PortId::from(ws),
                FlowValue::Workspace(GitSnapshot {
                    repo_root: PathBuf::from("/ws"),
                    commit_sha: commit.to_owned(),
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
        let render_left = if writes_code || !handed {
            "render_1"
        } else {
            "maker_1"
        };
        let nodes = BTreeMap::from([snap("maker", "maker_1"), snap("render", render_left)]);
        compute_result_branches(&RunId::from("run-assets-01"), &graph, &nodes)
    }
}

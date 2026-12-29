//! Pure functional core for session step output evaluation, graph handoff promotion,
//! verdict prose normalization, and step output selection (zero Tokio/SQLite/I/O).

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentId, AssetHandle, AssetKind, Blake3Hash, EdgeKind, FLOW_INPUT_SOURCE, FlowGraph, FlowNode,
    FlowTurnDef, FlowValue, NodeExecutionSnapshot, NodeId, NodeKind, OutputContract, OutputKind,
    PortDataType, PortId, RunDetailsResponse, StepId, TokenUsage,
};
use flow_engine::session_engine::{
    custom_turns::{missing_fields, step_input},
    slice_compiler::EntryInputs,
};

use crate::trial_runs::step_value;

use super::MAX_REASON_CHARS;

/// The start of a long reason (Git's own words can run long), which the turn keeps; the run
/// keeps all of it.
pub(super) fn clip_reason(text: String) -> String {
    match text.char_indices().nth(MAX_REASON_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

pub(super) fn add_tokens(total: &mut TokenUsage, used: TokenUsage) {
    total.input_tokens = total.input_tokens.saturating_add(used.input_tokens);
    total.output_tokens = total.output_tokens.saturating_add(used.output_tokens);
}

pub(super) fn asset_kind(mime: &str) -> AssetKind {
    match mime.split('/').next() {
        Some("text") => AssetKind::Text,
        Some("image") => AssetKind::Image,
        Some("video") => AssetKind::Video,
        _ => AssetKind::Binary,
    }
}

/// A send back's note followed by the open comments' brief, either alone when the other is empty.
pub(super) fn with_comments(note: String, brief: String) -> String {
    match (note.trim().is_empty(), brief.is_empty()) {
        (_, true) => note,
        (true, false) => brief,
        (false, false) => format!("{}\n\n{brief}", note.trim()),
    }
}

/// The fields `step` asks for of what the session was asked (`asked`) that it does not have.
pub(super) fn asked_missing(step: &FlowTurnDef, asked: String) -> Vec<String> {
    missing_fields(step_input(step, FLOW_INPUT_SOURCE), &FlowValue::Text(asked))
}

/// One line per value a step asked fields of and did not get them all from: the field names
/// only, never a value. `asked` are those of what the session was asked; `handed` are by the
/// node and port that handed the value on (labelled by `graph`'s node).
pub(super) fn missing_lines(
    graph: &FlowGraph,
    asked: Vec<String>,
    handed: &BTreeMap<(NodeId, PortId), Vec<String>>,
) -> Vec<String> {
    let mut by_source: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if !asked.is_empty() {
        by_source.insert("what you asked for".to_owned(), asked);
    }
    for ((node, _), fields) in handed {
        let found = graph.nodes.iter().find(|n| &n.id == node);
        let label = found.map_or(node.as_str(), |n| n.label.as_str());
        let names = by_source
            .entry(format!("the output of '{label}'"))
            .or_default();
        names.extend(fields.iter().cloned());
    }
    (by_source.into_iter())
        .map(|(source, fields)| {
            let mut names: Vec<&str> = Vec::new();
            for name in fields.iter().map(|f| f.trim()) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            format!(
                "Not found in {source}: {}. The step goes on without them",
                names.join(", ")
            )
        })
        .collect()
}

pub(super) fn node_output_kind(
    node: &FlowNode,
    step_id: &StepId,
    agents: &BTreeMap<AgentId, OutputContract>,
) -> Option<OutputKind> {
    if let Some(kind) = node
        .ui_meta
        .as_ref()
        .and_then(|m| m.turn_tasks.as_deref())
        .and_then(|tasks| tasks.iter().find(|t| &t.turn_id == step_id))
        .and_then(|t| t.output_kind)
    {
        return Some(kind);
    }
    match &node.kind {
        NodeKind::Code { output_kind, .. } | NodeKind::SubFlow { output_kind, .. } => {
            Some(*output_kind)
        }
        NodeKind::Agent {
            agent_id,
            required_output,
            ..
        } => required_output
            .filter(|k| *k != OutputKind::Any)
            .or_else(|| {
                agent_id
                    .as_ref()
                    .and_then(|id| agents.get(id))
                    .map(OutputContract::kind)
            })
            .or(*required_output),
        NodeKind::Harness { agent_id, .. } => agent_id
            .as_ref()
            .and_then(|id| agents.get(id))
            .map(OutputContract::kind),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. } => None,
    }
}

/// Whether `node` is switched off in the flow graph itself (`ui_meta.enabled`,
/// `ui_meta.override_patch.enabled`, or `NodeKind::Agent` overrides).
#[must_use]
pub fn node_is_disabled(node: &FlowNode) -> bool {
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

pub(super) fn step_needs_agent_contracts(graph: &FlowGraph, step: Option<&FlowTurnDef>) -> bool {
    let Some(step) = step.filter(|s| s.output_kind.is_some()) else {
        return false;
    };
    let off = |n: &FlowNode| node_is_disabled(n) || step.check_by.as_ref() == Some(&n.id);
    flow_engine::custom_turns::step_last_nodes(graph, &step.id, &off).len() > 1
}

pub(super) fn ordered_step_last_nodes<'a>(
    graph: &'a FlowGraph,
    step: &FlowTurnDef,
    agents: &BTreeMap<AgentId, OutputContract>,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> Vec<&'a FlowNode> {
    let off =
        |n: &FlowNode| disabled(n) || node_is_disabled(n) || step.check_by.as_ref() == Some(&n.id);
    let last = flow_engine::custom_turns::step_last_nodes(graph, &step.id, &off);
    let Some(wanted) = step.output_kind else {
        return last;
    };
    let (mut matched, mut rest): (Vec<_>, Vec<_>) = last
        .into_iter()
        .partition(|n| node_output_kind(n, &step.id, agents) == Some(wanted));
    matched.append(&mut rest);
    matched
}

/// The node of `graph` that gives `step`'s value: one of [`flow_engine::custom_turns::step_last_nodes`]
/// (never a loop controller, a router, `step.check_by`, or a node `disabled` marks off); with
/// several last nodes, the first by `graph.nodes` order whose output kind matches
/// `step.output_kind`, else the first of them.
#[must_use]
pub fn step_value_node<'a>(
    graph: &'a FlowGraph,
    step: &FlowTurnDef,
    agents: &BTreeMap<AgentId, OutputContract>,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> Option<&'a FlowNode> {
    ordered_step_last_nodes(graph, step, agents, disabled)
        .into_iter()
        .next()
}

pub(super) fn pick_step_output_snapshot<'a>(
    graph: &FlowGraph,
    step: &FlowTurnDef,
    agents: &BTreeMap<AgentId, OutputContract>,
    details: &'a RunDetailsResponse,
) -> Option<&'a NodeExecutionSnapshot> {
    let candidates = ordered_step_last_nodes(graph, step, agents, &node_is_disabled);
    let has_output = |s: &&NodeExecutionSnapshot| {
        !s.outputs.is_empty() && !s.outputs.values().all(FlowValue::is_skip)
    };
    candidates
        .iter()
        .find_map(|n| {
            details
                .nodes
                .iter()
                .find(|s| s.node_id == n.id && has_output(s))
        })
        .or_else(|| {
            candidates.iter().find_map(|n| {
                details
                    .nodes
                    .iter()
                    .find(|s| s.node_id == n.id && !s.outputs.is_empty())
            })
        })
}

/// `files` without the one `value` holds and without repeats (by bytes), in their order, each
/// name masked (MASKING).
pub(super) fn files_not_in(value: Option<&FlowValue>, files: Vec<AssetHandle>) -> Vec<AssetHandle> {
    let mut seen: BTreeSet<Blake3Hash> = BTreeSet::new();
    if let Some(FlowValue::Asset(held)) = value {
        seen.insert(held.hash.clone());
    }
    (files.into_iter())
        .filter(|f| seen.insert(f.hash.clone()))
        .map(|mut f| {
            f.filename = flow_engine::mask_secrets(&f.filename).into_owned();
            f
        })
        .collect()
}

pub(super) fn keep_outputs(
    entry: &mut EntryInputs,
    graph: &FlowGraph,
    step: Option<&FlowTurnDef>,
    agents: &BTreeMap<AgentId, OutputContract>,
    details: &RunDetailsResponse,
) {
    let Some(step) = step else {
        for node in &details.nodes {
            for (port, value) in &node.outputs {
                entry.insert((node.node_id.clone(), port.clone()), value.clone());
            }
        }
        return;
    };
    let kind = step.output_kind.unwrap_or(OutputKind::Any);
    let off = |n: &FlowNode| node_is_disabled(n) || step.check_by.as_ref() == Some(&n.id);
    let last_ids: BTreeSet<&NodeId> =
        flow_engine::custom_turns::step_last_nodes(graph, &step.id, &off)
            .into_iter()
            .map(|n| &n.id)
            .collect();
    let winner = pick_step_output_snapshot(graph, step, agents, details);
    let winner_id = winner.map(|n| &n.node_id);
    let step_val = winner.and_then(|n| step_value(kind, &n.outputs));
    let routers_in_step: BTreeSet<&NodeId> = (graph.nodes.iter())
        .filter(|n| {
            matches!(n.kind, NodeKind::Router { .. })
                && n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id)
        })
        .map(|n| &n.id)
        .collect();
    for node in &details.nodes {
        if last_ids.contains(&node.node_id) && Some(&node.node_id) != winner_id {
            entry.retain(|(id, _), v| id != &node.node_id || matches!(v, FlowValue::Workspace(_)));
            for (port, value) in &node.outputs {
                if matches!(value, FlowValue::Workspace(_)) {
                    entry.insert((node.node_id.clone(), port.clone()), value.clone());
                }
            }
            continue;
        }
        for (port, value) in &node.outputs {
            let stored = if routers_in_step.contains(&node.node_id)
                && !value.is_skip()
                && !matches!(value, FlowValue::Workspace(_))
            {
                step_val.as_ref().unwrap_or(value).clone()
            } else {
                value.clone()
            };
            entry.insert((node.node_id.clone(), port.clone()), stored);
        }
        if Some(&node.node_id) == winner_id
            && let Some(val) = &step_val
        {
            entry.insert(
                (
                    node.node_id.clone(),
                    PortId::from(flow_contracts::ports::HARNESS_OUT_RESULT),
                ),
                val.clone(),
            );
        }
    }
}

/// Routes cross-step text/JSON stand-in handoffs targeting an agent's `feedback` port onto its
/// `prompt` port when nothing else feeds `prompt` and no loop feeds `feedback`, so flows wiring
/// `result -> feedback` or `text -> feedback` across steps deliver the step value to the prompt.
pub(super) fn promote_feedback_handoffs(graph: &mut FlowGraph) {
    let prompt = PortId::from(flow_contracts::ports::HARNESS_IN_PROMPT);
    let feedback = PortId::from(flow_contracts::ports::HARNESS_IN_FEEDBACK);
    let (promoted_idx, promoted_src, shared_src) = {
        let start_ids: BTreeSet<&NodeId> = (graph.nodes.iter())
            .filter(|n| matches!(n.kind, NodeKind::Start {}))
            .map(|n| &n.id)
            .collect();
        let loop_ids: BTreeSet<&NodeId> = (graph.nodes.iter())
            .filter(|n| matches!(n.kind, NodeKind::LoopController { .. }))
            .map(|n| &n.id)
            .collect();
        let stand_in_texts: BTreeMap<&NodeId, String> = (graph.nodes.iter())
            .filter(|n| n.ui_meta.is_none())
            .filter_map(|n| match &n.kind {
                NodeKind::Input {
                    value: FlowValue::Text(s),
                } => Some((&n.id, s.clone())),
                NodeKind::Input {
                    value: FlowValue::Json(v),
                } => Some((&n.id, v.to_string())),
                NodeKind::Input { .. }
                | NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Agent { .. }
                | NodeKind::Code { .. }
                | NodeKind::Harness { .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. }
                | NodeKind::SubFlow { .. } => None,
            })
            .collect();
        if stand_in_texts.is_empty() {
            return;
        }
        let eligible: BTreeSet<&NodeId> = (graph.nodes.iter())
            .filter(|n| matches!(n.kind, NodeKind::Agent { .. }))
            .filter(|n| {
                let has_prompt_in = (graph.edges.iter()).any(|e| {
                    e.kind == EdgeKind::Forward
                        && e.target_node == n.id
                        && e.target_port == prompt
                        && !start_ids.contains(&e.source_node)
                });
                let has_loop_fb = (graph.edges.iter()).any(|e| {
                    e.target_node == n.id
                        && e.target_port == feedback
                        && loop_ids.contains(&e.source_node)
                });
                !has_prompt_in && !has_loop_fb
            })
            .map(|n| &n.id)
            .collect();
        if eligible.is_empty() {
            return;
        }
        let mut promoted_idx = BTreeSet::new();
        let mut promoted_ids = BTreeSet::new();
        for (idx, edge) in graph.edges.iter().enumerate() {
            if edge.kind == EdgeKind::Forward
                && edge.target_port == feedback
                && eligible.contains(&edge.target_node)
                && stand_in_texts.contains_key(&edge.source_node)
            {
                promoted_idx.insert(idx);
                promoted_ids.insert(&edge.source_node);
            }
        }
        let shared_src: BTreeSet<NodeId> = (graph.edges.iter().enumerate())
            .filter(|(idx, e)| !promoted_idx.contains(idx) && promoted_ids.contains(&e.source_node))
            .map(|(_, e)| e.source_node.clone())
            .collect();
        let promoted_src: Vec<(NodeId, String)> = promoted_ids
            .into_iter()
            .filter_map(|id| Some((id.clone(), stand_in_texts.get(id)?.clone())))
            .collect();
        (promoted_idx, promoted_src, shared_src)
    };
    for (src_id, text) in promoted_src {
        if shared_src.contains(&src_id) {
            if let Some(orig) = graph.nodes.iter().find(|n| n.id == src_id).cloned() {
                let mut copy = orig;
                copy.id = NodeId::from(format!("{src_id}__prompt"));
                copy.kind = NodeKind::Input {
                    value: FlowValue::Text(text),
                };
                for port in &mut copy.outputs {
                    port.data_type = PortDataType::Text;
                }
                graph.nodes.push(copy);
            }
        } else if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == src_id) {
            node.kind = NodeKind::Input {
                value: FlowValue::Text(text),
            };
            for port in &mut node.outputs {
                port.data_type = PortDataType::Text;
            }
        }
    }
    for idx in promoted_idx {
        if let Some(edge) = graph.edges.get_mut(idx) {
            if shared_src.contains(&edge.source_node) {
                edge.source_node = NodeId::from(format!("{}__prompt", edge.source_node));
            }
            edge.target_port.clone_from(&prompt);
        }
    }
}

/// The plain finding carried by a rejecting verdict output, with a leading `rejected`
/// marker stripped when prose follows it.
pub(super) fn verdict_finding(value: Option<&FlowValue>) -> Option<String> {
    verdict_note(value, false)
}

/// The plain prose carried by a verdict output, stripping a leading `approved` or `rejected`
/// marker when prose follows it. For an approval with no prose, returns `None`.
pub(crate) fn verdict_note(value: Option<&FlowValue>, approved: bool) -> Option<String> {
    let raw = match value? {
        FlowValue::Text(text) => text.trim().to_owned(),
        FlowValue::Json(json) => {
            if let Some(s) = json
                .get("summary")
                .or_else(|| json.get("reason"))
                .or_else(|| json.get("finding"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                s.to_owned()
            } else if approved {
                return None;
            } else {
                json.to_string()
            }
        }
        FlowValue::Asset(_) | FlowValue::Skip | FlowValue::Workspace(_) => return None,
    };
    if raw.is_empty() {
        return None;
    }
    let stripped = if approved {
        raw.strip_prefix("approved")
            .or_else(|| raw.strip_prefix("Approved"))
            .or_else(|| raw.strip_prefix("APPROVED"))
    } else {
        raw.strip_prefix("rejected")
            .or_else(|| raw.strip_prefix("Rejected"))
            .or_else(|| raw.strip_prefix("REJECTED"))
    }
    .map(|rest| {
        rest.trim_start_matches([':', '-', '.', ' ', '\t', '\r', '\n'])
            .trim()
    });
    let body = match stripped {
        Some(rest) if !rest.is_empty() => rest,
        Some(_) if approved => return None,
        Some(_) | None => raw.as_str(),
    };
    Some(clip_reason(body.to_owned()))
}

/// The plainest contract of a step's declared output kind (`OutputKind::Text` is `text`).
pub(crate) fn contract_for(kind: OutputKind) -> OutputContract {
    let tag = format!("{kind:?}").to_lowercase();
    let plain = serde_json::json!({"kind": tag, "expected_files": [], "accepted_mimes": []});
    serde_json::from_value(plain).unwrap_or(OutputContract::Any)
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AgentOverride, FlowEdge, FlowId, FlowNodeUiMeta, NodePosition, OutputCheckContext,
        OutputEvidence, PortSpec,
    };
    use flow_engine::output_check_for;

    use super::*;

    fn file(bytes: &str, filename: &str) -> AssetHandle {
        AssetHandle {
            hash: Blake3Hash::new(blake3::hash(bytes.as_bytes()).to_hex().to_string()),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 1,
            filename: filename.to_owned(),
            producer_node: NodeId::from("agent-code"),
        }
    }

    fn agent_node(id: &str, step_id: &str, required_output: Option<OutputKind>) -> FlowNode {
        let kind = NodeKind::Agent {
            agent_id: Some(AgentId::from(format!("agt_{id}"))),
            output_globs: Vec::new(),
            required_output,
            overrides: None,
        };
        let (inputs, outputs) = flow_contracts::default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: format!("Node {id}"),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: Some(FlowNodeUiMeta {
                turn_id: Some(StepId::from(step_id)),
                ..FlowNodeUiMeta::default()
            }),
        }
    }

    fn simple_step(id: &str, output_kind: Option<OutputKind>) -> FlowTurnDef {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "order_index": 0,
            "title": id,
            "description": "",
            "output_kind": output_kind
        }))
        .unwrap_or_else(|err| panic!("sample FlowTurnDef JSON must deserialize: {err}"))
    }

    #[test]
    fn the_files_a_collector_kept_pass_an_asset_steps_check_each_once_and_masked() {
        let check = output_check_for(OutputKind::Asset);
        let checked = |value: Option<FlowValue>, assets| {
            let evidence = OutputEvidence {
                assets,
                ..OutputEvidence::default()
            };
            let contract = contract_for(OutputKind::Asset);
            (check.check(&OutputCheckContext {
                contract,
                value,
                evidence,
            }))
            .findings
        };
        assert!(!checked(None, Vec::new()).is_empty(), "no file, no pass");
        let key = format!("{}{}", "sk-", "a1".repeat(12));
        let hero = file("hero", "hero.png");
        let kept = vec![hero.clone(), file("tiles", &key), hero.clone()];
        let value = Some(FlowValue::Asset(hero));
        let more = files_not_in(value.as_ref(), kept);
        assert_eq!(more.len(), 1);
        assert!(more.iter().all(|f| !f.filename.contains(&key)), "{more:?}");
        assert!(checked(None, more.clone()).is_empty());
        assert!(checked(value, more).is_empty());
    }

    #[test]
    fn clip_reason_preserves_short_text_and_clips_multibyte_boundaries() {
        assert_eq!(clip_reason("short".to_owned()), "short");
        let exact = "a".repeat(MAX_REASON_CHARS);
        assert_eq!(clip_reason(exact.clone()), exact);
        let long = "é".repeat(MAX_REASON_CHARS + 5);
        let clipped = clip_reason(long);
        assert_eq!(clipped.chars().count(), MAX_REASON_CHARS + 1);
        assert!(clipped.ends_with('…'));
    }

    #[test]
    fn asset_kind_and_with_comments_and_add_tokens_behave_deterministically() {
        assert_eq!(asset_kind("text/markdown"), AssetKind::Text);
        assert_eq!(asset_kind("image/webp"), AssetKind::Image);
        assert_eq!(asset_kind("video/mp4"), AssetKind::Video);
        assert_eq!(asset_kind("application/octet-stream"), AssetKind::Binary);

        assert_eq!(with_comments("fix it".to_owned(), String::new()), "fix it");
        assert_eq!(
            with_comments("   ".to_owned(), "comments".to_owned()),
            "comments"
        );
        assert_eq!(
            with_comments("  fix it  ".to_owned(), "comments".to_owned()),
            "fix it\n\ncomments"
        );

        let mut total = TokenUsage {
            input_tokens: u64::MAX - 2,
            output_tokens: 10,
        };
        add_tokens(
            &mut total,
            TokenUsage {
                input_tokens: 5,
                output_tokens: 7,
            },
        );
        assert_eq!(total.input_tokens, u64::MAX);
        assert_eq!(total.output_tokens, 17);
    }

    #[test]
    fn verdict_note_strips_markers_and_extracts_json_fields() {
        assert_eq!(
            verdict_note(Some(&FlowValue::Text("Approved".to_owned())), true),
            None
        );
        assert_eq!(
            verdict_note(
                Some(&FlowValue::Text("Approved: looks sharp".to_owned())),
                true
            ),
            Some("looks sharp".to_owned())
        );
        assert_eq!(
            verdict_finding(Some(&FlowValue::Text(
                "REJECTED - missing tests".to_owned()
            ))),
            Some("missing tests".to_owned())
        );
        assert_eq!(
            verdict_finding(Some(&FlowValue::Text("rejected".to_owned()))),
            Some("rejected".to_owned())
        );
        assert_eq!(
            verdict_note(
                Some(&FlowValue::Json(serde_json::json!({"summary": "clean"}))),
                true
            ),
            Some("clean".to_owned())
        );
        assert_eq!(
            verdict_note(
                Some(&FlowValue::Json(serde_json::json!({"ok": true}))),
                true
            ),
            None
        );
        assert_eq!(
            verdict_finding(Some(&FlowValue::Json(
                serde_json::json!({"finding": "broken edge"})
            ))),
            Some("broken edge".to_owned())
        );
        assert_eq!(verdict_note(Some(&FlowValue::Skip), false), None);
    }

    #[test]
    fn node_is_disabled_respects_ui_meta_override_patch_and_agent_overrides() {
        let mut node = agent_node("a", "step-1", Some(OutputKind::Text));
        assert!(!node_is_disabled(&node));

        if let Some(m) = node.ui_meta.as_mut() {
            m.enabled = Some(false);
        }
        assert!(node_is_disabled(&node));

        if let Some(m) = node.ui_meta.as_mut() {
            m.enabled = Some(true);
            m.override_patch = Some(AgentOverride {
                enabled: Some(false),
                ..AgentOverride::default()
            });
        }
        assert!(node_is_disabled(&node));

        if let Some(m) = node.ui_meta.as_mut() {
            m.override_patch = None;
        }
        if let NodeKind::Agent { overrides, .. } = &mut node.kind {
            *overrides = Some(AgentOverride {
                enabled: Some(false),
                ..AgentOverride::default()
            });
        }
        assert!(node_is_disabled(&node));
    }

    #[test]
    fn step_value_node_prefers_matching_output_kind_and_skips_checker_and_disabled() {
        let text_node = agent_node("writer", "step-1", Some(OutputKind::Text));
        let code_node = agent_node("coder", "step-1", Some(OutputKind::Code));
        let mut disabled_code = agent_node("disabled-coder", "step-1", Some(OutputKind::Code));
        if let Some(m) = disabled_code.ui_meta.as_mut() {
            m.enabled = Some(false);
        }
        let checker = agent_node("checker", "step-1", Some(OutputKind::Code));

        let graph = FlowGraph {
            id: FlowId::from("flw_test"),
            name: "test".to_owned(),
            description: String::new(),
            nodes: vec![disabled_code, text_node, checker, code_node],
            edges: Vec::new(),
            ui_meta: None,
        };
        let mut step = simple_step("step-1", Some(OutputKind::Code));
        step.check_by = Some(NodeId::from("checker"));

        let chosen = step_value_node(&graph, &step, &BTreeMap::new(), &|_| false);
        assert_eq!(chosen.map(|n| n.id.as_str()), Some("coder"));
        assert!(step_needs_agent_contracts(&graph, Some(&step)));
    }

    #[test]
    fn promote_feedback_handoffs_rewires_sole_and_forks_shared_stand_in_inputs() {
        let make_stand_in = |id: &str, text: &str| FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind: NodeKind::Input {
                value: FlowValue::Json(serde_json::json!({"msg": text})),
            },
            inputs: Vec::new(),
            outputs: vec![PortSpec {
                id: PortId::from("value"),
                label: "Value".to_owned(),
                data_type: PortDataType::Json,
                required: false,
                is_loop_feedback: false,
            }],
            ui_meta: None,
        };
        let edge = |id: &str, src: &str, dst: &str, port: &str| FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(src),
            source_port: PortId::from("value"),
            target_node: NodeId::from(dst),
            target_port: PortId::from(port),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        };
        let mut graph = FlowGraph {
            id: FlowId::from("flw_promote"),
            name: "promote".to_owned(),
            description: String::new(),
            nodes: vec![
                make_stand_in("in_sole", "sole"),
                make_stand_in("in_shared", "shared"),
                agent_node("a1", "s1", Some(OutputKind::Text)),
                agent_node("a2", "s1", Some(OutputKind::Text)),
                agent_node("a3", "s1", Some(OutputKind::Text)),
            ],
            edges: vec![
                edge(
                    "e1",
                    "in_sole",
                    "a1",
                    flow_contracts::ports::HARNESS_IN_FEEDBACK,
                ),
                edge(
                    "e2",
                    "in_shared",
                    "a2",
                    flow_contracts::ports::HARNESS_IN_FEEDBACK,
                ),
                edge(
                    "e3",
                    "in_shared",
                    "a3",
                    flow_contracts::ports::HARNESS_IN_PROMPT,
                ),
            ],
            ui_meta: None,
        };

        promote_feedback_handoffs(&mut graph);

        assert_eq!(
            graph.edges[0].target_port,
            PortId::from(flow_contracts::ports::HARNESS_IN_PROMPT)
        );
        assert_eq!(graph.edges[0].source_node, NodeId::from("in_sole"));
        assert_eq!(
            graph.edges[1].target_port,
            PortId::from(flow_contracts::ports::HARNESS_IN_PROMPT)
        );
        assert_eq!(
            graph.edges[1].source_node,
            NodeId::from("in_shared__prompt")
        );
        assert_eq!(graph.edges[2].source_node, NodeId::from("in_shared"));
        assert!(
            graph
                .nodes
                .iter()
                .any(|n| n.id == NodeId::from("in_shared__prompt")
                    && matches!(
                        n.kind,
                        NodeKind::Input {
                            value: FlowValue::Text(_)
                        }
                    ))
        );
    }

    #[test]
    fn missing_lines_deduplicates_field_names_and_labels_sources() {
        let graph = FlowGraph {
            id: FlowId::from("flw_missing"),
            name: "missing".to_owned(),
            description: String::new(),
            nodes: vec![agent_node("n1", "s1", None)],
            edges: Vec::new(),
            ui_meta: None,
        };
        let mut handed = BTreeMap::new();
        handed.insert(
            (NodeId::from("n1"), PortId::from("result")),
            vec![" alpha ".to_owned(), "alpha".to_owned(), "beta".to_owned()],
        );
        let lines = missing_lines(&graph, vec!["goal".to_owned()], &handed);
        assert_eq!(
            lines,
            vec![
                "Not found in the output of 'Node n1': alpha, beta. The step goes on without them",
                "Not found in what you asked for: goal. The step goes on without them",
            ]
        );
    }

    #[test]
    fn contract_for_maps_output_kinds() {
        assert!(matches!(
            contract_for(OutputKind::Text),
            OutputContract::Text { .. }
        ));
        assert!(matches!(
            contract_for(OutputKind::Code),
            OutputContract::Code { .. }
        ));
        assert!(matches!(
            contract_for(OutputKind::Verdict),
            OutputContract::Verdict
        ));
        assert!(matches!(contract_for(OutputKind::Any), OutputContract::Any));
    }
}

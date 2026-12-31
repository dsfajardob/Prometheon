//! A step's conversation (`FlowTurnDef::conversation_turns`): its agents joined by talk lines
//! take turns, each turn one agent run that hears the turn before it. Pure: the slice compiler
//! unrolls the turns into the step's run ([`unroll`]), the agent's prompt gets its turn's note
//! ([`turn_note`]) and the run's snapshots hand each speaker its latest turn ([`fold_turns`]).
//!
//! Turn `t` is spoken by speaker `(t - 1) mod k` (talk-line order). Turns `1..=k` are the
//! speakers' own nodes; each later turn is a copy of its speaker's node ([`turn_node_id`]).
//! Turn `t` takes turn `t - 1`'s words on its [`SAID_PORT`] and starts from its workspace, so the
//! work stays one line. An answer that [`agrees`] ends the conversation: the next copies are
//! skipped. A step with fewer than two turns, fewer than two speakers, a loop or cards runs as
//! it always did.

use std::collections::BTreeMap;

use flow_contracts::{
    EdgeInteraction, EdgeKind, FlowEdge, FlowGraph, FlowNode, FlowTurnDef, FlowValue,
    NodeExecutionSnapshot, NodeId, NodeKind, NodeRunStatus, PortDataType, PortId, PortSpec,
    StepMode, ports,
};

use crate::{consultations::resolve_talk_line, disabled_effects::is_disabled};

/// The input port a conversation turn hears the turn before it on.
pub const SAID_PORT: &str = "said";
/// The word an agent writes when it agrees and has nothing to add.
pub const AGREED: &str = "AGREED";
/// The condition on the words handed to a copy: they are handed only while nobody agreed.
pub const GOES_ON_WHEN: &str = "not (output contains 'AGREED')";
const TURN_MARK: &str = "__turn";

/// Whether `answer` ends the conversation: it holds [`AGREED`]. The same rule as
/// [`GOES_ON_WHEN`].
#[must_use]
pub fn agrees(answer: &str) -> bool {
    answer.contains(AGREED)
}

/// One turn of a step's conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationTurn {
    /// From 1.
    pub number: u32,
    /// The agent node that speaks.
    pub speaker: NodeId,
    /// The node that runs the turn: the speaker's own, or its copy.
    pub node: NodeId,
}

/// The node that runs turn `number` of `speaker` when it is a copy.
#[must_use]
pub fn turn_node_id(speaker: &NodeId, number: u32) -> NodeId {
    NodeId::from(format!("{speaker}{TURN_MARK}{number}"))
}

/// The speaker and turn of a copy's node id ([`turn_node_id`]); `None` for any other node.
#[must_use]
pub fn copy_of(node: &NodeId) -> Option<(NodeId, u32)> {
    let (speaker, number) = node.as_str().rsplit_once(TURN_MARK)?;
    let number = number.parse::<u32>().ok().filter(|n| *n > 1)?;
    (!speaker.is_empty()).then(|| (NodeId::from(speaker), number))
}

fn is_agent(node: &FlowNode) -> bool {
    matches!(node.kind, NodeKind::Agent { .. } | NodeKind::Harness { .. })
}

fn in_step(node: &FlowNode, step: &FlowTurnDef) -> bool {
    node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id)
}

/// The step's speakers: its enabled agents that a talk line usable in the step joins, in the
/// order the lines name them (from, then to). Empty when fewer than two.
#[must_use]
pub fn speakers(graph: &FlowGraph, step: &FlowTurnDef) -> Vec<NodeId> {
    let agent = |id: &NodeId| {
        (graph.nodes.iter())
            .any(|n| &n.id == id && is_agent(n) && in_step(n, step) && !is_disabled(n))
    };
    let lines = graph
        .ui_meta
        .iter()
        .flat_map(|m| m.talk_lines.iter().flatten());
    let mut out: Vec<NodeId> = Vec::new();
    for line in lines {
        let usable = resolve_talk_line(line, Some(step), &line.from_node).is_some()
            || resolve_talk_line(line, Some(step), &line.to_node).is_some();
        if !usable || !agent(&line.from_node) || !agent(&line.to_node) {
            continue;
        }
        for id in [&line.from_node, &line.to_node] {
            if !out.contains(id) {
                out.push(id.clone());
            }
        }
    }
    if out.len() < 2 { Vec::new() } else { out }
}

/// The turns of `step` among `speakers`: none when the step asks fewer than two turns or has
/// fewer than two speakers.
#[must_use]
pub fn turns(step: &FlowTurnDef, speakers: &[NodeId]) -> Vec<ConversationTurn> {
    let n = step.conversation_turns.unwrap_or(0);
    if n < 2 || speakers.len() < 2 {
        return Vec::new();
    }
    let k = speakers.len();
    (1..=n)
        .filter_map(|number| {
            let at = usize::try_from(number - 1).ok()? % k;
            let speaker = speakers.get(at)?.clone();
            let own = usize::try_from(number).is_ok_and(|t| t <= k);
            let node = if own {
                speaker.clone()
            } else {
                turn_node_id(&speaker, number)
            };
            Some(ConversationTurn {
                number,
                speaker,
                node,
            })
        })
        .collect()
}

/// Whether the step's run takes its conversation: a step that runs once, with no loop.
fn takes_conversation(graph: &FlowGraph, step: &FlowTurnDef) -> bool {
    step.step_mode.unwrap_or_default() == StepMode::Standard
        && !(graph.nodes.iter()).any(|n| matches!(n.kind, NodeKind::LoopController { .. }))
}

fn said_port() -> PortSpec {
    PortSpec {
        id: PortId::from(SAID_PORT),
        label: "Said".to_owned(),
        data_type: PortDataType::Text,
        required: false,
        is_loop_feedback: false,
    }
}

fn edge(id: String, from: (&NodeId, &str), to: (&NodeId, &str), when: Option<&str>) -> FlowEdge {
    FlowEdge {
        id,
        source_node: from.0.clone(),
        source_port: PortId::from(from.1),
        target_node: to.0.clone(),
        target_port: PortId::from(to.1),
        kind: EdgeKind::Forward,
        interaction: Some(EdgeInteraction::OutputHandoff),
        when: when.map(str::to_owned),
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

/// Unrolls `step`'s conversation into its run's `slice`. Leaves the slice as it is when the step
/// has no conversation ([`turns`] is empty) or does not run once.
pub fn unroll(slice: &mut FlowGraph, step: &FlowTurnDef) {
    if !takes_conversation(slice, step) {
        return;
    }
    let plan = turns(step, &speakers(slice, step));
    let ws_out = ports::HARNESS_OUT_WORKSPACE;
    let ws_in = ports::HARNESS_IN_WORKSPACE;
    for pair in plan.windows(2) {
        let [prev, cur] = pair else { continue };
        let t = cur.number;
        let own = cur.node == cur.speaker;
        if !own {
            let Some(mut copy) = (slice.nodes.iter()).find(|n| n.id == cur.speaker).cloned() else {
                continue;
            };
            copy.id = cur.node.clone();
            // A step names each of its agents once.
            copy.label = format!("{} (turn {t})", copy.label.trim());
            slice.nodes.push(copy);
        }
        if let Some(node) = slice.nodes.iter_mut().find(|n| n.id == cur.node)
            && !node.inputs.iter().any(|p| p.id.as_str() == SAID_PORT)
        {
            node.inputs.push(said_port());
        }
        let when = (!own).then_some(GOES_ON_WHEN);
        let said = edge(
            format!("conversation{TURN_MARK}{t}__said"),
            (&prev.node, ports::HARNESS_OUT_TEXT),
            (&cur.node, SAID_PORT),
            when,
        );
        slice.edges.push(said);
        // The turn starts where the turn before it left the work. An own node fed its workspace
        // by the step's start takes it from the turn before instead; one fed by another agent of
        // the step keeps that.
        let starts = |id: &NodeId| {
            (slice.nodes.iter()).any(|n| {
                &n.id == id && matches!(n.kind, NodeKind::Start {} | NodeKind::Input { .. })
            })
        };
        let fed: Vec<usize> = (slice.edges.iter().enumerate())
            .filter(|(_, e)| e.target_node == cur.node && e.target_port.as_str() == ws_in)
            .map(|(at, _)| at)
            .collect();
        let from_start: Vec<usize> = (fed.iter().copied())
            .filter(|&at| slice.edges.get(at).is_some_and(|e| starts(&e.source_node)))
            .collect();
        if fed.is_empty() {
            let id = format!("conversation{TURN_MARK}{t}__workspace");
            slice
                .edges
                .push(edge(id, (&prev.node, ws_out), (&cur.node, ws_in), None));
        } else if from_start.len() == fed.len() {
            for at in from_start {
                if let Some(e) = slice.edges.get_mut(at) {
                    e.source_node = prev.node.clone();
                    e.source_port = PortId::from(ws_out);
                }
            }
        }
    }
}

/// The note turn `t >= 2` of a conversation adds to its node's prompt, naming the turn before
/// it, with the slot its words fill; `None` for a node that speaks no such turn.
#[must_use]
pub fn turn_note(graph: &FlowGraph, node: &NodeId) -> Option<String> {
    let own = copy_of(node).map_or_else(|| node.clone(), |(speaker, _)| speaker);
    let step_id = (graph.nodes.iter().find(|n| n.id == own))?
        .ui_meta
        .as_ref()?
        .turn_id
        .as_ref()?;
    let step = graph
        .ui_meta
        .as_ref()?
        .turns
        .iter()
        .find(|s| &s.id == step_id)?;
    if !takes_conversation(graph, step) {
        return None;
    }
    let plan = turns(step, &speakers(graph, step));
    let at = plan
        .iter()
        .position(|t| &t.node == node)
        .filter(|at| *at > 0)?;
    let (prev, cur) = (plan.get(at - 1)?, plan.get(at)?);
    let label = (graph.nodes.iter().find(|n| n.id == prev.speaker))
        .map(|n| n.label.trim())
        .filter(|l| !l.is_empty())
        .unwrap_or(prev.speaker.as_str());
    let total = plan.len();
    Some(format!(
        "## Conversation: turn {} of {total}\n{label} said:\n\n{{{{{SAID_PORT}}}}}\n\n\
         Answer {label} and go on with the step's work. If you agree and have nothing to add, \
         write {AGREED} on the first line of your answer.",
        cur.number
    ))
}

/// `template` with the note of the turn `node` speaks ([`turn_note`]) after it, in place of the
/// bare slot of its words the binder may have put at its end; `template` itself for a node that
/// speaks no such turn.
#[must_use]
pub fn with_turn_note(graph: &FlowGraph, node: &NodeId, template: &str) -> String {
    let Some(note) = turn_note(graph, node) else {
        return template.to_owned();
    };
    let slot = format!("{{{{{SAID_PORT}}}}}");
    let own = template.trim_end();
    let own = own.strip_suffix(slot.as_str()).unwrap_or(own).trim_end();
    if own.is_empty() {
        note
    } else {
        format!("{own}\n\n{note}")
    }
}

/// Hands each speaker's own snapshot the outputs of its latest turn that succeeded, and every
/// speaker the workspace of the last turn that succeeded: the step's output is its output
/// agent's latest answer and its branch takes the conversation's work. Usage stays on each
/// turn's own snapshot. Snapshots of no conversation are left as they are.
pub fn fold_turns(nodes: &mut [NodeExecutionSnapshot]) {
    let ok = |s: &NodeExecutionSnapshot| s.status == NodeRunStatus::Succeeded;
    let mut latest: BTreeMap<NodeId, (u32, BTreeMap<PortId, FlowValue>)> = BTreeMap::new();
    let mut last_workspace: Option<(u32, FlowValue)> = None;
    for snap in nodes.iter().filter(|s| ok(s)) {
        let Some((speaker, number)) = copy_of(&snap.node_id) else {
            continue;
        };
        if latest.get(&speaker).is_none_or(|(n, _)| *n < number) {
            latest.insert(speaker, (number, snap.outputs.clone()));
        }
        let ws = snap
            .outputs
            .get(&PortId::from(ports::HARNESS_OUT_WORKSPACE));
        if let Some(ws) = ws.filter(|v| !v.is_skip())
            && last_workspace.as_ref().is_none_or(|(n, _)| *n < number)
        {
            last_workspace = Some((number, ws.clone()));
        }
    }
    if latest.is_empty() {
        return;
    }
    let speakers: Vec<NodeId> = latest.keys().cloned().collect();
    for snap in nodes.iter_mut() {
        if let Some((_, outputs)) = latest.remove(&snap.node_id) {
            snap.outputs = outputs;
        }
        if let Some((_, ws)) = &last_workspace
            && speakers.contains(&snap.node_id)
        {
            snap.outputs
                .insert(PortId::from(ports::HARNESS_OUT_WORKSPACE), ws.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AgentOverride, FlowGraphUiMeta, FlowId, FlowNodeUiMeta, FlowTalkLineDef, NodePosition,
        QuotaStatus, StepId, TokenUsage, default_ports_for_kind,
    };
    use serde_json::json;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn node(id: &str, kind: NodeKind, step: Option<&str>) -> FlowNode {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_uppercase(),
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

    fn agent(id: &str) -> FlowNode {
        let kind = NodeKind::Agent {
            agent_id: None,
            overrides: Some(AgentOverride::default()),
            output_globs: Vec::new(),
            required_output: None,
        };
        node(id, kind, Some("talk"))
    }

    pub(crate) fn step(turns: Option<u32>) -> Result<FlowTurnDef, serde_json::Error> {
        let mut def: FlowTurnDef = serde_json::from_value(
            json!({"id": "talk", "order_index": 0, "title": "Talk", "description": ""}),
        )?;
        def.conversation_turns = turns;
        Ok(def)
    }

    /// The repo (an Input) → a and → b, a talk line a ↔ b, in step `talk` asking `turns`.
    pub(crate) fn two_agents(turns: Option<u32>) -> Result<FlowGraph, serde_json::Error> {
        let start = NodeId::from("start");
        let ws = (ports::INPUT_OUT, ports::HARNESS_IN_WORKSPACE);
        Ok(FlowGraph {
            id: FlowId::from("flow"),
            name: "Flow".to_owned(),
            description: String::new(),
            nodes: vec![
                node(
                    "start",
                    NodeKind::Input {
                        value: FlowValue::Text("repo".into()),
                    },
                    None,
                ),
                agent("a"),
                agent("b"),
            ],
            edges: vec![
                edge(
                    "e_a".into(),
                    (&start, ws.0),
                    (&NodeId::from("a"), ws.1),
                    None,
                ),
                edge(
                    "e_b".into(),
                    (&start, ws.0),
                    (&NodeId::from("b"), ws.1),
                    None,
                ),
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![step(turns)?],
                talk_lines: Some(vec![FlowTalkLineDef {
                    id: "t1".into(),
                    from_node: NodeId::from("a"),
                    to_node: NodeId::from("b"),
                    direction: None,
                    turn_id: None,
                    enabled: None,
                    max_messages: None,
                    purpose: None,
                    step_overrides: None,
                }]),
                ..FlowGraphUiMeta::default()
            }),
        })
    }

    #[test]
    fn three_turns_alternate_and_each_hears_the_turn_before() -> TestResult {
        let mut graph = two_agents(Some(3))?;
        let s = step(Some(3))?;
        let plan = turns(&s, &speakers(&graph, &s));
        let nodes: Vec<&str> = plan.iter().map(|t| t.node.as_str()).collect();
        assert_eq!(nodes, ["a", "b", "a__turn3"]);
        unroll(&mut graph, &s);
        let said: Vec<(&str, &str, Option<&str>)> = (graph.edges.iter())
            .filter(|e| e.target_port.as_str() == SAID_PORT)
            .map(|e| {
                (
                    e.source_node.as_str(),
                    e.target_node.as_str(),
                    e.when.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            said,
            [("a", "b", None), ("b", "a__turn3", Some(GOES_ON_WHEN))]
        );
        // The work is one line: b and the copy start where the turn before left it.
        let ws_from = |to: &str| {
            (graph.edges.iter())
                .filter(|e| {
                    e.target_node.as_str() == to
                        && e.target_port.as_str() == ports::HARNESS_IN_WORKSPACE
                })
                .map(|e| e.source_node.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(ws_from("a"), ["start"]);
        assert_eq!(ws_from("b"), ["a"]);
        assert_eq!(ws_from("a__turn3"), ["b"]);
        let note = turn_note(&graph, &NodeId::from("a__turn3")).ok_or("no note")?;
        assert!(
            note.contains("turn 3 of 3") && note.contains("B said:") && note.contains("{{said}}")
        );
        let note = turn_note(&graph, &NodeId::from("b")).ok_or("no note")?;
        assert!(note.contains("turn 2 of 3") && note.contains("A said:"));
        assert_eq!(turn_note(&graph, &NodeId::from("a")), None);
        // The binder's bare slot of the words gives way to the note: they are told once.
        let told = with_turn_note(&graph, &NodeId::from("b"), "Review it.\n\n{{said}}");
        assert_eq!(told.matches("{{said}}").count(), 1);
        assert!(told.starts_with("Review it.\n\n## Conversation: turn 2 of 3"));
        assert_eq!(
            with_turn_note(&graph, &NodeId::from("a"), "Write."),
            "Write."
        );
        Ok(())
    }

    #[test]
    fn no_conversation_leaves_the_slice_byte_identical() -> TestResult {
        for asked in [None, Some(0), Some(1)] {
            let mut graph = two_agents(asked)?;
            let before = serde_json::to_string(&graph)?;
            unroll(&mut graph, &step(asked)?);
            assert_eq!(serde_json::to_string(&graph)?, before);
            assert_eq!(turn_note(&graph, &NodeId::from("b")), None);
        }
        // No talk line: no speakers, nothing changes either.
        let mut graph = two_agents(Some(3))?;
        if let Some(meta) = graph.ui_meta.as_mut() {
            meta.talk_lines = None;
        }
        let before = graph.clone();
        unroll(&mut graph, &step(Some(3))?);
        assert_eq!(graph, before);
        Ok(())
    }

    #[test]
    fn the_stop_rule_and_its_condition_agree() -> TestResult {
        for (answer, stops) in [
            ("AGREED\nNothing to add.", true),
            ("I would rename it.", false),
        ] {
            assert_eq!(agrees(answer), stops);
            let ctx = json!({"output": answer});
            assert_eq!(crate::expr::eval_when(GOES_ON_WHEN, &ctx)?, !stops);
        }
        Ok(())
    }

    #[test]
    fn folding_hands_each_speaker_its_latest_turn() {
        let snap = |id: &str, text: &str, status| NodeExecutionSnapshot {
            node_id: NodeId::from(id),
            status,
            iteration: 0,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            break_reason: None,
            outputs: BTreeMap::from([(
                PortId::from(ports::HARNESS_OUT_TEXT),
                FlowValue::Text(text.to_owned()),
            )]),
            log_asset: None,
            error: None,
            composed_prompt: None,
        };
        let mut nodes = vec![
            snap("a", "a1", NodeRunStatus::Succeeded),
            snap("b", "b2", NodeRunStatus::Succeeded),
            snap("a__turn3", "a3", NodeRunStatus::Succeeded),
            snap("b__turn4", "", NodeRunStatus::Skipped),
        ];
        fold_turns(&mut nodes);
        let text = |at: usize| {
            nodes
                .get(at)
                .and_then(|s| s.outputs.get(&PortId::from(ports::HARNESS_OUT_TEXT)))
                .cloned()
        };
        assert_eq!(text(0), Some(FlowValue::Text("a3".into())));
        assert_eq!(text(1), Some(FlowValue::Text("b2".into())));
        assert_eq!(
            copy_of(&NodeId::from("a__turn3")),
            Some((NodeId::from("a"), 3))
        );
        assert_eq!(copy_of(&NodeId::from("plain")), None);
    }
}

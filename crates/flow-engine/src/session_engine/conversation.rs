//! A step's conversation (`FlowTurnDef::conversation_turns`): its agents joined by talk lines
//! or Conversation edges take turns, each turn one agent run that hears the turn before it.
//! Pure: the slice compiler unrolls the turns into the step's run ([`unroll`]), the agent's
//! prompt gets its turn's note ([`turn_note`]), the scheduler skips the turns after an
//! agreement ([`ends_before`]) and the run's snapshots hand on what was said ([`fold_turns`]).
//!
//! Turn `t` is spoken by speaker `(t - 1) mod k` (speaker order). Turns `1..=k` are the
//! speakers' own nodes; each later turn is a copy of its speaker's node ([`turn_node_id`]) with
//! its speaker's inputs from outside the conversation. Turn `t` takes turn `t - 1`'s words on
//! its [`SAID_PORT`] and starts from its workspace, so the work stays one line. An answer whose
//! first line is [`AGREED`] ends the conversation: the copies after it are skipped and the
//! latest answer that is not a bare agreement is what every speaker hands on. A step with fewer
//! than two turns, fewer than two speakers or a loop runs as it always did.

use std::collections::BTreeMap;

use flow_contracts::{
    EdgeInteraction, EdgeKind, FlowEdge, FlowGraph, FlowNode, FlowTurnDef, FlowValue,
    NodeExecutionSnapshot, NodeId, NodeKind, NodeRunStatus, PortDataType, PortId, PortSpec,
    StepMode, ports,
};

use crate::{consultations::resolve_talk_line, disabled_effects::is_disabled};

/// The input port a conversation turn hears the turn before it on.
pub const SAID_PORT: &str = "said";
/// The word an agent writes on the first line of its answer when it agrees.
pub const AGREED: &str = "AGREED";
const TURN_MARK: &str = "__turn";

/// What an answer adds after agreeing: `Some(rest)` (trimmed, maybe empty) when its first line
/// is [`AGREED`] (case and markdown marks aside); `None` when it does not agree.
#[must_use]
pub fn agreement(answer: &str) -> Option<&str> {
    let answer = answer.trim_start();
    let (first, rest) = answer.split_once('\n').unwrap_or((answer, ""));
    let word = first.trim().trim_matches(|c: char| !c.is_alphanumeric());
    word.eq_ignore_ascii_case(AGREED).then(|| rest.trim())
}

/// Whether `answer` ends the conversation: its first line is [`AGREED`] ([`agreement`]).
#[must_use]
pub fn agrees(answer: &str) -> bool {
    agreement(answer).is_some()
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

/// The node of the session's graph a run's node stands for: a copy's speaker, else itself.
/// Everything the session keys by node (overrides, talk lines, pinned context, usage) is read
/// through it.
#[must_use]
pub fn origin_of(node: &NodeId) -> NodeId {
    copy_of(node).map_or_else(|| node.clone(), |(speaker, _)| speaker)
}

/// Whether `node` of `graph` is a turn's copy the unroll made: named like one ([`copy_of`]),
/// hearing on [`SAID_PORT`], its speaker in the graph.
#[must_use]
pub fn is_turn_copy(graph: &FlowGraph, node: &FlowNode) -> bool {
    copy_of(&node.id)
        .is_some_and(|(speaker, _)| hears_said(node) && graph.nodes.iter().any(|n| n.id == speaker))
}

fn is_agent(node: &FlowNode) -> bool {
    matches!(node.kind, NodeKind::Agent { .. } | NodeKind::Harness { .. })
}

fn in_step(node: &FlowNode, step: &FlowTurnDef) -> bool {
    node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id)
}

/// The step's speakers: its enabled agents that a talk line usable in the step or a
/// Conversation edge joins, in the order the lines, then the edges, name them (from, then to).
/// Empty when fewer than two.
#[must_use]
pub fn speakers(graph: &FlowGraph, step: &FlowTurnDef) -> Vec<NodeId> {
    let agent = |id: &NodeId| {
        (graph.nodes.iter())
            .any(|n| &n.id == id && is_agent(n) && in_step(n, step) && !is_disabled(n))
    };
    let lines = graph
        .ui_meta
        .iter()
        .flat_map(|m| m.talk_lines.iter().flatten())
        .filter(|line| {
            resolve_talk_line(line, Some(step), &line.from_node).is_some()
                || resolve_talk_line(line, Some(step), &line.to_node).is_some()
        })
        .map(|line| (&line.from_node, &line.to_node));
    let edges = (graph.edges.iter())
        .filter(|e| e.interaction == Some(EdgeInteraction::Conversation))
        .map(|e| (&e.source_node, &e.target_node));
    let mut out: Vec<NodeId> = Vec::new();
    for (from, to) in lines.chain(edges) {
        if from == to || !agent(from) || !agent(to) {
            continue;
        }
        for id in [from, to] {
            if !out.contains(id) {
                out.push(id.clone());
            }
        }
    }
    if out.len() < 2 { Vec::new() } else { out }
}

/// Whether `step` of `graph` (the whole flow or its slice) holds a conversation when it asks for
/// turns: it runs once, no loop is among its nodes, and at least two of its agents may talk.
#[must_use]
pub fn can_converse(graph: &FlowGraph, step: &FlowTurnDef) -> bool {
    let looped = (graph.nodes.iter())
        .any(|n| in_step(n, step) && matches!(n.kind, NodeKind::LoopController { .. }));
    step.step_mode.unwrap_or_default() == StepMode::Standard
        && !looped
        && speakers(graph, step).len() >= 2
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

/// The turns `graph`'s step `step` runs: [`turns`] among its [`speakers`], none when the step
/// does not take a conversation.
fn plan(graph: &FlowGraph, step: &FlowTurnDef) -> Vec<ConversationTurn> {
    if takes_conversation(graph, step) {
        turns(step, &speakers(graph, step))
    } else {
        Vec::new()
    }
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

fn hears_said(node: &FlowNode) -> bool {
    node.inputs.iter().any(|p| p.id.as_str() == SAID_PORT)
}

fn edge(id: String, from: (&NodeId, &str), to: (&NodeId, &str)) -> FlowEdge {
    FlowEdge {
        id,
        source_node: from.0.clone(),
        source_port: PortId::from(from.1),
        target_node: to.0.clone(),
        target_port: PortId::from(to.1),
        kind: EdgeKind::Forward,
        interaction: Some(EdgeInteraction::OutputHandoff),
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

/// Unrolls `step`'s conversation into its run's `slice`. Leaves the slice as it is when the step
/// has no conversation ([`turns`] is empty), does not run once, or already holds a node named
/// like a copy or hearing on [`SAID_PORT`] (the names are the unroll's own).
pub fn unroll(slice: &mut FlowGraph, step: &FlowTurnDef) {
    let taken = (slice.nodes.iter()).any(|n| copy_of(&n.id).is_some() || hears_said(n));
    let plan = plan(slice, step);
    if taken || plan.is_empty() {
        return;
    }
    let turn_nodes: Vec<NodeId> = plan.iter().map(|t| t.node.clone()).collect();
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
            // The copy hears what its speaker hears from outside the conversation: the step's
            // start, its inputs and what earlier steps handed in.
            let inherited: Vec<FlowEdge> = (slice.edges.iter())
                .filter(|e| {
                    e.target_node == cur.speaker
                        && e.target_port.as_str() != ws_in
                        && e.target_port.as_str() != SAID_PORT
                        && !turn_nodes.contains(&e.source_node)
                })
                .map(|e| FlowEdge {
                    id: format!("{}{TURN_MARK}{t}", e.id),
                    target_node: cur.node.clone(),
                    ..e.clone()
                })
                .collect();
            slice.edges.extend(inherited);
        }
        // An own node the turn before already hands its words to hears them that way.
        let hears_prev = own
            && (slice.edges.iter()).any(|e| {
                e.source_node == prev.node
                    && e.target_node == cur.node
                    && e.target_port.as_str() != ws_in
            });
        if !hears_prev {
            if let Some(node) = slice.nodes.iter_mut().find(|n| n.id == cur.node) {
                node.inputs.push(said_port());
            }
            slice.edges.push(edge(
                format!("conversation{TURN_MARK}{t}__said"),
                (&prev.node, ports::HARNESS_OUT_TEXT),
                (&cur.node, SAID_PORT),
            ));
        }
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
                .push(edge(id, (&prev.node, ws_out), (&cur.node, ws_in)));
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

/// Whether the scheduler skips `node` before it runs: a conversation's turn handed no words
/// (the turn before was skipped), or a copy handed words that agree ([`agrees`]).
#[must_use]
pub fn ends_before(node: &NodeId, inputs: &BTreeMap<PortId, FlowValue>) -> bool {
    match inputs.get(&PortId::from(SAID_PORT)) {
        Some(FlowValue::Skip) => true,
        Some(FlowValue::Text(said)) => copy_of(node).is_some() && agrees(said),
        Some(FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Workspace(_)) | None => false,
    }
}

/// The note turn `t >= 2` of a conversation adds to its node's prompt, naming the turn before
/// it, with the slot its words fill; `None` for a node that hears no turn on [`SAID_PORT`].
#[must_use]
pub fn turn_note(graph: &FlowGraph, node: &NodeId) -> Option<String> {
    let own = origin_of(node);
    let this = graph.nodes.iter().find(|n| &n.id == node)?;
    if !hears_said(this) {
        return None;
    }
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
    let plan = plan(graph, step);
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

/// `template` with the note of the turn `node` speaks ([`turn_note`]) after it, in place of any
/// bare slot of its words the binder put on a line of its own; `template` itself for a node
/// that speaks no such turn.
#[must_use]
pub fn with_turn_note(graph: &FlowGraph, node: &NodeId, template: &str) -> String {
    let Some(note) = turn_note(graph, node) else {
        return template.to_owned();
    };
    let slot = format!("{{{{{SAID_PORT}}}}}");
    let kept: Vec<&str> = (template.lines()).filter(|l| l.trim() != slot).collect();
    let own = kept.join("\n");
    let own = own.trim_end();
    if own.is_empty() {
        note
    } else {
        format!("{own}\n\n{note}")
    }
}

/// Hands on what step `step`'s conversation said, on the run's snapshots of its speakers' own
/// nodes. When some turn agreed, every speaker hands on the latest answer that is not a bare
/// agreement (an agreement that says more hands on what it says after its first line). Else each
/// speaker hands on its own latest turn. When the step had later turns, every speaker hands on
/// the workspace of the last turn that succeeded, so the step's branch takes the conversation's
/// work. Usage stays on each turn's own snapshot. Snapshots of no conversation are left as they
/// are.
pub fn fold_turns(graph: &FlowGraph, step: &FlowTurnDef, nodes: &mut [NodeExecutionSnapshot]) {
    let plan = plan(graph, step);
    if plan.is_empty() {
        return;
    }
    let text_port = PortId::from(ports::HARNESS_OUT_TEXT);
    let ws_port = PortId::from(ports::HARNESS_OUT_WORKSPACE);
    let mut agreed = false;
    let mut last: Option<BTreeMap<PortId, FlowValue>> = None;
    let mut own: BTreeMap<NodeId, BTreeMap<PortId, FlowValue>> = BTreeMap::new();
    let mut workspace: Option<FlowValue> = None;
    for turn in &plan {
        let ok = |s: &&NodeExecutionSnapshot| {
            s.node_id == turn.node && s.status == NodeRunStatus::Succeeded
        };
        let Some(snap) = nodes.iter().find(ok) else {
            continue;
        };
        if let Some(ws) = snap.outputs.get(&ws_port).filter(|v| !v.is_skip()) {
            workspace = Some(ws.clone());
        }
        let mut outputs = snap.outputs.clone();
        outputs.remove(&ws_port);
        if let Some(FlowValue::Text(text)) = snap.outputs.get(&text_port)
            && let Some(rest) = agreement(text)
        {
            agreed = true;
            if rest.is_empty() {
                continue;
            }
            outputs.insert(text_port.clone(), FlowValue::Text(rest.to_owned()));
        }
        own.insert(turn.speaker.clone(), outputs.clone());
        last = Some(outputs);
    }
    let later_turns = plan.iter().any(|t| t.node != t.speaker);
    for snap in nodes.iter_mut() {
        if !plan
            .iter()
            .any(|t| t.node == snap.node_id && t.node == t.speaker)
        {
            continue;
        }
        let handed = if agreed {
            last.as_ref()
        } else {
            own.get(&snap.node_id)
        };
        for (port, value) in handed.into_iter().flatten() {
            snap.outputs.insert(port.clone(), value.clone());
        }
        if let Some(ws) = workspace.as_ref().filter(|_| later_turns) {
            snap.outputs.insert(ws_port.clone(), ws.clone());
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
                edge("e_a".into(), (&start, ws.0), (&NodeId::from("a"), ws.1)),
                edge("e_b".into(), (&start, ws.0), (&NodeId::from("b"), ws.1)),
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
        // a hears the brief from the step's start; its copy hears it too.
        let brief = edge(
            "e_brief".into(),
            (&NodeId::from("start"), ports::INPUT_OUT),
            (&NodeId::from("a"), ports::HARNESS_IN_PROMPT),
        );
        graph.edges.push(brief);
        let s = step(Some(3))?;
        let plan = turns(&s, &speakers(&graph, &s));
        let nodes: Vec<&str> = plan.iter().map(|t| t.node.as_str()).collect();
        assert_eq!(nodes, ["a", "b", "a__turn3"]);
        unroll(&mut graph, &s);
        let into = |port: &str| {
            (graph.edges.iter())
                .filter(|e| e.target_port.as_str() == port)
                .map(|e| format!("{}>{}", e.source_node, e.target_node))
                .collect::<Vec<_>>()
        };
        assert_eq!(into(SAID_PORT), ["a>b", "b>a__turn3"]);
        assert_eq!(
            into(ports::HARNESS_IN_PROMPT),
            ["start>a", "start>a__turn3"]
        );
        // The work is one line: b and the copy start where the turn before left it.
        assert_eq!(
            into(ports::HARNESS_IN_WORKSPACE),
            ["start>a", "a>b", "b>a__turn3"]
        );
        let note = turn_note(&graph, &NodeId::from("a__turn3")).ok_or("no note")?;
        assert!(
            note.contains("turn 3 of 3") && note.contains("B said:") && note.contains("{{said}}")
        );
        let note = turn_note(&graph, &NodeId::from("b")).ok_or("no note")?;
        assert!(note.contains("turn 2 of 3") && note.contains("A said:"));
        assert_eq!(turn_note(&graph, &NodeId::from("a")), None);
        // The binder's bare slots of the words give way to the note: they are told once.
        let told = with_turn_note(
            &graph,
            &NodeId::from("b"),
            "Review it.\n\n{{said}}\n\n{{prompt}}",
        );
        assert_eq!(told.matches("{{said}}").count(), 1);
        assert!(told.starts_with("Review it.\n\n\n{{prompt}}\n\n## Conversation: turn 2 of 3"));
        assert_eq!(
            with_turn_note(&graph, &NodeId::from("a"), "Write."),
            "Write."
        );
        assert_eq!(origin_of(&NodeId::from("a__turn3")), NodeId::from("a"));
        assert_eq!(origin_of(&NodeId::from("b")), NodeId::from("b"));
        Ok(())
    }

    #[test]
    fn conversation_edges_make_speakers_and_an_existing_handoff_stays() -> TestResult {
        let mut graph = two_agents(Some(2))?;
        if let Some(meta) = graph.ui_meta.as_mut() {
            meta.talk_lines = None;
        }
        let mut talk = edge(
            "e_talk".into(),
            (&NodeId::from("a"), ports::HARNESS_OUT_TEXT),
            (&NodeId::from("b"), ports::HARNESS_IN_FEEDBACK),
        );
        talk.interaction = Some(EdgeInteraction::Conversation);
        graph.edges.push(talk);
        let s = step(Some(2))?;
        assert_eq!(speakers(&graph, &s), [NodeId::from("a"), NodeId::from("b")]);
        // b already hears a: two turns change nothing in the run but the workspace line.
        let mut two = graph.clone();
        unroll(&mut two, &s);
        assert!(
            !two.edges
                .iter()
                .any(|e| e.target_port.as_str() == SAID_PORT)
        );
        assert_eq!(turn_note(&two, &NodeId::from("b")), None);
        // A third turn is a's copy hearing b.
        let mut three = graph.clone();
        let s3 = step(Some(3))?;
        if let Some(meta) = three.ui_meta.as_mut() {
            meta.turns = vec![s3.clone()];
        }
        unroll(&mut three, &s3);
        let said: Vec<_> = (three.edges.iter())
            .filter(|e| e.target_port.as_str() == SAID_PORT)
            .map(|e| (e.source_node.as_str(), e.target_node.as_str()))
            .collect();
        assert_eq!(said, [("b", "a__turn3")]);
        // A real node already named like a copy: the step runs as it always did.
        let mut named = two_agents(Some(3))?;
        let mut odd = agent("a__turn3");
        odd.label = "Odd".into();
        named.nodes.push(odd);
        let before = named.clone();
        unroll(&mut named, &step(Some(3))?);
        assert_eq!(named, before);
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
    fn only_a_first_line_agreement_ends_it() {
        for (answer, said) in [
            ("AGREED", Some("")),
            ("  **Agreed.**\n\nShip it.", Some("Ship it.")),
            ("I AGREED with most of it, but rename it.", None),
            ("Agreed, but rename it.", None),
        ] {
            assert_eq!(agreement(answer), said, "{answer}");
        }
        let said = |v: FlowValue| BTreeMap::from([(PortId::from(SAID_PORT), v)]);
        let copy = NodeId::from("a__turn3");
        assert!(ends_before(&copy, &said(FlowValue::Skip)));
        assert!(ends_before(&copy, &said(FlowValue::Text("AGREED".into()))));
        assert!(!ends_before(&copy, &said(FlowValue::Text("No.".into()))));
        // A speaker's own node always speaks its turn.
        assert!(!ends_before(
            &NodeId::from("b"),
            &said(FlowValue::Text("AGREED".into()))
        ));
        assert!(!ends_before(&copy, &BTreeMap::new()));
    }

    fn snap(id: &str, text: &str, status: NodeRunStatus) -> NodeExecutionSnapshot {
        NodeExecutionSnapshot {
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
        }
    }

    fn folded(graph: &FlowGraph, step: &FlowTurnDef, said: [&str; 3]) -> Vec<Option<FlowValue>> {
        let [a1, b2, a3] = said;
        let mut nodes = vec![
            snap("a", a1, NodeRunStatus::Succeeded),
            snap("b", b2, NodeRunStatus::Succeeded),
            snap("a__turn3", a3, NodeRunStatus::Succeeded),
            snap("b__turn4", "", NodeRunStatus::Skipped),
        ];
        fold_turns(graph, step, &mut nodes);
        let text = PortId::from(ports::HARNESS_OUT_TEXT);
        (nodes.iter().take(2))
            .map(|s| s.outputs.get(&text).cloned())
            .collect()
    }

    #[test]
    fn folding_hands_on_the_latest_answer_never_a_bare_agreement() -> TestResult {
        let graph = two_agents(Some(4))?;
        let s = step(Some(4))?;
        let text = |t: &str| Some(FlowValue::Text(t.to_owned()));
        // Nobody agreed: each speaker hands on its own latest turn.
        assert_eq!(
            folded(&graph, &s, ["a1", "b2", "a3"]),
            [text("a3"), text("b2")]
        );
        // Turn 3 agreed: both hand on turn 2's answer.
        assert_eq!(
            folded(&graph, &s, ["a1", "b2", "AGREED"]),
            [text("b2"), text("b2")]
        );
        // Turn 3 agreed and said more: that is what is handed on.
        assert_eq!(
            folded(&graph, &s, ["a1", "b2", "AGREED\nb2, renamed."]),
            [text("b2, renamed."), text("b2, renamed.")]
        );
        assert_eq!(
            copy_of(&NodeId::from("a__turn3")),
            Some((NodeId::from("a"), 3))
        );
        assert_eq!(copy_of(&NodeId::from("plain")), None);
        Ok(())
    }
}

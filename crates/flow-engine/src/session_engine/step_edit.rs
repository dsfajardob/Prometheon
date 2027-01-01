//! Changing one step of a session before it runs: which steps may still change, and the change
//! laid over the flow as the session launched it, checked the way a launch checks a flow (it must
//! compile: no cycle, no port that does not fit; [`new_launch_problems`] adds what a launch would
//! refuse). Pure: the route writes what this returns and tells the session's driver to read the
//! flow again.

use std::collections::BTreeSet;

use flow_contracts::{
    EdgeInteraction, EdgeKind, FLOW_INPUT_SOURCE, FieldValidationError, FlowConnectionDef,
    FlowEngineBackend, FlowGraph, FlowInputMediaKind, FlowNode, FlowTalkLineDef, FlowTurnDef,
    FlowValue, HandoffMode, MAX_CONVERSATION_TURNS, MIN_CONVERSATION_TURNS, NodeId, NodeKind,
    PortId, Session, SessionStatus, SessionTurn, StepId, StepInputDef, StepLinkAdd, StepTalkAdd,
    TalkDirection, TokenUsage, TurnId, TurnOutputRequirement, TurnStatus, UpdateSessionStepRequest,
    ValidationDiagnostic,
};

use super::{conversation::can_converse, rounds::resolved_repeat, run_graph::session_run_graph};
use crate::{
    TurnRoundFlowEngine,
    flow_validation::{ValidationContext, validate_flow_diagnostics},
};

/// Why a step of a session may not change now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepLock {
    /// The session ended: nothing in it runs again.
    SessionEnded,
    Skipped,
    Running,
    WaitsForYou,
    /// It ran to its end, done or failed.
    Finished,
    /// It ran before and a retry waits for it.
    Started,
    /// The session repeats and the step ran in this round or an earlier one.
    RanInRound(u32),
}

impl StepLock {
    /// What the person reads about it.
    #[must_use]
    pub fn reason(self) -> String {
        match self {
            Self::SessionEnded => "The session has ended; its steps no longer change.".to_owned(),
            Self::Skipped => "This step is skipped in this session.".to_owned(),
            Self::Running => {
                "This step is running; only steps that have not started can change.".to_owned()
            }
            Self::WaitsForYou => {
                "This step waits for you; only steps that have not started can change.".to_owned()
            }
            Self::Finished => {
                "This step has finished; only steps that have not started can change.".to_owned()
            }
            Self::Started => "This step has already run in this session; only steps that have not started can change.".to_owned(),
            Self::RanInRound(round) => format!(
                "This step ran in round {round}; change it in the flow for new sessions."
            ),
        }
    }
}

/// Why the step `turn` runs may not change in `session` now; `None`: it has not started and may.
#[must_use]
pub fn step_lock(session: &Session, turn: &SessionTurn) -> Option<StepLock> {
    if matches!(
        session.status,
        SessionStatus::Completed
            | SessionStatus::Stopped
            | SessionStatus::StoppedAtLimit
            | SessionStatus::Cancelled
    ) {
        return Some(StepLock::SessionEnded);
    }
    // A new round of a repeating session sets its steps back to pending: one that ran in an
    // earlier round stays as it ran. Elsewhere the turn's own status and start say it.
    let repeats = (session.launch_snapshot.as_ref()).is_some_and(|snap| {
        resolved_repeat(snap.flow.repeat.as_ref(), snap.repeat.as_ref()).is_some()
    });
    let earlier = (repeats && session.current_round > 1)
        .then(|| StepLock::RanInRound(session.current_round - 1));
    match turn.status {
        TurnStatus::Skipped => Some(StepLock::Skipped),
        TurnStatus::Running => Some(StepLock::Running),
        TurnStatus::WaitingForYou => Some(StepLock::WaitsForYou),
        // An attempt that failed before any of its runs got going may still change.
        TurnStatus::Failed if never_ran(turn) => earlier,
        TurnStatus::Done | TurnStatus::Failed => Some(StepLock::Finished),
        TurnStatus::Pending => {
            earlier.or_else(|| turn.started_at_utc_ms.map(|_| StepLock::Started))
        }
    }
}

/// Whether no run of `turn` got going: its attempt failed first (a CLI missing, a check at start).
fn never_ran(turn: &SessionTurn) -> bool {
    turn.outputs.is_empty()
        && (turn.agents.iter()).all(|a| a.duration_ms == 0 && a.tokens == TokenUsage::default())
}

/// Why a change to a step was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepEditError {
    /// No such step or turn, or the session runs no flow.
    NotFound(String),
    Locked(StepLock),
    Invalid(Vec<FieldValidationError>),
}

/// A change made: the session with its flow and turn changed, the turn, and what changed in words.
#[derive(Clone, Debug)]
pub struct StepEdit {
    pub session: Session,
    pub turn_id: TurnId,
    pub changed: Vec<&'static str>,
}

fn field(name: &str, code: &str, message: impl Into<String>) -> FieldValidationError {
    FieldValidationError {
        field: name.to_owned(),
        code: code.to_owned(),
        message: message.into(),
    }
}

/// The steps a node works in: its own and those of its other tasks.
fn node_steps(node: &FlowNode) -> Vec<&StepId> {
    let meta = node.ui_meta.as_ref();
    let own = meta.and_then(|m| m.turn_id.as_ref());
    let tasks = meta.and_then(|m| m.turn_tasks.as_ref());
    own.into_iter()
        .chain(tasks.into_iter().flatten().map(|t| &t.turn_id))
        .collect()
}

fn is_worker(node: &FlowNode) -> bool {
    match &node.kind {
        NodeKind::Agent { .. }
        | NodeKind::Harness { .. }
        | NodeKind::Code { .. }
        | NodeKind::SubFlow { .. } => true,
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. } => false,
    }
}

/// A handoff in the round: not a talk edge, not a handoff to the next round. What a handoff
/// may be added, removed or set to.
fn is_data_link(c: &FlowConnectionDef) -> bool {
    c.kind == EdgeKind::Forward && c.interaction == EdgeInteraction::OutputHandoff
}

/// The nodes whose output reaches the step, as a launch reads it (`step_input_unused`): a
/// handoff into one of its nodes from outside it, or one to the next round, also from a node of
/// its own. What the step may narrow.
fn feeders<'f>(
    flow: &'f flow_contracts::FlowConfigFile,
    members: &BTreeSet<NodeId>,
) -> BTreeSet<&'f str> {
    (flow.connections.iter())
        .filter(|c| {
            c.kind == EdgeKind::Forward
                && c.interaction != EdgeInteraction::Conversation
                && members.contains(&c.to_node)
                && (!members.contains(&c.from_node) || c.interaction == EdgeInteraction::NextRound)
        })
        .map(|c| c.from_node.as_str())
        .collect()
}

/// Whether `node` is an input that hands over a workspace.
fn hands_workspace(node: &FlowNode) -> bool {
    let media = node.ui_meta.as_ref().and_then(|m| m.input_media_kind);
    let NodeKind::Input { value } = &node.kind else {
        return false;
    };
    matches!(value, FlowValue::Workspace(_)) || media == Some(FlowInputMediaKind::Workspace)
}

/// The ports a new handoff from `from` to `to` joins, the same in the flow editor
/// (`pickLinkPorts` in `packages/domain`, both checked against `tests/fixtures/link-ports.json`):
/// the target's inputs by rank, prompt first, then feedback, any other, workspace last (a
/// workspace input's own workspace first); into the first of them that one of the source's
/// outputs fits, from the first such output. `None` when no output fits an input.
#[must_use]
pub fn link_ports(from: &FlowNode, to: &FlowNode) -> Option<(PortId, PortId)> {
    let workspace = hands_workspace(from);
    let rank = |id: &str, data: flow_contracts::PortDataType| -> u8 {
        if workspace {
            return if id == "workspace" || data == flow_contracts::PortDataType::Workspace {
                0
            } else {
                2
            };
        }
        match id {
            "prompt" | "in" => 0,
            "feedback" => 1,
            "workspace" => 3,
            _ => 2,
        }
    };
    let mut targets: Vec<_> = to.inputs.iter().filter(|p| !p.is_loop_feedback).collect();
    targets.sort_by_key(|p| rank(p.id.as_str(), p.data_type));
    targets.iter().find_map(|input| {
        (from.outputs.iter())
            .find(|output| output.data_type.is_compatible_with(input.data_type))
            .map(|output| (output.id.clone(), input.id.clone()))
    })
}

/// An id `base` not already in `taken`, with a number after it when it is.
fn fresh_id(base: &str, taken: &BTreeSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_owned();
    }
    // `taken` has fewer ids than this range has numbers, so one of them is free.
    (2..=taken.len() + 2)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !taken.contains(id))
        .unwrap_or_else(|| base.to_owned())
}

/// A step's output name as the flow editor keeps it (`cleanOutputName` in `packages/domain`):
/// trimmed, each run of spaces one `_`, and only letters, digits, `_`, `.` and `-` kept. Empty
/// when nothing is left.
#[must_use]
pub fn clean_output_name(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .collect()
}

/// What the flow knows about the steps and nodes while one step is changed.
struct Reach<'a> {
    graph: &'a FlowGraph,
    session: &'a Session,
    steps: &'a [FlowTurnDef],
    step: &'a FlowTurnDef,
    members: BTreeSet<NodeId>,
}

impl Reach<'_> {
    fn node(&self, id: &NodeId) -> Option<&FlowNode> {
        self.graph.nodes.iter().find(|n| &n.id == id)
    }

    /// The order of the step a node works in first; `None` for a node of no step.
    fn order_of(&self, node: &FlowNode) -> Option<u32> {
        node_steps(node)
            .into_iter()
            .filter_map(|id| self.steps.iter().find(|s| &s.id == id))
            .map(|s| s.order_index)
            .min()
    }

    /// Whether every step `node` works in, other than this one, may still change.
    fn steps_unstarted(&self, node: &FlowNode) -> bool {
        node_steps(node)
            .into_iter()
            .filter(|id| *id != &self.step.id)
            .all(|id| {
                (self.session.turns.iter())
                    .find(|t| t.step_id.as_ref() == Some(id))
                    .is_none_or(|t| step_lock(self.session, t).is_none())
            })
    }
}

/// Lays `req` over the step `step_id` of `session`'s flow as launched, and the turn that runs it.
///
/// # Errors
/// No such step ([`StepEditError::NotFound`]), the step may not change now
/// ([`StepEditError::Locked`]), or the change is not valid or would leave a flow that does not
/// compile ([`StepEditError::Invalid`], each reason with its field).
pub fn edit_session_step(
    session: &Session,
    step_id: &StepId,
    req: &UpdateSessionStepRequest,
) -> Result<StepEdit, StepEditError> {
    let Some(snap) = session.launch_snapshot.as_ref() else {
        return Err(StepEditError::NotFound(
            "This session runs no flow".to_owned(),
        ));
    };
    let Some(step) = snap.flow.turns.iter().find(|s| &s.id == step_id) else {
        return Err(StepEditError::NotFound(format!(
            "Step '{step_id}' is not in this session's flow"
        )));
    };
    let Some(turn) = (session.turns.iter()).find(|t| t.step_id.as_ref() == Some(step_id)) else {
        return Err(StepEditError::NotFound(format!(
            "No turn of this session runs step '{step_id}'"
        )));
    };
    if let Some(lock) = step_lock(session, turn) {
        return Err(StepEditError::Locked(lock));
    }
    let graph = TurnRoundFlowEngine
        .compile_config_to_graph(&snap.flow)
        .map_err(|e| StepEditError::Invalid(vec![field("step", "flow_invalid", e.to_string())]))?;
    let members: BTreeSet<NodeId> = (graph.nodes.iter())
        .filter(|n| node_steps(n).contains(&step_id))
        .map(|n| n.id.clone())
        .collect();
    let reach = Reach {
        graph: &graph,
        session,
        steps: &snap.flow.turns,
        step,
        members,
    };

    let mut flow = snap.flow.clone();
    let mut errors = Vec::new();
    let mut changed = Vec::new();
    let mut next = step.clone();
    edit_output(&reach, req, &mut next, &mut errors, &mut changed);
    if let Some(turns) = req.conversation_turns {
        next.conversation_turns = match turns {
            0 => None,
            n if (MIN_CONVERSATION_TURNS..=MAX_CONVERSATION_TURNS).contains(&n) => Some(n),
            _ => {
                errors.push(field(
                    "conversation_turns",
                    "out_of_range",
                    format!(
                        "Talking turns are none or {MIN_CONVERSATION_TURNS} to {MAX_CONVERSATION_TURNS}"
                    ),
                ));
                next.conversation_turns
            }
        };
        if next.conversation_turns != step.conversation_turns {
            changed.push("talking turns");
        }
    }
    edit_links(&reach, req, &mut flow, &mut errors, &mut changed);
    edit_talk_lines(&reach, req, &mut flow, &mut errors, &mut changed);
    if let Some(inputs) = &req.inputs {
        check_inputs(&reach, &flow, inputs, &mut errors);
        next.inputs = (!inputs.is_empty()).then(|| inputs.clone());
        if next.inputs != step.inputs {
            changed.push("inputs");
        }
    }
    // Turns only where the step's agents can talk, as the engine holds a conversation then.
    if next.conversation_turns.is_some() && req.conversation_turns.is_some_and(|n| n > 0) {
        let after = TurnRoundFlowEngine.compile_config_to_graph(&flow).ok();
        if after.is_none_or(|g| !can_converse(&g, &next)) {
            errors.push(field(
                "conversation_turns",
                "cannot_converse",
                "Talking turns need two agents of the step joined by a talk line, in a step that runs once with no loop",
            ));
        }
    }
    if changed.is_empty() && errors.is_empty() {
        errors.push(field("step", "nothing_to_change", "Nothing to change"));
    }
    if !errors.is_empty() {
        return Err(StepEditError::Invalid(errors));
    }
    // A removed handoff takes the step's narrowing of it along.
    if let Some(inputs) = next.inputs.as_mut() {
        let fed = feeders(&flow, &reach.members);
        inputs.retain(|i| i.source() == FLOW_INPUT_SOURCE || fed.contains(i.source()));
        if inputs.is_empty() {
            next.inputs = None;
        }
    }
    if let Some(slot) = flow.turns.iter_mut().find(|s| &s.id == step_id) {
        *slot = next.clone();
    }

    let mut out = session.clone();
    if let Some(snapshot) = out.launch_snapshot.as_mut() {
        snapshot.flow = flow;
        session_run_graph(snapshot).map_err(|e| {
            StepEditError::Invalid(vec![field(
                "step",
                "flow_invalid",
                format!("The flow would not run this way: {e}"),
            )])
        })?;
    }
    if let Some(t) = out.turns.iter_mut().find(|t| t.id == turn.id) {
        t.output_spec.requirement = match (next.optional, next.output_kind) {
            (Some(true), _) | (_, None) => TurnOutputRequirement::Optional,
            (Some(false) | None, Some(_)) => TurnOutputRequirement::Required,
        };
        t.output_spec.expected_kind = next.output_kind;
    }
    Ok(StepEdit {
        session: out,
        turn_id: turn.id.clone(),
        changed,
    })
}

/// What a launch would refuse in `after`'s flow and did not refuse in `before`'s: the errors of
/// [`validate_flow_diagnostics`] the change brings (an output kind no agent of the step makes, a
/// handoff into a port that does not take it), each with its field. A problem the flow had
/// already, such as a CLI uninstalled since the launch, is not the change's and holds nothing back.
#[must_use]
pub fn new_launch_problems(
    before: &Session,
    after: &Session,
    ctx: &ValidationContext<'_>,
) -> Vec<FieldValidationError> {
    let errors = |s: &Session| -> Vec<ValidationDiagnostic> {
        (s.launch_snapshot.as_ref())
            .and_then(|snap| session_run_graph(snap).ok())
            .map_or_else(Vec::new, |graph| {
                validate_flow_diagnostics(&graph, ctx).errors
            })
    };
    let key = |d: &ValidationDiagnostic| {
        let at = (d.node_id.clone(), d.edge_id.clone(), d.turn_id.clone());
        (d.code.clone(), d.message.clone(), at)
    };
    let had: BTreeSet<_> = errors(before).iter().map(key).collect();
    (errors(after).into_iter())
        .filter(|d| !had.contains(&key(d)))
        .map(|d| {
            let place = (d.node_id.as_ref().map(|id| format!("nodes.{id}")))
                .or_else(|| d.edge_id.as_ref().map(|id| format!("edges.{id}")))
                .or_else(|| d.turn_id.as_ref().map(|id| format!("turns.{id}")))
                .unwrap_or_else(|| "graph".to_owned());
            field(&place, &d.code, d.message)
        })
        .collect()
}

fn edit_output(
    reach: &Reach<'_>,
    req: &UpdateSessionStepRequest,
    next: &mut FlowTurnDef,
    errors: &mut Vec<FieldValidationError>,
    changed: &mut Vec<&'static str>,
) {
    if let Some(raw) = &req.output_name {
        // As the flow editor keeps it: cleaned, and no name when nothing is left.
        let cleaned = clean_output_name(raw);
        let name = (!cleaned.is_empty()).then_some(cleaned.as_str());
        let old = reach.step.output_name.as_deref();
        if old != name {
            let others = reach.steps.iter().filter(|s| s.id != reach.step.id);
            if let Some(twin) = name.and_then(|name| {
                others
                    .clone()
                    .find(|s| s.output_name.as_deref() == Some(name))
            }) {
                errors.push(field(
                    "output_name",
                    "duplicate_output_name",
                    format!(
                        "Step '{}' already names its output '{}'",
                        twin.title,
                        name.unwrap_or_default()
                    ),
                ));
            }
            let waits = |s: &&FlowTurnDef| {
                old.is_some_and(|old| {
                    (s.prerequisite_outputs.iter().flatten()).any(|p| p.as_str() == old)
                })
            };
            if let Some(waiter) = others.clone().find(waits) {
                errors.push(field(
                    "output_name",
                    "output_waited_for",
                    format!(
                        "Step '{}' waits for this output by its name; it keeps its name",
                        waiter.title
                    ),
                ));
            }
            next.output_name = name.map(str::to_owned);
            changed.push("output");
        }
    }
    if let Some(kind) = req
        .output_kind
        .filter(|k| reach.step.output_kind != Some(*k))
    {
        next.output_kind = Some(kind);
        changed.push("output");
    }
    if let Some(optional) = req
        .output_optional
        .filter(|o| (reach.step.optional == Some(true)) != *o)
    {
        next.optional = optional.then_some(true);
        changed.push("output");
    }
    changed.dedup();
}

fn edit_links(
    reach: &Reach<'_>,
    req: &UpdateSessionStepRequest,
    flow: &mut flow_contracts::FlowConfigFile,
    errors: &mut Vec<FieldValidationError>,
    changed: &mut Vec<&'static str>,
) {
    let touches = |c: &FlowConnectionDef| {
        reach.members.contains(&c.from_node) || reach.members.contains(&c.to_node)
    };
    // A handoff out of the step changes the step it feeds: that one must not have started.
    let target_free = |c: &FlowConnectionDef| {
        reach.members.contains(&c.to_node)
            || reach
                .node(&c.to_node)
                .is_none_or(|n| reach.steps_unstarted(n))
    };
    for id in req.remove_link_ids.iter().flatten() {
        let found = flow.connections.iter().position(|c| &c.id == id);
        match found.map(|i| (i, &flow.connections[i])) {
            Some((i, c)) if is_data_link(c) && touches(c) && target_free(c) => {
                flow.connections.remove(i);
            }
            Some((_, c)) if is_data_link(c) && touches(c) => errors.push(field(
                "remove_link_ids",
                "target_started",
                "The step it feeds has started; that handoff stays",
            )),
            Some(_) | None => errors.push(field(
                "remove_link_ids",
                "not_a_handoff",
                format!("'{id}' is not a handoff of this step"),
            )),
        }
        changed.push("handoffs");
    }
    for set in req.set_handoffs.iter().flatten() {
        let c = flow.connections.iter_mut().find(|c| c.id == set.link_id);
        match c {
            Some(c) if is_data_link(c) && touches(c) && target_free(c) => {
                c.handoff_mode =
                    (set.handoff_mode != HandoffMode::Brief).then_some(set.handoff_mode);
            }
            Some(_) | None => errors.push(field(
                "set_handoffs",
                "not_a_handoff",
                format!(
                    "'{}' is not a handoff of this step that may change",
                    set.link_id
                ),
            )),
        }
        changed.push("handoffs");
    }
    for add in req.add_links.iter().flatten() {
        match new_link(reach, flow, add) {
            Ok(link) => flow.connections.push(link),
            Err(e) => errors.push(e),
        }
        changed.push("handoffs");
    }
    changed.dedup();
}

/// The connection `add` asks for, or why it may not be.
fn new_link(
    reach: &Reach<'_>,
    flow: &flow_contracts::FlowConfigFile,
    add: &StepLinkAdd,
) -> Result<FlowConnectionDef, FieldValidationError> {
    let refuse = |code: &str, message: &str| field("add_links", code, message);
    let (Some(from), Some(to)) = (reach.node(&add.from_node), reach.node(&add.to_node)) else {
        return Err(refuse(
            "missing_node",
            "A node of that handoff is not in this flow",
        ));
    };
    let (from_in, to_in) = (
        reach.members.contains(&from.id),
        reach.members.contains(&to.id),
    );
    if from_in == to_in {
        return Err(refuse(
            "not_across",
            "A handoff joins this step with another step",
        ));
    }
    if matches!(from.kind, NodeKind::End {})
        || matches!(
            to.kind,
            NodeKind::Start {} | NodeKind::End {} | NodeKind::Input { .. }
        )
    {
        return Err(refuse("bad_end", "That node cannot take part in a handoff"));
    }
    let own = reach.step.order_index;
    if to_in {
        // Into the step: from what the session was given or from an earlier step.
        let from_input = matches!(from.kind, NodeKind::Start {} | NodeKind::Input { .. });
        if !from_input && reach.order_of(from).is_none_or(|o| o >= own) {
            return Err(refuse(
                "not_earlier",
                "A step only takes from a step before it",
            ));
        }
    } else {
        if reach.order_of(to).is_none_or(|o| o <= own) {
            return Err(refuse("not_later", "A step only feeds a step after it"));
        }
        if !reach.steps_unstarted(to) {
            return Err(refuse(
                "target_started",
                "The step it would feed has started",
            ));
        }
    }
    if !is_worker(to)
        && !matches!(
            to.kind,
            NodeKind::LoopController { .. } | NodeKind::Router { .. }
        )
    {
        return Err(refuse("bad_end", "That node cannot take a handoff"));
    }
    let twin = (flow.connections.iter())
        .any(|c| is_data_link(c) && c.from_node == from.id && c.to_node == to.id);
    if twin {
        return Err(refuse("duplicate", "That handoff is already there"));
    }
    let Some((from_port, to_port)) = link_ports(from, to) else {
        return Err(refuse(
            "no_ports",
            "No output of the one fits an input of the other",
        ));
    };
    let taken: BTreeSet<String> = flow.connections.iter().map(|c| c.id.clone()).collect();
    Ok(FlowConnectionDef {
        id: fresh_id(&format!("link-{}-{}", from.id, to.id), &taken),
        from_node: from.id.clone(),
        from_port,
        to_node: to.id.clone(),
        to_port,
        kind: EdgeKind::Forward,
        interaction: EdgeInteraction::OutputHandoff,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: add.handoff_mode.filter(|m| *m != HandoffMode::Brief),
    })
}

fn edit_talk_lines(
    reach: &Reach<'_>,
    req: &UpdateSessionStepRequest,
    flow: &mut flow_contracts::FlowConfigFile,
    errors: &mut Vec<FieldValidationError>,
    changed: &mut Vec<&'static str>,
) {
    let inside = |a: &NodeId, b: &NodeId| reach.members.contains(a) && reach.members.contains(b);
    let step = &reach.step.id;
    for id in req.remove_talk_line_ids.iter().flatten() {
        let lines = flow.talk_lines.get_or_insert_with(Vec::new);
        let line = lines.iter().position(|l| &l.id == id);
        let edge = (flow.connections.iter())
            .position(|c| &c.id == id && c.interaction == EdgeInteraction::Conversation);
        match (line.and_then(|i| lines.get_mut(i).map(|l| (i, l))), edge) {
            (Some((i, l)), _) if inside(&l.from_node, &l.to_node) => {
                // A line of this step goes; one the step shares with others is off here only.
                if l.turn_id.as_ref() == Some(step) || !shared(reach, l) {
                    lines.remove(i);
                } else {
                    set_off_in(l, step, true);
                }
            }
            (None, Some(i))
                if (flow.connections.get(i)).is_some_and(|c| inside(&c.from_node, &c.to_node)) =>
            {
                flow.connections.remove(i);
            }
            (Some(_) | None, Some(_) | None) => errors.push(field(
                "remove_talk_line_ids",
                "not_a_talk_line",
                format!("'{id}' is not a talk line between this step's agents"),
            )),
        }
        if flow.talk_lines.as_ref().is_some_and(Vec::is_empty) {
            flow.talk_lines = None;
        }
        changed.push("talk lines");
    }
    for add in req.add_talk_lines.iter().flatten() {
        if let Err(e) = add_talk_line(reach, flow, add) {
            errors.push(e);
        }
        changed.push("talk lines");
    }
    changed.dedup();
}

/// Whether either end of `line` works in a step other than this one.
fn shared(reach: &Reach<'_>, line: &FlowTalkLineDef) -> bool {
    [&line.from_node, &line.to_node].into_iter().any(|id| {
        (reach.node(id)).is_some_and(|n| node_steps(n).iter().any(|s| *s != &reach.step.id))
    })
}

/// Whether `line` lets its two agents talk in `step`.
fn talks_in(line: &FlowTalkLineDef, step: &StepId) -> bool {
    let scoped = line.turn_id.as_ref().is_none_or(|t| t == step);
    let over = (line.step_overrides.iter().flatten()).find(|o| &o.turn_id == step);
    scoped
        && over
            .and_then(|o| o.enabled)
            .unwrap_or(line.enabled != Some(false))
}

/// Turns `line` off (or back on) in `step` only.
fn set_off_in(line: &mut FlowTalkLineDef, step: &StepId, off: bool) {
    let overrides = line.step_overrides.get_or_insert_with(Vec::new);
    match overrides.iter_mut().find(|o| &o.turn_id == step) {
        Some(o) => o.enabled = off.then_some(false),
        None if off => overrides.push(flow_contracts::TalkLineStepOverride {
            turn_id: step.clone(),
            enabled: Some(false),
            max_messages: None,
        }),
        None => {}
    }
    overrides.retain(|o| o.enabled.is_some() || o.max_messages.is_some());
    if overrides.is_empty() {
        line.step_overrides = None;
    }
}

/// Who may speak to whom on a line from `from` to `to` that runs `direction`.
fn talks(from: &NodeId, to: &NodeId, direction: TalkDirection) -> BTreeSet<(NodeId, NodeId)> {
    let (ab, ba) = ((from.clone(), to.clone()), (to.clone(), from.clone()));
    match direction {
        TalkDirection::TwoWay => [ab, ba].into_iter().collect(),
        TalkDirection::OneWay => [ab].into_iter().collect(),
        TalkDirection::Reverse => [ba].into_iter().collect(),
    }
}

/// [`talks`] of `line`, two-way when it names no direction.
fn line_talks(line: &FlowTalkLineDef) -> BTreeSet<(NodeId, NodeId)> {
    let direction = line.direction.unwrap_or(TalkDirection::TwoWay);
    talks(&line.from_node, &line.to_node, direction)
}

/// Lets the two agents of `add` talk: a line between them that is off in the step is turned on,
/// else a new line of the step is drawn.
fn add_talk_line(
    reach: &Reach<'_>,
    flow: &mut flow_contracts::FlowConfigFile,
    add: &StepTalkAdd,
) -> Result<(), FieldValidationError> {
    let refuse = |code: &str, message: &str| field("add_talk_lines", code, message);
    let agent = |id: &NodeId| {
        reach.members.contains(id)
            && (reach.node(id)).is_some_and(|n| matches!(n.kind, NodeKind::Agent { .. }))
    };
    if add.from_node == add.to_node || !agent(&add.from_node) || !agent(&add.to_node) {
        return Err(refuse(
            "not_two_agents",
            "A talk line joins two different agents of this step",
        ));
    }
    let step = &reach.step.id;
    let same = |a: &NodeId, b: &NodeId| {
        (a == &add.from_node && b == &add.to_node) || (a == &add.to_node && b == &add.from_node)
    };
    let lined = (flow.talk_lines.iter().flatten())
        .any(|l| same(&l.from_node, &l.to_node) && talks_in(l, step));
    let edged = (flow.connections.iter())
        .any(|c| c.interaction == EdgeInteraction::Conversation && same(&c.from_node, &c.to_node));
    if lined || edged {
        return Err(refuse("duplicate", "Those two agents can already talk"));
    }
    let taken: BTreeSet<String> = (flow.talk_lines.iter().flatten())
        .map(|l| l.id.clone())
        .chain(flow.connections.iter().map(|c| c.id.clone()))
        .collect();
    let direction = add.direction.unwrap_or(TalkDirection::TwoWay);
    let wanted = talks(&add.from_node, &add.to_node, direction);
    let others: Vec<&StepId> = (reach.steps.iter())
        .map(|s| &s.id)
        .filter(|id| *id != step)
        .collect();
    let lines = flow.talk_lines.get_or_insert_with(Vec::new);
    // A line between them that is off here comes back on, in this step only. One that talks the
    // other way, and talks in another step, stays as it is there: a line of this step is drawn.
    let off = (lines.iter_mut()).find(|l| {
        same(&l.from_node, &l.to_node)
            && l.turn_id.as_ref().is_none_or(|t| t == step)
            && (line_talks(l) == wanted || !others.iter().any(|o| talks_in(l, o)))
    });
    if let Some(line) = off {
        let on_elsewhere: Vec<&StepId> = others
            .iter()
            .copied()
            .filter(|o| talks_in(line, o))
            .collect();
        if line.enabled == Some(false) {
            line.enabled = None;
            // The steps it was off in keep it off; those it was on in keep it on.
            for other in others.iter().filter(|o| !on_elsewhere.contains(o)) {
                set_off_in(line, other, true);
            }
        }
        set_off_in(line, step, false);
        if line_talks(line) != wanted {
            (line.from_node, line.to_node) = (add.from_node.clone(), add.to_node.clone());
            line.direction = Some(direction);
        }
        return Ok(());
    }
    lines.push(FlowTalkLineDef {
        id: fresh_id(&format!("talk_{}_{}", add.from_node, add.to_node), &taken),
        from_node: add.from_node.clone(),
        to_node: add.to_node.clone(),
        direction: Some(direction),
        turn_id: Some(step.clone()),
        enabled: None,
        max_messages: None,
        purpose: None,
        step_overrides: None,
    });
    Ok(())
}

/// Each entry narrows what the session was asked or the output of a node that hands over to the
/// step, once.
fn check_inputs(
    reach: &Reach<'_>,
    flow: &flow_contracts::FlowConfigFile,
    inputs: &[StepInputDef],
    errors: &mut Vec<FieldValidationError>,
) {
    let fed = feeders(flow, &reach.members);
    let mut seen = BTreeSet::new();
    for input in inputs {
        let source = input.source();
        if !seen.insert(source) {
            errors.push(field(
                "inputs",
                "duplicate_source",
                format!("'{source}' is narrowed twice"),
            ));
        } else if source != FLOW_INPUT_SOURCE && !fed.contains(source) {
            errors.push(field(
                "inputs",
                "not_in_reach",
                format!("Nothing from '{source}' reaches this step"),
            ));
        }
        if let StepInputDef::SelectedFields { fields, .. } = input {
            if fields.is_empty() {
                errors.push(field(
                    "inputs",
                    "no_fields",
                    format!("Name at least one field of '{source}'"),
                ));
            } else if fields.iter().any(|f| f.trim().is_empty() || f.trim() != f) {
                errors.push(field(
                    "inputs",
                    "blank_field",
                    format!("A field of '{source}' is blank or has spaces around it"),
                ));
            }
        }
    }
}

#[cfg(test)]
#[path = "step_edit_tests.rs"]
mod tests;

//! Checks of flow steps, the nodes that run another flow (NESTED-02, HANDOVER-02).
//!
//! [`flow_uses`] lists the flows a flow runs. [`validate_subflow_tree`] reads the tree they make
//! from a top flow down: no flow inside itself, at most [`MAX_CHILD_DEPTH`] levels, at most
//! `MAX_TREE_FLOWS` different flows, every flow found and able to return what its step needs.
//! [`subflow_node_problems`] holds the rules of a flow step inside its own graph, which
//! `validate_flow_diagnostics` reports: what it hands its flow names a node of its own step or of
//! an earlier one, also when the graph is one step's slice of a session flow.
//!
//! Pure functions over immutable data: the caller hands every flow a tree may name through a
//! lookup. Each `(flow, pinned version)` of a tree is read once, so a circle the lookup hides or
//! a wide tree still ends after at most `MAX_TREE_FLOWS + 1` flows.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    AgentId, AgentProfile, CONTEXT_NAME_MAX_CHARS, ContextRef, FLOW_RETURNS_MAX, FlowConfigFile,
    FlowGraph, FlowId, FlowInterfaceDef, FlowNode, FlowSubFlowBindingDef, MAX_CHILD_DEPTH,
    MAX_GIVEN_BINDINGS, MAX_TREE_FLOWS, NodeId, NodeKind, OutputContract, OutputKind,
    RESERVED_HANDOVER_FIELDS, SUBFLOW_GIVEN_VALUE_MAX_BYTES, SUBFLOW_INPUT_TEMPLATE_MAX_CHARS,
    StepId, SubFlowGiven, SubFlowGivenValue, ValidationDiagnostic, ValidationSeverity,
    projects_agents::DataFieldDef,
};

use crate::{
    agent_profile_rules::{is_valid_data_field_name, validate_data_fields},
    flow_context::{
        ContextRefCheck, ContextRefProblem, check_context_ref_with_takes, context_ref_problem_text,
        node_contracts, parse_context_ref,
    },
    handover::{
        BROKEN_RETURN_REF, MISSING_REQUIRED_GIVEN, declared_returns, is_card_flow, step_breakages,
        template_names,
    },
};

/// The sentence of a talk line that ends in a flow step.
pub const TALK_LINE_INTO_SUBFLOW: &str =
    "A talk line cannot end in a flow step: nobody asks a flow.";

/// One flow a flow runs: the flow step's node, the flow and the version it is pinned to
/// (`None`: the flow as it is when the top session starts).
pub type FlowUse<'a> = (&'a NodeId, &'a FlowId, Option<NonZeroU32>);

type FlowKey<'a> = (&'a FlowId, Option<NonZeroU32>);

fn enabled_steps(flow: &FlowConfigFile) -> impl Iterator<Item = &FlowSubFlowBindingDef> {
    (flow.subflow_nodes.iter().flatten()).filter(|s| s.enabled != Some(false))
}

/// The flows `flow` runs: one per enabled flow step, in the order of the file.
#[must_use]
pub fn flow_uses(flow: &FlowConfigFile) -> Vec<FlowUse<'_>> {
    enabled_steps(flow)
        .map(|s| (&s.node_id, &s.flow_id, s.pinned_version))
        .collect()
}

/// At most [`CONTEXT_NAME_MAX_CHARS`] characters of `text`, trimmed, for a sentence.
fn shown(text: &str) -> &str {
    let text = text.trim();
    text.char_indices()
        .nth(CONTEXT_NAME_MAX_CHARS)
        .map_or(text, |(at, _)| &text[..at])
}

/// A label or title for a sentence, the id when it is empty.
fn named<'s>(text: &'s str, id: &'s str) -> &'s str {
    Some(shown(text)).filter(|s| !s.is_empty()).unwrap_or(id)
}

fn flow_name(flow: &FlowConfigFile) -> &str {
    named(&flow.name, flow.flow_id.as_str())
}

fn diagnostic(
    code: &str,
    message: String,
    node: Option<&NodeId>,
    turn: Option<&StepId>,
) -> ValidationDiagnostic {
    ValidationDiagnostic {
        severity: ValidationSeverity::Error,
        code: code.to_owned(),
        message,
        node_id: node.cloned(),
        edge_id: None,
        turn_id: turn.cloned(),
        loop_id: None,
    }
}

/// What the last step of `flow` may return. The last step is the one with the highest
/// `order_index`, the one listed last among equals. It returns the kind it declares, else a
/// kind one of its enabled agents, code nodes or flow steps returns (`Any` when an agent's is
/// unknown). Nothing when the flow has no step.
fn last_step_kinds(flow: &FlowConfigFile) -> Vec<OutputKind> {
    let last = (flow.turns.iter().enumerate()).max_by_key(|(at, step)| (step.order_index, *at));
    let Some((_, last)) = last else {
        return Vec::new();
    };
    if let Some(kind) = last.output_kind {
        return vec![kind];
    }
    let here = |step: Option<&StepId>| step == Some(&last.id);
    let agents = (flow.agents.iter().filter(|a| a.enabled != Some(false))).filter_map(|a| match a
        .turn_tasks
        .iter()
        .flatten()
        .find(|t| here(Some(&t.turn_id)))
    {
        Some(task) => Some(task.output_kind.or(a.output_kind)),
        None => here(a.turn_id.as_ref()).then_some(a.output_kind),
    });
    let code = (flow.code_nodes.iter().flatten())
        .filter(|c| c.enabled != Some(false) && here(c.turn_id.as_ref()))
        .map(|c| Some(c.output_kind));
    let steps = enabled_steps(flow)
        .filter(|s| here(s.turn_id.as_ref()))
        .map(|s| Some(s.output_kind));
    (agents.chain(code).chain(steps))
        .map(|kind| kind.unwrap_or(OutputKind::Any))
        .collect()
}

/// Whether a flow step that runs `flow` can return as `want`. A flow that works cards never gives
/// a verdict or cards; one that declares returns gives data, and cards when it returns `cards`;
/// any flow gives what its last step returns, and a flow that makes assets fills a place for
/// code: its files are work in the folder.
#[must_use]
pub fn return_kind_ok(flow: &FlowConfigFile, want: OutputKind) -> bool {
    let declared = declared_returns(flow.interface.as_deref());
    if is_card_flow(&flow.turns) {
        return !matches!(want, OutputKind::Verdict | OutputKind::Cards);
    }
    let gives = |k: OutputKind| {
        k == OutputKind::Any || k == want || (want == OutputKind::Code && k == OutputKind::Asset)
    };
    want == OutputKind::Any
        || (want == OutputKind::Data && !declared.is_empty())
        || (want == OutputKind::Cards && declared.iter().any(|r| r.name == "cards"))
        || last_step_kinds(flow).into_iter().any(gives)
}

struct Tree<'a, 'l> {
    load: &'l dyn Fn(&FlowId, Option<NonZeroU32>) -> Option<&'a FlowConfigFile>,
    /// The flows from the top down to the one being read, by the id they were asked for by.
    path: Vec<(&'a FlowId, &'a FlowConfigFile)>,
    /// Every flow a step runs, read or being read.
    seen: BTreeSet<FlowKey<'a>>,
    /// The levels of flows below each flow read to its end.
    levels: BTreeMap<FlowKey<'a>, u32>,
    /// More than `MAX_TREE_FLOWS` flows: nothing more is read.
    full: bool,
    found: Vec<ValidationDiagnostic>,
}

impl<'a> Tree<'a, '_> {
    fn report(&mut self, code: &str, message: String, node: &NodeId) {
        self.found.push(diagnostic(code, message, Some(node), None));
    }

    /// The levels of flows `step` makes, a step of the flow at the end of the path: its flow
    /// and the deepest line below it, or 0 when its flow is not read. Problems are reported on
    /// `entry`, the top flow's step they are found under.
    fn step(&mut self, step: &'a FlowSubFlowBindingDef, entry: &'a NodeId) -> u32 {
        let Some(&(own, parent)) = self.path.last() else {
            return 0;
        };
        if &step.flow_id == own {
            let message = "A step cannot run its own flow.".to_owned();
            self.report("subflow_self_cycle", message, entry);
            return 0;
        }
        if let Some(at) = self.path.iter().position(|(id, _)| *id == &step.flow_id) {
            let name = |i: usize| self.path.get(i).map_or("", |(_, f)| flow_name(f));
            let (outer, inner) = (name(at), name(at + 1));
            let message = format!(
                "'{outer}' runs '{inner}', which runs '{outer}' again: a flow cannot contain itself."
            );
            self.report("subflow_cycle", message, entry);
            return 0;
        }
        let Some(target) = (self.load)(&step.flow_id, step.pinned_version) else {
            let message = format!(
                "The flow '{}' that '{}' runs was not found.",
                shown(step.flow_id.as_str()),
                named(&step.label, step.node_id.as_str())
            );
            self.report("subflow_target_missing", message, entry);
            return 0;
        };
        if !return_kind_ok(target, step.output_kind) {
            let message = format!(
                "'{}' cannot return {:?}, which this place needs.",
                flow_name(target),
                step.output_kind
            );
            self.report("subflow_output_mismatch", message, entry);
        }
        let (label, to) = (named(&step.label, step.node_id.as_str()), flow_name(target));
        for (code, name) in step_breakages(parent, step, target) {
            let message = match code {
                MISSING_REQUIRED_GIVEN => {
                    format!("'{label}' does not hand '{name}', which '{to}' requires.")
                }
                BROKEN_RETURN_REF => {
                    format!("This flow reads '{name}' of '{label}': '{to}' does not return it.")
                }
                _ => continue,
            };
            self.report(code, message, entry);
        }
        let key = (&step.flow_id, step.pinned_version);
        if !self.seen.insert(key) {
            return 1 + self.levels.get(&key).copied().unwrap_or(0);
        }
        if self.seen.len() > MAX_TREE_FLOWS {
            self.full = true;
            let message = format!(
                "This flow runs more than {MAX_TREE_FLOWS} different flows inside it; at most {MAX_TREE_FLOWS} are allowed."
            );
            self.report("subflow_tree_too_large", message, entry);
            return 1;
        }
        self.path.push((&step.flow_id, target));
        let mut deepest = 0;
        for inner in enabled_steps(target) {
            if self.full {
                break;
            }
            deepest = deepest.max(self.step(inner, entry));
        }
        self.path.pop();
        self.levels.insert(key, deepest);
        1 + deepest
    }
}

/// Every problem of the tree of flows below `top`, each reported on the step of `top` it is
/// found under: a step that runs its own flow (`subflow_self_cycle`), a flow that runs itself
/// through others (`subflow_cycle`), more than [`MAX_CHILD_DEPTH`] levels (`subflow_max_depth`),
/// more than `MAX_TREE_FLOWS` different flows (`subflow_tree_too_large`), a flow `load` does not
/// find (`subflow_target_missing`) and a flow whose last step cannot return what its step needs
/// (`subflow_output_mismatch`). `load` finds a flow by id and pinned version.
#[must_use]
pub fn validate_subflow_tree<'a>(
    top: &'a FlowConfigFile,
    load: &dyn Fn(&FlowId, Option<NonZeroU32>) -> Option<&'a FlowConfigFile>,
) -> Vec<ValidationDiagnostic> {
    let mut tree = Tree {
        load,
        path: vec![(&top.flow_id, top)],
        seen: BTreeSet::new(),
        levels: BTreeMap::new(),
        full: false,
        found: Vec::new(),
    };
    let mut deepest: Option<(u32, &NodeId)> = None;
    for step in enabled_steps(top) {
        if tree.full {
            break;
        }
        let levels = tree.step(step, &step.node_id);
        if levels > deepest.map_or(MAX_CHILD_DEPTH, |(n, _)| n) {
            deepest = Some((levels, &step.node_id));
        }
    }
    if let Some((n, node)) = deepest {
        let message =
            format!("This flow nests {n} levels of flows; at most {MAX_CHILD_DEPTH} are allowed.");
        tree.report("subflow_max_depth", message, node);
    }
    tree.found
}

/// The values each enabled flow step of `top` hands that its flow does not take
/// (`subflow_unknown_given`): warnings, the flow reads none of them. A flow `load` does not find
/// is [`validate_subflow_tree`]'s.
#[must_use]
pub fn subflow_given_warnings<'a>(
    top: &'a FlowConfigFile,
    load: &dyn Fn(&FlowId, Option<NonZeroU32>) -> Option<&'a FlowConfigFile>,
) -> Vec<ValidationDiagnostic> {
    let mut found = Vec::new();
    for step in enabled_steps(top) {
        let Some(target) = load(&step.flow_id, step.pinned_version) else {
            continue;
        };
        let takes = target.interface.as_deref().map_or(&[][..], |i| &i.takes);
        let (label, to) = (named(&step.label, step.node_id.as_str()), flow_name(target));
        let mut seen = BTreeSet::new();
        for given in step.given_bindings.iter().flatten() {
            let name = given.name.as_str();
            if takes.iter().any(|t| t.name == name) || !seen.insert(name) {
                continue;
            }
            let message = format!(
                "'{label}' hands '{}', which '{to}' does not take.",
                shown(name)
            );
            let (node, turn) = (Some(&step.node_id), step.turn_id.as_ref());
            let mut warning = diagnostic("subflow_unknown_given", message, node, turn);
            warning.severity = ValidationSeverity::Warning;
            found.push(warning);
        }
    }
    found
}

/// Why the text of a name of a flow's context cannot be read there, if it cannot: `contracts` say
/// what its nodes return, `takes` what it takes.
fn ref_problem(
    text: &str,
    contracts: &BTreeMap<NodeId, OutputContract>,
    takes: &[DataFieldDef],
) -> Option<ContextRefProblem> {
    match parse_context_ref(text) {
        Err(problem) => Some(problem),
        Ok(name) => match check_context_ref_with_takes(&name, contracts, takes) {
            ContextRefCheck::Refused(problem) => Some(problem),
            ContextRefCheck::Known | ContextRefCheck::Unchecked => None,
        },
    }
}

/// What is wrong with what a flow takes and returns, as codes and sentences: a bad value it takes
/// (`flow_takes_invalid`), too many returns (`flow_returns_too_many`), a return named unlike a
/// field (`flow_return_name_invalid`), like what every flow step returns
/// (`flow_return_name_reserved`) or twice (`flow_return_duplicate`), or read from a name of the
/// flow context that cannot be read (`flow_return_source_invalid`; `contracts` of its nodes).
#[must_use]
pub fn interface_problems(
    interface: &FlowInterfaceDef,
    contracts: &BTreeMap<NodeId, OutputContract>,
) -> Vec<(&'static str, String)> {
    let mut found = Vec::new();
    if !interface.takes.is_empty() {
        for problem in validate_data_fields(&interface.takes) {
            let message = format!("What this flow takes: {}", problem.message);
            found.push(("flow_takes_invalid", message));
        }
    }
    if interface.returns.len() > FLOW_RETURNS_MAX {
        let too_many = format!("This flow returns more than {FLOW_RETURNS_MAX} values.");
        return vec![("flow_returns_too_many", too_many)];
    }
    let mut names = BTreeSet::new();
    for one in &interface.returns {
        let (name, raw) = (shown(&one.name), one.name.as_str());
        let named_wrong = if !is_valid_data_field_name(raw) {
            Some(("flow_return_name_invalid", "it is not a field name"))
        } else if RESERVED_HANDOVER_FIELDS.contains(&raw) {
            Some(("flow_return_name_reserved", "every flow step returns it"))
        } else {
            (!names.insert(raw)).then_some(("flow_return_duplicate", "it is returned twice"))
        };
        if let Some((code, why)) = named_wrong {
            found.push((code, format!("This flow returns '{name}': {why}.")));
        }
        if let Some(problem) = ref_problem(&one.source, contracts, &interface.takes) {
            let text = context_ref_problem_text(&problem, &one.source);
            let message = format!("This flow returns '{name}': {text}.");
            found.push(("flow_return_source_invalid", message));
        }
    }
    found
}

/// What one flow step may read: the names `contracts` and `takes` allow ([`ref_problem`]), of
/// the nodes of `flow` that run in `own`, its step, or in an earlier one (`ranks`).
struct Reads<'a> {
    contracts: &'a BTreeMap<NodeId, OutputContract>,
    takes: &'a [DataFieldDef],
    flow: &'a FlowGraph,
    ranks: &'a BTreeMap<&'a StepId, (u32, usize)>,
    own: Option<&'a StepId>,
}

impl Reads<'_> {
    /// Why the name `text` cannot be read here, if it cannot: it is no name, it points at
    /// nothing, or at a node of a later step, which has returned nothing yet.
    fn problem(&self, text: &str) -> Option<String> {
        if let Some(problem) = ref_problem(text, self.contracts, self.takes) {
            return Some(context_ref_problem_text(&problem, text));
        }
        let Ok(ContextRef::Node { node_id, .. }) = parse_context_ref(text) else {
            return None;
        };
        let node = self.flow.nodes.iter().find(|n| n.id == node_id)?;
        let theirs = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref())?;
        let (at, mine) = (self.ranks.get(theirs)?, self.ranks.get(self.own?)?);
        let steps = self.flow.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
        let step = steps
            .iter()
            .find(|s| &s.id == theirs)
            .filter(|_| at > mine)?;
        Some(format!(
            "'{}' runs in a later step, '{}', so it has returned nothing yet",
            shown(node_id.as_str()),
            named(&step.title, step.id.as_str())
        ))
    }
}

/// Where each step of `graph` runs: by `order_index`, among equals in the order of the file.
fn step_ranks(graph: &FlowGraph) -> BTreeMap<&StepId, (u32, usize)> {
    let steps = graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
    (steps.iter().enumerate())
        .map(|(at, s)| (&s.id, (s.order_index, at)))
        .collect()
}

/// What is wrong with the values a flow step hands its flow, each sentence after the step's
/// name: too many, a name the flow cannot read or names twice, a text too long, or a name of
/// the flow context that cannot be read where the step runs ([`Reads::problem`]).
fn given_problems(given: &[SubFlowGiven], reads: &Reads<'_>) -> Vec<String> {
    if given.len() > MAX_GIVEN_BINDINGS {
        let n = given.len();
        return vec![format!(
            "hands {n} values to its flow; at most {MAX_GIVEN_BINDINGS} are allowed."
        )];
    }
    let (mut names, mut found) = (BTreeSet::new(), Vec::new());
    for one in given {
        let name = shown(&one.name);
        if !is_valid_data_field_name(&one.name) {
            found.push(format!(
                "hands a value named '{name}': a name has small letters, digits and _ only."
            ));
        } else if !names.insert(one.name.as_str()) {
            found.push(format!("hands '{name}' twice."));
        }
        match &one.value {
            SubFlowGivenValue::Text { text } if text.len() > SUBFLOW_GIVEN_VALUE_MAX_BYTES => {
                found.push(format!(
                    "hands '{name}' a text longer than {SUBFLOW_GIVEN_VALUE_MAX_BYTES} bytes."
                ));
            }
            SubFlowGivenValue::Text { .. } => {}
            SubFlowGivenValue::Context { source } => {
                if let Some(text) = reads.problem(source) {
                    found.push(format!("hands '{name}': {text}."));
                }
            }
        }
    }
    found
}

/// The rules of each enabled flow step of `graph` inside its own graph: its step allows a flow
/// inside it (`step_disallows_subflow`), the text it hands its flow is at most
/// [`SUBFLOW_INPUT_TEMPLATE_MAX_CHARS`] characters (`subflow_input_too_long`) with each `{name}`
/// readable (`subflow_input_ref_invalid`) and the values it hands its flow can be read
/// (`subflow_given_invalid`); then [`interface_problems`]. A name reads a node of `flow`, the
/// whole flow `graph` is a step of (`graph` itself for a whole flow), that runs in the flow
/// step's own step or an earlier one. `disabled` says which nodes are off.
#[must_use]
pub fn subflow_node_problems(
    graph: &FlowGraph,
    flow: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> Vec<ValidationDiagnostic> {
    let steps = graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
    let interface = graph.ui_meta.as_ref().and_then(|m| m.interface.as_deref());
    let takes = interface.map_or(&[][..], |i| &i.takes);
    // A slice's own nodes as it runs them, over the nodes of the rest of its flow.
    let mut contracts = node_contracts(flow, agents, disabled);
    if !std::ptr::eq(graph, flow) {
        contracts.extend(node_contracts(graph, agents, disabled));
    }
    let ranks = step_ranks(flow);
    let mut found = Vec::new();
    for node in graph.nodes.iter().filter(|n| !disabled(n)) {
        let NodeKind::SubFlow {
            input_template,
            given_bindings,
            ..
        } = &node.kind
        else {
            continue;
        };
        let name = named(&node.label, node.id.as_str());
        let turn = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref());
        let reads = Reads {
            contracts: &contracts,
            takes,
            flow,
            ranks: &ranks,
            own: turn,
        };
        let mut report = |code: &str, message: String| {
            found.push(diagnostic(code, message, Some(&node.id), turn));
        };
        if let Some(step) = turn.and_then(|id| steps.iter().find(|s| &s.id == id))
            && step.allow_subflow == Some(false)
        {
            let title = named(&step.title, step.id.as_str());
            let message = format!("'{title}' does not allow a flow inside it.");
            report("step_disallows_subflow", message);
        }
        let long = |text: &String| text.chars().nth(SUBFLOW_INPUT_TEMPLATE_MAX_CHARS).is_some();
        if input_template.as_ref().is_some_and(long) {
            let message = format!(
                "The text '{name}' hands its flow is longer than {SUBFLOW_INPUT_TEMPLATE_MAX_CHARS} characters."
            );
            report("subflow_input_too_long", message);
        } else {
            for (_, _, text) in template_names(input_template.as_deref().unwrap_or_default()) {
                if let Some(why) = reads.problem(text) {
                    let message = format!("'{name}' hands its flow '{{{}}}': {why}.", shown(text));
                    report("subflow_input_ref_invalid", message);
                }
            }
        }
        let given = given_bindings.as_deref().unwrap_or(&[]);
        for problem in given_problems(given, &reads) {
            report("subflow_given_invalid", format!("'{name}' {problem}"));
        }
    }
    let problems = interface.map(|i| interface_problems(i, &contracts));
    for (code, message) in problems.unwrap_or_default() {
        found.push(diagnostic(code, message, None, None));
    }
    found
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        collections::{BTreeMap, BTreeSet},
        num::NonZeroU32,
    };

    use flow_contracts::{FlowConfigFile, FlowEngineBackend as _, FlowId, ValidationSeverity};
    use serde::Deserialize;
    use serde_json::{Map, Value, json};

    use super::*;
    use crate::{
        default_flow_engine,
        flow_validation::{
            ValidationContext, validate_flow_diagnostics, validate_step_diagnostics,
        },
        session_engine::slice_compiler::compile_turn_slice,
    };

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// Read at build time: the cases run with no file, store or clock.
    const CASES: &str = include_str!("../../../tests/fixtures/subflow-validation-cases.json");

    #[derive(Deserialize)]
    struct Fixture {
        defaults: Defaults,
        graph_codes: Vec<String>,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Defaults {
        flow: Map<String, Value>,
        step: Map<String, Value>,
        node: Map<String, Value>,
    }

    #[derive(Deserialize)]
    struct Case {
        about: String,
        root: String,
        flows: BTreeMap<String, Map<String, Value>>,
        uses: Option<Vec<(String, String, Option<u32>)>>,
        #[serde(default)]
        tree: Vec<Found>,
        #[serde(default)]
        graph: Vec<Found>,
        warnings: Option<Vec<Found>>,
    }

    #[derive(Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
    struct Found {
        code: String,
        node_id: String,
        message: String,
    }

    fn found<'d>(diagnostics: impl IntoIterator<Item = &'d ValidationDiagnostic>) -> Vec<Found> {
        let mut found: Vec<Found> = (diagnostics.into_iter())
            .map(|d| Found {
                code: d.code.clone(),
                node_id: d
                    .node_id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                message: d.message.clone(),
            })
            .collect();
        found.sort();
        found
    }

    /// A flow of a case, as the fixture's `about` says.
    fn expand(defaults: &Defaults, key: &str, own: Value) -> serde_json::Result<FlowConfigFile> {
        let id = key.split('@').next().unwrap_or(key);
        let mut flow = defaults.flow.clone();
        flow.insert("flow_id".into(), json!(id));
        flow.insert("name".into(), json!(id));
        flow.extend(own.as_object().cloned().unwrap_or_default());
        let lists = [
            ("turns", &defaults.step, "id", "title"),
            ("agents", &defaults.node, "node_id", "label"),
            ("subflow_nodes", &defaults.node, "node_id", "label"),
        ];
        for (list, fill, id_field, name_field) in lists {
            let items = flow.get_mut(list).and_then(Value::as_array_mut);
            for item in items.into_iter().flatten().filter_map(Value::as_object_mut) {
                let name = item.get(id_field).cloned().unwrap_or(Value::Null);
                item.entry(name_field).or_insert(name);
                for (field, value) in fill {
                    item.entry(field.clone()).or_insert_with(|| value.clone());
                }
            }
        }
        serde_json::from_value(Value::Object(flow))
    }

    /// What `validate_flow_diagnostics` finds in `flow` with a code of `codes`.
    fn graph_found(flow: &FlowConfigFile, codes: &[String]) -> TestResult<Vec<Found>> {
        let (agents, harnesses, installed, off) = (
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeSet::new(),
            BTreeSet::new(),
        );
        let ctx = ValidationContext {
            agents: &agents,
            harnesses: &harnesses,
            installed_harnesses: &installed,
            disabled_nodes: &off,
        };
        let graph = default_flow_engine().compile_config_to_graph(flow)?;
        let all = validate_flow_diagnostics(&graph, &ctx);
        Ok(found(
            (all.errors.iter().chain(&all.warnings)).filter(|d| codes.contains(&d.code)),
        ))
    }

    #[test]
    fn every_shared_flow_step_case_holds() -> TestResult {
        let fixture: Fixture = serde_json::from_str(CASES)?;
        assert!(fixture.cases.len() >= 10);
        for mut case in fixture.cases {
            let about = &case.about;
            let mut flows = BTreeMap::new();
            for (key, own) in &case.flows {
                let own = Value::Object(own.clone());
                flows.insert(key.clone(), expand(&fixture.defaults, key, own)?);
            }
            let root = flows.get(&case.root).ok_or("the case has no root flow")?;
            let load = |id: &FlowId, version: Option<NonZeroU32>| {
                let pinned = version.and_then(|v| flows.get(&format!("{id}@{v}")));
                pinned.or_else(|| flows.get(id.as_str()))
            };
            let tree = validate_subflow_tree(root, &load);
            assert!(tree.iter().all(|d| d.severity == ValidationSeverity::Error));
            case.tree.sort();
            assert_eq!(found(&tree), case.tree, "tree: {about}");
            let warnings = subflow_given_warnings(root, &load);
            assert!(
                warnings
                    .iter()
                    .all(|d| d.severity == ValidationSeverity::Warning)
            );
            if let Some(want) = &mut case.warnings {
                want.sort();
                assert_eq!(&found(&warnings), want, "warnings: {about}");
            }
            case.graph.sort();
            let graph = graph_found(root, &fixture.graph_codes)?;
            assert_eq!(graph, case.graph, "graph: {about}");
            if let Some(uses) = &case.uses {
                let listed: Vec<_> = (flow_uses(root).into_iter())
                    .map(|(n, f, v)| (n.to_string(), f.to_string(), v.map(NonZeroU32::get)))
                    .collect();
                assert_eq!(&listed, uses, "uses: {about}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_flow_step_hands_its_flow_a_bounded_text_and_bounded_values() -> TestResult {
        let fixture: Fixture = serde_json::from_str(CASES)?;
        let values = |n: usize| -> Vec<Value> {
            (0..n)
                .map(|i| json!({ "name": format!("v{i}"), "value": { "from": "text", "text": "x" } }))
                .collect()
        };
        let template = |n: usize| "x".repeat(n);
        let big = json!([{ "name": "big", "value": {
            "from": "text", "text": "x".repeat(SUBFLOW_GIVEN_VALUE_MAX_BYTES + 1) } }]);
        let step = |id: &str, enabled: bool, text: String, given: Value| {
            json!({ "node_id": id, "flow_id": "flw_b", "turn_id": "t1", "enabled": enabled,
                "input_template": text, "given_bindings": given })
        };
        let over = template(SUBFLOW_INPUT_TEMPLATE_MAX_CHARS + 1);
        let own = json!({ "turns": [{ "id": "t1" }], "subflow_nodes": [
            step("s1", true, String::new(), json!(values(MAX_GIVEN_BINDINGS + 1))),
            step("s2", true, over.clone(), big.clone()),
            step("s3", false, over, big),
            step("s4", true, template(SUBFLOW_INPUT_TEMPLATE_MAX_CHARS), json!(values(MAX_GIVEN_BINDINGS))),
        ] });
        let flow = expand(&fixture.defaults, "flw_a", own)?;
        let want = |code: &str, node: &str, message: String| Found {
            code: code.to_owned(),
            node_id: node.to_owned(),
            message,
        };
        let mut wanted = vec![
            want(
                "subflow_given_invalid",
                "s1",
                format!(
                    "'s1' hands 33 values to its flow; at most {MAX_GIVEN_BINDINGS} are allowed."
                ),
            ),
            want(
                "subflow_input_too_long",
                "s2",
                "The text 's2' hands its flow is longer than 8000 characters.".to_owned(),
            ),
            want(
                "subflow_given_invalid",
                "s2",
                "'s2' hands 'big' a text longer than 16384 bytes.".to_owned(),
            ),
        ];
        wanted.sort();
        assert_eq!(graph_found(&flow, &fixture.graph_codes)?, wanted);
        Ok(())
    }

    #[test]
    fn a_flow_s_interface_and_the_names_its_steps_read_are_checked() -> TestResult {
        let shared: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/handover-cases.json"))?;
        for case in shared["interface_cases"]
            .as_array()
            .ok_or("interface_cases")?
        {
            let interface: FlowInterfaceDef = serde_json::from_value(case["interface"].clone())?;
            let codes: BTreeSet<&str> = (interface_problems(&interface, &BTreeMap::new()))
                .into_iter()
                .map(|(code, _)| code)
                .collect();
            let want: BTreeSet<&str> = (case["codes"].as_array().ok_or("codes")?.iter())
                .filter_map(Value::as_str)
                .collect();
            assert_eq!(codes, want, "{}", case["about"]);
        }
        let many: Vec<Value> = (0..=FLOW_RETURNS_MAX)
            .map(|i| json!({ "name": format!("r{i}"), "source": "input", "field_type": "text" }))
            .collect();
        let many: FlowInterfaceDef = serde_json::from_value(json!({ "returns": many }))?;
        let codes: Vec<_> = interface_problems(&many, &BTreeMap::new());
        assert_eq!(
            codes.first().map(|(c, _)| *c),
            Some("flow_returns_too_many")
        );

        let fixture: Fixture = serde_json::from_str(CASES)?;
        let given = |name: &str, source: &str| json!({ "name": name, "value": { "from": "context", "source": source } });
        let own = json!({
            "turns": [{ "id": "t1" }],
            "interface": {
                "takes": [{ "name": "way", "field_type": "text" }],
                "returns": [{ "name": "art", "source": "ghost.text", "field_type": "text" },
                    { "name": "pic", "source": "s1.picture", "field_type": "text" }],
            },
            "subflow_nodes": [{ "node_id": "s1", "label": "Art", "flow_id": "flw_b", "turn_id": "t1",
                "input_template": "Draw {input} {given.way} {s1.status} {given.size} {ghost.text} {not a name} {writer}",
                "given_bindings": [given("w", "given.way"), given("s", "given.size")] }],
        });
        let flow = expand(&fixture.defaults, "flw_a", own)?;
        let codes = [
            "subflow_input_ref_invalid",
            "subflow_given_invalid",
            "flow_return_source_invalid",
        ]
        .map(str::to_owned);
        let want = |code: &str, node: &str, message: &str| Found {
            code: code.to_owned(),
            node_id: node.to_owned(),
            message: message.to_owned(),
        };
        let ghost = "No agent or code node 'ghost' is in this flow, or it is switched off";
        let mut wanted = vec![
            want(
                "subflow_input_ref_invalid",
                "s1",
                "'Art' hands its flow '{given.size}': This flow does not take a value 'size'.",
            ),
            want(
                "subflow_input_ref_invalid",
                "s1",
                &format!("'Art' hands its flow '{{ghost.text}}': {ghost}."),
            ),
            want(
                "subflow_input_ref_invalid",
                "s1",
                "'Art' hands its flow '{writer}': 'writer' needs a part after a dot: a field, text, verdict or findings.",
            ),
            want(
                "subflow_given_invalid",
                "s1",
                "'Art' hands 's': This flow does not take a value 'size'.",
            ),
            want(
                "flow_return_source_invalid",
                "",
                &format!("This flow returns 'art': {ghost}."),
            ),
        ];
        wanted.sort();
        assert_eq!(graph_found(&flow, &codes)?, wanted);

        // What a flow step may return as, by what its flow is and declares.
        let card = expand(
            &fixture.defaults,
            "flw_c",
            json!({ "turns": [{ "id": "t1", "step_mode": "per_card_loop" }] }),
        )?;
        let returns = |name: &str| json!({ "interface": { "returns": [{ "name": name, "source": "input", "field_type": "list" }] } });
        let planned = expand(&fixture.defaults, "flw_p", returns("cards"))?;
        let other = expand(&fixture.defaults, "flw_o", returns("notes"))?;
        let step_of = |kind: &str| json!({ "turns": [{ "id": "t1", "output_kind": kind }] });
        let assets = expand(&fixture.defaults, "flw_a", step_of("Asset"))?;
        let text = expand(&fixture.defaults, "flw_t", step_of("Text"))?;
        for (flow, kind, ok) in [
            (&card, OutputKind::Data, true),
            (&card, OutputKind::Code, true),
            (&card, OutputKind::Verdict, false),
            (&card, OutputKind::Cards, false),
            (&planned, OutputKind::Cards, true),
            (&other, OutputKind::Data, true),
            (&other, OutputKind::Cards, false),
            (&other, OutputKind::Any, true),
            (&assets, OutputKind::Code, true),
            (&assets, OutputKind::Asset, true),
            (&assets, OutputKind::Text, false),
            (&text, OutputKind::Code, false),
        ] {
            assert_eq!(
                return_kind_ok(flow, kind),
                ok,
                "{} as {kind:?}",
                flow.flow_id
            );
        }
        Ok(())
    }

    #[test]
    fn a_step_run_reads_the_earlier_steps_of_its_session_flow() -> TestResult {
        let fixture: Fixture = serde_json::from_str(CASES)?;
        let mut case = (fixture.cases.into_iter())
            .find(|c| c.about.starts_with("a flow step reads the nodes"))
            .ok_or("no case of a flow step reading other steps")?;
        let own = case.flows.remove("flw_a").ok_or("no flw_a")?;
        let flow = expand(&fixture.defaults, "flw_a", Value::Object(own))?;
        let whole = default_flow_engine().compile_config_to_graph(&flow)?;
        let steps = whole.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
        let step = steps
            .iter()
            .find(|s| s.id.as_str() == "t2")
            .ok_or("no t2")?;
        let slice = compile_turn_slice(&whole, step, &[], &BTreeMap::new(), None)
            .map_err(|e| format!("{e:?}"))?
            .graph;
        let (agents, harnesses, installed, off) = (
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeSet::new(),
            BTreeSet::new(),
        );
        let ctx = ValidationContext {
            agents: &agents,
            harnesses: &harnesses,
            installed_harnesses: &installed,
            disabled_nodes: &off,
        };
        let codes = &fixture.graph_codes;
        let pick = |r: &flow_contracts::ValidateFlowResponse| {
            found((r.errors.iter().chain(&r.warnings)).filter(|d| codes.contains(&d.code)))
        };
        // Alone, the step's slice holds no node of another step.
        let alone = pick(&validate_flow_diagnostics(&slice, &ctx));
        assert!(
            alone
                .iter()
                .any(|f| f.message.contains("node 'writer' is in")),
            "{alone:?}"
        );
        // Read in its session flow, it finds what the whole flow finds at launch.
        case.graph.sort();
        assert_eq!(
            pick(&validate_step_diagnostics(&slice, &whole, &ctx)),
            case.graph
        );
        Ok(())
    }

    #[test]
    fn a_tree_reads_each_flow_once_however_many_steps_run_it() -> TestResult {
        let fixture: Fixture = serde_json::from_str(CASES)?;
        let steps = |to: &str| -> Vec<Value> {
            (0..40)
                .map(|i| json!({ "node_id": format!("s{i}"), "flow_id": to }))
                .collect()
        };
        let mut flows = BTreeMap::new();
        for (id, to) in [("flw_a", "flw_b"), ("flw_b", "flw_c"), ("flw_c", "flw_d")] {
            let own = json!({ "subflow_nodes": steps(to) });
            flows.insert(id.to_owned(), expand(&fixture.defaults, id, own)?);
        }
        flows.insert(
            "flw_d".to_owned(),
            expand(&fixture.defaults, "flw_d", json!({}))?,
        );
        let top = flows.get("flw_a").ok_or("no top flow")?;
        let asked = Cell::new(0_u32);
        let found = validate_subflow_tree(top, &|id: &FlowId, _| {
            asked.set(asked.get() + 1);
            flows.get(id.as_str())
        });
        assert!(found.is_empty(), "{found:?}");
        // 40 steps in each of three flows, each flow below read once: not 40 + 40² + 40³.
        assert_eq!(asked.get(), 120);
        Ok(())
    }
}

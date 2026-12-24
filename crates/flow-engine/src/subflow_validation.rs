//! Checks of flow steps, the nodes that run another flow (NESTED-02).
//!
//! [`flow_uses`] lists the flows a flow runs. [`validate_subflow_tree`] reads the tree they make
//! from a top flow down: no flow inside itself, at most [`MAX_CHILD_DEPTH`] levels, at most
//! `MAX_TREE_FLOWS` different flows, every flow found and able to return what its step needs.
//! [`subflow_node_problems`] holds the rules of a flow step inside its own graph, which
//! `validate_flow_diagnostics` reports.
//!
//! Pure functions over immutable data: the caller hands every flow a tree may name through a
//! lookup. Each `(flow, pinned version)` of a tree is read once, so a circle the lookup hides or
//! a wide tree still ends after at most `MAX_TREE_FLOWS + 1` flows.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    AgentId, AgentProfile, CONTEXT_NAME_MAX_CHARS, FlowConfigFile, FlowGraph, FlowId, FlowNode,
    FlowSubFlowBindingDef, MAX_CHILD_DEPTH, MAX_GIVEN_BINDINGS, NodeId, NodeKind, OutputContract,
    OutputKind, SUBFLOW_GIVEN_VALUE_MAX_BYTES, SUBFLOW_INPUT_TEMPLATE_MAX_CHARS, StepId,
    SubFlowGiven, SubFlowGivenValue, ValidationDiagnostic, ValidationSeverity,
};

use crate::{
    agent_profile_rules::is_valid_data_field_name,
    flow_context::{
        ContextRefCheck, check_context_ref, context_ref_problem_text, node_contracts,
        parse_context_ref,
    },
};

/// The most different `(flow, pinned version)` a tree runs below its top flow. Stands in for
/// `flow_contracts::MAX_TREE_FLOWS` (NESTED-01B) until that is in this base.
const MAX_TREE_FLOWS: usize = 16;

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
    node: &NodeId,
    turn: Option<&StepId>,
) -> ValidationDiagnostic {
    ValidationDiagnostic {
        severity: ValidationSeverity::Error,
        code: code.to_owned(),
        message,
        node_id: Some(node.clone()),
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

fn can_return(flow: &FlowConfigFile, want: OutputKind) -> bool {
    want == OutputKind::Any
        || (last_step_kinds(flow).into_iter()).any(|k| k == OutputKind::Any || k == want)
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
        self.found.push(diagnostic(code, message, node, None));
    }

    /// The levels of flows `step` makes, a step of the flow at the end of the path: its flow
    /// and the deepest line below it, or 0 when its flow is not read. Problems are reported on
    /// `entry`, the top flow's step they are found under.
    fn step(&mut self, step: &'a FlowSubFlowBindingDef, entry: &'a NodeId) -> u32 {
        let Some(&(own, _)) = self.path.last() else {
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
        if !can_return(target, step.output_kind) {
            let message = format!(
                "'{}' cannot return {:?}, which this place needs.",
                flow_name(target),
                step.output_kind
            );
            self.report("subflow_output_mismatch", message, entry);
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

/// What is wrong with the values a flow step hands its flow, each sentence after the step's
/// name: too many, a name the flow cannot read or names twice, a text too long, or a name of
/// the flow context that cannot be read or points at nothing.
fn given_problems(
    given: &[SubFlowGiven],
    contracts: &BTreeMap<NodeId, OutputContract>,
) -> Vec<String> {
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
                let problem = match parse_context_ref(source) {
                    Err(problem) => Some(problem),
                    Ok(reference) => match check_context_ref(&reference, contracts) {
                        ContextRefCheck::Refused(problem) => Some(problem),
                        ContextRefCheck::Known | ContextRefCheck::Unchecked => None,
                    },
                };
                if let Some(problem) = problem {
                    let text = context_ref_problem_text(&problem, source);
                    found.push(format!("hands '{name}': {text}."));
                }
            }
        }
    }
    found
}

/// The rules of each enabled flow step of `graph` inside its own graph: its step allows a flow
/// inside it (`step_disallows_subflow`), the text it hands its flow is at most
/// [`SUBFLOW_INPUT_TEMPLATE_MAX_CHARS`] characters (`subflow_input_too_long`) and the values it
/// hands its flow can be read (`subflow_given_invalid`). `disabled` says which nodes are off.
#[must_use]
pub fn subflow_node_problems(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> Vec<ValidationDiagnostic> {
    let steps = graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
    let contracts = node_contracts(graph, agents, disabled);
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
        let mut report = |code: &str, message: String| {
            found.push(diagnostic(code, message, &node.id, turn));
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
        }
        for problem in given_problems(given_bindings.as_deref().unwrap_or(&[]), &contracts) {
            report("subflow_given_invalid", format!("'{name}' {problem}"));
        }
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
        flow_validation::{ValidationContext, validate_flow_diagnostics},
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
            let tree = validate_subflow_tree(root, &|id: &FlowId, version| {
                let pinned = version.and_then(|v| flows.get(&format!("{id}@{v}")));
                pinned.or_else(|| flows.get(id.as_str()))
            });
            assert!(tree.iter().all(|d| d.severity == ValidationSeverity::Error));
            case.tree.sort();
            assert_eq!(found(&tree), case.tree, "tree: {about}");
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

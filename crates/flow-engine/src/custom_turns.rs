//! The rules every step of a flow keeps: its name, its id, what it narrows of the values in its
//! reach, and that it ends in a node that returns something. Pure functions over the flow. The
//! flow validator reports what [`step_problems`] finds, so a draft that breaks a rule still
//! saves and a session on it does not start (D-019). The name rule alone never stops a flow: see
//! [`step_name_error`].

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    EdgeInteraction, EdgeKind, FLOW_INPUT_SOURCE, FlowGraph, FlowNode, FlowTurnDef, NodeId,
    NodeKind, RESERVED_STEP_IDS, STEP_NAME_MAX_CHARS, StepId, StepInputDef, ValidationDiagnostic,
    ValidationSeverity,
};

/// Why a step name is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepNameProblem {
    Empty,
    TooLong,
    /// The first character the name may not hold (see [`step_name_problem`]).
    Character(char),
}

/// The characters beyond ASCII a step name never holds: controls, white space other than the
/// ideographic space U+3000, invisible and direction marks, and the end of the specials block.
/// U+200C and U+200D stay allowed: Persian and Indic writing and emoji need them. The list is
/// explicit, not a Unicode table, so the editor's twin cannot drift with a Unicode version.
const REFUSED_NON_ASCII: [(char, char); 11] = [
    ('\u{80}', '\u{9f}'),
    ('\u{a0}', '\u{a0}'),
    ('\u{ad}', '\u{ad}'),
    ('\u{1680}', '\u{1680}'),
    ('\u{2000}', '\u{200b}'),
    ('\u{200e}', '\u{200f}'),
    ('\u{2028}', '\u{202f}'),
    ('\u{205f}', '\u{2064}'),
    ('\u{2066}', '\u{2069}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{fff9}', '\u{ffff}'),
];

fn name_character(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-');
    }
    !(REFUSED_NON_ASCII.iter()).any(|(low, high)| (*low..=*high).contains(&c))
}

/// Checks a step name: 1 to [`STEP_NAME_MAX_CHARS`] characters (code points) once trimmed.
/// An ASCII character is a letter, a digit, a space, `_` or `-`; a character beyond ASCII may
/// be of any script, an emoji or a mark, unless `REFUSED_NON_ASCII` lists it.
#[must_use]
pub fn step_name_problem(name: &str) -> Option<StepNameProblem> {
    let name = name.trim();
    if name.is_empty() {
        return Some(StepNameProblem::Empty);
    }
    if name.chars().count() > STEP_NAME_MAX_CHARS {
        return Some(StepNameProblem::TooLong);
    }
    name.chars()
        .find(|c| !name_character(*c))
        .map(StepNameProblem::Character)
}

/// What a person is told when they give a step a name that breaks the rule of
/// [`step_name_problem`]; `None` when the name keeps it.
///
/// The name rule is an error only where a person writes a step's name: adding a step and
/// renaming one refuse the name with this sentence. For a flow as a whole (validation, start,
/// save, import, file load) the same name is a warning, `step_name_invalid`, so a flow that ran
/// before the rule existed still runs. Two steps of one flow with one name are an error
/// everywhere (`step_name_taken`): they cannot be told apart.
#[must_use]
pub fn step_name_error(name: &str) -> Option<String> {
    Some(match step_name_problem(name)? {
        StepNameProblem::Empty => "A step needs a name".to_owned(),
        StepNameProblem::TooLong => {
            format!("A step name has at most {STEP_NAME_MAX_CHARS} characters")
        }
        StepNameProblem::Character(c) => {
            format!("A step name uses letters, digits, spaces, _ and - only, not '{c}'")
        }
    })
}

/// Why a step id is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepIdProblem {
    NoLeadingLetter,
    Reserved,
}

/// Checks a step id: it starts with a letter and is none of [`RESERVED_STEP_IDS`], in any
/// letter case. An id is made once, when the step is created, and never from the step's name:
/// renaming a step leaves its id and every reference to it as they were.
#[must_use]
pub fn step_id_problem(id: &str) -> Option<StepIdProblem> {
    if !id.chars().next().is_some_and(char::is_alphabetic) {
        return Some(StepIdProblem::NoLeadingLetter);
    }
    (RESERVED_STEP_IDS.iter())
        .any(|reserved| reserved.eq_ignore_ascii_case(id))
        .then_some(StepIdProblem::Reserved)
}

fn in_step(node: &FlowNode, step: &StepId) -> bool {
    node.ui_meta.as_ref().is_some_and(|m| {
        m.turn_id.as_ref() == Some(step)
            || (m.turn_tasks.iter().flatten()).any(|task| &task.turn_id == step)
    })
}

fn is_handoff(edge: &flow_contracts::FlowEdge) -> bool {
    edge.kind == EdgeKind::Forward && edge.interaction != Some(EdgeInteraction::Conversation)
}

fn is_next_round(edge: &flow_contracts::FlowEdge) -> bool {
    edge.interaction == Some(EdgeInteraction::NextRound)
}

/// The nodes a step ends in: its enabled nodes that return a value (an agent, a code node, a
/// CLI, a flow step) from which no forward edge inside the step leads on to another one, directly
/// or through the step's routers and loops; a handoff to the next round leads nowhere this round.
/// What they returned is the step's output.
#[must_use]
pub fn step_last_nodes<'a>(
    graph: &'a FlowGraph,
    step: &StepId,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> Vec<&'a FlowNode> {
    let members: Vec<&FlowNode> = (graph.nodes.iter())
        .filter(|n| in_step(n, step) && !disabled(n))
        .collect();
    let returns: BTreeSet<&NodeId> = (members.iter())
        .filter(|n| {
            matches!(
                n.kind,
                NodeKind::Agent { .. }
                    | NodeKind::Code { .. }
                    | NodeKind::Harness { .. }
                    | NodeKind::SubFlow { .. }
            )
        })
        .map(|n| &n.id)
        .collect();
    let leads_on = |start: &NodeId| {
        let (mut seen, mut todo) = (BTreeSet::from([start]), vec![start]);
        while let Some(from) = todo.pop() {
            for edge in (graph.edges.iter()).filter(|e| is_handoff(e) && !is_next_round(e)) {
                let next = &edge.target_node;
                let inside = members.iter().any(|n| &n.id == next);
                if &edge.source_node != from || !inside || !seen.insert(next) {
                    continue;
                }
                if returns.contains(next) {
                    return true;
                }
                todo.push(next);
            }
        }
        false
    };
    (members.iter().copied())
        .filter(|n| returns.contains(&n.id) && !leads_on(&n.id))
        .collect()
}

/// The steps whose output `step` takes although they run after it: a handoff (not one to the
/// next round) from an enabled node of a later step to an enabled node of `step`. Steps run by
/// `order_index`, then as listed. A node belongs to its own step (`turn_id`).
fn later_sources<'a>(
    graph: &FlowGraph,
    steps: &'a [FlowTurnDef],
    step: &StepId,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> Vec<&'a FlowTurnDef> {
    let mut order: Vec<&FlowTurnDef> = steps.iter().collect();
    order.sort_by_key(|s| s.order_index);
    let rank: BTreeMap<&StepId, usize> = (order.iter().enumerate())
        .map(|(i, s)| (&s.id, i))
        .collect();
    let step_of = |id: &NodeId| {
        let node = graph.nodes.iter().find(|n| &n.id == id && !disabled(n))?;
        node.ui_meta.as_ref()?.turn_id.as_ref()
    };
    let Some(&own) = rank.get(step) else {
        return Vec::new();
    };
    let later: BTreeSet<&StepId> = (graph.edges.iter())
        .filter(|e| is_handoff(e) && !is_next_round(e))
        .filter(|e| step_of(&e.target_node) == Some(step))
        .filter_map(|e| step_of(&e.source_node))
        .filter(|from| rank.get(from).is_some_and(|r| *r > own))
        .collect();
    order
        .into_iter()
        .filter(|s| later.contains(&s.id))
        .collect()
}

/// Every rule of this module that the steps of `graph` break, each naming its step.
/// `disabled` says which nodes are switched off.
#[must_use]
pub fn step_problems(
    graph: &FlowGraph,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> Vec<ValidationDiagnostic> {
    let steps = graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
    let mut found = Vec::new();
    let mut names = BTreeSet::new();
    for step in steps {
        let mut report = |severity, code: &str, message: String| {
            found.push(ValidationDiagnostic {
                severity,
                code: code.to_owned(),
                message,
                node_id: None,
                edge_id: None,
                turn_id: Some(step.id.clone()),
                loop_id: None,
            });
        };
        let (name, id) = (step.title.trim(), step.id.as_str());
        // A name that breaks the rule only warns here (`step_name_error`); one name twice is
        // an error whatever the name is.
        if let Some(why) = step_name_error(name) {
            let shown = if name.is_empty() { id } else { name };
            let message = format!("{why} (step '{shown}')");
            report(ValidationSeverity::Warning, "step_name_invalid", message);
        }
        if !name.is_empty() && !names.insert(name.to_lowercase()) {
            let message = format!("Two steps are named '{name}'");
            report(ValidationSeverity::Error, "step_name_taken", message);
        }
        let id_problem = match step_id_problem(id) {
            Some(StepIdProblem::NoLeadingLetter) => Some(format!(
                "Step '{name}': its id '{id}' must start with a letter"
            )),
            Some(StepIdProblem::Reserved) => Some(format!(
                "Step '{name}': '{id}' is a reserved name, not a step id"
            )),
            None => None,
        };
        if let Some(message) = id_problem {
            report(ValidationSeverity::Error, "step_id_invalid", message);
        }
        if step_last_nodes(graph, &step.id, disabled).is_empty() {
            let message = format!("Step '{name}' has no enabled agent that returns something");
            report(
                ValidationSeverity::Error,
                "turn_missing_active_node",
                message,
            );
        }
        for (severity, code, message) in input_problems(graph, step) {
            report(severity, code, message);
        }
        for later in later_sources(graph, steps, &step.id, disabled) {
            let message = format!(
                "Step '{name}' takes the output of step '{}', which runs after it",
                later.title.trim()
            );
            report(
                ValidationSeverity::Error,
                "step_takes_later_output",
                message,
            );
        }
    }
    found
}

/// What is wrong with what `step` narrows (`FlowTurnDef::inputs`).
fn input_problems(
    graph: &FlowGraph,
    step: &FlowTurnDef,
) -> Vec<(ValidationSeverity, &'static str, String)> {
    let name = step.title.trim();
    let mut found = Vec::new();
    let mut sources = BTreeSet::new();
    for input in step.inputs.iter().flatten() {
        let source = input.source();
        if !sources.insert(source) {
            let message = format!("Step '{name}' narrows '{source}' twice");
            found.push((ValidationSeverity::Error, "step_input_duplicate", message));
        }
        if let StepInputDef::SelectedFields { fields, .. } = input
            && (fields.is_empty() || fields.iter().any(|f| f.trim().is_empty()))
        {
            let message = format!("Step '{name}' takes some fields of '{source}': name them");
            found.push((ValidationSeverity::Error, "step_input_no_fields", message));
        }
        let inside = |id: &NodeId| {
            graph
                .nodes
                .iter()
                .any(|n| &n.id == id && in_step(n, &step.id))
        };
        // A handoff to the next round brings a value in reach, also one of the step's own.
        let in_reach = source == FLOW_INPUT_SOURCE
            || graph.edges.iter().any(|e| {
                is_handoff(e)
                    && e.source_node.as_str() == source
                    && (!inside(&e.source_node) || is_next_round(e))
                    && inside(&e.target_node)
            });
        if !in_reach {
            let message = format!("Step '{name}' narrows '{source}', which nothing hands to it");
            found.push((ValidationSeverity::Warning, "step_input_unused", message));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn node(id: &str, kind: Value, step: &str) -> Value {
        json!({ "id": id, "label": id, "position": { "x": 0.0, "y": 0.0 }, "kind": kind,
            "inputs": [], "outputs": [], "ui_meta": { "turn_id": step } })
    }

    fn agent(id: &str, step: &str) -> Value {
        node(
            id,
            json!({ "Agent": { "agent_id": "writer", "output_globs": [] } }),
            step,
        )
    }

    fn router(id: &str, step: &str) -> Value {
        node(id, json!({ "Router": { "routes": [] } }), step)
    }

    fn edge(from: &str, to: &str, kind: &str) -> Value {
        json!({ "id": format!("{from}>{to}"), "source_node": from, "source_port": "out",
            "target_node": to, "target_port": "in", "kind": kind })
    }

    /// A flow of `steps` (id, name), in that order.
    fn flow(steps: &[(&str, &str)], nodes: Vec<Value>, edges: Vec<Value>) -> TestResult<FlowGraph> {
        let turns: Vec<Value> = (steps.iter().zip(1u32..))
            .map(|((id, name), order)| {
                json!({ "id": id, "order_index": order, "title": name, "description": "" })
            })
            .collect();
        Ok(serde_json::from_value(json!({
            "id": "flow", "name": "Flow", "description": "", "nodes": nodes, "edges": edges,
            "ui_meta": { "turns": turns, "is_template": false },
        }))?)
    }

    fn codes(graph: &FlowGraph, off: &[&str]) -> Vec<(String, String)> {
        step_problems(graph, &|n| off.contains(&n.id.as_str()))
            .into_iter()
            .map(|d| (d.code, d.turn_id.map(|id| id.0).unwrap_or_default()))
            .collect()
    }

    /// One case of `tests/fixtures/step-name-cases.json`, which the editor's twin reads too.
    #[derive(serde::Deserialize)]
    struct NameCase {
        name: String,
        problem: Option<CaseProblem>,
        error: Option<String>,
    }

    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum CaseProblem {
        Kind(CaseKind),
        Character { character: char },
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum CaseKind {
        Empty,
        TooLong,
    }

    #[test]
    fn every_shared_step_name_case_holds() -> TestResult {
        let cases: Vec<NameCase> =
            serde_json::from_str(include_str!("../../../tests/fixtures/step-name-cases.json"))?;
        assert!(!cases.is_empty());
        for case in cases {
            let problem = case.problem.map(|problem| match problem {
                CaseProblem::Kind(CaseKind::Empty) => StepNameProblem::Empty,
                CaseProblem::Kind(CaseKind::TooLong) => StepNameProblem::TooLong,
                CaseProblem::Character { character } => StepNameProblem::Character(character),
            });
            assert_eq!(step_name_problem(&case.name), problem, "{:?}", case.name);
            assert_eq!(step_name_error(&case.name), case.error, "{:?}", case.name);
        }
        Ok(())
    }

    #[test]
    fn a_step_id_starts_with_a_letter_and_is_no_reserved_name() {
        for ok in ["turn_1", "t", "ending", "inputs", "turn_1_spec"] {
            assert_eq!(step_id_problem(ok), None, "{ok}");
        }
        for bad in ["", "1turn", "_turn", "-a"] {
            assert_eq!(
                step_id_problem(bad),
                Some(StepIdProblem::NoLeadingLetter),
                "{bad}"
            );
        }
        for reserved in RESERVED_STEP_IDS.into_iter().chain(["End", "NEXT_ROUND"]) {
            assert_eq!(
                step_id_problem(reserved),
                Some(StepIdProblem::Reserved),
                "{reserved}"
            );
        }
    }

    #[test]
    fn renaming_a_step_keeps_its_id_and_two_steps_never_share_a_name() -> TestResult {
        let nodes = || vec![agent("a", "turn_1"), agent("b", "turn_2")];
        let mut graph = flow(
            &[("turn_1", "Research"), ("turn_2", "Report")],
            nodes(),
            vec![],
        )?;
        assert_eq!(codes(&graph, &[]), []);
        // The id was made when the step was: a new name changes no id and breaks no reference.
        let steps = &mut graph.ui_meta.as_mut().ok_or("no steps")?.turns;
        steps.first_mut().ok_or("no step")?.title = "Ingest market".to_owned();
        assert_eq!(steps.first().map(|s| s.id.as_str()), Some("turn_1"));
        assert_eq!(codes(&graph, &[]), []);
        let steps = &mut graph.ui_meta.as_mut().ok_or("no steps")?.turns;
        steps.first_mut().ok_or("no step")?.title = " report ".to_owned();
        let taken = [("step_name_taken".to_owned(), "turn_2".to_owned())];
        assert_eq!(codes(&graph, &[]), taken);
        let bad = flow(&[("end", "A & B")], vec![agent("a", "end")], vec![])?;
        let found: Vec<String> = codes(&bad, &[]).into_iter().map(|(code, _)| code).collect();
        assert_eq!(found, ["step_name_invalid", "step_id_invalid"]);
        Ok(())
    }

    #[test]
    fn a_name_that_breaks_the_rule_warns_in_a_flow_and_one_name_twice_is_an_error() -> TestResult {
        // Where a person writes the name, it is refused with a sentence.
        assert_eq!(step_name_error(" 2 Plan "), None);
        for bad in ["", "Implement & Verify", "x".repeat(41).as_str()] {
            assert!(step_name_error(bad).is_some(), "{bad}");
        }
        // In a flow the same names only warn; the second step repeats the first one's name.
        let nodes = vec![agent("a", "turn_1"), agent("b", "turn_2")];
        let graph = flow(&[("turn_1", "A & B"), ("turn_2", "a & b")], nodes, vec![])?;
        let found: Vec<(String, ValidationSeverity)> = step_problems(&graph, &|_| false)
            .into_iter()
            .map(|d| (d.code, d.severity))
            .collect();
        let expected = [
            ("step_name_invalid", ValidationSeverity::Warning),
            ("step_name_invalid", ValidationSeverity::Warning),
            ("step_name_taken", ValidationSeverity::Error),
        ]
        .map(|(code, severity)| (code.to_owned(), severity));
        assert_eq!(found, expected);
        Ok(())
    }

    #[test]
    fn a_step_ends_in_a_node_that_returns_something() -> TestResult {
        let last = |graph: &FlowGraph, off: &[&str]| -> Vec<String> {
            step_last_nodes(graph, &StepId::from("s"), &|n| off.contains(&n.id.as_str()))
                .into_iter()
                .map(|n| n.id.0.clone())
                .collect()
        };
        let missing = [("turn_missing_active_node".to_owned(), "s".to_owned())];
        // No node at all, or only a node that returns nothing.
        assert_eq!(codes(&flow(&[("s", "S")], vec![], vec![])?, &[]), missing);
        let only_router = flow(&[("s", "S")], vec![router("r", "s")], vec![])?;
        assert_eq!(codes(&only_router, &[]), missing);
        // A loop of writer and reviewer ends in the reviewer; a router after it changes nothing.
        let nodes = vec![agent("dev", "s"), agent("qa", "s"), router("r", "s")];
        let edges = vec![
            edge("dev", "qa", "Forward"),
            edge("qa", "dev", "LoopBack"),
            edge("qa", "r", "Forward"),
        ];
        let looped = flow(&[("s", "S")], nodes, edges)?;
        assert_eq!(last(&looped, &[]), ["qa"]);
        assert_eq!(codes(&looped, &[]), []);
        // Switching the reviewer off leaves the writer last; switching both off leaves nothing.
        assert_eq!(last(&looped, &["qa"]), ["dev"]);
        assert_eq!(codes(&looped, &["dev", "qa"]), missing);
        // A router between two agents does not make the first one last; two branches both are.
        let nodes = vec![
            agent("a", "s"),
            router("r", "s"),
            agent("b", "s"),
            agent("c", "s"),
        ];
        let edges = vec![
            edge("a", "r", "Forward"),
            edge("r", "b", "Forward"),
            edge("r", "c", "Forward"),
        ];
        assert_eq!(last(&flow(&[("s", "S")], nodes, edges)?, &[]), ["b", "c"]);
        // A flow step returns what its flow returned: after an agent, it is the step's end.
        let sub = json!({ "SubFlow": { "flow_id": "child", "output_kind": "Text" } });
        let nodes = vec![agent("a", "s"), node("f", sub, "s")];
        let only_sub = flow(&[("s", "S")], nodes, vec![edge("a", "f", "Forward")])?;
        assert_eq!(last(&only_sub, &[]), ["f"]);
        assert_eq!(codes(&only_sub, &[]), []);
        Ok(())
    }

    #[test]
    fn a_step_never_takes_the_output_of_a_step_that_runs_after_it() -> TestResult {
        let steps = [
            ("analyse", "Analyse"),
            ("risk", "Check risk"),
            ("order", "Place order"),
        ];
        let nodes = || {
            vec![
                agent("a", "analyse"),
                agent("r", "risk"),
                agent("x", "order"),
            ]
        };
        let mut next_round = edge("x", "a", "Forward");
        next_round["interaction"] = json!("NextRound");
        let edges = vec![
            edge("a", "r", "Forward"),
            edge("r", "x", "Forward"),
            next_round,
            edge("x", "r", "LoopBack"),
        ];
        let mut graph = flow(&steps, nodes(), edges)?;
        // A handoff to the next round and a loop back are no problem.
        assert_eq!(codes(&graph, &[]), []);
        // Check risk moved after Place order, which takes its output.
        for (step, order) in
            (graph.ui_meta.as_mut().ok_or("no steps")?.turns.iter_mut()).zip([1, 3, 2])
        {
            step.order_index = order;
        }
        let found: Vec<(String, String, String)> = step_problems(&graph, &|_| false)
            .into_iter()
            .map(|d| {
                (
                    d.code,
                    d.message,
                    d.turn_id.map(|id| id.0).unwrap_or_default(),
                )
            })
            .collect();
        let sentence =
            "Step 'Place order' takes the output of step 'Check risk', which runs after it";
        assert_eq!(
            found,
            [(
                "step_takes_later_output".to_owned(),
                sentence.to_owned(),
                "order".to_owned()
            )]
        );
        // A switched-off node hands nothing on.
        let off: Vec<String> = codes(&graph, &["r"])
            .into_iter()
            .map(|(code, _)| code)
            .collect();
        assert_eq!(off, ["turn_missing_active_node"]);
        Ok(())
    }

    /// A handoff to the next round leads on to nothing this round, inside the step or from a
    /// later one, and still brings its value in reach, also a value of the step's own.
    /// One case of `tests/fixtures/next-round-cases.json`, which the editor's twin reads too.
    #[derive(serde::Deserialize)]
    struct NextRoundCase {
        name: String,
        steps: Vec<(String, String)>,
        nodes: Vec<(String, String)>,
        edges: Vec<Vec<String>>,
        inputs: BTreeMap<String, Vec<String>>,
        cycle: bool,
        last: BTreeMap<String, Vec<String>>,
        unused: Vec<(String, String)>,
    }

    #[test]
    fn every_shared_next_round_case_holds() -> TestResult {
        let text = include_str!("../../../tests/fixtures/next-round-cases.json");
        let file: Value = serde_json::from_str(text)?;
        let cases: Vec<NextRoundCase> = serde_json::from_value(file["cases"].clone())?;
        assert!(!cases.is_empty());
        for case in cases {
            let nodes = (case.nodes.iter())
                .map(|(id, step)| agent(id, step))
                .collect();
            let mut edges = Vec::new();
            for link in &case.edges {
                let [from, to, how @ ..] = link.as_slice() else {
                    return Err(format!("{}: an edge has a source and a target", case.name).into());
                };
                let kind = if how.first().is_some_and(|h| h == "LoopBack") {
                    "LoopBack"
                } else {
                    "Forward"
                };
                let mut e = edge(from, to, kind);
                if let Some(how) = how.first().filter(|h| *h != "LoopBack") {
                    e["interaction"] = json!(how);
                }
                edges.push(e);
            }
            let steps: Vec<(&str, &str)> = (case.steps.iter())
                .map(|(id, name)| (id.as_str(), name.as_str()))
                .collect();
            let mut graph = flow(&steps, nodes, edges)?;
            for step in &mut graph.ui_meta.as_mut().ok_or("no steps")?.turns {
                let given = case.inputs.get(step.id.as_str()).into_iter().flatten();
                let given: Vec<Value> = given
                    .map(|s| json!({ "mode": "whole", "source": s }))
                    .collect();
                step.inputs = (!given.is_empty())
                    .then(|| serde_json::from_value(Value::Array(given)))
                    .transpose()?;
            }
            let errors = crate::validator::validate_flow(&graph)
                .err()
                .unwrap_or_default();
            let cycle = (errors.iter())
                .any(|e| matches!(e, flow_contracts::ValidationError::UnguardedCycle { .. }));
            assert_eq!(cycle, case.cycle, "{}: {errors:?}", case.name);
            for (step, want) in &case.last {
                let last: Vec<&str> =
                    step_last_nodes(&graph, &StepId::from(step.as_str()), &|_| false)
                        .into_iter()
                        .map(|n| n.id.as_str())
                        .collect();
                assert_eq!(last, *want, "{}: step {step}", case.name);
            }
            let unused: Vec<(String, String)> = step_problems(&graph, &|_| false)
                .into_iter()
                .filter(|d| d.code == "step_input_unused")
                .map(|d| (d.turn_id.map(|id| id.0).unwrap_or_default(), d.message))
                .collect();
            assert_eq!(unused, case.unused, "{}", case.name);
        }
        Ok(())
    }

    #[test]
    fn a_handoff_to_the_next_round_ends_no_step_and_is_in_reach() -> TestResult {
        let next = |from: &str, to: &str| {
            let mut e = edge(from, to, "Forward");
            e["interaction"] = json!("NextRound");
            e
        };
        let nodes = vec![agent("dev", "s"), agent("qa", "s"), agent("x", "t")];
        let edges = vec![
            edge("dev", "qa", "Forward"),
            next("qa", "dev"),
            next("qa", "qa"),
            next("x", "dev"),
        ];
        let mut graph = flow(&[("s", "S"), ("t", "T")], nodes, edges)?;
        let last: Vec<String> = step_last_nodes(&graph, &StepId::from("s"), &|_| false)
            .into_iter()
            .map(|n| n.id.0.clone())
            .collect();
        assert_eq!(last, ["qa"]);
        let steps = &mut graph.ui_meta.as_mut().ok_or("no steps")?.turns;
        steps.first_mut().ok_or("no step")?.inputs = serde_json::from_value(json!([
            { "mode": "whole", "source": "qa" },
            { "mode": "whole", "source": "x" },
            { "mode": "whole", "source": "dev" },
        ]))?;
        // Only `dev`, handed on inside the round alone, is out of the step's reach.
        let unused = [("step_input_unused".to_owned(), "s".to_owned())];
        assert_eq!(codes(&graph, &[]), unused);
        Ok(())
    }

    #[test]
    fn what_a_step_narrows_is_named_once_and_is_in_its_reach() -> TestResult {
        let nodes = vec![agent("a", "one"), agent("b", "two")];
        let edges = vec![edge("a", "b", "Forward")];
        let mut graph = flow(&[("one", "One"), ("two", "Two")], nodes, edges)?;
        let set = |graph: &mut FlowGraph, inputs: Value| -> TestResult {
            let steps = &mut graph.ui_meta.as_mut().ok_or("no steps")?.turns;
            steps.last_mut().ok_or("no step")?.inputs = serde_json::from_value(inputs)?;
            Ok(())
        };
        set(
            &mut graph,
            json!([
                { "mode": "none", "source": "input" },
                { "mode": "selected_fields", "source": "a", "fields": ["price"] },
            ]),
        )?;
        assert_eq!(codes(&graph, &[]), []);
        set(
            &mut graph,
            json!([
                { "mode": "selected_fields", "source": "a", "fields": [] },
                { "mode": "whole", "source": "a" },
                { "mode": "whole", "source": "elsewhere" },
            ]),
        )?;
        let found: Vec<String> = codes(&graph, &[])
            .into_iter()
            .map(|(code, _)| code)
            .collect();
        let expected = [
            "step_input_no_fields",
            "step_input_duplicate",
            "step_input_unused",
        ];
        assert_eq!(found, expected);
        Ok(())
    }
}

//! The names of a flow's values (CONTEXT-02): a name read from its text, checked against what
//! each node of the flow returns, and resolved against the values one round of a session kept.
//! Pure functions over immutable data: no store, no file, no clock.
//!
//! A name comes from a file a person or an agent wrote, so it is untrusted text: its length is
//! bounded before anything else looks at it, it is never a path, and a sentence quotes at most
//! [`CONTEXT_NAME_MAX_CHARS`] characters of it.

use std::{collections::BTreeMap, num::NonZeroU32};

use flow_contracts::{
    AgentId, AgentProfile, CHANGE_SET_MAX_FILES, CONTEXT_NAME_MAX_CHARS, CONTEXT_ROOT_PREVIOUS,
    CONTEXT_ROOT_ROUND, ChangeSetRecord, ContextNodeValue, ContextRef, DashboardPinSource,
    FLOW_INPUT_SOURCE, FlowContextSnapshot, FlowGraph, FlowNode, FlowValue, NodeId, NodeKind,
    OutputContract, OutputKind, StepId, StepInputDef, ValidationDiagnostic, ValidationSeverity,
    is_safe_relative_path, projects_agents::DataFieldDef,
};
use serde::Serialize;
use serde_json::Value;

use crate::{
    agent_profile_rules::{is_valid_data_field_name, validate_data_fields},
    custom_turns::step_last_nodes,
    dashboard_pins::RoundOutputSample,
    handover::subflow_contract,
    output_checks::verdict_approval,
    prompt_composer::node_output_contract,
};

/// The root of a value the flow takes: `given.<name>`.
const GIVEN: &str = "given";
/// The words a name of the flow context opens with: a node with one of them as its id cannot be
/// named.
const ROOTS: [&str; 4] = [
    FLOW_INPUT_SOURCE,
    CONTEXT_ROOT_ROUND,
    CONTEXT_ROOT_PREVIOUS,
    GIVEN,
];
/// The parts of a node that returns code: what it said, and what it changed
/// ([`ContextNodeValue::Changes`]).
const CODE_PARTS: [&str; 5] = ["text", "summary", "files", "lines", "commit"];
/// The parts of what a node that returns code changed, which a later step can take by name.
const CHANGE_PARTS: [&str; 4] = ["summary", "files", "lines", "commit"];
/// How the subject of the commit the app makes of a node's work opens (`flow-git-cas`
/// `checkpoint_message`, `Checkpoint: the work …`; `flow checkpoint <hidden ref>` before): it
/// never gives a change set's summary.
const CHECKPOINT_SUBJECTS: [&str; 2] = ["Checkpoint: ", "flow checkpoint "];

/// Why a name of the flow context is refused. Serialized as `tests/fixtures/context-name-cases.json`
/// writes it (`code` and the fields).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ContextRefProblem {
    Empty,
    TooLong,
    /// No dot, or nothing after the last one. Its sentence quotes the text as it was written.
    NoPart,
    /// `input.x` or `round.x`.
    RootHasNoPart {
        root: &'static str,
    },
    /// The part does not have the shape of a field name.
    BadPart {
        part: String,
    },
    /// `previous.given...`: what the flow takes is the same in every round.
    Reserved {
        name: &'static str,
    },
    /// No enabled agent or code node has this id.
    UnknownNode {
        node_id: NodeId,
    },
    /// The node returns a verdict, code or text, which has no such part.
    NoSuchPart {
        node_id: NodeId,
        part: String,
        kind: OutputKind,
    },
    /// The node returns data and declares its fields; this is not one of them.
    UndeclaredField {
        node_id: NodeId,
        field: String,
    },
    /// The flow does not take a value of this name (`given.<name>`).
    UndeclaredGiven {
        name: String,
    },
}

/// What a name is known to point at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextRefCheck {
    Known,
    /// The node returns data and declares no fields: any field may be there.
    Unchecked,
    Refused(ContextRefProblem),
}

/// At most [`CONTEXT_NAME_MAX_CHARS`] characters of `text`, for a sentence.
fn shown(text: &str) -> &str {
    match text.char_indices().nth(CONTEXT_NAME_MAX_CHARS) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// The sentence a person reads for `problem`. `text` is the name as it was written.
#[must_use]
pub fn context_ref_problem_text(problem: &ContextRefProblem, text: &str) -> String {
    match problem {
        ContextRefProblem::Empty => "Name a value".to_owned(),
        ContextRefProblem::TooLong => {
            format!("This name is longer than {CONTEXT_NAME_MAX_CHARS} characters")
        }
        ContextRefProblem::NoPart => format!(
            "'{}' needs a part after a dot: a field, text, verdict or findings",
            shown(text)
        ),
        ContextRefProblem::RootHasNoPart { root } => format!("'{root}' has no parts"),
        ContextRefProblem::BadPart { part } => format!(
            "'{}' is not a field name: small letters, digits and _ only",
            shown(part)
        ),
        ContextRefProblem::Reserved { name } => format!(
            "'{CONTEXT_ROOT_PREVIOUS}.{name}' cannot be named: what the flow takes is the same in every round"
        ),
        ContextRefProblem::UnknownNode { node_id } => format!(
            "No agent or code node '{}' is in this flow, or it is switched off",
            shown(node_id.as_str())
        ),
        ContextRefProblem::NoSuchPart {
            node_id,
            part,
            kind,
        } => {
            let (node, part) = (shown(node_id.as_str()), shown(part));
            if *kind == OutputKind::Verdict {
                format!("'{node}' returns a verdict: it has verdict and findings, not '{part}'")
            } else if *kind == OutputKind::Code {
                format!(
                    "'{node}' returns code: it has text, summary, files, lines and commit, not '{part}'"
                )
            } else {
                format!("'{node}' returns text: it has text, not '{part}'")
            }
        }
        ContextRefProblem::UndeclaredField { node_id, field } => format!(
            "'{}' does not declare a field '{}'",
            shown(node_id.as_str()),
            shown(field)
        ),
        ContextRefProblem::UndeclaredGiven { name } => {
            format!("This flow does not take a value '{}'", shown(name))
        }
    }
}

/// Reads a name from its text. `input` and `round` stand alone; `previous.` is taken off once;
/// `given.<name>` is a value the flow takes (not after `previous.`); `input` or `round` has no
/// parts; then the node id is everything before the last dot and the part, which has a field
/// name's shape, everything after it.
///
/// # Errors
/// The [`ContextRefProblem`] of a name that cannot be read.
pub fn parse_context_ref(text: &str) -> Result<ContextRef, ContextRefProblem> {
    if text.trim().is_empty() {
        return Err(ContextRefProblem::Empty);
    }
    if text.chars().nth(CONTEXT_NAME_MAX_CHARS).is_some() {
        return Err(ContextRefProblem::TooLong);
    }
    if text == FLOW_INPUT_SOURCE {
        return Ok(ContextRef::Input);
    }
    if text == CONTEXT_ROOT_ROUND {
        return Ok(ContextRef::Round);
    }
    let (previous, rest) = match text
        .strip_prefix(CONTEXT_ROOT_PREVIOUS)
        .and_then(|s| s.strip_prefix('.'))
    {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    match rest.split('.').next().unwrap_or("") {
        GIVEN if previous => return Err(ContextRefProblem::Reserved { name: GIVEN }),
        GIVEN => {
            let name = rest.strip_prefix("given.").filter(|n| !n.is_empty());
            let name = name.ok_or(ContextRefProblem::NoPart)?.to_owned();
            let Some(part) = Some(name.clone()).filter(|n| !is_valid_data_field_name(n)) else {
                return Ok(ContextRef::Given { name });
            };
            return Err(ContextRefProblem::BadPart { part });
        }
        FLOW_INPUT_SOURCE => {
            return Err(ContextRefProblem::RootHasNoPart {
                root: FLOW_INPUT_SOURCE,
            });
        }
        CONTEXT_ROOT_ROUND => {
            return Err(ContextRefProblem::RootHasNoPart {
                root: CONTEXT_ROOT_ROUND,
            });
        }
        _ => {}
    }
    let (node_id, part) = node_part(rest)?;
    Ok(if previous {
        ContextRef::Previous { node_id, part }
    } else {
        ContextRef::Node { node_id, part }
    })
}

fn node_part(text: &str) -> Result<(NodeId, String), ContextRefProblem> {
    let Some((node, part)) = text.rsplit_once('.').filter(|(_, part)| !part.is_empty()) else {
        return Err(ContextRefProblem::NoPart);
    };
    if !is_valid_data_field_name(part) {
        return Err(ContextRefProblem::BadPart {
            part: part.to_owned(),
        });
    }
    Ok((NodeId::from(node), part.to_owned()))
}

/// The one writer of a name's text: `parse_context_ref(&context_ref_text(r)) == Ok(r)` for
/// every name [`parse_context_ref`] gives.
#[must_use]
pub fn context_ref_text(name: &ContextRef) -> String {
    match name {
        ContextRef::Input => FLOW_INPUT_SOURCE.to_owned(),
        ContextRef::Round => CONTEXT_ROOT_ROUND.to_owned(),
        ContextRef::Node { node_id, part } => format!("{node_id}.{part}"),
        ContextRef::Previous { node_id, part } => {
            format!("{CONTEXT_ROOT_PREVIOUS}.{node_id}.{part}")
        }
        ContextRef::Given { name } => format!("{GIVEN}.{name}"),
    }
}

/// The plain contract of `kind` (`Any` when there is none).
fn plain_contract(kind: Option<OutputKind>) -> OutputContract {
    node_output_contract(&OutputContract::Any, kind, &[])
}

/// What one node returns: an agent node by [`node_output_contract`] over `agent` (its agent's
/// own contract, `Any` when none is known, or the plain contract of `step_kind` where that gives
/// `Any`), a code node by its `output_kind` and, for data, its `data_fields`, a flow step by
/// `agent` as [`subflow_contract`] gives it, else by its `output_kind`. `None` for a node that
/// returns nothing a name can read.
#[must_use]
pub fn node_contract(
    node: &FlowNode,
    agent: Option<&OutputContract>,
    step_kind: Option<OutputKind>,
) -> Option<OutputContract> {
    match &node.kind {
        NodeKind::Agent {
            required_output,
            output_globs,
            ..
        } => {
            let own = node_output_contract(
                agent.unwrap_or(&OutputContract::Any),
                *required_output,
                output_globs,
            );
            Some(if own.kind() == OutputKind::Any {
                plain_contract(step_kind)
            } else {
                own
            })
        }
        NodeKind::Code {
            output_kind: OutputKind::Data,
            data_fields,
            ..
        } => Some(OutputContract::Data {
            json_schema: None,
            fields: data_fields.clone(),
        }),
        NodeKind::Code { output_kind, .. } => Some(plain_contract(Some(*output_kind))),
        NodeKind::SubFlow { output_kind, .. } => {
            Some(agent.map_or_else(|| plain_contract(Some(*output_kind)), Clone::clone))
        }
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Harness { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. } => None,
    }
}

/// Trims an optional string and returns `None` when absent or whitespace-only.
#[must_use]
pub(crate) fn non_empty_trimmed(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|value| !value.is_empty())
}

/// Returns the step (`turn_id`) declared in a flow node's UI metadata, if any.
#[must_use]
pub(crate) fn step_of(node: &FlowNode) -> Option<&StepId> {
    node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref())
}

fn agent_of<'a>(
    node: &FlowNode,
    agents: &'a BTreeMap<AgentId, AgentProfile>,
) -> Option<&'a AgentProfile> {
    if let NodeKind::Agent {
        agent_id: Some(id), ..
    } = &node.kind
    {
        agents.get(id)
    } else {
        None
    }
}

/// What each enabled agent, code node and flow step (any field: its flow is not in `graph`)
/// returns ([`node_contract`]). `disabled` says which nodes are switched off.
#[must_use]
pub fn node_contracts(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> BTreeMap<NodeId, OutputContract> {
    let steps = graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
    let step_kind = |node: &FlowNode| {
        let step = step_of(node)?;
        steps.iter().find(|s| &s.id == step)?.output_kind
    };
    let any_field = subflow_contract(None);
    (graph.nodes.iter())
        .filter(|n| !disabled(n))
        .filter_map(|n| {
            let step = matches!(n.kind, NodeKind::SubFlow { .. }).then_some(&any_field);
            let agent = agent_of(n, agents).map(|p| &p.output_contract).or(step);
            Some((n.id.clone(), node_contract(n, agent, step_kind(n))?))
        })
        .collect()
}

/// Whether `name` points at a part the node behind it has. Data has its declared fields (any
/// field when it declares none), a verdict `verdict` and `findings`, code `text`, `summary`,
/// `files`, `lines` and `commit`, every other kind `text`.
#[must_use]
pub fn check_context_ref(
    name: &ContextRef,
    contracts: &BTreeMap<NodeId, OutputContract>,
) -> ContextRefCheck {
    let (node_id, part) = match name {
        ContextRef::Input | ContextRef::Round => return ContextRefCheck::Known,
        // What the flow takes is not in `contracts`.
        ContextRef::Given { .. } => return ContextRefCheck::Unchecked,
        ContextRef::Node { node_id, part } | ContextRef::Previous { node_id, part } => {
            (node_id, part)
        }
    };
    let Some(contract) = contracts.get(node_id) else {
        let node_id = node_id.clone();
        return ContextRefCheck::Refused(ContextRefProblem::UnknownNode { node_id });
    };
    let has = match contract {
        OutputContract::Data { fields: None, .. } => return ContextRefCheck::Unchecked,
        OutputContract::Data {
            fields: Some(fields),
            ..
        } => {
            if fields.iter().any(|f| &f.name == part) {
                return ContextRefCheck::Known;
            }
            let (node_id, field) = (node_id.clone(), part.clone());
            return ContextRefCheck::Refused(ContextRefProblem::UndeclaredField { node_id, field });
        }
        OutputContract::Verdict => matches!(part.as_str(), "verdict" | "findings"),
        OutputContract::Code { .. } => CODE_PARTS.contains(&part.as_str()),
        OutputContract::Any
        | OutputContract::Text { .. }
        | OutputContract::Asset { .. }
        | OutputContract::Cards { .. } => part == "text",
    };
    if has {
        ContextRefCheck::Known
    } else {
        ContextRefCheck::Refused(ContextRefProblem::NoSuchPart {
            node_id: node_id.clone(),
            part: part.clone(),
            kind: contract.kind(),
        })
    }
}

/// [`check_context_ref`], and a value the flow takes (`given.<name>`) checked against `takes`:
/// one it does not take is refused.
#[must_use]
pub fn check_context_ref_with_takes(
    name: &ContextRef,
    contracts: &BTreeMap<NodeId, OutputContract>,
    takes: &[DataFieldDef],
) -> ContextRefCheck {
    let ContextRef::Given { name: given } = name else {
        return check_context_ref(name, contracts);
    };
    if takes.iter().any(|t| &t.name == given) {
        return ContextRefCheck::Known;
    }
    let name = given.clone();
    ContextRefCheck::Refused(ContextRefProblem::UndeclaredGiven { name })
}

/// The first field a pin's path reads: `a` of `a.b` and `a.b` of `/a.b/c`.
fn first_field(path: &str) -> &str {
    let path = path.trim();
    match path.strip_prefix('/') {
        Some(pointer) => pointer.split('/').next().unwrap_or(""),
        None => path.split('.').next().map_or("", str::trim),
    }
}

/// Every name a flow file holds today that points at a part of a node's output, checked, and
/// the field lists of its nodes: a step's "Some fields" (an undeclared field is an error), its
/// default pins (a warning), a code node's fields (errors), an agent's fields (a warning, its
/// file was edited by hand) and a node id no name can reach (a warning).
#[must_use]
pub fn context_problems(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> Vec<ValidationDiagnostic> {
    use ValidationSeverity::{Error, Warning};
    let contracts = node_contracts(graph, agents, disabled);
    let meta = graph.ui_meta.as_ref();
    let mut found = Vec::new();
    let mut report =
        |severity, code: &str, message, node: Option<&NodeId>, step: Option<&StepId>| {
            found.push(ValidationDiagnostic {
                severity,
                code: code.to_owned(),
                message,
                node_id: node.cloned(),
                edge_id: None,
                turn_id: step.cloned(),
                loop_id: None,
            });
        };
    for step in meta.map_or(&[][..], |m| &m.turns) {
        let name = shown(step.title.trim());
        for input in step.inputs.iter().flatten() {
            let StepInputDef::SelectedFields { source, fields } = input else {
                continue;
            };
            // What the session was asked is text: `custom_turns` says what else is wrong here.
            if source == FLOW_INPUT_SOURCE {
                continue;
            }
            let Some(contract) = contracts.get(&NodeId::from(source.as_str())) else {
                continue;
            };
            let (node, here) = (shown(source), Some(&step.id));
            let takes = format!("Step '{name}' takes some fields of '{node}'");
            let returns = match contract {
                OutputContract::Data {
                    fields: Some(declared),
                    ..
                } => {
                    let undeclared = |f: &&String| {
                        !f.trim().is_empty() && !declared.iter().any(|d| &d.name == *f)
                    };
                    for field in fields.iter().filter(undeclared) {
                        let message = format!(
                            "Step '{name}' takes the field '{}' of '{node}', which '{node}' does not declare",
                            shown(field)
                        );
                        report(Error, "step_input_field_unknown", message, None, here);
                    }
                    continue;
                }
                OutputContract::Data { fields: None, .. } => {
                    let message =
                        format!("{takes}, which declares no fields: their names are not checked");
                    report(Warning, "step_input_field_unchecked", message, None, here);
                    continue;
                }
                // An output of any kind may be a structured value.
                OutputContract::Any => continue,
                OutputContract::Verdict => "a verdict",
                OutputContract::Text { .. } => "text",
                // What it changed is handed by the names of its parts.
                OutputContract::Code { .. } => {
                    let other = |f: &String| !CHANGE_PARTS.contains(&f.trim());
                    if fields.iter().any(other) {
                        let message = format!(
                            "{takes}, which returns code: only its summary, files, lines and commit are handed"
                        );
                        report(Warning, "step_input_not_data", message, None, here);
                    }
                    continue;
                }
                OutputContract::Asset { .. } => "an asset",
                OutputContract::Cards { .. } => "cards",
            };
            let message = format!("{takes}, which returns {returns}: nothing will be handed");
            report(Warning, "step_input_not_data", message, None, here);
        }
    }
    // A pin keeps its own reading of its path (`resolve_field_path`): only the first field is
    // checked, and only against nodes that all declare their fields.
    for pin in meta.and_then(|m| m.default_pins.as_deref()).unwrap_or(&[]) {
        let (sources, node, step, path) = match &pin.source {
            DashboardPinSource::Kpi { .. } => continue,
            DashboardPinSource::NodeOutput {
                node_id,
                field_path,
            } => (
                contracts.get(node_id).into_iter().collect::<Vec<_>>(),
                Some(node_id),
                None,
                field_path,
            ),
            DashboardPinSource::StepOutput {
                step_id,
                field_path,
            } => {
                let last = step_last_nodes(graph, step_id, disabled);
                let sources = last.iter().filter_map(|n| contracts.get(&n.id)).collect();
                (sources, None, Some(step_id), field_path)
            }
        };
        let field = first_field(path);
        let undeclared = |c: &&OutputContract| {
            matches!(c, OutputContract::Data { fields: Some(fields), .. }
                if !fields.iter().any(|f| f.name == field))
        };
        if !field.is_empty() && !sources.is_empty() && sources.iter().all(undeclared) {
            let message = format!(
                "The pin '{}' reads the field '{}', which no node it reads from declares",
                shown(&pin.name),
                shown(field)
            );
            report(Warning, "pin_field_unknown", message, node, step);
        }
    }
    for node in graph.nodes.iter().filter(|n| !disabled(n)) {
        let at = Some(&node.id);
        if let NodeKind::Code {
            output_kind,
            data_fields: Some(fields),
            ..
        } = &node.kind
        {
            let trimmed = node.label.trim();
            let label = shown(if trimmed.is_empty() {
                node.id.as_str()
            } else {
                trimmed
            });
            if *output_kind == OutputKind::Data {
                for problem in validate_data_fields(fields) {
                    let message = format!("Code node '{label}': {}", problem.message);
                    report(Error, "code_fields_invalid", message, at, None);
                }
            } else {
                let message =
                    format!("The code node '{label}' lists fields but does not return data");
                report(Error, "code_fields_without_data", message, at, None);
            }
        }
        if let Some(agent) = agent_of(node, agents)
            && let OutputContract::Data {
                fields: Some(fields),
                ..
            } = &agent.output_contract
        {
            let name = shown(&agent.name);
            for problem in validate_data_fields(fields) {
                let message = format!("Agent '{name}': {}", problem.message);
                report(Warning, "agent_fields_invalid", message, at, None);
            }
        }
        if contracts.contains_key(&node.id) && ROOTS.contains(&node.id.as_str()) {
            let message = format!(
                "The node id '{}' is also a reserved name, so nothing can read its output by name",
                shown(node.id.as_str())
            );
            report(Warning, "context_name_shadowed", message, at, None);
        }
    }
    found
}

/// One recorded value read by its contract: data as its top-level fields (an object only), a
/// verdict as pass or fail with its findings, an asset as nothing, code as what its change set
/// gave ([`changes_value`], as the session's round reads it) or else as text, every other kind
/// as text. `None` for an asset or a value that cannot be read.
#[must_use]
pub fn context_value(sample: &RoundOutputSample) -> Option<ContextNodeValue> {
    let value = &sample.value;
    let kind = (sample.contract.as_ref()).map_or(OutputKind::Any, OutputContract::kind);
    if kind == OutputKind::Code
        && value.get("kind").and_then(Value::as_str) == Some("changes")
        && let Ok(changes) = serde_json::from_value(value.clone())
    {
        return Some(changes);
    }
    match kind {
        OutputKind::Data => value.as_object().map(|map| ContextNodeValue::Data {
            fields: map.clone().into_iter().collect(),
        }),
        OutputKind::Verdict => {
            let passed = verdict_approval(&FlowValue::Json(value.clone()))?;
            let findings = (value.get("findings").and_then(Value::as_array).into_iter())
                .flatten()
                .filter_map(|f| f.as_str().or_else(|| f.get("message")?.as_str()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            Some(ContextNodeValue::Verdict { passed, findings })
        }
        OutputKind::Asset => None,
        OutputKind::Any | OutputKind::Text | OutputKind::Code | OutputKind::Cards => {
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            Some(ContextNodeValue::Text { text })
        }
    }
}

/// What a change set of a node that returns code gives as its value: the subject of its newest
/// commit that is not the app's checkpoint (empty when it lists none), the paths it lists that are relative to its folder (never
/// an absolute or `..` path), its lines added plus removed, the commit it ended at and `text`,
/// what the node said.
#[must_use]
pub fn changes_value(record: &ChangeSetRecord, text: Option<String>) -> ContextNodeValue {
    let summary = (record.commits.iter())
        .find(|c| !CHECKPOINT_SUBJECTS.iter().any(|p| c.subject.starts_with(p)))
        .map(|c| c.subject.clone());
    let files = (record.summary.files.iter())
        .filter(|f| is_safe_relative_path(&f.path))
        .take(CHANGE_SET_MAX_FILES);
    ContextNodeValue::Changes {
        summary: summary.unwrap_or_default(),
        files: files.map(|f| f.path.clone()).collect(),
        lines: (record.summary.insertions).saturating_add(record.summary.deletions),
        commit: record.head_sha.clone(),
        text,
    }
}

/// The values one round holds: what the session was asked, the round's number, and by node
/// what it returned in this round (`now`) and in the round before (`before`, never read in
/// round 1). A later sample of one node replaces an earlier one, also when it cannot be read.
#[must_use]
pub fn context_snapshot(
    input: &str,
    round: NonZeroU32,
    now: &[RoundOutputSample],
    before: &[RoundOutputSample],
) -> FlowContextSnapshot {
    let values = |samples: &[RoundOutputSample]| {
        let mut kept = BTreeMap::new();
        for sample in samples {
            let Some(node_id) = &sample.node_id else {
                continue;
            };
            match context_value(sample) {
                Some(value) => kept.insert(node_id.clone(), value),
                None => kept.remove(node_id),
            };
        }
        kept
    };
    let before = if round > NonZeroU32::MIN { before } else { &[] };
    FlowContextSnapshot {
        input: input.to_owned(),
        round,
        nodes: values(now),
        previous: values(before),
        given: None,
    }
}

/// The value behind `name`, or `None` when it does not exist (yet): a verdict reads as `pass`
/// or `fail`, its findings as one per line; the files a node changed as a list.
#[must_use]
pub fn resolve_context_ref(name: &ContextRef, snapshot: &FlowContextSnapshot) -> Option<Value> {
    let (values, node_id, part) = match name {
        ContextRef::Input => return Some(Value::from(snapshot.input.as_str())),
        ContextRef::Round => return Some(Value::from(snapshot.round.get())),
        ContextRef::Given { name } => {
            return (snapshot.given.as_ref()?.get(name)).map(|v| Value::from(v.as_str()));
        }
        ContextRef::Node { node_id, part } => (&snapshot.nodes, node_id, part),
        ContextRef::Previous { node_id, part } => (&snapshot.previous, node_id, part),
    };
    match (values.get(node_id)?, part.as_str()) {
        (ContextNodeValue::Data { fields }, field) => fields.get(field).cloned(),
        (ContextNodeValue::Verdict { passed, .. }, "verdict") => {
            Some(Value::from(if *passed { "pass" } else { "fail" }))
        }
        (ContextNodeValue::Verdict { findings, .. }, "findings") => {
            Some(Value::from(findings.join("\n")))
        }
        (
            ContextNodeValue::Text { text }
            | ContextNodeValue::Changes {
                text: Some(text), ..
            },
            "text",
        ) => Some(Value::from(text.as_str())),
        (ContextNodeValue::Changes { summary, .. }, "summary") => {
            Some(Value::from(summary.as_str()))
        }
        (ContextNodeValue::Changes { files, .. }, "files") => Some(Value::from(files.clone())),
        (ContextNodeValue::Changes { lines, .. }, "lines") => Some(Value::from(*lines)),
        (ContextNodeValue::Changes { commit, .. }, "commit") => Some(Value::from(commit.as_str())),
        (
            ContextNodeValue::Verdict { .. }
            | ContextNodeValue::Text { .. }
            | ContextNodeValue::Changes { .. },
            _,
        ) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use flow_contracts::{AgentConfigFile, FlowConfigFile, FlowEngineBackend as _};
    use serde_json::json;

    use super::*;
    use crate::{
        TurnRoundFlowEngine, ValidationContext, builder_draft::draft_agent_to_provisional_profile,
        validate_flow_diagnostics,
    };

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// `tests/fixtures/context-name-cases.json`, which the TypeScript twin runs too.
    fn cases() -> TestResult<Value> {
        let raw = include_str!("../../../tests/fixtures/context-name-cases.json");
        Ok(serde_json::from_str(raw)?)
    }

    fn group<'a>(cases: &'a Value, name: &str) -> TestResult<&'a Vec<Value>> {
        Ok(cases[name].as_array().ok_or(format!("no {name}"))?)
    }

    fn parse(text: &str) -> TestResult<ContextRef> {
        Ok(parse_context_ref(text).map_err(|p| format!("{text}: {p:?}"))?)
    }

    fn node(id: &str, kind: Value, meta: Value) -> Value {
        json!({ "id": id, "label": id, "position": { "x": 0.0, "y": 0.0 }, "kind": kind,
            "inputs": [], "outputs": [], "ui_meta": meta })
    }

    fn agent(id: &str, agent: &str, step: &str, required: Option<&str>) -> Value {
        let kind = json!({ "Agent": { "agent_id": agent, "output_globs": [],
            "required_output": required } });
        node(id, kind, json!({ "turn_id": step }))
    }

    fn code(id: &str, output_kind: &str, fields: Value, step: &str) -> Value {
        let kind = json!({ "Code": { "language": "Python", "script": "print(1)",
            "output_kind": output_kind, "data_fields": fields } });
        node(id, kind, json!({ "turn_id": step }))
    }

    fn flow(nodes: Vec<Value>, turns: Value, pins: Value) -> TestResult<FlowGraph> {
        Ok(serde_json::from_value(json!({
            "id": "flow", "name": "Flow", "description": "", "nodes": nodes, "edges": [],
            "ui_meta": { "turns": turns, "is_template": false, "default_pins": pins },
        }))?)
    }

    fn priced() -> Value {
        json!({ "kind": "data", "json_schema": null,
            "fields": [{ "name": "total_eur", "field_type": "number" }] })
    }

    /// The commit the change sets of these tests end at, as the shared cases name it.
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    /// A change set whose commits have `subjects`, newest first, and whose files have `paths`.
    fn change_set(
        subjects: &[&str],
        paths: &[&str],
        (added, removed): (u32, u32),
    ) -> TestResult<ChangeSetRecord> {
        let commits: Vec<Value> = (subjects.iter())
            .map(
                |s| json!({ "sha": HEAD, "subject": s, "author": "Ada", "committed_at_utc_ms": 4 }),
            )
            .collect();
        let files: Vec<Value> = (paths.iter())
            .map(|p| json!({ "path": p, "status": "modified", "insertions": 1, "deletions": 0 }))
            .collect();
        Ok(serde_json::from_value(json!({
            "id": "chs_1", "session_id": "ses_1", "turn_id": "trn_build", "round": 2,
            "attempt": 1, "run_id": "run_1", "folder_id": "fld_1",
            "branch": "prometheon/session-0a1b2c3d", "base_sha": "a".repeat(40),
            "head_sha": HEAD, "review_base_sha": "a".repeat(40), "node_ids": ["builder"],
            "last_node_id": "builder", "commits": commits, "commit_count": subjects.len(),
            "summary": { "files": files, "insertions": added, "deletions": removed },
            "diff": "stored", "recorded_at_utc_ms": 5,
        }))?)
    }

    /// Agents named after the contract they return.
    fn agents() -> TestResult<BTreeMap<AgentId, AgentProfile>> {
        let raw = include_str!("../../../definitions/agents/agt_starter_qa.json");
        let base = draft_agent_to_provisional_profile(&serde_json::from_str(raw)?, 0);
        let bad = json!({ "kind": "data", "json_schema": null,
            "fields": [{ "name": "Bad", "field_type": "number" }] });
        let contracts = [
            ("agt_data", priced()),
            ("agt_free", json!({ "kind": "data", "json_schema": null })),
            ("agt_any", json!({ "kind": "any" })),
            ("agt_text", json!({ "kind": "text", "expected_files": [] })),
            ("agt_bad", bad),
        ];
        let mut agents = BTreeMap::new();
        for (id, contract) in contracts {
            let output_contract = serde_json::from_value(contract)?;
            let (id, name) = (AgentId::new(id), id.to_owned());
            let profile = AgentProfile {
                id: id.clone(),
                name,
                output_contract,
                ..base.clone()
            };
            agents.insert(id, profile);
        }
        Ok(agents)
    }

    #[test]
    fn names_read_and_write_as_the_shared_cases_say() -> TestResult {
        let cases = cases()?;
        assert_eq!(cases["name_max_chars"], json!(CONTEXT_NAME_MAX_CHARS));
        let given = group(&cases["given"], "parse")?;
        assert!(given.len() >= 5);
        for case in group(&cases, "parse")?.iter().chain(given) {
            let text = case["text"].as_str().ok_or("text")?;
            match parse_context_ref(text) {
                Ok(name) => {
                    assert_eq!(serde_json::to_value(&name)?, case["ref"], "{text}");
                    assert_eq!(context_ref_text(&name), text);
                }
                Err(problem) => {
                    assert_eq!(serde_json::to_value(&problem)?, case["problem"], "{text}");
                    assert_eq!(context_ref_problem_text(&problem, text), case["error"]);
                }
            }
        }
        assert_eq!(parse_context_ref("  \t\n"), Err(ContextRefProblem::Empty));
        assert_eq!(
            parse_context_ref("previous.given"),
            Err(ContextRefProblem::Reserved { name: "given" })
        );
        assert_eq!(
            parse_context_ref("previous.given.topic"),
            Err(ContextRefProblem::Reserved { name: "given" })
        );
        assert_eq!(
            parse_context_ref("previous.input.text"),
            Err(ContextRefProblem::RootHasNoPart { root: "input" })
        );
        assert_eq!(
            parse_context_ref("previous.round.x"),
            Err(ContextRefProblem::RootHasNoPart { root: "round" })
        );
        let over = "é".repeat(CONTEXT_NAME_MAX_CHARS + 5);
        assert_eq!(
            context_ref_problem_text(&ContextRefProblem::NoPart, &over),
            format!(
                "'{}' needs a part after a dot: a field, text, verdict or findings",
                "é".repeat(CONTEXT_NAME_MAX_CHARS)
            )
        );
        Ok(())
    }

    #[test]
    fn each_node_returns_what_its_agent_or_its_code_declares() -> TestResult {
        let agents = agents()?;
        let fields = json!([{ "name": "total_eur", "field_type": "number" }]);
        let mut off = agent("off", "agt_data", "s1", None);
        off["ui_meta"]["enabled"] = json!(false);
        let graph = flow(
            vec![
                agent("own", "agt_data", "s1", None),
                agent("asked", "agt_data", "s1", Some("Verdict")),
                agent("free", "agt_any", "s1", None),
                code("calc", "Data", fields.clone(), "s1"),
                code("note", "Text", Value::Null, "s1"),
                code("raw", "Any", Value::Null, "s1"),
                off,
                node(
                    "gate",
                    json!({ "Router": { "routes": [] } }),
                    json!({ "turn_id": "s1" }),
                ),
            ],
            json!([{ "id": "s1", "order_index": 1, "title": "Price", "description": "",
                "output_kind": "Text" }]),
            Value::Null,
        )?;
        let data = &agents[&AgentId::new("agt_data")].output_contract;
        let text = node_output_contract(&OutputContract::Any, Some(OutputKind::Text), &[]);
        let want: BTreeMap<NodeId, OutputContract> = [
            ("own", node_output_contract(data, None, &[])),
            (
                "asked",
                node_output_contract(data, Some(OutputKind::Verdict), &[]),
            ),
            ("free", text.clone()),
            (
                "calc",
                OutputContract::Data {
                    json_schema: None,
                    fields: Some(serde_json::from_value(fields)?),
                },
            ),
            ("note", text),
            ("raw", OutputContract::Any),
        ]
        .into_iter()
        .map(|(id, contract)| (NodeId::from(id), contract))
        .collect();
        let off = |n: &FlowNode| n.ui_meta.as_ref().is_some_and(|m| m.enabled == Some(false));
        assert_eq!(node_contracts(&graph, &agents, &off), want);
        assert_eq!(want[&NodeId::from("own")], *data);
        assert_eq!(want[&NodeId::from("asked")], OutputContract::Verdict);
        Ok(())
    }

    #[test]
    fn a_name_is_checked_against_what_its_node_returns() -> TestResult {
        let cases = cases()?;
        let contracts: BTreeMap<NodeId, OutputContract> =
            serde_json::from_value(cases["contracts"].clone())?;
        let takes: Vec<DataFieldDef> = serde_json::from_value(cases["given"]["takes"].clone())?;
        // The two-argument check leaves a value the flow takes to the caller.
        let size = parse("given.size")?;
        assert_eq!(
            check_context_ref(&size, &contracts),
            ContextRefCheck::Unchecked
        );
        let given = group(&cases["given"], "check")?;
        for case in group(&cases, "check")?.iter().chain(given) {
            let text = case["text"].as_str().ok_or("text")?;
            let check = check_context_ref_with_takes(&parse(text)?, &contracts, &takes);
            let (word, problem) = match &check {
                ContextRefCheck::Known => ("known", None),
                ContextRefCheck::Unchecked => ("unchecked", None),
                ContextRefCheck::Refused(problem) => ("refused", Some(problem)),
            };
            assert_eq!(case["check"], word, "{text}");
            if let Some(problem) = problem {
                assert_eq!(serde_json::to_value(problem)?, case["problem"], "{text}");
                assert_eq!(context_ref_problem_text(problem, text), case["error"]);
            }
        }
        Ok(())
    }

    #[test]
    fn the_validator_reports_each_name_and_field_list_on_its_step_or_node() -> TestResult {
        let agents = agents()?;
        let bad = json!([{ "name": "Bad", "field_type": "number" }]);
        let mut off = agent("off", "agt_bad", "s1", None);
        off["ui_meta"]["enabled"] = json!(false);
        let mut calc = code("calc", "Text", bad.clone(), "s1");
        calc["label"] = json!("   ");
        let take = |source: &str, fields: Value| json!({ "mode": "selected_fields", "source": source, "fields": fields });
        let pin = |name: &str, source: Value| json!({ "name": name, "source": source });
        let graph = flow(
            vec![
                agent("pricer", "agt_data", "s1", None),
                agent("scout", "agt_free", "s1", None),
                agent("writer", "agt_text", "s1", None),
                agent("judge", "agt_data", "s1", Some("Verdict")),
                agent("any_out", "agt_any", "s1", None),
                agent("round", "agt_text", "s1", None),
                agent("round.helper", "agt_text", "s1", None),
                agent("bad", "agt_bad", "s1", Some("Verdict")),
                off,
                calc,
                code("calc2", "Data", bad, "s1"),
                code("built", "Code", json!(null), "s1"),
                code("built2", "Code", json!(null), "s1"),
                agent("qa", "agt_data", "s2", None),
            ],
            json!([
                { "id": "s1", "order_index": 1, "title": "Price", "description": "" },
                { "id": "s2", "order_index": 2, "title": "Review", "description": "", "inputs": [
                    take("pricer", json!(["total_eur", "vat"])),
                    take("scout", json!(["any"])),
                    take("writer", json!(["summary"])),
                    take("judge", json!(["verdict"])),
                    take("any_out", json!(["x"])),
                    take("input", json!(["x"])),
                    take("built", json!(["files", "commit"])),
                    take("built2", json!(["files", "diff"])),
                ] },
            ]),
            json!([
                pin(
                    "vat",
                    json!({ "kind": "node_output", "node_id": "pricer", "field_path": "vat" })
                ),
                pin(
                    "ptr",
                    json!({ "kind": "node_output", "node_id": "pricer", "field_path": "/a.b/0" })
                ),
                pin(
                    "total",
                    json!({ "kind": "node_output", "node_id": "pricer", "field_path": " total_eur . 0" })
                ),
                pin(
                    "step",
                    json!({ "kind": "step_output", "step_id": "s2", "field_path": "/vat/0" })
                ),
                pin(
                    "said",
                    json!({ "kind": "node_output", "node_id": "writer", "field_path": "x" })
                ),
            ]),
        )?;
        let (harnesses, installed, disabled) = (BTreeMap::new(), BTreeSet::new(), BTreeSet::new());
        let ctx = ValidationContext {
            agents: &agents,
            harnesses: &harnesses,
            installed_harnesses: &installed,
            disabled_nodes: &disabled,
        };
        let res = validate_flow_diagnostics(&graph, &ctx);
        let ours = [
            "step_input_field_unknown",
            "step_input_field_unchecked",
            "step_input_not_data",
            "pin_field_unknown",
            "code_fields_without_data",
            "code_fields_invalid",
            "agent_fields_invalid",
            "context_name_shadowed",
        ];
        let id = |v: &Option<NodeId>| v.as_ref().map(|n| n.0.clone());
        let mut found: Vec<_> = (res.errors.iter().map(|d| ("error", d)))
            .chain(res.warnings.iter().map(|d| ("warning", d)))
            .filter(|(_, d)| ours.contains(&d.code.as_str()))
            .map(|(sev, d)| {
                (
                    d.code.clone(),
                    sev,
                    id(&d.node_id),
                    d.turn_id.as_ref().map(|t| t.0.clone()),
                )
            })
            .collect();
        found.sort();
        let row = |code: &str, sev, node: Option<&str>, step: Option<&str>| {
            (
                code.to_owned(),
                sev,
                node.map(str::to_owned),
                step.map(str::to_owned),
            )
        };
        let mut want = vec![
            row("step_input_field_unknown", "error", None, Some("s2")),
            row("step_input_field_unchecked", "warning", None, Some("s2")),
            row("step_input_not_data", "warning", None, Some("s2")),
            row("step_input_not_data", "warning", None, Some("s2")),
            row("step_input_not_data", "warning", None, Some("s2")),
            row("pin_field_unknown", "warning", Some("pricer"), None),
            row("pin_field_unknown", "warning", Some("pricer"), None),
            row("pin_field_unknown", "warning", None, Some("s2")),
            row("code_fields_without_data", "error", Some("calc"), None),
            row("code_fields_invalid", "error", Some("calc2"), None),
            row("agent_fields_invalid", "warning", Some("bad"), None),
            row("context_name_shadowed", "warning", Some("round"), None),
        ];
        want.sort();
        assert_eq!(found, want);
        fn messages<'a>(list: &'a [ValidationDiagnostic], code: &str) -> Vec<&'a str> {
            list.iter()
                .filter(|d| d.code == code)
                .map(|d| d.message.as_str())
                .collect()
        }
        assert_eq!(
            messages(&res.errors, "step_input_field_unknown"),
            vec![
                "Step 'Review' takes the field 'vat' of 'pricer', which 'pricer' does not declare"
            ]
        );
        assert_eq!(
            messages(&res.errors, "code_fields_without_data"),
            vec!["The code node 'calc' lists fields but does not return data"]
        );
        assert_eq!(
            messages(&res.errors, "code_fields_invalid"),
            vec![
                "Code node 'calc2': Data field name 'Bad' must start with a lowercase letter and contain only lowercase letters, digits, and underscores."
            ]
        );
        assert_eq!(
            messages(&res.warnings, "step_input_field_unchecked"),
            vec![
                "Step 'Review' takes some fields of 'scout', which declares no fields: their names are not checked"
            ]
        );
        assert_eq!(
            messages(&res.warnings, "step_input_not_data"),
            vec![
                "Step 'Review' takes some fields of 'writer', which returns text: nothing will be handed",
                "Step 'Review' takes some fields of 'judge', which returns a verdict: nothing will be handed",
                "Step 'Review' takes some fields of 'built2', which returns code: only its summary, files, lines and commit are handed",
            ]
        );
        assert_eq!(
            messages(&res.warnings, "pin_field_unknown"),
            vec![
                "The pin 'vat' reads the field 'vat', which no node it reads from declares",
                "The pin 'ptr' reads the field 'a.b', which no node it reads from declares",
                "The pin 'step' reads the field 'vat', which no node it reads from declares",
            ]
        );
        assert_eq!(
            messages(&res.warnings, "agent_fields_invalid"),
            vec![
                "Agent 'agt_bad': Data field name 'Bad' must start with a lowercase letter and contain only lowercase letters, digits, and underscores."
            ]
        );
        assert_eq!(
            messages(&res.warnings, "context_name_shadowed"),
            vec![
                "The node id 'round' is also a reserved name, so nothing can read its output by name"
            ]
        );
        Ok(())
    }

    #[test]
    fn every_shipped_flow_has_nothing_to_report() -> TestResult {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../definitions");
        let read = |path: std::path::PathBuf| std::fs::read_to_string(path);
        let mut agents = BTreeMap::new();
        for entry in std::fs::read_dir(format!("{root}/agents"))? {
            let config: AgentConfigFile = serde_json::from_str(&read(entry?.path())?)?;
            let profile = draft_agent_to_provisional_profile(&config, 0);
            agents.insert(config.agent_id, profile);
        }
        let mut flows = 0;
        for entry in std::fs::read_dir(format!("{root}/flows"))? {
            let config: FlowConfigFile = serde_json::from_str(&read(entry?.path())?)?;
            let graph = TurnRoundFlowEngine.compile_config_to_graph(&config)?;
            let found = context_problems(&graph, &agents, &|_| false);
            assert!(found.is_empty(), "{}: {found:?}", config.flow_id);
            flows += 1;
        }
        assert!(flows >= 10 && !agents.is_empty());
        Ok(())
    }

    #[test]
    fn a_change_set_gives_its_newest_subject_its_paths_its_lines_and_its_head() -> TestResult {
        let many: Vec<String> = (0..=CHANGE_SET_MAX_FILES)
            .map(|n| format!("f{n}.rs"))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let parser = ["src/parse.rs", "README.md"];
        type Case<'a> = (&'a [&'a str], &'a [&'a str], (u32, u32));
        type Want<'a> = (&'a str, &'a [&'a str], u32);
        let outside = ["/etc/passwd", "../up.rs", "src/ok.rs", "a/../../b.rs"];
        let checkpoint = "flow checkpoint refs/flows/run/builder/iter_1";
        let readable = "Checkpoint: the work builder left uncommitted";
        let cases: [(Case, Want); 7] = [
            (
                (&["Add the parser", "Start the parser"], &parser, (9, 3)),
                ("Add the parser", &parser, 12),
            ),
            ((&[], &[], (0, 0)), ("", &[], 0)),
            // Only the folder's own relative paths are kept (CHANGES-04F).
            ((&["Fix"], &outside, (1, 0)), ("Fix", &["src/ok.rs"], 1)),
            // The app's checkpoint of the node's work never gives the summary.
            ((&[checkpoint, "Fix"], &[], (0, 0)), ("Fix", &[], 0)),
            ((&[checkpoint], &[], (0, 0)), ("", &[], 0)),
            ((&[readable, "Fix"], &[], (0, 0)), ("Fix", &[], 0)),
            (
                (&["Rename every file"], &many, (u32::MAX, 1)),
                ("Rename every file", &many[..CHANGE_SET_MAX_FILES], u32::MAX),
            ),
        ];
        for ((subjects, paths, lines), (summary, files, total)) in cases {
            let value = changes_value(&change_set(subjects, paths, lines)?, None);
            let files = files.iter().map(|&p| p.to_owned()).collect();
            let summary = summary.to_owned();
            let (lines, commit) = (total, HEAD.to_owned());
            let expected = ContextNodeValue::Changes {
                summary,
                files,
                lines,
                commit,
                text: None,
            };
            assert_eq!(value, expected);
        }
        Ok(())
    }

    #[test]
    fn a_round_s_values_resolve_by_name() -> TestResult {
        let cases = cases()?;
        let sample = |node: Option<&str>, contract: Value, value: Value| -> TestResult<_> {
            let contract = Some(serde_json::from_value(contract)?);
            let node_id = node.map(NodeId::from);
            Ok(RoundOutputSample {
                step_id: None,
                node_id,
                contract,
                value,
            })
        };
        let verdict = json!({ "kind": "verdict" });
        let text = json!({ "kind": "text", "expected_files": [] });
        let asset = json!({ "kind": "asset", "accepted_mimes": [] });
        let code = json!({ "kind": "code", "check_command": null });
        let findings = json!(["No test covers a refund",
            { "message": "The total leaves out VAT", "severity": "error" }]);
        let now = [
            sample(Some("writer"), text.clone(), json!("A first draft"))?,
            sample(
                Some("pricer"),
                priced(),
                json!({ "total_eur": 41.5, "note": ["net", "gross"] }),
            )?,
            sample(
                Some("agent-qa"),
                verdict.clone(),
                json!({ "verdict": "rejected", "findings": findings }),
            )?,
            sample(
                Some("writer"),
                text.clone(),
                json!("The order comes to 41.50 euros."),
            )?,
            sample(Some("artist"), asset, json!({ "path": "cover.png" }))?,
            sample(Some("builder"), code, json!("Nothing left to change."))?,
            sample(None, text, json!("What the step returned"))?,
        ];
        let before = [
            sample(Some("pricer"), priced(), json!({ "total_eur": 39 }))?,
            sample(Some("agent-qa"), verdict, json!("Approved."))?,
        ];
        let round = |n| NonZeroU32::new(n).ok_or("round 0");
        let input = cases["snapshot"]["input"].as_str().ok_or("input")?;
        let mut second = context_snapshot(input, round(2)?, &now, &before);
        let parser = change_set(
            &["Add the parser", "Start the parser"],
            &["src/parse.rs", "README.md"],
            (9, 3),
        )?;
        let text = Some("Parser added".to_owned());
        second
            .previous
            .insert(NodeId::from("builder"), changes_value(&parser, text));
        assert_eq!(serde_json::to_value(&second)?, cases["snapshot"]);
        second.given = Some(serde_json::from_value(cases["given"]["values"].clone())?);
        let given = group(&cases["given"], "resolve")?;
        for case in group(&cases, "resolve")?.iter().chain(given) {
            let text = case["text"].as_str().ok_or("text")?;
            let value = resolve_context_ref(&parse(text)?, &second);
            assert_eq!(value, case.get("value").cloned(), "{text}");
        }
        // Round 1 has no round before, whatever is handed as one.
        let first = context_snapshot(input, round(1)?, &before, &now);
        assert!(first.previous.is_empty());
        let total = resolve_context_ref(&parse("pricer.total_eur")?, &first);
        assert_eq!(total, Some(json!(39)));
        assert_eq!(
            resolve_context_ref(&parse("previous.pricer.total_eur")?, &first),
            None
        );
        Ok(())
    }
}

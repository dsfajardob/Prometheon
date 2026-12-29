//! Team handovers (HANDOVER-02), pure: what a flow step returns, the uses an interface change
//! breaks, briefs, the parent's check and the note. Agents' text is fenced; every text bounded.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    ChildHandoverStatus, ContextNodeValue, ContextRef, FLOW_RETURNS_MAX, FindingSeverity,
    FlowConfigFile, FlowContextSnapshot, FlowGraph, FlowId, FlowInterfaceBreakage,
    FlowInterfaceDef, FlowNode, FlowReturnDef, FlowSubFlowBindingDef, FlowTurnDef, FlowUsageRef,
    FlowValue, HANDOVER_ASSETS_MAX, HANDOVER_DELIVERIES_MAX, HANDOVER_NOTE_MAX_CHARS,
    HANDOVER_OPEN_ITEMS_MAX, HandoverAssetItem, HandoverBranchDelivery, NodeId, NodeKind,
    OutputCheckContext, OutputCheckResult, OutputContract, OutputEvidence, OutputFinding,
    OutputKind, RESERVED_HANDOVER_FIELDS, SUBFLOW_INPUT_MAX_CHARS, StepMode, StructuredCardDraft,
    SubFlowGivenValue,
    projects_agents::{DataFieldDef, DataFieldType},
};
use serde_json::Value;

use crate::{
    custom_turns::step_last_nodes,
    flow_context::{ContextRefCheck, check_context_ref, parse_context_ref, resolve_context_ref},
    output_checks::output_check_for,
    prompt_composer::node_output_contract,
    prompt_history::backtick_fence,
    secret_mask::mask_secrets,
    subflow_validation::return_kind_ok,
};

/// What a flow that works cards returns whatever it declares: `summary` is text, the rest lists.
pub const CARD_FLOW_RETURNS: [&str; 6] = ["spec", "cards", "delivery", "summary", "open", "assets"];
/// The codes of [`step_breakages`].
pub const MISSING_REQUIRED_GIVEN: &str = "subflow_missing_required_given";
pub const INCOMPATIBLE_RETURN_KIND: &str = "subflow_incompatible_return_kind";
pub const BROKEN_RETURN_REF: &str = "subflow_broken_return_ref";

/// Whether a flow works cards: one of its steps runs once per card.
#[must_use]
pub fn is_card_flow(steps: &[FlowTurnDef]) -> bool {
    (steps.iter()).any(|s| s.step_mode == Some(StepMode::PerCardLoop))
}

/// What a flow with `interface` declares it returns, at most [`FLOW_RETURNS_MAX`].
#[must_use]
pub fn declared_returns(interface: Option<&FlowInterfaceDef>) -> &[FlowReturnDef] {
    let all = interface.map_or(&[][..], |i| &i.returns);
    all.get(..FLOW_RETURNS_MAX).unwrap_or(all)
}

fn field(name: &str, field_type: DataFieldType) -> DataFieldDef {
    let (name, required, description) = (name.to_owned(), false, None);
    DataFieldDef {
        name,
        field_type,
        required,
        description,
    }
}

/// What a flow step running `target` returns: its declared and card fields and `status`,
/// `reason`, `handover`, `session`; any field when `target` is unknown or returns nothing fixed.
#[must_use]
pub fn subflow_contract(target: Option<&FlowConfigFile>) -> OutputContract {
    let fields = target.and_then(|flow| {
        let declared = declared_returns(flow.interface.as_deref());
        let cards = is_card_flow(&flow.turns);
        let own = (declared.iter()).map(|r| field(&r.name, r.field_type));
        let kind =
            |n: &str| [DataFieldType::List, DataFieldType::Text][usize::from(n == "summary")];
        let fixed = (CARD_FLOW_RETURNS.iter().filter(|_| cards)).map(|n| field(n, kind(n)));
        let all = (RESERVED_HANDOVER_FIELDS.iter()).map(|n| field(n, DataFieldType::Text));
        (cards || !declared.is_empty()).then(|| own.chain(fixed).chain(all).collect())
    });
    OutputContract::Data {
        json_schema: None,
        fields,
    }
}

/// At most `max` characters of `text`.
fn cut(mut text: String, max: usize) -> String {
    if let Some((at, _)) = text.char_indices().nth(max) {
        text.truncate(at);
    }
    text
}

/// A label or title on one line, at most 200 characters.
fn one_line(text: &str) -> String {
    cut(text.trim().replace(['\n', '\r'], " "), 200)
}

fn text_of(value: &Value) -> String {
    (value.as_str()).map_or_else(|| value.to_string(), str::to_owned)
}

/// `text` in a fenced block on lines of its own.
fn push_fenced(out: &mut String, text: &str) {
    use std::fmt::Write as _;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    let fence = backtick_fence(text);
    let _ = writeln!(out, "{fence}\n{text}\n{fence}");
}

/// Each `{name}` of `template` shaped like a name of the flow context: its braces' range, the name.
#[must_use]
pub fn template_names(template: &str) -> Vec<(usize, usize, &str)> {
    let (mut found, mut at) = (Vec::new(), 0);
    while let Some(open) = template.get(at..).and_then(|t| t.find('{')).map(|i| at + i) {
        let Some(len) = (template.get(open + 1..)).and_then(|t| t.find('}')) else {
            break;
        };
        let (inner, close) = (&template[open + 1..open + 1 + len], open + 1 + len);
        at = inner.rfind('{').map_or(close + 1, |again| open + 1 + again);
        let name_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
        if at == close + 1 && !inner.is_empty() && inner.chars().all(name_char) {
            found.push((open, close + 1, inner));
        }
    }
    found
}

/// The brief a flow step hands its flow: each `{name}` of `template` replaced by its value in
/// `context` (fenced unless `input` or `round`; nothing while it has none), bounded.
#[must_use]
pub fn render_subflow_input_template(template: &str, context: &FlowContextSnapshot) -> String {
    let (mut out, mut at) = (String::new(), 0);
    for (start, end, text) in template_names(template) {
        out.push_str(&template[at..start]);
        at = end;
        let Ok(name) = parse_context_ref(text) else {
            out.push_str(&template[start..end]);
            continue;
        };
        let plain = matches!(name, ContextRef::Input | ContextRef::Round);
        match resolve_context_ref(&name, context).map(|v| text_of(&v)) {
            Some(value) if plain => out.push_str(&value),
            Some(value) => push_fenced(&mut out, &value),
            None => {}
        }
    }
    out.push_str(&template[at..]);
    cut(out, SUBFLOW_INPUT_MAX_CHARS)
}

fn step_of(node: &FlowNode) -> Option<&flow_contracts::StepId> {
    node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref())
}

/// The brief of the flow step `node` with no text of its own, so a plain chain needs no setup: the
/// session's input, then the fenced handover of each flow step of the step before, under its label.
#[must_use]
pub fn build_default_subflow_input(
    graph: &FlowGraph,
    node: &NodeId,
    context: &FlowContextSnapshot,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> String {
    let steps = graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
    let own = (graph.nodes.iter().find(|n| &n.id == node)).and_then(step_of);
    let order = (own.and_then(|id| steps.iter().find(|s| &s.id == id))).map(|s| s.order_index);
    let before = (steps.iter().enumerate())
        .filter(|(_, s)| order.is_some_and(|order| s.order_index < order))
        .max_by_key(|(at, s)| (s.order_index, *at))
        .map(|(_, s)| Some(&s.id));
    let mut out = context.input.clone();
    for step in (graph.nodes.iter()).filter(|n| before == Some(step_of(n)) && !disabled(n)) {
        let (node_id, part) = (step.id.clone(), "handover".to_owned());
        let note = resolve_context_ref(&ContextRef::Node { node_id, part }, context);
        if let (NodeKind::SubFlow { .. }, Some(note)) = (&step.kind, note) {
            use std::fmt::Write as _;
            let label = Some(step.label.as_str()).filter(|l| !l.trim().is_empty());
            let label = one_line(label.unwrap_or(step.id.as_str()));
            let _ = writeln!(out, "\n\nFrom {label}:");
            push_fenced(&mut out, &text_of(&note));
        }
    }
    cut(out, SUBFLOW_INPUT_MAX_CHARS)
}

/// What a child returned: values by name, the fields its flow declares (for the parent's data
/// check) and, from a flow that works no cards, `cards` read as the drafts the parent plans.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChildReturns {
    pub values: BTreeMap<String, Value>,
    pub declared: Vec<DataFieldDef>,
    pub card_drafts: Vec<StructuredCardDraft>,
    /// The child's last step makes assets: its files are work in the folder (G6).
    pub makes_assets: bool,
}

/// What a child returned: declared returns, a card flow's `card_fields`, or else what the last
/// nodes of its last step returned (data's fields, a verdict's `verdict` and `findings`, `text`).
#[must_use]
pub fn resolve_child_returns(
    graph: &FlowGraph,
    last_round: &FlowContextSnapshot,
    card_fields: &BTreeMap<String, Value>,
    disabled: &dyn Fn(&FlowNode) -> bool,
) -> ChildReturns {
    let meta = graph.ui_meta.as_ref();
    let steps = meta.map_or(&[][..], |m| &m.turns);
    let declared = declared_returns(meta.and_then(|m| m.interface.as_deref()));
    let cards = is_card_flow(steps);
    let mut values: BTreeMap<String, Value> = BTreeMap::new();
    let fixed =
        (card_fields.iter()).filter(|(k, _)| cards && CARD_FLOW_RETURNS.contains(&k.as_str()));
    values.extend(fixed.map(|(k, v)| (k.clone(), v.clone())));
    for one in declared {
        let value = parse_context_ref(&one.source).ok();
        if let Some(value) = value.and_then(|name| resolve_context_ref(&name, last_round)) {
            values.entry(one.name.clone()).or_insert(value);
        }
    }
    let last = (steps.iter().enumerate()).max_by_key(|(at, s)| (s.order_index, *at));
    let makes_assets = last.is_some_and(|(_, s)| s.output_kind == Some(OutputKind::Asset));
    let last = last.filter(|_| declared.is_empty() && !cards);
    let last_nodes = last.map(|(_, s)| step_last_nodes(graph, &s.id, disabled));
    let mut texts = Vec::new();
    for node in last_nodes.unwrap_or_default() {
        let mut found: Vec<(String, Value)> = Vec::new();
        match last_round.nodes.get(&node.id) {
            Some(ContextNodeValue::Data { fields }) => found.extend(fields.clone()),
            Some(ContextNodeValue::Verdict { passed, findings }) => {
                let verdict = if *passed { "pass" } else { "fail" };
                found.push(("verdict".into(), verdict.into()));
                found.push(("findings".into(), findings.join("\n").into()));
            }
            Some(ContextNodeValue::Text { text }) => texts.push(text.as_str()),
            // A code step's change set (CHANGES-02C): its parts by the names a flow reads.
            Some(ContextNodeValue::Changes {
                summary,
                files,
                lines,
                commit,
                text,
            }) => {
                found.push(("summary".into(), summary.as_str().into()));
                found.push(("files".into(), files.clone().into()));
                found.push(("lines".into(), (*lines).into()));
                found.push(("commit".into(), commit.as_str().into()));
                texts.extend(text.as_deref());
            }
            None => {}
        }
        for (name, value) in found {
            values.entry(name).or_insert(value);
        }
    }
    if !texts.is_empty() {
        values
            .entry("text".into())
            .or_insert(texts.join("\n\n").into());
    }
    let drafts = |v: &Value| serde_json::from_value(v.clone()).ok();
    let card_drafts = (values.get("cards").filter(|_| !cards)).and_then(drafts);
    let declared = (declared.iter()).map(|r| field(&r.name, r.field_type));
    let declared = declared.collect();
    let card_drafts = card_drafts.unwrap_or_default();
    ChildReturns {
        values,
        declared,
        card_drafts,
        makes_assets,
    }
}

/// The parent's check of what a completed child returned, as of any output of `output_kind`
/// (`evidence` from the daemon). A stopped child passes unless the step plans cards and none came.
/// A child that makes assets fills a place for code (G6) with a commit on its branch or, without
/// one, with the files it kept or staged: those are then checked as assets.
#[must_use]
pub fn check_child_handover_output(
    output_kind: OutputKind,
    status: ChildHandoverStatus,
    returns: &ChildReturns,
    mut evidence: OutputEvidence,
) -> OutputCheckResult {
    let committed = (evidence.git.as_ref()).is_some_and(|g| g.commits_after_start > 0);
    let kept = returns.makes_assets && !committed && !evidence.assets.is_empty();
    let output_kind = if output_kind == OutputKind::Code && kept {
        OutputKind::Asset
    } else {
        output_kind
    };
    let no_cards = output_kind == OutputKind::Cards && returns.card_drafts.is_empty();
    if status == ChildHandoverStatus::Stopped {
        let message = "The flow stopped before it returned cards to plan.".to_owned();
        let found = OutputFinding {
            severity: FindingSeverity::Error,
            message,
            path: None,
        };
        let findings = no_cards.then_some(found).into_iter().collect();
        return OutputCheckResult { findings };
    }
    let mut contract = node_output_contract(&OutputContract::Any, Some(output_kind), &[]);
    let value = match output_kind {
        OutputKind::Data => {
            let (json_schema, fields) = (None, Some(returns.declared.clone()));
            let fields = fields.filter(|f| !f.is_empty());
            contract = OutputContract::Data {
                json_schema,
                fields,
            };
            Some(FlowValue::Json(Value::Object(
                returns.values.clone().into_iter().collect(),
            )))
        }
        OutputKind::Verdict => Some(FlowValue::Json(Value::Object(
            returns.values.clone().into_iter().collect(),
        ))),
        OutputKind::Cards => {
            evidence.card_drafts.clone_from(&returns.card_drafts);
            None
        }
        OutputKind::Any | OutputKind::Text | OutputKind::Code | OutputKind::Asset => {
            let texts: Vec<&str> = returns.values.values().filter_map(Value::as_str).collect();
            Some(FlowValue::Text(texts.join("\n\n")))
        }
    };
    let context = OutputCheckContext {
        contract,
        value,
        evidence,
    };
    output_check_for(output_kind).check(&context)
}

fn uses<'a>(
    target: &'a FlowId,
    flows: &'a [FlowConfigFile],
) -> impl Iterator<Item = (&'a FlowConfigFile, &'a FlowSubFlowBindingDef)> {
    (flows.iter().filter(move |f| &f.flow_id != target)).flat_map(move |flow| {
        let steps = flow.subflow_nodes.iter().flatten();
        (steps.filter(move |s| &s.flow_id == target)).map(move |s| (flow, s))
    })
}

fn usage(flow: &FlowConfigFile, step: &FlowSubFlowBindingDef) -> FlowUsageRef {
    FlowUsageRef {
        flow_id: flow.flow_id.clone(),
        flow_name: flow.name.clone(),
        node_id: step.node_id.clone(),
        node_label: step.label.clone(),
        pinned_version: step.pinned_version,
    }
}

/// Where the flow `target` is used ("Used by"): every flow step of the other `flows` that runs it.
#[must_use]
pub fn collect_flow_usages(target: &FlowId, flows: &[FlowConfigFile]) -> Vec<FlowUsageRef> {
    uses(target, flows).map(|(f, s)| usage(f, s)).collect()
}

/// Every unpinned use of `target` in `flows` its interface now breaks ([`step_breakages`]).
#[must_use]
pub fn check_interface_breakage(
    target: &FlowConfigFile,
    flows: &[FlowConfigFile],
) -> Vec<FlowInterfaceBreakage> {
    let mut found = Vec::new();
    for (flow, step) in uses(&target.flow_id, flows).filter(|(_, s)| s.pinned_version.is_none()) {
        for (code, name) in step_breakages(flow, step, target) {
            let (usage, code) = (usage(flow, step), code.to_owned());
            found.push(FlowInterfaceBreakage { usage, code, name });
        }
    }
    found
}

/// What breaks `step` of `parent` that runs `target`, each once: a required value not handed, a
/// type `target` cannot give, a value of the step `parent` reads that `target` does not return.
#[must_use]
pub fn step_breakages(
    parent: &FlowConfigFile,
    step: &FlowSubFlowBindingDef,
    target: &FlowConfigFile,
) -> Vec<(&'static str, String)> {
    let mut found = BTreeSet::new();
    let given = step.given_bindings.iter().flatten();
    let handed: BTreeSet<&str> = given.map(|g| &*g.name).collect();
    for take in target.interface.as_deref().map_or(&[][..], |i| &i.takes) {
        if take.required && !handed.contains(&*take.name) {
            found.insert((MISSING_REQUIRED_GIVEN, take.name.clone()));
        }
    }
    if !return_kind_ok(target, step.output_kind) {
        found.insert((INCOMPATIBLE_RETURN_KIND, format!("{:?}", step.output_kind)));
    }
    let contracts = BTreeMap::from([(step.node_id.clone(), subflow_contract(Some(target)))]);
    let returns = declared_returns(parent.interface.as_deref());
    let mut names: Vec<&str> = returns.iter().map(|r| &*r.source).collect();
    for other in parent.subflow_nodes.iter().flatten() {
        let template = template_names(other.input_template.as_deref().unwrap_or_default());
        names.extend(template.into_iter().map(|(_, _, name)| name));
        for given in other.given_bindings.iter().flatten() {
            if let SubFlowGivenValue::Context { source } = &given.value {
                names.push(source);
            }
        }
    }
    for name in names.into_iter().filter_map(|t| parse_context_ref(t).ok()) {
        let refused = matches!(
            check_context_ref(&name, &contracts),
            ContextRefCheck::Refused(_)
        );
        if let ContextRef::Node { node_id, part } | ContextRef::Previous { node_id, part } = &name
            && node_id == &step.node_id
            && refused
        {
            found.insert((BROKEN_RETURN_REF, part.clone()));
        }
    }
    found.into_iter().collect()
}

/// What a handover note is written from: the child's records, with the steps that went on
/// unchecked (`spec_unchecked`) and the loops that hit their cap (`MaxIterationsReached`).
#[derive(Clone, Copy, Debug)]
pub struct HandoverNoteInput<'a> {
    pub flow_name: &'a str,
    pub status: ChildHandoverStatus,
    pub reason: Option<&'a str>,
    pub asked: &'a str,
    pub values: &'a BTreeMap<String, Value>,
    pub deliveries: &'a [HandoverBranchDelivery],
    pub assets: &'a [HandoverAssetItem],
    pub open: &'a [String],
    pub unchecked_steps: &'a [String],
    pub loops_at_limit: &'a [String],
}

/// What a child left open (`HandoverRecord::open_items`), then its decisions without agreement.
#[must_use]
pub fn handover_open_items(input: &HandoverNoteInput<'_>) -> Vec<String> {
    let step = |t: &String| format!("Step '{}' went on without a passing check", one_line(t));
    let pass = |l: &String| format!("Loop '{}' ended at its most passes undecided", one_line(l));
    let (steps, loops) = (input.unchecked_steps.iter(), input.loops_at_limit.iter());
    let all = (input.open.iter().cloned())
        .chain(steps.map(step))
        .chain(loops.map(pass));
    let all = all.take(HANDOVER_OPEN_ITEMS_MAX);
    all.map(|item| mask_secrets(&item).into_owned()).collect()
}

/// The note the app writes when a child returns: how it ended and why, what it was asked, came
/// back, was delivered where and made, and what is open; fenced, masked, bounded.
#[must_use]
pub fn build_deterministic_handover_note(input: &HandoverNoteInput<'_>) -> String {
    use std::fmt::Write as _;
    let status = match input.status {
        ChildHandoverStatus::Completed => "completed",
        ChildHandoverStatus::Stopped => "stopped",
    };
    let mut note = format!("{} {status}.\n", one_line(input.flow_name));
    fn bullet_lines(items: impl IntoIterator<Item = String>) -> String {
        let mut out = String::new();
        for item in items {
            let _ = writeln!(out, "- {item}");
        }
        out
    }
    let values = (!input.values.is_empty()).then(|| serde_json::to_string_pretty(input.values));
    let deliveries = (input.deliveries.iter().take(HANDOVER_DELIVERIES_MAX)).map(|d| {
        let (folder, branch, from) = (&d.folder_id, &d.branch, &d.start_commit);
        format!("{folder}: {branch} from {from} to {}", d.head_commit)
    });
    let assets = (input.assets.iter().take(HANDOVER_ASSETS_MAX)).map(|a| {
        let (file, mime, size) = (&a.asset.filename, &a.asset.mime, a.asset.size_bytes);
        format!("{file} ({mime}, {size} bytes) at {}", a.path)
    });
    let (why, values) = (
        input.reason.unwrap_or_default(),
        values.and_then(Result::ok),
    );
    let sections = [
        ("Why it stopped", why.to_owned()),
        ("What was asked", input.asked.to_owned()),
        ("What came back", values.unwrap_or_default()),
        ("What was delivered where", bullet_lines(deliveries)),
        ("Assets it made", bullet_lines(assets)),
        ("What is open", bullet_lines(handover_open_items(input))),
    ];
    for (title, body) in sections.iter().filter(|(_, body)| !body.trim().is_empty()) {
        let _ = writeln!(note, "\n{title}:");
        push_fenced(&mut note, body.trim_end());
    }
    cut(mask_secrets(&note).into_owned(), HANDOVER_NOTE_MAX_CHARS)
}

#[cfg(test)]
mod tests {
    use flow_contracts::HandoverRecord;
    use serde_json::json;

    use super::*;
    use crate::{flow_context::node_contract, subflow_validation::validate_subflow_tree};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// `tests/fixtures/handover-cases.json`, which the editor's twin reads too.
    fn cases() -> TestResult<Value> {
        let raw = include_str!("../../../tests/fixtures/handover-cases.json");
        Ok(serde_json::from_str(raw)?)
    }

    /// `own` over `defaults` field by field.
    fn over(defaults: &Value, own: &Value) -> Value {
        let mut out = defaults.clone();
        for (key, value) in own.as_object().into_iter().flatten() {
            out[key] = value.clone();
        }
        out
    }

    /// A flow of the shared cases, as their `about` says.
    fn file(id: &str, own: &Value) -> TestResult<FlowConfigFile> {
        let defaults = &cases()?["defaults"];
        let mut flow = over(&defaults["flow"], &json!({ "flow_id": id, "name": id }));
        flow = over(&flow, own);
        for (list, default) in [("turns", "step"), ("subflow_nodes", "node")] {
            for item in flow[list].as_array_mut().into_iter().flatten() {
                *item = over(&defaults[default], item);
            }
        }
        Ok(serde_json::from_value(flow)?)
    }

    fn graph(turns: Value, nodes: Value, interface: Value) -> TestResult<FlowGraph> {
        Ok(serde_json::from_value(json!({
            "id": "flw", "name": "Flow", "description": "", "nodes": nodes, "edges": [],
            "ui_meta": { "turns": turns, "is_template": false, "interface": interface },
        }))?)
    }

    fn node(id: &str, step: &str, kind: Value) -> Value {
        json!({ "id": id, "label": id, "position": { "x": 0.0, "y": 0.0 }, "kind": kind,
            "inputs": [], "outputs": [], "ui_meta": { "turn_id": step } })
    }

    fn agent(id: &str, step: &str) -> Value {
        node(
            id,
            step,
            json!({ "Agent": { "agent_id": "agt_x", "output_globs": [] } }),
        )
    }

    fn step(id: &str, order: u32) -> Value {
        json!({ "id": id, "order_index": order, "title": id, "description": "" })
    }

    fn snapshot(nodes: Value) -> TestResult<FlowContextSnapshot> {
        Ok(serde_json::from_value(
            json!({ "input": "Draw a fox", "round": 1, "nodes": nodes,
            "previous": {}, "given": { "way": "with ink" } }),
        )?)
    }

    fn names(contract: &OutputContract) -> Option<Vec<&str>> {
        let OutputContract::Data { fields, .. } = contract else {
            return None;
        };
        fields
            .as_ref()
            .map(|f| f.iter().map(|f| f.name.as_str()).collect())
    }

    fn on(_: &FlowNode) -> bool {
        false
    }

    #[test]
    fn a_flow_step_returns_what_its_flow_returns_and_four_fields_more() -> TestResult {
        let returns =
            json!({ "returns": [{ "name": "picture", "source": "input", "field_type": "text" }] });
        let declared = file("flw_art", &json!({ "interface": returns }))?;
        let cards = json!([{ "id": "t1", "step_mode": "per_card_loop" }]);
        let card = file("flw_game", &json!({ "turns": cards }))?;
        let fixed = ["status", "reason", "handover", "session"];
        let projected = subflow_contract(Some(&declared));
        let mut want = vec!["picture"];
        want.extend(fixed);
        assert_eq!(names(&projected), Some(want));
        let mut want: Vec<&str> = CARD_FLOW_RETURNS.to_vec();
        want.extend(fixed);
        assert_eq!(names(&subflow_contract(Some(&card))), Some(want));
        assert_eq!(
            names(&subflow_contract(Some(&file("flw_x", &json!({}))?))),
            None
        );
        assert_eq!(names(&subflow_contract(None)), None);

        let kind = json!({ "SubFlow": { "flow_id": "flw_art", "output_kind": "Text" } });
        let step_node: FlowNode = serde_json::from_value(node("s1", "t1", kind))?;
        let plain = node_output_contract(&OutputContract::Any, Some(OutputKind::Text), &[]);
        assert_eq!(node_contract(&step_node, None, None), Some(plain));
        assert_eq!(
            node_contract(&step_node, Some(&projected), None),
            Some(projected.clone())
        );
        let contracts = BTreeMap::from([(NodeId::from("s1"), projected)]);
        for (text, known) in [
            ("s1.picture", true),
            ("s1.session", true),
            ("s1.colours", false),
        ] {
            let name = parse_context_ref(text).map_err(|p| format!("{p:?}"))?;
            let check = check_context_ref(&name, &contracts);
            assert_eq!(check == ContextRefCheck::Known, known, "{text}");
        }
        Ok(())
    }

    #[test]
    fn every_use_a_changed_interface_breaks_is_found_as_the_shared_cases_say() -> TestResult {
        let cases = cases()?;
        let set = |list: &Value| -> TestResult<BTreeSet<String>> {
            let list = list.as_array().ok_or("not a list")?;
            Ok(list.iter().map(Value::to_string).collect())
        };
        for case in cases["breakage_cases"].as_array().ok_or("breakage_cases")? {
            let about = &case["about"];
            let flows = (case["flows"].as_object().ok_or("flows")?.iter())
                .map(|(id, own)| file(id, own))
                .collect::<TestResult<Vec<_>>>()?;
            let target_id = FlowId::from(case["target"].as_str().ok_or("target")?);
            let target = flows
                .iter()
                .find(|f| f.flow_id == target_id)
                .ok_or("no target")?;
            let usages = collect_flow_usages(&target_id, &flows);
            assert_eq!(
                set(&serde_json::to_value(&usages)?)?,
                set(&case["usages"])?,
                "{about}"
            );
            let broken = check_interface_breakage(target, &flows);
            assert_eq!(
                set(&serde_json::to_value(&broken)?)?,
                set(&case["breakages"])?,
                "{about}"
            );
            // A step not pinned to a version runs the flow as it is: its tree says the same.
            for flow in flows
                .iter()
                .filter(|f| usages.iter().any(|u| u.flow_id == f.flow_id))
            {
                let tree =
                    validate_subflow_tree(flow, &|id, _| flows.iter().find(|f| &f.flow_id == id));
                let codes: BTreeSet<&str> = tree.iter().map(|d| d.code.as_str()).collect();
                let pinned = usages.iter().any(|u| u.pinned_version.is_some());
                let want: BTreeSet<&str> = broken.iter().map(|b| b.code.as_str()).collect();
                assert!(pinned || codes == want, "{about}: {tree:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_child_returns_its_declared_fixed_or_last_values_and_the_parent_checks_them() -> TestResult
    {
        let returns = json!({ "returns": [
            { "name": "picture", "source": "painter.text", "field_type": "text" },
            { "name": "way", "source": "given.way", "field_type": "text" },
            { "name": "late", "source": "ghost.text", "field_type": "text" }] });
        let declared = graph(
            json!([step("t1", 1)]),
            json!([agent("painter", "t1")]),
            returns,
        )?;
        let painted = snapshot(json!({ "painter": { "kind": "text", "text": "a red fox" } }))?;
        let none = BTreeMap::new();
        let got = resolve_child_returns(&declared, &painted, &none, &on);
        assert_eq!(
            serde_json::to_value(&got.values)?,
            json!({ "picture": "a red fox", "way": "with ink" })
        );
        assert_eq!(got.declared.len(), 3);

        let nodes = json!([
            agent("a", "t1"),
            agent("b", "t2"),
            agent("c", "t2"),
            agent("d", "t2")
        ]);
        let last = graph(json!([step("t2", 2), step("t1", 1)]), nodes, Value::Null)?;
        let ran = snapshot(json!({
            "a": { "kind": "data", "fields": { "early": 1 } },
            "b": { "kind": "data", "fields": { "x": 1 } },
            "c": { "kind": "text", "text": "hello" },
            "d": { "kind": "verdict", "passed": true, "findings": [] } }))?;
        let got_last = resolve_child_returns(&last, &ran, &none, &on);
        let want = json!({ "x": 1, "text": "hello", "verdict": "pass", "findings": "" });
        assert_eq!(serde_json::to_value(&got_last.values)?, want);

        let cards = json!([{ "id": "t1", "order_index": 1, "title": "Build", "description": "", "step_mode": "per_card_loop" }]);
        let card = graph(cards, json!([]), Value::Null)?;
        let fields = BTreeMap::from([
            ("summary".to_owned(), json!("Done")),
            ("other".to_owned(), json!(1)),
        ]);
        let got_card = resolve_child_returns(&card, &ran, &fields, &on);
        assert_eq!(
            serde_json::to_value(&got_card.values)?,
            json!({ "summary": "Done" })
        );

        let plan = json!({ "returns": [{ "name": "cards", "source": "planner.cards", "field_type": "list" }] });
        let planner = graph(
            json!([step("t1", 1)]),
            json!([agent("planner", "t1")]),
            plan,
        )?;
        let drafts = json!([{ "code": "C-1", "title": "Fox", "brief": "Draw it" }, { "code": "C-2", "title": "Den", "brief": "Draw it" }]);
        let planned =
            snapshot(json!({ "planner": { "kind": "data", "fields": { "cards": drafts } } }))?;
        let got_cards = resolve_child_returns(&planner, &planned, &none, &on);
        assert_eq!(got_cards.card_drafts.len(), 2);

        use ChildHandoverStatus::{Completed, Stopped};
        let empty = ChildReturns::default();
        for (kind, status, returns, passed) in [
            (OutputKind::Data, Completed, &got, true),
            (OutputKind::Text, Completed, &got_last, true),
            (OutputKind::Verdict, Completed, &got_last, true),
            (OutputKind::Cards, Completed, &got_cards, true),
            (OutputKind::Cards, Completed, &got, false),
            (OutputKind::Text, Completed, &empty, false),
            (OutputKind::Text, Stopped, &empty, true),
            (OutputKind::Cards, Stopped, &empty, false),
            (OutputKind::Cards, Stopped, &got_cards, true),
        ] {
            let result =
                check_child_handover_output(kind, status, returns, OutputEvidence::default());
            assert_eq!(result.passed(), passed, "{kind:?} {status:?}: {result:?}");
        }
        let mut typed = got;
        if let Some(way) = typed.declared.get_mut(1) {
            way.field_type = DataFieldType::Number;
        }
        let result = check_child_handover_output(
            OutputKind::Data,
            Completed,
            &typed,
            OutputEvidence::default(),
        );
        assert!(!result.passed());
        Ok(())
    }

    /// G6 at run time: an Asset child fills a Code place with a commit on its branch or, without
    /// one, with the files it kept; a child that makes no assets still needs its commit.
    #[test]
    fn an_asset_child_fills_a_code_place_with_a_commit_or_its_kept_files() -> TestResult {
        let made = json!([{ "id": "t1", "order_index": 1, "title": "Make", "description": "",
            "output_kind": "Asset" }]);
        let made = graph(made, json!([agent("maker", "t1")]), Value::Null)?;
        let ran = snapshot(json!({ "maker": { "kind": "text", "text": "Made badge.svg" } }))?;
        let assets = resolve_child_returns(&made, &ran, &BTreeMap::new(), &on);
        assert!(assets.makes_assets);
        let text = ChildReturns {
            makes_assets: false,
            ..assets.clone()
        };
        let file: flow_contracts::AssetHandle = serde_json::from_value(json!({
            "hash": "a".repeat(64), "size_bytes": 3, "mime": "image/svg+xml", "kind": "Image",
            "filename": "badge.svg", "producer_node": "maker" }))?;
        let evidence = |commits: u32, files: Vec<flow_contracts::AssetHandle>| OutputEvidence {
            assets: files,
            git: Some(flow_contracts::GitEvidence {
                commits_after_start: commits,
                tree_clean: true,
            }),
            ..OutputEvidence::default()
        };
        let completed = ChildHandoverStatus::Completed;
        for (returns, commits, files, passed) in [
            (&assets, 0, vec![file.clone()], true),
            (&assets, 1, Vec::new(), true),
            (&assets, 0, Vec::new(), false),
            (&text, 0, vec![file], false),
        ] {
            let found = check_child_handover_output(
                OutputKind::Code,
                completed,
                returns,
                evidence(commits, files),
            );
            assert_eq!(found.passed(), passed, "{commits} {found:?}");
        }
        Ok(())
    }

    #[test]
    fn briefs_and_notes_are_fenced_bounded_masked_and_the_same_each_time() -> TestResult {
        let context = snapshot(json!({
            "writer": { "kind": "text", "text": "a ```tricky``` text" },
            "art": { "kind": "data", "fields": { "handover": "Art completed." } },
            "off": { "kind": "data", "fields": { "handover": "Not this one." } } }))?;
        let template = "Brief: {input} in round {round}.\nUse {writer.text}\n{given.way}{ghost.text} {not a name} {{input}}";
        let brief = render_subflow_input_template(template, &context);
        let want = "Brief: Draw a fox in round 1.\nUse \n````\na ```tricky``` text\n````\n\n```\nwith ink\n```\n {not a name} {Draw a fox}";
        assert_eq!(brief, want);
        assert_eq!(render_subflow_input_template(template, &context), brief);
        let huge = snapshot(
            json!({ "writer": { "kind": "text", "text": "é".repeat(SUBFLOW_INPUT_MAX_CHARS) } }),
        )?;
        let long = render_subflow_input_template(&"{writer.text}".repeat(9), &huge);
        assert_eq!(long.chars().count(), SUBFLOW_INPUT_MAX_CHARS);

        let flow_step = |id: &str, step: &str| {
            node(
                id,
                step,
                json!({ "SubFlow": { "flow_id": "flw_art", "output_kind": "Any" } }),
            )
        };
        let mut off = flow_step("off", "t1");
        off["ui_meta"]["enabled"] = json!(false);
        let mut art = flow_step("art", "t1");
        art["label"] = json!("Art");
        let nodes = json!([
            art,
            off,
            agent("writer", "t1"),
            flow_step("print", "t2"),
            flow_step("late", "t3")
        ]);
        let chain = graph(
            json!([step("t1", 1), step("t2", 2), step("t3", 3)]),
            nodes,
            Value::Null,
        )?;
        let disabled = |n: &FlowNode| n.ui_meta.as_ref().is_some_and(|m| m.enabled == Some(false));
        let print =
            build_default_subflow_input(&chain, &NodeId::from("print"), &context, &disabled);
        assert_eq!(print, "Draw a fox\n\nFrom Art:\n```\nArt completed.\n```\n");
        let first = build_default_subflow_input(&chain, &NodeId::from("art"), &context, &disabled);
        assert_eq!(first, "Draw a fox");
        let late = build_default_subflow_input(&chain, &NodeId::from("late"), &context, &disabled);
        assert_eq!(late, "Draw a fox");

        let record: HandoverRecord = serde_json::from_value(cases()?["record"].clone())?;
        let mut values = record.values.clone();
        values.insert("key".to_owned(), json!("sk-ant-abc123def456ghi789jkl"));
        let (open, steps, loops) = (
            record.open_items.clone(),
            ["Spec".to_owned()],
            ["Review".to_owned()],
        );
        let mut input = HandoverNoteInput {
            flow_name: "Art",
            status: record.status,
            reason: record.reason.as_deref(),
            asked: "Draw a fox",
            values: &values,
            deliveries: &record.deliveries,
            assets: &record.assets,
            open: &open,
            unchecked_steps: &steps,
            loops_at_limit: &loops,
        };
        let note = build_deterministic_handover_note(&input);
        assert_eq!(build_deterministic_handover_note(&input), note);
        assert!(
            note.starts_with(
                "Art stopped.\n\nWhy it stopped:\n```\nStopped at its limit of 3 rounds\n```\n"
            ),
            "{note}"
        );
        assert!(
            note.contains("- fld_1: prometheon/session-0a1b2c3d from 1111"),
            "{note}"
        );
        assert!(
            note.contains("- fox.png (image/png, 2048 bytes) at .prometheon/"),
            "{note}"
        );
        assert!(
            note.contains("- Step 'Spec' went on without a passing check"),
            "{note}"
        );
        assert!(
            note.contains("[secret removed]") && !note.contains("sk-ant-"),
            "{note}"
        );
        let items = handover_open_items(&input);
        assert_eq!(items.len(), 3);
        assert_eq!(
            items.first().map(String::as_str),
            Some("Card C-2 is not done")
        );

        let many: Vec<String> = (0..2_000)
            .map(|i| format!("{i} {}", "x".repeat(100)))
            .collect();
        input.open = &many;
        assert!(
            build_deterministic_handover_note(&input).chars().count() <= HANDOVER_NOTE_MAX_CHARS
        );
        assert_eq!(handover_open_items(&input).len(), HANDOVER_OPEN_ITEMS_MAX);
        Ok(())
    }
}

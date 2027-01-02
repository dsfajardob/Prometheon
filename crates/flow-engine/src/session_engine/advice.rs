//! Pure review adviser discovery and YOLO approval rule (HC1, HC7, zero I/O).
//!
//! An adviser is an enabled agent or code node with a `Verdict` output inside a step that holds
//! each card at a card-approval gate (`step_mode: per_card_loop` and `gate: approve_card`). A
//! checker of the step's own loop is no adviser: the loop already acts on its verdict (the card
//! is reworked, and at the round limit it is held for the person).

use flow_contracts::{
    FlowGraph, FlowNode, FlowTurnDef, GateKind, NodeId, NodeKind, OutputKind, StepId, StepMode,
};

use super::card_loop::card_loop;
use crate::disabled_effects::is_disabled;

/// One adviser of a card-gating step together with its effective `stops_yolo` switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adviser {
    pub node_id: NodeId,
    /// Whether a rejection from this adviser stops YOLO from approving the card.
    /// For an agent node, absent `FlowNodeUiMeta::stops_yolo` defaults to `true`; for a code
    /// node, always `true`.
    pub stops_yolo: bool,
}

/// Whether an adviser approved or rejected a card on a pass through a gated step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdviserVerdict {
    Approved,
    Rejected,
}

/// One adviser's switch and verdict for a card's pass through a gated step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdviserAdvice {
    /// Whether a rejection from this adviser stops YOLO from approving the card.
    pub stops_yolo: bool,
    pub verdict: AdviserVerdict,
}

fn find_step<'a>(graph: &'a FlowGraph, step_id: &StepId) -> Option<&'a FlowTurnDef> {
    graph
        .ui_meta
        .as_ref()?
        .turns
        .iter()
        .find(|t| &t.id == step_id)
}

/// Whether `step` holds each card at an `ApproveCard` gate (matching
/// [`super::state::PlannedTurn::gates_cards`]).
#[must_use]
pub fn step_gates_cards(step: &FlowTurnDef) -> bool {
    step.step_mode == Some(StepMode::PerCardLoop)
        && step
            .gate
            .as_ref()
            .is_some_and(|g| g.kind == GateKind::ApproveCard)
}

/// Effective `stops_yolo` switch when `node` has an adviser's shape in `step` (enabled or not):
/// an agent node with a `Verdict` output uses its `ui_meta.stops_yolo` (absent means `true`),
/// while a code node whose `output_kind` is `Verdict` always has the switch on.
fn adviser_switch(node: &FlowNode, step: &FlowTurnDef) -> Option<bool> {
    if !step_gates_cards(step) {
        return None;
    }
    if node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) != Some(&step.id) {
        return None;
    }
    match &node.kind {
        NodeKind::Agent {
            required_output, ..
        } => {
            let task_output = node
                .ui_meta
                .as_ref()
                .and_then(|m| m.turn_tasks.as_deref())
                .and_then(|tasks| tasks.iter().find(|t| t.turn_id == step.id))
                .and_then(|t| t.output_kind);
            let hands_in_verdict = match task_output.or(*required_output) {
                Some(OutputKind::Verdict) => true,
                Some(OutputKind::Any) | None => step.output_kind == Some(OutputKind::Verdict),
                Some(
                    OutputKind::Text
                    | OutputKind::Code
                    | OutputKind::Data
                    | OutputKind::Asset
                    | OutputKind::Cards,
                ) => false,
            };
            hands_in_verdict.then(|| {
                node.ui_meta
                    .as_ref()
                    .and_then(|m| m.stops_yolo)
                    .unwrap_or(true)
            })
        }
        NodeKind::Code { output_kind, .. } => (*output_kind == OutputKind::Verdict).then_some(true),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Harness { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. }
        | NodeKind::SubFlow { .. } => None,
    }
}

/// Whether `node` is a checker of the loop of `step` (its answer goes back into the loop node).
fn checks_the_loop(graph: &FlowGraph, node: &FlowNode, step: &FlowTurnDef) -> bool {
    card_loop(graph, &step.id).is_some_and(|l| l.checkers.contains(&node.id))
}

/// Whether `node` is an adviser of `graph`: an enabled agent or code node with a `Verdict`
/// output inside a step that holds each card at an `ApproveCard` gate, and not a checker of
/// that step's loop.
#[must_use]
pub fn is_adviser(graph: &FlowGraph, node: &FlowNode) -> bool {
    if is_disabled(node) {
        return false;
    }
    let Some(step_id) = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) else {
        return false;
    };
    find_step(graph, step_id).is_some_and(|step| {
        adviser_switch(node, step).is_some() && !checks_the_loop(graph, node, step)
    })
}

/// Whether `node` may carry `stops_yolo`: an agent adviser of `graph`, or an agent node switched
/// off that would be one (turning an adviser off must not make its flow invalid). Code nodes
/// advise with the switch always on and may not carry `stops_yolo`.
#[must_use]
pub fn may_carry_stops_yolo(graph: &FlowGraph, node: &FlowNode) -> bool {
    if !matches!(node.kind, NodeKind::Agent { .. }) {
        return false;
    }
    let Some(step_id) = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) else {
        return false;
    };
    find_step(graph, step_id).is_some_and(|step| {
        adviser_switch(node, step).is_some() && !checks_the_loop(graph, node, step)
    })
}

/// Lists every adviser of `step_id` in `graph` (in graph order), each with its effective
/// `stops_yolo` switch (for an agent, absent means `true`; for a code node, always `true`).
/// Empty when `step_id` is absent or does not gate cards.
#[must_use]
pub fn advisers(graph: &FlowGraph, step_id: &StepId) -> Vec<Adviser> {
    let Some(step) = find_step(graph, step_id) else {
        return Vec::new();
    };
    if !step_gates_cards(step) {
        return Vec::new();
    }
    graph
        .nodes
        .iter()
        .filter(|node| !is_disabled(node) && !checks_the_loop(graph, node, step))
        .filter_map(|node| {
            adviser_switch(node, step).map(|stops_yolo| Adviser {
                node_id: node.id.clone(),
                stops_yolo,
            })
        })
        .collect()
}

/// Whether YOLO may approve a card given each adviser's switch and verdict:
/// a rejection by an adviser whose switch is on stops it; a rejection by one whose switch
/// is off does not; with no rejection it may.
#[must_use]
pub fn yolo_may_approve(advice: &[AdviserAdvice]) -> bool {
    !advice
        .iter()
        .any(|entry| entry.stops_yolo && entry.verdict == AdviserVerdict::Rejected)
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AgentOverride, CodeLanguage, FlowGraphUiMeta, FlowId, FlowNodeUiMeta, NodePosition,
        default_ports_for_kind,
    };
    use serde_json::json;

    use super::*;

    fn step(id: &str, mode: Option<&str>, gate: Option<&str>, out: Option<&str>) -> FlowTurnDef {
        let mut v = json!({ "id": id, "order_index": 1, "title": id, "description": "" });
        if let Some(m) = mode {
            v["step_mode"] = json!(m);
        }
        if let Some(g) = gate {
            v["gate"] = json!({ "kind": g });
        }
        if let Some(o) = out {
            v["output_kind"] = json!(o);
        }
        serde_json::from_value(v).unwrap_or_else(|e| panic!("step fixture: {e}"))
    }

    fn agent(
        id: &str,
        turn: &str,
        out: Option<OutputKind>,
        enabled: Option<bool>,
        stops_yolo: Option<bool>,
    ) -> FlowNode {
        let kind = NodeKind::Agent {
            agent_id: None,
            overrides: None,
            output_globs: Vec::new(),
            required_output: out,
        };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: Some(FlowNodeUiMeta {
                turn_id: Some(StepId::from(turn)),
                enabled,
                stops_yolo,
                ..Default::default()
            }),
        }
    }

    #[test]
    fn advisers_defaults_stops_yolo_to_true_and_filters_non_advisers() {
        let mut ov_off = agent("a_ov_off", "s_gate", Some(OutputKind::Verdict), None, None);
        if let NodeKind::Agent { overrides, .. } = &mut ov_off.kind {
            *overrides = Some(AgentOverride {
                enabled: Some(false),
                ..Default::default()
            });
        }
        let code_kind = NodeKind::Code {
            language: CodeLanguage::Python,
            script: String::new(),
            output_kind: OutputKind::Verdict,
            writes_code: false,
            timeout_secs: 30,
            env_names: Vec::new(),
            reviewed: true,
            data_fields: None,
            program: None,
        };
        let (ci, co) = default_ports_for_kind(&code_kind);
        let graph = FlowGraph {
            id: FlowId::from("flw_test"),
            name: "Test".to_owned(),
            description: String::new(),
            nodes: vec![
                agent("a_default", "s_gate", Some(OutputKind::Verdict), None, None),
                agent(
                    "a_soft",
                    "s_gate",
                    Some(OutputKind::Verdict),
                    None,
                    Some(false),
                ),
                agent("a_inherits", "s_gate", None, None, Some(true)),
                agent("a_text", "s_gate", Some(OutputKind::Text), None, None),
                agent(
                    "a_off",
                    "s_gate",
                    Some(OutputKind::Verdict),
                    Some(false),
                    None,
                ),
                ov_off,
                FlowNode {
                    id: NodeId::from("c_verdict"),
                    label: "c".to_owned(),
                    position: NodePosition::default(),
                    kind: code_kind,
                    inputs: ci,
                    outputs: co,
                    ui_meta: Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("s_gate")),
                        ..Default::default()
                    }),
                },
                agent("a_plain", "s_plain", Some(OutputKind::Verdict), None, None),
                agent("a_whole", "s_whole", Some(OutputKind::Verdict), None, None),
            ],
            edges: Vec::new(),
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    step(
                        "s_gate",
                        Some("per_card_loop"),
                        Some("approve_card"),
                        Some("Verdict"),
                    ),
                    step("s_plain", Some("per_card_loop"), None, Some("Verdict")),
                    step("s_whole", None, Some("approve_card"), Some("Verdict")),
                ],
                ..Default::default()
            }),
        };

        assert_eq!(
            advisers(&graph, &StepId::from("s_gate")),
            vec![
                Adviser {
                    node_id: NodeId::from("a_default"),
                    stops_yolo: true
                },
                Adviser {
                    node_id: NodeId::from("a_soft"),
                    stops_yolo: false
                },
                Adviser {
                    node_id: NodeId::from("a_inherits"),
                    stops_yolo: true
                },
                Adviser {
                    node_id: NodeId::from("c_verdict"),
                    stops_yolo: true
                },
            ]
        );
        for other in ["s_plain", "s_whole", "s_missing"] {
            assert!(advisers(&graph, &StepId::from(other)).is_empty(), "{other}");
        }
        // Absent stops_yolo serializes identically to before (key omitted).
        let serialized = serde_json::to_value(FlowNodeUiMeta::default());
        assert!(serialized.is_ok_and(|v| v.get("stops_yolo").is_none()));
    }

    #[test]
    fn code_node_advises_with_switch_on_unless_loop_checker_off_or_non_verdict() {
        use flow_contracts::{FlowConfigFile, FlowEngineBackend as _};
        let cfg: FlowConfigFile = serde_json::from_str(include_str!(
            "../../../../definitions/flows/tpl_software_factory.json"
        ))
        .unwrap_or_else(|e| panic!("team fixture: {e}"));
        let mut graph = crate::TurnRoundFlowEngine
            .compile_config_to_graph(&cfg)
            .unwrap_or_else(|e| panic!("compile: {e:?}"));
        let build = StepId::from("turn_3_impl");
        for t in graph.ui_meta.iter_mut().flat_map(|m| m.turns.iter_mut()) {
            if t.id == build {
                t.gate = serde_json::from_value(json!({ "kind": "approve_card" })).ok();
            }
        }
        let mk_code = |id: &str, out: OutputKind, enabled: Option<bool>, stops: Option<bool>| {
            let mut n = agent(id, "turn_3_impl", None, enabled, stops);
            n.kind = NodeKind::Code {
                language: CodeLanguage::Shell,
                script: String::new(),
                output_kind: out,
                writes_code: false,
                timeout_secs: 30,
                env_names: Vec::new(),
                reviewed: true,
                data_fields: None,
                program: None,
            };
            n
        };
        if let Some(qa) = graph.nodes.iter_mut().find(|n| n.id.as_str() == "agent-qa") {
            qa.kind = mk_code("agent-qa", OutputKind::Verdict, None, None).kind;
        }
        graph.nodes.extend([
            mk_code("c_adviser", OutputKind::Verdict, None, Some(false)),
            mk_code("c_off", OutputKind::Verdict, Some(false), None),
            mk_code("c_text", OutputKind::Text, None, None),
            agent(
                "a_soft",
                "turn_3_impl",
                Some(OutputKind::Verdict),
                None,
                Some(false),
            ),
        ]);
        let got: Vec<_> = advisers(&graph, &build)
            .into_iter()
            .map(|a| (a.node_id.0, a.stops_yolo))
            .collect();
        assert_eq!(
            got,
            vec![("c_adviser".to_owned(), true), ("a_soft".to_owned(), false)]
        );
        for (id, want_adv, want_carry) in [
            ("c_adviser", true, false),
            ("agent-qa", false, false),
            ("c_off", false, false),
            ("c_text", false, false),
            ("a_soft", true, true),
        ] {
            let n = graph.nodes.iter().find(|n| n.id.as_str() == id);
            assert_eq!(
                n.map(|n| (is_adviser(&graph, n), may_carry_stops_yolo(&graph, n))),
                Some((want_adv, want_carry)),
                "{id}"
            );
        }
    }

    /// The shipped team with its build step holding each card at a gate: the loop's checker has
    /// an adviser's shape there, and is none.
    #[test]
    fn a_checker_of_the_steps_own_loop_is_no_adviser() {
        use flow_contracts::{FlowConfigFile, FlowEngineBackend as _};
        let text = include_str!("../../../../definitions/flows/tpl_software_factory.json");
        let cfg: FlowConfigFile =
            serde_json::from_str(text).unwrap_or_else(|e| panic!("team fixture: {e}"));
        let mut graph = crate::TurnRoundFlowEngine
            .compile_config_to_graph(&cfg)
            .unwrap_or_else(|e| panic!("the team compiles: {e:?}"));
        let build = StepId::from("turn_3_impl");
        for t in graph.ui_meta.iter_mut().flat_map(|m| m.turns.iter_mut()) {
            if t.id == build {
                t.gate = serde_json::from_value(json!({ "kind": "approve_card" }))
                    .unwrap_or_else(|e| panic!("gate fixture: {e}"));
            }
        }
        let step = find_step(&graph, &build).unwrap_or_else(|| panic!("no build step"));
        let checker = (graph.nodes.iter())
            .find(|n| n.id.as_str() == "agent-qa")
            .unwrap_or_else(|| panic!("no checker node"));
        assert!(step_gates_cards(step) && adviser_switch(checker, step).is_some());
        assert!(!is_adviser(&graph, checker) && !may_carry_stops_yolo(&graph, checker));
        assert!(advisers(&graph, &build).is_empty());
    }

    #[test]
    fn yolo_may_approve_covers_all_three_cases() {
        let on_ok = AdviserAdvice {
            stops_yolo: true,
            verdict: AdviserVerdict::Approved,
        };
        let on_rej = AdviserAdvice {
            stops_yolo: true,
            verdict: AdviserVerdict::Rejected,
        };
        let off_rej = AdviserAdvice {
            stops_yolo: false,
            verdict: AdviserVerdict::Rejected,
        };
        for (label, input, want) in [
            ("no advisers", &[][..], true),
            ("no rejection", &[on_ok][..], true),
            (
                "rejection with switch off does not stop",
                &[off_rej][..],
                true,
            ),
            (
                "approved hard + rejected soft still approves",
                &[on_ok, off_rej][..],
                true,
            ),
            ("rejection with switch on stops", &[on_rej][..], false),
            (
                "any hard rejection among others stops",
                &[on_ok, off_rej, on_rej][..],
                false,
            ),
        ] {
            assert_eq!(yolo_may_approve(input), want, "{label}");
        }
    }
}

//! Breakpoints: whether a run holds before a node starts, what the held node shows, and how
//! a person's decision applies. Pure; the coordinator does the waiting.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use flow_contracts::{
    CardId, FlowNode, FlowValue, NodeId, NodeKind, OutputCheckContext, OutputContract,
    OutputEvidence, OutputKind, PortId, SessionId, TurnId, ports,
    session_runtime::{
        Actor, BreakpointActionRequest, BreakpointTarget, HeldBreakpointState, RunOverrideAudit,
        RunOverrideKind,
    },
};

use crate::{output_checks::output_check_for, project_rules::render_agent_main_prompt};

const BRIEF: &str = "brief";

/// Where and how one run holds before its nodes start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BreakpointPlan {
    pub session_id: SessionId,
    pub turn_id: Option<TurnId>,
    /// The card the run works on; a card target holds the run's first node once.
    pub card_id: Option<CardId>,
    pub targets: Vec<BreakpointTarget>,
    /// Hold before every node.
    pub step_mode: bool,
    /// Output kinds from the step contracts; a node left out uses the kind it declares.
    pub output_kinds: BTreeMap<NodeId, OutputKind>,
    /// Nodes whose output no later step requires: a manual output that fails their
    /// contract is still accepted.
    pub unrequired_outputs: BTreeSet<NodeId>,
    /// Set by a Step decision: hold before the next node.
    pub pause_next: bool,
}

/// What a decision at a held node lets the run do.
#[derive(Clone, Debug, PartialEq)]
pub enum BreakpointResolution {
    /// Run the node, with the brief and named values replaced where given.
    Run {
        brief: Option<String>,
        named_values: Option<BTreeMap<String, String>>,
        audit: Option<RunOverrideAudit>,
    },
    /// Do not run the node; `output` is its output.
    Skip {
        output: FlowValue,
        audit: RunOverrideAudit,
    },
}

impl BreakpointPlan {
    /// The target `node` holds at, or `None` when it runs straight away.
    #[must_use]
    pub fn hold_target(&self, node: &FlowNode) -> Option<BreakpointTarget> {
        if !matches!(node.kind, NodeKind::Harness { .. } | NodeKind::Code { .. }) {
            return None;
        }
        let node_target = BreakpointTarget::Node {
            node_id: node.id.clone(),
        };
        if self.targets.contains(&node_target) {
            return Some(node_target);
        }
        let card_target = self
            .card_id
            .clone()
            .map(|card_id| BreakpointTarget::Card { card_id });
        if let Some(card_target) = card_target.filter(|t| self.targets.contains(t)) {
            return Some(card_target);
        }
        (self.step_mode || self.pause_next).then_some(node_target)
    }

    /// What the held node would run with: its brief, named values and resolved prompt.
    #[must_use]
    pub fn held_state(
        &self,
        target: BreakpointTarget,
        node: &FlowNode,
        inputs: &BTreeMap<PortId, FlowValue>,
        now_ms: i64,
    ) -> HeldBreakpointState {
        let prompt_port = PortId::from(ports::HARNESS_IN_PROMPT);
        let statics = static_vars(node);
        let mut named_values: BTreeMap<String, String> = statics
            .iter()
            .filter(|(name, _)| name.as_str() != BRIEF)
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        for (port, value) in inputs {
            if let (false, FlowValue::Text(text)) = (port == &prompt_port, value) {
                named_values.insert(port.as_str().to_owned(), text.clone());
            }
        }
        let brief = statics
            .get(BRIEF)
            .cloned()
            .or_else(|| match inputs.get(&prompt_port) {
                Some(FlowValue::Text(text)) => Some(text.clone()),
                Some(FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Workspace(_))
                | Some(FlowValue::Skip)
                | None => None,
            })
            .unwrap_or_default();
        let resolved_prompt = match &node.kind {
            NodeKind::Harness {
                prompt_template, ..
            } => {
                let mut vars: HashMap<&str, String> = named_values
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.clone()))
                    .collect();
                vars.insert(BRIEF, brief.clone());
                vars.insert("requirement", brief.clone());
                render_agent_main_prompt(prompt_template, &vars)
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. } => String::new(),
        };
        let expected_output_kind = self.output_kind(node);
        HeldBreakpointState {
            session_id: self.session_id.clone(),
            target,
            node_id: node.id.clone(),
            turn_id: self.turn_id.clone(),
            brief,
            named_values,
            resolved_prompt,
            expected_output_kind,
            can_manual_replace: expected_output_kind != OutputKind::Code,
            held_at_utc_ms: now_ms,
        }
    }

    /// Applies a decision on `held`. A refused decision (a manual output that fails the
    /// contract, or any manual output on a code node) changes nothing: the node stays held.
    pub fn resolve(
        &mut self,
        held: &HeldBreakpointState,
        action: BreakpointActionRequest,
        by: Actor,
        now_ms: i64,
    ) -> Result<BreakpointResolution, String> {
        let (brief, named_values, step) = match action {
            BreakpointActionRequest::Run {
                brief,
                named_values,
            } => (brief, named_values, false),
            BreakpointActionRequest::Step {
                brief,
                named_values,
            } => (brief, named_values, true),
            BreakpointActionRequest::SkipWithManualOutput { output } => {
                self.check_manual_output(held, &output)?;
                self.release(held, false);
                let audit = RunOverrideAudit {
                    overrides: vec![RunOverrideKind::ManualOutput],
                    by,
                    at_utc_ms: now_ms,
                };
                return Ok(BreakpointResolution::Skip { output, audit });
            }
            BreakpointActionRequest::ContinueRemovingBreakpoint => {
                self.targets.retain(|t| t != &held.target);
                self.step_mode = false;
                (None, None, false)
            }
        };
        self.release(held, step);
        let brief = brief.filter(|b| b != &held.brief);
        let named_values = named_values.filter(|v| v != &held.named_values);
        let overrides: Vec<RunOverrideKind> = [
            brief.as_ref().map(|_| RunOverrideKind::EditedBrief),
            named_values.as_ref().map(|_| RunOverrideKind::EditedInputs),
        ]
        .into_iter()
        .flatten()
        .collect();
        let audit = (!overrides.is_empty()).then_some(RunOverrideAudit {
            overrides,
            by,
            at_utc_ms: now_ms,
        });
        Ok(BreakpointResolution::Run {
            brief,
            named_values,
            audit,
        })
    }

    fn output_kind(&self, node: &FlowNode) -> OutputKind {
        if let Some(kind) = self.output_kinds.get(&node.id) {
            return *kind;
        }
        match &node.kind {
            NodeKind::Code { output_kind, .. } => *output_kind,
            NodeKind::Agent {
                required_output, ..
            } => required_output.unwrap_or(OutputKind::Any),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. } => OutputKind::Any,
        }
    }

    /// A card target holds once per run; a Step decision arms the next hold.
    fn release(&mut self, held: &HeldBreakpointState, step: bool) {
        if let BreakpointTarget::Card { .. } = held.target {
            self.targets.retain(|t| t != &held.target);
        }
        self.pause_next = step;
    }

    fn check_manual_output(
        &self,
        held: &HeldBreakpointState,
        output: &FlowValue,
    ) -> Result<(), String> {
        let kind = held.expected_output_kind;
        if kind == OutputKind::Code || !held.can_manual_replace {
            return Err(
                "Outputs of kind code change through commits; a manual output cannot replace them."
                    .to_owned(),
            );
        }
        let found = output_check_for(kind).check(&OutputCheckContext {
            contract: contract_for(kind),
            value: Some(output.clone()),
            evidence: OutputEvidence::default(),
        });
        if found.passed() || self.unrequired_outputs.contains(&held.node_id) {
            return Ok(());
        }
        let reasons: Vec<&str> = found.findings.iter().map(|f| f.message.as_str()).collect();
        Err(format!(
            "The manual output does not meet the {kind:?} output contract: {}",
            reasons.join(" ")
        ))
    }
}

/// Puts the edited brief and named values into the node and inputs of this one run.
pub fn apply_run_edits(
    node: &mut FlowNode,
    inputs: &mut BTreeMap<PortId, FlowValue>,
    brief: Option<&String>,
    named_values: Option<&BTreeMap<String, String>>,
) {
    let mut statics = BTreeMap::new();
    if let Some(brief) = brief {
        statics.insert(BRIEF.to_owned(), brief.clone());
        if let Some(FlowValue::Text(text)) = inputs.get_mut(&PortId::from(ports::HARNESS_IN_PROMPT))
        {
            text.clone_from(brief);
        }
    }
    for (name, value) in named_values.into_iter().flatten() {
        if let Some(FlowValue::Text(text)) = inputs.get_mut(&PortId::from(name.as_str())) {
            text.clone_from(value);
        } else {
            statics.insert(name.clone(), value.clone());
        }
    }
    if let NodeKind::Harness { static_vars, .. } = &mut node.kind {
        static_vars
            .get_or_insert_with(BTreeMap::new)
            .extend(statics);
    }
}

fn static_vars(node: &FlowNode) -> BTreeMap<String, String> {
    match &node.kind {
        NodeKind::Harness { static_vars, .. } => static_vars.clone().unwrap_or_default(),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Agent { .. }
        | NodeKind::Code { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. } => BTreeMap::new(),
    }
}

/// The plain contract of an output kind, for checking a manual output.
fn contract_for(kind: OutputKind) -> OutputContract {
    match kind {
        OutputKind::Any => OutputContract::Any,
        OutputKind::Text => OutputContract::Text {
            expected_files: Vec::new(),
        },
        OutputKind::Code => OutputContract::Code {
            check_command: None,
        },
        OutputKind::Data => OutputContract::Data {
            json_schema: None,
            fields: None,
        },
        OutputKind::Verdict => OutputContract::Verdict,
        OutputKind::Asset => OutputContract::Asset {
            accepted_mimes: Vec::new(),
        },
        OutputKind::Cards => OutputContract::Cards {
            placeholder_note: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{NodePosition, default_ports_for_kind};

    use super::*;

    fn harness(id: &str) -> FlowNode {
        let kind = NodeKind::Harness {
            cli_bin: "fake-cli".to_owned(),
            args_template: Vec::new(),
            prompt_template: "Do {{brief}} on {{topic}}".to_owned(),
            output_globs: Vec::new(),
            agent_id: None,
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: Some(BTreeMap::from([("topic".to_owned(), "docs".to_owned())])),
        };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    }

    fn plan(kind: OutputKind) -> BreakpointPlan {
        BreakpointPlan {
            session_id: SessionId::from("s1"),
            turn_id: None,
            card_id: None,
            targets: vec![BreakpointTarget::Node {
                node_id: NodeId::from("a"),
            }],
            step_mode: false,
            output_kinds: BTreeMap::from([(NodeId::from("a"), kind)]),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        }
    }

    fn hold(plan: &BreakpointPlan) -> Option<HeldBreakpointState> {
        let node = harness("a");
        let inputs = BTreeMap::from([(
            PortId::from(ports::HARNESS_IN_PROMPT),
            FlowValue::Text("the plan".to_owned()),
        )]);
        let target = plan.hold_target(&node)?;
        Some(plan.held_state(target, &node, &inputs, 7))
    }

    #[test]
    fn hit_shows_brief_values_and_prompt_and_run_edits_are_audited() {
        let mut plan = plan(OutputKind::Text);
        let held = hold(&plan);
        let Some(held) = held else {
            panic!("node a holds at its breakpoint");
        };
        assert_eq!(held.brief, "the plan");
        assert_eq!(
            held.named_values.get("topic").map(String::as_str),
            Some("docs")
        );
        assert_eq!(held.resolved_prompt, "Do the plan on docs");
        assert!(held.can_manual_replace);
        let action = BreakpointActionRequest::Run {
            brief: Some("a new plan".to_owned()),
            named_values: Some(BTreeMap::from([("topic".to_owned(), "api".to_owned())])),
        };
        let resolved = plan.resolve(&held, action, Actor::User, 9);
        let Ok(BreakpointResolution::Run {
            brief: Some(brief),
            named_values: Some(values),
            audit: Some(audit),
        }) = resolved
        else {
            panic!("run with edits resolves with an audit: {resolved:?}");
        };
        assert_eq!(
            audit.overrides,
            vec![RunOverrideKind::EditedBrief, RunOverrideKind::EditedInputs]
        );
        let mut node = harness("a");
        let mut inputs = BTreeMap::from([(
            PortId::from(ports::HARNESS_IN_PROMPT),
            FlowValue::Text("the plan".to_owned()),
        )]);
        apply_run_edits(&mut node, &mut inputs, Some(&brief), Some(&values));
        let edited = plan.held_state(held.target.clone(), &node, &inputs, 9);
        assert_eq!(edited.resolved_prompt, "Do a new plan on api");
        // Run without Step does not arm a pause; the breakpoint itself stays.
        assert!(!plan.pause_next && plan.hold_target(&harness("b")).is_none());
        assert!(plan.hold_target(&harness("a")).is_some());
    }

    #[test]
    fn step_pauses_the_next_node_and_continue_removes_the_breakpoint() {
        let mut plan = plan(OutputKind::Text);
        let Some(held) = hold(&plan) else {
            panic!("node a holds");
        };
        let step = BreakpointActionRequest::Step {
            brief: None,
            named_values: None,
        };
        assert!(matches!(
            plan.resolve(&held, step, Actor::User, 1),
            Ok(BreakpointResolution::Run { audit: None, .. })
        ));
        assert!(plan.hold_target(&harness("b")).is_some());
        let go_on = BreakpointActionRequest::ContinueRemovingBreakpoint;
        assert!(plan.resolve(&held, go_on, Actor::User, 2).is_ok());
        assert!(plan.hold_target(&harness("a")).is_none());
        assert!(plan.hold_target(&harness("b")).is_none());
    }

    #[test]
    fn manual_skip_is_checked_against_the_output_contract() {
        // (kind, output, node output required downstream, accepted)
        let cases = [
            (
                OutputKind::Text,
                FlowValue::Text("by hand".to_owned()),
                true,
                true,
            ),
            (
                OutputKind::Text,
                FlowValue::Text("  ".to_owned()),
                true,
                false,
            ),
            (
                OutputKind::Data,
                FlowValue::Text("not json".to_owned()),
                true,
                false,
            ),
            (
                OutputKind::Data,
                FlowValue::Text("not json".to_owned()),
                false,
                true,
            ),
            (
                OutputKind::Code,
                FlowValue::Text("fn main() {}".to_owned()),
                false,
                false,
            ),
        ];
        for (kind, output, required, accepted) in cases {
            let mut plan = plan(kind);
            if !required {
                plan.unrequired_outputs.insert(NodeId::from("a"));
            }
            let Some(held) = hold(&plan) else {
                panic!("node a holds");
            };
            assert_eq!(held.can_manual_replace, kind != OutputKind::Code);
            let action = BreakpointActionRequest::SkipWithManualOutput {
                output: output.clone(),
            };
            let resolved = plan.resolve(&held, action, Actor::User, 3);
            match resolved {
                Ok(BreakpointResolution::Skip { output: got, audit }) => {
                    assert!(accepted, "{kind:?} {output:?} should be refused");
                    assert_eq!(got, output);
                    assert_eq!(audit.overrides, vec![RunOverrideKind::ManualOutput]);
                }
                Err(message) => {
                    assert!(!accepted, "{kind:?} {output:?} refused: {message}");
                    if kind == OutputKind::Code {
                        assert!(message.contains("commits"), "{message}");
                    }
                    // Refused: the node stays held at its breakpoint.
                    assert!(plan.hold_target(&harness("a")).is_some());
                }
                Ok(other) => panic!("unexpected resolution {other:?}"),
            }
        }
    }
}

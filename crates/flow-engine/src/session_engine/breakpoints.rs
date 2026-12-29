//! Breakpoints: whether a run holds before a node starts, what the held node shows, and how
//! a person's decision applies. Pure; the coordinator does the waiting.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use flow_contracts::{
    CardId, FlowNode, FlowValue, GitSnapshot, NodeId, NodeKind, OutputCheckContext, OutputContract,
    OutputEvidence, OutputKind, PortDataType, PortId, SessionId, TurnId, default_ports_for_kind,
    ports,
    session_runtime::{
        Actor, BreakpointActionRequest, BreakpointTarget, HeldBreakpointState, RunOverrideAudit,
        RunOverrideKind,
    },
};

use crate::{
    output_checks::output_check_for,
    project_rules::{node_prompt_variables, render_node_prompt},
    replay_keys::hand_long_texts_as_files,
};

const BRIEF: &str = "brief";
const REQUIREMENT: &str = "requirement";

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
    /// The output contract of each node's step. A node left out cannot be skipped by hand.
    pub output_contracts: BTreeMap<NodeId, OutputContract>,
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

/// Inputs for building a [`HeldBreakpointState`] snapshot when a node pauses at a breakpoint.
#[derive(Clone, Debug)]
pub struct HeldStateInput<'a> {
    pub target: BreakpointTarget,
    pub node: &'a FlowNode,
    pub inputs: &'a BTreeMap<PortId, FlowValue>,
    pub scratch_dir: Option<&'a Path>,
    pub iteration: u32,
    pub merges_workspaces: bool,
    pub now_ms: i64,
}

impl BreakpointPlan {
    /// The target `node` holds at, or `None` when it runs straight away. A hold uses up the
    /// card target and a pending Step at once, so nodes that start together hold only once.
    pub fn hold_target(&mut self, node: &FlowNode) -> Option<BreakpointTarget> {
        if !matches!(node.kind, NodeKind::Harness { .. } | NodeKind::Code { .. }) {
            return None;
        }
        let has_node = self
            .targets
            .iter()
            .any(|t| matches!(t, BreakpointTarget::Node { node_id } if node_id == &node.id));
        let card_pos = self.card_id.as_ref().and_then(|cid| {
            self.targets
                .iter()
                .position(|t| matches!(t, BreakpointTarget::Card { card_id } if card_id == cid))
        });
        let target = if has_node {
            Some(BreakpointTarget::Node {
                node_id: node.id.clone(),
            })
        } else if let Some(pos) = card_pos {
            let card_target = self.targets.swap_remove(pos);
            self.targets.retain(|t| t != &card_target);
            Some(card_target)
        } else if self.step_mode || self.pause_next {
            Some(BreakpointTarget::Node {
                node_id: node.id.clone(),
            })
        } else {
            None
        };
        if target.is_some() {
            self.pause_next = false;
        }
        target
    }

    /// What the held node would run with: its brief, its text inputs by port (the prompt
    /// port only when a static brief stands in for it) and the prompt the executor renders
    /// for round `iteration`. A node that merges several workspaces cannot be skipped by hand.
    /// With the node's run scratch folder, an agent's long text shows in the brief and the
    /// prompt as its executor's note with the same path; the inputs by port stay whole. Writes
    /// nothing.
    #[must_use]
    pub fn held_state(&self, input: HeldStateInput<'_>) -> HeldBreakpointState {
        let HeldStateInput {
            target,
            node,
            inputs,
            scratch_dir,
            iteration,
            merges_workspaces,
            now_ms,
        } = input;
        let statics = static_vars(node);
        // Only an agent's executor hands a long text as a file; a code node gets it whole.
        let agent = matches!(node.kind, NodeKind::Harness { .. });
        let spilled = (scratch_dir.filter(|_| agent))
            .and_then(|dir| hand_long_texts_as_files(inputs, dir).ok());
        let shown = spilled.as_ref().map_or(inputs, |(shown, _)| shown);
        let mut vars = node_prompt_variables(statics, shown);
        vars.insert("iteration", iteration.to_string());
        let static_brief = statics.is_some_and(|s| s.contains_key(BRIEF));
        let named_values = inputs
            .iter()
            .filter(|(port, _)| static_brief || port.as_str() != ports::HARNESS_IN_PROMPT)
            .filter_map(|(port, value)| match value {
                FlowValue::Text(text) => Some((port.as_str().to_owned(), text.clone())),
                FlowValue::Json(_)
                | FlowValue::Asset(_)
                | FlowValue::Workspace(_)
                | FlowValue::Skip => None,
            })
            .collect();
        let resolved_prompt = match &node.kind {
            NodeKind::Harness {
                prompt_template, ..
            } => render_node_prompt(prompt_template, &vars),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => String::new(),
        };
        let contract = self.output_contracts.get(&node.id);
        let expected_output_kind = match (contract, &node.kind) {
            (Some(contract), _) => contract.kind(),
            (None, NodeKind::Code { output_kind, .. }) => *output_kind,
            (None, _) => OutputKind::Any,
        };
        HeldBreakpointState {
            session_id: self.session_id.clone(),
            target,
            node_id: node.id.clone(),
            turn_id: self.turn_id.clone(),
            brief: vars.get(BRIEF).cloned().unwrap_or_default(),
            named_values,
            resolved_prompt,
            expected_output_kind,
            can_manual_replace: contract.is_some_and(|c| c.kind() != OutputKind::Code)
                && !merges_workspaces,
            held_at_utc_ms: now_ms,
        }
    }

    /// Applies a decision on `held`. A refused decision (a manual output that fails the
    /// contract, or any manual output on a node that cannot be replaced) changes nothing: the
    /// node stays held. Named values the node does not show are ignored.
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
                self.release(false);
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
        self.release(step);
        let brief = brief.filter(|b| b != &held.brief);
        let named_values: Option<BTreeMap<String, String>> = named_values
            .map(|values| {
                values
                    .into_iter()
                    .filter(|(name, value)| held.named_values.get(name).is_some_and(|v| v != value))
                    .collect()
            })
            .filter(|values: &BTreeMap<String, String>| !values.is_empty());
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

    /// A Step decision arms the next hold; a decision on another held node never disarms it.
    fn release(&mut self, step: bool) {
        self.pause_next |= step;
    }

    fn check_manual_output(
        &self,
        held: &HeldBreakpointState,
        output: &FlowValue,
    ) -> Result<(), String> {
        let contract = match self.output_contracts.get(&held.node_id) {
            Some(contract) if held.can_manual_replace => contract,
            Some(_) | None if held.expected_output_kind == OutputKind::Code => {
                return Err(
                    "Outputs of kind code change through commits; a manual output \
                            cannot replace them."
                        .to_owned(),
                );
            }
            Some(_) | None => {
                return Err(
                    "This step has to run: it has no output contract to check a manual \
                            output against, or it merges several workspaces."
                        .to_owned(),
                );
            }
        };
        if let FlowValue::Workspace(_) = output {
            return Err("A workspace cannot be supplied by hand.".to_owned());
        }
        let found = output_check_for(contract.kind()).check(&OutputCheckContext {
            contract: contract.clone(),
            value: Some(output.clone()),
            evidence: OutputEvidence::default(),
        });
        if found.passed() || self.unrequired_outputs.contains(&held.node_id) {
            return Ok(());
        }
        let reasons: Vec<&str> = found.findings.iter().map(|f| f.message.as_str()).collect();
        Err(format!(
            "The manual output does not meet the {:?} output contract: {}",
            contract.kind(),
            reasons.join(" ")
        ))
    }
}

/// Puts the edited brief and named values into the node and inputs of this one run. Named
/// values replace text inputs. A brief that came from the prompt port replaces that port's
/// text; a static brief is replaced with `requirement`, leaving the handoff untouched.
pub fn apply_run_edits(
    node: &mut FlowNode,
    inputs: &mut BTreeMap<PortId, FlowValue>,
    brief: Option<&String>,
    named_values: Option<&BTreeMap<String, String>>,
) {
    for (name, value) in named_values.into_iter().flatten() {
        if let Some(FlowValue::Text(text)) = inputs.get_mut(&PortId::from(name.as_str())) {
            text.clone_from(value);
        }
    }
    let Some(brief) = brief else {
        return;
    };
    let static_brief = static_vars(node).is_some_and(|s| s.contains_key(BRIEF));
    if !static_brief
        && let Some(FlowValue::Text(text)) = inputs.get_mut(&PortId::from(ports::HARNESS_IN_PROMPT))
    {
        text.clone_from(brief);
    } else if let NodeKind::Harness { static_vars, .. } = &mut node.kind {
        let statics = static_vars.get_or_insert_with(BTreeMap::new);
        statics.insert(BRIEF.to_owned(), brief.clone());
        statics.insert(REQUIREMENT.to_owned(), brief.clone());
    }
}

/// The outputs of a node skipped by hand: `output` on the ports of its type, the node's
/// workspace input on its workspace ports, and Skip on the rest.
#[must_use]
pub fn manual_outputs(
    node: &FlowNode,
    output: &FlowValue,
    workspace: Option<&GitSnapshot>,
) -> BTreeMap<PortId, FlowValue> {
    let defaults = default_ports_for_kind(&node.kind).1;
    let specs = if node.outputs.is_empty() {
        &defaults
    } else {
        &node.outputs
    };
    specs
        .iter()
        .map(|spec| {
            let value = match (spec.data_type, output) {
                (PortDataType::Workspace, _) => {
                    workspace.map_or(FlowValue::Skip, |snap| FlowValue::Workspace(snap.clone()))
                }
                (PortDataType::Any, _)
                | (PortDataType::Text, FlowValue::Text(_))
                | (PortDataType::Json, FlowValue::Json(_))
                | (PortDataType::Asset, FlowValue::Asset(_)) => output.clone(),
                (PortDataType::Text | PortDataType::Json | PortDataType::Asset, _) => {
                    FlowValue::Skip
                }
            };
            (spec.id.clone(), value)
        })
        .collect()
}

fn static_vars(node: &FlowNode) -> Option<&BTreeMap<String, String>> {
    match &node.kind {
        NodeKind::Harness { static_vars, .. } => static_vars.as_ref(),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Agent { .. }
        | NodeKind::Code { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. }
        | NodeKind::SubFlow { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        NodePosition,
        projects_agents::{DataFieldDef, DataFieldType},
    };
    use serde_json::json;

    use super::*;

    /// A bound agent: a static brief (with `requirement`) and the upstream handoff in `{{prompt}}`.
    fn harness(id: &str, static_brief: bool) -> FlowNode {
        let statics = [("brief", "the plan"), ("requirement", "the plan")]
            .into_iter()
            .filter(|_| static_brief)
            .chain([("project.name", "demo")])
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let kind = NodeKind::Harness {
            cli_bin: "fake-cli".to_owned(),
            args_template: Vec::new(),
            prompt_template: "Do {{requirement}} with {{prompt}}".to_owned(),
            output_globs: Vec::new(),
            agent_id: None,
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: Some(statics),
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

    fn handoff() -> BTreeMap<PortId, FlowValue> {
        BTreeMap::from([(
            PortId::from(ports::HARNESS_IN_PROMPT),
            FlowValue::Text("h1 output".to_owned()),
        )])
    }

    fn plan(contract: Option<OutputContract>) -> BreakpointPlan {
        BreakpointPlan {
            session_id: SessionId::from("s1"),
            turn_id: None,
            card_id: None,
            targets: vec![BreakpointTarget::Node {
                node_id: NodeId::from("a"),
            }],
            step_mode: false,
            output_contracts: contract
                .map(|c| (NodeId::from("a"), c))
                .into_iter()
                .collect(),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        }
    }

    fn text_contract() -> Option<OutputContract> {
        Some(OutputContract::Text {
            expected_files: Vec::new(),
        })
    }

    fn hold(plan: &mut BreakpointPlan) -> Option<HeldBreakpointState> {
        let node = harness("a", true);
        let target = plan.hold_target(&node)?;
        let inputs = handoff();
        Some(plan.held_state(HeldStateInput {
            target,
            node: &node,
            inputs: &inputs,
            scratch_dir: None,
            iteration: 1,
            merges_workspaces: false,
            now_ms: 7,
        }))
    }

    #[test]
    fn held_node_shows_what_runs_and_a_brief_edit_keeps_the_handoff() {
        // (static brief, brief edit, named edits, shown values, prompt before, prompt after)
        let cases = [
            (
                true,
                "a new plan",
                vec![("prompt", "edited handoff"), ("project.name", "x")],
                vec![("prompt", "h1 output")],
                "Do the plan with h1 output",
                "Do a new plan with edited handoff",
            ),
            (
                true,
                "a new plan",
                vec![],
                vec![("prompt", "h1 output")],
                "Do the plan with h1 output",
                "Do a new plan with h1 output",
            ),
            (
                false,
                "a new plan",
                vec![("prompt", "ignored")],
                vec![],
                "Do h1 output with h1 output",
                "Do a new plan with a new plan",
            ),
        ];
        for (static_brief, brief, edits, shown, before, after) in cases {
            let mut plan = plan(text_contract());
            let mut node = harness("a", static_brief);
            let mut inputs = handoff();
            let Some(target) = plan.hold_target(&node) else {
                panic!("node a holds at its breakpoint");
            };
            let held = plan.held_state(HeldStateInput {
                target,
                node: &node,
                inputs: &inputs,
                scratch_dir: None,
                iteration: 1,
                merges_workspaces: false,
                now_ms: 7,
            });
            let pairs = |v: &[(&str, &str)]| -> BTreeMap<String, String> {
                v.iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect()
            };
            assert_eq!(held.named_values, pairs(&shown));
            assert_eq!(held.resolved_prompt, before);
            let action = BreakpointActionRequest::Run {
                brief: Some(brief.to_owned()),
                named_values: Some(pairs(&edits)),
            };
            let resolved = plan.resolve(&held, action, Actor::User, 9);
            let Ok(BreakpointResolution::Run {
                brief,
                named_values,
                audit: Some(audit),
            }) = resolved
            else {
                panic!("run with edits resolves with an audit: {resolved:?}");
            };
            let edited_inputs = static_brief && !edits.is_empty();
            assert_eq!(
                audit.overrides.contains(&RunOverrideKind::EditedInputs),
                edited_inputs
            );
            apply_run_edits(
                &mut node,
                &mut inputs,
                brief.as_ref(),
                named_values.as_ref(),
            );
            let edited = plan.held_state(HeldStateInput {
                target: held.target.clone(),
                node: &node,
                inputs: &inputs,
                scratch_dir: None,
                iteration: 1,
                merges_workspaces: false,
                now_ms: 9,
            });
            assert_eq!(edited.resolved_prompt, after);
            assert_eq!(edited.brief, "a new plan");
        }
        // Run without Step does not arm a pause; the breakpoint itself stays.
        let mut plan = plan(text_contract());
        assert!(!plan.pause_next && plan.hold_target(&harness("b", true)).is_none());
        assert!(plan.hold_target(&harness("a", true)).is_some());
        // The preview renders the round as the executor does.
        let mut node = harness("a", true);
        if let NodeKind::Harness {
            prompt_template, ..
        } = &mut node.kind
        {
            *prompt_template = "Round {{iteration}}: {{requirement}}".to_owned();
        }
        let target = BreakpointTarget::Node {
            node_id: node.id.clone(),
        };
        let inputs = handoff();
        let held = plan.held_state(HeldStateInput {
            target,
            node: &node,
            inputs: &inputs,
            scratch_dir: None,
            iteration: 3,
            merges_workspaces: false,
            now_ms: 7,
        });
        assert_eq!(held.resolved_prompt, "Round 3: the plan");
    }

    #[test]
    fn step_pauses_the_next_node_and_continue_removes_the_breakpoint() {
        let mut plan = plan(text_contract());
        let Some(held) = hold(&mut plan) else {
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
        assert!(plan.hold_target(&harness("b", true)).is_some());
        let go_on = BreakpointActionRequest::ContinueRemovingBreakpoint;
        assert!(plan.resolve(&held, go_on, Actor::User, 2).is_ok());
        assert!(plan.hold_target(&harness("a", true)).is_none());
        assert!(plan.hold_target(&harness("b", true)).is_none());

        // A and B held together: a Run on B after a Step on A still holds A's successor.
        let mut both = tests::plan(text_contract());
        both.targets.push(BreakpointTarget::Node {
            node_id: NodeId::from("b"),
        });
        let (Some(held_a), Some(_)) = (hold(&mut both), both.hold_target(&harness("b", true)))
        else {
            panic!("a and b hold");
        };
        let held_b = HeldBreakpointState {
            node_id: NodeId::from("b"),
            ..held_a.clone()
        };
        let step = BreakpointActionRequest::Step {
            brief: None,
            named_values: None,
        };
        let run = BreakpointActionRequest::Run {
            brief: None,
            named_values: None,
        };
        assert!(both.resolve(&held_a, step, Actor::User, 3).is_ok());
        assert!(both.resolve(&held_b, run, Actor::User, 4).is_ok());
        assert!(both.hold_target(&harness("c", true)).is_some());
        assert!(both.hold_target(&harness("d", true)).is_none());
    }

    #[test]
    fn manual_skip_is_checked_against_the_full_output_contract() {
        let data = Some(OutputContract::Data {
            json_schema: None,
            fields: Some(vec![DataFieldDef {
                name: "score".to_owned(),
                field_type: DataFieldType::Number,
                required: true,
                description: None,
            }]),
        });
        let code = Some(OutputContract::Code {
            check_command: None,
        });
        let text = |s: &str| FlowValue::Text(s.to_owned());
        // (contract, output, node output required downstream, accepted)
        let cases = [
            (text_contract(), text("by hand"), true, true),
            (text_contract(), text("  "), true, false),
            (data.clone(), FlowValue::Json(json!({})), true, false),
            (
                data.clone(),
                FlowValue::Json(json!({ "score": 3 })),
                true,
                true,
            ),
            (data, text("not json"), false, true),
            (code, text("fn main() {}"), false, false),
            (None, text("no contract"), false, false),
            (
                Some(OutputContract::Any),
                FlowValue::Workspace(GitSnapshot {
                    repo_root: std::path::PathBuf::from("/w"),
                    commit_sha: "c".to_owned(),
                    hidden_ref: "r".to_owned(),
                    diff_asset: None,
                    folder_heads: None,
                }),
                false,
                false,
            ),
        ];
        for (contract, output, required, accepted) in cases {
            let mut plan = plan(contract.clone());
            if !required {
                plan.unrequired_outputs.insert(NodeId::from("a"));
            }
            let Some(held) = hold(&mut plan) else {
                panic!("node a holds");
            };
            let replaceable = contract
                .as_ref()
                .is_some_and(|c| c.kind() != OutputKind::Code);
            assert_eq!(held.can_manual_replace, replaceable);
            let action = BreakpointActionRequest::SkipWithManualOutput {
                output: output.clone(),
            };
            match plan.resolve(&held, action, Actor::User, 3) {
                Ok(BreakpointResolution::Skip { output: got, audit }) => {
                    assert!(accepted, "{contract:?} {output:?} should be refused");
                    assert_eq!(got, output);
                    assert_eq!(audit.overrides, vec![RunOverrideKind::ManualOutput]);
                }
                Err(message) => {
                    assert!(!accepted, "{contract:?} {output:?} refused: {message}");
                    if !replaceable && contract.is_some() {
                        assert!(message.contains("commits"), "{message}");
                    }
                    // Refused: the node stays held at its breakpoint.
                    assert!(plan.hold_target(&harness("a", true)).is_some());
                }
                Ok(other) => panic!("unexpected resolution {other:?}"),
            }
        }
    }

    #[test]
    fn manual_output_goes_only_to_ports_of_its_type() {
        let node = harness("a", true);
        let snap = GitSnapshot {
            repo_root: std::path::PathBuf::from("/w"),
            commit_sha: "c".to_owned(),
            hidden_ref: "r".to_owned(),
            diff_asset: None,
            folder_heads: None,
        };
        let port = |id: &str| PortId::from(id);
        let outputs = manual_outputs(&node, &FlowValue::Text("t".to_owned()), Some(&snap));
        assert_eq!(
            outputs.get(&port(ports::HARNESS_OUT_TEXT)),
            Some(&FlowValue::Text("t".to_owned()))
        );
        assert_eq!(
            outputs.get(&port(ports::HARNESS_OUT_RESULT)),
            Some(&FlowValue::Skip)
        );
        assert_eq!(
            outputs.get(&port(ports::HARNESS_OUT_WORKSPACE)),
            Some(&FlowValue::Workspace(snap.clone()))
        );
        let verdict = FlowValue::Json(json!({ "approved": true }));
        let outputs = manual_outputs(&node, &verdict, Some(&snap));
        assert_eq!(
            outputs.get(&port(ports::HARNESS_OUT_RESULT)),
            Some(&verdict)
        );
        assert_eq!(
            outputs.get(&port(ports::HARNESS_OUT_TEXT)),
            Some(&FlowValue::Skip)
        );
    }
}

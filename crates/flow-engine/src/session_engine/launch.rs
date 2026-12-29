//! Launch planning: the title, the turns a flow's declarative Steps instantiate, the
//! defaults a prior session leaves, and the checks run before a session starts. Pure: the
//! caller passes the clock, detected CLIs, held limits and folders in.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentOverride, AgentProfile, AgentRuntimeConfig, AutoDisabledNode, CardsBy,
    CreateSessionRequest, DisabledImpactSeverity, FlowAgentBindingDef, FlowConfigFile, FlowGraph,
    FlowId, FlowRepeat, FolderPreflightStatus, LocalServerProbe, NodeId, NodeKind, ProjectId,
    Session, SessionId, SessionPreflightCheck, SessionPreflightReport, SessionTurn, StepId,
    StepSkipCondition, TokenUsage, TurnAgentExecution, TurnId, TurnOutputRequirement,
    TurnOutputSpec, TurnStatus,
};

use super::{availability::evaluate_given_reachability, rounds::round_plan};
use crate::{
    disabled_effects::{is_disabled, predict_disabled_node_effects},
    fallback::LimitHold,
    flow_validation::{
        REVIEWER_MODEL_LACKS_VISION_CODE, ValidationContext, validate_flow_diagnostics,
    },
    local_models::{LOCAL_MODEL_PREFIX, find_agent_refs_blocked_by_local_server},
};

/// The session's title: the given one, else the first nonblank line of the brief. The
/// brief itself is kept verbatim by the caller; nothing here changes it.
#[must_use]
pub fn derive_session_title(title: Option<&str>, brief: &str) -> String {
    title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .or_else(|| brief.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or_default()
        .to_owned()
}

fn skip_condition_holds(condition: StepSkipCondition, req: &CreateSessionRequest) -> bool {
    match condition {
        StepSkipCondition::InputIsSpec => req.input_is_spec == Some(true),
        StepSkipCondition::UserAuthoredCards => req.cards_by == Some(CardsBy::User),
    }
}

/// The flow's steps whose declared `skippable_when` holds for this launch.
#[must_use]
pub fn skipped_step_ids(flow: &FlowConfigFile, req: &CreateSessionRequest) -> Vec<StepId> {
    flow.turns
        .iter()
        .filter(|s| {
            s.skippable_when
                .is_some_and(|c| skip_condition_holds(c, req))
        })
        .map(|s| s.id.clone())
        .collect()
}

fn turn_agent(
    binding: &FlowAgentBindingDef,
    agents: &[AgentProfile],
    status: TurnStatus,
) -> TurnAgentExecution {
    let profile = binding
        .agent_id
        .as_ref()
        .and_then(|id| agents.iter().find(|a| &a.id == id));
    let model_label = match profile.map(|p| &p.runtime) {
        Some(AgentRuntimeConfig::CliHarness { model, .. }) => model.clone(),
        Some(AgentRuntimeConfig::CustomProgram { .. }) => "CustomProgram".to_owned(),
        None => "Default".to_owned(),
    };
    TurnAgentExecution {
        agent_id: binding.agent_id.clone(),
        agent_name: profile.map_or_else(|| binding.label.clone(), |p| p.name.clone()),
        agent_role: profile.map_or_else(|| "Agent".to_owned(), |p| p.role.clone()),
        model_label,
        status,
        duration_ms: 0,
        tokens: TokenUsage::default(),
        cached_tokens: 0,
        note: None,
        consult_targets: Vec::new(),
        incomplete_metrics: false,
        reported_tokens: None,
        override_audit: None,
    }
}

/// The nodes off for this launch, as one set. Layers, lowest first: the flow's own switches
/// (read from `graph`), the project's (`elsewhere`), then the session's: `disabled_node_ids`
/// and an `enabled: false` change turn a node off, an `enabled: true` change turns it back on.
/// A node the session turns back on has the flow's switches cleared in `graph`, so every
/// reader of the graph agrees with the set. Ids not in `graph` are dropped.
#[must_use]
pub fn effective_disabled_nodes(
    graph: &mut FlowGraph,
    req: &CreateSessionRequest,
    elsewhere: impl IntoIterator<Item = NodeId>,
) -> BTreeSet<NodeId> {
    let session_switch = |on: bool| {
        req.node_overrides
            .iter()
            .flatten()
            .filter(move |o| o.changes.enabled == Some(on))
            .map(|o| &o.node_id)
    };
    let turned_on: BTreeSet<&NodeId> = session_switch(true).collect();
    for node in graph.nodes.iter_mut().filter(|n| turned_on.contains(&n.id)) {
        if let Some(meta) = node.ui_meta.as_mut() {
            meta.enabled = None;
            if let Some(patch) = meta.override_patch.as_mut() {
                patch.enabled = None;
            }
        }
        if let NodeKind::Agent {
            overrides: Some(ov),
            ..
        } = &mut node.kind
        {
            ov.enabled = None;
        }
    }
    let node_ids: BTreeSet<&NodeId> = graph.nodes.iter().map(|n| &n.id).collect();
    graph
        .nodes
        .iter()
        .filter(|n| is_disabled(n))
        .map(|n| n.id.clone())
        .chain(elsewhere)
        .chain(req.disabled_node_ids.iter().flatten().cloned())
        .chain(session_switch(false).cloned())
        .filter(|n| node_ids.contains(n) && !turned_on.contains(n))
        .collect()
}

/// The nodes off by the flow's own design: off in the flow file (`file_graph`, compiled before
/// the session's changes are laid on it) and turned off neither by the project (`elsewhere`)
/// nor by the session (`disabled_node_ids`, an `enabled: false` change). Nobody turned them
/// off, so the launch checks do not warn of them ([`PreflightFacts::off_by_design`]).
#[must_use]
pub fn off_by_flow_design(
    file_graph: &FlowGraph,
    req: &CreateSessionRequest,
    elsewhere: impl IntoIterator<Item = NodeId>,
) -> BTreeSet<NodeId> {
    let session_off = (req.node_overrides.iter().flatten())
        .filter(|o| o.changes.enabled == Some(false))
        .map(|o| o.node_id.clone());
    let turned_off: BTreeSet<NodeId> = (elsewhere.into_iter())
        .chain(req.disabled_node_ids.iter().flatten().cloned())
        .chain(session_off)
        .collect();
    (file_graph.nodes.iter())
        .filter(|n| is_disabled(n) && !turned_off.contains(&n.id))
        .map(|n| n.id.clone())
        .collect()
}

/// One turn per declarative Step of the flow, in step order. Steps whose `skippable_when`
/// holds for this launch start as `Skipped`; every other step starts `Pending`. Agents of
/// `disabled` nodes (see [`effective_disabled_nodes`]) are left out of their turn.
#[must_use]
pub fn build_turns_from_flow(
    session_id: &SessionId,
    flow: &FlowConfigFile,
    req: &CreateSessionRequest,
    disabled: &BTreeSet<NodeId>,
    agents: &[AgentProfile],
    mut next_turn_id: impl FnMut() -> TurnId,
) -> Vec<SessionTurn> {
    let skipped = skipped_step_ids(flow, req);
    let mut rounds: Vec<_> = flow.rounds.iter().collect();
    rounds.sort_by_key(|r| r.order_index);
    let mut steps: Vec<_> = flow.turns.iter().collect();
    steps.sort_by_key(|s| s.order_index);
    let title_of = |id: &StepId| {
        flow.turns
            .iter()
            .find(|s| &s.id == id)
            .map(|s| s.title.as_str())
    };

    steps
        .into_iter()
        .zip(0u32..)
        .map(|(step, order_index)| {
            let status = if skipped.contains(&step.id) {
                TurnStatus::Skipped
            } else {
                TurnStatus::Pending
            };
            let round = rounds
                .iter()
                .position(|r| r.turn_ids.contains(&step.id))
                .and_then(|i| u32::try_from(i + 1).ok())
                .unwrap_or(1);
            let requirement = match (step.optional, step.output_kind) {
                (Some(true), _) | (_, None) => TurnOutputRequirement::Optional,
                (Some(false) | None, Some(_)) => TurnOutputRequirement::Required,
            };
            SessionTurn {
                id: next_turn_id(),
                session_id: session_id.clone(),
                order_index,
                round,
                title: step.title.clone(),
                requires: step
                    .requires
                    .iter()
                    .flatten()
                    .filter_map(title_of)
                    .collect::<Vec<_>>()
                    .join(", "),
                output_spec: TurnOutputSpec {
                    requirement,
                    expected_kind: step.output_kind,
                    description: step.description.clone(),
                },
                // A gate after counts too; `waits_for_me` reads both spellings of the one before.
                human_gate: step.gate.is_some() || step.waits_for_me(),
                loop_label: None,
                status,
                started_at_utc_ms: None,
                ended_at_utc_ms: None,
                duration_ms: 0,
                tokens: TokenUsage::default(),
                agents: flow
                    .agents
                    .iter()
                    .filter(|a| a.turn_id.as_ref() == Some(&step.id))
                    .filter(|a| !disabled.contains(&a.node_id))
                    .map(|a| turn_agent(a, agents, status))
                    .collect(),
                outputs: Vec::new(),
                conversation: Vec::new(),
                activity: Vec::new(),
                step_id: Some(step.id.clone()),
                stopped_by: None,
                spec_checks: None,
                spec_unchecked: None,
                card_progress: None,
            }
        })
        .collect()
}

/// The launch form's starting choices: those of the latest prior session of the same
/// project and flow, with folders that no longer exist left unticked and choices for nodes
/// no longer in the flow (`flow_node_ids`) dropped. Only the nodes the user turned off are
/// seeded, never those the flow or the project turned off.
#[must_use]
pub fn compute_launch_defaults(
    prior_sessions: &[Session],
    project_id: Option<&ProjectId>,
    flow_id: &FlowId,
    existing_folder_ids: &[String],
    flow_node_ids: &BTreeSet<NodeId>,
) -> CreateSessionRequest {
    let base = CreateSessionRequest {
        project_id: project_id.cloned(),
        flow_id: Some(flow_id.clone()),
        ..CreateSessionRequest::default()
    };
    let latest = prior_sessions
        .iter()
        .filter(|s| s.project_id.as_ref() == project_id && s.flow_id.as_ref() == Some(flow_id))
        .filter_map(|s| s.launch_snapshot.as_ref().map(|snap| (s, snap)))
        .max_by_key(|(s, _)| s.created_at_utc_ms);
    let Some((prior, snap)) = latest else {
        return base;
    };
    CreateSessionRequest {
        yolo_enabled: prior.yolo_enabled,
        delivery_policy: Some(prior.delivery_policy),
        commit_author_mode: Some(prior.commit_author_mode),
        yolo: snap.yolo.clone(),
        max_rounds: snap.max_rounds,
        cards_by: snap.cards_by,
        input_is_spec: snap.input_is_spec,
        selected_folder_ids: snap.selected_folder_ids.as_ref().map(|ids| {
            ids.iter()
                .filter(|id| existing_folder_ids.contains(id))
                .cloned()
                .collect()
        }),
        named_inputs: snap.named_inputs.as_ref().map(|inputs| {
            inputs
                .iter()
                .filter(|(id, _)| flow_node_ids.contains(&NodeId::new(id.as_str())))
                .map(|(id, value)| (id.clone(), value.clone()))
                .collect()
        }),
        // A re-enable (`enabled: true`) is a choice for that one launch: carrying it over
        // would silently win over a node the project or flow turns off later.
        node_overrides: snap.node_overrides.as_ref().map(|list| {
            list.iter()
                .filter(|o| flow_node_ids.contains(&o.node_id))
                .filter_map(|o| {
                    let mut kept = o.clone();
                    if kept.changes.enabled == Some(true) {
                        kept.changes.enabled = None;
                    }
                    (kept.changes != AgentOverride::default()).then_some(kept)
                })
                .collect()
        }),
        disabled_node_ids: snap.chosen_disabled_node_ids.as_ref().map(|ids| {
            ids.iter()
                .filter(|id| flow_node_ids.contains(id))
                .cloned()
                .collect()
        }),
        ..base
    }
}

/// What a preflight looks at. `validation.disabled_nodes` holds the nodes turned off for
/// this launch; `validation.installed_harnesses` the CLIs detected on this machine.
pub struct PreflightFacts<'a> {
    pub graph: &'a FlowGraph,
    pub validation: &'a ValidationContext<'a>,
    pub skipped_step_ids: &'a [StepId],
    pub yolo_enabled: bool,
    pub limit_holds: &'a [LimitHold],
    pub local_server: &'a LocalServerProbe,
    pub now_utc_ms: i64,
    /// The repeat this launch runs: the start's when it sends one, else the flow's.
    pub repeat: Option<&'a FlowRepeat>,
    /// The nodes of `validation.disabled_nodes` off only in the flow file
    /// ([`off_by_flow_design`]): no `node_turned_off` warning, only a failure if one breaks the
    /// flow.
    pub off_by_design: &'a BTreeSet<NodeId>,
}

pub(super) fn check(
    code: &str,
    status: FolderPreflightStatus,
    summary: String,
    node_id: Option<NodeId>,
    step_id: Option<StepId>,
    remediation: Option<&str>,
) -> SessionPreflightCheck {
    SessionPreflightCheck {
        id: node_id
            .as_ref()
            .map_or_else(|| code.to_owned(), |n| format!("{code}:{n}")),
        status,
        summary,
        step_id,
        node_id,
        remediation: remediation.map(str::to_owned),
    }
}

/// The checks run before launch. Flow errors outside skipped steps fail the launch; turned
/// off nodes, held CLI limits, unattended shell access, missing local models and a session
/// that repeats (its largest number of rounds and every agent not on the local model server)
/// warn.
#[must_use]
pub fn evaluate_session_preflight(f: &PreflightFacts<'_>) -> SessionPreflightReport {
    use FolderPreflightStatus::{Fail, Warn};
    let in_skipped = |s: Option<&StepId>| s.is_some_and(|s| f.skipped_step_ids.contains(s));
    fn step_of(n: &flow_contracts::FlowNode) -> Option<&StepId> {
        n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref())
    }
    let skipped_nodes: BTreeSet<&NodeId> = f
        .graph
        .nodes
        .iter()
        .filter(|n| in_skipped(step_of(n)))
        .map(|n| &n.id)
        .collect();
    let mut checks = Vec::new();

    let diagnostics = validate_flow_diagnostics(f.graph, f.validation);
    for d in diagnostics.errors {
        if in_skipped(d.turn_id.as_ref())
            || d.node_id
                .as_ref()
                .is_some_and(|n| skipped_nodes.contains(n))
        {
            continue;
        }
        checks.push(check(&d.code, Fail, d.message, d.node_id, d.turn_id, None));
    }
    for d in diagnostics
        .warnings
        .into_iter()
        .filter(|d| d.code == REVIEWER_MODEL_LACKS_VISION_CODE)
    {
        if in_skipped(d.turn_id.as_ref())
            || d.node_id
                .as_ref()
                .is_some_and(|n| skipped_nodes.contains(n))
        {
            continue;
        }
        checks.push(check(
            &d.code,
            Warn,
            d.message,
            d.node_id,
            d.turn_id,
            Some("Choose a model with vision support or continue without visual review."),
        ));
    }

    for effect in predict_disabled_node_effects(f.graph, f.validation.disabled_nodes) {
        let status = match effect.severity {
            DisabledImpactSeverity::BreaksFlow => Fail,
            DisabledImpactSeverity::NoEffect | DisabledImpactSeverity::ChangesFlow => Warn,
        };
        if status == Warn && f.off_by_design.contains(&effect.node_id) {
            continue;
        }
        let step = f
            .graph
            .nodes
            .iter()
            .find(|n| n.id == effect.node_id)
            .and_then(step_of)
            .cloned();
        let remediation = Some("Turn the node back on if this step needs it.");
        checks.push(check(
            "node_turned_off",
            status,
            effect.summary,
            Some(effect.node_id),
            step,
            remediation,
        ));
    }

    let active: Vec<_> = f
        .graph
        .nodes
        .iter()
        .filter(|n| !skipped_nodes.contains(&n.id) && !f.validation.disabled_nodes.contains(&n.id))
        .filter_map(|n| match &n.kind {
            NodeKind::Agent {
                agent_id: Some(id),
                overrides,
                ..
            } => f
                .validation
                .agents
                .get(id)
                .map(|p| (n, p, overrides.as_ref())),
            NodeKind::Agent { agent_id: None, .. }
            | NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => None,
        })
        .collect();
    let blocked =
        find_agent_refs_blocked_by_local_server(active.iter().map(|(_, p, _)| *p), f.local_server);
    let mut not_local: Vec<String> = Vec::new();

    for (node, profile, node_override) in active {
        let patch = node
            .ui_meta
            .as_ref()
            .and_then(|m| m.override_patch.as_ref());
        let layers: Vec<&AgentOverride> = node_override.into_iter().chain(patch).collect();
        let (step, label) = (step_of(node), &node.label);
        let mut name_not_local = |model: Option<&String>, named: String| {
            if !model.is_some_and(|m| m.starts_with(LOCAL_MODEL_PREFIX))
                && !not_local.contains(&named)
            {
                not_local.push(named);
            }
        };
        if let AgentRuntimeConfig::CustomProgram { model_hint, .. } = &profile.runtime {
            name_not_local(model_hint.as_ref(), label.clone());
        }
        if let AgentRuntimeConfig::CliHarness {
            provider,
            model: model_of_profile,
            tools,
            ..
        } = &profile.runtime
        {
            let harness = layers
                .iter()
                .rev()
                .find_map(|o| o.provider.as_ref())
                .unwrap_or(provider);
            let model = layers.iter().rev().find_map(|o| o.model.as_ref());
            let model = model.unwrap_or(model_of_profile);
            name_not_local(Some(model), format!("{label} ({harness})"));
            let shell = layers
                .iter()
                .rev()
                .find_map(|o| o.tools.as_ref())
                .unwrap_or(tools)
                .shell;
            let held = f
                .limit_holds
                .iter()
                .find(|h| &h.harness_id == harness && h.next_try_at_utc_ms > f.now_utc_ms);
            if held.is_some() {
                let summary = format!("{label}: {harness} is resting after hitting its limit.");
                checks.push(check(
                    "limit_held",
                    Warn,
                    summary,
                    Some(node.id.clone()),
                    step.cloned(),
                    Some("Wait for the limit to reset or pick another CLI."),
                ));
            }
            if f.yolo_enabled && shell {
                let summary = format!("{label} can run shell commands without asking you.");
                checks.push(check(
                    "shell_unattended",
                    Warn,
                    summary,
                    Some(node.id.clone()),
                    step.cloned(),
                    Some("Turn off YOLO or shell access if that is not wanted."),
                ));
            }
        }
        if blocked.contains(&profile.id) {
            let summary = format!("{label}: its local model server does not offer the model.");
            checks.push(check(
                "local_model_unavailable",
                Warn,
                summary,
                Some(node.id.clone()),
                step.cloned(),
                Some("Start the local model server or change the model."),
            ));
        }
    }

    // A session that repeats says what every round will run before the person starts it. It
    // only warns: the person chose the number.
    if let Some(rounds) = f
        .repeat
        .map(|r| round_plan(r).max_rounds)
        .filter(|n| n.get() > 1)
    {
        let summary = if not_local.is_empty() {
            format!("This session runs up to {rounds} rounds, all on your local model server.")
        } else {
            let names = not_local.join(", ");
            format!("This session runs up to {rounds} rounds. Each round runs {names}.")
        };
        let remediation = Some("Lower the number of rounds under Repeat if that is too many.");
        checks.push(check(
            "repeat_rounds",
            Warn,
            summary,
            None,
            None,
            remediation,
        ));
    }

    SessionPreflightReport {
        can_launch: !checks.iter().any(|c| c.status == Fail),
        skipped_step_ids: f.skipped_step_ids.to_vec(),
        checks,
        auto_disabled_nodes: None,
    }
}

/// The checks of a start that turned `auto_off` off itself (`evaluate_start_node_availability`;
/// they are in `f.validation.disabled_nodes`) and was `given` values: such a node is told by why
/// it cannot run here, not warned of as one the person turned off, and the routes `given` takes
/// must reach a node that is on in each step that runs ([`evaluate_given_reachability`]).
#[must_use]
pub fn evaluate_start_preflight(
    f: &PreflightFacts<'_>,
    auto_off: Vec<AutoDisabledNode>,
    given: &BTreeMap<String, String>,
) -> SessionPreflightReport {
    let mut report = evaluate_session_preflight(f);
    let turned_off = |id: &str| {
        id.strip_prefix("node_turned_off:")
            .is_some_and(|node_id| auto_off.iter().any(|a| a.node_id.as_str() == node_id))
    };
    (report.checks).retain(|c| c.status == FolderPreflightStatus::Fail || !turned_off(&c.id));
    report.checks.extend(evaluate_given_reachability(
        f.graph,
        given,
        f.validation.disabled_nodes,
        &auto_off,
        f.skipped_step_ids,
    ));
    report.can_launch = !(report.checks.iter()).any(|c| c.status == FolderPreflightStatus::Fail);
    report.auto_disabled_nodes = (!auto_off.is_empty()).then_some(auto_off);
    report
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::collections::{BTreeMap, BTreeSet};

    use flow_contracts::{
        AgentId, FlowEngineBackend, HarnessDescriptor, HarnessId, NodeId, Session,
        SessionNodeOverride,
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::{LOCAL_MODEL_PREFIX, LimitWhy, default_flow_engine};

    fn agent(node: &str, agent_id: &str, step: &str) -> Value {
        json!({"node_id": node, "label": node, "agent_id": agent_id, "turn_id": step, "position": {"x": 0, "y": 0}})
    }
    fn link(id: &str, from: &str, from_port: &str, to: &str) -> Value {
        json!({"id": id, "from_node": from, "from_port": from_port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"})
    }
    fn flow() -> FlowConfigFile {
        let step = |id: &str, i: u32, skip: Value| json!({"id": id, "order_index": i, "title": id.to_uppercase(), "description": "", "output_kind": "Any", "skippable_when": skip});
        serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_t", "name": "T", "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [step("s1", 1, json!("input_is_spec")), step("s2", 2, json!("user_authored_cards")), step("s3", 3, Value::Null)],
            "inputs": [], "loops": [],
            "agents": [agent("a1", "agt_a", "s1"), agent("a2", "agt_b", "s2"), agent("a3", "agt_b", "s3")],
            "connections": [link("e1", "start", "out", "a1"), link("e2", "a1", "text", "a2"), link("e3", "a2", "text", "a3")],
        }))
        .unwrap()
    }
    fn profile(id: &str, harness: &str, model: &str, shell: bool) -> AgentProfile {
        serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": harness, "model": model, "effort": null, "system_prompt": "", "main_prompt": "Go",
                "tools": {"read": true, "edit": true, "shell": shell, "web": false, "library_item_ids": []}},
            "output_contract": {"kind": "any"}, "budgets": {"timeout_secs": 300, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 0, "updated_at_utc_ms": 0,
        }))
        .unwrap()
    }
    fn harness(id: &str, model: &str) -> HarnessDescriptor {
        serde_json::from_value(json!({"harness_id": id, "harness_class": "X", "display_name": id, "binary_name": id, "capabilities": {}, "commands": [],
            "models": [{"id": model, "label": model, "efforts": []}]}))
        .unwrap()
    }

    #[test]
    fn derive_session_title_takes_first_nonblank_brief_line() {
        let brief = "\n   \n  Fix the login bug  \nsecond line\n";
        for (title, expected) in [
            (None, "Fix the login bug"),
            (Some("  "), "Fix the login bug"),
            (Some(" Mine "), "Mine"),
        ] {
            assert_eq!(derive_session_title(title, brief), expected);
        }
        assert_eq!(brief, "\n   \n  Fix the login bug  \nsecond line\n");
        assert_eq!(derive_session_title(None, " \n "), "");
    }

    #[test]
    fn build_turns_skips_only_steps_whose_declared_condition_holds() {
        let agents = [
            profile("agt_a", "h1", "m", false),
            profile("agt_b", "h1", "m", false),
        ];
        let cases = [
            (
                None,
                None,
                [
                    TurnStatus::Pending,
                    TurnStatus::Pending,
                    TurnStatus::Pending,
                ],
            ),
            (
                Some(true),
                None,
                [
                    TurnStatus::Skipped,
                    TurnStatus::Pending,
                    TurnStatus::Pending,
                ],
            ),
            (
                Some(false),
                Some(CardsBy::User),
                [
                    TurnStatus::Pending,
                    TurnStatus::Skipped,
                    TurnStatus::Pending,
                ],
            ),
            (
                Some(true),
                Some(CardsBy::Agents),
                [
                    TurnStatus::Skipped,
                    TurnStatus::Pending,
                    TurnStatus::Pending,
                ],
            ),
        ];
        for (input_is_spec, cards_by, expected) in cases {
            let req = CreateSessionRequest {
                input_is_spec,
                cards_by,
                ..CreateSessionRequest::default()
            };
            let mut n = 0;
            let off = BTreeSet::from([NodeId::new("a2")]);
            let turns = build_turns_from_flow(
                &SessionId::new("ses_1"),
                &flow(),
                &req,
                &off,
                &agents,
                || {
                    n += 1;
                    TurnId::new(format!("trn_{n}"))
                },
            );
            let statuses: Vec<_> = turns.iter().map(|t| t.status).collect();
            assert_eq!(statuses, expected, "{input_is_spec:?} {cards_by:?}");
            let titles: Vec<_> = turns.iter().map(|t| t.title.as_str()).collect();
            assert_eq!(titles, ["S1", "S2", "S3"]);
            assert_eq!(turns[0].agents[0].agent_name, "agt_a");
            assert_eq!(turns[2].agents[0].status, TurnStatus::Pending);
            assert!(turns[1].agents.is_empty(), "a2 is off");
        }
        // A turn ticks "wait for me" for a step that waits, in either spelling, or has a gate.
        let mut gated = flow();
        gated.turns[0].wait_for_me = Some(true);
        gated.turns[1].gate = serde_json::from_value(json!({ "kind": "approve_output" })).ok();
        let req = CreateSessionRequest::default();
        let none = BTreeSet::new();
        let turns =
            build_turns_from_flow(&SessionId::new("s"), &gated, &req, &none, &agents, || {
                TurnId::new("trn")
            });
        let ticks: Vec<_> = turns.iter().map(|t| t.human_gate).collect();
        assert_eq!(ticks, [true, true, false]);
    }

    #[test]
    fn a_node_off_only_in_the_flow_file_is_not_warned_of_at_launch() {
        let ids = |list: &[&str]| list.iter().map(|n| NodeId::new(*n)).collect::<Vec<_>>();
        let mut flow = flow();
        flow.agents
            .push(serde_json::from_value(agent("a4", "agt_b", "s3")).unwrap());
        for a in flow
            .agents
            .iter_mut()
            .filter(|a| a.node_id.as_str() == "a3")
        {
            a.enabled = Some(false);
        }
        let graph = default_flow_engine()
            .compile_config_to_graph(&flow)
            .unwrap();
        let agents: BTreeMap<AgentId, AgentProfile> = [profile("agt_a", "h1", "m", false)]
            .into_iter()
            .chain([profile("agt_b", "h1", "m", false)])
            .map(|p| (p.id.clone(), p))
            .collect();
        let harnesses = BTreeMap::from([(HarnessId::new("h1"), harness("h1", "m"))]);
        let installed = BTreeSet::from([HarnessId::new("h1")]);
        // project off, launch off, session off: still the flow's design, and warned of
        type Ids<'a> = &'a [&'a str];
        let cases: [(Ids, Ids, Ids, bool); 4] = [
            (&[], &[], &[], false),
            (&["a3"], &[], &[], true),
            (&[], &["a3"], &[], true),
            (&[], &[], &["a3"], true),
        ];
        for (project_off, launch_off, session_off, warned) in cases {
            let change = |n: &&str| json!({"node_id": n, "changes": {"enabled": false}});
            let req: CreateSessionRequest = serde_json::from_value(json!({
                "title": "t", "brief": "", "yolo_enabled": false, "turns": [],
                "disabled_node_ids": launch_off,
                "node_overrides": session_off.iter().map(change).collect::<Vec<_>>(),
            }))
            .unwrap();
            let designed = off_by_flow_design(&graph, &req, ids(project_off));
            assert_eq!(
                designed.is_empty(),
                warned,
                "{project_off:?} {launch_off:?}"
            );
            let disabled = BTreeSet::from([NodeId::new("a3")]);
            let ctx = ValidationContext {
                agents: &agents,
                harnesses: &harnesses,
                installed_harnesses: &installed,
                disabled_nodes: &disabled,
            };
            let report = evaluate_session_preflight(&PreflightFacts {
                graph: &graph,
                validation: &ctx,
                skipped_step_ids: &[],
                yolo_enabled: false,
                limit_holds: &[],
                local_server: &LocalServerProbe::NotConfigured,
                now_utc_ms: 0,
                repeat: None,
                off_by_design: &designed,
            });
            let got = (report.checks.iter()).any(|c| c.id == "node_turned_off:a3");
            assert_eq!(
                got, warned,
                "{project_off:?} {launch_off:?} {session_off:?}"
            );
            assert!(report.can_launch, "{:?}", report.checks);
        }
    }

    #[test]
    fn effective_disabled_nodes_layers_flow_then_project_then_session() {
        let ids = |list: &[&str]| list.iter().map(|n| NodeId::new(*n)).collect::<Vec<_>>();
        type Ids<'a> = &'a [&'a str];
        // flow off, project off, request off, session on, session off, expected
        let cases: [(Ids, Ids, Ids, Ids, Ids, Ids); 7] = [
            (&["a1"], &[], &[], &[], &[], &["a1"]),
            (&["a1"], &[], &[], &["a1"], &[], &[]),
            (&[], &["a2", "a3"], &[], &["a2"], &[], &["a3"]),
            (&[], &[], &["a1"], &["a1"], &[], &[]),
            (&[], &[], &["a3"], &[], &["a2"], &["a2", "a3"]),
            (&["a2"], &["a1"], &[], &[], &[], &["a1", "a2"]),
            (&[], &["ghost"], &["gone"], &[], &[], &[]),
        ];
        let agents = [
            profile("agt_a", "h1", "m", false),
            profile("agt_b", "h1", "m", false),
        ];
        for (flow_off, project_off, request, on, off, expected) in cases {
            let mut flow = flow();
            for a in &mut flow.agents {
                if flow_off.contains(&a.node_id.as_str()) {
                    a.enabled = Some(false);
                }
            }
            let mut graph = default_flow_engine()
                .compile_config_to_graph(&flow)
                .unwrap();
            let change = |n: &&str, on: bool| json!({"node_id": n, "changes": {"enabled": on}});
            let req: CreateSessionRequest = serde_json::from_value(json!({
                "title": "t", "brief": "", "yolo_enabled": false, "turns": [],
                "disabled_node_ids": request,
                "node_overrides": on.iter().map(|n| change(n, true)).chain(off.iter().map(|n| change(n, false))).collect::<Vec<_>>(),
            }))
            .unwrap();
            let got = effective_disabled_nodes(&mut graph, &req, ids(project_off));
            let row = format!("{flow_off:?} {project_off:?} {request:?} {on:?} {off:?}");
            assert_eq!(
                got.iter().cloned().collect::<Vec<_>>(),
                ids(expected),
                "{row}"
            );
            let graph_off: BTreeSet<NodeId> = graph
                .nodes
                .iter()
                .filter(|n| is_disabled(n))
                .map(|n| n.id.clone())
                .collect();
            assert!(
                graph_off.is_subset(&got),
                "{row}: the graph agrees with the set"
            );
            let turns =
                build_turns_from_flow(&SessionId::new("ses_1"), &flow, &req, &got, &agents, || {
                    TurnId::new("trn")
                });
            let running: Vec<_> = turns
                .iter()
                .filter(|t| !t.agents.is_empty())
                .map(|t| t.order_index)
                .collect();
            let expected_running: Vec<u32> = ["a1", "a2", "a3"]
                .iter()
                .zip(0u32..)
                .filter(|(n, _)| !expected.contains(n))
                .map(|(_, i)| i)
                .collect();
            assert_eq!(running, expected_running, "{row}: turns follow the set");
        }
    }

    #[test]
    fn compute_launch_defaults_reuses_prior_choices_and_unticks_missing_folders() {
        let session = |id: &str, flow_id: &str, at: i64, folders: Value| -> Session {
            serde_json::from_value(json!({
                "id": id, "project_id": "prj_1", "flow_id": flow_id, "project_name": "P", "title": "t", "brief": "b",
                "status": "Completed", "yolo_enabled": true, "delivered_round": 0, "current_round": 1,
                "delivery_policy": "Manual", "commit_author_mode": "UseGitConfig", "active_turn_id": null, "linked_run_id": null,
                "launch_snapshot": {"flow": flow(), "skipped_step_ids": [], "selected_folder_ids": folders, "cards_by": "user", "launched_at_utc_ms": at,
                    "node_overrides": [{"node_id": "a1", "changes": {"enabled": true, "model": "m1"}}, {"node_id": "a2", "changes": {"enabled": true}}, {"node_id": "gone", "changes": {}}],
                    "named_inputs": {"a1": "kept", "gone": "dropped"}, "disabled_node_ids": ["a2", "a3", "gone"],
                    "chosen_disabled_node_ids": ["a2", "gone"]},
                "turns": [], "cards": [], "timeline": [], "assets": [], "created_at_utc_ms": at, "updated_at_utc_ms": at,
            }))
            .unwrap()
        };
        let prior = [
            session("ses_old", "flw_t", 1, json!(["f_old"])),
            session("ses_new", "flw_t", 5, json!(["f_a", "f_gone"])),
            session("ses_other", "flw_x", 9, json!(["f_x"])),
        ];
        let (pid, fid) = (ProjectId::new("prj_1"), FlowId::new("flw_t"));
        let nodes: BTreeSet<NodeId> = ["a1", "a2", "a3"].into_iter().map(NodeId::new).collect();
        let defaults =
            compute_launch_defaults(&prior, Some(&pid), &fid, &["f_a".to_owned()], &nodes);
        assert_eq!(defaults.selected_folder_ids, Some(vec!["f_a".to_owned()]));
        let kept = |o: &Option<Vec<SessionNodeOverride>>| {
            o.iter()
                .flatten()
                .map(|o| o.node_id.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(kept(&defaults.node_overrides), ["a1"]);
        // A re-enable is not carried over: a1 keeps only its model, a2 (re-enable only) is dropped.
        let a1_enabled = defaults
            .node_overrides
            .iter()
            .flatten()
            .find(|o| o.node_id.as_str() == "a1")
            .map(|o| o.changes.enabled);
        assert_eq!(a1_enabled, Some(None));
        let inputs: Vec<_> = defaults
            .named_inputs
            .iter()
            .flatten()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(inputs, ["a1"]);
        assert_eq!(defaults.disabled_node_ids, Some(vec![NodeId::new("a2")]));
        assert_eq!(
            (defaults.cards_by, defaults.yolo_enabled),
            (Some(CardsBy::User), true)
        );
        let fresh =
            compute_launch_defaults(&prior, Some(&pid), &FlowId::new("flw_none"), &[], &nodes);
        assert_eq!(
            (fresh.selected_folder_ids, fresh.yolo_enabled),
            (None, false)
        );
    }

    type Case<'a> = (
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
        bool,
        &'a [LimitHold],
        &'a LocalServerProbe,
        Option<&'a str>,
        bool,
    );

    #[test]
    fn preflight_reports_disabled_nodes_missing_clis_held_limits_and_shell() {
        let local = format!("{LOCAL_MODEL_PREFIX}m");
        let agents: BTreeMap<AgentId, AgentProfile> = [
            profile("agt_a", "h2", "m", false),
            profile("agt_b", "h1", &local, true),
        ]
        .into_iter()
        .map(|p| (p.id.clone(), p))
        .collect();
        let harnesses: BTreeMap<HarnessId, HarnessDescriptor> =
            [harness("h1", &local), harness("h2", "m")]
                .into_iter()
                .map(|h| (h.harness_id.clone(), h))
                .collect();
        let graph = default_flow_engine()
            .compile_config_to_graph(&flow())
            .unwrap();
        let hold = LimitHold {
            harness_id: HarnessId::new("h1"),
            why: LimitWhy::Quota,
            reset_at_utc_ms: None,
            next_try_at_utc_ms: 200,
            tries: 0,
            updated_at_utc_ms: 0,
        };
        let reachable = LocalServerProbe::Reachable {
            chat_models: vec!["m".to_owned()],
            embedding_models: vec![],
        };
        let unreachable = LocalServerProbe::Unreachable {
            message: "down".to_owned(),
        };
        let all = ["h1", "h2"];
        // (installed, disabled, skipped, yolo, holds, probe, expected check, can_launch)
        let cases: [Case<'_>; 7] = [
            (&all, &[], &[], false, &[], &reachable, None, true),
            (
                &["h1"],
                &[],
                &[],
                false,
                &[],
                &reachable,
                Some("harness_not_installed:a1"),
                false,
            ),
            (&["h1"], &[], &["s1"], false, &[], &reachable, None, true),
            (
                &all,
                &["a2"],
                &[],
                false,
                &[],
                &reachable,
                Some("node_turned_off:a2"),
                false,
            ),
            (
                &all,
                &[],
                &[],
                false,
                std::slice::from_ref(&hold),
                &reachable,
                Some("limit_held:a3"),
                true,
            ),
            (
                &all,
                &[],
                &[],
                true,
                &[],
                &reachable,
                Some("shell_unattended:a3"),
                true,
            ),
            (
                &all,
                &[],
                &[],
                false,
                &[],
                &unreachable,
                Some("local_model_unavailable:a3"),
                true,
            ),
        ];
        for (installed, disabled, skipped, yolo, holds, probe, expected, can_launch) in cases {
            let installed: BTreeSet<HarnessId> =
                installed.iter().map(|h| HarnessId::new(*h)).collect();
            let disabled: BTreeSet<NodeId> = disabled.iter().map(|n| NodeId::from(*n)).collect();
            let skipped: Vec<StepId> = skipped.iter().map(|s| StepId::from(*s)).collect();
            let ctx = ValidationContext {
                agents: &agents,
                harnesses: &harnesses,
                installed_harnesses: &installed,
                disabled_nodes: &disabled,
            };
            let facts = PreflightFacts {
                graph: &graph,
                validation: &ctx,
                skipped_step_ids: &skipped,
                yolo_enabled: yolo,
                limit_holds: holds,
                local_server: probe,
                now_utc_ms: 100,
                repeat: None,
                off_by_design: &BTreeSet::new(),
            };
            let report = evaluate_session_preflight(&facts);
            assert_eq!(
                report.can_launch, can_launch,
                "{expected:?}: {:?}",
                report.checks
            );
            match expected {
                Some(id) => {
                    let found = report.checks.iter().find(|c| c.id == id).expect(id);
                    let fails = id.starts_with("harness_not_installed");
                    assert_eq!(
                        found.status == FolderPreflightStatus::Fail,
                        fails,
                        "{found:?}"
                    );
                }
                None => assert!(report.checks.is_empty(), "{:?}", report.checks),
            }
            assert_eq!(report.skipped_step_ids, skipped);
        }
    }

    #[test]
    fn preflight_of_a_repeating_session_names_its_rounds_and_every_agent_not_on_the_local_server() {
        let local = format!("{LOCAL_MODEL_PREFIX}m");
        let harnesses: BTreeMap<HarnessId, HarnessDescriptor> =
            [harness("h1", &local), harness("h2", "m")]
                .into_iter()
                .map(|h| (h.harness_id.clone(), h))
                .collect();
        let installed: BTreeSet<HarnessId> = ["h1", "h2"].into_iter().map(HarnessId::new).collect();
        let none = BTreeSet::new();
        let mode = |m: Value| serde_json::from_value::<FlowRepeat>(json!({ "mode": m })).ok();
        let program = json!({"runtime_kind": "custom_program", "source_path": "p.py",
            "approved_hash": null, "recognized_framework": null, "enabled": true});
        let up_to = "This session runs up to";
        // (repeat, agt_b is a program, model changes, expected warning); a2 and a3 run agt_b,
        // which is on the local server unless it is a program.
        type RepeatCase<'a> = (
            Option<FlowRepeat>,
            bool,
            &'a [(&'a str, &'a str)],
            Option<String>,
        );
        let cases: [RepeatCase<'_>; 6] = [
            (None, false, &[], None),
            (mode(json!({"kind": "once"})), false, &[], None),
            (
                mode(json!({"kind": "rounds", "count": 5})),
                false,
                &[],
                Some(format!("{up_to} 5 rounds. Each round runs a1 (h2).")),
            ),
            (
                mode(json!({"kind": "until_stopped", "max_rounds": 40})),
                false,
                &[("a3", "m")],
                Some(format!(
                    "{up_to} 40 rounds. Each round runs a1 (h2), a3 (h1)."
                )),
            ),
            (
                mode(json!({"kind": "rounds", "count": 3})),
                false,
                &[("a1", &local)],
                Some(format!("{up_to} 3 rounds, all on your local model server.")),
            ),
            (
                mode(json!({"kind": "rounds", "count": 2})),
                true,
                &[],
                Some(format!(
                    "{up_to} 2 rounds. Each round runs a1 (h2), a2, a3."
                )),
            ),
        ];
        for (repeat, is_program, models, expected) in cases {
            let mut b = profile("agt_b", "h1", &local, false);
            if is_program {
                b.runtime = serde_json::from_value(program.clone()).unwrap();
            }
            let agents: BTreeMap<AgentId, AgentProfile> = [profile("agt_a", "h2", "m", false), b]
                .into_iter()
                .map(|p| (p.id.clone(), p))
                .collect();
            let mut graph = default_flow_engine()
                .compile_config_to_graph(&flow())
                .unwrap();
            for (node, model) in models {
                let node = graph.nodes.iter_mut().find(|n| n.id.as_str() == *node);
                let meta = node.unwrap().ui_meta.get_or_insert_with(Default::default);
                meta.override_patch = Some(AgentOverride {
                    model: Some((*model).to_owned()),
                    ..AgentOverride::default()
                });
            }
            let ctx = ValidationContext {
                agents: &agents,
                harnesses: &harnesses,
                installed_harnesses: &installed,
                disabled_nodes: &none,
            };
            let report = |repeat: Option<&FlowRepeat>| {
                evaluate_session_preflight(&PreflightFacts {
                    graph: &graph,
                    validation: &ctx,
                    skipped_step_ids: &[],
                    yolo_enabled: false,
                    limit_holds: &[],
                    local_server: &LocalServerProbe::NotConfigured,
                    now_utc_ms: 0,
                    repeat,
                    off_by_design: &BTreeSet::new(),
                })
            };
            let (got, once) = (report(repeat.as_ref()), report(None));
            let warnings: Vec<_> = got
                .checks
                .iter()
                .filter(|c| c.id == "repeat_rounds")
                .collect();
            let summaries: Vec<_> = warnings.iter().map(|c| c.summary.clone()).collect();
            assert_eq!(summaries, Vec::from_iter(expected), "{repeat:?}");
            for w in warnings {
                assert_eq!(w.status, FolderPreflightStatus::Warn);
                let text = format!("{} {:?}", w.summary, w.remediation).to_lowercase();
                assert!(!text.contains("paid"), "{text}");
            }
            assert_eq!(got.can_launch, once.can_launch, "{repeat:?}");
        }
    }

    #[test]
    fn preflight_forwards_active_vision_warnings_and_honours_model_overrides() {
        let mut asset_flow = flow();
        asset_flow.turns[0].output_kind = Some(flow_contracts::OutputKind::Asset);
        asset_flow.agents[0].output_kind = Some(flow_contracts::OutputKind::Asset);
        let h1: HarnessDescriptor = serde_json::from_value(json!({
            "harness_id": "h1", "harness_class": "X", "display_name": "h1", "binary_name": "h1",
            "capabilities": {}, "commands": [],
            "models": [
                {"id": "blind-m", "label": "blind-m", "efforts": [], "supports_vision": false},
                {"id": "vision-m", "label": "vision-m", "efforts": [], "supports_vision": true},
                {"id": "unset-m", "label": "unset-m", "efforts": []}
            ]
        }))
        .unwrap();
        let harnesses = BTreeMap::from([(h1.harness_id.clone(), h1)]);
        let installed = BTreeSet::from([HarnessId::new("h1")]);
        type Row<'a> = (
            &'a str,
            Option<&'a str>,
            &'a [&'a str],
            &'a [&'a str],
            Option<&'a str>,
        );
        let cases: [Row<'_>; 6] = [
            ("blind-m", None, &[], &[], Some("blind-m")),
            ("vision-m", Some("blind-m"), &[], &[], Some("blind-m")),
            ("blind-m", Some("vision-m"), &[], &[], None),
            ("blind-m", Some("unset-m"), &[], &[], None),
            ("blind-m", None, &["s2"], &[], None),
            ("blind-m", None, &[], &["a2"], None),
        ];
        for (base_m, ov_m, skipped, disabled, expected_m) in cases {
            let agents: BTreeMap<_, _> = [
                profile("agt_a", "h1", "vision-m", false),
                profile("agt_b", "h1", base_m, false),
            ]
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();
            let mut graph = default_flow_engine()
                .compile_config_to_graph(&asset_flow)
                .unwrap();
            if let Some(m) = ov_m {
                let node = graph
                    .nodes
                    .iter_mut()
                    .find(|n| n.id.as_str() == "a2")
                    .unwrap();
                node.ui_meta
                    .get_or_insert_with(Default::default)
                    .override_patch = Some(AgentOverride {
                    model: Some(m.to_owned()),
                    ..AgentOverride::default()
                });
            }
            let disabled_set: BTreeSet<_> = disabled.iter().map(|n| NodeId::from(*n)).collect();
            let skipped_vec: Vec<_> = skipped.iter().map(|s| StepId::from(*s)).collect();
            let ctx = ValidationContext {
                agents: &agents,
                harnesses: &harnesses,
                installed_harnesses: &installed,
                disabled_nodes: &disabled_set,
            };
            let report = evaluate_session_preflight(&PreflightFacts {
                graph: &graph,
                validation: &ctx,
                skipped_step_ids: &skipped_vec,
                yolo_enabled: false,
                limit_holds: &[],
                local_server: &LocalServerProbe::NotConfigured,
                now_utc_ms: 0,
                repeat: None,
                off_by_design: &BTreeSet::new(),
            });
            let warns: Vec<_> = report
                .checks
                .iter()
                .filter(|c| c.id.starts_with(REVIEWER_MODEL_LACKS_VISION_CODE))
                .collect();
            match expected_m {
                Some(m) => assert!(
                    report.can_launch
                        && warns.len() == 1
                        && warns[0].id == "reviewer_model_lacks_vision:a2"
                        && warns[0].status == FolderPreflightStatus::Warn
                        && warns[0].summary.contains(m)
                        && warns[0].remediation.is_some(),
                    "{warns:?}"
                ),
                None => assert!(warns.is_empty(), "{warns:?}"),
            }
        }
    }
}

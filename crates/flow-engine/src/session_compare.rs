//! Two sessions of one flow side by side (FTR-COMPARE): the settings that were not the same
//! first, then the flow's turns matched by step and round, with their time, tokens, verdicts
//! and outputs. Pure: it reads the two sessions and nothing else.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentSettingsSnapshot, BoardColumn, CommitAuthorMode,
    CompareSessionSide, CompareTurnSide, ComparedTurn, DeliveryPolicy, FlowNode, HarnessDescriptor,
    HarnessId, NodeId, NodeKind, OutputKind, OverrideLayer, ProjectFlowBinding, Session,
    SessionCompareResponse, SessionLaunchSnapshot, SessionSettingsSnapshot, SessionTurn,
    SettingDifference,
};

use crate::agent_binding::resolve_agent;
use crate::overrides::{ProjectAgentChanges, RunAgentChanges};

/// Why two sessions cannot be compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareRefusal {
    /// A session ran no flow.
    NoFlow,
    /// The sessions ran different flows.
    DifferentFlows,
}

impl CompareRefusal {
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::NoFlow => "Only sessions that ran a flow can be compared.",
            Self::DifferentFlows => "Only two sessions of the same flow can be compared.",
        }
    }
}

fn side(session: &Session) -> CompareSessionSide {
    CompareSessionSide {
        session_id: session.id.clone(),
        title: session.title.clone(),
        status: session.status,
        created_at_utc_ms: session.created_at_utc_ms,
        duration_ms: session.turns.iter().map(|t| t.duration_ms).sum(),
        tokens: session
            .turns
            .iter()
            .map(|t| t.tokens.input_tokens + t.tokens.output_tokens)
            .sum(),
        turns: u32::try_from(session.turns.len()).unwrap_or(u32::MAX),
        cards_done: u32::try_from(
            session
                .cards
                .iter()
                .filter(|c| c.column == BoardColumn::Done)
                .count(),
        )
        .unwrap_or(u32::MAX),
    }
}

fn turn_side(turn: &SessionTurn) -> CompareTurnSide {
    let (verdicts, others): (Vec<_>, Vec<_>) = turn
        .outputs
        .iter()
        .partition(|o| o.kind == OutputKind::Verdict);
    CompareTurnSide {
        turn_id: turn.id.clone(),
        title: turn.title.clone(),
        status: turn.status,
        duration_ms: turn.duration_ms,
        tokens: turn.tokens.input_tokens + turn.tokens.output_tokens,
        verdicts: verdicts.iter().map(|o| o.summary.clone()).collect(),
        outputs: others
            .iter()
            .map(|o| format!("{}: {}", o.label, o.summary))
            .collect(),
    }
}

/// What each agent setting is called, and how to read it from a snapshot.
type Field = (
    &'static str,
    &'static str,
    fn(&AgentSettingsSnapshot) -> Option<&str>,
);
const AGENT_FIELDS: [Field; 5] = [
    ("agent", "Agent", |a| {
        a.agent_id.as_ref().map(AgentId::as_str)
    }),
    ("harness", "CLI", |a| a.harness.as_deref()),
    ("model", "Model", |a| a.model.as_deref()),
    ("effort", "Effort", |a| a.effort.as_deref()),
    ("prompt", "Instructions", |a| a.prompt.as_deref()),
];

fn flow_label(name: &str) -> String {
    let mut words = name.replace('_', " ");
    if let Some(first) = words.get(0..1) {
        let upper = first.to_uppercase();
        words.replace_range(0..1, &upper);
    }
    words
}

/// The settings that were not the same: agents in the left session's order (then the right's
/// new ones), each agent's fields in a fixed order, then the flow's settings by name.
#[must_use]
pub fn setting_differences(
    left: &SessionSettingsSnapshot,
    right: &SessionSettingsSnapshot,
) -> Vec<SettingDifference> {
    let mut out = Vec::new();
    let mut nodes: Vec<&NodeId> = left.agents.iter().map(|a| &a.node_id).collect();
    for a in &right.agents {
        if !nodes.contains(&&a.node_id) {
            nodes.push(&a.node_id);
        }
    }
    for node in nodes {
        let l = left.agents.iter().find(|a| &a.node_id == node);
        let r = right.agents.iter().find(|a| &a.node_id == node);
        let label = l.or(r).map_or(node.as_str(), |a| a.label.as_str());
        if l.is_none() || r.is_none() {
            // An agent in one session only shows once, by its name.
            out.push(SettingDifference {
                key: format!("agent.{node}.agent"),
                label: format!("{label} · Agent"),
                left: l.map(|a| a.label.clone()),
                right: r.map(|a| a.label.clone()),
            });
            continue;
        }
        for (field, words, read) in AGENT_FIELDS {
            let (lv, rv) = (l.and_then(read), r.and_then(read));
            if lv != rv {
                out.push(SettingDifference {
                    key: format!("agent.{node}.{field}"),
                    label: format!("{label} · {words}"),
                    left: lv.map(str::to_owned),
                    right: rv.map(str::to_owned),
                });
            }
        }
    }
    let names: BTreeSet<&String> = left
        .flow_settings
        .keys()
        .chain(right.flow_settings.keys())
        .collect();
    for name in names {
        let (lv, rv) = (left.flow_settings.get(name), right.flow_settings.get(name));
        if lv != rv {
            out.push(SettingDifference {
                key: format!("flow.{name}"),
                label: flow_label(name),
                left: lv.cloned(),
                right: rv.cloned(),
            });
        }
    }
    out
}

/// A turn's place in its flow: its step (or its title), its round, and which repeat of that
/// pair it is in its session.
fn turn_keys(session: &Session) -> Vec<((&str, u32, usize), &SessionTurn)> {
    let mut turns: Vec<&SessionTurn> = session.turns.iter().collect();
    turns.sort_by_key(|t| (t.round, t.order_index));
    let mut seen: BTreeMap<(&str, u32), usize> = BTreeMap::new();
    turns
        .into_iter()
        .map(|t| {
            let key = t
                .step_id
                .as_ref()
                .map_or(t.title.as_str(), flow_contracts::StepId::as_str);
            let n = seen.entry((key, t.round)).or_default();
            let at = *n;
            *n += 1;
            ((key, t.round, at), t)
        })
        .collect()
}

fn differs(left: Option<&CompareTurnSide>, right: Option<&CompareTurnSide>) -> bool {
    match (left, right) {
        (Some(l), Some(r)) => {
            l.status != r.status || l.verdicts != r.verdicts || l.outputs != r.outputs
        }
        (Some(_) | None, None) | (None, Some(_)) => true,
    }
}

/// The turns side by side: the left session's order, a turn only the right session ran placed
/// after the right turn before it.
#[must_use]
pub fn align_turns(left: &Session, right: &Session) -> Vec<ComparedTurn> {
    type Key<'a> = (&'a str, u32, usize);
    let mut rows: Vec<(Key<'_>, Option<CompareTurnSide>, Option<CompareTurnSide>)> =
        turn_keys(left)
            .into_iter()
            .map(|(k, t)| (k, Some(turn_side(t)), None))
            .collect();
    let mut after: Option<usize> = None;
    for (key, turn) in turn_keys(right) {
        if let Some(i) = rows.iter().position(|(k, _, _)| *k == key) {
            if let Some(row) = rows.get_mut(i) {
                row.2 = Some(turn_side(turn));
            }
            after = Some(i);
        } else {
            let at = after.map_or(0, |i| i + 1).min(rows.len());
            rows.insert(at, (key, None, Some(turn_side(turn))));
            after = Some(at);
        }
    }
    rows.into_iter()
        .map(|((key, round, _), l, r)| ComparedTurn {
            differs: differs(l.as_ref(), r.as_ref()),
            key: key.to_owned(),
            round,
            left: l,
            right: r,
        })
        .collect()
}

/// What `session` runs with: its launch snapshot, with the number of cards at once the person
/// chose since (`Session::max_parallel_cards`) over the launch default.
fn settings_in_force(session: &Session) -> Option<SessionSettingsSnapshot> {
    let mut snapshot = session.settings_snapshot.clone()?;
    if let Some(chosen) = session.max_parallel_cards {
        (snapshot.flow_settings).insert("cards_at_once".to_owned(), chosen.to_string());
    }
    Some(snapshot)
}

/// Two sessions of the same flow compared; sessions of different flows, or without one, are
/// refused.
///
/// # Errors
/// [`CompareRefusal`] when a session ran no flow or the two ran different flows.
pub fn compare_sessions(
    left: &Session,
    right: &Session,
) -> Result<SessionCompareResponse, CompareRefusal> {
    let (Some(flow), Some(other)) = (&left.flow_id, &right.flow_id) else {
        return Err(CompareRefusal::NoFlow);
    };
    if flow != other {
        return Err(CompareRefusal::DifferentFlows);
    }
    let (setting_differences, settings_unknown) =
        match (settings_in_force(left), settings_in_force(right)) {
            (Some(l), Some(r)) => (setting_differences(&l, &r), false),
            (Some(_) | None, None) | (None, Some(_)) => (Vec::new(), true),
        };
    Ok(SessionCompareResponse {
        flow_id: flow.clone(),
        left: side(left),
        right: side(right),
        setting_differences,
        turns: align_turns(left, right),
        settings_unknown,
    })
}

/// What the session's launch set besides its launch snapshot: the values a session runs with
/// that the flow file does not decide, and the project's slot assignments, which swap a node's
/// agent when a run starts.
pub struct LaunchChoices<'a> {
    pub delivery: &'a DeliveryPolicy,
    pub commit_author: &'a CommitAuthorMode,
    pub bindings: &'a [ProjectFlowBinding],
    /// What the project changes in its agents (`settings.json`), as a run of the session reads it.
    pub project: ProjectAgentChanges<'a>,
    /// The CLIs' descriptors, which a run resolves each agent's CLI, model and effort with.
    pub harnesses: &'a BTreeMap<HarnessId, HarnessDescriptor>,
}

fn value_text<T: serde::Serialize>(value: &T) -> Option<String> {
    serde_json::to_string(value).ok()
}

/// What a session's turns run with, resolved by the run path's own steps, called rather than
/// copied: the graph the session runs (its nodes turned off and back on), the session's changes
/// over each node's overrides as the turn slice lays them, the project's slot assignments as a
/// run applies them, then [`resolve_agent`] with the layers a run takes
/// ([`RunAgentChanges::layers`]: the node's, the project's, the session's). The flow's settings
/// are the ones the session driver plans with, and delivery and commit author the session's own.
#[must_use]
pub fn settings_snapshot(
    launch: &SessionLaunchSnapshot,
    agents: &[AgentProfile],
    choices: &LaunchChoices<'_>,
) -> Option<SessionSettingsSnapshot> {
    // The run's own map: a later profile of one id (the project's) wins over an earlier one.
    let by_id: BTreeMap<&AgentId, &AgentProfile> = agents.iter().map(|a| (&a.id, a)).collect();
    // A graph the run path could not build names no settings: the snapshot is left out, so a
    // comparison says the settings are not known rather than that none differ.
    let mut graph = crate::session_engine::run_graph::session_run_graph(launch).ok()?;
    let changes = launch.node_overrides.as_deref().unwrap_or_default();
    crate::session_engine::slice_compiler::apply_session_overrides(&mut graph.nodes, changes)
        .ok()?;
    crate::project_rules::apply_slot_assignments(&mut graph, choices.bindings);
    // The session's own changes by node, as the session driver hands them to each run.
    let session_changes: BTreeMap<NodeId, AgentOverride> = changes
        .iter()
        .map(|ov| (ov.node_id.clone(), ov.changes.clone()))
        .collect();
    let run_changes = RunAgentChanges {
        project: choices.project,
        session: Some(&session_changes),
    };
    let mut snapshot_agents = Vec::new();
    for node in &graph.nodes {
        let NodeKind::Agent {
            agent_id,
            overrides,
            ..
        } = &node.kind
        else {
            continue;
        };
        let profile = agent_id.as_ref().and_then(|id| by_id.get(id).copied());
        let layers = run_changes.layers(&node.id, agent_id.as_ref(), overrides.as_ref());
        snapshot_agents.push(agent_settings(
            node,
            agent_id.as_ref(),
            &layers,
            (profile, choices.harnesses),
        ));
    }
    let flow = &launch.flow;
    let (repeat, max_rounds) = crate::session_engine::rounds::planned_rounds(
        flow,
        launch.max_rounds,
        launch.repeat.as_ref(),
    );
    let mut flow_settings = BTreeMap::new();
    let mut put = |name: &str, value: Option<String>| {
        if let Some(v) = value {
            flow_settings.insert(name.to_owned(), v);
        }
    };
    put(
        "flow_version",
        flow.definition_version.map(|v| format!("v{v}")),
    );
    put("max_rounds", Some(max_rounds.to_string()));
    put("repeat", repeat.and_then(value_text));
    put("cards_by", launch.cards_by.as_ref().and_then(value_text));
    put(
        "cards_at_once",
        launch.default_max_parallel_cards.map(|n| n.to_string()),
    );
    put(
        "yolo",
        launch
            .resolved_yolo
            .as_ref()
            .or(launch.yolo.as_ref())
            .and_then(value_text),
    );
    put("delivery", value_text(choices.delivery));
    put("commit_author", value_text(choices.commit_author));
    Some(SessionSettingsSnapshot {
        agents: snapshot_agents,
        flow_settings,
        taken_at_utc_ms: launch.launched_at_utc_ms,
    })
}

/// One agent node of the graph a session runs, resolved as its run resolves it.
fn agent_settings(
    node: &FlowNode,
    agent_id: Option<&AgentId>,
    layers: &[(OverrideLayer, &AgentOverride)],
    (profile, harnesses): (
        Option<&AgentProfile>,
        &BTreeMap<HarnessId, HarnessDescriptor>,
    ),
) -> AgentSettingsSnapshot {
    let label = if node.label.trim().is_empty() {
        profile.map_or_else(|| node.id.as_str().to_owned(), |p| p.name.clone())
    } else {
        node.label.clone()
    };
    let Some(profile) = profile else {
        return AgentSettingsSnapshot {
            node_id: node.id.clone(),
            label,
            agent_id: agent_id.cloned(),
            harness: None,
            model: None,
            effort: None,
            prompt: None,
        };
    };
    let resolved = resolve_agent(profile, layers, harnesses);
    let prompt = [resolved.system_prompt.trim(), resolved.main_prompt.trim()]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    AgentSettingsSnapshot {
        node_id: node.id.clone(),
        label,
        agent_id: Some(profile.id.clone()),
        harness: (!resolved.harness_id.as_str().is_empty())
            .then(|| resolved.harness_id.as_str().to_owned()),
        model: resolved.model,
        effort: resolved.effort.map(|e| e.as_str().to_owned()),
        prompt: (!prompt.is_empty()).then_some(prompt),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{NodeId, TurnStatus};
    use serde_json::{Value, json};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn session(
        id: &str,
        flow: Option<&str>,
        turns: Vec<Value>,
        snapshot: Option<&SessionSettingsSnapshot>,
    ) -> TestResult<Session> {
        Ok(serde_json::from_value(json!({
            "id": id, "flow_id": flow, "project_name": "P", "title": id, "brief": "", "status": "Completed",
            "yolo_enabled": false, "delivered_round": 0, "current_round": 1, "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName", "turns": turns, "cards": [], "timeline": [], "assets": [],
            "settings_snapshot": snapshot, "created_at_utc_ms": 0, "updated_at_utc_ms": 0,
        }))?)
    }

    fn turn(
        id: &str,
        step: &str,
        round: u32,
        order: u32,
        tokens: u64,
        verdict: Option<&str>,
    ) -> Value {
        let outputs: Vec<Value> = verdict
            .map(|v| json!({ "id": format!("out_{id}"), "label": "QA", "kind": "Verdict", "summary": v, "created_at_utc_ms": 0 }))
            .into_iter()
            .collect();
        json!({ "id": id, "session_id": "ses_x", "order_index": order, "round": round, "title": step, "requires": "",
            "output_spec": { "requirement": "Optional", "expected_kind": null, "description": "" }, "human_gate": false,
            "status": "Done", "duration_ms": 1000, "tokens": { "input_tokens": tokens, "output_tokens": 0 },
            "agents": [], "outputs": outputs, "conversation": [], "activity": [], "step_id": step })
    }

    fn agent(node: &str, model: &str, prompt: &str) -> AgentSettingsSnapshot {
        AgentSettingsSnapshot {
            node_id: NodeId::new(node),
            label: node.to_owned(),
            agent_id: None,
            harness: Some("claude".to_owned()),
            model: Some(model.to_owned()),
            effort: Some("high".to_owned()),
            prompt: Some(prompt.to_owned()),
        }
    }

    fn snapshot(agents: Vec<AgentSettingsSnapshot>, rounds: &str) -> SessionSettingsSnapshot {
        SessionSettingsSnapshot {
            agents,
            flow_settings: BTreeMap::from([
                ("max_rounds".to_owned(), rounds.to_owned()),
                ("cards_by".to_owned(), "planner".to_owned()),
            ]),
            taken_at_utc_ms: 0,
        }
    }

    #[test]
    fn sessions_of_different_flows_are_refused() -> TestResult {
        let a = session("ses_a", Some("flw_1"), vec![], None)?;
        let b = session("ses_b", Some("flw_2"), vec![], None)?;
        let c = session("ses_c", None, vec![], None)?;
        assert_eq!(
            compare_sessions(&a, &b),
            Err(CompareRefusal::DifferentFlows)
        );
        assert_eq!(compare_sessions(&a, &c), Err(CompareRefusal::NoFlow));
        let same = compare_sessions(&a, &a).map(|r| r.settings_unknown);
        assert_eq!(
            same,
            Ok(true),
            "no snapshot: settings unknown, not 'all the same'"
        );
        Ok(())
    }

    #[test]
    fn only_settings_that_differ_are_listed() -> TestResult {
        let l = snapshot(
            vec![
                agent("dev", "opus", "Build it"),
                agent("qa", "sonnet", "Check it"),
            ],
            "3",
        );
        let r = snapshot(
            vec![
                agent("dev", "opus", "Build it well"),
                agent("qa", "haiku", "Check it"),
            ],
            "3",
        );
        let diffs = setting_differences(&l, &r);
        let keys: Vec<&str> = diffs.iter().map(|d| d.key.as_str()).collect();
        assert_eq!(
            keys,
            ["agent.dev.prompt", "agent.qa.model"],
            "unchanged harness, effort, rounds and cards are left out"
        );
        let qa = diffs.get(1).ok_or("no qa diff")?;
        assert_eq!(qa.label, "qa · Model");
        assert_eq!(
            (qa.left.as_deref(), qa.right.as_deref()),
            (Some("sonnet"), Some("haiku"))
        );

        let fewer = snapshot(vec![agent("dev", "opus", "Build it")], "5");
        let keys: Vec<String> = setting_differences(&l, &fewer)
            .into_iter()
            .map(|d| d.key)
            .collect();
        assert_eq!(
            keys,
            ["agent.qa.agent", "flow.max_rounds"],
            "an agent on one side shows once"
        );

        let left = session("ses_a", Some("flw_1"), vec![], Some(&l))?;
        let right = session("ses_b", Some("flw_1"), vec![], Some(&r))?;
        let cmp = compare_sessions(&left, &right).map_err(CompareRefusal::message)?;
        assert!(!cmp.settings_unknown);
        assert_eq!(cmp.setting_differences, diffs);

        // The number of cards at once a person chose since the launch is the one compared.
        let mut chosen = session("ses_c", Some("flw_1"), vec![], Some(&l))?;
        chosen.max_parallel_cards = std::num::NonZeroU32::new(5);
        let cmp = compare_sessions(&left, &chosen).map_err(CompareRefusal::message)?;
        let cards: Vec<(&str, Option<&str>, Option<&str>)> = (cmp.setting_differences.iter())
            .map(|d| (d.key.as_str(), d.left.as_deref(), d.right.as_deref()))
            .collect();
        assert_eq!(cards, [("flow.cards_at_once", None, Some("5"))]);
        Ok(())
    }

    #[test]
    fn turns_align_by_step_and_round_with_their_verdicts() -> TestResult {
        let left = session(
            "ses_a",
            Some("flw_1"),
            vec![
                turn("t1", "build", 1, 0, 100, None),
                turn("t2", "qa", 1, 1, 10, Some("fail")),
                turn("t3", "build", 2, 0, 50, None),
            ],
            None,
        )?;
        let right = session(
            "ses_b",
            Some("flw_1"),
            vec![
                turn("u1", "build", 1, 0, 80, None),
                turn("u0", "plan", 1, 1, 5, None),
                turn("u2", "qa", 1, 2, 12, Some("pass")),
            ],
            None,
        )?;
        let r = compare_sessions(&left, &right).map_err(CompareRefusal::message)?;
        let rows: Vec<(&str, u32, bool, bool, bool)> = r
            .turns
            .iter()
            .map(|t| {
                (
                    t.key.as_str(),
                    t.round,
                    t.left.is_some(),
                    t.right.is_some(),
                    t.differs,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("build", 1, true, true, false),
                ("plan", 1, false, true, true),
                ("qa", 1, true, true, true),
                ("build", 2, true, false, true),
            ]
        );
        let qa = r
            .turns
            .get(2)
            .and_then(|t| t.left.as_ref().zip(t.right.as_ref()))
            .ok_or("qa row")?;
        assert_eq!(
            (qa.0.verdicts.as_slice(), qa.1.verdicts.as_slice()),
            (
                ["fail".to_owned()].as_slice(),
                ["pass".to_owned()].as_slice()
            )
        );
        assert_eq!(
            (r.left.tokens, r.right.tokens, r.left.duration_ms),
            (160, 97, 3000)
        );
        assert_eq!(
            r.turns
                .first()
                .and_then(|t| t.left.as_ref())
                .map(|t| t.status),
            Some(TurnStatus::Done)
        );
        Ok(())
    }
}

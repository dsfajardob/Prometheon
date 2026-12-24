//! Improvement proposals (FTR-COACH, part of the optional `prompt-lab` plugin).
//!
//! A review is exactly one read-only run of a configured agent over the record of a finished
//! session (the coach) or over the results of an experiment (the improver). It starts only when
//! the user confirms a [`LabReviewPreflight`] that states its one run; no agent, plugin, timer or
//! session hook starts one (D-088). What the agent proposes is stored as pending [`Proposal`]s
//! and changes nothing: only the user's acceptance writes a definition file, as a version of the
//! definition history (FTR-VERSIONS, D-087, [`crate::VersionOrigin::AcceptedProposal`]), and an
//! undo is one more version of that same history.
//!
//! Hard constraint 8: reviews and proposals live in the Prompt Lab's own SQLite file in
//! `<workspace>/.prometheon/plugins/<plugin id>/` ([`crate::WorkspacePaths::plugin_data_dir`]),
//! never in a table of the workspace store and never in the app's data folder. The only trace in
//! a session's log is [`crate::session_runtime::SessionEvent::ProposalMade`] and
//! [`crate::session_runtime::SessionEvent::ProposalSettled`].
//!
//! No agent, role, flow or model is named in code (HC1): the coach is the agent the plugin
//! setting [`LAB_SETTING_COACH_AGENT_ID`] names for the project, the improver is the agent a
//! review request names.
//!
//! Routes, all behind the module gate (`/api/modules/prompt_lab/…?project_id=`):
//! - `POST /reviews` with a [`LabReviewRequest`]: 200 and a [`LabReviewPreflight`] without a
//!   confirmed hash (nothing starts), 202 and the started [`LabReview`] with the current one.
//! - `GET /proposals` (optionally `?session_id=` or `?experiment_id=`): a
//!   [`LabProposalsResponse`]. A read: it starts nothing and writes nothing.
//! - `POST /proposals/{id}/accept` with a [`ProposalAcceptRequest`], `POST /proposals/{id}/refuse`
//!   and `POST /proposals/{id}/undo`: the settled [`Proposal`].
//!
//! These are wire types and one settings reader: no I/O and no SQL.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, Blake3Hash, FlowId, HarnessId, LabExperimentId, LabProposalId, NodeId, RunId,
    SessionId, TokenUsage, impl_branded_id,
};

/// Key of the `prompt-lab` plugin setting (scopes app and project) that names the agent
/// reviewing a finished session. Empty or missing: no coach is set, and a session review is
/// refused until the user chooses one.
pub const LAB_SETTING_COACH_AGENT_ID: &str = "coach_agent_id";
/// Key of the `prompt-lab` plugin setting (scopes app and project) holding a [`CoachTrigger`].
pub const LAB_SETTING_COACH_TRIGGER: &str = "coach_trigger";

/// One review: one read-only run of one agent.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LabReviewId(pub String);
impl_branded_id!(LabReviewId);

/// When a session review is offered. Neither value starts a run: a review always waits for the
/// user's click on its stated run count (D-088).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CoachTrigger {
    /// Only where the user asks for one.
    #[default]
    Manual,
    /// A finished session shows the offer of a review first. It still starts only on the click.
    OfferAfterSession,
}

/// The coach settings in force for one project: the plugin's settings with every layer applied
/// ([`crate::EffectivePlugin::settings`]). They stay plugin settings (a project's change is in
/// `ProjectSettingsFile::plugins`); the project settings file has no field of its own for them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabCoachSettings {
    /// `None` until the user chooses a coach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coach_agent_id: Option<AgentId>,
    pub trigger: CoachTrigger,
}

impl LabCoachSettings {
    /// Reads the two coach keys of the plugin's effective settings. A missing or empty agent id
    /// is no coach; a missing or unknown trigger is [`CoachTrigger::Manual`].
    #[must_use]
    pub fn from_plugin_settings(settings: &BTreeMap<String, serde_json::Value>) -> Self {
        let coach = settings
            .get(LAB_SETTING_COACH_AGENT_ID)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let trigger = settings
            .get(LAB_SETTING_COACH_TRIGGER)
            .and_then(|v| serde_json::from_value(v.clone()).ok());
        Self {
            coach_agent_id: coach.map(AgentId::new),
            trigger: trigger.unwrap_or_default(),
        }
    }
}

/// A numeric limit a proposal changes. Its value is a whole number written in decimal.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalLimit {
    /// `InvocationBudgets::timeout_secs` of an agent, in seconds.
    AgentTimeoutSecs { agent_id: AgentId },
    /// `InvocationBudgets::max_turns` of an agent.
    AgentMaxTurns { agent_id: AgentId },
    /// `InvocationBudgets::max_consults` of an agent.
    AgentMaxConsults { agent_id: AgentId },
    /// `LoopPolicy::max_iterations` of a loop node of a flow: its rounds.
    LoopMaxIterations { flow_id: FlowId, node_id: NodeId },
    /// `FlowTalkLineDef::max_messages` of a talk line of a flow.
    TalkLineMaxMessages {
        flow_id: FlowId,
        talk_line_id: String,
    },
}

/// The one setting of one definition a proposal changes. The first three kinds are those of
/// [`crate::PromptTarget`], with the same wire shape. The definition is the agent or the flow the
/// target names; its history is where an accepted proposal becomes a version.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalTarget {
    AgentSystemPrompt {
        agent_id: AgentId,
    },
    AgentMainPrompt {
        agent_id: AgentId,
    },
    /// The task of one agent node of a flow (`AgentOverride::main_prompt` on the node).
    FlowNodeTask {
        flow_id: FlowId,
        node_id: NodeId,
    },
    /// What the agents of one talk line talk about (`FlowTalkLineDef::purpose`).
    TalkLine {
        flow_id: FlowId,
        talk_line_id: String,
    },
    Limit {
        limit: ProposalLimit,
    },
    /// An agent's model id (`AgentRuntimeConfig::CliHarness::model`).
    AgentModel {
        agent_id: AgentId,
    },
    /// An agent's effort id (`AgentRuntimeConfig::CliHarness::effort`).
    AgentEffort {
        agent_id: AgentId,
    },
}

/// What a review read, and so what its proposals rest on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabReviewSource {
    /// A finished session of this workspace.
    Session { session_id: SessionId },
    /// An experiment of this workspace's Prompt Lab.
    Experiment { experiment_id: LabExperimentId },
}

/// The record one proposal rests on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalEvidence {
    /// A finished session. `run_ids` are the runs of that session the reason points at; empty
    /// when the agent named none that exist there (the proposal then rests on the session as a
    /// whole).
    Session {
        session_id: SessionId,
        run_ids: Vec<RunId>,
    },
    /// The cells, marks and verdicts of one experiment.
    Experiment { experiment_id: LabExperimentId },
}

/// Where a proposal is. Only the user moves it out of `Pending`; `Refused` and `Undone` are
/// final, and only an accepted proposal can be undone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Pending,
    /// Written as proposed.
    Accepted,
    /// Written with the user's own edit of the proposed value.
    AcceptedAfterEdit,
    /// Nothing was written: the target is byte for byte as it was.
    Refused,
    /// Accepted, then the value before was written back as a new version.
    Undone,
}

/// One change an agent proposed, with its reason and what it rests on. Written by the Prompt Lab
/// host module only, in its own file in the plugin's data folder of the workspace; a pending or
/// refused proposal has changed no definition.
///
/// Values are text: a prompt, a task or a talk line's purpose as it is, a limit as a whole
/// number in decimal, a model or an effort as its id. Each passes the shared secret scan before
/// it is stored and again before it is written to a definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Proposal {
    pub proposal_id: LabProposalId,
    /// The review that made it.
    pub review_id: LabReviewId,
    pub target: ProposalTarget,
    /// The target's value when the review read it. `None` when the setting was not set there
    /// (no task on the node, no effort, no purpose, no cap); never an empty stand-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// The value the agent proposed, never changed afterwards.
    pub proposed: String,
    /// The value the acceptance wrote: `proposed`, or the user's edit of it. `None` until
    /// accepted. An undo is refused when the target no longer holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<String>,
    /// A unified diff from `before` to `applied` once accepted, to `proposed` until then.
    /// Rendered by the pure proposal rules, never by a screen.
    pub diff: String,
    /// Why the agent proposes it, in its own words.
    pub reason: String,
    pub evidence: ProposalEvidence,
    /// The agent that ran the review.
    pub author_agent_id: AgentId,
    pub status: ProposalStatus,
    /// The revision the acceptance wrote in the history of the target's definition. `None`
    /// until accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub produced_revision: Option<u32>,
    /// The revision the undo wrote in that same history. `None` unless undone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_revision: Option<u32>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    /// When the acceptance was written; kept after an undo, so the record after it still has
    /// its start. `None` until accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub accepted_at_utc_ms: Option<i64>,
    /// When the user last accepted, refused or undid it. `None` while pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub settled_at_utc_ms: Option<i64>,
}

/// What the invocations behind a proposal's target did over one stretch of time, each outcome
/// its own count and never blended into one number (D-089). Counted over real work invocations
/// of this workspace (never a demo, a consult, a trial or a lab run): those of the target's
/// agent, or of the flow nodes the target belongs to. Zero means none happened, not unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ImpactRecord {
    /// Invocations counted. The other counts are parts of it and may overlap.
    pub runs: u32,
    pub succeeded: u32,
    /// Invocations whose output the output check refused at least once.
    pub outputs_refused: u32,
    /// Invocations the guard stopped as stuck.
    pub stuck: u32,
    /// Invocations that moved to a fallback.
    pub fallback_moves: u32,
}

/// The record before and after an accepted proposal. Computed on every read from the
/// workspace's invocations (read-only) and never stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProposalImpact {
    /// Invocations that started before `Proposal::accepted_at_utc_ms` and since the previous
    /// accepted or undone change of the same target (or the start of the record).
    pub before: ImpactRecord,
    /// Invocations that started after it and before its undo (`Proposal::settled_at_utc_ms`) or
    /// the next accepted or undone change of the same target, whichever is first.
    pub after: ImpactRecord,
    /// With fewer runs than this on either side, a screen shows the counts and compares
    /// nothing (the same threshold as `AgentPerformanceRecord::min_runs_threshold`).
    pub min_runs_threshold: u32,
    /// The runs counted are those around the setting, not its own (a round limit: every step of
    /// its flow; a talk line: the steps at its two ends), so a screen draws no success rate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runs_around: bool,
}

/// Where a review is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LabReviewStatus {
    /// Its one run is going.
    Running,
    /// The run ended and its proposals, possibly none, are stored as pending.
    Succeeded,
    /// The run failed, or its reply held nothing readable.
    Failed,
    /// Its reply was thrown away. No longer written: a change to the project or a definition
    /// while it ran is now said in a succeeded review's `detail`; kept for reviews stored before.
    Discarded,
    /// The user or Emergency Stop ended the run.
    Cancelled,
}

/// One review as kept in the Prompt Lab's file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabReview {
    pub review_id: LabReviewId,
    pub source: LabReviewSource,
    /// The agent that ran it, as resolved when it started.
    pub agent_id: AgentId,
    pub status: LabReviewStatus,
    /// Its one run, a trial run in a scratch folder. `None` only when no run could start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    /// How many proposals it stored. Zero when it found nothing to change or did not succeed.
    pub proposals: u32,
    /// One sentence saying why it failed or was discarded, or what of its reply was left out
    /// (a proposal naming a target that does not exist, a value the secret scan flags).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub requested_at_utc_ms: i64,
    /// `None` while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub finished_at_utc_ms: Option<i64>,
}

/// The body of `POST /reviews`. Without `confirmed_preflight_hash` the answer is the
/// [`LabReviewPreflight`] and nothing starts; sent again with that preflight's hash, the one run
/// starts. A hash that is no longer current is answered 409 `preflight_changed`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabReviewRequest {
    pub source: LabReviewSource,
    /// The reviewing agent. Required for an experiment (the improver the user picked). Left out
    /// for a session, where the project's [`LAB_SETTING_COACH_AGENT_ID`] setting decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_preflight_hash: Option<Blake3Hash>,
}

/// What a review would cost, shown before anything runs. Tokens and cost are estimates from the
/// size of what the agent is given and from catalog prices, never measurements.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabReviewPreflight {
    pub source: LabReviewSource,
    pub agent_id: AgentId,
    pub harness_id: HarnessId,
    /// `None` runs the harness's default model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The plan as the CLI reports it; `None` when it reports none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_label: Option<String>,
    /// The runs the review starts: always 1.
    pub runs: u32,
    /// An estimate.
    pub estimated_tokens: TokenUsage,
    /// An estimate; `None` when the model has no catalog price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub estimated_cost_usd: Option<f64>,
    /// Covers the source, the agent with its harness and model, and the text the agent would be
    /// given, so a record or an agent that changed since makes the confirmation stale.
    pub preflight_hash: Blake3Hash,
    /// One plain sentence when the review's CLI can still read the project's files: its class
    /// does not keep to the tool limits a run is given, or it cannot turn reading off. `None`
    /// where the review runs with no file tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_access: Option<String>,
}

/// The body of `POST /proposals/{id}/accept`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProposalAcceptRequest {
    /// The user's edit of the proposed value, written in its place (the proposal becomes
    /// `accepted_after_edit`). Left out: the proposed value is written as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_value: Option<String>,
}

/// One proposal as listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProposalView {
    pub proposal: Proposal,
    /// Only for an accepted or undone proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact: Option<ProposalImpact>,
}

/// The answer to `GET /proposals`: with `session_id` or `experiment_id`, the reviews and
/// proposals resting on that session or experiment; with neither, every one of the workspace
/// (the inbox). Newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabProposalsResponse {
    /// The coach settings in force for the project.
    pub coach: LabCoachSettings,
    pub reviews: Vec<LabReview>,
    pub proposals: Vec<ProposalView>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_runtime::SessionEvent;
    use serde_json::{Value, json};

    /// The value decodes as `T` and encodes back to itself.
    fn same<T: Serialize + for<'de> Deserialize<'de>>(input: &Value) -> bool {
        let parsed = serde_json::from_value::<T>(input.clone()).ok();
        parsed.and_then(|v| serde_json::to_value(v).ok()).as_ref() == Some(input)
    }

    fn pending() -> Value {
        json!({"proposal_id": "prop_1", "review_id": "rev_1",
               "target": {"kind": "agent_effort", "agent_id": "agt_1"},
               "proposed": "high", "diff": "+high", "reason": "Two loops ran out.",
               "evidence": {"kind": "experiment", "experiment_id": "lab_1"},
               "author_agent_id": "agt_9", "status": "pending", "created_at_utc_ms": 5})
    }

    #[test]
    fn every_target_and_a_proposal_in_each_status_round_trip() {
        let agent = |kind: &str| json!({"kind": kind, "agent_id": "agt_1"});
        let limit = |limit: Value| json!({"kind": "limit", "limit": limit});
        let node = |kind: &str| json!({"kind": kind, "flow_id": "flw_1", "node_id": "n_1"});
        let line = |kind: &str| json!({"kind": kind, "flow_id": "flw_1", "talk_line_id": "t_1"});
        let targets = [
            agent("agent_system_prompt"),
            agent("agent_main_prompt"),
            node("flow_node_task"),
            line("talk_line"),
            limit(agent("agent_timeout_secs")),
            limit(agent("agent_max_turns")),
            limit(agent("agent_max_consults")),
            limit(node("loop_max_iterations")),
            limit(line("talk_line_max_messages")),
            agent("agent_model"),
            agent("agent_effort"),
        ];
        for target in targets {
            assert!(same::<ProposalTarget>(&target), "{target}");
        }
        // An experiment's prompt target is a proposal target as it is.
        let agent_id = AgentId::new("agt_1");
        let prompt = serde_json::to_value(crate::PromptTarget::AgentMainPrompt { agent_id }).ok();
        assert!(prompt.is_some_and(|p| same::<ProposalTarget>(&p)));

        // A pending proposal carries none of the optional fields and decodes without them.
        assert!(same::<Proposal>(&pending()));
        let mut settled = pending();
        settled["before"] = json!("medium");
        settled["applied"] = json!("xhigh");
        settled["produced_revision"] = json!(4);
        settled["undo_revision"] = json!(5);
        settled["accepted_at_utc_ms"] = json!(8);
        settled["settled_at_utc_ms"] = json!(9);
        settled["evidence"] =
            json!({"kind": "session", "session_id": "ses_1", "run_ids": ["run_1", "run_2"]});
        for status in "pending accepted accepted_after_edit refused undone".split(' ') {
            settled["status"] = json!(status);
            assert!(same::<Proposal>(&settled), "{status}");
        }
        settled["status"] = json!("retrospective");
        assert!(!same::<Proposal>(&settled));
    }

    #[test]
    fn impact_holds_the_record_before_and_after_with_run_counts() {
        let record = |runs: u32, succeeded: u32| {
            json!({"runs": runs, "succeeded": succeeded,
                   "outputs_refused": runs - succeeded, "stuck": 0, "fallback_moves": 1})
        };
        let mut impact = json!({"before": record(12, 7), "after": record(6, 6)});
        assert!(
            !same::<ProposalImpact>(&impact),
            "the threshold is always sent"
        );
        impact["min_runs_threshold"] = json!(5);
        assert!(same::<ProposalImpact>(&impact));
        // Listed beside its proposal once there is one, left out until then.
        let with = json!({"proposal": pending(), "impact": impact});
        assert!(same::<ProposalView>(&with));
        assert!(same::<ProposalView>(&json!({"proposal": pending()})));
    }

    #[test]
    fn proposal_events_and_route_bodies_round_trip_and_reach_typescript() -> Result<(), String> {
        let events = [
            json!({"type": "proposal_made", "proposal_id": "prop_1", "review_id": "rev_1",
                   "target": {"kind": "agent_model", "agent_id": "a"}, "author_agent_id": "c"}),
            json!({"type": "proposal_settled", "proposal_id": "prop_1", "status": "refused"}),
            json!({"type": "proposal_settled", "proposal_id": "prop_1", "revision": 4,
                   "status": "accepted_after_edit"}),
        ];
        for event in events {
            assert!(same::<SessionEvent>(&event), "{event}");
        }
        let session = json!({"kind": "session", "session_id": "ses_1"});
        assert!(same::<LabReviewRequest>(&json!({"source": session})));
        assert!(same::<LabReviewPreflight>(&json!({
            "source": {"kind": "experiment", "experiment_id": "lab_1"}, "agent_id": "agt_9",
            "harness_id": "claude", "runs": 1, "preflight_hash": "h1",
            "estimated_tokens": {"input_tokens": 900, "output_tokens": 300}})));
        assert!(same::<LabReview>(&json!({
            "review_id": "rev_1", "source": session, "agent_id": "agt_9", "status": "running",
            "run_id": "run_7", "proposals": 0, "requested_at_utc_ms": 3})));
        assert!(same::<ProposalAcceptRequest>(&json!({})));
        assert!(same::<LabProposalsResponse>(
            &json!({"coach": {"trigger": "manual"}, "reviews": [], "proposals": []})
        ));
        // A trial line written before reviews existed still decodes; a review's names it.
        let mut trial = json!({"run_id": "r", "agent_id": "a", "status": "Running",
                               "started_at_ms": 1});
        assert!(same::<crate::TrialRunSummary>(&trial));
        trial["review"] = json!("rev_1");
        assert!(same::<crate::TrialRunSummary>(&trial));

        let ts = crate::export::render_typescript()?;
        let types = "LabReviewId CoachTrigger LabCoachSettings ProposalLimit ProposalTarget \
            LabReviewSource ProposalEvidence ProposalStatus Proposal ImpactRecord ProposalImpact \
            LabReviewStatus LabReview LabReviewRequest LabReviewPreflight ProposalAcceptRequest \
            ProposalView LabProposalsResponse";
        for name in types.split_whitespace() {
            assert!(ts.contains(&format!("export type {name} =")), "{name}");
        }
        for event in ["proposal_made", "proposal_settled"] {
            assert!(ts.contains(&format!("type: \"{event}\"")), "{event}");
        }
        Ok(())
    }

    #[test]
    fn the_coach_and_its_trigger_are_plugin_settings_at_project_scope() -> Result<(), String> {
        let manifest: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/prompt-lab/prometheon-plugin.json"
        )))
        .map_err(|e| e.to_string())?;
        let schema = manifest["settings_schema"].as_array().ok_or("schema")?;
        let mut shipped = BTreeMap::new();
        for key in [LAB_SETTING_COACH_AGENT_ID, LAB_SETTING_COACH_TRIGGER] {
            let field = schema.iter().find(|f| f["key"] == key).ok_or(key)?;
            let scopes = field["scopes"].as_array().ok_or(key)?;
            assert!(scopes.contains(&json!("project")), "{key}");
            shipped.insert(key.to_owned(), field["default_value"].clone());
            // Every value the manifest offers for the trigger is one this code knows.
            let known = |o: &Value| serde_json::from_value::<CoachTrigger>(o.clone()).is_ok();
            let mut offered = field["options"].as_array().into_iter().flatten();
            assert!(offered.all(known), "{key}");
        }
        // As shipped: no coach, and a review only where the user asks for one.
        let shipped = LabCoachSettings::from_plugin_settings(&shipped);
        assert_eq!(shipped, LabCoachSettings::default());
        assert_eq!(shipped.trigger, CoachTrigger::Manual);

        let settings = |agent: &str, trigger: &str| {
            let pairs = [
                (LAB_SETTING_COACH_AGENT_ID.to_owned(), json!(agent)),
                (LAB_SETTING_COACH_TRIGGER.to_owned(), json!(trigger)),
            ];
            LabCoachSettings::from_plugin_settings(&BTreeMap::from(pairs))
        };
        let chosen = settings(" agt_mine ", "offer_after_session");
        assert_eq!(chosen.coach_agent_id, Some(AgentId::new("agt_mine")));
        assert_eq!(chosen.trigger, CoachTrigger::OfferAfterSession);
        assert_eq!(settings("  ", "always"), LabCoachSettings::default());
        // The project settings file gains no field for them.
        let ts = crate::export::render_typescript()?;
        let file = ts.split("export type ProjectSettingsFile =").nth(1);
        let file = file.and_then(|rest| rest.split("export type ").next());
        assert!(file.is_some_and(|f| f.contains("plugins") && !f.contains("coach")));
        Ok(())
    }
}

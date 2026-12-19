//! Prompt Lab experiments (FTR-LAB, the optional `prompt-lab` plugin).
//!
//! An experiment runs variants of one prompt target against a set of cases, one run after the
//! other, each in a scratch repository like a trial run (a lab cell is a trial run whose
//! [`crate::TrialRunSummary::lab`] says where it came from). Nothing starts before the user
//! confirms a [`LabPreflight`] with its stated run count, and no agent, plugin or timer starts one
//! (D-088). Hard constraint 8: drafts, cases, cells, marks and verdicts live in the chosen
//! workspace's `.prometheon/plugins/prompt-lab/`; only an accepted change is written to a
//! definition file, as a version (FTR-VERSIONS, D-087).
//!
//! Variants, cases and rubrics pass the shared secret scan (`definitions/secret-patterns.json`)
//! wherever they are written: create, update, import or copy. A secret-shaped value is refused.
//!
//! These are wire types only: no logic, no I/O and no SQL.

use std::{collections::BTreeMap, fmt, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, AssetHandle, Blake3Hash, EffortId, FlowId, HarnessId, NodeId, OutputCheckResult,
    PluginId, PluginOverride, RunId, RunStatus, TokenUsage, impl_branded_id,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LabExperimentId(pub String);
impl_branded_id!(LabExperimentId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LabVariantId(pub String);
impl_branded_id!(LabVariantId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LabCaseId(pub String);
impl_branded_id!(LabCaseId);

/// The prompt an experiment varies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PromptTarget {
    AgentSystemPrompt {
        agent_id: AgentId,
    },
    AgentMainPrompt {
        agent_id: AgentId,
    },
    /// The task of one agent node of a flow.
    FlowNodeTask {
        flow_id: FlowId,
        node_id: NodeId,
    },
}

/// One draft of the target prompt. Passes the shared secret scan wherever it is written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PromptVariant {
    pub variant_id: LabVariantId,
    pub label: String,
    pub text: String,
    /// The saved definition revision this text is, for the current version; `None` for a draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_revision: Option<u32>,
    /// A model to try instead of the target's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    /// Add-ons this variant turns on or off, or whose settings it changes, by plugin id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<BTreeMap<PluginId, PluginOverride>>,
}

/// One input every variant is run against. Passes the shared secret scan wherever it is written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabCase {
    pub case_id: LabCaseId,
    pub label: String,
    pub input: LabCaseInput,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabCaseInput {
    Written {
        text: String,
    },
    /// The recorded input of a past invocation (`GET /api/invocations/{id}`).
    RecordedInvocation {
        invocation_id: String,
    },
}

/// How cells are scored. Scores stay separate columns, never one number (D-089). Rubrics a
/// later scoring choice names pass the shared secret scan wherever they are written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabScoring {
    /// The target's output check only.
    OutputCheck,
    /// The output check and the user's own marks.
    Marks,
    /// The output check and a judge agent that sees the outputs without knowing their variant.
    BlindJudge { judge_agent_id: AgentId },
}

/// Bounds an experiment never passes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabLimits {
    /// Variant and case runs plus judge runs.
    pub max_runs: NonZeroU32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_estimated_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_estimated_cost_usd: Option<f64>,
    /// Wall-clock cap of one run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_timeout_secs: Option<NonZeroU32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabExperiment {
    pub experiment_id: LabExperimentId,
    pub name: String,
    pub target: PromptTarget,
    pub variants: Vec<PromptVariant>,
    pub cases: Vec<LabCase>,
    pub scoring: LabScoring,
    pub limits: LabLimits,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

/// Where a lab run came from: one cell of one experiment.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct LabRunRef {
    pub experiment_id: LabExperimentId,
    pub case_id: LabCaseId,
    pub variant_id: LabVariantId,
}

/// One run the preflight plans for a cell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabPlannedRun {
    pub cell: LabRunRef,
    pub harness_id: HarnessId,
    pub model: String,
}

/// How many runs land on one CLI and subscription plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabRunsPerPlan {
    pub harness_id: HarnessId,
    /// The plan as the CLI reports it; `None` when it reports none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_label: Option<String>,
    pub runs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LabLimitKind {
    Runs,
    EstimatedTokens,
    EstimatedCost,
}

/// What an experiment would cost, shown before anything runs. Tokens and cost are estimates
/// from catalog prices, never measurements; the user confirms by sending `preflight_hash` back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabPreflight {
    pub experiment_id: LabExperimentId,
    pub runs: Vec<LabPlannedRun>,
    pub judge_runs: u32,
    pub runs_per_plan: Vec<LabRunsPerPlan>,
    /// An estimate.
    pub estimated_tokens: TokenUsage,
    /// An estimate; `None` when a model has no catalog price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub estimated_cost_usd: Option<f64>,
    /// The limits this experiment would pass; it does not start while any is listed.
    pub exceeded_limits: Vec<LabLimitKind>,
    pub preflight_hash: Blake3Hash,
}

/// One variant run against one case.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabCell {
    pub cell: LabRunRef,
    pub status: RunStatus,
    /// The trial run behind the cell, once it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<AssetHandle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_check: Option<OutputCheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    /// An estimate from catalog prices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub estimated_cost_usd: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LabMarkKind {
    Good,
    Bad,
}

/// The user's own mark on a cell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabMark {
    pub cell: LabRunRef,
    pub mark: LabMarkKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub marked_at_utc_ms: i64,
}

/// One criterion's score, kept as its own column.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabCriterionScore {
    pub criterion: String,
    pub score: u32,
    pub out_of: u32,
    pub reason: String,
}

/// What a blind judge said about one cell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct JudgeVerdict {
    pub cell: LabRunRef,
    pub judge_agent_id: AgentId,
    pub judge_run_id: RunId,
    pub scores: Vec<LabCriterionScore>,
    pub summary: String,
}

/// Pushed while an experiment runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabRunEvent {
    CellChanged {
        cell: LabCell,
    },
    VerdictRecorded {
        verdict: JudgeVerdict,
    },
    /// The experiment stopped before its last run because a limit was reached.
    LimitReached {
        experiment_id: LabExperimentId,
        limit: LabLimitKind,
    },
    Finished {
        experiment_id: LabExperimentId,
        status: RunStatus,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn round_trip<T: Serialize + for<'de> Deserialize<'de>>(input: &Value) -> Option<Value> {
        let parsed: T = serde_json::from_value(input.clone()).ok()?;
        serde_json::to_value(parsed).ok()
    }

    #[test]
    fn lab_wire_shapes_round_trip_in_snake_case() {
        type RoundTrip = fn(&Value) -> Option<Value>;
        let cell = json!({"experiment_id": "lab_1", "case_id": "case_1", "variant_id": "var_1"});
        let cases: [(&str, Value, RoundTrip); 7] = [
            (
                "target",
                json!({"kind": "flow_node_task", "flow_id": "flw_1", "node_id": "n_1"}),
                round_trip::<PromptTarget>,
            ),
            (
                "case",
                json!({"case_id": "c_1", "label": "Old bug",
                       "input": {"kind": "recorded_invocation", "invocation_id": "inv_1"}}),
                round_trip::<LabCase>,
            ),
            (
                "draft variant",
                json!({"variant_id": "var_1", "label": "B", "text": "Be brief.", "effort": "high",
                       "plugins": {"plg_1": {"enabled": false}}}),
                round_trip::<PromptVariant>,
            ),
            (
                "scoring",
                json!({"kind": "blind_judge", "judge_agent_id": "agt_1"}),
                round_trip::<LabScoring>,
            ),
            (
                "limits",
                json!({"max_runs": 6, "max_estimated_cost_usd": 0.5}),
                round_trip::<LabLimits>,
            ),
            (
                "event",
                json!({"kind": "limit_reached", "experiment_id": "lab_1", "limit": "estimated_cost"}),
                round_trip::<LabRunEvent>,
            ),
            (
                "pending cell",
                json!({"cell": cell, "status": "Queued"}),
                round_trip::<LabCell>,
            ),
        ];
        for (name, wire, rt) in cases {
            assert_eq!(rt(&wire), Some(wire.clone()), "{name}");
        }
        assert_eq!(round_trip::<LabLimits>(&json!({"max_runs": 0})), None);
    }

    #[test]
    fn every_lab_type_is_exported_to_typescript() -> Result<(), String> {
        let ts = crate::export::render_typescript()?;
        for name in [
            "LabExperimentId",
            "LabVariantId",
            "LabCaseId",
            "PromptTarget",
            "PromptVariant",
            "LabCase",
            "LabCaseInput",
            "LabScoring",
            "LabLimits",
            "LabExperiment",
            "LabRunRef",
            "LabPlannedRun",
            "LabRunsPerPlan",
            "LabLimitKind",
            "LabPreflight",
            "LabCell",
            "LabMarkKind",
            "LabMark",
            "LabCriterionScore",
            "JudgeVerdict",
            "LabRunEvent",
        ] {
            assert!(ts.contains(&format!("export type {name} =")), "{name}");
        }
        Ok(())
    }
}

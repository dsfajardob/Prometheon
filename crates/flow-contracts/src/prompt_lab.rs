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
    session_runtime::LimitHoldReason,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LabExperimentId(pub String);
impl_branded_id!(LabExperimentId);

/// A change to a prompt that a user accepted in the Prompt Lab.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LabProposalId(pub String);
impl_branded_id!(LabProposalId);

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

/// One draft of the target prompt; the target's current saved version is the baseline, never a
/// variant. Passes the shared secret scan wherever it is written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PromptVariant {
    pub variant_id: LabVariantId,
    pub label: String,
    pub text: String,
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

/// The extra automated scorer of an experiment. Output checks and the user's own marks always
/// apply; this only picks what scores cells besides them. Scores stay separate columns, never one
/// number (D-089). A judge scores the experiment's [`LabRubric`] when it has one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabScoring {
    /// No automated scorer besides the output checks.
    ChecksOnly,
    /// A judge agent compares two outputs of a case without knowing which arm made which.
    BlindJudge { judge_agent_id: AgentId },
}

/// Bounds an experiment never passes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabLimits {
    /// Cell runs (cases × (1 + variants)) plus judge runs.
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

/// Every case runs once on the baseline and once per variant: cases × (1 + variants) cell runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabExperiment {
    pub experiment_id: LabExperimentId,
    pub name: String,
    pub target: PromptTarget,
    /// The drafts only; the baseline is the target's current saved version.
    pub variants: Vec<PromptVariant>,
    pub cases: Vec<LabCase>,
    pub scoring: LabScoring,
    pub limits: LabLimits,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    /// What a judge scores; without one it scores general quality.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rubric: Option<LabRubric>,
}

/// One declared criterion, scored by a judge as a whole number from 1 to 5.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabRubricCriterion {
    /// 1 to 64 ASCII letters, digits, `-` or `_`; unique in its rubric.
    pub criterion_id: String,
    pub label: String,
    /// Positive; weighs the criterion in the rubric's own mean, never across columns.
    #[specta(type = specta_typescript::Number)]
    pub weight: f64,
    /// A score under 3 on this criterion fails the output.
    #[serde(default)]
    pub must_pass: bool,
}

/// The criteria a judge scores. Validated purely (positive weights, unique safe ids, no secret)
/// wherever it is written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabRubric {
    pub criteria: Vec<LabRubricCriterion>,
}

/// Which side of a case a run is: the target's current saved version or one draft.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabArm {
    Baseline,
    Variant { variant_id: LabVariantId },
}

/// Where a lab run came from: one cell of one experiment.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct LabRunRef {
    pub experiment_id: LabExperimentId,
    pub case_id: LabCaseId,
    pub arm: LabArm,
}

/// One run the preflight plans for a cell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabPlannedRun {
    pub cell: LabRunRef,
    pub harness_id: HarnessId,
    /// `None` runs the harness's default model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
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
    /// The saved definition revision the baseline arm runs. Part of `preflight_hash`, so a save
    /// after the preflight makes the confirmation stale.
    pub baseline_revision: u32,
    pub runs: Vec<LabPlannedRun>,
    pub judge_runs: u32,
    pub runs_per_plan: Vec<LabRunsPerPlan>,
    /// An estimate.
    pub estimated_tokens: TokenUsage,
    /// An estimate; `None` when a model has no catalog price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub estimated_cost_usd: Option<f64>,
    /// How many past runs of the target the estimate rests on; `None` or 0 means a rough
    /// estimate from the texts alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_from_past_runs: Option<u32>,
    /// The limits this experiment would pass; it does not start while any is listed.
    /// `EstimatedCost` listed with `estimated_cost_usd` at `None` means the cost is unknown (a
    /// model has no catalog price) while a cost limit is set.
    pub exceeded_limits: Vec<LabLimitKind>,
    /// Covers every planned run, the judge runs, the limits and `baseline_revision`.
    pub preflight_hash: Blake3Hash,
}

/// Why runs were left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabStopReason {
    Limit { limit: LabLimitKind },
    UserStopped,
}

/// Where a cell is. A running cell the user stops becomes `Skipped` with `UserStopped`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabCellStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Skipped { reason: LabStopReason },
}

/// One arm run against one case.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabCell {
    pub cell: LabRunRef,
    pub status: LabCellStatus,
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

/// The user's own mark on a cell (its arm is in `cell`).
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

/// One arm's criterion scores. There is no combined or overall score (D-089).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabArmScores {
    pub arm: LabArm,
    pub criteria: Vec<LabCriterionScore>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JudgeOutcome {
    Winner {
        arm: LabArm,
    },
    Tie,
    /// The judge gave no usable answer.
    NoVerdict {
        reason: String,
    },
}

/// What a blind judge said comparing two arms on one case. The judge saw the outputs without
/// their arms; `compared` and `outcome` are stored already unblinded. Scores stay per arm and per
/// criterion: no field holds a combined or overall score (D-089).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct JudgeVerdict {
    pub experiment_id: LabExperimentId,
    pub case_id: LabCaseId,
    pub compared: [LabArm; 2],
    pub outcome: JudgeOutcome,
    pub judge_agent_id: AgentId,
    pub judge_run_id: RunId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scores: Vec<LabArmScores>,
    pub summary: String,
}

/// One rubric criterion's scores for one arm, over every verdict that scored it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabCriterionMean {
    pub criterion_id: String,
    /// `None` when no judge scored it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub mean: Option<f64>,
    pub scored: u32,
    /// Scores under the pass mark of a must-pass criterion; 0 for any other criterion.
    pub failed_must_pass: u32,
}

/// A reason not to trust a score yet; the UI must show it beside the score.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LabScoreCaution {
    /// The arm finished fewer cases than `needed`.
    FewCases { cases: u32, needed: u32 },
    /// The judge and the user's marks disagree on most cases both judged.
    JudgeDisagreesWithUser { disagreed: u32, compared: u32 },
}

/// One arm's evidence, each kind its own column, never blended into one number (D-089).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct VariantScore {
    pub arm: LabArm,
    /// Cases whose cell finished, succeeded or failed.
    pub cases: u32,
    /// Finished cells with an output check, and those whose check passed.
    pub checks_run: u32,
    pub checks_passed: u32,
    /// The weighted mean of `rubric_criteria`' means; `None` without a rubric score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub rubric_mean: Option<f64>,
    pub rubric_criteria: Vec<LabCriterionMean>,
    pub judge_wins: u32,
    pub judge_losses: u32,
    pub judge_ties: u32,
    pub marks_good: u32,
    pub marks_bad: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub mean_duration_ms: Option<f64>,
    pub tokens: TokenUsage,
    /// An estimate; `None` when nothing ran or a run has no catalog price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub estimated_cost_usd: Option<f64>,
    /// The estimate over succeeded cells whose output check, if any, passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cost_per_passing_output_usd: Option<f64>,
    pub cautions: Vec<LabScoreCaution>,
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
    /// A run failed while its CLI is held (`reason` is the hold's); the experiment goes on by
    /// itself once the hold clears. Not an end: it sends no `Finished`.
    Paused {
        experiment_id: LabExperimentId,
        reason: LimitHoldReason,
    },
    /// `status` follows `stopped`: `Succeeded` or `Failed` (a run failed) only with `None`,
    /// when every run ran; `Cancelled` with `Some(_)`, whether a limit or the user stopped it.
    /// No other pair is sent. A pause (a limit hold or a quota wait) is not an end and sends no
    /// `Finished`.
    Finished {
        experiment_id: LabExperimentId,
        status: RunStatus,
        /// Why it ended before its last run; `None` when every run ran.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stopped: Option<LabStopReason>,
    },
}

/// One experiment in the list of a workspace's experiments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabExperimentSummary {
    pub experiment_id: LabExperimentId,
    pub name: String,
    pub target: PromptTarget,
    pub case_count: u32,
    pub variant_count: u32,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    /// Whether this daemon is running it now.
    pub running: bool,
}

/// An experiment with everything kept about it: cells, the user's marks and the judges'
/// verdicts, each in its own list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabExperimentView {
    pub experiment: LabExperiment,
    pub cells: Vec<LabCell>,
    pub marks: Vec<LabMark>,
    pub verdicts: Vec<JudgeVerdict>,
    /// Whether this daemon is running it now.
    pub running: bool,
}

/// Starts an experiment the user confirmed with the hash of the preflight they saw.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabStartRequest {
    pub confirmed_preflight_hash: Blake3Hash,
}

/// Asks a blind judge to compare each variant's stored output with the baseline's, case by case.
/// Without `confirmed_preflight_hash` the answer is the judge's own preflight (its run count,
/// no cell runs); sent again with that preflight's hash, the judge runs start. No cell runs again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabJudgeRequest {
    pub judge_agent_id: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_preflight_hash: Option<Blake3Hash>,
}

/// An experiment or a judge request started; follow it over the experiment's WebSocket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabStartResponse {
    pub experiment_id: LabExperimentId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LabCancelResponse {
    /// `false` when it was not running.
    pub cancelled: bool,
}

/// The answer to `POST .../experiments/{id}/variants/{variant_id}/adopt`: the definition the
/// experiment's target belongs to, as saved, with the revision before the write and after it
/// (also its new `ETag`). `changed` is `false` when the prompt already had the variant's text;
/// then nothing was written and `before` is `after` (none while no version is kept).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct LabAdoptResponse {
    pub definition: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u32>,
    pub after: u32,
    pub changed: bool,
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
        let base = json!({"experiment_id": "lab_1", "case_id": "c_1", "arm": {"kind": "baseline"}});
        let draft = json!({"kind": "variant", "variant_id": "var_1"});
        let cases: [(&str, Value, RoundTrip); 10] = [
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
                json!({"kind": "checks_only"}),
                round_trip::<LabScoring>,
            ),
            (
                "limits",
                json!({"max_runs": 6, "max_estimated_cost_usd": 0.5}),
                round_trip::<LabLimits>,
            ),
            (
                "planned run on the harness default",
                json!({"cell": base, "harness_id": "claude"}),
                round_trip::<LabPlannedRun>,
            ),
            (
                "skipped cell",
                json!({"cell": base, "status": {"kind": "skipped",
                       "reason": {"kind": "limit", "limit": "estimated_cost"}}}),
                round_trip::<LabCell>,
            ),
            (
                "tie without scores",
                json!({"experiment_id": "lab_1", "case_id": "c_1",
                       "compared": [{"kind": "baseline"}, draft], "outcome": {"kind": "tie"},
                       "judge_agent_id": "agt_1", "judge_run_id": "run_9", "summary": "Same."}),
                round_trip::<JudgeVerdict>,
            ),
            (
                "winner with per-arm scores",
                json!({"experiment_id": "lab_1", "case_id": "c_1",
                       "compared": [draft, {"kind": "baseline"}],
                       "outcome": {"kind": "winner", "arm": draft},
                       "judge_agent_id": "agt_1", "judge_run_id": "run_9",
                       "scores": [{"arm": draft, "criteria": [
                           {"criterion": "clarity", "score": 4, "out_of": 5, "reason": "Short."}]}],
                       "summary": "B is clearer."}),
                round_trip::<JudgeVerdict>,
            ),
            (
                "user stop",
                json!({"kind": "finished", "experiment_id": "lab_1", "status": "Cancelled",
                       "stopped": {"kind": "user_stopped"}}),
                round_trip::<LabRunEvent>,
            ),
        ];
        for (name, wire, rt) in cases {
            assert_eq!(rt(&wire), Some(wire.clone()), "{name}");
        }
        let finished = json!({"kind": "finished", "experiment_id": "lab_1", "status": "Succeeded"});
        assert_eq!(round_trip::<LabRunEvent>(&finished), Some(finished.clone()));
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
            "LabArm",
            "LabRunRef",
            "LabPlannedRun",
            "LabRunsPerPlan",
            "LabLimitKind",
            "LabPreflight",
            "LabStopReason",
            "LabCellStatus",
            "LabCell",
            "LabMarkKind",
            "LabMark",
            "LabCriterionScore",
            "LabArmScores",
            "JudgeOutcome",
            "JudgeVerdict",
            "LabRunEvent",
            "LabExperimentSummary",
            "LabExperimentView",
            "LabStartRequest",
            "LabJudgeRequest",
            "LabStartResponse",
            "LabCancelResponse",
            "LabRubricCriterion",
            "LabRubric",
            "LabCriterionMean",
            "LabScoreCaution",
            "VariantScore",
        ] {
            assert!(ts.contains(&format!("export type {name} =")), "{name}");
        }
        Ok(())
    }
}

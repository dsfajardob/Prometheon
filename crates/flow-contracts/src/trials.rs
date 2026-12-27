//! Trial runs: testing one agent with a brief (FTR-TRIAL).
//!
//! A trial is an ordinary run of a one-agent flow. Hard constraint 8 decides where it lives: the
//! caller chooses a workspace; the agent works in a fresh scratch Git repository under that
//! workspace's `.prometheon/trials/` ([`crate::WorkspacePaths::trial_repo`]), never in the user's
//! files; the run's records, events and logs go to that workspace's store like any other run. No
//! branch is published and nothing is written to the app's data folder.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, LabRunRef, OutputCheckResult, RunDetailsResponse, RunId, RunStatus};

/// `POST /api/agents/{id}/test`. Answered with 202 and a `StartRunResponse`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StartTrialRunRequest {
    /// The workspace that keeps the trial. Required: there is no default folder.
    pub workspace_root: PathBuf,
    /// What the agent is asked to do in this trial.
    pub brief: String,
}

/// One line of an agent's trial history in one workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TrialRunSummary {
    pub run_id: RunId,
    pub agent_id: AgentId,
    pub status: RunStatus,
    #[specta(type = specta_typescript::Number)]
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub finished_at_ms: Option<u64>,
    /// Whether the output met the agent's output contract. `None` until the run has finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed: Option<bool>,
    /// The Prompt Lab cell this trial ran for; `None` for a trial the user started by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lab: Option<LabRunRef>,
    /// The Prompt Lab review this trial ran for (FTR-COACH); `None` for every other trial.
    /// Like `lab`, it marks a run the lab started: one that takes a pool permit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<crate::lab_proposals::LabReviewId>,
    /// The plugin run this trial ran for (D-093); `None` for every other trial. It marks a run
    /// a plugin started through the host API: one that takes a pool permit and is listed under
    /// that plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<crate::PluginRunRef>,
}

/// `GET /api/trials/{run_id}`: the run with what makes it a trial.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TrialRunView {
    pub agent_id: AgentId,
    pub brief: String,
    pub run: RunDetailsResponse,
    /// The findings of the output contract check. `None` until the run has finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_check: Option<OutputCheckResult>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trial_summary_keeps_old_json_and_carries_a_lab_reference() -> Result<(), serde_json::Error> {
        let old = r#"{"run_id":"run_1","agent_id":"agt_1","status":"Succeeded","started_at_ms":1,"passed":true}"#;
        let lab = json!({"run_id": "run_2", "agent_id": "agt_1", "status": "Running", "started_at_ms": 2,
            "lab": {"experiment_id": "lab_1", "case_id": "case_1",
                    "arm": {"kind": "variant", "variant_id": "var_1"}}});
        let parsed: TrialRunSummary = serde_json::from_str(old)?;
        assert_eq!(parsed.lab, None);
        assert_eq!(serde_json::to_string(&parsed)?, old);
        let with_lab: TrialRunSummary = serde_json::from_value(lab.clone())?;
        assert_eq!(serde_json::to_value(&with_lab)?, lab);
        assert!(with_lab.lab.is_some());
        Ok(())
    }
}

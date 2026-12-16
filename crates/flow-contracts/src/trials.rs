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

use crate::{AgentId, OutputCheckResult, RunDetailsResponse, RunId, RunStatus};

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

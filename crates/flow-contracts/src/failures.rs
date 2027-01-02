//! Why a piece of work failed, as one structured record the screens explain in plain words.
//!
//! A [`FailureInfo`] rides, optional and never required, on what can fail: a session's step
//! (`SessionTurn::failure`), one agent's run inside it (`TurnAgentExecution::failure`) and a
//! card (`SessionCard::failure`). Its `kind` comes from a closed list ([`FailureKind`]); the UI's
//! error catalog turns each kind into a title, the usual reason and what to do next, so no engine
//! words reach the screen. The raw words stay in `summary` and `detail` for a "Details" view.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{NodeId, RunId};

/// What kind of problem stopped the work. Closed: a new kind is added here and in the UI's
/// catalog together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The CLI ran and stopped with an error of its own (a non-zero exit, or an error result).
    CliExit,
    /// The CLI program could not be started: it is not installed or not on the `PATH`.
    CliNotFound,
    /// The CLI is not signed in, or its sign-in was refused.
    CliAuth,
    /// The CLI's plan or quota is used up for now, or the provider asked it to slow down.
    RateLimit,
    /// The model provider did not answer (overloaded, a server error, no network).
    ProviderUnavailable,
    /// The work ran out of time.
    Timeout,
    /// Someone stopped the work, or the app stopped while it ran.
    Cancelled,
    /// The work could not be put on the session's branch.
    IntegrationRefused,
    /// The work conflicts with other work on the same files.
    MergeConflict,
    /// A Git command, hook or signing step refused the work.
    GitError,
    /// The step's output was not handed in.
    OutputMissing,
    /// The step's output was handed in but did not pass its check.
    OutputInvalid,
    /// A tool the agent needed (a tool server, a plugin, the local model server) failed.
    ToolError,
    /// Anything else: a problem inside the app.
    Internal,
}

/// One failure, recorded where it happened (or derived from what was kept, for work that failed
/// before this record existed). `summary` and `detail` are the problem's own words, masked of
/// secrets; the catalog's sentences are the UI's, never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FailureInfo {
    pub kind: FailureKind,
    /// One line in the problem's own words (the CLI's message when it gave one), at most
    /// [`FAILURE_SUMMARY_MAX_CHARS`] characters.
    pub summary: String,
    /// The full text behind `summary`, when it is longer or says more, at most
    /// [`FAILURE_DETAIL_MAX_CHARS`] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The CLI's exit status, when it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The last lines of the run's log, oldest first, at most [`FAILURE_LOG_TAIL_LINES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_tail: Option<Vec<String>>,
    /// Running it again as it is may succeed (a fix outside the app is not needed first).
    pub retryable: bool,
    /// A detail the catalog's next step needs: the branch to resolve, the program not found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// When the plan or quota opens again, for `RateLimit` when the CLI said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub reset_at_utc_ms: Option<i64>,
    /// The run and node whose log tells more, when a run failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    /// The agent whose run failed, by name, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    /// `Some(true)`: the files its failed try wrote are kept, and Try again continues from them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keeps_files: Option<bool>,
    /// When it failed.
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
}

/// The longest `FailureInfo::summary`, in characters.
pub const FAILURE_SUMMARY_MAX_CHARS: usize = 240;
/// The longest `FailureInfo::detail`, in characters.
pub const FAILURE_DETAIL_MAX_CHARS: usize = 4_000;
/// The most lines `FailureInfo::log_tail` keeps.
pub const FAILURE_LOG_TAIL_LINES: usize = 20;

impl FailureKind {
    /// Whether running the work again as it is may succeed: a missing CLI, a refused sign-in or a
    /// conflict needs a fix first.
    #[must_use]
    pub const fn retryable(self) -> bool {
        match self {
            Self::CliNotFound | Self::CliAuth | Self::MergeConflict => false,
            Self::CliExit
            | Self::RateLimit
            | Self::ProviderUnavailable
            | Self::Timeout
            | Self::Cancelled
            | Self::IntegrationRefused
            | Self::GitError
            | Self::OutputMissing
            | Self::OutputInvalid
            | Self::ToolError
            | Self::Internal => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_serialize_in_snake_case_and_optional_fields_stay_out() -> Result<(), serde_json::Error>
    {
        let info = FailureInfo {
            kind: FailureKind::IntegrationRefused,
            summary: "x".to_owned(),
            detail: None,
            exit_code: None,
            log_tail: None,
            retryable: true,
            hint: None,
            reset_at_utc_ms: None,
            run_id: None,
            node_id: None,
            agent_name: None,
            keeps_files: None,
            at_utc_ms: 1,
        };
        let json = serde_json::to_value(&info)?;
        assert_eq!(json["kind"], "integration_refused");
        assert!(json.get("detail").is_none());
        let back: FailureInfo = serde_json::from_value(json)?;
        assert_eq!(back, info);
        Ok(())
    }
}

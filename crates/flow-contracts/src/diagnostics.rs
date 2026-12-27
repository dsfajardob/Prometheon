//! Wire types of the diagnostics report (`doctor --json` and the in-app
//! Diagnostics page). The report names what was checked and how to fix it; it
//! never carries a credential, a token or the value of an environment variable.

use serde::{Deserialize, Serialize};
use specta::Type;

/// Which prerequisite one diagnostics item checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCheckId {
    /// Git is installed and is 2.38 or newer.
    Git,
    /// One CLI harness is installed and signed in.
    Harness,
    /// A local port Prometheon listens on is free or already its own.
    Port,
    /// The app's data folder can be written.
    DataDir,
    /// The local server answers its health check.
    Server,
}

/// How bad one finding is. Ordered: the report's overall status is the worst item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Ok,
    /// Prometheon runs, but something is missing or degraded.
    Warning,
    /// Prometheon cannot work until this is fixed.
    Error,
}

/// One checked prerequisite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticCheckItem {
    pub id: DiagnosticCheckId,
    /// What the item is about when a check repeats: a harness id, a port number
    /// or the data folder's path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub severity: DiagnosticSeverity,
    /// One plain sentence: what was found.
    pub summary: String,
    /// What the user can do about it; absent when the item is `ok`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

/// The whole diagnostics answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticsReport {
    /// The worst severity among `checks`.
    pub overall: DiagnosticSeverity,
    pub checks: Vec<DiagnosticCheckItem>,
    /// Every distinct remediation, errors before warnings.
    pub remediation_steps: Vec<String>,
}

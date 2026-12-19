//! The local execution disclaimer (FTR-CONSENT).
//!
//! The text lives only in `definitions/disclaimer.json`; these types describe that file and the
//! user's acceptance of one version of it. An acceptance is app-level config: it holds the
//! accepted version and when, never a name, an email, an account or a credential.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use specta::Type;

/// The one schema version of `definitions/disclaimer.json` this build reads.
pub const DISCLAIMER_SCHEMA_VERSION: u32 = 1;

/// What one paragraph of the disclaimer covers. Every topic appears exactly once in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DisclaimerTopic {
    /// Agents run as the user, with the user's own permissions.
    UserPermissions,
    /// Agents can create, change and delete files.
    FileEdits,
    /// Agents can run shell commands.
    ShellCommands,
    /// Agents and the CLIs they use can reach the network.
    Network,
    /// Runs use the user's CLI plans and can cost money or quota.
    PlanCosts,
    /// The user reviews what agents produce before relying on it.
    ReviewDuty,
    /// The app itself sends no telemetry.
    NoAppTelemetry,
}

impl DisclaimerTopic {
    /// Every topic, in the order the disclaimer reads.
    pub const ALL: [Self; 7] = [
        Self::UserPermissions,
        Self::FileEdits,
        Self::ShellCommands,
        Self::Network,
        Self::PlanCosts,
        Self::ReviewDuty,
        Self::NoAppTelemetry,
    ];
}

/// One plain-language paragraph of the disclaimer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DisclaimerSection {
    pub topic: DisclaimerTopic,
    pub heading: String,
    pub body: String,
}

/// `definitions/disclaimer.json`: the versioned execution disclaimer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DisclaimerDefinitionFile {
    pub schema_version: u32,
    /// Raised whenever the text changes in substance; a raised version needs a new acceptance.
    pub text_version: NonZeroU32,
    pub title: String,
    pub summary: String,
    pub sections: Vec<DisclaimerSection>,
    /// The label of the button that accepts this version.
    pub accept_label: String,
}

/// The user's acceptance of one version, on this machine. No identity is stored with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DisclaimerAcceptance {
    pub text_version: NonZeroU32,
    /// When it was accepted, passed in by the caller.
    #[specta(type = specta_typescript::Number)]
    pub accepted_at_utc_ms: i64,
}

/// Whether runs and sessions may start under the current disclaimer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DisclaimerStatus {
    /// The current version is accepted.
    Accepted,
    /// No version was ever accepted.
    NotAccepted,
    /// An older (or different) version was accepted; the current text needs a new acceptance.
    OutdatedVersion {
        accepted_version: NonZeroU32,
        current_version: NonZeroU32,
    },
}

/// `GET /api/disclaimer`: the text in force, whether it is accepted, and the stored acceptance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DisclaimerView {
    pub disclaimer: DisclaimerDefinitionFile,
    pub status: DisclaimerStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<DisclaimerAcceptance>,
}

/// `POST /api/disclaimer/accept`: the version the user read; any other version is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AcceptDisclaimerRequest {
    pub text_version: NonZeroU32,
}

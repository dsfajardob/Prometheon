//! The harness definition file (IMPLEMENTATION_PLAN.md §2.4): everything about a CLI that is
//! data. `definitions/harnesses/<harness_id>.json` ships the defaults and a file of the same
//! name under `{FLOW_DATA_DIR}/harnesses/` overrides them key by key (`models` are matched by
//! `id`, `commands` by `command`), so adding a model, an effort level or a personalized command
//! is a JSON edit and never a code change.
//!
//! What a harness can *do* (its flags, its stream format, its capabilities) stays in its
//! harness class.
//!
//! This module holds types only. No logic, no I/O.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;

use crate::HarnessId;

/// An effort level as a CLI names it (`low`, `high`, `xhigh`, `minimal`). Open, because each
/// CLI has its own set and adds to it: the levels a model accepts are listed in its harness
/// definition file, and the harness class passes the id to its CLI.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Type)]
#[serde(transparent)]
pub struct EffortId(String);

impl EffortId {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into().to_ascii_lowercase())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for EffortId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EffortId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for EffortId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for EffortId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl<'de> Deserialize<'de> for EffortId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer).map(Self::new)
    }
}

/// What a model costs, in US dollars per million tokens. Used for estimates only: the app
/// never bills and never talks to a model provider itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ModelPrice {
    #[specta(type = specta_typescript::Number)]
    pub input: f64,
    #[specta(type = specta_typescript::Number)]
    pub output: f64,
    /// Price of input tokens served from the provider's cache, when it differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cached_input: Option<f64>,
}

/// One model a harness offers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HarnessModelDef {
    /// The id the CLI accepts.
    pub id: String,
    pub label: String,
    /// Effort levels this model accepts. Empty means the model has no effort setting.
    pub efforts: Vec<EffortId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<EffortId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_per_mtok: Option<ModelPrice>,
}

/// One personalized command of a CLI as its definition file declares it. The registry turns it
/// into the `HarnessCommandSpec` the rest of the system sees, adding the preview of the
/// command line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessCommandDef {
    /// The command as the user knows it (`/usage`).
    pub command: String,
    pub label: String,
    pub description: String,
    /// Arguments that run the command without a terminal. Left out for a command that only
    /// exists inside the CLI's interactive session; such a command is listed but cannot be run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    /// Which of the harness class's output parsers reads the command's output. The loader
    /// rejects a name the class does not list. Left out, the output is shown as printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_parser: Option<String>,
}

/// `definitions/harnesses/<harness_id>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HarnessDefinitionFile {
    pub schema_version: u32,
    pub harness_id: HarnessId,
    /// The harness class that implements this CLI. The loader rejects a file that names a
    /// class the registry does not have.
    pub harness_class: String,
    pub display_name: String,
    pub binary_name: String,
    /// One line telling the user how to install the CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_hint: Option<String>,
    /// CLI version range the harness class was checked with, as free text (`>=2.1 <3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_versions: Option<String>,
    /// The CLI's personalized commands (`/usage`, `/status`, ...).
    pub commands: Vec<HarnessCommandDef>,
    pub models: Vec<HarnessModelDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Position in lists. Files without it follow, ordered by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_index: Option<u32>,
}

/// What the user's own OpenAI-compatible local model server answered when asked for its models
/// (`GET <url>/models`). An unreachable server is its own outcome, never a quota: nothing was
/// used up, the user only has to start the server or fix its address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LocalServerProbe {
    /// No local model server address in the app settings.
    NotConfigured,
    /// The server listed its models, split by what they are for.
    Reachable {
        chat_models: Vec<String>,
        embedding_models: Vec<String>,
    },
    /// Nothing answered at the address (refused, timed out, name not found).
    Unreachable { message: String },
    /// Something answered, but not with an OpenAI-compatible model list.
    InvalidResponse { message: String },
}

//! The harness definition file (IMPLEMENTATION_PLAN.md §2.4): everything about a CLI that is
//! data. `definitions/harnesses/<harness_id>.json` ships the defaults and a file of the same
//! name under `{FLOW_DATA_DIR}/harnesses/` overrides them key by key, so adding a model or a
//! personalized command is a JSON edit and never a code change.
//!
//! What a harness can *do* (its flags, its stream format, its capabilities) stays in its
//! harness class.
//!
//! This module holds types only. No logic, no I/O.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{EffortLevel, HarnessCommandSpec, HarnessId};

/// What a model costs, in US dollars per million tokens. Used for estimates only: the app
/// never bills and never talks to a model provider itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    /// Price of input tokens served from the provider's cache, when it differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input: Option<f64>,
}

/// One model a harness offers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HarnessModelDef {
    /// The id the CLI accepts.
    pub id: String,
    pub label: String,
    /// Effort levels this model accepts. Empty means the model has no effort setting.
    pub efforts: Vec<EffortLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<EffortLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_per_mtok: Option<ModelPrice>,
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
    pub commands: Vec<HarnessCommandSpec>,
    pub models: Vec<HarnessModelDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Position in lists. Files without it follow, ordered by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_index: Option<u32>,
}

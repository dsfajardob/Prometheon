//! The harness definition file (IMPLEMENTATION_PLAN.md §2.4): everything about a CLI that is
//! data. `definitions/harnesses/<harness_id>.json` ships the defaults and a file of the same
//! name under `{FLOW_DATA_DIR}/harnesses/` overrides them key by key (`models` are matched by
//! `id`, `commands` by `command`), so adding a model, an effort level or a personalized command
//! is a JSON edit and never a code change.
//!
//! What a harness can *do* (its flags, its stream format, its capabilities) stays in its
//! harness class.
//!
//! This module holds types and the checks a file must pass to load. No I/O.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Deserializer, Serialize};
use specta::Type;

use crate::{
    HarnessId,
    environment::{BillingEnvVar, HarnessEnvFacts},
};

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
    /// The day this price was read (`YYYY-MM-DD`), frozen with each run priced by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<String>)]
    pub effective_date: Option<crate::PriceDate>,
    /// Where the price was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<crate::PriceSource>,
}

/// A labelled range, `min` to `max` inclusive. A definition file with `min` above `max` does
/// not load.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EstimateRange {
    #[specta(type = specta_typescript::Number)]
    pub min: u64,
    #[specta(type = specta_typescript::Number)]
    pub max: u64,
}

/// What one piece of work of a size takes before the workspace has history of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SizeEstimateDefault {
    /// Active work, in seconds.
    pub duration_secs: EstimateRange,
    /// Input and output tokens together.
    pub tokens: EstimateRange,
}

/// `estimate_defaults` of a harness definition file: the ranges an estimate starts from for
/// cards of each size, and for the integration that follows a card. Checked when the file is
/// read: every `min` at most its `max`, and `cache_read_ratio` between 0 and 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Type)]
pub struct HarnessEstimateDefaults {
    pub s: SizeEstimateDefault,
    pub m: SizeEstimateDefault,
    pub l: SizeEstimateDefault,
    pub integration: SizeEstimateDefault,
    /// The share of input tokens expected to be read from the provider's cache.
    #[specta(type = specta_typescript::Number)]
    pub cache_read_ratio: f64,
}

impl HarnessEstimateDefaults {
    /// The first field that breaks a rule, named as it is in the file.
    ///
    /// # Errors
    /// A `min` above its `max`, or a `cache_read_ratio` outside 0..=1.
    pub fn validate(&self) -> Result<(), String> {
        let sizes = [
            ("s", &self.s),
            ("m", &self.m),
            ("l", &self.l),
            ("integration", &self.integration),
        ];
        for (size, def) in sizes {
            for (field, range) in [("duration_secs", def.duration_secs), ("tokens", def.tokens)] {
                if range.min > range.max {
                    return Err(format!(
                        "estimate_defaults.{size}.{field}: min {} is above max {}",
                        range.min, range.max
                    ));
                }
            }
        }
        if !(0.0..=1.0).contains(&self.cache_read_ratio) {
            return Err(format!(
                "estimate_defaults.cache_read_ratio: {} is not between 0 and 1",
                self.cache_read_ratio
            ));
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for HarnessEstimateDefaults {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        // Unknown keys are ignored, so a newer key never drops the harness on an older daemon.
        #[derive(Deserialize)]
        struct Raw {
            s: SizeEstimateDefault,
            m: SizeEstimateDefault,
            l: SizeEstimateDefault,
            integration: SizeEstimateDefault,
            cache_read_ratio: f64,
        }
        let raw = Raw::deserialize(deserializer)?;
        let defaults = Self {
            s: raw.s,
            m: raw.m,
            l: raw.l,
            integration: raw.integration,
            cache_read_ratio: raw.cache_read_ratio,
        };
        defaults.validate().map_err(serde::de::Error::custom)?;
        Ok(defaults)
    }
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
    /// Whether the model reads pictures, as its definition file says. None: not known, which
    /// warns of nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_vision: Option<bool>,
    /// The model runs on this computer: its runs are billed as local and cost nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<bool>,
    /// The tokenizer that counts this model's prompts, by the id a registered
    /// `PromptTokenizer` gives. None: its prompts' tokens are estimated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenizer: Option<String>,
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

/// How a CLI's own total for a run stands to the tokens of the sub-agents it started. Data of
/// the CLI's definition file, set only once a recorded stream of that CLI shows it: a wrong
/// `AddedSeparately` counts tokens twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SubAgentTokenAccounting {
    /// The run's total already has its sub-agents' tokens. Theirs are shown as a part of it
    /// ("of which sub-agents") and added nowhere.
    IncludedInParent,
    /// The run's total leaves its sub-agents out. Each sub-agent's reported tokens are added to
    /// the run once ("with its sub-agents").
    AddedSeparately,
    /// The CLI does not say, or nobody has checked. Nothing is added and the run says
    /// "sub-agents not reported".
    #[default]
    NotReported,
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
    /// The CLI's own tools that wait on or poll something (a pattern may start or end with
    /// `*`), never counted as repeats by the loop guard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub polling_tools: Vec<String>,
    /// Where estimates start before the workspace has history. Left out, cards run by this
    /// harness have no default estimate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate_defaults: Option<HarnessEstimateDefaults>,
    /// Names of the environment variables this CLI reads to find the user's own sign-in. Names
    /// only. Passed on to this CLI's runs in every project, a strict one included. `None`: none
    /// are known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_env_names: Option<Vec<String>>,
    /// Environment variables that make this CLI bill another account than the user's plan (an
    /// API key that bills per token). Held back from this CLI's runs unless the project ticks
    /// the name. `None`: none are known, so its runs are held to every name any CLI declares;
    /// an empty list: it reads none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_env_vars: Option<Vec<BillingEnvVar>>,
    /// How the user says this CLI's runs are paid (FTR-PRICING). Left out, it is `Auto`: read
    /// from each run's billing variables. A word, never a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_mode: Option<crate::BillingMode>,
    /// What the CLI's stream says about how a run is paid, when its class reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_signal: Option<crate::environment::BillingSignalDef>,
    /// What this CLI cannot be told to leave out of a run (its own memory, instruction files
    /// above the working folder), one plain sentence each. Shown to the user; the flags and
    /// variables that do hold something stay in the harness class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation_limits: Option<Vec<String>>,
    /// How this CLI's total for a run stands to its sub-agents' tokens. Left out, it is
    /// `NotReported`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_agent_token_accounting: Option<SubAgentTokenAccounting>,
}

impl HarnessDefinitionFile {
    /// The file's environment facts as one value. `None` when it declares none of the three.
    #[must_use]
    pub fn env_facts(&self) -> Option<HarnessEnvFacts> {
        if self.login_env_names.is_none()
            && self.billing_env_vars.is_none()
            && self.isolation_limits.is_none()
        {
            return None;
        }
        Some(HarnessEnvFacts {
            login_env_names: self.login_env_names.clone().unwrap_or_default(),
            billing_env_vars: self.billing_env_vars.clone().unwrap_or_default(),
            billing_undeclared: self.billing_env_vars.is_none(),
            isolation_limits: self.isolation_limits.clone().unwrap_or_default(),
        })
    }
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

/// Current schema version for `{FLOW_DATA_DIR}/catalog.json`.
pub const MODEL_CATALOG_OVERRIDES_SCHEMA_VERSION: u32 = 1;

/// The `output_parser` id of a harness command that lists the CLI's models, one id per row in
/// the first column of a table. `POST /api/catalog/refresh` runs that command.
pub const MODEL_LIST_OUTPUT_PARSER: &str = "models";

/// Where a model entry in the merged harness catalog originated.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum CatalogEntryProvenance {
    #[default]
    Shipped,
    Cli,
    User,
}

/// Authentication state reported by probing a local CLI harness.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum LoginProbeStatus {
    LoggedIn,
    LoggedOut,
    #[default]
    Unknown,
}

/// One model entry in an effective merged harness catalog, tagged with its provenance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CatalogModelEntry {
    pub model: HarnessModelDef,
    pub provenance: CatalogEntryProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
}

/// Persisted CLI-refreshed snapshot and user overrides for a single harness.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CatalogHarnessEntry {
    pub harness_id: HarnessId,
    #[serde(default)]
    pub cli_models: Vec<HarnessModelDef>,
    #[serde(default)]
    pub user_overrides: Vec<HarnessModelDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_model_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub refreshed_at_utc_ms: Option<i64>,
    /// Never stored: `PUT /api/catalog` refuses it (sign-in state comes from `GET /api/harnesses`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_status: Option<LoginProbeStatus>,
    /// Never stored: `PUT /api/catalog` refuses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_version: Option<String>,
}

/// One harness's effective catalog as the daemon's catalog rules compute it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct MergedHarnessCatalog {
    /// Shipped, CLI and user models merged by id, removed ones marked.
    pub entries: Vec<CatalogModelEntry>,
    /// Replacements to suggest for a model that is no longer listed: the default model first,
    /// then the other active models in catalog order.
    pub suggestions: Vec<String>,
}

/// Persistent catalog override & CLI snapshot store (`{FLOW_DATA_DIR}/catalog.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ModelCatalogOverridesFile {
    pub schema_version: u32,
    #[serde(default)]
    pub harnesses: BTreeMap<HarnessId, CatalogHarnessEntry>,
    /// Set by the daemon on `GET`/`PUT /api/catalog` responses: the merged catalog of every
    /// registered harness. Never stored; `PUT` drops it before writing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<BTreeMap<HarnessId, MergedHarnessCatalog>>,
}

impl Default for ModelCatalogOverridesFile {
    fn default() -> Self {
        Self {
            schema_version: MODEL_CATALOG_OVERRIDES_SCHEMA_VERSION,
            harnesses: BTreeMap::new(),
            merged: None,
        }
    }
}

/// One added or removed model entry recorded in a [`CatalogRefreshDiff`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CatalogDiffModelEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<HarnessId>,
    pub model: HarnessModelDef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<CatalogEntryProvenance>,
}

/// One modified model entry recorded in a [`CatalogRefreshDiff`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CatalogModelChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<HarnessId>,
    pub before: HarnessModelDef,
    pub after: HarnessModelDef,
}

/// Classification of catalog changes produced by a CLI model refresh.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct CatalogRefreshDiff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<HarnessId>,
    pub added: Vec<CatalogDiffModelEntry>,
    pub changed: Vec<CatalogModelChange>,
    pub removed: Vec<CatalogDiffModelEntry>,
}

/// Advisory warning emitted when an agent references a model missing from its harness catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RemovedModelWarning {
    pub agent_id: String,
    pub agent_name: String,
    pub harness_id: HarnessId,
    pub missing_model: String,
    pub suggested_replacements: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults_json(m_tokens_max: u64, ratio: f64) -> String {
        let size = r#"{"duration_secs":{"min":60,"max":600},"tokens":{"min":1000,"max":9000}}"#;
        format!(
            r#"{{"s":{size},"m":{{"duration_secs":{{"min":60,"max":600}},"tokens":{{"min":5000,"max":{m_tokens_max}}}}},"l":{size},"integration":{size},"cache_read_ratio":{ratio}}}"#
        )
    }

    #[test]
    fn estimate_defaults_load_only_with_ordered_ranges_and_a_ratio_in_0_to_1() {
        let cases: [(String, Option<&str>); 5] = [
            (defaults_json(9000, 0.6), None),
            // A key a newer app added is ignored.
            (
                defaults_json(9000, 0.6).replacen('{', r#"{"newer_key":1,"#, 1),
                None,
            ),
            (defaults_json(9000, 1.0), None),
            (defaults_json(4000, 0.6), Some("estimate_defaults.m.tokens")),
            (
                defaults_json(9000, 1.5),
                Some("estimate_defaults.cache_read_ratio"),
            ),
        ];
        for (json, want_err) in cases {
            let parsed = serde_json::from_str::<HarnessEstimateDefaults>(&json);
            match (parsed, want_err) {
                (Ok(_), None) => {}
                (Err(err), Some(field)) => assert!(err.to_string().contains(field), "{err}"),
                (other, want) => panic!("{json}: got {other:?}, wanted error {want:?}"),
            }
        }
    }

    #[test]
    fn a_harness_file_without_estimate_defaults_still_loads() -> Result<(), serde_json::Error> {
        let file: HarnessDefinitionFile = serde_json::from_str(
            r#"{"schema_version":1,"harness_id":"claude","harness_class":"ClaudeCodeHarness",
                "display_name":"Claude Code","binary_name":"claude","commands":[],"models":[]}"#,
        )?;
        assert_eq!(file.estimate_defaults, None);
        Ok(())
    }

    #[test]
    fn a_harness_file_declares_how_its_total_stands_to_its_sub_agents()
    -> Result<(), serde_json::Error> {
        use SubAgentTokenAccounting as A;
        let cases = [
            (
                r#","sub_agent_token_accounting":"included_in_parent""#,
                Some(A::IncludedInParent),
            ),
            (
                r#","sub_agent_token_accounting":"added_separately""#,
                Some(A::AddedSeparately),
            ),
            (
                r#","sub_agent_token_accounting":"not_reported""#,
                Some(A::NotReported),
            ),
            ("", None),
        ];
        for (key, want) in cases {
            let json = format!(
                r#"{{"schema_version":1,"harness_id":"x","harness_class":"X","display_name":"X",
                    "binary_name":"x","commands":[],"models":[]{key}}}"#
            );
            let file: HarnessDefinitionFile = serde_json::from_str(&json)?;
            assert_eq!(file.sub_agent_token_accounting, want, "{key}");
            // A file that leaves it out is written back without it, and reads as not reported.
            let back = serde_json::to_string(&file)?;
            assert_eq!(
                back.contains("sub_agent_token_accounting"),
                want.is_some(),
                "{back}"
            );
            let read = file.sub_agent_token_accounting.unwrap_or_default();
            assert_eq!(read, want.unwrap_or(A::NotReported));
        }
        let unknown = r#"{"schema_version":1,"harness_id":"x","harness_class":"X","display_name":"X",
            "binary_name":"x","commands":[],"models":[],"sub_agent_token_accounting":"doubled"}"#;
        assert!(serde_json::from_str::<HarnessDefinitionFile>(unknown).is_err());
        Ok(())
    }
}

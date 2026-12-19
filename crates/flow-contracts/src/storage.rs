//! Storage compatibility contracts: the version header stamped on what the app stores, and the
//! versioned on-disk shape of the app settings file.
//!
//! Every stored JSON shape keeps the keys it does not know in an `extra` map
//! ([`UnknownKeys`]), so a file written by a newer version survives a read and write by an older
//! one. The map is Rust-only (`#[specta(skip)]`): the UI never sees or edits unknown keys.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::AppSettings;

/// The `schema_version` of a flow file (`flows/<id>.json`, `flow-templates/<id>.json`) this app
/// reads and writes.
pub const FLOW_FILE_SCHEMA_VERSION: u32 = 1;
/// The `schema_version` of an agent file (`agents/<id>.json`) this app reads and writes.
pub const AGENT_FILE_SCHEMA_VERSION: u32 = 1;
/// The `schema_version` of a session template file (`session-templates/<id>.json`).
pub const SESSION_TEMPLATE_FILE_SCHEMA_VERSION: u32 = 1;
/// The `schema_version` of a project settings file (`<workspace>/.prometheon/settings.json`).
pub const PROJECT_SETTINGS_SCHEMA_VERSION: u32 = 1;
/// The `schema_version` of the app settings file (`{data_dir}/settings.json`).
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Keys of a stored JSON object that this version of the app does not know, kept as they were.
pub type UnknownKeys = BTreeMap<String, serde_json::Value>;

/// What wrote a stored file or database: a newer `schema_version` than the app knows is refused,
/// an older one is upgraded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StorageVersionHeader {
    pub schema_version: u32,
    /// The app version that last wrote it. Missing for data written before storage was
    /// versioned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(flatten, skip_serializing_if = "BTreeMap::is_empty")]
    #[specta(skip)]
    pub extra: UnknownKeys,
}

/// `{data_dir}/settings.json` as it is on disk: the version header beside the [`AppSettings`]
/// keys, in one flat object. It wraps `AppSettings` (whose shape does not change) rather than
/// being a second settings file. Both header fields are optional, so a file written before
/// storage was versioned still loads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DaemonSettingsFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    /// When the last emergency stop held triggers back, kept until the person turns them on
    /// again, so a restart keeps them held. No settings write names it: only the emergency stop
    /// sets it and only turning triggers on again removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub triggers_held_since_utc_ms: Option<i64>,
    #[serde(flatten)]
    pub settings: AppSettings,
    #[serde(flatten, skip_serializing_if = "BTreeMap::is_empty")]
    #[specta(skip)]
    pub extra: UnknownKeys,
}

#[cfg(test)]
mod tests {
    use serde::{Serialize, de::DeserializeOwned};
    use serde_json::{Value, json};

    use super::*;
    use crate::{AgentConfigFile, FlowConfigFile, ProjectSettingsFile, SessionTemplateConfigFile};

    type RoundTrip = fn(&Value) -> Result<Value, serde_json::Error>;

    fn round_trip<T: Serialize + DeserializeOwned>(
        raw: &Value,
    ) -> Result<Value, serde_json::Error> {
        serde_json::to_value(serde_json::from_value::<T>(raw.clone())?)
    }

    fn with_unknown(mut raw: Value) -> Value {
        if let Some(object) = raw.as_object_mut() {
            object.insert("future_key".into(), json!({ "nested": [1, "two"] }));
        }
        raw
    }

    #[test]
    fn header_and_settings_file_keep_their_versions_and_unknown_keys()
    -> Result<(), serde_json::Error> {
        let header = json!({ "schema_version": 3, "app_version": "0.4.0", "future_key": true });
        assert_eq!(round_trip::<StorageVersionHeader>(&header)?, header);

        let cases = [
            json!({}),
            json!({ "schema_version": 2, "app_version": "0.4.0", "stall_warn_minutes": 7 }),
            json!({ "stall_stop_minutes": 30, "future_key": { "a": 1 }, "other": "x" }),
        ];
        for raw in cases {
            assert_eq!(round_trip::<DaemonSettingsFile>(&raw)?, raw, "{raw}");
        }
        let file: DaemonSettingsFile = serde_json::from_value(
            json!({ "schema_version": 2, "stall_warn_minutes": 7, "x": 1 }),
        )?;
        assert_eq!(file.schema_version, Some(2));
        assert_eq!(file.settings.stall_warn_minutes_or_default().get(), 7);
        assert_eq!(file.extra.get("x"), Some(&json!(1)));
        Ok(())
    }

    #[test]
    fn config_files_keep_unknown_keys_across_round_trips() -> Result<(), serde_json::Error> {
        let agent: Value = serde_json::from_str(include_str!(
            "../../../definitions/agents/agt_cli_claude.json"
        ))?;
        let flow: Value = serde_json::from_str(include_str!(
            "../../../definitions/flows/tpl_code_qa_loop.json"
        ))?;
        let session: Value = serde_json::from_str(include_str!(
            "../../../definitions/sessions/tpl_session_software_factory.json"
        ))?;
        let project = json!({ "schema_version": 1, "env_names": ["HOME"] });
        let cases: [(&str, Value, RoundTrip); 4] = [
            ("agent", agent, round_trip::<AgentConfigFile>),
            ("flow", flow, round_trip::<FlowConfigFile>),
            ("session", session, round_trip::<SessionTemplateConfigFile>),
            ("project", project, round_trip::<ProjectSettingsFile>),
        ];
        for (name, raw, round) in cases {
            let raw = with_unknown(raw);
            let back = round(&raw)?;
            assert_eq!(back.get("future_key"), raw.get("future_key"), "{name}");
            assert_eq!(round(&back)?, back, "{name}");
        }
        Ok(())
    }
}

//! Plugin platform contracts (EPC-024): the parts of manifest v2, the install record, the trust
//! review, compatibility, enablement and the surfaces the host draws from plugin data.
//!
//! Types only: no logic, no I/O. The pure checks live in `flow-engine` (`plugin_manifest`).
//!
//! Zero credentials (HC2): no type here holds a secret value. Every environment entry is a
//! variable NAME that the manifest validator checks as an identifier (`[A-Za-z_][A-Za-z0-9_]*`);
//! values come from the user's own environment at run time and are never stored. A plugin's
//! runtime data lives only in `WorkspacePaths::plugin_data_dir` (HC8).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{Blake3Hash, LibrarySourceId};

/// The host's plugin API version. Raised only on a breaking change; a plugin declares the range
/// it supports in `PrometheonPluginManifest::host_api`.
pub const PLUGIN_HOST_API_VERSION: u32 = 1;

/// The range of host plugin API versions a plugin supports, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginHostApiRange {
    pub min: u32,
    pub max: u32,
}

/// What a plugin declares it does, shown to the user as a trust review before install.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginPermissions {
    /// Commands the plugin runs (program names, not command lines with user text).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<String>,
    /// Names of environment variables it reads. Names only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads_env: Vec<String>,
    /// Where it writes: its own data folder, or named workspace folders (relative paths).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_hosts: Vec<String>,
    /// Host grants it uses, such as `brain_write`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses_grants: Vec<String>,
    /// It starts CLI runs, which spend the user's CLI subscription quota.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spends_quota: bool,
}

/// What a plugin adds to the host while it is on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginContributions {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<PluginSurfaceDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginActionDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_providers: Vec<PluginContextProviderDef>,
    /// JSON files under the plugin's data folder the host may read for surfaces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_globs: Vec<String>,
    /// Definition files (relative to the plugin folder) layered between the shipped
    /// definitions and the user's while the plugin is on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_templates: Vec<String>,
}

/// A tool the user runs from a surface by an explicit click.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginActionDef {
    pub id: String,
    pub label: String,
    /// The plugin's MCP tool the action calls.
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Bound of one call (30 s when missing, 600 s at most).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u32>,
}

/// A tool the host may call at run start to pin context into a prompt, for agents or steps that
/// chose it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginContextProviderDef {
    pub id: String,
    pub label: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

/// Where the host places a declared surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginSlot {
    AppPage,
    ProjectSection,
    SessionViewSection,
    InspectorPanel,
    AgentSection,
}

/// The nine fixed session views, for a `SessionViewSection` surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginSessionView {
    Summary,
    Turn,
    Board,
    Plan,
    Graph,
    Usage,
    Assets,
    Timeline,
    Replay,
}

/// The kind of view a surface draws; its data file holds a `PluginViewData` of that kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginViewKind {
    Table,
    KeyValue,
    Cards,
    Text,
    Diff,
    Trace,
    Graph,
}

/// A screen the host draws from data the plugin writes as JSON in its data folder. No plugin
/// UI code is ever loaded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginSurfaceDef {
    pub id: String,
    pub title: String,
    pub slot: PluginSlot,
    pub view: PluginViewKind,
    /// File relative to the plugin's data folder, matched by one of `data_globs`.
    pub data_file: String,
    /// The session view the section goes in; only for `SessionViewSection`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_view: Option<PluginSessionView>,
    /// Actions (by `PluginActionDef::id`) offered on this surface.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginKeyValue {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginViewCard {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginTraceStep {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub at_utc_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginGraphNode {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginGraphEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Typed data a surface's file holds, drawn by the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginViewData {
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<serde_json::Value>>,
    },
    KeyValue {
        entries: Vec<PluginKeyValue>,
    },
    Cards {
        cards: Vec<PluginViewCard>,
    },
    Text {
        text: String,
    },
    Diff {
        before: String,
        after: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Trace {
        steps: Vec<PluginTraceStep>,
    },
    Graph {
        nodes: Vec<PluginGraphNode>,
        edges: Vec<PluginGraphEdge>,
    },
}

/// Where the installed files of a plugin are pinned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginPin {
    /// A Git plugin at this commit.
    Commit { commit: String },
    /// A local folder plugin by the BLAKE3 hash of its files.
    ContentHash { hash: Blake3Hash },
}

/// What the plugin may do according to its manifest and its scanned files.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginTrustReview {
    pub runs: Vec<String>,
    /// Environment variable names. Names only.
    pub reads_env: Vec<String>,
    pub writes: Vec<String>,
    pub network_hosts: Vec<String>,
    pub uses_grants: Vec<String>,
    pub spends_quota: bool,
    /// Script files found in the plugin folder (relative paths).
    pub script_files: Vec<String>,
}

/// How a new trust review differs from the approved one. `widens` is true when anything was
/// added, which needs a new approval.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginTrustDiff {
    pub added: PluginTrustReview,
    pub removed: PluginTrustReview,
    pub widens: bool,
}

/// Whether the user approved what the plugin may do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginApproval {
    /// Installed or updated, and waiting for the user to approve the trust review.
    Pending,
    Approved {
        review: PluginTrustReview,
        #[specta(type = specta_typescript::Number)]
        approved_at_utc_ms: i64,
    },
}

/// One installed plugin, kept in `{FLOW_DATA_DIR}/library-sources.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstalledPluginRecord {
    pub plugin_id: String,
    pub source_id: LibrarySourceId,
    pub version: String,
    pub pin: PluginPin,
    pub approval: PluginApproval,
    /// Turned on for the whole app. Installed plugins are off until a layer turns them on.
    pub app_enabled: bool,
    /// The pin before the last update, kept for rollback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_pin: Option<PluginPin>,
}

/// Why a plugin cannot be turned on in this host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum PluginIncompatibility {
    UnsupportedSchemaVersion { schema_version: u32 },
    HostApiOutOfRange { min: u32, max: u32, host: u32 },
    UnknownHostModule { host_module: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginCompatibility {
    Compatible,
    Incompatible { reason: PluginIncompatibility },
}

/// A plugin's state as the plugin list shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    NeedsApproval,
    Incompatible,
    Off,
    On,
}

/// Where a plugin can be turned on or off, from the least to the most specific.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginLayer {
    App,
    Project,
    Agent,
    FlowNode,
    Session,
}

/// Where a plugin setting can be changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginSettingScope {
    App,
    Project,
    Agent,
}

/// One layer's change to one plugin. A field left out is inherited from the layer below.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<BTreeMap<String, serde_json::Value>>,
}

/// A plugin with every layer applied, for one run or screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct EffectivePlugin {
    pub plugin_id: String,
    pub enabled: bool,
    /// The layer that decided `enabled`; `None` when no layer set it (off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deciding_layer: Option<PluginLayer>,
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Permission settings forced to their safe value (consult and trial runs).
    pub forced_safe_keys: Vec<String>,
}

/// Why the host called a plugin tool. The host calls a plugin only in these cases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginInvocationKind {
    Action,
    ContextProvider,
    ToolRelay,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PluginToolOutcome {
    Ok { output: serde_json::Value },
    Failed { message: String },
    TimedOut,
    OutputTooLarge,
}

/// The recorded result of one bounded host-to-plugin call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginToolResult {
    pub plugin_id: String,
    pub tool: String,
    pub invocation: PluginInvocationKind,
    #[serde(flatten)]
    pub outcome: PluginToolOutcome,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentOverride, LibrarySourcesConfigFile, PrometheonPluginManifest};
    use serde_json::{Value, json};

    fn round_trip<T: Serialize + for<'de> Deserialize<'de>>(input: &Value) -> Option<Value> {
        let parsed: T = serde_json::from_value(input.clone()).ok()?;
        serde_json::to_value(parsed).ok()
    }

    #[test]
    fn manifests_v1_and_v2_round_trip_unchanged() {
        let shipped: Value = serde_json::from_str(include_str!(
            "../../../plugins/graph-rag/prometheon-plugin.json"
        ))
        .unwrap_or(Value::Null);
        let mut v2 = shipped.clone();
        if let Some(m) = v2.as_object_mut() {
            m.insert("schema_version".into(), json!(2));
            m.insert("host_api".into(), json!({ "min": 1, "max": 1 }));
            m.insert(
                "permissions".into(),
                json!({ "runs": ["node"], "reads_env": ["HOME"], "writes": ["docs"],
                        "network_hosts": ["example.org"], "uses_grants": ["brain_write"],
                        "spends_quota": true }),
            );
            m.insert(
                "contributes".into(),
                json!({
                    "surfaces": [{ "id": "s", "title": "S", "slot": "session_view_section",
                                   "view": "graph", "data_file": "g.json",
                                   "session_view": "plan", "actions": ["a"] }],
                    "actions": [{ "id": "a", "label": "A", "tool": "t", "timeout_seconds": 30 }],
                    "context_providers": [{ "id": "c", "label": "C", "tool": "t", "max_tokens": 500 }],
                    "data_globs": ["*.json"], "agents": ["agents/a.json"],
                    "flows": ["flows/f.json"], "session_templates": ["sessions/s.json"]
                }),
            );
            m.insert("host_module".into(), json!("knowledge"));
            m.insert("ui_module".into(), json!("knowledge"));
        }
        for manifest in [shipped, v2] {
            assert!(manifest.is_object());
            assert_eq!(
                round_trip::<PrometheonPluginManifest>(&manifest),
                Some(manifest)
            );
        }
    }

    #[test]
    fn setting_fields_accept_number_enum_options_scopes_and_permission() {
        let cases = [
            json!({ "key": "k", "label": "K", "field_type": "number", "default_value": 0.5,
                    "min": 0, "max": 1, "scopes": ["app", "project", "agent"] }),
            json!({ "key": "m", "label": "M", "field_type": "enum", "default_value": "a",
                    "options": ["a", "b"], "permission": true }),
        ];
        for field in cases {
            assert_eq!(round_trip::<crate::PluginSettingField>(&field), Some(field));
        }
    }

    #[test]
    fn plugin_records_and_view_data_round_trip() {
        let review = json!({ "runs": ["node"], "reads_env": ["HOME"], "writes": [],
                             "network_hosts": [], "uses_grants": [], "spends_quota": false,
                             "script_files": ["server.mjs"] });
        let record = json!({
            "plugin_id": "p", "source_id": "src", "version": "1.0.0",
            "pin": { "kind": "commit", "commit": "abc" },
            "approval": { "status": "approved", "review": review, "approved_at_utc_ms": 1 },
            "app_enabled": false,
            "previous_pin": { "kind": "content_hash", "hash": "h" }
        });
        let incompatible = json!({ "status": "incompatible",
            "reason": { "reason": "host_api_out_of_range", "min": 2, "max": 3, "host": 1 } });
        let effective = json!({ "plugin_id": "p", "enabled": true, "deciding_layer": "flow_node",
            "settings": { "k": 1 }, "forced_safe_keys": ["allow_write"] });
        let result = json!({ "plugin_id": "p", "tool": "t", "invocation": "action",
            "outcome": "ok", "output": { "n": 1 }, "duration_ms": 12 });
        assert_eq!(round_trip::<InstalledPluginRecord>(&record), Some(record));
        assert_eq!(
            round_trip::<PluginCompatibility>(&incompatible),
            Some(incompatible)
        );
        assert_eq!(round_trip::<EffectivePlugin>(&effective), Some(effective));
        assert_eq!(round_trip::<PluginToolResult>(&result), Some(result));
        for data in [
            json!({ "kind": "table", "columns": ["a"], "rows": [[1]] }),
            json!({ "kind": "key_value", "entries": [{ "label": "a", "value": "b" }] }),
            json!({ "kind": "cards", "cards": [{ "title": "t" }] }),
            json!({ "kind": "text", "text": "x" }),
            json!({ "kind": "diff", "before": "a", "after": "b" }),
            json!({ "kind": "trace", "steps": [{ "label": "s", "at_utc_ms": 3 }] }),
            json!({ "kind": "graph", "nodes": [{ "id": "n", "label": "N" }],
                    "edges": [{ "from": "n", "to": "n" }] }),
        ] {
            assert_eq!(round_trip::<PluginViewData>(&data), Some(data));
        }
    }

    #[test]
    fn agent_override_and_sources_file_gain_optional_plugin_fields() {
        let cases = [
            (json!({}), true),
            (
                json!({ "plugins": { "p": { "enabled": true, "settings": { "k": 2 } } } }),
                true,
            ),
            (
                json!({ "schema_version": 1, "sources": [], "local_mcp_servers": [],
                     "plugin_settings": {} }),
                false,
            ),
            (
                json!({ "schema_version": 1, "sources": [], "local_mcp_servers": [],
                     "plugin_settings": {}, "installed_plugins": [] }),
                false,
            ),
        ];
        for (input, is_override) in cases {
            let out = if is_override {
                round_trip::<AgentOverride>(&input)
            } else {
                round_trip::<LibrarySourcesConfigFile>(&input)
            };
            assert_eq!(out, Some(input));
        }
    }
}

//! Library & open plugin contracts (HC2 zero-credential, HC8 workspace-scoped runtime data).

use crate::{
    HarnessId, InstalledPluginRecord, PluginContributions, PluginHostApiRange, PluginHostModuleId,
    PluginPermissions, PluginSettingScope, impl_branded_id,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::{collections::BTreeMap, fmt};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LibrarySourceId(pub String);
impl_branded_id!(LibrarySourceId);
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LibraryItemId(pub String);
impl_branded_id!(LibraryItemId);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LibrarySourceKind {
    GitHub,
    LocalFolder,
    LocalMcp,
    BuiltinPlugin,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LibraryItemKind {
    Skill,
    McpServer,
    Plugin,
    Command,
    Rule,
    AgentTemplate,
    CustomAgent,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LibrarySupportLevel {
    Native,
    PromptFallback,
    None,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
pub enum LibraryWarningKind {
    RunsLocalProcess,
    ContainsScripts,
    UnsupportedHooks,
    UnsupportedForeignAdapter,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginCapabilityKind {
    McpTools,
    Skill,
    Commands,
    InspectorTrace,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginSettingFieldType {
    String,
    Integer,
    Boolean,
    Number,
    Enum,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginSettingField {
    pub key: String,
    pub label: String,
    pub field_type: PluginSettingFieldType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Bounds of `Integer` and `Number` fields; fractions are kept as written.
    #[specta(type = Option<specta_typescript::Number>)]
    pub min: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max: Option<serde_json::Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Allowed values of an `Enum` field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    /// Where the setting can be changed; every scope when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<PluginSettingScope>>,
    /// A permission setting: `default_value` is its safe value, which it starts at and is
    /// forced to on consult and trial runs. Requires `default_value` (PLUGMAN-02 refuses the
    /// manifest otherwise); the trust review lists permission settings with their safe values.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub permission: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginMcpServerDef {
    pub command: String,
    pub args: Vec<String>,
    pub transport: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginInspectorTraceDef {
    pub label: String,
    pub relative_glob: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PrometheonPluginManifest {
    pub schema_version: u32,
    pub plugin_id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Typed, so an unknown capability fails this parse: the PLUGMAN-02 validator reads the raw
    /// capability strings first and reports `PluginIncompatibility::UnknownCapability`.
    pub capabilities: Vec<PluginCapabilityKind>,
    pub env_names: Vec<String>,
    pub settings_schema: Vec<PluginSettingField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_server: Option<PluginMcpServerDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspector_trace: Option<PluginInspectorTraceDef>,
    // Schema v2 (every field optional, so a v1 manifest stays valid).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_api: Option<PluginHostApiRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<PluginPermissions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contributes: Option<PluginContributions>,
    /// First-party only: a feature compiled into the daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_module: Option<PluginHostModuleId>,
    /// First-party only: a screen module compiled into the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_module: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LocalMcpServerConfig {
    pub id: LibraryItemId,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env_names: Vec<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one_at_a_time: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LibrarySourceRecord {
    pub id: LibrarySourceId,
    pub kind: LibrarySourceKind,
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpath: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_commit: Option<String>,
    pub enabled_item_ids: Vec<LibraryItemId>,
    #[specta(type = specta_typescript::Number)]
    pub added_at_utc_ms: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LibrarySourcesConfigFile {
    pub schema_version: u32,
    pub sources: Vec<LibrarySourceRecord>,
    pub local_mcp_servers: Vec<LocalMcpServerConfig>,
    pub plugin_settings: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_plugins: Option<Vec<InstalledPluginRecord>>,
}
impl Default for LibrarySourcesConfigFile {
    fn default() -> Self {
        Self {
            schema_version: 1,
            sources: Vec::new(),
            local_mcp_servers: Vec::new(),
            plugin_settings: BTreeMap::new(),
            installed_plugins: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LibraryCliSupport {
    pub harness_id: HarnessId,
    pub level: LibrarySupportLevel,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LibraryScannedItem {
    pub id: LibraryItemId,
    pub source_id: LibrarySourceId,
    pub kind: LibraryItemKind,
    pub name: String,
    pub description: String,
    pub rel_path: String,
    pub env_names: Vec<String>,
    pub warnings: Vec<LibraryWarningKind>,
    pub enabled: bool,
    pub usage_count: u32,
    pub cli_support: Vec<LibraryCliSupport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_manifest: Option<PrometheonPluginManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_preview: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LibraryScanPreview {
    pub source_location: String,
    pub kind: LibrarySourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalized_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpath: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_commit: Option<String>,
    pub items: Vec<LibraryScannedItem>,
    pub warnings: Vec<LibraryWarningKind>,
    pub truncated: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PreviewLibrarySourceRequest {
    pub location: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstallLibrarySourceRequest {
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_commit: Option<String>,
    pub selected_item_ids: Vec<LibraryItemId>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateLibrarySourceRequest {
    pub apply: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LibraryUpdateDiff {
    pub source_id: LibrarySourceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_commit: Option<String>,
    pub added: Vec<LibraryScannedItem>,
    pub removed_ids: Vec<LibraryItemId>,
    pub unchanged_count: u32,
}

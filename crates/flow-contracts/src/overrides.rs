//! Scoped agent overrides and project settings (IMPLEMENTATION_PLAN.md §2.4).
//!
//! An agent is defined once. A flow node, a project and a session may each change some of its
//! settings without copying it. Each of those changes is an [`AgentOverride`]; the pure
//! function `resolve_agent` in `flow-engine` folds the layers into a [`ResolvedAgent`] that
//! also says which layer every setting came from.
//!
//! This module holds types only. No logic, no I/O.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, AssetFolder, CommitAuthorMode, DeliveryPolicy, EffortId, FallbackList, FlowId,
    HarnessId, InvocationBudgets, LibraryItemId, NodeId, OutputContract, PluginId, PluginOverride,
    ToolPermissions,
};

/// Where a setting can be changed, from the least to the most specific. A more specific layer
/// wins.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum OverrideLayer {
    Agent,
    FlowNode,
    ProjectAllAgents,
    Project,
    Session,
}

/// Whether an agent picks up its earlier conversation or starts clean each time it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ContextMode {
    Resume,
    #[default]
    Fresh,
}

/// One layer's changes to an agent. A field left out is inherited from the layer below; a
/// field that is present replaces the value below it, lists included. The one exception is
/// the project-wide `ProjectSettingsFile::env_names`, which is added to every agent's list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// The agent's task prompt. On a flow node this is what the node asks of its agent in
    /// that step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolPermissions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_agents: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items_added: Option<Vec<LibraryItemId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items_removed: Option<Vec<LibraryItemId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brain_write: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budgets: Option<InvocationBudgets>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_models: Option<Vec<String>>,
    /// Typed fallbacks, replacing the layer below's list (at most three).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallbacks: Option<FallbackList>,
    /// Whether the agent may move to a fallback while it judges (gates are held by default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_when_judging: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_mode: Option<ContextMode>,
    /// Names of environment variables the agent's process keeps even when the app's
    /// environment filter would hide them from agents. Names only: the values come from the
    /// user's own environment when the run starts and are never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Plugins this layer turns on or off, or whose settings it changes, by plugin id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<BTreeMap<PluginId, PluginOverride>>,
    /// Where an asset worker puts its files, in place of its own `output_path`. May name
    /// `{way}`, `{card}`, `{round}` and `{agent}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_output_path: Option<AssetFolder>,
}

/// The layer each setting of a resolved agent came from. One field per setting an
/// [`AgentOverride`] can change, so adding a setting cannot leave its origin out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SettingOrigins {
    pub model: OverrideLayer,
    pub effort: OverrideLayer,
    pub system_prompt: OverrideLayer,
    pub main_prompt: OverrideLayer,
    pub tools: OverrideLayer,
    pub budgets: OverrideLayer,
    pub fallback_models: OverrideLayer,
    pub context_mode: OverrideLayer,
    pub env_names: OverrideLayer,
}

/// An agent with every layer applied: what actually runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ResolvedAgent {
    pub agent_id: AgentId,
    pub harness_id: HarnessId,
    pub name: String,
    /// `None` means the CLI's own default model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `None` when no layer set an effort, or when the resolved model does not list the
    /// effort that was inherited: an effort is only kept if the model accepts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    pub system_prompt: String,
    pub main_prompt: String,
    pub output_contract: OutputContract,
    pub tools: ToolPermissions,
    pub budgets: InvocationBudgets,
    pub fallback_models: Vec<String>,
    pub context_mode: ContextMode,
    pub env_names: Vec<String>,
    pub origins: SettingOrigins,
}

/// A project's change to one agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ProjectAgentOverride {
    pub agent_id: AgentId,
    pub changes: AgentOverride,
}

/// A flow node a project has switched off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DisabledNodeRef {
    pub flow_id: FlowId,
    pub node_id: NodeId,
}

/// `<workspace>/.prometheon/settings.json` (`WorkspacePaths::settings_file`): what a project
/// changes about the agents and flows it uses, and its own defaults. Every field is optional
/// and a missing file means no changes. The file does not name its project: the folder it is
/// in does, so a copied project folder keeps working as a project of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct ProjectSettingsFile {
    /// Left out by hand-written files; read as the first version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_overrides: Option<Vec<ProjectAgentOverride>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_nodes: Option<Vec<DisabledNodeRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_policy: Option<DeliveryPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_author_mode: Option<CommitAuthorMode>,
    /// Keep the session's documents of record (spec, plan, summaries) in the repository.
    /// Off when missing, so a session leaves nothing in the repository but the work itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_of_record: Option<bool>,
    /// Folder inside the repository for those documents, when they are kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_folder: Option<String>,
    /// The linked folder (`LinkedFolder::id`) those documents go to; the first writable linked
    /// folder when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_folder_id: Option<String>,
    /// Names of environment variables every agent of this project keeps (see
    /// `AgentOverride::env_names`), added to each agent's own list. Names only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_names: Option<Vec<String>>,
    /// Legacy input (plugin v1): plugins this project turned on. Read, never written by v2
    /// routes; `plugins` replaces it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enabled_plugins: Vec<String>,
    /// Legacy input (plugin v1): settings by plugin id. `plugins` replaces it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_settings: BTreeMap<String, serde_json::Value>,
    /// Keys this version does not know, kept as they were (Rust-only).
    #[serde(flatten, skip_serializing_if = "crate::storage::UnknownKeys::is_empty")]
    #[specta(skip)]
    pub extra: crate::storage::UnknownKeys,
    /// This project's change to each plugin (turn it on or off, settings, context providers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<BTreeMap<PluginId, PluginOverride>>,
    /// What the project's processes inherit of the user's environment. Names and name patterns
    /// only. `None`: the default policy (not strict, no rules, nothing ticked). Written by
    /// `PUT /api/projects/{id}/environment`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<crate::environment::ProjectEnvPolicy>,
    /// The user's answers to each plugin's host grants for this project (D-093); they win over
    /// the answers for the whole app. Written only by `PUT /api/plugins/{id}/grants`. It is not
    /// part of `plugins`, which agents, flows and sessions also carry: no definition file can
    /// give a grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_grants: Option<BTreeMap<PluginId, Vec<crate::PluginGrantSetting>>>,
}

/// Origin and harness-support status for a single resolved agent setting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FieldProvenance {
    pub layer: OverrideLayer,
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported_reason: Option<String>,
}

/// Effective agent settings across Agent, FlowNode, ProjectAllAgents, Project, and Session layers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ResolvedAgentSettings {
    pub agent_id: AgentId,
    pub provider: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub temperature: Option<f64>,
    pub system_prompt: String,
    pub main_prompt: String,
    pub tools: ToolPermissions,
    pub sub_agents: bool,
    pub library_item_ids: Vec<LibraryItemId>,
    pub knowledge_enabled: bool,
    pub brain_write: bool,
    pub budgets: InvocationBudgets,
    pub fallback_models: Vec<String>,
    pub context_mode: ContextMode,
    pub env_names: Vec<String>,
    pub enabled: bool,
    pub runnable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_runnable_reason: Option<String>,
    /// An asset worker's output path; its layer is `provenance["asset_output_path"]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_output_path: Option<AssetFolder>,
    pub provenance: BTreeMap<String, FieldProvenance>,
}

/// Severity classification for disabling a flow node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DisabledImpactSeverity {
    NoEffect,
    ChangesFlow,
    BreaksFlow,
}

/// Graph validation and downstream-impact report for a disabled node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DisabledNodeEffect {
    pub node_id: NodeId,
    pub severity: DisabledImpactSeverity,
    pub summary: String,
    pub affected_downstream: Vec<NodeId>,
    pub validation_errors: Vec<String>,
}

/// Persisted workspace-scoped agent override row (`__all__` or per-agent).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ProjectAgentOverrideRow {
    pub scope_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    pub override_patch: AgentOverride,
    pub revision: u32,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

/// Workspace-scoped project overrides payload returned by the daemon API.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct ProjectAgentOverridesResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_agents: Option<ProjectAgentOverrideRow>,
    pub agent_overrides: Vec<ProjectAgentOverrideRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolved_agents: Vec<ResolvedAgentSettings>,
}

/// One scoped override update for `PUT /api/projects/{id}/agent-overrides`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ProjectAgentOverrideUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    pub override_patch: AgentOverride,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u32>,
    #[serde(default)]
    pub replace: bool,
}

/// Request payload for `PUT /api/projects/{id}/agent-overrides`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct UpsertProjectAgentOverridesRequest {
    pub updates: Vec<ProjectAgentOverrideUpdate>,
}

/// Request payload for `POST /api/flows/{id}/disabled-effects`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PredictDisabledEffectsRequest {
    pub disabled_node_ids: Vec<NodeId>,
}

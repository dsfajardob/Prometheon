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
    AgentId, CommitAuthorMode, DeliveryPolicy, EffortId, FlowId, HarnessId, InvocationBudgets,
    NodeId, OutputContract, ToolPermissions,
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// The agent's task prompt. On a flow node this is what the node asks of its agent in
    /// that step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolPermissions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budgets: Option<InvocationBudgets>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_models: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_mode: Option<ContextMode>,
    /// Names of environment variables the agent's process keeps even when the app's
    /// environment filter would hide them from agents. Names only: the values come from the
    /// user's own environment when the run starts and are never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_names: Option<Vec<String>>,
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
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
    /// Names of environment variables every agent of this project keeps (see
    /// `AgentOverride::env_names`), added to each agent's own list. Names only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enabled_plugins: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_settings: BTreeMap<String, serde_json::Value>,
}

//! Contracts for the declarative Builder chat, draft snapshots, step history, and save previews.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentConfigFile, AgentId, FlowConfigFile, FlowId, HarnessId, TokenUsage,
    generate_prefixed_ulid, impl_branded_id,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct BuilderChatId(pub String);
impl_branded_id!(BuilderChatId);

impl BuilderChatId {
    #[must_use]
    pub fn generate() -> Self {
        Self(generate_prefixed_ulid("bch"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct BuilderDraftId(pub String);
impl_branded_id!(BuilderDraftId);

impl BuilderDraftId {
    #[must_use]
    pub fn generate() -> Self {
        Self(generate_prefixed_ulid("bdr"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct BuilderMessageId(pub String);
impl_branded_id!(BuilderMessageId);

impl BuilderMessageId {
    #[must_use]
    pub fn generate() -> Self {
        Self(generate_prefixed_ulid("bmg"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct BuilderStepId(pub String);
impl_branded_id!(BuilderStepId);

impl BuilderStepId {
    #[must_use]
    pub fn generate() -> Self {
        Self(generate_prefixed_ulid("bst"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BuilderMessageRole {
    User,
    Assistant,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderToolCallSummary {
    pub tool_name: String,
    pub summary: String,
    pub succeeded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderMessage {
    pub id: BuilderMessageId,
    pub chat_id: BuilderChatId,
    pub role: BuilderMessageRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_summaries: Vec<BuilderToolCallSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_items: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id_before: Option<BuilderStepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<TokenUsage>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderElementRationale {
    pub target_kind: String,
    pub target_id: String,
    pub rationale: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BuilderDraftAgent {
    pub agent_id: AgentId,
    pub config: AgentConfigFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<u32>,
    pub is_new: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BuilderDraftFlow {
    pub flow_id: FlowId,
    pub config: FlowConfigFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<u32>,
    pub is_new: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct BuilderDraftSnapshot {
    #[serde(default)]
    pub agents: Vec<BuilderDraftAgent>,
    #[serde(default)]
    pub flows: Vec<BuilderDraftFlow>,
    #[serde(default)]
    pub rationales: Vec<BuilderElementRationale>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BuilderDraftStep {
    pub step_id: BuilderStepId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<BuilderMessageId>,
    pub label: String,
    pub snapshot: BuilderDraftSnapshot,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BuilderDraft {
    pub id: BuilderDraftId,
    pub chat_id: BuilderChatId,
    pub current: BuilderDraftSnapshot,
    #[serde(default)]
    pub steps: Vec<BuilderDraftStep>,
    pub edited_by_hand_pending_note: bool,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderChat {
    pub id: BuilderChatId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator_agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_conversation_id: Option<String>,
    /// The CLI that `cli_conversation_id` belongs to; another CLI starts a new conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_conversation_harness_id: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_flow_id: Option<FlowId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_id: Option<BuilderDraftId>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BuilderPermissionKind {
    Shell,
    Edit,
    Web,
    PluginWriteSwitch,
    CodeNode,
    CustomProgram,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderProposedPermission {
    pub id: String,
    pub target_kind: String,
    pub target_id: String,
    pub target_name: String,
    pub permission: BuilderPermissionKind,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BuilderConflictChoice {
    Overwrite,
    SaveAsCopy,
    Skip,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderSaveConflict {
    pub target_kind: String,
    pub target_id: String,
    pub target_name: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderSavePreview {
    pub draft_id: BuilderDraftId,
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub human_summary: Vec<String>,
    pub json_diff: String,
    pub proposed_permissions: Vec<BuilderProposedPermission>,
    pub conflicts: Vec<BuilderSaveConflict>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderSaveRequest {
    pub approved_permission_ids: Vec<String>,
    #[serde(default)]
    pub conflict_resolutions: BTreeMap<String, BuilderConflictChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuilderSaveResponse {
    pub saved_agent_ids: Vec<AgentId>,
    pub saved_flow_ids: Vec<FlowId>,
}

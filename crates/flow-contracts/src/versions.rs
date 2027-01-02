//! Edit history of definitions (FTR-VERSIONS).
//!
//! A version is a copy of a definition as it was saved. Hard constraint 8 and decision D-060
//! decide where the copies live: beside the definition they belong to (the data folder for a
//! global agent or a flow, the workspace for a project agent), as at most
//! [`MAX_KEPT_VERSIONS`] files; no table is the only copy.
//!
//! Concurrency uses HTTP validators instead of fields on every type: a definition is served with
//! `ETag: "<revision>"`, a save sends `If-Match: "<revision>"`, and a save against an older
//! revision is answered 409 with a [`ConcurrencyConflictPayload`].

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, FlowGraph, FlowId, NodeId};

/// How many earlier versions of one definition are kept; older ones are removed on save.
pub const MAX_KEPT_VERSIONS: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum VersionedEntityKind {
    Agent,
    Flow,
}

/// One prompt inside a definition whose version history can be read and restored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PromptTarget {
    AgentSystemPrompt {
        agent_id: AgentId,
    },
    AgentMainPrompt {
        agent_id: AgentId,
    },
    /// The task of one agent node of a flow.
    FlowNodeTask {
        flow_id: FlowId,
        node_id: NodeId,
    },
}

/// Where a saved version came from. A save that does not say is a manual edit; versions saved
/// before origins existed carry none. A save from outside may name only a manual edit: a
/// proposal's version is written by the host's accept route, a restore by the restore route, and
/// the original by the first save of a definition that had no history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VersionOrigin {
    ManualEdit,
    LabExperiment {
        experiment_id: String,
    },
    AcceptedProposal {
        proposal_id: String,
    },
    Restore,
    /// The definition as it was before its first saved change (a shipped or plugin definition
    /// that was never saved), kept so its first text stays restorable.
    Original,
}

/// One saved version in a definition's history, newest first in lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EntityVersionSummary {
    pub revision: u32,
    #[specta(type = specta_typescript::Number)]
    pub saved_at_utc_ms: i64,
    /// One plain sentence saying what changed against the version before it.
    pub summary: String,
    /// The revision this one was restored from, when it was made by a restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_from: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<VersionOrigin>,
    /// How the asked prompt changed against the version before it, in a prompt history
    /// (`GET .../versions?prompt_target=...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_change: Option<VersionDiffEntry>,
}

/// The body of `PUT /api/flows/{id}`: the flow, and where this save comes from. Only none or
/// `manual_edit` is accepted; any other origin is answered 422 naming `origin`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct UpdateFlowRequest {
    #[serde(flatten)]
    pub graph: FlowGraph,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<VersionOrigin>,
}

/// One version with the definition as it was saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct EntityVersionDetail {
    pub version: EntityVersionSummary,
    pub definition: serde_json::Value,
}

/// One changed field between two versions. `before` or `after` is missing when the field was
/// added or removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VersionDiffEntry {
    /// A readable path of the field, for example `system_prompt` or `steps[2].name`.
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VersionDiffResponse {
    pub from: u32,
    pub to: u32,
    pub entries: Vec<VersionDiffEntry>,
}

/// A definition that was deleted and can still be put back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RecentlyDeletedItem {
    pub kind: VersionedEntityKind,
    pub id: String,
    pub name: String,
    #[specta(type = specta_typescript::Number)]
    pub deleted_at_utc_ms: i64,
}

/// The body of the 409 answer to a save against an older revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConcurrencyConflictPayload {
    pub current_revision: u32,
    /// One plain sentence saying what the other save changed.
    pub summary: String,
    pub changes: Vec<VersionDiffEntry>,
}

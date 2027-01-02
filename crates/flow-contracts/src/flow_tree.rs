//! The flow tree (TREE-01): a flow and the flows its flow steps run, as one thing.
//!
//! Which flows use which (`GET /api/flows/use-counts`), archiving a flow that others use
//! (`POST /api/flows/{id}/archive`), a flow exported with every flow it runs and imported again
//! (`GET /api/flows/{id}/export?bundle=true`, `POST /api/flows/import`), what the overview says
//! of a flow's flow steps, and a session tree as its pipeline draws it
//! (`GET /api/sessions/{id}/pipeline`). Types and limits only: the graph, the remap and the
//! routes are later rows.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    ExportSecretWarning, FlowConfigFile, FlowGraph, FlowId, FlowInterfaceDef, FrozenTreeFlow,
    HandoverRecord, ImportQuarantineReport, NodeId, OutputKind, SessionId, SessionTreeRow, StepId,
};

/// The most flows one bundle holds, the root counted.
pub const MAX_BUNDLE_FLOWS: usize = 32;
/// Past this many nodes on one canvas, the deepest open frames fold by themselves, and the
/// canvas says so.
pub const EXPANDED_PIPELINE_AUTO_FOLD_NODES: usize = 200;
/// `FlowTreeBundle::schema_version` this build writes and reads.
pub const FLOW_TREE_BUNDLE_SCHEMA_VERSION: u32 = 1;

/// A flow on the other side of a use: one that a flow runs, or one that runs it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowConsumerRef {
    pub flow_id: FlowId,
    pub name: String,
    pub is_template: bool,
    /// A flow step of the one flow names the other; `false` when only a flow in between does.
    pub direct: bool,
}

/// One row of `GET /api/flows/use-counts`: the flows a flow or template runs and those that run
/// it, at any depth, each once. A flow that uses none and is used by none has no row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowUseCountsEntry {
    pub flow_id: FlowId,
    pub uses: Vec<FlowConsumerRef>,
    pub used_by: Vec<FlowConsumerRef>,
}

/// `POST /api/flows/{id}/archive`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArchiveFlowRequest {
    /// `true` archives the flow; `false` brings it back.
    pub archived: bool,
}

/// What an archive did. A flow that others use is archived all the same: they keep running it,
/// and `used_by` names them so the person is told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ArchiveFlowResponse {
    pub flow_id: FlowId,
    /// When it was archived; missing once it is back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub archived_at_utc_ms: Option<i64>,
    pub used_by: Vec<FlowConsumerRef>,
}

/// `GET /api/flows/{id}/export?bundle=true`: a flow with every flow it runs, at any depth, each
/// once. `POST /api/flows/import` takes it as well as a single flow file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowTreeBundle {
    /// [`FLOW_TREE_BUNDLE_SCHEMA_VERSION`].
    pub schema_version: u32,
    pub root_flow_id: FlowId,
    /// Each flow before the flows that run it; the root last. At most [`MAX_BUNDLE_FLOWS`].
    pub flows: Vec<FlowConfigFile>,
    /// What the export masked, each location starting with its flow's id.
    #[serde(default)]
    pub secret_warnings: Vec<ExportSecretWarning>,
}

/// A flow of a bundle written under another id or name, since its own was taken. The flow steps
/// of the bundle that ran it run it under its new id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BundledFlowRemap {
    pub from_flow_id: FlowId,
    pub to_flow_id: FlowId,
    pub from_name: String,
    pub to_name: String,
}

/// One flow a bundled import wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BundledFlowImportEntry {
    /// The id and name it was written under.
    pub flow_id: FlowId,
    pub name: String,
    /// Missing when its own id and name were free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remap: Option<BundledFlowRemap>,
    pub quarantine: ImportQuarantineReport,
}

/// What `POST /api/flows/import` answers for a bundle: every flow was checked before any was
/// written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct BundledFlowImportResponse {
    /// The root, as written.
    pub flow: FlowGraph,
    /// In the bundle's order, the root last.
    pub flows: Vec<BundledFlowImportEntry>,
}

/// A flow step of a flow, in `FlowOverviewResponse::subflow_nodes`: the flow it runs, and what
/// that flow takes and returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowOverviewSubFlowSummary {
    pub node_id: NodeId,
    pub label: String,
    pub flow_id: FlowId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    pub output_kind: OutputKind,
    /// Missing when the flow it runs declares none or is not found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<FlowInterfaceDef>,
}

/// One session of a tree as its pipeline draws it, inside the frame of its parent's flow step:
/// its own numbers, where its work stands and what it handed back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionPipelineNodeSummary {
    pub session: SessionTreeRow,
    /// The version its parent's flow step pinned; with `session.flow_id` it names its flow in
    /// `SessionPipelineResponse::tree_flows`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<NonZeroU32>,
    /// The card whose work it does, when its flow step runs once per card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_code: Option<String>,
    /// The step of its flow it is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_turn_id: Option<StepId>,
    /// Its nodes running now.
    pub active_node_ids: Vec<NodeId>,
    /// Its nodes waiting for the person: open gates, questions and held breakpoints.
    pub waiting_node_ids: Vec<NodeId>,
    /// One line on where it stands; the same records give the same line.
    pub summary: String,
    /// What it handed back, once it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handover: Option<HandoverRecord>,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub ended_at_utc_ms: Option<i64>,
}

/// `GET /api/sessions/{id}/pipeline`: the tree the session is in, with the flows its top session
/// froze when it started, so the pipeline is drawn as it runs, whatever was edited since.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionPipelineResponse {
    pub top_session_id: SessionId,
    pub tree_flows: Vec<FrozenTreeFlow>,
    /// The top session first, then each child after its parent, in the order they started.
    pub nodes: Vec<SessionPipelineNodeSummary>,
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    use super::*;
    use crate::{FlowGraphUiMeta, FlowOverviewResponse, FlowSummary};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn same_wire<T: Serialize + DeserializeOwned>(wire: &Value) -> TestResult {
        let read: T = serde_json::from_value(wire.clone())?;
        assert_eq!(&serde_json::to_value(&read)?, wire);
        Ok(())
    }

    #[test]
    fn the_tree_types_keep_their_wire_shape_under_their_caps() -> TestResult {
        assert_eq!(
            (
                MAX_BUNDLE_FLOWS,
                EXPANDED_PIPELINE_AUTO_FOLD_NODES,
                FLOW_TREE_BUNDLE_SCHEMA_VERSION
            ),
            (32, 200, 1)
        );
        let art =
            json!({ "flow_id": "flw_art", "name": "Art", "is_template": false, "direct": true });
        same_wire::<FlowUseCountsEntry>(
            &json!({ "flow_id": "flw_studio", "uses": [art], "used_by": [] }),
        )?;
        same_wire::<ArchiveFlowRequest>(&json!({ "archived": true }))?;
        same_wire::<ArchiveFlowResponse>(
            &json!({ "flow_id": "flw_art", "archived_at_utc_ms": 1_700, "used_by": [art] }),
        )?;
        // Brought back: no time is written.
        same_wire::<ArchiveFlowResponse>(&json!({ "flow_id": "flw_art", "used_by": [] }))?;

        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../definitions/flows");
        let path = std::fs::read_dir(dir)?
            .next()
            .ok_or("a shipped flow")??
            .path();
        let flow: FlowConfigFile = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        let warning =
            json!({ "location": "flw_art: agents[0]", "pattern_id": "p", "message": "m" });
        same_wire::<FlowTreeBundle>(&json!({ "schema_version": 1, "root_flow_id": flow.flow_id,
            "flows": [flow], "secret_warnings": [warning] }))?;
        let remap = json!({ "from_flow_id": "flw_art", "to_flow_id": "flw_01J", "from_name": "Art",
            "to_name": "Art 2" });
        let quarantine = json!({ "unreviewed_code_node_ids": [], "requested_write_switch_node_ids": [],
            "required_env_names": [] });
        same_wire::<BundledFlowImportEntry>(
            &json!({ "flow_id": "flw_01J", "name": "Art 2", "remap": remap, "quarantine": quarantine }),
        )?;
        same_wire::<FlowOverviewSubFlowSummary>(&json!({ "node_id": "sub_1", "label": "Art",
            "flow_id": "flw_art", "pinned_version": 2, "output_kind": "Asset",
            "interface": { "takes": [{ "name": "way", "field_type": "text", "required": true }] } }))?;

        let row = json!({ "session_id": "ses_child", "parent_session_id": "ses_top",
            "parent_node_id": "sub_1", "attempt": 1, "depth": 1, "title": "Art",
            "flow_id": "flw_art", "status": "Running", "waiting_count": 1, "cards_count": 0,
            "tokens": { "input_tokens": 0, "output_tokens": 0 }, "active_ms": 10 });
        same_wire::<SessionPipelineResponse>(&json!({ "top_session_id": "ses_top",
            "tree_flows": [], "nodes": [{ "session": row, "card_code": "C-1",
            "current_turn_id": "turn_1", "active_node_ids": ["agent-1"],
            "waiting_node_ids": ["gate-1"], "summary": "Step 1 of 2: drawing.",
            "started_at_utc_ms": 5 }] }))?;
        Ok(())
    }

    #[test]
    fn shipped_flows_write_no_archive_time_and_an_archived_flow_keeps_it() -> TestResult {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../definitions/flows");
        for entry in std::fs::read_dir(dir)? {
            let file: FlowConfigFile =
                serde_json::from_str(&std::fs::read_to_string(entry?.path())?)?;
            assert!(file.archived_at_utc_ms.is_none());
            assert!(file.extra.is_empty());
            assert!(
                serde_json::to_value(&file)?
                    .get("archived_at_utc_ms")
                    .is_none()
            );
        }
        let meta = json!({ "turns": [], "is_template": false, "archived_at_utc_ms": 1_700 });
        same_wire::<FlowGraphUiMeta>(&meta)?;
        let summary = json!({ "id": "flw_art", "name": "Art", "description": "", "node_count": 1,
            "edge_count": 0, "updated_at_ms": 1 });
        same_wire::<FlowSummary>(&summary)?;
        let mut archived = summary;
        archived["archived_at_utc_ms"] = json!(1_700);
        same_wire::<FlowSummary>(&archived)?;
        Ok(())
    }

    #[test]
    fn an_overview_without_flow_steps_writes_no_subflow_nodes() -> TestResult {
        let bare = json!({ "flow_id": "flw_art", "name": "Art", "description": "", "turns": [],
            "active_node_ids": [], "entry_node_ids": [], "input_node_ids": [],
            "loop_node_ids": [], "router_node_ids": [], "talk_lines": [] });
        same_wire::<FlowOverviewResponse>(&bare)?;
        let mut with_steps = bare;
        with_steps["subflow_nodes"] = json!([{ "node_id": "sub_1", "label": "Art", "flow_id": "flw_art", "output_kind": "Text" }]);
        same_wire::<FlowOverviewResponse>(&with_steps)?;
        Ok(())
    }
}

//! Team handovers (HANDOVER-01): what a flow takes and returns, and what a child session hands
//! the flow step that started it when it ends.
//!
//! A flow declares its interface ([`FlowInterfaceDef`]): the values it takes, which its names
//! read as `given.<name>`, and the values it returns, each read from a name of its own context.
//! When a child session ends, its parent receives one [`HandoverRecord`] over four channels: the
//! returned values, the branches that hold its commits, its assets and a note the app writes.
//! Types and limits only: the checks, the assembly and the store are later rows.

use std::{collections::BTreeMap, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentAttribution, AssetHandle, FlowId, NodeId, SessionId,
    projects_agents::{DataFieldDef, DataFieldType},
};

/// The most values one flow returns.
pub const FLOW_RETURNS_MAX: usize = 40;
/// The most assets one handover carries.
pub const HANDOVER_ASSETS_MAX: usize = 100;
/// The most branches one handover delivers, one per Git folder.
pub const HANDOVER_DELIVERIES_MAX: usize = 32;
/// The most open items one handover lists.
pub const HANDOVER_OPEN_ITEMS_MAX: usize = 50;
/// The most characters of the note the app writes.
pub const HANDOVER_NOTE_MAX_CHARS: usize = 32_000;
/// The most characters of the note an agent writes as prose ("Write it as text").
pub const HANDOVER_NOTE_TEXT_MAX_CHARS: usize = 12_000;
/// The most characters of the brief a flow step hands its child, its template filled.
pub const SUBFLOW_INPUT_MAX_CHARS: usize = 64_000;
/// The most handovers one answer of a list holds.
pub const HANDOVERS_PAGE_MAX: usize = 200;
/// What every flow step returns whatever its flow declares; no return takes these names.
pub const RESERVED_HANDOVER_FIELDS: [&str; 4] = ["status", "reason", "handover", "session"];

/// What a flow takes and returns (`FlowConfigFile::interface`). A flow with neither takes
/// nothing and returns what the last nodes of its last step return.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowInterfaceDef {
    /// The values the flow takes, read as `given.<name>`; checked like a data output's fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub takes: Vec<DataFieldDef>,
    /// The values the flow returns; a flow step reads each as `<step node id>.<name>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub returns: Vec<FlowReturnDef>,
}

/// One value a flow returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowReturnDef {
    /// Small letters, digits and `_`; never one of [`RESERVED_HANDOVER_FIELDS`].
    pub name: String,
    /// The text of the name of this flow's context ([`crate::ContextRef`]) whose value it is.
    pub source: String,
    pub field_type: DataFieldType,
    /// One line, as a data field's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// How the child session of a handover ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChildHandoverStatus {
    /// It reached the end of its flow.
    Completed,
    /// It was stopped first; what it did so far is handed over with the reason.
    Stopped,
}

/// One Git folder's work of a child session: its commits stay on its session branch, and the
/// parent's work takes them from there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HandoverBranchDelivery {
    /// `LinkedFolder::id` (`fld_...`).
    pub folder_id: String,
    /// The child's session branch (`prometheon/session-<8 hex>`).
    pub branch: String,
    /// The commit the child started at: the work its flow step handed it.
    pub start_commit: String,
    /// The child's last commit on that branch.
    pub head_commit: String,
}

/// One asset a child session made outside its branches, put beside the code for its parent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HandoverAssetItem {
    pub asset: AssetHandle,
    /// Where the file was put, relative to the workspace folder: inside
    /// `WorkspacePaths::session_handover_assets_dir`.
    pub path: String,
}

/// What one child session handed the flow step that started it. One per child session: a
/// restart is a new child, and each loop pass of the step starts its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HandoverRecord {
    pub child_session_id: SessionId,
    pub parent_session_id: SessionId,
    pub top_session_id: SessionId,
    /// The flow step of the parent that started the child.
    pub parent_node_id: NodeId,
    /// The parent's round and the step's loop pass, as its run key counts them (`r=`, `i=`).
    pub parent_round: u32,
    pub parent_iteration: u32,
    pub attempt: NonZeroU32,
    /// The flow the child ran.
    pub flow_id: FlowId,
    pub status: ChildHandoverStatus,
    /// Why it stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The values the flow returned, by name.
    pub values: BTreeMap<String, serde_json::Value>,
    /// The branches that hold its commits, one per Git folder.
    pub deliveries: Vec<HandoverBranchDelivery>,
    pub assets: Vec<HandoverAssetItem>,
    /// The note the app writes from the child's records, secrets masked: the same records give
    /// the same note.
    pub deterministic_note: String,
    /// What the child left open: decisions not agreed, cards not done.
    pub open_items: Vec<String>,
    /// The note written as prose by an agent, and who wrote it; the app's note stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_attribution: Option<AgentAttribution>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

/// A flow step of another flow that runs a flow: where the flow is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowUsageRef {
    pub flow_id: FlowId,
    pub flow_name: String,
    pub node_id: NodeId,
    pub node_label: String,
    /// The version the step is pinned to; it keeps that version, so no edit breaks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<NonZeroU32>,
}

/// One use of a flow that a change of its interface breaks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowInterfaceBreakage {
    pub usage: FlowUsageRef,
    /// `subflow_missing_required_given`, `subflow_broken_return_ref` or
    /// `subflow_incompatible_return_kind`.
    pub code: String,
    /// The value taken or returned that breaks it.
    pub name: String,
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    use super::*;
    use crate::{FlowConfigFile, FlowGraphUiMeta};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn same_wire<T: Serialize + DeserializeOwned>(wire: &Value) -> TestResult {
        let read: T = serde_json::from_value(wire.clone())?;
        assert_eq!(&serde_json::to_value(&read)?, wire);
        Ok(())
    }

    /// The fields `defaults` gives an object, under the object's own.
    fn with_defaults(defaults: &Value, own: &Value) -> Value {
        let mut out = defaults.clone();
        if let (Some(out), Some(own)) = (out.as_object_mut(), own.as_object()) {
            out.extend(own.clone());
        }
        out
    }

    /// `tests/fixtures/handover-cases.json`, which the engine's checks and their TypeScript
    /// twins run: its limits are these, and every interface, flow, use and breakage in it reads
    /// and writes in its wire shape.
    #[test]
    fn every_case_of_the_shared_handover_cases_keeps_its_wire_shape() -> TestResult {
        let cases: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/handover-cases.json"))?;
        let limits = json!({
            "flow_returns_max": FLOW_RETURNS_MAX,
            "handover_assets_max": HANDOVER_ASSETS_MAX,
            "handover_deliveries_max": HANDOVER_DELIVERIES_MAX,
            "handover_open_items_max": HANDOVER_OPEN_ITEMS_MAX,
            "handover_note_max_chars": HANDOVER_NOTE_MAX_CHARS,
            "handover_note_text_max_chars": HANDOVER_NOTE_TEXT_MAX_CHARS,
            "subflow_input_max_chars": SUBFLOW_INPUT_MAX_CHARS,
            "handovers_page_max": HANDOVERS_PAGE_MAX,
            "reserved_handover_fields": RESERVED_HANDOVER_FIELDS,
        });
        assert_eq!(cases["limits"], limits);

        for case in cases["interface_cases"]
            .as_array()
            .ok_or("interface_cases")?
        {
            same_wire::<FlowInterfaceDef>(&case["interface"])?;
        }
        let defaults = &cases["defaults"];
        for case in cases["breakage_cases"].as_array().ok_or("breakage_cases")? {
            let target = case["target"].as_str().ok_or("target")?;
            same_wire::<FlowInterfaceDef>(&case["flows"][target]["interface"])?;
            for (id, own) in case["flows"].as_object().ok_or("flows")? {
                let mut flow = with_defaults(&defaults["flow"], own);
                flow["flow_id"] = json!(id);
                flow["name"] = json!(id);
                for (list, default) in [("turns", "step"), ("subflow_nodes", "node")] {
                    for item in flow[list].as_array_mut().into_iter().flatten() {
                        *item = with_defaults(&defaults[default], item);
                    }
                }
                serde_json::from_value::<FlowConfigFile>(flow)?;
            }
            for usage in case["usages"].as_array().ok_or("usages")? {
                same_wire::<FlowUsageRef>(usage)?;
            }
            for broken in case["breakages"].as_array().ok_or("breakages")? {
                same_wire::<FlowInterfaceBreakage>(broken)?;
            }
        }
        same_wire::<HandoverRecord>(&cases["record"])?;
        Ok(())
    }

    #[test]
    fn a_flow_without_an_interface_writes_none_and_one_with_it_keeps_it_on_the_graph() -> TestResult
    {
        // Every shipped flow reads and writes as before: a flow without one gains no `interface`.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../definitions/flows");
        for entry in std::fs::read_dir(dir)? {
            let raw: Value = serde_json::from_str(&std::fs::read_to_string(entry?.path())?)?;
            let file: FlowConfigFile = serde_json::from_value(raw.clone())?;
            assert_eq!(file.interface.is_some(), raw.get("interface").is_some());
            let written = serde_json::to_value(&file)?;
            assert_eq!(written.get("interface").is_some(), file.interface.is_some());
        }
        assert_eq!(crate::FLOW_FILE_SCHEMA_VERSION, 1);
        // Only takes: the empty returns are left out.
        let takes = json!({ "turns": [], "is_template": false, "interface": {
            "takes": [{ "name": "way", "field_type": "text", "required": true }] } });
        same_wire::<FlowGraphUiMeta>(&takes)?;
        assert!(
            serde_json::to_value(FlowInterfaceDef::default())?
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
        );
        Ok(())
    }
}

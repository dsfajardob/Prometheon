//! Child sessions (NESTED-01): a step node of a flow that runs another flow.
//!
//! When a session reaches a flow step ([`crate::NodeKind::SubFlow`]) the step starts a second
//! session, the child, on the flow it names, in the same project, waits for it to end and
//! returns what it returned. Types and limits only: the checks, the child's start and the wait
//! are later rows. Until the flow step's executor exists, a run refuses the node.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    FlowId, FolderAccessMode, NodeId, NodePosition, OutputKind, StepId,
    session_runtime::SessionGuardLimits,
};

/// The most levels of flows below a top session: a child's child's child at most.
pub const MAX_CHILD_DEPTH: u32 = 3;
/// The most values one flow step hands to the flow it runs.
pub const MAX_GIVEN_BINDINGS: usize = 32;
/// The most characters of a flow step's `input_template`.
pub const SUBFLOW_INPUT_TEMPLATE_MAX_CHARS: usize = 8_000;
/// The most bytes of one value a flow step hands to its child, read or written.
pub const SUBFLOW_GIVEN_VALUE_MAX_BYTES: usize = 16_384;

/// What YOLO does in the child session of a flow step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum SubFlowYolo {
    /// The child takes the parent session's switches.
    AsSession,
    /// On in the child, whatever the parent does.
    On,
    /// Off in the child, whatever the parent does.
    Off,
}

/// Where a value a flow step hands to its child comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum SubFlowGivenValue {
    /// The text of a name of the parent's flow context (`input`, `round`, `<node id>.<part>`,
    /// `previous.<node id>.<part>`), read when the step starts.
    Context { source: String },
    /// A fixed text, written in the flow file.
    Text { text: String },
}

/// One value a flow step hands to the flow it runs, which reads it as `given.<name>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SubFlowGiven {
    pub name: String,
    pub value: SubFlowGivenValue,
}

/// One folder of the parent session the child may use, and how. A child's folders are a subset
/// of its parent's, and a read-only folder of the parent stays read-only in the child.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SubFlowFolderAccess {
    /// `LinkedFolder::id` (`fld_...`).
    pub folder_id: String,
    pub access: FolderAccessMode,
}

/// Declarative binding for a `SubFlow` node in a `FlowConfigFile` (`subflow_nodes`): the fields
/// of [`crate::NodeKind::SubFlow`] and where the node sits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowSubFlowBindingDef {
    pub node_id: NodeId,
    pub label: String,
    pub flow_id: FlowId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<NonZeroU32>,
    pub output_kind: OutputKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_bindings: Option<Vec<SubFlowGiven>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_access: Option<Vec<SubFlowFolderAccess>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yolo: Option<SubFlowYolo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<SessionGuardLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_spec_if_card_is_spec: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_loop_id: Option<NodeId>,
    pub position: NodePosition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{FlowConfigFile, NodeKind};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_flow_step_keeps_its_wire_shape_and_a_flow_without_one_gains_no_key() -> TestResult {
        assert_eq!((MAX_CHILD_DEPTH, MAX_GIVEN_BINDINGS), (3, 32));

        // Only the flow and the kind it returns are needed; nothing else is written.
        let bare = json!({ "SubFlow": { "flow_id": "flw_art", "output_kind": "Asset" } });
        let kind: NodeKind = serde_json::from_value(bare.clone())?;
        assert_eq!(serde_json::to_value(&kind)?, bare);
        let full = json!({ "SubFlow": {
            "flow_id": "flw_art", "pinned_version": 2, "output_kind": "Text",
            "input_template": "Draw {input}",
            "given_bindings": [
                { "name": "brief", "value": { "from": "context", "source": "plan.text" } },
                { "name": "tone", "value": { "from": "text", "text": "calm" } },
            ],
            "folder_access": [{ "folder_id": "fld_1", "access": "ReadOnly" }],
            "yolo": "AsSession", "limits": { "max_rounds": 3 }, "skip_spec_if_card_is_spec": true,
        } });
        let kind: NodeKind = serde_json::from_value(full.clone())?;
        assert_eq!(serde_json::to_value(&kind)?, full);
        let zero =
            json!({ "SubFlow": { "flow_id": "f", "output_kind": "Text", "pinned_version": 0 } });
        assert!(serde_json::from_value::<NodeKind>(zero).is_err());

        // Every shipped flow reads and writes as before: no `subflow_nodes` key appears.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../definitions/flows");
        let mut read = 0;
        for entry in std::fs::read_dir(dir)? {
            let raw = std::fs::read_to_string(entry?.path())?;
            let file: FlowConfigFile = serde_json::from_str(&raw)?;
            assert!(file.subflow_nodes.is_none());
            let written: Value = serde_json::to_value(&file)?;
            assert!(written.get("subflow_nodes").is_none());
            read += 1;
        }
        assert!(read > 0);
        Ok(())
    }
}

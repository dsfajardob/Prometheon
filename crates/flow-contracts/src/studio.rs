//! Studio examples (STUDIO-01): the nodes a start turns off because they cannot work on this
//! computer, and the list of assets a child session's tree hands its parent.
//!
//! A start looks at what is here: an asset worker whose every way is blocked (its CLI cannot
//! make pictures, no Library tool it may use is ready) is turned off with a plain reason, and
//! the session runs the rest. The values a session is given (`given_values` of the start) are
//! read as `given.<name>`. A child's assets reach its parent in a [`HandoverAssetManifest`],
//! written as [`HANDOVER_MANIFEST_FILE`] in `WorkspacePaths::session_handover_assets_dir`.
//! Types and limits only: the checks, the copies and the routes are later rows.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AssetCatalogRecord, MAX_GIVEN_BINDINGS, NodeId, SessionId, StepId};

/// The root a condition reads a value the session was given with: `given.<name>`.
pub const GIVEN_ROOT: &str = "given";
/// The most values one start gives a session: as many as a flow step hands its child.
pub const GIVEN_VALUES_MAX: usize = MAX_GIVEN_BINDINGS;
/// The most characters of one value given at a start.
pub const GIVEN_VALUE_MAX_CHARS: usize = 2_000;
/// The file in a child's handover folder that lists the assets it handed over.
pub const HANDOVER_MANIFEST_FILE: &str = "manifest.json";

/// Why a start turned a node off: what blocks the ways of its asset worker here.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum StartNodeDisableReason {
    /// Its CLI cannot make pictures itself (`HarnessCapabilities::asset_generation`).
    NoPictureMaker,
    /// No tool from the Library it may use is on, set up and found on this computer.
    NoLibraryTool,
    /// The CLI it works with is not installed on this computer: no way of its works here.
    CliNotInstalled,
}

/// A node a start turned off because it cannot work here. The session runs without it, as if
/// the person had turned it off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AutoDisabledNode {
    pub node_id: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
    /// Never empty, each once, in the order of [`StartNodeDisableReason`].
    pub reasons: Vec<StartNodeDisableReason>,
    /// What the person reads. It names no flow and no agent.
    pub summary: String,
    /// What would let it run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

/// One asset of a child session's tree, as it was handed over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HandoverAssetEntry {
    /// The catalog row, as the session of the tree that made the asset collected it.
    pub record: AssetCatalogRecord,
    /// Where the copy was put, relative to the workspace folder: inside
    /// `WorkspacePaths::session_handover_assets_dir`. `None`: the file is in a Git folder and
    /// travels on the child's session branch (`HandoverBranchDelivery`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_path: Option<String>,
}

/// The assets a child session's tree handed over: the file [`HANDOVER_MANIFEST_FILE`] of its
/// handover folder. Its `entries` are the `assets` value of the handover (a field of type
/// `assets`) unless the child's flow returns an `assets` value of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HandoverAssetManifest {
    pub top_session_id: SessionId,
    pub child_session_id: SessionId,
    /// At most `HANDOVER_ASSETS_MAX`, sorted by folder and relative path.
    pub entries: Vec<HandoverAssetEntry>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::{collections::BTreeMap, path::Path};

    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        FlowGraphUiMeta, FlowNode, NodeExecutionRequest, NodeKind, NodePosition,
        SessionPreflightReport, WorkspacePaths,
        projects_agents::{DataFieldDef, DataFieldType},
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn same_wire<T: Serialize + DeserializeOwned>(wire: &Value) -> TestResult {
        let read: T = serde_json::from_value(wire.clone())?;
        assert_eq!(&serde_json::to_value(&read)?, wire);
        Ok(())
    }

    #[test]
    fn studio_types_keep_their_wire_shape_and_limits() -> TestResult {
        assert_eq!(
            (GIVEN_ROOT, GIVEN_VALUES_MAX, GIVEN_VALUE_MAX_CHARS),
            ("given", 32, 2_000)
        );
        assert_eq!(HANDOVER_MANIFEST_FILE, "manifest.json");
        let off = json!({"node_id": "pic", "reasons": ["no_picture_maker", "no_library_tool"],
            "summary": "Its CLI cannot make pictures."});
        let off_full = json!({"node_id": "pic", "step_id": "turn_2", "reasons": ["no_library_tool"],
            "summary": "No tool.", "remediation": "Turn a tool on in the Library."});
        same_wire::<AutoDisabledNode>(&off)?;
        same_wire::<AutoDisabledNode>(&off_full)?;
        let record = json!({"id": "asc_1", "run_id": "run_1", "node_id": "pic", "iteration": 1,
            "relative_path": "assets/picture/logo.png", "made_by": {"by": "not_reported"},
            "file": {"hash": "a".repeat(64), "size_bytes": 3, "mime": "image/png",
                "kind": "Image", "filename": "logo.png", "producer_node": "pic"},
            "version": 1, "collected_at_utc_ms": 5});
        let manifest = json!({"top_session_id": "ses_top", "child_session_id": "ses_child",
            "entries": [{"record": record.clone()},
                {"record": record, "staged_path": ".prometheon/sessions/ses_top/handover/ses_child/logo.png"}],
            "created_at_utc_ms": 9});
        same_wire::<HandoverAssetManifest>(&manifest)?;
        Ok(())
    }

    #[test]
    fn data_field_types_end_with_assets_and_old_fields_read_and_write_as_before() -> TestResult {
        let names = [
            "number",
            "text",
            "yes_no",
            "list",
            "object",
            "date_time",
            "assets",
        ];
        let read: Vec<DataFieldType> = serde_json::from_value(json!(names))?;
        assert_eq!(read.last(), Some(&DataFieldType::Assets));
        assert_eq!(serde_json::to_value(&read)?, json!(names));
        let cases: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/data-field-cases.json"
        ))?;
        let fields: Vec<Value> = (cases["cases"].as_array().into_iter().flatten())
            .flat_map(|case| case["fields"].as_array().cloned().unwrap_or_default())
            .collect();
        assert!(fields.len() > 100);
        for field in &fields {
            let def: DataFieldDef = serde_json::from_value(field.clone())?;
            let written = serde_json::to_value(&def)?;
            assert_eq!(written["field_type"], field["field_type"], "{field}");
            assert_eq!(serde_json::from_value::<DataFieldDef>(written)?, def);
            if field.get("required").is_some() && !field["description"].is_null() {
                same_wire::<DataFieldDef>(field)?;
            }
        }
        Ok(())
    }

    #[test]
    fn auto_disabled_nodes_and_given_are_left_out_when_none() -> TestResult {
        let report = json!({"can_launch": true, "skipped_step_ids": [], "checks": []});
        same_wire::<SessionPreflightReport>(&report)?;
        let mut with_off = report;
        with_off["auto_disabled_nodes"] = json!([{"node_id": "pic",
            "reasons": ["no_picture_maker"], "summary": "Off."}]);
        same_wire::<SessionPreflightReport>(&with_off)?;
        let meta = json!({"turns": [], "is_template": false});
        same_wire::<FlowGraphUiMeta>(&meta)?;
        let mut with_given = meta;
        with_given["given"] = json!({"way": "all"});
        same_wire::<FlowGraphUiMeta>(&with_given)?;
        Ok(())
    }

    #[test]
    fn a_node_request_starts_with_nothing_given() {
        let node = FlowNode {
            id: NodeId::from("pic"),
            label: "Picture".to_owned(),
            position: NodePosition::default(),
            kind: NodeKind::Start {},
            inputs: Vec::new(),
            outputs: Vec::new(),
            ui_meta: None,
        };
        let ws = WorkspacePaths::of(Path::new("/ws"));
        let req = NodeExecutionRequest::new(
            "run_1".into(),
            ws,
            node,
            1,
            BTreeMap::new(),
            Default::default(),
            None,
        );
        assert!(req.given.is_empty());
        let given = BTreeMap::from([("way".to_owned(), "picture".to_owned())]);
        assert_eq!(req.with_given(given.clone()).given, given);
    }
}

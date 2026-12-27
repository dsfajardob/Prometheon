//! Child sessions (NESTED-01, NESTED-01B): a step node of a flow that runs another flow.
//!
//! When a session reaches a flow step ([`crate::NodeKind::SubFlow`]) the step starts a second
//! session, the child, on the flow it names, in the same project, waits for it to end and
//! returns what it returned. The child is a session like any other; it differs in three things:
//! it has a parent ([`ChildSessionLink`]), its start commits are given to it, and its events
//! carry its top session and its path. Types and limits only: the checks, the child's start and
//! the wait are later rows. Until the flow step's executor exists, a run refuses the node.

use std::{collections::BTreeMap, num::NonZeroU32};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio_util::sync::CancellationToken;

use crate::{
    FlowConfigFile, FlowId, FlowValue, FolderAccessMode, GitSnapshot, NodeId, NodePosition,
    OutputKind, PortId, RunId, RunKey, SessionId, SessionStatus, StepId, TokenUsage,
    session_runtime::SessionGuardLimits, traits::ContractResult,
};

/// The most levels of flows below a top session: a child's child's child at most.
pub const MAX_CHILD_DEPTH: u32 = 3;
/// The most values one flow step hands to the flow it runs.
pub const MAX_GIVEN_BINDINGS: usize = 32;
/// The most characters of a flow step's `input_template`.
pub const SUBFLOW_INPUT_TEMPLATE_MAX_CHARS: usize = 8_000;
/// The most bytes of one value a flow step hands to its child, read or written.
pub const SUBFLOW_GIVEN_VALUE_MAX_BYTES: usize = 16_384;
/// The most child sessions one session starts, every attempt counted.
pub const MAX_CHILDREN_PER_SESSION: u32 = 200;
/// The most distinct flows, each with its pinned version, one top session freezes for its tree.
pub const MAX_TREE_FLOWS: usize = 16;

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

/// A child session's link to the session whose flow step started it (`Session.child_of`). The
/// store repeats it in columns of `sessions`, so a tree and the one child of a step's work are
/// found without reading JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChildSessionLink {
    pub parent_session_id: SessionId,
    pub top_session_id: SessionId,
    /// The flow step of the parent that started this session.
    pub parent_node_id: NodeId,
    /// The text of the flow step's [`RunKey`] (`RunKey::to_string()`), unchanged: with the
    /// parent and the attempt it names the one child of that work.
    pub parent_run_key: String,
    /// 1 at first; each "Start it again" of the step adds one.
    pub attempt: NonZeroU32,
    /// 1 for a child of the top session, at most [`MAX_CHILD_DEPTH`].
    pub depth: NonZeroU32,
    /// The sessions above this one: the top first, the parent last.
    pub session_path: Vec<SessionId>,
    /// Per folder (`LinkedFolder::id`), the commit this session's branch starts at: the work
    /// the flow step was handed. A restart makes the same branch again from it.
    pub start_commits: BTreeMap<String, String>,
    /// Per Git folder it may only read (`LinkedFolder::id`), the lines of its
    /// `git status --porcelain` when this session started: its end refuses only what differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_status: Option<BTreeMap<String, Vec<String>>>,
    /// The card whose work the step does, when it runs once per card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_code: Option<String>,
    /// The session was paused or stopped because its parent was; only such a pause is lifted
    /// when the parent resumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_with_parent: Option<bool>,
    /// The values the flow step handed this session, by name (`given.<name>`), read when it
    /// started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_values: Option<BTreeMap<String, String>>,
}

/// One flow of a session tree as it was when the top session started
/// (`SessionLaunchSnapshot.tree_flows`). A later edit or delete of the definition changes no
/// running tree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FrozenTreeFlow {
    pub flow_id: FlowId,
    /// The version a flow step pinned; `None` is the latest at the top session's start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<NonZeroU32>,
    pub flow: FlowConfigFile,
}

/// One session of a tree: its own numbers only, never its children's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionTreeRow {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<SessionId>,
    /// The parent's flow step that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<NonZeroU32>,
    /// The round of the parent's work that started it (the round its flow step ran in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    /// The card it ran for, when its flow step runs once per card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_code: Option<String>,
    /// 0 for the top session.
    pub depth: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    pub status: SessionStatus,
    /// Open gates, questions and held breakpoints of this session.
    pub waiting_count: u32,
    pub cards_count: u32,
    pub tokens: TokenUsage,
    /// Its agents counted no tokens and a CLI left a count out: "not reported", never 0
    /// (FTR-USAGE).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tokens_not_reported: bool,
    #[specta(type = specta_typescript::Number)]
    pub active_ms: u64,
}

/// `GET /api/sessions/{id}/tree`: every session of the tree the session is in, and the sums
/// over them, each session counted once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionTreeResponse {
    pub top_session_id: SessionId,
    /// The top session first, then each child after its parent, in the order they started.
    pub rows: Vec<SessionTreeRow>,
    pub waiting_count: u32,
    pub cards_count: u32,
    pub tokens: TokenUsage,
    #[specta(type = specta_typescript::Number)]
    pub active_ms: u64,
}

/// What a flow step asks of the daemon: find the child session of its work, or start it, and
/// wait for it. Built by the flow step's executor; never stored.
#[derive(Clone, Debug, PartialEq)]
pub struct SubFlowRunRequest {
    /// The parent's run doing the step's work.
    pub run_id: RunId,
    pub node_id: NodeId,
    /// The step's work; its scope names the parent session, its round, step and card.
    pub run_key: RunKey,
    pub flow_id: FlowId,
    pub pinned_version: Option<NonZeroU32>,
    pub output_kind: OutputKind,
    /// The child's brief, made from the step's `input_template`.
    pub brief: String,
    /// The values the step hands its child, by name (`given.<name>`), read when it started.
    pub given: BTreeMap<String, String>,
    pub folder_access: Option<Vec<SubFlowFolderAccess>>,
    pub yolo: Option<SubFlowYolo>,
    pub limits: Option<SessionGuardLimits>,
    pub skip_spec_if_card_is_spec: Option<bool>,
    /// The work the step was handed: the child's branches start at these commits.
    pub workspace_inputs: Vec<(NodeId, GitSnapshot)>,
    /// What a loop handed back on the step's feedback port, from its second pass on: a text as
    /// it is, anything else as compact JSON. Told to the child after its brief.
    pub feedback: Option<String>,
    /// What the parent's round (or, at its end, the session) finished and delivered, when the
    /// step is one after the rounds: told to the child after its brief, as an agent of the step
    /// is told it. `None` for every other step.
    pub round_report: Option<String>,
}

/// How the wait for a child session ended.
#[derive(Clone, Debug, PartialEq)]
pub struct SubFlowRunOutcome {
    pub child_session_id: SessionId,
    pub attempt: NonZeroU32,
    /// An ended status, or `Paused` when the parent's pause drained the step and the child
    /// settled paused.
    pub status: SessionStatus,
    /// Why the child stopped or failed.
    pub reason: Option<String>,
    /// What the child returned, by port.
    pub outputs: BTreeMap<PortId, FlowValue>,
    /// The head of the child's session branch in each Git folder, for the parent's unit branch.
    pub heads: Vec<GitSnapshot>,
}

/// Starts and watches child sessions for flow steps. The daemon implements it, since a session
/// start needs the app's state; the flow step's executor only calls it.
#[async_trait]
pub trait SubFlowRunner: Send + Sync {
    /// Finds the latest attempt of the child of `req.run_key`, or starts attempt 1, and waits
    /// until it ends, or until `cancel` fires (then `ContractError::Cancelled`). Safe to call
    /// again for the same work: it never starts a second child.
    async fn run_subflow(
        &self,
        req: SubFlowRunRequest,
        cancel: CancellationToken,
    ) -> ContractResult<SubFlowRunOutcome>;
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{FlowConfigFile, NodeKind, Session, SessionLaunchSnapshot};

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

        // Every shipped flow reads and writes as before: a flow without flow steps gains no
        // `subflow_nodes` key.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../definitions/flows");
        let mut read = 0;
        for entry in std::fs::read_dir(dir)? {
            let raw: Value = serde_json::from_str(&std::fs::read_to_string(entry?.path())?)?;
            let file: FlowConfigFile = serde_json::from_value(raw.clone())?;
            assert_eq!(
                file.subflow_nodes.is_some(),
                raw.get("subflow_nodes").is_some()
            );
            let written: Value = serde_json::to_value(&file)?;
            assert_eq!(
                written.get("subflow_nodes").is_some(),
                file.subflow_nodes.is_some()
            );
            read += 1;
        }
        assert!(read > 0);
        Ok(())
    }

    #[test]
    fn an_old_session_gains_no_tree_and_a_child_keeps_its_link_and_frozen_flows() -> TestResult {
        assert_eq!((MAX_CHILDREN_PER_SESSION, MAX_TREE_FLOWS), (200, 16));
        let old = json!({ "id": "ses_c", "project_id": null, "project_name": "A", "title": "T",
            "brief": "", "status": "Running", "yolo_enabled": false, "delivered_round": 0,
            "current_round": 1, "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
            "active_turn_id": null, "linked_run_id": null, "turns": [], "cards": [],
            "timeline": [], "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 2 });
        let mut session: Session = serde_json::from_value(old.clone())?;
        assert_eq!(session.child_of, None);
        assert_eq!(serde_json::to_value(&session)?, old);

        // The optional parts of a link are left out when missing; an attempt counts from 1.
        let link = json!({ "parent_session_id": "ses_p", "top_session_id": "ses_top",
            "parent_node_id": "art", "parent_run_key": "s=ses_p/r=1/t=trn_1/v=1/n=art/i=0",
            "attempt": 1, "depth": 2, "session_path": ["ses_top", "ses_p"],
            "start_commits": { "fld_1": "a".repeat(40) } });
        session.child_of = Some(serde_json::from_value(link.clone())?);
        let written = serde_json::to_value(&session)?;
        assert_eq!(written["child_of"], link);
        assert_eq!(serde_json::from_value::<Session>(written)?, session);
        let mut zero = link;
        zero["attempt"] = json!(0);
        assert!(serde_json::from_value::<ChildSessionLink>(zero).is_err());

        let flow = json!({ "schema_version": 1, "flow_id": "flw_art", "name": "Art",
            "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0, "y": 0 } },
            "end_node": { "node_id": "end", "label": "End", "position": { "x": 0, "y": 0 } },
            "turns": [], "inputs": [], "agents": [], "loops": [], "connections": [] });
        let snapshot = json!({ "flow": flow, "skipped_step_ids": [], "launched_at_utc_ms": 5 });
        let mut launch: SessionLaunchSnapshot = serde_json::from_value(snapshot)?;
        assert!(serde_json::to_value(&launch)?.get("tree_flows").is_none());
        launch.tree_flows = Some(vec![FrozenTreeFlow {
            flow_id: FlowId::from("flw_art"),
            pinned_version: NonZeroU32::new(2),
            flow: serde_json::from_value::<FlowConfigFile>(flow)?,
        }]);
        let written = serde_json::to_value(&launch)?;
        assert_eq!(written["tree_flows"][0]["pinned_version"], 2);
        assert_eq!(
            serde_json::from_value::<SessionLaunchSnapshot>(written)?,
            launch
        );

        let row = json!({ "session_id": "ses_top", "depth": 0, "title": "T", "status": "Running",
            "waiting_count": 1, "cards_count": 2, "tokens": { "input_tokens": 3, "output_tokens": 4 },
            "active_ms": 5 });
        let tree = json!({ "top_session_id": "ses_top", "rows": [row], "waiting_count": 1,
            "cards_count": 2, "tokens": { "input_tokens": 3, "output_tokens": 4 }, "active_ms": 5 });
        let read: SessionTreeResponse = serde_json::from_value(tree.clone())?;
        assert_eq!(serde_json::to_value(&read)?, tree);
        Ok(())
    }
}

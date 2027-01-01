//! The names of a flow's values (CONTEXT-01): how a flow file points at what the session was
//! asked, at the number of the round, at a part of what a node returned and at a value the flow
//! takes (HANDOVER-01), and the values one round of a session holds under those names.
//!
//! Types and limits only. Reading a name from its text, checking it against what each node
//! returns and reading its value are pure functions of `flow-engine`.

use std::{collections::BTreeMap, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::NodeId;

/// The most fields one data output declares.
pub const DATA_FIELDS_MAX: usize = 40;
/// The most characters of a field's name.
pub const DATA_FIELD_NAME_MAX_CHARS: usize = 40;
/// The most characters of a field's one-line description. Every prompt of the agent holds it.
pub const DATA_FIELD_DESCRIPTION_MAX_CHARS: usize = 200;
/// The most characters of a name of the flow context.
pub const CONTEXT_NAME_MAX_CHARS: usize = 200;

/// Where a name of the flow context starts when it is not a node id. What the session was
/// asked is `FLOW_INPUT_SOURCE` (`input`); `given` opens a value the flow takes.
pub const CONTEXT_ROOT_ROUND: &str = "round";
pub const CONTEXT_ROOT_PREVIOUS: &str = "previous";

/// One name of the flow context, parsed. A flow file stores its text: `input`, `round`,
/// `<node id>.<part>`, `previous.<node id>.<part>` or `given.<name>`. The part is what follows
/// the last dot.
/// Which parts a node has follows from the kind it returns: data has its fields, a verdict
/// has `verdict` and `findings`, code has `text`, `summary`, `files`, `lines` and `commit`,
/// every other kind has `text`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(tag = "root", rename_all = "snake_case")]
pub enum ContextRef {
    /// What the session was asked.
    Input,
    /// The number of the round, from 1.
    Round,
    /// A part of what a node returned in this round. A node that ran more than once is read
    /// with what it returned last; a node that has not returned yet has no value.
    Node { node_id: NodeId, part: String },
    /// The same part as the node returned it in the round before. No value in round 1.
    Previous { node_id: NodeId, part: String },
    /// A value the flow takes (`FlowInterfaceDef::takes`): `given.<name>`. No value when the
    /// session was not given one.
    Given { name: String },
}

/// What one node returned, read by the kind it returns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContextNodeValue {
    /// Every top-level field the node returned, the ones beyond its declared fields too.
    Data {
        fields: BTreeMap<String, serde_json::Value>,
    },
    /// `verdict` reads as `pass` or `fail`; `findings` as the reasons, one per line.
    Verdict { passed: bool, findings: Vec<String> },
    /// Any other kind: what the node said.
    Text { text: String },
    /// Code: what the node's newest change set put on the session branch. `summary` is the
    /// subject of its newest commit, `files` the paths it lists (at most
    /// `CHANGE_SET_MAX_FILES`), `lines` the lines added plus removed, `commit` the commit it
    /// ended at. A node that changed nothing has no value. `text` is what the node said, so
    /// `<node>.text` still reads it; `None` when it said nothing.
    Changes {
        summary: String,
        files: Vec<String>,
        lines: u32,
        commit: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

/// The values of one round of a session that a name can read. Built from the session's own
/// records (what it was asked, its round number, the outputs its runs recorded) and from
/// nothing else: no memory, no file an agent wrote, no clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowContextSnapshot {
    pub input: String,
    pub round: NonZeroU32,
    /// By node id: what each node returned in this round, after its step's check passed.
    pub nodes: BTreeMap<NodeId, ContextNodeValue>,
    /// The same for the round before. Empty in round 1.
    pub previous: BTreeMap<NodeId, ContextNodeValue>,
    /// The values the session was given, by name: by its flow step in a child session, at the
    /// start in a top one. Missing when it was given none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<BTreeMap<String, String>>,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        CodeLanguage, FlowCodeBindingDef, NodeKind, NodePosition, OutputContract, OutputKind,
        projects_agents::{DataFieldDef, DataFieldType},
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `tests/fixtures/context-name-cases.json`: the cases the reader of names in `flow-engine`
    /// and its TypeScript twin both run. Here, every name and value in it has the wire shape.
    #[test]
    fn every_name_and_value_of_the_shared_cases_keeps_its_wire_shape() -> TestResult {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/context-name-cases.json"
        ))?;
        assert_eq!(cases["name_max_chars"], json!(CONTEXT_NAME_MAX_CHARS));

        let mut roots = [false; 4];
        for case in cases["parse"].as_array().ok_or("parse")? {
            let Some(wire) = case.get("ref") else {
                continue;
            };
            let name: ContextRef = serde_json::from_value(wire.clone())?;
            assert_eq!(&serde_json::to_value(&name)?, wire);
            match name {
                ContextRef::Input => roots[0] = true,
                ContextRef::Round => roots[1] = true,
                ContextRef::Node { .. } => roots[2] = true,
                ContextRef::Previous { .. } => roots[3] = true,
                ContextRef::Given { .. } => {}
            }
        }
        assert_eq!(roots, [true; 4], "a case for every root");

        let contracts: BTreeMap<NodeId, OutputContract> =
            serde_json::from_value(cases["contracts"].clone())?;
        assert!(!contracts.is_empty());

        let snapshot: FlowContextSnapshot = serde_json::from_value(cases["snapshot"].clone())?;
        assert_eq!(serde_json::to_value(&snapshot)?, cases["snapshot"]);
        let mut kinds = [false; 4];
        for value in snapshot.nodes.values().chain(snapshot.previous.values()) {
            match value {
                ContextNodeValue::Data { .. } => kinds[0] = true,
                ContextNodeValue::Verdict { .. } => kinds[1] = true,
                ContextNodeValue::Text { .. } => kinds[2] = true,
                ContextNodeValue::Changes { .. } => kinds[3] = true,
            }
        }
        assert_eq!(kinds, [true; 4], "a value of every kind");

        // A value the flow takes, and the values a session was given (HANDOVER-01).
        let given = json!({ "root": "given", "name": "way" });
        let name: ContextRef = serde_json::from_value(given.clone())?;
        assert_eq!(name, ContextRef::Given { name: "way".into() });
        assert_eq!(serde_json::to_value(&name)?, given);
        let mut with_given = cases["snapshot"].clone();
        with_given["given"] = json!({ "way": "with ink" });
        let read: FlowContextSnapshot = serde_json::from_value(with_given.clone())?;
        assert_eq!(
            read.given
                .as_ref()
                .and_then(|g| g.get("way"))
                .map(String::as_str),
            Some("with ink")
        );
        assert_eq!(serde_json::to_value(&read)?, with_given);

        let mut round_zero = cases["snapshot"].clone();
        round_zero["round"] = json!(0);
        assert!(serde_json::from_value::<FlowContextSnapshot>(round_zero).is_err());
        Ok(())
    }

    #[test]
    fn a_code_node_writes_its_fields_only_when_it_declares_some() -> TestResult {
        let fields = vec![DataFieldDef {
            name: "total_eur".to_owned(),
            field_type: DataFieldType::Number,
            required: true,
            description: Some("The total in euros".to_owned()),
        }];
        for data_fields in [None, Some(fields)] {
            let kind = NodeKind::Code {
                language: CodeLanguage::Python,
                script: "print('{}')".to_owned(),
                output_kind: OutputKind::Data,
                writes_code: false,
                timeout_secs: 300,
                env_names: Vec::new(),
                reviewed: true,
                data_fields: data_fields.clone(),
                program: None,
            };
            let binding = FlowCodeBindingDef {
                node_id: NodeId::from("code-1"),
                label: "Price".to_owned(),
                language: CodeLanguage::Python,
                script: "print('{}')".to_owned(),
                output_kind: OutputKind::Data,
                writes_code: false,
                timeout_secs: 300,
                env_names: Vec::new(),
                reviewed: true,
                data_fields: data_fields.clone(),
                turn_id: None,
                round_id: None,
                parent_loop_id: None,
                position: NodePosition { x: 0.0, y: 0.0 },
                enabled: None,
                program: None,
            };
            let (kind_wire, binding_wire) = (
                serde_json::to_value(&kind)?,
                serde_json::to_value(&binding)?,
            );
            for wire in [&kind_wire["Code"], &binding_wire] {
                assert_eq!(wire.get("data_fields").is_some(), data_fields.is_some());
            }
            assert_eq!(serde_json::from_value::<NodeKind>(kind_wire)?, kind);
            assert_eq!(
                serde_json::from_value::<FlowCodeBindingDef>(binding_wire)?,
                binding
            );
        }
        Ok(())
    }
}

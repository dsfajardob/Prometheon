//! Custom program agent contracts & workspace-scoped invocation telemetry records.

use crate::{AgentId, LibraryItemId, NodeId, ProjectId, RunId};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CustomAgentContractInput {
    pub name: String,
    pub field_type: String,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CustomAgentContractOutput {
    pub name: String,
    pub field_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CustomAgentKpi {
    pub label: String,
    #[specta(type = specta_typescript::Number)]
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CustomAgentReportedToolCall {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CustomAgentCodeResponse {
    pub agent_id: AgentId,
    pub source_path: String,
    pub source_code: String,
    pub current_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_hash: Option<String>,
    pub hash_matches: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env_present: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognized_framework: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ImportCustomAgentRequest {
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_item_id: Option<LibraryItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnableCustomAgentRequest {
    pub approved_hash: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PrepareCustomAgentResponse {
    pub agent_id: AgentId,
    pub uv_version: String,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InvocationRecord {
    pub id: String,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub agent_id: AgentId,
    pub iteration: u32,
    pub is_demo: bool,
    pub succeeded: bool,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    #[specta(type = specta_typescript::Number)]
    pub input_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cost_usd: Option<f64>,
    pub incomplete_metrics: bool,
    /// The counts as the CLI reported them, each `None` when not reported (FTR-USAGE), from the
    /// invocation's usage record. Absent when it has none: `input_tokens` and `output_tokens`
    /// are then the only counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_tokens: Option<crate::ReportedTokens>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reported_tool_calls: Vec<CustomAgentReportedToolCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_kpis: Vec<CustomAgentKpi>,
    /// The prompts the agent was given, as source-attributed parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<crate::ComposedPromptBundle>,
    /// One output check per attempt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_validation: Vec<crate::OutputValidationRecord>,
    /// Tokens and cost per model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<crate::session_runtime::InvocationModelUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_class: Option<crate::harness::AdapterErrorClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// Why the guard stopped it, when it was stopped as stuck.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stuck: Option<crate::session_runtime::StuckDetails>,
    /// Where a fallback moved it, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<InvocationMove>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<crate::session_runtime::InvocationKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<crate::SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<crate::TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<crate::CardId>,
    /// The sub-agents it started, as its end recorded them. `None`: not recorded (a run still
    /// going, or from before tracing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_agent_count: Option<u32>,
    /// Those of its kept sub-agents that failed, read from the store with the record. `None`:
    /// none failed, or the record holds no sub-agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_agents_failed: Option<u32>,
}

/// A fallback move of one invocation: what it was meant to run on and what it ran on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InvocationMove {
    pub meant_harness_id: crate::HarnessId,
    pub meant_model: String,
    /// The harness and model it ran on in the end.
    pub harness_id: crate::HarnessId,
    pub model: String,
    /// The failure class of the attempt before the move.
    pub reason: crate::harness::AdapterErrorClass,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invocation_record_defaults_and_round_trip() -> Result<(), serde_json::Error> {
        let minimal = r#"{
            "id": "inv_1",
            "run_id": "run_1",
            "node_id": "node_1",
            "agent_id": "agt_1",
            "iteration": 1,
            "is_demo": false,
            "succeeded": true,
            "started_at_utc_ms": 1700000000000,
            "duration_ms": 250,
            "input_tokens": 100,
            "output_tokens": 50,
            "incomplete_metrics": false
        }"#;
        let parsed: InvocationRecord = serde_json::from_str(minimal)?;
        assert_eq!(parsed.cost_usd, None);
        assert_eq!(parsed.reasoning_text, None);
        assert!(parsed.reported_tool_calls.is_empty());
        assert!(parsed.custom_kpis.is_empty());

        let full = InvocationRecord {
            id: "inv_2".to_owned(),
            run_id: RunId::from("run_2"),
            node_id: NodeId::from("node_2"),
            agent_id: AgentId::from("agt_2"),
            iteration: 2,
            is_demo: true,
            succeeded: true,
            started_at_utc_ms: 1700000001000,
            duration_ms: 400,
            input_tokens: 120,
            output_tokens: 80,
            cost_usd: Some(0.012),
            incomplete_metrics: false,
            reasoning_text: Some("checked inputs".to_owned()),
            reported_tool_calls: vec![CustomAgentReportedToolCall {
                name: "search".to_owned(),
                summary: Some("2 hits".to_owned()),
                duration_ms: Some(15),
            }],
            custom_kpis: vec![CustomAgentKpi {
                label: "score".to_owned(),
                value: 0.95,
                unit: Some("ratio".to_owned()),
            }],
            prompt: None,
            output_validation: Vec::new(),
            usage: Vec::new(),
            error_class: None,
            error_message: None,
            stuck: None,
            moved: None,
            kind: None,
            session_id: None,
            turn_id: None,
            card_id: None,
            sub_agent_count: Some(3),
            sub_agents_failed: Some(1),
            reported_tokens: None,
        };
        let encoded = serde_json::to_string(&full)?;
        let decoded: InvocationRecord = serde_json::from_str(&encoded)?;
        assert_eq!(decoded, full);
        Ok(())
    }
}

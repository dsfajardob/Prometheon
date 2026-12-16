//! Pure one-agent authored flow constructor for trial runs (FTR-TRIAL).

use flow_contracts::{
    AgentId, AgentOverride, EdgeInteraction, EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode,
    NodeId, NodeKind, NodePosition, PortId, default_ports_for_kind, ports,
};

/// Canonical node identifier of the single agent node inside a [`trial_flow`] graph.
pub const TRIAL_AGENT_NODE_ID: &str = "trial_agent";

fn node(id: &str, label: &str, x: f64, kind: NodeKind) -> FlowNode {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        position: NodePosition { x, y: 0.0 },
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

/// Builds a valid authored one-agent [`FlowGraph`] (`Start -> Agent(brief) -> End`) for a trial run.
#[must_use]
pub fn trial_flow(agent_id: &AgentId, brief: &str) -> FlowGraph {
    let overrides = AgentOverride {
        main_prompt: Some(brief.to_owned()),
        ..AgentOverride::default()
    };
    FlowGraph {
        id: FlowId::new(format!("trial_{agent_id}")),
        name: format!("Trial ({agent_id})"),
        description: String::new(),
        nodes: vec![
            node("start", "Start", 0.0, NodeKind::Start {}),
            node(
                TRIAL_AGENT_NODE_ID,
                agent_id.as_str(),
                280.0,
                NodeKind::Agent {
                    agent_id: Some(agent_id.clone()),
                    overrides: Some(overrides),
                    output_globs: Vec::new(),
                    required_output: None,
                },
            ),
            node("end", "End", 560.0, NodeKind::End {}),
        ],
        edges: vec![FlowEdge {
            id: "e_start_trial".to_owned(),
            source_node: NodeId::from("start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from(TRIAL_AGENT_NODE_ID),
            target_port: PortId::from(ports::HARNESS_IN_FEEDBACK),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::OutputHandoff),
        }],
        ui_meta: None,
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, num::NonZeroU32, path::Path, sync::Arc};

    use flow_contracts::{
        AgentInvocation, AgentNotRunnableReason, AgentProfile, AgentRuntimeConfig,
        CliHarnessBackend, EffortId, HarnessCapabilities, HarnessCommandLine, HarnessDescriptor,
        HarnessDetection, HarnessId, HarnessRegistry, InvocationBudgets, LoginState,
        OutputContract, ToolPermissions, ValidationError,
    };

    use super::*;
    use crate::{bind_flow_graph, validate_authored_flow, validate_flow};

    struct StubClaude;
    impl CliHarnessBackend for StubClaude {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("ClaudeCode")
        }
        fn class_name(&self) -> &'static str {
            "ClaudeCodeHarness"
        }
        fn display_name(&self) -> &'static str {
            "Claude Code"
        }
        fn binary_name(&self) -> &'static str {
            "claude"
        }
        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }
        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities::default()
        }
        fn build_agent_invocation_args(
            &self,
            _: &str,
            _: Option<EffortId>,
            _: &str,
            p: &str,
            _: &[String],
        ) -> Vec<String> {
            vec!["--print".into(), "--".into(), p.into()]
        }
        fn build_invocation(&self, inv: &AgentInvocation) -> HarnessCommandLine {
            HarnessCommandLine {
                program: "claude".into(),
                args: vec!["--print".into(), "--".into(), inv.prompt.clone()],
                ..Default::default()
            }
        }
    }

    struct StubRegistry;
    impl HarnessRegistry for StubRegistry {
        fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
            (id.as_str() == "ClaudeCode")
                .then(|| Arc::new(StubClaude) as Arc<dyn CliHarnessBackend>)
        }
        fn descriptor(&self, _: &HarnessId) -> Option<HarnessDescriptor> {
            None
        }
        fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
            vec![Arc::new(StubClaude)]
        }
    }

    #[test]
    fn trial_flow_validates_binds_brief_and_reports_typed_binder_errors() {
        let aid = AgentId::from("agt_trial_1");
        let brief = "Check edge cases in parser";
        let authored = trial_flow(&aid, brief);
        assert!(validate_authored_flow(&authored).is_ok());

        let profile = AgentProfile {
            id: aid.clone(),
            project_id: None,
            name: "Reviewer".into(),
            role: "Review".into(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-sonnet-4-6".into(),
                effort: None,
                system_prompt: "Be concise.".into(),
                main_prompt: "Replaced by brief".into(),
                tools: ToolPermissions {
                    read: true,
                    edit: false,
                    shell: false,
                    web: false,
                    library_item_ids: Vec::new(),
                },
            },
            output_contract: OutputContract::Any,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN,
                max_turns: None,
                max_consults: None,
            },
            ui_meta: None,
            created_at_utc_ms: 0,
            updated_at_utc_ms: 0,
        };
        let agents = BTreeMap::from([(aid.clone(), profile)]);
        let installed = vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("1.0".into()),
            resolved_path: Some("/bin/claude".into()),
            login: LoginState::SignedIn,
        }];

        let bound = bind_flow_graph(
            authored.clone(),
            Path::new("/ws"),
            None,
            None,
            &agents,
            &installed,
            &StubRegistry,
            None,
        );
        assert!(bound.as_ref().is_ok_and(|g| validate_flow(g).is_ok() && g.nodes.iter().any(|n| {
            matches!(&n.kind, NodeKind::Harness { prompt_template, agent_id: Some(id), .. } if prompt_template == brief && id == &aid)
        })));
        assert_eq!(
            bind_flow_graph(
                authored.clone(),
                Path::new("/ws"),
                None,
                None,
                &BTreeMap::new(),
                &installed,
                &StubRegistry,
                None
            ),
            Err(vec![ValidationError::UnknownAgent {
                node_id: NodeId::from(TRIAL_AGENT_NODE_ID),
                agent_id: aid.clone()
            }]),
        );
        assert_eq!(
            bind_flow_graph(
                authored,
                Path::new("/ws"),
                None,
                None,
                &agents,
                &[],
                &StubRegistry,
                None
            ),
            Err(vec![ValidationError::AgentNotRunnable {
                node_id: NodeId::from(TRIAL_AGENT_NODE_ID),
                agent_id: aid,
                reason: AgentNotRunnableReason::HarnessNotInstalled {
                    harness_id: HarnessId::new("ClaudeCode")
                },
            }]),
        );
    }
}

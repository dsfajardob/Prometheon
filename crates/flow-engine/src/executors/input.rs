use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, NodeExecutionRequest, NodeExecutionResult, NodeExecutor,
    NodeKind, PortId, ports,
};

use super::build_broadcast_outputs;

/// [`NodeExecutor`] for static/entry `Input` nodes (`Workspace`, `Text`, `Json`, `Asset`, `Skip`).
#[derive(Clone, Copy, Debug, Default)]
pub struct InputExecutor;

#[async_trait]
impl NodeExecutor for InputExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let value = match &req.node.kind {
            NodeKind::Input { value } => value,
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => {
                return Err(ContractError::InvalidInput(format!(
                    "InputExecutor cannot execute non-Input node '{}'",
                    req.node.id
                )));
            }
        };

        let outputs = build_broadcast_outputs(&req.node, PortId::from(ports::INPUT_OUT), value);

        Ok(NodeExecutionResult {
            outputs,
            ..NodeExecutionResult::default()
        })
    }
}

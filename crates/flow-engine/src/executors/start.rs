use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, FlowValue, NodeExecutionRequest, NodeExecutionResult,
    NodeExecutor, NodeKind, PortId, ports,
};

use super::build_broadcast_outputs;

/// [`NodeExecutor`] for flow entry `Start` nodes (`▷ Start`).
#[derive(Clone, Copy, Debug, Default)]
pub struct StartExecutor;

#[async_trait]
impl NodeExecutor for StartExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        match &req.node.kind {
            NodeKind::Start {} => {}
            NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. } => {
                return Err(ContractError::InvalidInput(format!(
                    "StartExecutor cannot execute non-Start node '{}'",
                    req.node.id
                )));
            }
        }

        let start_val = FlowValue::Text("start".to_owned());
        let outputs =
            build_broadcast_outputs(&req.node, PortId::from(ports::START_OUT), &start_val);

        Ok(NodeExecutionResult {
            outputs,
            ..NodeExecutionResult::default()
        })
    }
}

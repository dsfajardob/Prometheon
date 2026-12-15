use async_trait::async_trait;
use flow_contracts::{
    ContractResult, FlowValue, NodeExecutionRequest, NodeExecutionResult, NodeExecutor, PortId,
    ports,
};

use super::build_broadcast_outputs;

/// [`NodeExecutor`] for flow entry `Start` nodes (`▷ Start`).
#[derive(Clone, Copy, Debug, Default)]
pub struct StartExecutor;

#[async_trait]
impl NodeExecutor for StartExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let start_val = FlowValue::Text("start".to_owned());
        let outputs =
            build_broadcast_outputs(&req.node, PortId::from(ports::START_OUT), &start_val);

        Ok(NodeExecutionResult {
            outputs,
            ..NodeExecutionResult::default()
        })
    }
}

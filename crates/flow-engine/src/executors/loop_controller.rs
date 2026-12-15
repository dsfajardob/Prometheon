use std::collections::BTreeMap;

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, FlowValue, NodeExecutionRequest, NodeExecutionResult,
    NodeExecutor, NodeKind, PortId, ports,
};

/// [`NodeExecutor`] for the entry pass-through of `LoopController` nodes.
///
/// End-of-round break rule evaluation is a pure scheduling decision handled by the coordinator's
/// planner via `evaluate_loop_break`.
#[derive(Clone, Copy, Debug, Default)]
pub struct LoopControllerExecutor;

#[async_trait]
impl NodeExecutor for LoopControllerExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        match &req.node.kind {
            NodeKind::LoopController { .. } => {}
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Harness { .. } => {
                return Err(ContractError::InvalidInput(format!(
                    "LoopControllerExecutor cannot execute non-LoopController node '{}'",
                    req.node.id
                )));
            }
        }

        let entry_value = select_loop_entry_value(&req.inputs);
        let mut outputs = BTreeMap::new();
        outputs.insert(PortId::from(ports::LOOP_CONTINUE), entry_value);
        outputs.insert(PortId::from(ports::LOOP_EXIT), FlowValue::Skip);
        outputs.insert(PortId::from(ports::LOOP_BREAK_REASON), FlowValue::Skip);

        Ok(NodeExecutionResult {
            outputs,
            ..NodeExecutionResult::default()
        })
    }
}

#[must_use]
fn select_loop_entry_value(inputs: &BTreeMap<PortId, FlowValue>) -> FlowValue {
    if let Some(val) = inputs.get(&PortId::from(ports::LOOP_IN))
        && !val.is_skip()
    {
        return val.clone();
    }
    for val in inputs.values() {
        if !val.is_skip() {
            return val.clone();
        }
    }
    FlowValue::Json(serde_json::Value::Null)
}

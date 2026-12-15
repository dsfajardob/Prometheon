use std::collections::BTreeMap;

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, FlowValue, NodeExecutionRequest, NodeExecutionResult,
    NodeExecutor, NodeKind, PortId, ports,
};

use crate::loop_eval::evaluate_loop_break;

/// [`NodeExecutor`] for bounded iterative `LoopController` nodes.
///
/// Handles both loop entry (`req.loop_evaluation == None`) and end-of-round break evaluation
/// (`req.loop_evaluation == Some(...)`) purely over immutable request inputs.
#[derive(Clone, Copy, Debug, Default)]
pub struct LoopControllerExecutor;

#[async_trait]
impl NodeExecutor for LoopControllerExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let policy = match &req.node.kind {
            NodeKind::LoopController { policy } => policy,
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Harness { .. } => {
                return Err(ContractError::InvalidInput(format!(
                    "LoopControllerExecutor cannot execute non-LoopController node '{}'",
                    req.node.id
                )));
            }
        };

        match req.loop_evaluation {
            None => {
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
            Some(eval_input) => {
                let feedback_value =
                    select_loop_feedback_value(&req.inputs, &eval_input.entry_value);

                match evaluate_loop_break(policy, &eval_input.context, &eval_input.evaluation_outputs)
                {
                    None => {
                        let mut outputs = BTreeMap::new();
                        outputs.insert(PortId::from(ports::LOOP_CONTINUE), feedback_value);
                        outputs.insert(PortId::from(ports::LOOP_EXIT), FlowValue::Skip);
                        outputs.insert(PortId::from(ports::LOOP_BREAK_REASON), FlowValue::Skip);

                        Ok(NodeExecutionResult {
                            outputs,
                            quota_status: eval_input.context.quota,
                            ..NodeExecutionResult::default()
                        })
                    }
                    Some(reason) => {
                        let reason_json = serde_json::to_value(&reason).map_err(|err| {
                            ContractError::Other(format!("failed to serialize BreakReason: {err}"))
                        })?;

                        let mut outputs = BTreeMap::new();
                        outputs.insert(PortId::from(ports::LOOP_EXIT), feedback_value);
                        outputs.insert(
                            PortId::from(ports::LOOP_BREAK_REASON),
                            FlowValue::Json(reason_json),
                        );
                        outputs.insert(PortId::from(ports::LOOP_CONTINUE), FlowValue::Skip);

                        Ok(NodeExecutionResult {
                            outputs,
                            quota_status: eval_input.context.quota,
                            break_reason: Some(reason),
                            ..NodeExecutionResult::default()
                        })
                    }
                }
            }
        }
    }
}

#[must_use]
pub(crate) fn select_loop_entry_value(inputs: &BTreeMap<PortId, FlowValue>) -> FlowValue {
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

#[must_use]
pub(crate) fn select_loop_feedback_value(
    feedback_inputs: &BTreeMap<PortId, FlowValue>,
    fallback: &FlowValue,
) -> FlowValue {
    if let Some(val) = feedback_inputs.get(&PortId::from(ports::LOOP_FEEDBACK))
        && !val.is_skip()
    {
        return val.clone();
    }
    for val in feedback_inputs.values() {
        if !val.is_skip() {
            return val.clone();
        }
    }
    fallback.clone()
}

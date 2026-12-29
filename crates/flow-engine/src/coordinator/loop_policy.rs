use std::{collections::BTreeMap, fmt::Write as _};

use flow_contracts::{
    BreakReason, ExecutionContext, FlowNode, FlowValue, LoopPolicy, NodeId, PortId, QuotaStatus,
    default_ports_for_kind, ports,
};

use crate::loop_eval::{evaluate_data_predicate, evaluate_loop_break};

pub(super) struct CheckerFeedback<'a> {
    pub(super) node_id: &'a NodeId,
    pub(super) label: &'a str,
    pub(super) outputs: &'a BTreeMap<PortId, FlowValue>,
    pub(super) delivered: BTreeMap<PortId, FlowValue>,
}

pub(super) fn build_skip_outputs(node: &FlowNode) -> BTreeMap<PortId, FlowValue> {
    let mut outputs = BTreeMap::new();
    if node.outputs.is_empty() {
        let (_, default_outputs) = default_ports_for_kind(&node.kind);
        for port in default_outputs {
            outputs.insert(port.id, FlowValue::Skip);
        }
    } else {
        for port in &node.outputs {
            outputs.insert(port.id.clone(), FlowValue::Skip);
        }
    }
    outputs
}

fn select_loop_eval_primary<'a>(
    eval_outputs: &'a BTreeMap<PortId, FlowValue>,
    fallback: &'a FlowValue,
) -> &'a FlowValue {
    if let Some(val) = eval_outputs.get(&PortId::from(ports::HARNESS_OUT_RESULT))
        && matches!(val, FlowValue::Json(_))
    {
        return val;
    }
    if let Some(val) = eval_outputs.get(&PortId::from(ports::LOOP_FEEDBACK))
        && matches!(val, FlowValue::Json(_))
    {
        return val;
    }
    for val in eval_outputs.values() {
        if matches!(val, FlowValue::Json(_)) {
            return val;
        }
    }
    fallback
}

fn checker_eval_outputs(checker: &CheckerFeedback<'_>) -> BTreeMap<PortId, FlowValue> {
    let mut outputs = checker.outputs.clone();
    for (port_id, val) in &checker.delivered {
        if !val.is_skip() || !outputs.contains_key(port_id) {
            outputs.insert(port_id.clone(), val.clone());
        }
    }
    outputs
}

fn evaluate_loop_exit_when(
    expr: &str,
    loop_id: &NodeId,
    iteration: u32,
    eval_outputs: &BTreeMap<PortId, FlowValue>,
    feedback_value: &FlowValue,
    checkers: &[CheckerFeedback<'_>],
    given: &BTreeMap<String, String>,
) -> bool {
    if checkers.len() >= 2 {
        return checkers.iter().all(|checker| {
            let c_outputs = checker_eval_outputs(checker);
            let c_feedback = select_loop_feedback_value(&checker.delivered, &FlowValue::Skip);
            let primary = select_loop_eval_primary(&c_outputs, c_feedback);
            let eval_ctx = with_given(
                crate::expr::build_eval_context(
                    primary,
                    Some(&c_outputs),
                    None,
                    iteration,
                    Some(loop_id),
                ),
                given,
            );
            crate::expr::eval_when(expr, &eval_ctx).unwrap_or(false)
        });
    }
    let primary = select_loop_eval_primary(eval_outputs, feedback_value);
    let eval_ctx = with_given(
        crate::expr::build_eval_context(
            primary,
            Some(eval_outputs),
            None,
            iteration,
            Some(loop_id),
        ),
        given,
    );
    crate::expr::eval_when(expr, &eval_ctx).unwrap_or(false)
}

/// A condition's context with the values the session was given, read as `given.<name>`.
pub(super) fn with_given(
    mut ctx: serde_json::Value,
    given: &BTreeMap<String, String>,
) -> serde_json::Value {
    if let Some(map) = ctx.as_object_mut() {
        map.insert(
            flow_contracts::GIVEN_ROOT.to_owned(),
            serde_json::json!(given),
        );
    }
    ctx
}

pub(super) fn evaluate_loop_round_break(
    policy: &LoopPolicy,
    ctx: &ExecutionContext,
    loop_id: &NodeId,
    eval_outputs: &BTreeMap<PortId, FlowValue>,
    feedback_value: &FlowValue,
    checkers: &[CheckerFeedback<'_>],
    given: &BTreeMap<String, String>,
) -> Option<BreakReason> {
    let exit_when = policy
        .exit_when
        .as_deref()
        .map(str::trim)
        .filter(|expr| !expr.is_empty());
    if checkers.len() >= 2 {
        let checker_outputs: Vec<BTreeMap<PortId, FlowValue>> =
            checkers.iter().map(checker_eval_outputs).collect();
        for (predicate_index, predicate) in policy.until_data.iter().enumerate() {
            if checker_outputs
                .iter()
                .all(|c_outputs| evaluate_data_predicate(predicate, c_outputs))
            {
                return Some(BreakReason::DataConditionMet { predicate_index });
            }
        }
        if let Some(expr) = exit_when
            && evaluate_loop_exit_when(
                expr,
                loop_id,
                ctx.iteration,
                eval_outputs,
                feedback_value,
                checkers,
                given,
            )
        {
            return Some(BreakReason::DataConditionMet { predicate_index: 0 });
        }
        let without_data = LoopPolicy {
            max_iterations: policy.max_iterations,
            max_duration_ms: policy.max_duration_ms,
            max_loop_tokens: policy.max_loop_tokens,
            max_run_tokens: policy.max_run_tokens,
            break_on_quota_warning: policy.break_on_quota_warning,
            until_data: Vec::new(),
            exit_when: None,
        };
        return evaluate_loop_break(&without_data, ctx, eval_outputs);
    }

    let mut break_reason = evaluate_loop_break(policy, ctx, eval_outputs);
    let exit_when_matched = exit_when.is_some_and(|expr| {
        evaluate_loop_exit_when(
            expr,
            loop_id,
            ctx.iteration,
            eval_outputs,
            feedback_value,
            checkers,
            given,
        )
    });
    if exit_when_matched && !matches!(break_reason, Some(BreakReason::DataConditionMet { .. })) {
        break_reason = Some(BreakReason::DataConditionMet { predicate_index: 0 });
    }
    break_reason
}

fn flow_value_feedback_text(value: &FlowValue) -> Option<String> {
    match value {
        FlowValue::Text(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        FlowValue::Json(v) => {
            if let Some(s) = v.as_str() {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            } else if !v.is_null() {
                serde_json::to_string_pretty(v).ok()
            } else {
                None
            }
        }
        FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => None,
    }
}

pub(super) fn combine_checker_feedback(
    checkers: &[CheckerFeedback<'_>],
    fallback: &FlowValue,
) -> FlowValue {
    let mut combined = String::new();
    for checker in checkers {
        let val = select_loop_feedback_value(&checker.delivered, &FlowValue::Skip);
        let Some(text) = flow_value_feedback_text(val) else {
            continue;
        };
        if !combined.is_empty() {
            combined.push_str("\n\n");
        }
        let _ = write!(&mut combined, "### {}\n{text}", checker.label);
    }
    if combined.is_empty() {
        fallback.clone()
    } else {
        FlowValue::Text(combined)
    }
}

pub(super) fn select_loop_feedback_value<'a>(
    feedback_inputs: &'a BTreeMap<PortId, FlowValue>,
    fallback: &'a FlowValue,
) -> &'a FlowValue {
    if let Some(val) = feedback_inputs.get(&PortId::from(ports::LOOP_FEEDBACK))
        && !val.is_skip()
    {
        return val;
    }
    for val in feedback_inputs.values() {
        if !val.is_skip() {
            return val;
        }
    }
    fallback
}

pub(super) const fn break_reason_requires_rollback(reason: &BreakReason) -> bool {
    match reason {
        BreakReason::QuotaTriggered {
            status: QuotaStatus::Exhausted { .. },
        }
        | BreakReason::TimeoutReached => true,
        BreakReason::DataConditionMet { .. }
        | BreakReason::MaxIterationsReached
        | BreakReason::LoopTokenBudgetReached
        | BreakReason::RunTokenBudgetReached
        | BreakReason::QuotaTriggered {
            status: QuotaStatus::Healthy | QuotaStatus::Warning { .. },
        } => false,
    }
}

const fn quota_severity(status: &QuotaStatus) -> u8 {
    match status {
        QuotaStatus::Healthy => 0,
        QuotaStatus::Warning { .. } => 1,
        QuotaStatus::Exhausted { .. } => 2,
    }
}

pub(super) fn update_worst_quota(current: &mut QuotaStatus, candidate: &QuotaStatus) {
    if quota_severity(candidate) > quota_severity(current) {
        candidate.clone_into(current);
    }
}

use std::collections::BTreeMap;

use flow_contracts::{
    BreakReason, DataPredicate, ExecutionContext, FlowValue, LoopPolicy, PortId, QuotaStatus,
};

/// Evaluates whether a bounded loop should terminate given its `LoopPolicy`,
/// the current `ExecutionContext`, and the outputs from the latest iteration.
///
/// Pure function following exact SPEC-001 priority order:
/// 1. `policy.until_data` predicates (in index order)
/// 2. `ctx.quota` (`Exhausted` always; `Warning` iff `policy.break_on_quota_warning`)
/// 3. `policy.max_iterations`
/// 4. `policy.max_duration_ms`
/// 5. `policy.max_loop_tokens`
/// 6. `policy.max_run_tokens`
/// 7. `None` (continue iterating)
#[must_use]
pub fn evaluate_loop_break(
    policy: &LoopPolicy,
    ctx: &ExecutionContext,
    outputs: &BTreeMap<PortId, FlowValue>,
) -> Option<BreakReason> {
    for (predicate_index, predicate) in policy.until_data.iter().enumerate() {
        if evaluate_data_predicate(predicate, outputs) {
            return Some(BreakReason::DataConditionMet { predicate_index });
        }
    }

    match &ctx.quota {
        QuotaStatus::Exhausted { .. } => {
            return Some(BreakReason::QuotaTriggered {
                status: ctx.quota.clone(),
            });
        }
        QuotaStatus::Warning { .. } => {
            if policy.break_on_quota_warning {
                return Some(BreakReason::QuotaTriggered {
                    status: ctx.quota.clone(),
                });
            }
        }
        QuotaStatus::Healthy => {}
    }

    if ctx.iteration >= policy.max_iterations.get() {
        return Some(BreakReason::MaxIterationsReached);
    }

    if let Some(max_duration_ms) = policy.max_duration_ms
        && ctx.elapsed_ms >= max_duration_ms
    {
        return Some(BreakReason::TimeoutReached);
    }

    if let Some(max_loop_tokens) = policy.max_loop_tokens
        && ctx.loop_tokens.total() >= max_loop_tokens
    {
        return Some(BreakReason::LoopTokenBudgetReached);
    }

    if let Some(max_run_tokens) = policy.max_run_tokens
        && ctx.run_tokens.total() >= max_run_tokens
    {
        return Some(BreakReason::RunTokenBudgetReached);
    }

    None
}

pub(crate) fn evaluate_data_predicate(
    predicate: &DataPredicate,
    outputs: &BTreeMap<PortId, FlowValue>,
) -> bool {
    match predicate {
        DataPredicate::Equals { port, expected } => {
            let Some(value) = outputs.get(port) else {
                return false;
            };
            match value {
                FlowValue::Json(v) => v == expected,
                FlowValue::Text(s) => expected.as_str() == Some(s.as_str()),
                FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => false,
            }
        }
        DataPredicate::JsonPointerTruthy { port, pointer } => {
            let Some(FlowValue::Json(root)) = outputs.get(port) else {
                return false;
            };
            let target = lookup_json_pointer(root, pointer);
            target.is_some_and(is_json_truthy)
        }
        DataPredicate::NumberAtLeast { port, pointer, min } => {
            let Some(FlowValue::Json(root)) = outputs.get(port) else {
                return false;
            };
            let target = lookup_json_pointer(root, pointer);
            target
                .and_then(serde_json::Value::as_f64)
                .is_some_and(|n| n >= *min)
        }
    }
}

fn lookup_json_pointer<'a>(
    root: &'a serde_json::Value,
    pointer: &str,
) -> Option<&'a serde_json::Value> {
    if pointer.is_empty() {
        Some(root)
    } else {
        root.pointer(pointer)
    }
}

fn is_json_truthy(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        serde_json::Value::String(s) => !s.is_empty(),
        serde_json::Value::Array(arr) => !arr.is_empty(),
        serde_json::Value::Object(obj) => !obj.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::TokenUsage;
    use serde_json::json;

    use super::*;

    fn nz(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN)
    }

    fn base_policy() -> LoopPolicy {
        LoopPolicy {
            max_iterations: nz(5),
            max_duration_ms: Some(10_000),
            max_loop_tokens: Some(1_000),
            max_run_tokens: Some(5_000),
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        }
    }

    fn base_ctx() -> ExecutionContext {
        ExecutionContext {
            iteration: 1,
            elapsed_ms: 500,
            loop_tokens: TokenUsage {
                input_tokens: 100,
                output_tokens: 50,
            },
            run_tokens: TokenUsage {
                input_tokens: 200,
                output_tokens: 100,
            },
            quota: QuotaStatus::Healthy,
        }
    }

    #[test]
    fn continues_when_no_condition_met() {
        let policy = base_policy();
        let ctx = base_ctx();
        let outputs = BTreeMap::new();
        assert_eq!(evaluate_loop_break(&policy, &ctx, &outputs), None);
    }

    #[test]
    fn evaluates_all_data_predicate_variants() {
        let mut outputs = BTreeMap::new();
        outputs.insert(PortId::from("status"), FlowValue::Text("DONE".to_owned()));
        outputs.insert(
            PortId::from("result"),
            FlowValue::Json(json!({
                "tests_passed": true,
                "score": 92.5,
                "empty_str": "",
                "empty_arr": [],
                "empty_obj": {},
                "zero": 0,
                "zero_f": 0.0,
                "null_v": null,
                "false_v": false,
                "non_empty_arr": [1],
            })),
        );

        let mut policy = base_policy();
        policy.until_data = vec![
            DataPredicate::Equals {
                port: PortId::from("status"),
                expected: json!("PENDING"),
            },
            DataPredicate::Equals {
                port: PortId::from("status"),
                expected: json!("DONE"),
            },
        ];
        assert_eq!(
            evaluate_loop_break(&policy, &base_ctx(), &outputs),
            Some(BreakReason::DataConditionMet { predicate_index: 1 })
        );

        // JsonPointerTruthy: falsy values do not trigger, truthy values do
        policy.until_data = vec![
            DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/empty_str".to_owned(),
            },
            DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/empty_arr".to_owned(),
            },
            DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/empty_obj".to_owned(),
            },
            DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/zero".to_owned(),
            },
            DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/zero_f".to_owned(),
            },
            DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/null_v".to_owned(),
            },
            DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/false_v".to_owned(),
            },
            DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/non_empty_arr".to_owned(),
            },
        ];
        assert_eq!(
            evaluate_loop_break(&policy, &base_ctx(), &outputs),
            Some(BreakReason::DataConditionMet { predicate_index: 7 })
        );

        // Empty pointer checks root value itself
        policy.until_data = vec![DataPredicate::JsonPointerTruthy {
            port: PortId::from("result"),
            pointer: String::new(),
        }];
        assert_eq!(
            evaluate_loop_break(&policy, &base_ctx(), &outputs),
            Some(BreakReason::DataConditionMet { predicate_index: 0 })
        );

        // NumberAtLeast
        policy.until_data = vec![
            DataPredicate::NumberAtLeast {
                port: PortId::from("result"),
                pointer: "/score".to_owned(),
                min: 95.0,
            },
            DataPredicate::NumberAtLeast {
                port: PortId::from("result"),
                pointer: "/score".to_owned(),
                min: 92.5,
            },
        ];
        assert_eq!(
            evaluate_loop_break(&policy, &base_ctx(), &outputs),
            Some(BreakReason::DataConditionMet { predicate_index: 1 })
        );
    }

    #[test]
    fn enforces_exact_priority_ordering() {
        let mut outputs = BTreeMap::new();
        outputs.insert(
            PortId::from("result"),
            FlowValue::Json(json!({ "ok": true })),
        );

        let exhausted = QuotaStatus::Exhausted {
            provider: "claude".to_owned(),
            reset_unix_ms: Some(1_700_000_000_000),
        };

        // Every breaker condition is simultaneously satisfied.
        let mut policy = LoopPolicy {
            max_iterations: nz(3),
            max_duration_ms: Some(1_000),
            max_loop_tokens: Some(500),
            max_run_tokens: Some(1_000),
            break_on_quota_warning: true,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from("result"),
                pointer: "/ok".to_owned(),
            }],
            exit_when: None,
        };

        let mut ctx = ExecutionContext {
            iteration: 3,
            elapsed_ms: 2_000,
            loop_tokens: TokenUsage {
                input_tokens: 300,
                output_tokens: 300,
            },
            run_tokens: TokenUsage {
                input_tokens: 600,
                output_tokens: 600,
            },
            quota: exhausted.clone(),
        };

        // 1. until_data beats everything
        assert_eq!(
            evaluate_loop_break(&policy, &ctx, &outputs),
            Some(BreakReason::DataConditionMet { predicate_index: 0 })
        );

        // 2. QuotaStatus beats max_iterations, timeout, token budgets
        policy.until_data.clear();
        assert_eq!(
            evaluate_loop_break(&policy, &ctx, &outputs),
            Some(BreakReason::QuotaTriggered { status: exhausted })
        );

        // 3. max_iterations beats timeout, loop_tokens, run_tokens
        ctx.quota = QuotaStatus::Healthy;
        assert_eq!(
            evaluate_loop_break(&policy, &ctx, &outputs),
            Some(BreakReason::MaxIterationsReached)
        );

        // 4. max_duration_ms beats loop_tokens and run_tokens
        ctx.iteration = 2;
        assert_eq!(
            evaluate_loop_break(&policy, &ctx, &outputs),
            Some(BreakReason::TimeoutReached)
        );

        // 5. max_loop_tokens beats run_tokens
        ctx.elapsed_ms = 500;
        assert_eq!(
            evaluate_loop_break(&policy, &ctx, &outputs),
            Some(BreakReason::LoopTokenBudgetReached)
        );

        // 6. max_run_tokens triggers last
        ctx.loop_tokens = TokenUsage {
            input_tokens: 100,
            output_tokens: 100,
        };
        assert_eq!(
            evaluate_loop_break(&policy, &ctx, &outputs),
            Some(BreakReason::RunTokenBudgetReached)
        );

        // 7. None when all below threshold
        ctx.run_tokens = TokenUsage {
            input_tokens: 100,
            output_tokens: 100,
        };
        assert_eq!(evaluate_loop_break(&policy, &ctx, &outputs), None);
    }

    #[test]
    fn quota_warning_respects_policy_flag_and_exhausted_always_breaks() {
        let mut policy = base_policy();
        let mut ctx = base_ctx();
        let outputs = BTreeMap::new();

        ctx.quota = QuotaStatus::Warning {
            message: "80% daily limit reached".to_owned(),
        };
        policy.break_on_quota_warning = false;
        assert_eq!(evaluate_loop_break(&policy, &ctx, &outputs), None);

        policy.break_on_quota_warning = true;
        assert_eq!(
            evaluate_loop_break(&policy, &ctx, &outputs),
            Some(BreakReason::QuotaTriggered {
                status: ctx.quota.clone(),
            })
        );

        policy.break_on_quota_warning = false;
        ctx.quota = QuotaStatus::Exhausted {
            provider: "codex".to_owned(),
            reset_unix_ms: None,
        };
        assert_eq!(
            evaluate_loop_break(&policy, &ctx, &outputs),
            Some(BreakReason::QuotaTriggered {
                status: ctx.quota.clone(),
            })
        );
    }
}

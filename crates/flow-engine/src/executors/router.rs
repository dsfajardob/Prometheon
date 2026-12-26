use std::collections::BTreeMap;

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, FlowValue, GIVEN_ROOT, NodeExecutionRequest,
    NodeExecutionResult, NodeExecutor, NodeKind, PortId, RouterBranchRule, ports,
};

use crate::expr::{build_eval_context, eval_when};

/// Pure zero-LLM [`NodeExecutor`] for `NodeKind::Router` nodes.
///
/// Inspects the incoming payload, evaluates branch `when` predicates in order, emits the
/// payload on matching branch ports (or `is_default` fallback ports when no conditional rule
/// matched), and emits [`FlowValue::Skip`] on untaken branch ports.
#[derive(Clone, Copy, Debug, Default)]
pub struct RouterExecutor;

#[async_trait]
impl NodeExecutor for RouterExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let (route_field, routes) = match &req.node.kind {
            NodeKind::Router {
                route_field,
                routes,
            } => (route_field.as_deref(), routes.as_slice()),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::SubFlow { .. } => {
                return Err(ContractError::InvalidInput(format!(
                    "RouterExecutor cannot execute non-Router node '{}'",
                    req.node.id
                )));
            }
        };

        let input_value = select_router_input(&req.inputs);
        let mut eval_ctx = build_eval_context(
            &input_value,
            Some(&req.inputs),
            route_field,
            req.iteration,
            Some(&req.node.id),
        );
        // The values the session was given, read as `given.<name>` (STUDIO-02).
        if let Some(ctx) = eval_ctx.as_object_mut() {
            ctx.insert(GIVEN_ROOT.to_owned(), serde_json::json!(req.given));
        }

        let mut outputs = BTreeMap::new();
        if routes.is_empty() {
            outputs.insert(PortId::from(ports::ROUTER_OUT), input_value);
        } else {
            let taken = taken_routes(routes, |rule, expr_raw| {
                eval_when(expr_raw, &eval_ctx).map_err(|err| {
                    ContractError::InvalidInput(format!(
                        "router '{}' rule '{}' invalid expression '{}': {err}",
                        req.node.id, rule.id, expr_raw
                    ))
                })
            })?;
            for (rule, take_branch) in routes.iter().zip(taken) {
                let val = if take_branch {
                    input_value.clone()
                } else {
                    FlowValue::Skip
                };
                outputs.insert(port_for_rule(rule), val);
            }
        }

        for port in &req.node.outputs {
            outputs.entry(port.id.clone()).or_insert(FlowValue::Skip);
        }

        Ok(NodeExecutionResult {
            outputs,
            ..NodeExecutionResult::default()
        })
    }
}

/// Whether each of `routes` is taken: a route whose condition `holds`, a route with no
/// condition that is not a default, and the default routes when no condition held.
pub(crate) fn taken_routes<E>(
    routes: &[RouterBranchRule],
    mut holds: impl FnMut(&RouterBranchRule, &str) -> Result<bool, E>,
) -> Result<Vec<bool>, E> {
    let mut any_conditional_matched = false;
    let mut matched = Vec::with_capacity(routes.len());
    for rule in routes {
        matched.push(
            match rule
                .when
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(raw) => {
                    let res = holds(rule, raw)?;
                    any_conditional_matched |= res;
                    res
                }
                None => !rule.is_default,
            },
        );
    }
    // A pair on the answer's approval with no default takes its false route when the answer
    // cannot be read.
    let whens: Vec<Option<&str>> = routes.iter().map(|r| r.when.as_deref()).collect();
    let any_default = routes.iter().any(|r| r.is_default);
    let unread =
        crate::expr::unread_approval_branches(&whens, any_conditional_matched, any_default);
    Ok((routes.iter().zip(matched).zip(unread))
        .map(|((rule, m), u)| m || u || (rule.is_default && !any_conditional_matched))
        .collect())
}

#[must_use]
pub(crate) fn port_for_rule(rule: &RouterBranchRule) -> PortId {
    if let Some(port) = &rule.target_port {
        port.clone()
    } else if !rule.id.is_empty() {
        PortId::from(rule.id.as_str())
    } else {
        PortId::from(ports::ROUTER_OUT)
    }
}

#[must_use]
fn select_router_input(inputs: &BTreeMap<PortId, FlowValue>) -> FlowValue {
    if let Some(val) = inputs.get(&PortId::from(ports::ROUTER_IN))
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use flow_contracts::{FlowNode, NodeId, NodePosition, WorkspacePaths, default_ports_for_kind};
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn router_node(route_field: Option<&str>, routes: Vec<RouterBranchRule>) -> FlowNode {
        let kind = NodeKind::Router {
            route_field: route_field.map(str::to_owned),
            routes,
        };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from("router_1"),
            label: "Router".to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    }

    fn make_req(node: FlowNode, payload: FlowValue) -> NodeExecutionRequest {
        let mut inputs = BTreeMap::new();
        inputs.insert(PortId::from(ports::ROUTER_IN), payload);
        NodeExecutionRequest::new(
            flow_contracts::RunId::new("run_router_test"),
            WorkspacePaths::of(Path::new("/tmp/ws")),
            node,
            1,
            inputs,
            CancellationToken::new(),
            None,
        )
    }

    #[tokio::test]
    async fn router_branches_on_verdict_and_falls_back_to_default() -> TestResult {
        let node = router_node(
            Some("verdict"),
            vec![
                RouterBranchRule {
                    id: "approve".to_owned(),
                    label: Some("Approve".to_owned()),
                    when: Some("verdict == 'approved'".to_owned()),
                    is_default: false,
                    target_port: Some(PortId::from("port_approve")),
                },
                RouterBranchRule {
                    id: "fix".to_owned(),
                    label: Some("Fix".to_owned()),
                    when: Some("tag == 'needs_fix'".to_owned()),
                    is_default: false,
                    target_port: None,
                },
                RouterBranchRule {
                    id: "fallback".to_owned(),
                    label: Some("Default".to_owned()),
                    when: None,
                    is_default: true,
                    target_port: Some(PortId::from("port_default")),
                },
            ],
        );

        let approved_res = RouterExecutor
            .execute(make_req(
                node.clone(),
                FlowValue::Json(json!({ "verdict": "approved" })),
            ))
            .await?;
        assert!(matches!(
            approved_res.outputs.get(&PortId::from("port_approve")),
            Some(FlowValue::Json(_))
        ));
        assert_eq!(
            approved_res.outputs.get(&PortId::from("fix")),
            Some(&FlowValue::Skip)
        );
        assert_eq!(
            approved_res.outputs.get(&PortId::from("port_default")),
            Some(&FlowValue::Skip)
        );
        assert_eq!(approved_res.token_usage.total(), 0);

        let fallback_res = RouterExecutor
            .execute(make_req(
                node,
                FlowValue::Json(json!({ "verdict": "unknown" })),
            ))
            .await?;
        assert_eq!(
            fallback_res.outputs.get(&PortId::from("port_approve")),
            Some(&FlowValue::Skip)
        );
        assert_eq!(
            fallback_res.outputs.get(&PortId::from("fix")),
            Some(&FlowValue::Skip)
        );
        assert!(matches!(
            fallback_res.outputs.get(&PortId::from("port_default")),
            Some(FlowValue::Json(_))
        ));
        Ok(())
    }

    #[tokio::test]
    async fn router_routes_on_the_values_the_session_was_given() -> TestResult {
        let way = |id: &str| RouterBranchRule {
            id: id.to_owned(),
            label: None,
            when: Some(format!("given.way == '{id}' or given.way == 'all'")),
            is_default: true,
            target_port: None,
        };
        let node = router_node(None, vec![way("template"), way("picture")]);
        // (given way, the routes taken): an unknown or missing way takes the defaults.
        let rows: [(Option<&str>, [bool; 2]); 4] = [
            (Some("picture"), [false, true]),
            (Some("all"), [true, true]),
            (Some("other"), [true, true]),
            (None, [true, true]),
        ];
        for (given, want) in rows {
            let given: BTreeMap<String, String> = given
                .map(|w| ("way".to_owned(), w.to_owned()))
                .into_iter()
                .collect();
            let row = format!("{given:?}");
            let req = make_req(node.clone(), FlowValue::Text("go".to_owned())).with_given(given);
            let res = RouterExecutor.execute(req).await?;
            let got = ["template", "picture"].map(|p| {
                res.outputs
                    .get(&PortId::from(p))
                    .is_some_and(|v| !v.is_skip())
            });
            assert_eq!(got, want, "{row}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn router_with_empty_routes_emits_on_default_out_port() -> TestResult {
        let node = router_node(None, Vec::new());
        let res = RouterExecutor
            .execute(make_req(node, FlowValue::Text("pass".to_owned())))
            .await?;
        assert_eq!(
            res.outputs.get(&PortId::from(ports::ROUTER_OUT)),
            Some(&FlowValue::Text("pass".to_owned()))
        );
        Ok(())
    }
}

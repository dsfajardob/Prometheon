//! Pure semantic flow graph validator (zero I/O, `#![forbid(unsafe_code)]`).

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, CODE_TIMEOUT_MAX_SECS,
    EdgeInteraction, EdgeKind, FlowEdge, FlowGraph, FlowNode, FlowNodeTurnTask, FlowTurnDef,
    FlowValue, HarnessDescriptor, HarnessId, NodeId, NodeKind, OutputKind, OverrideLayer,
    PortDataType, StepId, StepMode, ValidateFlowResponse, ValidationDiagnostic, ValidationError,
    ValidationSeverity, ports,
};
use petgraph::{algo::tarjan_scc, graph::DiGraph};
use serde_json::Value;

use crate::{
    agent_binding::resolve_agent,
    break_rules::break_rule_problems,
    catalog_rules::model_supports_vision,
    code_program::{is_code_input_env_name, shown, validate_code_program},
    custom_program::is_valid_env_var_name,
    expr::{BinaryOp, Expr, ExprRoot, parse_expr},
    flow_context::node_contracts,
    session_engine::{
        advice::is_adviser,
        rounds::{repeat_problem_text, repeat_problems},
    },
    subflow_validation::TALK_LINE_INTO_SUBFLOW,
    validator::{hands_on_within_round, validate_flow},
};

/// Recommended upper bound on `LoopPolicy.max_iterations`; higher values emit a warning.
pub const MAX_RECOMMENDED_LOOP_ITERATIONS: u32 = 10;

/// Non-blocking warning code emitted when an enabled agent reviewing visual assets uses a model
/// explicitly marked `supports_vision: false`.
pub const REVIEWER_MODEL_LACKS_VISION_CODE: &str = "reviewer_model_lacks_vision";

/// External read-only context required by [`validate_flow_diagnostics`].
#[derive(Clone, Copy, Debug)]
pub struct ValidationContext<'a> {
    pub agents: &'a BTreeMap<AgentId, AgentProfile>,
    pub harnesses: &'a BTreeMap<HarnessId, HarnessDescriptor>,
    pub installed_harnesses: &'a BTreeSet<HarnessId>,
    pub disabled_nodes: &'a BTreeSet<NodeId>,
}

macro_rules! diag {
    ($v:expr, $sev:expr, $c:expr, $m:expr $(, $f:ident : $val:expr)* $(,)?) => {
        $v.push($sev, $c, $m.into(), |_d| { $(_d.$f = $val;)* })
    };
}
macro_rules! err {
    ($v:expr, $c:expr, $m:expr $(, $f:ident : $val:expr)* $(,)?) => {
        diag!($v, ValidationSeverity::Error, $c, $m $(, $f : $val)*)
    };
}
macro_rules! warn {
    ($v:expr, $c:expr, $m:expr $(, $f:ident : $val:expr)* $(,)?) => {
        diag!($v, ValidationSeverity::Warning, $c, $m $(, $f : $val)*)
    };
}

/// A node as a sentence names it: its label, else its id (the editor's `n.label || n.id`).
fn label_or_id(node: &FlowNode) -> &str {
    if node.label.is_empty() {
        node.id.as_str()
    } else {
        &node.label
    }
}

/// A node's trimmed label, else its id (the editor's `n.label.trim() || n.id`).
fn trimmed_label(node: &FlowNode) -> &str {
    let trimmed = node.label.trim();
    if trimmed.is_empty() {
        node.id.as_str()
    } else {
        trimmed
    }
}

/// Pure semantic validation of a [`FlowGraph`] against [`ValidationContext`].
#[must_use]
pub fn validate_flow_diagnostics(
    graph: &FlowGraph,
    ctx: &ValidationContext<'_>,
) -> ValidateFlowResponse {
    validate_step_diagnostics(graph, graph, ctx)
}

/// [`validate_flow_diagnostics`] of `graph`, one step of the session flow `flow` (a slice): what
/// its flow steps hand their flows may name the nodes of `flow` that run in an earlier step.
#[must_use]
pub fn validate_step_diagnostics(
    graph: &FlowGraph,
    flow: &FlowGraph,
    ctx: &ValidationContext<'_>,
) -> ValidateFlowResponse {
    let turns = graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
    let nodes = graph.nodes.iter().map(|n| (&n.id, n)).collect();
    let mut v = V {
        graph,
        flow,
        ctx,
        nodes,
        turns,
        tmap: BTreeMap::new(),
        errors: vec![],
        warnings: vec![],
    };
    for (idx, t) in turns.iter().enumerate() {
        if v.tmap.insert(&t.id, (idx, t)).is_some() {
            err!(v, "duplicate_turn_id", format!("Duplicate turn '{}'", t.id), turn_id: Some(t.id.clone()));
        }
    }
    v.check_base();
    v.check_turns();
    v.check_branches();
    v.check_loops();
    v.check_agents();
    if let Some(repeat) = graph.ui_meta.as_ref().and_then(|m| m.repeat.as_ref()) {
        let cards = turns
            .iter()
            .any(|t| t.step_mode == Some(StepMode::PerCardLoop));
        for problem in repeat_problems(repeat, cards) {
            err!(v, problem.code(), repeat_problem_text(&problem));
        }
        let contracts = node_contracts(graph, ctx.agents, &|n| v.disabled(n));
        for found in break_rule_problems(repeat.rules.as_deref().unwrap_or(&[]), &contracts) {
            match found.severity {
                ValidationSeverity::Error => v.errors.push(found),
                ValidationSeverity::Warning => v.warnings.push(found),
            }
        }
    }
    ValidateFlowResponse {
        valid: v.errors.is_empty(),
        errors: v.errors,
        warnings: v.warnings,
    }
}

struct V<'a> {
    graph: &'a FlowGraph,
    /// The whole flow `graph` is a step of; `graph` itself for a whole flow.
    flow: &'a FlowGraph,
    ctx: &'a ValidationContext<'a>,
    nodes: BTreeMap<&'a NodeId, &'a FlowNode>,
    turns: &'a [FlowTurnDef],
    tmap: BTreeMap<&'a StepId, (usize, &'a FlowTurnDef)>,
    errors: Vec<ValidationDiagnostic>,
    warnings: Vec<ValidationDiagnostic>,
}

impl V<'_> {
    fn push(
        &mut self,
        sev: ValidationSeverity,
        c: &str,
        m: String,
        f: impl FnOnce(&mut ValidationDiagnostic),
    ) {
        let mut d = ValidationDiagnostic {
            severity: sev,
            code: c.into(),
            message: m,
            node_id: None,
            edge_id: None,
            turn_id: None,
            loop_id: None,
        };
        f(&mut d);
        match sev {
            ValidationSeverity::Error => self.errors.push(d),
            ValidationSeverity::Warning => self.warnings.push(d),
        }
    }

    fn disabled(&self, n: &FlowNode) -> bool {
        let ui = n.ui_meta.as_ref();
        let ov_off = matches!(&n.kind, NodeKind::Agent { overrides: Some(ov), .. } if ov.enabled == Some(false));
        self.ctx.disabled_nodes.contains(&n.id)
            || ui.is_some_and(|m| {
                m.enabled == Some(false)
                    || m.override_patch
                        .as_ref()
                        .is_some_and(|o| o.enabled == Some(false))
            })
            || ov_off
    }

    fn is_loop_ctrl(&self, id: &NodeId) -> bool {
        self.nodes
            .get(id)
            .is_some_and(|n| matches!(n.kind, NodeKind::LoopController { .. }))
    }

    fn err_node(&mut self, code: &str, msg: impl Into<String>, node: &FlowNode) {
        err!(self, code, msg, node_id: Some(node.id.clone()), turn_id: turn_of(node).cloned());
    }

    fn warn_node(&mut self, code: &str, msg: impl Into<String>, node: &FlowNode) {
        warn!(self, code, msg, node_id: Some(node.id.clone()), turn_id: turn_of(node).cloned());
    }

    fn check_base(&mut self) {
        let mut starts = 0usize;
        for n in &self.graph.nodes {
            match &n.kind {
                NodeKind::Start {} => {
                    starts += 1;
                    if starts > 1 {
                        err!(self, "multiple_start_nodes", "Multiple Start nodes", node_id: Some(n.id.clone()));
                    }
                }
                NodeKind::Router { routes, .. } => {
                    for m in routes
                        .iter()
                        .filter_map(|r| r.when.as_deref())
                        .filter_map(expr_err)
                    {
                        self.err_node("invalid_expression", m, n);
                    }
                }
                NodeKind::LoopController { policy } => {
                    if let Some(m) = policy.exit_when.as_deref().and_then(expr_err) {
                        err!(self, "invalid_expression", m, node_id: Some(n.id.clone()), loop_id: Some(n.id.clone()), turn_id: turn_of(n).cloned());
                    }
                }
                NodeKind::Code {
                    timeout_secs,
                    env_names,
                    script,
                    program,
                    ..
                } => {
                    if *timeout_secs == 0 {
                        self.err_node(
                            "invalid_code_timeout",
                            "Code node timeout_secs must be > 0",
                            n,
                        );
                    } else if *timeout_secs > CODE_TIMEOUT_MAX_SECS {
                        self.err_node(
                            "invalid_code_timeout",
                            format!(
                                "Code node timeout_secs must be at most {CODE_TIMEOUT_MAX_SECS}"
                            ),
                            n,
                        );
                    }
                    for env_name in env_names {
                        if !is_valid_env_var_name(env_name) {
                            self.err_node(
                                "invalid_code_env_name",
                                format!("Invalid env_names entry '{env_name}'"),
                                n,
                            );
                        } else if is_code_input_env_name(env_name) {
                            self.err_node(
                                "invalid_code_env_name",
                                format!(
                                    "env_names entry '{env_name}' is kept for the program's inputs"
                                ),
                                n,
                            );
                        }
                    }
                    for problem in (program.iter())
                        .flat_map(|p| validate_code_program(p, script, trimmed_label(n)))
                    {
                        self.err_node(problem.code, problem.message, n);
                    }
                }
                NodeKind::Agent { .. }
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Harness { .. }
                | NodeKind::SubFlow { .. } => {}
            }
        }
        if starts == 0 {
            err!(self, "missing_start_node", "Missing Start");
        }
        if let Err(errs) = validate_flow(self.graph) {
            for e in errs {
                self.map_ve(e);
            }
        }
        for e in &self.graph.edges {
            if self
                .nodes
                .get(&e.target_node)
                .is_some_and(|n| matches!(n.kind, NodeKind::Start {}))
            {
                err!(self, "invalid_start_connection", "Targets Start", edge_id: Some(e.id.clone()), node_id: Some(e.target_node.clone()));
            }
            if let Some(m) = e.when.as_deref().and_then(expr_err) {
                let t = self
                    .nodes
                    .get(&e.source_node)
                    .and_then(|n| turn_of(n))
                    .cloned();
                err!(self, "invalid_expression", m, edge_id: Some(e.id.clone()), node_id: Some(e.source_node.clone()), turn_id: t);
            }
        }
    }

    fn map_ve(&mut self, err: ValidationError) {
        use ValidationError::{
            AgentNotChosen, AgentNotRunnable, DuplicateEdgeId, DuplicateNodeId,
            IncompatiblePortTypes, InvalidEndConnection, InvalidLoopBackTarget, InvalidOutputGlob,
            InvalidStopsYolo, MissingNode, MissingPort, RawCommandNode, UnguardedCycle,
            UnknownAgent,
        };
        let msg = format!("{err:?}");
        let (code, n, e) = match err {
            DuplicateNodeId { node_id } => ("duplicate_node_id", Some(node_id), None),
            DuplicateEdgeId { edge_id } => ("duplicate_edge_id", None, Some(edge_id)),
            MissingNode { edge_id, node_id } => ("missing_node", Some(node_id), Some(edge_id)),
            MissingPort {
                edge_id, node_id, ..
            } => ("missing_port", Some(node_id), Some(edge_id)),
            IncompatiblePortTypes { edge_id, .. } => {
                ("incompatible_port_types", None, Some(edge_id))
            }
            InvalidLoopBackTarget {
                edge_id,
                target_node,
                ..
            } => ("invalid_loop_back_target", Some(target_node), Some(edge_id)),
            InvalidEndConnection { edge_id, node_id } => {
                ("invalid_end_connection", Some(node_id), Some(edge_id))
            }
            UnguardedCycle { nodes } => ("unguarded_cycle", nodes.into_iter().next(), None),
            AgentNotChosen { node_id } => ("agent_not_chosen", Some(node_id), None),
            UnknownAgent { node_id, .. } => ("unknown_agent", Some(node_id), None),
            AgentNotRunnable { node_id, .. } => ("agent_not_runnable", Some(node_id), None),
            RawCommandNode { node_id } => ("raw_command_node", Some(node_id), None),
            InvalidOutputGlob { node_id, .. } => ("invalid_output_glob", Some(node_id), None),
            InvalidStopsYolo { node_id } => ("invalid_stops_yolo", Some(node_id), None),
        };
        err!(self, code, msg, node_id: n, edge_id: e);
    }

    fn check_turns(&mut self) {
        for n in &self.graph.nodes {
            if !matches!(
                n.kind,
                NodeKind::Agent { .. }
                    | NodeKind::Code { .. }
                    | NodeKind::Router { .. }
                    | NodeKind::LoopController { .. }
            ) {
                continue;
            }
            let refs: Vec<_> = turn_of(n)
                .into_iter()
                .chain(turn_tasks(n).iter().map(|t| &t.turn_id))
                .collect();
            if refs.is_empty() {
                err!(self, "missing_node_turn", "Needs step", node_id: Some(n.id.clone()));
            }
            for tid in refs {
                if !self.tmap.contains_key(tid) {
                    err!(self, "unknown_turn", format!("Unknown '{tid}'"), node_id: Some(n.id.clone()), turn_id: Some(tid.clone()));
                }
            }
        }
        let ui_talks = self
            .graph
            .ui_meta
            .as_ref()
            .and_then(|m| m.talk_lines.as_deref())
            .unwrap_or(&[]);
        for t in ui_talks {
            if let Some(tid) = &t.turn_id
                && !self.tmap.contains_key(tid)
            {
                err!(self, "unknown_turn", format!("Unknown '{tid}'"), edge_id: Some(t.id.clone()), turn_id: Some(tid.clone()));
            }
        }
        let mut dep = DiGraph::<&StepId, ()>::new();
        let imap: BTreeMap<_, _> = self
            .turns
            .iter()
            .map(|t| (&t.id, dep.add_node(&t.id)))
            .collect();
        for (idx, turn) in self.turns.iter().enumerate() {
            for req in turn.requires.as_deref().unwrap_or(&[]) {
                if req == &turn.id {
                    err!(self, "turn_requires_cycle", "Self req", turn_id: Some(turn.id.clone()));
                } else if let Some(&(ri, rt)) = self.tmap.get(req) {
                    if rt.order_index > turn.order_index
                        || (rt.order_index == turn.order_index && ri >= idx)
                    {
                        err!(self, "turn_requires_not_earlier", format!("Later '{req}'"), turn_id: Some(turn.id.clone()));
                    }
                    if let (Some(&f), Some(&t)) = (imap.get(&turn.id), imap.get(req)) {
                        dep.add_edge(f, t, ());
                    }
                } else {
                    err!(self, "unknown_required_turn", format!("Unknown '{req}'"), turn_id: Some(turn.id.clone()));
                }
            }
        }
        // A prerequisite names the output of a step that runs before this one.
        for turn in self.turns {
            for name in turn.prerequisite_outputs.as_deref().unwrap_or(&[]) {
                let earlier = self.turns.iter().any(|t| {
                    t.order_index < turn.order_index && t.output_name.as_ref() == Some(name)
                });
                if !earlier {
                    let msg = format!("No earlier step outputs '{name}'");
                    err!(self, "turn_requires_not_earlier", msg, turn_id: Some(turn.id.clone()));
                }
            }
        }
        for scc in tarjan_scc(&dep).into_iter().filter(|s| s.len() > 1) {
            let mut ids: Vec<_> = scc.into_iter().map(|i| dep[i]).collect();
            ids.sort();
            for tid in ids {
                err!(self, "turn_requires_cycle", "Circular req", turn_id: Some(tid.clone()));
            }
        }
        let named = crate::flow_context::context_problems(self.graph, self.ctx.agents, &|n| {
            self.disabled(n)
        });
        let flow_steps = crate::subflow_validation::subflow_node_problems(
            self.graph,
            self.flow,
            self.ctx.agents,
            &|n| self.disabled(n),
        );
        for found in crate::custom_turns::step_problems(self.graph, &|n| self.disabled(n))
            .into_iter()
            .chain(crate::mixed_flow::mixed_step_problems(self.turns))
            .chain(named)
            .chain(flow_steps)
        {
            match found.severity {
                ValidationSeverity::Error => self.errors.push(found),
                ValidationSeverity::Warning => self.warnings.push(found),
            }
        }
        for turn in self.turns {
            if turn
                .output_name
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
                && turn.output_kind.is_none()
            {
                continue;
            }
            let act: Vec<_> = self
                .graph
                .nodes
                .iter()
                .filter(|n| in_turn_active(n, &turn.id, self.disabled(n)))
                .collect();
            // A step with no enabled agent is reported by `step_problems`, declared output or not.
            if let Some(exp) = turn.output_kind
                && !act.is_empty()
                && !act
                    .iter()
                    .any(|n| matches_kind(exp, self.node_kind(n, &turn.id)))
            {
                err!(self, "turn_incompatible_output", format!("Expects {exp:?}"), turn_id: Some(turn.id.clone()));
            }
        }
    }

    fn node_kind(&self, node: &FlowNode, tid: &StepId) -> OutputKind {
        if let Some(k) = turn_tasks(node)
            .iter()
            .find(|t| &t.turn_id == tid)
            .and_then(|t| t.output_kind)
        {
            return k;
        }
        if let NodeKind::Code { output_kind, .. } | NodeKind::SubFlow { output_kind, .. } =
            &node.kind
        {
            return *output_kind;
        }
        let NodeKind::Agent {
            agent_id,
            required_output,
            ..
        } = &node.kind
        else {
            return OutputKind::Any;
        };
        let pk = agent_id
            .as_ref()
            .and_then(|id| self.ctx.agents.get(id))
            .map(|p| p.output_contract.kind());
        required_output
            .filter(|k| *k != OutputKind::Any)
            .or(pk)
            .unwrap_or(OutputKind::Any)
    }

    fn produces<'a>(
        &self,
        node: &'a FlowNode,
        target: OutputKind,
        seen: &mut BTreeSet<&'a NodeId>,
    ) -> bool
    where
        Self: 'a,
    {
        if !seen.insert(&node.id) {
            return false;
        }
        let tk = turn_of(node)
            .and_then(|id| self.tmap.get(id))
            .and_then(|(_, t)| t.output_kind);
        match &node.kind {
            NodeKind::Agent {
                agent_id,
                required_output,
                ..
            } => {
                if *required_output == Some(target)
                    || turn_tasks(node)
                        .iter()
                        .any(|t| t.output_kind == Some(target))
                {
                    return true;
                }
                if required_output.is_some_and(|k| k != OutputKind::Any) {
                    return false;
                }
                let pk = agent_id
                    .as_ref()
                    .and_then(|id| self.ctx.agents.get(id))
                    .map(|p| p.output_contract.kind());
                pk == Some(target)
                    || (pk.is_none_or(|k| k == OutputKind::Any) && tk == Some(target))
            }
            NodeKind::LoopController { .. } => {
                tk == Some(target)
                    || loop_members(node, self.graph).into_iter().any(|m| {
                        self.nodes
                            .get(m)
                            .is_some_and(|n| self.produces(n, target, seen))
                    })
            }
            NodeKind::Router { .. } => {
                tk == Some(target)
                    || self.graph.edges.iter().any(|e| {
                        e.target_node == node.id
                            && is_fwd_edge(e)
                            && self
                                .nodes
                                .get(&e.source_node)
                                .is_some_and(|s| self.produces(s, target, seen))
                    })
            }
            NodeKind::Code { output_kind, .. } => {
                *output_kind == target
                    || turn_tasks(node)
                        .iter()
                        .any(|t| t.output_kind == Some(target))
                    || (*output_kind == OutputKind::Any && tk == Some(target))
            }
            NodeKind::SubFlow { output_kind, .. } => {
                *output_kind == target || (*output_kind == OutputKind::Any && tk == Some(target))
            }
            NodeKind::Harness { .. } => tk == Some(target),
            NodeKind::Start {} | NodeKind::End {} | NodeKind::Input { .. } => false,
        }
    }

    fn check_branches(&mut self) {
        let loops: Vec<_> = (self.graph.nodes.iter())
            .filter(|n| matches!(n.kind, NodeKind::LoopController { .. }))
            .map(|n| loop_members(n, self.graph))
            .collect();
        // A condition inside a loop needs no default: what it holds back ends the round.
        let in_loop = |e: &FlowEdge| {
            (loops.iter()).any(|m| m.contains(&e.source_node) && m.contains(&e.target_node))
        };
        for e in &self.graph.edges {
            let src = self.nodes.get(&e.source_node).copied();
            let dt = src
                .and_then(|n| n.outputs.iter().find(|p| p.id == e.source_port))
                .map(|p| p.data_type);
            let t = src.and_then(turn_of);
            let cards_p = dt.is_none_or(|d| matches!(d, PortDataType::Json | PortDataType::Any));
            if e.fan_out == Some(true)
                && !(cards_p
                    && src
                        .is_some_and(|n| self.produces(n, OutputKind::Cards, &mut BTreeSet::new())))
            {
                err!(self, "invalid_fan_out_source", "Needs Cards", edge_id: Some(e.id.clone()), node_id: Some(e.source_node.clone()), turn_id: t.cloned());
            }
            let verd_p = dt.is_none_or(|d| {
                matches!(
                    d,
                    PortDataType::Json | PortDataType::Text | PortDataType::Any
                )
            });
            if e.when.as_deref().is_some_and(has_verdict_expr)
                && !(verd_p
                    && src.is_some_and(|n| {
                        self.produces(n, OutputKind::Verdict, &mut BTreeSet::new())
                    }))
            {
                err!(self, "invalid_verdict_source", "Needs Verdict", edge_id: Some(e.id.clone()), node_id: Some(e.source_node.clone()), turn_id: t.cloned());
            }
        }
        for node in &self.graph.nodes {
            let fwd: Vec<_> = self
                .graph
                .edges
                .iter()
                .filter(|e| e.source_node == node.id && is_fwd_edge(e))
                .collect();
            let conds: Vec<_> = fwd
                .iter()
                .filter_map(|e| non_empty_str(e.when.as_deref()))
                .collect();
            let leaves =
                (fwd.iter()).any(|e| non_empty_str(e.when.as_deref()).is_some() && !in_loop(e));
            if leaves
                && !fwd.iter().any(|e| e.is_default == Some(true))
                && !is_exhaustive_verdict(&conds)
            {
                let msg = format!(
                    "Conditional branches from \"{}\" need a default or approved/rejected verdict paths.",
                    label_or_id(node)
                );
                self.err_node("non_exhaustive_conditional_branches", msg, node);
            }
            if let NodeKind::Router { routes, .. } = &node.kind {
                let whens: Vec<_> = routes
                    .iter()
                    .filter_map(|r| non_empty_str(r.when.as_deref()))
                    .collect();
                if whens.iter().any(|w| has_verdict_expr(w))
                    && !self.produces(node, OutputKind::Verdict, &mut BTreeSet::new())
                {
                    self.err_node("invalid_verdict_source", "Router needs Verdict", node);
                }
                if !whens.is_empty()
                    && !routes.iter().any(|r| r.is_default)
                    && !is_exhaustive_verdict(&whens)
                {
                    let msg = format!(
                        "Router \"{}\" needs a default route or approved/rejected verdict routes.",
                        label_or_id(node)
                    );
                    self.err_node("non_exhaustive_conditional_branches", msg, node);
                }
            }
        }
    }

    fn check_loops(&mut self) {
        for n in &self.graph.nodes {
            if let Some(pl) = n.ui_meta.as_ref().and_then(|m| m.parent_loop_id.as_ref())
                && !self.is_loop_ctrl(pl)
            {
                err!(self, "invalid_parent_loop", format!("Bad parent '{pl}'"), loop_id: Some(pl.clone()), node_id: Some(n.id.clone()), turn_id: turn_of(n).cloned());
            }
        }
        let mut declared: BTreeMap<&NodeId, BTreeSet<&NodeId>> = BTreeMap::new();
        for node in &self.graph.nodes {
            let NodeKind::LoopController { policy } = &node.kind else {
                continue;
            };
            let lt = turn_of(node);
            if policy.max_iterations.get() > MAX_RECOMMENDED_LOOP_ITERATIONS {
                warn!(self, "loop_max_iterations_high", format!("max_iterations {} > {MAX_RECOMMENDED_LOOP_ITERATIONS}", policy.max_iterations.get()), node_id: Some(node.id.clone()), loop_id: Some(node.id.clone()), turn_id: lt.cloned());
            }
            let members = loop_members(node, self.graph);
            let mut mturns = BTreeSet::new();
            for &mid in &members {
                let Some(m) = self.nodes.get(mid).copied() else {
                    err!(self, "missing_node", format!("Unknown '{mid}'"), loop_id: Some(node.id.clone()), node_id: Some(mid.clone()), turn_id: lt.cloned());
                    continue;
                };
                if let Some(mt) = turn_of(m) {
                    mturns.insert(mt);
                    if lt.is_some_and(|l| mt != l) {
                        err!(self, "loop_crosses_turns", format!("Crosses '{mt}'"), loop_id: Some(node.id.clone()), node_id: Some(mid.clone()), turn_id: Some(mt.clone()));
                    }
                } else if let Some(l) = lt
                    && !turn_tasks(m).is_empty()
                    && !turn_tasks(m).iter().any(|t| &t.turn_id == l)
                {
                    err!(self, "loop_crosses_turns", format!("Crosses '{mid}'"), loop_id: Some(node.id.clone()), node_id: Some(mid.clone()));
                }
            }
            if lt.is_none() && mturns.len() > 1 {
                err!(self, "loop_crosses_turns", "Spans steps", loop_id: Some(node.id.clone()), node_id: Some(node.id.clone()));
            }
            self.check_loop_fields(node, policy.exit_when.as_deref(), &members);
            declared.insert(&node.id, members);
        }
        let mut g = DiGraph::<&NodeId, ()>::new();
        let imap: BTreeMap<&NodeId, _> =
            self.nodes.keys().map(|&id| (id, g.add_node(id))).collect();
        let mut lb_self = BTreeSet::new();
        // The edges that may close a loop: as the validator counts them (a talk line and a
        // handoff to the next round close none), and the loops' own.
        let closes = |e: &&FlowEdge| e.kind == EdgeKind::LoopBack || hands_on_within_round(e);
        for e in self.graph.edges.iter().filter(closes) {
            if let (Some(&s), Some(&t)) = (imap.get(&e.source_node), imap.get(&e.target_node)) {
                if e.source_node == e.target_node && e.kind == EdgeKind::LoopBack {
                    lb_self.insert(&e.source_node);
                }
                g.add_edge(s, t, ());
            }
        }
        for scc in tarjan_scc(&g) {
            if scc.len() <= 1 {
                if let Some(&o) = scc.first()
                    && lb_self.contains(g[o])
                    && !self.is_loop_ctrl(g[o])
                {
                    err!(self, "unguarded_cycle", "Self-loop", node_id: Some(g[o].clone()));
                }
                continue;
            }
            let ids: Vec<_> = scc.into_iter().map(|i| g[i]).collect();
            let ctrls: Vec<_> = ids
                .iter()
                .copied()
                .filter(|id| self.is_loop_ctrl(id))
                .collect();
            if ctrls.is_empty() {
                let has_lb = self.graph.edges.iter().any(|e| {
                    e.kind == EdgeKind::LoopBack
                        && ids.contains(&&e.source_node)
                        && ids.contains(&&e.target_node)
                });
                if has_lb && let Some(&f) = ids.first() {
                    err!(self, "unguarded_cycle", "Lacks LoopController", node_id: Some(f.clone()));
                }
            } else if ctrls
                .iter()
                .any(|c| declared.get(*c).is_some_and(|m| !m.is_empty()))
            {
                for nid in ids.iter().filter(|n| !ctrls.contains(n)) {
                    let contained = ctrls
                        .iter()
                        .any(|c| declared.get(*c).is_some_and(|m| m.contains(*nid)));
                    if !contained && let Some(&fc) = ctrls.first() {
                        let t = self.nodes.get(nid).and_then(|n| turn_of(n)).cloned();
                        err!(self, "loop_uncontained_member", format!("'{nid}' outside '{fc}'"), loop_id: Some(fc.clone()), node_id: Some((*nid).clone()), turn_id: t);
                    }
                }
            }
        }
    }

    /// A loop whose only member is a Code node that declares fields, stopping on an `output.`
    /// field that node does not declare: a typo that would only show as a loop running to its
    /// cap (`loop_field_unknown`, a warning).
    fn check_loop_fields(
        &mut self,
        node: &FlowNode,
        exit_when: Option<&str>,
        members: &BTreeSet<&NodeId>,
    ) {
        let Some(expr) = exit_when.and_then(|w| parse_expr(w).ok()) else {
            return;
        };
        let mut only = members.iter();
        let (Some(member), None) = (only.next(), only.next()) else {
            return;
        };
        let Some(code) = self.nodes.get(*member).copied() else {
            return;
        };
        let NodeKind::Code {
            data_fields: Some(fields),
            ..
        } = &code.kind
        else {
            return;
        };
        if fields.is_empty() {
            return;
        }
        let mut read = Vec::new();
        expr_output_fields(&expr, &mut read);
        for field in read
            .into_iter()
            .filter(|f| !fields.iter().any(|d| &d.name == f))
        {
            let message = format!(
                "Loop '{}' stops on the field '{}', which '{}' does not declare",
                shown(trimmed_label(node)),
                shown(&field),
                shown(trimmed_label(code))
            );
            warn!(self, "loop_field_unknown", message, node_id: Some(node.id.clone()), loop_id: Some(node.id.clone()), turn_id: turn_of(node).cloned());
        }
    }

    fn check_agents(&mut self) {
        let mut by_name: BTreeMap<String, Vec<(&FlowNode, Option<&AgentId>)>> = BTreeMap::new();
        let mut enabled = Vec::new();
        for n in &self.graph.nodes {
            let NodeKind::Agent {
                agent_id,
                overrides,
                ..
            } = &n.kind
            else {
                continue;
            };
            if self.disabled(n) {
                continue;
            }
            enabled.push(n);
            let chosen = agent_id
                .as_ref()
                .filter(|id| !id.as_str().trim().is_empty());
            let prof_name = chosen
                .and_then(|id| self.ctx.agents.get(id))
                .map(|p| p.name.trim())
                .filter(|s| !s.is_empty());
            let name = prof_name.unwrap_or_else(|| n.label.trim());
            // A later turn of a step's conversation is its speaker again, not a second agent.
            let turn_copy = crate::session_engine::conversation::is_turn_copy(self.graph, n);
            if !name.is_empty() && !turn_copy {
                by_name
                    .entry(name.to_ascii_lowercase())
                    .or_default()
                    .push((n, chosen));
            }
            self.check_readiness(n, chosen, overrides.as_ref());
        }
        for xs in by_name.values().filter(|xs| xs.len() >= 2) {
            for (i, (n, aid)) in xs.iter().enumerate() {
                let t = turn_of(n);
                let dup = xs.iter().enumerate().any(|(j, (o, oa))| {
                    i != j
                        && match (aid, oa) {
                            (Some(a), Some(b)) => a != b || (t.is_some() && t == turn_of(o)),
                            (None | Some(_), None) | (None, Some(_)) => true,
                        }
                });
                if dup {
                    err!(self, "duplicate_agent_name", format!("Dup '{}'", n.label), node_id: Some(n.id.clone()), turn_id: t.cloned());
                }
            }
        }
        let mut talk_ok: BTreeSet<&NodeId> = BTreeSet::new();
        let ui_talks = self
            .graph
            .ui_meta
            .as_ref()
            .and_then(|m| m.talk_lines.as_deref())
            .unwrap_or(&[]);
        let mut talks: Vec<(&str, &NodeId, &NodeId, Option<&StepId>)> = ui_talks
            .iter()
            .map(|t| (t.id.as_str(), &t.from_node, &t.to_node, t.turn_id.as_ref()))
            .collect();
        for e in self
            .graph
            .edges
            .iter()
            .filter(|e| e.interaction == Some(EdgeInteraction::Conversation))
        {
            talks.push((
                e.id.as_str(),
                &e.source_node,
                &e.target_node,
                self.nodes.get(&e.source_node).and_then(|n| turn_of(n)),
            ));
        }
        let has_talks = !talks.is_empty();
        for (id, from, to, turn) in talks {
            if from == to {
                err!(self, "self_talk_line", "Targets self", edge_id: Some(id.to_owned()), node_id: Some(from.clone()), turn_id: turn.cloned());
                continue;
            }
            let mut ok = true;
            for ep in [from, to] {
                let kind = (self.nodes.get(ep).copied())
                    .filter(|n| !self.disabled(n))
                    .map(|n| &n.kind);
                if matches!(kind, Some(NodeKind::Agent { .. })) {
                    continue;
                }
                ok = false;
                if ep == to && matches!(kind, Some(NodeKind::SubFlow { .. })) {
                    err!(self, "talk_line_into_subflow", TALK_LINE_INTO_SUBFLOW, edge_id: Some(id.to_owned()), node_id: Some(ep.clone()), turn_id: turn.cloned());
                } else {
                    err!(self, "invalid_talk_line_endpoint", format!("Bad '{ep}'"), edge_id: Some(id.to_owned()), node_id: Some(ep.clone()), turn_id: turn.cloned());
                }
            }
            if ok {
                talk_ok.insert(from);
                talk_ok.insert(to);
            }
        }
        let conv_turns = self
            .turns
            .iter()
            .any(|t| t.conversation_turns.is_some_and(|n| n > 0));
        if enabled.len() >= 2 && (has_talks || conv_turns) {
            for n in enabled {
                let consult = n
                    .ui_meta
                    .as_ref()
                    .and_then(|m| m.consult_agent_names.as_deref())
                    .is_some_and(|xs| xs.iter().any(|s| !s.trim().is_empty()));
                if !talk_ok.contains(&n.id) && !consult {
                    warn!(self, "isolated_agent_no_talk_lines", "No talk lines", node_id: Some(n.id.clone()), turn_id: turn_of(n).cloned());
                }
            }
        }
    }

    fn check_readiness(
        &mut self,
        n: &FlowNode,
        chosen: Option<&AgentId>,
        ovs: Option<&AgentOverride>,
    ) {
        let Some(aid) = chosen else {
            self.err_node("agent_not_chosen", "No agent", n);
            return;
        };
        let Some(prof) = self.ctx.agents.get(aid) else {
            self.err_node("unknown_agent", format!("Unknown '{aid}'"), n);
            return;
        };
        let mut layers: Vec<_> = ovs
            .into_iter()
            .map(|ov| (OverrideLayer::FlowNode, ov))
            .collect();
        if let Some(p) = n.ui_meta.as_ref().and_then(|m| m.override_patch.as_ref()) {
            layers.push((OverrideLayer::FlowNode, p));
        }
        let res = resolve_agent(prof, &layers, self.ctx.harnesses);
        match &prof.runtime {
            AgentRuntimeConfig::CliHarness {
                provider,
                model,
                effort,
                ..
            } => {
                let eff = &res.harness_id;
                let Some(desc) = self.ctx.harnesses.get(eff) else {
                    self.err_node("unknown_harness", format!("Unknown '{eff}'"), n);
                    return;
                };
                if !self.ctx.installed_harnesses.contains(eff) {
                    self.err_node(
                        "harness_not_installed",
                        format!("'{}' not installed", desc.display_name),
                        n,
                    );
                }
                let base = (provider, Some(model.as_str()), effort.as_ref());
                let choice =
                    crate::overrides::resolve_cli_choice(base, &layers, self.ctx.harnesses);
                if let Some(reason) =
                    crate::overrides::model_of_other_cli_reason(&choice, self.ctx.harnesses)
                {
                    self.err_node("model_of_other_cli", reason, n);
                } else if let (Some(owner), Some(model)) =
                    (&choice.model_of_other_cli, choice.model.as_deref())
                {
                    // The agent's own CLI and model: it runs as it always did, with a word.
                    let owner = (self.ctx.harnesses.get(owner))
                        .map_or_else(|| owner.to_string(), |d| d.display_name.clone());
                    let cli = &desc.display_name;
                    let msg = format!(
                        "The model '{model}' is listed for {owner}, not for {cli}; {cli} is given \
                         it as the agent sets it"
                    );
                    self.warn_node("model_of_other_cli", msg, n);
                }
                // The effort asked for, before the run drops one its model does not take. One
                // asked before a layer changed the CLI was the other CLI's: the run clears it
                // (`resolve_cli_choice`) and the new CLI's own default applies, so it refuses
                // nothing.
                let (mut cli, mut cli_changed_at) = (provider, OverrideLayer::Agent);
                for (layer, ov) in &layers {
                    if let Some(p) = ov.provider.as_ref().filter(|p| *p != cli) {
                        (cli, cli_changed_at) = (p, *layer);
                    }
                }
                let asked_effort = (layers.iter().rev())
                    .find_map(|(layer, ov)| ov.effort.as_ref().map(|e| (*layer, e)))
                    .or_else(|| effort.as_ref().map(|e| (OverrideLayer::Agent, e)))
                    .filter(|(layer, _)| *layer >= cli_changed_at)
                    .map(|(_, e)| e)
                    .filter(|e| !e.as_str().trim().is_empty());
                // An empty model (`None`) means "use the CLI's own live default model".
                // Refused on what the catalogue says only, as the run drops it
                // (`unsupported_effort`): a CLI whose catalogue lists no effort for any model
                // takes the effort asked for.
                if let Some(ef) = asked_effort
                    && crate::overrides::unsupported_effort(desc, res.model.as_deref(), ef)
                        .is_some()
                {
                    self.err_node("unsupported_effort", format!("Unsupported '{ef}'"), n);
                }
                if let Some(mid) = res.model.as_deref().or(desc.default_model.as_deref())
                    && model_supports_vision(mid, None, Some(&desc.models)) == Some(false)
                    && self.node_needs_vision(n, prof)
                {
                    let node_name = non_empty_str(Some(n.label.as_str())).unwrap_or(n.id.as_str());
                    let agent_name =
                        non_empty_str(Some(prof.name.as_str())).unwrap_or(prof.id.as_str());
                    warn!(
                        self,
                        REVIEWER_MODEL_LACKS_VISION_CODE,
                        format!(
                            "{node_name} (agent '{agent_name}') uses model '{mid}', which lacks vision to review visual assets."
                        ),
                        node_id: Some(n.id.clone()),
                        turn_id: turn_of(n).cloned(),
                    );
                }
            }
            AgentRuntimeConfig::CustomProgram {
                enabled,
                approved_hash,
                ..
            } => {
                if !*enabled || approved_hash.as_deref().is_none_or(|h| h.trim().is_empty()) {
                    self.err_node("custom_program_not_enabled", "Disabled", n);
                }
            }
        }
    }

    fn node_needs_vision(&self, n: &FlowNode, prof: &AgentProfile) -> bool {
        is_self_reviewing_asset_worker(prof)
            || self.node_receives_asset(n)
            || (is_adviser(self.graph, n)
                && turn_of(n).is_some_and(|sid| self.step_is_asset_fed(sid)))
    }

    fn node_receives_asset(&self, n: &FlowNode) -> bool {
        let direct = self.graph.edges.iter().any(|e| {
            e.target_node == n.id
                && e.source_node != n.id
                && self.edge_delivers_asset(e, &mut BTreeSet::new())
        });
        if direct {
            return true;
        }
        turn_of(n)
            .into_iter()
            .chain(turn_tasks(n).iter().map(|t| &t.turn_id))
            .any(|sid| self.step_receives_asset_output(sid))
    }

    fn edge_delivers_asset<'a>(&self, e: &'a FlowEdge, seen: &mut BTreeSet<&'a NodeId>) -> bool
    where
        Self: 'a,
    {
        if !is_fwd_edge(e) {
            return false;
        }
        let Some(src) = self.nodes.get(&e.source_node).copied() else {
            return false;
        };
        if self.disabled(src) {
            return false;
        }
        let src_asset_port = src
            .outputs
            .iter()
            .find(|p| p.id == e.source_port)
            .is_some_and(|p| p.data_type == PortDataType::Asset);
        let dst_asset_port = self
            .nodes
            .get(&e.target_node)
            .and_then(|dst| dst.inputs.iter().find(|p| p.id == e.target_port))
            .is_some_and(|p| p.data_type == PortDataType::Asset);
        if src_asset_port || dst_asset_port {
            return true;
        }
        if !seen.insert(&src.id) {
            return false;
        }
        match &src.kind {
            NodeKind::Input { value } => matches!(value, FlowValue::Asset(_)),
            NodeKind::LoopController { .. } => {
                if e.source_port.as_str() == ports::LOOP_CONTINUE {
                    self.graph
                        .edges
                        .iter()
                        .any(|inc| inc.target_node == src.id && self.edge_delivers_asset(inc, seen))
                } else {
                    self.produces(src, OutputKind::Asset, &mut BTreeSet::new())
                }
            }
            NodeKind::Router { .. } => {
                self.produces(src, OutputKind::Asset, &mut BTreeSet::new())
                    || self
                        .graph
                        .edges
                        .iter()
                        .any(|inc| inc.target_node == src.id && self.edge_delivers_asset(inc, seen))
            }
            NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::SubFlow { .. }
            | NodeKind::Start {}
            | NodeKind::End {} => self.produces(src, OutputKind::Asset, &mut BTreeSet::new()),
        }
    }

    fn step_produces_asset(&self, step_id: &StepId) -> bool {
        let Some((_, step)) = self.tmap.get(step_id) else {
            return false;
        };
        match step.output_kind {
            Some(OutputKind::Asset) => true,
            Some(OutputKind::Any) | None => self.graph.nodes.iter().any(|m| {
                in_turn_active(m, step_id, self.disabled(m))
                    && self.produces(m, OutputKind::Asset, &mut BTreeSet::new())
            }),
            Some(
                OutputKind::Text
                | OutputKind::Code
                | OutputKind::Data
                | OutputKind::Verdict
                | OutputKind::Cards,
            ) => false,
        }
    }

    fn step_receives_asset_output(&self, step_id: &StepId) -> bool {
        let Some((_, step)) = self.tmap.get(step_id) else {
            return false;
        };
        if step
            .requires
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|req| self.step_produces_asset(req))
        {
            return true;
        }
        step.prerequisite_outputs
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|name| {
                self.turns.iter().any(|u| {
                    u.order_index < step.order_index
                        && u.output_name.as_ref() == Some(name)
                        && self.step_produces_asset(&u.id)
                })
            })
    }

    fn step_is_asset_fed(&self, step_id: &StepId) -> bool {
        if self.step_receives_asset_output(step_id)
            || self
                .tmap
                .get(step_id)
                .is_some_and(|(_, t)| t.output_kind == Some(OutputKind::Asset))
        {
            return true;
        }
        let in_step = |m: &FlowNode| {
            !self.disabled(m)
                && (turn_of(m) == Some(step_id)
                    || turn_tasks(m).iter().any(|t| &t.turn_id == step_id))
        };
        if self.graph.nodes.iter().any(|m| {
            in_turn_active(m, step_id, self.disabled(m))
                && self.produces(m, OutputKind::Asset, &mut BTreeSet::new())
        }) {
            return true;
        }
        self.graph.edges.iter().any(|e| {
            self.nodes
                .get(&e.target_node)
                .is_some_and(|dst| in_step(dst))
                && self.edge_delivers_asset(e, &mut BTreeSet::new())
        })
    }
}

fn is_self_reviewing_asset_worker(profile: &AgentProfile) -> bool {
    matches!(
        &profile.runtime,
        AgentRuntimeConfig::CliHarness {
            asset_worker: Some(aw),
            ..
        } if aw.max_tries.get() > 1 || aw.candidate_count.get() > 1
    )
}

fn matches_kind(exp: OutputKind, actual: OutputKind) -> bool {
    exp == OutputKind::Any || actual == OutputKind::Any || actual == exp
}
fn expr_err(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        Some("Empty".into())
    } else {
        parse_expr(raw)
            .err()
            .map(|e| format!("Invalid '{raw}': {e}"))
    }
}
fn turn_of(n: &FlowNode) -> Option<&StepId> {
    n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref())
}
fn turn_tasks(n: &FlowNode) -> &[FlowNodeTurnTask] {
    n.ui_meta
        .as_ref()
        .and_then(|m| m.turn_tasks.as_deref())
        .unwrap_or(&[])
}
fn is_fwd_edge(e: &FlowEdge) -> bool {
    e.kind == EdgeKind::Forward && e.interaction != Some(EdgeInteraction::Conversation)
}
fn non_empty_str(s: Option<&str>) -> Option<&str> {
    s.filter(|w| !w.trim().is_empty())
}
fn has_verdict_expr(raw: &str) -> bool {
    parse_expr(raw).is_ok_and(|e| expr_uses_verdict(&e))
}
fn in_turn_active(n: &FlowNode, tid: &StepId, dis: bool) -> bool {
    matches!(
        n.kind,
        NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::SubFlow { .. }
    ) && !dis
        && (turn_of(n) == Some(tid) || turn_tasks(n).iter().any(|t| &t.turn_id == tid))
}
fn loop_members<'a>(ln: &'a FlowNode, g: &'a FlowGraph) -> BTreeSet<&'a NodeId> {
    let base = ln
        .ui_meta
        .as_ref()
        .and_then(|x| x.loop_member_ids.as_deref())
        .unwrap_or(&[]);
    let mut m: BTreeSet<&'a NodeId> = base.iter().filter(|id| *id != &ln.id).collect();
    for n in &g.nodes {
        if n.id != ln.id
            && n.ui_meta.as_ref().and_then(|x| x.parent_loop_id.as_ref()) == Some(&ln.id)
        {
            m.insert(&n.id);
        }
    }
    m
}
/// The first field of each `output.<field>` path `expr` reads, once each, in the order written.
fn expr_output_fields(expr: &Expr, out: &mut Vec<String>) {
    match expr {
        Expr::Path {
            root: ExprRoot::Output,
            fields,
        } => {
            if let Some(first) = fields.first()
                && !out.contains(first)
            {
                out.push(first.clone());
            }
        }
        Expr::Path { .. } | Expr::Name(_) | Expr::Literal(_) => {}
        Expr::List(xs) => xs.iter().for_each(|x| expr_output_fields(x, out)),
        Expr::Not(inner) => expr_output_fields(inner, out),
        Expr::Binary { left, right, .. } => {
            expr_output_fields(left, out);
            expr_output_fields(right, out);
        }
    }
}

fn expr_uses_verdict(expr: &Expr) -> bool {
    match expr {
        Expr::Path {
            root: ExprRoot::Verdict,
            ..
        } => true,
        Expr::Path {
            root: ExprRoot::Output,
            fields,
        } => fields.first().map(String::as_str) == Some("verdict"),
        Expr::Path { .. } | Expr::Name(_) | Expr::Literal(_) => false,
        Expr::List(xs) => xs.iter().any(expr_uses_verdict),
        Expr::Not(inner) => expr_uses_verdict(inner),
        Expr::Binary { left, right, .. } => expr_uses_verdict(left) || expr_uses_verdict(right),
    }
}
fn is_exhaustive_verdict(whens: &[&str]) -> bool {
    let is_v = |e: &Expr| {
        matches!(e, Expr::Path { root: ExprRoot::Verdict, fields } if fields.is_empty())
            || matches!(e, Expr::Path { root: ExprRoot::Output, fields } if fields.len() == 1 && fields[0] == "verdict")
    };
    let is_eq = |expr: &Expr, exp: &str| matches!(expr, Expr::Binary { op: BinaryOp::Eq, left, right } if (is_v(left) && matches!(&**right, Expr::Literal(Value::String(s)) if s == exp)) || (is_v(right) && matches!(&**left, Expr::Literal(Value::String(s)) if s == exp)));
    // `approved == true` / `approved == false`, in either order of the operands.
    let is_approved = |expr: &Expr, exp: bool| {
        let pair = |a: &Expr, b: &Expr| {
            matches!(a, Expr::Path { root: ExprRoot::Approved, fields } if fields.is_empty())
                && matches!(b, Expr::Literal(Value::Bool(v)) if *v == exp)
        };
        matches!(expr, Expr::Binary { op: BinaryOp::Eq, left, right } if pair(left, right) || pair(right, left))
    };
    let parsed: Vec<Expr> = whens.iter().filter_map(|w| parse_expr(w).ok()).collect();
    (parsed.iter().any(|e| is_eq(e, "approved")) && parsed.iter().any(|e| is_eq(e, "rejected")))
        || (parsed.iter().any(|e| is_approved(e, true))
            && parsed.iter().any(|e| is_approved(e, false)))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentConfigFile, AgentUiMetadata, EffortId, FlowConfigFile, FlowEdge,
        FlowEngineBackend as _, FlowGraphUiMeta, FlowId, FlowNodeUiMeta, FlowTalkLineDef,
        HarnessCapabilities, HarnessModelDef, InvocationBudgets, LoopPolicy, NodePosition,
        OutputContract, PortId, RouterBranchRule, ToolPermissions, default_ports_for_kind, ports,
    };

    use super::*;
    use crate::TurnRoundFlowEngine;

    fn mk_node(id: &str, kind: NodeKind, turn: Option<&str>) -> FlowNode {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: turn.map(|t| FlowNodeUiMeta {
                turn_id: Some(StepId::from(t)),
                ..Default::default()
            }),
        }
    }

    fn mk_agent_node(
        id: &str,
        agent_id: Option<&str>,
        turn: Option<&str>,
        out: Option<OutputKind>,
    ) -> FlowNode {
        mk_node(
            id,
            NodeKind::Agent {
                agent_id: agent_id.map(AgentId::new),
                overrides: None,
                output_globs: Vec::new(),
                required_output: out,
            },
            turn,
        )
    }

    fn mk_edge(id: &str, src: &str, sp: &str, dst: &str, dp: &str, kind: EdgeKind) -> FlowEdge {
        FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(src),
            source_port: PortId::from(sp),
            target_node: NodeId::from(dst),
            target_port: PortId::from(dp),
            kind,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    fn mk_turn(
        id: &str,
        order: u32,
        out_name: Option<&str>,
        out_kind: Option<OutputKind>,
    ) -> FlowTurnDef {
        FlowTurnDef {
            wait_for_me: None,
            segment: None,
            after_cadence: None,
            inputs: None,
            allow_subflow: None,
            allow_off_round_consults: None,
            question_policy: None,
            id: StepId::from(id),
            order_index: order,
            title: id.to_owned(),
            description: String::new(),
            output_name: out_name.map(str::to_owned),
            output_kind: out_kind,
            conversation_turns: None,
            gate: None,
            requires: None,
            app_tools: None,
            optional: None,
            parallel_fan_out: None,
            conversations_allowed: None,
            skippable_when: None,
            step_mode: None,
            prerequisite_outputs: None,
            max_parallel_cards: None,
            check_by: None,
            max_check_retries: None,
            protected_documents: None,
            forbid_protected_doc_edits: None,
        }
    }

    fn mk_profile(
        id: &str,
        name: &str,
        harness: &str,
        model: &str,
        effort: Option<&str>,
        contract: OutputContract,
    ) -> AgentProfile {
        AgentProfile {
            id: AgentId::new(id),
            project_id: None,
            name: name.to_owned(),
            role: "worker".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::from(harness),
                model: model.to_owned(),
                effort: effort.map(EffortId::from),
                system_prompt: String::new(),
                main_prompt: "Run".to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: false,
                    web: false,
                    library_item_ids: Vec::new(),
                },
                asset_worker: None,
            },
            output_contract: contract,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN.saturating_add(299),
                max_turns: None,
                max_consults: None,
            },
            ui_meta: Some(AgentUiMetadata::default()),
            created_at_utc_ms: 0,
            updated_at_utc_ms: 0,
            loop_guard: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    fn mk_harness(id: &str, model: &str, efforts: &[&str]) -> HarnessDescriptor {
        HarnessDescriptor {
            multi_agent: None,
            harness_id: HarnessId::from(id),
            harness_class: format!("{id}Harness"),
            display_name: id.to_owned(),
            binary_name: id.to_ascii_lowercase(),
            capabilities: HarnessCapabilities::default(),
            commands: Vec::new(),
            models: vec![HarnessModelDef {
                id: model.to_owned(),
                label: model.to_owned(),
                efforts: efforts.iter().map(|e| EffortId::from(*e)).collect(),
                default_effort: efforts.first().map(|e| EffortId::from(*e)),
                price_per_mtok: None,
                supports_vision: None,
                local: None,
                tokenizer: None,
            }],
            default_model: Some(model.to_owned()),
            install_hint: None,
            checked_versions: None,
            polling_tools: Vec::new(),
        }
    }

    struct TestEnv {
        agents: BTreeMap<AgentId, AgentProfile>,
        harnesses: BTreeMap<HarnessId, HarnessDescriptor>,
        installed: BTreeSet<HarnessId>,
        disabled: BTreeSet<NodeId>,
    }

    impl TestEnv {
        fn new() -> Self {
            let mut agents = BTreeMap::new();
            agents.insert(
                AgentId::new("agt_pm"),
                mk_profile(
                    "agt_pm",
                    "PM",
                    "ClaudeCode",
                    "sonnet-4",
                    Some("high"),
                    OutputContract::Cards {
                        placeholder_note: None,
                    },
                ),
            );
            agents.insert(
                AgentId::new("agt_dev"),
                mk_profile(
                    "agt_dev",
                    "Dev",
                    "ClaudeCode",
                    "sonnet-4",
                    Some("medium"),
                    OutputContract::Code {
                        check_command: None,
                    },
                ),
            );
            agents.insert(
                AgentId::new("agt_qa"),
                mk_profile(
                    "agt_qa",
                    "QA",
                    "Codex",
                    "gpt-5",
                    Some("high"),
                    OutputContract::Verdict,
                ),
            );
            let mut harnesses = BTreeMap::new();
            harnesses.insert(
                HarnessId::from("ClaudeCode"),
                mk_harness("ClaudeCode", "sonnet-4", &["low", "medium", "high"]),
            );
            harnesses.insert(
                HarnessId::from("Codex"),
                mk_harness("Codex", "gpt-5", &["medium", "high"]),
            );
            let mut installed = BTreeSet::new();
            installed.insert(HarnessId::from("ClaudeCode"));
            installed.insert(HarnessId::from("Codex"));
            Self {
                agents,
                harnesses,
                installed,
                disabled: BTreeSet::new(),
            }
        }
        fn ctx(&self) -> ValidationContext<'_> {
            ValidationContext {
                agents: &self.agents,
                harnesses: &self.harnesses,
                installed_harnesses: &self.installed,
                disabled_nodes: &self.disabled,
            }
        }
    }

    fn base_valid_graph() -> FlowGraph {
        let start = mk_node("start", NodeKind::Start {}, None);
        let end = mk_node("end", NodeKind::End {}, None);
        let pm = mk_agent_node("pm", Some("agt_pm"), Some("t1"), Some(OutputKind::Cards));
        let mut lc = mk_node(
            "loop1",
            NodeKind::LoopController {
                policy: LoopPolicy {
                    max_iterations: NonZeroU32::new(5).unwrap_or(NonZeroU32::MIN),
                    max_duration_ms: None,
                    max_loop_tokens: None,
                    max_run_tokens: None,
                    break_on_quota_warning: false,
                    until_data: Vec::new(),
                    exit_when: Some("verdict == 'approved'".to_owned()),
                },
            },
            Some("t2"),
        );
        if let Some(m) = lc.ui_meta.as_mut() {
            m.loop_member_ids = Some(vec![NodeId::from("dev"), NodeId::from("qa")]);
        }
        let mut dev = mk_agent_node("dev", Some("agt_dev"), Some("t2"), Some(OutputKind::Code));
        if let Some(m) = dev.ui_meta.as_mut() {
            m.parent_loop_id = Some(NodeId::from("loop1"));
        }
        let mut qa = mk_agent_node("qa", Some("agt_qa"), Some("t2"), Some(OutputKind::Verdict));
        if let Some(m) = qa.ui_meta.as_mut() {
            m.parent_loop_id = Some(NodeId::from("loop1"));
        }

        let mut e_fan = mk_edge(
            "e_fan",
            "pm",
            ports::HARNESS_OUT_RESULT,
            "loop1",
            ports::LOOP_IN,
            EdgeKind::Forward,
        );
        e_fan.fan_out = Some(true);

        FlowGraph {
            id: FlowId::from("flow_valid"),
            name: "Valid".to_owned(),
            description: String::new(),
            nodes: vec![start, pm, lc, dev, qa, end],
            edges: vec![
                mk_edge(
                    "e_start",
                    "start",
                    ports::START_OUT,
                    "pm",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                e_fan,
                mk_edge(
                    "e_cont",
                    "loop1",
                    ports::LOOP_CONTINUE,
                    "dev",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                mk_edge(
                    "e_dev_qa",
                    "dev",
                    ports::HARNESS_OUT_WORKSPACE,
                    "qa",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                mk_edge(
                    "e_back",
                    "qa",
                    ports::HARNESS_OUT_RESULT,
                    "loop1",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    mk_turn("t1", 1, Some("cards"), Some(OutputKind::Cards)),
                    mk_turn("t2", 2, Some("code"), Some(OutputKind::Code)),
                ],
                talk_lines: Some(vec![FlowTalkLineDef {
                    id: "talk1".to_owned(),
                    from_node: NodeId::from("dev"),
                    to_node: NodeId::from("qa"),
                    direction: None,
                    turn_id: Some(StepId::from("t2")),
                    enabled: None,
                    max_messages: None,
                    purpose: None,
                    step_overrides: None,
                }]),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn valid_graph_passes_with_zero_errors_and_warnings() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        if let Some(m) = g.nodes[1].ui_meta.as_mut() {
            m.consult_agent_names = Some(vec!["Dev".to_owned()]);
        }
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(
            res.valid,
            "errors: {:?}, warnings: {:?}",
            res.errors, res.warnings
        );
        assert!(res.errors.is_empty());
        assert!(res.warnings.is_empty());
    }

    #[test]
    fn a_step_name_that_breaks_the_rule_warns_and_the_flow_stays_valid() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        if let Some(step) = g.ui_meta.as_mut().and_then(|m| m.turns.first_mut()) {
            step.title = "Implement & Verify".to_owned();
        }
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(res.valid, "errors: {:?}", res.errors);
        assert!(res.warnings.iter().any(|w| w.code == "step_name_invalid"));
    }

    #[test]
    fn loop_max_iterations_above_10_emits_warning_only() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        if let NodeKind::LoopController { policy } = &mut g.nodes[2].kind {
            policy.max_iterations = NonZeroU32::new(12).unwrap_or(NonZeroU32::MIN);
        }
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(res.valid);
        assert!(res.errors.is_empty());
        assert!(
            res.warnings
                .iter()
                .any(|w| w.code == "loop_max_iterations_high")
        );
    }

    #[test]
    fn missing_default_branch_errors_and_exhaustive_verdict_passes() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        let mut post = mk_agent_node("post", Some("agt_dev"), Some("t3"), Some(OutputKind::Code));
        if let Some(m) = post.ui_meta.as_mut() {
            m.consult_agent_names = Some(vec!["QA".to_owned()]);
        }
        g.nodes.push(post);
        if let Some(ui) = g.ui_meta.as_mut() {
            ui.turns
                .push(mk_turn("t3", 3, Some("final"), Some(OutputKind::Code)));
        }
        let mut cond_edge = mk_edge(
            "e_cond",
            "qa",
            ports::HARNESS_OUT_RESULT,
            "post",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        cond_edge.when = Some("verdict == 'approved'".to_owned());
        g.edges.push(cond_edge);

        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(!res.valid);
        assert!(
            res.errors
                .iter()
                .any(|e| e.code == "non_exhaustive_conditional_branches")
        );

        let mut rej_edge = mk_edge(
            "e_rej",
            "qa",
            ports::HARNESS_OUT_RESULT,
            "post",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        rej_edge.when = Some("verdict == \"rejected\"".to_owned());
        g.edges.push(rej_edge);
        let res2 = validate_flow_diagnostics(&g, &env.ctx());
        assert!(
            !res2
                .errors
                .iter()
                .any(|e| e.code == "non_exhaustive_conditional_branches"),
            "{:?}",
            res2.errors
        );
    }

    /// Twin: `validation.test.ts`, "counts a flow step toward its step's output ...".
    #[test]
    fn a_flow_step_counts_for_its_step_and_a_condition_inside_its_loop_needs_no_default() {
        let env = TestEnv::new();
        let found = |g: &FlowGraph, code: &str| -> Vec<Option<NodeId>> {
            let res = validate_flow_diagnostics(g, &env.ctx());
            (res.errors.into_iter())
                .filter(|e| e.code == code)
                .map(|e| e.node_id)
                .collect()
        };
        let flow_step = |output_kind| NodeKind::SubFlow {
            flow_id: FlowId::from("flw_child"),
            pinned_version: None,
            output_kind,
            input_template: None,
            given_bindings: None,
            folder_access: None,
            yolo: None,
            limits: None,
            skip_spec_if_card_is_spec: None,
        };
        let mismatches = |step_kind: Option<OutputKind>| {
            let mut g = base_valid_graph();
            if let Some(ui) = g.ui_meta.as_mut() {
                ui.turns[0].output_kind = Some(OutputKind::Asset);
            }
            g.nodes
                .extend(step_kind.map(|k| mk_node("art", flow_step(k), Some("t1"))));
            found(&g, "turn_incompatible_output").len()
        };
        let kinds = [None, Some(OutputKind::Code), Some(OutputKind::Asset)];
        assert_eq!(kinds.map(mismatches), [1, 1, 0]);

        let mut g = base_valid_graph();
        for e in g.edges.iter_mut().filter(|e| e.id == "e_dev_qa") {
            e.when = Some("output.open == true".to_owned());
        }
        let inside = found(&g, "non_exhaustive_conditional_branches");
        g.nodes.push(mk_agent_node(
            "post",
            Some("agt_dev"),
            Some("t3"),
            Some(OutputKind::Code),
        ));
        if let Some(ui) = g.ui_meta.as_mut() {
            ui.turns
                .push(mk_turn("t3", 3, Some("final"), Some(OutputKind::Code)));
        }
        let mut out = mk_edge(
            "e_out",
            "dev",
            ports::HARNESS_OUT_RESULT,
            "post",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        out.when = Some("output.open == false".to_owned());
        g.edges.push(out);
        let leaving = found(&g, "non_exhaustive_conditional_branches");
        assert_eq!((inside, leaving), (vec![], vec![Some(NodeId::from("dev"))]));
    }

    #[test]
    fn approved_true_with_approved_false_is_an_exhaustive_pair() {
        for (whens, want) in [
            (&["approved == true", "approved == false"][..], true),
            (&["false == approved", "true == approved"], true),
            (&["verdict == 'approved'", "verdict == 'rejected'"], true),
            (&["approved == true"], false),
            (&["approved == true", "tag == false"], false),
            (&["approved == true", "approved == true"], false),
            (&["approved == 'true'", "approved == 'false'"], false),
        ] {
            assert_eq!(is_exhaustive_verdict(whens), want, "{whens:?}");
        }
    }

    #[test]
    fn router_without_default_and_invalid_expr_rejected() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        let router = mk_node(
            "r1",
            NodeKind::Router {
                route_field: Some("tag".to_owned()),
                routes: vec![
                    RouterBranchRule {
                        id: "fast".to_owned(),
                        label: None,
                        when: Some("tag == 'fast'".to_owned()),
                        is_default: false,
                        target_port: None,
                    },
                    RouterBranchRule {
                        id: "bad".to_owned(),
                        label: None,
                        when: Some("unknown_root == 1".to_owned()),
                        is_default: false,
                        target_port: None,
                    },
                ],
            },
            Some("t2"),
        );
        g.nodes.push(router);
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(
            res.errors
                .iter()
                .any(|e| e.code == "non_exhaustive_conditional_branches")
        );
        assert!(res.errors.iter().any(|e| e.code == "invalid_expression"));
    }

    #[test]
    fn fan_out_from_non_cards_emits_error() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        g.nodes[1] = mk_agent_node("pm", Some("agt_dev"), Some("t1"), Some(OutputKind::Code));
        if let Some(ui) = g.ui_meta.as_mut() {
            ui.turns[0].output_kind = Some(OutputKind::Code);
        }
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(!res.valid);
        assert!(
            res.errors
                .iter()
                .any(|e| e.code == "invalid_fan_out_source")
        );
    }

    #[test]
    fn verdict_condition_from_non_verdict_source_emits_error() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        let mut post = mk_agent_node("post", Some("agt_dev"), Some("t3"), Some(OutputKind::Code));
        if let Some(m) = post.ui_meta.as_mut() {
            m.consult_agent_names = Some(vec!["PM".to_owned()]);
        }
        g.nodes.push(post);
        if let Some(ui) = g.ui_meta.as_mut() {
            ui.turns.push(mk_turn("t3", 3, None, None));
        }
        let mut e = mk_edge(
            "e_bad_v",
            "dev",
            ports::HARNESS_OUT_RESULT,
            "post",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        e.when = Some("verdict == 'approved'".to_owned());
        e.is_default = Some(true);
        g.edges.push(e);

        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(
            res.errors
                .iter()
                .any(|e| e.code == "invalid_verdict_source")
        );
    }

    #[test]
    fn cross_turn_loop_and_unguarded_cycle_emit_errors() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        if let Some(m) = g.nodes[3].ui_meta.as_mut() {
            m.turn_id = Some(StepId::from("t1"));
        }
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(res.errors.iter().any(|e| e.code == "loop_crosses_turns"));

        let mut g2 = base_valid_graph();
        g2.edges.push(mk_edge(
            "e_cycle",
            "qa",
            ports::HARNESS_OUT_TEXT,
            "dev",
            ports::HARNESS_IN_PROMPT,
            EdgeKind::Forward,
        ));
        let res2 = validate_flow_diagnostics(&g2, &env.ctx());
        assert!(res2.errors.iter().any(|e| e.code == "unguarded_cycle"));
    }

    #[test]
    fn a_next_round_edge_into_a_looped_step_puts_no_node_in_the_loop() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        let mut next = mk_edge(
            "e_next",
            "qa",
            ports::HARNESS_OUT_TEXT,
            "pm",
            ports::HARNESS_IN_PROMPT,
            EdgeKind::Forward,
        );
        next.interaction = Some(EdgeInteraction::NextRound);
        g.edges.push(next);
        let res = validate_flow_diagnostics(&g, &env.ctx());
        let codes: Vec<&str> = res.errors.iter().map(|e| e.code.as_str()).collect();
        assert!(!codes.contains(&"loop_uncontained_member"), "{codes:?}");
        assert!(!codes.contains(&"unguarded_cycle"), "{codes:?}");
    }

    #[test]
    fn disabled_agent_with_uninstalled_cli_permitted_while_enabled_errors() {
        let mut env = TestEnv::new();
        env.installed.remove(&HarnessId::from("Codex"));
        let g = base_valid_graph();
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(!res.valid);
        assert!(res.errors.iter().any(|e| e.code == "harness_not_installed" && e.node_id == Some(NodeId::from("qa"))));

        let mut g_ui = base_valid_graph();
        if let Some(m) = g_ui.nodes[4].ui_meta.as_mut() {
            m.enabled = Some(false);
        }
        let res_ui = validate_flow_diagnostics(&g_ui, &env.ctx());
        assert!(
            !res_ui
                .errors
                .iter()
                .any(|e| e.code == "harness_not_installed"),
            "{:?}",
            res_ui.errors
        );

        let mut g_ov = base_valid_graph();
        if let NodeKind::Agent { overrides, .. } = &mut g_ov.nodes[4].kind {
            *overrides = Some(AgentOverride {
                enabled: Some(false),
                ..Default::default()
            });
        }
        let res_ov = validate_flow_diagnostics(&g_ov, &env.ctx());
        assert!(
            !res_ov
                .errors
                .iter()
                .any(|e| e.code == "harness_not_installed")
        );

        env.disabled.insert(NodeId::from("qa"));
        let res_ctx = validate_flow_diagnostics(&g, &env.ctx());
        assert!(
            !res_ctx
                .errors
                .iter()
                .any(|e| e.code == "harness_not_installed")
        );
    }

    #[test]
    fn isolated_agent_emits_warning_and_self_talk_line_emits_error() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(res.valid);
        assert!(
            res.warnings
                .iter()
                .any(|w| w.code == "isolated_agent_no_talk_lines"
                    && w.node_id == Some(NodeId::from("pm")))
        );

        if let Some(ui) = g.ui_meta.as_mut() {
            ui.talk_lines = Some(vec![
                FlowTalkLineDef {
                    id: "t_self".to_owned(),
                    from_node: NodeId::from("dev"),
                    to_node: NodeId::from("dev"),
                    direction: None,
                    turn_id: Some(StepId::from("t2")),
                    enabled: None,
                    max_messages: None,
                    purpose: None,
                    step_overrides: None,
                },
                FlowTalkLineDef {
                    id: "t_bad".to_owned(),
                    from_node: NodeId::from("dev"),
                    to_node: NodeId::from("loop1"),
                    direction: None,
                    turn_id: Some(StepId::from("t2")),
                    enabled: None,
                    max_messages: None,
                    purpose: None,
                    step_overrides: None,
                },
            ]);
        }
        let res2 = validate_flow_diagnostics(&g, &env.ctx());
        assert!(res2.errors.iter().any(|e| e.code == "self_talk_line"));
        assert!(
            res2.errors
                .iter()
                .any(|e| e.code == "invalid_talk_line_endpoint")
        );
    }

    #[test]
    fn duplicate_agent_names_effort_and_custom_model_checked() {
        let mut env = TestEnv::new();
        env.agents.insert(
            AgentId::new("agt_dev_2"),
            mk_profile(
                "agt_dev_2",
                "Dev",
                "ClaudeCode",
                "custom-local-model",
                Some("extreme"),
                OutputContract::Code {
                    check_command: None,
                },
            ),
        );
        let mut g = base_valid_graph();
        g.nodes[3] = mk_agent_node("dev", Some("agt_dev_2"), Some("t2"), Some(OutputKind::Code));
        let mut extra = mk_agent_node(
            "dev_dup",
            Some("agt_dev"),
            Some("t3"),
            Some(OutputKind::Code),
        );
        extra.label = "Dev".to_owned();
        g.nodes.push(extra);
        if let Some(ui) = g.ui_meta.as_mut() {
            ui.turns
                .push(mk_turn("t3", 3, Some("c3"), Some(OutputKind::Code)));
        }
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(!res.errors.iter().any(|e| e.code == "unsupported_effort"));
        assert!(res.errors.iter().any(|e| e.code == "duplicate_agent_name"));

        env.agents.insert(
            AgentId::new("agt_bad_eff"),
            mk_profile(
                "agt_bad_eff",
                "BadEff",
                "Codex",
                "gpt-5",
                Some("low"),
                OutputContract::Code {
                    check_command: None,
                },
            ),
        );
        let mut g2 = base_valid_graph();
        g2.nodes[3] = mk_agent_node(
            "dev",
            Some("agt_bad_eff"),
            Some("t2"),
            Some(OutputKind::Code),
        );
        let res2 = validate_flow_diagnostics(&g2, &env.ctx());
        assert!(res2.errors.iter().any(|e| e.code == "unsupported_effort"));
    }

    #[test]
    fn turn_requires_cycles_out_of_order_and_incompatible_output_detected() {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        if let Some(ui) = g.ui_meta.as_mut() {
            ui.turns[0].requires = Some(vec![StepId::from("t2")]);
            ui.turns[1].requires = Some(vec![StepId::from("t1")]);
            ui.turns[0].output_kind = Some(OutputKind::Asset);
        }
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(
            res.errors
                .iter()
                .any(|e| e.code == "turn_requires_not_earlier")
        );
        assert!(res.errors.iter().any(|e| e.code == "turn_requires_cycle"));
        assert!(
            res.errors
                .iter()
                .any(|e| e.code == "turn_incompatible_output")
        );
    }

    #[test]
    fn prerequisite_must_name_an_earlier_step_output() {
        let env = TestEnv::new();
        for (at, name, refused) in [
            (1, "missing", true),
            (0, "later", true),
            (1, "earlier", false),
        ] {
            let mut g = base_valid_graph();
            if let Some(ui) = g.ui_meta.as_mut() {
                ui.turns[0].output_name = Some("earlier".into());
                ui.turns[1].output_name = Some("later".into());
                ui.turns[at].prerequisite_outputs = Some(vec![name.to_owned()]);
            }
            let res = validate_flow_diagnostics(&g, &env.ctx());
            let found = (res.errors.iter())
                .any(|e| e.code == "turn_requires_not_earlier" && e.message.contains(name));
            assert_eq!(found, refused, "{name}");
        }
    }

    #[test]
    fn end_connections_and_shipped_software_factory_checked()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut env = TestEnv::new();
        let mut g = base_valid_graph();
        g.edges.push(mk_edge(
            "e_end",
            "qa",
            ports::HARNESS_OUT_TEXT,
            "end",
            ports::END_IN,
            EdgeKind::Forward,
        ));
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(
            res.errors
                .iter()
                .any(|e| e.code == "invalid_end_connection")
        );

        let cfg: FlowConfigFile = serde_json::from_str(include_str!(
            "../../../definitions/flows/tpl_software_factory.json"
        ))?;
        let compiled = TurnRoundFlowEngine.compile_config_to_graph(&cfg)?;
        for raw_agt in [
            include_str!("../../../definitions/agents/agt_starter_architect.json"),
            include_str!("../../../definitions/agents/agt_starter_pm.json"),
            include_str!("../../../definitions/agents/agt_starter_backend.json"),
            include_str!("../../../definitions/agents/agt_starter_frontend.json"),
            include_str!("../../../definitions/agents/agt_starter_qa.json"),
            include_str!("../../../definitions/agents/agt_starter_writer.json"),
        ] {
            let acfg: AgentConfigFile = serde_json::from_str(raw_agt)?;
            env.agents.insert(
                acfg.agent_id.clone(),
                mk_profile(
                    acfg.agent_id.as_str(),
                    &acfg.name,
                    acfg.provider.as_str(),
                    &acfg.model,
                    acfg.effort.as_ref().map(EffortId::as_str),
                    acfg.output_contract,
                ),
            );
            env.installed.insert(acfg.provider);
            env.harnesses
                .entry(HarnessId::from("Antigravity"))
                .or_insert_with(|| mk_harness("Antigravity", "gemini-2.5-pro", &[]));
        }
        let sf_res = validate_flow_diagnostics(&compiled, &env.ctx());
        assert!(
            sf_res.valid,
            "shipped software_factory errors: {:?}",
            sf_res.errors
        );
        Ok(())
    }

    #[test]
    fn a_code_program_is_checked_and_a_loop_stopping_on_an_undeclared_field_warns() {
        let env = TestEnv::new();
        let mut code = mk_node(
            "fetch",
            NodeKind::Code {
                language: flow_contracts::CodeLanguage::Python,
                script: String::new(),
                output_kind: OutputKind::Data,
                writes_code: false,
                timeout_secs: CODE_TIMEOUT_MAX_SECS + 1,
                env_names: vec!["prometheon_in_n".to_owned()],
                reviewed: true,
                data_fields: Some(vec![flow_contracts::projects_agents::DataFieldDef {
                    name: "step".to_owned(),
                    field_type: flow_contracts::projects_agents::DataFieldType::Number,
                    required: true,
                    description: None,
                }]),
                program: Some(flow_contracts::CodeProgramDef {
                    file: Some("../loop.py".to_owned()),
                    ..Default::default()
                }),
            },
            Some("t1"),
        );
        code.label = "Fetch one".to_owned();
        if let Some(m) = code.ui_meta.as_mut() {
            m.parent_loop_id = Some(NodeId::from("loop1"));
        }
        let mut lc = mk_node(
            "loop1",
            NodeKind::LoopController {
                policy: LoopPolicy {
                    max_iterations: NonZeroU32::new(7).unwrap_or(NonZeroU32::MIN),
                    max_duration_ms: None,
                    max_loop_tokens: None,
                    max_run_tokens: None,
                    break_on_quota_warning: false,
                    until_data: Vec::new(),
                    exit_when: Some(
                        "output.stepp > 5 or output.step > 9 or output.stepp < 0".to_owned(),
                    ),
                },
            },
            Some("t1"),
        );
        lc.label = "Fetch".to_owned();
        let graph = FlowGraph {
            id: FlowId::from("flow_code_program"),
            name: "Code program".to_owned(),
            description: String::new(),
            nodes: vec![mk_node("start", NodeKind::Start {}, None), lc, code],
            edges: Vec::new(),
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![mk_turn("t1", 1, Some("fetch"), Some(OutputKind::Data))],
                ..Default::default()
            }),
        };
        let found = validate_flow_diagnostics(&graph, &env.ctx());
        let said = |list: &[ValidationDiagnostic], code: &str| -> Vec<String> {
            (list.iter().filter(|d| d.code == code))
                .map(|d| d.message.clone())
                .collect()
        };
        assert_eq!(
            said(&found.errors, "code_program_path_invalid"),
            [
                "Code node 'Fetch one': the program file '../loop.py' must be a relative path inside the project folder"
            ]
        );
        assert_eq!(
            said(&found.errors, "invalid_code_timeout"),
            ["Code node timeout_secs must be at most 3600"]
        );
        assert_eq!(
            said(&found.errors, "invalid_code_env_name"),
            ["env_names entry 'prometheon_in_n' is kept for the program's inputs"]
        );
        assert_eq!(
            said(&found.warnings, "loop_field_unknown"),
            ["Loop 'Fetch' stops on the field 'stepp', which 'Fetch one' does not declare"]
        );
    }

    #[test]
    fn code_node_validation_rules_and_turn_consistency() {
        let env = TestEnv::new();
        let make_code = |output_kind: OutputKind,
                         timeout_secs: u32,
                         env_names: Vec<&str>,
                         turn: Option<&str>| {
            mk_node(
                "code_1",
                NodeKind::Code {
                    language: flow_contracts::CodeLanguage::Python,
                    script: "print('{}')".to_owned(),
                    output_kind,
                    writes_code: false,
                    timeout_secs,
                    env_names: env_names.into_iter().map(str::to_owned).collect(),
                    reviewed: true,
                    data_fields: None,
                    program: None,
                },
                turn,
            )
        };

        // Valid code node satisfies turn output and produces Verdict.
        let mut g_ok = FlowGraph {
            id: FlowId::from("flow_code_ok"),
            name: "Code OK".to_owned(),
            description: String::new(),
            nodes: vec![
                mk_node("start", NodeKind::Start {}, None),
                make_code(
                    OutputKind::Verdict,
                    300,
                    vec!["MY_API_KEY_NAME"],
                    Some("t1"),
                ),
                mk_agent_node("qa", Some("agt_qa"), Some("t2"), Some(OutputKind::Verdict)),
                mk_node("end", NodeKind::End {}, None),
            ],
            edges: vec![
                mk_edge(
                    "e1",
                    "start",
                    ports::START_OUT,
                    "code_1",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                {
                    let mut e = mk_edge(
                        "e2",
                        "code_1",
                        ports::HARNESS_OUT_RESULT,
                        "qa",
                        ports::HARNESS_IN_FEEDBACK,
                        EdgeKind::Forward,
                    );
                    e.when = Some("verdict == 'approved'".to_owned());
                    e.is_default = Some(true);
                    e
                },
            ],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    mk_turn("t1", 1, Some("gate"), Some(OutputKind::Verdict)),
                    mk_turn("t2", 2, Some("qa"), Some(OutputKind::Verdict)),
                ],
                ..Default::default()
            }),
        };
        let res_ok = validate_flow_diagnostics(&g_ok, &env.ctx());
        assert!(res_ok.valid, "errors: {:?}", res_ok.errors);

        // Talk lines on Code nodes rejected, timeout == 0 rejected, KEY=VALUE env rejected, incompatible turn output rejected.
        g_ok.nodes[1] = make_code(OutputKind::Data, 0, vec!["SECRET=abc", "1BAD"], Some("t1"));
        if let Some(ui) = g_ok.ui_meta.as_mut() {
            ui.talk_lines = Some(vec![FlowTalkLineDef {
                id: "talk_code".to_owned(),
                from_node: NodeId::from("code_1"),
                to_node: NodeId::from("qa"),
                direction: None,
                turn_id: Some(StepId::from("t1")),
                enabled: None,
                max_messages: None,
                purpose: None,
                step_overrides: None,
            }]);
        }
        let res_bad = validate_flow_diagnostics(&g_ok, &env.ctx());
        assert!(!res_bad.valid);
        assert!(
            res_bad
                .errors
                .iter()
                .any(|e| e.code == "invalid_code_timeout")
        );
        assert_eq!(
            res_bad
                .errors
                .iter()
                .filter(|e| e.code == "invalid_code_env_name")
                .count(),
            2
        );
        assert!(
            res_bad
                .errors
                .iter()
                .any(|e| e.code == "invalid_talk_line_endpoint")
        );
        assert!(
            res_bad
                .errors
                .iter()
                .any(|e| e.code == "turn_incompatible_output")
        );

        // Missing turn on Code node emits missing_node_turn.
        g_ok.nodes[1] = make_code(OutputKind::Data, 60, vec![], None);
        let res_noturn = validate_flow_diagnostics(&g_ok, &env.ctx());
        assert!(
            res_noturn
                .errors
                .iter()
                .any(|e| e.code == "missing_node_turn")
        );
    }

    #[test]
    fn a_repeat_out_of_bounds_or_beside_a_per_card_step_is_reported() -> Result<(), String> {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        let meta = g.ui_meta.as_mut().ok_or("ui meta")?;
        meta.repeat = serde_json::from_value(
            serde_json::json!({ "mode": { "kind": "rounds", "count": 10_001 }, "max_tokens": 0 }),
        )
        .map_err(|e| e.to_string())?;
        let res = validate_flow_diagnostics(&g, &env.ctx());
        let got: Vec<_> = (res.errors.iter())
            .filter(|e| e.code.starts_with("repeat_"))
            .map(|e| (e.code.as_str(), e.message.as_str()))
            .collect();
        let zero =
            "A limit of 0 would stop the session before it starts. Leave it empty for no limit.";
        let many = "A flow repeats at most 10,000 rounds.";
        assert_eq!(
            got,
            [
                ("repeat_rounds_too_many", many),
                ("repeat_limit_zero", zero)
            ]
        );
        let meta = g.ui_meta.as_mut().ok_or("ui meta")?;
        meta.repeat = serde_json::from_value(serde_json::json!({ "mode": { "kind": "once" } }))
            .map_err(|e| e.to_string())?;
        let first = meta.turns.first_mut().ok_or("a step")?;
        first.step_mode = Some(StepMode::PerCardLoop);
        let res = validate_flow_diagnostics(&g, &env.ctx());
        assert!(res.errors.iter().any(|e| e.code == "repeat_with_cards"));
        Ok(())
    }

    #[test]
    fn a_marked_step_is_checked_beside_the_other_step_rules() -> Result<(), String> {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        let meta = g.ui_meta.as_mut().ok_or("ui meta")?;
        for step in &mut meta.turns {
            match step.id.as_str() {
                "t1" => step.segment = Some(flow_contracts::StepSegment::Before),
                "t2" => step.after_cadence = Some(flow_contracts::AfterCadence::SessionEnd),
                _ => {}
            }
        }
        let res = validate_flow_diagnostics(&g, &env.ctx());
        let mixed = |found: &[ValidationDiagnostic]| -> Vec<(String, Option<StepId>)> {
            (found.iter())
                .filter(|d| d.code.starts_with("segment_") || d.code.starts_with("after_cadence"))
                .map(|d| (d.code.clone(), d.turn_id.clone()))
                .collect()
        };
        assert!(!res.valid);
        let step = |id: &str| Some(StepId::from(id));
        assert_eq!(
            mixed(&res.errors),
            [("segment_without_cards".to_owned(), step("t1"))]
        );
        assert_eq!(
            mixed(&res.warnings),
            [("after_cadence_without_after".to_owned(), step("t2"))]
        );
        Ok(())
    }

    #[test]
    fn break_rules_out_of_bounds_are_refused_with_their_sentences() -> Result<(), String> {
        let env = TestEnv::new();
        let mut g = base_valid_graph();
        let rule = |when: String, reason: String| serde_json::json!({ "when": when, "ends": "round", "reason": reason });
        let mut rules = vec![
            rule("  ".to_owned(), String::new()),
            rule(format!("round > {}", "1".repeat(510)), String::new()),
            rule("qa.verdict == 'fail'".to_owned(), "x".repeat(201)),
        ];
        rules.resize(
            21,
            rule("round >= 2".to_owned(), "Round {round}".to_owned()),
        );
        let meta = g.ui_meta.as_mut().ok_or("ui meta")?;
        meta.repeat = serde_json::from_value(
            serde_json::json!({ "mode": { "kind": "rounds", "count": 3 }, "rules": rules }),
        )
        .map_err(|e| e.to_string())?;
        let res = validate_flow_diagnostics(&g, &env.ctx());
        let got: Vec<_> = (res.errors.iter())
            .filter(|e| e.code.starts_with("break_rule"))
            .map(|e| (e.code.as_str(), e.message.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("break_rules_too_many", "A flow has at most 20 break rules."),
                ("break_rule_empty", "Rule 1: write a condition."),
                (
                    "break_rule_too_long",
                    "Rule 2: the condition is longer than 512 characters."
                ),
                (
                    "break_rule_reason_too_long",
                    "Rule 3: the reason is longer than 200 characters."
                ),
            ]
        );
        Ok(())
    }

    #[test]
    fn reviewer_model_lacks_vision_warns_only_when_model_is_false_and_node_reviews_assets()
    -> Result<(), String> {
        use flow_contracts::{AssetFolder, AssetWay, AssetWays, AssetWorkerConfig, CandidateCount};
        let mut env = TestEnv::new();
        let mdef = |id: &str, v: Option<bool>| HarnessModelDef {
            id: id.to_owned(),
            label: id.to_owned(),
            efforts: Vec::new(),
            default_effort: None,
            price_per_mtok: None,
            supports_vision: v,
            local: None,
            tokenizer: None,
        };
        env.harnesses.insert(
            HarnessId::from("LocalCli"),
            HarnessDescriptor {
                models: vec![
                    mdef("blind-m", Some(false)),
                    mdef("vis-m", Some(true)),
                    mdef("unset-m", None),
                ],
                ..mk_harness("LocalCli", "blind-m", &[])
            },
        );
        env.installed.insert(HarnessId::from("LocalCli"));
        let add_ag = |env: &mut TestEnv,
                      id: &str,
                      model: &str,
                      contract,
                      aw: Option<(u32, u8)>|
         -> Result<(), String> {
            let mut p = mk_profile(id, id, "LocalCli", model, None, contract);
            if let (Some((t, c)), AgentRuntimeConfig::CliHarness { asset_worker, .. }) =
                (aw, &mut p.runtime)
            {
                *asset_worker = Some(AssetWorkerConfig {
                    ways: AssetWays::new([AssetWay::Template])?,
                    output_path: AssetFolder::new("assets")?,
                    max_tries: NonZeroU32::new(t).ok_or("t")?,
                    candidate_count: CandidateCount::new(c)?,
                    watch_folder: None,
                });
            }
            env.agents.insert(AgentId::new(id), p);
            Ok(())
        };
        let asset_c = || OutputContract::Asset {
            accepted_mimes: Vec::new(),
        };
        add_ag(&mut env, "a_one", "blind-m", asset_c(), Some((1, 1)))?;
        add_ag(&mut env, "a_tries", "blind-m", asset_c(), Some((2, 1)))?;
        add_ag(&mut env, "a_cands", "blind-m", asset_c(), Some((1, 3)))?;
        add_ag(
            &mut env,
            "a_blind",
            "blind-m",
            OutputContract::Verdict,
            None,
        )?;
        add_ag(&mut env, "a_vis", "vis-m", OutputContract::Verdict, None)?;
        add_ag(
            &mut env,
            "a_unset",
            "unset-m",
            OutputContract::Verdict,
            None,
        )?;

        let mk_g = |turns, nodes: Vec<FlowNode>, edges| FlowGraph {
            id: FlowId::from("flw_vis"),
            name: "Vis".to_owned(),
            description: String::new(),
            nodes: [mk_node("start", NodeKind::Start {}, None)]
                .into_iter()
                .chain(nodes)
                .collect(),
            edges,
            ui_meta: Some(FlowGraphUiMeta {
                turns,
                ..Default::default()
            }),
        };
        let gate = |id, k| {
            let mut t = mk_turn(id, 2, Some("o"), Some(k));
            t.step_mode = Some(StepMode::PerCardLoop);
            t.gate = serde_json::from_value(serde_json::json!({"kind": "approve_card"})).ok();
            t
        };
        let mut req_t = mk_turn("t2", 2, Some("v"), Some(OutputKind::Verdict));
        req_t.requires = Some(vec![StepId::from("t1")]);
        let mut prereq_t = mk_turn("t2", 2, Some("v"), Some(OutputKind::Verdict));
        prereq_t.prerequisite_outputs = Some(vec!["art".to_owned()]);
        let mut off_rev = mk_agent_node(
            "rev_off",
            Some("a_blind"),
            Some("t2"),
            Some(OutputKind::Verdict),
        );
        if let Some(m) = off_rev.ui_meta.as_mut() {
            m.enabled = Some(false);
        }
        let t_art = || mk_turn("t1", 1, Some("art"), Some(OutputKind::Asset));
        let t_ver = || mk_turn("t2", 2, Some("v"), Some(OutputKind::Verdict));
        let ag = |id, a, t, k| mk_agent_node(id, Some(a), Some(t), Some(k));
        let fwd = |id, s, sp, d, dp| mk_edge(id, s, sp, d, dp, EdgeKind::Forward);

        let cases: [(&str, FlowGraph, &[&str]); 9] = [
            (
                "asset edge to blind",
                mk_g(
                    vec![t_art(), t_ver()],
                    vec![
                        ag("art", "a_one", "t1", OutputKind::Asset),
                        ag("rev", "a_blind", "t2", OutputKind::Verdict),
                    ],
                    vec![fwd(
                        "e1",
                        "art",
                        ports::HARNESS_OUT_TEXT,
                        "rev",
                        ports::HARNESS_IN_PROMPT,
                    )],
                ),
                &["rev"],
            ),
            (
                "vision=true and None silent",
                mk_g(
                    vec![t_art(), t_ver()],
                    vec![
                        ag("art", "a_one", "t1", OutputKind::Asset),
                        ag("ok", "a_vis", "t2", OutputKind::Verdict),
                        ag("un", "a_unset", "t2", OutputKind::Verdict),
                    ],
                    vec![
                        fwd(
                            "e1",
                            "art",
                            ports::HARNESS_OUT_ASSET,
                            "ok",
                            ports::HARNESS_IN_ASSET,
                        ),
                        fwd(
                            "e2",
                            "art",
                            ports::HARNESS_OUT_ASSET,
                            "un",
                            ports::HARNESS_IN_ASSET,
                        ),
                    ],
                ),
                &[],
            ),
            (
                "requires asset step",
                mk_g(
                    vec![t_art(), req_t],
                    vec![
                        ag("art", "a_one", "t1", OutputKind::Asset),
                        ag("rev", "a_blind", "t2", OutputKind::Verdict),
                    ],
                    vec![],
                ),
                &["rev"],
            ),
            (
                "prerequisite_outputs asset step",
                mk_g(
                    vec![t_art(), prereq_t],
                    vec![
                        ag("art", "a_one", "t1", OutputKind::Asset),
                        ag("rev", "a_blind", "t2", OutputKind::Verdict),
                    ],
                    vec![],
                ),
                &["rev"],
            ),
            (
                "adviser on asset gate",
                mk_g(
                    vec![gate("tg", OutputKind::Asset)],
                    vec![
                        ag("art", "a_one", "tg", OutputKind::Asset),
                        ag("adv", "a_blind", "tg", OutputKind::Verdict),
                    ],
                    vec![],
                ),
                &["adv"],
            ),
            (
                "adviser on code gate silent",
                mk_g(
                    vec![gate("tg", OutputKind::Code)],
                    vec![
                        ag("dev", "agt_dev", "tg", OutputKind::Code),
                        ag("adv", "a_blind", "tg", OutputKind::Verdict),
                    ],
                    vec![],
                ),
                &[],
            ),
            (
                "self-reviewing workers vs 1x1",
                mk_g(
                    vec![t_art()],
                    vec![
                        ag("w1", "a_one", "t1", OutputKind::Asset),
                        ag("w2", "a_tries", "t1", OutputKind::Asset),
                        ag("w3", "a_cands", "t1", OutputKind::Asset),
                    ],
                    vec![],
                ),
                &["w2", "w3"],
            ),
            (
                "disabled reviewer silent",
                mk_g(
                    vec![t_art(), t_ver()],
                    vec![ag("art", "a_one", "t1", OutputKind::Asset), off_rev],
                    vec![fwd(
                        "e1",
                        "art",
                        ports::HARNESS_OUT_ASSET,
                        "rev_off",
                        ports::HARNESS_IN_ASSET,
                    )],
                ),
                &[],
            ),
            (
                "loop exit warns, continue silent",
                {
                    let mut lc = mk_node(
                        "lp",
                        NodeKind::LoopController {
                            policy: LoopPolicy {
                                max_iterations: NonZeroU32::MIN,
                                max_duration_ms: None,
                                max_loop_tokens: None,
                                max_run_tokens: None,
                                break_on_quota_warning: false,
                                until_data: Vec::new(),
                                exit_when: None,
                            },
                        },
                        Some("t1"),
                    );
                    if let Some(m) = lc.ui_meta.as_mut() {
                        m.loop_member_ids = Some(vec![NodeId::from("art")]);
                    }
                    mk_g(
                        vec![t_art(), t_ver()],
                        vec![
                            lc,
                            ag("art", "a_one", "t1", OutputKind::Asset),
                            ag("rev", "a_blind", "t2", OutputKind::Verdict),
                        ],
                        vec![
                            fwd(
                                "e1",
                                "lp",
                                ports::LOOP_CONTINUE,
                                "art",
                                ports::HARNESS_IN_FEEDBACK,
                            ),
                            fwd(
                                "e2",
                                "lp",
                                ports::LOOP_EXIT,
                                "rev",
                                ports::HARNESS_IN_FEEDBACK,
                            ),
                        ],
                    )
                },
                &["rev"],
            ),
        ];
        for (label, g, want) in cases {
            let res = validate_flow_diagnostics(&g, &env.ctx());
            assert!(
                !res.errors
                    .iter()
                    .any(|e| e.code == REVIEWER_MODEL_LACKS_VISION_CODE),
                "{label}"
            );
            let warns: Vec<_> = res
                .warnings
                .iter()
                .filter(|w| w.code == REVIEWER_MODEL_LACKS_VISION_CODE)
                .collect();
            let got: Vec<&str> = warns
                .iter()
                .filter_map(|w| w.node_id.as_ref().map(NodeId::as_str))
                .collect();
            assert_eq!(got, want, "{label}: {warns:?}");
            for w in warns {
                assert!(
                    w.message.contains("blind-m")
                        && w.message.contains("agent '")
                        && w.node_id
                            .as_ref()
                            .is_some_and(|id| w.message.contains(id.as_str())),
                    "{label}: {}",
                    w.message
                );
            }
        }
        Ok(())
    }
}

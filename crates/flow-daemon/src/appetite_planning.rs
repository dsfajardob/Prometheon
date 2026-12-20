//! The appetite while a plan is made (EPC-007 FTR-SIZE, SIZE-02): what the driver passes to the
//! prompt, the size a specification names, and the plan fit check before cards reach the board.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentId, AppetiteChoice, CardId, ComposedPromptPart, FlowAppetitePolicy, FlowGraph,
    FlowTurnDef, HarnessId, HarnessRegistry, NodeKind, Session, StepId, StepMode,
};
use flow_engine::session_engine::{
    appetite::{check_plan_fit, resolve_appetite},
    appetite_plan::{
        PlanRole, appetite_part, held_to, pick_order, plan_refusal, plan_role, spec_step,
    },
    estimates::DoneCardSample,
    routing::route_of,
};

use crate::session_estimates::{estimate_cards, node_agent};

/// What the estimator reads, loaded before the session is edited.
pub(crate) struct Estimator<'a> {
    pub history: &'a [DoneCardSample],
    pub harness_of: &'a BTreeMap<AgentId, HarnessId>,
    pub registry: &'a dyn HarnessRegistry,
}

fn steps_of(session: &Session) -> &[FlowTurnDef] {
    let snap = session.launch_snapshot.as_ref();
    snap.map(|s| s.flow.turns.as_slice()).unwrap_or_default()
}

fn policy_of(session: &Session) -> FlowAppetitePolicy {
    let snap = session.launch_snapshot.as_ref();
    snap.and_then(|s| s.flow.appetite).unwrap_or_default()
}

fn held(session: &Session) -> Option<AppetiteChoice> {
    held_to(session.appetite, session.resolved_appetite)
}

/// The prompt part of `step` (a spec or planning step; else none), and the size to store
/// first: a planning step of a session held to nothing yet takes Medium. The card sizes'
/// durations are those of the CLI of the owner of the first per-card step, else of the step's
/// own first agent.
pub(crate) fn step_appetite(
    session: &Session,
    step: &FlowTurnDef,
    graph: &FlowGraph,
    harness_of: Option<&BTreeMap<AgentId, HarnessId>>,
    registry: &dyn HarnessRegistry,
) -> (Option<ComposedPromptPart>, Option<AppetiteChoice>) {
    let steps = steps_of(session);
    let Some(role) = plan_role(steps, step) else {
        return (None, None);
    };
    let held = held(session);
    let store = (role == PlanRole::Planning && held.is_none()).then_some(AppetiteChoice::Medium);
    let per_card = (steps.iter())
        .filter(|s| s.step_mode == Some(StepMode::PerCardLoop))
        .min_by_key(|s| s.order_index);
    let owner = per_card.and_then(|s| route_of(graph, &s.id, None, None).into_iter().next());
    let own = |id: &StepId| {
        (graph.nodes.iter())
            .filter(|n| matches!(n.kind, NodeKind::Agent { .. }))
            .find(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(id))
            .map(|n| n.id.clone())
    };
    let node = owner.map(|o| o.node_id).or_else(|| own(&step.id));
    let none = BTreeMap::new();
    let harness =
        node.and_then(|n| node_agent(session, graph, &n, harness_of.unwrap_or(&none)).harness_id);
    let defaults = harness.and_then(|h| registry.estimate_defaults(&h));
    let part = appetite_part(role, held.or(store), &policy_of(session), defaults.as_ref());
    (part, store)
}

/// When `step_id` is the spec step and the session is held to nothing yet: stores the size the
/// specification's first line names (Medium when it names none, or there is no text) and
/// returns it.
pub(crate) fn resolve_from_spec(
    session: &mut Session,
    step_id: &StepId,
    text: Option<&str>,
) -> Option<AppetiteChoice> {
    let is_spec = spec_step(steps_of(session)).is_some_and(|s| &s.id == step_id);
    if !is_spec || held(session).is_some() {
        return None;
    }
    let size = resolve_appetite(AppetiteChoice::Auto, text).unwrap_or(AppetiteChoice::Medium);
    session.resolved_appetite = Some(size);
    Some(size)
}

/// The plan fit check of `session`, whose cards the drafts were just applied to. A plan past
/// the limit is refused on the first attempt (`Err`, telling which cards to mark later); from
/// the second on, the cards past the limit are put off for later and `Ok` says so. The first
/// card in pick order always stays. A session held to nothing yet takes Medium.
pub(crate) fn fit_plan(
    session: &mut Session,
    estimator: &Estimator<'_>,
    attempt: u32,
) -> Result<Option<String>, String> {
    let held = held(session).unwrap_or(AppetiteChoice::Medium);
    session.resolved_appetite.get_or_insert(held);
    let policy = policy_of(session);
    let default = (session.launch_snapshot.as_ref()).and_then(|s| s.default_max_parallel_cards);
    let order = pick_order(&session.id, &session.cards, steps_of(session), default);
    let picked = order
        .iter()
        .filter_map(|id| session.cards.iter().find(|c| &c.id == id));
    let (history, harness_of) = (estimator.history, estimator.harness_of);
    let estimates = estimate_cards(session, picked, history, harness_of, estimator.registry);
    let cards: Vec<_> = (order.iter())
        .filter_map(|id| estimates.get(id).map(|e| (id.clone(), e)))
        .collect();
    let Some(fit) = check_plan_fit(&policy, held, &cards) else {
        return Ok(None);
    };
    if fit.deferred_card_ids.is_empty() {
        return Ok(None);
    }
    let deferred: BTreeSet<&CardId> = fit.deferred_card_ids.iter().collect();
    let codes: Vec<String> = (session.cards.iter())
        .filter(|c| deferred.contains(&c.id))
        .map(|c| c.code.clone())
        .collect();
    if attempt <= 1 {
        let codes: Vec<&str> = codes.iter().map(String::as_str).collect();
        return Err(plan_refusal(&fit, &codes));
    }
    for card in (session.cards.iter_mut()).filter(|c| deferred.contains(&c.id)) {
        card.later = Some(true);
    }
    Ok(Some(format!(
        "Cards {} did not fit the appetite (at most {} minutes) and were put off for later.",
        codes.join(", "),
        fit.limit_minutes
    )))
}

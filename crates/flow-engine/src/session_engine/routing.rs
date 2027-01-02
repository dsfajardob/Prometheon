//! Pure owner routing: where a card goes along the flow's router edges for its owner tag and
//! folder, who works in a round, and who owns a fix card. A router condition reads a card as
//! the router executor reads an output (`tag` is the card's owner tag, `card.folder_id` its
//! folder), through the whitelisted condition evaluator. No I/O; results go by node id. When
//! no owner is found the result is empty and the caller decides.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    CardId, EdgeInteraction, EdgeKind, FlowEdge, FlowGraph, FlowNode, FlowValue, NodeId, NodeKind,
    NodePosition, PortDataType, PortId, RoundRosterNode, RoundTeamMember, RoundTeamRole,
    RoundTeamSummary, RouteTarget, SessionCard, StepId, default_ports_for_kind, ports,
};
use serde_json::{Value, json};

use crate::conditions::parse_condition;
use crate::disabled_effects::{bypass_disabled_nodes, reduce_graph};
use crate::executors::router::{port_for_rule, taken_routes};
use crate::expr::{Expr, ExprRoot, build_eval_context, eval_expr};

/// A node of `step_id` that does its work and may own its cards: an agent, a CLI or a flow step.
pub(crate) fn is_step_agent(node: &FlowNode, step_id: &StepId) -> bool {
    matches!(
        node.kind,
        NodeKind::Agent { .. } | NodeKind::Harness { .. } | NodeKind::SubFlow { .. }
    ) && node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(step_id)
}

fn step_agents<'a>(graph: &'a FlowGraph, step_id: &StepId) -> StepAgents<'a> {
    (graph.nodes.iter())
        .filter(|n| is_step_agent(n, step_id))
        .map(|n| (&n.id, n))
        .collect()
}

/// An edge that hands work on; talk lines and round links do not.
pub(crate) fn hands_on(edge: &FlowEdge) -> bool {
    edge.kind == EdgeKind::Forward
        && matches!(
            edge.interaction,
            None | Some(EdgeInteraction::OutputHandoff)
        )
}

/// Whether an agent of the step hands work to `id` (a verdict router inside the step).
fn fed_by_step(graph: &FlowGraph, agents: &StepAgents<'_>, id: &NodeId) -> bool {
    (graph.edges.iter())
        .any(|e| &e.target_node == id && hands_on(e) && agents.contains_key(&e.source_node))
}

type StepAgents<'a> = BTreeMap<&'a NodeId, &'a FlowNode>;

/// The step's entry routers, each with its edges into the step: routers that lead to an agent
/// of the step and that no agent of the step hands work to.
fn entry_routers<'a>(
    graph: &'a FlowGraph,
    agents: &StepAgents<'_>,
) -> Vec<(&'a FlowNode, Vec<&'a FlowEdge>)> {
    (graph.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::Router { .. }))
        .filter(|router| !fed_by_step(graph, agents, &router.id))
        .filter_map(|router| {
            let into_step: Vec<&FlowEdge> = (graph.edges.iter())
                .filter(|e| e.source_node == router.id && hands_on(e))
                .filter(|e| agents.contains_key(&e.target_node))
                .collect();
            (!into_step.is_empty()).then_some((router, into_step))
        })
        .collect()
}

/// The output ports of `router` a card with owner `tag` in `folder` takes: each route whose
/// condition holds, each route with no condition and, when no condition held, the default
/// routes; a router with no routes passes everything on its one output. A condition that does
/// not parse never holds.
fn card_ports(router: &FlowNode, tag: Option<&str>, folder: Option<&str>) -> BTreeSet<PortId> {
    let NodeKind::Router {
        route_field,
        routes,
    } = &router.kind
    else {
        return BTreeSet::new();
    };
    if routes.is_empty() {
        return BTreeSet::from([PortId::from(ports::ROUTER_OUT)]);
    }
    let card = FlowValue::Json(json!({ "tag": tag, "folder_id": folder }));
    let ctx = build_eval_context(&card, None, route_field.as_deref(), 0, Some(&router.id));
    let Ok(taken) = taken_routes(routes, |_, raw| {
        Ok::<_, std::convert::Infallible>(parse_condition(raw).is_ok_and(|e| eval_expr(&e, &ctx)))
    });
    (routes.iter().zip(taken))
        .filter(|(_, take)| *take)
        .map(|(rule, _)| port_for_rule(rule))
        .collect()
}

/// Whether the owners of `step_id`'s cards are checked: an entry router leads into the step.
/// A step with none takes every card and runs each of them with all of its nodes.
#[must_use]
pub fn checks_owners(graph: &FlowGraph, step_id: &StepId) -> bool {
    !entry_routers(graph, &step_agents(graph, step_id)).is_empty()
}

/// The agent nodes of `step_id` a card with owner `tag` (`None`: no tag) in `folder` goes to.
///
/// When entry routers lead into the step, the card takes the routes they would take for it:
/// each route whose condition holds, each route with no condition and, when no condition held,
/// the default routes. A condition that does not parse never holds (a flow with one is refused
/// when written). A step with no entry router ([`checks_owners`] is false; callers check no
/// owners there) gives the agents of the step that work is handed to from outside the step's
/// own work (an earlier step, an input, the step's loop): who a round team counts as owners.
#[must_use]
pub fn route_of(
    graph: &FlowGraph,
    step_id: &StepId,
    tag: Option<&str>,
    folder: Option<&str>,
) -> Vec<RouteTarget> {
    let agents = step_agents(graph, step_id);
    let routers = entry_routers(graph, &agents);
    let mut reached = BTreeSet::new();
    for (router, into_step) in &routers {
        let ports = card_ports(router, tag, folder);
        reached.extend(
            (into_step.iter())
                .filter(|e| ports.contains(&e.source_port))
                .map(|e| &e.target_node),
        );
    }
    if routers.is_empty() {
        reached.extend(
            (graph.edges.iter())
                .filter(|e| hands_on(e) && agents.contains_key(&e.target_node))
                .filter(|e| !agents.contains_key(&e.source_node))
                .filter(|e| !fed_by_step(graph, &agents, &e.source_node))
                .map(|e| &e.target_node),
        );
    }
    (agents.iter())
        .filter(|(id, _)| reached.contains(*id))
        .map(|(_, node)| RouteTarget {
            tag: tag.map(str::to_owned),
            node_id: node.id.clone(),
            agent_name: node.label.clone(),
            step_id: Some(step_id.clone()),
        })
        .collect()
}

/// Every owner route a card in `folder` can take through all of `steps` (the per-card steps
/// whose owners are checked): the any-tag routes (`tag: None`) of each step, then by tag each
/// tag an entry router's condition compares `tag` with, each step's routes for it, leaving out
/// a tag route that reaches an agent the any-tag routes of its step already reach. A tag (or
/// "any tag") is listed only when it reaches an owner in every one of `steps`, so the card that
/// takes a listed route ([`draft_owner`]) finds an owner at each of them.
#[must_use]
pub fn available_routes(
    graph: &FlowGraph,
    steps: &[StepId],
    folder: Option<&str>,
) -> Vec<RouteTarget> {
    if steps.is_empty() {
        return Vec::new();
    }
    let mut tags = BTreeSet::new();
    for step in steps {
        for (router, _) in entry_routers(graph, &step_agents(graph, step)) {
            if let NodeKind::Router { routes, .. } = &router.kind {
                for when in routes.iter().filter_map(|r| r.when.as_deref()) {
                    if let Ok(expr) = parse_condition(when) {
                        tag_literals(&expr, &mut tags);
                    }
                }
            }
        }
    }
    // The routes of `tag` at each step, when it reaches an owner at every one.
    let everywhere = |tag: Option<&str>| -> Option<Vec<RouteTarget>> {
        let mut out = Vec::new();
        for step in steps {
            let routes = route_of(graph, step, tag, folder);
            if routes.is_empty() {
                return None;
            }
            out.extend(routes);
        }
        Some(out)
    };
    let mut out = everywhere(None).unwrap_or_default();
    let any: BTreeSet<(Option<&StepId>, &NodeId)> = out
        .iter()
        .map(|r| (r.step_id.as_ref(), &r.node_id))
        .collect();
    let mut tagged = Vec::new();
    for tag in &tags {
        tagged.extend(
            everywhere(Some(tag))
                .into_iter()
                .flatten()
                .filter(|r| !any.contains(&(r.step_id.as_ref(), &r.node_id))),
        );
    }
    out.extend(tagged);
    out
}

/// The first of `steps` where a card with `tags` in `folder` reaches no owner on its own: with
/// none of its tags and with no tag. `None`: each step takes it.
#[must_use]
pub fn blocking_step<'a>(
    graph: &FlowGraph,
    steps: &'a [StepId],
    tags: &[String],
    folder: Option<&str>,
) -> Option<&'a StepId> {
    steps.iter().find(|step| {
        let routes = available_routes(graph, std::slice::from_ref(*step), folder);
        draft_owner(tags, None, &routes).is_none()
    })
}

fn tag_literals(expr: &Expr, out: &mut BTreeSet<String>) {
    let is_tag =
        |e: &Expr| matches!(e, Expr::Path { root: ExprRoot::Tag, fields } if fields.is_empty());
    match expr {
        Expr::Literal(_) | Expr::Path { .. } | Expr::Name(_) => {}
        Expr::List(items) => items.iter().for_each(|item| tag_literals(item, out)),
        Expr::Not(inner) => tag_literals(inner, out),
        Expr::Binary { left, right, .. } => {
            for (side, other) in [(left, right), (right, left)] {
                if !is_tag(side) {
                    continue;
                }
                let values = if let Expr::List(items) = other.as_ref() {
                    items.as_slice()
                } else {
                    std::slice::from_ref(other.as_ref())
                };
                for value in values {
                    if let Expr::Literal(Value::String(text)) = value {
                        out.insert(text.clone());
                    }
                }
            }
            tag_literals(left, out);
            tag_literals(right, out);
        }
    }
}

/// The route a card draft takes among `routes` (its folder's): the first of its tags, then
/// "any tag", that a route of the named owner (any owner when none is named) takes. A name is
/// matched ignoring case and spacing ([`same_owner`]); a blank one names no owner. OWNER-03
/// sets `SessionCard::owner_tag` to this route's `tag`, through this same function, when a
/// card is created, updated or synced.
#[must_use]
pub fn draft_owner<'a>(
    tags: &[String],
    assigned: Option<&str>,
    routes: &'a [RouteTarget],
) -> Option<&'a RouteTarget> {
    let assigned = assigned.filter(|name| !name.trim().is_empty());
    (tags.iter().map(|t| Some(t.as_str())).chain([None])).find_map(|tag| {
        (routes.iter()).find(|r| {
            r.tag.as_deref() == tag && assigned.is_none_or(|name| same_owner(&r.agent_name, name))
        })
    })
}

/// Whether two owner names name the same agent: equal once case and all spacing are ignored.
#[must_use]
pub fn same_owner(a: &str, b: &str) -> bool {
    fn key(s: &str) -> impl Iterator<Item = char> + '_ {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
    }
    key(a).eq(key(b))
}

/// What would give a card that [`draft_owner`] finds no route for an owner among `routes`:
/// when it names an agent that owns none of them (a checker, an agent off the session, a
/// typo), to name one of the owners or leave the name empty; otherwise the tags to give it.
/// `None` when there is no route at all.
#[must_use]
pub fn owner_hint(assigned: Option<&str>, routes: &[RouteTarget]) -> Option<String> {
    if routes.is_empty() {
        return None;
    }
    let named = assigned.filter(|name| !name.trim().is_empty());
    if named.is_some_and(|name| !routes.iter().any(|r| same_owner(&r.agent_name, name))) {
        let mut owners: Vec<&str> = Vec::new();
        for route in routes {
            if !owners.contains(&route.agent_name.as_str()) {
                owners.push(&route.agent_name);
            }
        }
        return Some(format!(
            "Name one of the listed owners ({}) or leave the name empty.",
            owners.join(", ")
        ));
    }
    Some(format!("Tag it with one of: {}.", describe_routes(routes)))
}

/// `routes` as an agent reads them: "`web` → Web Dev, any tag → Docs". Routes of several steps
/// each name their step: "`web` → Web Dev (step `build`)".
#[must_use]
pub fn describe_routes(routes: &[RouteTarget]) -> String {
    if routes.is_empty() {
        return "none".to_owned();
    }
    let steps: BTreeSet<Option<&StepId>> = routes.iter().map(|r| r.step_id.as_ref()).collect();
    (routes.iter())
        .map(|r| {
            let route = match r.tag.as_deref() {
                None => format!("any tag → {}", r.agent_name),
                Some(tag) => format!("`{tag}` → {}", r.agent_name),
            };
            match r.step_id.as_ref().filter(|_| steps.len() > 1) {
                Some(step) => format!("{route} (step `{step}`)"),
                None => route,
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every agent of `step_id` with the agents of the step whose work it checks: those that hand
/// work on to it, directly or through other agents of the step (never through a router or a
/// loop, never back through a loop-back edge).
#[must_use]
pub fn step_roster(graph: &FlowGraph, step_id: &StepId) -> Vec<RoundRosterNode> {
    let agents = step_agents(graph, step_id);
    (agents.iter())
        .map(|(id, node)| {
            let mut checks: BTreeSet<&NodeId> = BTreeSet::new();
            let mut frontier = vec![*id];
            while let Some(to) = frontier.pop() {
                let from = (graph.edges.iter())
                    .filter(|e| hands_on(e) && &e.target_node == to)
                    .map(|e| &e.source_node)
                    .filter(|from| agents.contains_key(*from) && *from != *id);
                for from in from {
                    if checks.insert(from) {
                        frontier.push(from);
                    }
                }
            }
            RoundRosterNode {
                node_id: (*id).clone(),
                agent_name: node.label.clone(),
                step_id: Some(step_id.clone()),
                checks: checks.into_iter().cloned().collect(),
            }
        })
        .collect()
}

/// Who works in `round` of `step_id`: the owners the `selected` cards route to, the other
/// agents of the step that check an owner's work ([`step_roster`]: verifiers, the whole chain
/// downstream of the owners), each with the cards it works on, and the step's remaining
/// agents (off-round). `roster` is the whole step.
#[must_use]
pub fn compute_round_team(
    graph: &FlowGraph,
    step_id: &StepId,
    round: u32,
    selected: &[SessionCard],
) -> RoundTeamSummary {
    let roster = step_roster(graph, step_id);
    // Each selected card with the owner nodes it routes to.
    let routed: Vec<(&SessionCard, BTreeSet<NodeId>)> = (selected.iter())
        .map(|c| {
            let owners = route_of(
                graph,
                step_id,
                c.owner_tag.as_deref(),
                c.folder_id.as_deref(),
            );
            (c, owners.into_iter().map(|t| t.node_id).collect())
        })
        .collect();
    let owners: BTreeSet<&NodeId> = routed.iter().flat_map(|(_, o)| o).collect();
    let (mut members, mut off_round_node_ids) = (Vec::new(), Vec::new());
    for node in &roster {
        let id = &node.node_id;
        let (role, cards): (_, Vec<_>) = if owners.contains(id) {
            let cards = (routed.iter()).filter(|(_, o)| o.contains(id));
            (
                RoundTeamRole::Owner,
                cards.map(|(c, _)| c.id.clone()).collect(),
            )
        } else {
            let checked = |o: &BTreeSet<NodeId>| node.checks.iter().any(|n| o.contains(n));
            let cards: Vec<_> = (routed.iter()).filter(|(_, o)| checked(o)).collect();
            if cards.is_empty() {
                off_round_node_ids.push(id.clone());
                continue;
            }
            (
                RoundTeamRole::Verifier,
                cards.iter().map(|(c, _)| c.id.clone()).collect(),
            )
        };
        members.push(RoundTeamMember {
            node_id: id.clone(),
            agent_name: node.agent_name.clone(),
            role,
            step_id: Some(step_id.clone()),
            card_ids: cards,
        });
    }
    RoundTeamSummary {
        round,
        members,
        off_round_node_ids,
        roster,
    }
}

/// The graph a per-card run of `step_id` on `card` works from, out of the launch graph:
/// - the agents of the step off the card's own team ([`compute_round_team`] over this card
///   alone: its owners and the agents that check them stay) are taken out;
/// - each entry router of the step is passed over after the routes the card does not take are
///   cut ([`card_ports`], the same choice [`route_of`] makes): the work handed to the router
///   goes on, unchanged, only along the routes this card takes (into its owners, and into any
///   node on those routes that is no agent);
/// - every hand-off that came from an agent taken out, or along a route the card does not take,
///   now comes from an input holding `Skip` whose output has the type of the port it feeds (one
///   input per type), so the node it fed is skipped when all it gets is `Skip` (it never runs
///   with nothing), and a checker of several owners gets `Skip` from another card's owner;
/// - an edge into a router that is passed over keeps its condition on the edges that replace it.
///
/// Disabled nodes are passed over as [`bypass_disabled_nodes`] does. A step whose owners are
/// not checked ([`checks_owners`]) runs every card with all of its nodes: `graph` as it is.
#[must_use]
pub fn card_run_graph(graph: &FlowGraph, step_id: &StepId, card: &SessionCard) -> FlowGraph {
    if !checks_owners(graph, step_id) {
        return graph.clone();
    }
    let agents = step_agents(graph, step_id);
    let team = compute_round_team(graph, step_id, 0, std::slice::from_ref(card));
    let off: BTreeSet<NodeId> = team.off_round_node_ids.into_iter().collect();
    let handoff = |e: &FlowEdge| {
        e.kind == EdgeKind::Forward && e.interaction != Some(EdgeInteraction::Conversation)
    };
    let (tag, folder) = (card.owner_tag.as_deref(), card.folder_id.as_deref());
    let mut passed = BTreeSet::new();
    let mut cut: BTreeSet<&str> = BTreeSet::new();
    for (router, _) in entry_routers(graph, &agents) {
        let taken = card_ports(router, tag, folder);
        cut.extend(
            (graph.edges.iter())
                .filter(|e| e.source_node == router.id && handoff(e))
                .filter(|e| !taken.contains(&e.source_port))
                .map(|e| e.id.as_str()),
        );
        passed.insert(router.id.clone());
    }
    let skipped: Vec<&FlowEdge> = (graph.edges.iter())
        .filter(|e| handoff(e) && !off.contains(&e.target_node))
        .filter(|e| off.contains(&e.source_node) || cut.contains(e.id.as_str()))
        .collect();
    // The conditions on the edges into each passed router, kept for the exact edges replacing
    // them (`{in}~{out}`, as [`bypass_disabled_nodes`] names them) over the routes kept.
    let mut into_passed: BTreeMap<String, (Option<&str>, Option<bool>)> = BTreeMap::new();
    for inn in (graph.edges.iter()).filter(|e| passed.contains(&e.target_node) && handoff(e)) {
        let outs = (graph.edges.iter()).filter(|o| {
            o.source_node == inn.target_node && handoff(o) && !cut.contains(o.id.as_str())
        });
        for o in outs {
            into_passed.insert(
                format!("{}~{}", inn.id, o.id),
                (inn.when.as_deref(), inn.is_default),
            );
        }
    }
    let mut out = reduce_graph(graph, &off);
    out.edges.retain(|e| !cut.contains(e.id.as_str()));
    for edge in (out.edges.iter_mut()).filter(|e| passed.contains(&e.source_node)) {
        // The route was already chosen for this card.
        (edge.when, edge.is_default) = (None, None);
    }
    let port_type = |e: &FlowEdge| {
        (graph.nodes.iter())
            .find(|n| n.id == e.target_node)
            .and_then(|n| n.inputs.iter().find(|p| p.id == e.target_port))
            .map_or(PortDataType::Any, |p| p.data_type)
    };
    let mut skips: Vec<PortDataType> = Vec::new();
    for edge in skipped {
        let ty = port_type(edge);
        let skip = NodeId::from(format!("card_skip__{}__{ty:?}", step_id.as_str()));
        if !skips.contains(&ty) {
            skips.push(ty);
            let kind = NodeKind::Input {
                value: FlowValue::Skip,
            };
            let (inputs, mut outputs) = default_ports_for_kind(&kind);
            for port in &mut outputs {
                port.data_type = ty;
            }
            out.nodes.push(FlowNode {
                id: skip.clone(),
                label: "Not this card".to_owned(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            });
        }
        out.edges.push(FlowEdge {
            id: format!("{}~skip", edge.id),
            source_node: skip,
            source_port: PortId::from(ports::INPUT_OUT),
            target_node: edge.target_node.clone(),
            target_port: edge.target_port.clone(),
            kind: edge.kind,
            interaction: edge.interaction,
            when: None,
            is_default: None,
            fan_out: edge.fan_out,
            handoff_mode: edge.handoff_mode,
        });
    }
    let mut run = bypass_disabled_nodes(&out, &passed);
    for edge in &mut run.edges {
        if let Some((when, is_default)) = into_passed.get(&edge.id) {
            (edge.when, edge.is_default) = (when.map(str::to_owned), *is_default);
        }
    }
    run
}

/// The team kept for a round once `live` was worked out at a per-card dispatch. `live` counts
/// only the cards still open, so when `stored` is of the same round its members stay (a card
/// that finished keeps its owner and checkers on the team): each member's cards are the union
/// of both, a node that owned a card in either is an owner, and off-round are the nodes either
/// left off that are no member. The roster is `live`'s.
#[must_use]
pub fn merge_round_team(
    stored: Option<&RoundTeamSummary>,
    live: RoundTeamSummary,
) -> RoundTeamSummary {
    let Some(stored) = stored.filter(|s| s.round == live.round) else {
        return live;
    };
    let mut members: BTreeMap<NodeId, RoundTeamMember> = BTreeMap::new();
    for member in stored.members.iter().cloned().chain(live.members) {
        match members.get_mut(&member.node_id) {
            Some(kept) => {
                if member.role == RoundTeamRole::Owner {
                    kept.role = RoundTeamRole::Owner;
                }
                let cards: BTreeSet<CardId> =
                    kept.card_ids.drain(..).chain(member.card_ids).collect();
                kept.card_ids = cards.into_iter().collect();
            }
            None => {
                members.insert(member.node_id.clone(), member);
            }
        }
    }
    let off: BTreeSet<NodeId> = (stored.off_round_node_ids.iter().cloned())
        .chain(live.off_round_node_ids)
        .filter(|id| !members.contains_key(id))
        .collect();
    RoundTeamSummary {
        round: live.round,
        members: members.into_values().collect(),
        off_round_node_ids: off.into_iter().collect(),
        roster: live.roster,
    }
}

/// The owner of a fix card in `folder`, at the first of `steps` (the per-card steps whose
/// owners are checked): the route of the owner tag most of the round's cards in that folder
/// carry (ties: the first tag), else, with no such card, the first route that takes any tag.
/// The tag must reach an owner at every one of `steps`. `None`: no owner was found.
#[must_use]
pub fn resolve_fix_card_owner(
    graph: &FlowGraph,
    steps: &[StepId],
    folder: Option<&str>,
    round_cards: &[SessionCard],
) -> Option<RouteTarget> {
    let first = |tag: Option<&str>| {
        let reaches = |step: &StepId| !route_of(graph, step, tag, folder).is_empty();
        if !steps.iter().all(reaches) {
            return None;
        }
        route_of(graph, steps.first()?, tag, folder)
            .into_iter()
            .next()
    };
    let mut counts = BTreeMap::<Option<&str>, usize>::new();
    for card in round_cards
        .iter()
        .filter(|c| c.folder_id.as_deref() == folder)
    {
        *counts.entry(card.owner_tag.as_deref()).or_default() += 1;
    }
    match (counts.into_iter()).max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))) {
        Some((tag, _)) => first(tag),
        None => first(None),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        CardId, FlowId, FlowNodeUiMeta, LoopPolicy, NodePosition, RouterBranchRule,
    };

    use super::*;

    fn node(id: &str, step: &str, kind: NodeKind) -> FlowNode {
        let ui_meta = FlowNodeUiMeta {
            turn_id: Some(StepId::from(step)),
            ..FlowNodeUiMeta::default()
        };
        let label = id.replace('_', " ");
        let (position, inputs, outputs) = (NodePosition::default(), Vec::new(), Vec::new());
        let ui_meta = Some(ui_meta);
        let id = NodeId::from(id);
        FlowNode {
            id,
            label,
            position,
            kind,
            inputs,
            outputs,
            ui_meta,
        }
    }

    fn agent(id: &str, step: &str) -> FlowNode {
        let kind = NodeKind::Agent {
            agent_id: None,
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        node(id, step, kind)
    }

    fn edge(from: &str, port: &str, to: &str) -> FlowEdge {
        FlowEdge {
            id: format!("{from}-{to}"),
            source_node: NodeId::from(from),
            source_port: PortId::from(port),
            target_node: NodeId::from(to),
            target_port: PortId::from("in"),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    /// Router `rt` of step `build` sends `web` cards of `fld_web` to `web_dev` and `api`/`db`
    /// cards of `fld_api`/`fld_db` to `api_dev`; both hand on to `qa`. With `fallback`, a
    /// default route sends every other card to `docs`. Step `ship` has no router: `qa` hands to
    /// `writer`, which hands on to `editor`.
    fn graph(fallback: bool) -> FlowGraph {
        let rule = |id: &str, when: Option<&str>| RouterBranchRule {
            id: id.to_owned(),
            label: None,
            when: when.map(str::to_owned),
            is_default: when.is_none(),
            target_port: None,
        };
        let mut routes = vec![
            rule("r_web", Some("tag == 'web' && card.folder_id == 'fld_web'")),
            rule(
                "r_api",
                Some("tag in ['api', 'db'] && card.folder_id in ['fld_api', 'fld_db']"),
            ),
        ];
        routes.extend(fallback.then(|| rule("rest", None)));
        let router = NodeKind::Router {
            route_field: None,
            routes,
        };
        let mut nodes = vec![node("rt", "build", router), agent("pm", "plan")];
        nodes.extend(["web_dev", "api_dev", "qa", "docs"].map(|id| agent(id, "build")));
        nodes.extend(["writer", "editor"].map(|id| agent(id, "ship")));
        let mut talk = edge("writer", "text", "pm");
        talk.interaction = Some(EdgeInteraction::Conversation);
        let edges = vec![
            edge("start", "out", "pm"),
            edge("pm", "result", "rt"),
            edge("rt", "r_web", "web_dev"),
            edge("rt", "r_api", "api_dev"),
            edge("rt", "rest", "docs"),
            edge("web_dev", "workspace", "qa"),
            edge("api_dev", "workspace", "qa"),
            edge("qa", "result", "writer"),
            edge("writer", "result", "editor"),
            talk,
        ];
        flow(nodes, edges)
    }

    fn flow(nodes: Vec<FlowNode>, edges: Vec<FlowEdge>) -> FlowGraph {
        let (id, name, description) = (FlowId::from("f"), String::new(), String::new());
        FlowGraph {
            id,
            name,
            description,
            nodes,
            edges,
            ui_meta: None,
        }
    }

    /// Shaped like the shipped product team's build step: `pm` (plan) hands to the step's loop
    /// and to `backend`; the loop hands to `backend` and `frontend`; `backend` hands on to
    /// `frontend`, `frontend` to `qa`, and `qa` loops back. With `verdict_router`, `qa` feeds a
    /// router that sends a failed verdict to `backend` and the rest to `writer` (next step).
    fn factory(verdict_router: bool) -> FlowGraph {
        let policy = LoopPolicy {
            max_iterations: NonZeroU32::MIN,
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let mut nodes = vec![
            agent("pm", "plan"),
            node("dev_loop", "impl", NodeKind::LoopController { policy }),
            agent("writer", "ship"),
        ];
        nodes.extend(["backend", "frontend", "qa"].map(|id| agent(id, "impl")));
        let mut loop_back = edge("qa", "result", "dev_loop");
        loop_back.kind = EdgeKind::LoopBack;
        let mut edges = vec![
            edge("pm", "result", "dev_loop"),
            edge("pm", "workspace", "backend"),
            edge("dev_loop", "continue", "backend"),
            edge("dev_loop", "continue", "frontend"),
            edge("backend", "workspace", "frontend"),
            edge("frontend", "workspace", "qa"),
            loop_back,
        ];
        if verdict_router {
            let rule = |id: &str, when: Option<&str>| RouterBranchRule {
                id: id.to_owned(),
                label: None,
                when: when.map(str::to_owned),
                is_default: when.is_none(),
                target_port: None,
            };
            let routes = vec![rule("fail", Some("verdict == 'fail'")), rule("rest", None)];
            let route_field = Some("verdict".to_owned());
            nodes.push(node(
                "vr",
                "impl",
                NodeKind::Router {
                    route_field,
                    routes,
                },
            ));
            edges.extend([
                edge("qa", "result", "vr"),
                edge("vr", "fail", "backend"),
                edge("vr", "rest", "writer"),
            ]);
        }
        flow(nodes, edges)
    }

    type RouteCase<'a> = (
        bool,
        &'a str,
        Option<&'a str>,
        Option<&'a str>,
        &'a [&'a str],
    );
    type FixCase<'a> = (&'a str, &'a [SessionCard], Option<&'a str>);

    fn ids<'a>(targets: impl IntoIterator<Item = &'a RouteTarget>) -> Vec<String> {
        targets
            .into_iter()
            .map(|t| format!("{}>{}", t.tag.as_deref().unwrap_or("*"), t.node_id))
            .collect()
    }

    fn card(tag: Option<&str>, folder: &str) -> SessionCard {
        card_with_id("crd_1", tag, folder)
    }

    fn card_with_id(id: &str, tag: Option<&str>, folder: &str) -> SessionCard {
        let json = json!({"id":id,"session_id":"ses_1","code":"C-1","title":"T","brief":"",
            "column":"Backlog","group_name":null,"folder_id":folder,"tags":[],"depends_on_codes":[],
            "assigned_agent_name":null,"author_name":"PM","round":1,"iteration":0,
            "max_iterations":3,"size":"M","branch_name":null,"commits_count":0,
            "passed_qa_first_try":false,"sent_back_count":0,"total_tokens":0,
            "updated_at_utc_ms":1,"owner_tag":tag});
        serde_json::from_value(json).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn routes_by_tag_and_folder_with_default_and_routerless_steps() {
        // (default route, step, tag, folder, where the card goes)
        let cases: [RouteCase<'_>; 8] = [
            (
                false,
                "build",
                Some("web"),
                Some("fld_web"),
                &["web>web_dev"],
            ),
            (false, "build", Some("web"), Some("fld_api"), &[]), // GAP-OWNER: folder mismatch
            (false, "build", Some("db"), Some("fld_db"), &["db>api_dev"]),
            (false, "build", Some("ops"), Some("fld_web"), &[]),
            (true, "build", Some("web"), Some("fld_api"), &["web>docs"]), // default route
            (
                true,
                "build",
                Some("web"),
                Some("fld_web"),
                &["web>web_dev"],
            ),
            (false, "ship", Some("any"), None, &["any>writer"]), // no router: owner
            (false, "plan", None, None, &["*>pm"]),
        ];
        for (fallback, step, tag, folder, want) in cases {
            let got = route_of(&graph(fallback), &StepId::from(step), tag, folder);
            assert_eq!(ids(&got), want, "{step} {tag:?} {folder:?}");
        }
        // (verdict router inside the step, tag, owners): in-step handoffs and a router that
        // the step's agents feed do not take owners away.
        for (verdict_router, tag, want) in [
            (false, None, ["*>backend", "*>frontend"]),
            (true, Some("web"), ["web>backend", "web>frontend"]),
        ] {
            let got = route_of(&factory(verdict_router), &StepId::from("impl"), tag, None);
            assert_eq!(ids(&got), want, "{verdict_router}");
        }
        let all = available_routes(&graph(true), &[StepId::from("build")], Some("fld_api"));
        assert_eq!(ids(&all), ["*>docs", "api>api_dev", "db>api_dev"]);
        let impl_routes = available_routes(&factory(true), &[StepId::from("impl")], None);
        assert_eq!(ids(&impl_routes), ["*>backend", "*>frontend"]);
        assert_eq!(
            describe_routes(&all[..2]),
            "any tag → docs, `api` → api dev"
        );
        let owner = draft_owner(&["x".to_owned(), "api".to_owned()], Some("api dev"), &all);
        assert_eq!(ids(owner), ["api>api_dev"]);
        assert_eq!(
            draft_owner(&["x".to_owned()], None, &all).map(|r| &r.tag),
            Some(&None)
        );
        assert_eq!(draft_owner(&[], Some("qa"), &all), None);
        // A named owner matches ignoring case and spacing; a blank name names no owner.
        for name in [" API  dev ", "apidev", "Api Dev"] {
            let owner = draft_owner(&["api".to_owned()], Some(name), &all);
            assert_eq!(ids(owner), ["api>api_dev"], "{name}");
        }
        assert_eq!(ids(draft_owner(&[], Some("  "), &all)), ["*>docs"]);
        // A name that owns no route (here a checker) is to be fixed, not the tags.
        assert_eq!(
            owner_hint(Some("QA"), &all).as_deref(),
            Some("Name one of the listed owners (docs, api dev) or leave the name empty.")
        );
        assert_eq!(
            owner_hint(Some("api dev"), &all[1..2]).as_deref(),
            Some("Tag it with one of: `api` → api dev.")
        );
        assert_eq!(owner_hint(None, &[]), None);
    }

    /// A flow step of a per-card step owns the cards routed to it, as an agent does.
    #[test]
    fn a_card_routed_to_a_flow_step_is_owned_by_it() {
        let mut g = graph(true);
        for node in g.nodes.iter_mut().filter(|n| n.id.as_str() == "docs") {
            node.kind = NodeKind::SubFlow {
                flow_id: FlowId::from("flw_child"),
                pinned_version: None,
                output_kind: flow_contracts::OutputKind::Asset,
                input_template: None,
                given_bindings: None,
                folder_access: None,
                yolo: None,
                limits: None,
                skip_spec_if_card_is_spec: None,
            };
        }
        let build = StepId::from("build");
        for (tag, folder, want) in [
            (Some("web"), "fld_api", ["web>docs"]),
            (Some("web"), "fld_web", ["web>web_dev"]),
        ] {
            assert_eq!(ids(&route_of(&g, &build, tag, Some(folder))), want);
        }
        let team = compute_round_team(&g, &build, 1, &[card(Some("web"), "fld_api")]);
        let owners: Vec<&str> = (team.members.iter())
            .filter(|m| m.role == RoundTeamRole::Owner)
            .map(|m| m.node_id.as_str())
            .collect();
        assert_eq!(owners, ["docs"]);
    }

    /// [`graph`] with a router `rv` in step `ship` that takes only `web` cards (to `writer`).
    fn two_card_steps() -> FlowGraph {
        let mut g = graph(true);
        let rule = |id: &str, when: Option<&str>| RouterBranchRule {
            id: id.to_owned(),
            label: None,
            when: when.map(str::to_owned),
            is_default: when.is_none(),
            target_port: None,
        };
        let routes = vec![rule("r_web", Some("tag == 'web'")), rule("rest", None)];
        let route_field = None;
        g.nodes.push(node(
            "rv",
            "ship",
            NodeKind::Router {
                route_field,
                routes,
            },
        ));
        g.edges.retain(|e| e.id != "qa-writer");
        g.edges
            .extend([edge("qa", "result", "rv"), edge("rv", "r_web", "writer")]);
        g
    }

    #[test]
    fn a_card_is_routed_through_every_card_step_with_a_router() {
        let (g, steps) = (
            two_card_steps(),
            [StepId::from("build"), StepId::from("ship")],
        );
        assert!(checks_owners(&g, &steps[1]));
        assert!(!checks_owners(&graph(true), &steps[1]));
        // Only `web` reaches an owner at both steps; each step's route for it is listed.
        let all = available_routes(&g, &steps, Some("fld_web"));
        assert_eq!(ids(&all), ["web>web_dev", "web>writer"]);
        assert_eq!(
            describe_routes(&all),
            "`web` → web dev (step `build`), `web` → writer (step `ship`)"
        );
        assert_eq!(
            ids(draft_owner(&["web".to_owned()], None, &all)),
            ["web>web_dev"]
        );
        assert_eq!(draft_owner(&["api".to_owned()], None, &all), None);
        let tags = ["api".to_owned()];
        assert_eq!(
            blocking_step(&g, &steps, &tags, Some("fld_web")),
            Some(&steps[1])
        );
        let web = ["web".to_owned()];
        assert_eq!(blocking_step(&g, &steps, &web, Some("fld_web")), None);
        // A fix card takes a tag that reaches an owner at every step too.
        assert_eq!(
            resolve_fix_card_owner(&g, &steps, Some("fld_web"), &[]),
            None
        );
        let round = [card(Some("web"), "fld_web")];
        let fix = resolve_fix_card_owner(&g, &steps, Some("fld_web"), &round);
        assert_eq!(fix.map(|t| t.node_id), Some(NodeId::from("web_dev")));
    }

    #[test]
    fn round_team_and_fix_owner() {
        let (base, build) = (graph(true), StepId::from("build"));
        let team = compute_round_team(&base, &build, 2, &[card(Some("web"), "fld_web")]);
        let roles: Vec<_> = team
            .members
            .iter()
            .map(|m| (m.node_id.as_str(), m.role))
            .collect();
        assert_eq!(
            roles,
            [
                ("qa", RoundTeamRole::Verifier),
                ("web_dev", RoundTeamRole::Owner)
            ]
        );
        assert_eq!(
            team.off_round_node_ids,
            [NodeId::from("api_dev"), NodeId::from("docs")]
        );
        assert_eq!(team.round, 2);
        // The roster is the whole step, each agent with the agents whose work it checks.
        let roster: Vec<_> = (team.roster.iter())
            .map(|n| {
                (
                    n.node_id.as_str(),
                    n.checks.iter().map(NodeId::as_str).collect(),
                )
            })
            .collect::<Vec<(&str, Vec<&str>)>>();
        let none: Vec<&str> = Vec::new();
        assert_eq!(
            roster,
            [
                ("api_dev", none.clone()),
                ("docs", none.clone()),
                ("qa", vec!["api_dev", "web_dev"]),
                ("web_dev", none),
            ]
        );
        // A verifier works only on the cards whose owner it checks; each member lists its cards.
        let cards = [
            card_with_id("crd_web", Some("web"), "fld_web"),
            card_with_id("crd_docs", Some("ops"), "fld_web"),
        ];
        let team = compute_round_team(&base, &build, 2, &cards);
        let work: Vec<_> = (team.members.iter())
            .map(|m| {
                (
                    m.node_id.as_str(),
                    m.card_ids.iter().map(CardId::as_str).collect(),
                )
            })
            .collect::<Vec<(&str, Vec<&str>)>>();
        assert_eq!(
            work,
            [
                ("docs", vec!["crd_docs"]),
                ("qa", vec!["crd_web"]),
                ("web_dev", vec!["crd_web"]),
            ]
        );
        assert_eq!(team.off_round_node_ids, [NodeId::from("api_dev")]);
        // A later dispatch of the round, once crd_docs finished, keeps docs and its card; a
        // stored team of another round is replaced.
        let later = compute_round_team(&base, &build, 2, &cards[..1]);
        assert_eq!(
            later.off_round_node_ids,
            [NodeId::from("api_dev"), NodeId::from("docs")]
        );
        let kept = merge_round_team(Some(&team), later.clone());
        assert_eq!(kept, team);
        let other = RoundTeamSummary {
            round: 1,
            ..team.clone()
        };
        assert_eq!(merge_round_team(Some(&other), later.clone()), later);
        let impl_step = StepId::from("impl");
        let team = compute_round_team(&factory(true), &impl_step, 1, &[card(None, "fld")]);
        let roles: Vec<_> = (team.members.iter())
            .map(|m| (m.node_id.as_str(), m.role))
            .collect();
        let (owner, verifier) = (RoundTeamRole::Owner, RoundTeamRole::Verifier);
        assert_eq!(
            roles,
            [("backend", owner), ("frontend", owner), ("qa", verifier)]
        );

        // A chain inside a routerless step: every agent after the owner verifies.
        let nodes = ["own", "a", "b", "idle"]
            .map(|id| agent(id, "chain"))
            .to_vec();
        let edges = vec![
            edge("start", "out", "own"),
            edge("own", "workspace", "a"),
            edge("a", "result", "b"),
        ];
        let chain = StepId::from("chain");
        let team = compute_round_team(&flow(nodes, edges), &chain, 1, &[card(None, "fld")]);
        let roles: Vec<_> = (team.members.iter())
            .map(|m| (m.node_id.as_str(), m.role))
            .collect();
        assert_eq!(roles, [("a", verifier), ("b", verifier), ("own", owner)]);
        assert_eq!(team.off_round_node_ids, [NodeId::from("idle")]);

        let strict = graph(false);
        // With no card of its folder in the round, a fix card goes to the any-tag route.
        let fix = resolve_fix_card_owner(&base, std::slice::from_ref(&build), Some("fld_db"), &[]);
        assert_eq!(fix.map(|t| t.node_id), Some(NodeId::from("docs")));
        let round = [
            card(Some("web"), "fld_web"),
            card(Some("web"), "fld_web"),
            card(Some("api"), "fld_api"),
        ];
        // (folder, round cards, fix card owner)
        let cases: [FixCase<'_>; 3] = [
            ("fld_web", &round, Some("web_dev")), // round majority
            ("fld_api", &[], None),               // no fallback owner
            ("fld_db", &round, None),
        ];
        for (folder, cards, want) in cases {
            let steps = std::slice::from_ref(&build);
            let got = resolve_fix_card_owner(&strict, steps, Some(folder), cards);
            assert_eq!(got.as_ref().map(|t| t.node_id.as_str()), want, "{folder}");
        }
    }

    /// The sources of the edges into `node` of `g`, sorted.
    fn feeds<'a>(g: &'a FlowGraph, node: &str) -> Vec<&'a str> {
        let mut from: Vec<&str> = (g.edges.iter())
            .filter(|e| e.target_node.as_str() == node)
            .map(|e| e.source_node.as_str())
            .collect();
        from.sort_unstable();
        from
    }

    #[test]
    fn a_card_runs_with_its_own_owners_and_their_checkers_only() {
        let build = StepId::from("build");
        let node_ids = |g: &FlowGraph| -> Vec<String> {
            let mut ids: Vec<String> = g.nodes.iter().map(|n| n.id.to_string()).collect();
            ids.sort_unstable();
            ids
        };
        let skip = "card_skip__build__Any";
        let skip_kind = |g: &FlowGraph| {
            (g.nodes.iter())
                .find(|n| n.id.as_str() == skip)
                .map(|n| n.kind.clone())
        };
        // `qa` checks `web_dev`, `api_dev` and `docs`: for a card of one it gets that owner's
        // work and `Skip` from each other owner, never the router's input. The router is
        // passed over: the owner gets the router's own input (`pm`'s work), unchanged.
        let mut both = graph(true);
        both.edges.push(edge("docs", "result", "qa"));
        // (card, nodes left, into qa, the card's owner)
        let cases = [
            (
                card(Some("web"), "fld_web"),
                ["pm", "qa", "web_dev", "writer", "editor", skip],
                [skip, skip, "web_dev"],
                "web_dev",
            ),
            (
                card(Some("ops"), "fld_web"),
                ["docs", "pm", "qa", "writer", "editor", skip],
                [skip, skip, "docs"],
                "docs",
            ),
        ];
        for (card, left, into_qa, owner) in cases {
            let run = card_run_graph(&both, &build, &card);
            let mut want: Vec<String> = left.iter().map(|id| (*id).to_owned()).collect();
            want.sort_unstable();
            assert_eq!(node_ids(&run), want, "{owner}");
            assert_eq!(feeds(&run, "qa"), into_qa);
            assert_eq!(feeds(&run, owner), ["pm"]);
            let value = FlowValue::Skip;
            assert_eq!(skip_kind(&run), Some(NodeKind::Input { value }));
        }
        // A node that is no agent (`lint`) on a route the card does not take, or fed only by an
        // agent off the card's team, gets `Skip` alone (so it is skipped, never run with
        // nothing); on a route the card takes it gets the router's input. A router of another
        // step that leads into the step is passed over the same way.
        let mut lint = graph(true);
        let code_kind = || NodeKind::Code {
            language: flow_contracts::CodeLanguage::Shell,
            script: "echo lint".to_owned(),
            output_kind: flow_contracts::OutputKind::Text,
            writes_code: false,
            timeout_secs: 5,
            env_names: Vec::new(),
            reviewed: true,
            data_fields: None,
            program: None,
        };
        lint.nodes.push(node("lint", "build", code_kind()));
        lint.edges.push(edge("rt", "r_lint", "lint"));
        if let Some(NodeKind::Router { routes, .. }) = lint
            .nodes
            .iter_mut()
            .find(|n| n.id.as_str() == "rt")
            .map(|n| &mut n.kind)
        {
            routes.insert(
                0,
                RouterBranchRule {
                    id: "r_lint".to_owned(),
                    label: None,
                    when: Some("tag == 'lint'".to_owned()),
                    is_default: false,
                    target_port: None,
                },
            );
        }
        let mut outside = graph(true);
        if let Some(meta) = (outside.nodes.iter_mut())
            .find(|n| n.id.as_str() == "rt")
            .and_then(|n| n.ui_meta.as_mut())
        {
            meta.turn_id = Some(StepId::from("plan"));
        }
        for flow in [&lint, &outside] {
            let run = card_run_graph(flow, &build, &card(Some("web"), "fld_web"));
            assert!(run.nodes.iter().all(|n| n.id.as_str() != "rt"));
            assert_eq!(feeds(&run, "web_dev"), ["pm"]);
            if run.nodes.iter().any(|n| n.id.as_str() == "lint") {
                assert_eq!(feeds(&run, "lint"), [skip]);
            }
        }
        let run = card_run_graph(&lint, &build, &card(Some("lint"), "fld_web"));
        assert_eq!(feeds(&run, "lint"), ["pm"]);
        let mut checked = graph(true);
        checked.nodes.push(node("lint", "build", code_kind()));
        checked.edges.push(edge("web_dev", "result", "lint"));
        let run = card_run_graph(&checked, &build, &card(Some("ops"), "fld_web"));
        assert_eq!(feeds(&run, "lint"), [skip]);
        // A `Skip` hand-off into a typed port comes from an input of that type, so the slice
        // still type-checks (`workspace` into `qa`), and a condition on the edge into a passed
        // router stays on the edges that replace it.
        let mut typed = graph(true);
        for n in typed.nodes.iter_mut().filter(|n| n.id.as_str() == "qa") {
            n.inputs = vec![flow_contracts::PortSpec {
                id: PortId::from("in"),
                label: "Work".to_owned(),
                data_type: PortDataType::Workspace,
                required: false,
                is_loop_feedback: false,
            }];
        }
        for e in typed
            .edges
            .iter_mut()
            .filter(|e| e.target_node.as_str() == "rt")
        {
            e.when = Some("ready == true".to_owned());
        }
        let run = card_run_graph(&typed, &build, &card(Some("web"), "fld_web"));
        let into_qa: Vec<_> = (run.edges.iter())
            .filter(|e| e.target_node.as_str() == "qa" && e.source_node.as_str() != "web_dev")
            .collect();
        assert!(!into_qa.is_empty());
        for e in into_qa {
            let source = run.nodes.iter().find(|n| n.id == e.source_node);
            let out = source.and_then(|n| n.outputs.iter().find(|p| p.id == e.source_port));
            assert_eq!(out.map(|p| p.data_type), Some(PortDataType::Workspace));
        }
        let into_owner = run
            .edges
            .iter()
            .find(|e| e.target_node.as_str() == "web_dev");
        assert_eq!(
            into_owner.and_then(|e| e.when.as_deref()),
            Some("ready == true")
        );
        // A step with no entry router and every agent on the card's team runs as it is.
        let factory = factory(true);
        let run = card_run_graph(&factory, &StepId::from("impl"), &card(None, "fld"));
        assert_eq!(run, factory);
    }
}

//! Pure owner routing: where a card goes along the flow's router edges for its owner tag and
//! folder, who works in a round, and who owns a fix card. A router condition reads a card as
//! the router executor reads an output (`tag` is the card's owner tag, `card.folder_id` its
//! folder), through the whitelisted condition evaluator. No I/O; results go by node id. When
//! no owner is found the result is empty and the caller decides.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    EdgeInteraction, EdgeKind, FlowEdge, FlowGraph, FlowNode, FlowValue, NodeId, NodeKind, PortId,
    RoundTeamMember, RoundTeamRole, RoundTeamSummary, RouteTarget, SessionCard, StepId, ports,
};
use serde_json::{Value, json};

use crate::conditions::parse_condition;
use crate::executors::router::{port_for_rule, taken_routes};
use crate::expr::{Expr, ExprRoot, build_eval_context, eval_expr};

fn is_step_agent(node: &FlowNode, step_id: &StepId) -> bool {
    matches!(node.kind, NodeKind::Agent { .. } | NodeKind::Harness { .. })
        && node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(step_id)
}

fn step_agents<'a>(graph: &'a FlowGraph, step_id: &StepId) -> BTreeMap<&'a NodeId, &'a FlowNode> {
    (graph.nodes.iter())
        .filter(|n| is_step_agent(n, step_id))
        .map(|n| (&n.id, n))
        .collect()
}

/// An edge that hands work on; talk lines and round links do not.
fn hands_on(edge: &FlowEdge) -> bool {
    edge.kind == EdgeKind::Forward
        && matches!(
            edge.interaction,
            None | Some(EdgeInteraction::OutputHandoff)
        )
}

/// The agent nodes of `step_id` a card with owner `tag` in `folder` goes to.
///
/// When router edges lead into the step, the card takes the routes its router would take for
/// it: each route whose condition holds, each route with no condition and, when no condition
/// held, the default routes. A condition that does not parse never holds (a flow with one is
/// refused when written). A step no router edge leads into takes any tag at its entry agents:
/// those no agent of the step hands work to.
#[must_use]
pub fn route_of(
    graph: &FlowGraph,
    step_id: &StepId,
    tag: &str,
    folder: Option<&str>,
) -> Vec<RouteTarget> {
    let agents = step_agents(graph, step_id);
    let mut reached = BTreeSet::new();
    let mut routed = false;
    for router in &graph.nodes {
        let NodeKind::Router {
            route_field,
            routes,
        } = &router.kind
        else {
            continue;
        };
        let into_step: Vec<&FlowEdge> = (graph.edges.iter())
            .filter(|e| e.source_node == router.id && hands_on(e))
            .filter(|e| agents.contains_key(&e.target_node))
            .collect();
        if into_step.is_empty() {
            continue;
        }
        routed = true;
        let card = FlowValue::Json(json!({ "tag": tag, "folder_id": folder }));
        let ctx = build_eval_context(&card, None, route_field.as_deref(), 0, Some(&router.id));
        let Ok(taken) = taken_routes(routes, |_, raw| {
            Ok::<_, std::convert::Infallible>(
                parse_condition(raw).is_ok_and(|e| eval_expr(&e, &ctx)),
            )
        });
        let ports: BTreeSet<PortId> = if routes.is_empty() {
            BTreeSet::from([PortId::from(ports::ROUTER_OUT)])
        } else {
            (routes.iter().zip(taken))
                .filter(|(_, take)| *take)
                .map(|(rule, _)| port_for_rule(rule))
                .collect()
        };
        reached.extend(
            (into_step.iter())
                .filter(|e| ports.contains(&e.source_port))
                .map(|e| &e.target_node),
        );
    }
    if !routed {
        let fed: BTreeSet<&NodeId> = (graph.edges.iter())
            .filter(|e| hands_on(e) && e.source_node != e.target_node)
            .filter(|e| agents.contains_key(&e.source_node))
            .map(|e| &e.target_node)
            .collect();
        reached.extend(agents.keys().copied().filter(|id| !fed.contains(id)));
    }
    (agents.iter())
        .filter(|(id, _)| reached.contains(*id))
        .map(|(_, node)| RouteTarget {
            tag: tag.to_owned(),
            node_id: node.id.clone(),
            agent_name: node.label.clone(),
            step_id: Some(step_id.clone()),
        })
        .collect()
}

/// Every route a card in `folder` can take into `step_id`, by tag then node id: for the empty
/// tag (no owner tag, or a tag no condition names: "any tag") and for each tag a router
/// condition compares `tag` with.
#[must_use]
pub fn available_routes(
    graph: &FlowGraph,
    step_id: &StepId,
    folder: Option<&str>,
) -> Vec<RouteTarget> {
    let mut tags = BTreeSet::from([String::new()]);
    for node in &graph.nodes {
        if let NodeKind::Router { routes, .. } = &node.kind {
            for when in routes.iter().filter_map(|r| r.when.as_deref()) {
                if let Ok(expr) = parse_condition(when) {
                    tag_literals(&expr, &mut tags);
                }
            }
        }
    }
    (tags.iter())
        .flat_map(|tag| route_of(graph, step_id, tag, folder))
        .collect()
}

fn tag_literals(expr: &Expr, out: &mut BTreeSet<String>) {
    let is_tag =
        |e: &Expr| matches!(e, Expr::Path { root: ExprRoot::Tag, fields } if fields.is_empty());
    match expr {
        Expr::Literal(_) | Expr::Path { .. } => {}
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
/// "any tag", that a route of the named owner (any owner when none is named) takes.
#[must_use]
pub fn draft_owner<'a>(
    tags: &[String],
    assigned: Option<&str>,
    routes: &'a [RouteTarget],
) -> Option<&'a RouteTarget> {
    (tags.iter().map(String::as_str).chain([""])).find_map(|tag| {
        (routes.iter()).find(|r| r.tag == tag && assigned.is_none_or(|name| r.agent_name == name))
    })
}

/// `routes` as an agent reads them: "`web` → Web Dev, any tag → Docs".
#[must_use]
pub fn describe_routes(routes: &[RouteTarget]) -> String {
    if routes.is_empty() {
        return "none".to_owned();
    }
    (routes.iter())
        .map(|r| match r.tag.as_str() {
            "" => format!("any tag → {}", r.agent_name),
            tag => format!("`{tag}` → {}", r.agent_name),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Who works in `round` of `step_id`: the owners the `selected` cards route to, the agents of
/// the step they hand work on to (verifiers), and the step's other agents (off-round).
#[must_use]
pub fn compute_round_team(
    graph: &FlowGraph,
    step_id: &StepId,
    round: u32,
    selected: &[SessionCard],
) -> RoundTeamSummary {
    let agents = step_agents(graph, step_id);
    let owners: BTreeSet<NodeId> = (selected.iter())
        .flat_map(|c| {
            let tag = c.owner_tag.as_deref().unwrap_or("");
            route_of(graph, step_id, tag, c.folder_id.as_deref())
        })
        .map(|t| t.node_id)
        .collect();
    let (mut downstream, mut queue) = (BTreeSet::new(), owners.iter().collect::<Vec<_>>());
    while let Some(from) = queue.pop() {
        for edge in graph
            .edges
            .iter()
            .filter(|e| &e.source_node == from && hands_on(e))
        {
            if agents.contains_key(&edge.target_node) && downstream.insert(&edge.target_node) {
                queue.push(&edge.target_node);
            }
        }
    }
    let (mut members, mut off_round_node_ids) = (Vec::new(), Vec::new());
    for (id, node) in agents {
        let role = if owners.contains(id) {
            RoundTeamRole::Owner
        } else if downstream.contains(id) {
            RoundTeamRole::Verifier
        } else {
            off_round_node_ids.push(id.clone());
            continue;
        };
        members.push(RoundTeamMember {
            node_id: id.clone(),
            agent_name: node.label.clone(),
            role,
            step_id: Some(step_id.clone()),
        });
    }
    RoundTeamSummary {
        round,
        members,
        off_round_node_ids,
    }
}

/// The owner of a fix card in `folder`: the first route of the first finding tag that routes,
/// else of the owner tag most of the round's cards in that folder carry (ties: the first
/// tag). `None`: no owner was found.
#[must_use]
pub fn resolve_fix_card_owner(
    graph: &FlowGraph,
    step_id: &StepId,
    folder: Option<&str>,
    finding_tags: &[String],
    round_cards: &[SessionCard],
) -> Option<RouteTarget> {
    let first = |tag: &str| route_of(graph, step_id, tag, folder).into_iter().next();
    if let Some(owner) = (finding_tags.iter())
        .filter(|t| !t.trim().is_empty())
        .find_map(|t| first(t))
    {
        return Some(owner);
    }
    let mut counts = BTreeMap::<&str, usize>::new();
    for card in round_cards
        .iter()
        .filter(|c| c.folder_id.as_deref() == folder)
    {
        *counts
            .entry(card.owner_tag.as_deref().unwrap_or(""))
            .or_default() += 1;
    }
    let majority = (counts.into_iter()).max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))?;
    first(majority.0)
}

/// The key under which follow-up cards count as one: same folder, same owner and the same
/// title up to case and spacing.
#[must_use]
pub fn follow_up_key(folder: Option<&str>, owner: &NodeId, title: &str) -> String {
    let title = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    format!("{}\u{1f}{owner}\u{1f}{title}", folder.unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use flow_contracts::{FlowId, FlowNodeUiMeta, NodePosition, RouterBranchRule};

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
    /// default route sends every other card to `docs`. Step `ship` has no router.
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
            edge("pm", "result", "rt"),
            edge("rt", "r_web", "web_dev"),
            edge("rt", "r_api", "api_dev"),
            edge("rt", "rest", "docs"),
            edge("web_dev", "workspace", "qa"),
            edge("api_dev", "workspace", "qa"),
            edge("writer", "result", "editor"),
            talk,
        ];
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

    type RouteCase<'a> = (bool, &'a str, &'a str, Option<&'a str>, &'a [&'a str]);
    type FixCase<'a> = (&'a [&'a str], &'a str, &'a [SessionCard], Option<&'a str>);

    fn ids<'a>(targets: impl IntoIterator<Item = &'a RouteTarget>) -> Vec<String> {
        targets
            .into_iter()
            .map(|t| format!("{}>{}", t.tag, t.node_id))
            .collect()
    }

    fn card(tag: Option<&str>, folder: &str) -> SessionCard {
        let json = json!({"id":"crd_1","session_id":"ses_1","code":"C-1","title":"T","brief":"",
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
            (false, "build", "web", Some("fld_web"), &["web>web_dev"]),
            (false, "build", "web", Some("fld_api"), &[]), // GAP-OWNER: folder mismatch
            (false, "build", "db", Some("fld_db"), &["db>api_dev"]),
            (false, "build", "ops", Some("fld_web"), &[]),
            (true, "build", "web", Some("fld_api"), &["web>docs"]), // default route
            (true, "build", "web", Some("fld_web"), &["web>web_dev"]),
            (false, "ship", "anything", None, &["anything>writer"]), // no router: entry agent
            (false, "plan", "", None, &[">pm"]),
        ];
        for (fallback, step, tag, folder, want) in cases {
            let got = route_of(&graph(fallback), &StepId::from(step), tag, folder);
            assert_eq!(ids(&got), want, "{step} {tag} {folder:?}");
        }
        let all = available_routes(&graph(true), &StepId::from("build"), Some("fld_api"));
        assert_eq!(
            ids(&all),
            [">docs", "api>api_dev", "db>api_dev", "web>docs"]
        );
        assert_eq!(
            describe_routes(&all[..2]),
            "any tag → docs, `api` → api dev"
        );
        let owner = draft_owner(&["x".to_owned(), "api".to_owned()], Some("api dev"), &all);
        assert_eq!(ids(owner), ["api>api_dev"]);
        assert_eq!(draft_owner(&[], Some("qa"), &all), None);
    }

    #[test]
    fn round_team_fix_owner_and_follow_up_key() {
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

        let strict = graph(false);
        let round = [
            card(Some("web"), "fld_web"),
            card(Some("web"), "fld_web"),
            card(Some("api"), "fld_api"),
        ];
        // (finding tags, folder, round cards, fix card owner)
        let cases: [FixCase<'_>; 4] = [
            (&["api"], "fld_api", &[], Some("api_dev")),
            (&["nope", " "], "fld_web", &round, Some("web_dev")), // round majority
            (&["nope"], "fld_api", &[], None),                    // no fallback owner
            (&[], "fld_db", &round, None),
        ];
        for (tags, folder, cards, want) in cases {
            let tags: Vec<String> = tags.iter().map(|t| (*t).to_owned()).collect();
            let got = resolve_fix_card_owner(&strict, &build, Some(folder), &tags, cards);
            assert_eq!(
                got.as_ref().map(|t| t.node_id.as_str()),
                want,
                "{tags:?} {folder}"
            );
        }

        let dev = NodeId::from("web_dev");
        let key = follow_up_key(Some("fld_web"), &dev, "Fix  the Login ");
        assert_eq!(key, follow_up_key(Some("fld_web"), &dev, "fix the login"));
        assert_ne!(key, follow_up_key(Some("fld_api"), &dev, "fix the login"));
        assert_ne!(
            key,
            follow_up_key(Some("fld_web"), &NodeId::from("qa"), "fix the login")
        );
    }
}

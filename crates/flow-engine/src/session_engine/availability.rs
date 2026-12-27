//! What a start can run on this computer (STUDIO-01B): the asset workers it turns off because
//! every way of theirs is blocked here, and whether the routes the values it was given take
//! still reach a node that is on. Pure: the caller passes the CLIs and the Library tools in.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentOverride, AgentRuntimeConfig, AssetWay, AutoDisabledNode, FlowEdge, FlowGraph, FlowNode,
    FolderPreflightStatus, GIVEN_ROOT, HarnessCapabilities, HarnessId, LibraryItemId, NodeId,
    NodeKind, OverrideLayer, PortId, SessionPreflightCheck, StartNodeDisableReason, StepId,
};
use serde_json::{Map, Value, json};

use super::{
    launch::check,
    routing::{hands_on, is_step_agent},
};
use crate::{
    asset_worker::asset_way_blockers,
    conditions::parse_condition,
    executors::router::port_for_rule,
    expr::{Expr, ExprRoot, eval_expr},
    flow_validation::ValidationContext,
    overrides::resolve_agent_settings,
};

/// The asset workers of `graph` a start turns off because every way of theirs is blocked here
/// ([`asset_way_blockers`]): their CLI cannot make pictures (`asset_generation`), none of the
/// Library tools they may use is in `available_library_tools` (on, set up and found on this
/// computer), or their CLI is not in `installed` (the CLIs detection found here; `None` while
/// detection has not run, and then no CLI counts as missing), which blocks every way. A node
/// already off, or whose CLI is not known, is left to the other checks. The sentences name no
/// flow and no agent.
#[must_use]
pub fn evaluate_start_node_availability(
    graph: &FlowGraph,
    validation: &ValidationContext<'_>,
    available_library_tools: &BTreeSet<LibraryItemId>,
    installed: Option<&BTreeSet<HarnessId>>,
) -> Vec<AutoDisabledNode> {
    use StartNodeDisableReason::{CliNotInstalled, NoLibraryTool, NoPictureMaker};
    let on = (graph.nodes.iter()).filter(|n| !validation.disabled_nodes.contains(&n.id));
    on.filter_map(|node| {
        let NodeKind::Agent {
            agent_id: Some(id),
            overrides,
            ..
        } = &node.kind
        else {
            return None;
        };
        let profile = validation.agents.get(id)?;
        let AgentRuntimeConfig::CliHarness {
            asset_worker: Some(worker),
            ..
        } = &profile.runtime
        else {
            return None;
        };
        let meta = node.ui_meta.as_ref();
        let patch = meta.and_then(|m| m.override_patch.as_ref());
        let layers: Vec<(OverrideLayer, &AgentOverride)> = (overrides.iter().chain(patch))
            .map(|o| (OverrideLayer::FlowNode, o))
            .collect();
        let harnesses = validation.harnesses;
        let settings =
            resolve_agent_settings(profile, &layers, harnesses, validation.installed_harnesses);
        let cli = harnesses.get(&settings.provider)?;
        let missing = installed.is_some_and(|set| !set.contains(&settings.provider));
        // A CLI that makes pictures but is not here makes none.
        let absent = cli.capabilities.asset_generation && missing;
        let capabilities = HarnessCapabilities {
            asset_generation: cli.capabilities.asset_generation && !absent,
            ..cli.capabilities
        };
        let tools_on: Vec<LibraryItemId> = (settings.library_item_ids.into_iter())
            .filter(|t| available_library_tools.contains(t))
            .collect();
        let blockers = asset_way_blockers(worker, &capabilities, &tools_on);
        // Each way with what blocks it here; a way of a CLI that is not here is blocked too.
        let mut blocked: Vec<(StartNodeDisableReason, String)> = Vec::new();
        for way in worker.ways.iter() {
            let found = blockers.iter().find(|b| b.way == way);
            let named = cli.display_name.as_str();
            blocked.push(match (way, found) {
                (AssetWay::Picture, Some(_)) if absent => (
                    NoPictureMaker,
                    format!("{named}, the CLI that makes its pictures, is not installed here."),
                ),
                (AssetWay::Picture, Some(b)) => (NoPictureMaker, b.reason.clone()),
                (AssetWay::Tool, Some(b)) => (NoLibraryTool, b.reason.clone()),
                (
                    AssetWay::Template
                    | AssetWay::Code
                    | AssetWay::Picture
                    | AssetWay::Tool
                    | AssetWay::ByHand,
                    Some(_) | None,
                ) if missing => (
                    CliNotInstalled,
                    format!("{named}, the CLI it works with, is not installed here."),
                ),
                (
                    AssetWay::Template
                    | AssetWay::Code
                    | AssetWay::Picture
                    | AssetWay::Tool
                    | AssetWay::ByHand,
                    Some(_) | None,
                ) => return None,
            });
        }
        if blocked.is_empty() {
            return None;
        }
        let mut reasons: Vec<StartNodeDisableReason> = blocked.iter().map(|(r, _)| *r).collect();
        reasons.sort_unstable();
        reasons.dedup();
        let mut said: Vec<&str> = Vec::new();
        for (_, sentence) in &blocked {
            if !said.contains(&sentence.as_str()) {
                said.push(sentence);
            }
        }
        let install = format!(
            "Install {}, or choose another CLI for it.",
            cli.display_name
        );
        let fixes: Vec<String> = (reasons.iter())
            .filter_map(|r| match r {
                // One sentence says to install the CLI when another way needs it too.
                NoPictureMaker if absent && reasons.contains(&CliNotInstalled) => None,
                NoPictureMaker if absent => Some(format!(
                    "Install {}, or choose another CLI that can make pictures for it.",
                    cli.display_name
                )),
                NoPictureMaker => Some("Choose a CLI that can make pictures for it.".to_owned()),
                NoLibraryTool => {
                    Some("Turn on a Library tool it may use and set it up here.".to_owned())
                }
                CliNotInstalled => Some(install.clone()),
            })
            .collect();
        Some(AutoDisabledNode {
            node_id: node.id.clone(),
            step_id: meta.and_then(|m| m.turn_id.clone()),
            reasons,
            summary: format!("{} The session runs without it.", said.join(" ")),
            remediation: Some(fixes.join(" ")),
        })
    })
    .collect()
}

/// What the values a start was `given` route to, step by step. A router's routes and the
/// conditions on a node's edges are read as a run reads them (those whose condition holds,
/// those with none that are no default, the defaults when no condition held), against `given`
/// alone: a condition that reads anything else is known only at run time, so every branch of
/// that node may be taken. Work goes on through a node that is off, as the run graph passes it
/// over. In a step that is not skipped, when the nodes the routes reach are all off (`off` or
/// `auto_off`) and one of them was turned off by the start or the step has a node that is on,
/// the start fails (`routed_only_disabled`); otherwise each node the start turned off that the
/// routes reach warns (`node_auto_disabled:<id>`).
#[must_use]
pub fn evaluate_given_reachability(
    graph: &FlowGraph,
    given: &BTreeMap<String, String>,
    off: &BTreeSet<NodeId>,
    auto_off: &[AutoDisabledNode],
    skipped_step_ids: &[StepId],
) -> Vec<SessionPreflightCheck> {
    let ctx = Value::Object(Map::from_iter([(GIVEN_ROOT.to_owned(), json!(given))]));
    let reached = reached_nodes(graph, &ctx);
    let is_off = |id: &NodeId| off.contains(id) || auto_off.iter().any(|a| &a.node_id == id);
    let steps = graph.ui_meta.iter().flat_map(|m| &m.turns);
    let mut checks = Vec::new();
    for step in steps.filter(|s| !skipped_step_ids.contains(&s.id)) {
        let members: Vec<&NodeId> = (graph.nodes.iter())
            .filter(|n| is_step_agent(n, &step.id))
            .map(|n| &n.id)
            .collect();
        let routed: Vec<&NodeId> = (members.iter().copied())
            .filter(|id| reached.contains(id))
            .collect();
        let auto: Vec<&AutoDisabledNode> = (auto_off.iter())
            .filter(|a| routed.contains(&&a.node_id))
            .collect();
        let all_off = !routed.is_empty() && routed.iter().all(|id| is_off(id));
        if all_off && (!auto.is_empty() || members.iter().any(|id| !is_off(id))) {
            let summary = format!(
                "With the values given, none of the agents step '{}' would use can run: each is turned off or cannot run on this computer.",
                step.title.trim()
            );
            let fix = Some("Give other values, or turn those agents on or install what they need.");
            let (status, step_id) = (FolderPreflightStatus::Fail, Some(step.id.clone()));
            checks.push(check(
                "routed_only_disabled",
                status,
                summary,
                None,
                step_id,
                fix,
            ));
            continue;
        }
        checks.extend(auto.into_iter().map(|a| {
            check(
                "node_auto_disabled",
                FolderPreflightStatus::Warn,
                a.summary.clone(),
                Some(a.node_id.clone()),
                a.step_id.clone(),
                a.remediation.as_deref(),
            )
        }));
    }
    checks
}

/// The nodes work may reach in a run given `ctx`: from each node no work is handed to, along
/// the branches each node may take ([`may_take`]).
fn reached_nodes<'a>(graph: &'a FlowGraph, ctx: &Value) -> BTreeSet<&'a NodeId> {
    let fed: BTreeSet<&NodeId> = (graph.edges.iter())
        .filter(|e| hands_on(e))
        .map(|e| &e.target_node)
        .collect();
    let mut todo: Vec<&FlowNode> = (graph.nodes.iter())
        .filter(|n| !fed.contains(&n.id))
        .collect();
    let mut seen: BTreeSet<&NodeId> = todo.iter().map(|n| &n.id).collect();
    while let Some(node) = todo.pop() {
        let ports = router_ports(node, ctx);
        let out: Vec<&FlowEdge> = (graph.edges.iter())
            .filter(|e| e.source_node == node.id && hands_on(e))
            .filter(|e| ports.as_ref().is_none_or(|p| p.contains(&e.source_port)))
            .collect();
        let branches: Vec<(Option<&str>, bool)> = (out.iter())
            .map(|e| (e.when.as_deref(), e.is_default == Some(true)))
            .collect();
        for (edge, _) in out.iter().zip(may_take(&branches, ctx)).filter(|(_, t)| *t) {
            if seen.insert(&edge.target_node) {
                todo.extend(graph.nodes.iter().find(|n| n.id == edge.target_node));
            }
        }
    }
    seen
}

/// The ports a router may take given `ctx`; `None` when `node` is no router with routes.
fn router_ports(node: &FlowNode, ctx: &Value) -> Option<BTreeSet<PortId>> {
    let NodeKind::Router { routes, .. } = &node.kind else {
        return None;
    };
    let branches: Vec<(Option<&str>, bool)> = (routes.iter())
        .map(|r| (r.when.as_deref(), r.is_default))
        .collect();
    let taken = routes.iter().zip(may_take(&branches, ctx));
    (!routes.is_empty()).then(|| {
        taken
            .filter(|(_, t)| *t)
            .map(|(r, _)| port_for_rule(r))
            .collect()
    })
}

/// Which of `branches` (a condition, whether it is a default) a run may take given `ctx`: each
/// whose condition holds, each with none that is no default, and the defaults when no condition
/// held. A condition that reads more than `given` may go either way, so then every branch may.
fn may_take(branches: &[(Option<&str>, bool)], ctx: &Value) -> Vec<bool> {
    let held: Option<Vec<Option<bool>>> = (branches.iter())
        .map(
            |(when, _)| match when.map(str::trim).filter(|w| !w.is_empty()) {
                Some(raw) => decide(raw, ctx).map(Some),
                None => Some(None),
            },
        )
        .collect();
    let Some(held) = held else {
        return vec![true; branches.len()];
    };
    let any_held = held.contains(&Some(true));
    (branches.iter().zip(held))
        .map(|((_, default), held)| match held {
            Some(holds) => holds || (*default && !any_held),
            None => !*default || !any_held,
        })
        .collect()
}

/// What a condition says given `ctx`; `None` when it reads more than `given`. A condition that
/// does not parse never holds.
fn decide(raw: &str, ctx: &Value) -> Option<bool> {
    let Ok(expr) = parse_condition(raw) else {
        return Some(false);
    };
    reads_only_given(&expr).then(|| eval_expr(&expr, ctx))
}

fn reads_only_given(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(_) => true,
        Expr::Path { root, .. } => *root == ExprRoot::Given,
        Expr::Name(_) => false,
        Expr::List(items) => items.iter().all(reads_only_given),
        Expr::Not(inner) => reads_only_given(inner),
        Expr::Binary { left, right, .. } => reads_only_given(left) && reads_only_given(right),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use flow_contracts::{
        AgentProfile, FlowConfigFile, FlowEngineBackend, HarnessDescriptor, HarnessId,
        LocalServerProbe,
    };
    use serde_json::Value;

    use super::*;
    use crate::{
        default_flow_engine,
        session_engine::launch::{PreflightFacts, evaluate_start_preflight},
    };

    /// An agent on CLI `harness`; an asset worker of `ways` when there are any.
    fn profile(id: &str, harness: &str, ways: &[&str], tools: &[&str]) -> AgentProfile {
        let mut runtime = json!({"runtime_kind": "cli_harness", "provider": harness, "model": "m",
            "effort": null, "system_prompt": "", "main_prompt": "Go", "tools": {"read": true,
            "edit": true, "shell": false, "web": false, "library_item_ids": tools}});
        if !ways.is_empty() {
            runtime["asset_worker"] = json!({"ways": ways, "output_path": "assets/out"});
        }
        serde_json::from_value(
            json!({"id": id, "project_id": null, "name": id, "role": "worker",
            "avatar_cas_hash": null, "runtime": runtime, "output_contract": {"kind": "any"},
            "budgets": {"timeout_secs": 300, "max_turns": null, "max_consults": null},
            "created_at_utc_ms": 0, "updated_at_utc_ms": 0}),
        )
        .unwrap()
    }

    fn harness(id: &str, pictures: bool) -> HarnessDescriptor {
        serde_json::from_value(
            json!({"harness_id": id, "harness_class": "X", "display_name": id,
            "binary_name": id, "capabilities": {"asset_generation": pictures}, "commands": [],
            "models": [{"id": "m", "label": "m", "efforts": []}]}),
        )
        .unwrap()
    }

    /// Steps `s1` (Make) and `s2` (Review); `extra` is merged into the flow file.
    fn graph(agents: Vec<Value>, extra: &Value) -> FlowGraph {
        let step = |id: &str, i: u32, title: &str| {
            json!({"id": id, "order_index": i,
            "title": title, "description": "", "output_kind": "Any"})
        };
        let mut flow = json!({"schema_version": 1, "flow_id": "flw_t", "name": "T",
            "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [step("s1", 1, "Make"), step("s2", 2, "Review")], "inputs": [],
            "loops": [], "agents": agents, "connections": []});
        for (key, value) in extra.as_object().into_iter().flatten() {
            flow[key] = value.clone();
        }
        let flow: FlowConfigFile = serde_json::from_value(flow).unwrap();
        default_flow_engine()
            .compile_config_to_graph(&flow)
            .unwrap()
    }

    fn agent(node: &str, agent_id: &str, step: &str, extra: &Value) -> Value {
        let mut v = json!({"node_id": node, "label": node, "agent_id": agent_id,
            "turn_id": step, "position": {"x": 0, "y": 0}});
        for (key, value) in extra.as_object().into_iter().flatten() {
            v[key] = value.clone();
        }
        v
    }

    fn by_id<K: Ord + Clone, V: Clone>(items: &[V], key: impl Fn(&V) -> K) -> BTreeMap<K, V> {
        items.iter().map(|v| (key(v), v.clone())).collect()
    }

    #[test]
    fn a_start_turns_off_the_asset_workers_whose_every_way_is_blocked_here() {
        use StartNodeDisableReason::{
            CliNotInstalled as Cli, NoLibraryTool as Lib, NoPictureMaker as Pic,
        };
        let agents = by_id(
            &[
                profile("agt_pic", "h_plain", &["picture"], &[]),
                profile("agt_tool", "h_plain", &["tool"], &["mcp-a"]),
                profile("agt_tool_b", "h_art", &["tool"], &["mcp-b"]),
                profile("agt_both", "h_plain", &["picture", "tool"], &[]),
                profile("agt_mixed", "h_plain", &["template", "picture"], &[]),
                profile("agt_plain", "h_plain", &[], &[]),
            ],
            |p| p.id.clone(),
        );
        let harnesses: BTreeMap<HarnessId, HarnessDescriptor> =
            by_id(&[harness("h_plain", false), harness("h_art", true)], |h| {
                h.harness_id.clone()
            });
        let none = json!({});
        let to_art = json!({"overrides": {"provider": "h_art"}});
        let graph = graph(
            vec![
                agent("pic", "agt_pic", "s1", &none),
                agent("pic_art", "agt_pic", "s1", &to_art),
                agent("pic_off", "agt_pic", "s1", &none),
                agent("tool", "agt_tool", "s1", &none),
                agent("tool_b", "agt_tool_b", "s1", &none),
                agent("both", "agt_both", "s1", &none),
                agent("mixed", "agt_mixed", "s1", &none),
                agent("plain", "agt_plain", "s1", &none),
            ],
            &none,
        );
        let (installed, off) = (BTreeSet::new(), BTreeSet::from([NodeId::from("pic_off")]));
        let ctx = ValidationContext {
            agents: &agents,
            harnesses: &harnesses,
            installed_harnesses: &installed,
            disabled_nodes: &off,
        };
        // (the Library tools ready here, the CLIs found installed, the nodes turned off with
        // their reasons)
        type Off<'a> = &'a [(&'a str, &'a [StartNodeDisableReason])];
        type Row<'a> = (&'a [&'a str], Option<&'a [&'a str]>, Off<'a>);
        let rows: [Row<'_>; 4] = [
            (
                &[],
                None,
                &[
                    ("both", &[Pic, Lib]),
                    ("pic", &[Pic]),
                    ("tool", &[Lib]),
                    ("tool_b", &[Lib]),
                ],
            ),
            (
                &["mcp-a"],
                Some(&["h_plain", "h_art"]),
                &[("both", &[Pic, Lib]), ("pic", &[Pic]), ("tool_b", &[Lib])],
            ),
            (
                &["mcp-a"],
                Some(&["h_plain"]),
                &[
                    ("both", &[Pic, Lib]),
                    ("pic", &[Pic]),
                    ("pic_art", &[Pic]),
                    ("tool_b", &[Lib]),
                ],
            ),
            // A CLI that is not here works no way: a Template or Tool way is off with it.
            (
                &["mcp-a"],
                Some(&["h_art"]),
                &[
                    ("both", &[Pic, Lib]),
                    ("mixed", &[Pic, Cli]),
                    ("pic", &[Pic]),
                    ("tool", &[Cli]),
                    ("tool_b", &[Lib]),
                ],
            ),
        ];
        for (ready, found, want) in rows {
            let ready: BTreeSet<LibraryItemId> =
                ready.iter().map(|t| LibraryItemId::from(*t)).collect();
            let found: Option<BTreeSet<HarnessId>> =
                found.map(|f| f.iter().map(|h| HarnessId::new(*h)).collect());
            let got = evaluate_start_node_availability(&graph, &ctx, &ready, found.as_ref());
            if let Some(art) = got.iter().find(|n| n.node_id.as_str() == "pic_art") {
                assert_eq!(
                    (art.summary.as_str(), art.remediation.as_deref()),
                    (
                        "h_art, the CLI that makes its pictures, is not installed here. The session runs without it.",
                        Some("Install h_art, or choose another CLI that can make pictures for it.")
                    )
                );
            }
            let got_reasons: Vec<(&str, &[StartNodeDisableReason])> = (got.iter())
                .map(|n| (n.node_id.as_str(), n.reasons.as_slice()))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect();
            assert_eq!(got_reasons, want, "{ready:?} {found:?}");
            for node in &got {
                let said = format!(
                    "{} {}",
                    node.summary,
                    node.remediation.as_deref().unwrap_or("")
                );
                assert!(!said.contains("agt_") && !said.contains("flw_"), "{said}");
                assert_eq!(node.step_id, Some(StepId::from("s1")));
            }
            let said_of = |id: &str| {
                (got.iter().find(|n| n.node_id.as_str() == id))
                    .map(|n| (n.summary.clone(), n.remediation.clone()))
            };
            if found
                .as_ref()
                .is_some_and(|f| !f.contains(&HarnessId::new("h_plain")))
            {
                let fix = "Install h_plain, or choose another CLI for it.";
                assert_eq!(
                    (said_of("tool"), said_of("mixed")),
                    (
                        Some((
                            "h_plain, the CLI it works with, is not installed here. The session runs without it.".to_owned(),
                            Some(fix.to_owned())
                        )),
                        Some((
                            "h_plain, the CLI it works with, is not installed here. This CLI cannot make pictures itself. The session runs without it.".to_owned(),
                            Some(format!("Choose a CLI that can make pictures for it. {fix}"))
                        ))
                    )
                );
            }
            let both = got.iter().find(|n| n.node_id.as_str() == "both").unwrap();
            assert_eq!(
                (both.summary.as_str(), both.remediation.as_deref()),
                (
                    "This CLI cannot make pictures itself. No tool from the Library is on. The session runs without it.",
                    Some(
                        "Choose a CLI that can make pictures for it. Turn on a Library tool it may use and set it up here."
                    )
                )
            );
        }
    }

    #[test]
    fn the_values_given_must_route_each_step_to_a_node_that_is_on() {
        let agents = by_id(
            &[
                profile("agt_pic", "h_plain", &["picture"], &[]),
                profile("agt_plain", "h_plain", &[], &[]),
            ],
            |p| p.id.clone(),
        );
        let harnesses = by_id(&[harness("h_plain", false)], |h| h.harness_id.clone());
        let installed = BTreeSet::from([HarnessId::new("h_plain")]);
        let way = |w: &str| format!("given.way == '{w}' or given.way == 'all'");
        let mixed = format!("({}) and output.ready", way("picture"));
        let link = |id: &str, (from, port): (&str, &str), (to, to_port): (&str, &str)| {
            json!({"id": id,
            "from_node": from, "from_port": port, "to_node": to, "to_port": to_port,
            "kind": "Forward", "interaction": "OutputHandoff"})
        };
        let make = |pic_when: &str| {
            let route = |id: &str, when: &str| json!({"id": id, "label": id, "when": when, "is_default": true});
            let none = json!({});
            graph(
                vec![
                    agent("tpl", "agt_plain", "s1", &none),
                    agent("pic", "agt_pic", "s1", &none),
                    agent("rev", "agt_plain", "s2", &none),
                ],
                &json!({
                    "routers": [{"node_id": "rt", "label": "Way", "turn_id": "s1",
                        "routes": [route("tpl", &way("template")), route("pic", pic_when)],
                        "position": {"x": 0, "y": 0}}],
                    "connections": [link("e1", ("start", "out"), ("rt", "in")),
                        link("e2", ("rt", "tpl"), ("tpl", "feedback")),
                        link("e3", ("rt", "pic"), ("pic", "feedback")),
                        link("e4", ("tpl", "text"), ("rev", "prompt")),
                        link("e5", ("pic", "text"), ("rev", "prompt"))],
                }),
            )
        };
        let (fail, warn) = (FolderPreflightStatus::Fail, FolderPreflightStatus::Warn);
        let auto = ("node_auto_disabled:pic", warn);
        let refused = ("routed_only_disabled", fail);
        // (given way, the picture route's condition, turned off by the person, skipped,
        // the checks of the start, can launch)
        type Row<'a> = (
            Option<&'a str>,
            &'a str,
            bool,
            bool,
            Vec<(&'a str, FolderPreflightStatus)>,
            bool,
        );
        let rows: [Row<'_>; 7] = [
            (Some("all"), &way("picture"), false, false, vec![auto], true),
            (
                Some("picture"),
                &way("picture"),
                false,
                false,
                vec![refused],
                false,
            ),
            (
                Some("template"),
                &way("picture"),
                false,
                false,
                vec![],
                true,
            ),
            (None, &way("picture"), false, false, vec![auto], true),
            (Some("picture"), &mixed, false, false, vec![auto], true),
            (
                Some("picture"),
                &way("picture"),
                true,
                false,
                vec![("node_turned_off:pic", warn), refused],
                false,
            ),
            (Some("picture"), &way("picture"), false, true, vec![], true),
        ];
        for (given, pic_when, by_person, skip, want, can_launch) in rows {
            let graph = make(pic_when);
            let person = BTreeSet::from_iter(by_person.then(|| NodeId::from("pic")));
            let mut ctx = ValidationContext {
                agents: &agents,
                harnesses: &harnesses,
                installed_harnesses: &installed,
                disabled_nodes: &person,
            };
            let auto_off =
                evaluate_start_node_availability(&graph, &ctx, &BTreeSet::new(), Some(&installed));
            let off: BTreeSet<NodeId> = (person.iter().cloned())
                .chain(auto_off.iter().map(|a| a.node_id.clone()))
                .collect();
            ctx.disabled_nodes = &off;
            let skipped: Vec<StepId> = skip.then(|| StepId::from("s1")).into_iter().collect();
            let facts = PreflightFacts {
                graph: &graph,
                validation: &ctx,
                skipped_step_ids: &skipped,
                yolo_enabled: false,
                limit_holds: &[],
                local_server: &LocalServerProbe::NotConfigured,
                now_utc_ms: 0,
                repeat: None,
                off_by_design: &BTreeSet::new(),
            };
            let given: BTreeMap<String, String> = given
                .map(|w| ("way".to_owned(), w.to_owned()))
                .into_iter()
                .collect();
            let report = evaluate_start_preflight(&facts, auto_off.clone(), &given);
            let got: Vec<(&str, FolderPreflightStatus)> = report
                .checks
                .iter()
                .map(|c| (c.id.as_str(), c.status))
                .collect();
            let row = format!("{given:?} {pic_when} {by_person} {skip}");
            assert_eq!((got, report.can_launch), (want, can_launch), "{row}");
            assert_eq!(
                report.auto_disabled_nodes,
                (!auto_off.is_empty()).then_some(auto_off),
                "{row}"
            );
        }
    }
}

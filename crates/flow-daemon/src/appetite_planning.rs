//! The appetite while a plan is made (EPC-007 FTR-SIZE, SIZE-02): what the driver passes to the
//! prompt, the size a specification names, and the plan fit check before cards reach the board.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use flow_contracts::{
    AppetiteChoice, CardId, ComposedPromptPart, FlowAppetitePolicy, FlowGraph, FlowTurnDef,
    HarnessRegistry, NodeKind, ProjectFlowBinding, Session, StepId, StepMode,
    is_safe_relative_path,
};
use flow_engine::project_rules::apply_slot_assignments;
use flow_engine::session_engine::{
    appetite::{check_plan_fit, parse_size_header},
    appetite_plan::{
        PlanRole, appetite_part, held_to, pick_order, plan_refusal, plan_role, round_minutes,
        spec_step,
    },
    estimates::DoneCardSample,
    routing::route_of,
};

use glob::Pattern;

use crate::{
    session_driver::git_text,
    session_estimates::{AgentClis, estimate_cards, node_agent},
    session_storage::checked,
};

/// What the estimator reads, loaded before the session is edited.
pub(crate) struct Estimator<'a> {
    pub history: &'a [DoneCardSample],
    pub agents: (&'a AgentClis, &'a [ProjectFlowBinding]),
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
    agents: Option<(&AgentClis, &[ProjectFlowBinding])>,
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
    // The agents a run would start: the project's slot assignments are applied first.
    let (none, mut assigned) = (AgentClis::new(), graph.clone());
    let (clis, bindings) = agents.unwrap_or((&none, &[]));
    apply_slot_assignments(&mut assigned, bindings);
    let graph = &assigned;
    let owner = per_card.and_then(|s| route_of(graph, &s.id, None, None).into_iter().next());
    let own = |id: &StepId| {
        (graph.nodes.iter())
            .filter(|n| matches!(n.kind, NodeKind::Agent { .. }))
            .find(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(id))
            .map(|n| n.id.clone())
    };
    let node = owner.map(|o| o.node_id).or_else(|| own(&step.id));
    let harness = node.and_then(|n| node_agent(Some(session), graph, &n, clis).harness_id);
    let defaults = harness.and_then(|h| registry.estimate_defaults(&h));
    let part = appetite_part(role, held.or(store), &policy_of(session), defaults.as_ref());
    (part, store)
}

/// Whether `step_id` is the spec step of a session held to no size yet.
pub(crate) fn awaits_size(session: &Session, step_id: &StepId) -> bool {
    spec_step(steps_of(session)).is_some_and(|s| &s.id == step_id) && held(session).is_none()
}

/// When `step_id` is the spec step and the session is held to nothing yet: stores `size`, the
/// size the specification names (Medium when it names none), and returns it.
pub(crate) fn resolve_from_spec(
    session: &mut Session,
    step_id: &StepId,
    size: Option<AppetiteChoice>,
) -> Option<AppetiteChoice> {
    if !awaits_size(session, step_id) {
        return None;
    }
    let size = size.unwrap_or(AppetiteChoice::Medium);
    session.resolved_appetite = Some(size);
    Some(size)
}

/// A step's branch in the workspace's repository: the repository, the branch and the commit
/// the step started from.
pub(crate) type StepBranch = (PathBuf, String, String);

/// The size the spec step's specification document names, when its answer named none: its
/// first protected document, else its first document of record (`declared`), else the one
/// file its nodes' `output_globs` match. Each is read from the session's documents (`docs`),
/// else from the step's branch, else from the workspace folder `root`. A failed read is
/// logged and names no size.
pub(crate) async fn size_in_documents(
    step: &FlowTurnDef,
    graph: &FlowGraph,
    declared: &[String],
    docs: &BTreeMap<String, Vec<u8>>,
    root: &Path,
    branch: Option<&StepBranch>,
) -> Option<AppetiteChoice> {
    let protected = step.protected_documents.as_deref().unwrap_or_default();
    for path in protected.first().into_iter().chain(declared.first()) {
        if let Some(size) = read_size(path, docs, root, branch).await {
            return Some(size);
        }
    }
    let globs: Vec<String> = (graph.nodes.iter())
        .filter(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id))
        .flat_map(|n| match &n.kind {
            NodeKind::Agent { output_globs, .. } | NodeKind::Harness { output_globs, .. } => {
                output_globs.clone()
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. } => Vec::new(),
        })
        .filter(|g| is_safe_relative_path(g))
        .collect();
    if globs.is_empty() {
        return None;
    }
    let matched = match branch {
        Some((repo, name, base)) => {
            let head = format!("refs/heads/{name}");
            let changed = git_text(repo, &["diff", "--name-only", base, &head, "--"]).await;
            let fits =
                |p: &str| (globs.iter()).any(|g| Pattern::new(g).is_ok_and(|g| g.matches(p)));
            changed.map(|out| out.lines().filter(|p| fits(p)).map(str::to_owned).collect())
        }
        None => {
            let root = root.to_path_buf();
            let found = tokio::task::spawn_blocking(move || folder_matches(&root, &globs)).await;
            found.map_err(|e| e.to_string())
        }
    };
    let only = match matched {
        Ok(m) if m.len() == 1 => m.into_iter().next(),
        Ok(_) => None,
        Err(why) => {
            tracing::warn!(error = %why, "the specification's files were not listed");
            None
        }
    };
    read_size(&only?, docs, root, branch).await
}

/// The files under `root` that `globs` match, relative to it.
fn folder_matches(root: &Path, globs: &[String]) -> BTreeSet<String> {
    let found = (globs.iter())
        .filter_map(|g| glob::glob(&root.join(g.trim()).to_string_lossy()).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|p| p.is_file());
    let relative = found.filter_map(|p| p.strip_prefix(root).ok().map(Path::to_path_buf));
    relative
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect()
}

async fn read_size(
    path: &str,
    docs: &BTreeMap<String, Vec<u8>>,
    root: &Path,
    branch: Option<&StepBranch>,
) -> Option<AppetiteChoice> {
    let read = match docs.get(path) {
        Some(bytes) => Ok(bytes.clone()),
        None => match (checked(root, path).await, branch) {
            (Err(why), _) => Err(why),
            (Ok(_), Some((repo, name, _))) => {
                let at = format!("refs/heads/{name}:{path}");
                git_text(repo, &["show", &at]).await.map(String::into_bytes)
            }
            (Ok(at), None) => tokio::fs::read(&at).await.map_err(|e| e.to_string()),
        },
    };
    match read {
        Ok(bytes) => parse_size_header(&String::from_utf8_lossy(&bytes)),
        Err(why) => {
            tracing::warn!(path, error = %why, "the specification was not read");
            None
        }
    }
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
    let (history, agents) = (estimator.history, estimator.agents);
    let estimates = estimate_cards(session, picked, history, agents, estimator.registry);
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
        round_minutes(fit.limit_minutes)
    )))
}

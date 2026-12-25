//! The appetite while a plan is made (EPC-007 FTR-SIZE, SIZE-02): what the driver passes to the
//! prompt, the size a specification names, and the plan fit check before cards reach the board.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use flow_contracts::{
    AppetiteChoice, CardId, ComposedPromptPart, FlowAppetitePolicy, FlowGraph, FlowTurnDef,
    FlowValue, HarnessRegistry, NodeId, NodeKind, ProjectFlowBinding, Session, StepId, StepMode,
    is_safe_relative_path,
};
use flow_engine::project_rules::apply_slot_assignments;
use flow_engine::prompt_composer::writers_fed_in_step;
use flow_engine::session_engine::{
    appetite::{check_plan_fit, parse_size_header},
    appetite_plan::{
        PlanRole, appetite_part, held_to, pick_order, plan_refusal, plan_role, round_minutes,
        spec_step,
    },
    estimates::DoneCardSample,
    routing::route_of,
};

use flow_harnesses::runner::collect_output_globs;
use glob::Pattern;

use flow_git_cas::delivery::{branch_changed_paths, read_branch_file};

use crate::{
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

/// The appetite policy of the flow `session` was launched with, else the default one.
pub(crate) fn policy_of(session: &Session) -> FlowAppetitePolicy {
    let snap = session.launch_snapshot.as_ref();
    snap.and_then(|s| s.flow.appetite).unwrap_or_default()
}

/// The size `session` is held to: the resolved one, else the chosen one unless it is `Auto`.
pub(crate) fn held(session: &Session) -> Option<AppetiteChoice> {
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

/// Whether `step` is the spec or the planning step of `session`: only such a step hears the
/// appetite ([`step_appetite`]).
pub(crate) fn sizes_or_plans(session: &Session, step: &FlowTurnDef) -> bool {
    plan_role(steps_of(session), step).is_some()
}

/// The writers of `step` not told the appetite: while the spec step still awaits the size,
/// those another of its writers feeds, so only the first of a chain names it; once the session
/// is held to a size every writer hears the limit; in any other step none.
pub(crate) fn appetite_skipped(
    session: &Session,
    step: &FlowTurnDef,
    graph: &FlowGraph,
) -> BTreeSet<NodeId> {
    match plan_role(steps_of(session), step) {
        Some(PlanRole::Spec) if held(session).is_none() => writers_fed_in_step(graph, &step.id),
        Some(PlanRole::Spec | PlanRole::Planning) | None => BTreeSet::new(),
    }
}

/// The answer whose Size line decides the size: the step value's (`value`) when it names one,
/// else the first, in run order, of the step's `answers` by a node that was asked for the line
/// (not in `skipped`) and names one; else `value`, and the documents decide.
pub(crate) fn size_answer<'a>(
    value: &'a FlowValue,
    answers: impl IntoIterator<Item = (&'a NodeId, &'a FlowValue)>,
    skipped: &BTreeSet<NodeId>,
) -> &'a FlowValue {
    let names = |v: &FlowValue| {
        let FlowValue::Text(text) = v else {
            return false;
        };
        parse_size_header(text).is_some()
    };
    if names(value) {
        return value;
    }
    (answers.into_iter())
        .filter(|(id, _)| !skipped.contains(*id))
        .map(|(_, v)| v)
        .find(|v| names(v))
        .unwrap_or(value)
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

/// The most of a file parsed for its Size line.
const SIZE_READ_BYTES: usize = 64 * 1024;
/// The largest blob on a step's branch that is read (Git hands a blob over whole).
const BLOB_READ_BYTES: u64 = 4 * 1024 * 1024;
/// The most folder files an output glob lists before those older than the step are left out.
const FOLDER_GLOB_FILES: usize = 64;

/// The size the spec step's specification document names, when its answer named none: its
/// first protected document, else its first document of record (`declared`), else the one
/// file its nodes' `output_globs` match. Each is read from the session's documents (`docs`),
/// else from the step's branch, else from the workspace folder `root`. On a branch only what
/// this step wrote counts: a file it changed there, or a document this turn captured
/// (`captured`; also what an earlier attempt of the step wrote) whose text differs from the
/// folder's copy (an untouched declared document is captured too). Any other file is skipped,
/// so a Size line an earlier session left (also one the document sync copied into the
/// session's documents) never decides. In a folder that is not a Git repository (no branch)
/// a file counts only if it changed since the step `started` (its modification time; any file
/// when the start is not known). A failed read is logged and names no size.
pub(crate) async fn size_in_documents(
    step: &FlowTurnDef,
    graph: &FlowGraph,
    (declared, captured): (&[String], &BTreeSet<String>),
    docs: &BTreeMap<String, Vec<u8>>,
    root: &Path,
    branch: Option<&StepBranch>,
    started: Option<i64>,
) -> Option<AppetiteChoice> {
    // The files the step changed on its branch.
    let changed: Option<BTreeSet<String>> = match branch {
        Some((repo, name, base)) => Some(
            branch_changed_paths(repo, base, name)
                .await
                .unwrap_or_else(|why| {
                    tracing::warn!(error = %why, "the step's changed files were not listed");
                    BTreeSet::new()
                }),
        ),
        None => None,
    };
    // On a branch a session document counts only when this turn captured it.
    let own = |p: &str| {
        let ours = changed.is_none() || captured.contains(p);
        docs.get(p).filter(|_| ours).map(Vec::as_slice)
    };
    let protected = step.protected_documents.as_deref().unwrap_or_default();
    for path in protected.first().into_iter().chain(declared.first()) {
        let fresh = match &changed {
            None => match started {
                Some(t) => modified_since(root, path, t).await,
                None => true,
            },
            Some(changed) if changed.contains(path) => true,
            Some(_) => match own(path) {
                Some(doc) => match checked(root, path).await {
                    // A document the folder lacks is the session's own.
                    Ok(at) => !read_head(&at).await.is_ok_and(|folder| {
                        folder.as_slice() == doc.get(..SIZE_READ_BYTES).unwrap_or(doc)
                    }),
                    Err(_) => false,
                },
                None => false,
            },
        };
        if !fresh {
            continue;
        }
        if let Some(size) = read_size(path, own(path), root, branch).await {
            return Some(size);
        }
    }
    let globs: BTreeSet<String> = (graph.nodes.iter())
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
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => Vec::new(),
        })
        .filter(|g| is_safe_relative_path(g))
        .collect();
    if globs.is_empty() {
        return None;
    }
    // Two distinct files are enough to know there is not one.
    let matched: Result<Vec<String>, String> = match &changed {
        Some(changed) => {
            let fits =
                |p: &&String| (globs.iter()).any(|g| Pattern::new(g).is_ok_and(|g| g.matches(p)));
            Ok(changed.iter().filter(fits).take(2).cloned().collect())
        }
        None => {
            let root = root.to_path_buf();
            let found = tokio::task::spawn_blocking(move || {
                // A glob that fails is skipped; the others still count. Only a file changed
                // since the step started counts.
                let mut found = BTreeSet::new();
                for glob in &globs {
                    if found.len() >= FOLDER_GLOB_FILES {
                        break;
                    }
                    match collect_output_globs(&root, std::slice::from_ref(glob), FOLDER_GLOB_FILES)
                    {
                        Ok(paths) => found.extend(paths),
                        Err(why) => {
                            tracing::warn!(glob, error = %why, "an output glob was skipped")
                        }
                    }
                }
                let fresh = |p: &&PathBuf| started.is_none_or(|t| changed_since(p, t));
                let relative =
                    (found.iter().filter(fresh)).filter_map(|p| p.strip_prefix(&root).ok());
                relative
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .take(2)
                    .collect()
            });
            found.await.map_err(|e| e.to_string())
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
    let only = only?;
    read_size(&only, own(&only), root, branch).await
}

/// The Size line of `path` (its session document `doc` when there is one), of which only the
/// first [`SIZE_READ_BYTES`] are parsed. A blob on the branch past [`BLOB_READ_BYTES`] is not
/// read: Git hands it over whole.
async fn read_size(
    path: &str,
    doc: Option<&[u8]>,
    root: &Path,
    branch: Option<&StepBranch>,
) -> Option<AppetiteChoice> {
    let read = match doc {
        Some(bytes) => Ok(bytes.get(..SIZE_READ_BYTES).unwrap_or(bytes).to_vec()),
        None => match (checked(root, path).await, branch) {
            (Err(why), _) => Err(why),
            (Ok(_), Some((repo, name, _))) => {
                let blob = read_branch_file(repo, name, path, BLOB_READ_BYTES).await;
                blob.map(|mut b| {
                    b.truncate(SIZE_READ_BYTES);
                    b
                })
                .ok_or_else(|| format!("not a file of at most {BLOB_READ_BYTES} bytes"))
            }
            (Ok(at), None) => read_head(&at).await,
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

/// Whether the folder file `path` changed since `since_ms` (its modification time, against the
/// start floored to the second, as some file systems keep whole seconds).
async fn modified_since(root: &Path, path: &str, since_ms: i64) -> bool {
    checked(root, path)
        .await
        .is_ok_and(|at| changed_since(&at, since_ms))
}

fn changed_since(at: &Path, since_ms: i64) -> bool {
    let modified = std::fs::symlink_metadata(at).and_then(|m| m.modified());
    let ms = modified
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    ms.and_then(|d| i64::try_from(d.as_millis()).ok())
        .is_some_and(|ms| ms >= since_ms - since_ms.rem_euclid(1000))
}

/// The first [`SIZE_READ_BYTES`] of the file at `at`.
async fn read_head(at: &Path) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt as _;
    let file = tokio::fs::File::open(at).await.map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let mut head = file.take(SIZE_READ_BYTES as u64);
    head.read_to_end(&mut bytes)
        .await
        .map_err(|e| e.to_string())?;
    Ok(bytes)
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

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
        process::Command,
    };

    use flow_contracts::{AppetiteChoice, FlowGraph, FlowTurnDef};
    use serde_json::json;

    use super::{size_answer, size_in_documents};

    type Res = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn the_first_asked_answer_that_names_a_size_decides() {
        use flow_contracts::{FlowValue, NodeId};
        let text = |t: &str| FlowValue::Text(t.to_owned());
        let (a, b, c) = (NodeId::from("a"), NodeId::from("b"), NodeId::from("c"));
        let (sized, plain, small) = (text("Size: L\n# Spec"), text("refined"), text("Size: S"));
        let skip_b: BTreeSet<NodeId> = [b.clone()].into_iter().collect();
        let none = BTreeSet::new();
        // (the step value, answers in run order, skipped, the answer that decides)
        let cases = [
            (&small, vec![(&a, &sized)], &none, &small),
            (&plain, vec![(&a, &sized), (&b, &plain)], &skip_b, &sized),
            (&plain, vec![(&b, &small), (&a, &sized)], &skip_b, &sized),
            (&plain, vec![(&a, &plain), (&c, &small)], &none, &small),
            (&plain, vec![(&b, &small)], &skip_b, &plain),
        ];
        for (value, answers, skipped, decides) in cases {
            assert_eq!(size_answer(value, answers, skipped), decides);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
        let out = Command::new("git")
            .args(["-c", "user.name=T", "-c", "user.email=t@t.invalid"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .stdin(std::process::Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err(format!("git {args:?}: {out:?}").into());
        }
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    /// On the step's branch a declared document decides only when this step wrote it: it
    /// changed the file there, or this turn captured it with a text other than the folder's (an
    /// earlier attempt of the step). A `Size: Small` an earlier session committed, also when the
    /// document sync copied it or the turn captured it untouched, is skipped.
    #[tokio::test]
    async fn on_a_branch_only_a_document_this_step_wrote_names_the_size() -> Res {
        let step: FlowTurnDef = serde_json::from_value(json!({"id": "spec", "order_index": 1,
            "title": "spec", "description": "", "output_kind": "Text"}))?;
        let graph: FlowGraph = serde_json::from_value(
            json!({"id": "flw", "name": "f", "description": "", "nodes": [], "edges": []}),
        )?;
        let (old, new) = ("Size: Small\n# An old spec\n", "Size: Large\n# Spec\n");
        // (the file the step changes on its branch, the session's copy of the spec, captured
        // by this turn, the size named)
        let cases = [
            (
                Some("docs/spec.md"),
                None,
                false,
                Some(AppetiteChoice::Large),
            ),
            (Some("docs/notes.md"), None, false, None),
            (Some("docs/notes.md"), Some(old), false, None),
            (None, Some(new), true, Some(AppetiteChoice::Large)),
            (None, Some(old), true, None),
        ];
        for (changed, doc, captured, want) in cases {
            let tmp = tempfile::TempDir::new()?;
            let repo = std::fs::canonicalize(tmp.path())?;
            std::fs::create_dir_all(repo.join("docs"))?;
            std::fs::write(repo.join("docs/spec.md"), old)?;
            git(&repo, &["init", "-q"])?;
            git(&repo, &["add", "-A"])?;
            git(&repo, &["commit", "-q", "-m", "old"])?;
            let base = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["branch", "step"])?;
            if let Some(file) = changed {
                git(&repo, &["checkout", "-q", "step"])?;
                std::fs::write(repo.join(file), new)?;
                git(&repo, &["add", "-A"])?;
                git(&repo, &["commit", "-q", "-m", "step"])?;
                // The folder holds the old file: only the branch can name Large.
                git(&repo, &["checkout", "-q", &base])?;
            }
            let branch = (repo.clone(), "step".to_owned(), base);
            let spec = "docs/spec.md".to_owned();
            let docs: BTreeMap<String, Vec<u8>> = doc
                .map(|d| (spec.clone(), d.as_bytes().to_vec()))
                .into_iter()
                .collect();
            let captured: BTreeSet<String> = captured.then(|| spec.clone()).into_iter().collect();
            let known = (std::slice::from_ref(&spec), &captured);
            let got = size_in_documents(&step, &graph, known, &docs, &repo, Some(&branch), None);
            assert_eq!(got.await, want, "{changed:?} {doc:?} {captured:?}");
        }
        Ok(())
    }

    /// In a folder that is not a Git repository a `Size:` line counts only in a file changed
    /// since the step started: a declared document or the one file a glob matches.
    #[tokio::test]
    async fn in_a_plain_folder_only_a_file_changed_since_the_step_started_names_the_size() -> Res {
        let graph: FlowGraph = serde_json::from_value(json!({"id": "flw", "name": "f",
            "description": "", "edges": [], "nodes": [{"id": "n", "label": "n", "position": {"x": 0.0,
            "y": 0.0}, "inputs": [], "outputs": [], "kind": {"Agent": {"output_globs": ["docs/*.md"]}},
            "ui_meta": {"turn_id": "spec"}}]}))?;
        let step: FlowTurnDef = serde_json::from_value(json!({"id": "spec", "order_index": 1,
            "title": "spec", "description": "", "output_kind": "Text"}))?;
        let started = flow_contracts::now_utc_ms();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        // (declared, stale, the size named)
        for (declared, stale, want) in [
            (true, true, None),
            (true, false, Some(AppetiteChoice::Large)),
            (false, true, None),
            (false, false, Some(AppetiteChoice::Large)),
        ] {
            let tmp = tempfile::TempDir::new()?;
            let root = std::fs::canonicalize(tmp.path())?;
            std::fs::create_dir_all(root.join("docs"))?;
            let spec = root.join("docs/spec.md");
            std::fs::write(&spec, "Size: Large\n# Spec\n")?;
            if stale {
                std::fs::File::options()
                    .write(true)
                    .open(&spec)?
                    .set_modified(old)?;
            }
            let names: Vec<String> = declared
                .then(|| "docs/spec.md".to_owned())
                .into_iter()
                .collect();
            let (captured, docs) = (BTreeSet::new(), BTreeMap::new());
            let read = size_in_documents(
                &step,
                &graph,
                (&names, &captured),
                &docs,
                &root,
                None,
                Some(started),
            );
            assert_eq!(read.await, want, "{declared} {stale}");
        }
        Ok(())
    }
}

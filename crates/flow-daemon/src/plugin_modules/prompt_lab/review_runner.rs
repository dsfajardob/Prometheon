//! The coach and the improver (FTR-COACH): a review is one read-only run of one agent, started
//! only by `POST /reviews` with the hash of the preflight the user saw (D-088). Its whole input is
//! the reviewed workspace's digest, so it runs with no file tools where the CLI's class can turn
//! reading off; it runs in an empty scratch repository under that workspace's
//! `.prometheon/`; a change to the project or to a definition it read while it ran is said in its
//! `detail` (each proposal is checked against the value then held when it is accepted); its
//! proposals are kept pending; the plugin turned off for the project stops it, and nothing is
//! written after. No digest, prompt or proposal text is logged.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, FlowGraph, FlowId, HarnessDescriptor, HarnessId,
    LabCoachSettings, LabExperimentId, LabProposalId, LabProposalsResponse, LabReview, LabReviewId,
    LabReviewRequest, LabReviewSource, LabReviewStatus, NodeKind, PluginId, PromptTarget, Proposal,
    ProposalEvidence, ProposalStatus, ProposalView, RunId, RunStatus, SessionId, SessionStatus,
    TrialRunView, WorkspacePaths, generate_prefixed_ulid, now_utc_ms,
    session_runtime::{EventFilter, NewEvent, SessionEvent},
    traits::{EventStore, HostModuleScope},
};
use flow_engine::{
    ProposalDraft, ProposalRefusal, ReviewDigest, ReviewSnapshot, build_experiment_digest,
    build_review_digest, collect_secret_pattern_hits, compute_review_preflight,
    parse_and_validate_proposals, prepare_review_prompt, render_proposal_diff,
};
use flow_harnesses::preview_invocation;
use serde::Deserialize;

use super::{
    proposal_routes,
    proposals::{self, LEFT_RUNNING},
    routes::{self, Labs},
    runner,
    store::LabStore,
};
use crate::{
    error::{DaemonError, Spec002ApiError},
    invocations_routes::{InvocationScope, read_invocations},
    plugin_context::PluginHold,
    plugin_host_routes::{PluginScope, effective_for},
    projects_routes::find_agent_location,
    routes::AppState,
    run_manager::RunLaunch,
    trial_runs::{field_err, run_git},
    workspace_stores::{WorkspaceLookup, WorkspaceSearch, WorkspaceUnavailable},
};

type ApiResult<T> = Result<T, Spec002ApiError>;
type Live = Vec<(PathBuf, LabReviewId, LabReviewSource)>;

const TICK: Duration = Duration::from_millis(200);
/// The most events of the reviewed session its digest reads.
const MAX_EVENTS: u32 = 100_000;
const LIMIT: &str = "The agent's CLI reached its limit, so the review did not finish: ask for it again once the limit clears.";
const FILES_CHANGED: &str = "Files in this project changed while the review ran (another session working here counts too): read each proposal with that in mind.";
const DEFS_CHANGED: &str = "An agent or a flow it reviews changed while the review ran: a proposal for a setting changed since is refused when you accept it.";
const UNREAD: &str = "This project's files could not be read, so a review could not be checked for changes: nothing was started.";
const READS_FILES: &str =
    "can still read this project's files during the review: its reading cannot be turned off.";
const UNREAD_AFTER: &str = "The project or a definition it reviews could not be read after the review, so changes made while it ran are not known.";

/// The reviews this daemon runs (workspace, id, source). A review write copies the ids under
/// `writes`, and a start checks, launches and keeps its review under it: two clicks, one run.
#[derive(Default)]
pub struct Reviews {
    live: Mutex<Live>,
    writes: Arc<tokio::sync::Mutex<()>>,
}

impl Reviews {
    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ids(&self, root: &Path) -> HashSet<LabReviewId> {
        let live = self.live();
        let on = live.iter().filter(|l| l.0 == root);
        on.map(|l| l.1.clone()).collect()
    }

    fn forget(&self, id: &LabReviewId) {
        self.live().retain(|l| &l.1 != id);
    }
}

/// A review in the live set until its runner ends, a panic included.
struct Registered(Arc<Reviews>, LabReviewId);

impl Drop for Registered {
    fn drop(&mut self) {
        self.0.forget(&self.1);
    }
}

pub(super) fn router(labs: Arc<Labs>, reviews: Arc<Reviews>) -> Router<AppState> {
    Router::new()
        .route("/reviews", post(request))
        .route("/proposals", get(list))
        .layer(Extension(labs))
        .layer(Extension(reviews))
}

pub(super) fn conflict(field: &str, code: &str, msg: &str) -> Spec002ApiError {
    Spec002ApiError::conflict(msg, field_err(field, code, msg).0.fields)
}

/// The coach settings in force for the project.
async fn coach(st: &AppState, root: &Path, scope: &HostModuleScope) -> LabCoachSettings {
    let id = scope.plugin_id.as_str();
    let on = effective_for(&st.data_dir, PluginScope::Project(root), id).await;
    on.map(|on| LabCoachSettings::from_plugin_settings(&on.plugin.settings))
        .unwrap_or_default()
}

/// The reviewed record as a digest, and every definition a proposal may target, as read now.
struct Found {
    digest: ReviewDigest,
    ids: (BTreeSet<AgentId>, BTreeSet<FlowId>),
    defs: (Vec<AgentProfile>, Vec<FlowGraph>),
}

impl Found {
    const fn snapshot(&self) -> ReviewSnapshot<'_> {
        let (agents, flows) = (self.defs.0.as_slice(), self.defs.1.as_slice());
        ReviewSnapshot { agents, flows }
    }
}

/// The flows of `ids.1` and the agents of `ids.0` and of those flows, as saved now.
async fn definitions(
    st: &AppState,
    ids: &(BTreeSet<AgentId>, BTreeSet<FlowId>),
) -> ApiResult<(Vec<AgentProfile>, Vec<FlowGraph>)> {
    let (mut agent_ids, mut flows, mut agents) = (ids.0.clone(), Vec::new(), Vec::new());
    for id in &ids.1 {
        let Some(flow) = st.db.get_flow(id).await? else {
            continue;
        };
        agent_ids.extend(flow.nodes.iter().filter_map(|n| {
            let NodeKind::Agent { agent_id, .. } = &n.kind else {
                return None;
            };
            agent_id.clone()
        }));
        flows.push(flow);
    }
    for id in &agent_ids {
        match find_agent_location(st, id, false).await? {
            WorkspaceSearch::Found((_, agent)) => agents.push(agent),
            WorkspaceSearch::NotFound => {}
            WorkspaceSearch::Unavailable(u) => {
                return Err(WorkspaceUnavailable::many_into_api_error(&u));
            }
        }
    }
    Ok((agents, flows))
}

/// The record `source` names, read only from the workspace at `root`, with its definitions.
async fn gather(
    st: &AppState,
    (root, store, labs): (&Path, &LabStore, &Labs),
    source: &LabReviewSource,
) -> ApiResult<Found> {
    let (digest, ids) = match source {
        LabReviewSource::Session { session_id: id } => {
            routes::safe_id("source.session_id", id.as_str())?;
            let missing = || Spec002ApiError::not_found(format!("Session '{id}' not found"));
            let WorkspaceLookup::Open(ws) = st.workspaces.lookup(root).await? else {
                return Err(missing());
            };
            let session = ws.db().get_session(id, None).await?.ok_or_else(missing)?;
            use SessionStatus::{Cancelled, Completed, Failed, Stopped, StoppedAtLimit};
            if !matches!(
                session.status,
                Completed | Failed | Stopped | StoppedAtLimit | Cancelled
            ) {
                let msg = "This session has not ended yet: ask for its review once it has.";
                return Err(conflict("source.session_id", "session_not_ended", msg));
            }
            let (session_id, db) = (Some(id.clone()), ws.db());
            let filter = EventFilter {
                session_id,
                run_id: None,
            };
            let events = (db.event_store().replay(&filter, 0, MAX_EVENTS).await)
                .map_err(DaemonError::from)?;
            let invocations = read_invocations(db, InvocationScope::Session, id.as_str()).await?;
            let agents = invocations
                .iter()
                .filter(|i| !i.is_demo)
                .map(|i| i.agent_id.clone());
            let ids = (agents.collect(), session.flow_id.into_iter().collect());
            (build_review_digest(id, &events, &invocations), ids)
        }
        LabReviewSource::Experiment { experiment_id: id } => {
            routes::safe_id("source.experiment_id", id.as_str())?;
            let missing = || Spec002ApiError::not_found(format!("Experiment '{id}' not found"));
            let exp = store.experiment(id).await?.ok_or_else(missing)?;
            if labs.running(&(root.to_path_buf(), id.clone())) {
                let msg = "This experiment is running: ask for its review once it has ended.";
                return Err(conflict("source.experiment_id", "experiment_running", msg));
            }
            let (cells, marks) = (store.cells(id).await?, store.marks(id).await?);
            let digest = build_experiment_digest(&exp, &cells, &marks, &store.verdicts(id).await?);
            let ids = match exp.target {
                PromptTarget::AgentSystemPrompt { agent_id }
                | PromptTarget::AgentMainPrompt { agent_id } => {
                    (BTreeSet::from([agent_id]), BTreeSet::new())
                }
                PromptTarget::FlowNodeTask { flow_id, .. } => {
                    (BTreeSet::new(), BTreeSet::from([flow_id]))
                }
            };
            (digest, ids)
        }
    };
    let defs = definitions(st, &ids).await?;
    Ok(Found { digest, ids, defs })
}

/// The coach of the project's plugin settings for a session, the request's agent for an
/// experiment: no agent is named anywhere else.
async fn review_agent(
    st: &AppState,
    (root, scope): (&Path, &HostModuleScope),
    req: &LabReviewRequest,
) -> ApiResult<AgentId> {
    let session = matches!(req.source, LabReviewSource::Session { .. });
    let (code, msg) = match (session, &req.agent_id) {
        (false, Some(id)) => return Ok(id.clone()),
        (true, None) => {
            let msg = "Choose the coach agent in the Prompt Lab's settings for this project first";
            let unset = || field_err("coach_agent_id", "coach_not_set", msg);
            let settings = coach(st, root, scope).await;
            return settings.coach_agent_id.ok_or_else(unset);
        }
        (true, Some(_)) => ("not_allowed", "A session's reviewer is the project's coach"),
        (false, None) => ("required", "Name the agent that reviews this experiment"),
    };
    Err(field_err("agent_id", code, msg))
}

/// What another program could change while a review runs: the project's files (`.prometheon/`
/// left out); `None` when they cannot be read (no commit yet: an empty head).
async fn fingerprint(root: &Path) -> Option<String> {
    let mut out = String::new();
    if tokio::fs::try_exists(root.join(".git")).await.ok()? {
        // The commit checked out and every changed or new file with its size and time, so a
        // second write to a file already changed counts too.
        let head = run_git(root, &["rev-parse", "HEAD"]).await;
        let args: Vec<&str> = "status --porcelain=v1 -z -uall -- . :(exclude).prometheon"
            .split(' ')
            .collect();
        let status = String::from_utf8_lossy(&run_git(root, &args).await.ok()?).into_owned();
        let _ = write!(
            out,
            "\0{}\0{status}",
            String::from_utf8_lossy(&head.unwrap_or_default())
        );
        for path in status.split('\0').filter_map(|e| e.get(3..)) {
            let meta = tokio::fs::symlink_metadata(root.join(path)).await.ok();
            let _ = write!(out, "\0{:?}", meta.map(|m| (m.len(), m.modified().ok())));
        }
        return Some(out);
    }
    // No Git: every file's path, size and time (a folder that cannot be read is left out).
    let (root, skip) = (root.to_path_buf(), WorkspacePaths::of(root).root);
    let walk = move || {
        let mut dirs = vec![root];
        while let Some(dir) = dirs.pop() {
            let entries = std::fs::read_dir(&dir).into_iter().flatten().flatten();
            let mut paths: Vec<_> = entries.map(|e| e.path()).collect();
            paths.sort();
            for path in paths {
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !meta.is_dir() {
                    let stamp = (meta.len(), meta.modified().ok());
                    let _ = write!(out, "\0{}\0{stamp:?}", path.display());
                } else if path != skip {
                    dirs.push(path);
                }
            }
        }
        out
    };
    tokio::task::spawn_blocking(walk).await.ok()
}

/// Whether a review may run on this CLI: its class holds a run to the tool limits it is given,
/// or it has checked permission rules that keep a run to reading (such a CLI still reads).
fn can_review(d: &HarnessDescriptor) -> bool {
    d.capabilities.holds_tool_limits
        || (d.capabilities.permission_rules
            && matches!(&d.checked_versions, Some(v) if !v.trim().is_empty()))
}

/// Whether this CLI can still read the project with every tool off: its class does not hold a
/// run to its tool limits, or the command line it builds is the same with reading on as off.
/// Pure: both lines are built, no process starts.
fn still_reads(st: &AppState, d: &HarnessDescriptor) -> bool {
    let class = st.harness_registry.get(&d.harness_id);
    let Some(class) = class.filter(|_| d.capabilities.holds_tool_limits) else {
        return true;
    };
    let line = |read: bool| {
        let mut invocation = preview_invocation(None, None, String::new(), String::new());
        invocation.permissions.read = read;
        class.build_invocation(&invocation)
    };
    line(true) == line(false)
}

/// The review's agent with edit, shell and web off. A review's whole input is in its brief, so
/// where the CLI can turn reading off it is off too; elsewhere it stays on, as today.
fn review_agent_tools(agent: AgentProfile, reads: bool) -> AgentProfile {
    let mut agent = runner::read_only(agent);
    if let AgentRuntimeConfig::CliHarness { tools, .. } = &mut agent.runtime {
        tools.read = reads;
    }
    agent
}

/// `POST /reviews`: without `confirmed_preflight_hash`, 200 with the preflight (nothing starts);
/// with the current hash, 202 with the review it started. 409 `preflight_changed`,
/// `review_running`, `cli_held`, `project_unreadable`, `session_not_ended`, `experiment_running`;
/// 422 `coach_not_set`, `agent_id`, `cli_not_read_only`, `forbidden_secret`.
async fn request(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(labs): Extension<Arc<Labs>>,
    Extension(reviews): Extension<Arc<Reviews>>,
    Json(req): Json<LabReviewRequest>,
) -> ApiResult<Response> {
    let root = routes::root(&scope)?.to_path_buf();
    let store = routes::lab_store(&scope).await?;
    let agent_id = review_agent(&st, (&root, &scope), &req).await?;
    let agent = routes::agent(&st, &agent_id).await?.1;
    let found = gather(&st, (&root, &store, &labs), &req.source).await?;
    let prompt = prepare_review_prompt(&found.digest, &found.snapshot());
    if let Some(pattern) = collect_secret_pattern_hits(&prompt).into_iter().next() {
        let msg =
            format!("The record holds a key-shaped value ({pattern}): it is not sent to a CLI");
        return Err(field_err("source", "forbidden_secret", msg));
    }
    let catalogs = routes::catalogs(&st).await?;
    let mut preflight =
        compute_review_preflight(&req.source, &agent, &prompt, &catalogs, &BTreeMap::new())
            .map_err(routes::refusal)?;
    let all = st.harness_registry.descriptors();
    let cli = all.iter().find(|d| d.harness_id == preflight.harness_id);
    let name = cli.map_or(preflight.harness_id.as_str(), |d| d.display_name.as_str());
    if !cli.is_some_and(can_review) {
        let can = all.iter().filter(|d| can_review(d));
        let can: Vec<_> = can.map(|d| d.display_name.as_str()).collect();
        let can = can.join(", ");
        let msg = format!(
            "{name} cannot be held to reading only; the Coach needs a CLI that can: {can}."
        );
        return Err(field_err("agent_id", "cli_not_read_only", msg));
    }
    let reads = cli.is_none_or(|d| still_reads(&st, d));
    preflight.file_access = reads.then(|| format!("{name} {READS_FILES}"));
    let writes = Arc::clone(&reviews.writes).lock_owned().await;
    if (reviews.live().iter()).any(|l| l.0 == root && l.2 == req.source) {
        let msg = "A review of this is running: wait for it, or stop its run";
        return Err(conflict("source", "review_running", msg));
    }
    let Some(confirmed) = &req.confirmed_preflight_hash else {
        return Ok(Json(preflight).into_response());
    };
    if *confirmed != preflight.preflight_hash {
        let msg = "The record or the agent changed since this preflight: look at the new one first";
        let field = "confirmed_preflight_hash";
        return Err(conflict(field, "preflight_changed", msg));
    }
    if (st.limit_holds.list().await.iter()).any(|h| h.harness_id == preflight.harness_id) {
        let msg = "The agent's CLI is held at its limit: ask for the review again once it clears";
        return Err(conflict("agent_id", "cli_held", msg));
    }
    let hold = routes::hold(&st, &scope).await?;
    let Some(before) = fingerprint(&root).await else {
        return Err(conflict("source", "project_unreadable", UNREAD));
    };
    let id = LabReviewId::new(generate_prefixed_ulid("rev"));
    let review = LabReview {
        review_id: id.clone(),
        source: req.source,
        agent_id: agent.id.clone(),
        status: LabReviewStatus::Running,
        run_id: None,
        proposals: 0,
        detail: None,
        requested_at_utc_ms: now_utc_ms(),
        finished_at_utc_ms: None,
    };
    let entry = (root.clone(), id.clone(), review.source.clone());
    reviews.live().push(entry);
    let live = Registered(Arc::clone(&reviews), id.clone());
    let launch = RunLaunch::Trial {
        agent_id: agent.id.clone(),
        workspace_root: root.clone(),
        brief: prompt,
        agent: Some(Box::new(review_agent_tools(agent, reads))),
        lab: None,
        review: Some(id),
    };
    let job = Job {
        st,
        reviews,
        store,
        plugin_id: scope.plugin_id.clone(),
        root,
        harness: preflight.harness_id,
        review,
        found,
        before,
    };
    // Its own task (as a consult's): a request dropped meanwhile still leaves its run followed.
    let started = tokio::spawn(job.launch(launch, writes, (hold, live))).await;
    let review = started.map_err(|_| Spec002ApiError::internal("The review did not start"))??;
    Ok((StatusCode::ACCEPTED, Json(review)).into_response())
}

/// One started review, until its outcome and proposals are written.
struct Job {
    st: AppState,
    reviews: Arc<Reviews>,
    store: LabStore,
    plugin_id: PluginId,
    root: PathBuf,
    harness: HarnessId,
    review: LabReview,
    found: Found,
    before: String,
}

/// How a review ended: its status, the sentence it shows and the proposals it keeps.
type Outcome = (LabReviewStatus, Option<String>, Vec<ProposalDraft>);

fn said(status: LabReviewStatus, sentence: &str) -> Outcome {
    (status, Some(sentence.to_owned()), Vec::new())
}

impl Job {
    /// Starts the one run and keeps the review's row, both under `writes`, then follows it.
    async fn launch(
        mut self,
        launch: RunLaunch,
        writes: tokio::sync::OwnedMutexGuard<()>,
        kept: (PluginHold, Registered),
    ) -> ApiResult<LabReview> {
        let (ids, manager) = (self.reviews.ids(&self.root), &self.st.run_manager);
        let run = match manager.start_run(launch).await {
            Ok(started) => started.run_id,
            Err(err) => {
                self.review.status = LabReviewStatus::Failed;
                self.review.detail = Some("The review's run could not start.".to_owned());
                self.review.finished_at_utc_ms = Some(now_utc_ms());
                if let Err(e) = proposals::save_review(&self.store, &self.review, &ids).await {
                    tracing::warn!(error = %e.0.detail, "a review that did not start was not kept");
                }
                return Err(err.into());
            }
        };
        self.review.run_id = Some(run.clone());
        if let Err(err) = proposals::save_review(&self.store, &self.review, &ids).await {
            drop(manager.cancel_run(&run).await);
            return Err(err);
        }
        drop(writes);
        let review = self.review.clone();
        tokio::spawn(self.follow(run, kept));
        Ok(review)
    }

    /// Whether the plugin is still on for the reviewed project.
    async fn plugin_on(&self) -> bool {
        let on = PluginScope::Project(&self.root);
        (effective_for(&self.st.data_dir, on, self.plugin_id.as_str()).await).is_some()
    }

    /// Waits for the run (the plugin held, the review live), removes its scratch folder. Off means
    /// off: once the plugin is turned off for the project the run is stopped and nothing is kept.
    async fn follow(self, run: RunId, _kept: (PluginHold, Registered)) {
        let manager = &self.st.run_manager;
        let (mut ticks, mut off) = (0_u32, false);
        while manager.runs_outside_sessions().await.contains(&run) {
            ticks = ticks.wrapping_add(1);
            if !off && ticks.is_multiple_of(5) && !self.plugin_on().await {
                off = true;
                drop(manager.cancel_run(&run).await);
            }
            tokio::time::sleep(TICK).await;
        }
        let view = manager.get_trial_run_view(&run).await.ok().flatten();
        let scratch = WorkspacePaths::of(&self.root).trial_repo(&run);
        if let Some(dir) = scratch.as_deref().and_then(Path::parent) {
            drop(tokio::fs::remove_dir_all(dir).await);
        }
        if off || !self.plugin_on().await {
            return;
        }
        let outcome = self.outcome(view.as_ref()).await;
        self.finish(outcome).await;
    }

    /// The run's end, then its reply, with what changed meanwhile said first.
    async fn outcome(&self, view: Option<&TrialRunView>) -> Outcome {
        use LabReviewStatus as S;
        let cut = runner::quota_cut(view);
        if view.map(|v| v.run.summary.status) == Some(RunStatus::Cancelled) && !cut {
            return said(S::Cancelled, "The review was stopped before it finished.");
        }
        let Some(view) = view.filter(|&v| runner::succeeded(Some(v))) else {
            let holds = self.st.limit_holds.list().await;
            if cut || holds.iter().any(|h| h.harness_id == self.harness) {
                return said(S::Failed, LIMIT);
            }
            return said(S::Failed, "The review's run did not succeed.");
        };
        let json = |d: &(Vec<AgentProfile>, Vec<FlowGraph>)| serde_json::to_string(d).ok();
        let defs = definitions(&self.st, &self.found.ids).await.ok();
        let same_defs = defs.map(|d| json(&d) == json(&self.found.defs));
        let same_files = fingerprint(&self.root).await.map(|f| f == self.before);
        let notes = [
            (same_files == Some(false)).then_some(FILES_CHANGED),
            (same_defs == Some(false)).then_some(DEFS_CHANGED),
            (same_defs.is_none() || same_files.is_none()).then_some(UNREAD_AFTER),
        ];
        let reply = runner::text_of(view);
        let runs = &self.found.digest.run_ids;
        let (drafts, refused) = parse_and_validate_proposals(&reply, &self.found.snapshot(), runs);
        // Each refusal is a sentence that quotes no text of the reply.
        let notes = notes.into_iter().flatten().map(str::to_owned);
        let words: Vec<String> = notes
            .chain(refused.iter().map(ToString::to_string))
            .collect();
        let words = (!words.is_empty()).then(|| words.join(" "));
        use ProposalRefusal::{ReplyNotReadable, ReplyTooLarge};
        if (refused.iter()).any(|r| matches!(r, ReplyTooLarge | ReplyNotReadable)) {
            return (S::Failed, words, Vec::new());
        }
        (S::Succeeded, words, drafts)
    }

    /// The outcome and its pending proposals in one write (tried twice), else a failure with none;
    /// then, for a session, one `ProposalMade` per proposal, committed before it is broadcast.
    async fn finish(self, (status, detail, drafts): Outcome) {
        let (review, now) = (&self.review, now_utc_ms());
        let evidence = |run_ids| match &review.source {
            LabReviewSource::Session { session_id } => ProposalEvidence::Session {
                session_id: session_id.clone(),
                run_ids,
            },
            LabReviewSource::Experiment { experiment_id } => ProposalEvidence::Experiment {
                experiment_id: experiment_id.clone(),
            },
        };
        let kept: Vec<Proposal> = (drafts.into_iter())
            .map(|d| Proposal {
                proposal_id: LabProposalId::new(generate_prefixed_ulid("prp")),
                review_id: review.review_id.clone(),
                target: d.target,
                before: d.before,
                proposed: d.proposed,
                applied: None,
                diff: d.diff,
                reason: d.reason,
                evidence: evidence(d.run_ids),
                author_agent_id: review.agent_id.clone(),
                status: ProposalStatus::Pending,
                produced_revision: None,
                undo_revision: None,
                created_at_utc_ms: now,
                accepted_at_utc_ms: None,
                settled_at_utc_ms: None,
            })
            .collect();
        let mut done = review.clone();
        (done.status, done.detail, done.finished_at_utc_ms) = (status, detail, Some(now));
        if self.write(&done, &kept).await.is_err() && self.write(&done, &kept).await.is_err() {
            done.status = LabReviewStatus::Failed;
            done.detail = Some("The review's proposals could not be kept.".to_owned());
            if let Err(e) = self.write(&done, &[]).await {
                tracing::warn!(error = %e.0.detail, "a review's outcome was not kept");
            }
            return;
        }
        let LabReviewSource::Session { session_id } = &review.source else {
            return;
        };
        let Ok(ws) = self.st.workspaces.open(&self.root).await else {
            tracing::warn!("a review's proposals were not logged in its session");
            return;
        };
        for p in kept {
            let (proposal_id, review_id, target) = (p.proposal_id, p.review_id, p.target);
            let author_agent_id = p.author_agent_id;
            let made = SessionEvent::ProposalMade {
                proposal_id,
                review_id,
                target,
                author_agent_id,
            };
            let event = NewEvent::session(session_id.clone(), None, made);
            if let Err(err) = ws.db().event_store().append(event).await {
                tracing::warn!(error = %err, "a proposal was not logged in its session");
            }
        }
    }

    async fn write(&self, done: &LabReview, kept: &[Proposal]) -> ApiResult<()> {
        let _writes = self.reviews.writes.lock().await;
        let live = self.reviews.ids(&self.root);
        proposals::finish_review(&self.store, done, kept, &live).await?;
        // Out of the set in the same step, so a click right after it starts anew.
        self.reviews.forget(&done.review_id);
        Ok(())
    }
}

#[derive(Deserialize)]
struct ProposalsQuery {
    session_id: Option<SessionId>,
    experiment_id: Option<LabExperimentId>,
}

/// `GET /proposals[?session_id=|?experiment_id=]`: the coach settings, reviews and proposals (an
/// accepted or undone one with its impact). A
/// read (no lock file, no run); a review left running by a stopped daemon reads as failed.
async fn list(
    State(st): State<AppState>,
    Extension(scope): Extension<HostModuleScope>,
    Extension(reviews): Extension<Arc<Reviews>>,
    Query(q): Query<ProposalsQuery>,
) -> ApiResult<Json<LabProposalsResponse>> {
    let root = routes::root(&scope)?;
    let source = match (q.session_id, q.experiment_id) {
        (Some(session_id), _) => Some(LabReviewSource::Session { session_id }),
        (None, Some(experiment_id)) => Some(LabReviewSource::Experiment { experiment_id }),
        (None, None) => None,
    };
    let store = routes::lab_store(&scope).await?;
    let (all, mut kept) = {
        // No review write between reading the live set and the file.
        let _writes = reviews.writes.lock().await;
        let live = reviews.ids(root);
        let mut all = proposals::reviews(&store, source.as_ref()).await?;
        let ghosts = all.iter_mut().filter(|r| !live.contains(&r.review_id));
        for r in ghosts.filter(|r| r.status == LabReviewStatus::Running) {
            (r.status, r.detail) = (LabReviewStatus::Failed, Some(LEFT_RUNNING.to_owned()));
        }
        (all, proposals::proposals(&store, source.as_ref()).await?)
    };
    // The diff drawn again from the values, so a card never shows one that differs from them.
    for p in &mut kept {
        p.diff = render_proposal_diff(
            p.before.as_deref(),
            p.applied.as_ref().unwrap_or(&p.proposed),
        );
    }
    let impacts = proposal_routes::impacts(&st, root, &store, &kept).await;
    let views =
        (kept.into_iter().zip(impacts)).map(|(proposal, impact)| ProposalView { proposal, impact });
    let (coach, proposals) = (coach(&st, root, &scope).await, views.collect());
    Ok(Json(LabProposalsResponse {
        coach,
        reviews: all,
        proposals,
    }))
}

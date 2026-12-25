//! A flow step's child session (NESTED-04): found or started once per parent and `RunKey`, run
//! by its own driver, awaited by its events; the step gets its output and its branch heads.
//! "Start it again" (NESTED-04C) starts the next attempt of the same work from the same commits.

use std::{
    collections::BTreeMap,
    fmt::Display,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    CardExecutionState, ChildSessionLink, ContractError, ContractResult, CreateSessionRequest,
    DeliveryPolicy, EventPayload, EventStore, FlowContextSnapshot, FlowValue, FolderAccessMode,
    GitSnapshot, LinkedFolder, MAX_CHILD_DEPTH, MAX_CHILDREN_PER_SESSION, NewEvent, PortId, RunId,
    Session, SessionEvent, SessionFolderBinding, SessionId, SessionStatus, StoredEvent,
    SubFlowFolderAccess, SubFlowRunOutcome, SubFlowRunRequest, SubFlowRunner, TurnStatus,
};
use flow_engine::{
    custom_turns::step_last_nodes,
    flow_context::context_snapshot,
    session_engine::{run_graph::session_run_graph, tree},
};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio_util::sync::CancellationToken;

use crate::{
    db::WorkspaceDb,
    error::Spec002ApiError,
    round_outputs::load_checked_round_samples,
    routes::AppState,
    session_driver::{git_text, session_folders},
    sessions_routes::{ChildLaunch, launch_session, wake_driver},
    workspace_stores::WorkspaceStore,
};

/// How long the wait for a child goes without an event before it reads the child again.
const RECHECK: Duration = Duration::from_secs(5);

/// Why no delivery, bring-in, tidy-up, take-back or put-back is done on a session inside.
pub(crate) const DELIVERED_BY_ITS_STEP: &str =
    "A session inside is delivered by the step that runs it, not on its own.";

/// Starts and finds the child sessions of flow steps (the run manager holds it weakly).
pub struct SubFlowDriver {
    pub state: AppState,
}

/// The flow steps of one run, which works in the folder `.1` from the commit `.2`.
pub(crate) struct RunSubFlows(pub Arc<SubFlowDriver>, pub PathBuf, pub Option<String>);

fn said(err: impl Display) -> ContractError {
    ContractError::Other(err.to_string())
}

#[async_trait]
impl SubFlowRunner for RunSubFlows {
    async fn run_subflow(
        &self,
        req: SubFlowRunRequest,
        cancel: CancellationToken,
    ) -> ContractResult<SubFlowRunOutcome> {
        let Self(driver, root, base) = self;
        let store = driver.state.workspaces.open(root).await.map_err(said)?;
        let db = store.db().clone();
        let parent_id = req.run_key.scope.session_id.clone();
        let key = req.run_key.to_string();
        // Listening first: a child that ends between the read and the wait is not missed.
        let mut events = db.event_store().subscribe();
        let found = db.find_child_session(&parent_id, &key).await;
        let (found, started) = found.map_err(said)?;
        let child = match found {
            Some(child) => child,
            None => {
                let start = driver.start_child(&store, root, base.as_deref(), &req, &key, started);
                Box::pin(start).await?
            }
        };
        if tree::subflow_terminal_action(child.status, None).is_none() {
            wake_driver(&driver.state, &store, &child.id).await;
        }
        let child = wait_settled(&db, &parent_id, &child.id, &mut events, &cancel).await?;
        let attempt = (child.child_of.as_ref()).map_or(NonZeroU32::MIN, |l| l.attempt);
        if tree::subflow_terminal_action(child.status, None).is_none() {
            // Paused while its parent pauses: the step leaves the line and finds it on resume.
            return Ok(SubFlowRunOutcome {
                child_session_id: child.id,
                attempt,
                status: child.status,
                reason: None,
                outputs: BTreeMap::new(),
                heads: Vec::new(),
            });
        }
        let reason = child.stop.as_ref().map(|s| s.reason.clone());
        if !(db.child_end_logged(&parent_id, &child.id).await).map_err(said)? {
            let ended = SessionEvent::ChildSessionEnded {
                node_id: req.node_id.clone(),
                child_session_id: child.id.clone(),
                status: child.status,
                reason: reason.clone(),
            };
            let ev = NewEvent::session(parent_id, Some(req.run_id.clone()), ended);
            db.event_store().append(ev).await?;
        }
        let folders = session_folders(&store, &child).await.map_err(said)?;
        Ok(SubFlowRunOutcome {
            child_session_id: child.id.clone(),
            attempt,
            status: child.status,
            reason,
            outputs: final_outputs(&db, &child).await?,
            heads: branch_heads(&child, &folders).await,
        })
    }
}

/// The child once it ended, or once it is paused while its parent pauses (the parent's run
/// drains, so its step leaves the line); read again on each event of the child, on each session
/// event of the parent (or every [`RECHECK`]).
async fn wait_settled(
    db: &WorkspaceDb,
    parent_id: &SessionId,
    child_id: &SessionId,
    events: &mut Receiver<StoredEvent>,
    cancel: &CancellationToken,
) -> ContractResult<Session> {
    loop {
        let child = db.get_session(child_id, None).await.map_err(said)?;
        let child =
            child.ok_or_else(|| said(format!("The session inside ({child_id}) is gone.")))?;
        if tree::subflow_terminal_action(child.status, None).is_some()
            || (child.status == SessionStatus::Paused && parent_pauses(db, parent_id).await?)
        {
            return Ok(child);
        }
        let sleep = tokio::time::sleep(RECHECK);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(ContractError::Cancelled),
                () = &mut sleep => break,
                got = events.recv() => match got {
                    Ok(ev) if ev.session_id.as_ref() == Some(child_id) => break,
                    Ok(ev) if ev.session_id.as_ref() == Some(parent_id)
                        && matches!(ev.payload, EventPayload::Session(_)) => break,
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => break,
                    Err(RecvError::Closed) => return Err(ContractError::Cancelled),
                },
            }
        }
    }
}

/// Whether the parent is pausing or paused for a reason: a pause drains its runs.
async fn parent_pauses(db: &WorkspaceDb, parent_id: &SessionId) -> ContractResult<bool> {
    let parent = db.get_session(parent_id, None).await.map_err(said)?;
    Ok(parent.is_some_and(|p| {
        matches!(p.status, SessionStatus::Pausing | SessionStatus::Paused)
            && p.pause_reason.is_some()
    }))
}

impl SubFlowDriver {
    /// Starts attempt 1 of the child of `req`'s work and tells its parent.
    async fn start_child(
        &self,
        store: &Arc<WorkspaceStore>,
        root: &Path,
        base: Option<&str>,
        req: &SubFlowRunRequest,
        key: &str,
        started: u32,
    ) -> ContractResult<Session> {
        let db = store.db();
        let parent_id = &req.run_key.scope.session_id;
        let parent = db.get_session(parent_id, None).await.map_err(said)?;
        let parent = parent.ok_or_else(|| said(format!("Session '{parent_id}' not found")))?;
        let up = parent.child_of.as_ref();
        let depth = up.map_or(1, |l| l.depth.get().saturating_add(1));
        if depth > MAX_CHILD_DEPTH {
            return Err(said(format!(
                "This flow runs flows inside flows more than {MAX_CHILD_DEPTH} deep; at most {MAX_CHILD_DEPTH} levels are allowed."
            )));
        }
        children_left(started)?;
        let top_id = up.map_or_else(|| parent.id.clone(), |l| l.top_session_id.clone());
        let top = db.get_session(&top_id, None).await.map_err(said)?;
        let frozen = (top.as_ref().and_then(|t| t.launch_snapshot.as_ref()))
            .and_then(|s| s.tree_flows.as_deref())
            .unwrap_or_default();
        let flow = tree::lookup_frozen_flow(frozen, &req.flow_id, req.pinned_version).cloned();
        let flow = flow.ok_or_else(|| {
            let id = &req.flow_id;
            said(format!(
                "The flow '{id}' this step runs was not frozen when the session started."
            ))
        })?;
        let yolo = tree::resolve_child_yolo(req.yolo, parent.yolo_enabled, parent.yolo.as_ref());
        let folders = session_folders(store, &parent).await.map_err(said)?;
        let offered: Vec<_> = (folders.iter())
            .map(|f| SubFlowFolderAccess {
                folder_id: f.id.clone(),
                access: f.access,
            })
            .collect();
        let narrowed = tree::narrow_child_folders(&offered, req.folder_access.as_deref());
        let narrowed = narrowed.map_err(said)?;
        let mut start_commits = BTreeMap::new();
        for folder in &folders {
            let Some(given) = narrowed.iter().find(|n| n.folder_id == folder.id) else {
                continue;
            };
            // A session's folder is as writable as the project's: a narrower one is refused.
            if given.access == FolderAccessMode::ReadOnly
                && folder.access == FolderAccessMode::ReadWrite
            {
                return Err(said(format!(
                    "A session inside cannot be kept from writing in '{}', which its parent writes in: let the flow step write there, or leave the folder out.",
                    folder.label
                )));
            }
            if given.access == FolderAccessMode::ReadWrite
                && folder.is_git_repo == Some(true)
                && let Some(at) = start_commit(folder, &parent, root, base, req).await
            {
                start_commits.insert(folder.id.clone(), at);
            }
        }
        // A step that runs once per card hands the card's work: with its switch on, the card
        // is the child's spec.
        let card_id = req.run_key.scope.card_id.as_ref();
        let card = card_id.and_then(|id| parent.cards.iter().find(|c| &c.id == id));
        let mut session_path = up.map(|l| l.session_path.clone()).unwrap_or_default();
        session_path.push(parent.id.clone());
        let link = ChildSessionLink {
            parent_session_id: parent.id.clone(),
            top_session_id: top_id,
            parent_node_id: req.node_id.clone(),
            parent_run_key: key.to_owned(),
            attempt: NonZeroU32::MIN,
            depth: NonZeroU32::new(depth).unwrap_or(NonZeroU32::MIN),
            session_path,
            start_commits,
            card_code: card.map(|c| c.code.clone()),
            paused_with_parent: None,
            given_values: None,
        };
        let bindings = (narrowed.into_iter())
            .map(|n| SessionFolderBinding {
                folder_id: n.folder_id,
                target_branch: None,
                session_branch: None,
            })
            .collect();
        let ask = CreateSessionRequest {
            project_id: parent.project_id.clone(),
            flow_id: Some(req.flow_id.clone()),
            title: flow.name.clone(),
            brief: req.brief.clone(),
            yolo_enabled: yolo.enabled,
            yolo: yolo.config,
            delivery_policy: Some(DeliveryPolicy::Manual),
            commit_author_mode: Some(parent.commit_author_mode),
            folder_bindings: Some(bindings),
            carry_over_breakpoints: Some(false),
            input_is_spec: (card.is_some() && req.skip_spec_if_card_is_spec == Some(true))
                .then_some(true),
            ..CreateSessionRequest::default()
        };
        let launch = ChildLaunch {
            link,
            flow,
            limits: req.limits,
        };
        launch_child(&self.state, db, ask, launch, Some(req.run_id.clone())).await
    }
}

/// "Start it again": the next attempt of the work of `old`, a session inside that ended, from
/// the commits `old` started at, with its flow, brief, folders and switches; attempt `old`
/// stays in the store. Its parent is told it started.
pub(crate) async fn restart_child(
    state: &AppState,
    db: &WorkspaceDb,
    old: &Session,
) -> ContractResult<Session> {
    let (Some(link), Some(snapshot)) = (old.child_of.clone(), old.launch_snapshot.as_ref()) else {
        return Err(said(format!("'{}' is not a session inside", old.id)));
    };
    let found = db.find_child_session(&link.parent_session_id, &link.parent_run_key);
    children_left(found.await.map_err(said)?.1)?;
    let bindings = (old.folder_bindings.iter().flatten())
        .map(|b| SessionFolderBinding {
            folder_id: b.folder_id.clone(),
            target_branch: None,
            session_branch: None,
        })
        .collect();
    let ask = CreateSessionRequest {
        project_id: old.project_id.clone(),
        flow_id: old.flow_id.clone(),
        title: old.title.clone(),
        brief: old.brief.clone(),
        yolo_enabled: old.yolo_enabled,
        yolo: snapshot.yolo.clone(),
        delivery_policy: Some(DeliveryPolicy::Manual),
        commit_author_mode: Some(old.commit_author_mode),
        folder_bindings: Some(bindings),
        carry_over_breakpoints: Some(false),
        input_is_spec: snapshot.input_is_spec,
        ..CreateSessionRequest::default()
    };
    let link = ChildSessionLink {
        attempt: link.attempt.saturating_add(1),
        paused_with_parent: None,
        ..link
    };
    let launch = ChildLaunch {
        link,
        flow: snapshot.flow.clone(),
        limits: old.guard_limits,
    };
    launch_child(state, db, ask, launch, None).await
}

/// Refused once a session has started [`MAX_CHILDREN_PER_SESSION`] sessions inside.
fn children_left(started: u32) -> ContractResult<()> {
    if started >= MAX_CHILDREN_PER_SESSION {
        return Err(said(format!(
            "This session has started {started} sessions inside; at most {MAX_CHILDREN_PER_SESSION}."
        )));
    }
    Ok(())
}

/// Starts the session inside `launch` names and tells its parent, for the run `run_id` (none
/// when the person started it again).
async fn launch_child(
    state: &AppState,
    db: &WorkspaceDb,
    ask: CreateSessionRequest,
    launch: ChildLaunch,
    run_id: Option<RunId>,
) -> ContractResult<Session> {
    let link = launch.link.clone();
    let launched = Box::pin(launch_session(state.clone(), ask, None, Some(launch))).await;
    let (_, child) = launched.map_err(|Spec002ApiError(e)| {
        said(e.fields.into_iter().next().map_or(e.detail, |f| f.message))
    })?;
    let child = child.0;
    let told = SessionEvent::ChildSessionStarted {
        node_id: link.parent_node_id,
        child_session_id: child.id.clone(),
        run_key: link.parent_run_key,
        attempt: link.attempt,
    };
    let ev = NewEvent::session(link.parent_session_id, run_id, told);
    db.event_store().append(ev).await?;
    Ok(child)
}

/// The commit the child starts from in `folder`: the work the step was handed there, else the
/// run's base in the run's own folder, else the head of the parent's branch (or checkout) there.
async fn start_commit(
    folder: &LinkedFolder,
    parent: &Session,
    root: &Path,
    base: Option<&str>,
    req: &SubFlowRunRequest,
) -> Option<String> {
    let path = canonical(&folder.path).await;
    let handed = (req.workspace_inputs.iter()).find(|(_, s)| s.repo_root == path);
    if let Some((_, snap)) = handed {
        return Some(snap.commit_sha.clone());
    }
    if path == canonical(root).await
        && let Some(base) = base
    {
        return Some(base.to_owned());
    }
    let binding = (parent.folder_bindings.iter().flatten()).find(|b| b.folder_id == folder.id);
    let name = binding.and_then(|b| b.session_branch.as_deref());
    head_of(
        &folder.path,
        &name.map_or("HEAD".to_owned(), |n| format!("refs/heads/{n}")),
    )
    .await
}

async fn head_of(dir: &Path, rev: &str) -> Option<String> {
    let at = format!("{rev}^{{commit}}");
    let head = git_text(dir, &["rev-parse", "--verify", &at]).await.ok()?;
    Some(head.trim().to_owned()).filter(|h| !h.is_empty())
}

async fn canonical(path: &Path) -> PathBuf {
    let found = tokio::fs::canonicalize(path).await;
    found.unwrap_or_else(|_| path.to_path_buf())
}

/// What the child returned: the outputs of the last node of the last step it finished.
async fn final_outputs(
    db: &WorkspaceDb,
    child: &Session,
) -> ContractResult<BTreeMap<PortId, FlowValue>> {
    let done = (child.turns.iter().rev()).find(|t| t.status == TurnStatus::Done);
    let step = done.and_then(|t| Some((t, t.step_id.as_ref()?)));
    let (Some((turn, step)), Some(snapshot)) = (step, child.launch_snapshot.as_ref()) else {
        return Ok(BTreeMap::new());
    };
    let checkpoints = db.list_checkpoints(&child.id).await.map_err(said)?;
    let run = (checkpoints.iter().rev())
        .find(|c| c.turn_id == turn.id && c.state == CardExecutionState::Succeeded)
        .and_then(|c| c.run_id.clone());
    let details = match run {
        Some(run) => db.get_run_details(&run).await.map_err(said)?,
        None => None,
    };
    let graph = session_run_graph(snapshot)?;
    let last = step_last_nodes(&graph, step, &|_| false);
    let nodes = details.map(|d| d.nodes).unwrap_or_default();
    let outputs = (last.iter().rev())
        .find_map(|n| (nodes.iter().rev()).find(|s| s.node_id == n.id && !s.outputs.is_empty()));
    Ok(outputs.map(|s| s.outputs.clone()).unwrap_or_default())
}

/// The head of each branch the child made, in its folder.
async fn branch_heads(child: &Session, folders: &[LinkedFolder]) -> Vec<GitSnapshot> {
    let mut heads = Vec::new();
    for binding in child.folder_bindings.iter().flatten() {
        let folder = folders.iter().find(|f| f.id == binding.folder_id);
        let (Some(folder), Some(name)) = (folder, binding.session_branch.as_deref()) else {
            continue;
        };
        if let Some(head) = head_of(&folder.path, &format!("refs/heads/{name}")).await {
            heads.push(GitSnapshot {
                repo_root: canonical(&folder.path).await,
                commit_sha: head,
                hidden_ref: String::new(),
                diff_asset: None,
            });
        }
    }
    heads
}

/// The values of `round` of the session `session_id` so far, which a flow step's brief and
/// given values read; `None` when they cannot be read.
pub(crate) async fn round_context(
    db: &WorkspaceDb,
    session_id: &SessionId,
    round: u32,
) -> Option<FlowContextSnapshot> {
    let number = NonZeroU32::new(round)?;
    let session = db.get_session(session_id, None).await.ok()??;
    let graph = session_run_graph(session.launch_snapshot.as_ref()?).ok()?;
    let samples = |r| Box::pin(load_checked_round_samples(db, &graph, &session, r));
    let now = samples(number).await.ok()?;
    let before = match NonZeroU32::new(round.saturating_sub(1)) {
        Some(r) => samples(r).await.ok()?,
        None => Vec::new(),
    };
    Some(context_snapshot(&session.brief, number, &now, &before))
}

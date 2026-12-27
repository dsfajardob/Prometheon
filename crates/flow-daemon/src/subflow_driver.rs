//! A flow step's child session (NESTED-04): found or started once per parent and `RunKey`, run
//! by its own driver, awaited by its events; the step gets its output and its branch heads.
//! "Start it again" (NESTED-04C) starts the next attempt of the same work from the same commits.
//! The child hands over on four channels (HANDOVER-03B): the values its flow returns, the
//! branches of its commits, its assets put beside the code and the note the app writes; the
//! work of a child that changed a folder it may only read is refused. What its tree collected is
//! handed over too (STUDIO-02B): on its branches, or copied beside the code with a manifest.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    AssetHandle, AssetStore as _, BoardColumn, CardExecutionState, ChildHandoverStatus,
    ChildSessionLink, ContractError, ContractResult, CreateSessionRequest, DeliveryPolicy,
    EventPayload, EventStore, FindingSeverity, FlowContextSnapshot, FlowValue, FolderAccessMode,
    GitEvidence, GitSnapshot, HANDOVER_ASSETS_MAX, HandoverAssetItem, HandoverBranchDelivery,
    HandoverRecord, LinkedFolder, MAX_CHILD_DEPTH, MAX_CHILDREN_PER_SESSION, NewEvent, NodeId,
    NodeKind, OutputEvidence, OutputKind, PortId, RunId, SUBFLOW_INPUT_MAX_CHARS, Session,
    SessionEvent, SessionFolderBinding, SessionId, SessionStatus, StoredEvent, SubFlowFolderAccess,
    SubFlowRunOutcome, SubFlowRunRequest, SubFlowRunner, TurnStatus, now_utc_ms, ports,
    session_runtime::PauseReason,
};
use flow_engine::{
    custom_turns::step_last_nodes,
    flow_context::context_snapshot,
    handover::{
        HandoverNoteInput, build_default_subflow_input, build_deterministic_handover_note,
        check_child_handover_output, handover_open_items, render_subflow_input_template,
        resolve_child_returns,
    },
    session_engine::{run_graph::session_run_graph, tree},
};
use serde_json::{Value, json};
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tokio_util::sync::CancellationToken;

use crate::{
    agent_executor::fenced,
    db::WorkspaceDb,
    error::Spec002ApiError,
    handover_assets,
    handovers_db::no_link_below,
    round_outputs::load_checked_round_samples,
    routes::AppState,
    session_driver::{git_text, session_folders},
    sessions_routes::{
        ChildLaunch, launch_session, pause_with_parent, resume_with_parent, wake_driver,
    },
    workspace_stores::WorkspaceStore,
};

/// How long the wait for a child goes without an event before it reads the child again.
const RECHECK: Duration = Duration::from_secs(5);

/// The code of the refusal of a child that changed a folder it may only read.
const READ_ONLY_MODIFIED: &str = "subflow_readonly_folder_modified";

/// Why no delivery, bring-in, tidy-up, take-back or put-back is done on a session inside.
pub(crate) const DELIVERED_BY_ITS_STEP: &str =
    "A session inside is delivered by the step that runs it, not on its own.";

/// A session inside a flow step waits for, with the store it is in.
type Inside = (Arc<WorkspaceStore>, SessionId);

/// Starts and finds the child sessions of flow steps (the run manager holds it weakly).
pub struct SubFlowDriver {
    pub state: AppState,
    /// The sessions inside the flow steps of each live run wait for: a cancel of that run on
    /// its own stops them ([`SubFlowDriver::waited_by`]).
    waiting: std::sync::Mutex<BTreeMap<RunId, Vec<Inside>>>,
}

impl SubFlowDriver {
    #[must_use]
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            waiting: std::sync::Mutex::default(),
        }
    }

    /// The sessions inside that the flow steps of the run `run_id` wait for now.
    pub(crate) fn waited_by(&self, run_id: &RunId) -> Vec<Inside> {
        let waiting = self.waiting.lock();
        let waiting = waiting.unwrap_or_else(std::sync::PoisonError::into_inner);
        waiting.get(run_id).cloned().unwrap_or_default()
    }
}

/// A flow step's wait for its child, listed in [`SubFlowDriver::waiting`] while it lasts.
struct Waiting<'a>(&'a SubFlowDriver, RunId, SessionId);

impl<'a> Waiting<'a> {
    fn new(
        driver: &'a SubFlowDriver,
        store: &Arc<WorkspaceStore>,
        run: &RunId,
        child: &SessionId,
    ) -> Self {
        let mut waiting = driver
            .waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = waiting.entry(run.clone()).or_default();
        entry.push((Arc::clone(store), child.clone()));
        Self(driver, run.clone(), child.clone())
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let Self(driver, run, child) = self;
        let mut waiting = driver
            .waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = waiting.get_mut(run) {
            entry.retain(|(_, c)| c != child);
            if entry.is_empty() {
                waiting.remove(run);
            }
        }
    }
}

/// The flow steps of one run, which works in the folder `.1` from the commit `.2`, and in each
/// other writable Git folder from its commit in `.3` (folder id → commit).
pub(crate) struct RunSubFlows(
    pub Arc<SubFlowDriver>,
    pub PathBuf,
    pub Option<String>,
    pub BTreeMap<String, String>,
);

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
        let Self(driver, root, base, bases) = self;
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
                let at = (root.as_path(), base.as_deref(), bases);
                let start = driver.start_child(&store, at, &req, &key, started);
                Box::pin(start).await?
            }
        };
        if tree::subflow_terminal_action(child.status, None).is_none() {
            // A pause of the parent that came while the child was started is held from here.
            if let Some(reason) = parent_pause(&db, &parent_id).await? {
                let hold = pause_with_parent(&driver.state, &store, &child.id, reason);
                Box::pin(hold).await;
            }
            wake_driver(&driver.state, &store, &child.id).await;
        }
        let _waiting = Waiting::new(driver, &store, &req.run_id, &child.id);
        let at = (&driver.state, &store);
        let child = wait_settled(at, &parent_id, &child.id, &mut events, &cancel).await?;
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
        let ended = tree::subflow_terminal_action(child.status, None);
        if !matches!(ended, Some(tree::SubFlowTerminalAction::Return)) {
            // Failed or cancelled: the step fails, nothing is handed over.
            return Ok(SubFlowRunOutcome {
                child_session_id: child.id,
                attempt,
                status: child.status,
                reason,
                outputs: BTreeMap::new(),
                heads: Vec::new(),
            });
        }
        let folders = session_folders(&store, &child).await.map_err(said)?;
        read_only_kept(&child, &folders).await?;
        let handed = Box::pin(hand_over(&store, &req, &child, &folders)).await;
        if handed.is_err()
            && let Some(link) = &child.child_of
        {
            let top = &link.top_session_id;
            Box::pin(handover_assets::remove_refused_staging(
                &store, top, &child.id,
            ))
            .await;
        }
        let (outputs, heads) = handed?;
        Ok(SubFlowRunOutcome {
            child_session_id: child.id.clone(),
            attempt,
            status: child.status,
            reason,
            outputs,
            heads,
        })
    }
}

/// The child's handover to its step: what its flow returns, checked as the step's output, with
/// its branches, its assets put beside the code and the app's note, stored once with the
/// parent's `HandoverMade`; what the step returns, by port: the values and `status`, `reason`,
/// `handover` and `session` as `result`, its text (the note where it has none, or where the
/// step reads data or cards); and the heads of its branches.
async fn hand_over(
    store: &WorkspaceStore,
    req: &SubFlowRunRequest,
    child: &Session,
    folders: &[LinkedFolder],
) -> ContractResult<(BTreeMap<PortId, FlowValue>, Vec<GitSnapshot>)> {
    let db = store.db();
    let (Some(link), Some(snapshot)) = (child.child_of.as_ref(), child.launch_snapshot.as_ref())
    else {
        return Err(said(format!("'{}' is not a session inside", child.id)));
    };
    let reason = child.stop.as_ref().map(|s| s.reason.clone());
    let (deliveries, heads, commits) = deliveries(child, folders).await;
    let status = if child.status == SessionStatus::Completed {
        ChildHandoverStatus::Completed
    } else {
        ChildHandoverStatus::Stopped
    };
    let mut assets = hand_assets(store, &link.top_session_id, child).await;
    // What the child's tree collected: on its branches, or copied beside the code.
    let delivered: BTreeSet<&str> = deliveries.iter().map(|d| d.folder_id.as_str()).collect();
    let top = &link.top_session_id;
    let manifest = handover_assets::hand_tree_assets(store, top, &child.id, &delivered).await;
    for item in handover_assets::staged_items(&manifest.entries) {
        if assets.len() < HANDOVER_ASSETS_MAX
            && assets.iter().all(|a| a.asset.hash != item.asset.hash)
        {
            assets.push(item);
        }
    }
    let mut handles: Vec<AssetHandle> = assets.iter().map(|a| a.asset.clone()).collect();
    for entry in &manifest.entries {
        if handles.iter().all(|h| h.hash != entry.record.file.hash) {
            handles.push(entry.record.file.clone());
        }
    }
    let open: Vec<String> = (child.cards.iter().filter(|c| c.column != BoardColumn::Done))
        .map(|c| format!("Card {} '{}' is not done", c.code, c.title))
        .collect();
    let cards: Vec<Value> = (child.cards.iter())
        .map(|c| json!({"code": c.code, "title": c.title, "column": c.column}))
        .collect();
    let card_fields = BTreeMap::from([
        ("cards".to_owned(), json!(cards)),
        ("delivery".to_owned(), json!(deliveries)),
        ("assets".to_owned(), json!(manifest.entries)),
        ("open".to_owned(), json!(open)),
    ]);
    let graph = session_run_graph(snapshot)?;
    let last = round_context(db, &child.id, child.current_round.max(1)).await;
    let last = last.unwrap_or_else(|| context_snapshot(&child.brief, NonZeroU32::MIN, &[], &[]));
    let mut returns = resolve_child_returns(&graph, &last, &card_fields, &|_| false);
    let not_assets = handover_assets::attach_assets(&mut returns, &manifest.entries);
    let first_asset = handles.first().cloned();
    let evidence = OutputEvidence {
        assets: handles,
        git: (!deliveries.is_empty()).then_some(GitEvidence {
            commits_after_start: commits,
            tree_clean: true,
        }),
        ..OutputEvidence::default()
    };
    let found = check_child_handover_output(req.output_kind, status, &returns, evidence);
    let errors = (found.findings.iter()).filter(|f| f.severity == FindingSeverity::Error);
    let errors = errors.map(|f| f.message.as_str());
    let errors: Vec<&str> = not_assets
        .iter()
        .map(String::as_str)
        .chain(errors)
        .collect();
    if !errors.is_empty() {
        let flow = &snapshot.flow.name;
        return Err(said(format!(
            "What the flow '{flow}' returned is not what this step takes: {}",
            errors.join(" ")
        )));
    }
    let unchecked: Vec<String> = (child
        .turns
        .iter()
        .filter(|t| t.spec_unchecked == Some(true)))
    .map(|t| t.title.clone())
    .collect();
    let at_limit = db.loops_at_their_limit(&child.id).await.map_err(said)?;
    let loops: Vec<String> = (graph.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::LoopController { .. }) && at_limit.contains(&n.id))
        .map(|n| match n.label.trim() {
            "" => n.id.to_string(),
            label => label.to_owned(),
        })
        .collect();
    let input = HandoverNoteInput {
        flow_name: &snapshot.flow.name,
        status,
        reason: reason.as_deref(),
        asked: &child.brief,
        values: &returns.values,
        deliveries: &deliveries,
        assets: &assets,
        open: &open,
        unchecked_steps: &unchecked,
        loops_at_limit: &loops,
    };
    let (note, open_items) = (
        build_deterministic_handover_note(&input),
        handover_open_items(&input),
    );
    let mut result: serde_json::Map<String, Value> = returns.values.clone().into_iter().collect();
    result.extend([
        ("status".to_owned(), json!(status)),
        ("reason".to_owned(), json!(reason)),
        ("handover".to_owned(), json!(note)),
        ("session".to_owned(), json!(child.id)),
    ]);
    let record = HandoverRecord {
        child_session_id: child.id.clone(),
        parent_session_id: link.parent_session_id.clone(),
        top_session_id: link.top_session_id.clone(),
        parent_node_id: req.node_id.clone(),
        parent_round: req.run_key.scope.round,
        parent_iteration: req.run_key.iteration,
        attempt: link.attempt,
        flow_id: req.flow_id.clone(),
        status,
        reason,
        values: returns.values,
        deliveries,
        assets,
        deterministic_note: note.clone(),
        open_items,
        note_text: None,
        note_attribution: None,
        created_at_utc_ms: now_utc_ms(),
    };
    db.insert_handover_with_event(&record, Some(&req.run_id))
        .await
        .map_err(said)?;
    let mut outputs = final_outputs(db, child).await?;
    // The files the child's asset workers kept stand for its `asset` when no output glob caught
    // one, as they do for a step of its own (its name masked, MASKING).
    let asset = PortId::from(ports::HARNESS_OUT_ASSET);
    if let (OutputKind::Asset, false, Some(mut first)) =
        (req.output_kind, outputs.contains_key(&asset), first_asset)
    {
        first.filename = flow_engine::mask_secrets(&first.filename).into_owned();
        outputs.insert(asset, FlowValue::Asset(first));
    }
    let text = PortId::from(ports::HARNESS_OUT_TEXT);
    match req.output_kind {
        OutputKind::Verdict => {
            outputs.remove(&text);
        }
        OutputKind::Data | OutputKind::Cards => {
            outputs.insert(text, FlowValue::Text(note));
        }
        OutputKind::Any | OutputKind::Text | OutputKind::Code | OutputKind::Asset => {
            outputs.entry(text).or_insert(FlowValue::Text(note));
        }
    }
    let result = FlowValue::Json(Value::Object(result));
    outputs.insert(PortId::from(ports::HARNESS_OUT_RESULT), result);
    Ok((outputs, heads))
}

/// Refuses the work of a child that changed a Git folder it may only read: its head is no
/// longer the one the child started at, or its changes not committed differ from those it had
/// when the child started (a child started before they were kept: it holds any).
async fn read_only_kept(child: &Session, folders: &[LinkedFolder]) -> ContractResult<()> {
    let starts = child.child_of.as_ref().map(|l| &l.start_commits);
    let before = child
        .child_of
        .as_ref()
        .and_then(|l| l.read_only_status.as_ref());
    let read_only = (folders.iter())
        .filter(|f| f.access == FolderAccessMode::ReadOnly && f.is_git_repo == Some(true));
    for folder in read_only {
        let start = starts.and_then(|s| s.get(&folder.id));
        let moved = start.is_some() && head_of(&folder.path, "HEAD").await.as_ref() != start;
        let had: BTreeSet<String> = (before.and_then(|b| b.get(&folder.id)))
            .map(|lines| lines.iter().cloned().collect())
            .unwrap_or_default();
        let changed = status_lines(&folder.path)
            .await
            .is_none_or(|now| now != had);
        if moved || changed {
            return Err(said(format!(
                "The session inside changed '{}', which it may only read, so its work was not taken ({READ_ONLY_MODIFIED}).",
                folder.label
            )));
        }
    }
    Ok(())
}

/// The child's assets of the store, each copied (a reflink where it can) once into its handover
/// folder, under a plain name; none when a part of that folder's path is a link.
async fn hand_assets(
    store: &WorkspaceStore,
    top: &SessionId,
    child: &Session,
) -> Vec<HandoverAssetItem> {
    let paths = store.paths();
    let Some(dir) = paths.session_handover_assets_dir(top, &child.id) else {
        return Vec::new();
    };
    if let Err(err) = no_link_below(&paths.workspace_root, &dir).await {
        tracing::warn!(session = %child.id, "handover assets not put beside the code: {err}");
        return Vec::new();
    }
    let (mut items, mut names) = (Vec::<HandoverAssetItem>::new(), BTreeSet::new());
    let stored = (child.assets.iter()).filter(|a| a.preview_url_or_path.is_none());
    for record in stored.take(HANDOVER_ASSETS_MAX) {
        let Some(hash) = &record.blake3_hash else {
            continue;
        };
        if items.iter().any(|i| &i.asset.hash == hash) {
            continue;
        }
        let dest = dir.join(plain_name(&record.filename, hash.as_str(), &mut names));
        if let Err(err) = store.asset_store().materialize(hash, &dest).await {
            tracing::warn!(session = %child.id, %hash, "handover asset not copied: {err}");
            continue;
        }
        let path = dest.strip_prefix(&paths.workspace_root).unwrap_or(&dest);
        items.push(HandoverAssetItem {
            asset: AssetHandle {
                hash: hash.clone(),
                kind: record.kind,
                mime: record.mime.clone(),
                size_bytes: record.size_bytes,
                filename: record.filename.clone(),
                producer_node: NodeId::new(record.producer_agent.as_str()),
            },
            path: path.to_string_lossy().into_owned(),
        });
    }
    items
}

/// The last part of `filename` with letters, digits, `.`, `-` and `_` only, never hidden; a name
/// `taken` already gets the start of `hash` in front.
fn plain_name(filename: &str, hash: &str, taken: &mut BTreeSet<String>) -> String {
    let last = filename.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let name: String = last
        .chars()
        .map(|c| if plain(c) { c } else { '_' })
        .collect();
    let mut name = Some(name.trim_start_matches('.'))
        .filter(|n| !n.is_empty())
        .unwrap_or("asset")
        .to_owned();
    if taken.contains(&name) {
        name = format!("{}-{name}", hash.get(..8).unwrap_or(hash));
    }
    taken.insert(name.clone());
    name
}

/// The child once it ended, or once it is paused while its parent pauses (the parent's run
/// drains, so its step leaves the line); read again on each event of the child, on each session
/// event of the parent (or every [`RECHECK`]). A child held with its parent while the parent
/// goes on (its step runs again after its pass failed) is resumed.
async fn wait_settled(
    (state, store): (&AppState, &Arc<WorkspaceStore>),
    parent_id: &SessionId,
    child_id: &SessionId,
    events: &mut Receiver<StoredEvent>,
    cancel: &CancellationToken,
) -> ContractResult<Session> {
    let db = store.db();
    loop {
        let child = db.get_session(child_id, None).await.map_err(said)?;
        let child =
            child.ok_or_else(|| said(format!("The session inside ({child_id}) is gone.")))?;
        if tree::subflow_terminal_action(child.status, None).is_some() {
            return Ok(child);
        }
        if child.status == SessionStatus::Paused {
            if parent_pauses(db, parent_id).await? {
                return Ok(child);
            }
            if tree::parent_resume_lifts(&child) {
                Box::pin(resume_with_parent(state, store, child_id)).await;
            }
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
    Ok(parent_pause(db, parent_id).await?.is_some())
}

/// Why the parent is pausing or paused, when it is.
async fn parent_pause(
    db: &WorkspaceDb,
    parent_id: &SessionId,
) -> ContractResult<Option<PauseReason>> {
    let parent = db.get_session(parent_id, None).await.map_err(said)?;
    Ok(parent.and_then(|p| {
        let paused = matches!(p.status, SessionStatus::Pausing | SessionStatus::Paused);
        p.pause_reason.filter(|_| paused)
    }))
}

impl SubFlowDriver {
    /// Starts attempt 1 of the child of `req`'s work and tells its parent.
    async fn start_child(
        &self,
        store: &Arc<WorkspaceStore>,
        (root, base, bases): (&Path, Option<&str>, &BTreeMap<String, String>),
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
        let (mut start_commits, mut read_only_status) = (BTreeMap::new(), BTreeMap::new());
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
            if folder.is_git_repo != Some(true) {
                continue;
            }
            // A folder it may only read keeps its head and its changes, which its end is checked
            // against.
            if given.access == FolderAccessMode::ReadOnly
                && let Some(lines) = status_lines(&folder.path).await
            {
                read_only_status.insert(folder.id.clone(), lines.into_iter().collect());
            }
            let at = match given.access {
                FolderAccessMode::ReadWrite => {
                    let bases = (base, bases.get(&folder.id).map(String::as_str));
                    start_commit(folder, &parent, root, bases, req).await
                }
                FolderAccessMode::ReadOnly => head_of(&folder.path, "HEAD").await,
            };
            if let Some(at) = at {
                start_commits.insert(folder.id.clone(), at);
            }
        }
        // A step that runs once per card hands the card's work: with its switch on, the card
        // is the child's spec.
        let card_id = req.run_key.scope.card_id.as_ref();
        let card = card_id.and_then(|id| parent.cards.iter().find(|c| &c.id == id));
        let mut session_path = up.map(|l| l.session_path.clone()).unwrap_or_default();
        session_path.push(parent.id.clone());
        let given = Some(req.given.clone()).filter(|g| !g.is_empty());
        let link = ChildSessionLink {
            parent_session_id: parent.id.clone(),
            top_session_id: top_id,
            parent_node_id: req.node_id.clone(),
            parent_run_key: key.to_owned(),
            attempt: NonZeroU32::MIN,
            depth: NonZeroU32::new(depth).unwrap_or(NonZeroU32::MIN),
            session_path,
            start_commits,
            read_only_status: Some(read_only_status).filter(|s| !s.is_empty()),
            card_code: card.map(|c| c.code.clone()),
            paused_with_parent: None,
            given_values: given.clone(),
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
            brief: child_brief(db, &parent, req).await,
            yolo_enabled: yolo.enabled,
            yolo: yolo.config,
            delivery_policy: Some(DeliveryPolicy::Manual),
            commit_author_mode: Some(parent.commit_author_mode),
            folder_bindings: Some(bindings),
            carry_over_breakpoints: Some(false),
            input_is_spec: (card.is_some() && req.skip_spec_if_card_is_spec == Some(true))
                .then_some(true),
            given_values: given,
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
        given_values: snapshot.given_values.clone(),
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

/// The commit the child starts from in `folder`: the work the step was handed there (in another
/// folder than the run's own, its snapshot's `folder_heads`), else the run's base there (`.0` in
/// the run's own folder, else `.1`), else the head of the parent's branch (or checkout) there.
async fn start_commit(
    folder: &LinkedFolder,
    parent: &Session,
    root: &Path,
    (base, folder_base): (Option<&str>, Option<&str>),
    req: &SubFlowRunRequest,
) -> Option<String> {
    let path = canonical(&folder.path).await;
    let handed = (req.workspace_inputs.iter()).find(|(_, s)| s.repo_root == path);
    if let Some((_, snap)) = handed {
        return Some(snap.commit_sha.clone());
    }
    let own = path == canonical(root).await;
    let in_folder =
        (req.workspace_inputs.iter()).find_map(|(_, s)| s.folder_heads.as_ref()?.get(&folder.id));
    if let Some(head) = in_folder.filter(|_| !own) {
        return Some(head.clone());
    }
    if let Some(base) = if own { base } else { folder_base } {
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

/// The lines of `git status --porcelain` in `dir`, each trimmed, every untracked file listed.
async fn status_lines(dir: &Path) -> Option<BTreeSet<String>> {
    let args = ["status", "--porcelain", "--untracked-files=all"];
    let out = git_text(dir, &args).await.ok()?;
    let lines = out.lines().map(str::trim).filter(|l| !l.is_empty());
    Some(lines.map(str::to_owned).collect())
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

/// What the child returned: the outputs of the last node of the last step of its work it
/// finished (a step after the rounds only reports on that work), else of the last step it did.
async fn final_outputs(
    db: &WorkspaceDb,
    child: &Session,
) -> ContractResult<BTreeMap<PortId, FlowValue>> {
    let Some(snapshot) = child.launch_snapshot.as_ref() else {
        return Ok(BTreeMap::new());
    };
    let work = |t: &&&flow_contracts::SessionTurn| {
        let step = (snapshot.flow.turns.iter()).find(|s| Some(&s.id) == t.step_id.as_ref());
        step.is_none_or(|s| s.effective_segment() == flow_contracts::StepSegment::Main)
    };
    let done: Vec<_> = (child.turns.iter().rev())
        .filter(|t| t.status == TurnStatus::Done)
        .collect();
    let done = done.iter().find(work).or(done.first()).copied();
    let Some((turn, step)) = done.and_then(|t| Some((t, t.step_id.as_ref()?))) else {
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

/// Each branch the child made, from the commit it started at to its head, the heads (in their
/// folders) and how many commits they hold in all.
async fn deliveries(
    child: &Session,
    folders: &[LinkedFolder],
) -> (Vec<HandoverBranchDelivery>, Vec<GitSnapshot>, u32) {
    let starts = child.child_of.as_ref().map(|l| &l.start_commits);
    let (mut delivered, mut heads, mut commits) = (Vec::new(), Vec::new(), 0_u32);
    let mut changed = BTreeMap::new();
    for binding in child.folder_bindings.iter().flatten() {
        let folder = folders.iter().find(|f| f.id == binding.folder_id);
        let (Some(folder), Some(name)) = (folder, binding.session_branch.as_deref()) else {
            continue;
        };
        let Some(head) = head_of(&folder.path, &format!("refs/heads/{name}")).await else {
            continue;
        };
        let start = starts.and_then(|s| s.get(&folder.id)).cloned();
        let range = start
            .as_ref()
            .map_or_else(|| head.clone(), |s| format!("{s}..{head}"));
        let count = git_text(&folder.path, &["rev-list", "--count", &range]).await;
        commits =
            commits.saturating_add(count.ok().and_then(|c| c.trim().parse().ok()).unwrap_or(0));
        if start.as_deref() != Some(head.as_str()) {
            changed.insert(folder.id.clone(), head.clone());
        }
        delivered.push(HandoverBranchDelivery {
            folder_id: folder.id.clone(),
            branch: name.to_owned(),
            start_commit: start.unwrap_or_default(),
            head_commit: head.clone(),
        });
        heads.push(GitSnapshot {
            repo_root: canonical(&folder.path).await,
            commit_sha: head,
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        });
    }
    // Each head names the head of every folder the child changed: the step hands them on.
    let changed = (!changed.is_empty()).then_some(changed);
    heads
        .iter_mut()
        .for_each(|h| h.folder_heads.clone_from(&changed));
    (delivered, heads, commits)
}

/// The child's brief: the step's `input_template` with the round's value of each name filled in
/// (fenced), or with no text of its own the default brief, then the text a node of its own step
/// handed it (in a loop, the step before it), then what the loop's check handed back. The step's
/// own brief when the round cannot be read.
async fn child_brief(db: &WorkspaceDb, parent: &Session, req: &SubFlowRunRequest) -> String {
    let graph = parent.launch_snapshot.as_ref().map(session_run_graph);
    let context = round_context(db, &parent.id, req.run_key.scope.round).await;
    let (Some(Ok(graph)), Some(context)) = (graph, context) else {
        return req.brief.clone();
    };
    let step_of = |id: &NodeId| {
        let node = graph.nodes.iter().find(|n| &n.id == id);
        node.and_then(|n| n.ui_meta.as_ref()?.turn_id.clone())
    };
    let node = graph.nodes.iter().find(|n| n.id == req.node_id);
    let template = node.and_then(|n| match &n.kind {
        NodeKind::SubFlow { input_template, .. } => input_template.as_deref(),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Agent { .. }
        | NodeKind::Code { .. }
        | NodeKind::Harness { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. } => None,
    });
    if let Some(template) = template.filter(|t| !t.trim().is_empty()) {
        let brief = render_subflow_input_template(template, &context);
        return with_feedback(brief, req.round_report.as_deref(), req.feedback.as_deref());
    }
    let mut brief = build_default_subflow_input(&graph, &req.node_id, &context, &|_| false);
    let own = step_of(&req.node_id);
    let prompt = PortId::from(ports::HARNESS_IN_PROMPT);
    let in_step = (graph.edges.iter()).any(|e| {
        e.target_node == req.node_id && e.target_port == prompt && step_of(&e.source_node) == own
    });
    let handed = req.brief.trim();
    if own.is_some() && in_step && !handed.is_empty() && handed != context.input.trim() {
        brief.push_str(&format!("\n\nHanded on in this step:\n{}", fenced(handed)));
    }
    with_feedback(brief, req.round_report.as_deref(), req.feedback.as_deref())
}

/// `brief`, then the round's report of a step after the rounds (as it is: it has its heading
/// and fence), then what the loop's check handed back (fenced, under the heading an agent sees
/// it under), at most [`SUBFLOW_INPUT_MAX_CHARS`] characters: the brief gives way first.
fn with_feedback(brief: String, report: Option<&str>, feedback: Option<&str>) -> String {
    let report = report.map(str::trim).filter(|r| !r.is_empty());
    let found = feedback.map(str::trim).filter(|f| !f.is_empty());
    let heading = flow_engine::project_rules::HANDED_BACK_HEADING;
    let report = report.map(|r| format!("\n\n{r}"));
    let found = found.map(|f| format!("\n\n{heading}\n{}", fenced(f)));
    let tail: String = (report.into_iter().chain(found))
        .collect::<String>()
        .chars()
        .take(SUBFLOW_INPUT_MAX_CHARS)
        .collect();
    let room = SUBFLOW_INPUT_MAX_CHARS.saturating_sub(tail.chars().count());
    brief.chars().take(room).chain(tail.chars()).collect()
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
    let mut context = context_snapshot(&session.brief, number, &now, &before);
    context.given = (session.launch_snapshot.as_ref()).and_then(|s| s.given_values.clone());
    Some(context)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_loop_found_follows_the_brief_and_the_brief_gives_way() {
        assert_eq!(with_feedback("Draw it".to_owned(), None, None), "Draw it");
        let heading = flow_engine::project_rules::HANDED_BACK_HEADING;
        let told = with_feedback("Draw it".to_owned(), None, Some(" too dark "));
        assert_eq!(
            told,
            format!("Draw it\n\n{heading}\n{}", fenced("too dark"))
        );
        let long = "x".repeat(SUBFLOW_INPUT_MAX_CHARS);
        let told = with_feedback(long, None, Some("too dark"));
        assert_eq!(told.chars().count(), SUBFLOW_INPUT_MAX_CHARS);
        assert!(told.ends_with(&fenced("too dark")), "{told}");
    }

    #[test]
    fn a_step_after_the_rounds_tells_its_child_the_round_report_after_the_brief() {
        let report = "## The finished work in round 1\nCard K-1 (round 1): A";
        let heading = flow_engine::project_rules::HANDED_BACK_HEADING;
        let told = with_feedback("Sum it up".to_owned(), Some(report), Some("shorter"));
        let want = format!("Sum it up\n\n{report}\n\n{heading}\n{}", fenced("shorter"));
        assert_eq!(told, want);
        let long = "x".repeat(SUBFLOW_INPUT_MAX_CHARS);
        let told = with_feedback(long, Some(report), None);
        assert_eq!(told.chars().count(), SUBFLOW_INPUT_MAX_CHARS);
        assert!(told.ends_with(report), "{told}");
    }
}

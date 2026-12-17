//! Crash recovery, the imperative shell: a clean shutdown keeps each run it stops as a cut run
//! and pauses the sessions it stops; a start reconciles what a stopped daemon left (planned by
//! [`plan_startup_reconciliation`]) before any request, and resumes the stopped sessions only
//! when the restart policy says so; a resumed unit picks up from the run it replaces.

use std::{num::NonZeroU32, path::Path, sync::Arc};

use async_trait::async_trait;
use flow_contracts::{
    Actor, AgentInvocation, AssetKind, AssetStore, CardExecutionState, ContractError,
    ConversationMode, EventStore, FlowValue, HarnessId, HarnessRegistry, NewEvent, NodeId,
    NodeRunStatus, PortId, RunId, SessionEvent, SessionId, SessionStatus, WorkspacePaths,
    now_utc_ms,
    session_runtime::{AfterRestartPolicy, NodeContinuationMode, PauseReason},
};
use flow_engine::{
    coordinator::{CutDetails, CutNode, CutRunProbe, RunCheckpoint},
    session_engine::{
        lifecycle::{Lifecycle, LifecycleRequest, transition},
        recovery::{
            CONTINUATION_PORT, RunningNode, StoredRun, plan_cut_run_continuation,
            plan_startup_reconciliation,
        },
    },
};
use flow_git_cas::GitWorktreeDriver;

use crate::{
    db::{DaemonDb, WorkspaceDb},
    error::DaemonError,
    lock::acquire_dir_lock,
    routes::AppState,
    sessions_routes::open_gates_state,
    settings::settings_file_path,
    workspace_stores::{WorkspaceLookup, WorkspaceStore, WorkspaceStores},
};

/// The hidden ref pinning the commit a cut attempt started from: its patch is taken against it.
fn cut_base_ref(run: &RunId, node: &NodeId, attempt: u32) -> String {
    format!("refs/flows/{run}/{node}/cut_base_{}", attempt.max(1))
}

/// Reads what a cut node leaves to resume from: the CLI session of its latest work invocation
/// and the patch of its work since the attempt started (its own commits included), kept in the
/// workspace's CAS.
pub struct CasCutProbe {
    pub store: Arc<WorkspaceStore>,
}

#[async_trait]
impl CutRunProbe for CasCutProbe {
    async fn cut_details(&self, node: &CutNode) -> CutDetails {
        let db = self.store.db();
        let cli_session_id = (db.latest_work_session(&node.run_id, &node.node_id).await).ok();
        let base = cut_base_ref(&node.run_id, &node.node_id, node.iteration);
        let patch = match (&node.worktree, &node.start_commit) {
            (Some(dir), Some(sha)) => match GitWorktreeDriver::pin_ref(dir, &base, sha).await {
                Ok(()) => GitWorktreeDriver::patch_since(dir, &base).await.ok(),
                Err(_) => GitWorktreeDriver::patch_since(dir, "HEAD").await.ok(),
            },
            (Some(dir), None) => GitWorktreeDriver::patch_since(dir, "HEAD").await.ok(),
            (None, _) => None,
        };
        let mut patch_asset_hash = None;
        if let Some(bytes) = patch.flatten().filter(|b| !b.is_empty()) {
            let name = format!("{}.cut.patch", node.node_id);
            let kind = AssetKind::Code;
            let put = (self.store.asset_store()).put_bytes(
                &bytes,
                &name,
                kind,
                "text/x-diff",
                &node.node_id,
            );
            match put.await {
                Ok(handle) => patch_asset_hash = Some(handle.hash),
                Err(err) => {
                    tracing::warn!(node = %node.node_id, error = %err, "cut patch not kept")
                }
            }
        }
        CutDetails {
            cli_session_id: cli_session_id.flatten(),
            patch_asset_hash,
        }
    }
}

/// Where a unit asked again after `from` was cut, drained or stopped with the app picks up:
/// the nodes `from` finished, and how each node it cut continues.
pub async fn run_checkpoint(
    db: &WorkspaceDb,
    harnesses: &dyn HarnessRegistry,
    sid: &SessionId,
    from: &RunId,
) -> Result<RunCheckpoint, DaemonError> {
    let mut checkpoint = RunCheckpoint::default();
    let nodes = db.get_run_details(from).await?.map(|d| d.nodes);
    for node in nodes.unwrap_or_default() {
        if matches!(
            node.status,
            NodeRunStatus::Succeeded | NodeRunStatus::Skipped
        ) {
            checkpoint.completed.insert(node.node_id.clone(), node);
        }
    }
    let cuts: Vec<_> = (db.list_cut_runs(sid).await?.into_iter())
        .filter(|c| &c.run_id == from)
        .collect();
    for cut in &cuts {
        let provider: Option<String> = sqlx::query_scalar(
            "SELECT json_extract(agent_snapshot_json, '$.provider') FROM invocations
             WHERE run_id = ?1 AND node_id = ?2 AND kind = 'work'
             ORDER BY started_at_utc_ms DESC LIMIT 1",
        )
        .bind(from.as_str())
        .bind(cut.node_id.as_str())
        .fetch_optional(db.pool())
        .await?
        .flatten();
        let backend = provider.and_then(|p| harnesses.get(&HarnessId::new(p)));
        let caps = backend
            .map(|b| b.harness_capabilities())
            .unwrap_or_default();
        let base = cut_base_ref(from, &cut.node_id, cut.attempt.get());
        if let Some(mode) = plan_cut_run_continuation(&cuts, &cut.node_id, &caps, &base) {
            checkpoint.continuations.insert(cut.node_id.clone(), mode);
        }
    }
    Ok(checkpoint)
}

/// Hands a cut node's continuation to its next invocation: it continues the CLI's own
/// conversation, told what happened, or starts afresh with the cut work's patch applied at the
/// top of its worktree.
///
/// # Errors
/// The cut work's patch is gone or no longer applies: the node fails with that reason, in plain
/// words, and never silently starts from scratch.
pub async fn continue_cut_work(
    store: &WorkspaceStore,
    inputs: &std::collections::BTreeMap<PortId, FlowValue>,
    workdir: &Path,
    invocation: &mut AgentInvocation,
) -> Result<(), String> {
    let Some(FlowValue::Json(raw)) = inputs.get(&PortId::from(CONTINUATION_PORT)) else {
        return Ok(());
    };
    match serde_json::from_value::<NodeContinuationMode>(raw.clone()) {
        Ok(NodeContinuationMode::ResumeCliSession {
            cli_session_id,
            recovery_brief,
        }) => {
            // The CLI's own conversation resumes from the new run's worktree, a different folder
            // from where it began. A CLI that cannot find it there exits with its reason and the
            // node fails with it: nothing falls back to a fresh start. (Whether each CLI finds a
            // session across folders is a real-CLI check the orchestrator tracks.)
            invocation.prompt = recovery_brief;
            invocation.resume_session_id = Some(cli_session_id.clone());
            invocation.conversation = ConversationMode::Resume {
                conversation_id: cli_session_id,
            };
        }
        Ok(NodeContinuationMode::ReplayFromPatch {
            patch_asset_hash, ..
        }) => {
            const LOST: &str = "The work cut when the app stopped";
            let blob = (store.asset_store().blob_path(&patch_asset_hash))
                .map_err(|_| format!("{LOST} is no longer saved, so it cannot continue"))?;
            GitWorktreeDriver::apply_patch(workdir, &blob)
                .await
                .map_err(|err| format!("{LOST} no longer applies: {}", git_reason(&err)))?;
        }
        Err(err) => tracing::warn!(error = %err, "unreadable continuation"),
    }
    Ok(())
}

/// Git's own words, without the error's prefix.
fn git_reason(err: &ContractError) -> String {
    if let ContractError::Git(reason) = err {
        return reason.clone();
    }
    err.to_string()
}

/// A clean shutdown, once its runs are cut: every session still running or pausing in an open
/// workspace is paused for the restart and listed on the recovery banner.
pub async fn pause_sessions_for_shutdown(workspaces: &WorkspaceStores) {
    for store in workspaces.open_stores_snapshot().await {
        if !store.is_writable() {
            continue;
        }
        if let Err(err) = reconcile(store.db(), false).await {
            let root = store.paths().workspace_root.display();
            tracing::warn!(workspace = %root, error = %err, "sessions not paused at shutdown");
        }
    }
}

/// The start-up step before the interrupted checkpoints are failed: in each known workspace the
/// runs a stopped daemon left going keep their running nodes as cut runs, and the sessions it
/// left running or pausing are paused for the restart.
pub async fn reconcile_at_boot(daemon_db: &DaemonDb, workspaces: &WorkspaceStores) {
    let Ok(known) = daemon_db.list_workspaces().await else {
        return;
    };
    for entry in known {
        let Ok(WorkspaceLookup::Open(store)) = workspaces.lookup(&entry.root_path).await else {
            continue;
        };
        let paths = store.paths().clone();
        drop(store);
        workspaces.evict(&paths.workspace_root).await;
        if let Err(err) = reconcile_once(&paths).await {
            let root = paths.workspace_root.display();
            tracing::warn!(workspace = %root, error = %err, "workspace not reconciled");
        }
    }
}

async fn reconcile_once(paths: &WorkspacePaths) -> Result<(), DaemonError> {
    let lock_dir = paths.root.clone();
    let lock = tokio::task::spawn_blocking(move || acquire_dir_lock(&lock_dir))
        .await
        .map_err(|err| DaemonError::Internal(format!("workspace lock task failed: {err}")))??;
    let done = match WorkspaceDb::connect(&paths.store_db).await {
        Ok(db) => {
            let done = reconcile(&db, true).await;
            db.pool().close().await;
            done
        }
        Err(err) => Err(err),
    };
    lock.release();
    done
}

/// Applies the reconciliation plan to one store; `with_runs` also reads the runs its
/// sessions' checkpoints left running, to keep their running nodes as cut runs.
async fn reconcile(db: &WorkspaceDb, with_runs: bool) -> Result<(), DaemonError> {
    let sessions = db.list_sessions(None).await?;
    let lifecycles: Vec<_> = (sessions.iter())
        .map(|s| {
            let lifecycle = Lifecycle {
                status: s.status,
                pause_reason: s.pause_reason.clone(),
                finishing_runs: s.finishing_runs_count.unwrap_or(0),
            };
            (s.id.clone(), lifecycle)
        })
        .collect();
    let mut runs = Vec::new();
    for session in sessions.iter().filter(|_| with_runs) {
        let cut_runs = db.list_cut_runs(&session.id).await?;
        for cp in db.list_checkpoints(&session.id).await? {
            let Some(run_id) = cp
                .run_id
                .filter(|_| cp.state == CardExecutionState::Running)
            else {
                continue;
            };
            let Some(details) = db.get_run_details(&run_id).await? else {
                continue;
            };
            let mut running_nodes = Vec::new();
            for node in details.nodes {
                if node.status != NodeRunStatus::Running {
                    continue;
                }
                let cli = db.latest_work_session(&run_id, &node.node_id).await?;
                running_nodes.push(RunningNode {
                    attempt: NonZeroU32::new(node.iteration).unwrap_or(NonZeroU32::MIN),
                    node_id: node.node_id,
                    details: CutDetails {
                        cli_session_id: cli,
                        patch_asset_hash: None,
                    },
                });
            }
            runs.push(StoredRun {
                session_id: session.id.clone(),
                status: details.summary.status,
                cut_runs: cut_runs
                    .iter()
                    .filter(|c| c.run_id == run_id)
                    .cloned()
                    .collect(),
                run_id,
                running_nodes,
            });
        }
    }
    let now = now_utc_ms();
    let plan = plan_startup_reconciliation(&lifecycles, &runs, now);
    for cut in &plan.cut_runs {
        db.save_cut_run(cut).await?;
    }
    for (sid, next) in &plan.paused_sessions {
        let Some(mut session) = db.get_session(sid, None).await? else {
            continue;
        };
        let read = session.updated_at_utc_ms;
        // A pause the person asked for stays theirs: only a running session is paused for the
        // restart, listed on the banner and resumed by the restart policy.
        let reason = match (session.status, session.pause_reason.take()) {
            (SessionStatus::Pausing, Some(theirs)) => theirs,
            _ => next.pause_reason.clone().unwrap_or(PauseReason::Restart),
        };
        session.status = next.status;
        session.pause_reason = Some(reason.clone());
        (session.paused_at_utc_ms, session.finishing_runs_count) = (Some(now), None);
        session.updated_at_utc_ms = now;
        db.update_session(&session, read).await?;
        let paused = SessionEvent::SessionPaused {
            reason: reason.clone(),
        };
        (db.event_store())
            .append(NewEvent::session(sid.clone(), None, paused))
            .await?;
        if reason != PauseReason::Restart {
            continue;
        }
        sqlx::query(
            "INSERT INTO recovery_notices (session_id, pause_reason_json, stopped_at_utc_ms,
                triggers_suspended, resolved_at_utc_ms) VALUES (?1, ?2, ?3, 1, NULL)
             ON CONFLICT(session_id) DO UPDATE SET pause_reason_json = excluded.pause_reason_json,
                stopped_at_utc_ms = excluded.stopped_at_utc_ms, triggers_suspended = 1,
                resolved_at_utc_ms = NULL",
        )
        .bind(sid.as_str())
        .bind(serde_json::to_string(&reason)?)
        .bind(now)
        .execute(db.pool())
        .await?;
    }
    Ok(())
}

/// After the start: when the app settings say [`AfterRestartPolicy::AutoResume`], every
/// session a restart paused and the banner still lists resumes on its own. Otherwise nothing
/// starts before the person resumes.
pub async fn auto_resume_at_boot(state: &AppState) {
    let raw = tokio::fs::read_to_string(settings_file_path(&state.data_dir)).await;
    let settings = raw
        .ok()
        .and_then(|r| serde_json::from_str::<flow_contracts::AppSettings>(&r).ok());
    let policy = settings.and_then(|s| s.after_restart).unwrap_or_default();
    if policy != AfterRestartPolicy::AutoResume {
        return;
    }
    let Ok(known) = state.db.list_workspaces().await else {
        return;
    };
    for entry in known {
        // Read-only first: only a workspace with a stopped session is opened for writing.
        let Ok(WorkspaceLookup::Open(read)) = state.workspaces.lookup(&entry.root_path).await
        else {
            continue;
        };
        let open: Result<Vec<String>, _> = sqlx::query_scalar(
            "SELECT session_id FROM recovery_notices WHERE resolved_at_utc_ms IS NULL",
        )
        .fetch_all(read.db().pool())
        .await;
        drop(read);
        let open = open.unwrap_or_default();
        if open.is_empty() {
            continue;
        }
        let Ok(store) = state.workspaces.open(&entry.root_path).await else {
            continue;
        };
        for sid in open.into_iter().map(SessionId::new) {
            if let Err(err) = resume(state, &store, &sid).await {
                tracing::warn!(session = %sid, error = %err, "session not resumed after restart");
            }
        }
    }
}

async fn resume(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    sid: &SessionId,
) -> Result<(), DaemonError> {
    let db = store.db();
    let Some(mut session) = db.get_session(sid, None).await? else {
        return Ok(());
    };
    if session.status != SessionStatus::Paused || session.pause_reason != Some(PauseReason::Restart)
    {
        return Ok(());
    }
    let read = session.updated_at_utc_ms;
    let current = Lifecycle {
        status: session.status,
        pause_reason: session.pause_reason.clone(),
        finishing_runs: 0,
    };
    // The same reading as the person's resume: a session waiting at a gate goes back to it.
    let gates = open_gates_state(db, sid).await?;
    let next = transition(&current, &LifecycleRequest::Resume, &gates)
        .map_err(|err| DaemonError::Internal(format!("{err:?}")))?;
    let now = now_utc_ms();
    (session.status, session.pause_reason) = (next.status, next.pause_reason);
    (session.paused_at_utc_ms, session.updated_at_utc_ms) = (None, now);
    db.update_session(&session, read).await?;
    let resumed = SessionEvent::SessionResumed { by: Actor::System };
    (db.event_store())
        .append(NewEvent::session(sid.clone(), None, resumed))
        .await?;
    sqlx::query("UPDATE recovery_notices SET resolved_at_utc_ms = ?1 WHERE session_id = ?2")
        .bind(now)
        .bind(sid.as_str())
        .execute(db.pool())
        .await?;
    let runs = Arc::clone(&state.run_manager);
    (state.session_drivers)
        .ensure(Arc::clone(store), runs, sid.clone())
        .await;
    Ok(())
}

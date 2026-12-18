//! Crash recovery, the imperative shell: a clean shutdown keeps each run it stops as a cut run
//! and pauses the sessions it stops; a start reconciles what a stopped daemon left (planned by
//! [`plan_startup_reconciliation`]) before any request, and resumes the stopped sessions only
//! when the restart policy says so; a resumed unit picks up from the run it replaces.

use std::{
    collections::BTreeSet,
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    Actor, AgentInvocation, AssetKind, AssetStore, CardExecutionState, ContractError,
    ConversationMode, EventStore, FlowValue, GateKind, NewEvent, NodeId, NodeRunStatus, PortId,
    RunId, SessionEvent, SessionId, SessionStatus, WorkspacePaths, now_utc_ms,
    session_runtime::{
        AfterRestartPolicy, GeneralSettings, NodeContinuationMode, PauseReason,
        RecoveryBannerSummary, StoppedSessionNotice,
    },
};
use flow_engine::{
    coordinator::{CutDetails, CutNode, CutRunProbe, RunCheckpoint},
    session_engine::{
        lifecycle::{Lifecycle, LifecycleRequest, keep_block, transition},
        recovery::{
            CONTINUATION_PORT, RunningNode, StoredRun, plan_cut_run_continuation,
            plan_startup_reconciliation,
        },
    },
};
use flow_git_cas::GitWorktreeDriver;
use serde_json::{Map, Value};

use crate::{
    db::{DaemonDb, WorkspaceDb},
    definitions::atomic_write_file,
    error::{DaemonError, Spec002ApiError},
    lock::acquire_dir_lock,
    routes::AppState,
    sessions_routes::{open_gates_state, wake_driver},
    settings::settings_file_path,
    workspace_stores::{WorkspaceLookup, WorkspaceStore, WorkspaceStores},
};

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
        // Taken against the commit the attempt started from, so its own commits are kept; that
        // commit stays reachable through the run's refs, so no ref is pinned for it.
        let patch = match &node.worktree {
            Some(dir) => {
                let base = node.start_commit.as_deref().unwrap_or("HEAD");
                GitWorktreeDriver::patch_since(dir, base).await.ok()
            }
            None => None,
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
/// the nodes `from` finished, and how each node it cut continues; with the cut nodes that
/// start again from the beginning, having kept no work to carry over.
pub async fn run_checkpoint(
    db: &WorkspaceDb,
    sid: &SessionId,
    from: &RunId,
) -> Result<(RunCheckpoint, Vec<NodeId>), DaemonError> {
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
    let mut fresh = Vec::new();
    for cut in &cuts {
        // The replay starts from what `from` finished, seeded into the new run.
        match plan_cut_run_continuation(&cuts, &cut.node_id, from.as_str()) {
            Some(mode) => {
                checkpoint.continuations.insert(cut.node_id.clone(), mode);
            }
            None if !fresh.contains(&cut.node_id) => fresh.push(cut.node_id.clone()),
            None => {}
        }
    }
    Ok((checkpoint, fresh))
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
    // Sessions with a unit still running that is not only waiting at a review gate: a card or
    // turn working beside the one that waits for the person.
    let mut working = BTreeSet::new();
    let gates = db.list_gates(None).await?;
    let at_gate = |run_id: &RunId| {
        (gates.iter()).any(|(g, open)| {
            *open && g.kind == GateKind::NodeHumanReview && g.run_id.as_ref() == Some(run_id)
        })
    };
    for session in &sessions {
        let cut_runs = db.list_cut_runs(&session.id).await?;
        for cp in db.list_checkpoints(&session.id).await? {
            let Some(run_id) = cp
                .run_id
                .filter(|_| cp.state == CardExecutionState::Running)
            else {
                continue;
            };
            if !at_gate(&run_id) {
                working.insert(session.id.clone());
            }
            if !with_runs {
                continue;
            }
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
    let plan = plan_startup_reconciliation(&lifecycles, &working, &runs, now);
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
        if reason == PauseReason::Restart {
            record_notice(db, sid, &reason, now).await?;
        }
    }
    Ok(())
}

/// Lists `sid` on the recovery banner, stopped at `now` for `reason`, its triggers held back.
pub(crate) async fn record_notice(
    db: &WorkspaceDb,
    sid: &SessionId,
    reason: &PauseReason,
    now: i64,
) -> Result<(), DaemonError> {
    sqlx::query(
        "INSERT INTO recovery_notices (session_id, pause_reason_json, stopped_at_utc_ms,
                triggers_suspended, resolved_at_utc_ms) VALUES (?1, ?2, ?3, 1, NULL)
             ON CONFLICT(session_id) DO UPDATE SET pause_reason_json = excluded.pause_reason_json,
                stopped_at_utc_ms = excluded.stopped_at_utc_ms, triggers_suspended = 1,
                resolved_at_utc_ms = NULL",
    )
    .bind(sid.as_str())
    .bind(serde_json::to_string(reason)?)
    .bind(now)
    .execute(db.pool())
    .await?;
    Ok(())
}

/// Whether the banner lists a session paused for `reason` and resume-all resumes it: a restart
/// or an emergency stop paused it, never the person.
fn listed_reason(reason: Option<&PauseReason>) -> bool {
    matches!(
        reason,
        Some(PauseReason::Restart | PauseReason::EmergencyStop)
    )
}

/// A session the banner lists: paused for the restart or by an emergency stop, its notice
/// neither resolved nor dismissed. A session the person paused is never listed.
struct Stopped {
    root: PathBuf,
    notice: StoppedSessionNotice,
    triggers_suspended: bool,
    after_restart: Option<AfterRestartPolicy>,
}

/// Reads the listed sessions of every known workspace, each store read-only.
async fn list_stopped(state: &AppState) -> Vec<Stopped> {
    let mut listed = Vec::new();
    let Ok(known) = state.db.list_workspaces().await else {
        return listed;
    };
    for entry in known {
        let Ok(WorkspaceLookup::Open(store)) = state.workspaces.lookup(&entry.root_path).await
        else {
            continue;
        };
        let rows: Vec<(String, i64, bool)> = sqlx::query_as(
            "SELECT session_id, stopped_at_utc_ms, triggers_suspended FROM recovery_notices
             WHERE resolved_at_utc_ms IS NULL ORDER BY stopped_at_utc_ms, session_id",
        )
        .fetch_all(store.db().pool())
        .await
        .unwrap_or_default();
        for (sid, stopped_at_utc_ms, triggers_suspended) in rows {
            let sid = SessionId::new(sid);
            let Ok(Some(session)) = store.db().get_session(&sid, None).await else {
                continue;
            };
            let Some(pause_reason) = session.pause_reason.clone().filter(|_| {
                session.status == SessionStatus::Paused
                    && listed_reason(session.pause_reason.as_ref())
            }) else {
                continue;
            };
            listed.push(Stopped {
                root: entry.root_path.clone(),
                notice: StoppedSessionNotice {
                    session_id: sid,
                    title: session.title,
                    pause_reason,
                    stopped_at_utc_ms,
                    workspace: Some(entry.name.clone()),
                },
                triggers_suspended,
                after_restart: session.after_restart,
            });
        }
    }
    listed
}

/// What the banner shows now: its listed sessions, and whether triggers are held back by them
/// or by an emergency stop.
pub(crate) async fn banner(state: &AppState) -> RecoveryBannerSummary {
    let held = state.emergency_stop.triggers_suspended();
    banner_of(list_stopped(state).await, held)
}

fn banner_of(listed: Vec<Stopped>, held: bool) -> RecoveryBannerSummary {
    let triggers_suspended = held || listed.iter().any(|s| s.triggers_suspended);
    let sessions = listed.into_iter().map(|s| s.notice).collect();
    RecoveryBannerSummary {
        sessions,
        triggers_suspended,
    }
}

/// Resumes each of `listed`, opening its workspace for writing; one that cannot resume stays
/// listed.
async fn resume_each(state: &AppState, by: Actor, listed: &[Stopped]) {
    for stopped in listed {
        let sid = &stopped.notice.session_id;
        let resumed = match state.workspaces.open(&stopped.root).await {
            Ok(store) => resume(state, &store, sid, by.clone()).await,
            Err(err) => Err(err),
        };
        if let Err(err) = resumed {
            tracing::warn!(session = %sid, error = %err, "session not resumed after restart");
        }
    }
}

/// After the start: each session the restart paused whose own `after_restart`, else the
/// app's, says [`AfterRestartPolicy::AutoResume`] resumes on its own. The others, and every
/// session an emergency stop paused, wait for the person.
pub async fn auto_resume_at_boot(state: &AppState) {
    let app = app_policy(&state.data_dir).await;
    let auto: Vec<_> = (list_stopped(state).await.into_iter())
        .filter(|s| s.notice.pause_reason == PauseReason::Restart)
        .filter(|s| s.after_restart.unwrap_or(app) == AfterRestartPolicy::AutoResume)
        .collect();
    // The look opened stores read-only: only a workspace with a session to resume stays open.
    for entry in state.db.list_workspaces().await.unwrap_or_default() {
        if !auto.iter().any(|s| s.root == entry.root_path) {
            state.workspaces.evict(&entry.root_path).await;
        }
    }
    resume_each(state, Actor::System, &auto).await;
}

async fn app_policy(data_dir: &Path) -> AfterRestartPolicy {
    let raw = tokio::fs::read_to_string(settings_file_path(data_dir)).await;
    let settings = raw
        .ok()
        .and_then(|r| serde_json::from_str::<flow_contracts::AppSettings>(&r).ok());
    settings.and_then(|s| s.after_restart).unwrap_or_default()
}

/// The same resume as the person's, under the same lock: a session waiting at a gate goes back
/// to it, and its driver is woken.
async fn resume(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    sid: &SessionId,
    by: Actor,
) -> Result<(), DaemonError> {
    let db = store.db();
    let lock = state.session_drivers.control(sid);
    let held = lock.lock().await;
    let Some(mut session) = db.get_session(sid, None).await? else {
        return Ok(());
    };
    if session.status != SessionStatus::Paused || !listed_reason(session.pause_reason.as_ref()) {
        return Ok(());
    }
    let read = session.updated_at_utc_ms;
    let current = Lifecycle {
        status: session.status,
        pause_reason: session.pause_reason.clone(),
        finishing_runs: 0,
    };
    let gates = open_gates_state(db, sid).await?;
    let next = transition(&current, &LifecycleRequest::Resume, &gates)
        .map_err(|err| DaemonError::Internal(format!("{err:?}")))?;
    let next = keep_block(
        next,
        session.blocked_by.as_ref().is_some_and(|b| !b.is_empty()),
    );
    let now = now_utc_ms();
    (session.status, session.pause_reason) = (next.status, next.pause_reason);
    (session.paused_at_utc_ms, session.updated_at_utc_ms) = (None, now);
    db.update_session(&session, read).await?;
    let resumed = SessionEvent::SessionResumed { by };
    (db.event_store())
        .append(NewEvent::session(sid.clone(), None, resumed))
        .await?;
    resolve_notice(db, sid, now).await?;
    drop(held);
    wake_driver(state, store, sid).await;
    Ok(())
}

async fn resolve_notice(db: &WorkspaceDb, sid: &SessionId, now: i64) -> Result<(), DaemonError> {
    sqlx::query("UPDATE recovery_notices SET resolved_at_utc_ms = ?1 WHERE session_id = ?2")
        .bind(now)
        .bind(sid.as_str())
        .execute(db.pool())
        .await?;
    Ok(())
}

/// The recovery banner and the general settings, nested under `/api`.
pub fn recovery_router() -> Router<AppState> {
    Router::new()
        .route("/recovery/banner", get(get_banner))
        .route("/recovery/resume-all", post(resume_all))
        .route("/recovery/dismiss", post(dismiss))
        .route(
            "/settings/general",
            get(get_general_settings).patch(patch_general_settings),
        )
}

async fn get_banner(State(state): State<AppState>) -> Json<RecoveryBannerSummary> {
    Json(banner(&state).await)
}

/// Resumes every listed session as the person's resume would, and answers 202 with what the
/// banner still lists.
async fn resume_all(State(state): State<AppState>) -> (StatusCode, Json<RecoveryBannerSummary>) {
    resume_each(&state, Actor::User, &list_stopped(&state).await).await;
    let left = banner(&state).await;
    (StatusCode::ACCEPTED, Json(left))
}

/// Hides the strip: the listed notices are resolved, and no session status changes.
async fn dismiss(
    State(state): State<AppState>,
) -> Result<Json<RecoveryBannerSummary>, Spec002ApiError> {
    let now = now_utc_ms();
    for stopped in list_stopped(&state).await {
        let store = state.workspaces.open(&stopped.root).await?;
        resolve_notice(store.db(), &stopped.notice.session_id, now).await?;
    }
    Ok(Json(banner(&state).await))
}

/// Turns triggers on again until the next emergency stop: no listed session holds them back
/// any more.
pub(crate) async fn release_triggers(state: &AppState) -> Result<(), DaemonError> {
    state.emergency_stop.resume_triggers(&state.db).await?;
    for stopped in list_stopped(state).await {
        let store = state.workspaces.open(&stopped.root).await?;
        sqlx::query("UPDATE recovery_notices SET triggers_suspended = 0 WHERE session_id = ?1")
            .bind(stopped.notice.session_id.as_str())
            .execute(store.db().pool())
            .await?;
    }
    Ok(())
}

async fn get_general_settings(State(state): State<AppState>) -> Json<GeneralSettings> {
    let after_restart_policy = app_policy(&state.data_dir).await;
    Json(GeneralSettings {
        after_restart_policy,
    })
}

/// Writes `after_restart` into the app settings file, keeping every other key.
async fn patch_general_settings(
    State(state): State<AppState>,
    Json(general): Json<GeneralSettings>,
) -> Result<Json<GeneralSettings>, Spec002ApiError> {
    // One settings write at a time, so a concurrent change of the caps is not lost.
    let _writing = state.settings_writes.lock().await;
    let path = settings_file_path(&state.data_dir);
    let internal = |err: &dyn std::fmt::Display| {
        Spec002ApiError::internal(format!("Settings not saved: {err}"))
    };
    let mut settings = match tokio::fs::read_to_string(&path).await {
        Ok(raw) => serde_json::from_str::<Map<String, Value>>(&raw).map_err(|e| internal(&e))?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(err) => return Err(internal(&err)),
    };
    let policy = serde_json::to_value(general.after_restart_policy).map_err(|e| internal(&e))?;
    settings.insert("after_restart".to_owned(), policy);
    // The keys kept from the existing file are written again: a secret someone put there by
    // hand must not be stored a second time by the app (hard constraint 2).
    let settings = Value::Object(settings);
    crate::secret_scan::ensure_no_secret(&settings)?;
    let pretty = serde_json::to_string_pretty(&settings).map_err(|e| internal(&e))?;
    (atomic_write_file(&path, &format!("{pretty}\n")).await).map_err(|e| internal(&e))?;
    Ok(Json(general))
}

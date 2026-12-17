//! The emergency stop, the imperative shell: one request halts every part of the app that
//! registered an [`EmergencyStopHook`], all at once and within [`STOP_DEADLINE`], and holds
//! triggers back until the person turns them on again. Sessions stop through the person's own
//! stop now and wait, paused, on the recovery banner.

use std::{
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{Json, Router, extract::State, routing::post};
use flow_contracts::{
    ContractError, ContractResult, EmergencyStopCounts, Session, SessionId, SessionStatus,
    now_utc_ms,
    session_runtime::{EmergencyStopReport, PauseReason, RecoveryBannerSummary},
    traits::EmergencyStopHook,
};
use futures_util::future::join_all;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{
    error::Spec002ApiError, recovery, routes::AppState, sessions_routes::stop_session_now_as,
    workspace_stores::WorkspaceStore,
};

/// How long the stop may take before it answers; a part still stopping then is named in the
/// answer and keeps stopping.
pub const STOP_DEADLINE: Duration = Duration::from_millis(5000);

/// The file in the data folder where a running daemon writes its own address, for
/// `flow-daemon stop`. Removed at a clean shutdown.
pub const ORIGIN_FILE_NAME: &str = ".daemon.origin";

/// Makes a part's hook over the app's state when a stop begins, so no hook kept in the state
/// keeps that state alive.
type HookFactory = Arc<dyn Fn(&AppState) -> Arc<dyn EmergencyStopHook> + Send + Sync>;

/// The registered parts the stop halts, and the app-wide hold on triggers.
#[derive(Default)]
pub struct EmergencyStopCoordinator {
    hooks: Mutex<Vec<HookFactory>>,
    triggers_suspended: AtomicBool,
}

impl EmergencyStopCoordinator {
    pub fn register(
        &self,
        hook: impl Fn(&AppState) -> Arc<dyn EmergencyStopHook> + Send + Sync + 'static,
    ) {
        let mut hooks = self.hooks.lock().unwrap_or_else(PoisonError::into_inner);
        hooks.push(Arc::new(hook));
    }

    /// Whether triggers are held back since the last emergency stop.
    pub fn triggers_suspended(&self) -> bool {
        self.triggers_suspended.load(Ordering::SeqCst)
    }

    pub fn resume_triggers(&self) {
        self.triggers_suspended.store(false, Ordering::SeqCst);
    }

    /// Holds triggers back, then runs every hook at once and answers by the deadline with what
    /// they ended; a hook still running (or failed) is named in `unfinished_hooks`.
    pub async fn stop(&self, state: &AppState) -> EmergencyStopReport {
        let started = Instant::now();
        self.triggers_suspended.store(true, Ordering::SeqCst);
        let deadline = started + STOP_DEADLINE;
        let hooks = self
            .hooks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        // Each hook runs in its own task, so one past the deadline keeps stopping on its own.
        let tasks: Vec<_> = (hooks.iter())
            .map(|make| {
                let hook = make(state);
                let name = hook.name();
                (
                    name,
                    tokio::spawn(async move { hook.stop_within(deadline).await }),
                )
            })
            .collect();
        let due = tokio::time::Instant::from_std(deadline);
        let (mut stopped, mut cut, mut unfinished) = (Vec::new(), 0_u32, Vec::new());
        for (name, task) in tasks {
            match tokio::time::timeout_at(due, task).await {
                Ok(Ok(Ok(counts))) => {
                    stopped.extend(counts.stopped_session_ids);
                    cut = cut.saturating_add(counts.cut_run_count);
                }
                Ok(Ok(Err(err))) => {
                    tracing::warn!(hook = name, error = %err, "emergency stop part failed");
                    unfinished.push(name.to_owned());
                }
                Ok(Err(err)) => {
                    tracing::warn!(hook = name, error = %err, "emergency stop part failed");
                    unfinished.push(name.to_owned());
                }
                Err(_) => unfinished.push(name.to_owned()),
            }
        }
        EmergencyStopReport {
            stopped_session_ids: stopped,
            cut_run_count: cut,
            triggers_suspended: true,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            stopped_at_utc_ms: now_utc_ms(),
            workspace_root: None,
            unfinished_hooks: (!unfinished.is_empty()).then_some(unfinished),
        }
    }
}

/// Every session advancing in an open workspace: its runs are cut by stop now (each CLI's
/// process group ends and the cut work runs again on resume), and it waits paused on the
/// recovery banner. A pause the person or a limit asked for keeps its own reason.
pub struct SessionsStopHook {
    pub state: AppState,
}

#[async_trait]
impl EmergencyStopHook for SessionsStopHook {
    fn name(&self) -> &'static str {
        "sessions"
    }

    async fn stop_within(&self, _deadline: Instant) -> ContractResult<EmergencyStopCounts> {
        let mut stops = Vec::new();
        for store in self.state.workspaces.open_stores_snapshot().await {
            if !store.is_writable() {
                continue;
            }
            let sessions = (store.db().list_sessions(None).await)
                .map_err(|err| ContractError::Other(err.to_string()))?;
            for session in sessions.into_iter().filter(advancing) {
                stops.push(self.stop_one(Arc::clone(&store), session));
            }
        }
        let mut counts = EmergencyStopCounts::default();
        for (sid, cut) in join_all(stops).await.into_iter().flatten() {
            counts.stopped_session_ids.push(sid);
            counts.cut_run_count = counts.cut_run_count.saturating_add(cut);
        }
        Ok(counts)
    }
}

impl SessionsStopHook {
    async fn stop_one(
        &self,
        store: Arc<WorkspaceStore>,
        session: Session,
    ) -> Option<(SessionId, u32)> {
        let sid = session.id;
        let reason = match (session.status, session.pause_reason) {
            (SessionStatus::Pausing, Some(theirs)) => theirs,
            _ => PauseReason::EmergencyStop,
        };
        let runs = self.state.run_manager.session_runs(&sid).await.len();
        let stopped = stop_session_now_as(&self.state, sid.clone(), reason.clone()).await;
        if let Err(err) = stopped {
            tracing::warn!(session = %sid, error = %err.0.detail, "session not stopped");
            return None;
        }
        if reason == PauseReason::EmergencyStop
            && let Err(err) = recovery::record_notice(store.db(), &sid, &reason, now_utc_ms()).await
        {
            tracing::warn!(session = %sid, error = %err, "stopped session not listed");
        }
        Some((sid, u32::try_from(runs).unwrap_or(u32::MAX)))
    }
}

const fn advancing(session: &Session) -> bool {
    match session.status {
        SessionStatus::Running
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Pausing => true,
        SessionStatus::Paused
        | SessionStatus::Completed
        | SessionStatus::Failed
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Cancelled => false,
    }
}

/// `POST /emergency-stop` and `POST /emergency-stop/resume-triggers`, nested under `/api`.
pub fn emergency_stop_router() -> Router<AppState> {
    Router::new()
        .route("/emergency-stop", post(emergency_stop))
        .route("/emergency-stop/resume-triggers", post(resume_triggers))
}

async fn emergency_stop(State(state): State<AppState>) -> Json<EmergencyStopReport> {
    Json(state.emergency_stop.stop(&state).await)
}

async fn resume_triggers(
    State(state): State<AppState>,
) -> Result<Json<RecoveryBannerSummary>, Spec002ApiError> {
    recovery::release_triggers(&state).await?;
    Ok(Json(recovery::banner(&state).await))
}

/// `flow-daemon stop`: asks the daemon running over `data_dir` to stop everything, at the
/// address it wrote there, and answers with its report.
///
/// # Errors
/// No daemon runs over `data_dir`, or it did not accept the stop: the reason in plain words.
pub async fn request_stop(data_dir: &Path) -> Result<String, String> {
    let not_running = || {
        format!(
            "No Prometheon daemon is running for '{}'",
            data_dir.display()
        )
    };
    let origin = tokio::fs::read_to_string(data_dir.join(ORIGIN_FILE_NAME))
        .await
        .map_err(|_| not_running())?;
    let origin = origin.trim();
    let authority = origin.strip_prefix("http://").ok_or_else(not_running)?;
    let mut stream =
        (tokio::net::TcpStream::connect(authority).await).map_err(|_| not_running())?;
    let request = format!(
        "POST /api/emergency-stop HTTP/1.1\r\nHost: {authority}\r\nOrigin: {origin}\r\n\
         Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let failed = |err: std::io::Error| format!("The stop did not reach the daemon: {err}");
    stream.write_all(request.as_bytes()).await.map_err(failed)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.map_err(failed)?;
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .unwrap_or((answer.as_str(), ""));
    if head.split_whitespace().nth(1) == Some("200") {
        Ok(body.to_owned())
    } else {
        Err(format!(
            "The daemon refused the stop: {}",
            head.lines().next().unwrap_or("")
        ))
    }
}

//! The emergency stop, the imperative shell: one request halts every part of the app that
//! registered an [`EmergencyStopHook`], all at once and within [`STOP_DEADLINE`], and holds
//! triggers back until the person turns them on again. Sessions stop through the person's own
//! stop now and wait, paused, on the recovery banner.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{Json, Router, extract::State, routing::post};
use flow_contracts::{
    ContractError, ContractResult, EmergencyStopCounts, SessionId, SessionStatus, now_utc_ms,
    session_runtime::{EmergencyStopReport, PauseReason, RecoveryBannerSummary},
    traits::EmergencyStopHook,
};
use flow_harnesses::is_process_alive;
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Notify, OwnedRwLockReadGuard, RwLock},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use crate::{
    error::Spec002ApiError, lock::LOCK_OWNER_FILE_NAME, recovery, routes::AppState,
    sessions_routes::stop_session_now_as, settings, workspace_stores::WorkspaceStore,
};

/// The row of `app_holds` (state.db) that keeps the hold when the settings file cannot (and
/// where a daemon before the settings file kept it); moved into the settings file at boot.
const LEGACY_TRIGGERS_HOLD: &str = "triggers";

/// How long the stop may take before it answers; a part still stopping then is named in the
/// answer and keeps stopping.
pub const STOP_DEADLINE: Duration = Duration::from_millis(5000);

/// How long `flow-daemon stop` waits to connect and to send; the answer may take the stop's
/// deadline on top.
const CLI_STEP: Duration = Duration::from_secs(2);

/// Makes a part's hook over the app's state when a stop begins, so no hook kept in the state
/// keeps that state alive.
type HookFactory = Arc<dyn Fn(&AppState) -> Arc<dyn EmergencyStopHook> + Send + Sync>;

/// Guards an in-flight run or session-driver registration against a concurrent emergency stop.
///
/// While held, [`EmergencyStopCoordinator::stop`] waits at its launch barrier before snapshotting
/// active runs and sessions so a launch that already passed the check is never missed.
pub struct LaunchGuard {
    _guard: OwnedRwLockReadGuard<()>,
}

/// Blocks new runs, session drivers, and loose CLIs for as long as it is held (used by both
/// [`EmergencyStopCoordinator::stop`] and daemon shutdown).
pub(crate) struct LaunchBlockGuard {
    _stopping: Stopping,
}

/// The registered parts the stop halts, the CLIs that run outside any run, and the app-wide
/// hold on triggers.
#[derive(Default)]
pub struct EmergencyStopCoordinator {
    hooks: Mutex<Vec<HookFactory>>,
    triggers_suspended: AtomicBool,
    loose_clis: Arc<LooseClis>,
    /// Synchronizes new run/driver registration against [`Self::stop`]'s hook snapshot.
    launch_gate: Arc<RwLock<()>>,
}

impl EmergencyStopCoordinator {
    pub fn register(
        &self,
        hook: impl Fn(&AppState) -> Arc<dyn EmergencyStopHook> + Send + Sync + 'static,
    ) {
        let mut hooks = crate::lock::lock_mutex(&self.hooks);
        hooks.push(Arc::new(hook));
    }

    /// The CLIs started outside any run (Builder chat turns, limit probes): each registers its
    /// cancel handle here, so the stop ends it.
    pub fn loose_clis(&self) -> Arc<LooseClis> {
        Arc::clone(&self.loose_clis)
    }

    /// Whether an emergency stop or daemon shutdown launch block is currently active.
    #[must_use]
    pub fn is_stopping(&self) -> bool {
        self.loose_clis.is_stopping()
    }

    /// Enters the short critical section where a new run or session driver registers itself.
    /// Returns `None` while an emergency stop or shutdown launch block is active.
    #[must_use]
    pub fn try_enter_launch(&self) -> Option<LaunchGuard> {
        let guard = Arc::clone(&self.launch_gate).try_read_owned().ok()?;
        if self.is_stopping() {
            return None;
        }
        Some(LaunchGuard { _guard: guard })
    }

    /// Blocks new launches (runs, session drivers, and loose CLIs) until the returned guard drops.
    #[must_use]
    pub(crate) fn block_launches(&self) -> LaunchBlockGuard {
        LaunchBlockGuard {
            _stopping: self.loose_clis.stopping(),
        }
    }

    /// Whether triggers are held back since the last emergency stop.
    pub fn triggers_suspended(&self) -> bool {
        self.triggers_suspended.load(Ordering::SeqCst)
    }

    /// Takes back the hold a stopped daemon left: called at boot, before any trigger can fire.
    /// The settings file keeps it; a hold kept in the app's state (by an older daemon, or by a
    /// stop that could not write the settings file) is moved there, and stays where it is while
    /// it cannot be. A settings file that cannot be read keeps triggers held back.
    pub async fn restore(&self, state: &AppState) {
        let _writing = state.settings_writes.lock().await;
        let read = settings::read_triggers_hold(&state.data_dir).await;
        if let Err(err) = &read {
            tracing::warn!(error = %err.0.detail, "the triggers hold could not be read");
        }
        let legacy = read_legacy_hold(state).await;
        let in_file = match (&read, legacy) {
            (Ok(Some(_)), _) => true,
            (Ok(None), Some(since)) => match settings::hold_triggers_locked(state, since).await {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!(error = %err.0.detail, "the kept triggers hold was not moved");
                    false
                }
            },
            (Ok(None), None) | (Err(_), _) => false,
        };
        // Removed only once the settings file holds it.
        if in_file
            && legacy.is_some()
            && let Err(err) = drop_legacy_hold(state).await
        {
            tracing::warn!(error = %err, "the kept triggers hold was not removed");
        }
        if read.is_err() || in_file || legacy.is_some() {
            self.triggers_suspended.store(true, Ordering::SeqCst);
            tracing::info!("triggers stay held back since an emergency stop");
        }
    }

    /// Lets triggers fire again, and the automatic limit probes held back with them; the stored
    /// hold goes first, so a failed write keeps them held.
    ///
    /// # Errors
    /// The app settings or the app's state cannot be written.
    pub async fn resume_triggers(&self, state: &AppState) -> Result<(), Spec002ApiError> {
        let writing = state.settings_writes.lock().await;
        settings::release_triggers_locked(state).await?;
        (drop_legacy_hold(state).await)
            .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
        self.triggers_suspended.store(false, Ordering::SeqCst);
        drop(writing);
        state.limit_holds.resume_parked();
        Ok(())
    }

    /// Holds triggers back, then runs every hook at once and answers by the deadline with what
    /// they ended; a hook still running (or failed) is named in `unfinished_hooks`. The hold is
    /// kept in the app settings (in the app's state when the settings file cannot be written),
    /// so a restart keeps it. No CLI outside a run starts until the stop answers.
    pub async fn stop(&self, state: &AppState) -> EmergencyStopReport {
        let started = Instant::now();
        let _stopping = self.block_launches();
        // Held at once, before waiting on a settings writer; set again under the lock, so a
        // resume that held the lock meanwhile cannot let triggers go.
        self.triggers_suspended.store(true, Ordering::SeqCst);
        let writing = state.settings_writes.lock().await;
        self.triggers_suspended.store(true, Ordering::SeqCst);
        let now = now_utc_ms();
        if let Err(err) = settings::hold_triggers_locked(state, now).await {
            tracing::warn!(error = %err.0.detail, "the triggers hold is kept in the app's state");
            let kept = sqlx::query(
                "INSERT INTO app_holds (name, since_utc_ms) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            )
            .bind(LEGACY_TRIGGERS_HOLD)
            .bind(now)
            .execute(state.db.pool())
            .await;
            if let Err(err) = kept {
                tracing::warn!(error = %err, "the triggers hold is not kept across a restart");
            }
        }
        drop(writing);
        // Barrier: wait for any in-flight run/driver registration that already passed
        // `try_enter_launch` before hooks snapshot active runs and sessions. Any launch arriving
        // after `_stopping` was set is refused by `is_stopping()` even after this barrier drops.
        drop(self.launch_gate.write().await);
        let deadline = started + STOP_DEADLINE;
        let hooks = crate::lock::lock_mutex(&self.hooks).clone();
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

/// The hold kept in the app's state (`app_holds`), when there is one.
async fn read_legacy_hold(state: &AppState) -> Option<i64> {
    let held: Result<Option<i64>, _> =
        sqlx::query_scalar("SELECT since_utc_ms FROM app_holds WHERE name = ?1")
            .bind(LEGACY_TRIGGERS_HOLD)
            .fetch_optional(state.db.pool())
            .await;
    held.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "the kept triggers hold could not be read");
        None
    })
}

async fn drop_legacy_hold(state: &AppState) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM app_holds WHERE name = ?1")
        .bind(LEGACY_TRIGGERS_HOLD)
        .execute(state.db.pool())
        .await
        .map(drop)
}

/// The CLIs that run outside any run: Builder chat turns and limit probes (Try now and the
/// automatic ones). Each holds a registered cancel handle while its CLI runs; the emergency stop
/// cancels them all, and none starts while a stop is under way.
#[derive(Default)]
pub struct LooseClis {
    live: Mutex<LiveClis>,
    ended: Notify,
}

#[derive(Default)]
struct LiveClis {
    /// Stops under way; no CLI starts while one is.
    stopping: u32,
    next_id: u64,
    tokens: HashMap<u64, CancellationToken>,
}

/// One CLI started outside a run: its cancel handle stays registered until this is dropped,
/// which the owner does once the CLI has ended.
pub struct LooseCli {
    id: u64,
    token: CancellationToken,
    owner: Arc<LooseClis>,
}

impl LooseCli {
    /// The handle to pass to the CLI's run: the emergency stop cancels it.
    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }
}

impl Drop for LooseCli {
    fn drop(&mut self) {
        self.owner.lock().tokens.remove(&self.id);
        self.owner.ended.notify_waiters();
    }
}

/// Holds new loose CLIs back while one stop is under way; dropped when the stop answers (or its
/// request goes away).
struct Stopping(Arc<LooseClis>);

impl Drop for Stopping {
    fn drop(&mut self) {
        let mut live = self.0.lock();
        live.stopping = live.stopping.saturating_sub(1);
    }
}

impl LooseClis {
    fn lock(&self) -> std::sync::MutexGuard<'_, LiveClis> {
        crate::lock::lock_mutex(&self.live)
    }

    /// Registers a CLI about to start; `None` while an emergency stop is under way, and then the
    /// CLI must not start.
    pub fn start(self: &Arc<Self>) -> Option<LooseCli> {
        let mut live = self.lock();
        if live.stopping > 0 {
            return None;
        }
        let id = live.next_id;
        live.next_id = live.next_id.wrapping_add(1);
        let token = CancellationToken::new();
        live.tokens.insert(id, token.clone());
        Some(LooseCli {
            id,
            token,
            owner: Arc::clone(self),
        })
    }

    /// Whether an emergency stop is under way, so a loose CLI would be refused.
    pub fn is_stopping(&self) -> bool {
        self.lock().stopping > 0
    }

    fn stopping(self: &Arc<Self>) -> Stopping {
        let mut live = self.lock();
        live.stopping = live.stopping.saturating_add(1);
        drop(live);
        Stopping(Arc::clone(self))
    }

    /// Cancels every live CLI, then waits until each has ended or `deadline` passes; answers
    /// how many it cancelled.
    pub async fn stop_all(&self, deadline: Instant) -> u32 {
        let cancelled: Vec<u64> = {
            let live = self.lock();
            live.tokens.values().for_each(CancellationToken::cancel);
            live.tokens.keys().copied().collect()
        };
        let due = tokio::time::Instant::from_std(deadline);
        loop {
            let ended = self.ended.notified();
            tokio::pin!(ended);
            ended.as_mut().enable();
            let left = {
                let live = self.lock();
                cancelled.iter().any(|id| live.tokens.contains_key(id))
            };
            if !left || tokio::time::timeout_at(due, ended).await.is_err() {
                break;
            }
        }
        u32::try_from(cancelled.len()).unwrap_or(u32::MAX)
    }
}

/// Every session with work going in an open workspace: its runs are cut by stop now (each
/// CLI's process group ends and the cut work runs again on resume), and it waits paused on the
/// recovery banner. A pause already under way keeps its own reason.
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
            for session in sessions {
                let runs = self.state.run_manager.session_runs(&session.id).await.len();
                let driven = self.state.session_drivers.driving(&session.id);
                let reason = session.pause_reason.as_ref();
                if stops_session(session.status, reason, runs > 0, driven) {
                    let runs = u32::try_from(runs).unwrap_or(u32::MAX);
                    stops.push(self.stop_one(Arc::clone(&store), session.id, runs));
                }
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
        sid: SessionId,
        runs: u32,
    ) -> Option<(SessionId, u32)> {
        let reason = PauseReason::EmergencyStop;
        let stopped = Box::pin(stop_session_now_as(
            &self.state,
            sid.clone(),
            reason.clone(),
        ))
        .await;
        let session = match stopped {
            Ok((_, Json(session))) => session,
            Err(err) => {
                tracing::warn!(session = %sid, error = %err.0.detail, "session not stopped");
                return None;
            }
        };
        if session.pause_reason == Some(reason.clone())
            && let Err(err) = recovery::record_notice(store.db(), &sid, &reason, now_utc_ms()).await
        {
            tracing::warn!(session = %sid, error = %err, "stopped session not listed");
        }
        Some((sid, runs))
    }
}

/// Whether the emergency stop pauses a session: one running, pausing or between rounds (so
/// its next round never starts), or one with a run going or a live driver (a session between turns included). A session waiting on the person
/// with nothing running starts nothing until they act and keeps its status; a pause someone
/// made stays as it is.
const fn stops_session(
    status: SessionStatus,
    paused_for: Option<&PauseReason>,
    has_runs: bool,
    driven: bool,
) -> bool {
    match status {
        SessionStatus::Running | SessionStatus::Pausing | SessionStatus::BetweenRounds => true,
        SessionStatus::NeedsYou | SessionStatus::BlockedNeedsYou => has_runs,
        SessionStatus::Paused => paused_for.is_none() && (has_runs || driven),
        SessionStatus::Completed
        | SessionStatus::Failed
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Cancelled => false,
    }
}

/// The runs that belong to no session (plain flow runs and trial runs), each cancelled so it ends
/// Cancelled, and the CLIs outside any run (Builder chat turns, limit probes), each ended. Every
/// one it ends counts as a cut run.
pub struct RunsStopHook {
    pub state: AppState,
}

#[async_trait]
impl EmergencyStopHook for RunsStopHook {
    fn name(&self) -> &'static str {
        "runs"
    }

    async fn stop_within(&self, deadline: Instant) -> ContractResult<EmergencyStopCounts> {
        let runs = &self.state.run_manager;
        let ids = runs.runs_outside_sessions().await;
        let loose = self.state.emergency_stop.loose_clis();
        let (answers, loose) = tokio::join!(
            join_all(ids.iter().map(|id| runs.cancel_run(id))),
            loose.stop_all(deadline)
        );
        // A run that ended on its own before the cancel reached it was not cut by the stop.
        let cut = answers
            .iter()
            .filter(|answer| answer.as_ref().is_ok_and(|a| a.cancelled))
            .count();
        let cut = u32::try_from(cut).unwrap_or(u32::MAX);
        Ok(EmergencyStopCounts {
            cut_run_count: cut.saturating_add(loose),
            ..EmergencyStopCounts::default()
        })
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

/// Adds the address the daemon answers at to the data folder's lock owner file, written whole
/// (a temporary file renamed over it), for `flow-daemon stop`. An unspecified bind address is
/// recorded as loopback.
///
/// # Errors
/// The owner file cannot be read or written.
pub async fn record_origin(data_dir: &Path, addr: SocketAddr) -> std::io::Result<()> {
    let ip = match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip @ (IpAddr::V4(_) | IpAddr::V6(_)) => ip,
    };
    let path = data_dir.join(LOCK_OWNER_FILE_NAME);
    let raw = tokio::fs::read_to_string(&path).await?;
    let mut owner: Map<String, Value> = serde_json::from_str(&raw)?;
    let origin = format!("http://{}", SocketAddr::new(ip, addr.port()));
    owner.insert("origin".to_owned(), Value::String(origin));
    let tmp = data_dir.join(format!("{LOCK_OWNER_FILE_NAME}.tmp"));
    tokio::fs::write(&tmp, serde_json::to_vec(&owner)?).await?;
    tokio::fs::rename(&tmp, &path).await
}

/// The address in a recorded origin, only when it is on this computer: the owner file never
/// sends the CLI's request anywhere else.
fn loopback_authority(origin: &str) -> Option<SocketAddr> {
    let addr: SocketAddr = origin.strip_prefix("http://")?.parse().ok()?;
    addr.ip().is_loopback().then_some(addr)
}

/// The live daemon holding a data folder, as its lock owner file names it.
#[derive(Deserialize)]
struct OwnerAddress {
    pid: u32,
    origin: Option<String>,
}

/// `flow-daemon stop`: asks the daemon running over `data_dir` to stop everything, at the
/// address it recorded there, and answers with its report.
///
/// # Errors
/// No live daemon answers for `data_dir` in time, or it did not accept the stop: the reason in
/// plain words.
pub async fn request_stop(data_dir: &Path) -> Result<String, String> {
    request_daemon(data_dir, "/api/emergency-stop", "{}").await
}

/// Sends `body` (JSON) as a POST to `path` of the live daemon over `data_dir`, at the address
/// it recorded there, and answers with the body of its 200 answer.
///
/// # Errors
/// No live daemon answers for `data_dir` in time, or it refused: the reason in plain words.
pub async fn request_daemon(data_dir: &Path, path: &str, body: &str) -> Result<String, String> {
    let silent = || format!("No Prometheon daemon answers for '{}'", data_dir.display());
    let raw = tokio::fs::read_to_string(data_dir.join(LOCK_OWNER_FILE_NAME)).await;
    let owner: OwnerAddress = (raw.ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .ok_or_else(silent)?;
    let origin = (owner.origin)
        .filter(|_| is_process_alive(owner.pid))
        .ok_or_else(silent)?;
    let authority = loopback_authority(&origin).ok_or_else(silent)?;
    let connect = timeout(CLI_STEP, tokio::net::TcpStream::connect(authority)).await;
    let mut stream = connect.ok().and_then(Result::ok).ok_or_else(silent)?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nOrigin: {origin}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let sent = timeout(CLI_STEP, stream.write_all(request.as_bytes())).await;
    sent.ok().and_then(Result::ok).ok_or_else(silent)?;
    let mut answer = String::new();
    let read = timeout(STOP_DEADLINE + CLI_STEP, stream.read_to_string(&mut answer)).await;
    read.ok().and_then(Result::ok).ok_or_else(silent)?;
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .unwrap_or((answer.as_str(), ""));
    if head.split_whitespace().nth(1) == Some("200") {
        Ok(body.to_owned())
    } else {
        Err(format!(
            "The daemon refused: {} {body}",
            head.lines().next().unwrap_or("")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_loose_cli_starts_while_a_stop_is_under_way_and_the_stop_cancels_the_live_ones() {
        let clis = Arc::new(LooseClis::default());
        let running = clis.start();
        let token = running.as_ref().map(LooseCli::token);
        let stopping = clis.stopping();
        assert!(clis.start().is_none(), "a CLI started during the stop");
        // The CLI's owner ends it once its token is cancelled.
        let ender = tokio::spawn(async move {
            if let Some(token) = token {
                token.cancelled().await;
            }
            drop(running);
        });
        let cancelled = clis.stop_all(Instant::now() + STOP_DEADLINE).await;
        assert_eq!(cancelled, 1);
        assert!(ender.await.is_ok());
        drop(stopping);
        assert!(
            clis.start().is_some(),
            "a CLI is refused after the stop answered"
        );
    }

    #[tokio::test]
    async fn launch_gate_blocks_new_launches_and_waits_for_inflight_registration() {
        let coordinator = Arc::new(EmergencyStopCoordinator::default());
        assert!(!coordinator.is_stopping());

        let inflight = coordinator.try_enter_launch();
        assert!(inflight.is_some());

        let block = coordinator.block_launches();
        assert!(coordinator.is_stopping());
        assert!(
            coordinator.try_enter_launch().is_none(),
            "new launches must be refused once stop starts"
        );

        let barrier_coord = Arc::clone(&coordinator);
        let mut barrier = tokio::spawn(async move {
            drop(barrier_coord.launch_gate.write().await);
        });
        assert!(
            timeout(Duration::from_millis(40), &mut barrier)
                .await
                .is_err(),
            "stop barrier must wait for in-flight LaunchGuard to drop"
        );

        drop(inflight);
        assert!(
            timeout(Duration::from_secs(2), barrier).await.is_ok(),
            "stop barrier must complete once in-flight LaunchGuard drops"
        );

        // Still refused while `_stopping` holds the launch block.
        assert!(coordinator.try_enter_launch().is_none());
        drop(block);
        assert!(coordinator.try_enter_launch().is_some());
    }

    #[test]
    fn the_cli_reaches_only_a_daemon_on_this_computer() {
        for (origin, ok) in [
            ("http://127.0.0.1:3000", true),
            ("http://[::1]:3000", true),
            ("http://10.0.0.7:3000", false),
            ("http://example.com:80", false),
            ("https://127.0.0.1:3000", false),
        ] {
            assert_eq!(loopback_authority(origin).is_some(), ok, "{origin}");
        }
    }

    #[test]
    fn stops_sessions_with_work_going_and_leaves_those_waiting_on_the_person() {
        use SessionStatus::{BetweenRounds, BlockedNeedsYou, NeedsYou, Paused, Pausing, Running};
        let user = Some(&PauseReason::User);
        for (status, paused_for, has_runs, driven, stops) in [
            (Running, None, false, false, true),
            (BetweenRounds, None, false, false, true),
            (Pausing, user, true, true, true),
            (Paused, None, false, true, true),
            (Paused, None, false, false, false),
            (Paused, user, true, true, false),
            (NeedsYou, None, false, true, false),
            (BlockedNeedsYou, None, false, true, false),
            (NeedsYou, None, true, true, true),
        ] {
            let got = stops_session(status, paused_for, has_runs, driven);
            assert_eq!(got, stops, "{status:?} {paused_for:?} {has_runs} {driven}");
        }
    }
}

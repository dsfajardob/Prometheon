//! Consolidated per-session driver registry, route command queue, and lifecycle slot guard.
//!
//! All per-session state (active driver flag, control serialization lock, plan-limit park entry,
//! pending route command queue, between-rounds wake timer, and quota notification flag) lives
//! inside one [`SessionRegistry`] mutex so cross-map invariants are updated atomically and empty
//! session entries are pruned without nested locking.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::http::StatusCode;
use flow_contracts::{DeliveryRecord, FolderDeliveryResult, MergeOutcome};
use flow_contracts::{NotificationKind, SessionCommand, SessionId, SessionStatus, now_utc_ms};
use tokio::sync::{Notify, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
    breakpoints_routes::HeldBreakpoints,
    error::{DaemonError, Spec002ApiError},
    lock::lock_mutex,
    platform_routes::PlatformHub,
    run_manager::RunManager,
    workspace_stores::WorkspaceStore,
};

use super::{DriveContext, drive};

type Parked = (Arc<WorkspaceStore>, Arc<RunManager>);

/// Consolidated state for one session inside [`SessionRegistry`].
#[derive(Default)]
struct SessionEntry {
    /// `Some(wake_again)` while a driver task is alive (`true` asks it to run one more pass).
    active: Option<bool>,
    /// Abort handle for the currently running driver task, used as a shutdown fallback.
    driver_handle: Option<tokio::task::AbortHandle>,
    /// Per-session lock under which routes record pause/end and the driver starts runs.
    control: Option<Arc<tokio::sync::Mutex<()>>>,
    /// Parked store and run manager while a plan limit holds this session.
    parked: Option<Parked>,
    /// Pending delivery/board commands routes handed to this session's driver.
    asks: Option<Arc<AskQueue>>,
    /// Scheduled next-round wakeup `(wait_id, due_utc_ms, abort_handle)`.
    wait: Option<(u64, i64, tokio::task::AbortHandle)>,
    /// Whether the user was already notified about the current plan-limit hold.
    limit_told: bool,
}

impl SessionEntry {
    fn is_empty(&self) -> bool {
        self.active.is_none()
            && self.driver_handle.is_none()
            && self.control.is_none()
            && self.parked.is_none()
            && self.asks.is_none()
            && self.wait.is_none()
            && !self.limit_told
    }
}

#[derive(Default)]
struct SessionRegistry {
    sessions: HashMap<SessionId, SessionEntry>,
    /// Monotonic counter incremented every time plan-limit holds clear.
    cleared_generation: u64,
    /// Monotonic identifier for scheduled `wake_at` timer tasks.
    next_wait_id: u64,
}

impl SessionRegistry {
    fn entry_mut(&mut self, sid: &SessionId) -> &mut SessionEntry {
        self.sessions.entry(sid.clone()).or_default()
    }

    fn prune_if_empty(&mut self, sid: &SessionId) {
        if self.sessions.get(sid).is_some_and(SessionEntry::is_empty) {
            self.sessions.remove(sid);
        }
    }

    fn forget_queue_in_place(&mut self, sid: &SessionId, ours: &Arc<AskQueue>) {
        if let Some(entry) = self.sessions.get_mut(sid)
            && entry.asks.as_ref().is_some_and(|q| {
                Arc::ptr_eq(q, ours) && Arc::strong_count(ours) == 2 && q.lock().is_empty()
            })
        {
            entry.asks = None;
            if entry.is_empty() {
                self.sessions.remove(sid);
            }
        }
    }
}

/// The sessions whose driver task is alive, along with their per-session control locks, queued
/// route commands, plan-limit park state, and between-round wake timers.
#[derive(Clone)]
pub struct SessionDrivers {
    registry: Arc<Mutex<SessionRegistry>>,
    /// The nodes held at a breakpoint now, across sessions.
    pub held: Arc<HeldBreakpoints>,
    /// The platform services: the keep-awake guard running sessions share, notifications.
    platform: Arc<PlatformHub>,
    /// Cancelled during daemon shutdown so no new drivers or timers start.
    shutdown: CancellationToken,
    /// Notified whenever a driver task releases its active slot.
    driver_done: Arc<Notify>,
}

/// Over the fake platform ([`PlatformHub::default`]), for tests only.
#[cfg(any(test, feature = "test-support"))]
impl Default for SessionDrivers {
    fn default() -> Self {
        Self::with_platform(Arc::default())
    }
}

/// What a session's driver answers a route that asked it for delivery work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReturnCardOutcome {
    Returned,
    StagedPendingConfirm,
}

pub(crate) enum Answer {
    Delivered(FolderDeliveryResult),
    BroughtIn(MergeOutcome),
    Tidied(Vec<String>),
    /// The documents were committed, or the failure was said on the turn.
    Committed,
    /// The card was deleted, or why it was not: a refusal code and its reason.
    CardDeleted(Result<(), DriverRefusal>),
    /// The delivery's record with its taken-back mark, or why nothing was changed.
    TakenBack(Result<DeliveryRecord, DriverRefusal>),
    /// The cards went back to the Backlog (put back after a take-back, returned by a person,
    /// or staged for Board confirmation from chat), or why none did.
    Requeued(Result<ReturnCardOutcome, DriverRefusal>),
    /// The folders the new timing made due were delivered; a failure was said on the session.
    TimingApplied,
    /// A person's change of a card (an edit, a merge tried again) was made, or why not.
    CardChanged(Result<(), Spec002ApiError>),
    /// No card or step work of the session is going on, or what is ([`Driver::work_settled`]).
    Settled(Result<(), DriverRefusal>),
}

/// Why the driver changed nothing: a refusal code (a route answers it as 409) and its reason.
pub(crate) type DriverRefusal = (&'static str, String);

/// One delivery command a route handed to a session's driver, with where its answer goes.
pub(super) struct Ask {
    /// Which route's command it is, so a route that stops waiting can take it back.
    pub(super) id: u64,
    pub(super) command: SessionCommand,
    pub(super) reply: oneshot::Sender<Result<Answer, String>>,
}

/// The commands waiting for a session's driver, and what wakes it while it waits for runs.
#[derive(Default)]
pub(super) struct AskQueue {
    asks: Mutex<Vec<Ask>>,
    pub(super) wake: Notify,
    next_id: AtomicU64,
    rebuilt: Mutex<Option<oneshot::Sender<()>>>,
    /// A person changed a step of the session's flow that has not started: the driver reads its
    /// flow and steps again before it starts anything ([`SessionDrivers::reload_steps`]).
    reload: AtomicBool,
}

impl AskQueue {
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Ask>> {
        lock_mutex(&self.asks)
    }

    pub(super) fn take(&self) -> Vec<Ask> {
        std::mem::take(&mut *self.lock())
    }

    pub(super) fn rebuilding(&self) -> bool {
        lock_mutex(&self.rebuilt).is_some()
    }

    /// Whether a changed step waits to be read ([`SessionDrivers::reload_steps`]).
    pub(super) fn reload_asked(&self) -> bool {
        self.reload.load(Ordering::SeqCst)
    }

    /// Takes the changed-step mark: the driver reads the flow now.
    pub(super) fn take_reload(&self) -> bool {
        self.reload.swap(false, Ordering::SeqCst)
    }

    pub(super) fn take_rebuilt(&self) -> Option<oneshot::Sender<()>> {
        lock_mutex(&self.rebuilt).take()
    }

    /// Takes back the commands `ids` still waiting (no driver took them); returns how many.
    fn withdraw(&self, ids: &[u64]) -> usize {
        let mut asks = self.lock();
        let before = asks.len();
        asks.retain(|a| !ids.contains(&a.id));
        before.saturating_sub(asks.len())
    }

    /// Answers every waiting command with `why`: no driver will carry them out.
    pub(super) fn refuse(&self, why: &str) {
        for ask in self.take() {
            let _ = ask.reply.send(Err(why.to_owned()));
        }
    }
}

impl SessionDrivers {
    /// The drivers of a daemon over `platform`.
    #[must_use]
    pub fn with_platform(platform: Arc<PlatformHub>) -> Self {
        Self {
            registry: Arc::default(),
            held: Arc::default(),
            platform,
            shutdown: CancellationToken::new(),
            driver_done: Arc::default(),
        }
    }

    #[must_use]
    pub fn platform(&self) -> &Arc<PlatformHub> {
        &self.platform
    }

    /// Signals shutdown so no new drivers, wake timers, or parked wakes start, aborts pending
    /// wake timers, clears parked sessions, and refuses queued route commands.
    pub fn begin_shutdown(&self) {
        self.shutdown.cancel();
        let (timers, queues): (Vec<tokio::task::AbortHandle>, Vec<Arc<AskQueue>>) = {
            let mut reg = self.lock_registry();
            let mut timers = Vec::new();
            let mut queues = Vec::new();
            reg.sessions.retain(|_, entry| {
                if let Some((_, _, handle)) = entry.wait.take() {
                    timers.push(handle);
                }
                entry.parked = None;
                if let Some(asks) = &entry.asks {
                    queues.push(Arc::clone(asks));
                }
                !entry.is_empty()
            });
            (timers, queues)
        };
        for timer in timers {
            timer.abort();
        }
        for queue in queues {
            queue.refuse("the app is stopping");
            queue.wake.notify_waiters();
        }
    }

    /// Cancels timers/parks and waits up to a bounded grace period for all active driver tasks to
    /// exit cleanly after active runs have been cancelled, aborting any stragglers.
    pub async fn shutdown(&self) {
        self.begin_shutdown();
        let deadline = tokio::time::Instant::now() + DRIVER_SHUTDOWN_GRACE;
        loop {
            let notified = self.driver_done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let active = self
                .lock_registry()
                .sessions
                .values()
                .any(|entry| entry.active.is_some());
            if !active {
                return;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                break;
            }
        }
        let handles: Vec<tokio::task::AbortHandle> = {
            let mut reg = self.lock_registry();
            reg.sessions
                .values_mut()
                .filter_map(|entry| entry.driver_handle.take())
                .collect()
        };
        for handle in handles {
            handle.abort();
        }
    }

    fn lock_registry(&self) -> std::sync::MutexGuard<'_, SessionRegistry> {
        lock_mutex(&self.registry)
    }

    /// Starts the driver of `sid` unless one is alive (idempotent). Returns once a new driver
    /// has done everything it can do without waiting for a run.
    pub async fn ensure(&self, store: Arc<WorkspaceStore>, runs: Arc<RunManager>, sid: SessionId) {
        if self.shutdown.is_cancelled() || runs.stopping() {
            return;
        }
        // Checked, claimed, spawned, and `driver_handle` stored under one lock acquisition inside
        // the emergency-stop launch gate: two wakes never start two drivers, no driver spawns
        // after `begin_shutdown()`, and `driver_handle` is always recorded before `Slot::drop`.
        let ready_rx = {
            let Some(_launch_guard) = runs
                .emergency_stop()
                .map_or(Some(None), |es| es.try_enter_launch().map(Some))
            else {
                return;
            };
            let mut reg = self.lock_registry();
            if self.shutdown.is_cancelled() || runs.stopping() {
                return;
            }
            let entry = reg.entry_mut(&sid);
            if let Some(again) = &mut entry.active {
                *again = true;
                return;
            }
            entry.active = Some(false);
            let control = Arc::clone(entry.control.get_or_insert_with(Arc::default));
            let asks = Arc::clone(entry.asks.get_or_insert_with(Arc::default));
            let (ready_tx, ready_rx) = oneshot::channel();
            let drivers = self.clone();
            let task_sid = sid.clone();
            let task = tokio::spawn(async move {
                // A driver that panics or is dropped frees its slot and answers what was asked of
                // it, so the next wake starts anew and no route waits for it.
                let mut slot = Slot {
                    drivers: drivers.clone(),
                    sid: Some(task_sid.clone()),
                    asks,
                };
                let asks = &slot.asks;
                let mut ready = Some(ready_tx);
                loop {
                    let cleared = drivers.lock_registry().cleared_generation;
                    // A stopping daemon starts nothing: what is going is left interrupted for the
                    // next boot, and a wake that came meanwhile never rebuilds or starts a run.
                    let stopping = runs.stopping() || drivers.shutdown.is_cancelled();
                    let again = if stopping {
                        false
                    } else {
                        let ctx = DriveContext {
                            runs: &runs,
                            held: &drivers.held,
                            asks,
                            platform: &drivers.platform,
                        };
                        match Box::pin(drive(&store, ctx, &task_sid, &control, &mut ready)).await {
                            Ok((held, due)) => {
                                if let Some(at) = due {
                                    drivers.wake_at(&task_sid, (&store, &runs), at);
                                }
                                drivers.tell_limit(&task_sid, held);
                                held && !drivers.park(&task_sid, (&store, &runs), cleared)
                            }
                            Err(err) => {
                                tracing::warn!(session = %task_sid, error = %err, "session driver stopped");
                                drivers.platform.hold_for(&task_sid, false);
                                asks.refuse(&err.to_string());
                                false
                            }
                        }
                    };
                    ready.take().map(|tx| tx.send(()));
                    let stopping_now = runs.stopping() || drivers.shutdown.is_cancelled();
                    let mut reg = drivers.lock_registry();
                    // Commands asked meanwhile keep the driver going until they are answered.
                    let asked = !asks.lock().is_empty();
                    let next_ready = asks.take_rebuilt();
                    let wake_again = reg
                        .sessions
                        .get(&task_sid)
                        .and_then(|e| e.active)
                        .unwrap_or(false);
                    if stopping_now || (!again && !asked && next_ready.is_none() && !wake_again) {
                        if stopping_now {
                            asks.refuse("the app is stopping");
                        }
                        if let Some(entry) = reg.sessions.get_mut(&task_sid) {
                            entry.active = None;
                            entry.driver_handle = None;
                        }
                        reg.forget_queue_in_place(&task_sid, asks);
                        reg.prune_if_empty(&task_sid);
                        drop(reg);
                        slot.sid = None;
                        drivers.driver_done.notify_waiters();
                        break;
                    }
                    if ready.is_none() {
                        ready = next_ready;
                    }
                    reg.entry_mut(&task_sid).active = Some(false);
                }
                drop(control);
                drivers.forget_control(&task_sid);
            });
            entry.driver_handle = Some(task.abort_handle());
            ready_rx
        };
        let _ = ready_rx.await;
    }

    /// Asks the live pass of `sid`, if one waits on its runs, to read the session again now: a
    /// setting it reads each time round (how many cards run at once) changed. Starts nothing; a
    /// pass started later reads the session anyway.
    pub fn nudge(&self, sid: &SessionId) {
        let queue = {
            let reg = self.lock_registry();
            let entry = reg.sessions.get(sid).filter(|e| e.active.is_some());
            entry.and_then(|e| e.asks.clone())
        };
        if let Some(queue) = queue {
            queue.wake.notify_one();
        }
    }

    /// Drops the live driver pass of `sid` (leaving its runs going) and rebuilds it from the
    /// store, returning once the rebuilt pass has caught up to its live runs.
    pub async fn rebuild(&self, store: Arc<WorkspaceStore>, runs: Arc<RunManager>, sid: SessionId) {
        let (queue, rx) = {
            let mut reg = self.lock_registry();
            let entry = reg.entry_mut(&sid);
            let queue = Arc::clone(entry.asks.get_or_insert_with(Arc::default));
            let rx = entry.active.as_mut().map(|again| {
                *again = true;
                let (tx, rx) = oneshot::channel();
                *lock_mutex(&queue.rebuilt) = Some(tx);
                rx
            });
            (queue, rx)
        };
        if let Some(rx) = rx {
            queue.wake.notify_one();
            let _ = rx.await;
        } else {
            self.ensure(store, runs, sid).await;
        }
    }

    /// Tells the live driver of `sid` that a step of its flow changed before it started: it reads
    /// the flow and the steps again before it starts anything, keeping its runs, checkers and
    /// verdicts. A route calls it under the session's [`Self::control`] lock, after writing the
    /// change; with no live driver there is nothing to tell (the next one reads the store).
    pub(crate) fn reload_steps(&self, sid: &SessionId) {
        let reg = self.lock_registry();
        let live = reg.sessions.get(sid).filter(|e| e.active.is_some());
        if let Some(queue) = live.and_then(|e| e.asks.as_ref()) {
            queue.reload.store(true, Ordering::SeqCst);
            queue.wake.notify_one();
        }
    }

    /// Hands delivery commands to the session's driver and waits for its answers, in order.
    /// The driver carries them out one at a time between its own steps; no route does Git
    /// work or edits the board itself. A driver that stops without answering answers "try
    /// again"; past [`ASK_TIMEOUT`] the route answers 504 ([`timed_out`]).
    pub(crate) async fn ask(
        &self,
        store: Arc<WorkspaceStore>,
        runs: Arc<RunManager>,
        sid: SessionId,
        commands: Vec<SessionCommand>,
    ) -> Result<Vec<Answer>, Spec002ApiError> {
        let queue = self.queue(&sid);
        let (ids, replies): (Vec<u64>, Vec<_>) = {
            let mut asks = queue.lock();
            (commands.into_iter())
                .map(|command| {
                    let (reply, answer) = oneshot::channel();
                    let id = queue.next_id.fetch_add(1, Ordering::Relaxed);
                    asks.push(Ask { id, command, reply });
                    (id, answer)
                })
                .unzip()
        };
        queue.wake.notify_one();
        let wait = async {
            self.ensure(store, runs, sid).await;
            let mut answers = Vec::with_capacity(replies.len());
            for answer in replies {
                let stopped =
                    || DaemonError::Unprocessable("the session stopped before it answered".into());
                answers.push(
                    answer
                        .await
                        .map_err(|_| stopped())?
                        .map_err(DaemonError::Unprocessable)?,
                );
            }
            Ok::<_, DaemonError>(answers)
        };
        match tokio::time::timeout(ASK_TIMEOUT, wait).await {
            Ok(answers) => Ok(answers?),
            Err(_) => Err(timed_out(&queue, &ids)),
        }
    }

    fn queue(&self, sid: &SessionId) -> Arc<AskQueue> {
        let mut reg = self.lock_registry();
        Arc::clone(reg.entry_mut(sid).asks.get_or_insert_with(Arc::default))
    }

    /// Drops the control lock of `sid` once nobody holds or waits for it: the next control
    /// or driver makes a new one.
    fn forget_control(&self, sid: &SessionId) {
        let mut reg = self.lock_registry();
        if let Some(entry) = reg.sessions.get_mut(sid)
            && entry
                .control
                .as_ref()
                .is_some_and(|c| Arc::strong_count(c) == 1)
        {
            entry.control = None;
            if entry.is_empty() {
                reg.sessions.remove(sid);
            }
        }
    }

    /// Whether a driver task is alive for `sid`: it settles a pause or a finish itself.
    pub fn driving(&self, sid: &SessionId) -> bool {
        self.lock_registry()
            .sessions
            .get(sid)
            .is_some_and(|e| e.active.is_some())
    }

    /// The lock under which a route records a pause or an end and a driver starts a run: no
    /// run starts after either, and a stop misses none.
    pub fn control(&self, sid: &SessionId) -> Arc<tokio::sync::Mutex<()>> {
        let mut reg = self.lock_registry();
        Arc::clone(reg.entry_mut(sid).control.get_or_insert_with(Arc::default))
    }

    /// Tells the user once that a plan limit holds the session (`held`), again only after a
    /// pass it was not held in.
    fn tell_limit(&self, sid: &SessionId, held: bool) {
        let notify = {
            let mut reg = self.lock_registry();
            if held {
                let entry = reg.entry_mut(sid);
                let was = entry.limit_told;
                entry.limit_told = true;
                !was
            } else {
                if let Some(entry) = reg.sessions.get_mut(sid) {
                    entry.limit_told = false;
                    if entry.is_empty() {
                        reg.sessions.remove(sid);
                    }
                }
                false
            }
        };
        if notify {
            let text = "A plan limit holds this session; it goes on once the limit clears";
            self.platform
                .tell(NotificationKind::QuotaExhausted, text.to_owned());
        }
    }

    /// Parks a session held by a plan limit until a hold clears; `false` (not parked) when one
    /// cleared since `cleared` was read, so the pass runs again.
    fn park(
        &self,
        sid: &SessionId,
        (store, runs): (&Arc<WorkspaceStore>, &Arc<RunManager>),
        cleared: u64,
    ) -> bool {
        let mut reg = self.lock_registry();
        if reg.cleared_generation != cleared {
            return false;
        }
        reg.entry_mut(sid).parked = Some((Arc::clone(store), Arc::clone(runs)));
        true
    }

    /// Wakes the driver of `sid` at `at` (UTC ms), when its next round is due: one wait a
    /// session, a new time replacing the one before. It reads the wall clock every second, so a
    /// computer that slept still wakes it on time, and it ends with the daemon, starting nothing.
    fn wake_at(
        &self,
        sid: &SessionId,
        (store, runs): (&Arc<WorkspaceStore>, &Arc<RunManager>),
        at: i64,
    ) {
        let mut reg = self.lock_registry();
        if self.shutdown.is_cancelled() || runs.stopping() {
            return;
        }
        if reg
            .sessions
            .get(sid)
            .and_then(|e| e.wait.as_ref())
            .is_some_and(|(_, due, task)| *due == at && !task.is_finished())
        {
            return;
        }
        let wait_id = reg.next_wait_id;
        reg.next_wait_id = reg.next_wait_id.wrapping_add(1);
        let (me, id) = (self.clone(), sid.clone());
        let (store, runs) = (Arc::clone(store), Arc::clone(runs));
        let shutdown = self.shutdown.clone();
        let task = tokio::spawn(async move {
            let _wait_guard = WakeGuard {
                drivers: me.clone(),
                sid: id.clone(),
                wait_id,
            };
            loop {
                let left = at.saturating_sub(now_utc_ms());
                if runs.stopping() || shutdown.is_cancelled() {
                    return;
                }
                if left <= 0 {
                    break;
                }
                let slice = u64::try_from(left.min(1000)).unwrap_or(1000);
                tokio::select! {
                    () = shutdown.cancelled() => return,
                    () = tokio::time::sleep(Duration::from_millis(slice)) => {}
                }
            }
            if runs.stopping() || shutdown.is_cancelled() {
                return;
            }
            me.ensure(store, runs, id).await;
        });
        let entry = reg.entry_mut(sid);
        if let Some((_, _, before)) = entry.wait.replace((wait_id, at, task.abort_handle())) {
            before.abort();
        }
    }

    /// A plan limit hold cleared: every parked session goes over its work again.
    pub fn wake_parked(&self) {
        if self.shutdown.is_cancelled() {
            return;
        }
        let woken = {
            let mut reg = self.lock_registry();
            reg.cleared_generation = reg.cleared_generation.wrapping_add(1);
            let mut woken = Vec::new();
            reg.sessions.retain(|sid, entry| {
                if let Some(parked) = entry.parked.take() {
                    woken.push((sid.clone(), parked));
                }
                !entry.is_empty()
            });
            woken
        };
        for (sid, (store, runs)) in woken {
            let me = self.clone();
            tokio::spawn(async move { me.ensure(store, runs, sid).await });
        }
    }
}

/// How long [`SessionDrivers::shutdown`] waits for active driver tasks to exit after runs stop.
const DRIVER_SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// Clears a finished or cancelled `wake_at` timer handle from [`SessionRegistry`] on drop.
struct WakeGuard {
    drivers: SessionDrivers,
    sid: SessionId,
    wait_id: u64,
}

impl Drop for WakeGuard {
    fn drop(&mut self) {
        let mut reg = self.drivers.lock_registry();
        if let Some(entry) = reg.sessions.get_mut(&self.sid)
            && entry
                .wait
                .as_ref()
                .is_some_and(|(id, _, _)| *id == self.wait_id)
        {
            entry.wait = None;
            reg.prune_if_empty(&self.sid);
        }
    }
}

/// How long a route waits for the session's driver to answer; a delivery's own Git work
/// times out well before.
const ASK_TIMEOUT: Duration = Duration::from_secs(600);
/// What a route hears when the driver it asked is gone.
const DRIVER_STOPPED: &str = "the session driver stopped; try again";
/// What a route that stopped waiting hears when its commands were still in the queue.
const TIMED_OUT_QUEUED: &str =
    "The request timed out before the session driver took it; nothing was done. Try again.";
/// What a route that stopped waiting hears when the driver had already taken its commands.
const TIMED_OUT_TAKEN: &str = "The request timed out after the session driver took it. It may still finish; check the session before trying again.";

/// The 504 of a route that stopped waiting: it takes back its commands `ids` still in the
/// queue (under the queue's lock, so no driver takes them after), and says whether anything
/// may still be done. The driver also skips a command whose route stopped waiting.
fn timed_out(queue: &AskQueue, ids: &[u64]) -> Spec002ApiError {
    let text = if queue.withdraw(ids) == ids.len() {
        TIMED_OUT_QUEUED
    } else {
        TIMED_OUT_TAKEN
    };
    Spec002ApiError::new(StatusCode::GATEWAY_TIMEOUT, text, Vec::new())
}

/// Why a session in `status` does not bring a target in, if it does not: it was cancelled,
/// stopped or failed (it has ended), or it waits for a decision or is pausing. Only
/// `Running`, `BetweenRounds`, `Paused`, `BlockedNeedsYou` and `Completed` sessions accept it.
pub(crate) const fn bring_target_refusal(status: SessionStatus) -> Option<&'static str> {
    match status {
        SessionStatus::Running
        | SessionStatus::BetweenRounds
        | SessionStatus::Paused
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Completed => None,
        SessionStatus::Cancelled
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Failed => {
            Some("this session has ended; start a new session to bring the target in")
        }
        SessionStatus::NeedsYou | SessionStatus::Pausing => Some(
            "this session waits for a decision or is pausing; bring the target in once it runs, pauses or completes",
        ),
    }
}

/// Why cards cannot be put back on the Backlog in a session with `status`: one that ended any
/// way but `Completed` runs nothing more (a `Completed` one is reopened for them).
pub(crate) const fn requeue_refusal(status: SessionStatus) -> Option<&'static str> {
    match status {
        SessionStatus::Running
        | SessionStatus::BetweenRounds
        | SessionStatus::Paused
        | SessionStatus::Pausing
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Completed => None,
        SessionStatus::Cancelled
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Failed => {
            Some("This session has ended; start a new session to redo these cards")
        }
    }
}

/// Frees a driver's entry when its task ends without doing so itself (it panicked or was
/// dropped), and answers every command still waiting for it.
struct Slot {
    drivers: SessionDrivers,
    sid: Option<SessionId>,
    asks: Arc<AskQueue>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(sid) = self.sid.take() {
            // Answer waiting asks before locking registry so AskQueue and SessionRegistry locks
            // are never nested in conflicting orders.
            self.drivers.platform.hold_for(&sid, false);
            self.asks.refuse(DRIVER_STOPPED);
            let mut reg = self.drivers.lock_registry();
            if let Some(entry) = reg.sessions.get_mut(&sid) {
                entry.active = None;
                entry.driver_handle = None;
            }
            reg.forget_queue_in_place(&sid, &self.asks);
            reg.prune_if_empty(&sid);
            drop(reg);
            self.drivers.driver_done.notify_waiters();
        }
    }
}

#[cfg(test)]
mod slot_tests {
    use std::{sync::Arc, time::Duration};

    use flow_contracts::{SessionCommand, SessionId};
    use tokio::sync::oneshot;

    use super::{
        Ask, AskQueue, DRIVER_STOPPED, SessionDrivers, Slot, TIMED_OUT_QUEUED, TIMED_OUT_TAKEN,
        timed_out,
    };

    /// A route that stops waiting takes back its commands still queued: the 504 says nothing
    /// was done. Once the driver took them it says they may still finish.
    #[test]
    fn a_timed_out_ask_is_taken_back_unless_the_driver_took_it() {
        let queue = AskQueue::default();
        let tidy = || SessionCommand::TidyBranches {
            folder_id: "fld_1".to_owned(),
        };
        let mut answers = Vec::new();
        for id in [1, 2] {
            let (reply, answer) = oneshot::channel();
            queue.lock().push(Ask {
                id,
                command: tidy(),
                reply,
            });
            answers.push(answer);
        }
        let queued = timed_out(&queue, &[1]);
        assert_eq!(
            (queued.0.status, queued.0.detail.as_str()),
            (504, TIMED_OUT_QUEUED)
        );
        let left: Vec<u64> = queue.lock().iter().map(|a| a.id).collect();
        assert_eq!(left, vec![2]);
        let taken = queue.take();
        let late = timed_out(&queue, &[2]);
        assert_eq!(late.0.detail, TIMED_OUT_TAKEN);
        // The route stopped waiting: the driver sees its reply closed and does nothing for it.
        drop(answers);
        assert!(taken.iter().all(|a| a.reply.is_closed()));
    }

    /// A driver task that ends without answering (it panicked) answers every route still
    /// waiting with "try again", and its idle entry is pruned from the registry.
    #[tokio::test]
    async fn a_dropped_slot_answers_its_waiting_asks() {
        let drivers = SessionDrivers::default();
        let sid = SessionId::new("ses_1");
        let queue = drivers.queue(&sid);
        let (reply, answer) = oneshot::channel();
        let command = SessionCommand::TidyBranches {
            folder_id: "fld_1".to_owned(),
        };
        queue.lock().push(Ask {
            id: 0,
            command,
            reply,
        });
        drivers
            .lock_registry()
            .sessions
            .entry(sid.clone())
            .or_default()
            .active = Some(false);
        let slot = Slot {
            drivers: drivers.clone(),
            sid: Some(sid.clone()),
            asks: Arc::clone(&queue),
        };
        drop(queue);
        drop(slot);
        let answered = tokio::time::timeout(Duration::from_secs(5), answer).await;
        let answered = answered.map(|a| a.map(Result::err).ok().flatten());
        assert_eq!(answered.ok(), Some(Some(DRIVER_STOPPED.to_owned())));
        assert!(!drivers.driving(&sid));
        assert!(!drivers.lock_registry().sessions.contains_key(&sid));
    }

    /// The consolidated registry shares one entry per session across control locks,
    /// limit notifications, and pruning when all handles are released.
    #[tokio::test]
    async fn consolidated_registry_prunes_empty_session_entries() {
        let drivers = SessionDrivers::default();
        let sid = SessionId::new("ses_prune");
        let ctrl_a = drivers.control(&sid);
        let ctrl_b = drivers.control(&sid);
        assert!(Arc::ptr_eq(&ctrl_a, &ctrl_b));
        drivers.tell_limit(&sid, true);
        assert!(drivers.lock_registry().sessions.contains_key(&sid));

        // Releasing control while `limit_told` is still set keeps the entry.
        drop(ctrl_a);
        drop(ctrl_b);
        drivers.forget_control(&sid);
        assert!(drivers.lock_registry().sessions.contains_key(&sid));

        // Clearing `limit_told` once all other fields are empty prunes the entry.
        drivers.tell_limit(&sid, false);
        assert!(!drivers.lock_registry().sessions.contains_key(&sid));
    }

    #[tokio::test]
    async fn wake_guard_clears_finished_wait_handle_and_prunes_entry() {
        let drivers = SessionDrivers::default();
        let sid = SessionId::new("ses_wait_prune");
        let task = tokio::spawn(async {});
        {
            let mut reg = drivers.lock_registry();
            reg.entry_mut(&sid).wait = Some((7, 1_000, task.abort_handle()));
        }
        let guard = super::WakeGuard {
            drivers: drivers.clone(),
            sid: sid.clone(),
            wait_id: 7,
        };
        assert!(drivers.lock_registry().sessions.contains_key(&sid));
        drop(guard);
        assert!(!drivers.lock_registry().sessions.contains_key(&sid));
    }

    #[tokio::test]
    async fn shutdown_aborts_pending_wait_timers_and_refuses_queued_asks() {
        let drivers = SessionDrivers::default();
        let sid = SessionId::new("ses_shutdown");
        let queue = drivers.queue(&sid);
        let (reply, answer) = oneshot::channel();
        queue.lock().push(Ask {
            id: 1,
            command: SessionCommand::TidyBranches {
                folder_id: "fld_1".to_owned(),
            },
            reply,
        });
        let timer = tokio::spawn(std::future::pending::<()>());
        {
            let mut reg = drivers.lock_registry();
            reg.entry_mut(&sid).wait = Some((1, i64::MAX, timer.abort_handle()));
        }
        drivers.shutdown().await;
        let replied = tokio::time::timeout(Duration::from_secs(2), answer).await;
        assert!(matches!(replied, Ok(Ok(Err(msg))) if msg.contains("stopping")));
        assert!(timer.await.is_err(), "pending wake timer must be aborted");
        assert!(
            drivers
                .lock_registry()
                .sessions
                .get(&sid)
                .and_then(|e| e.wait.as_ref())
                .is_none()
        );
    }
}

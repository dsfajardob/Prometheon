//! The daemon-wide places to run (FTR-QUEUE): the [`ExecutionPermitPool`] every agent process
//! takes a place from, and `GET` / `PATCH /api/settings/concurrency` over its caps.
//!
//! The pure line (`flow_engine::concurrency_queue`) decides who goes next; this adapter keeps
//! it behind a mutex, wakes the waiters it lets in, and stores where each waiting node stands as
//! `NodeQueueUpdated` and its start as `NodeQueueAdmitted` in the run's workspace event log. The
//! caps live in `settings.json` (`AppSettings::concurrency`).
//!
//! A consultation (an agent asking a peer over a talk line) runs inside its asker's place: it
//! never calls the pool, so it never waits and records no bypass event (accepted as designed).
//! The global cap also bounds the branches of one run (`FlowCoordinator::with_live_branch_cap`).

use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{Json, Router, extract::State, routing::get};
use flow_contracts::{
    ContractError, ContractResult, EventStore, FieldValidationError, NewEvent, RunId, SessionId,
    session_runtime::{ConcurrencySettings, SessionEvent},
    traits::{ExecutionPermit, ExecutionPermitPool, ExecutionPermitRequest},
};
use flow_engine::{ConcurrencyQueueState, EnqueueOutcome, QueueTicket};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    error::Spec002ApiError,
    routes::AppState,
    settings::{patch_settings_locked, read_user_settings},
};

/// Bounded capacity for background queue-event persistence so a slow SQLite store cannot cause
/// unbounded heap growth.
const OUTBOX_CAPACITY: usize = 512;

type Outbox = mpsc::Sender<(Arc<dyn EventStore>, NewEvent)>;

/// Where a run's queue events are stored: its session's workspace event log.
struct Reporter {
    session_id: SessionId,
    events: Arc<dyn EventStore>,
}

struct Waiter {
    /// Receives the time spent in line once the node gets its place.
    admit: oneshot::Sender<u64>,
    /// The last place reported, 0 before the first report.
    position: u32,
}

struct Inner {
    queue: ConcurrencyQueueState,
    waiters: BTreeMap<QueueTicket, Waiter>,
    runs: BTreeMap<RunId, Reporter>,
}

struct Shared {
    clock: Instant,
    inner: Mutex<Inner>,
    outbox: Outbox,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        crate::lock::lock_mutex(&self.inner)
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Lets in every waiter that fits now, then reports where the others stand.
    fn pump(&self, inner: &mut Inner) {
        loop {
            let admitted = inner.queue.admit_ready(self.now_ms());
            if admitted.is_empty() {
                break;
            }
            for job in admitted {
                let woken = (inner.waiters.remove(&job.ticket))
                    .is_some_and(|w| w.admit.send(job.waited_ms).is_ok());
                if !woken {
                    // Its caller stopped waiting: the place goes to the next one.
                    inner.queue.release(job.ticket);
                    continue;
                }
                let event = SessionEvent::NodeQueueAdmitted {
                    run_id: job.run_id.clone(),
                    node_id: job.node_id,
                    lane: job.lane,
                    waited_ms: job.waited_ms,
                    bypass: None,
                };
                report(&self.outbox, &inner.runs, &job.run_id, event);
            }
        }
        for place in inner.queue.positions() {
            let position = place.position_ahead.saturating_add(1);
            let Some(waiter) = inner.waiters.get_mut(&place.ticket) else {
                continue;
            };
            if waiter.position == position {
                continue;
            }
            waiter.position = position;
            let event = SessionEvent::NodeQueueUpdated {
                run_id: place.run_id.clone(),
                node_id: place.node_id,
                position: NonZeroU32::new(position).unwrap_or(NonZeroU32::MIN),
                lane: place.lane,
            };
            report(&self.outbox, &inner.runs, &place.run_id, event);
        }
    }

    /// Takes `ticket` out of line, or gives its place back, and lets the next ones in.
    fn leave(&self, ticket: QueueTicket) {
        let mut inner = self.lock();
        if !inner.queue.cancel(ticket) {
            inner.queue.release(ticket);
        }
        inner.waiters.remove(&ticket);
        self.pump(&mut inner);
    }
}

fn report(outbox: &Outbox, runs: &BTreeMap<RunId, Reporter>, run_id: &RunId, event: SessionEvent) {
    let Some(reporter) = runs.get(run_id) else {
        return;
    };
    let new = NewEvent::session(reporter.session_id.clone(), Some(run_id.clone()), event);
    match outbox.try_send((Arc::clone(&reporter.events), new)) {
        Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => {}
        Err(mpsc::error::TrySendError::Full(_)) => {
            tracing::warn!(
                run_id = %run_id,
                "concurrency queue event outbox full; dropping queue update"
            );
        }
    }
}

/// A place in line or a place to run; dropping it leaves the line or gives the place back.
struct Place {
    shared: Arc<Shared>,
    ticket: QueueTicket,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.shared.leave(self.ticket);
    }
}

/// While held, the queue events of one session run are stored in its workspace event log.
pub struct RunQueueWatch {
    shared: Arc<Shared>,
    run_id: RunId,
}

impl Drop for RunQueueWatch {
    fn drop(&mut self) {
        self.shared.lock().runs.remove(&self.run_id);
    }
}

/// The daemon's one [`ExecutionPermitPool`] under the live [`ConcurrencySettings`].
pub struct GlobalConcurrencyPool {
    shared: Arc<Shared>,
    /// The live global cap, for the branch cap of every run.
    global_cap: watch::Sender<usize>,
    /// Background task persisting queue events; aborted when the pool drops so no detached task leaks.
    outbox_task: JoinHandle<()>,
}

impl Drop for GlobalConcurrencyPool {
    fn drop(&mut self) {
        self.outbox_task.abort();
    }
}

fn global_cap_of(settings: &ConcurrencySettings) -> usize {
    usize::try_from(settings.global_max_workers.get()).unwrap_or(usize::MAX)
}

impl GlobalConcurrencyPool {
    /// Starts the pool and the task that stores its queue events (inside a Tokio runtime).
    #[must_use]
    pub fn new(settings: ConcurrencySettings) -> Self {
        let (outbox, mut rx) = mpsc::channel::<(Arc<dyn EventStore>, NewEvent)>(OUTBOX_CAPACITY);
        let outbox_task = tokio::spawn(async move {
            while let Some((events, event)) = rx.recv().await {
                if let Err(err) = events.append(event).await {
                    tracing::warn!(error = %err, "queue event not stored");
                }
            }
        });
        let (global_cap, _) = watch::channel(global_cap_of(&settings));
        let inner = Inner {
            queue: ConcurrencyQueueState::new(settings),
            waiters: BTreeMap::new(),
            runs: BTreeMap::new(),
        };
        Self {
            shared: Arc::new(Shared {
                clock: Instant::now(),
                inner: Mutex::new(inner),
                outbox,
            }),
            global_cap,
            outbox_task,
        }
    }

    /// The live global cap; a run's branches stay under it (a new cap applies to the next node).
    #[must_use]
    pub fn branch_cap(&self) -> watch::Receiver<usize> {
        self.global_cap.subscribe()
    }

    /// New caps apply at once: waiters that now fit start without waiting for a place to free.
    pub fn set_settings(&self, settings: ConcurrencySettings) {
        self.global_cap.send_replace(global_cap_of(&settings));
        let mut inner = self.shared.lock();
        inner.queue.set_settings(settings);
        self.shared.pump(&mut inner);
    }

    /// Stores the queue events of `run_id` in `events` until the guard is dropped.
    #[must_use]
    pub fn watch_run(
        &self,
        run_id: RunId,
        session_id: SessionId,
        events: Arc<dyn EventStore>,
    ) -> RunQueueWatch {
        let reporter = Reporter { session_id, events };
        self.shared.lock().runs.insert(run_id.clone(), reporter);
        RunQueueWatch {
            shared: Arc::clone(&self.shared),
            run_id,
        }
    }
}

#[async_trait]
impl ExecutionPermitPool for GlobalConcurrencyPool {
    async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit> {
        let (lane, run_id, node_id) = (req.lane, req.run_id.clone(), req.node_id.clone());
        let (ticket, admitted) = {
            let mut inner = self.shared.lock();
            match inner.queue.enqueue(req, self.shared.now_ms()) {
                EnqueueOutcome::Bypassed(reason) => {
                    let event = SessionEvent::NodeQueueAdmitted {
                        run_id: run_id.clone(),
                        node_id,
                        lane,
                        waited_ms: 0,
                        bypass: Some(reason),
                    };
                    report(&self.shared.outbox, &inner.runs, &run_id, event);
                    return Ok(ExecutionPermit::bypassed(lane, reason));
                }
                EnqueueOutcome::Queued(ticket) => {
                    let (admit, admitted) = oneshot::channel();
                    let waiter = Waiter { admit, position: 0 };
                    inner.waiters.insert(ticket, waiter);
                    self.shared.pump(&mut inner);
                    (ticket, admitted)
                }
            }
        };
        // Dropped before admission (the caller stopped waiting), the place leaves the line.
        let place = Place {
            shared: Arc::clone(&self.shared),
            ticket,
        };
        let waited_ms = admitted
            .await
            .map_err(|_| ContractError::Other("the concurrency pool closed".to_owned()))?;
        Ok(ExecutionPermit::granted(
            lane,
            Duration::from_millis(waited_ms),
            place,
        ))
    }
}

/// The caps in `settings.json`, or the defaults when it has none (forward-compatible key-by-key
/// read so an unrecognized value in an unrelated setting never drops concurrency caps).
pub async fn load_concurrency_settings(data_dir: &Path) -> ConcurrencySettings {
    read_user_settings(data_dir)
        .await
        .map_or_default(|settings| settings.concurrency_or_default())
}

/// `GET` and `PATCH /settings/concurrency` (nested under `/api`).
pub fn concurrency_router() -> Router<AppState> {
    Router::new().route(
        "/settings/concurrency",
        get(get_concurrency).patch(patch_concurrency),
    )
}

async fn get_concurrency(
    State(state): State<AppState>,
) -> Result<Json<ConcurrencySettings>, Spec002ApiError> {
    let settings = read_user_settings(&state.data_dir).await?;
    Ok(Json(settings.concurrency_or_default()))
}

fn invalid(field: &str, code: &str, message: String) -> Spec002ApiError {
    let error = FieldValidationError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: message.clone(),
    };
    Spec002ApiError::unprocessable(message, vec![error])
}

/// Changes only the caps the body names (a `null` resets one), saves them in `settings.json`
/// and applies them to the live pool, through the one settings write path. Refuses corrupt
/// `settings.json` instead of resetting sibling caps to defaults.
async fn patch_concurrency(
    State(state): State<AppState>,
    Json(raw): Json<Value>,
) -> Result<Json<ConcurrencySettings>, Spec002ApiError> {
    let Some(patch) = raw.as_object() else {
        let message = "The body must be a JSON object.".to_owned();
        return Err(invalid("concurrency", "invalid_settings", message));
    };
    let _writing = state.settings_writes.lock().await;
    let current = read_user_settings(&state.data_dir)
        .await?
        .concurrency_or_default();
    let Ok(Value::Object(mut merged)) = serde_json::to_value(&current) else {
        return Err(Spec002ApiError::internal(
            "Failed to read the concurrency caps",
        ));
    };
    for (key, value) in patch {
        if !merged.contains_key(key) {
            let message = format!("'{key}' is not a concurrency setting.");
            return Err(invalid(key, "unknown_setting", message));
        }
        if value.is_null() {
            merged.remove(key);
        } else {
            merged.insert(key.clone(), value.clone());
        }
    }
    let next: ConcurrencySettings = serde_json::from_value(Value::Object(merged))
        .map_err(|err| invalid("concurrency", "invalid_field", err.to_string()))?;
    let body = json!({ "concurrency": &next });
    let _saved = patch_settings_locked(&state, body).await?;
    Ok(Json(next))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;
    use crate::settings::settings_file_path;

    #[tokio::test]
    async fn dropping_pool_aborts_background_outbox_task() {
        let pool = GlobalConcurrencyPool::new(ConcurrencySettings::default());
        let shared = Arc::clone(&pool.shared);
        drop(pool);
        tokio::task::yield_now().await;
        // Once the background receiver is aborted, the bounded channel closes immediately.
        assert!(shared.outbox.is_closed());
    }

    #[tokio::test]
    async fn load_concurrency_settings_preserves_caps_with_unrelated_future_enum_key()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let raw = json!({
            "after_restart": "future_mode_from_newer_version",
            "concurrency": {
                "global_max_workers": 7,
                "local_model_max_workers": 2
            }
        });
        std::fs::write(settings_file_path(tmp.path()), raw.to_string())?;

        let loaded = load_concurrency_settings(tmp.path()).await;
        assert_eq!(loaded.global_max_workers, NonZeroU32::new(7).ok_or("nz")?);
        assert_eq!(
            loaded.local_model_max_workers,
            NonZeroU32::new(2).ok_or("nz")?
        );

        // Corrupt settings.json must fail read_user_settings (used by patch_concurrency) rather
        // than silently resetting concurrency caps to defaults.
        std::fs::write(settings_file_path(tmp.path()), "{not valid json")?;
        assert!(read_user_settings(tmp.path()).await.is_err());
        Ok(())
    }
}

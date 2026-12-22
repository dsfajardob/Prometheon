//! The daemon's one watch over "Needs you" (FTR-ATTENTION): it derives the snapshot once for
//! every open tab, only when something may have changed. Three things poke it: a stored event
//! that can change the lists (`ws_routes`), a request that is not a GET answered 2xx
//! ([`poke_after_write`]) and a recorded trigger firing (`triggers_service`). Close pokes are
//! one read, reads start at least a second apart, an unchanged snapshot is sent to nobody, and
//! with no subscriber nothing is read or kept. In memory only: never stored nor replayed.
//!
//! A tab subscribes in its upgrade, before it is answered, and then reads the route; a change
//! commits, then pokes, and the read starts after the poke. The first tab while nothing is
//! kept causes one read, sent only when something poked since that tab came.

use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use flow_contracts::AttentionSnapshot;
use tokio::{
    sync::{Notify, watch},
    task::JoinHandle,
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{
    attention_routes::{KeptFacts, WORKSPACE_READ_BOUND, read_attention_cached},
    routes::AppState,
};

/// What a subscriber is handed: the snapshot last published, none while nothing is kept.
pub type AttentionReceiver = watch::Receiver<Option<Arc<AttentionSnapshot>>>;

/// How the watch paces its reads.
#[derive(Clone, Copy, Debug)]
pub struct AttentionTiming {
    /// Pokes within this time after the first are one read.
    pub settle: Duration,
    /// The least time between the starts of two reads.
    pub floor: Duration,
    /// How long one workspace may take to read.
    pub bound: Duration,
}

impl Default for AttentionTiming {
    fn default() -> Self {
        Self {
            settle: Duration::from_millis(150),
            floor: Duration::from_secs(1),
            bound: WORKSPACE_READ_BOUND,
        }
    }
}

/// `AppState::attention`.
#[derive(Debug, Default)]
pub struct AttentionWatch {
    timing: AttentionTiming,
    poked: Notify,
    pokes: AtomicU64,
    reads: AtomicU64,
    snapshot: watch::Sender<Option<Arc<AttentionSnapshot>>>,
    /// The pokes counted when the first tab came while nothing was kept. Held by a subscribe,
    /// a publish and a forget, so a tab that comes as the last one leaves is not forgotten.
    first_at: Mutex<Option<u64>>,
}

impl AttentionWatch {
    /// A watch paced by `timing` rather than the daemon's own: for tests only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_timing(timing: AttentionTiming) -> Self {
        Self {
            timing,
            ..Self::default()
        }
    }

    fn first_at(&self) -> MutexGuard<'_, Option<u64>> {
        (self.first_at.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// Something that may change the lists happened (it is committed already).
    pub fn poke(&self) {
        self.pokes.fetch_add(1, Ordering::SeqCst);
        self.poked.notify_one();
    }

    /// A tab that wants every snapshot published from now on that differs from the one kept
    /// when it came. The first one while nothing is kept causes one read.
    pub fn subscribe(&self) -> AttentionReceiver {
        let mut first_at = self.first_at();
        let rx = self.snapshot.subscribe();
        if rx.borrow().is_none() {
            first_at.get_or_insert(self.pokes());
            self.poked.notify_one();
        }
        rx
    }

    /// The pokes so far (a test hook).
    pub fn pokes(&self) -> u64 {
        self.pokes.load(Ordering::SeqCst)
    }

    /// The reads finished so far, each with its frame published or not (a test hook).
    pub fn reads(&self) -> u64 {
        self.reads.load(Ordering::SeqCst)
    }

    /// Whether a snapshot is kept: never while no tab subscribes.
    pub fn keeps_snapshot(&self) -> bool {
        self.snapshot.borrow().is_some()
    }

    fn publish(&self, snapshot: AttentionSnapshot) {
        let mut first_at = self.first_at();
        let poked_since = first_at.take().is_some_and(|at| self.pokes() > at);
        self.snapshot.send_if_modified(|kept| {
            if kept.as_deref() == Some(&snapshot) {
                return false;
            }
            // The first read is what everything is compared with; sent only after a poke.
            let send = kept.is_some() || poked_since;
            *kept = Some(Arc::new(snapshot));
            send
        });
    }

    /// Drops the snapshot when no tab is left; `false` when one came meanwhile.
    fn forget(&self) -> bool {
        let mut first_at = self.first_at();
        let nobody = self.snapshot.receiver_count() == 0;
        if nobody {
            self.snapshot.send_replace(None);
            *first_at = None;
        }
        nobody
    }
}

/// Poke site 2, a route layer of the API: a request that is not a GET (nor another method that
/// changes nothing) and answered 2xx pokes once it is answered. The body is never looked at.
pub async fn poke_after_write(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let writes = !req.method().is_safe();
    let response = next.run(req).await;
    if writes && response.status().is_success() {
        state.attention.poke();
    }
    response
}

/// Runs `state.attention` until `stop`. No store is held between reads; each read runs in its
/// own task, so one that panics or fails (the app's list of workspaces unreadable) publishes
/// nothing, keeps the last snapshot and is tried again at the next poke.
pub fn spawn(state: AppState, stop: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        let watch = Arc::clone(&state.attention);
        let nobody = || watch.snapshot.receiver_count() == 0;
        let (t, mut kept, mut served, mut last) =
            (watch.timing, KeptFacts::default(), 0, None::<Instant>);
        loop {
            let keeps = watch.keeps_snapshot();
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                // The last tab left: nothing is kept.
                () = watch.snapshot.closed(), if keeps => {
                    if watch.forget() {
                        kept = KeptFacts::default();
                    }
                    continue;
                }
                () = watch.poked.notified() => {}
            }
            if nobody() || (watch.keeps_snapshot() && watch.pokes() == served) {
                continue;
            }
            let now = Instant::now();
            let due = (now + t.settle).max(last.map_or(now, |at| at + t.floor));
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                () = tokio::time::sleep_until(due) => {}
            }
            if nobody() {
                continue;
            }
            (served, last) = (watch.pokes(), Some(Instant::now()));
            let job_state = state.clone();
            let mut job = tokio::spawn(async move {
                let read = read_attention_cached(&job_state, t.bound, &mut kept).await;
                (kept, read)
            });
            let done = tokio::select! {
                biased;
                () = stop.cancelled() => {
                    job.abort();
                    break;
                }
                done = &mut job => done,
            };
            kept = match done {
                Ok((facts, Ok(read))) => {
                    watch.publish(read.snapshot);
                    facts
                }
                Ok((facts, Err(_))) => facts,
                Err(err) => {
                    tracing::warn!(error = %err, "a read of Needs you failed; the watch goes on");
                    KeptFacts::default()
                }
            };
            watch.reads.fetch_add(1, Ordering::SeqCst);
        }
        watch.forget();
    })
}

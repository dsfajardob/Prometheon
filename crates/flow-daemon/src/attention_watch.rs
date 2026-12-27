//! The daemon's one watch over "Needs you" (FTR-ATTENTION): it derives the snapshot once for
//! every open tab, only when something may have changed. Three things poke it: a stored event
//! that can change the lists (`ws_routes`), a request that is not a GET answered 2xx
//! ([`poke_after_write`]) and a recorded trigger firing (`triggers_service`). Close pokes are
//! one read, reads start at least a second apart, an unchanged snapshot is sent to nobody, and
//! with no subscriber nothing is read or kept. In memory only: never stored nor replayed.
//!
//! A tab subscribes once its socket listens to the stores, and is sent the snapshot kept then;
//! the first tab while nothing is kept causes one read, sent to every tab. A change commits,
//! then pokes, and the read starts after the poke. A read that left a project out for a passing
//! reason, or failed, is followed by another one by itself after [`AttentionTiming::retry`].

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
    attention_routes::{KEEP_FOR, KeptFacts, WORKSPACE_READ_BOUND, read_attention_cached},
    routes::AppState,
    workspace_stores::warn_due,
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
    /// After a read that left a project out for a passing reason, or failed, the next one.
    pub retry: Duration,
}

/// [`AttentionTiming::retry`] once what failed has kept failing for ten minutes.
const SLOW_RETRY: Duration = Duration::from_secs(60);

impl Default for AttentionTiming {
    fn default() -> Self {
        Self {
            settle: Duration::from_millis(150),
            floor: Duration::from_secs(1),
            bound: WORKSPACE_READ_BOUND,
            retry: Duration::from_secs(5),
        }
    }
}

/// `AppState::attention`.
#[derive(Debug, Default)]
pub struct AttentionWatch {
    poked: Notify,
    pokes: AtomicU64,
    reads: AtomicU64,
    snapshot: watch::Sender<Option<Arc<AttentionSnapshot>>>,
    /// The pace of its reads. Held by a subscribe and a forget, so a tab that comes as the last
    /// one leaves is read for.
    pace: Mutex<AttentionTiming>,
}

impl AttentionWatch {
    /// Paces the reads by `timing` rather than the daemon's own: for tests only.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_timing(&self, timing: AttentionTiming) {
        *self.pace() = timing;
    }

    fn pace(&self) -> MutexGuard<'_, AttentionTiming> {
        (self.pace.lock()).unwrap_or_else(PoisonError::into_inner)
    }

    /// Something that may change the lists happened (it is committed already).
    pub fn poke(&self) {
        self.pokes.fetch_add(1, Ordering::SeqCst);
        self.poked.notify_one();
    }

    /// A tab: it is handed the snapshot kept now, and then every one published that differs
    /// from the last. The first one while nothing is kept causes one read.
    pub fn subscribe(&self) -> AttentionReceiver {
        let _pace = self.pace();
        let mut rx = self.snapshot.subscribe();
        if rx.borrow().is_some() {
            rx.mark_changed();
        }
        self.poked.notify_one();
        rx
    }

    /// Whether a tab watches now: it shows what is new itself.
    pub fn has_tabs(&self) -> bool {
        self.snapshot.receiver_count() > 0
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

    /// Sends `snapshot` to every tab unless it is the one kept.
    fn publish(&self, snapshot: AttentionSnapshot) {
        self.snapshot.send_if_modified(|kept| {
            let send = kept.as_deref() != Some(&snapshot);
            *kept = Some(Arc::new(snapshot));
            send
        });
    }

    /// Drops the snapshot when no tab is left; `false` when one came meanwhile.
    fn forget(&self) -> bool {
        let _pace = self.pace();
        let nobody = self.snapshot.receiver_count() == 0;
        if nobody {
            self.snapshot.send_replace(None);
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
/// nothing, keeps the last snapshot and is tried again after the retry.
pub fn spawn(state: AppState, stop: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        let watch = Arc::clone(&state.attention);
        let nobody = || watch.snapshot.receiver_count() == 0;
        let (mut kept, mut served, mut last, mut again, mut err_since) = (
            KeptFacts::default(),
            0,
            None::<Instant>,
            None,
            None::<Instant>,
        );
        loop {
            let keeps = watch.keeps_snapshot();
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                // The last tab left: nothing is kept, nothing is read again.
                () = watch.snapshot.closed(), if keeps || again.is_some() => {
                    if watch.forget() {
                        (kept, again, err_since) = (KeptFacts::default(), None, None);
                    }
                    continue;
                }
                () = watch.poked.notified() => {}
                () = tokio::time::sleep(again.unwrap_or_default()), if again.is_some() => {}
            }
            let t = *watch.pace();
            if nobody() || (again.is_none() && watch.keeps_snapshot() && watch.pokes() == served) {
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
            // Counted before it is published: a tab that got a frame finds its read counted.
            watch.reads.fetch_add(1, Ordering::SeqCst);
            let wait = |slow| if slow { SLOW_RETRY } else { t.retry };
            (kept, again) = match done {
                Ok((facts, Ok(read))) => {
                    err_since = None;
                    let passing = read.left_out.iter().any(|l| l.why.passes());
                    let slow = facts.failing_long(std::time::Instant::now());
                    watch.publish(read.snapshot);
                    (facts, passing.then(|| wait(slow)))
                }
                Ok((facts, Err(_))) => {
                    let since = *err_since.get_or_insert_with(Instant::now);
                    (facts, Some(wait(since.elapsed() >= KEEP_FOR)))
                }
                Err(err) => {
                    if warn_due(":attention_watch") {
                        tracing::warn!(error = %err, "a read of Needs you failed; the watch goes on");
                    }
                    let since = *err_since.get_or_insert_with(Instant::now);
                    (
                        KeptFacts::default(),
                        Some(wait(since.elapsed() >= KEEP_FOR)),
                    )
                }
            };
        }
        watch.forget();
    })
}

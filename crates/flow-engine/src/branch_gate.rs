//! How many branches of one run work at once, and when its nodes waited in line (FTR-QUEUE).
//!
//! A run in a Git workspace caps its branches at the daemon's live global cap: the cap is read
//! again each time a node asks, so a new cap applies to the next node and a raised one wakes
//! the nodes waiting. The cap covers what the daemon-wide pool does not: preparing a node's
//! worktree, code nodes and the `Running` state. [`QueueWaits`] keeps when nodes waited, so the
//! coordinator can keep that time out of their loop's timeout.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use flow_contracts::NodeId;
use tokio::sync::{Notify, watch};

/// The places for branches of one run, under a cap read from `cap` at every ask.
pub(crate) struct BranchGate {
    cap: watch::Receiver<usize>,
    running: Mutex<usize>,
    freed: Notify,
}

/// A branch's place; dropping it lets the next branch in.
pub(crate) struct BranchSlot(Arc<BranchGate>);

impl Drop for BranchSlot {
    fn drop(&mut self) {
        let mut running = self.0.running();
        *running = running.saturating_sub(1);
        drop(running);
        self.0.freed.notify_waiters();
    }
}

impl BranchGate {
    /// A gate under the live `cap` (a cap of 0 counts as 1).
    pub(crate) fn new(cap: watch::Receiver<usize>) -> Arc<Self> {
        Arc::new(Self {
            cap,
            running: Mutex::new(0),
            freed: Notify::new(),
        })
    }

    /// A gate whose cap never changes.
    pub(crate) fn fixed(cap: usize) -> Arc<Self> {
        // The sender is dropped: `enter` then waits only for freed places.
        Self::new(watch::channel(cap).1)
    }

    fn running(&self) -> MutexGuard<'_, usize> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn try_enter(self: &Arc<Self>) -> Option<BranchSlot> {
        let cap = (*self.cap.borrow()).max(1);
        let mut running = self.running();
        (*running < cap).then(|| {
            *running += 1;
            BranchSlot(Arc::clone(self))
        })
    }

    /// Waits until a branch fits under the cap as it is now. Dropping the future leaves the line.
    pub(crate) async fn enter(self: &Arc<Self>) -> BranchSlot {
        let mut cap = self.cap.clone();
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            if let Some(slot) = self.try_enter() {
                return slot;
            }
            tokio::select! {
                () = &mut freed => {}
                changed = cap.changed() => {
                    if changed.is_err() {
                        freed.await;
                    }
                }
            }
        }
    }
}

/// When nodes of one run waited in line for a place to run, by node, until the coordinator
/// takes them as the node ends: that time does not count toward the node's loop timeout.
#[derive(Debug, Default)]
pub struct QueueWaits(Mutex<BTreeMap<NodeId, Vec<(Instant, Instant)>>>);

impl QueueWaits {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<NodeId, Vec<(Instant, Instant)>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `node` waited in line from `from` to `to`.
    pub fn record(&self, node: &NodeId, from: Instant, to: Instant) {
        if to > from {
            self.lock()
                .entry(node.clone())
                .or_default()
                .push((from, to));
        }
    }

    pub(crate) fn take(&self, node: &NodeId) -> Vec<(Instant, Instant)> {
        self.lock().remove(node).unwrap_or_default()
    }
}

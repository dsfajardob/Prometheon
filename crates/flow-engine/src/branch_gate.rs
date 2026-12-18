//! How many branches of one run work at once, and when its nodes waited in line (FTR-QUEUE).
//!
//! A run in a Git workspace caps its branches at the daemon's live global cap: the cap is read
//! again each time a node asks, so a new cap applies to the next node and a raised one wakes
//! the nodes waiting. The cap covers what the daemon-wide pool does not: preparing a node's
//! worktree, code nodes and the `Running` state. [`QueueWaits`] keeps when nodes waited, so the
//! coordinator can keep that time out of their loop's timeout.

use std::{
    collections::{BTreeMap, BTreeSet},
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
/// takes them as the node ends: that time does not count toward the node's loop timeout. A
/// drain of the run takes the nodes still in line out of it (they never start).
#[derive(Debug)]
pub struct QueueWaits {
    waits: Mutex<BTreeMap<NodeId, Vec<(Instant, Instant)>>>,
    /// `true` once the run drains: nobody waits in line any more.
    drained: watch::Sender<bool>,
    /// Nodes that left the line before their process started, until the coordinator takes them.
    left_line: Mutex<BTreeSet<NodeId>>,
}

impl Default for QueueWaits {
    fn default() -> Self {
        Self {
            waits: Mutex::default(),
            drained: watch::channel(false).0,
            left_line: Mutex::default(),
        }
    }
}

impl QueueWaits {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<NodeId, Vec<(Instant, Instant)>>> {
        self.waits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn left(&self) -> MutexGuard<'_, BTreeSet<NodeId>> {
        self.left_line
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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

    /// Resolves once the run drains (at once when it already has).
    pub async fn drained(&self) {
        let mut drained = self.drained.subscribe();
        // The sender lives as long as `self`, so the wait ends only on a drain.
        let _ = drained.wait_for(|d| *d).await;
    }

    /// `node` left the line before its process started (a drain or a stop came first).
    pub fn leave_line(&self, node: &NodeId) {
        self.left().insert(node.clone());
    }

    /// The run drains: the nodes waiting in line leave it.
    pub(crate) fn drain(&self) {
        self.drained.send_replace(true);
    }

    /// A new run: nobody is held out of the line.
    pub(crate) fn reopen(&self) {
        self.drained.send_replace(false);
        self.left().clear();
    }

    /// Whether `node` left the line before it started (and forgets it).
    pub(crate) fn take_left_line(&self, node: &NodeId) -> bool {
        self.left().remove(node)
    }
}

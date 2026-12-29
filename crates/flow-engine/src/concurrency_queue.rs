//! Pure line for places to run (FTR-QUEUE): who may start an agent invocation now under the
//! daemon-wide caps of `ConcurrencySettings`.
//!
//! The state holds no clock, no lock and no I/O: the daemon's `ExecutionPermitPool` (QUEUE-03)
//! owns one behind a mutex, passes `now_ms` in, turns each [`Admitted`] into an
//! `ExecutionPermit` and reports [`ConcurrencyQueueState::positions`] as
//! `SessionEvent::NodeQueueUpdated`.
//!
//! Order of admission: a judge goes before ordinary work; within a lane the session served
//! least recently goes first (round-robin), then the earlier arrival. A session tree takes its
//! turn as one session, its top; a run without a session takes its turn as a session of its own. A job whose caps are full is skipped, so it never
//! blocks a job behind it that can start.
//!
//! One at a time (ASSET-08): a job that names Library tools only one run may use starts only
//! when no running job holds any of them, and holds them all until it gives its place back.
//! It takes them all at once or none, so no order of ids is needed and nothing can deadlock;
//! while it waits it holds nothing, so a job behind it that needs none of the held tools starts.

use std::collections::BTreeMap;

use flow_contracts::session_runtime::{ConcurrencySettings, ExecutionLane, PermitBypassReason};
use flow_contracts::traits::ExecutionPermitRequest;
use flow_contracts::{HarnessId, LibraryItemId, NodeId, RunId, SessionId};

/// One request in line or running; issued by [`ConcurrencyQueueState::enqueue`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QueueTicket(u64);

/// What [`ConcurrencyQueueState::enqueue`] did with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnqueueOutcome {
    /// Runs at once without a place and without counting against any cap.
    Bypassed(PermitBypassReason),
    /// Waits in line; [`ConcurrencyQueueState::admit_ready`] lets it in.
    Queued(QueueTicket),
}

/// A job that got its place; give it back with [`ConcurrencyQueueState::release`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admitted {
    pub ticket: QueueTicket,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub lane: ExecutionLane,
    /// Time in line, left out of the node's working time.
    pub waited_ms: u64,
}

/// Where a waiting job stands: `position_ahead` jobs are let in before it if no place
/// frees up out of order. The event's 1-based `position` is `position_ahead + 1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuePosition {
    pub ticket: QueueTicket,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub lane: ExecutionLane,
    pub position_ahead: u32,
}

/// The turn-taking unit of the round-robin.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FairnessKey {
    Session(SessionId),
    Run(RunId),
}

#[derive(Clone, Debug)]
struct Waiting {
    ticket: QueueTicket,
    key: FairnessKey,
    request: ExecutionPermitRequest,
    enqueued_at_ms: u64,
}

#[derive(Clone, Debug)]
struct Running {
    key: FairnessKey,
    harness_id: HarnessId,
    local_model: bool,
    exclusive_items: Vec<LibraryItemId>,
}

/// The pure line and the places in use, under one `ConcurrencySettings`.
#[derive(Clone, Debug)]
pub struct ConcurrencyQueueState {
    settings: ConcurrencySettings,
    waiting: Vec<Waiting>,
    running: BTreeMap<QueueTicket, Running>,
    /// Admission sequence number of each key's latest admission; a key not here was never
    /// served (or had nothing left) and goes first.
    last_served: BTreeMap<FairnessKey, u64>,
    next_ticket: u64,
    admissions: u64,
}

impl ConcurrencyQueueState {
    #[must_use]
    pub fn new(settings: ConcurrencySettings) -> Self {
        Self {
            settings,
            waiting: Vec::new(),
            running: BTreeMap::new(),
            last_served: BTreeMap::new(),
            next_ticket: 0,
            admissions: 0,
        }
    }

    /// New caps apply from the next [`Self::admit_ready`]; jobs already running keep their
    /// place even when a cap went down.
    pub fn set_settings(&mut self, settings: ConcurrencySettings) {
        self.settings = settings;
    }

    /// Puts `request` in line, or lets it through at once when it carries a bypass reason (an
    /// agent consulting a peer while holding its own place must not wait for a second one).
    pub fn enqueue(&mut self, request: ExecutionPermitRequest, now_ms: u64) -> EnqueueOutcome {
        if let Some(reason) = request.bypass {
            return EnqueueOutcome::Bypassed(reason);
        }
        let ticket = QueueTicket(self.next_ticket);
        self.next_ticket = self.next_ticket.saturating_add(1);
        // A child session takes its turn with its whole tree, as its top session.
        let key = match request
            .top_session_id
            .as_ref()
            .or(request.session_id.as_ref())
        {
            Some(session_id) => FairnessKey::Session(session_id.clone()),
            None => FairnessKey::Run(request.run_id.clone()),
        };
        self.waiting.push(Waiting {
            ticket,
            key,
            request,
            enqueued_at_ms: now_ms,
        });
        EnqueueOutcome::Queued(ticket)
    }

    /// Lets in every waiting job that fits under all caps, in admission order. Call it after
    /// [`Self::enqueue`], [`Self::release`], [`Self::cancel`] and [`Self::set_settings`].
    pub fn admit_ready(&mut self, now_ms: u64) -> Vec<Admitted> {
        let mut admitted = Vec::new();
        while let Some(index) = pick_next(&self.waiting, &self.last_served, |job| {
            self.fits(&job.request)
        }) {
            let job = self.waiting.swap_remove(index);
            self.admissions = self.admissions.saturating_add(1);
            self.last_served.insert(job.key.clone(), self.admissions);
            self.running.insert(
                job.ticket,
                Running {
                    key: job.key,
                    harness_id: job.request.harness_id,
                    local_model: job.request.local_model,
                    exclusive_items: job.request.exclusive_items,
                },
            );
            admitted.push(Admitted {
                ticket: job.ticket,
                run_id: job.request.run_id,
                node_id: job.request.node_id,
                lane: job.request.lane,
                waited_ms: now_ms.saturating_sub(job.enqueued_at_ms),
            });
        }
        admitted
    }

    /// Gives a running job's place back. Returns false for a ticket that holds no place.
    ///
    /// Hook for QUEUE-03: a node that stops at a human gate must not hold its place while it
    /// waits for the user; the pool releases it here and enqueues the node again on resume.
    pub fn release(&mut self, ticket: QueueTicket) -> bool {
        let Some(job) = self.running.remove(&ticket) else {
            return false;
        };
        self.forget_if_idle(&job.key);
        true
    }

    /// Takes a waiting job out of line (its caller stopped waiting). Returns false for a
    /// ticket that is not waiting.
    pub fn cancel(&mut self, ticket: QueueTicket) -> bool {
        let Some(index) = self.waiting.iter().position(|job| job.ticket == ticket) else {
            return false;
        };
        let job = self.waiting.swap_remove(index);
        self.forget_if_idle(&job.key);
        true
    }

    /// Every waiting job in admission order, with how many go before it. Caps are left out:
    /// the order is who gets the next free place that fits.
    #[must_use]
    pub fn positions(&self) -> Vec<QueuePosition> {
        let mut rest: Vec<&Waiting> = self.waiting.iter().collect();
        let mut served = self.last_served.clone();
        let mut order = Vec::with_capacity(rest.len());
        let mut sequence = self.admissions;
        let mut ahead: u32 = 0;
        while let Some(index) = pick_next(&rest, &served, |_| true) {
            let job = rest.swap_remove(index);
            sequence = sequence.saturating_add(1);
            served.insert(job.key.clone(), sequence);
            order.push(QueuePosition {
                ticket: job.ticket,
                run_id: job.request.run_id.clone(),
                node_id: job.request.node_id.clone(),
                lane: job.request.lane,
                position_ahead: ahead,
            });
            ahead = ahead.saturating_add(1);
        }
        order
    }

    fn fits(&self, request: &ExecutionPermitRequest) -> bool {
        if self.running.len() >= cap(self.settings.global_max_workers) {
            return false;
        }
        let harness_limit = self
            .settings
            .per_harness_caps
            .get(&request.harness_id)
            .map(|&limit| cap(limit));
        let local_limit = request
            .local_model
            .then(|| cap(self.settings.local_model_max_workers));
        let mut on_harness = 0usize;
        let mut local = 0usize;
        for job in self.running.values() {
            if let Some(limit) = harness_limit
                && job.harness_id == request.harness_id
            {
                on_harness += 1;
                if on_harness >= limit {
                    return false;
                }
            }
            if let Some(limit) = local_limit
                && job.local_model
            {
                local += 1;
                if local >= limit {
                    return false;
                }
            }
            if !request.exclusive_items.is_empty()
                && job
                    .exclusive_items
                    .iter()
                    .any(|item| request.exclusive_items.contains(item))
            {
                return false;
            }
        }
        true
    }

    /// Drops a key's round-robin history once it has nothing waiting or running, so the map
    /// stays as small as the set of active sessions.
    fn forget_if_idle(&mut self, key: &FairnessKey) {
        let busy = self.waiting.iter().any(|job| &job.key == key)
            || self.running.values().any(|job| &job.key == key);
        if !busy {
            self.last_served.remove(key);
        }
    }
}

fn cap(value: std::num::NonZeroU32) -> usize {
    usize::try_from(value.get()).unwrap_or(usize::MAX)
}

fn lane_rank(lane: ExecutionLane) -> u8 {
    match lane {
        ExecutionLane::Judge => 0,
        ExecutionLane::Normal => 1,
    }
}

/// The index of the job let in next among those `eligible`: judge lane first, then the key
/// served least recently, then the earliest ticket.
fn pick_next<W: std::borrow::Borrow<Waiting>>(
    waiting: &[W],
    last_served: &BTreeMap<FairnessKey, u64>,
    eligible: impl Fn(&Waiting) -> bool,
) -> Option<usize> {
    waiting
        .iter()
        .enumerate()
        .filter(|(_, job)| eligible((*job).borrow()))
        .min_by_key(|(_, job)| {
            let job: &Waiting = (*job).borrow();
            (
                lane_rank(job.request.lane),
                last_served.get(&job.key).copied().unwrap_or(0),
                job.ticket,
            )
        })
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    fn nz(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN)
    }

    fn settings(global: u32, local: u32, harness: &[(&str, u32)]) -> ConcurrencySettings {
        ConcurrencySettings {
            global_max_workers: nz(global),
            local_model_max_workers: nz(local),
            per_harness_caps: harness
                .iter()
                .map(|(id, n)| (HarnessId(id.to_string()), nz(*n)))
                .collect(),
        }
    }

    fn req(session: Option<&str>, node: &str, harness: &str) -> ExecutionPermitRequest {
        ExecutionPermitRequest {
            run_id: RunId(format!("run_{}", session.unwrap_or(node))),
            node_id: NodeId(node.to_string()),
            session_id: session.map(|s| SessionId(s.to_string())),
            top_session_id: None,
            harness_id: HarnessId(harness.to_string()),
            local_model: false,
            lane: ExecutionLane::Normal,
            bypass: None,
            exclusive_items: Vec::new(),
        }
    }

    fn queue(state: &mut ConcurrencyQueueState, r: ExecutionPermitRequest) -> QueueTicket {
        match state.enqueue(r, 0) {
            EnqueueOutcome::Queued(ticket) => ticket,
            EnqueueOutcome::Bypassed(reason) => panic!("unexpected bypass {reason:?}"),
        }
    }

    fn nodes(admitted: &[Admitted]) -> Vec<&str> {
        admitted.iter().map(|a| a.node_id.0.as_str()).collect()
    }

    #[test]
    fn caps_apply_together_global_harness_and_local() {
        // (settings, requests as (node, harness, local), expected first admissions)
        let local = |node: &str, harness: &str| {
            let mut r = req(None, node, harness);
            r.local_model = true;
            r
        };
        let cases: Vec<(ConcurrencySettings, Vec<ExecutionPermitRequest>, Vec<&str>)> = vec![
            (
                settings(2, 4, &[]),
                vec![
                    req(None, "a", "h1"),
                    req(None, "b", "h1"),
                    req(None, "c", "h2"),
                ],
                vec!["a", "b"],
            ),
            (
                settings(4, 4, &[("h1", 1)]),
                vec![
                    req(None, "a", "h1"),
                    req(None, "b", "h1"),
                    req(None, "c", "h2"),
                ],
                vec!["a", "c"],
            ),
            (
                settings(4, 1, &[]),
                vec![local("a", "h1"), local("b", "h2"), req(None, "c", "h2")],
                vec!["a", "c"],
            ),
        ];
        for (settings, requests, expected) in cases {
            let mut state = ConcurrencyQueueState::new(settings);
            for r in requests {
                queue(&mut state, r);
            }
            assert_eq!(nodes(&state.admit_ready(10)), expected);
            assert!(state.admit_ready(10).is_empty());
        }
    }

    #[test]
    fn cap_two_round_robin_between_two_sessions() {
        let mut state = ConcurrencyQueueState::new(settings(2, 1, &[]));
        let mut tickets = BTreeMap::new();
        for node in ["a1", "a2", "a3", "a4"] {
            tickets.insert(node, queue(&mut state, req(Some("ses_a"), node, "h")));
        }
        for node in ["b1", "b2"] {
            tickets.insert(node, queue(&mut state, req(Some("ses_b"), node, "h")));
        }
        let first = state.admit_ready(5);
        assert_eq!(nodes(&first), ["a1", "b1"]);
        assert!(first.iter().all(|a| a.waited_ms == 5));
        let mut order = Vec::new();
        for done in ["a1", "b1", "a2", "b2", "a3"] {
            assert!(state.release(tickets[done]));
            order.extend(nodes(&state.admit_ready(9)).into_iter().map(str::to_string));
        }
        assert_eq!(order, ["a2", "b2", "a3", "a4"]);
        assert!(!state.release(tickets["a1"]));
    }

    #[test]
    fn a_session_tree_takes_one_turn_and_a_parent_waiting_on_its_child_holds_no_place() {
        // One place. The top session's agent runs; then its flow step waits for the child, and
        // the child's flow step for the grandchild, without asking for a place (G20).
        let mut state = ConcurrencyQueueState::new(settings(1, 1, &[]));
        let inside = |session: &str, node: &str| {
            let mut r = req(Some(session), node, "h");
            r.top_session_id = Some(SessionId("ses_top".to_string()));
            r
        };
        let plan = queue(&mut state, req(Some("ses_top"), "plan", "h"));
        assert_eq!(nodes(&state.admit_ready(0)), ["plan"]);
        let mut tickets = BTreeMap::new();
        tickets.insert("b1", queue(&mut state, req(Some("ses_b"), "b1", "h")));
        tickets.insert("c1", queue(&mut state, inside("ses_child", "c1")));
        tickets.insert("b2", queue(&mut state, req(Some("ses_b"), "b2", "h")));
        tickets.insert("g1", queue(&mut state, inside("ses_grandchild", "g1")));
        // The tree was served last, so the other session goes first; then they take turns.
        let order: Vec<String> = state.positions().into_iter().map(|p| p.node_id.0).collect();
        assert_eq!(order, ["b1", "c1", "b2", "g1"]);
        assert!(state.release(plan));
        let mut admitted = nodes(&state.admit_ready(1)).join(",");
        for done in ["b1", "c1", "b2"] {
            assert!(state.release(tickets[done]));
            admitted = format!("{admitted},{}", nodes(&state.admit_ready(2)).join(","));
        }
        // The grandchild works under the one place while both sessions above it wait.
        assert_eq!(admitted, "b1,c1,b2,g1");
        assert!(state.positions().is_empty());
    }

    #[test]
    fn judge_jumps_ahead_of_ordinary_work() {
        let mut state = ConcurrencyQueueState::new(settings(1, 1, &[]));
        let running = queue(&mut state, req(Some("ses_a"), "w0", "h"));
        assert_eq!(nodes(&state.admit_ready(0)), ["w0"]);
        queue(&mut state, req(Some("ses_a"), "w1", "h"));
        queue(&mut state, req(Some("ses_b"), "w2", "h"));
        let mut judge = req(Some("ses_a"), "judge", "h");
        judge.lane = ExecutionLane::Judge;
        queue(&mut state, judge);
        assert_eq!(state.positions()[0].node_id.0, "judge");
        state.release(running);
        let admitted = state.admit_ready(1);
        assert_eq!(nodes(&admitted), ["judge"]);
        assert_eq!(admitted[0].lane, ExecutionLane::Judge);
    }

    #[test]
    fn consultation_bypasses_full_slots() {
        let mut state = ConcurrencyQueueState::new(settings(1, 1, &[("h", 1)]));
        queue(&mut state, req(Some("ses_a"), "w0", "h"));
        state.admit_ready(0);
        queue(&mut state, req(Some("ses_a"), "w1", "h"));
        let mut consult = req(Some("ses_a"), "peer", "h");
        consult.bypass = Some(PermitBypassReason::Consultation);
        assert_eq!(
            state.enqueue(consult, 0),
            EnqueueOutcome::Bypassed(PermitBypassReason::Consultation)
        );
        assert_eq!(state.positions().len(), 1);
        assert!(state.admit_ready(0).is_empty());
    }

    #[test]
    fn positions_count_exactly_who_goes_first() {
        let mut state = ConcurrencyQueueState::new(settings(1, 1, &[]));
        let busy = queue(&mut state, req(Some("ses_a"), "a0", "h"));
        state.admit_ready(0);
        let a1 = queue(&mut state, req(Some("ses_a"), "a1", "h"));
        queue(&mut state, req(Some("ses_a"), "a2", "h"));
        queue(&mut state, req(Some("ses_b"), "b1", "h"));
        queue(&mut state, req(None, "solo", "h"));
        let mut judge = req(Some("ses_b"), "j", "h");
        judge.lane = ExecutionLane::Judge;
        queue(&mut state, judge);
        let order = |state: &ConcurrencyQueueState| -> Vec<(String, u32)> {
            state
                .positions()
                .into_iter()
                .map(|p| (p.node_id.0, p.position_ahead))
                .collect()
        };
        let expected = |list: &[(&str, u32)]| -> Vec<(String, u32)> {
            list.iter().map(|(n, p)| (n.to_string(), *p)).collect()
        };
        assert_eq!(
            order(&state),
            expected(&[("j", 0), ("solo", 1), ("a1", 2), ("b1", 3), ("a2", 4)])
        );
        assert!(state.cancel(a1));
        assert!(!state.cancel(a1));
        state.release(busy);
        assert_eq!(nodes(&state.admit_ready(3)), ["j"]);
        assert_eq!(
            order(&state),
            expected(&[("solo", 0), ("a2", 1), ("b1", 2)])
        );
    }

    fn tool_job(node: &str, items: &[&str]) -> ExecutionPermitRequest {
        let mut r = req(None, node, "h");
        r.exclusive_items = items.iter().map(|i| LibraryItemId(i.to_string())).collect();
        r
    }

    #[test]
    fn a_job_naming_a_held_tool_waits_though_a_place_is_free_and_its_wait_counts() {
        let mut state = ConcurrencyQueueState::new(settings(4, 4, &[]));
        let first = queue(&mut state, tool_job("a", &["lib_x"]));
        assert_eq!(nodes(&state.admit_ready(0)), ["a"]);
        queue(&mut state, tool_job("b", &["lib_x"]));
        assert!(state.admit_ready(10).is_empty(), "b waits for lib_x");
        assert!(state.release(first));
        let admitted = state.admit_ready(25);
        assert_eq!(nodes(&admitted), ["b"]);
        assert_eq!(admitted[0].waited_ms, 25);
    }

    #[test]
    fn a_job_takes_all_its_tools_or_none_and_jobs_behind_it_needing_no_held_one_start() {
        let mut state = ConcurrencyQueueState::new(settings(4, 4, &[]));
        // c holds lib_x; d needs both and takes neither while it waits, so e (lib_y) and
        // f (no tool) behind it start.
        let c = queue(&mut state, tool_job("c", &["lib_x"]));
        let d = queue(&mut state, tool_job("d", &["lib_x", "lib_y"]));
        let e = queue(&mut state, tool_job("e", &["lib_y"]));
        queue(&mut state, tool_job("f", &[]));
        assert_eq!(nodes(&state.admit_ready(0)), ["c", "e", "f"]);
        // g names the same two tools in the opposite order: both d and g run in the end.
        let g = queue(&mut state, tool_job("g", &["lib_y", "lib_x"]));
        let mut order = Vec::new();
        for done in [c, e, d, g] {
            assert!(state.release(done));
            order.push(nodes(&state.admit_ready(1)).join(","));
        }
        assert_eq!(order, ["", "d", "g", ""]);
    }

    #[test]
    fn a_bypassed_job_holds_no_tool_and_waits_for_none() {
        let mut state = ConcurrencyQueueState::new(settings(2, 2, &[]));
        let consult = || {
            let mut r = tool_job("peer", &["lib_x"]);
            r.bypass = Some(PermitBypassReason::Consultation);
            r
        };
        let bypassed = EnqueueOutcome::Bypassed(PermitBypassReason::Consultation);
        assert_eq!(state.enqueue(consult(), 0), bypassed);
        queue(&mut state, tool_job("b", &["lib_x"]));
        assert_eq!(nodes(&state.admit_ready(0)), ["b"]);
        assert_eq!(state.enqueue(consult(), 0), bypassed);
    }
}

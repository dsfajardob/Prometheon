#![forbid(unsafe_code)]

//! The process watch of one run (FTR-INSIDE): which programs a run started, which it left running.
//!
//! The watch only looks: it never delays, weakens or replaces the end of a run's processes.
//! While the CLI runs, its processes are listed every `poll_secs` on a blocking thread that holds
//! no sender, one look at a time (a full live channel pauses the looks). A process is its pid
//! with its start token (another token is another process; no token, never kept). It is kept
//! once seen in two looks (a listing, or an identity read with its token) and either watched
//! `min_duration_secs` from the watch's own first sighting (wall-clock: a clock set back delays
//! it) or alive at the run's end; at most `max_per_run`, plus up to [`LEFT_RUNNING_OVER_CAP`] left
//! running, the rest counted in `processes_more` (a lower bound). A missing or empty listing
//! never ends a row; another token or a pid gone does. A CLI that ended by itself gets a last
//! look before its group is cleaned up, the identities of those held (never a listing); a run
//! stopped, cancelled or cut is ended first and its rows held after the newest look count as
//! alive. One alive was left running, and the cleanup ends it when in the run's group
//! (`ended_by: run`). Changes go as `HarnessInsideNote` lines on the live channel (the last one
//! best effort), each row whole, by the newest program name through `describe` with no command
//! line: no argument or environment is read.
//!
//! KNOWN LIMITS: a process outside the run's group is found only through its parent; one whose
//! parent ended before any look (a tool shell that starts `server &` in a group of its own and
//! returns within one interval) is never seen, nor is one started after the last look. Windows:
//! a member's pid taken by a process outside the job can be kept after one listing (no job check).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use flow_contracts::{
    HarnessInsideNote, NodeId, ProcessEndedBy, ProcessWatchPolicy, ProcessWatchSettings,
    RawLogChunk, RunProcessRecord, now_utc_ms,
};
use tokio::{process::Child, sync::mpsc, task::JoinHandle, time::Instant};

use crate::{
    platform::{ProcessTreeGuard, RUN_PROCESSES_LISTED_MAX, RunProcess, inspect_process_identity},
    runner::system_chunk,
};

/// All the watch adds to the end of a run that ended by itself: its last look and its last note.
const END_BOUND: Duration = Duration::from_secs(1);

/// Rows of processes left running kept beyond `max_per_run`.
const LEFT_RUNNING_OVER_CAP: u32 = 50;

type Identities = Vec<(u32, Option<String>)>;

/// What one look saw. An identity is the start token a pid has now, `None` when no process has
/// that pid; a pid that could not be read is left out.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Look {
    /// While the CLI runs: the listing, and the identities of the held processes it lacks.
    During {
        listing: Vec<RunProcess>,
        identities: Identities,
    },
    /// After the CLI is done, before its group is cleaned up: the identities of those held.
    Last { identities: Identities },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Standing {
    #[default]
    Seen,
    Kept,
    OverLimit,
}

/// One process held by the watch, as last seen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Watched {
    pid: u32,
    /// The first parent known: a parent that ends hands its children on.
    parent_pid: Option<u32>,
    start_token: String,
    /// The newest name the OS gave, raw until `describe`; empty when none was read.
    program: String,
    in_run_group: bool,
    first_seen_utc_ms: i64,
    last_seen_utc_ms: i64,
    left_running: bool,
    looks: u32,
    standing: Standing,
    /// Kept, and changed since it was last given.
    dirty: bool,
}

/// The live processes held (one per pid, at most `max_per_run` plus one listing's worth), and
/// how many were kept and counted over the limit so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct WatchState {
    held: BTreeMap<u32, Watched>,
    kept: u32,
    more: u32,
}

/// Pure. One look folded into what the watch holds: the new state, the kept rows that are new or
/// changed (one that ended is given once more and let go; the last look gives each kept one),
/// and how many were worth keeping beyond `max_per_run` so far.
fn observe(
    mut state: WatchState,
    look: &Look,
    now_utc_ms: i64,
    settings: &ProcessWatchSettings,
) -> (WatchState, Vec<Watched>, u32) {
    let (listing, identities, last) = match look {
        Look::During {
            listing,
            identities,
        } => (listing.as_slice(), identities, false),
        Look::Last { identities } => (&[][..], identities, true),
    };
    let max = usize::try_from(settings.max_per_run).unwrap_or(usize::MAX);
    let room = max.saturating_add(RUN_PROCESSES_LISTED_MAX);
    let (mut changed, mut sighted) = (Vec::new(), BTreeSet::new());
    for listed in listing {
        let Some(token) = listed.start_token.clone() else {
            continue;
        };
        if !sighted.insert(listed.pid) {
            continue;
        }
        let differs = |row: &Watched| row.start_token != token;
        if state.held.get(&listed.pid).is_some_and(differs) {
            ended(state.held.remove(&listed.pid), &mut changed);
        }
        if !state.held.contains_key(&listed.pid) && state.held.len() < room {
            let (pid, first_seen_utc_ms) = (listed.pid, now_utc_ms);
            let row = Watched {
                pid,
                start_token: token,
                first_seen_utc_ms,
                ..Watched::default()
            };
            state.held.insert(pid, row);
        }
        if let Some(row) = state.held.get_mut(&listed.pid) {
            sight(row, now_utc_ms, Some(listed));
        }
    }
    for (pid, token_now) in identities {
        let Some(row) = state.held.get_mut(pid).filter(|_| !sighted.contains(pid)) else {
            continue;
        };
        if token_now.as_deref() == Some(row.start_token.as_str()) {
            sight(row, now_utc_ms, None);
            sighted.insert(*pid);
        } else {
            ended(state.held.remove(pid), &mut changed);
        }
    }
    let min_ms = i64::from(settings.min_duration_secs).saturating_mul(1_000);
    for (pid, row) in &mut state.held {
        let alive_at_end = last && sighted.contains(pid);
        if alive_at_end && !row.left_running {
            (row.left_running, row.dirty) = (true, true);
        }
        let lived = row.last_seen_utc_ms.saturating_sub(row.first_seen_utc_ms);
        let worth = row.looks >= 2 && (lived >= min_ms || alive_at_end);
        let over = LEFT_RUNNING_OVER_CAP * u32::from(alive_at_end);
        let fits = state.kept < settings.max_per_run.saturating_add(over);
        if worth && row.standing == Standing::OverLimit && fits {
            // Left running: never the row the cap drops.
            (row.standing, state.more) = (Standing::Seen, state.more.saturating_sub(1));
        }
        if worth && row.standing == Standing::Seen {
            row.standing = if fits {
                state.kept += 1;
                Standing::Kept
            } else {
                state.more = state.more.saturating_add(1);
                Standing::OverLimit
            };
            row.dirty = true;
        }
        if row.standing == Standing::Kept && (std::mem::take(&mut row.dirty) || last) {
            changed.push(row.clone());
        }
    }
    if last {
        state.held.clear();
    }
    let more = state.more;
    (state, changed, more)
}

/// One more look that found the process with its token; `listed` when a listing named it.
fn sight(row: &mut Watched, now_utc_ms: i64, listed: Option<&RunProcess>) {
    row.looks = row.looks.saturating_add(1);
    row.last_seen_utc_ms = now_utc_ms;
    if let Some(listed) = listed {
        let program = listed.program.as_ref().unwrap_or(&row.program).clone();
        let parent_pid = row.parent_pid.or(listed.parent_pid);
        let next = (program, parent_pid, listed.in_run_group);
        if next != (row.program.clone(), row.parent_pid, row.in_run_group) {
            (row.program, row.parent_pid, row.in_run_group) = next;
            row.dirty = true;
        }
    }
}

fn ended(row: Option<Watched>, changed: &mut Vec<Watched>) {
    changed.extend(row.filter(|row| row.standing == Standing::Kept));
}

/// Blocking: the identity of each pid (see [`Look`]).
fn identities_of(pids: Vec<u32>) -> Identities {
    pids.into_iter()
        .filter_map(|pid| match inspect_process_identity(pid) {
            None => Some((pid, None)),
            Some(identity) => identity.start_token.map(|token| (pid, Some(token))),
        })
        .collect()
}

/// What the watch holds, the kept rows not given yet and where notes go. Never on a thread.
struct Ledger {
    policy: Arc<dyn ProcessWatchPolicy>,
    settings: ProcessWatchSettings,
    cli_pid: Option<u32>,
    log_tx: mpsc::Sender<RawLogChunk>,
    node_id: NodeId,
    state: WatchState,
    unsent: Vec<Watched>,
    more_sent: u32,
}

impl Ledger {
    fn apply(&mut self, look: &Look) {
        let state = std::mem::take(&mut self.state);
        let (state, changed, _) = observe(state, look, now_utc_ms(), &self.settings);
        self.state = state;
        for row in changed {
            let key = (row.pid, row.start_token.clone());
            self.unsent
                .retain(|sent| (sent.pid, &sent.start_token) != (key.0, &key.1));
            self.unsent.push(row);
        }
    }

    /// The rows held after the newest look, as alive: no system call.
    fn held_as_alive(&self) -> Identities {
        let alive = |(&pid, row): (&u32, &Watched)| (pid, Some(row.start_token.clone()));
        self.state.held.iter().map(alive).collect()
    }

    fn has_news(&self) -> bool {
        !self.unsent.is_empty() || self.state.more != self.more_sent
    }

    /// The note of what changed since the one before, `None` when nothing did.
    fn take_note(&mut self) -> Option<RawLogChunk> {
        if !self.has_news() {
            return None;
        }
        let more = self.state.more;
        let processes_more = (more != self.more_sent).then_some(more);
        self.more_sent = more;
        let unsent = std::mem::take(&mut self.unsent);
        let processes = unsent.into_iter().map(|row| self.record(row)).collect();
        let note = HarnessInsideNote {
            processes,
            processes_more,
            ..HarnessInsideNote::default()
        };
        note.to_log_line()
            .map(|line| system_chunk(&self.node_id, &line))
    }

    /// The row as stored: the program's name through `describe`, never a command line.
    fn record(&self, row: Watched) -> RunProcessRecord {
        let is_run_cli = Some(row.pid) == self.cli_pid;
        let (kind, command) = self.policy.describe(&row.program, None, is_run_cli);
        RunProcessRecord {
            pid: row.pid,
            parent_pid: row.parent_pid,
            start_token: Some(row.start_token),
            kind,
            command,
            first_seen_utc_ms: row.first_seen_utc_ms,
            last_seen_utc_ms: row.last_seen_utc_ms,
            left_running: row.left_running,
            ended_by: (row.left_running && row.in_run_group).then_some(ProcessEndedBy::Run),
        }
    }
}

/// The process watch of one run, stepped from the `select!` loop of the task that owns the
/// run's process guard. An adapter without a policy makes none: no task, no listing, no note.
pub(crate) struct ProcessWatch {
    ledger: Ledger,
    guard: Arc<ProcessTreeGuard>,
    next_look: Instant,
    /// At most one look in progress: a listing that hangs holds one thread, delays the next look.
    look: Option<JoinHandle<Look>>,
    /// The system calls of a look, which a test swaps for ones that block.
    list: fn(&ProcessTreeGuard) -> Vec<RunProcess>,
    identities: fn(Vec<u32>) -> Identities,
    /// What the last look left of [`END_BOUND`] for the last note.
    budget: Duration,
    /// The run reached its last note; a drop sends nothing more.
    done: bool,
}

impl ProcessWatch {
    /// Starts watching the run of `child` now: the first step is the first look.
    pub(crate) fn start(
        policy: Arc<dyn ProcessWatchPolicy>,
        guard: &Arc<ProcessTreeGuard>,
        child: &Child,
        log_tx: &mpsc::Sender<RawLogChunk>,
        node_id: &NodeId,
    ) -> Self {
        Self {
            ledger: Ledger {
                settings: policy.settings(),
                policy,
                cli_pid: child.id(),
                log_tx: log_tx.clone(),
                node_id: node_id.clone(),
                state: WatchState::default(),
                unsent: Vec::new(),
                more_sent: 0,
            },
            guard: Arc::clone(guard),
            next_look: Instant::now(),
            look: None,
            list: |guard| guard.list_run_processes().processes,
            identities: identities_of,
            budget: END_BOUND,
            done: false,
        }
    }

    /// One step: fold the look in progress, send what changed, or wait and start the next look.
    /// `None` waits forever: the last branch of a biased `select!`. Cancel-safe at every await.
    pub(crate) async fn step(watch: Option<&mut Self>) {
        let Some(watch) = watch else {
            return std::future::pending().await;
        };
        if let Some(look) = watch.look.as_mut() {
            let seen = look.await;
            watch.look = None;
            if let Ok(seen) = seen {
                watch.ledger.apply(&seen);
            }
        } else if watch.ledger.has_news() {
            let permit = watch.ledger.log_tx.clone().reserve_owned().await;
            if let (Ok(permit), Some(note)) = (permit, watch.ledger.take_note()) {
                drop(permit.send(note));
            }
        } else {
            tokio::time::sleep_until(watch.next_look).await;
            let interval = Duration::from_secs(watch.ledger.settings.poll_secs.get().into());
            watch.next_look = Instant::now() + interval;
            let (guard, list, read) = (Arc::clone(&watch.guard), watch.list, watch.identities);
            let held: Vec<u32> = watch.ledger.state.held.keys().copied().collect();
            watch.look = Some(tokio::task::spawn_blocking(move || {
                let listing = list(&guard);
                let unlisted = held
                    .into_iter()
                    .filter(|pid| listing.iter().all(|p| p.pid != *pid));
                let identities = read(unlisted.collect());
                Look::During {
                    listing,
                    identities,
                }
            }));
        }
    }

    /// The run's last look, once its CLI is done and before its group is cleaned up. A CLI that
    /// ended by itself: the identities of those held, read on a blocking thread (pids in,
    /// identities out) within [`END_BOUND`]. Otherwise, or past it: [`Ledger::held_as_alive`].
    /// A look in progress is let go, unused: its listing may postdate the CLI's end.
    pub(crate) async fn last_look(&mut self, ended_by_itself: bool) {
        let started = Instant::now();
        self.look = None;
        let mut identities = self.ledger.held_as_alive();
        if ended_by_itself {
            let pids: Vec<u32> = self.ledger.state.held.keys().copied().collect();
            let read = self.identities;
            let read = tokio::task::spawn_blocking(move || read(pids));
            if let Ok(Ok(read)) = tokio::time::timeout(END_BOUND, read).await {
                identities = read;
            }
        }
        self.ledger.apply(&Look::Last { identities });
        self.budget = END_BOUND.saturating_sub(started.elapsed());
    }

    /// The run's last note, once its processes were ended, within what is left of [`END_BOUND`].
    pub(crate) async fn send_last_note(mut self) {
        self.done = true;
        if let Some(note) = self.ledger.take_note() {
            let _ = tokio::time::timeout(self.budget, self.ledger.log_tx.send(note)).await;
        }
    }
}

impl Drop for ProcessWatch {
    /// A cut run (`execute` dropped): its group is ended at once, as without a watch, then its
    /// rows are told from the newest look (no thread, no look) in a `try_send` note.
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let _ = self.guard.end_group();
        let identities = self.ledger.held_as_alive();
        self.ledger.apply(&Look::Last { identities });
        if let Some(note) = self.ledger.take_note() {
            let _ = self.ledger.log_tx.try_send(note);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    #[cfg_attr(not(unix), allow(unused_imports))] // used by the Unix-only cases
    use flow_contracts::ProcessKind;

    use super::*;

    fn listed(pid: u32, token: Option<&str>, program: Option<&str>) -> RunProcess {
        RunProcess {
            pid,
            parent_pid: Some(1),
            start_token: token.map(str::to_owned),
            started_at_utc_ms: None,
            program: program.map(str::to_owned),
            in_run_group: true,
        }
    }

    fn during(listing: Vec<RunProcess>) -> Look {
        Look::During {
            listing,
            identities: Vec::new(),
        }
    }

    fn alive(pid: u32, token: &str) -> (u32, Option<String>) {
        (pid, Some(token.to_owned()))
    }

    fn settings(min_duration_secs: u32, max_per_run: u32) -> ProcessWatchSettings {
        ProcessWatchSettings {
            poll_secs: NonZeroU32::MIN,
            min_duration_secs,
            max_per_run,
        }
    }

    /// Folds `looks`, one a second from 0, into every row given (in order), the last state and
    /// `more`.
    fn fold(looks: &[Look], settings: &ProcessWatchSettings) -> (Vec<Watched>, WatchState, u32) {
        let (mut state, mut given, mut more) = (WatchState::default(), Vec::new(), 0);
        for (second, look) in (0_i64..).zip(looks) {
            let (next, changed, now_more) = observe(state, look, second * 1_000, settings);
            (state, more) = (next, now_more);
            given.extend(changed);
        }
        (given, state, more)
    }

    fn pids(given: &[Watched]) -> Vec<(u32, &str)> {
        given
            .iter()
            .map(|row| (row.pid, row.start_token.as_str()))
            .collect()
    }

    #[test]
    fn two_looks_are_needed_and_the_time_counts_from_the_watchs_first_sighting() {
        // An hour old by the OS: the watch still waits `min_duration_secs` from its own look.
        let old = RunProcess {
            started_at_utc_ms: Some(-3_600_000),
            ..listed(7, Some("t7"), Some("sleep"))
        };
        let looks: Vec<Look> = (0..4).map(|_| during(vec![old.clone()])).collect();
        for (seen, kept) in [(2, false), (3, true)] {
            let (given, _, _) = fold(&looks[..seen], &settings(2, 200));
            assert_eq!(!given.is_empty(), kept, "after {seen} looks");
        }
        // With no minimum, one look is still not enough; a row seen once and then gone is never
        // kept, one seen twice is.
        let once = listed(8, Some("t8"), Some("git"));
        let looks = [
            during(vec![once, old.clone()]),
            Look::During {
                listing: vec![old],
                identities: vec![(8, None)],
            },
        ];
        let (given, _, _) = fold(&looks[..1], &settings(0, 200));
        assert!(given.is_empty());
        let (given, state, _) = fold(&looks, &settings(0, 200));
        assert_eq!(pids(&given), vec![(7, "t7")]);
        assert_eq!(state.held.keys().copied().collect::<Vec<_>>(), vec![7]);
    }

    #[test]
    fn a_row_without_a_token_is_never_kept() {
        let looks: Vec<Look> = (0..5)
            .map(|_| during(vec![listed(9, None, Some("sleep"))]))
            .collect();
        let (given, state, more) = fold(&looks, &settings(0, 200));
        assert_eq!((given, state, more), (Vec::new(), WatchState::default(), 0));
    }

    #[test]
    fn a_missing_or_empty_listing_never_ends_a_row() {
        let row = || listed(5, Some("t5"), Some("node"));
        let other = listed(6, Some("t6"), Some("sh"));
        let looks = [
            during(vec![row()]),
            during(vec![row()]),
            during(Vec::new()),
            during(vec![other]),
            Look::Last {
                identities: vec![alive(5, "t5")],
            },
        ];
        let (given, _, _) = fold(&looks, &settings(0, 200));
        let last = given.last().filter(|last| last.pid == 5);
        assert!(last.is_some_and(|last| last.left_running), "{given:?}");
        // Gone by its identity: ended, given once more as last seen, never left running.
        let gone = [
            during(vec![row()]),
            during(vec![row()]),
            Look::During {
                listing: Vec::new(),
                identities: vec![(5, None)],
            },
        ];
        let (given, state, _) = fold(&gone, &settings(0, 200));
        assert_eq!(pids(&given), vec![(5, "t5"), (5, "t5")]);
        assert!(!given[1].left_running && state.held.is_empty());
    }

    #[test]
    fn a_pid_seen_with_another_token_is_another_process() {
        let first = listed(4, Some("a"), Some("sh"));
        let second = listed(4, Some("b"), Some("sh"));
        let looks = [
            during(vec![first.clone()]),
            during(vec![first]),
            during(vec![second.clone()]),
            during(vec![second]),
        ];
        let (given, _, _) = fold(&looks, &settings(0, 200));
        assert_eq!(pids(&given), vec![(4, "a"), (4, "a"), (4, "b")]);
        assert_eq!(given[2].first_seen_utc_ms, 2_000);
        // An identity read with another token ends the row as well.
        let reused = Look::During {
            listing: Vec::new(),
            identities: vec![alive(4, "c")],
        };
        let (given, state, _) = fold(
            &[looks[0].clone(), looks[1].clone(), reused],
            &settings(0, 200),
        );
        assert_eq!(pids(&given), vec![(4, "a"), (4, "a")]);
        assert!(state.held.is_empty());
    }

    #[test]
    fn the_newest_program_name_wins() {
        let looks = [
            during(vec![listed(3, Some("t3"), Some("sh"))]),
            during(vec![listed(3, Some("t3"), Some("sh"))]),
            during(vec![listed(3, Some("t3"), Some("sleep"))]),
            during(vec![listed(3, Some("t3"), None)]),
        ];
        let (given, _, _) = fold(&looks, &settings(0, 200));
        let programs: Vec<&str> = given.iter().map(|row| row.program.as_str()).collect();
        assert_eq!(programs, vec!["sh", "sleep"]);
    }

    #[test]
    fn at_most_max_per_run_are_kept_and_the_rest_counted_once() {
        let three = || -> Vec<RunProcess> {
            (1..=3)
                .map(|pid| listed(pid, Some("t"), Some("sleep")))
                .collect()
        };
        let (given, _, more) = fold(
            &[during(three()), during(three()), during(three())],
            &settings(0, 2),
        );
        assert_eq!((pids(&given), more), (vec![(1, "t"), (2, "t")], 1));
        // A run that forks forever holds at most `max_per_run` plus one listing's worth.
        let forks: Vec<Look> = (0..8_u32)
            .map(|look| {
                let base = look * 1_000;
                during(
                    (base..base + 300)
                        .map(|pid| listed(pid, Some("t"), None))
                        .collect(),
                )
            })
            .collect();
        let (given, state, more) = fold(&forks, &settings(0, 0));
        assert!(given.is_empty() && more == 0);
        assert_eq!(state.held.len(), RUN_PROCESSES_LISTED_MAX);
    }

    #[test]
    fn a_process_left_running_is_kept_over_the_cap_up_to_fifty_more() {
        // The cap at 2 is used by 1 and 2; 3, counted over it, is still alive at the end.
        let three: Vec<RunProcess> = (1..=3)
            .map(|pid| listed(pid, Some("t"), Some("sleep")))
            .collect();
        let left = Look::Last {
            identities: vec![alive(3, "t")],
        };
        let (given, _, more) = fold(
            &[during(three.clone()), during(three), left],
            &settings(0, 2),
        );
        let left: Vec<u32> = given
            .iter()
            .filter(|r| r.left_running)
            .map(|r| r.pid)
            .collect();
        assert_eq!((left, more), (vec![3], 0));
        // Sixty left running, none kept before the end: 2 + 50 rows, 8 counted.
        let sixty: Vec<RunProcess> = (1..=60).map(|pid| listed(pid, Some("t"), None)).collect();
        let identities = (1..=60).map(|pid| alive(pid, "t")).collect();
        let looks = [
            during(sixty.clone()),
            during(sixty),
            Look::Last { identities },
        ];
        let (given, _, more) = fold(&looks, &settings(60, 2));
        assert_eq!((given.len(), more), (52, 8));
    }

    #[cfg(unix)]
    struct Names;

    #[cfg(unix)]
    impl ProcessWatchPolicy for Names {
        fn settings(&self) -> ProcessWatchSettings {
            settings(0, 200)
        }

        fn describe(&self, program: &str, _: Option<&str>, _: bool) -> (ProcessKind, String) {
            (ProcessKind::Program, program.to_owned())
        }
    }

    /// Calls of a look that hang for two seconds, as on a dead network volume.
    #[cfg(unix)]
    fn stuck_listing(_: &ProcessTreeGuard) -> Vec<RunProcess> {
        std::thread::sleep(Duration::from_secs(2));
        Vec::new()
    }

    #[cfg(unix)]
    fn stuck_identities(_: Vec<u32>) -> Identities {
        std::thread::sleep(Duration::from_secs(2));
        Vec::new()
    }

    /// A run's group (a shell leading it, a `sleep` in it) and the watch of it, notes to `log_tx`.
    #[cfg(unix)]
    async fn watched_group(
        log_tx: mpsc::Sender<RawLogChunk>,
    ) -> std::io::Result<(Child, Arc<ProcessTreeGuard>, ProcessWatch, u32)> {
        use tokio::io::AsyncBufReadExt;
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30 </dev/null >/dev/null 2>&1 & echo $!; wait"]);
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped());
        crate::platform::configure_process_group(&mut cmd);
        let mut child = cmd.spawn()?;
        let guard = Arc::new(ProcessTreeGuard::attach(&child)?);
        let mut line = String::new();
        if let Some(out) = child.stdout.take() {
            tokio::io::BufReader::new(out).read_line(&mut line).await?;
        }
        let member = line.trim().parse().map_err(std::io::Error::other)?;
        let node = NodeId::from("watch-node");
        let watch = ProcessWatch::start(Arc::new(Names), &guard, &child, &log_tx, &node);
        Ok((child, guard, watch, member))
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_look_held_past_the_end_never_delays_or_repeats_the_end_of_the_group()
    -> std::io::Result<()> {
        let (log_tx, _log_rx) = mpsc::channel(8);
        let (mut child, guard, mut watch, member) = watched_group(log_tx).await?;
        watch.list = stuck_listing;
        ProcessWatch::step(Some(&mut watch)).await;
        assert_eq!(Arc::strong_count(&guard), 3, "a look holds the guard");
        // A cancelled run, as `execute` ends it.
        let started = Instant::now();
        watch.last_look(false).await;
        guard.end_tree(&mut child, 300).await;
        assert!(started.elapsed() < Duration::from_secs(1), "ended on time");
        for _ in 0..100 {
            if !crate::platform::is_process_alive(member) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !crate::platform::is_process_alive(member),
            "its group is ended"
        );
        assert_eq!(Arc::strong_count(&guard), 3, "the look still runs");
        // Ended once: no holder, the look's clone included, signals that id again.
        assert!(!guard.end_group());
        watch.send_last_note().await;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_last_look_past_its_bound_holds_neither_the_end_nor_the_live_channel()
    -> std::io::Result<()> {
        let (log_tx, mut log_rx) = mpsc::channel(8);
        let (mut child, guard, mut watch, _) = watched_group(log_tx).await?;
        watch.identities = stuck_identities;
        let started = Instant::now();
        watch.last_look(true).await;
        assert!(
            started.elapsed() < Duration::from_millis(1_500),
            "one bound"
        );
        guard.end_tree(&mut child, 300).await;
        watch.send_last_note().await;
        // The read still hangs, and no sender is left: the daemon sees the run end.
        let closed = async { while log_rx.recv().await.is_some() {} };
        let closed = tokio::time::timeout(Duration::from_millis(300), closed).await;
        assert!(closed.is_ok(), "a sender outlived the run");
        Ok(())
    }

    #[test]
    fn the_last_look_tells_who_was_left_running_from_the_rows_held_only() {
        let inside = listed(1, Some("t1"), Some("sleep"));
        let outside = RunProcess {
            in_run_group: false,
            ..listed(2, Some("t2"), Some("server"))
        };
        let gone = listed(3, Some("t3"), Some("git"));
        let looks = [
            during(vec![inside.clone(), outside, gone.clone()]),
            during(vec![inside, gone]),
            Look::Last {
                // pid 4 was never seen in a look: the last look cannot add it.
                identities: vec![alive(1, "t1"), alive(2, "t2"), (3, None), alive(4, "t4")],
            },
        ];
        // Far below `min_duration_secs`: alive at the end is what keeps them.
        let (given, state, _) = fold(&looks, &settings(60, 200));
        let left: Vec<(u32, bool, bool)> = given
            .iter()
            .map(|row| (row.pid, row.left_running, row.in_run_group))
            .collect();
        assert_eq!(left, vec![(1, true, true), (2, true, false)]);
        assert!(state.held.is_empty());
    }

    /// A command line is read for one process, when a person asks for it, and never kept. The
    /// watch looks at every process of every run and stores what it sees, so neither it nor the
    /// runner that drives it may ever call that read.
    #[test]
    fn the_watch_never_reads_a_command_line() {
        // In two parts, so that this test does not find its own text.
        let read = concat!("read_process_", "command_line");
        for (file, source) in [
            ("process_watch.rs", include_str!("process_watch.rs")),
            ("runner.rs", include_str!("runner.rs")),
        ] {
            assert!(!source.contains(read), "{file} names {read}");
        }
    }
}

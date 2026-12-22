//! `GET /api/attention` (FTR-ATTENTION): what waits for the person, what they should only know
//! and "What happened", as one [`AttentionSnapshot`].
//!
//! The daemon only reads facts: the sessions that have not ended and the gates that still hold
//! them from every known workspace (each store opened read-only, without its lock), the holds at
//! a breakpoint kept in memory, the triggers that could not start, the global agents and the
//! models their CLI no longer lists. [`derive_attention_snapshot`] decides every row, sentence,
//! button and the order. A GET: it writes nothing and starts nothing. The workspaces are read
//! side by side, each within a time bound; a project, or one part of it, that cannot be read is
//! left out and named in [`AttentionRead::left_out`] while the rest still shows. Only the app's
//! own list of workspaces unreadable answers an error (503): an empty answer would say that
//! nothing waits.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use flow_contracts::{AttentionSnapshot, FieldValidationError, OpenGate, ProjectId, Session};
use flow_engine::attention::{AttentionSources, BlockedTriggerFact, derive_attention_snapshot};
use futures_util::{StreamExt, stream};

use crate::{
    catalog_routes::removed_model_facts,
    db::WorkspaceDb,
    error::{DaemonError, Spec002ApiError},
    projects_db::WorkspaceListEntry,
    routes::AppState,
    sessions_db::gate_closed_by,
    triggers_service::blocked_trigger_facts,
    workspace_stores::{WorkspaceLookup, warn_due},
};

/// How long one workspace may take to read before it is left out.
pub const WORKSPACE_READ_BOUND: Duration = Duration::from_secs(2);
/// How many workspaces are read at a time.
const READS_AT_ONCE: usize = 8;
/// How long the last whole facts of a project stand in while its reads keep failing.
pub(crate) const KEEP_FOR: Duration = Duration::from_secs(10 * 60);

/// The attention route (nested under `/api`).
pub fn attention_router() -> Router<AppState> {
    Router::new().route("/attention", get(get_attention))
}

async fn get_attention(
    State(state): State<AppState>,
) -> Result<Json<AttentionSnapshot>, Spec002ApiError> {
    Ok(Json(read_attention(&state).await?.snapshot))
}

/// One read: its snapshot and the projects whose rows it is missing (internal, never sent).
#[derive(Debug)]
pub struct AttentionRead {
    pub snapshot: AttentionSnapshot,
    pub left_out: Vec<LeftOut>,
}

/// A project one read could not read, whole or in part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    pub project_id: ProjectId,
    pub project_name: String,
    pub why: LeftOutReason,
}

/// Why a project's rows are missing from one read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftOutReason {
    /// The folder is gone, or its store cannot be opened.
    FolderGone,
    /// The folder has no store yet.
    StoreNotMade,
    /// The store has an older schema; it is read once something has written to it.
    OlderSchema,
    /// This part could not be read: `"store"`, `"sessions"`, `"gates"` or `"triggers"`. The
    /// other parts still show; a gate shows only with its session.
    ReadFailed(&'static str),
    /// The read took longer than its bound.
    TimedOut,
}

impl LeftOutReason {
    /// Whether it can pass by itself: the watch reads again; the last whole facts stand in.
    pub fn passes(self) -> bool {
        match self {
            Self::ReadFailed(_) | Self::TimedOut => true,
            Self::FolderGone | Self::StoreNotMade | Self::OlderSchema => false,
        }
    }
}

impl LeftOut {
    fn of(entry: &WorkspaceListEntry, why: LeftOutReason) -> Self {
        let (project_id, project_name) = (entry.id.clone(), entry.name.clone());
        Self {
            project_id,
            project_name,
            why,
        }
    }
}

/// The facts of one workspace, and what of it could not be read.
#[derive(Clone, Default)]
struct WorkspaceRead {
    sessions: Vec<Session>,
    gates: Vec<OpenGate>,
    triggers: Vec<BlockedTriggerFact>,
    left_out: Vec<LeftOut>,
}

impl WorkspaceRead {
    fn without(mut self, entry: &WorkspaceListEntry, why: LeftOutReason) -> Self {
        self.left_out.push(LeftOut::of(entry, why));
        self
    }

    /// One part's facts, or none: a part that cannot be read is left out on its own.
    fn part<T>(
        &mut self,
        entry: &WorkspaceListEntry,
        part: &'static str,
        read: Result<Vec<T>, DaemonError>,
    ) -> Vec<T> {
        read.unwrap_or_else(|err| {
            if warn_due(&entry.id.0) {
                tracing::warn!(project = %entry.id.0, part, error = %err, "part of a project unreadable; left out of Needs you");
            }
            self.left_out
                .push(LeftOut::of(entry, LeftOutReason::ReadFailed(part)));
            Vec::new()
        })
    }

    /// Fills in the facts of an open store, each part on its own.
    async fn fill(&mut self, entry: &WorkspaceListEntry, db: &WorkspaceDb) {
        let sessions = db
            .list_sessions_waiting(Some((&entry.id, &entry.name)))
            .await;
        self.sessions = self.part(entry, "sessions", sessions);
        let gates = db.list_open_gates().await;
        let gates = self.part(entry, "gates", gates);
        let triggers = blocked_trigger_facts(db, entry).await;
        self.triggers = self.part(entry, "triggers", triggers);
        // A gate holds while its session was read and neither ended nor dropped what it asks.
        let sessions = &self.sessions;
        let holds = |g: &OpenGate| {
            let session = sessions.iter().find(|s| s.id == g.session_id);
            session.is_some_and(|s| gate_closed_by(s, g).is_none())
        };
        self.gates = gates.into_iter().filter(holds).collect();
    }
}

/// Keeps `kept` when `lost`, else replaces it with `fresh`.
fn refresh<T>(lost: bool, kept: &mut Vec<T>, fresh: Vec<T>) {
    if !lost {
        *kept = fresh;
    }
}

/// What the watch keeps between its reads, in memory only: the facts (never the rows) of each
/// project's last whole read, and since when its reads fail.
#[derive(Default)]
pub struct KeptFacts {
    whole: HashMap<ProjectId, WorkspaceRead>,
    failing: HashMap<ProjectId, Instant>,
}

impl KeptFacts {
    /// `read` of `entry`; while its reads fail for a passing reason, and for at most
    /// [`KEEP_FOR`], the facts of its last whole read stand in for each part that failed (the
    /// sessions with their gates; all for the store or a timeout). A lasting reason drops them.
    fn stand_in(
        &mut self,
        entry: &WorkspaceListEntry,
        read: WorkspaceRead,
        now: Instant,
    ) -> WorkspaceRead {
        let id = &entry.id;
        if read.left_out.is_empty() || read.left_out.iter().any(|l| !l.why.passes()) {
            self.failing.remove(id);
            if read.left_out.is_empty() {
                self.whole.insert(id.clone(), read.clone());
            } else {
                self.whole.remove(id);
            }
            return read;
        }
        let since = *self.failing.entry(id.clone()).or_insert(now);
        let Some(facts) = self.whole.get_mut(id) else {
            return read;
        };
        if now.duration_since(since) >= KEEP_FOR {
            tracing::warn!(project = %id.0, "project unreadable for 10 minutes; its rows leave Needs you");
            self.whole.remove(id);
            return read;
        }
        let lost = |part| {
            let all = [LeftOutReason::TimedOut, LeftOutReason::ReadFailed("store")];
            (read.left_out.iter())
                .any(|l| all.contains(&l.why) || l.why == LeftOutReason::ReadFailed(part))
        };
        let (sessions, triggers) = (lost("sessions"), lost("triggers"));
        let gates = sessions || lost("gates");
        refresh(sessions, &mut facts.sessions, read.sessions);
        refresh(gates, &mut facts.gates, read.gates);
        refresh(triggers, &mut facts.triggers, read.triggers);
        WorkspaceRead {
            sessions: facts.sessions.clone(),
            gates: facts.gates.clone(),
            triggers: facts.triggers.clone(),
            left_out: read.left_out,
        }
    }

    /// Whether every project whose reads fail has failed for [`KEEP_FOR`] or longer.
    pub fn failing_long(&self, now: Instant) -> bool {
        (self.failing.values()).all(|since| now.duration_since(*since) >= KEEP_FOR)
    }
}

/// Reads the facts of the workspace `entry`; each part that cannot be read is left out alone.
async fn read_workspace(state: &AppState, entry: &WorkspaceListEntry) -> WorkspaceRead {
    let mut read = WorkspaceRead::default();
    let why = match state.workspaces.lookup(&entry.root_path).await {
        Ok(WorkspaceLookup::Open(store)) => {
            read.fill(entry, store.db()).await;
            return read;
        }
        Ok(WorkspaceLookup::Unavailable(_)) => LeftOutReason::FolderGone,
        Ok(WorkspaceLookup::Uninitialized(_)) => LeftOutReason::StoreNotMade,
        Ok(WorkspaceLookup::Outdated(_)) => LeftOutReason::OlderSchema,
        Err(err) => {
            read.part::<()>(entry, "store", Err(err));
            return read;
        }
    };
    read.without(entry, why)
}

/// The answer when the app's own list of workspaces cannot be read: an empty snapshot would say
/// that nothing waits, so the page keeps what it shows.
fn unavailable() -> Spec002ApiError {
    let message = "What needs you cannot be read right now. Try again in a moment.";
    let field = FieldValidationError {
        field: "attention".to_owned(),
        code: "attention_unavailable".to_owned(),
        message: message.to_owned(),
    };
    Spec002ApiError::new(StatusCode::SERVICE_UNAVAILABLE, message, vec![field])
}

/// [`read_attention_within`] with each workspace bound to [`WORKSPACE_READ_BOUND`].
///
/// # Errors
/// As [`read_attention_within`].
pub async fn read_attention(state: &AppState) -> Result<AttentionRead, Spec002ApiError> {
    read_attention_within(state, WORKSPACE_READ_BOUND).await
}

/// Reads the facts of every known workspace, side by side and each within `bound`, and of the
/// definition files, and derives the snapshot from them. A project, or a part of one, that
/// cannot be read in time is left out and named; the rest still shows.
///
/// # Errors
/// 503 `attention_unavailable` when the app's own list of workspaces cannot be read.
pub async fn read_attention_within(
    state: &AppState,
    bound: Duration,
) -> Result<AttentionRead, Spec002ApiError> {
    read_with(state, bound, None).await
}

/// [`read_attention_within`] for the watch: a project left out for a passing reason shows the
/// facts of its last whole read, kept in `kept`, and the engine derives from all facts.
///
/// # Errors
/// As [`read_attention_within`]; `kept` is then untouched.
pub async fn read_attention_cached(
    state: &AppState,
    bound: Duration,
    kept: &mut KeptFacts,
) -> Result<AttentionRead, Spec002ApiError> {
    read_with(state, bound, Some(kept)).await
}

async fn read_with(
    state: &AppState,
    bound: Duration,
    mut kept: Option<&mut KeptFacts>,
) -> Result<AttentionRead, Spec002ApiError> {
    let entries = state.db.list_workspaces().await.map_err(|err| {
        if warn_due(":workspaces") {
            tracing::warn!(error = %err, "known workspaces unreadable; Needs you not read");
        }
        unavailable()
    })?;
    let read_one = async |at: usize, entry: &WorkspaceListEntry| {
        let read = tokio::time::timeout(bound, read_workspace(state, entry)).await;
        let timed_out = || WorkspaceRead::default().without(entry, LeftOutReason::TimedOut);
        (at, read.unwrap_or_else(|_| timed_out()))
    };
    // Each read is made before the stream takes it, so the handler's future stays `Send`.
    let reads: Vec<_> = (entries.iter().enumerate())
        .map(|(at, e)| read_one(at, e))
        .collect();
    let mut reads: Vec<_> = stream::iter(reads)
        .buffer_unordered(READS_AT_ONCE)
        .collect()
        .await;
    // The facts keep the order of the known workspaces, whichever read finished first.
    reads.sort_unstable_by_key(|(at, _)| *at);
    let (mut all, now) = (WorkspaceRead::default(), Instant::now());
    for ((_, read), entry) in reads.into_iter().zip(&entries) {
        let read = match kept.as_deref_mut() {
            Some(kept) => kept.stand_in(entry, read, now),
            None => read,
        };
        all.sessions.extend(read.sessions);
        all.gates.extend(read.gates);
        all.triggers.extend(read.triggers);
        all.left_out.extend(read.left_out);
    }
    if let Some(kept) = kept {
        let known = |id: &ProjectId| entries.iter().any(|e| &e.id == id);
        kept.whole.retain(|id, _| known(id));
        kept.failing.retain(|id, _| known(id));
    }
    for left in &all.left_out {
        tracing::debug!(project = %left.project_id.0, why = ?left.why, "project left out of Needs you");
    }
    let agents = state.db.list_agents().await.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "agents unreadable; skipping their items");
        Vec::new()
    });
    // A broken catalog.json must not hide the rest of "Needs you".
    let removed_models = removed_model_facts(state, &agents)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(error = ?err, "catalog unreadable; skipping removed-model items");
            Vec::new()
        });
    let snapshot = derive_attention_snapshot(&AttentionSources {
        sessions: &all.sessions,
        gates: &all.gates,
        breakpoints: &state.session_drivers.held.undecided(),
        triggers: &all.triggers,
        removed_models: &removed_models,
        agents: &agents,
        ..AttentionSources::default()
    });
    Ok(AttentionRead {
        snapshot,
        left_out: all.left_out,
    })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{GateId, GateKind, SessionId, TriggerId};

    use super::*;

    /// A whole read is kept; a read that fails for a passing reason shows the kept facts of the
    /// parts that failed, and only those, for ten minutes of failures in a row and then loses
    /// them; a lasting reason loses them at once.
    #[test]
    fn kept_facts_stand_in_for_ten_minutes_of_passing_failures_only() {
        let entry = WorkspaceListEntry {
            id: ProjectId("prj_1".to_owned()),
            name: "Shop".to_owned(),
            root_path: "/nowhere".into(),
            created_at_utc_ms: 1,
            updated_at_utc_ms: 1,
        };
        let whole = WorkspaceRead {
            triggers: vec![BlockedTriggerFact {
                project_id: Some(entry.id.clone()),
                project_name: entry.name.clone(),
                trigger_id: TriggerId::new("trg_1"),
                trigger_name: "Nightly".to_owned(),
                detail: None,
                fired_at_utc_ms: 5,
            }],
            ..WorkspaceRead::default()
        };
        let failed = |why| WorkspaceRead::default().without(&entry, why);
        let shown = |read: &WorkspaceRead| (read.triggers.len(), read.left_out.len());
        let (mut kept, t0) = (KeptFacts::default(), Instant::now());
        assert_eq!(shown(&kept.stand_in(&entry, whole.clone(), t0)), (1, 0));
        let minute = Duration::from_secs(60);
        for (why, after, want) in [
            (LeftOutReason::TimedOut, minute, (1, 1)),
            (LeftOutReason::ReadFailed("triggers"), 9 * minute, (1, 1)),
            // The triggers were read (none): only the gates stand in.
            (LeftOutReason::ReadFailed("gates"), 9 * minute, (0, 1)),
            (LeftOutReason::TimedOut, 11 * minute, (0, 1)),
            (LeftOutReason::TimedOut, 12 * minute, (0, 1)),
        ] {
            let read = kept.stand_in(&entry, failed(why), t0 + after);
            assert_eq!(shown(&read), want, "{why:?} after {after:?}");
        }
        // Failing since the first minute: long once ten minutes have passed since then.
        let long = |after| kept.failing_long(t0 + after);
        assert_eq!((long(10 * minute), long(11 * minute)), (false, true));
        // Whole again, then a gone folder: nothing stands in.
        kept.stand_in(&entry, whole, t0);
        let gone = kept.stand_in(&entry, failed(LeftOutReason::FolderGone), t0);
        assert_eq!(shown(&gone), (0, 1));
        let after = kept.stand_in(&entry, failed(LeftOutReason::TimedOut), t0);
        assert_eq!(shown(&after), (0, 1));
    }

    /// A partly fresh read writes the fresh parts back into the kept facts, so a later timeout
    /// does not bring back a gate that already left while another part kept failing.
    #[test]
    fn partly_fresh_read_updates_kept_facts_before_later_timeout() {
        let entry = WorkspaceListEntry {
            id: ProjectId("prj_1".to_owned()),
            name: "Shop".to_owned(),
            root_path: "/nowhere".into(),
            created_at_utc_ms: 1,
            updated_at_utc_ms: 1,
        };
        let gate = OpenGate {
            gate_id: GateId::new("gt_1"),
            session_id: SessionId::new("ses_1"),
            kind: GateKind::ApproveOutput,
            version: NonZeroU32::MIN,
            prompt: "Ship?".to_owned(),
            turn_id: None,
            card_id: None,
            node_id: None,
            opened_at_utc_ms: 5,
            closed_note: None,
            run_id: None,
            sends_back: None,
        };
        let trigger = BlockedTriggerFact {
            project_id: Some(entry.id.clone()),
            project_name: entry.name.clone(),
            trigger_id: TriggerId::new("trg_1"),
            trigger_name: "Nightly".to_owned(),
            detail: None,
            fired_at_utc_ms: 5,
        };
        let (mut kept, t0, min) = (
            KeptFacts::default(),
            Instant::now(),
            Duration::from_secs(60),
        );
        let whole = WorkspaceRead {
            gates: vec![gate.clone()],
            triggers: vec![trigger],
            ..WorkspaceRead::default()
        };
        let counts = |r: &WorkspaceRead| (r.gates.len(), r.triggers.len());
        assert_eq!(counts(&kept.stand_in(&entry, whole, t0)), (1, 1));

        let still_open = WorkspaceRead {
            gates: vec![gate],
            ..WorkspaceRead::default()
        }
        .without(&entry, LeftOutReason::ReadFailed("triggers"));
        assert_eq!(counts(&kept.stand_in(&entry, still_open, t0 + min)), (1, 1));

        let gate_left =
            WorkspaceRead::default().without(&entry, LeftOutReason::ReadFailed("triggers"));
        assert_eq!(
            counts(&kept.stand_in(&entry, gate_left, t0 + 2 * min)),
            (0, 1)
        );

        let timed_out = WorkspaceRead::default().without(&entry, LeftOutReason::TimedOut);
        assert_eq!(
            counts(&kept.stand_in(&entry, timed_out, t0 + 3 * min)),
            (0, 1)
        );
    }
}

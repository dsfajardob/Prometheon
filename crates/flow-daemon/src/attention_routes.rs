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
    sync::{Mutex, OnceLock, PoisonError},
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
    workspace_stores::WorkspaceLookup,
};

/// How long one workspace may take to read before it is left out.
pub const WORKSPACE_READ_BOUND: Duration = Duration::from_secs(2);
/// How many workspaces are read at a time.
const READS_AT_ONCE: usize = 8;
/// A project whose read keeps failing is warned about at most this often.
const WARN_EVERY: Duration = Duration::from_secs(60);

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
#[derive(Default)]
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
            if warn_due(&entry.id) {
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

/// Whether a failed read of `project` is due a warning: at most one a minute for each.
fn warn_due(project: &ProjectId) -> bool {
    static WARNED: OnceLock<Mutex<HashMap<ProjectId, Instant>>> = OnceLock::new();
    let mut warned =
        (WARNED.get_or_init(Mutex::default).lock()).unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    let due = (warned.get(project)).is_none_or(|at| now.duration_since(*at) >= WARN_EVERY);
    if due {
        warned.insert(project.clone(), now);
    }
    due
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
    let entries = state.db.list_workspaces().await.map_err(|err| {
        tracing::warn!(error = %err, "known workspaces unreadable; Needs you not read");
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
    let mut all = WorkspaceRead::default();
    for (_, read) in reads {
        all.sessions.extend(read.sessions);
        all.gates.extend(read.gates);
        all.triggers.extend(read.triggers);
        all.left_out.extend(read.left_out);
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

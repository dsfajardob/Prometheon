//! `GET /api/attention` (FTR-ATTENTION): what waits for the person, what they should only know
//! and "What happened", as one [`AttentionSnapshot`].
//!
//! The daemon only reads facts: the sessions that have not ended and the gates that still hold
//! them from every known workspace (each store opened read-only, without its lock), the holds at
//! a breakpoint kept in memory, the triggers that could not start, the pictures agents asked
//! for, the global agents and the models their CLI no longer lists. [`derive_attention_snapshot`] decides every row, sentence,
//! button and the order. A GET: it writes nothing and starts nothing. The workspaces are read
//! side by side, each within a time bound; a project, or one part of it, that cannot be read is
//! left out and named in [`AttentionRead::left_out`] while the rest still shows. Only the app's
//! own list of workspaces unreadable answers an error (503): an empty answer would say that
//! nothing waits.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    time::{Duration, Instant},
};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use flow_contracts::{
    ACTIVITY_FEED_WINDOW_MS, AgentProfile, AgentRuntimeConfig, AttentionSnapshot, BoardColumn,
    DeliveryId, DeliveryOutcome, EventPayload, FieldValidationError, HarnessId, OpenGate,
    PictureRequest, ProjectId, Session, SessionEvent, SessionId, UserQuestion, now_utc_ms,
};
use flow_engine::attention::{
    AttentionSources, BlockedTriggerFact, DeliveryWaitFact, FeedEvent, LimitHoldFact,
    UnreadProgramFact, blocked_by_failure, derive_attention_snapshot,
};
use futures_util::{StreamExt, stream};

use crate::{
    catalog_routes::removed_model_facts,
    custom_agents_routes::read_and_hash_py,
    db::WorkspaceDb,
    error::{DaemonError, Spec002ApiError},
    projects_db::WorkspaceListEntry,
    routes::AppState,
    sessions_db::gate_closed_by,
    sessions_routes::card_failures,
    triggers_service::blocked_trigger_facts,
    workspace_stores::{WorkspaceLookup, WorkspaceStore, warn_due},
};

/// How long one workspace may take to read before it is left out.
pub const WORKSPACE_READ_BOUND: Duration = Duration::from_secs(2);
/// How many workspaces are read at a time.
const READS_AT_ONCE: usize = 8;
/// How long the last whole facts of a project stand in while its reads keep failing.
pub(crate) const KEEP_FOR: Duration = Duration::from_mins(10);
/// Newest delivery events checked per workspace (`session.delivery_started` / `delivery_finished`).
const DELIVERY_EVENTS_LIMIT: u32 = 200;
/// Newest events read per feed event kind per workspace.
const FEED_KIND_LIMIT: u32 = 50;
const FEED_KINDS: [&str; 5] = [
    "session.session_finished",
    "session.appetite_exceeded",
    "session.delivery_finished",
    "session.gate_resolved",
    "session.question_answered",
];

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
    /// This part could not be read (e.g. `"store"`, `"sessions"`, `"gates"`, `"questions"`,
    /// `"deliveries"`, `"limit_holds"`, `"triggers"`, `"unread_programs"`, `"feed"` or
    /// `"pictures"`). The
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
    questions: Vec<UserQuestion>,
    deliveries: Vec<DeliveryWaitFact>,
    delivery_sessions: Vec<Session>,
    limit_holds: Vec<LimitHoldFact>,
    triggers: Vec<BlockedTriggerFact>,
    unread_programs: Vec<UnreadProgramFact>,
    feed: Vec<FeedEvent>,
    pictures: Vec<PictureRequest>,
    left_out: Vec<LeftOut>,
}

fn harness_name(state: &AppState, harness_id: &HarnessId) -> String {
    (state.harness_registry.descriptor(harness_id))
        .and_then(|d| Some(d.display_name).filter(|n| !n.trim().is_empty()))
        .unwrap_or_else(|| harness_id.to_string())
}

async fn unread_programs_of(
    agents: &[AgentProfile],
    project: Option<(&ProjectId, &str)>,
) -> Vec<UnreadProgramFact> {
    let mut out = Vec::new();
    for agent in agents {
        let AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            ..
        } = &agent.runtime
        else {
            continue;
        };
        let Ok((_, current)) = read_and_hash_py(source_path).await else {
            continue;
        };
        let changed = match approved_hash.as_deref() {
            None => false,
            Some(approved) if approved != current => true,
            Some(_) => continue,
        };
        let (project_id, project_name) = match project {
            Some((id, name)) => (Some(id.clone()), name.to_owned()),
            None => (None, String::new()),
        };
        out.push(UnreadProgramFact {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            project_id,
            project_name,
            changed,
            since_utc_ms: agent.updated_at_utc_ms,
        });
    }
    out
}

async fn read_deliveries(
    db: &WorkspaceDb,
    entry: &WorkspaceListEntry,
    loaded: &[Session],
) -> Result<(Vec<DeliveryWaitFact>, Vec<Session>), DaemonError> {
    let log = db.event_store();
    let started = log
        .latest_of_kind("session.delivery_started", DELIVERY_EVENTS_LIMIT)
        .await?;
    let finished = log
        .latest_of_kind("session.delivery_finished", DELIVERY_EVENTS_LIMIT)
        .await?;
    let mut folder_of: HashMap<(SessionId, DeliveryId), String> = HashMap::new();
    for stored in started {
        if let (
            Some(sid),
            EventPayload::Session(SessionEvent::DeliveryStarted {
                delivery_id,
                folder_id,
                ..
            }),
        ) = (stored.session_id, stored.payload)
            && !folder_id.is_empty()
        {
            folder_of.insert((sid, delivery_id), folder_id);
        }
    }
    let (mut seen, mut facts, mut sessions) = (HashSet::new(), Vec::new(), Vec::new());
    for stored in finished {
        let (
            Some(session_id),
            EventPayload::Session(SessionEvent::DeliveryFinished {
                delivery_id,
                outcome,
            }),
        ) = (stored.session_id, stored.payload)
        else {
            continue;
        };
        let Some(folder_id) = folder_of.get(&(session_id.clone(), delivery_id)).cloned() else {
            continue;
        };
        if seen.insert((session_id.clone(), folder_id.clone()))
            && matches!(
                outcome,
                DeliveryOutcome::Conflict { .. } | DeliveryOutcome::Refused { .. }
            )
        {
            facts.push(DeliveryWaitFact {
                session_id,
                folder_id,
                outcome,
                since_utc_ms: stored.ts_utc_ms,
            });
        }
    }
    for fact in &facts {
        if sessions.iter().any(|s: &Session| s.id == fact.session_id) {
            continue;
        }
        if let Some(found) = loaded.iter().find(|s| s.id == fact.session_id) {
            sessions.push(found.clone());
        } else if let Some(s) = db
            .get_session(&fact.session_id, Some((&entry.id, &entry.name)))
            .await?
        {
            sessions.push(s);
        }
    }
    Ok((facts, sessions))
}

async fn read_limit_holds(
    state: &AppState,
    entry: &WorkspaceListEntry,
    store: &WorkspaceStore,
) -> Result<Vec<LimitHoldFact>, DaemonError> {
    let holds = state.limit_holds.list_store_with_since(store).await?;
    Ok(holds
        .into_iter()
        .map(|(hold, since_utc_ms)| LimitHoldFact {
            project_id: Some(entry.id.clone()),
            project_name: entry.name.clone(),
            harness_name: harness_name(state, &hold.harness_id),
            hold,
            since_utc_ms,
        })
        .collect())
}

async fn read_feed(
    db: &WorkspaceDb,
    entry: &WorkspaceListEntry,
    known: &[Session],
    extra: &[Session],
    cutoff_utc_ms: i64,
) -> Result<Vec<FeedEvent>, DaemonError> {
    let log = db.event_store();
    let mut events = Vec::new();
    for kind in FEED_KINDS {
        let rows = log.latest_of_kind(kind, FEED_KIND_LIMIT).await?;
        events.extend(
            rows.into_iter()
                .filter(|e| e.session_id.is_some() && e.ts_utc_ms >= cutoff_utc_ms),
        );
    }
    let opened = log
        .latest_of_kind("session.gate_opened", FEED_KIND_LIMIT)
        .await?;
    events.extend(opened.into_iter().filter(|e| e.session_id.is_some()));

    let mut titles: HashMap<String, String> = (known.iter().chain(extra))
        .map(|s| (s.id.0.clone(), s.title.clone()))
        .collect();
    let missing: BTreeSet<&str> = events
        .iter()
        .filter_map(|ev| ev.session_id.as_ref().map(SessionId::as_str))
        .filter(|sid| !titles.contains_key(*sid))
        .collect();
    if !missing.is_empty() {
        let marks = std::iter::repeat_n("?", missing.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id, CASE WHEN json_valid(session_json) THEN json_extract(session_json, '$.title') END \
             FROM sessions WHERE id IN ({marks})"
        );
        let mut query = sqlx::query_as::<_, (String, Option<String>)>(sqlx::AssertSqlSafe(sql));
        for id in &missing {
            query = query.bind(*id);
        }
        for (id, title) in query.fetch_all(db.pool()).await? {
            titles.insert(id, title.unwrap_or_default());
        }
    }
    let to_feed = |event: flow_contracts::StoredEvent| {
        let session_title = titles.get(event.session_id.as_ref()?.as_str())?.clone();
        Some(FeedEvent {
            event,
            session_title,
            project_id: Some(entry.id.clone()),
            project_name: entry.name.clone(),
        })
    };
    Ok(events.into_iter().filter_map(to_feed).collect())
}

impl WorkspaceRead {
    fn without(mut self, entry: &WorkspaceListEntry, why: LeftOutReason) -> Self {
        self.left_out.push(LeftOut::of(entry, why));
        self
    }

    /// One part's facts, or none: a part that cannot be read is left out on its own.
    fn value<T: Default>(
        &mut self,
        entry: &WorkspaceListEntry,
        part: &'static str,
        read: Result<T, DaemonError>,
    ) -> T {
        read.unwrap_or_else(|err| {
            if warn_due(&entry.id.0) {
                tracing::warn!(project = %entry.id.0, part, error = %err, "part of a project unreadable; left out of Needs you");
            }
            self.left_out
                .push(LeftOut::of(entry, LeftOutReason::ReadFailed(part)));
            T::default()
        })
    }

    /// Fills in the facts of an open store, each part on its own.
    async fn fill(
        &mut self,
        state: &AppState,
        entry: &WorkspaceListEntry,
        store: &WorkspaceStore,
        cutoff_utc_ms: i64,
    ) {
        let db = store.db();
        let project = (&entry.id, entry.name.as_str());
        let sessions = db.list_sessions_waiting(Some(project)).await;
        self.sessions = self.value(entry, "sessions", sessions);
        // A card its failed work left Blocked says why on its row (best effort): its latest
        // failed attempt, only while its last move is the one that failure made.
        for s in &mut self.sessions {
            if s.cards.iter().any(|c| c.column == BoardColumn::Blocked)
                && let Ok(checkpoints) = db.list_checkpoints(&s.id).await
            {
                let moves = db.event_store().selection_events(&s.id).await;
                let moves = moves.unwrap_or_default();
                let failed = card_failures(&checkpoints);
                s.card_failures = failed
                    .and_then(|f| blocked_by_failure(f, &moves))
                    .map(Box::new);
            }
        }
        let gates = db.list_open_gates().await;
        let gates = self.value(entry, "gates", gates);
        let questions = db.list_pending_questions(None).await;
        self.questions = self.value(entry, "questions", questions);
        let deliveries = read_deliveries(db, entry, &self.sessions).await;
        (self.deliveries, self.delivery_sessions) = self.value(entry, "deliveries", deliveries);
        let limit_holds = read_limit_holds(state, entry, store).await;
        self.limit_holds = self.value(entry, "limit_holds", limit_holds);
        let triggers = blocked_trigger_facts(db, entry).await;
        self.triggers = self.value(entry, "triggers", triggers);
        let project_agents = db
            .list_project_agents(&entry.id)
            .await
            .map_err(|err| DaemonError::Database(err.to_string()));
        let project_agents = self.value(entry, "unread_programs", project_agents);
        self.unread_programs = unread_programs_of(&project_agents, Some(project)).await;
        let feed = read_feed(
            db,
            entry,
            &self.sessions,
            &self.delivery_sessions,
            cutoff_utc_ms,
        )
        .await;
        self.feed = self.value(entry, "feed", feed);
        let pictures = db.list_pending_picture_requests(None).await;
        self.pictures = self.value(entry, "pictures", pictures);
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
        let (sessions, questions, deliveries, limit_holds, triggers, unread_programs, feed) = (
            lost("sessions"),
            lost("questions"),
            lost("deliveries"),
            lost("limit_holds"),
            lost("triggers"),
            lost("unread_programs"),
            lost("feed"),
        );
        let (gates, pictures) = (sessions || lost("gates"), lost("pictures"));
        refresh(sessions, &mut facts.sessions, read.sessions);
        refresh(gates, &mut facts.gates, read.gates);
        refresh(questions, &mut facts.questions, read.questions);
        refresh(deliveries, &mut facts.deliveries, read.deliveries);
        refresh(
            deliveries,
            &mut facts.delivery_sessions,
            read.delivery_sessions,
        );
        refresh(limit_holds, &mut facts.limit_holds, read.limit_holds);
        refresh(triggers, &mut facts.triggers, read.triggers);
        refresh(
            unread_programs,
            &mut facts.unread_programs,
            read.unread_programs,
        );
        refresh(feed, &mut facts.feed, read.feed);
        refresh(pictures, &mut facts.pictures, read.pictures);
        WorkspaceRead {
            sessions: facts.sessions.clone(),
            gates: facts.gates.clone(),
            questions: facts.questions.clone(),
            deliveries: facts.deliveries.clone(),
            delivery_sessions: facts.delivery_sessions.clone(),
            limit_holds: facts.limit_holds.clone(),
            triggers: facts.triggers.clone(),
            unread_programs: facts.unread_programs.clone(),
            feed: facts.feed.clone(),
            pictures: facts.pictures.clone(),
            left_out: read.left_out,
        }
    }

    /// Whether every project whose reads fail has failed for [`KEEP_FOR`] or longer.
    pub fn failing_long(&self, now: Instant) -> bool {
        (self.failing.values()).all(|since| now.duration_since(*since) >= KEEP_FOR)
    }
}

/// Reads the facts of the workspace `entry`; each part that cannot be read is left out alone.
async fn read_workspace(
    state: &AppState,
    entry: &WorkspaceListEntry,
    cutoff_utc_ms: i64,
) -> WorkspaceRead {
    let mut read = WorkspaceRead::default();
    let why = match state.workspaces.lookup(&entry.root_path).await {
        Ok(WorkspaceLookup::Open(store)) => {
            read.fill(state, entry, &store, cutoff_utc_ms).await;
            return read;
        }
        Ok(WorkspaceLookup::Unavailable(_)) => LeftOutReason::FolderGone,
        Ok(WorkspaceLookup::Uninitialized(_)) => LeftOutReason::StoreNotMade,
        Ok(WorkspaceLookup::Outdated(_)) => LeftOutReason::OlderSchema,
        Err(err) => {
            read.value::<()>(entry, "store", Err(err));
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
    let cutoff_utc_ms = now_utc_ms().saturating_sub(ACTIVITY_FEED_WINDOW_MS);
    let read_one = async |at: usize, entry: &WorkspaceListEntry| {
        let read = tokio::time::timeout(bound, read_workspace(state, entry, cutoff_utc_ms)).await;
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
        for session in read.delivery_sessions {
            if !all.sessions.iter().any(|s| s.id == session.id) {
                all.sessions.push(session);
            }
        }
        all.gates.extend(read.gates);
        all.questions.extend(read.questions);
        all.deliveries.extend(read.deliveries);
        all.limit_holds.extend(read.limit_holds);
        all.triggers.extend(read.triggers);
        all.unread_programs.extend(read.unread_programs);
        all.feed.extend(read.feed);
        all.pictures.extend(read.pictures);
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
        if warn_due(":agents") {
            tracing::warn!(error = %err, "agents unreadable; skipping their items");
        }
        Vec::new()
    });
    all.unread_programs
        .extend(unread_programs_of(&agents, None).await);
    // A broken catalog.json must not hide the rest of "Needs you".
    let removed_models = removed_model_facts(state, &agents)
        .await
        .unwrap_or_else(|err| {
            if warn_due(":catalog") {
                tracing::warn!(error = ?err, "catalog unreadable; skipping removed-model items");
            }
            Vec::new()
        });
    let unread_code = state
        .db
        .flows_with_unread_code()
        .await
        .unwrap_or_else(|err| {
            if warn_due(":unread_code") {
                tracing::warn!(error = %err, "flows unreadable; skipping unread-script items");
            }
            Vec::new()
        });
    let snapshot = derive_attention_snapshot(&AttentionSources {
        sessions: &all.sessions,
        gates: &all.gates,
        questions: &all.questions,
        breakpoints: &state.session_drivers.held.undecided(),
        deliveries: &all.deliveries,
        limit_holds: &all.limit_holds,
        triggers: &all.triggers,
        removed_models: &removed_models,
        unread_programs: &all.unread_programs,
        unread_code: &unread_code,
        agents: &agents,
        feed: &all.feed,
        pictures: &all.pictures,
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

    /// Each new workspace part (`questions`, `deliveries` with their ended sessions, `limit_holds`,
    /// `unread_programs`, and `feed`) stands in when its own read fails and clears when read empty.
    #[test]
    fn kept_facts_stand_in_each_new_workspace_part_independently() {
        use flow_contracts::{
            AgentId, HarnessId, QuestionId, TurnId,
            session_runtime::{LimitHoldReason, LimitHoldSummary},
        };

        let entry = WorkspaceListEntry {
            id: ProjectId("prj_1".to_owned()),
            name: "Shop".to_owned(),
            root_path: "/nowhere".into(),
            created_at_utc_ms: 1,
            updated_at_utc_ms: 1,
        };
        let sid = SessionId::new("ses_ended");
        let Some(ended_session): Option<Session> = serde_json::from_value(serde_json::json!({
            "id": "ses_ended", "project_id": "prj_1", "project_name": "Shop",
            "title": "Done", "brief": "", "status": "Completed", "yolo_enabled": false,
            "delivered_round": 0, "current_round": 1, "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName", "turns": [], "cards": [],
            "timeline": [], "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 1
        }))
        .ok() else {
            panic!("valid session fixture");
        };
        let whole = WorkspaceRead {
            questions: vec![UserQuestion {
                id: QuestionId::new("qst_1"),
                session_id: SessionId::new("ses_live"),
                turn_id: TurnId::new("trn_1"),
                card_id: None,
                node_id: flow_contracts::NodeId::new("n1"),
                invocation_id: "inv_1".to_owned(),
                round_number: 1,
                dedup_key: "k1".to_owned(),
                prompt_text: "Which?".to_owned(),
                rationale: String::new(),
                choices: Vec::new(),
                default_answer: "A".to_owned(),
                asked_at_utc_ms: 10,
                answer: None,
                answer_mode: None,
                answered_by: None,
                answer_reason: None,
                attribution: None,
                answered_at_utc_ms: None,
                ask_more: None,
            }],
            deliveries: vec![DeliveryWaitFact {
                session_id: sid,
                folder_id: "fld_1".to_owned(),
                outcome: DeliveryOutcome::Conflict {
                    files: vec!["a.rs".to_owned()],
                },
                since_utc_ms: 20,
            }],
            delivery_sessions: vec![ended_session],
            limit_holds: vec![LimitHoldFact {
                project_id: Some(entry.id.clone()),
                project_name: entry.name.clone(),
                harness_name: "Codex".to_owned(),
                hold: LimitHoldSummary {
                    harness_id: HarnessId::new("Codex"),
                    workspace_root: "/nowhere".to_owned(),
                    why: LimitHoldReason::Quota,
                    reset_at_utc_ms: None,
                    next_try_at_utc_ms: 50,
                    retry_in_ms: 10,
                    tries: 1,
                    affected_agents: Vec::new(),
                    moved_agents: Vec::new(),
                    waiting: Vec::new(),
                },
                since_utc_ms: 30,
            }],
            unread_programs: vec![UnreadProgramFact {
                agent_id: AgentId::new("agt_1"),
                agent_name: "Helper".to_owned(),
                project_id: Some(entry.id.clone()),
                project_name: entry.name.clone(),
                changed: false,
                since_utc_ms: 40,
            }],
            ..WorkspaceRead::default()
        };
        let (mut kept, t0) = (KeptFacts::default(), Instant::now());
        kept.stand_in(&entry, whole, t0);

        // Failing only `deliveries` keeps deliveries + delivery_sessions while fresh empty parts clear.
        let deliv_lost =
            WorkspaceRead::default().without(&entry, LeftOutReason::ReadFailed("deliveries"));
        let got = kept.stand_in(&entry, deliv_lost, t0 + Duration::from_secs(5));
        assert_eq!(
            (
                got.deliveries.len(),
                got.delivery_sessions.len(),
                got.questions.len(),
                got.limit_holds.len(),
                got.unread_programs.len(),
            ),
            (1, 1, 0, 0, 0)
        );
    }
}

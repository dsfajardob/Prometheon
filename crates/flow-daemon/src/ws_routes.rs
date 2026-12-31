//! `GET /ws/sessions/{id}`, `GET /ws/global`, and `GET /ws/invocations/{id}`: read-only
//! WebSocket replay and live event streams with `1013` lag cutoff and invocation follow filtering.

use std::{collections::HashMap, future::Future, path::PathBuf, sync::Arc, time::Duration};

use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, close_code};
use axum::extract::{Path as AxumPath, Query, State, WebSocketUpgrade};
use axum::{Router, response::Response, routing::get};
use flow_contracts::{
    AttentionChangedFrame, AttentionSnapshot, EphemeralEvent, EphemeralPayload, EventFilter,
    EventPayload, EventStore, PlansChangedFrame, ProjectId, SessionEvent, SessionId, StoredEvent,
    WsClientCommand, now_utc_ms,
};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::{
    broadcast::{self, error::TryRecvError},
    mpsc,
};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::attention_watch::{AttentionReceiver, AttentionWatch};
use crate::error::Spec002ApiError;
use crate::event_store::{
    EventRecvOutcome, InvocationDeltaSnapshot, LagAwareReceiver, MAX_SUBSCRIBER_LAG_EVENTS,
    WS_CLOSE_CODE_LAGGED, WorkspaceEventStore, event_kind_label,
};
use crate::routes::AppState;
use crate::workspace_stores::{WorkspaceLookup, WorkspaceStore};

const REPLAY_PAGE_LIMIT: u32 = 512;
const STORE_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const GLOBAL_DISCOVERY_INTERVAL: Duration = Duration::from_millis(200);
const LAGGED_REASON: &str = "subscriber lagged beyond 10000 events";
const GLOBAL_SESSION_KINDS: &str = "session_started,settings_changed,session_pausing,\
session_paused,session_resumed,session_finished,session_reopened,round_started,turn_started,\
turn_finished,turn_held,turn_skipped,turn_progress,gate_opened,gate_resolved,limit_reached,\
limit_hit,limit_cleared,invocation_started,invocation_finished";
/// The stored session events that can change "Needs you" and poke its watch (never a run
/// event, progress or output).
const ATTENTION_KINDS: &str = "session_started,session_paused,session_resumed,session_finished,\
session_reopened,turn_started,turn_finished,turn_held,turn_skipped,gate_opened,gate_resolved,\
card_moved,question_asked,question_answered,delivery_finished,appetite_exceeded,\
breakpoint_reached,breakpoint_resolved,limit_hit,limit_cleared";

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct WsCursorQuery {
    #[serde(default, alias = "after_seq")]
    pub since_seq: u64,
    #[serde(default)]
    pub tail: bool,
    /// `/ws/global` only: also send `attention.changed` frames (`attention=1`).
    #[serde(default, deserialize_with = "query_flag")]
    pub attention: bool,
}

/// A flag of a query string: `1` or `true`.
fn query_flag<'de, D: serde::Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    Ok(matches!(String::deserialize(de)?.as_str(), "1" | "true"))
}

/// `GET /api/watch/active` (mounted under `/api` by `routes.rs`).
pub fn watch_router() -> Router<AppState> {
    Router::new().route("/watch/active", get(watch_active))
}

/// Every agent at work now across the known workspaces, the longest running first. Reads what
/// the daemon holds in memory and each store read-only; a store that cannot be read is skipped.
async fn watch_active(
    State(state): State<AppState>,
) -> Result<axum::Json<flow_contracts::WatchActiveResponse>, Spec002ApiError> {
    let now = now_utc_ms();
    let agents = state.db.list_agents().await.unwrap_or_default();
    let workspaces = (state.db.list_workspaces().await)
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    let mut invocations = Vec::new();
    for entry in workspaces {
        let Ok(WorkspaceLookup::Open(store)) = state.workspaces.lookup(&entry.root_path).await
        else {
            continue;
        };
        let running = store.db().event_store().watch_running();
        let mut sessions: HashMap<SessionId, Option<flow_contracts::Session>> = HashMap::new();
        // A project's own agents, read once per project rather than once per running agent.
        let mut project_agents: HashMap<ProjectId, Vec<flow_contracts::AgentProfile>> =
            HashMap::new();
        for (sid, run, frame) in running {
            if !sessions.contains_key(&sid) {
                let found = store.db().get_session(&sid, None).await.ok().flatten();
                sessions.insert(sid.clone(), found);
            }
            let Some(Some(session)) = sessions.get(&sid) else {
                continue;
            };
            let mut profiles = agents.iter();
            let profile = profiles.find(|a| a.id == run.agent_id);
            let project_profile = match (profile, &session.project_id) {
                (None, Some(pid)) => {
                    if !project_agents.contains_key(pid) {
                        let list = store
                            .db()
                            .list_project_agents(pid)
                            .await
                            .unwrap_or_default();
                        project_agents.insert(pid.clone(), list);
                    }
                    project_agents
                        .get(pid)
                        .and_then(|list| list.iter().find(|a| a.id == run.agent_id))
                        .cloned()
                }
                (Some(_) | None, _) => None,
            };
            invocations.push(watch_entry(
                session,
                run,
                frame,
                profile.or(project_profile.as_ref()),
                now,
            ));
        }
    }
    sort_watch(&mut invocations);
    Ok(axum::Json(flow_contracts::WatchActiveResponse {
        invocations,
    }))
}

/// The longest running first, then by invocation id so the order is stable.
fn sort_watch(list: &mut [flow_contracts::WatchActiveInvocation]) {
    list.sort_by(|a, b| {
        (a.running.started_at_utc_ms, &a.running.invocation_id)
            .cmp(&(b.running.started_at_utc_ms, &b.running.invocation_id))
    });
}

/// One Watch wall entry from the session, the running invocation and its last live frame.
fn watch_entry(
    session: &flow_contracts::Session,
    run: flow_contracts::LiveRunningInvocation,
    frame: Option<flow_contracts::InvocationProgressEvent>,
    profile: Option<&flow_contracts::AgentProfile>,
    now_utc_ms: i64,
) -> flow_contracts::WatchActiveInvocation {
    let card_id = (frame.as_ref().and_then(|f| f.active_card_id.clone())).or(run.card_id.clone());
    let card = (card_id.as_ref()).and_then(|id| session.cards.iter().find(|c| &c.id == id));
    // The CLI it runs on, which a session's change may have moved off its agent's own.
    let own = profile.and_then(|p| match &p.runtime {
        flow_contracts::AgentRuntimeConfig::CliHarness { provider, .. } => {
            Some(provider.as_str().to_owned())
        }
        flow_contracts::AgentRuntimeConfig::CustomProgram { .. } => None,
    });
    let harness_id = (run.harness_id.as_ref().map(|h| h.as_str().to_owned())).or(own);
    let since_start = u64::try_from(now_utc_ms.saturating_sub(run.started_at_utc_ms)).unwrap_or(0);
    let (state, last_action, elapsed_ms, ratio, limit) = match frame {
        Some(f) => (
            f.state,
            f.last_action,
            f.elapsed_ms,
            f.tightest_limit_ratio,
            f.tightest_limit,
        ),
        None => (None, None, since_start, None, None),
    };
    flow_contracts::WatchActiveInvocation {
        session_id: session.id.clone(),
        session_title: session.title.clone(),
        project_name: session.project_name.clone(),
        agent_name: profile.map_or_else(|| run.agent_id.as_str().to_owned(), |p| p.name.clone()),
        harness_id,
        active_card_code: card.map(|c| c.code.clone()),
        active_card_title: card.map(|c| c.title.clone()),
        active_card_id: card_id,
        running: run,
        state,
        last_action,
        elapsed_ms,
        tightest_limit_ratio: ratio,
        tightest_limit: limit,
    }
}

pub fn ws_router() -> Router<AppState> {
    Router::new()
        .route("/ws/sessions/{id}", get(ws_session_events))
        .route("/ws/global", get(ws_global_events))
        .route("/ws/invocations/{id}", get(ws_invocation_events))
}

const fn exceeds_cutoff(watermark: u64, since_seq: u64) -> bool {
    watermark.saturating_sub(since_seq) > MAX_SUBSCRIBER_LAG_EVENTS
}

/// Pure predicate selecting session-level status, turn, gate, limit and invocation start/end
/// events for `/ws/global`. The start carries ids only; the end adds `output_summary` (at most
/// 240 characters, secrets masked).
#[must_use]
pub fn is_global_stream_event(stored: &StoredEvent) -> bool {
    has_session_kind(stored, GLOBAL_SESSION_KINDS)
}

fn has_session_kind(stored: &StoredEvent, kinds: &str) -> bool {
    event_kind_label(&stored.payload)
        .strip_prefix("session.")
        .is_some_and(|k| kinds.split(',').any(|allowed| allowed == k))
}

fn is_inv_finished(stored: &StoredEvent, target: &str) -> bool {
    matches!(
        &stored.payload,
        EventPayload::Session(SessionEvent::InvocationFinished { invocation_id, .. }) if invocation_id == target
    )
}

async fn send_json(ws_tx: &mut (impl Sink<Message> + Unpin), val: &impl Serialize) -> bool {
    let Ok(json) = serde_json::to_string(val) else {
        return false;
    };
    ws_tx.send(Message::Text(json.into())).await.is_ok()
}

async fn send_close(ws_tx: &mut (impl Sink<Message> + Unpin), code: u16, reason: &'static str) {
    let frame = CloseFrame {
        code,
        reason: Utf8Bytes::from_static(reason),
    };
    let _ = ws_tx.send(Message::Close(Some(frame))).await;
}

async fn drain_ephemeral(
    ws_tx: &mut (impl Sink<Message> + Unpin),
    rx: &mut broadcast::Receiver<(u64, EphemeralEvent)>,
    accept: impl Fn(u64, &EphemeralEvent) -> bool,
) -> bool {
    loop {
        match rx.try_recv() {
            Ok((seq, ev)) if accept(seq, &ev) && !send_json(ws_tx, &ev).await => return false,
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return true,
        }
    }
}

enum ReplayScope<'a> {
    Filtered(&'a EventFilter, fn(&StoredEvent) -> bool),
    Invocation(&'a str),
}

async fn replay_pages(
    ws_tx: &mut (impl Sink<Message> + Unpin),
    store: &WorkspaceEventStore,
    scope: ReplayScope<'_>,
    cursor: &mut u64,
    max_seq: Option<u64>,
) -> Option<(bool, bool)> {
    let (mut saw_any, mut saw_fin) = (false, false);
    while max_seq.is_none_or(|cap| *cursor < cap) {
        let batch = match scope {
            ReplayScope::Filtered(f, _) => {
                store.replay(f, *cursor, REPLAY_PAGE_LIMIT).await.ok()?
            }
            ReplayScope::Invocation(id) => store
                .replay_for_invocation(id, *cursor, REPLAY_PAGE_LIMIT)
                .await
                .ok()?,
        };
        let batch_len = batch.len();
        if batch_len == 0 {
            break;
        }
        for stored in batch {
            if max_seq.is_some_and(|cap| stored.seq > cap) {
                break;
            }
            (saw_any, *cursor) = (true, stored.seq);
            let send = match scope {
                ReplayScope::Filtered(_, accept) => accept(&stored),
                ReplayScope::Invocation(_) => true,
            };
            if send && !send_json(ws_tx, &stored).await {
                return None;
            }
            if matches!(scope, ReplayScope::Invocation(id) if is_inv_finished(&stored, id)) {
                saw_fin = true;
                break;
            }
        }
        if saw_fin || u32::try_from(batch_len).unwrap_or(u32::MAX) < REPLAY_PAGE_LIMIT {
            break;
        }
    }
    Some((saw_any, saw_fin))
}

async fn collect_open_stores(
    db: &crate::db::DaemonDb,
    workspaces: &crate::workspace_stores::WorkspaceStores,
    include_registered_on_disk: bool,
) -> Vec<Arc<WorkspaceStore>> {
    let mut by_root = HashMap::<PathBuf, Arc<WorkspaceStore>>::new();
    for store in workspaces.open_stores_snapshot().await {
        by_root.insert(store.paths().workspace_root.clone(), store);
    }
    if include_registered_on_disk && let Ok(entries) = db.list_workspaces().await {
        for e in entries {
            if !by_root.contains_key(&e.root_path)
                && let Ok(WorkspaceLookup::Open(s)) = workspaces.lookup(&e.root_path).await
            {
                by_root.entry(s.paths().workspace_root.clone()).or_insert(s);
            }
        }
    }
    by_root.into_values().collect()
}

async fn find_in_workspaces<T, F, Fut>(
    state: &AppState,
    not_found_msg: String,
    mut probe: F,
) -> Result<T, Spec002ApiError>
where
    F: FnMut(Arc<WorkspaceStore>) -> Fut,
    Fut: Future<Output = Result<Option<T>, Spec002ApiError>>,
{
    for store in state.workspaces.open_stores_snapshot().await {
        if let Some(found) = probe(store).await? {
            return Ok(found);
        }
    }
    state
        .workspaces
        .search(&state.db, false, |_, store| probe(store))
        .await?
        .into_write_result(not_found_msg)
}

enum SingleStoreMode {
    Session(SessionId),
    Invocation { id: String, has_inv_row: bool },
}

impl SingleStoreMode {
    fn matches_ephemeral_scope(&self, ev: &EphemeralEvent) -> bool {
        match self {
            Self::Session(sid) => {
                ev.session_id.as_ref().is_none_or(|s| s == sid)
                    || ev.top_session_id.as_ref() == Some(sid)
            }
            Self::Invocation { id, .. } => ev.invocation_id == *id,
        }
    }

    fn matches_ephemeral(
        &self,
        seq: u64,
        ev: &EphemeralEvent,
        followed: &HashMap<String, u64>,
    ) -> bool {
        if !self.matches_ephemeral_scope(ev) {
            return false;
        }
        match self {
            Self::Session(_) => followed
                .get(&ev.invocation_id)
                .is_some_and(|&cutoff| seq > cutoff),
            Self::Invocation { id, .. } => followed.get(id).is_none_or(|&cutoff| seq > cutoff),
        }
    }

    fn matches_durable(&self, ev: &StoredEvent) -> bool {
        match self {
            Self::Session(sid) => ev.session_id.as_ref() == Some(sid),
            Self::Invocation { id, .. } => {
                ev.invocation_id.as_deref() == Some(id.as_str()) || is_inv_finished(ev, id)
            }
        }
    }

    fn is_terminal(&self, ev: &StoredEvent) -> bool {
        matches!(self, Self::Invocation { id, .. } if is_inv_finished(ev, id))
    }
}

struct SingleStoreSub {
    mode: SingleStoreMode,
    since_seq: u64,
    tail: bool,
    snap: Option<Box<InvocationDeltaSnapshot>>,
    initial_cutoff: u64,
    event_store: Arc<WorkspaceEventStore>,
    durable_rx: LagAwareReceiver,
    ephemeral_rx: broadcast::Receiver<(u64, EphemeralEvent)>,
    pool: SqlitePool,
    superseded: CancellationToken,
}

impl SingleStoreSub {
    fn new(store: &WorkspaceStore, mode: SingleStoreMode, query: WsCursorQuery) -> Self {
        let event_store = Arc::clone(store.db().event_store());
        let durable_rx = event_store.subscribe_lag_aware();
        let (snap, initial_cutoff, ephemeral_rx) = match &mode {
            SingleStoreMode::Session(_) => (None, 0, event_store.subscribe_ephemeral_sequenced()),
            SingleStoreMode::Invocation { id, .. } => {
                let (s, cutoff, rx) = event_store.follow_invocation_sequenced(id);
                (s.map(Box::new), cutoff, rx)
            }
        };
        Self {
            mode,
            since_seq: query.since_seq,
            tail: query.tail,
            snap,
            initial_cutoff,
            durable_rx,
            ephemeral_rx,
            pool: store.db().pool().clone(),
            superseded: store.superseded(),
            event_store,
        }
    }
}

async fn apply_client_cmd(
    ws_tx: &mut (impl Sink<Message> + Unpin),
    sub: &mut SingleStoreSub,
    followed: &mut HashMap<String, u64>,
    text: &str,
) -> bool {
    if !matches!(sub.mode, SingleStoreMode::Session(_)) {
        return true;
    }
    let Ok(cmd) = serde_json::from_str::<WsClientCommand>(text) else {
        return true;
    };
    match cmd {
        WsClientCommand::Follow(inv_id) => {
            let mode = &sub.mode;
            if !drain_ephemeral(ws_tx, &mut sub.ephemeral_rx, |seq, e| {
                mode.matches_ephemeral(seq, e, followed)
            })
            .await
            {
                return false;
            }
            // Keep `sub.ephemeral_rx` intact so live frames for other followed invocations are
            // never dropped; record the exact internal broadcast sequence captured by `snap` so
            // any frame for `inv_id` already folded into `snap` is skipped without duplication.
            let (snap, cutoff) = sub.event_store.snapshot_invocation_sequenced(&inv_id);
            followed.insert(inv_id, cutoff);
            for ev in snap
                .into_iter()
                .flat_map(|s| s.catchup_events(now_utc_ms()))
            {
                if sub.mode.matches_ephemeral_scope(&ev) && !send_json(ws_tx, &ev).await {
                    return false;
                }
            }
        }
        WsClientCommand::Unfollow(inv_id) => {
            followed.remove(&inv_id);
        }
    }
    true
}

async fn drive_single_store_stream<Tx, Rx, E>(mut ws_tx: Tx, mut ws_rx: Rx, mut sub: SingleStoreSub)
where
    Tx: Sink<Message, Error = E> + Unpin,
    Rx: Stream<Item = Result<Message, E>> + Unpin,
{
    let Ok(watermark) = sub.event_store.last_seq().await else {
        return;
    };
    if !sub.tail && exceeds_cutoff(watermark, sub.since_seq) {
        send_close(&mut ws_tx, WS_CLOSE_CODE_LAGGED, LAGGED_REASON).await;
        return;
    }

    let mut cursor = if sub.tail { watermark } else { sub.since_seq };
    let mut followed = HashMap::<String, u64>::new();
    match &sub.mode {
        SingleStoreMode::Session(sid) => {
            if !sub.tail {
                let f = EventFilter {
                    session_id: Some(sid.clone()),
                    run_id: None,
                };
                let scope = ReplayScope::Filtered(&f, |_| true);
                if replay_pages(
                    &mut ws_tx,
                    &sub.event_store,
                    scope,
                    &mut cursor,
                    Some(watermark),
                )
                .await
                .is_none()
                {
                    return;
                }
            }
            cursor = cursor.max(watermark);
            // Once, after the last replayed event: the running read covers every start before it.
            let done = EphemeralEvent {
                session_id: Some(sid.clone()),
                ..EphemeralEvent::new(now_utc_ms(), String::new(), EphemeralPayload::ReplayDone)
            };
            if !send_json(&mut ws_tx, &done).await {
                return;
            }
        }
        SingleStoreMode::Invocation { id, has_inv_row } => {
            let (saw_any, saw_fin) = if sub.tail {
                let fin: i64 = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM events WHERE invocation_id = ?1 \
                     AND kind = 'session.invocation_finished' LIMIT 1)",
                )
                .bind(id)
                .fetch_one(&sub.pool)
                .await
                .unwrap_or(0);
                (false, fin != 0)
            } else {
                let scope = ReplayScope::Invocation(id);
                let Some(pair) = replay_pages(
                    &mut ws_tx,
                    &sub.event_store,
                    scope,
                    &mut cursor,
                    Some(watermark),
                )
                .await
                else {
                    return;
                };
                pair
            };
            cursor = cursor.max(watermark);
            let snapshot = sub.snap.take();
            if saw_fin || (snapshot.is_none() && !saw_any && *has_inv_row) {
                send_close(&mut ws_tx, close_code::NORMAL, "").await;
                return;
            }
            followed.insert(id.clone(), sub.initial_cutoff);
            for ev in snapshot
                .into_iter()
                .flat_map(|s| s.catchup_events(now_utc_ms()))
            {
                if !send_json(&mut ws_tx, &ev).await {
                    return;
                }
            }
        }
    }

    let mut pool_tick = tokio::time::interval(STORE_CHECK_INTERVAL);
    loop {
        tokio::select! {
            incoming = ws_rx.next() => match incoming {
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                Some(Ok(Message::Text(t))) if !apply_client_cmd(&mut ws_tx, &mut sub, &mut followed, t.as_str()).await => return,
                Some(Ok(Message::Text(_) | Message::Binary(_) | Message::Ping(_) | Message::Pong(_))) => {}
            },
            ephem = sub.ephemeral_rx.recv() => match ephem {
                Ok((seq, ev)) if sub.mode.matches_ephemeral(seq, &ev, &followed) && !send_json(&mut ws_tx, &ev).await => return,
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            durable = sub.durable_rx.recv() => match durable {
                EventRecvOutcome::Event(stored) if stored.seq > cursor => {
                    cursor = stored.seq;
                    if sub.mode.matches_durable(&stored) {
                        let mode = &sub.mode;
                        if !drain_ephemeral(&mut ws_tx, &mut sub.ephemeral_rx, |seq, e| mode.matches_ephemeral(seq, e, &followed)).await
                            || !send_json(&mut ws_tx, &*stored).await
                        {
                            return;
                        }
                        if sub.mode.is_terminal(&stored) {
                            break;
                        }
                    }
                }
                EventRecvOutcome::Event(_) => {}
                EventRecvOutcome::LaggedCutoff { close_code, .. } => {
                    send_close(&mut ws_tx, close_code, LAGGED_REASON).await;
                    return;
                }
                EventRecvOutcome::Closed => break,
            },
            () = sub.superseded.cancelled() => {
                if let SingleStoreMode::Session(sid) = &sub.mode {
                    let f = EventFilter { session_id: Some(sid.clone()), run_id: None };
                    let _ = replay_pages(&mut ws_tx, &sub.event_store, ReplayScope::Filtered(&f, |_| true), &mut cursor, None).await;
                }
                break;
            },
            _ = pool_tick.tick() => if sub.pool.is_closed() {
                break;
            },
        }
    }
    send_close(&mut ws_tx, close_code::NORMAL, "").await;
}

pub(crate) async fn ws_session_events(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<WsCursorQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, Spec002ApiError> {
    let sid = SessionId::new(id);
    let store = find_in_workspaces(&state, format!("Session '{sid}' not found"), |s| {
        let sid = sid.clone();
        async move { Ok(s.db().get_session(&sid, None).await?.map(|_| s)) }
    })
    .await?;
    let sub = SingleStoreSub::new(&store, SingleStoreMode::Session(sid), query);
    Ok(ws.on_upgrade(move |sock| {
        let (tx, rx) = sock.split();
        drive_single_store_stream(tx, rx, sub)
    }))
}

async fn ws_invocation_events(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<WsCursorQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, Spec002ApiError> {
    let (store, has_inv_row) =
        find_in_workspaces(&state, format!("Invocation '{id}' not found"), |s| {
            let id = id.clone();
            async move {
                let active = s.db().event_store().follow_invocation(&id).0.is_some();
                let (row, ev): (i64, i64) = sqlx::query_as(
                    "SELECT EXISTS(SELECT 1 FROM invocations WHERE id = ?1 LIMIT 1), \
                            EXISTS(SELECT 1 FROM events WHERE invocation_id = ?1 LIMIT 1)",
                )
                .bind(&id)
                .fetch_one(s.db().pool())
                .await
                .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
                Ok((active || row != 0 || ev != 0).then_some((s, row != 0)))
            }
        })
        .await?;
    let mode = SingleStoreMode::Invocation { id, has_inv_row };
    let sub = SingleStoreSub::new(&store, mode, query);
    Ok(ws.on_upgrade(move |sock| {
        let (tx, rx) = sock.split();
        drive_single_store_stream(tx, rx, sub)
    }))
}

type GlobalBusItem = (PathBuf, Option<Result<Box<StoredEvent>, u16>>);

struct GlobalAttachedStore {
    weak: std::sync::Weak<WorkspaceStore>,
    superseded: CancellationToken,
    pool: SqlitePool,
    cursor: u64,
}

struct GlobalHub {
    db: crate::db::DaemonDb,
    workspaces: Arc<crate::workspace_stores::WorkspaceStores>,
    attention: Arc<AttentionWatch>,
    since_seq: u64,
    tail: bool,
    attached: HashMap<PathBuf, GlobalAttachedStore>,
    tx: mpsc::Sender<GlobalBusItem>,
    tasks: JoinSet<()>,
}

impl GlobalHub {
    async fn sync(&mut self, initial: bool, ws_tx: &mut (impl Sink<Message> + Unpin)) -> bool {
        while self.tasks.try_join_next().is_some() {}
        for store in collect_open_stores(&self.db, &self.workspaces, initial).await {
            let root = store.paths().workspace_root.clone();
            if let Some(cur) = self.attached.get(&root)
                && cur
                    .weak
                    .upgrade()
                    .is_some_and(|existing| Arc::ptr_eq(&existing, &store))
                && !cur.superseded.is_cancelled()
                && !cur.pool.is_closed()
            {
                continue;
            }
            let ev_store = store.db().event_store();
            let mut rx = ev_store.subscribe_lag_aware();
            let Ok(wm) = ev_store.last_seq().await else {
                continue;
            };
            let start = self.attached.get(&root).map_or_else(
                || {
                    if self.tail {
                        wm
                    } else if initial {
                        self.since_seq
                    } else {
                        0
                    }
                },
                |s| s.cursor,
            );
            // A tailing client skips the history of a store it first meets (start is its
            // watermark), never what a store it follows again wrote while it was away.
            if exceeds_cutoff(wm, start) {
                send_close(ws_tx, WS_CLOSE_CODE_LAGGED, LAGGED_REASON).await;
                return false;
            }
            if wm > start {
                let (mut cursor, f) = (start, EventFilter::default());
                let scope = ReplayScope::Filtered(&f, is_global_stream_event);
                if replay_pages(ws_tx, ev_store, scope, &mut cursor, Some(wm))
                    .await
                    .is_none()
                {
                    return false;
                }
            }
            self.attached.insert(
                root.clone(),
                GlobalAttachedStore {
                    weak: Arc::downgrade(&store),
                    superseded: store.superseded(),
                    pool: store.db().pool().clone(),
                    cursor: wm,
                },
            );
            let (tx, superseded) = (self.tx.clone(), store.superseded());
            let attention = Arc::clone(&self.attention);
            self.tasks.spawn(async move {
                loop {
                    tokio::select! {
                        () = superseded.cancelled() => {
                            let _ = tx.send((root, None)).await;
                            return;
                        }
                        out = rx.recv() => match out {
                            EventRecvOutcome::Event(ev) => {
                                // Poke site 1: a stored event that can change "Needs you".
                                if has_session_kind(&ev, ATTENTION_KINDS) {
                                    attention.poke();
                                }
                                if is_global_stream_event(&ev) && tx.send((root.clone(), Some(Ok(ev)))).await.is_err() {
                                    return;
                                }
                            }
                            EventRecvOutcome::LaggedCutoff { close_code, .. } => {
                                let _ = tx.send((root, Some(Err(close_code)))).await;
                                return;
                            }
                            EventRecvOutcome::Closed => return,
                        }
                    }
                }
            });
            // A store attached late was replayed, not relayed: what it holds may be new.
            if !initial {
                self.attention.poke();
            }
        }
        true
    }
}

async fn ws_global_events(
    State(state): State<AppState>,
    Query(query): Query<WsCursorQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, Spec002ApiError> {
    let (db, workspaces) = (state.db.clone(), Arc::clone(&state.workspaces));
    let attention = Arc::clone(&state.attention);
    let plans = state.limit_holds.watch_plans();
    Ok(ws.on_upgrade(move |sock| {
        let (tx, rx) = sock.split();
        drive_global_stream(tx, rx, db, workspaces, query, (attention, plans))
    }))
}

/// The next snapshot published to `rx`; never, without one.
async fn attention_changed(rx: &mut Option<AttentionReceiver>) -> Option<Arc<AttentionSnapshot>> {
    let Some(rx) = rx.as_mut() else {
        return std::future::pending().await;
    };
    rx.changed().await.ok()?;
    rx.borrow_and_update().clone()
}

/// Waits for the next save of plan readings or a limit hit; never, once the daemon's counter is
/// gone.
async fn plans_moved(rx: &mut tokio::sync::watch::Receiver<u64>) {
    if rx.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn drive_global_stream<Tx, Rx, E>(
    mut ws_tx: Tx,
    mut ws_rx: Rx,
    db: crate::db::DaemonDb,
    workspaces: Arc<crate::workspace_stores::WorkspaceStores>,
    query: WsCursorQuery,
    (attention, mut plans): (Arc<AttentionWatch>, tokio::sync::watch::Receiver<u64>),
) where
    Tx: Sink<Message, Error = E> + Unpin,
    Rx: Stream<Item = Result<Message, E>> + Unpin,
{
    let (tx, mut mpsc_rx) = mpsc::channel::<GlobalBusItem>(512);
    let mut hub = GlobalHub {
        db,
        workspaces,
        attention,
        since_seq: query.since_seq,
        tail: query.tail,
        attached: HashMap::new(),
        tx,
        tasks: JoinSet::new(),
    };
    if !hub.sync(true, &mut ws_tx).await {
        return;
    }
    let mut frames = query.attention.then(|| hub.attention.subscribe());
    let mut tick = tokio::time::interval(GLOBAL_DISCOVERY_INTERVAL);
    loop {
        let mut resync = false;
        tokio::select! {
            incoming = ws_rx.next() => match incoming {
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                Some(Ok(Message::Text(_) | Message::Binary(_) | Message::Ping(_) | Message::Pong(_))) => {}
            },
            item = mpsc_rx.recv() => match item {
                Some((root, Some(Ok(stored)))) => {
                    if let Some(attached) = hub.attached.get_mut(&root)
                        && stored.seq > attached.cursor
                    {
                        attached.cursor = stored.seq;
                        if !send_json(&mut ws_tx, &*stored).await {
                            return;
                        }
                    }
                }
                Some((_, Some(Err(code)))) => {
                    send_close(&mut ws_tx, code, LAGGED_REASON).await;
                    return;
                }
                Some((_, None)) => resync = true,
                None => {}
            },
            () = plans_moved(&mut plans) => {
                // Plan readings or a limit hit were saved: the app reads GET /api/plans again.
                let frame = PlansChangedFrame::new(now_utc_ms());
                if !send_json(&mut ws_tx, &frame).await {
                    return;
                }
            }
            Some(snapshot) = attention_changed(&mut frames) => {
                let frame = AttentionChangedFrame::new(now_utc_ms(), (*snapshot).clone());
                if !send_json(&mut ws_tx, &frame).await {
                    return;
                }
            }
            Some(_) = hub.tasks.join_next(), if !hub.tasks.is_empty() => {}
            _ = tick.tick() => resync = true,
        }
        if resync && !hub.sync(false, &mut ws_tx).await {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        pin::Pin,
        task::{Context, Poll},
    };

    use flow_contracts::{
        AgentId, AgentToolName, EphemeralPayload, HarnessId, NewEvent, NodeId, PauseReason, RunId,
        StepId, TurnId, TurnStatus, WorkspacePaths, session_runtime::InvocationKind,
    };
    use serde_json::Value;
    use tempfile::TempDir;

    use super::*;
    use crate::db::WorkspaceDb;

    struct ChannelSink(mpsc::UnboundedSender<Message>);

    impl Sink<Message> for ChannelSink {
        type Error = std::io::Error;

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            self.0
                .send(item)
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    struct ChannelStream(mpsc::UnboundedReceiver<Message>);

    impl Stream for ChannelStream {
        type Item = Result<Message, std::io::Error>;

        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.0.poll_recv(cx).map(|opt| opt.map(Ok))
        }
    }

    /// How long a test waits for one frame, one stream's end or one attach before it fails.
    const WAIT: Duration = Duration::from_secs(10);

    /// `fut`'s output, or an error naming `what` once [`WAIT`] has passed: no wait is unbounded.
    async fn within<F: Future>(what: &str, fut: F) -> Result<F::Output, String> {
        tokio::time::timeout(WAIT, fut)
            .await
            .map_err(|_| format!("{what}: nothing came within {WAIT:?}"))
    }

    #[tokio::test]
    async fn session_stream_replays_follows_ephemeral_and_enforces_1013_cutoff()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = Arc::clone(ws_db.event_store());
        let sid = SessionId::new("ses_u1");

        let e1 = store
            .append(NewEvent::session(
                sid.clone(),
                None,
                SessionEvent::RoundStarted { round: 1 },
            ))
            .await?;
        let e2 = store
            .append(NewEvent::session(
                sid.clone(),
                None,
                SessionEvent::TurnStarted {
                    turn_id: TurnId::new("t1"),
                    step_id: StepId::new("s1"),
                    round: 1,
                },
            ))
            .await?;
        assert_eq!((e1.seq, e2.seq), (1, 2));

        let mut pre = EphemeralEvent::new(
            100,
            "inv_1",
            EphemeralPayload::TextDelta {
                text: "buffered ".to_owned(),
            },
        );
        pre.session_id = Some(sid.clone());
        store.publish_ephemeral(pre);

        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let sub = SingleStoreSub {
            mode: SingleStoreMode::Session(sid.clone()),
            since_seq: 1,
            tail: false,
            snap: None,
            initial_cutoff: 0,
            durable_rx: store.subscribe_lag_aware(),
            ephemeral_rx: store.subscribe_ephemeral_sequenced(),
            pool: ws_db.pool().clone(),
            superseded: CancellationToken::new(),
            event_store: Arc::clone(&store),
        };
        let driver = tokio::spawn(drive_single_store_stream(
            ChannelSink(out_tx),
            ChannelStream(in_rx),
            sub,
        ));

        let Some(Message::Text(first_txt)) =
            within("expected replayed text frame", out_rx.recv()).await?
        else {
            return Err("expected replayed text frame".into());
        };
        assert_eq!(
            serde_json::from_str::<StoredEvent>(first_txt.as_str())?.seq,
            2
        );
        // The replay is over: said once, before any live event.
        let Some(Message::Text(done_txt)) =
            within("expected the end of the replay", out_rx.recv()).await?
        else {
            return Err("expected the end of the replay".into());
        };
        let done: EphemeralEvent = serde_json::from_str(done_txt.as_str())?;
        assert_eq!(
            (
                done.seq,
                done.invocation_id.as_str(),
                done.session_id.as_ref()
            ),
            (0, "", Some(&sid))
        );
        assert_eq!(done.payload, EphemeralPayload::ReplayDone);
        assert_eq!(
            serde_json::from_str::<Value>(done_txt.as_str())?["payload"],
            serde_json::json!({"type": "replay_done"})
        );

        let mut hidden = EphemeralEvent::new(
            101,
            "inv_1",
            EphemeralPayload::TextDelta {
                text: "still_hidden ".to_owned(),
            },
        );
        hidden.session_id = Some(sid.clone());
        store.publish_ephemeral(hidden);
        store
            .append(NewEvent::session(
                sid.clone(),
                None,
                SessionEvent::TurnProgress {
                    turn_id: TurnId::new("t1"),
                    done: 1,
                    total: 2,
                },
            ))
            .await?;
        let Some(Message::Text(marker_txt)) =
            within("expected durable marker", out_rx.recv()).await?
        else {
            return Err("expected durable marker".into());
        };
        assert_eq!(
            serde_json::from_str::<StoredEvent>(marker_txt.as_str())?.seq,
            3
        );

        in_tx.send(Message::Text(r#"{"follow":"inv_1"}"#.into()))?;
        let Some(Message::Text(catchup_txt)) =
            within("expected catchup ephemeral frame", out_rx.recv()).await?
        else {
            return Err("expected catchup ephemeral frame".into());
        };
        let catchup: EphemeralEvent = serde_json::from_str(catchup_txt.as_str())?;
        assert_eq!(catchup.seq, 0);
        // The answer to a follow says it is the whole text so far; the live delta below does not.
        assert_eq!(
            catchup.payload,
            EphemeralPayload::TextSoFar {
                text: "buffered still_hidden ".to_owned()
            }
        );

        let mut live = EphemeralEvent::new(
            102,
            "inv_1",
            EphemeralPayload::TextDelta {
                text: "live!".to_owned(),
            },
        );
        live.session_id = Some(sid.clone());
        store.publish_ephemeral(live);
        let Some(Message::Text(live_txt)) =
            within("expected live ephemeral frame", out_rx.recv()).await?
        else {
            return Err("expected live ephemeral frame".into());
        };
        let live_ev: EphemeralEvent = serde_json::from_str(live_txt.as_str())?;
        assert_eq!(
            live_ev.payload,
            EphemeralPayload::TextDelta {
                text: "live!".to_owned()
            }
        );

        in_tx.send(Message::Text(r#"{"unfollow":"inv_1"}"#.into()))?;
        tokio::task::yield_now().await;
        let mut after_unfollow = EphemeralEvent::new(
            103,
            "inv_1",
            EphemeralPayload::TextDelta {
                text: "dropped".to_owned(),
            },
        );
        after_unfollow.session_id = Some(sid.clone());
        store.publish_ephemeral(after_unfollow);
        store
            .append(NewEvent::session(
                sid.clone(),
                None,
                SessionEvent::SessionPaused {
                    reason: PauseReason::User,
                },
            ))
            .await?;
        let Some(Message::Text(paused_txt)) =
            within("expected durable paused event", out_rx.recv()).await?
        else {
            return Err("expected durable paused event".into());
        };
        assert_eq!(
            serde_json::from_str::<Value>(paused_txt.as_str())?["seq"],
            4
        );

        drop(in_tx);
        within("the session stream to end", driver).await??;

        // A subscriber that tails replays nothing and hears at once that the replay is over.
        let (tail_tx, mut tail_rx) = mpsc::unbounded_channel();
        let (tail_in_tx, tail_in_rx) = mpsc::unbounded_channel::<Message>();
        let tail_sub = SingleStoreSub {
            mode: SingleStoreMode::Session(sid.clone()),
            since_seq: 0,
            tail: true,
            snap: None,
            initial_cutoff: 0,
            durable_rx: store.subscribe_lag_aware(),
            ephemeral_rx: store.subscribe_ephemeral_sequenced(),
            pool: ws_db.pool().clone(),
            superseded: CancellationToken::new(),
            event_store: Arc::clone(&store),
        };
        let tail_driver = tokio::spawn(drive_single_store_stream(
            ChannelSink(tail_tx),
            ChannelStream(tail_in_rx),
            tail_sub,
        ));
        let Some(Message::Text(tail_first)) =
            within("expected the end of the replay at once", tail_rx.recv()).await?
        else {
            return Err("expected the end of the replay at once".into());
        };
        assert_eq!(
            serde_json::from_str::<EphemeralEvent>(tail_first.as_str())?.payload,
            EphemeralPayload::ReplayDone
        );
        drop(tail_in_tx);
        within("the tailing stream to end", tail_driver).await??;

        let mut tx = ws_db.pool().begin().await?;
        for _ in 0..10_005 {
            sqlx::query(
                "INSERT INTO events (ts_utc_ms, session_id, kind, payload_json) \
                 VALUES (1, 'ses_u1', 'session.round_started', \
                 '{\"stream\":\"session\",\"event\":{\"type\":\"round_started\",\"round\":1}}')",
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;

        let (lag_tx, mut lag_rx) = mpsc::unbounded_channel();
        let (_lag_in_tx, lag_in_rx) = mpsc::unbounded_channel();
        let lag_sub = SingleStoreSub {
            mode: SingleStoreMode::Session(sid),
            since_seq: 1,
            tail: false,
            snap: None,
            initial_cutoff: 0,
            durable_rx: store.subscribe_lag_aware(),
            ephemeral_rx: store.subscribe_ephemeral_sequenced(),
            pool: ws_db.pool().clone(),
            superseded: CancellationToken::new(),
            event_store: Arc::clone(&store),
        };
        within(
            "the lagged replay to close",
            drive_single_store_stream(ChannelSink(lag_tx), ChannelStream(lag_in_rx), lag_sub),
        )
        .await?;
        let Some(Message::Close(Some(close_frame))) =
            within("expected 1013 close frame", lag_rx.recv()).await?
        else {
            return Err("expected 1013 close frame".into());
        };
        assert_eq!(close_frame.code, WS_CLOSE_CODE_LAGGED);
        Ok(())
    }

    #[tokio::test]
    async fn live_subscriber_lag_cutoff_closes_with_1013() -> Result<(), Box<dyn std::error::Error>>
    {
        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = Arc::clone(ws_db.event_store());
        let sid = SessionId::new("ses_live_lag");

        let durable_rx = store.subscribe_lag_aware();
        let template = StoredEvent {
            seq: 1,
            ts_utc_ms: 1,
            session_id: Some(sid.clone()),
            run_id: None,
            turn_id: None,
            card_id: None,
            node_id: None,
            invocation_id: None,
            top_session_id: None,
            session_path: None,
            payload: EventPayload::Session(SessionEvent::RoundStarted { round: 1 }),
        };
        for seq in 1..=10_005_u64 {
            store.announce(&StoredEvent {
                seq,
                ..template.clone()
            });
        }

        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (_in_tx, in_rx) = mpsc::unbounded_channel();
        let sub = SingleStoreSub {
            mode: SingleStoreMode::Session(sid),
            since_seq: 0,
            tail: false,
            snap: None,
            initial_cutoff: 0,
            durable_rx,
            ephemeral_rx: store.subscribe_ephemeral_sequenced(),
            pool: ws_db.pool().clone(),
            superseded: CancellationToken::new(),
            event_store: Arc::clone(&store),
        };
        within(
            "the lagged live stream to close",
            drive_single_store_stream(ChannelSink(out_tx), ChannelStream(in_rx), sub),
        )
        .await?;
        // The store holds nothing to replay: the end of the replay comes at once, then the lag.
        let Some(Message::Text(done)) =
            within("expected the end of the replay", out_rx.recv()).await?
        else {
            return Err("expected the end of the replay".into());
        };
        assert!(done.as_str().contains(r#""type":"replay_done""#), "{done}");
        let Some(Message::Close(Some(close_frame))) =
            within("expected live 1013 close frame", out_rx.recv()).await?
        else {
            return Err("expected live 1013 close frame".into());
        };
        assert_eq!(close_frame.code, WS_CLOSE_CODE_LAGGED);
        Ok(())
    }

    #[tokio::test]
    async fn invocation_stream_delivers_catchup_live_and_closes_1000_on_finish()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let store = Arc::clone(ws_db.event_store());
        let sid = SessionId::new("ses_inv");
        let rid = RunId::new("run_inv");

        store
            .append(
                NewEvent::session(
                    sid.clone(),
                    Some(rid.clone()),
                    SessionEvent::InvocationStarted {
                        invocation_id: "inv_solo".to_owned(),
                        kind: InvocationKind::Work,
                        run_id: rid.clone(),
                        node_id: NodeId::new("dev"),
                        agent_id: AgentId::new("agt_dev"),
                        turn_id: None,
                        card_id: None,
                        iteration: 1,
                        harness_id: HarnessId::new("Hermes"),
                        model: None,
                        expected_output: None,
                    },
                )
                .with_invocation("inv_solo"),
            )
            .await?;
        store.publish_ephemeral(EphemeralEvent::new(
            200,
            "inv_solo",
            EphemeralPayload::ReasoningDelta {
                text: "plan".to_owned(),
            },
        ));

        let durable_rx = store.subscribe_lag_aware();
        let (snap, initial_cutoff, ephemeral_rx) = store.follow_invocation_sequenced("inv_solo");
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (_in_tx, in_rx) = mpsc::unbounded_channel();

        let sub = SingleStoreSub {
            mode: SingleStoreMode::Invocation {
                id: "inv_solo".to_owned(),
                has_inv_row: false,
            },
            since_seq: 0,
            tail: false,
            snap: snap.map(Box::new),
            initial_cutoff,
            durable_rx,
            ephemeral_rx,
            pool: ws_db.pool().clone(),
            superseded: CancellationToken::new(),
            event_store: Arc::clone(&store),
        };
        let driver = tokio::spawn(drive_single_store_stream(
            ChannelSink(out_tx),
            ChannelStream(in_rx),
            sub,
        ));

        let Some(Message::Text(f1)) = within("missing InvocationStarted", out_rx.recv()).await?
        else {
            return Err("missing InvocationStarted".into());
        };
        assert_eq!(serde_json::from_str::<StoredEvent>(f1.as_str())?.seq, 1);

        let Some(Message::Text(f2)) = within("missing catch-up delta", out_rx.recv()).await? else {
            return Err("missing catch-up delta".into());
        };
        assert_eq!(serde_json::from_str::<EphemeralEvent>(f2.as_str())?.seq, 0);

        store.publish_ephemeral(EphemeralEvent::new(
            201,
            "inv_solo",
            EphemeralPayload::TextDelta {
                text: "output".to_owned(),
            },
        ));
        store
            .append(
                NewEvent::session(
                    sid.clone(),
                    Some(rid.clone()),
                    SessionEvent::ToolCalled {
                        invocation_id: "inv_solo".to_owned(),
                        call_id: "c1".to_owned(),
                        seq: 1,
                        tool: AgentToolName::AskAgent,
                        args_preview: "q".to_owned(),
                    },
                )
                .with_invocation("inv_solo"),
            )
            .await?;
        store
            .append(
                NewEvent::session(
                    sid,
                    Some(rid.clone()),
                    SessionEvent::InvocationFinished {
                        invocation_id: "inv_solo".to_owned(),
                        run_id: rid,
                        node_id: NodeId::new("dev"),
                        succeeded: true,
                        duration_ms: 50,
                        error_class: None,
                        output_summary: Some("ok".to_owned()),
                    },
                )
                .with_invocation("inv_solo"),
            )
            .await?;

        let Some(Message::Text(f3)) = within("missing live delta", out_rx.recv()).await? else {
            return Err("missing live delta".into());
        };
        assert_eq!(serde_json::from_str::<Value>(f3.as_str())?["seq"], 0);
        let Some(Message::Text(f4)) = within("missing ToolCalled", out_rx.recv()).await? else {
            return Err("missing ToolCalled".into());
        };
        assert_eq!(serde_json::from_str::<Value>(f4.as_str())?["seq"], 2);
        let Some(Message::Text(f5)) = within("missing InvocationFinished", out_rx.recv()).await?
        else {
            return Err("missing InvocationFinished".into());
        };
        assert_eq!(serde_json::from_str::<Value>(f5.as_str())?["seq"], 3);
        let Some(Message::Close(Some(close_frame))) =
            within("missing normal close frame", out_rx.recv()).await?
        else {
            return Err("missing normal close frame".into());
        };
        assert_eq!(close_frame.code, close_code::NORMAL);
        within("the invocation stream to end", driver).await??;
        Ok(())
    }

    #[test]
    fn global_predicate_keeps_only_session_status_turn_gate_and_limit_events() {
        let sid = SessionId::new("s");
        let keep = StoredEvent {
            seq: 1,
            ts_utc_ms: 1,
            session_id: Some(sid),
            run_id: None,
            turn_id: None,
            card_id: None,
            node_id: None,
            invocation_id: None,
            top_session_id: None,
            session_path: None,
            payload: EventPayload::Session(SessionEvent::TurnFinished {
                turn_id: TurnId::new("t1"),
                status: TurnStatus::Done,
            }),
        };
        let skip = StoredEvent {
            payload: EventPayload::Session(SessionEvent::CardDeleted {
                card_id: flow_contracts::CardId::new("c1"),
                code: "C-1".to_owned(),
            }),
            ..keep.clone()
        };
        assert!(is_global_stream_event(&keep));
        assert!(!is_global_stream_event(&skip));
        // A round's start reaches the global stream but changes nothing that waits.
        let round = StoredEvent {
            payload: EventPayload::Session(SessionEvent::RoundStarted { round: 2 }),
            ..keep.clone()
        };
        let pokes = |ev: &StoredEvent| has_session_kind(ev, ATTENTION_KINDS);
        assert_eq!(
            (pokes(&keep), pokes(&skip), pokes(&round)),
            (true, false, false)
        );
        assert!(is_global_stream_event(&round));
    }

    #[tokio::test]
    async fn global_stream_replays_discovers_new_workspaces_and_upgrades_superseded_stores()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let data_dir = tmp.path().join("data");
        let ws_a = tmp.path().join("ws_a");
        let ws_b = tmp.path().join("ws_b");
        std::fs::create_dir_all(&ws_a)?;
        std::fs::create_dir_all(&ws_b)?;

        let daemon_db = crate::db::DaemonDb::connect(&data_dir).await?;
        let workspaces = Arc::new(crate::workspace_stores::WorkspaceStores::new());

        let store_a = workspaces.open(&ws_a).await?;
        let sid_a = SessionId::new("ses_a");
        store_a
            .db()
            .event_store()
            .append(NewEvent::session(
                sid_a.clone(),
                None,
                SessionEvent::RoundStarted { round: 1 },
            ))
            .await?;
        store_a
            .db()
            .event_store()
            .append(NewEvent::session(
                sid_a.clone(),
                None,
                SessionEvent::CardDeleted {
                    card_id: flow_contracts::CardId::new("c1"),
                    code: "C-1".to_owned(),
                },
            ))
            .await?;
        drop(store_a);
        workspaces.evict(&ws_a).await;
        daemon_db
            .ensure_workspace_registered(&tokio::fs::canonicalize(&ws_a).await?)
            .await?;

        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (in_tx, in_rx) = mpsc::unbounded_channel();
        let driver = tokio::spawn(drive_global_stream(
            ChannelSink(out_tx),
            ChannelStream(in_rx),
            daemon_db.clone(),
            Arc::clone(&workspaces),
            WsCursorQuery {
                since_seq: 50,
                tail: false,
                attention: false,
            },
            (Arc::default(), tokio::sync::watch::channel(0).1),
        ));
        // The first pass attaches ws_a (read-only, found on disk) at its watermark 2 before the
        // test writes seq 3: written earlier, seq 3 sits below since_seq=50 and is rightly skipped.
        // Attached means the hub holds its Weak, taken once the watermark was read.
        within("the global stream to attach ws_a", async {
            while !workspaces
                .open_stores_snapshot()
                .await
                .iter()
                .any(|store| Arc::weak_count(store) > 0)
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;

        // Even with since_seq=50 (> ws_a's watermark=2), ws_a is not poisoned to cursor=50:
        // subsequent live events on ws_a (seq=3) and ws_b (seq=1) still stream cleanly, and
        // GlobalHub holds only Weak<WorkspaceStore> so writable stores keep strong_count == 2
        // (WorkspaceStores map + local handle).
        let writable_a = workspaces.open(&ws_a).await?;
        writable_a
            .db()
            .event_store()
            .append(NewEvent::session(
                sid_a.clone(),
                None,
                SessionEvent::SessionPaused {
                    reason: PauseReason::User,
                },
            ))
            .await?;
        let Some(Message::Text(upgraded_txt)) = within(
            "expected event after read-only -> writable store upgrade",
            out_rx.recv(),
        )
        .await?
        else {
            return Err("expected event after read-only -> writable store upgrade".into());
        };
        let upgraded_ev: StoredEvent = serde_json::from_str(upgraded_txt.as_str())?;
        assert_eq!((upgraded_ev.seq, upgraded_ev.session_id), (3, Some(sid_a)));

        let store_b = workspaces.open(&ws_b).await?;
        let sid_b = SessionId::new("ses_b");
        store_b
            .db()
            .event_store()
            .append(NewEvent::session(
                sid_b.clone(),
                None,
                SessionEvent::TurnStarted {
                    turn_id: TurnId::new("tb"),
                    step_id: StepId::new("sb"),
                    round: 1,
                },
            ))
            .await?;
        let Some(Message::Text(b_txt)) = within(
            "expected global event from newly opened ws_b",
            out_rx.recv(),
        )
        .await?
        else {
            return Err("expected global event from newly opened ws_b".into());
        };
        let b_ev: StoredEvent = serde_json::from_str(b_txt.as_str())?;
        assert_eq!((b_ev.seq, b_ev.session_id), (1, Some(sid_b)));
        assert_eq!(Arc::strong_count(&store_b), 2);

        drop(in_tx);
        within("the global stream to end", driver).await??;
        Ok(())
    }

    #[tokio::test]
    async fn a_tailing_global_stream_replays_what_an_upgraded_store_wrote_before_it_reattached()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws)?;
        let workspaces = Arc::new(crate::workspace_stores::WorkspaceStores::new());
        drop(workspaces.open(&ws).await?);
        workspaces.evict(&ws).await;
        let WorkspaceLookup::Open(read_only) = workspaces.lookup(&ws).await? else {
            return Err("expected a read-only store".into());
        };
        let (bus_tx, _bus_rx) = mpsc::channel(8);
        let mut hub = GlobalHub {
            db: crate::db::DaemonDb::connect(&tmp.path().join("data")).await?,
            workspaces: Arc::clone(&workspaces),
            attention: Arc::default(),
            since_seq: 0,
            tail: true,
            attached: HashMap::new(),
            tx: bus_tx,
            tasks: JoinSet::new(),
        };
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let mut sink = ChannelSink(out_tx);
        assert!(hub.sync(false, &mut sink).await);
        drop(read_only);

        // The first write upgrades the store; its event lands before the hub follows the new one.
        let writable = workspaces.open(&ws).await?;
        let written = writable
            .db()
            .event_store()
            .append(NewEvent::session(
                SessionId::new("ses_up"),
                None,
                SessionEvent::SessionPaused {
                    reason: PauseReason::User,
                },
            ))
            .await?;
        assert!(hub.sync(false, &mut sink).await);
        let Ok(Message::Text(txt)) = out_rx.try_recv() else {
            return Err("the event written across the upgrade was lost".into());
        };
        assert_eq!(
            serde_json::from_str::<StoredEvent>(txt.as_str())?.seq,
            written.seq
        );
        // Superseded store task exited; subsequent sync reaps completed JoinSet entries so
        // `hub.tasks.len()` stays bounded by active stores rather than growing per upgrade.
        tokio::task::yield_now().await;
        assert!(hub.sync(false, &mut sink).await);
        assert!(
            hub.tasks.len() <= 1,
            "expected finished store tasks to be reaped, got {}",
            hub.tasks.len()
        );
        Ok(())
    }

    #[tokio::test]
    async fn following_second_invocation_preserves_buffered_deltas_for_first()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws)?;
        let workspaces = Arc::new(crate::workspace_stores::WorkspaceStores::new());
        let store = workspaces.open(&ws).await?;
        let sid = SessionId::new("ses_multi_follow");
        let mut sub = SingleStoreSub::new(
            &store,
            SingleStoreMode::Session(sid.clone()),
            WsCursorQuery {
                since_seq: 0,
                tail: true,
                attention: false,
            },
        );
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let mut sink = ChannelSink(out_tx);
        let mut followed = HashMap::new();

        // Follow inv_a first.
        let follow_a = serde_json::to_string(&WsClientCommand::Follow("inv_a".to_owned()))?;
        assert!(apply_client_cmd(&mut sink, &mut sub, &mut followed, &follow_a).await);

        // Emit catchup text for inv_b AND a live delta for inv_a while following inv_b.
        let ev_store = store.db().event_store();
        ev_store.publish_ephemeral(EphemeralEvent {
            session_id: Some(sid.clone()),
            ..EphemeralEvent::new(
                now_utc_ms(),
                "inv_b".to_owned(),
                EphemeralPayload::TextDelta {
                    text: "B-initial".to_owned(),
                },
            )
        });
        ev_store.publish_ephemeral(EphemeralEvent {
            session_id: Some(sid.clone()),
            ..EphemeralEvent::new(
                now_utc_ms(),
                "inv_a".to_owned(),
                EphemeralPayload::TextDelta {
                    text: "A-during-follow".to_owned(),
                },
            )
        });

        let follow_b = serde_json::to_string(&WsClientCommand::Follow("inv_b".to_owned()))?;
        assert!(apply_client_cmd(&mut sink, &mut sub, &mut followed, &follow_b).await);

        // Simulate the concurrent race window where an `inv_b` delta was published AFTER
        // `drain_ephemeral` returned Empty and BEFORE `snapshot_invocation_sequenced` locked
        // `active_streams`: its broadcast sequence is <= `cutoff` while `inv_a` and post-cutoff
        // `inv_b` deltas have sequences > their cutoffs.
        let mut raced_rx = ev_store.subscribe_ephemeral_sequenced();
        ev_store.publish_ephemeral(EphemeralEvent {
            session_id: Some(sid.clone()),
            ..EphemeralEvent::new(
                now_utc_ms(),
                "inv_b".to_owned(),
                EphemeralPayload::TextDelta {
                    text: "B-raced".to_owned(),
                },
            )
        });
        ev_store.publish_ephemeral(EphemeralEvent {
            session_id: Some(sid.clone()),
            ..EphemeralEvent::new(
                now_utc_ms(),
                "inv_a".to_owned(),
                EphemeralPayload::TextDelta {
                    text: "A-after-follow".to_owned(),
                },
            )
        });
        let (raced_snap, raced_cutoff) = ev_store.snapshot_invocation_sequenced("inv_b");
        followed.insert("inv_b".to_owned(), raced_cutoff);
        for ev in raced_snap
            .into_iter()
            .flat_map(|s| s.catchup_events(now_utc_ms()))
        {
            assert!(send_json(&mut sink, &ev).await);
        }
        // Now emit a post-cutoff delta on inv_b and drain `raced_rx`:
        // `A-after-follow` and `B-post` must arrive, while `B-raced` (already in `raced_snap`)
        // must NOT be duplicated.
        ev_store.publish_ephemeral(EphemeralEvent {
            session_id: Some(sid),
            ..EphemeralEvent::new(
                now_utc_ms(),
                "inv_b".to_owned(),
                EphemeralPayload::TextDelta {
                    text: "B-post".to_owned(),
                },
            )
        });
        assert!(
            drain_ephemeral(&mut sink, &mut raced_rx, |seq, e| {
                sub.mode.matches_ephemeral(seq, e, &followed)
            })
            .await
        );

        let mut received = Vec::new();
        while let Ok(Message::Text(txt)) = out_rx.try_recv() {
            let ev: EphemeralEvent = serde_json::from_str(txt.as_str())?;
            received.push((ev.invocation_id, ev.payload));
        }
        assert!(received.iter().any(|(id, p)| id == "inv_a"
            && matches!(p, EphemeralPayload::TextDelta { text } if text == "A-during-follow")));
        assert!(received.iter().any(|(id, p)| id == "inv_b"
            && matches!(p, EphemeralPayload::TextSoFar { text } if text == "B-initial")));
        assert!(received.iter().any(|(id, p)| id == "inv_b"
            && matches!(p, EphemeralPayload::TextSoFar { text } if text == "B-initialB-raced")));
        assert!(received.iter().any(|(id, p)| id == "inv_a"
            && matches!(p, EphemeralPayload::TextDelta { text } if text == "A-after-follow")));
        assert!(received.iter().any(|(id, p)| id == "inv_b"
            && matches!(p, EphemeralPayload::TextDelta { text } if text == "B-post")));
        assert!(
            !received.iter().any(|(id, p)| id == "inv_b"
                && matches!(p, EphemeralPayload::TextDelta { text } if text == "B-raced")),
            "raced inv_b delta already included in TextSoFar must not be duplicated"
        );
        Ok(())
    }
}

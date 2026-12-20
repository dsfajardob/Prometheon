//! `GET /api/sessions/{id}/ws?since_seq=N`: the session's stored events after `since_seq`, then
//! the live ones, read from the workspace store that holds the session. The socket only reads.

use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    extract::{Path as AxumPath, Query, State, WebSocketUpgrade},
    response::Response,
    routing::get,
};
use flow_contracts::{EventFilter, EventStore, SessionId, StoredEvent};
use sqlx::SqlitePool;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::{
    error::Spec002ApiError,
    routes::{AppState, EventScope, RunEventsQuery, stream_stored_events},
    run_manager::RunSubscription,
};

/// How often an open socket checks that the store it reads is still the open one.
const STORE_CHECK_INTERVAL: Duration = Duration::from_secs(1);

pub fn session_ws_router() -> Router<AppState> {
    Router::new().route("/sessions/{id}/ws", get(ws_session_events))
}

async fn ws_session_events(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<RunEventsQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let store = state
        .workspaces
        .search(&state.db, false, |_, store| {
            let session_id = session_id.clone();
            async move {
                let found = store.db().get_session(&session_id, None).await?;
                Ok(found.map(|_| store))
            }
        })
        .await?
        .into_write_result(format!("Session '{session_id}' not found"))?;

    // Subscribe before the upgrade so nothing committed after the replay watermark is missed.
    let event_store = Arc::clone(store.db().event_store());
    let subscription = RunSubscription {
        broadcast_rx: event_store.subscribe(),
        event_store,
        done_rx: Some(watch_store_closed(
            store.db().pool().clone(),
            store.superseded(),
        )),
    };
    let scope = EventScope {
        label: format!("session {session_id}"),
        filter: EventFilter {
            session_id: Some(session_id),
            run_id: None,
        },
        is_terminal: never_terminal,
    };
    Ok(ws.on_upgrade(move |socket| {
        stream_stored_events(socket, scope, query.since_seq, subscription)
    }))
}

/// A session can resume after it finishes, so its socket stays open until the client leaves.
fn never_terminal(_: &StoredEvent) -> bool {
    false
}

/// Turns true once the daemon replaced the store (`superseded`: a read-only one upgraded for a
/// write, or evicted) or `pool` is closed, so the socket ends and the client reconnects to the
/// store now open. A replaced store's pool stays open for its other readers, so the socket
/// cannot wait for that alone.
fn watch_store_closed(pool: SqlitePool, superseded: CancellationToken) -> watch::Receiver<bool> {
    let (done_tx, done_rx) = watch::channel(false);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(STORE_CHECK_INTERVAL);
        loop {
            tokio::select! {
                () = done_tx.closed() => return,
                () = superseded.cancelled() => {
                    let _ = done_tx.send(true);
                    return;
                },
                _ = tick.tick() => if pool.is_closed() {
                    let _ = done_tx.send(true);
                    return;
                },
            }
        }
    });
    done_rx
}

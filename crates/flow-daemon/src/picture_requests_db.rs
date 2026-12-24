#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Picture requests in the workspace store (`picture_requests`, HC8): "the person makes this
//! picture". A request is asked once for its step (the card, or the turn without one), node and
//! name, with its open try; it is fulfilled once. Each write commits its row and its one event
//! together, and the event is broadcast only after the commit.

use flow_contracts::{
    AgentId, AssetFolder, AssetHandle, AssetSource, CardId, NewEvent, NodeId,
    PICTURE_REQUEST_ID_PREFIX, PictureHandedInBy, PictureRequest, PictureRequestId,
    PictureRequestState, PictureSize, RunId, SessionEvent, SessionId, TurnId,
    generate_prefixed_ulid, now_utc_ms,
};
use flow_engine::session_engine::lifecycle::is_ended;
use sqlx::{Row, sqlite::SqliteRow};

use crate::{
    WorkspaceDb,
    asset_tries_db::NewAssetTry,
    error::DaemonError,
    event_store::{WorkspaceEventStore, scoped_ev},
    sessions_db::session_status_from_str,
};

/// The most requests [`WorkspaceDb::list_pending_picture_requests`] gives.
pub const PENDING_PICTURE_REQUESTS_LISTED_MAX: usize = 200;

const SELECT_REQUEST: &str = "SELECT request_json, fulfilment_json FROM picture_requests";
const OLDEST_FIRST: &str = "ORDER BY asked_at_utc_ms ASC, rowid ASC";
const PENDING: &str = "pending";
const FULFILLED: &str = "fulfilled";

/// A request about to be recorded: who asks, for which picture and where it will be put. The
/// store gives it its id, its open try and the time it was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPictureRequest {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub card_id: Option<CardId>,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub invocation_id: String,
    pub agent_id: AgentId,
    pub name: String,
    pub prompt: String,
    pub size: Option<PictureSize>,
    pub references: Vec<AssetHandle>,
    pub watch_folder: Option<AssetFolder>,
    pub target_stem: String,
}

/// The whole request is kept as JSON; the columns are its keys. The state of a fulfilled one is
/// `fulfilment_json`.
fn row_to_request(row: &SqliteRow) -> Result<PictureRequest, DaemonError> {
    let mut request: PictureRequest = serde_json::from_str(&row.try_get::<String, _>(0)?)?;
    if let Some(raw) = row.try_get::<Option<String>, _>(1)? {
        request.state = serde_json::from_str(&raw)?;
    }
    Ok(request)
}

const fn state_text(state: &PictureRequestState) -> &'static str {
    match state {
        PictureRequestState::Pending => PENDING,
        PictureRequestState::Fulfilled { .. } => FULFILLED,
    }
}

impl WorkspaceDb {
    /// Records that the person is asked for the picture `new.name`, with its open try (way
    /// "by hand") and one `PictureRequested` event. A request already known for the same
    /// session, step, node and name is not stored again: it is the answer, in its state.
    pub async fn record_picture_request(
        &self,
        new: NewPictureRequest,
    ) -> Result<PictureRequest, DaemonError> {
        let scope_key = new
            .card_id
            .as_ref()
            .map_or_else(|| new.turn_id.as_str(), CardId::as_str)
            .to_owned();
        let log = self.event_store();
        let _writer = log.lock_writes().await;
        let known = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{SELECT_REQUEST} WHERE session_id = ?1 AND scope_key = ?2 AND node_id = ?3 AND name = ?4"
        )))
        .bind(new.session_id.as_str())
        .bind(&scope_key)
        .bind(new.node_id.as_str())
        .bind(&new.name)
        .fetch_optional(self.pool())
        .await?;
        if let Some(row) = known {
            return row_to_request(&row);
        }
        let id = PictureRequestId::new(generate_prefixed_ulid(PICTURE_REQUEST_ID_PREFIX));
        let opened = self
            .open_asset_try(NewAssetTry {
                session_id: Some(new.session_id.clone()),
                turn_id: Some(new.turn_id.clone()),
                card_id: new.card_id.clone(),
                run_id: new.run_id.clone(),
                node_id: new.node_id.clone(),
                invocation_id: new.invocation_id.clone(),
                agent_id: new.agent_id.clone(),
                name: new.name.clone(),
                source: AssetSource::ByHand {
                    request_id: id.clone(),
                },
            })
            .await?;
        let request = PictureRequest {
            id,
            session_id: new.session_id,
            turn_id: new.turn_id,
            card_id: new.card_id,
            run_id: new.run_id,
            node_id: new.node_id,
            invocation_id: new.invocation_id,
            agent_id: new.agent_id,
            try_id: opened.id,
            name: new.name,
            prompt: new.prompt,
            size: new.size,
            references: new.references,
            watch_folder: new.watch_folder,
            target_stem: new.target_stem,
            asked_at_utc_ms: opened.started_at_utc_ms,
            state: PictureRequestState::Pending,
        };
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "INSERT INTO picture_requests (id, session_id, turn_id, card_id, run_id, node_id,
                invocation_id, agent_id, try_id, name, scope_key, request_json,
                asked_at_utc_ms, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )
        .bind(request.id.as_str())
        .bind(request.session_id.as_str())
        .bind(request.turn_id.as_str())
        .bind(request.card_id.as_ref().map(CardId::as_str))
        .bind(request.run_id.as_str())
        .bind(request.node_id.as_str())
        .bind(&request.invocation_id)
        .bind(request.agent_id.as_str())
        .bind(request.try_id.as_str())
        .bind(&request.name)
        .bind(&scope_key)
        .bind(serde_json::to_string(&request)?)
        .bind(request.asked_at_utc_ms)
        .bind(state_text(&request.state))
        .execute(&mut *tx)
        .await?;
        let event = SessionEvent::PictureRequested {
            request: Box::new(request.clone()),
        };
        let stored = WorkspaceEventStore::insert(&mut tx, picture_event(&request, event)).await?;
        tx.commit().await?;
        log.announce(&stored);
        Ok(request)
    }

    /// Hands the picture in: the request is fulfilled with the file, who handed it in and the
    /// name it came with, and one `PictureFulfilled` event is written, in one transaction. An
    /// unknown id is `NotFound`; a request already fulfilled is refused with `Conflict`.
    pub async fn fulfil_picture_request(
        &self,
        id: &PictureRequestId,
        file: AssetHandle,
        by: PictureHandedInBy,
        original_name: String,
    ) -> Result<PictureRequest, DaemonError> {
        let state = PictureRequestState::Fulfilled {
            file,
            by,
            original_name,
            at_utc_ms: now_utc_ms(),
        };
        let log = self.event_store();
        let _writer = log.lock_writes().await;
        let mut tx = self.pool().begin().await?;
        let updated: Option<String> = sqlx::query_scalar(
            "UPDATE picture_requests SET state = ?1, fulfilment_json = ?2
             WHERE id = ?3 AND state = ?4 RETURNING request_json",
        )
        .bind(state_text(&state))
        .bind(serde_json::to_string(&state)?)
        .bind(id.as_str())
        .bind(PENDING)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(raw) = updated else {
            let known: Option<String> =
                sqlx::query_scalar("SELECT name FROM picture_requests WHERE id = ?1")
                    .bind(id.as_str())
                    .fetch_optional(&mut *tx)
                    .await?;
            return Err(match known {
                Some(name) => DaemonError::Conflict {
                    message: format!("The picture '{name}' was already handed in."),
                    current_version: 1,
                },
                None => DaemonError::NotFound(format!("picture request '{id}'")),
            });
        };
        let mut request: PictureRequest = serde_json::from_str(&raw)?;
        request.state = state;
        let event = SessionEvent::PictureFulfilled {
            request: Box::new(request.clone()),
        };
        let stored = WorkspaceEventStore::insert(&mut tx, picture_event(&request, event)).await?;
        tx.commit().await?;
        log.announce(&stored);
        Ok(request)
    }

    /// One request in its state; `None` for an unknown id.
    pub async fn get_picture_request(
        &self,
        id: &PictureRequestId,
    ) -> Result<Option<PictureRequest>, DaemonError> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "{SELECT_REQUEST} WHERE id = ?1"
        )))
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?
        .as_ref()
        .map(row_to_request)
        .transpose()
    }

    /// Every request of the session, pending and fulfilled, oldest first.
    pub async fn list_session_picture_requests(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<PictureRequest>, DaemonError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{SELECT_REQUEST} WHERE session_id = ?1 {OLDEST_FIRST}"
        )))
        .bind(session_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_request).collect()
    }

    /// The requests still waiting for a picture, of one session or of every session of the
    /// workspace: oldest first, at most [`PENDING_PICTURE_REQUESTS_LISTED_MAX`], none of a
    /// session that has ended.
    pub async fn list_pending_picture_requests(
        &self,
        session_id: Option<&SessionId>,
    ) -> Result<Vec<PictureRequest>, DaemonError> {
        let rows = sqlx::query(
            "SELECT p.request_json, p.fulfilment_json, s.status FROM picture_requests p
             JOIN sessions s ON s.id = p.session_id
             WHERE p.state = ?1 AND (?2 IS NULL OR p.session_id = ?2)
             ORDER BY p.asked_at_utc_ms ASC, p.rowid ASC",
        )
        .bind(PENDING)
        .bind(session_id.map(SessionId::as_str))
        .fetch_all(self.pool())
        .await?;
        let mut pending = Vec::new();
        for row in &rows {
            if pending.len() == PENDING_PICTURE_REQUESTS_LISTED_MAX {
                break;
            }
            if !is_ended(session_status_from_str(&row.try_get::<String, _>(2)?)?) {
                pending.push(row_to_request(row)?);
            }
        }
        Ok(pending)
    }

    /// The requests of this run and node still waiting for a picture, oldest first.
    pub async fn pending_of_run(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
    ) -> Result<Vec<PictureRequest>, DaemonError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{SELECT_REQUEST} WHERE run_id = ?1 AND node_id = ?2 AND state = ?3 {OLDEST_FIRST}"
        )))
        .bind(run_id.as_str())
        .bind(node_id.as_str())
        .bind(PENDING)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_request).collect()
    }
}

/// The event of `request`, scoped to its session, run, turn, card, node and invocation.
fn picture_event(request: &PictureRequest, event: SessionEvent) -> NewEvent {
    let scope = (
        Some(&request.run_id),
        Some(&request.turn_id),
        request.card_id.as_ref(),
    );
    scoped_ev(&request.session_id, scope, event)
        .with_node(request.node_id.clone())
        .with_invocation(request.invocation_id.clone())
}

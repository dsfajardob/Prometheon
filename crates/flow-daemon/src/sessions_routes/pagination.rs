//! Cursor pagination for sessions, runs, and session events.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
};
use flow_contracts::{EventStore, ProjectId, Session, SessionId};
use serde::Deserialize;

use crate::{
    error::{DaemonError, Spec002ApiError},
    projects_db::WorkspaceListEntry,
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

use super::unprocessable_field;

#[derive(Debug, Deserialize)]
pub(super) struct ListSessionsQuery {
    pub(super) project_id: Option<String>,
    /// With `cursor` or `limit` the answer is one page (`PagedResponse<Session>`); with
    /// neither, every session as before (SEARCH-03).
    pub(super) cursor: Option<String>,
    pub(super) limit: Option<u32>,
    /// `true` lists only top sessions (no session inside another); omitted lists all.
    pub(super) top: Option<bool>,
    /// `true` lists archived sessions too; they are left out by default.
    #[serde(default)]
    pub(super) include_archived: bool,
}

/// One page of a list across the workspaces: `project_id` holds it to one, `cursor` is the
/// `next_cursor` of the page before.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PageQuery {
    project_id: Option<ProjectId>,
    session_id: Option<SessionId>,
    run_id: Option<flow_contracts::RunId>,
    pub(super) cursor: Option<String>,
    pub(super) limit: Option<u32>,
}

impl PageQuery {
    pub(super) fn limit(&self) -> u32 {
        let page = flow_contracts::PageParams {
            cursor: None,
            limit: self.limit,
        };
        page.effective_limit()
    }
}

/// The keyset of a `<ms>:<id>` cursor of a page of sessions or runs.
fn keyset(cursor: Option<&str>) -> Result<Option<(i64, String)>, Spec002ApiError> {
    let Some(raw) = cursor else { return Ok(None) };
    let parsed = raw
        .split_once(':')
        .and_then(|(ms, id)| Some((ms.parse().ok()?, id.to_owned())));
    parsed
        .filter(|(_, id)| !id.is_empty())
        .map(Some)
        .ok_or_else(|| {
            unprocessable_field(
                "cursor",
                "invalid",
                "The cursor is not one a page answered.",
            )
        })
}

/// The months of a page in order (UTC): where each starts and how many items it holds.
fn page_months(times: impl Iterator<Item = i64>) -> Vec<flow_contracts::PageMonth> {
    let mut out: Vec<flow_contracts::PageMonth> = Vec::new();
    for (i, ms) in times.enumerate() {
        let (y, m, _) = flow_engine::activity_calendar::civil_from_days(ms.div_euclid(86_400_000));
        let month = format!("{y:04}-{m:02}");
        match out.last_mut() {
            Some(last) if last.month == month => last.count += 1,
            Some(_) | None => out.push(flow_contracts::PageMonth {
                month,
                first_index: u32::try_from(i).unwrap_or(u32::MAX),
                count: 1,
            }),
        }
    }
    out
}

/// A page of `items` read one past `limit`: the first `limit`, the cursor after the last one
/// when there were more, and their months.
fn finish_page<T>(
    mut items: Vec<T>,
    limit: u32,
    cursor: impl Fn(&T) -> String,
    time: impl Fn(&T) -> i64,
) -> flow_contracts::PagedResponse<T> {
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let more = items.len() > limit;
    items.truncate(limit);
    let next_cursor = items.last().filter(|_| more).map(cursor);
    let months = Some(page_months(items.iter().map(time)));
    flow_contracts::PagedResponse {
        items,
        next_cursor,
        months,
    }
}

/// The workspaces a page reads: the one of `project_id`, or every known one with a store.
async fn page_stores(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<Vec<(WorkspaceListEntry, Arc<WorkspaceStore>)>, Spec002ApiError> {
    let mut out = Vec::new();
    for entry in state.db.list_workspaces().await? {
        if project_id.is_some_and(|p| *p != entry.id) {
            continue;
        }
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            out.push((entry, store));
        }
    }
    Ok(out)
}

/// One page of sessions, newest change first, across the workspaces.
pub(super) async fn sessions_page(
    state: &AppState,
    project_id: Option<&ProjectId>,
    cursor: Option<&str>,
    limit: u32,
    top_only: bool,
    include_archived: bool,
) -> Result<flow_contracts::PagedResponse<Session>, Spec002ApiError> {
    let after = keyset(cursor)?;
    let mut sessions = Vec::new();
    for (entry, store) in page_stores(state, project_id).await? {
        let named = Some((&entry.id, entry.name.as_str()));
        let read = store
            .db()
            .list_sessions_page(named, after.clone(), limit + 1, top_only, include_archived)
            .await?;
        sessions.extend(
            (read.into_iter())
                .map(crate::card_git::present_card_git)
                .map(super::failures::present_failures),
        );
    }
    sessions.sort_by(|a, b| {
        b.updated_at_utc_ms
            .cmp(&a.updated_at_utc_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    let cursor = |s: &Session| format!("{}:{}", s.updated_at_utc_ms, s.id);
    Ok(finish_page(sessions, limit, cursor, |s| {
        s.updated_at_utc_ms
    }))
}

/// `GET /api/runs`: one page of runs, the newest start first, across the workspaces.
pub(super) async fn list_runs_page(
    State(state): State<AppState>,
    Query(q): Query<PageQuery>,
) -> Result<Json<flow_contracts::PagedResponse<flow_contracts::RunSummary>>, Spec002ApiError> {
    let (after, limit) = (keyset(q.cursor.as_deref())?, q.limit());
    let mut runs = Vec::new();
    for (_, store) in page_stores(&state, q.project_id.as_ref()).await? {
        runs.extend(store.db().list_runs_page(after.clone(), limit + 1).await?);
    }
    runs.sort_by(|a, b| {
        b.started_at_ms
            .cmp(&a.started_at_ms)
            .then_with(|| a.run_id.cmp(&b.run_id))
    });
    let started =
        |r: &flow_contracts::RunSummary| i64::try_from(r.started_at_ms).unwrap_or(i64::MAX);
    let cursor = |r: &flow_contracts::RunSummary| format!("{}:{}", r.started_at_ms, r.run_id);
    Ok(Json(finish_page(runs, limit, cursor, started)))
}

/// `GET /api/events?project_id=`: one page of a workspace's stored events, oldest first,
/// `cursor` the last `seq` read (optionally those of one session or run).
pub(super) async fn list_events_page(
    State(state): State<AppState>,
    Query(q): Query<PageQuery>,
) -> Result<Json<flow_contracts::PagedResponse<flow_contracts::StoredEvent>>, Spec002ApiError> {
    let Some(project_id) = q.project_id.as_ref() else {
        return Err(unprocessable_field(
            "project_id",
            "required",
            "Events are read one project at a time.",
        ));
    };
    let since = match q.cursor.as_deref() {
        None => 0,
        Some(raw) => raw.parse::<u64>().map_err(|_| {
            unprocessable_field(
                "cursor",
                "invalid",
                "The cursor is not one a page answered.",
            )
        })?,
    };
    let filter = flow_contracts::EventFilter {
        session_id: q.session_id.clone(),
        run_id: q.run_id.clone(),
    };
    let mut events = Vec::new();
    for (_, store) in page_stores(&state, Some(project_id)).await? {
        let log = store.db().event_store();
        events = log
            .replay(&filter, since, q.limit() + 1)
            .await
            .map_err(DaemonError::from)?;
    }
    let cursor = |e: &flow_contracts::StoredEvent| e.seq.to_string();
    Ok(Json(finish_page(events, q.limit(), cursor, |e| {
        e.ts_utc_ms
    })))
}

#[derive(Debug, Deserialize)]
pub(super) struct RoutesQuery {
    pub(super) folder: Option<String>,
}

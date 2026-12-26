#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET /api/invocations/{id}/inside` and `GET /api/sub-runs/{id}`: the inside of one run (its
//! sub-agents and kept processes) and one sub-agent in full, read from the workspace stores the
//! daemon knows. Both only read: a store is opened as `lookup` opens it (read-only, no folder
//! lock, no schema upgrade), nothing is written, nothing is started, and the texts are served as
//! the store holds them.
//!
//! What `/inside` answers:
//! - An ended run is read from its `invocations` row: `sub_agent_count` NULL is a run from before
//!   tracing (`recorded: false`, empty lists) unless rows of its inside exist. The count, the
//!   standing toward the sub-agents' tokens, the switch and `processes_more` are the stored
//!   columns; `usage.reported` and `usage.tokens` are the reconciler's sum over the stored
//!   records, a part beside the run's own figure that nothing here adds to it.
//! - A run still going has no `invocations` row until it ends, and this route reads no memory:
//!   it answers what the store holds of it so far, `recorded: true` with the sub-agents and
//!   processes as last written (a sub-agent may still read `starting` or `working`), `usage`
//!   standing `not_reported` (the run's own standing is written at its end), no switch
//!   (`started_while_off: false`) and `processes_more: 0`. Its harness is that of its stored
//!   `session.invocation_started` event; a flow run outside a session has none and reads
//!   `cli_reports_sub_agents: false`. With nothing of it stored yet (no start event, no row) it
//!   answers 404 like an unknown id. A run the daemon stopped in mid-run reads the same way. The
//!   live picture is in the `inside.changed` frames and the sub-agent events, not here.
//! - A store of a schema older than the inside tables (left closed by `lookup` as outdated) is
//!   read through a read-only connection of its own that runs no migration: a run in it answers
//!   `recorded: false` with empty lists.
//!
//! Bounds. `/inside` holds at most the 200 sub-agents one invocation keeps
//! (`SUB_RUNS_MAX_PER_INVOCATION`; the others are counted in `usage.sub_agents`), each a record
//! of one-line fields without prompt, result, tool calls or transcript, and the processes the
//! watch kept (at most its `max_per_run`; the others are `processes_more`). `/sub-runs/{id}`
//! holds one record with its prompt, result and transcript, each cut at 64 KB with the whole
//! text behind its blob, and at most 256 tool calls.

use std::path::Path;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::get,
};
use flow_contracts::{
    HarnessId, InvocationInsideResponse, InvocationSubAgentUsage, SubRunDetailResponse, SubRunId,
    SubRunRecord,
};
use flow_engine::{reconcile_sub_agent_usage, started_while_off};
use sqlx::{Connection, Row, SqliteConnection, SqliteExecutor, sqlite::SqliteConnectOptions};

use crate::inside_db::InvocationInsideColumns;
use crate::{WorkspaceDb, error::DaemonError, routes::AppState, workspace_stores::WorkspaceLookup};

pub fn inside_router() -> Router<AppState> {
    Router::new()
        .route("/invocations/{id}/inside", get(get_invocation_inside))
        .route("/sub-runs/{id}", get(get_sub_run))
}

/// Whether the registry's class of `harness` says it reports its sub-agents.
fn reports(state: &AppState, harness: Option<&HarnessId>) -> bool {
    harness
        .and_then(|id| state.harness_registry.get(id))
        .is_some_and(|backend| backend.reports_sub_agents())
}

/// The invocation's row: `None` when there is none, else the harness its agent snapshot names.
/// Read with `SELECT *`, so a store of an older schema, without the snapshot column of a later
/// step, is read too.
async fn invocation_harness<'e>(
    db: impl SqliteExecutor<'e>,
    id: &str,
) -> Result<Option<Option<HarnessId>>, sqlx::Error> {
    let Some(row) = sqlx::query("SELECT * FROM invocations WHERE id = ?1")
        .bind(id)
        .fetch_optional(db)
        .await?
    else {
        return Ok(None);
    };
    let field = |column: &str, key: &str| {
        let raw = row.try_get::<Option<String>, _>(column).ok().flatten()?;
        let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
        value.get(key)?.as_str().map(str::to_owned)
    };
    let harness = field("agent_definition_snapshot_json", "harness_id")
        .or_else(|| field("agent_snapshot_json", "provider"))
        .filter(|h| !h.is_empty());
    Ok(Some(harness.map(HarnessId::new)))
}

/// What an ended invocation's sub-agents used, from what its end stored: the reconciler sums
/// what the records report; the standing stays the stored one (never worked out again: the
/// definition file may have changed) and nothing is added to the run. `None`: none seen.
pub(crate) fn stored_sub_agent_usage(
    columns: &InvocationInsideColumns,
    sub_runs: &[SubRunRecord],
) -> Option<InvocationSubAgentUsage> {
    let kept = u32::try_from(sub_runs.len()).unwrap_or(u32::MAX);
    let seen = columns.sub_agent_count.unwrap_or(0).max(kept);
    (seen > 0).then(|| {
        let standing = columns.accounting.unwrap_or_default();
        let mut usage = reconcile_sub_agent_usage(standing, sub_runs, seen - kept, "").usage;
        usage.accounting = standing;
        usage
    })
}

/// The inside of `id` in one current store; `None` when the store knows nothing of it.
async fn read_inside(
    state: &AppState,
    db: &WorkspaceDb,
    id: &str,
) -> Result<Option<InvocationInsideResponse>, DaemonError> {
    let row = invocation_harness(db.pool(), id).await?;
    let ended = row.is_some();
    let columns = db.invocation_inside_columns(id).await?.unwrap_or_default();
    let sub_runs = db.list_sub_runs(id).await?;
    let processes = db.list_run_processes(id).await?;
    let consult_invocation_ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM invocations WHERE parent_invocation_id = ?1
         ORDER BY started_at_utc_ms, id",
    )
    .bind(id)
    .fetch_all(db.pool())
    .await?;
    let harness = match row {
        Some(harness) => harness,
        None => {
            let started: Option<Option<String>> = sqlx::query_scalar(
                "SELECT json_extract(payload_json, '$.event.harness_id') FROM events
                 WHERE invocation_id = ?1 AND kind = 'session.invocation_started'
                 ORDER BY seq DESC LIMIT 1",
            )
            .bind(id)
            .fetch_optional(db.pool())
            .await?;
            let nothing = sub_runs.is_empty() && processes.is_empty();
            if started.is_none() && nothing && consult_invocation_ids.is_empty() {
                return Ok(None);
            }
            started.flatten().map(HarnessId::new)
        }
    };
    // Rows of the inside also count when the count is missing (a stop between the two writes).
    let recorded = !ended
        || columns.sub_agent_count.is_some()
        || !sub_runs.is_empty()
        || !processes.is_empty();
    let usage = stored_sub_agent_usage(&columns, &sub_runs);
    Ok(Some(InvocationInsideResponse {
        invocation_id: id.to_owned(),
        recorded,
        cli_reports_sub_agents: reports(state, harness.as_ref()),
        started_while_off: started_while_off(columns.sub_agents_setting, &sub_runs),
        sub_runs,
        usage,
        consult_invocation_ids,
        processes,
        processes_more: columns.processes_more.unwrap_or(0),
    }))
}

/// The inside of `id` in a store of an older schema: not recorded. `None` when the store has no
/// such row or cannot be read.
async fn read_older_inside(
    state: &AppState,
    store_db: &Path,
    id: &str,
) -> Option<InvocationInsideResponse> {
    let options = SqliteConnectOptions::new()
        .filename(store_db)
        .read_only(true);
    let mut conn = SqliteConnection::connect_with(&options).await.ok()?;
    let row = invocation_harness(&mut conn, id).await;
    let _ = conn.close().await;
    let harness = row.ok()??;
    Some(InvocationInsideResponse {
        invocation_id: id.to_owned(),
        recorded: false,
        cli_reports_sub_agents: reports(state, harness.as_ref()),
        started_while_off: false,
        sub_runs: Vec::new(),
        usage: None,
        consult_invocation_ids: Vec::new(),
        processes: Vec::new(),
        processes_more: 0,
    })
}

async fn get_invocation_inside(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<InvocationInsideResponse>, DaemonError> {
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    for entry in workspaces {
        let found = match state.workspaces.lookup(&entry.root_path).await? {
            WorkspaceLookup::Open(store) => read_inside(&state, store.db(), &id).await?,
            WorkspaceLookup::Outdated(paths) => {
                read_older_inside(&state, &paths.store_db, &id).await
            }
            WorkspaceLookup::Unavailable(_) | WorkspaceLookup::Uninitialized(_) => None,
        };
        if let Some(inside) = found {
            return Ok(Json(inside));
        }
    }
    Err(DaemonError::NotFound(format!(
        "invocation '{id}' not found"
    )))
}

async fn get_sub_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SubRunDetailResponse>, DaemonError> {
    let sub_run_id = SubRunId::new(id);
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    for entry in workspaces {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await?
            && let Some(detail) = store.db().get_sub_run(&sub_run_id).await?
        {
            return Ok(Json(detail));
        }
    }
    Err(DaemonError::NotFound(format!(
        "sub-run '{}' not found",
        sub_run_id.as_str()
    )))
}

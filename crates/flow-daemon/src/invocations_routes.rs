#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET /api/invocations/{id}` and `GET /api/runs/{id}/invocations`: the invocation records of
//! every known workspace store, read-only.

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::get,
};
use flow_contracts::RunId;

use crate::{error::DaemonError, routes::AppState, workspace_stores::WorkspaceLookup};

pub fn invocations_router() -> Router<AppState> {
    Router::new()
        .route("/runs/{id}/invocations", get(list_run_invocations))
        .route("/invocations/{id}", get(get_invocation))
}

/// Which invocations [`read_invocations`] returns.
#[derive(Clone, Copy)]
enum InvocationScope {
    One,
    Run,
}

fn parse_json<T: serde::de::DeserializeOwned + Default>(raw: Option<String>) -> T {
    raw.and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default()
}

/// Invocation records of one workspace store, each with its tokens per model.
async fn read_invocations(
    db: &crate::WorkspaceDb,
    scope: InvocationScope,
    key: &str,
) -> Result<Vec<flow_contracts::InvocationRecord>, DaemonError> {
    use sqlx::Row;
    let by_run = match scope {
        InvocationScope::One => 0_i64,
        InvocationScope::Run => 1,
    };
    let sql =
        "SELECT id, run_id, node_id, agent_id, iteration, is_demo, succeeded, started_at_utc_ms,
            duration_ms, input_tokens, output_tokens, cost_usd, incomplete_metrics, reasoning_text,
            reported_tool_calls_json, custom_kpis_json, prompt_parts_json, output_validation_json,
            error_class, error_message, stuck_json, meant_harness_id, meant_model, moved_reason,
            agent_snapshot_json
         FROM invocations WHERE (?2 = 0 AND id = ?1) OR (?2 = 1 AND run_id = ?1)
         ORDER BY started_at_utc_ms, id";
    let rows = sqlx::query(sql)
        .bind(key)
        .bind(by_run)
        .fetch_all(db.pool())
        .await?;
    let unsigned = |v: i64| u64::try_from(v).unwrap_or(0);
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row.try_get("id")?;
        let usage_rows = sqlx::query(
            "SELECT model, input_tokens, output_tokens, cached_input_tokens, cache_write_tokens,
                reasoning_tokens, cost_usd FROM invocation_usage WHERE invocation_id = ?1 ORDER BY model",
        )
        .bind(&id)
        .fetch_all(db.pool())
        .await?;
        let mut usage = Vec::with_capacity(usage_rows.len());
        for u in usage_rows {
            usage.push(flow_contracts::session_runtime::InvocationModelUsage {
                model: u.try_get("model")?,
                usage: flow_contracts::TokenUsage {
                    input_tokens: unsigned(u.try_get("input_tokens")?),
                    output_tokens: unsigned(u.try_get("output_tokens")?),
                },
                cached_input_tokens: unsigned(u.try_get("cached_input_tokens")?),
                cache_write_tokens: unsigned(u.try_get("cache_write_tokens")?),
                reasoning_tokens: unsigned(u.try_get("reasoning_tokens")?),
                cost_usd: u.try_get("cost_usd")?,
            });
        }
        let error_class: Option<String> = row.try_get("error_class")?;
        let moved = read_move(&row)?;
        let prompt: Option<String> = row.try_get("prompt_parts_json")?;
        out.push(flow_contracts::InvocationRecord {
            id,
            run_id: RunId::new(row.try_get::<String, _>("run_id")?),
            node_id: flow_contracts::NodeId::new(row.try_get::<String, _>("node_id")?),
            agent_id: flow_contracts::AgentId::new(row.try_get::<String, _>("agent_id")?),
            iteration: u32::try_from(row.try_get::<i64, _>("iteration")?).unwrap_or(1),
            is_demo: row.try_get::<i64, _>("is_demo")? != 0,
            succeeded: row.try_get::<i64, _>("succeeded")? != 0,
            started_at_utc_ms: row.try_get("started_at_utc_ms")?,
            duration_ms: unsigned(row.try_get("duration_ms")?),
            input_tokens: unsigned(row.try_get("input_tokens")?),
            output_tokens: unsigned(row.try_get("output_tokens")?),
            cost_usd: row.try_get("cost_usd")?,
            incomplete_metrics: row.try_get::<i64, _>("incomplete_metrics")? != 0,
            reasoning_text: row.try_get("reasoning_text")?,
            reported_tool_calls: parse_json(row.try_get("reported_tool_calls_json")?),
            custom_kpis: parse_json(row.try_get("custom_kpis_json")?),
            prompt: prompt.and_then(|p| serde_json::from_str(&p).ok()),
            output_validation: parse_json(row.try_get("output_validation_json")?),
            usage,
            error_class: error_class
                .and_then(|c| serde_json::from_value(serde_json::Value::String(c)).ok()),
            error_message: row.try_get("error_message")?,
            stuck: row
                .try_get::<Option<String>, _>("stuck_json")?
                .and_then(|raw| serde_json::from_str(&raw).ok()),
            moved,
        });
    }
    Ok(out)
}

/// The fallback move recorded on an invocation row: where it was meant to run (its
/// `meant_*` columns) and where it ran (its agent snapshot, switched to the fallback).
fn read_move(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<Option<flow_contracts::InvocationMove>, DaemonError> {
    use sqlx::Row;
    let reason: Option<String> = row.try_get("moved_reason")?;
    let meant_harness: Option<String> = row.try_get("meant_harness_id")?;
    let meant_model: Option<String> = row.try_get("meant_model")?;
    // A snapshot that does not parse names no target, so it reads as no move.
    let snapshot: serde_json::Value = parse_json(row.try_get("agent_snapshot_json")?);
    let text = |key: &str| snapshot.get(key).and_then(serde_json::Value::as_str);
    let reason = reason.and_then(|c| serde_json::from_value(serde_json::Value::String(c)).ok());
    Ok(
        match (reason, meant_harness, text("provider"), text("model")) {
            (Some(reason), Some(meant), Some(harness), Some(model)) => {
                Some(flow_contracts::InvocationMove {
                    meant_harness_id: flow_contracts::HarnessId::new(meant),
                    meant_model: meant_model.unwrap_or_default(),
                    harness_id: flow_contracts::HarnessId::new(harness),
                    model: model.to_owned(),
                    reason,
                })
            }
            _ => None,
        },
    )
}

/// Reads the invocations matching `key` from every known workspace store, read-only. For a
/// run, `None` when no workspace knows the run.
async fn invocations_everywhere(
    state: &AppState,
    scope: InvocationScope,
    key: &str,
) -> Result<Option<Vec<flow_contracts::InvocationRecord>>, DaemonError> {
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    let (mut out, mut known) = (Vec::new(), matches!(scope, InvocationScope::One));
    for entry in workspaces {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            if !known {
                known = store.db().run_exists(&RunId::new(key)).await?;
            }
            out.extend(read_invocations(store.db(), scope, key).await?);
        }
    }
    Ok(known.then_some(out))
}

async fn get_invocation(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<flow_contracts::InvocationRecord>, DaemonError> {
    let found = invocations_everywhere(&state, InvocationScope::One, &id).await?;
    let record = found.into_iter().flatten().next();
    record
        .map(Json)
        .ok_or_else(|| DaemonError::NotFound(format!("invocation '{id}' not found")))
}

async fn list_run_invocations(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<flow_contracts::InvocationRecord>>, DaemonError> {
    let found = invocations_everywhere(&state, InvocationScope::Run, &id).await?;
    found
        .map(Json)
        .ok_or_else(|| DaemonError::NotFound(format!("run '{id}' not found")))
}

//! `GET /api/invocations/{id}` and `GET /api/runs/{id}/invocations`: the invocation records of
//! every known workspace store, read-only. `GET /api/sessions/{id}/invocations/running`: the
//! invocations of a session that run now, from the daemon's memory.

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    routing::get,
};
use flow_contracts::{
    AgentConfigFile, AgentDefinitionSnapshot, AgentId, ArtifactFilter, Blake3Hash, CardId,
    ComposedPromptBundle, InvocationDetailResponse, InvocationPromptPartsResponse,
    LiveRunningInvocation, ProjectId, PromptPartRecord, PromptSourceBreakdownResponse, RunId,
    SessionId, TurnId,
    session_runtime::{InspectableBlobRef, InvocationKind},
};
use flow_engine::{
    ARTIFACT_DB_MAX_BYTES, aggregate_prompt_source_shares, merge_prompt_source_shares,
    snapshot_from_agent_config,
};

use crate::prompt_parts_db::{PromptPartsFilter, PromptPartsTarget, StoredPromptParts};
use crate::{WorkspaceDb, error::DaemonError, routes::AppState, workspace_stores::WorkspaceLookup};

pub fn invocations_router() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/invocations", get(list_project_invocations))
        .route("/runs/{id}/invocations", get(list_run_invocations))
        .route("/sessions/{id}/invocations", get(list_session_invocations))
        .route(
            "/sessions/{id}/invocations/running",
            get(list_running_invocations),
        )
        .route("/invocations/{id}", get(get_invocation))
        .route(
            "/invocations/{id}/prompt-parts",
            get(get_invocation_prompt_parts),
        )
        .route("/runs/{id}/prompt-parts", get(list_run_prompt_parts))
        .route("/prompt-parts/summary", get(get_prompt_parts_summary))
}

/// One invocation's stored parts as the inspector reads them.
fn prompt_parts_response(stored: StoredPromptParts) -> InvocationPromptPartsResponse {
    let shares = aggregate_prompt_source_shares(&stored.parts);
    InvocationPromptPartsResponse {
        invocation_id: stored.invocation_id,
        recorded: true,
        total_tokens: shares.iter().map(|s| s.tokens).fold(0, u64::saturating_add),
        shares,
        parts: stored.parts,
        tokenizer: stored.tokenizer,
    }
}

/// `GET /api/invocations/{id}/prompt-parts`: its parts by source with their tokens, kept when
/// it starts. An invocation from before they were counted, or a live one whose parts were not
/// kept, answers `recorded: false`; an unknown one 404.
async fn get_invocation_prompt_parts(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<InvocationPromptPartsResponse>, DaemonError> {
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    for entry in workspaces {
        let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? else {
            continue;
        };
        if let Some(stored) = store
            .db()
            .prompt_parts_of(PromptPartsTarget::Invocation(&id))
            .await?
            .pop()
        {
            return Ok(Json(prompt_parts_response(stored)));
        }
        let known: Option<i64> = sqlx::query_scalar("SELECT 1 FROM invocations WHERE id = ?1")
            .bind(&id)
            .fetch_optional(store.db().pool())
            .await?;
        if known.is_some() || store.db().event_store().is_running(&id) {
            return Ok(Json(InvocationPromptPartsResponse {
                invocation_id: id,
                recorded: false,
                parts: Vec::new(),
                shares: Vec::new(),
                total_tokens: 0,
                tokenizer: None,
            }));
        }
    }
    Err(DaemonError::NotFound(format!(
        "invocation '{id}' not found"
    )))
}

#[derive(Debug, Default, serde::Deserialize)]
struct RunPromptPartsQuery {
    node_id: Option<String>,
}

/// `GET /api/runs/{id}/prompt-parts[?node_id=]`: each counted invocation of the run, in the
/// order they ran. A run no store knows is 404.
async fn list_run_prompt_parts(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<RunPromptPartsQuery>,
) -> Result<Json<Vec<InvocationPromptPartsResponse>>, DaemonError> {
    let node = q.node_id.as_deref().filter(|n| !n.is_empty());
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    for entry in workspaces {
        let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? else {
            continue;
        };
        let stored = store
            .db()
            .prompt_parts_of(PromptPartsTarget::Run {
                run_id: &id,
                node_id: node,
            })
            .await?;
        let known: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM invocations WHERE run_id = ?1 LIMIT 1")
                .bind(&id)
                .fetch_optional(store.db().pool())
                .await?;
        if !stored.is_empty() || known.is_some() {
            return Ok(Json(
                stored.into_iter().map(prompt_parts_response).collect(),
            ));
        }
    }
    Err(DaemonError::NotFound(format!("run '{id}' not found")))
}

#[derive(Debug, Default, serde::Deserialize)]
struct PromptPartsSummaryQuery {
    agent_id: Option<String>,
    session_id: Option<String>,
    project_id: Option<String>,
    days: Option<u32>,
}

/// The days a summary narrowed to no session and no agent covers by default, and at most.
const SUMMARY_DEFAULT_DAYS: u32 = 30;
const SUMMARY_MAX_DAYS: u32 = 366;

/// `GET /api/prompt-parts/summary`: the prompts of every counted run by source, demo runs
/// left out, narrowed by agent, session, project (its store) and the last `days` days. Each
/// store sums its rows itself. Without a session or an agent the summary is bounded: the last
/// 30 days unless `days` says otherwise, never more than 366.
async fn get_prompt_parts_summary(
    State(state): State<AppState>,
    Query(q): Query<PromptPartsSummaryQuery>,
) -> Result<Json<PromptSourceBreakdownResponse>, DaemonError> {
    let some = |v: Option<String>| v.filter(|s| !s.is_empty());
    let (project, session_id) = (some(q.project_id), some(q.session_id));
    let now = state.triggers.clock().now_utc_ms();
    let agent_id = some(q.agent_id);
    let days = match (&agent_id, &session_id) {
        (None, None) => Some(q.days.unwrap_or(SUMMARY_DEFAULT_DAYS).min(SUMMARY_MAX_DAYS)),
        (Some(_), _) | (None, Some(_)) => q.days,
    };
    let filter = PromptPartsFilter {
        agent_id,
        session_id: session_id.clone(),
        since_utc_ms: days.map(|d| now.saturating_sub(i64::from(d) * 86_400_000)),
    };
    let (mut sums, mut invocations) = (Vec::new(), 0_u32);
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    for entry in workspaces {
        if project.as_deref().is_some_and(|p| p != entry.id.as_str()) {
            continue;
        }
        // A store that is missing, older or not made yet has no counted parts.
        let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? else {
            continue;
        };
        let (found, runs) = store.db().prompt_parts_summed(&filter).await?;
        sums.extend(found);
        invocations = invocations.saturating_add(runs);
    }
    let shares = merge_prompt_source_shares(sums);
    Ok(Json(PromptSourceBreakdownResponse {
        session_id: session_id.map(SessionId::new),
        invocations,
        total_tokens: shares.iter().map(|s| s.tokens).fold(0, u64::saturating_add),
        shares,
    }))
}

/// Which invocations [`read_invocations`] returns.
#[derive(Clone, Copy)]
pub(crate) enum InvocationScope {
    One,
    Run,
    Session,
}

fn parse_json<T: serde::de::DeserializeOwned + Default>(raw: Option<String>) -> T {
    raw.and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default()
}

macro_rules! invocation_select_sql {
    ($tail:literal) => {
        concat!(
            "SELECT i.id, i.run_id, i.node_id, i.agent_id, i.iteration, i.is_demo, i.succeeded,
            i.started_at_utc_ms, i.duration_ms, i.input_tokens, i.output_tokens, i.cost_usd,
            i.incomplete_metrics, i.reasoning_text, i.reported_tool_calls_json, i.custom_kpis_json,
            i.prompt_parts_json, i.output_validation_json, i.error_class, i.error_message,
            i.stuck_json, i.meant_harness_id, i.meant_model, i.moved_reason, i.agent_snapshot_json,
            i.kind, i.session_id, i.turn_id, i.card_id, i.sub_agent_count,
            (SELECT COUNT(*) FROM sub_runs AS s WHERE s.invocation_id = i.id
                AND s.state = 'failed') AS sub_agents_failed,
            u.invocation_id AS usage_id, u.input_tokens AS reported_input,
            u.output_tokens AS reported_output, u.cached_tokens AS reported_cached
         FROM invocations AS i LEFT JOIN usage_records AS u ON u.invocation_id = i.id ",
            $tail
        )
    };
}

/// Invocation records of one workspace store, each with its tokens per model.
pub(crate) async fn read_invocations(
    db: &WorkspaceDb,
    scope: InvocationScope,
    key: &str,
) -> Result<Vec<flow_contracts::InvocationRecord>, DaemonError> {
    let mode = match scope {
        InvocationScope::One => 0_i64,
        InvocationScope::Run => 1,
        InvocationScope::Session => 2,
    };
    let rows = sqlx::query(invocation_select_sql!(
        "WHERE (?2 = 0 AND i.id = ?1) OR (?2 = 1 AND i.run_id = ?1)
            OR (?2 = 2 AND i.session_id = ?1)
         ORDER BY i.started_at_utc_ms, i.id"
    ))
    .bind(key)
    .bind(mode)
    .fetch_all(db.pool())
    .await?;
    hydrate_invocations(db, rows).await
}

async fn hydrate_invocations(
    db: &WorkspaceDb,
    rows: Vec<sqlx::sqlite::SqliteRow>,
) -> Result<Vec<flow_contracts::InvocationRecord>, DaemonError> {
    use sqlx::Row;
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
        let kind: Option<InvocationKind> = row
            .try_get::<Option<String>, _>("kind")?
            .and_then(|k| serde_json::from_value(serde_json::Value::String(k)).ok());
        let opt_str = |col: &str| {
            Ok::<_, sqlx::Error>(
                row.try_get::<Option<String>, _>(col)?
                    .filter(|s| !s.is_empty()),
            )
        };
        out.push(flow_contracts::InvocationRecord {
            id,
            run_id: RunId::new(row.try_get::<String, _>("run_id")?),
            node_id: flow_contracts::NodeId::new(row.try_get::<String, _>("node_id")?),
            agent_id: AgentId::new(row.try_get::<String, _>("agent_id")?),
            iteration: u32::try_from(row.try_get::<i64, _>("iteration")?).unwrap_or(1),
            is_demo: row.try_get::<i64, _>("is_demo")? != 0,
            succeeded: row.try_get::<i64, _>("succeeded")? != 0,
            started_at_utc_ms: row.try_get("started_at_utc_ms")?,
            duration_ms: unsigned(row.try_get("duration_ms")?),
            input_tokens: unsigned(row.try_get("input_tokens")?),
            output_tokens: unsigned(row.try_get("output_tokens")?),
            cost_usd: row.try_get("cost_usd")?,
            incomplete_metrics: row.try_get::<i64, _>("incomplete_metrics")? != 0,
            // What its usage record holds, a count not reported kept as `None` (FTR-USAGE).
            reported_tokens: match row.try_get::<Option<String>, _>("usage_id")? {
                None => None,
                Some(_) => Some(flow_contracts::ReportedTokens {
                    input_tokens: row
                        .try_get::<Option<i64>, _>("reported_input")?
                        .map(unsigned),
                    output_tokens: row
                        .try_get::<Option<i64>, _>("reported_output")?
                        .map(unsigned),
                    cached_tokens: row
                        .try_get::<Option<i64>, _>("reported_cached")?
                        .map(unsigned),
                }),
            },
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
            kind,
            session_id: opt_str("session_id")?.map(SessionId::new),
            turn_id: opt_str("turn_id")?.map(TurnId::new),
            card_id: opt_str("card_id")?.map(CardId::new),
            sub_agent_count: (row.try_get::<Option<i64>, _>("sub_agent_count")?)
                .and_then(|n| u32::try_from(n).ok()),
            sub_agents_failed: (row.try_get::<Option<i64>, _>("sub_agents_failed")?)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0),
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
/// run or session, `None` when no workspace knows it.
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
                known = match scope {
                    InvocationScope::One => true,
                    InvocationScope::Run => store.db().run_exists(&RunId::new(key)).await?,
                    InvocationScope::Session => store
                        .db()
                        .get_session(&SessionId::new(key), None)
                        .await?
                        .is_some(),
                };
            }
            out.extend(read_invocations(store.db(), scope, key).await?);
        }
    }
    Ok(known.then_some(out))
}

pub(crate) fn blob_ref(hash: String, size_bytes: u64, mime: &str) -> InspectableBlobRef {
    InspectableBlobRef {
        download_url: format!("/api/assets/{hash}"),
        blake3_hash: Blake3Hash::new(hash),
        size_bytes,
        mime: mime.to_owned(),
        truncated: size_bytes > u64::try_from(ARTIFACT_DB_MAX_BYTES).unwrap_or(65_536),
    }
}

fn snapshot_from_cols(
    agent_id: &AgentId,
    def_json: Option<String>,
    legacy_json: Option<String>,
) -> Option<AgentDefinitionSnapshot> {
    def_json
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .or_else(|| {
            legacy_json
                .and_then(|raw| serde_json::from_str::<AgentConfigFile>(&raw).ok())
                .map(|cfg| snapshot_from_agent_config(agent_id, &cfg))
        })
}

async fn read_invocation_detail(
    db: &WorkspaceDb,
    id: &str,
) -> Result<Option<InvocationDetailResponse>, DaemonError> {
    use sqlx::Row;
    let Some(base) = read_invocations(db, InvocationScope::One, id)
        .await?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let row = sqlx::query(
        "SELECT kind, session_id, turn_id, card_id, parent_invocation_id, conversation_id,
            agent_snapshot_json, final_text, log_blob_hash, log_size_bytes,
            agent_definition_snapshot_json, prompt_records_json, prompt_blob_hash,
            prompt_size_bytes, reasoning_blob_hash, reasoning_size_bytes,
            output_blob_hash, output_size_bytes
         FROM invocations WHERE id = ?1",
    )
    .bind(id)
    .fetch_one(db.pool())
    .await?;

    let kind: Option<InvocationKind> = row
        .try_get::<Option<String>, _>("kind")?
        .and_then(|k| serde_json::from_value(serde_json::Value::String(k)).ok());
    let text = |c: &str| {
        Ok::<_, sqlx::Error>(
            row.try_get::<Option<String>, _>(c)?
                .filter(|s| !s.is_empty()),
        )
    };
    let (session_id, turn_id, card_id) = (
        text("session_id")?.map(SessionId::new),
        text("turn_id")?.map(TurnId::new),
        text("card_id")?.map(CardId::new),
    );
    let parent_invocation_id: Option<String> = row.try_get("parent_invocation_id")?;
    let conversation_id: Option<String> = row.try_get("conversation_id")?;
    let snap = snapshot_from_cols(
        &base.agent_id,
        row.try_get("agent_definition_snapshot_json")?,
        row.try_get("agent_snapshot_json")?,
    );
    let harness_id = snap
        .as_ref()
        .map(|s| s.harness_id.clone())
        .filter(|h| !h.as_str().is_empty());
    let model = snap
        .as_ref()
        .map(|s| s.model.clone())
        .filter(|m| !m.is_empty())
        .or_else(|| {
            base.usage
                .first()
                .map(|u| u.model.clone())
                .filter(|m| !m.is_empty())
        });
    let effort = snap.as_ref().and_then(|s| s.effort.clone());

    let session = match &session_id {
        Some(sid) => db.get_session(sid, None).await?,
        None => None,
    };
    let card_short_id = session.as_ref().zip(card_id.as_ref()).and_then(|(s, cid)| {
        s.cards
            .iter()
            .find(|c| &c.id == cid)
            .map(|c| c.code.clone())
    });
    let mut session_agent_names = BTreeMap::new();
    let mut put = |aid: AgentId, name: &str| {
        if !aid.as_str().trim().is_empty() && !name.trim().is_empty() {
            session_agent_names.insert(aid, name.trim().to_owned());
        }
    };
    if let Some(s) = &session {
        let launch_it = s
            .launch_snapshot
            .iter()
            .flat_map(|l| &l.flow.agents)
            .filter_map(|b| Some((b.agent_id.as_ref()?, b.label.as_str())));
        let turn_it = s
            .turns
            .iter()
            .flat_map(|t| &t.agents)
            .filter_map(|a| Some((a.agent_id.as_ref()?, a.agent_name.as_str())));
        for (aid, name) in launch_it.chain(turn_it) {
            put(aid.clone(), name);
        }
    }
    let peers: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT agent_id, agent_definition_snapshot_json, agent_snapshot_json FROM invocations
         WHERE (?1 IS NOT NULL AND session_id = ?1) OR run_id = ?2",
    )
    .bind(session_id.as_ref().map(SessionId::as_str))
    .bind(base.run_id.as_str())
    .fetch_all(db.pool())
    .await?;
    for (aid_raw, def_j, leg_j) in peers {
        if let Some(p) = snapshot_from_cols(&AgentId::new(aid_raw), def_j, leg_j) {
            put(p.agent_id, &p.name);
        }
    }
    if let Some(s) = &snap {
        put(s.agent_id.clone(), &s.name);
    }

    let stored_parts: Vec<PromptPartRecord> = parse_json(row.try_get("prompt_records_json")?);
    let blob_col =
        |hc: &str, sc: &str, mime: &str| -> Result<Option<InspectableBlobRef>, sqlx::Error> {
            let size = row
                .try_get::<Option<i64>, _>(sc)?
                .and_then(|v| u64::try_from(v).ok())
                .unwrap_or(0);
            Ok(row
                .try_get::<Option<String>, _>(hc)?
                .map(|h| blob_ref(h, size, mime)))
        };
    let log_blob = match row.try_get::<Option<String>, _>("log_blob_hash")? {
        Some(hash) => {
            let size = match row.try_get::<Option<i64>, _>("log_size_bytes")? {
                Some(n) => u64::try_from(n).unwrap_or(0),
                None => db
                    .get_asset_metadata(&Blake3Hash::new(&hash))
                    .await?
                    .map_or(0, |m| m.size_bytes),
            };
            Some(blob_ref(hash, size, "text/plain"))
        }
        None => None,
    };
    let msg_json: Vec<String> = sqlx::query_scalar(
        "SELECT json_object('id', id, 'conversation_id', conversation_id, 'thread_id', thread_id,
            'sender', sender, 'recipient', recipient, 'kind', kind, 'content', content,
            'invocation_id', invocation_id, 'created_at_utc_ms', created_at_utc_ms)
         FROM agent_messages
         WHERE invocation_id = ?1
            OR invocation_id IN (SELECT id FROM invocations WHERE parent_invocation_id = ?1)
            OR (?2 IS NOT NULL AND conversation_id = ?2
                AND (invocation_id = ?1 OR (?3 IS NOT NULL AND invocation_id = ?3)))
         ORDER BY created_at_utc_ms ASC, id ASC",
    )
    .bind(&base.id)
    .bind(conversation_id.as_deref())
    .bind(parent_invocation_id.as_deref())
    .fetch_all(db.pool())
    .await?;

    let mut detail: InvocationDetailResponse =
        serde_json::from_value(serde_json::to_value(&base)?)?;
    (
        detail.kind,
        detail.session_id,
        detail.turn_id,
        detail.card_id,
    ) = (kind, session_id, turn_id, card_id);
    (
        detail.card_short_id,
        detail.parent_invocation_id,
        detail.conversation_id,
    ) = (card_short_id, parent_invocation_id, conversation_id);
    (detail.harness_id, detail.model, detail.effort) = (harness_id, model, effort);
    (detail.agent_definition_snapshot, detail.session_agent_names) = (snap, session_agent_names);
    detail.prompt_parts = if stored_parts.is_empty() {
        base.prompt
            .as_ref()
            .map_or_default(ComposedPromptBundle::to_prompt_part_records)
    } else {
        stored_parts
    };
    detail.prompt_blob = blob_col("prompt_blob_hash", "prompt_size_bytes", "text/plain")?;
    detail.reasoning_blob = blob_col("reasoning_blob_hash", "reasoning_size_bytes", "text/plain")?;
    detail.output_text = row.try_get("final_text")?;
    detail.output_blob = blob_col("output_blob_hash", "output_size_bytes", "text/markdown")?;
    detail.log_blob = log_blob;
    detail.tool_calls = db.list_inspected_tool_calls(&base.id).await?;
    detail.consultation_messages = msg_json
        .iter()
        .filter_map(|raw| serde_json::from_str(raw).ok())
        .collect();
    detail.artifacts = db
        .list_artifacts(&ArtifactFilter {
            invocation_id: Some(base.id.clone()),
            ..ArtifactFilter::default()
        })
        .await?;
    // In its own query: a store not yet upgraded (opened read-only) has no such column, and an
    // invocation recorded before it has no audit.
    let env_audit: Option<String> =
        sqlx::query_scalar("SELECT env_audit_json FROM invocations WHERE id = ?1")
            .bind(&base.id)
            .fetch_one(db.pool())
            .await
            .unwrap_or_default();
    detail.env_audit = env_audit.and_then(|raw| serde_json::from_str(&raw).ok());
    Ok(Some(detail))
}

async fn get_invocation(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<InvocationDetailResponse>, DaemonError> {
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    for entry in workspaces {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await?
            && let Some(detail) = read_invocation_detail(store.db(), &id).await?
        {
            return Ok(Json(detail));
        }
    }
    Err(DaemonError::NotFound(format!(
        "invocation '{id}' not found"
    )))
}

#[derive(Debug, Default, serde::Deserialize)]
struct ProjectInvocationsQuery {
    agent_id: Option<String>,
    limit: Option<u32>,
}

const PROJECT_INVOCATIONS_DEFAULT_LIMIT: u32 = 50;
const PROJECT_INVOCATIONS_MAX_LIMIT: u32 = 200;

/// `GET /api/projects/{id}/invocations[?agent_id=&limit=]`: non-demo recorded invocations of
/// one project, newest first, read-only. Used by the host's `invocation` form picker.
async fn list_project_invocations(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<ProjectInvocationsQuery>,
) -> Result<Json<Vec<flow_contracts::InvocationRecord>>, DaemonError> {
    let project_id = ProjectId::new(&id);
    let ws = (state.db.get_workspace(&project_id).await)
        .map_err(|err| DaemonError::Database(err.to_string()))?
        .ok_or_else(|| DaemonError::NotFound(format!("project '{id}' not found")))?;
    let WorkspaceLookup::Open(store) = state.workspaces.lookup(&ws.root_path).await? else {
        return Ok(Json(Vec::new()));
    };
    let agent_id = q.agent_id.as_deref().filter(|s| !s.is_empty());
    let limit = i64::from(
        q.limit
            .unwrap_or(PROJECT_INVOCATIONS_DEFAULT_LIMIT)
            .clamp(1, PROJECT_INVOCATIONS_MAX_LIMIT),
    );
    let rows = sqlx::query(invocation_select_sql!(
        "WHERE i.is_demo = 0 AND (?1 IS NULL OR i.agent_id = ?1)
         ORDER BY i.started_at_utc_ms DESC, i.id DESC
         LIMIT ?2"
    ))
    .bind(agent_id)
    .bind(limit)
    .fetch_all(store.db().pool())
    .await?;
    Ok(Json(hydrate_invocations(store.db(), rows).await?))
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

async fn list_session_invocations(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<flow_contracts::InvocationRecord>>, DaemonError> {
    let found = invocations_everywhere(&state, InvocationScope::Session, &id).await?;
    found
        .map(Json)
        .ok_or_else(|| DaemonError::NotFound(format!("session '{id}' not found")))
}

/// The invocations of a session that run now, the oldest first, as each workspace store holds
/// them in memory (`WorkspaceEventStore::running_invocations`). An invocation row is written
/// only when the invocation ends, so the rows cannot tell this. Reads no row, writes nothing,
/// and answers an empty list after a restart or for a session where nothing runs.
async fn list_running_invocations(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<LiveRunningInvocation>>, DaemonError> {
    let sid = SessionId::new(id);
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    let mut out = Vec::new();
    for entry in workspaces {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            out.extend(store.db().event_store().running_invocations(&sid));
        }
    }
    Ok(Json(out))
}

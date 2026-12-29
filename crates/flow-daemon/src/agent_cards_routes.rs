//! Read-only agent performance card endpoints (`GET /api/agents/cards` and `GET /api/agents/{id}/card`).

use std::collections::{HashMap, HashSet};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    routing::get,
};
use flow_contracts::{
    AgentCardMove, AgentCategory, AgentId, AgentPerformanceCardPayload, AgentProfile,
    AgentRuntimeConfig, FlowGraph, NodeKind, ProjectId,
};
use flow_engine::{
    AgentRunSample, compute_agent_level, compute_agent_performance_record,
    compute_tightest_plan_health,
};
use serde::Deserialize;
use serde_json::Value;
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};

use crate::{
    error::{DaemonError, Spec002ApiError},
    projects_routes::{find_agent_location, list_agents_for_scope},
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceSearch},
};

#[derive(Debug, Default, Deserialize)]
struct CardScopeQuery {
    project_id: Option<String>,
}

/// Builds the read-only agent performance card router (nested under `/api`).
pub fn agent_cards_router() -> Router<AppState> {
    Router::new()
        .route("/agents/cards", get(list_agent_cards))
        .route("/agents/{id}/card", get(get_agent_card))
}

fn parse_project_id(raw: Option<&str>) -> Option<ProjectId> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ProjectId::from)
}

async fn list_agent_cards(
    State(state): State<AppState>,
    Query(query): Query<CardScopeQuery>,
) -> Result<Json<Vec<AgentPerformanceCardPayload>>, Spec002ApiError> {
    let project_id = parse_project_id(query.project_id.as_deref());
    let agents = list_agents_for_scope(&state, project_id.as_ref()).await?;
    let mut samples_by_agent = collect_samples_for_scope(&state, project_id.as_ref(), None).await?;

    let cards = agents
        .iter()
        .map(|agent| {
            let samples = samples_by_agent.remove(&agent.id).unwrap_or_default();
            build_card_payload(&state, agent, &samples)
        })
        .collect();

    Ok(Json(cards))
}

async fn get_agent_card(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<CardScopeQuery>,
) -> Result<Json<AgentPerformanceCardPayload>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let project_id = parse_project_id(query.project_id.as_deref());

    let agent = resolve_agent_for_card(&state, &agent_id, project_id.as_ref()).await?;
    let mut samples_by_agent =
        collect_samples_for_scope(&state, project_id.as_ref(), Some(&agent.id)).await?;
    let samples = samples_by_agent.remove(&agent.id).unwrap_or_default();

    Ok(Json(build_card_payload(&state, &agent, &samples)))
}

async fn resolve_agent_for_card(
    state: &AppState,
    agent_id: &AgentId,
    project_id: Option<&ProjectId>,
) -> Result<AgentProfile, Spec002ApiError> {
    if let Some(pid) = project_id {
        if let Some(global) = state.db.get_agent(agent_id).await? {
            return Ok(global);
        }
        if let Some(entry) = state.db.get_workspace(pid).await?
            && let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await?
            && let Some(project_agent) = store.db().get_agent(agent_id, pid).await?
        {
            return Ok(project_agent);
        }
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    }

    let WorkspaceSearch::Found((_, agent)) = find_agent_location(state, agent_id, false).await?
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };
    Ok(agent)
}

async fn collect_samples_for_scope(
    state: &AppState,
    project_id: Option<&ProjectId>,
    filter_agent: Option<&AgentId>,
) -> Result<HashMap<AgentId, Vec<AgentRunSample>>, Spec002ApiError> {
    let mut samples_by_agent: HashMap<AgentId, Vec<AgentRunSample>> = HashMap::new();

    if let Some(pid) = project_id {
        if let Some(entry) = state.db.get_workspace(pid).await?
            && let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await?
        {
            collect_store_samples(store.db().pool(), filter_agent, &mut samples_by_agent).await?;
        }
        return Ok(samples_by_agent);
    }

    for entry in state.db.list_workspaces().await? {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            collect_store_samples(store.db().pool(), filter_agent, &mut samples_by_agent).await?;
        }
    }

    Ok(samples_by_agent)
}

/// Columns projected from `invocations` when present in the workspace schema; heavy payload
/// columns (`final_text`, `reasoning_text`, `prompt_parts_json`, `output_validation_json`, etc.)
/// are never read on card endpoints.
const INVOCATION_CARD_COLUMNS: &[&str] = &[
    "agent_id",
    "is_demo",
    "succeeded",
    "status",
    "duration_ms",
    "input_tokens",
    "output_tokens",
    "total_tokens",
    "cost_usd",
];

fn build_invocations_query(
    cols: &HashSet<String>,
    has_questions_table: bool,
    filter_agent: Option<&AgentId>,
) -> String {
    let projected: Vec<&str> = INVOCATION_CARD_COLUMNS
        .iter()
        .copied()
        .filter(|col| cols.contains(*col))
        .collect();
    let mut clauses = Vec::new();
    if filter_agent.is_some() {
        // Direct equality allows SQLite to satisfy single-agent card lookups via `idx_invocations_agent_id`.
        clauses.push("agent_id = ?1");
    }
    if cols.contains("error_class") {
        clauses.push("(error_class IS NULL OR error_class <> 'cancelled')");
    }
    if has_questions_table && cols.contains("id") {
        clauses.push(
            "NOT EXISTS (SELECT 1 FROM user_questions AS q WHERE q.invocation_id = invocations.id)",
        );
    }
    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    format!(
        "SELECT {} FROM invocations{where_sql}",
        projected.join(", ")
    )
}

async fn collect_store_samples(
    pool: &SqlitePool,
    filter_agent: Option<&AgentId>,
    samples_by_agent: &mut HashMap<AgentId, Vec<AgentRunSample>>,
) -> Result<(), DaemonError> {
    let has_inv_node_key =
        collect_invocation_table_samples(pool, filter_agent, samples_by_agent).await?;

    // Exclude `node_runs` already covered by an `invocations` row directly in SQL (via
    // `idx_invocations_run_node`) so modern workspaces transfer zero covered rows, zero redundant
    // `flow_snapshot_json` blobs, and stay 100% consistent between filtered and unfiltered reads.
    let legacy_sql = if has_inv_node_key {
        "SELECT
            r.id AS run_id,
            r.flow_id AS flow_id,
            r.started_at_ms AS started_at_ms,
            r.finished_at_ms AS finished_at_ms,
            nr.node_id AS node_id,
            nr.status AS node_status,
            nr.input_tokens AS input_tokens,
            nr.output_tokens AS output_tokens
         FROM runs AS r
         JOIN node_runs AS nr ON nr.run_id = r.id
         WHERE r.status IN ('Succeeded', 'Failed')
           AND nr.status IN ('Succeeded', 'Failed')
           AND NOT EXISTS (
               SELECT 1 FROM invocations AS inv
               WHERE inv.run_id = nr.run_id
                 AND inv.node_id = nr.node_id
                 AND inv.iteration = nr.iteration
                 AND inv.run_id <> ''
                 AND inv.node_id <> ''
                 AND inv.agent_id IS NOT NULL
                 AND trim(inv.agent_id) <> ''
           )"
    } else {
        "SELECT
            r.id AS run_id,
            r.flow_id AS flow_id,
            r.started_at_ms AS started_at_ms,
            r.finished_at_ms AS finished_at_ms,
            nr.node_id AS node_id,
            nr.status AS node_status,
            nr.input_tokens AS input_tokens,
            nr.output_tokens AS output_tokens
         FROM runs AS r
         JOIN node_runs AS nr ON nr.run_id = r.id
         WHERE r.status IN ('Succeeded', 'Failed')
           AND nr.status IN ('Succeeded', 'Failed')"
    };

    let rows = sqlx::query(legacy_sql).fetch_all(pool).await?;
    if rows.is_empty() {
        return Ok(());
    }

    let demo_run_ids = load_demo_session_run_ids(pool).await?;
    let unique_run_ids: Vec<String> = rows
        .iter()
        .map(|row| row.try_get::<String, _>("run_id"))
        .collect::<Result<HashSet<_>, _>>()?
        .into_iter()
        .collect();
    let flow_cache = load_run_flow_snapshots(pool, &unique_run_ids).await?;

    for row in rows {
        let run_id: String = row.try_get("run_id")?;
        let node_id: String = row.try_get("node_id")?;
        let flow_id: String = row.try_get("flow_id")?;

        let Some((snapshot_is_demo, node_agents)) = flow_cache.get(&run_id) else {
            continue;
        };

        let Some(agent_id) = node_agents.get(&node_id) else {
            continue;
        };
        if filter_agent.is_some_and(|target| target != agent_id) {
            continue;
        }

        let started_at_ms: i64 = row.try_get("started_at_ms")?;
        let finished_at_ms: Option<i64> = row.try_get("finished_at_ms")?;
        let node_status: String = row.try_get("node_status")?;
        let input_tokens: i64 = row.try_get("input_tokens")?;
        let output_tokens: i64 = row.try_get("output_tokens")?;

        let duration_ms = finished_at_ms
            .filter(|end| *end > started_at_ms)
            .and_then(|end| u64::try_from(end.saturating_sub(started_at_ms)).ok());

        let token_sum = input_tokens.saturating_add(output_tokens);
        let total_tokens = (token_sum > 0)
            .then(|| u64::try_from(token_sum).ok())
            .flatten();

        let is_demo =
            flow_id.starts_with("demo") || *snapshot_is_demo || demo_run_ids.contains(&run_id);

        samples_by_agent
            .entry(agent_id.clone())
            .or_default()
            .push(AgentRunSample {
                is_demo,
                succeeded: node_status == "Succeeded",
                duration_ms,
                total_tokens,
                cost_usd: None,
            });
    }

    Ok(())
}

/// Collects card samples from `invocations` using explicit column projection and SQLite
/// `WHERE agent_id = ?1` pushdown when `filter_agent` is set. Returns `true` when the table
/// contains `(run_id, node_id, iteration)` so legacy `node_runs` can deduplicate via `NOT EXISTS`.
async fn collect_invocation_table_samples(
    pool: &SqlitePool,
    filter_agent: Option<&AgentId>,
    samples_by_agent: &mut HashMap<AgentId, Vec<AgentRunSample>>,
) -> Result<bool, DaemonError> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'invocations'",
    )
    .fetch_optional(pool)
    .await?;

    if exists.is_none() {
        return Ok(false);
    }

    let cols: HashSet<String> = sqlx::query("PRAGMA table_info(invocations)")
        .fetch_all(pool)
        .await?
        .into_iter()
        .filter_map(|row| row.try_get::<String, _>("name").ok())
        .collect();

    if !cols.contains("agent_id") {
        return Ok(false);
    }

    let has_inv_node_key =
        cols.contains("run_id") && cols.contains("node_id") && cols.contains("iteration");

    let has_questions_table = sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'user_questions'",
    )
    .fetch_optional(pool)
    .await?
    .is_some();

    let sql = build_invocations_query(&cols, has_questions_table, filter_agent);
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
    if let Some(target) = filter_agent {
        query = query.bind(target.as_str());
    }
    let rows = query.fetch_all(pool).await?;

    for row in rows {
        let Ok(raw_agent_id) = row.try_get::<String, _>("agent_id") else {
            continue;
        };
        let trimmed_agent_id = raw_agent_id.trim();
        if trimmed_agent_id.is_empty() {
            continue;
        }
        let agent_id = AgentId::from(trimmed_agent_id);

        let is_demo = cols.contains("is_demo") && row_bool(&row, "is_demo");
        let succeeded = if cols.contains("succeeded") {
            row_bool(&row, "succeeded")
        } else if cols.contains("status") {
            row.try_get::<String, _>("status")
                .is_ok_and(|s| s == "Succeeded")
        } else {
            false
        };

        let duration_ms = if cols.contains("duration_ms") {
            row.try_get::<Option<i64>, _>("duration_ms")
                .ok()
                .flatten()
                .and_then(|ms| (ms > 0).then(|| u64::try_from(ms).ok()).flatten())
        } else {
            None
        };

        let total_tokens = invocation_total_tokens(&row, &cols);
        let cost_usd = if cols.contains("cost_usd") {
            row.try_get::<Option<f64>, _>("cost_usd")
                .ok()
                .flatten()
                .filter(|v| v.is_finite() && *v >= 0.0)
        } else {
            None
        };

        samples_by_agent
            .entry(agent_id)
            .or_default()
            .push(AgentRunSample {
                is_demo,
                succeeded,
                duration_ms,
                total_tokens,
                cost_usd,
            });
    }

    Ok(has_inv_node_key)
}

fn row_bool(row: &SqliteRow, col: &str) -> bool {
    row.try_get::<Option<i64>, _>(col)
        .ok()
        .flatten()
        .is_some_and(|v| v != 0)
        || row
            .try_get::<Option<bool>, _>(col)
            .ok()
            .flatten()
            .unwrap_or(false)
}

fn invocation_total_tokens(row: &SqliteRow, cols: &HashSet<String>) -> Option<u64> {
    if cols.contains("input_tokens") || cols.contains("output_tokens") {
        let input = if cols.contains("input_tokens") {
            row.try_get::<Option<i64>, _>("input_tokens").ok().flatten()
        } else {
            None
        };
        let output = if cols.contains("output_tokens") {
            row.try_get::<Option<i64>, _>("output_tokens")
                .ok()
                .flatten()
        } else {
            None
        };
        let sum = input.unwrap_or(0).saturating_add(output.unwrap_or(0));
        return (sum > 0).then(|| u64::try_from(sum).ok()).flatten();
    }
    if cols.contains("total_tokens") {
        return row
            .try_get::<Option<i64>, _>("total_tokens")
            .ok()
            .flatten()
            .and_then(|v| (v > 0).then(|| u64::try_from(v).ok()).flatten());
    }
    None
}

async fn load_run_flow_snapshots(
    pool: &SqlitePool,
    run_ids: &[String],
) -> Result<HashMap<String, (bool, HashMap<String, AgentId>)>, DaemonError> {
    const CHUNK_SIZE: usize = 500;
    let mut flow_cache = HashMap::with_capacity(run_ids.len());
    for chunk in run_ids.chunks(CHUNK_SIZE) {
        let placeholders = (1..=chunk.len())
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("SELECT id, flow_snapshot_json FROM runs WHERE id IN ({placeholders})");
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
        for run_id in chunk {
            query = query.bind(run_id);
        }
        for row in query.fetch_all(pool).await? {
            let id: String = row.try_get("id")?;
            let snapshot_json: Option<String> = row.try_get("flow_snapshot_json")?;
            let parsed = snapshot_json
                .as_deref()
                .map_or_else(|| (false, HashMap::new()), parse_flow_snapshot);
            flow_cache.insert(id, parsed);
        }
    }
    Ok(flow_cache)
}

async fn load_demo_session_run_ids(pool: &SqlitePool) -> Result<HashSet<String>, DaemonError> {
    let rows = sqlx::query("SELECT session_json FROM sessions")
        .fetch_all(pool)
        .await?;

    let mut demo_run_ids = HashSet::new();
    for row in rows {
        let session_json: String = row.try_get("session_json")?;
        let Ok(val) = serde_json::from_str::<Value>(&session_json) else {
            continue;
        };
        let is_demo = val.get("is_demo").and_then(Value::as_bool) == Some(true)
            || val
                .get("flow_id")
                .and_then(Value::as_str)
                .is_some_and(|f| f.starts_with("demo"));
        if !is_demo {
            continue;
        }
        if let Some(run_id) = val.get("linked_run_id").and_then(Value::as_str) {
            demo_run_ids.insert(run_id.to_owned());
        }
        if let Some(turns) = val.get("turns").and_then(Value::as_array) {
            for turn in turns {
                if let Some(run_id) = turn.get("run_id").and_then(Value::as_str) {
                    demo_run_ids.insert(run_id.to_owned());
                }
            }
        }
    }

    Ok(demo_run_ids)
}

fn parse_flow_snapshot(raw: &str) -> (bool, HashMap<String, AgentId>) {
    let mut node_agents = HashMap::new();
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return (false, node_agents);
    };

    let is_demo = val.get("is_demo").and_then(Value::as_bool) == Some(true)
        || val
            .get("ui_meta")
            .and_then(|meta| meta.get("is_demo"))
            .and_then(Value::as_bool)
            == Some(true)
        || val
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("demo"));

    if let Ok(graph) = serde_json::from_value::<FlowGraph>(val.clone()) {
        for node in graph.nodes {
            match node.kind {
                NodeKind::Agent {
                    agent_id: Some(aid),
                    ..
                }
                | NodeKind::Harness {
                    agent_id: Some(aid),
                    ..
                } => {
                    node_agents.insert(node.id.to_string(), aid);
                }
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Code { .. }
                | NodeKind::Agent { agent_id: None, .. }
                | NodeKind::Harness { agent_id: None, .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. }
                | NodeKind::SubFlow { .. } => {}
            }
        }
        return (is_demo, node_agents);
    }

    if let Some(nodes) = val.get("nodes").and_then(Value::as_array) {
        for node in nodes {
            let Some(node_id) = node.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(kind) = node.get("kind") else {
                continue;
            };
            let agent_id = kind
                .get("Agent")
                .or_else(|| kind.get("Harness"))
                .and_then(|inner| inner.get("agent_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(aid) = agent_id {
                node_agents.insert(node_id.to_owned(), AgentId::from(aid));
            }
        }
    }

    (is_demo, node_agents)
}

fn build_card_payload(
    state: &AppState,
    agent: &AgentProfile,
    samples: &[AgentRunSample],
) -> AgentPerformanceCardPayload {
    let record = compute_agent_performance_record(samples);
    let level_info = compute_agent_level(record.total_real_runs);
    let quota_windows = agent
        .ui_meta
        .as_ref()
        .map_or(&[][..], |meta| meta.quota_windows.as_slice());
    let plan_health = compute_tightest_plan_health(quota_windows);

    let (provider_label, model_label, effort_label, moves) = match &agent.runtime {
        AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            tools,
            ..
        } => {
            let provider_label = state
                .harness_registry
                .descriptor(provider)
                .map_or_else(|| provider.to_string(), |desc| desc.display_name);
            let trimmed_model = model.trim();
            let model_label = if trimmed_model.is_empty() {
                None
            } else {
                Some(trimmed_model.to_owned())
            };
            let effort_label = effort
                .as_ref()
                .map(|e| e.as_str().trim().to_owned())
                .filter(|s| !s.is_empty());

            let mut moves = Vec::new();
            for (enabled, id, label) in [
                (tools.read, "read", "Read files"),
                (tools.edit, "edit", "Edit files"),
                (tools.shell, "shell", "Run shell"),
                (tools.web, "web", "Web search"),
            ] {
                if enabled {
                    moves.push(AgentCardMove {
                        id: id.to_owned(),
                        label: label.to_owned(),
                        kind: "tool".to_owned(),
                    });
                }
            }
            for item_id in &tools.library_item_ids {
                let trimmed = item_id.trim();
                if !trimmed.is_empty() {
                    moves.push(AgentCardMove {
                        id: trimmed.to_owned(),
                        label: trimmed.to_owned(),
                        kind: "library".to_owned(),
                    });
                }
            }

            (provider_label, model_label, effort_label, moves)
        }
        AgentRuntimeConfig::CustomProgram {
            recognized_framework,
            ..
        } => (
            recognized_framework
                .clone()
                .unwrap_or_else(|| "Custom Program".to_owned()),
            None,
            None,
            Vec::new(),
        ),
    };

    let ui_meta = agent.ui_meta.as_ref();
    let category = ui_meta.map_or(AgentCategory::None, |meta| meta.category);
    let icon_glyph = ui_meta.and_then(|meta| meta.icon_glyph.clone());
    let icon_color = ui_meta.and_then(|meta| meta.icon_color.clone());
    let avatar_file = ui_meta.and_then(|meta| meta.avatar_file.clone());
    let fallback_models = ui_meta.map_or_default(|meta| meta.fallback_models.clone());

    AgentPerformanceCardPayload {
        agent_id: agent.id.clone(),
        name: agent.name.clone(),
        role: agent.role.clone(),
        category,
        provider_label,
        model_label,
        effort_label,
        output_kind: agent.output_contract.kind(),
        icon_glyph,
        icon_color,
        avatar_file,
        level_info,
        record,
        plan_health,
        moves,
        fallback_models,
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::WorkspacePaths;
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::WorkspaceDb;

    #[tokio::test]
    async fn filtered_and_unfiltered_samples_match_and_push_down_agent_index()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let pool = db.pool();

        let snapshot_agt_a = json!({
            "nodes": [{
                "id": "n1",
                "kind": { "Agent": { "agent_id": "agt_a" } }
            }]
        })
        .to_string();

        // 1. Run covered by an invocation under a fallback agent (`agt_b`), plus a cancelled row
        //    and a `user_questions` asking row for `agt_a`.
        sqlx::query(
            "INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms, finished_at_ms) \
             VALUES ('run_covered', 'flw_1', ?1, 'Succeeded', 100, 300), \
                    ('run_legacy', 'flw_1', ?1, 'Succeeded', 100, 600)",
        )
        .bind(&snapshot_agt_a)
        .execute(pool)
        .await?;
        sqlx::query(
            "INSERT INTO node_runs (run_id, node_id, status, iteration, input_tokens, output_tokens, quota_json, outputs_json) \
             VALUES ('run_covered', 'n1', 'Succeeded', 1, 50, 50, '{}', '{}'), \
                    ('run_legacy', 'n1', 'Succeeded', 1, 40, 60, '{}', '{}'), \
                    ('run_legacy', 'n1', 'Failed', 2, 10, 20, '{}', '{}')",
        )
        .execute(pool)
        .await?;
        sqlx::query(
            "INSERT INTO invocations (id, run_id, node_id, iteration, agent_id, is_demo, succeeded, duration_ms, input_tokens, output_tokens, error_class, started_at_utc_ms) \
             VALUES ('inv_fallback', 'run_covered', 'n1', 1, 'agt_b', 0, 1, 250, 100, 200, NULL, 100), \
                    ('inv_ok_a', 'run_other', 'n1', 1, 'agt_a', 0, 1, 400, 70, 30, NULL, 200), \
                    ('inv_cancel_a', 'run_cancel', 'n1', 1, 'agt_a', 0, 0, 100, 5, 5, 'cancelled', 300), \
                    ('inv_ask_a', 'run_ask', 'n1', 1, 'agt_a', 0, 1, 150, 10, 10, NULL, 400)",
        )
        .execute(pool)
        .await?;
        sqlx::query(
            "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms) \
             VALUES ('ses_1', 'Running', '{}', 100, 100)",
        )
        .execute(pool)
        .await?;
        sqlx::query(
            "INSERT INTO user_questions (id, session_id, turn_id, node_id, invocation_id, round_number, dedup_key, prompt_text, rationale, choices_json, default_answer, asked_at_utc_ms) \
             VALUES ('q1', 'ses_1', 'turn_1', 'n1', 'inv_ask_a', 1, 'k1', 'hi?', 'need input', '[]', 'yes', 400)",
        )
        .execute(pool)
        .await?;

        let agt_a = AgentId::from("agt_a");
        let agt_b = AgentId::from("agt_b");

        let mut all = HashMap::new();
        collect_store_samples(pool, None, &mut all).await?;

        let mut only_a = HashMap::new();
        collect_store_samples(pool, Some(&agt_a), &mut only_a).await?;
        let mut only_b = HashMap::new();
        collect_store_samples(pool, Some(&agt_b), &mut only_b).await?;

        // Filtered queries must return exact parity with unfiltered (never leaking other agents
        // and never double-counting `run_covered` under `agt_a` when `inv_fallback` ran as `agt_b`).
        assert_eq!(only_a.len(), 1);
        assert_eq!(only_a.get(&agt_a), all.get(&agt_a));
        assert_eq!(only_a.get(&agt_a).map(Vec::len), Some(3)); // inv_ok_a + 2 legacy node_runs
        assert_eq!(only_b.len(), 1);
        assert_eq!(only_b.get(&agt_b), all.get(&agt_b));
        assert_eq!(only_b.get(&agt_b).map(Vec::len), Some(1)); // inv_fallback

        // Verify SQL pushdown uses `idx_invocations_agent_id` and never selects `*`.
        let cols: HashSet<String> = sqlx::query("PRAGMA table_info(invocations)")
            .fetch_all(pool)
            .await?
            .into_iter()
            .filter_map(|row| row.try_get::<String, _>("name").ok())
            .collect();
        let sql = build_invocations_query(&cols, true, Some(&agt_a));
        assert!(!sql.contains('*'), "must project explicit columns: {sql}");
        let plan_rows = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .bind(agt_a.as_str())
            .fetch_all(pool)
            .await?;
        let plan: String = plan_rows
            .iter()
            .filter_map(|r| r.try_get::<String, _>("detail").ok())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            plan.contains("idx_invocations_agent_id"),
            "filtered query must use idx_invocations_agent_id: {plan}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn minimal_legacy_invocations_schema_without_optional_columns()
    -> Result<(), Box<dyn std::error::Error>> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        sqlx::query(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, session_json TEXT NOT NULL);
             CREATE TABLE runs (id TEXT PRIMARY KEY, flow_id TEXT NOT NULL, flow_snapshot_json TEXT NOT NULL, status TEXT NOT NULL, started_at_ms INTEGER NOT NULL, finished_at_ms INTEGER);
             CREATE TABLE node_runs (run_id TEXT NOT NULL, node_id TEXT NOT NULL, status TEXT NOT NULL, iteration INTEGER NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL);
             CREATE TABLE invocations (agent_id TEXT NOT NULL, status TEXT NOT NULL);",
        )
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO invocations (agent_id, status) VALUES ('agt_a', 'Succeeded'), ('agt_b', 'Failed')")
            .execute(&pool)
            .await?;

        let agt_a = AgentId::from("agt_a");
        let mut all = HashMap::new();
        collect_store_samples(&pool, None, &mut all).await?;
        let mut only_a = HashMap::new();
        collect_store_samples(&pool, Some(&agt_a), &mut only_a).await?;

        assert_eq!(all.len(), 2);
        assert_eq!(only_a.len(), 1);
        assert_eq!(only_a.get(&agt_a), all.get(&agt_a));
        assert_eq!(
            only_a
                .get(&agt_a)
                .and_then(|v| v.first())
                .map(|s| s.succeeded),
            Some(true)
        );
        Ok(())
    }
}

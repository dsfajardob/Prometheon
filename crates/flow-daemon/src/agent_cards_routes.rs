#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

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

async fn collect_store_samples(
    pool: &SqlitePool,
    filter_agent: Option<&AgentId>,
    samples_by_agent: &mut HashMap<AgentId, Vec<AgentRunSample>>,
) -> Result<(), DaemonError> {
    let mut seen_node_runs = HashSet::new();

    collect_invocation_table_samples(pool, filter_agent, &mut seen_node_runs, samples_by_agent)
        .await?;

    let demo_run_ids = load_demo_session_run_ids(pool).await?;
    let rows = sqlx::query(
        "SELECT
            r.id AS run_id,
            r.flow_id AS flow_id,
            r.flow_snapshot_json AS flow_snapshot_json,
            r.started_at_ms AS started_at_ms,
            r.finished_at_ms AS finished_at_ms,
            nr.node_id AS node_id,
            nr.iteration AS iteration,
            nr.status AS node_status,
            nr.input_tokens AS input_tokens,
            nr.output_tokens AS output_tokens
         FROM runs AS r
         JOIN node_runs AS nr ON nr.run_id = r.id
         WHERE r.status IN ('Succeeded', 'Failed')
           AND nr.status IN ('Succeeded', 'Failed')",
    )
    .fetch_all(pool)
    .await?;

    let mut flow_cache: HashMap<String, (bool, HashMap<String, AgentId>)> = HashMap::new();

    for row in rows {
        let run_id: String = row.try_get("run_id")?;
        let node_id: String = row.try_get("node_id")?;
        let iteration: i64 = row.try_get("iteration")?;

        if seen_node_runs.contains(&(run_id.clone(), node_id.clone(), iteration)) {
            continue;
        }

        let flow_id: String = row.try_get("flow_id")?;
        let (snapshot_is_demo, node_agents) = if let Some(cached) = flow_cache.get(&run_id) {
            cached
        } else {
            let flow_snapshot_json: String = row.try_get("flow_snapshot_json")?;
            let parsed = parse_flow_snapshot(&flow_snapshot_json);
            flow_cache.insert(run_id.clone(), parsed);
            match flow_cache.get(&run_id) {
                Some(entry) => entry,
                None => continue,
            }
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

async fn collect_invocation_table_samples(
    pool: &SqlitePool,
    filter_agent: Option<&AgentId>,
    seen_node_runs: &mut HashSet<(String, String, i64)>,
    samples_by_agent: &mut HashMap<AgentId, Vec<AgentRunSample>>,
) -> Result<(), DaemonError> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'invocations'",
    )
    .fetch_optional(pool)
    .await?;

    if exists.is_none() {
        return Ok(());
    }

    let cols: HashSet<String> = sqlx::query("PRAGMA table_info(invocations)")
        .fetch_all(pool)
        .await?
        .into_iter()
        .filter_map(|row| row.try_get::<String, _>("name").ok())
        .collect();

    if !cols.contains("agent_id") {
        return Ok(());
    }

    let has_questions_table: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'user_questions'",
    )
    .fetch_optional(pool)
    .await?;
    let asking_invocations: HashSet<String> = if has_questions_table.is_some() {
        sqlx::query_scalar::<_, String>("SELECT DISTINCT invocation_id FROM user_questions")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let rows = sqlx::query("SELECT * FROM invocations")
        .fetch_all(pool)
        .await?;

    for row in rows {
        let Ok(raw_agent_id) = row.try_get::<String, _>("agent_id") else {
            continue;
        };
        let trimmed_agent_id = raw_agent_id.trim();
        if trimmed_agent_id.is_empty() {
            continue;
        }
        let agent_id = AgentId::from(trimmed_agent_id);

        if cols.contains("run_id")
            && cols.contains("node_id")
            && cols.contains("iteration")
            && let (Ok(Some(run_id)), Ok(Some(node_id)), Ok(Some(iteration))) = (
                row.try_get::<Option<String>, _>("run_id"),
                row.try_get::<Option<String>, _>("node_id"),
                row.try_get::<Option<i64>, _>("iteration"),
            )
            && !run_id.is_empty()
            && !node_id.is_empty()
        {
            seen_node_runs.insert((run_id, node_id, iteration));
        }

        if cols.contains("id")
            && let Ok(inv_id) = row.try_get::<String, _>("id")
            && asking_invocations.contains(&inv_id)
        {
            continue;
        }
        if cols.contains("error_class")
            && row
                .try_get::<Option<String>, _>("error_class")
                .ok()
                .flatten()
                .as_deref()
                == Some("cancelled")
        {
            continue;
        }

        if filter_agent.is_some_and(|target| target != &agent_id) {
            continue;
        }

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

    Ok(())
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
    let fallback_models = ui_meta
        .map(|meta| meta.fallback_models.clone())
        .unwrap_or_default();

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

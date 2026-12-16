//! Edit history of definitions (FTR-VERSIONS): earlier versions as files beside the definition
//! they belong to, and the routes that read, diff, and restore them. No table (hard constraint 8,
//! decision D-060; see `flow_contracts::versions`).
//! The routes of this file are merged into the API router by `routes::build_router`.

use std::path::{Path, PathBuf};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    AgentConfigFile, AgentId, AgentProfile, ConcurrencyConflictPayload, EntityVersionDetail,
    EntityVersionSummary, FlowId, HarnessRegistry, MAX_KEPT_VERSIONS, VersionDiffEntry,
    VersionDiffResponse, VersionedEntityKind, WorkspacePaths, now_utc_ms,
};
use flow_engine::{
    validate_agent_profile_fields,
    version_diff::{diff_definitions, summarize_agent_diff, summarize_flow_diff},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    agent_configs::{
        agent_profile_from_config_file, build_harness_overviews, export_agent_config_file,
        persist_global_agent_profile_with_history, validate_safe_agent_id,
    },
    definitions::{atomic_write_file, ensure_no_secret},
    error::{DaemonError, Spec002ApiError},
    flow_configs::{
        compile_restored_flow_config, persist_flow_file_first_with_history, validate_safe_flow_id,
    },
    projects_db::WorkspaceListEntry,
    projects_routes::{
        agent_validation_error, append_agent_security_errors, find_agent_location,
        normalize_runtime_config, open_project_store_for_write,
    },
    routes::AppState,
    workspace_stores::WorkspaceSearch,
};

const HISTORY_DIR: &str = ".history";
const FIRST_KEPT_SUMMARY: &str = "First kept version.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredVersionFile {
    pub(crate) revision: u32,
    pub(crate) saved_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) restored_from: Option<u32>,
    pub(crate) definition: Value,
}

#[derive(Debug, Deserialize)]
struct VersionDiffQuery {
    from: u32,
    to: u32,
}

// ─── PURE DECISIONS ─────────────────────────────────────────────────────────

fn parse_revision_filename(name: &str) -> Option<u32> {
    (!name.starts_with('.'))
        .then(|| name.strip_suffix(".json")?.parse::<u32>().ok())
        .flatten()
        .filter(|&rev| rev > 0)
}

#[must_use]
pub(crate) fn etag_header(revision: u32) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(val) = HeaderValue::from_str(&format!("\"{revision}\"")) {
        headers.insert(header::ETAG, val);
    }
    headers
}

fn parse_if_match(raw: &str) -> Option<u32> {
    let s = raw.trim();
    let s = s
        .strip_prefix("W/")
        .or_else(|| s.strip_prefix("w/"))
        .unwrap_or(s);
    let s = s
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(s);
    s.parse::<u32>().ok()
}

fn summarize_diff(kind: VersionedEntityKind, entries: &[VersionDiffEntry]) -> String {
    match kind {
        VersionedEntityKind::Agent => summarize_agent_diff(entries),
        VersionedEntityKind::Flow => summarize_flow_diff(entries),
    }
}

fn summary_at(
    kind: VersionedEntityKind,
    asc: &[StoredVersionFile],
    idx: usize,
) -> EntityVersionSummary {
    let item = &asc[idx];
    let summary = if idx == 0 {
        FIRST_KEPT_SUMMARY.to_owned()
    } else {
        summarize_diff(
            kind,
            &diff_definitions(&asc[idx - 1].definition, &item.definition),
        )
    };
    EntityVersionSummary {
        revision: item.revision,
        saved_at_utc_ms: item.saved_at_utc_ms,
        summary,
        restored_from: item.restored_from,
    }
}

fn build_conflict(
    kind: VersionedEntityKind,
    client_rev: Option<u32>,
    asc: &[StoredVersionFile],
) -> ConcurrencyConflictPayload {
    let Some(current) = asc.last() else {
        return ConcurrencyConflictPayload {
            current_revision: 0,
            summary: "No changes.".to_owned(),
            changes: Vec::new(),
        };
    };
    let base = client_rev
        .and_then(|rev| asc.iter().find(|v| v.revision == rev))
        .or_else(|| asc.first())
        .unwrap_or(current);
    let changes = diff_definitions(&base.definition, &current.definition);
    ConcurrencyConflictPayload {
        current_revision: current.revision,
        summary: summarize_diff(kind, &changes),
        changes,
    }
}

// ─── PATHS & FILE STORE ─────────────────────────────────────────────────────

pub(crate) fn global_agent_history_dir(
    data_dir: &Path,
    agent_id: &AgentId,
) -> std::io::Result<PathBuf> {
    Ok(data_dir
        .join("agents")
        .join(HISTORY_DIR)
        .join(validate_safe_agent_id(agent_id)?))
}

pub(crate) fn project_agent_history_dir(
    workspace_root: &Path,
    agent_id: &AgentId,
) -> std::io::Result<PathBuf> {
    let _ = validate_safe_agent_id(agent_id)?;
    WorkspacePaths::of(workspace_root)
        .agent_history_dir(agent_id)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("Invalid agent id '{agent_id}' for history path"),
            )
        })
}

pub(crate) fn agent_history_dir_for(
    data_dir: &Path,
    entry: Option<&WorkspaceListEntry>,
    agent_id: &AgentId,
) -> std::io::Result<PathBuf> {
    match entry {
        Some(ws) => project_agent_history_dir(&ws.root_path, agent_id),
        None => global_agent_history_dir(data_dir, agent_id),
    }
}

pub(crate) fn flow_history_dir(data_dir: &Path, flow_id: &FlowId) -> std::io::Result<PathBuf> {
    Ok(data_dir
        .join("flows")
        .join(HISTORY_DIR)
        .join(validate_safe_flow_id(flow_id)?))
}

pub(crate) fn read_versions_ascending(dir: &Path) -> Vec<StoredVersionFile> {
    let entries = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            tracing::warn!(dir = %dir.display(), error = %err, "failed to read version history dir");
            return Vec::new();
        }
    };
    let mut versions = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_rev) = parse_revision_filename(&entry.file_name().to_string_lossy()) else {
            continue;
        };
        match std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<StoredVersionFile>(&raw).ok())
            .filter(|v| v.revision == file_rev)
        {
            Some(ver) => versions.push(ver),
            None => {
                tracing::warn!(path = %path.display(), "skipping unreadable version history file")
            }
        }
    }
    versions.sort_by_key(|v| v.revision);
    versions
}

#[must_use]
pub(crate) fn current_revision(dir: &Path) -> u32 {
    read_versions_ascending(dir)
        .last()
        .map_or(0, |v| v.revision)
}

#[must_use]
pub(crate) fn flow_current_revision(data_dir: &Path, flow_id: &FlowId) -> u32 {
    flow_history_dir(data_dir, flow_id)
        .map(|dir| current_revision(&dir))
        .unwrap_or(0)
}

pub(crate) async fn record_version(
    dir: &Path,
    definition: Value,
    restored_from: Option<u32>,
) -> std::io::Result<StoredVersionFile> {
    let existing = read_versions_ascending(dir);
    let next_rev = existing.last().map_or(0, |v| v.revision).saturating_add(1);
    let stored = StoredVersionFile {
        revision: next_rev,
        saved_at_utc_ms: now_utc_ms(),
        restored_from,
        definition,
    };
    let pretty = serde_json::to_string_pretty(&stored)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    atomic_write_file(
        &dir.join(format!("{next_rev}.json")),
        &format!("{pretty}\n"),
    )
    .await?;

    let excess = (existing.len() + 1).saturating_sub(MAX_KEPT_VERSIONS as usize);
    for old in existing.iter().take(excess) {
        let old_path = dir.join(format!("{}.json", old.revision));
        if let Err(err) = tokio::fs::remove_file(&old_path).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %old_path.display(), error = %err, "failed to prune old version file");
        }
    }
    Ok(stored)
}

/// Checks `If-Match` against `dir`; returns `Some(409 Response)` on mismatch.
#[must_use]
pub(crate) fn check_if_match_response(
    headers: &HeaderMap,
    dir: &Path,
    kind: VersionedEntityKind,
) -> Option<Response> {
    let client_rev = headers
        .get(header::IF_MATCH)?
        .to_str()
        .ok()
        .and_then(parse_if_match);
    let asc = read_versions_ascending(dir);
    let current_rev = asc.last().map_or(0, |v| v.revision);
    (client_rev != Some(current_rev)).then(|| {
        (
            StatusCode::CONFLICT,
            Json(build_conflict(kind, client_rev, &asc)),
        )
            .into_response()
    })
}

pub(crate) fn check_flow_if_match(
    headers: &HeaderMap,
    data_dir: &Path,
    flow_id: &FlowId,
) -> Result<Option<Response>, DaemonError> {
    let dir = flow_history_dir(data_dir, flow_id).map_err(map_path_err)?;
    Ok(check_if_match_response(
        headers,
        &dir,
        VersionedEntityKind::Flow,
    ))
}

pub(crate) async fn record_project_agent_version(
    workspace_root: &Path,
    profile: &AgentProfile,
    registry: &dyn HarnessRegistry,
    restored_from: Option<u32>,
) -> Result<u32, Spec002ApiError> {
    let dir = project_agent_history_dir(workspace_root, &profile.id)
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    let def_val = match export_agent_config_file(profile, registry) {
        Some(cfg) => serde_json::to_value(&cfg),
        None => serde_json::to_value(profile),
    }
    .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    record_version(&dir, def_val, restored_from)
        .await
        .map(|s| s.revision)
        .map_err(|e| Spec002ApiError::internal(e.to_string()))
}

// ─── ROUTER & HANDLERS ──────────────────────────────────────────────────────

/// The sub-router of the history and recovery routes (nested under `/api`).
pub fn history_router() -> Router<AppState> {
    Router::new()
        .route(
            "/agents/{id}/versions",
            get(
                |State(s): State<AppState>, AxumPath(id): AxumPath<String>| async move {
                    list_versions_for(&s, VersionedEntityKind::Agent, id).await
                },
            ),
        )
        .route(
            "/agents/{id}/versions/diff",
            get(
                |State(s): State<AppState>,
                 AxumPath(id): AxumPath<String>,
                 Query(q): Query<VersionDiffQuery>| async move {
                    diff_versions_for(&s, VersionedEntityKind::Agent, id, q).await
                },
            ),
        )
        .route(
            "/agents/{id}/versions/{revision}",
            get(
                |State(s): State<AppState>, AxumPath((id, r)): AxumPath<(String, u32)>| async move {
                    get_version_for(&s, VersionedEntityKind::Agent, id, r).await
                },
            ),
        )
        .route(
            "/agents/{id}/versions/{revision}/restore",
            post(restore_agent_version),
        )
        .route(
            "/flows/{id}/versions",
            get(
                |State(s): State<AppState>, AxumPath(id): AxumPath<String>| async move {
                    list_versions_for(&s, VersionedEntityKind::Flow, id).await
                },
            ),
        )
        .route(
            "/flows/{id}/versions/diff",
            get(
                |State(s): State<AppState>,
                 AxumPath(id): AxumPath<String>,
                 Query(q): Query<VersionDiffQuery>| async move {
                    diff_versions_for(&s, VersionedEntityKind::Flow, id, q).await
                },
            ),
        )
        .route(
            "/flows/{id}/versions/{revision}",
            get(
                |State(s): State<AppState>, AxumPath((id, r)): AxumPath<(String, u32)>| async move {
                    get_version_for(&s, VersionedEntityKind::Flow, id, r).await
                },
            ),
        )
        .route(
            "/flows/{id}/versions/{revision}/restore",
            post(restore_flow_version),
        )
}

fn map_path_err(err: std::io::Error) -> DaemonError {
    if err.kind() == std::io::ErrorKind::InvalidInput {
        DaemonError::BadRequest(err.to_string())
    } else {
        DaemonError::Io(err)
    }
}

async fn resolve_history_readonly(
    state: &AppState,
    kind: VersionedEntityKind,
    id: String,
) -> Result<PathBuf, DaemonError> {
    match kind {
        VersionedEntityKind::Agent => {
            let agent_id = AgentId::new(id);
            let _ = validate_safe_agent_id(&agent_id).map_err(map_path_err)?;
            let found = find_agent_location(state, &agent_id, false)
                .await
                .map_err(|e| DaemonError::Internal(e.0.detail))?;
            let WorkspaceSearch::Found((entry_opt, _)) = found else {
                return Err(DaemonError::NotFound(format!(
                    "Agent '{agent_id}' not found"
                )));
            };
            agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &agent_id)
                .map_err(map_path_err)
        }
        VersionedEntityKind::Flow => {
            let flow_id = FlowId::new(id);
            let dir = flow_history_dir(&state.data_dir, &flow_id).map_err(map_path_err)?;
            if state.db.get_flow(&flow_id).await?.is_none() {
                return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
            }
            Ok(dir)
        }
    }
}

fn get_version_detail(
    kind: VersionedEntityKind,
    dir: &Path,
    revision: u32,
) -> Option<EntityVersionDetail> {
    let asc = read_versions_ascending(dir);
    let idx = asc.iter().position(|v| v.revision == revision)?;
    Some(EntityVersionDetail {
        version: summary_at(kind, &asc, idx),
        definition: asc[idx].definition.clone(),
    })
}

async fn list_versions_for(
    state: &AppState,
    kind: VersionedEntityKind,
    id: String,
) -> Result<Json<Vec<EntityVersionSummary>>, DaemonError> {
    let dir = resolve_history_readonly(state, kind, id).await?;
    let asc = read_versions_ascending(&dir);
    Ok(Json(
        (0..asc.len())
            .rev()
            .map(|i| summary_at(kind, &asc, i))
            .collect(),
    ))
}

async fn get_version_for(
    state: &AppState,
    kind: VersionedEntityKind,
    id: String,
    rev: u32,
) -> Result<Json<EntityVersionDetail>, DaemonError> {
    let dir = resolve_history_readonly(state, kind, id).await?;
    get_version_detail(kind, &dir, rev)
        .map(Json)
        .ok_or_else(|| DaemonError::NotFound(format!("version {rev} not found")))
}

async fn diff_versions_for(
    state: &AppState,
    kind: VersionedEntityKind,
    id: String,
    q: VersionDiffQuery,
) -> Result<Json<VersionDiffResponse>, DaemonError> {
    let dir = resolve_history_readonly(state, kind, id).await?;
    let asc = read_versions_ascending(&dir);
    let from_v = asc
        .iter()
        .find(|v| v.revision == q.from)
        .ok_or_else(|| DaemonError::NotFound(format!("version {} not found", q.from)))?;
    let to_v = asc
        .iter()
        .find(|v| v.revision == q.to)
        .ok_or_else(|| DaemonError::NotFound(format!("version {} not found", q.to)))?;
    Ok(Json(VersionDiffResponse {
        from: q.from,
        to: q.to,
        entries: diff_definitions(&from_v.definition, &to_v.definition),
    }))
}

async fn restore_agent_version(
    State(state): State<AppState>,
    AxumPath((id, revision)): AxumPath<(String, u32)>,
) -> Result<(HeaderMap, Json<EntityVersionDetail>), Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let _ = validate_safe_agent_id(&agent_id)
        .map_err(|e| Spec002ApiError::bad_request(e.to_string()))?;
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let dir = agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &existing.id)
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    let asc = read_versions_ascending(&dir);
    let target = asc
        .iter()
        .find(|v| v.revision == revision)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Version {revision} not found")))?;
    ensure_no_secret(&target.definition)?;

    let now = now_utc_ms().max(existing.created_at_utc_ms.saturating_add(1));
    let mut restored =
        if let Ok(mut cfg) = serde_json::from_value::<AgentConfigFile>(target.definition.clone()) {
            cfg.agent_id = existing.id.clone();
            agent_profile_from_config_file(&cfg, state.harness_registry.as_ref(), now)
                .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?
        } else {
            serde_json::from_value::<AgentProfile>(target.definition.clone()).map_err(|err| {
                Spec002ApiError::unprocessable(
                    format!("Invalid stored agent definition: {err}"),
                    Vec::new(),
                )
            })?
        };
    restored.id = existing.id.clone();
    restored.project_id = existing.project_id.clone();
    restored.avatar_cas_hash = existing.avatar_cas_hash.clone();
    restored.created_at_utc_ms = existing.created_at_utc_ms;
    restored.updated_at_utc_ms = now;
    if let (Some(prev), Some(next)) = (existing.ui_meta.as_ref(), restored.ui_meta.as_mut()) {
        next.avatar_file = prev.avatar_file.clone();
        next.archived = prev.archived;
        next.quota_windows = prev.quota_windows.clone();
    }

    let harnesses = build_harness_overviews(
        state.harness_registry.descriptors(),
        state.detection_cache.get().await,
    );
    let mut errors = validate_agent_profile_fields(
        &restored.name,
        &restored.role,
        &restored.runtime,
        &restored.output_contract,
        &harnesses,
    );
    append_agent_security_errors(
        &restored,
        &restored.runtime,
        restored.ui_meta.as_ref(),
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(agent_validation_error(errors));
    }
    restored.runtime = normalize_runtime_config(restored.runtime);

    let new_rev = match entry_opt {
        Some(entry) => {
            let store = open_project_store_for_write(&state, &entry.root_path).await?;
            let saved = store.db().update_agent(&restored).await?.ok_or_else(|| {
                Spec002ApiError::not_found(format!("Agent '{agent_id}' not found"))
            })?;
            record_project_agent_version(
                &entry.root_path,
                &saved,
                state.harness_registry.as_ref(),
                Some(revision),
            )
            .await?
        }
        None => {
            persist_global_agent_profile_with_history(
                &state.db,
                &state.data_dir,
                &restored,
                state.harness_registry.as_ref(),
                true,
                Some(revision),
            )
            .await?
            .1
        }
    };
    let detail = get_version_detail(VersionedEntityKind::Agent, &dir, new_rev)
        .ok_or_else(|| Spec002ApiError::internal("Restored version missing after write"))?;
    Ok((etag_header(new_rev), Json(detail)))
}

async fn restore_flow_version(
    State(state): State<AppState>,
    AxumPath((id, revision)): AxumPath<(String, u32)>,
) -> Result<(HeaderMap, Json<EntityVersionDetail>), DaemonError> {
    let flow_id = FlowId::new(id);
    let dir = flow_history_dir(&state.data_dir, &flow_id).map_err(map_path_err)?;
    if state.db.get_flow(&flow_id).await?.is_none() {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    }
    let asc = read_versions_ascending(&dir);
    let target = asc
        .iter()
        .find(|v| v.revision == revision)
        .ok_or_else(|| DaemonError::NotFound(format!("version {revision} not found")))?;
    let graph = compile_restored_flow_config(&flow_id, target.definition.clone())?;
    let new_rev =
        persist_flow_file_first_with_history(&state.db, &state.data_dir, &graph, Some(revision))
            .await?;
    let detail = get_version_detail(VersionedEntityKind::Flow, &dir, new_rev)
        .ok_or_else(|| DaemonError::Internal("Restored version missing after write".to_owned()))?;
    Ok((etag_header(new_rev), Json(detail)))
}

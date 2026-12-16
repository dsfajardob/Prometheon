//! Edit history of definitions (FTR-VERSIONS): earlier versions as files beside the definition
//! they belong to, and the routes that read, diff, and restore them. No table (hard constraint 8,
//! decision D-060; see `flow_contracts::versions`).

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
    EntityVersionSummary, FlowId, MAX_KEPT_VERSIONS, VersionDiffResponse, VersionedEntityKind,
    WorkspacePaths, now_utc_ms,
};
use flow_engine::version_diff::{diff_definitions, summarize_agent_diff, summarize_flow_diff};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    agent_configs::{agent_profile_from_config_file, validate_safe_agent_id},
    definitions::{atomic_write_file, ensure_no_secret},
    error::{DaemonError, Spec002ApiError},
    flow_configs::{compile_restored_flow_config, persist_flow_file_first, validate_safe_flow_id},
    projects_db::WorkspaceListEntry,
    projects_routes::{find_agent_location, save_agent},
    routes::AppState,
    workspace_stores::WorkspaceSearch,
};

const HISTORY_DIR: &str = ".history";
static DEFINITION_WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn lock_definition_writes() -> tokio::sync::MutexGuard<'static, ()> {
    DEFINITION_WRITE_LOCK.lock().await
}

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

#[must_use]
pub(crate) fn etag_header(revision: u32) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(val) = HeaderValue::from_str(&format!("\"{revision}\"")) {
        headers.insert(header::ETAG, val);
    }
    headers
}

fn summary_at(
    kind: VersionedEntityKind,
    asc: &[StoredVersionFile],
    idx: usize,
) -> EntityVersionSummary {
    let item = &asc[idx];
    let summary = if idx == 0 {
        "First kept version.".to_owned()
    } else {
        let d = diff_definitions(&asc[idx - 1].definition, &item.definition);
        match kind {
            VersionedEntityKind::Agent => summarize_agent_diff(&d),
            VersionedEntityKind::Flow => summarize_flow_diff(&d),
        }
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
    client_rev: u32,
    asc: &[StoredVersionFile],
) -> ConcurrencyConflictPayload {
    let Some(current) = asc.last() else {
        return ConcurrencyConflictPayload {
            current_revision: 0,
            summary: "No changes.".to_owned(),
            changes: Vec::new(),
        };
    };
    let base = asc
        .iter()
        .find(|v| v.revision == client_rev)
        .or_else(|| asc.first())
        .unwrap_or(current);
    let changes = diff_definitions(&base.definition, &current.definition);
    ConcurrencyConflictPayload {
        current_revision: current.revision,
        summary: match kind {
            VersionedEntityKind::Agent => summarize_agent_diff(&changes),
            VersionedEntityKind::Flow => summarize_flow_diff(&changes),
        },
        changes,
    }
}

pub(crate) fn agent_history_dir_for(
    data_dir: &Path,
    entry: Option<&WorkspaceListEntry>,
    agent_id: &AgentId,
) -> std::io::Result<PathBuf> {
    let safe = validate_safe_agent_id(agent_id)?;
    match entry {
        Some(ws) => WorkspacePaths::of(&ws.root_path)
            .agent_history_dir(agent_id)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("Invalid agent id '{agent_id}'"),
                )
            }),
        None => Ok(data_dir.join("agents").join(HISTORY_DIR).join(safe)),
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
        Err(err) => {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(dir = %dir.display(), error = %err, "failed to read version history dir");
            }
            return Vec::new();
        }
    };
    let mut versions: Vec<StoredVersionFile> = entries
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|entry| {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            let file_rev = (!s.starts_with('.'))
                .then(|| s.strip_suffix(".json")?.parse::<u32>().ok())
                .flatten()
                .filter(|&rev| rev > 0)?;
            let parsed = std::fs::read_to_string(entry.path())
                .ok()
                .and_then(|raw| serde_json::from_str::<StoredVersionFile>(&raw).ok())
                .filter(|v| v.revision == file_rev);
            if parsed.is_none() {
                tracing::warn!(path = %entry.path().display(), "skipping unreadable version file");
            }
            parsed
        })
        .collect();
    versions.sort_by_key(|v| v.revision);
    versions
}

#[must_use]
pub(crate) fn current_revision(dir: &Path) -> u32 {
    read_versions_ascending(dir)
        .last()
        .map_or(0, |v| v.revision)
}

pub(crate) async fn record_version_best_effort(
    dir: std::io::Result<PathBuf>,
    definition: Result<Value, serde_json::Error>,
    restored_from: Option<u32>,
) -> u32 {
    let Ok(dir) =
        dir.inspect_err(|err| tracing::warn!(error = %err, "history path error after save"))
    else {
        return 0;
    };
    let existing = read_versions_ascending(&dir);
    let latest_rev = existing.last().map_or(0, |v| v.revision);
    let Ok(definition) = definition.inspect_err(
        |err| tracing::warn!(dir = %dir.display(), error = %err, "version encode failed"),
    ) else {
        return latest_rev;
    };
    if restored_from.is_none() && existing.last().is_some_and(|v| v.definition == definition) {
        return latest_rev;
    }
    let next_rev = latest_rev.saturating_add(1);
    let stored = StoredVersionFile {
        revision: next_rev,
        saved_at_utc_ms: now_utc_ms(),
        restored_from,
        definition,
    };
    let Ok(pretty) = serde_json::to_string_pretty(&stored) else {
        return latest_rev;
    };
    if let Err(err) = atomic_write_file(
        &dir.join(format!("{next_rev}.json")),
        &format!("{pretty}\n"),
    )
    .await
    {
        tracing::warn!(dir = %dir.display(), error = %err, "version write failed after save");
        return latest_rev;
    }
    let excess = (existing.len() + 1).saturating_sub(MAX_KEPT_VERSIONS as usize);
    for old in existing.iter().take(excess) {
        let old_path = dir.join(format!("{}.json", old.revision));
        if let Err(err) = tokio::fs::remove_file(&old_path).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %old_path.display(), error = %err, "failed to prune old version");
        }
    }
    next_rev
}

/// Checks `If-Match` against `dir`; returns `Some(400/409 Response)` on malformed header or mismatch.
#[must_use]
pub(crate) fn check_if_match_response(
    headers: &HeaderMap,
    dir: &Path,
    kind: VersionedEntityKind,
) -> Option<Response> {
    let raw = headers.get(header::IF_MATCH)?.to_str().ok().map(str::trim);
    if raw == Some("*") {
        return None;
    }
    let Some(client_rev) = raw.and_then(|s| {
        let s = s
            .strip_prefix("W/")
            .or_else(|| s.strip_prefix("w/"))
            .unwrap_or(s);
        s.strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(s)
            .parse::<u32>()
            .ok()
    }) else {
        return Some(
            DaemonError::BadRequest(
                "Invalid If-Match header: expected a revision number or *".to_owned(),
            )
            .into_response(),
        );
    };
    let asc = read_versions_ascending(dir);
    (client_rev != asc.last().map_or(0, |v| v.revision)).then(|| {
        (
            StatusCode::CONFLICT,
            Json(build_conflict(kind, client_rev, &asc)),
        )
            .into_response()
    })
}

fn kind_routes(kind: VersionedEntityKind, p: &str) -> Router<AppState> {
    Router::new()
        .route(
            &format!("/{p}/{{id}}/versions"),
            get(move |State(s): State<AppState>, AxumPath(id): AxumPath<String>| async move {
                let asc = read_versions_ascending(&resolve_history_readonly(&s, kind, id).await?);
                Ok::<_, DaemonError>(Json((0..asc.len()).rev().map(|i| summary_at(kind, &asc, i)).collect::<Vec<_>>()))
            }),
        )
        .route(
            &format!("/{p}/{{id}}/versions/diff"),
            get(move |State(s): State<AppState>, AxumPath(id): AxumPath<String>, Query(q): Query<VersionDiffQuery>| async move {
                let asc = read_versions_ascending(&resolve_history_readonly(&s, kind, id).await?);
                let find = |rev| asc.iter().find(|v| v.revision == rev).ok_or_else(|| DaemonError::NotFound(format!("version {rev} not found")));
                Ok::<_, DaemonError>(Json(VersionDiffResponse {
                    from: q.from,
                    to: q.to,
                    entries: diff_definitions(&find(q.from)?.definition, &find(q.to)?.definition),
                }))
            }),
        )
        .route(
            &format!("/{p}/{{id}}/versions/{{revision}}"),
            get(move |State(s): State<AppState>, AxumPath((id, rev)): AxumPath<(String, u32)>| async move {
                let dir = resolve_history_readonly(&s, kind, id).await?;
                get_version_detail(kind, &dir, rev)
                    .map(Json)
                    .ok_or_else(|| DaemonError::NotFound(format!("version {rev} not found")))
            }),
        )
        .route(
            &format!("/{p}/{{id}}/versions/{{revision}}/restore"),
            post(move |State(s): State<AppState>, AxumPath((id, r)): AxumPath<(String, u32)>| async move {
                match kind {
                    VersionedEntityKind::Agent => restore_agent_version(s, id, r).await.into_response(),
                    VersionedEntityKind::Flow => restore_flow_version(s, id, r).await.into_response(),
                }
            }),
        )
}

/// The sub-router of the history and recovery routes (nested under `/api`).
pub fn history_router() -> Router<AppState> {
    kind_routes(VersionedEntityKind::Agent, "agents")
        .merge(kind_routes(VersionedEntityKind::Flow, "flows"))
}

pub(crate) fn map_path_err(err: std::io::Error) -> DaemonError {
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
    rev: u32,
) -> Option<EntityVersionDetail> {
    let asc = read_versions_ascending(dir);
    let idx = asc.iter().position(|v| v.revision == rev)?;
    Some(EntityVersionDetail {
        version: summary_at(kind, &asc, idx),
        definition: asc[idx].definition.clone(),
    })
}

fn stored_version(dir: &Path, rev: u32) -> Option<StoredVersionFile> {
    read_versions_ascending(dir)
        .into_iter()
        .find(|v| v.revision == rev)
}

async fn restore_agent_version(
    state: AppState,
    id: String,
    revision: u32,
) -> Result<(HeaderMap, Json<EntityVersionDetail>), Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let agent_id = AgentId::new(id);
    let _ = validate_safe_agent_id(&agent_id)
        .map_err(|e| Spec002ApiError::bad_request(e.to_string()))?;
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let dir = agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &existing.id)
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    let target = stored_version(&dir, revision)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Version {revision} not found")))?;
    ensure_no_secret(&target.definition)?;

    let now = now_utc_ms().max(existing.created_at_utc_ms.saturating_add(1));
    let mut restored =
        if let Ok(mut cfg) = serde_json::from_value::<AgentConfigFile>(target.definition.clone()) {
            cfg.agent_id = existing.id.clone();
            agent_profile_from_config_file(&cfg, state.harness_registry.as_ref(), now)
                .map_err(|m| Spec002ApiError::unprocessable(m, Vec::new()))?
        } else {
            serde_json::from_value::<AgentProfile>(target.definition).map_err(|err| {
                Spec002ApiError::unprocessable(format!("Invalid stored agent: {err}"), Vec::new())
            })?
        };
    restored.id = existing.id;
    restored.project_id = existing.project_id;
    restored.avatar_cas_hash = existing.avatar_cas_hash;
    restored.created_at_utc_ms = existing.created_at_utc_ms;
    restored.updated_at_utc_ms = now;
    restored.ui_meta = match (existing.ui_meta, restored.ui_meta) {
        (Some(prev), Some(mut next)) => {
            next.avatar_file = prev.avatar_file;
            next.archived = prev.archived;
            next.quota_windows = prev.quota_windows;
            Some(next)
        }
        (Some(prev), None) => Some(prev),
        (None, next) => next,
    };

    let (_, new_rev) =
        save_agent(&state, entry_opt.as_ref(), restored, true, Some(revision)).await?;
    let detail = get_version_detail(VersionedEntityKind::Agent, &dir, new_rev)
        .ok_or_else(|| Spec002ApiError::internal("Restored version missing after write"))?;
    Ok((etag_header(new_rev), Json(detail)))
}

async fn restore_flow_version(
    state: AppState,
    id: String,
    revision: u32,
) -> Result<(HeaderMap, Json<EntityVersionDetail>), DaemonError> {
    let _write_guard = lock_definition_writes().await;
    let flow_id = FlowId::new(id);
    let dir = flow_history_dir(&state.data_dir, &flow_id).map_err(map_path_err)?;
    if state.db.get_flow(&flow_id).await?.is_none() {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    }
    let target = stored_version(&dir, revision)
        .ok_or_else(|| DaemonError::NotFound(format!("version {revision} not found")))?;
    let graph = compile_restored_flow_config(&flow_id, target.definition)?;
    let new_rev =
        persist_flow_file_first(&state.db, &state.data_dir, &graph, Some(revision)).await?;
    let detail = get_version_detail(VersionedEntityKind::Flow, &dir, new_rev)
        .ok_or_else(|| DaemonError::Internal("Restored version missing after write".to_owned()))?;
    Ok((etag_header(new_rev), Json(detail)))
}

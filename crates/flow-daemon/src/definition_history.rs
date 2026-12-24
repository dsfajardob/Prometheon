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
    EntityVersionSummary, FieldValidationError, FlowId, MAX_KEPT_VERSIONS, NodeId, PromptTarget,
    VersionDiffResponse, VersionOrigin, VersionedEntityKind, WorkspacePaths, now_utc_ms,
};
use flow_engine::{
    prompt_history::prompt_history,
    version_diff::{diff_definitions, summarize_agent_diff, summarize_flow_diff},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    agent_configs::{agent_profile_from_config_file, validate_safe_agent_id},
    definitions::{atomic_write_file, ensure_no_secret},
    error::{DaemonError, Spec002ApiError},
    flow_configs::{
        FlowFileSource, compile_restored_flow_config, persist_flow_file_with_settings,
        validate_safe_flow_id,
    },
    projects_db::WorkspaceListEntry,
    projects_routes::{find_agent_location, locked_agent_runtime, save_agent},
    routes::AppState,
    workspace_stores::WorkspaceSearch,
};

pub(crate) const HISTORY_DIR: &str = ".history";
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) builder_chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) origin: Option<VersionOrigin>,
    pub(crate) definition: Value,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PromptTargetKind {
    AgentSystemPrompt,
    AgentMainPrompt,
    FlowNodeTask,
}

/// `GET .../versions?prompt_target=<kind>[&node_id=<id>]` serves the prompt history of the
/// definition named in the path.
#[derive(Debug, Deserialize)]
struct VersionListQuery {
    prompt_target: Option<PromptTargetKind>,
    node_id: Option<NodeId>,
}

#[derive(Debug, Deserialize)]
struct VersionDiffQuery {
    from: u32,
    to: u32,
}

#[must_use]
pub(crate) fn etag_header(rev: u32) -> HeaderMap {
    HeaderValue::from_str(&format!("\"{rev}\""))
        .map(|v| HeaderMap::from_iter([(header::ETAG, v)]))
        .unwrap_or_default()
}

pub(crate) fn summary_at(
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
        origin: item.origin.clone(),
        prompt_change: None,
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
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid agent id")
            }),
        None => Ok(data_dir.join("agents").join(HISTORY_DIR).join(safe)),
    }
}

pub(crate) fn flow_history_dir(data_dir: &Path, flow_id: &FlowId) -> std::io::Result<PathBuf> {
    let safe = validate_safe_flow_id(flow_id)?;
    Ok(data_dir.join("flows").join(HISTORY_DIR).join(safe))
}

pub(crate) fn read_versions_ascending(dir: &Path) -> Vec<StoredVersionFile> {
    let Ok(entries) = std::fs::read_dir(dir).inspect_err(|err| {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(dir = %dir.display(), error = %err, "failed to read history dir");
        }
    }) else {
        return Vec::new();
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
    record_version_with_provenance(dir, definition, restored_from, None).await
}

pub(crate) async fn record_version_with_provenance(
    dir: std::io::Result<PathBuf>,
    definition: Result<Value, serde_json::Error>,
    restored_from: Option<u32>,
    builder_chat_id: Option<&str>,
) -> u32 {
    record_version_with_origin(dir, definition, restored_from, builder_chat_id, None).await
}

/// Records a version labelled with `origin`; a save that names none is a restore when it
/// restores a revision and a manual edit otherwise.
pub(crate) async fn record_version_with_origin(
    dir: std::io::Result<PathBuf>,
    definition: Result<Value, serde_json::Error>,
    restored_from: Option<u32>,
    builder_chat_id: Option<&str>,
    origin: Option<VersionOrigin>,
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
    if restored_from.is_none()
        && builder_chat_id.is_none()
        && existing.last().is_some_and(|v| v.definition == definition)
    {
        return latest_rev;
    }
    let next_rev = latest_rev.saturating_add(1);
    let Ok(pretty) = serde_json::to_string_pretty(&StoredVersionFile {
        revision: next_rev,
        saved_at_utc_ms: now_utc_ms(),
        restored_from,
        builder_chat_id: builder_chat_id.map(str::to_owned),
        origin: Some(origin.unwrap_or(if restored_from.is_some() {
            VersionOrigin::Restore
        } else {
            VersionOrigin::ManualEdit
        })),
        definition,
    }) else {
        return latest_rev;
    };
    let path = dir.join(format!("{next_rev}.json"));
    if let Err(err) = atomic_write_file(&path, &format!("{pretty}\n")).await {
        tracing::warn!(dir = %dir.display(), error = %err, "version write failed after save");
        return latest_rev;
    }
    for old in existing
        .iter()
        .take((existing.len() + 1).saturating_sub(MAX_KEPT_VERSIONS as usize))
    {
        let old_path = dir.join(format!("{}.json", old.revision));
        if let Err(err) = tokio::fs::remove_file(&old_path).await
            && err.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %old_path.display(), error = %err, "failed to prune old version");
        }
    }
    next_rev
}

/// The 422 field error for an origin a save sent from outside may not name. A generic save is a
/// manual edit (it names none or `manual_edit`); an experiment's version is written only by the
/// Prompt Lab's adopt route, a restore only by the restore route, an original only by the first
/// save of a definition without history, and an accepted proposal only by the Prompt Lab's accept
/// route.
#[must_use]
pub(crate) fn wire_origin_error(origin: Option<&VersionOrigin>) -> Option<FieldValidationError> {
    match origin {
        None | Some(VersionOrigin::ManualEdit) => None,
        Some(
            VersionOrigin::LabExperiment { .. }
            | VersionOrigin::AcceptedProposal { .. }
            | VersionOrigin::Restore
            | VersionOrigin::Original,
        ) => Some(FieldValidationError {
            field: "origin".to_owned(),
            code: "invalid_origin".to_owned(),
            message: "A save may name only manual_edit; the other origins are recorded by their own routes".to_owned(),
        }),
    }
}

/// Whether the history in `dir` holds no version yet: the definition was never saved (a shipped
/// or plugin definition), or its history path is unusable (then nothing is recorded either).
#[must_use]
pub(crate) fn history_is_empty(dir: &std::io::Result<PathBuf>) -> bool {
    dir.as_ref()
        .is_ok_and(|dir| read_versions_ascending(dir).is_empty())
}

/// Records `before`, the definition as it was before its first saved change, as the
/// [`VersionOrigin::Original`] version, so the text it had stays restorable. Call it only when
/// [`history_is_empty`] said so, before recording the write itself.
pub(crate) async fn record_original(
    dir: &std::io::Result<PathBuf>,
    before: Result<Value, serde_json::Error>,
) {
    if let Ok(dir) = dir {
        let _ = record_version_with_origin(
            Ok(dir.clone()),
            before,
            None,
            None,
            Some(VersionOrigin::Original),
        )
        .await;
    }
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

/// The sub-router of the history and recovery routes (nested under `/api`).
pub fn history_router() -> Router<AppState> {
    Router::new()
        .route("/agents/{id}/versions", get(list_versions::<false>))
        .route("/agents/{id}/versions/diff", get(diff_versions::<false>))
        .route(
            "/agents/{id}/versions/{revision}",
            get(get_version::<false>),
        )
        .route(
            "/agents/{id}/versions/{revision}/restore",
            post(restore_agent_version),
        )
        .route("/flows/{id}/versions", get(list_versions::<true>))
        .route("/flows/{id}/versions/diff", get(diff_versions::<true>))
        .route("/flows/{id}/versions/{revision}", get(get_version::<true>))
        .route(
            "/flows/{id}/versions/{revision}/restore",
            post(restore_flow_version),
        )
        .merge(crate::definition_trash::trash_router())
}

async fn load_versions<const IS_FLOW: bool>(
    state: &AppState,
    id: String,
) -> Result<(VersionedEntityKind, Vec<StoredVersionFile>), DaemonError> {
    let (dir, kind) = if IS_FLOW {
        let flow_id = FlowId::new(id);
        let dir = flow_history_dir(&state.data_dir, &flow_id).map_err(map_path_err)?;
        if state.db.get_flow(&flow_id).await?.is_none() {
            return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
        }
        (dir, VersionedEntityKind::Flow)
    } else {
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
        let dir = agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &agent_id)
            .map_err(map_path_err)?;
        (dir, VersionedEntityKind::Agent)
    };
    Ok((kind, read_versions_ascending(&dir)))
}

async fn list_versions<const IS_FLOW: bool>(
    State(s): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<VersionListQuery>,
) -> Result<Json<Vec<EntityVersionSummary>>, DaemonError> {
    let target = match (q.prompt_target, IS_FLOW) {
        (None, _) => None,
        (Some(PromptTargetKind::AgentSystemPrompt), false) => {
            Some(PromptTarget::AgentSystemPrompt {
                agent_id: AgentId::new(id.clone()),
            })
        }
        (Some(PromptTargetKind::AgentMainPrompt), false) => Some(PromptTarget::AgentMainPrompt {
            agent_id: AgentId::new(id.clone()),
        }),
        (Some(PromptTargetKind::FlowNodeTask), true) => Some(PromptTarget::FlowNodeTask {
            flow_id: FlowId::new(id.clone()),
            node_id: q.node_id.ok_or_else(|| {
                DaemonError::BadRequest("flow_node_task needs a node_id".to_owned())
            })?,
        }),
        (Some(PromptTargetKind::AgentSystemPrompt | PromptTargetKind::AgentMainPrompt), true)
        | (Some(PromptTargetKind::FlowNodeTask), false) => {
            return Err(DaemonError::BadRequest(
                "This prompt target belongs to another kind of definition".to_owned(),
            ));
        }
    };
    let (kind, asc) = load_versions::<IS_FLOW>(&s, id).await?;
    let versions: Vec<_> = (0..asc.len())
        .map(|i| (summary_at(kind, &asc, i), &asc[i].definition))
        .collect();
    Ok(Json(match target {
        Some(target) => prompt_history(&versions, &target),
        None => versions.into_iter().rev().map(|(v, _)| v).collect(),
    }))
}

async fn diff_versions<const IS_FLOW: bool>(
    State(s): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<VersionDiffQuery>,
) -> Result<Json<VersionDiffResponse>, DaemonError> {
    let (_, asc) = load_versions::<IS_FLOW>(&s, id).await?;
    let find = |rev| {
        asc.iter()
            .find(|v| v.revision == rev)
            .ok_or_else(|| DaemonError::NotFound(format!("version {rev} not found")))
    };
    Ok(Json(VersionDiffResponse {
        from: q.from,
        to: q.to,
        entries: diff_definitions(&find(q.from)?.definition, &find(q.to)?.definition),
    }))
}

async fn get_version<const IS_FLOW: bool>(
    State(s): State<AppState>,
    AxumPath((id, rev)): AxumPath<(String, u32)>,
) -> Result<Json<EntityVersionDetail>, DaemonError> {
    let (kind, asc) = load_versions::<IS_FLOW>(&s, id).await?;
    detail_at(kind, &asc, rev)
        .map(Json)
        .ok_or_else(|| DaemonError::NotFound(format!("version {rev} not found")))
}

pub(crate) fn map_path_err(err: std::io::Error) -> DaemonError {
    if err.kind() == std::io::ErrorKind::InvalidInput {
        DaemonError::BadRequest(err.to_string())
    } else {
        DaemonError::Io(err)
    }
}

pub(crate) fn detail_at(
    kind: VersionedEntityKind,
    asc: &[StoredVersionFile],
    rev: u32,
) -> Option<EntityVersionDetail> {
    let idx = asc.iter().position(|v| v.revision == rev)?;
    Some(EntityVersionDetail {
        version: summary_at(kind, asc, idx),
        definition: asc[idx].definition.clone(),
    })
}

pub(crate) fn stored_version(dir: &Path, rev: u32) -> Option<StoredVersionFile> {
    read_versions_ascending(dir)
        .into_iter()
        .find(|v| v.revision == rev)
}

/// The `definition_version` that revision `rev` of the global agent `agent_id` recorded: the
/// file a restore of it writes carries it (as a flow restore carries its revision's), not the
/// current file's. None when the revision recorded none.
pub(crate) fn restored_agent_version(
    data_dir: &Path,
    agent_id: &AgentId,
    rev: u32,
) -> Option<std::num::NonZeroU32> {
    let dir = agent_history_dir_for(data_dir, None, agent_id).ok()?;
    let mut target = stored_version(&dir, rev)?;
    let version = target.definition.get_mut("definition_version")?.take();
    flow_contracts::deserialize_definition_version(version)
        .ok()
        .flatten()
}

/// Restores a version as a new one. With `If-Match`, a definition saved since that revision is
/// answered 409 and nothing is restored (an Undo never drops a later edit).
async fn restore_agent_version(
    State(state): State<AppState>,
    AxumPath((id, revision)): AxumPath<(String, u32)>,
    headers: HeaderMap,
) -> Result<Response, Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let agent_id = AgentId::new(id);
    let _ = validate_safe_agent_id(&agent_id)
        .map_err(|e| Spec002ApiError::bad_request(e.to_string()))?;
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let dir = agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &existing.id)
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    if let Some(conflict) = check_if_match_response(&headers, &dir, VersionedEntityKind::Agent) {
        return Ok(conflict);
    }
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
    restored.runtime = locked_agent_runtime(&existing.runtime, restored.runtime)?;
    restored.id = existing.id;
    restored.project_id = existing.project_id;
    restored.avatar_cas_hash = existing.avatar_cas_hash;
    restored.created_at_utc_ms = existing.created_at_utc_ms;
    restored.updated_at_utc_ms = now;
    if let Some(prev) = existing.ui_meta {
        let mut next = restored.ui_meta.unwrap_or_else(|| prev.clone());
        next.avatar_file = prev.avatar_file;
        next.archived = prev.archived;
        next.quota_windows = prev.quota_windows;
        restored.ui_meta = Some(next);
    }

    let (_, new_rev) = save_agent(
        &state,
        entry_opt.as_ref(),
        restored,
        true,
        Some(revision),
        None,
    )
    .await?;
    let detail = detail_at(
        VersionedEntityKind::Agent,
        &read_versions_ascending(&dir),
        new_rev,
    )
    .ok_or_else(|| Spec002ApiError::internal("Restored version missing after write"))?;
    Ok((etag_header(new_rev), Json(detail)).into_response())
}

/// [`restore_agent_version`] for a flow.
async fn restore_flow_version(
    State(state): State<AppState>,
    AxumPath((id, revision)): AxumPath<(String, u32)>,
    headers: HeaderMap,
) -> Result<Response, DaemonError> {
    let _write_guard = lock_definition_writes().await;
    let flow_id = FlowId::new(id);
    let dir = flow_history_dir(&state.data_dir, &flow_id).map_err(map_path_err)?;
    if state.db.get_flow(&flow_id).await?.is_none() {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    }
    if let Some(conflict) = check_if_match_response(&headers, &dir, VersionedEntityKind::Flow) {
        return Ok(conflict);
    }
    let target = stored_version(&dir, revision)
        .ok_or_else(|| DaemonError::NotFound(format!("version {revision} not found")))?;
    let (config, graph) = compile_restored_flow_config(&flow_id, target.definition)?;
    // Every setting comes back as the version had it, not only the YOLO part its graph carries,
    // and so does the version's appetite policy.
    let new_rev = persist_flow_file_with_settings(
        &state.db,
        &state.data_dir,
        &graph,
        Some(revision),
        Some(FlowFileSource::of(&config)),
        None,
    )
    .await?;
    let detail = detail_at(
        VersionedEntityKind::Flow,
        &read_versions_ascending(&dir),
        new_rev,
    )
    .ok_or_else(|| DaemonError::Internal("Restored version missing after write".to_owned()))?;
    Ok((etag_header(new_rev), Json(detail)).into_response())
}

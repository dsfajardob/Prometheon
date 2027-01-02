//! Recently-deleted global definitions (FTR-VERSIONS): files-only trash beside the definitions
//! (`{data_dir}/{agents|flows}/.trash/<id>/`), startup retention sweep, and recovery routes
//! merged into `definition_history::history_router`. No SQLite tables (hard constraint 8).

use std::path::{Path, PathBuf};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use flow_contracts::{
    AgentConfigFile, AgentId, FieldValidationError, FlowId, RecentlyDeletedItem,
    VersionedEntityKind, now_utc_ms,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    agent_configs::{agent_config_path, agent_profile_from_config_file, validate_safe_agent_id},
    definition_history::{
        agent_history_dir_for, current_revision, etag_header, flow_history_dir,
        lock_definition_writes,
    },
    definitions::{atomic_write_file, content_hash, ensure_no_secret},
    error::Spec002ApiError,
    flow_configs::{flow_config_path, parse_valid_flow_config_value, validate_safe_flow_id},
    routes::AppState,
};

const TRASH_DIR: &str = ".trash";
const DEFINITION_FILE: &str = "definition.json";
const DELETED_META_FILE: &str = "deleted.json";
const HISTORY_SUBDIR: &str = "history";
const AVATAR_EXTS: [&str; 3] = ["png", "jpg", "webp"];

/// Retention window for trashed global definitions: Recently Deleted's 7 days (FTR-RETENTION).
pub const TRASH_RETENTION_MS: i64 = flow_engine::retention_rules::SOFT_DELETE_RETENTION_MS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DeletedMeta {
    deleted_at_utc_ms: i64,
    name: String,
}

fn kind_subdir(kind: VersionedEntityKind) -> &'static str {
    match kind {
        VersionedEntityKind::Agent => "agents",
        VersionedEntityKind::Flow => "flows",
    }
}

fn kind_sort_rank(kind: VersionedEntityKind) -> u8 {
    match kind {
        VersionedEntityKind::Agent => 0,
        VersionedEntityKind::Flow => 1,
    }
}

fn trash_root(data_dir: &Path, kind: VersionedEntityKind) -> PathBuf {
    data_dir.join(kind_subdir(kind)).join(TRASH_DIR)
}

fn validate_id_for_kind(kind: VersionedEntityKind, id: &str) -> std::io::Result<String> {
    match kind {
        VersionedEntityKind::Agent => {
            let aid = AgentId::new(id);
            validate_safe_agent_id(&aid).map(str::to_owned)
        }
        VersionedEntityKind::Flow => {
            let fid = FlowId::new(id);
            validate_safe_flow_id(&fid).map(str::to_owned)
        }
    }
}

fn parse_kind(raw: &str) -> Result<VersionedEntityKind, Spec002ApiError> {
    match raw {
        "agent" => Ok(VersionedEntityKind::Agent),
        "flow" => Ok(VersionedEntityKind::Flow),
        _ => Err(Spec002ApiError::bad_request(format!(
            "Unsupported deleted item kind '{raw}': expected 'agent' or 'flow'"
        ))),
    }
}

async fn remove_dir_if_exists(path: &Path) -> std::io::Result<()> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

async fn rename_if_exists(from: &Path, to: &Path) -> std::io::Result<bool> {
    if let Some(parent) = to.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    match tokio::fs::rename(from, to).await {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// Moves a global agent's user definition file, history directory, and avatar file (if present)
/// into `{data_dir}/agents/.trash/<id>/`. Returns `Ok(false)` when no user definition file exists
/// (e.g., an untouched shipped preset). Caller must hold `lock_definition_writes()`.
pub(crate) async fn trash_global_agent(
    data_dir: &Path,
    agent_id: &AgentId,
    name: &str,
    deleted_at_utc_ms: i64,
) -> std::io::Result<bool> {
    let safe_id = validate_safe_agent_id(agent_id)?;
    let def_path = agent_config_path(data_dir, agent_id);
    if !tokio::fs::try_exists(&def_path).await? {
        return Ok(false);
    }
    let entry_dir = trash_root(data_dir, VersionedEntityKind::Agent).join(safe_id);
    prepare_trash_entry(&entry_dir, name, deleted_at_utc_ms).await?;
    tokio::fs::rename(&def_path, entry_dir.join(DEFINITION_FILE)).await?;

    let history_dir = agent_history_dir_for(data_dir, None, agent_id)?;
    let _ = rename_if_exists(&history_dir, &entry_dir.join(HISTORY_SUBDIR)).await?;

    let agents_dir = data_dir.join("agents");
    for ext in AVATAR_EXTS {
        let file_name = format!("{safe_id}.avatar.{ext}");
        let _ = rename_if_exists(&agents_dir.join(&file_name), &entry_dir.join(&file_name)).await?;
    }
    Ok(true)
}

/// Moves a flow's user definition file and history directory into `{data_dir}/flows/.trash/<id>/`.
/// Returns `Ok(false)` when no user definition file exists. Caller must hold
/// `lock_definition_writes()`.
pub(crate) async fn trash_flow(
    data_dir: &Path,
    flow_id: &FlowId,
    name: &str,
    deleted_at_utc_ms: i64,
) -> std::io::Result<bool> {
    let safe_id = validate_safe_flow_id(flow_id)?;
    let def_path = flow_config_path(data_dir, flow_id);
    if !tokio::fs::try_exists(&def_path).await? {
        return Ok(false);
    }
    let entry_dir = trash_root(data_dir, VersionedEntityKind::Flow).join(safe_id);
    prepare_trash_entry(&entry_dir, name, deleted_at_utc_ms).await?;
    tokio::fs::rename(&def_path, entry_dir.join(DEFINITION_FILE)).await?;

    let history_dir = flow_history_dir(data_dir, flow_id)?;
    let _ = rename_if_exists(&history_dir, &entry_dir.join(HISTORY_SUBDIR)).await?;
    Ok(true)
}

async fn prepare_trash_entry(
    entry_dir: &Path,
    name: &str,
    deleted_at_utc_ms: i64,
) -> std::io::Result<()> {
    remove_dir_if_exists(entry_dir).await?;
    tokio::fs::create_dir_all(entry_dir).await?;
    let meta = DeletedMeta {
        deleted_at_utc_ms,
        name: name.to_owned(),
    };
    let meta_json = serde_json::to_string_pretty(&meta)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    atomic_write_file(
        &entry_dir.join(DELETED_META_FILE),
        &format!("{meta_json}\n"),
    )
    .await
}

/// Lists all valid trashed global definitions across `agents/.trash/` and `flows/.trash/`,
/// ordered newest first. Never modifies disk state; unparseable entries are skipped with a warning.
#[must_use]
pub fn list_deleted_items(data_dir: &Path) -> Vec<RecentlyDeletedItem> {
    let mut items = Vec::new();
    for kind in [VersionedEntityKind::Agent, VersionedEntityKind::Flow] {
        let root = trash_root(data_dir, kind);
        let Ok(read_dir) = std::fs::read_dir(&root).inspect_err(|err| {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(dir = %root.display(), error = %err, "failed to read trash dir");
            }
        }) else {
            continue;
        };
        for entry in read_dir.flatten() {
            if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                continue;
            }
            let path = entry.path();
            let id = entry.file_name().to_string_lossy().into_owned();
            if validate_id_for_kind(kind, &id).is_err() {
                tracing::warn!(path = %path.display(), "skipping trash entry with unsafe id");
                continue;
            }
            if !path.join(DEFINITION_FILE).is_file() {
                tracing::warn!(path = %path.display(), "skipping trash entry missing definition.json");
                continue;
            }
            let meta_path = path.join(DELETED_META_FILE);
            let parsed = std::fs::read_to_string(&meta_path)
                .ok()
                .and_then(|raw| serde_json::from_str::<DeletedMeta>(&raw).ok());
            let Some(meta) = parsed else {
                tracing::warn!(path = %meta_path.display(), "skipping unreadable trash entry");
                continue;
            };
            items.push(RecentlyDeletedItem {
                kind,
                id,
                name: meta.name,
                deleted_at_utc_ms: meta.deleted_at_utc_ms,
            });
        }
    }
    items.sort_by(|a, b| {
        b.deleted_at_utc_ms
            .cmp(&a.deleted_at_utc_ms)
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| kind_sort_rank(a.kind).cmp(&kind_sort_rank(b.kind)))
    });
    items
}

/// Removes trashed global definitions whose `deleted_at_utc_ms` is older than
/// [`TRASH_RETENTION_MS`] relative to `now_ms`. Called at daemon startup.
pub async fn sweep_expired_trash(data_dir: &Path, now_ms: i64) -> std::io::Result<usize> {
    let _write_guard = lock_definition_writes().await;
    let mut removed = 0usize;
    for kind in [VersionedEntityKind::Agent, VersionedEntityKind::Flow] {
        let root = trash_root(data_dir, kind);
        let mut read_dir = match tokio::fs::read_dir(&root).await {
            Ok(rd) => rd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                tracing::warn!(dir = %root.display(), error = %err, "failed to read trash dir during sweep");
                continue;
            }
        };
        while let Some(entry) = read_dir.next_entry().await? {
            if !entry.file_type().await.is_ok_and(|ft| ft.is_dir()) {
                continue;
            }
            let path = entry.path();
            let meta_path = path.join(DELETED_META_FILE);
            let Ok(raw) = tokio::fs::read_to_string(&meta_path).await else {
                tracing::warn!(path = %meta_path.display(), "skipping trash entry without readable metadata during sweep");
                continue;
            };
            let Ok(meta) = serde_json::from_str::<DeletedMeta>(&raw) else {
                tracing::warn!(path = %meta_path.display(), "skipping malformed trash metadata during sweep");
                continue;
            };
            if now_ms.saturating_sub(meta.deleted_at_utc_ms) >= TRASH_RETENTION_MS {
                remove_dir_if_exists(&path).await?;
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// Sub-router for recently-deleted recovery routes (merged into `history_router`).
pub fn trash_router() -> Router<AppState> {
    Router::new()
        .route("/deleted-items", get(list_deleted_items_handler))
        .route(
            "/deleted-items/{kind}/{id}",
            delete(purge_deleted_item_handler),
        )
        .route(
            "/deleted-items/{kind}/{id}/restore",
            post(restore_deleted_item_handler),
        )
}

async fn list_deleted_items_handler(
    State(state): State<AppState>,
) -> Json<Vec<RecentlyDeletedItem>> {
    Json(list_deleted_items(&state.data_dir))
}

pub(crate) async fn purge_deleted_item_handler(
    State(state): State<AppState>,
    AxumPath((kind_raw, id)): AxumPath<(String, String)>,
) -> Result<StatusCode, Spec002ApiError> {
    let kind = parse_kind(&kind_raw)?;
    let _write_guard = lock_definition_writes().await;
    let safe_id = validate_id_for_kind(kind, &id)
        .map_err(|err| Spec002ApiError::bad_request(err.to_string()))?;
    let entry_dir = trash_root(&state.data_dir, kind).join(&safe_id);
    if !tokio::fs::try_exists(&entry_dir)
        .await
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?
    {
        return Err(Spec002ApiError::not_found(format!(
            "Deleted {kind_raw} '{safe_id}' not found"
        )));
    }
    tokio::fs::remove_dir_all(&entry_dir)
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to purge trash entry: {err}")))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn restore_deleted_item_handler(
    State(state): State<AppState>,
    AxumPath((kind_raw, id)): AxumPath<(String, String)>,
) -> Result<Response, Spec002ApiError> {
    let kind = parse_kind(&kind_raw)?;
    let _write_guard = lock_definition_writes().await;
    match kind {
        VersionedEntityKind::Agent => restore_trashed_agent(&state, id).await,
        VersionedEntityKind::Flow => restore_trashed_flow(&state, id).await,
    }
}

fn duplicate_id_conflict(kind_label: &str, id: &str) -> Spec002ApiError {
    let message = format!("A {kind_label} with id '{id}' already exists");
    Spec002ApiError::conflict(
        message.clone(),
        vec![FieldValidationError {
            field: "id".to_owned(),
            code: "duplicate_id".to_owned(),
            message,
        }],
    )
}

async fn load_trashed_definition(
    data_dir: &Path,
    kind: VersionedEntityKind,
    kind_label: &str,
    safe_id: &str,
) -> Result<(PathBuf, PathBuf, String, Value), Spec002ApiError> {
    let entry_dir = trash_root(data_dir, kind).join(safe_id);
    let trash_def = entry_dir.join(DEFINITION_FILE);
    let raw_json = match tokio::fs::read_to_string(&trash_def).await {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(Spec002ApiError::not_found(format!(
                "Deleted {kind_label} '{safe_id}' not found"
            )));
        }
        Err(err) => {
            return Err(Spec002ApiError::internal(format!(
                "Failed to read trashed {kind_label} definition: {err}"
            )));
        }
    };
    let raw_val: Value = serde_json::from_str(&raw_json).map_err(|err| {
        Spec002ApiError::unprocessable(
            format!("Invalid trashed {kind_label} JSON: {err}"),
            Vec::new(),
        )
    })?;
    ensure_no_secret(&raw_val)?;
    Ok((entry_dir, trash_def, raw_json, raw_val))
}

async fn restore_history_dir(entry_dir: &Path, dest_history: &Path) -> bool {
    let trash_history = entry_dir.join(HISTORY_SUBDIR);
    if tokio::fs::try_exists(&trash_history).await.unwrap_or(false) {
        let _ = remove_dir_if_exists(dest_history).await;
        rename_if_exists(&trash_history, dest_history)
            .await
            .unwrap_or(false)
    } else {
        false
    }
}

async fn restore_trashed_agent(state: &AppState, id: String) -> Result<Response, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let safe_id = validate_safe_agent_id(&agent_id)
        .map_err(|err| Spec002ApiError::bad_request(err.to_string()))?
        .to_owned();
    let (entry_dir, trash_def, raw_json, raw_val) = load_trashed_definition(
        &state.data_dir,
        VersionedEntityKind::Agent,
        "agent",
        &safe_id,
    )
    .await?;
    let cfg: AgentConfigFile = serde_json::from_value(raw_val).map_err(|err| {
        Spec002ApiError::unprocessable(format!("Invalid trashed agent config: {err}"), Vec::new())
    })?;
    if cfg.agent_id != agent_id {
        return Err(Spec002ApiError::unprocessable(
            format!(
                "Trashed agent id '{}' does not match '{agent_id}'",
                cfg.agent_id
            ),
            Vec::new(),
        ));
    }
    let mut profile =
        agent_profile_from_config_file(&cfg, state.harness_registry.as_ref(), now_utc_ms())
            .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?;

    let dest_def = agent_config_path(&state.data_dir, &agent_id);
    if tokio::fs::try_exists(&dest_def)
        .await
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?
        || state.db.get_agent(&agent_id).await?.is_some()
    {
        return Err(duplicate_id_conflict("agent", &safe_id));
    }
    let target_name_lower = profile.name.to_lowercase();
    if state
        .db
        .list_agents()
        .await?
        .iter()
        .any(|other| other.name.to_lowercase() == target_name_lower)
    {
        return Err(crate::projects_db::ProjectsDbError::DuplicateAgentName.into());
    }

    let dest_history = agent_history_dir_for(&state.data_dir, None, &agent_id)
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    let agents_dir = state.data_dir.join("agents");
    tokio::fs::create_dir_all(&agents_dir)
        .await
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    tokio::fs::rename(&trash_def, &dest_def)
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to restore agent file: {err}")))?;
    let history_moved = restore_history_dir(&entry_dir, &dest_history).await;

    let mut moved_avatars: Vec<String> = Vec::new();
    for ext in AVATAR_EXTS {
        let file_name = format!("{safe_id}.avatar.{ext}");
        if rename_if_exists(&entry_dir.join(&file_name), &agents_dir.join(&file_name))
            .await
            .unwrap_or(false)
        {
            moved_avatars.push(file_name);
        }
    }
    if let Some(avatar_file) = moved_avatars.first() {
        profile
            .ui_meta
            .get_or_insert_with(Default::default)
            .avatar_file = Some(avatar_file.clone());
    }

    if let Err(err) = state
        .db
        .upsert_indexed_agent(&profile, &content_hash(&raw_json))
        .await
    {
        let _ = tokio::fs::rename(&dest_def, &trash_def).await;
        if history_moved {
            let _ = rename_if_exists(&dest_history, &entry_dir.join(HISTORY_SUBDIR)).await;
        }
        for file_name in &moved_avatars {
            let _ = rename_if_exists(&agents_dir.join(file_name), &entry_dir.join(file_name)).await;
        }
        return Err(Spec002ApiError::from(err));
    }

    if let Err(err) = remove_dir_if_exists(&entry_dir).await {
        tracing::warn!(path = %entry_dir.display(), error = %err, "failed to clean up restored agent trash dir");
    }
    Ok((etag_header(current_revision(&dest_history)), Json(profile)).into_response())
}

async fn restore_trashed_flow(state: &AppState, id: String) -> Result<Response, Spec002ApiError> {
    let flow_id = FlowId::new(id);
    let safe_id = validate_safe_flow_id(&flow_id)
        .map_err(|err| Spec002ApiError::bad_request(err.to_string()))?
        .to_owned();
    let (entry_dir, trash_def, raw_json, raw_val) =
        load_trashed_definition(&state.data_dir, VersionedEntityKind::Flow, "flow", &safe_id)
            .await?;
    let (_, graph) = parse_valid_flow_config_value(raw_val, Some(false))
        .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?;
    if graph.id != flow_id {
        return Err(Spec002ApiError::unprocessable(
            format!("Trashed flow id '{}' does not match '{flow_id}'", graph.id),
            Vec::new(),
        ));
    }

    let dest_def = flow_config_path(&state.data_dir, &flow_id);
    if tokio::fs::try_exists(&dest_def)
        .await
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?
        || state.db.get_flow(&flow_id).await?.is_some()
    {
        return Err(duplicate_id_conflict("flow", &safe_id));
    }

    let dest_history = flow_history_dir(&state.data_dir, &flow_id)
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    tokio::fs::create_dir_all(state.data_dir.join("flows"))
        .await
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    tokio::fs::rename(&trash_def, &dest_def)
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to restore flow file: {err}")))?;
    let history_moved = restore_history_dir(&entry_dir, &dest_history).await;

    if let Err(err) = state
        .db
        .upsert_flow_with_hash(&graph, &crate::flow_configs::flow_index_hash(&raw_json))
        .await
    {
        let _ = tokio::fs::rename(&dest_def, &trash_def).await;
        if history_moved {
            let _ = rename_if_exists(&dest_history, &entry_dir.join(HISTORY_SUBDIR)).await;
        }
        return Err(Spec002ApiError::from(err));
    }

    if let Err(err) = remove_dir_if_exists(&entry_dir).await {
        tracing::warn!(path = %entry_dir.display(), error = %err, "failed to clean up restored flow trash dir");
    }
    Ok((etag_header(current_revision(&dest_history)), Json(graph)).into_response())
}

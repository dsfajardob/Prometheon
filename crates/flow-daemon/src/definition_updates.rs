//! Newer shipped definitions (TEAM-02): a user copy of a shipped flow template or a global agent
//! is offered the shipped version when that one's `definition_version` is higher
//! ([`definition_update_available`]). Worked out when read: nothing about an offer is stored, and
//! reading it writes nothing, takes no lock and starts no process.

use std::{
    collections::HashMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::HeaderMap,
    routing::{get, post},
};
use flow_contracts::{
    AgentBackingKind, AgentConfigFile, AgentConfigFileDocument, AgentId, DefinitionUpdate,
    DefinitionUpdates, EntityVersionDetail, EntityVersionSummary, FlowConfigFile,
    FlowConfigFileDocument, FlowId, HarnessRegistry, VersionedEntityKind,
    definition_update_available, definition_version_to_write, now_utc_ms,
};
use serde_json::Value;

use crate::{
    agent_configs::{
        agent_config_path, agent_file_body, agent_profile_from_config_file,
        delete_agent_config_file_on_disk, index_agent_source, load_agent_config_document,
        preconfigured_flow_template_configs_from,
    },
    db::DaemonDb,
    definition_history::{
        HISTORY_DIR, agent_history_dir_for, detail_at, etag_header, lock_definition_writes,
        read_versions_ascending, record_version_best_effort, stored_version, summary_at,
    },
    definitions::{
        atomic_write_file, ensure_no_secret, json_stem, load_agent_definition_entries_from,
        load_flow_definition_entries_from, rollback_file,
    },
    error::{DaemonError, Spec002ApiError},
    flow_configs::{
        FLOW_TEMPLATES_SEEDED_MARKER, FLOW_TEMPLATES_SUBDIR, ensure_flow_templates_seeded_from,
        flow_template_config_path, format_seeded_marker, load_flow_template_config_document,
        parse_seeded_marker, parse_valid_flow_config_value, seeded_template_body,
        stored_definition_version, template_content_hash, validate_safe_flow_id,
    },
    routes::AppState,
};

/// The two kinds of shipped definition a user copy can follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShippedKind {
    FlowTemplates,
    Agents,
}

impl ShippedKind {
    fn shipped_entries(self, root: Option<&Path>) -> Vec<(String, String)> {
        match self {
            Self::FlowTemplates => load_flow_definition_entries_from(root),
            Self::Agents => load_agent_definition_entries_from(root),
        }
    }

    /// Where the user's copies live under the data folder.
    fn user_dir(self, data_dir: &Path) -> PathBuf {
        match self {
            Self::FlowTemplates => data_dir.join(FLOW_TEMPLATES_SUBDIR),
            Self::Agents => data_dir.join("agents"),
        }
    }
}

enum FileVersion {
    Invalid,
    Version(Option<NonZeroU32>),
}

impl FileVersion {
    fn into_version(self) -> Option<NonZeroU32> {
        match self {
            Self::Invalid => None,
            Self::Version(ver) => ver,
        }
    }
}

/// The `definition_version` of a definition file's text: `Invalid` when the text is not a JSON
/// object or its version is not valid (such a file is skipped), `Version(None)` when it has none.
fn file_version(text: &str) -> FileVersion {
    let Ok(mut value) = serde_json::from_str::<Value>(text) else {
        return FileVersion::Invalid;
    };
    let Some(map) = value.as_object_mut() else {
        return FileVersion::Invalid;
    };
    let version = map.remove("definition_version");
    match flow_contracts::deserialize_definition_version(version.unwrap_or_default()) {
        Ok(ver) => FileVersion::Version(ver),
        Err(_) => FileVersion::Invalid,
    }
}

/// The text of the shipped definition `id` of `kind` (from `root`, or the daemon's own
/// definitions when `None`), if there is one.
/// Its file name and text: `(name, body)`.
pub(crate) fn shipped_definition(
    kind: ShippedKind,
    id: &str,
    root: Option<&Path>,
) -> Option<(String, String)> {
    (kind.shipped_entries(root).into_iter()).find(|(name, _)| json_stem(name) == Some(id))
}

/// The `definition_version` of the shipped definition `id` of `kind` (from `root`, or the
/// daemon's own definitions when `None`). None when there is no such definition or it has no
/// version.
fn shipped_definition_version(
    kind: ShippedKind,
    id: &str,
    root: Option<&Path>,
) -> Option<NonZeroU32> {
    match shipped_definition(kind, id, root).map(|(_, body)| file_version(&body)) {
        Some(FileVersion::Version(ver)) => ver,
        Some(FileVersion::Invalid) | None => None,
    }
}

/// The `definition_version` a write of the definition `id` of `kind` carries
/// ([`definition_version_to_write`]): `incoming` if the write brings one, else the version of the
/// stored file `stored_text` (None when there is no file), none included, else, for a first copy,
/// the shipped one (from `root`, or the daemon's own definitions when `None`). Not for a restore,
/// which writes the restored revision's own version.
pub fn version_to_write(
    kind: ShippedKind,
    id: &str,
    incoming: Option<NonZeroU32>,
    stored_text: Option<&str>,
    root: Option<&Path>,
) -> Option<NonZeroU32> {
    let stored = stored_text.map(|text| stored_definition_version(Some(text)));
    let first_copy = incoming.is_none() && stored.is_none();
    let shipped = first_copy.then(|| shipped_definition_version(kind, id, root));
    definition_version_to_write(incoming, stored, shipped.flatten())
}

/// The version the daemon's own shipped definition `id` of `kind` offers a user copy at
/// `installed`, if it is higher: the `update_available_version` of the copy's document.
pub(crate) fn offered_version(
    kind: ShippedKind,
    id: &str,
    installed: Option<NonZeroU32>,
) -> Option<NonZeroU32> {
    definition_update_available(installed, shipped_definition_version(kind, id, None))
}

/// The user copies of `kind` in `data_dir` whose shipped definition is newer, sorted by id. A
/// file that does not parse is skipped.
fn updates_of(kind: ShippedKind, data_dir: &Path, root: Option<&Path>) -> Vec<DefinitionUpdate> {
    let shipped: HashMap<String, Option<NonZeroU32>> = (kind.shipped_entries(root).into_iter())
        .filter_map(|(name, body)| {
            let FileVersion::Version(ver) = file_version(&body) else {
                return None;
            };
            Some((json_stem(&name)?.to_owned(), ver))
        })
        .collect();
    let Ok(entries) = std::fs::read_dir(kind.user_dir(data_dir)) else {
        return Vec::new();
    };
    let mut updates: Vec<DefinitionUpdate> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let id = json_stem(name.to_str()?)?.to_owned();
            let shipped_version = *shipped.get(&id)?;
            let FileVersion::Version(installed) =
                file_version(&std::fs::read_to_string(entry.path()).ok()?)
            else {
                return None;
            };
            let available_version = definition_update_available(installed, shipped_version)?;
            Some(DefinitionUpdate {
                id,
                installed_version: installed.unwrap_or(NonZeroU32::MIN),
                available_version,
            })
        })
        .collect();
    updates.sort_by(|a, b| a.id.cmp(&b.id));
    updates
}

/// The flow templates in `{data_dir}/flow-templates/` and the user agent files in
/// `{data_dir}/agents/` that a newer shipped definition (from `custom_definitions_root`, or the
/// daemon's own definitions when `None`) is offered for. Reads files only.
pub async fn definition_updates(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
) -> DefinitionUpdates {
    let (data_dir, root) = (
        data_dir.to_path_buf(),
        custom_definitions_root.map(Path::to_path_buf),
    );
    let read = tokio::task::spawn_blocking(move || DefinitionUpdates {
        flow_templates: updates_of(ShippedKind::FlowTemplates, &data_dir, root.as_deref()),
        agents: updates_of(ShippedKind::Agents, &data_dir, root.as_deref()),
    });
    read.await.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "failed to read the definition updates");
        DefinitionUpdates::default()
    })
}

/// `GET /api/definition-updates`; `POST /api/flow-graph-templates/{id}/install-update` and
/// `POST /api/agents/{id}/install-update`; the kept revisions of a flow template
/// (`GET /api/flow-graph-templates/{id}/versions`, `POST .../versions/{revision}/restore`).
pub fn definition_updates_router() -> Router<AppState> {
    Router::new()
        .route("/definition-updates", get(get_definition_updates))
        .route(
            "/flow-graph-templates/{id}/install-update",
            post(post_install_flow_template_update),
        )
        .route(
            "/agents/{id}/install-update",
            post(post_install_agent_update),
        )
        .route(
            "/flow-graph-templates/{id}/versions",
            get(get_flow_template_versions),
        )
        .route(
            "/flow-graph-templates/{id}/versions/{revision}/restore",
            post(post_restore_flow_template_version),
        )
}

async fn get_definition_updates(State(state): State<AppState>) -> Json<DefinitionUpdates> {
    Json(definition_updates(&state.data_dir, None).await)
}

// ─── INSTALLING A SHIPPED VERSION (TEAM-02B) ────────────────────────────────

/// Where the revisions of the flow template `id` are kept: `{data_dir}/flow-templates/.history/<id>/`.
fn flow_template_history_dir(data_dir: &Path, id: &FlowId) -> Result<PathBuf, Spec002ApiError> {
    let safe =
        validate_safe_flow_id(id).map_err(|e| Spec002ApiError::bad_request(e.to_string()))?;
    Ok(data_dir
        .join(FLOW_TEMPLATES_SUBDIR)
        .join(HISTORY_DIR)
        .join(safe))
}

/// The shipped definition `(name, body)` of `id` of `kind` (from `root`, or the daemon's own
/// definitions when `None`) when it offers a version above the user's copy `current`; else 409.
fn offered_shipped(
    kind: ShippedKind,
    id: &str,
    current: &str,
    root: Option<&Path>,
) -> Result<(String, String), Spec002ApiError> {
    let installed = stored_definition_version(Some(current));
    (shipped_definition(kind, id, root))
        .filter(|(_, body)| {
            definition_update_available(installed, file_version(body).into_version()).is_some()
        })
        .ok_or_else(|| {
            let msg = format!("No newer shipped version of '{id}' to install");
            Spec002ApiError::conflict(msg, Vec::new())
        })
}

/// Makes sure the user's current file `current` is the newest revision in `dir` (a file edited by
/// hand never went through a save), and fails, replacing nothing, if it could not be kept.
async fn keep_in_history(dir: &Path, current: &str) -> Result<(), Spec002ApiError> {
    let value: Value = serde_json::from_str(current).map_err(|err| {
        Spec002ApiError::unprocessable(format!("The current file is not JSON: {err}"), Vec::new())
    })?;
    let _ = record_version_best_effort(Ok(dir.to_path_buf()), Ok(value.clone()), None).await;
    match read_versions_ascending(dir).last() {
        Some(newest) if newest.definition == value => Ok(()),
        Some(_) | None => Err(Spec002ApiError::internal(
            "Could not keep the current file in the history; nothing was replaced",
        )),
    }
}

/// The user's file at `path`: 404 (`missing`) when there is none.
async fn read_user_file(path: &Path, missing: String) -> Result<String, Spec002ApiError> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(Spec002ApiError::not_found(missing))
        }
        Err(err) => Err(Spec002ApiError::internal(err.to_string())),
    }
}

/// Writes `body`, the seeded text of the shipped template `id`, as the template file and its hash
/// into `.seeded`, so the copy counts as unedited; if the marker cannot be written the file is put
/// back to `previous` (its text before, `None` when there was none), so an error changes nothing.
async fn write_seeded_copy(
    data_dir: &Path,
    id: &FlowId,
    body: &str,
    previous: Option<&str>,
) -> Result<(), Spec002ApiError> {
    let path = flow_template_config_path(data_dir, id);
    atomic_write_file(&path, body)
        .await
        .map_err(DaemonError::Io)?;
    let marker_path = (data_dir.join(FLOW_TEMPLATES_SUBDIR)).join(FLOW_TEMPLATES_SEEDED_MARKER);
    let marker = tokio::fs::read_to_string(&marker_path)
        .await
        .unwrap_or_default();
    let mut seeded = parse_seeded_marker(&marker).unwrap_or_default();
    let _ = seeded.insert(id.as_str().to_owned(), template_content_hash(body));
    if let Err(err) = atomic_write_file(&marker_path, &format_seeded_marker(&seeded)).await {
        rollback_file(&path, previous).await;
        return Err(DaemonError::Io(err).into());
    }
    Ok(())
}

/// The shipped template `id` (from `root`, or the daemon's own definitions when `None`) as the
/// seeding reads it; None when there is none or it does not validate.
fn shipped_template_config(id: &FlowId, root: Option<&Path>) -> Option<FlowConfigFile> {
    (preconfigured_flow_template_configs_from(root).into_iter())
        .find(|(config, _)| config.flow_id == *id)
        .map(|(config, _)| config)
}

/// Installs the shipped version (from `custom_definitions_root`, or the daemon's own definitions
/// when `None`) of the flow template `id` over the user's copy: the copy is kept in the template's
/// history first, the shipped text is written as the seeding writes it and its hash goes into
/// `.seeded`, so the copy counts as unedited and follows later shipped changes. 404 when there is
/// no copy, 409 when no newer version is offered, 422 when the shipped file does not validate.
pub async fn install_flow_template_update(
    data_dir: &Path,
    id: &FlowId,
    custom_definitions_root: Option<&Path>,
) -> Result<FlowConfigFileDocument, Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let dir = flow_template_history_dir(data_dir, id)?;
    ensure_flow_templates_seeded_from(data_dir, custom_definitions_root).await?;
    let path = flow_template_config_path(data_dir, id);
    let current = read_user_file(&path, format!("Flow template '{id}' not found")).await?;
    let kind = ShippedKind::FlowTemplates;
    let _ = offered_shipped(kind, id.as_str(), &current, custom_definitions_root)?;
    let invalid = || {
        let msg = format!("The shipped flow template '{id}' does not validate");
        Spec002ApiError::unprocessable(msg, Vec::new())
    };
    let config = shipped_template_config(id, custom_definitions_root).ok_or_else(invalid)?;
    ensure_no_secret(&config)?;
    let _ = parse_valid_flow_config_value(
        serde_json::to_value(&config).map_err(DaemonError::from)?,
        Some(true),
    )
    .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?;
    let body = seeded_template_body(&config).map_err(DaemonError::from)?;

    keep_in_history(&dir, &current).await?;
    write_seeded_copy(data_dir, id, &body, Some(&current)).await?;
    let installed = serde_json::from_str::<Value>(&body);
    let _ = record_version_best_effort(Ok(dir), installed, None).await;
    Ok(load_flow_template_config_document(data_dir, id).await?)
}

/// Restores revision `revision` of the flow template `id`: its definition, validated and
/// secret-scanned, becomes the template file again and is recorded as a new revision. A revision
/// equal to the shipped template (from `custom_definitions_root`, or the daemon's own definitions
/// when `None`) is written as the seeding writes it, with its hash in `.seeded`, so the copy counts
/// as unedited again; any other leaves the marker alone. 404 when there is no such revision.
pub async fn restore_flow_template_version(
    data_dir: &Path,
    id: &FlowId,
    revision: u32,
    custom_definitions_root: Option<&Path>,
) -> Result<EntityVersionDetail, Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let dir = flow_template_history_dir(data_dir, id)?;
    let mut target = stored_version(&dir, revision)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Version {revision} not found")))?;
    ensure_no_secret(&target.definition)?;
    if let Some(obj) = target.definition.as_object_mut() {
        let _ = obj.insert("flow_id".to_owned(), Value::from(id.as_str()));
    }
    let _ = parse_valid_flow_config_value(target.definition.clone(), Some(true))
        .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?;
    let restored = template_content_hash(&target.definition.to_string());
    let shipped = shipped_template_config(id, custom_definitions_root).filter(|config| {
        let body = seeded_template_body(config).ok();
        restored.is_some() && body.and_then(|b| template_content_hash(&b)) == restored
    });
    let path = flow_template_config_path(data_dir, id);
    if let Some(config) = shipped {
        let previous = tokio::fs::read_to_string(&path).await.ok();
        let body = seeded_template_body(&config).map_err(DaemonError::from)?;
        write_seeded_copy(data_dir, id, &body, previous.as_deref()).await?;
    } else {
        let pretty = serde_json::to_string_pretty(&target.definition).map_err(DaemonError::from)?;
        atomic_write_file(&path, &format!("{pretty}\n"))
            .await
            .map_err(DaemonError::Io)?;
    }
    let new_rev =
        record_version_best_effort(Ok(dir.clone()), Ok(target.definition), Some(revision)).await;
    detail_at(
        VersionedEntityKind::Flow,
        &read_versions_ascending(&dir),
        new_rev,
    )
    .ok_or_else(|| Spec002ApiError::internal("Restored version missing after write"))
}

/// Installs the shipped version (from `custom_definitions_root`, or the daemon's own definitions
/// when `None`) of the global agent `id` over the user's file: the file is kept in the agent's
/// history first, then removed, so the shipped definition applies again, and the agent's index
/// row is rebuilt from it the way the startup rebuild does. 404 for an unknown agent, 409 when
/// there is no user file, no shipped definition or no newer version, 422 when the shipped
/// definition does not validate.
pub async fn install_agent_update(
    db: &DaemonDb,
    data_dir: &Path,
    registry: &dyn HarnessRegistry,
    id: &AgentId,
    custom_definitions_root: Option<&Path>,
) -> Result<AgentConfigFileDocument, Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let not_found = || Spec002ApiError::not_found(format!("Agent '{id}' not found"));
    let dir = agent_history_dir_for(data_dir, None, id)
        .map_err(|e| Spec002ApiError::bad_request(e.to_string()))?;
    if db.get_agent(id).await?.is_none() {
        return Err(not_found());
    }
    let path = agent_config_path(data_dir, id);
    let current = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let msg = format!("Agent '{id}' already follows its shipped definition");
            return Err(Spec002ApiError::conflict(msg, Vec::new()));
        }
        Err(err) => return Err(Spec002ApiError::internal(err.to_string())),
    };
    let kind = ShippedKind::Agents;
    let (label, shipped) = offered_shipped(kind, id.as_str(), &current, custom_definitions_root)?;
    let config: AgentConfigFile = serde_json::from_str(&shipped).map_err(|err| {
        let msg = format!("The shipped agent '{id}' does not validate: {err}");
        Spec002ApiError::unprocessable(msg, Vec::new())
    })?;
    if config.backing_kind == Some(AgentBackingKind::CliHarnessClass) {
        let msg = format!("Agent '{id}' is backed by a harness class: nothing to install");
        return Err(Spec002ApiError::conflict(msg, Vec::new()));
    }
    ensure_no_secret(&config)?;
    match agent_file_body(&config, None) {
        Ok(_) => {}
        Err(DaemonError::Io(io)) => {
            return Err(Spec002ApiError::unprocessable(io.to_string(), Vec::new()));
        }
        Err(err) => return Err(err.into()),
    }
    let _ = agent_profile_from_config_file(&config, registry, now_utc_ms())
        .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?;

    let existing = db.list_agent_hashes().await?;

    keep_in_history(&dir, &current).await?;
    delete_agent_config_file_on_disk(data_dir, id)
        .await
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    let source = (id.as_str(), label.as_str(), shipped.as_str());
    let indexed = index_agent_source(
        db,
        data_dir,
        &existing,
        source,
        &crate::agent_configs::agent_index_hash(data_dir, &shipped),
        registry,
        now_utc_ms(),
    )
    .await;
    if !matches!(indexed, Ok(true)) {
        rollback_file(&path, Some(&current)).await;
        indexed?;
        let msg = format!("The shipped agent '{id}' could not be indexed (its name is taken)");
        return Err(Spec002ApiError::conflict(msg, Vec::new()));
    }
    let _ = record_version_best_effort(Ok(dir), serde_json::to_value(&config), None).await;
    let profile = db.get_agent(id).await?.ok_or_else(not_found)?;
    load_agent_config_document(data_dir, &profile, registry)
        .await
        .map_err(|err| Spec002ApiError::internal(err.to_string()))
}

async fn post_install_flow_template_update(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowConfigFileDocument>, Spec002ApiError> {
    install_flow_template_update(&state.data_dir, &FlowId::new(id), None)
        .await
        .map(Json)
}

async fn post_install_agent_update(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AgentConfigFileDocument>, Spec002ApiError> {
    let registry = state.harness_registry.as_ref();
    install_agent_update(
        &state.db,
        &state.data_dir,
        registry,
        &AgentId::new(id),
        None,
    )
    .await
    .map(Json)
}

async fn get_flow_template_versions(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<EntityVersionSummary>>, Spec002ApiError> {
    let id = FlowId::new(id);
    let dir = flow_template_history_dir(&state.data_dir, &id)?;
    let path = flow_template_config_path(&state.data_dir, &id);
    if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Err(Spec002ApiError::not_found(format!(
            "Flow template '{id}' not found"
        )));
    }
    let asc = read_versions_ascending(&dir);
    let kind = VersionedEntityKind::Flow;
    let newest_first = (0..asc.len()).rev().map(|i| summary_at(kind, &asc, i));
    Ok(Json(newest_first.collect()))
}

async fn post_restore_flow_template_version(
    State(state): State<AppState>,
    AxumPath((id, revision)): AxumPath<(String, u32)>,
) -> Result<(HeaderMap, Json<EntityVersionDetail>), Spec002ApiError> {
    let detail =
        restore_flow_template_version(&state.data_dir, &FlowId::new(id), revision, None).await?;
    Ok((etag_header(detail.version.revision), Json(detail)))
}

//! Agent profile routes (`/api/agents`, `/api/agents/{id}`) and shared agent persistence helpers.

use std::collections::HashSet;

use axum::{
    Json,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, CreateAgentProfileRequest,
    FieldValidationError, ProjectId, UpdateAgentProfileRequest, now_utc_ms,
};
use flow_engine::validate_agent_profile_fields;
use serde::Deserialize;

use crate::{
    agent_configs::{
        PersistAgentOptions, build_harness_overviews, export_agent_config_file,
        persist_global_agent_profile_with_origin,
    },
    definition_history::{
        agent_history_dir_for, check_if_match_response, current_revision, etag_header,
        history_is_empty, lock_definition_writes, record_original, record_version_with_origin,
        wire_origin_error,
    },
    definitions::{agent_runtime_cli_id_errors, ensure_no_secret},
    error::Spec002ApiError,
    projects_db::WorkspaceListEntry,
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceSearch},
};

use super::{flows, open_project_store_for_write};

#[derive(Debug, Deserialize)]
pub(super) struct ListAgentsQuery {
    project_id: Option<String>,
    #[serde(default)]
    include_archived: bool,
}

fn normalize_runtime_config(runtime: AgentRuntimeConfig) -> AgentRuntimeConfig {
    match runtime {
        AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            system_prompt,
            main_prompt,
            tools,
            asset_worker,
        } => AgentRuntimeConfig::CliHarness {
            provider,
            model: model.trim().to_owned(),
            effort,
            system_prompt,
            main_prompt,
            tools,
            asset_worker,
        },
        AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework,
            enabled,
            library_item_id,
            entry_rel_path,
            declared_env_names,
            declared_timeout_secs,
            model_hint,
            declaration_hash,
            declared_inputs,
            declared_outputs,
        } => AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework,
            enabled,
            library_item_id,
            entry_rel_path,
            declared_env_names,
            declared_timeout_secs,
            model_hint,
            declaration_hash,
            declared_inputs,
            declared_outputs,
        },
    }
}

pub(crate) async fn list_agents_for_scope(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<Vec<AgentProfile>, Spec002ApiError> {
    let mut agents = state.db.list_agents().await?;
    if let Some(pid) = project_id
        && let Some(entry) = state.db.get_workspace(pid).await?
        && let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await?
    {
        agents.extend(store.db().list_project_agents(pid).await?);
        agents.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    // Every list of agents leaves out those of a plugin that is not listed On (a read; no reindex).
    crate::plugin_definitions::hide_inactive_agents(&state.data_dir, &mut agents).await;
    Ok(agents)
}

pub(crate) async fn find_agent_location(
    state: &AppState,
    agent_id: &AgentId,
    for_write: bool,
) -> Result<WorkspaceSearch<(Option<WorkspaceListEntry>, AgentProfile)>, Spec002ApiError> {
    if let Some(global) = state.db.get_agent(agent_id).await? {
        return Ok(WorkspaceSearch::Found((None, global)));
    }
    state
        .workspaces
        .search(&state.db, for_write, |entry, store| async move {
            Ok(store
                .db()
                .get_agent(agent_id, &entry.id)
                .await?
                .map(|a| (Some(entry), a)))
        })
        .await
}

pub(super) async fn list_agents(
    State(state): State<AppState>,
    Query(query): Query<ListAgentsQuery>,
) -> Result<Json<Vec<AgentProfile>>, Spec002ApiError> {
    let project_id = query
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ProjectId::from);

    let mut agents = list_agents_for_scope(&state, project_id.as_ref()).await?;
    agents.retain(|a| query.include_archived || a.archived_at_utc_ms.is_none());
    Ok(Json(agents))
}

fn append_agent_security_errors<T: serde::Serialize>(
    payload: &T,
    runtime: &AgentRuntimeConfig,
    ui_meta: Option<&AgentUiMetadata>,
    errors: &mut Vec<FieldValidationError>,
) {
    if let Err(err) = ensure_no_secret(payload) {
        errors.push(err);
    }
    errors.extend(agent_runtime_cli_id_errors(runtime, ui_meta));
    if let Some(env_names) = ui_meta.and_then(|meta| meta.env_names.as_deref()) {
        errors.extend(flow_engine::agent_profile_rules::validate_env_names(
            env_names,
        ));
    }
}

pub(crate) fn agent_validation_error(errors: Vec<FieldValidationError>) -> Spec002ApiError {
    let detail = if errors.len() == 1 {
        errors[0].message.clone()
    } else {
        "Agent profile validation failed".to_owned()
    };
    Spec002ApiError::unprocessable(detail, errors)
}

/// The runtime a save over the `stored` agent writes (an update, an import over its id, a
/// restore): a missing `asset_worker` block is kept, and another kind is refused with 422
/// `runtime.runtime_kind` / `agent_kind_fixed`.
pub(crate) fn locked_agent_runtime(
    stored: &AgentRuntimeConfig,
    asked: AgentRuntimeConfig,
) -> Result<AgentRuntimeConfig, Spec002ApiError> {
    let runtime = flow_engine::asset_worker::keep_asset_worker(stored, asked);
    flow_engine::asset_worker::immutable_agent_kind(stored, &runtime)
        .map_err(|err| agent_validation_error(vec![err]))?;
    Ok(runtime)
}

/// An agent as its history keeps it: its config file, or the profile when it has none.
fn agent_history_value(
    agent: &AgentProfile,
    registry: &dyn flow_contracts::HarnessRegistry,
) -> Result<serde_json::Value, serde_json::Error> {
    export_agent_config_file(agent, registry)
        .or_else(|| crate::agent_configs::export_custom_program_config_file(agent))
        .map_or_else(
            || serde_json::to_value(agent),
            |cfg| serde_json::to_value(&cfg),
        )
}

/// A global agent's original version with the definition version it really had: the stored
/// file's, else the shipped one (`version_to_write`). The profile export carries none, so a
/// restore of it would otherwise drop the version and offer an update to what it already is.
async fn with_global_definition_version(
    state: &AppState,
    id: &AgentId,
    original: Result<serde_json::Value, serde_json::Error>,
) -> Result<serde_json::Value, serde_json::Error> {
    let path = crate::agent_configs::agent_config_path(&state.data_dir, id);
    let stored = tokio::fs::read_to_string(&path).await.ok();
    let kind = crate::definition_updates::ShippedKind::Agents;
    let version = crate::definition_updates::version_to_write(
        kind,
        id.as_str(),
        None,
        stored.as_deref(),
        None,
    );
    original.map(|mut value| {
        if let (Some(version), Some(object)) = (version, value.as_object_mut()) {
            object.insert("definition_version".to_owned(), version.get().into());
        }
        value
    })
}

pub(crate) async fn save_agent(
    state: &AppState,
    entry_opt: Option<&WorkspaceListEntry>,
    mut profile: AgentProfile,
    is_update: bool,
    restored_from: Option<u32>,
    origin: Option<flow_contracts::VersionOrigin>,
) -> Result<(AgentProfile, u32), Spec002ApiError> {
    if entry_opt.is_none() && matches!(profile.runtime, AgentRuntimeConfig::CustomProgram { .. }) {
        let msg = format!(
            "Global agent '{}' uses an unsupported agent kind for /api/agents; use /api/agents/custom",
            profile.id
        );
        return Err(Spec002ApiError::unprocessable(
            msg.clone(),
            vec![FieldValidationError {
                field: "runtime.runtime_kind".to_owned(),
                code: "unsupported_agent_kind".to_owned(),
                message: msg,
            }],
        ));
    }
    let harnesses = build_harness_overviews(
        state.harness_registry.descriptors(),
        state.detection_cache.get().await,
    );
    let mut errors = validate_agent_profile_fields(
        &profile.name,
        &profile.role,
        &profile.runtime,
        &profile.output_contract,
        &harnesses,
    );
    append_agent_security_errors(
        &profile,
        &profile.runtime,
        profile.ui_meta.as_ref(),
        &mut errors,
    );
    errors.extend(crate::definitions::profile_fallback_harness_errors(
        &profile.runtime,
        profile.ui_meta.as_ref(),
        state.harness_registry.as_ref(),
    ));
    errors.extend(flow_engine::agent_profile_rules::loop_guard_errors(
        profile.loop_guard.as_ref(),
    ));
    if !errors.is_empty() {
        return Err(agent_validation_error(errors));
    }
    profile.name = profile.name.trim().to_owned();
    profile.role = profile.role.trim().to_owned();
    profile.runtime = normalize_runtime_config(profile.runtime);
    let registry = state.harness_registry.as_ref();
    // An agent changed for the first time (shipped, or from a plugin) keeps how it was as its
    // original version.
    let history = agent_history_dir_for(&state.data_dir, entry_opt, &profile.id);
    let first_change = is_update && history_is_empty(&history);

    if let Some(entry) = entry_opt {
        let store = open_project_store_for_write(state, &entry.root_path).await?;
        let saved = if is_update {
            let before = if first_change {
                store.db().get_agent(&profile.id, &entry.id).await?
            } else {
                None
            };
            let saved = store.db().update_agent(&profile).await?.ok_or_else(|| {
                Spec002ApiError::not_found(format!("Agent '{}' not found", profile.id))
            })?;
            if let Some(before) = before {
                record_original(&history, agent_history_value(&before, registry)).await;
            }
            saved
        } else {
            store.db().create_agent(&profile).await?
        };
        let rev = record_version_with_origin(
            history,
            agent_history_value(&saved, registry),
            restored_from,
            None,
            origin,
        )
        .await;
        Ok((saved, rev))
    } else {
        // The global save records the original baseline only after the write succeeds.
        let original_before = if first_change {
            match state.db.get_agent(&profile.id).await? {
                Some(before) => {
                    let original = agent_history_value(&before, registry);
                    Some(with_global_definition_version(state, &profile.id, original).await)
                }
                None => None,
            }
        } else {
            None
        };
        persist_global_agent_profile_with_origin(
            &state.db,
            &state.data_dir,
            &profile,
            state.harness_registry.as_ref(),
            PersistAgentOptions {
                is_update,
                restored_from,
                origin,
                original_before,
            },
        )
        .await
    }
}

pub(super) async fn create_agent(
    State(state): State<AppState>,
    Json(req): Json<CreateAgentProfileRequest>,
) -> Result<(StatusCode, HeaderMap, Json<AgentProfile>), Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let target_entry =
        match &req.project_id {
            Some(id) => {
                Some(state.db.get_workspace(id).await?.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Project '{id}' not found"))
                })?)
            }
            None => None,
        };
    crate::library_routes::check_agent_lib_ids(&state, req.project_id.as_ref(), &req.runtime)
        .await?;
    if let Some(hash) = req.avatar_cas_hash.as_deref() {
        check_avatar_blob(&state, target_entry.as_ref(), hash).await?;
    }

    let now = now_utc_ms();
    let profile = AgentProfile {
        id: AgentId::generate(),
        project_id: req.project_id,
        name: req.name,
        role: req.role,
        avatar_cas_hash: req.avatar_cas_hash,
        runtime: req.runtime,
        output_contract: req.output_contract,
        budgets: req.budgets,
        ui_meta: req.ui_meta,
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
        loop_guard: req.loop_guard,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };

    let (created, rev) =
        save_agent(&state, target_entry.as_ref(), profile, false, None, None).await?;
    Ok((StatusCode::CREATED, etag_header(rev), Json(created)))
}

pub(super) async fn get_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(HeaderMap, Json<AgentProfile>), Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let not_found = || Spec002ApiError::not_found(format!("Agent '{agent_id}' not found"));
    let WorkspaceSearch::Found((entry_opt, agent)) =
        find_agent_location(&state, &agent_id, false).await?
    else {
        return Err(not_found());
    };
    let mut shown = vec![agent];
    crate::plugin_definitions::hide_inactive_agents(&state.data_dir, &mut shown).await;
    let agent = shown.pop().ok_or_else(not_found)?;
    let rev = agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &agent.id)
        .map_or(0, |dir| current_revision(&dir));
    Ok((etag_header(rev), Json(agent)))
}

pub(super) async fn update_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateAgentProfileRequest>,
) -> Result<Response, Spec002ApiError> {
    if let Some(err) = wire_origin_error(req.origin.as_ref()) {
        return Err(Spec002ApiError::unprocessable(
            err.message.clone(),
            vec![err],
        ));
    }
    let _write_guard = lock_definition_writes().await;
    let agent_id = AgentId::new(id);
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let history_dir = agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &existing.id)
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    if let Some(conflict) = check_if_match_response(
        &headers,
        &history_dir,
        flow_contracts::VersionedEntityKind::Agent,
    ) {
        return Ok(conflict);
    }
    crate::library_routes::check_agent_lib_ids(&state, existing.project_id.as_ref(), &req.runtime)
        .await?;
    if let Some(hash) = (req.avatar_cas_hash.as_deref())
        .filter(|hash| existing.avatar_cas_hash.as_deref() != Some(*hash))
    {
        check_avatar_blob(&state, entry_opt.as_ref(), hash).await?;
    }
    let runtime = locked_agent_runtime(&existing.runtime, req.runtime)?;

    let existing_avatar_file = existing
        .ui_meta
        .as_ref()
        .and_then(|meta| meta.avatar_file.clone());
    let existing_commands =
        (existing.ui_meta.as_ref()).and_then(|m| m.coordinator_commands.clone());
    let ui_meta = match req.ui_meta {
        Some(mut next) => {
            next.avatar_file = existing_avatar_file;
            // The agent form sends no commands: left out keeps them, a list replaces them.
            if next.coordinator_commands.is_none() {
                next.coordinator_commands = existing_commands;
            }
            Some(next)
        }
        None => existing.ui_meta,
    };
    // An edit of a plugin's agent is the user's own copy (PLUGDEF-01).
    let ui_meta = ui_meta.map(|meta| AgentUiMetadata {
        source_plugin_id: None,
        ..meta
    });

    let updated_profile = AgentProfile {
        id: existing.id,
        project_id: existing.project_id,
        name: req.name,
        role: req.role,
        avatar_cas_hash: req.avatar_cas_hash,
        runtime,
        output_contract: req.output_contract,
        budgets: req.budgets,
        ui_meta,
        created_at_utc_ms: existing.created_at_utc_ms,
        updated_at_utc_ms: now_utc_ms().max(existing.created_at_utc_ms.saturating_add(1)),
        loop_guard: req.loop_guard.or(existing.loop_guard),
        archived_at_utc_ms: existing.archived_at_utc_ms,
        deleted_at_utc_ms: existing.deleted_at_utc_ms,
    };

    let (saved, new_rev) = save_agent(
        &state,
        entry_opt.as_ref(),
        updated_profile,
        true,
        None,
        req.origin,
    )
    .await?;
    Ok((etag_header(new_rev), Json(saved)).into_response())
}

/// A picture an agent names by its CAS address: only a project agent may name one, and only one
/// stored in its own project's workspace. A global agent's picture is part of its definition
/// (its picture file beside it), never a blob of some project. Anything else is a 422 on
/// `avatar_cas_hash`.
async fn check_avatar_blob(
    state: &AppState,
    entry_opt: Option<&WorkspaceListEntry>,
    hash: &str,
) -> Result<(), Spec002ApiError> {
    use flow_contracts::AssetStore as _;
    let refused = |code: &str, message: &str| {
        Spec002ApiError::unprocessable(
            message.to_owned(),
            vec![FieldValidationError {
                field: "avatar_cas_hash".to_owned(),
                code: code.to_owned(),
                message: message.to_owned(),
            }],
        )
    };
    let Some(entry) = entry_opt else {
        let message = "A global agent keeps its picture beside its definition: upload it as the agent's picture file instead.";
        return Err(refused("avatar_global_agent", message));
    };
    let store = open_project_store_for_write(state, &entry.root_path).await?;
    let hash = flow_contracts::Blake3Hash::new(hash);
    if store.asset_store().blob_path(&hash).is_ok() {
        return Ok(());
    }
    let message = "Upload the picture to this project first: it holds no picture at this address.";
    Err(refused("avatar_not_stored", message))
}

/// Deletes an agent profile. For global agents, removes `{data_dir}/agents/{id}.json` first and
/// then the SQLite index row; a shipped definition in `definitions/agents/` deleted through this
/// route comes back at the next daemon start.
pub(super) async fn delete_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let agent_id = AgentId::new(id);
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let store_opt = match entry_opt.as_ref() {
        Some(entry) => Some(open_project_store_for_write(&state, &entry.root_path).await?),
        None => None,
    };

    let loaded_flow_ids: HashSet<String> = flows::load_flow_definition_configs(&state)
        .await?
        .into_iter()
        .map(|cfg| cfg.flow_id.0)
        .collect();

    let mut all_usages = Vec::new();
    let mut entries = state.db.list_workspaces().await?;
    entries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    for entry in entries {
        if let WorkspaceLookup::Open(store) = state
            .workspaces
            .lookup_for_write_search(&entry.root_path)
            .await?
        {
            all_usages.extend(
                store
                    .db()
                    .find_agent_flow_usages(&entry.id, &entry.name, &agent_id)
                    .await?,
            );
        }
    }
    let usages: Vec<_> = all_usages
        .into_iter()
        .filter(|usage| loaded_flow_ids.contains(usage.flow_template_id.as_str()))
        .collect();
    if !usages.is_empty() {
        let usage_summary = usages
            .iter()
            .map(|usage| {
                format!(
                    "{} ({} / {})",
                    usage.project_name, usage.flow_template_id, usage.slot_key
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let message = format!(
            "Agent '{}' is currently assigned to flow slot(s) and cannot be deleted: {usage_summary}",
            existing.name
        );

        return Err(Spec002ApiError::conflict(
            message.clone(),
            vec![FieldValidationError {
                field: "id".to_owned(),
                code: "agent_in_use".to_owned(),
                message,
            }],
        ));
    }

    let trashed = if existing.project_id.is_none() {
        crate::definition_trash::trash_global_agent(
            &state.data_dir,
            &agent_id,
            &existing.name,
            now_utc_ms(),
        )
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to trash agent files: {err}")))?
    } else {
        false
    };

    let deleted = match store_opt {
        Some(store) => store.db().delete_agent(&agent_id).await?,
        None => state.db.delete_agent(&agent_id).await?,
    };
    if !deleted {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    }

    if !trashed
        && let Err(err) = crate::avatar::remove_agent_avatar_files(
            &state.data_dir,
            entry_opt.as_ref().map(|entry| entry.root_path.as_path()),
            &agent_id,
        )
        .await
    {
        tracing::warn!(
            agent_id = %agent_id,
            error = %err,
            "agent deleted, but failed to remove avatar file"
        );
    }

    if let Some(entry) = entry_opt.as_ref()
        && let Some(history_dir) =
            flow_contracts::WorkspacePaths::of(&entry.root_path).agent_history_dir(&agent_id)
        && let Err(err) = tokio::fs::remove_dir_all(&history_dir).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(
            agent_id = %agent_id,
            path = %history_dir.display(),
            error = %err,
            "project agent deleted, but failed to remove history directory"
        );
    }

    Ok(StatusCode::NO_CONTENT)
}

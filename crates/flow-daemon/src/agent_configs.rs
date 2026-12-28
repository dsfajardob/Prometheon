#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    AGENT_FILE_SCHEMA_VERSION, AgentBackingKind, AgentCategory, AgentConfigFile,
    AgentConfigFileDocument, AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, EffortId,
    FieldValidationError, FlowConfigFile, FlowEngineBackend, FlowGraph, HarnessCommandReport,
    HarnessDescriptor, HarnessDetection, HarnessId, HarnessOverview, HarnessRegistry,
    InvocationPreview, InvocationPreviewRequest, LoginState, RunHarnessCommandRequest,
    ToolPermissions, now_utc_ms,
};
use flow_engine::{
    TurnRoundFlowEngine,
    agent_profile_rules::{loop_guard_errors, validate_output_contract},
    validate_coordinator_commands,
};
use flow_harnesses::{
    DEFAULT_COMMAND_TIMEOUT, RunHarnessCommandError, known_harness_ids, preview_invocation,
    provider_detect::with_checked_version_notice, run_harness_command,
};

use crate::{
    db::DaemonDb,
    definition_updates::{ShippedKind, offered_version, version_to_write},
    definitions::{
        agent_cli_id_errors, agent_runtime_cli_id_errors, atomic_write_file,
        build_harness_registry, collect_definition_sources, content_hash, definition_sort_key,
        ensure_flow_config_cli_ids, ensure_no_secret, json_stem,
        load_agent_definition_entries_from, load_flow_definition_entries_from, parse_json_defs,
        profile_fallback_harness_errors, rollback_file, typed_fallback_harness_errors,
        typed_fallback_id_errors, validate_definition_source, write_legacy_export_file,
    },
    error::{DaemonError, Spec002ApiError},
    flow_configs::detect_raw_command_nodes_in_json,
    plugin_definitions,
    projects_db::ProjectsDbError,
    projects_routes::locked_agent_runtime,
    routes::AppState,
    stored_files::definition_file_body,
};

const AGENTS_SUBDIR: &str = "agents";

// ─── AGENT CONFIG FILE STORE ────────────────────────────────────────────────

/// Validates that `agent_id` contains only safe ASCII alphanumeric, `_`, or `-` characters.
pub fn validate_safe_agent_id(agent_id: &AgentId) -> std::io::Result<&str> {
    let raw = agent_id.as_str();
    if !raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(raw)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Invalid agent id '{raw}' for config file path"),
        ))
    }
}

/// Returns the deterministic path `{data_dir}/agents/{agent_id}.json`, neutralizing any unsafe
/// characters so path traversal is impossible.
#[must_use]
pub fn agent_config_path(data_dir: &Path, agent_id: &AgentId) -> PathBuf {
    let safe_stem = match validate_safe_agent_id(agent_id) {
        Ok(valid) => valid.to_owned(),
        Err(_) => {
            let sanitized: String = agent_id
                .as_str()
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect();
            if sanitized.is_empty() {
                "invalid_agent".to_owned()
            } else {
                sanitized
            }
        }
    };
    data_dir
        .join(AGENTS_SUBDIR)
        .join(format!("{safe_stem}.json"))
}

fn backing_kind_for_profile(profile: &AgentProfile) -> AgentBackingKind {
    profile
        .ui_meta
        .as_ref()
        .and_then(|meta| meta.backing_kind)
        .unwrap_or(AgentBackingKind::ConfigFile)
}

/// Builds a declarative [`AgentConfigFile`] ([`AGENT_FILE_SCHEMA_VERSION`]) for any `CliHarness` agent,
/// preserving its `AgentBackingKind` (`CliHarnessClass` or `ConfigFile`).
#[must_use]
pub fn export_agent_config_file(
    profile: &AgentProfile,
    registry: &dyn HarnessRegistry,
) -> Option<AgentConfigFile> {
    let AgentRuntimeConfig::CliHarness {
        provider,
        model,
        effort,
        system_prompt,
        main_prompt,
        tools,
        asset_worker,
    } = &profile.runtime
    else {
        return None;
    };

    let backend = registry.get(provider)?;
    let ui_meta = profile.ui_meta.as_ref();
    let backing_kind = backing_kind_for_profile(profile);

    let capabilities = ui_meta
        .and_then(|meta| meta.capabilities.clone())
        .unwrap_or_else(|| backend.capabilities());

    Some(AgentConfigFile {
        extra: Default::default(),
        plugins: ui_meta.and_then(|meta| meta.plugins.clone()),
        coordinator_commands: ui_meta.and_then(|meta| meta.coordinator_commands.clone()),
        schema_version: AGENT_FILE_SCHEMA_VERSION,
        agent_id: profile.id.clone(),
        name: profile.name.clone(),
        role: profile.role.clone(),
        category: ui_meta.map_or(AgentCategory::None, |meta| meta.category),
        backing_kind: Some(backing_kind),
        harness_class: backend.class_name().to_owned(),
        provider: provider.clone(),
        model: model.clone(),
        effort: effort.clone(),
        system_prompt: system_prompt.clone(),
        main_prompt: main_prompt.clone(),
        output_contract: profile.output_contract.clone(),
        tools: tools.clone(),
        fallback_models: ui_meta
            .map(|meta| meta.fallback_models.clone())
            .unwrap_or_default(),
        fallback_when_judging: ui_meta.is_some_and(|meta| meta.fallback_when_judging),
        fallbacks: ui_meta.and_then(|meta| meta.fallbacks.clone()),
        capabilities,
        budgets: profile.budgets.clone(),
        icon_glyph: ui_meta.and_then(|meta| meta.icon_glyph.clone()),
        icon_color: ui_meta.and_then(|meta| meta.icon_color.clone()),
        context_mode: ui_meta.and_then(|meta| meta.context_mode),
        env_names: ui_meta.and_then(|meta| meta.env_names.clone()),
        sort_index: ui_meta.and_then(|meta| meta.sort_index),
        runtime_kind: None,
        source_path: None,
        approved_hash: None,
        recognized_framework: None,
        custom_program_enabled: None,
        library_item_id: None,
        entry_rel_path: None,
        declared_env_names: None,
        declared_timeout_secs: None,
        model_hint: None,
        declaration_hash: None,
        declared_inputs: None,
        declared_outputs: None,
        loop_guard: profile.loop_guard,
        // The profile does not carry it: a write keeps the stored file's.
        definition_version: None,
        asset_worker: asset_worker.clone(),
    })
}

/// Builds a declarative [`AgentConfigFile`] ([`AGENT_FILE_SCHEMA_VERSION`]) for a `CustomProgram` agent.
#[must_use]
pub fn export_custom_program_config_file(profile: &AgentProfile) -> Option<AgentConfigFile> {
    let AgentRuntimeConfig::CustomProgram {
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
    } = &profile.runtime
    else {
        return None;
    };
    let ui = profile.ui_meta.as_ref();
    Some(AgentConfigFile {
        extra: Default::default(),
        plugins: ui.and_then(|m| m.plugins.clone()),
        // A custom program runs no CLI, so it cannot coordinate.
        coordinator_commands: None,
        schema_version: AGENT_FILE_SCHEMA_VERSION,
        agent_id: profile.id.clone(),
        name: profile.name.clone(),
        role: profile.role.clone(),
        category: ui.map_or(AgentCategory::Dev, |m| m.category),
        backing_kind: Some(AgentBackingKind::ConfigFile),
        harness_class: "CustomProgram".to_owned(),
        provider: HarnessId::new(String::new()),
        model: String::new(),
        effort: None,
        system_prompt: String::new(),
        main_prompt: String::new(),
        output_contract: profile.output_contract.clone(),
        tools: ToolPermissions {
            read: false,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        },
        fallback_models: Vec::new(),
        fallback_when_judging: false,
        fallbacks: None,
        capabilities: Vec::new(),
        budgets: profile.budgets.clone(),
        icon_glyph: ui.and_then(|m| m.icon_glyph.clone()),
        icon_color: ui.and_then(|m| m.icon_color.clone()),
        context_mode: ui.and_then(|m| m.context_mode),
        env_names: ui
            .and_then(|m| m.env_names.clone())
            .or_else(|| declared_env_names.clone()),
        sort_index: ui.and_then(|m| m.sort_index),
        runtime_kind: Some("custom_program".to_owned()),
        source_path: Some(source_path.to_string_lossy().into_owned()),
        approved_hash: approved_hash.clone(),
        recognized_framework: recognized_framework.clone(),
        custom_program_enabled: Some(*enabled),
        library_item_id: library_item_id.clone(),
        entry_rel_path: entry_rel_path.clone(),
        declared_env_names: declared_env_names.clone(),
        declared_timeout_secs: *declared_timeout_secs,
        model_hint: model_hint.clone(),
        declaration_hash: declaration_hash.clone(),
        declared_inputs: declared_inputs.clone(),
        declared_outputs: declared_outputs.clone(),
        loop_guard: profile.loop_guard,
        // The profile does not carry it: a write keeps the stored file's.
        definition_version: None,
        asset_worker: None,
    })
}

/// A custom program cannot be an asset worker: a file of one with an `asset_worker` block is
/// refused (`unsupported_runtime_kind`), never loaded without its block.
fn custom_program_asset_worker_error(cfg: &AgentConfigFile) -> Option<FieldValidationError> {
    let both = cfg.runtime_kind.as_deref() == Some("custom_program") && cfg.asset_worker.is_some();
    both.then(|| FieldValidationError {
        field: "asset_worker".to_owned(),
        code: "unsupported_runtime_kind".to_owned(),
        message: "A custom program cannot be an asset worker.".to_owned(),
    })
}

/// Validates a declarative [`AgentConfigFile`] and materializes a strictly typed [`AgentProfile`].
pub fn agent_profile_from_config_file(
    cfg: &AgentConfigFile,
    registry: &dyn HarnessRegistry,
    ts_ms: i64,
) -> Result<AgentProfile, String> {
    if cfg.schema_version != AGENT_FILE_SCHEMA_VERSION {
        return Err(format!(
            "unsupported agent config schema_version {}; expected {AGENT_FILE_SCHEMA_VERSION}",
            cfg.schema_version
        ));
    }

    validate_safe_agent_id(&cfg.agent_id).map_err(|err| err.to_string())?;

    let trimmed_name = cfg.name.trim();
    if trimmed_name.is_empty() {
        return Err("agent config 'name' must not be empty".to_owned());
    }

    let trimmed_role = cfg.role.trim();
    if trimmed_role.is_empty() {
        return Err("agent config 'role' must not be empty".to_owned());
    }
    if let Some(err) = validate_coordinator_commands(cfg).into_iter().next() {
        return Err(err.message);
    }
    if cfg.runtime_kind.as_deref() == Some("custom_program") {
        if let Some(err) = custom_program_asset_worker_error(cfg) {
            return Err(err.message);
        }
        let src = cfg
            .source_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "custom_program agent config missing 'source_path'".to_owned())?;
        if let Some(names) = &cfg.declared_env_names
            && let Some(bad) = names
                .iter()
                .find(|n| !flow_engine::custom_program::is_valid_env_var_name(n))
        {
            return Err(format!("invalid declared_env_name '{bad}'"));
        }
        ensure_no_secret(cfg).map_err(|err| err.message)?;
        return Ok(AgentProfile {
            id: cfg.agent_id.clone(),
            project_id: None,
            name: trimmed_name.to_owned(),
            role: trimmed_role.to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CustomProgram {
                source_path: PathBuf::from(src),
                approved_hash: cfg.approved_hash.clone(),
                recognized_framework: cfg.recognized_framework.clone(),
                enabled: cfg.custom_program_enabled.unwrap_or(false),
                library_item_id: cfg.library_item_id.clone(),
                entry_rel_path: cfg.entry_rel_path.clone(),
                declared_env_names: cfg.declared_env_names.clone(),
                declared_timeout_secs: cfg.declared_timeout_secs,
                model_hint: cfg.model_hint.clone(),
                declaration_hash: cfg.declaration_hash.clone(),
                declared_inputs: cfg.declared_inputs.clone(),
                declared_outputs: cfg.declared_outputs.clone(),
            },
            output_contract: cfg.output_contract.clone(),
            budgets: cfg.budgets.clone(),
            ui_meta: Some(AgentUiMetadata {
                category: cfg.category,
                icon_glyph: cfg.icon_glyph.clone(),
                icon_color: cfg.icon_color.clone(),
                stop_on_repeat: true,
                backing_kind: Some(AgentBackingKind::ConfigFile),
                harness_class: Some("CustomProgram".to_owned()),
                config_file_path: Some(format!("{AGENTS_SUBDIR}/{}.json", cfg.agent_id)),
                context_mode: cfg.context_mode,
                env_names: cfg
                    .env_names
                    .clone()
                    .or_else(|| cfg.declared_env_names.clone()),
                sort_index: cfg.sort_index,
                plugins: cfg.plugins.clone(),
                legacy_fields: cfg
                    .extra
                    .iter()
                    .filter(|(_, v)| v.is_boolean())
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                ..AgentUiMetadata::default()
            }),
            created_at_utc_ms: ts_ms,
            updated_at_utc_ms: ts_ms,
            loop_guard: cfg.loop_guard,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        });
    }

    let typed = cfg.fallbacks.as_ref().map_or(&[][..], |f| f.entries());
    if let Some(err) = agent_cli_id_errors(
        "",
        "",
        Some(&cfg.model),
        cfg.effort.as_ref().map(EffortId::as_str),
        &cfg.fallback_models,
    )
    .into_iter()
    .chain(typed_fallback_id_errors("", typed))
    .chain(loop_guard_errors(cfg.loop_guard.as_ref()))
    .chain(typed_fallback_harness_errors(
        "",
        typed,
        cfg.tools.shell,
        registry,
    ))
    .next()
    {
        return Err(err.message);
    }
    let Some(backend) = registry.get(&cfg.provider) else {
        let known = known_harness_ids(registry);
        return Err(format!(
            "unknown harness '{}' (known harnesses: {})",
            cfg.provider,
            known.join(", ")
        ));
    };
    // An empty model means the CLI's own default, for a harness that ships no model list.
    let ships_models = registry
        .descriptor(&cfg.provider)
        .is_none_or(|desc| !desc.models.is_empty());
    if cfg.model.trim().is_empty() && ships_models {
        return Err("agent config 'model' must not be empty".to_owned());
    }

    let expected_harness_class = backend.class_name();
    if cfg.harness_class != expected_harness_class {
        return Err(format!(
            "unknown or mismatched harness_class '{}' for provider '{}' (expected '{expected_harness_class}')",
            cfg.harness_class, cfg.provider
        ));
    }

    ensure_no_secret(cfg).map_err(|err| err.message)?;

    let backing_kind = cfg.backing_kind.unwrap_or(AgentBackingKind::ConfigFile);
    let config_file_path = match backing_kind {
        AgentBackingKind::CliHarnessClass => None,
        AgentBackingKind::ConfigFile => Some(format!("{AGENTS_SUBDIR}/{}.json", cfg.agent_id)),
    };

    let resolved_capabilities = if cfg.capabilities.is_empty() {
        backend.capabilities()
    } else {
        cfg.capabilities.clone()
    };

    Ok(AgentProfile {
        id: cfg.agent_id.clone(),
        project_id: None,
        name: trimmed_name.to_owned(),
        role: trimmed_role.to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: cfg.provider.clone(),
            model: cfg.model.trim().to_owned(),
            effort: cfg.effort.clone(),
            system_prompt: cfg.system_prompt.clone(),
            main_prompt: cfg.main_prompt.clone(),
            tools: cfg.tools.clone(),
            asset_worker: cfg.asset_worker.clone(),
        },
        output_contract: cfg.output_contract.clone(),
        budgets: cfg.budgets.clone(),
        ui_meta: Some(AgentUiMetadata {
            category: cfg.category,
            archived: false,
            icon_glyph: cfg.icon_glyph.clone(),
            icon_color: cfg.icon_color.clone(),
            stop_on_repeat: backing_kind == AgentBackingKind::ConfigFile,
            fallback_models: cfg.fallback_models.clone(),
            fallback_when_judging: cfg.fallback_when_judging,
            fallbacks: cfg.fallbacks.clone(),
            quota_windows: Vec::new(),
            backing_kind: Some(backing_kind),
            harness_class: Some(expected_harness_class.to_owned()),
            config_file_path,
            capabilities: Some(resolved_capabilities),
            context_mode: cfg.context_mode,
            env_names: cfg.env_names.clone(),
            sort_index: cfg.sort_index,
            avatar_file: None,
            plugins: cfg.plugins.clone(),
            source_plugin_id: None,
            coordinator_commands: cfg.coordinator_commands.clone(),
            legacy_fields: cfg
                .extra
                .iter()
                .filter(|(_, v)| v.is_boolean())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        }),
        created_at_utc_ms: ts_ms,
        updated_at_utc_ms: ts_ms,
        loop_guard: cfg.loop_guard,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    })
}

fn render_agent_config_json(config: &AgentConfigFile) -> std::io::Result<String> {
    let _ = validate_safe_agent_id(&config.agent_id)?;
    let invalid = |msg: String| std::io::Error::new(std::io::ErrorKind::InvalidInput, msg);
    ensure_no_secret(config).map_err(|e| invalid(e.message))?;
    let typed = config.fallbacks.as_ref().map_or(&[][..], |f| f.entries());
    if let Some(err) = agent_cli_id_errors(
        "",
        "",
        Some(&config.model),
        config.effort.as_ref().map(EffortId::as_str),
        &config.fallback_models,
    )
    .into_iter()
    .chain(typed_fallback_id_errors("", typed))
    .chain(loop_guard_errors(config.loop_guard.as_ref()))
    .chain(validate_coordinator_commands(config))
    .next()
    {
        return Err(invalid(err.message));
    }
    let pretty = serde_json::to_string_pretty(config)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    Ok(format!("{pretty}\n"))
}

/// The text to write for the validated agent `config` over the stored agent file (`stored`: its
/// text, when there is one): a newer file is refused and the keys this writer does not own are
/// kept (see [`definition_file_body`]). Any top-level legacy switch key that `config.plugins`
/// now carries under `switches` is stripped from `stored` so it is written back only in the new
/// form.
pub(crate) fn agent_file_body(
    config: &AgentConfigFile,
    stored: Option<&str>,
) -> Result<String, DaemonError> {
    render_agent_config_json(config)?;
    let migrated_keys: std::collections::BTreeSet<&str> = config
        .plugins
        .iter()
        .flatten()
        .filter_map(|(_, ov)| ov.switches.as_ref())
        .flat_map(|s| s.0.keys().map(String::as_str))
        .collect();
    let cleaned_stored = stored.and_then(|raw| {
        if migrated_keys.is_empty() {
            return None;
        }
        let mut val: serde_json::Value = serde_json::from_str(raw).ok()?;
        let obj = val.as_object_mut()?;
        let mut changed = false;
        for key in &migrated_keys {
            if obj.get(*key).is_some_and(serde_json::Value::is_boolean) {
                obj.remove(*key);
                changed = true;
            }
        }
        changed.then(|| val.to_string())
    });
    definition_file_body(
        config,
        cleaned_stored.as_deref().or(stored),
        &format!("agent '{}'", config.agent_id),
        AGENT_FILE_SCHEMA_VERSION,
    )
}

/// The hash stored in the SQLite agent index for `body`. Mixes in the installed plugins' declared
/// `agent_switches` signature when non-empty so legacy agent files indexed before a switch plugin
/// was installed are automatically re-indexed and migrated once the plugin is installed.
pub(crate) fn agent_index_hash(data_dir: &Path, body: &str) -> String {
    let sig = crate::plugin_context::installed_plugin_switches_signature(data_dir);
    if sig.is_empty() {
        content_hash(body)
    } else {
        content_hash(&format!("{body}\n#switches:{sig}"))
    }
}

/// Validates and atomically writes `{data_dir}/agents/{id}.json` for `config` over the stored
/// file (see [`agent_file_body`]), returning `(path, content_hash)`.
pub(crate) async fn write_agent_config_struct(
    data_dir: &Path,
    config: &AgentConfigFile,
) -> Result<(PathBuf, String), DaemonError> {
    let mut normalized = config.clone();
    let _ = crate::plugin_context::migrate_legacy_for_installed(
        data_dir,
        &mut normalized.extra,
        &mut normalized.plugins,
    );
    let path = agent_config_path(data_dir, &normalized.agent_id);
    let stored = tokio::fs::read_to_string(&path).await.ok();
    let body = agent_file_body(&normalized, stored.as_deref())?;
    let hash = agent_index_hash(data_dir, &body);
    atomic_write_file(&path, &body).await?;
    Ok((path, hash))
}

/// Writes `{data_dir}/agents/{id}.json` first, upserts the SQLite global-agent index row
/// (rolling back on DB error), and records an immutable version in `agents/.history/{id}/`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn persist_global_agent_config_file_first(
    db: &DaemonDb,
    data_dir: &Path,
    profile: &AgentProfile,
    config: &AgentConfigFile,
    is_update: bool,
    restored_from: Option<u32>,
    origin: Option<flow_contracts::VersionOrigin>,
    original_before: Option<Result<serde_json::Value, serde_json::Error>>,
) -> Result<(AgentProfile, u32), Spec002ApiError> {
    let path = agent_config_path(data_dir, &profile.id);
    let previous = tokio::fs::read_to_string(&path).await.ok();
    // A restore writes the restored revision's own version, none included. Otherwise a config
    // without one (one built from a profile) keeps the stored file's, and only a first copy of a
    // shipped agent takes the shipped one.
    let mut config = config.clone();
    config.definition_version = match restored_from {
        Some(rev) => crate::definition_history::restored_agent_version(data_dir, &profile.id, rev),
        None => {
            let (id, incoming) = (profile.id.as_str(), config.definition_version);
            version_to_write(ShippedKind::Agents, id, incoming, previous.as_deref(), None)
        }
    };
    let config = &config;
    let (_, hash) = write_agent_config_struct(data_dir, config)
        .await
        .map_err(|err| {
            // A newer file (409) and a secret kept from the file (422) are the caller's to see;
            // anything else is a failed write.
            if matches!(
                err,
                DaemonError::NewerStore(_) | DaemonError::FieldValidation(_)
            ) {
                return err.into();
            }
            let detail = match err {
                DaemonError::Io(io) => io.to_string(),
                other @ (DaemonError::Validation(_)
                | DaemonError::FieldValidation(_)
                | DaemonError::Unprocessable(_)
                | DaemonError::NotFound(_)
                | DaemonError::BadRequest(_)
                | DaemonError::Database(_)
                | DaemonError::Contract(_)
                | DaemonError::Engine(_)
                | DaemonError::Locked(_)
                | DaemonError::DataDirLocked { .. }
                | DaemonError::Serialization(_)
                | DaemonError::Internal(_)
                | DaemonError::Conflict { .. }
                | DaemonError::NewerStore(_)
                | DaemonError::MigrationFailed { .. }
                | DaemonError::NonLoopbackBind(_)) => other.to_string(),
            };
            Spec002ApiError::internal(format!("Failed to write agent config file: {detail}"))
        })?;
    let db_res = if is_update {
        db.update_agent_with_hash(profile, &hash)
            .await
            .map_err(Spec002ApiError::from)
            .and_then(|opt| {
                opt.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Agent '{}' not found", profile.id))
                })
            })
    } else {
        db.create_agent_with_hash(profile, &hash)
            .await
            .map_err(Spec002ApiError::from)
    };
    let saved = match db_res {
        Ok(saved) => saved,
        Err(err) => {
            rollback_file(&path, previous.as_deref()).await;
            return Err(err);
        }
    };
    let history = crate::definition_history::agent_history_dir_for(data_dir, None, &saved.id);
    if let Some(before_val) = original_before {
        crate::definition_history::record_original(&history, before_val).await;
    }
    let rev = crate::definition_history::record_version_with_origin(
        history,
        serde_json::to_value(config),
        restored_from,
        None,
        origin,
    )
    .await;
    Ok((saved, rev))
}

/// Validates `profile`, writes `{data_dir}/agents/{id}.json` first, and persists the global-agent
/// index row in SQLite.
pub async fn persist_global_agent_profile_file_first(
    db: &DaemonDb,
    data_dir: &Path,
    profile: &AgentProfile,
    registry: &dyn HarnessRegistry,
    is_update: bool,
    restored_from: Option<u32>,
) -> Result<(AgentProfile, u32), Spec002ApiError> {
    persist_global_agent_profile_with_origin(
        db,
        data_dir,
        profile,
        registry,
        is_update,
        restored_from,
        None,
        None,
    )
    .await
}

/// [`persist_global_agent_profile_file_first`] recording where the save comes from, and optionally
/// storing `original_before` as the baseline revision only after the save succeeds.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn persist_global_agent_profile_with_origin(
    db: &DaemonDb,
    data_dir: &Path,
    profile: &AgentProfile,
    registry: &dyn HarnessRegistry,
    is_update: bool,
    restored_from: Option<u32>,
    origin: Option<flow_contracts::VersionOrigin>,
    original_before: Option<Result<serde_json::Value, serde_json::Error>>,
) -> Result<(AgentProfile, u32), Spec002ApiError> {
    let _ = validate_safe_agent_id(&profile.id).map_err(|err| {
        let msg = err.to_string();
        Spec002ApiError::unprocessable(
            msg.clone(),
            vec![FieldValidationError {
                field: "id".to_owned(),
                code: "invalid_agent_id".to_owned(),
                message: msg,
            }],
        )
    })?;
    ensure_no_secret(profile)?;
    let (runtime, ui_meta) = (&profile.runtime, profile.ui_meta.as_ref());
    if let Some(err) = agent_runtime_cli_id_errors(runtime, ui_meta)
        .into_iter()
        .chain(profile_fallback_harness_errors(runtime, ui_meta, registry))
        .next()
    {
        return Err(Spec002ApiError::unprocessable(
            err.message.clone(),
            vec![err],
        ));
    }
    let Some(config) = export_agent_config_file(profile, registry) else {
        let msg = format!(
            "Global agent '{}' uses an unsupported agent kind with no config file representation",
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
    };
    persist_global_agent_config_file_first(
        db,
        data_dir,
        profile,
        &config,
        is_update,
        restored_from,
        origin,
        original_before,
    )
    .await
}

/// Validates and persists a global `CustomProgram` agent to `{data_dir}/agents/{id}.json` first.
pub async fn persist_global_custom_program_file_first(
    db: &DaemonDb,
    data_dir: &Path,
    profile: &AgentProfile,
    is_update: bool,
    restored_from: Option<u32>,
) -> Result<(AgentProfile, u32), Spec002ApiError> {
    validate_safe_agent_id(&profile.id)
        .map_err(|e| Spec002ApiError::unprocessable(e.to_string(), vec![]))?;
    ensure_no_secret(profile)?;
    let cfg = export_custom_program_config_file(profile)
        .ok_or_else(|| Spec002ApiError::unprocessable("Agent is not a CustomProgram", vec![]))?;
    persist_global_agent_config_file_first(
        db,
        data_dir,
        profile,
        &cfg,
        is_update,
        restored_from,
        None,
        None,
    )
    .await
}

/// Deletes `{data_dir}/agents/{id}.json` if present.
pub async fn delete_agent_config_file_on_disk(
    data_dir: &Path,
    agent_id: &AgentId,
) -> std::io::Result<()> {
    let _ = validate_safe_agent_id(agent_id)?;
    let path = agent_config_path(data_dir, agent_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Loads the [`AgentConfigFileDocument`] for `profile`, rendering in memory without writing to
/// disk when `{data_dir}/agents/{id}.json` is absent.
pub async fn load_agent_config_document(
    data_dir: &Path,
    profile: &AgentProfile,
    registry: &dyn HarnessRegistry,
) -> Result<AgentConfigFileDocument, std::io::Error> {
    let safe_id = validate_safe_agent_id(&profile.id)?;

    match &profile.runtime {
        AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            ..
        } => {
            let backend = registry.get(provider).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "Unknown harness '{}' (known harnesses: {})",
                        provider,
                        known_harness_ids(registry).join(", ")
                    ),
                )
            })?;
            let desc = registry.descriptor(provider);
            let harness_class = backend.class_name().to_owned();
            if backing_kind_for_profile(profile) == AgentBackingKind::CliHarnessClass {
                let commands = desc
                    .as_ref()
                    .map(|d| d.commands.clone())
                    .unwrap_or_default();
                let binary_name = desc
                    .as_ref()
                    .map_or(backend.binary_name(), |d| d.binary_name.as_str());
                let capabilities = profile
                    .ui_meta
                    .as_ref()
                    .and_then(|meta| meta.capabilities.clone())
                    .unwrap_or_else(|| backend.capabilities());
                let class_binding = serde_json::json!({
                    "backing_kind": AgentBackingKind::CliHarnessClass,
                    "agent_id": profile.id,
                    "name": profile.name,
                    "role": profile.role,
                    "provider": provider,
                    "harness_class": harness_class,
                    "binary_name": binary_name,
                    "model": model,
                    "effort": effort,
                    "capabilities": capabilities,
                    "commands": commands,
                });
                let raw_json = serde_json::to_string_pretty(&class_binding)
                    .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

                return Ok(AgentConfigFileDocument {
                    agent_id: profile.id.clone(),
                    backing_kind: AgentBackingKind::CliHarnessClass,
                    harness_class,
                    file_path: None,
                    config: None,
                    raw_json,
                    update_available_version: None,
                });
            }

            let disk_path = agent_config_path(data_dir, &profile.id);
            let (raw_json, file_path) = match tokio::fs::read_to_string(&disk_path).await {
                Ok(text) => (text, Some(format!("{AGENTS_SUBDIR}/{safe_id}.json"))),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let config = export_agent_config_file(profile, registry).ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            "Agent does not have a declarative config file",
                        )
                    })?;
                    let pretty = serde_json::to_string_pretty(&config).map_err(|ser_err| {
                        std::io::Error::new(std::io::ErrorKind::InvalidData, ser_err)
                    })?;
                    (format!("{pretty}\n"), None)
                }
                Err(err) => return Err(err),
            };

            let config: Option<AgentConfigFile> = serde_json::from_str(&raw_json).ok();
            // Only a user file is offered a newer shipped version: without one the agent follows
            // the shipped definition already.
            let update_available_version = (config.as_ref())
                .filter(|_| file_path.is_some())
                .and_then(|cfg| {
                    offered_version(
                        ShippedKind::Agents,
                        profile.id.as_str(),
                        cfg.definition_version,
                    )
                });

            Ok(AgentConfigFileDocument {
                agent_id: profile.id.clone(),
                backing_kind: AgentBackingKind::ConfigFile,
                harness_class,
                file_path,
                config,
                raw_json,
                update_available_version,
            })
        }
        AgentRuntimeConfig::CustomProgram { .. } => {
            let disk_path = agent_config_path(data_dir, &profile.id);
            let (raw_json, file_path) = match tokio::fs::read_to_string(&disk_path).await {
                Ok(text) => (text, Some(format!("{AGENTS_SUBDIR}/{safe_id}.json"))),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let cfg = export_custom_program_config_file(profile).ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::NotFound, "Missing config")
                    })?;
                    let pretty = serde_json::to_string_pretty(&cfg)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                    (format!("{pretty}\n"), None)
                }
                Err(err) => return Err(err),
            };
            let config: Option<AgentConfigFile> = serde_json::from_str(&raw_json).ok();
            Ok(AgentConfigFileDocument {
                agent_id: profile.id.clone(),
                backing_kind: AgentBackingKind::ConfigFile,
                harness_class: "CustomProgram".to_owned(),
                file_path,
                config,
                raw_json,
                update_available_version: None,
            })
        }
    }
}

// ─── EXTERNAL DEFINITION LOADERS (AGENTS & FLOW TEMPLATES) ─────────────────

/// Loads all pre-configured global agents from `definitions/agents/*.json` (or embedded fallback),
/// ordered by optional `sort_index` then ascending `agent_id`.
#[must_use]
pub fn preconfigured_agent_profiles() -> Vec<AgentProfile> {
    let registry = build_harness_registry(None);
    let ts_ms = now_utc_ms();
    let mut loaded: Vec<(Option<u32>, AgentProfile)> = parse_json_defs(
        load_agent_definition_entries_from(None),
        |_file_name, cfg: AgentConfigFile| {
            let sort_index = cfg.sort_index;
            agent_profile_from_config_file(&cfg, registry.as_ref(), ts_ms)
                .map(|profile| (sort_index, profile))
        },
    )
    .into_iter()
    .map(|(_, item, _)| item)
    .collect();

    loaded.sort_by(|(sort_a, prof_a), (sort_b, prof_b)| {
        definition_sort_key(*sort_a, prof_a.id.as_str())
            .cmp(&definition_sort_key(*sort_b, prof_b.id.as_str()))
    });
    loaded.into_iter().map(|(_, profile)| profile).collect()
}

/// Pure merge preserving app-owned state (`avatar_cas_hash`, `avatar_file`, `archived`,
/// `quota_windows`) from `existing` when rebuilding a row from an updated definition file.
#[must_use]
pub fn preserve_agent_app_state(
    existing: &AgentProfile,
    mut rebuilt: AgentProfile,
) -> AgentProfile {
    rebuilt
        .avatar_cas_hash
        .clone_from(&existing.avatar_cas_hash);
    rebuilt.created_at_utc_ms = existing.created_at_utc_ms;
    if let (Some(prev_meta), Some(next_meta)) = (&existing.ui_meta, &mut rebuilt.ui_meta) {
        next_meta.archived = prev_meta.archived;
        next_meta.quota_windows.clone_from(&prev_meta.quota_windows);
        next_meta.avatar_file.clone_from(&prev_meta.avatar_file);
    }
    rebuilt
}

fn is_untouched_seeded_copy(
    user_path: &Path,
    row: &AgentProfile,
    registry: &dyn HarnessRegistry,
) -> bool {
    let raw = match std::fs::read_to_string(user_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    let (Ok(mut disk_cfg), Some(mut row_cfg)) = (
        serde_json::from_str::<AgentConfigFile>(&raw),
        export_agent_config_file(row, registry),
    ) else {
        return false;
    };
    let _ = disk_cfg
        .backing_kind
        .get_or_insert(AgentBackingKind::ConfigFile);
    let _ = row_cfg
        .backing_kind
        .get_or_insert(AgentBackingKind::ConfigFile);
    disk_cfg == row_cfg
}

/// Rebuilds the SQLite global-agent index from shipped `definitions/agents/*.json` (via
/// `custom_definitions_root` or default definitions root / embedded fallback) overlaid by user
/// files in `{data_dir}/agents/*.json`, without copying shipped definitions into `data_dir`.
///
/// Pre-upgrade rows (`content_hash IS NULL`) follow D-060 ("the row wins once"): exported once to
/// `{data_dir}/agents/{id}.json` (renaming any differing existing file to `.{id}.json.pre-upgrade`)
/// and hash-stamped. Exception: an untouched seeded copy of a shipped preset (`created_at ==
/// updated_at` and file equal to the row) is removed so the shipped definition wins; archiving a
/// shipped preset counts as a change (the update route moves `updated_at`), so an archived preset
/// becomes the user's own copy and no longer follows shipped updates.
pub async fn seed_preconfigured_agents_from_dir(
    db: &DaemonDb,
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
    registry: &dyn HarnessRegistry,
) -> Result<(), DaemonError> {
    let db_err = |err: ProjectsDbError| DaemonError::Database(err.to_string());
    let existing = db.list_agent_hashes().await.map_err(db_err)?;
    let shipped = load_agent_definition_entries_from(custom_definitions_root);
    let shipped_by_stem: HashMap<String, (String, String)> = shipped
        .iter()
        .filter_map(|(name, body)| {
            json_stem(name).map(|s| (s.to_owned(), (name.clone(), body.clone())))
        })
        .collect();
    let (mut sources, can_prune) =
        collect_definition_sources(shipped, Some(&data_dir.join(AGENTS_SUBDIR)));

    if can_prune {
        for (id, hash_opt) in &existing {
            if hash_opt.is_some() && !sources.contains_key(id) {
                db.delete_agent(&AgentId::new(id.clone()))
                    .await
                    .map_err(db_err)?;
            }
        }
    }

    let mut skip_rebuild: HashSet<String> = HashSet::new();
    for (id, hash_opt) in &existing {
        if hash_opt.is_some() {
            continue;
        }
        if !can_prune {
            skip_rebuild.insert(id.clone());
            continue;
        }
        let Some(row) = db
            .get_agent(&AgentId::new(id.clone()))
            .await
            .map_err(db_err)?
        else {
            continue;
        };
        // Exception for untouched shipped presets: archiving a shipped preset counts as a change
        // (the update route moves `updated_at`), so an archived preset becomes the user's own
        // copy and no longer follows shipped updates.
        if let Some(shipped_source) = shipped_by_stem.get(id)
            && row.created_at_utc_ms == row.updated_at_utc_ms
            && is_untouched_seeded_copy(&agent_config_path(data_dir, &row.id), &row, registry)
        {
            match delete_agent_config_file_on_disk(data_dir, &row.id).await {
                Ok(()) => {
                    sources.insert(id.clone(), Some(shipped_source.clone()));
                    continue;
                }
                Err(err) => {
                    tracing::warn!(agent_id = %row.id, error = %err, "failed to remove legacy seeded agent copy")
                }
            }
        }
        skip_rebuild.insert(id.clone());
        let Some(cfg) = export_agent_config_file(&row, registry) else {
            tracing::warn!(agent_id = %row.id, "leaving legacy agent row unexported because it has no config file representation");
            continue;
        };
        let export_res = match render_agent_config_json(&cfg) {
            Ok(body) => {
                write_legacy_export_file(&agent_config_path(data_dir, &row.id), &body).await
            }
            Err(err) => Err(err),
        };
        match export_res {
            Ok(hash) => db
                .set_agent_content_hash(&row.id, &hash)
                .await
                .map_err(db_err)?,
            Err(err) => {
                tracing::warn!(agent_id = %row.id, error = %err, "leaving legacy agent row unexported")
            }
        }
    }

    let ts_ms = now_utc_ms();
    // Shipped and user files first: a contributed agent never takes their name.
    let from_plugin = |s: &Option<(String, String)>| {
        (s.as_ref()).is_some_and(|(label, _)| plugin_definitions::source_plugin_id(label).is_some())
    };
    let mut sources: Vec<_> = sources.into_iter().collect();
    sources.sort_by_key(|(_, s)| from_plugin(s));
    let switch_sig = crate::plugin_context::installed_plugin_switches_signature(data_dir);
    for (stem, source_opt) in sources {
        if skip_rebuild.contains(&stem) || (!can_prune && existing.contains_key(&stem)) {
            continue;
        }
        let Some((label, raw_json)) = source_opt else {
            continue;
        };
        let hash = if switch_sig.is_empty() {
            content_hash(&raw_json)
        } else {
            content_hash(&format!("{raw_json}\n#switches:{switch_sig}"))
        };
        if existing.get(&stem).and_then(Option::as_deref) == Some(hash.as_str()) {
            continue;
        }
        let source = (stem.as_str(), label.as_str(), raw_json.as_str());
        let _ = index_agent_source(db, data_dir, &existing, source, &hash, registry, ts_ms).await?;
    }

    Ok(())
}

/// Indexes one agent definition source `(stem, label, raw_json)` under the content hash `hash`,
/// keeping the app state of the row it replaces; `existing` is the index (id to hash) before this
/// write. False when the source does not validate or its name is taken (each logged). Split out
/// of [`seed_preconfigured_agents_from_dir`]; installing a shipped agent indexes it the same way.
pub(crate) async fn index_agent_source(
    db: &DaemonDb,
    data_dir: &Path,
    existing: &BTreeMap<String, Option<String>>,
    (stem, label, raw_json): (&str, &str, &str),
    hash: &str,
    registry: &dyn HarnessRegistry,
    ts_ms: i64,
) -> Result<bool, DaemonError> {
    let db_err = |err: ProjectsDbError| DaemonError::Database(err.to_string());
    let Some(mut profile) = validate_definition_source(
        stem,
        label,
        raw_json,
        |cfg: &AgentConfigFile| cfg.agent_id.as_str(),
        |mut cfg| {
            let _ = crate::plugin_context::migrate_legacy_for_installed(
                data_dir,
                &mut cfg.extra,
                &mut cfg.plugins,
            );
            agent_profile_from_config_file(&cfg, registry, ts_ms)
        },
    ) else {
        return Ok(false);
    };
    if let Some(prev) = db.get_agent(&profile.id).await.map_err(db_err)? {
        profile = preserve_agent_app_state(&prev, profile);
    }
    let plugin = plugin_definitions::source_plugin_id(label);
    if let Some(meta) = profile.ui_meta.as_mut() {
        meta.source_plugin_id.clone_from(&plugin);
    }
    let mut res = db.upsert_indexed_agent(&profile, hash).await;
    // A contributed agent an earlier index holds under the name gives it up to this file.
    if matches!(res, Err(ProjectsDbError::DuplicateAgentName)) && plugin.is_none() {
        let key = profile.name.to_lowercase();
        let contributed = |a: &AgentProfile| {
            a.name.to_lowercase() == key
                && existing.contains_key(a.id.as_str())
                && (a.ui_meta.as_ref()).is_some_and(|m| m.source_plugin_id.is_some())
        };
        let agents = db.list_agents().await.map_err(db_err)?;
        if let Some(holder) = agents.into_iter().find(contributed) {
            db.delete_agent(&holder.id).await.map_err(db_err)?;
            res = db.upsert_indexed_agent(&profile, hash).await;
        }
    }
    match res {
        Ok(()) => Ok(true),
        Err(ProjectsDbError::DuplicateAgentName) => {
            tracing::warn!(file = %label, agent_id = %profile.id, name = %profile.name, "skipping agent definition with duplicate global agent name");
            Ok(false)
        }
        Err(err) => Err(db_err(err)),
    }
}

/// Rebuilds the SQLite global-agent index from shipped `definitions/agents/*.json` overlaid by
/// user files in `{data_dir}/agents/*.json`.
pub async fn seed_preconfigured_agents(
    db: &DaemonDb,
    data_dir: &Path,
    registry: &dyn HarnessRegistry,
) -> Result<(), DaemonError> {
    seed_preconfigured_agents_from_dir(db, data_dir, None, registry).await
}

/// Loads and compiles all pre-configured flow templates from an explicit `custom_definitions_root`
/// (or default definitions root / embedded fallback) via [`TurnRoundFlowEngine`], returning
/// `(normalized_config, compiled_graph)` pairs ordered by optional `sort_index` then `flow_id`.
#[must_use]
pub fn preconfigured_flow_template_configs_from(
    custom_definitions_root: Option<&Path>,
) -> Vec<(FlowConfigFile, FlowGraph)> {
    let engine = TurnRoundFlowEngine;
    let mut templates: Vec<(FlowConfigFile, FlowGraph)> = parse_json_defs(
        load_flow_definition_entries_from(custom_definitions_root),
        |_file_name, raw_value: serde_json::Value| {
            let raw_errors = detect_raw_command_nodes_in_json(&raw_value);
            if !raw_errors.is_empty() {
                return Err(format!("raw command node(s) refused: {raw_errors:?}"));
            }
            let mut config: FlowConfigFile =
                serde_json::from_value(raw_value).map_err(|err| err.to_string())?;
            ensure_flow_config_cli_ids(&config).map_err(|errs| {
                errs.into_iter()
                    .next()
                    .map_or_else(String::new, |e| e.message)
            })?;
            config.is_template = true;
            engine
                .compile_config_to_graph(&config)
                .and_then(|graph| {
                    let mut normalized = engine.extract_config_file(&graph, true)?;
                    normalized.sort_index = config.sort_index;
                    normalized.settings = config.settings;
                    normalized.appetite = config.appetite;
                    normalized.definition_version = config.definition_version;
                    Ok((normalized, graph))
                })
                .map_err(|err| err.to_string())
        },
    )
    .into_iter()
    .map(|(_, item, _)| item)
    .collect();

    templates.sort_by(|(cfg_a, graph_a), (cfg_b, graph_b)| {
        definition_sort_key(cfg_a.sort_index, graph_a.id.as_str())
            .cmp(&definition_sort_key(cfg_b.sort_index, graph_b.id.as_str()))
    });
    templates
}

/// Loads all pre-configured flow graph templates from an explicit `custom_definitions_root`
/// (or default definitions root / embedded fallback) and compiles them via [`TurnRoundFlowEngine`].
#[must_use]
pub fn preconfigured_flow_graph_templates_from(
    custom_definitions_root: Option<&Path>,
) -> Vec<FlowGraph> {
    preconfigured_flow_template_configs_from(custom_definitions_root)
        .into_iter()
        .map(|(_, graph)| graph)
        .collect()
}

/// Loads all pre-configured flow graph templates from `definitions/flows/*.json` (or embedded
/// fallback) and compiles them via [`TurnRoundFlowEngine`].
#[must_use]
pub fn preconfigured_flow_graph_templates() -> Vec<FlowGraph> {
    preconfigured_flow_graph_templates_from(None)
}

// ─── REST ROUTER & HANDLERS ─────────────────────────────────────────────────

/// Builds the sub-router for harness classes, agent config files, import/export, preset seeding,
/// and personalized slash commands (nested under `/api`).
pub fn harness_templates_router() -> Router<AppState> {
    Router::new()
        .route("/harnesses", get(list_harnesses))
        .route("/harnesses/refresh", post(refresh_harnesses))
        .route(
            "/harnesses/{harness_id}/commands",
            post(run_harness_command_handler),
        )
        .route(
            "/harnesses/{harness_id}/invocation-preview",
            post(preview_harness_invocation_handler),
        )
        .route("/agents/seed-defaults", post(seed_default_agents))
        .route("/agents/import", post(import_agent_config))
        .route("/agents/{id}/export", get(export_agent_config))
        .route("/agents/{id}/config-file", get(get_agent_config_file))
}

pub(crate) fn build_harness_overviews(
    descriptors: Vec<HarnessDescriptor>,
    cached: Vec<HarnessDetection>,
) -> Vec<HarnessOverview> {
    let mut cached_by_id: HashMap<HarnessId, HarnessDetection> = cached
        .into_iter()
        .map(|detection| (detection.harness_id.clone(), detection))
        .collect();

    descriptors
        .into_iter()
        .map(|descriptor| {
            let detection = cached_by_id
                .remove(&descriptor.harness_id)
                .unwrap_or_else(|| HarnessDetection {
                    harness_id: descriptor.harness_id.clone(),
                    installed: false,
                    version: None,
                    resolved_path: None,
                    login: LoginState::Unknown,
                    checked_versions: None,
                    checked_version_notice: None,
                });
            // A version the harness class was not checked with is a notice, never a refusal.
            let detection = with_checked_version_notice(&descriptor, detection);
            HarnessOverview {
                descriptor,
                detection,
            }
        })
        .collect()
}

async fn list_harnesses(State(state): State<AppState>) -> Json<Vec<HarnessOverview>> {
    let descriptors = state.harness_registry.descriptors();
    let cached = state.detection_cache.get().await;
    Json(build_harness_overviews(descriptors, cached))
}

async fn refresh_harnesses(State(state): State<AppState>) -> Json<Vec<HarnessOverview>> {
    let detected = state.provider_detector.detect().await;
    state.detection_cache.set(detected.clone());
    let descriptors = state.harness_registry.descriptors();
    Json(build_harness_overviews(descriptors, detected))
}

async fn seed_default_agents(
    State(state): State<AppState>,
) -> Result<Json<Vec<AgentProfile>>, Spec002ApiError> {
    seed_preconfigured_agents(&state.db, &state.data_dir, state.harness_registry.as_ref()).await?;
    let agents = state.db.list_agents().await?;
    Ok(Json(agents))
}

/// What an import refuses of an agent file's list of data fields. A file already on disk is
/// read without this check ([`agent_profile_from_config_file`]), so it still loads.
fn refuse_bad_data_fields(cfg: &AgentConfigFile) -> Result<(), Spec002ApiError> {
    let errors = validate_output_contract(&cfg.output_contract);
    let Some(first) = errors.first() else {
        return Ok(());
    };
    Err(Spec002ApiError::unprocessable(
        first.message.clone(),
        errors,
    ))
}

async fn import_agent_config(
    State(state): State<AppState>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<AgentProfile>), Spec002ApiError> {
    ensure_no_secret(&raw_value)?;

    let mut cfg: AgentConfigFile = serde_json::from_value(raw_value).map_err(|err| {
        let message = format!("Invalid AgentConfigFile schema: {err}");
        Spec002ApiError::unprocessable(
            message.clone(),
            vec![FieldValidationError {
                field: "config".to_owned(),
                code: "invalid_schema".to_owned(),
                message,
            }],
        )
    })?;
    let _ = crate::plugin_context::migrate_legacy_for_installed(
        &state.data_dir,
        &mut cfg.extra,
        &mut cfg.plugins,
    );
    refuse_bad_data_fields(&cfg)?;

    if let Some(err) = custom_program_asset_worker_error(&cfg) {
        return Err(Spec002ApiError::unprocessable(
            err.message.clone(),
            vec![err],
        ));
    }
    let mut profile =
        agent_profile_from_config_file(&cfg, state.harness_registry.as_ref(), now_utc_ms())
            .map_err(|message| {
                Spec002ApiError::unprocessable(
                    message.clone(),
                    vec![FieldValidationError {
                        field: "config".to_owned(),
                        code: "invalid_agent_config".to_owned(),
                        message,
                    }],
                )
            })?;

    let _write_guard = crate::definition_history::lock_definition_writes().await;
    let existing = state.db.get_agent(&profile.id).await?;
    if let Some(stored) = &existing {
        profile.runtime = locked_agent_runtime(&stored.runtime, profile.runtime)?;
    }
    let is_update = existing.is_some();

    let mut normalized_cfg = cfg;
    normalized_cfg.name.clone_from(&profile.name);
    normalized_cfg.role.clone_from(&profile.role);
    if let AgentRuntimeConfig::CliHarness {
        ref model,
        ref asset_worker,
        ..
    } = profile.runtime
    {
        normalized_cfg.model.clone_from(model);
        normalized_cfg.asset_worker.clone_from(asset_worker);
    }
    let (saved, _) = persist_global_agent_config_file_first(
        &state.db,
        &state.data_dir,
        &profile,
        &normalized_cfg,
        is_update,
        None,
        None,
        None,
    )
    .await?;

    Ok((StatusCode::CREATED, Json(saved)))
}

async fn export_agent_config(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AgentConfigFile>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let Some(agent) = state.db.get_agent(&agent_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    let Some(mut cfg) = export_agent_config_file(&agent, state.harness_registry.as_ref()) else {
        return Err(Spec002ApiError::unprocessable(
            "Agent cannot be exported as AgentConfigFile",
            vec![FieldValidationError {
                field: "runtime".to_owned(),
                code: "unsupported_runtime_kind".to_owned(),
                message: "Only registered CliHarness agents can be exported as AgentConfigFile"
                    .to_owned(),
            }],
        ));
    };
    // The profile does not carry the definition version; the agent's file does.
    let stored = tokio::fs::read_to_string(agent_config_path(&state.data_dir, &agent_id))
        .await
        .ok();
    cfg.definition_version = version_to_write(
        ShippedKind::Agents,
        agent_id.as_str(),
        None,
        stored.as_deref(),
        None,
    );

    Ok(Json(cfg))
}

async fn get_agent_config_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AgentConfigFileDocument>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let Some(agent) = state.db.get_agent(&agent_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    let doc = load_agent_config_document(&state.data_dir, &agent, state.harness_registry.as_ref())
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::InvalidInput {
                Spec002ApiError::unprocessable(
                    err.to_string(),
                    vec![FieldValidationError {
                        field: "id".to_owned(),
                        code: "invalid_agent_id".to_owned(),
                        message: err.to_string(),
                    }],
                )
            } else {
                Spec002ApiError::internal(format!("Failed to load agent config file: {err}"))
            }
        })?;

    Ok(Json(doc))
}

async fn preview_harness_invocation_handler(
    State(state): State<AppState>,
    AxumPath(raw_harness_id): AxumPath<String>,
    Json(req): Json<InvocationPreviewRequest>,
) -> Result<Json<InvocationPreview>, Spec002ApiError> {
    let harness_id = HarnessId::new(raw_harness_id);
    let Some(backend) = state.harness_registry.get(&harness_id) else {
        let known = known_harness_ids(state.harness_registry.as_ref());
        return Err(Spec002ApiError::not_found(format!(
            "Unknown harness '{harness_id}' (known harnesses: {})",
            known.join(", ")
        )));
    };
    let invocation = preview_invocation(req.model, req.effort, req.system_prompt, req.prompt);
    let cmd = backend.build_invocation(&invocation);
    Ok(Json(InvocationPreview {
        program: cmd.program,
        args: cmd.args,
    }))
}

async fn run_harness_command_handler(
    State(state): State<AppState>,
    AxumPath(raw_harness_id): AxumPath<String>,
    Json(req): Json<RunHarnessCommandRequest>,
) -> Result<Json<HarnessCommandReport>, Spec002ApiError> {
    let harness_id = HarnessId::new(raw_harness_id);
    let resolved_path = state.detection_cache.binary(&harness_id).await;

    let report = run_harness_command(
        state.harness_registry.as_ref(),
        &harness_id,
        &req.command,
        resolved_path.as_deref(),
        DEFAULT_COMMAND_TIMEOUT,
    )
    .await
    .map_err(|err| {
        let message = err.to_string();
        match err {
            RunHarnessCommandError::UnknownHarness { .. } => Spec002ApiError::not_found(message),
            RunHarnessCommandError::UnlistedCommand { .. } => Spec002ApiError::unprocessable(
                message.clone(),
                vec![FieldValidationError {
                    field: "command".to_owned(),
                    code: "unlisted_command".to_owned(),
                    message,
                }],
            ),
            RunHarnessCommandError::InteractiveOnly { .. } => Spec002ApiError::unprocessable(
                message.clone(),
                vec![FieldValidationError {
                    field: "command".to_owned(),
                    code: "interactive_only".to_owned(),
                    message,
                }],
            ),
            RunHarnessCommandError::NeedsArguments { .. } => Spec002ApiError::unprocessable(
                message.clone(),
                vec![FieldValidationError {
                    field: "command".to_owned(),
                    code: "needs_arguments".to_owned(),
                    message,
                }],
            ),
            RunHarnessCommandError::NotInstalled { .. } => Spec002ApiError::unprocessable(
                message.clone(),
                vec![FieldValidationError {
                    field: "harness_id".to_owned(),
                    code: "harness_not_installed".to_owned(),
                    message,
                }],
            ),
            RunHarnessCommandError::Execution(_) => Spec002ApiError::internal(message),
        }
    })?;

    Ok(Json(report))
}

#[cfg(test)]
mod tests {
    use flow_contracts::{FlowGateRole, FlowNode, NodeKind, OutputContract};
    use flow_engine::validate_flow;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn validates_safe_agent_ids_and_prevents_path_traversal() {
        assert!(validate_safe_agent_id(&AgentId::new("agt_starter_backend")).is_ok());
        assert!(validate_safe_agent_id(&AgentId::new("agt-123_XYZ")).is_ok());
        assert!(validate_safe_agent_id(&AgentId::new("../escape")).is_err());
        assert!(validate_safe_agent_id(&AgentId::new("foo/bar")).is_err());
        assert!(validate_safe_agent_id(&AgentId::new("")).is_err());

        let base = Path::new("/tmp/prometheon-data");
        let escaped = agent_config_path(base, &AgentId::new("../escape"));
        assert!(escaped.starts_with(base.join(AGENTS_SUBDIR)));
    }

    struct AgentDefinitionCounts {
        total: usize,
        raw_cli: usize,
        config_file: usize,
    }

    fn count_agent_definitions_on_disk() -> Result<AgentDefinitionCounts, Box<dyn std::error::Error>>
    {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/agents");
        let mut total = 0usize;
        let mut raw_cli = 0usize;
        for entry_res in std::fs::read_dir(&dir)? {
            let entry = entry_res?;
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
                total += 1;
                let raw = std::fs::read_to_string(&path)?;
                let cfg: AgentConfigFile = serde_json::from_str(&raw)?;
                if cfg.backing_kind == Some(AgentBackingKind::CliHarnessClass) {
                    raw_cli += 1;
                }
            }
        }
        Ok(AgentDefinitionCounts {
            total,
            raw_cli,
            config_file: total.saturating_sub(raw_cli),
        })
    }

    #[test]
    fn preconfigured_agents_match_definitions_raw_and_config_file_presets()
    -> Result<(), Box<dyn std::error::Error>> {
        let expected = count_agent_definitions_on_disk()?;
        assert!(expected.total > 0);
        let registry = build_harness_registry(None);
        let presets = preconfigured_agent_profiles();
        assert_eq!(presets.len(), expected.total);

        let raw_count = presets
            .iter()
            .filter(|p| backing_kind_for_profile(p) == AgentBackingKind::CliHarnessClass)
            .count();
        let file_count = presets
            .iter()
            .filter(|p| backing_kind_for_profile(p) == AgentBackingKind::ConfigFile)
            .count();

        assert_eq!(raw_count, expected.raw_cli);
        assert_eq!(file_count, expected.config_file);

        for preset in &presets {
            assert!(export_agent_config_file(preset, registry.as_ref()).is_some());
            if backing_kind_for_profile(preset) == AgentBackingKind::CliHarnessClass {
                assert_eq!(preset.output_contract, OutputContract::Any);
            }
        }
        Ok(())
    }

    fn node_card_dimensions(node: &FlowNode) -> (f64, f64) {
        match &node.kind {
            NodeKind::Start {} | NodeKind::End {} => (96.0, 38.0),
            NodeKind::Input { .. } => (204.0, 84.0),
            NodeKind::LoopController { .. } => (240.0, 112.0),
            NodeKind::Router { .. } => (180.0, 88.0),
            NodeKind::Code { .. } | NodeKind::SubFlow { .. } => (212.0, 96.0),
            NodeKind::Agent { .. } | NodeKind::Harness { .. } => {
                match node.ui_meta.as_ref().and_then(|meta| meta.gate_role) {
                    Some(FlowGateRole::AutoDecision | FlowGateRole::LoopRouter) => (132.0, 64.0),
                    Some(FlowGateRole::HumanReview) => (184.0, 76.0),
                    None => (212.0, 96.0),
                }
            }
        }
    }

    #[test]
    fn all_four_flow_graph_templates_pass_flow_engine_validation() {
        let templates = preconfigured_flow_graph_templates();
        assert_eq!(templates.len(), 18);

        for template in &templates {
            let validation = validate_flow(template);
            assert_eq!(
                validation,
                Ok(()),
                "template '{}' failed validate_flow: {validation:?}",
                template.id
            );

            assert!(
                template.ui_meta.is_some(),
                "template '{}' missing ui_meta",
                template.id
            );
            if let Some(ui_meta) = &template.ui_meta {
                for turn in &ui_meta.turns {
                    assert!(
                        turn.order_index >= 1,
                        "template '{}' turn '{}' must use 1-based order_index",
                        template.id,
                        turn.id
                    );
                }
                if let Some(rounds) = &ui_meta.rounds {
                    for round in rounds {
                        assert!(
                            round.order_index >= 1,
                            "template '{}' round '{}' must use 1-based order_index",
                            template.id,
                            round.id
                        );
                    }
                }
                if template.id.as_str() == "tpl_software_factory" {
                    for turn in &ui_meta.turns {
                        assert!(
                            template.nodes.iter().any(|n| {
                                n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref())
                                    == Some(&turn.id)
                            }),
                            "tpl_software_factory turn '{}' must have at least one node",
                            turn.id
                        );
                    }
                }
            }

            let non_loop_nodes: Vec<&FlowNode> = template
                .nodes
                .iter()
                .filter(|node| !matches!(node.kind, NodeKind::LoopController { .. }))
                .collect();
            for (idx, node_a) in non_loop_nodes.iter().enumerate() {
                let (wa, ha) = node_card_dimensions(node_a);
                for node_b in non_loop_nodes.iter().skip(idx + 1) {
                    let (wb, hb) = node_card_dimensions(node_b);
                    let gap_x = (node_a.position.x - (node_b.position.x + wb))
                        .max(node_b.position.x - (node_a.position.x + wa));
                    let gap_y = (node_a.position.y - (node_b.position.y + hb))
                        .max(node_b.position.y - (node_a.position.y + ha));
                    assert!(
                        gap_x >= 36.0 || gap_y >= 36.0,
                        "template '{}' has colliding nodes '{}' ({:?}) and '{}' ({:?}) with gap ({gap_x:.1}, {gap_y:.1})",
                        template.id,
                        node_a.id,
                        node_a.position,
                        node_b.id,
                        node_b.position
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn sync_and_load_agent_config_document_handles_both_backing_kinds()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = DaemonDb::connect(tmp.path()).await?;
        let registry = build_harness_registry(None);
        let presets = preconfigured_agent_profiles();

        let raw_agent = presets
            .iter()
            .find(|p| p.id.as_str() == "agt_cli_antigravity")
            .ok_or("missing agt_cli_antigravity")?;
        let _ = persist_global_agent_profile_file_first(
            &db,
            tmp.path(),
            raw_agent,
            registry.as_ref(),
            false,
            None,
        )
        .await
        .map_err(|e| e.0.detail)?;
        assert!(agent_config_path(tmp.path(), &raw_agent.id).exists());

        let raw_doc = load_agent_config_document(tmp.path(), raw_agent, registry.as_ref()).await?;
        assert_eq!(raw_doc.backing_kind, AgentBackingKind::CliHarnessClass);
        assert_eq!(raw_doc.file_path, None);
        assert_eq!(raw_doc.config, None);
        assert!(raw_doc.raw_json.contains("AntigravityHarness"));

        let artist_agent = presets
            .iter()
            .find(|p| p.id.as_str() == "agt_starter_artist")
            .ok_or("missing agt_starter_artist")?;
        let _ = persist_global_agent_profile_file_first(
            &db,
            tmp.path(),
            artist_agent,
            registry.as_ref(),
            false,
            None,
        )
        .await
        .map_err(|e| e.0.detail)?;
        assert!(agent_config_path(tmp.path(), &artist_agent.id).exists());

        let file_doc =
            load_agent_config_document(tmp.path(), artist_agent, registry.as_ref()).await?;
        assert_eq!(file_doc.backing_kind, AgentBackingKind::ConfigFile);
        assert_eq!(
            file_doc.file_path.as_deref(),
            Some("agents/agt_starter_artist.json")
        );
        let cfg = file_doc.config.ok_or("expected parsed config")?;
        assert_eq!(cfg.harness_class, "AntigravityHarness");
        assert!(cfg.capabilities.iter().any(|c| c == "nano-banana"));

        delete_agent_config_file_on_disk(tmp.path(), &artist_agent.id).await?;
        assert!(!agent_config_path(tmp.path(), &artist_agent.id).exists());

        let memory_doc =
            load_agent_config_document(tmp.path(), artist_agent, registry.as_ref()).await?;
        assert_eq!(memory_doc.file_path, None);
        assert!(!agent_config_path(tmp.path(), &artist_agent.id).exists());

        Ok(())
    }

    #[tokio::test]
    async fn legacy_capitalized_effort_and_stored_row_load_and_write_lowercase()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let registry = build_harness_registry(None);

        let raw_legacy_file = r#"{
          "schema_version": 1,
          "agent_id": "agt_legacy_effort",
          "name": "Legacy Effort Agent",
          "role": "Architect",
          "category": "Dev",
          "harness_class": "ClaudeCodeHarness",
          "provider": "ClaudeCode",
          "model": "claude-opus-4-6",
          "effort": "High",
          "system_prompt": "Keep types strict.",
          "main_prompt": "{{brief}}",
          "output_contract": { "kind": "text", "expected_files": [] },
          "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
          "fallback_models": [],
          "fallback_when_judging": false,
          "capabilities": [],
          "budgets": { "timeout_secs": 120 }
        }"#;

        let parsed_cfg: AgentConfigFile = serde_json::from_str(raw_legacy_file)?;
        assert_eq!(parsed_cfg.effort, Some(EffortId::new("high")));
        let profile = agent_profile_from_config_file(&parsed_cfg, registry.as_ref(), 1_000)?;
        let db = DaemonDb::connect(tmp.path()).await?;
        let _ = persist_global_agent_profile_file_first(
            &db,
            tmp.path(),
            &profile,
            registry.as_ref(),
            false,
            None,
        )
        .await
        .map_err(|e| e.0.detail)?;
        let disk_json =
            tokio::fs::read_to_string(agent_config_path(tmp.path(), &profile.id)).await?;
        assert!(disk_json.contains("\"provider\": \"ClaudeCode\""));
        assert!(disk_json.contains("\"effort\": \"high\""));
        assert!(!disk_json.contains("\"High\""));

        // Pre-FND-13 SQLite row with `"effort":"High"` in `runtime_json` loads normalized.
        sqlx::query(
            "INSERT INTO agent_profiles (id, project_id, name, role, avatar_cas_hash, runtime_json, output_contract_json, budgets_json, created_at_utc_ms, updated_at_utc_ms)
             VALUES (?, NULL, ?, ?, NULL, ?, ?, ?, 1000, 1000)",
        )
        .bind("agt_stored_legacy")
        .bind("Stored Legacy")
        .bind("Engineer")
        .bind(r#"{"runtime_kind":"cli_harness","provider":"Codex","model":"gpt-5.4","effort":"High","system_prompt":"","main_prompt":"{{brief}}","tools":{"read":true,"edit":true,"shell":false,"web":false,"library_item_ids":[]}}"#)
        .bind(r#"{"kind":"any"}"#)
        .bind(r#"{"timeout_secs":300,"max_turns":null,"max_consults":null}"#)
        .execute(db.pool())
        .await?;

        let loaded_row = db
            .get_agent(&AgentId::new("agt_stored_legacy"))
            .await?
            .ok_or("stored legacy row should load")?;
        assert!(matches!(
            &loaded_row.runtime,
            AgentRuntimeConfig::CliHarness { provider, effort, .. }
                if provider.as_str() == "Codex" && *effort == Some(EffortId::new("high"))
        ));
        db.pool().close().await;
        Ok(())
    }

    #[test]
    fn agent_config_rejects_unknown_harness_with_known_list_and_loads_unlisted_effort()
    -> Result<(), Box<dyn std::error::Error>> {
        let registry = build_harness_registry(None);
        let base_profile = preconfigured_agent_profiles()
            .into_iter()
            .find(|p| p.id.as_str() == "agt_starter_frontend")
            .ok_or("missing agt_starter_frontend")?;
        let base_cfg = export_agent_config_file(&base_profile, registry.as_ref())
            .ok_or("expected exportable config")?;

        let mut unknown_harness = base_cfg.clone();
        unknown_harness.provider = flow_contracts::HarnessId::new("MysteryCli");
        let err_harness = agent_profile_from_config_file(&unknown_harness, registry.as_ref(), 0)
            .err()
            .ok_or("expected unknown harness error")?;
        assert!(err_harness.contains("MysteryCli"));
        for known in known_harness_ids(registry.as_ref()) {
            assert!(
                err_harness.contains(&known),
                "expected '{known}' in error: {err_harness}"
            );
        }

        let mut unlisted_effort = base_cfg;
        unlisted_effort.model = "claude-sonnet-4-6".to_owned();
        unlisted_effort.effort = Some(EffortId::new("xhigh"));
        assert!(agent_profile_from_config_file(&unlisted_effort, registry.as_ref(), 0).is_ok());

        Ok(())
    }

    #[tokio::test]
    async fn seed_preconfigured_agents_warns_and_continues_when_existing_db_agent_cannot_sync()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let registry = build_harness_registry(None);
        let db = DaemonDb::connect(tmp.path()).await?;

        let mut legacy = preconfigured_agent_profiles()
            .into_iter()
            .find(|p| p.id.as_str() == "agt_starter_frontend")
            .ok_or("missing agt_starter_frontend")?;
        legacy.id = AgentId::new("agt_legacy_unexportable");
        legacy.name = "Legacy Unexportable".to_owned();
        if let AgentRuntimeConfig::CliHarness {
            ref mut system_prompt,
            ..
        } = legacy.runtime
        {
            *system_prompt = "legacy sk-ant-a1a1a1a1a1a1a1a1a1a1".to_owned();
        }
        sqlx::query(
            "INSERT INTO agent_profiles (id, project_id, name, role, avatar_cas_hash, runtime_json, output_contract_json, budgets_json, created_at_utc_ms, updated_at_utc_ms)
             VALUES (?1, NULL, ?2, ?3, NULL, ?4, ?5, ?6, 1000, 1000)",
        )
        .bind(legacy.id.as_str())
        .bind(&legacy.name)
        .bind(&legacy.role)
        .bind(serde_json::to_string(&legacy.runtime)?)
        .bind(serde_json::to_string(&legacy.output_contract)?)
        .bind(serde_json::to_string(&legacy.budgets)?)
        .execute(db.pool())
        .await?;

        seed_preconfigured_agents(&db, tmp.path(), registry.as_ref()).await?;
        assert!(!agent_config_path(tmp.path(), &legacy.id).exists());
        assert!(db.get_agent(&legacy.id).await?.is_some());
        assert!(db.list_agents().await?.len() > 1);
        db.pool().close().await;
        Ok(())
    }

    #[test]
    fn v2_agent_config_fields_round_trip_and_preserve_avatar_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let registry = build_harness_registry(None);
        let mut profile = preconfigured_agent_profiles()
            .into_iter()
            .find(|p| p.id.as_str() == "agt_starter_frontend")
            .ok_or("missing agt_starter_frontend")?;
        let mut meta = profile.ui_meta.clone().unwrap_or_default();
        meta.context_mode = Some(flow_contracts::ContextMode::Resume);
        meta.env_names = Some(vec!["RUST_LOG".to_owned(), "CI".to_owned()]);
        meta.sort_index = Some(7);
        meta.plugins = Some(std::collections::BTreeMap::from([(
            flow_contracts::PluginId::new("notes"),
            flow_contracts::PluginOverride {
                switches: Some(flow_contracts::PluginAgentSwitchValues(
                    std::collections::BTreeMap::from([("save_notes".to_owned(), true)]),
                )),
                ..flow_contracts::PluginOverride::default()
            },
        )]));
        meta.avatar_file = Some("agt_starter_frontend.avatar.png".to_owned());
        let commands = Some(vec![
            flow_contracts::CoordinatorCommandKind::PauseSession,
            flow_contracts::CoordinatorCommandKind::CreateCard,
        ]);
        meta.coordinator_commands.clone_from(&commands);
        profile.ui_meta = Some(meta);

        let exported = export_agent_config_file(&profile, registry.as_ref())
            .ok_or("export_agent_config_file returned None")?;
        assert_eq!(
            exported.context_mode,
            Some(flow_contracts::ContextMode::Resume)
        );
        assert_eq!(
            exported.env_names,
            Some(vec!["RUST_LOG".to_owned(), "CI".to_owned()])
        );
        assert_eq!(exported.sort_index, Some(7));
        assert_eq!(
            exported
                .plugins
                .as_ref()
                .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("save_notes")),
            Some(&true)
        );
        assert_eq!(exported.coordinator_commands, commands);

        let parsed: AgentConfigFile = serde_json::from_str(&serde_json::to_string(&exported)?)?;
        let rebuilt = agent_profile_from_config_file(&parsed, registry.as_ref(), 42)
            .map_err(|msg| std::io::Error::new(std::io::ErrorKind::InvalidData, msg))?;
        let rebuilt_meta = rebuilt.ui_meta.as_ref().ok_or("missing ui_meta")?;
        assert_eq!(
            rebuilt_meta.context_mode,
            Some(flow_contracts::ContextMode::Resume)
        );
        assert_eq!(
            rebuilt_meta.env_names,
            Some(vec!["RUST_LOG".to_owned(), "CI".to_owned()])
        );
        assert_eq!(rebuilt_meta.sort_index, Some(7));
        assert_eq!(
            rebuilt_meta
                .plugins
                .as_ref()
                .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("save_notes")),
            Some(&true)
        );
        assert_eq!(rebuilt_meta.coordinator_commands, commands);
        assert_eq!(rebuilt_meta.avatar_file, None);
        // A custom program cannot declare commands: refused on file load and on write.
        let mut custom = parsed.clone();
        custom.runtime_kind = Some("custom_program".to_owned());
        custom.source_path = Some("agent.py".to_owned());
        let names_field = |msg: String| msg.contains("coordinator_commands");
        let loaded = agent_profile_from_config_file(&custom, registry.as_ref(), 42);
        assert!(loaded.is_err_and(names_field));
        assert!(agent_file_body(&custom, None).is_err_and(|err| names_field(err.to_string())));

        let merged = preserve_agent_app_state(&profile, rebuilt.clone());
        assert_eq!(
            merged
                .ui_meta
                .as_ref()
                .and_then(|m| m.avatar_file.as_deref()),
            Some("agt_starter_frontend.avatar.png")
        );

        // Legacy top-level boolean key is stripped when writing back in plugins[*].switches form.
        let mut legacy_json = serde_json::to_value(&parsed)?;
        legacy_json["save_notes"] = serde_json::json!(true);
        let written = agent_file_body(&parsed, Some(&legacy_json.to_string()))?;
        let written_val: serde_json::Value = serde_json::from_str(&written)?;
        assert!(written_val.get("save_notes").is_none());
        assert_eq!(
            written_val["plugins"]["notes"]["switches"]["save_notes"],
            serde_json::json!(true)
        );
        Ok(())
    }

    #[test]
    fn an_import_refuses_a_bad_field_list_and_a_file_on_disk_still_loads()
    -> Result<(), Box<dyn std::error::Error>> {
        use flow_contracts::projects_agents::{DataFieldDef, DataFieldType};

        let registry = build_harness_registry(None);
        let profile = preconfigured_agent_profiles()
            .into_iter()
            .find(|p| p.id.as_str() == "agt_starter_frontend")
            .ok_or("missing agt_starter_frontend")?;
        let base = export_agent_config_file(&profile, registry.as_ref())
            .ok_or("expected exportable config")?;
        assert!(refuse_bad_data_fields(&base).is_ok());

        let bad_name = DataFieldDef {
            name: "Bad Name".to_owned(),
            field_type: DataFieldType::Text,
            required: true,
            description: None,
        };
        for (fields, named) in [
            (vec![], "output_contract.fields"),
            (vec![bad_name], "output_contract.fields[0].name"),
        ] {
            let mut cfg = base.clone();
            cfg.output_contract = OutputContract::Data {
                json_schema: None,
                fields: Some(fields),
            };
            let refused = refuse_bad_data_fields(&cfg)
                .err()
                .ok_or("expected a refusal")?;
            assert_eq!(refused.0.status, 422);
            let fields: Vec<&str> = refused.0.fields.iter().map(|e| e.field.as_str()).collect();
            assert_eq!(fields, [named]);
            assert!(agent_profile_from_config_file(&cfg, registry.as_ref(), 0).is_ok());
        }
        Ok(())
    }
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    AgentBackingKind, AgentCategory, AgentConfigFile, AgentConfigFileDocument, AgentId,
    AgentInvocation, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, ConversationMode,
    DetectedProvider, FieldValidationError, FlowConfigFile, FlowEngineBackend, FlowGraph,
    HarnessCommandReport, HarnessDescriptor, HarnessDetection, HarnessId, HarnessOverview,
    HarnessRegistry, InvocationPreview, InvocationPreviewRequest, LoginState, OutputContract,
    RunHarnessCommandRequest, ToolPermissions, now_utc_ms,
};
use flow_engine::TurnRoundFlowEngine;
use flow_harnesses::{
    DEFAULT_COMMAND_TIMEOUT, RunHarnessCommandError, known_harness_ids, run_harness_command,
};
use tokio::io::AsyncWriteExt;

use crate::{
    db::DaemonDb,
    definitions::{
        build_harness_registry, definition_sort_key, detect_secret_pattern,
        load_agent_definition_entries_from, load_flow_definition_entries_from, parse_json_defs,
        scan_json_defs,
    },
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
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

/// Builds a declarative [`AgentConfigFile`] (`schema_version: 1`) for any `CliHarness` agent,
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
        schema_version: 1,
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
        capabilities,
        budgets: profile.budgets.clone(),
        icon_glyph: ui_meta.and_then(|meta| meta.icon_glyph.clone()),
        icon_color: ui_meta.and_then(|meta| meta.icon_color.clone()),
        context_mode: None,
        env_names: None,
        sort_index: None,
    })
}

/// Builds a declarative [`AgentConfigFile`] (`schema_version: 1`) pointing to `harness_class`
/// whenever `profile` is a `CliHarness` agent whose `ui_meta.backing_kind` is NOT
/// `Some(AgentBackingKind::CliHarnessClass)`.
#[must_use]
pub fn build_agent_config_file(
    profile: &AgentProfile,
    registry: &dyn HarnessRegistry,
) -> Option<AgentConfigFile> {
    if backing_kind_for_profile(profile) == AgentBackingKind::CliHarnessClass {
        return None;
    }
    export_agent_config_file(profile, registry)
}

fn check_agent_config_secrets(cfg: &AgentConfigFile) -> Result<(), String> {
    let mut fields: Vec<(&str, &str)> = vec![
        ("agent_id", cfg.agent_id.as_str()),
        ("name", cfg.name.as_str()),
        ("role", cfg.role.as_str()),
        ("harness_class", cfg.harness_class.as_str()),
        ("model", cfg.model.as_str()),
        ("system_prompt", cfg.system_prompt.as_str()),
        ("main_prompt", cfg.main_prompt.as_str()),
    ];

    if let Some(ref glyph) = cfg.icon_glyph {
        fields.push(("icon_glyph", glyph.as_str()));
    }
    if let Some(ref color) = cfg.icon_color {
        fields.push(("icon_color", color.as_str()));
    }

    match &cfg.output_contract {
        OutputContract::Any | OutputContract::Verdict => {}
        OutputContract::Code { check_command } => {
            if let Some(cmd) = check_command {
                fields.push(("output_contract.check_command", cmd.as_str()));
            }
        }
        OutputContract::Text { expected_files } => {
            for f in expected_files {
                fields.push(("output_contract.expected_files", f.as_str()));
            }
        }
        OutputContract::Asset { accepted_mimes } => {
            for m in accepted_mimes {
                fields.push(("output_contract.accepted_mimes", m.as_str()));
            }
        }
        OutputContract::Cards { placeholder_note } => {
            if let Some(note) = placeholder_note {
                fields.push(("output_contract.placeholder_note", note.as_str()));
            }
        }
        OutputContract::Data { json_schema } => {
            if let Some(schema) = json_schema {
                let schema_text = schema.to_string();
                if let Some(pattern) = detect_secret_pattern(&schema_text) {
                    return Err(format!(
                        "Agent config '{}' contains forbidden secret/API-key pattern ({pattern}) in 'output_contract.json_schema'; Prometheon enforces a zero-credential policy",
                        cfg.agent_id
                    ));
                }
            }
        }
    }

    for (field, value) in fields {
        if let Some(pattern) = detect_secret_pattern(value) {
            return Err(format!(
                "Agent config '{}' contains forbidden secret/API-key pattern ({pattern}) in '{field}'; Prometheon enforces a zero-credential policy",
                cfg.agent_id
            ));
        }
    }

    for list in [
        &cfg.fallback_models,
        &cfg.capabilities,
        &cfg.tools.library_item_ids,
    ] {
        for item in list {
            if let Some(pattern) = detect_secret_pattern(item) {
                return Err(format!(
                    "Agent config '{}' contains forbidden secret/API-key pattern ({pattern}); Prometheon enforces a zero-credential policy",
                    cfg.agent_id
                ));
            }
        }
    }

    Ok(())
}

/// Validates a declarative [`AgentConfigFile`] and materializes a strictly typed [`AgentProfile`].
pub fn agent_profile_from_config_file(
    cfg: &AgentConfigFile,
    registry: &dyn HarnessRegistry,
    ts_ms: i64,
) -> Result<AgentProfile, String> {
    if cfg.schema_version != 1 {
        return Err(format!(
            "unsupported agent config schema_version {}; expected 1",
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

    let trimmed_model = cfg.model.trim();
    if trimmed_model.is_empty() {
        return Err("agent config 'model' must not be empty".to_owned());
    }

    let Some(backend) = registry.get(&cfg.provider) else {
        let known = known_harness_ids(registry);
        return Err(format!(
            "unknown harness '{}' (known harnesses: {})",
            cfg.provider,
            known.join(", ")
        ));
    };

    let expected_harness_class = backend.class_name();
    if cfg.harness_class != expected_harness_class {
        return Err(format!(
            "unknown or mismatched harness_class '{}' for provider '{}' (expected '{expected_harness_class}')",
            cfg.harness_class, cfg.provider
        ));
    }

    check_agent_config_secrets(cfg)?;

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
            model: trimmed_model.to_owned(),
            effort: cfg.effort.clone(),
            system_prompt: cfg.system_prompt.clone(),
            main_prompt: cfg.main_prompt.clone(),
            tools: cfg.tools.clone(),
        },
        output_contract: cfg.output_contract.clone(),
        budgets: cfg.budgets.clone(),
        ui_meta: Some(AgentUiMetadata {
            category: cfg.category,
            archived: false,
            icon_glyph: cfg.icon_glyph.clone(),
            icon_color: cfg.icon_color.clone(),
            brain_write: false,
            stop_on_repeat: backing_kind == AgentBackingKind::ConfigFile,
            fallback_models: cfg.fallback_models.clone(),
            fallback_when_judging: cfg.fallback_when_judging,
            quota_windows: Vec::new(),
            backing_kind: Some(backing_kind),
            harness_class: Some(expected_harness_class.to_owned()),
            config_file_path,
            capabilities: Some(resolved_capabilities),
        }),
        created_at_utc_ms: ts_ms,
        updated_at_utc_ms: ts_ms,
    })
}

async fn atomic_write_json(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("agent.json");
    let tmp_name = format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .await?;
    file.write_all(contents.as_bytes()).await?;
    file.sync_all().await?;
    drop(file);

    if let Err(err) = tokio::fs::rename(&tmp_path, path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }

    Ok(())
}

/// Synchronizes `{data_dir}/agents/{id}.json` on disk for `profile`.
///
/// Removes any stale config file and returns `Ok(None)` for `CliHarnessClass` agents;
/// otherwise writes pretty JSON and returns `Ok(Some(path))`.
pub async fn sync_agent_config_file_on_disk(
    data_dir: &Path,
    profile: &AgentProfile,
    registry: &dyn HarnessRegistry,
) -> std::io::Result<Option<PathBuf>> {
    let _ = validate_safe_agent_id(&profile.id)?;
    let path = agent_config_path(data_dir, &profile.id);

    let Some(config) = build_agent_config_file(profile, registry) else {
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        return Ok(None);
    };

    let pretty = serde_json::to_string_pretty(&config)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    atomic_write_json(&path, &format!("{pretty}\n")).await?;
    Ok(Some(path))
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
                });
            }

            let disk_path = agent_config_path(data_dir, &profile.id);
            let (raw_json, file_path) = match tokio::fs::read_to_string(&disk_path).await {
                Ok(text) => (text, Some(format!("{AGENTS_SUBDIR}/{safe_id}.json"))),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let config = build_agent_config_file(profile, registry).ok_or_else(|| {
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

            Ok(AgentConfigFileDocument {
                agent_id: profile.id.clone(),
                backing_kind: AgentBackingKind::ConfigFile,
                harness_class,
                file_path,
                config,
                raw_json,
            })
        }
        AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework,
            enabled,
        } => {
            let doc = serde_json::json!({
                "backing_kind": AgentBackingKind::ConfigFile,
                "agent_id": profile.id,
                "name": profile.name,
                "runtime_kind": "custom_program",
                "source_path": source_path,
                "approved_hash": approved_hash,
                "recognized_framework": recognized_framework,
                "enabled": enabled,
            });
            let raw_json = serde_json::to_string_pretty(&doc)
                .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

            Ok(AgentConfigFileDocument {
                agent_id: profile.id.clone(),
                backing_kind: AgentBackingKind::ConfigFile,
                harness_class: "CustomProgram".to_owned(),
                file_path: Some(source_path.to_string_lossy().into_owned()),
                config: None,
                raw_json,
            })
        }
    }
}

// ─── EXTERNAL DEFINITION LOADERS (AGENTS & FLOW TEMPLATES) ─────────────────

/// Loads all pre-configured global agents from an explicit `custom_definitions_root`
/// (or resolved definitions root / embedded fallback), ordered by optional `sort_index`
/// then ascending `agent_id`.
#[must_use]
pub fn preconfigured_agent_profiles_from(
    custom_definitions_root: Option<&Path>,
) -> Vec<AgentProfile> {
    let registry = build_harness_registry(None);
    preconfigured_agent_profiles_with_registry(custom_definitions_root, registry.as_ref())
}

#[must_use]
pub fn preconfigured_agent_profiles_with_registry(
    custom_definitions_root: Option<&Path>,
    registry: &dyn HarnessRegistry,
) -> Vec<AgentProfile> {
    let ts_ms = now_utc_ms();
    let mut loaded: Vec<(Option<u32>, AgentProfile)> = parse_json_defs(
        load_agent_definition_entries_from(custom_definitions_root),
        |_file_name, cfg: AgentConfigFile| {
            let sort_index = cfg.sort_index;
            agent_profile_from_config_file(&cfg, registry, ts_ms)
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

/// Loads all pre-configured global agents from `definitions/agents/*.json` (or embedded fallback),
/// ordered by optional `sort_index` then ascending `agent_id`.
#[must_use]
pub fn preconfigured_agent_profiles() -> Vec<AgentProfile> {
    preconfigured_agent_profiles_from(None)
}

/// Scans `{data_dir}/agents/*.json` for user-dropped declarative agent configs and registers any
/// valid profiles not yet present in SQLite.
pub async fn sync_disk_agents_into_db(
    db: &DaemonDb,
    data_dir: &Path,
    registry: &dyn HarnessRegistry,
) -> Result<(), DaemonError> {
    let agents_dir = data_dir.join(AGENTS_SUBDIR);
    if !agents_dir.is_dir() {
        return Ok(());
    }

    let existing = db
        .list_agents(None)
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?;
    let mut existing_ids: HashSet<String> = HashSet::with_capacity(existing.len());
    let mut existing_names_lower: HashSet<String> = HashSet::with_capacity(existing.len());
    for agent in &existing {
        existing_ids.insert(agent.id.as_str().to_owned());
        existing_names_lower.insert(agent.name.to_lowercase());
    }

    let ts_ms = now_utc_ms();
    let parsed_profiles = scan_json_defs(
        &agents_dir,
        |cfg: &AgentConfigFile| cfg.agent_id.as_str(),
        |cfg| agent_profile_from_config_file(&cfg, registry, ts_ms),
    );

    for (_path, profile, _raw) in parsed_profiles {
        let id_str = profile.id.as_str().to_owned();
        let name_lower = profile.name.to_lowercase();
        if !existing_ids.contains(&id_str) && !existing_names_lower.contains(&name_lower) {
            let inserted = db
                .insert_seeded_agent(&profile)
                .await
                .map_err(|err| DaemonError::Database(err.to_string()))?;
            if inserted {
                existing_ids.insert(id_str);
                existing_names_lower.insert(name_lower);
            }
        }
    }

    Ok(())
}

/// Idempotently seeds all pre-configured global agents from `custom_definitions_root` (or default
/// definitions root / embedded fallback) into SQLite, writes `{data_dir}/agents/{id}.json` for
/// `ConfigFile` presets, and registers any valid declarative agent `.json` files placed directly in
/// `{data_dir}/agents/`.
pub async fn seed_preconfigured_agents_from_dir(
    db: &DaemonDb,
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
    registry: &dyn HarnessRegistry,
) -> Result<(), DaemonError> {
    let existing = db
        .list_agents(None)
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?;

    let mut existing_ids: HashSet<String> = HashSet::with_capacity(existing.len());
    let mut existing_names_lower: HashSet<String> = HashSet::with_capacity(existing.len());
    for agent in &existing {
        existing_ids.insert(agent.id.as_str().to_owned());
        existing_names_lower.insert(agent.name.to_lowercase());
    }

    for preset in preconfigured_agent_profiles_with_registry(custom_definitions_root, registry) {
        let id_str = preset.id.as_str().to_owned();
        let name_lower = preset.name.to_lowercase();

        if !existing_ids.contains(&id_str) && !existing_names_lower.contains(&name_lower) {
            let inserted = db
                .insert_seeded_agent(&preset)
                .await
                .map_err(|err| DaemonError::Database(err.to_string()))?;
            if inserted {
                existing_ids.insert(id_str);
                existing_names_lower.insert(name_lower);
                let _ = sync_agent_config_file_on_disk(data_dir, &preset, registry).await?;
            }
        } else if let Some(existing_profile) = existing.iter().find(|agent| agent.id == preset.id)
            && backing_kind_for_profile(existing_profile) == AgentBackingKind::ConfigFile
            && !agent_config_path(data_dir, &existing_profile.id).exists()
        {
            let _ = sync_agent_config_file_on_disk(data_dir, existing_profile, registry).await?;
        }
    }

    sync_disk_agents_into_db(db, data_dir, registry).await
}

/// Idempotently seeds all pre-configured global agents into SQLite (bypassing host CLI
/// installation checks), writes `{data_dir}/agents/{id}.json` for `ConfigFile` presets, and
/// registers any valid declarative agent `.json` files placed directly in `{data_dir}/agents/`.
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
        |_file_name, mut config: FlowConfigFile| {
            config.is_template = true;
            engine
                .compile_config_to_graph(&config)
                .and_then(|graph| {
                    let mut normalized = engine.extract_config_file(&graph, true)?;
                    normalized.sort_index = config.sort_index;
                    normalized.settings = config.settings;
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

fn build_harness_overviews(
    descriptors: Vec<HarnessDescriptor>,
    cached: Vec<DetectedProvider>,
) -> Vec<HarnessOverview> {
    let cached_by_id: HashMap<HarnessId, DetectedProvider> = cached
        .into_iter()
        .map(|provider| (provider.id.clone(), provider))
        .collect();

    descriptors
        .into_iter()
        .map(|descriptor| {
            let (installed, version, resolved_path) = cached_by_id
                .get(&descriptor.harness_id)
                .map_or((false, None, None), |found| {
                    (found.installed, found.version.clone(), found.resolved_path.clone())
                });
            let detection = HarnessDetection {
                harness_id: descriptor.harness_id.clone(),
                installed,
                version,
                resolved_path,
                login: LoginState::Unknown,
            };
            HarnessOverview {
                descriptor,
                detection,
            }
        })
        .collect()
}

async fn list_harnesses(State(state): State<AppState>) -> Json<Vec<HarnessOverview>> {
    let descriptors = state.harness_registry.descriptors();
    let cached = state.provider_cache.get().await;
    Json(build_harness_overviews(descriptors, cached))
}

async fn seed_default_agents(
    State(state): State<AppState>,
) -> Result<Json<Vec<AgentProfile>>, Spec002ApiError> {
    seed_preconfigured_agents(&state.db, &state.data_dir, state.harness_registry.as_ref()).await?;
    let agents = state.db.list_agents(None).await?;
    Ok(Json(agents))
}

async fn import_agent_config(
    State(state): State<AppState>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<AgentProfile>), Spec002ApiError> {
    let raw_text = serde_json::to_string(&raw_value)
        .map_err(|err| Spec002ApiError::unprocessable(err.to_string(), Vec::new()))?;
    if let Some(pattern) = detect_secret_pattern(&raw_text) {
        let message =
            format!("Agent import rejected: forbidden secret/API-key pattern ({pattern}) detected");
        return Err(Spec002ApiError::unprocessable(
            message.clone(),
            vec![FieldValidationError {
                field: "config".to_owned(),
                code: "forbidden_secret".to_owned(),
                message,
            }],
        ));
    }

    let cfg: AgentConfigFile = serde_json::from_value(raw_value).map_err(|err| {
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

    let profile =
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

    let saved = if state.db.get_agent(&profile.id).await?.is_some() {
        state.db.update_agent(&profile).await?.ok_or_else(|| {
            Spec002ApiError::not_found(format!("Agent '{}' not found", profile.id))
        })?
    } else {
        state.db.create_agent(&profile).await?
    };

    sync_agent_config_file_on_disk(&state.data_dir, &saved, state.harness_registry.as_ref())
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to write agent config file: {err}"))
        })?;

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

    let Some(cfg) = export_agent_config_file(&agent, state.harness_registry.as_ref()) else {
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
    let invocation = AgentInvocation {
        model: req.model,
        effort: req.effort,
        system_prompt: req.system_prompt,
        prompt: req.prompt,
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            read: false,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        },
        working_dir: PathBuf::new(),
        extra_dirs: Vec::new(),
        mcp_servers: Vec::new(),
        scratch_dir: PathBuf::new(),
    };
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
    let detected = state.provider_detector.detect_providers(false).await;
    let resolved_path = detected
        .into_iter()
        .find(|item| item.id == harness_id && item.installed)
        .and_then(|item| item.resolved_path);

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
    use flow_contracts::{EffortId, FlowGateRole, FlowNode, NodeKind};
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

    fn count_agent_definitions_on_disk()
    -> Result<AgentDefinitionCounts, Box<dyn std::error::Error>> {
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
            if backing_kind_for_profile(preset) == AgentBackingKind::CliHarnessClass {
                assert!(build_agent_config_file(preset, registry.as_ref()).is_none());
                assert!(export_agent_config_file(preset, registry.as_ref()).is_some());
                assert_eq!(preset.output_contract, OutputContract::Any);
            } else {
                let cfg = build_agent_config_file(preset, registry.as_ref());
                assert!(cfg.is_some());
            }
        }
        Ok(())
    }

    fn node_card_dimensions(node: &FlowNode) -> (f64, f64) {
        match &node.kind {
            NodeKind::Start {} | NodeKind::End {} => (96.0, 38.0),
            NodeKind::Input { .. } => (204.0, 84.0),
            NodeKind::LoopController { .. } => (240.0, 112.0),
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
        assert_eq!(templates.len(), 7);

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
                                n.ui_meta.as_ref().and_then(|m| m.turn_id.as_deref())
                                    == Some(turn.id.as_str())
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
        let registry = build_harness_registry(None);
        let presets = preconfigured_agent_profiles();

        let raw_agent = presets
            .iter()
            .find(|p| p.id.as_str() == "agt_cli_antigravity")
            .ok_or("missing agt_cli_antigravity")?;
        assert_eq!(
            sync_agent_config_file_on_disk(tmp.path(), raw_agent, registry.as_ref()).await?,
            None
        );
        assert!(!agent_config_path(tmp.path(), &raw_agent.id).exists());

        let raw_doc = load_agent_config_document(tmp.path(), raw_agent, registry.as_ref()).await?;
        assert_eq!(raw_doc.backing_kind, AgentBackingKind::CliHarnessClass);
        assert_eq!(raw_doc.file_path, None);
        assert_eq!(raw_doc.config, None);
        assert!(raw_doc.raw_json.contains("AntigravityHarness"));

        let artist_agent = presets
            .iter()
            .find(|p| p.id.as_str() == "agt_starter_artist")
            .ok_or("missing agt_starter_artist")?;
        let written_path =
            sync_agent_config_file_on_disk(tmp.path(), artist_agent, registry.as_ref()).await?;
        assert!(written_path.is_some());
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
        let written = sync_agent_config_file_on_disk(tmp.path(), &profile, registry.as_ref())
            .await?
            .ok_or("expected written config file")?;
        let disk_json = tokio::fs::read_to_string(written).await?;
        assert!(disk_json.contains("\"provider\": \"ClaudeCode\""));
        assert!(disk_json.contains("\"effort\": \"high\""));
        assert!(!disk_json.contains("\"High\""));

        // Pre-FND-13 SQLite row with `"effort":"High"` in `runtime_json` loads normalized.
        let db = DaemonDb::connect(tmp.path()).await?;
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
}

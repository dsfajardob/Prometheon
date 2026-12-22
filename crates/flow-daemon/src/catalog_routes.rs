//! The user's model catalog: `GET`/`PUT /api/catalog` over `{data_dir}/catalog.json` and
//! `POST /api/catalog/refresh`, which compares the saved catalog with what the local CLIs list
//! (or with a JSON file the user supplies) and returns the differences without saving them.
//!
//! The catalog is a definition file (hard constraint 8). No request leaves this computer, and
//! the merge, diff and removed-model rules live in `flow_engine::catalog_rules`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    routing::{get, post},
};
use flow_contracts::{
    AttentionItem, AttentionKind, FieldValidationError, HarnessId, HarnessReportSection, SessionId,
    catalog::{
        CatalogRefreshDiff, HarnessModelDef, MODEL_CATALOG_OVERRIDES_SCHEMA_VERSION,
        MODEL_LIST_OUTPUT_PARSER, ModelCatalogOverridesFile,
    },
};
use flow_engine::catalog_rules::{
    HarnessCatalogView, active_catalog_models, cli_listing_as_models,
    compute_harness_catalog_refresh_diff, find_agent_profiles_with_removed_models,
    merge_harness_catalog, merged_harness_catalog_with_suggestions,
};
use flow_harnesses::{command_runner::DEFAULT_COMMAND_TIMEOUT, run_harness_command};
use serde_json::Value;

use crate::{
    definitions::{atomic_write_file, ensure_no_secret},
    error::Spec002ApiError,
    routes::AppState,
};

/// Returns `{data_dir}/catalog.json`.
#[must_use]
pub fn catalog_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("catalog.json")
}

/// The sub-router of the catalog routes (nested under `/api`).
pub fn catalog_router() -> Router<AppState> {
    Router::new()
        .route("/catalog", get(get_catalog).put(put_catalog))
        .route("/catalog/refresh", post(refresh_catalog))
}

fn invalid(field: &str, code: &str, message: String) -> Spec002ApiError {
    Spec002ApiError::unprocessable(
        message.clone(),
        vec![FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message,
        }],
    )
}

/// Schema version, known harnesses, matching keys, safe model ids, no probe output and no secret
/// anywhere. The daemon's `merged` view is dropped: it is computed, never stored.
fn validate_catalog(
    state: &AppState,
    raw: &Value,
) -> Result<ModelCatalogOverridesFile, Spec002ApiError> {
    ensure_no_secret(raw)?;
    let mut file: ModelCatalogOverridesFile =
        serde_json::from_value(raw.clone()).map_err(|err| {
            invalid(
                "catalog",
                "invalid_catalog",
                format!("Invalid catalog: {err}"),
            )
        })?;
    if file.schema_version != MODEL_CATALOG_OVERRIDES_SCHEMA_VERSION {
        return Err(invalid(
            "schema_version",
            "unsupported_schema_version",
            format!(
                "Catalog schema version {} is not supported (expected {MODEL_CATALOG_OVERRIDES_SCHEMA_VERSION})",
                file.schema_version
            ),
        ));
    }
    for (key, entry) in &file.harnesses {
        let field = format!("harnesses.{key}");
        if state.harness_registry.descriptor(key).is_none() {
            return Err(invalid(
                &field,
                "unknown_harness",
                format!("Unknown harness '{key}'"),
            ));
        }
        if entry.harness_id != *key {
            return Err(invalid(
                &format!("{field}.harness_id"),
                "harness_id_mismatch",
                format!("Entry '{key}' names harness '{}'", entry.harness_id),
            ));
        }
        let probe_field = if entry.login_status.is_some() {
            Some("login_status")
        } else if entry.cli_version.is_some() {
            Some("cli_version")
        } else {
            None
        };
        if let Some(name) = probe_field {
            return Err(invalid(
                &format!("{field}.{name}"),
                "probe_output_not_stored",
                format!("'{name}' comes from CLI detection and is never stored in the catalog"),
            ));
        }
        let models = entry.cli_models.iter().chain(&entry.user_overrides);
        if let Some(model) = models
            .into_iter()
            .find(|model| !is_safe_model_id(&model.id))
        {
            return Err(invalid(
                &field,
                "invalid_model_id",
                format!(
                    "Model id '{}' must be non-empty, without spaces and not start with '-'",
                    model.id
                ),
            ));
        }
    }
    file.merged = None;
    Ok(file)
}

fn is_safe_model_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-') && !id.chars().any(char::is_whitespace)
}

/// The saved catalog, or an empty one when the file does not exist.
pub(crate) async fn read_catalog(
    data_dir: &Path,
) -> Result<ModelCatalogOverridesFile, Spec002ApiError> {
    match tokio::fs::read_to_string(catalog_file_path(data_dir)).await {
        Ok(text) => serde_json::from_str(&text).map_err(|err| {
            Spec002ApiError::internal(format!("Failed to parse catalog file: {err}"))
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(ModelCatalogOverridesFile::default())
        }
        Err(err) => Err(Spec002ApiError::internal(format!(
            "Failed to read catalog file: {err}"
        ))),
    }
}

/// The saved file plus the merged catalog of every registered harness.
fn with_merged(state: &AppState, mut file: ModelCatalogOverridesFile) -> ModelCatalogOverridesFile {
    let merged = state
        .harness_registry
        .descriptors()
        .into_iter()
        .map(|descriptor| {
            let catalog = merged_harness_catalog_with_suggestions(
                &descriptor.models,
                descriptor.default_model.as_deref(),
                file.harnesses.get(&descriptor.harness_id),
            );
            (descriptor.harness_id, catalog)
        })
        .collect();
    file.merged = Some(merged);
    file
}

async fn get_catalog(
    State(state): State<AppState>,
) -> Result<Json<ModelCatalogOverridesFile>, Spec002ApiError> {
    let file = read_catalog(&state.data_dir).await?;
    Ok(Json(with_merged(&state, file)))
}

async fn put_catalog(
    State(state): State<AppState>,
    Json(raw): Json<Value>,
) -> Result<Json<ModelCatalogOverridesFile>, Spec002ApiError> {
    let file = validate_catalog(&state, &raw)?;
    let text = serde_json::to_string_pretty(&file)
        .map_err(|err| Spec002ApiError::internal(format!("Failed to serialize catalog: {err}")))?;
    atomic_write_file(&catalog_file_path(&state.data_dir), &text)
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to write catalog file: {err}")))?;
    Ok(Json(with_merged(&state, file)))
}

/// With a body, the body is a catalog file whose `cli_models` are the refreshed lists; without
/// one, every installed CLI that declares a model-list command is asked. Saves nothing: the
/// client confirms the diff and saves with `PUT /api/catalog`.
async fn refresh_catalog(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Json<Vec<CatalogRefreshDiff>>, Spec002ApiError> {
    let refreshed: BTreeMap<HarnessId, Refreshed> = if body.iter().all(u8::is_ascii_whitespace) {
        model_ids_from_local_clis(&state)
            .await
            .into_iter()
            .map(|(id, ids)| (id, Refreshed::Listed(ids)))
            .collect()
    } else {
        let raw: Value = serde_json::from_slice(&body)
            .map_err(|err| invalid("catalog", "invalid_json", format!("Invalid JSON: {err}")))?;
        validate_catalog(&state, &raw)?
            .harnesses
            .into_iter()
            .map(|(id, entry)| (id, Refreshed::Models(entry.cli_models)))
            .collect()
    };
    let saved = read_catalog(&state.data_dir).await?;
    let mut diffs = Vec::new();
    for (harness_id, refreshed) in refreshed {
        let Some(descriptor) = state.harness_registry.descriptor(&harness_id) else {
            continue;
        };
        let entry = saved.harnesses.get(&harness_id);
        let current = active_catalog_models(&merge_harness_catalog(&descriptor.models, entry));
        let models = match refreshed {
            Refreshed::Listed(ids) => cli_listing_as_models(&current, &ids),
            Refreshed::Models(models) => models,
        };
        let locked: BTreeSet<String> = entry
            .map(|entry| entry.user_overrides.iter().map(|m| m.id.clone()).collect())
            .unwrap_or_default();
        diffs.push(compute_harness_catalog_refresh_diff(
            &harness_id,
            &current,
            &models,
            &locked,
        ));
    }
    Ok(Json(diffs))
}

/// What a refresh compares the saved catalog with.
enum Refreshed {
    /// Ids a CLI lists: presence only.
    Listed(Vec<String>),
    /// Full model entries from a file the user supplies.
    Models(Vec<HarnessModelDef>),
}

/// Runs the model-list command (output parser [`MODEL_LIST_OUTPUT_PARSER`]) of each installed
/// CLI and reads the first column of the tables it prints as model ids.
async fn model_ids_from_local_clis(state: &AppState) -> BTreeMap<HarnessId, Vec<String>> {
    let mut refreshed = BTreeMap::new();
    let detections = state.detection_cache.get().await;
    for (harness_id, path) in flow_engine::detected_binaries(&detections) {
        let Some(command) = state
            .harness_registry
            .descriptor(&harness_id)
            .and_then(|descriptor| {
                descriptor.commands.into_iter().find(|command| {
                    command
                        .output_parser
                        .as_deref()
                        .is_some_and(|parser| parser == MODEL_LIST_OUTPUT_PARSER)
                })
            })
        else {
            continue;
        };
        let report = match run_harness_command(
            state.harness_registry.as_ref(),
            &harness_id,
            &command.command,
            Some(&path),
            DEFAULT_COMMAND_TIMEOUT,
        )
        .await
        {
            Ok(report) if report.exit_code == Some(0) => report,
            Ok(_) | Err(_) => continue,
        };
        let models = report
            .sections
            .iter()
            .filter_map(|section| match section {
                HarnessReportSection::Table { rows, .. } => Some(rows),
                HarnessReportSection::Facts { .. }
                | HarnessReportSection::Meters { .. }
                | HarnessReportSection::Diff { .. }
                | HarnessReportSection::Text { .. } => None,
            })
            .flatten()
            .filter_map(|row| row.first().map(|cell| cell.trim()))
            .filter(|id| is_safe_model_id(id))
            .map(str::to_owned)
            .collect();
        refreshed.insert(harness_id, models);
    }
    refreshed
}

/// Home "Needs you" items for global agents whose model is no longer in its harness catalog.
/// Only harnesses that have an entry in `catalog.json` are checked: without one the shipped
/// list is the whole truth and nothing was removed.
pub(crate) async fn removed_model_attention_items(
    state: &AppState,
) -> Result<Vec<AttentionItem>, Spec002ApiError> {
    let catalog = read_catalog(&state.data_dir).await?;
    if catalog.harnesses.is_empty() {
        return Ok(Vec::new());
    }
    let mut views = BTreeMap::new();
    for (harness_id, entry) in &catalog.harnesses {
        let Some(descriptor) = state.harness_registry.descriptor(harness_id) else {
            continue;
        };
        let entries = merge_harness_catalog(&descriptor.models, Some(entry));
        let default_model = entry.default_model.clone().or(descriptor.default_model);
        views.insert(
            harness_id.clone(),
            HarnessCatalogView::new(entries, default_model),
        );
    }
    let agents = state.db.list_agents().await?;
    let items = find_agent_profiles_with_removed_models(&agents, &views)
        .into_iter()
        .map(|warning| {
            let suggestion = warning
                .suggested_replacements
                .first()
                .map(|model| format!(" Try '{model}'."))
                .unwrap_or_default();
            AttentionItem {
                id: format!("att_model_removed_{}", warning.agent_id),
                kind: AttentionKind::ModelRemoved,
                session_id: SessionId(String::new()),
                session_title: String::new(),
                project_id: None,
                project_name: String::new(),
                turn_id: None,
                card_code: None,
                sentence: format!(
                    "Agent '{}' uses model '{}', which {} no longer lists.{suggestion}",
                    warning.agent_name, warning.missing_model, warning.harness_id
                ),
                action_label: "Change model".to_owned(),
                waiting_since_utc_ms: catalog
                    .harnesses
                    .get(&warning.harness_id)
                    .and_then(|entry| entry.refreshed_at_utc_ms)
                    .unwrap_or(0),
                gate: None,
                trigger_id: None,
                breakpoint_id: None,
                reason: None,
                card_id: None,
                agent_id: None,
                harness_id: None,
                flow_id: None,
            }
        })
        .collect();
    Ok(items)
}

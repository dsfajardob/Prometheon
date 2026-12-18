//! The settings file carried between machines, and where it is kept:
//! `GET /api/settings/export`, `POST /api/settings/import[?dry_run=true]` and
//! `GET /api/settings/storage`.
//!
//! Settings only (hard constraint 8): nothing here reads a workspace store. An import is checked
//! key by key like a `PATCH` and applied through the one write path of `settings.rs`. Reset stays
//! `PUT /api/settings` with an empty object.

use std::collections::BTreeSet;

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    AppSettings, FieldValidationError, SettingsExportFile, SettingsImportPreview,
    SettingsStorageInfo, now_utc_ms,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{
    definitions::ensure_no_secret,
    error::Spec002ApiError,
    routes::AppState,
    settings::{
        KNOWN_KEYS, check_settings_patch_locked, patch_settings_locked, read_user_settings,
        settings_file_path,
    },
};

/// The `kind` every settings export carries.
pub const SETTINGS_EXPORT_KIND: &str = "prometheon_settings";
/// The newest settings export this daemon reads and the one it writes.
pub const SETTINGS_EXPORT_SCHEMA_VERSION: u32 = 1;

/// The sub-router of the export, import and storage routes (nested under `/api`).
pub fn settings_portable_router() -> Router<AppState> {
    Router::new()
        .route("/settings/export", get(export_settings))
        .route("/settings/import", post(import_settings))
        .route("/settings/storage", get(storage_info))
}

async fn export_settings(
    State(state): State<AppState>,
) -> Result<Json<SettingsExportFile>, Spec002ApiError> {
    let settings = read_user_settings(&state.data_dir).await?;
    ensure_no_secret(&settings)?;
    Ok(Json(SettingsExportFile {
        schema_version: SETTINGS_EXPORT_SCHEMA_VERSION,
        kind: SETTINGS_EXPORT_KIND.to_owned(),
        exported_at_utc_ms: now_utc_ms(),
        settings,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct ImportQuery {
    #[serde(default)]
    dry_run: bool,
}

fn refusal(field: &str, code: &str, message: String) -> Spec002ApiError {
    Spec002ApiError::unprocessable(
        message.clone(),
        vec![FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message,
        }],
    )
}

/// The settings object of an export file whose kind and schema this daemon reads.
fn imported_settings(body: &Value) -> Result<&Map<String, Value>, Spec002ApiError> {
    if body.get("kind").and_then(Value::as_str) != Some(SETTINGS_EXPORT_KIND) {
        return Err(refusal(
            "kind",
            "wrong_kind",
            format!("This is not a settings file (kind must be '{SETTINGS_EXPORT_KIND}')."),
        ));
    }
    match body.get("schema_version").and_then(Value::as_u64) {
        Some(version) if version > u64::from(SETTINGS_EXPORT_SCHEMA_VERSION) => {
            return Err(refusal(
                "schema_version",
                "newer_schema",
                format!(
                    "This settings file was written by a newer version (schema {version}); this one reads up to {SETTINGS_EXPORT_SCHEMA_VERSION}."
                ),
            ));
        }
        Some(1..) => {}
        Some(0) | None => {
            return Err(refusal(
                "schema_version",
                "invalid_field",
                "The settings file has no valid schema_version.".to_owned(),
            ));
        }
    }
    body.get("settings")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            refusal(
                "settings",
                "invalid_field",
                "The settings file has no settings object.".to_owned(),
            )
        })
}

fn to_object(settings: &AppSettings) -> Result<Map<String, Value>, Spec002ApiError> {
    match serde_json::to_value(settings) {
        Ok(Value::Object(obj)) => Ok(obj),
        Ok(_) | Err(_) => Err(Spec002ApiError::internal("Failed to serialize settings")),
    }
}

/// Sorts the dotted paths under `path` into changed and unchanged, leaf by leaf through nested
/// groups, so the preview names `appearance.theme` rather than `appearance`.
fn classify(
    path: &str,
    old: Option<&Value>,
    new: Option<&Value>,
    preview: &mut SettingsImportPreview,
) {
    fn as_group<'a>(
        value: Option<&'a Value>,
        empty: &'a Map<String, Value>,
    ) -> Option<&'a Map<String, Value>> {
        value.map_or(Some(empty), Value::as_object)
    }
    let empty = Map::new();
    match (as_group(old, &empty), as_group(new, &empty)) {
        (Some(a), Some(b)) if old.is_some() || new.is_some() => {
            let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for key in keys {
                classify(&format!("{path}.{key}"), a.get(key), b.get(key), preview);
            }
        }
        (Some(_) | None, Some(_) | None) => {
            if old == new {
                preview.unchanged.push(path.to_owned());
            } else {
                preview.changed.push(path.to_owned());
            }
        }
    }
}

async fn import_settings(
    State(state): State<AppState>,
    Query(query): Query<ImportQuery>,
    Json(body): Json<Value>,
) -> Result<Json<SettingsImportPreview>, Spec002ApiError> {
    // The secret scan covers the whole file before anything else is read from it.
    ensure_no_secret(&body)?;
    let carried = imported_settings(&body)?;
    let _writing = state.settings_writes.lock().await;
    let current = to_object(&read_user_settings(&state.data_dir).await?)?;

    let mut preview = SettingsImportPreview::default();
    let mut accepted = Map::new();
    for (key, value) in carried.iter().filter(|(_, v)| !v.is_null()) {
        if KNOWN_KEYS.contains(&key.as_str()) {
            accepted.insert(key.clone(), value.clone());
        } else {
            preview.refused.push(FieldValidationError {
                field: key.clone(),
                code: "unknown_setting".to_owned(),
                message: format!("'{key}' is not a setting."),
            });
        }
    }
    // Checked like a PATCH of the keys still accepted; a key a refusal names is set aside and
    // the rest checked again, so one bad key never refuses the others.
    let imported = loop {
        if accepted.is_empty() {
            break Map::new();
        }
        let err = match check_settings_patch_locked(&state, &accepted).await {
            Ok(settings) => break to_object(&settings)?,
            Err(err) if err.0.status == StatusCode::UNPROCESSABLE_ENTITY.as_u16() => err.0,
            Err(err) => return Err(err),
        };
        let named: BTreeSet<String> = err
            .fields
            .iter()
            .filter_map(|f| f.field.split('.').next())
            .filter(|key| accepted.contains_key(*key))
            .map(str::to_owned)
            .collect();
        if named.is_empty() {
            accepted.clear();
        }
        for key in named {
            accepted.remove(&key);
        }
        preview.refused.extend(err.fields);
    };

    for key in accepted.keys() {
        classify(key, current.get(key), imported.get(key), &mut preview);
    }
    if !query.dry_run && !preview.changed.is_empty() {
        let patch: Map<String, Value> = accepted
            .into_iter()
            .map(|(key, raw)| {
                let value = imported.get(&key).cloned().unwrap_or(raw);
                (key, value)
            })
            .collect();
        let _applied = patch_settings_locked(&state, Value::Object(patch)).await?;
    }
    Ok(Json(preview))
}

async fn storage_info(
    State(state): State<AppState>,
) -> Result<Json<SettingsStorageInfo>, Spec002ApiError> {
    let known = state.db.list_workspaces().await.map_err(|err| {
        Spec002ApiError::internal(format!("Failed to list the known workspaces: {err}"))
    })?;
    Ok(Json(SettingsStorageInfo {
        data_dir: state.data_dir.clone(),
        settings_file: settings_file_path(&state.data_dir),
        daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        known_workspace_count: u32::try_from(known.len()).unwrap_or(u32::MAX),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_names_leaf_paths_of_nested_groups() {
        let mut preview = SettingsImportPreview::default();
        let old = serde_json::json!({"theme": "dark", "density": "compact"});
        let new = serde_json::json!({"theme": "light", "density": "compact"});
        classify("appearance", Some(&old), Some(&new), &mut preview);
        classify(
            "start_page",
            None,
            Some(&serde_json::json!("flows")),
            &mut preview,
        );
        classify(
            "default_yolo",
            Some(&serde_json::json!(true)),
            Some(&serde_json::json!(true)),
            &mut preview,
        );
        assert_eq!(preview.changed, ["appearance.theme", "start_page"]);
        assert_eq!(preview.unchanged, ["appearance.density", "default_yolo"]);
    }
}

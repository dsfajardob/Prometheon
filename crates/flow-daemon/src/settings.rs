//! The user's app settings: `GET` and `PUT /api/settings` over `{data_dir}/settings.json`.
//!
//! Configuration only (hard constraints 2 and 8). The routes of this file are merged into the
//! API router by `routes::build_router`.

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use axum::{Json, Router, extract::State, routing::get};
use flow_contracts::{AppSettings, FieldValidationError, HarnessId};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::{
    definitions::{atomic_write_file, ensure_no_secret},
    error::Spec002ApiError,
    routes::AppState,
};

const KNOWN_KEYS: [&str; 6] = [
    "default_orchestrator_harness",
    "workspace_root",
    "default_max_parallel_cards",
    "skill_library_path",
    "legacy_code_check_command",
    "local_model_server_url",
];

/// Returns `{data_dir}/settings.json`.
#[must_use]
pub fn settings_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

/// The sub-router of the settings routes (nested under `/api`).
pub fn settings_router() -> Router<AppState> {
    Router::new().route("/settings", get(get_settings).put(put_settings))
}

fn parse_opt<T: DeserializeOwned>(
    obj: &Map<String, Value>,
    field: &str,
    errors: &mut Vec<FieldValidationError>,
) -> Option<T> {
    let val = obj.get(field).filter(|v| !v.is_null())?;
    serde_json::from_value::<T>(val.clone()).map_or_else(
        |err| {
            errors.push(FieldValidationError {
                field: field.to_owned(),
                code: "invalid_field".to_owned(),
                message: format!("Invalid value for '{field}': {err}"),
            });
            None
        },
        Some,
    )
}

fn parse_settings_object(raw: &Value) -> Result<AppSettings, Spec002ApiError> {
    let Some(obj) = raw.as_object() else {
        let message = "Settings payload must be a JSON object.".to_owned();
        return Err(Spec002ApiError::unprocessable(
            message.clone(),
            vec![FieldValidationError {
                field: "settings".to_owned(),
                code: "invalid_settings".to_owned(),
                message,
            }],
        ));
    };
    ensure_no_secret(raw)?;

    let mut errors = Vec::new();
    let settings = AppSettings {
        default_orchestrator_harness: parse_opt::<HarnessId>(
            obj,
            "default_orchestrator_harness",
            &mut errors,
        ),
        workspace_root: parse_opt::<PathBuf>(obj, "workspace_root", &mut errors),
        default_max_parallel_cards: parse_opt::<NonZeroU32>(
            obj,
            "default_max_parallel_cards",
            &mut errors,
        ),
        skill_library_path: parse_opt::<PathBuf>(obj, "skill_library_path", &mut errors),
        legacy_code_check_command: parse_opt::<String>(
            obj,
            "legacy_code_check_command",
            &mut errors,
        ),
        local_model_server_url: parse_opt::<String>(obj, "local_model_server_url", &mut errors),
    };
    if !errors.is_empty() {
        let detail = if errors.len() == 1 {
            errors[0].message.clone()
        } else {
            "Settings validation failed".to_owned()
        };
        return Err(Spec002ApiError::unprocessable(detail, errors));
    }
    Ok(settings)
}

async fn read_settings_raw(path: &Path) -> Result<Option<String>, Spec002ApiError> {
    match tokio::fs::read_to_string(path).await {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(Spec002ApiError::internal(format!(
            "Failed to read settings file: {err}"
        ))),
    }
}

async fn get_settings(State(state): State<AppState>) -> Result<Json<AppSettings>, Spec002ApiError> {
    let Some(raw) = read_settings_raw(&settings_file_path(&state.data_dir)).await? else {
        return Ok(Json(AppSettings::default()));
    };
    let settings: AppSettings = serde_json::from_str(&raw).map_err(|err| {
        Spec002ApiError::internal(format!("Failed to parse settings file: {err}"))
    })?;
    Ok(Json(settings))
}

async fn put_settings(
    State(state): State<AppState>,
    Json(raw): Json<Value>,
) -> Result<Json<AppSettings>, Spec002ApiError> {
    let settings = parse_settings_object(&raw)?;
    let path = settings_file_path(&state.data_dir);
    let mut merged = match read_settings_raw(&path).await? {
        None => Map::new(),
        Some(text) => {
            let parsed: Value = serde_json::from_str(&text).map_err(|err| {
                Spec002ApiError::internal(format!("Failed to parse existing settings file: {err}"))
            })?;
            let Some(mut obj) = parsed.as_object().cloned() else {
                return Err(Spec002ApiError::internal(
                    "Existing settings file does not contain a JSON object",
                ));
            };
            obj.retain(|k, _| !KNOWN_KEYS.contains(&k.as_str()));
            obj
        }
    };
    if let Value::Object(known) = serde_json::to_value(&settings)
        .map_err(|err| Spec002ApiError::internal(format!("Failed to serialize settings: {err}")))?
    {
        merged.extend(known);
    }
    // The keys kept from the existing file are written again: a secret someone put there by hand
    // must not be stored a second time by the app (hard constraint 2).
    let merged = Value::Object(merged);
    ensure_no_secret(&merged)?;
    let pretty = serde_json::to_string_pretty(&merged).map_err(|err| {
        Spec002ApiError::internal(format!("Failed to format settings JSON: {err}"))
    })?;
    atomic_write_file(&path, &format!("{pretty}\n"))
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to write settings file: {err}"))
        })?;
    Ok(Json(settings))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn known_keys_match_all_app_settings_fields() -> Result<(), Box<dyn std::error::Error>> {
        let full = AppSettings {
            default_orchestrator_harness: Some(HarnessId::new("ClaudeCode")),
            workspace_root: Some(PathBuf::from("/tmp/workspaces")),
            default_max_parallel_cards: Some(NonZeroU32::MIN),
            skill_library_path: Some(PathBuf::from("/tmp/skills")),
            legacy_code_check_command: Some("cargo test".to_owned()),
            local_model_server_url: Some("http://127.0.0.1:1234/v1".to_owned()),
        };
        let value = serde_json::to_value(&full)?;
        let obj = value
            .as_object()
            .ok_or("AppSettings must serialize as a JSON object")?;
        let serialized_keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        let known_keys: BTreeSet<&str> = KNOWN_KEYS.into_iter().collect();
        assert_eq!(serialized_keys, known_keys);
        Ok(())
    }
}

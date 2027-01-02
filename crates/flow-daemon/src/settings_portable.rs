//! The settings file carried between machines, and where it is kept:
//! `GET /api/settings/export`, `POST /api/settings/import[?dry_run=true]` and
//! `GET /api/settings/storage`.
//!
//! Settings only (hard constraint 8): nothing here reads a workspace store. An import is checked
//! key by key like a `PATCH` and applied through the one write path of `settings.rs`. Reset stays
//! `PUT /api/settings` with an empty object.
//!
//! One setting is never turned on by a file: the developer switch for raw theme CSS
//! (`appearance.raw_theme_css`, D-104). It is turned on in Settings, behind its warning. Where
//! it is off, a file that holds `true` is applied without it and the preview names it.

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

/// Takes `appearance.raw_theme_css: true` out of an imported group, and answers whether it did.
/// `false` stays: a file may turn the switch off.
fn drop_raw_css_switch(key: &str, value: &mut Value) -> bool {
    if key != "appearance" {
        return false;
    }
    let Some(group) = value.as_object_mut() else {
        return false;
    };
    if group.get("raw_theme_css") != Some(&Value::Bool(true)) {
        return false;
    }
    group.remove("raw_theme_css");
    true
}

fn not_a_setting(path: &str) -> FieldValidationError {
    FieldValidationError {
        field: path.to_owned(),
        code: "unknown_setting".to_owned(),
        message: format!("'{path}' is not a setting."),
    }
}

/// The fields of a refusal (422); any other error is passed on.
fn refusal_fields(err: Spec002ApiError) -> Result<Vec<FieldValidationError>, Spec002ApiError> {
    if err.0.status == StatusCode::UNPROCESSABLE_ENTITY.as_u16() {
        Ok(err.0.fields)
    } else {
        Err(err)
    }
}

/// The accepted top-level keys the refusal names.
fn carried_keys(
    fields: &[FieldValidationError],
    accepted: &Map<String, Value>,
) -> BTreeSet<String> {
    fields
        .iter()
        .filter_map(|f| f.field.split('.').next())
        .filter(|key| accepted.contains_key(*key))
        .map(str::to_owned)
        .collect()
}

/// The stall warning must come before the stop: a refusal of their order that names the one
/// the import does not carry names the one it carries instead.
fn point_at_carried(fields: &mut [FieldValidationError], accepted: &Map<String, Value>) {
    const STALL_ORDER: [&str; 2] = ["stall_warn_minutes", "stall_stop_minutes"];
    for field in fields {
        let Some(other) = STALL_ORDER.iter().find(|k| **k != field.field) else {
            continue;
        };
        if STALL_ORDER.contains(&field.field.as_str())
            && !accepted.contains_key(&field.field)
            && accepted.contains_key(*other)
        {
            (*other).clone_into(&mut field.field);
        }
    }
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
    let switch_is_on = current
        .get("appearance")
        .and_then(|group| group.get("raw_theme_css"))
        == Some(&Value::Bool(true));
    for (key, value) in carried.iter().filter(|(_, v)| !v.is_null()) {
        if !KNOWN_KEYS.contains(&key.as_str()) {
            preview.refused.push(not_a_setting(key));
            continue;
        }
        let mut value = value.clone();
        // Where the switch is on already, `true` in the file changes nothing and stays.
        if !switch_is_on && drop_raw_css_switch(key, &mut value) {
            preview.refused.push(FieldValidationError {
                field: "appearance.raw_theme_css".to_owned(),
                code: "not_imported".to_owned(),
                message: "Raw theme CSS is turned on in Settings, never by an imported file."
                    .to_owned(),
            });
            if value.as_object().is_some_and(Map::is_empty) {
                continue;
            }
        }
        accepted.insert(key.clone(), value);
    }
    // Checked like a PATCH of the keys still accepted; a key a refusal names is set aside and
    // the rest checked again, so one bad key never refuses the others. Every accepted key ends
    // in `refused` or in the preview.
    let imported = loop {
        if accepted.is_empty() {
            break Map::new();
        }
        let mut fields = match check_settings_patch_locked(&state, &accepted).await {
            Ok((settings, dropped)) => {
                preview
                    .refused
                    .extend(dropped.iter().map(|path| not_a_setting(path)));
                break to_object(&settings)?;
            }
            Err(err) => refusal_fields(err)?,
        };
        point_at_carried(&mut fields, &accepted);
        let mut named = carried_keys(&fields, &accepted);
        if named.is_empty() {
            // The refusal names only stored keys: each accepted key is checked alone.
            let together = std::mem::take(&mut fields);
            for (key, value) in &accepted {
                let alone = Map::from_iter([(key.clone(), value.clone())]);
                if let Err(err) = check_settings_patch_locked(&state, &alone).await {
                    let mut own = refusal_fields(err)?;
                    for field in &mut own {
                        if field.field.split('.').next() != Some(key.as_str()) {
                            field.field.clone_from(key);
                        }
                    }
                    named.insert(key.clone());
                    fields.extend(own);
                }
            }
            if named.is_empty() {
                // Each key passes alone but not together: all of them are refused, by name.
                named = accepted.keys().cloned().collect();
                fields = together
                    .iter()
                    .flat_map(|reason| {
                        named.iter().map(|key| FieldValidationError {
                            field: key.clone(),
                            code: reason.code.clone(),
                            message: reason.message.clone(),
                        })
                    })
                    .collect();
            }
        }
        for key in &named {
            accepted.remove(key);
        }
        preview.refused.extend(fields);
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

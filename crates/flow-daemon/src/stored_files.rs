//! Writing over a JSON file the user, or a newer Prometheon, may have written: flow, agent and
//! session-template files, the app settings and the project settings.
//!
//! One rule for all of them: read the stored file; refuse it (409 `STORE_NEWER_THAN_APP`, nothing
//! written) when its `schema_version` is newer than this app knows; keep the stored keys this
//! writer does not own (a newer version's keys, at any depth inside objects); lay the new content
//! over them; secret-scan the merged result; write it atomically.

use std::path::Path;

use flow_contracts::{
    AgentConfigFile, DaemonSettingsFile, FlowConfigFile, PROJECT_SETTINGS_SCHEMA_VERSION,
    ProjectSettingsFile, SessionTemplateConfigFile, UnknownKeys,
};
use flow_engine::overlay_json_value;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{
    definitions::{atomic_write_file, ensure_no_secret},
    error::DaemonError,
};

/// A stored JSON shape that keeps the top-level keys it does not know in an `extra` map.
pub(crate) trait KeepsUnknownKeys: Serialize + DeserializeOwned {
    fn unknown_keys(&self) -> &UnknownKeys;
}

macro_rules! keeps_unknown_keys {
    ($($ty:ty),* $(,)?) => {
        $(impl KeepsUnknownKeys for $ty {
            fn unknown_keys(&self) -> &UnknownKeys {
                &self.extra
            }
        })*
    };
}

keeps_unknown_keys!(
    AgentConfigFile,
    FlowConfigFile,
    SessionTemplateConfigFile,
    ProjectSettingsFile,
    DaemonSettingsFile,
);

/// The `schema_version` a stored JSON object declares, when it declares a number.
#[must_use]
pub(crate) fn stored_schema_version(stored: &Map<String, Value>) -> Option<u64> {
    stored.get("schema_version").and_then(Value::as_u64)
}

/// Refuses `stored` when its `schema_version` is newer than `app_schema_version`; `what` names the
/// file in the message ("flow 'flw_1'", a path).
pub(crate) fn refuse_newer_file(
    stored: &Map<String, Value>,
    what: &str,
    app_schema_version: u32,
) -> Result<(), DaemonError> {
    match stored_schema_version(stored).filter(|v| *v > u64::from(app_schema_version)) {
        Some(version) => Err(DaemonError::NewerStore(format!(
            "{what} is stored with schema_version {version}, newer than this Prometheon supports \
             ({app_schema_version}). Install a newer Prometheon to change it; this version leaves \
             the file as it is."
        ))),
        None => Ok(()),
    }
}

/// The keys of `stored` that `T` does not own and `written` does not set, at any depth inside
/// objects that both hold (arrays and scalars belong to whoever writes them). A top-level key is
/// owned when, set beside `written`, it parses into a field of `T` rather than into its unknown
/// keys; a nested key is owned when setting it changes what `T` reads. A value that makes `T`
/// fail to parse counts as owned.
#[must_use]
pub(crate) fn unowned_keys<T: KeepsUnknownKeys>(
    stored: &Map<String, Value>,
    written: &Map<String, Value>,
) -> Map<String, Value> {
    let root = Value::Object(written.clone());
    let baseline = serde_json::from_value::<T>(root.clone())
        .ok()
        .and_then(|parsed| serde_json::to_value(parsed).ok());
    let mut path = Vec::new();
    collect_unowned::<T>(stored, written, &root, baseline.as_ref(), &mut path)
}

fn collect_unowned<T: KeepsUnknownKeys>(
    stored: &Map<String, Value>,
    written: &Map<String, Value>,
    root: &Value,
    baseline: Option<&Value>,
    path: &mut Vec<String>,
) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, value) in stored {
        path.push(key.clone());
        match (written.get(key), value) {
            (Some(Value::Object(inner_written)), Value::Object(inner_stored)) => {
                let inner = collect_unowned::<T>(inner_stored, inner_written, root, baseline, path);
                if !inner.is_empty() {
                    out.insert(key.clone(), Value::Object(inner));
                }
            }
            (Some(_), _) => {}
            (None, _) => {
                if !owns_key::<T>(root, baseline, path, value) {
                    out.insert(key.clone(), value.clone());
                }
            }
        }
        path.pop();
    }
    out
}

fn owns_key<T: KeepsUnknownKeys>(
    root: &Value,
    baseline: Option<&Value>,
    path: &[String],
    value: &Value,
) -> bool {
    let mut probe = root.clone();
    if !set_at(&mut probe, path, value.clone()) {
        return true;
    }
    let Ok(parsed) = serde_json::from_value::<T>(probe) else {
        return true;
    };
    match path {
        [key] => !parsed.unknown_keys().contains_key(key),
        _ => match (baseline, serde_json::to_value(&parsed)) {
            (Some(before), Ok(after)) => *before != after,
            (None, _) | (_, Err(_)) => true,
        },
    }
}

fn set_at(target: &mut Value, path: &[String], value: Value) -> bool {
    let Some((last, parents)) = path.split_last() else {
        return false;
    };
    let mut node = target;
    for key in parents {
        match node.get_mut(key) {
            Some(next) => node = next,
            None => return false,
        }
    }
    match node.as_object_mut() {
        Some(object) => {
            object.insert(last.clone(), value);
            true
        }
        None => false,
    }
}

/// `written` laid over the keys of `stored` that `T` does not own (see [`unowned_keys`]), and
/// whether any stored key was kept.
pub(crate) fn merge_over_stored<T: KeepsUnknownKeys>(
    written: &Value,
    stored: &Map<String, Value>,
) -> (Value, bool) {
    let Value::Object(owned) = written else {
        return (written.clone(), false);
    };
    let kept = unowned_keys::<T>(stored, owned);
    if kept.is_empty() {
        return (written.clone(), false);
    }
    (overlay_json_value(&Value::Object(kept), written), true)
}

/// The text to write for `config` over a stored definition file (`stored`: its text, when there
/// is one). Every write over a user's flow, agent or session-template file goes through here. A
/// stored file newer than `app_schema_version` is refused and left as it is; `what` names it
/// ("agent 'agt_1'"). Otherwise the stored keys this writer does not own are kept, with the new
/// JSON laid over them, and the result is secret-scanned. A stored file that is not a JSON object
/// is written over.
pub(crate) fn definition_file_body<T: KeepsUnknownKeys>(
    config: &T,
    stored: Option<&str>,
    what: &str,
    app_schema_version: u32,
) -> Result<String, DaemonError> {
    // Written from the struct, so its keys keep their declared order when nothing is kept.
    let plain = format!("{}\n", serde_json::to_string_pretty(config)?);
    let on_disk = stored.and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let Some(Value::Object(on_disk)) = on_disk else {
        return Ok(plain);
    };
    refuse_newer_file(&on_disk, what, app_schema_version)?;
    let (merged, kept_any) = merge_over_stored::<T>(&serde_json::to_value(config)?, &on_disk);
    if !kept_any {
        return Ok(plain);
    }
    // Keys kept from the file on disk are written again by the app, so they are scanned like
    // everything else the app writes (a secret put in by hand is refused, never re-saved).
    ensure_no_secret(&merged)?;
    Ok(format!("{}\n", serde_json::to_string_pretty(&merged)?))
}

/// Changes `<workspace>/.prometheon/settings.json` (`settings_path`, from `WorkspacePaths`) with
/// `change`; the one read-modify-write of the project settings file. A missing file starts empty.
/// A file that does not parse is an error naming it (never replaced with defaults); a newer
/// `schema_version` is refused. The keys this version does not own are kept, the merged file is
/// secret-scanned and written atomically.
pub(crate) async fn update_project_settings_file<F>(
    settings_path: &Path,
    change: F,
) -> Result<(), DaemonError>
where
    F: FnOnce(&mut ProjectSettingsFile) -> Result<(), DaemonError>,
{
    let unreadable = |detail: String| {
        DaemonError::Unprocessable(format!(
            "{} could not be read ({detail}). Fix or remove it; it is left as it is.",
            settings_path.display()
        ))
    };
    let stored = match tokio::fs::read_to_string(settings_path).await {
        Ok(raw) => Some(
            serde_json::from_str::<Map<String, Value>>(&raw)
                .map_err(|err| unreadable(err.to_string()))?,
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(DaemonError::Io(err)),
    };
    let mut file = match &stored {
        Some(stored) => {
            refuse_newer_file(
                stored,
                &settings_path.display().to_string(),
                PROJECT_SETTINGS_SCHEMA_VERSION,
            )?;
            serde_json::from_value::<ProjectSettingsFile>(Value::Object(stored.clone()))
                .map_err(|err| unreadable(err.to_string()))?
        }
        None => ProjectSettingsFile::default(),
    };
    change(&mut file)?;
    file.schema_version = Some(PROJECT_SETTINGS_SCHEMA_VERSION);
    let new = serde_json::to_value(&file)?;
    let (merged, kept_any) = match &stored {
        Some(stored) => merge_over_stored::<ProjectSettingsFile>(&new, stored),
        None => (new, false),
    };
    ensure_no_secret(&merged)?;
    let body = if kept_any {
        serde_json::to_string_pretty(&merged)?
    } else {
        serde_json::to_string_pretty(&file)?
    };
    atomic_write_file(settings_path, &format!("{body}\n")).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn keeps_only_keys_the_writer_does_not_own_at_any_depth() {
        let stored = object(json!({
            "schema_version": 1,
            "delivery_policy": "branch_only",
            "future_top": { "a": 1 },
            "plugin_settings": { "p": { "x": 1 } },
        }));
        let written = object(json!({ "schema_version": 1 }));
        let kept = unowned_keys::<ProjectSettingsFile>(&stored, &written);
        assert_eq!(kept, object(json!({ "future_top": { "a": 1 } })));

        let settings_stored = object(json!({
            "appearance": { "theme": "dark", "future_nested": 7 },
            "stall_warn_minutes": 5,
        }));
        let settings_written = object(json!({ "appearance": {} }));
        let kept = unowned_keys::<DaemonSettingsFile>(&settings_stored, &settings_written);
        assert_eq!(
            kept,
            object(json!({ "appearance": { "future_nested": 7 } }))
        );
    }

    #[test]
    fn refuses_a_newer_file_and_names_it() {
        let stored = object(json!({ "schema_version": 9 }));
        let refused = refuse_newer_file(&stored, "agent 'agt_1'", 1);
        assert!(
            matches!(refused, Err(DaemonError::NewerStore(ref m)) if m.contains("agt_1") && m.contains('9'))
        );
        assert!(refuse_newer_file(&object(json!({ "schema_version": 1 })), "x", 1).is_ok());
    }
}

//! Writing over a JSON file the user, or a newer Prometheon, may have written: flow, agent and
//! session-template files, the app settings and the project settings.
//!
//! One rule for all of them: read the stored file; refuse it (409 `STORE_NEWER_THAN_APP`, nothing
//! written) when its `schema_version` is newer than this app knows; keep the stored keys this
//! writer does not own (a newer version's keys, at any depth inside objects); lay the new content
//! over them; secret-scan the merged result; write it atomically.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use flow_contracts::{
    AgentConfigFile, DaemonSettingsFile, FlowConfigFile, PROJECT_SETTINGS_SCHEMA_VERSION,
    ProjectSettingsFile, SessionTemplateConfigFile, UnknownKeys,
};
use flow_engine::overlay_json_value;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{
    definitions::{atomic_write_file, ensure_no_secret, rollback_file},
    error::DaemonError,
    workspace_stores::WorkspaceStore,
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

/// The top-level groups of the app settings file inside which a newer version's keys are kept at
/// any depth: a write that does not touch `appearance.future` keeps it.
pub(crate) const SETTINGS_NESTED_GROUPS: &[&str] = &[
    "appearance",
    "notifications",
    "concurrency",
    "profile",
    "locale",
];
/// The groups of the project settings file inside which nested unknown keys are kept: none.
/// Every known group there is a list (`agent_overrides`, `disabled_nodes`, `env_names`,
/// `enabled_plugins`), a map whose entries the writer owns whole (`plugin_settings`) or a scalar,
/// so only the file's top-level unknown keys are kept.
pub(crate) const PROJECT_SETTINGS_NESTED_GROUPS: &[&str] = &[];
/// Definition files (agent, flow, flow template, session template) keep unknown keys at the top
/// level only: a nested object belongs to whoever writes it, so the fields of an enum variant the
/// user switched away from never come back.
pub(crate) const DEFINITION_NESTED_GROUPS: &[&str] = &[];

/// The keys of `stored` that `T` does not own and `written` does not set: at the top level, and
/// at any depth inside the top-level objects named in `nested_groups` when both hold them (arrays
/// and scalars belong to whoever writes them). A top-level key is owned when, set beside
/// `written`, it parses into a field of `T` rather than into its unknown keys; a nested key is
/// owned when setting it changes what `T` reads. A value that makes `T` fail to parse counts as
/// owned.
#[must_use]
pub(crate) fn unowned_keys<T: KeepsUnknownKeys>(
    stored: &Map<String, Value>,
    written: &Map<String, Value>,
    nested_groups: &[&str],
) -> Map<String, Value> {
    let root = Value::Object(written.clone());
    let baseline = serde_json::from_value::<T>(root.clone())
        .ok()
        .and_then(|parsed| serde_json::to_value(parsed).ok());
    let mut path = Vec::new();
    collect_unowned::<T>(
        stored,
        written,
        &root,
        baseline.as_ref(),
        nested_groups,
        &mut path,
    )
}

fn collect_unowned<T: KeepsUnknownKeys>(
    stored: &Map<String, Value>,
    written: &Map<String, Value>,
    root: &Value,
    baseline: Option<&Value>,
    nested_groups: &[&str],
    path: &mut Vec<String>,
) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, value) in stored {
        path.push(key.clone());
        let descend = path.len() > 1 || nested_groups.contains(&key.as_str());
        match (written.get(key), value) {
            (Some(Value::Object(inner_written)), Value::Object(inner_stored)) if descend => {
                let inner = collect_unowned::<T>(
                    inner_stored,
                    inner_written,
                    root,
                    baseline,
                    nested_groups,
                    path,
                );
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
    nested_groups: &[&str],
) -> (Value, bool) {
    let Value::Object(owned) = written else {
        return (written.clone(), false);
    };
    let kept = unowned_keys::<T>(stored, owned, nested_groups);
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
    let (merged, kept_any) = merge_over_stored::<T>(
        &serde_json::to_value(config)?,
        &on_disk,
        DEFINITION_NESTED_GROUPS,
    );
    if !kept_any {
        return Ok(plain);
    }
    // Keys kept from the file on disk are written again by the app, so they are scanned like
    // everything else the app writes (a secret put in by hand is refused, never re-saved).
    ensure_no_secret(&merged)?;
    Ok(format!("{}\n", serde_json::to_string_pretty(&merged)?))
}

/// A checked change of `<workspace>/.prometheon/settings.json`, ready to write: everything that
/// can refuse it has run. Written before the store write that goes with it, and put back with
/// [`ProjectSettingsWrite::restore`] when that store write fails.
#[derive(Debug)]
pub(crate) struct ProjectSettingsWrite {
    path: PathBuf,
    previous: Option<String>,
    body: String,
}

impl ProjectSettingsWrite {
    /// Writes the new file atomically.
    pub(crate) async fn write(&self) -> Result<(), DaemonError> {
        atomic_write_file(&self.path, &self.body).await?;
        Ok(())
    }

    /// Puts the file back as it was before [`Self::write`] (removes it when there was none).
    pub(crate) async fn restore(&self) {
        rollback_file(&self.path, self.previous.as_deref()).await;
    }
}

/// Reads `<workspace>/.prometheon/settings.json` (`settings_path`, from `WorkspacePaths`), applies
/// `change` and builds the file to write, writing nothing. A missing file starts empty. A file
/// that does not parse is an error naming it (never replaced with defaults); a newer
/// `schema_version` is refused. The keys this version does not own are kept and the merged file
/// is secret-scanned. The caller holds the workspace's `lock_settings_file` until the file and
/// the store write that goes with it are done.
pub(crate) async fn prepare_project_settings_file<F>(
    settings_path: &Path,
    change: F,
) -> Result<ProjectSettingsWrite, DaemonError>
where
    F: FnOnce(&mut ProjectSettingsFile) -> Result<(), DaemonError>,
{
    let unreadable = |detail: String| {
        DaemonError::Unprocessable(format!(
            "{} could not be read ({detail}). Fix or remove it; it is left as it is.",
            settings_path.display()
        ))
    };
    let previous = match tokio::fs::read_to_string(settings_path).await {
        Ok(raw) => Some(raw),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(DaemonError::Io(err)),
    };
    let stored = match &previous {
        Some(raw) => Some(
            serde_json::from_str::<Map<String, Value>>(raw)
                .map_err(|err| unreadable(err.to_string()))?,
        ),
        None => None,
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
        Some(stored) => {
            merge_over_stored::<ProjectSettingsFile>(&new, stored, PROJECT_SETTINGS_NESTED_GROUPS)
        }
        None => (new, false),
    };
    ensure_no_secret(&merged)?;
    let body = if kept_any {
        serde_json::to_string_pretty(&merged)?
    } else {
        serde_json::to_string_pretty(&file)?
    };
    Ok(ProjectSettingsWrite {
        path: settings_path.to_path_buf(),
        previous,
        body: format!("{body}\n"),
    })
}

type SettingsPathLocks =
    std::sync::Mutex<HashMap<PathBuf, std::sync::Weak<tokio::sync::Mutex<()>>>>;

fn settings_path_locks() -> &'static SettingsPathLocks {
    static LOCKS: OnceLock<SettingsPathLocks> = OnceLock::new();
    LOCKS.get_or_init(SettingsPathLocks::default)
}

/// One lock per settings file path for the whole daemon (PLUGON-02): every workspace store takes
/// it as its settings file lock, so two stores opened on the same workspace still never
/// interleave a change of its settings file, whichever writer makes it. Dead weak entries are
/// pruned on lookup so temporary workspaces never leak memory.
pub(crate) fn settings_path_lock(path: &Path) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = crate::lock::lock_mutex(settings_path_locks());
    locks.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = locks.get(path).and_then(std::sync::Weak::upgrade) {
        return existing;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(path.to_path_buf(), Arc::downgrade(&lock));
    lock
}

/// Changes the project settings file of `store` with `change` when no store write goes with it
/// (see [`prepare_project_settings_file`]), under the workspace's settings file lock (daemon-wide
/// for that file's path).
pub(crate) async fn update_project_settings_file<F>(
    store: &WorkspaceStore,
    change: F,
) -> Result<(), DaemonError>
where
    F: FnOnce(&mut ProjectSettingsFile) -> Result<(), DaemonError>,
{
    let _settings_file = store.lock_settings_file().await;
    prepare_project_settings_file(&store.paths().settings_file, change)
        .await?
        .write()
        .await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn keeps_only_keys_the_writer_does_not_own_in_the_named_groups() {
        let stored = object(json!({
            "schema_version": 1,
            "delivery_policy": "branch_only",
            "future_top": { "a": 1 },
            "plugin_settings": { "p": { "x": 1 } },
        }));
        let written = object(json!({ "schema_version": 1 }));
        let kept = unowned_keys::<ProjectSettingsFile>(&stored, &written, &[]);
        assert_eq!(kept, object(json!({ "future_top": { "a": 1 } })));

        let settings_stored = object(json!({
            "appearance": { "theme": "dark", "future_nested": 7 },
            "stall_warn_minutes": 5,
        }));
        let settings_written = object(json!({ "appearance": {} }));
        let kept = unowned_keys::<DaemonSettingsFile>(
            &settings_stored,
            &settings_written,
            SETTINGS_NESTED_GROUPS,
        );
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

    #[test]
    fn settings_path_lock_shares_live_mutex_and_prunes_dropped_entries() {
        let p1 = PathBuf::from("/tmp/prometheon-test-lock-prune-1");
        let p2 = PathBuf::from("/tmp/prometheon-test-lock-prune-2");
        let a = settings_path_lock(&p1);
        let b = settings_path_lock(&p1);
        assert!(Arc::ptr_eq(&a, &b), "live callers share one mutex");
        drop((a, b));
        let live = settings_path_lock(&p2);
        let locks = crate::lock::lock_mutex(settings_path_locks());
        assert!(!locks.contains_key(&p1), "dropped path lock must be pruned");
        assert!(locks.contains_key(&p2), "live path lock must remain");
        drop(locks);
        drop(live);
    }
}

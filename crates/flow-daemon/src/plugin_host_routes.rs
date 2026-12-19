#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `/api/plugins/{id}/actions|data|traces` (PLUGHOST-02, D-078): the host runs a plugin's declared
//! action on an explicit POST through the bounded runner and logs it, and reads the JSON files its
//! manifest declares. Every route answers only for a plugin effective in the named project, found
//! by the same resolver path runs use; anything else is 404. A GET reads only inside the plugin's
//! data folder, follows no symlink, creates nothing and starts no process.

use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::*;
use flow_engine::{
    InstalledPluginInput, PluginLayerInputs, collect_secret_pattern_hits, invalid_plugin_settings,
    resolve_effective_plugins,
};
use flow_harnesses::{PluginCallLimits, PluginServerSpec, run_plugin_tool};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    error::{DaemonError, Spec002ApiError},
    library_db::LibraryConfigStore,
    plugins_routes::installed_entries,
    projects_routes::open_project_store_for_write,
    routes::AppState,
};

/// The largest data or trace file the host reads.
const MAX_JSON_BYTES: u64 = 2 * 1024 * 1024;
/// The host-written action log, in the plugin's data folder.
const ACTION_LOG: &str = "actions.log.jsonl";
const MAX_WALK_ENTRIES: usize = 10_000;
const MAX_WALK_DEPTH: usize = 16;
const MAX_TRACE_FILES: usize = 200;

type Res<T> = Result<T, Spec002ApiError>;

/// A plugin effective in one project: what the routes need of it.
struct Effective {
    root: PathBuf,
    data_dir: PathBuf,
    plugin_root: PathBuf,
    manifest: PrometheonPluginManifest,
    settings: BTreeMap<String, Value>,
}

fn not_on(id: &str) -> Spec002ApiError {
    DaemonError::NotFound(format!("Plugin '{id}' is not on for this project")).into()
}

fn internal(e: impl std::fmt::Display) -> Spec002ApiError {
    DaemonError::Internal(e.to_string()).into()
}

/// The plugin as runs resolve it for `project`: the installed list for that workspace (a missing
/// Git copy counts as changed files), then the app and project layers. 404 unless it is on.
async fn effective(st: &AppState, id: &str, project: &ProjectId) -> Res<Effective> {
    let ws = st
        .db
        .get_workspace(project)
        .await?
        .ok_or_else(|| not_on(id))?;
    let paths = WorkspacePaths::of(&ws.root_path);
    let data_dir = paths.plugin_data_dir(id).ok_or_else(|| not_on(id))?;
    // An unreadable settings file means no plugin, as in a run (fail closed).
    let ps: ProjectSettingsFile = match tokio::fs::read_to_string(&paths.settings_file).await {
        Ok(raw) => serde_json::from_str(&raw).map_err(|_| not_on(id))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ProjectSettingsFile::default(),
        Err(_) => return Err(not_on(id)),
    };
    let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
    let (c, r) = (cfg.clone(), ws.root_path.clone());
    let listed = tokio::task::spawn_blocking(move || installed_entries(&c, &r))
        .await
        .map_err(internal)?;
    let entry = (listed.iter())
        .find(|e| {
            e.record
                .as_ref()
                .is_some_and(|r| r.plugin_id.as_str() == id)
        })
        .ok_or_else(|| not_on(id))?;
    let record = entry.record.as_ref().ok_or_else(|| not_on(id))?;
    let input = InstalledPluginInput {
        record,
        manifest: &entry.manifest,
        compatibility: &entry.compatibility,
        review_hash: &entry.review_hash,
        pin_matches: matches!(entry.state, PluginState::Off | PluginState::On),
    };
    let layers = PluginLayerInputs {
        app_settings: &cfg.plugin_settings,
        project: &ps,
        agent_file: None,
        agent: None,
        flow_node: None,
        session: None,
    };
    let resolved = resolve_effective_plugins(&[input], &layers, PluginRunKind::Work, true);
    let on = resolved
        .into_iter()
        .find(|p| p.enabled)
        .ok_or_else(|| not_on(id))?;
    let src = (cfg.sources.iter())
        .find(|s| s.id == record.source_id)
        .ok_or_else(|| not_on(id))?;
    let plugin_root = match src.kind {
        LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
            PathBuf::from(&src.location)
        }
        LibrarySourceKind::GitHub => paths
            .library_source_dir(&src.id)
            .ok_or_else(|| not_on(id))?,
        LibrarySourceKind::LocalMcp => return Err(not_on(id)),
    };
    Ok(Effective {
        root: ws.root_path,
        data_dir,
        plugin_root,
        manifest: entry.manifest.clone(),
        settings: on.settings,
    })
}

/// Pure. The segments of a relative path, or `None` for an empty, absolute, NUL, backslash,
/// drive, `.` or `..` path.
fn safe_segments(rel: &str) -> Option<Vec<&str>> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains(['\0', '\\', ':']) {
        return None;
    }
    let segments: Vec<&str> = rel.split('/').collect();
    let ok = |s: &&str| !s.is_empty() && *s != "." && *s != "..";
    segments.iter().all(ok).then_some(segments)
}

/// Pure. `*` and `?` match inside one segment.
fn segment_match(p: &[u8], s: &[u8]) -> bool {
    match (p.split_first(), s.split_first()) {
        (Some((b'*', rest)), _) => {
            segment_match(rest, s) || s.split_first().is_some_and(|(_, t)| segment_match(p, t))
        }
        (Some((b'?', rest)), Some((_, t))) => segment_match(rest, t),
        (Some((c, rest)), Some((d, t))) => c == d && segment_match(rest, t),
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    }
}

/// Pure. A path's segments against a glob's; `**` matches any number of segments.
fn glob_match(pattern: &[&str], path: &[&str]) -> bool {
    match (pattern.split_first(), path.split_first()) {
        (Some((&"**", rest)), _) => {
            glob_match(rest, path)
                || path
                    .split_first()
                    .is_some_and(|(_, t)| glob_match(pattern, t))
        }
        (Some((p, rest)), Some((s, t))) => {
            segment_match(p.as_bytes(), s.as_bytes()) && glob_match(rest, t)
        }
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    }
}

fn matches_glob(glob: &str, segments: &[&str]) -> bool {
    glob_match(&glob.split('/').collect::<Vec<_>>(), segments)
}

/// Every component from the workspace root down to `path` exists and none is a symlink.
fn no_symlink_below(root: &Path, path: &Path) -> std::io::Result<()> {
    let rel = path.strip_prefix(root).map_err(std::io::Error::other)?;
    let mut at = root.to_path_buf();
    for part in rel.components() {
        at.push(part);
        if std::fs::symlink_metadata(&at)?.file_type().is_symlink() {
            return Err(std::io::Error::other("symlink refused"));
        }
    }
    Ok(())
}

/// Opens a regular file without following a symlink, read-only or append-only (created 0600).
fn open_no_follow(path: &Path, append: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    if append {
        options.append(true).create(true);
    } else {
        options.read(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let bits = (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits();
        options
            .custom_flags(i32::try_from(bits).map_err(std::io::Error::other)?)
            .mode(0o600);
    }
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::other("symlink refused"));
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

enum ReadErr {
    Missing,
    TooLarge,
    NotJson,
}

/// Reads `data_dir/<segments>` as JSON: inside the folder, through no symlink, at most 2 MiB.
fn read_json(root: &Path, data_dir: &Path, segments: &[&str]) -> Result<Value, ReadErr> {
    let path = segments
        .iter()
        .fold(data_dir.to_path_buf(), |p, s| p.join(s));
    no_symlink_below(root, &path).map_err(|_| ReadErr::Missing)?;
    let inside = std::fs::canonicalize(&path)
        .and_then(|p| Ok(p.starts_with(std::fs::canonicalize(data_dir)?)))
        .unwrap_or(false);
    if !inside {
        return Err(ReadErr::Missing);
    }
    let file = open_no_follow(&path, false).map_err(|_| ReadErr::Missing)?;
    let mut bytes = Vec::new();
    (file.take(MAX_JSON_BYTES + 1).read_to_end(&mut bytes)).map_err(|_| ReadErr::Missing)?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err(ReadErr::TooLarge);
    }
    serde_json::from_slice(&bytes).map_err(|_| ReadErr::NotJson)
}

#[derive(Deserialize)]
struct ProjectQuery {
    project_id: ProjectId,
}

/// `GET /api/plugins/{id}/data/{*path}`: one declared JSON file of the data folder.
async fn get_data(
    State(st): State<AppState>,
    AxumPath((id, rel)): AxumPath<(String, String)>,
    Query(q): Query<ProjectQuery>,
) -> Res<Json<Value>> {
    let e = effective(&st, &id, &q.project_id).await?;
    let Some(segments) = safe_segments(&rel).map(|s| s.join("/")) else {
        return Err(DaemonError::Unprocessable(format!("Bad data path '{rel}'")).into());
    };
    let globs = e
        .manifest
        .contributes
        .map(|c| c.data_globs)
        .unwrap_or_default();
    let parts: Vec<&str> = segments.split('/').collect();
    if !globs.iter().any(|g| matches_glob(g, &parts)) {
        return Err(DaemonError::NotFound(format!("No declared data file '{rel}'")).into());
    }
    let parts: Vec<String> = parts.into_iter().map(str::to_owned).collect();
    let read = tokio::task::spawn_blocking(move || {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        read_json(&e.root, &e.data_dir, &parts)
    });
    match read.await.map_err(internal)? {
        Ok(value) => Ok(Json(value)),
        Err(ReadErr::Missing) => Err(DaemonError::NotFound(format!("No data file '{rel}'")).into()),
        Err(ReadErr::TooLarge) => Err(Spec002ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The data file is over 2 MiB.",
            vec![],
        )),
        Err(ReadErr::NotJson) => {
            Err(DaemonError::Unprocessable(format!("'{rel}' is not JSON")).into())
        }
    }
}

#[derive(Deserialize)]
struct TraceQuery {
    project_id: ProjectId,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    node_id: Option<String>,
}

#[derive(Serialize)]
struct TraceFile {
    path: String,
    content: Value,
}

/// Pure. A trace belongs to `value` when its JSON says so under `key` or a path segment (without
/// `.json`) names it.
fn trace_is_for(t: &TraceFile, key: &str, value: Option<&str>) -> bool {
    value.is_none_or(|v| {
        t.content.get(key).and_then(Value::as_str) == Some(v)
            || t.path
                .split('/')
                .any(|s| s.strip_suffix(".json").unwrap_or(s) == v)
    })
}

/// The data folder's files matching `glob`, walked without following a symlink.
fn walk_traces(root: &Path, data_dir: &Path, glob: &str) -> Vec<TraceFile> {
    if no_symlink_below(root, data_dir).is_err() {
        return Vec::new();
    }
    let (mut stack, mut found, mut seen) = (vec![(String::new(), 0)], Vec::new(), 0usize);
    while let Some((rel, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(data_dir.join(&rel)) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            let (Ok(kind), Some(name)) = (
                entry.file_type(),
                entry.file_name().to_str().map(str::to_owned),
            ) else {
                continue;
            };
            let path = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if seen > MAX_WALK_ENTRIES || found.len() >= MAX_TRACE_FILES {
                return found;
            }
            if kind.is_dir() && depth < MAX_WALK_DEPTH {
                stack.push((path, depth + 1));
            } else if kind.is_file() {
                let parts: Vec<&str> = path.split('/').collect();
                if matches_glob(glob, &parts)
                    && let Ok(content) = read_json(root, data_dir, &parts)
                {
                    found.push(TraceFile { path, content });
                }
            }
        }
    }
    found
}

/// `GET /api/plugins/{id}/traces`: the files matching the inspector trace glob, by run and node.
async fn get_traces(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<TraceQuery>,
) -> Res<Json<Vec<TraceFile>>> {
    let e = effective(&st, &id, &q.project_id).await?;
    let Some(glob) = e.manifest.inspector_trace.map(|t| t.relative_glob) else {
        return Err(DaemonError::NotFound(format!("Plugin '{id}' declares no trace")).into());
    };
    let (root, dir) = (e.root, e.data_dir);
    let walk = tokio::task::spawn_blocking(move || walk_traces(&root, &dir, &glob));
    let mut found = walk.await.map_err(internal)?;
    found.retain(|t| {
        trace_is_for(t, "run_id", q.run_id.as_deref())
            && trace_is_for(t, "node_id", q.node_id.as_deref())
    });
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Json(found))
}

#[derive(Deserialize)]
struct ActionRequest {
    project_id: ProjectId,
    #[serde(default)]
    arguments: BTreeMap<String, Value>,
}

/// Replaces every key-shaped string (or `key=value` pair a scan flags) with `[redacted]`.
fn redact(v: &mut Value) {
    match v {
        Value::String(s) if !collect_secret_pattern_hits(s).is_empty() => {
            *s = "[redacted]".to_owned();
        }
        Value::Array(items) => items.iter_mut().for_each(redact),
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                let pair = item.as_str().map(|s| format!("{key}={s}"));
                if pair.is_some_and(|p| !collect_secret_pattern_hits(&p).is_empty()) {
                    *item = Value::String("[redacted]".to_owned());
                } else {
                    redact(item);
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Appends one redacted line to the action log; the data folder must hold no symlink.
fn append_log(root: &Path, data_dir: &Path, entry: &PluginActionLogEntry) -> std::io::Result<()> {
    let mut value = serde_json::to_value(entry)?;
    redact(&mut value);
    no_symlink_below(root, data_dir)?;
    let mut file = open_no_follow(&data_dir.join(ACTION_LOG), true)?;
    file.write_all(format!("{value}\n").as_bytes())
}

/// `POST /api/plugins/{id}/actions/{action}`: runs a declared action once, bounded, and logs it
/// before answering. The call and its log run on their own task, so a dropped request still
/// finishes and records it.
async fn post_action(
    State(st): State<AppState>,
    AxumPath((id, action_id)): AxumPath<(String, String)>,
    Json(req): Json<ActionRequest>,
) -> Res<Json<PluginToolResult>> {
    let e = effective(&st, &id, &req.project_id).await?;
    let actions = (e.manifest.contributes.as_ref()).map_or(&[][..], |c| c.actions.as_slice());
    let (Some(action), Some(server)) = (
        actions.iter().find(|a| a.id == action_id).cloned(),
        e.manifest.mcp_server.clone(),
    ) else {
        return Err(DaemonError::NotFound(format!("No action '{action_id}'")).into());
    };
    let bad = invalid_plugin_settings(
        &action.arguments,
        PluginSettingScope::Project,
        &req.arguments,
    );
    if !bad.is_empty() {
        let fields = bad.into_iter().map(|key| FieldValidationError {
            message: format!("'{key}' is not an argument of this action, or not a valid value."),
            field: format!("arguments.{key}"),
            code: "invalid_argument".to_owned(),
        });
        return Err(DaemonError::FieldValidation(fields.collect()).into());
    }
    let mut arguments = req.arguments;
    for f in &action.arguments {
        if let Some(default) = &f.default_value {
            arguments
                .entry(f.key.clone())
                .or_insert_with(|| default.clone());
        }
    }
    // A write: take the project's folder lock, then make the data folder the log lives in.
    let _store = open_project_store_for_write(&st, &e.root).await?;
    tokio::fs::create_dir_all(&e.data_dir)
        .await
        .map_err(DaemonError::from)?;
    let spec = PluginServerSpec {
        plugin_id: PluginId::new(id.as_str()),
        server,
        plugin_root: e.plugin_root,
        workspace_root: e.root.clone(),
        settings_json: serde_json::to_string(&e.settings).map_err(DaemonError::from)?,
        run_id: None,
        env_names: e.manifest.env_names,
    };
    let (root, data_dir) = (e.root, e.data_dir);
    let task = tokio::spawn(async move {
        let at_utc_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        let limits =
            PluginCallLimits::from_seconds(action.timeout_seconds, CancellationToken::new());
        let args = Value::Object(arguments.into_iter().collect());
        let result = run_plugin_tool(
            &spec,
            &action.tool,
            args.clone(),
            PluginCallReason::Action,
            &limits,
        )
        .await;
        let entry = PluginActionLogEntry {
            action_id: action.id,
            arguments: args,
            at_utc_ms,
            result,
        };
        let written = tokio::task::spawn_blocking(move || {
            append_log(&root, &data_dir, &entry).map(|()| entry.result)
        });
        written.await.map_err(std::io::Error::other)?
    });
    let result = task.await.map_err(internal)?.map_err(DaemonError::from)?;
    Ok(Json(result))
}

/// Sub-router for the plugin host routes.
pub fn plugin_host_router() -> Router<AppState> {
    Router::new()
        .route("/plugins/{id}/actions/{action}", post(post_action))
        .route("/plugins/{id}/data/{*path}", get(get_data))
        .route("/plugins/{id}/traces", get(get_traces))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_and_paths() {
        let seg = |s: &'static str| s.split('/').collect::<Vec<_>>();
        for (glob, path, ok) in [
            ("*.json", "a.json", true),
            ("*.json", "d/a.json", false),
            ("views/*.json", "views/x.json", true),
            ("**/*.json", "a/b/c.json", true),
            ("**/*.json", "c.json", true),
            ("p?.json", "pa.json", true),
            ("*.json", "a.txt", false),
        ] {
            assert_eq!(matches_glob(glob, &seg(path)), ok, "{glob} {path}");
        }
        for bad in ["", "/etc/x", "a/../b", "./a", "a//b", "a\\b", "c:x", "a\0b"] {
            assert_eq!(safe_segments(bad), None, "{bad:?}");
        }
        assert_eq!(safe_segments("a/b.json"), Some(vec!["a", "b.json"]));
    }
}

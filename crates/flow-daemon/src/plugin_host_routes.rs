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
//! `/api/plugins/scopes` (PLUGAPI-01) reads back a project's and an agent's plugin layers and
//! the effective result outside a run, through the same wrapper over the resolver.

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
use flow_engine::plugin_host_rules::HostTicketCall;
use flow_engine::{
    InstalledPluginInput, PluginLayerInputs, PluginOverrides, collect_secret_pattern_hits,
    invalid_plugin_settings, library_inject::PLUGIN_ACTION_INVOCATION_KIND,
    resolve_effective_plugins,
};
use flow_harnesses::{PluginCallLimits, PluginServerSpec, run_plugin_tool};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    error::{DaemonError, Spec002ApiError},
    library_db::LibraryConfigStore,
    overrides_db::ALL_AGENTS_SCOPE_KEY,
    plugin_context::{PluginCaller, plugin_root_of, server_env},
    plugins_routes::listed_in,
    projects_routes::open_project_store_for_write,
    routes::AppState,
    run_manager::project_agent_plugins,
    workspace_stores::WorkspaceLookup,
};

/// The largest data or trace file the host reads.
const MAX_JSON_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TRACE_FILES: usize = 50;
const MAX_TRACE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_WALK_ENTRIES: usize = 10_000;
const MAX_WALK_DEPTH: usize = 16;
/// The host-written action log, in the plugin's data folder.
const ACTION_LOG: &str = "actions.log.jsonl";
const REDACTED: &str = "[redacted]";

type Res<T> = Result<T, Spec002ApiError>;

/// A plugin effective in one project: what the routes need of it.
pub(crate) struct Effective {
    root: PathBuf,
    /// The data folder's segments below the workspace root (from `WorkspacePaths`).
    data_rel: Vec<String>,
    plugin_root: PathBuf,
    manifest: PrometheonPluginManifest,
    /// The resolver's result, with the settings the plugin is effective with.
    plugin: EffectivePlugin,
}

fn refused(
    status: StatusCode,
    detail: impl Into<String>,
    refusal: PluginRefusal,
) -> Spec002ApiError {
    let mut err = Spec002ApiError::new(status, detail, vec![]);
    err.0.plugin_refusal = Some(Box::new(refusal));
    err
}

fn not_on(id: &str) -> Spec002ApiError {
    let detail = format!("Plugin '{id}' is not on for this project");
    refused(
        StatusCode::NOT_FOUND,
        detail,
        PluginRefusal::PluginNotEnabled,
    )
}

fn path_refused(status: StatusCode, rel: &str) -> Spec002ApiError {
    let detail = format!("No declared data file '{rel}'");
    refused(status, detail, PluginRefusal::DataPathRefused)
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
    effective_at(&st.data_dir, ws.root_path, id).await
}

/// Where a plugin's effectiveness is asked outside a run.
pub(crate) enum PluginScope<'a> {
    /// The app: the plugin as listed against the known projects (a Git copy there must still be
    /// the approved one), with the app layer only.
    App { known: &'a [PathBuf] },
    /// One project: the plugin as that project's list shows it (a missing Git copy is not
    /// fetched yet), with the app layer, the project's settings file and the project's change to
    /// every agent (`__all__`), the layers that apply to everything in the project. Agent, flow
    /// node and session layers belong to a run and are not read here.
    Project(&'a Path),
}

/// A plugin [`effective_for`] found on, as it is now.
pub(crate) struct OnHere {
    pub cfg: LibrarySourcesConfigFile,
    pub entry: PluginListEntry,
    pub plugin: EffectivePlugin,
}

/// The one effectiveness wrapper over `resolve_effective_plugins` outside a run (the plugin
/// routes, the host modules' gate and session hook): the plugin as listed for `scope` (Off or On
/// only, which also keeps a plugin whose manifest names another id, or a host module another
/// plugin took, out), then the resolver with the scope's layers. `None` unless it is on.
pub(crate) async fn effective_for(
    app_data_dir: &std::path::Path,
    scope: PluginScope<'_>,
    id: &str,
) -> Option<OnHere> {
    let (roots, missing_is_drift, project) = match scope {
        PluginScope::App { known } => (known.to_vec(), false, None),
        PluginScope::Project(root) => (vec![root.to_path_buf()], true, Some(root)),
    };
    // An unreadable settings file means no plugin, as in a run (fail closed).
    let ps = match project {
        None => ProjectSettingsFile::default(),
        Some(root) => read_settings(root).await?,
    };
    let cfg = LibraryConfigStore::new(app_data_dir).load().ok()?;
    let (c, i) = (cfg.clone(), id.to_owned());
    let listed = tokio::task::spawn_blocking(move || listed_in(&c, &roots, missing_is_drift, &i));
    let entry = listed.await.ok()??;
    // The files must still name this plugin (the manifest-id check), whatever the scope.
    if entry.manifest.plugin_id != id {
        return None;
    }
    let plugin = resolve_outside_run(&cfg, &entry, &ps, None).filter(|p| p.enabled)?;
    Some(OnHere { cfg, entry, plugin })
}

/// The project's settings file; `None` when it cannot be read or parsed (a missing file is the
/// default settings).
async fn read_settings(root: &Path) -> Option<ProjectSettingsFile> {
    let file = WorkspacePaths::of(root).settings_file;
    match tokio::fs::read_to_string(&file).await {
        Ok(raw) => serde_json::from_str(&raw).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(ProjectSettingsFile::default()),
        Err(_) => None,
    }
}

/// An agent's own layers outside a run: its id (for the project's change to it) and its profile's
/// `ui_meta.plugins`.
#[derive(Clone, Copy)]
struct AgentLayers<'a> {
    id: &'a AgentId,
    file: Option<&'a PluginOverrides>,
}

/// The resolver over one listed plugin with the layers outside a run: the app layer, the
/// project's settings and the project's change to every agent and, with `agent`, that agent's
/// own layers, applied as a run applies them (its profile can turn the plugin off but not on).
/// `None` when the plugin has no installed record. Whether it is on is the caller's to read.
fn resolve_outside_run(
    cfg: &LibrarySourcesConfigFile,
    entry: &PluginListEntry,
    ps: &ProjectSettingsFile,
    agent: Option<AgentLayers<'_>>,
) -> Option<EffectivePlugin> {
    let record = entry.record.as_ref()?;
    let input = InstalledPluginInput {
        record,
        manifest: &entry.manifest,
        compatibility: &entry.compatibility,
        review_hash: &entry.review_hash,
        pin_matches: matches!(entry.state, PluginState::Off | PluginState::On),
    };
    let all = AgentId::new(ALL_AGENTS_SCOPE_KEY);
    let user = project_agent_plugins(agent.map_or(&all, |a| a.id), ps);
    let agent_file = agent.and_then(|a| a.file);
    let layers = PluginLayerInputs {
        app_settings: &cfg.plugin_settings,
        project: ps,
        agent_file,
        agent: user.as_ref(),
        flow_node: None,
        session: None,
    };
    let approved = !flow_engine::plugin_enablement::has_non_switch_plugin_changes(agent_file);
    let resolved = resolve_effective_plugins(&[input], &layers, PluginRunKind::Work, approved);
    resolved.into_iter().next()
}

/// [`effective`] for a workspace folder, with the app's data folder.
pub(crate) async fn effective_at(
    app_data_dir: &std::path::Path,
    root_path: PathBuf,
    id: &str,
) -> Res<Effective> {
    let paths = WorkspacePaths::of(&root_path);
    let data_dir = paths.plugin_data_dir(id).ok_or_else(|| not_on(id))?;
    let data_rel = (data_dir
        .strip_prefix(&root_path)
        .map_err(internal)?
        .components())
    .map(|c| c.as_os_str().to_string_lossy().into_owned())
    .collect();
    let on = effective_for(app_data_dir, PluginScope::Project(&root_path), id).await;
    let on = on.ok_or_else(|| not_on(id))?;
    let record = on.entry.record.as_ref().ok_or_else(|| not_on(id))?;
    let plugin_root = plugin_root_of(&on.cfg, record, &paths).map_err(|_| not_on(id))?;
    Ok(Effective {
        root: root_path,
        data_rel,
        plugin_root,
        manifest: on.entry.manifest.clone(),
        plugin: on.plugin,
    })
}

/// Pure. The segments of a relative path, or `None` for an empty, absolute, NUL, backslash,
/// drive, `.` or `..` path.
pub(crate) fn safe_segments(rel: &str) -> Option<Vec<&str>> {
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

/// What a folder entry is, read without following it.
#[derive(PartialEq)]
enum Kind {
    Dir,
    File,
    Other,
}

/// Unix: every folder is opened from a handle on the workspace root, one segment at a time, with
/// `O_NOFOLLOW|O_DIRECTORY`, and files last with `O_NOFOLLOW|O_NONBLOCK` then `fstat`, so no
/// symlink is followed and nothing is swapped between a check and an open.
#[cfg(unix)]
mod fsx {
    use std::{fs::File, io, path::Path};

    use rustix::{
        fd::OwnedFd,
        fs::{
            AtFlags, Dir as RawDir, FileType, Mode, OFlags, fchmod, fstat, mkdirat, openat, statat,
        },
        io::Errno,
    };

    use super::{ACTION_LOG, Kind};

    pub type Dir = OwnedFd;
    const DIR: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    const FILE: OFlags = OFlags::NOFOLLOW
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);

    pub fn child_dir(dir: &Dir, name: &str) -> io::Result<Dir> {
        Ok(openat(dir, name, DIR, Mode::empty())?)
    }

    /// The folder `segments` below `root`; `create` makes each missing one (never through a link).
    pub fn open_dir(root: &Path, segments: &[&str], create: bool) -> io::Result<Dir> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let mut dir = rustix::fs::open(root, flags, Mode::empty())?;
        for name in segments {
            dir = match openat(&dir, *name, DIR, Mode::empty()) {
                Err(e) if create && e == Errno::NOENT => {
                    match mkdirat(&dir, *name, Mode::from_raw_mode(0o755)) {
                        Err(e) if e != Errno::EXIST => return Err(e.into()),
                        Ok(()) | Err(_) => child_dir(&dir, name)?,
                    }
                }
                opened => opened?,
            };
        }
        Ok(dir)
    }

    fn regular(fd: OwnedFd) -> io::Result<(File, rustix::fs::Stat)> {
        let st = fstat(&fd)?;
        if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
            return Err(io::Error::other("not a regular file"));
        }
        Ok((File::from(fd), st))
    }

    pub fn open_file(dir: &Dir, name: &str) -> io::Result<File> {
        Ok(regular(openat(dir, name, FILE | OFlags::RDONLY, Mode::empty())?)?.0)
    }

    pub fn list_dir(dir: &Dir) -> io::Result<Vec<(String, Kind)>> {
        let mut out = Vec::new();
        for entry in RawDir::read_from(dir)? {
            let entry = entry?;
            let Some(name) = entry
                .file_name()
                .to_str()
                .ok()
                .filter(|n| *n != "." && *n != "..")
            else {
                continue;
            };
            let mut kind = entry.file_type();
            if kind == FileType::Unknown {
                let st = statat(dir, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW)?;
                kind = FileType::from_raw_mode(st.st_mode);
            }
            let kind = if kind == FileType::Directory {
                Kind::Dir
            } else if kind == FileType::RegularFile {
                Kind::File
            } else {
                Kind::Other
            };
            out.push((name.to_owned(), kind));
        }
        Ok(out)
    }

    /// The action log, append-only: a regular file with one link, owned by this user, mode 0600.
    pub fn open_log(dir: &Dir) -> io::Result<File> {
        let flags = FILE | OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE;
        let fd = openat(dir, ACTION_LOG, flags, Mode::from_raw_mode(0o600))?;
        let (file, st) = regular(fd)?;
        if st.st_nlink != 1 || st.st_uid != rustix::process::getuid().as_raw() {
            return Err(io::Error::other("it has another link or another owner"));
        }
        fchmod(&file, Mode::from_raw_mode(0o600))?;
        Ok(file)
    }
}

/// Non-Unix: no `openat`, so the earlier checks stay: each component is refused when it is a
/// symlink, checked right before it is opened (a check-then-open race remains here).
#[cfg(not(unix))]
mod fsx {
    use std::{
        fs::{File, OpenOptions},
        io,
        path::{Path, PathBuf},
    };

    use super::{ACTION_LOG, Kind};

    pub type Dir = PathBuf;

    fn real(path: &Path, want_dir: bool) -> io::Result<()> {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || meta.is_dir() != want_dir {
            return Err(io::Error::other("symlink or wrong kind refused"));
        }
        Ok(())
    }

    pub fn child_dir(dir: &Dir, name: &str) -> io::Result<Dir> {
        let path = dir.join(name);
        real(&path, true)?;
        Ok(path)
    }

    pub fn open_dir(root: &Path, segments: &[&str], create: bool) -> io::Result<Dir> {
        let mut path = root.to_path_buf();
        for name in segments {
            path.push(name);
            if create && std::fs::symlink_metadata(&path).is_err() {
                std::fs::create_dir(&path)?;
            }
            real(&path, true)?;
        }
        Ok(path)
    }

    pub fn open_file(dir: &Dir, name: &str) -> io::Result<File> {
        let path = dir.join(name);
        real(&path, false)?;
        File::open(path)
    }

    pub fn list_dir(dir: &Dir) -> io::Result<Vec<(String, Kind)>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let (kind, Some(name)) = (
                entry.file_type()?,
                entry.file_name().to_str().map(str::to_owned),
            ) else {
                continue;
            };
            let kind = match (kind.is_dir(), kind.is_file()) {
                (true, _) => Kind::Dir,
                (false, true) => Kind::File,
                (false, false) => Kind::Other,
            };
            out.push((name, kind));
        }
        Ok(out)
    }

    pub fn open_log(dir: &Dir) -> io::Result<File> {
        let path = dir.join(ACTION_LOG);
        if std::fs::symlink_metadata(&path).is_ok() {
            real(&path, false)?;
        }
        OpenOptions::new().append(true).create(true).open(path)
    }
}

pub(crate) enum ReadErr {
    Missing,
    TooLarge,
}

/// The bytes of `data_rel/<segments>` below `root`, at most 2 MiB, through no symlink.
pub(crate) fn read_capped(
    root: &std::path::Path,
    data_rel: &[String],
    segments: &[&str],
) -> Result<Vec<u8>, ReadErr> {
    let (name, dirs) = segments.split_last().ok_or(ReadErr::Missing)?;
    let path: Vec<&str> = data_rel
        .iter()
        .map(String::as_str)
        .chain(dirs.iter().copied())
        .collect();
    let dir = fsx::open_dir(root, &path, false).map_err(|_| ReadErr::Missing)?;
    let file = fsx::open_file(&dir, name).map_err(|_| ReadErr::Missing)?;
    if file.metadata().map_err(|_| ReadErr::Missing)?.len() > MAX_JSON_BYTES {
        return Err(ReadErr::TooLarge);
    }
    let mut bytes = Vec::new();
    (file.take(MAX_JSON_BYTES + 1).read_to_end(&mut bytes)).map_err(|_| ReadErr::Missing)?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err(ReadErr::TooLarge);
    }
    Ok(bytes)
}

/// `GET /api/plugins/{id}/data/{*path}`: one declared JSON file of the data folder.
async fn get_data(
    State(st): State<AppState>,
    AxumPath((id, rel)): AxumPath<(String, String)>,
    Query(q): Query<PluginProjectQuery>,
) -> Res<Json<Value>> {
    let e = effective(&st, &id, &q.project_id).await?;
    let Some(segments) = safe_segments(&rel) else {
        return Err(path_refused(StatusCode::UNPROCESSABLE_ENTITY, &rel));
    };
    let globs = (e.manifest.contributes.as_ref()).map_or(&[][..], |c| c.data_globs.as_slice());
    if !globs.iter().any(|g| matches_glob(g, &segments)) {
        return Err(path_refused(StatusCode::NOT_FOUND, &rel));
    }
    let parts: Vec<String> = segments.into_iter().map(str::to_owned).collect();
    let read = tokio::task::spawn_blocking(move || {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        read_capped(&e.root, &e.data_rel, &parts)
    });
    match read.await.map_err(internal)? {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Json).map_err(|_| {
            refused(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("'{rel}' is not JSON"),
                PluginRefusal::DataPathRefused,
            )
        }),
        Err(ReadErr::Missing) => Err(path_refused(StatusCode::NOT_FOUND, &rel)),
        Err(ReadErr::TooLarge) => Err(refused(
            StatusCode::PAYLOAD_TOO_LARGE,
            "The data file is over 2 MiB.",
            PluginRefusal::DataFileTooLarge,
        )),
    }
}

/// The data folder's files matching `glob`, by path; at most 50 files and 8 MiB read, files over
/// 2 MiB skipped. `truncated` when a cap stopped the walk or the read, or a file was skipped.
fn walk_traces(e: &Effective, glob: &str, q: &PluginTraceQuery) -> PluginTraceList {
    let mut list = PluginTraceList {
        traces: Vec::new(),
        truncated: false,
    };
    let rel: Vec<&str> = e.data_rel.iter().map(String::as_str).collect();
    let Ok(base) = fsx::open_dir(&e.root, &rel, false) else {
        return list;
    };
    let (mut stack, mut candidates, mut seen) = (vec![(String::new(), base, 0)], Vec::new(), 0);
    'walk: while let Some((prefix, dir, depth)) = stack.pop() {
        for (name, kind) in fsx::list_dir(&dir).unwrap_or_default() {
            seen += 1;
            if seen > MAX_WALK_ENTRIES {
                list.truncated = true;
                break 'walk;
            }
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if kind == Kind::Dir && depth >= MAX_WALK_DEPTH {
                list.truncated = true;
            } else if kind == Kind::Dir {
                if let Ok(child) = fsx::child_dir(&dir, &name) {
                    stack.push((path, child, depth + 1));
                }
            } else if kind == Kind::File && matches_glob(glob, &path.split('/').collect::<Vec<_>>())
            {
                candidates.push(path);
            }
        }
    }
    candidates.sort();
    let mut total = 0u64;
    let wants = |content: &Value, key: &str, want: Option<&str>| {
        want.is_none_or(|w| content.get(key).and_then(Value::as_str) == Some(w))
    };
    for path in candidates {
        if list.traces.len() >= MAX_TRACE_FILES {
            list.truncated = true;
            break;
        }
        let bytes = match read_capped(&e.root, &e.data_rel, &path.split('/').collect::<Vec<_>>()) {
            Ok(bytes) => bytes,
            Err(ReadErr::TooLarge) => {
                list.truncated = true;
                continue;
            }
            Err(ReadErr::Missing) => continue,
        };
        total += bytes.len() as u64;
        if total > MAX_TRACE_BYTES {
            list.truncated = true;
            break;
        }
        let Ok(content) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if wants(&content, "run_id", q.run_id.as_ref().map(RunId::as_str))
            && wants(
                &content,
                "node_id",
                q.node_id.as_ref().map(|n| n.0.as_str()),
            )
        {
            list.traces.push(PluginTraceFile { path, content });
        }
    }
    list
}

/// `GET /api/plugins/{id}/traces`: the files matching the inspector trace glob, by run and node.
async fn get_traces(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<PluginTraceQuery>,
) -> Res<Json<PluginTraceList>> {
    let e = effective(&st, &id, &q.project_id).await?;
    let Some(glob) = e
        .manifest
        .inspector_trace
        .as_ref()
        .map(|t| t.relative_glob.clone())
    else {
        return Err(refused(
            StatusCode::NOT_FOUND,
            format!("Plugin '{id}' declares no trace"),
            PluginRefusal::DataPathRefused,
        ));
    };
    let walk = tokio::task::spawn_blocking(move || walk_traces(&e, &glob, &q));
    Ok(Json(walk.await.map_err(internal)?))
}

fn is_secret(text: &str) -> bool {
    !collect_secret_pattern_hits(text).is_empty()
}

/// A key the secret scan flags once a value is assigned to it (`GITHUB_TOKEN`, `*_KEY`, ...).
fn is_key_variable(key: &str) -> bool {
    const PROBE: &str = "Zq9xV2mK7pL4wR8tY6uB";
    [key.to_owned(), key.to_ascii_uppercase()]
        .iter()
        .any(|k| is_secret(&format!("{k}={PROBE}")))
}

/// Redacts every key-shaped string and key, the whole value under a key-variable name, and a
/// `key=value` pair the scan flags.
fn redact(v: &mut Value) {
    match v {
        Value::String(s) => {
            if is_secret(s) {
                *s = REDACTED.to_owned();
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact),
        Value::Object(map) => {
            for (key, mut item) in std::mem::take(map) {
                let key = if is_secret(&key) {
                    REDACTED.to_owned()
                } else {
                    key
                };
                let pair = item
                    .as_str()
                    .is_some_and(|s| is_secret(&format!("{key}={s}")));
                if is_key_variable(&key) || pair {
                    item = Value::String(REDACTED.to_owned());
                } else {
                    redact(&mut item);
                }
                map.insert(key, item);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Longest failure message kept in the log; the rest is named by its size and hash.
const LOGGED_MESSAGE_BYTES: usize = 1024;

/// `text` cut to at most `max` bytes on a character boundary.
fn cut_at_char(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The log line of one call: redacted arguments, the outcome kind, and of the output only its
/// size and hash. A failure message (which can come from the plugin) is kept to its first KiB,
/// with the full size and hash.
fn log_line(
    action_id: String,
    arguments: Value,
    at_utc_ms: i64,
    result: &PluginToolResult,
) -> Res<String> {
    let mut result = result.clone();
    if let PluginToolOutcome::Ok { content, .. } = &mut result.outcome {
        let output = content.to_string();
        let hash = blake3::hash(output.as_bytes()).to_hex().to_string();
        *content = json!({ "output_bytes": output.len(), "output_blake3": hash });
    }
    if let PluginToolOutcome::Failed { message } = &mut result.outcome
        && message.len() > LOGGED_MESSAGE_BYTES
    {
        let hash = blake3::hash(message.as_bytes()).to_hex().to_string();
        let kept = cut_at_char(message, LOGGED_MESSAGE_BYTES);
        *message = format!("{kept}… [{} bytes, blake3 {hash}]", message.len());
    }
    let entry = PluginActionLogEntry {
        action_id,
        arguments,
        at_utc_ms,
        result,
    };
    let mut value = serde_json::to_value(entry).map_err(DaemonError::from)?;
    redact(&mut value);
    Ok(format!("{value}\n"))
}

/// `POST /api/plugins/{id}/actions/{action}`: runs a declared action once, bounded, and logs it
/// before answering. The log is opened and checked before the plugin starts; the call and the
/// write run on their own task, so a dropped request still finishes and records it.
async fn post_action(
    State(st): State<AppState>,
    AxumPath((id, action_id)): AxumPath<(String, String)>,
    Json(req): Json<PluginActionRequest>,
) -> Res<Json<PluginToolResult>> {
    // Held from the check to the end of its task, so no uninstall deletes its data under it.
    // A plugin being uninstalled cannot be held: 409, as for any other call it would race.
    let being_removed = || {
        let detail = "The plugin is being uninstalled.";
        refused(
            StatusCode::CONFLICT,
            detail,
            PluginRefusal::PluginUninstalling,
        )
    };
    let inflight = &st.tool_service.plugin_inflight;
    let hold = (inflight.hold(&PluginId::new(id.as_str()))).ok_or_else(being_removed)?;
    let e = effective(&st, &id, &req.project_id).await?;
    let actions = (e.manifest.contributes.as_ref()).map_or(&[][..], |c| c.actions.as_slice());
    let (Some(action), Some(server)) = (
        actions.iter().find(|a| a.id == action_id).cloned(),
        e.manifest.mcp_server.clone(),
    ) else {
        let detail = format!("No action '{action_id}'");
        return Err(refused(
            StatusCode::NOT_FOUND,
            detail,
            PluginRefusal::UnknownAction,
        ));
    };
    // An action with open arguments takes any object (a declared form's values, a row's or a
    // cell's): its size and the secret scan are checked here, the arguments it declares against
    // their fields, and the tool checks the rest.
    let open = action.open_arguments == Some(true);
    if open {
        check_open_arguments(&req.arguments)?;
    }
    // Arguments have no scope: only key, type and range are checked.
    let schema: Vec<PluginSettingField> = (action.arguments.iter().cloned())
        .map(|f| PluginSettingField { scopes: None, ..f })
        .collect();
    let declared: BTreeMap<String, Value> = (req.arguments.iter())
        .filter(|(k, _)| !open || schema.iter().any(|f| &f.key == *k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let bad = invalid_plugin_settings(&schema, PluginSettingScope::Project, &declared);
    if let Some(first) = bad.first() {
        let fields: Vec<FieldValidationError> = (bad.iter())
            .map(|key| FieldValidationError {
                message: format!(
                    "'{key}' is not an argument of this action, or not a valid value."
                ),
                field: format!("arguments.{key}"),
                code: "invalid_argument".to_owned(),
            })
            .collect();
        let mut err = Spec002ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid arguments.",
            fields,
        );
        err.0.plugin_refusal = Some(Box::new(PluginRefusal::InvalidArguments {
            field: format!("arguments.{first}"),
        }));
        return Err(err);
    }
    let mut arguments = req.arguments;
    for f in &action.arguments {
        if let Some(default) = &f.default_value {
            arguments
                .entry(f.key.clone())
                .or_insert_with(|| default.clone());
        }
    }
    // A write: take the project's folder lock, then make and check the data folder and the log.
    let _store = open_project_store_for_write(&st, &e.root).await?;
    let (root, rel) = (e.root.clone(), e.data_rel.clone());
    let log = tokio::task::spawn_blocking(move || {
        let rel: Vec<&str> = rel.iter().map(String::as_str).collect();
        fsx::open_log(&fsx::open_dir(&root, &rel, true)?)
    });
    let mut log = log.await.map_err(internal)?.map_err(|err| {
        let detail = format!(
            "The plugin's action log cannot be opened safely, so the action did not start: {err}"
        );
        Spec002ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, detail, vec![])
    })?;
    // Where the click happened reaches the server as its `PROMETHEON_*_ID` variables, each
    // checked to be of this project first.
    let scope = req.scope.unwrap_or_default();
    check_scope(&st, &req.project_id, &e.root, &scope).await?;
    let who = PluginCaller {
        run_id: scope.run_id.as_ref(),
        node_id: scope.node_id.as_ref(),
        agent_id: scope.agent_id.as_ref(),
        session: scope.session_id.as_ref().zip(scope.turn_id.as_ref()),
        kind: PluginRunKind::Work,
    };
    let roots = (e.plugin_root.as_path(), e.root.as_path(), e.root.as_path());
    let mut env = server_env(
        &e.manifest,
        &e.plugin,
        roots,
        who,
        PLUGIN_ACTION_INVOCATION_KIND,
    );
    if let (Some(session), None) = (&scope.session_id, &scope.turn_id) {
        set_env(
            &mut env,
            "PROMETHEON_SESSION_ID",
            session.as_str().to_owned(),
        );
    }
    // A plugin that asks for a host grant gets a ticket for this one call (§7.3); it ends with
    // the call.
    let ticket = (!flow_engine::requested_host_grants(&e.manifest).is_empty()).then(|| {
        let ctx = crate::plugin_host_api::HostCtx {
            plugin_id: PluginId::new(id.as_str()),
            project_id: req.project_id.clone(),
            root: e.root.clone(),
        };
        let secs = action.timeout_seconds.unwrap_or(30).saturating_add(5);
        let lifetime = std::time::Duration::from_secs(u64::from(secs));
        let (raw, guard) = st.plugin_host.mint(ctx, HostTicketCall::Action, lifetime);
        set_env(&mut env, PLUGIN_HOST_URL_VAR, host_url(&st));
        set_env(&mut env, PLUGIN_HOST_TICKET_VAR, raw);
        guard
    });
    let spec = PluginServerSpec {
        plugin_id: PluginId::new(id.as_str()),
        server,
        plugin_root: e.plugin_root,
        env,
    };
    let task = tokio::spawn(async move {
        let _hold = hold;
        let _ticket = ticket;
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
        let line = log_line(action.id, args, at_utc_ms, &result)?;
        let written = tokio::task::spawn_blocking(move || log.write_all(line.as_bytes()));
        written
            .await
            .map_err(internal)?
            .map_err(DaemonError::from)?;
        Ok::<_, Spec002ApiError>(result)
    });
    Ok(Json(task.await.map_err(internal)??))
}

/// The most an open action's arguments may weigh, as JSON.
const OPEN_ARGUMENTS_MAX_BYTES: usize = 256 * 1024;

/// 422 `invalid_arguments` naming `field`, with one sentence.
fn invalid_argument(field: String, code: &str, message: String) -> Spec002ApiError {
    let fields = vec![FieldValidationError {
        field: field.clone(),
        code: code.to_owned(),
        message: message.clone(),
    }];
    let mut err = Spec002ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message, fields);
    err.0.plugin_refusal = Some(Box::new(PluginRefusal::InvalidArguments { field }));
    err
}

/// An open action's arguments: 256 KiB at most as JSON, and nothing that looks like a credential
/// (the field is named, never the value).
fn check_open_arguments(arguments: &BTreeMap<String, Value>) -> Res<()> {
    let size = serde_json::to_vec(arguments).map_or(usize::MAX, |b| b.len());
    if size > OPEN_ARGUMENTS_MAX_BYTES {
        let msg = "The arguments are larger than 256 KiB.".to_owned();
        return Err(invalid_argument("arguments".to_owned(), "too_large", msg));
    }
    let value = Value::Object(arguments.clone().into_iter().collect());
    if let Some((field, pattern)) = crate::plugin_host_api::first_secret("arguments", &value) {
        let msg =
            format!("'{field}' looks like a credential ({pattern}); none is sent to a plugin.");
        return Err(invalid_argument(field, "forbidden_secret", msg));
    }
    Ok(())
}

/// Where a click happened, held to this project: a run and its node, a session and its turn, an
/// agent the project sees. A node needs its run, a turn its session.
async fn check_scope(
    st: &AppState,
    project: &ProjectId,
    root: &Path,
    scope: &PluginActionScope,
) -> Res<()> {
    let bad = |key: &str, why: &str| {
        invalid_argument(format!("scope.{key}"), "invalid_scope", why.to_owned())
    };
    let store = match st.workspaces.lookup(root).await? {
        WorkspaceLookup::Open(store) => Some(store),
        WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Outdated(_)
        | WorkspaceLookup::Unavailable(_) => None,
    };
    let pool = store.as_ref().map(|s| s.db().pool().clone());
    if let Some(run) = &scope.run_id {
        let found = match &pool {
            Some(pool) => sqlx::query("SELECT 1 FROM runs WHERE id = ?1")
                .bind(run.as_str())
                .fetch_optional(pool)
                .await
                .map_err(DaemonError::from)?
                .is_some(),
            None => false,
        };
        if !found {
            return Err(bad("run_id", "No run of this project has this id."));
        }
    }
    if let Some(node) = &scope.node_id {
        let Some(run) = &scope.run_id else {
            return Err(bad("node_id", "A node is named with its run."));
        };
        let found = match &pool {
            Some(pool) => sqlx::query("SELECT 1 FROM node_runs WHERE run_id = ?1 AND node_id = ?2")
                .bind(run.as_str())
                .bind(node.as_str())
                .fetch_optional(pool)
                .await
                .map_err(DaemonError::from)?
                .is_some(),
            None => false,
        };
        if !found {
            return Err(bad("node_id", "The run has no node with this id."));
        }
    }
    if let Some(sid) = &scope.session_id {
        let session = match &store {
            Some(store) => store.db().get_session(sid, None).await.map_err(internal)?,
            None => None,
        };
        let Some(session) = session else {
            return Err(bad("session_id", "No session of this project has this id."));
        };
        if let Some(turn) = &scope.turn_id
            && !session.turns.iter().any(|t| &t.id == turn)
        {
            return Err(bad("turn_id", "The session has no turn with this id."));
        }
    } else if scope.turn_id.is_some() {
        return Err(bad("turn_id", "A turn is named with its session."));
    }
    if let Some(agent) = &scope.agent_id
        && scope_agent(st, project, root, agent).await.is_err()
    {
        return Err(bad("agent_id", "No agent of this project has this id."));
    }
    Ok(())
}

/// Sets one host variable of a plugin's environment (and takes it off the names left unset).
fn set_env(env: &mut PluginServerEnv, key: &str, value: String) {
    env.unset.retain(|k| k != key);
    env.set.insert(key.to_owned(), value);
}

/// The loopback URL of `POST /api/plugin-host` on this daemon.
pub(crate) fn host_url(st: &AppState) -> String {
    let addr = st.listen_addr;
    let ip = if addr.ip().is_unspecified() {
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    } else {
        addr.ip()
    };
    let at = std::net::SocketAddr::new(ip, addr.port());
    format!("http://{at}{}", crate::plugin_host_api::PLUGIN_HOST_PATH)
}

/// Calls the plugin's host listener (§7.5) with `event`, bounded like an action, with a ticket
/// that allows what `call` allows and ends with the call. `Ok(false)` when the plugin declares
/// no listener. The plugin is held for the call.
pub(crate) async fn call_host_listener(
    st: &AppState,
    ctx: &crate::plugin_host_api::HostCtx,
    call: HostTicketCall,
    event: &PluginHostEvent,
) -> Result<bool, String> {
    let e = effective_at(&st.data_dir, ctx.root.clone(), ctx.plugin_id.as_str())
        .await
        .map_err(|err| err.0.detail)?;
    let listener = (e.manifest.contributes.as_ref()).and_then(|c| c.host_listener.clone());
    let Some(listener) = listener else {
        return Ok(false);
    };
    let server = (e.manifest.mcp_server.clone()).ok_or("the plugin has no server")?;
    let hold = (st.tool_service.plugin_inflight)
        .hold(&ctx.plugin_id)
        .ok_or("the plugin is being uninstalled")?;
    let who = PluginCaller {
        run_id: None,
        node_id: None,
        agent_id: None,
        session: None,
        kind: PluginRunKind::Work,
    };
    let roots = (e.plugin_root.as_path(), e.root.as_path(), e.root.as_path());
    let mut env = server_env(
        &e.manifest,
        &e.plugin,
        roots,
        who,
        PLUGIN_HOST_EVENT_INVOCATION_KIND,
    );
    let secs = listener.timeout_seconds.unwrap_or(30).saturating_add(5);
    let lifetime = std::time::Duration::from_secs(u64::from(secs));
    let (raw, guard) = st.plugin_host.mint(ctx.clone(), call, lifetime);
    set_env(&mut env, PLUGIN_HOST_URL_VAR, host_url(st));
    set_env(&mut env, PLUGIN_HOST_TICKET_VAR, raw);
    let spec = PluginServerSpec {
        plugin_id: ctx.plugin_id.clone(),
        server,
        plugin_root: e.plugin_root,
        env,
    };
    let args = serde_json::to_value(event).map_err(|err| err.to_string())?;
    let limits = PluginCallLimits::from_seconds(listener.timeout_seconds, CancellationToken::new());
    let result = run_plugin_tool(
        &spec,
        &listener.tool,
        args,
        PluginCallReason::HostEvent,
        &limits,
    )
    .await;
    drop((guard, hold));
    match result.outcome {
        PluginToolOutcome::Ok {
            is_error: false, ..
        } => Ok(true),
        PluginToolOutcome::Ok { is_error: true, .. } => Err("it answered with an error".to_owned()),
        PluginToolOutcome::Failed { message } => Err(message),
        PluginToolOutcome::TimedOut => Err("it timed out".to_owned()),
        PluginToolOutcome::Cancelled => Err("it was cancelled".to_owned()),
        PluginToolOutcome::OutputTooLarge => Err("its output was too large".to_owned()),
    }
}

/// 409 `project_unavailable`: the project's store or settings file cannot be read.
fn project_unavailable(root: &Path) -> Spec002ApiError {
    let detail = format!(
        "The project at '{}' cannot be read; open it first.",
        root.display()
    );
    let workspace = root.to_path_buf();
    refused(
        StatusCode::CONFLICT,
        detail,
        PluginRefusal::ProjectUnavailable { workspace },
    )
}

/// A global agent, else one of this project's own, read from its store opened read-only.
pub(crate) async fn scope_agent(
    st: &AppState,
    project: &ProjectId,
    root: &Path,
    id: &AgentId,
) -> Res<AgentProfile> {
    let missing = || Spec002ApiError::not_found(format!("Agent '{id}' not found"));
    if let Some(global) = st.db.get_agent(id).await? {
        return Ok(global);
    }
    match st.workspaces.lookup(root).await? {
        WorkspaceLookup::Open(store) => store
            .db()
            .get_agent(id, project)
            .await
            .map_err(internal)?
            .ok_or_else(missing),
        WorkspaceLookup::Uninitialized(_) => Err(missing()),
        WorkspaceLookup::Outdated(_) | WorkspaceLookup::Unavailable(_) => {
            Err(project_unavailable(root))
        }
    }
}

/// Pure. One layer's raw change to `id`, `None` when it sets nothing.
fn layer_of(m: Option<&PluginOverrides>, id: &PluginId) -> Option<PluginOverride> {
    m.and_then(|m| m.get(id)).cloned()
}

/// `GET /api/plugins/scopes?project_id=…[&agent_id=…]` (PLUGAPI-01): every installed plugin as
/// the project, and the agent, see it outside a run: each layer's own change and the result of
/// [`resolve_outside_run`]. Reads only: the project's settings file and, for one of its own
/// agents, its store opened read-only; no lock, no Git, no process.
async fn get_scopes(
    State(st): State<AppState>,
    Query(q): Query<PluginScopesQuery>,
) -> Res<Json<PluginScopesResponse>> {
    let project = &q.project_id;
    let ws = (st.db.get_workspace(project).await?)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{project}' not found")))?;
    let root = ws.root_path;
    // A missing settings file means defaults, but a missing project folder means the project
    // cannot be read: a run there would fail, so never answer with the app layer alone.
    if !matches!(tokio::fs::metadata(&root).await, Ok(m) if m.is_dir()) {
        return Err(project_unavailable(&root));
    }
    let profile = match &q.agent_id {
        Some(aid) => Some(scope_agent(&st, project, &root, aid).await?),
        None => None,
    };
    let ps = read_settings(&root)
        .await
        .ok_or_else(|| project_unavailable(&root))?;
    let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
    let (c, roots) = (cfg.clone(), vec![root.clone()]);
    let listed = tokio::task::spawn_blocking(move || {
        (c.installed_plugins.iter().flatten())
            .map(|r| (r.clone(), listed_in(&c, &roots, true, r.plugin_id.as_str())))
            .collect::<Vec<_>>()
    });
    let listed = listed.await.map_err(internal)?;
    let changes = |aid: &str| {
        (ps.agent_overrides.iter().flatten())
            .find(|o| o.agent_id.as_str() == aid)
            .and_then(|o| o.changes.plugins.as_ref())
    };
    let agent_file = (profile.as_ref())
        .and_then(|p| p.ui_meta.as_ref())
        .and_then(|m| m.plugins.as_ref());
    let agent = (q.agent_id.as_ref()).map(|id| AgentLayers {
        id,
        file: agent_file,
    });
    let plugins = listed
        .into_iter()
        .map(|(record, entry)| {
            let id = &record.plugin_id;
            let off = || EffectivePlugin {
                plugin_id: id.clone(),
                enabled: false,
                deciding_layer: None,
                settings: BTreeMap::new(),
                defaulted_keys: vec![],
                forced_safe_keys: vec![],
                switches: BTreeMap::new(),
                forced_safe_switches: vec![],
            };
            let effective = (entry.as_ref())
                .and_then(|e| resolve_outside_run(&cfg, e, &ps, agent))
                .unwrap_or_else(off);
            let app_settings = (cfg.plugin_settings.get(id.as_str()))
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let app = PluginOverride {
                enabled: record.app_enabled.then_some(true),
                settings: app_settings,
                context_providers: None,
                switches: None,
            };
            PluginScopeEntry {
                plugin_id: id.clone(),
                effective,
                app: (app != PluginOverride::default()).then_some(app),
                project: layer_of(ps.plugins.as_ref(), id),
                project_all_agents: layer_of(changes(ALL_AGENTS_SCOPE_KEY), id),
                agent: (q.agent_id.as_ref()).and_then(|a| layer_of(changes(a.as_str()), id)),
                agent_file: layer_of(agent_file, id),
            }
        })
        .collect();
    Ok(Json(PluginScopesResponse {
        project_id: q.project_id.clone(),
        agent_id: q.agent_id.clone(),
        plugins,
    }))
}

/// Sub-router for the plugin host routes.
pub fn plugin_host_router() -> Router<AppState> {
    Router::new()
        .route("/plugins/scopes", get(get_scopes))
        .route("/plugins/{id}/actions/{action}", post(post_action))
        .route("/plugins/{id}/data/{*path}", get(get_data))
        .route("/plugins/{id}/traces", get(get_traces))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_failure_message_is_cut_in_the_log() -> Result<(), Box<dyn std::error::Error>> {
        let long = "é".repeat(3000);
        let result = PluginToolResult {
            plugin_id: PluginId::new("p"),
            tool: "t".to_owned(),
            reason: PluginCallReason::Action,
            outcome: PluginToolOutcome::Failed {
                message: long.clone(),
            },
            duration_ms: 1,
        };
        let line = log_line("a".to_owned(), json!({}), 1, &result).map_err(|e| format!("{e:?}"))?;
        assert!(
            line.len() < 2 * LOGGED_MESSAGE_BYTES,
            "{} bytes",
            line.len()
        );
        let hash = blake3::hash(long.as_bytes()).to_hex().to_string();
        assert!(line.contains(&format!("[{} bytes, blake3 {hash}]", long.len())));
        Ok(())
    }

    #[test]
    fn globs_paths_and_redaction() {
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
        let key = "sk-test0123456789abcdefXYZ";
        let mut v = json!({ "text": "hi", "github_token": { "deep": ["plain"] },
            "list": [key, { key: 1 }], "n": 3 });
        redact(&mut v);
        assert_eq!(
            v,
            json!({ "text": "hi", "github_token": REDACTED, "list": [REDACTED, { REDACTED: 1 }], "n": 3 })
        );
    }
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `/api/plugins`: the installed-plugin registry with list, preview, install, enablement and
//! settings, update, roll back and uninstall (EPC-024). Packages stay where they are: a local
//! folder is pinned by the hash of its files and a Git plugin by its commit. A Git plugin's files
//! are fetched into a project (`<workspace>/.prometheon/library/<source>/`, HC8) when it is turned
//! on there, and moved to the new pin by an update or a roll back in each project where it is
//! on. The files written are `{FLOW_DATA_DIR}/library-sources.json`, a project's
//! `.prometheon/settings.json` and those copies; uninstall may also delete the plugin's data
//! folders `<workspace>/.prometheon/plugins/<id>/`. No route runs a script of the plugin. Every
//! refusal is one [`ApiErrorEnvelope`] (`status`, `detail`, `fields`, `plugin_refusal`).
//!
//! A plugin is someone else's program: preview shows its third-party notice, and install and
//! every update that changes the notice need its hash (`notice_not_confirmed`). The user's
//! answers to its host grants (`GET`/`PUT /api/plugins/{id}/grants`) are kept on its install
//! record only (`library_db`).

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use flow_contracts::*;
use flow_engine::{
    PackTextProblem, PluginManifestError, ScannedFileEntry, build_trust_review,
    check_plugin_compatibility, collect_secret_pattern_hits, diff_trust_reviews,
    invalid_plugin_settings, plugin_notice_text_problem, plugin_third_party_notice,
    requested_host_grants, trust_review_hash, validate_plugin_manifest,
};
use serde_json::Value;

use crate::{
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    flow_configs::list_flow_template_graphs,
    library_db::{
        GrantsWrite, LibraryConfigStore, keep_requested_grants, plugin_grants_view,
        record_requested_grants,
    },
    library_fetch::{fetch_pinned_source, shallow_clone_git},
    plugin_definitions::{
        Contributed, check_contributed, check_contributed_in, live_ids, read_contributed, reindex,
        session_templates_besides,
    },
    plugin_modules::known_module_ids,
    projects_routes::open_project_store_for_write,
    routes::AppState,
    workspace_stores::WorkspaceLookup,
};

const MANIFEST_FILE: &str = "prometheon-plugin.json";
const MAX_FILES: usize = 5_000;
const MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_ENTRIES: usize = 20_000;
const FILES_CHANGED: &str = "files changed since approved";
pub(crate) const NOT_FETCHED: &str = "not fetched into this project yet";
const WAS_ON: &str = "was on before plugins needed approval; approve it to turn it back on";
const NOTICE_UNCONFIRMED: &str =
    "installed before the third-party notice; confirm it to turn it on";
const NOTICE_CHANGED: &str = "its third-party notice changed since confirmed";

struct ApiErr(Response);
impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        self.0
    }
}
/// Every error answers as the one envelope (`ApiErrorEnvelope`), never the older shape.
impl<E: Into<DaemonError>> From<E> for ApiErr {
    fn from(e: E) -> Self {
        Self(Spec002ApiError::from(e.into()).into_response())
    }
}
type Res<T> = Result<T, ApiErr>;

fn field_err(field: impl Into<String>, code: &str, message: impl Into<String>) -> ApiErr {
    DaemonError::FieldValidation(vec![FieldValidationError {
        field: field.into(),
        code: code.into(),
        message: message.into(),
    }])
    .into()
}

fn refused(status: StatusCode, detail: &str, refusal: PluginRefusal) -> ApiErr {
    let mut err = Spec002ApiError::new(status, detail, vec![]);
    err.0.plugin_refusal = Some(Box::new(refusal));
    ApiErr(err.into_response())
}

/// A plugin package read from disk.
struct Package {
    manifest: PrometheonPluginManifest,
    compatibility: PluginCompatibility,
    review: PluginTrustReview,
    review_hash: Blake3Hash,
    content_hash: Blake3Hash,
    /// The manifest field that makes it incompatible, when it is.
    incompatible_field: Option<String>,
    /// The definition files it contributes, read when it is fetched (else empty).
    contributed: Vec<Contributed>,
}

/// A package that cannot be installed or turned on, shown with what its manifest says where it
/// could be read.
struct Unfit {
    manifest: PrometheonPluginManifest,
    /// Never compatible: what does not fit, or `PackageUnreadable` with the reason.
    incompatibility: PluginIncompatibility,
    field: String,
    code: &'static str,
    reason: String,
}
type Inspected = Result<Package, Box<Unfit>>;

/// A manifest built from the raw JSON fields that could be read, for listing only.
fn stand_in(raw: Option<&Value>, fallback_id: &str) -> PrometheonPluginManifest {
    let text = |k: &str| raw.and_then(|v| v.get(k)?.as_str().map(str::to_owned));
    let schema = raw.and_then(|v| v.get("schema_version")?.as_u64());
    PrometheonPluginManifest {
        schema_version: schema.map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX)),
        plugin_id: text("plugin_id").unwrap_or_else(|| fallback_id.to_owned()),
        name: text("name").unwrap_or_else(|| fallback_id.to_owned()),
        version: text("version").unwrap_or_default(),
        description: text("description").unwrap_or_default(),
        author: None,
        homepage: None,
        license: None,
        capabilities: vec![],
        env_names: vec![],
        settings_schema: vec![],
        mcp_server: None,
        skill_file: None,
        inspector_trace: None,
        host_api: None,
        permissions: None,
        contributes: None,
        host_module: None,
        ui_module: None,
    }
}

/// An unfit package is never `compatible`: it keeps what its manifest says does not fit this app
/// (a manifest naming a host module this daemon does not have is incompatible) or else is
/// `package_unreadable` with the reason.
fn unfit(
    raw: Option<&Value>,
    id: &str,
    field: &str,
    code: &'static str,
    reason: String,
) -> Box<Unfit> {
    let checked =
        raw.map(|v| check_plugin_compatibility(v, PLUGIN_HOST_API_VERSION, &known_module_ids()));
    let incompatibility = match checked {
        Some(PluginCompatibility::Incompatible { reason }) => reason,
        Some(PluginCompatibility::Compatible) | None => PluginIncompatibility::PackageUnreadable {
            detail: reason.clone(),
        },
    };
    let manifest = stand_in(raw, id);
    let field = field.to_owned();
    Box::new(Unfit {
        manifest,
        incompatibility,
        field,
        code,
        reason,
    })
}

/// The manifest field an incompatibility the manifest check found comes from.
fn incompatible_field(c: &PluginCompatibility) -> Option<String> {
    let PluginCompatibility::Incompatible { reason } = c else {
        return None;
    };
    let field = match reason {
        PluginIncompatibility::UnsupportedSchemaVersion { .. } => "manifest.schema_version",
        PluginIncompatibility::HostApiOutOfRange { .. } => "manifest.host_api",
        PluginIncompatibility::UnknownHostModule { .. }
        | PluginIncompatibility::HostModuleTaken { .. } => "manifest.host_module",
        PluginIncompatibility::UnknownCapability { .. } => "manifest.capabilities",
        PluginIncompatibility::PackageUnreadable { .. } => "source",
    };
    Some(field.to_owned())
}

type ReadManifest = (
    PrometheonPluginManifest,
    PluginCompatibility,
    Option<String>,
);

/// Validates the manifest. A capability or surface slot this app does not know makes the plugin
/// incompatible and is left out of the typed manifest, so the plugin is still listed. Returns the
/// field an incompatibility comes from with it.
fn read_manifest(raw: &str, id: &str) -> Result<ReadManifest, Box<Unfit>> {
    let Ok(mut value) = serde_json::from_str::<Value>(raw) else {
        let reason = "prometheon-plugin.json is not JSON.".to_owned();
        return Err(unfit(None, id, "manifest", "invalid_manifest", reason));
    };
    let original = value.clone();
    let mut compatibility =
        check_plugin_compatibility(&value, PLUGIN_HOST_API_VERSION, &known_module_ids());
    let mut field = incompatible_field(&compatibility);
    let known = |v: &Value| serde_json::from_value::<PluginCapabilityKind>(v.clone()).is_ok();
    if let Some(caps) = value.get_mut("capabilities").and_then(Value::as_array_mut) {
        caps.retain(known);
    }
    let slot_known = |s: &Value| {
        let slot = s.get("slot").cloned().unwrap_or(Value::Null);
        serde_json::from_value::<PluginSlot>(slot).is_ok()
    };
    let surfaces = value.pointer_mut("/contributes/surfaces");
    if let Some(surfaces) = surfaces.and_then(Value::as_array_mut) {
        let unknown = surfaces.iter().position(|s| !slot_known(s)).map(|i| {
            let slot = surfaces.get(i).and_then(|s| s.get("slot"));
            let slot = slot.map_or_else(String::new, Value::to_string);
            (i, format!("slot:{}", slot.trim_matches('"')))
        });
        surfaces.retain(slot_known);
        if let Some((i, capability)) = unknown
            && compatibility == PluginCompatibility::Compatible
        {
            let reason = PluginIncompatibility::UnknownCapability { capability };
            compatibility = PluginCompatibility::Incompatible { reason };
            field = Some(format!("manifest.contributes.surfaces[{i}].slot"));
        }
    }
    match validate_plugin_manifest(&value.to_string()) {
        // The texts the notice shows are checked before any notice is built from them.
        Ok(manifest) => match plugin_notice_text_problem(&manifest) {
            None => Ok((manifest, compatibility, field)),
            Some((text, problem)) => {
                let code = match problem {
                    PackTextProblem::Secret { .. } => "forbidden_secret",
                    PackTextProblem::Empty
                    | PackTextProblem::TooLong
                    | PackTextProblem::ControlCharacter => "invalid_manifest",
                };
                let field = format!("manifest.{text}");
                let reason = format!("The plugin's {field} is refused: {}", problem.sentence());
                Err(unfit(Some(&original), id, &field, code, reason))
            }
        },
        Err(e) => {
            let (field, code) = match e {
                PluginManifestError::Malformed => (String::new(), "invalid_manifest"),
                PluginManifestError::InvalidField { field } => (field, "invalid_manifest"),
                PluginManifestError::SecretValue { field, .. } => (field, "forbidden_secret"),
            };
            let field = format!("manifest.{field}").trim_end_matches('.').to_owned();
            let reason = format!("The plugin's {field} is refused ({code}).");
            Err(unfit(Some(&original), id, &field, code, reason))
        }
    }
}

/// Every regular file of the package by metadata only, so a package with a symlink, a special file,
/// a nested `.git` or over a cap is refused before a byte is read and without walking it in full.
/// Only the root `.git` is skipped (its index changes with ordinary Git use); its files are
/// pinned by the commit instead.
pub(crate) fn list_files(root: &Path) -> Result<Vec<(String, PathBuf)>, (&'static str, String)> {
    let io = |e: std::io::Error| ("unreadable", format!("The package cannot be read: {e}"));
    let too_large = |what: String| {
        (
            "package_too_large",
            format!("The package is too large: {what}."),
        )
    };
    let (mut stack, mut files) = (vec![(root.to_path_buf(), 0)], Vec::new());
    let (mut entries, mut total) = (0usize, 0u64);
    while let Some((dir, depth)) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(io)? {
            let entry = entry.map_err(io)?;
            let (kind, path) = (entry.file_type().map_err(io)?, entry.path());
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            entries += 1;
            if entries > MAX_ENTRIES {
                return Err(too_large(format!("more than {MAX_ENTRIES} entries")));
            }
            if kind.is_symlink() {
                return Err((
                    "symlink_refused",
                    format!("The package holds a symlink: {rel}"),
                ));
            }
            if entry.file_name() == ".git" {
                if depth == 0 {
                    continue;
                }
                if kind.is_dir() {
                    let reason = format!("The package holds a nested Git folder: {rel}");
                    return Err(("nested_git", reason));
                }
            }
            if kind.is_dir() {
                if depth >= MAX_DEPTH {
                    return Err(too_large(format!("folders nested over {MAX_DEPTH} deep")));
                }
                stack.push((path, depth + 1));
            } else if kind.is_file() {
                let len = entry.metadata().map_err(io)?.len();
                if len > MAX_FILE_BYTES {
                    return Err(("file_too_large", format!("'{rel}' is over 10 MB.")));
                }
                total += len;
                if files.len() >= MAX_FILES || total > MAX_TOTAL_BYTES {
                    return Err(too_large(format!("over {MAX_FILES} files or 50 MB")));
                }
                files.push((rel, path));
            } else {
                let reason = format!("The package holds a special file: {rel}");
                return Err(("special_file", reason));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Opens a file of the package without following a symlink and without blocking on a FIFO, and
/// refuses a handle that is not a regular file (the path may have been swapped after the walk).
pub(crate) fn open_package_file(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        let bits = (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits();
        let flags = i32::try_from(bits).map_err(std::io::Error::other)?;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(path)?
    };
    #[cfg(not(unix))]
    let file = {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(std::io::Error::other("not a regular file"));
        }
        std::fs::File::open(path)?
    };
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

/// How much of a file's text the trust review keeps: it reads only how a script starts.
const KEPT_PREFIX_BYTES: usize = 64;

/// Reads, scans and reviews the package in `dir`, each file once. Each file is scanned and hashed
/// as it is read and then dropped (only the manifest and the start of each text file are kept),
/// counting the bytes actually read against the caps. Reads only; runs nothing.
fn inspect(dir: &Path) -> Inspected {
    let id = dir
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let refuse = |field: &str, code: &'static str, reason: String| {
        Err(unfit(None, &id, field, code, reason))
    };
    let files =
        list_files(dir).map_err(|(code, reason)| unfit(None, &id, "source", code, reason))?;
    let (mut hasher, mut scanned) = (blake3::Hasher::new(), Vec::with_capacity(files.len()));
    let (mut total, mut manifest_raw) = (0u64, None);
    for (rel, path) in files {
        let left = MAX_TOTAL_BYTES.saturating_sub(total);
        let mut bytes = Vec::new();
        let read = open_package_file(&path)
            .and_then(|f| f.take(MAX_FILE_BYTES.min(left) + 1).read_to_end(&mut bytes));
        if let Err(e) = read {
            return refuse(
                "source",
                "unreadable",
                format!("'{rel}' cannot be read: {e}"),
            );
        }
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if size > MAX_FILE_BYTES {
            return refuse(
                "source",
                "file_too_large",
                format!("'{rel}' is over 10 MB."),
            );
        }
        total = total.saturating_add(size);
        if total > MAX_TOTAL_BYTES {
            let reason = "The package is too large: over 50 MB.".to_owned();
            return refuse("source", "package_too_large", reason);
        }
        let hits = collect_secret_pattern_hits(&String::from_utf8_lossy(&bytes));
        if let Some(pattern) = hits.into_iter().next() {
            let reason = format!("'{rel}' holds a secret ({pattern}).");
            return refuse(&format!("files.{rel}"), "forbidden_secret", reason);
        }
        hasher
            .update(rel.as_bytes())
            .update(&[0])
            .update(&size.to_le_bytes())
            .update(&bytes);
        let content = String::from_utf8(bytes).ok().map(|mut text| {
            if rel == MANIFEST_FILE {
                manifest_raw = Some(text.clone());
            }
            let mut cut = KEPT_PREFIX_BYTES.min(text.len());
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
            text
        });
        scanned.push(ScannedFileEntry {
            rel_path: rel,
            size_bytes: size,
            content,
        });
    }
    let Some(raw) = manifest_raw else {
        let reason = "No prometheon-plugin.json at the package root.".to_owned();
        return refuse("source", "missing_manifest", reason);
    };
    let (manifest, compatibility, incompatible_field) = read_manifest(&raw, &id)?;
    // The root `.git` is not pinned, so the server may not be started from it.
    let mut words =
        (manifest.mcp_server.iter()).flat_map(|m| std::iter::once(&m.command).chain(&m.args));
    // `.git` in any spelling Git or the file system accepts, and Windows 8.3 short names
    // (`GIT~1`), which can name it too.
    let into_git = |s: &str| {
        s.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git")
            || s.as_bytes()
                .windows(2)
                .any(|w| w[0] == b'~' && w[1].is_ascii_digit())
    };
    if words.any(|w| w.split(['/', '\\', ':', '=']).any(into_git)) {
        let reason = "The plugin's MCP server points into its .git folder.".to_owned();
        return refuse("manifest.mcp_server", "git_path_refused", reason);
    }
    let review = build_trust_review(&manifest, &scanned);
    Ok(Package {
        review_hash: trust_review_hash(&review),
        content_hash: Blake3Hash::new(hasher.finalize().to_hex().to_string()),
        manifest,
        compatibility,
        incompatible_field,
        review,
        contributed: Vec::new(),
    })
}

/// The content hash of the package in `dir` as it is now; `None` when it cannot be read.
pub(crate) fn package_content_hash(dir: &Path) -> Option<Blake3Hash> {
    inspect(dir).ok().map(|p| p.content_hash)
}

/// [`inspect`] with the contributed definition files read.
fn inspect_package(dir: &Path) -> Inspected {
    let mut p = inspect(dir)?;
    p.contributed = read_contributed(dir, &p.manifest).map_err(|(field, reason)| {
        let id = p.manifest.plugin_id.clone();
        unfit(None, &id, &field, "invalid_definition", reason)
    })?;
    Ok(p)
}

async fn inspect_blocking(dir: PathBuf) -> Res<Inspected> {
    tokio::task::spawn_blocking(move || inspect_package(&dir))
        .await
        .map_err(|e| DaemonError::Internal(e.to_string()).into())
}

/// A local plugin folder as preview and install see it.
pub(crate) struct CheckedPackage {
    pub manifest: PrometheonPluginManifest,
    pub compatibility: PluginCompatibility,
    /// The manifest field that makes it incompatible, when it is.
    pub incompatible_field: Option<String>,
    pub review: PluginTrustReview,
    pub review_hash: Blake3Hash,
}

/// The checks preview and install make on the local folder `dir`, without a running app: the
/// package read, scanned and reviewed, then its contributed definitions checked against the
/// shipped ones and those under `data_dir`. Reads only; runs nothing. `Err` names the field.
pub(crate) fn check_package(
    dir: &Path,
    data_dir: &Path,
    registry: &dyn HarnessRegistry,
) -> Result<CheckedPackage, FieldValidationError> {
    let p = inspect_package(dir).map_err(|u| FieldValidationError {
        field: u.field,
        code: u.code.to_owned(),
        message: u.reason,
    })?;
    match check_contributed_in(data_dir, registry, &p.manifest.plugin_id, &p.contributed) {
        Ok(()) => {}
        Err(DaemonError::FieldValidation(mut fields)) if !fields.is_empty() => {
            return Err(fields.swap_remove(0));
        }
        Err(e) => {
            let (field, code) = ("source".to_owned(), "unreadable".to_owned());
            let message = e.to_string();
            return Err(FieldValidationError {
                field,
                code,
                message,
            });
        }
    }
    Ok(CheckedPackage {
        manifest: p.manifest,
        compatibility: p.compatibility,
        incompatible_field: p.incompatible_field,
        review: p.review,
        review_hash: p.review_hash,
    })
}

pub(crate) struct TempDir(pub PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn check_git_url(url: &str) -> Res<()> {
    let schemes = ["https://", "ssh://", "git@", "file://"];
    let known = schemes.iter().any(|s| url.starts_with(s)) || Path::new(url).is_absolute();
    // A user name is fine over ssh; a password (`user:pass@`) never, nor anything before `@` over https.
    let authority = |r: &str| r.split('/').next().unwrap_or("").to_owned();
    let https = url.strip_prefix("https://").map(authority);
    let ssh = url.strip_prefix("ssh://").map(authority);
    let credentials = https.is_some_and(|h| h.contains('@'))
        || ssh.is_some_and(|h| {
            h.split_once('@')
                .is_some_and(|(user, _)| user.contains(':'))
        });
    if !known || credentials || url.starts_with('-') || url.contains(char::is_whitespace) {
        let msg = "Give an https, ssh or file Git URL without credentials.";
        return Err(field_err("source.url", "invalid_git_url", msg));
    }
    Ok(())
}

type Fetched = Result<(Package, PluginPin, LibrarySourceRecord), Box<Unfit>>;

/// Reads a package from its source with the pin and source record an install would keep. A Git
/// package is cloned (hooks off, no submodules) into a temporary folder under `clone_dir`,
/// removed on return.
async fn fetch(source: &PluginSourceRequest, clone_dir: &Path) -> Res<Fetched> {
    let (inspected, kind, location, git_ref, commit) = match source {
        PluginSourceRequest::LocalFolder { path } => {
            let bad = |m: String| field_err("source.path", "invalid_path", m);
            if !path.is_absolute() {
                return Err(bad("Give an absolute folder path.".into()));
            }
            let dir = std::fs::canonicalize(path).map_err(|e| bad(e.to_string()))?;
            let location = dir.to_string_lossy().into_owned();
            let inspected = inspect_blocking(dir).await?;
            (
                inspected,
                LibrarySourceKind::LocalFolder,
                location,
                None,
                None,
            )
        }
        PluginSourceRequest::Git { url, git_ref } => {
            let url = url.trim();
            check_git_url(url)?;
            let id = uuid::Uuid::new_v4();
            let temp = TempDir(clone_dir.join(format!("prometheon-plugin-{id}")));
            let dir = temp.0.join("repo");
            let commit = shallow_clone_git(url, git_ref.as_deref(), &dir).await?;
            let inspected = inspect_blocking(dir).await?;
            let (kind, location) = (LibrarySourceKind::GitHub, url.to_owned());
            (inspected, kind, location, git_ref.clone(), Some(commit))
        }
    };
    Ok(inspected.map(|package| {
        let pin = match &commit {
            Some(commit) => PluginPin::Commit {
                commit: commit.clone(),
            },
            None => PluginPin::ContentHash {
                hash: package.content_hash.clone(),
            },
        };
        let record = LibrarySourceRecord {
            id: LibrarySourceId::new(format!("src_plugin_{}", package.manifest.plugin_id)),
            kind,
            location,
            subpath: None,
            git_ref,
            pinned_commit: commit,
            enabled_item_ids: vec![],
            added_at_utc_ms: now_utc_ms(),
        };
        (package, pin, record)
    }))
}

/// `drifted`: the files are not the pinned ones, so the old approval does not cover them.
fn entry(p: Package, record: Option<InstalledPluginRecord>, drifted: bool) -> PluginListEntry {
    let approved = |r: &InstalledPluginRecord| match &r.approval {
        PluginApproval::Approved { review_hash, .. } => *review_hash == p.review_hash,
        PluginApproval::Pending => false,
    };
    let notice = plugin_third_party_notice(&p.manifest, &p.review);
    // A plugin installed before the notice existed, or whose notice changed, waits for the user.
    let unconfirmed = |r: &InstalledPluginRecord| match &r.confirmed_notice_hash {
        None => Some(NOTICE_UNCONFIRMED),
        Some(hash) => (*hash != notice.notice_hash).then_some(NOTICE_CHANGED),
    };
    let (state, reason) = match (&p.compatibility, &record) {
        (PluginCompatibility::Incompatible { .. }, _) => (PluginState::Incompatible, None),
        (PluginCompatibility::Compatible, Some(_)) if drifted => {
            (PluginState::NeedsApproval, Some(FILES_CHANGED.to_owned()))
        }
        (PluginCompatibility::Compatible, Some(r)) if approved(r) && unconfirmed(r).is_some() => {
            let reason = unconfirmed(r).map(str::to_owned);
            (PluginState::NeedsApproval, reason)
        }
        (PluginCompatibility::Compatible, Some(r)) if approved(r) => (
            if r.app_enabled {
                PluginState::On
            } else {
                PluginState::Off
            },
            None,
        ),
        (PluginCompatibility::Compatible, Some(_)) => {
            let reason = "what the plugin may do changed since approved";
            (PluginState::NeedsApproval, Some(reason.to_owned()))
        }
        (PluginCompatibility::Compatible, None) => (PluginState::NeedsApproval, None),
    };
    let env = p.review.reads_env.iter().map(|name| PluginEnvVarStatus {
        name: name.clone(),
        is_set: std::env::var_os(name).is_some_and(|v| !v.is_empty()),
    });
    // The grants of the manifest the user reviewed, not of the files as they are now.
    let requested = (record.as_ref()).map_or_else(
        || requested_host_grants(&p.manifest),
        record_requested_grants,
    );
    let grants =
        (!requested.is_empty()).then(|| plugin_grants_view(requested, record.as_ref(), None));
    PluginListEntry {
        env: env.collect(),
        manifest: p.manifest,
        record,
        state,
        compatibility: p.compatibility,
        trust_review: p.review,
        review_hash: p.review_hash,
        update_available: None,
        state_reason: reason,
        copy_failures: None,
        app_settings: None,
        notice: Some(notice),
        grants,
    }
}

/// A package that cannot be read or validated: never shown with its old approval.
fn unfit_entry(u: Unfit, record: Option<InstalledPluginRecord>) -> PluginListEntry {
    let review = PluginTrustReview::default();
    let manifest = record.as_ref().and_then(|r| r.manifest.clone());
    PluginListEntry {
        manifest: manifest.unwrap_or(u.manifest),
        record,
        state: PluginState::Incompatible,
        compatibility: PluginCompatibility::Incompatible {
            reason: u.incompatibility,
        },
        review_hash: trust_review_hash(&review),
        trust_review: review,
        env: vec![],
        update_available: None,
        state_reason: Some(u.reason),
        copy_failures: None,
        app_settings: None,
        notice: None,
        grants: None,
    }
}

/// A Git plugin no workspace fetched yet, shown from its record and the reviewed manifest.
fn recorded_entry(record: InstalledPluginRecord) -> PluginListEntry {
    let (review, review_hash) = match &record.approval {
        PluginApproval::Approved {
            review,
            review_hash,
            ..
        } => (review.clone(), review_hash.clone()),
        PluginApproval::Pending => (PluginTrustReview::default(), Blake3Hash::new("")),
    };
    let id = record.plugin_id.to_string();
    let manifest = record
        .manifest
        .clone()
        .unwrap_or_else(|| stand_in(None, &id));
    let compatibility = PluginCompatibility::Compatible;
    let content_hash = review_hash.clone();
    let package = Package {
        manifest,
        compatibility,
        incompatible_field: None,
        review,
        review_hash,
        content_hash,
        contributed: Vec::new(),
    };
    entry(package, Some(record), false)
}

/// HEAD of a workspace Git copy, read from its files (a GET starts no `git`).
fn git_head(dir: &Path) -> Option<String> {
    let git = dir.join(".git");
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let Some(name) = head.trim().strip_prefix("ref: ") else {
        return Some(head.trim().to_owned());
    };
    if !is_safe_relative_path(name) {
        return None;
    }
    if let Ok(sha) = std::fs::read_to_string(git.join(name)) {
        return Some(sha.trim().to_owned());
    }
    let packed = std::fs::read_to_string(git.join("packed-refs")).ok()?;
    packed
        .lines()
        .find_map(|l| Some(l.strip_suffix(name)?.strip_suffix(' ')?.to_owned()))
}

/// A Git plugin whose workspace copy is not a Git copy of the approved commit, or (`reason`
/// [`NOT_FETCHED`]) a project that has no copy yet: never Off or On there.
fn drifted_entry(record: InstalledPluginRecord, reason: &str) -> PluginListEntry {
    let mut e = recorded_entry(record);
    e.state = PluginState::NeedsApproval;
    e.state_reason = Some(reason.to_owned());
    e
}

/// The installed plugin listed before `record` that names the same host module: one module,
/// one plugin, and the first installed keeps it.
fn host_module_taken(
    record: &InstalledPluginRecord,
    cfg: &LibrarySourcesConfigFile,
) -> Option<PluginIncompatibility> {
    let module = record.manifest.as_ref()?.host_module.as_ref()?;
    let names = |r: &InstalledPluginRecord| {
        (r.manifest.as_ref()).and_then(|m| m.host_module.as_ref()) == Some(module)
    };
    let earlier = (cfg.installed_plugins.iter().flatten())
        .take_while(|r| r.plugin_id != record.plugin_id)
        .find(|r| names(r))?;
    Some(PluginIncompatibility::HostModuleTaken {
        host_module: module.clone(),
        plugin_id: earlier.plugin_id.clone(),
    })
}

/// The plugin as its files are now. Off or On only from a real read of the package whose hash is
/// the approved one (and, for Git, at the approved commit). A Git copy without `.git` counts as
/// changed files; so does no copy when `missing_is_drift` (a run's own workspace), while the
/// plugin list shows a Git plugin no workspace fetched yet from its record.
fn installed_entry(
    record: InstalledPluginRecord,
    cfg: &LibrarySourcesConfigFile,
    roots: &[PathBuf],
    missing_is_drift: bool,
) -> PluginListEntry {
    let mut e = installed_entry_as_read(record, cfg, roots, missing_is_drift);
    if let Some(reason) = (e.record.as_ref()).and_then(|r| host_module_taken(r, cfg)) {
        e.state = PluginState::Incompatible;
        e.state_reason = Some("another installed plugin already names its host module".to_owned());
        e.compatibility = PluginCompatibility::Incompatible { reason };
    }
    e
}

fn installed_entry_as_read(
    record: InstalledPluginRecord,
    cfg: &LibrarySourcesConfigFile,
    roots: &[PathBuf],
    missing_is_drift: bool,
) -> PluginListEntry {
    let src = cfg.sources.iter().find(|s| s.id == record.source_id);
    let (dir, head) = match src.map(|s| (s.kind, s)) {
        Some((LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin, s)) => {
            (PathBuf::from(&s.location), None)
        }
        Some((LibrarySourceKind::GitHub, s)) => {
            let dirs = roots.iter().filter_map(|root| {
                let dir = WorkspacePaths::of(root).library_source_dir(&s.id)?;
                dir.exists().then_some(dir)
            });
            let dirs: Vec<PathBuf> = dirs.collect();
            if dirs.iter().any(|d| !d.join(".git").is_dir()) {
                return drifted_entry(record, FILES_CHANGED);
            }
            let Some(dir) = dirs.into_iter().next() else {
                return if missing_is_drift {
                    drifted_entry(record, NOT_FETCHED)
                } else {
                    recorded_entry(record)
                };
            };
            let head = git_head(&dir).map(|commit| PluginPin::Commit { commit });
            (dir, Some(head))
        }
        Some((LibrarySourceKind::LocalMcp, _)) | None => {
            let id = record.plugin_id.to_string();
            let reason = "The plugin's source is missing from library-sources.json.".to_owned();
            return unfit_entry(
                *unfit(None, &id, "source", "missing_source", reason),
                Some(record),
            );
        }
    };
    match inspect(&dir) {
        Err(u) => unfit_entry(*u, Some(record)),
        Ok(p) => {
            let drifted = match head {
                // A Git copy must still be at the approved commit AND hold the approved files: an
                // uncommitted edit or an added file changes the hash, not HEAD.
                Some(head) => {
                    head.as_ref() != Some(&record.pin)
                        || record.content_hash.as_ref() != Some(&p.content_hash)
                }
                None => {
                    let hash = p.content_hash.clone();
                    record.content_hash.as_ref() != Some(&hash)
                        || PluginPin::ContentHash { hash } != record.pin
                }
            };
            entry(p, Some(record), drifted)
        }
    }
}

/// Every installed plugin as `GET /api/plugins` shows it for one workspace: a run takes a plugin
/// only when this lists it Off or On (approved for these very files, compatible).
pub(crate) fn installed_entries(
    cfg: &LibrarySourcesConfigFile,
    workspace_root: &Path,
) -> Vec<PluginListEntry> {
    let roots = [workspace_root.to_path_buf()];
    let records = cfg.installed_plugins.iter().flatten().cloned();
    records
        .map(|r| installed_entry(r, cfg, &roots, true))
        .collect()
}

/// The installed plugins named in `ids`, as [`installed_entries`] lists them for one workspace:
/// the others are neither read nor hashed.
pub(crate) fn installed_entries_of(
    cfg: &LibrarySourcesConfigFile,
    workspace_root: &Path,
    ids: &std::collections::BTreeSet<PluginId>,
) -> Vec<PluginListEntry> {
    let roots = [workspace_root.to_path_buf()];
    let records = (cfg.installed_plugins.iter().flatten()).filter(|r| ids.contains(&r.plugin_id));
    records
        .cloned()
        .map(|r| installed_entry(r, cfg, &roots, true))
        .collect()
}

/// The installed plugin `plugin_id` as listed against `roots` (a missing Git copy counts as not
/// fetched when `missing_is_drift`): only its own package is read and hashed.
pub(crate) fn listed_in(
    cfg: &LibrarySourcesConfigFile,
    roots: &[PathBuf],
    missing_is_drift: bool,
    plugin_id: &str,
) -> Option<PluginListEntry> {
    let record =
        (cfg.installed_plugins.iter().flatten()).find(|r| r.plugin_id.as_str() == plugin_id);
    Some(installed_entry(
        record?.clone(),
        cfg,
        roots,
        missing_is_drift,
    ))
}

/// One installed plugin, from its approved source, as [`installed_entries`] lists it for one
/// workspace: only its own package is read and hashed.
pub(crate) fn installed_entry_for(
    cfg: &LibrarySourcesConfigFile,
    workspace_root: &Path,
    plugin_id: &PluginId,
    source_id: &LibrarySourceId,
) -> Option<PluginListEntry> {
    let roots = [workspace_root.to_path_buf()];
    let record = (cfg.installed_plugins.iter().flatten())
        .find(|r| &r.plugin_id == plugin_id && &r.source_id == source_id)?;
    Some(installed_entry(record.clone(), cfg, &roots, true))
}

/// Whether a legacy entry (a source's `enabled_item_ids`, a project's `enabled_plugins` naming the
/// plugin or its library item) had turned this bundled plugin on. Such an entry alone never turns
/// it on: it is kept until the user approves the plugin.
fn was_on(src: &LibrarySourceRecord, plugin_id: &str, projects: &[ProjectSettingsFile]) -> bool {
    let item = format!("{}--Plugin--", src.id);
    let names = |p: &String| p == plugin_id || p.starts_with(&item);
    (src.enabled_item_ids.iter()).any(|i| i.as_str().starts_with(&item))
        || (projects.iter()).any(|ps| ps.enabled_plugins.iter().any(names))
}

fn build_list(
    store: &LibraryConfigStore,
    roots: &[PathBuf],
) -> Result<PluginsListResponse, DaemonError> {
    let cfg = store.load()?;
    let mut out = PluginsListResponse::default();
    for record in cfg.installed_plugins.clone().unwrap_or_default() {
        out.installed
            .push(installed_entry(record, &cfg, roots, false));
    }
    let read = |r: &PathBuf| std::fs::read_to_string(WorkspacePaths::of(r).settings_file).ok();
    let projects: Vec<ProjectSettingsFile> = (roots.iter().filter_map(read))
        .filter_map(|raw| serde_json::from_str(&raw).ok())
        .collect();
    for (src, dir) in store.discover_builtin_plugin_sources() {
        let mut e = match inspect(&dir) {
            Ok(p) => entry(p, None, false),
            Err(u) => unfit_entry(*u, None),
        };
        if e.state == PluginState::NeedsApproval && was_on(&src, &e.manifest.plugin_id, &projects) {
            e.state_reason = Some(WAS_ON.to_owned());
        }
        if !out
            .installed
            .iter()
            .any(|i| i.manifest.plugin_id == e.manifest.plugin_id)
        {
            out.available.push(e);
        }
    }
    Ok(out)
}

/// `GET /api/plugins`: installed and bundled plugins. Reads only: no write, fetch or process.
async fn list_plugins(State(st): State<AppState>) -> Res<Json<PluginsListResponse>> {
    let workspaces = st
        .db
        .list_workspaces()
        .await
        .map_err(|e| ApiErr(Spec002ApiError::from(e).into_response()))?;
    let roots: Vec<PathBuf> = workspaces.into_iter().map(|w| w.root_path).collect();
    let store = LibraryConfigStore::new(&st.data_dir);
    let list = tokio::task::spawn_blocking(move || {
        let mut list = build_list(&store, &roots)?;
        // The app-level values a settings form opens from; read only, like the list itself.
        let saved = store.load()?.plugin_settings;
        for e in list.installed.iter_mut().chain(list.available.iter_mut()) {
            let values = saved.get(&e.manifest.plugin_id).and_then(Value::as_object);
            e.app_settings = values.map(|m| m.clone().into_iter().collect());
        }
        Ok::<_, DaemonError>(list)
    })
    .await
    .map_err(|e| DaemonError::Internal(e.to_string()))??;
    Ok(Json(list))
}

/// `POST /api/plugins/preview`: manifest, compatibility, trust review and the pin an install
/// would keep; writes nothing. An incompatible package is previewed, not refused.
async fn preview_plugin(
    State(st): State<AppState>,
    Json(source): Json<PluginSourceRequest>,
) -> Res<Json<PluginPreview>> {
    ensure_no_secret(&source)?;
    match fetch(&source, &st.plugin_clone_dir).await? {
        Ok((p, pin, _)) => {
            check_contributed(&st, &p.manifest.plugin_id, &p.contributed)?;
            Ok(Json(PluginPreview {
                pin: Some(pin),
                notice: Some(plugin_third_party_notice(&p.manifest, &p.review)),
                manifest: p.manifest,
                compatibility: p.compatibility,
                trust_review: p.review,
                review_hash: p.review_hash,
            }))
        }
        Err(u) if !is_unreadable(&u.incompatibility) => {
            let review = PluginTrustReview::default();
            Ok(Json(PluginPreview {
                manifest: u.manifest,
                compatibility: PluginCompatibility::Incompatible {
                    reason: u.incompatibility,
                },
                review_hash: trust_review_hash(&review),
                trust_review: review,
                pin: None,
                notice: None,
            }))
        }
        Err(u) => Err(unfit_refusal(*u)),
    }
}

fn is_unreadable(i: &PluginIncompatibility) -> bool {
    matches!(i, PluginIncompatibility::PackageUnreadable { .. })
}

/// 409 `notice_not_confirmed`: the request did not carry the hash of the notice as it is now.
fn notice_not_confirmed() -> ApiErr {
    let detail = "Read and confirm the plugin's third-party notice as it is now.";
    refused(
        StatusCode::CONFLICT,
        detail,
        PluginRefusal::NoticeNotConfirmed,
    )
}

fn incompatible(reason: PluginIncompatibility) -> ApiErr {
    let detail = "This plugin does not fit this app.";
    let refusal = PluginRefusal::Incompatible { reason };
    refused(StatusCode::UNPROCESSABLE_ENTITY, detail, refusal)
}

/// 422 naming the refused field, with the incompatibility as the plugin refusal.
fn unfit_refusal(u: Unfit) -> ApiErr {
    let field = FieldValidationError {
        field: u.field,
        code: u.code.to_owned(),
        message: u.reason.clone(),
    };
    let mut err = Spec002ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, u.reason, vec![field]);
    err.0.plugin_refusal = Some(Box::new(PluginRefusal::Incompatible {
        reason: u.incompatibility,
    }));
    ApiErr(err.into_response())
}

/// The install record of a package the user approved as it is now, off, with the hash of the
/// notice the user confirmed.
fn approved_record(
    p: &Package,
    pin: PluginPin,
    source_id: LibrarySourceId,
    confirmed_notice_hash: Option<Blake3Hash>,
) -> InstalledPluginRecord {
    InstalledPluginRecord {
        plugin_id: PluginId::new(p.manifest.plugin_id.clone()),
        source_id,
        version: p.manifest.version.clone(),
        pin,
        approval: PluginApproval::Approved {
            review: p.review.clone(),
            review_hash: p.review_hash.clone(),
            approved_at_utc_ms: now_utc_ms(),
        },
        app_enabled: false,
        previous_pin: None,
        manifest: Some(p.manifest.clone()),
        content_hash: Some(p.content_hash.clone()),
        confirmed_notice_hash,
        previous_confirmed_notice_hash: None,
        grants: None,
        project_grants: BTreeMap::new(),
    }
}

/// Installs the local plugin folder `dir` as the user approved it now (tests of the run path).
#[cfg(test)]
pub(crate) async fn install_approved(
    store: &LibraryConfigStore,
    dir: &Path,
    app_enabled: bool,
) -> Result<(), String> {
    let source = PluginSourceRequest::LocalFolder {
        path: dir.to_path_buf(),
    };
    let (p, pin, src) = match fetch(&source, &std::env::temp_dir()).await {
        Ok(Ok(fetched)) => fetched,
        Ok(Err(u)) => return Err(u.reason),
        Err(_) => return Err("the package cannot be read".to_owned()),
    };
    let notice = plugin_third_party_notice(&p.manifest, &p.review).notice_hash;
    let mut record = approved_record(&p, pin, src.id.clone(), Some(notice));
    record.app_enabled = app_enabled;
    match store.record_plugin_install(src, record) {
        Ok(true) => Ok(()),
        Ok(false) => Err("already installed".to_owned()),
        Err(e) => Err(e.to_string()),
    }
}

/// `POST /api/plugins/install`: records the approved plugin at the previewed pin, off.
async fn install_plugin(
    State(st): State<AppState>,
    Json(req): Json<InstallPluginRequest>,
) -> Res<(StatusCode, Json<PluginListEntry>)> {
    ensure_no_secret(&req)?;
    let (p, pin, source) = match fetch(&req.source, &st.plugin_clone_dir).await? {
        Ok(fetched) => fetched,
        Err(u) => return Err(unfit_refusal(*u)),
    };
    check_contributed(&st, &p.manifest.plugin_id, &p.contributed)?;
    if let PluginCompatibility::Incompatible { reason } = &p.compatibility {
        return Err(incompatible(reason.clone()));
    }
    let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
    if let Some(module) = &p.manifest.host_module {
        let names = |r: &&InstalledPluginRecord| {
            (r.manifest.as_ref()).and_then(|m| m.host_module.as_ref()) == Some(module)
        };
        if let Some(other) = cfg.installed_plugins.iter().flatten().find(names) {
            return Err(incompatible(PluginIncompatibility::HostModuleTaken {
                host_module: module.clone(),
                plugin_id: other.plugin_id.clone(),
            }));
        }
    }
    if p.review_hash != req.approved_review_hash || req.expected_pin.as_ref() != Some(&pin) {
        let detail = "The plugin or its files changed since the preview. Review it again.";
        return Err(refused(
            StatusCode::CONFLICT,
            detail,
            PluginRefusal::ReviewChanged,
        ));
    }
    let notice = plugin_third_party_notice(&p.manifest, &p.review).notice_hash;
    if req.confirmed_notice_hash.as_ref() != Some(&notice) {
        return Err(notice_not_confirmed());
    }
    let record = approved_record(&p, pin, source.id.clone(), Some(notice));
    let store = LibraryConfigStore::new(&st.data_dir);
    if !store.record_plugin_install(source, record.clone())? {
        let detail = "A plugin with this id is already installed.";
        let refusal = PluginRefusal::DuplicatePlugin;
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, detail, refusal));
    }
    if p.manifest
        .contributes
        .as_ref()
        .is_some_and(|c| !c.agent_switches.is_empty())
    {
        reindex(&st).await?;
    }
    Ok((StatusCode::CREATED, Json(entry(p, Some(record), false))))
}

/// The canonical root of a known project, else 404.
async fn known_project(st: &AppState, workspace: &Path) -> Result<PathBuf, Spec002ApiError> {
    let root = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let known = st.db.list_workspaces().await?;
    if !known.iter().any(|w| w.root_path == root) {
        let msg = format!("No project at '{}'", root.display());
        return Err(DaemonError::NotFound(msg).into());
    }
    Ok(root)
}

/// Changes a known project's `.prometheon/settings.json` through the one settings-file writer,
/// with the project's store open for writing.
pub(crate) async fn edit_project_settings(
    st: &AppState,
    workspace: &Path,
    edit: impl FnOnce(&mut ProjectSettingsFile),
) -> Result<(), Spec002ApiError> {
    let root = known_project(st, workspace).await?;
    let ws = open_project_store_for_write(st, &root).await?;
    crate::stored_files::update_project_settings_file(&ws, |ps| {
        edit(ps);
        Ok(())
    })
    .await?;
    Ok(())
}

fn project_override<'a>(ps: &'a mut ProjectSettingsFile, id: &str) -> &'a mut PluginOverride {
    let map = ps.plugins.get_or_insert_with(BTreeMap::new);
    map.entry(PluginId::new(id)).or_default()
}

/// Whether `id` has an install record.
pub(crate) fn is_installed(st: &AppState, id: &str) -> Result<bool, Spec002ApiError> {
    let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
    Ok(cfg
        .installed_plugins
        .iter()
        .flatten()
        .any(|p| p.plugin_id.as_str() == id))
}

/// A plugin id is one plain path segment.
fn check_id(id: &str) -> Result<(), Spec002ApiError> {
    let ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    if id.is_empty() || matches!(id, "." | "..") || !id.bytes().all(ok) {
        let field = FieldValidationError {
            field: "plugin_id".to_owned(),
            code: "bad_plugin_id".to_owned(),
            message: "Bad plugin id.".to_owned(),
        };
        return Err(field.into());
    }
    Ok(())
}

/// 404 when `id` is not installed; 409 with the reason unless the plugin, as its files are now
/// for `scope`, is listed Off or On.
pub(crate) async fn ensure_can_turn_on(
    st: &AppState,
    id: &str,
    scope: &PluginEnablementScope,
) -> Result<(), Spec002ApiError> {
    let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
    let Some(record) = (cfg.installed_plugins.iter().flatten())
        .find(|p| p.plugin_id.as_str() == id)
        .cloned()
    else {
        return Err(DaemonError::NotFound(format!("Plugin '{id}' is not installed")).into());
    };
    let (roots, missing_is_drift) = match scope {
        PluginEnablementScope::App => {
            let known = st.db.list_workspaces().await?;
            (known.into_iter().map(|w| w.root_path).collect(), false)
        }
        PluginEnablementScope::Project { workspace } => {
            (vec![known_project(st, workspace).await?], true)
        }
    };
    let listed = tokio::task::spawn_blocking(move || {
        installed_entry(record, &cfg, &roots, missing_is_drift)
    });
    let e = listed
        .await
        .map_err(|e| DaemonError::Internal(e.to_string()))?;
    let refusal = match (e.state, e.compatibility) {
        (PluginState::Off | PluginState::On, _) => return Ok(()),
        (PluginState::Incompatible, PluginCompatibility::Incompatible { reason }) => {
            PluginRefusal::Incompatible { reason }
        }
        (
            PluginState::NeedsApproval | PluginState::Incompatible,
            PluginCompatibility::Compatible | PluginCompatibility::Incompatible { .. },
        ) => PluginRefusal::NotApproved,
    };
    let detail = e
        .state_reason
        .unwrap_or_else(|| "approve the plugin first".to_owned());
    let mut err = Spec002ApiError::new(StatusCode::CONFLICT, detail, vec![]);
    err.0.plugin_refusal = Some(Box::new(refusal));
    Err(err)
}

/// Turns an installed plugin on or off for the app (its record) or one project (its settings
/// file); `None` clears the project's choice. Turning on needs the plugin Off or On in the list.
/// Turning a Git plugin on makes its copy in the project, or (app scope) in every known project
/// where it is now on; returns the projects where that failed.
pub(crate) async fn set_plugin_enablement(
    st: &AppState,
    id: &str,
    req: &SetPluginEnablementRequest,
) -> Result<Vec<PluginCopyFailure>, Spec002ApiError> {
    check_id(id)?;
    // Turning a Git plugin on for a project fetches its files there first; the check below then
    // reads that copy (HEAD at the pin, the approved hash) and refuses with why it is not.
    let mut fetch_failed = None;
    if let (Some(true), PluginEnablementScope::Project { workspace }) = (req.enabled, &req.scope) {
        let root = known_project(st, workspace).await?;
        let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
        let (record, src) = installed_plugin(&cfg, id)?;
        if let Some(src) = src.filter(|s| s.kind == LibrarySourceKind::GitHub) {
            match fetch_project_copy(st, &record, &src, &root).await {
                Ok(()) => {}
                Err(CopyError {
                    detail,
                    refusal: Some(refusal),
                }) => {
                    let mut err = Spec002ApiError::new(StatusCode::CONFLICT, detail, vec![]);
                    err.0.plugin_refusal = Some(Box::new(refusal));
                    return Err(err);
                }
                Err(e) => fetch_failed = Some(e.detail),
            }
        }
    }
    if req.enabled == Some(true)
        && let Err(mut err) = ensure_can_turn_on(st, id, &req.scope).await
    {
        if let Some(why) = fetch_failed {
            err.0.detail = format!("The plugin's files cannot be used in this project: {why}");
        }
        return Err(err);
    }
    match &req.scope {
        PluginEnablementScope::App => {
            let on = req.enabled == Some(true);
            if !on {
                let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
                let (record, _) = installed_plugin(&cfg, id)?;
                let ids = live_ids(&st.data_dir, record.manifest.as_ref(), None);
                ensure_unused(st, id, ids, false).await?;
            }
            let found = LibraryConfigStore::new(&st.data_dir).mutate(|c| {
                let list = c.installed_plugins.iter_mut().flatten();
                match list.into_iter().find(|p| p.plugin_id.as_str() == id) {
                    Some(p) => {
                        p.app_enabled = on;
                        (true, true)
                    }
                    None => (false, false),
                }
            })?;
            if !found {
                return Err(
                    DaemonError::NotFound(format!("Plugin '{id}' is not installed")).into(),
                );
            }
            reindex(st).await?;
            if !on {
                return Ok(vec![]);
            }
            let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
            let (record, _) = installed_plugin(&cfg, id)?;
            sync_project_copies(st, &record).await
        }
        PluginEnablementScope::Project { workspace } => {
            edit_project_settings(st, workspace, |ps| {
                project_override(ps, id).enabled = req.enabled;
            })
            .await?;
            Ok(vec![])
        }
    }
}

/// Why a project's copy of a Git plugin's files could not be made: in words, and with the
/// refusal code when it is a precise one (a symlinked workspace folder).
#[derive(Debug)]
struct CopyError {
    detail: String,
    refusal: Option<PluginRefusal>,
}

impl CopyError {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            refusal: None,
        }
    }

    fn symlinked() -> Self {
        Self {
            detail: "A workspace's .prometheon folder or one inside it is a symlink: nothing is fetched there.".to_owned(),
            refusal: Some(PluginRefusal::SymlinkedWorkspaceFolder),
        }
    }
}

/// One copy fetch at a time per project and plugin.
type CopyLocks =
    std::collections::HashMap<(PathBuf, PluginId), std::sync::Arc<tokio::sync::Mutex<()>>>;
static COPY_LOCKS: std::sync::LazyLock<std::sync::Mutex<CopyLocks>> =
    std::sync::LazyLock::new(Default::default);

fn copy_lock(root: &Path, id: &PluginId) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    let mut locks = COPY_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = (root.to_path_buf(), id.clone());
    std::sync::Arc::clone(locks.entry(key).or_default())
}

/// Pure over the file system's answers. Whether `dir` is a real folder (never a link); `Ok(false)`
/// when nothing is there.
fn real_dir(dir: &Path) -> Result<bool, CopyError> {
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => Ok(true),
        Ok(m) if m.file_type().is_symlink() => Err(CopyError::symlinked()),
        Ok(_) => Err(CopyError::new(format!(
            "'{}' is not a folder.",
            dir.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(CopyError::new(e.to_string())),
    }
}

/// Makes the project's copy of a Git plugin's files at the approved pin
/// (`<workspace>/.prometheon/library/<source>/`), one fetch at a time per project and plugin and
/// under the project's write lock. A copy that the project's plugin list already shows Off or On
/// is kept. Otherwise Git never runs inside the existing copy: the pinned commit is fetched fresh
/// into `library/.tmp-<id>` (hooks off, no configuration from the environment), its HEAD and
/// content hash are checked there, and it is renamed over the old copy. The old copy is deleted
/// only when it is the project's own real folder with a real `.git` folder; anything else there
/// (a plain folder, a `.git` file pointing elsewhere, a link) is refused and nothing is deleted.
/// `.prometheon` and `.prometheon/library` must be real folders. The temporary folder is removed
/// on any failure.
async fn fetch_project_copy(
    st: &AppState,
    record: &InstalledPluginRecord,
    src: &LibrarySourceRecord,
    root: &Path,
) -> Result<(), CopyError> {
    let lock = copy_lock(root, &record.plugin_id);
    let _one = lock.lock().await;
    let _store =
        (open_project_store_for_write(st, root).await).map_err(|e| CopyError::new(e.0.detail))?;
    let cfg = (LibraryConfigStore::new(&st.data_dir).load())
        .map_err(|e| CopyError::new(e.to_string()))?;
    let listed = |cfg: LibrarySourcesConfigFile| {
        let (record, roots) = (record.clone(), [root.to_path_buf()]);
        tokio::task::spawn_blocking(move || installed_entry(record, &cfg, &roots, true))
    };
    let paths = WorkspacePaths::of(root);
    let dest =
        (paths.library_source_dir(&src.id)).ok_or_else(|| CopyError::new("Bad source id."))?;
    let library = dest
        .parent()
        .ok_or_else(|| CopyError::new("Bad source id."))?
        .to_path_buf();
    if !real_dir(&paths.root)? {
        return Err(CopyError::new("The project has no .prometheon folder."));
    }
    if !real_dir(&library)? {
        tokio::fs::create_dir(&library)
            .await
            .map_err(|e| CopyError::new(e.to_string()))?;
    }
    let dest_is_dir = real_dir(&dest)?;
    let own_git = dest_is_dir && real_dir(&dest.join(".git")).unwrap_or(false);
    if dest_is_dir && !own_git {
        return Err(CopyError::new(FILES_CHANGED));
    }
    if own_git {
        let e = listed(cfg.clone())
            .await
            .map_err(|e| CopyError::new(e.to_string()))?;
        if matches!(e.state, PluginState::Off | PluginState::On) {
            return Ok(());
        }
    }
    let tmp = library.join(format!(".tmp-{}", uuid::Uuid::new_v4().simple()));
    let made = make_copy(record, src, &tmp, &dest, own_git).await;
    if made.is_err() {
        let _ = tokio::fs::remove_dir_all(&tmp).await;
    }
    made?;
    let e = listed(cfg)
        .await
        .map_err(|e| CopyError::new(e.to_string()))?;
    match e.state {
        PluginState::Off | PluginState::On => Ok(()),
        PluginState::NeedsApproval | PluginState::Incompatible => {
            Err(CopyError::new(e.state_reason.unwrap_or_else(|| {
                "its files are not the approved ones".to_owned()
            })))
        }
    }
}

/// Fetches the pin into `tmp`, checks it there and renames it over `dest` (moving an `old` copy
/// of our own aside and deleting it).
async fn make_copy(
    record: &InstalledPluginRecord,
    src: &LibrarySourceRecord,
    tmp: &Path,
    dest: &Path,
    old: bool,
) -> Result<(), CopyError> {
    let err = |e: DaemonError| CopyError::new(e.to_string());
    fetch_pinned_source(src, tmp).await.map_err(err)?;
    let (dir, rec) = (tmp.to_path_buf(), record.clone());
    let checked = tokio::task::spawn_blocking(move || {
        let head = git_head(&dir).map(|commit| PluginPin::Commit { commit });
        let package = inspect(&dir).map_err(|u| u.reason)?;
        let same = head.as_ref() == Some(&rec.pin)
            && rec.content_hash.as_ref() == Some(&package.content_hash);
        if same {
            Ok(())
        } else {
            Err(FILES_CHANGED.to_owned())
        }
    });
    let checked = checked.await.map_err(|e| CopyError::new(e.to_string()))?;
    checked.map_err(CopyError::new)?;
    let io = |e: std::io::Error| CopyError::new(e.to_string());
    if old {
        let aside = tmp.with_file_name(format!(".old-{}", uuid::Uuid::new_v4().simple()));
        tokio::fs::rename(dest, &aside).await.map_err(io)?;
        if let Err(e) = tokio::fs::rename(tmp, dest).await {
            let _ = tokio::fs::rename(&aside, dest).await;
            return Err(io(e));
        }
        let _ = tokio::fs::remove_dir_all(&aside).await;
    } else {
        tokio::fs::rename(tmp, dest).await.map_err(io)?;
    }
    Ok(())
}

/// Makes the copy of a Git plugin's files at its pin in every known project where the plugin
/// is on (its project setting, else the app's) or that already has a copy: after an update, a
/// roll back or an app-level turn-on. A project whose copy exists while a run or a call holds
/// the plugin is left as it is. Returns each project where the copy is not made, with why; none
/// is skipped in silence.
pub(crate) async fn sync_project_copies(
    st: &AppState,
    record: &InstalledPluginRecord,
) -> Result<Vec<PluginCopyFailure>, Spec002ApiError> {
    let workspaces = st.db.list_workspaces().await?;
    let roots: Vec<PathBuf> = workspaces.into_iter().map(|w| w.root_path).collect();
    sync_copies_in(st, record, &roots).await
}

/// [`sync_project_copies`] over `roots`.
async fn sync_copies_in(
    st: &AppState,
    record: &InstalledPluginRecord,
    roots: &[PathBuf],
) -> Result<Vec<PluginCopyFailure>, Spec002ApiError> {
    let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
    let src = (cfg.sources.iter()).find(|s| s.id == record.source_id);
    let Some(src) = src.filter(|s| s.kind == LibrarySourceKind::GitHub).cloned() else {
        return Ok(vec![]);
    };
    let pid = record.plugin_id.clone();
    let mut failures = Vec::new();
    for root in roots {
        let paths = WorkspacePaths::of(root);
        let has_copy = (paths.library_source_dir(&src.id))
            .is_some_and(|d| std::fs::symlink_metadata(d).is_ok());
        let raw = std::fs::read_to_string(&paths.settings_file).ok();
        let ps: Option<ProjectSettingsFile> = raw.and_then(|r| serde_json::from_str(&r).ok());
        let project = (ps.as_ref()).and_then(|ps| ps.plugins.as_ref()?.get(&pid)?.enabled);
        let on = project.unwrap_or(record.app_enabled);
        if !has_copy && !on {
            continue;
        }
        let failed = |detail: String| PluginCopyFailure {
            workspace: root.clone(),
            detail,
        };
        if has_copy && st.tool_service.plugin_inflight.is_held(&pid) {
            failures.push(failed("in use by a run".to_owned()));
            continue;
        }
        if let Err(e) = fetch_project_copy(st, record, &src, root).await {
            failures.push(failed(e.detail));
        }
    }
    Ok(failures)
}

/// A project was added or linked: makes the copies of the Git plugins on at app level there,
/// best effort (a failure is logged; turning the plugin on again or updating it retries).
pub(crate) async fn sync_copies_for_new_project(st: &AppState, root: &Path) {
    let Ok(cfg) = LibraryConfigStore::new(&st.data_dir).load() else {
        return;
    };
    let on = (cfg.installed_plugins.iter().flatten()).filter(|r| r.app_enabled);
    for record in on {
        match sync_copies_in(st, record, &[root.to_path_buf()]).await {
            Ok(failures) => {
                for f in failures {
                    tracing::warn!(plugin = %record.plugin_id, workspace = %f.workspace.display(), detail = %f.detail, "plugin copy not made");
                }
            }
            Err(e) => {
                tracing::warn!(plugin = %record.plugin_id, error = %e.0.detail, "plugin copies not synced")
            }
        }
    }
}

/// The settings schema of an installed plugin (its reviewed manifest) or a bundled one.
fn settings_schema(st: &AppState, id: &str) -> Result<Vec<PluginSettingField>, Spec002ApiError> {
    let store = LibraryConfigStore::new(&st.data_dir);
    let cfg = store.load()?;
    let installed = cfg.installed_plugins.iter().flatten();
    let reviewed = installed
        .filter(|p| p.plugin_id.as_str() == id)
        .find_map(|p| p.manifest.clone());
    let bundled = || {
        let read = |d: PathBuf| std::fs::read_to_string(d.join(MANIFEST_FILE)).ok();
        (store.discover_builtin_plugin_sources().into_iter())
            .filter_map(|(_, dir)| validate_plugin_manifest(&read(dir)?).ok())
            .find(|m| m.plugin_id == id)
    };
    let manifest = reviewed.or_else(bundled);
    let msg = || DaemonError::NotFound(format!("Plugin '{id}' not found"));
    Ok(manifest.ok_or_else(msg)?.settings_schema)
}

/// Replaces a plugin's settings at one scope after checking every value against the schema and
/// the secret scan. A project's legacy `plugin_settings` entry for the plugin is replaced too.
pub(crate) async fn set_plugin_settings(
    st: &AppState,
    id: &str,
    req: SetPluginSettingsRequest,
) -> Result<(), Spec002ApiError> {
    check_id(id)?;
    ensure_no_secret(&req)?;
    let scope = match &req.scope {
        PluginEnablementScope::App => PluginSettingScope::App,
        PluginEnablementScope::Project { .. } => PluginSettingScope::Project,
    };
    let bad = invalid_plugin_settings(&settings_schema(st, id)?, scope, &req.settings);
    if !bad.is_empty() {
        let fields = bad.into_iter().map(|key| FieldValidationError {
            message: format!(
                "'{key}' is not a setting of this plugin at this scope, or not a valid value."
            ),
            field: format!("settings.{key}"),
            code: "invalid_setting".to_owned(),
        });
        return Err(DaemonError::FieldValidation(fields.collect()).into());
    }
    match req.scope {
        PluginEnablementScope::App => {
            let value = Value::Object(req.settings.into_iter().collect());
            LibraryConfigStore::new(&st.data_dir).set_plugin_settings(id, value)?;
            Ok(())
        }
        PluginEnablementScope::Project { workspace } => {
            edit_project_settings(st, &workspace, |ps| {
                ps.plugin_settings.remove(id);
                project_override(ps, id).settings = Some(req.settings);
            })
            .await
        }
    }
}

fn spec_err(e: Spec002ApiError) -> ApiErr {
    ApiErr(e.into_response())
}

/// `PUT /api/plugins/{id}/enablement`.
async fn put_enablement(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<SetPluginEnablementRequest>,
) -> Res<Response> {
    let failures = set_plugin_enablement(&st, &id, &req)
        .await
        .map_err(spec_err)?;
    if failures.is_empty() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    // An app-level turn-on that could not make a Git plugin's copy in some projects says where.
    let body = PluginEnablementResult {
        copy_failures: Some(failures),
    };
    Ok((StatusCode::OK, Json(body)).into_response())
}

/// `PUT /api/plugins/{id}/settings`.
async fn put_settings(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<SetPluginSettingsRequest>,
) -> Res<StatusCode> {
    set_plugin_settings(&st, &id, req).await.map_err(spec_err)?;
    Ok(StatusCode::NO_CONTENT)
}

fn api(e: impl Into<Spec002ApiError>) -> ApiErr {
    spec_err(e.into())
}

#[derive(serde::Deserialize)]
struct GrantsQuery {
    #[serde(default)]
    project_id: Option<ProjectId>,
}

/// 404 unless the app lists the project `id` (a removed project is not listed).
async fn listed_project(st: &AppState, id: &ProjectId) -> Res<()> {
    let known = st.db.list_workspaces().await.map_err(api)?;
    if known.iter().any(|w| &w.id == id) {
        return Ok(());
    }
    Err(api(DaemonError::NotFound(format!("No project '{id}'"))))
}

/// `GET /api/plugins/{id}/grants?project_id=<id>`: the grants the plugin asks for, the answers
/// kept on its install record and what holds. Reads only.
async fn get_grants(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<GrantsQuery>,
) -> Res<Json<PluginGrantsView>> {
    check_id(&id).map_err(spec_err)?;
    if let Some(project) = &q.project_id {
        listed_project(&st, project).await?;
    }
    let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
    let (record, _) = installed_plugin(&cfg, &id).map_err(spec_err)?;
    let requested = record_requested_grants(&record);
    let view = plugin_grants_view(requested, Some(&record), q.project_id.as_ref());
    Ok(Json(view))
}

/// `PUT /api/plugins/{id}/grants`: replaces one scope's answers on the plugin's install record,
/// the only place an answer is kept. A project is named by its id: a body naming a folder does
/// not fit and is refused. A grant the manifest does not ask for is refused.
async fn put_grants(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Res<Json<PluginGrantsView>> {
    check_id(&id).map_err(spec_err)?;
    let req: SetPluginGrantsRequest = serde_json::from_slice(&body).map_err(|e| {
        let message = format!("The answers do not fit: {e}");
        field_err("body", "invalid_body", message)
    })?;
    let mut seen = BTreeSet::new();
    if let Some(i) = req.grants.iter().position(|a| !seen.insert(a.grant)) {
        let message = "Each grant is answered once.";
        return Err(field_err(
            format!("grants[{i}]"),
            "duplicate_grant",
            message,
        ));
    }
    let project = match &req.scope {
        PluginGrantScope::App => None,
        PluginGrantScope::Project { project_id } => {
            listed_project(&st, project_id).await?;
            Some(project_id)
        }
    };
    let store = LibraryConfigStore::new(&st.data_dir);
    match store.set_plugin_grants(&PluginId::new(id.as_str()), &req.scope, &req.grants)? {
        GrantsWrite::Written(record) => {
            let requested = record_requested_grants(&record);
            Ok(Json(plugin_grants_view(requested, Some(&record), project)))
        }
        GrantsWrite::NotRequested(grant) => {
            let detail = format!("The plugin does not ask for {grant}, so it takes no answer.");
            let refusal = PluginRefusal::GrantNotRequested { grant };
            Err(refused(StatusCode::UNPROCESSABLE_ENTITY, &detail, refusal))
        }
        GrantsWrite::NotInstalled => {
            let detail = format!("Plugin '{id}' is not installed");
            Err(api(DaemonError::NotFound(detail)))
        }
    }
}

/// The install record of `id` and its source (missing when the registry lost it), else 404.
fn installed_plugin(
    cfg: &LibrarySourcesConfigFile,
    id: &str,
) -> Result<(InstalledPluginRecord, Option<LibrarySourceRecord>), Spec002ApiError> {
    let record = (cfg.installed_plugins.iter().flatten()).find(|p| p.plugin_id.as_str() == id);
    let Some(record) = record.cloned() else {
        return Err(DaemonError::NotFound(format!("Plugin '{id}' is not installed")).into());
    };
    let source = cfg
        .sources
        .iter()
        .find(|s| s.id == record.source_id)
        .cloned();
    Ok((record, source))
}

/// Where an installed plugin's package is read again: a Git plugin at `git_ref`.
fn source_request(
    src: Option<&LibrarySourceRecord>,
    git_ref: Option<String>,
) -> Res<PluginSourceRequest> {
    let missing = "The plugin's source is missing from library-sources.json.";
    let src = src.ok_or_else(|| DaemonError::Unprocessable(missing.to_owned()))?;
    let url = src.location.clone();
    Ok(match src.kind {
        LibrarySourceKind::GitHub => PluginSourceRequest::Git { url, git_ref },
        LibrarySourceKind::LocalFolder
        | LibrarySourceKind::BuiltinPlugin
        | LibrarySourceKind::LocalMcp => PluginSourceRequest::LocalFolder { path: url.into() },
    })
}

/// Moves the installed plugin to the package `p` at `pin`, approved as it is now with the notice
/// `confirmed`, on or off as before, keeping the pin it leaves and that version's confirmed
/// notice for a roll back, and the answers to the grants the new version still asks for. 409
/// when the record moved meanwhile.
fn switch(
    store: &LibraryConfigStore,
    from: &InstalledPluginRecord,
    p: &Package,
    pin: PluginPin,
    confirmed: Option<Blake3Hash>,
) -> Res<InstalledPluginRecord> {
    let commit = match &pin {
        PluginPin::Commit { commit } => Some(commit.clone()),
        PluginPin::ContentHash { .. } => None,
    };
    // The confirmed notice goes with the pin it belongs to.
    let (previous_pin, previous_notice) = if pin == from.pin {
        let notice = from.previous_confirmed_notice_hash.clone();
        (from.previous_pin.clone(), notice)
    } else {
        (Some(from.pin.clone()), from.confirmed_notice_hash.clone())
    };
    let mut next = approved_record(p, pin, from.source_id.clone(), confirmed);
    next.previous_pin = previous_pin;
    next.previous_confirmed_notice_hash = previous_notice;
    let requested = requested_host_grants(&p.manifest);
    let saved = store.mutate(|c| {
        let mut list = c.installed_plugins.iter_mut().flatten();
        let Some(slot) = list.find(|r| r.plugin_id == from.plugin_id && r.pin == from.pin) else {
            return (false, false);
        };
        next.app_enabled = slot.app_enabled;
        (next.grants, next.project_grants) =
            (slot.grants.take(), std::mem::take(&mut slot.project_grants));
        keep_requested_grants(&mut next, &requested);
        *slot = next.clone();
        let sources = c.sources.iter_mut().filter(|s| s.id == next.source_id);
        sources.for_each(|s| s.pinned_commit.clone_from(&commit));
        (true, true)
    })?;
    if !saved {
        let detail = "The plugin changed meanwhile. Look at it again.";
        return Err(refused(
            StatusCode::CONFLICT,
            detail,
            PluginRefusal::ReviewChanged,
        ));
    }
    Ok(next)
}

/// `POST /api/plugins/{id}/update`: reads the plugin's source again (the only call that reaches
/// a Git plugin's remote, and only when the user asks) and shows what changed against the approved
/// review. `apply` moves to that version only with the review hash and pin the preview showed
/// (else 409); an incompatible version is refused and the old one stays.
async fn update_plugin(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdatePluginRequest>,
) -> Res<Response> {
    check_id(&id).map_err(spec_err)?;
    let store = LibraryConfigStore::new(&st.data_dir);
    let (record, src) = installed_plugin(&store.load()?, &id).map_err(spec_err)?;
    let source = source_request(src.as_ref(), src.as_ref().and_then(|s| s.git_ref.clone()))?;
    let (p, pin, _) = match fetch(&source, &st.plugin_clone_dir).await? {
        Ok(fetched) => fetched,
        Err(u) => return Err(unfit_refusal(*u)),
    };
    if p.manifest.plugin_id != id {
        let msg = "The new version has another plugin id.";
        return Err(field_err("manifest.plugin_id", "plugin_id_changed", msg));
    }
    check_contributed(&st, &id, &p.contributed)?;
    let approved = match &record.approval {
        PluginApproval::Approved { review, .. } => review.clone(),
        PluginApproval::Pending => PluginTrustReview::default(),
    };
    let diff = diff_trust_reviews(&approved, &p.review);
    // Every version is a notice of its own: one that differs from the confirmed one is shown and
    // must be confirmed again.
    let notice = plugin_third_party_notice(&p.manifest, &p.review);
    let notice_current = record.confirmed_notice_hash.as_ref() == Some(&notice.notice_hash);
    if !req.apply {
        let preview = PluginUpdatePreview {
            from_version: record.version,
            to_version: p.manifest.version,
            from_pin: record.pin,
            to_pin: pin,
            diff,
            compatibility: p.compatibility,
            review_hash: Some(p.review_hash),
            notice: (!notice_current).then_some(notice),
        };
        return Ok(Json(preview).into_response());
    }
    if let PluginCompatibility::Incompatible { reason } = &p.compatibility {
        return Err(incompatible(reason.clone()));
    }
    let Some(hash) = &req.approved_review_hash else {
        let detail = "Approve the review of this version first.";
        return Err(refused(
            StatusCode::CONFLICT,
            detail,
            PluginRefusal::NotApproved,
        ));
    };
    if *hash != p.review_hash || req.expected_pin.as_ref() != Some(&pin) {
        let detail = "The plugin changed since the update was shown. Review it again.";
        return Err(refused(
            StatusCode::CONFLICT,
            detail,
            PluginRefusal::ReviewChanged,
        ));
    }
    // A hash that is sent must be the notice as it is now, even when it did not change.
    let confirmed = match &req.confirmed_notice_hash {
        Some(hash) => *hash == notice.notice_hash,
        None => notice_current,
    };
    if !confirmed {
        return Err(notice_not_confirmed());
    }
    let current = matches!(&record.approval,
        PluginApproval::Approved { review_hash, .. } if *review_hash == p.review_hash);
    if current && notice_current && pin == record.pin {
        return Ok(Json(entry(p, Some(record), false)).into_response());
    }
    let gone = live_ids(&st.data_dir, record.manifest.as_ref(), Some(&p.manifest));
    ensure_unused(&st, &id, gone, false)
        .await
        .map_err(spec_err)?;
    let next = switch(&store, &record, &p, pin, Some(notice.notice_hash))?;
    reindex(&st).await?;
    let failures = sync_project_copies(&st, &next).await.map_err(spec_err)?;
    let mut e = entry(p, Some(next), false);
    e.copy_failures = (!failures.is_empty()).then_some(failures);
    Ok(Json(e).into_response())
}

/// `POST /api/plugins/{id}/rollback`: back to the pin before the last update, approved again only
/// when that pin still reads to the same files (a local folder holding them again, a Git commit);
/// else 409.
async fn rollback_plugin(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Res<Json<PluginListEntry>> {
    check_id(&id).map_err(spec_err)?;
    let store = LibraryConfigStore::new(&st.data_dir);
    let (record, src) = installed_plugin(&store.load()?, &id).map_err(spec_err)?;
    let Some(previous) = record.previous_pin.clone() else {
        let detail = "There is no earlier version to roll back to.";
        let refusal = PluginRefusal::NoEarlierVersion;
        return Err(refused(StatusCode::CONFLICT, detail, refusal));
    };
    let commit = match &previous {
        PluginPin::Commit { commit } => Some(commit.clone()),
        PluginPin::ContentHash { .. } => None,
    };
    let source = source_request(src.as_ref(), commit)?;
    let p = match fetch(&source, &st.plugin_clone_dir).await? {
        Ok((p, pin, _)) if pin == previous && p.manifest.plugin_id == id => p,
        Ok(_) | Err(_) => {
            let detail = "The earlier version's files are not there any more.";
            return Err(refused(
                StatusCode::CONFLICT,
                detail,
                PluginRefusal::ReviewChanged,
            ));
        }
    };
    if let PluginCompatibility::Incompatible { reason } = &p.compatibility {
        return Err(incompatible(reason.clone()));
    }
    check_contributed(&st, &id, &p.contributed)?;
    let gone = live_ids(&st.data_dir, record.manifest.as_ref(), Some(&p.manifest));
    ensure_unused(&st, &id, gone, false)
        .await
        .map_err(spec_err)?;
    // Only a notice the user confirmed counts: the earlier version's, when the record kept it
    // and it is that version's notice. Otherwise (a version installed before the notice
    // existed) the version left keeps its hash, and the earlier one waits for the user.
    let notice = plugin_third_party_notice(&p.manifest, &p.review).notice_hash;
    let confirmed = match &record.previous_confirmed_notice_hash {
        Some(hash) if *hash == notice => Some(notice),
        Some(_) | None => record.confirmed_notice_hash.clone(),
    };
    let next = switch(&store, &record, &p, previous, confirmed)?;
    reindex(&st).await?;
    let failures = sync_project_copies(&st, &next).await.map_err(spec_err)?;
    let mut e = entry(p, Some(next), false);
    e.copy_failures = (!failures.is_empty()).then_some(failures);
    Ok(Json(e))
}

/// The plugin's data folder in `root`, and whether it is the workspace's own: neither
/// `.prometheon` nor its `plugins` folder is a symlink.
fn data_dir(root: &Path, id: &str) -> Option<(PathBuf, bool)> {
    let paths = WorkspacePaths::of(root);
    let dir = paths.plugin_data_dir(id)?;
    Some((dir.clone(), own_folder(&paths, &dir)))
}

/// Whether `dir`, a folder of `.prometheon/<kind>/`, is the workspace's own: neither
/// `.prometheon` nor its `<kind>` folder is a symlink.
fn own_folder(paths: &WorkspacePaths, dir: &Path) -> bool {
    let link = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    !link(&paths.root) && !dir.parent().is_some_and(link)
}

/// Bytes under `path` by metadata, never following a symlink.
fn size_of(path: &Path, depth: usize) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() || depth > MAX_DEPTH {
        return meta.len();
    }
    let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
    entries.map(|e| size_of(&e.path(), depth + 1)).sum()
}

/// `GET /api/plugins/{id}/data-usage`: the size of the plugin's data folder in each known
/// workspace. Reads only.
async fn data_usage(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Res<Json<Vec<PluginDataUsage>>> {
    check_id(&id).map_err(spec_err)?;
    let workspaces = st.db.list_workspaces().await.map_err(api)?;
    let usage = tokio::task::spawn_blocking(move || {
        let bytes = |root: &Path| match data_dir(root, &id) {
            Some((dir, true)) => size_of(&dir, 0),
            Some((_, false)) | None => 0,
        };
        let usage = workspaces.into_iter().map(|w| PluginDataUsage {
            bytes: bytes(&w.root_path),
            workspace: w.root_path,
        });
        usage.collect()
    });
    Ok(Json(
        usage
            .await
            .map_err(|e| DaemonError::Internal(e.to_string()))?,
    ))
}

/// What still uses a plugin, as [`plugin_users`] finds it.
#[derive(Default)]
struct PluginUsers {
    /// Agents whose file attaches the plugin.
    attached: Vec<AgentId>,
    /// Its contributed agents that something names.
    named: BTreeSet<AgentId>,
    flows: Vec<FlowId>,
    sessions: Vec<PluginSessionUse>,
    session_templates: Vec<String>,
}

/// The flows, flow templates and project flow bindings that name one of `defined` (the plugin's
/// contributed agents), the project flow bindings to one of `own_flows` (its contributed flows),
/// the session templates (the user's and other plugins') and unfinished sessions that name one
/// of either; with `attach` also the agents whose file attaches the plugin and the flows whose
/// nodes attach it or use those agents. Reads only: workspace stores are opened read-only, and
/// one that cannot be read answers 409 `project_unavailable` (a check never skips one).
async fn plugin_users(
    st: &AppState,
    id: &str,
    defined: &[AgentId],
    own_flows: &[FlowId],
    attach: bool,
) -> Result<PluginUsers, Spec002ApiError> {
    let pid = PluginId::new(id);
    let attaches = |m: Option<&BTreeMap<PluginId, PluginOverride>>| {
        attach && m.is_some_and(|m| m.contains_key(&pid))
    };
    let mut u = PluginUsers::default();
    let mut agents = st.db.list_agents().await?;
    let mut bindings = Vec::new();
    for w in st.db.list_workspaces().await? {
        match st.workspaces.lookup(&w.root_path).await? {
            WorkspaceLookup::Open(ws) => {
                agents.extend(ws.db().list_project_agents(&w.id).await?);
                bindings.extend(ws.db().get_project_flow_bindings(&w.id).await?);
                for s in ws.db().list_sessions(None).await? {
                    let snapshot = s.launch_snapshot.iter().flat_map(|l| &l.flow.agents);
                    let hits = snapshot.filter_map(|a| a.agent_id.clone());
                    let hits: Vec<AgentId> = hits.filter(|a| defined.contains(a)).collect();
                    let names_flow = s.flow_id.as_ref().is_some_and(|f| own_flows.contains(f));
                    if s.finished_by_user_at_utc_ms.is_none() && (names_flow || !hits.is_empty()) {
                        u.named.extend(hits);
                        let (workspace, session_id) = (w.root_path.clone(), s.id);
                        let title = s.title;
                        u.sessions.push(PluginSessionUse {
                            workspace,
                            session_id,
                            title,
                        });
                    }
                }
            }
            WorkspaceLookup::Uninitialized(_) => {}
            WorkspaceLookup::Outdated(_) | WorkspaceLookup::Unavailable(_) => {
                let detail = format!(
                    "The project at '{}' cannot be checked for this plugin; open it first.",
                    w.root_path.display()
                );
                let mut err = Spec002ApiError::new(StatusCode::CONFLICT, detail, vec![]);
                err.0.plugin_refusal = Some(Box::new(PluginRefusal::ProjectUnavailable {
                    workspace: w.root_path.clone(),
                }));
                return Err(err);
            }
        }
    }
    u.attached = (agents.into_iter())
        .filter(|a| attaches(a.ui_meta.as_ref().and_then(|m| m.plugins.as_ref())))
        .map(|a| a.id)
        .collect();
    // Whether `agent` is one this check counts, noting the contributed ones it names.
    let mut uses_agent = |a: &AgentId| {
        let ours = defined.contains(a);
        if ours {
            u.named.insert(a.clone());
        }
        ours || u.attached.contains(a)
    };
    let mut uses = |g: &FlowGraph| {
        let mut hit = false;
        for n in &g.nodes {
            if let NodeKind::Agent {
                agent_id,
                overrides,
                ..
            } = &n.kind
            {
                hit |= attaches(overrides.as_ref().and_then(|o| o.plugins.as_ref()));
                hit |= agent_id.as_ref().is_some_and(&mut uses_agent);
            }
        }
        hit
    };
    let mut graphs = Vec::new();
    for f in st.db.list_flows().await? {
        graphs.extend(st.db.get_flow(&f.id).await?);
    }
    // The plugin's own templates name its agents: they leave with it.
    let templates = list_flow_template_graphs(&st.data_dir).await?;
    graphs.extend(templates.into_iter().filter(|g| !own_flows.contains(&g.id)));
    let mut flows: Vec<FlowId> = graphs
        .into_iter()
        .filter(|g| uses(g))
        .map(|g| g.id)
        .collect();
    for b in bindings {
        // Every slot is looked at, so each contributed agent named is noted.
        let mut hit = own_flows
            .iter()
            .any(|f| f.as_str() == b.flow_template_id.as_str());
        for a in b.slot_assignments.values() {
            hit |= uses_agent(a);
        }
        if hit {
            flows.push(FlowId::new(b.flow_template_id.as_str()));
        }
    }
    let (data_dir, own) = (st.data_dir.clone(), pid.clone());
    let read = tokio::task::spawn_blocking(move || session_templates_besides(&data_dir, &own));
    let session_templates = read
        .await
        .map_err(|e| DaemonError::Internal(e.to_string()))?;
    let mut templates = Vec::new();
    for t in session_templates {
        let mut hit = t.flow_id.as_ref().is_some_and(|f| own_flows.contains(f));
        for a in t.turns.iter().flat_map(|turn| &turn.agent_ids) {
            hit |= uses_agent(a);
        }
        if hit {
            templates.push(t.template_id);
        }
    }
    templates.sort();
    templates.dedup();
    flows.sort();
    flows.dedup();
    u.flows = flows;
    u.session_templates = templates;
    Ok(u)
}

/// The one in-use check of turning off, uninstall, update and roll back: 409 `in_use` naming
/// what still uses the plugin's contributed agents `defined` and flows `own_flows` (and, with
/// `attach`, what attaches it), with the agents actually named; nothing changes. Reads only.
pub(crate) async fn ensure_unused(
    st: &AppState,
    id: &str,
    (defined, own_flows): (Vec<AgentId>, Vec<FlowId>),
    attach: bool,
) -> Result<(), Spec002ApiError> {
    // Nothing to look for: never scan the projects, so a missing project folder cannot block
    // turning a plugin off (the safety switch) or an update that drops nothing.
    if !attach && defined.is_empty() && own_flows.is_empty() {
        return Ok(());
    }
    let u = plugin_users(st, id, &defined, &own_flows, attach).await?;
    if u.attached.is_empty()
        && u.flows.is_empty()
        && u.sessions.is_empty()
        && u.session_templates.is_empty()
    {
        return Ok(());
    }
    let mut agents = u.attached;
    agents.extend(u.named);
    agents.sort();
    agents.dedup();
    let mut names: Vec<String> = agents.iter().map(ToString::to_string).collect();
    names.extend(u.flows.iter().map(ToString::to_string));
    names.extend(u.sessions.iter().map(|s| format!("session '{}'", s.title)));
    let templates = u.session_templates;
    names.extend(templates.iter().map(|t| format!("session template '{t}'")));
    let detail = format!(
        "Still in use by {}. Take the plugin off them first.",
        names.join(", ")
    );
    let mut err = Spec002ApiError::new(StatusCode::CONFLICT, detail, vec![]);
    err.0.plugin_refusal = Some(Box::new(PluginRefusal::InUse {
        agents,
        flows: u.flows,
        sessions: (!u.sessions.is_empty()).then(|| Box::new(u.sessions)),
        session_templates: (!templates.is_empty()).then(|| Box::new(templates)),
    }));
    Err(err)
}

/// Drops every entry a project keeps for the plugin (`item` is its library item prefix).
fn drop_plugin_entries(ps: &mut ProjectSettingsFile, id: &str, item: &str) {
    let pid = PluginId::new(id);
    ps.plugins.iter_mut().for_each(|m| {
        m.remove(&pid);
    });
    ps.plugin_settings.remove(id);
    ps.enabled_plugins
        .retain(|p| p != id && !p.starts_with(item));
    for o in ps.agent_overrides.iter_mut().flatten() {
        o.changes.plugins.iter_mut().for_each(|m| {
            m.remove(&pid);
        });
    }
}

/// Removes the data folder itself; a symlink or a file in its place is removed, never followed.
fn remove_data_dir(dir: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(dir),
        Ok(_) => std::fs::remove_file(dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    let joined = tokio::task::spawn_blocking(f).await;
    joined.map_err(|e| ApiErr::from(DaemonError::Internal(e.to_string())))?
}

#[derive(serde::Deserialize)]
struct UninstallQuery {
    #[serde(default)]
    delete_data: bool,
}

/// `DELETE /api/plugins/{id}`: 409 `in_use` while agents or flows use the plugin, 409
/// `run_in_progress` while a run is going or anything holds the plugin (a run that uses it, an
/// action, a context provider, a helper or module tool call, a session hook; nothing can take
/// a new hold until the uninstall ends). Else drops every project's entries for it, its Git
/// copies `.prometheon/library/<source>/` and its data folders when `delete_data` (through
/// `WorkspacePaths` only, each under its project's write lock), and last its record, source and
/// app settings, so a delete that fails partway can be run again.
async fn uninstall_plugin(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<UninstallQuery>,
) -> Res<StatusCode> {
    check_id(&id).map_err(spec_err)?;
    let store = LibraryConfigStore::new(&st.data_dir);
    let (record, _) = installed_plugin(&store.load()?, &id).map_err(spec_err)?;
    let running = "A run or a call is using this plugin. Uninstall it when it ends.";
    let in_progress = || refused(StatusCode::CONFLICT, running, PluginRefusal::RunInProgress);
    let workspaces = st.db.list_workspaces().await.map_err(api)?;
    let roots: Vec<PathBuf> = workspaces.iter().map(|w| w.root_path.clone()).collect();
    let delete_data = q.delete_data;
    let (rs, pid, source_id) = (roots.clone(), id.clone(), record.source_id.clone());
    // Every folder this delete would remove, by project, and the projects whose settings name
    // the plugin.
    let (dirs, mentioned) = blocking(move || {
        let mut dirs: Vec<(PathBuf, PathBuf)> = Vec::new();
        for root in &rs {
            let paths = WorkspacePaths::of(root);
            let copy = paths.library_source_dir(&source_id);
            let data = paths.plugin_data_dir(&pid).filter(|_| delete_data);
            // Only folders that exist are checked and removed: a workspace with nothing to
            // delete never blocks the uninstall.
            let exists = |dir: &PathBuf| std::fs::symlink_metadata(dir).is_ok();
            for dir in copy.into_iter().chain(data).filter(exists) {
                if !own_folder(&paths, &dir) {
                    let detail = "A workspace's .prometheon folder or one inside it is a symlink: nothing is deleted.";
                    let refusal = PluginRefusal::SymlinkedWorkspaceFolder;
                    return Err(refused(StatusCode::CONFLICT, detail, refusal));
                }
                dirs.push((root.clone(), dir));
            }
        }
        let names = |root: &&PathBuf| {
            let raw = std::fs::read_to_string(WorkspacePaths::of(root).settings_file);
            raw.is_ok_and(|raw| raw.contains(pid.as_str()))
        };
        let mentioned: Vec<PathBuf> = rs.iter().filter(names).cloned().collect();
        Ok((dirs, mentioned))
    })
    .await?;
    let ids = live_ids(&st.data_dir, record.manifest.as_ref(), None);
    ensure_unused(&st, &id, ids, true).await.map_err(spec_err)?;
    // The read-only checks are done: from here nothing can take a new hold until the end.
    let inflight = &st.tool_service.plugin_inflight;
    let Some(_removal) = inflight.begin_removal(&record.plugin_id) else {
        return Err(in_progress());
    };
    if st.run_manager.has_active_runs().await {
        return Err(in_progress());
    }
    // Each project with something to delete is opened for writing first: one that cannot be is
    // refused before anything is removed anywhere.
    let mut locked = Vec::new();
    for root in (dirs.iter().map(|(root, _)| root)).chain(&mentioned) {
        if locked.iter().any(|(r, _)| r == root) {
            continue;
        }
        match open_project_store_for_write(&st, root).await {
            Ok(ws) => locked.push((root.clone(), ws)),
            Err(e) => {
                let refusal = PluginRefusal::ProjectUnavailable {
                    workspace: root.clone(),
                };
                return Err(refused(StatusCode::CONFLICT, &e.0.detail, refusal));
            }
        }
    }
    let item = format!("{}--Plugin--", record.source_id);
    for root in &mentioned {
        let drop = |ps: &mut ProjectSettingsFile| drop_plugin_entries(ps, &id, &item);
        edit_project_settings(&st, root, drop)
            .await
            .map_err(spec_err)?;
    }
    blocking(move || {
        for (_, dir) in &dirs {
            remove_data_dir(dir)?;
        }
        Ok(())
    })
    .await?;
    drop(locked);
    store.remove_plugin(&record.plugin_id)?;
    reindex(&st).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sub-router for `/api/plugins*`.
pub fn plugins_router() -> Router<AppState> {
    Router::new()
        .route("/plugins", get(list_plugins))
        .route("/plugins/preview", post(preview_plugin))
        .route("/plugins/install", post(install_plugin))
        .route("/plugins/{id}", delete(uninstall_plugin))
        .route("/plugins/{id}/update", post(update_plugin))
        .route("/plugins/{id}/rollback", post(rollback_plugin))
        .route("/plugins/{id}/data-usage", get(data_usage))
        .route("/plugins/{id}/enablement", put(put_enablement))
        .route("/plugins/{id}/settings", put(put_settings))
        .route("/plugins/{id}/grants", get(get_grants).put(put_grants))
}

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `/api/plugins`: the installed-plugin registry with list, preview and install (EPC-024).
//! Packages stay where they are: a local folder is pinned by the hash of its files and a Git
//! plugin by its commit (its files are fetched per workspace later, HC8). The only file written
//! is `{FLOW_DATA_DIR}/library-sources.json`. No route runs a script of the plugin.

use std::path::{Path, PathBuf};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::*;
use flow_engine::{
    PluginManifestError, build_trust_review, check_plugin_compatibility,
    collect_secret_pattern_hits, trust_review_hash, validate_plugin_manifest,
};
use serde_json::Value;

use crate::{
    definition_history::lock_definition_writes,
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    library_db::LibraryConfigStore,
    library_fetch::{shallow_clone_git, walk_library_files},
    routes::AppState,
};

const MANIFEST_FILE: &str = "prometheon-plugin.json";

struct ApiErr(Response);
impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        self.0
    }
}
impl<E: Into<DaemonError>> From<E> for ApiErr {
    fn from(e: E) -> Self {
        Self(e.into().into_response())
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
    err.0.plugin_refusal = Some(refusal);
    ApiErr(err.into_response())
}

fn manifest_err(e: PluginManifestError) -> ApiErr {
    match e {
        PluginManifestError::Malformed => field_err(
            "manifest",
            "invalid_manifest",
            "prometheon-plugin.json does not have the manifest shape.",
        ),
        PluginManifestError::InvalidField { field } => {
            let msg = format!("Manifest field '{field}' is not valid.");
            field_err(format!("manifest.{field}"), "invalid_manifest", msg)
        }
        PluginManifestError::SecretValue { field, pattern } => {
            let msg = format!("Manifest field '{field}' holds a secret ({pattern}).");
            field_err(format!("manifest.{field}"), "forbidden_secret", msg)
        }
    }
}

/// A plugin package read from disk.
struct Package {
    manifest: PrometheonPluginManifest,
    compatibility: PluginCompatibility,
    review: PluginTrustReview,
    review_hash: Blake3Hash,
    content_hash: Blake3Hash,
}

/// Validates the manifest. A capability or surface slot this app does not know makes the plugin
/// incompatible and is left out of the typed manifest, so the plugin is still listed.
fn read_manifest(raw: &str) -> Res<(PrometheonPluginManifest, PluginCompatibility)> {
    let mut value: Value =
        serde_json::from_str(raw).map_err(|_| manifest_err(PluginManifestError::Malformed))?;
    // No host module is compiled into this daemon yet, so a manifest naming one is incompatible.
    let mut compatibility = check_plugin_compatibility(&value, PLUGIN_HOST_API_VERSION, &[]);
    let known = |v: &Value| serde_json::from_value::<PluginCapabilityKind>(v.clone()).is_ok();
    if let Some(caps) = value.get_mut("capabilities").and_then(Value::as_array_mut) {
        caps.retain(known);
    }
    let slot_known = |s: &Value| {
        let slot = s.get("slot").cloned().unwrap_or(Value::Null);
        serde_json::from_value::<PluginSlot>(slot).is_ok()
    };
    if let Some(surfaces) = value
        .pointer_mut("/contributes/surfaces")
        .and_then(Value::as_array_mut)
    {
        let unknown = surfaces.iter().find(|s| !slot_known(s)).map(|s| {
            let slot = s.get("slot").map_or_else(String::new, Value::to_string);
            format!("slot:{}", slot.trim_matches('"'))
        });
        surfaces.retain(slot_known);
        if let Some(capability) = unknown
            && compatibility == PluginCompatibility::Compatible
        {
            let reason = PluginIncompatibility::UnknownCapability { capability };
            compatibility = PluginCompatibility::Incompatible { reason };
        }
    }
    let manifest = validate_plugin_manifest(&value.to_string()).map_err(manifest_err)?;
    Ok((manifest, compatibility))
}

/// First symlink inside `dir` (`.git` aside): a package holding one is refused.
fn find_symlink(dir: &Path) -> std::io::Result<Option<PathBuf>> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Ok(Some(entry.path()));
        }
        if kind.is_dir()
            && entry.file_name() != ".git"
            && let Some(found) = find_symlink(&entry.path())?
        {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Reads, scans and reviews the package in `dir`. Reads only; runs nothing.
fn inspect(dir: &Path) -> Res<Package> {
    if let Some(link) = find_symlink(dir)? {
        let msg = format!("The package holds a symlink: {}", link.display());
        return Err(field_err("source", "symlink_refused", msg));
    }
    let (files, truncated) = walk_library_files(dir, None)?;
    if truncated {
        let msg = "The package has too many files to review.";
        return Err(field_err("source", "package_too_large", msg));
    }
    let raw = files
        .iter()
        .find(|f| f.rel_path == MANIFEST_FILE)
        .and_then(|f| f.content.as_deref())
        .ok_or_else(|| field_err("source", "missing_manifest", "No prometheon-plugin.json."))?;
    let (manifest, compatibility) = read_manifest(raw)?;
    let mut hasher = blake3::Hasher::new();
    for f in &files {
        let hit = f.content.as_deref().map(collect_secret_pattern_hits);
        if let Some(pattern) = hit.and_then(|h| h.into_iter().next()) {
            let msg = format!("'{}' holds a secret ({pattern}).", f.rel_path);
            return Err(field_err(
                format!("files.{}", f.rel_path),
                "forbidden_secret",
                msg,
            ));
        }
        let bytes = std::fs::read(dir.join(&f.rel_path))?;
        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        hasher.update(f.rel_path.as_bytes()).update(&[0]);
        hasher.update(&len.to_le_bytes()).update(&bytes);
    }
    let review = build_trust_review(&manifest, &files);
    Ok(Package {
        review_hash: trust_review_hash(&review),
        content_hash: Blake3Hash::new(hasher.finalize().to_hex().to_string()),
        manifest,
        compatibility,
        review,
    })
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn check_git_url(url: &str) -> Res<()> {
    let schemes = ["https://", "ssh://", "git@", "file://"];
    let known = schemes.iter().any(|s| url.starts_with(s)) || Path::new(url).is_absolute();
    let host = url.strip_prefix("https://").map(|r| r.split('/').next());
    let credentials = host.flatten().is_some_and(|h| h.contains('@'));
    if !known || credentials || url.starts_with('-') || url.contains(char::is_whitespace) {
        let msg = "Give an https, ssh or file Git URL without credentials.";
        return Err(field_err("source.url", "invalid_git_url", msg));
    }
    Ok(())
}

/// Reads a package from its source with the pin and source record an install would keep. A Git
/// package is cloned (hooks off, no submodules) into a temporary folder removed on return.
async fn fetch(source: &PluginSourceRequest) -> Res<(Package, PluginPin, LibrarySourceRecord)> {
    let (package, pin, kind, location, git_ref, commit) = match source {
        PluginSourceRequest::LocalFolder { path } => {
            let bad = |m: String| field_err("source.path", "invalid_path", m);
            if !path.is_absolute() {
                return Err(bad("Give an absolute folder path.".into()));
            }
            let dir = std::fs::canonicalize(path).map_err(|e| bad(e.to_string()))?;
            let package = inspect(&dir)?;
            let hash = package.content_hash.clone();
            let location = dir.to_string_lossy().into_owned();
            let pin = PluginPin::ContentHash { hash };
            (
                package,
                pin,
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
            let temp = TempDir(std::env::temp_dir().join(format!("prometheon-plugin-{id}")));
            let dir = temp.0.join("repo");
            let commit = shallow_clone_git(url, git_ref.as_deref(), &dir).await?;
            let package = inspect(&dir)?;
            drop(temp);
            let pin = PluginPin::Commit {
                commit: commit.clone(),
            };
            let kind = LibrarySourceKind::GitHub;
            (
                package,
                pin,
                kind,
                url.to_owned(),
                git_ref.clone(),
                Some(commit),
            )
        }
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
    Ok((package, pin, record))
}

fn entry(p: Package, record: Option<InstalledPluginRecord>) -> PluginListEntry {
    let approved = |r: &InstalledPluginRecord| match &r.approval {
        PluginApproval::Approved { review_hash, .. } => *review_hash == p.review_hash,
        PluginApproval::Pending => false,
    };
    let state = match (&p.compatibility, &record) {
        (PluginCompatibility::Incompatible { .. }, _) => PluginState::Incompatible,
        (PluginCompatibility::Compatible, Some(r)) if approved(r) && r.app_enabled => {
            PluginState::On
        }
        (PluginCompatibility::Compatible, Some(r)) if approved(r) => PluginState::Off,
        (PluginCompatibility::Compatible, Some(_) | None) => PluginState::NeedsApproval,
    };
    let env = p.review.reads_env.iter().map(|name| PluginEnvVarStatus {
        name: name.clone(),
        is_set: std::env::var_os(name).is_some_and(|v| !v.is_empty()),
    });
    PluginListEntry {
        env: env.collect(),
        manifest: p.manifest,
        record,
        state,
        compatibility: p.compatibility,
        trust_review: p.review,
        review_hash: p.review_hash,
        update_available: None,
    }
}

/// An installed plugin whose files are not on this machine (a Git plugin no workspace fetched
/// yet), shown from its record and the review the user approved.
fn recorded_entry(record: InstalledPluginRecord) -> PluginListEntry {
    let (review, review_hash) = match &record.approval {
        PluginApproval::Approved {
            review,
            review_hash,
            ..
        } => (review.clone(), review_hash.clone()),
        PluginApproval::Pending => (PluginTrustReview::default(), Blake3Hash::new("")),
    };
    let manifest = PrometheonPluginManifest {
        schema_version: 1,
        plugin_id: record.plugin_id.to_string(),
        name: record.plugin_id.to_string(),
        version: record.version.clone(),
        description: String::new(),
        author: None,
        homepage: None,
        license: None,
        capabilities: review.capabilities.clone(),
        env_names: review.reads_env.clone(),
        settings_schema: vec![],
        mcp_server: None,
        skill_file: review.skill_file.clone(),
        inspector_trace: None,
        host_api: None,
        permissions: None,
        contributes: None,
        host_module: review.host_module.clone(),
        ui_module: review.ui_module.clone(),
    };
    let package = Package {
        manifest,
        compatibility: PluginCompatibility::Compatible,
        content_hash: review_hash.clone(),
        review,
        review_hash,
    };
    entry(package, Some(record))
}

/// Where an installed plugin's files are readable without fetching: its folder, or a workspace
/// copy of its Git source.
fn package_dir(src: &LibrarySourceRecord, roots: &[PathBuf]) -> Option<PathBuf> {
    match src.kind {
        LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
            Some(PathBuf::from(&src.location))
        }
        LibrarySourceKind::GitHub => roots.iter().find_map(|root| {
            let dir = WorkspacePaths::of(root).library_source_dir(&src.id)?;
            dir.join(MANIFEST_FILE).is_file().then_some(dir)
        }),
        LibrarySourceKind::LocalMcp => None,
    }
}

/// `GET /api/plugins`: installed and bundled plugins. Reads only: no write, fetch or process.
async fn list_plugins(State(st): State<AppState>) -> Res<Json<PluginsListResponse>> {
    let store = LibraryConfigStore::new(&st.data_dir);
    let cfg = store.load()?;
    let workspaces = st
        .db
        .list_workspaces()
        .await
        .map_err(|e| ApiErr(Spec002ApiError::from(e).into_response()))?;
    let roots: Vec<PathBuf> = workspaces.into_iter().map(|w| w.root_path).collect();
    let mut out = PluginsListResponse::default();
    for record in cfg.installed_plugins.unwrap_or_default() {
        let src = cfg.sources.iter().find(|s| s.id == record.source_id);
        let dir = src.and_then(|s| package_dir(s, &roots));
        out.installed
            .push(match dir.and_then(|d| inspect(&d).ok()) {
                Some(package) => entry(package, Some(record)),
                None => recorded_entry(record),
            });
    }
    for (_, dir) in store.discover_builtin_plugin_sources() {
        let Ok(package) = inspect(&dir) else {
            tracing::warn!(dir = %dir.display(), "bundled plugin left out: it does not validate");
            continue;
        };
        let id = &package.manifest.plugin_id;
        if !out.installed.iter().any(|e| &e.manifest.plugin_id == id) {
            out.available.push(entry(package, None));
        }
    }
    Ok(Json(out))
}

/// `POST /api/plugins/preview`: manifest, compatibility and trust review; writes nothing.
async fn preview_plugin(Json(source): Json<PluginSourceRequest>) -> Res<Json<PluginPreview>> {
    ensure_no_secret(&source)?;
    let (p, _, _) = fetch(&source).await?;
    Ok(Json(PluginPreview {
        manifest: p.manifest,
        compatibility: p.compatibility,
        trust_review: p.review,
        review_hash: p.review_hash,
    }))
}

/// `POST /api/plugins/install`: records the approved, pinned plugin, off.
async fn install_plugin(
    State(st): State<AppState>,
    Json(req): Json<InstallPluginRequest>,
) -> Res<(StatusCode, Json<PluginListEntry>)> {
    ensure_no_secret(&req)?;
    let (p, pin, source) = fetch(&req.source).await?;
    if let PluginCompatibility::Incompatible { reason } = &p.compatibility {
        let refusal = PluginRefusal::Incompatible {
            reason: reason.clone(),
        };
        let detail = "This plugin does not fit this app.";
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, detail, refusal));
    }
    if p.review_hash != req.approved_review_hash {
        let detail = "What the plugin may do changed since the preview. Review it again.";
        return Err(refused(
            StatusCode::CONFLICT,
            detail,
            PluginRefusal::ReviewChanged,
        ));
    }
    let record = InstalledPluginRecord {
        plugin_id: PluginId::new(p.manifest.plugin_id.clone()),
        source_id: source.id.clone(),
        version: p.manifest.version.clone(),
        pin,
        approval: PluginApproval::Approved {
            review: p.review.clone(),
            review_hash: p.review_hash.clone(),
            approved_at_utc_ms: now_utc_ms(),
        },
        app_enabled: false,
        previous_pin: None,
    };
    let _guard = lock_definition_writes().await;
    let store = LibraryConfigStore::new(&st.data_dir);
    if !store.record_plugin_install(source, record.clone())? {
        let detail = "A plugin with this id is already installed.";
        let refusal = PluginRefusal::DuplicatePlugin;
        return Err(refused(StatusCode::UNPROCESSABLE_ENTITY, detail, refusal));
    }
    Ok((StatusCode::CREATED, Json(entry(p, Some(record)))))
}

/// Sub-router for `/api/plugins*`.
pub fn plugins_router() -> Router<AppState> {
    Router::new()
        .route("/plugins", get(list_plugins))
        .route("/plugins/preview", post(preview_plugin))
        .route("/plugins/install", post(install_plugin))
}

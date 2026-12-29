//! `/api/themes` (EPC-025, PACK-01; `docs/plan/LINE-C-THEMES.md` §6.5): store, preview, install,
//! compile and serve installable theme packs.
//!
//! - A pack is read from a folder, a single-file pack (`<id>.prometheon-theme-pack.json`) or that
//!   file sent inline, checked by `flow_engine::theme_pack::check_theme_pack` against this core's
//!   theme contract (`definitions::load_theme_contract`), and compiled by
//!   `flow_engine::theme_compile::compile_theme`.
//! - An install strips picture metadata and trailing bytes (`media_strip`) and stages the checked
//!   files into `{FLOW_DATA_DIR}/themes/<id>/` through [`PackStore`].
//! - Every read checks the installed pack again against this core's contract (`installed: true`),
//!   deriving the compiled stylesheet and generated SVG pictures in memory (cached by content
//!   hash, never stored on disk). A GET never writes and never starts a process.
//! - Every refusal answers the one error envelope with `theme_refusal`.

mod github;
mod media_strip;
pub(crate) mod pack_io;
mod refusal;

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path as AxumPath, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use flow_contracts::{
    BUILTIN_THEME_ID, Blake3Hash, BuiltinTheme, CompiledThemePack, ExtensionCompatibility,
    ExtensionCoreRange, InstalledThemePack, PACK_INSTALL_RECORD_FILE, PackInstallRecord,
    SettingSource, THEME_DEFAULT_THEME_FILE, THEME_MANIFEST_FILE, THEME_PACK_BODY_MAX_BYTES,
    THEME_PACK_ID_MAX_CHARS, THEME_PACK_ID_MIN_CHARS, THEME_PACK_SCHEMA_VERSION, THEME_PACKS_DIR,
    ThemePackId, ThemePackInstallRecord, ThemePackManifest, ThemePackOrigin, ThemePackPreview,
    ThemePackRefusal, ThemePackReport, ThemePackTouch, ThemeSizeUnit, ThemesListResponse,
    now_utc_ms,
};
use flow_engine::{
    extension_pack::{extension_compatibility, is_windows_device_name, parse_pack_json},
    theme_compile::{CompileScope, CompiledTheme},
    theme_contract::ThemeContract,
    theme_pack::{CheckedThemePack, ThemeCheckContext, ThemePackEntry, check_theme_pack},
};
use flow_git_cas::validate_blake3_hash;
use serde_json::Value;

use crate::{
    error::Spec002ApiError,
    pack_store::{Folder, PackStore, ReadProblem},
    routes::AppState,
    settings::read_user_settings,
};

use github::prepare_source_async;
use pack_io::{
    CheckOptions, CompatibilityMode, CoreThemes, MAX_FOLDER_ENTRIES, RawCssTextMode, RawFile,
    check_and_prepare_with_options, compile_checked, files_content_hash, files_notice_hash,
    raw_css_notice, read_prepared_source,
};
use refusal::{Answer, cap_u64, cap_usize, envelope, internal, refused, unreadable};

#[cfg(test)]
thread_local! {
    static TEST_PACK_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Controls whether raw CSS activation is evaluated when loading an installed theme pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawCssActivation {
    /// Do not evaluate raw CSS activation (`raw_css_active` is always `false`).
    Inactive,
    /// Activate raw CSS when the pack is usable and its install record confirms the notice hash.
    Active,
}

impl RawCssActivation {
    const fn from_switch(enabled: bool) -> Self {
        if enabled {
            Self::Active
        } else {
            Self::Inactive
        }
    }
}

/// Explicit raw CSS loading options replacing paired booleans on `load_installed_pack`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RawCssMode {
    activation: RawCssActivation,
    text: RawCssTextMode,
}

impl RawCssMode {
    const INACTIVE_OMIT: Self = Self {
        activation: RawCssActivation::Inactive,
        text: RawCssTextMode::OmitText,
    };
    const ACTIVE_OMIT: Self = Self {
        activation: RawCssActivation::Active,
        text: RawCssTextMode::OmitText,
    };
    const ACTIVE_INCLUDE: Self = Self {
        activation: RawCssActivation::Active,
        text: RawCssTextMode::IncludeText,
    };

    const fn from_switch(enabled: bool, text: RawCssTextMode) -> Self {
        Self {
            activation: RawCssActivation::from_switch(enabled),
            text,
        }
    }
}

/// This core's version, the one a pack's `core` range is read against.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Maximum cached compiled themes in memory across data folders.
const MAX_COMPILED_CACHE: usize = 64;
const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
const SERVED_ASSET_EXTENSIONS: [&str; 8] =
    ["png", "jpeg", "webp", "avif", "svg", "woff2", "ogg", "wav"];

/// The application icon derived from the currently effective theme pack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ActiveThemeIcon {
    /// Built-in default Prometheon application icon.
    #[default]
    Default,
    /// Custom application icon PNG belonging to an installed, usable theme pack.
    Custom {
        theme_id: ThemePackId,
        png_path: PathBuf,
    },
}

/// Shared live theme-icon watcher and deduplication state held by [`AppState`].
pub struct ThemeIconWatch {
    tx: tokio::sync::watch::Sender<ActiveThemeIcon>,
    last_applied: Mutex<Option<(ActiveThemeIcon, Option<Blake3Hash>)>>,
    /// Serializes end-to-end icon resolution, `last_applied`/`tx` updates, and OS icon queueing so
    /// concurrent settings writes and theme installs/removals cannot apply icons out of order.
    /// Lock order: `AppState::settings_writes` -> `sync_lock` -> `last_applied` / `PlatformHub::icon_sync`.
    sync_lock: tokio::sync::Mutex<()>,
}

impl Default for ThemeIconWatch {
    fn default() -> Self {
        let (tx, _rx) = tokio::sync::watch::channel(ActiveThemeIcon::Default);
        Self {
            tx,
            last_applied: Mutex::new(None),
            sync_lock: tokio::sync::Mutex::new(()),
        }
    }
}

impl ThemeIconWatch {
    /// Subscribes to live updates of the effective theme's application icon.
    #[must_use]
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<ActiveThemeIcon> {
        self.tx.subscribe()
    }

    /// Returns the most recently synchronized [`ActiveThemeIcon`].
    #[must_use]
    pub fn current(&self) -> ActiveThemeIcon {
        self.tx.borrow().clone()
    }

    /// Updates the watch channel and returns `Some(icon)` iff the resolved icon or its PNG bytes
    /// hash changed since the previous sync.
    pub(crate) fn record_if_changed(
        &self,
        icon: ActiveThemeIcon,
        content_hash: Option<Blake3Hash>,
    ) -> Option<ActiveThemeIcon> {
        let next = (icon.clone(), content_hash);
        let mut guard = crate::lock::lock_mutex(&self.last_applied);
        if guard.as_ref() == Some(&next) {
            return None;
        }
        *guard = Some(next);
        let _ = self.tx.send_replace(icon.clone());
        drop(guard);
        Some(icon)
    }
}

/// The theme pack routes of `docs/plan/LINE-C-THEMES.md` §6.5, including raw CSS consent and
/// serving (`RAW-01`).
pub fn themes_router() -> Router<AppState> {
    Router::new()
        .route("/themes", get(list).post(install))
        .route("/themes/preview", post(preview))
        .route("/themes/{id}", get(read_one).delete(remove))
        .route("/themes/{id}/compiled", get(compiled))
        .route("/themes/{id}/assets/{file}", get(serve_asset))
        .route("/themes/{id}/raw-css", put(set_raw_css_consent))
        .route("/themes/{id}/raw/{file}", get(serve_raw_css))
}

/// Whether `id` is a safe theme pack folder name matching [`flow_contracts::THEME_PACK_ID_PATTERN`].
#[must_use]
pub fn is_safe_theme_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    (THEME_PACK_ID_MIN_CHARS..=THEME_PACK_ID_MAX_CHARS).contains(&id.len())
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        && !is_windows_device_name(id)
}

/// Whether `(id, file)` is a well-formed immutable theme asset request (`<safe_id>`, `<64hex>.<ext>`).
#[must_use]
pub fn is_theme_asset_file(id: &str, file: &str) -> bool {
    if !is_safe_theme_id(id) {
        return false;
    }
    let Some((hash, ext)) = file.split_once('.') else {
        return false;
    };
    validate_blake3_hash(&Blake3Hash::new(hash)).is_ok() && SERVED_ASSET_EXTENSIONS.contains(&ext)
}

/// Whether `(id, file)` is a well-formed immutable raw CSS request (`<safe_id>`, `<64hex>.css`).
#[must_use]
pub fn is_theme_raw_css_file(id: &str, file: &str) -> bool {
    if !is_safe_theme_id(id) {
        return false;
    }
    let Some(hash) = file.strip_suffix(".css") else {
        return false;
    };
    validate_blake3_hash(&Blake3Hash::new(hash)).is_ok()
}

fn raw_css_switch_on_sync(data_dir: &Path) -> bool {
    crate::settings::read_user_settings_best_effort_sync(data_dir)
        .appearance
        .and_then(|a| a.raw_theme_css)
        .unwrap_or(false)
}

/// At start, before any route answers: puts back what a theme pack write of the last run did not
/// finish ([`PackStore::writing`]).
pub async fn recover_theme_packs(data_dir: &Path) {
    let store = PackStore::new(data_dir, THEME_PACKS_DIR);
    let _ = tokio::task::spawn_blocking(move || drop(store.writing())).await;
}

/// Lists all installed theme packs under `{data_dir}/themes/`, strictly read-only. Returns an
/// empty list without touching disk when no `themes/` folder exists.
pub(crate) fn list_installed_packs_readonly(
    data_dir: &Path,
) -> Result<Vec<InstalledThemePack>, String> {
    let store = PackStore::new(data_dir, THEME_PACKS_DIR);
    let raw_ids = store.ids();
    if raw_ids.is_empty() {
        return Ok(Vec::new());
    }
    let core = CoreThemes::load_inner(None)?;
    let raw_css_mode =
        RawCssMode::from_switch(raw_css_switch_on_sync(data_dir), RawCssTextMode::OmitText);
    Ok(installed_ids(&store, &core.contract)
        .into_iter()
        .map(|id| load_installed_pack(data_dir, &store, &core, &id, raw_css_mode).view)
        .collect())
}

struct ResolvedThemePack {
    id: ThemePackId,
    source: SettingSource,
    loaded: Option<LoadedInstalled>,
}

/// Loads `id` strictly read-only and returns `Some(loaded)` iff `id` is a safe, non-builtin,
/// non-reserved installed pack that passes all theme checks cleanly.
fn load_usable_installed_pack(data_dir: &Path, id: &str) -> Option<LoadedInstalled> {
    if !is_safe_theme_id(id) || id == BUILTIN_THEME_ID {
        return None;
    }
    let store = PackStore::new(data_dir, THEME_PACKS_DIR);
    if !store.contains(id) {
        return None;
    }
    let core = CoreThemes::load_inner(None).ok()?;
    if core.contract.is_reserved_id(id) {
        return None;
    }
    let loaded = load_installed_pack(data_dir, &store, &core, id, RawCssMode::INACTIVE_OMIT);
    loaded.view.unusable.is_none().then_some(loaded)
}

fn resolve_effective_theme_pack_loaded(
    data_dir: &Path,
    user_choice: Option<&ThemePackId>,
) -> ResolvedThemePack {
    if let Some(chosen) = user_choice {
        if chosen.as_str() == BUILTIN_THEME_ID {
            return ResolvedThemePack {
                id: ThemePackId::new(BUILTIN_THEME_ID),
                source: SettingSource::User,
                loaded: None,
            };
        }
        if let Some(loaded) = load_usable_installed_pack(data_dir, chosen.as_str()) {
            return ResolvedThemePack {
                id: chosen.clone(),
                source: SettingSource::User,
                loaded: Some(loaded),
            };
        }
        return ResolvedThemePack {
            id: ThemePackId::new(BUILTIN_THEME_ID),
            source: SettingSource::AppDefault,
            loaded: None,
        };
    }
    if let Some(default_id) = crate::definitions::load_bundled_default_theme_id()
        && default_id.as_str() != BUILTIN_THEME_ID
        && let Some(loaded) = load_usable_installed_pack(data_dir, default_id.as_str())
    {
        return ResolvedThemePack {
            id: default_id,
            source: SettingSource::AppDefault,
            loaded: Some(loaded),
        };
    }
    ResolvedThemePack {
        id: ThemePackId::new(BUILTIN_THEME_ID),
        source: SettingSource::AppDefault,
        loaded: None,
    }
}

/// Resolves the effective `appearance.theme_pack` and which layer decided it (D-101, D-108),
/// strictly read-only:
/// - When `user_choice` is `Some("base")`: `("base", User)`.
/// - When `user_choice` is `Some(id)` and `id` is installed & usable: `(id, User)`.
/// - When `user_choice` is `Some(id)` and `id` is missing or unusable: `("base", AppDefault)`.
/// - When `user_choice` is `None`: the configured default pack from `definitions/bundled-themes.json`
///   when it is installed & usable, else `"base"`, both with `AppDefault`.
#[must_use]
pub(crate) fn resolve_effective_theme_pack(
    data_dir: &Path,
    user_choice: Option<&ThemePackId>,
) -> (ThemePackId, SettingSource) {
    let resolved = resolve_effective_theme_pack_loaded(data_dir, user_choice);
    (resolved.id, resolved.source)
}

/// Resolves the active OS/desktop application icon for the effective theme pack, strictly
/// read-only. Returns [`ActiveThemeIcon::Custom`] only when the effective pack is non-`base`,
/// installed and usable, declares `app_icon` pointing to a verified PNG asset, and that file
/// exists as a regular file canonicalized inside `{data_dir}/themes/<id>/`. Never falls back to
/// wide `preview` screenshots.
#[must_use]
pub fn resolve_active_theme_icon(
    data_dir: &Path,
    chosen_pack: Option<&ThemePackId>,
) -> ActiveThemeIcon {
    resolve_active_theme_icon_with_hash(data_dir, chosen_pack).0
}

fn resolve_active_theme_icon_with_hash(
    data_dir: &Path,
    chosen_pack: Option<&ThemePackId>,
) -> (ActiveThemeIcon, Option<Blake3Hash>) {
    let resolved = resolve_effective_theme_pack_loaded(data_dir, chosen_pack);
    let (effective_id, Some(loaded)) = (resolved.id, resolved.loaded) else {
        return (ActiveThemeIcon::Default, None);
    };
    let Some(app_icon_id) = loaded.view.manifest.app_icon.as_deref() else {
        return (ActiveThemeIcon::Default, None);
    };
    let Some((asset_file, _, media_type)) = loaded
        .checked_assets
        .iter()
        .find(|(_, asset_id, _)| asset_id == app_icon_id)
    else {
        return (ActiveThemeIcon::Default, None);
    };
    if *media_type != "image/png" {
        tracing::warn!(
            theme_id = %effective_id,
            media_type,
            "ignoring non-PNG theme app_icon asset for OS/desktop icon sync"
        );
        return (ActiveThemeIcon::Default, None);
    }

    let pack_dir = data_dir.join(THEME_PACKS_DIR).join(effective_id.as_str());
    let Ok(canonical_pack_dir) = std::fs::canonicalize(&pack_dir) else {
        return (ActiveThemeIcon::Default, None);
    };
    let candidate = canonical_pack_dir.join(asset_file);
    let Ok(symlink_meta) = std::fs::symlink_metadata(&candidate) else {
        return (ActiveThemeIcon::Default, None);
    };
    if symlink_meta.file_type().is_symlink() || !symlink_meta.is_file() {
        return (ActiveThemeIcon::Default, None);
    }
    let Ok(canonical_asset) = std::fs::canonicalize(&candidate) else {
        return (ActiveThemeIcon::Default, None);
    };
    if !canonical_asset.starts_with(&canonical_pack_dir) {
        return (ActiveThemeIcon::Default, None);
    }
    let content_hash = loaded
        .disk_files
        .iter()
        .find(|(path, _)| path == asset_file)
        .map(|(_, bytes)| Blake3Hash::new(blake3::hash(bytes).to_hex().to_string()));
    (
        ActiveThemeIcon::Custom {
            theme_id: effective_id,
            png_path: canonical_asset,
        },
        content_hash,
    )
}

/// Resolves the active theme icon from persisted user settings and dispatches OS/watcher updates
/// whenever the effective icon or its PNG bytes changed.
pub(crate) async fn sync_active_theme_icon(state: &AppState) {
    let sync_guard = state.theme_icon.sync_lock.lock().await;
    let chosen_pack = read_user_settings(&state.data_dir)
        .await
        .ok()
        .and_then(|s| s.appearance)
        .and_then(|a| a.theme_pack);
    sync_active_theme_icon_locked(state, chosen_pack, &sync_guard).await;
}

/// Same as [`sync_active_theme_icon`] using an already-validated `appearance.theme_pack` choice.
pub(crate) async fn sync_active_theme_icon_for_choice(
    state: &AppState,
    chosen_pack: Option<ThemePackId>,
) {
    let sync_guard = state.theme_icon.sync_lock.lock().await;
    sync_active_theme_icon_locked(state, chosen_pack, &sync_guard).await;
}

async fn sync_active_theme_icon_locked(
    state: &AppState,
    chosen_pack: Option<ThemePackId>,
    _sync_guard: &tokio::sync::MutexGuard<'_, ()>,
) {
    let data_dir = state.data_dir.clone();
    let resolved = tokio::task::spawn_blocking(move || {
        resolve_active_theme_icon_with_hash(&data_dir, chosen_pack.as_ref())
    })
    .await;
    let Ok((icon, content_hash)) = resolved else {
        return;
    };
    if let Some(changed) = state.theme_icon.record_if_changed(icon, content_hash) {
        let png_path = match changed {
            ActiveThemeIcon::Default => None,
            ActiveThemeIcon::Custom { png_path, .. } => Some(png_path),
        };
        state.platform().sync_app_icon(png_path);
    }
}

// ----- in-memory compiled theme cache (derived on read, never stored on disk) -----

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CacheKey {
    data_dir: PathBuf,
    id: String,
    content_hash: Blake3Hash,
    contract_hash: Blake3Hash,
    base_hash: Blake3Hash,
}

static COMPILED_CACHE: LazyLock<Mutex<HashMap<CacheKey, Arc<CompiledTheme>>>> =
    LazyLock::new(Default::default);

fn cache_get(key: &CacheKey) -> Option<Arc<CompiledTheme>> {
    crate::lock::lock_mutex(&COMPILED_CACHE).get(key).cloned()
}

fn cache_put(key: CacheKey, compiled: Arc<CompiledTheme>) {
    let mut guard = crate::lock::lock_mutex(&COMPILED_CACHE);
    if guard.len() >= MAX_COMPILED_CACHE && !guard.contains_key(&key) {
        guard.clear();
    }
    guard.insert(key, compiled);
}

fn cache_evict(data_dir: &Path, id: &str) {
    let mut guard = crate::lock::lock_mutex(&COMPILED_CACHE);
    guard.retain(|k, _| !(k.data_dir == data_dir && k.id == id));
}

// ----- reading installed packs (strictly read-only on GET) -----

fn store(state: &AppState) -> PackStore {
    PackStore::new(&state.data_dir, THEME_PACKS_DIR)
}

fn installed_ids(store: &PackStore, contract: &ThemeContract) -> Vec<String> {
    let mut ids = store.ids();
    ids.retain(|id| is_safe_theme_id(id) && !contract.is_reserved_id(id));
    ids
}

fn require_installed_id(store: &PackStore, contract: &ThemeContract, id: &str) -> Answer<()> {
    if is_safe_theme_id(id) && !contract.is_reserved_id(id) && store.contains(id) {
        return Ok(());
    }
    Err(refused(ThemePackRefusal::NotInstalled {
        id: ThemePackId::new(id),
    }))
}

fn stand_in_manifest(id: &str, refusal: &ThemePackRefusal) -> ThemePackManifest {
    let schema_version =
        if let ThemePackRefusal::UnsupportedSchemaVersion { schema_version } = refusal {
            *schema_version
        } else {
            THEME_PACK_SCHEMA_VERSION
        };
    ThemePackManifest {
        schema_version,
        id: ThemePackId::new(id),
        name: id.to_owned(),
        description: None,
        version: String::new(),
        author: String::new(),
        homepage: None,
        license: None,
        core: ExtensionCoreRange {
            min: String::new(),
            max: None,
        },
        contract: 1,
        modes: Vec::new(),
        theme: THEME_DEFAULT_THEME_FILE.to_owned(),
        icons: None,
        vectors: None,
        raw_css: None,
        touches: Vec::new(),
        assets: Vec::new(),
        preview: None,
        app_icon: None,
    }
}

fn default_record() -> ThemePackInstallRecord {
    ThemePackInstallRecord {
        pack: PackInstallRecord {
            installed_at_utc_ms: 0,
            confirmed_notice_hash: Blake3Hash::new(""),
            content_hash: Blake3Hash::new(""),
        },
        origin: ThemePackOrigin::User,
        confirmed_raw_css_notice_hash: None,
    }
}

/// What reading an installed pack from disk gives: its checked state and compiled output when
/// usable, or its stand-in manifest and refusal when unusable.
struct LoadedInstalled {
    view: InstalledThemePack,
    compiled: Result<Arc<CompiledTheme>, ThemePackRefusal>,
    /// Files on disk without `install.json`, sorted by path (used to serve packaged assets and
    /// compute `unchanged` directly from disk).
    disk_files: Vec<(String, Vec<u8>)>,
    checked_assets: Vec<(String, String, &'static str)>,
    /// Checked raw CSS text when the installed pack carries one and passed checks.
    raw_css_text: Option<String>,
    /// True iff the developer switch is on, the pack is usable, and its install record confirms
    /// this exact version's raw CSS notice hash.
    raw_css_active: bool,
}

fn read_installed_manifest_best_effort(folder: &Folder, id: &str) -> Option<ThemePackManifest> {
    let bytes = folder.read(THEME_MANIFEST_FILE, 64 * 1024).ok()?;
    let m: ThemePackManifest = serde_json::from_slice(&bytes).ok()?;
    (m.id.as_str() == id).then_some(m)
}

fn load_installed_pack(
    data_dir: &Path,
    store: &PackStore,
    core: &CoreThemes,
    id: &str,
    raw_css_mode: RawCssMode,
) -> LoadedInstalled {
    #[cfg(test)]
    TEST_PACK_LOADS.with(|c| c.set(c.get() + 1));

    let pack_cap = usize::try_from(core.contract.assets.limits.pack_bytes)
        .unwrap_or(16 * 1024 * 1024)
        .saturating_add(4 * 1024);
    let opened = store.open(id).map_err(|p| unreadable(p.sentence(id)));
    let record = opened
        .as_ref()
        .ok()
        .and_then(Folder::record_as::<ThemePackInstallRecord>);
    let best_manifest = opened
        .as_ref()
        .ok()
        .and_then(|f| read_installed_manifest_best_effort(f, id));

    let walked: Result<Vec<RawFile>, ThemePackRefusal> = opened.and_then(|folder| {
        folder
            .walk(MAX_FOLDER_ENTRIES, pack_cap, pack_cap)
            .map_err(|p| match p {
                ReadProblem::TooLarge { bytes } => ThemePackRefusal::TooLarge {
                    path: String::new(),
                    size: cap_u64(bytes),
                    max: cap_u64(core.contract.assets.limits.pack_bytes),
                    unit: ThemeSizeUnit::Bytes,
                },
                ReadProblem::NotAbsolute | ReadProblem::Link | ReadProblem::Unreadable(_) => {
                    unreadable(p.sentence(id))
                }
            })
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|e| RawFile {
                        path: e.path,
                        bytes: e.bytes,
                        link: e.link,
                    })
                    .collect()
            })
    });

    type CheckedDiskPack = (CheckedThemePack, Vec<(String, Vec<u8>)>);
    let checked_res: Result<CheckedDiskPack, ThemePackRefusal> = walked.and_then(|raw_files| {
        let entries: Vec<ThemePackEntry<'_>> = raw_files
            .iter()
            .map(|f| ThemePackEntry {
                path: &f.path,
                bytes: &f.bytes,
                link: f.link,
            })
            .collect();
        let cx = ThemeCheckContext {
            contract: &core.contract,
            base: &core.base_theme,
            core_version: CORE_VERSION,
            builtin: false,
            installed: true,
        };
        let checked = check_theme_pack(&entries, &cx)?;
        if checked.manifest.id.as_str() != id {
            return Err(unreadable(
                "The manifest names another theme than its folder.",
            ));
        }
        let mut disk_files: Vec<(String, Vec<u8>)> = raw_files
            .into_iter()
            .filter(|f| f.path != PACK_INSTALL_RECORD_FILE)
            .map(|f| (f.path, f.bytes))
            .collect();
        disk_files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok((checked, disk_files))
    });

    let (checked, disk_files) = match checked_res {
        Ok(pair) => pair,
        Err(refusal) => {
            let manifest = best_manifest.unwrap_or_else(|| stand_in_manifest(id, &refusal));
            let compatibility = match &refusal {
                ThemePackRefusal::NeedsNewerCore { core, min } => {
                    ExtensionCompatibility::NeedsNewerCore {
                        core: core.clone(),
                        min: min.clone(),
                    }
                }
                ThemePackRefusal::UnsupportedSchemaVersion { schema_version } => {
                    ExtensionCompatibility::UnsupportedSchemaVersion {
                        schema_version: *schema_version,
                    }
                }
                ThemePackRefusal::Unreadable { .. }
                | ThemePackRefusal::UnsafeId { .. }
                | ThemePackRefusal::BuiltinTheme { .. }
                | ThemePackRefusal::InvalidManifest { .. }
                | ThemePackRefusal::TooLarge { .. }
                | ThemePackRefusal::InvalidValue { .. }
                | ThemePackRefusal::OutOfBounds { .. }
                | ThemePackRefusal::BadAsset { .. }
                | ThemePackRefusal::LowContrast { .. }
                | ThemePackRefusal::TouchesMismatch { .. }
                | ThemePackRefusal::SecretFound { .. }
                | ThemePackRefusal::RawCssInvalid { .. }
                | ThemePackRefusal::RawCssOff
                | ThemePackRefusal::NothingToUse
                | ThemePackRefusal::NoticeNotConfirmed
                | ThemePackRefusal::AlreadyInstalled { .. }
                | ThemePackRefusal::NotInstalled { .. }
                | ThemePackRefusal::TooManyPacks { .. } => extension_compatibility(
                    manifest.schema_version,
                    THEME_PACK_SCHEMA_VERSION,
                    &manifest.core,
                    CORE_VERSION,
                ),
            };
            let view = InstalledThemePack {
                manifest,
                compatibility,
                report: ThemePackReport::default(),
                record: record.unwrap_or_else(default_record),
                compiled_hash: None,
                preview_path: None,
                app_icon_path: None,
                raw_css: None,
                unusable: Some(Box::new(refusal.clone())),
            };
            return LoadedInstalled {
                view,
                compiled: Err(refusal),
                disk_files: Vec::new(),
                checked_assets: Vec::new(),
                raw_css_text: None,
                raw_css_active: false,
            };
        }
    };

    let Some(record) = record else {
        let refusal = unreadable("It has no install record: it was not installed through the app.");
        let raw_css = checked
            .raw_css
            .as_deref()
            .map(|css| raw_css_notice(&checked.manifest, css, raw_css_mode.text));
        let view = InstalledThemePack {
            manifest: checked.manifest,
            compatibility: checked.compatibility,
            report: checked.report,
            record: default_record(),
            compiled_hash: None,
            preview_path: None,
            app_icon_path: None,
            raw_css,
            unusable: Some(Box::new(refusal.clone())),
        };
        return LoadedInstalled {
            view,
            compiled: Err(refusal),
            disk_files,
            checked_assets: Vec::new(),
            raw_css_text: None,
            raw_css_active: false,
        };
    };

    let cache_key = CacheKey {
        data_dir: data_dir.to_path_buf(),
        id: id.to_owned(),
        content_hash: files_content_hash(&disk_files),
        contract_hash: core.contract_hash.clone(),
        base_hash: core.base_hash.clone(),
    };
    let compiled_res = if let Some(hit) = cache_get(&cache_key) {
        Ok(hit)
    } else {
        compile_checked(core, &checked, &disk_files, CompileScope::Root).map(|c| {
            let arc = Arc::new(c);
            cache_put(cache_key, Arc::clone(&arc));
            arc
        })
    };

    let raw_css = checked
        .raw_css
        .as_deref()
        .map(|css| raw_css_notice(&checked.manifest, css, raw_css_mode.text));
    let raw_css_text = checked.raw_css;
    let checked_assets = checked
        .assets
        .iter()
        .map(|a| (a.file.clone(), a.id.clone(), a.media_type))
        .collect();
    let mut report = checked.report;

    match compiled_res {
        Ok(compiled) => {
            if !compiled.contrast.is_empty() {
                report.contrast.clone_from(&compiled.contrast);
            }
            let raw_css_active = raw_css_mode.activation == RawCssActivation::Active
                && raw_css.as_ref().is_some_and(|n| {
                    record.confirmed_raw_css_notice_hash.as_ref() == Some(&n.notice_hash)
                });
            if let Some(rc) = report.raw_css.as_mut() {
                rc.used = raw_css_active;
            }
            let preview_path = checked.manifest.preview.as_deref().and_then(|pid| {
                compiled
                    .pack
                    .assets
                    .iter()
                    .find(|a| !a.generated && a.id == pid)
                    .map(|a| a.path.clone())
            });
            let app_icon_path = compiled.pack.app_icon_path.clone();
            let view = InstalledThemePack {
                manifest: checked.manifest,
                compatibility: checked.compatibility,
                report,
                record,
                compiled_hash: Some(compiled.pack.compiled_hash.clone()),
                preview_path,
                app_icon_path,
                raw_css,
                unusable: None,
            };
            LoadedInstalled {
                view,
                compiled: Ok(compiled),
                disk_files,
                checked_assets,
                raw_css_text,
                raw_css_active,
            }
        }
        Err(refusal) => {
            let view = InstalledThemePack {
                manifest: checked.manifest,
                compatibility: checked.compatibility,
                report,
                record,
                compiled_hash: None,
                preview_path: None,
                app_icon_path: None,
                raw_css,
                unusable: Some(Box::new(refusal.clone())),
            };
            LoadedInstalled {
                view,
                compiled: Err(refusal),
                disk_files,
                checked_assets,
                raw_css_text: None,
                raw_css_active: false,
            }
        }
    }
}

/// Loads the currently installed pack when present and usable, so callers inspecting existing
/// manifest metadata and disk hashes only load from disk once.
fn load_existing_usable_pack(
    data_dir: &Path,
    store: &PackStore,
    core: &CoreThemes,
    id: &str,
) -> Option<LoadedInstalled> {
    if !store.contains(id) {
        return None;
    }
    let loaded = load_installed_pack(data_dir, store, core, id, RawCssMode::INACTIVE_OMIT);
    loaded.view.unusable.is_none().then_some(loaded)
}

fn loaded_matches_notice_hash(loaded: &LoadedInstalled, notice_hash: &Blake3Hash) -> bool {
    !loaded.disk_files.is_empty() && files_notice_hash(&loaded.disk_files) == *notice_hash
}

// ----- HTTP helpers & route handlers -----

async fn read_json_body(body: Body) -> Answer<Value> {
    let Ok(bytes) = to_bytes(body, THEME_PACK_BODY_MAX_BYTES).await else {
        let max = cap_usize(THEME_PACK_BODY_MAX_BYTES);
        let refusal = ThemePackRefusal::TooLarge {
            path: String::new(),
            size: cap_usize(THEME_PACK_BODY_MAX_BYTES + 1),
            max,
            unit: ThemeSizeUnit::Bytes,
        };
        let detail = format!("The request is larger than a theme pack may be ({max} bytes).");
        return Err(envelope(StatusCode::PAYLOAD_TOO_LARGE, detail, refusal));
    };
    parse_pack_json(&bytes)
        .map_err(|p| refused(unreadable(format!("The request {}", p.sentence()))))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Answer<T> + Send + 'static,
) -> Answer<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|err| Err(internal(err)))
}

async fn list(State(state): State<AppState>) -> Answer<Json<ThemesListResponse>> {
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    blocking(move || {
        let core = CoreThemes::load()?;
        let raw_css_mode =
            RawCssMode::from_switch(raw_css_switch_on_sync(&data_dir), RawCssTextMode::OmitText);
        let installed = installed_ids(&store, &core.contract)
            .into_iter()
            .map(|id| load_installed_pack(&data_dir, &store, &core, &id, raw_css_mode).view)
            .collect();
        Ok(Json(ThemesListResponse {
            core_version: CORE_VERSION.to_owned(),
            contract_version: core.contract.version,
            builtin: BuiltinTheme {
                id: ThemePackId::new(BUILTIN_THEME_ID),
                name: core.base_manifest.name,
                modes: core.base_manifest.modes,
            },
            default_pack: core.default_pack,
            installed,
        }))
    })
    .await
}

async fn preview(State(state): State<AppState>, body: Body) -> Answer<Json<ThemePackPreview>> {
    let source_val = read_json_body(body).await?;
    let prepared_source = prepare_source_async(source_val, &state.plugin_clone_dir)
        .await
        .map_err(refused)?;
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    blocking(move || {
        let core = match CoreThemes::load() {
            Ok(core) => core,
            Err(resp) => {
                prepared_source.cleanup_blocking();
                return Err(resp);
            }
        };
        let raw_res = read_prepared_source(&prepared_source, &core.contract);
        prepared_source.cleanup_blocking();
        let raw_files = raw_res.map_err(refused)?;
        let mut prepared = check_and_prepare_with_options(
            &core,
            &raw_files,
            CheckOptions {
                compatibility: CompatibilityMode::AllowNewerCorePreview,
                raw_css_text: RawCssTextMode::IncludeText,
            },
        )
        .map_err(refused)?;

        let id = prepared.checked.manifest.id.as_str();
        let existing_loaded = load_existing_usable_pack(&data_dir, &store, &core, id);
        let existing = existing_loaded.as_ref().map(|loaded| &loaded.view.manifest);
        let replaces_version = existing.map(|m| m.version.clone());
        let replaces_author = existing
            .filter(|m| m.author != prepared.checked.manifest.author)
            .map(|m| m.author.clone());
        let new_touches = match existing {
            Some(old) => {
                let old_set: BTreeSet<ThemePackTouch> = old.touches.iter().copied().collect();
                prepared
                    .checked
                    .touches
                    .iter()
                    .copied()
                    .filter(|t| !old_set.contains(t))
                    .collect()
            }
            None => Vec::new(),
        };
        let unchanged = existing_loaded
            .as_ref()
            .is_some_and(|loaded| loaded_matches_notice_hash(loaded, &prepared.notice.notice_hash));

        let compiled = match &prepared.checked.compatibility {
            ExtensionCompatibility::Compatible | ExtensionCompatibility::Outdated { .. } => {
                let compiled = compile_checked(
                    &core,
                    &prepared.checked,
                    &prepared.files,
                    CompileScope::Preview,
                )
                .map_err(refused)?;
                if !compiled.contrast.is_empty() {
                    prepared.checked.report.contrast = compiled.contrast;
                }
                Some(Box::new(compiled.pack))
            }
            ExtensionCompatibility::NeedsNewerCore { .. }
            | ExtensionCompatibility::UnsupportedSchemaVersion { .. } => None,
        };

        Ok(Json(ThemePackPreview {
            manifest: prepared.checked.manifest,
            compatibility: prepared.checked.compatibility,
            report: prepared.checked.report,
            notice: prepared.notice,
            replaces_version,
            replaces_author,
            new_touches,
            unchanged,
            compiled,
        }))
    })
    .await
}

struct ParsedInstallRequest {
    source: Value,
    confirmed_notice_hash: Blake3Hash,
    replace: bool,
    confirmed_raw_css_notice_hash: Option<Blake3Hash>,
    dev: bool,
}

fn parse_install_request(value: Value) -> Result<ParsedInstallRequest, ThemePackRefusal> {
    let mut obj = match value {
        Value::Object(map) => map,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            return Err(unreadable("The install request is not a JSON object."));
        }
    };
    let source = obj
        .remove("source")
        .ok_or_else(|| unreadable("The install request has no source."))?;
    let hash_str = obj
        .remove("confirmed_notice_hash")
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(|| unreadable("The install request has no confirmed_notice_hash."))?;
    let replace = match obj.remove("replace") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => b,
        Some(_) => {
            return Err(unreadable(
                "The install request's replace is not a boolean.",
            ));
        }
    };
    let dev = match obj.remove("dev") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => b,
        Some(_) => return Err(unreadable("The install request's dev is not a boolean.")),
    };
    let confirmed_raw_css_notice_hash = match obj.remove("confirmed_raw_css_notice_hash") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(Blake3Hash::new(s)),
        Some(_) => {
            return Err(unreadable(
                "The install request's confirmed_raw_css_notice_hash is not text.",
            ));
        }
    };
    Ok(ParsedInstallRequest {
        source,
        confirmed_notice_hash: Blake3Hash::new(hash_str),
        replace,
        confirmed_raw_css_notice_hash,
        dev,
    })
}

async fn install(
    State(state): State<AppState>,
    body: Body,
) -> Answer<(StatusCode, Json<InstalledThemePack>)> {
    let raw_body = read_json_body(body).await?;
    let request = parse_install_request(raw_body).map_err(refused)?;
    let raw_css_enabled = read_user_settings(&state.data_dir)
        .await
        .ok()
        .and_then(|s| s.appearance)
        .and_then(|a| a.raw_theme_css)
        .unwrap_or(false);
    if request.confirmed_raw_css_notice_hash.is_some() && !raw_css_enabled {
        return Err(refused(ThemePackRefusal::RawCssOff));
    }
    let prepared_source = prepare_source_async(request.source, &state.plugin_clone_dir)
        .await
        .map_err(refused)?;
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    let result = blocking(move || {
        let core = match CoreThemes::load() {
            Ok(core) => core,
            Err(resp) => {
                prepared_source.cleanup_blocking();
                return Err(resp);
            }
        };
        let raw_res = read_prepared_source(&prepared_source, &core.contract);
        prepared_source.cleanup_blocking();
        let raw_files = raw_res.map_err(refused)?;
        let prepared = check_and_prepare_with_options(
            &core,
            &raw_files,
            CheckOptions {
                compatibility: CompatibilityMode::Strict,
                raw_css_text: RawCssTextMode::IncludeText,
            },
        )
        .map_err(refused)?;

        if let ExtensionCompatibility::NeedsNewerCore { core, min } =
            &prepared.checked.compatibility
        {
            return Err(refused(ThemePackRefusal::NeedsNewerCore {
                core: core.clone(),
                min: min.clone(),
            }));
        }
        if prepared.notice.notice_hash != request.confirmed_notice_hash {
            return Err(refused(ThemePackRefusal::NoticeNotConfirmed));
        }
        if let Some(given_raw) = &request.confirmed_raw_css_notice_hash {
            let expected = prepared.notice.raw_css.as_ref().map(|r| &r.notice_hash);
            if expected != Some(given_raw) {
                return Err(refused(ThemePackRefusal::NoticeNotConfirmed));
            }
        }
        // Verify compile succeeds and fits within `compiled_bytes` before writing anything.
        let _ = compile_checked(
            &core,
            &prepared.checked,
            &prepared.files,
            CompileScope::Root,
        )
        .map_err(refused)?;

        let id = prepared.checked.manifest.id.as_str();
        let _writes = store.writing();
        let existing_loaded = load_existing_usable_pack(&data_dir, &store, &core, id);
        let status = if let Some(current) = existing_loaded
            .as_ref()
            .filter(|loaded| loaded_matches_notice_hash(loaded, &prepared.notice.notice_hash))
        {
            if let Some(given_raw) = request.confirmed_raw_css_notice_hash
                && current.view.record.confirmed_raw_css_notice_hash.as_ref() != Some(&given_raw)
            {
                let mut record = current.view.record.clone();
                record.confirmed_raw_css_notice_hash = Some(given_raw);
                let written: Vec<(&str, &[u8])> = current
                    .disk_files
                    .iter()
                    .map(|(p, b)| (p.as_str(), b.as_slice()))
                    .collect();
                store
                    .install_tree(id, &written, &record)
                    .map_err(internal)?;
            }
            StatusCode::OK
        } else {
            if existing_loaded.is_some() && !request.replace {
                return Err(refused(ThemePackRefusal::AlreadyInstalled {
                    id: prepared.checked.manifest.id.clone(),
                }));
            }
            let max_installed = core.contract.assets.limits.installed_themes;
            if !store.contains(id)
                && u64::try_from(installed_ids(&store, &core.contract).len()).unwrap_or(u64::MAX)
                    >= max_installed
            {
                return Err(refused(ThemePackRefusal::TooManyPacks {
                    max: cap_u64(max_installed),
                }));
            }
            let origin = if request.dev {
                ThemePackOrigin::Dev
            } else {
                ThemePackOrigin::User
            };
            let record = ThemePackInstallRecord {
                pack: PackInstallRecord {
                    installed_at_utc_ms: now_utc_ms(),
                    confirmed_notice_hash: prepared.notice.notice_hash.clone(),
                    content_hash: prepared.content_hash.clone(),
                },
                origin,
                confirmed_raw_css_notice_hash: request.confirmed_raw_css_notice_hash,
            };
            let written: Vec<(&str, &[u8])> = prepared
                .files
                .iter()
                .map(|(p, b)| (p.as_str(), b.as_slice()))
                .collect();
            store
                .install_tree(id, &written, &record)
                .map_err(internal)?;
            cache_evict(&data_dir, id);
            StatusCode::CREATED
        };
        let installed = load_installed_pack(
            &data_dir,
            &store,
            &core,
            id,
            RawCssMode::from_switch(raw_css_enabled, RawCssTextMode::IncludeText),
        )
        .view;
        Ok((status, Json(installed)))
    })
    .await?;
    sync_active_theme_icon(&state).await;
    Ok(result)
}

async fn read_one(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Answer<Json<InstalledThemePack>> {
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    blocking(move || {
        let core = CoreThemes::load()?;
        require_installed_id(&store, &core.contract, &id)?;
        let raw_css_mode = RawCssMode::from_switch(
            raw_css_switch_on_sync(&data_dir),
            RawCssTextMode::IncludeText,
        );
        Ok(Json(
            load_installed_pack(&data_dir, &store, &core, &id, raw_css_mode).view,
        ))
    })
    .await
}

async fn compiled(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Answer<Json<CompiledThemePack>> {
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    blocking(move || {
        let core = CoreThemes::load()?;
        require_installed_id(&store, &core.contract, &id)?;
        let raw_css_mode =
            RawCssMode::from_switch(raw_css_switch_on_sync(&data_dir), RawCssTextMode::OmitText);
        let loaded = load_installed_pack(&data_dir, &store, &core, &id, raw_css_mode);
        let compiled = loaded.compiled.map_err(refused)?;
        let mut pack = compiled.pack.clone();
        if loaded.raw_css_active
            && let Some(css) = loaded.raw_css_text.as_deref()
        {
            let hash = blake3::hash(css.as_bytes()).to_hex();
            pack.raw_css_path = Some(format!("/api/themes/{id}/raw/{hash}.css"));
        } else {
            pack.raw_css_path = None;
        }
        Ok(Json(pack))
    })
    .await
}

struct ParsedRawCssConsentRequest {
    use_raw_css: bool,
    confirmed_notice_hash: Option<Blake3Hash>,
}

fn parse_raw_css_consent_request(
    value: Value,
) -> Result<ParsedRawCssConsentRequest, ThemePackRefusal> {
    let mut obj = match value {
        Value::Object(map) => map,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            return Err(unreadable("The raw CSS request is not a JSON object."));
        }
    };
    let use_raw_css = obj
        .remove("use")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| unreadable("The raw CSS request's use is not a boolean."))?;
    let confirmed_notice_hash = match obj.remove("confirmed_notice_hash") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(Blake3Hash::new(s)),
        Some(_) => {
            return Err(unreadable(
                "The raw CSS request's confirmed_notice_hash is not text.",
            ));
        }
    };
    Ok(ParsedRawCssConsentRequest {
        use_raw_css,
        confirmed_notice_hash,
    })
}

async fn set_raw_css_consent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Body,
) -> Answer<Json<InstalledThemePack>> {
    let raw_body = read_json_body(body).await?;
    let request = parse_raw_css_consent_request(raw_body).map_err(refused)?;
    let raw_css_enabled = read_user_settings(&state.data_dir)
        .await
        .ok()
        .and_then(|s| s.appearance)
        .and_then(|a| a.raw_theme_css)
        .unwrap_or(false);
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    blocking(move || {
        if !raw_css_enabled {
            return Err(refused(ThemePackRefusal::RawCssOff));
        }
        let core = CoreThemes::load()?;
        let _writes = store.writing();
        require_installed_id(&store, &core.contract, &id)?;
        let loaded = load_installed_pack(&data_dir, &store, &core, &id, RawCssMode::ACTIVE_INCLUDE);
        let _ = loaded.compiled.map_err(refused)?;
        let next_hash = if request.use_raw_css {
            let expected = loaded.view.raw_css.as_ref().map(|n| &n.notice_hash);
            if expected.is_some() && request.confirmed_notice_hash.as_ref() == expected {
                request.confirmed_notice_hash
            } else {
                return Err(refused(ThemePackRefusal::NoticeNotConfirmed));
            }
        } else {
            None
        };
        if loaded.view.record.confirmed_raw_css_notice_hash != next_hash {
            let mut record = loaded.view.record;
            record.confirmed_raw_css_notice_hash = next_hash;
            let written: Vec<(&str, &[u8])> = loaded
                .disk_files
                .iter()
                .map(|(p, b)| (p.as_str(), b.as_slice()))
                .collect();
            store
                .install_tree(&id, &written, &record)
                .map_err(internal)?;
            return Ok(Json(
                load_installed_pack(&data_dir, &store, &core, &id, RawCssMode::ACTIVE_INCLUDE).view,
            ));
        }
        Ok(Json(loaded.view))
    })
    .await
}

fn raw_css_response(bytes: Vec<u8>) -> Response {
    let mut response = (StatusCode::OK, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/css; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(IMMUTABLE_CACHE_CONTROL),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn serve_raw_css(
    State(state): State<AppState>,
    AxumPath((id, file)): AxumPath<(String, String)>,
) -> Answer<Response> {
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    blocking(move || {
        let not_found = || Spec002ApiError::not_found("Theme raw CSS not found.").into_response();
        if !is_theme_raw_css_file(&id, &file) {
            return Err(not_found());
        }
        if !raw_css_switch_on_sync(&data_dir) {
            return Err(not_found());
        }
        let core = CoreThemes::load()?;
        if core.contract.is_reserved_id(&id) || !store.contains(&id) {
            return Err(not_found());
        }
        let Some(hash) = file.strip_suffix(".css") else {
            return Err(not_found());
        };
        let loaded = load_installed_pack(&data_dir, &store, &core, &id, RawCssMode::ACTIVE_OMIT);
        if !loaded.raw_css_active {
            return Err(not_found());
        }
        let Some(css) = loaded.raw_css_text else {
            return Err(not_found());
        };
        if blake3::hash(css.as_bytes()).to_hex().as_str() != hash {
            return Err(not_found());
        }
        Ok(raw_css_response(css.into_bytes()))
    })
    .await
}

fn extension_for_media_type(media_type: &str) -> Option<&'static str> {
    Some(match media_type {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        "font/woff2" => "woff2",
        "audio/ogg" => "ogg",
        "audio/wav" => "wav",
        _ => return None,
    })
}

fn asset_response(media_type: &str, bytes: Vec<u8>) -> Answer<Response> {
    let content_type =
        HeaderValue::from_str(media_type).map_err(|_| internal("invalid asset media type"))?;
    let mut response = (StatusCode::OK, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(IMMUTABLE_CACHE_CONTROL),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    Ok(response)
}

async fn serve_asset(
    State(state): State<AppState>,
    AxumPath((id, file)): AxumPath<(String, String)>,
) -> Answer<Response> {
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    blocking(move || {
        let core = CoreThemes::load()?;
        require_installed_id(&store, &core.contract, &id)?;
        if !is_theme_asset_file(&id, &file) {
            return Err(Spec002ApiError::not_found("Theme asset not found.").into_response());
        }
        let Some((hash, ext)) = file.split_once('.') else {
            return Err(Spec002ApiError::not_found("Theme asset not found.").into_response());
        };
        let loaded = load_installed_pack(&data_dir, &store, &core, &id, RawCssMode::INACTIVE_OMIT);
        let compiled = loaded.compiled.map_err(refused)?;

        // Check packaged assets first (by BLAKE3 hash and verified media-type extension).
        for (asset_file, _asset_id, media_type) in &loaded.checked_assets {
            if extension_for_media_type(media_type) != Some(ext) {
                continue;
            }
            if let Some((_, bytes)) = loaded.disk_files.iter().find(|(p, _)| p == asset_file)
                && blake3::hash(bytes).to_hex().as_str() == hash
            {
                return asset_response(media_type, bytes.clone());
            }
        }
        // Check compiler-generated SVG pictures (frames, marks, tiles).
        if ext == "svg" {
            for (asset, bytes) in &compiled.generated {
                if asset.hash.as_str() == hash {
                    return asset_response("image/svg+xml", bytes.clone());
                }
            }
        }
        Err(Spec002ApiError::not_found("Theme asset not found.").into_response())
    })
    .await
}

async fn remove(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Answer<StatusCode> {
    let data_dir = state.data_dir.clone();
    let store = store(&state);
    let status = blocking(move || {
        let core = CoreThemes::load()?;
        let _writes = store.writing();
        require_installed_id(&store, &core.contract, &id)?;
        let was_bundled = store
            .open(&id)
            .ok()
            .and_then(|f| f.record_as::<ThemePackInstallRecord>())
            .is_some_and(|r| r.origin == ThemePackOrigin::Bundled);
        let removed = store.remove(&id).map_err(internal)?;
        if removed {
            crate::bundled_themes::mark_bundled_removed_if_bundled(&data_dir, &id, was_bundled);
        }
        cache_evict(&data_dir, &id);
        Ok(StatusCode::NO_CONTENT)
    })
    .await?;
    sync_active_theme_icon(&state).await;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_asset_file_validator_is_strict() {
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(is_theme_asset_file("kiln", &format!("{hash}.png")));
        assert!(is_theme_asset_file("ink_2", &format!("{hash}.svg")));
        assert!(!is_theme_asset_file("kiln", &format!("{hash}.html")));
        assert!(!is_theme_asset_file("kiln", "short.png"));
        assert!(!is_theme_asset_file("../kiln", &format!("{hash}.png")));
        assert!(!is_theme_asset_file("con", &format!("{hash}.png")));
    }

    #[test]
    fn theme_raw_css_file_validator_and_headers_are_strict() {
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(is_theme_raw_css_file("kiln", &format!("{hash}.css")));
        assert!(is_theme_raw_css_file("ink_2", &format!("{hash}.css")));
        assert!(!is_theme_raw_css_file("kiln", &format!("{hash}.html")));
        assert!(!is_theme_raw_css_file("kiln", &format!("{hash}.png")));
        assert!(!is_theme_raw_css_file("kiln", "short.css"));
        assert!(!is_theme_raw_css_file("../kiln", &format!("{hash}.css")));
        assert!(!is_theme_raw_css_file("con", &format!("{hash}.css")));

        let resp = raw_css_response(b".a { color: red; }\n".to_vec());
        assert_eq!(resp.status(), StatusCode::OK);
        let headers = resp.headers();
        assert_eq!(
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/css; charset=utf-8")
        );
        assert_eq!(
            headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some(IMMUTABLE_CACHE_CONTROL)
        );
    }

    #[test]
    fn asset_response_sets_safe_headers_for_generated_svg() -> Result<(), Box<dyn std::error::Error>>
    {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"></svg>"#;
        let resp =
            asset_response("image/svg+xml", svg.to_vec()).map_err(|_| "expected ok response")?;
        assert_eq!(resp.status(), StatusCode::OK);
        let headers = resp.headers();
        assert_eq!(
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/svg+xml")
        );
        assert_eq!(
            headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        assert_eq!(
            headers
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some("sandbox")
        );
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some(IMMUTABLE_CACHE_CONTROL)
        );
        Ok(())
    }

    #[test]
    fn resolve_active_theme_icon_loads_core_and_installed_pack_exactly_once()
    -> Result<(), Box<dyn std::error::Error>> {
        let chunk = |kind: &[u8; 4], body: &[u8]| -> Vec<u8> {
            let mut out = u32::try_from(body.len())
                .unwrap_or(0)
                .to_be_bytes()
                .to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);
            out
        };
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]));
        png.extend_from_slice(&chunk(b"IDAT", &[]));
        png.extend_from_slice(&chunk(b"IEND", &[]));

        let tmp = tempfile::TempDir::new()?;
        let core = CoreThemes::load_inner(None)?;
        let manifest = serde_json::json!({
            "schema_version": 1,
            "id": "single_load_icon",
            "name": "Single Load Icon",
            "version": "1.0.0",
            "author": "Prometheon",
            "core": { "min": "0.1.0" },
            "contract": 1,
            "modes": ["dark"],
            "theme": "theme.json",
            "touches": ["tokens", "images"],
            "assets": [
                { "id": "dock_icon", "kind": "image", "file": "assets/app-icon.png" }
            ],
            "app_icon": "dock_icon"
        });
        let theme = serde_json::json!({
            "tokens": { "shared": { "radius": { "md": 6 } } }
        });
        let raw_files = vec![
            RawFile {
                path: THEME_MANIFEST_FILE.to_owned(),
                bytes: serde_json::to_vec_pretty(&manifest)?,
                link: false,
            },
            RawFile {
                path: THEME_DEFAULT_THEME_FILE.to_owned(),
                bytes: serde_json::to_vec_pretty(&theme)?,
                link: false,
            },
            RawFile {
                path: "assets/app-icon.png".to_owned(),
                bytes: png,
                link: false,
            },
        ];
        let prepared = check_and_prepare_with_options(
            &core,
            &raw_files,
            CheckOptions {
                compatibility: CompatibilityMode::Strict,
                raw_css_text: RawCssTextMode::OmitText,
            },
        )
        .map_err(|r| format!("check_and_prepare failed: {r:?}"))?;
        let record = ThemePackInstallRecord {
            pack: PackInstallRecord {
                installed_at_utc_ms: now_utc_ms(),
                confirmed_notice_hash: prepared.notice.notice_hash.clone(),
                content_hash: prepared.content_hash.clone(),
            },
            origin: ThemePackOrigin::User,
            confirmed_raw_css_notice_hash: None,
        };
        let written: Vec<(&str, &[u8])> = prepared
            .files
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_slice()))
            .collect();
        let pack_store = PackStore::new(tmp.path(), THEME_PACKS_DIR);
        let _writes = pack_store.writing();
        pack_store.install_tree("single_load_icon", &written, &record)?;
        drop(_writes);

        // Reset thread-local counters right before calling `resolve_active_theme_icon_with_hash`.
        pack_io::reset_test_core_loads();
        TEST_PACK_LOADS.with(|c| c.set(0));

        let chosen = ThemePackId::new("single_load_icon");
        let (icon, hash) = resolve_active_theme_icon_with_hash(tmp.path(), Some(&chosen));

        assert_eq!(
            pack_io::test_core_loads(),
            1,
            "CoreThemes::load_inner must execute exactly once per active theme icon resolution"
        );
        assert_eq!(
            TEST_PACK_LOADS.with(std::cell::Cell::get),
            1,
            "load_installed_pack must execute exactly once per active theme icon resolution"
        );
        let expected_icon_bytes = prepared
            .files
            .iter()
            .find(|(p, _)| p == "assets/app-icon.png")
            .map(|(_, b)| Blake3Hash::new(blake3::hash(b).to_hex().to_string()));
        assert_eq!(hash, expected_icon_bytes);
        match icon {
            ActiveThemeIcon::Custom { theme_id, png_path } => {
                assert_eq!(theme_id, chosen);
                assert!(png_path.is_file());
                assert!(png_path.ends_with("assets/app-icon.png"));
            }
            ActiveThemeIcon::Default => {
                return Err(
                    "expected ActiveThemeIcon::Custom for installed theme with app_icon".into(),
                );
            }
        }

        // Built-in `base` choice returns Default without loading any pack.
        pack_io::reset_test_core_loads();
        TEST_PACK_LOADS.with(|c| c.set(0));
        let base_id = ThemePackId::new(BUILTIN_THEME_ID);
        assert_eq!(
            resolve_active_theme_icon_with_hash(tmp.path(), Some(&base_id)),
            (ActiveThemeIcon::Default, None)
        );
        assert_eq!(pack_io::test_core_loads(), 0);
        assert_eq!(TEST_PACK_LOADS.with(std::cell::Cell::get), 0);
        Ok(())
    }
}

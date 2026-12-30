//! Boot-time installation of bundled theme packs (EPC-025, PACK-05; D-108).
//!
//! - Only packs listed in `definitions/bundled-themes.json` (`"bundled"`) and present in the
//!   bundled themes folder are considered: each may be a single-file pack
//!   (`<id>.prometheon-theme-pack.json`) or a folder (`<id>/` holding `prometheon-theme.json`).
//! - Every candidate passes the exact normal install checks (`check_and_prepare` +
//!   `compile_checked`) and is written through [`PackStore`] with `origin: Bundled` and no raw
//!   CSS consent.
//! - A pack the user removed is recorded in `{data_dir}/themes/.removed-bundled.json` (a dotfile
//!   ignored by [`PackStore::ids`] and [`PackStore::recover`]) and is never reinstalled on start.
//! - A refused bundled pack is sanitized (no host paths or URLs) and recorded in diagnostics for
//!   `GET /api/diagnostics` (`extensions.themes.refused_bundled`); daemon startup continues so the
//!   app starts on `base` (or another usable pack).
//! - Nothing is ever installed from a GET handler.

use std::{
    collections::{BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

use flow_contracts::{
    Blake3Hash, DiagnosticRefusedThemePack, ExtensionCompatibility, PackInstallRecord,
    THEME_PACKS_DIR, ThemePackId, ThemePackInstallRecord, ThemePackOrigin, ThemePackRefusal,
    now_utc_ms,
};
use flow_engine::theme_compile::CompileScope;
use serde_json::{Value, json};

use crate::{
    definitions::load_bundled_themes_json_from,
    diagnostics::sanitize_refusal,
    pack_store::PackStore,
    storage_compat::{create_private_dirs, make_file_private},
    themes_routes::{
        is_safe_theme_id,
        pack_io::{CoreThemes, check_and_prepare, compile_checked, read_source_value},
    },
};

/// Folder name inside the app's resources directory holding packaged bundled theme packs.
pub const BUNDLED_THEMES_RESOURCE_DIR: &str = "bundled-themes";

/// Environment variable pointing to a bundled themes directory (for dev/tests/custom layouts).
pub const BUNDLED_THEMES_DIR_ENV: &str = "FLOW_BUNDLED_THEMES_DIR";

/// File suffix for packaged single-file theme packs.
pub const THEME_PACK_FILE_SUFFIX: &str = ".prometheon-theme-pack.json";

/// Dotfile inside `{data_dir}/themes/` recording bundled pack ids removed by the user.
pub const REMOVED_BUNDLED_FILE: &str = ".removed-bundled.json";

/// Upper bound on reading [`REMOVED_BUNDLED_FILE`].
const REMOVED_BUNDLED_MAX_BYTES: u64 = 64 * 1024;

static REFUSED_BUNDLED: LazyLock<Mutex<HashMap<PathBuf, Vec<DiagnosticRefusedThemePack>>>> =
    LazyLock::new(Default::default);

fn canonical_key(data_dir: &Path) -> PathBuf {
    fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
}

fn is_blank_path(path: &Path) -> bool {
    path.as_os_str().is_empty() || path.to_str().is_some_and(|s| s.trim().is_empty())
}

/// Records the bundled theme refusals seen during boot for `data_dir` (read-only lookup in
/// `GET /api/diagnostics`).
pub(crate) fn record_refused_bundled(data_dir: &Path, refused: Vec<DiagnosticRefusedThemePack>) {
    let key = canonical_key(data_dir);
    let mut guard = crate::lock::lock_mutex(&REFUSED_BUNDLED);
    if refused.is_empty() {
        guard.remove(&key);
    } else {
        guard.insert(key, refused);
    }
}

/// Clears boot-time refused bundled theme entries recorded for `data_dir`.
pub(crate) fn clear_refused_bundled(data_dir: &Path) {
    let key = canonical_key(data_dir);
    crate::lock::lock_mutex(&REFUSED_BUNDLED).remove(&key);
}

/// Strictly read-only lookup of bundled packs refused at boot for `data_dir`.
#[must_use]
pub(crate) fn refused_bundled_for(data_dir: &Path) -> Vec<DiagnosticRefusedThemePack> {
    let key = canonical_key(data_dir);
    crate::lock::lock_mutex(&REFUSED_BUNDLED)
        .get(&key)
        .cloned()
        .unwrap_or_default()
}

/// Parses the `"bundled"` list from `definitions/bundled-themes.json`, keeping unique safe ids in
/// order.
#[must_use]
pub fn parse_bundled_theme_ids(raw: &str) -> Vec<String> {
    let Ok(doc) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(items) = doc.get("bundled").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.as_str().map(str::trim) else {
            continue;
        };
        if is_safe_theme_id(id) && seen.insert(id.to_owned()) {
            out.push(id.to_owned());
        }
    }
    out
}

/// Resolves the directory containing packaged bundled theme packs:
/// 1. Explicit directory passed by the caller (e.g. Tauri's `resource_dir/bundled-themes`);
///    when given, no fallback is used so tests stay isolated.
/// 2. Non-blank `FLOW_BUNDLED_THEMES_DIR`.
/// 3. `bundled-themes/` beside the current executable.
#[must_use]
pub fn resolve_bundled_themes_dir(
    explicit: Option<&Path>,
    env_override: Option<&Path>,
    current_exe: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        return (!is_blank_path(dir) && dir.is_dir()).then(|| dir.to_path_buf());
    }
    if let Some(dir) = env_override
        && !is_blank_path(dir)
        && dir.is_dir()
    {
        return Some(dir.to_path_buf());
    }
    let exe_dir = current_exe.and_then(Path::parent)?;
    let beside_exe = exe_dir.join(BUNDLED_THEMES_RESOURCE_DIR);
    beside_exe.is_dir().then_some(beside_exe)
}

fn removed_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(THEME_PACKS_DIR).join(REMOVED_BUNDLED_FILE)
}

/// Strictly reads `{data_dir}/themes/.removed-bundled.json`. Returns an empty set only when the
/// file does not exist; returns an error on symlink, non-regular file, oversized file, I/O error,
/// or corrupt JSON so writers never silently overwrite damaged user data.
fn try_read_removed_bundled(data_dir: &Path) -> io::Result<BTreeSet<String>> {
    let path = removed_file_path(data_dir);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(err) => return Err(err),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a regular non-symlink file", path.display()),
        ));
    }
    if meta.len() > REMOVED_BUNDLED_MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} exceeds maximum size ({REMOVED_BUNDLED_MAX_BYTES} bytes)",
                path.display()
            ),
        ));
    }
    let raw = fs::read_to_string(&path)?;
    let parsed: Vec<String> = serde_json::from_str(&raw).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not valid JSON: {err}", path.display()),
        )
    })?;
    Ok(parsed
        .into_iter()
        .filter(|id| is_safe_theme_id(id))
        .collect())
}

/// Reads the set of bundled theme ids removed by the user (strictly read-only). On boot, a
/// corrupt file logs a warning and is treated as empty without touching disk.
#[must_use]
pub(crate) fn read_removed_bundled(data_dir: &Path) -> BTreeSet<String> {
    match try_read_removed_bundled(data_dir) {
        Ok(removed) => removed,
        Err(err) => {
            tracing::warn!(
                file = %removed_file_path(data_dir).display(),
                error = %err,
                "could not read removed bundled themes list; treating as empty for read-only lookup"
            );
            BTreeSet::new()
        }
    }
}

fn write_removed_bundled(data_dir: &Path, removed: &BTreeSet<String>) -> io::Result<()> {
    let dir = data_dir.join(THEME_PACKS_DIR);
    create_private_dirs(&dir)?;
    let path = dir.join(REMOVED_BUNDLED_FILE);
    let list: Vec<&str> = removed.iter().map(String::as_str).collect();
    let mut bytes = serde_json::to_vec_pretty(&list).map_err(io::Error::other)?;
    bytes.push(b'\n');
    let tmp = dir.join(format!(".removed-bundled.{}.tmp", uuid::Uuid::new_v4()));
    let written = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        make_file_private(&tmp)?;
        io::Write::write_all(&mut file, &bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, &path)?;
        crate::storage_compat::sync_parent_dir(&path);
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Records `id` in `{data_dir}/themes/.removed-bundled.json` when it was installed as a bundled
/// pack or is listed in `definitions/bundled-themes.json`. Refuses to overwrite a corrupt or
/// unreadable existing `.removed-bundled.json` file. Call while holding `store.writing()`.
pub(crate) fn record_bundled_removed_if_bundled(
    data_dir: &Path,
    id: &str,
    was_origin_bundled: bool,
) -> io::Result<()> {
    if !is_safe_theme_id(id) {
        return Ok(());
    }
    let configured = parse_bundled_theme_ids(&load_bundled_themes_json_from(None));
    if !was_origin_bundled && !configured.iter().any(|b| b == id) {
        return Ok(());
    }
    let mut removed = try_read_removed_bundled(data_dir)?;
    if !removed.insert(id.to_owned()) {
        return Ok(());
    }
    write_removed_bundled(data_dir, &removed)
}

/// Best-effort wrapper around [`record_bundled_removed_if_bundled`] for callers that cannot
/// surface a write error; still refuses to overwrite corrupt `.removed-bundled.json`.
pub(crate) fn mark_bundled_removed_if_bundled(data_dir: &Path, id: &str, was_origin_bundled: bool) {
    if let Err(err) = record_bundled_removed_if_bundled(data_dir, id, was_origin_bundled) {
        tracing::warn!(
            error = %err,
            id = %id,
            "refused or failed to update removed bundled themes file; existing file left untouched"
        );
    }
}

/// Candidate pack source found in `bundled_dir` without following a symlink at the final entry.
fn candidate_source(bundled_root: &Path, id: &str) -> Option<Value> {
    let file_path = bundled_root.join(format!("{id}{THEME_PACK_FILE_SUFFIX}"));
    if fs::symlink_metadata(&file_path).is_ok() {
        return Some(json!({ "kind": "file", "path": file_path }));
    }
    let folder_path = bundled_root.join(id);
    if fs::symlink_metadata(&folder_path).is_ok() {
        return Some(json!({ "kind": "folder", "path": folder_path }));
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BundledInstallOutcome {
    Absent,
    Unchanged,
    Installed,
    Updated,
}

fn install_one_bundled(
    store: &PackStore,
    core: &CoreThemes,
    bundled_root: &Path,
    id: &str,
    existing_content_hash: Option<&Blake3Hash>,
) -> Result<BundledInstallOutcome, ThemePackRefusal> {
    let Some(source) = candidate_source(bundled_root, id) else {
        return Ok(BundledInstallOutcome::Absent);
    };
    let raw_files = read_source_value(&source, &core.contract)?;
    let prepared = check_and_prepare(core, &raw_files, false, true)?;
    if prepared.checked.manifest.id.as_str() != id {
        return Err(ThemePackRefusal::InvalidManifest {
            field: "id".to_owned(),
            reason: "The manifest names another theme than the bundled entry.".to_owned(),
        });
    }
    if let ExtensionCompatibility::NeedsNewerCore { core: cur, min } =
        &prepared.checked.compatibility
    {
        return Err(ThemePackRefusal::NeedsNewerCore {
            core: cur.clone(),
            min: min.clone(),
        });
    }
    if existing_content_hash == Some(&prepared.content_hash) {
        return Ok(BundledInstallOutcome::Unchanged);
    }
    let _ = compile_checked(core, &prepared.checked, &prepared.files, CompileScope::Root)?;
    if existing_content_hash.is_none() {
        let max_installed = core.contract.assets.limits.installed_themes;
        let mut existing = store.ids();
        existing.retain(|name| is_safe_theme_id(name) && !core.contract.is_reserved_id(name));
        if u64::try_from(existing.len()).unwrap_or(u64::MAX) >= max_installed {
            return Err(ThemePackRefusal::TooManyPacks {
                max: u32::try_from(max_installed).unwrap_or(u32::MAX),
            });
        }
    }
    let record = ThemePackInstallRecord {
        pack: PackInstallRecord {
            installed_at_utc_ms: now_utc_ms(),
            confirmed_notice_hash: prepared.notice.notice_hash.clone(),
            content_hash: prepared.content_hash.clone(),
        },
        origin: ThemePackOrigin::Bundled,
        confirmed_raw_css_notice_hash: None,
    };
    let written: Vec<(&str, &[u8])> = prepared
        .files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    store
        .install_tree(id, &written, &record)
        .map_err(|err| ThemePackRefusal::Unreadable {
            detail: format!("Could not write bundled theme: {err}"),
        })?;
    Ok(if existing_content_hash.is_some() {
        BundledInstallOutcome::Updated
    } else {
        BundledInstallOutcome::Installed
    })
}

/// Installs each bundled pack listed in `definitions/bundled-themes.json` that is present in
/// `bundled_dir` and not previously removed by the user, and refreshes already-installed
/// [`ThemePackOrigin::Bundled`] packs whenever the bundled pack's content hash changes (never
/// overwriting user-installed or custom packs).
///
/// Returns sanitized refusal entries for any bundled pack that failed validation or install.
/// Never fails daemon startup.
pub fn install_bundled_themes(
    data_dir: &Path,
    bundled_dir: Option<&Path>,
) -> Vec<DiagnosticRefusedThemePack> {
    let Some(dir) = bundled_dir else {
        return Vec::new();
    };
    let ids = parse_bundled_theme_ids(&load_bundled_themes_json_from(None));
    if ids.is_empty() {
        return Vec::new();
    }
    let bundled_root = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let store = PackStore::new(data_dir, THEME_PACKS_DIR);
    let _writes = store.writing();
    let removed = read_removed_bundled(data_dir);
    let core = match CoreThemes::load_inner(None) {
        Ok(core) => core,
        Err(err) => {
            tracing::warn!(error = %err, "cannot load core theme definitions for bundled packs");
            return Vec::new();
        }
    };

    let mut refused = Vec::new();
    for id in ids {
        if core.contract.is_reserved_id(&id) || removed.contains(&id) {
            continue;
        }
        let existing_content_hash = if store.contains(&id) {
            let Some(record) = store
                .open(&id)
                .ok()
                .and_then(|folder| folder.record_as::<ThemePackInstallRecord>())
            else {
                continue;
            };
            if record.origin != ThemePackOrigin::Bundled {
                continue;
            }
            Some(record.pack.content_hash)
        } else {
            None
        };
        match install_one_bundled(
            &store,
            &core,
            &bundled_root,
            &id,
            existing_content_hash.as_ref(),
        ) {
            Ok(BundledInstallOutcome::Installed) => {
                tracing::info!(theme_id = %id, "installed bundled theme pack");
            }
            Ok(BundledInstallOutcome::Updated) => {
                tracing::info!(theme_id = %id, "refreshed bundled theme pack");
            }
            Ok(BundledInstallOutcome::Absent | BundledInstallOutcome::Unchanged) => {}
            Err(refusal) => {
                let sanitized = sanitize_refusal(&refusal);
                tracing::warn!(theme_id = %id, refusal = ?sanitized, "bundled theme pack refused");
                refused.push(DiagnosticRefusedThemePack {
                    id: ThemePackId::new(id),
                    refusal: sanitized,
                });
            }
        }
    }
    refused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_bundled_theme_ids_filters_invalid_and_deduplicates() {
        let raw = r#"{
            "bundled": ["kiln", "ink", "kiln", "../bad", "CON", "  bitfire ", 42, "ok_2", "a"],
            "default": "kiln"
        }"#;
        assert_eq!(
            parse_bundled_theme_ids(raw),
            vec!["kiln", "ink", "bitfire", "ok_2"]
        );
        assert!(parse_bundled_theme_ids("not json").is_empty());
        assert!(parse_bundled_theme_ids(r#"{"default":"kiln"}"#).is_empty());
    }

    #[test]
    fn resolve_bundled_themes_dir_prefers_explicit_then_env_then_exe() {
        let tmp = tempfile::TempDir::new();
        assert!(tmp.is_ok());
        let Ok(tmp) = tmp else { return };
        let explicit_dir = tmp.path().join("explicit");
        let env_dir = tmp.path().join("env");
        let exe_root = tmp.path().join("bin");
        let exe_bundled = exe_root.join(BUNDLED_THEMES_RESOURCE_DIR);
        let exe_path = exe_root.join("flow-daemon");
        assert!(fs::create_dir_all(&explicit_dir).is_ok());
        assert!(fs::create_dir_all(&env_dir).is_ok());
        assert!(fs::create_dir_all(&exe_bundled).is_ok());

        // Explicit wins and does not fall back when missing.
        assert_eq!(
            resolve_bundled_themes_dir(Some(&explicit_dir), Some(&env_dir), Some(&exe_path)),
            Some(explicit_dir)
        );
        let missing = tmp.path().join("missing");
        assert_eq!(
            resolve_bundled_themes_dir(Some(&missing), Some(&env_dir), Some(&exe_path)),
            None
        );
        // Env wins over exe sibling.
        assert_eq!(
            resolve_bundled_themes_dir(None, Some(&env_dir), Some(&exe_path)),
            Some(env_dir)
        );
        // Exe sibling fallback.
        assert_eq!(
            resolve_bundled_themes_dir(None, None, Some(&exe_path)),
            Some(exe_bundled)
        );
        assert_eq!(resolve_bundled_themes_dir(None, Some(&missing), None), None);
    }

    #[test]
    fn removed_bundled_round_trips_and_ignores_corrupt_or_symlinks() {
        let Ok(tmp) = tempfile::TempDir::new() else {
            return;
        };
        let mut set = BTreeSet::new();
        set.insert("kiln".to_owned());
        set.insert("ink".to_owned());
        assert!(write_removed_bundled(tmp.path(), &set).is_ok());
        assert_eq!(read_removed_bundled(tmp.path()), set);

        // Corrupt file reads as empty without panicking.
        let path = removed_file_path(tmp.path());
        assert!(fs::write(&path, b"{not json").is_ok());
        assert!(read_removed_bundled(tmp.path()).is_empty());

        // Oversized file reads as empty.
        let huge = vec![b' '; usize::try_from(REMOVED_BUNDLED_MAX_BYTES + 1).unwrap_or(0)];
        assert!(fs::write(&path, huge).is_ok());
        assert!(read_removed_bundled(tmp.path()).is_empty());

        // Ensure `PackStore::ids()` never lists `.removed-bundled.json`.
        let store = PackStore::new(tmp.path(), THEME_PACKS_DIR);
        assert!(store.ids().is_empty());
    }

    #[test]
    fn corrupt_removed_bundled_file_is_never_silently_overwritten() {
        let Ok(tmp) = tempfile::TempDir::new() else {
            return;
        };
        let path = removed_file_path(tmp.path());
        if let Some(parent) = path.parent() {
            assert!(fs::create_dir_all(parent).is_ok());
        }
        let corrupt = b"{corrupt json user data";
        assert!(fs::write(&path, corrupt).is_ok());

        let err = record_bundled_removed_if_bundled(tmp.path(), "kiln", true);
        assert!(err.is_err(), "corrupt file must refuse update with error");
        mark_bundled_removed_if_bundled(tmp.path(), "kiln", true);
        assert_eq!(
            fs::read(&path).ok().as_deref(),
            Some(corrupt.as_slice()),
            "corrupt .removed-bundled.json must remain byte-identical on disk"
        );
    }

    #[test]
    fn refused_bundled_is_keyed_by_data_dir_and_cleared() {
        let Ok(a) = tempfile::TempDir::new() else {
            return;
        };
        let Ok(b) = tempfile::TempDir::new() else {
            return;
        };
        let entry = DiagnosticRefusedThemePack {
            id: ThemePackId::new("kiln"),
            refusal: ThemePackRefusal::TooLarge {
                path: String::new(),
                size: 10,
                max: 5,
                unit: flow_contracts::ThemeSizeUnit::Bytes,
            },
        };
        record_refused_bundled(a.path(), vec![entry.clone()]);
        assert_eq!(refused_bundled_for(a.path()), vec![entry]);
        assert!(refused_bundled_for(b.path()).is_empty());
        clear_refused_bundled(a.path());
        assert!(refused_bundled_for(a.path()).is_empty());
    }
}

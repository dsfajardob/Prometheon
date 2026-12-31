use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use flow_contracts::{
    AgentOverride, AgentRuntimeConfig, AgentUiMetadata, BillingMode, EffortId, FallbackEntry,
    FieldValidationError, FlowConfigFile, FlowGraph, HarnessDefinitionFile, HarnessId,
    HarnessRegistry, LanguageCatalog, ModelPrice, NodeKind, catalog::LoginProbeStatus,
};
use flow_engine::{
    asset_paths::output_path_problem,
    fallback::{FallbackHarnessFacts, FallbackNeeds, validate_fallback_entries},
};
use flow_harnesses::DefaultHarnessRegistry;
use serde::de::DeserializeOwned;
use tokio::io::AsyncWriteExt;

mod embedded_fallback {
    include!(concat!(env!("OUT_DIR"), "/embedded_definitions.rs"));
}

/// Returns the canonical sort key for a declarative definition: entries with an explicit
/// `sort_index` come first in ascending order, followed by entries without one, with ties
/// broken deterministically by ascending `id`.
#[must_use]
pub fn definition_sort_key(sort_index: Option<u32>, id: &str) -> (bool, u32, &str) {
    match sort_index {
        Some(idx) => (false, idx, id),
        None => (true, 0, id),
    }
}

fn is_safe_config_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Validates that `raw` contains only safe ASCII alphanumeric, `_`, or `-` characters,
/// preventing directory traversal in config file paths.
pub(crate) fn validate_safe_config_id<'a>(raw: &'a str, kind: &str) -> std::io::Result<&'a str> {
    if is_safe_config_id(raw) {
        Ok(raw)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Invalid {kind} id '{raw}' for config file path"),
        ))
    }
}

/// Returns `raw` unchanged when safe for a config file stem, or neutralizes unsafe characters
/// to `_` (falling back to `empty_fallback` when `raw` is empty).
#[must_use]
pub(crate) fn safe_config_stem(raw: &str, empty_fallback: &str) -> String {
    if is_safe_config_id(raw) {
        raw.to_owned()
    } else {
        let sanitized: String = raw
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        if sanitized.is_empty() {
            empty_fallback.to_owned()
        } else {
            sanitized
        }
    }
}

/// Resolves the external `definitions/` root directory dynamically:
/// 1. `FLOW_DEFINITIONS_DIR` env var if set and an existing directory;
/// 2. `{CARGO_MANIFEST_DIR}/../../definitions` if an existing directory;
/// 3. `{cwd}/definitions` if an existing directory.
#[must_use]
pub fn resolve_definitions_root() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("FLOW_DEFINITIONS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }

    let manifest_candidate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions");
    if manifest_candidate.is_dir() {
        return Some(manifest_candidate);
    }

    if let Ok(cwd) = std::env::current_dir() {
        let cwd_candidate = cwd.join("definitions");
        if cwd_candidate.is_dir() {
            return Some(cwd_candidate);
        }
    }

    None
}

fn read_json_dir_sync(dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut files: Vec<(String, String)> = Vec::new();
    for entry_res in entries {
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(contents) => files.push((name_str.into_owned(), contents)),
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "failed to read definition json file");
            }
        }
    }

    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn load_definition_entries_from(
    custom_root: Option<&Path>,
    subdir: &str,
    embedded: &[(&str, &str)],
) -> Vec<(String, String)> {
    if let Some(root) = custom_root {
        let dir = root.join(subdir);
        if dir.is_dir() {
            return read_json_dir_sync(&dir);
        }
    }

    if let Some(root) = resolve_definitions_root() {
        let dir = root.join(subdir);
        if dir.is_dir() {
            return read_json_dir_sync(&dir);
        }
    }

    embedded
        .iter()
        .map(|(name, body)| ((*name).to_owned(), (*body).to_owned()))
        .collect()
}

/// Loads raw `(filename, json)` entries for agent definitions from an explicit `custom_root`,
/// resolved definitions root, or embedded fallback.
#[must_use]
pub fn load_agent_definition_entries_from(custom_root: Option<&Path>) -> Vec<(String, String)> {
    load_definition_entries_from(custom_root, "agents", embedded_fallback::AGENTS)
}

/// Loads raw `(filename, json)` entries for flow template definitions from an explicit `custom_root`,
/// resolved definitions root, or embedded fallback.
#[must_use]
pub fn load_flow_definition_entries_from(custom_root: Option<&Path>) -> Vec<(String, String)> {
    load_definition_entries_from(custom_root, "flows", embedded_fallback::FLOWS)
}

/// Loads raw `(filename, json)` entries for session template definitions from an explicit `custom_root`,
/// resolved definitions root, or embedded fallback.
#[must_use]
pub fn load_session_definition_entries_from(custom_root: Option<&Path>) -> Vec<(String, String)> {
    load_definition_entries_from(custom_root, "sessions", embedded_fallback::SESSIONS)
}

/// Loads raw `(filename, json)` entries for agent definitions from disk or embedded fallback.
#[must_use]
pub fn load_agent_definition_entries() -> Vec<(String, String)> {
    load_agent_definition_entries_from(None)
}

/// Loads raw `(filename, json)` entries for the shipped asset templates from disk or embedded
/// fallback.
#[must_use]
pub fn load_asset_template_definition_entries() -> Vec<(String, String)> {
    load_definition_entries_from(None, "asset-templates", embedded_fallback::ASSET_TEMPLATES)
}

/// Loads raw `(filename, json)` entries for flow template definitions from disk or embedded fallback.
#[must_use]
pub fn load_flow_definition_entries() -> Vec<(String, String)> {
    load_flow_definition_entries_from(None)
}

/// Loads raw `(filename, json)` entries for session template definitions from disk or embedded fallback.
#[must_use]
pub fn load_session_definition_entries() -> Vec<(String, String)> {
    load_session_definition_entries_from(None)
}

fn load_single_definition_from(custom_root: Option<&Path>, rel: &str, embedded: &str) -> String {
    if let Some(root) = custom_root {
        let path = root.join(rel);
        if let Ok(contents) = std::fs::read_to_string(&path) {
            return contents;
        }
    }
    if let Some(root) = resolve_definitions_root() {
        let path = root.join(rel);
        if let Ok(contents) = std::fs::read_to_string(&path) {
            return contents;
        }
    }
    embedded.to_owned()
}

/// Loads `definitions/theme-contract.json` from `custom_root`, `FLOW_DEFINITIONS_DIR` / resolved
/// definitions root, or the build-time embedded copy.
#[must_use]
pub fn load_theme_contract_json_from(custom_root: Option<&Path>) -> String {
    load_single_definition_from(
        custom_root,
        "theme-contract.json",
        embedded_fallback::THEME_CONTRACT,
    )
}

/// Parses the theme contract from `custom_root`, resolved definitions root, or embedded copy.
///
/// # Errors
/// The contract file cannot be parsed.
pub fn load_theme_contract_from(
    custom_root: Option<&Path>,
) -> Result<(flow_engine::theme_contract::ThemeContract, String), String> {
    let raw = load_theme_contract_json_from(custom_root);
    let contract = flow_engine::theme_contract::ThemeContract::from_slice(raw.as_bytes())
        .map_err(|err| err.to_string())?;
    Ok((contract, raw))
}

/// Parses the active theme contract, honouring `FLOW_DEFINITIONS_DIR` and falling back to the
/// embedded copy.
///
/// # Errors
/// The contract file cannot be parsed.
pub fn load_theme_contract() -> Result<(flow_engine::theme_contract::ThemeContract, String), String>
{
    load_theme_contract_from(None)
}

/// Loads the built-in `base` theme's manifest and theme JSON from `custom_root`, resolved
/// definitions root, or embedded copy.
///
/// # Errors
/// Either built-in theme file cannot be parsed.
pub fn load_base_theme_from(
    custom_root: Option<&Path>,
) -> Result<
    (
        flow_contracts::ThemePackManifest,
        flow_contracts::ThemePackTheme,
        String,
    ),
    String,
> {
    let manifest_raw = load_single_definition_from(
        custom_root,
        "themes/base/prometheon-theme.json",
        embedded_fallback::BASE_THEME_MANIFEST,
    );
    let theme_raw = load_single_definition_from(
        custom_root,
        "themes/base/theme.json",
        embedded_fallback::BASE_THEME_JSON,
    );
    let manifest: flow_contracts::ThemePackManifest = serde_json::from_str(&manifest_raw)
        .map_err(|err| format!("built-in theme manifest: {err}"))?;
    let theme: flow_contracts::ThemePackTheme =
        serde_json::from_str(&theme_raw).map_err(|err| format!("built-in theme.json: {err}"))?;
    Ok((manifest, theme, theme_raw))
}

/// Loads the built-in `base` theme, honouring `FLOW_DEFINITIONS_DIR` and falling back to the
/// embedded copy.
///
/// # Errors
/// Either built-in theme file cannot be parsed.
pub fn load_base_theme() -> Result<
    (
        flow_contracts::ThemePackManifest,
        flow_contracts::ThemePackTheme,
        String,
    ),
    String,
> {
    load_base_theme_from(None)
}

/// Loads `definitions/bundled-themes.json` from `custom_root`, `FLOW_DEFINITIONS_DIR` / resolved
/// definitions root, or the build-time embedded copy.
#[must_use]
pub fn load_bundled_themes_json_from(custom_root: Option<&Path>) -> String {
    load_single_definition_from(
        custom_root,
        "bundled-themes.json",
        embedded_fallback::BUNDLED_THEMES,
    )
}

/// Reads the configured default theme pack id from `definitions/bundled-themes.json` (honouring
/// `FLOW_DEFINITIONS_DIR` and falling back to the embedded copy).
#[must_use]
pub fn load_bundled_default_theme_id() -> Option<flow_contracts::ThemePackId> {
    let raw = load_bundled_themes_json_from(None);
    let doc: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let default_id = doc.get("default")?.as_str()?.trim();
    crate::themes_routes::is_safe_theme_id(default_id)
        .then(|| flow_contracts::ThemePackId::new(default_id))
}

/// This core's English catalog, `definitions/languages/en.json` (written from
/// `packages/ui/src/i18n/en.ts` by `scripts/export-english-catalog.mjs`): what every language
/// pack is checked against. Read once, like the other shipped definitions: from
/// `FLOW_DEFINITIONS_DIR` (or the repository's `definitions/`), else the copy built into the
/// binary, which is also what a copy on disk that does not read falls back to.
pub fn english_catalog() -> &'static LanguageCatalog {
    static ENGLISH: std::sync::OnceLock<LanguageCatalog> = std::sync::OnceLock::new();
    ENGLISH.get_or_init(|| {
        let english = |name: &str, body: &str| {
            (name == "en.json").then(|| serde_json::from_str(body).ok())?
        };
        let on_disk = load_definition_entries_from(None, "languages", embedded_fallback::LANGUAGES);
        (on_disk.iter().find_map(|(name, body)| english(name, body)))
            .or_else(|| (embedded_fallback::LANGUAGES.iter()).find_map(|(n, b)| english(n, b)))
            .unwrap_or_else(|| {
                tracing::error!(
                    "the English catalog does not read: every language pack is refused"
                );
                LanguageCatalog::default()
            })
    })
}

/// Atomically writes `bytes` to `path` via a sibling `.tmp` file synced to disk, removing the
/// temporary file on any write, sync, or rename failure.
pub(crate) async fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic_write(path, bytes, false).await
}

/// [`atomic_write_bytes`] for the app's own files (definitions and settings under the data folder
/// or `<workspace>/.prometheon/`): on Unix the file is 0600 and folders it creates are 0700.
async fn atomic_write(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if private {
            crate::storage_compat::create_private_dirs(parent)?;
        } else {
            tokio::fs::create_dir_all(parent).await?;
        }
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("definition.json");
    let tmp_path = path.with_file_name(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .await?;
    let write_res = async {
        if private {
            crate::storage_compat::make_file_private(&tmp_path)?;
        }
        file.write_all(bytes).await?;
        file.sync_all().await
    }
    .await;
    drop(file);
    if let Err(err) = write_res {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }
    if let Err(err) = tokio::fs::rename(&tmp_path, path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }
    let target = path.to_path_buf();
    let _ =
        tokio::task::spawn_blocking(move || crate::storage_compat::sync_parent_dir(&target)).await;
    Ok(())
}

/// Atomically writes the app's own UTF-8 file `contents` to `path`, private (see [`atomic_write`]).
pub(crate) async fn atomic_write_file(path: &Path, contents: &str) -> std::io::Result<()> {
    atomic_write(path, contents.as_bytes(), true).await
}

/// Restores `path` to `previous` (or deletes `path` when `previous` is `None`) if a subsequent
/// index-row database write fails.
pub(crate) async fn rollback_file(path: &Path, previous: Option<&str>) {
    match previous {
        Some(prev) => {
            if let Err(e) = atomic_write_file(path, prev).await {
                tracing::warn!(path = %path.display(), error = %e, "could not put a file back after a failed write");
            }
        }
        None => match tokio::fs::remove_file(path).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "could not remove a file after a failed write");
            }
        },
    }
}

fn json_contents_equal(disk: &[u8], body: &str) -> bool {
    disk == body.as_bytes()
        || matches!(
            (
                serde_json::from_slice::<serde_json::Value>(disk),
                serde_json::from_str::<serde_json::Value>(body),
            ),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Writes a one-time pre-upgrade row export to `path` and returns its content hash. If `path`
/// already exists with differing or unparseable content, renames it to `.<name>.pre-upgrade`
/// first unless that copy already exists (keeping the first copy intact).
pub(crate) async fn write_legacy_export_file(path: &Path, body: &str) -> std::io::Result<String> {
    match tokio::fs::read(path).await {
        Ok(disk) if !json_contents_equal(&disk, body) => {
            let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "missing definition file name",
                )
            })?;
            let backup = path.with_file_name(format!(".{name}.pre-upgrade"));
            match tokio::fs::symlink_metadata(&backup).await {
                Ok(_) => tracing::warn!(
                    path = %path.display(),
                    kept = %backup.display(),
                    "pre-upgrade definition copy already exists; keeping first copy before export"
                ),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    tokio::fs::rename(path, &backup).await?;
                    tracing::warn!(
                        path = %path.display(),
                        kept = %backup.display(),
                        "kept differing pre-upgrade definition file before exporting legacy row"
                    );
                }
                Err(err) => return Err(err),
            }
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    atomic_write_file(path, body).await?;
    Ok(content_hash(body))
}

/// Computes the BLAKE3 lowercase hex digest of a raw JSON definition string.
#[must_use]
pub fn content_hash(raw: &str) -> String {
    blake3::hash(raw.as_bytes()).to_hex().to_string()
}

pub(crate) fn json_stem(file_name: &str) -> Option<&str> {
    if file_name.starts_with('.') {
        return None;
    }
    let path = Path::new(file_name);
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return None;
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
}

/// Collects candidate `(label, raw_json)` definition sources keyed by `.json` filename stem:
/// `shipped` entries, then the files plugins on at app level contribute for `user_dir`'s kind
/// (`{FLOW_DATA_DIR}/agents` or `/flows`), then user files in `user_dir`, so user files win by
/// `id`; alongside `can_prune` (`false` when enumerating `user_dir` fails with anything other than
/// `NotFound`).
#[must_use]
pub fn collect_definition_sources(
    shipped: Vec<(String, String)>,
    user_dir: Option<&Path>,
) -> (BTreeMap<String, Option<(String, String)>>, bool) {
    use crate::plugin_definitions::{DefKind, layer};
    let mut entries: BTreeMap<String, Option<(String, String)>> = BTreeMap::new();
    let contributed =
        user_dir.and_then(|dir| Some(layer(dir.parent()?, DefKind::of_user_dir(dir)?)));
    for (name, raw) in shipped.into_iter().chain(contributed.into_iter().flatten()) {
        if let Some(stem) = json_stem(&name).map(str::to_owned) {
            entries.insert(stem, Some((name, raw)));
        }
    }
    let mut can_prune = true;
    if let Some(dir) = user_dir {
        match std::fs::read_dir(dir) {
            Ok(read_dir) => {
                for entry_res in read_dir {
                    let Ok(entry) = entry_res else {
                        if can_prune {
                            tracing::warn!(dir = %dir.display(), "failed to read user definition entry; skipping prune");
                            can_prune = false;
                        }
                        continue;
                    };
                    let path = entry.path();
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    let Some(stem) = json_stem(&name_str).filter(|_| path.is_file()) else {
                        continue;
                    };
                    let val = match std::fs::read_to_string(&path) {
                        Ok(contents) => Some((path.display().to_string(), contents)),
                        Err(err) => {
                            tracing::warn!(path = %path.display(), error = %err, "failed to read definition json file");
                            None
                        }
                    };
                    entries.insert(stem.to_owned(), val);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "failed to read user definition directory; skipping prune");
                can_prune = false;
            }
        }
    }
    (entries, can_prune)
}

fn validate_json_def_entry<T: DeserializeOwned, U>(
    file_name: &str,
    raw_json: &str,
    validate: impl FnOnce(&str, T) -> Result<U, String>,
) -> Option<U> {
    if let Some(pattern) = detect_secret_pattern(raw_json) {
        tracing::warn!(
            file = %file_name,
            pattern,
            "skipping definition json containing forbidden secret pattern"
        );
        return None;
    }
    let parsed: T = match serde_json::from_str(raw_json) {
        Ok(value) => value,
        Err(err) => {
            tracing::warn!(file = %file_name, error = %err, "skipping malformed definition json");
            return None;
        }
    };
    match validate(file_name, parsed) {
        Ok(validated) => Some(validated),
        Err(err) => {
            tracing::warn!(file = %file_name, error = %err, "skipping invalid definition json");
            None
        }
    }
}

/// Validates a single definition source whose JSON `id_of` must equal `stem`, logging at most
/// one warning when skipped.
#[must_use]
pub fn validate_definition_source<T: DeserializeOwned, U>(
    stem: &str,
    label: &str,
    raw_json: &str,
    id_of: impl FnOnce(&T) -> &str,
    validate: impl FnOnce(T) -> Result<U, String>,
) -> Option<U> {
    validate_json_def_entry(label, raw_json, |_label, parsed: T| {
        let id = id_of(&parsed);
        if id != stem {
            return Err(format!(
                "file stem '{stem}' does not match definition id '{id}'"
            ));
        }
        validate(parsed)
    })
}

/// Parses and validates `(file_name, raw_json)` definition entries, skipping any entry with
/// forbidden secrets, malformed JSON, or validation errors (logging a warning for each).
#[must_use]
pub fn parse_json_defs<T: DeserializeOwned, U>(
    entries: Vec<(String, String)>,
    validate: impl Fn(&str, T) -> Result<U, String>,
) -> Vec<(String, U, String)> {
    let mut out = Vec::with_capacity(entries.len());
    for (file_name, raw_json) in entries {
        if let Some(validated) = validate_json_def_entry(&file_name, &raw_json, &validate) {
            out.push((file_name, validated, raw_json));
        }
    }
    out
}

/// Scans `dir` for non-hidden `.json` files in sorted filename order, skipping any file whose stem
/// differs from `id_of(&item)` or that fails secret scanning, JSON parsing, or `validate`.
#[must_use]
pub fn scan_json_defs<T: DeserializeOwned, U>(
    dir: &Path,
    id_of: impl Fn(&T) -> &str,
    validate: impl Fn(T) -> Result<U, String>,
) -> Vec<(PathBuf, U, String)> {
    scan_json_defs_checked(dir, |item| Some(id_of(item)), |_stem, item| validate(item))
}

fn scan_json_defs_checked<T: DeserializeOwned, U>(
    dir: &Path,
    id_of: impl Fn(&T) -> Option<&str>,
    validate: impl Fn(&str, T) -> Result<U, String>,
) -> Vec<(PathBuf, U, String)> {
    if !dir.is_dir() {
        return Vec::new();
    }
    parse_json_defs(read_json_dir_sync(dir), |file_name, parsed: T| {
        let stem = Path::new(file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if let Some(id) = id_of(&parsed)
            && stem != id
        {
            return Err(format!(
                "file stem '{stem}' does not match definition id '{id}'"
            ));
        }
        validate(stem, parsed)
    })
    .into_iter()
    .map(|(file_name, item, raw_json)| (dir.join(file_name), item, raw_json))
    .collect()
}

/// A validated harness definition together with its merged JSON text (preserving unknown keys).
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedHarnessDefinition {
    pub definition: HarnessDefinitionFile,
    pub raw_json: String,
}

fn validate_harness_definition(def: &HarnessDefinitionFile) -> Result<(), String> {
    if def.schema_version != 1 {
        return Err(format!(
            "unsupported harness schema_version {}",
            def.schema_version
        ));
    }
    let id_ok = !def.harness_id.as_str().is_empty()
        && def
            .harness_id
            .as_str()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !id_ok {
        return Err(format!("invalid harness_id '{}'", def.harness_id));
    }
    if def.harness_class.trim().is_empty()
        || def.display_name.trim().is_empty()
        || def.binary_name.trim().is_empty()
        || def
            .default_model
            .as_deref()
            .is_some_and(|m| m.trim().is_empty())
    {
        return Err(
            "harness class, display_name, binary_name, and default_model must be non-empty"
                .to_owned(),
        );
    }

    let mut seen_cmds = HashSet::with_capacity(def.commands.len());
    for cmd in &def.commands {
        let name = cmd.command.trim();
        if !name.starts_with('/') || name.len() < 2 || !seen_cmds.insert(name) {
            return Err(format!("invalid or duplicate command '{}'", cmd.command));
        }
        if cmd.label.trim().is_empty()
            || cmd.description.trim().is_empty()
            || cmd
                .output_parser
                .as_deref()
                .is_some_and(|p| p.trim().is_empty())
        {
            return Err(format!(
                "command '{name}' has empty label, description, or output_parser"
            ));
        }
    }

    if let Some(tool) =
        (def.polling_tools.iter()).find(|t| t.trim().is_empty() || t.contains(char::is_whitespace))
    {
        return Err(format!("invalid polling tool '{tool}'"));
    }

    if let Some(ref default_model) = def.default_model {
        validate_cli_flag_safe_id("default_model", default_model)?;
    }

    let mut seen_models = HashSet::with_capacity(def.models.len());
    for (m_idx, model) in def.models.iter().enumerate() {
        let model_field = format!("models[{m_idx}].id");
        validate_cli_flag_safe_id(&model_field, &model.id)?;
        let id = model.id.trim();
        if id.is_empty() || !seen_models.insert(id) || model.label.trim().is_empty() {
            return Err(format!("invalid or duplicate model '{}'", model.id));
        }
        let mut seen_efforts = HashSet::with_capacity(model.efforts.len());
        for (e_idx, effort) in model.efforts.iter().enumerate() {
            validate_cli_flag_safe_id(
                &format!("models[{m_idx}].efforts[{e_idx}]"),
                effort.as_str(),
            )?;
            let t = effort.as_str().trim();
            if t.is_empty() || !seen_efforts.insert(t) {
                return Err(format!("model '{id}' has invalid or duplicate effort"));
            }
        }
        if let Some(default_effort) = &model.default_effort {
            validate_cli_flag_safe_id(
                &format!("models[{m_idx}].default_effort"),
                default_effort.as_str(),
            )?;
            if !model.efforts.iter().any(|e| e == default_effort) {
                return Err(format!("model '{id}' default_effort is not in efforts"));
            }
        }
        if let Some(p) = &model.price_per_mtok
            && (!p.input.is_finite()
                || p.input < 0.0
                || !p.output.is_finite()
                || p.output < 0.0
                || p.cached_input.is_some_and(|v| !v.is_finite() || v < 0.0))
        {
            return Err(format!("model '{id}' has invalid price_per_mtok"));
        }
    }
    if let Some(default_model) = &def.default_model
        && !def.models.iter().any(|m| m.id == *default_model)
    {
        return Err(format!(
            "default_model '{default_model}' must match a model id"
        ));
    }
    let billing = def.billing_env_vars.as_deref().unwrap_or_default();
    let billing_names: Vec<String> = billing.iter().map(|var| var.name.clone()).collect();
    for (field, names) in [
        (
            "login_env_names",
            def.login_env_names.as_deref().unwrap_or_default(),
        ),
        ("billing_env_vars", billing_names.as_slice()),
    ] {
        if let Some(err) = flow_engine::agent_profile_rules::validate_env_names(names).first() {
            return Err(format!("{field}: {}", err.message));
        }
    }
    if billing.iter().any(|var| var.effect.trim().is_empty()) {
        return Err("every billing_env_vars entry needs a non-empty effect".to_owned());
    }
    Ok(())
}

fn merge_array_by_key(
    base_items: &mut Vec<serde_json::Value>,
    overlay_items: Vec<serde_json::Value>,
    key_field: &str,
) {
    for ov_item in overlay_items {
        if let serde_json::Value::Object(ov_map) = ov_item {
            let ov_key = ov_map
                .get(key_field)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            if let Some(key_val) = ov_key
                && let Some(existing) = base_items.iter_mut().find_map(|item| {
                    let obj = item.as_object_mut()?;
                    (obj.get(key_field).and_then(serde_json::Value::as_str)
                        == Some(key_val.as_str()))
                    .then_some(obj)
                })
            {
                merge_json_objects(existing, ov_map, false);
            } else {
                base_items.push(serde_json::Value::Object(ov_map));
            }
        } else {
            base_items.push(ov_item);
        }
    }
}

pub(crate) fn merge_json_objects(
    base: &mut serde_json::Map<String, serde_json::Value>,
    overlay: serde_json::Map<String, serde_json::Value>,
    root_level: bool,
) {
    for (key, overlay_val) in overlay {
        if root_level
            && (key == "models" || key == "commands")
            && base.get(&key).is_some_and(serde_json::Value::is_array)
            && let serde_json::Value::Array(ov_arr) = overlay_val
        {
            if let Some(serde_json::Value::Array(base_arr)) = base.get_mut(&key) {
                merge_array_by_key(
                    base_arr,
                    ov_arr,
                    if key == "models" { "id" } else { "command" },
                );
            }
        } else if base.get(&key).is_some_and(serde_json::Value::is_object)
            && let serde_json::Value::Object(ov_obj) = overlay_val
        {
            if let Some(serde_json::Value::Object(base_obj)) = base.get_mut(&key) {
                merge_json_objects(base_obj, ov_obj, false);
            }
        } else {
            base.insert(key, overlay_val);
        }
    }
}

fn parse_validated_harness(
    map: &serde_json::Map<String, serde_json::Value>,
) -> Result<HarnessDefinitionFile, String> {
    let def: HarnessDefinitionFile = serde_json::from_value(serde_json::Value::Object(map.clone()))
        .map_err(|err| format!("invalid harness definition schema: {err}"))?;
    validate_harness_definition(&def)?;
    Ok(def)
}

fn load_harness_definitions_from(
    custom_root: Option<&Path>,
    data_dir: Option<&Path>,
) -> Vec<LoadedHarnessDefinition> {
    let mut by_id: HashMap<
        String,
        (
            HarnessDefinitionFile,
            serde_json::Map<String, serde_json::Value>,
        ),
    > = HashMap::new();

    for (_file_name, (def, map), _raw) in parse_json_defs(
        load_definition_entries_from(custom_root, "harnesses", embedded_fallback::HARNESSES),
        |file_name, map: serde_json::Map<String, serde_json::Value>| {
            let stem = Path::new(file_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let def = parse_validated_harness(&map)?;
            if stem != def.harness_id.as_str() {
                return Err(format!(
                    "file stem '{stem}' does not match harness_id '{}'",
                    def.harness_id
                ));
            }
            Ok((def, map))
        },
    ) {
        by_id.insert(def.harness_id.as_str().to_owned(), (def, map));
    }

    if let Some(dir) = data_dir {
        let user_entries = scan_json_defs_checked(
            &dir.join("harnesses"),
            |map: &serde_json::Map<String, serde_json::Value>| {
                map.get("harness_id").and_then(serde_json::Value::as_str)
            },
            |stem, map| Ok((stem.to_owned(), map)),
        );
        for (path, (stem, overlay_map), _raw) in user_entries {
            let merged_map = match by_id.get(&stem) {
                Some((_, base_map)) => {
                    let mut candidate = base_map.clone();
                    merge_json_objects(&mut candidate, overlay_map, true);
                    candidate
                }
                None => overlay_map,
            };
            match parse_validated_harness(&merged_map) {
                Ok(def) if def.harness_id.as_str() == stem => {
                    by_id.insert(stem, (def, merged_map));
                }
                Ok(def) => {
                    tracing::warn!(path = %path.display(), stem = %stem, harness_id = %def.harness_id, "skipping user harness override with mismatched harness_id");
                }
                Err(err) => {
                    tracing::warn!(path = %path.display(), error = %err, "skipping invalid user harness override");
                }
            }
        }
    }

    let mut entries: Vec<LoadedHarnessDefinition> = by_id
        .into_values()
        .filter_map(|(definition, map)| {
            serde_json::to_string_pretty(&serde_json::Value::Object(map))
                .ok()
                .map(|raw_json| LoadedHarnessDefinition {
                    definition,
                    raw_json,
                })
        })
        .collect();
    entries.sort_by(|a, b| {
        definition_sort_key(a.definition.sort_index, a.definition.harness_id.as_str()).cmp(
            &definition_sort_key(b.definition.sort_index, b.definition.harness_id.as_str()),
        )
    });
    entries
}

/// Loads all harness definitions from `definitions/harnesses/*.json` (or the build-time embedded
/// fallback), overlaying user files from `{data_dir}/harnesses/<harness_id>.json` key by key
/// (`models` matched by `id`, `commands` matched by `command`) while preserving unknown keys.
#[must_use]
pub fn load_harness_definitions(data_dir: Option<&Path>) -> Vec<LoadedHarnessDefinition> {
    load_harness_definitions_from(None, data_dir)
}

/// Builds the [`HarnessRegistry`] once at daemon start from the six concrete harness classes and
/// the merged harness definition files loaded from `definitions/harnesses/*.json` +
/// `{data_dir}/harnesses/*.json`. Changes to harness definition files take effect on restart.
#[must_use]
pub fn build_harness_registry(data_dir: Option<&Path>) -> Arc<dyn HarnessRegistry> {
    let definitions = load_harness_definitions(data_dir)
        .into_iter()
        .map(|entry| entry.definition)
        .collect();
    Arc::new(DefaultHarnessRegistry::new(definitions))
}

pub use crate::secret_scan::{detect_secret_pattern, ensure_no_secret};

/// What a run of `model` on `harness` is priced at and how the user says it is paid, from the
/// harness files as they are now (FTR-PRICING): a price the user set since the daemon started
/// counts at once.
pub async fn harness_pricing(
    data_dir: Option<PathBuf>,
    harness: HarnessId,
    model: Option<String>,
) -> HarnessPricing {
    let read = tokio::task::spawn_blocking(move || {
        let defs = load_harness_definitions(data_dir.as_deref());
        let def = defs
            .into_iter()
            .find(|d| d.definition.harness_id == harness)?;
        let entry = (def.definition.models.iter()).find(|m| Some(&m.id) == model.as_ref());
        Some(HarnessPricing {
            price: entry.and_then(|m| m.price_per_mtok),
            mode: def.definition.billing_mode.unwrap_or(BillingMode::Auto),
            local: entry.and_then(|m| m.local).unwrap_or(false),
        })
    });
    read.await.ok().flatten().unwrap_or(HarnessPricing {
        price: None,
        mode: BillingMode::Auto,
        local: false,
    })
}

/// What a harness file says about paying for one model's runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HarnessPricing {
    /// Its price per million tokens, when the file sets one.
    pub price: Option<ModelPrice>,
    /// How the user says the CLI's runs are paid.
    pub mode: BillingMode,
    /// The model runs on this computer (`local: true`).
    pub local: bool,
}

/// Sets the user's price of `model` in `{data_dir}/harnesses/<harness>.json`, every other key of
/// that file kept. The model must be one the merged harness file lists; the price is dated
/// today unless it says its day. The caller holds `lock_definition_writes` over this and the
/// registry's copy of the price.
///
/// # Errors
/// The harness or model is not known, an amount is below 0, the file holds a secret, or it
/// cannot be read or written.
pub async fn write_model_price(
    data_dir: &Path,
    harness: &HarnessId,
    model: &str,
    price: ModelPrice,
) -> Result<ModelPrice, String> {
    write_model_price_with_known(data_dir, harness, model, price, &[]).await
}

/// Like [`write_model_price`], also recognizing live CLI-discovered model IDs in `known_models`.
pub async fn write_model_price_with_known(
    data_dir: &Path,
    harness: &HarnessId,
    model: &str,
    mut price: ModelPrice,
    known_models: &[String],
) -> Result<ModelPrice, String> {
    let amounts = [Some(price.input), Some(price.output), price.cached_input];
    if amounts
        .iter()
        .flatten()
        .any(|v| !(v.is_finite() && *v >= 0.0))
    {
        return Err("A price is 0 or more dollars per million tokens.".to_owned());
    }
    let dir = data_dir.to_path_buf();
    let defs = tokio::task::spawn_blocking(move || load_harness_definitions(Some(&dir)))
        .await
        .map_err(|e| e.to_string())?;
    let def = (defs.iter().find(|d| &d.definition.harness_id == harness))
        .ok_or_else(|| format!("No harness '{harness}'."))?;
    let known = def.definition.models.iter().any(|m| m.id == model)
        || known_models.iter().any(|id| id == model);
    if !known {
        return Err(format!("'{harness}' has no model '{model}'."));
    }
    price.effective_date = price
        .effective_date
        .or_else(|| flow_engine::pricing::price_date_of(flow_contracts::now_utc_ms()));
    price.source = Some(flow_contracts::PriceSource::User);
    let path = data_dir.join("harnesses").join(format!("{harness}.json"));
    let mut file: serde_json::Map<String, serde_json::Value> =
        match tokio::fs::read_to_string(&path).await {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => serde_json::Map::new(),
            Err(e) => return Err(e.to_string()),
        };
    file.insert("harness_id".to_owned(), harness.as_str().into());
    let mut priced = serde_json::to_value(price).map_err(|e| e.to_string())?;
    // A cleared cached rate is written as `null`: left out, the shipped one would show through.
    if let serde_json::Value::Object(fields) = &mut priced {
        fields
            .entry("cached_input")
            .or_insert(serde_json::Value::Null);
    }
    let models = file
        .entry("models")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    let serde_json::Value::Array(models) = models else {
        return Err(format!("{}: `models` is not a list.", path.display()));
    };
    match (models.iter_mut())
        .find(|m| m.get("id").and_then(serde_json::Value::as_str) == Some(model))
    {
        Some(serde_json::Value::Object(entry)) => {
            entry.insert("price_per_mtok".to_owned(), priced);
        }
        Some(_) => {
            return Err(format!(
                "{}: a model entry is not an object.",
                path.display()
            ));
        }
        None => models.push(serde_json::json!({
            "id": model,
            "label": model,
            "efforts": [],
            "price_per_mtok": priced
        })),
    }
    let doc = serde_json::Value::Object(file);
    ensure_no_secret(&doc).map_err(|e| e.message)?;
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    tokio::fs::create_dir_all(data_dir.join("harnesses"))
        .await
        .map_err(|e| e.to_string())?;
    atomic_write_file(&path, &format!("{text}\n"))
        .await
        .map_err(|e| e.to_string())?;
    Ok(price)
}

/// Refuses model or effort identifiers starting with `-` or containing whitespace (D-058).
pub fn validate_cli_flag_safe_id(field: &str, raw: &str) -> Result<(), String> {
    if raw.starts_with('-') || raw.chars().any(char::is_whitespace) {
        return Err(format!(
            "Field '{field}' must not start with '-' or contain whitespace"
        ));
    }
    Ok(())
}

/// Validates model, effort, and fallback model IDs for flag-like or whitespace values (D-058).
#[must_use]
pub fn agent_cli_id_errors(
    prefix: &str,
    fallback_prefix: &str,
    model: Option<&str>,
    effort: Option<&str>,
    fallbacks: &[String],
) -> Vec<FieldValidationError> {
    let mut errors = Vec::new();
    let join = |p: &str, n: &str| {
        if p.is_empty() {
            n.to_owned()
        } else {
            format!("{p}.{n}")
        }
    };
    let mut check = |field: String, raw: &str| {
        if let Err(message) = validate_cli_flag_safe_id(&field, raw) {
            errors.push(FieldValidationError {
                field,
                code: "invalid_cli_id".to_owned(),
                message,
            });
        }
    };
    if let Some(m) = model {
        check(join(prefix, "model"), m);
    }
    if let Some(e) = effort {
        check(join(prefix, "effort"), e);
    }
    for (idx, fb) in fallbacks.iter().enumerate() {
        check(
            format!("{}[{idx}]", join(fallback_prefix, "fallback_models")),
            fb,
        );
    }
    errors
}

fn under(prefix: &str, rest: &str) -> String {
    if prefix.is_empty() {
        rest.to_owned()
    } else {
        format!("{prefix}.{rest}")
    }
}

/// Refuses a typed fallback's flag-like or whitespace model or effort id (D-058), naming the
/// field under `prefix` (`ui_meta.fallbacks[0].model`).
#[must_use]
pub fn typed_fallback_id_errors(
    prefix: &str,
    entries: &[FallbackEntry],
) -> Vec<FieldValidationError> {
    let mut errors = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let effort = entry.effort.as_ref().map(EffortId::as_str);
        for (name, raw) in [("model", Some(entry.model.as_str())), ("effort", effort)] {
            let field = under(prefix, &format!("fallbacks[{idx}].{name}"));
            if let Some(Err(message)) = raw.map(|raw| validate_cli_flag_safe_id(&field, raw)) {
                let code = "invalid_cli_id".to_owned();
                errors.push(FieldValidationError {
                    field,
                    code,
                    message,
                });
            }
        }
    }
    errors
}

/// Refuses a typed fallback on an unknown harness, or on one that cannot give the agent the
/// shell it runs, naming the field under `prefix` (`ui_meta.fallbacks[0]`).
#[must_use]
pub fn typed_fallback_harness_errors(
    prefix: &str,
    entries: &[FallbackEntry],
    shell: bool,
    registry: &dyn HarnessRegistry,
) -> Vec<FieldValidationError> {
    let facts: Vec<_> = (entries.iter())
        .filter_map(|e| {
            let backend = registry.get(&e.harness_id)?;
            Some(FallbackHarnessFacts {
                harness_id: e.harness_id.clone(),
                capabilities: backend.harness_capabilities(),
                models: (registry.descriptor(&e.harness_id)).map_or_default(|d| d.models),
                installed: true,
                login: LoginProbeStatus::Unknown,
                held: None,
            })
        })
        .collect();
    let needs = FallbackNeeds {
        shell,
        ..FallbackNeeds::default()
    };
    let refused = validate_fallback_entries(entries, needs, &facts).err();
    let refused = refused.into_iter().flatten().map(|mut e| {
        e.field = under(prefix, &e.field);
        e
    });
    refused.collect()
}

/// [`typed_fallback_harness_errors`] for an agent profile's `ui_meta.fallbacks`.
#[must_use]
pub fn profile_fallback_harness_errors(
    runtime: &AgentRuntimeConfig,
    ui_meta: Option<&AgentUiMetadata>,
    registry: &dyn HarnessRegistry,
) -> Vec<FieldValidationError> {
    let shell = match runtime {
        AgentRuntimeConfig::CliHarness { tools, .. } => tools.shell,
        AgentRuntimeConfig::CustomProgram { .. } => false,
    };
    let typed = ui_meta.and_then(|m| m.fallbacks.as_ref());
    let typed = typed.map_or(&[][..], |f| f.entries());
    typed_fallback_harness_errors("ui_meta", typed, shell, registry)
}

/// Validates CLI IDs on an [`AgentRuntimeConfig`] + optional [`AgentUiMetadata`] (D-058).
#[must_use]
pub fn agent_runtime_cli_id_errors(
    runtime: &AgentRuntimeConfig,
    ui_meta: Option<&AgentUiMetadata>,
) -> Vec<FieldValidationError> {
    let (model, effort) = match runtime {
        AgentRuntimeConfig::CliHarness { model, effort, .. } => (
            (!model.trim().is_empty()).then_some(model.as_str()),
            effort.as_ref().map(EffortId::as_str),
        ),
        AgentRuntimeConfig::CustomProgram { .. } => (None, None),
    };
    let fallbacks = ui_meta.map_or(&[][..], |m| m.fallback_models.as_slice());
    let mut errors = agent_cli_id_errors("runtime", "ui_meta", model, effort, fallbacks);
    let typed = ui_meta.and_then(|m| m.fallbacks.as_ref());
    let typed = typed.map_or(&[][..], |f| f.entries());
    errors.extend(typed_fallback_id_errors("ui_meta", typed));
    errors
}

/// An override's `asset_output_path` that a run cannot use (`unknown_output_path_name` and the
/// other codes of [`output_path_problem`]), named `<prefix>.asset_output_path`.
#[must_use]
pub fn output_path_errors(prefix: &str, ov: &AgentOverride) -> Vec<FieldValidationError> {
    let problem = ov.asset_output_path.as_ref().and_then(output_path_problem);
    let error = problem.map(|(code, message)| FieldValidationError {
        field: under(prefix, "asset_output_path"),
        code: code.to_owned(),
        message,
    });
    error.into_iter().collect()
}

/// The checks of a flow node's override: flag-safe CLI IDs (D-058) and its output path.
fn flow_node_override_errors(prefix: &str, ov: &AgentOverride) -> Vec<FieldValidationError> {
    let mut errors = agent_cli_id_errors(
        prefix,
        prefix,
        ov.model.as_deref(),
        ov.effort.as_ref().map(EffortId::as_str),
        ov.fallback_models.as_deref().unwrap_or(&[]),
    );
    errors.extend(output_path_errors(prefix, ov));
    errors
}

/// Validates every agent node override's model/effort/fallback IDs (D-058) and output path in
/// a [`FlowConfigFile`].
pub fn ensure_flow_config_cli_ids(
    config: &FlowConfigFile,
) -> Result<(), Vec<FieldValidationError>> {
    let errors: Vec<_> = config
        .agents
        .iter()
        .enumerate()
        .flat_map(|(idx, agent)| {
            agent.overrides.iter().flat_map(move |ov| {
                flow_node_override_errors(&format!("agents[{idx}].overrides"), ov)
            })
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Validates every agent node override's model/effort/fallback IDs (D-058) and output path in
/// a [`FlowGraph`].
pub fn ensure_flow_graph_cli_ids(graph: &FlowGraph) -> Result<(), Vec<FieldValidationError>> {
    let errors: Vec<_> = graph
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(idx, node)| match &node.kind {
            NodeKind::Agent {
                overrides: Some(ov),
                ..
            } => flow_node_override_errors(&format!("nodes[{idx}].overrides"), ov),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::Agent {
                overrides: None, ..
            }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => Vec::new(),
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn custom_root_loaders_read_from_explicit_directory_without_env_mutation()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let agents_dir = tmp.path().join("agents");
        let flows_dir = tmp.path().join("flows");
        let sessions_dir = tmp.path().join("sessions");
        std::fs::create_dir_all(&agents_dir)?;
        std::fs::create_dir_all(&flows_dir)?;
        std::fs::create_dir_all(&sessions_dir)?;

        std::fs::write(
            agents_dir.join("agt_custom.json"),
            "{\"agent_id\":\"agt_custom\"}",
        )?;
        std::fs::write(
            flows_dir.join("tpl_custom.json"),
            "{\"flow_id\":\"tpl_custom\"}",
        )?;
        std::fs::write(
            sessions_dir.join("tpl_session_custom.json"),
            "{\"template_id\":\"tpl_session_custom\"}",
        )?;

        let agents = load_agent_definition_entries_from(Some(tmp.path()));
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].0, "agt_custom.json");

        let flows = load_flow_definition_entries_from(Some(tmp.path()));
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].0, "tpl_custom.json");

        let sessions = load_session_definition_entries_from(Some(tmp.path()));
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].0, "tpl_session_custom.json");

        // Theme contract & base theme honour an explicit definitions root.
        let mut contract_doc: serde_json::Value =
            serde_json::from_str(embedded_fallback::THEME_CONTRACT)?;
        contract_doc["version"] = serde_json::json!(99);
        std::fs::write(
            tmp.path().join("theme-contract.json"),
            serde_json::to_vec(&contract_doc)?,
        )?;
        let (custom_contract, _) = load_theme_contract_from(Some(tmp.path()))
            .map_err(|err| format!("load custom contract: {err}"))?;
        assert_eq!(custom_contract.version, 99);

        let base_dir = tmp.path().join("themes/base");
        std::fs::create_dir_all(&base_dir)?;
        let mut base_manifest: serde_json::Value =
            serde_json::from_str(embedded_fallback::BASE_THEME_MANIFEST)?;
        base_manifest["name"] = serde_json::json!("Custom Built-in");
        std::fs::write(
            base_dir.join("prometheon-theme.json"),
            serde_json::to_vec(&base_manifest)?,
        )?;
        std::fs::write(
            base_dir.join("theme.json"),
            embedded_fallback::BASE_THEME_JSON,
        )?;
        let (custom_base, _, _) = load_base_theme_from(Some(tmp.path()))
            .map_err(|err| format!("load custom base theme: {err}"))?;
        assert_eq!(custom_base.name, "Custom Built-in");

        Ok(())
    }

    #[test]
    fn build_generated_embedded_fallback_matches_definitions_directory() {
        let defs_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions");

        for (subdir, embedded) in [
            ("agents", embedded_fallback::AGENTS),
            ("flows", embedded_fallback::FLOWS),
            ("harnesses", embedded_fallback::HARNESSES),
            ("sessions", embedded_fallback::SESSIONS),
            ("asset-templates", embedded_fallback::ASSET_TEMPLATES),
            ("languages", embedded_fallback::LANGUAGES),
        ] {
            let disk_entries = read_json_dir_sync(&defs_root.join(subdir));
            assert!(
                !disk_entries.is_empty(),
                "expected definitions/{subdir} entries"
            );

            let embedded_owned: Vec<(String, String)> = embedded
                .iter()
                .map(|(name, body)| ((*name).to_owned(), (*body).to_owned()))
                .collect();
            assert_eq!(
                embedded_owned, disk_entries,
                "build-time embedded fallback for '{subdir}' must match definitions/{subdir}"
            );
        }

        for (rel, embedded) in [
            ("theme-contract.json", embedded_fallback::THEME_CONTRACT),
            (
                "themes/base/prometheon-theme.json",
                embedded_fallback::BASE_THEME_MANIFEST,
            ),
            ("themes/base/theme.json", embedded_fallback::BASE_THEME_JSON),
        ] {
            let disk = std::fs::read_to_string(defs_root.join(rel)).ok();
            assert_eq!(
                disk.as_deref(),
                Some(embedded),
                "build-time embedded fallback for '{rel}' must match definitions/{rel}"
            );
        }
    }

    #[test]
    fn the_english_catalog_is_the_exported_one() {
        let exported = include_str!("../../../definitions/languages/en.json");
        let english: LanguageCatalog = serde_json::from_str(exported).unwrap_or_default();
        assert!(english.0.len() > 1_000);
        assert_eq!(english_catalog(), &english);
    }

    #[test]
    fn definition_sort_key_orders_by_sort_index_then_id() {
        let mut items: Vec<(Option<u32>, &str)> = vec![
            (None, "b_no_index"),
            (Some(u32::MAX), "z_max_index"),
            (Some(2), "b_tie"),
            (None, "a_no_index"),
            (Some(0), "z_first"),
            (Some(2), "a_tie"),
        ];
        items.sort_by(|a, b| definition_sort_key(a.0, a.1).cmp(&definition_sort_key(b.0, b.1)));

        let ordered_ids: Vec<&str> = items.into_iter().map(|(_, id)| id).collect();
        assert_eq!(
            ordered_ids,
            vec![
                "z_first",
                "a_tie",
                "b_tie",
                "z_max_index",
                "a_no_index",
                "b_no_index",
            ]
        );
    }

    #[test]
    fn shipped_harness_definitions_cover_all_six_harnesses_without_capabilities()
    -> Result<(), Box<dyn std::error::Error>> {
        let loaded = load_harness_definitions(None);
        let expected = [
            ("ClaudeCode", "ClaudeCodeHarness", "claude", "", 0, 11),
            ("Codex", "CodexHarness", "codex", "", 0, 12),
            ("Antigravity", "AntigravityHarness", "agy", "", 0, 12),
            ("Pi", "PiHarness", "pi", "", 0, 10),
            ("Hermes", "HermesHarness", "hermes", "hermes-default", 2, 3),
            ("OpenCode", "OpenCodeHarness", "opencode", "", 0, 8),
        ];
        assert_eq!(loaded.len(), expected.len());

        for (entry, (id, class, bin, default_model, model_count, cmd_count)) in
            loaded.iter().zip(expected)
        {
            assert_eq!(entry.definition.harness_id.as_str(), id);
            assert_eq!(entry.definition.harness_class, class);
            assert_eq!(entry.definition.binary_name, bin);
            assert_eq!(
                entry.definition.default_model.as_deref(),
                (!default_model.is_empty()).then_some(default_model)
            );
            assert_eq!(entry.definition.models.len(), model_count);
            assert_eq!(entry.definition.commands.len(), cmd_count);
            let raw_val: serde_json::Value = serde_json::from_str(&entry.raw_json)?;
            assert!(
                raw_val.get("capabilities").is_none(),
                "{id} must not declare capabilities"
            );
            let expected_install_hint =
                (id == "Pi").then_some("npm install -g @earendil-works/pi-coding-agent");
            assert_eq!(
                entry.definition.install_hint.as_deref(),
                expected_install_hint,
                "{id} unexpected install_hint"
            );
            let expected_version = match id {
                "ClaudeCode" => Some("2.1.352"),
                "Codex" => Some("0.180.0"),
                "Antigravity" => Some("1.6.6"),
                "Pi" => Some("1.8.0"),
                "OpenCode" => Some("2.6.7"),
                _ => None,
            };
            assert_eq!(
                entry.definition.checked_versions.as_deref(),
                expected_version,
                "{id} unexpected checked_versions"
            );
            // Size defaults are our own rough heuristics, labelled as such, so every harness
            // ships them; a price is a claim about a provider, shipped only as read from its
            // published list and dated (below).
            assert!(
                entry.definition.estimate_defaults.is_some(),
                "{id} must ship estimate_defaults"
            );
            for model in &entry.definition.models {
                let expected_default_effort: Option<&str> = None;
                assert_eq!(
                    model.default_effort.as_ref().map(EffortId::as_str),
                    expected_default_effort,
                    "{id}/{} unexpected default_effort",
                    model.id
                );
                if let Some(price) = model.price_per_mtok {
                    assert!(
                        price.source == Some(flow_contracts::PriceSource::ProviderList)
                            && price.effective_date.is_some(),
                        "{id}/{} ships a price that is not the provider's dated list",
                        model.id
                    );
                }
            }
            let claude_stdio_args: &[&str] = &[
                "--print",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
                "--setting-sources",
                "",
                "--strict-mcp-config",
                "--disable-slash-commands",
            ];
            for cmd in &entry.definition.commands {
                let expected_parser = match (id, cmd.command.as_str()) {
                    ("Antigravity" | "ClaudeCode" | "Codex", "/usage") => Some("usage"),
                    ("Antigravity" | "OpenCode" | "Pi", "/models")
                    | ("ClaudeCode" | "Codex", "/model") => Some("models"),
                    ("Pi", "/login") => Some("auth"),
                    _ => None,
                };
                assert_eq!(
                    cmd.output_parser.as_deref(),
                    expected_parser,
                    "{id}/{} unexpected output_parser",
                    cmd.command
                );
                let expected_args: Option<&[&str]> = match (id, cmd.command.as_str()) {
                    ("Antigravity", "/usage") => Some(&["usage", "--json"]),
                    ("Antigravity", "/models") => Some(&["models"]),
                    ("Antigravity", "/mcp") => Some(&["mcp", "list"]),
                    ("Antigravity", "/plugin") => Some(&["plugin", "list"]),
                    ("ClaudeCode", "/usage" | "/model") => Some(claude_stdio_args),
                    ("ClaudeCode" | "Codex", "/doctor") => Some(&["doctor"]),
                    ("ClaudeCode", "/status") => Some(&["auth", "status"]),
                    ("Codex", "/usage" | "/model") => Some(&["app-server", "--stdio"]),
                    ("Codex", "/features") => Some(&["features", "list"]),
                    ("OpenCode", "/models") => Some(&["models", "--standalone"]),
                    ("OpenCode", "/agents") => Some(&["debug", "agents"]),
                    ("OpenCode", "/stats") => Some(&["stats"]),
                    ("Pi", "/login") => Some(&["auth", "check", "--json", "--no-refresh"]),
                    ("Pi", "/models") => Some(&["--list-models"]),
                    ("Pi", "/list") => Some(&["list"]),
                    _ => None,
                };
                assert_eq!(
                    cmd.args,
                    expected_args.map(|items| items.iter().map(|s| (*s).to_owned()).collect()),
                    "{id}/{} unexpected args",
                    cmd.command
                );
            }
        }

        let mut bad_default = loaded[0].definition.clone();
        bad_default.default_model = Some("nonexistent-model".to_owned());
        assert!(validate_harness_definition(&bad_default).is_err());
        Ok(())
    }

    #[test]
    fn user_harness_override_merges_key_by_key_and_preserves_unknown_keys_across_round_trip()
    -> Result<(), Box<dyn std::error::Error>> {
        let data_dir = TempDir::new()?;
        let user_dir = data_dir.path().join("harnesses");
        std::fs::create_dir_all(&user_dir)?;
        std::fs::write(
            user_dir.join("ClaudeCode.json"),
            r#"{
              "default_model": "claude-sonnet-5-5",
              "billing_mode": "plan",
              "x_meta": { "owner": "team-a" },
              "models": [
                {
                  "id": "claude-opus-5-5",
                  "label": "Claude Opus 5.5",
                  "efforts": ["low", "medium", "high", "max"],
                  "price_per_mtok": { "input": 4.5, "output": 25.0, "cached_input": 0.5 },
                  "context_window": 1000000
                },
                {
                  "id": "claude-sonnet-5-5",
                  "label": "Claude Sonnet 5.5",
                  "efforts": ["low", "medium", "high"]
                }
              ],
              "commands": [
                {
                  "command": "/usage",
                  "label": "Custom Quota",
                  "x_cmd_tag": true
                }
              ]
            }"#,
        )?;
        // Also verify key-by-key model merging against a harness that still ships models.
        std::fs::write(
            user_dir.join("Hermes.json"),
            r#"{
              "models": [
                {
                  "id": "hermes-default",
                  "price_per_mtok": { "input": 1.0, "output": 2.0 }
                }
              ]
            }"#,
        )?;

        let first = load_harness_definitions(Some(data_dir.path()));
        let claude = first
            .iter()
            .find(|h| h.definition.harness_id.as_str() == "ClaudeCode")
            .ok_or("missing ClaudeCode")?;
        assert_eq!(
            claude.definition.default_model.as_deref(),
            Some("claude-sonnet-5-5")
        );
        assert_eq!(claude.definition.models.len(), 2);
        let opus = claude
            .definition
            .models
            .iter()
            .find(|m| m.id == "claude-opus-5-5")
            .ok_or("missing opus")?;
        assert_eq!(opus.label, "Claude Opus 5.5");
        let price = opus.price_per_mtok.ok_or("missing price")?;
        assert!((price.input - 4.5).abs() < f64::EPSILON);
        assert!((price.output - 25.0).abs() < f64::EPSILON);
        assert_eq!(price.cached_input, Some(0.5));
        let usage = claude
            .definition
            .commands
            .iter()
            .find(|c| c.command == "/usage")
            .ok_or("missing /usage")?;
        assert_eq!(usage.label, "Custom Quota");
        assert_eq!(
            usage.description,
            "How much of your Claude plan is used, per rolling window"
        );
        assert!(usage.args.is_some());

        let hermes = first
            .iter()
            .find(|h| h.definition.harness_id.as_str() == "Hermes")
            .ok_or("missing Hermes")?;
        let hermes_default = hermes
            .definition
            .models
            .iter()
            .find(|m| m.id == "hermes-default")
            .ok_or("missing hermes-default")?;
        assert_eq!(hermes_default.label, "Hermes Default");
        assert!(hermes_default.price_per_mtok.is_some());

        // Write merged JSON back to disk and reload (round trip).
        std::fs::write(user_dir.join("ClaudeCode.json"), &claude.raw_json)?;
        let second = load_harness_definitions(Some(data_dir.path()));
        let round_tripped = second
            .iter()
            .find(|h| h.definition.harness_id.as_str() == "ClaudeCode")
            .ok_or("missing round-tripped")?;
        let val: serde_json::Value = serde_json::from_str(&round_tripped.raw_json)?;
        assert_eq!(val["billing_mode"], "plan");
        assert_eq!(val["x_meta"]["owner"], "team-a");
        assert_eq!(val["models"][0]["context_window"], 1_000_000);
        let usage_json = val["commands"]
            .as_array()
            .and_then(|commands| commands.iter().find(|c| c["command"] == "/usage"))
            .ok_or("missing /usage after the round trip")?;
        assert_eq!(usage_json["x_cmd_tag"], true);
        Ok(())
    }

    #[test]
    fn adding_a_model_needs_only_a_json_edit() -> Result<(), Box<dyn std::error::Error>> {
        let data_dir = TempDir::new()?;
        let user_dir = data_dir.path().join("harnesses");
        std::fs::create_dir_all(&user_dir)?;
        std::fs::write(
            user_dir.join("Codex.json"),
            r#"{
              "models": [
                {
                  "id": "gpt-9-preview",
                  "label": "GPT-9 Preview",
                  "efforts": ["low", "xhigh"],
                  "default_effort": "xhigh"
                }
              ]
            }"#,
        )?;

        let loaded = load_harness_definitions(Some(data_dir.path()));
        let codex = loaded
            .iter()
            .find(|h| h.definition.harness_id.as_str() == "Codex")
            .ok_or("missing Codex")?;
        assert_eq!(codex.definition.models.len(), 1);
        let added = codex
            .definition
            .models
            .iter()
            .find(|m| m.id == "gpt-9-preview")
            .ok_or("added model missing")?;
        assert_eq!(added.label, "GPT-9 Preview");
        assert_eq!(
            added
                .efforts
                .iter()
                .map(EffortId::as_str)
                .collect::<Vec<_>>(),
            vec!["low", "xhigh"]
        );
        Ok(())
    }

    #[test]
    fn harness_env_names_and_billing_effects_are_checked() -> Result<(), Box<dyn std::error::Error>>
    {
        let data_dir = TempDir::new()?;
        let user_dir = data_dir.path().join("harnesses");
        std::fs::create_dir_all(&user_dir)?;
        for (id, body) in [
            (
                "Codex",
                r#"{"login_env_names": ["CODEX_LOGIN"], "billing_env_vars": [{"name": "CODEX_BILLING", "effect": "Bills another account."}]}"#,
            ),
            ("ClaudeCode", r#"{"login_env_names": ["1BAD"]}"#),
            (
                "Pi",
                r#"{"billing_env_vars": [{"name": "PI_BILLING", "effect": " "}]}"#,
            ),
        ] {
            std::fs::write(user_dir.join(format!("{id}.json")), body)?;
        }
        let facts = |loaded: &[LoadedHarnessDefinition], id: &str| {
            (loaded.iter())
                .find(|h| h.definition.harness_id.as_str() == id)
                .map(|h| h.definition.env_facts())
        };
        let (shipped, loaded) = (
            load_harness_definitions(None),
            load_harness_definitions(Some(data_dir.path())),
        );
        let codex = facts(&loaded, "Codex")
            .flatten()
            .ok_or("Codex facts missing")?;
        assert_eq!(codex.login_env_names, ["CODEX_LOGIN"]);
        assert_eq!(codex.billing_env_vars[0].name, "CODEX_BILLING");
        // A refused override leaves the shipped definition as it is.
        for id in ["ClaudeCode", "Pi"] {
            assert_eq!(facts(&loaded, id), facts(&shipped, id), "{id}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn write_legacy_export_file_keeps_first_pre_upgrade_copy_and_skips_equal_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let path = tmp.path().join("agt_x.json");
        let backup = tmp.path().join(".agt_x.json.pre-upgrade");

        std::fs::write(&path, r#"{"a":1}"#)?;
        let hash = write_legacy_export_file(&path, "{\n  \"a\": 1\n}\n").await?;
        assert_eq!(hash, content_hash("{\n  \"a\": 1\n}\n"));
        assert!(!backup.exists());

        std::fs::write(&backup, b"first copy\n")?;
        std::fs::write(&path, b"second differing copy\n")?;
        let _ = write_legacy_export_file(&path, "{\"a\":2}\n").await?;
        assert_eq!(std::fs::read(&backup)?, b"first copy\n");
        assert_eq!(std::fs::read_to_string(&path)?, "{\"a\":2}\n");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro_dir = tmp.path().join("ro");
            std::fs::create_dir_all(&ro_dir)?;
            let ro_path = ro_dir.join("agt_ro.json");
            let ro_backup = ro_dir.join(".agt_ro.json.pre-upgrade");
            std::fs::write(&ro_path, b"hand edited\n")?;
            std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o555))?;
            let can_write_ro = std::fs::File::create(ro_dir.join("probe")).is_ok();
            let err_res = if can_write_ro {
                None
            } else {
                Some(write_legacy_export_file(&ro_path, "{\"a\":3}\n").await)
            };
            std::fs::set_permissions(&ro_dir, std::fs::Permissions::from_mode(0o755))?;
            if let Some(res) = err_res {
                assert!(res.is_err());
                assert!(!ro_backup.exists());
                assert_eq!(std::fs::read(&ro_path)?, b"hand edited\n");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn atomic_write_bytes_removes_temp_file_on_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let blocking_dir = tmp.path().join("target_dir");
        std::fs::create_dir(&blocking_dir)?;
        let res = atomic_write_bytes(&blocking_dir, b"payload").await;
        assert!(res.is_err());
        let leftover_tmps: Vec<_> = std::fs::read_dir(tmp.path())?
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty());
        Ok(())
    }

    #[test]
    fn validate_safe_config_id_and_stem_preserve_charset_errors_and_sanitization() {
        for valid in ["agt_starter_backend", "tpl-software_01", "A9-_z"] {
            assert_eq!(
                validate_safe_config_id(valid, "agent").ok(),
                Some(valid),
                "{valid} should be accepted"
            );
            assert_eq!(safe_config_stem(valid, "invalid_agent"), valid);
        }

        for (bad, expected_stem) in [
            ("", "invalid_flow"),
            ("../escape", "___escape"),
            ("foo/bar", "foo_bar"),
            ("a\\b", "a_b"),
            ("with space", "with_space"),
            ("dots.here", "dots_here"),
            ("bad\0nul", "bad_nul"),
            ("café", "caf_"),
        ] {
            let err = validate_safe_config_id(bad, "flow");
            assert!(
                matches!(&err, Err(e) if e.kind() == std::io::ErrorKind::InvalidInput
                    && e.to_string() == format!("Invalid flow id '{bad}' for config file path")),
                "unexpected result for '{bad}': {err:?}"
            );
            assert_eq!(safe_config_stem(bad, "invalid_flow"), expected_stem);
        }
    }
}

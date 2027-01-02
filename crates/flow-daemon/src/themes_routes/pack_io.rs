//! Local pack readers, canonical install preparation, hashing, and compilation helpers for
//! `/api/themes` (PACK-01).
//!
//! GitHub URL parsing, HTTPS downloads, and repo staging live in [`super::github`]; refusal
//! wording and HTTP envelope helpers live in [`super::refusal`].

use std::{collections::BTreeMap, path::Path};

use axum::response::Response;
use flow_contracts::{
    Blake3Hash, ExtensionCompatibility, THEME_DEFAULT_THEME_FILE, THEME_MANIFEST_FILE,
    THEME_PACK_BODY_MAX_BYTES, ThemeAssetKind, ThemeBadAssetCause, ThemePackId, ThemePackManifest,
    ThemePackNotice, ThemePackRefusal, ThemePackTheme, ThemeRawCssNotice, ThemeSizeUnit,
};
use flow_engine::{
    extension_pack::{pack_notice_hash, parse_pack_json},
    theme_compile::{CompileInput, CompileScope, CompiledTheme, compile_theme},
    theme_contract::ThemeContract,
    theme_pack::{CheckedThemePack, ThemeCheckContext, ThemePackEntry, check_theme_pack},
};
use serde_json::Value;

use crate::{
    definitions::{load_base_theme, load_bundled_default_theme_id, load_theme_contract},
    pack_store::{self, ReadProblem},
};

use super::{
    CORE_VERSION,
    github::{PreparedThemeSource, read_cloned_theme_repo},
    media_strip::{decode_base64_bounded, strip_picture},
    refusal::{cap_u64, cap_usize, clip, contains_bidi_or_format, internal, secret_in, unreadable},
};

pub(crate) use super::refusal::worded;

/// Maximum files walked inside one pack folder before refusing as oversized/unreadable.
pub(super) const MAX_FOLDER_ENTRIES: usize = 512;

#[cfg(test)]
thread_local! {
    static TEST_CORE_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_test_core_loads() {
    TEST_CORE_LOADS.with(|c| c.set(0));
}

#[cfg(test)]
pub(super) fn test_core_loads() -> usize {
    TEST_CORE_LOADS.with(std::cell::Cell::get)
}

pub(crate) struct CoreThemes {
    pub(crate) contract: ThemeContract,
    pub(super) contract_hash: Blake3Hash,
    pub(super) base_manifest: ThemePackManifest,
    pub(super) base_theme: ThemePackTheme,
    pub(super) base_hash: Blake3Hash,
    pub(super) default_pack: Option<ThemePackId>,
}

impl CoreThemes {
    pub(crate) fn load_inner(contract_override: Option<&Path>) -> Result<Self, String> {
        #[cfg(test)]
        TEST_CORE_LOADS.with(|c| c.set(c.get() + 1));

        let (contract, contract_raw) = match contract_override {
            Some(path) => {
                let bytes = pack_store::read_reference_file(path, 4 * 1024 * 1024)
                    .map_err(|p| p.sentence(&path.display().to_string()))?;
                let raw = String::from_utf8(bytes)
                    .map_err(|_| format!("{} is not UTF-8.", path.display()))?;
                let parsed = ThemeContract::from_slice(raw.as_bytes()).map_err(|e| {
                    format!("{} is not a valid theme contract: {e}", path.display())
                })?;
                (parsed, raw)
            }
            None => load_theme_contract()?,
        };
        let (base_manifest, base_theme, base_raw) = load_base_theme()?;
        Ok(Self {
            contract,
            contract_hash: Blake3Hash::new(
                blake3::hash(contract_raw.as_bytes()).to_hex().to_string(),
            ),
            base_manifest,
            base_theme,
            base_hash: Blake3Hash::new(blake3::hash(base_raw.as_bytes()).to_hex().to_string()),
            default_pack: load_bundled_default_theme_id(),
        })
    }

    pub(super) fn load() -> Result<Self, Response> {
        Self::load_inner(None).map_err(internal)
    }
}

pub(crate) struct RawFile {
    pub(crate) path: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) link: bool,
}

/// Root-level git/repository metadata and authoring files skipped when reading a theme pack
/// directly from its git repository folder.
///
/// Applies ONLY at the pack root (`depth == 0`) to regular files and directories; files inside
/// `assets/` or any other subfolder, arbitrary unknown root files, and symlinks anywhere in the
/// pack are never skipped.
pub(super) fn is_skipped_repo_root_entry(name: &str, is_dir: bool) -> bool {
    if is_dir {
        matches!(name, ".git" | "LICENSES" | "tools")
    } else {
        matches!(
            name,
            ".git" | ".gitignore" | "README.md" | "AGENTS.md" | "DESIGN.md" | "test.sh"
        ) || (name.starts_with("LICENSE") && name != "LICENSES")
    }
}

pub(crate) fn read_source_folder(
    path: &Path,
    contract: &ThemeContract,
) -> Result<Vec<RawFile>, ThemePackRefusal> {
    let folder = pack_store::open_source_folder(path)
        .map_err(|p| unreadable(p.sentence(&path.display().to_string())))?;
    let pack_cap = usize::try_from(contract.assets.limits.pack_bytes).unwrap_or(16 * 1024 * 1024);
    // Quick check for the manifest first so pointing at an unrelated folder fails without walking.
    match folder.read(THEME_MANIFEST_FILE, pack_cap) {
        Ok(_) => {}
        Err(ReadProblem::Link) => {
            return Err(unreadable(format!("{THEME_MANIFEST_FILE} is a link.")));
        }
        Err(ReadProblem::TooLarge { bytes }) => {
            return Err(ThemePackRefusal::TooLarge {
                path: THEME_MANIFEST_FILE.to_owned(),
                size: cap_u64(bytes),
                max: cap_u64(contract.assets.limits.manifest_bytes),
                unit: ThemeSizeUnit::Bytes,
            });
        }
        Err(ReadProblem::NotAbsolute | ReadProblem::Unreadable(_)) => {
            return Err(unreadable(format!(
                "The pack has no {THEME_MANIFEST_FILE}."
            )));
        }
    }
    let walked = folder
        .walk_skipping_root(
            MAX_FOLDER_ENTRIES,
            pack_cap,
            pack_cap,
            &is_skipped_repo_root_entry,
        )
        .map_err(|problem| match problem {
            ReadProblem::TooLarge { bytes } => ThemePackRefusal::TooLarge {
                path: String::new(),
                size: cap_u64(bytes),
                max: cap_u64(contract.assets.limits.pack_bytes),
                unit: ThemeSizeUnit::Bytes,
            },
            ReadProblem::NotAbsolute | ReadProblem::Link | ReadProblem::Unreadable(_) => {
                unreadable(problem.sentence(&path.display().to_string()))
            }
        })?;
    Ok(walked
        .into_iter()
        .map(|e| RawFile {
            path: e.path,
            bytes: e.bytes,
            link: e.link,
        })
        .collect())
}

/// Unpacks a raw JSON `ThemePackFile` value (from a single-file pack on disk or an inline body)
/// into virtual files so it runs through the exact same `check_theme_pack` pipeline as a folder.
fn unpack_pack_file_value(
    value: &Value,
    contract: &ThemeContract,
) -> Result<Vec<RawFile>, ThemePackRefusal> {
    let pack = value
        .as_object()
        .ok_or_else(|| unreadable("The pack file is not a JSON object."))?;
    for key in pack.keys() {
        if !matches!(
            key.as_str(),
            "manifest" | "theme" | "icons" | "vectors" | "raw_css" | "assets"
        ) {
            secret_in("pack", key)?;
            return Err(unreadable(format!(
                "The pack file holds an unknown entry '{}'.",
                clip(key)
            )));
        }
    }
    let manifest_val = pack
        .get("manifest")
        .ok_or_else(|| unreadable("The pack file has no manifest."))?;
    let manifest_bytes = serde_json::to_vec(manifest_val)
        .map_err(|_| unreadable("The pack file's manifest cannot be read."))?;
    let mut files = vec![RawFile {
        path: THEME_MANIFEST_FILE.to_owned(),
        bytes: manifest_bytes,
        link: false,
    }];
    let manifest_obj = manifest_val.as_object();
    let theme_name = manifest_obj
        .and_then(|m| m.get("theme"))
        .and_then(Value::as_str)
        .unwrap_or(THEME_DEFAULT_THEME_FILE);
    if let Some(theme_val) = pack.get("theme") {
        let bytes = serde_json::to_vec(theme_val)
            .map_err(|_| unreadable("The pack file's theme cannot be read."))?;
        files.push(RawFile {
            path: theme_name.to_owned(),
            bytes,
            link: false,
        });
    }
    for (field, fallback, alt_fallback) in [
        ("icons", "icons.json", "unlisted-icons.json"),
        ("vectors", "vectors.json", "unlisted-vectors.json"),
    ] {
        if let Some(val) = pack.get(field)
            && !val.is_null()
        {
            let name = manifest_obj
                .and_then(|m| m.get(field))
                .and_then(Value::as_str)
                .unwrap_or(if theme_name == fallback {
                    alt_fallback
                } else {
                    fallback
                });
            let bytes = serde_json::to_vec(val)
                .map_err(|_| unreadable(format!("The pack file's {field} cannot be read.")))?;
            files.push(RawFile {
                path: name.to_owned(),
                bytes,
                link: false,
            });
        }
    }
    if let Some(raw_css_val) = pack.get("raw_css")
        && !raw_css_val.is_null()
    {
        let css = raw_css_val
            .as_str()
            .ok_or_else(|| unreadable("The pack file's raw_css is not text."))?;
        let name = manifest_obj
            .and_then(|m| m.get("raw_css"))
            .and_then(Value::as_str)
            .unwrap_or(if theme_name == "raw.css" {
                "unlisted-raw.css"
            } else {
                "raw.css"
            });
        files.push(RawFile {
            path: name.to_owned(),
            bytes: css.as_bytes().to_vec(),
            link: false,
        });
    }
    // Map each manifest asset id -> its file path inside the pack (first seen if duplicate;
    // `read_manifest` refuses duplicate asset ids).
    let mut id_to_file: BTreeMap<&str, &str> = BTreeMap::new();
    if let Some(assets_arr) = manifest_obj
        .and_then(|m| m.get("assets"))
        .and_then(Value::as_array)
    {
        for item in assets_arr {
            if let (Some(id), Some(file)) = (
                item.get("id").and_then(Value::as_str),
                item.get("file").and_then(Value::as_str),
            ) {
                id_to_file.entry(id).or_insert(file);
            }
        }
    }
    if let Some(assets_val) = pack.get("assets")
        && !assets_val.is_null()
    {
        let assets_map = assets_val
            .as_object()
            .ok_or_else(|| unreadable("The pack file's assets field is not an object."))?;
        let pack_cap =
            usize::try_from(contract.assets.limits.pack_bytes).unwrap_or(16 * 1024 * 1024);
        let mut decoded_total: usize = files.iter().map(|f| f.bytes.len()).sum();
        for (asset_id, b64_val) in assets_map {
            let Some(&file_path) = id_to_file.get(asset_id.as_str()) else {
                secret_in("pack", asset_id)?;
                return Err(ThemePackRefusal::BadAsset {
                    asset: clip(asset_id),
                    cause: ThemeBadAssetCause::Unlisted,
                });
            };
            let b64 = b64_val.as_str().ok_or_else(|| ThemePackRefusal::BadAsset {
                asset: asset_id.clone(),
                cause: ThemeBadAssetCause::WrongFormat,
            })?;
            let remaining = pack_cap.saturating_sub(decoded_total);
            // Allow reading up to pack_cap + 1 so `TooLarge` reports cleanly vs malformed base64.
            let decoded =
                decode_base64_bounded(b64, remaining.saturating_add(1)).ok_or_else(|| {
                    let approx = (b64.len() / 4).saturating_mul(3);
                    if approx > remaining {
                        ThemePackRefusal::TooLarge {
                            path: String::new(),
                            size: cap_usize(decoded_total.saturating_add(approx)),
                            max: cap_u64(contract.assets.limits.pack_bytes),
                            unit: ThemeSizeUnit::Bytes,
                        }
                    } else {
                        ThemePackRefusal::BadAsset {
                            asset: asset_id.clone(),
                            cause: ThemeBadAssetCause::WrongFormat,
                        }
                    }
                })?;
            decoded_total = decoded_total.saturating_add(decoded.len());
            files.push(RawFile {
                path: file_path.to_owned(),
                bytes: decoded,
                link: false,
            });
        }
    }
    Ok(files)
}

/// Reads and unpacks a single-file theme pack from raw JSON bytes.
pub(crate) fn read_single_file_pack_bytes(
    bytes: &[u8],
    contract: &ThemeContract,
) -> Result<Vec<RawFile>, ThemePackRefusal> {
    if bytes.len() > THEME_PACK_BODY_MAX_BYTES {
        return Err(ThemePackRefusal::TooLarge {
            path: String::new(),
            size: cap_usize(bytes.len()),
            max: cap_usize(THEME_PACK_BODY_MAX_BYTES),
            unit: ThemeSizeUnit::Bytes,
        });
    }
    let parsed = parse_pack_json(bytes)
        .map_err(|p| unreadable(format!("The pack file {}", p.sentence())))?;
    unpack_pack_file_value(&parsed, contract)
}

/// Reads and unpacks a single-file theme pack from an absolute local file path.
pub(crate) fn read_single_file_pack(
    path: &Path,
    contract: &ThemeContract,
) -> Result<Vec<RawFile>, ThemePackRefusal> {
    let bytes =
        pack_store::read_source_file(path, THEME_PACK_BODY_MAX_BYTES).map_err(|problem| {
            match problem {
                ReadProblem::TooLarge { bytes } => ThemePackRefusal::TooLarge {
                    path: String::new(),
                    size: cap_u64(bytes),
                    max: cap_usize(THEME_PACK_BODY_MAX_BYTES),
                    unit: ThemeSizeUnit::Bytes,
                },
                ReadProblem::NotAbsolute | ReadProblem::Link | ReadProblem::Unreadable(_) => {
                    unreadable(problem.sentence(&path.display().to_string()))
                }
            }
        })?;
    read_single_file_pack_bytes(&bytes, contract)
}

/// Reads a `ThemePackSource` JSON value into virtual files.
pub(crate) fn read_source_value(
    source: &Value,
    contract: &ThemeContract,
) -> Result<Vec<RawFile>, ThemePackRefusal> {
    let obj = source
        .as_object()
        .ok_or_else(|| unreadable("The pack source is not an object."))?;
    let kind = obj
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| unreadable("The pack source has no kind."))?;
    match kind {
        "folder" => {
            let path_str = obj
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| unreadable("The folder source has no path."))?;
            read_source_folder(Path::new(path_str), contract)
        }
        "file" => {
            let path_str = obj
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| unreadable("The file source has no path."))?;
            read_single_file_pack(Path::new(path_str), contract)
        }
        "inline" => {
            let pack = obj
                .get("pack")
                .ok_or_else(|| unreadable("The inline source has no pack."))?;
            unpack_pack_file_value(pack, contract)
        }
        "github" => Err(unreadable(
            "GitHub theme sources must be fetched asynchronously before reading.",
        )),
        _ => Err(unreadable("The pack source kind is not known.")),
    }
}

/// Reads a [`PreparedThemeSource`] synchronously inside `spawn_blocking` into virtual [`RawFile`]s.
pub(crate) fn read_prepared_source(
    prepared: &PreparedThemeSource,
    contract: &ThemeContract,
) -> Result<Vec<RawFile>, ThemePackRefusal> {
    match prepared {
        PreparedThemeSource::Local(source_val) => read_source_value(source_val, contract),
        PreparedThemeSource::ClonedRepo {
            repo_dir, subpath, ..
        } => read_cloned_theme_repo(repo_dir, subpath.as_deref(), contract),
        PreparedThemeSource::SinglePackBytes(bytes) => read_single_file_pack_bytes(bytes, contract),
    }
}

/// The exact files that an install writes into `{FLOW_DATA_DIR}/themes/<id>/` (without
/// `install.json`), sorted by path, with pictures stripped of metadata and trailing bytes.
pub(crate) struct CanonicalPack {
    pub(crate) checked: CheckedThemePack,
    pub(crate) files: Vec<(String, Vec<u8>)>,
    pub(crate) content_hash: Blake3Hash,
    pub(crate) notice: ThemePackNotice,
}

/// Controls how `needs_newer_core` compatibility is handled during pack checking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompatibilityMode {
    /// Refuse packs requiring a newer core version (install, bundled install, CLI check).
    Strict,
    /// Check and return notice/metadata for preview even when the pack needs a newer core.
    AllowNewerCorePreview,
}

/// Controls whether raw CSS source text is included in a [`ThemeRawCssNotice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RawCssTextMode {
    /// Omit full raw CSS source from the notice (list views, CLI check).
    OmitText,
    /// Include full raw CSS source in the notice (consent preview, single-pack detail).
    IncludeText,
}

/// Explicit options replacing paired booleans on [`check_and_prepare_with_options`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CheckOptions {
    pub(super) compatibility: CompatibilityMode,
    pub(super) raw_css_text: RawCssTextMode,
}

pub(super) fn files_notice_hash(files: &[(String, Vec<u8>)]) -> Blake3Hash {
    let mut parts: Vec<&[u8]> = Vec::with_capacity(files.len() * 2);
    for (path, bytes) in files {
        parts.push(path.as_bytes());
        parts.push(bytes.as_slice());
    }
    pack_notice_hash(b"prometheon.theme-pack-notice.v1", &parts)
}

pub(super) fn files_content_hash(files: &[(String, Vec<u8>)]) -> Blake3Hash {
    let mut parts: Vec<&[u8]> = Vec::with_capacity(files.len() * 2);
    for (path, bytes) in files {
        parts.push(path.as_bytes());
        parts.push(bytes.as_slice());
    }
    pack_notice_hash(b"prometheon.theme-pack-content.v1", &parts)
}

pub(super) fn raw_css_notice(
    manifest: &ThemePackManifest,
    css: &str,
    mode: RawCssTextMode,
) -> ThemeRawCssNotice {
    flow_engine::theme_raw_css::raw_css_notice(
        &manifest.id,
        &manifest.version,
        css,
        mode == RawCssTextMode::IncludeText,
    )
}

/// Compatibility shim preserving the crate-internal signature used by `cli.rs` and
/// `bundled_themes.rs`; internal `themes_routes` callers use [`check_and_prepare_with_options`].
pub(crate) fn check_and_prepare(
    core: &CoreThemes,
    raw_files: &[RawFile],
    allow_newer_core_preview: bool,
    include_raw_css_text: bool,
) -> Result<CanonicalPack, ThemePackRefusal> {
    let options = CheckOptions {
        compatibility: if allow_newer_core_preview {
            CompatibilityMode::AllowNewerCorePreview
        } else {
            CompatibilityMode::Strict
        },
        raw_css_text: if include_raw_css_text {
            RawCssTextMode::IncludeText
        } else {
            RawCssTextMode::OmitText
        },
    };
    check_and_prepare_with_options(core, raw_files, options)
}

pub(super) fn check_and_prepare_with_options(
    core: &CoreThemes,
    raw_files: &[RawFile],
    options: CheckOptions,
) -> Result<CanonicalPack, ThemePackRefusal> {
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
        installed: false,
    };
    let mut checked = match check_theme_pack(&entries, &cx) {
        Ok(checked) => checked,
        Err(ThemePackRefusal::NeedsNewerCore { core: c, min })
            if options.compatibility == CompatibilityMode::AllowNewerCorePreview =>
        {
            let preview_cx = ThemeCheckContext {
                core_version: &min,
                ..cx
            };
            match check_theme_pack(&entries, &preview_cx) {
                Ok(mut checked) => {
                    checked.compatibility = ExtensionCompatibility::NeedsNewerCore { core: c, min };
                    checked
                }
                Err(ThemePackRefusal::InvalidManifest { .. }) => {
                    return Err(ThemePackRefusal::NeedsNewerCore { core: c, min });
                }
                Err(other) => return Err(other),
            }
        }
        Err(other) => return Err(other),
    };
    // Belt-and-suspenders bidi/format check on all consent notice strings.
    for (field, text) in [
        ("name", checked.manifest.name.as_str()),
        ("author", checked.manifest.author.as_str()),
        ("version", checked.manifest.version.as_str()),
    ] {
        if contains_bidi_or_format(text) {
            return Err(ThemePackRefusal::InvalidManifest {
                field: field.to_owned(),
                reason: "It holds a hidden or bidirectional format character.".to_owned(),
            });
        }
    }

    let raw_by_path: BTreeMap<&str, &[u8]> = raw_files
        .iter()
        .map(|f| (f.path.as_str(), f.bytes.as_slice()))
        .collect();
    let mut canonical: Vec<(String, Vec<u8>)> = Vec::new();
    let manifest_json = serde_json::to_vec_pretty(&checked.manifest)
        .map_err(|_| unreadable("The manifest cannot be written as JSON."))?;
    canonical.push((THEME_MANIFEST_FILE.to_owned(), manifest_json));

    let reserialize_json = |name: &str| -> Result<(String, Vec<u8>), ThemePackRefusal> {
        let bytes = raw_by_path
            .get(name)
            .ok_or_else(|| unreadable(format!("{name} is missing.")))?;
        let val =
            parse_pack_json(bytes).map_err(|p| unreadable(format!("{name} {}", p.sentence())))?;
        let pretty = serde_json::to_vec_pretty(&val)
            .map_err(|_| unreadable(format!("{name} cannot be written as JSON.")))?;
        Ok((name.to_owned(), pretty))
    };
    canonical.push(reserialize_json(&checked.manifest.theme)?);
    if let Some(icons) = &checked.manifest.icons {
        canonical.push(reserialize_json(icons)?);
    }
    if let Some(vectors) = &checked.manifest.vectors {
        canonical.push(reserialize_json(vectors)?);
    }
    if let (Some(name), Some(css)) = (&checked.manifest.raw_css, &checked.raw_css) {
        canonical.push((name.clone(), css.as_bytes().to_vec()));
    }
    for asset in &mut checked.assets {
        let orig =
            raw_by_path
                .get(asset.file.as_str())
                .ok_or_else(|| ThemePackRefusal::BadAsset {
                    asset: asset.id.clone(),
                    cause: ThemeBadAssetCause::Missing,
                })?;
        let bytes = if asset.kind == ThemeAssetKind::Image {
            let stripped = strip_picture(asset.media_type, orig).ok_or_else(|| {
                ThemePackRefusal::BadAsset {
                    asset: asset.id.clone(),
                    cause: ThemeBadAssetCause::WrongFormat,
                }
            })?;
            asset.bytes = cap_usize(stripped.len());
            if let Some(rep) = checked.report.assets.iter_mut().find(|a| a.id == asset.id) {
                rep.bytes = asset.bytes;
            }
            stripped
        } else {
            orig.to_vec()
        };
        canonical.push((asset.file.clone(), bytes));
    }
    canonical.sort_by(|a, b| a.0.cmp(&b.0));

    let content_hash = files_content_hash(&canonical);
    let notice_hash = files_notice_hash(&canonical);
    let raw_css = checked
        .raw_css
        .as_deref()
        .map(|css| raw_css_notice(&checked.manifest, css, options.raw_css_text));
    let notice = ThemePackNotice {
        id: checked.manifest.id.clone(),
        name: checked.manifest.name.clone(),
        version: checked.manifest.version.clone(),
        author: checked.manifest.author.clone(),
        reviewed_by_prometheon: false,
        touches: checked.touches.clone(),
        modes: checked.manifest.modes.clone(),
        ignored: checked.report.unknown,
        raw_css,
        notice_hash,
    };
    Ok(CanonicalPack {
        checked,
        files: canonical,
        content_hash,
        notice,
    })
}

pub(crate) fn compile_checked(
    core: &CoreThemes,
    checked: &CheckedThemePack,
    files: &[(String, Vec<u8>)],
    scope: CompileScope,
) -> Result<CompiledTheme, ThemePackRefusal> {
    let entries: Vec<ThemePackEntry<'_>> = files
        .iter()
        .map(|(path, bytes)| ThemePackEntry {
            path,
            bytes,
            link: false,
        })
        .collect();
    compile_theme(&CompileInput {
        contract: &core.contract,
        base: &core.base_theme,
        pack: checked,
        files: &entries,
        scope,
    })
    .map_err(ThemePackRefusal::from)
}

#[cfg(test)]
mod tests {
    use super::is_skipped_repo_root_entry;

    #[test]
    fn skipped_repo_root_entries_match_exact_root_metadata_only() {
        for dir in [".git", "LICENSES", "tools"] {
            assert!(is_skipped_repo_root_entry(dir, true), "dir {dir}");
        }
        for dir in ["assets", "docs", "README.md", "LICENSE", "test.sh"] {
            assert!(
                !is_skipped_repo_root_entry(dir, true),
                "non-skipped dir {dir}"
            );
        }
        for file in [
            ".git",
            ".gitignore",
            "README.md",
            "AGENTS.md",
            "DESIGN.md",
            "LICENSE",
            "LICENSE.md",
            "LICENSE-MIT",
            "LICENSE-APACHE",
            "test.sh",
        ] {
            assert!(is_skipped_repo_root_entry(file, false), "file {file}");
        }
        for file in [
            "LICENSES",
            "tools",
            "prometheon-theme.json",
            "theme.json",
            "notes.txt",
            ".env",
            ".DS_Store",
        ] {
            assert!(
                !is_skipped_repo_root_entry(file, false),
                "non-skipped file {file}"
            );
        }
    }
}

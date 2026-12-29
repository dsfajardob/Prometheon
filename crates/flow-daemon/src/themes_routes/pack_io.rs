//! Source reading, canonical install preparation, hashing, refusal wording and compilation helpers
//! for `/api/themes` (PACK-01).

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use flow_contracts::{
    Blake3Hash, ExtensionCompatibility, THEME_DEFAULT_THEME_FILE, THEME_MANIFEST_FILE,
    THEME_PACK_BODY_MAX_BYTES, ThemeAssetKind, ThemeBadAssetCause, ThemePackId, ThemePackManifest,
    ThemePackNotice, ThemePackRefusal, ThemePackTheme, ThemeRawCssCause, ThemeRawCssNotice,
    ThemeSizeUnit,
};
use flow_engine::{
    collect_secret_pattern_hits,
    extension_pack::{pack_notice_hash, parse_pack_json},
    theme_compile::{CompileInput, CompileScope, CompiledTheme, compile_theme},
    theme_contract::ThemeContract,
    theme_pack::{CheckedThemePack, ThemeCheckContext, ThemePackEntry, check_theme_pack},
};
use serde_json::Value;
use tokio::io::AsyncReadExt;

use crate::{
    bundled_themes::THEME_PACK_FILE_SUFFIX,
    definitions::{load_base_theme, load_bundled_default_theme_id, load_theme_contract},
    error::Spec002ApiError,
    library_fetch::shallow_clone_git,
    pack_store::{self, EntryKind, ReadProblem},
    storage_compat::create_private_dirs,
};

use super::CORE_VERSION;
use super::media_strip::{decode_base64_bounded, strip_picture};

/// Maximum files walked inside one pack folder before refusing as oversized/unreadable.
pub(super) const MAX_FOLDER_ENTRIES: usize = 512;
/// Maximum input length for a GitHub theme URL or shorthand.
const MAX_GITHUB_INPUT_BYTES: usize = 2_048;
/// Maximum redirect URL length followed when fetching a direct GitHub pack file.
const MAX_GITHUB_REDIRECT_URL_BYTES: usize = 4_096;
/// Maximum redirect hops followed when downloading a direct GitHub pack file.
const MAX_GITHUB_REDIRECTS: usize = 5;
/// Maximum bytes read from `curl`'s dumped response header file.
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
/// Maximum bytes read from `curl`'s stderr for diagnostics.
const MAX_CURL_STDERR_BYTES: usize = 4 * 1024;
/// Wall-clock timeout for a single HTTPS download hop via `curl`.
const GITHUB_FETCH_TIMEOUT: Duration = Duration::from_secs(35);
/// Strict host allowlist for direct GitHub theme pack downloads and their redirects.
const ALLOWED_GITHUB_REDIRECT_HOSTS: [&str; 4] = [
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

pub(super) type Answer<T> = Result<T, Response>;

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

pub(super) fn cap_usize(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

pub(super) fn cap_u64(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn clip(text: &str) -> String {
    text.chars().take(64).collect()
}

pub(super) fn unreadable(detail: impl Into<String>) -> ThemePackRefusal {
    ThemePackRefusal::Unreadable {
        detail: detail.into(),
    }
}

/// The HTTP status and a safe one-line summary for a refusal. Never quotes a secret or raw file.
pub(crate) fn worded(refusal: &ThemePackRefusal) -> (StatusCode, String) {
    use ThemePackRefusal as R;
    let sentence = match refusal {
        R::Unreadable { detail } => detail.clone(),
        R::UnsafeId { id } => format!("'{id}' is not a valid theme pack id."),
        R::BuiltinTheme { id } => format!("'{id}' is reserved for the built-in look."),
        R::UnsupportedSchemaVersion { schema_version } => {
            format!("This core does not read theme pack format {schema_version}.")
        }
        R::InvalidManifest { field, reason } => format!("The manifest's {field}: {reason}"),
        R::NeedsNewerCore { core, min } => format!("It needs Prometheon {min}; this is {core}."),
        R::TooLarge {
            path,
            size,
            max,
            unit,
        } => {
            let what = if path.is_empty() {
                "The theme pack"
            } else {
                path.as_str()
            };
            let u = match unit {
                ThemeSizeUnit::Bytes => "bytes",
                ThemeSizeUnit::Entries => "entries",
                ThemeSizeUnit::Pixels => "pixels",
                ThemeSizeUnit::Seconds => "seconds",
            };
            format!("{what} is {size} {u}, over the limit of {max}.")
        }
        R::InvalidValue { path, reason } => format!("{path}: {reason}"),
        R::OutOfBounds {
            path,
            min,
            max,
            items,
        } => {
            if *items {
                format!("{path} must hold between {min} and {max} items.")
            } else {
                format!("{path} must be between {min} and {max}.")
            }
        }
        R::BadAsset { asset, cause } => {
            let why = match cause {
                ThemeBadAssetCause::WrongFormat => "is not in an allowed format",
                ThemeBadAssetCause::Animated => "is animated; pictures must be still",
                ThemeBadAssetCause::Link => "is a link",
                ThemeBadAssetCause::OutsidePack => "points outside the pack",
                ThemeBadAssetCause::Unlisted => "is not listed in the manifest",
                ThemeBadAssetCause::Missing => "is missing from the pack",
            };
            format!("Asset '{asset}' {why}.")
        }
        R::LowContrast { pair } => format!(
            "{} on {} has contrast {}:1, under {}:1.",
            pair.color, pair.surface, pair.ratio, pair.floor
        ),
        R::TouchesMismatch { .. } => {
            "The manifest's touches list does not match what the theme changes.".to_owned()
        }
        R::SecretFound { location, .. } => format!("{location} looks like a credential."),
        R::RawCssInvalid { line, cause } => {
            let why = match cause {
                ThemeRawCssCause::TakesAddress => "uses a construct that takes an address",
                ThemeRawCssCause::Malformed => "is not well-formed CSS",
            };
            format!("raw.css line {line} {why}.")
        }
        R::RawCssOff => "Raw theme CSS is off in Settings.".to_owned(),
        R::NothingToUse => "Nothing in the pack is something this core can apply.".to_owned(),
        R::NoticeNotConfirmed => "The notice was not confirmed, or the pack changed.".to_owned(),
        R::AlreadyInstalled { id } => format!("'{id}' is already installed: send replace."),
        R::NotInstalled { id } => format!("No theme pack '{id}' is installed."),
        R::TooManyPacks { max } => format!("{max} theme packs are installed, the most allowed."),
    };
    let status = if matches!(refusal, R::NotInstalled { .. }) {
        StatusCode::NOT_FOUND
    } else if matches!(
        refusal,
        R::NoticeNotConfirmed | R::AlreadyInstalled { .. } | R::TooManyPacks { .. }
    ) {
        StatusCode::CONFLICT
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (status, sentence)
}

pub(super) fn envelope(status: StatusCode, detail: String, refusal: ThemePackRefusal) -> Response {
    let mut err = Spec002ApiError::new(status, detail, Vec::new());
    err.0.theme_refusal = Some(Box::new(refusal));
    err.into_response()
}

pub(super) fn refused(refusal: ThemePackRefusal) -> Response {
    let (status, detail) = worded(&refusal);
    envelope(status, detail, refusal)
}

pub(super) fn internal(err: impl std::fmt::Display) -> Response {
    Spec002ApiError::internal(err.to_string()).into_response()
}

fn secret_in(location: &str, text: &str) -> Result<(), ThemePackRefusal> {
    match collect_secret_pattern_hits(text).into_iter().next() {
        Some(pattern_id) => Err(ThemePackRefusal::SecretFound {
            location: location.to_owned(),
            pattern_id,
        }),
        None => Ok(()),
    }
}

/// Belt-and-suspenders guard on every user-visible text field carried in the consent notice.
fn contains_bidi_or_format(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            u32::from(c),
            0xAD | 0x600..=0x605
                | 0x61C
                | 0x6DD
                | 0x70F
                | 0x890..=0x891
                | 0x8E2
                | 0x180E
                | 0x200B..=0x200F
                | 0x2028..=0x202E
                | 0x2060..=0x2064
                | 0x2066..=0x206F
                | 0xFEFF
                | 0xFFF9..=0xFFFB
                | 0x110BD
                | 0x110CD
                | 0x13430..=0x1343F
                | 0x1BCA0..=0x1BCA3
                | 0x1D173..=0x1D17A
                | 0xE0001
                | 0xE0020..=0xE007F
        )
    })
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

// ----- GitHub theme source parsing, bounded HTTPS fetching & smart repo staging -----

/// A strictly validated GitHub theme pack source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ParsedGitHubThemeSource {
    /// A GitHub repository cloned shallowly with hooks disabled.
    Repo {
        /// Normalized HTTPS clone URL (`https://github.com/<owner>/<repo>.git`).
        clone_url: String,
        /// Optional branch, tag, or commit ref.
        git_ref: Option<String>,
        /// Optional safe relative subfolder inside the repository.
        subpath: Option<String>,
    },
    /// A direct HTTPS single-file `.prometheon-theme-pack.json` or `.json` pack hosted on GitHub.
    DirectPackFile {
        /// Normalized HTTPS URL on `raw.githubusercontent.com` or `github.com`.
        url: String,
    },
}

/// RAII guard for a unique temporary directory under `state.plugin_clone_dir`.
pub(crate) struct TempCloneDir {
    path: PathBuf,
}

impl TempCloneDir {
    fn create_in(base: &Path) -> Result<Self, ThemePackRefusal> {
        create_private_dirs(base)
            .map_err(|_| unreadable("Could not prepare temporary clone directory."))?;
        let path = base.join(format!("prometheon-theme-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)
            .map_err(|_| unreadable("Could not create temporary clone directory."))?;
        Ok(Self { path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempCloneDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Result of the async source preparation phase run before `spawn_blocking` in `preview` and
/// `install`. Keeps any cloned temporary directory alive until the blocking check completes.
pub(crate) enum PreparedThemeSource {
    Local(Value),
    ClonedRepo {
        _guard: TempCloneDir,
        repo_dir: PathBuf,
        subpath: Option<String>,
    },
    SinglePackBytes(Vec<u8>),
}

fn has_forbidden_url_char(text: &str) -> bool {
    text.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(
                c,
                '`' | '$'
                    | ';'
                    | '|'
                    | '&'
                    | '<'
                    | '>'
                    | '\''
                    | '"'
                    | '\\'
                    | '('
                    | ')'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '*'
                    | '?'
                    | '#'
                    | '!'
                    | '~'
                    | '^'
                    | '@'
            )
    })
}

fn is_valid_github_ident(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 100
        && segment != "."
        && !segment.contains("..")
        && !segment.starts_with('-')
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_valid_github_path_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 128
        && !matches!(segment, "." | ".." | ".git")
        && !segment.contains("..")
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_valid_github_file_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 180
        && !matches!(segment, "." | ".." | ".git")
        && !segment.contains("..")
        && !segment.starts_with('.')
        && !segment.starts_with('-')
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
}

fn has_json_pack_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.ends_with(THEME_PACK_FILE_SUFFIX) && name.len() > THEME_PACK_FILE_SUFFIX.len())
        || (lower.ends_with(".json") && name.len() > ".json".len())
}

fn validate_github_ref(raw: &str) -> Result<String, ThemePackRefusal> {
    if raw.is_empty()
        || raw.len() > 255
        || raw.starts_with('-')
        || raw.starts_with('.')
        || raw.starts_with('/')
        || raw.ends_with('.')
        || raw.ends_with('/')
        || raw.ends_with(".lock")
        || raw.contains("..")
        || raw.contains("//")
        || raw.contains("@{")
        || has_forbidden_url_char(raw)
        || raw.contains(':')
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
    {
        return Err(unreadable("The GitHub ref is not valid."));
    }
    Ok(raw.to_owned())
}

fn parse_https_github_url(
    rest: &str,
    explicit_ref: Option<String>,
) -> Result<ParsedGitHubThemeSource, ThemePackRefusal> {
    let Some((authority, raw_path)) = rest.split_once('/') else {
        return Err(unreadable("The GitHub URL is missing a repository path."));
    };
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains(':')
        || authority.ends_with('.')
    {
        return Err(unreadable(
            "Only HTTPS GitHub URLs without credentials or custom ports are allowed.",
        ));
    }
    let host = authority.to_ascii_lowercase();
    if host.parse::<IpAddr>().is_ok() {
        return Err(unreadable("IP addresses are not allowed as theme sources."));
    }
    if raw_path.is_empty() || raw_path.contains(':') {
        return Err(unreadable("The GitHub URL path is not valid."));
    }

    match host.as_str() {
        "github.com" | "www.github.com" => {
            let trimmed_path = raw_path.trim_end_matches('/');
            let had_trailing_slash = trimmed_path.len() != raw_path.len();
            let segments: Vec<&str> = trimmed_path.split('/').collect();
            if segments.len() < 2 || segments.contains(&"") {
                return Err(unreadable(
                    "The GitHub URL must name both owner and repository.",
                ));
            }
            let owner = segments[0];
            let raw_repo = segments[1];
            if !is_valid_github_ident(owner) {
                return Err(unreadable("The GitHub owner name is not valid."));
            }
            match segments.get(2..) {
                None | Some([]) => {
                    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
                    if !is_valid_github_ident(repo) {
                        return Err(unreadable("The GitHub repository name is not valid."));
                    }
                    Ok(ParsedGitHubThemeSource::Repo {
                        clone_url: format!("https://github.com/{owner}/{repo}.git"),
                        git_ref: explicit_ref,
                        subpath: None,
                    })
                }
                Some(["tree", ref_seg, tail @ ..]) => {
                    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
                    if !is_valid_github_ident(repo) {
                        return Err(unreadable("The GitHub repository name is not valid."));
                    }
                    let url_ref = validate_github_ref(ref_seg)?;
                    let subpath = if tail.is_empty() {
                        None
                    } else {
                        if !tail.iter().all(|s| is_valid_github_path_segment(s)) {
                            return Err(unreadable("The GitHub repository subpath is not safe."));
                        }
                        Some(tail.join("/"))
                    };
                    Ok(ParsedGitHubThemeSource::Repo {
                        clone_url: format!("https://github.com/{owner}/{repo}.git"),
                        git_ref: explicit_ref.or(Some(url_ref)),
                        subpath,
                    })
                }
                Some(["releases", "download", tag, file]) if !had_trailing_slash => {
                    if raw_repo.ends_with(".git") || !is_valid_github_ident(raw_repo) {
                        return Err(unreadable("The GitHub repository name is not valid."));
                    }
                    if explicit_ref.is_some() {
                        return Err(unreadable(
                            "A direct GitHub release pack URL cannot also specify git_ref.",
                        ));
                    }
                    let tag = validate_github_ref(tag)?;
                    if tag.contains('/')
                        || !is_valid_github_file_segment(file)
                        || !has_json_pack_extension(file)
                    {
                        return Err(unreadable(
                            "Direct GitHub release URLs must point to a .prometheon-theme-pack.json or .json file.",
                        ));
                    }
                    Ok(ParsedGitHubThemeSource::DirectPackFile {
                        url: format!(
                            "https://github.com/{owner}/{raw_repo}/releases/download/{tag}/{file}"
                        ),
                    })
                }
                Some(["raw", ref_seg, file_parts @ ..])
                    if !had_trailing_slash && !file_parts.is_empty() =>
                {
                    if raw_repo.ends_with(".git") || !is_valid_github_ident(raw_repo) {
                        return Err(unreadable("The GitHub repository name is not valid."));
                    }
                    if explicit_ref.is_some() {
                        return Err(unreadable(
                            "A direct GitHub raw pack URL cannot also specify git_ref.",
                        ));
                    }
                    let ref_seg = validate_github_ref(ref_seg)?;
                    let Some((last, dirs)) = file_parts.split_last() else {
                        return Err(unreadable(
                            "The GitHub raw pack URL is missing a file name.",
                        ));
                    };
                    if !dirs.iter().all(|s| is_valid_github_file_segment(s))
                        || !is_valid_github_file_segment(last)
                        || !has_json_pack_extension(last)
                    {
                        return Err(unreadable(
                            "Direct GitHub raw URLs must point to a .prometheon-theme-pack.json or .json file.",
                        ));
                    }
                    Ok(ParsedGitHubThemeSource::DirectPackFile {
                        url: format!(
                            "https://github.com/{owner}/{raw_repo}/raw/{ref_seg}/{}",
                            file_parts.join("/")
                        ),
                    })
                }
                Some(_) => Err(unreadable(
                    "Unsupported GitHub URL path. Use a repository URL, /tree/<ref>[/<subpath>], /raw/..., or /releases/download/....",
                )),
            }
        }
        "raw.githubusercontent.com" => {
            if raw_path.ends_with('/') {
                return Err(unreadable(
                    "Direct GitHub raw URLs must point to a .prometheon-theme-pack.json or .json file.",
                ));
            }
            if explicit_ref.is_some() {
                return Err(unreadable(
                    "A direct GitHub raw pack URL cannot also specify git_ref.",
                ));
            }
            let segments: Vec<&str> = raw_path.split('/').collect();
            if segments.len() < 4 || segments.contains(&"") {
                return Err(unreadable(
                    "The raw.githubusercontent.com URL must include owner, repo, ref, and file.",
                ));
            }
            let (owner, repo) = (segments[0], segments[1]);
            if !is_valid_github_ident(owner) || !is_valid_github_ident(repo) {
                return Err(unreadable(
                    "The GitHub owner or repository name is not valid.",
                ));
            }
            let rest_parts = &segments[2..];
            let Some((last, middle)) = rest_parts.split_last() else {
                return Err(unreadable(
                    "The raw.githubusercontent.com URL is missing a file.",
                ));
            };
            if !middle.iter().all(|s| is_valid_github_file_segment(s))
                || !is_valid_github_file_segment(last)
                || !has_json_pack_extension(last)
            {
                return Err(unreadable(
                    "Direct GitHub raw URLs must point to a .prometheon-theme-pack.json or .json file.",
                ));
            }
            Ok(ParsedGitHubThemeSource::DirectPackFile {
                url: format!("https://raw.githubusercontent.com/{}", segments.join("/")),
            })
        }
        _ => Err(unreadable(
            "Only GitHub hosts (github.com and raw.githubusercontent.com) are allowed.",
        )),
    }
}

/// Strictly parses and normalizes a user-supplied GitHub theme source into either a GitHub
/// repository clone specification or a direct HTTPS pack file URL.
pub(crate) fn parse_github_theme_source(
    raw_url: &str,
    explicit_git_ref: Option<&str>,
) -> Result<ParsedGitHubThemeSource, ThemePackRefusal> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_GITHUB_INPUT_BYTES {
        return Err(unreadable("Enter a GitHub repository URL or owner/repo."));
    }
    secret_in("source.url", trimmed)?;
    let explicit_ref = match explicit_git_ref {
        Some(r) => {
            secret_in("source.git_ref", r)?;
            Some(validate_github_ref(r)?)
        }
        None => None,
    };
    if trimmed.starts_with('-') || has_forbidden_url_char(trimmed) {
        return Err(unreadable(
            "The GitHub theme URL contains disallowed characters.",
        ));
    }

    if let Some(rest) = trimmed.strip_prefix("https://") {
        return parse_https_github_url(rest, explicit_ref);
    }
    if trimmed.contains("://") || trimmed.contains(':') {
        return Err(unreadable(
            "Only HTTPS GitHub URLs or owner/repo shorthand are allowed.",
        ));
    }

    // Handle scheme-less `github.com/<owner>/<repo>[/tree/<ref>[/<subpath>]]` (and `www.github.com/...`).
    if let Some((first, _)) = trimmed.split_once('/')
        && (first.eq_ignore_ascii_case("github.com")
            || first.eq_ignore_ascii_case("www.github.com"))
    {
        return parse_https_github_url(trimmed, explicit_ref);
    }
    if trimmed.eq_ignore_ascii_case("github.com") || trimmed.eq_ignore_ascii_case("www.github.com")
    {
        return Err(unreadable("The GitHub URL is missing a repository path."));
    }

    // Strict `<owner>/<repo>` shorthand (optional single trailing `/` or `.git`).
    let normalized = trimmed.strip_suffix('/').unwrap_or(trimmed);
    let mut parts = normalized.split('/');
    let (Some(owner), Some(raw_repo), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(unreadable(
            "Enter a GitHub URL (https://github.com/owner/repo) or owner/repo shorthand.",
        ));
    };
    if owner.eq_ignore_ascii_case("raw.githubusercontent.com") {
        return Err(unreadable(
            "Use a full https://raw.githubusercontent.com/... URL for direct pack files.",
        ));
    }
    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
    if !is_valid_github_ident(owner) || !is_valid_github_ident(repo) {
        return Err(unreadable("The GitHub owner/repo shorthand is not valid."));
    }
    Ok(ParsedGitHubThemeSource::Repo {
        clone_url: format!("https://github.com/{owner}/{repo}.git"),
        git_ref: explicit_ref,
        subpath: None,
    })
}

/// Returns `true` when `ip` is loopback, private, link-local, metadata, CGNAT, multicast,
/// unspecified, documentation, reserved, or an IPv4-mapped/NAT64 form of one.
pub(crate) fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && (b & 0b1100_0000) == 64)
                || (a == 198 && (b & 0b1111_1110) == 18)
                || (a & 0xF0) == 240
        }
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_forbidden_ip(IpAddr::V4(mapped));
            }
            // NAT64 well-known prefix 64:ff9b::/96 carries an embedded IPv4 address in segments 6..8.
            if segs[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0] {
                let embedded = std::net::Ipv4Addr::new(
                    (segs[6] >> 8) as u8,
                    (segs[6] & 0xFF) as u8,
                    (segs[7] >> 8) as u8,
                    (segs[7] & 0xFF) as u8,
                );
                return is_forbidden_ip(IpAddr::V4(embedded));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || (segs[0] == 0x2001 && segs[1] == 0x0db8)
                || segs[0..6] == [0, 0, 0, 0, 0, 0]
        }
    }
}

/// Validates a redirect `Location` URL against our strict HTTPS + GitHub host allowlist.
/// Returns `(validated_url, lowercase_host)`.
pub(crate) fn validate_github_redirect_url(
    location: &str,
) -> Result<(String, String), ThemePackRefusal> {
    let trimmed = location.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_GITHUB_REDIRECT_URL_BYTES
        || trimmed.starts_with('-')
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '#')
    {
        return Err(unreadable("Refused an invalid redirect from GitHub."));
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err(unreadable("Refused a non-HTTPS redirect from GitHub."));
    };
    let auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(unreadable("Refused a redirect with embedded credentials."));
    }
    let (raw_host, port_ok) = match authority.split_once(':') {
        None => (authority, true),
        Some((h, port)) => (h, port == "443"),
    };
    if !port_ok || raw_host.is_empty() || raw_host.ends_with('.') {
        return Err(unreadable(
            "Refused a redirect to a disallowed port or host.",
        ));
    }
    let host = raw_host.to_ascii_lowercase();
    if host.parse::<IpAddr>().is_ok() || !ALLOWED_GITHUB_REDIRECT_HOSTS.contains(&host.as_str()) {
        return Err(unreadable("Refused a redirect to a non-GitHub host."));
    }
    Ok((trimmed.to_owned(), host))
}

/// Parses dumped HTTP response headers (taking the final response block, after any proxy
/// `200 Connection established` preamble) into `(status_code, optional_location)`.
pub(crate) fn parse_http_response_headers(raw: &str) -> Option<(u16, Option<String>)> {
    let mut status: Option<u16> = None;
    let mut location: Option<String> = None;
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("HTTP/") {
            let code = rest
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u16>().ok())?;
            status = Some(code);
            location = None;
            continue;
        }
        if status.is_some()
            && let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("location")
        {
            location = Some(val.trim().to_owned());
        }
    }
    status.map(|code| (code, location))
}

fn has_proxy_env() -> bool {
    ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .into_iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
}

fn format_curl_resolve(host: &str, ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{host}:443:{v4}"),
        IpAddr::V6(v6) => format!("{host}:443:[{v6}]"),
    }
}

/// Downloads a direct GitHub single-file theme pack over HTTPS via `curl` with strict
/// hop-by-hop redirect validation, DNS private-IP rejection, and a hard byte cap of
/// [`THEME_PACK_BODY_MAX_BYTES`].
async fn fetch_github_pack_file(
    initial_url: &str,
    clone_dir: &Path,
) -> Result<Vec<u8>, ThemePackRefusal> {
    let base = clone_dir.to_path_buf();
    let temp = tokio::task::spawn_blocking(move || TempCloneDir::create_in(&base))
        .await
        .map_err(|_| unreadable("Could not prepare temporary download directory."))??;
    let headers_path = temp.path().join("headers.txt");

    let (mut current_url, mut current_host) = validate_github_redirect_url(initial_url)?;
    let max_size_str = THEME_PACK_BODY_MAX_BYTES.to_string();

    for hop in 0..=MAX_GITHUB_REDIRECTS {
        let pinned_resolve = if has_proxy_env() {
            None
        } else {
            let addrs: Vec<std::net::SocketAddr> = tokio::time::timeout(
                Duration::from_secs(10),
                tokio::net::lookup_host((current_host.as_str(), 443)),
            )
            .await
            .map_err(|_| unreadable("Timed out resolving GitHub host."))?
            .map_err(|_| unreadable("Could not resolve GitHub host."))?
            .collect();
            if addrs.is_empty() {
                return Err(unreadable("Could not resolve GitHub host."));
            }
            if addrs.iter().any(|addr| is_forbidden_ip(addr.ip())) {
                return Err(unreadable(
                    "Refused connection to a private or non-public IP address.",
                ));
            }
            Some(format_curl_resolve(&current_host, addrs[0].ip()))
        };

        let _ = tokio::fs::remove_file(&headers_path).await;
        let mut cmd = tokio::process::Command::new("curl");
        cmd.args([
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "0",
            "--connect-timeout",
            "15",
            "--max-time",
            "30",
            "--max-filesize",
            &max_size_str,
            "--user-agent",
            "Prometheon-Theme-Installer",
            "--dump-header",
        ])
        .arg(&headers_path);
        if let Some(resolve_arg) = &pinned_resolve {
            cmd.args(["--resolve", resolve_arg]);
        }
        cmd.arg("--")
            .arg(&current_url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|_| unreadable("Could not start curl to download the theme pack."))?;
        let Some(stdout) = child.stdout.take() else {
            return Err(unreadable("Could not read theme pack download stream."));
        };
        let Some(stderr) = child.stderr.take() else {
            return Err(unreadable(
                "Could not read theme pack download diagnostics.",
            ));
        };

        let cap_plus_one = u64::try_from(THEME_PACK_BODY_MAX_BYTES)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let read_stdout = async {
            let mut buf = Vec::new();
            stdout.take(cap_plus_one).read_to_end(&mut buf).await?;
            Ok::<_, std::io::Error>(buf)
        };
        let read_stderr = async {
            let mut buf = Vec::new();
            stderr
                .take(u64::try_from(MAX_CURL_STDERR_BYTES).unwrap_or(4096))
                .read_to_end(&mut buf)
                .await?;
            Ok::<_, std::io::Error>(buf)
        };

        let (body, _err_bytes) = tokio::time::timeout(GITHUB_FETCH_TIMEOUT, async {
            tokio::try_join!(read_stdout, read_stderr)
        })
        .await
        .map_err(|_| unreadable("Timed out downloading the theme pack from GitHub."))?
        .map_err(|_| unreadable("Failed reading the theme pack response from GitHub."))?;

        if body.len() > THEME_PACK_BODY_MAX_BYTES {
            let _ = child.kill().await;
            return Err(ThemePackRefusal::TooLarge {
                path: String::new(),
                size: cap_usize(body.len()),
                max: cap_usize(THEME_PACK_BODY_MAX_BYTES),
                unit: ThemeSizeUnit::Bytes,
            });
        }

        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .map_err(|_| unreadable("Timed out waiting for GitHub download to finish."))?
            .map_err(|_| unreadable("Failed waiting for GitHub download."))?;

        if !status.success() {
            if status.code() == Some(63) {
                return Err(ThemePackRefusal::TooLarge {
                    path: String::new(),
                    size: cap_usize(THEME_PACK_BODY_MAX_BYTES.saturating_add(1)),
                    max: cap_usize(THEME_PACK_BODY_MAX_BYTES),
                    unit: ThemeSizeUnit::Bytes,
                });
            }
            return Err(unreadable(
                "Could not download the theme pack from GitHub (check the URL and network access).",
            ));
        }

        let header_meta = tokio::fs::metadata(&headers_path)
            .await
            .map_err(|_| unreadable("GitHub returned no HTTP response headers."))?;
        if header_meta.len() > u64::try_from(MAX_HTTP_HEADER_BYTES).unwrap_or(65_536) {
            return Err(unreadable(
                "GitHub returned oversized HTTP response headers.",
            ));
        }
        let header_bytes = tokio::fs::read(&headers_path)
            .await
            .map_err(|_| unreadable("GitHub returned no HTTP response headers."))?;
        let header_text = String::from_utf8_lossy(&header_bytes);
        let Some((http_status, location)) = parse_http_response_headers(&header_text) else {
            return Err(unreadable("Could not read GitHub's HTTP response status."));
        };

        match http_status {
            200 => return Ok(body),
            301 | 302 | 303 | 307 | 308 => {
                if hop >= MAX_GITHUB_REDIRECTS {
                    return Err(unreadable("GitHub returned too many redirects."));
                }
                let Some(loc) = location else {
                    return Err(unreadable("GitHub returned a redirect without a Location."));
                };
                let (next_url, next_host) = validate_github_redirect_url(&loc)?;
                current_url = next_url;
                current_host = next_host;
            }
            code => {
                return Err(unreadable(format!(
                    "GitHub returned HTTP {code} for the theme pack."
                )));
            }
        }
    }

    Err(unreadable("GitHub returned too many redirects."))
}

fn is_plain_root_file(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && name != ".."
        && pack_store::is_safe_tree_rel_path(name)
}

fn is_outside_pack_path(path: &str) -> bool {
    path.starts_with(['/', '\\'])
        || path.as_bytes().get(1) == Some(&b':')
        || path.split(['/', '\\']).any(|part| part == "..")
}

/// Smart repo staging for a cloned GitHub theme repository folder (or `<subpath>` inside it):
/// reads `prometheon-theme.json` first and stages ONLY manifest-declared pack files
/// (`prometheon-theme.json`, `manifest.theme`, optional `manifest.icons`, `manifest.vectors`,
/// `manifest.raw_css`, and every `manifest.assets[].file`), strictly validating that every file is
/// a regular file (never a symlink) contained within `repo_root` while ignoring repo metadata
/// (`.git/`, `README.md`, `LICENSE`, `LICENSES/`, `test.sh`, `tools/`, `.gitignore`, `AGENTS.md`).
///
/// If `prometheon-theme.json` is absent and the target root holds a single
/// `*.prometheon-theme-pack.json` regular file, unpacks it via [`read_single_file_pack_bytes`].
pub(crate) fn read_cloned_theme_repo(
    repo_root: &Path,
    subpath: Option<&str>,
    contract: &ThemeContract,
) -> Result<Vec<RawFile>, ThemePackRefusal> {
    let repo_folder = pack_store::open_source_folder(repo_root)
        .map_err(|p| unreadable(p.sentence("The cloned repository")))?;
    let canonical_repo_root = std::fs::canonicalize(repo_root)
        .map_err(|_| unreadable("Could not resolve cloned repository root."))?;

    let (pack_folder, canonical_pack_root) = match subpath {
        None => (repo_folder, canonical_repo_root.clone()),
        Some(sub) => {
            let folder = repo_folder
                .open_rel_dir(sub)
                .map_err(|problem| match problem {
                    ReadProblem::Link => unreadable("The repository subpath is a link."),
                    ReadProblem::NotAbsolute
                    | ReadProblem::TooLarge { .. }
                    | ReadProblem::Unreadable(_) => {
                        unreadable("The repository subpath could not be opened.")
                    }
                })?;
            let canonical_sub = std::fs::canonicalize(canonical_repo_root.join(sub))
                .map_err(|_| unreadable("The repository subpath could not be resolved."))?;
            if !canonical_sub.starts_with(&canonical_repo_root) || !canonical_sub.is_dir() {
                return Err(unreadable(
                    "The repository subpath points outside the cloned repository.",
                ));
            }
            (folder, canonical_sub)
        }
    };

    let pack_cap = usize::try_from(contract.assets.limits.pack_bytes).unwrap_or(16 * 1024 * 1024);
    let manifest_bytes = match pack_folder.read_rel_if_present(THEME_MANIFEST_FILE, pack_cap) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            // No `prometheon-theme.json`: allow a single `*.prometheon-theme-pack.json` at root.
            let entries = pack_folder
                .list_direct_entries()
                .map_err(|_| unreadable("Could not inspect files in the cloned repository."))?;
            let mut single_packs = Vec::new();
            for (name, kind) in entries {
                if !name.ends_with(THEME_PACK_FILE_SUFFIX) {
                    continue;
                }
                match kind {
                    EntryKind::File => single_packs.push(name),
                    EntryKind::Link => {
                        return Err(unreadable(
                            "The theme pack file in the repository is a link.",
                        ));
                    }
                    EntryKind::Dir | EntryKind::Other => {
                        return Err(unreadable(
                            "The theme pack entry in the repository is not a regular file.",
                        ));
                    }
                }
            }
            return match single_packs.as_slice() {
                [only] => {
                    let bytes =
                        pack_folder
                            .read(only, THEME_PACK_BODY_MAX_BYTES)
                            .map_err(|problem| match problem {
                                ReadProblem::TooLarge { bytes } => ThemePackRefusal::TooLarge {
                                    path: String::new(),
                                    size: cap_u64(bytes),
                                    max: cap_usize(THEME_PACK_BODY_MAX_BYTES),
                                    unit: ThemeSizeUnit::Bytes,
                                },
                                ReadProblem::Link => {
                                    unreadable("The theme pack file in the repository is a link.")
                                }
                                ReadProblem::NotAbsolute | ReadProblem::Unreadable(_) => {
                                    unreadable(
                                        "Could not read the theme pack file in the repository.",
                                    )
                                }
                            })?;
                    read_single_file_pack_bytes(&bytes, contract)
                }
                [] => Err(unreadable(format!(
                    "The repository has no {THEME_MANIFEST_FILE} or {THEME_PACK_FILE_SUFFIX} file."
                ))),
                _ => Err(unreadable(format!(
                    "The repository contains multiple {THEME_PACK_FILE_SUFFIX} files; link directly to one pack or subfolder."
                ))),
            };
        }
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
            return Err(unreadable(format!("Could not read {THEME_MANIFEST_FILE}.")));
        }
    };

    let manifest_val = parse_pack_json(&manifest_bytes)
        .map_err(|p| unreadable(format!("{THEME_MANIFEST_FILE} {}", p.sentence())))?;
    let mut total_bytes = manifest_bytes.len();
    let mut files = vec![RawFile {
        path: THEME_MANIFEST_FILE.to_owned(),
        bytes: manifest_bytes,
        link: false,
    }];
    let Some(manifest_obj) = manifest_val.as_object() else {
        return Ok(files);
    };

    let mut staged_paths = BTreeSet::from([THEME_MANIFEST_FILE.to_owned()]);

    // Stage manifest-declared root JSON/CSS files.
    for field in ["theme", "icons", "vectors", "raw_css"] {
        let Some(name) = manifest_obj.get(field).and_then(Value::as_str) else {
            continue;
        };
        if !is_plain_root_file(name) {
            return Err(ThemePackRefusal::InvalidManifest {
                field: field.to_owned(),
                reason: "It is not a safe file name at the top of the pack, with its extension."
                    .to_owned(),
            });
        }
        if !staged_paths.insert(name.to_owned()) {
            continue;
        }
        let remaining = pack_cap.saturating_sub(total_bytes);
        match pack_folder.read_rel_if_present(name, remaining) {
            Ok(Some(bytes)) => {
                let canon = std::fs::canonicalize(canonical_pack_root.join(name))
                    .map_err(|_| unreadable(format!("Could not resolve '{name}'.")))?;
                if !canon.starts_with(&canonical_repo_root) {
                    return Err(unreadable(format!(
                        "'{name}' points outside the cloned repository."
                    )));
                }
                total_bytes = total_bytes.saturating_add(bytes.len());
                files.push(RawFile {
                    path: name.to_owned(),
                    bytes,
                    link: false,
                });
            }
            Ok(None) => {}
            Err(ReadProblem::Link) => {
                return Err(unreadable(format!("{name} is a link.")));
            }
            Err(ReadProblem::TooLarge { bytes }) => {
                return Err(ThemePackRefusal::TooLarge {
                    path: name.to_owned(),
                    size: cap_u64(bytes.saturating_add(u64::try_from(total_bytes).unwrap_or(0))),
                    max: cap_u64(contract.assets.limits.pack_bytes),
                    unit: ThemeSizeUnit::Bytes,
                });
            }
            Err(ReadProblem::NotAbsolute | ReadProblem::Unreadable(_)) => {
                return Err(unreadable(format!("Could not read '{name}'.")));
            }
        }
    }

    // Stage manifest-declared asset files.
    if let Some(assets_arr) = manifest_obj.get("assets").and_then(Value::as_array) {
        if assets_arr.len() > MAX_FOLDER_ENTRIES {
            return Err(ThemePackRefusal::TooLarge {
                path: format!("{THEME_MANIFEST_FILE}#/assets"),
                size: cap_usize(assets_arr.len()),
                max: cap_u64(contract.assets.limits.max_assets),
                unit: ThemeSizeUnit::Entries,
            });
        }
        for item in assets_arr {
            let Some(file_path) = item.get("file").and_then(Value::as_str) else {
                continue;
            };
            let asset_label = item.get("id").and_then(Value::as_str).unwrap_or(file_path);
            if is_outside_pack_path(file_path) {
                return Err(ThemePackRefusal::BadAsset {
                    asset: clip(asset_label),
                    cause: ThemeBadAssetCause::OutsidePack,
                });
            }
            if !pack_store::is_safe_tree_rel_path(file_path) {
                // Let `check_theme_pack` report its exact manifest error without touching disk.
                continue;
            }
            if !staged_paths.insert(file_path.to_owned()) {
                continue;
            }
            let remaining = pack_cap.saturating_sub(total_bytes);
            match pack_folder.read_rel_if_present(file_path, remaining) {
                Ok(Some(bytes)) => {
                    let canon = std::fs::canonicalize(canonical_pack_root.join(file_path))
                        .map_err(|_| {
                            unreadable(format!("Could not resolve asset '{}'.", clip(asset_label)))
                        })?;
                    if !canon.starts_with(&canonical_repo_root) {
                        return Err(ThemePackRefusal::BadAsset {
                            asset: clip(asset_label),
                            cause: ThemeBadAssetCause::OutsidePack,
                        });
                    }
                    total_bytes = total_bytes.saturating_add(bytes.len());
                    files.push(RawFile {
                        path: file_path.to_owned(),
                        bytes,
                        link: false,
                    });
                }
                Ok(None) => {}
                Err(ReadProblem::Link) => {
                    return Err(ThemePackRefusal::BadAsset {
                        asset: clip(asset_label),
                        cause: ThemeBadAssetCause::Link,
                    });
                }
                Err(ReadProblem::TooLarge { bytes }) => {
                    return Err(ThemePackRefusal::TooLarge {
                        path: String::new(),
                        size: cap_u64(
                            bytes.saturating_add(u64::try_from(total_bytes).unwrap_or(0)),
                        ),
                        max: cap_u64(contract.assets.limits.pack_bytes),
                        unit: ThemeSizeUnit::Bytes,
                    });
                }
                Err(ReadProblem::NotAbsolute | ReadProblem::Unreadable(_)) => {
                    return Err(unreadable(format!(
                        "Could not read asset '{}'.",
                        clip(asset_label)
                    )));
                }
            }
        }
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Runs any async GitHub clone/download BEFORE `spawn_blocking`, returning a
/// [`PreparedThemeSource`] ready for synchronous validation and compilation.
pub(crate) async fn prepare_source_async(
    source_val: Value,
    clone_dir: &Path,
) -> Result<PreparedThemeSource, ThemePackRefusal> {
    let is_github = source_val
        .as_object()
        .and_then(|obj| obj.get("kind"))
        .and_then(Value::as_str)
        == Some("github");
    if !is_github {
        return Ok(PreparedThemeSource::Local(source_val));
    }

    let obj = source_val
        .as_object()
        .ok_or_else(|| unreadable("The pack source is not an object."))?;
    let raw_url = obj
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| unreadable("The GitHub source has no url."))?;
    let git_ref = match obj.get("git_ref") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err(unreadable("The GitHub source's git_ref is not text.")),
    };

    match parse_github_theme_source(raw_url, git_ref)? {
        ParsedGitHubThemeSource::Repo {
            clone_url,
            git_ref,
            subpath,
        } => {
            let base = clone_dir.to_path_buf();
            let guard = tokio::task::spawn_blocking(move || TempCloneDir::create_in(&base))
                .await
                .map_err(|_| unreadable("Could not prepare temporary clone directory."))??;
            let repo_dir = guard.path().join("repo");
            shallow_clone_git(&clone_url, git_ref.as_deref(), &repo_dir)
                .await
                .map_err(|err| {
                    let msg = err.to_string();
                    if msg.contains("timed out") {
                        unreadable("Git timed out while cloning the GitHub theme repository.")
                    } else {
                        unreadable(
                            "Could not clone the GitHub theme repository (check the repository URL, ref, and network access).",
                        )
                    }
                })?;
            Ok(PreparedThemeSource::ClonedRepo {
                _guard: guard,
                repo_dir,
                subpath,
            })
        }
        ParsedGitHubThemeSource::DirectPackFile { url } => {
            let bytes = fetch_github_pack_file(&url, clone_dir).await?;
            Ok(PreparedThemeSource::SinglePackBytes(bytes))
        }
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
    include_css: bool,
) -> ThemeRawCssNotice {
    flow_engine::theme_raw_css::raw_css_notice(&manifest.id, &manifest.version, css, include_css)
}

pub(crate) fn check_and_prepare(
    core: &CoreThemes,
    raw_files: &[RawFile],
    allow_newer_core_preview: bool,
    include_raw_css_text: bool,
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
        Err(ThemePackRefusal::NeedsNewerCore { core: c, min }) if allow_newer_core_preview => {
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
        .map(|css| raw_css_notice(&checked.manifest, css, include_raw_css_text));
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
    use std::{fs, net::IpAddr};

    use flow_contracts::{ThemeBadAssetCause, ThemePackRefusal};
    use flow_engine::{media_review::encode_base64, theme_compile::CompileScope};
    use serde_json::json;
    use tempfile::TempDir;

    use super::{
        CoreThemes, ParsedGitHubThemeSource, check_and_prepare, compile_checked, is_forbidden_ip,
        is_skipped_repo_root_entry, parse_github_theme_source, parse_http_response_headers,
        read_cloned_theme_repo, validate_github_redirect_url,
    };

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn minimal_png_1x1() -> Vec<u8> {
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
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        out.extend_from_slice(&chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]));
        out.extend_from_slice(&chunk(b"IDAT", &[]));
        out.extend_from_slice(&chunk(b"IEND", &[]));
        out
    }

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

    #[test]
    fn parse_github_theme_source_normalizes_valid_repos_and_direct_packs() {
        let cases: &[(&str, Option<&str>, ParsedGitHubThemeSource)] = &[
            (
                "https://github.com/prometheon-ai/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "https://github.com/prometheon-ai/kiln.git/",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "github.com/prometheon-ai/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "https://www.github.com/prometheon-ai/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "www.github.com/prometheon-ai/kiln/tree/main/themes/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: Some("main".to_owned()),
                    subpath: Some("themes/kiln".to_owned()),
                },
            ),
            (
                "GitHub.com/prometheon-ai/kiln/tree/main/themes/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: Some("main".to_owned()),
                    subpath: Some("themes/kiln".to_owned()),
                },
            ),
            (
                "prometheon-ai/kiln",
                None,
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/kiln.git".to_owned(),
                    git_ref: None,
                    subpath: None,
                },
            ),
            (
                "owner.name/theme_1-pack",
                Some("release/v1.0"),
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/owner.name/theme_1-pack.git".to_owned(),
                    git_ref: Some("release/v1.0".to_owned()),
                    subpath: None,
                },
            ),
            (
                "https://github.com/prometheon-ai/themes/tree/v1.2.3/packs/kiln/",
                Some("v2.0.0"),
                ParsedGitHubThemeSource::Repo {
                    clone_url: "https://github.com/prometheon-ai/themes.git".to_owned(),
                    git_ref: Some("v2.0.0".to_owned()),
                    subpath: Some("packs/kiln".to_owned()),
                },
            ),
            (
                "https://raw.githubusercontent.com/prometheon-ai/kiln/main/kiln.prometheon-theme-pack.json",
                None,
                ParsedGitHubThemeSource::DirectPackFile {
                    url: "https://raw.githubusercontent.com/prometheon-ai/kiln/main/kiln.prometheon-theme-pack.json".to_owned(),
                },
            ),
            (
                "https://raw.githubusercontent.com/prometheon-ai/kiln/refs/heads/main/dist/kiln.json",
                None,
                ParsedGitHubThemeSource::DirectPackFile {
                    url: "https://raw.githubusercontent.com/prometheon-ai/kiln/refs/heads/main/dist/kiln.json".to_owned(),
                },
            ),
            (
                "https://github.com/prometheon-ai/kiln/releases/download/v1.0.0/kiln.prometheon-theme-pack.json",
                None,
                ParsedGitHubThemeSource::DirectPackFile {
                    url: "https://github.com/prometheon-ai/kiln/releases/download/v1.0.0/kiln.prometheon-theme-pack.json".to_owned(),
                },
            ),
            (
                "https://github.com/prometheon-ai/kiln/raw/main/kiln.prometheon-theme-pack.json",
                None,
                ParsedGitHubThemeSource::DirectPackFile {
                    url: "https://github.com/prometheon-ai/kiln/raw/main/kiln.prometheon-theme-pack.json".to_owned(),
                },
            ),
        ];

        for (raw, git_ref, expected) in cases {
            let got = parse_github_theme_source(raw, *git_ref);
            assert_eq!(got.as_ref(), Ok(expected), "input={raw:?} ref={git_ref:?}");
        }
    }

    #[test]
    fn parse_github_theme_source_rejects_ssrf_schemes_credentials_traversal_and_flags() {
        let bad_cases: &[(&str, Option<&str>)] = &[
            ("", None),
            ("   ", None),
            // Non-HTTPS schemes
            ("http://github.com/owner/repo", None),
            (
                "http://raw.githubusercontent.com/owner/repo/main/a.json",
                None,
            ),
            ("file:///etc/passwd", None),
            ("file:///tmp/theme-repo", None),
            ("ssh://git@github.com/owner/repo.git", None),
            ("git://github.com/owner/repo.git", None),
            ("git@github.com:owner/repo.git", None),
            ("ftp://github.com/owner/repo", None),
            // Embedded credentials
            ("https://user:pass@github.com/owner/repo", None),
            ("https://token@github.com/owner/repo", None),
            (
                "https://user:pass@raw.githubusercontent.com/o/r/main/a.json",
                None,
            ),
            // Non-GitHub hosts / SSRF
            ("https://gitlab.com/owner/repo", None),
            ("https://evil.example/owner/repo", None),
            ("https://github.com.evil.example/owner/repo", None),
            (
                "https://raw.githubusercontent.com.evil.example/o/r/m/a.json",
                None,
            ),
            ("https://127.0.0.1/owner/repo", None),
            ("https://169.254.169.254/latest/meta-data", None),
            ("https://[::1]/owner/repo", None),
            ("https://localhost/owner/repo", None),
            ("https://github.com:8443/owner/repo", None),
            ("https://github.com./owner/repo", None),
            // Leading `-` & shell metacharacters / whitespace
            ("-u=evil/repo", None),
            ("--upload-pack=evil/repo", None),
            ("owner/-repo", None),
            ("owner/repo;id", None),
            ("owner/repo|cat", None),
            ("owner/repo$(whoami)", None),
            ("owner/repo`id`", None),
            ("https://github.com/owner/repo && id", None),
            ("owner/repo\ninjected", None),
            ("owner/repo", Some("-main")),
            ("owner/repo", Some("--upload-pack=sh")),
            ("owner/repo", Some("main;id")),
            ("owner/repo", Some("main@{0}")),
            ("owner/repo", Some("main..other")),
            ("owner/repo", Some("")),
            // Traversal & invalid paths
            ("../repo", None),
            ("owner/..", None),
            ("a..b/repo", None),
            ("owner/a..b", None),
            ("https://github.com/owner/repo/tree/main/../escape", None),
            (
                "https://github.com/owner/repo/tree/main/sub/../../escape",
                None,
            ),
            ("https://github.com/owner/repo/tree/main/.git", None),
            (
                "https://raw.githubusercontent.com/o/r/main/../secret.json",
                None,
            ),
            ("https://github.com/o/r/raw/main/../secret.json", None),
            (
                "https://github.com/o/r/releases/download/v1/../secret.json",
                None,
            ),
            // Unsupported paths, non-JSON files, malformed shorthand
            ("https://github.com/owner", None),
            ("github.com/owner", None),
            ("www.github.com/owner", None),
            ("raw.githubusercontent.com/foo", None),
            ("https://github.com/owner/repo/tree", None),
            ("https://github.com/owner/repo/blob/main/theme.json", None),
            (
                "https://raw.githubusercontent.com/owner/repo/main/README.md",
                None,
            ),
            (
                "https://github.com/owner/repo/releases/download/v1/pack.zip",
                None,
            ),
            ("https://github.com/owner/repo/raw/main/raw.css", None),
            ("https://github.com/owner/repo?tab=readme", None),
            ("https://github.com/owner/repo#readme", None),
            ("just-a-word", None),
            ("a/b/c", None),
            ("/etc/passwd", None),
            ("./relative/pack", None),
            (
                "https://raw.githubusercontent.com/owner/repo/main/kiln.json",
                Some("main"),
            ),
        ];

        for (raw, git_ref) in bad_cases {
            let res = parse_github_theme_source(raw, *git_ref);
            assert!(
                res.is_err(),
                "expected rejection for input={raw:?} ref={git_ref:?}, got {res:?}"
            );
        }
    }

    #[test]
    fn redirect_validation_ip_filter_and_header_parser_are_strict() {
        for ok in [
            "https://objects.githubusercontent.com/github-production-release-asset/1?X-Amz-Signature=abc",
            "https://release-assets.githubusercontent.com/asset/kiln.json?se=123",
            "https://raw.githubusercontent.com/owner/repo/main/kiln.prometheon-theme-pack.json",
            "https://github.com/owner/repo/releases/download/v1/kiln.json",
        ] {
            assert!(validate_github_redirect_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://objects.githubusercontent.com/a",
            "https://evil.example/a.json",
            "https://objects.githubusercontent.com.evil.example/a",
            "https://user:pass@objects.githubusercontent.com/a",
            "https://127.0.0.1/a.json",
            "https://169.254.169.254/latest/meta-data",
            "https://[::1]/a.json",
            "https://objects.githubusercontent.com:8443/a",
            "/relative/redirect.json",
            "//evil.example/a.json",
            "file:///etc/passwd",
        ] {
            assert!(validate_github_redirect_url(bad).is_err(), "{bad}");
        }

        for forbidden in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "::",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::127.0.0.1",
        ] {
            let ip: IpAddr = match forbidden.parse() {
                Ok(ip) => ip,
                Err(_) => continue,
            };
            assert!(is_forbidden_ip(ip), "expected forbidden IP {forbidden}");
        }
        for public in ["140.82.121.4", "185.199.108.133", "2606:50c0:8000::154"] {
            let ip: IpAddr = match public.parse() {
                Ok(ip) => ip,
                Err(_) => continue,
            };
            assert!(!is_forbidden_ip(ip), "expected public IP {public}");
        }

        let proxy_and_redirect = concat!(
            "HTTP/1.1 200 Connection established\r\n\r\n",
            "HTTP/2 302 \r\n",
            "Location: https://objects.githubusercontent.com/asset?sig=1\r\n\r\n"
        );
        assert_eq!(
            parse_http_response_headers(proxy_and_redirect),
            Some((
                302,
                Some("https://objects.githubusercontent.com/asset?sig=1".to_owned())
            ))
        );
        assert_eq!(
            parse_http_response_headers("HTTP/2 200\r\ncontent-type: application/json\r\n\r\n"),
            Some((200, None))
        );
    }

    #[test]
    fn cloned_repo_staging_reads_only_manifest_files_and_rejects_symlink_escapes() -> TestResult {
        let tmp = TempDir::new()?;
        let core = CoreThemes::load_inner(None)?;
        let repo = tmp.path().join("kiln-repo");
        fs::create_dir_all(repo.join("assets"))?;
        fs::create_dir_all(repo.join(".git/objects"))?;
        fs::create_dir_all(repo.join("LICENSES"))?;
        fs::create_dir_all(repo.join("tools"))?;
        fs::create_dir_all(repo.join(".github/workflows"))?;

        // Realistic repository metadata that must be ignored during GitHub repo staging.
        fs::write(repo.join(".git/HEAD"), b"ref: refs/heads/main\n")?;
        fs::write(repo.join(".git/objects/packfile"), vec![b'0'; 2048])?;
        fs::write(repo.join(".gitignore"), b"*.prometheon-theme-pack.json\n")?;
        fs::write(repo.join("README.md"), b"# Kiln Theme\n")?;
        fs::write(repo.join("LICENSE"), b"MIT\n")?;
        fs::write(repo.join("LICENSES/OFL.txt"), b"OFL\n")?;
        fs::write(repo.join("test.sh"), b"#!/bin/sh\nexit 0\n")?;
        fs::write(repo.join("tools/build.mjs"), b"// build script\n")?;
        fs::write(repo.join("AGENTS.md"), b"# Repo instructions\n")?;
        fs::write(repo.join(".github/workflows/ci.yml"), b"name: ci\n")?;
        fs::write(repo.join("extra-unlisted.txt"), b"ignored repo note\n")?;

        let manifest = json!({
            "schema_version": 1,
            "id": "kiln_gh",
            "name": "Kiln GitHub",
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
        let theme = json!({
            "tokens": { "shared": { "radius": { "md": 6 } } }
        });
        let png = minimal_png_1x1();
        fs::write(
            repo.join("prometheon-theme.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        fs::write(repo.join("theme.json"), serde_json::to_vec_pretty(&theme)?)?;
        fs::write(repo.join("assets/app-icon.png"), &png)?;

        // 1. Smart staging reads ONLY the 3 manifest-declared files and passes full check + compile.
        let staged = read_cloned_theme_repo(&repo, None, &core.contract)
            .map_err(|r| format!("unexpected refusal: {r:?}"))?;
        let staged_paths: Vec<&str> = staged.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            staged_paths,
            vec!["assets/app-icon.png", "prometheon-theme.json", "theme.json"]
        );
        let prepared = check_and_prepare(&core, &staged, false, true)
            .map_err(|r| format!("check_and_prepare failed: {r:?}"))?;
        let compiled = compile_checked(
            &core,
            &prepared.checked,
            &prepared.files,
            CompileScope::Preview,
        )
        .map_err(|r| format!("compile_checked failed: {r:?}"))?;
        assert_eq!(compiled.pack.id.as_str(), "kiln_gh");
        assert!(compiled.pack.app_icon_path.is_some());

        // 2. Subpath inside a monorepo stages cleanly too.
        let mono = tmp.path().join("monorepo");
        let sub = mono.join("themes/kiln_sub");
        fs::create_dir_all(sub.join("assets"))?;
        fs::write(mono.join("README.md"), b"# Monorepo\n")?;
        fs::write(
            sub.join("prometheon-theme.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        fs::write(sub.join("theme.json"), serde_json::to_vec_pretty(&theme)?)?;
        fs::write(sub.join("assets/app-icon.png"), &png)?;
        let staged_sub = read_cloned_theme_repo(&mono, Some("themes/kiln_sub"), &core.contract)
            .map_err(|r| format!("subpath failed: {r:?}"))?;
        assert_eq!(staged_sub.len(), 3);

        // 3. Single `*.prometheon-theme-pack.json` at repo root without `prometheon-theme.json`.
        let single_repo = tmp.path().join("single-pack-repo");
        fs::create_dir_all(single_repo.join(".git"))?;
        fs::write(single_repo.join("README.md"), b"# Release repo\n")?;
        let pack_file = json!({
            "manifest": manifest,
            "theme": theme,
            "assets": { "dock_icon": encode_base64(&png) }
        });
        fs::write(
            single_repo.join("kiln_gh.prometheon-theme-pack.json"),
            serde_json::to_vec_pretty(&pack_file)?,
        )?;
        let staged_single = read_cloned_theme_repo(&single_repo, None, &core.contract)
            .map_err(|r| format!("single-file fallback failed: {r:?}"))?;
        let prepared_single = check_and_prepare(&core, &staged_single, false, true)
            .map_err(|r| format!("single-file check failed: {r:?}"))?;
        assert_eq!(prepared_single.checked.manifest.id.as_str(), "kiln_gh");

        // Multiple single-file packs at root without manifest -> refused.
        fs::write(
            single_repo.join("other.prometheon-theme-pack.json"),
            serde_json::to_vec_pretty(&pack_file)?,
        )?;
        assert!(matches!(
            read_cloned_theme_repo(&single_repo, None, &core.contract),
            Err(ThemePackRefusal::Unreadable { .. })
        ));

        // 4. `..` traversal in manifest asset path -> refused as BadAsset(OutsidePack).
        let traversal_repo = tmp.path().join("traversal-repo");
        fs::create_dir_all(&traversal_repo)?;
        let mut bad_manifest = manifest;
        bad_manifest["assets"] =
            json!([{ "id": "escape", "kind": "image", "file": "../outside.png" }]);
        fs::write(
            traversal_repo.join("prometheon-theme.json"),
            serde_json::to_vec_pretty(&bad_manifest)?,
        )?;
        fs::write(
            traversal_repo.join("theme.json"),
            serde_json::to_vec_pretty(&theme)?,
        )?;
        assert_eq!(
            read_cloned_theme_repo(&traversal_repo, None, &core.contract).err(),
            Some(ThemePackRefusal::BadAsset {
                asset: "escape".to_owned(),
                cause: ThemeBadAssetCause::OutsidePack,
            })
        );

        // 5. Symlink escapes (asset file, asset parent dir, theme.json, manifest, subpath, pack file).
        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside-secret");
            fs::create_dir_all(&outside)?;
            let outside_png = outside.join("secret.png");
            fs::write(&outside_png, &png)?;
            let outside_theme = outside.join("theme.json");
            fs::write(&outside_theme, serde_json::to_vec_pretty(&theme)?)?;

            // 5a. Asset file is a symlink escaping the repo.
            fs::remove_file(repo.join("assets/app-icon.png"))?;
            std::os::unix::fs::symlink(&outside_png, repo.join("assets/app-icon.png"))?;
            assert_eq!(
                read_cloned_theme_repo(&repo, None, &core.contract).err(),
                Some(ThemePackRefusal::BadAsset {
                    asset: "dock_icon".to_owned(),
                    cause: ThemeBadAssetCause::Link,
                })
            );

            // 5b. `assets/` directory itself is a symlink escaping the repo.
            fs::remove_dir_all(repo.join("assets"))?;
            std::os::unix::fs::symlink(&outside, repo.join("assets"))?;
            assert_eq!(
                read_cloned_theme_repo(&repo, None, &core.contract).err(),
                Some(ThemePackRefusal::BadAsset {
                    asset: "dock_icon".to_owned(),
                    cause: ThemeBadAssetCause::Link,
                })
            );

            // 5c. `theme.json` is a symlink escaping the repo.
            fs::remove_file(repo.join("assets"))?;
            fs::create_dir_all(repo.join("assets"))?;
            fs::write(repo.join("assets/app-icon.png"), &png)?;
            fs::remove_file(repo.join("theme.json"))?;
            std::os::unix::fs::symlink(&outside_theme, repo.join("theme.json"))?;
            assert!(matches!(
                read_cloned_theme_repo(&repo, None, &core.contract),
                Err(ThemePackRefusal::Unreadable { .. })
            ));

            // 5d. Subpath directory is a symlink escaping the repo.
            let linked_sub = mono.join("themes/escape");
            std::os::unix::fs::symlink(&outside, &linked_sub)?;
            assert!(matches!(
                read_cloned_theme_repo(&mono, Some("themes/escape"), &core.contract),
                Err(ThemePackRefusal::Unreadable { .. })
            ));

            // 5e. Single-file pack at root is a symlink escaping the repo.
            let link_pack_repo = tmp.path().join("link-pack-repo");
            fs::create_dir_all(&link_pack_repo)?;
            let outside_pack = outside.join("pack.prometheon-theme-pack.json");
            fs::write(&outside_pack, serde_json::to_vec_pretty(&pack_file)?)?;
            std::os::unix::fs::symlink(
                &outside_pack,
                link_pack_repo.join("kiln_gh.prometheon-theme-pack.json"),
            )?;
            assert!(matches!(
                read_cloned_theme_repo(&link_pack_repo, None, &core.contract),
                Err(ThemePackRefusal::Unreadable { .. })
            ));
        }

        Ok(())
    }
}

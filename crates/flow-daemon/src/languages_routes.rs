#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `/api/languages` (D-092, `docs/LANGUAGES.md` §4) and `flow-daemon language check`.
//!
//! A pack is read from the source the user picked (a folder, a single file, or that file sent
//! inline) and checked by the pure functions of `flow_engine::language_pack` against this core's
//! English (`definitions::english_catalog`). An install writes exactly
//! `language_pack_install_files` of what was checked into `{FLOW_DATA_DIR}/languages/<tag>/`
//! through the kind-free [`PackStore`], never the source's own bytes. Every read checks the
//! installed files again, so a core update or a hand edit shows at once; a GET writes nothing.
//! Every refusal is the one error envelope with `language_refusal`.

use std::path::Path;

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    BUILTIN_LANGUAGE_NAME, BUILTIN_LANGUAGE_TAG, Blake3Hash, BuiltinLanguage,
    ExtensionCompatibility, ExtensionCoreRange, InstallLanguagePackRequest, InstalledLanguagePack,
    LANGUAGE_CATALOG_MAX_BYTES, LANGUAGE_DEFAULT_CATALOG_FILE, LANGUAGE_MANIFEST_FILE,
    LANGUAGE_PACK_FILE_MAX_BYTES, LANGUAGE_PACK_SCHEMA_VERSION, LANGUAGE_PACKS_DIR,
    LANGUAGE_PACKS_MAX_INSTALLED, LanguageCatalog, LanguageCatalogResponse, LanguagePackFile,
    LanguagePackManifest, LanguagePackNotice, LanguagePackPreview, LanguagePackRefusal,
    LanguagePackReport, LanguagePackSource, LanguageTag, LanguagesListResponse,
    PACK_MANIFEST_MAX_BYTES, PackInstallRecord, now_utc_ms,
};
use flow_engine::{
    LanguagePackInstallFiles, check_language_catalog, check_language_pack_file_size,
    check_language_pack_sizes, effective_language_catalog, extension_compatibility,
    is_safe_language_tag, language_catalog_hash, language_pack_install_files, language_pack_notice,
    validate_language_manifest,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    definitions::english_catalog,
    error::Spec002ApiError,
    pack_store::{self, Folder, PackStore, ReadProblem},
    routes::AppState,
};

/// This core's version, the one a pack's `core` range is read against.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Room in a preview or install body for what is around the pack: its kind, the hash, `replace`.
const BODY_SLACK_BYTES: usize = 16 * 1024;
/// The most bytes of an installed file read back: written indented from a checked pack, so it
/// may be somewhat larger than the source it came from.
const INSTALLED_FILE_MAX_BYTES: usize = LANGUAGE_PACK_FILE_MAX_BYTES;

type Answer<T> = Result<T, Response>;

/// The six routes of `docs/LANGUAGES.md` §4.
pub fn languages_router() -> Router<AppState> {
    Router::new()
        .route("/languages", get(list).post(install))
        .route("/languages/preview", post(preview))
        .route("/languages/{tag}", get(read_one).delete(remove))
        .route("/languages/{tag}/catalog", get(serve_catalog))
}

fn cap(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The status and the sentence of a refusal. A sentence never repeats a credential: the checks
/// name where one sits, never what it is.
fn worded(refusal: &LanguagePackRefusal) -> (StatusCode, String) {
    use LanguagePackRefusal as R;
    let sentence = match refusal {
        R::Unreadable { detail } => detail.clone(),
        R::UnsafeTag { tag } => format!("'{tag}' is not language[-Script][-REGION]."),
        R::BuiltinLanguage => "English is built in: no pack replaces it.".to_owned(),
        R::UnsupportedSchemaVersion { schema_version } => {
            format!("This core does not read pack format {schema_version}.")
        }
        R::InvalidManifest { field, reason } => format!("The manifest's {field}: {reason}"),
        R::NeedsNewerCore { core, min } => format!("It needs Prometheon {min}; this is {core}."),
        R::ManifestTooLarge { bytes, max } => format!("The manifest is {bytes} bytes, over {max}."),
        R::CatalogTooLarge { bytes, max } => format!("The catalog is {bytes} bytes, over {max}."),
        R::PackFileTooLarge { bytes, max } => format!("The pack is {bytes} bytes, over {max}."),
        R::TooManyKeys { keys, max } => format!("The catalog has {keys} keys, over {max}."),
        R::InvalidKey { key } => format!("'{key}' is not 1 to 120 of A-Z a-z 0-9 . _ -."),
        R::MessageTooLong { key, max } => format!("{key} is over {max} characters."),
        R::ControlCharacter { key } => format!("{key} holds a control character."),
        R::NothingToUse => "No message of the pack is one this core uses.".to_owned(),
        R::SecretFound { location, .. } => format!("{location} looks like a credential."),
        R::NoticeNotConfirmed => "The notice was not confirmed, or the pack changed.".to_owned(),
        R::AlreadyInstalled { language } => format!("{language} is installed: send replace."),
        R::NotInstalled { language } => format!("No pack for {language} is installed."),
        R::TooManyPacks { max } => format!("{max} packs are installed, the most there may be."),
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

fn envelope(status: StatusCode, detail: String, refusal: LanguagePackRefusal) -> Response {
    let mut err = Spec002ApiError::new(status, detail, Vec::new());
    err.0.language_refusal = Some(Box::new(refusal));
    err.into_response()
}

fn refused(refusal: LanguagePackRefusal) -> Response {
    let (status, detail) = worded(&refusal);
    envelope(status, detail, refusal)
}

fn internal(err: impl std::fmt::Display) -> Response {
    Spec002ApiError::internal(err.to_string()).into_response()
}

fn unreadable(detail: String) -> LanguagePackRefusal {
    LanguagePackRefusal::Unreadable { detail }
}

/// Parses JSON. The reason names where it broke, never what the file holds.
fn parse<T: DeserializeOwned>(bytes: &[u8], what: &str) -> Result<T, LanguagePackRefusal> {
    serde_json::from_slice(bytes).map_err(|e| {
        unreadable(format!(
            "The {what} is not JSON of the right shape (line {}, column {}).",
            e.line(),
            e.column()
        ))
    })
}

fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// A file of a source (`what`), read under its cap; one over it earns `too_large(bytes, max)`.
fn sized(
    read: Result<Vec<u8>, ReadProblem>,
    what: &Path,
    max: usize,
    too_large: fn(u32, u32) -> LanguagePackRefusal,
) -> Result<Vec<u8>, LanguagePackRefusal> {
    read.map_err(|problem| match problem {
        ReadProblem::TooLarge { bytes } => {
            too_large(u32::try_from(bytes).unwrap_or(u32::MAX), cap(max))
        }
        ReadProblem::NotAbsolute | ReadProblem::Link | ReadProblem::Unreadable(_) => {
            unreadable(problem.sentence(&what.display().to_string()))
        }
    })
}

/// A pack as its source holds it, with the sizes its two files are held to.
struct Source {
    manifest: LanguagePackManifest,
    catalog: LanguageCatalog,
    sizes: (usize, usize),
}

fn read_source(source: &LanguagePackSource) -> Result<Source, LanguagePackRefusal> {
    let pack = match source {
        LanguagePackSource::Folder { path } => {
            // Opened once: both files are read inside the folder that was checked.
            let folder = pack_store::open_source_folder(path)
                .map_err(|p| unreadable(p.sentence(&path.display().to_string())))?;
            let read = |name: &str, max: usize, too_large: fn(u32, u32) -> LanguagePackRefusal| {
                sized(folder.read(name, max), &path.join(name), max, too_large)
            };
            let manifest_bytes = read(
                LANGUAGE_MANIFEST_FILE,
                PACK_MANIFEST_MAX_BYTES,
                |bytes, max| LanguagePackRefusal::ManifestTooLarge { bytes, max },
            )?;
            let manifest: LanguagePackManifest = parse(&manifest_bytes, "manifest")?;
            // The catalog's name is checked before anything is read by it.
            validate_language_manifest(&manifest)?;
            let catalog_bytes = read(
                &manifest.catalog,
                LANGUAGE_CATALOG_MAX_BYTES,
                |bytes, max| LanguagePackRefusal::CatalogTooLarge { bytes, max },
            )?;
            let catalog = parse(&catalog_bytes, "catalog")?;
            let sizes = (manifest_bytes.len(), catalog_bytes.len());
            return Ok(Source {
                manifest,
                catalog,
                sizes,
            });
        }
        // A single-file pack is measured in its compact form, whether it comes as a file or
        // inline; a file is read under the same bound as a request body.
        LanguagePackSource::File { path } => {
            let max = LANGUAGE_PACK_FILE_MAX_BYTES;
            let read = pack_store::read_source_file(path, max + BODY_SLACK_BYTES);
            let bytes = sized(read, path, max, |bytes, max| {
                LanguagePackRefusal::PackFileTooLarge { bytes, max }
            })?;
            parse::<LanguagePackFile>(&bytes, "pack file")?
        }
        LanguagePackSource::Inline { pack } => (**pack).clone(),
    };
    check_language_pack_file_size(json_len(&pack))?;
    // Its manifest and catalog are held to their caps by their size alone.
    Ok(Source {
        sizes: (json_len(&pack.manifest), json_len(&pack.catalog)),
        manifest: pack.manifest,
        catalog: pack.catalog,
    })
}

/// A pack that passed every check of an install but its core range.
struct Checked {
    manifest: LanguagePackManifest,
    catalog: LanguageCatalog,
    report: LanguagePackReport,
    compatibility: ExtensionCompatibility,
    notice: LanguagePackNotice,
}

fn compatibility(manifest: &LanguagePackManifest) -> ExtensionCompatibility {
    let schema = manifest.schema_version;
    extension_compatibility(
        schema,
        LANGUAGE_PACK_SCHEMA_VERSION,
        &manifest.core,
        CORE_VERSION,
    )
}

/// The checks of `docs/LANGUAGES.md` §3 on a source, against `english`.
fn check(
    english: &LanguageCatalog,
    source: &LanguagePackSource,
) -> Result<Checked, LanguagePackRefusal> {
    let Source {
        manifest,
        catalog,
        sizes,
    } = read_source(source)?;
    validate_language_manifest(&manifest)?;
    check_language_pack_sizes(sizes.0, sizes.1)?;
    let report = check_language_catalog(english, &catalog)?;
    Ok(Checked {
        compatibility: compatibility(&manifest),
        notice: language_pack_notice(&manifest, &catalog),
        manifest,
        catalog,
        report,
    })
}

fn store(state: &AppState) -> PackStore {
    PackStore::new(&state.data_dir, LANGUAGE_PACKS_DIR)
}

/// The installed tags: the store's folders named as a pack's tag can be.
fn installed_tags(store: &PackStore) -> Vec<String> {
    let mut ids = store.ids();
    ids.retain(|id| is_safe_language_tag(id) && id != BUILTIN_LANGUAGE_TAG);
    ids
}

/// An installed pack's folder, opened once: all its files are read through it.
fn installed_folder(store: &PackStore, tag: &str) -> Result<Folder, LanguagePackRefusal> {
    store.open(tag).map_err(|p| unreadable(p.sentence(tag)))
}

/// A route's tag, when a pack with it is installed.
fn installed_tag(store: &PackStore, tag: &str) -> Answer<()> {
    if is_safe_language_tag(tag) && tag != BUILTIN_LANGUAGE_TAG && store.contains(tag) {
        return Ok(());
    }
    let language = LanguageTag::new(tag);
    Err(refused(LanguagePackRefusal::NotInstalled { language }))
}

fn installed_file(folder: &Folder, name: &str) -> Result<Vec<u8>, LanguagePackRefusal> {
    (folder.read(name, INSTALLED_FILE_MAX_BYTES)).map_err(|p| unreadable(p.sentence(name)))
}

/// The one field every pack format keeps.
#[derive(Deserialize)]
struct SchemaVersion {
    schema_version: u32,
}

/// An installed pack's manifest, read and checked by itself. One of another format is
/// `unsupported_schema_version`, whatever else it holds.
fn installed_manifest(
    folder: &Folder,
    tag: &str,
) -> Result<LanguagePackManifest, LanguagePackRefusal> {
    let bytes = installed_file(folder, LANGUAGE_MANIFEST_FILE)?;
    if let Ok(SchemaVersion { schema_version }) = serde_json::from_slice(&bytes)
        && schema_version != LANGUAGE_PACK_SCHEMA_VERSION
    {
        return Err(LanguagePackRefusal::UnsupportedSchemaVersion { schema_version });
    }
    let manifest: LanguagePackManifest = parse(&bytes, "manifest")?;
    validate_language_manifest(&manifest)?;
    if manifest.language.as_str() != tag {
        let detail = "The manifest names another language than its folder.";
        return Err(unreadable(detail.to_owned()));
    }
    Ok(manifest)
}

/// An installed pack's two files, read and checked by themselves.
fn installed_files(
    folder: &Folder,
    tag: &str,
) -> Result<(LanguagePackManifest, LanguageCatalog), LanguagePackRefusal> {
    let manifest = installed_manifest(folder, tag)?;
    let catalog = parse(&installed_file(folder, &manifest.catalog)?, "catalog")?;
    Ok((manifest, catalog))
}

/// What the list shows of a pack whose manifest no longer passes: its folder's tag, and the
/// format it is in when this core does not read that format (so it lists as
/// `unsupported_schema_version`). It is unusable either way: `unusable_reason` says why.
fn stand_in(tag: &str, refusal: &LanguagePackRefusal) -> LanguagePackManifest {
    let schema_version =
        if let LanguagePackRefusal::UnsupportedSchemaVersion { schema_version } = refusal {
            *schema_version
        } else {
            LANGUAGE_PACK_SCHEMA_VERSION
        };
    LanguagePackManifest {
        schema_version,
        language: LanguageTag::new(tag),
        name: tag.to_owned(),
        english_name: None,
        version: String::new(),
        author: String::new(),
        homepage: None,
        license: None,
        core: ExtensionCoreRange {
            min: String::new(),
            max: None,
        },
        catalog: LANGUAGE_DEFAULT_CATALOG_FILE.to_owned(),
    }
}

/// An installed pack as every read shows it, checked again against `english` (so a core update
/// or a hand edit shows at once), with the catalog it may serve or why it may not.
fn installed_pack(
    store: &PackStore,
    english: &LanguageCatalog,
    tag: &str,
) -> (
    InstalledLanguagePack,
    Result<LanguageCatalog, LanguagePackRefusal>,
) {
    let folder = installed_folder(store, tag);
    let files = (folder.as_ref().map_err(Clone::clone)).and_then(|f| installed_files(f, tag));
    let manifest = files
        .as_ref()
        .map_or_else(|refusal| stand_in(tag, refusal), |(m, _)| m.clone());
    let record = folder.as_ref().ok().and_then(Folder::record);
    let usable = files.and_then(|(_, catalog)| {
        let report = check_language_catalog(english, &catalog)?;
        match &record {
            Some(_) => Ok((report, catalog)),
            None => Err(unreadable(
                "It has no install record: it was not installed through the app.".to_owned(),
            )),
        }
    });
    let (report, served) = match usable {
        Ok((report, catalog)) => (report, Ok(catalog)),
        Err(refusal) => {
            let english_keys = cap(english.0.len());
            let report = LanguagePackReport {
                english_keys,
                ..LanguagePackReport::default()
            };
            (report, Err(refusal))
        }
    };
    let pack = InstalledLanguagePack {
        compatibility: compatibility(&manifest),
        report,
        record: record.unwrap_or_else(|| PackInstallRecord {
            installed_at_utc_ms: 0,
            confirmed_notice_hash: Blake3Hash::new(""),
            content_hash: Blake3Hash::new(""),
        }),
        unusable_reason: served.as_ref().err().map(|refusal| worded(refusal).1),
        manifest,
    };
    (pack, served)
}

/// The version of the installed pack with this tag when its manifest passes its checks: an
/// install takes its place only with `replace`. One whose manifest does not pass is replaced
/// without, and its version, which no check passed, is never repeated.
fn installed_version(store: &PackStore, tag: &str) -> Option<String> {
    let folder = installed_folder(store, tag).ok()?;
    installed_manifest(&folder, tag)
        .ok()
        .map(|manifest| manifest.version)
}

/// Whether the installed files are byte for byte what installing `files` writes, and the record
/// reads. The files are read, never the record's hashes, so a pack damaged by hand is never
/// unchanged and installing it again repairs it.
fn unchanged(
    store: &PackStore,
    tag: &str,
    catalog_name: &str,
    files: &LanguagePackInstallFiles,
) -> bool {
    let Ok(folder) = installed_folder(store, tag) else {
        return false;
    };
    let holds = |name: &str, bytes: &[u8]| {
        installed_file(&folder, name).is_ok_and(|on_disk| on_disk == bytes)
    };
    holds(LANGUAGE_MANIFEST_FILE, &files.manifest_json)
        && holds(catalog_name, &files.catalog_json)
        && folder.record().is_some()
}

/// At start, before any route answers: puts back what a pack write of the last run did not
/// finish ([`PackStore::writing`]).
pub async fn recover_language_packs(data_dir: &Path) {
    let store = PackStore::new(data_dir, LANGUAGE_PACKS_DIR);
    let _ = tokio::task::spawn_blocking(move || drop(store.writing())).await;
}

/// Reads a preview or install body, which may carry a whole single-file pack.
async fn read_body<T: DeserializeOwned>(body: Body) -> Answer<T> {
    let limit = LANGUAGE_PACK_FILE_MAX_BYTES + BODY_SLACK_BYTES;
    let Ok(bytes) = to_bytes(body, limit).await else {
        // Not read whole: `bytes` is the first size past the limit.
        let max = cap(LANGUAGE_PACK_FILE_MAX_BYTES);
        let refusal = LanguagePackRefusal::PackFileTooLarge {
            bytes: cap(limit + 1),
            max,
        };
        let detail = format!("The request is larger than a pack may be ({max} bytes).");
        return Err(envelope(StatusCode::PAYLOAD_TOO_LARGE, detail, refusal));
    };
    parse(&bytes, "request").map_err(refused)
}

/// Runs file work off the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Answer<T> + Send + 'static,
) -> Answer<T> {
    (tokio::task::spawn_blocking(work).await).unwrap_or_else(|err| Err(internal(err)))
}

/// Every installed language pack, checked against this core's English. Reads only: never
/// creates a folder or writes a file.
pub(crate) fn list_installed_packs(data_dir: &Path) -> Vec<InstalledLanguagePack> {
    let store = PackStore::new(data_dir, LANGUAGE_PACKS_DIR);
    let english = english_catalog();
    installed_tags(&store)
        .iter()
        .map(|tag| installed_pack(&store, english, tag).0)
        .collect()
}

async fn list(State(state): State<AppState>) -> Answer<Json<LanguagesListResponse>> {
    let data_dir = state.data_dir.clone();
    blocking(move || {
        let english = english_catalog();
        let installed = list_installed_packs(&data_dir);
        Ok(Json(LanguagesListResponse {
            core_version: CORE_VERSION.to_owned(),
            builtin: BuiltinLanguage {
                language: LanguageTag::new(BUILTIN_LANGUAGE_TAG),
                name: BUILTIN_LANGUAGE_NAME.to_owned(),
                keys: cap(english.0.len()),
            },
            installed,
        }))
    })
    .await
}

async fn preview(State(state): State<AppState>, body: Body) -> Answer<Json<LanguagePackPreview>> {
    let source: LanguagePackSource = read_body(body).await?;
    let store = store(&state);
    blocking(move || {
        let checked = check(english_catalog(), &source).map_err(refused)?;
        let files =
            language_pack_install_files(&checked.manifest, &checked.catalog).map_err(refused)?;
        let tag = checked.manifest.language.as_str();
        Ok(Json(LanguagePackPreview {
            replaces_version: installed_version(&store, tag),
            unchanged: unchanged(&store, tag, &checked.manifest.catalog, &files),
            manifest: checked.manifest,
            compatibility: checked.compatibility,
            report: checked.report,
            notice: checked.notice,
        }))
    })
    .await
}

async fn install(
    State(state): State<AppState>,
    body: Body,
) -> Answer<(StatusCode, Json<InstalledLanguagePack>)> {
    let request: InstallLanguagePackRequest = read_body(body).await?;
    let store = store(&state);
    blocking(move || {
        let english = english_catalog();
        let checked = check(english, &request.source).map_err(refused)?;
        if let ExtensionCompatibility::NeedsNewerCore { core, min } = &checked.compatibility {
            let (core, min) = (core.clone(), min.clone());
            return Err(refused(LanguagePackRefusal::NeedsNewerCore { core, min }));
        }
        if checked.notice.notice_hash != request.confirmed_notice_hash {
            return Err(refused(LanguagePackRefusal::NoticeNotConfirmed));
        }
        let files =
            language_pack_install_files(&checked.manifest, &checked.catalog).map_err(refused)?;
        let (tag, catalog_name) = (
            checked.manifest.language.as_str(),
            &checked.manifest.catalog,
        );
        let _writes = store.writing();
        let status = if unchanged(&store, tag, catalog_name, &files) {
            StatusCode::OK
        } else {
            if installed_version(&store, tag).is_some() && !request.replace {
                let language = checked.manifest.language.clone();
                return Err(refused(LanguagePackRefusal::AlreadyInstalled { language }));
            }
            if !store.contains(tag) && installed_tags(&store).len() >= LANGUAGE_PACKS_MAX_INSTALLED
            {
                let max = cap(LANGUAGE_PACKS_MAX_INSTALLED);
                return Err(refused(LanguagePackRefusal::TooManyPacks { max }));
            }
            let record = PackInstallRecord {
                installed_at_utc_ms: now_utc_ms(),
                confirmed_notice_hash: checked.notice.notice_hash.clone(),
                content_hash: files.content_hash.clone(),
            };
            let written: [(&str, &[u8]); 2] = [
                (LANGUAGE_MANIFEST_FILE, &files.manifest_json),
                (catalog_name, &files.catalog_json),
            ];
            store.install(tag, &written, &record).map_err(internal)?;
            StatusCode::CREATED
        };
        Ok((status, Json(installed_pack(&store, english, tag).0)))
    })
    .await
}

async fn read_one(
    State(state): State<AppState>,
    AxumPath(tag): AxumPath<String>,
) -> Answer<Json<InstalledLanguagePack>> {
    let store = store(&state);
    blocking(move || {
        installed_tag(&store, &tag)?;
        Ok(Json(installed_pack(&store, english_catalog(), &tag).0))
    })
    .await
}

async fn serve_catalog(
    State(state): State<AppState>,
    AxumPath(tag): AxumPath<String>,
) -> Answer<Json<LanguageCatalogResponse>> {
    let store = store(&state);
    blocking(move || {
        installed_tag(&store, &tag)?;
        let english = english_catalog();
        let (pack, served) = installed_pack(&store, english, &tag);
        let catalog = served.map_err(refused)?;
        if let ExtensionCompatibility::NeedsNewerCore { core, min } = pack.compatibility {
            return Err(refused(LanguagePackRefusal::NeedsNewerCore { core, min }));
        }
        let messages = effective_language_catalog(english, &catalog);
        let manifest = pack.manifest;
        Ok(Json(LanguageCatalogResponse {
            language: manifest.language,
            name: manifest.name,
            version: manifest.version,
            messages_hash: language_catalog_hash(&messages),
            messages,
        }))
    })
    .await
}

async fn remove(
    State(state): State<AppState>,
    AxumPath(tag): AxumPath<String>,
) -> Answer<StatusCode> {
    let store = store(&state);
    blocking(move || {
        let _writes = store.writing();
        installed_tag(&store, &tag)?;
        store.remove(&tag).map_err(internal)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `Refused (<code>): <sentence>`.
fn refusal_line(refusal: &LanguagePackRefusal) -> String {
    let value = serde_json::to_value(refusal).unwrap_or_default();
    let code = value
        .get("code")
        .and_then(|code| code.as_str())
        .unwrap_or("");
    format!("Refused ({code}): {}", worded(refusal).1)
}

fn report_lines(checked: &Checked) -> Vec<String> {
    let (m, r) = (&checked.manifest, &checked.report);
    let compatibility = match &checked.compatibility {
        ExtensionCompatibility::Compatible => format!("compatible with Prometheon {CORE_VERSION}"),
        ExtensionCompatibility::Outdated { core, max } => {
            format!(
                "outdated, written for Prometheon {max} at most (this is {core}); it still works"
            )
        }
        ExtensionCompatibility::NeedsNewerCore { core, min } => {
            format!("needs Prometheon {min} or newer (this is {core})")
        }
        ExtensionCompatibility::UnsupportedSchemaVersion { schema_version } => {
            format!("pack format {schema_version} is not read by this core")
        }
    };
    let mut lines = vec![
        format!(
            "{} ({}) {}, translated by {}; not reviewed by Prometheon.",
            m.name, m.language, m.version, m.author
        ),
        format!("Compatibility: {compatibility}."),
        format!(
            "Translated: {} of {} English messages.",
            r.translated, r.english_keys
        ),
    ];
    let mismatches = (r.placeholder_mismatches.iter())
        .map(|p| {
            format!(
                "{}: expected [{}], found [{}]",
                p.key,
                p.expected.join(", "),
                p.found.join(", ")
            )
        })
        .collect();
    for (label, count, keys) in [
        (
            "Missing, shown in English",
            r.missing,
            r.missing_keys.clone(),
        ),
        ("Unknown, ignored", r.unknown, r.unknown_keys.clone()),
        (
            "Placeholders differ, shown in English",
            r.mismatched,
            mismatches,
        ),
    ] {
        lines.push(format!("{label}: {count}"));
        let more = count.saturating_sub(cap(keys.len()));
        lines.extend(keys.into_iter().map(|key| format!("  {key}")));
        if more > 0 {
            lines.push(format!("  … and {more} more"));
        }
    }
    lines
}

/// `flow-daemon language check <pack> [--strict] [--english <file>]`: the checks of an install
/// on a pack folder or a single-file pack, against this core's English or the catalog given. It
/// reads only the files named, binds no port and never touches the data folder. Answers the
/// report and the exit code: 0 the pack passes, 1 it is refused (or, with `strict`,
/// incomplete), 2 bad usage.
#[must_use]
pub fn language_check(pack: &Path, strict: bool, english: Option<&Path>) -> (String, u8) {
    let read_english = |path: &Path| {
        // The developer's reference, not pack content: it may link to a core checkout.
        let bytes = pack_store::read_reference_file(path, LANGUAGE_CATALOG_MAX_BYTES)
            .map_err(|p| p.sentence(&path.display().to_string()))?;
        parse::<LanguageCatalog>(&bytes, "English catalog").map_err(|r| worded(&r).1)
    };
    let english = match english.map(read_english).transpose() {
        Ok(english) => english,
        Err(reason) => return (reason, 2),
    };
    let path = match std::path::absolute(pack) {
        Ok(path) if std::fs::symlink_metadata(&path).is_ok() => path,
        Ok(_) | Err(_) => return (format!("{} does not exist.", pack.display()), 2),
    };
    let source = if path.is_dir() {
        LanguagePackSource::Folder { path }
    } else {
        LanguagePackSource::File { path }
    };
    // The core's own English is read only when no other is named.
    let english = match &english {
        Some(english) => english,
        None => english_catalog(),
    };
    let checked = match check(english, &source) {
        Ok(checked) => checked,
        Err(refusal) => return (refusal_line(&refusal), 1),
    };
    let mut lines = report_lines(&checked);
    let r = &checked.report;
    let code = if let ExtensionCompatibility::NeedsNewerCore { core, min } = &checked.compatibility
    {
        let (core, min) = (core.clone(), min.clone());
        lines.push(refusal_line(&LanguagePackRefusal::NeedsNewerCore {
            core,
            min,
        }));
        1
    } else if strict && r.missing + r.unknown + r.mismatched > 0 {
        lines.push("Incomplete (--strict): a key is missing, unknown or mismatched.".to_owned());
        1
    } else {
        0
    };
    (lines.join("\n"), code)
}

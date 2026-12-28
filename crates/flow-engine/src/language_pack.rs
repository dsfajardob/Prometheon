//! Pure checks of a language pack (D-092) and the notice the user confirms before an install.
//!
//! No I/O: the daemon reads the files, hands their bytes and their parsed form to these
//! functions and acts on what they answer. A pack repository checks itself with the same
//! functions (`flow-daemon language check <folder>`), so what a translator sees is what an
//! install will say.
//!
//! Two kinds of findings, kept apart:
//! - a **refusal** ([`LanguagePackRefusal`]): the pack is not installed at all. Only things that
//!   make it unsafe or unreadable: its tag, its format, its size, a control character, a
//!   credential-shaped text, or nothing the core could use;
//! - a **report** ([`LanguagePackReport`]): the pack is installed and each key listed reads in
//!   English. A missing key, a key the core does not have and a translation whose placeholders
//!   differ are all ordinary: a pack is never complete for every core version.
//!
//! What is installed is what these functions saw: [`language_pack_install_files`] writes the
//! two files again from the parsed manifest and catalog, and the daemon stores exactly those
//! bytes, never the source's. The daemon reads the source with [`read_language_pack_json`],
//! which refuses an object that names one key twice, so no text of a pack is left unscanned.
//!
//! The checks every pack kind shares (the core range, file names, manifest texts, the notice
//! hash) live in `extension_pack`, which the theme pack checks (`theme_pack`) use too.

use std::collections::BTreeMap;

use flow_contracts::{
    BUILTIN_LANGUAGE_TAG, Blake3Hash, LANGUAGE_CATALOG_MAX_BYTES, LANGUAGE_CATALOG_MAX_KEYS,
    LANGUAGE_KEY_MAX_CHARS, LANGUAGE_MESSAGE_MAX_CHARS, LANGUAGE_PACK_FILE_MAX_BYTES,
    LANGUAGE_PACK_SCHEMA_VERSION, LANGUAGE_REPORT_MAX_LISTED, LanguageCatalog,
    LanguagePackManifest, LanguagePackNotice, LanguagePackRefusal, LanguagePackReport,
    LanguagePlaceholderMismatch, PACK_MANIFEST_MAX_BYTES,
};

use crate::{
    extension_pack::{
        NOT_A_VERSION, PackTextProblem, check_pack_core_range, check_pack_manifest_text,
        is_safe_pack_file_name, is_windows_device_name, pack_notice_hash, parse_core_version,
        read_pack_json,
    },
    flow_portability::collect_secret_pattern_hits,
};

/// Whether `tag` is a language tag the core accepts: `language[-Script][-REGION]` in canonical
/// case (`es`, `pt-BR`, `es-419`, `zh-Hans-CN`). The tag is also a folder name, so nothing else
/// passes: no separator, no dot, no other case, and none of the four language codes that are
/// device names on Windows when they stand alone (`con`, `prn`, `aux`, `nul`). A pack for one
/// of those names its region or script (`nul-ID`), which is an ordinary folder name.
#[must_use]
pub fn is_safe_language_tag(tag: &str) -> bool {
    if is_windows_device_name(tag) {
        return false;
    }
    let mut parts = tag.split('-');
    let Some(language) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let rest: Vec<&str> = parts.collect();
    match rest.as_slice() {
        [] => true,
        [one] => is_script(one) || is_region(one),
        [script, region] => is_script(script) && is_region(region),
        _ => false,
    }
}

fn is_script(part: &str) -> bool {
    let bytes = part.as_bytes();
    bytes.len() == 4
        && bytes[0].is_ascii_uppercase()
        && bytes[1..].iter().all(u8::is_ascii_lowercase)
}

fn is_region(part: &str) -> bool {
    let bytes = part.as_bytes();
    (bytes.len() == 2 && bytes.iter().all(u8::is_ascii_uppercase))
        || (bytes.len() == 3 && bytes.iter().all(u8::is_ascii_digit))
}

fn invalid(field: &str, reason: &str) -> LanguagePackRefusal {
    LanguagePackRefusal::InvalidManifest {
        field: field.to_owned(),
        reason: reason.to_owned(),
    }
}

fn secret_in(field: &str, text: &str) -> Result<(), LanguagePackRefusal> {
    match collect_secret_pattern_hits(text).into_iter().next() {
        Some(pattern_id) => Err(LanguagePackRefusal::SecretFound {
            location: field.to_owned(),
            pattern_id,
        }),
        None => Ok(()),
    }
}

fn check_manifest_text(field: &str, text: &str) -> Result<(), LanguagePackRefusal> {
    check_pack_manifest_text(text).map_err(|problem| match problem {
        PackTextProblem::Secret { pattern_id } => LanguagePackRefusal::SecretFound {
            location: field.to_owned(),
            pattern_id,
        },
        PackTextProblem::Empty | PackTextProblem::TooLong | PackTextProblem::ControlCharacter => {
            invalid(field, problem.sentence())
        }
    })
}

/// Checks a manifest by itself: its format, its tag, its texts and its version range. The first
/// problem found is answered. `Ok` says nothing about the core's version: a pack for a newer
/// core has a valid manifest and `extension_compatibility` answers `NeedsNewerCore` for it.
///
/// Every value of the manifest is either a closed shape that can hold no credential (the
/// format version, a tag that passed, the two ends of the core range) or passes the secret
/// scan, so nothing key-shaped is installed or repeated in a refusal.
///
/// # Errors
/// The first [`LanguagePackRefusal`] the manifest earns.
pub fn validate_language_manifest(
    manifest: &LanguagePackManifest,
) -> Result<(), LanguagePackRefusal> {
    if manifest.schema_version != LANGUAGE_PACK_SCHEMA_VERSION {
        return Err(LanguagePackRefusal::UnsupportedSchemaVersion {
            schema_version: manifest.schema_version,
        });
    }
    let tag = manifest.language.as_str();
    if !is_safe_language_tag(tag) {
        secret_in("language", tag)?;
        return Err(LanguagePackRefusal::UnsafeTag {
            tag: tag.chars().take(LANGUAGE_KEY_MAX_CHARS).collect(),
        });
    }
    if tag == BUILTIN_LANGUAGE_TAG {
        return Err(LanguagePackRefusal::BuiltinLanguage);
    }
    check_manifest_text("name", &manifest.name)?;
    check_manifest_text("author", &manifest.author)?;
    check_manifest_text("version", &manifest.version)?;
    if parse_core_version(&manifest.version).is_none() {
        return Err(invalid("version", NOT_A_VERSION));
    }
    for (field, text) in [
        ("english_name", &manifest.english_name),
        ("homepage", &manifest.homepage),
        ("license", &manifest.license),
    ] {
        if let Some(text) = text {
            check_manifest_text(field, text)?;
        }
    }
    check_pack_core_range(&manifest.core).map_err(|(field, reason)| invalid(field, reason))?;
    secret_in("catalog", &manifest.catalog)?;
    if !is_safe_pack_file_name(&manifest.catalog, "json") {
        return Err(invalid(
            "catalog",
            "It is not a plain .json file name beside the manifest, or it is a name the core keeps for itself.",
        ));
    }
    Ok(())
}

fn as_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Checks the sizes of a pack's two files as read, before either is parsed.
///
/// # Errors
/// `ManifestTooLarge` or `CatalogTooLarge`.
pub fn check_language_pack_sizes(
    manifest_bytes: usize,
    catalog_bytes: usize,
) -> Result<(), LanguagePackRefusal> {
    if manifest_bytes > PACK_MANIFEST_MAX_BYTES {
        return Err(LanguagePackRefusal::ManifestTooLarge {
            bytes: as_u32(manifest_bytes),
            max: as_u32(PACK_MANIFEST_MAX_BYTES),
        });
    }
    if catalog_bytes > LANGUAGE_CATALOG_MAX_BYTES {
        return Err(LanguagePackRefusal::CatalogTooLarge {
            bytes: as_u32(catalog_bytes),
            max: as_u32(LANGUAGE_CATALOG_MAX_BYTES),
        });
    }
    Ok(())
}

/// Checks the size of a single-file pack as read, before it is parsed. Its manifest and its
/// catalog are then held to [`check_language_pack_sizes`] by their size written alone.
///
/// # Errors
/// `PackFileTooLarge`.
pub fn check_language_pack_file_size(bytes: usize) -> Result<(), LanguagePackRefusal> {
    if bytes > LANGUAGE_PACK_FILE_MAX_BYTES {
        return Err(LanguagePackRefusal::PackFileTooLarge {
            bytes: as_u32(bytes),
            max: as_u32(LANGUAGE_PACK_FILE_MAX_BYTES),
        });
    }
    Ok(())
}

/// Reads one JSON file of a pack (the single file, the manifest or the catalog) as `T`. An
/// object that names one key twice is refused: a reader keeps one of the two, and the other
/// would pass the secret scan unread.
///
/// # Errors
/// `Unreadable`, naming the file and never quoting it.
pub fn read_language_pack_json<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    file: &str,
) -> Result<T, LanguagePackRefusal> {
    read_pack_json(bytes).map_err(|problem| LanguagePackRefusal::Unreadable {
        detail: format!("{file} {}", problem.sentence()),
    })
}

/// Whether `key` has the shape of a message key: 1 to [`LANGUAGE_KEY_MAX_CHARS`] of
/// `A-Z a-z 0-9 . _ -`.
#[must_use]
pub fn is_safe_message_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= LANGUAGE_KEY_MAX_CHARS
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The `{placeholder}` names of a message, sorted, repeats kept: what the app's formatter
/// fills in (`\{(\w+)\}`). Two messages agree when these lists are equal, whatever the order
/// the names appear in.
#[must_use]
pub fn message_placeholders(message: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = message;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let end = after
            .char_indices()
            .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
            .map_or(after.len(), |(index, _)| index);
        if end > 0 && after[end..].starts_with('}') {
            names.push(after[..end].to_owned());
            rest = &after[end + 1..];
        } else {
            rest = after;
        }
    }
    names.sort_unstable();
    names
}

fn clip_key(key: &str) -> String {
    key.chars().take(LANGUAGE_KEY_MAX_CHARS).collect()
}

fn list<T>(items: &mut Vec<T>, item: T) {
    if items.len() < LANGUAGE_REPORT_MAX_LISTED {
        items.push(item);
    }
}

/// Checks a catalog against the English catalog of this core.
///
/// Refused: too many keys, a key that is not a message key, a key or a message that looks like
/// a credential, a message that is too long or holds a control character other than a line
/// break or a tab, and a catalog with no message the core could use. Everything else is
/// reported and the pack is installed.
///
/// Every key and every message passes the secret scan, known to the core or not, because all
/// of them are installed. A key that looks like a credential is named by its place in key
/// order, never by itself.
///
/// # Errors
/// The first [`LanguagePackRefusal`] the catalog earns, in key order.
pub fn check_language_catalog(
    english: &LanguageCatalog,
    catalog: &LanguageCatalog,
) -> Result<LanguagePackReport, LanguagePackRefusal> {
    if catalog.0.len() > LANGUAGE_CATALOG_MAX_KEYS {
        return Err(LanguagePackRefusal::TooManyKeys {
            keys: as_u32(catalog.0.len()),
            max: as_u32(LANGUAGE_CATALOG_MAX_KEYS),
        });
    }
    let mut report = LanguagePackReport {
        english_keys: as_u32(english.0.len()),
        ..LanguagePackReport::default()
    };
    for (index, (key, message)) in catalog.0.iter().enumerate() {
        secret_in(&format!("key #{}", index + 1), key)?;
        if !is_safe_message_key(key) {
            return Err(LanguagePackRefusal::InvalidKey { key: clip_key(key) });
        }
        if message.chars().count() > LANGUAGE_MESSAGE_MAX_CHARS {
            return Err(LanguagePackRefusal::MessageTooLong {
                key: key.clone(),
                max: as_u32(LANGUAGE_MESSAGE_MAX_CHARS),
            });
        }
        if message
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(LanguagePackRefusal::ControlCharacter { key: key.clone() });
        }
        if let Some(pattern_id) = collect_secret_pattern_hits(message).into_iter().next() {
            return Err(LanguagePackRefusal::SecretFound {
                location: key.clone(),
                pattern_id,
            });
        }
        let Some(english_message) = english.0.get(key) else {
            report.unknown += 1;
            list(&mut report.unknown_keys, key.clone());
            continue;
        };
        if message.trim().is_empty() {
            // Counted as missing below, with the keys the pack does not hold.
            continue;
        }
        let expected = message_placeholders(english_message);
        let found = message_placeholders(message);
        if expected == found {
            report.translated += 1;
        } else {
            report.mismatched += 1;
            list(
                &mut report.placeholder_mismatches,
                LanguagePlaceholderMismatch {
                    key: key.clone(),
                    expected,
                    found,
                },
            );
        }
    }
    for key in english.0.keys() {
        if catalog.0.get(key).is_none_or(|m| m.trim().is_empty()) {
            report.missing += 1;
            list(&mut report.missing_keys, key.clone());
        }
    }
    if report.translated == 0 {
        return Err(LanguagePackRefusal::NothingToUse);
    }
    Ok(report)
}

/// The messages of a pack the core serves: known keys, not blank, with the English message's
/// placeholders. The app lays this over English, so every other key reads in English. Call it
/// only for a catalog [`check_language_catalog`] accepted.
#[must_use]
pub fn effective_language_catalog(
    english: &LanguageCatalog,
    catalog: &LanguageCatalog,
) -> LanguageCatalog {
    let messages: BTreeMap<String, String> = catalog
        .0
        .iter()
        .filter(|(key, message)| {
            !message.trim().is_empty()
                && english.0.get(*key).is_some_and(|english_message| {
                    message_placeholders(english_message) == message_placeholders(message)
                })
        })
        .map(|(key, message)| (key.clone(), message.clone()))
        .collect();
    LanguageCatalog(messages)
}

/// BLAKE3 of a catalog's canonical JSON (keys in order): the same for the same messages,
/// however the file was laid out.
#[must_use]
pub fn language_catalog_hash(catalog: &LanguageCatalog) -> Blake3Hash {
    let canonical = serde_json::to_vec(catalog).unwrap_or_default();
    Blake3Hash::new(blake3::hash(&canonical).to_hex().to_string())
}

/// The two files of an installed pack, as the core writes them, and the hash its record keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguagePackInstallFiles {
    /// The bytes of `prometheon-language.json`.
    pub manifest_json: Vec<u8>,
    /// The bytes of the catalog file the manifest names.
    pub catalog_json: Vec<u8>,
    /// `PackInstallRecord::content_hash`: [`language_catalog_hash`] of the catalog written.
    pub content_hash: Blake3Hash,
}

/// What an install writes: the manifest and the catalog written again from their parsed form,
/// as indented JSON with the catalog's keys in order. Call it only for a manifest
/// [`validate_language_manifest`] accepted and a catalog [`check_language_catalog`] accepted.
///
/// The daemon stores exactly these bytes and never copies the source. So what is installed is
/// what was scanned for credentials and what the notice hash covers: a field the core does not
/// know, and the first of two equal keys, are in the source and not in the install.
///
/// # Errors
/// `Unreadable` when the pack cannot be written as JSON, which no checked pack causes.
pub fn language_pack_install_files(
    manifest: &LanguagePackManifest,
    catalog: &LanguageCatalog,
) -> Result<LanguagePackInstallFiles, LanguagePackRefusal> {
    let unwritable = |_| LanguagePackRefusal::Unreadable {
        detail: "The pack cannot be written as JSON.".to_owned(),
    };
    Ok(LanguagePackInstallFiles {
        manifest_json: serde_json::to_vec_pretty(manifest).map_err(unwritable)?,
        catalog_json: serde_json::to_vec_pretty(catalog).map_err(unwritable)?,
        content_hash: language_catalog_hash(catalog),
    })
}

/// What the user confirms before a pack is installed. Its hash covers the whole manifest and
/// the whole catalog, so a pack that changed after the user looked is not the pack they
/// confirmed.
#[must_use]
pub fn language_pack_notice(
    manifest: &LanguagePackManifest,
    catalog: &LanguageCatalog,
) -> LanguagePackNotice {
    let manifest_json = serde_json::to_vec(manifest).unwrap_or_default();
    let catalog_json = serde_json::to_vec(catalog).unwrap_or_default();
    LanguagePackNotice {
        language: manifest.language.clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        author: manifest.author.clone(),
        reviewed_by_prometheon: false,
        notice_hash: pack_notice_hash(
            b"prometheon.language-pack-notice.v1",
            &[&manifest_json, &catalog_json],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{ExtensionCoreRange, LanguagePackFile, LanguageTag};

    fn catalog(entries: &[(&str, &str)]) -> LanguageCatalog {
        LanguageCatalog(
            entries
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    fn manifest() -> LanguagePackManifest {
        LanguagePackManifest {
            schema_version: LANGUAGE_PACK_SCHEMA_VERSION,
            language: LanguageTag::new("es"),
            name: "Español".to_owned(),
            english_name: Some("Spanish".to_owned()),
            version: "1.2.0".to_owned(),
            author: "Ada".to_owned(),
            homepage: None,
            license: Some("MIT".to_owned()),
            core: ExtensionCoreRange {
                min: "0.1.0".to_owned(),
                max: Some("0.2.0".to_owned()),
            },
            catalog: "catalog.json".to_owned(),
        }
    }

    #[test]
    fn a_tag_is_a_safe_folder_name_in_canonical_case() {
        for tag in ["es", "pt-BR", "es-419", "zh-Hans", "zh-Hans-CN", "fil"] {
            assert!(is_safe_language_tag(tag), "{tag}");
        }
        for tag in [
            "", "e", "ES", "es-", "es_ES", "es-es", "pt-br", "zh-hans", "es-ES-x", "../es",
            "es/..", "es.json", "español", "es-4190", "engl",
        ] {
            assert!(!is_safe_language_tag(tag), "{tag}");
        }
        // Real language codes that are device names on Windows: refused alone, fine with a
        // region or a script, which is an ordinary folder name.
        for tag in ["con", "prn", "aux", "nul"] {
            assert!(!is_safe_language_tag(tag), "{tag}");
        }
        for tag in ["nul-ID", "con-EC", "aux-BR", "prn-Arab"] {
            assert!(is_safe_language_tag(tag), "{tag}");
        }
    }

    #[test]
    fn a_manifest_is_refused_by_its_first_wrong_field() {
        assert_eq!(validate_language_manifest(&manifest()), Ok(()));
        let with = |change: fn(&mut LanguagePackManifest)| {
            let mut m = manifest();
            change(&mut m);
            validate_language_manifest(&m)
        };
        assert_eq!(
            with(|m| m.language = LanguageTag::new("../es")),
            Err(LanguagePackRefusal::UnsafeTag {
                tag: "../es".to_owned()
            })
        );
        assert_eq!(
            with(|m| m.language = LanguageTag::new("en")),
            Err(LanguagePackRefusal::BuiltinLanguage)
        );
        assert_eq!(
            with(|m| m.schema_version = 9),
            Err(LanguagePackRefusal::UnsupportedSchemaVersion { schema_version: 9 })
        );
        let field = |result: Result<(), LanguagePackRefusal>| match result {
            Err(LanguagePackRefusal::InvalidManifest { field, .. }) => Some(field),
            Ok(()) | Err(_) => None,
        };
        assert_eq!(
            field(with(|m| m.author = " ".to_owned())).as_deref(),
            Some("author")
        );
        assert_eq!(
            field(with(|m| m.version = "1.2".to_owned())).as_deref(),
            Some("version")
        );
        assert_eq!(
            field(with(|m| m.core.min = "next".to_owned())).as_deref(),
            Some("core.min")
        );
        assert_eq!(
            field(with(|m| m.core.max = Some("0.0.1".to_owned()))).as_deref(),
            Some("core.max")
        );
        for name in [
            "../catalog.json",
            "sub/catalog.json",
            ".json",
            "catalog.txt",
            ".hidden.json",
            // The catalog would be written over the install record or over the manifest.
            "install.json",
            "Install.json",
            "prometheon-language.json",
            "PROMETHEON-language.json",
            "nul.json",
        ] {
            let mut m = manifest();
            m.catalog = name.to_owned();
            assert_eq!(
                field(validate_language_manifest(&m)).as_deref(),
                Some("catalog"),
                "{name}"
            );
        }
        assert_eq!(
            with(|m| m.language = LanguageTag::new("nul")),
            Err(LanguagePackRefusal::UnsafeTag {
                tag: "nul".to_owned()
            })
        );
        // A credential-shaped value is refused where it sits and never repeated.
        let secret = || format!("ghp_{}", "a1B2".repeat(9));
        for (change, location) in [
            (
                (|m, s| m.catalog = format!("{s}.json")) as fn(&mut LanguagePackManifest, String),
                "catalog",
            ),
            (|m, s| m.language = LanguageTag::new(s), "language"),
            (|m, s| m.homepage = Some(s), "homepage"),
        ] {
            let mut m = manifest();
            change(&mut m, secret());
            let refused = validate_language_manifest(&m);
            assert!(
                matches!(&refused, Err(LanguagePackRefusal::SecretFound { location: at, .. })
                    if at == location),
                "{location}: {refused:?}"
            );
        }
    }

    #[test]
    fn placeholders_are_compared_as_a_sorted_list_with_repeats() {
        assert_eq!(message_placeholders("Hello."), Vec::<String>::new());
        assert_eq!(message_placeholders("{b} of {a}, {a}"), ["a", "a", "b"]);
        // Not placeholders: an empty pair, a space inside, an unclosed brace.
        assert_eq!(message_placeholders("{} { a } {a"), Vec::<String>::new());
        assert_eq!(
            message_placeholders("{{count}} {run_id}"),
            ["count", "run_id"]
        );
    }

    #[test]
    fn a_catalog_is_reported_key_by_key_and_gaps_read_in_english() {
        let english = catalog(&[
            ("a.title", "Runs"),
            ("a.count", "{count} of {total} runs"),
            ("a.hint", "Pick a folder."),
            ("a.new", "New since the pack"),
        ]);
        let pack = catalog(&[
            ("a.title", "Ejecuciones"),
            ("a.count", "{total} ejecuciones, {count} listas"),
            ("a.hint", "  "),
            ("a.gone", "Ya no existe"),
        ]);
        let report = check_language_catalog(&english, &pack);
        assert_eq!(
            report,
            Ok(LanguagePackReport {
                english_keys: 4,
                translated: 2,
                missing: 2,
                missing_keys: vec!["a.hint".to_owned(), "a.new".to_owned()],
                unknown: 1,
                unknown_keys: vec!["a.gone".to_owned()],
                mismatched: 0,
                placeholder_mismatches: Vec::new(),
            })
        );
        let wrong = catalog(&[
            ("a.title", "Ejecuciones"),
            ("a.count", "{count} ejecuciones"),
        ]);
        let report = check_language_catalog(&english, &wrong);
        assert_eq!(
            report.as_ref().map(|r| (r.translated, r.mismatched)),
            Ok((1, 1))
        );
        assert_eq!(
            report.map(|r| r.placeholder_mismatches),
            Ok(vec![LanguagePlaceholderMismatch {
                key: "a.count".to_owned(),
                expected: vec!["count".to_owned(), "total".to_owned()],
                found: vec!["count".to_owned()],
            }])
        );
        // What is served holds neither the mismatch, the blank nor the unknown key.
        assert_eq!(
            effective_language_catalog(&english, &wrong),
            catalog(&[("a.title", "Ejecuciones")])
        );
        assert_eq!(
            effective_language_catalog(&english, &pack)
                .0
                .keys()
                .collect::<Vec<_>>(),
            ["a.count", "a.title"]
        );
    }

    #[test]
    fn a_catalog_is_refused_only_for_what_makes_it_unsafe_or_useless() {
        let english = catalog(&[("a.title", "Runs")]);
        let check = |entries: &[(&str, &str)]| check_language_catalog(&english, &catalog(entries));
        assert_eq!(
            check(&[("a.title", "Ejecuciones"), ("a title", "x")]),
            Err(LanguagePackRefusal::InvalidKey {
                key: "a title".to_owned()
            })
        );
        assert_eq!(
            check(&[("a.title", "Ejecu\u{7}ciones")]),
            Err(LanguagePackRefusal::ControlCharacter {
                key: "a.title".to_owned()
            })
        );
        assert_eq!(
            check(&[("a.title", "Línea\nDos\tTres")]).map(|r| r.translated),
            Ok(1)
        );
        let long = "x".repeat(LANGUAGE_MESSAGE_MAX_CHARS + 1);
        assert_eq!(
            check(&[("a.title", long.as_str())]),
            Err(LanguagePackRefusal::MessageTooLong {
                key: "a.title".to_owned(),
                max: as_u32(LANGUAGE_MESSAGE_MAX_CHARS)
            })
        );
        assert_eq!(
            check(&[("b.other", "Otra")]),
            Err(LanguagePackRefusal::NothingToUse)
        );
        assert_eq!(check(&[]), Err(LanguagePackRefusal::NothingToUse));
        // A credential-shaped message is refused wherever it sits, known key or not.
        let secret = format!("sk-ant-api03-{}", "A".repeat(40));
        for key in ["a.title", "b.other"] {
            let refused = check(&[("a.title", "Ejecuciones"), (key, secret.as_str())]);
            assert!(
                matches!(&refused, Err(LanguagePackRefusal::SecretFound { location, .. })
                    if location == key),
                "{refused:?}"
            );
        }
        // A key that looks like a credential is named by its place, never by itself.
        let secret_key = format!("x.sk-ant-api03-{}", "A".repeat(40));
        let refused = check(&[("a.title", "Ejecuciones"), (secret_key.as_str(), "x")]);
        assert!(
            matches!(&refused, Err(LanguagePackRefusal::SecretFound { location, .. })
                if location == "key #2"),
            "{refused:?}"
        );
        assert!(matches!(
            check_language_pack_file_size(LANGUAGE_PACK_FILE_MAX_BYTES + 1),
            Err(LanguagePackRefusal::PackFileTooLarge { .. })
        ));
        assert_eq!(
            check_language_pack_file_size(LANGUAGE_PACK_FILE_MAX_BYTES),
            Ok(())
        );
        assert!(matches!(
            check_language_pack_sizes(PACK_MANIFEST_MAX_BYTES + 1, 0),
            Err(LanguagePackRefusal::ManifestTooLarge { .. })
        ));
        assert!(matches!(
            check_language_pack_sizes(1, LANGUAGE_CATALOG_MAX_BYTES + 1),
            Err(LanguagePackRefusal::CatalogTooLarge { .. })
        ));
        assert_eq!(
            check_language_pack_sizes(PACK_MANIFEST_MAX_BYTES, LANGUAGE_CATALOG_MAX_BYTES),
            Ok(())
        );
    }

    #[test]
    fn a_notice_hash_changes_with_anything_the_user_was_shown() {
        let m = manifest();
        let c = catalog(&[("a.title", "Ejecuciones")]);
        let notice = language_pack_notice(&m, &c);
        assert!(!notice.reviewed_by_prometheon);
        assert_eq!(notice.author, "Ada");
        assert_eq!(notice, language_pack_notice(&m, &c));
        let other_text = catalog(&[("a.title", "Corridas")]);
        assert_ne!(
            notice.notice_hash,
            language_pack_notice(&m, &other_text).notice_hash
        );
        let other_author = LanguagePackManifest {
            author: "Bob".to_owned(),
            ..manifest()
        };
        assert_ne!(
            notice.notice_hash,
            language_pack_notice(&other_author, &c).notice_hash
        );
        assert_ne!(
            language_catalog_hash(&c),
            language_catalog_hash(&other_text)
        );
    }

    #[test]
    fn what_is_installed_is_what_was_checked_never_the_source_bytes() -> Result<(), String> {
        let secret = format!("sk-ant-api03-{}", "A".repeat(40));
        // The source hides a credential twice: in a manifest field the core does not know, and
        // in the first of two equal keys, which a JSON reader drops.
        let source = format!(
            r#"{{ "manifest": {{ "schema_version": 1, "language": "es", "name": "Español",
                   "version": "1.2.0", "author": "Ada", "core": {{ "min": "0.1.0" }},
                   "catalog": "catalog.json", "note": "{secret}" }},
                 "catalog": {{ "a.title": "{secret}", "a.title": "Ejecuciones" }} }}"#
        );
        // The daemon's reader refuses the pack for the key named twice.
        assert_eq!(
            read_language_pack_json::<LanguagePackFile>(source.as_bytes(), "es.json"),
            Err(LanguagePackRefusal::Unreadable {
                detail: "es.json names one key twice in an object.".to_owned()
            })
        );
        // Read by a plain reader, what is installed is still only what was checked.
        let pack: LanguagePackFile = serde_json::from_str(&source).map_err(|e| e.to_string())?;
        let english = catalog(&[("a.title", "Runs")]);
        assert_eq!(validate_language_manifest(&pack.manifest), Ok(()));
        assert_eq!(
            check_language_catalog(&english, &pack.catalog).map(|r| r.translated),
            Ok(1)
        );
        let files = language_pack_install_files(&pack.manifest, &pack.catalog)
            .map_err(|e| format!("{e:?}"))?;
        for bytes in [&files.manifest_json, &files.catalog_json] {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains("sk-ant"), "{text}");
            assert!(!text.contains("note"), "{text}");
        }
        // The installed files read back as the checked pack, with the hashes the user confirmed
        // and the record keeps.
        let manifest: LanguagePackManifest =
            serde_json::from_slice(&files.manifest_json).map_err(|e| e.to_string())?;
        let installed: LanguageCatalog =
            serde_json::from_slice(&files.catalog_json).map_err(|e| e.to_string())?;
        assert_eq!(manifest, pack.manifest);
        assert_eq!(installed, catalog(&[("a.title", "Ejecuciones")]));
        assert_eq!(files.content_hash, language_catalog_hash(&installed));
        assert_eq!(
            language_pack_notice(&manifest, &installed).notice_hash,
            language_pack_notice(&pack.manifest, &pack.catalog).notice_hash
        );
        Ok(())
    }
}

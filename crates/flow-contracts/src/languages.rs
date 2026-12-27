//! Language packs (D-092): a language other than English is an installable data pack.
//!
//! A pack is two JSON files and never code: the manifest ([`LANGUAGE_MANIFEST_FILE`]) and one
//! catalog, a flat map from message key to translated text with the same keys as the English
//! catalog the core ships (`definitions/languages/en.json`, generated from
//! `packages/ui/src/i18n/en.ts`). English stays built into the core; a key a pack does not hold,
//! or holds in a form the core cannot use, is shown in English.
//!
//! Where it lives: an installed pack is app-level configuration, in
//! `{FLOW_DATA_DIR}/languages/<tag>/` (the manifest, the catalog and the install record). The
//! core finds packs only there: it never reads a sibling folder, a plugin folder or the network.
//!
//! A pack is written by its author, not by Prometheon, and nobody reviews it: install shows a
//! [`LanguagePackNotice`] first and writes nothing until the user confirms its hash.
//!
//! What an install writes is what was checked, never the bytes of the source: the core writes
//! the manifest and the catalog again from their parsed, checked form
//! (`flow_engine::language_pack_install_files`). So a field the core does not know, the first
//! of two equal keys, a comment-like key and the source's own layout are not installed, and
//! the notice hash, the secret scan and the installed files all speak of the same content.
//!
//! The saved choice is `LocalePreferences::language`, a [`LanguageTag`]. A tag whose pack is
//! missing or cannot be used shows English and the setting is kept: installing the pack later
//! brings the language back without asking again.
//!
//! Shared with the other pack kinds (`crate::extensions`): the core range, the compatibility
//! states, the install record and the manifest caps.
//!
//! Types only: no logic, no I/O. The pure checks live in `flow-engine` (`language_pack`).
//!
//! Routes (docs/LANGUAGES.md):
//! - `GET /api/languages`: a [`LanguagesListResponse`]. A read: it changes nothing.
//! - `POST /api/languages/preview` with a [`LanguagePackSource`]: a [`LanguagePackPreview`].
//!   Nothing is written. A pack for a newer core is previewed, with
//!   `compatibility.status = "needs_newer_core"`, so the user reads which core it needs; every
//!   other problem of [`LanguagePackRefusal`] refuses the preview too.
//! - `POST /api/languages` with an [`InstallLanguagePackRequest`]: 201 and the
//!   [`InstalledLanguagePack`]. A pack for a newer core is refused here (`needs_newer_core`).
//!   The route takes a body of [`LANGUAGE_PACK_FILE_MAX_BYTES`].
//! - `GET /api/languages/{tag}`: the [`InstalledLanguagePack`].
//! - `GET /api/languages/{tag}/catalog`: a [`LanguageCatalogResponse`], only the messages the
//!   core can use.
//! - `DELETE /api/languages/{tag}`: 204. The app falls back to English.
//!
//! Every refusal is the one error envelope with [`crate::ApiErrorEnvelope::language_refusal`].

use std::{collections::BTreeMap, fmt, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    Blake3Hash, ExtensionCompatibility, ExtensionCoreRange, PackInstallRecord, impl_branded_id,
};

/// The pack format this core reads. Raised only on a breaking change of the format.
pub const LANGUAGE_PACK_SCHEMA_VERSION: u32 = 1;
/// The manifest's file name, at the root of a pack folder.
pub const LANGUAGE_MANIFEST_FILE: &str = "prometheon-language.json";
/// The catalog's usual file name; the manifest names the real one.
pub const LANGUAGE_DEFAULT_CATALOG_FILE: &str = "catalog.json";
/// The folder of installed packs inside the app's data folder.
pub const LANGUAGE_PACKS_DIR: &str = "languages";
/// The language built into the core. No pack may take this tag.
pub const BUILTIN_LANGUAGE_TAG: &str = "en";
/// The built-in language named in itself.
pub const BUILTIN_LANGUAGE_NAME: &str = "English";

/// The most bytes of a catalog file (the English catalog is about a third of a MiB).
pub const LANGUAGE_CATALOG_MAX_BYTES: usize = 2 * 1024 * 1024;
/// The most keys a catalog may hold.
pub const LANGUAGE_CATALOG_MAX_KEYS: usize = 20_000;
/// The most characters of one message key.
pub const LANGUAGE_KEY_MAX_CHARS: usize = 120;
/// The most characters of one translated message.
pub const LANGUAGE_MESSAGE_MAX_CHARS: usize = 4_000;
/// The most bytes of a single-file pack (the manifest, the catalog and the JSON around them).
pub const LANGUAGE_PACK_FILE_MAX_BYTES: usize = 3 * 1024 * 1024;
/// The most packs installed at once.
pub const LANGUAGE_PACKS_MAX_INSTALLED: usize = 64;
/// The most keys each list of a [`LanguagePackReport`] names; its counts are always whole.
pub const LANGUAGE_REPORT_MAX_LISTED: usize = 200;

/// A language tag in the BCP 47 subset the core accepts, in its canonical case:
/// `language[-Script][-REGION]`, such as `es`, `pt-BR`, `es-419` or `zh-Hans-CN`. It is also the
/// pack's folder name, so the pure check (`flow_engine::is_safe_language_tag`) allows nothing
/// else, and refuses the four language codes that are device names on Windows when they stand
/// alone (`con`, `prn`, `aux`, `nul`): such a pack names its region or script (`nul-ID`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LanguageTag(pub String);
impl_branded_id!(LanguageTag);

/// `prometheon-language.json`: what a pack is and who wrote it. A field this core does not
/// know is read past and is not installed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LanguagePackManifest {
    /// [`LANGUAGE_PACK_SCHEMA_VERSION`].
    pub schema_version: u32,
    pub language: LanguageTag,
    /// The language named in itself ("Español"), as the language picker shows it.
    pub name: String,
    /// The language named in English ("Spanish"), for lists an English reader scans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub english_name: Option<String>,
    /// The pack's own version, `MAJOR.MINOR.PATCH`.
    pub version: String,
    /// Who translated it. Shown in the notice before install: the pack is theirs, not
    /// Prometheon's.
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// An SPDX license identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// A core newer than `max` still uses the pack: text added since shows in English.
    pub core: ExtensionCoreRange,
    /// The catalog's file name beside the manifest: a plain `.json` file name, no folder
    /// (`flow_engine::is_safe_pack_file_name`). Not the manifest's name, not the install
    /// record's, in any letter case, and no device name of Windows.
    pub catalog: String,
}

/// A catalog: message key to text. A pack's catalog and the core's English export have this one
/// shape, so a translator starts from a copy of `en.json`.
///
/// `{name}` in a message marks a value filled in at use; a translation must hold exactly the
/// placeholders of the English message. Of two equal keys in a file the last one counts, and
/// only it is checked, hashed and installed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct LanguageCatalog(pub BTreeMap<String, String>);

/// A whole pack in one JSON file (`<tag>.prometheon-language-pack.json`): what a user picks when
/// a pack is passed around as a single file, and what an install sends inline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LanguagePackFile {
    pub manifest: LanguagePackManifest,
    pub catalog: LanguageCatalog,
}

/// Where a pack to preview or install comes from. Always something the user picked: there is no
/// catalog of packs and nothing is fetched. A path is absolute; a relative one is refused as
/// `unreadable`, because the daemon's own folder means nothing to the user. No zip and no tar:
/// a pack passed around as one file is the single-file form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LanguagePackSource {
    /// A folder on this computer holding the manifest and its catalog.
    Folder { path: PathBuf },
    /// A single-file pack on this computer, of [`LANGUAGE_PACK_FILE_MAX_BYTES`] at most.
    File { path: PathBuf },
    /// A single-file pack the app read itself (a file picked in the browser).
    Inline { pack: Box<LanguagePackFile> },
}

/// A translation whose `{placeholders}` are not those of the English message. It is never
/// served: the message shows in English.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LanguagePlaceholderMismatch {
    pub key: String,
    /// The English message's placeholder names, sorted, repeats kept.
    pub expected: Vec<String>,
    pub found: Vec<String>,
}

/// How a catalog compares with the English catalog of this core. Nothing here refuses a pack:
/// every key listed simply falls back to English or is ignored. Each list names at most
/// [`LANGUAGE_REPORT_MAX_LISTED`] keys, in key order; the counts are whole.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LanguagePackReport {
    /// Keys of the English catalog.
    pub english_keys: u32,
    /// Keys the pack translates in a form the core uses.
    pub translated: u32,
    /// English keys the pack does not hold, or holds blank: shown in English.
    pub missing: u32,
    pub missing_keys: Vec<String>,
    /// Keys of the pack the English catalog does not have: reported and ignored.
    pub unknown: u32,
    pub unknown_keys: Vec<String>,
    /// Translations left out because their placeholders differ: shown in English.
    pub mismatched: u32,
    pub placeholder_mismatches: Vec<LanguagePlaceholderMismatch>,
}

/// Why a pack is refused. Nothing is written when one is answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum LanguagePackRefusal {
    /// The source cannot be read as a pack: a missing file, a link, a path that is not
    /// absolute, something that is not JSON. `detail` never quotes the file's content.
    Unreadable {
        detail: String,
    },
    /// The tag is not `language[-Script][-REGION]` in canonical case, or it is a device name of
    /// Windows.
    UnsafeTag {
        tag: String,
    },
    /// A pack may not replace the built-in language.
    BuiltinLanguage,
    UnsupportedSchemaVersion {
        schema_version: u32,
    },
    /// A manifest field is missing, too long or not in its form; `field` names it.
    InvalidManifest {
        field: String,
        reason: String,
    },
    NeedsNewerCore {
        core: String,
        min: String,
    },
    ManifestTooLarge {
        bytes: u32,
        max: u32,
    },
    CatalogTooLarge {
        bytes: u32,
        max: u32,
    },
    /// A single-file pack over [`LANGUAGE_PACK_FILE_MAX_BYTES`].
    PackFileTooLarge {
        bytes: u32,
        max: u32,
    },
    TooManyKeys {
        keys: u32,
        max: u32,
    },
    /// A key is empty, too long or holds a character outside `A-Z a-z 0-9 . _ -`.
    InvalidKey {
        key: String,
    },
    MessageTooLong {
        key: String,
        max: u32,
    },
    /// A message holds a control character other than a line break or a tab.
    ControlCharacter {
        key: String,
    },
    /// No key of the pack is one the core can use.
    NothingToUse,
    /// A manifest field, a message or a message key looks like a credential
    /// (`definitions/secret-patterns.json`). `location` is the manifest field or the message
    /// key; for a key that itself looks like one it is `key #<n>`, the key's place in key
    /// order, so that the refusal never repeats it.
    SecretFound {
        location: String,
        pattern_id: String,
    },
    /// The install did not confirm the notice, or the pack changed since the notice was shown.
    NoticeNotConfirmed,
    /// A pack with this tag is installed; send `replace` to put this one in its place.
    AlreadyInstalled {
        language: LanguageTag,
    },
    NotInstalled {
        language: LanguageTag,
    },
    TooManyPacks {
        max: u32,
    },
}

/// What the user reads and confirms before a pack is installed. A pack is data, so the notice
/// is short: who translated it, and that Prometheon did not review it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LanguagePackNotice {
    pub language: LanguageTag,
    pub name: String,
    pub version: String,
    /// The pack's author as its manifest states it. Not checked by anyone.
    pub author: String,
    /// Always false: no one at Prometheon reviews a pack's text.
    pub reviewed_by_prometheon: bool,
    /// Covers the manifest and the catalog: an install confirms exactly this content.
    pub notice_hash: Blake3Hash,
}

/// What installing a pack would bring, shown before the user confirms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LanguagePackPreview {
    pub manifest: LanguagePackManifest,
    pub compatibility: ExtensionCompatibility,
    pub report: LanguagePackReport,
    pub notice: LanguagePackNotice,
    /// The installed pack with this tag that the install would replace, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces_version: Option<String>,
    /// The installed pack with this tag is exactly this content: the notice worked out from
    /// the installed files, not from their record, has this notice's hash. Installing it again
    /// would change nothing. An install damaged by hand is therefore never `unchanged`, and a
    /// second install repairs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchanged: bool,
}

/// Installs a pack the user confirmed. Refused with `NoticeNotConfirmed` when the pack no longer
/// has the hash of the notice the user saw.
///
/// Everything the request needs comes from the preview, so a client without a screen (a
/// developer's own script) can install too: preview the source, send the same source back with
/// `notice.notice_hash`, and set `replace` when the preview names a `replaces_version`.
/// Installing content that is already installed changes nothing and answers the installed pack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstallLanguagePackRequest {
    pub source: LanguagePackSource,
    pub confirmed_notice_hash: Blake3Hash,
    /// Put this pack in the place of an installed one with the same tag.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
}

/// One installed pack, as the list shows it. The report is computed on every read against this
/// core's English catalog, so it is right after a core update too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstalledLanguagePack {
    pub manifest: LanguagePackManifest,
    pub compatibility: ExtensionCompatibility,
    pub report: LanguagePackReport,
    /// `content_hash` is `flow_engine::language_catalog_hash` of the installed catalog.
    pub record: PackInstallRecord,
    /// Why the pack cannot be used although it is installed (its files were changed by hand and
    /// no longer pass the checks), in one sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable_reason: Option<String>,
}

/// The language built into the core.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuiltinLanguage {
    pub language: LanguageTag,
    pub name: String,
    pub keys: u32,
}

/// `GET /api/languages`: English, then the installed packs by tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LanguagesListResponse {
    /// This core's version, the one a pack's `core` range is read against.
    pub core_version: String,
    pub builtin: BuiltinLanguage,
    pub installed: Vec<InstalledLanguagePack>,
}

/// `GET /api/languages/{tag}/catalog`: the messages of a pack the core can use. Unknown keys,
/// blank messages and messages with other placeholders are left out, so the app merges this
/// over English and every gap reads in English.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LanguageCatalogResponse {
    pub language: LanguageTag,
    pub name: String,
    pub version: String,
    /// The hash of `messages`, which is not the installed catalog's (`record.content_hash`):
    /// it also changes when a core update changes which messages are served. The app keeps its
    /// first-paint copy under this hash.
    pub messages_hash: Blake3Hash,
    pub messages: LanguageCatalog,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn round_trip<T: Serialize + for<'de> Deserialize<'de>>(input: &Value) -> Option<Value> {
        let parsed: T = serde_json::from_value(input.clone()).ok()?;
        serde_json::to_value(parsed).ok()
    }

    #[test]
    fn pack_files_and_route_shapes_round_trip() {
        let manifest = json!({
            "schema_version": 1, "language": "es", "name": "Español", "english_name": "Spanish",
            "version": "1.0.0", "author": "Ada", "license": "MIT",
            "core": { "min": "0.1.0" }, "catalog": "catalog.json"
        });
        let catalog =
            json!({ "language.label": "Idioma", "language.changed": "Ahora en {language}." });
        let pack = json!({ "manifest": manifest, "catalog": catalog });
        let install = json!({ "source": { "kind": "inline", "pack": pack },
                              "confirmed_notice_hash": "h" });
        let preview = json!({
            "manifest": manifest, "compatibility": { "status": "compatible" },
            "report": { "english_keys": 2, "translated": 2, "missing": 0, "missing_keys": [],
                        "unknown": 0, "unknown_keys": [], "mismatched": 0,
                        "placeholder_mismatches": [] },
            "notice": { "language": "es", "name": "Español", "version": "1.0.0", "author": "Ada",
                        "reviewed_by_prometheon": false, "notice_hash": "h" },
            "replaces_version": "1.0.0", "unchanged": true
        });
        assert_eq!(round_trip::<LanguagePackPreview>(&preview), Some(preview));
        let folder = json!({ "source": { "kind": "folder", "path": "/packs/es" },
                             "confirmed_notice_hash": "h", "replace": true });
        let report = json!({
            "english_keys": 3, "translated": 1, "missing": 1, "missing_keys": ["a"],
            "unknown": 1, "unknown_keys": ["z"], "mismatched": 1,
            "placeholder_mismatches": [{ "key": "b", "expected": ["n"], "found": [] }]
        });
        let installed = json!({
            "manifest": manifest, "compatibility": { "status": "outdated", "core": "0.3.0", "max": "0.2.0" },
            "report": report,
            "record": { "installed_at_utc_ms": 1, "confirmed_notice_hash": "h", "content_hash": "c" }
        });
        assert_eq!(
            round_trip::<LanguagePackManifest>(&manifest),
            Some(manifest)
        );
        assert_eq!(round_trip::<LanguageCatalog>(&catalog), Some(catalog));
        assert_eq!(round_trip::<LanguagePackFile>(&pack), Some(pack));
        for request in [install, folder] {
            assert_eq!(
                round_trip::<InstallLanguagePackRequest>(&request),
                Some(request)
            );
        }
        assert_eq!(
            round_trip::<InstalledLanguagePack>(&installed),
            Some(installed)
        );
        let served = json!({ "language": "es", "name": "Español", "version": "1.0.0",
                             "messages_hash": "m", "messages": { "language.label": "Idioma" } });
        assert_eq!(round_trip::<LanguageCatalogResponse>(&served), Some(served));
        for refusal in [
            json!({ "code": "secret_found", "location": "language.label", "pattern_id": "sk-*" }),
            json!({ "code": "builtin_language" }),
            json!({ "code": "already_installed", "language": "es" }),
            json!({ "code": "pack_file_too_large", "bytes": 4, "max": 3 }),
        ] {
            assert_eq!(round_trip::<LanguagePackRefusal>(&refusal), Some(refusal));
        }
    }
}

//! Pure checks every pack kind shares (D-091): the core range, a pack's file names, the texts of
//! its manifest and the hash of the notice the user confirms.
//!
//! A language pack uses them today (`language_pack`); a theme pack will. What is kept here
//! speaks of no kind: each kind turns a problem found here into its own refusal.
//!
//! No I/O.

use flow_contracts::{
    Blake3Hash, ExtensionCompatibility, ExtensionCoreRange, PACK_FILE_NAME_MAX_CHARS,
    PACK_INSTALL_RECORD_FILE, PACK_MANIFEST_TEXT_MAX_CHARS, PACK_RESERVED_FILE_PREFIX,
};

use crate::flow_portability::collect_secret_pattern_hits;

/// `MAJOR.MINOR.PATCH` as numbers; anything else (a pre-release, a missing part) is `None`.
/// What a manifest writes must have this exact form.
#[must_use]
pub fn parse_core_version(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.');
    let mut next = || -> Option<u32> {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// The running core's version as numbers. A pre-release or build suffix is cut first
/// (`0.3.0-rc.1` and `0.3.0+42` read as `0.3.0`), so a core between releases is still held to
/// an extension's range.
#[must_use]
pub fn parse_running_core_version(version: &str) -> Option<(u32, u32, u32)> {
    let release = version.split(['-', '+']).next().unwrap_or(version);
    parse_core_version(release)
}

/// Whether this core can use an extension, from its format version and its core range.
///
/// `supported_schema_version` is the format this core reads for that kind. A range end that
/// cannot be read is not held against the extension here: each kind's manifest check refuses
/// it. A core version that cannot be read even without its suffix counts as compatible.
#[must_use]
pub fn extension_compatibility(
    schema_version: u32,
    supported_schema_version: u32,
    range: &ExtensionCoreRange,
    core_version: &str,
) -> ExtensionCompatibility {
    if schema_version != supported_schema_version {
        return ExtensionCompatibility::UnsupportedSchemaVersion { schema_version };
    }
    let Some(core) = parse_running_core_version(core_version) else {
        return ExtensionCompatibility::Compatible;
    };
    if parse_core_version(&range.min).is_some_and(|min| core < min) {
        return ExtensionCompatibility::NeedsNewerCore {
            core: core_version.to_owned(),
            min: range.min.clone(),
        };
    }
    if let Some(max) = &range.max
        && parse_core_version(max).is_some_and(|parsed| core > parsed)
    {
        return ExtensionCompatibility::Outdated {
            core: core_version.to_owned(),
            max: max.clone(),
        };
    }
    ExtensionCompatibility::Compatible
}

/// Whether `name` is a device name of Windows, where a file or a folder named so is not an
/// ordinary one: `con`, `prn`, `aux`, `nul`, `com0` to `com9` and `lpt0` to `lpt9`, in any
/// letter case, alone or before the first dot (`nul`, `NUL.json`, `aux.tar.gz`).
#[must_use]
pub fn is_windows_device_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name);
    let base = base.to_ascii_lowercase();
    if matches!(base.as_str(), "con" | "prn" | "aux" | "nul") {
        return true;
    }
    base.strip_prefix("com")
        .or_else(|| base.strip_prefix("lpt"))
        .is_some_and(|rest| rest.len() == 1 && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `name` is a plain file name with the extension `extension` (written without its
/// dot: `json`, `css`) that a pack's manifest may name beside itself.
///
/// Refused: a folder, a dot at the start, `..`, a character outside `A-Z a-z 0-9 . _ -`, a
/// name over [`PACK_FILE_NAME_MAX_CHARS`], a device name of Windows, and the names the core
/// keeps for itself in a pack's folder, in any letter case because macOS and Windows fold it:
/// the install record ([`PACK_INSTALL_RECORD_FILE`]) and every manifest name (anything that
/// starts with [`PACK_RESERVED_FILE_PREFIX`]).
#[must_use]
pub fn is_safe_pack_file_name(name: &str, extension: &str) -> bool {
    let Some(stem) = name
        .strip_suffix(extension)
        .and_then(|rest| rest.strip_suffix('.'))
    else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    !stem.is_empty()
        && !extension.is_empty()
        && name.len() <= PACK_FILE_NAME_MAX_CHARS
        && !stem.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && lower != PACK_INSTALL_RECORD_FILE
        && !lower.starts_with(PACK_RESERVED_FILE_PREFIX)
        && !is_windows_device_name(name)
}

/// What is wrong with a text of a pack's manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackTextProblem {
    Empty,
    /// Over [`PACK_MANIFEST_TEXT_MAX_CHARS`].
    TooLong,
    /// A control character, or one that reorders or hides text ([`is_hidden_text_char`]).
    ControlCharacter,
    /// It looks like a credential (`definitions/secret-patterns.json`).
    Secret {
        pattern_id: String,
    },
}

impl PackTextProblem {
    /// One sentence for a refusal's `reason`. `Secret` has its own refusal in every kind and
    /// is never worded with the text.
    #[must_use]
    pub const fn sentence(&self) -> &'static str {
        match self {
            Self::Empty => "It is empty.",
            Self::TooLong => "It is too long.",
            Self::ControlCharacter => "It holds a control character.",
            Self::Secret { .. } => "It looks like a credential.",
        }
    }
}

/// Whether `c` changes how the text around it reads without being seen: the bidi controls
/// (which can make an author read as someone else), the line and paragraph separators, the
/// zero-width space, word joiner and invisible operators, the byte order mark, the interlinear
/// annotation marks and the tag characters. The zero-width non-joiner and joiner stay allowed:
/// Persian, the Indic scripts and emoji need them, and they reorder nothing.
#[must_use]
pub const fn is_hidden_text_char(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// Checks one text of a pack's manifest that the user will read (a name, an author, a version,
/// a homepage, a license): not blank, [`PACK_MANIFEST_TEXT_MAX_CHARS`] at most, no control
/// character, nothing that reorders or hides text ([`is_hidden_text_char`]) and nothing that
/// looks like a credential.
///
/// # Errors
/// The first [`PackTextProblem`] the text has.
pub fn check_pack_manifest_text(text: &str) -> Result<(), PackTextProblem> {
    if text.trim().is_empty() {
        return Err(PackTextProblem::Empty);
    }
    if text.chars().count() > PACK_MANIFEST_TEXT_MAX_CHARS {
        return Err(PackTextProblem::TooLong);
    }
    if text
        .chars()
        .any(|c| c.is_control() || is_hidden_text_char(c))
    {
        return Err(PackTextProblem::ControlCharacter);
    }
    match collect_secret_pattern_hits(text).into_iter().next() {
        Some(pattern_id) => Err(PackTextProblem::Secret { pattern_id }),
        None => Ok(()),
    }
}

/// The hash of a pack's notice: BLAKE3 over a domain that names the kind
/// (`prometheon.<kind>-pack-notice.v1`) and each part with its length before it, so no two
/// lists of parts and no two kinds hash alike.
#[must_use]
pub fn pack_notice_hash(domain: &[u8], parts: &[&[u8]]) -> Blake3Hash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    for part in parts {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    Blake3Hash::new(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(min: &str, max: Option<&str>) -> ExtensionCoreRange {
        ExtensionCoreRange {
            min: min.to_owned(),
            max: max.map(str::to_owned),
        }
    }

    #[test]
    fn the_core_range_decides_between_usable_outdated_and_too_new() {
        let written_for = range("0.1.0", Some("0.2.0"));
        let at = |core: &str| extension_compatibility(1, 1, &written_for, core);
        assert_eq!(at("0.1.0"), ExtensionCompatibility::Compatible);
        assert_eq!(at("0.2.0"), ExtensionCompatibility::Compatible);
        assert_eq!(
            at("0.10.0"),
            ExtensionCompatibility::Outdated {
                core: "0.10.0".to_owned(),
                max: "0.2.0".to_owned()
            }
        );
        assert_eq!(
            at("0.0.9"),
            ExtensionCompatibility::NeedsNewerCore {
                core: "0.0.9".to_owned(),
                min: "0.1.0".to_owned()
            }
        );
        assert_eq!(
            extension_compatibility(2, 1, &written_for, "0.1.0"),
            ExtensionCompatibility::UnsupportedSchemaVersion { schema_version: 2 }
        );
    }

    #[test]
    fn a_core_between_releases_is_still_held_to_the_range() {
        let needs_next = range("0.3.0", None);
        assert_eq!(
            extension_compatibility(1, 1, &needs_next, "0.2.0-rc.1"),
            ExtensionCompatibility::NeedsNewerCore {
                core: "0.2.0-rc.1".to_owned(),
                min: "0.3.0".to_owned()
            }
        );
        assert_eq!(
            extension_compatibility(1, 1, &needs_next, "0.3.0+build.7"),
            ExtensionCompatibility::Compatible
        );
        // A manifest still writes plain MAJOR.MINOR.PATCH.
        assert_eq!(parse_core_version("0.3.0-rc.1"), None);
        assert_eq!(parse_running_core_version("0.3.0-rc.1"), Some((0, 3, 0)));
        assert_eq!(parse_running_core_version("next"), None);
    }

    #[test]
    fn a_pack_file_name_is_plain_and_never_one_the_core_keeps() {
        for (name, extension) in [
            ("catalog.json", "json"),
            ("es-419.catalog.json", "json"),
            ("theme.json", "json"),
            ("raw.css", "css"),
            ("console.json", "json"),
            ("com10.json", "json"),
        ] {
            assert!(is_safe_pack_file_name(name, extension), "{name}");
        }
        for (name, extension) in [
            ("../catalog.json", "json"),
            ("sub/catalog.json", "json"),
            ("sub\\catalog.json", "json"),
            (".json", "json"),
            (".hidden.json", "json"),
            ("a..json", "json"),
            ("catalog.txt", "json"),
            ("catalogjson", "json"),
            ("raw.css", "json"),
            ("catalog.json", ""),
            ("cátalog.json", "json"),
            // The core's own files in a pack's folder, in any case.
            ("install.json", "json"),
            ("Install.JSON", "JSON"),
            ("INSTALL.json", "json"),
            ("prometheon-language.json", "json"),
            ("Prometheon-Language.json", "json"),
            ("prometheon-theme.json", "json"),
            // Device names of Windows.
            ("nul.json", "json"),
            ("CON.json", "json"),
            ("aux.catalog.json", "json"),
            ("com1.json", "json"),
            ("LPT9.css", "css"),
        ] {
            assert!(!is_safe_pack_file_name(name, extension), "{name}");
        }
        let long = format!("{}.json", "a".repeat(PACK_FILE_NAME_MAX_CHARS));
        assert!(!is_safe_pack_file_name(&long, "json"));
    }

    #[test]
    fn a_manifest_text_is_short_plain_and_no_credential() {
        assert_eq!(check_pack_manifest_text("Ada Lovelace"), Ok(()));
        assert_eq!(check_pack_manifest_text("  "), Err(PackTextProblem::Empty));
        assert_eq!(
            check_pack_manifest_text(&"x".repeat(PACK_MANIFEST_TEXT_MAX_CHARS + 1)),
            Err(PackTextProblem::TooLong)
        );
        assert_eq!(
            check_pack_manifest_text("Ada\u{7}"),
            Err(PackTextProblem::ControlCharacter)
        );
        let secret = format!("sk-ant-api03-{}", "A".repeat(40));
        assert!(matches!(
            check_pack_manifest_text(&secret),
            Err(PackTextProblem::Secret { .. })
        ));
        // What reorders or hides text is refused like a control character.
        for hidden in [
            "Prometheon\u{202E} nhoJ\u{202C}",
            "Notes\u{2028}Official by Prometheon",
            "exa\u{200B}mple.org",
            "x\u{2066}y\u{2069}",
            "\u{FEFF}Ada",
            "Ada\u{E0041}",
        ] {
            assert_eq!(
                check_pack_manifest_text(hidden),
                Err(PackTextProblem::ControlCharacter),
                "{}",
                hidden.escape_unicode()
            );
        }
        // Joiners that scripts and emoji need are not hidden text.
        for written in [
            "می\u{200C}خواهم",
            "\u{1F469}\u{200D}\u{1F4BB} Ada",
            "Español",
        ] {
            assert_eq!(check_pack_manifest_text(written), Ok(()), "{written}");
        }
    }

    #[test]
    fn a_language_pack_and_a_plugin_notice_refuse_hidden_text_alike() {
        use flow_contracts::{LanguagePackManifest, LanguagePackRefusal};
        let pack = |author: &str| -> Result<(), LanguagePackRefusal> {
            let manifest: LanguagePackManifest = serde_json::from_value(serde_json::json!({
                "schema_version": 1, "language": "es", "name": "Español", "version": "1.0.0",
                "author": author, "core": { "min": "0.1.0" }, "catalog": "catalog.json"
            }))
            .map_err(|e| LanguagePackRefusal::InvalidManifest {
                field: "test".to_owned(),
                reason: e.to_string(),
            })?;
            crate::language_pack::validate_language_manifest(&manifest)
        };
        assert_eq!(pack("Ada"), Ok(()));
        assert!(matches!(
            pack("Ada\u{202E}"),
            Err(LanguagePackRefusal::InvalidManifest { field, .. }) if field == "author"
        ));
        let plugin = |author: &str| {
            let manifest: Result<flow_contracts::PrometheonPluginManifest, _> =
                serde_json::from_value(serde_json::json!({
                    "schema_version": 2, "plugin_id": "p", "name": "P", "version": "1.0.0",
                    "description": "D", "capabilities": [], "env_names": [],
                    "settings_schema": [], "author": author
                }));
            manifest.map(|m| crate::plugin_notice_text_problem(&m).map(|(field, _)| field))
        };
        assert!(matches!(plugin("Ada"), Ok(None)));
        assert!(matches!(plugin("Ada\u{2067}"), Ok(Some("author"))));
    }

    #[test]
    fn a_notice_hash_tells_kinds_and_part_boundaries_apart() {
        let hash = pack_notice_hash(b"prometheon.language-pack-notice.v1", &[b"ab", b"c"]);
        assert_eq!(
            hash,
            pack_notice_hash(b"prometheon.language-pack-notice.v1", &[b"ab", b"c"])
        );
        assert_ne!(
            hash,
            pack_notice_hash(b"prometheon.language-pack-notice.v1", &[b"a", b"bc"])
        );
        assert_ne!(
            hash,
            pack_notice_hash(b"prometheon.theme-pack-notice.v1", &[b"ab", b"c"])
        );
    }
}

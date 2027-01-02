//! The manifest: its format, texts, files and list of assets.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    ExtensionCoreRange, PACK_MANIFEST_TEXT_MAX_CHARS, THEME_MANIFEST_FILE, THEME_PACK_ID_MAX_CHARS,
    THEME_PACK_ID_MIN_CHARS, THEME_PACK_SCHEMA_VERSION, ThemeAssetKind, ThemeBadAssetCause,
    ThemePackAsset, ThemePackManifest, ThemePackMode, ThemePackRefusal, ThemePackTouch,
    ThemeSizeUnit,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::extension_pack::{
    NOT_A_VERSION, PackTextProblem, check_pack_core_range, check_pack_text, is_safe_pack_file_name,
    is_windows_device_name, parse_core_version, parse_pack_json, parse_running_core_version,
};
use crate::theme_contract::ThemeContract;

use super::pattern::Pattern;
use super::{
    At, Notes, R, ThemeCheckContext, ThemePackEntry, is_pack_name, manifest_invalid, secret_in,
    too_large, unreadable,
};

/// The fields a manifest has, each with whether it is required and how its JSON is read.
/// Whether a JSON value reads as the type of one manifest field.
pub(super) type FieldReader = fn(&Value) -> bool;

pub(super) const MANIFEST_FIELDS: [(&str, bool, FieldReader); 19] = [
    ("schema_version", true, reads_as::<u32>),
    ("id", true, reads_as::<String>),
    ("name", true, reads_as::<String>),
    ("description", false, reads_as::<String>),
    ("version", true, reads_as::<String>),
    ("author", true, reads_as::<String>),
    ("homepage", false, reads_as::<String>),
    ("license", false, reads_as::<String>),
    ("core", true, reads_as::<ExtensionCoreRange>),
    ("contract", true, reads_as::<u32>),
    ("modes", true, reads_as::<Vec<ThemePackMode>>),
    ("theme", true, reads_as::<String>),
    ("icons", false, reads_as::<String>),
    ("vectors", false, reads_as::<String>),
    ("raw_css", false, reads_as::<String>),
    ("touches", true, reads_as::<Vec<ThemePackTouch>>),
    ("assets", false, reads_as::<Vec<ThemePackAsset>>),
    ("preview", false, reads_as::<String>),
    ("app_icon", false, reads_as::<String>),
];

pub(super) fn reads_as<T: DeserializeOwned>(value: &Value) -> bool {
    serde_json::from_value::<T>(value.clone()).is_ok()
}

/// Unicode general category Cf (bidirectional controls, zero-width characters, tag characters,
/// BOM) plus line/paragraph separators: invisible or reordering characters that could spoof a
/// theme's name, author or other text shown in the consent notice.
pub(super) fn is_bidi_or_format(c: char) -> bool {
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
}

pub(super) fn manifest_text(c: &ThemeContract, field: &str, text: &str) -> R<()> {
    check_pack_text(text, text_cap(c, field)).map_err(|problem| match problem {
        PackTextProblem::Secret { pattern_id } => ThemePackRefusal::SecretFound {
            location: field.to_owned(),
            pattern_id,
        },
        PackTextProblem::Empty | PackTextProblem::TooLong | PackTextProblem::ControlCharacter => {
            manifest_invalid(field, problem.sentence())
        }
    })?;
    if text.chars().any(is_bidi_or_format) {
        return Err(manifest_invalid(
            field,
            "It holds a hidden or bidirectional format character.",
        ));
    }
    Ok(())
}

/// The core's own rule for the folder a pack is installed in: `^[a-z][a-z0-9_-]{1,39}$`, and
/// not a device name of Windows. It stays under the contract's grammar ([`is_pack_id`]) as the
/// bounds of the value parsers stay under its values: a contract narrows an id, never widens it.
pub(super) fn is_safe_theme_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    (THEME_PACK_ID_MIN_CHARS..=THEME_PACK_ID_MAX_CHARS).contains(&id.len())
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        && !is_windows_device_name(id)
}

/// The grammar of a pack id is the contract's (`naming.pack_id`): its pattern, less its device
/// names, over the core's own rule for a folder name. A pattern this reader cannot read (see
/// `pattern`) leaves the core's rule alone to decide.
pub(super) fn is_pack_id(c: &ThemeContract, id: &str) -> bool {
    let rule = |key: &str| {
        c.raw
            .pointer("/naming/pack_id")
            .and_then(|n| n.get(key))
            .and_then(Value::as_str)
            .and_then(Pattern::parse)
    };
    is_safe_theme_id(id)
        && rule("pattern").is_none_or(|p| p.matches(id))
        && !rule("device_names").is_some_and(|p| p.matches(id))
}

/// The cap of a text of the manifest, in characters (`manifest.texts`, `manifest.description`).
/// A field the contract does not list, or a contract with no cap, keeps the cap every kind of
/// pack shares.
pub(super) fn text_cap(c: &ThemeContract, field: &str) -> usize {
    let cap = |at: &str| {
        c.raw
            .pointer(at)
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
    };
    if field == "description" {
        return cap("/manifest/description/max_chars").unwrap_or(PACK_MANIFEST_TEXT_MAX_CHARS);
    }
    let listed = c
        .raw
        .pointer("/manifest/texts/fields")
        .and_then(Value::as_array)
        .is_some_and(|fields| fields.iter().any(|f| f.as_str() == Some(field)));
    cap("/manifest/texts/max_chars")
        .filter(|_| listed)
        .unwrap_or(PACK_MANIFEST_TEXT_MAX_CHARS)
}

pub(super) enum PackPath {
    Inside,
    Outside,
    Unsafe,
}

/// A path inside the pack: relative parts of safe names joined by `/`. A path that climbs out
/// (`..`) or starts at a root leads outside the pack.
pub(super) fn pack_path(path: &str) -> PackPath {
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let rooted = path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':');
    if rooted || parts.contains(&"..") {
        return PackPath::Outside;
    }
    let Some((last, folders)) = parts.split_last() else {
        return PackPath::Unsafe;
    };
    // A folder name that ends in a dot is stored without it on Windows, so `a.` and `a`
    // would be one folder there.
    let safe_folder = |part: &&str| {
        !part.is_empty()
            && part.len() <= 64
            && !part.starts_with('.')
            && !part.ends_with('.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            && !is_windows_device_name(part)
    };
    let extension = last.rsplit_once('.').map_or("", |(_, ext)| ext);
    if path.contains('\\')
        || !folders.iter().all(safe_folder)
        || !is_safe_pack_file_name(last, extension)
    {
        return PackPath::Unsafe;
    }
    PackPath::Inside
}

/// Reads a JSON file of the pack. An object that names one key twice is refused: a reader
/// keeps one of the two, and the other would travel with the pack unscanned.
pub(super) fn json_document(bytes: &[u8], name: &str) -> R<Value> {
    parse_pack_json(bytes).map_err(|problem| unreadable(format!("{name} {}", problem.sentence())))
}

pub(super) fn clip(text: &str) -> String {
    text.chars().take(64).collect()
}

/// The first field of a manifest that does not read as its type.
pub(super) fn manifest_shape_problem(object: &Map<String, Value>) -> ThemePackRefusal {
    for (field, required, reads) in MANIFEST_FIELDS {
        match object.get(field) {
            None | Some(Value::Null) if required => {
                return manifest_invalid(field, "It is missing.");
            }
            None | Some(Value::Null) => {}
            Some(value) if !reads(value) => {
                return manifest_invalid(field, "It is not in the form the manifest gives it.");
            }
            Some(_) => {}
        }
    }
    manifest_invalid("", "It is not in the form of a theme manifest.")
}

/// Tracks every file path and folder prefix in a pack case-folded so no two files share a
/// name, no file collides with a folder prefix (in any case), and no folder is spelled with
/// inconsistent casing across paths.
struct PackNames {
    files: BTreeSet<String>,
    folders: BTreeMap<String, String>,
}

impl PackNames {
    fn new() -> Self {
        Self {
            files: BTreeSet::new(),
            folders: BTreeMap::new(),
        }
    }

    fn insert(&mut self, path: &str) -> bool {
        let lower = path.to_ascii_lowercase();
        if self.files.contains(&lower) || self.folders.contains_key(&lower) {
            return false;
        }
        let mut prefix_end = 0usize;
        while let Some(rel) = path.get(prefix_end..).and_then(|rest| rest.find('/')) {
            let end = prefix_end + rel;
            let Some(folder) = path.get(..end) else {
                return false;
            };
            let folder_lower = folder.to_ascii_lowercase();
            if self.files.contains(&folder_lower) {
                return false;
            }
            if let Some(existing) = self.folders.get(&folder_lower) {
                if existing != folder {
                    return false;
                }
            } else {
                self.folders.insert(folder_lower, folder.to_owned());
            }
            prefix_end = end + 1;
        }
        self.files.insert(lower);
        true
    }
}

/// Reads and checks the manifest, its texts and its list of assets.
pub(super) fn read_manifest(
    entry: &ThemePackEntry<'_>,
    cx: &ThemeCheckContext<'_>,
    notes: &mut Notes,
) -> R<(Value, ThemePackManifest)> {
    let c = cx.contract;
    if entry.link {
        return Err(unreadable(format!("{THEME_MANIFEST_FILE} is a link.")));
    }
    let size = entry.bytes.len() as u64;
    if size > c.assets.limits.manifest_bytes {
        return Err(too_large(
            THEME_MANIFEST_FILE.to_owned(),
            size,
            c.assets.limits.manifest_bytes,
            ThemeSizeUnit::Bytes,
        ));
    }
    let raw = json_document(entry.bytes, THEME_MANIFEST_FILE)?;
    let object = raw
        .as_object()
        .ok_or_else(|| unreadable(format!("{THEME_MANIFEST_FILE} is not a JSON object.")))?;
    let schema = object
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            manifest_invalid("schema_version", "It is missing, or not a whole number.")
        })?;
    if schema != u64::from(THEME_PACK_SCHEMA_VERSION) {
        return Err(ThemePackRefusal::UnsupportedSchemaVersion {
            schema_version: u32::try_from(schema).unwrap_or(u32::MAX),
        });
    }
    if let Some(min) = object
        .get("core")
        .and_then(|core| core.get("min"))
        .and_then(Value::as_str)
        && let Some(needed) = parse_core_version(min)
        && let Some(running) = parse_running_core_version(cx.core_version)
        && running < needed
    {
        return Err(ThemePackRefusal::NeedsNewerCore {
            core: cx.core_version.to_owned(),
            min: min.to_owned(),
        });
    }
    let manifest: ThemePackManifest =
        serde_json::from_value(raw.clone()).map_err(|_| manifest_shape_problem(object))?;
    let root = At::root(THEME_MANIFEST_FILE);
    for (i, key) in object.keys().enumerate() {
        if !MANIFEST_FIELDS.iter().any(|(field, _, _)| field == key) {
            notes.unknown.push(root.key(key, i).text());
        }
    }

    let id = manifest.id.0.as_str();
    if !is_pack_id(c, id) {
        secret_in("id", id)?;
        return Err(ThemePackRefusal::UnsafeId { id: clip(id) });
    }
    if c.is_reserved_id(id) && !cx.builtin {
        return Err(ThemePackRefusal::BuiltinTheme { id: id.to_owned() });
    }
    manifest_text(c, "name", &manifest.name)?;
    manifest_text(c, "author", &manifest.author)?;
    manifest_text(c, "version", &manifest.version)?;
    if parse_core_version(&manifest.version).is_none() {
        return Err(manifest_invalid("version", NOT_A_VERSION));
    }
    for (field, value) in [
        ("description", &manifest.description),
        ("homepage", &manifest.homepage),
        ("license", &manifest.license),
    ] {
        if let Some(value) = value {
            manifest_text(c, field, value)?;
        }
    }
    check_pack_core_range(&manifest.core)
        .map_err(|(field, reason)| manifest_invalid(field, reason))?;
    if manifest.contract == 0 {
        return Err(manifest_invalid(
            "contract",
            "It is not a contract version: they start at 1.",
        ));
    }
    if manifest.modes.is_empty() {
        return Err(manifest_invalid(
            "modes",
            "A theme carries at least one mode.",
        ));
    }
    if manifest.modes.iter().collect::<BTreeSet<_>>().len() != manifest.modes.len() {
        return Err(manifest_invalid("modes", "A mode is named twice."));
    }
    // Names compared case-folded (files and folder prefixes): on a disk that ignores case,
    // two files, a file and a folder, or a folder spelled in two cases would collide.
    let mut names = PackNames::new();
    names.insert(THEME_MANIFEST_FILE);
    let files = [
        ("theme", Some(&manifest.theme), "json"),
        ("icons", manifest.icons.as_ref(), "json"),
        ("vectors", manifest.vectors.as_ref(), "json"),
        ("raw_css", manifest.raw_css.as_ref(), "css"),
    ];
    for (field, name, extension) in files {
        let Some(name) = name else { continue };
        secret_in(field, name)?;
        if !is_safe_pack_file_name(name, extension) {
            return Err(manifest_invalid(
                field,
                "It is not a safe file name at the top of the pack, with its extension.",
            ));
        }
        if !names.insert(name) {
            return Err(manifest_invalid(
                field,
                "Two files of the manifest have one name.",
            ));
        }
    }
    let axes: BTreeSet<&str> = c
        .raw
        .pointer("/value_types/font-axes/axes")
        .and_then(Value::as_object)
        .map_or_default(|axes| axes.keys().map(String::as_str).collect());
    let mut ids = BTreeSet::new();
    for (i, asset) in manifest.assets.iter().enumerate() {
        let field = |name: &str| format!("assets[{i}].{name}");
        secret_in(&field("id"), &asset.id)?;
        if !is_pack_name(&asset.id) {
            return Err(manifest_invalid(
                &field("id"),
                "It is not a pack name: a lowercase letter, then lowercase letters, digits, - or _.",
            ));
        }
        if !ids.insert(asset.id.as_str()) {
            return Err(manifest_invalid(&field("id"), "Two assets have one id."));
        }
        secret_in(&field("file"), &asset.file)?;
        match pack_path(&asset.file) {
            PackPath::Outside => {
                return Err(ThemePackRefusal::BadAsset {
                    asset: asset.id.clone(),
                    cause: ThemeBadAssetCause::OutsidePack,
                });
            }
            PackPath::Unsafe => {
                return Err(manifest_invalid(
                    &field("file"),
                    "It is not a safe path inside the pack.",
                ));
            }
            PackPath::Inside => {}
        }
        if !names.insert(&asset.file) {
            return Err(manifest_invalid(
                &field("file"),
                "Two files or folders of the manifest clash in name.",
            ));
        }
        if asset.kind != ThemeAssetKind::Font && !asset.axes.is_empty() {
            return Err(manifest_invalid(&field("axes"), "Only a font has axes."));
        }
        if asset.axes.iter().any(|a| !axes.contains(a.as_str()))
            || asset.axes.iter().collect::<BTreeSet<_>>().len() != asset.axes.len()
        {
            return Err(manifest_invalid(
                &field("axes"),
                "It names an axis the contract does not have, or one axis twice.",
            ));
        }
    }
    if let Some(preview) = &manifest.preview
        && !manifest
            .assets
            .iter()
            .any(|a| a.id == *preview && a.kind == ThemeAssetKind::Image)
    {
        secret_in("preview", preview)?;
        return Err(manifest_invalid(
            "preview",
            "It names no picture the manifest lists.",
        ));
    }
    if let Some(app_icon) = &manifest.app_icon
        && !manifest
            .assets
            .iter()
            .any(|a| a.id == *app_icon && a.kind == ThemeAssetKind::Image)
    {
        secret_in("app_icon", app_icon)?;
        return Err(manifest_invalid(
            "app_icon",
            "It names no picture the manifest lists.",
        ));
    }
    Ok((raw, manifest))
}

#[cfg(test)]
mod notice_text_tests {
    use super::*;

    #[test]
    fn bidi_and_format_characters_are_refused_in_manifest_texts()
    -> Result<(), Box<dyn std::error::Error>> {
        let contract = ThemeContract::from_slice(include_bytes!(
            "../../../../definitions/theme-contract.json"
        ))?;
        assert_eq!(manifest_text(&contract, "author", "Ada Lovelace"), Ok(()));
        assert_eq!(manifest_text(&contract, "name", "España 日本語"), Ok(()));
        for bad in [
            "Ada\u{202E}Lovelace",
            "Ada\u{2066}Lovelace",
            "Ada\u{200F}Lovelace",
            "Ada\u{061C}Lovelace",
            "Ada\u{200B}Lovelace",
            "\u{FEFF}Ada",
            "Ada\u{2028}Lovelace",
        ] {
            assert!(
                matches!(
                    manifest_text(&contract, "author", bad),
                    Err(ThemePackRefusal::InvalidManifest { ref field, .. }) if field == "author"
                ),
                "{bad:?}"
            );
        }
        Ok(())
    }
}

//! The whole check, in its order.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    ExtensionCompatibility, PACK_INSTALL_RECORD_FILE, THEME_MANIFEST_FILE,
    THEME_PACK_SCHEMA_VERSION, THEME_REPORT_MAX_LISTED, ThemeAssetReport, ThemeBadAssetCause,
    ThemeLayerCount, ThemePackMode, ThemePackRefusal, ThemePackReport, ThemePackTheme,
    ThemePackTouch, ThemeRawCssReport, ThemeSizeUnit,
};
use serde_json::Value;

use crate::extension_pack::extension_compatibility;
use crate::theme_raw_css::check_raw_css;

use super::across::Across;
use super::assets::{bad_asset, check_asset};
use super::clean::{clean, scan};
use super::manifest::{PackPath, clip, json_document, pack_path, read_manifest};
use super::touches::{TOUCHES, found_touches};
use super::walk::{Extra, Walk};
use super::{
    At, CheckedThemePack, Notes, R, ThemeCheckContext, ThemePackEntry, count_u32, invalid,
    is_pack_name, kind_name, manifest_invalid, object, secret_in, too_large, unreadable,
};

/// Checks a whole pack. See the module documentation for the order.
///
/// # Errors
/// The first [`ThemePackRefusal`] the pack earns.
pub fn check_theme_pack(
    entries: &[ThemePackEntry<'_>],
    cx: &ThemeCheckContext<'_>,
) -> R<CheckedThemePack> {
    let c = cx.contract;
    let limits = c.assets.limits;
    let mut files: BTreeMap<&str, &ThemePackEntry<'_>> = BTreeMap::new();
    for entry in entries {
        if files.insert(entry.path, entry).is_some() {
            secret_in("pack", entry.path)?;
            return Err(unreadable(format!(
                "The pack holds more than one file at {}.",
                clip(entry.path)
            )));
        }
    }
    let mut notes = Notes::default();

    let manifest_entry = files
        .get(THEME_MANIFEST_FILE)
        .ok_or_else(|| unreadable(format!("The pack has no {THEME_MANIFEST_FILE}.")))?;
    let (raw_manifest, manifest) = read_manifest(manifest_entry, cx, &mut notes)?;

    // The files and their caps.
    let root = At::root(THEME_MANIFEST_FILE);
    if manifest.assets.len() as u64 > limits.max_assets {
        return Err(too_large(
            root.field("assets").text(),
            manifest.assets.len() as u64,
            limits.max_assets,
            ThemeSizeUnit::Entries,
        ));
    }
    for (name, kind) in &c.assets.kinds {
        let count = manifest
            .assets
            .iter()
            .filter(|a| kind_name(a.kind) == name)
            .count() as u64;
        if let Some(max) = kind.max_count
            && count > max
        {
            return Err(too_large(
                root.field("assets").text(),
                count,
                max,
                ThemeSizeUnit::Entries,
            ));
        }
    }
    let total: u64 = files.values().map(|e| e.bytes.len() as u64).sum();
    if total > limits.pack_bytes {
        return Err(too_large(
            String::new(),
            total,
            limits.pack_bytes,
            ThemeSizeUnit::Bytes,
        ));
    }
    let named = [
        ("theme", Some(&manifest.theme), limits.theme_bytes),
        ("icons", manifest.icons.as_ref(), limits.icons_bytes),
        ("vectors", manifest.vectors.as_ref(), limits.vectors_bytes),
        ("raw_css", manifest.raw_css.as_ref(), limits.raw_css_bytes),
    ];
    let mut named_entries: BTreeMap<&str, &ThemePackEntry<'_>> = BTreeMap::new();
    for (field, name, cap) in named {
        let Some(name) = name else { continue };
        let entry = files
            .get(name.as_str())
            .ok_or_else(|| manifest_invalid(field, "The pack does not hold this file."))?;
        if entry.link {
            return Err(unreadable(format!("{name} is a link.")));
        }
        let size = entry.bytes.len() as u64;
        if size > cap {
            return Err(too_large(name.clone(), size, cap, ThemeSizeUnit::Bytes));
        }
        named_entries.insert(field, entry);
    }
    let listed: BTreeSet<&str> = manifest.assets.iter().map(|a| a.file.as_str()).collect();
    for entry in files.values() {
        let path = entry.path;
        // The install record is the host's own, and only in a pack the host installed: in
        // any other it could forge the consent the record keeps.
        let known = path == THEME_MANIFEST_FILE
            || (path == PACK_INSTALL_RECORD_FILE && cx.installed && !entry.link)
            || named_entries.values().any(|e| e.path == path)
            || listed.contains(path);
        if known {
            continue;
        }
        secret_in("pack", path)?;
        let cause = match pack_path(path) {
            PackPath::Outside => ThemeBadAssetCause::OutsidePack,
            PackPath::Inside | PackPath::Unsafe if entry.link => ThemeBadAssetCause::Link,
            PackPath::Inside | PackPath::Unsafe => ThemeBadAssetCause::Unlisted,
        };
        return Err(bad_asset(&clip(path), cause));
    }

    // The secret scan of every text.
    scan(&raw_manifest, &root)?;
    let theme_entry = named_entries
        .get("theme")
        .ok_or_else(|| manifest_invalid("theme", "The pack does not hold this file."))?;
    let theme_value = json_document(theme_entry.bytes, &manifest.theme)?;
    scan(&theme_value, &At::root(&manifest.theme))?;
    let mut documents: BTreeMap<&str, (String, Value)> = BTreeMap::new();
    for (field, name) in [("icons", &manifest.icons), ("vectors", &manifest.vectors)] {
        if let (Some(name), Some(entry)) = (name, named_entries.get(field)) {
            let value = json_document(entry.bytes, name)?;
            scan(&value, &At::root(name))?;
            documents.insert(field, (name.clone(), value));
        }
    }
    let raw_css = match (&manifest.raw_css, named_entries.get("raw_css")) {
        (Some(name), Some(entry)) => {
            let css = std::str::from_utf8(entry.bytes)
                .map_err(|_| unreadable(format!("{name} is not UTF-8 text.")))?;
            check_raw_css(name, css, limits.raw_css_bytes)?;
            Some(css.to_owned())
        }
        _ => None,
    };

    // The assets, by their bytes.
    let mut facts = BTreeMap::new();
    let mut checked_assets = Vec::new();
    for asset in &manifest.assets {
        let (fact, checked) = check_asset(c, asset, files.get(asset.file.as_str()).copied())?;
        facts.insert(asset.id.clone(), fact);
        checked_assets.push(checked);
    }

    // The drawings, the theme and the icons.
    let theme_map = theme_value
        .as_object()
        .ok_or_else(|| invalid(&At::root(&manifest.theme), "It is not a JSON object."))?;
    let modes: Vec<&'static str> = manifest
        .modes
        .iter()
        .map(|m| match m {
            ThemePackMode::Light => "light",
            ThemePackMode::Dark => "dark",
        })
        .collect();
    let extra = Extra::new(c);
    let mut walk = Walk::new(c, &extra, &facts, &manifest.theme, modes.clone(), notes);
    walk.custom_tokens(theme_map)?;
    if let Some((name, value)) = documents.get("vectors") {
        walk.vectors(object(value, &At::root(name))?, name)?;
    }
    walk.sprites = theme_map
        .get("sprites")
        .and_then(Value::as_object)
        .map(|s| s.keys().filter(|k| is_pack_name(k)).cloned().collect())
        .unwrap_or_default();
    walk.theme(theme_map)?;
    if let Some((name, value)) = documents.get("icons") {
        walk.icons(object(value, &At::root(name))?, name)?;
    }
    let mut notes = walk.notes;

    // What is returned, cleaned; and the rules across values on it.
    let mut theme = theme_value.clone();
    clean(&mut theme, &manifest.theme, &notes);
    let mut cleaned_documents: BTreeMap<&str, Value> = BTreeMap::new();
    for (field, (name, value)) in &documents {
        let mut value = value.clone();
        clean(&mut value, name, &notes);
        cleaned_documents.insert(field, value);
    }
    let base = Value::Object(cx.base.0.clone().into_iter().collect());
    let across = Across {
        c,
        theme: &theme,
        base: &base,
        file: &manifest.theme,
        modes,
    };
    across.color_cycles()?;
    across.alphas()?;
    across.at_most()?;
    across.zones()?;
    across.fonts(&facts)?;
    let contrast = across.contrast()?;

    // touches, and something to apply.
    let found = found_touches(c, &raw_manifest, &manifest, &theme_value);
    let stated: BTreeSet<ThemePackTouch> = manifest.touches.iter().copied().collect();
    if stated != found {
        return Err(ThemePackRefusal::TouchesMismatch {
            stated: stated.into_iter().collect(),
            found: found.into_iter().collect(),
        });
    }
    if raw_css.is_some() {
        notes.apply(ThemePackTouch::RawCss);
    }
    let applied: Vec<ThemeLayerCount> = TOUCHES
        .iter()
        .filter_map(|touch| {
            notes.applied.get(touch).map(|n| ThemeLayerCount {
                layer: *touch,
                applied: *n,
            })
        })
        .collect();
    if applied.is_empty() {
        return Err(ThemePackRefusal::NothingToUse);
    }

    let compatibility = extension_compatibility(
        manifest.schema_version,
        THEME_PACK_SCHEMA_VERSION,
        &manifest.core,
        cx.core_version,
    );
    if let ExtensionCompatibility::NeedsNewerCore { core, min } = &compatibility {
        return Err(ThemePackRefusal::NeedsNewerCore {
            core: core.clone(),
            min: min.clone(),
        });
    }
    let mut unknown = notes.unknown;
    unknown.sort();
    unknown.dedup();
    let unknown_count = count_u32(unknown.len());
    unknown.truncate(THEME_REPORT_MAX_LISTED);
    let aliased = count_u32(notes.aliases.len());
    let mut aliases = notes.aliases;
    aliases.truncate(THEME_REPORT_MAX_LISTED);
    let mut ignored = notes.ignored;
    ignored.sort();
    ignored.dedup();
    let mut report_ignored = ignored.clone();
    report_ignored.truncate(THEME_REPORT_MAX_LISTED);
    let report = ThemePackReport {
        applied,
        unknown: unknown_count,
        unknown_names: unknown,
        ignored: report_ignored,
        aliased,
        aliases,
        contrast: contrast.contrast,
        advisories: contrast.advisories,
        assets: checked_assets
            .iter()
            .map(|a| ThemeAssetReport {
                id: a.id.clone(),
                kind: a.kind,
                bytes: a.bytes,
            })
            .collect(),
        raw_css: raw_css.as_ref().map(|css| ThemeRawCssReport {
            bytes: count_u32(css.len()),
            used: false,
        }),
    };
    let touches = found.into_iter().collect();
    let theme = match theme {
        Value::Object(map) => ThemePackTheme(map.into_iter().collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            ThemePackTheme::default()
        }
    };
    Ok(CheckedThemePack {
        manifest,
        compatibility,
        theme,
        icons: cleaned_documents.remove("icons"),
        vectors: cleaned_documents.remove("vectors"),
        raw_css,
        touches,
        assets: checked_assets,
        report,
        ignored,
    })
}

#[cfg(test)]
mod entry_path_tests {
    use super::*;
    use crate::theme_contract::ThemeContract;

    #[test]
    fn duplicate_entry_paths_are_refused() -> Result<(), Box<dyn std::error::Error>> {
        let contract = ThemeContract::from_slice(include_bytes!(
            "../../../../definitions/theme-contract.json"
        ))?;
        let base: ThemePackTheme = serde_json::from_slice(include_bytes!(
            "../../../../definitions/themes/base/theme.json"
        ))?;
        let cx = ThemeCheckContext {
            contract: &contract,
            base: &base,
            core_version: "0.1.0",
            builtin: false,
            installed: false,
        };
        let manifest = br#"{"schema_version":1,"id":"dup","name":"Dup","version":"1.0.0","author":"Ada","core":{"min":"0.1.0"},"contract":1,"modes":["dark"],"theme":"theme.json","touches":["tokens"]}"#;
        let theme = br#"{"tokens":{"shared":{"radius":{"md":4}}}}"#;
        let entries = [
            ThemePackEntry {
                path: THEME_MANIFEST_FILE,
                bytes: manifest,
                link: false,
            },
            ThemePackEntry {
                path: "theme.json",
                bytes: theme,
                link: false,
            },
            ThemePackEntry {
                path: "theme.json",
                bytes: theme,
                link: false,
            },
        ];
        let err = check_theme_pack(&entries, &cx);
        assert!(
            matches!(err, Err(ThemePackRefusal::Unreadable { ref detail }) if detail.contains("more than one file")),
            "{err:?}"
        );
        Ok(())
    }
}

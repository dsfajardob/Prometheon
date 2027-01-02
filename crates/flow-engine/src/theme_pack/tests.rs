use std::error::Error;
use std::path::PathBuf;

use serde_json::json;

use flow_contracts::{THEME_MANIFEST_FILE, ThemeBadAssetCause, ThemeLayerCount, ThemeRawCssReport};

use super::images::{Motion, motion};
use super::*;

mod contract_data;

type TestResult = Result<(), Box<dyn Error>>;
type Files = Vec<(String, Vec<u8>, bool)>;

const CONTRACT: &[u8] = include_bytes!("../../../../definitions/theme-contract.json");
const BASE_MANIFEST: &[u8] =
    include_bytes!("../../../../definitions/themes/base/prometheon-theme.json");
const BASE_THEME: &[u8] = include_bytes!("../../../../definitions/themes/base/theme.json");
const CORE: &str = "0.1.0";

struct Fixture {
    contract: ThemeContract,
    base: ThemePackTheme,
}

impl Fixture {
    fn new() -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            contract: ThemeContract::from_slice(CONTRACT)?,
            base: serde_json::from_slice(BASE_THEME)?,
        })
    }

    fn check(&self, files: &Files, builtin: bool) -> R<CheckedThemePack> {
        self.check_in(files, builtin, false)
    }

    fn check_in(&self, files: &Files, builtin: bool, installed: bool) -> R<CheckedThemePack> {
        let entries: Vec<ThemePackEntry<'_>> = files
            .iter()
            .map(|(path, bytes, link)| ThemePackEntry {
                path,
                bytes,
                link: *link,
            })
            .collect();
        check_theme_pack(
            &entries,
            &ThemeCheckContext {
                contract: &self.contract,
                base: &self.base,
                core_version: CORE,
                builtin,
                installed,
            },
        )
    }

    fn pass(&self, files: &Files) -> Result<CheckedThemePack, Box<dyn Error>> {
        self.check(files, false)
            .map_err(|refusal| format!("refused: {refusal:?}").into())
    }
}

fn hostile_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/themes/hostile")
}

fn read_json(name: &str) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_slice(&std::fs::read(
        hostile_dir().join(name),
    )?)?)
}

/// RFC 7386: an object patch merges key by key, null removes, anything else replaces.
fn merge(target: &mut Value, patch: &Value) {
    match patch {
        Value::Object(fields) => {
            if !target.is_object() {
                *target = Value::Object(Map::new());
            }
            if let Value::Object(map) = target {
                for (key, value) in fields {
                    if value.is_null() {
                        map.remove(key);
                    } else {
                        merge(map.entry(key.clone()).or_insert(Value::Null), value);
                    }
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            *target = patch.clone();
        }
    }
}

fn is_special(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.keys().any(|k| k.starts_with('$')))
}

fn hex(text: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    (0..text.len())
        .step_by(2)
        .map(|i| {
            Ok(u8::from_str_radix(
                text.get(i..i + 2).ok_or("odd hex")?,
                16,
            )?)
        })
        .collect()
}

/// A file of a fixture: JSON written out, or `$hex`, `$hexparts` (pieces of hex, each
/// repeated), `$text`, `$link` or `$json`, with `$pad` spaces after it.
fn materialize(spec: &Value) -> Result<(Vec<u8>, bool), Box<dyn Error>> {
    let (mut bytes, link) = if let Some(h) = spec.get("$hex").and_then(Value::as_str) {
        (hex(h)?, false)
    } else if let Some(parts) = spec.get("$hexparts").and_then(Value::as_array) {
        let mut bytes = Vec::new();
        for part in parts {
            let piece = hex(part.get(0).and_then(Value::as_str).ok_or("no hex")?)?;
            let times = part.get(1).and_then(Value::as_u64).ok_or("no count")?;
            for _ in 0..times {
                bytes.extend_from_slice(&piece);
            }
        }
        (bytes, false)
    } else if let Some(t) = spec.get("$text").and_then(Value::as_str) {
        (t.as_bytes().to_vec(), false)
    } else if spec.get("$link").is_some() {
        (Vec::new(), true)
    } else if let Some(j) = spec.get("$json") {
        (serde_json::to_vec_pretty(j)?, false)
    } else {
        (serde_json::to_vec_pretty(spec)?, false)
    };
    let pad = spec.get("$pad").and_then(Value::as_u64).unwrap_or(0);
    bytes.extend(std::iter::repeat_n(b' ', usize::try_from(pad)?));
    Ok((bytes, link))
}

fn files_of(files: &Map<String, Value>) -> Result<Files, Box<dyn Error>> {
    files
        .iter()
        .map(|(path, spec)| {
            let (bytes, link) = materialize(spec)?;
            Ok((path.clone(), bytes, link))
        })
        .collect()
}

fn fixture_files(name: &str) -> Result<Files, Box<dyn Error>> {
    let pack = read_json(name)?;
    files_of(
        pack.get("files")
            .and_then(Value::as_object)
            .ok_or("no files")?,
    )
}

/// `_valid.json` with a hostile case's patch: per file, a merge patch, a replacement, or
/// null to take the file out.
fn patched(patch: &Map<String, Value>) -> Result<Files, Box<dyn Error>> {
    let valid = read_json("_valid.json")?;
    let mut files = valid
        .get("files")
        .and_then(Value::as_object)
        .cloned()
        .ok_or("no files")?;
    for (path, change) in patch {
        if change.is_null() {
            files.remove(path);
            continue;
        }
        let pad_only = change
            .as_object()
            .is_some_and(|m| m.len() == 1 && m.contains_key("$pad"));
        match files.get_mut(path) {
            Some(current) if pad_only => {
                *current = json!({ "$json": current.clone(), "$pad": change.get("$pad") });
            }
            Some(current) if !is_special(change) && !is_special(current) => merge(current, change),
            Some(current) => *current = change.clone(),
            None => {
                files.insert(path.clone(), change.clone());
            }
        }
    }
    files_of(&files)
}

#[test]
fn every_hostile_pack_is_refused_with_its_code_and_path() -> TestResult {
    let fx = Fixture::new()?;
    let mut names: Vec<String> = std::fs::read_dir(hostile_dir())?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json") && !n.starts_with('_'))
        .collect();
    names.sort();
    assert!(names.len() >= 60, "{} cases", names.len());
    let mut wrong = Vec::new();
    for name in &names {
        let case = read_json(name)?;
        let patch = case
            .get("patch")
            .and_then(Value::as_object)
            .ok_or("no patch")?;
        let expect = case
            .get("expect")
            .and_then(Value::as_object)
            .ok_or("no expect")?;
        match fx.check(&patched(patch)?, false) {
            Ok(_) => wrong.push(format!("{name}: passed")),
            Err(refusal) => {
                let got = serde_json::to_value(&refusal)?;
                if expect
                    .iter()
                    .any(|(key, want)| !got.get(key).is_some_and(|g| same(g, want)))
                {
                    wrong.push(format!("{name}: {got}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[test]
fn the_smallest_pack_passes() -> TestResult {
    let fx = Fixture::new()?;
    let checked = fx.pass(&fixture_files("_valid.json")?)?;
    assert_eq!(checked.touches, [ThemePackTouch::Tokens]);
    assert_eq!(
        checked.report.applied,
        [ThemeLayerCount {
            layer: ThemePackTouch::Tokens,
            applied: 1
        }]
    );
    assert_eq!(checked.compatibility, ExtensionCompatibility::Compatible);
    Ok(())
}

#[test]
fn a_rich_pack_passes_and_unknown_names_are_reported_not_refused() -> TestResult {
    let fx = Fixture::new()?;
    let checked = fx.pass(&fixture_files("_rich.json")?)?;
    assert_eq!(checked.touches.len(), 10);
    let unknown = &checked.report.unknown_names;
    for name in [
        "theme.json#/tokens/future-block",
        "theme.json#/parts/future-part",
        "theme.json#/parts/card/base/mark/color",
        "theme.json#/slots/future.slot",
        "theme.json#/graph/edges/future-kind",
        "theme.json#/annotations/anchors/2",
        "icons.json#/sets/default/icons/future-icon",
    ] {
        assert!(unknown.iter().any(|u| u == name), "{name} in {unknown:?}");
    }
    assert_eq!(checked.report.unknown as usize, unknown.len());
    let mut sorted = unknown.clone();
    sorted.sort();
    assert_eq!(*unknown, sorted);

    // What is unknown or guarded is left out of what is returned.
    let theme = Value::Object(checked.theme.0.clone().into_iter().collect());
    for gone in [
        "/parts/future-part",
        "/parts/card/base/mark",
        "/parts/question-title",
        "/slots/question.layout",
        "/slots/future.slot",
        "/art/question.art",
        "/tokens/future-block",
    ] {
        assert!(theme.pointer(gone).is_none(), "{gone}");
    }
    assert_eq!(
        theme.pointer("/annotations/anchors"),
        Some(&json!(["home.live"]))
    );
    // What is left out for a guarded surface was checked, and is listed.
    assert_eq!(
        checked.ignored,
        [
            "theme.json#/annotations/anchors/1",
            "theme.json#/art/question.art",
            "theme.json#/parts/question-title",
            "theme.json#/slots/question.layout",
        ]
    );
    assert!(theme.pointer("/parts/card/base/frame").is_some());

    // An alias works, is reported, and is written as the name of today.
    assert_eq!(
        checked.report.aliases,
        [ThemeAliasUse {
            path: "icons.json#/sets/default/icons/circle-alert".to_owned(),
            name: "alert-circle".to_owned(),
        }]
    );
    let icons = checked.icons.ok_or("no icons")?;
    assert!(icons.pointer("/sets/default/icons/alert-circle").is_some());
    assert!(icons.pointer("/sets/default/icons/circle-alert").is_none());

    assert_eq!(checked.assets.len(), 4);
    assert_eq!(
        checked
            .assets
            .iter()
            .map(|a| a.media_type)
            .collect::<Vec<_>>(),
        ["font/woff2", "image/png", "image/png", "audio/wav"]
    );
    assert_eq!(
        checked.report.raw_css,
        Some(ThemeRawCssReport {
            bytes: 31,
            used: false
        })
    );
    Ok(())
}

#[test]
fn the_built_in_pack_passes_and_no_other_pack_may_take_its_id() -> TestResult {
    let fx = Fixture::new()?;
    let files: Files = vec![
        (
            THEME_MANIFEST_FILE.to_owned(),
            BASE_MANIFEST.to_vec(),
            false,
        ),
        ("theme.json".to_owned(), BASE_THEME.to_vec(), false),
    ];
    let checked = fx
        .check(&files, true)
        .map_err(|refusal| format!("refused: {refusal:?}"))?;
    assert_eq!(
        checked.touches,
        [
            ThemePackTouch::Tokens,
            ThemePackTouch::Fonts,
            ThemePackTouch::Layout,
            ThemePackTouch::Graph,
            ThemePackTouch::Terminal,
        ]
    );
    assert_eq!(
        checked.report.unknown, 0,
        "{:?}",
        checked.report.unknown_names
    );
    // The slots of guarded surfaces are left out: those surfaces keep the built-in look.
    let slots = checked.theme.0.get("slots").ok_or("no slots")?;
    assert!(slots.get("question.layout").is_none() && slots.get("nav.model").is_some());
    assert!(
        checked
            .ignored
            .iter()
            .any(|i| i == "theme.json#/slots/question.layout")
    );
    assert!(matches!(
        fx.check(&files, false),
        Err(ThemePackRefusal::BuiltinTheme { id }) if id == "base"
    ));
    Ok(())
}

#[test]
fn the_contract_is_an_argument() -> TestResult {
    let mut raw: Value = serde_json::from_slice(CONTRACT)?;
    if let Some(reserved) = raw.get_mut("reserved_ids") {
        *reserved = json!([]);
    }
    let fx = Fixture {
        contract: ThemeContract::from_json(raw)?,
        base: serde_json::from_slice(BASE_THEME)?,
    };
    let files = patched(&Map::from_iter([(
        THEME_MANIFEST_FILE.to_owned(),
        json!({ "id": "dark" }),
    )]))?;
    fx.pass(&files)?;
    Ok(())
}

#[test]
fn caps_on_counts_and_on_the_whole_pack() -> TestResult {
    let fx = Fixture::new()?;
    let assets: Vec<Value> = (0..65)
        .map(|i| json!({ "id": format!("p{i}"), "kind": "image", "file": format!("p{i}.png") }))
        .collect();
    let files = patched(&Map::from_iter([(
        THEME_MANIFEST_FILE.to_owned(),
        json!({ "assets": assets, "touches": ["tokens", "images"] }),
    )]))?;
    assert!(matches!(
        fx.check(&files, false),
        Err(ThemePackRefusal::TooLarge { path, size: 65, max: 64, unit: ThemeSizeUnit::Entries })
            if path == "prometheon-theme.json#/assets"
    ));
    let mut files = fixture_files("_valid.json")?;
    files.push(("big.bin".to_owned(), vec![0; 16 * 1024 * 1024 + 1], false));
    assert!(matches!(
        fx.check(&files, false),
        Err(ThemePackRefusal::TooLarge { path, unit: ThemeSizeUnit::Bytes, .. }) if path.is_empty()
    ));
    Ok(())
}

fn iso_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(body.len() + 8)
        .unwrap_or(0)
        .to_be_bytes()
        .to_vec();
    out.extend(kind);
    out.extend(body);
    out
}

fn avif(brand: &[u8; 4], width: u32, height: u32) -> Vec<u8> {
    let mut ftyp = brand.to_vec();
    ftyp.extend([0, 0, 0, 0]);
    ftyp.extend(b"mif1avif");
    let mut ispe = vec![0; 4];
    ispe.extend(width.to_be_bytes());
    ispe.extend(height.to_be_bytes());
    let iprp = iso_box(b"iprp", &iso_box(b"ipco", &iso_box(b"ispe", &ispe)));
    let mut meta = vec![0; 4];
    meta.extend(iprp);
    let mut file = iso_box(b"ftyp", &ftyp);
    file.extend(iso_box(b"meta", &meta));
    file
}

#[test]
fn avif_pictures_are_read_by_their_boxes() -> TestResult {
    let fx = Fixture::new()?;
    let with = |bytes: Vec<u8>| -> Result<Files, Box<dyn Error>> {
        let mut files = patched(&Map::from_iter([(
            THEME_MANIFEST_FILE.to_owned(),
            json!({ "assets": [{ "id": "pic", "kind": "image", "file": "pic.avif" }],
                    "touches": ["tokens", "images"] }),
        )]))?;
        files.push(("pic.avif".to_owned(), bytes, false));
        Ok(files)
    };
    let checked = fx.pass(&with(avif(b"avif", 640, 480))?)?;
    assert_eq!(
        checked.assets.first().map(|a| a.media_type),
        Some("image/avif")
    );
    assert!(matches!(
        fx.check(&with(avif(b"avif", 5000, 10))?, false),
        Err(ThemePackRefusal::TooLarge {
            size: 5000,
            unit: ThemeSizeUnit::Pixels,
            ..
        })
    ));
    let mut movie = avif(b"avif", 64, 64);
    movie.extend(iso_box(b"moov", &[]));
    for moving in [avif(b"avis", 64, 64), movie] {
        assert!(matches!(
            fx.check(&with(moving)?, false),
            Err(ThemePackRefusal::BadAsset {
                cause: ThemeBadAssetCause::Animated,
                ..
            })
        ));
    }
    let mut cut = avif(b"avif", 64, 64);
    cut.extend([0, 0, 0, 64, b'f', b'r', b'e', b'e']);
    assert!(matches!(
        fx.check(&with(cut)?, false),
        Err(ThemePackRefusal::BadAsset {
            cause: ThemeBadAssetCause::WrongFormat,
            ..
        })
    ));
    Ok(())
}

#[test]
fn a_webp_is_still_only_when_its_bytes_prove_it() {
    let riff = |body: &[u8]| {
        let mut file = b"RIFF".to_vec();
        file.extend(u32::try_from(body.len() + 4).unwrap_or(0).to_le_bytes());
        file.extend(b"WEBP");
        file.extend(body);
        file
    };
    let mut flagged = b"VP8X\x0a\0\0\0\x02".to_vec();
    flagged.extend([0; 9]);
    let mut header = b"VP8X\x0a\0\0\0\0".to_vec();
    header.extend([0; 9]);
    let mut still = header.clone();
    still.extend(b"VP8 \0\0\0\0");
    let mut cut = still.clone();
    cut.extend(b"VP8 \x10\0\0\0");
    let mut after = riff(&still);
    after.extend(b"ANMF\0\0\0\0");
    assert_eq!(motion("webp", &riff(&flagged)), Motion::Moving);
    assert_eq!(motion("webp", &riff(&still)), Motion::Still);
    assert_eq!(motion("webp", &after), Motion::Still, "after the RIFF body");
    assert_eq!(
        motion("webp", &riff(&header)),
        Motion::Unread,
        "no image data"
    );
    assert_eq!(motion("webp", &riff(&cut)), Motion::Unread, "past the end");
}

#[test]
fn an_installed_pack_keeps_its_install_record_and_no_other_may() -> TestResult {
    let fx = Fixture::new()?;
    let mut files = fixture_files("_valid.json")?;
    files.push((
        "install.json".to_owned(),
        br#"{ "raw_css_confirmed": false }"#.to_vec(),
        false,
    ));
    fx.check_in(&files, false, true)
        .map_err(|refusal| format!("refused: {refusal:?}"))?;
    assert!(matches!(
        fx.check(&files, false),
        Err(ThemePackRefusal::BadAsset { asset, cause: ThemeBadAssetCause::Unlisted }) if asset == "install.json"
    ));
    if let Some(record) = files.last_mut() {
        record.2 = true;
    }
    assert!(matches!(
        fx.check_in(&files, false, true),
        Err(ThemePackRefusal::BadAsset {
            cause: ThemeBadAssetCause::Link,
            ..
        })
    ));
    Ok(())
}

#[test]
fn what_stands_on_a_custom_color_left_out_is_left_out_too() -> TestResult {
    let fx = Fixture::new()?;
    let files = patched(&Map::from_iter([(
        "theme.json".to_owned(),
        json!({ "tokens": { "shared": {
            "custom": { "color": { "c": "{color.future-ink}", "d": "{custom.c}" } },
            "color": { "scrim": "{custom.d} / 1", "ring": "oklch(0.55 0.1 250)" }
        } } }),
    )]))?;
    let checked = fx.pass(&files)?;
    let theme = Value::Object(checked.theme.0.clone().into_iter().collect());
    let shared = theme.pointer("/tokens/shared").ok_or("no shared")?;
    assert_eq!(shared.pointer("/custom/color"), Some(&json!({})));
    assert_eq!(
        shared.pointer("/color"),
        Some(&json!({ "ring": "oklch(0.55 0.1 250)" }))
    );
    for name in [
        "theme.json#/tokens/shared/custom/color/c",
        "theme.json#/tokens/shared/custom/color/d",
        "theme.json#/tokens/shared/color/scrim",
    ] {
        assert!(
            checked.report.unknown_names.iter().any(|u| u == name),
            "{name} in {:?}",
            checked.report.unknown_names
        );
    }
    Ok(())
}

#[test]
fn picture_extremes_leave_out_the_trimmed_ends() {
    let pixels: Vec<f64> = (0..1000).map(|i| f64::from(i) / 999.0).collect();
    let extremes = picture_extremes(&pixels, 0.005);
    assert_eq!(
        extremes,
        Some(LuminanceExtremes {
            darkest: 5.0 / 999.0,
            lightest: 994.0 / 999.0
        })
    );
    assert_eq!(
        picture_extremes(&[0.5], 0.005),
        Some(LuminanceExtremes {
            darkest: 0.5,
            lightest: 0.5
        })
    );
    assert_eq!(picture_extremes(&[], 0.005), None);
    assert_eq!(picture_extremes(&[0.1, f64::NAN], 0.005), None);
}

#[test]
fn avif_with_ico_or_cur_signature_is_refused() -> TestResult {
    let fx = Fixture::new()?;
    let with = |bytes: Vec<u8>| -> Result<Files, Box<dyn Error>> {
        let mut files = patched(&Map::from_iter([(
            THEME_MANIFEST_FILE.to_owned(),
            json!({ "assets": [{ "id": "pic", "kind": "image", "file": "pic.avif" }],
                    "touches": ["tokens", "images"] }),
        )]))?;
        files.push(("pic.avif".to_owned(), bytes, false));
        Ok(files)
    };
    for sig in [[0u8, 0, 1, 0], [0u8, 0, 2, 0]] {
        let size = u32::from_be_bytes(sig) as usize;
        let mut ftyp = Vec::with_capacity(size);
        ftyp.extend(sig);
        ftyp.extend(b"ftypavif\0\0\0\0mif1avif");
        ftyp.resize(size, 0);
        let mut ispe = vec![0; 4];
        ispe.extend(64u32.to_be_bytes());
        ispe.extend(64u32.to_be_bytes());
        let mut meta = vec![0; 4];
        meta.extend(iso_box(
            b"iprp",
            &iso_box(b"ipco", &iso_box(b"ispe", &ispe)),
        ));
        ftyp.extend(iso_box(b"meta", &meta));
        assert!(matches!(
            fx.check(&with(ftyp)?, false),
            Err(ThemePackRefusal::BadAsset {
                cause: ThemeBadAssetCause::WrongFormat,
                ..
            })
        ));
    }
    Ok(())
}

#[test]
fn folder_vs_file_and_folder_casing_clashes_are_refused() -> TestResult {
    let fx = Fixture::new()?;
    let png = hex(
        "89504e470d0a1a0a0000000d4948445200000001000000010806000000000000000000000049444154000000000000000049454e44ae426082",
    )?;
    let cases: [Vec<(&str, &str)>; 4] = [
        // Asset file clashes with another asset's folder prefix in a different case.
        vec![("a", "assets/pic.png"), ("b", "assets/PIC.PNG/sub.png")],
        // Asset folder prefix clashes with a top-level manifest file in a different case.
        vec![("a", "THEME.JSON/pic.png")],
        // Folder declared first, then a file with that folder's case-folded path.
        vec![("a", "assets/dir.png/sub.png"), ("b", "assets/DIR.PNG")],
        // Same folder spelled with two casings across asset paths.
        vec![("a", "Assets/one.png"), ("b", "assets/two.png")],
    ];
    for assets_list in cases {
        let manifest_assets: Vec<Value> = assets_list
            .iter()
            .map(|(id, file)| json!({ "id": id, "kind": "image", "file": file }))
            .collect();
        let mut files = patched(&Map::from_iter([(
            THEME_MANIFEST_FILE.to_owned(),
            json!({ "assets": manifest_assets, "touches": ["tokens", "images"] }),
        )]))?;
        for (_, file) in &assets_list {
            files.push(((*file).to_owned(), png.clone(), false));
        }
        assert!(
            matches!(
                fx.check(&files, false),
                Err(ThemePackRefusal::InvalidManifest { .. })
            ),
            "expected clash refusal for {assets_list:?}"
        );
    }
    Ok(())
}

#[test]
fn check_theme_pack_enforces_contrast_and_reports_advisories() -> TestResult {
    let fx = Fixture::new()?;
    // Passing pack populates both contrast (lowest ratio first) and advisories.
    let valid = fx.pass(&fixture_files("_valid.json")?)?;
    assert!(!valid.report.contrast.is_empty());
    assert!(!valid.report.advisories.is_empty());
    let ratios: Vec<f64> = valid
        .report
        .contrast
        .iter()
        .filter_map(|r| r.ratio.as_f64())
        .collect();
    assert!(ratios.windows(2).all(|w| w[0] <= w[1] + 1e-9));

    // Low-contrast pack is refused with `LowContrast`.
    let low = patched(&Map::from_iter([(
        "theme.json".to_owned(),
        json!({ "tokens": { "light": { "color": { "foreground": "oklch(0.8 0 0)" } } } }),
    )]))?;
    assert!(matches!(
        fx.check(&low, false),
        Err(ThemePackRefusal::LowContrast { pair })
            if pair.color == "foreground" && pair.ratio.as_f64().is_some_and(|r| r < 4.5)
    ));
    Ok(())
}

#[test]
fn wav_second_data_chunk_and_ogg_chained_lies_are_refused_in_pack_check() -> TestResult {
    let fx = Fixture::new()?;
    let sound_pack = |file: &str, bytes: Vec<u8>| -> Result<Files, Box<dyn Error>> {
        let mut files = patched(&Map::from_iter([(
            THEME_MANIFEST_FILE.to_owned(),
            json!({
                "assets": [{ "id": "chime", "kind": "sound", "file": file }],
                "touches": ["tokens", "sounds"]
            }),
        )]))?;
        files.push((file.to_owned(), bytes, false));
        Ok(files)
    };

    // WAV with two 3-second `data` chunks (each <= 5 s, total 6 s > 5 s cap) at 8000 B/s.
    let wav_chunk = |id: &[u8; 4], body: &[u8]| {
        [
            id.as_slice(),
            &u32::try_from(body.len()).unwrap_or(0).to_le_bytes(),
            body,
        ]
        .concat()
    };
    let fmt = [
        &[1u8, 0, 1, 0][..],
        &8000u32.to_le_bytes(),
        &8000u32.to_le_bytes(),
        &[1, 0, 8, 0],
    ]
    .concat();
    let wav_body = [
        wav_chunk(b"fmt ", &fmt),
        wav_chunk(b"data", &vec![0u8; 24_000]),
        wav_chunk(b"data", &vec![0u8; 24_000]),
    ]
    .concat();
    let wav_bytes = [
        b"RIFF".as_slice(),
        &u32::try_from(wav_body.len() + 4).unwrap_or(0).to_le_bytes(),
        b"WAVE",
        &wav_body,
    ]
    .concat();
    assert!(matches!(
        fx.check(&sound_pack("chime.wav", wav_bytes)?, false),
        Err(ThemePackRefusal::TooLarge {
            size: 6,
            max: 5,
            unit: ThemeSizeUnit::Seconds,
            ..
        })
    ));

    // Ogg chained streams: 3 s + 3 s = 6 s > 5 s cap.
    let ogg_page = |serial: u32, flags: u8, granule: i64, packet: &[u8]| {
        [
            b"OggS".as_slice(),
            &[0, flags],
            &granule.to_le_bytes(),
            &serial.to_le_bytes(),
            &[0; 8],
            &[1, u8::try_from(packet.len()).unwrap_or(u8::MAX)],
            packet,
        ]
        .concat()
    };
    let vorbis_id = [
        &[1u8][..],
        b"vorbis",
        &[0; 4],
        &[2],
        &44_100u32.to_le_bytes(),
        &[0; 12],
        &[0xB8, 1],
    ]
    .concat();
    let chained = [
        ogg_page(1, 2, 0, &vorbis_id),
        ogg_page(1, 4, 132_300, b"a"),
        ogg_page(2, 2, 0, &vorbis_id),
        ogg_page(2, 4, 132_300, b"b"),
    ]
    .concat();
    assert!(matches!(
        fx.check(&sound_pack("chime.ogg", chained)?, false),
        Err(ThemePackRefusal::TooLarge {
            size: 6,
            max: 5,
            unit: ThemeSizeUnit::Seconds,
            ..
        })
    ));

    // Ogg non-monotonic granule lie (4 s then 1 s) is refused as WrongFormat.
    let lie = [
        ogg_page(1, 2, 0, &vorbis_id),
        ogg_page(1, 0, 176_400, b"long"),
        ogg_page(1, 4, 44_100, b"short"),
    ]
    .concat();
    assert!(matches!(
        fx.check(&sound_pack("chime.ogg", lie)?, false),
        Err(ThemePackRefusal::BadAsset {
            cause: ThemeBadAssetCause::WrongFormat,
            ..
        })
    ));
    Ok(())
}

#[test]
fn app_icon_manifest_field_validates_like_preview() -> TestResult {
    let fx = Fixture::new()?;
    let with_app_icon = |value: Value| -> Result<Files, Box<dyn Error>> {
        let mut files = fixture_files("_rich.json")?;
        for (path, bytes, _) in &mut files {
            if path == THEME_MANIFEST_FILE {
                let mut doc: Value = serde_json::from_slice(bytes)?;
                doc["app_icon"] = value.clone();
                *bytes = serde_json::to_vec(&doc)?;
            }
        }
        Ok(files)
    };

    // Valid image asset id passes and is recognized (not flagged as unknown).
    let checked = fx.pass(&with_app_icon(json!("smoke"))?)?;
    assert_eq!(checked.manifest.app_icon.as_deref(), Some("smoke"));
    assert!(
        !checked
            .report
            .unknown_names
            .iter()
            .any(|name| name.contains("app_icon")),
        "app_icon must not be reported as an unknown manifest field"
    );

    // Non-image asset id is refused.
    assert!(matches!(
        fx.check(&with_app_icon(json!("mono-font"))?, false),
        Err(ThemePackRefusal::InvalidManifest { ref field, .. }) if field == "app_icon"
    ));

    // Missing asset id is refused.
    assert!(matches!(
        fx.check(&with_app_icon(json!("missing_icon"))?, false),
        Err(ThemePackRefusal::InvalidManifest { ref field, .. }) if field == "app_icon"
    ));

    // Non-string value is refused.
    assert!(matches!(
        fx.check(&with_app_icon(json!(42))?, false),
        Err(ThemePackRefusal::InvalidManifest { ref field, .. }) if field == "app_icon"
    ));

    // Credential-like value is refused as SecretFound on `app_icon`.
    assert!(matches!(
        fx.check(
            &with_app_icon(json!("sk-ant-api03-1234567890abcdef1234567890abcdef"))?,
            false
        ),
        Err(ThemePackRefusal::SecretFound { ref location, .. }) if location == "app_icon"
    ));

    Ok(())
}

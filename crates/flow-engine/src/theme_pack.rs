//! The checks a theme pack passes before it is installed, previewed or compiled (EPC-025,
//! ENGINE-02; spec THEMECONTRACT-03 and §6.6).
//!
//! [`check_theme_pack`] reads the files of a pack against a [`ThemeContract`] the caller hands
//! in: the engine embeds no contract, so `theme check --contract` can check a pack against
//! another core's. The first problem found refuses the pack, with the code of §6.6 and the JSON
//! path of what is wrong (`theme.json#/tokens/shared/radius/md`). A name this core does not
//! know is never a refusal: it is listed in the report and left out of what is returned, so a
//! pack written for a newer core still installs and shows what this one can draw.
//!
//! The order: the manifest (format version and core range first, read from the plain JSON, so
//! a pack for a newer core answers `needs_newer_core`), the files and their caps, the secret
//! scan of every text, the assets by their bytes, the drawings, the theme and the icons, then
//! the rules that look across values (reference cycles, the scrim's alpha, compact spacing,
//! the meter zones, the axes a font declares), and last `touches`.
//!
//! Not here: the contrast floors (ENGINE-06, which gets [`picture_extremes`] for pictures) and
//! the inside of raw CSS (ENGINE-07): this module checks only the size of raw CSS, that it is
//! text, and the secret scan.
//!
//! Pure: no I/O. The caller reads the pack's files and says which of them are links.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    ExtensionCompatibility, ExtensionCoreRange, PACK_INSTALL_RECORD_FILE, THEME_MANIFEST_FILE,
    THEME_PACK_ID_MAX_CHARS, THEME_PACK_ID_MIN_CHARS, THEME_PACK_SCHEMA_VERSION,
    THEME_REPORT_MAX_LISTED, ThemeAliasUse, ThemeAssetKind, ThemeAssetReport, ThemeBadAssetCause,
    ThemeLayerCount, ThemePackAsset, ThemePackManifest, ThemePackMode, ThemePackRefusal,
    ThemePackReport, ThemePackTheme, ThemePackTouch, ThemeRawCssReport, ThemeSizeUnit,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};

use crate::asset_measures::read_measures;
use crate::asset_probe::probe_file_type;
use crate::extension_pack::{
    NOT_A_VERSION, PackTextProblem, check_pack_core_range, check_pack_manifest_text,
    check_pack_text, extension_compatibility, is_safe_pack_file_name, is_windows_device_name,
    parse_core_version, parse_running_core_version,
};
use crate::flow_portability::collect_secret_pattern_hits;
use crate::theme_contract::{FieldSpec, PartSpec, ThemeContract, ValueType};
use crate::theme_values::{
    AssetId, Bounds, Color, Easing, FontAxes, FontFamily, FontWeight, Gradient, Length, LengthUnit,
    MAX_SHADOWS, PathData, RefGroup, ShadowList, Time, TokenRef, ValueError, ViewBox,
    number_from_json,
};

/// The longest description of a theme, in characters. The other texts of a manifest keep the
/// cap every pack kind shares; a description says more (the built-in pack's has 259).
pub const THEME_DESCRIPTION_MAX_CHARS: usize = 500;

/// The slots whose values are held against another slot (the prose rules of the meter zones):
/// the first may not be above the second, or under it.
const ZONE_RULES: [(&str, Zone, &str); 2] = [
    ("meter.critical-zone", Zone::AtMost, "meter.low-zone"),
    ("meter.good-zone", Zone::AtLeast, "meter.low-zone"),
];

/// Every touch, in the order the report lists layers.
const TOUCHES: [ThemePackTouch; 10] = [
    ThemePackTouch::Tokens,
    ThemePackTouch::Fonts,
    ThemePackTouch::Icons,
    ThemePackTouch::Parts,
    ThemePackTouch::Layout,
    ThemePackTouch::Graph,
    ThemePackTouch::Terminal,
    ThemePackTouch::Images,
    ThemePackTouch::Sounds,
    ThemePackTouch::RawCss,
];

/// The fields a manifest has, each with whether it is required and how its JSON is read.
/// Whether a JSON value reads as the type of one manifest field.
type FieldReader = fn(&Value) -> bool;

const MANIFEST_FIELDS: [(&str, bool, FieldReader); 18] = [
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
];

/// One file of a pack as the caller read it: its path inside the pack with `/` between the
/// parts, its bytes, and whether it is a link (a link is never followed: it is refused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePackEntry<'a> {
    pub path: &'a str,
    pub bytes: &'a [u8],
    pub link: bool,
}

/// What a check reads besides the pack.
#[derive(Clone, Copy, Debug)]
pub struct ThemeCheckContext<'a> {
    pub contract: &'a ThemeContract,
    /// The theme of the built-in pack, which every pack lies over: a reference cycle, the
    /// scrim's alpha and the meter zones are worked out through it.
    pub base: &'a ThemePackTheme,
    /// The running core's version.
    pub core_version: &'a str,
    /// The pack checked is the built-in one, which may take a reserved id.
    pub builtin: bool,
}

/// An asset that passed, as the compiler serves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedThemeAsset {
    pub id: String,
    pub kind: ThemeAssetKind,
    /// Its path inside the pack.
    pub file: String,
    /// Read from its first bytes, never from its name.
    pub media_type: &'static str,
    pub bytes: u32,
}

/// A pack that passed. The theme, icons and drawings are as the author wrote them, less what
/// this core does not know or never draws (unknown names, references to unknown tokens,
/// entries for a guarded surface the contract keeps), and with every alias written as the
/// name of today.
#[derive(Clone, Debug, PartialEq)]
pub struct CheckedThemePack {
    pub manifest: ThemePackManifest,
    pub compatibility: ExtensionCompatibility,
    pub theme: ThemePackTheme,
    pub icons: Option<Value>,
    pub vectors: Option<Value>,
    pub raw_css: Option<String>,
    /// What the pack changes, as the host found it; equal to the manifest's as sets.
    pub touches: Vec<ThemePackTouch>,
    pub assets: Vec<CheckedThemeAsset>,
    /// The contrast lists are left empty: ENGINE-06 fills them.
    pub report: ThemePackReport,
}

/// The darkest and the lightest luminance of a picture as drawn (`contrast_rules`,
/// `picture_extremes`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LuminanceExtremes {
    pub darkest: f64,
    pub lightest: f64,
}

/// The trim rule of `picture_extremes`, for the contrast check of ENGINE-06: with `n`
/// luminances and `k = floor(trim * n)`, the luminance number `k + 1` from the dark end and
/// number `k + 1` from the light end, so the `k` darkest and `k` lightest pixels are left out.
/// `None` for no pixel or a luminance that is not a finite number.
#[must_use]
pub fn picture_extremes(luminances: &[f64], trim: f64) -> Option<LuminanceExtremes> {
    if luminances.is_empty() || luminances.iter().any(|l| !l.is_finite()) || !trim.is_finite() {
        return None;
    }
    let mut sorted = luminances.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    // floor of a share of n, held so that the two ends never cross.
    let k = ((trim.clamp(0.0, 0.5) * n as f64).floor() as usize).min((n - 1) / 2);
    Some(LuminanceExtremes {
        darkest: *sorted.get(k)?,
        lightest: *sorted.get(n - 1 - k)?,
    })
}

type R<T> = Result<T, ThemePackRefusal>;

#[derive(Clone, Copy)]
enum Zone {
    AtMost,
    AtLeast,
}

fn reads_as<T: DeserializeOwned>(value: &Value) -> bool {
    serde_json::from_value::<T>(value.clone()).is_ok()
}

/// One step of a path into a JSON document.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Seg {
    Key(String),
    Index(usize),
}

/// Where a value sits: the file and the path inside it, both as it is shown (`#/a/b/0`) and as
/// keys to edit the document by. A key that is not a plain name is shown by its place in its
/// object (`#3`), so that no refusal repeats odd author text.
#[derive(Clone, Debug)]
struct At {
    file: String,
    segs: Vec<Seg>,
    shown: String,
}

impl At {
    fn root(file: &str) -> Self {
        Self {
            file: file.to_owned(),
            segs: Vec::new(),
            shown: String::new(),
        }
    }

    fn key(&self, key: &str, index: usize) -> Self {
        let mut next = self.clone();
        next.shown.push('/');
        if is_plain(key) {
            next.shown.push_str(key);
        } else {
            next.shown.push_str(&format!("#{index}"));
        }
        next.segs.push(Seg::Key(key.to_owned()));
        next
    }

    /// A key the contract names, which is always plain.
    fn field(&self, key: &str) -> Self {
        self.key(key, 0)
    }

    fn index(&self, index: usize) -> Self {
        let mut next = self.clone();
        next.shown.push_str(&format!("/{index}"));
        next.segs.push(Seg::Index(index));
        next
    }

    fn text(&self) -> String {
        format!("{}#{}", self.file, self.shown)
    }
}

fn is_plain(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn invalid(at: &At, reason: &str) -> ThemePackRefusal {
    ThemePackRefusal::InvalidValue {
        path: at.text(),
        reason: reason.to_owned(),
    }
}

fn manifest_invalid(field: &str, reason: &str) -> ThemePackRefusal {
    ThemePackRefusal::InvalidManifest {
        field: field.to_owned(),
        reason: reason.to_owned(),
    }
}

fn unreadable(detail: String) -> ThemePackRefusal {
    ThemePackRefusal::Unreadable { detail }
}

fn count_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn bytes_u32(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn json_number(n: f64) -> Number {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        Number::from(n as i64)
    } else {
        Number::from_f64(n).unwrap_or_else(|| Number::from(0))
    }
}

fn too_large(path: String, size: u64, max: u64, unit: ThemeSizeUnit) -> ThemePackRefusal {
    ThemePackRefusal::TooLarge {
        path,
        size: bytes_u32(size),
        max: bytes_u32(max),
        unit,
    }
}

fn out_of_bounds(at: &At, min: f64, max: f64, items: bool) -> ThemePackRefusal {
    ThemePackRefusal::OutOfBounds {
        path: at.text(),
        min: json_number(min),
        max: json_number(max),
        items,
    }
}

fn items_out_of_bounds(at: &At, min: usize, max: usize) -> ThemePackRefusal {
    ThemePackRefusal::OutOfBounds {
        path: at.text(),
        min: Number::from(min),
        max: Number::from(max),
        items: true,
    }
}

/// The refusal a parser's error answers. None of them repeats the value.
fn value_error(error: ValueError, value: &Value, at: &At) -> ThemePackRefusal {
    match error {
        ValueError::TooLong { max } => ThemePackRefusal::TooLarge {
            path: at.text(),
            size: count_u32(value.as_str().map_or(0, str::len)),
            max: count_u32(max),
            unit: ThemeSizeUnit::Bytes,
        },
        ValueError::OutOfBounds { min, max } => out_of_bounds(at, min, max, false),
        ValueError::TooMany { max } => items_out_of_bounds(at, 0, max),
        ValueError::Forbidden(_)
        | ValueError::Invalid(_)
        | ValueError::NotFinite
        | ValueError::Exponent
        | ValueError::UnknownToken => invalid(at, &sentence(&error.to_string())),
    }
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        format!("{}{}.", first.to_uppercase(), chars.as_str())
    })
}

fn object<'v>(value: &'v Value, at: &At) -> R<&'v Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| invalid(at, "It is not an object."))
}

fn text<'v>(value: &'v Value, at: &At) -> R<&'v str> {
    value.as_str().ok_or_else(|| invalid(at, "It is not text."))
}

fn bounds(spec: &FieldSpec) -> Bounds {
    Bounds::new(
        spec.min.unwrap_or(f64::NEG_INFINITY),
        spec.max.unwrap_or(f64::INFINITY),
    )
}

fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-9,
        _ => a == b,
    }
}

fn is_pack_name(name: &str) -> bool {
    AssetId::parse(name).is_ok()
}

const fn kind_name(kind: ThemeAssetKind) -> &'static str {
    match kind {
        ThemeAssetKind::Font => "font",
        ThemeAssetKind::Image => "image",
        ThemeAssetKind::Sound => "sound",
    }
}

/// What the walk found besides refusals: unknown names, aliases, the edits that clean the
/// documents, and how many entries of each layer apply.
#[derive(Default)]
struct Notes {
    unknown: Vec<String>,
    aliases: Vec<ThemeAliasUse>,
    drop: Vec<(String, Vec<Seg>)>,
    renames: Vec<(String, Vec<Seg>, String)>,
    applied: BTreeMap<ThemePackTouch, u32>,
}

/// A point to go back to when a form of a one-of does not fit.
type Mark = (usize, usize, usize, usize);

impl Notes {
    fn unknown(&mut self, at: &At) {
        self.unknown.push(at.text());
        self.drop(at);
    }

    fn drop(&mut self, at: &At) {
        self.drop.push((at.file.clone(), at.segs.clone()));
    }

    fn alias(&mut self, at: &At, name: &str) {
        self.aliases.push(ThemeAliasUse {
            path: at.text(),
            name: name.to_owned(),
        });
        self.renames
            .push((at.file.clone(), at.segs.clone(), name.to_owned()));
    }

    fn apply(&mut self, touch: ThemePackTouch) {
        *self.applied.entry(touch).or_insert(0) += 1;
    }

    fn mark(&self) -> Mark {
        (
            self.unknown.len(),
            self.aliases.len(),
            self.drop.len(),
            self.renames.len(),
        )
    }

    fn rewind(&mut self, (unknown, aliases, drop, renames): Mark) {
        self.unknown.truncate(unknown);
        self.aliases.truncate(aliases);
        self.drop.truncate(drop);
        self.renames.truncate(renames);
    }
}

/// What the manifest says of one asset, once its bytes passed.
struct AssetFacts {
    kind: ThemeAssetKind,
    format: &'static str,
    axes: Vec<String>,
}

/// A token the theme names itself.
struct CustomToken {
    group: String,
    values: Vec<(At, Value)>,
}

/// Specs the contract writes in pieces, put together once.
struct Extra {
    picture: BTreeMap<String, FieldSpec>,
    backdrop: BTreeMap<String, FieldSpec>,
    art_vector: BTreeMap<String, FieldSpec>,
    sound: FieldSpec,
    fills: FieldSpec,
}

impl Extra {
    fn new(c: &ThemeContract) -> Self {
        let picture = c.assets.picture.clone();
        let mut backdrop = picture.clone();
        backdrop.extend(c.assets.backdrop.clone());
        let vector = FieldSpec {
            required: true,
            ..FieldSpec::of(ValueType::Vector)
        };
        let fill = FieldSpec {
            values: c
                .graph
                .chart_fills
                .iter()
                .map(|f| Value::String(f.clone()))
                .collect(),
            ..FieldSpec::of(ValueType::Choice)
        };
        Self {
            picture,
            backdrop,
            art_vector: BTreeMap::from([("vector".to_owned(), vector)]),
            sound: FieldSpec {
                asset_kind: Some("sound".to_owned()),
                ..FieldSpec::of(ValueType::Asset)
            },
            fills: FieldSpec {
                items: Some(Box::new(fill)),
                max_items: c.graph.chart_series.max_items,
                ..FieldSpec::of(ValueType::List)
            },
        }
    }
}

/// Where a style block applies: the state it is written for, and the variant, size, tone,
/// kind or status it sits under.
#[derive(Clone, Copy)]
struct Place<'p> {
    state: Option<&'p str>,
    dim: Option<(&'p str, &'p str)>,
}

struct Walk<'a> {
    c: &'a ThemeContract,
    extra: &'a Extra,
    assets: &'a BTreeMap<String, AssetFacts>,
    theme_file: String,
    drawings: BTreeSet<String>,
    sprites: BTreeSet<String>,
    custom: BTreeMap<String, CustomToken>,
    notes: Notes,
    /// A part style or an effect is read: a custom number or length may stand for a value.
    custom_ok: bool,
    /// The flags of the part whose style block is read.
    part_flags: Option<&'a BTreeSet<String>>,
    /// The box of the drawing whose paths are read.
    view: Option<ViewBox>,
    /// The fallbacks the font being read may name, where fewer than every one.
    font_fallbacks: Option<&'a [String]>,
}

impl<'a> Walk<'a> {
    fn value(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        if spec.per_mode
            && let Value::Object(map) = v
        {
            if map.len() != 2 || !map.contains_key("light") || !map.contains_key("dark") {
                return Err(invalid(
                    at,
                    "It is one value, or { light, dark } with a value for each mode.",
                ));
            }
            let mut kept = true;
            for (mode, value) in map {
                kept &= self.value_once(spec, value, &at.field(mode))?;
            }
            return Ok(kept);
        }
        self.value_once(spec, v, at)
    }

    /// Checks one value against its spec. `Ok(false)` means the value names something this
    /// core does not know: it was reported, and its container leaves it out.
    fn value_once(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let c = self.c;
        let fail = |e: ValueError| value_error(e, v, at);
        match &spec.ty {
            ValueType::Number | ValueType::Integer => self.number(spec, v, at),
            ValueType::Boolean => {
                if v.is_boolean() {
                    Ok(true)
                } else {
                    Err(invalid(at, "It is not true or false."))
                }
            }
            ValueType::Choice => self.choice(spec, v, at),
            ValueType::List => self.list(spec, v, at),
            ValueType::Object => {
                let map = object(v, at)?;
                self.fields(&spec.fields, &spec.exactly_one_of, map, at)
            }
            ValueType::OneOf => self.one_of(spec, v, at),
            ValueType::Length => self.length(spec, v, at),
            ValueType::Time => Time::from_json(v, bounds(spec)).map(|_| true).map_err(fail),
            ValueType::Corners => self.corners(spec, v, at),
            ValueType::Color => self.color(v, at, false),
            ValueType::TokenColor => self.color(v, at, true),
            ValueType::Easing => Easing::parse(text(v, at)?).map(|_| true).map_err(fail),
            ValueType::Animation => self.animation(v, at),
            ValueType::Shadow => self.shadow(spec, v, at),
            ValueType::Gradient => self.gradient(spec, v, at),
            ValueType::Font => self.font(v, at).map(|_| true),
            ValueType::FontFamily => FontFamily::parse(text(v, at)?).map(|_| true).map_err(fail),
            ValueType::FontWeight => self.font_weight(spec, v, at),
            ValueType::FontAxes => FontAxes::from_json(v).map(|_| true).map_err(fail),
            ValueType::Path => {
                let view = self
                    .view
                    .ok_or_else(|| invalid(at, "Path data is read only inside a drawing."))?;
                PathData::parse(text(v, at)?, view)
                    .map(|_| true)
                    .map_err(fail)
            }
            ValueType::ViewBox => self.view_box(v, at).map(|_| true),
            ValueType::Asset => self.asset(spec, v, at),
            ValueType::Vector => self.vector(v, at),
            ValueType::VectorColor => self.vector_color(v, at),
            ValueType::Effect(name) => match c.effects.get(name) {
                Some(effect) => self.value(&effect.value, v, at),
                None => Err(invalid(at, "It is in no form the contract gives.")),
            },
        }
    }

    fn number(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        if self.custom_ok
            && let Some(t) = v.as_str()
            && t.trim_start().starts_with('{')
        {
            return self.custom_use("number", spec, v, at);
        }
        let n = number_from_json(v, bounds(spec)).map_err(|e| value_error(e, v, at))?;
        if spec.ty == ValueType::Integer && n.to_f64().fract() != 0.0 {
            return Err(invalid(at, "It is not a whole number."));
        }
        Ok(true)
    }

    fn length(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let unit = match spec.unit.as_deref() {
            Some("rem") => LengthUnit::Rem,
            Some("%") => LengthUnit::Percent,
            Some(_) | None => LengthUnit::Px,
        };
        if self.custom_ok
            && unit == LengthUnit::Px
            && let Some(t) = v.as_str()
            && t.trim_start().starts_with('{')
        {
            return self.custom_use("length", spec, v, at);
        }
        Length::from_json(v, unit, bounds(spec))
            .map(|_| true)
            .map_err(|e| value_error(e, v, at))
    }

    /// `{custom.<name>}` as the whole value of a number or a length of a part style or an
    /// effect: the token must be of that group, and its value in each mode must pass the
    /// field it stands for.
    fn custom_use(&mut self, group: &str, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let token = TokenRef::parse(text(v, at)?).map_err(|e| value_error(e, v, at))?;
        if token.group() != RefGroup::Custom {
            return Err(invalid(at, "Only a custom token may stand for this value."));
        }
        let values = match self.custom.get(token.name()) {
            None => {
                return Err(invalid(
                    at,
                    "It names a custom token the theme does not give.",
                ));
            }
            Some(t) if t.group != group => {
                return Err(invalid(at, "It names a custom token of another group."));
            }
            Some(t) => t.values.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>(),
        };
        self.custom_ok = false;
        let checked = values
            .iter()
            .try_for_each(|value| self.value_once(spec, value, at).map(|_| ()));
        self.custom_ok = true;
        checked.map(|()| true)
    }

    fn choice(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        if !spec.allows(v) {
            return Err(invalid(
                at,
                "It is not one of the values the contract gives.",
            ));
        }
        if let Some(name) = v.as_str()
            && let Some(flag) = spec.value_flags.get(name)
            && let Some(flags) = self.part_flags
            && !flags.contains(flag)
        {
            return Err(invalid(
                at,
                "This part does not take this value: it lacks the flag for it.",
            ));
        }
        Ok(true)
    }

    fn list(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let items = v
            .as_array()
            .ok_or_else(|| invalid(at, "It is not a list."))?;
        let (min, max) = (
            spec.min_items.unwrap_or(0),
            spec.max_items.unwrap_or(usize::MAX),
        );
        if items.len() < min || items.len() > max {
            return Err(items_out_of_bounds(at, min, max));
        }
        let Some(item) = spec.items.as_deref() else {
            return Ok(true);
        };
        let mut kept = true;
        for (i, x) in items.iter().enumerate() {
            kept &= self.value(item, x, &at.index(i))?;
        }
        Ok(kept)
    }

    /// The fields of an object: each one checked, an unknown one reported and left out, a
    /// missing one refused when it is required (or read under `only_with` with no default),
    /// and `exactly_one_of` held. `Ok(false)` when a required field was left out because it
    /// names something unknown: the object cannot be drawn without it.
    fn fields(
        &mut self,
        specs: &BTreeMap<String, FieldSpec>,
        one_of: &[String],
        map: &Map<String, Value>,
        at: &At,
    ) -> R<bool> {
        let mut kept = true;
        for (i, (key, v)) in map.iter().enumerate() {
            let here = at.key(key, i);
            let Some(spec) = specs.get(key) else {
                self.notes.unknown(&here);
                continue;
            };
            if !spec.only_with.is_empty() && !active(spec, map, specs) {
                return Err(invalid(
                    &here,
                    "It is read only while another field has a value it goes with.",
                ));
            }
            if !self.value(spec, v, &here)? {
                self.notes.drop(&here);
                kept &= !spec.required;
            }
        }
        for (key, spec) in specs {
            if map.contains_key(key) {
                continue;
            }
            let needed = spec.required
                || (!spec.only_with.is_empty()
                    && spec.default.is_none()
                    && !spec.left_out
                    && active(spec, map, specs));
            if needed {
                return Err(invalid(&at.field(key), "It is missing."));
            }
        }
        if !one_of.is_empty() && one_of.iter().filter(|k| map.contains_key(*k)).count() != 1 {
            return Err(invalid(
                at,
                "It sets exactly one of the fields the contract names for it.",
            ));
        }
        Ok(kept)
    }

    /// A value of several forms: a choice that holds it, else the forms its `kind` names,
    /// else the forms of its JSON shape, tried in order.
    fn one_of(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let c = self.c;
        let forms: Vec<&FieldSpec> = spec.forms.values().collect();
        if let Some(choice) = forms
            .iter()
            .find(|f| f.ty == ValueType::Choice && f.allows(v))
        {
            return self.value_once(choice, v, at);
        }
        let kind = v.get("kind").and_then(Value::as_str);
        let candidates: Vec<&FieldSpec> = forms
            .into_iter()
            .filter(|f| match kind {
                Some(kind) => kind_matches(c, f, kind),
                None => shape_matches(c, f, v),
            })
            .collect();
        let mut first = None;
        for form in candidates {
            let mark = self.notes.mark();
            match self.value(form, v, at) {
                Ok(kept) => return Ok(kept),
                Err(refusal) => {
                    self.notes.rewind(mark);
                    first.get_or_insert(refusal);
                }
            }
        }
        Err(first.unwrap_or_else(|| invalid(at, "It is in none of the forms the contract gives.")))
    }

    fn corners(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let read = |x: &Value, at: &At| {
            Length::from_json(x, LengthUnit::Px, bounds(spec))
                .map(|_| ())
                .map_err(|e| value_error(e, x, at))
        };
        match v {
            Value::Array(items) if items.len() == 4 => {
                for (i, x) in items.iter().enumerate() {
                    read(x, &at.index(i))?;
                }
            }
            Value::Array(_) => {
                return Err(invalid(
                    at,
                    "Corners are one length, or a list of four lengths.",
                ));
            }
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_) => {
                read(v, at)?;
            }
        }
        Ok(true)
    }

    fn color(&mut self, v: &Value, at: &At, token_only: bool) -> R<bool> {
        let color = Color::parse(text(v, at)?).map_err(|e| value_error(e, v, at))?;
        match color {
            Color::Oklch(_) if token_only => Err(invalid(
                at,
                "It is a token reference here, such as {color.primary}, never a literal color.",
            )),
            Color::Oklch(_) => Ok(true),
            Color::Ref { token, .. } => self.reference(&token, at),
        }
    }

    /// A reference to a color token or to a custom color. An unknown color token is reported
    /// and its value left out; a custom name the theme does not give is the theme's own error.
    fn reference(&mut self, token: &TokenRef, at: &At) -> R<bool> {
        let c = self.c;
        match token.group() {
            RefGroup::Color => {
                if c.token("color", token.name()).is_some() {
                    Ok(true)
                } else {
                    self.notes.unknown.push(at.text());
                    Ok(false)
                }
            }
            RefGroup::Custom => match self.custom.get(token.name()) {
                Some(t) if t.group == "color" => Ok(true),
                Some(_) => Err(invalid(at, "It names a custom token of another group.")),
                None => Err(invalid(
                    at,
                    "It names a custom token the theme does not give.",
                )),
            },
        }
    }

    fn animation(&mut self, v: &Value, at: &At) -> R<bool> {
        let c = self.c;
        let named = |name: &Value, at: &At| match name.as_str() {
            Some(n) if c.value_types.animations.contains_key(n) => Ok(n.to_owned()),
            Some(_) | None => Err(invalid(at, "It names no animation of the contract.")),
        };
        match v {
            Value::String(_) => named(v, at).map(|_| true),
            Value::Object(map) => {
                let name_at = at.field("name");
                let name = named(
                    map.get("name")
                        .ok_or_else(|| invalid(&name_at, "It is missing."))?,
                    &name_at,
                )?;
                for (i, (key, x)) in map.iter().enumerate() {
                    let here = at.key(key, i);
                    match key.as_str() {
                        "name" => {}
                        "period" => {
                            let period = c
                                .value_types
                                .animations
                                .get(&name)
                                .and_then(|a| a.period)
                                .ok_or_else(|| invalid(&here, "This animation has no period."))?;
                            Time::from_json(x, Bounds::new(period[0], period[1]))
                                .map_err(|e| value_error(e, x, &here))?;
                        }
                        "steps" => {
                            self.value(&c.value_types.animation_steps, x, &here)?;
                        }
                        _ => self.notes.unknown(&here),
                    }
                }
                Ok(true)
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => Err(invalid(
                at,
                "It is the name of an animation, or { name, period, steps }.",
            )),
        }
    }

    fn shadow(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let layers = v
            .as_array()
            .ok_or_else(|| invalid(at, "A shadow is a list of layers."))?;
        let max = spec.max_layers.unwrap_or(MAX_SHADOWS);
        if layers.len() > max {
            return Err(items_out_of_bounds(at, 0, max));
        }
        let mut kept = true;
        for (i, layer) in layers.iter().enumerate() {
            let here = at.index(i);
            if let Some(map) = layer.as_object()
                && let Some(field) = spec.without.iter().find(|w| map.contains_key(*w))
            {
                return Err(invalid(
                    &here.field(field),
                    "This shadow takes no such field.",
                ));
            }
            let read = ShadowList::from_json(&Value::Array(vec![layer.clone()]))
                .map_err(|e| value_error(e, layer, &here))?;
            for shadow in &read.0 {
                if let Color::Ref { token, .. } = &shadow.color {
                    kept &= self.reference(token, &here.field("color"))?;
                }
            }
        }
        Ok(kept)
    }

    fn gradient(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        if spec.none && v.as_str() == Some("none") {
            return Ok(true);
        }
        let gradient = Gradient::from_json(v).map_err(|e| value_error(e, v, at))?;
        let mut kept = true;
        for (i, stop) in gradient.stops.iter().enumerate() {
            if let Color::Ref { token, .. } = &stop.color {
                kept &= self.reference(token, &at.field("stops").index(i).field("color"))?;
            }
        }
        Ok(kept)
    }

    /// A font: `{font.<role>}`, or an object of faces, local families and a fallback.
    fn font(&mut self, v: &Value, at: &At) -> R<()> {
        let c = self.c;
        match v {
            Value::String(t) => {
                let role = t
                    .trim()
                    .strip_prefix("{font.")
                    .and_then(|r| r.strip_suffix('}'))
                    .ok_or_else(|| invalid(at, "A font is an object, or {font.<role>}."))?;
                if c.tokens.get("font").is_some_and(|g| g.contains_key(role)) {
                    Ok(())
                } else {
                    Err(invalid(
                        at,
                        "It names a font role the contract does not have.",
                    ))
                }
            }
            Value::Object(map) => {
                self.fields(&c.value_types.font, &[], map, at)?;
                if let Some(allowed) = self.font_fallbacks
                    && let Some(fallback) = map.get("fallback").and_then(Value::as_str)
                    && !allowed.iter().any(|a| a == fallback)
                {
                    return Err(invalid(
                        &at.field("fallback"),
                        "This font takes only the fallbacks the contract names for it.",
                    ));
                }
                Ok(())
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
                Err(invalid(at, "A font is an object, or {font.<role>}."))
            }
        }
    }

    fn font_weight(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let weight = FontWeight::from_json(v).map_err(|e| value_error(e, v, at))?;
        let n = f64::from(weight.get());
        let b = bounds(spec);
        if n < b.min || n > b.max {
            return Err(out_of_bounds(at, b.min, b.max, false));
        }
        Ok(true)
    }

    fn view_box(&mut self, v: &Value, at: &At) -> R<ViewBox> {
        let items = v
            .as_array()
            .filter(|items| items.len() == 4)
            .ok_or_else(|| invalid(at, "A view box is a list of four numbers."))?;
        let mut n = [0.0; 4];
        for (i, ((x, side), slot)) in items
            .iter()
            .zip(self.c.value_types.view_box)
            .zip(n.iter_mut())
            .enumerate()
        {
            *slot = number_from_json(x, Bounds::new(side[0], side[1]))
                .map_err(|e| value_error(e, x, &at.index(i)))?
                .to_f64();
        }
        let [min_x, min_y, width, height] = n;
        ViewBox::new(min_x, min_y, width, height).map_err(|e| value_error(e, v, at))
    }

    fn asset(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let id = text(v, at)?;
        AssetId::parse(id).map_err(|e| value_error(e, v, at))?;
        let facts = self
            .assets
            .get(id)
            .ok_or_else(|| invalid(at, "It names an asset the manifest does not list."))?;
        if let Some(kind) = &spec.asset_kind
            && kind_name(facts.kind) != kind
        {
            return Err(invalid(at, "It names an asset of another kind."));
        }
        if !spec.formats.is_empty() && !spec.formats.iter().any(|f| f == facts.format) {
            return Err(invalid(
                at,
                "This place does not take a file of that format.",
            ));
        }
        Ok(true)
    }

    fn vector(&mut self, v: &Value, at: &At) -> R<bool> {
        let id = text(v, at)?;
        if self.drawings.contains(id) {
            Ok(true)
        } else {
            Err(invalid(
                at,
                "It names a drawing vectors.json does not hold.",
            ))
        }
    }

    fn vector_color(&mut self, v: &Value, at: &At) -> R<bool> {
        let name = text(v, at)?;
        if name.contains(['{', '}']) {
            return Err(invalid(
                at,
                "A drawing color is a bare name, such as foreground, without braces.",
            ));
        }
        if name == "none" || name == "current" {
            return Ok(true);
        }
        if let Some(custom) = name.strip_prefix("custom.") {
            return match self.custom.get(custom) {
                Some(t) if t.group == "color" => Ok(true),
                Some(_) | None => Err(invalid(
                    at,
                    "It names a custom color the theme does not give.",
                )),
            };
        }
        if self.c.token("color", name).is_some() {
            Ok(true)
        } else if is_pack_name(name) {
            self.notes.unknown.push(at.text());
            Ok(false)
        } else {
            Err(invalid(at, "It is not the name of a color."))
        }
    }

    // ----- theme.json -----

    fn theme(&mut self, theme: &Map<String, Value>) -> R<()> {
        let root = At::root(&self.theme_file);
        for (i, (key, v)) in theme.iter().enumerate() {
            let at = root.key(key, i);
            match key.as_str() {
                "tokens" => self.tokens(object(v, &at)?, &at)?,
                "parts" => self.parts(object(v, &at)?, &at)?,
                "slots" => self.slots(object(v, &at)?, &at)?,
                "graph" => self.graph(object(v, &at)?, &at)?,
                "terminal" => self.terminal(object(v, &at)?, &at)?,
                "art" => self.art(object(v, &at)?, &at)?,
                "sprites" => self.sprites(object(v, &at)?, &at)?,
                "annotations" => self.annotations(object(v, &at)?, &at)?,
                "sounds" => self.sounds(object(v, &at)?, &at)?,
                _ => self.notes.unknown(&at),
            }
        }
        Ok(())
    }

    /// The theme's own tokens, read before anything that may refer to them. Names first,
    /// then values, so a custom color may refer to one given later.
    fn custom_tokens(&mut self, theme: &Map<String, Value>) -> R<()> {
        let c = self.c;
        let Some(tokens) = theme.get("tokens").and_then(Value::as_object) else {
            return Ok(());
        };
        let root = At::root(&self.theme_file).field("tokens");
        for (i, (block, groups)) in tokens.iter().enumerate() {
            let Some(custom) = groups.get("custom") else {
                continue;
            };
            if !c.token_blocks.contains(block) {
                continue;
            }
            let at_c = root.key(block, i).field("custom");
            for (j, (group, names)) in object(custom, &at_c)?.iter().enumerate() {
                let at_g = at_c.key(group, j);
                if !c.custom_tokens.groups.contains_key(group) {
                    self.notes.unknown(&at_g);
                    continue;
                }
                for (k, (name, v)) in object(names, &at_g)?.iter().enumerate() {
                    let at_n = at_g.key(name, k);
                    if !is_pack_name(name) {
                        return Err(invalid(
                            &at_n,
                            "A custom token's name is a pack name: a lowercase letter, then lowercase letters, digits, - or _.",
                        ));
                    }
                    match self.custom.get_mut(name) {
                        Some(t) if t.group != *group => {
                            return Err(invalid(
                                &at_n,
                                "A custom token's name is given once, whatever its group.",
                            ));
                        }
                        Some(t) => t.values.push((at_n, v.clone())),
                        None => {
                            self.custom.insert(
                                name.clone(),
                                CustomToken {
                                    group: group.clone(),
                                    values: vec![(at_n, v.clone())],
                                },
                            );
                        }
                    }
                }
            }
        }
        if self.custom.len() > c.custom_tokens.max {
            return Err(too_large(
                root.text(),
                self.custom.len() as u64,
                c.custom_tokens.max as u64,
                ThemeSizeUnit::Entries,
            ));
        }
        let values: Vec<(String, At, Value)> = self
            .custom
            .values()
            .flat_map(|t| {
                t.values
                    .iter()
                    .map(|(at, v)| (t.group.clone(), at.clone(), v.clone()))
            })
            .collect();
        for (group, at, v) in values {
            let Some(spec) = c.custom_tokens.groups.get(&group) else {
                continue;
            };
            if self.value_once(spec, &v, &at)? {
                self.notes.apply(ThemePackTouch::Tokens);
            } else {
                self.notes.drop(&at);
            }
        }
        Ok(())
    }

    fn tokens(&mut self, blocks: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (block, groups)) in blocks.iter().enumerate() {
            let at_b = at.key(block, i);
            if !c.token_blocks.contains(block) {
                self.notes.unknown(&at_b);
                continue;
            }
            for (j, (group, keys)) in object(groups, &at_b)?.iter().enumerate() {
                let at_g = at_b.key(group, j);
                if group == "custom" {
                    continue;
                }
                let Some(specs) = c.tokens.get(group) else {
                    self.notes.unknown(&at_g);
                    continue;
                };
                for (k, (key, v)) in object(keys, &at_g)?.iter().enumerate() {
                    let at_k = at_g.key(key, k);
                    let spec = match specs.get(key) {
                        Some(spec) => spec,
                        None => match alias_of(&c.aliases.tokens, group, key)
                            .and_then(|canon| specs.get_key_value(canon))
                        {
                            Some((canon, spec)) => {
                                self.notes.alias(&at_k, canon);
                                spec
                            }
                            None => {
                                self.notes.unknown(&at_k);
                                continue;
                            }
                        },
                    };
                    let kept = if group == "font" {
                        self.font(v, &at_k).map(|_| true)?
                    } else {
                        self.value(&spec.field, v, &at_k)?
                    };
                    if !kept {
                        self.notes.drop(&at_k);
                    } else if group == "font" {
                        self.notes.apply(ThemePackTouch::Fonts);
                    } else {
                        self.notes.apply(ThemePackTouch::Tokens);
                    }
                }
            }
        }
        Ok(())
    }

    fn parts(&mut self, parts: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (name, entry)) in parts.iter().enumerate() {
            let here = at.key(name, i);
            let (name, part) = match c.parts.get_key_value(name) {
                Some(found) => found,
                None => match c
                    .aliases
                    .parts
                    .get(name)
                    .and_then(|canon| c.parts.get_key_value(canon))
                {
                    Some(found) => {
                        self.notes.alias(&here, found.0);
                        found
                    }
                    None => {
                        self.notes.unknown(&here);
                        continue;
                    }
                },
            };
            if part.surface.is_some() && !c.guarded.part_styles {
                // Drawn inside a guarded surface, which takes no part style of a theme.
                self.notes.drop(&here);
                continue;
            }
            self.part_entry(name, part, object(entry, &here)?, &here)?;
        }
        Ok(())
    }

    fn part_entry(
        &mut self,
        name: &str,
        part: &'a PartSpec,
        entry: &Map<String, Value>,
        at: &At,
    ) -> R<()> {
        let c = self.c;
        let place = |state, dim| Place { state, dim };
        for (i, (key, v)) in entry.iter().enumerate() {
            let here = at.key(key, i);
            if key == "base" {
                self.block(name, part, v, &here, place(None, None))?;
            } else if part.states.iter().any(|s| s == key) {
                self.block(name, part, v, &here, place(Some(key), None))?;
            } else if let Some(values) = part.dimension(key)
                && c.part_style.dimensions.iter().any(|d| d == key)
            {
                for (j, (value, sub)) in object(v, &here)?.iter().enumerate() {
                    let at_v = here.key(value, j);
                    if !values.iter().any(|x| x == value) {
                        self.notes.unknown(&at_v);
                        continue;
                    }
                    for (k, (state, block)) in object(sub, &at_v)?.iter().enumerate() {
                        let at_s = at_v.key(state, k);
                        let state = if state == "base" {
                            None
                        } else if part.states.iter().any(|s| s == state) {
                            Some(state.as_str())
                        } else {
                            self.notes.unknown(&at_s);
                            continue;
                        };
                        self.block(name, part, block, &at_s, place(state, Some((key, value))))?;
                    }
                }
            } else {
                self.notes.unknown(&here);
            }
        }
        Ok(())
    }

    fn block(
        &mut self,
        name: &str,
        part: &'a PartSpec,
        v: &Value,
        at: &At,
        place: Place<'_>,
    ) -> R<()> {
        let map = object(v, at)?;
        self.part_flags = Some(&part.flags);
        self.custom_ok = true;
        let checked = self.block_properties(name, part, map, at, place);
        self.part_flags = None;
        self.custom_ok = false;
        checked
    }

    fn block_properties(
        &mut self,
        name: &str,
        part: &PartSpec,
        map: &Map<String, Value>,
        at: &At,
        place: Place<'_>,
    ) -> R<()> {
        let c = self.c;
        let in_states =
            |states: &[String]| place.state.is_some_and(|s| states.iter().any(|x| x == s));
        for (i, (key, v)) in map.iter().enumerate() {
            let here = at.key(key, i);
            if key.starts_with('-')
                || key.contains([
                    '&', ':', '@', '.', '[', ']', '>', '+', '~', '*', '#', '(', ')', ',', ' ', '!',
                ])
            {
                return Err(invalid(
                    &here,
                    "A style block holds the contract's properties only: no selector, at-rule or custom property.",
                ));
            }
            if c.part_style.refused.iter().any(|r| r == key) {
                return Err(invalid(
                    &here,
                    "The style language never sets this property.",
                ));
            }
            let kept = if let Some(property) = c.part_style.properties.get(key) {
                if let Some(flag) = &property.flag
                    && !part.flags.contains(flag)
                {
                    return Err(invalid(
                        &here,
                        "This part does not take this property: it lacks the flag for it.",
                    ));
                }
                if !property.states.is_empty() && !in_states(&property.states) {
                    return Err(invalid(
                        &here,
                        "This property is set only in the states the contract names for it.",
                    ));
                }
                self.value(property, v, &here)?
            } else if let Some(effect) = c.effects.get(key) {
                let flagged = part.flags.contains(&effect.flag)
                    || effect
                        .or_state
                        .as_deref()
                        .is_some_and(|s| place.state == Some(s));
                if !flagged {
                    return Err(invalid(
                        &here,
                        "This part does not take this effect: it lacks the flag for it.",
                    ));
                }
                if !effect.states.is_empty() && !in_states(&effect.states) {
                    return Err(invalid(
                        &here,
                        "This effect is set only in the states the contract names for it.",
                    ));
                }
                if !effect.parts.is_empty() && !effect.parts.iter().any(|p| p == name) {
                    return Err(invalid(
                        &here,
                        "Only the parts the contract names take this effect.",
                    ));
                }
                if effect.never.iter().any(|p| p == name) {
                    return Err(invalid(&here, "This part never takes this effect."));
                }
                if let Some(only) = part.only.get(key)
                    && !in_place(only, place)
                {
                    return Err(invalid(
                        &here,
                        "This part takes this effect only in the places the contract names.",
                    ));
                }
                self.value(&effect.value, v, &here)?
            } else {
                self.notes.unknown.push(here.text());
                false
            };
            if kept {
                self.notes.apply(ThemePackTouch::Parts);
            } else {
                self.notes.drop(&here);
            }
        }
        Ok(())
    }

    fn slots(&mut self, slots: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (name, v)) in slots.iter().enumerate() {
            let here = at.key(name, i);
            let (name, slot) = match c.slots.get_key_value(name) {
                Some(found) => found,
                None => match c
                    .aliases
                    .slots
                    .get(name)
                    .and_then(|canon| c.slots.get_key_value(canon))
                {
                    Some(found) => {
                        self.notes.alias(&here, found.0);
                        found
                    }
                    None => {
                        self.notes.unknown(&here);
                        continue;
                    }
                },
            };
            if slot.guarded && !c.guarded.slots.contains(name) {
                // A guarded surface keeps the built-in arrangement.
                self.notes.drop(&here);
                continue;
            }
            if self.value(&slot.value, v, &here)? {
                self.notes.apply(ThemePackTouch::Layout);
            } else {
                self.notes.drop(&here);
            }
        }
        Ok(())
    }

    fn graph(&mut self, graph: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        let extra = self.extra;
        for (i, (key, v)) in graph.iter().enumerate() {
            let here = at.key(key, i);
            match key.as_str() {
                "background" => {
                    let kept = self.fields(&c.graph.background, &[], object(v, &here)?, &here)?;
                    self.applied(kept, ThemePackTouch::Graph, &here);
                }
                "ports" => {
                    let kept = self.fields(&c.graph.port, &[], object(v, &here)?, &here)?;
                    self.applied(kept, ThemePackTouch::Graph, &here);
                }
                "edges" => {
                    for (j, (kind, entry)) in object(v, &here)?.iter().enumerate() {
                        let at_k = here.key(kind, j);
                        if *kind == c.graph.edge_all || c.graph.edge_kinds.contains(kind) {
                            self.edge(object(entry, &at_k)?, &at_k)?;
                        } else {
                            self.notes.unknown(&at_k);
                        }
                    }
                }
                "charts" => {
                    for (j, (field, x)) in object(v, &here)?.iter().enumerate() {
                        let at_f = here.key(field, j);
                        let kept = match field.as_str() {
                            "series" => self.value(&c.graph.chart_series, x, &at_f)?,
                            "fills" => self.value(&extra.fills, x, &at_f)?,
                            _ => {
                                self.notes.unknown.push(at_f.text());
                                false
                            }
                        };
                        self.applied(kept, ThemePackTouch::Graph, &at_f);
                    }
                }
                _ => self.notes.unknown(&here),
            }
        }
        Ok(())
    }

    fn applied(&mut self, kept: bool, touch: ThemePackTouch, at: &At) {
        if kept {
            self.notes.apply(touch);
        } else {
            self.notes.drop(at);
        }
    }

    fn edge(&mut self, entry: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (key, v)) in entry.iter().enumerate() {
            let here = at.key(key, i);
            let kept = if key == "path" {
                self.edge_path(v, &here)?
            } else if let Some(spec) = c.graph.paint.get(key) {
                self.value(spec, v, &here)?
            } else if c.graph.edge_states.contains(key) {
                self.fields(&c.graph.paint, &[], object(v, &here)?, &here)?
            } else {
                self.notes.unknown.push(here.text());
                false
            };
            self.applied(kept, ThemePackTouch::Graph, &here);
        }
        Ok(())
    }

    fn edge_path(&mut self, v: &Value, at: &At) -> R<bool> {
        let forms = &self.c.graph.path_forms;
        match v {
            Value::String(form) => match forms.get(form) {
                Some(fields) if fields.values().any(|f| f.required) => Err(invalid(
                    at,
                    "This path form needs fields of its own: write it as { kind, ... }.",
                )),
                Some(_) => Ok(true),
                None => Err(invalid(at, "It names no path form of the contract.")),
            },
            Value::Object(map) => {
                let kind_at = at.field("kind");
                let form = map
                    .get("kind")
                    .ok_or_else(|| invalid(&kind_at, "It is missing."))?;
                let fields = forms
                    .get(text(form, &kind_at)?)
                    .ok_or_else(|| invalid(&kind_at, "It names no path form of the contract."))?;
                let mut rest = map.clone();
                rest.remove("kind");
                self.fields(fields, &[], &rest, at)
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => Err(invalid(
                at,
                "A path is the name of a form, or { kind, ... }.",
            )),
        }
    }

    fn terminal(&mut self, terminal: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (key, v)) in terminal.iter().enumerate() {
            let here = at.key(key, i);
            let kept = if key == "font" {
                self.font_fallbacks =
                    Some(c.terminal.font_fallbacks.as_slice()).filter(|f| !f.is_empty());
                let read = self.font(v, &here);
                self.font_fallbacks = None;
                read.map(|_| true)?
            } else if let Some(spec) = c.terminal.fields.get(key) {
                self.value(spec, v, &here)?
            } else {
                self.notes.unknown.push(here.text());
                false
            };
            self.applied(kept, ThemePackTouch::Terminal, &here);
        }
        Ok(())
    }

    /// What fills each art slot. The contract names the slots and what each takes but not the
    /// section's JSON (a gap reported to the orchestrator); this reads `art: { <slot>: { image,
    /// ...picture fields } | { vector } | { sprite } }`, the backdrop fields on a backdrop.
    fn art(&mut self, art: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        let extra = self.extra;
        for (i, (name, v)) in art.iter().enumerate() {
            let here = at.key(name, i);
            let Some(slot) = c.assets.image_slots.get(name) else {
                self.notes.unknown(&here);
                continue;
            };
            if slot.guarded && !c.guarded.art.contains(name) {
                self.notes.drop(&here);
                continue;
            }
            let map = object(v, &here)?;
            let forms: Vec<&str> = [
                ("image", "picture"),
                ("vector", "vector"),
                ("sprite", "sprite"),
            ]
            .into_iter()
            .filter(|(key, _)| map.contains_key(*key))
            .map(|(_, form)| form)
            .collect();
            let [form] = forms.as_slice() else {
                return Err(invalid(
                    &here,
                    "Art is exactly one of a picture (image), a drawing (vector) or a sprite (sprite).",
                ));
            };
            if !slot.takes.iter().any(|t| t.as_str() == *form) {
                return Err(invalid(
                    &here,
                    "This art slot does not take this kind of art.",
                ));
            }
            let kept = match *form {
                "picture" if c.assets.backdrop_surfaces.contains_key(name) => {
                    self.fields(&extra.backdrop, &[], map, &here)?
                }
                "picture" => self.fields(&extra.picture, &[], map, &here)?,
                "vector" => self.fields(&extra.art_vector, &[], map, &here)?,
                _ => {
                    for (j, (key, x)) in map.iter().enumerate() {
                        let at_k = here.key(key, j);
                        if key != "sprite" {
                            self.notes.unknown(&at_k);
                        } else if !self.sprites.contains(text(x, &at_k)?) {
                            return Err(invalid(
                                &at_k,
                                "It names a sprite theme.json does not give.",
                            ));
                        }
                    }
                    true
                }
            };
            self.applied(kept, ThemePackTouch::Images, &here);
        }
        Ok(())
    }

    fn sprites(&mut self, sprites: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (id, v)) in sprites.iter().enumerate() {
            let here = at.key(id, i);
            if !is_pack_name(id) {
                return Err(invalid(
                    &here,
                    "A sprite's id is a pack name: a lowercase letter, then lowercase letters, digits, - or _.",
                ));
            }
            let map = object(v, &here)?;
            if !self.fields(&c.assets.sprite, &[], map, &here)? {
                self.notes.drop(&here);
                continue;
            }
            let number = |key: &str| map.get(key).and_then(Value::as_f64);
            if let (Some(fps), Some(frames)) = (number("fps"), number("frames")) {
                let most = c.assets.sprite_max_loops_per_second as f64 * frames;
                if fps > most {
                    let least = c
                        .assets
                        .sprite
                        .get("fps")
                        .and_then(|f| f.min)
                        .unwrap_or(1.0);
                    return Err(out_of_bounds(&here.field("fps"), least, most, false));
                }
            }
        }
        Ok(())
    }

    fn annotations(&mut self, annotations: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        for (i, (key, v)) in annotations.iter().enumerate() {
            let here = at.key(key, i);
            if key != "anchors" {
                self.notes.unknown(&here);
                continue;
            }
            let anchors = v
                .as_array()
                .ok_or_else(|| invalid(&here, "It is a list of anchor names."))?;
            for (j, anchor) in anchors.iter().enumerate() {
                let at_a = here.index(j);
                match c.annotations.get(text(anchor, &at_a)?) {
                    Some(a) if a.guarded && !c.guarded.anchors.contains(text(anchor, &at_a)?) => {
                        self.notes.drop(&at_a);
                    }
                    Some(_) => self.notes.apply(ThemePackTouch::Layout),
                    None => self.notes.unknown(&at_a),
                }
            }
        }
        Ok(())
    }

    fn sounds(&mut self, sounds: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        let extra = self.extra;
        for (i, (slot, v)) in sounds.iter().enumerate() {
            let here = at.key(slot, i);
            if !c.assets.sound_slots.contains(slot) {
                self.notes.unknown(&here);
                continue;
            }
            let kept = self.value(&extra.sound, v, &here)?;
            self.applied(kept, ThemePackTouch::Sounds, &here);
        }
        Ok(())
    }

    // ----- icons.json and vectors.json -----

    fn icons(&mut self, icons: &Map<String, Value>, file: &str) -> R<()> {
        let c = self.c;
        let root = At::root(file);
        let default_grid = c
            .icons
            .set
            .get("grid")
            .and_then(|g| g.default.as_ref())
            .and_then(Value::as_f64)
            .unwrap_or(24.0);
        for (i, (key, v)) in icons.iter().enumerate() {
            let here = root.key(key, i);
            if key != "sets" {
                self.notes.unknown(&here);
                continue;
            }
            for (j, (context, set)) in object(v, &here)?.iter().enumerate() {
                let at_c = here.key(context, j);
                if !c.icons.contexts.contains(context) {
                    self.notes.unknown(&at_c);
                    continue;
                }
                let set = object(set, &at_c)?;
                let mut fields = set.clone();
                let drawn = fields.remove("icons");
                self.fields(&c.icons.set, &[], &fields, &at_c)?;
                let grid = set
                    .get("grid")
                    .and_then(Value::as_f64)
                    .unwrap_or(default_grid);
                let view = ViewBox::new(0.0, 0.0, grid, grid)
                    .map_err(|e| value_error(e, &Value::Null, &at_c.field("grid")))?;
                let Some(drawn) = drawn else { continue };
                let at_d = at_c.field("icons");
                for (k, (name, paths)) in object(&drawn, &at_d)?.iter().enumerate() {
                    let at_n = at_d.key(name, k);
                    if !c.icons.names.contains(name) {
                        match c
                            .aliases
                            .icons
                            .get(name)
                            .filter(|a| c.icons.names.contains(*a))
                        {
                            Some(canon) => self.notes.alias(&at_n, canon),
                            None => {
                                self.notes.unknown(&at_n);
                                continue;
                            }
                        }
                    }
                    let list = paths
                        .as_array()
                        .ok_or_else(|| invalid(&at_n, "An icon is a list of path data."))?;
                    if list.is_empty() || list.len() > c.icons.max_paths {
                        return Err(items_out_of_bounds(&at_n, 1, c.icons.max_paths));
                    }
                    for (p, path) in list.iter().enumerate() {
                        let at_p = at_n.index(p);
                        PathData::parse(text(path, &at_p)?, view)
                            .map_err(|e| value_error(e, path, &at_p))?;
                    }
                    self.notes.apply(ThemePackTouch::Icons);
                }
            }
        }
        Ok(())
    }

    fn vectors(&mut self, vectors: &Map<String, Value>, file: &str) -> R<()> {
        let c = self.c;
        let root = At::root(file);
        for (i, (key, v)) in vectors.iter().enumerate() {
            let here = root.key(key, i);
            if key != "drawings" {
                self.notes.unknown(&here);
                continue;
            }
            let drawings = object(v, &here)?;
            if drawings.len() > c.assets.max_drawings {
                return Err(too_large(
                    here.text(),
                    drawings.len() as u64,
                    c.assets.max_drawings as u64,
                    ThemeSizeUnit::Entries,
                ));
            }
            for (j, (id, drawing)) in drawings.iter().enumerate() {
                let at_d = here.key(id, j);
                if !is_pack_name(id) {
                    return Err(invalid(
                        &at_d,
                        "A drawing's id is a pack name: a lowercase letter, then lowercase letters, digits, - or _.",
                    ));
                }
                self.drawing(object(drawing, &at_d)?, &at_d)?;
                self.drawings.insert(id.clone());
            }
        }
        Ok(())
    }

    fn drawing(&mut self, drawing: &Map<String, Value>, at: &At) -> R<()> {
        let c = self.c;
        let box_at = at.field("view_box");
        let view = drawing
            .get("view_box")
            .ok_or_else(|| invalid(&box_at, "It is missing."))?;
        self.view = Some(self.view_box(view, &box_at)?);
        let paths_at = at.field("paths");
        let paths = drawing
            .get("paths")
            .ok_or_else(|| invalid(&paths_at, "It is missing."))?;
        for (i, key) in drawing.keys().enumerate() {
            if key != "view_box" && key != "paths" {
                self.notes.unknown(&at.key(key, i));
            }
        }
        if let Some(spec) = c.assets.drawing.get("paths") {
            self.value(spec, paths, &paths_at)?;
        }
        for (i, path) in paths.as_array().into_iter().flatten().enumerate() {
            let at_p = paths_at.index(i);
            self.fields(&c.assets.drawing_path, &[], object(path, &at_p)?, &at_p)?;
        }
        self.view = None;
        Ok(())
    }
}

/// Whether a field read under `only_with` is read: each sibling it names has one of the
/// values, given or by default.
fn active(spec: &FieldSpec, map: &Map<String, Value>, specs: &BTreeMap<String, FieldSpec>) -> bool {
    spec.only_with.iter().all(|(sibling, values)| {
        map.get(sibling)
            .or_else(|| specs.get(sibling).and_then(|s| s.default.as_ref()))
            .is_some_and(|current| values.iter().any(|v| same(v, current)))
    })
}

fn kind_matches(c: &ThemeContract, form: &FieldSpec, kind: &str) -> bool {
    let has_kind = |fields: &BTreeMap<String, FieldSpec>| {
        fields
            .get("kind")
            .is_some_and(|k| k.allows(&Value::String(kind.to_owned())))
    };
    match &form.ty {
        ValueType::Gradient => matches!(kind, "linear" | "radial" | "conic"),
        ValueType::Effect(name) => c
            .effects
            .get(name)
            .is_some_and(|e| has_kind(&e.value.fields)),
        ValueType::Object => has_kind(&form.fields),
        ValueType::OneOf => form.forms.values().any(|f| kind_matches(c, f, kind)),
        ValueType::Number
        | ValueType::Integer
        | ValueType::Boolean
        | ValueType::Choice
        | ValueType::List
        | ValueType::Length
        | ValueType::Time
        | ValueType::Corners
        | ValueType::Color
        | ValueType::TokenColor
        | ValueType::Easing
        | ValueType::Animation
        | ValueType::Shadow
        | ValueType::Font
        | ValueType::FontFamily
        | ValueType::FontWeight
        | ValueType::FontAxes
        | ValueType::Path
        | ValueType::ViewBox
        | ValueType::Asset
        | ValueType::Vector
        | ValueType::VectorColor => false,
    }
}

/// Whether a form may hold a value of this JSON shape. An object without `kind` fits only a
/// form that does not need one.
fn shape_matches(c: &ThemeContract, form: &FieldSpec, v: &Value) -> bool {
    let needs_kind =
        |fields: &BTreeMap<String, FieldSpec>| fields.get("kind").is_some_and(|k| k.required);
    match (&form.ty, v) {
        (ValueType::Boolean, Value::Bool(_)) => true,
        (
            ValueType::Number
            | ValueType::Integer
            | ValueType::Length
            | ValueType::Time
            | ValueType::Corners
            | ValueType::FontWeight,
            Value::Number(_),
        ) => true,
        (
            ValueType::Number
            | ValueType::Integer
            | ValueType::Length
            | ValueType::Time
            | ValueType::Corners
            | ValueType::FontWeight
            | ValueType::Color
            | ValueType::TokenColor
            | ValueType::Easing
            | ValueType::Animation
            | ValueType::Font
            | ValueType::FontFamily
            | ValueType::Asset
            | ValueType::Vector
            | ValueType::VectorColor,
            Value::String(_),
        ) => true,
        (
            ValueType::List | ValueType::Shadow | ValueType::Corners | ValueType::ViewBox,
            Value::Array(_),
        ) => true,
        (ValueType::Object, Value::Object(_)) => !needs_kind(&form.fields),
        (ValueType::Effect(name), Value::Object(_)) => c
            .effects
            .get(name)
            .is_some_and(|e| !needs_kind(&e.value.fields)),
        (ValueType::Animation | ValueType::Font | ValueType::FontAxes, Value::Object(_)) => true,
        (ValueType::OneOf, _) => form.forms.values().any(|f| shape_matches(c, f, v)),
        _ => false,
    }
}

fn in_place(only: &BTreeMap<String, Vec<String>>, place: Place<'_>) -> bool {
    only.iter().any(|(dimension, values)| {
        if dimension == "state" {
            place.state.is_some_and(|s| values.iter().any(|v| v == s))
        } else {
            place
                .dim
                .is_some_and(|(d, v)| d == dimension && values.iter().any(|x| x == v))
        }
    })
}

/// The name of today for an old token name, written `group.key` or `key` in the contract.
fn alias_of<'m>(aliases: &'m BTreeMap<String, String>, group: &str, key: &str) -> Option<&'m str> {
    aliases
        .get(&format!("{group}.{key}"))
        .or_else(|| aliases.get(key))
        .map(|canon| canon.rsplit('.').next().unwrap_or(canon))
}

// ----- the manifest -----

fn secret_in(location: &str, text: &str) -> R<()> {
    match collect_secret_pattern_hits(text).into_iter().next() {
        Some(pattern_id) => Err(ThemePackRefusal::SecretFound {
            location: location.to_owned(),
            pattern_id,
        }),
        None => Ok(()),
    }
}

fn manifest_text(field: &str, text: &str, max_chars: Option<usize>) -> R<()> {
    let checked = match max_chars {
        Some(max) => check_pack_text(text, max),
        None => check_pack_manifest_text(text),
    };
    checked.map_err(|problem| match problem {
        PackTextProblem::Secret { pattern_id } => ThemePackRefusal::SecretFound {
            location: field.to_owned(),
            pattern_id,
        },
        PackTextProblem::Empty | PackTextProblem::TooLong | PackTextProblem::ControlCharacter => {
            manifest_invalid(field, problem.sentence())
        }
    })
}

/// `^[a-z][a-z0-9_-]{1,39}$`, and not a device name of Windows.
fn is_safe_theme_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    (THEME_PACK_ID_MIN_CHARS..=THEME_PACK_ID_MAX_CHARS).contains(&id.len())
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        && !is_windows_device_name(id)
}

enum PackPath {
    Inside,
    Outside,
    Unsafe,
}

/// A path inside the pack: relative parts of safe names joined by `/`. A path that climbs out
/// (`..`) or starts at a root leads outside the pack.
fn pack_path(path: &str) -> PackPath {
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let rooted = path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':');
    if rooted || parts.contains(&"..") {
        return PackPath::Outside;
    }
    let Some((last, folders)) = parts.split_last() else {
        return PackPath::Unsafe;
    };
    let safe_folder = |part: &&str| {
        !part.is_empty()
            && *part != "."
            && part.len() <= 64
            && !part.starts_with('.')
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

fn clip(text: &str) -> String {
    text.chars().take(64).collect()
}

/// The first field of a manifest that does not read as its type.
fn manifest_shape_problem(object: &Map<String, Value>) -> ThemePackRefusal {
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

/// Reads and checks the manifest, its texts and its list of assets.
fn read_manifest(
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
    let raw: Value = serde_json::from_slice(entry.bytes)
        .map_err(|_| unreadable(format!("{THEME_MANIFEST_FILE} is not JSON.")))?;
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
    if !is_safe_theme_id(id) {
        secret_in("id", id)?;
        return Err(ThemePackRefusal::UnsafeId { id: clip(id) });
    }
    if c.is_reserved_id(id) && !cx.builtin {
        return Err(ThemePackRefusal::BuiltinTheme { id: id.to_owned() });
    }
    manifest_text("name", &manifest.name, None)?;
    manifest_text("author", &manifest.author, None)?;
    manifest_text("version", &manifest.version, None)?;
    if parse_core_version(&manifest.version).is_none() {
        return Err(manifest_invalid("version", NOT_A_VERSION));
    }
    if let Some(description) = &manifest.description {
        manifest_text(
            "description",
            description,
            Some(THEME_DESCRIPTION_MAX_CHARS),
        )?;
    }
    for (field, value) in [
        ("homepage", &manifest.homepage),
        ("license", &manifest.license),
    ] {
        if let Some(value) = value {
            manifest_text(field, value, None)?;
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
    let mut names: BTreeSet<String> = BTreeSet::from([THEME_MANIFEST_FILE.to_owned()]);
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
        if !names.insert(name.clone()) {
            return Err(manifest_invalid(
                field,
                "Two files of the manifest have one name.",
            ));
        }
    }
    let axes: BTreeSet<String> = c
        .raw
        .pointer("/value_types/font-axes/axes")
        .and_then(Value::as_object)
        .map(|axes| axes.keys().cloned().collect())
        .unwrap_or_default();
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
        if !names.insert(asset.file.clone()) {
            return Err(manifest_invalid(
                &field("file"),
                "Two files of the manifest have one name.",
            ));
        }
        if asset.kind != ThemeAssetKind::Font && !asset.axes.is_empty() {
            return Err(manifest_invalid(&field("axes"), "Only a font has axes."));
        }
        if asset.axes.iter().any(|a| !axes.contains(a))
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
    Ok((raw, manifest))
}

// ----- assets -----

/// The format a file is in, read from its first bytes, and its media type.
fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if avif_brands(bytes).is_some() {
        return Some(("avif", "image/avif"));
    }
    match probe_file_type(bytes)?.mime {
        "image/png" => Some(("png", "image/png")),
        "image/jpeg" => Some(("jpeg", "image/jpeg")),
        "image/webp" => Some(("webp", "image/webp")),
        "font/woff2" => Some(("woff2", "font/woff2")),
        "audio/ogg" => Some(("ogg", "audio/ogg")),
        "audio/wav" => Some(("wav", "audio/wav")),
        _ => None,
    }
}

fn extensions(format: &str) -> &'static [&'static str] {
    match format {
        "png" => &["png"],
        "jpeg" => &["jpg", "jpeg"],
        "webp" => &["webp"],
        "avif" => &["avif"],
        "woff2" => &["woff2"],
        "ogg" => &["ogg", "oga", "opus"],
        "wav" => &["wav"],
        _ => &[],
    }
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at.checked_add(4)?)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_be_bytes)
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at.checked_add(4)?)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
}

/// The boxes of an ISO base media file, at most 64.
fn boxes(mut data: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut found = Vec::new();
    while found.len() < 64 && data.len() >= 8 {
        let Some(size) = be32(data, 0) else { break };
        let (header, size) = match size {
            0 => (8, data.len() as u64),
            1 => match data.get(8..16).and_then(|b| b.try_into().ok()) {
                Some(large) => (16, u64::from_be_bytes(large)),
                None => break,
            },
            n => (8, u64::from(n)),
        };
        let Ok(size) = usize::try_from(size) else {
            break;
        };
        let (Some(kind), Some(body)) = (data.get(4..8), data.get(header..size)) else {
            break;
        };
        found.push((kind, body));
        data = data.get(size..).unwrap_or_default();
    }
    found
}

/// The brands of an AVIF file, when its first box says it is one.
fn avif_brands(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    let first = boxes(bytes.get(..bytes.len().min(4096))?)
        .into_iter()
        .next()?;
    if first.0 != b"ftyp" {
        return None;
    }
    let body = first.1;
    let mut brands: Vec<&[u8]> = vec![body.get(0..4)?];
    let (compatible, _) = body.get(8..).unwrap_or_default().as_chunks::<4>();
    brands.extend(compatible.iter().map(<[u8; 4]>::as_slice));
    brands
        .iter()
        .any(|b| *b == b"avif" || *b == b"avis")
        .then_some(brands)
}

/// The longer side of an AVIF picture: the largest `ispe` of `meta/iprp/ipco`.
fn avif_side(bytes: &[u8]) -> Option<u32> {
    let child = |body: &[u8], kind: &[u8]| {
        boxes(body)
            .into_iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, b)| b.to_vec())
    };
    let meta = child(bytes, b"meta")?;
    let iprp = child(meta.get(4..)?, b"iprp")?;
    let ipco = child(&iprp, b"ipco")?;
    boxes(&ipco)
        .into_iter()
        .filter(|(kind, _)| *kind == b"ispe")
        .filter_map(|(_, body)| Some(be32(body, 4)?.max(be32(body, 8)?)))
        .max()
        .filter(|side| *side > 0)
}

fn is_animated(format: &str, bytes: &[u8]) -> bool {
    match format {
        // An animation control chunk before the first image data.
        "png" => {
            let mut at = 8usize;
            for _ in 0..4096 {
                let kind = bytes.get(at.saturating_add(4)..at.saturating_add(8));
                let (Some(length), Some(kind)) = (be32(bytes, at), kind) else {
                    return false;
                };
                match kind {
                    b"acTL" => return true,
                    b"IDAT" | b"IEND" => return false,
                    _ => {}
                }
                at = at.saturating_add(12).saturating_add(length as usize);
            }
            false
        }
        // The animation flag of `VP8X`, or an animation chunk.
        "webp" => {
            if bytes.get(12..16) == Some(b"VP8X") && bytes.get(20).is_some_and(|f| f & 0x02 != 0) {
                return true;
            }
            let mut at = 12usize;
            for _ in 0..64 {
                let kind = bytes.get(at..at.saturating_add(4));
                let (Some(kind), Some(size)) = (kind, le32(bytes, at.saturating_add(4))) else {
                    return false;
                };
                if kind == b"ANIM" || kind == b"ANMF" {
                    return true;
                }
                let padded = (size as usize).saturating_add(size as usize % 2);
                at = at.saturating_add(8).saturating_add(padded);
            }
            false
        }
        // An image sequence.
        "avif" => avif_brands(bytes).is_some_and(|brands| brands.iter().any(|b| *b == b"avis")),
        _ => false,
    }
}

fn bad_asset(asset: &str, cause: ThemeBadAssetCause) -> ThemePackRefusal {
    ThemePackRefusal::BadAsset {
        asset: asset.to_owned(),
        cause,
    }
}

/// Checks one listed asset by its bytes: there, a file, of a format its kind allows by its
/// first bytes and its name, still where its kind is still, and inside its caps.
fn check_asset(
    c: &ThemeContract,
    asset: &ThemePackAsset,
    entry: Option<&ThemePackEntry<'_>>,
) -> R<(AssetFacts, CheckedThemeAsset)> {
    let id = asset.id.as_str();
    let entry = entry.ok_or_else(|| bad_asset(id, ThemeBadAssetCause::Missing))?;
    if entry.link {
        return Err(bad_asset(id, ThemeBadAssetCause::Link));
    }
    let wrong = || bad_asset(id, ThemeBadAssetCause::WrongFormat);
    let kind = c
        .assets
        .kinds
        .get(kind_name(asset.kind))
        .ok_or_else(wrong)?;
    let size = entry.bytes.len() as u64;
    if size > kind.max_bytes {
        return Err(too_large(
            id.to_owned(),
            size,
            kind.max_bytes,
            ThemeSizeUnit::Bytes,
        ));
    }
    let (format, media_type) = sniff(entry.bytes).ok_or_else(wrong)?;
    let extension = asset
        .file
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !kind.formats.iter().any(|f| f == format)
        || !extensions(format).contains(&extension.as_str())
    {
        return Err(wrong());
    }
    if kind.still && is_animated(format, entry.bytes) {
        return Err(bad_asset(id, ThemeBadAssetCause::Animated));
    }
    if let Some(max) = kind.max_side_px {
        let side = if format == "avif" {
            avif_side(entry.bytes)
        } else {
            read_measures(media_type, entry.bytes, &[], size)
                .and_then(|m| Some(m.width_px?.max(m.height_px?)))
        }
        .ok_or_else(wrong)?;
        if u64::from(side) > max {
            return Err(too_large(
                id.to_owned(),
                side.into(),
                max,
                ThemeSizeUnit::Pixels,
            ));
        }
    }
    if let Some(max) = kind.max_seconds {
        let ms = read_measures(media_type, entry.bytes, &[], size)
            .and_then(|m| m.duration_ms)
            .ok_or_else(wrong)?;
        let seconds = ms.div_ceil(1000);
        if seconds > max {
            return Err(too_large(
                id.to_owned(),
                seconds,
                max,
                ThemeSizeUnit::Seconds,
            ));
        }
    }
    Ok((
        AssetFacts {
            kind: asset.kind,
            format,
            axes: asset.axes.clone(),
        },
        CheckedThemeAsset {
            id: id.to_owned(),
            kind: asset.kind,
            file: asset.file.clone(),
            media_type,
            bytes: bytes_u32(size),
        },
    ))
}

// ----- the secret scan -----

/// Every key and every text of a document. A key that looks like a credential is answered at
/// the path of its object, so the refusal never shows it.
fn scan(value: &Value, at: &At) -> R<()> {
    match value {
        Value::String(s) => secret_in(&at.text(), s),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, x)| scan(x, &at.index(i))),
        Value::Object(map) => map.iter().enumerate().try_for_each(|(i, (key, x))| {
            secret_in(&at.text(), key)?;
            scan(x, &at.key(key, i))
        }),
        Value::Null | Value::Bool(_) | Value::Number(_) => Ok(()),
    }
}

// ----- cleaning -----

fn place_mut<'v>(value: &'v mut Value, segs: &[Seg]) -> Option<&'v mut Value> {
    segs.iter().try_fold(value, |current, seg| match seg {
        Seg::Key(key) => current.get_mut(key.as_str()),
        Seg::Index(index) => current.get_mut(*index),
    })
}

/// Leaves out what the walk dropped (the deepest and the last first, so list indexes hold),
/// then writes each alias as the name of today.
fn clean(value: &mut Value, file: &str, notes: &Notes) {
    let mut drops: Vec<&Vec<Seg>> = notes
        .drop
        .iter()
        .filter(|(f, _)| f == file)
        .map(|(_, segs)| segs)
        .collect();
    drops.sort();
    drops.dedup();
    for segs in drops.into_iter().rev() {
        let Some((last, parent)) = segs.split_last() else {
            continue;
        };
        match (place_mut(value, parent), last) {
            (Some(Value::Object(map)), Seg::Key(key)) => {
                map.remove(key);
            }
            (Some(Value::Array(items)), Seg::Index(index)) if *index < items.len() => {
                items.remove(*index);
            }
            _ => {}
        }
    }
    for (f, segs, name) in &notes.renames {
        let Some((Seg::Key(old), parent)) = segs.split_last() else {
            continue;
        };
        if f != file {
            continue;
        }
        if let Some(Value::Object(map)) = place_mut(value, parent)
            && let Some(moved) = map.remove(old)
            && !map.contains_key(name)
        {
            map.insert(name.clone(), moved);
        }
    }
}

// ----- the rules across values -----

/// The blocks a mode reads, the mode's own first.
fn blocks_of(mode: &str) -> [&str; 2] {
    [mode, "shared"]
}

fn token_in<'t>(theme: &'t Value, block: &str, group: &str, key: &str) -> Option<&'t Value> {
    theme.get("tokens")?.get(block)?.get(group)?.get(key)
}

fn custom_in<'t>(theme: &'t Value, block: &str, name: &str) -> Option<&'t Value> {
    theme
        .get("tokens")?
        .get(block)?
        .get("custom")?
        .get("color")?
        .get(name)
}

/// A color token or a custom color, as the cycle check follows them.
#[derive(Clone, PartialEq, Eq)]
enum ColorNode {
    Token(String),
    Custom(String),
}

struct Across<'a> {
    c: &'a ThemeContract,
    theme: &'a Value,
    base: &'a Value,
    file: &'a str,
    modes: Vec<&'static str>,
}

impl Across<'_> {
    fn token_path(&self, block: &str, group: &str, key: &str) -> At {
        At::root(self.file)
            .field("tokens")
            .field(block)
            .field(group)
            .field(key)
    }

    /// The value of a token in a mode, with its path when the pack sets it.
    fn token(&self, mode: &str, group: &str, key: &str) -> Option<(Option<At>, &Value)> {
        for block in blocks_of(mode) {
            if let Some(v) = token_in(self.theme, block, group, key) {
                return Some((Some(self.token_path(block, group, key)), v));
            }
        }
        blocks_of(mode)
            .into_iter()
            .find_map(|block| token_in(self.base, block, group, key))
            .map(|v| (None, v))
    }

    fn color(&self, mode: &str, node: &ColorNode) -> Option<(Option<At>, &Value)> {
        match node {
            ColorNode::Token(key) => self.token(mode, "color", key),
            ColorNode::Custom(name) => blocks_of(mode).into_iter().find_map(|block| {
                custom_in(self.theme, block, name).map(|v| {
                    let at = At::root(self.file)
                        .field("tokens")
                        .field(block)
                        .field("custom")
                        .field("color")
                        .field(name);
                    (Some(at), v)
                })
            }),
        }
    }

    fn next(color: &Color) -> Option<(ColorNode, Option<f64>)> {
        match color {
            Color::Oklch(_) => None,
            Color::Ref { token, alpha } => {
                let node = match token.group() {
                    RefGroup::Color => ColorNode::Token(token.name().to_owned()),
                    RefGroup::Custom => ColorNode::Custom(token.name().to_owned()),
                };
                Some((node, alpha.map(|a| a.to_f64())))
            }
        }
    }

    fn pack_colors(&self, mode: &str) -> Vec<ColorNode> {
        let mut nodes = Vec::new();
        for block in blocks_of(mode) {
            let tokens = self.theme.get("tokens").and_then(|t| t.get(block));
            if let Some(colors) = tokens
                .and_then(|t| t.get("color"))
                .and_then(Value::as_object)
            {
                nodes.extend(colors.keys().map(|k| ColorNode::Token(k.clone())));
            }
            if let Some(custom) = tokens
                .and_then(|t| t.get("custom"))
                .and_then(|c| c.get("color"))
                .and_then(Value::as_object)
            {
                nodes.extend(custom.keys().map(|k| ColorNode::Custom(k.clone())));
            }
        }
        nodes
    }

    /// No color refers to itself through other colors, in either mode.
    fn color_cycles(&self) -> R<()> {
        for mode in &self.modes {
            for start in self.pack_colors(mode) {
                let mut chain: Vec<(ColorNode, Option<At>)> = Vec::new();
                let mut node = start;
                loop {
                    if let Some(at) = chain.iter().position(|(n, _)| *n == node) {
                        let cycle = chain.get(at..).unwrap_or_default();
                        if let Some(path) = cycle.iter().find_map(|(_, p)| p.clone()) {
                            return Err(invalid(
                                &path,
                                "It refers to itself through other color tokens.",
                            ));
                        }
                        break;
                    }
                    let Some((path, value)) = self.color(mode, &node) else {
                        break;
                    };
                    let Some(next) = value
                        .as_str()
                        .and_then(|t| Color::parse(t).ok())
                        .as_ref()
                        .and_then(Self::next)
                    else {
                        break;
                    };
                    chain.push((node, path));
                    node = next.0;
                }
            }
        }
        Ok(())
    }

    /// A color token with alpha bounds (the scrim) keeps them in each mode, through every
    /// reference: the alphas along the way multiply.
    fn alphas(&self) -> R<()> {
        let Some(colors) = self.c.tokens.get("color") else {
            return Ok(());
        };
        for (key, spec) in colors {
            let Some((low, high)) = spec.field.alpha else {
                continue;
            };
            for mode in &self.modes {
                let mut node = ColorNode::Token(key.clone());
                let mut alpha = 1.0;
                let mut first: Option<At> = None;
                let mut resolved = false;
                for _ in 0..256 {
                    let Some((path, value)) = self.color(mode, &node) else {
                        break;
                    };
                    first = first.or(path);
                    match value.as_str().and_then(|t| Color::parse(t).ok()) {
                        Some(Color::Oklch(o)) => {
                            alpha *= o.alpha.to_f64();
                            resolved = true;
                            break;
                        }
                        Some(color @ Color::Ref { .. }) => {
                            let Some((next, step)) = Self::next(&color) else {
                                break;
                            };
                            alpha *= step.unwrap_or(1.0);
                            node = next;
                        }
                        None => break,
                    }
                }
                if resolved
                    && let Some(path) = first
                    && (alpha < low - 1e-9 || alpha > high + 1e-9)
                {
                    return Err(out_of_bounds(&path, low, high, false));
                }
            }
        }
        Ok(())
    }

    /// `token_groups.<group>.at_most`: a token may not pass another of its group (compact
    /// spacing is never wider than comfortable).
    fn at_most(&self) -> R<()> {
        let Some(groups) = self.c.raw.get("token_groups").and_then(Value::as_object) else {
            return Ok(());
        };
        for (group, rules) in groups {
            let Some(rules) = rules.get("at_most").and_then(Value::as_object) else {
                continue;
            };
            for (lesser, greater) in rules {
                let Some(greater) = greater.as_str() else {
                    continue;
                };
                for mode in &self.modes {
                    let (Some((lp, lv)), Some((gp, gv))) = (
                        self.token(mode, group, lesser),
                        self.token(mode, group, greater),
                    ) else {
                        continue;
                    };
                    let Some(path) = lp.or(gp) else { continue };
                    let read = |v: &Value| -> Option<f64> {
                        let unit = match self.c.token(group, lesser)?.field.unit.as_deref() {
                            Some("rem") => LengthUnit::Rem,
                            Some("%") => LengthUnit::Percent,
                            Some(_) | None => LengthUnit::Px,
                        };
                        let any = Bounds::new(f64::NEG_INFINITY, f64::INFINITY);
                        Length::from_json(v, unit, any)
                            .map(|l| l.value.to_f64())
                            .or_else(|_| number_from_json(v, any).map(|n| n.to_f64()))
                            .ok()
                    };
                    if let (Some(l), Some(g)) = (read(lv), read(gv))
                        && l > g
                    {
                        return Err(invalid(
                            &path,
                            &format!("{lesser} may not be more than {greater}."),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// The meter zones: the critical zone is not above the low zone, the good zone not
    /// under it.
    fn zones(&self) -> R<()> {
        let slots = At::root(self.file).field("slots");
        let value = |name: &str| -> (Option<At>, Option<f64>) {
            if let Some(v) = self.theme.get("slots").and_then(|s| s.get(name)) {
                return (Some(slots.field(name)), v.as_f64());
            }
            let base = self
                .base
                .get("slots")
                .and_then(|s| s.get(name))
                .and_then(Value::as_f64);
            let default = self
                .c
                .slots
                .get(name)
                .and_then(|s| s.value.default.as_ref())
                .and_then(Value::as_f64);
            (None, base.or(default))
        };
        for (name, zone, other) in ZONE_RULES {
            let ((path, v), (other_path, o)) = (value(name), value(other));
            let (Some(v), Some(o), Some(path)) = (v, o, path.or(other_path)) else {
                continue;
            };
            let broken = match zone {
                Zone::AtMost => v > o,
                Zone::AtLeast => v < o,
            };
            if broken {
                let reason = match zone {
                    Zone::AtMost => format!("{name} may not be above {other}."),
                    Zone::AtLeast => format!("{name} may not be under {other}."),
                };
                return Err(invalid(&path, &reason));
            }
        }
        Ok(())
    }

    /// The role a font role is set in: its reference, or sans when nothing sets it.
    fn font_target(&self, mode: &str, role: &str) -> (Option<At>, Option<String>, Vec<String>) {
        match self.token(mode, "font", role) {
            Some((path, Value::String(t))) => {
                let target = t
                    .trim()
                    .strip_prefix("{font.")
                    .and_then(|r| r.strip_suffix('}'))
                    .map(str::to_owned);
                (path, target, Vec::new())
            }
            Some((path, value)) => {
                let faces = value
                    .get("faces")
                    .and_then(Value::as_array)
                    .map(|faces| {
                        faces
                            .iter()
                            .filter_map(|f| f.get("asset").and_then(Value::as_str))
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                (path, None, faces)
            }
            None if role != "sans" => (None, Some("sans".to_owned()), Vec::new()),
            None => (None, None, Vec::new()),
        }
    }

    /// No font role refers to itself through other roles, counting the rule that a role left
    /// out is set in sans; and a role's variation names only axes its font files declare.
    fn fonts(&self, assets: &BTreeMap<String, AssetFacts>) -> R<()> {
        let Some(roles) = self.c.tokens.get("font") else {
            return Ok(());
        };
        for mode in &self.modes {
            let mut declared: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for role in roles.keys() {
                let mut chain: Vec<(String, Option<At>)> = Vec::new();
                let mut current = role.clone();
                loop {
                    if let Some(at) = chain.iter().position(|(r, _)| *r == current) {
                        let cycle = chain.get(at..).unwrap_or_default();
                        if let Some(path) = cycle.iter().find_map(|(_, p)| p.clone()) {
                            return Err(invalid(
                                &path,
                                "It refers to itself through other font roles.",
                            ));
                        }
                        break;
                    }
                    let (path, target, faces) = self.font_target(mode, &current);
                    chain.push((current, path));
                    match target {
                        Some(next) => current = next,
                        None => {
                            let axes = faces
                                .iter()
                                .filter_map(|f| assets.get(f))
                                .flat_map(|facts| facts.axes.iter().map(String::as_str))
                                .collect();
                            declared.insert(role.as_str(), axes);
                            break;
                        }
                    }
                }
            }
            for block in blocks_of(mode) {
                let Some(variations) = self
                    .theme
                    .get("tokens")
                    .and_then(|t| t.get(block))
                    .and_then(|b| b.get("font-variation"))
                    .and_then(Value::as_object)
                else {
                    continue;
                };
                for (role, axes) in variations {
                    let Some(axes) = axes.as_object() else {
                        continue;
                    };
                    let known = declared.get(role.as_str());
                    for axis in axes.keys() {
                        if !known.is_some_and(|k| k.contains(axis.as_str())) {
                            let at = self.token_path(block, "font-variation", role).field(axis);
                            return Err(invalid(
                                &at,
                                "The manifest declares no such axis for the font of this role.",
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

// ----- touches -----

fn holds_any(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_object)
        .is_some_and(|map| !map.is_empty())
}

/// What the pack changes, by the tests of the contract's `touches`: what is there counts,
/// whether this core knows it or not.
fn found_touches(manifest: &ThemePackManifest, theme: &Value) -> BTreeSet<ThemePackTouch> {
    let has_kind = |kind| manifest.assets.iter().any(|a| a.kind == kind);
    let blocks = theme.get("tokens").and_then(Value::as_object);
    let groups = || {
        blocks
            .into_iter()
            .flat_map(|b| b.values())
            .filter_map(Value::as_object)
            .flat_map(|g| g.iter())
    };
    let tokens = groups().any(|(name, keys)| {
        if name == "custom" {
            keys.as_object()
                .is_some_and(|c| c.values().any(|g| holds_any(Some(g))))
        } else {
            holds_any(Some(keys))
        }
    });
    let fonts = groups().any(|(name, keys)| name == "font" && holds_any(Some(keys)))
        || theme.get("terminal").and_then(|t| t.get("font")).is_some()
        || has_kind(ThemeAssetKind::Font);
    let tests = [
        (ThemePackTouch::Tokens, tokens),
        (ThemePackTouch::Fonts, fonts),
        (ThemePackTouch::Icons, manifest.icons.is_some()),
        (ThemePackTouch::Parts, holds_any(theme.get("parts"))),
        (ThemePackTouch::Layout, holds_any(theme.get("slots"))),
        (ThemePackTouch::Graph, holds_any(theme.get("graph"))),
        (ThemePackTouch::Terminal, holds_any(theme.get("terminal"))),
        (
            ThemePackTouch::Images,
            has_kind(ThemeAssetKind::Image) || manifest.vectors.is_some(),
        ),
        (ThemePackTouch::Sounds, has_kind(ThemeAssetKind::Sound)),
        (ThemePackTouch::RawCss, manifest.raw_css.is_some()),
    ];
    tests
        .into_iter()
        .filter(|(_, found)| *found)
        .map(|(touch, _)| touch)
        .collect()
}

// ----- the check -----

fn json_file(entry: &ThemePackEntry<'_>, name: &str) -> R<Value> {
    serde_json::from_slice(entry.bytes).map_err(|_| unreadable(format!("{name} is not JSON.")))
}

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
    let files: BTreeMap<&str, &ThemePackEntry<'_>> =
        entries.iter().rev().map(|e| (e.path, e)).collect();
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
        let known = path == THEME_MANIFEST_FILE
            || path == PACK_INSTALL_RECORD_FILE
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
    let theme_value = json_file(theme_entry, &manifest.theme)?;
    scan(&theme_value, &At::root(&manifest.theme))?;
    let mut documents: BTreeMap<&str, (String, Value)> = BTreeMap::new();
    for (field, name) in [("icons", &manifest.icons), ("vectors", &manifest.vectors)] {
        if let (Some(name), Some(entry)) = (name, named_entries.get(field)) {
            let value = json_file(entry, name)?;
            scan(&value, &At::root(name))?;
            documents.insert(field, (name.clone(), value));
        }
    }
    let raw_css = match (&manifest.raw_css, named_entries.get("raw_css")) {
        (Some(name), Some(entry)) => {
            let css = std::str::from_utf8(entry.bytes)
                .map_err(|_| unreadable(format!("{name} is not UTF-8 text.")))?;
            secret_in(name, css)?;
            // The inside of raw CSS is checked by ENGINE-07 (`theme_raw_css`), called here.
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
    let extra = Extra::new(c);
    let mut walk = Walk {
        c,
        extra: &extra,
        assets: &facts,
        theme_file: manifest.theme.clone(),
        drawings: BTreeSet::new(),
        sprites: BTreeSet::new(),
        custom: BTreeMap::new(),
        notes,
        custom_ok: false,
        part_flags: None,
        view: None,
        font_fallbacks: None,
    };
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
    let modes: Vec<&'static str> = manifest
        .modes
        .iter()
        .map(|m| match m {
            ThemePackMode::Light => "light",
            ThemePackMode::Dark => "dark",
        })
        .collect();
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

    // touches, and something to apply.
    let found = found_touches(&manifest, &theme_value);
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
    let report = ThemePackReport {
        applied,
        unknown: unknown_count,
        unknown_names: unknown,
        aliased,
        aliases,
        contrast: Vec::new(),
        advisories: Vec::new(),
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
    })
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::path::PathBuf;

    use serde_json::json;

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;
    type Files = Vec<(String, Vec<u8>, bool)>;

    const CONTRACT: &[u8] = include_bytes!("../../../definitions/theme-contract.json");
    const BASE_MANIFEST: &[u8] =
        include_bytes!("../../../definitions/themes/base/prometheon-theme.json");
    const BASE_THEME: &[u8] = include_bytes!("../../../definitions/themes/base/theme.json");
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
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_) => {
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

    /// A file of a fixture: JSON written out, or `$hex`, `$text`, `$link` or `$json`, with
    /// `$pad` spaces after it.
    fn materialize(spec: &Value) -> Result<(Vec<u8>, bool), Box<dyn Error>> {
        let (mut bytes, link) = if let Some(h) = spec.get("$hex").and_then(Value::as_str) {
            (hex(h)?, false)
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
                Some(current) if !is_special(change) && !is_special(current) => {
                    merge(current, change)
                }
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
                ThemePackTouch::Layout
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
        assert!(matches!(
            fx.check(&with(avif(b"avis", 64, 64))?, false),
            Err(ThemePackRefusal::BadAsset {
                cause: ThemeBadAssetCause::Animated,
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn an_animated_webp_is_told_by_its_header() {
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        webp.push(0x02);
        webp.extend([0; 9]);
        assert!(is_animated("webp", &webp));
        if let Some(flags) = webp.get_mut(20) {
            *flags = 0;
        }
        assert!(!is_animated("webp", &webp));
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
}

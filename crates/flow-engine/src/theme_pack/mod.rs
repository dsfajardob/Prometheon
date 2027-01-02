//! The checks a theme pack passes before it is installed, previewed or compiled (EPC-025,
//! ENGINE-02; spec THEMECONTRACT-03 and §6.6).
//!
//! [`check_theme_pack`] reads the files of a pack against a [`ThemeContract`] the caller hands
//! in: the engine embeds no contract, so `theme check --contract` can check a pack against
//! another core's. The first problem found refuses the pack, with the code of §6.6 and the JSON
//! path of what is wrong (`theme.json#/tokens/shared/radius/md`). A name this core does not
//! know is never a refusal: it is listed in the report and left out of what is returned, so a
//! pack written for a newer core still installs and shows what this one can draw. An entry this
//! core knows but never draws (a guarded surface, or an art form the contract marks ignored) is
//! checked like any other, then left out and listed in [`CheckedThemePack::ignored`].
//!
//! The bounds of the value parsers (`theme_values`) are compiled into this core and pinned to
//! its own contract by a test, so a check against another core's contract still reads values
//! with this core's parsers: what the argument changes is the names, the fields, the flags and
//! the caps.
//!
//! The order: the manifest (format version and core range first, read from the plain JSON, so
//! a pack for a newer core answers `needs_newer_core`; every JSON file of a pack is refused
//! when an object names one key twice), the files and their caps, the secret
//! scan of every text, the assets by their bytes, the drawings, the theme and the icons, then
//! the rules that look across values (reference cycles, the scrim's alpha, compact spacing,
//! the meter zones, the axes a font declares, and the contrast floors), and last `touches`.
//!
//! Not here: the inside of raw CSS (ENGINE-07): this module checks only the size of raw CSS,
//! that it is text, and the secret scan.
//!
//! Pure: no I/O. The caller reads the pack's files and says which of them are links.
//!
//! What contract 1.2 added and the typed model (`theme_contract`) does not carry is read from
//! the contract's JSON where it is used, never copied: the tests of `touches`, the order of
//! number slots (`at_most`, `at_least`), the role a font follows, the parts a state opens an
//! effect to (`or_state_parts`), the forms and outcomes of an art, what a sound slot takes, the
//! caps of the manifest's texts, the grammar of a pack id (read by `pattern`), and the aliases
//! a reference follows.
//!
//! The module is split by what it reads: `manifest`, `assets` and `images` (the files),
//! `walk` and `values` (the typed values), `tokens`, `parts`, `graph`, `art` and `icons` (the
//! sections), `across` (the rules across values), `clean`, `touches`, `pattern`, and `check`
//! (the order).

mod across;
mod art;
mod assets;
mod check;
mod clean;
mod graph;
mod icons;
mod images;
mod manifest;
mod parts;
mod pattern;
#[cfg(test)]
mod tests;
mod tokens;
mod touches;
mod values;
mod walk;

use std::collections::BTreeMap;

use flow_contracts::{
    ExtensionCompatibility, ThemeAliasUse, ThemeAssetKind, ThemePackManifest, ThemePackRefusal,
    ThemePackReport, ThemePackTheme, ThemePackTouch, ThemeSizeUnit,
};
use serde_json::{Map, Number, Value};

use crate::flow_portability::collect_secret_pattern_hits;
use crate::theme_contract::{FieldSpec, ThemeContract};
use crate::theme_values::{AssetId, Bounds, Decimal, ValueError, number_from_json};

pub use check::check_theme_pack;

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
    /// The pack checked is one the host installed (`{FLOW_DATA_DIR}/themes/<id>/`), whose
    /// install record (`install.json`) the host wrote itself. Any other pack that holds an
    /// `install.json` is refused: it could forge the record's consent.
    pub installed: bool,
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
    /// The report, including contrast results and advisories from `theme_contrast`.
    pub report: ThemePackReport,
    /// The entries checked and left out because this core never draws them (an entry for a
    /// guarded surface, or an art form the contract marks ignored), as JSON paths in order. Not
    /// on the wire yet: PACK-01 carries it to the report, and `theme check --strict` fails on
    /// it.
    pub ignored: Vec<String>,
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
        use std::fmt::Write as _;
        let mut next = self.clone();
        next.shown.push('/');
        if is_plain(key) {
            next.shown.push_str(key);
        } else {
            let _ = write!(next.shown, "#{index}");
        }
        next.segs.push(Seg::Key(key.to_owned()));
        next
    }

    /// A key the contract names, which is always plain.
    fn field(&self, key: &str) -> Self {
        self.key(key, 0)
    }

    fn index(&self, index: usize) -> Self {
        use std::fmt::Write as _;
        let mut next = self.clone();
        let _ = write!(next.shown, "/{index}");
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

/// A number as the value parsers read one (a JSON number, or a number written as text), for a
/// rule that holds a value against another; `None` for anything else.
fn number_of(value: &Value) -> Option<f64> {
    number_from_json(value, Bounds::new(f64::NEG_INFINITY, f64::INFINITY))
        .ok()
        .map(Decimal::to_f64)
}

/// A number a rule needs, refused when it is not one.
fn number_at(value: &Value, at: &At) -> R<f64> {
    number_of(value).ok_or_else(|| invalid(at, "It is not a number."))
}

/// The refusal of a parser's error on a field with bounds: a number past the parser's own
/// limits is answered with the field's bounds, the ones the author can act on.
fn field_error(error: ValueError, value: &Value, at: &At, b: Bounds) -> ThemePackRefusal {
    match error {
        ValueError::OutOfBounds { .. } if b.min.is_finite() && b.max.is_finite() => {
            out_of_bounds(at, b.min, b.max, false)
        }
        ValueError::OutOfBounds { .. }
        | ValueError::TooLong { .. }
        | ValueError::TooMany { .. }
        | ValueError::Forbidden(_)
        | ValueError::Invalid(_)
        | ValueError::NotFinite
        | ValueError::Exponent
        | ValueError::UnknownToken => value_error(error, value, at),
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (number_of(a), number_of(b)) {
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
    ignored: Vec<String>,
    aliases: Vec<ThemeAliasUse>,
    drop: Vec<(String, Vec<Seg>)>,
    renames: Vec<(String, Vec<Seg>, String)>,
    /// References that name an old token: the text at the path, and the text of today.
    retargets: Vec<(String, Vec<Seg>, String, String)>,
    applied: BTreeMap<ThemePackTouch, u32>,
}

/// A point to go back to when a form of a one-of does not fit.
type Mark = (usize, usize, usize, usize, usize, usize);

impl Notes {
    fn unknown(&mut self, at: &At) {
        self.unknown.push(at.text());
        self.drop(at);
    }

    fn drop(&mut self, at: &At) {
        self.drop.push((at.file.clone(), at.segs.clone()));
    }

    /// An entry checked and left out because this core never draws it.
    fn ignore(&mut self, at: &At) {
        self.ignored.push(at.text());
        self.drop(at);
    }

    fn alias(&mut self, at: &At, name: &str) {
        self.aliases.push(ThemeAliasUse {
            path: at.text(),
            name: name.to_owned(),
        });
        self.renames
            .push((at.file.clone(), at.segs.clone(), name.to_owned()));
    }

    /// A reference that names an old token, read through its alias (`aliases.references`):
    /// the use is reported, and the reference is written back with the name of today.
    fn retarget(&mut self, at: &At, from: String, to: String) {
        self.aliases.push(ThemeAliasUse {
            path: at.text(),
            name: to.clone(),
        });
        self.retargets
            .push((at.file.clone(), at.segs.clone(), from, to));
    }

    fn apply(&mut self, touch: ThemePackTouch) {
        *self.applied.entry(touch).or_insert(0) += 1;
    }

    fn mark(&self) -> Mark {
        (
            self.unknown.len(),
            self.ignored.len(),
            self.aliases.len(),
            self.drop.len(),
            self.renames.len(),
            self.retargets.len(),
        )
    }

    fn rewind(&mut self, (unknown, ignored, aliases, drop, renames, retargets): Mark) {
        self.unknown.truncate(unknown);
        self.ignored.truncate(ignored);
        self.aliases.truncate(aliases);
        self.drop.truncate(drop);
        self.renames.truncate(renames);
        self.retargets.truncate(retargets);
    }
}

/// What the manifest says of one asset, once its bytes passed.
struct AssetFacts {
    kind: ThemeAssetKind,
    format: &'static str,
    axes: Vec<String>,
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

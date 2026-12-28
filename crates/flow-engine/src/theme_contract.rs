//! The theme contract as a typed model (EPC-025, ENGINE-02; spec §5.1).
//!
//! `definitions/theme-contract.json` says what a theme pack may name and set. This module reads
//! it into types once, so the pack checks (`theme_pack`) and the compiler walk typed data and
//! never the raw file. The engine embeds no contract: the caller reads the file (the daemon from
//! its definitions, `theme check --contract` from another core's) and hands the model in.
//!
//! Every token, property and field of the contract is described by the same keys
//! (`descriptor`), read here into one [`FieldSpec`]. The prose of the contract (notes, `why`,
//! `reduced`) is not read; whatever the model does not type stays reachable in
//! [`ThemeContract::raw`] for a later task.
//!
//! No I/O.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

/// Why a contract cannot be read. The contract is the core's own data, so this is a defect of
/// the core or of the file handed to `theme check --contract`, never of a pack.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the theme contract cannot be read at {at}: {reason}")]
pub struct ContractError {
    /// A JSON Pointer into the contract.
    pub at: String,
    pub reason: &'static str,
}

type Read<T> = Result<T, ContractError>;

fn fail<T>(at: &str, reason: &'static str) -> Read<T> {
    Err(ContractError {
        at: at.to_owned(),
        reason,
    })
}

fn object<'a>(value: &'a Value, at: &str) -> Read<&'a Map<String, Value>> {
    value
        .as_object()
        .map_or_else(|| fail(at, "not an object"), Ok)
}

fn member<'a>(map: &'a Map<String, Value>, key: &str, at: &str) -> Read<&'a Value> {
    map.get(key)
        .map_or_else(|| fail(&format!("{at}/{key}"), "missing"), Ok)
}

fn texts(value: &Value, at: &str) -> Read<Vec<String>> {
    let items = value
        .as_array()
        .map_or_else(|| fail(at, "not a list"), Ok)?;
    items
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<_>>()
        .map_or_else(|| fail(at, "not a list of names"), Ok)
}

fn texts_of(map: &Map<String, Value>, key: &str, at: &str) -> Read<Vec<String>> {
    map.get(key)
        .map_or(Ok(Vec::new()), |v| texts(v, &format!("{at}/{key}")))
}

fn number(value: &Value, at: &str) -> Read<f64> {
    value.as_f64().map_or_else(|| fail(at, "not a number"), Ok)
}

fn count(value: &Value, at: &str) -> Read<u64> {
    value
        .as_u64()
        .map_or_else(|| fail(at, "not a whole number"), Ok)
}

fn count_of(map: &Map<String, Value>, key: &str, at: &str) -> Read<u64> {
    count(member(map, key, at)?, &format!("{at}/{key}"))
}

fn size_of(map: &Map<String, Value>, key: &str, at: &str) -> Read<usize> {
    usize::try_from(count_of(map, key, at)?).map_or_else(|_| fail(at, "too large"), Ok)
}

fn text_of(map: &Map<String, Value>, key: &str, at: &str) -> Read<String> {
    member(map, key, at)?
        .as_str()
        .map(str::to_owned)
        .map_or_else(|| fail(&format!("{at}/{key}"), "not text"), Ok)
}

fn flag_of(map: &Map<String, Value>, key: &str) -> bool {
    map.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn name_set(value: &Value, at: &str) -> Read<BTreeSet<String>> {
    match value {
        Value::Object(map) => Ok(map.keys().cloned().collect()),
        Value::Array(_) => texts(value, at).map(|v| v.into_iter().collect()),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            fail(at, "not a list or an object of names")
        }
    }
}

fn string_map(value: &Value, at: &str) -> Read<BTreeMap<String, String>> {
    object(value, at)?
        .iter()
        .map(|(k, v)| match v.as_str() {
            Some(s) => Ok((k.clone(), s.to_owned())),
            None => fail(&format!("{at}/{k}"), "not text"),
        })
        .collect()
}

/// A type of `value_types`: what the value of a field is read as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueType {
    Number,
    Integer,
    Boolean,
    Choice,
    List,
    Object,
    OneOf,
    Length,
    Time,
    Corners,
    Color,
    TokenColor,
    Easing,
    Animation,
    Shadow,
    Gradient,
    Font,
    FontFamily,
    FontWeight,
    FontAxes,
    Path,
    ViewBox,
    Asset,
    Vector,
    VectorColor,
    /// A form that is written as an effect of `effects` (`{ "effect": "pattern" }`).
    Effect(String),
}

impl ValueType {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "number" => Self::Number,
            "integer" => Self::Integer,
            "boolean" => Self::Boolean,
            "choice" => Self::Choice,
            "list" => Self::List,
            "object" => Self::Object,
            "one-of" => Self::OneOf,
            "length" => Self::Length,
            "time" => Self::Time,
            "corners" => Self::Corners,
            "color" => Self::Color,
            "token-color" => Self::TokenColor,
            "easing" => Self::Easing,
            "animation" => Self::Animation,
            "shadow" => Self::Shadow,
            "gradient" => Self::Gradient,
            "font" => Self::Font,
            "font-family" => Self::FontFamily,
            "font-weight" => Self::FontWeight,
            "font-axes" => Self::FontAxes,
            "path" => Self::Path,
            "view-box" => Self::ViewBox,
            "asset" => Self::Asset,
            "vector" => Self::Vector,
            "vector-color" => Self::VectorColor,
            _ => return None,
        })
    }
}

/// One token, property or field, read from the keys of the contract's `descriptor`.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldSpec {
    pub ty: ValueType,
    /// The one unit of a length or a time (`px`, `rem`, `%`, `ms`).
    pub unit: Option<String>,
    /// The unit the host writes after a plain number (`em`, `deg`, `%`, `s`).
    pub css_unit: Option<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// The values of a choice: names, or numbers.
    pub values: Vec<Value>,
    pub default: Option<Value>,
    /// Leaving the value out means something other than a default (usually: nothing drawn).
    pub left_out: bool,
    pub required: bool,
    /// Read only while each named sibling has one of these values.
    pub only_with: BTreeMap<String, Vec<Value>>,
    /// Given once, or as `{ light, dark }`.
    pub per_mode: bool,
    /// The flag a part needs before a theme may set this on it.
    pub flag: Option<String>,
    /// The flag a part needs for a value of a choice.
    pub value_flags: BTreeMap<String, String>,
    /// The only states this may be set in.
    pub states: Vec<String>,
    /// The fields of an object.
    pub fields: BTreeMap<String, FieldSpec>,
    /// The forms of a one-of, by name.
    pub forms: BTreeMap<String, FieldSpec>,
    /// What each entry of a list is.
    pub items: Option<Box<FieldSpec>>,
    pub min_items: Option<usize>,
    pub max_items: Option<usize>,
    /// The kind of asset an asset field names (`font`, `image`, `sound`).
    pub asset_kind: Option<String>,
    /// The file formats an asset field allows, when narrower than its kind's.
    pub formats: Vec<String>,
    /// The most layers of a shadow, when fewer than the type's.
    pub max_layers: Option<usize>,
    /// The fields of a shadow layer this field does not take.
    pub without: Vec<String>,
    /// The token may be the word `none` (the ambient wash).
    pub none: bool,
    /// The bounds of a color's alpha (the scrim).
    pub alpha: Option<(f64, f64)>,
    /// Exactly one of these fields is given.
    pub exactly_one_of: Vec<String>,
}

impl FieldSpec {
    /// A spec of only a type, for a shape the contract writes without a descriptor.
    #[must_use]
    pub fn of(ty: ValueType) -> Self {
        Self {
            ty,
            unit: None,
            css_unit: None,
            min: None,
            max: None,
            values: Vec::new(),
            default: None,
            left_out: false,
            required: false,
            only_with: BTreeMap::new(),
            per_mode: false,
            flag: None,
            value_flags: BTreeMap::new(),
            states: Vec::new(),
            fields: BTreeMap::new(),
            forms: BTreeMap::new(),
            items: None,
            min_items: None,
            max_items: None,
            asset_kind: None,
            formats: Vec::new(),
            max_layers: None,
            without: Vec::new(),
            none: false,
            alpha: None,
            exactly_one_of: Vec::new(),
        }
    }

    /// An object of these fields.
    #[must_use]
    pub fn object(fields: BTreeMap<String, FieldSpec>) -> Self {
        Self {
            fields,
            ..Self::of(ValueType::Object)
        }
    }

    /// Reads one descriptor. A descriptor with no `type` is an object when it has `fields`, a
    /// one-of when it has `forms`, an effect form when it names `effect`, and a choice when it
    /// has `values`.
    ///
    /// # Errors
    /// A [`ContractError`] when the descriptor is not in the contract's own shape.
    pub fn read(value: &Value, at: &str) -> Read<Self> {
        let map = object(value, at)?;
        let ty = match (map.get("type").and_then(Value::as_str), map.get("effect")) {
            (Some(name), _) => {
                ValueType::named(name).map_or_else(|| fail(at, "an unknown type"), Ok)?
            }
            (None, Some(Value::String(effect))) => ValueType::Effect(effect.clone()),
            (None, _) if map.contains_key("fields") => ValueType::Object,
            (None, _) if map.contains_key("forms") => ValueType::OneOf,
            (None, _) if map.contains_key("values") => ValueType::Choice,
            (None, _) => return fail(at, "no type"),
        };
        let bound = |key: &str| map.get(key).map(|v| number(v, &format!("{at}/{key}")));
        let size = |key: &str| {
            map.get(key)
                .map(|v| count(v, &format!("{at}/{key}")))
                .transpose()
                .map(|n| n.and_then(|n| usize::try_from(n).ok()))
        };
        let only_with = match map.get("only_with") {
            None => BTreeMap::new(),
            Some(v) => object(v, &format!("{at}/only_with"))?
                .iter()
                .map(|(k, v)| match v.as_array() {
                    Some(values) => Ok((k.clone(), values.clone())),
                    None => fail(&format!("{at}/only_with/{k}"), "not a list"),
                })
                .collect::<Read<_>>()?,
        };
        let alpha = match map.get("alpha") {
            None => None,
            Some(v) => {
                let at = format!("{at}/alpha");
                let a = object(v, &at)?;
                Some((
                    number(member(a, "min", &at)?, &format!("{at}/min"))?,
                    number(member(a, "max", &at)?, &format!("{at}/max"))?,
                ))
            }
        };
        Ok(Self {
            ty,
            unit: map.get("unit").and_then(Value::as_str).map(str::to_owned),
            css_unit: map
                .get("css_unit")
                .and_then(Value::as_str)
                .map(str::to_owned),
            min: bound("min").transpose()?,
            max: bound("max").transpose()?,
            values: map
                .get("values")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            default: map.get("default").cloned(),
            left_out: map.contains_key("left_out"),
            required: flag_of(map, "required"),
            only_with,
            per_mode: flag_of(map, "per_mode"),
            flag: map.get("flag").and_then(Value::as_str).map(str::to_owned),
            value_flags: match map.get("value_flags") {
                Some(v) => string_map(v, &format!("{at}/value_flags"))?,
                None => BTreeMap::new(),
            },
            states: texts_of(map, "states", at)?,
            fields: match map.get("fields") {
                Some(v) => read_fields(v, &format!("{at}/fields"))?,
                None => BTreeMap::new(),
            },
            forms: match map.get("forms") {
                Some(v) => read_fields(v, &format!("{at}/forms"))?,
                None => BTreeMap::new(),
            },
            items: match map.get("items") {
                Some(v @ Value::Object(_)) => {
                    Some(Box::new(Self::read(v, &format!("{at}/items"))?))
                }
                Some(_) | None => None,
            },
            min_items: size("min_items")?,
            max_items: size("max_items")?,
            asset_kind: map.get("kind").and_then(Value::as_str).map(str::to_owned),
            formats: texts_of(map, "formats", at)?,
            max_layers: size("max_layers")?,
            without: texts_of(map, "without", at)?,
            none: flag_of(map, "none"),
            alpha,
            exactly_one_of: texts_of(map, "exactly_one_of", at)?,
        })
    }

    /// Whether `value` is one of the values of this choice. Numbers compare as numbers.
    #[must_use]
    pub fn allows(&self, value: &Value) -> bool {
        self.values.iter().any(|allowed| match (allowed, value) {
            (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
            (a, b) => a == b,
        })
    }
}

/// The fields of an object: every entry that is a descriptor. An entry written as text is a
/// note of the contract and is skipped.
fn read_fields(value: &Value, at: &str) -> Read<BTreeMap<String, FieldSpec>> {
    object(value, at)?
        .iter()
        .filter(|(_, v)| v.is_object())
        .map(|(k, v)| Ok((k.clone(), FieldSpec::read(v, &format!("{at}/{k}"))?)))
        .collect()
}

/// A token of `tokens`: its CSS variable and what its value is.
#[derive(Clone, Debug, PartialEq)]
pub struct TokenSpec {
    /// The CSS custom property the host writes it to (`--primary`).
    pub css: String,
    pub field: FieldSpec,
    /// The size the components are laid out for, for a type step that has one.
    pub reference: Option<f64>,
}

/// The tokens a theme names itself (`custom_tokens`).
#[derive(Clone, Debug, PartialEq)]
pub struct CustomTokensSpec {
    /// Group (`color`, `number`, `length`) to what its values are.
    pub groups: BTreeMap<String, FieldSpec>,
    /// The most names a theme may give.
    pub max: usize,
    /// What the CSS variable of a custom token starts with (`--x-`).
    pub css_prefix: String,
}

/// A state a part may be in, and the forms the browser matches it by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateSpec {
    pub pseudo: Vec<String>,
    pub aria: Vec<String>,
}

/// A part of `parts`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartSpec {
    pub group: String,
    pub flags: BTreeSet<String>,
    pub variants: Vec<String>,
    pub sizes: Vec<String>,
    pub tones: Vec<String>,
    pub kinds: Vec<String>,
    pub states: Vec<String>,
    pub statuses: Vec<String>,
    /// Effect to the only places it may be set: dimension (`state`, `variant`, `status`) to
    /// the values of it.
    pub only: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// The guarded surface the part is drawn inside (a part flagged `protected`).
    pub surface: Option<String>,
    /// The largest px a display step is set at on this part.
    pub display_max: Option<f64>,
}

impl PartSpec {
    /// The values a part lists for one dimension of a style entry (`variant`, `size`, `tone`,
    /// `kind`, `status`).
    #[must_use]
    pub fn dimension(&self, dimension: &str) -> Option<&[String]> {
        Some(match dimension {
            "variant" => &self.variants,
            "size" => &self.sizes,
            "tone" => &self.tones,
            "kind" => &self.kinds,
            "status" => &self.statuses,
            _ => return None,
        })
    }
}

/// `part_style`: how a part's style entry is laid out and what a style block may set.
#[derive(Clone, Debug, PartialEq)]
pub struct PartStyleSpec {
    /// The keys of an entry that map a value of the part to its own blocks.
    pub dimensions: Vec<String>,
    /// The order blocks lie over one another, `base` first.
    pub order: Vec<String>,
    pub properties: BTreeMap<String, FieldSpec>,
    /// Properties the style language refuses by name.
    pub refused: Vec<String>,
}

/// An effect of `effects`: also a property of a style block, under its name.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectSpec {
    /// The flag a part needs.
    pub flag: String,
    /// What the effect's value is: its fields as an object, or its one value.
    pub value: FieldSpec,
    /// The only states it may be set in.
    pub states: Vec<String>,
    /// A state in which a part without the flag may set it.
    pub or_state: Option<String>,
    /// The only parts that may set it.
    pub parts: Vec<String>,
    /// Parts that never take it.
    pub never: Vec<String>,
}

/// A slot of `slots`.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotSpec {
    /// A choice, or a number with bounds and a default.
    pub value: FieldSpec,
    /// The slot this one refines, and the values of it under which it is read.
    pub param_of: Option<String>,
    pub when: Vec<Value>,
    pub guarded: bool,
    pub surface: Option<String>,
}

/// `icons`.
#[derive(Clone, Debug, PartialEq)]
pub struct IconsSpec {
    pub contexts: Vec<String>,
    /// The fields of a set: `grid`, `style`, `stroke_width`.
    pub set: BTreeMap<String, FieldSpec>,
    /// The most paths of one icon.
    pub max_paths: usize,
    /// Every icon name: the scanned names and the ones the host draws itself.
    pub names: BTreeSet<String>,
}

/// One kind of asset of `assets.kinds`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetKindSpec {
    pub formats: Vec<String>,
    pub max_bytes: u64,
    pub max_count: Option<u64>,
    /// A picture of this kind may not move.
    pub still: bool,
    pub max_side_px: Option<u64>,
    pub max_seconds: Option<u64>,
}

/// `assets.limits`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssetLimits {
    pub max_assets: u64,
    pub manifest_bytes: u64,
    pub theme_bytes: u64,
    pub icons_bytes: u64,
    pub vectors_bytes: u64,
    pub raw_css_bytes: u64,
    /// The sum of the bytes of every file of the pack.
    pub pack_bytes: u64,
    pub compiled_bytes: u64,
    pub installed_themes: u64,
}

/// An art slot of `assets.slots.images`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtSlotSpec {
    /// What may fill it: `picture`, `vector`, `sprite`.
    pub takes: Vec<String>,
    pub guarded: bool,
    pub surface: Option<String>,
}

/// `assets`.
#[derive(Clone, Debug, PartialEq)]
pub struct AssetsSpec {
    pub kinds: BTreeMap<String, AssetKindSpec>,
    pub limits: AssetLimits,
    pub image_slots: BTreeMap<String, ArtSlotSpec>,
    pub sound_slots: BTreeSet<String>,
    /// The fields of a picture that fills an art slot.
    pub picture: BTreeMap<String, FieldSpec>,
    /// The fields a backdrop adds to its picture.
    pub backdrop: BTreeMap<String, FieldSpec>,
    /// Backdrop slot to the color token of the surface it lies over.
    pub backdrop_surfaces: BTreeMap<String, String>,
    pub backdrop_reduced_max: f64,
    pub sprite: BTreeMap<String, FieldSpec>,
    pub sprite_max_loops_per_second: u64,
    pub max_drawings: usize,
    /// The fields of a drawing of `vectors.json`, and of each of its paths.
    pub drawing: BTreeMap<String, FieldSpec>,
    pub drawing_path: BTreeMap<String, FieldSpec>,
}

/// `graph`.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphSpec {
    pub edge_kinds: Vec<String>,
    pub edge_states: Vec<String>,
    pub edge_state_order: Vec<String>,
    /// The entry of `graph.edges` that holds for every kind (`all`).
    pub edge_all: String,
    /// Path form to its fields.
    pub path_forms: BTreeMap<String, BTreeMap<String, FieldSpec>>,
    pub paint: BTreeMap<String, FieldSpec>,
    pub port: BTreeMap<String, FieldSpec>,
    pub background: BTreeMap<String, FieldSpec>,
    pub chart_series: FieldSpec,
    pub chart_fills: Vec<String>,
    /// The flow canvas's variables to the color token each takes.
    pub xyflow_colors: BTreeMap<String, String>,
}

/// `terminal`.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalSpec {
    pub fields: BTreeMap<String, FieldSpec>,
    /// The fallbacks the terminal's own font may name.
    pub font_fallbacks: Vec<String>,
    /// Field of xterm's palette to the color token it takes (`ansi` names a range).
    pub colors: BTreeMap<String, String>,
}

/// An anchor of a margin note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnchorSpec {
    pub key: String,
    pub guarded: bool,
    pub surface: Option<String>,
}

/// One pair of `contrast_pairs` or of `contrast_advisories.pairs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContrastPairSpec {
    /// The color token of the text or the signal.
    pub color: String,
    /// A signal (`signal`) rather than a text (`text`).
    pub signal: bool,
    pub surface: String,
    /// A key of the floors.
    pub floor: String,
    pub part: Option<String>,
    /// The floor that holds while the part is set at a display step.
    pub display_floor: Option<String>,
}

/// The readability rules the checks need.
#[derive(Clone, Debug, PartialEq)]
pub struct ContrastSpec {
    /// Floor name (`text`, `display_text`, `signal`) to its ratio.
    pub floors: BTreeMap<String, f64>,
    pub pairs: Vec<ContrastPairSpec>,
    pub advisories: Vec<ContrastPairSpec>,
    /// The share of pixels left out at each end of a picture (`picture_extremes.trim`).
    pub picture_trim: f64,
}

/// `guarded`: what a theme reaches inside a guarded surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuardedSpec {
    pub token_groups: BTreeSet<String>,
    pub slots: BTreeSet<String>,
    pub anchors: BTreeSet<String>,
    pub art: BTreeSet<String>,
    pub fonts: BTreeSet<String>,
    pub effects: BTreeSet<String>,
    pub part_styles: bool,
}

/// `aliases`: an old name to the name to write today.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AliasesSpec {
    pub tokens: BTreeMap<String, String>,
    pub parts: BTreeMap<String, String>,
    pub slots: BTreeMap<String, String>,
    pub icons: BTreeMap<String, String>,
}

/// An animation of the list, with the bounds of its period.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationSpec {
    /// `[min, max, default]` in ms; none for one whose speed is not a period (`sprite`).
    pub period: Option<[f64; 3]>,
    /// Runs once rather than in a loop.
    pub once: bool,
}

/// The parts of `value_types` the checks read.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueTypesSpec {
    /// The longest text of one value.
    pub value_max_bytes: usize,
    /// The longest name a pack gives its own things (an asset, a drawing, a custom token).
    pub name_max_bytes: usize,
    pub path_max_bytes: usize,
    pub font_family_max_bytes: usize,
    pub animations: BTreeMap<String, AnimationSpec>,
    /// The fields of an animation written as an object other than `name` and `period`.
    pub animation_steps: FieldSpec,
    /// The fields of a font value: `faces`, `local`, `fallback`.
    pub font: BTreeMap<String, FieldSpec>,
    /// A fallback name to the families it stands for.
    pub font_fallbacks: BTreeMap<String, Vec<String>>,
    /// `[min_x, min_y, width, height]` bounds of a view box, each `[min, max]`.
    pub view_box: [[f64; 2]; 4],
}

/// The whole contract.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeContract {
    pub version: u32,
    pub modes: Vec<String>,
    /// The cascade layers, in order.
    pub layers: Vec<String>,
    /// The names a manifest's `touches` may hold.
    pub touches: Vec<String>,
    pub value_types: ValueTypesSpec,
    pub token_blocks: Vec<String>,
    /// Group to key to token.
    pub tokens: BTreeMap<String, BTreeMap<String, TokenSpec>>,
    pub custom_tokens: CustomTokensSpec,
    pub flags: BTreeSet<String>,
    pub states: BTreeMap<String, StateSpec>,
    /// Run status to the color token it is painted in.
    pub statuses: BTreeMap<String, String>,
    pub tones: Vec<String>,
    pub parts: BTreeMap<String, PartSpec>,
    pub part_style: PartStyleSpec,
    pub effects: BTreeMap<String, EffectSpec>,
    /// The attribute the effects level is written to (`data-effects`).
    pub effects_attribute: String,
    pub slots: BTreeMap<String, SlotSpec>,
    pub icons: IconsSpec,
    pub assets: AssetsSpec,
    pub graph: GraphSpec,
    pub terminal: TerminalSpec,
    pub annotations: BTreeMap<String, AnchorSpec>,
    pub contrast: ContrastSpec,
    pub guarded: GuardedSpec,
    pub reserved_ids: Vec<String>,
    pub aliases: AliasesSpec,
    /// The file as read, for what the model does not type.
    pub raw: Value,
}

impl ThemeContract {
    /// Reads the contract from the bytes of `theme-contract.json`.
    ///
    /// # Errors
    /// A [`ContractError`] when the bytes are not the contract.
    pub fn from_slice(bytes: &[u8]) -> Read<Self> {
        let value: Value =
            serde_json::from_slice(bytes).map_or_else(|_| fail("", "not JSON"), Ok)?;
        Self::from_json(value)
    }

    /// Reads the contract from its JSON.
    ///
    /// # Errors
    /// A [`ContractError`] when the JSON is not in the contract's shape.
    pub fn from_json(raw: Value) -> Read<Self> {
        let root = object(&raw, "")?;
        let at = |key: &str| format!("/{key}");
        let section =
            |key: &str| -> Read<&Map<String, Value>> { object(member(root, key, "")?, &at(key)) };
        let version = u32::try_from(count_of(root, "version", "")?)
            .map_or_else(|_| fail("/version", "too large"), Ok)?;
        let tokens = read_tokens(section("tokens")?)?;
        let contract = Self {
            version,
            modes: texts(member(root, "modes", "")?, "/modes")?,
            layers: texts(member(root, "layers", "")?, "/layers")?,
            touches: name_set(
                member(section("touches")?, "names", "/touches")?,
                "/touches/names",
            )?
            .into_iter()
            .collect(),
            value_types: read_value_types(
                section("value_types")?,
                section("value_rules")?,
                section("naming")?,
            )?,
            token_blocks: texts_of(section("token_blocks")?, "blocks", "/token_blocks")?,
            tokens,
            custom_tokens: read_custom(section("custom_tokens")?)?,
            flags: name_set(member(root, "flags", "")?, "/flags")?,
            states: section("states")?
                .iter()
                .map(|(k, v)| {
                    let at = format!("/states/{k}");
                    let state = object(v, &at)?;
                    Ok((
                        k.clone(),
                        StateSpec {
                            pseudo: texts_of(state, "pseudo", &at)?,
                            aria: texts_of(state, "aria", &at)?,
                        },
                    ))
                })
                .collect::<Read<_>>()?,
            statuses: section("statuses")?
                .iter()
                .map(|(k, v)| {
                    let at = format!("/statuses/{k}");
                    Ok((k.clone(), text_of(object(v, &at)?, "token", &at)?))
                })
                .collect::<Read<_>>()?,
            tones: texts(member(root, "tones", "")?, "/tones")?,
            parts: section("parts")?
                .iter()
                .map(|(k, v)| Ok((k.clone(), read_part(v, &format!("/parts/{k}"))?)))
                .collect::<Read<_>>()?,
            part_style: read_part_style(section("part_style")?)?,
            effects: section("effects")?
                .iter()
                .map(|(k, v)| Ok((k.clone(), read_effect(v, &format!("/effects/{k}"))?)))
                .collect::<Read<_>>()?,
            effects_attribute: text_of(section("effects_level")?, "attribute", "/effects_level")?,
            slots: section("slots")?
                .iter()
                .map(|(k, v)| Ok((k.clone(), read_slot(v, &format!("/slots/{k}"))?)))
                .collect::<Read<_>>()?,
            icons: read_icons(section("icons")?)?,
            assets: read_assets(section("assets")?)?,
            graph: read_graph(section("graph")?)?,
            terminal: read_terminal(section("terminal")?)?,
            annotations: object(
                member(section("annotations")?, "anchors", "/annotations")?,
                "/annotations/anchors",
            )?
            .iter()
            .map(|(k, v)| {
                let at = format!("/annotations/anchors/{k}");
                let anchor = object(v, &at)?;
                Ok((
                    k.clone(),
                    AnchorSpec {
                        key: text_of(anchor, "key", &at)?,
                        guarded: flag_of(anchor, "guarded"),
                        surface: anchor
                            .get("surface")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    },
                ))
            })
            .collect::<Read<_>>()?,
            contrast: read_contrast(root)?,
            guarded: read_guarded(section("guarded")?)?,
            reserved_ids: texts(member(root, "reserved_ids", "")?, "/reserved_ids")?,
            aliases: {
                let aliases = section("aliases")?;
                let map = |key: &str| {
                    aliases.get(key).map_or(Ok(BTreeMap::new()), |v| {
                        string_map(v, &format!("/aliases/{key}"))
                    })
                };
                AliasesSpec {
                    tokens: map("tokens")?,
                    parts: map("parts")?,
                    slots: map("slots")?,
                    icons: map("icons")?,
                }
            },
            raw: Value::Null,
        };
        Ok(Self { raw, ..contract })
    }

    /// The token of a group, by its key.
    #[must_use]
    pub fn token(&self, group: &str, key: &str) -> Option<&TokenSpec> {
        self.tokens.get(group).and_then(|g| g.get(key))
    }

    /// Whether no pack may take this id.
    #[must_use]
    pub fn is_reserved_id(&self, id: &str) -> bool {
        self.reserved_ids.iter().any(|r| r == id)
    }
}

fn read_value_types(
    types: &Map<String, Value>,
    rules: &Map<String, Value>,
    naming: &Map<String, Value>,
) -> Read<ValueTypesSpec> {
    let ty = |key: &str| {
        object(
            member(types, key, "/value_types")?,
            &format!("/value_types/{key}"),
        )
    };
    let animation = ty("animation")?;
    let names = object(
        member(animation, "names", "/value_types/animation")?,
        "/value_types/animation/names",
    )?;
    let animations = names
        .iter()
        .map(|(name, v)| {
            let at = format!("/value_types/animation/names/{name}");
            let spec = object(v, &at)?;
            let period = match spec.get("period") {
                None => None,
                Some(p) => {
                    let p = object(p, &at)?;
                    Some([
                        number(member(p, "min", &at)?, &at)?,
                        number(member(p, "max", &at)?, &at)?,
                        number(member(p, "default", &at)?, &at)?,
                    ])
                }
            };
            Ok((
                name.clone(),
                AnimationSpec {
                    period,
                    once: flag_of(spec, "once"),
                },
            ))
        })
        .collect::<Read<_>>()?;
    let animation_fields = read_fields(
        member(animation, "fields", "/value_types/animation")?,
        "/value_types/animation/fields",
    )?;
    let animation_steps = animation_fields.get("steps").cloned().map_or_else(
        || fail("/value_types/animation/fields/steps", "missing"),
        Ok,
    )?;
    let font = ty("font")?;
    let fallbacks = object(
        member(font, "fallbacks", "/value_types/font")?,
        "/value_types/font/fallbacks",
    )?
    .iter()
    .map(|(k, v)| Ok((k.clone(), texts(v, "/value_types/font/fallbacks")?)))
    .collect::<Read<_>>()?;
    let view_box = ty("view-box")?;
    let side = |key: &str| -> Read<[f64; 2]> {
        let at = format!("/value_types/view-box/{key}");
        let f = object(member(view_box, key, "/value_types/view-box")?, &at)?;
        Ok([
            number(member(f, "min", &at)?, &at)?,
            number(member(f, "max", &at)?, &at)?,
        ])
    };
    let pack_names = object(
        member(naming, "pack_names", "/naming")?,
        "/naming/pack_names",
    )?;
    Ok(ValueTypesSpec {
        value_max_bytes: size_of(rules, "max_bytes", "/value_rules")?,
        name_max_bytes: size_of(pack_names, "max_bytes", "/naming/pack_names")?,
        path_max_bytes: size_of(ty("path")?, "max_bytes", "/value_types/path")?,
        font_family_max_bytes: size_of(
            ty("font-family")?,
            "max_bytes",
            "/value_types/font-family",
        )?,
        animations,
        animation_steps,
        font: read_fields(
            member(font, "fields", "/value_types/font")?,
            "/value_types/font/fields",
        )?,
        font_fallbacks: fallbacks,
        view_box: [
            side("min_x")?,
            side("min_y")?,
            side("width")?,
            side("height")?,
        ],
    })
}

fn read_tokens(tokens: &Map<String, Value>) -> Read<BTreeMap<String, BTreeMap<String, TokenSpec>>> {
    tokens
        .iter()
        .map(|(group, keys)| {
            let at = format!("/tokens/{group}");
            let keys = object(keys, &at)?
                .iter()
                .map(|(key, v)| {
                    let at = format!("{at}/{key}");
                    let map = object(v, &at)?;
                    Ok((
                        key.clone(),
                        TokenSpec {
                            css: text_of(map, "css", &at)?,
                            field: FieldSpec::read(v, &at)?,
                            reference: map.get("reference").and_then(Value::as_f64),
                        },
                    ))
                })
                .collect::<Read<_>>()?;
            Ok((group.clone(), keys))
        })
        .collect()
}

fn read_custom(custom: &Map<String, Value>) -> Read<CustomTokensSpec> {
    Ok(CustomTokensSpec {
        groups: read_fields(
            member(custom, "groups", "/custom_tokens")?,
            "/custom_tokens/groups",
        )?,
        max: size_of(custom, "max", "/custom_tokens")?,
        css_prefix: text_of(custom, "css_prefix", "/custom_tokens")?,
    })
}

fn read_part(value: &Value, at: &str) -> Read<PartSpec> {
    let map = object(value, at)?;
    let only = match map.get("only") {
        None => BTreeMap::new(),
        Some(v) => object(v, &format!("{at}/only"))?
            .iter()
            .map(|(effect, places)| {
                let places = object(places, &format!("{at}/only/{effect}"))?
                    .iter()
                    .map(|(dim, values)| Ok((dim.clone(), texts(values, at)?)))
                    .collect::<Read<_>>()?;
                Ok((effect.clone(), places))
            })
            .collect::<Read<_>>()?,
    };
    Ok(PartSpec {
        group: map
            .get("group")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        flags: texts_of(map, "flags", at)?.into_iter().collect(),
        variants: texts_of(map, "variants", at)?,
        sizes: texts_of(map, "sizes", at)?,
        tones: texts_of(map, "tones", at)?,
        kinds: texts_of(map, "kinds", at)?,
        states: texts_of(map, "states", at)?,
        statuses: texts_of(map, "statuses", at)?,
        only,
        surface: map
            .get("surface")
            .and_then(Value::as_str)
            .map(str::to_owned),
        display_max: map.get("display_max").and_then(Value::as_f64),
    })
}

fn read_part_style(style: &Map<String, Value>) -> Read<PartStyleSpec> {
    let entry = object(member(style, "entry", "/part_style")?, "/part_style/entry")?;
    Ok(PartStyleSpec {
        dimensions: entry
            .keys()
            .filter(|k| *k != "base" && !k.starts_with('<'))
            .cloned()
            .collect(),
        order: texts(member(style, "order", "/part_style")?, "/part_style/order")?,
        properties: read_fields(
            member(style, "properties", "/part_style")?,
            "/part_style/properties",
        )?,
        refused: texts_of(style, "refused", "/part_style")?,
    })
}

fn read_effect(value: &Value, at: &str) -> Read<EffectSpec> {
    let map = object(value, at)?;
    let spec = if let Some(v) = map.get("value") {
        FieldSpec::read(v, &format!("{at}/value"))?
    } else if let (Some(layers), Some(kinds)) = (map.get("layers"), map.get("kinds")) {
        // A decoration: a layer per name, each one of the kinds, told apart by its `kind`.
        let kinds = read_fields(kinds, &format!("{at}/kinds"))?;
        let layer = FieldSpec {
            forms: kinds,
            ..FieldSpec::of(ValueType::OneOf)
        };
        FieldSpec::object(
            texts(layers, &format!("{at}/layers"))?
                .into_iter()
                .map(|name| (name, layer.clone()))
                .collect(),
        )
    } else {
        FieldSpec {
            exactly_one_of: texts_of(map, "exactly_one_of", at)?,
            ..FieldSpec::object(read_fields(
                member(map, "fields", at)?,
                &format!("{at}/fields"),
            )?)
        }
    };
    let never = match map.get("rules").and_then(Value::as_object) {
        Some(rules) => texts_of(rules, "never", at)?,
        None => Vec::new(),
    };
    Ok(EffectSpec {
        flag: text_of(map, "flag", at)?,
        value: spec,
        states: texts_of(map, "states", at)?,
        or_state: map
            .get("or_state")
            .and_then(Value::as_str)
            .map(str::to_owned),
        parts: texts_of(map, "parts", at)?,
        never,
    })
}

fn read_slot(value: &Value, at: &str) -> Read<SlotSpec> {
    let map = object(value, at)?;
    Ok(SlotSpec {
        value: FieldSpec::read(value, at)?,
        param_of: map
            .get("param_of")
            .and_then(Value::as_str)
            .map(str::to_owned),
        when: map
            .get("when")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        guarded: flag_of(map, "guarded"),
        surface: map
            .get("surface")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn read_icons(icons: &Map<String, Value>) -> Read<IconsSpec> {
    let format = object(member(icons, "format", "/icons")?, "/icons/format")?;
    let mut names = name_set(member(icons, "names", "/icons")?, "/icons/names")?;
    if let Some(drawn) = icons.get("drawn").and_then(Value::as_object) {
        names.extend(texts_of(drawn, "names", "/icons/drawn")?);
    }
    Ok(IconsSpec {
        contexts: texts(member(icons, "contexts", "/icons")?, "/icons/contexts")?,
        set: read_fields(member(format, "set", "/icons/format")?, "/icons/format/set")?,
        max_paths: size_of(format, "max_paths", "/icons/format")?,
        names,
    })
}

fn read_assets(assets: &Map<String, Value>) -> Read<AssetsSpec> {
    let at = "/assets";
    let kinds = object(member(assets, "kinds", at)?, "/assets/kinds")?
        .iter()
        .map(|(kind, v)| {
            let at = format!("/assets/kinds/{kind}");
            let k = object(v, &at)?;
            Ok((
                kind.clone(),
                AssetKindSpec {
                    formats: texts_of(k, "formats", &at)?,
                    max_bytes: count_of(k, "max_bytes", &at)?,
                    max_count: k.get("max_count").and_then(Value::as_u64),
                    still: flag_of(k, "still"),
                    max_side_px: k.get("max_side_px").and_then(Value::as_u64),
                    max_seconds: k.get("max_seconds").and_then(Value::as_u64),
                },
            ))
        })
        .collect::<Read<_>>()?;
    let l = object(member(assets, "limits", at)?, "/assets/limits")?;
    let limit = |key: &str| count_of(l, key, "/assets/limits");
    let limits = AssetLimits {
        max_assets: limit("max_assets")?,
        manifest_bytes: limit("manifest_bytes")?,
        theme_bytes: limit("theme_bytes")?,
        icons_bytes: limit("icons_bytes")?,
        vectors_bytes: limit("vectors_bytes")?,
        raw_css_bytes: limit("raw_css_bytes")?,
        pack_bytes: limit("pack_bytes")?,
        compiled_bytes: limit("compiled_bytes")?,
        installed_themes: limit("installed_themes")?,
    };
    let slots = object(member(assets, "slots", at)?, "/assets/slots")?;
    let image_slots = object(
        member(slots, "images", "/assets/slots")?,
        "/assets/slots/images",
    )?
    .iter()
    .map(|(name, v)| {
        let s = object(v, "/assets/slots/images")?;
        Ok((
            name.clone(),
            ArtSlotSpec {
                takes: texts_of(s, "takes", "/assets/slots/images")?,
                guarded: flag_of(s, "guarded"),
                surface: s.get("surface").and_then(Value::as_str).map(str::to_owned),
            },
        ))
    })
    .collect::<Read<_>>()?;
    let sub = |key: &str| object(member(assets, key, at)?, &format!("/assets/{key}"));
    let fields_of = |key: &str| -> Read<BTreeMap<String, FieldSpec>> {
        read_fields(
            member(sub(key)?, "fields", at)?,
            &format!("/assets/{key}/fields"),
        )
    };
    let backdrop = sub("backdrop")?;
    let sprite = sub("sprite")?;
    let vectors = sub("vectors")?;
    Ok(AssetsSpec {
        kinds,
        limits,
        image_slots,
        sound_slots: name_set(
            member(slots, "sounds", "/assets/slots")?,
            "/assets/slots/sounds",
        )?,
        picture: fields_of("picture")?,
        backdrop: fields_of("backdrop")?,
        backdrop_surfaces: string_map(
            member(backdrop, "surfaces", at)?,
            "/assets/backdrop/surfaces",
        )?,
        backdrop_reduced_max: number(
            member(backdrop, "reduced_max", at)?,
            "/assets/backdrop/reduced_max",
        )?,
        sprite: fields_of("sprite")?,
        sprite_max_loops_per_second: count_of(sprite, "max_loops_per_second", "/assets/sprite")?,
        max_drawings: size_of(vectors, "max_drawings", "/assets/vectors")?,
        drawing: read_fields(member(vectors, "drawing", at)?, "/assets/vectors/drawing")?,
        drawing_path: read_fields(member(vectors, "path", at)?, "/assets/vectors/path")?,
    })
}

fn read_graph(graph: &Map<String, Value>) -> Read<GraphSpec> {
    let at = "/graph";
    let edge = object(member(graph, "edge", at)?, "/graph/edge")?;
    let path = object(member(edge, "path", "/graph/edge")?, "/graph/edge/path")?;
    let path_forms = object(
        member(path, "forms", "/graph/edge/path")?,
        "/graph/edge/path/forms",
    )?
    .iter()
    .map(|(form, v)| {
        let at = format!("/graph/edge/path/forms/{form}");
        let fields = match object(v, &at)?.get("fields") {
            Some(f) => read_fields(f, &format!("{at}/fields"))?,
            None => BTreeMap::new(),
        };
        Ok((form.clone(), fields))
    })
    .collect::<Read<_>>()?;
    let charts = object(member(graph, "charts", at)?, "/graph/charts")?;
    let colors = object(member(graph, "colors", at)?, "/graph/colors")?;
    let all = object(member(graph, "edge_all", at)?, "/graph/edge_all")?;
    Ok(GraphSpec {
        edge_kinds: texts(member(graph, "edge_kinds", at)?, "/graph/edge_kinds")?,
        edge_states: texts(member(graph, "edge_states", at)?, "/graph/edge_states")?,
        edge_state_order: texts(
            member(graph, "edge_state_order", at)?,
            "/graph/edge_state_order",
        )?,
        edge_all: text_of(all, "key", "/graph/edge_all")?,
        path_forms,
        paint: read_fields(member(edge, "paint", "/graph/edge")?, "/graph/edge/paint")?,
        port: read_fields(member(graph, "port", at)?, "/graph/port")?,
        background: read_fields(member(graph, "background", at)?, "/graph/background")?,
        chart_series: FieldSpec::read(
            member(charts, "series", "/graph/charts")?,
            "/graph/charts/series",
        )?,
        chart_fills: texts(
            member(charts, "fills", "/graph/charts")?,
            "/graph/charts/fills",
        )?,
        xyflow_colors: string_map(
            member(colors, "xyflow", "/graph/colors")?,
            "/graph/colors/xyflow",
        )?,
    })
}

fn read_terminal(terminal: &Map<String, Value>) -> Read<TerminalSpec> {
    let fields_value = member(terminal, "fields", "/terminal")?;
    let font_fallbacks = object(fields_value, "/terminal/fields")?
        .get("font")
        .and_then(Value::as_object)
        .map_or(Ok(Vec::new()), |font| {
            texts_of(font, "fallback", "/terminal/fields/font")
        })?;
    let colors = object(member(terminal, "colors", "/terminal")?, "/terminal/colors")?
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
        .collect();
    Ok(TerminalSpec {
        fields: read_fields(fields_value, "/terminal/fields")?,
        font_fallbacks,
        colors,
    })
}

fn read_pairs(value: &Value, at: &str) -> Read<Vec<ContrastPairSpec>> {
    let items = value
        .as_array()
        .map_or_else(|| fail(at, "not a list"), Ok)?;
    items
        .iter()
        .map(|item| {
            let pair = object(item, at)?;
            let (color, signal) = match (pair.get("text"), pair.get("signal")) {
                (Some(Value::String(text)), None) => (text.clone(), false),
                (None, Some(Value::String(signal))) => (signal.clone(), true),
                _ => return fail(at, "a pair names one text or one signal"),
            };
            Ok(ContrastPairSpec {
                color,
                signal,
                surface: text_of(pair, "surface", at)?,
                floor: text_of(pair, "floor", at)?,
                part: pair.get("part").and_then(Value::as_str).map(str::to_owned),
                display_floor: pair
                    .get("display_floor")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

fn read_contrast(root: &Map<String, Value>) -> Read<ContrastSpec> {
    let floors = object(member(root, "contrast_floors", "")?, "/contrast_floors")?
        .iter()
        .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n)))
        .collect();
    let rules = object(member(root, "contrast_rules", "")?, "/contrast_rules")?;
    let extremes = object(
        member(rules, "picture_extremes", "/contrast_rules")?,
        "/contrast_rules/picture_extremes",
    )?;
    let advisories = object(
        member(root, "contrast_advisories", "")?,
        "/contrast_advisories",
    )?;
    Ok(ContrastSpec {
        floors,
        pairs: read_pairs(member(root, "contrast_pairs", "")?, "/contrast_pairs")?,
        advisories: read_pairs(
            member(advisories, "pairs", "/contrast_advisories")?,
            "/contrast_advisories/pairs",
        )?,
        picture_trim: number(
            member(extremes, "trim", "/contrast_rules/picture_extremes")?,
            "/contrast_rules/picture_extremes/trim",
        )?,
    })
}

fn read_guarded(guarded: &Map<String, Value>) -> Read<GuardedSpec> {
    let set = |key: &str| -> Read<BTreeSet<String>> {
        Ok(texts_of(guarded, key, "/guarded")?.into_iter().collect())
    };
    Ok(GuardedSpec {
        token_groups: set("token_groups")?,
        slots: set("slots")?,
        anchors: set("anchors")?,
        art: set("art")?,
        fonts: set("fonts")?,
        effects: set("effects")?,
        part_styles: flag_of(guarded, "part_styles"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme_values::{
        GRADIENT_POSITION, MAX_GRADIENT_STOPS, MAX_NAME_BYTES, MAX_PATH_BYTES, MAX_SHADOWS,
        MAX_VALUE_BYTES, RADIAL_AT, RADIAL_SIZE,
    };
    use flow_contracts::ThemePackTouch;

    type R = Result<(), Box<dyn std::error::Error>>;

    fn contract() -> Result<ThemeContract, ContractError> {
        ThemeContract::from_slice(include_bytes!("../../../definitions/theme-contract.json"))
    }

    #[test]
    fn the_contract_reads_into_the_model() -> R {
        let c = contract()?;
        assert_eq!(c.version, 1);
        assert_eq!(c.modes, ["light", "dark"]);
        assert_eq!(c.token_blocks, ["shared", "light", "dark"]);
        assert!(
            c.token("color", "primary")
                .is_some_and(|t| t.css == "--primary")
        );
        assert_eq!(c.custom_tokens.css_prefix, "--x-");
        assert!(
            c.parts
                .get("page-title")
                .is_some_and(|p| p.flags.contains("display"))
        );
        assert_eq!(
            c.reserved_ids,
            ["base", "default", "safe", "system", "light", "dark"]
        );
        assert!(c.icons.names.contains("sun") && c.icons.names.contains("home"));
        assert_eq!(c.assets.limits.max_assets, 64);
        assert!(c.graph.edge_kinds.iter().all(|k| *k != c.graph.edge_all));
        assert!(
            c.effects
                .get("glass")
                .is_some_and(|g| g.never.contains(&"node-card".to_owned()))
        );
        assert_eq!(c.contrast.picture_trim, 0.005);
        // Every flag a part, a property or an effect names is a flag of the contract.
        for part in c.parts.values() {
            assert!(part.flags.iter().all(|f| c.flags.contains(f)), "{part:?}");
            assert!(
                part.states.iter().all(|s| c.states.contains_key(s)),
                "{part:?}"
            );
        }
        for effect in c.effects.values() {
            assert!(c.flags.contains(&effect.flag), "{effect:?}");
        }
        for property in c.part_style.properties.values() {
            assert!(property.flag.iter().all(|f| c.flags.contains(f)));
        }
        assert_eq!(
            ThemeContract::from_slice(b"[]").map(|_| ()),
            Err(ContractError {
                at: String::new(),
                reason: "not an object",
            })
        );
        Ok(())
    }

    #[test]
    fn the_touches_of_the_contract_are_the_touches_of_the_wire() -> R {
        let c = contract()?;
        let wire: Vec<String> = [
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
        ]
        .iter()
        .map(|t| serde_json::to_value(t).map(|v| v.as_str().unwrap_or_default().to_owned()))
        .collect::<Result<_, _>>()?;
        let mut contract = c.touches.clone();
        contract.sort();
        let mut sorted = wire.clone();
        sorted.sort();
        assert_eq!(contract, sorted);
        // And every name of the contract reads as a touch of the wire.
        for name in &c.touches {
            serde_json::from_value::<ThemePackTouch>(Value::String(name.clone()))?;
        }
        Ok(())
    }

    #[test]
    fn the_bounds_the_value_parsers_hold_are_the_contracts() -> R {
        let c = contract()?;
        let raw = &c.raw["value_types"];
        assert_eq!(c.value_types.value_max_bytes, MAX_VALUE_BYTES);
        assert_eq!(c.value_types.path_max_bytes, MAX_PATH_BYTES);
        assert_eq!(c.value_types.name_max_bytes, MAX_NAME_BYTES);
        assert_eq!(c.value_types.font_family_max_bytes, MAX_NAME_BYTES);
        assert_eq!(
            raw["shadow"]["max_layers"].as_u64(),
            Some(MAX_SHADOWS as u64)
        );
        let layer = &raw["shadow"]["layer"];
        for (field, [min, max]) in [
            ("x", [-32.0, 32.0]),
            ("y", [-32.0, 32.0]),
            ("blur", [0.0, 96.0]),
            ("spread", [-32.0, 32.0]),
        ] {
            assert_eq!(
                (layer[field]["min"].as_f64(), layer[field]["max"].as_f64()),
                (Some(min), Some(max)),
                "{field}"
            );
        }
        let gradient = &raw["gradient"];
        assert_eq!(
            gradient["stops"]["max_items"].as_u64(),
            Some(MAX_GRADIENT_STOPS as u64)
        );
        let radial = &gradient["kinds"]["radial"];
        let bounds = |v: &Value| (v["min"].as_f64(), v["max"].as_f64());
        assert_eq!(
            bounds(&radial["size"]["items"]),
            (Some(RADIAL_SIZE.min), Some(RADIAL_SIZE.max))
        );
        assert_eq!(
            bounds(&radial["at"]["items"]),
            (Some(RADIAL_AT.min), Some(RADIAL_AT.max))
        );
        let conic = &gradient["kinds"]["conic"]["at"]["items"];
        assert_eq!(
            bounds(conic),
            (Some(GRADIENT_POSITION.min), Some(GRADIENT_POSITION.max))
        );
        assert_eq!(
            bounds(&gradient["stops"]["stop"]["at"]),
            (Some(0.0), Some(100.0))
        );
        let color = &raw["color"]["bounds"];
        assert_eq!(color["chroma"], serde_json::json!([0, 0.5]));
        assert_eq!(raw["easing"]["steps"]["max"].as_u64(), Some(32));
        assert_eq!(
            raw["font-axes"]["axes"]["wdth"],
            serde_json::json!({ "min": 75, "max": 125 })
        );
        Ok(())
    }
}

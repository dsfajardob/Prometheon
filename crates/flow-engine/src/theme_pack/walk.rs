//! The walk of a theme's values against the contract: the dispatch by type, numbers,
//! lengths, choices, lists, objects and one-ofs.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::theme_contract::{FieldSpec, ThemeContract, ValueType};
use crate::theme_values::{
    Easing, FontAxes, FontFamily, Length, LengthUnit, PathData, RefGroup, Time, TokenRef,
    ValueError, ViewBox, number_from_json,
};

use super::{
    AssetFacts, At, Notes, R, bounds, field_error, invalid, items_out_of_bounds, object, same,
    text, value_error,
};

/// One value the theme gives one of its own tokens, in one block.
pub(super) struct CustomValue {
    pub(super) block: String,
    pub(super) at: At,
    pub(super) value: Value,
    /// It names nothing this core lacks, and neither does what it stands on.
    pub(super) kept: bool,
}

/// A token the theme names itself.
pub(super) struct CustomToken {
    pub(super) group: String,
    pub(super) values: Vec<CustomValue>,
}

/// The mode a token block is read in: `light` or `dark`; `None` for `shared`, read in each.
pub(super) fn mode_of(block: &str) -> Option<&'static str> {
    match block {
        "light" => Some("light"),
        "dark" => Some("dark"),
        _ => None,
    }
}

/// Specs the contract writes in pieces, put together once.
pub(super) struct Extra {
    pub(super) picture: BTreeMap<String, FieldSpec>,
    pub(super) backdrop: BTreeMap<String, FieldSpec>,
    pub(super) art_vector: BTreeMap<String, FieldSpec>,
    pub(super) sound: FieldSpec,
    pub(super) fills: FieldSpec,
}

impl Extra {
    pub(super) fn new(c: &ThemeContract) -> Self {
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
pub(super) struct Place<'p> {
    pub(super) state: Option<&'p str>,
    pub(super) dim: Option<(&'p str, &'p str)>,
}

pub(super) struct Walk<'a> {
    pub(super) c: &'a ThemeContract,
    pub(super) extra: &'a Extra,
    pub(super) assets: &'a BTreeMap<String, AssetFacts>,
    pub(super) theme_file: String,
    pub(super) drawings: BTreeSet<String>,
    pub(super) sprites: BTreeSet<String>,
    pub(super) custom: BTreeMap<String, CustomToken>,
    pub(super) notes: Notes,
    /// A part style or an effect is read: a custom number or length may stand for a value.
    pub(super) custom_ok: bool,
    /// The flags of the part whose style block is read.
    pub(super) part_flags: Option<&'a BTreeSet<String>>,
    /// The box of the drawing whose paths are read.
    pub(super) view: Option<ViewBox>,
    /// The fallbacks the font being read may name, where fewer than every one.
    pub(super) font_fallbacks: Option<&'a [String]>,
    /// The modes the pack has.
    pub(super) modes: Vec<&'static str>,
    /// The mode the value being read is read in (its token block, or the half of a
    /// `{ light, dark }` value); `None` for every mode of the pack.
    pub(super) mode: Option<&'static str>,
}

impl<'a> Walk<'a> {
    pub(super) fn new(
        c: &'a ThemeContract,
        extra: &'a Extra,
        assets: &'a BTreeMap<String, AssetFacts>,
        theme_file: &str,
        modes: Vec<&'static str>,
        notes: Notes,
    ) -> Self {
        Self {
            c,
            extra,
            assets,
            theme_file: theme_file.to_owned(),
            drawings: BTreeSet::new(),
            sprites: BTreeSet::new(),
            custom: BTreeMap::new(),
            notes,
            custom_ok: false,
            part_flags: None,
            view: None,
            font_fallbacks: None,
            modes,
            mode: None,
        }
    }

    pub(super) fn value(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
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
            let outer = self.mode;
            for (mode, value) in map {
                self.mode = mode_of(mode);
                let read = self.value_once(spec, value, &at.field(mode));
                self.mode = outer;
                kept &= read?;
            }
            return Ok(kept);
        }
        self.value_once(spec, v, at)
    }

    /// A use of the theme's own token `name`, of `group`. Refused when the theme does not give
    /// it in every mode the value is read in, or gives it in another group. `Ok(false)`, with
    /// the use reported and left out, when the theme gave it but a value was left out for
    /// naming something this core does not know: what stands on it goes too.
    pub(super) fn custom_ref(&mut self, name: &str, group: &str, at: &At) -> R<bool> {
        let Some(token) = self.custom.get(name) else {
            return Err(invalid(
                at,
                "It names a custom token the theme does not give.",
            ));
        };
        if token.group != group {
            return Err(invalid(at, "It names a custom token of another group."));
        }
        let modes = self.mode.map_or_else(|| self.modes.clone(), |m| vec![m]);
        let covers = |kept_only: bool| {
            modes.iter().all(|mode| {
                token
                    .values
                    .iter()
                    .any(|v| (v.kept || !kept_only) && (v.block == "shared" || v.block == *mode))
            })
        };
        let (given, kept) = (covers(false), covers(true));
        if !given {
            return Err(invalid(
                at,
                "It names a custom token the theme does not give in every mode this value is read in.",
            ));
        }
        if !kept {
            self.notes.unknown.push(at.text());
        }
        Ok(kept)
    }

    /// Checks one value against its spec. `Ok(false)` means the value names something this
    /// core does not know: it was reported, and its container leaves it out.
    pub(super) fn value_once(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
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
            ValueType::Time => Time::from_json(v, bounds(spec))
                .map(|_| true)
                .map_err(|e| field_error(e, v, at, bounds(spec))),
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

    pub(super) fn number(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        if self.custom_ok
            && let Some(t) = v.as_str()
            && t.trim_start().starts_with('{')
        {
            return self.custom_use("number", spec, v, at);
        }
        let n =
            number_from_json(v, bounds(spec)).map_err(|e| field_error(e, v, at, bounds(spec)))?;
        if spec.ty == ValueType::Integer && n.to_f64().fract() != 0.0 {
            return Err(invalid(at, "It is not a whole number."));
        }
        Ok(true)
    }

    pub(super) fn length(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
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
            .map_err(|e| field_error(e, v, at, bounds(spec)))
    }

    /// `{custom.<name>}` as the whole value of a number or a length of a part style or an
    /// effect: the token must be of that group, and its value in each mode must pass the
    /// field it stands for.
    pub(super) fn custom_use(
        &mut self,
        group: &str,
        spec: &FieldSpec,
        v: &Value,
        at: &At,
    ) -> R<bool> {
        let token = TokenRef::parse(text(v, at)?).map_err(|e| value_error(e, v, at))?;
        if token.group() != RefGroup::Custom {
            return Err(invalid(at, "Only a custom token may stand for this value."));
        }
        if !self.custom_ref(token.name(), group, at)? {
            return Ok(false);
        }
        let values: Vec<Value> = self
            .custom
            .get(token.name())
            .map(|t| {
                t.values
                    .iter()
                    .filter(|v| v.kept)
                    .map(|v| v.value.clone())
                    .collect()
            })
            .unwrap_or_default();
        self.custom_ok = false;
        let checked = values
            .iter()
            .try_for_each(|value| self.value_once(spec, value, at).map(|_| ()));
        self.custom_ok = true;
        checked.map(|()| true)
    }

    pub(super) fn choice(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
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

    pub(super) fn list(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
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
    pub(super) fn fields(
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
    pub(super) fn one_of(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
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
}

/// Whether a field read under `only_with` is read: each sibling it names has one of the
/// values, given or by default.
pub(super) fn active(
    spec: &FieldSpec,
    map: &Map<String, Value>,
    specs: &BTreeMap<String, FieldSpec>,
) -> bool {
    spec.only_with.iter().all(|(sibling, values)| {
        map.get(sibling)
            .or_else(|| specs.get(sibling).and_then(|s| s.default.as_ref()))
            .is_some_and(|current| values.iter().any(|v| same(v, current)))
    })
}

pub(super) fn kind_matches(c: &ThemeContract, form: &FieldSpec, kind: &str) -> bool {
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
pub(super) fn shape_matches(c: &ThemeContract, form: &FieldSpec, v: &Value) -> bool {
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

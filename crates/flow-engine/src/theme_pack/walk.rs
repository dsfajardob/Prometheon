//! The walk of a theme's values against the contract: the dispatch by type, numbers,
//! lengths, choices, lists, objects and one-ofs.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::theme_contract::{FieldSpec, ThemeContract, ValueType};
use crate::theme_values::{
    Easing, FontAxes, FontFamily, Length, LengthUnit, PathData, RefGroup, Time, TokenRef,
    ValueError, ViewBox, number_from_json,
};

use super::tokens::token_alias;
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

/// A form of an art (`assets.art.forms`): the key that says it, and the fields it takes.
pub(super) struct ArtForm {
    pub(super) name: String,
    pub(super) key: String,
    pub(super) fields: BTreeMap<String, FieldSpec>,
    /// Its fields on a slot of `backdrop.surfaces`, where the form names more
    /// (`backdrop_fields_of`).
    pub(super) backdrop: Option<BTreeMap<String, FieldSpec>>,
    /// The fields that name a sprite of theme.json (the value type `sprite`).
    pub(super) sprites: BTreeSet<String>,
}

/// What becomes of an art that breaks the rule of its forms (`assets.art.outcomes`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ArtOutcome {
    /// Refused, `invalid_value`.
    Refused,
    /// Left out and listed in `unknown_names`.
    Unknown,
    /// Left out and listed among the entries ignored.
    Ignored,
}

/// The outcomes of an art that holds two forms, none, or one its slot does not take.
pub(super) struct ArtOutcomes {
    pub(super) two_forms: ArtOutcome,
    pub(super) no_form: ArtOutcome,
    pub(super) form_not_taken: ArtOutcome,
}

/// Specs the contract writes in pieces, put together once.
pub(super) struct Extra {
    pub(super) art: Vec<ArtForm>,
    pub(super) art_outcomes: ArtOutcomes,
    /// What a sound slot takes (`assets.sounds.value`); `None` in a contract without it.
    pub(super) sound: Option<FieldSpec>,
    pub(super) fills: FieldSpec,
}

impl Extra {
    pub(super) fn new(c: &ThemeContract) -> Self {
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
            art: art_forms(c),
            art_outcomes: ArtOutcomes {
                two_forms: art_outcome(c, "two_forms"),
                no_form: art_outcome(c, "no_form"),
                form_not_taken: art_outcome(c, "form_not_taken"),
            },
            sound: c
                .raw
                .pointer("/assets/sounds/value")
                .and_then(|v| FieldSpec::read(v, "/assets/sounds/value").ok()),
            fills: FieldSpec {
                items: Some(Box::new(fill)),
                max_items: c.graph.chart_series.max_items,
                ..FieldSpec::of(ValueType::List)
            },
        }
    }
}

/// The forms of an art, as the contract writes them: each its key, its own `fields`, and the
/// fields of the sections it names (`fields_of`, `backdrop_fields_of`, written with dots).
fn art_forms(c: &ThemeContract) -> Vec<ArtForm> {
    let Some(forms) = c
        .raw
        .pointer("/assets/art/forms")
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let section = |form: &Value, key: &str| {
        form.get(key).and_then(Value::as_str).and_then(|path| {
            c.raw
                .pointer(&format!("/{}/fields", path.replace('.', "/")))
        })
    };
    forms
        .iter()
        .filter_map(|(name, form)| {
            let key = form.get("key")?.as_str()?.to_owned();
            let mut fields = BTreeMap::new();
            let mut sprites = BTreeSet::new();
            read_fields_into(section(form, "fields_of"), &mut fields, &mut sprites);
            read_fields_into(form.get("fields"), &mut fields, &mut sprites);
            let backdrop = section(form, "backdrop_fields_of").map(|more| {
                let mut all = fields.clone();
                read_fields_into(Some(more), &mut all, &mut sprites);
                all
            });
            Some(ArtForm {
                name: name.clone(),
                key,
                fields,
                backdrop,
                sprites,
            })
        })
        .collect()
}

/// The descriptors of an object of fields: a field of the type `sprite` is set apart, a note
/// written as text is skipped, and a descriptor this core cannot read is left out (a field
/// that names it is then reported, never refused).
fn read_fields_into(
    raw: Option<&Value>,
    fields: &mut BTreeMap<String, FieldSpec>,
    sprites: &mut BTreeSet<String>,
) {
    for (key, v) in raw.and_then(Value::as_object).into_iter().flatten() {
        if v.get("type").and_then(Value::as_str) == Some("sprite") {
            sprites.insert(key.clone());
        } else if let Ok(spec) = FieldSpec::read(v, key) {
            fields.insert(key.clone(), spec);
        }
    }
}

/// One outcome of `assets.art.outcomes`. A contract without it refuses the art, as a contract
/// before 1.2 did.
fn art_outcome(c: &ThemeContract, case: &str) -> ArtOutcome {
    let outcome = c
        .raw
        .pointer("/assets/art/outcomes")
        .and_then(|o| o.get(case));
    match outcome
        .and_then(|o| o.get("outcome"))
        .and_then(Value::as_str)
    {
        Some("ignored") => match outcome
            .and_then(|o| o.get("reported_in"))
            .and_then(Value::as_str)
        {
            Some("unknown_names") | None => ArtOutcome::Unknown,
            Some(_) => ArtOutcome::Ignored,
        },
        Some(_) | None => ArtOutcome::Refused,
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
            ValueType::Font => self.font(v, at).map(|()| true),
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

    /// The key of today for a choice of a part style that picks a token by its key and names
    /// an old one (`aliases.references`: the font role, radius, elevation or motion token of
    /// `text.font`, `radius`, `shadow` and `transition`): an alias of a token group whose keys
    /// hold every value of the choice, to one of those values.
    pub(super) fn key_alias(&self, spec: &FieldSpec, v: &Value) -> Option<&'a str> {
        let c = self.c;
        self.part_flags?;
        let old = v.as_str()?;
        let keys: Vec<&str> = spec
            .values
            .iter()
            .map(Value::as_str)
            .collect::<Option<_>>()?;
        if keys.is_empty() {
            return None;
        }
        c.tokens
            .iter()
            .filter(|(_, group)| keys.iter().all(|k| group.contains_key(*k)))
            .find_map(|(group, _)| token_alias(c, group, old).filter(|canon| keys.contains(canon)))
    }

    pub(super) fn choice(&mut self, spec: &FieldSpec, v: &Value, at: &At) -> R<bool> {
        let alias =
            if spec.allows(v) {
                None
            } else {
                Some(self.key_alias(spec, v).ok_or_else(|| {
                    invalid(at, "It is not one of the values the contract gives.")
                })?)
            };
        if let Some(name) = alias.or_else(|| v.as_str())
            && let Some(flag) = spec.value_flags.get(name)
            && let Some(flags) = self.part_flags
            && !flags.contains(flag)
        {
            return Err(invalid(
                at,
                "This part does not take this value: it lacks the flag for it.",
            ));
        }
        if let (Some(canon), Some(old)) = (alias, v.as_str()) {
            self.notes.retarget(at, old.to_owned(), canon.to_owned());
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
            .find(|f| f.ty == ValueType::Choice && (f.allows(v) || self.key_alias(f, v).is_some()))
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

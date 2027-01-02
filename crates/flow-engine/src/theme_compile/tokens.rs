//! Tokens: the values of each mode, the token rules, the fonts and their faces, the canvas
//! reset and, for the built-in theme, the reset of guarded subtrees.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::ThemeCompiledAsset;
use serde_json::{Map, Value};

use crate::theme_contract::{FieldSpec, ThemeContract, TokenSpec, ValueType};
use crate::theme_values::{
    Bounds, Color, CssVar, Decimal, Easing, FontAxes, FontFamily, FontWeight, Gradient, Length,
    LengthUnit, Oklch, RefGroup, ShadowList, Time, TokenRef, number_from_json,
};

use super::{
    C, CANVAS_PART, CompileScope, Cx, Rule, Scope, TokenRules, asset_kind, name, unusable, url,
};

/// The tokens of one mode, as the theme lies over the built-in pack: `shared`, then the mode's
/// block, of the built-in pack and then of the theme.
#[derive(Clone, Debug, PartialEq)]
pub struct ModeValues {
    pub mode: &'static str,
    /// Group, then key, to the value as the check passed it.
    pub tokens: BTreeMap<String, BTreeMap<String, Value>>,
    /// The theme's own tokens: name to group and value.
    pub custom: BTreeMap<String, (String, Value)>,
}

impl ModeValues {
    #[must_use]
    pub fn new(
        c: &ThemeContract,
        base: &Map<String, Value>,
        theme: &Map<String, Value>,
        mode: &'static str,
    ) -> Self {
        let mut tokens: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
        let mut custom = BTreeMap::new();
        for document in [base, theme] {
            for block in ["shared", mode] {
                let Some(groups) = document
                    .get("tokens")
                    .and_then(|t| t.get(block))
                    .and_then(Value::as_object)
                else {
                    continue;
                };
                for (group, keys) in groups {
                    let Some(keys) = keys.as_object() else {
                        continue;
                    };
                    if group == "custom" {
                        for (custom_group, names) in keys {
                            for (n, v) in names.as_object().into_iter().flatten() {
                                custom.insert(n.clone(), (custom_group.clone(), v.clone()));
                            }
                        }
                        continue;
                    }
                    for (key, v) in keys {
                        if c.token(group, key).is_some() {
                            tokens
                                .entry(group.clone())
                                .or_default()
                                .insert(key.clone(), v.clone());
                        }
                    }
                }
            }
        }
        Self {
            mode,
            tokens,
            custom,
        }
    }

    #[must_use]
    pub fn get(&self, group: &str, key: &str) -> Option<&Value> {
        self.tokens.get(group)?.get(key)
    }

    /// A length token in px, or `None` when it is not set or not in px.
    #[must_use]
    pub fn px(&self, group: &str, key: &str) -> Option<f64> {
        Length::from_json(self.get(group, key)?, LengthUnit::Px, ANY)
            .ok()
            .map(|l| l.value.to_f64())
    }

    /// A color as it is drawn in this mode: every reference followed, its alpha laid on the
    /// alpha of what it names. `None` for a reference to nothing, or a cycle.
    #[must_use]
    pub fn color(&self, color: &Color) -> Option<Oklch> {
        self.color_at(color, 0)
    }

    /// A color token by its key, as drawn in this mode.
    #[must_use]
    pub fn token_color(&self, key: &str) -> Option<Oklch> {
        let text = self.get("color", key)?.as_str()?;
        self.color(&Color::parse(text).ok()?)
    }

    fn color_at(&self, color: &Color, depth: usize) -> Option<Oklch> {
        if depth > 32 {
            return None;
        }
        match color {
            Color::Oklch(c) => Some(*c),
            Color::Ref { token, alpha } => {
                let text = match token.group() {
                    RefGroup::Color => self.get("color", token.name())?.as_str()?,
                    RefGroup::Custom => match self.custom.get(token.name()) {
                        Some((group, v)) if group == "color" => v.as_str()?,
                        Some(_) | None => return None,
                    },
                };
                let named = self.color_at(&Color::parse(text).ok()?, depth + 1)?;
                let a = alpha.map_or(1.0, Decimal::to_f64);
                Some(Oklch {
                    alpha: Decimal::from_f64(named.alpha.to_f64() * a).ok()?,
                    ..named
                })
            }
        }
    }
}

/// Bounds that hold any number: the values were held to their bounds by the check.
const ANY: Bounds = Bounds::new(f64::NEG_INFINITY, f64::INFINITY);

pub(super) fn bounds(spec: &FieldSpec) -> Bounds {
    Bounds::new(
        spec.min.unwrap_or(f64::NEG_INFINITY),
        spec.max.unwrap_or(f64::INFINITY),
    )
}

pub(super) fn unit_of(spec: &FieldSpec) -> LengthUnit {
    match spec.unit.as_deref() {
        Some("rem") => LengthUnit::Rem,
        Some("%") => LengthUnit::Percent,
        Some(_) | None => LengthUnit::Px,
    }
}

fn bad(what: &str) -> impl Fn(crate::theme_values::ValueError) -> super::CompileError + '_ {
    move |_| unusable(format!("a checked {what} does not read"))
}

pub(super) fn text_of<'v>(v: &'v Value, what: &str) -> C<&'v str> {
    v.as_str()
        .ok_or_else(|| unusable(format!("a checked {what} is not text")))
}

/// The CSS variable of a contract name, checked.
pub(super) fn css_var(css: &str) -> C<CssVar> {
    CssVar::new(css).map_err(|_| unusable("the contract names a CSS variable out of grammar"))
}

/// The theme's own token as a variable (`--x-<name>`), when the value is a whole reference.
pub(super) fn custom_var(c: &ThemeContract, v: &Value) -> C<Option<String>> {
    let Some(text) = v.as_str().filter(|t| t.trim_start().starts_with('{')) else {
        return Ok(None);
    };
    let token = TokenRef::parse(text).map_err(bad("reference"))?;
    if token.group() != RefGroup::Custom {
        return Err(unusable(
            "a number names a token that is not the theme's own",
        ));
    }
    let var = css_var(&format!("{}{}", c.custom_tokens.css_prefix, token.name()))?;
    Ok(Some(format!("var({var})")))
}

/// A color, written back.
pub(super) fn color_css(cx: &Cx<'_>, v: &Value) -> C<String> {
    let color = Color::parse(text_of(v, "color")?).map_err(bad("color"))?;
    color.to_css(&cx.var_of()).map_err(bad("color"))
}

/// A number, with the unit the host writes after it, or the theme's own number token.
pub(super) fn number_css(cx: &Cx<'_>, spec: &FieldSpec, v: &Value) -> C<String> {
    let unit = spec.css_unit.as_deref().unwrap_or("");
    if !unit.is_empty() && !matches!(unit, "em" | "deg" | "%" | "s") {
        return Err(unusable(
            "the contract gives a number a unit the compiler does not write",
        ));
    }
    if let Some(var) = custom_var(cx.c, v)? {
        return Ok(if unit.is_empty() {
            var
        } else {
            format!("calc({var} * 1{unit})")
        });
    }
    let n = number_from_json(v, bounds(spec)).map_err(bad("number"))?;
    Ok(format!("{n}{unit}"))
}

/// A length in its unit, or the theme's own length token where the unit is px.
pub(super) fn length_css(cx: &Cx<'_>, spec: &FieldSpec, v: &Value) -> C<String> {
    let unit = unit_of(spec);
    if unit == LengthUnit::Px
        && let Some(var) = custom_var(cx.c, v)?
    {
        return Ok(var);
    }
    Length::from_json(v, unit, bounds(spec))
        .map(|l| l.to_string())
        .map_err(bad("length"))
}

/// One length for every corner, or four.
pub(super) fn corners_css(spec: &FieldSpec, v: &Value) -> C<String> {
    let unit = unit_of(spec);
    let one = |x: &Value| {
        Length::from_json(x, unit, bounds(spec))
            .map(|l| l.to_string())
            .map_err(bad("radius"))
    };
    match v {
        Value::Array(items) if items.len() == 4 => {
            Ok(items.iter().map(one).collect::<C<Vec<_>>>()?.join(" "))
        }
        Value::Array(_) => Err(unusable("a checked radius has the wrong count of corners")),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
            one(v)
        }
    }
}

/// A fallback family of the contract: quoted where it holds a space, bare where it is a
/// keyword (`sans-serif`, `-apple-system`).
fn fallback_family(family: &str) -> C<String> {
    let checked = FontFamily::parse(family)
        .map_err(|_| unusable("a fallback family of the contract is out of grammar"))?;
    Ok(if family.contains(' ') {
        checked.to_css()
    } else {
        family.to_owned()
    })
}

/// The @font-face rules a compile writes, each once, and the fonts to load first.
struct Faces<'a> {
    assets: &'a BTreeMap<String, ThemeCompiledAsset>,
    rules: Vec<String>,
    preload: Vec<String>,
}

impl Faces<'_> {
    fn add(&mut self, family: &str, asset: &str, weight: &str, style: &str) -> C<()> {
        let compiled = self
            .assets
            .get(asset)
            .ok_or_else(|| unusable("a face names an asset the pack does not list"))?;
        let rule = format!(
            "@font-face {{\n  font-family: \"{family}\";\n  src: {} format(\"woff2\");\n  font-weight: {weight};\n  font-style: {style};\n  font-display: swap;\n}}\n",
            url(compiled)
        );
        if !self.rules.contains(&rule) {
            self.rules.push(rule);
        }
        if !self.preload.iter().any(|p| p == asset) {
            self.preload.push(asset.to_owned());
        }
        Ok(())
    }
}

/// A font value: `{font.<role>}`, or faces written under `family`, local families and the
/// contract's fallback list.
fn font_css(
    c: &ThemeContract,
    v: &Value,
    family: &str,
    fallbacks: &BTreeMap<String, Vec<String>>,
    faces: &mut Faces<'_>,
) -> C<String> {
    if let Some(text) = v.as_str() {
        let role = text
            .trim()
            .strip_prefix("{font.")
            .and_then(|r| r.strip_suffix('}'))
            .ok_or_else(|| unusable("a checked font reference does not read"))?;
        let token = c
            .token("font", role)
            .ok_or_else(|| unusable("a font refers to a role the contract lacks"))?;
        return Ok(format!("var({})", css_var(&token.css)?));
    }
    let map = v
        .as_object()
        .ok_or_else(|| unusable("a checked font is not an object"))?;
    let mut list = Vec::new();
    let given = map.get("faces").and_then(Value::as_array);
    if let Some(given) = given.filter(|f| !f.is_empty()) {
        for face in given {
            let asset = text_of(face.get("asset").unwrap_or(&Value::Null), "face")?;
            let weight = match face.get("weight") {
                None => "400".to_owned(),
                Some(Value::Array(range)) => range
                    .iter()
                    .map(|w| FontWeight::from_json(w).map(|w| w.to_string()))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(bad("weight"))?
                    .join(" "),
                Some(w) => FontWeight::from_json(w).map_err(bad("weight"))?.to_string(),
            };
            let style = match face.get("style").and_then(Value::as_str) {
                None | Some("normal") => "normal",
                Some("italic") => "italic",
                Some(_) => return Err(unusable("a checked face has a style out of the list")),
            };
            faces.add(family, name(asset)?, &weight, style)?;
        }
        list.push(format!("\"{family}\""));
    }
    for local in map
        .get("local")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let local = FontFamily::parse(text_of(local, "family")?).map_err(bad("family"))?;
        list.push(local.to_css());
    }
    let fallback = text_of(map.get("fallback").unwrap_or(&Value::Null), "fallback")?;
    for family in fallbacks
        .get(fallback)
        .ok_or_else(|| unusable("a font names a fallback the contract lacks"))?
    {
        list.push(fallback_family(family)?);
    }
    Ok(list.join(", "))
}

/// The role a font role is set in when nothing sets it (`follows`).
fn follows<'c>(c: &'c ThemeContract, role: &str) -> Option<&'c str> {
    c.raw
        .pointer(&format!("/tokens/font/{role}/follows"))
        .and_then(Value::as_str)
}

/// A token group's `canvas` key: `host` where the canvas keeps the built-in values.
fn canvas_of<'c>(c: &'c ThemeContract, group: &str) -> Option<&'c str> {
    c.raw
        .get("token_groups")?
        .get(group)?
        .get("canvas")?
        .as_str()
}

/// The value of one token, written back.
/** A shadow token with no layer: drawn as nothing, and still a layer of the list it is read in. */
const NO_SHADOW_LAYER: &str = "0 0 #0000";

fn token_css(
    cx: &Cx<'_>,
    spec: &TokenSpec,
    v: &Value,
    family: &str,
    faces: &mut Faces<'_>,
) -> C<String> {
    let field = &spec.field;
    match &field.ty {
        ValueType::Color => color_css(cx, v),
        ValueType::Font => font_css(cx.c, v, family, &cx.c.value_types.font_fallbacks, faces),
        ValueType::FontWeight => Ok(FontWeight::from_json(v).map_err(bad("weight"))?.to_string()),
        ValueType::FontAxes => Ok(FontAxes::from_json(v).map_err(bad("axes"))?.to_css()),
        ValueType::Number => number_css(cx, field, v),
        ValueType::Length => length_css(cx, field, v),
        ValueType::Corners => corners_css(field, v),
        // A shadow token is read inside a shadow list (`shadow-card` is `var(--tw-ring-shadow),
        // var(--tw-shadow)`), where `none` is not a layer and drops the whole list, focus ring
        // included: a token with no layer is one transparent layer instead.
        ValueType::Shadow => ShadowList::from_json(v)
            .and_then(|s| s.to_css(&cx.var_of()))
            .map(|css| {
                if css == "none" {
                    NO_SHADOW_LAYER.to_owned()
                } else {
                    css
                }
            })
            .map_err(bad("shadow")),
        ValueType::Time => Ok(Time::from_json(v, bounds(field))
            .map_err(bad("time"))?
            .to_string()),
        ValueType::Easing => Ok(Easing::parse(text_of(v, "easing")?)
            .map_err(bad("easing"))?
            .to_string()),
        ValueType::Gradient if field.none && v.as_str() == Some("none") => Ok("none".to_owned()),
        ValueType::Gradient => Gradient::from_json(v)
            .and_then(|g| g.to_css(&cx.var_of()))
            .map_err(bad("gradient")),
        ValueType::Choice => {
            let picked = field
                .values
                .iter()
                .find(|x| *x == v)
                .and_then(Value::as_str)
                .ok_or_else(|| unusable("a checked choice is not one of its values"))?;
            Ok(name(picked)?.to_owned())
        }
        ValueType::Integer
        | ValueType::Boolean
        | ValueType::List
        | ValueType::Object
        | ValueType::OneOf
        | ValueType::TokenColor
        | ValueType::Animation
        | ValueType::FontFamily
        | ValueType::Path
        | ValueType::ViewBox
        | ValueType::Asset
        | ValueType::Vector
        | ValueType::VectorColor
        | ValueType::Effect(_) => Err(unusable("a token of a type the compiler does not write")),
    }
}

/// The theme's own token, written back.
fn custom_css(cx: &Cx<'_>, group: &str, v: &Value) -> C<String> {
    match group {
        "color" => color_css(cx, v),
        "number" => Ok(number_from_json(v, ANY).map_err(bad("number"))?.to_string()),
        "length" => Length::from_json(v, LengthUnit::Px, ANY)
            .map(|l| l.to_string())
            .map_err(bad("length")),
        _ => Err(unusable("a custom token of a group the contract lacks")),
    }
}

/// The family a role's faces are written under in a mode: the role's own, or one per mode
/// when the role's font differs between the modes of the pack.
fn role_family(scope: &Scope, modes: &[ModeValues], role: &str, index: usize) -> String {
    let value = |i: usize| modes.get(i).and_then(|m| m.get("font", role));
    match modes.get(index) {
        Some(m) if index > 0 && value(index) != value(0) => {
            format!("{}-{}", scope.family(role), m.mode)
        }
        Some(_) | None => scope.family(role),
    }
}

/// The declarations of every token of a mode, in contract order, and what derives from them:
/// the roles that follow another, the theme's own tokens, the canvas colors of xyflow, the
/// scale of Compact and the color scheme.
fn mode_declarations(
    cx: &Cx<'_>,
    mv: &ModeValues,
    index: usize,
    groups: Option<&BTreeSet<&str>>,
    faces: &mut Faces<'_>,
) -> C<Rule> {
    let c = cx.c;
    let mut rule = Rule::default();
    for (group, keys) in &c.tokens {
        if groups.is_some_and(|g| !g.contains(group.as_str())) {
            continue;
        }
        for (key, spec) in keys {
            // A font role the contract opens to a theme inside a guarded surface stays the
            // theme's there.
            if groups.is_some() && group == "font" && c.guarded.fonts.contains(key) {
                continue;
            }
            let var = css_var(&spec.css)?.to_string();
            if let Some(v) = mv.get(group, key) {
                let family = role_family(&cx.scope, &cx.modes, key, index);
                rule.set(&var, token_css(cx, spec, v, &family, faces)?);
            } else if group == "font"
                && let Some(role) = follows(c, key)
                && let Some(followed) = c.token("font", role)
            {
                rule.set(&var, format!("var({})", css_var(&followed.css)?));
            }
        }
    }
    if groups.is_none() {
        for (n, (group, v)) in &mv.custom {
            let var = css_var(&format!("{}{}", c.custom_tokens.css_prefix, name(n)?))?;
            rule.set(&var.to_string(), custom_css(cx, group, v)?);
        }
        for (var, token) in &c.graph.xyflow_colors {
            let target = c
                .token("color", token)
                .ok_or_else(|| unusable("an xyflow color names no color token"))?;
            rule.set(
                &css_var(var)?.to_string(),
                format!("var({})", css_var(&target.css)?),
            );
        }
    }
    if groups.is_none_or(|g| g.contains("density"))
        && let Some(scale) = compact_scale(c, mv)
    {
        rule.set("--control-scale-compact", scale);
    }
    if groups.is_none() {
        rule.set("color-scheme", mv.mode);
    }
    Ok(rule)
}

/// `density.compact / density.comfortable`, where the contract scales the control heights by
/// density (`token_groups.control.density: scaled`).
fn compact_scale(c: &ThemeContract, mv: &ModeValues) -> Option<String> {
    let scaled = c
        .raw
        .pointer("/token_groups/control/density")
        .and_then(Value::as_str)
        == Some("scaled");
    let (compact, comfortable) = (rem(mv, "compact")?, rem(mv, "comfortable")?);
    if !scaled || comfortable <= 0.0 {
        return None;
    }
    Decimal::from_f64(compact / comfortable)
        .ok()
        .map(|d| d.to_string())
}

fn rem(mv: &ModeValues, key: &str) -> Option<f64> {
    Length::from_json(mv.get("density", key)?, LengthUnit::Rem, ANY)
        .ok()
        .map(|l| l.value.to_f64())
}

/// The rules of the tokens: the faces, the pictures as variables, one rule per mode, the
/// canvas reset and, for the built-in theme, the reset of guarded subtrees.
pub(super) fn token_rules(
    cx: &Cx<'_>,
    generated: &[(ThemeCompiledAsset, Vec<u8>)],
) -> C<TokenRules> {
    let c = cx.c;
    let scope = &cx.scope;
    let mut faces = Faces {
        assets: &cx.assets,
        rules: Vec::new(),
        preload: Vec::new(),
    };
    let mut rules = Vec::new();

    // Every packaged font as `asset-<id>`, every picture as `--asset-<id>`.
    let mut pictures = Rule::new(scope.tokens(None));
    for (id, asset) in &cx.assets {
        match asset_kind(cx.pack, id) {
            Some(flow_contracts::ThemeAssetKind::Font) => {
                let rule = format!(
                    "@font-face {{\n  font-family: \"{}\";\n  src: {} format(\"woff2\");\n  font-display: swap;\n}}\n",
                    scope.asset_family(name(id)?),
                    url(asset)
                );
                faces.rules.push(rule);
            }
            Some(flow_contracts::ThemeAssetKind::Image) => {
                pictures.set(&format!("--asset-{}", name(id)?), url(asset));
            }
            Some(flow_contracts::ThemeAssetKind::Sound) | None => {}
        }
    }
    for (asset, _) in generated {
        pictures.set(&format!("--asset-{}", name(&asset.id)?), url(asset));
    }
    rules.push(pictures);

    for (index, mv) in cx.modes.iter().enumerate() {
        let mode = scope.two_modes.then_some(mv.mode);
        let mut rule = mode_declarations(cx, mv, index, None, &mut faces)?;
        rule.selector = scope.tokens(mode);
        rules.push(rule);
    }

    // Inside the flow canvas, the groups marked `canvas: host` keep the built-in values.
    if c.parts.contains_key(CANVAS_PART) {
        for (mode_index, base) in cx.base_modes.iter().enumerate() {
            let mode = scope.two_modes.then_some(base.mode);
            let holder = if mode == Some("dark") {
                scope.root(mode)
            } else {
                scope.root(None)
            };
            let mut rule = Rule::new(format!("{holder} [data-part=\"{CANVAS_PART}\"]"));
            for (group, keys) in &c.tokens {
                if canvas_of(c, group) != Some("host") {
                    continue;
                }
                for (key, spec) in keys {
                    // A step a part picks (display, heading, note) has no reference: the
                    // part keeps it inside the canvas too.
                    if group == "text" && spec.reference.is_none() {
                        continue;
                    }
                    if let Some(v) = base.get(group, key) {
                        let family = role_family(scope, &cx.base_modes, key, mode_index);
                        let value = token_css(cx, spec, v, &family, &mut faces)?;
                        rule.set(&css_var(&spec.css)?.to_string(), value);
                    }
                }
            }
            rule.set("--control-scale", "1");
            rules.push(rule);
        }
    }

    // The built-in theme gives a guarded subtree back every token a theme may not reach there.
    if scope.kind == CompileScope::Builtin {
        let open: BTreeSet<&str> = c.guarded.token_groups.iter().map(String::as_str).collect();
        let closed: BTreeSet<&str> = c
            .tokens
            .keys()
            .map(String::as_str)
            .filter(|g| !open.contains(g))
            .collect();
        for (index, mv) in cx.modes.iter().enumerate() {
            let dark = scope.two_modes && mv.mode == "dark";
            let mut rule = mode_declarations(cx, mv, index, Some(&closed), &mut faces)?;
            rule.selector = if dark {
                ":root.dark [data-protected=\"guarded\"]".to_owned()
            } else {
                "[data-protected=\"guarded\"]".to_owned()
            };
            rules.push(rule);
        }
    }

    // The terminal's own font, under its own family.
    let terminal_font = match cx.theme.get("terminal").and_then(|t| t.get("font")) {
        Some(v) => {
            let fallbacks: BTreeMap<String, Vec<String>> = c
                .value_types
                .font_fallbacks
                .iter()
                .filter(|(k, _)| c.terminal.font_fallbacks.contains(k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            Some(font_css(
                c,
                v,
                &scope.family("terminal"),
                &fallbacks,
                &mut faces,
            )?)
        }
        None => None,
    };

    Ok(TokenRules {
        faces: faces.rules,
        rules,
        preload: faces.preload,
        terminal_font,
    })
}

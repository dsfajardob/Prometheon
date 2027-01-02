//! Part styles: one rule per style block, built from contract names, in the order the
//! contract lays blocks over one another; the decoration's `layer` kind; and the calls of the
//! effect modules.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::theme_contract::{FieldSpec, PartSpec};
use crate::theme_values::{Decimal, Easing, FontWeight, Gradient, ShadowList, Time};

use super::tokens::{bounds, color_css, corners_css, css_var, length_css, number_css, text_of};
use super::{
    C, CompileScope, Cx, EffectCall, EffectOutput, GeneratedPicture, Keyframe, MediaRule,
    PartRules, Rule, name, unusable,
};

/// The effects `theme_frames` writes; every other effect is `theme_effects`'.
const FRAME_EFFECTS: [&str; 3] = ["frame", "mark", "tape"];
/// The sides a border may set on its own, in the order they are written.
const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

/// Whether a pattern value uses a drawing from `vectors.json` (handled by `theme_frames`).
fn is_vector_pattern(v: &Value) -> bool {
    v.get("kind").and_then(Value::as_str) == Some("vector")
}

/// One style block of a part: its place and its properties.
struct Block<'v> {
    state: Option<&'v str>,
    facet: Option<(&'v str, &'v str)>,
    map: &'v Map<String, Value>,
    path: String,
    /// Where it is written: later blocks lie over earlier ones (`part_style.order`, then the
    /// order of the part's states), and every part rule has the same weight.
    rank: (usize, usize, usize),
}

fn object<'v>(v: &'v Value, what: &str) -> C<&'v Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| unusable(format!("a checked {what} is not an object")))
}

fn blocks<'v>(
    cx: &Cx<'_>,
    part: &str,
    spec: &'v PartSpec,
    entry: &'v Map<String, Value>,
) -> C<Vec<Block<'v>>> {
    let c = cx.c;
    let state_rank = |s: Option<&str>| {
        s.map_or(0, |s| {
            1 + spec
                .states
                .iter()
                .position(|x| x == s)
                .unwrap_or(spec.states.len())
        })
    };
    let facet_rank = |d: Option<&str>| {
        d.map_or(0, |d| {
            c.part_style.order.iter().position(|x| x == d).unwrap_or(0)
        })
    };
    let mut out = Vec::new();
    let mut push =
        |state: Option<&'v str>, facet: Option<(&'v str, &'v str)>, v: &'v Value, path| {
            let rank = (state_rank(state), facet_rank(facet.map(|f| f.0)), out.len());
            out.push(Block {
                state,
                facet,
                map: object(v, "style block")?,
                path,
                rank,
            });
            Ok::<(), super::CompileError>(())
        };
    for (key, v) in entry {
        let path = format!("/parts/{part}/{key}");
        if key == "base" {
            push(None, None, v, path)?;
        } else if spec.states.contains(key) {
            push(Some(key.as_str()), None, v, path)?;
        } else if let Some(values) = spec.dimension(key)
            && c.part_style.dimensions.contains(key)
        {
            for (value, sub) in object(v, "dimension")? {
                if !values.contains(value) {
                    continue;
                }
                for (state, block) in object(sub, "dimension block")? {
                    let at = format!("{path}/{value}/{state}");
                    let facet = Some((key.as_str(), value.as_str()));
                    if state == "base" {
                        push(None, facet, block, at)?;
                    } else if spec.states.contains(state) {
                        push(Some(state.as_str()), facet, block, at)?;
                    }
                }
            }
        }
    }
    out.sort_by_key(|b| b.rank);
    Ok(out)
}

/// A state as a selector: its own word in `data-state`, and the forms the browser knows it
/// by (a pseudo-class, an ARIA attribute that is not false).
fn state_selector(cx: &Cx<'_>, state: &str) -> C<String> {
    let mut forms = vec![format!("[data-state~=\"{}\"]", name(state)?)];
    if let Some(spec) = cx.c.states.get(state) {
        for pseudo in &spec.pseudo {
            forms.push(format!(":{}", name(pseudo)?));
        }
        for aria in &spec.aria {
            let aria = name(aria)?;
            forms.push(format!("[aria-{aria}]:not([aria-{aria}=\"false\"])"));
        }
    }
    Ok(format!(":where({})", forms.join(", ")))
}

/// What one block writes.
struct Writer<'s> {
    part: &'s str,
    spec: &'s PartSpec,
    state: Option<&'s str>,
    facet: Option<(&'s str, &'s str)>,
    /// The selector after the scope: the part, its place and the guard.
    tail: String,
    selector: String,
    pseudo: String,
    rule: Rule,
    per_mode: BTreeMap<&'static str, Rule>,
    extra: Vec<Rule>,
    media_rules: Vec<MediaRule>,
    keyframes: Vec<Keyframe>,
    skipped: Vec<String>,
    pictures: Vec<GeneratedPicture>,
    isolate: bool,
    carries_mark: bool,
    /// A layer drawn on `::before` already (a decoration's, or a picture at an opacity).
    before_taken: bool,
    /// An earlier block of the part draws a background image (a gradient, a picture, a
    /// pattern), which a solid background here must clear or it shows through.
    image_below: bool,
}

impl Writer<'_> {
    fn skip(&mut self, path: &str, why: &str) {
        self.skipped.push(format!("theme.json#{path}: {why}"));
    }

    fn take(&mut self, output: EffectOutput) {
        self.extra.extend(output.rules);
        self.media_rules.extend(output.media_rules);
        self.keyframes.extend(output.keyframes);
        self.pictures.extend(output.pictures);
        self.skipped.extend(output.skipped);
        self.isolate |= output.isolate;
    }
}

/// The rules of every part the theme styles.
pub(super) fn part_rules(cx: &mut Cx<'_>) -> C<PartRules> {
    let mut out = PartRules::default();
    let Some(parts) = cx.theme.get("parts").and_then(Value::as_object) else {
        return Ok(out);
    };
    let mut skipped = Vec::new();
    let mut pictures = Vec::new();
    for (part, entry) in parts {
        let Some(spec) = cx.c.parts.get(part) else {
            skipped.push(format!(
                "theme.json#/parts/{part}: not a part of the contract"
            ));
            continue;
        };
        let entry = object(entry, "part style")?;
        let blocks = blocks(cx, part, spec, entry)?;
        let carries_mark = blocks.iter().any(|b| b.map.contains_key("mark"));
        let mut image_below = false;
        for block in &blocks {
            let mut w = block_rules(cx, part, spec, block, carries_mark, image_below)?;
            image_below |= block.map.get("background").is_some_and(Value::is_object);
            skipped.append(&mut w.skipped);
            pictures.append(&mut w.pictures);
            if w.isolate {
                out.isolate.insert(part.clone());
            }
            out.rules.push(w.rule);
            out.rules.extend(w.per_mode.into_values());
            out.rules.extend(w.extra);
            out.media_rules.extend(w.media_rules);
            for kf in w.keyframes {
                out.keyframes.entry(kf.name).or_insert(kf.body);
            }
        }
    }
    cx.skipped.extend(skipped);
    cx.pictures.extend(pictures);
    Ok(out)
}

fn block_rules<'s>(
    cx: &Cx<'_>,
    part: &'s str,
    spec: &'s PartSpec,
    block: &'s Block<'s>,
    carries_mark: bool,
    image_below: bool,
) -> C<Writer<'s>> {
    let facet = match block.facet {
        Some((dimension, value)) => {
            format!(":where([data-{}=\"{}\"])", name(dimension)?, name(value)?)
        }
        None => String::new(),
    };
    let state = match block.state {
        Some(s) => state_selector(cx, s)?,
        None => String::new(),
    };
    let tail = format!(
        "[data-part=\"{}\"]{facet}{state}{}",
        name(part)?,
        cx.scope.guard(cx.c.guarded.part_styles)
    );
    let selector = format!("{} {tail}", cx.scope.root(None));
    let pseudo = if cx.scope.kind == CompileScope::Builtin {
        selector.clone()
    } else {
        format!("{selector}:not(:where(:has([data-protected])))")
    };
    let mut w = Writer {
        part,
        spec,
        state: block.state,
        facet: block.facet,
        rule: Rule::new(selector.clone()),
        tail,
        selector,
        pseudo,
        per_mode: BTreeMap::new(),
        extra: Vec::new(),
        media_rules: Vec::new(),
        keyframes: Vec::new(),
        skipped: Vec::new(),
        pictures: Vec::new(),
        isolate: false,
        carries_mark,
        before_taken: block
            .map
            .get("decoration")
            .is_some_and(|d| d.get("before").is_some()),
        image_below,
    };
    for (key, v) in block.map {
        let path = format!("{}/{key}", block.path);
        if let Some(property) = cx.c.part_style.properties.get(key) {
            write_property(cx, &mut w, key, property, v, &path)?;
        } else if cx.c.effects.contains_key(key) {
            write_effect(cx, &mut w, key, v, &path)?;
        } else {
            w.skip(&path, "not a property or an effect of the contract");
        }
    }
    Ok(w)
}

fn write_property(
    cx: &Cx<'_>,
    w: &mut Writer<'_>,
    key: &str,
    property: &FieldSpec,
    v: &Value,
    path: &str,
) -> C<()> {
    let c = cx.c;
    if let Some(flag) = &property.flag
        && !w.spec.flags.contains(flag)
    {
        w.skip(path, "the part lacks the flag for this property");
        return Ok(());
    }
    match key {
        "background" => background(cx, w, v, path)?,
        "color" => w.rule.set("color", color_css(cx, v)?),
        "icon_color" => {
            let mut rule = Rule::new(format!(
                "{} svg{}",
                w.selector,
                cx.scope.guard(c.guarded.part_styles)
            ));
            rule.set("color", color_css(cx, v)?);
            w.extra.push(rule);
        }
        "border" => border(cx, w, property, v, "border")?,
        "radius" => {
            let value = match token_key(property, v) {
                Some(k) => token_var(cx, "radius", k)?,
                None => corners_css(form(property, "length")?, v)?,
            };
            w.rule.set("border-radius", value);
        }
        "shadow" => {
            let value = match token_key(property, v) {
                Some(k) => token_var(cx, "elevation", k)?,
                None => ShadowList::from_json(v)
                    .and_then(|s| s.to_css(&cx.var_of()))
                    .map_err(|_| unusable("a checked shadow does not read"))?,
            };
            w.rule.set("box-shadow", value);
        }
        "text" => text(cx, w, property, v, path)?,
        "opacity" => w.rule.set("opacity", number_css(cx, property, v)?),
        "transition" => {
            let map = object(v, "transition")?;
            if let Some(d) = map.get("duration") {
                let spec = field(property, "duration")?;
                let value = match token_key(spec, d) {
                    Some(k) => token_var(cx, "motion", k)?,
                    None => Time::from_json(d, bounds(form(spec, "time")?))
                        .map_err(|_| unusable("a checked duration does not read"))?
                        .to_string(),
                };
                w.rule.set("transition-duration", value);
            }
            if let Some(e) = map.get("easing") {
                let spec = field(property, "easing")?;
                let value = match token_key(spec, e) {
                    Some(k) => token_var(cx, "motion", k)?,
                    None => Easing::parse(text_of(e, "easing")?)
                        .map_err(|_| unusable("a checked easing does not read"))?
                        .to_string(),
                };
                w.rule.set("transition-timing-function", value);
            }
        }
        _ => w.skip(path, "a property the compiler does not write"),
    }
    Ok(())
}

fn field<'p>(spec: &'p FieldSpec, key: &str) -> C<&'p FieldSpec> {
    spec.fields
        .get(key)
        .ok_or_else(|| unusable(format!("the contract lacks the field {key}")))
}

fn form<'p>(spec: &'p FieldSpec, key: &str) -> C<&'p FieldSpec> {
    spec.forms
        .get(key)
        .ok_or_else(|| unusable(format!("the contract lacks the form {key}")))
}

/// The key of a token, where the value picks one by its key (the `token` form of a one-of).
fn token_key<'v>(spec: &FieldSpec, v: &'v Value) -> Option<&'v str> {
    spec.forms
        .get("token")
        .filter(|f| f.allows(v))
        .and_then(|_| v.as_str())
}

fn token_var(cx: &Cx<'_>, group: &str, key: &str) -> C<String> {
    let token =
        cx.c.token(group, key)
            .ok_or_else(|| unusable("a style picks a token the contract lacks"))?;
    Ok(format!("var({})", css_var(&token.css)?))
}

/// How a picture fills its box.
fn fit_css(fit: Option<&Value>) -> C<(&'static str, &'static str)> {
    Ok(match fit.and_then(Value::as_str).unwrap_or("cover") {
        "cover" => ("cover", "no-repeat"),
        "contain" => ("contain", "no-repeat"),
        "tile" => ("auto", "repeat"),
        "stretch" => ("100% 100%", "no-repeat"),
        _ => return Err(unusable("a checked fit is out of its list")),
    })
}

fn position_css(position: Option<&Value>) -> C<String> {
    let position = position.and_then(Value::as_str).unwrap_or("center");
    Ok(name(position)?.replace('-', " "))
}

fn picture_declarations(cx: &Cx<'_>, rule: &mut Rule, map: &Map<String, Value>) -> C<()> {
    let image = text_of(map.get("image").unwrap_or(&Value::Null), "picture")?;
    let (size, repeat) = fit_css(map.get("fit"))?;
    rule.set("background-image", cx.picture_var(image)?);
    rule.set("background-size", size);
    rule.set("background-repeat", repeat);
    rule.set("background-position", position_css(map.get("position"))?);
    Ok(())
}

/// A layer under the part's content, on a pseudo-element that ignores the pointer, never over
/// a protected subtree.
fn under_layer(w: &Writer<'_>, layer: &str) -> Rule {
    let mut rule = Rule::new(format!("{}::{layer}", w.pseudo));
    rule.set("content", "\"\"");
    rule.set("position", "absolute");
    rule.set("pointer-events", "none");
    rule.set("z-index", "-1");
    rule
}

fn background(cx: &Cx<'_>, w: &mut Writer<'_>, v: &Value, path: &str) -> C<()> {
    match v {
        Value::String(_) => {
            w.rule.set("background-color", color_css(cx, v)?);
            // A solid fill means the box is that color: a gradient or picture an earlier block
            // (the base, a variant) set stays on under `background-color` unless cleared.
            if w.image_below {
                w.rule.set("background-image", "none");
            }
        }
        Value::Object(map) if map.contains_key("image") => {
            let opacity = map.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
            if opacity >= 1.0 {
                picture_declarations(cx, &mut w.rule, map)?;
            } else if w.spec.flags.contains("decorable") && !w.before_taken {
                // A picture under the part's own fill at an opacity: drawn on its ::before.
                let mut rule = under_layer(w, "before");
                rule.set("inset", "0");
                rule.set("border-radius", "inherit");
                picture_declarations(cx, &mut rule, map)?;
                rule.set(
                    "opacity",
                    Decimal::from_f64(opacity)
                        .map_err(|_| unusable("a checked opacity does not read"))?
                        .to_string(),
                );
                w.extra.push(rule);
                w.isolate = true;
                w.before_taken = true;
            } else {
                w.skip(
                    path,
                    "a picture at an opacity needs ::before, which this part does not leave free",
                );
            }
        }
        Value::Object(map)
            if matches!(
                map.get("kind").and_then(Value::as_str),
                Some("linear" | "radial" | "conic")
            ) =>
        {
            let gradient = Gradient::from_json(v)
                .and_then(|g| g.to_css(&cx.var_of()))
                .map_err(|_| unusable("a checked gradient does not read"))?;
            w.rule.set("background-image", gradient);
        }
        Value::Object(_) => {
            let selector = w.selector.clone();
            let output = call(cx, w, "pattern", v, &selector, None, is_vector_pattern(v));
            w.take(output);
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
            return Err(unusable("a checked background is in no form"));
        }
    }
    Ok(())
}

fn border(cx: &Cx<'_>, w: &mut Writer<'_>, spec: &FieldSpec, v: &Value, prefix: &str) -> C<()> {
    let map = object(v, "border")?;
    for key in ["width", "style", "color"] {
        let Some(x) = map.get(key) else { continue };
        let value = match key {
            "width" => length_css(cx, field(spec, key)?, x)?,
            "color" => color_css(cx, x)?,
            _ => name(text_of(x, "border style")?)?.to_owned(),
        };
        w.rule.set(&format!("{prefix}-{key}"), value);
    }
    if prefix == "border" {
        for side in SIDES {
            if let Some(x) = map.get(side) {
                border(cx, w, field(spec, side)?, x, &format!("border-{side}"))?;
            }
        }
    }
    Ok(())
}

/// The declarations that set text in a font role: the family, its axes and, unless the block
/// sets its own, its tracking.
fn role_declarations(cx: &Cx<'_>, role: &str, own_tracking: bool) -> C<Vec<(String, String)>> {
    let mut out = vec![("font-family".to_owned(), token_var(cx, "font", role)?)];
    if cx.c.token("font-variation", role).is_some() {
        out.push((
            "font-variation-settings".to_owned(),
            token_var(cx, "font-variation", role)?,
        ));
    }
    if !own_tracking && cx.c.token("font-tracking", role).is_some() {
        out.push((
            "letter-spacing".to_owned(),
            token_var(cx, "font-tracking", role)?,
        ));
    }
    Ok(out)
}

fn text(cx: &Cx<'_>, w: &mut Writer<'_>, spec: &FieldSpec, v: &Value, path: &str) -> C<()> {
    let c = cx.c;
    let map = object(v, "text")?;
    let size = map.get("size").and_then(Value::as_str);
    // A display step is held to the part's display_max; a step the part is not flagged for
    // is never written.
    let mut size_cap = None;
    if let Some(size) = size {
        let flag = field(spec, "size")?.value_flags.get(size);
        if flag.is_some_and(|f| !w.spec.flags.contains(f)) {
            w.skip(path, "the part lacks the flag for this size");
        } else {
            let var = token_var(cx, "text", size)?;
            size_cap = flag.filter(|f| *f == "display").and(w.spec.display_max);
            let value = match size_cap {
                Some(max) => format!(
                    "min({var}, {}px)",
                    Decimal::from_f64(max).map_err(|_| unusable("a display_max"))?
                ),
                None => var,
            };
            w.rule.set("font-size", value);
        }
    }
    let own_tracking = map.contains_key("tracking");
    if let Some(role) = map.get("font").and_then(Value::as_str) {
        // Under its font-min, a role's text is set in sans: decided per mode, from the sizes
        // the tokens of each mode give.
        let picks: Vec<(&'static str, &str)> = cx
            .modes
            .iter()
            .map(|mv| {
                let small = match (size, c.token("font-min", role)) {
                    (Some(size), Some(_)) => {
                        let px = mv
                            .px("text", size)
                            .map(|s| size_cap.map_or(s, |m| s.min(m)));
                        matches!((px, mv.px("font-min", role)), (Some(s), Some(m)) if s < m)
                    }
                    _ => false,
                };
                (mv.mode, if small { "sans" } else { role })
            })
            .collect();
        let first = picks.first().map_or(role, |p| p.1);
        if picks.iter().all(|p| p.1 == first) {
            for (property, value) in role_declarations(cx, first, own_tracking)? {
                w.rule.set(&property, value);
            }
        } else {
            for (mode, pick) in picks {
                let rule = w.per_mode.entry(mode).or_insert_with(|| {
                    Rule::new(format!("{} {}", cx.scope.root(Some(mode)), w.tail))
                });
                for (property, value) in role_declarations(cx, pick, own_tracking)? {
                    rule.set(&property, value);
                }
            }
        }
    }
    if let Some(x) = map.get("weight") {
        let weight = FontWeight::from_json(x).map_err(|_| unusable("a checked weight"))?;
        w.rule.set("font-weight", weight.to_string());
    }
    for (key, property) in [
        ("style", "font-style"),
        ("transform", "text-transform"),
        ("decoration", "text-decoration-line"),
    ] {
        if let Some(x) = map.get(key) {
            w.rule.set(property, name(text_of(x, key)?)?.to_owned());
        }
    }
    if let Some(x) = map.get("tracking") {
        w.rule.set(
            "letter-spacing",
            number_css(cx, field(spec, "tracking")?, x)?,
        );
    }
    if let Some(x) = map.get("shadow") {
        let layers = ShadowList::from_json(x).map_err(|_| unusable("a checked text shadow"))?;
        let mut written = Vec::new();
        for layer in &layers.0 {
            let color = layer
                .color
                .to_css(&cx.var_of())
                .map_err(|_| unusable("a checked text shadow color"))?;
            written.push(format!(
                "{}px {}px {}px {color}",
                layer.x, layer.y, layer.blur
            ));
        }
        let value = if written.is_empty() {
            "none".to_owned()
        } else {
            written.join(", ")
        };
        w.rule.set("text-shadow", value);
    }
    Ok(())
}

/// Hands one effect to its module.
fn call(
    cx: &Cx<'_>,
    w: &Writer<'_>,
    effect: &str,
    value: &Value,
    selector: &str,
    layer: Option<&str>,
    frames: bool,
) -> EffectOutput {
    let var_of = cx.var_of();
    let call = EffectCall {
        contract: cx.c,
        pack_id: &cx.scope.id,
        scope: cx.scope.kind,
        part: w.part,
        spec: w.spec,
        effect,
        value,
        state: w.state,
        facet: w.facet,
        selector,
        pseudo: &w.pseudo,
        layer,
        carries_mark: w.carries_mark,
        var_of: &var_of,
        modes: &cx.modes,
        vectors: cx.pack.vectors.as_ref(),
    };
    if frames {
        crate::theme_frames::frame_css(&call)
    } else {
        crate::theme_effects::effect_css(&call)
    }
}

fn write_effect(cx: &Cx<'_>, w: &mut Writer<'_>, key: &str, v: &Value, path: &str) -> C<()> {
    if key == "decoration" {
        return decoration(cx, w, v, path);
    }
    let selector = w.selector.clone();
    let frames = FRAME_EFFECTS.contains(&key) || (key == "pattern" && is_vector_pattern(v));
    let output = call(cx, w, key, v, &selector, None, frames);
    w.take(output);
    Ok(())
}

/// The kind of a decoration layer: the kind whose own `kind` field holds the layer's, or
/// `layer` when it names none.
fn decoration_kind<'c>(cx: &'c Cx<'_>, layer: &Value) -> C<&'c str> {
    let Some(kind) = layer.get("kind") else {
        return Ok("layer");
    };
    let kinds =
        cx.c.raw
            .pointer("/effects/decoration/kinds")
            .and_then(Value::as_object)
            .ok_or_else(|| unusable("the contract lacks the kinds of a decoration"))?;
    kinds
        .iter()
        .find(|(_, spec)| {
            spec.pointer("/fields/kind/values")
                .and_then(Value::as_array)
                .is_some_and(|values| values.contains(kind))
        })
        .map(|(k, _)| k.as_str())
        .ok_or_else(|| unusable("a checked decoration is of no kind"))
}

fn decoration(cx: &Cx<'_>, w: &mut Writer<'_>, v: &Value, path: &str) -> C<()> {
    if v == &Value::Bool(false) {
        let mut rule = Rule::new(format!("{0}::before, {0}::after", w.pseudo));
        rule.set("content", "none");
        w.extra.push(rule);
        return Ok(());
    }
    let map = object(v, "decoration")?;
    let layer_fields =
        cx.c.effects
            .get("decoration")
            .and_then(|d| d.value.fields.get("before"))
            .and_then(|l| l.forms.get("layer"))
            .map(|l| &l.fields)
            .ok_or_else(|| unusable("the contract lacks the layer of a decoration"))?;
    for layer in ["before", "after"] {
        let Some(lv) = map.get(layer) else { continue };
        let at = format!("{path}/{layer}");
        if layer == "after" && w.carries_mark {
            w.skip(&at, "the part carries a mark, which takes ::after");
            continue;
        }
        if decoration_kind(cx, lv)? == "layer" {
            let rule = decoration_layer(cx, w, layer_fields, lv, layer)?;
            w.extra.push(rule);
            w.isolate = true;
        } else {
            let pseudo = w.pseudo.clone();
            let output = call(cx, w, "decoration", lv, &pseudo, Some(layer), true);
            w.take(output);
        }
    }
    Ok(())
}

fn decoration_layer(
    cx: &Cx<'_>,
    w: &mut Writer<'_>,
    fields: &BTreeMap<String, FieldSpec>,
    lv: &Value,
    layer: &str,
) -> C<Rule> {
    let map = object(lv, "decoration layer")?;
    let spec = |key: &str| {
        fields
            .get(key)
            .ok_or_else(|| unusable(format!("the contract lacks the field {key}")))
    };
    let mut rule = under_layer(w, layer);
    rule.set(
        "inset",
        match map.get("inset") {
            Some(x) => length_css(cx, spec("inset")?, x)?,
            None => "0".to_owned(),
        },
    );
    rule.set(
        "border-radius",
        match map.get("radius") {
            Some(x) => corners_css(spec("radius")?, x)?,
            None => "inherit".to_owned(),
        },
    );
    let mut images = Vec::new();
    if let Some(image) = map.get("image") {
        images.push(cx.picture_var(text_of(image, "picture")?)?);
        let (size, repeat) = fit_css(map.get("fit"))?;
        rule.set("background-size", size);
        rule.set("background-repeat", repeat);
    }
    match map.get("fill") {
        Some(x @ Value::String(_)) => rule.set("background-color", color_css(cx, x)?),
        Some(x @ Value::Object(m))
            if matches!(
                m.get("kind").and_then(Value::as_str),
                Some("linear" | "radial" | "conic")
            ) =>
        {
            images.push(
                Gradient::from_json(x)
                    .and_then(|g| g.to_css(&cx.var_of()))
                    .map_err(|_| unusable("a checked gradient does not read"))?,
            );
        }
        Some(x @ Value::Object(_)) => {
            let selector = rule.selector.clone();
            let output = call(
                cx,
                w,
                "pattern",
                x,
                &selector,
                Some(layer),
                is_vector_pattern(x),
            );
            w.take(output);
        }
        Some(_) => return Err(unusable("a checked fill is in no form")),
        None => {}
    }
    if !images.is_empty() {
        rule.set("background-image", images.join(", "));
    }
    if let Some(x) = map.get("opacity") {
        rule.set("opacity", number_css(cx, spec("opacity")?, x)?);
    }
    if let Some(border) = map.get("border") {
        let b = object(border, "decoration border")?;
        let border_spec = spec("border")?;
        let width = match b.get("width") {
            Some(x) => length_css(cx, field(border_spec, "width")?, x)?,
            None => "1px".to_owned(),
        };
        let style = match b.get("style") {
            Some(x) => name(text_of(x, "border style")?)?.to_owned(),
            None => "solid".to_owned(),
        };
        let color = color_css(cx, b.get("color").unwrap_or(&Value::Null))?;
        rule.set("border", format!("{width} {style} {color}"));
    }
    if let Some(blend) = map.get("blend") {
        rule.set("mix-blend-mode", name(text_of(blend, "blend")?)?.to_owned());
    }
    if let Some(animation) = map.get("animation") {
        let selector = rule.selector.clone();
        let output = call(cx, w, "animation", animation, &selector, Some(layer), false);
        w.take(output);
    }
    Ok(rule)
}

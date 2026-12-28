//! The runtime object: what of a theme a stylesheet cannot carry, each value written back.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::ThemePackRuntime;
use serde_json::{Map, Value};

use crate::theme_contract::{FieldSpec, ValueType};
use crate::theme_values::{Decimal, Length, Oklch, PathData, Time, ViewBox, number_from_json};

use super::tokens::{bounds, color_css, text_of, unit_of};
use super::{C, Cx, GeneratedPicture, name, unusable};

/// Compiles `vectors.json` drawings referenced by runtime art slots and graph backgrounds into
/// safe `<path>`-only SVG assets, deduplicating shared drawings and avoiding asset id collisions.
struct RuntimeVectors<'a> {
    cx: &'a Cx<'a>,
    reserved_ids: BTreeSet<String>,
    compiled_by_drawing: BTreeMap<String, String>,
    pictures: Vec<GeneratedPicture>,
}

impl<'a> RuntimeVectors<'a> {
    fn new(cx: &'a Cx<'a>) -> Self {
        let mut reserved_ids: BTreeSet<String> = cx.assets.keys().cloned().collect();
        reserved_ids.extend(cx.pictures.iter().map(|p| p.id.clone()));
        Self {
            cx,
            reserved_ids,
            compiled_by_drawing: BTreeMap::new(),
            pictures: Vec::new(),
        }
    }

    /// Picks a free, grammar-valid asset base id: prefers `drawing_id` when it neither collides
    /// with existing asset ids nor exceeds the 64-byte id limit with `_light`/`_dark` suffixes,
    /// falling back to a deterministic `svg-<16-hex>` BLAKE3 id matching `theme_frames`.
    fn allocate_base_id(
        &self,
        drawing_id: &str,
        rendered: &[(&'static str, String)],
        single_svg: bool,
    ) -> String {
        let fits_directly = if single_svg {
            !self.reserved_ids.contains(drawing_id)
        } else {
            drawing_id.len() + 6 <= 64
                && !self.reserved_ids.contains(drawing_id)
                && rendered
                    .iter()
                    .all(|(mode, _)| !self.reserved_ids.contains(&format!("{drawing_id}_{mode}")))
        };
        if fits_directly {
            return drawing_id.to_owned();
        }
        let mut salt: u32 = 0;
        loop {
            let mut hasher = blake3::Hasher::new();
            hasher.update(drawing_id.as_bytes());
            for (mode, svg) in rendered {
                hasher.update(&[0]);
                hasher.update(mode.as_bytes());
                hasher.update(&[0]);
                hasher.update(svg.as_bytes());
            }
            if salt > 0 {
                hasher.update(&salt.to_le_bytes());
            }
            let hash = hasher.finalize().to_hex();
            let prefix = hash.as_str().get(..16).unwrap_or("0000000000000000");
            let candidate = format!("svg-{prefix}");
            let free = !self.reserved_ids.contains(&candidate)
                && (single_svg
                    || rendered.iter().all(|(mode, _)| {
                        !self.reserved_ids.contains(&format!("{candidate}_{mode}"))
                    }));
            if free {
                return candidate;
            }
            salt = salt.saturating_add(1);
        }
    }

    fn compile_drawing(&mut self, drawing_id: &str) -> C<String> {
        if let Some(base_id) = self.compiled_by_drawing.get(drawing_id) {
            return Ok(base_id.clone());
        }
        let drawing_id = name(drawing_id)?;
        let vectors = self
            .cx
            .pack
            .vectors
            .as_ref()
            .ok_or_else(|| unusable("a vector reference lacks vectors.json"))?;
        let mut rendered: Vec<(&'static str, String)> = Vec::with_capacity(self.cx.modes.len());
        for mv in &self.cx.modes {
            let current = mv.token_color("foreground").unwrap_or(Oklch {
                l: Decimal::ZERO,
                c: Decimal::ZERO,
                h: Decimal::ZERO,
                alpha: Decimal::ONE,
            });
            let svg = crate::theme_frames::render_vector_svg(vectors, drawing_id, mv, &current)
                .ok_or_else(|| unusable("a checked vector drawing does not render"))?;
            rendered.push((mv.mode, svg));
        }
        let single_svg = rendered.len() <= 1 || rendered.windows(2).all(|w| w[0].1 == w[1].1);
        let base_id = self.allocate_base_id(drawing_id, &rendered, single_svg);
        self.reserved_ids.insert(base_id.clone());
        if single_svg {
            if let Some((_, svg)) = rendered.into_iter().next() {
                self.pictures.push(GeneratedPicture {
                    id: base_id.clone(),
                    svg,
                });
            }
        } else {
            for (mode, svg) in rendered {
                let mode_id = format!("{base_id}_{mode}");
                self.reserved_ids.insert(mode_id.clone());
                self.pictures.push(GeneratedPicture { id: mode_id, svg });
            }
        }
        self.compiled_by_drawing
            .insert(drawing_id.to_owned(), base_id.clone());
        Ok(base_id)
    }
}

fn number_value(d: Decimal) -> C<Value> {
    serde_json::to_value(d).map_err(|_| unusable("a number of the runtime object"))
}

fn object<'v>(v: &'v Value, what: &str) -> C<&'v Map<String, Value>> {
    v.as_object()
        .ok_or_else(|| unusable(format!("a checked {what} is not an object")))
}

/// A value as the host writes it for the app: a number as a number in its unit, a choice as
/// the contract's own value, a color as the CSS the host writes, a name checked.
fn normalize(cx: &Cx<'_>, spec: &FieldSpec, v: &Value) -> C<Value> {
    if spec.per_mode
        && let Value::Object(map) = v
    {
        let mut out = Map::new();
        for mode in ["light", "dark"] {
            if let Some(x) = map.get(mode) {
                out.insert(mode.to_owned(), normalize_once(cx, spec, x)?);
            }
        }
        return Ok(Value::Object(out));
    }
    normalize_once(cx, spec, v)
}

fn normalize_once(cx: &Cx<'_>, spec: &FieldSpec, v: &Value) -> C<Value> {
    let fail = |what: &str| unusable(format!("a checked {what} does not read"));
    Ok(match &spec.ty {
        ValueType::Number | ValueType::Integer => {
            number_value(number_from_json(v, bounds(spec)).map_err(|_| fail("number"))?)?
        }
        ValueType::Length => number_value(
            Length::from_json(v, unit_of(spec), bounds(spec))
                .map_err(|_| fail("length"))?
                .value,
        )?,
        ValueType::Time => number_value(
            Time::from_json(v, bounds(spec))
                .map_err(|_| fail("time"))?
                .0,
        )?,
        ValueType::Boolean => Value::Bool(v.as_bool().ok_or_else(|| fail("boolean"))?),
        ValueType::Choice => spec
            .values
            .iter()
            .find(|x| {
                *x == v
                    || x.as_f64().is_some_and(|n| {
                        number_from_json(v, bounds(spec)).is_ok_and(|m| m.to_f64() == n)
                    })
            })
            .cloned()
            .ok_or_else(|| fail("choice"))?,
        ValueType::List => {
            let items = v.as_array().ok_or_else(|| fail("list"))?;
            let item = spec.items.as_deref();
            Value::Array(
                items
                    .iter()
                    .map(|x| item.map_or_else(|| Err(fail("list")), |s| normalize(cx, s, x)))
                    .collect::<C<_>>()?,
            )
        }
        ValueType::Object => fields(cx, &spec.fields, v)?,
        ValueType::OneOf => {
            let mut forms: Vec<&FieldSpec> = spec.forms.values().collect();
            forms.sort_by_key(|f| f.ty != ValueType::Choice);
            forms
                .into_iter()
                .find_map(|f| normalize(cx, f, v).ok())
                .ok_or_else(|| fail("value of several forms"))?
        }
        ValueType::Color | ValueType::TokenColor => Value::String(color_css(cx, v)?),
        ValueType::Asset | ValueType::Vector => {
            Value::String(name(text_of(v, "name")?)?.to_owned())
        }
        ValueType::Effect(effect) => {
            let effect =
                cx.c.effects
                    .get(effect)
                    .ok_or_else(|| fail("effect form"))?;
            normalize(cx, &effect.value, v)?
        }
        ValueType::Easing
        | ValueType::Shadow
        | ValueType::Gradient
        | ValueType::Corners
        | ValueType::Animation
        | ValueType::Font
        | ValueType::FontFamily
        | ValueType::FontWeight
        | ValueType::FontAxes
        | ValueType::Path
        | ValueType::ViewBox
        | ValueType::VectorColor => {
            return Err(unusable(
                "a runtime value of a type the compiler does not write",
            ));
        }
    })
}

/// The fields of an object that the contract describes, each written back.
fn fields(cx: &Cx<'_>, specs: &BTreeMap<String, FieldSpec>, v: &Value) -> C<Value> {
    let mut out = Map::new();
    for (key, x) in object(v, "object")? {
        if let Some(spec) = specs.get(key) {
            out.insert(key.clone(), normalize(cx, spec, x)?);
        }
    }
    Ok(Value::Object(out))
}

fn section<'t>(cx: &'t Cx<'_>, key: &str) -> Option<&'t Map<String, Value>> {
    cx.theme.get(key).and_then(Value::as_object)
}

fn graph(cx: &Cx<'_>, vectors: &mut RuntimeVectors<'_>) -> C<Map<String, Value>> {
    let c = cx.c;
    let mut out = Map::new();
    let Some(graph) = section(cx, "graph") else {
        return Ok(out);
    };
    for (key, v) in graph {
        let value = match key.as_str() {
            "background" => {
                let mut bg = fields(cx, &c.graph.background, v)?;
                if let Value::Object(map) = &mut bg {
                    if let Some(drawing_id) =
                        map.get("vector").and_then(Value::as_str).map(str::to_owned)
                    {
                        let asset_id = vectors.compile_drawing(&drawing_id)?;
                        map.insert("vector".to_owned(), Value::String(asset_id));
                    }
                    if let Some(Value::Object(overlay)) = map.get_mut("overlay")
                        && let Some(drawing_id) = overlay
                            .get("vector")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    {
                        let asset_id = vectors.compile_drawing(&drawing_id)?;
                        overlay.insert("vector".to_owned(), Value::String(asset_id));
                    }
                }
                bg
            }
            "ports" => fields(cx, &c.graph.port, v)?,
            "edges" => {
                let mut edges = Map::new();
                for (kind, entry) in object(v, "edges")? {
                    if *kind != c.graph.edge_all && !c.graph.edge_kinds.contains(kind) {
                        continue;
                    }
                    edges.insert(name(kind)?.to_owned(), edge(cx, entry)?);
                }
                Value::Object(edges)
            }
            "charts" => {
                let mut charts = Map::new();
                for (field, x) in object(v, "charts")? {
                    let value = match field.as_str() {
                        "series" => normalize(cx, &c.graph.chart_series, x)?,
                        "fills" => Value::Array(
                            x.as_array()
                                .ok_or_else(|| unusable("checked chart fills"))?
                                .iter()
                                .filter_map(Value::as_str)
                                .filter(|f| c.graph.chart_fills.iter().any(|x| x == f))
                                .map(|f| Value::String(f.to_owned()))
                                .collect(),
                        ),
                        _ => continue,
                    };
                    charts.insert(field.clone(), value);
                }
                Value::Object(charts)
            }
            _ => continue,
        };
        out.insert(key.clone(), value);
    }
    Ok(out)
}

fn edge(cx: &Cx<'_>, entry: &Value) -> C<Value> {
    let c = cx.c;
    let mut out = Map::new();
    for (key, v) in object(entry, "edge")? {
        let value = if key == "path" {
            match v {
                Value::String(form) if c.graph.path_forms.contains_key(form) => {
                    Value::String(name(form)?.to_owned())
                }
                Value::Object(map) => {
                    let form = text_of(map.get("kind").unwrap_or(&Value::Null), "path form")?;
                    let specs = c
                        .graph
                        .path_forms
                        .get(form)
                        .ok_or_else(|| unusable("a checked path names no form"))?;
                    let mut written = fields(cx, specs, v)?;
                    if let Value::Object(m) = &mut written {
                        m.insert("kind".to_owned(), Value::String(name(form)?.to_owned()));
                    }
                    written
                }
                Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Array(_) => return Err(unusable("a checked path is in no form")),
            }
        } else if let Some(spec) = c.graph.paint.get(key) {
            normalize(cx, spec, v)?
        } else if c.graph.edge_states.contains(key) {
            fields(cx, &c.graph.paint, v)?
        } else {
            continue;
        };
        out.insert(key.clone(), value);
    }
    Ok(Value::Object(out))
}

/// sRGB from 0 to 1, gamma encoded, of an OKLCH color (Björn Ottosson's matrices), each
/// channel clipped to the gamut.
#[must_use]
pub fn oklch_to_srgb(color: &Oklch) -> [f64; 3] {
    let (l, c, h) = (
        color.l.to_f64(),
        color.c.to_f64(),
        color.h.to_f64().to_radians(),
    );
    let (a, b) = (c * h.cos(), c * h.sin());
    let l_ = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m_ = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s_ = (l - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
    let linear = [
        4.076_741_662_1 * l_ - 3.307_711_591_3 * m_ + 0.230_969_929_2 * s_,
        -1.268_438_004_6 * l_ + 2.609_757_401_1 * m_ - 0.341_319_396_5 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_614_7 * m_ + 1.707_614_701_0 * s_,
    ];
    linear.map(|x| {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.003_130_8 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    })
}

/// A color as xterm reads it: `#rrggbb`, or `#rrggbbaa` when it is translucent.
#[must_use]
pub fn hex_color(color: &Oklch) -> String {
    let byte = |x: f64| (x * 255.0).round().clamp(0.0, 255.0) as u8;
    let [r, g, b] = oklch_to_srgb(color).map(byte);
    let alpha = color.alpha.to_f64();
    if alpha >= 1.0 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{:02x}", byte(alpha))
    }
}

/// The terminal: its fields, its font as a family list, and its colors in each mode.
fn terminal(cx: &Cx<'_>, font: Option<String>) -> C<Map<String, Value>> {
    let c = cx.c;
    let mut out = Map::new();
    if let Some(term) = section(cx, "terminal") {
        for (key, v) in term {
            if key == "font" {
                continue;
            }
            if let Some(spec) = c.terminal.fields.get(key) {
                out.insert(key.clone(), normalize(cx, spec, v)?);
            }
        }
    }
    if let Some(font) = font {
        out.insert("font".to_owned(), Value::String(font));
    }
    let mut ansi: Vec<(u32, &str)> = c
        .tokens
        .get("color")
        .into_iter()
        .flat_map(BTreeMap::keys)
        .filter_map(|k| {
            k.strip_prefix("term-ansi-")
                .and_then(|n| n.parse().ok())
                .map(|n| (n, k.as_str()))
        })
        .collect();
    ansi.sort_unstable();
    let mut colors = Map::new();
    for mv in &cx.modes {
        let hex = |key: &str| {
            mv.token_color(key)
                .map(|c| Value::String(hex_color(&c)))
                .ok_or_else(|| unusable("a terminal color does not resolve"))
        };
        let mut mode = Map::new();
        for (field, token) in &c.terminal.colors {
            if c.token("color", token).is_some() {
                mode.insert(field.clone(), hex(token)?);
            }
        }
        mode.insert(
            "ansi".to_owned(),
            Value::Array(ansi.iter().map(|(_, k)| hex(k)).collect::<C<_>>()?),
        );
        if let Some(scheme) = mv.get("terminal", "scheme").and_then(Value::as_str) {
            mode.insert("scheme".to_owned(), Value::String(name(scheme)?.to_owned()));
        }
        colors.insert(mv.mode.to_owned(), Value::Object(mode));
    }
    out.insert("colors".to_owned(), Value::Object(colors));
    Ok(out)
}

/// The icon sets, by context: each path written back against its grid.
fn icons(cx: &Cx<'_>) -> C<Map<String, Value>> {
    let c = cx.c;
    let mut out = Map::new();
    let Some(sets) = cx
        .pack
        .icons
        .as_ref()
        .and_then(|i| i.get("sets"))
        .and_then(Value::as_object)
    else {
        return Ok(out);
    };
    for (context, set) in sets {
        if !c.icons.contexts.contains(context) {
            continue;
        }
        let set = object(set, "icon set")?;
        let mut written = Map::new();
        for key in ["grid", "style", "stroke_width"] {
            let Some(spec) = c.icons.set.get(key) else {
                continue;
            };
            if let Some(v) = set.get(key).or(spec.default.as_ref()) {
                written.insert(key.to_owned(), normalize(cx, spec, v)?);
            }
        }
        let grid = written.get("grid").and_then(Value::as_f64).unwrap_or(24.0);
        let view = ViewBox::new(0.0, 0.0, grid, grid).map_err(|_| unusable("an icon grid"))?;
        let mut drawn = Map::new();
        for (icon, paths) in set
            .get("icons")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if !c.icons.names.contains(icon) {
                continue;
            }
            let paths = paths
                .as_array()
                .ok_or_else(|| unusable("checked icon paths"))?
                .iter()
                .map(|d| {
                    PathData::parse(text_of(d, "path")?, view)
                        .map(|p| Value::String(p.to_string()))
                        .map_err(|_| unusable("a checked icon path does not read"))
                })
                .collect::<C<_>>()?;
            drawn.insert(name(icon)?.to_owned(), Value::Array(paths));
        }
        written.insert("icons".to_owned(), Value::Object(drawn));
        out.insert(name(context)?.to_owned(), Value::Object(written));
    }
    Ok(out)
}

/// What fills each art slot: a picture with its fields, a drawing, or a sprite whole.
fn art(cx: &Cx<'_>, vectors: &mut RuntimeVectors<'_>) -> C<Map<String, Value>> {
    let c = cx.c;
    let mut out = Map::new();
    let Some(art) = section(cx, "art") else {
        return Ok(out);
    };
    let sprites = section(cx, "sprites");
    for (slot, v) in art {
        let Some(spec) = c.assets.image_slots.get(slot) else {
            continue;
        };
        if spec.guarded && !c.guarded.art.contains(slot) {
            continue;
        }
        let map = object(v, "art")?;
        let value = if map.contains_key("image") {
            let mut specs = c.assets.picture.clone();
            if c.assets.backdrop_surfaces.contains_key(slot) {
                specs.extend(c.assets.backdrop.clone());
            }
            fields(cx, &specs, v)?
        } else if let Some(vector) = map.get("vector") {
            let drawing_id = name(text_of(vector, "drawing")?)?;
            let asset_id = vectors.compile_drawing(drawing_id)?;
            let mut m = Map::new();
            m.insert("vector".to_owned(), Value::String(asset_id));
            Value::Object(m)
        } else if let Some(sprite) = map.get("sprite") {
            let id = name(text_of(sprite, "sprite")?)?;
            let def = sprites
                .and_then(|s| s.get(id))
                .ok_or_else(|| unusable("an art names a sprite the theme lacks"))?;
            let mut m = Map::new();
            m.insert("sprite".to_owned(), fields(cx, &c.assets.sprite, def)?);
            Value::Object(m)
        } else {
            continue;
        };
        out.insert(slot.clone(), value);
    }
    Ok(out)
}

pub(super) fn runtime(
    cx: &Cx<'_>,
    terminal_font: Option<String>,
) -> C<(ThemePackRuntime, Vec<GeneratedPicture>)> {
    let c = cx.c;
    let mut vectors = RuntimeVectors::new(cx);
    let mut slots = BTreeMap::new();
    for (slot, v) in section(cx, "slots").into_iter().flatten() {
        if let Some(spec) = c.slots.get(slot) {
            if spec.guarded && !c.guarded.slots.contains(slot) {
                continue;
            }
            slots.insert(slot.clone(), normalize(cx, &spec.value, v)?);
        }
    }
    let annotations = cx
        .theme
        .get("annotations")
        .and_then(|a| a.get("anchors"))
        .and_then(Value::as_array)
        .map(|anchors| {
            anchors
                .iter()
                .filter_map(Value::as_str)
                .filter(|a| {
                    c.annotations
                        .get(*a)
                        .is_some_and(|spec| !spec.guarded || c.guarded.anchors.contains(*a))
                })
                .map(str::to_owned)
                .collect()
        });
    let mut sounds = BTreeMap::new();
    for (slot, v) in section(cx, "sounds").into_iter().flatten() {
        if c.assets.sound_slots.contains(slot) {
            sounds.insert(
                slot.clone(),
                Value::String(name(text_of(v, "sound")?)?.to_owned()),
            );
        }
    }
    let graph_out = graph(cx, &mut vectors)?.into_iter().collect();
    let art_out = art(cx, &mut vectors)?.into_iter().collect();
    let runtime = ThemePackRuntime {
        slots,
        annotations,
        graph: graph_out,
        terminal: terminal(cx, terminal_font)?.into_iter().collect(),
        icons: icons(cx)?.into_iter().collect(),
        art: art_out,
        sounds,
    };
    Ok((runtime, vectors.pictures))
}

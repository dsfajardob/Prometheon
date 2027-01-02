//! Frames, marks, tape, corner marks, double rules and vector tiles from path data
//! (EPC-025, build plan §B.2, ENGINE-08).
//!
//! Each effect compiles checked theme values and path data into safe, self-contained SVG
//! documents and host-written CSS rules:
//!
//! - Every generated SVG holds only `<path>` elements with resolved `#rrggbb` colors (plus
//!   optional `fill-opacity`/`stroke-opacity`): no `<text>`, `<a>`, `<script>`, `<style>`,
//!   `<image>`, `<use>`, comments, or external references.
//! - Each picture is addressed by its BLAKE3 hash (`--asset-svg-<16-hex>` pointing at the
//!   compiler's content-addressed asset route or preview `data:` URL).
//! - Every pseudo-element carries `pointer-events: none`, and no rule alters an element's
//!   layout box size.
//! - Mode overrides use `:where(.dark)` and seed variants use `:where(:nth-child(...))`, so
//!   every generated rule keeps the exact same specificity as the block it came from.

use std::fmt::Write as _;

use serde_json::{Map, Value};

use crate::theme_compile::{
    CompileScope, EffectCall, EffectOutput, GeneratedPicture, ModeValues, Rule, hex_color,
};
use crate::theme_contract::ThemeContract;
use crate::theme_sketch::{Grain, Paint, Sketch, SketchKind, SketchSpec, sketch};
use crate::theme_values::{
    Bounds, Color, Decimal, Length, LengthUnit, Oklch, PathData, ViewBox, number_from_json,
};

/// The keyframe name referenced by `mark` rules with `draw_in: true`.
pub const DRAW_IN_KEYFRAME_NAME: &str = "pm-draw-in";
/// The clip-reveal keyframe definition for `mark` with `draw_in: true` (runs once, off under
/// reduced motion/effects). Exposed for the compiler / stylesheet to emit once per sheet.
pub const DRAW_IN_KEYFRAME_CSS: &str = "@keyframes pm-draw-in {\n  from {\n    clip-path: inset(0 100% 0 0);\n  }\n  to {\n    clip-path: inset(0 0 0 0);\n  }\n}\n";
/// The keyframe name referenced by animated vector tiles (`animate: "shift"`).
pub const SHIFT_KEYFRAME_NAME: &str = "pm-shift";

/// Returns the `(name, css)` pair of the `draw-in` clip-reveal keyframe.
#[must_use]
pub const fn draw_in_keyframe() -> (&'static str, &'static str) {
    (DRAW_IN_KEYFRAME_NAME, DRAW_IN_KEYFRAME_CSS)
}

/// Canonical square drawing box for a 9-slice sketch frame, in px. With maximum wobble (3),
/// width (3), overrun (1.5) and even pressure (1), total picture size stays <= 142 px (<= 160 px).
const FRAME_BOX: f64 = 128.0;
const SLICE_BOUNDS: Bounds = Bounds::new(8.0, 32.0);
const OUTSET_BOUNDS: Bounds = Bounds::new(0.0, 8.0);
const WOBBLE_BOUNDS: Bounds = Bounds::new(0.0, 3.0);
const STROKE_BOUNDS: Bounds = Bounds::new(1.0, 3.0);
const PRESSURE_BOUNDS: Bounds = Bounds::new(0.0, 1.0);
const SEEDS_BOUNDS: Bounds = Bounds::new(1.0, 4.0);
const CELL_BOUNDS: Bounds = Bounds::new(1.0, 8.0);
const CORNER_SIZE_BOUNDS: Bounds = Bounds::new(6.0, 14.0);
const CORNER_INSET_BOUNDS: Bounds = Bounds::new(4.0, 16.0);
const TILT_BOUNDS: Bounds = Bounds::new(-2.0, 2.0);
const TILE_BOUNDS: Bounds = Bounds::new(16.0, 480.0);
const OPACITY_BOUNDS: Bounds = Bounds::new(0.0, 1.0);
const VECTOR_WIDTH_BOUNDS: Bounds = Bounds::new(0.0, 16.0);
const VECTOR_DASH_BOUNDS: Bounds = Bounds::new(0.0, 64.0);

/// The rules and generated pictures of one effect of one style block (`call.effect`, and
/// `call.layer` for a decoration).
#[must_use]
pub fn frame_css(call: &EffectCall<'_>) -> EffectOutput {
    match call.effect {
        "frame" => frame(call),
        "mark" => mark(call),
        "tape" => tape(call),
        "decoration" => decoration(call),
        "pattern" => vector_tile(call),
        _ => None,
    }
    .unwrap_or_default()
}

/// Collects generated SVGs for one effect call, deduplicating identical documents by BLAKE3.
#[derive(Default)]
struct PictureBag {
    pictures: Vec<GeneratedPicture>,
}

impl PictureBag {
    fn insert(&mut self, svg: String) -> String {
        let hash = blake3::hash(svg.as_bytes()).to_hex();
        let prefix = hash.as_str().get(..16).unwrap_or("0000000000000000");
        let id = format!("svg-{prefix}");
        if !self.pictures.iter().any(|p| p.id == id) {
            self.pictures.push(GeneratedPicture {
                id: id.clone(),
                svg,
            });
        }
        id
    }

    fn insert_mode_pair(
        &mut self,
        mc: &ModeColors<'_>,
        mut render: impl FnMut(&ModeValues, &Oklch) -> Option<String>,
    ) -> Option<(String, Option<String>)> {
        let light = self.insert(render(mc.primary_mv, &mc.primary)?);
        let dark = mc
            .dark
            .and_then(|(mv, c)| render(mv, &c))
            .map(|svg| self.insert(svg));
        Some((light, dark))
    }
}

fn asset_var(id: &str) -> String {
    format!("var(--asset-{id})")
}

fn output(rules: Vec<Rule>, pictures: Vec<GeneratedPicture>, isolate: bool) -> EffectOutput {
    EffectOutput {
        rules,
        pictures,
        isolate,
        ..EffectOutput::default()
    }
}

fn single_rule(selector: impl Into<String>, prop: &str, value: &str) -> EffectOutput {
    let mut rule = Rule::new(selector);
    rule.set(prop, value);
    output(vec![rule], Vec::new(), false)
}

struct ModeColors<'a> {
    primary_mv: &'a ModeValues,
    primary: Oklch,
    dark: Option<(&'a ModeValues, Oklch)>,
}

/// Resolves `map["color"]` in the primary mode (light for two-mode packs, else the single mode)
/// and optionally in dark mode when the pack supports both modes.
fn resolve_modes<'a>(call: &'a EffectCall<'_>, map: &Map<String, Value>) -> Option<ModeColors<'a>> {
    let color = Color::parse(map.get("color")?.as_str()?).ok()?;
    let (primary_mv, dark_mv) = if call.modes.len() > 1 {
        let light = call.modes.iter().find(|m| m.mode == "light")?;
        let dark = call.modes.iter().find(|m| m.mode == "dark");
        (light, dark)
    } else {
        (call.modes.first()?, None)
    };
    let primary = primary_mv.color(&color)?;
    let dark = dark_mv.and_then(|mv| mv.color(&color).map(|c| (mv, c)));
    Some(ModeColors {
        primary_mv,
        primary,
        dark,
    })
}

fn scope_prefix(scope: CompileScope, pack_id: &str) -> String {
    match scope {
        CompileScope::Root => format!(":root[data-theme-pack=\"{pack_id}\"]"),
        CompileScope::Preview => format!("[data-theme-preview=\"{pack_id}\"]"),
        CompileScope::Builtin => ":root".to_owned(),
    }
}

fn qualify_selector(scope: CompileScope, pack_id: &str, selector: &str, qual: &str) -> String {
    let prefix = scope_prefix(scope, pack_id);
    if let Some(rest) = selector.strip_prefix(&prefix) {
        format!("{prefix}{qual}{rest}")
    } else {
        format!(":root{qual} {selector}")
    }
}

/// Qualifies `selector` for dark mode without raising specificity (`:where(.dark)`).
fn dark_selector(scope: CompileScope, pack_id: &str, selector: &str) -> String {
    qualify_selector(scope, pack_id, selector, ":where(.dark)")
}

/// Qualifies `selector` for reduced effects or reduced motion (unquoted attribute values).
fn reduced_selector(scope: CompileScope, pack_id: &str, selector: &str) -> String {
    let flag = ":where([data-effects=reduced], [data-motion=reduced])";
    match scope {
        CompileScope::Root | CompileScope::Builtin => {
            qualify_selector(scope, pack_id, selector, flag)
        }
        CompileScope::Preview => format!(":root{flag} {selector}"),
    }
}

fn nth_selector(seeds: u32, index: u32) -> String {
    if index == seeds {
        format!(":where(:nth-child({seeds}n))")
    } else {
        format!(":where(:nth-child({seeds}n+{index}))")
    }
}

fn push_dark_asset(
    rules: &mut Vec<Rule>,
    selector: String,
    prop: &str,
    light_id: &str,
    dark_id: Option<&str>,
) {
    if let Some(did) = dark_id
        && did != light_id
    {
        let mut rule = Rule::new(selector);
        rule.set(prop, asset_var(did));
        rules.push(rule);
    }
}

fn px_or(map: &Map<String, Value>, key: &str, bounds: Bounds, default: f64) -> Option<Decimal> {
    match map.get(key) {
        Some(v) => Length::from_json(v, LengthUnit::Px, bounds)
            .ok()
            .map(|l| l.value),
        None => Decimal::from_f64(default).ok(),
    }
}

fn num_or(map: &Map<String, Value>, key: &str, bounds: Bounds, default: f64) -> Option<Decimal> {
    match map.get(key) {
        Some(v) => number_from_json(v, bounds).ok(),
        None => Decimal::from_f64(default).ok(),
    }
}

fn int_or(map: &Map<String, Value>, key: &str, bounds: Bounds, default: u32) -> Option<u32> {
    let v = num_or(map, key, bounds, f64::from(default))?.to_f64();
    if v >= 0.0 && (v - v.round()).abs() < 1e-9 {
        Some(v.round() as u32)
    } else {
        None
    }
}

fn svg_hex(color: &Oklch) -> String {
    hex_color(&Oklch {
        alpha: Decimal::ONE,
        ..*color
    })
}

fn opacity_attr(color: &Oklch, extra: f64) -> Option<Decimal> {
    let dec = Decimal::from_f64((color.alpha.to_f64() * extra).clamp(0.0, 1.0)).ok()?;
    (dec < Decimal::ONE).then_some(dec)
}

fn write_svg_open(out: &mut String, view: ViewBox, preserve_aspect_none: bool) {
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\"",
        view.width, view.height, view.min_x, view.min_y, view.width, view.height
    );
    if preserve_aspect_none {
        out.push_str(" preserveAspectRatio=\"none\"");
    }
    out.push('>');
}

fn write_fill_attr(out: &mut String, color: Option<&Oklch>, extra_opacity: f64) {
    match color {
        Some(c) => {
            let _ = write!(out, " fill=\"{}\"", svg_hex(c));
            if let Some(a) = opacity_attr(c, extra_opacity) {
                let _ = write!(out, " fill-opacity=\"{a}\"");
            }
        }
        None => out.push_str(" fill=\"none\""),
    }
}

fn write_stroke_attr(out: &mut String, color: &Oklch, width: Decimal, extra_opacity: f64) {
    let _ = write!(
        out,
        " stroke=\"{}\" stroke-width=\"{width}\"",
        svg_hex(color)
    );
    if let Some(a) = opacity_attr(color, extra_opacity) {
        let _ = write!(out, " stroke-opacity=\"{a}\"");
    }
}

fn render_sketch_svg(s: &Sketch, color: &Oklch, preserve_aspect_none: bool) -> String {
    let mut svg = String::new();
    write_svg_open(&mut svg, s.reach, preserve_aspect_none);
    let _ = write!(svg, "<path d=\"{}\"", s.path);
    match s.paint {
        Paint::Stroke { width } => {
            write_fill_attr(&mut svg, None, 1.0);
            write_stroke_attr(&mut svg, color, width, 1.0);
            svg.push_str(" stroke-linecap=\"round\" stroke-linejoin=\"round\"");
        }
        Paint::Fill => write_fill_attr(&mut svg, Some(color), 1.0),
        Paint::Pixels => {
            write_fill_attr(&mut svg, Some(color), 1.0);
            svg.push_str(" shape-rendering=\"crispEdges\"");
        }
    }
    svg.push_str("/></svg>");
    svg
}

enum VectorPaint {
    None,
    Color(Oklch),
}

impl VectorPaint {
    const fn color(&self) -> Option<&Oklch> {
        match self {
            Self::None => None,
            Self::Color(c) => Some(c),
        }
    }
}

fn resolve_vector_color(name: &str, mv: &ModeValues, current: &Oklch) -> Option<VectorPaint> {
    if name == "none" {
        return Some(VectorPaint::None);
    }
    if name == "current" {
        return Some(VectorPaint::Color(*current));
    }
    if let Some(custom) = name.strip_prefix("custom.") {
        let (group, value) = mv.custom.get(custom)?;
        if group != "color" {
            return None;
        }
        return mv
            .color(&Color::parse(value.as_str()?).ok()?)
            .map(VectorPaint::Color);
    }
    mv.token_color(name).map(VectorPaint::Color)
}

/// Renders a checked drawing from `vectors.json` into a safe `<path>`-only SVG.
pub(crate) fn render_vector_svg(
    vectors: &Value,
    drawing_id: &str,
    mv: &ModeValues,
    current: &Oklch,
) -> Option<String> {
    let drawing = vectors.get("drawings")?.get(drawing_id)?.as_object()?;
    let vb = drawing.get("view_box")?.as_array()?;
    if vb.len() != 4 {
        return None;
    }
    let pos = Bounds::new(-4096.0, 4096.0);
    let dim = Bounds::new(1.0, 4096.0);
    let view = ViewBox::new(
        number_from_json(vb.first()?, pos).ok()?.to_f64(),
        number_from_json(vb.get(1)?, pos).ok()?.to_f64(),
        number_from_json(vb.get(2)?, dim).ok()?.to_f64(),
        number_from_json(vb.get(3)?, dim).ok()?.to_f64(),
    )
    .ok()?;
    let paths = drawing.get("paths")?.as_array()?;
    if paths.is_empty() {
        return None;
    }

    let mut svg = String::new();
    write_svg_open(&mut svg, view, false);
    for entry in paths {
        let map = entry.as_object()?;
        let checked_d = PathData::parse(map.get("d")?.as_str()?, view).ok()?;
        let fill_c = resolve_vector_color(
            map.get("fill").and_then(Value::as_str).unwrap_or("none"),
            mv,
            current,
        )?;
        let stroke_c = resolve_vector_color(
            map.get("stroke").and_then(Value::as_str).unwrap_or("none"),
            mv,
            current,
        )?;
        let fill_op = num_or(map, "fill_opacity", OPACITY_BOUNDS, 1.0)?.to_f64();

        let _ = write!(svg, "<path d=\"{checked_d}\"");
        write_fill_attr(&mut svg, fill_c.color(), fill_op);
        if let Some(c) = stroke_c.color() {
            let stroke_op = num_or(map, "stroke_opacity", OPACITY_BOUNDS, 1.0)?.to_f64();
            let sw = num_or(map, "width", VECTOR_WIDTH_BOUNDS, 1.0)?;
            write_stroke_attr(&mut svg, c, sw, stroke_op);
            if let Some(dash) = map.get("dash").and_then(Value::as_array)
                && !dash.is_empty()
            {
                let mut parts = Vec::with_capacity(dash.len());
                for item in dash {
                    parts.push(number_from_json(item, VECTOR_DASH_BOUNDS).ok()?.to_string());
                }
                let _ = write!(svg, " stroke-dasharray=\"{}\"", parts.join(" "));
            }
            if let Some(cap) = map.get("cap").and_then(Value::as_str)
                && matches!(cap, "round" | "square")
            {
                let _ = write!(svg, " stroke-linecap=\"{cap}\"");
            }
            if let Some(join) = map.get("join").and_then(Value::as_str)
                && matches!(join, "round" | "bevel")
            {
                let _ = write!(svg, " stroke-linejoin=\"{join}\"");
            }
        }
        svg.push_str("/>");
    }
    svg.push_str("</svg>");
    Some(svg)
}

fn seeded_u64(tag: &str, part: &str, kind: &str, index: u32) -> u64 {
    let mut hasher = blake3::Hasher::new();
    for piece in [tag.as_bytes(), part.as_bytes(), kind.as_bytes()] {
        hasher.update(piece);
        hasher.update(&[0]);
    }
    hasher.update(&index.to_le_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 8];
    if let Some(slice) = digest.as_bytes().get(..8) {
        bytes.copy_from_slice(slice);
    }
    u64::from_le_bytes(bytes)
}

// ---------------------------------------------------------------------------
// 1. Frame (vector or sketch -> 9-slice border-image)
// ---------------------------------------------------------------------------

fn frame(call: &EffectCall<'_>) -> Option<EffectOutput> {
    if !call.spec.flags.contains("surface") {
        return None;
    }
    if call.value == &Value::Bool(false) {
        return Some(single_rule(call.selector, "border-image-source", "none"));
    }
    let map = call.value.as_object()?;
    let mc = resolve_modes(call, map)?;
    let slice = num_or(map, "slice", SLICE_BOUNDS, 16.0)?;
    let bi_width = px_or(map, "width", SLICE_BOUNDS, 16.0)?;
    let outset = px_or(map, "outset", OUTSET_BOUNDS, 0.0)?;
    let dark_sel = dark_selector(call.scope, call.pack_id, call.selector);

    if let Some(vector_id) = map.get("vector").and_then(Value::as_str) {
        let vectors = call.vectors?;
        let mut bag = PictureBag::default();
        let (light_id, dark_id) =
            bag.insert_mode_pair(&mc, |mv, c| render_vector_svg(vectors, vector_id, mv, c))?;
        let mut base = Rule::new(call.selector);
        base.set("border-image-source", asset_var(&light_id));
        base.set("border-image-slice", slice.to_string());
        base.set("border-image-width", format!("{bi_width}px"));
        base.set("border-image-outset", format!("{outset}px"));
        base.set("border-image-repeat", "stretch");
        let mut rules = vec![base];
        push_dark_asset(
            &mut rules,
            dark_sel,
            "border-image-source",
            &light_id,
            dark_id.as_deref(),
        );
        return Some(output(rules, bag.pictures, false));
    }

    let sm = map.get("sketch").and_then(Value::as_object)?;
    let kind = match sm.get("kind").and_then(Value::as_str) {
        Some("box") => SketchKind::Box,
        Some("dashed-box") => SketchKind::DashedBox,
        _ => return None,
    };
    let wobble = px_or(sm, "wobble", WOBBLE_BOUNDS, 1.0)?;
    let stroke_width = px_or(sm, "width", STROKE_BOUNDS, 2.0)?;
    let pressure = num_or(sm, "pressure", PRESSURE_BOUNDS, 0.0)?;
    let seeds = int_or(sm, "seeds", SEEDS_BOUNDS, 1)?;
    let frame_box = ViewBox::new(0.0, 0.0, FRAME_BOX, FRAME_BOX).ok()?;

    let mut bag = PictureBag::default();
    let mut rules = Vec::new();
    for index in 1..=seeds {
        let drawn = sketch(&SketchSpec {
            kind,
            frame: frame_box,
            seed: u64::from(index),
            wobble: wobble.to_f64(),
            width: stroke_width.to_f64(),
            pressure: pressure.to_f64(),
            grain: Grain::Hand,
        })
        .ok()?;
        let (light_id, dark_id) =
            bag.insert_mode_pair(&mc, |_, c| Some(render_sketch_svg(&drawn, c, false)))?;

        if index == 1 {
            // Reach-aware 9-slice: adding overshoot (scaled by width/slice) keeps the ideal
            // stroke on `outset` while letting corner overruns and wobble spill without clipping.
            let o = drawn.overshoot.to_f64();
            let scale = bi_width.to_f64() / slice.to_f64();
            let eff_slice = Decimal::from_f64(slice.to_f64() + o).ok()?;
            let eff_width = Decimal::from_f64(bi_width.to_f64() + o * scale).ok()?;
            let eff_outset = Decimal::from_f64(outset.to_f64() + o * scale).ok()?;
            let mut rule = Rule::new(call.selector);
            rule.set("border-image-source", asset_var(&light_id));
            rule.set("border-image-slice", eff_slice.to_string());
            rule.set("border-image-width", format!("{eff_width}px"));
            rule.set("border-image-outset", format!("{eff_outset}px"));
            rule.set("border-image-repeat", "stretch");
            rules.push(rule);
            push_dark_asset(
                &mut rules,
                dark_sel.clone(),
                "border-image-source",
                &light_id,
                dark_id.as_deref(),
            );
        } else {
            let nth = nth_selector(seeds, index);
            let mut rule = Rule::new(format!("{}{nth}", call.selector));
            rule.set("border-image-source", asset_var(&light_id));
            rules.push(rule);
            push_dark_asset(
                &mut rules,
                format!("{dark_sel}{nth}"),
                "border-image-source",
                &light_id,
                dark_id.as_deref(),
            );
        }
    }
    Some(output(rules, bag.pictures, false))
}

// ---------------------------------------------------------------------------
// 2. Mark (::after with seeded sketch, `when`, `:nth-child`, `draw_in`)
// ---------------------------------------------------------------------------

fn state_selector(contract: &ThemeContract, state: &str) -> String {
    let mut forms = vec![format!("[data-state~=\"{state}\"]")];
    if let Some(spec) = contract.states.get(state) {
        for pseudo in &spec.pseudo {
            forms.push(format!(":{pseudo}"));
        }
        for aria in &spec.aria {
            forms.push(format!("[aria-{aria}]:not([aria-{aria}=\"false\"])"));
        }
    }
    format!(":where({})", forms.join(", "))
}

fn mark_when_selector(contract: &ThemeContract, when: &str) -> Option<String> {
    match when {
        "current" | "attention" | "selected" => Some(state_selector(contract, when)),
        "running" => Some(":where([data-status=\"running\"])".to_owned()),
        "danger" => Some(":where([data-tone=\"danger\"])".to_owned()),
        _ => None,
    }
}

const fn mark_box(kind: SketchKind, grain: Grain) -> (f64, f64, bool) {
    match (kind, grain) {
        (SketchKind::Underline, _) => (64.0, 8.0, true),
        (SketchKind::DoubleUnderline, _) => (64.0, 12.0, true),
        (SketchKind::Squiggle, _) => (72.0, 8.0, true),
        (SketchKind::Ring, _) => (84.0, 42.0, true),
        (SketchKind::BrushRing, Grain::Hand) => (64.0, 32.0, true),
        (SketchKind::BrushRing, Grain::Pixel { .. }) => (44.0, 24.0, true),
        (SketchKind::Arrow, _) => (48.0, 16.0, false),
        (SketchKind::Box | SketchKind::DashedBox, _) => (64.0, 64.0, true),
    }
}

fn draw_in_default_ms(contract: &ThemeContract) -> Decimal {
    contract
        .raw
        .pointer("/value_types/animation/names/draw-in/period/default")
        .and_then(Value::as_f64)
        .and_then(|n| Decimal::from_f64(n).ok())
        .unwrap_or_else(|| Decimal::from_int(200))
}

/// Calls `sketch` for a mark; if an extreme 1-px pixel-grain mark exceeds `MAX_PATH_BYTES`,
/// coarsens `cell` up to 8 px so a checked pack never silently drops its mark.
fn sketch_mark(
    kind: SketchKind,
    frame: ViewBox,
    seed: u64,
    wobble: f64,
    width: f64,
    pressure: f64,
    grain: Grain,
) -> Option<Sketch> {
    let spec = |g: Grain| SketchSpec {
        kind,
        frame,
        seed,
        wobble,
        width,
        pressure,
        grain: g,
    };
    match grain {
        Grain::Hand => sketch(&spec(Grain::Hand)).ok(),
        Grain::Pixel { cell } => {
            (cell..=8).find_map(|c| sketch(&spec(Grain::Pixel { cell: c })).ok())
        }
    }
}

fn mark(call: &EffectCall<'_>) -> Option<EffectOutput> {
    if !call.spec.flags.contains("markable") {
        return None;
    }
    if call.value == &Value::Bool(false) {
        return Some(single_rule(
            format!("{}::after", call.pseudo),
            "content",
            "none",
        ));
    }
    let map = call.value.as_object()?;
    let kind = SketchKind::from_name(map.get("kind")?.as_str()?)?;
    if matches!(kind, SketchKind::Box | SketchKind::DashedBox) {
        return None;
    }
    let mc = resolve_modes(call, map)?;
    let seeds = int_or(map, "seeds", SEEDS_BOUNDS, 1)?;
    let draw_in = map.get("draw_in").and_then(Value::as_bool).unwrap_or(false);

    let empty = Map::new();
    let sm = map
        .get("sketch")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let wobble = px_or(sm, "wobble", WOBBLE_BOUNDS, 1.0)?;
    let stroke_width = px_or(sm, "width", STROKE_BOUNDS, 2.0)?;
    let pressure = num_or(sm, "pressure", PRESSURE_BOUNDS, 0.0)?;
    let grain = match sm.get("grain").and_then(Value::as_str) {
        None | Some("hand") => Grain::Hand,
        Some("pixel") => Grain::Pixel {
            cell: u8::try_from(int_or(sm, "cell", CELL_BOUNDS, 2)?).ok()?,
        },
        Some(_) => return None,
    };

    let when_suffix = match map.get("when").and_then(Value::as_str) {
        Some(w) => mark_when_selector(call.contract, w)?,
        None => String::new(),
    };
    let target = format!("{}{when_suffix}", call.pseudo);
    let dark_target = dark_selector(call.scope, call.pack_id, &target);
    let (bw, bh, stretch) = mark_box(kind, grain);
    let frame_box = ViewBox::new(0.0, 0.0, bw, bh).ok()?;

    let mut bag = PictureBag::default();
    let mut rules = Vec::new();
    for index in 1..=seeds {
        let seed = seeded_u64("mark", call.part, kind.name(), index);
        let drawn = sketch_mark(
            kind,
            frame_box,
            seed,
            wobble.to_f64(),
            stroke_width.to_f64(),
            pressure.to_f64(),
            grain,
        )?;
        let (light_id, dark_id) =
            bag.insert_mode_pair(&mc, |_, c| Some(render_sketch_svg(&drawn, c, stretch)))?;

        if index == 1 {
            let mut rule = Rule::new(format!("{target}::after"));
            rule.set("content", "\"\"");
            rule.set("position", "absolute");
            rule.set("pointer-events", "none");
            rule.set("background-image", asset_var(&light_id));
            rule.set("background-repeat", "no-repeat");
            apply_mark_geometry(&mut rule, kind, &drawn);
            if draw_in {
                let period = draw_in_default_ms(call.contract);
                rule.set("clip-path", "inset(0 0 0 0)");
                rule.set(
                    "animation",
                    format!("{DRAW_IN_KEYFRAME_NAME} {period}ms var(--ease-emphasized) 1 both"),
                );
            }
            rules.push(rule);
            push_dark_asset(
                &mut rules,
                format!("{dark_target}::after"),
                "background-image",
                &light_id,
                dark_id.as_deref(),
            );
        } else {
            let nth = nth_selector(seeds, index);
            let mut rule = Rule::new(format!("{target}{nth}::after"));
            rule.set("background-image", asset_var(&light_id));
            rules.push(rule);
            push_dark_asset(
                &mut rules,
                format!("{dark_target}{nth}::after"),
                "background-image",
                &light_id,
                dark_id.as_deref(),
            );
        }
    }

    if draw_in {
        let mut reduced = Rule::new(format!(
            "{}::after",
            reduced_selector(call.scope, call.pack_id, &target)
        ));
        reduced.set("animation", "none");
        reduced.set("clip-path", "none");
        rules.push(reduced);
    }
    Some(output(rules, bag.pictures, true))
}

fn apply_mark_geometry(rule: &mut Rule, kind: SketchKind, drawn: &Sketch) {
    let o = drawn.overshoot;
    match kind {
        SketchKind::Ring | SketchKind::BrushRing => {
            rule.set("inset", format!("-{o}px"));
            rule.set("background-size", "100% 100%");
        }
        SketchKind::Underline
        | SketchKind::DoubleUnderline
        | SketchKind::Squiggle
        | SketchKind::Arrow => {
            let bottom = Decimal::from_f64(o.to_f64() + 2.0).unwrap_or(o);
            rule.set("left", format!("-{o}px"));
            rule.set("right", format!("-{o}px"));
            rule.set("bottom", format!("-{bottom}px"));
            rule.set("height", format!("{}px", drawn.reach.height));
            if kind == SketchKind::Arrow {
                rule.set("background-size", "contain");
                rule.set("background-position", "center");
            } else {
                rule.set("background-size", "100% 100%");
            }
        }
        SketchKind::Box | SketchKind::DashedBox => {}
    }
}

// ---------------------------------------------------------------------------
// 3. Tape (::before behind label text; straight color or generated torn SVG)
// ---------------------------------------------------------------------------

/// How far the tape reaches past the label's text box: none above and below, a fifth of the
/// label's own type size at each side.
const TAPE_INSET: &str = "0 -0.2em";

fn under_pseudo(selector: String) -> Rule {
    let mut rule = Rule::new(selector);
    rule.set("content", "\"\"");
    rule.set("position", "absolute");
    rule.set("pointer-events", "none");
    rule.set("z-index", "-1");
    rule
}

fn tape(call: &EffectCall<'_>) -> Option<EffectOutput> {
    if !call.spec.flags.contains("label") {
        return None;
    }
    if call.value == &Value::Bool(false) {
        return Some(single_rule(
            format!("{}::before", call.pseudo),
            "content",
            "none",
        ));
    }
    let map = call.value.as_object()?;
    let color = Color::parse(map.get("color")?.as_str()?).ok()?;
    let tilt = num_or(map, "tilt", TILT_BOUNDS, 0.0)?;
    let edge = map
        .get("edge")
        .and_then(Value::as_str)
        .unwrap_or("straight");

    let mut rule = under_pseudo(format!("{}::before", call.pseudo));
    // The tape bleeds past the text box on both sides: a tilt, a torn edge and a glyph that
    // overhangs its advance (a script face's first "I") would otherwise leave the first and
    // last glyphs half off the tape, drawn in tape ink on the surface below.
    rule.set("inset", TAPE_INSET);
    if tilt == Decimal::ZERO {
        rule.set("transform", "none");
    } else {
        rule.set("transform", format!("rotate({tilt}deg)"));
    }

    let mut bag = PictureBag::default();
    let mut rules = Vec::new();
    match edge {
        "straight" => {
            rule.set("background-color", color.to_css(call.var_of).ok()?);
            rule.set("background-image", "none");
            rules.push(rule);
        }
        "torn" => {
            let mc = resolve_modes(call, map)?;
            let (light_id, dark_id) =
                bag.insert_mode_pair(&mc, |_, c| render_torn_tape_svg(call.part, c))?;
            rule.set("background-color", "transparent");
            rule.set("background-image", asset_var(&light_id));
            rule.set("background-repeat", "no-repeat");
            rule.set("background-size", "100% 100%");
            rules.push(rule);
            push_dark_asset(
                &mut rules,
                format!(
                    "{}::before",
                    dark_selector(call.scope, call.pack_id, call.pseudo)
                ),
                "background-image",
                &light_id,
                dark_id.as_deref(),
            );
        }
        _ => return None,
    }
    Some(output(rules, bag.pictures, true))
}

fn render_torn_tape_svg(part: &str, color: &Oklch) -> Option<String> {
    const W: f64 = 120.0;
    const H: f64 = 32.0;
    const TEETH: usize = 6;

    let view = ViewBox::new(0.0, 0.0, W, H).ok()?;
    let mut state = seeded_u64("tape", part, "torn", 1);
    let mut next_unit = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    };
    let round2 = |v: f64| (v * 100.0).round() / 100.0;

    let mut raw = format!(
        "M{} 0.4 L{} 0.2",
        round2(0.2 + next_unit() * 1.4),
        round2(W - 0.2 - next_unit() * 1.4)
    );
    for i in 1..=TEETH {
        let y = round2((i as f64 / TEETH as f64) * H).min(H - 0.2);
        let inset = if i % 2 == 1 {
            1.1 + next_unit() * 1.3
        } else {
            next_unit() * 0.9
        };
        let _ = write!(raw, " L{} {y}", round2(W - inset));
    }
    let _ = write!(raw, " L{} 31.8", round2(0.2 + next_unit() * 1.4));
    for i in (1..TEETH).rev() {
        let y = round2((i as f64 / TEETH as f64) * H);
        let inset = if i % 2 == 1 {
            1.1 + next_unit() * 1.3
        } else {
            next_unit() * 0.9
        };
        let _ = write!(raw, " L{} {y}", round2(inset));
    }
    raw.push_str(" Z");

    let checked = PathData::parse(&raw, view).ok()?;
    let mut svg = String::new();
    write_svg_open(&mut svg, view, true);
    let _ = write!(svg, "<path d=\"{checked}\"");
    write_fill_attr(&mut svg, Some(color), 1.0);
    svg.push_str("/></svg>");
    Some(svg)
}

// ---------------------------------------------------------------------------
// 4. Decoration: corner-marks (screw / bracket / cross) and rule (double)
// ---------------------------------------------------------------------------

fn decoration(call: &EffectCall<'_>) -> Option<EffectOutput> {
    if !call.spec.flags.contains("decorable") {
        return None;
    }
    let layer = call.layer?;
    if !matches!(layer, "before" | "after") || (layer == "after" && call.carries_mark) {
        return None;
    }
    let map = call.value.as_object()?;
    match map.get("kind").and_then(Value::as_str) {
        Some("screw" | "bracket" | "cross") => corner_marks(call, layer, map),
        Some("double") => double_rule(call, layer, map),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Corner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl Corner {
    const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomRight,
        Self::BottomLeft,
    ];

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "top-left" => Some(Self::TopLeft),
            "top-right" => Some(Self::TopRight),
            "bottom-right" => Some(Self::BottomRight),
            "bottom-left" => Some(Self::BottomLeft),
            _ => None,
        }
    }

    fn background_position(self, inset: Decimal) -> String {
        match self {
            Self::TopLeft => format!("left {inset}px top {inset}px"),
            Self::TopRight => format!("right {inset}px top {inset}px"),
            Self::BottomRight => format!("right {inset}px bottom {inset}px"),
            Self::BottomLeft => format!("left {inset}px bottom {inset}px"),
        }
    }
}

fn corner_mark_svg(kind: &str, corner: Corner, color: &Oklch) -> Option<String> {
    let view = ViewBox::new(0.0, 0.0, 16.0, 16.0).ok()?;
    let w12 = Decimal::from_f64(1.2).ok()?;
    let w15 = Decimal::from_f64(1.5).ok()?;
    let mut svg = String::new();
    write_svg_open(&mut svg, view, false);

    match kind {
        "screw" => {
            let ring = PathData::parse("M8 1 A7 7 0 1 1 8 15 A7 7 0 1 1 8 1 Z", view).ok()?;
            let slot = PathData::parse("M4.5 11.5 L11.5 4.5", view).ok()?;
            let _ = write!(svg, "<path d=\"{ring}\"");
            write_fill_attr(&mut svg, Some(color), 0.16);
            write_stroke_attr(&mut svg, color, w12, 1.0);
            svg.push_str("/>");
            let _ = write!(svg, "<path d=\"{slot}\"");
            write_fill_attr(&mut svg, None, 1.0);
            write_stroke_attr(&mut svg, color, w15, 1.0);
            svg.push_str(" stroke-linecap=\"round\"/>");
        }
        "cross" => {
            let cross = PathData::parse("M8 1.5 V14.5 M1.5 8 H14.5", view).ok()?;
            let _ = write!(svg, "<path d=\"{cross}\"");
            write_fill_attr(&mut svg, None, 1.0);
            write_stroke_attr(&mut svg, color, w15, 1.0);
            svg.push_str(" stroke-linecap=\"round\"/>");
        }
        "bracket" => {
            let d = match corner {
                Corner::TopLeft => "M1.5 11 V1.5 H11",
                Corner::TopRight => "M5 1.5 H14.5 V11",
                Corner::BottomRight => "M14.5 5 V14.5 H5",
                Corner::BottomLeft => "M11 14.5 H1.5 V5",
            };
            let checked = PathData::parse(d, view).ok()?;
            let _ = write!(svg, "<path d=\"{checked}\"");
            write_fill_attr(&mut svg, None, 1.0);
            write_stroke_attr(&mut svg, color, w15, 1.0);
            svg.push_str(" stroke-linecap=\"square\" stroke-linejoin=\"miter\"/>");
        }
        _ => return None,
    }
    svg.push_str("</svg>");
    Some(svg)
}

fn corner_marks(
    call: &EffectCall<'_>,
    layer: &str,
    map: &Map<String, Value>,
) -> Option<EffectOutput> {
    let kind = map.get("kind")?.as_str()?;
    let mc = resolve_modes(call, map)?;
    let size = px_or(map, "size", CORNER_SIZE_BOUNDS, 8.0)?;
    let inset = px_or(map, "inset", CORNER_INSET_BOUNDS, 8.0)?;
    let corners: Vec<Corner> = match map.get("corners").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => {
            let mut out = Vec::with_capacity(list.len());
            for item in list {
                let c = Corner::from_name(item.as_str()?)?;
                if !out.contains(&c) {
                    out.push(c);
                }
            }
            out
        }
        Some(_) => return None,
        None => Corner::ALL.to_vec(),
    };

    let mut bag = PictureBag::default();
    let mut light_images = Vec::with_capacity(corners.len());
    let mut dark_images = Vec::with_capacity(corners.len());
    let mut positions = Vec::with_capacity(corners.len());
    for &corner in &corners {
        let id = bag.insert(corner_mark_svg(kind, corner, &mc.primary)?);
        light_images.push(asset_var(&id));
        positions.push(corner.background_position(inset));
        if let Some((_, dc)) = mc.dark {
            let did = bag.insert(corner_mark_svg(kind, corner, &dc)?);
            dark_images.push(asset_var(&did));
        }
    }

    let mut rule = under_pseudo(format!("{}::{layer}", call.pseudo));
    rule.set("inset", "0");
    rule.set("border-radius", "inherit");
    rule.set("background-image", light_images.join(", "));
    rule.set("background-position", positions.join(", "));
    rule.set("background-size", format!("{size}px {size}px"));
    rule.set("background-repeat", "no-repeat");
    let mut rules = vec![rule];

    if dark_images.len() == light_images.len() && dark_images != light_images {
        let mut dark_rule = Rule::new(format!(
            "{}::{layer}",
            dark_selector(call.scope, call.pack_id, call.pseudo)
        ));
        dark_rule.set("background-image", dark_images.join(", "));
        rules.push(dark_rule);
    }
    Some(output(rules, bag.pictures, true))
}

fn double_rule_svg(color: &Oklch) -> Option<String> {
    let view = ViewBox::new(0.0, 0.0, 100.0, 7.0).ok()?;
    let thick = PathData::parse("M0 0 H100 V4 H0 Z", view).ok()?;
    let thin = PathData::parse("M0 6 H100 V7 H0 Z", view).ok()?;
    let mut svg = String::new();
    write_svg_open(&mut svg, view, true);
    for path in [thick, thin] {
        let _ = write!(svg, "<path d=\"{path}\"");
        write_fill_attr(&mut svg, Some(color), 1.0);
        svg.push_str("/>");
    }
    svg.push_str("</svg>");
    Some(svg)
}

fn double_rule(
    call: &EffectCall<'_>,
    layer: &str,
    map: &Map<String, Value>,
) -> Option<EffectOutput> {
    let mc = resolve_modes(call, map)?;
    let mut bag = PictureBag::default();
    let (light_id, dark_id) = bag.insert_mode_pair(&mc, |_, c| double_rule_svg(c))?;

    let mut rule = under_pseudo(format!("{}::{layer}", call.pseudo));
    rule.set("left", "0");
    rule.set("right", "0");
    rule.set("bottom", "0");
    rule.set("height", "7px");
    rule.set("background-image", asset_var(&light_id));
    rule.set("background-repeat", "no-repeat");
    rule.set("background-size", "100% 7px");
    let mut rules = vec![rule];
    push_dark_asset(
        &mut rules,
        format!(
            "{}::{layer}",
            dark_selector(call.scope, call.pack_id, call.pseudo)
        ),
        "background-image",
        &light_id,
        dark_id.as_deref(),
    );
    Some(output(rules, bag.pictures, true))
}

// ---------------------------------------------------------------------------
// 5. Vector tile (pattern with kind: "vector")
// ---------------------------------------------------------------------------

fn vector_tile(call: &EffectCall<'_>) -> Option<EffectOutput> {
    if call.layer.is_none() && !call.spec.flags.contains("surface") {
        return None;
    }
    let map = call.value.as_object()?;
    if map.get("kind").and_then(Value::as_str) != Some("vector") {
        return None;
    }
    let vector_id = map.get("vector")?.as_str()?;
    let vectors = call.vectors?;
    let mc = resolve_modes(call, map)?;
    let tile = px_or(map, "tile", TILE_BOUNDS, 32.0)?;

    let mut bag = PictureBag::default();
    let (light_id, dark_id) =
        bag.insert_mode_pair(&mc, |mv, c| render_vector_svg(vectors, vector_id, mv, c))?;

    let mut rule = Rule::new(call.selector);
    if let Some(c2_str) = map.get("color_2").and_then(Value::as_str)
        && let Ok(c2) = Color::parse(c2_str)
        && let Ok(bg) = c2.to_css(call.var_of)
    {
        rule.set("background-color", bg);
    }
    rule.set("background-image", asset_var(&light_id));
    rule.set("background-repeat", "repeat");
    rule.set("background-size", format!("{tile}px {tile}px"));
    let shifts = map.get("animate").and_then(Value::as_str) == Some("shift");
    if shifts {
        rule.set(
            "animation",
            format!("{SHIFT_KEYFRAME_NAME} 1000ms linear infinite"),
        );
    }
    let mut rules = vec![rule];
    push_dark_asset(
        &mut rules,
        dark_selector(call.scope, call.pack_id, call.selector),
        "background-image",
        &light_id,
        dark_id.as_deref(),
    );
    if shifts {
        let mut reduced = Rule::new(reduced_selector(call.scope, call.pack_id, call.selector));
        reduced.set("animation", "none");
        rules.push(reduced);
    }
    Some(output(rules, bag.pictures, false))
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use flow_contracts::ThemePackTheme;
    use serde_json::{Value, json};

    use crate::theme_compile::{CompileInput, CompileScope, CompiledTheme, compile_theme};
    use crate::theme_contract::ThemeContract;
    use crate::theme_pack::{ThemeCheckContext, ThemePackEntry, check_theme_pack};
    use crate::theme_values::{CssVar, RefGroup, TokenRef};

    use super::*;

    type R = Result<(), Box<dyn Error>>;

    const CONTRACT: &[u8] = include_bytes!("../../../definitions/theme-contract.json");
    const BASE_THEME: &[u8] = include_bytes!("../../../definitions/themes/base/theme.json");

    struct Harness {
        contract: ThemeContract,
        base: ThemePackTheme,
    }

    impl Harness {
        fn new() -> Result<Self, Box<dyn Error>> {
            Ok(Self {
                contract: ThemeContract::from_slice(CONTRACT)?,
                base: serde_json::from_slice(BASE_THEME)?,
            })
        }

        fn compile(
            &self,
            theme: Value,
            vectors: Option<Value>,
            modes: &[&str],
            scope: CompileScope,
        ) -> Result<CompiledTheme, Box<dyn Error>> {
            let mut touches = vec!["tokens", "parts"];
            if vectors.is_some() {
                touches.push("images");
            }
            let mut manifest = json!({
                "schema_version": 1,
                "id": "frames_test",
                "name": "Frames test",
                "version": "1.0.0",
                "author": "Prometheon tests",
                "core": { "min": "0.1.0" },
                "contract": 1,
                "modes": modes,
                "theme": "theme.json",
                "touches": touches,
            });
            if vectors.is_some() {
                manifest["vectors"] = json!("vectors.json");
            }
            let manifest_bytes = serde_json::to_vec(&manifest)?;
            let theme_bytes = serde_json::to_vec(&theme)?;
            let vector_bytes = vectors.as_ref().map(serde_json::to_vec).transpose()?;

            let mut files = vec![
                ThemePackEntry {
                    path: "prometheon-theme.json",
                    bytes: &manifest_bytes,
                    link: false,
                },
                ThemePackEntry {
                    path: "theme.json",
                    bytes: &theme_bytes,
                    link: false,
                },
            ];
            if let Some(vb) = vector_bytes.as_deref() {
                files.push(ThemePackEntry {
                    path: "vectors.json",
                    bytes: vb,
                    link: false,
                });
            }
            let checked = check_theme_pack(
                &files,
                &ThemeCheckContext {
                    contract: &self.contract,
                    base: &self.base,
                    core_version: "0.1.0",
                    builtin: scope == CompileScope::Builtin,
                    installed: false,
                },
            )
            .map_err(|r| format!("refused: {r:?}"))?;

            Ok(compile_theme(&CompileInput {
                contract: &self.contract,
                base: &self.base,
                pack: &checked,
                files: &files,
                scope,
            })?)
        }
    }

    fn base_tokens() -> Value {
        json!({
            "shared": {
                "color": {
                    "primary": "oklch(0.52 0.16 250)",
                    "border": "oklch(0.5 0.02 250)",
                    "status-error": "oklch(0.55 0.2 25)",
                    "status-running": "oklch(0.55 0.16 150)"
                },
                "custom": {
                    "color": {
                        "tape": "oklch(0.92 0.03 95)",
                        "ink": "oklch(0.2 0 0)"
                    }
                }
            },
            "dark": {
                "color": {
                    "primary": "oklch(0.75 0.16 250)",
                    "border": "oklch(0.7 0.02 250)"
                },
                "custom": {
                    "color": {
                        "tape": "oklch(0.32 0.03 95)"
                    }
                }
            }
        })
    }

    fn golden_tokens() -> Value {
        json!({
            "shared": {
                "color": {
                    "primary": "oklch(0.6 0.16 250)",
                    "border": "oklch(0.5 0.02 250)",
                    "status-error": "oklch(0.55 0.2 25)",
                    "status-running": "oklch(0.65 0.16 150)"
                },
                "custom": {
                    "color": {
                        "tape": "oklch(0.92 0.03 95)",
                        "ink": "oklch(0.2 0 0)"
                    }
                }
            }
        })
    }

    fn sample_vectors() -> Value {
        json!({
            "drawings": {
                "ink_frame": {
                    "view_box": [0, 0, 64, 64],
                    "paths": [
                        {
                            "d": "M2 2 H62 V62 H2 Z",
                            "stroke": "current",
                            "width": 2,
                            "cap": "round",
                            "join": "round"
                        },
                        {
                            "d": "M6 6 L12 6 M52 58 L58 58",
                            "stroke": "custom.ink",
                            "stroke_opacity": 0.5,
                            "width": 1,
                            "dash": [2, 2]
                        }
                    ]
                },
                "cross_tile": {
                    "view_box": [0, 0, 24, 24],
                    "paths": [
                        {
                            "d": "M12 8 V16 M8 12 H16",
                            "stroke": "current",
                            "width": 1.2,
                            "cap": "round"
                        }
                    ]
                }
            }
        })
    }

    /// Strict structural SVG parser for tests: proves every generated document holds only
    /// `<svg>` and self-closing `<path/>` elements with resolved colors, valid path data, and
    /// zero text, link, script, style, comment, or external reference.
    fn assert_safe_svg(svg: &str) -> Result<ViewBox, String> {
        let without_xmlns = svg.replacen("xmlns=\"http://www.w3.org/2000/svg\"", "", 1);
        for forbidden in [
            "<script",
            "<style",
            "<text",
            "<a ",
            "<a>",
            "<image",
            "<use",
            "<foreignObject",
            "<!--",
            "<?",
            "<!",
            "href",
            "url(",
            "http:",
            "https:",
            "data:",
            "javascript:",
            "expression(",
            "currentColor",
            "var(",
        ] {
            if without_xmlns
                .to_ascii_lowercase()
                .contains(&forbidden.to_ascii_lowercase())
            {
                return Err(format!("forbidden construct {forbidden:?} in svg: {svg}"));
            }
        }

        let rest = svg
            .strip_prefix("<svg ")
            .ok_or_else(|| format!("missing <svg open tag: {svg}"))?;
        let rest = rest
            .strip_suffix("</svg>")
            .ok_or_else(|| format!("missing </svg> close tag: {svg}"))?;
        let gt = rest
            .find('>')
            .ok_or_else(|| format!("unclosed <svg> tag: {svg}"))?;
        let svg_attrs = parse_attrs(rest.get(..gt).unwrap_or_default())?;
        let mut view_box = None;
        let mut saw_xmlns = false;
        for (name, value) in &svg_attrs {
            match name.as_str() {
                "xmlns" => {
                    if value != "http://www.w3.org/2000/svg" {
                        return Err(format!("unexpected xmlns: {value}"));
                    }
                    saw_xmlns = true;
                }
                "width" | "height" => {
                    let n: f64 = value
                        .parse()
                        .map_err(|_| format!("invalid {name}: {value}"))?;
                    if !n.is_finite() || n <= 0.0 {
                        return Err(format!("non-positive {name}: {value}"));
                    }
                }
                "viewBox" => {
                    let nums: Vec<f64> = value
                        .split(' ')
                        .map(|s| s.parse::<f64>().map_err(|_| format!("bad viewBox {value}")))
                        .collect::<Result<_, _>>()?;
                    if nums.len() != 4 {
                        return Err(format!("viewBox needs 4 numbers: {value}"));
                    }
                    view_box = Some(
                        ViewBox::new(nums[0], nums[1], nums[2], nums[3])
                            .map_err(|e| format!("invalid viewBox: {e}"))?,
                    );
                }
                "preserveAspectRatio" => {
                    if value != "none" {
                        return Err(format!("unexpected preserveAspectRatio: {value}"));
                    }
                }
                other => return Err(format!("disallowed <svg> attribute: {other}")),
            }
        }
        if !saw_xmlns {
            return Err("missing xmlns on <svg>".to_owned());
        }
        let view = view_box.ok_or_else(|| "missing viewBox on <svg>".to_owned())?;

        let mut body = rest.get(gt + 1..).unwrap_or_default();
        let mut path_count = 0_usize;
        while !body.is_empty() {
            let after_open = body
                .strip_prefix("<path ")
                .ok_or_else(|| format!("only <path .../> allowed inside <svg>, found: {body}"))?;
            let end = after_open
                .find("/>")
                .ok_or_else(|| format!("unterminated <path/>: {after_open}"))?;
            let inside = after_open.get(..end).unwrap_or_default();
            if inside.contains('<') || inside.contains('>') {
                return Err(format!("nested angle bracket inside <path>: {inside}"));
            }
            let attrs = parse_attrs(inside)?;
            let mut saw_d = false;
            for (name, value) in &attrs {
                match name.as_str() {
                    "d" => {
                        PathData::parse(value, view)
                            .map_err(|e| format!("path failed PathData::parse: {e} ({value})"))?;
                        saw_d = true;
                    }
                    "fill" | "stroke" => {
                        let valid_hex = value.len() == 7
                            && value.starts_with('#')
                            && value
                                .bytes()
                                .skip(1)
                                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
                        if value != "none" && !valid_hex {
                            return Err(format!("unresolved {name} color: {value}"));
                        }
                    }
                    "fill-opacity" | "stroke-opacity" | "stroke-width" => {
                        let n: f64 = value
                            .parse()
                            .map_err(|_| format!("invalid {name}: {value}"))?;
                        if !n.is_finite() || n < 0.0 {
                            return Err(format!("negative {name}: {value}"));
                        }
                    }
                    "stroke-dasharray" => {
                        for tok in value.split(' ') {
                            let n: f64 = tok
                                .parse()
                                .map_err(|_| format!("invalid dash token: {tok}"))?;
                            if !n.is_finite() || n < 0.0 {
                                return Err(format!("negative dash: {tok}"));
                            }
                        }
                    }
                    "stroke-linecap" => {
                        if !matches!(value.as_str(), "butt" | "round" | "square") {
                            return Err(format!("invalid stroke-linecap: {value}"));
                        }
                    }
                    "stroke-linejoin" => {
                        if !matches!(value.as_str(), "miter" | "round" | "bevel") {
                            return Err(format!("invalid stroke-linejoin: {value}"));
                        }
                    }
                    "shape-rendering" => {
                        if value != "crispEdges" {
                            return Err(format!("invalid shape-rendering: {value}"));
                        }
                    }
                    other => return Err(format!("disallowed <path> attribute: {other}")),
                }
            }
            if !saw_d {
                return Err("<path/> missing d attribute".to_owned());
            }
            path_count += 1;
            body = after_open.get(end + 2..).unwrap_or_default();
        }
        if path_count == 0 {
            return Err("<svg> contains no <path/>".to_owned());
        }
        Ok(view)
    }

    fn parse_attrs(mut input: &str) -> Result<Vec<(String, String)>, String> {
        let mut out = Vec::new();
        while !input.is_empty() {
            input = input.trim_start_matches(' ');
            if input.is_empty() {
                break;
            }
            let eq = input
                .find("=\"")
                .ok_or_else(|| format!("malformed attribute near: {input}"))?;
            let name = input.get(..eq).unwrap_or_default();
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') {
                return Err(format!("invalid attribute name: {name}"));
            }
            let after_eq = input.get(eq + 2..).unwrap_or_default();
            let close = after_eq
                .find('"')
                .ok_or_else(|| format!("unterminated attribute value for {name}"))?;
            let value = after_eq.get(..close).unwrap_or_default();
            out.push((name.to_owned(), value.to_owned()));
            input = after_eq.get(close + 1..).unwrap_or_default();
        }
        Ok(out)
    }

    fn assert_compiled_invariants(compiled: &CompiledTheme, scope: CompileScope) -> R {
        assert!(!compiled.generated.is_empty(), "expected generated SVGs");
        for (asset, bytes) in &compiled.generated {
            assert!(asset.generated);
            assert_eq!(asset.media_type, "image/svg+xml");
            let digest = blake3::hash(bytes).to_hex().to_string();
            assert_eq!(asset.hash.0, digest);
            match scope {
                CompileScope::Root | CompileScope::Builtin => {
                    assert_eq!(
                        asset.path,
                        format!("/api/themes/{}/assets/{digest}.svg", compiled.pack.id.0)
                    );
                }
                CompileScope::Preview => {
                    assert!(asset.path.starts_with("data:image/svg+xml;base64,"));
                }
            }
            assert_safe_svg(std::str::from_utf8(bytes)?)?;
        }

        let css = &compiled.pack.stylesheet;
        for chunk in css.split("}\n") {
            let Some((head, body)) = chunk.split_once(" {\n") else {
                continue;
            };
            let sel = head.lines().last().unwrap_or_default().trim();
            if sel.ends_with("::before") || sel.ends_with("::after") {
                if body.contains("content: \"\";") {
                    assert!(
                        body.contains("pointer-events: none;"),
                        "pseudo-element without pointer-events: none: {sel}\n{body}"
                    );
                }
            } else if sel.contains("[data-part=") {
                for forbidden in ["width:", "height:", "padding:", "margin:", "border-width:"] {
                    assert!(
                        !body.lines().any(|l| l.trim().starts_with(forbidden)),
                        "frame/mark rule altered box size ({forbidden}) on {sel}:\n{body}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn vector_and_sketch_frames_compile_per_tone_mode_and_seed() -> R {
        let h = Harness::new()?;
        let theme = json!({
            "tokens": base_tokens(),
            "parts": {
                "card": {
                    "base": {
                        "frame": {
                            "vector": "ink_frame",
                            "slice": 20,
                            "width": 20,
                            "outset": 4,
                            "color": "{color.border}"
                        }
                    },
                    "selected": {
                        "frame": {
                            "sketch": {
                                "kind": "dashed-box",
                                "wobble": 1.2,
                                "width": 2,
                                "seeds": 3
                            },
                            "slice": 16,
                            "width": 16,
                            "outset": 2,
                            "color": "{color.primary}"
                        }
                    }
                },
                "alert": {
                    "base": {
                        "frame": {
                            "sketch": {
                                "kind": "box",
                                "wobble": 0.8,
                                "width": 1.6,
                                "seeds": 2
                            },
                            "color": "{color.border}"
                        }
                    },
                    "tone": {
                        "danger": {
                            "base": {
                                "frame": {
                                    "sketch": {
                                        "kind": "box",
                                        "wobble": 0.8,
                                        "width": 1.6,
                                        "seeds": 1
                                    },
                                    "color": "{color.status-error}"
                                }
                            }
                        }
                    }
                }
            }
        });

        let compiled = h.compile(
            theme.clone(),
            Some(sample_vectors()),
            &["light", "dark"],
            CompileScope::Root,
        )?;
        assert_compiled_invariants(&compiled, CompileScope::Root)?;
        for (_, bytes) in &compiled.generated {
            let vb = assert_safe_svg(std::str::from_utf8(bytes)?)?;
            assert!(
                vb.width.to_f64() <= 160.0 && vb.height.to_f64() <= 160.0,
                "frame SVG exceeded 160 px: {vb:?}"
            );
        }

        let css = &compiled.pack.stylesheet;
        assert!(css.contains("border-image-slice: 20;"));
        assert!(css.contains("border-image-width: 20px;"));
        assert!(css.contains("border-image-outset: 4px;"));
        assert!(css.contains("border-image-repeat: stretch;"));
        assert!(
            css.contains(
                ":root[data-theme-pack=\"frames_test\"]:where(.dark) [data-part=\"card\"]"
            )
        );
        assert!(css.contains(":where(:nth-child(3n+2))"));
        assert!(css.contains(":where(:nth-child(3n))"));
        assert!(css.contains(":where(:nth-child(2n))"));
        assert!(css.contains("[data-part=\"alert\"]:where([data-tone=\"danger\"])"));

        let preview = h.compile(
            theme,
            Some(sample_vectors()),
            &["light", "dark"],
            CompileScope::Preview,
        )?;
        assert_compiled_invariants(&preview, CompileScope::Preview)?;
        Ok(())
    }

    #[test]
    fn sketch_frame_with_pressure_stays_within_160_px() -> R {
        let h = Harness::new()?;
        let base_map = h.base.0.clone().into_iter().collect();
        let modes = vec![ModeValues::new(
            &h.contract,
            &base_map,
            &Map::new(),
            "light",
        )];
        let part_spec = h.contract.parts.get("card").ok_or("card part")?;
        let var_of = |t: &TokenRef| match t.group() {
            RefGroup::Color => h
                .contract
                .token("color", t.name())
                .and_then(|s| CssVar::new(&s.css).ok()),
            RefGroup::Custom => CssVar::new(&format!("--x-{}", t.name())).ok(),
        };
        let value = json!({
            "sketch": {
                "kind": "box",
                "wobble": 3,
                "width": 3,
                "pressure": 1,
                "seeds": 1
            },
            "color": "{color.primary}"
        });
        let out = frame_css(&EffectCall {
            contract: &h.contract,
            pack_id: "p",
            scope: CompileScope::Root,
            part: "card",
            spec: part_spec,
            effect: "frame",
            value: &value,
            state: None,
            facet: None,
            selector: ":root[data-theme-pack=\"p\"] [data-part=\"card\"]",
            pseudo: ":root[data-theme-pack=\"p\"] [data-part=\"card\"]:not(:where(:has([data-protected])))",
            layer: None,
            carries_mark: false,
            var_of: &var_of,
            modes: &modes,
            vectors: None,
        });
        assert_eq!(out.pictures.len(), 1);
        let vb = assert_safe_svg(&out.pictures[0].svg)?;
        assert!(vb.width.to_f64() <= 160.0 && vb.height.to_f64() <= 160.0);
        Ok(())
    }

    #[test]
    fn marks_compile_all_kinds_when_seeds_pixel_grain_and_draw_in() -> R {
        let h = Harness::new()?;
        let theme = json!({
            "tokens": base_tokens(),
            "parts": {
                "nav-item": {
                    "base": {
                        "mark": {
                            "kind": "underline",
                            "color": "{color.primary}",
                            "when": "current",
                            "draw_in": true,
                            "seeds": 4,
                            "sketch": { "wobble": 1.0, "width": 2.5, "pressure": 0.7 }
                        }
                    }
                },
                "tab": {
                    "base": {
                        "mark": {
                            "kind": "double-underline",
                            "color": "{color.status-error}",
                            "when": "selected"
                        }
                    }
                },
                "badge": {
                    "base": {
                        "mark": {
                            "kind": "squiggle",
                            "color": "{color.status-error}",
                            "when": "danger"
                        }
                    }
                },
                "card": {
                    "base": {
                        "mark": {
                            "kind": "brush-ring",
                            "color": "{color.primary}",
                            "when": "attention",
                            "sketch": { "grain": "pixel", "cell": 2, "wobble": 1, "width": 2 }
                        }
                    }
                },
                "node-card": {
                    "base": {
                        "mark": {
                            "kind": "ring",
                            "color": "{color.status-running}",
                            "when": "running",
                            "draw_in": true
                        }
                    }
                },
                "row": {
                    "base": {
                        "mark": {
                            "kind": "arrow",
                            "color": "{color.primary}"
                        }
                    }
                }
            }
        });

        let compiled = h.compile(theme, None, &["light", "dark"], CompileScope::Root)?;
        assert_compiled_invariants(&compiled, CompileScope::Root)?;
        let css = &compiled.pack.stylesheet;

        assert!(css.contains("[data-state~=\"current\"]"));
        assert!(css.contains("[data-state~=\"selected\"]"));
        assert!(css.contains("[data-tone=\"danger\"]"));
        assert!(css.contains("[data-state~=\"attention\"]"));
        assert!(css.contains("[data-status=\"running\"]"));
        assert!(css.contains(":where(:nth-child(4n+2))::after"));
        assert!(css.contains(":where(:nth-child(4n+3))::after"));
        assert!(css.contains(":where(:nth-child(4n))::after"));
        assert!(css.contains("animation: pm-draw-in 200ms var(--ease-emphasized) 1 both;"));
        assert!(css.contains(":where([data-effects=reduced], [data-motion=reduced])"));
        assert!(css.contains("animation: none;"));
        assert!(css.contains("clip-path: none;"));
        assert!(compiled.generated.iter().any(|(_, b)| {
            std::str::from_utf8(b).is_ok_and(|s| s.contains("shape-rendering=\"crispEdges\""))
        }));
        assert_eq!(draw_in_keyframe().0, DRAW_IN_KEYFRAME_NAME);
        assert!(
            draw_in_keyframe()
                .1
                .contains("clip-path: inset(0 100% 0 0)")
        );
        Ok(())
    }

    #[test]
    fn corner_marks_double_rule_and_tape_compile_safely() -> R {
        let h = Harness::new()?;
        let theme = json!({
            "tokens": base_tokens(),
            "parts": {
                "panel": {
                    "base": {
                        "decoration": {
                            "before": {
                                "kind": "screw",
                                "corners": ["top-left", "top-right"],
                                "size": 10,
                                "inset": 6,
                                "color": "{color.border}"
                            },
                            "after": {
                                "kind": "bracket",
                                "corners": ["bottom-left", "bottom-right"],
                                "size": 12,
                                "inset": 4,
                                "color": "{color.primary}"
                            }
                        }
                    }
                },
                "card": {
                    "base": {
                        "decoration": {
                            "before": {
                                "kind": "cross",
                                "size": 8,
                                "inset": 8,
                                "color": "{color.primary}"
                            }
                        }
                    }
                },
                "page-header": {
                    "base": {
                        "decoration": {
                            "after": {
                                "kind": "double",
                                "color": "{color.border}"
                            }
                        }
                    }
                },
                "edge-label": {
                    "base": {
                        "tape": {
                            "color": "{custom.tape}",
                            "tilt": -0.7,
                            "edge": "torn"
                        }
                    }
                },
                "pill": {
                    "base": {
                        "tape": {
                            "color": "{custom.tape}",
                            "tilt": 1.2,
                            "edge": "straight"
                        }
                    }
                }
            }
        });

        let compiled = h.compile(theme, None, &["light", "dark"], CompileScope::Root)?;
        assert_compiled_invariants(&compiled, CompileScope::Root)?;
        let css = &compiled.pack.stylesheet;

        assert!(css.contains("background-position: left 6px top 6px, right 6px top 6px;"));
        assert!(css.contains("background-size: 10px 10px;"));
        assert!(css.contains("background-position: left 4px bottom 4px, right 4px bottom 4px;"));
        assert!(css.contains("background-size: 100% 7px;"));
        assert!(css.contains("transform: rotate(-0.7deg);"));
        assert!(css.contains("transform: rotate(1.2deg);"));
        assert!(css.contains("background-color: var(--x-tape);"));
        // Both tapes bleed past the text box at the sides, so no glyph sits half off them.
        assert_eq!(css.matches("inset: 0 -0.2em;").count(), 2);
        for part in ["panel", "card", "page-header", "edge-label", "pill"] {
            assert!(
                css.contains(&format!(":where([data-part=\"{part}\"])")),
                "expected isolation box for {part}"
            );
        }
        Ok(())
    }

    #[test]
    fn vector_tile_pattern_renders_repeatable_svg_and_handles_shift_and_modes() -> R {
        let h = Harness::new()?;
        let theme_map: Map<String, Value> = serde_json::from_value(json!({
            "tokens": base_tokens()
        }))?;
        let base_map: Map<String, Value> = h.base.0.clone().into_iter().collect();
        let modes = vec![
            ModeValues::new(&h.contract, &base_map, &theme_map, "light"),
            ModeValues::new(&h.contract, &base_map, &theme_map, "dark"),
        ];
        let part_spec = h.contract.parts.get("page").ok_or("page part")?;
        let vectors = sample_vectors();
        let var_of = |t: &TokenRef| match t.group() {
            RefGroup::Color => h
                .contract
                .token("color", t.name())
                .and_then(|s| CssVar::new(&s.css).ok()),
            RefGroup::Custom => CssVar::new(&format!("--x-{}", t.name())).ok(),
        };
        let value = json!({
            "kind": "vector",
            "vector": "cross_tile",
            "tile": 240,
            "color": "{color.primary}",
            "color_2": "{color.border}",
            "animate": "shift"
        });
        let out = frame_css(&EffectCall {
            contract: &h.contract,
            pack_id: "ink",
            scope: CompileScope::Root,
            part: "page",
            spec: part_spec,
            effect: "pattern",
            value: &value,
            state: None,
            facet: None,
            selector: ":root[data-theme-pack=\"ink\"] [data-part=\"page\"]",
            pseudo: ":root[data-theme-pack=\"ink\"] [data-part=\"page\"]:not(:where(:has([data-protected])))",
            layer: None,
            carries_mark: false,
            var_of: &var_of,
            modes: &modes,
            vectors: Some(&vectors),
        });
        assert_eq!(out.pictures.len(), 2);
        for pic in &out.pictures {
            assert_safe_svg(&pic.svg)?;
        }
        assert_eq!(out.rules.len(), 3);
        assert!(
            out.rules[0]
                .declarations
                .iter()
                .any(|(p, v)| p == "background-size" && v == "240px 240px")
        );
        assert!(
            out.rules[0]
                .declarations
                .iter()
                .any(|(p, v)| p == "background-repeat" && v == "repeat")
        );
        assert!(
            out.rules[0]
                .declarations
                .iter()
                .any(|(p, v)| p == "background-color" && v == "var(--border)")
        );
        assert!(out.rules[1].selector.contains(":where(.dark)"));
        assert!(
            out.rules[2]
                .selector
                .contains(":where([data-effects=reduced], [data-motion=reduced])")
        );
        assert!(
            out.rules[2]
                .declarations
                .iter()
                .any(|(p, v)| p == "animation" && v == "none")
        );
        Ok(())
    }

    #[test]
    fn false_overrides_and_missing_flags_behave_safely() -> R {
        let h = Harness::new()?;
        let base_map: Map<String, Value> = h.base.0.clone().into_iter().collect();
        let modes = vec![ModeValues::new(
            &h.contract,
            &base_map,
            &Map::new(),
            "light",
        )];
        let var_of = |t: &TokenRef| match t.group() {
            RefGroup::Color => h
                .contract
                .token("color", t.name())
                .and_then(|s| CssVar::new(&s.css).ok()),
            RefGroup::Custom => CssVar::new(&format!("--x-{}", t.name())).ok(),
        };

        let tooltip = h.contract.parts.get("tooltip").ok_or("tooltip")?;
        let mark_val = json!({ "kind": "underline", "color": "{color.primary}" });
        let out = frame_css(&EffectCall {
            contract: &h.contract,
            pack_id: "p",
            scope: CompileScope::Root,
            part: "tooltip",
            spec: tooltip,
            effect: "mark",
            value: &mark_val,
            state: None,
            facet: None,
            selector: ":root[data-theme-pack=\"p\"] [data-part=\"tooltip\"]",
            pseudo: ":root[data-theme-pack=\"p\"] [data-part=\"tooltip\"]:not(:where(:has([data-protected])))",
            layer: None,
            carries_mark: false,
            var_of: &var_of,
            modes: &modes,
            vectors: None,
        });
        assert!(out.rules.is_empty() && out.pictures.is_empty());

        let card = h.contract.parts.get("card").ok_or("card")?;
        let pill = h.contract.parts.get("pill").ok_or("pill")?;
        let off = Value::Bool(false);
        for (part, spec, effect, prop, want) in [
            ("card", card, "frame", "border-image-source", "none"),
            ("card", card, "mark", "content", "none"),
            ("pill", pill, "tape", "content", "none"),
        ] {
            let out = frame_css(&EffectCall {
                contract: &h.contract,
                pack_id: "p",
                scope: CompileScope::Root,
                part,
                spec,
                effect,
                value: &off,
                state: None,
                facet: None,
                selector: ":root[data-theme-pack=\"p\"] [data-part=\"x\"]",
                pseudo: ":root[data-theme-pack=\"p\"] [data-part=\"x\"]:not(:where(:has([data-protected])))",
                layer: None,
                carries_mark: false,
                var_of: &var_of,
                modes: &modes,
                vectors: None,
            });
            assert_eq!(out.rules.len(), 1, "{effect}");
            assert_eq!(
                out.rules[0].declarations,
                vec![(prop.to_owned(), want.to_owned())],
                "{effect}"
            );
        }
        Ok(())
    }

    #[test]
    fn golden_generated_svgs_are_deterministic() -> R {
        let h = Harness::new()?;
        let theme_map: Map<String, Value> = serde_json::from_value(json!({
            "tokens": golden_tokens()
        }))?;
        let base_map: Map<String, Value> = h.base.0.clone().into_iter().collect();
        let mv = ModeValues::new(&h.contract, &base_map, &theme_map, "light");
        let primary = mv.token_color("primary").ok_or("primary")?;
        let border = mv.token_color("border").ok_or("border")?;
        let vectors = sample_vectors();

        let vec_frame = render_vector_svg(&vectors, "ink_frame", &mv, &border).ok_or("vec")?;
        let vec_tile = render_vector_svg(&vectors, "cross_tile", &mv, &primary).ok_or("tile")?;
        let screw = corner_mark_svg("screw", Corner::TopLeft, &border).ok_or("screw")?;
        let cross = corner_mark_svg("cross", Corner::TopLeft, &primary).ok_or("cross")?;
        let bracket = corner_mark_svg("bracket", Corner::BottomRight, &primary).ok_or("bracket")?;
        let double = double_rule_svg(&border).ok_or("double")?;
        let torn = render_torn_tape_svg("edge-label", &primary).ok_or("torn")?;

        let cases: [(&str, &str, &str); 6] = [
            (
                "vector_frame",
                &vec_frame,
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"64\" height=\"64\" viewBox=\"0 0 64 64\"><path d=\"M2 2 H62 V62 H2 Z\" fill=\"none\" stroke=\"#5b646f\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/><path d=\"M6 6 L12 6 M52 58 L58 58\" fill=\"none\" stroke=\"#161616\" stroke-width=\"1\" stroke-opacity=\"0.5\" stroke-dasharray=\"2 2\"/></svg>",
            ),
            (
                "vector_tile",
                &vec_tile,
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\"><path d=\"M12 8 V16 M8 12 H16\" fill=\"none\" stroke=\"#1a83db\" stroke-width=\"1.2\" stroke-linecap=\"round\"/></svg>",
            ),
            (
                "corner_screw",
                &screw,
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"><path d=\"M8 1 A7 7 0 1 1 8 15 A7 7 0 1 1 8 1 Z\" fill=\"#5b646f\" fill-opacity=\"0.16\" stroke=\"#5b646f\" stroke-width=\"1.2\"/><path d=\"M4.5 11.5 L11.5 4.5\" fill=\"none\" stroke=\"#5b646f\" stroke-width=\"1.5\" stroke-linecap=\"round\"/></svg>",
            ),
            (
                "corner_cross",
                &cross,
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"><path d=\"M8 1.5 V14.5 M1.5 8 H14.5\" fill=\"none\" stroke=\"#1a83db\" stroke-width=\"1.5\" stroke-linecap=\"round\"/></svg>",
            ),
            (
                "corner_bracket_br",
                &bracket,
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"><path d=\"M14.5 5 V14.5 H5\" fill=\"none\" stroke=\"#1a83db\" stroke-width=\"1.5\" stroke-linecap=\"square\" stroke-linejoin=\"miter\"/></svg>",
            ),
            (
                "double_rule",
                &double,
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"7\" viewBox=\"0 0 100 7\" preserveAspectRatio=\"none\"><path d=\"M0 0 H100 V4 H0 Z\" fill=\"#5b646f\"/><path d=\"M0 6 H100 V7 H0 Z\" fill=\"#5b646f\"/></svg>",
            ),
        ];

        for (label, got, want) in cases {
            assert_safe_svg(got)?;
            assert_eq!(got, want, "golden mismatch for {label}");
        }
        assert_safe_svg(&torn)?;
        assert_eq!(
            torn,
            render_torn_tape_svg("edge-label", &primary).ok_or("torn2")?
        );
        assert!(torn.ends_with(" Z\" fill=\"#1a83db\"/></svg>"));
        Ok(())
    }

    #[test]
    fn all_mark_kinds_succeed_at_max_bounds_for_hand_and_pixel_grain() -> R {
        let h = Harness::new()?;
        let base_map: Map<String, Value> = h.base.0.clone().into_iter().collect();
        let modes = vec![ModeValues::new(
            &h.contract,
            &base_map,
            &Map::new(),
            "light",
        )];
        let card = h.contract.parts.get("card").ok_or("card")?;
        let var_of = |t: &TokenRef| match t.group() {
            RefGroup::Color => h
                .contract
                .token("color", t.name())
                .and_then(|s| CssVar::new(&s.css).ok()),
            RefGroup::Custom => CssVar::new(&format!("--x-{}", t.name())).ok(),
        };
        let kinds = [
            "underline",
            "double-underline",
            "squiggle",
            "ring",
            "brush-ring",
            "arrow",
        ];
        for kind in kinds {
            for sketch_obj in [
                json!({ "wobble": 3, "width": 3, "pressure": 1, "grain": "hand" }),
                json!({ "wobble": 3, "width": 3, "pressure": 1, "grain": "pixel", "cell": 1 }),
            ] {
                let val = json!({
                    "kind": kind,
                    "color": "{color.primary}",
                    "sketch": sketch_obj,
                    "draw_in": true,
                    "seeds": 2
                });
                let out = frame_css(&EffectCall {
                    contract: &h.contract,
                    pack_id: "maxpack",
                    scope: CompileScope::Root,
                    part: "card",
                    spec: card,
                    effect: "mark",
                    value: &val,
                    state: None,
                    facet: None,
                    selector: ":root[data-theme-pack=\"maxpack\"] [data-part=\"card\"]",
                    pseudo: ":root[data-theme-pack=\"maxpack\"] [data-part=\"card\"]:not(:where(:has([data-protected])))",
                    layer: None,
                    carries_mark: true,
                    var_of: &var_of,
                    modes: &modes,
                    vectors: None,
                });
                assert_eq!(out.pictures.len(), 2, "{kind} {sketch_obj}");
                for pic in &out.pictures {
                    assert_safe_svg(&pic.svg)?;
                }
                assert!(out.isolate);
            }
        }
        Ok(())
    }

    #[test]
    fn single_mode_and_preview_scopes_emit_valid_selectors_and_data_urls() -> R {
        let h = Harness::new()?;
        let theme = json!({
            "tokens": base_tokens(),
            "parts": {
                "nav-item": {
                    "base": {
                        "mark": {
                            "kind": "underline",
                            "color": "{color.primary}",
                            "when": "current",
                            "draw_in": true,
                            "seeds": 2
                        }
                    }
                },
                "edge-label": {
                    "base": {
                        "tape": { "color": "{custom.tape}", "edge": "torn", "tilt": -1 }
                    }
                },
                "page-header": {
                    "base": {
                        "decoration": {
                            "before": { "kind": "screw", "color": "{color.border}" },
                            "after": { "kind": "double", "color": "{color.border}" }
                        }
                    }
                }
            }
        });

        let single = h.compile(theme.clone(), None, &["dark"], CompileScope::Root)?;
        assert_compiled_invariants(&single, CompileScope::Root)?;
        assert!(
            !single.pack.stylesheet.contains(":where(.dark)"),
            "single-mode pack should not emit dark overrides"
        );

        let preview = h.compile(theme, None, &["light", "dark"], CompileScope::Preview)?;
        assert_compiled_invariants(&preview, CompileScope::Preview)?;
        assert!(
            preview
                .pack
                .stylesheet
                .contains("[data-theme-preview=\"frames_test\"]:where(.dark)")
        );
        assert!(preview.pack.stylesheet.contains(
            ":root:where([data-effects=reduced], [data-motion=reduced]) [data-theme-preview=\"frames_test\"]"
        ));
        Ok(())
    }

    #[test]
    fn svg_structural_checker_rejects_non_path_and_external_constructs() {
        let hostile = [
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\" viewBox=\"0 0 10 10\"><script>alert(1)</script></svg>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\" viewBox=\"0 0 10 10\"><text x=\"0\" y=\"5\">hi</text></svg>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\" viewBox=\"0 0 10 10\"><a href=\"https://x.test\"><path d=\"M0 0 L5 5\" fill=\"#000000\"/></a></svg>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\" viewBox=\"0 0 10 10\"><style>path{fill:red}</style><path d=\"M0 0 L5 5\" fill=\"#000000\"/></svg>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\" viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\" fill=\"#000000\"/></svg>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\" viewBox=\"0 0 10 10\"><path d=\"M0 0 L5 5\" fill=\"currentColor\"/></svg>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\" viewBox=\"0 0 10 10\"><path d=\"M0 0 L5 5\" fill=\"var(--primary)\"/></svg>",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\" viewBox=\"0 0 10 10\"><path d=\"M0 0 L50 50\" fill=\"#000000\"/></svg>",
        ];
        for bad in hostile {
            assert!(assert_safe_svg(bad).is_err(), "should have rejected: {bad}");
        }
    }
}

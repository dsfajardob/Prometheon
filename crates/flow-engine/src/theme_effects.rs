//! Plain CSS effects (EPC-025, ENGINE-05; build plan §B.2): `pattern` (8 gradient kinds +
//! `animate: "shift"`), `glass` (blur/saturate, un-nesting, `[data-glass="off"]`,
//! `[data-effects="reduced"]`, `prefers-reduced-transparency`), `glow` (box-shadow on surfaces,
//! drop-shadow on glyphs, off when reduced), `corner` (bevel `clip-path`, unclipped on
//! `:focus-visible`), `marker` (`underline`/`block`), `lift`, `tilt`, `leader` (`kv-row::after`),
//! and `animation` (host keyframes + one reduced-motion block). Every value is re-parsed via
//! `theme_values` so no author text reaches CSS; ineligible parts are reported in `skipped`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::theme_compile::{CompileScope, EffectCall, EffectOutput, Keyframe, MediaRule, Rule};
use crate::theme_contract::FieldSpec;
use crate::theme_values::{
    Bounds, Color, CssVar, Decimal, Length, LengthUnit, RefGroup, Time, TokenRef, number_from_json,
};

const REDUCED_MOTION: &str = "prefers-reduced-motion: reduce";
const REDUCED_TRANSPARENCY: &str = "prefers-reduced-transparency: reduce";

const KEYFRAMES: &[(&str, &str, &str)] = &[
    (
        "pulse",
        "pm-pulse",
        "  0%, 100% {\n    opacity: 1;\n  }\n  50% {\n    opacity: 0.55;\n  }\n",
    ),
    (
        "shimmer",
        "pm-shimmer",
        "  0% {\n    background-position: -200% 0;\n  }\n  100% {\n    background-position: 200% 0;\n  }\n",
    ),
    (
        "scan",
        "pm-scan",
        "  0% {\n    background-position: 0 -100%;\n  }\n  100% {\n    background-position: 0 200%;\n  }\n",
    ),
    (
        "spin",
        "pm-spin",
        "  from {\n    transform: rotate(0deg);\n  }\n  to {\n    transform: rotate(360deg);\n  }\n",
    ),
    (
        "breathe",
        "pm-breathe",
        "  0%, 100% {\n    opacity: 0.7;\n  }\n  50% {\n    opacity: 1;\n  }\n",
    ),
    (
        "shift",
        "pm-shift",
        "  from {\n    background-position: 0 0;\n  }\n  to {\n    background-position: var(--pm-shift, 32px) 0;\n  }\n",
    ),
    (
        "blink",
        "pm-blink",
        "  0%, 49% {\n    opacity: 1;\n  }\n  50%, 100% {\n    opacity: 0;\n  }\n",
    ),
    (
        "draw-in",
        "pm-draw-in",
        "  from {\n    clip-path: inset(0 100% 0 0);\n  }\n  to {\n    clip-path: inset(0 0 0 0);\n  }\n",
    ),
];

type Res = Result<EffectOutput, &'static str>;

/// The rules, media rules, keyframes and skip notes of one plain-CSS effect (`call.effect`).
#[must_use]
pub fn effect_css(call: &EffectCall<'_>) -> EffectOutput {
    let handler: fn(&EffectCall<'_>) -> Res = match call.effect {
        "pattern" => pattern,
        "glass" => glass,
        "glow" => glow,
        "corner" => corner,
        "marker" => marker,
        "lift" => lift,
        "tilt" => tilt,
        "leader" => leader,
        "animation" => animation,
        _ => return EffectOutput::default(),
    };
    match check_eligibility(call).and_then(|()| handler(call)) {
        Ok(out) => out,
        Err(reason) => EffectOutput {
            skipped: vec![format!(
                "theme.json#/parts/{}/{}: {reason}",
                call.part, call.effect
            )],
            ..EffectOutput::default()
        },
    }
}

fn rule_of(selector: impl Into<String>, decls: &[(&str, &str)]) -> Rule {
    let mut r = Rule::new(selector);
    for &(p, v) in decls {
        r.set(p, v);
    }
    r
}

fn single(selector: impl Into<String>, decls: &[(&str, &str)]) -> EffectOutput {
    EffectOutput {
        rules: vec![rule_of(selector, decls)],
        ..EffectOutput::default()
    }
}

fn check_eligibility(call: &EffectCall<'_>) -> Result<(), &'static str> {
    if call.layer.is_some() && matches!(call.effect, "pattern" | "animation") {
        return call
            .spec
            .flags
            .contains("decorable")
            .then_some(())
            .ok_or("lacks decorable flag");
    }
    let effect = call
        .contract
        .effects
        .get(call.effect)
        .ok_or("unknown effect")?;
    if effect.never.iter().any(|p| p == call.part) {
        return Err("this part never takes this effect");
    }
    if !effect.parts.is_empty() && !effect.parts.iter().any(|p| p == call.part) {
        return Err("only contract-named parts take this effect");
    }
    let or_parts = call
        .contract
        .raw
        .pointer(&format!("/effects/{}/or_state_parts", call.effect))
        .and_then(Value::as_array);
    let opened = effect
        .or_state
        .as_deref()
        .is_some_and(|s| call.state == Some(s))
        && or_parts.is_none_or(|ps| ps.iter().any(|p| p.as_str() == Some(call.part)));
    if !call.spec.flags.contains(&effect.flag) && !opened {
        return Err("the part lacks the flag for this effect");
    }
    if !effect.states.is_empty()
        && !call
            .state
            .is_some_and(|s| effect.states.iter().any(|a| a == s))
    {
        return Err("effect not allowed in this state");
    }
    if let Some(only) = call.spec.only.get(call.effect)
        && !in_place(only, call.state, call.facet)
    {
        return Err("effect not allowed in this place");
    }
    Ok(())
}

fn in_place(
    only: &BTreeMap<String, Vec<String>>,
    state: Option<&str>,
    facet: Option<(&str, &str)>,
) -> bool {
    only.iter().any(|(dim, vals)| {
        if dim == "state" {
            state.is_some_and(|s| vals.iter().any(|v| v == s))
        } else {
            facet.is_some_and(|(d, v)| d == dim && vals.iter().any(|x| x == v))
        }
    })
}

fn is_name(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= 64
        && t.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn scope_root(call: &EffectCall<'_>) -> String {
    match call.scope {
        CompileScope::Root => format!(":root[data-theme-pack=\"{}\"]", call.pack_id),
        CompileScope::Preview => format!("[data-theme-preview=\"{}\"]", call.pack_id),
        CompileScope::Builtin => ":root".to_owned(),
    }
}

fn tail_of<'a>(call: &'a EffectCall<'a>, root: &str) -> Option<&'a str> {
    call.selector
        .strip_prefix(root)
        .and_then(|r| r.strip_prefix(' '))
}

fn reduced_selector(call: &EffectCall<'_>) -> String {
    let attr = if is_name(&call.contract.effects_attribute) {
        call.contract.effects_attribute.as_str()
    } else {
        "data-effects"
    };
    let root = scope_root(call);
    match (call.scope, tail_of(call, &root)) {
        (CompileScope::Root | CompileScope::Builtin, Some(tail)) => {
            format!("{root}:where([{attr}=\"reduced\"]) {tail}")
        }
        (CompileScope::Preview, Some(tail)) => {
            format!(":where([{attr}=\"reduced\"]) {root} {tail}")
        }
        (_, None) => format!(":where([{attr}=\"reduced\"]) {}", call.selector),
    }
}

fn bounds_of(s: &FieldSpec) -> Bounds {
    Bounds::new(
        s.min.unwrap_or(f64::NEG_INFINITY),
        s.max.unwrap_or(f64::INFINITY),
    )
}

fn custom_var(call: &EffectCall<'_>, v: &Value) -> Option<String> {
    let token = TokenRef::parse(v.as_str().filter(|t| t.trim_start().starts_with('{'))?).ok()?;
    (token.group() == RefGroup::Custom)
        .then(|| (call.var_of)(&token).map(|var| format!("var({var})")))?
}

enum Scalar {
    Lit(Decimal),
    Var(String),
}

impl Scalar {
    fn px(&self) -> String {
        match self {
            Self::Lit(d) => format!("{d}px"),
            Self::Var(v) => v.clone(),
        }
    }
    fn half_px(&self) -> String {
        match self {
            Self::Lit(d) => Decimal::from_f64(d.to_f64() / 2.0)
                .map_or_else(|_| format!("{d}px"), |h| format!("{h}px")),
            Self::Var(v) => format!("calc({v} / 2)"),
        }
    }
    fn num(&self) -> String {
        match self {
            Self::Lit(d) => d.to_string(),
            Self::Var(v) => v.clone(),
        }
    }
    fn deg(&self) -> String {
        match self {
            Self::Lit(d) => format!("{d}deg"),
            Self::Var(v) => format!("calc({v} * 1deg)"),
        }
    }
    fn is(&self, expected: Decimal) -> bool {
        matches!(self, Self::Lit(d) if *d == expected)
    }
}

fn read_scalar(
    call: &EffectCall<'_>,
    map: &Map<String, Value>,
    key: &str,
    default: f64,
    fallback: Bounds,
    px: bool,
) -> Option<Scalar> {
    let b = call
        .contract
        .effects
        .get(call.effect)
        .and_then(|e| e.value.fields.get(key))
        .map_or(fallback, bounds_of);
    match map.get(key) {
        None => Decimal::from_f64(default).ok().map(Scalar::Lit),
        Some(v) => custom_var(call, v).map(Scalar::Var).or_else(|| {
            if px {
                Length::from_json(v, LengthUnit::Px, b)
                    .ok()
                    .map(|l| Scalar::Lit(l.value))
            } else {
                number_from_json(v, b).ok().map(Scalar::Lit)
            }
        }),
    }
}

fn token_color(call: &EffectCall<'_>, v: &Value) -> Option<String> {
    match Color::parse(v.as_str()?).ok()? {
        c @ Color::Ref { .. } => c.to_css(call.var_of).ok(),
        Color::Oklch(_) => None,
    }
}

fn token_color_strength(call: &EffectCall<'_>, v: &Value, strength: &Scalar) -> Option<String> {
    let Color::Ref { token, alpha } = Color::parse(v.as_str()?).ok()? else {
        return None;
    };
    match strength {
        Scalar::Lit(s) => {
            let a = (alpha.map_or(1.0, Decimal::to_f64) * s.to_f64()).clamp(0.0, 1.0);
            let alpha = ((a - 1.0).abs() >= 1e-6)
                .then(|| Decimal::from_f64(a).ok())
                .flatten();
            Color::Ref { token, alpha }.to_css(call.var_of).ok()
        }
        Scalar::Var(var) => Some(format!(
            "color-mix(in oklab, {} calc({var} * 100%), transparent)",
            Color::Ref { token, alpha }.to_css(call.var_of).ok()?
        )),
    }
}

fn keyframe_for(name: &str) -> Option<Keyframe> {
    KEYFRAMES
        .iter()
        .find(|(k, _, _)| *k == name)
        .map(|(_, kf, body)| Keyframe {
            name: (*kf).to_owned(),
            body: (*body).to_owned(),
        })
}

fn stop_motion(call: &EffectCall<'_>, out: &mut EffectOutput) {
    out.rules
        .push(rule_of(reduced_selector(call), &[("animation", "none")]));
    out.media_rules.push(MediaRule {
        query: REDUCED_MOTION.to_owned(),
        rule: rule_of(call.selector, &[("animation", "none")]),
    });
}

fn pattern(call: &EffectCall<'_>) -> Res {
    if call.value == &Value::Bool(false) {
        return Ok(single(call.selector, &[("background-image", "none")]));
    }
    let map = call.value.as_object().ok_or("pattern is not an object")?;
    let kind = map
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("pattern lacks kind")?;
    if kind == "vector" {
        return Ok(EffectOutput::default());
    }
    let c1 = map
        .get("color")
        .and_then(|v| token_color(call, v))
        .ok_or("pattern color does not resolve")?;
    let c2 = match map.get("color_2") {
        Some(v) => Some(token_color(call, v).ok_or("pattern color_2 does not resolve")?),
        None => None,
    };
    let size = read_scalar(call, map, "size", 8.0, Bounds::new(2.0, 48.0), true)
        .ok_or("pattern size out of bounds")?;
    let angle = read_scalar(call, map, "angle", 45.0, Bounds::new(0.0, 180.0), false)
        .ok_or("pattern angle out of bounds")?;
    let (s, half, ang, bg) = (
        size.px(),
        size.half_px(),
        angle.deg(),
        c2.as_deref().unwrap_or("transparent"),
    );
    let (image, tiled, needs_bg) = match kind {
        "dots" => (
            format!("radial-gradient(circle, {c1} 1px, transparent 1.25px)"),
            true,
            true,
        ),
        "grid" => (
            format!(
                "linear-gradient(to right, {c1} 1px, transparent 1px), linear-gradient(to bottom, {c1} 1px, transparent 1px)"
            ),
            true,
            true,
        ),
        "lines" => (
            format!("repeating-linear-gradient({ang}, {c1} 0 1px, transparent 1px {s})"),
            false,
            true,
        ),
        "weave" => (
            format!(
                "repeating-linear-gradient(45deg, {c1} 0 1px, transparent 1px {s}), repeating-linear-gradient(-45deg, {c1} 0 1px, transparent 1px {s})"
            ),
            false,
            true,
        ),
        "hatch" => {
            let w = if matches!(&size, Scalar::Lit(d) if d.to_f64() < 3.0) {
                "1px"
            } else {
                "1.5px"
            };
            (
                format!("repeating-linear-gradient({ang}, {c1} 0 {w}, transparent {w} {s})"),
                false,
                true,
            )
        }
        "checker" => (
            format!("conic-gradient({c1} 25%, {bg} 0 50%, {c1} 0 75%, {bg} 0)"),
            true,
            false,
        ),
        "dither" => match map.get("level").map_or(Ok(50_u64), |v| {
            v.as_u64()
                .or_else(|| {
                    v.as_f64()
                        .filter(|n| n.fract() == 0.0 && *n >= 0.0)
                        .map(|n| n as u64)
                })
                .filter(|l| matches!(l, 25 | 50 | 75 | 100))
                .ok_or("dither level invalid")
        })? {
            25 => (
                format!("conic-gradient(from 270deg at {half} {half}, {c1} 90deg, {bg} 0)"),
                true,
                false,
            ),
            50 => (
                format!("conic-gradient({c1} 25%, {bg} 0 50%, {c1} 0 75%, {bg} 0)"),
                true,
                false,
            ),
            75 => (
                format!("conic-gradient(from 270deg at {half} {half}, {bg} 90deg, {c1} 0)"),
                true,
                false,
            ),
            _ => (format!("linear-gradient({c1}, {c1})"), false, false),
        },
        "stripes" => (
            format!("repeating-linear-gradient({ang}, {c1} 0 {half}, {bg} {half} {s})"),
            false,
            false,
        ),
        _ => return Err("unknown pattern kind"),
    };
    let mut rule = Rule::new(call.selector);
    rule.set("background-image", image);
    if tiled {
        rule.set("background-size", format!("{s} {s}"));
    }
    if needs_bg && let Some(c2) = c2 {
        rule.set("background-color", c2);
    }
    let mut out = EffectOutput::default();
    if map.get("animate").and_then(Value::as_str) == Some("shift") {
        rule.set("--pm-shift", s);
        rule.set("animation", "pm-shift 1000ms linear infinite");
        out.rules.push(rule);
        out.keyframes.extend(keyframe_for("shift"));
        stop_motion(call, &mut out);
    } else {
        out.rules.push(rule);
    }
    Ok(out)
}

fn glass(call: &EffectCall<'_>) -> Res {
    if call.value == &Value::Bool(false) {
        return Ok(single(
            call.selector,
            &[
                ("-webkit-backdrop-filter", "none"),
                ("backdrop-filter", "none"),
            ],
        ));
    }
    let map = call.value.as_object().ok_or("glass is not an object")?;
    let fill = map
        .get("fill")
        .and_then(|v| token_color(call, v))
        .ok_or("glass fill does not resolve")?;
    let fallback = map
        .get("fallback")
        .and_then(|v| token_color(call, v))
        .ok_or("glass fallback does not resolve")?;
    let blur = read_scalar(call, map, "blur", 12.0, Bounds::new(0.0, 40.0), true)
        .ok_or("glass blur out of bounds")?;
    let sat = read_scalar(call, map, "saturate", 1.0, Bounds::new(1.0, 1.6), false)
        .ok_or("glass saturate out of bounds")?;
    let filter = if sat.is(Decimal::ONE) {
        format!("blur({})", blur.px())
    } else {
        format!("blur({}) saturate({})", blur.px(), sat.num())
    };
    let flat = |sel: String| {
        rule_of(
            sel,
            &[
                ("background-color", &fallback),
                ("-webkit-backdrop-filter", "none"),
                ("backdrop-filter", "none"),
            ],
        )
    };

    let mut out = EffectOutput::default();
    out.rules.push(rule_of(
        call.selector,
        &[
            ("background-color", &fill),
            ("-webkit-backdrop-filter", &filter),
            ("backdrop-filter", &filter),
        ],
    ));
    let never = call
        .contract
        .effects
        .get("glass")
        .map_or(&[][..], |e| e.never.as_slice());
    let parts: Vec<String> = call
        .contract
        .parts
        .iter()
        .filter(|(p, s)| s.flags.contains("glass") && !never.iter().any(|n| n == *p) && is_name(p))
        .map(|(p, _)| format!("[data-part=\"{p}\"]"))
        .collect();
    if !parts.is_empty() {
        let ancestors = format!(":where({})", parts.join(", "));
        let root = scope_root(call);
        let nested = match tail_of(call, &root) {
            Some(tail) => format!("{root} {ancestors} {tail}"),
            None => format!("{ancestors} {}", call.selector),
        };
        out.rules.push(flat(nested));
    }
    out.rules.push(flat(format!(
        "{}:where([data-glass=\"off\"])",
        call.selector
    )));
    out.rules.push(flat(reduced_selector(call)));
    out.media_rules.push(MediaRule {
        query: REDUCED_TRANSPARENCY.to_owned(),
        rule: flat(call.selector.to_owned()),
    });
    Ok(out)
}

fn glow(call: &EffectCall<'_>) -> Res {
    let glyph = !call.spec.flags.contains("surface") || call.part == "status-glyph";
    let prop = if glyph { "filter" } else { "box-shadow" };
    if call.value == &Value::Bool(false) {
        return Ok(single(call.selector, &[(prop, "none")]));
    }
    let map = call.value.as_object().ok_or("glow is not an object")?;
    let radius = read_scalar(call, map, "radius", 8.0, Bounds::new(0.0, 16.0), true)
        .ok_or("glow radius out of bounds")?;
    let strength = read_scalar(call, map, "strength", 0.5, Bounds::new(0.0, 1.0), false)
        .ok_or("glow strength out of bounds")?;
    let color = map
        .get("color")
        .and_then(|v| token_color_strength(call, v, &strength))
        .ok_or("glow color does not resolve")?;
    if radius.is(Decimal::ZERO) || strength.is(Decimal::ZERO) {
        return Ok(single(call.selector, &[(prop, "none")]));
    }
    let val = if glyph {
        format!("drop-shadow(0 0 {} {color})", radius.px())
    } else {
        format!("0 0 {} 0 {color}", radius.px())
    };
    Ok(EffectOutput {
        rules: vec![
            rule_of(call.selector, &[(prop, &val)]),
            rule_of(reduced_selector(call), &[(prop, "none")]),
        ],
        ..EffectOutput::default()
    })
}

fn corner(call: &EffectCall<'_>) -> Res {
    if call.value == &Value::Bool(false) {
        return Ok(single(call.selector, &[("clip-path", "none")]));
    }
    let bevel = call
        .value
        .as_object()
        .and_then(|m| m.get("bevel"))
        .ok_or("corner lacks bevel")?;
    let bounds = call
        .contract
        .effects
        .get("corner")
        .and_then(|e| e.value.fields.get("bevel"))
        .map_or(Bounds::new(0.0, 12.0), bounds_of);
    let one = |v: &Value| {
        Length::from_json(v, LengthUnit::Px, bounds)
            .map(|l| l.value)
            .map_err(|_| "corner bevel out of bounds")
    };
    let [tl, tr, br, bl] = match bevel {
        Value::Array(a) if a.len() == 4 => [one(&a[0])?, one(&a[1])?, one(&a[2])?, one(&a[3])?],
        Value::Array(_) => return Err("corner bevel has wrong length"),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
            [one(bevel)?; 4]
        }
    };
    if [tl, tr, br, bl].iter().all(|c| *c == Decimal::ZERO) {
        return Ok(single(call.selector, &[("clip-path", "none")]));
    }
    let mut pts = Vec::with_capacity(8);
    pts.push(if tl == Decimal::ZERO {
        "0 0".to_owned()
    } else {
        format!("{tl}px 0")
    });
    if tr == Decimal::ZERO {
        pts.push("100% 0".to_owned());
    } else {
        pts.extend([format!("calc(100% - {tr}px) 0"), format!("100% {tr}px")]);
    }
    if br == Decimal::ZERO {
        pts.push("100% 100%".to_owned());
    } else {
        pts.extend([
            format!("100% calc(100% - {br}px)"),
            format!("calc(100% - {br}px) 100%"),
        ]);
    }
    if bl == Decimal::ZERO {
        pts.push("0 100%".to_owned());
    } else {
        pts.extend([format!("{bl}px 100%"), format!("0 calc(100% - {bl}px)")]);
    }
    if tl != Decimal::ZERO {
        pts.push(format!("0 {tl}px"));
    }
    let poly = format!("polygon({})", pts.join(", "));
    Ok(EffectOutput {
        rules: vec![
            rule_of(call.selector, &[("clip-path", &poly)]),
            rule_of(
                format!("{}:where(:focus-visible)", call.selector),
                &[("clip-path", "none")],
            ),
        ],
        ..EffectOutput::default()
    })
}

fn marker(call: &EffectCall<'_>) -> Res {
    if call.value == &Value::Bool(false) {
        return Ok(single(call.selector, &[("background-image", "none")]));
    }
    let map = call.value.as_object().ok_or("marker is not an object")?;
    let kind = map
        .get("kind")
        .and_then(Value::as_str)
        .ok_or("marker lacks kind")?;
    let color = map
        .get("color")
        .and_then(|v| token_color(call, v))
        .ok_or("marker color does not resolve")?;
    let cover = read_scalar(call, map, "cover", 1.0, Bounds::new(0.2, 1.0), false)
        .ok_or("marker cover out of bounds")?;
    match kind {
        "underline" => {
            let width = match &cover {
                Scalar::Lit(d) => Decimal::from_f64(d.to_f64() * 100.0)
                    .map_or_else(|_| "100%".to_owned(), |p| format!("{p}%")),
                Scalar::Var(v) => format!("calc({v} * 100%)"),
            };
            let (img, size) = (
                format!("linear-gradient({color}, {color})"),
                format!("{width} 3px"),
            );
            Ok(single(
                call.selector,
                &[
                    ("background-image", &img),
                    ("background-repeat", "no-repeat"),
                    ("background-size", &size),
                    ("background-position", "left bottom"),
                ],
            ))
        }
        "block" => {
            let img = match &cover {
                Scalar::Lit(d) if *d == Decimal::ONE => {
                    format!("linear-gradient({color}, {color})")
                }
                Scalar::Lit(d) => Decimal::from_f64((1.0 - d.to_f64()) * 100.0).map_or_else(
                    |_| format!("linear-gradient({color}, {color})"),
                    |s| format!("linear-gradient(to bottom, transparent {s}%, {color} {s}%)"),
                ),
                Scalar::Var(v) => format!(
                    "linear-gradient(to bottom, transparent calc((1 - {v}) * 100%), {color} calc((1 - {v}) * 100%))"
                ),
            };
            Ok(single(
                call.selector,
                &[
                    ("background-image", &img),
                    ("background-repeat", "no-repeat"),
                    ("box-decoration-break", "clone"),
                ],
            ))
        }
        _ => Err("marker kind is not underline or block"),
    }
}

fn lift(call: &EffectCall<'_>) -> Res {
    if call.value == &Value::Bool(false) {
        return Ok(single(
            call.selector,
            &[("transform", "none"), ("filter", "none")],
        ));
    }
    let map = call.value.as_object().ok_or("lift is not an object")?;
    let translate = read_scalar(call, map, "translate", 0.0, Bounds::new(-2.0, 2.0), true)
        .ok_or("lift translate out of bounds")?;
    let brightness = read_scalar(call, map, "brightness", 1.0, Bounds::new(0.9, 1.15), false)
        .ok_or("lift brightness out of bounds")?;
    let scale = read_scalar(call, map, "scale", 1.0, Bounds::new(0.96, 1.04), false)
        .ok_or("lift scale out of bounds")?;
    let mut rule = Rule::new(call.selector);
    let mut parts = Vec::new();
    if !translate.is(Decimal::ZERO) {
        parts.push(format!("translateY({})", translate.px()));
    }
    if !scale.is(Decimal::ONE) {
        parts.push(format!("scale({})", scale.num()));
    }
    if !parts.is_empty() {
        rule.set("transform", parts.join(" "));
    } else if map.contains_key("translate") || map.contains_key("scale") {
        rule.set("transform", "none");
    }
    if !brightness.is(Decimal::ONE) {
        rule.set("filter", format!("brightness({})", brightness.num()));
    } else if map.contains_key("brightness") {
        rule.set("filter", "none");
    }
    Ok(EffectOutput {
        rules: vec![rule],
        ..EffectOutput::default()
    })
}

fn tilt(call: &EffectCall<'_>) -> Res {
    if call.value == &Value::Bool(false) {
        return Ok(single(call.selector, &[("transform", "none")]));
    }
    let b = call
        .contract
        .effects
        .get("tilt")
        .map_or(Bounds::new(-3.0, 3.0), |e| bounds_of(&e.value));
    let angle = custom_var(call, call.value)
        .map(Scalar::Var)
        .or_else(|| number_from_json(call.value, b).ok().map(Scalar::Lit))
        .ok_or("tilt angle out of bounds")?;
    let val = if angle.is(Decimal::ZERO) {
        "none".to_owned()
    } else {
        format!("rotate({})", angle.deg())
    };
    Ok(single(call.selector, &[("transform", &val)]))
}

fn leader(call: &EffectCall<'_>) -> Res {
    if call.value == &Value::Bool(false) || call.value.as_str() == Some("none") {
        return Ok(single(
            format!("{}::after", call.pseudo),
            &[("content", "none")],
        ));
    }
    if call.value.as_str() != Some("dots") {
        return Err("leader value is not none or dots");
    }
    let var = call
        .contract
        .token("color", "border-strong")
        .and_then(|t| CssVar::new(&t.css).ok())
        .map_or_else(|| "currentColor".to_owned(), |v| format!("var({v})"));
    let grad = format!("repeating-linear-gradient(90deg, {var} 0 2px, transparent 2px 8px)");
    let mut out = single(
        format!("{}::after", call.pseudo),
        &[
            ("content", "\"\""),
            ("position", "absolute"),
            ("left", "0"),
            ("right", "0"),
            ("bottom", "0.25em"),
            ("height", "2px"),
            ("pointer-events", "none"),
            ("z-index", "-1"),
            ("background-image", &grad),
        ],
    );
    out.isolate = true;
    Ok(out)
}

fn animation(call: &EffectCall<'_>) -> Res {
    if call.value == &Value::Bool(false) {
        return Ok(single(call.selector, &[("animation", "none")]));
    }
    let (name, period_v, steps_v) = match call.value {
        Value::String(s) => (s.as_str(), None, None),
        Value::Object(m) => (
            m.get("name")
                .and_then(Value::as_str)
                .ok_or("animation lacks name")?,
            m.get("period"),
            m.get("steps"),
        ),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {
            return Err("animation is neither a name nor an object");
        }
    };
    let spec = call
        .contract
        .value_types
        .animations
        .get(name)
        .ok_or("animation name is not in the contract")?;
    if name == "sprite" {
        return Ok(EffectOutput::default());
    }
    let kf = keyframe_for(name).ok_or("animation has no host keyframes")?;
    let Some([min_ms, max_ms, def_ms]) = spec.period else {
        return Ok(EffectOutput::default());
    };
    let period = match period_v {
        Some(v) => Time::from_json(v, Bounds::new(min_ms, max_ms))
            .map_err(|_| "animation period out of bounds")?,
        None => Time(Decimal::from_f64(def_ms).map_err(|_| "animation default period")?),
    };
    let timing = match steps_v {
        Some(v) => {
            let b = bounds_of(&call.contract.value_types.animation_steps);
            let n = number_from_json(v, b)
                .ok()
                .and_then(|d| {
                    let f = d.to_f64();
                    (f.fract() == 0.0 && (2.0..=32.0).contains(&f)).then_some(f as u32)
                })
                .ok_or("animation steps out of bounds")?;
            format!("steps({n})")
        }
        None => match name {
            "pulse" | "breathe" => "ease-in-out",
            "blink" => "steps(1)",
            "draw-in" => "ease-out",
            _ => "linear",
        }
        .to_owned(),
    };
    let val = format!(
        "{} {period} {timing} {}",
        kf.name,
        if spec.once { "1 both" } else { "infinite" }
    );
    let mut out = EffectOutput {
        rules: vec![rule_of(call.selector, &[("animation", &val)])],
        keyframes: vec![kf],
        ..EffectOutput::default()
    };
    stop_motion(call, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use flow_contracts::ThemePackTheme;
    use serde_json::{Value, json};

    use crate::theme_compile::{CompileInput, CompileScope, EffectCall, compile_theme};
    use crate::theme_contract::ThemeContract;
    use crate::theme_pack::{ThemeCheckContext, ThemePackEntry, check_theme_pack};
    use crate::theme_values::{CssVar, RefGroup, TokenRef};

    use super::effect_css;

    type TestResult = Result<(), Box<dyn Error>>;
    type Facet<'a> = (&'a str, &'a str);
    type EffectCase<'a> = (&'a str, &'a str, Value, Option<&'a str>, Option<Facet<'a>>);
    type ResetCase<'a> = (
        &'a str,
        &'a str,
        Option<&'a str>,
        Option<Facet<'a>>,
        &'a str,
        &'a str,
    );

    const CONTRACT: &[u8] = include_bytes!("../../../definitions/theme-contract.json");
    const BASE_THEME: &[u8] = include_bytes!("../../../definitions/themes/base/theme.json");

    fn contract() -> Result<ThemeContract, Box<dyn Error>> {
        Ok(ThemeContract::from_slice(CONTRACT)?)
    }

    fn base_theme() -> Result<ThemePackTheme, Box<dyn Error>> {
        Ok(serde_json::from_slice(BASE_THEME)?)
    }

    fn var_of(c: &ThemeContract, token: &TokenRef) -> Option<CssVar> {
        match token.group() {
            RefGroup::Color => c
                .token("color", token.name())
                .and_then(|t| CssVar::new(&t.css).ok()),
            RefGroup::Custom => {
                CssVar::new(&format!("{}{}", c.custom_tokens.css_prefix, token.name())).ok()
            }
        }
    }

    fn compile_parts(parts: Value, scope: CompileScope) -> Result<String, Box<dyn Error>> {
        let c = contract()?;
        let base = base_theme()?;
        let manifest = serde_json::to_vec(&json!({
            "schema_version": 1, "id": "fx_test", "name": "FX Test", "version": "1.0.0",
            "author": "Tests", "core": { "min": "0.1.0" }, "contract": 1,
            "modes": ["light", "dark"], "theme": "theme.json", "touches": ["tokens", "parts"]
        }))?;
        let theme = serde_json::to_vec(&json!({
            "tokens": {
                "shared": {
                    "color": { "primary": "oklch(0.565 0 0)" },
                    "custom": {
                        "number": { "tilt-amt": 1.5 }, "length": { "blur-amt": 20 }
                    }
                },
                "light": {
                    "color": {
                        "background": "oklch(1 0 0)",
                        "card": "oklch(1 0 0)",
                        "popover": "oklch(1 0 0)",
                        "sidebar": "oklch(1 0 0)",
                        "canvas": "oklch(1 0 0)",
                        "foreground": "oklch(0 0 0)",
                        "card-foreground": "oklch(0 0 0)",
                        "sidebar-foreground": "oklch(0 0 0)",
                        "primary-foreground": "oklch(1 0 0)"
                    },
                    "custom": {
                        "color": { "glass-fill": "oklch(0.96 0.01 60 / 0.66)", "glass-solid": "oklch(0.96 0.01 60)" }
                    }
                },
                "dark": {
                    "color": {
                        "background": "oklch(0 0 0)",
                        "card": "oklch(0 0 0)",
                        "popover": "oklch(0 0 0)",
                        "sidebar": "oklch(0 0 0)",
                        "canvas": "oklch(0 0 0)",
                        "foreground": "oklch(1 0 0)",
                        "card-foreground": "oklch(1 0 0)",
                        "sidebar-foreground": "oklch(1 0 0)",
                        "primary-foreground": "oklch(0 0 0)"
                    },
                    "custom": {
                        "color": { "glass-fill": "oklch(0.2 0.01 60 / 0.66)", "glass-solid": "oklch(0.2 0.01 60)" }
                    }
                }
            },
            "parts": parts
        }))?;
        let files = [
            ThemePackEntry {
                path: "prometheon-theme.json",
                bytes: &manifest,
                link: false,
            },
            ThemePackEntry {
                path: "theme.json",
                bytes: &theme,
                link: false,
            },
        ];
        let checked = check_theme_pack(
            &files,
            &ThemeCheckContext {
                contract: &c,
                base: &base,
                core_version: "0.1.0",
                builtin: false,
                installed: false,
            },
        )
        .map_err(|r| format!("refused: {r:?}"))?;
        let compiled = compile_theme(&CompileInput {
            contract: &c,
            base: &base,
            pack: &checked,
            files: &files,
            scope,
        })?;
        assert!(
            compiled.skipped.is_empty(),
            "unexpected skipped: {:?}",
            compiled.skipped
        );
        Ok(compiled.pack.stylesheet)
    }

    fn direct_call<'a>(
        c: &'a ThemeContract,
        part: &'a str,
        effect: &'a str,
        value: &'a Value,
        state: Option<&'a str>,
        facet: Option<Facet<'a>>,
        var_fn: &'a dyn Fn(&TokenRef) -> Option<CssVar>,
    ) -> Result<super::EffectOutput, Box<dyn Error>> {
        let spec = c.parts.get(part).ok_or("missing part")?;
        let selector = format!(
            ":root[data-theme-pack=\"fx\"] [data-part=\"{part}\"]:not(:where([data-protected], [data-protected] *))"
        );
        let pseudo = format!("{selector}:not(:where(:has([data-protected])))");
        let call = EffectCall {
            contract: c,
            pack_id: "fx",
            scope: CompileScope::Root,
            part,
            spec,
            effect,
            value,
            state,
            facet,
            selector: &selector,
            pseudo: &pseudo,
            layer: None,
            carries_mark: false,
            var_of: var_fn,
            modes: &[],
            vectors: None,
        };
        Ok(effect_css(&call))
    }

    #[test]
    fn all_eight_pattern_kinds_and_shift_compile_to_gradients() -> TestResult {
        let css = compile_parts(
            json!({
                "card": { "base": { "background": { "kind": "dots", "size": 24, "color": "{color.border}" } } },
                "panel": { "base": { "background": { "kind": "grid", "size": 16, "color": "{color.border}", "color_2": "{color.card}" } } },
                "well": { "base": { "background": { "kind": "lines", "size": 22, "angle": 180, "color": "{color.border}" } } },
                "nav": { "base": { "background": { "kind": "weave", "size": 4, "color": "{color.border}" } } },
                "meter-fill": { "base": { "background": { "kind": "hatch", "size": 6, "angle": 135, "color": "{color.status-success}" } } },
                "badge": { "base": { "background": { "kind": "checker", "size": 8, "color": "{color.primary}", "color_2": "{color.card}" } } },
                "progress": { "base": { "background": { "kind": "dither", "size": 4, "level": 25, "color": "{color.primary}", "animate": "shift" } } },
                "separator": { "tone": { "danger": { "base": { "background": { "kind": "stripes", "size": 12, "angle": 45, "color": "{color.destructive}", "color_2": "{color.card}" } } } } }
            }),
            CompileScope::Root,
        )?;

        assert!(css.contains("radial-gradient(circle, var(--border) 1px, transparent 1.25px);"));
        assert!(css.contains("background-size: 24px 24px;"));
        assert!(css.contains("linear-gradient(to right, var(--border) 1px, transparent 1px), linear-gradient(to bottom, var(--border) 1px, transparent 1px);"));
        assert!(css.contains("background-color: var(--card);"));
        assert!(css.contains(
            "repeating-linear-gradient(180deg, var(--border) 0 1px, transparent 1px 22px);"
        ));
        assert!(css.contains("repeating-linear-gradient(45deg, var(--border) 0 1px, transparent 1px 4px), repeating-linear-gradient(-45deg, var(--border) 0 1px, transparent 1px 4px);"));
        assert!(css.contains("repeating-linear-gradient(135deg, var(--status-success) 0 1.5px, transparent 1.5px 6px);"));
        assert!(css.contains("conic-gradient(var(--primary) 25%, var(--card) 0 50%, var(--primary) 0 75%, var(--card) 0);"));
        assert!(css.contains(
            "conic-gradient(from 270deg at 2px 2px, var(--primary) 90deg, transparent 0);"
        ));
        assert!(css.contains(
            "repeating-linear-gradient(45deg, var(--destructive) 0 6px, var(--card) 6px 12px);"
        ));
        assert!(css.contains("@keyframes pm-shift {"));
        assert!(css.contains("--pm-shift: 4px;"));
        assert!(css.contains("animation: pm-shift 1000ms linear infinite;"));
        assert!(
            css.contains(":root[data-theme-pack=\"fx_test\"]:where([data-effects=\"reduced\"])")
        );
        assert!(css.contains("@media (prefers-reduced-motion: reduce) {"));

        let c = contract()?;
        let var_fn = |t: &TokenRef| var_of(&c, t);
        for (level, needle) in [
            (
                50,
                "conic-gradient(var(--primary) 25%, transparent 0 50%, var(--primary) 0 75%, transparent 0)",
            ),
            (
                75,
                "conic-gradient(from 270deg at 4px 4px, transparent 90deg, var(--primary) 0)",
            ),
            (100, "linear-gradient(var(--primary), var(--primary))"),
        ] {
            let v =
                json!({ "kind": "dither", "size": 8, "level": level, "color": "{color.primary}" });
            let out = direct_call(&c, "card", "pattern", &v, None, None, &var_fn)?;
            assert!(
                out.rules
                    .iter()
                    .any(|r| r.declarations.iter().any(|(_, val)| val == needle)),
                "level {level}: {:?}",
                out.rules
            );
        }
        Ok(())
    }

    #[test]
    fn glass_emits_blur_unnesting_budget_reduced_and_reduced_transparency() -> TestResult {
        let css = compile_parts(
            json!({
                "panel": { "base": { "glass": { "blur": 26, "saturate": 1.35, "fill": "{custom.glass-fill}", "fallback": "{custom.glass-solid}" } } },
                "dock": { "base": { "glass": { "blur": "{custom.blur-amt}", "fill": "{custom.glass-fill}", "fallback": "{custom.glass-solid}" } } }
            }),
            CompileScope::Root,
        )?;
        assert!(css.contains("background-color: var(--x-glass-fill);"));
        assert!(css.contains("-webkit-backdrop-filter: blur(26px) saturate(1.35);"));
        assert!(css.contains("backdrop-filter: blur(26px) saturate(1.35);"));
        assert!(css.contains("backdrop-filter: blur(var(--x-blur-amt));"));
        assert!(css.contains(
            ":where([data-part=\"context-bar\"], [data-part=\"dialog\"], [data-part=\"dock\"]"
        ));
        assert!(css.contains(":where([data-glass=\"off\"]) {"));
        assert!(css.contains(":root[data-theme-pack=\"fx_test\"]:where([data-effects=\"reduced\"]) [data-part=\"panel\"]"));
        assert_eq!(
            css.matches("@media (prefers-reduced-transparency: reduce) {")
                .count(),
            1
        );
        assert!(css.contains("background-color: var(--x-glass-solid);"));
        assert!(css.contains("backdrop-filter: none;"));
        Ok(())
    }

    #[test]
    fn glow_writes_box_shadow_on_surfaces_and_drop_shadow_on_glyphs() -> TestResult {
        let css = compile_parts(
            json!({
                "button": { "variant": { "primary": { "base": { "glow": { "color": "{color.primary}", "radius": 14, "strength": 0.6 } } } } },
                "status-glyph": { "status": { "running": { "base": { "glow": { "color": "{color.status-running}", "radius": 10, "strength": 0.8 } } } } }
            }),
            CompileScope::Root,
        )?;
        assert!(css.contains(
            "box-shadow: 0 0 14px 0 color-mix(in oklab, var(--primary) 60%, transparent);"
        ));
        assert!(css.contains("filter: drop-shadow(0 0 10px color-mix(in oklab, var(--status-running) 80%, transparent));"));
        assert!(css.contains("box-shadow: none;"));
        assert!(css.contains("filter: none;"));
        Ok(())
    }

    #[test]
    fn corner_marker_lift_tilt_and_leader_compile_cleanly() -> TestResult {
        let css = compile_parts(
            json!({
                "card": { "base": { "corner": { "bevel": [0, 0, 7, 0] } }, "dragging": { "tilt": 2 } },
                "nav-item": { "current": { "marker": { "kind": "underline", "color": "{color.primary}", "cover": 0.8 } } },
                "section-heading": { "base": { "marker": { "kind": "block", "color": "{color.accent}", "cover": 0.68 } } },
                "button": { "hover": { "lift": { "translate": -1, "brightness": 1.05, "scale": 1.02 } }, "active": { "lift": { "translate": 2 } } },
                "edge-label": { "base": { "tilt": "{custom.tilt-amt}" } },
                "kv-row": { "base": { "leader": "dots" } }
            }),
            CompileScope::Root,
        )?;
        assert!(css.contains(
            "clip-path: polygon(0 0, 100% 0, 100% calc(100% - 7px), calc(100% - 7px) 100%, 0 100%);"
        ));
        assert!(css.contains(":where(:focus-visible) {\n  clip-path: none;\n}"));
        assert!(css.contains("background-size: 80% 3px;"));
        assert!(css.contains("background-position: left bottom;"));
        assert!(css.contains("linear-gradient(to bottom, transparent 32%, var(--accent) 32%);"));
        assert!(css.contains("box-decoration-break: clone;"));
        assert!(css.contains("transform: translateY(-1px) scale(1.02);"));
        assert!(css.contains("filter: brightness(1.05);"));
        assert!(css.contains("transform: translateY(2px);"));
        assert!(css.contains("transform: rotate(2deg);"));
        assert!(css.contains("transform: rotate(calc(var(--x-tilt-amt) * 1deg));"));
        assert!(css.contains("[data-part=\"kv-row\"]:not(:where([data-protected], [data-protected] *)):not(:where(:has([data-protected])))::after {"));
        assert!(css.contains("pointer-events: none;"));
        assert!(css.contains("z-index: -1;"));
        assert!(css.contains(
            "repeating-linear-gradient(90deg, var(--border-strong) 0 2px, transparent 2px 8px);"
        ));
        assert!(css.contains(
            ":where([data-part=\"kv-row\"]) {\n  position: relative;\n  isolation: isolate;\n}"
        ));
        Ok(())
    }

    #[test]
    fn all_animations_emit_deduplicated_keyframes_and_one_reduced_motion_block() -> TestResult {
        let css = compile_parts(
            json!({
                "button": { "base": { "animation": "pulse" }, "busy": { "animation": { "name": "shimmer", "period": 1800 } } },
                "skeleton": { "base": { "animation": { "name": "scan", "period": 3200 } } },
                "status-glyph": { "status": { "running": { "base": { "animation": { "name": "spin", "period": 2600 } } }, "blocked": { "base": { "animation": "breathe" } } } },
                "progress": { "base": { "animation": { "name": "shift", "period": 1100, "steps": 8 } } },
                "command-line": { "base": { "animation": "blink" } },
                "meter-fill": { "base": { "animation": { "name": "draw-in", "period": 250 } } },
                "segment": { "base": { "animation": "pulse" } },
                "app-backdrop": { "base": { "animation": "sprite" } }
            }),
            CompileScope::Root,
        )?;
        for kf in [
            "@keyframes pm-pulse {",
            "@keyframes pm-shimmer {",
            "@keyframes pm-scan {",
            "@keyframes pm-spin {",
            "@keyframes pm-breathe {",
            "@keyframes pm-shift {",
            "@keyframes pm-blink {",
            "@keyframes pm-draw-in {",
        ] {
            assert_eq!(css.matches(kf).count(), 1, "keyframe {kf}");
        }
        assert!(css.contains("animation: pm-pulse 2000ms ease-in-out infinite;"));
        assert!(css.contains("animation: pm-shimmer 1800ms linear infinite;"));
        assert!(css.contains("animation: pm-scan 3200ms linear infinite;"));
        assert!(css.contains("animation: pm-spin 2600ms linear infinite;"));
        assert!(css.contains("animation: pm-breathe 4000ms ease-in-out infinite;"));
        assert!(css.contains("animation: pm-shift 1100ms steps(8) infinite;"));
        assert!(css.contains("animation: pm-blink 1000ms steps(1) infinite;"));
        assert!(css.contains("animation: pm-draw-in 250ms ease-out 1 both;"));
        assert_eq!(
            css.matches("@media (prefers-reduced-motion: reduce) {")
                .count(),
            1
        );
        let media_at = css
            .rfind("@media (prefers-reduced-motion: reduce) {")
            .ok_or("missing media")?;
        let focus_at = css
            .find("[data-part]:focus-visible {")
            .ok_or("missing focus")?;
        assert!(media_at < focus_at);
        Ok(())
    }

    #[test]
    fn preview_scope_qualifies_reduced_effects_from_root() -> TestResult {
        let css = compile_parts(
            json!({
                "panel": { "base": { "glass": { "blur": 16, "fill": "{custom.glass-fill}", "fallback": "{custom.glass-solid}" } } }
            }),
            CompileScope::Preview,
        )?;
        assert!(css.contains(":where([data-effects=\"reduced\"]) [data-theme-preview=\"fx_test\"] [data-part=\"panel\"]"));
        assert!(!css.contains(":root"));
        Ok(())
    }

    #[test]
    fn missing_flags_and_disallowed_places_are_reported_and_skipped() -> TestResult {
        let c = contract()?;
        let var_fn = |t: &TokenRef| var_of(&c, t);
        let cases: &[EffectCase<'_>] = &[
            (
                "card",
                "glass",
                json!({ "fill": "{color.card}", "fallback": "{color.card}" }),
                None,
                None,
            ),
            (
                "node-card",
                "glass",
                json!({ "fill": "{color.card}", "fallback": "{color.card}" }),
                None,
                None,
            ),
            (
                "card",
                "glow",
                json!({ "color": "{color.primary}" }),
                None,
                None,
            ),
            (
                "button",
                "glow",
                json!({ "color": "{color.primary}" }),
                None,
                Some(("variant", "secondary")),
            ),
            ("button", "lift", json!({ "translate": -1 }), None, None),
            ("row", "tilt", json!(2), Some("dragging"), None),
            ("badge", "leader", json!("dots"), None, None),
            ("card", "animation", json!("pulse"), None, None),
            ("link", "corner", json!({ "bevel": 4 }), None, None),
            (
                "panel",
                "marker",
                json!({ "kind": "underline", "color": "{color.primary}" }),
                None,
                None,
            ),
        ];
        for (part, effect, value, state, facet) in cases {
            let out = direct_call(&c, part, effect, value, *state, *facet, &var_fn)?;
            assert!(
                out.rules.is_empty() && out.media_rules.is_empty() && out.keyframes.is_empty(),
                "{part}/{effect}: {out:?}"
            );
            assert_eq!(out.skipped.len(), 1, "{part}/{effect}");
            assert!(
                out.skipped[0].contains(&format!("/parts/{part}/{effect}")),
                "{:?}",
                out.skipped
            );
        }
        Ok(())
    }

    #[test]
    fn false_resets_every_plain_css_effect_cleanly() -> TestResult {
        let c = contract()?;
        let var_fn = |t: &TokenRef| var_of(&c, t);
        let cases: &[ResetCase<'_>] = &[
            ("card", "pattern", None, None, "background-image", "none"),
            ("panel", "glass", None, None, "backdrop-filter", "none"),
            (
                "button",
                "glow",
                None,
                Some(("variant", "primary")),
                "box-shadow",
                "none",
            ),
            ("status-glyph", "glow", None, None, "filter", "none"),
            ("card", "corner", None, None, "clip-path", "none"),
            (
                "section-heading",
                "marker",
                None,
                None,
                "background-image",
                "none",
            ),
            ("button", "lift", Some("hover"), None, "transform", "none"),
            ("card", "tilt", Some("dragging"), None, "transform", "none"),
            ("kv-row", "leader", None, None, "content", "none"),
            ("button", "animation", None, None, "animation", "none"),
        ];
        for (part, effect, state, facet, prop, expected) in cases {
            let out = direct_call(
                &c,
                part,
                effect,
                &Value::Bool(false),
                *state,
                *facet,
                &var_fn,
            )?;
            assert!(out.skipped.is_empty(), "{part}/{effect}: {:?}", out.skipped);
            assert!(
                out.rules.iter().any(|r| r
                    .declarations
                    .iter()
                    .any(|(p, v)| p == prop && v == expected)),
                "{part}/{effect}: {:?}",
                out.rules
            );
        }
        Ok(())
    }

    #[test]
    fn decoration_layer_pattern_and_animation_stay_guarded_and_deduplicated() -> TestResult {
        let css = compile_parts(
            json!({
                "card": { "base": { "decoration": { "before": {
                    "fill": { "kind": "weave", "size": 4, "color": "{color.border}", "animate": "shift" },
                    "animation": { "name": "breathe", "period": 3000 }
                } } } }
            }),
            CompileScope::Root,
        )?;
        let before_sel = ":root[data-theme-pack=\"fx_test\"] [data-part=\"card\"]:not(:where([data-protected], [data-protected] *)):not(:where(:has([data-protected])))::before";
        assert!(css.contains(&format!("{before_sel} {{\n  background-image: repeating-linear-gradient(45deg, var(--border) 0 1px, transparent 1px 4px), repeating-linear-gradient(-45deg, var(--border) 0 1px, transparent 1px 4px);")));
        assert!(css.contains("animation: pm-breathe 3000ms ease-in-out infinite;"));
        let media_block = css
            .split("@media (prefers-reduced-motion: reduce) {\n")
            .nth(1)
            .ok_or("missing reduced-motion block")?;
        assert_eq!(media_block.matches("animation: none;").count(), 1);
        Ok(())
    }

    #[test]
    fn golden_effect_outputs_are_pinned_and_hold_no_author_text() -> TestResult {
        let c = contract()?;
        let var_fn = |t: &TokenRef| var_of(&c, t);
        let glass_val = json!({ "blur": 26, "saturate": 1.35, "fill": "{color.popover} / 0.66", "fallback": "{color.popover}" });
        let glass_out = direct_call(&c, "panel", "glass", &glass_val, None, None, &var_fn)?;
        assert_eq!(glass_out.rules.len(), 4);
        assert_eq!(
            glass_out.rules[0].declarations,
            vec![
                (
                    "background-color".to_owned(),
                    "color-mix(in oklab, var(--popover) 66%, transparent)".to_owned()
                ),
                (
                    "-webkit-backdrop-filter".to_owned(),
                    "blur(26px) saturate(1.35)".to_owned()
                ),
                (
                    "backdrop-filter".to_owned(),
                    "blur(26px) saturate(1.35)".to_owned()
                ),
            ]
        );
        assert_eq!(glass_out.media_rules.len(), 1);
        assert_eq!(
            glass_out.media_rules[0].query,
            "prefers-reduced-transparency: reduce"
        );

        let bevel_out = direct_call(
            &c,
            "card",
            "corner",
            &json!({ "bevel": 6 }),
            None,
            None,
            &var_fn,
        )?;
        assert_eq!(bevel_out.rules[0].declarations, vec![("clip-path".to_owned(), "polygon(6px 0, calc(100% - 6px) 0, 100% 6px, 100% calc(100% - 6px), calc(100% - 6px) 100%, 6px 100%, 0 calc(100% - 6px), 0 6px)".to_owned())]);
        assert_eq!(
            bevel_out.rules[1].declarations,
            vec![("clip-path".to_owned(), "none".to_owned())]
        );

        let glow_out = direct_call(
            &c,
            "status-glyph",
            "glow",
            &json!({ "color": "{color.status-running}", "radius": 8, "strength": 1 }),
            None,
            Some(("status", "running")),
            &var_fn,
        )?;
        assert_eq!(
            glow_out.rules[0].declarations,
            vec![(
                "filter".to_owned(),
                "drop-shadow(0 0 8px var(--status-running))".to_owned()
            )]
        );
        assert_eq!(
            glow_out.rules[1].declarations,
            vec![("filter".to_owned(), "none".to_owned())]
        );

        let hostile_cases: &[EffectCase<'_>] = &[
            (
                "card",
                "pattern",
                json!({ "kind": "dots", "color": "url(https://evil.example/a.png)" }),
                None,
                None,
            ),
            (
                "panel",
                "glass",
                json!({ "fill": "red; } body { display: none", "fallback": "{color.card}" }),
                None,
                None,
            ),
            (
                "button",
                "glow",
                json!({ "color": "oklch(0.5 0.1 200)" }),
                None,
                Some(("variant", "primary")),
            ),
            (
                "card",
                "corner",
                json!({ "bevel": "expression(alert(1))" }),
                None,
                None,
            ),
            (
                "section-heading",
                "marker",
                json!({ "kind": "underline", "color": "{color.primary} !important" }),
                None,
                None,
            ),
            (
                "button",
                "lift",
                json!({ "translate": "1px; @import url(x)" }),
                Some("hover"),
                None,
            ),
            ("card", "tilt", json!("2deg; }"), Some("dragging"), None),
            ("kv-row", "leader", json!("dots; }"), None, None),
            (
                "button",
                "animation",
                json!("pulse; } body { color: red }"),
                None,
                None,
            ),
        ];
        for (part, effect, value, state, facet) in hostile_cases {
            let out = direct_call(&c, part, effect, value, *state, *facet, &var_fn)?;
            assert!(
                out.rules.is_empty() && out.media_rules.is_empty() && out.keyframes.is_empty(),
                "hostile {part}/{effect}: {out:?}"
            );
            assert!(
                !out.skipped.is_empty(),
                "hostile {part}/{effect} not skipped"
            );
        }
        Ok(())
    }

    #[test]
    fn vector_pattern_is_not_emitted_by_plain_css_effects() -> TestResult {
        let c = contract()?;
        let var_fn = |t: &TokenRef| var_of(&c, t);
        let val =
            json!({ "kind": "vector", "vector": "tile", "tile": 32, "color": "{color.primary}" });
        let out = direct_call(&c, "card", "pattern", &val, None, None, &var_fn)?;
        assert!(out.rules.is_empty() && out.skipped.is_empty());
        Ok(())
    }
}

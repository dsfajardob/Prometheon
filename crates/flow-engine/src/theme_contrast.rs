//! Contrast and readability floors (EPC-025, ENGINE-06; spec THEMECONTRACT-05, §4.4).
//!
//! Computes WCAG 2.1 contrast ratios from OKLCH tokens, part styles, effects (`glass`, `pattern`,
//! `marker`, `tape`, `decoration`, covering inset `shadow`, gradients) and pictures (backdrops,
//! picture fills and decoration images) in every mode a pack carries.
//!
//! Rulings carried from `definitions/theme-contract.json` and `GAPS.md`:
//! - Required pairs (`contrast_pairs`) and derived part-style pairs are enforced at install:
//!   any pair under its floor refuses the pack with [`ThemePackRefusal::LowContrast`].
//! - Advisory pairs (`contrast_advisories`: terminal ANSI palette excluding sink-in colors,
//!   status/edge tokens on `canvas`, and resolved `graph.edges` paints at their drawn opacity)
//!   are reported as warnings when under their floor and never refuse a pack.
//! - Status distinctness is carried by host-drawn glyph families and labels (`status.glyph`,
//!   `status.label`): status colors may repeat and still meet the signal floor on `background`,
//!   `card` and `popover`.
//! - Text on a `display`-flagged part set at a display step (`display-1`..`display-4`) uses
//!   the contract's `display_text` floor (3:1).
//! - Picture readability (`contrast_rules.picture_extremes`) composites every decoded RGBA pixel
//!   per channel in sRGB over its surface at `opacity * (a / 255)` and then under black at `dim`,
//!   trimming `contrast.picture_trim` (0.5%) from each luminance end. When decoded pixels are not
//!   supplied for an asset, the analytic worst case (opaque black and opaque white composited
//!   through `opacity` and `dim`) bounds the ratio safely.
//!
//! Pure: no I/O.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    THEME_REPORT_MAX_LISTED, ThemeContrastResult, ThemePackMode, ThemePackRefusal,
};
use serde_json::{Map, Number, Value};

use crate::theme_compile::{ContrastView, ModeValues};
use crate::theme_contract::{ContrastPairSpec, PartSpec, ThemeContract};
use crate::theme_pack::{LuminanceExtremes, picture_extremes};
use crate::theme_values::{Color, Decimal, Gradient, Oklch, ShadowList};

const FLOOR_EPS: f64 = 1e-9;

/// An opaque gamma-encoded sRGB color with channels in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Srgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

impl Srgb {
    pub const BLACK: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
    };
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
    };

    #[must_use]
    pub fn from_u8(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: f64::from(r) / 255.0,
            g: f64::from(g) / 255.0,
            b: f64::from(b) / 255.0,
        }
    }
}

/// Decoded 8-bit sRGB RGBA pixels of a picture asset, for `contrast_rules.picture_extremes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedPicture {
    pub pixels: Vec<[u8; 4]>,
}

/// Inputs to [`check_contrast`] for a full pack check.
#[derive(Clone, Copy)]
pub struct ContrastInput<'a> {
    pub contract: &'a ThemeContract,
    pub modes: &'a [ModeValues],
    pub base: &'a Map<String, Value>,
    pub theme: &'a Map<String, Value>,
    /// Optional decoded RGBA pixels by asset id; missing assets use analytic `[black, white]`.
    pub pictures: Option<&'a BTreeMap<String, DecodedPicture>>,
}

/// Contrast results and advisories for [`flow_contracts::ThemePackReport`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContrastReport {
    pub contrast: Vec<ThemeContrastResult>,
    pub advisories: Vec<ThemeContrastResult>,
}

/// Linear sRGB channels (clamped to `0.0..=1.0`) of an OKLCH color (Björn Ottosson's matrices).
/// Matches `packages/ui/src/themeTokens.test.ts::linearSrgb`.
#[must_use]
pub fn oklch_to_linear_srgb(color: &Oklch) -> [f64; 3] {
    let (l, c, h) = (
        color.l.to_f64(),
        color.c.to_f64(),
        color.h.to_f64().to_radians(),
    );
    let (a, b) = (c * h.cos(), c * h.sin());
    let lc = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let mc = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let sc = (l - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
    [
        (4.076_741_662_1 * lc - 3.307_711_591_3 * mc + 0.230_969_929_2 * sc).clamp(0.0, 1.0),
        (-1.268_438_004_6 * lc + 2.609_757_401_1 * mc - 0.341_319_396_5 * sc).clamp(0.0, 1.0),
        (-0.004_196_086_3 * lc - 0.703_418_614_7 * mc + 1.707_614_701_0 * sc).clamp(0.0, 1.0),
    ]
}

fn to_srgb_ch(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn to_lin_ch(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Gamma-encoded sRGB of an OKLCH color (ignoring its alpha).
#[must_use]
pub fn oklch_srgb(color: &Oklch) -> Srgb {
    let [r, g, b] = oklch_to_linear_srgb(color).map(to_srgb_ch);
    Srgb { r, g, b }
}

/// Source-over alpha compositing per channel in sRGB, as a browser draws layers.
#[must_use]
pub fn composite_srgb(fg: Srgb, alpha: f64, bg: Srgb) -> Srgb {
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    Srgb {
        r: (fg.r * a + bg.r * inv).clamp(0.0, 1.0),
        g: (fg.g * a + bg.g * inv).clamp(0.0, 1.0),
        b: (fg.b * a + bg.b * inv).clamp(0.0, 1.0),
    }
}

/// WCAG 2.1 relative luminance of an opaque sRGB color.
#[must_use]
pub fn luminance_srgb(color: Srgb) -> f64 {
    0.2126 * to_lin_ch(color.r) + 0.7152 * to_lin_ch(color.g) + 0.0722 * to_lin_ch(color.b)
}

/// WCAG 2.1 relative luminance of an opaque OKLCH color.
#[must_use]
pub fn luminance_oklch(color: &Oklch) -> f64 {
    let [r, g, b] = oklch_to_linear_srgb(color);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG 2.1 contrast ratio between two relative luminances (`1.0..=21.0`).
#[must_use]
pub fn contrast_ratio(l1: f64, l2: f64) -> f64 {
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// WCAG contrast ratio of an OKLCH color (composited in sRGB when translucent) over `surface`.
#[must_use]
pub fn contrast_over(fg: &Oklch, surface: Srgb) -> f64 {
    let alpha = fg.alpha.to_f64();
    let fg_lum = if alpha >= 1.0 {
        luminance_oklch(fg)
    } else {
        luminance_srgb(composite_srgb(oklch_srgb(fg), alpha, surface))
    };
    contrast_ratio(fg_lum, luminance_srgb(surface))
}

/// Trimmed darkest and lightest sRGB endpoints of a picture drawn over `surface` at `opacity`,
/// then under black at `dim` (`contrast_rules.picture_extremes`). Falls back to analytic
/// `[black, white]` endpoints when `pixels` is `None` or empty.
#[must_use]
pub fn picture_surface_srgb_extremes(
    surface: Srgb,
    opacity: f64,
    dim: f64,
    trim: f64,
    pixels: Option<&[[u8; 4]]>,
) -> (Srgb, Srgb) {
    let (opacity, dim) = (opacity.clamp(0.0, 1.0), dim.clamp(0.0, 1.0));
    if let Some(pixels) = pixels.filter(|p| !p.is_empty()) {
        let mut drawn: Vec<(f64, Srgb)> = pixels
            .iter()
            .map(|&[r, g, b, a]| {
                let over = composite_srgb(
                    Srgb::from_u8(r, g, b),
                    opacity * (f64::from(a) / 255.0),
                    surface,
                );
                let veiled = composite_srgb(Srgb::BLACK, dim, over);
                (luminance_srgb(veiled), veiled)
            })
            .collect();
        drawn.sort_by(|(la, _), (lb, _)| la.total_cmp(lb));
        let n = drawn.len();
        let k = ((trim.clamp(0.0, 0.5) * n as f64).floor() as usize).min((n - 1) / 2);
        if let (Some((_, dark)), Some((_, light))) = (drawn.get(k), drawn.get(n - 1 - k)) {
            return (*dark, *light);
        }
    }
    let dark = composite_srgb(
        Srgb::BLACK,
        dim,
        composite_srgb(Srgb::BLACK, opacity, surface),
    );
    let light = composite_srgb(
        Srgb::BLACK,
        dim,
        composite_srgb(Srgb::WHITE, opacity, surface),
    );
    (dark, light)
}

/// Trimmed darkest and lightest WCAG luminances of a picture drawn over `surface` at `opacity`
/// and `dim`, matching [`picture_extremes`].
#[must_use]
pub fn picture_surface_extremes(
    surface: Srgb,
    opacity: f64,
    dim: f64,
    trim: f64,
    pixels: Option<&[[u8; 4]]>,
) -> LuminanceExtremes {
    if let Some(pixels) = pixels.filter(|p| !p.is_empty()) {
        let (opacity, dim) = (opacity.clamp(0.0, 1.0), dim.clamp(0.0, 1.0));
        let lums: Vec<f64> = pixels
            .iter()
            .map(|&[r, g, b, a]| {
                let over = composite_srgb(
                    Srgb::from_u8(r, g, b),
                    opacity * (f64::from(a) / 255.0),
                    surface,
                );
                luminance_srgb(composite_srgb(Srgb::BLACK, dim, over))
            })
            .collect();
        if let Some(ext) = picture_extremes(&lums, trim) {
            return ext;
        }
    }
    let (dark, light) = picture_surface_srgb_extremes(surface, opacity, dim, trim, None);
    LuminanceExtremes {
        darkest: luminance_srgb(dark),
        lightest: luminance_srgb(light),
    }
}

#[derive(Clone, Debug)]
struct Measured {
    mode: ThemePackMode,
    color: String,
    surface: String,
    part: Option<String>,
    ratio: f64,
    floor: f64,
}

impl Measured {
    fn passes(&self) -> bool {
        self.ratio >= self.floor - FLOOR_EPS
    }

    fn to_result(&self) -> ThemeContrastResult {
        ThemeContrastResult {
            mode: self.mode,
            color: self.color.clone(),
            surface: self.surface.clone(),
            part: self.part.clone(),
            ratio: format_ratio(self.ratio, self.floor),
            floor: format_number(self.floor),
        }
    }
}

fn format_number(v: f64) -> Number {
    let rounded = (v * 100.0).round() / 100.0;
    if rounded.fract().abs() < 1e-9 && rounded.abs() < 9.0e15 {
        Number::from(rounded as i64)
    } else {
        Number::from_f64(rounded).unwrap_or_else(|| Number::from(0))
    }
}

/// Rounds a ratio to 2 decimals without rounding a failing ratio up to `>= floor`.
fn format_ratio(ratio: f64, floor: f64) -> Number {
    let rounded = (ratio * 100.0).round() / 100.0;
    let shown = if ratio < floor - FLOOR_EPS && rounded >= floor - FLOOR_EPS {
        (ratio * 100.0).floor() / 100.0
    } else {
        rounded
    };
    format_number(shown)
}

fn sort_measured(items: &mut [Measured]) {
    items.sort_by(|a, b| {
        a.ratio
            .total_cmp(&b.ratio)
            .then_with(|| a.mode.cmp(&b.mode))
            .then_with(|| a.part.cmp(&b.part))
            .then_with(|| a.color.cmp(&b.color))
            .then_with(|| a.surface.cmp(&b.surface))
    });
}

#[derive(Clone, Debug)]
struct Surface {
    label: String,
    srgb: Srgb,
}

#[derive(Clone, Copy)]
struct PartTarget<'a> {
    ink: &'a str,
    surface: &'a str,
    floor: f64,
    display_floor: Option<f64>,
}

struct ModeEval<'a> {
    c: &'a ThemeContract,
    mv: &'a ModeValues,
    mode: ThemePackMode,
    mode_fallback: Srgb,
    background: Srgb,
    art: Option<&'a Map<String, Value>>,
    pictures: Option<&'a BTreeMap<String, DecodedPicture>>,
    display_steps: BTreeSet<&'a str>,
}

impl<'a> ModeEval<'a> {
    fn new(
        c: &'a ThemeContract,
        mv: &'a ModeValues,
        art: Option<&'a Map<String, Value>>,
        pictures: Option<&'a BTreeMap<String, DecodedPicture>>,
    ) -> Self {
        let mode = if mv.mode == "dark" {
            ThemePackMode::Dark
        } else {
            ThemePackMode::Light
        };
        let mode_fallback = if mode == ThemePackMode::Dark {
            Srgb::BLACK
        } else {
            Srgb::WHITE
        };
        let background = mv.token_color("background").map_or(mode_fallback, |c| {
            composite_srgb(oklch_srgb(&c), c.alpha.to_f64(), mode_fallback)
        });
        let display_steps = c
            .part_style
            .properties
            .get("text")
            .and_then(|t| t.fields.get("size"))
            .map_or_default(|s| {
                s.value_flags
                    .iter()
                    .filter(|(_, f)| f.as_str() == "display")
                    .map(|(k, _)| k.as_str())
                    .collect()
            });
        Self {
            c,
            mv,
            mode,
            mode_fallback,
            background,
            art,
            pictures,
            display_steps,
        }
    }

    fn floor_value(&self, key: &str, default: f64) -> f64 {
        self.c.contrast.floors.get(key).copied().unwrap_or(default)
    }

    fn picture_pixels(&self, id: &str) -> Option<&[[u8; 4]]> {
        self.pictures
            .and_then(|m| m.get(id))
            .map(|p| p.pixels.as_slice())
    }

    fn surface_srgb(&self, token: &str) -> Option<Srgb> {
        let color = self.mv.token_color(token)?;
        let under = if token == "background" {
            self.mode_fallback
        } else {
            self.background
        };
        Some(composite_srgb(
            oklch_srgb(&color),
            color.alpha.to_f64(),
            under,
        ))
    }

    fn resolve_color(&self, value: &Value) -> Option<Oklch> {
        self.mv.color(&Color::parse(value.as_str()?).ok()?)
    }

    fn color_label(value: &Value, path: &str) -> String {
        if let Some(t) = value.as_str()
            && let Some(name) = t
                .trim()
                .strip_prefix("{color.")
                .and_then(|s| s.strip_suffix('}'))
            && !name.contains(['/', ' '])
        {
            return name.to_owned();
        }
        path.to_owned()
    }

    fn per_mode_str<'v>(&self, value: &'v Value) -> Option<&'v str> {
        match value {
            Value::String(s) => Some(s.as_str()),
            Value::Object(m) => m.get(self.mv.mode).and_then(Value::as_str),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => None,
        }
    }

    fn per_mode_f64(&self, value: &Value) -> Option<f64> {
        let target = match value {
            Value::Object(m) => m.get(self.mv.mode)?,
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_) => value,
        };
        target
            .as_f64()
            .or_else(|| target.as_str().and_then(|s| s.trim().parse().ok()))
    }

    fn push_picture(
        &self,
        out: &mut Vec<Surface>,
        under: &[Surface],
        asset: Option<&str>,
        opacity: f64,
        dim: f64,
        label: &str,
    ) {
        let pixels = asset.and_then(|id| self.picture_pixels(id));
        for bg in under {
            let (dark, light) = picture_surface_srgb_extremes(
                bg.srgb,
                opacity,
                dim,
                self.c.contrast.picture_trim,
                pixels,
            );
            out.push(Surface {
                label: label.to_owned(),
                srgb: dark,
            });
            out.push(Surface {
                label: label.to_owned(),
                srgb: light,
            });
        }
    }

    fn surface_candidates(&self, surface_token: &str) -> Option<Vec<Surface>> {
        let color = self.mv.token_color(surface_token)?;
        let mut base_surfaces: Vec<Surface> = if surface_token == "background" {
            vec![Surface {
                label: surface_token.to_owned(),
                srgb: composite_srgb(oklch_srgb(&color), color.alpha.to_f64(), self.mode_fallback),
            }]
        } else if color.alpha.to_f64() < 1.0 {
            let bg_cands = self.surface_candidates("background")?;
            let fg = oklch_srgb(&color);
            let alpha = color.alpha.to_f64();
            bg_cands
                .into_iter()
                .map(|bg| {
                    let label = if bg.label == "background" {
                        surface_token.to_owned()
                    } else {
                        format!("{surface_token} ({})", bg.label)
                    };
                    Surface {
                        label,
                        srgb: composite_srgb(fg, alpha, bg.srgb),
                    }
                })
                .collect()
        } else {
            vec![Surface {
                label: surface_token.to_owned(),
                srgb: oklch_srgb(&color),
            }]
        };
        let Some(art) = self.art else {
            return Some(base_surfaces);
        };
        let def_op = self
            .c
            .assets
            .backdrop
            .get("opacity")
            .and_then(|f| f.default.as_ref())
            .and_then(Value::as_f64)
            .unwrap_or(0.5);
        let def_dim = self
            .c
            .assets
            .backdrop
            .get("dim")
            .and_then(|f| f.default.as_ref())
            .and_then(Value::as_f64)
            .unwrap_or(0.0);

        let mut extra = Vec::new();
        for (slot, covered) in &self.c.assets.backdrop_surfaces {
            if covered != surface_token {
                continue;
            }
            let Some(entry) = art.get(slot).and_then(Value::as_object) else {
                continue;
            };
            let Some(image_val) = entry.get("image") else {
                continue;
            };
            let opacity = entry
                .get("opacity")
                .and_then(|v| self.per_mode_f64(v))
                .unwrap_or(def_op);
            let dim = entry
                .get("dim")
                .and_then(|v| self.per_mode_f64(v))
                .unwrap_or(def_dim);
            let label = format!("{surface_token} ({slot})");
            if let Some(id) = self.per_mode_str(image_val) {
                self.push_picture(&mut extra, &base_surfaces, Some(id), opacity, dim, &label);
            }
            if entry.get("drift").and_then(Value::as_str) == Some("slow")
                && let Some(id) = entry.get("drift_image").and_then(|v| self.per_mode_str(v))
            {
                self.push_picture(&mut extra, &base_surfaces, Some(id), opacity, dim, &label);
            }
        }
        base_surfaces.extend(extra);
        Some(base_surfaces)
    }

    /// Surfaces that may lie behind a glass part: its own behind surfaces, `background`
    /// (with `backdrop.app`), `canvas` (with `backdrop.canvas`) for canvas-floating chrome
    /// (`toolbar`, `hud`), and `sidebar` (with `backdrop.nav`) for `nav`/`rail`.
    fn glass_behind(&self, part_name: &str, behind: &[Surface]) -> Vec<Surface> {
        let mut out = behind.to_vec();
        if let Some(bg) = self.surface_candidates("background") {
            out.extend(bg);
        }
        if matches!(part_name, "toolbar" | "hud")
            && let Some(canvas) = self.surface_candidates("canvas")
        {
            out.extend(canvas);
        }
        if matches!(part_name, "nav" | "rail")
            && let Some(sidebar) = self.surface_candidates("sidebar")
        {
            out.extend(sidebar);
        }
        out
    }

    fn worst_over(fg: &Oklch, surfaces: &[Surface]) -> Option<(f64, String)> {
        surfaces
            .iter()
            .map(|c| (contrast_over(fg, c.srgb), c.label.as_str()))
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
            .map(|(r, l)| (r, l.to_owned()))
    }

    fn composite_layer(
        color: &Oklch,
        extra_op: f64,
        under: &[Surface],
        label: &str,
    ) -> Vec<Surface> {
        let fg = oklch_srgb(color);
        let alpha = color.alpha.to_f64() * extra_op.clamp(0.0, 1.0);
        under
            .iter()
            .map(|bg| Surface {
                label: label.to_owned(),
                srgb: composite_srgb(fg, alpha, bg.srgb),
            })
            .collect()
    }

    fn fill_surfaces(
        &self,
        fill: &Value,
        extra_op: f64,
        under: &[Surface],
        path: &str,
    ) -> Vec<Surface> {
        match fill {
            Value::String(_) => self.resolve_color(fill).map_or_else(
                || under.to_vec(),
                |c| Self::composite_layer(&c, extra_op, under, &Self::color_label(fill, path)),
            ),
            Value::Object(map) if map.contains_key("image") => {
                let op = map.get("opacity").and_then(Value::as_f64).unwrap_or(1.0)
                    * extra_op.clamp(0.0, 1.0);
                let mut out = Vec::new();
                self.push_picture(
                    &mut out,
                    under,
                    map.get("image").and_then(Value::as_str),
                    op,
                    0.0,
                    path,
                );
                out
            }
            Value::Object(map)
                if matches!(
                    map.get("kind").and_then(Value::as_str),
                    Some("linear" | "radial" | "conic")
                ) =>
            {
                let Ok(grad) = Gradient::from_json(fill) else {
                    return under.to_vec();
                };
                let mut out = Vec::new();
                for (i, stop) in grad.stops.iter().enumerate() {
                    if let Some(c) = self.mv.color(&stop.color) {
                        out.extend(Self::composite_layer(
                            &c,
                            extra_op,
                            under,
                            &format!("{path}/stops/{i}/color"),
                        ));
                    }
                }
                if out.is_empty() { under.to_vec() } else { out }
            }
            Value::Object(map) if map.contains_key("kind") => {
                let mut out = Vec::new();
                if let Some(v) = map.get("color")
                    && let Some(c) = self.resolve_color(v)
                {
                    out.extend(Self::composite_layer(
                        &c,
                        extra_op,
                        under,
                        &Self::color_label(v, &format!("{path}/color")),
                    ));
                }
                if let Some(v) = map.get("color_2")
                    && let Some(c) = self.resolve_color(v)
                {
                    out.extend(Self::composite_layer(
                        &c,
                        extra_op,
                        under,
                        &Self::color_label(v, &format!("{path}/color_2")),
                    ));
                } else {
                    let solid = map.get("kind").and_then(Value::as_str) == Some("dither")
                        && map.get("level").and_then(Value::as_u64) == Some(100);
                    if !solid {
                        out.extend(under.iter().cloned());
                    }
                }
                if out.is_empty() { under.to_vec() } else { out }
            }
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_) => under.to_vec(),
        }
    }

    fn evaluate_block(
        &self,
        part_name: &str,
        spec: &PartSpec,
        block: &Map<String, Value>,
        path: &str,
        target: PartTarget<'_>,
    ) -> Option<Measured> {
        let behind = self.surface_candidates(target.surface)?;
        let (fg, fg_label) = match block.get("color") {
            Some(v) => (
                self.resolve_color(v)?,
                Self::color_label(v, &format!("{path}/color")),
            ),
            None => (self.mv.token_color(target.ink)?, target.ink.to_owned()),
        };
        let is_display = spec.flags.contains("display")
            && block
                .get("text")
                .and_then(|t| t.get("size"))
                .and_then(Value::as_str)
                .is_some_and(|s| self.display_steps.contains(s));
        let floor = if is_display {
            target
                .display_floor
                .unwrap_or_else(|| self.floor_value("display_text", 3.0))
        } else {
            target.floor
        };

        let glass_surfaces = block.get("glass").and_then(Value::as_object).map(|glass| {
            let mut gs = Vec::new();
            if let Some(v) = glass.get("fallback")
                && let Some(c) = self.resolve_color(v)
            {
                let label = Self::color_label(v, &format!("{path}/glass/fallback"));
                gs.extend(Self::composite_layer(&c, 1.0, &behind, &label));
            }
            if let Some(v) = glass.get("fill")
                && let Some(c) = self.resolve_color(v)
            {
                let glass_under = self.glass_behind(part_name, &behind);
                let label = Self::color_label(v, &format!("{path}/glass/fill"));
                gs.extend(Self::composite_layer(&c, 1.0, &glass_under, &label));
            }
            gs
        });
        let mut current = match glass_surfaces {
            Some(gs) if !gs.is_empty() => gs,
            _ => match block.get("background") {
                Some(bg) => self.fill_surfaces(bg, 1.0, &behind, &format!("{path}/background")),
                None => behind,
            },
        };
        let mut checked = Vec::new();

        if let Some(dec) = block.get("decoration").and_then(Value::as_object) {
            for layer_name in ["before", "after"] {
                let Some(layer) = dec.get(layer_name).and_then(Value::as_object) else {
                    continue;
                };
                if layer.contains_key("kind") {
                    continue;
                }
                let op = layer
                    .get("opacity")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                let lp = format!("{path}/decoration/{layer_name}");
                if let Some(fill) = layer.get("fill") {
                    checked.extend(self.fill_surfaces(fill, op, &current, &format!("{lp}/fill")));
                }
                if let Some(img) = layer.get("image") {
                    self.push_picture(
                        &mut checked,
                        &current,
                        img.as_str(),
                        op,
                        0.0,
                        &format!("{lp}/image"),
                    );
                }
            }
        }

        if let Some(shadow_val) = block.get("shadow") {
            let src = shadow_val
                .as_str()
                .map_or(Some(shadow_val), |k| self.mv.get("elevation", k));
            if let Some(src) = src
                && let Ok(list) = ShadowList::from_json(src)
            {
                for (i, layer) in list.0.iter().enumerate() {
                    if layer.inset
                        && layer.spread.to_f64() > 0.0
                        && let Some(c) = self.mv.color(&layer.color)
                    {
                        checked.extend(Self::composite_layer(
                            &c,
                            1.0,
                            &current,
                            &format!("{path}/shadow/{i}"),
                        ));
                    }
                }
            }
        }

        let marker_spec = block
            .get("marker")
            .and_then(Value::as_object)
            .and_then(|m| {
                let v = m.get("color")?;
                let c = self.resolve_color(v)?;
                let ms = Self::composite_layer(
                    &c,
                    1.0,
                    &current,
                    &Self::color_label(v, &format!("{path}/marker/color")),
                );
                let full_block = m.get("kind").and_then(Value::as_str) == Some("block")
                    && m.get("cover").and_then(Value::as_f64).unwrap_or(1.0) >= 1.0;
                Some((ms, full_block))
            });

        let surfaces = if let Some((ms, true)) = marker_spec {
            ms
        } else {
            let mut combined = if let Some(tape) = block.get("tape").and_then(Value::as_object)
                && let Some(v) = tape.get("color")
                && let Some(c) = self.resolve_color(v)
            {
                Self::composite_layer(
                    &c,
                    1.0,
                    &current,
                    &Self::color_label(v, &format!("{path}/tape/color")),
                )
            } else {
                current.extend(checked);
                current
            };
            if let Some((ms, false)) = marker_spec {
                combined.extend(ms);
            }
            combined
        };

        let (ratio, surface) = Self::worst_over(&fg, &surfaces)?;
        Some(Measured {
            mode: self.mode,
            color: fg_label,
            surface,
            part: Some(part_name.to_owned()),
            ratio,
            floor,
        })
    }

    fn contract_pairs(&self, parts: Option<&Map<String, Value>>, out: &mut Vec<Measured>) {
        for pair in &self.c.contrast.pairs {
            let floor = self.floor_value(&pair.floor, if pair.signal { 3.0 } else { 4.5 });
            let dfloor = pair
                .display_floor
                .as_deref()
                .and_then(|k| self.c.contrast.floors.get(k).copied());
            if let Some(part_name) = pair.part.as_deref()
                && let Some(spec) = self.c.parts.get(part_name)
                && let Some(base_block) = parts
                    .and_then(|p| p.get(part_name))
                    .and_then(|e| e.get("base"))
                    .and_then(Value::as_object)
            {
                let target = PartTarget {
                    ink: &pair.color,
                    surface: &pair.surface,
                    floor,
                    display_floor: dfloor,
                };
                if let Some(m) = self.evaluate_block(
                    part_name,
                    spec,
                    base_block,
                    &format!("theme.json#/parts/{part_name}/base"),
                    target,
                ) {
                    out.push(m);
                }
                continue;
            }
            if let (Some(fg), Some(surfaces)) = (
                self.mv.token_color(&pair.color),
                self.surface_candidates(&pair.surface),
            ) && let Some((ratio, surface)) = Self::worst_over(&fg, &surfaces)
            {
                out.push(Measured {
                    mode: self.mode,
                    color: pair.color.clone(),
                    surface,
                    part: pair.part.clone(),
                    ratio,
                    floor,
                });
            }
        }
    }

    fn derived_part_pairs(&self, parts: &Map<String, Value>, out: &mut Vec<Measured>) {
        let contract_parts: BTreeMap<&str, &ContrastPairSpec> = self
            .c
            .contrast
            .pairs
            .iter()
            .filter_map(|p| p.part.as_deref().map(|n| (n, p)))
            .collect();
        let text_floor = self.floor_value("text", 4.5);

        let empty = Map::new();
        for (part_name, entry_val) in parts {
            let (Some(spec), Some(entry)) = (self.c.parts.get(part_name), entry_val.as_object())
            else {
                continue;
            };
            let base = entry
                .get("base")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            let cp = contract_parts.get(part_name.as_str()).copied();
            let mut check = |block: &Map<String, Value>,
                             path: String,
                             facet: Option<(&str, &str)>| {
                if block_touches_contrast(block)
                    && let Some(target) = part_target(self, cp, part_name, facet, spec, text_floor)
                    && let Some(m) = self.evaluate_block(part_name, spec, block, &path, target)
                {
                    out.push(m);
                }
            };

            if cp.is_none() {
                check(base, format!("theme.json#/parts/{part_name}/base"), None);
            }
            for state in spec.states.iter().filter(|s| s.as_str() != "disabled") {
                if let Some(sb) = entry.get(state).and_then(Value::as_object) {
                    check(
                        &merge_blocks(base, sb),
                        format!("theme.json#/parts/{part_name}/{state}"),
                        None,
                    );
                }
            }
            for dim in &self.c.part_style.dimensions {
                let (Some(allowed), Some(dim_map)) = (
                    spec.dimension(dim),
                    entry.get(dim).and_then(Value::as_object),
                ) else {
                    continue;
                };
                for (val, sub) in dim_map {
                    let Some(sub_map) = sub.as_object().filter(|_| allowed.contains(val)) else {
                        continue;
                    };
                    let facet = Some((dim.as_str(), val.as_str()));
                    let facet_base = sub_map
                        .get("base")
                        .and_then(Value::as_object)
                        .map_or(Cow::Borrowed(base), |fb| Cow::Owned(merge_blocks(base, fb)));
                    if sub_map.contains_key("base") {
                        check(
                            &facet_base,
                            format!("theme.json#/parts/{part_name}/{dim}/{val}/base"),
                            facet,
                        );
                    }
                    for state in spec.states.iter().filter(|s| s.as_str() != "disabled") {
                        if let Some(sb) = sub_map.get(state).and_then(Value::as_object) {
                            let with_top = entry
                                .get(state)
                                .and_then(Value::as_object)
                                .map_or(Cow::Borrowed(facet_base.as_ref()), |ts| {
                                    Cow::Owned(merge_blocks(&facet_base, ts))
                                });
                            check(
                                &merge_blocks(&with_top, sb),
                                format!("theme.json#/parts/{part_name}/{dim}/{val}/{state}"),
                                facet,
                            );
                        }
                    }
                }
            }
        }
    }

    fn advisories(
        &self,
        base: &Map<String, Value>,
        theme: &Map<String, Value>,
        out: &mut Vec<Measured>,
    ) {
        let term_is_dark = match (
            self.surface_srgb("term-background"),
            self.mv.token_color("term-foreground"),
        ) {
            (Some(bg), Some(fg)) => {
                let fg_lum = if fg.alpha.to_f64() >= 1.0 {
                    luminance_oklch(&fg)
                } else {
                    luminance_srgb(composite_srgb(oklch_srgb(&fg), fg.alpha.to_f64(), bg))
                };
                match luminance_srgb(bg).total_cmp(&fg_lum) {
                    Ordering::Less => Some(true),
                    Ordering::Greater => Some(false),
                    Ordering::Equal => None,
                }
            }
            _ => None,
        };

        for pair in &self.c.contrast.advisories {
            if pair.surface == "term-background" {
                match (term_is_dark, pair.color.as_str()) {
                    (Some(true), "term-ansi-0") | (Some(false), "term-ansi-7" | "term-ansi-15") => {
                        continue;
                    }
                    _ => {}
                }
            }
            let floor = self.floor_value(&pair.floor, 3.0);
            if let (Some(fg), Some(surfaces)) = (
                self.mv.token_color(&pair.color),
                self.surface_candidates(&pair.surface),
            ) && let Some((ratio, surface)) = Self::worst_over(&fg, &surfaces)
                && ratio < floor - FLOOR_EPS
            {
                out.push(Measured {
                    mode: self.mode,
                    color: pair.color.clone(),
                    surface,
                    part: pair.part.clone(),
                    ratio,
                    floor,
                });
            }
        }
        self.edge_advisories(base, theme, out);
    }

    fn edge_advisories(
        &self,
        base: &Map<String, Value>,
        theme: &Map<String, Value>,
        out: &mut Vec<Measured>,
    ) {
        let Some(canvas) = self.surface_candidates("canvas") else {
            return;
        };
        let base_edges = base
            .get("graph")
            .and_then(|g| g.get("edges"))
            .and_then(Value::as_object);
        let theme_edges = theme
            .get("graph")
            .and_then(|g| g.get("edges"))
            .and_then(Value::as_object);
        if base_edges.is_none() && theme_edges.is_none() {
            return;
        }
        let floor = self.floor_value("signal", 3.0);
        let all = self.c.graph.edge_all.as_str();
        let mut record = |color_val: &Value, opacity: f64, path: String| {
            if let Some(mut color) = self.resolve_color(color_val) {
                scale_alpha(&mut color, opacity);
                if let Some((ratio, surface)) = Self::worst_over(&color, &canvas)
                    && ratio < floor - FLOOR_EPS
                {
                    out.push(Measured {
                        mode: self.mode,
                        color: path,
                        surface,
                        part: None,
                        ratio,
                        floor,
                    });
                }
            }
        };

        let pick = |kind: &str, state: Option<&str>, field: &str| {
            pick_edge_field(theme_edges, kind, all, state, field)
                .or_else(|| pick_edge_field(base_edges, kind, all, state, field))
        };
        for kind in &self.c.graph.edge_kinds {
            let idle_color = pick(kind, None, "color");
            let idle_op = pick(kind, None, "opacity")
                .and_then(Value::as_f64)
                .unwrap_or(1.0);
            if let Some(cv) = idle_color {
                record(cv, idle_op, format!("theme.json#/graph/edges/{kind}"));
            }
            for state in &self.c.graph.edge_states {
                let sc = pick(kind, Some(state), "color");
                let so = pick(kind, Some(state), "opacity").and_then(Value::as_f64);
                if (sc.is_some() || so.is_some())
                    && let Some(cv) = sc.or(idle_color)
                {
                    record(
                        cv,
                        so.unwrap_or(idle_op),
                        format!("theme.json#/graph/edges/{kind}/{state}"),
                    );
                }
            }
        }
    }
}

fn pick_edge_field<'v>(
    edges: Option<&'v Map<String, Value>>,
    kind: &str,
    all: &str,
    state: Option<&str>,
    field: &str,
) -> Option<&'v Value> {
    let map = edges?;
    let get = |entry: &str| {
        let obj = map.get(entry)?.as_object()?;
        match state {
            Some(st) => obj.get(st)?.as_object()?.get(field),
            None => obj.get(field),
        }
    };
    get(kind).or_else(|| get(all))
}

fn scale_alpha(color: &mut Oklch, factor: f64) {
    if let Ok(d) =
        Decimal::from_f64((color.alpha.to_f64() * factor.clamp(0.0, 1.0)).clamp(0.0, 1.0))
    {
        color.alpha = d;
    }
}

fn part_target<'a>(
    eval: &ModeEval<'a>,
    cp: Option<&'a ContrastPairSpec>,
    part: &str,
    facet: Option<(&str, &str)>,
    spec: &PartSpec,
    text_floor: f64,
) -> Option<PartTarget<'a>> {
    if let Some(p) = cp {
        return Some(PartTarget {
            ink: &p.color,
            surface: &p.surface,
            floor: eval.floor_value(&p.floor, if p.signal { 3.0 } else { 4.5 }),
            display_floor: p
                .display_floor
                .as_deref()
                .and_then(|k| eval.c.contrast.floors.get(k).copied()),
        });
    }
    let (ink, surface) = default_part_pair(part, facet, spec)?;
    Some(PartTarget {
        ink,
        surface,
        floor: text_floor,
        display_floor: spec
            .flags
            .contains("display")
            .then(|| eval.floor_value("display_text", 3.0)),
    })
}

fn default_part_pair(
    part: &str,
    facet: Option<(&str, &str)>,
    spec: &PartSpec,
) -> Option<(&'static str, &'static str)> {
    let text_or_glass = spec.flags.contains("text") || spec.flags.contains("glass");
    match part {
        "button" => Some(match facet {
            Some(("variant", "primary")) => ("primary-foreground", "primary"),
            Some(("variant", "secondary")) => ("secondary-foreground", "secondary"),
            Some(("variant", "danger")) => ("destructive-foreground", "destructive"),
            _ => ("foreground", "background"),
        }),
        "badge" => Some(match facet {
            Some(("variant", "default")) => ("primary-foreground", "primary"),
            Some(("variant", "secondary")) => ("secondary-foreground", "secondary"),
            _ => ("foreground", "background"),
        }),
        "nav" | "nav-header" | "nav-item" | "nav-section-label" | "rail" => {
            Some(("sidebar-foreground", "sidebar"))
        }
        "dock" | "page" | "page-header" | "page-title" | "section-heading" | "link" | "row"
        | "tab" | "table-cell" | "empty" | "field-label" => Some(("foreground", "background")),
        "card" | "card-header" | "panel" | "drawer" | "board-card" | "alert" | "node-header"
        | "node-footer" | "timeline-item" | "chat-bubble" | "diff-line" | "view-heading"
        | "matrix-cell" | "step-rail-node" | "turn-node" | "chip" | "pill" | "kbd"
        | "token-chip" | "port-pill" | "status" | "toggle-item" => {
            Some(("card-foreground", "card"))
        }
        "popover" | "menu" | "menu-item" | "dialog" | "tooltip" | "toast" | "toolbar" | "hud" => {
            Some(("popover-foreground", "popover"))
        }
        "field" => Some(("foreground", "field")),
        "code" => Some(("foreground", "muted")),
        _ if text_or_glass => Some(("foreground", "background")),
        _ => None,
    }
}

fn block_touches_contrast(block: &Map<String, Value>) -> bool {
    [
        "color",
        "background",
        "glass",
        "marker",
        "tape",
        "decoration",
        "shadow",
    ]
    .iter()
    .any(|k| block.get(*k).is_some_and(|v| v != &Value::Bool(false)))
}

fn merge_blocks(lower: &Map<String, Value>, upper: &Map<String, Value>) -> Map<String, Value> {
    let mut merged = lower.clone();
    for (k, v) in upper {
        if v == &Value::Bool(false) {
            merged.remove(k);
        } else {
            merged.insert(k.clone(), v.clone());
        }
    }
    merged
}

/// Full contrast check for [`crate::theme_pack::check_theme_pack`]: evaluates every contract pair,
/// every derived part-style/effect pair, backdrops/pictures and all advisories across every mode.
///
/// # Errors
/// [`ThemePackRefusal::LowContrast`] for the lowest-ratio required pair under its floor.
pub fn check_contrast(input: &ContrastInput<'_>) -> Result<ContrastReport, ThemePackRefusal> {
    let parts = input.theme.get("parts").and_then(Value::as_object);
    let art = input.theme.get("art").and_then(Value::as_object);
    let (mut required, mut advisories) = (Vec::new(), Vec::new());

    for mv in input.modes {
        let eval = ModeEval::new(input.contract, mv, art, input.pictures);
        eval.contract_pairs(parts, &mut required);
        if let Some(parts) = parts {
            eval.derived_part_pairs(parts, &mut required);
        }
        eval.advisories(input.base, input.theme, &mut advisories);
    }

    sort_measured(&mut required);
    sort_measured(&mut advisories);

    if let Some(worst_fail) = required.iter().find(|m| !m.passes()) {
        return Err(ThemePackRefusal::LowContrast {
            pair: worst_fail.to_result(),
        });
    }

    required.truncate(THEME_REPORT_MAX_LISTED);
    advisories.truncate(THEME_REPORT_MAX_LISTED);
    Ok(ContrastReport {
        contrast: required.into_iter().map(|m| m.to_result()).collect(),
        advisories: advisories.into_iter().map(|m| m.to_result()).collect(),
    })
}

/// Required contrast pairs of the contract and derived part styles, lowest ratio first.
/// Called by [`crate::theme_compile::compile_theme`].
#[must_use]
pub fn contrast(view: &ContrastView<'_>) -> Vec<ThemeContrastResult> {
    let mut required = Vec::new();
    for mv in view.modes {
        let eval = ModeEval::new(view.contract, mv, view.art, None);
        eval.contract_pairs(view.parts, &mut required);
        if let Some(parts) = view.parts {
            eval.derived_part_pairs(parts, &mut required);
        }
    }
    sort_measured(&mut required);
    required.truncate(THEME_REPORT_MAX_LISTED);
    required.into_iter().map(|m| m.to_result()).collect()
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::json;

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    const CONTRACT: &[u8] = include_bytes!("../../../definitions/theme-contract.json");
    const BASE_THEME: &[u8] = include_bytes!("../../../definitions/themes/base/theme.json");

    fn load() -> Result<(ThemeContract, Map<String, Value>), Box<dyn Error>> {
        let contract = ThemeContract::from_slice(CONTRACT)?;
        let base: Value = serde_json::from_slice(BASE_THEME)?;
        Ok((contract, base.as_object().cloned().ok_or("base")?))
    }

    fn eval_theme(
        theme: Value,
        pictures: Option<&BTreeMap<String, DecodedPicture>>,
    ) -> Result<Result<ContrastReport, ThemePackRefusal>, Box<dyn Error>> {
        let (contract, base) = load()?;
        let theme_map = theme.as_object().cloned().ok_or("theme")?;
        let modes = vec![
            ModeValues::new(&contract, &base, &theme_map, "light"),
            ModeValues::new(&contract, &base, &theme_map, "dark"),
        ];
        Ok(check_contrast(&ContrastInput {
            contract: &contract,
            modes: &modes,
            base: &base,
            theme: &theme_map,
            pictures,
        }))
    }

    #[test]
    fn base_theme_passes_all_required_pairs_and_matches_theme_tokens_ratios() -> TestResult {
        let (contract, base) = load()?;
        let empty = Map::new();
        let light = ModeValues::new(&contract, &base, &empty, "light");
        let dark = ModeValues::new(&contract, &base, &empty, "dark");
        let modes = vec![light.clone(), dark.clone()];

        let report = check_contrast(&ContrastInput {
            contract: &contract,
            modes: &modes,
            base: &base,
            theme: &empty,
            pictures: None,
        })
        .map_err(|r| format!("base refused: {r:?}"))?;

        assert!(!report.contrast.is_empty());
        let ratios: Vec<f64> = report
            .contrast
            .iter()
            .filter_map(|r| r.ratio.as_f64())
            .collect();
        assert!(ratios.windows(2).all(|w| w[0] <= w[1] + 1e-9));

        let fifteen = [
            ("foreground", "background"),
            ("foreground", "canvas"),
            ("card-foreground", "card"),
            ("popover-foreground", "popover"),
            ("sidebar-foreground", "sidebar"),
            ("secondary-foreground", "secondary"),
            ("accent-foreground", "accent"),
            ("muted-foreground", "muted"),
            ("muted-foreground", "background"),
            ("muted-foreground", "card"),
            ("muted-foreground", "popover"),
            ("primary-foreground", "primary"),
            ("primary-solid-foreground", "primary-solid"),
            ("destructive-foreground", "destructive"),
            ("primary", "background"),
        ];
        for mv in [&light, &dark] {
            for (fg_key, bg_key) in fifteen {
                let fg = mv.token_color(fg_key).ok_or(fg_key)?;
                let bg = mv.token_color(bg_key).ok_or(bg_key)?;
                let r = contrast_ratio(luminance_oklch(&fg), luminance_oklch(&bg));
                assert!(r >= 7.0, "{} {fg_key}/{bg_key} = {r:.3}", mv.mode);
            }
        }
        // High-contrast plain base keeps every signal well above 3:1 on its surfaces.
        for mv in [&light, &dark] {
            for signal in [
                "status-idle",
                "status-running",
                "status-success",
                "status-warning",
                "status-error",
                "status-accent",
                "ring",
            ] {
                let fg = mv.token_color(signal).ok_or(signal)?;
                for surface in ["background", "card", "popover"] {
                    let bg = mv.token_color(surface).ok_or(surface)?;
                    let r = contrast_ratio(luminance_oklch(&fg), luminance_oklch(&bg));
                    assert!(r >= 3.0, "{} {signal}/{surface} = {r:.3}", mv.mode);
                }
            }
        }

        // Terminal ANSI advisories under 3:1 are reported without refusal; sink-in colors excluded.
        assert!(!report.advisories.is_empty());
        assert!(!report.advisories.iter().any(|a| {
            a.mode == ThemePackMode::Dark
                && a.color == "term-ansi-0"
                && a.surface == "term-background"
        }));
        assert!(!report.advisories.iter().any(|a| {
            a.mode == ThemePackMode::Light
                && matches!(a.color.as_str(), "term-ansi-7" | "term-ansi-15")
                && a.surface == "term-background"
        }));
        assert!(report.advisories.iter().any(|a| {
            a.mode == ThemePackMode::Light
                && a.color == "term-ansi-10"
                && a.surface == "term-background"
        }));
        Ok(())
    }

    #[test]
    fn low_contrast_text_and_signal_tokens_are_refused() -> TestResult {
        let low_text = eval_theme(
            json!({ "tokens": { "light": { "color": { "foreground": "oklch(0.75 0 0)" } } } }),
            None,
        )?;
        assert!(matches!(
            low_text,
            Err(ThemePackRefusal::LowContrast { ref pair })
                if pair.mode == ThemePackMode::Light
                    && pair.color == "foreground"
                    && pair.floor.as_f64() == Some(4.5)
                    && pair.ratio.as_f64().is_some_and(|r| r < 4.5)
        ));

        let low_signal = eval_theme(
            json!({ "tokens": { "dark": { "color": { "ring": "oklch(0.25 0.02 270)" } } } }),
            None,
        )?;
        assert!(matches!(
            low_signal,
            Err(ThemePackRefusal::LowContrast { ref pair })
                if pair.mode == ThemePackMode::Dark
                    && pair.color == "ring"
                    && pair.floor.as_f64() == Some(3.0)
                    && pair.ratio.as_f64().is_some_and(|r| r < 3.0)
        ));

        // Failing ratio near floor is never rounded up to >= floor.
        assert!(format_ratio(4.499, 4.5).as_f64().is_some_and(|v| v < 4.5));
        Ok(())
    }

    #[test]
    fn repeated_status_colors_pass_when_each_meets_the_signal_floor() -> TestResult {
        let same_green = eval_theme(
            json!({ "tokens": {
                "light": { "color": {
                    "status-running": "oklch(0.50 0.14 160)",
                    "status-success": "oklch(0.50 0.14 160)",
                    "status-warning": "oklch(0.50 0.19 25)",
                    "status-error": "oklch(0.50 0.19 25)"
                } },
                "dark": { "color": {
                    "status-running": "oklch(0.78 0.14 160)",
                    "status-success": "oklch(0.78 0.14 160)",
                    "status-warning": "oklch(0.72 0.18 25)",
                    "status-error": "oklch(0.72 0.18 25)"
                } }
            } }),
            None,
        )?;
        assert!(same_green.is_ok(), "{same_green:?}");
        Ok(())
    }

    #[test]
    fn status_words_follow_their_status_color_and_are_advised_under_the_text_floor() -> TestResult {
        // A light error at about 3.4:1 on background: a signal that passes, words that do not read.
        let quiet = json!({ "tokens": { "light": { "color": {
            "background": "oklch(0.985 0 0)",
            "status-error": "oklch(0.60 0.19 27)"
        } } } });
        let (contract, base) = load()?;
        let theme_map = quiet.as_object().cloned().ok_or("theme")?;
        let light = ModeValues::new(&contract, &base, &theme_map, "light");
        // A pack that leaves the text color out gets its own status color (base: {color.status-error}).
        assert_eq!(
            light.token_color("status-error-text"),
            light.token_color("status-error")
        );

        let report = eval_theme(quiet.clone(), None)?.map_err(|r| format!("refused: {r:?}"))?;
        let advised: Vec<_> = report
            .advisories
            .iter()
            .filter(|a| a.mode == ThemePackMode::Light && a.color == "status-error-text")
            .collect();
        assert!(!advised.is_empty(), "{:?}", report.advisories);
        assert!(advised.iter().all(|a| a.floor.as_f64() == Some(4.5)
            && a.ratio.as_f64().is_some_and(|r| (3.0..4.5).contains(&r))));

        // The pack sets a darker word color: the advisory goes, the signal keeps its own color.
        let mut tuned = quiet;
        tuned["tokens"]["light"]["color"]["status-error-text"] = json!("oklch(0.45 0.16 27)");
        let report = eval_theme(tuned, None)?.map_err(|r| format!("refused: {r:?}"))?;
        assert!(
            !report
                .advisories
                .iter()
                .any(|a| a.color == "status-error-text")
        );

        // A word color under the signal floor, the floor its status color meets, is refused.
        let washed = eval_theme(
            json!({ "tokens": { "dark": { "color": { "status-running-text": "oklch(0.30 0.05 240)" } } } }),
            None,
        )?;
        assert!(matches!(
            washed,
            Err(ThemePackRefusal::LowContrast { ref pair })
                if pair.mode == ThemePackMode::Dark
                    && pair.color == "status-running-text"
                    && pair.floor.as_f64() == Some(3.0)
        ));
        Ok(())
    }

    #[test]
    fn display_parts_pass_at_3_to_1_when_set_at_a_display_step() -> TestResult {
        let mid_gray = "oklch(0.60 0 0)";
        let without_display = eval_theme(
            json!({ "parts": { "hero-value": { "base": { "color": mid_gray } } } }),
            None,
        )?;
        assert!(matches!(
            without_display,
            Err(ThemePackRefusal::LowContrast { ref pair })
                if pair.part.as_deref() == Some("hero-value")
                    && pair.floor.as_f64() == Some(4.5)
        ));

        let with_display = eval_theme(
            json!({ "parts": { "hero-value": { "base": {
                "color": mid_gray,
                "text": { "size": "display-1" }
            } } } }),
            None,
        )?;
        assert!(with_display.is_ok(), "{with_display:?}");
        Ok(())
    }

    #[test]
    fn glass_pattern_gradient_marker_tape_shadow_and_states_are_checked() -> TestResult {
        // Glass: bad fallback fails even when translucent fill passes.
        let bad_fallback = eval_theme(
            json!({ "parts": { "panel": { "base": {
                "glass": { "fill": "{color.card} / 0.8", "fallback": "{color.foreground}" }
            } } } }),
            None,
        )?;
        assert!(
            matches!(bad_fallback, Err(ThemePackRefusal::LowContrast { ref pair }) if pair.part.as_deref() == Some("panel"))
        );

        // Pattern: failing second color fails contrast; solid dither (100) checks only `color`.
        let bad_pattern = eval_theme(
            json!({ "parts": { "card": { "base": {
                "background": { "kind": "stripes", "color": "{color.card}", "color_2": "{color.card-foreground}" }
            } } } }),
            None,
        )?;
        assert!(
            matches!(bad_pattern, Err(ThemePackRefusal::LowContrast { ref pair }) if pair.part.as_deref() == Some("card"))
        );

        // Gradient: failing middle stop is caught even when ends pass.
        let bad_gradient = eval_theme(
            json!({ "parts": { "card": { "base": {
                "background": {
                    "kind": "linear",
                    "stops": [
                        { "color": "{color.card}" },
                        { "color": "{color.card-foreground}" },
                        { "color": "{color.card}" }
                    ]
                }
            } } } }),
            None,
        )?;
        assert!(
            matches!(bad_gradient, Err(ThemePackRefusal::LowContrast { ref pair }) if pair.part.as_deref() == Some("card"))
        );

        // Marker: failing marker color fails; partial cover also checks underlying fill.
        let bad_marker = eval_theme(
            json!({ "parts": { "nav-item": { "base": {
                "marker": { "kind": "block", "color": "{color.sidebar-foreground}", "cover": 1 }
            } } } }),
            None,
        )?;
        assert!(
            matches!(bad_marker, Err(ThemePackRefusal::LowContrast { ref pair }) if pair.part.as_deref() == Some("nav-item"))
        );

        // Partial marker cover (< 1) still checks the uncovered background fill.
        let partial_marker = eval_theme(
            json!({ "parts": { "nav-item": { "base": {
                "color": "oklch(0.985 0 0)",
                "background": "oklch(0.95 0 0)",
                "marker": { "kind": "block", "color": "oklch(0.18 0 0)", "cover": 0.6 }
            } } } }),
            None,
        )?;
        assert!(
            matches!(partial_marker, Err(ThemePackRefusal::LowContrast { ref pair }) if pair.part.as_deref() == Some("nav-item"))
        );

        // Tape: dark text on dark tape fails.
        let bad_tape = eval_theme(
            json!({ "parts": { "edge-label": { "base": {
                "color": "oklch(0.18 0 0)",
                "tape": { "color": "oklch(0.22 0 0)" }
            } } } }),
            None,
        )?;
        assert!(
            matches!(bad_tape, Err(ThemePackRefusal::LowContrast { ref pair }) if pair.part.as_deref() == Some("edge-label"))
        );

        // Covering inset shadow (`spread > 0`) with same color as text fails.
        let bad_inset = eval_theme(
            json!({ "parts": { "button": { "base": {
                "shadow": [{ "inset": true, "spread": 24, "color": "{color.foreground}" }]
            } } } }),
            None,
        )?;
        assert!(
            matches!(bad_inset, Err(ThemePackRefusal::LowContrast { ref pair }) if pair.part.as_deref() == Some("button"))
        );

        // Variant + state inheritance catches unreadable hover state; disabled opacity is exempt.
        let bad_hover = eval_theme(
            json!({ "parts": { "button": { "variant": { "primary": {
                "hover": { "background": "{color.primary-foreground}" }
            } } } } }),
            None,
        )?;
        assert!(
            matches!(bad_hover, Err(ThemePackRefusal::LowContrast { ref pair }) if pair.part.as_deref() == Some("button"))
        );

        let disabled_ok = eval_theme(
            json!({ "parts": { "button": { "disabled": { "opacity": 0.35 } } } }),
            None,
        )?;
        assert!(disabled_ok.is_ok(), "{disabled_ok:?}");
        Ok(())
    }

    #[test]
    fn picture_extremes_trim_stray_pixels_and_drifting_backdrop_checks_both_stills() -> TestResult {
        // 200 pixels: 199 dark charcoal + 1 pure white stray pixel (0.5% = 1 pixel trimmed).
        let mut dark_pixels = vec![[20u8, 22, 26, 255]; 199];
        dark_pixels.push([255, 255, 255, 255]);
        let surface = Srgb::from_u8(20, 22, 26);
        let extremes = picture_surface_extremes(surface, 1.0, 0.0, 0.005, Some(&dark_pixels));
        assert!(
            (extremes.lightest - extremes.darkest).abs() < 1e-9,
            "{extremes:?}"
        );

        // 5% bright band (10 white pixels out of 200) survives the 0.5% trim.
        let mut banded = vec![[20u8, 22, 26, 255]; 190];
        banded.extend(std::iter::repeat_n([255u8, 255, 255, 255], 10));
        let banded_ext = picture_surface_extremes(surface, 1.0, 0.0, 0.005, Some(&banded));
        assert!(banded_ext.lightest > 0.95, "{banded_ext:?}");

        let (contract, base) = load()?;
        let theme = json!({
            "art": { "backdrop.app": {
                "image": "still_a",
                "drift": "slow",
                "drift_image": "still_b",
                "opacity": 1.0,
                "dim": 0.0
            } }
        });
        let theme_map = theme.as_object().cloned().ok_or("theme")?;
        let dark_only = vec![ModeValues::new(&contract, &base, &theme_map, "dark")];

        // Both stills dark -> passes.
        let both_dark = BTreeMap::from([
            (
                "still_a".to_owned(),
                DecodedPicture {
                    pixels: dark_pixels.clone(),
                },
            ),
            (
                "still_b".to_owned(),
                DecodedPicture {
                    pixels: dark_pixels.clone(),
                },
            ),
        ]);
        assert!(
            check_contrast(&ContrastInput {
                contract: &contract,
                modes: &dark_only,
                base: &base,
                theme: &theme_map,
                pictures: Some(&both_dark),
            })
            .is_ok()
        );

        // Second drifting still has a bright band -> fails even though first still passes!
        let bad_drift = BTreeMap::from([
            (
                "still_a".to_owned(),
                DecodedPicture {
                    pixels: dark_pixels,
                },
            ),
            ("still_b".to_owned(), DecodedPicture { pixels: banded }),
        ]);
        let drift_fail = check_contrast(&ContrastInput {
            contract: &contract,
            modes: &dark_only,
            base: &base,
            theme: &theme_map,
            pictures: Some(&bad_drift),
        });
        assert!(matches!(
            drift_fail,
            Err(ThemePackRefusal::LowContrast { ref pair }) if pair.surface.contains("backdrop.app")
        ));

        // Without decoded pixels, analytic worst case `[black, white]` at opacity 1.0 refuses.
        let worst = check_contrast(&ContrastInput {
            contract: &contract,
            modes: &dark_only,
            base: &base,
            theme: &theme_map,
            pictures: None,
        });
        assert!(matches!(worst, Err(ThemePackRefusal::LowContrast { .. })));
        Ok(())
    }

    #[test]
    fn graph_edge_advisories_measure_drawn_opacity_without_refusing() -> TestResult {
        let report = eval_theme(
            json!({
                "graph": {
                    "edges": {
                        "loop": { "color": "{color.status-warning}", "opacity": 0.3 }
                    }
                }
            }),
            None,
        )?
        .map_err(|r| format!("unexpected refusal: {r:?}"))?;

        assert!(report.advisories.iter().any(|a| {
            a.color == "theme.json#/graph/edges/loop"
                && a.surface == "canvas"
                && a.floor.as_f64() == Some(3.0)
                && a.ratio.as_f64().is_some_and(|r| r < 3.0)
        }));
        Ok(())
    }

    #[test]
    fn glass_fill_is_checked_against_backdrop_behind_panel_toolbar_and_nav() -> TestResult {
        let (contract, base) = load()?;
        let white_pic = BTreeMap::from([(
            "bright".to_owned(),
            DecodedPicture {
                pixels: vec![[255, 255, 255, 255]; 16],
            },
        )]);
        let dark_pic = BTreeMap::from([(
            "bright".to_owned(),
            DecodedPicture {
                pixels: vec![[20, 22, 26, 255]; 16],
            },
        )]);

        // `panel` (default surface `card`) with low-alpha glass over a bright `backdrop.app`:
        // raise `status-idle`/`muted-foreground` so every global `background` pair passes,
        // proving `panel`'s `glass.fill` itself fails against `backdrop.app` even when its
        // opaque `fallback` (`card`) passes.
        let panel_only = json!({
            "tokens": { "dark": { "color": {
                "status-idle": "oklch(0.92 0 0)",
                "muted-foreground": "oklch(0.92 0 0)"
            } } },
            "art": { "backdrop.app": { "image": "bright", "opacity": 0.25, "dim": 0.0 } },
            "parts": { "panel": { "base": {
                "color": "oklch(0.68 0 0)",
                "glass": { "fill": "{color.card} / 0.1", "fallback": "{color.card}" }
            } } }
        });
        let panel_only_map = panel_only.as_object().cloned().ok_or("panel_only")?;
        let dark_panel_only = vec![ModeValues::new(&contract, &base, &panel_only_map, "dark")];
        assert!(
            check_contrast(&ContrastInput {
                contract: &contract,
                modes: &dark_panel_only,
                base: &base,
                theme: &panel_only_map,
                pictures: Some(&dark_pic),
            })
            .is_ok()
        );
        let panel_glass_fail = check_contrast(&ContrastInput {
            contract: &contract,
            modes: &dark_panel_only,
            base: &base,
            theme: &panel_only_map,
            pictures: Some(&white_pic),
        });
        assert!(
            matches!(
                panel_glass_fail,
                Err(ThemePackRefusal::LowContrast { ref pair })
                    if pair.part.as_deref() == Some("panel")
            ),
            "{panel_glass_fail:?}"
        );

        // `toolbar` (default surface `popover`) with low-alpha glass over a bright
        // `backdrop.canvas` fails on `toolbar`, while passing over dark `backdrop.canvas`.
        let toolbar_theme = json!({
            "tokens": { "dark": { "color": { "muted-foreground": "oklch(0.92 0 0)" } } },
            "art": { "backdrop.canvas": { "image": "bright", "opacity": 0.25, "dim": 0.0 } },
            "parts": { "toolbar": { "base": {
                "color": "oklch(0.68 0 0)",
                "glass": { "fill": "{color.popover} / 0.1", "fallback": "{color.popover}" }
            } } }
        });
        let toolbar_map = toolbar_theme.as_object().cloned().ok_or("toolbar")?;
        let dark_toolbar = vec![ModeValues::new(&contract, &base, &toolbar_map, "dark")];
        assert!(
            check_contrast(&ContrastInput {
                contract: &contract,
                modes: &dark_toolbar,
                base: &base,
                theme: &toolbar_map,
                pictures: Some(&dark_pic),
            })
            .is_ok()
        );
        let toolbar_fail = check_contrast(&ContrastInput {
            contract: &contract,
            modes: &dark_toolbar,
            base: &base,
            theme: &toolbar_map,
            pictures: Some(&white_pic),
        });
        assert!(
            matches!(
                toolbar_fail,
                Err(ThemePackRefusal::LowContrast { ref pair })
                    if pair.part.as_deref() == Some("toolbar")
            ),
            "{toolbar_fail:?}"
        );

        // `nav` (default surface `sidebar`) with low-alpha glass over a bright `backdrop.nav`
        // fails on `nav`, while passing over dark `backdrop.nav`.
        let nav_theme = json!({
            "art": { "backdrop.nav": { "image": "bright", "opacity": 0.25, "dim": 0.0 } },
            "parts": { "nav": { "base": {
                "color": "oklch(0.68 0 0)",
                "glass": { "fill": "{color.sidebar} / 0.1", "fallback": "{color.sidebar}" }
            } } }
        });
        let nav_map = nav_theme.as_object().cloned().ok_or("nav")?;
        let dark_nav = vec![ModeValues::new(&contract, &base, &nav_map, "dark")];
        assert!(
            check_contrast(&ContrastInput {
                contract: &contract,
                modes: &dark_nav,
                base: &base,
                theme: &nav_map,
                pictures: Some(&dark_pic),
            })
            .is_ok()
        );
        let nav_fail = check_contrast(&ContrastInput {
            contract: &contract,
            modes: &dark_nav,
            base: &base,
            theme: &nav_map,
            pictures: Some(&white_pic),
        });
        assert!(
            matches!(
                nav_fail,
                Err(ThemePackRefusal::LowContrast { ref pair })
                    if pair.part.as_deref() == Some("nav")
            ),
            "{nav_fail:?}"
        );
        Ok(())
    }

    #[test]
    fn translucent_surface_tokens_are_checked_over_backdrop_app() -> TestResult {
        let (contract, base) = load()?;
        let white_pic = BTreeMap::from([(
            "bright".to_owned(),
            DecodedPicture {
                pixels: vec![[255, 255, 255, 255]; 16],
            },
        )]);
        let dark_pic = BTreeMap::from([(
            "bright".to_owned(),
            DecodedPicture {
                pixels: vec![[20, 22, 26, 255]; 16],
            },
        )]);

        // Translucent `card` (`alpha = 0.2`) lets a bright `backdrop.app` bleed through;
        // passes over dark backdrop, fails `card-foreground` on `card (background (backdrop.app))`
        // over bright backdrop (while all `background` pairs pass).
        let card_theme = json!({
            "tokens": { "dark": { "color": {
                "status-idle": "oklch(0.92 0 0)",
                "muted-foreground": "oklch(0.92 0 0)",
                "primary": "oklch(0.90 0.08 278)",
                "card": "oklch(0.198 0.017 274 / 0.2)",
                "card-foreground": "oklch(0.68 0 0)"
            } } },
            "art": { "backdrop.app": { "image": "bright", "opacity": 0.25, "dim": 0.0 } }
        });
        let card_map = card_theme.as_object().cloned().ok_or("card")?;
        let dark_card = vec![ModeValues::new(&contract, &base, &card_map, "dark")];
        assert!(
            check_contrast(&ContrastInput {
                contract: &contract,
                modes: &dark_card,
                base: &base,
                theme: &card_map,
                pictures: Some(&dark_pic),
            })
            .is_ok()
        );
        let card_fail = check_contrast(&ContrastInput {
            contract: &contract,
            modes: &dark_card,
            base: &base,
            theme: &card_map,
            pictures: Some(&white_pic),
        });
        assert!(
            matches!(
                card_fail,
                Err(ThemePackRefusal::LowContrast { ref pair })
                    if pair.surface.contains("card") && pair.surface.contains("backdrop.app")
            ),
            "{card_fail:?}"
        );

        // Translucent `field` (`alpha = 0.26`) styled with text color
        // over a bright `backdrop.app` is refused on `field`.
        let field_theme = json!({
            "tokens": { "dark": { "color": {
                "field": "oklch(0 0 0 / 0.26)",
                "status-idle": "oklch(0.92 0 0)",
                "muted-foreground": "oklch(0.92 0 0)",
                "primary": "oklch(0.90 0.08 278)"
            } } },
            "art": { "backdrop.app": { "image": "bright", "opacity": 0.25, "dim": 0.0 } },
            "parts": { "field": { "base": { "color": "oklch(0.66 0 0)" } } }
        });
        let field_map = field_theme.as_object().cloned().ok_or("field")?;
        let dark_field = vec![ModeValues::new(&contract, &base, &field_map, "dark")];
        assert!(
            check_contrast(&ContrastInput {
                contract: &contract,
                modes: &dark_field,
                base: &base,
                theme: &field_map,
                pictures: Some(&dark_pic),
            })
            .is_ok()
        );
        let field_fail = check_contrast(&ContrastInput {
            contract: &contract,
            modes: &dark_field,
            base: &base,
            theme: &field_map,
            pictures: Some(&white_pic),
        });
        assert!(
            matches!(
                field_fail,
                Err(ThemePackRefusal::LowContrast { ref pair })
                    if pair.part.as_deref() == Some("field")
                        && pair.surface.contains("backdrop.app")
            ),
            "{field_fail:?}"
        );
        Ok(())
    }
}

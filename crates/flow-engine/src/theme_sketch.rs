//! Seeded hand-drawn strokes for theme frames and marks (EPC-025, build plan §B.2, ENGINE-04).
//!
//! [`sketch`] turns a kind, a box, a seed, a wobble, a width and a pressure into checked
//! [`PathData`]: ink's pencil frames, galley's proof marks, bitfire's pixel brush ring. One input
//! gives one text on every platform: SplitMix64 drives the randomness, the geometry uses only
//! `+ - * /`, `sqrt`, `floor`, `round` and a fixed polynomial for sine, all exact in IEEE 754.

use std::fmt::Write as _;

use crate::theme_values::{Decimal, MAX_PATH_BYTES, PathData, ValueError, ViewBox};

/// How far a hand carries a line past a corner, at most, in px.
pub const OVERRUN: f64 = 1.5;
/// The largest pixel of a pixel-stepped sketch, in px.
pub const MAX_CELL: u8 = 8;
/// The most pixels a side of a pixel-stepped sketch may hold, overshoot included.
pub const MAX_CELLS: f64 = 160.0;
// A side of the box and its corner, and the contract's wobble, width and pressure (§B.2).
const SIDE: [f64; 2] = [4.0, 512.0];
const ORIGIN: [f64; 2] = [-512.0, 512.0];
const WOBBLE: [f64; 2] = [0.0, 3.0];
const WIDTH: [f64; 2] = [1.0, 3.0];
const PRESSURE: [f64; 2] = [0.0, 1.0];
/// Detail levels tried in turn until the path fits in [`MAX_PATH_BYTES`].
const DENSITIES: [f64; 6] = [1.0, 0.75, 0.55, 0.4, 0.3, 0.2];

/// What is drawn: the theme contract's `frame.sketch.kind` and `mark.kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SketchKind {
    /// Four sides, each its own stroke, crossing at the corners.
    Box,
    /// The same sides cut into dashes, a dash on every corner.
    DashedBox,
    Underline,
    DoubleUnderline,
    Squiggle,
    /// An ellipse touching the box that closes past its start.
    Ring,
    /// A ring drawn with a flat brush: thick across, thin down.
    BrushRing,
    Arrow,
}

impl SketchKind {
    pub const ALL: [Self; 8] = [
        Self::Box,
        Self::DashedBox,
        Self::Underline,
        Self::DoubleUnderline,
        Self::Squiggle,
        Self::Ring,
        Self::BrushRing,
        Self::Arrow,
    ];

    /// The name the theme contract gives the kind.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Box => "box",
            Self::DashedBox => "dashed-box",
            Self::Underline => "underline",
            Self::DoubleUnderline => "double-underline",
            Self::Squiggle => "squiggle",
            Self::Ring => "ring",
            Self::BrushRing => "brush-ring",
            Self::Arrow => "arrow",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// How the stroke is put down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Grain {
    /// A smooth line or a filled pencil outline.
    Hand,
    /// The same stroke sampled to square pixels of `cell` px (1 to [`MAX_CELL`]) on a grid from
    /// the top-left corner of [`Sketch::reach`]: bitfire's brush.
    Pixel { cell: u8 },
}

/// The input of [`sketch`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SketchSpec {
    pub kind: SketchKind,
    /// The box the middle of the stroke follows: sides 4 to 512 px, corner within 512 px of 0.
    pub frame: ViewBox,
    pub seed: u64,
    /// How far the hand strays from the ideal line, 0 to 3 px.
    pub wobble: f64,
    /// The stroke's width where the pencil presses evenly, 1 to 3 px.
    pub width: f64,
    /// 0 draws a line of even width; up to 1, an outline that swells and tapers.
    pub pressure: f64,
    pub grain: Grain,
}

/// How the caller paints the path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    /// No fill; a stroke of this width with round caps and joins.
    Stroke { width: Decimal },
    /// Filled outlines (non-zero rule).
    Fill,
    /// Filled pixel rectangles, best drawn with crisp edges.
    Pixels,
}

/// A drawn stroke: checked path data, its paint, and the box all of its ink stays in.
#[derive(Clone, Debug, PartialEq)]
pub struct Sketch {
    pub path: PathData,
    pub paint: Paint,
    /// How far outside the box anything is drawn, at most: `wobble + OVERRUN` plus the widest
    /// half width (`width / 2`, times `1 + pressure / 2` for a pencil or `2 + pressure` for a
    /// brush), rounded up to 0.01, or on a pixel grid to whole pixels plus one.
    pub overshoot: Decimal,
    /// The box grown by `overshoot` on every side; the path was parsed against it.
    pub reach: ViewBox,
}

/// Draws `spec`. A wobble, a width, a pressure, a box or a pixel outside its bounds, or a pixel
/// grid over [`MAX_CELLS`] a side, is refused with [`ValueError::OutOfBounds`]; pixels whose
/// rectangles pass [`MAX_PATH_BYTES`] (a long tight squiggle at 1 px) with `TooLong`.
pub fn sketch(spec: &SketchSpec) -> Result<Sketch, ValueError> {
    let (wobble, width, pressure) = (spec.wobble, spec.width, spec.pressure);
    let [x0, y0, w, h] = parts(&spec.frame);
    for (value, bounds) in [(wobble, WOBBLE), (width, WIDTH), (pressure, PRESSURE)] {
        within(value, bounds)?;
    }
    for (value, bounds) in [(x0, ORIGIN), (y0, ORIGIN), (w, SIDE), (h, SIDE)] {
        within(value, bounds)?;
    }
    let cell = match spec.grain {
        Grain::Hand => None,
        Grain::Pixel { cell } => Some(within(f64::from(cell), [1.0, f64::from(MAX_CELL)])?),
    };
    let style = match (spec.kind, pressure > 0.0) {
        (SketchKind::BrushRing, _) => Style::Nib,
        (_, true) => Style::Pencil,
        (_, false) => Style::Even,
    };
    let stroke = Decimal::from_f64(width)?;
    let paint = match (cell, style) {
        (Some(_), _) => Paint::Pixels,
        (None, Style::Even) => Paint::Stroke { width: stroke },
        (None, Style::Pencil | Style::Nib) => Paint::Fill,
    };
    let spill = wobble + OVERRUN + style.max_half_width(width, pressure);
    let o = match cell {
        None => (spill * 100.0).ceil() / 100.0,
        Some(c) => ((spill.max(wobble + OVERRUN + c / 2.0) / c).ceil() + 1.0) * c,
    };
    let grown = |side: f64| match cell {
        None => Ok(side + 2.0 * o),
        Some(c) => within(((side + 2.0 * o) / c).ceil(), [1.0, MAX_CELLS]).map(|n| n * c),
    };
    let reach = ViewBox::new(x0 - o, y0 - o, grown(w)?, grown(h)?)?;
    let text = DENSITIES.into_iter().find_map(|density| {
        let rng = Rng::new(spec.seed, spec.kind);
        let mut pen = Pen {
            wobble,
            density,
            rng,
        };
        let lines = draw(spec.kind, [x0, y0, x0 + w, y0 + h], width, &mut pen);
        let mut widths = |line: &Line| style.half_widths(line, width, pressure, &mut pen.rng);
        let strokes: Vec<_> = lines.iter().map(|line| (line, widths(line))).collect();
        let mut out = Writer::new(&reach);
        match (cell, style) {
            (Some(c), _) => out.pixels(&strokes, &reach, c),
            (None, Style::Even) => strokes.iter().for_each(|(Line(pts, _), _)| out.open(pts)),
            (None, Style::Pencil | Style::Nib) => {
                strokes
                    .iter()
                    .for_each(|(Line(pts, _), hw)| out.closed(&outline(pts, hw)));
            }
        }
        (out.text.len() <= MAX_PATH_BYTES).then_some(out.text)
    });
    let max = MAX_PATH_BYTES;
    let path = PathData::parse(&text.ok_or(ValueError::TooLong { max })?, reach)?;
    let overshoot = Decimal::from_f64(o)?;
    Ok(Sketch {
        path,
        paint,
        overshoot,
        reach,
    })
}

fn within(value: f64, [min, max]: [f64; 2]) -> Result<f64, ValueError> {
    match value {
        v if !v.is_finite() => Err(ValueError::NotFinite),
        v if v < min || v > max => Err(ValueError::OutOfBounds { min, max }),
        v => Ok(v),
    }
}

fn parts(v: &ViewBox) -> [f64; 4] {
    [v.min_x, v.min_y, v.width, v.height].map(Decimal::to_f64)
}

type P = [f64; 2];

fn add([ax, ay]: P, [bx, by]: P) -> P {
    [ax + bx, ay + by]
}

fn sub([ax, ay]: P, [bx, by]: P) -> P {
    [ax - bx, ay - by]
}

fn scale([x, y]: P, k: f64) -> P {
    [x * k, y * k]
}

fn lerp(a: P, b: P, t: f64) -> P {
    add(a, scale(sub(b, a), t))
}

fn length([x, y]: P) -> f64 {
    (x * x + y * y).sqrt()
}

/// The direction of `v` and the direction a quarter turn from it.
fn axes(v: P) -> [P; 2] {
    let [x, y] = scale(v, 1.0 / length(v).max(1e-9));
    [[x, y], [-y, x]]
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Cosine and sine of `t` full turns, from a fixed Taylor polynomial for the sine of up to a
/// quarter turn (error under 1e-12), so that every platform gives the same bits.
fn turn(t: f64) -> P {
    let sine = |t: f64| {
        let half_turns = (t - t.floor()) * 2.0;
        let r = (half_turns % 1.0) * 2.0;
        let (a, mut s) = (r.min(2.0 - r) * std::f64::consts::FRAC_PI_2, 1.0);
        for k in (1..=8).rev().map(|j| f64::from(2 * j)) {
            s = 1.0 - a * a / (k * (k + 1.0)) * s;
        }
        if half_turns < 1.0 { a * s } else { -a * s }
    };
    [sine(t + 0.25), sine(t)]
}

/// SplitMix64, salted by the kind so that two kinds drawn from one seed differ.
struct Rng(u64);

impl Rng {
    fn new(seed: u64, kind: SketchKind) -> Self {
        Self(seed ^ (kind as u64 + 1).wrapping_mul(0xD1B5_4A32_D192_ED03))
    }

    /// In [lo, hi), from the next 53 random bits.
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        lo + (hi - lo) * (((z ^ (z >> 31)) >> 11) as f64 / (1_u64 << 53) as f64)
    }

    fn signed(&mut self) -> f64 {
        self.range(-1.0, 1.0)
    }
}

/// Smooth noise in [-1, 1]: random knots joined by smoothstep.
struct Noise(Vec<f64>);

impl Noise {
    fn new(rng: &mut Rng, knots: usize) -> Self {
        Self((0..=knots.max(1)).map(|_| rng.signed()).collect())
    }

    fn at(&self, u: f64) -> f64 {
        let spans = self.0.len().saturating_sub(1).max(1);
        let x = u.clamp(0.0, 1.0) * spans as f64;
        let i = (x.floor() as usize).min(spans - 1);
        let knot = |k: usize| self.0.get(k).copied().unwrap_or(0.0);
        knot(i) + (knot(i + 1) - knot(i)) * smooth(x - i as f64)
    }
}

/// How a stroke's width changes along it: `[length, floor]` of the rise at its start and of the
/// fall at its end (fractions of the stroke and of the full width), then a weight for all of it.
#[derive(Clone, Copy)]
struct Env([f64; 2], [f64; 2], f64);

const MARK: Env = Env([0.08, 0.35], [0.22, 0.06], 1.0);
const EDGE: Env = Env([0.08, 0.7], [0.16, 0.4], 1.0);
const DASH: Env = Env([0.35, 0.65], [0.35, 0.5], 1.0);
const BARB: Env = Env([0.15, 0.6], [0.5, 0.1], 0.7);
const NIB: Env = Env([0.05, 0.6], [0.2, 0.3], 1.0);

impl Env {
    fn at(self, u: f64) -> f64 {
        let Self([start, rise], [end, fall], _) = self;
        let up = rise + (1.0 - rise) * smooth(u / start);
        up.min(fall + (1.0 - fall) * smooth((1.0 - u) / end))
    }
}

/// One stroke's middle line and how its width changes along it.
struct Line(Vec<P>, Env);

/// A stroked even line, or filled outlines: a pencil following the pressure, a flat nib.
#[derive(Clone, Copy)]
enum Style {
    Even,
    Pencil,
    Nib,
}

impl Style {
    fn max_half_width(self, width: f64, pressure: f64) -> f64 {
        let k = match self {
            Self::Even => 1.0,
            Self::Pencil => 1.0 + pressure / 2.0,
            Self::Nib => 2.0 + pressure,
        };
        width / 2.0 * k
    }

    fn half_widths(self, line: &Line, width: f64, pressure: f64, rng: &mut Rng) -> Vec<f64> {
        let Line(pts, Env([start, rise], [end, fall], weight)) = line;
        let (s, e) = (start * rng.range(0.75, 1.25), end * rng.range(0.75, 1.25));
        let (env, noise) = (Env([s, *rise], [e, *fall], 1.0), Noise::new(rng, 4));
        let (half, max) = (weight * width / 2.0, self.max_half_width(width, pressure));
        let last = pts.len().saturating_sub(1).max(1) as f64;
        let at = |i: usize| {
            let u = i as f64 / last;
            match self {
                Self::Even => width / 2.0,
                Self::Pencil => {
                    let p = (env.at(u) * (1.0 + 0.15 * noise.at(u))).clamp(0.0, 1.0);
                    half * ((1.0 - pressure) + 1.5 * pressure * p)
                }
                Self::Nib => {
                    let across = 1.0 + (1.0 + pressure) * tangent(pts, i)[0][0].abs();
                    (half * across * env.at(u) * (0.92 + 0.08 * noise.at(u))).min(max)
                }
            }
        };
        (0..pts.len()).map(at).collect()
    }
}

/// The direction of a line at its `i`th point, and its normal.
fn tangent(pts: &[P], i: usize) -> [P; 2] {
    let last = pts.len().saturating_sub(1);
    let at = |k: usize| pts.get(k.min(last)).copied().unwrap_or_default();
    axes(sub(at(i + 1), at(i.saturating_sub(1))))
}

/// A closed outline around a line: start cap, left side, end cap, right side backwards.
fn outline(pts: &[P], widths: &[f64]) -> Vec<P> {
    let at = |i: usize, along: f64, across: f64| {
        let ([t, n], hw) = (tangent(pts, i), widths.get(i).copied().unwrap_or(0.0));
        let p = pts.get(i).copied().unwrap_or_default();
        add(p, scale(add(scale(t, along), scale(n, across)), hw))
    };
    let last = pts.len().saturating_sub(1);
    let mut ring = vec![at(0, -1.0, 0.0)];
    ring.extend((0..=last).map(|i| at(i, 0.0, 1.0)));
    ring.push(at(last, 1.0, 0.0));
    ring.extend((0..=last).rev().map(|i| at(i, 0.0, -1.0)));
    ring
}

/// What every shape draws with: the wobble, the detail level and the generator.
struct Pen {
    wobble: f64,
    density: f64,
    rng: Rng,
}

impl Pen {
    /// How many segments a stroke of `len` px gets at one per `spacing` px.
    fn segments(&self, len: f64, spacing: f64, [min, max]: [usize; 2]) -> usize {
        let max = ((max as f64 * self.density).round() as usize).max(min);
        ((len / spacing * self.density).ceil() as usize).clamp(min, max)
    }

    /// The four sides of the box, each from up to [`OVERRUN`] before its corner to as far past the
    /// next, as a hand draws a line: a tilt, a bow and slow noise, together never more than the
    /// wobble off it. Given a width, each side is cut into dashes so that every corner holds one.
    fn sides(&mut self, [x0, y0, x1, y1]: [f64; 4], dashed: Option<f64>) -> Vec<Line> {
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
        let mut out = Vec::new();
        for pair in corners.windows(2) {
            let &[a, b] = pair else { continue };
            let ([dir, normal], wobble) = (axes(sub(b, a)), self.wobble);
            let a = sub(a, scale(dir, OVERRUN * self.rng.range(0.4, 1.0)));
            let b = add(b, scale(dir, OVERRUN * self.rng.range(0.3, 1.0)));
            let len = length(sub(b, a));
            let n = self.segments(len, 15.0, [2, 24]);
            let r = &mut self.rng;
            let [t0, t1, bow] = [r.signed(), r.signed(), r.signed()];
            let noise = Noise::new(r, (2 * n).div_ceil(3));
            let at = |u: f64| {
                let drift = 0.25 * (t0 + (t1 - t0) * u) + 0.8 * bow * u * (1.0 - u);
                let off = wobble * (drift + 0.55 * noise.at(u));
                add(lerp(a, b, u), scale(normal, off))
            };
            let (dash, gap, env, m) = match dashed {
                None => (len, 0.0, EDGE, n),
                Some(width) => (3.2 * width + 2.0, 2.6 * width + 1.8, DASH, 2),
            };
            let cap = ((24.0 * self.density).round() as usize).max(4);
            let count = (((len + gap) / (dash + gap)).round() as usize).clamp(1, cap);
            let stretch = (len + gap) / (count as f64 * (dash + gap));
            for k in 0..count {
                let (first, last) = (k == 0, k + 1 == count);
                let ds = if first { 0.0 } else { self.rng.signed() };
                let de = if last { 0.0 } else { self.rng.signed() };
                let start = k as f64 * (dash + gap) * stretch;
                let s = (start + 0.12 * gap * stretch * ds).max(0.0) / len;
                let e = (start + dash * stretch * (1.0 + 0.12 * de)).min(len) / len;
                let pts = (0..=m).map(|i| at(s + (e - s) * i as f64 / m as f64));
                out.push(Line(pts.collect(), env));
            }
        }
        out
    }

    /// A wave from `u0` to `u1` of the box's width: `cycles` uneven periods of up to `amp` times
    /// the half height plus a tilt and a bow of up to `lean`, and noise up to half the wobble.
    fn wave(&mut self, frame: [f64; 4], [u0, u1]: [f64; 2], [cycles, amp, lean]: [f64; 3]) -> Line {
        let [x0, y0, x1, y1] = frame;
        let (w, mid, half) = (x1 - x0, (y0 + y1) / 2.0, (y1 - y0) / 2.0);
        let per_cycle = if self.density < 0.5 { 6.0 } else { 8.0 };
        let n = (cycles * per_cycle) as usize;
        let n = self.segments(w * (u1 - u0), 8.0, [6, 48]).max(n);
        let r = &mut self.rng;
        let [t0, t1, bow] = [r.signed(), r.signed(), r.range(-0.3, 1.0)];
        let phase = r.range(0.0, 1.0);
        let (swell, noise) = (Noise::new(r, (2.0 * cycles) as usize), Noise::new(r, n / 4));
        let at = |i: usize| {
            let t = i as f64 / n as f64;
            let lean = lean * (t0 + (t1 - t0) * t - 4.0 * bow * t * (1.0 - t)) / 2.0;
            let wave = amp * (0.85 + 0.15 * swell.at(t)) * turn(phase + cycles * t)[1];
            let y = mid + half * (lean + wave) + 0.5 * self.wobble * noise.at(t);
            [x0 + w * (u0 + (u1 - u0) * t), y]
        };
        Line((0..=n).map(at).collect(), MARK)
    }

    /// An ellipse touching the box, begun at the upper left and drawn clockwise `overlap` turns
    /// past its start, spiralling and egg-shaped by up to the wobble plus [`OVERRUN`].
    fn ring(&mut self, [x0, y0, x1, y1]: [f64; 4], [o0, o1]: [f64; 2], env: Env) -> Line {
        let (rx, ry) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
        let budget = (self.wobble + OVERRUN) * ((x1 - x0).min(y1 - y0) / 40.0).clamp(0.35, 1.0);
        let r = &mut self.rng;
        let (start, sweep, spiral) = (r.range(0.6, 0.69), 1.0 + r.range(o0, o1), r.signed());
        let spiral = spiral.signum() * (0.6 + 0.4 * spiral.abs());
        let egg = Noise::new(r, 5);
        let n = self.segments(std::f64::consts::PI * (rx + ry) * sweep, 6.0, [20, 96]);
        let at = |i: usize| {
            let u = i as f64 / n as f64;
            let off = budget * (0.55 * spiral * (1.0 - 2.0 * u) + 0.45 * egg.at(u));
            let [c, s] = turn(start + sweep * u);
            [x0 + rx + (rx + off) * c, y0 + ry + (ry + off) * s]
        };
        Line((0..=n).map(at).collect(), env)
    }

    /// A shaft bent up from the lower left, and two thinner barbs drawn into its tip (25 to 38°).
    fn arrow(&mut self, [x0, y0, x1, y1]: [f64; 4]) -> Vec<Line> {
        let (w, h, r) = (x1 - x0, y1 - y0, &mut self.rng);
        let tail = [x0 + 0.02 * w, y0 + h * r.range(0.62, 0.8)];
        let tip = [x1 - 0.02 * w, y0 + h * r.range(0.48, 0.6)];
        let bend = h * r.range(0.15, 0.5);
        let low = tail[1].min(tip[1]);
        let c1 = [x0 + w * r.range(0.2, 0.32), low - 1.3 * bend];
        let c2 = [x0 + w * r.range(0.55, 0.7), tip[1] - 0.6 * bend];
        let [c1, c2] = [c1, c2].map(|[x, y]| [x, y.max(y0)]);
        let n = self.segments(length(sub(tip, tail)) * 1.15, 7.0, [8, 40]);
        let noise = Noise::new(&mut self.rng, n / 4);
        let at = |i: usize| {
            let (t, v) = (i as f64 / n as f64, 1.0 - i as f64 / n as f64);
            let near = add(scale(tail, v * v * v), scale(c1, 3.0 * v * v * t));
            let p = add(near, add(scale(c2, 3.0 * v * t * t), scale(tip, t * t * t)));
            let d = add(scale(sub(c1, tail), v * v), scale(sub(c2, c1), 2.0 * v * t));
            let [_, normal] = axes(add(d, scale(sub(tip, c2), t * t)));
            add(p, scale(normal, self.wobble * 4.0 * t * v * noise.at(t)))
        };
        let mut lines = vec![Line((0..=n).map(at).collect(), MARK)];
        let ([ahead, _], reach) = (axes(sub(tip, c2)), (0.32 * h).min(0.25 * w).max(2.0));
        for side in [1.0, -1.0] {
            let [c, s] = turn(side * self.rng.range(0.07, 0.105));
            let dir = [-ahead[0] * c + ahead[1] * s, -ahead[0] * s - ahead[1] * c];
            let end = add(tip, scale(dir, reach * self.rng.range(0.85, 1.05)));
            let bow = scale([-dir[1], dir[0]], 0.3 * self.wobble * self.rng.signed());
            lines.push(Line(vec![end, add(lerp(end, tip, 0.5), bow), tip], BARB));
        }
        lines
    }
}

fn draw(kind: SketchKind, frame: [f64; 4], width: f64, pen: &mut Pen) -> Vec<Line> {
    let [x0, y0, x1, y1] = frame;
    let r = &mut pen.rng;
    // An underline: one or two soft periods, starting and ending a little inside the box.
    let mut soft = |start: f64, end: f64| {
        let shape = [r.range(0.9, 1.7), r.range(0.35, 0.6), 0.4];
        ([r.range(0.4 * start, start), r.range(end, 1.0)], shape)
    };
    match kind {
        SketchKind::Box => pen.sides(frame, None),
        SketchKind::DashedBox => pen.sides(frame, Some(width)),
        SketchKind::Underline => {
            let (span, shape) = soft(0.04, 0.96);
            vec![pen.wave(frame, span, shape)]
        }
        SketchKind::DoubleUnderline => {
            let ([upper, lower], mid) = ([soft(0.04, 0.94), soft(0.16, 0.92)], (y0 + y1) / 2.0);
            let first = pen.wave([x0, y0, x1, mid], upper.0, upper.1);
            vec![first, pen.wave([x0, mid, x1, y1], lower.0, lower.1)]
        }
        SketchKind::Squiggle => {
            // Half-waves about 1.2 times the box's height wide, at least four.
            let wide = (1.2 * (y1 - y0)).max(3.0);
            let halves = ((x1 - x0) / wide).round().clamp(4.0, 24.0);
            vec![pen.wave(frame, [0.0, 1.0], [halves / 2.0, 0.85, 0.15])]
        }
        SketchKind::Ring => vec![pen.ring(frame, [0.06, 0.14], MARK)],
        SketchKind::BrushRing => vec![pen.ring(frame, [0.08, 0.16], NIB)],
        SketchKind::Arrow => pen.arrow(frame),
    }
}

/// Path data with every coordinate rounded to 0.01 and kept inside the reach box.
struct Writer {
    text: String,
    lo: [i64; 2],
    hi: [i64; 2],
}

impl Writer {
    fn new(reach: &ViewBox) -> Self {
        let ([x, y, w, h], text) = (parts(reach), String::new());
        let lo = [x, y].map(|v| (v * 100.0).ceil() as i64);
        let hi = [x + w, y + h].map(|v| (v * 100.0).floor() as i64);
        Self { text, lo, hi }
    }

    /// A command and its points: hundredths divided by 100 print as that decimal on any platform.
    fn put(&mut self, letter: char, pts: &[P]) {
        let round = |v: f64, i: usize| ((v * 100.0).round() as i64).clamp(self.lo[i], self.hi[i]);
        let start = if self.text.is_empty() { "" } else { " " };
        // Writing to a String cannot fail.
        let _ = write!(self.text, "{start}{letter}");
        for (k, &[x, y]) in pts.iter().enumerate() {
            let (x, y) = (round(x, 0) as f64 / 100.0, round(y, 1) as f64 / 100.0);
            let _ = write!(self.text, "{}{x} {y}", if k > 0 { " " } else { "" });
        }
    }

    /// An open line through the midpoints of its points, each point the control of a quadratic.
    fn open(&mut self, pts: &[P]) {
        let at = |k: usize| pts.get(k).copied().unwrap_or_default();
        let last = pts.len().max(1) - 1;
        self.put('M', &[at(0)]);
        for k in 1..last {
            self.put('Q', &[at(k), lerp(at(k), at(k + 1), 0.5)]);
        }
        self.put('L', &[at(last)]);
    }

    /// A closed outline through the midpoints of its points.
    fn closed(&mut self, ring: &[P]) {
        let at = |k: usize| ring.get(k % ring.len().max(1)).copied().unwrap_or_default();
        self.put('M', &[lerp(at(0), at(1), 0.5)]);
        for k in 1..=ring.len() {
            self.put('Q', &[at(k), lerp(at(k), at(k + 1), 0.5)]);
        }
        self.text.push_str(" Z");
    }

    /// The strokes sampled to pixels: a pixel is set when its centre lies within the half width (at
    /// least half a pixel) of a segment. A run in a row is a rectangle; the next row can grow it.
    fn pixels(&mut self, strokes: &[(&Line, Vec<f64>)], reach: &ViewBox, c: f64) {
        let [ox, oy, w, h] = parts(reach);
        let [cols, rows] = [w, h].map(|side| (side / c).round() as usize);
        let mut set = vec![false; cols * rows];
        for (Line(pts, _), widths) in strokes {
            for (&[a, b], &[ha, hb]) in pts.array_windows().zip(widths.array_windows()) {
                let ([ha, hb], d) = ([ha, hb].map(|hw| hw.max(c / 2.0)), sub(b, a));
                let span = |p: f64, q: f64, o: f64, n: usize| {
                    let lo = ((p.min(q) - ha.max(hb) - o) / c).floor().max(0.0) as usize;
                    lo..(((p.max(q) + ha.max(hb) - o) / c).ceil().max(0.0) as usize).min(n)
                };
                for row in span(a[1], b[1], oy, rows) {
                    for col in span(a[0], b[0], ox, cols) {
                        let centre = [ox + (col as f64 + 0.5) * c, oy + (row as f64 + 0.5) * c];
                        let ap = sub(centre, a);
                        let dd = (d[0] * d[0] + d[1] * d[1]).max(1e-12);
                        let t = ((ap[0] * d[0] + ap[1] * d[1]) / dd).clamp(0.0, 1.0);
                        if length(sub(ap, scale(d, t))) <= ha + (hb - ha) * t
                            && let Some(px) = set.get_mut(row * cols + col)
                        {
                            *px = true;
                        }
                    }
                }
            }
        }
        let mut rects: Vec<[usize; 4]> = Vec::new();
        for (row, line) in set.chunks(cols.max(1)).enumerate() {
            let mut col = 0;
            for run in line.chunk_by(|a, b| a == b) {
                let len = run.len();
                let below = |r: &&mut [usize; 4]| [r[0] + r[3], r[1], r[2]] == [row, col, len];
                if run.first() == Some(&true) {
                    match rects.iter_mut().find(below) {
                        Some(rect) => rect[3] += 1,
                        None => rects.push([row, col, len, 1]),
                    }
                }
                col += len;
            }
        }
        for [top, col, len, tall] in rects {
            self.put('M', &[[ox + col as f64 * c, oy + top as f64 * c]]);
            let (len, tall) = (len as f64 * c, tall as f64 * c);
            let _ = write!(self.text, " h{len} v{tall} h-{len} z");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme_values::PathCommand;

    type R = Result<(), Box<dyn std::error::Error>>;

    fn spec(
        kind: SketchKind,
        [x, y, w, h]: [f64; 4],
        seed: u64,
        [wobble, width, pressure]: [f64; 3],
        grain: Grain,
    ) -> Result<SketchSpec, ValueError> {
        Ok(SketchSpec {
            kind,
            frame: ViewBox::new(x, y, w, h)?,
            seed,
            wobble,
            width,
            pressure,
            grain,
        })
    }

    fn paint_name(paint: Paint) -> String {
        match paint {
            Paint::Stroke { width } => format!("stroke {width}"),
            Paint::Fill => "fill".to_owned(),
            Paint::Pixels => "pixels".to_owned(),
        }
    }

    /// Every point a path names, made absolute (pixel rectangles use `h` and `v`).
    fn points(path: &PathData) -> Vec<P> {
        let (mut pen, mut out) = ([0.0, 0.0], Vec::new());
        for seg in path.segments() {
            let a: Vec<f64> = seg.args().iter().map(|d| d.to_f64()).collect();
            let base = if seg.relative { pen } else { [0.0, 0.0] };
            let pts: Vec<P> = match seg.command {
                PathCommand::Horizontal => {
                    vec![[base[0] + a.first().copied().unwrap_or(0.0), pen[1]]]
                }
                PathCommand::Vertical => {
                    vec![[pen[0], base[1] + a.first().copied().unwrap_or(0.0)]]
                }
                PathCommand::Close
                | PathCommand::Move
                | PathCommand::Line
                | PathCommand::Cubic
                | PathCommand::SmoothCubic
                | PathCommand::Quad
                | PathCommand::SmoothQuad
                | PathCommand::Arc => a
                    .chunks(2)
                    .map(|c| add(base, [c[0], c.get(1).copied().unwrap_or(0.0)]))
                    .collect(),
            };
            if let Some(last) = pts.last() {
                pen = *last;
            }
            out.extend(pts);
        }
        out
    }

    #[test]
    fn every_output_parses_and_stays_inside_its_reach() -> R {
        let frames = [
            [0.0, 0.0, 4.0, 4.0],
            [6.0, 6.0, 148.0, 148.0],
            [0.25, 3.5, 90.0, 10.0],
            [-512.0, 512.0, 512.0, 40.0],
            [100.0, -512.0, 512.0, 512.0],
        ];
        let inputs = [
            [0.0, 1.0, 0.0],
            [0.6, 1.6, 0.0],
            [2.0, 2.0, 0.6],
            [3.0, 3.0, 1.0],
        ];
        let grains = [
            Grain::Hand,
            Grain::Pixel { cell: 1 },
            Grain::Pixel { cell: 4 },
        ];
        let mut drawn = 0;
        for kind in SketchKind::ALL {
            for frame in frames {
                for input in inputs {
                    for grain in grains {
                        for seed in [0, 7, u64::MAX] {
                            let s = match sketch(&spec(kind, frame, seed, input, grain)?) {
                                Ok(s) => s,
                                // Only a pixel grid over the cap is refused.
                                Err(ValueError::OutOfBounds { max, .. })
                                    if grain != Grain::Hand && (max - MAX_CELLS).abs() < 1e-9 =>
                                {
                                    continue;
                                }
                                Err(e) => {
                                    return Err(format!(
                                        "{kind:?} {frame:?} {input:?} {grain:?}: {e}"
                                    )
                                    .into());
                                }
                            };
                            drawn += 1;
                            let text = s.path.to_string();
                            assert!(text.len() <= MAX_PATH_BYTES);
                            assert_eq!(
                                PathData::parse(&text, s.reach)?,
                                s.path,
                                "{kind:?} reads back"
                            );
                            let o = s.overshoot.to_f64();
                            let [x, y, w, h] = frame;
                            let inset = match s.paint {
                                Paint::Stroke { width } => width.to_f64() / 2.0,
                                Paint::Fill | Paint::Pixels => 0.0,
                            };
                            for [px, py] in points(&s.path) {
                                let inside = px >= x - o + inset - 1e-9
                                    && px <= x + w + o - inset + 1e-9
                                    && py >= y - o + inset - 1e-9
                                    && py <= y + h + o - inset + 1e-9;
                                assert!(
                                    inside,
                                    "{kind:?} {frame:?} {input:?} {grain:?}: {px} {py} outside by {o}"
                                );
                            }
                            if let Grain::Pixel { cell } = grain {
                                let c = f64::from(cell);
                                let [rx, ry] = [s.reach.min_x, s.reach.min_y].map(Decimal::to_f64);
                                for [px, py] in points(&s.path) {
                                    let on_grid = |v: f64| ((v / c).round() * c - v).abs() < 1e-6;
                                    assert!(
                                        on_grid(px - rx) && on_grid(py - ry),
                                        "{kind:?}: {px} {py} off the grid"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(drawn > 1000, "{drawn}");
        Ok(())
    }

    #[test]
    fn one_input_gives_one_text_and_seeds_differ() -> R {
        for kind in SketchKind::ALL {
            let one = |seed| {
                sketch(&spec(
                    kind,
                    [2.0, 2.0, 120.0, 48.0],
                    seed,
                    [1.5, 2.0, 0.5],
                    Grain::Hand,
                )?)
            };
            assert_eq!(one(3)?.path.to_string(), one(3)?.path.to_string());
            assert_ne!(
                one(3)?.path.to_string(),
                one(4)?.path.to_string(),
                "{kind:?}"
            );
        }
        // The same seed draws two kinds differently.
        let ring = |kind| {
            sketch(&spec(
                kind,
                [0.0, 0.0, 80.0, 40.0],
                9,
                [1.0, 2.0, 0.5],
                Grain::Hand,
            )?)
        };
        assert_ne!(
            ring(SketchKind::Ring)?.path,
            ring(SketchKind::BrushRing)?.path
        );
        Ok(())
    }

    #[test]
    fn values_outside_the_contract_are_refused() -> R {
        let base = spec(
            SketchKind::Ring,
            [0.0, 0.0, 40.0, 20.0],
            1,
            [1.0, 2.0, 0.5],
            Grain::Hand,
        )?;
        let refused = |s: SketchSpec| sketch(&s).err().map(|e| e.code());
        assert_eq!(
            refused(SketchSpec {
                wobble: 3.01,
                ..base
            }),
            Some("out_of_bounds")
        );
        assert_eq!(
            refused(SketchSpec { width: 0.9, ..base }),
            Some("out_of_bounds")
        );
        assert_eq!(
            refused(SketchSpec {
                pressure: -0.1,
                ..base
            }),
            Some("out_of_bounds")
        );
        assert_eq!(
            refused(SketchSpec {
                pressure: f64::NAN,
                ..base
            }),
            Some("invalid_value")
        );
        assert_eq!(
            refused(SketchSpec {
                wobble: f64::INFINITY,
                ..base
            }),
            Some("invalid_value")
        );
        for frame in [
            [0.0, 0.0, 3.0, 20.0],
            [0.0, 0.0, 40.0, 513.0],
            [600.0, 0.0, 40.0, 20.0],
        ] {
            let frame = ViewBox::new(frame[0], frame[1], frame[2], frame[3])?;
            assert_eq!(refused(SketchSpec { frame, ..base }), Some("out_of_bounds"));
        }
        for cell in [0, MAX_CELL + 1] {
            assert_eq!(
                refused(SketchSpec {
                    grain: Grain::Pixel { cell },
                    ..base
                }),
                Some("out_of_bounds")
            );
        }
        let wide = ViewBox::new(0.0, 0.0, 200.0, 20.0)?;
        assert_eq!(
            refused(SketchSpec {
                frame: wide,
                grain: Grain::Pixel { cell: 1 },
                ..base
            }),
            Some("out_of_bounds")
        );
        Ok(())
    }

    #[test]
    fn kinds_carry_the_contract_names() {
        for kind in SketchKind::ALL {
            assert_eq!(SketchKind::from_name(kind.name()), Some(kind));
        }
        assert_eq!(
            SketchKind::from_name("brush-ring"),
            Some(SketchKind::BrushRing)
        );
        assert_eq!(SketchKind::from_name("circle"), None);
    }

    #[test]
    fn turn_matches_the_platform_sine() {
        for k in -400..=400 {
            let t = f64::from(k) / 97.0;
            let [c, s] = turn(t);
            let a = t * std::f64::consts::TAU;
            assert!(
                (c - a.cos()).abs() < 1e-12 && (s - a.sin()).abs() < 1e-12,
                "{t}"
            );
        }
    }

    #[test]
    fn a_side_strays_within_the_wobble() {
        let rng = Rng::new(5, SketchKind::Box);
        let mut pen = Pen {
            wobble: 2.0,
            density: 1.0,
            rng,
        };
        let sides = pen.sides([0.0, 10.0, 300.0, 40.0], None);
        let top = sides
            .first()
            .map(|Line(pts, _)| pts.clone())
            .unwrap_or_default();
        let most = top
            .iter()
            .map(|[_, y]| (y - 10.0).abs())
            .fold(0.0, f64::max);
        assert!(most <= 2.0 + 1e-9 && most > 0.5, "{most}");
    }

    type Case = (
        &'static str,
        SketchKind,
        [f64; 4],
        [f64; 3],
        Grain,
        &'static str,
    );

    /// One case per kind as the themes use them (ink, ink_2, galley, bitfire), plus the stroked
    /// and pencil forms of the underline, the ring and the arrow. Each line is the paint, the
    /// overshoot and the path; the seed is the case's place in the list. A change to the
    /// drawing shows here: check the new pictures (`preview_sheet`), then paste the new lines.
    const GOLDEN: [Case; 12] = [
        (
            "ink frame",
            SketchKind::Box,
            [4.0, 4.0, 56.0, 56.0],
            [0.6, 1.6, 0.0],
            Grain::Hand,
            GOLDEN_TEXT[0],
        ),
        (
            "ink_2 dashed frame",
            SketchKind::DashedBox,
            [4.0, 4.0, 56.0, 40.0],
            [0.8, 2.0, 0.0],
            Grain::Hand,
            GOLDEN_TEXT[1],
        ),
        (
            "ink underline",
            SketchKind::Underline,
            [0.0, 0.0, 64.0, 6.0],
            [0.5, 1.6, 0.0],
            Grain::Hand,
            GOLDEN_TEXT[2],
        ),
        (
            "galley here",
            SketchKind::Underline,
            [0.0, 0.0, 64.0, 8.0],
            [1.0, 3.0, 0.8],
            Grain::Hand,
            GOLDEN_TEXT[3],
        ),
        (
            "galley hold on",
            SketchKind::DoubleUnderline,
            [0.0, 0.0, 64.0, 12.0],
            [1.0, 2.5, 0.8],
            Grain::Hand,
            GOLDEN_TEXT[4],
        ),
        (
            "squiggle",
            SketchKind::Squiggle,
            [0.0, 0.0, 72.0, 8.0],
            [0.6, 2.0, 0.7],
            Grain::Hand,
            GOLDEN_TEXT[5],
        ),
        (
            "ink status ring",
            SketchKind::Ring,
            [1.0, 1.0, 14.0, 14.0],
            [0.4, 1.8, 0.0],
            Grain::Hand,
            GOLDEN_TEXT[6],
        ),
        (
            "galley look ring",
            SketchKind::Ring,
            [0.0, 0.0, 84.0, 42.0],
            [2.0, 3.0, 0.8],
            Grain::Hand,
            GOLDEN_TEXT[7],
        ),
        (
            "brush ring",
            SketchKind::BrushRing,
            [0.0, 0.0, 64.0, 32.0],
            [1.5, 2.0, 0.6],
            Grain::Hand,
            GOLDEN_TEXT[8],
        ),
        (
            "bitfire ring",
            SketchKind::BrushRing,
            [0.0, 0.0, 44.0, 24.0],
            [1.0, 2.0, 0.6],
            Grain::Pixel { cell: 1 },
            GOLDEN_TEXT[9],
        ),
        (
            "ink arrow",
            SketchKind::Arrow,
            [0.0, 0.0, 28.0, 12.0],
            [0.4, 1.6, 0.0],
            Grain::Hand,
            GOLDEN_TEXT[10],
        ),
        (
            "galley arrow",
            SketchKind::Arrow,
            [0.0, 0.0, 62.0, 20.0],
            [1.0, 2.0, 0.8],
            Grain::Hand,
            GOLDEN_TEXT[11],
        ),
    ];

    const GOLDEN_TEXT: [&str; 12] = [
        "stroke 1.6 +2.91 M3.15 3.63 Q17.61 4.12 24.84 4.07 Q32.07 4.02 39.3 3.9 Q46.53 3.78 53.77 3.71 L61 3.63 M59.76 3.06 Q60.11 17.42 60.13 24.6 Q60.14 31.78 60.12 38.97 Q60.1 46.15 60.05 53.33 L59.99 60.51 M60.62 59.9 Q46.3 60.25 39.14 60.14 Q31.98 60.03 24.81 59.92 Q17.65 59.8 10.49 60 L3.33 60.2 M3.8 61.13 Q4.18 46.66 4.09 39.43 Q4 32.19 3.89 24.96 Q3.79 17.73 3.91 10.49 L4.03 3.26",
        "stroke 2 +3.3 M2.89 3.87 Q7.6 3.84 9.96 3.8 L12.31 3.76 M19.2 3.63 Q23.19 3.62 25.19 3.68 L27.19 3.74 M35.68 4.23 Q39.57 4.37 41.51 4.38 L43.45 4.39 M51.26 4.32 Q55.94 4.26 58.28 4.24 L60.62 4.22 M59.72 3.37 Q59.86 8.22 59.99 10.64 L60.11 13.06 M60.43 19.51 Q60.5 24.17 60.44 26.49 L60.38 28.82 M60.03 35.34 Q59.77 39.94 59.68 42.24 L59.59 44.54 M61.16 44.36 Q57.11 44.32 55.09 44.29 L53.07 44.26 M45.29 44.15 Q40.34 44.13 37.87 44.11 L35.4 44.09 M28.38 44.02 Q24.01 44 21.82 44.01 L19.64 44.01 M12.69 44.09 Q8.02 44.16 5.69 44.18 L3.36 44.2 M4.07 44.92 Q4.01 40.4 3.94 38.14 L3.87 35.87 M3.62 28.05 Q3.57 24.28 3.59 22.39 L3.61 20.5 M3.82 12.87 Q3.97 8 4.01 5.57 L4.06 3.14",
        "stroke 1.6 +2.8 M1.07 2.08 Q8.88 3.2 12.78 3.73 Q16.69 4.26 20.59 4.36 Q24.5 4.47 28.4 4.09 Q32.31 3.7 36.21 3.07 Q40.12 2.43 44.02 1.98 Q47.92 1.53 51.83 1.54 Q55.73 1.55 59.64 1.97 L63.54 2.4",
        "fill +4.6 M0.73 5.99 Q1.18 6.4 4.64 6.78 Q8.1 7.17 11.55 6.71 Q15 6.26 18.36 5.73 Q21.72 5.2 24.98 4.95 Q28.25 4.7 31.51 4.93 Q34.77 5.16 38.11 5.72 Q41.45 6.28 44.9 6.84 Q48.35 7.4 51.86 7.23 Q55.38 7.06 58.77 6.2 Q62.16 5.34 62.34 5.11 Q62.53 4.88 62.3 4.7 Q62.07 4.51 58.69 4.36 Q55.3 4.2 52.04 3.71 Q48.78 3.22 45.46 2.68 Q42.13 2.14 38.7 1.56 Q35.26 0.99 31.75 0.74 Q28.23 0.5 24.72 0.77 Q21.21 1.03 17.8 1.62 Q14.38 2.21 11.05 2.73 Q7.73 3.25 4.41 3.96 Q1.1 4.67 0.69 5.12 Q0.28 5.58 0.73 5.99 Z",
        "fill +4.25 M1.44 4.3 Q1.86 4.73 5.7 5.24 Q9.54 5.75 13.41 5.48 Q17.28 5.21 21.1 4.75 Q24.92 4.28 28.67 3.95 Q32.42 3.62 36.15 3.69 Q39.88 3.75 43.64 4.14 Q47.41 4.53 51.25 4.82 Q55.1 5.1 58.96 4.9 Q62.83 4.71 63.02 4.54 Q63.21 4.38 63.04 4.19 Q62.88 4 59.12 3.22 Q55.37 2.44 51.59 1.78 Q47.81 1.12 43.95 0.69 Q40.09 0.26 36.2 0.19 Q32.3 0.12 28.43 0.46 Q24.56 0.8 20.75 1.27 Q16.95 1.73 13.2 1.99 Q9.44 2.25 5.66 2.65 Q1.88 3.05 1.46 3.46 Q1.03 3.88 1.44 4.3 Z M8.59 7.6 Q8.87 8.03 11.17 8.96 Q13.48 9.9 15.92 10.54 Q18.36 11.17 20.91 11.5 Q23.45 11.82 26.01 11.62 Q28.56 11.41 31.01 10.87 Q33.47 10.33 35.83 9.87 Q38.18 9.41 40.46 9.37 Q42.74 9.33 45.04 9.65 Q47.34 9.96 49.74 10.49 Q52.14 11.01 54.67 11.1 Q57.2 11.19 59.66 10.86 Q62.12 10.53 62.29 10.36 Q62.47 10.2 62.3 10.03 Q62.14 9.85 59.77 9.4 Q57.4 8.95 55.1 8.26 Q52.8 7.57 50.37 7.04 Q47.95 6.51 45.42 6.17 Q42.89 5.83 40.34 6.02 Q37.79 6.2 35.31 6.7 Q32.84 7.2 30.47 7.66 Q28.1 8.13 25.82 8.27 Q23.54 8.41 21.26 8.13 Q18.98 7.85 16.59 7.29 Q14.2 6.72 11.68 6.67 Q9.16 6.61 8.73 6.89 Q8.31 7.18 8.59 7.6 Z",
        "fill +3.45 M-0.38 2.01 Q-0.13 2.39 0.85 2.75 Q1.83 3.1 2.74 3.99 Q3.64 4.87 4.8 6 Q5.96 7.12 7.44 7.82 Q8.92 8.52 10.46 7.97 Q12 7.43 13.21 6.3 Q14.41 5.16 15.44 4.23 Q16.47 3.3 17.28 2.98 Q18.08 2.66 18.85 2.88 Q19.61 3.09 20.62 3.92 Q21.62 4.74 22.81 5.81 Q23.99 6.89 25.47 7.49 Q26.95 8.1 28.47 7.59 Q29.99 7.08 31.21 5.91 Q32.43 4.75 33.48 3.69 Q34.53 2.63 35.29 2.23 Q36.06 1.84 36.78 2.14 Q37.5 2.43 38.52 3.49 Q39.55 4.55 40.74 5.84 Q41.93 7.13 43.44 7.85 Q44.95 8.56 46.48 7.95 Q48 7.34 49.2 6.14 Q50.39 4.93 51.41 3.99 Q52.43 3.06 53.24 2.75 Q54.05 2.45 54.86 2.69 Q55.67 2.93 56.72 3.7 Q57.77 4.46 58.99 5.33 Q60.22 6.2 61.59 6.58 Q62.95 6.97 64.26 6.56 Q65.57 6.15 66.71 5.15 Q67.85 4.15 68.92 3.03 Q69.99 1.91 71.07 1.36 Q72.16 0.81 72.24 0.56 Q72.32 0.32 72.08 0.24 Q71.84 0.16 70.68 0.7 Q69.51 1.24 68.33 2.29 Q67.15 3.34 66.04 4.12 Q64.93 4.9 63.99 5.04 Q63.05 5.19 62.16 4.77 Q61.28 4.35 60.26 3.45 Q59.23 2.56 58.03 1.62 Q56.83 0.68 55.39 0.29 Q53.95 -0.1 52.51 0.4 Q51.07 0.9 49.84 1.99 Q48.61 3.08 47.55 4.17 Q46.5 5.26 45.77 5.62 Q45.05 5.98 44.31 5.54 Q43.57 5.1 42.51 3.93 Q41.45 2.75 40.23 1.51 Q39 0.27 37.47 -0.26 Q35.94 -0.79 34.46 -0.15 Q32.97 0.49 31.77 1.66 Q30.57 2.84 29.54 3.83 Q28.51 4.82 27.78 5.11 Q27.05 5.4 26.28 5.03 Q25.51 4.65 24.44 3.67 Q23.38 2.69 22.13 1.7 Q20.89 0.71 19.4 0.34 Q17.92 -0.04 16.47 0.49 Q15.03 1.02 13.81 2.1 Q12.59 3.18 11.54 4.18 Q10.5 5.18 9.79 5.5 Q9.08 5.82 8.31 5.39 Q7.54 4.96 6.45 3.91 Q5.36 2.86 4.01 2.09 Q2.67 1.32 1.4 1.22 Q0.13 1.12 -0.25 1.37 Q-0.64 1.63 -0.38 2.01 Z",
        "stroke 1.8 +2.8 M3.62 3.05 Q5.55 1.85 6.66 1.62 Q7.78 1.39 8.9 1.56 Q10.03 1.72 11.03 2.24 Q12.04 2.77 12.84 3.58 Q13.64 4.4 14.15 5.45 Q14.66 6.49 14.79 7.67 Q14.92 8.86 14.61 10.02 Q14.29 11.18 13.57 12.16 Q12.85 13.14 11.84 13.81 Q10.83 14.49 9.65 14.78 Q8.47 15.07 7.25 14.95 Q6.04 14.83 4.94 14.3 Q3.84 13.77 2.99 12.89 Q2.14 12.01 1.64 10.9 Q1.14 9.79 1.04 8.57 Q0.93 7.36 1.24 6.17 Q1.55 4.99 2.25 3.98 Q2.94 2.98 3.94 2.26 Q4.94 1.55 6.12 1.21 L7.3 0.87",
        "fill +5.6 M11.27 7.66 Q11.91 7.9 14.89 6.85 Q17.87 5.79 21.24 5.15 Q24.61 4.51 28.21 3.92 Q31.81 3.33 35.59 3.11 Q39.36 2.88 43.16 3.01 Q46.97 3.13 50.66 3.57 Q54.36 4 57.83 4.73 Q61.3 5.46 64.44 6.44 Q67.58 7.43 70.26 8.67 Q72.94 9.9 75.06 11.33 Q77.18 12.77 78.65 14.34 Q80.13 15.91 80.92 17.51 Q81.71 19.12 81.87 20.72 Q82.02 22.33 81.55 23.97 Q81.07 25.61 79.9 27.29 Q78.72 28.97 76.85 30.61 Q74.98 32.26 72.47 33.76 Q69.97 35.27 66.91 36.55 Q63.85 37.84 60.34 38.84 Q56.84 39.83 53.01 40.48 Q49.18 41.13 45.17 41.38 Q41.17 41.63 37.15 41.46 Q33.13 41.3 29.28 40.7 Q25.42 40.09 21.91 39.08 Q18.39 38.06 15.36 36.71 Q12.32 35.36 9.89 33.76 Q7.45 32.17 5.68 30.43 Q3.91 28.7 2.82 26.92 Q1.74 25.15 1.28 23.39 Q0.81 21.63 0.91 19.84 Q1 18.05 1.74 16.18 Q2.48 14.3 3.94 12.39 Q5.41 10.48 7.6 8.65 Q9.79 6.83 12.64 5.21 Q15.49 3.59 18.89 2.27 Q22.3 0.95 26.12 0.02 Q29.95 -0.91 34.05 -1.39 Q38.15 -1.88 38.33 -2.1 Q38.5 -2.32 38.28 -2.5 Q38.06 -2.68 33.93 -2.24 Q29.8 -1.81 25.88 -1 Q21.97 -0.2 18.41 0.95 Q14.85 2.1 11.76 3.56 Q8.66 5.02 6.12 6.77 Q3.59 8.52 1.69 10.53 Q-0.21 12.55 -1.37 14.81 Q-2.54 17.07 -2.86 19.49 Q-3.18 21.91 -2.63 24.34 Q-2.08 26.76 -0.71 29.03 Q0.66 31.31 2.75 33.38 Q4.84 35.44 7.58 37.25 Q10.33 39.05 13.64 40.53 Q16.96 42.01 20.74 43.1 Q24.52 44.2 28.62 44.84 Q32.72 45.48 36.97 45.65 Q41.21 45.83 45.43 45.57 Q49.66 45.3 53.7 44.62 Q57.75 43.93 61.49 42.87 Q65.23 41.81 68.54 40.41 Q71.86 39.02 74.64 37.34 Q77.43 35.66 79.63 33.73 Q81.83 31.8 83.34 29.63 Q84.85 27.45 85.53 25.09 Q86.2 22.72 85.95 20.33 Q85.7 17.94 84.58 15.73 Q83.46 13.53 81.63 11.59 Q79.79 9.66 77.35 8.01 Q74.92 6.36 71.98 4.99 Q69.04 3.63 65.69 2.56 Q62.35 1.49 58.69 0.7 Q55.04 -0.09 51.16 -0.57 Q47.29 -1.06 43.3 -1.19 Q39.3 -1.32 35.33 -1.08 Q31.35 -0.84 27.53 -0.22 Q23.7 0.41 20.28 1.71 Q16.87 3.01 13.99 4.58 Q11.12 6.15 10.88 6.79 Q10.64 7.42 11.27 7.66 Z",
        "fill +5.6 M9.62 6.47 Q10.44 6.84 13.39 6.04 Q16.34 5.24 19.63 4.73 Q22.92 4.22 26.44 3.99 Q29.96 3.76 33.52 3.92 Q37.07 4.09 40.45 4.6 Q43.84 5.12 46.89 5.92 Q49.95 6.72 52.57 7.73 Q55.2 8.74 57.24 9.94 Q59.28 11.15 60.66 12.5 Q62.04 13.85 62.75 15.43 Q63.47 17.01 62.64 18.62 Q61.82 20.23 60.24 21.7 Q58.67 23.16 56.35 24.51 Q54.03 25.86 51.04 26.95 Q48.06 28.04 44.58 28.78 Q41.11 29.51 37.36 29.84 Q33.6 30.17 29.79 30.08 Q25.98 29.99 22.33 29.47 Q18.68 28.94 15.42 28.02 Q12.16 27.09 9.47 25.83 Q6.79 24.57 4.82 23.09 Q2.85 21.61 1.61 20 Q0.37 18.4 0.05 16.59 Q-0.27 14.78 0.66 13.06 Q1.59 11.34 3.15 9.62 Q4.71 7.89 7.04 6.19 Q9.37 4.48 12.46 3.04 Q15.54 1.6 19.23 0.66 Q22.92 -0.29 23.21 -0.74 Q23.49 -1.2 23.04 -1.48 Q22.58 -1.76 18.79 -0.98 Q14.99 -0.2 11.57 0.95 Q8.16 2.09 5.36 3.71 Q2.56 5.32 0.66 7.45 Q-1.24 9.58 -1.87 12.03 Q-2.51 14.48 -2.4 16.89 Q-2.28 19.31 -1.13 21.7 Q0.02 24.09 2.23 26.14 Q4.45 28.19 7.46 29.79 Q10.47 31.4 14.06 32.52 Q17.64 33.64 21.59 34.27 Q25.54 34.9 29.64 35.03 Q33.74 35.16 37.8 34.81 Q41.85 34.46 45.66 33.61 Q49.46 32.76 52.79 31.41 Q56.12 30.05 58.75 28.21 Q61.38 26.37 63.03 24.11 Q64.68 21.84 64.99 19.44 Q65.3 17.04 65.01 14.73 Q64.72 12.43 63.22 10.36 Q61.73 8.3 59.39 6.7 Q57.05 5.09 54.17 3.89 Q51.28 2.69 48.01 1.78 Q44.73 0.87 41.12 0.3 Q37.51 -0.28 33.72 -0.48 Q29.93 -0.67 26.13 -0.42 Q22.34 -0.17 18.82 0.7 Q15.29 1.57 12.41 3.01 Q9.52 4.45 9.15 5.28 Q8.79 6.11 9.62 6.47 Z",
        "pixels +7 M17 -3 h10 v1 h-10 z M13 -2 h19 v1 h-19 z M10 -1 h25 v1 h-25 z M8 0 h30 v1 h-30 z M7 1 h32 v1 h-32 z M6 2 h7 v1 h-7 z M30 2 h11 v1 h-11 z M5 3 h5 v1 h-5 z M33 3 h9 v1 h-9 z M3 4 h5 v1 h-5 z M36 4 h7 v1 h-7 z M2 5 h5 v1 h-5 z M37 5 h7 v1 h-7 z M1 6 h5 v1 h-5 z M39 6 h5 v1 h-5 z M1 7 h3 v1 h-3 z M41 7 h3 v1 h-3 z M0 8 h3 v2 h-3 z M41 8 h4 v1 h-4 z M42 9 h3 v1 h-3 z M-1 10 h3 v4 h-3 z M43 10 h2 v4 h-2 z M-1 14 h4 v1 h-4 z M42 14 h3 v1 h-3 z M0 15 h4 v1 h-4 z M41 15 h4 v1 h-4 z M0 16 h5 v1 h-5 z M40 16 h4 v1 h-4 z M1 17 h5 v1 h-5 z M38 17 h6 v1 h-6 z M1 18 h7 v1 h-7 z M37 18 h6 v1 h-6 z M2 19 h9 v1 h-9 z M34 19 h9 v1 h-9 z M3 20 h11 v1 h-11 z M31 20 h11 v1 h-11 z M5 21 h17 v1 h-17 z M23 21 h17 v1 h-17 z M6 22 h33 v1 h-33 z M8 23 h29 v1 h-29 z M11 24 h23 v1 h-23 z M14 25 h17 v1 h-17 z",
        "stroke 1.6 +2.7 M0.56 9.12 Q2.91 6.45 4.34 5.63 Q5.77 4.81 7.38 4.41 Q8.98 4.01 10.71 3.91 Q12.44 3.81 14.28 3.91 Q16.11 4 18.01 4.26 Q19.91 4.52 21.81 4.91 Q23.72 5.3 25.58 5.76 L27.44 6.22 M24.86 3.87 Q26.17 5.02 26.81 5.62 L27.44 6.22 M24.01 7.45 Q25.69 6.73 26.56 6.47 L27.44 6.22",
        "fill +3.9 M1.15 15.83 Q1.58 15.92 4.57 14.39 Q7.57 12.87 10.38 11.58 Q13.19 10.28 16.07 9.44 Q18.94 8.6 21.88 8.16 Q24.82 7.72 27.8 7.64 Q30.78 7.56 33.79 7.79 Q36.79 8.02 39.79 8.49 Q42.8 8.96 45.78 9.59 Q48.77 10.23 51.78 10.68 Q54.8 11.14 57.75 11.65 Q60.69 12.17 60.86 12.07 Q61.02 11.97 60.92 11.81 Q60.83 11.65 57.99 10.7 Q55.15 9.75 52.24 8.75 Q49.34 7.76 46.31 7.09 Q43.28 6.41 40.19 5.89 Q37.11 5.37 33.98 5.11 Q30.86 4.84 27.72 4.92 Q24.58 5 21.47 5.46 Q18.36 5.92 15.29 6.81 Q12.22 7.71 9.22 9.08 Q6.22 10.46 3.56 12.68 Q0.9 14.89 0.81 15.32 Q0.73 15.74 1.15 15.83 Z M55.86 8.05 Q55.88 8.48 56.86 9.62 Q57.83 10.77 59.23 11.42 Q60.62 12.07 60.77 12.06 Q60.93 12.04 60.91 11.89 Q60.9 11.74 60.01 10.51 Q59.12 9.29 57.91 8.43 Q56.7 7.58 56.27 7.6 Q55.84 7.62 55.86 8.05 Z M54.8 14.65 Q55.21 14.79 56.65 14.22 Q58.09 13.66 59.46 12.88 Q60.83 12.11 60.89 11.97 Q60.96 11.84 60.83 11.77 Q60.69 11.7 59.07 11.89 Q57.46 12.09 56.07 12.89 Q54.68 13.69 54.53 14.1 Q54.39 14.5 54.8 14.65 Z",
    ];

    fn golden_line(
        (_, kind, frame, input, grain, _): &Case,
        seed: u64,
    ) -> Result<String, ValueError> {
        let s = sketch(&spec(*kind, *frame, seed, *input, *grain)?)?;
        Ok(format!(
            "{} +{} {}",
            paint_name(s.paint),
            s.overshoot,
            s.path
        ))
    }

    #[test]
    fn twelve_golden_cases() -> R {
        let mut stale = Vec::new();
        for (seed, case) in (1..).zip(GOLDEN.iter()) {
            let line = golden_line(case, seed)?;
            if line != case.5 {
                stale.push(format!("{}:\n        \"{line}\",", case.0));
            }
        }
        assert!(
            stale.is_empty(),
            "golden cases changed:\n{}",
            stale.join("\n")
        );
        Ok(())
    }

    /// Writes the golden cases as one SVG sheet to the file `SKETCH_PREVIEW` names, to look at:
    /// `SKETCH_PREVIEW=/tmp/sketches.svg cargo test -p flow-engine preview_sheet -- --ignored`.
    #[test]
    #[ignore = "writes a picture for a person to look at"]
    fn preview_sheet() -> R {
        let Ok(out) = std::env::var("SKETCH_PREVIEW") else {
            return Ok(());
        };
        let (mut svg, mut y) = (String::new(), 8.0);
        for (seed, case) in (1..).zip(GOLDEN.iter()) {
            let (name, kind, frame, input, grain, _) = case;
            let s = sketch(&spec(*kind, *frame, seed, *input, *grain)?)?;
            let [vx, vy, vw, vh] =
                [s.reach.min_x, s.reach.min_y, s.reach.width, s.reach.height].map(Decimal::to_f64);
            let paint = match s.paint {
                Paint::Stroke { width } => {
                    format!(
                        r#"fill="none" stroke="black" stroke-width="{width}" stroke-linecap="round" stroke-linejoin="round""#
                    )
                }
                Paint::Fill => r#"fill="black""#.to_owned(),
                Paint::Pixels => r#"fill="black" shape-rendering="crispEdges""#.to_owned(),
            };
            let _ = write!(
                svg,
                r#"<text x="8" y="{}" font-size="10">{name}</text><svg x="8" y="{}" width="{}" height="{}" viewBox="{vx} {vy} {vw} {vh}"><rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="silver" stroke-width="0.3"/><path d="{}" {paint}/></svg>"#,
                y + 10.0,
                y + 14.0,
                vw * 3.0,
                vh * 3.0,
                frame[0],
                frame[1],
                frame[2],
                frame[3],
                s.path
            );
            y += vh * 3.0 + 26.0;
        }
        std::fs::write(
            out,
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="{y}">{svg}</svg>"#
            ),
        )?;
        Ok(())
    }
}

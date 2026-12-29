//! Seeded hand-drawn strokes for theme frames and marks (EPC-025, build plan §B.2, ENGINE-04).
//!
//! [`sketch`] turns a kind, a box, a seed, a wobble, a width and a pressure into checked
//! [`PathData`]: ink's pencil frames, galley's proof marks, bitfire's pixel brush. One input gives
//! one text on every platform: SplitMix64, and only operations that IEEE 754 defines exactly.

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
    /// A theme's `seeds: n` variants are seeds 1 to n.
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
    /// The box grown by `overshoot`, rounded out to 0.01; the path was parsed against it.
    pub reach: ViewBox,
}

/// Draws `spec`. A wobble, a width, a pressure, a box or a pixel outside its bounds, or a pixel
/// grid over [`MAX_CELLS`] a side, is refused with [`ValueError::OutOfBounds`]; pixels whose
/// rectangles pass [`MAX_PATH_BYTES`] (a long tight squiggle at 1 px) with `TooLong`.
pub fn sketch(spec: &SketchSpec) -> Result<Sketch, ValueError> {
    let (wobble, width, pressure) = (spec.wobble, spec.width, spec.pressure);
    let f = spec.frame;
    let [x0, y0, w, h] = [f.min_x, f.min_y, f.width, f.height].map(Decimal::to_f64);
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
    // The reach is rounded out to 0.01, so that no coordinate can round out of it.
    let [rx, ry] = [x0 - o, y0 - o].map(|v| (v * 100.0 + 1e-7).floor() / 100.0);
    let grown = |lo: f64, hi: f64| match cell {
        None => Ok((hi * 100.0 - 1e-7).ceil() / 100.0 - lo),
        Some(c) => within(((hi - lo) / c - 1e-9).ceil(), [1.0, MAX_CELLS]).map(|n| n * c),
    };
    let (gw, gh) = (grown(rx, x0 + w + o)?, grown(ry, y0 + h + o)?);
    let reach = ViewBox::new(rx, ry, gw, gh)?;
    let text = DENSITIES.into_iter().find_map(|density| {
        let mut pen = Pen {
            wobble,
            density,
            rng: Rng::new(spec.seed, spec.kind),
        };
        let lines = draw(spec.kind, [x0, y0, x0 + w, y0 + h], width, &mut pen);
        let mut widths = |line: &Line| style.half_widths(line, width, pressure, &mut pen.rng);
        let strokes: Vec<_> = lines.iter().map(|line| (line, widths(line))).collect();
        let mut out = Writer::default();
        match (cell, style) {
            (Some(c), _) => out.pixels(&strokes, [rx, ry, gw, gh], c),
            (None, Style::Even) => {
                for (Line(pts, _), _) in &strokes {
                    out.open(pts);
                }
            }
            (None, Style::Pencil | Style::Nib) => {
                for (Line(pts, _), hw) in &strokes {
                    out.closed(&outline(pts, hw));
                }
            }
        }
        (out.0.len() <= MAX_PATH_BYTES).then_some(out.0)
    });
    let max = MAX_PATH_BYTES;
    let path = PathData::parse(&text.ok_or(ValueError::TooLong { max })?, reach)?;
    Ok(Sketch {
        path,
        paint,
        overshoot: Decimal::from_f64(o)?,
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
    // A two-point line, a dash at low detail, gets no caps: four points, a cheaper lens.
    let mut ring: Vec<P> = (last > 1).then(|| at(0, -1.0, 0.0)).into_iter().collect();
    ring.extend((0..=last).map(|i| at(i, 0.0, 1.0)));
    ring.extend((last > 1).then(|| at(last, 1.0, 0.0)));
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
    /// next (half that for dashes), as a hand draws a line: a tilt, a bow and slow noise, together
    /// never more than the wobble off it. Given a width, each side is cut into dashes.
    fn sides(&mut self, [x0, y0, x1, y1]: [f64; 4], dashed: Option<f64>) -> Vec<Line> {
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
        let mut out = Vec::new();
        for pair in corners.windows(2) {
            let &[a, b] = pair else { continue };
            let ([dir, normal], wobble) = (axes(sub(b, a)), self.wobble);
            let over = OVERRUN * if dashed.is_some() { 0.5 } else { 1.0 };
            let a = sub(a, scale(dir, over * self.rng.range(0.4, 1.0)));
            let b = add(b, scale(dir, over * self.rng.range(0.3, 1.0)));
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
            let m = if self.density < 0.9 { 1 } else { 2 };
            let (dash, gap, env, m) = match dashed {
                None => (len, 0.0, EDGE, n),
                Some(width) => (3.2 * width + 2.0, 2.6 * width + 1.8, DASH, m),
            };
            // Dashes fill the side and end on its corners; the last detail levels thin them out.
            let thin = (self.density / 0.55).min(1.0);
            let count = ((len + gap) / (dash + gap) * thin * thin).round().max(1.0) as usize;
            let stretch = len / (count as f64 * (dash + gap) - gap);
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

    /// A wave from `u0` to `u1` of the box's width: `cycles` uneven periods from `phase` turns, of
    /// up to `amp` times the half height, a tilt and a bow up to `lean`, noise up to half the wobble.
    fn wave(&mut self, frame: [f64; 4], span: [f64; 2], shape: [f64; 4]) -> Line {
        let ([u0, u1], [cycles, amp, lean, phase]) = (span, shape);
        let [x0, y0, x1, y1] = frame;
        let (w, mid, half) = (x1 - x0, f64::midpoint(y0, y1), (y1 - y0) / 2.0);
        let per_cycle = if self.density < 0.5 { 6.0 } else { 8.0 };
        let n = (cycles * per_cycle) as usize;
        let n = self.segments(w * (u1 - u0), 8.0, [6, 48]).max(n);
        let r = &mut self.rng;
        let [t0, t1, bow] = [r.signed(), r.signed(), r.range(-0.3, 1.0)];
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
        let bend = h.min(w) * r.range(0.15, 0.5);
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
    // An underline: about two soft periods, starting and ending a little inside the box.
    let mut soft = |start: f64, end: f64| {
        let (cycles, amp) = (r.range(1.4, 2.2), r.range(0.35, 0.6));
        let shape = [cycles, amp, 0.4, r.range(0.0, 1.0)];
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
            // One shape for both lines, so that they run side by side.
            let ([(upper, shape), (lower, _)], mid) =
                ([soft(0.04, 0.94), soft(0.16, 0.92)], f64::midpoint(y0, y1));
            let first = pen.wave([x0, y0, x1, mid], upper, shape);
            vec![first, pen.wave([x0, mid, x1, y1], lower, shape)]
        }
        SketchKind::Squiggle => {
            // Half-waves about 1.2 times the box's height wide, at least four.
            let wide = (1.2 * (y1 - y0)).max(3.0);
            let halves = ((x1 - x0) / wide).round().clamp(4.0, 24.0);
            let shape = [halves / 2.0, 0.85, 0.15, r.range(0.0, 1.0)];
            vec![pen.wave(frame, [0.0, 1.0], shape)]
        }
        SketchKind::Ring => vec![pen.ring(frame, [0.06, 0.14], MARK)],
        SketchKind::BrushRing => vec![pen.ring(frame, [0.08, 0.16], NIB)],
        SketchKind::Arrow => pen.arrow(frame),
    }
}

/// Path data with every coordinate rounded to 0.01.
#[derive(Default)]
struct Writer(String);

impl Writer {
    /// A command and its points: hundredths divided by 100 print as that decimal on any platform.
    fn put(&mut self, letter: char, pts: &[P]) {
        let start = if self.0.is_empty() { "" } else { " " };
        // Writing to a String cannot fail.
        let _ = write!(self.0, "{start}{letter}");
        for (k, &[x, y]) in pts.iter().enumerate() {
            let [x, y] = [x, y].map(|v| (v * 100.0).round() as i64 as f64 / 100.0);
            let _ = write!(self.0, "{}{x} {y}", if k > 0 { " " } else { "" });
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
        self.0.push_str(" Z");
    }

    /// The strokes sampled to pixels: a pixel is set when its centre lies within the half width (at
    /// least half a pixel) of a segment. A run in a row is a rectangle; the next row can grow it.
    fn pixels(&mut self, strokes: &[(&Line, Vec<f64>)], [ox, oy, w, h]: [f64; 4], c: f64) {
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
            let _ = write!(self.0, " h{len} v{tall} h-{len} z");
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
            // Tall and narrow, and wide and flat.
            [0.0, 0.0, 100.0, 500.0],
            [0.0, 0.0, 30.0, 200.0],
            [0.0, 0.0, 4.0, 512.0],
            [0.0, 0.0, 512.0, 4.0],
            // Off the 0.01 grid: a point may round 0.005 past the overshoot, never past the reach.
            [0.1234, -3.4567, 60.5, 20.0001],
        ];
        let inputs = [
            [0.0, 1.0, 0.0],
            [0.6, 1.6, 0.0],
            [2.0, 2.0, 0.6],
            [3.0, 3.0, 1.0],
            // The thinnest pencil: the most dashes, the longest path.
            [0.5, 1.0, 1.0],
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
                            let on_grid = frame.iter().all(|v| (v * 100.0).fract().abs() < 1e-6);
                            let o = s.overshoot.to_f64() + if on_grid { 1e-9 } else { 0.005 };
                            let [x, y, w, h] = frame;
                            let inset = match s.paint {
                                Paint::Stroke { width } => width.to_f64() / 2.0,
                                Paint::Fill | Paint::Pixels => 0.0,
                            };
                            for [px, py] in points(&s.path) {
                                let inside = px >= x - o + inset
                                    && px <= x + w + o - inset
                                    && py >= y - o + inset
                                    && py <= y + h + o - inset;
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
        assert!(drawn > 2500, "{drawn}");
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
        let code = |s: SketchSpec| sketch(&s).err().map(|e| e.code());
        let [out, bad] = [Some("out_of_bounds"), Some("invalid_value")];
        // Both ends of every bound draw; a step past either end is refused.
        for (wobble, want) in [(0.0, None), (3.0, None), (-0.01, out), (3.01, out)] {
            assert_eq!(code(SketchSpec { wobble, ..base }), want, "wobble {wobble}");
        }
        for (width, want) in [(1.0, None), (3.0, None), (0.99, out), (3.01, out)] {
            assert_eq!(code(SketchSpec { width, ..base }), want, "width {width}");
        }
        for (pressure, want) in [(0.0, None), (1.0, None), (-0.01, out), (1.01, out)] {
            assert_eq!(
                code(SketchSpec { pressure, ..base }),
                want,
                "pressure {pressure}"
            );
        }
        assert_eq!(
            code(SketchSpec {
                pressure: f64::NAN,
                ..base
            }),
            bad
        );
        assert_eq!(
            code(SketchSpec {
                wobble: f64::INFINITY,
                ..base
            }),
            bad
        );
        for (frame, want) in [
            ([-512.0, -512.0, 4.0, 4.0], None),
            ([512.0, 512.0, 512.0, 512.0], None),
            ([-512.01, 0.0, 40.0, 20.0], out),
            ([0.0, -512.01, 40.0, 20.0], out),
            ([512.01, 0.0, 40.0, 20.0], out),
            ([0.0, 512.01, 40.0, 20.0], out),
            ([0.0, 0.0, 3.99, 20.0], out),
            ([0.0, 0.0, 40.0, 3.99], out),
            ([0.0, 0.0, 512.01, 20.0], out),
            ([0.0, 0.0, 40.0, 512.01], out),
        ] {
            let frame = ViewBox::new(frame[0], frame[1], frame[2], frame[3])?;
            assert_eq!(code(SketchSpec { frame, ..base }), want, "{frame:?}");
        }
        for (cell, want) in [(1, None), (MAX_CELL, None), (0, out), (MAX_CELL + 1, out)] {
            let grain = Grain::Pixel { cell };
            assert_eq!(code(SketchSpec { grain, ..base }), want, "cell {cell}");
        }
        // This pen's overshoot at 1 px is 5 cells: a 150 px box is 160 cells, 151 px one more.
        for (side, want) in [(150.0, None), (151.0, out)] {
            let (frame, grain) = (
                ViewBox::new(0.0, 0.0, side, 20.0)?,
                Grain::Pixel { cell: 1 },
            );
            assert_eq!(
                code(SketchSpec {
                    frame,
                    grain,
                    ..base
                }),
                want,
                "{side}"
            );
            let frame = ViewBox::new(0.0, 0.0, 20.0, side)?;
            assert_eq!(
                code(SketchSpec {
                    frame,
                    grain,
                    ..base
                }),
                want,
                "{side}"
            );
        }
        Ok(())
    }

    #[test]
    fn dashes_follow_the_side_and_end_on_the_corners() -> R {
        // Stroked, the longest side keeps the pen's dash; in pencil, a 160 px box keeps it too.
        for (frame, pen) in [
            ([0.0, 0.0, 400.0, 60.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, 160.0, 160.0], [0.0, 1.6, 0.5]),
        ] {
            let s = sketch(&spec(SketchKind::DashedBox, frame, 1, pen, Grain::Hand)?)?;
            let dashes = s
                .path
                .segments()
                .iter()
                .filter(|seg| matches!(seg.command, PathCommand::Move))
                .count();
            let period = 3.2 * pen[1] + 2.0 + 2.6 * pen[1] + 1.8;
            let want = 2.0 * (frame[2] + frame[3]) / period;
            assert!(
                (dashes as f64 - want).abs() <= 4.0 + 0.04 * want,
                "{frame:?}: {dashes} for {want}"
            );
        }
        // With no wobble, the dashes of each side reach past both of its corners.
        let rng = Rng::new(1, SketchKind::DashedBox);
        let mut pen = Pen {
            wobble: 0.0,
            density: 1.0,
            rng,
        };
        let lines = pen.sides([0.0, 0.0, 20.0, 40.0], Some(3.0));
        for (axis, at, end) in [
            (1, 0.0, 20.0),
            (0, 20.0, 40.0),
            (1, 40.0, 20.0),
            (0, 0.0, 40.0),
        ] {
            let on_side = |Line(p, _): &&Line| p.iter().all(|q| (q[axis] - at).abs() < 1e-9);
            let along = lines
                .iter()
                .filter(on_side)
                .flat_map(|Line(p, _)| p.iter().map(|q| q[1 - axis]));
            let (min, max) = along.fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            assert!(min < 0.0 && max > end, "side at {at}: {min} to {max}");
        }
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
    /// and pencil forms of the frames, the underline, the ring and the arrow. Each line is the paint, the
    /// overshoot and the path; the seed is the case's place in the list. A change to the
    /// drawing shows here: check the new pictures (`preview_sheet`), then paste the new lines.
    const GOLDEN: [Case; 14] = [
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
        (
            "pencil frame",
            SketchKind::Box,
            [4.0, 4.0, 56.0, 56.0],
            [0.6, 2.0, 0.6],
            Grain::Hand,
            GOLDEN_TEXT[12],
        ),
        (
            "pencil dashed frame",
            SketchKind::DashedBox,
            [4.0, 4.0, 56.0, 40.0],
            [0.8, 2.0, 0.6],
            Grain::Hand,
            GOLDEN_TEXT[13],
        ),
    ];

    const GOLDEN_TEXT: [&str; 14] = [
        "stroke 1.6 +2.91 M3.15 3.63 Q17.61 4.12 24.84 4.07 Q32.07 4.02 39.3 3.9 Q46.53 3.78 53.77 3.71 L61 3.63 M59.76 3.06 Q60.11 17.42 60.13 24.6 Q60.14 31.78 60.12 38.97 Q60.1 46.15 60.05 53.33 L59.99 60.51 M60.62 59.9 Q46.3 60.25 39.14 60.14 Q31.98 60.03 24.81 59.92 Q17.65 59.8 10.49 60 L3.33 60.2 M3.8 61.13 Q4.18 46.66 4.09 39.43 Q4 32.19 3.89 24.96 Q3.79 17.73 3.91 10.49 L4.03 3.26",
        "stroke 2 +3.3 M3.45 3.87 Q8.1 3.84 10.43 3.8 L12.76 3.75 M19.57 3.63 Q23.52 3.62 25.49 3.68 L27.46 3.75 M35.86 4.24 Q39.7 4.38 41.62 4.38 L43.54 4.39 M51.26 4.31 Q55.89 4.26 58.2 4.24 L60.51 4.22 M59.72 3.68 Q59.86 8.48 59.99 10.88 L60.12 13.28 M60.43 19.67 Q60.5 24.28 60.44 26.58 L60.37 28.88 M60.02 35.34 Q59.76 39.89 59.67 42.17 L59.58 44.44 M60.58 44.36 Q56.58 44.32 54.59 44.29 L52.59 44.26 M44.9 44.15 Q40.01 44.13 37.57 44.11 L35.13 44.09 M28.19 44.02 Q23.88 44 21.72 44.01 L19.56 44.01 M12.69 44.1 Q8.08 44.16 5.78 44.18 L3.47 44.2 M4.07 44.46 Q4.01 40.01 3.94 37.78 L3.87 35.56 M3.61 27.85 Q3.57 24.14 3.6 22.29 L3.62 20.43 M3.83 12.92 Q3.98 8.13 4.02 5.73 L4.06 3.34",
        "stroke 1.6 +2.8 M2.29 2.92 Q7.37 3.77 9.91 3.77 Q12.45 3.78 15 3.34 Q17.54 2.9 20.08 2.29 Q22.62 1.67 25.16 1.25 Q27.7 0.83 30.25 0.87 Q32.79 0.9 35.33 1.35 Q37.87 1.81 40.41 2.38 Q42.96 2.95 45.5 3.25 Q48.04 3.55 50.58 3.38 Q53.12 3.21 55.66 2.75 Q58.21 2.28 60.75 1.87 L63.29 1.45",
        "fill +4.6 M0.87 5.47 Q1.29 6.03 3.68 6.93 Q6.06 7.84 8.62 7.74 Q11.19 7.64 13.67 7.1 Q16.15 6.56 18.48 5.95 Q20.81 5.33 23 5.04 Q25.19 4.76 27.35 4.97 Q29.52 5.17 31.79 5.79 Q34.07 6.41 36.52 7.1 Q38.97 7.79 41.57 8 Q44.16 8.21 46.72 7.8 Q49.28 7.4 51.67 6.58 Q54.07 5.76 56.29 4.8 Q58.51 3.83 60.82 3.43 Q63.13 3.02 63.32 2.8 Q63.51 2.58 63.29 2.39 Q63.08 2.2 60.64 2.12 Q58.21 2.03 55.69 2.29 Q53.16 2.54 50.81 3.16 Q48.46 3.78 46.28 4.1 Q44.09 4.41 41.94 4.08 Q39.79 3.75 37.5 3.06 Q35.21 2.37 32.74 1.7 Q30.27 1.04 27.69 0.8 Q25.11 0.56 22.56 0.88 Q20 1.21 17.59 1.84 Q15.17 2.48 12.91 2.98 Q10.65 3.47 8.47 3.56 Q6.28 3.65 3.93 3.87 Q1.57 4.08 1.01 4.5 Q0.46 4.92 0.87 5.47 Z",
        "fill +4.25 M1.74 3.56 Q2.22 3.92 4.78 4.01 Q7.33 4.09 9.77 4.01 Q12.21 3.94 14.68 4.12 Q17.15 4.3 19.68 4.59 Q22.21 4.87 24.79 5.05 Q27.37 5.24 29.98 5.24 Q32.6 5.23 35.2 4.97 Q37.8 4.7 40.33 4.31 Q42.86 3.91 45.31 3.7 Q47.76 3.5 50.22 3.57 Q52.67 3.64 55.22 3.65 Q57.78 3.66 60.34 3.75 Q62.91 3.84 63.1 3.69 Q63.29 3.54 63.14 3.35 Q62.99 3.17 60.49 2.63 Q57.98 2.09 55.47 1.4 Q52.95 0.71 50.33 0.51 Q47.71 0.31 45.09 0.54 Q42.48 0.76 39.93 1.18 Q37.39 1.6 34.92 1.86 Q32.46 2.12 30 2.05 Q27.54 1.98 25.05 1.68 Q22.56 1.39 20.02 1.1 Q17.48 0.82 14.88 0.63 Q12.28 0.44 9.65 0.52 Q7.02 0.6 4.5 1.42 Q1.98 2.24 1.62 2.72 Q1.26 3.21 1.74 3.56 Z M5.93 10.01 Q6.37 10.33 8.76 10.48 Q11.16 10.62 13.43 10.47 Q15.7 10.33 17.97 10.46 Q20.24 10.59 22.57 10.91 Q24.91 11.22 27.32 11.48 Q29.74 11.75 32.19 11.77 Q34.64 11.78 37.07 11.53 Q39.49 11.27 41.83 10.93 Q44.18 10.59 46.45 10.42 Q48.72 10.24 51.01 10.16 Q53.29 10.08 55.67 10.08 Q58.05 10.08 60.43 10.23 Q62.81 10.37 63 10.23 Q63.19 10.08 63.04 9.89 Q62.9 9.7 60.56 9.23 Q58.23 8.76 55.89 8.12 Q53.55 7.48 51.12 7.12 Q48.69 6.77 46.24 6.94 Q43.8 7.11 41.43 7.45 Q39.05 7.8 36.76 8.04 Q34.47 8.29 32.2 8.27 Q29.94 8.26 27.64 8 Q25.33 7.74 22.95 7.43 Q20.57 7.11 18.13 6.97 Q15.68 6.83 13.24 6.98 Q10.79 7.14 8.47 7.98 Q6.15 8.82 5.82 9.25 Q5.5 9.69 5.93 10.01 Z",
        "fill +3.45 M-0.35 1.75 Q-0.05 2.1 0.93 2.34 Q1.91 2.57 2.78 3.36 Q3.66 4.14 4.78 5.27 Q5.9 6.4 7.31 7.27 Q8.72 8.14 10.31 7.83 Q11.9 7.52 13.15 6.44 Q14.4 5.37 15.47 4.37 Q16.54 3.37 17.39 2.92 Q18.24 2.47 18.98 2.58 Q19.71 2.68 20.67 3.4 Q21.63 4.12 22.78 5.22 Q23.93 6.31 25.34 7.09 Q26.75 7.87 28.32 7.58 Q29.89 7.3 31.15 6.21 Q32.42 5.11 33.5 3.99 Q34.58 2.86 35.41 2.34 Q36.23 1.81 36.91 1.98 Q37.59 2.15 38.57 3.1 Q39.55 4.05 40.72 5.37 Q41.88 6.69 43.31 7.59 Q44.75 8.49 46.33 8.11 Q47.92 7.72 49.15 6.57 Q50.38 5.42 51.43 4.41 Q52.48 3.41 53.33 3 Q54.19 2.58 54.96 2.72 Q55.74 2.86 56.76 3.55 Q57.77 4.24 58.97 5.14 Q60.17 6.05 61.5 6.57 Q62.84 7.1 64.18 6.86 Q65.51 6.62 66.68 5.72 Q67.84 4.81 68.92 3.66 Q70 2.52 71.1 1.83 Q72.19 1.14 72.25 0.89 Q72.31 0.65 72.06 0.59 Q71.81 0.53 70.65 1.2 Q69.5 1.88 68.33 2.93 Q67.16 3.99 66.07 4.66 Q64.99 5.32 64.07 5.33 Q63.16 5.35 62.25 4.81 Q61.33 4.26 60.28 3.3 Q59.23 2.34 57.99 1.44 Q56.76 0.54 55.29 0.3 Q53.81 0.07 52.42 0.7 Q51.02 1.33 49.82 2.44 Q48.62 3.56 47.6 4.54 Q46.58 5.52 45.92 5.74 Q45.25 5.95 44.44 5.36 Q43.62 4.76 42.53 3.51 Q41.45 2.25 40.18 1.07 Q38.91 -0.11 37.34 -0.45 Q35.77 -0.78 34.34 0.01 Q32.92 0.8 31.75 1.99 Q30.58 3.18 29.6 4.05 Q28.61 4.91 27.93 5.07 Q27.25 5.22 26.41 4.69 Q25.57 4.17 24.47 3.11 Q23.37 2.06 22.08 1.13 Q20.79 0.2 19.27 0.01 Q17.76 -0.18 16.36 0.49 Q14.96 1.17 13.78 2.27 Q12.6 3.37 11.6 4.26 Q10.6 5.15 9.94 5.32 Q9.28 5.5 8.44 4.92 Q7.6 4.33 6.47 3.22 Q5.34 2.11 3.97 1.41 Q2.59 0.72 1.32 0.76 Q0.05 0.81 -0.3 1.11 Q-0.65 1.4 -0.35 1.75 Z",
        "stroke 1.8 +2.8 M3.62 3.05 Q5.55 1.85 6.66 1.62 Q7.78 1.39 8.9 1.56 Q10.03 1.72 11.03 2.24 Q12.04 2.77 12.84 3.58 Q13.64 4.4 14.15 5.45 Q14.66 6.49 14.79 7.67 Q14.92 8.86 14.61 10.02 Q14.29 11.18 13.57 12.16 Q12.85 13.14 11.84 13.81 Q10.83 14.49 9.65 14.78 Q8.47 15.07 7.25 14.95 Q6.04 14.83 4.94 14.3 Q3.84 13.77 2.99 12.89 Q2.14 12.01 1.64 10.9 Q1.14 9.79 1.04 8.57 Q0.93 7.36 1.24 6.17 Q1.55 4.99 2.25 3.98 Q2.94 2.98 3.94 2.26 Q4.94 1.55 6.12 1.21 L7.3 0.87",
        "fill +5.6 M11.27 7.66 Q11.91 7.9 14.89 6.85 Q17.87 5.79 21.24 5.15 Q24.61 4.51 28.21 3.92 Q31.81 3.33 35.59 3.11 Q39.36 2.88 43.16 3.01 Q46.97 3.13 50.66 3.57 Q54.36 4 57.83 4.73 Q61.3 5.46 64.44 6.44 Q67.58 7.43 70.26 8.67 Q72.94 9.9 75.06 11.33 Q77.18 12.77 78.65 14.34 Q80.13 15.91 80.92 17.51 Q81.71 19.12 81.87 20.72 Q82.02 22.33 81.55 23.97 Q81.07 25.61 79.9 27.29 Q78.72 28.97 76.85 30.61 Q74.98 32.26 72.47 33.76 Q69.97 35.27 66.91 36.55 Q63.85 37.84 60.34 38.84 Q56.84 39.83 53.01 40.48 Q49.18 41.13 45.17 41.38 Q41.17 41.63 37.15 41.46 Q33.13 41.3 29.28 40.7 Q25.42 40.09 21.91 39.08 Q18.39 38.06 15.36 36.71 Q12.32 35.36 9.89 33.76 Q7.45 32.17 5.68 30.43 Q3.91 28.7 2.82 26.92 Q1.74 25.15 1.28 23.39 Q0.81 21.63 0.91 19.84 Q1 18.05 1.74 16.18 Q2.48 14.3 3.94 12.39 Q5.41 10.48 7.6 8.65 Q9.79 6.83 12.64 5.21 Q15.49 3.59 18.89 2.27 Q22.3 0.95 26.12 0.02 Q29.95 -0.91 34.05 -1.39 Q38.15 -1.88 38.33 -2.1 Q38.5 -2.32 38.28 -2.5 Q38.06 -2.68 33.93 -2.24 Q29.8 -1.81 25.88 -1 Q21.97 -0.2 18.41 0.95 Q14.85 2.1 11.76 3.56 Q8.66 5.02 6.12 6.77 Q3.59 8.52 1.69 10.53 Q-0.21 12.55 -1.37 14.81 Q-2.54 17.07 -2.86 19.49 Q-3.18 21.91 -2.63 24.34 Q-2.08 26.76 -0.71 29.03 Q0.66 31.31 2.75 33.38 Q4.84 35.44 7.58 37.25 Q10.33 39.05 13.64 40.53 Q16.96 42.01 20.74 43.1 Q24.52 44.2 28.62 44.84 Q32.72 45.48 36.97 45.65 Q41.21 45.83 45.43 45.57 Q49.66 45.3 53.7 44.62 Q57.75 43.93 61.49 42.87 Q65.23 41.81 68.54 40.41 Q71.86 39.02 74.64 37.34 Q77.43 35.66 79.63 33.73 Q81.83 31.8 83.34 29.63 Q84.85 27.45 85.53 25.09 Q86.2 22.72 85.95 20.33 Q85.7 17.94 84.58 15.73 Q83.46 13.53 81.63 11.59 Q79.79 9.66 77.35 8.01 Q74.92 6.36 71.98 4.99 Q69.04 3.63 65.69 2.56 Q62.35 1.49 58.69 0.7 Q55.04 -0.09 51.16 -0.57 Q47.29 -1.06 43.3 -1.19 Q39.3 -1.32 35.33 -1.08 Q31.35 -0.84 27.53 -0.22 Q23.7 0.41 20.28 1.71 Q16.87 3.01 13.99 4.58 Q11.12 6.15 10.88 6.79 Q10.64 7.42 11.27 7.66 Z",
        "fill +5.6 M9.62 6.47 Q10.44 6.84 13.39 6.04 Q16.34 5.24 19.63 4.73 Q22.92 4.22 26.44 3.99 Q29.96 3.76 33.52 3.92 Q37.07 4.09 40.45 4.6 Q43.84 5.12 46.89 5.92 Q49.95 6.72 52.57 7.73 Q55.2 8.74 57.24 9.94 Q59.28 11.15 60.66 12.5 Q62.04 13.85 62.75 15.43 Q63.47 17.01 62.64 18.62 Q61.82 20.23 60.24 21.7 Q58.67 23.16 56.35 24.51 Q54.03 25.86 51.04 26.95 Q48.06 28.04 44.58 28.78 Q41.11 29.51 37.36 29.84 Q33.6 30.17 29.79 30.08 Q25.98 29.99 22.33 29.47 Q18.68 28.94 15.42 28.02 Q12.16 27.09 9.47 25.83 Q6.79 24.57 4.82 23.09 Q2.85 21.61 1.61 20 Q0.37 18.4 0.05 16.59 Q-0.27 14.78 0.66 13.06 Q1.59 11.34 3.15 9.62 Q4.71 7.89 7.04 6.19 Q9.37 4.48 12.46 3.04 Q15.54 1.6 19.23 0.66 Q22.92 -0.29 23.21 -0.74 Q23.49 -1.2 23.04 -1.48 Q22.58 -1.76 18.79 -0.98 Q14.99 -0.2 11.57 0.95 Q8.16 2.09 5.36 3.71 Q2.56 5.32 0.66 7.45 Q-1.24 9.58 -1.87 12.03 Q-2.51 14.48 -2.4 16.89 Q-2.28 19.31 -1.13 21.7 Q0.02 24.09 2.23 26.14 Q4.45 28.19 7.46 29.79 Q10.47 31.4 14.06 32.52 Q17.64 33.64 21.59 34.27 Q25.54 34.9 29.64 35.03 Q33.74 35.16 37.8 34.81 Q41.85 34.46 45.66 33.61 Q49.46 32.76 52.79 31.41 Q56.12 30.05 58.75 28.21 Q61.38 26.37 63.03 24.11 Q64.68 21.84 64.99 19.44 Q65.3 17.04 65.01 14.73 Q64.72 12.43 63.22 10.36 Q61.73 8.3 59.39 6.7 Q57.05 5.09 54.17 3.89 Q51.28 2.69 48.01 1.78 Q44.73 0.87 41.12 0.3 Q37.51 -0.28 33.72 -0.48 Q29.93 -0.67 26.13 -0.42 Q22.34 -0.17 18.82 0.7 Q15.29 1.57 12.41 3.01 Q9.52 4.45 9.15 5.28 Q8.79 6.11 9.62 6.47 Z",
        "pixels +7 M17 -3 h10 v1 h-10 z M13 -2 h19 v1 h-19 z M10 -1 h25 v1 h-25 z M8 0 h30 v1 h-30 z M7 1 h32 v1 h-32 z M6 2 h7 v1 h-7 z M30 2 h11 v1 h-11 z M5 3 h5 v1 h-5 z M33 3 h9 v1 h-9 z M3 4 h5 v1 h-5 z M36 4 h7 v1 h-7 z M2 5 h5 v1 h-5 z M37 5 h7 v1 h-7 z M1 6 h5 v1 h-5 z M39 6 h5 v1 h-5 z M1 7 h3 v1 h-3 z M41 7 h3 v1 h-3 z M0 8 h3 v2 h-3 z M41 8 h4 v1 h-4 z M42 9 h3 v1 h-3 z M-1 10 h3 v4 h-3 z M43 10 h2 v4 h-2 z M-1 14 h4 v1 h-4 z M42 14 h3 v1 h-3 z M0 15 h4 v1 h-4 z M41 15 h4 v1 h-4 z M0 16 h5 v1 h-5 z M40 16 h4 v1 h-4 z M1 17 h5 v1 h-5 z M38 17 h6 v1 h-6 z M1 18 h7 v1 h-7 z M37 18 h6 v1 h-6 z M2 19 h9 v1 h-9 z M34 19 h9 v1 h-9 z M3 20 h11 v1 h-11 z M31 20 h11 v1 h-11 z M5 21 h17 v1 h-17 z M23 21 h17 v1 h-17 z M6 22 h33 v1 h-33 z M8 23 h29 v1 h-29 z M11 24 h23 v1 h-23 z M14 25 h17 v1 h-17 z",
        "stroke 1.6 +2.7 M0.56 9.12 Q2.91 6.45 4.34 5.63 Q5.77 4.81 7.38 4.41 Q8.98 4.01 10.71 3.91 Q12.44 3.81 14.28 3.91 Q16.11 4 18.01 4.26 Q19.91 4.52 21.81 4.91 Q23.72 5.3 25.58 5.76 L27.44 6.22 M24.86 3.87 Q26.17 5.02 26.81 5.62 L27.44 6.22 M24.01 7.45 Q25.69 6.73 26.56 6.47 L27.44 6.22",
        "fill +3.9 M1.15 15.83 Q1.58 15.92 4.57 14.39 Q7.57 12.87 10.38 11.58 Q13.19 10.28 16.07 9.44 Q18.94 8.6 21.88 8.16 Q24.82 7.72 27.8 7.64 Q30.78 7.56 33.79 7.79 Q36.79 8.02 39.79 8.49 Q42.8 8.96 45.78 9.59 Q48.77 10.23 51.78 10.68 Q54.8 11.14 57.75 11.65 Q60.69 12.17 60.86 12.07 Q61.02 11.97 60.92 11.81 Q60.83 11.65 57.99 10.7 Q55.15 9.75 52.24 8.75 Q49.34 7.76 46.31 7.09 Q43.28 6.41 40.19 5.89 Q37.11 5.37 33.98 5.11 Q30.86 4.84 27.72 4.92 Q24.58 5 21.47 5.46 Q18.36 5.92 15.29 6.81 Q12.22 7.71 9.22 9.08 Q6.22 10.46 3.56 12.68 Q0.9 14.89 0.81 15.32 Q0.73 15.74 1.15 15.83 Z M55.86 8.05 Q55.88 8.48 56.86 9.62 Q57.83 10.77 59.23 11.42 Q60.62 12.07 60.77 12.06 Q60.93 12.04 60.91 11.89 Q60.9 11.74 60.01 10.51 Q59.12 9.29 57.91 8.43 Q56.7 7.58 56.27 7.6 Q55.84 7.62 55.86 8.05 Z M54.8 14.65 Q55.21 14.79 56.65 14.22 Q58.09 13.66 59.46 12.88 Q60.83 12.11 60.89 11.97 Q60.96 11.84 60.83 11.77 Q60.69 11.7 59.07 11.89 Q57.46 12.09 56.07 12.89 Q54.68 13.69 54.53 14.1 Q54.39 14.5 54.8 14.65 Z",
        "fill +3.41 M2.63 4.45 Q3.12 4.94 10.36 5.13 Q17.6 5.32 24.84 5.32 Q32.08 5.33 39.31 5.28 Q46.54 5.24 53.78 5.01 Q61.01 4.77 61.4 4.39 Q61.79 4 61.4 3.62 Q61.02 3.23 53.78 2.93 Q46.54 2.64 39.3 2.68 Q32.07 2.73 24.83 2.8 Q17.6 2.87 10.37 2.92 Q3.14 2.97 2.64 3.46 Q2.14 3.95 2.63 4.45 Z M59.12 2.8 Q58.59 3.37 58.7 10.55 Q58.81 17.73 58.77 24.9 Q58.73 32.08 58.71 39.27 Q58.68 46.46 58.94 53.65 Q59.2 60.84 59.56 61.2 Q59.92 61.56 60.28 61.2 Q60.64 60.84 60.86 53.65 Q61.09 46.47 61.21 39.28 Q61.33 32.1 61.37 24.9 Q61.41 17.7 61.1 10.5 Q60.79 3.3 60.22 2.77 Q59.66 2.23 59.12 2.8 Z M61.77 59.39 Q61.22 58.85 54 58.83 Q46.78 58.81 39.57 58.72 Q32.35 58.64 25.12 58.58 Q17.89 58.52 10.66 58.78 Q3.43 59.04 3.04 59.44 Q2.65 59.84 3.04 60.23 Q3.44 60.62 10.66 60.77 Q17.88 60.91 25.1 61.04 Q32.32 61.17 39.55 61.29 Q46.78 61.41 54.01 61.21 Q61.24 61.02 61.78 60.47 Q62.31 59.92 61.77 59.39 Z M4.6 61.71 Q5.06 61.24 5.21 53.94 Q5.35 46.63 5.24 39.33 Q5.13 32.03 5.12 24.74 Q5.11 17.44 5.01 10.15 Q4.92 2.85 4.52 2.44 Q4.12 2.03 3.71 2.42 Q3.3 2.82 2.96 10.13 Q2.63 17.43 2.68 24.74 Q2.74 32.05 2.75 39.35 Q2.75 46.65 2.97 53.95 Q3.19 61.25 3.66 61.71 Q4.13 62.18 4.6 61.71 Z",
        "fill +3.6 M2.89 4.69 Q3.39 5.18 5.77 5.32 Q8.15 5.46 10.53 5.2 Q12.91 4.93 13.32 4.51 Q13.73 4.09 13.31 3.67 Q12.89 3.26 10.51 3.06 Q8.13 2.86 5.75 3.03 Q3.37 3.2 2.88 3.7 Q2.39 4.19 2.89 4.69 Z M18.76 4.53 Q19.28 5.04 21.46 5.17 Q23.64 5.3 25.81 5.08 Q27.99 4.86 28.44 4.4 Q28.89 3.94 28.43 3.5 Q27.97 3.05 25.79 2.88 Q23.62 2.7 21.44 2.84 Q19.27 2.99 18.76 3.5 Q18.24 4.02 18.76 4.53 Z M34.3 4.33 Q34.79 4.81 36.92 4.94 Q39.04 5.07 41.16 4.83 Q43.28 4.58 43.68 4.18 Q44.09 3.77 43.68 3.36 Q43.27 2.96 41.15 2.71 Q39.02 2.47 36.89 2.66 Q34.77 2.85 34.28 3.34 Q33.8 3.84 34.3 4.33 Z M51.21 4.4 Q51.72 4.93 53.89 5.09 Q56.06 5.25 58.23 5.05 Q60.39 4.86 60.84 4.42 Q61.28 3.99 60.84 3.55 Q60.41 3.1 58.25 2.88 Q56.08 2.65 53.92 2.75 Q51.76 2.85 51.23 3.36 Q50.7 3.87 51.21 4.4 Z M59.76 2.89 Q59.31 3.34 59.09 5.36 Q58.87 7.39 59.09 9.42 Q59.3 11.45 59.69 11.86 Q60.09 12.26 60.5 11.87 Q60.9 11.48 61.19 9.45 Q61.47 7.42 61.3 5.39 Q61.12 3.36 60.67 2.9 Q60.22 2.44 59.76 2.89 Z M59.5 19.69 Q59.04 20.15 58.85 22.11 Q58.66 24.06 58.9 26.02 Q59.14 27.98 59.54 28.38 Q59.95 28.78 60.35 28.38 Q60.75 27.98 60.98 26.02 Q61.21 24.07 61.04 22.11 Q60.88 20.16 60.42 19.7 Q59.96 19.24 59.5 19.69 Z M59.5 34.68 Q59.03 35.16 58.89 37.45 Q58.76 39.75 58.95 42.05 Q59.15 44.35 59.59 44.78 Q60.03 45.22 60.46 44.78 Q60.9 44.34 61.07 42.04 Q61.24 39.74 61.08 37.44 Q60.91 35.14 60.44 34.68 Q59.97 34.21 59.5 34.68 Z M60.89 43.24 Q60.41 42.79 58.43 42.66 Q56.45 42.53 54.49 42.85 Q52.52 43.17 52.13 43.6 Q51.73 44.04 52.16 44.44 Q52.6 44.83 54.57 44.98 Q56.54 45.13 58.5 44.9 Q60.46 44.67 60.92 44.19 Q61.38 43.7 60.89 43.24 Z M45.23 43.84 Q44.74 43.36 42.22 43.23 Q39.7 43.1 37.18 43.22 Q34.65 43.34 34.19 43.76 Q33.74 44.19 34.16 44.65 Q34.59 45.11 37.13 45.4 Q39.67 45.7 42.21 45.51 Q44.76 45.32 45.24 44.82 Q45.73 44.33 45.23 43.84 Z M29.28 43.48 Q28.85 43.01 26.75 42.73 Q24.64 42.45 22.53 42.67 Q20.41 42.88 19.98 43.32 Q19.55 43.75 19.98 44.18 Q20.41 44.61 22.5 44.83 Q24.59 45.05 26.69 44.93 Q28.78 44.81 29.25 44.38 Q29.72 43.95 29.28 43.48 Z M13.44 43.58 Q12.91 43.11 10.51 43.1 Q8.1 43.09 5.71 43.37 Q3.32 43.66 2.92 44.08 Q2.52 44.5 2.93 44.9 Q3.35 45.3 5.78 45.48 Q8.2 45.66 10.61 45.38 Q13.02 45.11 13.49 44.58 Q13.97 44.05 13.44 43.58 Z M4.33 45.13 Q4.8 44.69 5.05 42.64 Q5.31 40.59 5.19 38.52 Q5.07 36.46 4.64 35.99 Q4.22 35.53 3.75 35.96 Q3.29 36.38 3 38.44 Q2.71 40.49 2.85 42.57 Q2.98 44.64 3.42 45.1 Q3.86 45.57 4.33 45.13 Z M4.99 28.22 Q5.49 27.74 5.63 25.81 Q5.76 23.88 5.59 21.95 Q5.41 20.02 4.98 19.59 Q4.54 19.16 4.11 19.6 Q3.68 20.03 3.54 21.95 Q3.39 23.87 3.46 25.79 Q3.53 27.71 4.01 28.21 Q4.5 28.71 4.99 28.22 Z M4.81 12.75 Q5.29 12.24 5.37 10.08 Q5.46 7.91 5.22 5.76 Q4.97 3.61 4.52 3.17 Q4.06 2.73 3.62 3.19 Q3.18 3.64 3.02 5.81 Q2.86 7.98 3.09 10.14 Q3.32 12.3 3.83 12.78 Q4.34 13.26 4.81 12.75 Z",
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
    fn golden_cases() -> R {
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

    /// Writes each golden case at seeds 1 to 4, the seeds a theme's variants draw, as one SVG
    /// sheet to the file `SKETCH_PREVIEW` names, to look at:
    /// `SKETCH_PREVIEW=/tmp/sketches.svg cargo test -p flow-engine preview_sheet -- --ignored`.
    #[test]
    #[ignore = "writes a picture for a person to look at"]
    fn preview_sheet() -> R {
        let Ok(out) = std::env::var("SKETCH_PREVIEW") else {
            return Ok(());
        };
        let (mut svg, mut y, mut width) = (String::new(), 8.0, 0.0_f64);
        for ((name, kind, frame, input, grain, _), seed) in GOLDEN
            .iter()
            .flat_map(|c| (1..=4_u32).map(move |seed| (c, u64::from(seed))))
        {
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
            let x = 8.0 + (seed - 1) as f64 * (vw * 3.0 + 16.0);
            let _ = write!(
                svg,
                r#"<text x="{x}" y="{}" font-size="10">{name} {seed}</text><svg x="{x}" y="{}" width="{}" height="{}" viewBox="{vx} {vy} {vw} {vh}"><rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="silver" stroke-width="0.3"/><path d="{}" {paint}/></svg>"#,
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
            width = width.max(x + vw * 3.0 + 8.0);
            if seed == 4 {
                y += vh * 3.0 + 26.0;
            }
        }
        std::fs::write(
            out,
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{y}">{svg}</svg>"#
            ),
        )?;
        Ok(())
    }
}

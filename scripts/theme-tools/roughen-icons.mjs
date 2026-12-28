#!/usr/bin/env node
/**
 * roughen-icons: a seeded hand-drawn wobble for the path data of icons (EPC-025, KIT-05).
 *
 *   node scripts/theme-tools/roughen-icons.mjs <icons.json> [--onto drawn.json] [--seed text]
 *        [--context default|nav] [--wobble 0.45] [--step 1.47] [--out icons.json] [--contract file]
 *
 * Each subpath of a stroke set is redrawn the way ink's pen draws (theme-proposals/ink/assets/
 * icons.svg): sampled every `step` grid units, moved off the line by a slow seeded wave of about
 * `wobble` units (fewer waves on a short stroke), its ends running on or stopping a little short,
 * a closed shape overlapping its start, then written as quadratic curves through the samples with
 * one decimal. The defaults are ink's pen (INK_PEN); the same seed draws the same icons. With
 * --onto, only the names the drawn set lacks are roughened, and the output is the drawn set (its
 * grid and stroke width) with them added. The other contexts of --onto and of an existing --out
 * are kept. Plain Node, no dependency.
 */
import { checkPath, exitUsage, fmt, loadContract, packPaths, parseArgs, parsePath, readJson, reportIcons, runMain, subpaths, writeIconSet } from './icons-from-svg.mjs';

/**
 * Ink's pen, fitted on its 48 drawn contract icons against their Lucide originals: samples 1.47
 * units apart, points a mean 0.21 (p90 0.40) units off the clean line, one subpath per element,
 * and on straight runs about one crossing of the clean line per 10 units: a stroke under 8 units
 * long is one shallow bow, a longer one a slow wave.
 */
export const INK_PEN = { wobble: 0.45, step: 1.47 };

/** A seeded random source in [0, 1): FNV-1a of the text into mulberry32. */
export function rng(text) {
  let h = 2166136261;
  for (const ch of text) h = Math.imul(h ^ ch.codePointAt(0), 16777619);
  let a = h >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const dist = (a, b) => Math.hypot(b[0] - a[0], b[1] - a[1]);
const lerp = (a, b, t) => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
const polyLength = (pts) => pts.reduce((sum, q, i) => (i === 0 ? 0 : sum + dist(pts[i - 1], q)), 0);

function curvePoints(from, p) {
  const ctrl = [from];
  for (let k = 0; k < p.length; k += 2) ctrl.push([p[k], p[k + 1]]);
  const n = Math.max(4, Math.ceil(polyLength(ctrl) / 0.25));
  return Array.from({ length: n }, (_, i) => {
    let pts = ctrl;
    while (pts.length > 1) pts = pts.slice(1).map((q, k) => lerp(pts[k], q, (i + 1) / n));
    return pts[0];
  });
}

/** An SVG arc as points (the endpoint-to-centre conversion of SVG 1.1, appendix F.6.5). */
function arcPoints([x1, y1], [rx0, ry0, rotation, large, sweep, x2, y2]) {
  if (rx0 === 0 || ry0 === 0) return [[x2, y2]];
  const phi = (rotation * Math.PI) / 180;
  const [cos, sin] = [Math.cos(phi), Math.sin(phi)];
  const [dx, dy] = [(x1 - x2) / 2, (y1 - y2) / 2];
  const [xp, yp] = [cos * dx + sin * dy, -sin * dx + cos * dy];
  const grow = Math.sqrt(Math.max(1, (xp * xp) / (rx0 * rx0) + (yp * yp) / (ry0 * ry0)));
  const [rx, ry] = [Math.abs(rx0) * grow, Math.abs(ry0) * grow];
  const den = rx * rx * yp * yp + ry * ry * xp * xp;
  let k = den === 0 ? 0 : Math.sqrt(Math.max(0, (rx * rx * ry * ry - den) / den));
  if (large === sweep) k = -k;
  const [cxp, cyp] = [(k * rx * yp) / ry, (-k * ry * xp) / rx];
  const [cx, cy] = [cos * cxp - sin * cyp + (x1 + x2) / 2, sin * cxp + cos * cyp + (y1 + y2) / 2];
  const angle = (ux, uy, vx, vy) => Math.atan2(ux * vy - uy * vx, ux * vx + uy * vy);
  const t1 = angle(1, 0, (xp - cxp) / rx, (yp - cyp) / ry);
  let dt = angle((xp - cxp) / rx, (yp - cyp) / ry, (-xp - cxp) / rx, (-yp - cyp) / ry);
  if (!sweep && dt > 0) dt -= 2 * Math.PI;
  else if (sweep && dt < 0) dt += 2 * Math.PI;
  const n = Math.max(2, Math.ceil((Math.abs(dt) * Math.max(rx, ry)) / 0.25));
  return Array.from({ length: n }, (_, i) => {
    const t = t1 + (dt * (i + 1)) / n;
    const [ex, ey] = [rx * Math.cos(t), ry * Math.sin(t)];
    return [cos * ex - sin * ey + cx, sin * ex + cos * ey + cy];
  });
}

/** One subpath as a dense polyline: { points, closed }. */
export function flatten(sub) {
  const points = [];
  let closed = false;
  for (const { c, p } of sub) {
    const from = points[points.length - 1];
    if (c === 'M' || c === 'L') points.push([p[0], p[1]]);
    else if (c === 'C' || c === 'Q') points.push(...curvePoints(from, p));
    else if (c === 'A') points.push(...arcPoints(from, p));
    else if (points.length > 0) {
      closed = true;
      points.push([...points[0]]);
    }
  }
  return { points: points.filter((q, i) => i === 0 || dist(q, points[i - 1]) > 1e-9), closed };
}

/** The point at arc length s, run on past either end along the end's direction (or around a loop). */
function pointAt(pts, cum, s, closed) {
  const total = cum[cum.length - 1];
  const along = (a, b, d) => lerp(a, b, d / (dist(a, b) || 1));
  if (closed && s > total) return pointAt(pts, cum, s - total, closed);
  if (s <= 0) return along(pts[0], pts[1], s);
  if (s >= total) return along(pts[pts.length - 1], pts[pts.length - 2], total - s);
  let j = 1;
  while (j < cum.length - 1 && cum[j] < s) j += 1;
  return lerp(pts[j - 1], pts[j], (s - cum[j - 1]) / (cum[j] - cum[j - 1]));
}

/** One stroke redrawn by the pen, as path data. */
export function drawStroke({ points, closed }, rand, { wobble, step, grid }) {
  const out = (q, d) => `${fmt(Math.min(grid, Math.max(0, q[0])), d)} ${fmt(Math.min(grid, Math.max(0, q[1])), d)}`;
  const total = polyLength(points);
  if (points.length < 2 || total < step) return `M${out(points[0], 2)} L${out(points[points.length - 1], 2)}`;
  const cum = [0];
  for (let i = 1; i < points.length; i += 1) cum.push(cum[i - 1] + dist(points[i - 1], points[i]));
  const short = Math.min(1, total / (4 * step));
  const [a, b] = closed
    ? [0, total + (0.25 + 0.35 * rand()) * step]
    : [-(rand() * 0.5 - 0.15) * step * short, total + (rand() * 0.5 - 0.15) * step * short];
  const n = Math.max(2, Math.round((b - a) / step));
  const amp = wobble * Math.min(1, Math.sqrt((b - a) / (6 * step)));
  const waves = Math.min(1, (b - a) / 8);
  const [f1, f2, p1, p2] = [(0.5 + 0.7 * rand()) * waves, (1.4 + 1.4 * rand()) * waves, 2 * Math.PI * rand(), 2 * Math.PI * rand()];
  const q = Array.from({ length: n + 1 }, (_, i) => {
    const [s, t] = [a + ((b - a) * i) / n, i / n];
    const [before, after] = [pointAt(points, cum, s - 0.5, closed), pointAt(points, cum, s + 0.5, closed)];
    const len = dist(before, after) || 1;
    const shift = amp * (0.7 * Math.sin(2 * Math.PI * f1 * t + p1) + 0.3 * Math.sin(2 * Math.PI * f2 * t + p2)) + (rand() - 0.5) * 0.15 * wobble;
    const here = pointAt(points, cum, s, closed);
    return [here[0] - ((after[1] - before[1]) / len) * shift, here[1] + ((after[0] - before[0]) / len) * shift];
  });
  const curves = q.slice(1, -1).map((c, i) => `Q${out(c, 1)} ${out(lerp(c, q[i + 2], 0.5), 1)}`);
  return [`M${out(q[0], 1)}`, ...curves, `L${out(q[n], 1)}`].join(' ');
}

/** The named icons of a stroke set, redrawn; an icon that breaks the contract's bounds is refused. */
export function roughenIcons(icons, names, { grid, seed, wobble, step, maxBytes, maxPaths }) {
  const [drawn, refused] = [{}, {}];
  for (const name of names) {
    try {
      const strokes = icons[name].flatMap((d) => subpaths(parsePath(d)));
      const parts = strokes.map((sub, i) => drawStroke(flatten(sub), rng(`${seed}:${name}:${i}`), { wobble, step, grid }));
      const paths = packPaths(parts, maxBytes);
      const problems = paths.flatMap((d) => checkPath(d, [0, 0, grid, grid], maxBytes));
      if (paths.length > maxPaths) problems.push(`${paths.length} paths, allowed ${maxPaths}`);
      if (problems.length > 0) refused[name] = problems;
      else drawn[name] = paths;
    } catch (error) {
      refused[name] = [error.message];
    }
  }
  return { icons: drawn, refused };
}

function main() {
  const usage = 'roughen-icons.mjs <icons.json> [--onto drawn.json] [--seed text] [--context default|nav] [--wobble N] [--step N] [--out icons.json] [--contract file]';
  const { opts, rest } = parseArgs(process.argv.slice(2), ['onto', 'seed', 'context', 'wobble', 'step', 'out', 'contract'], usage, 1);
  const contract = loadContract(opts.contract);
  const context = opts.context ?? 'default';
  const source = readJson(rest[0]).sets?.[context];
  if (source?.style !== 'stroke') exitUsage(`${rest[0]} has no stroke set "${context}"`, usage);
  const ontoSets = opts.onto ? (readJson(opts.onto).sets ?? {}) : {};
  const onto = opts.onto ? ontoSets[context] : null;
  if (opts.onto && (onto?.grid !== source.grid || onto.style !== 'stroke')) exitUsage(`${opts.onto} has no stroke set "${context}" on the grid ${source.grid}`, usage);
  const [wobble, step] = [Number(opts.wobble ?? INK_PEN.wobble), Number(opts.step ?? INK_PEN.step)];
  if (!(wobble >= 0 && wobble <= 3 && step >= 0.25 && step <= 8)) exitUsage('--wobble takes 0 to 3, --step 0.25 to 8', usage);
  const base = onto ?? { ...source, icons: {} };
  const names = Object.keys(source.icons).filter((name) => !base.icons[name]);
  const { icons, refused } = roughenIcons(source.icons, names, {
    grid: source.grid,
    seed: opts.seed ?? 'prometheon',
    wobble,
    step,
    maxBytes: contract.value_types.path.max_bytes,
    maxPaths: contract.icons.format.max_paths,
  });
  const merged = { ...base.icons, ...icons };
  const set = { ...base, icons: Object.fromEntries(Object.keys(merged).sort().map((name) => [name, merged[name]])) };
  const unfilled = contract.icons.names.filter((name) => !set.icons[name]);
  const warnings = [`${Object.keys(icons).length} roughened, ${Object.keys(base.icons).length} kept as drawn`];
  const written = writeIconSet(opts.out, context, set, ontoSets);
  process.exitCode = reportIcons({ set, unfilled, refused, warnings }, written, contract.assets.limits.icons_bytes);
}

runMain(import.meta.url, main);

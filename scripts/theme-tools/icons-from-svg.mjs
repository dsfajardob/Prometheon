#!/usr/bin/env node
/**
 * icons-from-svg: icon drawings to the icons.json of a theme pack (EPC-025, KIT-05).
 *
 *   node scripts/theme-tools/icons-from-svg.mjs <source>... [--map map.json] [--context default|nav]
 *        [--grid 24] [--style stroke|fill] [--stroke-width 2] [--out icons.json] [--contract file]
 *
 * A source is a folder of .svg files (one icon each, named by its file), one .svg file (a sprite of
 * <symbol id> elements, or one icon named by its file), or a lucide-react package folder (the icon
 * data of dist/esm/icons, read as text). Paths, lines, circles, ellipses, rects, polylines and
 * polygons, with their transforms and the elements a <use> repeats, are scaled into the box 0 0
 * grid grid and written as absolute path data in the form the app writes back. An icon takes the contract name the map file gives it
 * ({ "source name": "contract name" }), else its own name, else the contract alias of its name.
 *
 * An icon is refused, and keeps the built-in icon, when part of it would be lost: text, an image,
 * a <use> of a symbol, a nested <svg>, an unknown transform, an even-odd fill, a translucent shape,
 * or path data the engine's rule refuses. A clip-path, mask or filter is noted, not applied. Other
 * contexts already in --out are kept. stderr lists the contract names left unfilled, the source
 * names the contract lacks and every refused icon (exit 1).
 *
 * Plain Node, no dependency. The SVG and path helpers here are shared by the other theme tools.
 */
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { basename, extname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const DEFAULT_CONTRACT = fileURLToPath(new URL('../../definitions/theme-contract.json', import.meta.url));
export const loadContract = (file = DEFAULT_CONTRACT) => JSON.parse(readFileSync(file, 'utf8'));
export const readJson = (file) => JSON.parse(readFileSync(file, 'utf8'));

/** `--name value` options and `count` positional arguments (any number when count is 0). Exits 2 otherwise. */
export function parseArgs(argv, names, usage, count = 0) {
  const opts = {};
  const rest = [];
  for (let i = 0; i < argv.length; i += 1) {
    if (!argv[i].startsWith('--')) rest.push(argv[i]);
    else if (names.includes(argv[i].slice(2)) && i + 1 < argv.length) opts[argv[i].slice(2)] = argv[(i += 1)];
    else exitUsage(`unknown or incomplete option ${argv[i]}`, usage);
  }
  if (rest.length === 0 || (count > 0 && rest.length !== count)) exitUsage(rest.length === 0 ? 'no input given' : `takes ${count} input`, usage);
  return { opts, rest };
}

export function exitUsage(message, usage) {
  process.stderr.write(`${message}\nusage: ${usage}\n`);
  process.exit(2);
}

/** Writes JSON to the file, or to stdout without one. Returns its size in bytes. */
export function writeJson(value, out) {
  const text = `${JSON.stringify(value, null, 2)}\n`;
  if (out) writeFileSync(out, text);
  else process.stdout.write(text);
  return Buffer.byteLength(text);
}

/** Runs a tool's main when the file is the command, turning a thrown error into one line and exit 2. */
export function runMain(url, run) {
  if (process.argv[1] === undefined || url !== pathToFileURL(process.argv[1]).href) return;
  try {
    run();
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exit(2);
  }
}

/** A number with at most `decimals` decimals, never an exponent or -0. */
export function fmt(value, decimals = 2) {
  const rounded = Number(value.toFixed(decimals));
  return Object.is(rounded, -0) ? '0' : String(rounded);
}

// Path data: absolute segments { c: M|L|C|Q|A|Z, p: numbers }, H V S T resolved.

const ARITY = { M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, A: 7, Z: 0 };
const NUMBER = /[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/y;

export function parsePath(d) {
  const segs = [];
  let i = 0;
  let cmd = '';
  let [x, y, sx, sy, cx, cy, last] = [0, 0, 0, 0, 0, 0, ''];
  const skip = () => {
    while (i < d.length && /[\s,]/.test(d[i])) i += 1;
  };
  const read = (flag) => {
    skip();
    if (flag && (d[i] === '0' || d[i] === '1')) return Number(d[(i += 1) - 1]);
    NUMBER.lastIndex = i;
    const m = flag ? null : NUMBER.exec(d);
    if (!m) throw new Error(`bad path data at character ${i}`);
    i = NUMBER.lastIndex;
    return Number(m[0]);
  };
  for (skip(); i < d.length; skip()) {
    if (/[A-Za-z]/.test(d[i])) {
      cmd = d[i];
      i += 1;
      if (!(cmd.toUpperCase() in ARITY)) throw new Error(`path command ${cmd} is not allowed`);
    } else if (cmd === '' || cmd.toUpperCase() === 'Z') throw new Error(`a number without a command at ${i}`);
    const up = cmd.toUpperCase();
    if (segs.length === 0 && up !== 'M') throw new Error('path data must start with M');
    const a = Array.from({ length: ARITY[up] }, (_, k) => read(up === 'A' && (k === 3 || k === 4)));
    const [ox, oy] = cmd === up ? [0, 0] : [x, y];
    let seg;
    if (up === 'Z') [seg, x, y] = [{ c: 'Z', p: [] }, sx, sy];
    else if (up === 'M') {
      [x, y] = [a[0] + ox, a[1] + oy];
      [sx, sy, seg, cmd] = [x, y, { c: 'M', p: [x, y] }, cmd === up ? 'L' : 'l'];
    } else if (up === 'L' || up === 'H' || up === 'V') {
      if (up !== 'V') x = a[0] + ox;
      if (up !== 'H') y = a[up === 'V' ? 0 : 1] + oy;
      seg = { c: 'L', p: [x, y] };
    } else if (up === 'A') seg = { c: 'A', p: [...a.slice(0, 5), a[5] + ox, a[6] + oy] };
    else {
      const kind = up === 'C' || up === 'S' ? 'C' : 'Q';
      const given = a.map((v, k) => v + (k % 2 === 0 ? ox : oy));
      const reflected = last === kind ? [2 * x - cx, 2 * y - cy] : [x, y];
      seg = { c: kind, p: up === 'S' || up === 'T' ? [...reflected, ...given] : given };
      [cx, cy] = seg.p.slice(-4, -2);
    }
    if (seg.c !== 'Z' && seg.c !== 'M') [x, y] = seg.p.slice(-2);
    last = seg.c === 'C' || seg.c === 'Q' ? seg.c : '';
    segs.push(seg);
  }
  return segs;
}

/** Segments as text, one space before each command: the form the app writes back, so its length is the one checked. */
export const formatPath = (segs, decimals = 2) =>
  segs.map((s) => s.c + s.p.map((v, k) => (s.c === 'A' && (k === 3 || k === 4) ? String(v) : fmt(v, decimals))).join(' ')).join(' ');

const IDENTITY = [1, 0, 0, 1, 0, 0];
const multiply = (m, n) => [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5]];

/** An SVG transform list as a matrix [a b c d e f], or null when it is not one. */
export function parseTransform(text) {
  let m = IDENTITY;
  const rest = text.replace(/(matrix|translate|scale|rotate|skewX|skewY)\s*\(([^)]*)\)/g, (_, name, args) => {
    const v = args.trim().split(/[\s,]+/).filter(Boolean).map(Number);
    const [cos, sin, tan] = [Math.cos((v[0] * Math.PI) / 180), Math.sin((v[0] * Math.PI) / 180), Math.tan((v[0] * Math.PI) / 180)];
    const turn = (cx = 0, cy = 0) => multiply(multiply([1, 0, 0, 1, cx, cy], [cos, sin, -sin, cos, 0, 0]), [1, 0, 0, 1, -cx, -cy]);
    const step = { matrix: v.length === 6 ? v : [NaN], translate: [1, 0, 0, 1, v[0], v[1] ?? 0], scale: [v[0], 0, 0, v[1] ?? v[0], 0, 0], rotate: turn(v[1], v[2]), skewX: [1, 0, tan, 1, 0, 0], skewY: [1, tan, 0, 1, 0, 0] }[name];
    m = multiply(m, step.length === 6 ? step : [NaN, 0, 0, 0, 0, 0]);
    return ' ';
  });
  return rest.replace(/[\s,]/g, '') === '' && m.every(Number.isFinite) ? m : null;
}

/** Segments under an affine matrix; an arc's ellipse is carried through it (2x2 SVD), its sweep flipped by a mirror. */
export function applyMatrix(segs, [a, b, c, d, e, f]) {
  const pt = (x, y) => [a * x + c * y + e, b * x + d * y + f];
  return segs.map(({ c: cmd, p }) => {
    if (cmd !== 'A') return { c: cmd, p: p.flatMap((_, k) => (k % 2 ? [] : pt(p[k], p[k + 1]))) };
    const [rx, ry, rotation, large, sweep, x, y] = p;
    const [ct, st] = [Math.cos((rotation * Math.PI) / 180), Math.sin((rotation * Math.PI) / 180)];
    const [m00, m10, m01, m11] = [(a * ct + c * st) * rx, (b * ct + d * st) * rx, (c * ct - a * st) * ry, (d * ct - b * st) * ry];
    const [E, F, G, H] = [(m00 + m11) / 2, (m00 - m11) / 2, (m10 + m01) / 2, (m10 - m01) / 2];
    const [Q, R] = [Math.hypot(E, H), Math.hypot(F, G)];
    const turn = (((Math.atan2(H, E) + Math.atan2(G, F)) / 2) * 180) / Math.PI;
    const end = pt(x, y);
    if (Q + R === 0 || Math.abs(Q - R) < 1e-12) return { c: 'L', p: end };
    return { c: 'A', p: [Q + R, Math.abs(Q - R), R < 1e-9 || Math.abs(turn) < 1e-9 ? 0 : turn, large, a * d - b * c < 0 ? 1 - sweep : sweep, ...end] };
  });
}

/** One list of segments per subpath, each starting with M. */
export function subpaths(segs) {
  const out = [];
  for (const seg of segs) {
    if (seg.c === 'M' || out.length === 0) out.push([]);
    out[out.length - 1].push(seg);
  }
  return out;
}

/** Joins subpath strings greedily into as few path strings as fit in maxBytes each (as written back, with a space between). */
export function packPaths(parts, maxBytes) {
  const out = [];
  for (const part of parts) {
    if (out.length > 0 && out[out.length - 1].length + 1 + part.length <= maxBytes) out[out.length - 1] += ` ${part}`;
    else out.push(part);
  }
  return out;
}

// The engine's rule for path data, ported from crates/flow-engine/src/theme_values.rs (PathData::parse
// and arc_inside): numbers in ten-thousandths, no exponent, every end, control and mirrored control
// point inside the box, arc radii and rotation bounded, arc extremes inside, and the size as read
// and as the app writes it back.

const TICKS = 10_000;
const ticksOf = (v) => Math.sign(v) * Math.round(Math.abs(v) * TICKS);
const decimalText = (t) => `${t < 0 ? '-' : ''}${Math.floor(Math.abs(t) / TICKS)}${Math.abs(t) % TICKS ? `.${String(Math.abs(t) % TICKS).padStart(4, '0').replace(/0+$/, '')}` : ''}`;
const turnOf = (v) => ((v % (2 * Math.PI)) + 2 * Math.PI) % (2 * Math.PI);

function arcInside(box, from, to, [rx0, ry0, rotation, large, sweep]) {
  const [x1, y1, x2, y2] = [...from, ...to].map((t) => t / TICKS);
  let [rx, ry] = [rx0 / TICKS, ry0 / TICKS];
  if (rx === 0 || ry === 0 || (from[0] === to[0] && from[1] === to[1])) return;
  const [sin, cos] = [Math.sin((rotation / TICKS) * (Math.PI / 180)), Math.cos((rotation / TICKS) * (Math.PI / 180))];
  const [dx, dy] = [(x1 - x2) / 2, (y1 - y2) / 2];
  const [px, py] = [cos * dx + sin * dy, cos * dy - sin * dx];
  const stretch = (px * px) / (rx * rx) + (py * py) / (ry * ry);
  if (stretch > 1) [rx, ry] = [rx * Math.sqrt(stretch), ry * Math.sqrt(stretch)];
  const [rx2, ry2] = [rx * rx, ry * ry];
  let root = Math.sqrt(Math.max(0, (rx2 * ry2 - rx2 * py * py - ry2 * px * px) / (rx2 * py * py + ry2 * px * px)));
  if ((large === 0) === (sweep === 0)) root = -root;
  const [qx, qy] = [(root * rx * py) / ry, (-root * ry * px) / rx];
  const [cx, cy] = [cos * qx - sin * qy + (x1 + x2) / 2, sin * qx + cos * qy + (y1 + y2) / 2];
  const start = Math.atan2((py - qy) / ry, (px - qx) / rx);
  let delta = turnOf(Math.atan2((-py - qy) / ry, (-px - qx) / rx) - start);
  if (sweep === 0 && delta > 0) delta -= 2 * Math.PI;
  const [tx, ty] = [Math.atan2(-ry * sin, rx * cos), Math.atan2(ry * cos, rx * sin)];
  const [lo, hi] = [box.slice(0, 2).map((t) => t / TICKS), [box[0] + box[2], box[1] + box[3]].map((t) => t / TICKS)];
  for (const t of [tx, tx + Math.PI, ty, ty + Math.PI]) {
    if ((delta >= 0 ? turnOf(t - start) : turnOf(start - t)) > Math.abs(delta)) continue;
    const point = [cx + rx * cos * Math.cos(t) - ry * sin * Math.sin(t), cy + rx * sin * Math.cos(t) + ry * cos * Math.sin(t)];
    if (point.some((v, axis) => v < lo[axis] - 0.001 || v > hi[axis] + 0.001)) throw new Error(`arc extreme ${fmt(point[0], 3)},${fmt(point[1], 3)} lies outside the view box`);
  }
}

function enginePath(text, viewBox, maxBytes) {
  if (Buffer.byteLength(text) > maxBytes) throw new Error(`path data of ${Buffer.byteLength(text)} bytes, over ${maxBytes}`);
  if (/[^\x20-\x7e\t\n\r]|[\\;@"'`!<>{}(]|\/\*/.test(text)) throw new Error('path data holds a character the app refuses');
  const box = viewBox.map(ticksOf);
  let i = 0;
  const digit = () => /[0-9]/.test(text[i] ?? '');
  const skip = () => {
    while (i < text.length && ' \t\n\r,'.includes(text[i])) i += 1;
  };
  const number = () => {
    skip();
    const sign = text[i] === '-' ? -1 : 1;
    if (text[i] === '-' || text[i] === '+') i += 1;
    let [whole, frac, places, any] = [0, 0, 0, false];
    for (; digit(); i += 1, any = true) if ((whole = whole * 10 + Number(text[i])) > 1_000_000) throw new Error('a number over 1000000 in path data');
    if (text[i] === '.') for (i += 1; digit(); i += 1, any = true) if (places < 5) [frac, places] = [frac * 10 + Number(text[i]), places + 1];
    if (!any) throw new Error(`bad path data at character ${i}`);
    if (/[eE]/.test(text[i] ?? '') && /[0-9+-]/.test(text[i + 1] ?? '')) throw new Error('an exponent in path data');
    return sign * (whole * TICKS + Math.floor((frac * 10 ** (5 - places) + 5) / 10));
  };
  const flag = () => {
    skip();
    if (text[i] === '0' || text[i] === '1') return Number(text[(i += 1) - 1]) * TICKS;
    throw new Error(`bad arc flag at character ${i}`);
  };
  const holds = ([x, y]) => {
    if (x < box[0] || x > box[0] + box[2] || y < box[1] || y > box[1] + box[3]) throw new Error(`point ${decimalText(x)},${decimalText(y)} lies outside the view box`);
    return [x, y];
  };
  const written = [];
  let [pen, start, last, cubic, quad] = [[0, 0], [0, 0], null, null, null];
  for (skip(); i < text.length; skip()) {
    let letter = last?.toUpperCase() === 'M' ? (last === 'M' ? 'L' : 'l') : last;
    if (/[A-Za-z]/.test(text[i])) letter = text[(i += 1) - 1];
    else if (last === null || last.toUpperCase() === 'Z') throw new Error(`a number without a command at ${i}`);
    const up = letter.toUpperCase();
    const rel = letter !== up;
    if (!(up in ARITY)) throw new Error(`path command ${letter} is not allowed`);
    if (written.length === 0 && up !== 'M') throw new Error('path data must start with M');
    const a = Array.from({ length: ARITY[up] }, (_, k) => (up === 'A' && (k === 3 || k === 4) ? flag() : number()));
    const point = (x, y) => holds(rel ? [pen[0] + x, pen[1] + y] : [x, y]);
    const mirror = (c) => holds(c ? [2 * pen[0] - c[0], 2 * pen[1] - c[1]] : pen);
    let [next, control] = [start, null];
    if (up === 'H') next = [point(a[0], rel ? 0 : pen[1])[0], pen[1]];
    else if (up === 'V') next = [pen[0], point(rel ? 0 : pen[0], a[0])[1]];
    else if (up === 'M' || up === 'L') next = point(a[0], a[1]);
    else if (up === 'T') [control, next] = [mirror(quad), point(a[0], a[1])];
    else if (up === 'Q') [control, next] = [point(a[0], a[1]), point(a[2], a[3])];
    else if (up === 'S') [, control, next] = [mirror(cubic), point(a[0], a[1]), point(a[2], a[3])];
    else if (up === 'C') [, control, next] = [point(a[0], a[1]), point(a[2], a[3]), point(a[4], a[5])];
    else if (up === 'A') {
      const side = Math.max(box[2], box[3]);
      if (a[0] < 0 || a[0] > side || a[1] < 0 || a[1] > side) throw new Error('an arc radius over the larger side of the view box');
      if (Math.abs(a[2]) > 360 * TICKS) throw new Error('an arc rotation outside -360 to 360');
      next = point(a[5], a[6]);
      arcInside(box, pen, next, [a[0], a[1], a[2], a[3] / TICKS, a[4] / TICKS]);
    }
    cubic = up === 'C' || up === 'S' ? control : null;
    quad = up === 'Q' || up === 'T' ? control : null;
    pen = next;
    if (up === 'M') start = pen;
    written.push(letter + a.map(decimalText).join(' '));
    last = letter;
  }
  if (written.length === 0) throw new Error('empty path data');
  if (written.join(' ').length > maxBytes) throw new Error(`path data of ${written.join(' ').length} bytes as the app writes it back, over ${maxBytes}`);
}

/** The problems the app's path rule finds in path data over a view box: none, or the first, as it reports one. */
export function checkPath(d, viewBox, maxBytes) {
  try {
    enginePath(d, viewBox, maxBytes);
    return [];
  } catch (error) {
    return [error.message];
  }
}

// SVG documents: drawings of { id, viewBox, elements: [{ d, style }], problems }, presentation inherited.

const SHAPES = new Set(['path', 'line', 'polyline', 'polygon', 'circle', 'ellipse', 'rect']);
const CONTAINERS = new Set(['svg', 'g', 'symbol', 'a']);
const UNDRAWN = new Set(['defs', 'metadata', 'title', 'desc', 'style', 'clipPath', 'mask', 'pattern', 'linearGradient', 'radialGradient', 'filter', 'marker', 'script']);
const STYLE = ['fill', 'stroke', 'stroke-width', 'stroke-linecap', 'stroke-linejoin', 'stroke-dasharray', 'fill-opacity', 'stroke-opacity', 'fill-rule', 'display', 'visibility'];

function parseAttrs(raw) {
  const attrs = {};
  for (const m of raw.matchAll(/([\w:.-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)) attrs[m[1]] = m[2] ?? m[3];
  for (const decl of (attrs.style ?? '').split(';')) {
    const at = decl.indexOf(':');
    if (at > 0) attrs[decl.slice(0, at).trim()] = decl.slice(at + 1).trim();
  }
  return attrs;
}

function viewBoxOf(attrs) {
  const box = (attrs.viewBox ?? '').trim().split(/[\s,]+/).map(Number);
  if (box.length === 4 && box.every(Number.isFinite)) return box;
  const [w, h] = [Number.parseFloat(attrs.width), Number.parseFloat(attrs.height)];
  return w > 0 && h > 0 ? [0, 0, w, h] : null;
}

/** The path data of one shape element, or null when it draws nothing. */
export function shapePath(tag, a) {
  const n = (v) => (v === undefined ? 0 : Number.parseFloat(v));
  if (tag === 'path') return a.d?.trim() || null;
  if (tag === 'line') return `M${n(a.x1)} ${n(a.y1)}L${n(a.x2)} ${n(a.y2)}`;
  if (tag === 'polyline' || tag === 'polygon') {
    const v = (a.points ?? '').trim().split(/[\s,]+/).map(Number);
    if (v.length < 4) return null;
    const d = `M${v[0]} ${v[1]}${v.slice(2).map((c, k) => (k % 2 ? ` ${c}` : `L${c}`)).join('')}`;
    return tag === 'polygon' ? `${d}Z` : d;
  }
  if (tag === 'circle' || tag === 'ellipse') {
    const [cx, cy, rx, ry] = [n(a.cx), n(a.cy), n(a.rx ?? a.r), n(a.ry ?? a.r)];
    if (!(rx > 0 && ry > 0)) return null;
    return `M${cx + rx} ${cy}A${rx} ${ry} 0 0 1 ${cx - rx} ${cy}A${rx} ${ry} 0 0 1 ${cx + rx} ${cy}Z`;
  }
  const [x, y, w, h] = [n(a.x), n(a.y), n(a.width), n(a.height)];
  if (!(w > 0 && h > 0)) return null;
  const rx = Math.min(n(a.rx ?? a.ry), w / 2);
  const ry = Math.min(n(a.ry ?? a.rx), h / 2);
  if (!(rx > 0 && ry > 0)) return `M${x} ${y}H${x + w}V${y + h}H${x}Z`;
  const arc = (ex, ey) => `A${rx} ${ry} 0 0 1 ${ex} ${ey}`;
  return `M${x + rx} ${y}H${x + w - rx}${arc(x + w, y + ry)}V${y + h - ry}${arc(x + w - rx, y + h)}H${x + rx}${arc(x, y + h - ry)}V${y + ry}${arc(x + rx, y)}Z`;
}

/**
 * Each <symbol id> of the document as a drawing, or else the document itself, named `name`. Shapes
 * under transforms, and the elements a <use> repeats, are carried into the drawing's own
 * coordinates; what cannot be carried (text, an image, a <use> of a symbol, an unknown transform,
 * a stroke under an uneven scale) becomes a problem of its drawing, never a silent loss.
 */
export function parseSvg(text, name) {
  const body = text.replace(/<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<!\[CDATA\[[\s\S]*?\]\]>|<!DOCTYPE[^>]*>/g, '');
  const tags = [...body.matchAll(/<(\/?)([A-Za-z][\w:.-]*)([^>]*?)(\/?)>/g)].map((m) => ({ closing: m[1] === '/', tag: m[2], attrs: parseAttrs(m[3]), selfClosing: m[4] === '/' }));
  const [ends, byId, open] = [[], new Map(), []];
  tags.forEach((t, i) => {
    if (t.closing) ends[open.pop() ?? i] = i;
    else if (t.selfClosing) ends[i] = i;
    else open.push(i);
    if (!t.closing && t.attrs.id) byId.set(t.attrs.id, i);
  });
  for (const i of open) ends[i] = tags.length - 1;
  const [symbols, warnings] = [[], []];
  let doc = null;
  const walk = (from, to, top, depth) => {
    const stack = [top];
    for (let i = from; i <= to; i += 1) {
      const { closing, tag, attrs, selfClosing } = tags[i];
      if (closing) {
        stack.pop();
        continue;
      }
      const parent = stack[stack.length - 1];
      const style = { ...parent?.style };
      for (const key of STYLE) if (attrs[key] !== undefined) style[key] = attrs[key];
      if (attrs.opacity !== undefined) style.opacity = String(Number(parent?.style.opacity ?? 1) * Number(attrs.opacity));
      const hidden = (parent?.hidden && tag !== 'symbol') || UNDRAWN.has(tag) || tag.includes(':') || (tag === 'symbol' && depth > 0);
      let drawing = parent?.drawing ?? null;
      if (!hidden && tag === 'svg' && doc === null) doc = drawing = { id: name, viewBox: viewBoxOf(attrs), elements: [], problems: [] };
      else if (!hidden && tag === 'symbol' && depth === 0) symbols.push((drawing = { id: attrs.id ?? '', viewBox: viewBoxOf(attrs), elements: [], problems: [] }));
      const own = attrs.transform === undefined ? IDENTITY : parseTransform(attrs.transform);
      const matrix = own && multiply(tag === 'symbol' ? IDENTITY : (parent?.matrix ?? IDENTITY), own);
      const lose = (what) => (drawing ? drawing.problems : warnings).push(`${what} would be lost`);
      const effects = ['clip-path', 'mask', 'filter'].filter((k) => attrs[k] && attrs[k] !== 'none');
      if (!hidden && effects.length > 0) warnings.push(`${drawing?.id ?? name}: the ${effects.join(' and ')} of a <${tag}> is not applied`);
      if (hidden) {
        // Not drawn on its own: definitions, metadata, clip paths.
      } else if (!matrix) lose(`<${tag}> with the transform "${attrs.transform}"`);
      else if (tag === 'svg' && parent) lose('a nested <svg>');
      else if (tag === 'use') {
        const ref = byId.get((attrs.href ?? attrs['xlink:href'] ?? '').replace(/^#/, ''));
        const [x, y] = [Number.parseFloat(attrs.x ?? '0'), Number.parseFloat(attrs.y ?? '0')];
        if (ref === undefined || ['symbol', 'svg'].includes(tags[ref].tag) || depth >= 8 || !Number.isFinite(x + y)) lose(`<use href="${attrs.href ?? attrs['xlink:href'] ?? ''}">`);
        else walk(ref, ends[ref], { style, drawing, hidden: false, matrix: multiply(matrix, [1, 0, 0, 1, x, y]) }, depth + 1);
      } else if (SHAPES.has(tag) && drawing) {
        const d = shapePath(tag, attrs);
        try {
          const segs = parsePath(d ?? 'M0 0');
          const plain = matrix.every((v, k) => v === IDENTITY[k]);
          const even = Math.abs(matrix[0] ** 2 + matrix[1] ** 2 - matrix[2] ** 2 - matrix[3] ** 2) < 1e-9 && Math.abs(matrix[0] * matrix[2] + matrix[1] * matrix[3]) < 1e-9;
          if (!even && paintOf(style).stroke) drawing.problems.push(`a stroke on a <${tag}> under an uneven scale or skew would be lost`);
          if (!plain) style['stroke-width'] = String(Number.parseFloat(style['stroke-width'] ?? '1') * Math.sqrt(Math.abs(matrix[0] * matrix[3] - matrix[1] * matrix[2])));
          if (d) drawing.elements.push({ d: plain ? d : formatPath(applyMatrix(segs, matrix), 4), style });
        } catch (error) {
          drawing.problems.push(`<${tag}>: ${error.message}`);
        }
      } else if (!CONTAINERS.has(tag)) lose(`<${tag}>`);
      if (!selfClosing) stack.push({ style, drawing, hidden, matrix });
    }
  };
  walk(0, tags.length - 1, undefined, 0);
  if (symbols.length > 0 && doc && doc.elements.length + doc.problems.length > 0) warnings.push(`${name}: ${doc.elements.length} shapes outside any <symbol> left out`);
  return { drawings: symbols.length > 0 ? symbols : doc ? [doc] : [], warnings, sprite: symbols.length > 0 };
}

/** Whether a shape paints, and how: { fill, stroke } as booleans. A stroke width that is not a number still strokes. */
export function paintOf(style) {
  if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity ?? 1) === 0) return { fill: false, stroke: false };
  return {
    fill: (style.fill ?? 'black') !== 'none',
    stroke: (style.stroke ?? 'none') !== 'none' && Number.parseFloat(style['stroke-width'] ?? '1') !== 0,
  };
}

/** What a shape's paint would lose in a pack: the problems shared by icons and drawings. */
export function paintProblems(style, paint) {
  const problems = [];
  if (paint.fill && style['fill-rule'] === 'evenodd') problems.push('an even-odd fill (the app fills nonzero; redraw its holes against the outline)');
  if (paint.stroke && !Number.isFinite(Number.parseFloat(style['stroke-width'] ?? '1'))) problems.push(`stroke width "${style['stroke-width']}" is not a number`);
  return problems;
}

// Icons

const LUCIDE_STYLE = { fill: 'none', stroke: 'currentColor', 'stroke-width': '2', 'stroke-linecap': 'round', 'stroke-linejoin': 'round' };

/** The contract's icons as drawn by a lucide-react package (its data files, read as text). */
function readLucide(dir, contract) {
  const drawings = [];
  for (const name of contract.icons.names) {
    let file = join(dir, 'dist', 'esm', 'icons', `${name}.mjs`);
    let text = existsSync(file) ? readFileSync(file, 'utf8') : '';
    for (let hop = 0, m; hop < 4 && (m = /export \{ default \} from '\.\/([\w-]+\.mjs)'/.exec(text)); hop += 1) {
      file = join(dir, 'dist', 'esm', 'icons', m[1]);
      text = readFileSync(file, 'utf8');
    }
    const [elements, problems] = [[], []];
    for (const [, tag, raw] of text.matchAll(/\[\s*"(\w+)",\s*\{([^}]*)\}\s*\]/g)) {
      const attrs = Object.fromEntries([...raw.matchAll(/([\w-]+):\s*"([^"]*)"/g)].map((m) => [m[1], m[2]]));
      const d = SHAPES.has(tag) ? shapePath(tag, attrs) : null;
      const style = { ...LUCIDE_STYLE, ...Object.fromEntries(STYLE.filter((k) => attrs[k] !== undefined).map((k) => [k, attrs[k]])) };
      if (d) elements.push({ d, style });
      else problems.push(`<${tag}> would be lost`);
    }
    if (elements.length > 0) drawings.push({ id: name, viewBox: [0, 0, 24, 24], elements, problems });
  }
  return { drawings, warnings: [] };
}

export function readIconSource(source, contract) {
  if (statSync(source).isDirectory()) {
    if (existsSync(join(source, 'dist', 'esm', 'icons'))) return readLucide(source, contract);
    const files = readdirSync(source).filter((f) => extname(f) === '.svg').sort();
    const parsed = files.map((f) => parseSvg(readFileSync(join(source, f), 'utf8'), basename(f, '.svg')));
    return { drawings: parsed.flatMap((p) => p.drawings), warnings: parsed.flatMap((p) => p.warnings) };
  }
  return parseSvg(readFileSync(source, 'utf8'), basename(source, '.svg'));
}

/** One icon set of icons.json from drawings, with what it could not fill. */
export function buildIconSet(drawings, contract, options = {}) {
  const format = contract.icons.format;
  const names = new Set(contract.icons.names);
  const maxBytes = contract.value_types.path.max_bytes;
  const map = options.map ?? {};
  const grid = options.grid || format.set.grid.default;
  const chosen = new Map();
  const notInContract = [];
  for (const drawing of drawings) {
    const target = map[drawing.id] ?? (names.has(drawing.id) ? drawing.id : contract.aliases.icons[drawing.id]);
    if (!names.has(target)) notInContract.push(drawing.id);
    const rank = map[drawing.id] ? 0 : drawing.id === target ? 1 : 2;
    if (names.has(target) && (chosen.get(target)?.rank ?? 3) > rank) chosen.set(target, { drawing, rank });
  }
  const boxOf = (drawing) => drawing.viewBox ?? [0, 0, grid, grid];
  const scale = (drawing) => grid / Math.max(boxOf(drawing)[2], boxOf(drawing)[3]);
  const tally = { fill: 0, stroke: 0, widths: new Map() };
  for (const { drawing } of chosen.values()) {
    for (const { style } of drawing.elements) {
      const paint = paintOf(style);
      tally.fill += paint.fill && !paint.stroke ? 1 : 0;
      tally.stroke += paint.stroke ? 1 : 0;
      const width = paint.stroke ? Number.parseFloat(style['stroke-width'] ?? '1') * scale(drawing) : NaN;
      if (Number.isFinite(width)) tally.widths.set(fmt(width, 2), (tally.widths.get(fmt(width, 2)) ?? 0) + 1);
    }
  }
  const style = options.style || (tally.stroke >= tally.fill ? 'stroke' : 'fill');
  const common = [...tally.widths].sort((a, b) => b[1] - a[1])[0]?.[0];
  const width = Number(options.strokeWidth || common || format.set.stroke_width.default);
  const [icons, refused, warnings] = [{}, {}, []];
  for (const [name, { drawing }] of [...chosen].sort(([a], [b]) => a.localeCompare(b))) {
    const [vx, vy, vw, vh] = boxOf(drawing);
    const s = scale(drawing);
    const problems = [...drawing.problems];
    const parts = [];
    for (const element of drawing.elements) {
      const paint = paintOf(element.style);
      if (!paint.fill && !paint.stroke) continue;
      if (style === 'stroke' ? paint.fill : paint.stroke) warnings.push(`${name}: a ${style === 'stroke' ? 'filled shape in a stroke set draws as its outline' : 'stroked shape in a fill set draws filled'}`);
      problems.push(...paintProblems(element.style, paint));
      if (['opacity', 'fill-opacity', 'stroke-opacity'].some((k) => Number(element.style[k] ?? 1) < 1)) problems.push('a translucent shape (icons are drawn opaque)');
      try {
        const segs = applyMatrix(parsePath(element.d), [s, 0, 0, s, (grid - vw * s) / 2 - vx * s, (grid - vh * s) / 2 - vy * s]);
        parts.push(...subpaths(segs).map((sub) => formatPath(sub, 2)));
      } catch (error) {
        problems.push(error.message);
      }
    }
    const paths = packPaths(parts, maxBytes);
    if (paths.length === 0 || paths.length > format.max_paths) problems.push(`${paths.length} paths, allowed 1 to ${format.max_paths}`);
    for (const d of paths) problems.push(...checkPath(d, [0, 0, grid, grid], maxBytes));
    if (problems.length > 0) refused[name] = problems;
    else icons[name] = paths;
  }
  const bounds = format.set;
  if (grid < bounds.grid.min || grid > bounds.grid.max || !Number.isInteger(grid)) refused['(set)'] = [`grid ${grid} out of bounds`];
  if (style === 'stroke' && (width < bounds.stroke_width.min || width > bounds.stroke_width.max)) refused['(set)'] = [`stroke width ${width} out of bounds`];
  const set = style === 'stroke' ? { grid, style, stroke_width: width, icons } : { grid, style, icons };
  const unfilled = contract.icons.names.filter((n) => !icons[n]);
  return { set, unfilled, notInContract, refused, warnings };
}

/**
 * Writes one context of icons.json, keeping the other contexts of the file already at `out` and
 * of `others` (which win); the context written replaces its old copy. Returns the bytes and the
 * contexts kept.
 */
export function writeIconSet(out, context, set, others = {}) {
  const existing = out && existsSync(out) ? readJson(out).sets : {};
  if (typeof existing !== 'object' || existing === null) throw new Error(`${out} is not an icons.json; not written over`);
  const sets = { ...existing, ...others, [context]: set };
  const kept = Object.keys(sets).filter((c) => c !== context);
  return { bytes: writeJson({ sets }, out), kept };
}

/** The summary every icon tool prints on stderr; the exit code. */
export function reportIcons(result, written, limit) {
  const lines = [`icons: ${Object.keys(result.set.icons).length} written (${written.bytes} bytes), ${result.unfilled.length} contract names unfilled`];
  if (written.kept.length > 0) lines.push(`other contexts kept: ${written.kept.join(' ')}`);
  if (result.unfilled.length > 0) lines.push(`unfilled: ${result.unfilled.join(' ')}`);
  if (result.notInContract?.length > 0) lines.push(`not in the contract, left out: ${result.notInContract.join(' ')}`);
  for (const [name, problems] of Object.entries(result.refused)) lines.push(`REFUSED ${name}: ${[...new Set(problems)].join('; ')}`);
  for (const warning of new Set(result.warnings)) lines.push(`note: ${warning}`);
  if (written.bytes > limit) lines.push(`REFUSED: icons.json of ${written.bytes} bytes, over ${limit}`);
  process.stderr.write(`${lines.join('\n')}\n`);
  return Object.keys(result.refused).length > 0 || written.bytes > limit ? 1 : 0;
}

function main() {
  const usage = 'icons-from-svg.mjs <svg folder | sprite.svg | icon.svg | lucide-react folder>... [--map map.json] [--context default|nav] [--grid N] [--style stroke|fill] [--stroke-width N] [--out icons.json] [--contract file]';
  const { opts, rest } = parseArgs(process.argv.slice(2), ['map', 'context', 'grid', 'style', 'stroke-width', 'out', 'contract'], usage);
  const contract = loadContract(opts.contract);
  const context = opts.context ?? 'default';
  if (!contract.icons.contexts.includes(context)) exitUsage(`unknown icon context ${context}`, usage);
  if (opts.style && !contract.icons.format.set.style.values.includes(opts.style)) exitUsage(`unknown style ${opts.style}`, usage);
  if ([opts.grid, opts['stroke-width']].some((v) => v !== undefined && !(Number(v) > 0))) exitUsage('--grid and --stroke-width take numbers', usage);
  const sources = rest.map((source) => readIconSource(source, contract));
  const options = { map: opts.map ? readJson(opts.map) : {}, style: opts.style, grid: opts.grid && Number(opts.grid) };
  const result = buildIconSet(sources.flatMap((s) => s.drawings), contract, { ...options, strokeWidth: opts['stroke-width'] });
  result.warnings.unshift(...sources.flatMap((s) => s.warnings));
  process.exitCode = reportIcons(result, writeIconSet(opts.out, context, result.set), contract.assets.limits.icons_bytes);
}

runMain(import.meta.url, main);

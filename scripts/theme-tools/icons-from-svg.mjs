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
 * polygons are scaled into the box 0 0 grid grid and written as absolute path data. An icon takes
 * the contract name the map file gives it ({ "source name": "contract name" }), else its own
 * name, else the contract alias of its name. stderr lists the contract names left unfilled, the
 * source names the contract lacks, and every icon the contract's bounds refuse (exit 1).
 *
 * Plain Node, no dependency. The SVG and path helpers here are shared by the other theme tools.
 */
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { basename, extname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const DEFAULT_CONTRACT = fileURLToPath(new URL('../../definitions/theme-contract.json', import.meta.url));
export const loadContract = (file = DEFAULT_CONTRACT) => JSON.parse(readFileSync(file, 'utf8'));
export const readJson = (file) => JSON.parse(readFileSync(file, 'utf8'));

/** `--name value` options; anything else is a positional argument. Exits 2 on an unknown option. */
export function parseArgs(argv, names, usage) {
  const opts = {};
  const rest = [];
  for (let i = 0; i < argv.length; i += 1) {
    if (!argv[i].startsWith('--')) rest.push(argv[i]);
    else if (names.includes(argv[i].slice(2)) && i + 1 < argv.length) opts[argv[i].slice(2)] = argv[(i += 1)];
    else exitUsage(`unknown or incomplete option ${argv[i]}`, usage);
  }
  if (rest.length === 0) exitUsage('no input given', usage);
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

export const isMain = (url) => process.argv[1] !== undefined && url === pathToFileURL(process.argv[1]).href;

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

export const formatPath = (segs, decimals = 2) =>
  segs.map((s) => s.c + s.p.map((v, k) => (s.c === 'A' && (k === 3 || k === 4) ? String(v) : fmt(v, decimals))).join(' ')).join('');

/** Segments scaled by s and moved by (tx, ty). */
export const transformPath = (segs, s, tx, ty) =>
  segs.map(({ c, p }) => ({
    c,
    p: c === 'A' ? [p[0] * s, p[1] * s, p[2], p[3], p[4], p[5] * s + tx, p[6] * s + ty] : p.map((v, k) => v * s + (k % 2 ? ty : tx)),
  }));

/** One list of segments per subpath, each starting with M. */
export function subpaths(segs) {
  const out = [];
  for (const seg of segs) {
    if (seg.c === 'M' || out.length === 0) out.push([]);
    out[out.length - 1].push(seg);
  }
  return out;
}

/** Joins subpath strings greedily into as few path strings as fit in maxBytes each. */
export function packPaths(parts, maxBytes) {
  const out = [];
  for (const part of parts) {
    if (out.length > 0 && out[out.length - 1].length + part.length <= maxBytes) out[out.length - 1] += part;
    else out.push(part);
  }
  return out;
}

/** The contract's rule for path data (value_types.path): size, grammar, points inside the box, arcs. */
export function checkPath(d, [bx, by, bw, bh], maxBytes) {
  const problems = Buffer.byteLength(d) > maxBytes ? [`path data of ${Buffer.byteLength(d)} bytes, over ${maxBytes}`] : [];
  let segs;
  try {
    segs = parsePath(d);
  } catch (error) {
    return [...problems, error.message];
  }
  const eps = 1e-6;
  for (const { c, p } of segs) {
    const pts = c === 'A' ? p.slice(5) : p;
    for (let k = 0; k + 1 < pts.length; k += 2) {
      if (pts[k] < bx - eps || pts[k] > bx + bw + eps || pts[k + 1] < by - eps || pts[k + 1] > by + bh + eps) {
        problems.push(`point ${fmt(pts[k], 3)},${fmt(pts[k + 1], 3)} lies outside the view box`);
        return problems;
      }
    }
    if (c === 'A' && (Math.max(p[0], p[1]) > Math.max(bw, bh) || Math.abs(p[2]) > 360)) problems.push('arc radius or rotation out of bounds');
  }
  return problems;
}

// SVG documents: drawings of { id, viewBox, elements: [{ d, style }] }, presentation inherited.

const SHAPES = new Set(['path', 'line', 'polyline', 'polygon', 'circle', 'ellipse', 'rect']);
const UNDRAWN = new Set(['defs', 'metadata', 'title', 'desc', 'style', 'clipPath', 'mask', 'pattern', 'linearGradient', 'radialGradient', 'filter', 'marker', 'script']);
const STYLE = ['fill', 'stroke', 'stroke-width', 'stroke-linecap', 'stroke-linejoin', 'stroke-dasharray', 'opacity', 'fill-opacity', 'stroke-opacity', 'display', 'visibility'];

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

/** Each <symbol id> of the document as a drawing, or else the document itself, named `name`. */
export function parseSvg(text, name) {
  const body = text.replace(/<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<!\[CDATA\[[\s\S]*?\]\]>|<!DOCTYPE[^>]*>/g, '');
  const [symbols, warnings, stack] = [[], [], []];
  let doc = null;
  for (const [, closing, tag, raw, selfClosing] of body.matchAll(/<(\/?)([A-Za-z][\w:.-]*)([^>]*?)(\/?)>/g)) {
    if (closing) {
      stack.pop();
      continue;
    }
    const attrs = parseAttrs(raw);
    const parent = stack[stack.length - 1];
    const style = { ...parent?.style };
    for (const key of STYLE) if (attrs[key] !== undefined) style[key] = attrs[key];
    let drawing = parent?.drawing ?? null;
    let hidden = (parent?.hidden && tag !== 'symbol') || UNDRAWN.has(tag);
    if (!hidden && attrs.transform !== undefined) {
      warnings.push(`${drawing?.id ?? name}: <${tag}> has a transform, left out`);
      hidden = true;
    } else if (!hidden && tag === 'svg' && doc === null) doc = drawing = { id: name, viewBox: viewBoxOf(attrs), elements: [] };
    else if (!hidden && tag === 'symbol') symbols.push((drawing = { id: attrs.id ?? '', viewBox: viewBoxOf(attrs), elements: [] }));
    else if (!hidden && SHAPES.has(tag) && drawing) {
      const d = shapePath(tag, attrs);
      if (d) drawing.elements.push({ d, style });
    } else if (!hidden && tag !== 'g' && tag !== 'svg') warnings.push(`${drawing?.id ?? name}: <${tag}> is not drawn`);
    if (!selfClosing) stack.push({ style, drawing, hidden });
  }
  return { drawings: symbols.length > 0 ? symbols : doc ? [doc] : [], warnings, sprite: symbols.length > 0 };
}

/** Whether a shape paints, and how: { fill, stroke } as booleans. */
export function paintOf(style) {
  if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity ?? 1) === 0) return { fill: false, stroke: false };
  return {
    fill: (style.fill ?? 'black') !== 'none',
    stroke: (style.stroke ?? 'none') !== 'none' && Number.parseFloat(style['stroke-width'] ?? '1') > 0,
  };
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
    const elements = [];
    for (const [, tag, raw] of text.matchAll(/\[\s*"(\w+)",\s*\{([^}]*)\}\s*\]/g)) {
      const attrs = Object.fromEntries([...raw.matchAll(/([\w-]+):\s*"([^"]*)"/g)].map((m) => [m[1], m[2]]));
      const d = SHAPES.has(tag) ? shapePath(tag, attrs) : null;
      if (d) elements.push({ d, style: LUCIDE_STYLE });
    }
    if (elements.length > 0) drawings.push({ id: name, viewBox: [0, 0, 24, 24], elements });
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
      const width = paint.stroke ? fmt(Number.parseFloat(style['stroke-width'] ?? '1') * scale(drawing), 2) : null;
      if (width) tally.widths.set(width, (tally.widths.get(width) ?? 0) + 1);
    }
  }
  const style = options.style || (tally.stroke >= tally.fill ? 'stroke' : 'fill');
  const common = [...tally.widths].sort((a, b) => b[1] - a[1])[0]?.[0];
  const width = Number(options.strokeWidth || common || format.set.stroke_width.default);
  const [icons, refused, warnings] = [{}, {}, []];
  for (const [name, { drawing }] of [...chosen].sort(([a], [b]) => a.localeCompare(b))) {
    const [vx, vy, vw, vh] = boxOf(drawing);
    const s = scale(drawing);
    const parts = [];
    for (const element of drawing.elements) {
      const paint = paintOf(element.style);
      if (!paint.fill && !paint.stroke) continue;
      if (style === 'stroke' ? !paint.stroke : paint.stroke && !paint.fill) warnings.push(`${name}: a ${style === 'stroke' ? 'filled' : 'stroked'} shape in a ${style} set`);
      try {
        const segs = transformPath(parsePath(element.d), s, (grid - vw * s) / 2 - vx * s, (grid - vh * s) / 2 - vy * s);
        parts.push(...subpaths(segs).map((sub) => formatPath(sub, 2)));
      } catch (error) {
        (refused[name] ??= []).push(error.message);
      }
    }
    const paths = packPaths(parts, maxBytes);
    if (paths.length === 0 || paths.length > format.max_paths) (refused[name] ??= []).push(`${paths.length} paths, allowed 1 to ${format.max_paths}`);
    for (const d of paths) for (const problem of checkPath(d, [0, 0, grid, grid], maxBytes)) (refused[name] ??= []).push(problem);
    if (!refused[name]) icons[name] = paths;
  }
  const bounds = format.set;
  if (grid < bounds.grid.min || grid > bounds.grid.max || !Number.isInteger(grid)) refused['(set)'] = [`grid ${grid} out of bounds`];
  if (style === 'stroke' && (width < bounds.stroke_width.min || width > bounds.stroke_width.max)) refused['(set)'] = [`stroke width ${width} out of bounds`];
  const set = style === 'stroke' ? { grid, style, stroke_width: width, icons } : { grid, style, icons };
  const unfilled = contract.icons.names.filter((n) => !icons[n]);
  return { set, unfilled, notInContract, refused, warnings };
}

/** The summary every icon tool prints on stderr. */
export function reportIcons(result, bytes, limit) {
  const lines = [`icons: ${Object.keys(result.set.icons).length} written (${bytes} bytes), ${result.unfilled.length} contract names unfilled`];
  if (result.unfilled.length > 0) lines.push(`unfilled: ${result.unfilled.join(' ')}`);
  if (result.notInContract?.length > 0) lines.push(`not in the contract, left out: ${result.notInContract.join(' ')}`);
  for (const [name, problems] of Object.entries(result.refused)) lines.push(`REFUSED ${name}: ${[...new Set(problems)].join('; ')}`);
  for (const warning of new Set(result.warnings)) lines.push(`note: ${warning}`);
  if (bytes > limit) lines.push(`REFUSED: icons.json of ${bytes} bytes, over ${limit}`);
  process.stderr.write(`${lines.join('\n')}\n`);
  return Object.keys(result.refused).length > 0 || bytes > limit ? 1 : 0;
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
  const bytes = writeJson({ sets: { [context]: result.set } }, opts.out);
  process.exitCode = reportIcons(result, bytes, contract.assets.limits.icons_bytes);
}

if (isMain(import.meta.url)) main();

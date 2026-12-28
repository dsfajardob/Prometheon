#!/usr/bin/env node
/**
 * vectors-from-svg: frame, tile and logo SVGs to the vectors.json of a theme pack (EPC-025, KIT-05).
 *
 *   node scripts/theme-tools/vectors-from-svg.mjs <svg file or folder>... [--css theme.css]
 *        [--colors colors.json] [--out vectors.json] [--contract file]
 *
 * Each SVG document becomes one drawing named by its file: its view box, and one path per shape
 * with fill, stroke, width, dash, cap and join, the path data rewritten as absolute commands. A
 * pack names colors by token only, so every color must name a contract color token: the colors
 * file names it ({ "#d3d3d2": "canvas-dots", "#ff7a2f66": "primary" }), or the proposal's
 * theme.css gives a token exactly that color (tokens-from-css), in the file's own mode when its
 * name ends in -light or -dark. Opacity counts as part of the color. Any other color refuses its
 * drawing (exit 1) with the nearest token as a hint; a near color is never taken. So does a shape
 * that would be lost (as icons-from-svg refuses it) or path data the engine refuses. A -light and
 * -dark pair that comes out the same is written once under the name without the suffix, since the
 * host resolves tokens per mode. Sprites of <symbol> icons are left to icons-from-svg. stderr lists
 * every match. Plain Node, no dependency.
 */
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, extname, join } from 'node:path';
import { checkPath, fmt, formatPath, loadContract, packPaths, paintOf, paintProblems, parseArgs, parsePath, parseSvg, readJson, runMain, subpaths, writeJson } from './icons-from-svg.mjs';
import { colorDistance, draftTokens, parseColor } from './tokens-from-css.mjs';

/** How far apart (OKLab, and alpha) two colors may be and still be the same color: hex and four-decimal rounding. */
export const EXACT = 5e-4;
const same = (x, y) => colorDistance(x, y) < EXACT && Math.abs(x.alpha - y.alpha) < 0.005;

/** The colors a theme.css gives color tokens, in the order tokens-from-css prefers them. */
export function paletteFromCss(text, contract) {
  const { tokens } = draftTokens(text, contract);
  return Object.entries(tokens).flatMap(([block, groups]) =>
    Object.entries(groups.color ?? {}).map(([token, value]) => ({ token, block, value, lab: parseColor(value) })),
  );
}

/** A drawing's color, under its opacity, as a vector color (a token key, current or none), or { problem }. */
function nameColor(value, opacity, mode, { palette, colors }) {
  if (value === undefined || value === 'none') return { name: 'none' };
  const shown = opacity < 1 ? `${value} at opacity ${fmt(opacity, 3)}` : value;
  if (value === 'currentColor') return opacity < 1 ? { problem: `${shown} would lose its opacity` } : { name: 'current' };
  const base = parseColor(value);
  if (!base) return { problem: `color ${value} is not understood` };
  const lab = { ...base, alpha: base.alpha * opacity };
  const given = Object.entries(colors).find(([key]) => parseColor(key) && same(parseColor(key), lab));
  if (given) return { name: given[1], how: `${shown} -> ${given[1]} (colors file)` };
  const candidates = palette.filter((p) => !mode || p.block === mode || p.block === 'shared');
  const exact = [...new Set(candidates.filter((p) => same(p.lab, lab)).map((p) => p.token))];
  if (exact.length > 0) return { name: exact[0], how: `${shown} -> ${exact[0]}${exact.length > 1 ? ` (the same color: ${exact.slice(1).join(' ')})` : ''}` };
  const where = mode ? ` in ${mode} mode` : '';
  const best = candidates.map((p) => ({ ...p, d: colorDistance(p.lab, lab) })).sort((a, b) => a.d - b.d)[0];
  if (best && best.d < EXACT) return { problem: `${shown} would lose its alpha as ${best.token}; name it in --colors to accept` };
  const hint = best ? `; nearest ${best.token} (${best.value}), ${fmt(best.d, 3)} away` : '';
  return { problem: `color ${shown} is no token's color${where}${hint}; name it in --colors` };
}

/** One drawing of vectors.json from a parsed SVG drawing, or { problems }. */
export function buildDrawing(drawing, contract, lookup) {
  const rules = contract.assets.vectors;
  const maxBytes = contract.value_types.path.max_bytes;
  const vb = contract.value_types['view-box'];
  const mode = /-(light|dark)$/.exec(drawing.id)?.[1];
  const [problems, notes, paths] = [[...drawing.problems], [], []];
  const box = drawing.viewBox;
  const fields = [vb.min_x, vb.min_y, vb.width, vb.height];
  if (!box || box.some((v, k) => v < fields[k].min || v > fields[k].max)) return { problems: [`view box ${box ?? 'missing'} out of bounds`], notes };
  for (const { d, style } of drawing.elements) {
    const paint = paintOf(style);
    if (!paint.fill && !paint.stroke) continue;
    problems.push(...paintProblems(style, paint));
    const entry = {};
    for (const [field, on] of [['fill', paint.fill], ['stroke', paint.stroke]]) {
      const opacity = Number(style.opacity ?? 1) * Number(style[`${field}-opacity`] ?? 1);
      const color = on ? nameColor(style[field] ?? 'black', opacity, mode, lookup) : { name: 'none' };
      if (color.problem) problems.push(color.problem);
      if (color.how) notes.push(color.how);
      if (color.name && color.name !== 'none') entry[field] = color.name;
      if (entry[field] && !contract.tokens.color[entry[field]] && !/^(current|custom\.[a-z][a-z0-9_-]*)$/.test(entry[field])) problems.push(`${entry[field]} is not a color token`);
    }
    const width = Number.parseFloat(style['stroke-width'] ?? '1');
    if (paint.stroke && width !== rules.path.width.default) entry.width = width;
    const dash = (style['stroke-dasharray'] ?? 'none') === 'none' ? [] : style['stroke-dasharray'].split(/[\s,]+/).map(Number);
    if (paint.stroke && dash.length > 0) entry.dash = dash;
    if (paint.stroke && style['stroke-linecap'] && style['stroke-linecap'] !== rules.path.cap.default) entry.cap = style['stroke-linecap'];
    if (paint.stroke && style['stroke-linejoin'] && style['stroke-linejoin'] !== rules.path.join.default) entry.join = style['stroke-linejoin'];
    if (paint.stroke && (width < rules.path.width.min || width > rules.path.width.max)) problems.push(`stroke width ${width} out of bounds`);
    if (dash.length > rules.path.dash.max_items || dash.some((v) => !(v >= 0 && v <= rules.path.dash.items.max))) problems.push(`dash ${dash} out of bounds`);
    if (entry.cap && !rules.path.cap.values.includes(entry.cap)) problems.push(`line cap ${entry.cap} is not allowed`);
    if (entry.join && !rules.path.join.values.includes(entry.join)) problems.push(`line join ${entry.join} is not allowed`);
    try {
      for (const part of packPaths(subpaths(parsePath(d)).map((sub) => formatPath(sub, 2)), maxBytes)) {
        problems.push(...checkPath(part, box, maxBytes));
        paths.push({ d: part, ...entry });
      }
    } catch (error) {
      problems.push(error.message);
    }
  }
  if (paths.length < rules.drawing.paths.min_items || paths.length > rules.drawing.paths.max_items) problems.push(`${paths.length} paths, allowed ${rules.drawing.paths.min_items} to ${rules.drawing.paths.max_items}`);
  return problems.length > 0 ? { problems, notes } : { drawing: { view_box: box, paths }, notes };
}

/** The drawing id a file name gives, kept to the contract's pattern. */
const idOf = (name) => name.toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^[^a-z]+/, '').slice(0, 64);
const uncolored = (drawing) => JSON.stringify(drawing.paths.map((path) => ({ ...path, fill: undefined, stroke: undefined })));

export function buildVectors(files, contract, lookup) {
  const [built, refused, notes] = [{}, {}, []];
  for (const file of files) {
    const parsed = parseSvg(readFileSync(file, 'utf8'), idOf(basename(file, '.svg')));
    if (parsed.sprite) {
      notes.push(`${basename(file)}: a sprite of ${parsed.drawings.length} symbols, left to icons-from-svg`);
      continue;
    }
    notes.push(...parsed.warnings);
    for (const drawing of parsed.drawings) {
      const result = buildDrawing(drawing, contract, lookup);
      notes.push(...[...new Set(result.notes)].map((n) => `${drawing.id}: ${String(n)}`));
      if (!new RegExp(contract.assets.vectors.id.pattern).test(drawing.id)) refused[drawing.id || file] = ['no usable drawing id'];
      else if (result.problems) refused[drawing.id] = [...new Set(result.problems)];
      else built[drawing.id] = result.drawing;
    }
  }
  const drawings = {};
  for (const id of Object.keys(built).sort()) {
    const m = /^(.+)-(light|dark)$/.exec(id);
    const twin = m && built[`${m[1]}-${m[2] === 'light' ? 'dark' : 'light'}`];
    if (twin && JSON.stringify(twin) === JSON.stringify(built[id]) && !built[m[1]]) drawings[m[1]] = built[id];
    else drawings[id] = built[id];
    if (twin && m[2] === 'light' && JSON.stringify(twin) !== JSON.stringify(built[id]) && uncolored(twin) === uncolored(built[id])) {
      notes.push(`${m[1]}-light and ${m[1]}-dark differ only in their token names: one token in --colors writes one drawing for both modes`);
    }
  }
  if (Object.keys(drawings).length > contract.assets.vectors.max_drawings) refused['(file)'] = [`${Object.keys(drawings).length} drawings, allowed ${contract.assets.vectors.max_drawings}`];
  return { drawings, refused, notes };
}

function main() {
  const usage = 'vectors-from-svg.mjs <svg file or folder>... [--css theme.css] [--colors colors.json] [--out vectors.json] [--contract file]';
  const { opts, rest } = parseArgs(process.argv.slice(2), ['css', 'colors', 'out', 'contract'], usage);
  const contract = loadContract(opts.contract);
  const files = rest.flatMap((src) => (statSync(src).isDirectory() ? readdirSync(src).filter((f) => extname(f) === '.svg').sort().map((f) => join(src, f)) : [src]));
  const lookup = { palette: opts.css ? paletteFromCss(readFileSync(opts.css, 'utf8'), contract) : [], colors: opts.colors ? readJson(opts.colors) : {} };
  const { drawings, refused, notes } = buildVectors(files, contract, lookup);
  const bytes = writeJson({ drawings }, opts.out);
  const limit = contract.assets.limits.vectors_bytes;
  const lines = [`vectors: ${Object.keys(drawings).length} drawings written (${Object.keys(drawings).join(' ')}), ${bytes} bytes`];
  for (const [id, problems] of Object.entries(refused)) lines.push(`REFUSED ${id}: ${problems.join('; ')}`);
  if (bytes > limit) lines.push(`REFUSED: vectors.json of ${bytes} bytes, over ${limit}`);
  process.stderr.write(`${[...lines, ...new Set(notes)].join('\n')}\n`);
  process.exitCode = Object.keys(refused).length > 0 || bytes > limit ? 1 : 0;
}

runMain(import.meta.url, main);

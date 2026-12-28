// Offline checks of the theme authoring tools (KIT-05), on the synthetic drawings of fixtures/ and
// the lucide-react package the repo already has. Where the design proposals sit beside the repo
// (../theme-proposals, or THEME_PROPOSALS_DIR) the tools also run on ink's and ink_2's real files,
// read only; nothing of them is copied. Run: node --test scripts/theme-tools/theme-tools.test.mjs
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { applyMatrix, buildIconSet, checkPath, formatPath, loadContract, parsePath, parseTransform, readIconSource, subpaths } from './icons-from-svg.mjs';
import { drawStroke, flatten, INK_PEN, rng, roughenIcons } from './roughen-icons.mjs';
import { draftTokens, oklchText, parseColor } from './tokens-from-css.mjs';
import { buildVectors, paletteFromCss } from './vectors-from-svg.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, '..', '..');
const fixtures = join(here, 'fixtures');
const contract = loadContract();
const MAX = contract.value_types.path.max_bytes;
const BOX = [0, 0, 24, 24];
const findUp = (rel) => {
  for (let dir = repo; dir !== dirname(dir); dir = dirname(dir)) if (existsSync(join(dir, rel))) return join(dir, rel);
  return null;
};
const proposals = [process.env.THEME_PROPOSALS_DIR ?? findUp('theme-proposals')].find((dir) => dir && existsSync(dir)) ?? null;
const proposal = (id) => (proposals && existsSync(join(proposals, id, 'assets', 'icons.svg')) ? join(proposals, id) : null);
const [ink, ink2] = [proposal('ink'), proposal('ink_2')];
const lucide = join(repo, 'packages', 'canvas', 'node_modules', 'lucide-react');
const noInk = ink && ink2 ? false : 'theme-proposals/ink and ink_2 are not beside the repo';
const noLucide = existsSync(join(lucide, 'dist', 'esm', 'icons')) ? false : 'lucide-react is not linked';
const scratch = mkdtempSync(join(tmpdir(), 'theme-tools-'));
after(() => rmSync(scratch, { recursive: true, force: true }));
const run = (tool, args) => spawnSync(process.execPath, [join(here, tool), ...args], { encoding: 'utf8', timeout: 60_000 });
const readSets = (file) => JSON.parse(readFileSync(file, 'utf8')).sets;
const pen = { grid: 24, seed: 'ink', ...INK_PEN, maxBytes: MAX, maxPaths: contract.icons.format.max_paths };

/** Every path of a set lies inside the set's box and within the contract's size. */
function assertIconBounds(set) {
  for (const [name, paths] of Object.entries(set.icons)) {
    assert.ok(paths.length >= 1 && paths.length <= contract.icons.format.max_paths, name);
    for (const d of paths) assert.deepEqual(checkPath(d, [0, 0, set.grid, set.grid], MAX), [], name);
  }
}

void test('path data: relative, shorthand and packed arc flags become absolute segments, written as the app writes them', () => {
  assert.equal(formatPath(parsePath('m12 19-7-7 7-7')), 'M12 19 L5 12 L12 5');
  assert.equal(formatPath(parsePath('M1 1h2v2H1zm3 3c1 1 2 2 3 3s1 1 2 2q1 1 2 2t2 2')), 'M1 1 L3 1 L3 3 L1 3 Z M4 4 C5 5 6 6 7 7 C8 8 8 8 9 9 Q10 10 11 11 Q12 12 13 13');
  assert.equal(formatPath(parsePath('M2 2a1 1 0 01.5 2')), 'M2 2 A1 1 0 0 1 2.5 4');
  assert.throws(() => parsePath('L1 1'), /start with M/);
  assert.throws(() => parsePath('M1 1B2 2'), /not allowed/);
  assert.deepEqual(parseTransform('translate(12 12) rotate(90)').map((v) => Math.round(v)), [0, 1, -1, 0, 12, 12]);
  assert.equal(parseTransform('matrix(1 0 0 1)'), null);
  assert.equal(parseTransform('perspective(2)'), null);
  assert.equal(formatPath(applyMatrix(parsePath('M22 12A10 6 0 0 1 2 12'), [1, 0, 0, -1, 0, 24])), 'M22 12 A10 6 0 0 0 2 12', 'a mirror flips the sweep');
  assert.equal(formatPath(applyMatrix(parsePath('M22 12A10 10 0 0 1 2 12'), [2, 0, 0, 1, 0, 0])), 'M44 12 A20 10 0 0 1 4 12');
});

void test("checkPath refuses what the engine's path rule refuses", () => {
  const refuses = (d, pattern) => assert.match(checkPath(d, BOX, MAX)[0] ?? 'passed', pattern, d.slice(0, 40));
  assert.deepEqual(checkPath('M0 0L24 24', BOX, MAX), []);
  assert.deepEqual(checkPath('M1 1 2 2 3 3', BOX, MAX), [], 'numbers after M are lines');
  assert.deepEqual(checkPath('M2 12A10 10 0 0 1 22 12', BOX, MAX), []);
  refuses('M0 0L24.5 3', /point 24.5,3 lies outside/);
  refuses('M2 12A10 14 0 0 1 22 12', /arc extreme 12,-2 lies outside/);
  refuses('M1 1A30 2 0 0 1 3 3', /arc radius/);
  refuses('M1 1A3 2 400 0 1 3 3', /rotation/);
  refuses('M20 12C21 12 21 12 23 12S23 14 22 16', /point 25,12 lies outside/);
  refuses('M12 12Q12 2 23 2T22 12', /point 34,2 lies outside/);
  refuses('M1e1 0', /exponent/);
  refuses('M1 1Z 2 2', /number without a command/);
  refuses('L1 1', /start with M/);
  refuses(`M1 1${'L2 2'.repeat(3000)}`, /over 8192/);
  const compact = `M1 1${'L.5.5'.repeat(1580)}`;
  assert.ok(compact.length < MAX);
  refuses(compact, /as the app writes it back, over 8192/);
  const nearCap = `M1 1${' L2.25 3.75'.repeat(717)}`;
  assert.ok(nearCap.length > 7_800 && nearCap.length <= MAX);
  assert.deepEqual(checkPath(nearCap, BOX, MAX), []);
});

void test('icons-from-svg draws rects, ellipses, transforms and <use> into the grid, from the view box origin and the style attribute', () => {
  const out = join(scratch, 'fixture-icons.json');
  const result = run('icons-from-svg.mjs', [join(fixtures, 'icons'), '--map', join(fixtures, 'icons-map.json'), '--out', out]);
  assert.equal(result.status, 0, result.stderr);
  const set = readSets(out).default;
  assert.deepEqual([set.grid, set.style, set.stroke_width], [24, 'stroke', 2]);
  assert.deepEqual(set.icons, {
    home: ['M6 8 L18 8 A2 1 0 0 1 20 9 L20 19 A2 1 0 0 1 18 20 L6 20 A2 1 0 0 1 4 19 L4 9 A2 1 0 0 1 6 8 Z M16 4 A4 2 0 0 1 8 4 A4 2 0 0 1 16 4 Z'],
    pencil: ['M16.24 4.93 L19.07 7.76 L7.76 19.07 L4.93 16.24 Z'],
    settings: ['M16 12 A4 4 0 0 1 8 12 A4 4 0 0 1 16 12 Z M12 2 L12 5 M22 12 L19 12 M12 19 L12 22'],
    x: ['M5 5 L19 19 M19 5 L5 19'],
  });
  assert.match(result.stderr, new RegExp(`4 written .* ${contract.icons.names.length - 4} contract names unfilled`));
  assert.match(result.stderr, /not in the contract, left out: wrench/);
});

void test('icons-from-svg refuses an icon that would lose a shape or break the path rule, and exits 1', () => {
  const out = join(scratch, 'refused-icons.json');
  const result = run('icons-from-svg.mjs', [join(fixtures, 'icons-refused.svg'), '--out', out]);
  assert.equal(result.status, 1);
  assert.deepEqual(Object.keys(readSets(out).default.icons), ['check']);
  for (const line of [/REFUSED type: <text> would be lost/, /REFUSED copy: <use href="#type"> would be lost/, /REFUSED square: <rect> with the transform "perspective\(2\)" would be lost/, /REFUSED diamond: an even-odd fill/, /REFUSED minus: stroke width "thick" is not a number/, /REFUSED search: arc extreme 12,-2/]) {
    assert.match(result.stderr, line);
  }
});

void test('a second context, or --onto a file of two, keeps the other context', () => {
  const [icons, onto, full] = ['two.json', 'onto.json', 'full.json'].map((f) => join(scratch, f));
  assert.equal(run('icons-from-svg.mjs', [join(fixtures, 'icons'), '--out', icons]).status, 0);
  const result = run('icons-from-svg.mjs', [join(fixtures, 'icons'), '--context', 'nav', '--grid', '20', '--out', icons]);
  assert.match(result.stderr, /other contexts kept: default/);
  assert.deepEqual(Object.keys(readSets(icons)).sort(), ['default', 'nav']);
  assert.equal(readSets(icons).nav.grid, 20);
  const nav = { grid: 24, style: 'fill', icons: { home: ['M2 2 L22 2 L12 20 Z'] } };
  writeFileSync(onto, JSON.stringify({ sets: { default: { grid: 24, style: 'stroke', stroke_width: 1.5, icons: { x: ['M4 4 L20 20'] } }, nav } }));
  assert.equal(run('roughen-icons.mjs', [icons, '--onto', onto, '--out', full]).status, 0);
  const sets = readSets(full);
  assert.deepEqual(sets.nav, nav);
  assert.deepEqual(sets.default.icons.x, ['M4 4 L20 20'], 'drawn icons kept as drawn');
  assert.deepEqual(Object.keys(sets.default.icons), ['home', 'pencil', 'settings', 'x']);
  assert.equal(sets.default.stroke_width, 1.5);
});

void test('the tools give one line and exit 2 for a missing file or a second input', () => {
  const missing = run('roughen-icons.mjs', [join(scratch, 'nothing.json')]);
  assert.equal(missing.status, 2);
  assert.match(missing.stderr, /^ENOENT[^\n]*\n$/);
  assert.equal(run('tokens-from-css.mjs', [join(fixtures, 'vectors', 'theme.css'), 'extra.css']).status, 2);
  assert.equal(run('roughen-icons.mjs', ['a.json', 'b.json']).status, 2);
});

void test("the pen runs a line's ends on or stops them short, and overlaps a closed shape's start", () => {
  const line = { points: [[4, 12], [20, 12]], closed: false };
  const ends = Array.from({ length: 12 }, (_, i) => parsePath(drawStroke(line, rng(`end:${i}`), { ...INK_PEN, wobble: 0, grid: 24 })));
  const firstX = ends.map((segs) => segs[0].p[0]);
  assert.ok(firstX.some((x) => x < 3.9) && firstX.some((x) => x > 4.05), `starts ${firstX.join(',')}`);
  const lastX = ends.map((segs) => segs[segs.length - 1].p[0]);
  assert.ok(lastX.some((x) => x > 20.1) && lastX.some((x) => x < 19.95), `ends ${lastX.join(',')}`);
  const square = flatten(parsePath('M6 6L18 6L18 18L6 18Z'));
  for (let i = 0; i < 6; i += 1) {
    const segs = parsePath(drawStroke(square, rng(`loop:${i}`), { ...INK_PEN, wobble: 0, grid: 24 }));
    const [x, y] = segs[segs.length - 1].p;
    assert.ok(y === 6 && x > 6.3, `a closed stroke ends past its start, at ${x},${y}`);
  }
});

void test('roughen-icons on lucide is seeded, stays in the box and writes M, Q and L only', { skip: noLucide }, () => {
  const clean = buildIconSet(readIconSource(lucide, contract).drawings, contract);
  assert.equal(Object.keys(clean.set.icons).length, contract.icons.names.length);
  assert.ok(clean.warnings.includes('palette: a filled shape in a stroke set draws as its outline'));
  const mine = roughenIcons(clean.set.icons, contract.icons.names, pen);
  assert.deepEqual(mine.refused, {});
  assert.deepEqual(roughenIcons(clean.set.icons, ['check'], pen).icons.check, mine.icons.check);
  assert.notDeepEqual(roughenIcons(clean.set.icons, ['check'], { ...pen, seed: 'other' }).icons.check, mine.icons.check);
  assertIconBounds({ grid: 24, icons: mine.icons });
  for (const d of Object.values(mine.icons).flat()) assert.match(d, /^M[\d.]+ [\d.]+( Q[\d.]+ [\d.]+ [\d.]+ [\d.]+)* L[\d.]+ [\d.]+( M[\d.]+ [\d.]+( Q[\d.]+ [\d.]+ [\d.]+ [\d.]+)* L[\d.]+ [\d.]+)*$/);
});

/** How a pen draws against the clean icons: sample spacing, distance off the line, strokes, and crossings per 10 units of the straight runs 10 units or longer. */
function penOf(icons, clean, names) {
  const [gaps, offs] = [[], []];
  let [strokes, crossings, measured] = [0, 0, 0];
  const near = (p, a, b) => {
    const [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    const t = Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy || 1)));
    return Math.hypot(p[0] - a[0] - t * dx, p[1] - a[1] - t * dy);
  };
  for (const name of names) {
    const lines = clean[name].flatMap((d) => subpaths(parsePath(d)).map((sub) => flatten(sub).points));
    const drawn = icons[name].flatMap((d) => subpaths(parsePath(d)));
    for (const sub of drawn) {
      strokes += 1;
      const ctrl = sub.filter((s) => s.c === 'Q').map((s) => s.p);
      for (let i = 1; i < ctrl.length; i += 1) gaps.push(Math.hypot(ctrl[i][0] - ctrl[i - 1][0], ctrl[i][1] - ctrl[i - 1][1]));
      for (const { p } of sub) for (let k = 0; k + 1 < p.length; k += 2) offs.push(Math.min(...lines.flatMap((l) => l.slice(1).map((q, i) => near([p[k], p[k + 1]], l[i], q)))));
    }
    const dense = drawn.map((sub) => flatten(sub).points);
    for (const [a, b] of lines.flatMap((l) => l.slice(1).map((q, i) => [l[i], q])).filter(([p, q]) => Math.hypot(q[0] - p[0], q[1] - p[1]) >= 10)) {
      const len = Math.hypot(b[0] - a[0], b[1] - a[1]);
      const [ux, uy] = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
      const along = dense.map((pts) => pts.map((p) => [((p[0] - a[0]) * ux + (p[1] - a[1]) * uy) / len, (p[1] - a[1]) * ux - (p[0] - a[0]) * uy]).filter(([t, o]) => t > 0.1 && t < 0.9 && Math.abs(o) < 1));
      const best = along.sort((x, y) => y.length - x.length)[0] ?? [];
      if (best.length <= 4) continue;
      best.sort((x, y) => x[0] - y[0]);
      crossings += best.slice(1).filter((q, i) => q[1] !== 0 && Math.sign(q[1]) !== Math.sign(best[i][1])).length;
      measured += len * 0.8;
    }
  }
  const mean = (a) => a.reduce((x, y) => x + y, 0) / a.length;
  return { gap: mean(gaps), off: mean(offs), p90: offs.sort((x, y) => x - y)[Math.floor(offs.length * 0.9)], strokes, crossings: (crossings / measured) * 10 };
}

void test("roughen-icons draws like ink's pen", { skip: noInk || noLucide }, () => {
  const clean = buildIconSet(readIconSource(lucide, contract).drawings, contract).set;
  const drawn = buildIconSet(readIconSource(join(ink, 'assets', 'icons.svg'), contract).drawings, contract).set;
  const names = Object.keys(drawn.icons);
  const [theirs, ours] = [penOf(drawn.icons, clean.icons, names), penOf(roughenIcons(clean.icons, names, pen).icons, clean.icons, names)];
  assert.equal(ours.strokes, theirs.strokes, 'one stroke per element, as ink draws');
  for (const [key, within] of [['gap', 0.08], ['off', 0.2], ['p90', 0.2], ['crossings', 0.2]]) {
    assert.ok(Math.abs(ours[key] / theirs[key] - 1) < within, `${key} ${ours[key]} against ink's ${theirs[key]}`);
  }
});

void test('vectors-from-svg names colors by exact token, folds opacity in, merges same twins and keeps every bound', () => {
  const dir = join(fixtures, 'vectors');
  const files = ['frame-light', 'frame-dark', 'tile-light', 'tile-dark', 'mark-light', 'mark-dark', 'logo'].map((f) => join(dir, `${f}.svg`));
  const lookup = { palette: paletteFromCss(readFileSync(join(dir, 'theme.css'), 'utf8'), contract), colors: JSON.parse(readFileSync(join(dir, 'colors.json'), 'utf8')) };
  const { drawings, refused, notes } = buildVectors(files, contract, lookup);
  assert.deepEqual(refused, {});
  assert.deepEqual(Object.keys(drawings), ['frame', 'logo', 'mark-dark', 'mark-light', 'tile']);
  assert.deepEqual(drawings.frame.paths, [{ d: 'M8 2 L112 2 A6 6 0 0 1 118 8 L118 72 A6 6 0 0 1 112 78 L8 78 A6 6 0 0 1 2 72 L2 8 A6 6 0 0 1 8 2 Z', stroke: 'foreground', width: 1.5, dash: [6, 4], cap: 'round', join: 'round' }]);
  assert.deepEqual(drawings.tile, { view_box: [0, 0, 16, 16], paths: [{ d: 'M9 8 A1 1 0 0 1 7 8 A1 1 0 0 1 9 8 Z', fill: 'canvas-dots' }] });
  assert.deepEqual(drawings.logo.paths, [{ d: 'M32 15.03 L48.97 32 L32 48.97 L15.03 32 Z', fill: 'primary' }, { d: 'M38 32 A6 6 0 0 1 26 32 A6 6 0 0 1 38 32 Z', fill: 'card' }]);
  assert.deepEqual([drawings['mark-light'].paths[0].fill, drawings['mark-dark'].paths[0].fill], ['foreground', 'primary']);
  assert.ok(notes.includes('mark-light and mark-dark differ only in their token names: one token in --colors writes one drawing for both modes'));
  assert.ok(notes.includes('frame-light: #202020 -> foreground (the same color: card-foreground popover-foreground sidebar-foreground canvas-foreground)'));
});

void test('vectors-from-svg refuses a color that is no token of its mode, lost alpha and a lost shape, naming the nearest token', () => {
  const dir = join(fixtures, 'vectors');
  const out = join(scratch, 'vectors.json');
  const result = run('vectors-from-svg.mjs', [dir, '--css', join(dir, 'theme.css'), '--out', out]);
  assert.equal(result.status, 1);
  assert.deepEqual(Object.keys(JSON.parse(readFileSync(out, 'utf8')).drawings), ['frame', 'mark-dark', 'mark-light', 'tile']);
  assert.match(result.stderr, /REFUSED stray-dark: color #202020 is no token's color in dark mode; nearest background \(oklch\(0.1913 0 0\)\), 0.052 away; name it in --colors/);
  assert.match(result.stderr, /REFUSED logo: #fafafa at opacity 0.5 would lose its alpha as background/);
  assert.match(result.stderr, /REFUSED caption: <text> would be lost/);
  assert.match(result.stderr, /REFUSED tint-light: color #c9c9c9 is no token's color in light mode; nearest canvas-dots \(oklch\(0.8328 0 0\)\), 0.003 away/);
});

void test('vectors-from-svg splits a drawing over 8 KiB into paths the engine takes', () => {
  const file = join(scratch, 'scribble.svg');
  const rows = Array.from({ length: 160 }, (_, i) => `M1 ${(i % 90) + 1}${Array.from({ length: 10 }, (_v, k) => ` L${k * 9 + 5}.25 ${(i % 90) + 1}.75`).join('')}`);
  writeFileSync(file, `<svg viewBox="0 0 100 100"><path d="${rows.join(' ')}" fill="none" stroke="currentColor"/></svg>`);
  const { drawings, refused } = buildVectors([file], contract, { palette: [], colors: {} });
  assert.deepEqual(refused, {});
  const { paths } = drawings.scribble;
  assert.ok(paths.length >= 2 && paths.map((p) => p.d).join(' ').length > MAX, `${paths.length} paths`);
  for (const path of paths) assert.deepEqual(checkPath(path.d, [0, 0, 100, 100], MAX), []);
});

void test("vectors-from-svg refuses ink's tiles and ink_2's logo without a colors file, and maps the frames exactly", { skip: noInk }, () => {
  const lookupOf = (dir) => ({ palette: paletteFromCss(readFileSync(join(dir, 'css', 'theme.css'), 'utf8'), contract), colors: {} });
  const assets = join(ink, 'assets');
  const files = readdirSync(assets).filter((f) => f.endsWith('.svg')).map((f) => join(assets, f));
  const { drawings, refused, notes } = buildVectors(files, contract, lookupOf(ink));
  assert.deepEqual(Object.keys(refused).sort(), ['tile-dark', 'tile-light']);
  assert.match(refused['tile-light'][0], /#D3D3D2 is no token's color in light mode; nearest/);
  assert.deepEqual(Object.keys(drawings), ['frame', 'frame-dash', 'frame-note', 'frame-ok', 'logo-mark']);
  assert.deepEqual(['frame', 'frame-ok', 'frame-note'].map((id) => drawings[id].paths[0].stroke), ['foreground', 'status-success', 'status-error']);
  assert.deepEqual(drawings['frame-dash'].paths[0].dash, [7, 6]);
  assert.deepEqual(drawings['logo-mark'].paths.map((p) => p.fill), ['card', undefined, 'primary']);
  for (const [id, drawing] of Object.entries(drawings)) for (const path of drawing.paths) assert.deepEqual(checkPath(path.d, drawing.view_box, MAX), [], id);
  assert.ok(notes.some((n) => /icons.svg: a sprite of 61 symbols/.test(n)));
  const logo = buildVectors([join(ink2, 'assets', 'logo-mark.svg')], contract, lookupOf(ink2));
  assert.deepEqual(Object.keys(logo.drawings), []);
  assert.match(logo.refused['logo-mark'].join('; '), /color #202122 is no token's color; nearest canvas-dots/);
});

void test("icons-from-svg reads ink's sprite: its drawn contract icons, all inside the bounds", { skip: noInk }, () => {
  const { drawings } = readIconSource(join(ink, 'assets', 'icons.svg'), contract);
  const names = new Set(contract.icons.names);
  const expected = new Set(drawings.map((d) => (names.has(d.id) ? d.id : contract.aliases.icons[d.id])).filter((n) => names.has(n)));
  const { set, unfilled, notInContract, refused } = buildIconSet(drawings, contract);
  assert.deepEqual(refused, {});
  assert.deepEqual([set.grid, set.stroke_width], [24, 1.7]);
  assert.deepEqual(new Set(Object.keys(set.icons)), expected);
  assert.equal(Object.keys(set.icons).length + unfilled.length, contract.icons.names.length);
  assert.ok(notInContract.includes('wrench'));
  assertIconBounds(set);
});

void test('tokens-from-css converts colors to OKLCH and drafts tokens per block, the role table before a name match', () => {
  assert.equal(oklchText(parseColor('#ffffff')), 'oklch(1 0 0)');
  assert.equal(oklchText(parseColor('#ff0000')), 'oklch(0.628 0.2577 29.2339)');
  assert.equal(oklchText(parseColor('rgb(255 0 0 / 50%)')), 'oklch(0.628 0.2577 29.2339 / 0.5)');
  assert.equal(oklchText(parseColor('oklch(62.8% 0.2577 29.2339)')), 'oklch(0.628 0.2577 29.2339)');
  const css = '@theme { --background: #fff; --radius-md: 6px; --color-dark-surface: #111; --font-body: "Inter", sans-serif; --spacing-dock-clearance: 300px; --color-light-glass: #ffffff9e; }';
  const { tokens, rows } = draftTokens(css, contract, { 'color:glass': 'color.popover' });
  assert.deepEqual(tokens.shared, { color: { background: 'oklch(1 0 0)' }, radius: { md: 6 }, font: { sans: { local: ['Inter'], fallback: 'system-sans' } } });
  assert.deepEqual(tokens.dark.color, { background: 'oklch(0.1776 0 0)', canvas: 'oklch(0.1776 0 0)', sidebar: 'oklch(0.1776 0 0)' });
  assert.equal(tokens.light.color.popover, 'oklch(1 0 0 / 0.6196)');
  assert.match(rows.find((r) => r.property === '--spacing-dock-clearance').problem, /outside 64 to 112/);
  const out = join(scratch, 'draft.json');
  const result = run('tokens-from-css.mjs', [join(fixtures, 'vectors', 'theme.css'), '--out', out]);
  assert.equal(result.status, 0, result.stderr);
  const draft = JSON.parse(readFileSync(out, 'utf8'));
  assert.equal(draft.source, 'theme.css');
  assert.deepEqual(draft.tokens.shared.font.heading, { local: ['Quick Hand'], fallback: 'system-sans' });
  assert.match(result.stderr, /not taken --font-heading: font.heading \(shared\) taken by --font-screen-title/);
});

void test('tokens-from-css drafts every proposal without a bounds problem', { skip: proposals ? false : 'no theme-proposals' }, () => {
  const ids = readdirSync(proposals).filter((id) => existsSync(join(proposals, id, 'css', 'theme.css')));
  assert.ok(ids.length >= 6, ids.join(' '));
  for (const id of ids) {
    const { tokens, rows } = draftTokens(readFileSync(join(proposals, id, 'css', 'theme.css'), 'utf8'), contract);
    assert.deepEqual(rows.filter((r) => r.problem), [], id);
    for (const mode of ['light', 'dark']) for (const key of ['background', 'foreground']) assert.ok(tokens[mode].color?.[key] ?? tokens.shared.color?.[key], `${id} ${mode} ${key}`);
    for (const block of Object.values(tokens)) for (const value of Object.values(block.color ?? {})) assert.match(value, /^oklch\([\d.]+ [\d.]+ [\d.]+( \/ [\d.]+)?\)$/);
  }
});

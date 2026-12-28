// Offline checks of the theme authoring tools (KIT-05). Where the design proposals sit beside the
// repo (../theme-proposals, or THEME_PROPOSALS_DIR) the tools also run on ink's real files, read
// only; nothing of them is copied. Run: node --test scripts/theme-tools/theme-tools.test.mjs
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { buildIconSet, checkPath, formatPath, loadContract, parsePath, readIconSource, subpaths } from './icons-from-svg.mjs';
import { flatten, INK_PEN, roughenIcons } from './roughen-icons.mjs';
import { draftTokens, oklchText, parseColor } from './tokens-from-css.mjs';
import { buildVectors, paletteFromCss } from './vectors-from-svg.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, '..', '..');
const contract = loadContract();
const MAX = contract.value_types.path.max_bytes;
const findUp = (rel) => {
  for (let dir = repo; dir !== dirname(dir); dir = dirname(dir)) if (existsSync(join(dir, rel))) return join(dir, rel);
  return null;
};
const proposals = [process.env.THEME_PROPOSALS_DIR ?? findUp('theme-proposals')].find((dir) => dir && existsSync(dir)) ?? null;
const ink = proposals && existsSync(join(proposals, 'ink', 'assets', 'icons.svg')) ? join(proposals, 'ink') : null;
const lucide = join(repo, 'packages', 'canvas', 'node_modules', 'lucide-react');
const noInk = ink ? false : 'theme-proposals/ink is not beside the repo';
const noLucide = existsSync(join(lucide, 'dist', 'esm', 'icons')) ? false : 'lucide-react is not linked';
const scratch = mkdtempSync(join(tmpdir(), 'theme-tools-'));
after(() => rmSync(scratch, { recursive: true, force: true }));
const run = (tool, args) => spawnSync(process.execPath, [join(here, tool), ...args], { encoding: 'utf8', timeout: 60_000 });

/** Every path of a set lies inside the set's box and within the contract's size. */
function assertIconBounds(set) {
  for (const [name, paths] of Object.entries(set.icons)) {
    assert.ok(paths.length >= 1 && paths.length <= contract.icons.format.max_paths, name);
    for (const d of paths) assert.deepEqual(checkPath(d, [0, 0, set.grid, set.grid], MAX), [], name);
  }
}

void test('path data: relative, shorthand and packed arc flags become absolute segments', () => {
  assert.equal(formatPath(parsePath('m12 19-7-7 7-7')), 'M12 19L5 12L12 5');
  assert.equal(formatPath(parsePath('M1 1h2v2H1zm3 3c1 1 2 2 3 3s1 1 2 2q1 1 2 2t2 2')), 'M1 1L3 1L3 3L1 3ZM4 4C5 5 6 6 7 7C8 8 8 8 9 9Q10 10 11 11Q12 12 13 13');
  assert.equal(formatPath(parsePath('M2 2a1 1 0 01.5 2')), 'M2 2A1 1 0 0 1 2.5 4');
  assert.throws(() => parsePath('L1 1'), /start with M/);
  assert.throws(() => parsePath('M1 1B2 2'), /not allowed/);
});

void test('checkPath holds the contract rule: points in the box, arc radii, size', () => {
  const box = [0, 0, 24, 24];
  assert.deepEqual(checkPath('M0 0L24 24', box, MAX), []);
  assert.match(checkPath('M0 0L24.5 3', box, MAX)[0], /outside the view box/);
  assert.match(checkPath('M1 1A30 2 0 0 1 3 3', box, MAX)[0], /arc/);
  assert.match(checkPath(`M1 1${'L2 2'.repeat(3000)}`, box, MAX)[0], /over 8192/);
});

void test('icons-from-svg scales a 256 box, turns shapes into paths and names what it could not fill', () => {
  const dir = join(scratch, 'svgs');
  mkdirSync(dir);
  const stroke = 'fill="none" stroke="currentColor" stroke-width="16" stroke-linecap="round"';
  writeFileSync(join(dir, 'home.svg'), `<svg viewBox="0 0 256 256"><rect width="256" height="256" fill="none"/><path d="M32 216V112L128 40l96 72v104" ${stroke}/><circle cx="128" cy="160" r="24" ${stroke}/></svg>`);
  writeFileSync(join(dir, 'house.svg'), `<svg viewBox="0 0 256 256"><path d="M0 0L256 256" ${stroke}/></svg>`);
  writeFileSync(join(dir, 'close.svg'), `<svg viewBox="0 0 256 256"><g ${stroke}><line x1="40" y1="40" x2="216" y2="216"/><polyline points="216 40 40 216"/></g><g transform="rotate(4)"><rect width="9" height="9"/></g></svg>`);
  writeFileSync(join(dir, 'gear.svg'), `<svg viewBox="0 0 256 256"><rect x="16" y="16" width="224" height="224" rx="32" ${stroke}/></svg>`);
  writeFileSync(join(dir, 'sprite.svg'), `<svg><defs><symbol id="zap" viewBox="0 0 24 24"><path d="M13 2 3 14h9l-1 8 10-12h-9z" fill="none" stroke="currentColor" stroke-width="2"/></symbol></defs></svg>`);
  writeFileSync(join(scratch, 'map.json'), JSON.stringify({ close: 'x' }));
  const result = run('icons-from-svg.mjs', [dir, '--map', join(scratch, 'map.json'), '--out', join(scratch, 'icons.json')]);
  assert.equal(result.status, 0, result.stderr);
  const set = JSON.parse(readFileSync(join(scratch, 'icons.json'), 'utf8')).sets.default;
  assert.deepEqual([set.grid, set.style, set.stroke_width], [24, 'stroke', 1.5]);
  assert.deepEqual(Object.keys(set.icons), ['home', 'x', 'zap']);
  assert.equal(set.icons.zap[0], 'M13 2L3 14L12 14L11 22L21 10L12 10Z');
  assert.ok(set.icons.home[0].startsWith('M3 20.25L3 10.5L12 3.75L21 10.5L21 20.25M14.25 15A2.25 2.25 0 0 1'), set.icons.home[0]);
  assert.equal(set.icons.x[0], 'M3.75 3.75L20.25 20.25M20.25 3.75L3.75 20.25');
  assertIconBounds(set);
  assert.match(result.stderr, /unfilled: activity /);
  assert.match(result.stderr, /not in the contract, left out: gear/);
  assert.match(result.stderr, /close: <g> has a transform, left out/);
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

/** How a pen draws, against the clean icons: sample spacing, distance off the line, strokes. */
function penOf(icons, clean, names) {
  const [gaps, offs] = [[], []];
  let strokes = 0;
  const near = (p, a, b) => {
    const [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    const t = Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy || 1)));
    return Math.hypot(p[0] - a[0] - t * dx, p[1] - a[1] - t * dy);
  };
  for (const name of names) {
    const lines = clean[name].flatMap((d) => subpaths(parsePath(d)).map((sub) => flatten(sub).points));
    for (const sub of icons[name].flatMap((d) => subpaths(parsePath(d)))) {
      strokes += 1;
      const ctrl = sub.filter((s) => s.c === 'Q').map((s) => s.p);
      for (let i = 1; i < ctrl.length; i += 1) gaps.push(Math.hypot(ctrl[i][0] - ctrl[i - 1][0], ctrl[i][1] - ctrl[i - 1][1]));
      for (const { p } of sub) {
        for (let k = 0; k + 1 < p.length; k += 2) offs.push(Math.min(...lines.flatMap((l) => l.slice(1).map((q, i) => near([p[k], p[k + 1]], l[i], q)))));
      }
    }
  }
  const mean = (a) => a.reduce((x, y) => x + y, 0) / a.length;
  return { gap: mean(gaps), off: mean(offs), p90: offs.sort((x, y) => x - y)[Math.floor(offs.length * 0.9)], strokes };
}

void test("roughen-icons is seeded, stays in the box and draws like ink's pen", { skip: noInk || noLucide }, () => {
  const clean = buildIconSet(readIconSource(lucide, contract).drawings, contract).set;
  assert.equal(Object.keys(clean.icons).length, contract.icons.names.length);
  const drawn = buildIconSet(readIconSource(join(ink, 'assets', 'icons.svg'), contract).drawings, contract).set;
  const names = Object.keys(drawn.icons);
  const options = { grid: 24, seed: 'ink', ...INK_PEN, maxBytes: MAX, maxPaths: contract.icons.format.max_paths };
  const mine = roughenIcons(clean.icons, contract.icons.names, options);
  assert.deepEqual(mine.refused, {});
  assert.deepEqual(roughenIcons(clean.icons, ['check'], options).icons.check, mine.icons.check);
  assert.notDeepEqual(roughenIcons(clean.icons, ['check'], { ...options, seed: 'other' }).icons.check, mine.icons.check);
  assertIconBounds({ grid: 24, icons: mine.icons });
  for (const d of Object.values(mine.icons).flat()) assert.match(d, /^(M[\d. ]+(Q[\d. ]+)*L[\d. ]+)+$/);
  const [theirs, ours] = [penOf(drawn.icons, clean.icons, names), penOf(mine.icons, clean.icons, names)];
  assert.equal(ours.strokes, theirs.strokes, 'one stroke per element, as ink draws');
  assert.ok(Math.abs(ours.gap / theirs.gap - 1) < 0.08, `spacing ${ours.gap} against ink's ${theirs.gap}`);
  assert.ok(Math.abs(ours.off / theirs.off - 1) < 0.25, `mean wobble ${ours.off} against ink's ${theirs.off}`);
  assert.ok(Math.abs(ours.p90 / theirs.p90 - 1) < 0.25, `p90 wobble ${ours.p90} against ink's ${theirs.p90}`);
});

void test('roughen-icons --onto fills every contract name and keeps the drawn icons as drawn', { skip: noInk || noLucide }, () => {
  const [cleanFile, drawnFile, out] = ['lucide.json', 'drawn.json', 'full.json'].map((f) => join(scratch, f));
  assert.equal(run('icons-from-svg.mjs', [lucide, '--out', cleanFile]).status, 0);
  assert.equal(run('icons-from-svg.mjs', [join(ink, 'assets', 'icons.svg'), '--out', drawnFile]).status, 0);
  const result = run('roughen-icons.mjs', [cleanFile, '--onto', drawnFile, '--seed', 'ink', '--out', out]);
  assert.equal(result.status, 0, result.stderr);
  const [drawn, full] = [drawnFile, out].map((f) => JSON.parse(readFileSync(f, 'utf8')).sets.default);
  assert.equal(Object.keys(full.icons).length, contract.icons.names.length);
  assert.equal(full.stroke_width, 1.7);
  for (const [name, paths] of Object.entries(drawn.icons)) assert.deepEqual(full.icons[name], paths);
  assert.ok(Buffer.byteLength(readFileSync(out)) <= contract.assets.limits.icons_bytes);
});

void test("vectors-from-svg turns ink's frames, tiles and logo into token-colored drawings", { skip: noInk }, () => {
  const assets = join(ink, 'assets');
  const files = readdirSync(assets).filter((f) => f.endsWith('.svg')).map((f) => join(assets, f));
  const lookup = { palette: paletteFromCss(readFileSync(join(ink, 'css', 'theme.css'), 'utf8'), contract), colors: { '#d3d3d2': 'canvas-dots', '#262729': 'canvas-dots' } };
  const { drawings, refused, notes } = buildVectors(files, contract, lookup);
  assert.deepEqual(refused, {});
  assert.deepEqual(Object.keys(drawings), ['frame', 'frame-dash', 'frame-note', 'frame-ok', 'logo-mark', 'tile']);
  assert.deepEqual(['frame', 'frame-ok', 'frame-note', 'tile'].map((id) => drawings[id].paths[0].stroke), ['foreground', 'status-success', 'status-error', 'canvas-dots']);
  assert.deepEqual(drawings['frame-dash'].paths[0].dash, [7, 6]);
  assert.deepEqual(drawings['logo-mark'].paths.map((p) => p.fill), ['card', undefined, 'primary']);
  for (const [id, drawing] of Object.entries(drawings)) {
    assert.match(id, new RegExp(contract.assets.vectors.id.pattern));
    assert.ok(drawing.paths.length <= contract.assets.vectors.drawing.paths.max_items);
    for (const path of drawing.paths) assert.deepEqual(checkPath(path.d, drawing.view_box, MAX), [], id);
  }
  assert.ok(notes.some((n) => /icons.svg: a sprite of 61 symbols/.test(n)));
  const lone = join(scratch, 'odd-light.svg');
  writeFileSync(lone, '<svg viewBox="0 0 10 10"><path d="M1 1L9 9" fill="none" stroke="#123456"/></svg>');
  assert.match(buildVectors([lone], contract, lookup).refused['odd-light'][0], /#123456 matches no token/);
});

void test('tokens-from-css converts colors to OKLCH and drafts tokens per block within the bounds', () => {
  assert.equal(oklchText(parseColor('#ffffff')), 'oklch(1 0 0)');
  assert.equal(oklchText(parseColor('#ff0000')), 'oklch(0.628 0.2577 29.2339)');
  assert.equal(oklchText(parseColor('rgb(255 0 0 / 50%)')), 'oklch(0.628 0.2577 29.2339 / 0.5)');
  assert.equal(oklchText(parseColor('oklch(62.8% 0.2577 29.2339)')), 'oklch(0.628 0.2577 29.2339)');
  const css = ':root { --background: #fff; --radius-md: 6px; } .dark { --background: #000; } @theme { --color-dark-surface: #111; --font-body: "Inter", sans-serif; --spacing-dock-clearance: 300px; --color-light-glass: #ffffff9e; }';
  const { tokens, rows } = draftTokens(css, contract, { 'color:glass': 'color.popover' });
  assert.deepEqual(tokens.shared, { color: { background: 'oklch(1 0 0)' }, radius: { md: 6 }, font: { sans: { local: ['Inter'], fallback: 'system-sans' } } });
  assert.deepEqual(tokens.dark.color, { background: 'oklch(0 0 0)', canvas: 'oklch(0.1776 0 0)', sidebar: 'oklch(0.1776 0 0)' });
  assert.equal(tokens.light.color.popover, 'oklch(1 0 0 / 0.6196)');
  assert.match(rows.find((r) => r.property === '--spacing-dock-clearance').problem, /outside 64 to 112/);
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

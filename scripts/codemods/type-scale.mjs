#!/usr/bin/env node
/**
 * The type-scale codemod of the themes epic (TOKENS-02, docs/plan/LINE-C-THEMES-BUILD.md and spec
 * §5.4 of docs/plan/LINE-C-THEMES.md): pixel type sizes and literal radii become the named steps a
 * theme can change.
 *
 *   node scripts/codemods/type-scale.mjs [--round] [--check] [--list] [<repo root>]
 *
 * Rewrites the non-test `.ts` and `.tsx` files of packages/{ui,nodes,inspectors,canvas}/src in
 * place, then prints how many classes it replaced and left. `--check` writes nothing and exits 1
 * when a file would change. `--list` also names every class it left, with its file and line.
 * `--round` also moves the values with no exact step to the nearest step (ROUNDINGS, spec §5.4).
 *
 * Only exact steps, so nothing moves under today's tokens (packages/canvas/src/styles.css):
 *   text-[9px] -> text-4xs, text-[10px] -> text-3xs, text-[11px] -> text-2xs, text-[13px] -> text-mid;
 *   rounded -> rounded-sm (Tailwind's 0.25rem, 4px at the default root size), rounded-[4px] ->
 *   rounded-sm, rounded-[3px] -> rounded-xs.
 * Variant prefixes (`hover:`, `sm:`, `group-hover:`) and the important mark stay as they are.
 *
 * Left as they are: any other `text-[...]` or `rounded-[...]` (no step has its value: the half
 * pixels, 12px, 0.9em, radii of 1.5, 2 and 5px; with `--round`, only 0.9em, which is relative on
 * purpose), and a bare `rounded` that is not in a class string
 * (an identifier, a word in a comment). A bare `rounded` counts as a class only inside a quoted
 * string on one line whose every word reads as a utility class.
 *
 * Mind two classes of one property on one element (a primitive's own class and one its caller
 * passes): Tailwind writes the utilities of one property in name order and the later one wins, and
 * the order changes with the names (`text-[10px]` before `text-[11px]`, but `text-2xs` before
 * `text-3xs`; every step but `text-mid` before every bracket value; a bare `rounded` before every
 * other radius). The first run held two such classes; TOKENS-02 then removed the callers' classes
 * that never won (seven text-[10px] on Badge, eight rounded on PopoverTrigger in FlowCanvas.tsx),
 * so no hold is left.
 *
 * Deterministic (files in sorted order, no clock, no randomness) and idempotent: a second run finds
 * nothing to replace. Plain Node, no dependency.
 */
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';

/** The folders it rewrites, relative to the repo root. */
export const ROOTS = ['packages/ui/src', 'packages/nodes/src', 'packages/inspectors/src', 'packages/canvas/src'];

/** Each class with an exact named step, and that step. */
export const STEPS = new Map([
  ['text-[9px]', 'text-4xs'],
  ['text-[10px]', 'text-3xs'],
  ['text-[11px]', 'text-2xs'],
  ['text-[13px]', 'text-mid'],
  ['rounded', 'rounded-sm'],
  ['rounded-[4px]', 'rounded-sm'],
  ['rounded-[3px]', 'rounded-xs'],
]);

/**
 * With `--round`: each value with no exact step, and the nearest step, which moves it by at most half
 * a pixel (one pixel for the radii). 11.5px goes down, as 12px has no step of one property: `text-xs`
 * also sets the line height, which on the two sidebar flow rows that use 12px changes nothing seen.
 */
export const ROUNDINGS = new Map([
  ['text-[9.5px]', 'text-3xs'],
  ['text-[10.5px]', 'text-2xs'],
  ['text-[11.5px]', 'text-2xs'],
  ['text-[12px]', 'text-xs'],
  ['rounded-[1.5px]', 'rounded-xs'],
  ['rounded-[2px]', 'rounded-xs'],
  ['rounded-[5px]', 'rounded-sm'],
]);

/** A size or radius class, with its prefix kept out: the class must start a word or follow `:` or `!`. */
const CLASS = /(?<=^|[\s'"`{}:!])(text-\[[^\]\s'"`]*\]|rounded(?:-\[[^\]\s'"`]*\])?)(?=$|[\s'"`}!])/gm;
/** One word of a class string: letters, digits, the important mark and the punctuation of variants and bracket values. */
const WORD = /^[\w\-[\]&>*@(),.%#=/:+~^!]+$/;
/** Utility words without a dash, colon or bracket, which a class string may hold beside `rounded`. */
const PLAIN_WORDS = new Set([
  'absolute', 'block', 'border', 'capitalize', 'contents', 'fixed', 'flex', 'grid', 'grow', 'group', 'hidden',
  'inline', 'invisible', 'isolate', 'italic', 'lowercase', 'nodrag', 'nopan', 'nowheel', 'outline', 'peer',
  'relative', 'ring', 'rounded', 'shadow', 'shrink', 'static', 'sticky', 'table', 'transform', 'transition',
  'truncate', 'underline', 'uppercase', 'visible',
]);

const isTestFile = (name) => /\.(test|spec)\.tsx?$/.test(name);
/** Orders strings, or pairs by their first item, as plain code units (no locale). */
const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const byKey = ([a], [b]) => byText(a, b);

/** The non-test sources under ROOTS, sorted, as paths relative to `root` with `/` separators. */
export function sourceFiles(root) {
  const out = [];
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) => byText(a.name, b.name))) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) { if (entry.name !== 'node_modules') walk(path); } else if (/\.tsx?$/.test(entry.name) && !isTestFile(entry.name)) out.push(relative(root, path).split(sep).join('/'));
    }
  };
  for (const r of ROOTS) {
    try { walk(join(root, r)); } catch (err) { if (err.code !== 'ENOENT') throw err; }
  }
  return out;
}

/** Whether the word at [start, end) sits in a one-line quoted string whose every word reads as a class. */
export function inClassString(src, start, end) {
  const quote = (i) => src[i] === "'" || src[i] === '"' || src[i] === '`';
  let a = start - 1;
  while (a >= 0 && src[a] !== '\n' && !quote(a) && src[a] !== '}') a -= 1;
  let b = end;
  while (b < src.length && src[b] !== '\n' && !quote(b) && !(src[b] === '$' && src[b + 1] === '{')) b += 1;
  if (a < 0 || src[a] === '\n' || b >= src.length || src[b] === '\n') return false;
  const words = src.slice(a + 1, b).split(/\s+/).filter(Boolean);
  return words.length > 1 && words.every((w) => WORD.test(w) && (/[-:[/]/.test(w) || PLAIN_WORDS.has(w.replace(/!/g, ''))));
}

const lineAt = (src, index) => src.slice(0, index).split('\n').length;

/**
 * Rewrites the text of one file; `round` also applies ROUNDINGS. Returns the new text and what was
 * replaced and left, each with its line.
 */
export function transform(src, { round = false } = {}) {
  const replaced = [];
  const left = [];
  const notClasses = [];
  let out = '';
  let last = 0;
  for (const m of src.matchAll(CLASS)) {
    const token = m[1];
    const start = m.index;
    const end = start + token.length;
    const line = lineAt(src, start);
    const step = STEPS.get(token) ?? (round ? ROUNDINGS.get(token) : undefined);
    if (step === undefined) { left.push({ token, line }); continue; }
    if (token === 'rounded' && !inClassString(src, start, end)) { notClasses.push({ token, line }); continue; }
    out += src.slice(last, start) + step;
    last = end;
    replaced.push({ token, step, line });
  }
  out += src.slice(last);
  return { out, replaced, left, notClasses };
}

/** Runs the codemod over `root`; writes only when `write` is true. Returns the totals and the lists. */
export function run(root, { write, round = false }) {
  const report = { changed: [], replaced: new Map(), left: [], notClasses: [] };
  for (const file of sourceFiles(root)) {
    const path = join(root, file);
    const src = readFileSync(path, 'utf8');
    const r = transform(src, { round });
    for (const x of r.replaced) report.replaced.set(`${x.token} -> ${x.step}`, (report.replaced.get(`${x.token} -> ${x.step}`) ?? 0) + 1);
    report.left.push(...r.left.map((x) => ({ file, ...x })));
    report.notClasses.push(...r.notClasses.map((x) => ({ file, ...x })));
    if (r.out !== src) {
      report.changed.push(file);
      if (write) writeFileSync(path, r.out);
    }
  }
  return report;
}

function main(argv) {
  const flags = new Set(argv.filter((a) => a.startsWith('--')));
  const unknown = [...flags].filter((f) => f !== '--check' && f !== '--list' && f !== '--round');
  const roots = argv.filter((a) => !a.startsWith('--'));
  if (unknown.length > 0 || roots.length > 1) {
    console.error('usage: node scripts/codemods/type-scale.mjs [--round] [--check] [--list] [<repo root>]');
    return 2;
  }
  const root = resolve(roots[0] ?? join(import.meta.dirname, '..', '..'));
  const check = flags.has('--check');
  const report = run(root, { write: !check, round: flags.has('--round') });
  const total = [...report.replaced.values()].reduce((a, b) => a + b, 0);
  console.log(`${check ? 'would replace' : 'replaced'} ${total} classes in ${report.changed.length} files`);
  for (const [k, n] of [...report.replaced].sort(byKey)) console.log(`  ${k}: ${n}`);
  const counts = (list) => [...list.reduce((m, x) => m.set(x.token, (m.get(x.token) ?? 0) + 1), new Map())].sort(byKey).map(([t, n]) => `${t} ${n}`).join(', ');
  console.log(`left ${report.left.length} with no exact step${report.left.length ? ` (${counts(report.left)})` : ''}`);
  console.log(`skipped ${report.notClasses.length} bare "rounded" outside a class string`);
  if (flags.has('--list')) {
    for (const x of report.left) console.log(`left  ${x.file}:${x.line} ${x.token}`);
    for (const x of report.notClasses) console.log(`skip  ${x.file}:${x.line} ${x.token}`);
  }
  return check && report.changed.length > 0 ? 1 : 0;
}

if (import.meta.url === `file://${process.argv[1]}`) process.exitCode = main(process.argv.slice(2));

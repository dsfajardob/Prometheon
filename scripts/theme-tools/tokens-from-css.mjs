#!/usr/bin/env node
/**
 * tokens-from-css: a proposal's css/theme.css custom properties as a draft token table (EPC-025, KIT-05).
 *
 *   node scripts/theme-tools/tokens-from-css.mjs <theme.css> [--map map.json] [--out draft.json] [--contract file]
 *
 * Every custom property becomes a row: its block (shared, light or dark, from a `-light-` or
 * `-dark-` part of its name or from a .dark / prefers-color-scheme block), its kind and role, its
 * value, the value in OKLCH when it is a color, and the contract tokens it suggests. A property
 * named like a contract token's CSS variable maps to that token; otherwise the role table below
 * suggests, and the map file ({ "--color-light-glass": ["color.popover"], "color:tile": [...] })
 * overrides both. `tokens` is the suggested part in the theme.json shape (tokens.<block>.<group>.
 * <key>), each value checked against the contract's bounds; `unset_colors` lists the color tokens
 * no block sets. A draft for the theme's author to finish, not a theme. Plain Node, no dependency.
 */
import { readFileSync } from 'node:fs';
import { fmt, isMain, loadContract, parseArgs, readJson, writeJson } from './icons-from-svg.mjs';

// Colors: any sRGB or OKLCH form to OKLab { L, a, b, alpha }.

const alphaOf = (text) => (text === undefined ? 1 : text.endsWith('%') ? Number.parseFloat(text) / 100 : Number(text));

function fromRgb(r, g, b, alpha) {
  const lin = (c) => ((c /= 255) <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  const [lr, lg, lb] = [lin(r), lin(g), lin(b)];
  const l = Math.cbrt(0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb);
  const m = Math.cbrt(0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb);
  const s = Math.cbrt(0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb);
  return {
    L: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    a: 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    b: 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
    alpha,
  };
}

/** A CSS color (#hex, rgb(), rgba(), oklch(), transparent, black, white) as OKLab, or null. */
export function parseColor(text) {
  const t = ({ black: '#000', white: '#fff' })[text.trim().toLowerCase()] ?? text.trim().toLowerCase();
  if (t === 'transparent') return { L: 0, a: 0, b: 0, alpha: 0 };
  const hex = /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/.exec(t);
  if (hex) {
    const full = hex[1].length <= 4 ? [...hex[1]].map((c) => c + c).join('') : hex[1];
    const v = full.match(/../g).map((x) => Number.parseInt(x, 16));
    return fromRgb(v[0], v[1], v[2], v.length === 4 ? v[3] / 255 : 1);
  }
  const rgb = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)\s*(?:[,/]\s*([\d.]+%?))?\s*\)$/.exec(t);
  if (rgb) return fromRgb(Number(rgb[1]), Number(rgb[2]), Number(rgb[3]), alphaOf(rgb[4]));
  const lch = /^oklch\(\s*([\d.]+%?)\s+([\d.]+)\s+([\d.]+)(?:deg)?\s*(?:\/\s*([\d.]+%?))?\s*\)$/.exec(t);
  if (!lch) return null;
  const L = lch[1].endsWith('%') ? Number.parseFloat(lch[1]) / 100 : Number(lch[1]);
  const [C, H] = [Number(lch[2]), (Number(lch[3]) * Math.PI) / 180];
  return { L, a: C * Math.cos(H), b: C * Math.sin(H), alpha: alphaOf(lch[4]) };
}

/** OKLab as the contract's color text: oklch(L C H) or oklch(L C H / A), four decimals. */
export function oklchText({ L, a, b, alpha }) {
  const C = Math.hypot(a, b);
  const H = C < 2e-4 ? 0 : ((Math.atan2(b, a) * 180) / Math.PI + 360) % 360;
  const parts = `${fmt(L, 4)} ${fmt(C < 2e-4 ? 0 : C, 4)} ${fmt(H, 4)}`;
  return alpha < 1 ? `oklch(${parts} / ${fmt(alpha, 4)})` : `oklch(${parts})`;
}

export const colorDistance = (x, y) => Math.hypot(x.L - y.L, x.a - y.a, x.b - y.b);

// The draft

/** What the role of a proposal token suggests (kind:role ... = group.key ...). An earlier line wins a token. */
const ROLES = Object.fromEntries(
  `color:on-surface = color.foreground color.card-foreground color.popover-foreground color.sidebar-foreground color.canvas-foreground
  color:on-surface-muted = color.muted-foreground
  color:surface = color.background color.canvas color.sidebar
  color:sheet color:solid color:surface-lifted color:panel = color.card color.popover
  color:selected = color.accent color.sidebar-accent
  color:primary-text = color.primary
  color:primary = color.primary color.primary-solid color.ring
  color:on-primary = color.primary-foreground color.primary-solid-foreground
  color:success-text color:success = color.status-success
  color:danger-text color:danger = color.status-error color.destructive
  color:on-danger = color.destructive-foreground
  color:line color:rule color:hairline = color.border
  color:outline = color.border-strong color.input
  color:field = color.field
  color:well = color.muted
  color:grid-dot color:grid-line = color.canvas-dots
  color:terminal = color.term-background
  color:on-terminal = color.term-foreground
  font:body = font.sans
  font:code = font.mono
  font:heading-lg font:headline-lg font:screen-title = font.heading
  font:display font:readout-xl font:number-xl font:headline-xl = font.display
  font:aside font:tape font:note = font.note
  font-weight:body = font-weight.sans-normal
  font-weight:code = font-weight.mono-normal
  spacing:blur = effect.blur-md
  spacing:dock-clearance = shell.dock-clearance
  spacing:rack-width = shell.nav-rail-width
  spacing:menu-height = shell.nav-bar-height
  spacing:command-height = shell.command-line-height`
    .split('\n')
    .flatMap((line) => line.split('=')[0].trim().split(' ').map((role) => [role, line.split('=')[1].trim().split(' ')])),
);
const ROLE_ORDER = Object.keys(ROLES);

/** Every custom property with the selectors and at-rules around it. */
export function cssDeclarations(text) {
  const [out, stack] = [[], []];
  let buffer = '';
  for (const part of text.replace(/\/\*[\s\S]*?\*\//g, '').split(/([{};])/)) {
    if (part === '{') {
      stack.push(buffer.trim());
      buffer = '';
    } else if (part === '}' || part === ';') {
      const m = /^\s*(--[\w-]+)\s*:\s*([\s\S]*?)\s*$/.exec(buffer);
      if (m) out.push({ name: m[1], value: m[2], context: stack.join(' ') });
      buffer = '';
      if (part === '}') stack.pop();
    } else buffer += part;
  }
  return out;
}

function classify({ name, context }) {
  const ctx = context.toLowerCase();
  let block = /\.dark\b|prefers-color-scheme:\s*dark|data-(?:theme|mode)=["']?dark/.test(ctx) ? 'dark' : /\.light\b|prefers-color-scheme:\s*light|data-(?:theme|mode)=["']?light/.test(ctx) ? 'light' : 'shared';
  const m = /^--(color|font-weight|font|text|leading|tracking|radius|spacing|shadow)-(.+)$/.exec(name);
  let [kind, role] = m ? [m[1], m[2]] : ['other', name.slice(2)];
  const mode = /^(light|dark)-(.+)$/.exec(role);
  if (mode) [block, role] = [mode[1], mode[2]];
  return { block, kind, role };
}

/** The value of a token type drafted from a row, or { problem }. */
function draftValue(def, key, row, contract) {
  const bounds = (v) => (Number.isFinite(v) && (def.min === undefined || v >= def.min) && (def.max === undefined || v <= def.max) ? v : { problem: `${row.value} is outside ${def.min} to ${def.max}` });
  if (def.type === 'color') return row.oklch ?? { problem: 'not a color' };
  if (def.type === 'font') {
    const family = row.value.split(',')[0].replace(/["']/g, '').trim();
    if (!new RegExp(contract.value_types['font-family'].pattern).test(family)) return { problem: `font family ${family} breaks the contract pattern` };
    return { local: [family], fallback: key === 'mono' ? 'system-mono' : 'system-sans' };
  }
  if (def.type === 'font-weight') return Number.isInteger(Number(row.value)) ? bounds(Number(row.value)) : { problem: 'not a whole weight' };
  if (['length', 'number', 'time', 'corners'].includes(def.type)) {
    const unit = def.unit ?? (def.type === 'time' ? 'ms' : '');
    const m = /^(-?[\d.]+)([a-z%]*)$/.exec(row.value.trim());
    return m && (m[2] === '' || m[2] === unit) ? bounds(Number(m[1])) : { problem: `${row.value} is not in ${unit || 'plain numbers'}` };
  }
  return { problem: `a ${def.type} is drafted by hand` };
}

export function draftTokens(text, contract, map = {}) {
  const byCss = new Map();
  for (const [group, tokens] of Object.entries(contract.tokens)) for (const [key, def] of Object.entries(tokens)) byCss.set(def.css, `${group}.${key}`);
  const rank = new Map();
  const rows = cssDeclarations(text).map((decl) => {
    const { block, kind, role } = classify(decl);
    const row = { property: decl.name, block, kind, role, value: decl.value };
    const color = parseColor(decl.value);
    if (color) row.oklch = oklchText(color);
    const given = map[decl.name] ?? map[`${kind}:${role}`];
    row.tokens = [given ?? byCss.get(decl.name) ?? ROLES[`${kind}:${role}`] ?? []].flat();
    rank.set(row, given || byCss.has(decl.name) ? -1 : ROLE_ORDER.indexOf(`${kind}:${role}`));
    return row;
  });
  const tokens = { shared: {}, light: {}, dark: {} };
  for (const row of [...rows].sort((x, y) => rank.get(x) - rank.get(y))) {
    for (const name of row.tokens) {
      const [group, key] = [name.slice(0, name.indexOf('.')), name.slice(name.indexOf('.') + 1)];
      const def = contract.tokens[group]?.[key];
      if (!def) row.problem = `${name} is not a contract token`;
      if (!def || tokens[row.block][group]?.[key] !== undefined) continue;
      const value = draftValue(def, key, row, contract);
      if (value?.problem) row.problem = value.problem;
      else (tokens[row.block][group] ??= {})[key] = value;
    }
  }
  for (const block of ['light', 'dark']) {
    for (const [group, values] of Object.entries(tokens[block])) {
      for (const key of Object.keys(values)) if (JSON.stringify(values[key]) === JSON.stringify(tokens.shared[group]?.[key])) delete values[key];
    }
  }
  const unset = Object.keys(contract.tokens.color).filter((key) => !['shared', 'light', 'dark'].some((b) => tokens[b].color?.[key] !== undefined));
  return { tokens, rows, unset_colors: unset };
}

function main() {
  const usage = 'tokens-from-css.mjs <theme.css> [--map map.json] [--out draft.json] [--contract file]';
  const { opts, rest } = parseArgs(process.argv.slice(2), ['map', 'out', 'contract'], usage);
  const draft = draftTokens(readFileSync(rest[0], 'utf8'), loadContract(opts.contract), opts.map ? readJson(opts.map) : {});
  writeJson({ source: rest[0], ...draft }, opts.out);
  const set = ['shared', 'light', 'dark'].map((b) => `${b} ${Object.values(draft.tokens[b]).reduce((n, g) => n + Object.keys(g).length, 0)}`);
  const lines = [`tokens: ${draft.rows.length} properties; suggested ${set.join(', ')}; ${draft.rows.filter((r) => r.tokens.length === 0).length} rows without a token`];
  for (const row of draft.rows.filter((r) => r.problem)) lines.push(`problem ${row.property}: ${row.problem}`);
  lines.push(`color tokens no block sets: ${draft.unset_colors.join(' ')}`);
  process.stderr.write(`${lines.join('\n')}\n`);
}

if (isMain(import.meta.url)) main();

#!/usr/bin/env node
/**
 * The built-in theme pack, `definitions/themes/base/` (EPC-025).
 *
 *   node scripts/sync-builtin-theme.mjs --verify-css
 *
 * Exits 1 when the pack and the stylesheet disagree:
 *   - the pack lacks a token of `definitions/theme-contract.json` in a mode, names a token or a slot
 *     the contract lacks, holds a number outside its bounds or a choice the contract does not list,
 *     or sets a slot away from its default (the full checks of a pack are the daemon's);
 *   - a custom property of `:root` or `.dark` in `packages/canvas/src/styles.css` differs from the
 *     pack's value in that mode (`.dark` is read over `:root`, as the browser reads it), or is neither
 *     a token nor one of the React Flow variables the contract maps to a token.
 * Values are compared by meaning, not by text: numbers by value, shadows layer by layer, font stacks
 * family by family. Tokens that the stylesheet does not declare yet are listed, not refused.
 *
 * Until TOKENS-03 the stylesheet is written by hand and the pack holds the same values (BASE-01);
 * TOKENS-03 makes this script write the stylesheet from the pack. Plain Node, no dependency.
 */
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const ROOT = resolve(import.meta.dirname, '..');
const CONTRACT_PATH = join(ROOT, 'definitions', 'theme-contract.json');
const PACK_DIR = join(ROOT, 'definitions', 'themes', 'base');
const STYLES_PATH = join(ROOT, 'packages', 'canvas', 'src', 'styles.css');
const PACK_ID = 'base';

/** Font roles that are set in font-sans when a pack leaves them out (the contract's `token_groups.font`). */
const FOLLOWS_SANS = new Set(['heading', 'display', 'note']);
/** Custom properties of the stylesheet that are not theme values, and why. */
const NOT_THEME_VALUES = { '--radius': 'read by nothing (a shadcn leftover)' };

const readJson = (path) => JSON.parse(readFileSync(path, 'utf8'));
const isObject = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);

// ---------------------------------------------------------------------------------------------
// Small text helpers
// ---------------------------------------------------------------------------------------------

/** A number written back with at most six decimals and no trailing zeros. */
const fmt = (n) => String(Math.round(n * 1e6) / 1e6 || 0);
const NUMBER = /^-?(?:\d+\.?\d*|\.\d+)$/;

/** Splits on `separator` outside parentheses; whitespace as separator splits on any run of it. */
function splitTop(text, separator) {
  const parts = [];
  let depth = 0;
  let current = '';
  for (const ch of text) {
    if (ch === '(') depth += 1;
    if (ch === ')') depth -= 1;
    const splits = depth === 0 && (separator === ' ' ? /\s/.test(ch) : ch === separator);
    if (splits) {
      if (current.trim() !== '') parts.push(current.trim());
      current = '';
    } else {
      current += ch;
    }
  }
  if (current.trim() !== '') parts.push(current.trim());
  return parts;
}

/** A number with an optional unit, or null. */
function quantity(text) {
  const m = String(text).trim().match(/^(-?(?:\d+\.?\d*|\.\d+))([a-z%]*)$/i);
  return m ? { n: Number(m[1]), unit: m[2].toLowerCase() } : null;
}

// ---------------------------------------------------------------------------------------------
// Canonical forms. Each returns a string that two equal values share, or null for a form this
// script does not read (which counts as a difference).
// ---------------------------------------------------------------------------------------------

/** `from` is 'pack' (theme forms) or 'css' (what the stylesheet holds). */
function canonColor(text, from, varOf) {
  const t = String(text).trim();
  if (t.toLowerCase() === 'transparent') return 'oklch(0 0 0 / 0)';
  let m = t.match(/^oklch\(\s*([^\s/()]+)\s+([^\s/()]+)\s+([^\s/()]+)\s*(?:\/\s*([^\s/()]+)\s*)?\)$/i);
  if (m) {
    const [l, c, h, a] = [m[1], m[2], m[3].replace(/deg$/, ''), m[4] ?? '1'];
    if (![l, c, h, a].every((part) => NUMBER.test(part))) return null;
    const hue = Number(c) === 0 ? 0 : ((Number(h) % 360) + 360) % 360;
    return `oklch(${fmt(Number(l))} ${fmt(Number(c))} ${fmt(hue)} / ${fmt(Number(a))})`;
  }
  if (from === 'pack') {
    m = t.match(/^\{(color|custom)\.([a-z][a-z0-9_-]*)\}\s*(?:\/\s*(\S+))?$/);
    const variable = m ? varOf(m[1], m[2]) : undefined;
    if (!variable || (m[3] !== undefined && !NUMBER.test(m[3]))) return null;
    if (m[3] === undefined) return `var(${variable})`;
    return `color-mix(in oklab, var(${variable}) ${fmt(Number(m[3]) * 100)}%, transparent)`;
  }
  m = t.match(/^var\(\s*(--[a-z0-9-]+)\s*\)$/);
  if (m) return `var(${m[1]})`;
  m = t.match(/^color-mix\(\s*in oklab\s*,\s*var\(\s*(--[a-z0-9-]+)\s*\)\s+([\d.]+)%\s*,\s*transparent\s*\)$/);
  return m ? `color-mix(in oklab, var(${m[1]}) ${fmt(Number(m[2]))}%, transparent)` : null;
}

function canonLength(value, unit) {
  const q = quantity(value);
  if (!q || (q.unit !== '' && q.unit !== unit)) return null;
  return q.n === 0 ? '0' : `${fmt(q.n)}${unit}`;
}

function canonTime(value) {
  const q = quantity(value);
  if (!q || !['', 'ms', 's'].includes(q.unit)) return null;
  return `${fmt(q.unit === 's' ? q.n * 1000 : q.n)}ms`;
}

function canonEasing(text) {
  const t = String(text).trim().toLowerCase();
  const m = t.match(/^(cubic-bezier|steps)\((.*)\)$/);
  if (!m) return /^[a-z-]+$/.test(t) ? t : null;
  const args = m[2].split(',').map((arg) => arg.trim());
  return args.every((arg) => NUMBER.test(arg)) ? `${m[1]}(${args.map((arg) => fmt(Number(arg))).join(',')})` : null;
}

function canonShadowLayers(layers) {
  if (layers.some((layer) => layer === null || layer.color === null)) return null;
  return layers.length === 0 ? 'none' : JSON.stringify(layers);
}

function packShadow(value, varOf) {
  if (!Array.isArray(value)) return null;
  const px = (v) => (v === undefined ? '0' : canonLength(v, 'px'));
  return canonShadowLayers(
    value.map((layer) =>
      isObject(layer)
        ? {
            inset: layer.inset === true,
            lengths: [px(layer.x), px(layer.y), px(layer.blur), px(layer.spread)],
            color: canonColor(layer.color, 'pack', varOf),
          }
        : null,
    ),
  );
}

function cssShadow(text) {
  if (text.trim() === 'none') return 'none';
  return canonShadowLayers(
    splitTop(text, ',').map((layer) => {
      const words = splitTop(layer, ' ');
      const lengths = words.filter((w) => quantity(w) !== null).map((w) => canonLength(w, 'px'));
      const rest = words.filter((w) => w !== 'inset' && quantity(w) === null);
      if (lengths.length < 2 || lengths.length > 4 || rest.length !== 1) return null;
      while (lengths.length < 4) lengths.push('0');
      return { inset: words.includes('inset'), lengths, color: canonColor(rest[0], 'css') };
    }),
  );
}

/** A gradient as CSS text, read back word by word with colors in canonical form. */
function cssGradient(text) {
  const t = text.trim();
  if (t === 'none') return 'none';
  const m = t.match(/^(linear|radial|conic)-gradient\((.*)\)$/s);
  if (!m) return null;
  const args = splitTop(m[2], ',').map((arg) => {
    const words = splitTop(arg, ' ');
    const color = canonColor(words[0], 'css');
    const rest = (color === null ? words : words.slice(1)).map((w) => {
      const q = quantity(w);
      return q ? `${fmt(q.n)}${q.unit}` : w.toLowerCase();
    });
    return [color, ...rest].filter((w) => w !== null).join(' ');
  });
  return `${m[1]}-gradient(${args.join(', ')})`;
}

function packGradient(value, varOf) {
  if (value === 'none') return 'none';
  if (!isObject(value) || !Array.isArray(value.stops)) return null;
  const stops = value.stops.map((stop) => {
    const color = isObject(stop) ? canonColor(stop.color, 'pack', varOf) : null;
    return color === null ? 'invalid' : `${color}${stop.at === undefined ? '' : ` ${stop.at}%`}`;
  });
  const [x, y] = Array.isArray(value.at) ? value.at : [50, 50];
  const head = {
    linear: () => `${value.angle ?? 180}deg`,
    radial: () => {
      const shape = value.shape ?? 'ellipse';
      const size = Array.isArray(value.size) ? ` ${value.size[0]}% ${value.size[1]}%` : '';
      return `${shape}${size} at ${x}% ${y}%`;
    },
    conic: () => `from ${value.angle ?? 0}deg at ${x}% ${y}%`,
  }[value.kind];
  return head ? cssGradient(`${value.kind}-gradient(${[head(), ...stops].join(', ')})`) : null;
}

function packFont(value, role, contract) {
  if (!isObject(value)) return null;
  const fallback = contract.value_types.font.fallbacks[value.fallback];
  if (!fallback) return null;
  const faces = Array.isArray(value.faces) && value.faces.length > 0 ? [`theme-${role}`] : [];
  return [...faces, ...(value.local ?? []), ...fallback].join(',');
}

function cssFont(text) {
  const variable = text.trim().match(/^var\(\s*(--[a-z0-9-]+)\s*\)$/);
  if (variable) return `var(${variable[1]})`;
  return splitTop(text, ',').map((family) => family.replace(/^["']|["']$/g, '')).join(',');
}

/** One length for four equal corners, else the four in order. */
function canonCorners(values, unit) {
  const corners = values.map((v) => canonLength(v, unit));
  return corners.every((c) => c === corners[0]) ? corners[0] : corners.join(' ');
}

/** The canonical form of a token's value as the pack holds it. */
function canonPack(token, group, key, value, contract, varOf) {
  if (value === undefined) return group === 'font' && FOLLOWS_SANS.has(key) ? 'var(--font-sans)' : null;
  switch (token.type) {
    case 'color':
      return canonColor(value, 'pack', varOf);
    case 'length':
      return canonLength(value, token.unit);
    case 'corners':
      return canonCorners(Array.isArray(value) ? value : [value], token.unit);
    case 'time':
      return canonTime(value);
    case 'easing':
      return canonEasing(value);
    case 'shadow':
      return packShadow(value, varOf);
    case 'gradient':
      return packGradient(value, varOf);
    case 'font':
      return packFont(value, key, contract);
    case 'number':
    case 'font-weight':
      return quantity(value)?.unit === '' ? fmt(Number(value)) : null;
    default:
      return JSON.stringify(value);
  }
}

/** The canonical form of a token's value as the stylesheet holds it. */
function canonCss(token, text) {
  switch (token.type) {
    case 'color':
      return canonColor(text, 'css');
    case 'length':
      return canonLength(text, token.unit);
    case 'corners':
      return canonCorners(splitTop(text, ' '), token.unit);
    case 'time':
      return canonTime(text);
    case 'easing':
      return canonEasing(text);
    case 'shadow':
      return cssShadow(text);
    case 'gradient':
      return cssGradient(text);
    case 'font':
      return cssFont(text);
    default:
      return text.trim();
  }
}

// ---------------------------------------------------------------------------------------------
// The checks
// ---------------------------------------------------------------------------------------------

/** The custom properties of the first rule whose selector is exactly `selector`. */
function cssCustomProperties(css, selector) {
  const bare = css.replace(/\/\*[\s\S]*?\*\//g, '');
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const rule = bare.match(new RegExp(`(?:^|\\n)\\s*${escaped}\\s*\\{([^}]*)\\}`));
  const props = new Map();
  for (const declaration of rule ? splitTop(rule[1], ';') : []) {
    const colon = declaration.indexOf(':');
    const name = declaration.slice(0, colon).trim();
    if (colon > 0 && name.startsWith('--')) props.set(name, declaration.slice(colon + 1).trim().replace(/\s+/g, ' '));
  }
  return props;
}

function checkPack(contract, manifest, theme, problems) {
  const expect = (ok, message) => ok || problems.push(message);
  expect(manifest.id === PACK_ID, `manifest: id is ${JSON.stringify(manifest.id)}, not "${PACK_ID}"`);
  expect(manifest.contract === contract.version, `manifest: contract is ${manifest.contract}, not ${contract.version}`);
  expect(JSON.stringify(manifest.modes) === JSON.stringify(contract.modes), 'manifest: modes must be both modes');
  expect(manifest.theme === 'theme.json', 'manifest: theme must be "theme.json"');

  const tokens = isObject(theme.tokens) ? theme.tokens : {};
  for (const [block, groups] of Object.entries(tokens)) {
    if (!contract.token_blocks.blocks.includes(block)) problems.push(`tokens.${block}: not a token block`);
    for (const [group, values] of Object.entries(isObject(groups) ? groups : {})) {
      for (const key of Object.keys(isObject(values) ? values : {})) {
        if (contract.tokens[group]?.[key] === undefined) {
          problems.push(`tokens.${block}.${group}.${key}: not a token of the contract`);
        }
      }
    }
  }
  for (const mode of contract.modes) {
    for (const [group, entries] of Object.entries(contract.tokens)) {
      for (const [key, token] of Object.entries(entries)) {
        const value = packValue(theme, mode, group, key);
        if (value === undefined) {
          if (!(group === 'font' && FOLLOWS_SANS.has(key))) problems.push(`${mode}: the pack lacks ${group}.${key}`);
          continue;
        }
        const n = typeof value === 'number' ? value : quantity(value)?.n;
        if (n !== undefined && (n < (token.min ?? -Infinity) || n > (token.max ?? Infinity))) {
          problems.push(`${mode}: ${group}.${key} = ${value} is outside ${token.min} to ${token.max}`);
        }
        if (token.values && !token.values.includes(value)) {
          problems.push(`${mode}: ${group}.${key} = ${value} is not one of ${token.values.join(', ')}`);
        }
      }
    }
  }
  const slots = isObject(theme.slots) ? theme.slots : {};
  for (const name of Object.keys(slots)) {
    if (contract.slots[name] === undefined) problems.push(`slots.${name}: not a slot of the contract`);
  }
  for (const [name, slot] of Object.entries(contract.slots)) {
    const fallback = slot.values ? slot.values[0] : slot.default;
    if (slots[name] !== fallback) {
      problems.push(`slots.${name} is ${JSON.stringify(slots[name])}, not its default ${JSON.stringify(fallback)}`);
    }
  }
}

/** A token of a mode: the mode's block over `shared`. */
function packValue(theme, mode, group, key) {
  return theme.tokens?.[mode]?.[group]?.[key] ?? theme.tokens?.shared?.[group]?.[key];
}

function verifyCss() {
  const contract = readJson(CONTRACT_PATH);
  const manifest = readJson(join(PACK_DIR, 'prometheon-theme.json'));
  const theme = readJson(join(PACK_DIR, manifest.theme ?? 'theme.json'));
  const css = readFileSync(STYLES_PATH, 'utf8');
  const problems = [];
  checkPack(contract, manifest, theme, problems);

  const byCss = new Map();
  for (const [group, entries] of Object.entries(contract.tokens)) {
    for (const [key, token] of Object.entries(entries)) byCss.set(token.css, { group, key, token });
  }
  const varOf = (group, name) =>
    group === 'color' ? contract.tokens.color[name]?.css : `${contract.custom_tokens.css_prefix}${name}`;
  const root = cssCustomProperties(css, ':root');
  const dark = cssCustomProperties(css, '.dark');
  if (root.size === 0 || dark.size === 0) problems.push('styles.css: no :root or no .dark rule found');
  const modes = { light: root, dark: new Map([...root, ...dark]) };
  const xyflow = contract.graph.colors.xyflow;
  const notes = new Set();
  let compared = 0;

  for (const mode of contract.modes) {
    for (const [name, text] of modes[mode]) {
      if (NOT_THEME_VALUES[name]) {
        notes.add(`${name}: not a theme value, ${NOT_THEME_VALUES[name]}`);
        continue;
      }
      compared += 1;
      if (xyflow[name] !== undefined) {
        const want = `var(${contract.tokens.color[xyflow[name]]?.css})`;
        if (canonColor(text, 'css') !== want) problems.push(`${mode} ${name}: styles.css ${text} · contract ${want}`);
        continue;
      }
      const entry = byCss.get(name);
      if (!entry) {
        problems.push(`${mode} ${name}: in styles.css but not a token of the contract`);
        continue;
      }
      const value = packValue(theme, mode, entry.group, entry.key);
      const fromPack = canonPack(entry.token, entry.group, entry.key, value, contract, varOf);
      const fromCss = canonCss(entry.token, text);
      if (fromPack === null || fromCss === null || fromPack !== fromCss) {
        problems.push(`${mode} ${name}: styles.css ${text} · pack ${JSON.stringify(value)}`);
      }
    }
  }

  const undeclared = [...byCss.keys()].filter((name) => !root.has(name) && !dark.has(name));
  const slotCount = Object.keys(contract.slots).length;
  console.log(`== base pack: ${byCss.size} tokens in ${contract.modes.length} modes, ${slotCount} slots`);
  console.log(`== styles.css: ${root.size} custom properties in :root, ${dark.size} in .dark; ${compared} compared`);
  for (const note of notes) console.log(`   note: ${note}`);
  if (undeclared.length > 0) console.log(`   not in styles.css yet (${undeclared.length}): ${undeclared.join(' ')}`);
  if (problems.length > 0) {
    console.error(`== FAILED: ${problems.length} difference(s)`);
    for (const problem of problems) console.error(`   ${problem}`);
    return 1;
  }
  console.log('== the pack and styles.css agree');
  return 0;
}

const args = process.argv.slice(2);
if (args.length === 1 && args[0] === '--verify-css') {
  process.exit(verifyCss());
}
console.error('usage: node scripts/sync-builtin-theme.mjs --verify-css');
process.exit(2);

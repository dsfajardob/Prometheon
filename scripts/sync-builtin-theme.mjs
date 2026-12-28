#!/usr/bin/env node
/**
 * The built-in theme pack, `definitions/themes/base/` (EPC-025).
 *
 *   node scripts/sync-builtin-theme.mjs --verify-css
 *
 * Exits 1 when the pack and the stylesheet disagree:
 *   - the pack lacks a token of `definitions/theme-contract.json` in a mode, names a token or a slot
 *     the contract lacks, holds a number outside its bounds (a plain number, a corner, a shadow layer,
 *     the alpha of a color) or a choice the contract does not list, or sets a slot away from its
 *     default. The full checks of a pack are the daemon's.
 *   - `packages/canvas/src/styles.css` has more or less than one top-level `:root` rule and one `.dark`
 *     rule after it, or sets a token in any other rule outside the `@theme` blocks (but for the rules
 *     named in SET_ELSEWHERE);
 *   - a token or a React Flow variable of the contract is missing from `:root` or `.dark` in a mode
 *     (`.dark` is read over `:root`, as the browser reads it), unless NO_CSS_YET names it, or a name of
 *     NO_CSS_YET is declared;
 *   - a declared value differs from the pack's value in that mode, or a custom property of either rule
 *     is no token of the contract.
 * Values are compared by meaning, not by text: numbers by value, shadows layer by layer, font stacks
 * family by family. The pack's JSON may give a length or a time as a bare number (the contract's
 * rule); the stylesheet must write the unit, except for a length of 0.
 *
 * Until TOKENS-03 the stylesheet is written by hand and the pack holds the same values (BASE-01);
 * TOKENS-03 makes this script write the stylesheet from the pack and empties NO_CSS_YET.
 * Plain Node, no dependency.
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
/** Tokens that `:root` and `.dark` do not declare yet. Tailwind's theme layer declares `--spacing` and
 *  `--text-xs` to `--text-3xl`; the others have no reader today. */
const NO_CSS_YET = new Set([
  '--canvas-foreground',
  '--canvas-muted-foreground',
  '--avatar-foreground',
  ...['sans', 'mono', 'heading', 'display', 'note'].flatMap((role) => [
    ...['normal', 'medium', 'semibold', 'bold'].map((step) => `--font-${role}-weight-${step}`),
    `--font-${role}-variation`,
    `--font-${role}-tracking`,
  ]),
  '--font-heading-min-px',
  '--font-note-min-px',
  ...['xs', 'sm', 'base', 'lg', 'xl', '2xl', '3xl'].map((step) => `--text-${step}`),
  ...['heading-1', 'heading-2', 'heading-3', 'note'].map((step) => `--text-${step}`),
  '--spacing',
  ...['2xs', 'xs', 'sm', 'md'].map((step) => `--elevation-${step}`),
  '--ease-exit',
  ...['xs', 'sm', 'md'].map((step) => `--blur-${step}`),
  '--saturate-glass',
  '--term-scheme',
]);
/** The rules besides `:root` and `.dark` that may set a token: Compact density's spacing unit. */
const SET_ELSEWHERE = {
  '--spacing': [
    ":root[data-density='compact'] .prometheon-page",
    ":root[data-density='compact'] .prometheon-page :is(.react-flow, .xterm, .rounded-full.size-2, .rounded-full.h-2)",
  ],
};
/** Family names that mean a generic family when bare and a font of that name when quoted. */
const GENERIC_FAMILIES = new Set([
  'serif', 'sans-serif', 'monospace', 'cursive', 'fantasy', 'system-ui', 'ui-serif', 'ui-sans-serif',
  'ui-monospace', 'ui-rounded', 'emoji', 'math', 'fangsong',
]);

const readJson = (path) => JSON.parse(readFileSync(path, 'utf8'));
const isObject = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);

// ---------------------------------------------------------------------------------------------
// Small text helpers
// ---------------------------------------------------------------------------------------------

/** A number written back with at most six decimals and no trailing zeros. */
const fmt = (n) => String(Math.round(n * 1e6) / 1e6 || 0);
const NUMBER = /^-?(?:\d+\.?\d*|\.\d+)$/;

/**
 * The index of the first character of `chars` at brace and parenthesis depth 0, outside quotes,
 * from `start`; -1 when there is none.
 */
function findTop(text, start, chars) {
  let quote = null;
  let braces = 0;
  let parens = 0;
  for (let i = start; i < text.length; i += 1) {
    const ch = text[i];
    if (quote !== null) {
      if (ch === '\\') i += 1;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === '(') parens += 1;
    else if (ch === ')') parens -= 1;
    else if (braces === 0 && parens === 0 && chars.includes(ch)) return i;
    else if (ch === '{') braces += 1;
    else if (ch === '}') braces -= 1;
  }
  return -1;
}

/** Splits on `separator` outside quotes and parentheses; `' '` splits on any run of whitespace. */
function splitTop(text, separator) {
  const parts = [];
  let rest = text;
  for (;;) {
    const at = separator === ' ' ? findTop(rest, 0, ' \t\n\r') : findTop(rest, 0, separator);
    const part = (at < 0 ? rest : rest.slice(0, at)).trim();
    if (part !== '') parts.push(part);
    if (at < 0) return parts;
    rest = rest.slice(at + 1);
  }
}

/** A number with an optional unit, or null. */
function quantity(text) {
  const m = String(text).trim().match(/^(-?(?:\d+\.?\d*|\.\d+))([a-z%]*)$/i);
  return m ? { n: Number(m[1]), unit: m[2].toLowerCase() } : null;
}

// ---------------------------------------------------------------------------------------------
// Canonical forms. Each returns a string that two equal values share, or null for a form this
// script does not read (which counts as a difference). `side` is 'pack' (theme forms) or 'css'.
// ---------------------------------------------------------------------------------------------

function canonColor(text, side, varOf) {
  const t = String(text).trim();
  if (t.toLowerCase() === 'transparent') return 'oklch(0 0 0 / 0)';
  let m = t.match(/^oklch\(\s*([^\s/()]+)\s+([^\s/()]+)\s+([^\s/()]+)\s*(?:\/\s*([^\s/()]+)\s*)?\)$/i);
  if (m) {
    const [l, c, h, a] = [m[1], m[2], m[3].replace(/deg$/, ''), m[4] ?? '1'];
    if (![l, c, h, a].every((part) => NUMBER.test(part))) return null;
    const hue = Number(c) === 0 ? 0 : ((Number(h) % 360) + 360) % 360;
    return `oklch(${fmt(Number(l))} ${fmt(Number(c))} ${fmt(hue)} / ${fmt(Number(a))})`;
  }
  if (side === 'pack') {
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

/** The alpha of a canonical color, or undefined for a plain reference. */
function alphaOf(canonical) {
  const m = canonical?.match(/\/ ([\d.]+)\)$/) ?? canonical?.match(/ ([\d.]+)%, transparent\)$/);
  if (!m) return undefined;
  return canonical.startsWith('oklch') ? Number(m[1]) : Number(m[1]) / 100;
}

/** In the pack a bare number takes the unit; in CSS only 0 may go without it. */
function canonLength(value, unit, side) {
  const q = quantity(value);
  if (!q) return null;
  if (q.n === 0 && (q.unit === '' || q.unit === unit)) return '0';
  return q.unit === unit || (side === 'pack' && q.unit === '') ? `${fmt(q.n)}${unit}` : null;
}

/** In the pack a time is a number of ms, with or without `ms`; in CSS it needs `ms` or `s`. */
function canonTime(value, side) {
  const q = quantity(value);
  if (!q || !(side === 'pack' ? ['', 'ms'] : ['ms', 's']).includes(q.unit)) return null;
  return `${fmt(q.unit === 's' ? q.n * 1000 : q.n)}ms`;
}

/** One length for four equal corners, else the four in order. */
function canonCorners(values, unit, side) {
  const corners = values.map((v) => canonLength(v, unit, side));
  if (corners.includes(null) || ![1, 4].includes(corners.length)) return null;
  return corners.every((c) => c === corners[0]) ? corners[0] : corners.join(' ');
}

/** A number: in CSS it carries the token's `css_unit` unless it is 0; the pack writes it bare. */
function canonNumber(value, token, side) {
  const q = quantity(value);
  const unit = token.css_unit ?? '';
  if (!q || !(q.unit === '' ? side === 'pack' || unit === '' || q.n === 0 : side === 'css' && q.unit === unit)) {
    return null;
  }
  return q.n === 0 ? '0' : `${fmt(q.n)}${unit}`;
}

function canonEasing(text) {
  const t = String(text).trim().toLowerCase();
  const m = t.match(/^(cubic-bezier|steps)\((.*)\)$/);
  if (!m) return /^[a-z-]+$/.test(t) ? t : null;
  const args = m[2].split(',').map((arg) => arg.trim());
  return args.every((arg) => NUMBER.test(arg)) ? `${m[1]}(${args.map((arg) => fmt(Number(arg))).join(',')})` : null;
}

function canonShadowLayers(layers) {
  const unread = (layer) => layer === null || layer.color === null || layer.lengths.includes(null);
  if (layers.some(unread)) return null;
  return layers.length === 0 ? 'none' : JSON.stringify(layers);
}

function packShadow(value, varOf) {
  if (!Array.isArray(value)) return null;
  const px = (v) => (v === undefined ? '0' : canonLength(v, 'px', 'pack'));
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
      const lengths = words.filter((w) => quantity(w) !== null).map((w) => canonLength(w, 'px', 'css'));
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

/** A family name. Quotes change the meaning only of a generic family's name. */
const family = (name, quoted) => (quoted && GENERIC_FAMILIES.has(name.toLowerCase()) ? `"${name}"` : name);

function packFont(value, role, contract) {
  if (!isObject(value)) return null;
  const fallback = contract.value_types.font.fallbacks[value.fallback];
  if (!fallback) return null;
  const faces = Array.isArray(value.faces) && value.faces.length > 0 ? [`theme-${role}`] : [];
  const local = (value.local ?? []).map((name) => family(name, true));
  return [...faces, ...local, ...fallback.map((name) => family(name, false))].join(',');
}

function cssFont(text) {
  const variable = text.trim().match(/^var\(\s*(--[a-z0-9-]+)\s*\)$/);
  if (variable) return `var(${variable[1]})`;
  return splitTop(text, ',')
    .map((name) => {
      const quoted = name.match(/^(["'])(.*)\1$/);
      return quoted ? family(quoted[2], true) : name;
    })
    .join(',');
}

function packAxes(value) {
  if (!isObject(value)) return null;
  const axes = Object.entries(value).map(([axis, n]) => `"${axis}" ${fmt(Number(n))}`);
  return axes.length === 0 ? 'normal' : axes.sort().join(', ');
}

function cssAxes(text) {
  if (text.trim() === 'normal') return 'normal';
  const axes = splitTop(text, ',').map((entry) => entry.match(/^["']([a-z]{4})["']\s+(\S+)$/i));
  if (axes.some((m) => m === null || !NUMBER.test(m[2]))) return null;
  return axes.map((m) => `"${m[1]}" ${fmt(Number(m[2]))}`).sort().join(', ');
}

/** The canonical form of a token's value as the pack holds it. */
function canonPack(token, group, key, value, contract, varOf) {
  if (value === undefined) return group === 'font' && FOLLOWS_SANS.has(key) ? 'var(--font-sans)' : null;
  switch (token.type) {
    case 'color':
      return canonColor(value, 'pack', varOf);
    case 'length':
      return canonLength(value, token.unit, 'pack');
    case 'corners':
      return canonCorners(Array.isArray(value) ? value : [value], token.unit, 'pack');
    case 'time':
      return canonTime(value, 'pack');
    case 'easing':
      return canonEasing(value);
    case 'shadow':
      return packShadow(value, varOf);
    case 'gradient':
      return packGradient(value, varOf);
    case 'font':
      return packFont(value, key, contract);
    case 'font-axes':
      return packAxes(value);
    case 'number':
    case 'font-weight':
      return canonNumber(value, token, 'pack');
    default:
      return typeof value === 'string' ? value : null;
  }
}

/** The canonical form of a token's value as the stylesheet holds it. */
function canonCss(token, text) {
  switch (token.type) {
    case 'color':
      return canonColor(text, 'css');
    case 'length':
      return canonLength(text, token.unit, 'css');
    case 'corners':
      return canonCorners(splitTop(text, ' '), token.unit, 'css');
    case 'time':
      return canonTime(text, 'css');
    case 'easing':
      return canonEasing(text);
    case 'shadow':
      return cssShadow(text);
    case 'gradient':
      return cssGradient(text);
    case 'font':
      return cssFont(text);
    case 'font-axes':
      return cssAxes(text);
    case 'number':
    case 'font-weight':
      return canonNumber(text, token, 'css');
    default:
      return text.trim();
  }
}

// ---------------------------------------------------------------------------------------------
// The stylesheet
// ---------------------------------------------------------------------------------------------

/**
 * Every rule of a stylesheet, in order: its selector (or at-rule prelude), the at-rules around it and
 * its custom properties. Statements such as `@import` are skipped; CSS nesting is refused.
 */
function cssRules(css, problems) {
  const rules = [];
  const walk = (text, within) => {
    let i = 0;
    for (;;) {
      const at = findTop(text, i, '{;');
      if (at < 0) return;
      const prelude = text.slice(i, at).trim().replace(/\s+/g, ' ');
      if (text[at] === ';') {
        i = at + 1;
        continue;
      }
      const close = findTop(text, at + 1, '}');
      if (close < 0) {
        problems.push(`styles.css: the block of "${prelude}" is not closed`);
        return;
      }
      const body = text.slice(at + 1, close);
      if (findTop(body, 0, '{') < 0) rules.push({ prelude, within, props: customProperties(body) });
      else if (prelude.startsWith('@')) walk(body, [...within, prelude]);
      else problems.push(`styles.css: "${prelude}" holds a nested rule, which this script does not read`);
      i = close + 1;
    }
  };
  walk(css.replace(/\/\*[\s\S]*?\*\//g, ''), []);
  return rules;
}

function customProperties(body) {
  const props = new Map();
  for (const declaration of splitTop(body, ';')) {
    const colon = declaration.indexOf(':');
    const name = declaration.slice(0, colon).trim();
    if (colon > 0 && name.startsWith('--')) props.set(name, declaration.slice(colon + 1).trim().replace(/\s+/g, ' '));
  }
  return props;
}

/** The `:root` and `.dark` rules, after checking that no other rule sets a token. */
function tokenRules(rules, isThemeVariable, problems) {
  const top = rules.filter((rule) => rule.within.length === 0);
  const roots = top.filter((rule) => rule.prelude === ':root');
  const darks = top.filter((rule) => rule.prelude === '.dark');
  if (roots.length !== 1) problems.push(`styles.css: ${roots.length} top-level :root rules, not 1`);
  if (darks.length !== 1) problems.push(`styles.css: ${darks.length} top-level .dark rules, not 1`);
  const [root, dark] = [roots[0], darks[0]];
  if (root && dark && rules.indexOf(dark) < rules.indexOf(root)) problems.push('styles.css: .dark comes before :root');
  for (const rule of rules) {
    if (rule === root || rule === dark || [...rule.within, rule.prelude].some((p) => p.startsWith('@theme'))) continue;
    for (const name of rule.props.keys()) {
      const allowed = rule.within.length === 0 && (SET_ELSEWHERE[name] ?? []).includes(rule.prelude);
      if (isThemeVariable(name) && !allowed) {
        problems.push(`styles.css: ${name} is set in "${[...rule.within, rule.prelude].join(' ')}"`);
      }
    }
  }
  return { root: root?.props ?? new Map(), dark: dark?.props ?? new Map() };
}

// ---------------------------------------------------------------------------------------------
// The checks
// ---------------------------------------------------------------------------------------------

/** A token of a mode: the mode's block over `shared`. */
function packValue(theme, mode, group, key) {
  return theme.tokens?.[mode]?.[group]?.[key] ?? theme.tokens?.shared?.[group]?.[key];
}

/** Bounds of a value: plain numbers, corners, the alpha of a color, shadow layers. */
function boundsProblems(token, value, contract, canonical) {
  const problems = [];
  const check = (n, bounds, what) => {
    if (typeof n === 'number' && (n < (bounds.min ?? -Infinity) || n > (bounds.max ?? Infinity))) {
      problems.push(`${what} = ${n} is outside ${bounds.min} to ${bounds.max}`);
    }
  };
  const plain = (v) => (typeof v === 'number' ? v : quantity(v)?.n);
  for (const v of Array.isArray(value) && token.type === 'corners' ? value : [value]) check(plain(v), token, 'value');
  if (token.alpha) check(alphaOf(canonical), token.alpha, 'alpha');
  if (token.type === 'shadow' && Array.isArray(value)) {
    const shadow = contract.value_types.shadow;
    if (value.length > shadow.max_layers) problems.push(`${value.length} layers, more than ${shadow.max_layers}`);
    for (const layer of value.filter(isObject)) {
      for (const field of ['x', 'y', 'blur', 'spread']) check(plain(layer[field]), shadow.layer[field], field);
    }
  }
  if (token.values && !token.values.includes(value)) problems.push(`${value} is not one of ${token.values.join(', ')}`);
  return problems;
}

function checkPack(contract, manifest, theme, varOf, problems) {
  const expect = (ok, message) => ok || problems.push(message);
  expect(manifest.id === PACK_ID, `manifest: id is ${JSON.stringify(manifest.id)}, not "${PACK_ID}"`);
  expect(manifest.contract === contract.version, `manifest: contract is ${manifest.contract}, not ${contract.version}`);
  expect(JSON.stringify(manifest.modes) === JSON.stringify(contract.modes), 'manifest: modes must be both modes');
  expect(manifest.theme === 'theme.json', 'manifest: theme must be "theme.json"');

  for (const [block, groups] of Object.entries(isObject(theme.tokens) ? theme.tokens : {})) {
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
        const canonical = canonPack(token, group, key, value, contract, varOf);
        if (canonical === null) problems.push(`${mode}: ${group}.${key} is not in a form this script reads`);
        for (const problem of boundsProblems(token, value, contract, canonical)) {
          problems.push(`${mode}: ${group}.${key}: ${problem}`);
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

function verifyCss() {
  const contract = readJson(CONTRACT_PATH);
  const manifest = readJson(join(PACK_DIR, 'prometheon-theme.json'));
  const theme = readJson(join(PACK_DIR, manifest.theme ?? 'theme.json'));
  const css = readFileSync(STYLES_PATH, 'utf8');
  const problems = [];
  const varOf = (group, name) =>
    group === 'color' ? contract.tokens.color[name]?.css : `${contract.custom_tokens.css_prefix}${name}`;
  checkPack(contract, manifest, theme, varOf, problems);

  const byCss = new Map();
  for (const [group, entries] of Object.entries(contract.tokens)) {
    for (const [key, token] of Object.entries(entries)) byCss.set(token.css, { group, key, token });
  }
  const xyflow = contract.graph.colors.xyflow;
  const isThemeVariable = (name) => byCss.has(name) || xyflow[name] !== undefined;
  const { root, dark } = tokenRules(cssRules(css, problems), isThemeVariable, problems);
  const modes = { light: root, dark: new Map([...root, ...dark]) };

  for (const name of NO_CSS_YET) {
    if (!byCss.has(name)) problems.push(`NO_CSS_YET names ${name}, which is no token of the contract`);
    else if (root.has(name) || dark.has(name)) problems.push(`styles.css declares ${name} now; take it off NO_CSS_YET`);
  }
  const notes = new Set();
  let compared = 0;
  for (const mode of contract.modes) {
    for (const name of [...byCss.keys(), ...Object.keys(xyflow)]) {
      if (!NO_CSS_YET.has(name) && !modes[mode].has(name)) {
        problems.push(`${mode}: styles.css does not declare ${name}`);
      }
    }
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
      if (fromCss === null) {
        problems.push(`${mode} ${name}: styles.css ${text} is unread (a length or a time needs its unit, but 0)`);
      } else if (fromPack === null || fromPack !== fromCss) {
        problems.push(`${mode} ${name}: styles.css ${text} · pack ${JSON.stringify(value)}`);
      }
    }
  }

  const set = [...byCss.values()].filter(({ group, key }) => packValue(theme, 'light', group, key) !== undefined);
  const slotCount = Object.keys(contract.slots).length;
  console.log(`== base pack: ${set.length} of ${byCss.size} set (the rest follow font-sans), ${slotCount} slots`);
  console.log(`== styles.css: ${root.size} custom properties in :root, ${dark.size} in .dark; ${compared} compared`);
  console.log(`   ${NO_CSS_YET.size} tokens have no CSS yet (NO_CSS_YET)`);
  for (const note of notes) console.log(`   note: ${note}`);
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

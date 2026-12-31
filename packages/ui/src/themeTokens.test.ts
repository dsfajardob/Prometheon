/// <reference types="node" />
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { Value } from '@prometheon/contracts';
import { BUILTIN_THEME_RUNTIME } from './theming';
import { getStoredThemePreference } from './theme';

const PACKAGES = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const ROOT = join(PACKAGES, '..');
const STYLES_CSS = readFileSync(join(PACKAGES, 'canvas', 'src', 'styles.css'), 'utf8');
const THEME_CSS = readFileSync(join(PACKAGES, 'canvas', 'src', 'theme.generated.css'), 'utf8');

const LIGHT_HEADER = ':root, [data-protected="locked"]';
const DARK_HEADER = ':root.dark, :root.dark [data-protected="locked"], .dark[data-theme]';

type Oklch = readonly [number, number, number];

/** The body of the first `<header> {` block in `source`, up to its matching closing brace. */
function blockOf(source: string, header: string): string {
  const start = source.indexOf(`${header} {`);
  if (start < 0) return '';
  let depth = 0;
  for (let i = source.indexOf('{', start); i < source.length; i += 1) {
    if (source[i] === '{') depth += 1;
    else if (source[i] === '}') {
      depth -= 1;
      if (depth === 0) return source.slice(start, i + 1);
    }
  }
  return '';
}

function tokens(selector: string): Map<string, Oklch> {
  const block = blockOf(THEME_CSS, selector);
  const found = new Map<string, Oklch>();
  for (const m of block.matchAll(/--([\w-]+):\s*oklch\(([\d.]+)\s+([\d.]+)\s+([\d.]+)\)\s*;/g)) {
    found.set(m[1] ?? '', [Number(m[2]), Number(m[3]), Number(m[4])]);
  }
  return found;
}

/** Linear sRGB channels (clamped to 0..1) of an opaque OKLCH color (OKLab -> linear sRGB). */
function linearSrgb([l, c, h]: Oklch): Oklch {
  const a = c * Math.cos((h * Math.PI) / 180);
  const b = c * Math.sin((h * Math.PI) / 180);
  const lc = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const mc = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const sc = (l - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const clamp = (v: number): number => Math.min(1, Math.max(0, v));
  return [
    clamp(4.0767416621 * lc - 3.3077115913 * mc + 0.2309699292 * sc),
    clamp(-1.2684380046 * lc + 2.6097574011 * mc - 0.3413193965 * sc),
    clamp(-0.0041960863 * lc - 0.7034186147 * mc + 1.707614701 * sc),
  ];
}

/** WCAG relative luminance of an opaque OKLCH color. */
function luminance(color: Oklch): number {
  const [r, g, b] = linearSrgb(color);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(fg: Oklch, bg: Oklch): number {
  const [hi, lo] = [luminance(fg), luminance(bg)].sort((x, y) => y - x);
  return ((hi ?? 0) + 0.05) / ((lo ?? 0) + 0.05);
}

const TEXT_PAIRS: readonly (readonly [string, string])[] = [
  ['foreground', 'background'],
  ['foreground', 'canvas'],
  ['card-foreground', 'card'],
  ['popover-foreground', 'popover'],
  ['sidebar-foreground', 'sidebar'],
  ['secondary-foreground', 'secondary'],
  ['accent-foreground', 'accent'],
  ['muted-foreground', 'muted'],
  ['muted-foreground', 'background'],
  ['muted-foreground', 'card'],
  ['muted-foreground', 'popover'],
  ['primary-foreground', 'primary'],
  ['primary-solid-foreground', 'primary-solid'],
  ['destructive-foreground', 'destructive'],
  ['primary', 'background'],
];

const SIGNAL_PAIRS: readonly (readonly [string, string])[] = [
  ['status-idle', 'background'],
  ['status-idle', 'card'],
  ['status-idle', 'popover'],
  ['status-running', 'background'],
  ['status-running', 'card'],
  ['status-running', 'popover'],
  ['status-success', 'background'],
  ['status-success', 'card'],
  ['status-success', 'popover'],
  ['status-warning', 'background'],
  ['status-warning', 'card'],
  ['status-warning', 'popover'],
  ['status-error', 'background'],
  ['status-error', 'card'],
  ['status-error', 'popover'],
  ['status-accent', 'background'],
  ['status-accent', 'card'],
  ['status-accent', 'popover'],
  ['ring', 'background'],
  ['ring', 'card'],
  ['ring', 'popover'],
];

/** Every custom property of a block, with its value as written. */
function declarations(source: string, header: string): Map<string, string> {
  const found = new Map<string, string>();
  for (const m of blockOf(source, header).matchAll(/^\s*--([\w-]+):\s*([^;]+);/gm)) {
    found.set(m[1] ?? '', (m[2] ?? '').trim());
  }
  return found;
}

/** OKLCH (with an optional alpha) to 8-bit sRGB, the form xterm is handed. */
function oklchToRgb8(value: string): readonly number[] {
  const m = /^oklch\(([\d.]+) ([\d.]+) ([\d.]+)(?: \/ ([\d.]+))?\)$/.exec(value);
  if (m === null) return [];
  const gamma = (v: number): number => (v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055);
  const rgb = linearSrgb([Number(m[1]), Number(m[2]), Number(m[3])]).map((v) => Math.round(gamma(v) * 255));
  return m[4] === undefined ? rgb : [...rgb, Number(m[4])];
}

const steps = (prefix: string, count: number): string[] => Array.from({ length: count }, (_, i) => `${prefix}${String(i)}`);

/** Shared tokens declared in both light and dark blocks of `theme.generated.css`. */
const SHARED_TOKENS: readonly string[] = [
  'canvas-foreground', 'canvas-muted-foreground', 'avatar-foreground',
  'status-idle-text', 'status-running-text', 'status-success-text', 'status-warning-text', 'status-error-text', 'status-accent-text',
  'font-sans', 'font-mono', 'font-heading', 'font-display', 'font-note',
  'font-heading-min-px', 'font-note-min-px',
  'text-4xs', 'text-3xs', 'text-2xs', 'text-xs', 'text-mid', 'text-sm', 'text-base', 'text-lg', 'text-xl', 'text-2xl', 'text-3xl',
  'text-display-1', 'text-display-2', 'text-display-3', 'text-display-4',
  'text-heading-1', 'text-heading-2', 'text-heading-3', 'text-note',
  'radius-xs', 'radius-sm', 'radius-md', 'radius-lg', 'radius-xl', 'radius-2xl', 'radius-pill',
  'control-height-xs', 'control-height-sm', 'control-height-md', 'control-scale-compact',
  'spacing', 'spacing-compact',
  'elevation-2xs', 'elevation-xs', 'elevation-sm', 'elevation-md',
  'duration-fast', 'duration-slow', 'duration-enter', 'duration-exit',
  'ease-standard', 'ease-emphasized', 'ease-exit',
  'blur-xs', 'blur-sm', 'blur-md', 'saturate-glass',
  'nav-rail-width', 'nav-bar-height', 'dock-clearance', 'command-line-height',
  'term-scheme',
  ...steps('avatar-', 10), 'selection', 'scrollbar', 'port-shadow',
];

/** Mode-varying tokens declared in light and dark blocks of `theme.generated.css`. */
const MODE_TOKENS: readonly string[] = [
  'minimap-mask', 'minimap-node', 'term-background', 'term-foreground', 'term-cursor', 'term-selection', ...steps('term-ansi-', 16),
];

/** Exact set of `@theme reference` tokens Tailwind compiles to run-time `var(...)`. */
const EXPECTED_REFERENCE_TOKENS: readonly string[] = [
  'font-sans', 'font-mono', 'font-heading', 'font-display', 'font-note',
  'text-4xs', 'text-3xs', 'text-2xs', 'text-mid',
  'text-display-1', 'text-display-2', 'text-display-3', 'text-display-4',
  'text-heading-1', 'text-heading-2', 'text-heading-3', 'text-note',
  'radius-xs', 'radius-sm', 'radius-md', 'radius-lg', 'radius-xl', 'radius-2xl', 'radius-pill',
  'ease-standard', 'ease-emphasized', 'ease-exit',
  'shadow-2xs', 'shadow-xs', 'shadow-sm', 'shadow-md',
  'shadow-card', 'shadow-raised', 'shadow-pop', 'shadow-primary',
];

/** xterm 5's own colors for the ANSI slots `buildTerminalPalette` leaves unset (the same in both modes). */
const XTERM_DEFAULT_ANSI: Readonly<Record<number, readonly number[]>> = {
  0: [46, 52, 54], 4: [52, 101, 164], 5: [117, 80, 123], 7: [211, 215, 207],
  8: [85, 87, 83], 12: [114, 159, 207], 13: [173, 127, 168], 15: [238, 238, 236],
};
const XTERM_KEYS: Readonly<Record<string, string>> = {
  background: 'term-background', foreground: 'term-foreground', cursor: 'term-cursor', selection: 'term-selection',
};

function hexToRgb8(value: string): readonly number[] {
  const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})?$/i.exec(value);
  if (m === null) return [];
  const rgb = [Number.parseInt(m[1] ?? '0', 16), Number.parseInt(m[2] ?? '0', 16), Number.parseInt(m[3] ?? '0', 16)];
  if (m[4] === undefined) return rgb;
  return [...rgb, Math.round((Number.parseInt(m[4], 16) / 255) * 100) / 100];
}

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sourceFiles(path);
    return /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) ? [path] : [];
  });
}

describe('theme tokens (SHELL-02, BASE-02)', () => {
  it('keeps base text at >= 7:1 and signals at >= 3:1 on their surfaces in light and dark', () => {
    const light = tokens(LIGHT_HEADER);
    const dark = new Map([...light, ...tokens(DARK_HEADER)]);
    const failures: string[] = [];
    for (const [theme, set] of [['light', light], ['dark', dark]] as const) {
      for (const [fg, bg] of TEXT_PAIRS) {
        const f = set.get(fg);
        const b = set.get(bg);
        expect(f, `${theme} --${fg}`).toBeDefined();
        expect(b, `${theme} --${bg}`).toBeDefined();
        if (f !== undefined && b !== undefined && contrast(f, b) < 7) {
          failures.push(`${theme} text ${fg} on ${bg}: ${contrast(f, b).toFixed(2)} < 7`);
        }
      }
      for (const [fg, bg] of SIGNAL_PAIRS) {
        const f = set.get(fg);
        const b = set.get(bg);
        expect(f, `${theme} --${fg}`).toBeDefined();
        expect(b, `${theme} --${bg}`).toBeDefined();
        if (f !== undefined && b !== undefined && contrast(f, b) < 3) {
          failures.push(`${theme} signal ${fg} on ${bg}: ${contrast(f, b).toFixed(2)} < 3`);
        }
      }
    }
    expect(failures).toEqual([]);
  });

  it('starts light, honours reduced motion in pm-guard, and has no hardcoded colors or transition-all', () => {
    window.localStorage.clear();
    expect(getStoredThemePreference()).toBe('light');
    const html = readFileSync(join(PACKAGES, 'canvas', 'index.html'), 'utf8');
    expect(html).toContain(": 'light';");

    const guard = blockOf(STYLES_CSS, '@layer pm-guard');
    expect(guard).toContain('@media (prefers-reduced-motion: reduce)');
    expect(guard).toContain('animation-duration: 0.01ms !important');
    expect(guard).toContain(":root[data-motion='reduced']");
    expect(guard).toContain("[data-effects='reduced']");
    expect(guard).toContain('backdrop-filter: none !important');
    expect(guard).toContain('-webkit-backdrop-filter: none !important');

    const banned = /(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|transition-all/;
    const hits = ['ui', 'nodes', 'inspectors', 'canvas'].flatMap((pkg) =>
      sourceFiles(join(PACKAGES, pkg, 'src')).flatMap((file) =>
        readFileSync(file, 'utf8')
          .split('\n')
          .filter((line) => banned.test(line))
          .map((line) => `${file}: ${line.trim()}`),
      ),
    );
    expect(hits).toEqual([]);
  });
});

describe('run-time tokens & layered stylesheet (TOKENS-01, TOKENS-03)', () => {
  const root = declarations(THEME_CSS, LIGHT_HEADER);
  const dark = declarations(THEME_CSS, DARK_HEADER);

  it('declares every contract token in theme.generated.css and drops unused --radius', () => {
    expect([...SHARED_TOKENS, ...MODE_TOKENS].filter((name) => !root.has(name))).toEqual([]);
    expect([...SHARED_TOKENS, ...MODE_TOKENS].filter((name) => !dark.has(name))).toEqual([]);
    expect(root.has('radius')).toBe(false);
    expect(dark.has('radius')).toBe(false);
    expect(STYLES_CSS).not.toMatch(/--radius\s*:/);
  });

  it('declares the contract layer order first, imports vendor sheets in vendor, and imports theme.generated.css', () => {
    const firstNonEmpty = STYLES_CSS.split('\n').map((l) => l.trim()).find((l) => l.length > 0);
    expect(firstNonEmpty).toBe('@layer pm-guard, theme, base, components, utilities, vendor, host, pm-pack, pm-raw;');
    expect(STYLES_CSS).toContain('@import "@xyflow/react/dist/style.css" layer(vendor);');
    expect(STYLES_CSS).toContain('@import "@xterm/xterm/css/xterm.css" layer(vendor);');
    expect(STYLES_CSS).toContain('@import "./theme.generated.css";');
  });

  it('keeps @theme reference complete, @theme transition defaults wired, and @theme inline color-only', () => {
    const inline = declarations(STYLES_CSS, '@theme inline');
    expect([...inline.keys()].filter((name) => !name.startsWith('color-') && !name.startsWith('text-color-'))).toEqual([]);
    expect(inline.get('color-canvas-foreground')).toBe('var(--canvas-foreground)');
    expect(inline.get('color-canvas-muted-foreground')).toBe('var(--canvas-muted-foreground)');
    // `text-status-*` sets words in the status text color; `text-status-*-glyph` keeps the status
    // color for drawn marks; `bg-`, `border-` and the rest keep the status color too.
    for (const status of ['idle', 'running', 'success', 'warning', 'error', 'accent']) {
      expect(inline.get(`text-color-status-${status}`)).toBe(`var(--status-${status}-text)`);
      expect(inline.get(`text-color-status-${status}-glyph`)).toBe(`var(--status-${status})`);
      expect(inline.get(`color-status-${status}`)).toBe(`var(--status-${status})`);
      expect(root.get(`status-${status}-text`)).toBe(`var(--status-${status})`);
      expect(dark.get(`status-${status}-text`)).toBe(`var(--status-${status})`);
    }
    expect([...inline.keys()].filter((name) => name.startsWith('text-color-') && !name.startsWith('text-color-status-'))).toEqual([]);

    const reference = declarations(STYLES_CSS, '@theme reference');
    expect([...reference.keys()].sort()).toEqual([...EXPECTED_REFERENCE_TOKENS].sort());
    for (const [name, value] of reference) {
      const expected = name.startsWith('shadow-') ? `var(--elevation-${name.slice('shadow-'.length)})` : root.get(name);
      expect(value, `--${name}`).toBe(expected);
    }

    const plain = declarations(STYLES_CSS, '@theme');
    expect(plain.get('default-transition-duration')).toBe('var(--duration-fast)');
    expect(plain.get('default-transition-timing-function')).toBe('var(--ease-standard)');
    expect(plain.size).toBe(2);

    const scopeDefaults = declarations(
      STYLES_CSS,
      "[data-protected='locked'],\n  [data-protected='guarded'],\n  [data-theme-preview]",
    );
    expect(scopeDefaults.get('default-transition-duration')).toBe('var(--duration-fast)');
    expect(scopeDefaults.get('default-transition-timing-function')).toBe('var(--ease-standard)');
    expect(scopeDefaults.get('default-font-family')).toBe('var(--font-sans)');
    expect(scopeDefaults.get('default-mono-font-family')).toBe('var(--font-mono)');
  });

  it('keeps no color or easing literal (including hex) in any host/base/guard rule of styles.css', () => {
    let rules = STYLES_CSS;
    for (const header of ['@theme reference', '@theme', '@theme inline']) {
      rules = rules.replace(blockOf(rules, header), '');
    }
    expect(rules.match(/oklch\(|cubic-bezier\(|rgba?\(|#[0-9a-fA-F]{3,8}\b/g) ?? []).toEqual([]);
  });

  it('gives the avatar and terminal tokens the values the components use today', () => {
    // IdenticonAvatar paints with the ten avatar tokens themselves, in their order (PARTS-03).
    const avatar = readFileSync(join(PACKAGES, 'ui', 'src', 'IdenticonAvatar.tsx'), 'utf8');
    const start = avatar.indexOf('IDENTICON_PALETTE');
    const palette = avatar.slice(start, avatar.indexOf('];', start));
    expect([...palette.matchAll(/'var\(--([\w-]+)\)'/g)].map((m) => m[1])).toEqual(steps('avatar-', 10));

    const xterm = readFileSync(join(PACKAGES, 'inspectors', 'src', 'XtermLogViewer.tsx'), 'utf8');
    expect(xterm).not.toMatch(/rgba?\(/);

    const recordOf = (v: Value | undefined): Readonly<Record<string, Value>> =>
      typeof v === 'object' && v !== null && !Array.isArray(v) ? v : {};
    const terminalColors = recordOf(BUILTIN_THEME_RUNTIME.terminal?.['colors']);
    for (const [mode, set] of [['light', root], ['dark', new Map([...root, ...dark])]] as const) {
      const modeColors = recordOf(terminalColors[mode]);
      for (const [key, token] of Object.entries(XTERM_KEYS)) {
        const hex = typeof modeColors[key] === 'string' ? modeColors[key] : '';
        expect(hexToRgb8(hex), `${mode} --${token}`).toEqual(oklchToRgb8(set.get(token) ?? ''));
      }
      const ansi = Array.isArray(modeColors['ansi']) ? modeColors['ansi'] : [];
      for (let slot = 0; slot < 16; slot += 1) {
        const entry = ansi[slot];
        const hex = typeof entry === 'string' ? entry : '';
        expect(hexToRgb8(hex), `${mode} --term-ansi-${String(slot)}`).toEqual(oklchToRgb8(set.get(`term-ansi-${String(slot)}`) ?? ''));
      }
      for (const [slot, rgb] of Object.entries(XTERM_DEFAULT_ANSI)) {
        expect(oklchToRgb8(set.get(`term-ansi-${slot}`) ?? ''), `${mode} --term-ansi-${slot}`).toEqual(rgb);
      }
    }
  });

  it('exports BUILTIN_THEME_RUNTIME matching the compiled default.runtime.json golden', () => {
    const golden: unknown = JSON.parse(
      readFileSync(join(ROOT, 'tests', 'fixtures', 'compiled-themes', 'default.runtime.json'), 'utf8'),
    );
    expect(BUILTIN_THEME_RUNTIME).toEqual(golden);
  });
});

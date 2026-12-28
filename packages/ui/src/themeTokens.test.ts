/// <reference types="node" />
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { getStoredThemePreference } from './theme';

const PACKAGES = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const CSS = readFileSync(join(PACKAGES, 'canvas', 'src', 'styles.css'), 'utf8');

type Oklch = readonly [number, number, number];

function tokens(selector: string): Map<string, Oklch> {
  const start = CSS.indexOf(`${selector} {`);
  const block = CSS.slice(start, CSS.indexOf('\n}', start));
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

/** The body of the first `<header> {` block, up to its closing brace at the start of a line. */
function blockOf(header: string): string {
  const start = CSS.indexOf(`${header} {`);
  return start < 0 ? '' : CSS.slice(start, CSS.indexOf('\n}', start));
}

/** Every custom property of a block, with its value as written. */
function declarations(header: string): Map<string, string> {
  const found = new Map<string, string>();
  for (const m of blockOf(header).matchAll(/^\s*--([\w-]+):\s*([^;]+);/gm)) found.set(m[1] ?? '', (m[2] ?? '').trim());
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

/** Tokens added by TOKENS-01. One value for both modes: they live in `:root` only. */
const SHARED_TOKENS: readonly string[] = [
  'font-sans', 'font-mono', 'font-heading', 'font-display', 'font-note',
  'text-4xs', 'text-3xs', 'text-2xs', 'text-mid', 'text-display-1', 'text-display-2', 'text-display-3', 'text-display-4',
  'radius-xs', 'radius-sm', 'radius-md', 'radius-lg', 'radius-xl', 'radius-2xl', 'radius-pill',
  'control-height-xs', 'control-height-sm', 'control-height-md', 'spacing-compact',
  'duration-fast', 'duration-slow', 'duration-enter', 'duration-exit', 'ease-standard', 'ease-emphasized',
  'nav-rail-width', 'nav-bar-height', 'dock-clearance', 'command-line-height',
  ...steps('avatar-', 10), 'selection', 'scrollbar', 'port-shadow',
];
/** Tokens added by TOKENS-01 with a value per mode: in `:root` and in `.dark`. */
const MODE_TOKENS: readonly string[] = [
  'minimap-mask', 'minimap-node', 'term-background', 'term-foreground', 'term-cursor', 'term-selection', ...steps('term-ansi-', 16),
];
/** xterm 5's own colors for the ANSI slots `buildTerminalPalette` leaves unset (the same in both modes). */
const XTERM_DEFAULT_ANSI: Readonly<Record<number, readonly number[]>> = {
  0: [46, 52, 54], 4: [52, 101, 164], 5: [117, 80, 123], 7: [211, 215, 207],
  8: [85, 87, 83], 12: [114, 159, 207], 13: [173, 127, 168], 15: [238, 238, 236],
};
const XTERM_KEYS: Readonly<Record<string, string>> = {
  background: 'term-background', foreground: 'term-foreground', cursor: 'term-cursor', selectionBackground: 'term-selection',
  red: 'term-ansi-1', green: 'term-ansi-2', yellow: 'term-ansi-3', cyan: 'term-ansi-6',
  brightRed: 'term-ansi-9', brightGreen: 'term-ansi-10', brightYellow: 'term-ansi-11', brightCyan: 'term-ansi-14',
};

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sourceFiles(path);
    return /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) ? [path] : [];
  });
}

describe('theme tokens (SHELL-02)', () => {
  it('keeps text at >= 4.5:1 on its surface in light (:root) and dark (.dark)', () => {
    const light = tokens(':root');
    const dark = new Map([...light, ...tokens('.dark')]);
    const failures: string[] = [];
    for (const [theme, set] of [['light', light], ['dark', dark]] as const) {
      for (const [fg, bg] of TEXT_PAIRS) {
        const f = set.get(fg);
        const b = set.get(bg);
        expect(f, `${theme} --${fg}`).toBeDefined();
        expect(b, `${theme} --${bg}`).toBeDefined();
        if (f !== undefined && b !== undefined && contrast(f, b) < 4.5) {
          failures.push(`${theme} ${fg} on ${bg}: ${contrast(f, b).toFixed(2)}`);
        }
      }
    }
    expect(failures).toEqual([]);
  });

  it('starts light, honours reduced motion, and has no hardcoded colors or transition-all', () => {
    window.localStorage.clear();
    expect(getStoredThemePreference()).toBe('light');
    const html = readFileSync(join(PACKAGES, 'canvas', 'index.html'), 'utf8');
    expect(html).toContain(": 'light';");

    const reduced = CSS.slice(CSS.indexOf('@media (prefers-reduced-motion: reduce)'));
    expect(reduced.length).toBeLessThan(CSS.length);
    expect(reduced.slice(0, 300)).toContain('animation-duration: 0.01ms');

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

describe('run-time tokens (TOKENS-01)', () => {
  const root = declarations(':root');
  const dark = declarations('.dark');

  it('declares every new token in :root, and the per-mode ones in .dark too', () => {
    expect([...SHARED_TOKENS, ...MODE_TOKENS].filter((name) => !root.has(name))).toEqual([]);
    expect(MODE_TOKENS.filter((name) => !dark.has(name))).toEqual([]);
  });

  it('leaves only color mappings in @theme inline, and names the rest for Tailwind with the :root values', () => {
    expect([...declarations('@theme inline').keys()].filter((name) => !name.startsWith('color-'))).toEqual([]);
    const reference = declarations('@theme reference');
    expect(reference.size).toBeGreaterThan(0);
    for (const [name, value] of reference) {
      const expected = name.startsWith('shadow-') ? `var(--elevation-${name.slice('shadow-'.length)})` : root.get(name);
      expect(value, `--${name}`).toBe(expected);
    }
  });

  it('keeps no color or easing literal in a rule: every one is a token', () => {
    let rules = CSS;
    for (const header of [':root', '.dark', '@theme reference', '@theme', '@theme inline']) rules = rules.replace(blockOf(header), '');
    expect(rules.match(/oklch\(|cubic-bezier\(|rgba?\(/g) ?? []).toEqual([]);
  });

  it('gives the avatar and terminal tokens the values the components use today', () => {
    // IdenticonAvatar paints with the ten avatar tokens themselves, in their order (PARTS-03).
    const avatar = readFileSync(join(PACKAGES, 'ui', 'src', 'IdenticonAvatar.tsx'), 'utf8');
    const start = avatar.indexOf('IDENTICON_PALETTE');
    const palette = avatar.slice(start, avatar.indexOf('];', start));
    expect([...palette.matchAll(/'var\(--([\w-]+)\)'/g)].map((m) => m[1])).toEqual(steps('avatar-', 10));

    const xterm = readFileSync(join(PACKAGES, 'inspectors', 'src', 'XtermLogViewer.tsx'), 'utf8');
    for (const [mode, set] of [['light', root], ['dark', new Map([...root, ...dark])]] as const) {
      const section = xterm.slice(xterm.indexOf(`case '${mode}':`), xterm.indexOf('};', xterm.indexOf(`case '${mode}':`)));
      const given = new Map<string, readonly number[]>();
      for (const m of section.matchAll(/(\w+): 'rgba?\(([\d., ]+)\)'/g)) given.set(m[1] ?? '', (m[2] ?? '').split(',').map(Number));
      for (const [key, token] of Object.entries(XTERM_KEYS)) {
        expect(oklchToRgb8(set.get(token) ?? ''), `${mode} --${token}`).toEqual(given.get(key));
      }
      for (const [slot, rgb] of Object.entries(XTERM_DEFAULT_ANSI)) {
        expect(oklchToRgb8(set.get(`term-ansi-${slot}`) ?? ''), `${mode} --term-ansi-${slot}`).toEqual(rgb);
      }
    }
  });
});

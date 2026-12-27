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

/** WCAG relative luminance of an opaque OKLCH color (OKLab -> linear sRGB). */
function luminance([l, c, h]: Oklch): number {
  const a = c * Math.cos((h * Math.PI) / 180);
  const b = c * Math.sin((h * Math.PI) / 180);
  const lc = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const mc = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const sc = (l - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const clamp = (v: number): number => Math.min(1, Math.max(0, v));
  const r = clamp(4.0767416621 * lc - 3.3077115913 * mc + 0.2309699292 * sc);
  const g = clamp(-1.2684380046 * lc + 2.6097574011 * mc - 0.3413193965 * sc);
  const bl = clamp(-0.0041960863 * lc - 0.7034186147 * mc + 1.707614701 * sc);
  return 0.2126 * r + 0.7152 * g + 0.0722 * bl;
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

/// <reference types="node" />
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cleanup, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import {
  THEME_PART_KINDS, THEME_PART_NAMES, THEME_PART_SIZES, THEME_PART_STATES,
  THEME_PART_STATUSES, THEME_PART_TONES, THEME_PART_VARIANTS,
} from '@prometheon/contracts';
import type { CompiledThemePack } from '@prometheon/contracts';
import { clearActiveThemePack, getActiveThemePack } from '@prometheon/ui';
import { ThemeSpecimen, getSpecimenEntries } from './ThemeSpecimen';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..');

function collectUiPrimitiveParts(): ReadonlySet<string> {
  const parts = new Set<string>();
  const stack = [join(ROOT, 'packages', 'ui', 'src')];
  while (stack.length > 0) {
    const dir = stack.pop();
    if (dir === undefined) break;
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        stack.push(full);
      } else if (/\.(ts|tsx)$/.test(entry.name) && !entry.name.includes('.test.') && !full.endsWith('theming/part.ts')) {
        const src = readFileSync(full, 'utf8');
        for (const m of src.matchAll(/\bpart\(\s*'([a-z0-9-]+)'/g)) {
          const name = m[1];
          if (name !== undefined) parts.add(name);
        }
      }
    }
  }
  // `PopoverSurface` tags `popover` and `menu` dynamically via `part(surface, ...)`.
  parts.add('popover');
  parts.add('menu');
  return parts;
}

function listed(map: object, key: string): readonly string[] {
  const value: unknown = Reflect.get(map, key);
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string') : [];
}

function makePack(overrides?: Partial<CompiledThemePack>): CompiledThemePack {
  return {
    id: 'specimen-custom',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'hash-1',
    stylesheet: '[data-theme-preview="specimen-custom"] [data-part="button"] { letter-spacing: 0.02em; }',
    preload_fonts: [],
    runtime: {
      slots: {},
      graph: {
        edges: {
          handoff: { color: 'var(--status-accent)', width: 3, dash: [4, 2] },
        },
      },
      terminal: {
        font_size: 14,
        line_height: 1.5,
        colors: {
          light: { background: 'var(--card)', foreground: 'var(--foreground)', scheme: 'dark' },
          dark: { background: 'var(--canvas)', foreground: 'var(--canvas-foreground)', scheme: 'dark' },
        },
      },
    },
    assets: [],
    ...overrides,
  };
}

afterEach(() => {
  cleanup();
  clearActiveThemePack();
});

describe('ThemeSpecimen registry and coverage', () => {
  it('discovers specimen entries via import.meta.glob with unique ids and valid contract parts', () => {
    const entries = getSpecimenEntries();
    expect(entries.length).toBeGreaterThanOrEqual(6);
    const validParts = new Set<string>(THEME_PART_NAMES);
    const seenIds = new Set<string>();
    for (const entry of entries) {
      expect(seenIds.has(entry.id), `duplicate specimen id ${entry.id}`).toBe(false);
      seenIds.add(entry.id);
      expect(entry.parts.length, `entry ${entry.id} has no parts`).toBeGreaterThan(0);
      for (const p of entry.parts) {
        expect(validParts.has(p), `entry ${entry.id} references unknown part ${p}`).toBe(true);
      }
    }
  });

  it('covers every contract part in THEME_PART_NAMES including @prometheon/ui primitives and command-line', () => {
    const covered = new Set<string>(getSpecimenEntries().flatMap((e) => e.parts));
    const uiParts = collectUiPrimitiveParts();
    const missingUi = [...uiParts].filter((p) => !covered.has(p)).sort();
    expect(missingUi, `missing specimen entries for @prometheon/ui parts: ${missingUi.join(', ')}`).toEqual([]);
    const missingContract = [...THEME_PART_NAMES].filter((p) => !covered.has(p)).sort();
    expect(missingContract, `missing specimen entries for contract parts: ${missingContract.join(', ')}`).toEqual([]);
  });

  it('contains zero hardcoded colors, palette utilities, dark: or transition-all in specimen sources', () => {
    const settingsDir = join(ROOT, 'packages', 'canvas', 'src', 'settings');
    const files = [
      join(settingsDir, 'ThemeSpecimen.tsx'),
      ...readdirSync(join(settingsDir, 'specimen'))
        .filter((f) => f.endsWith('.tsx'))
        .map((f) => join(settingsDir, 'specimen', f)),
    ];
    const forbidden = /(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|transition-all|\bdark:|\boklch\(|\brgba?\(/;
    for (const file of files) {
      const content = readFileSync(file, 'utf8');
      expect(content, `forbidden token literal in ${file}`).not.toMatch(forbidden);
    }
  });
});

describe('ThemeSpecimen rendering', () => {
  it('renders light and dark panes inside ThemePreviewProvider with every registered part and valid facets', () => {
    render(<ThemeSpecimen pack={null} />);
    const lightPane = screen.getByTestId('theme-specimen-light');
    const darkPane = screen.getByTestId('theme-specimen-dark');
    expect(lightPane.getAttribute('data-theme')).toBe('light');
    expect(darkPane.getAttribute('data-theme')).toBe('dark');
    expect(darkPane.classList.contains('dark')).toBe(true);

    const declared = new Set<string>(getSpecimenEntries().flatMap((e) => e.parts));
    for (const pane of [lightPane, darkPane]) {
      const tagged = [...pane.querySelectorAll('[data-part]')];
      const renderedParts = new Set(tagged.map((el) => el.getAttribute('data-part')));
      const missingDom = [...declared].filter((p) => !renderedParts.has(p));
      expect(missingDom, `missing DOM elements for parts: ${missingDom.join(', ')}`).toEqual([]);

      for (const el of tagged) {
        const name = el.getAttribute('data-part');
        if (name === null) throw new Error('missing data-part');
        const variant = el.getAttribute('data-variant');
        const size = el.getAttribute('data-size');
        const tone = el.getAttribute('data-tone');
        const kind = el.getAttribute('data-kind');
        const state = el.getAttribute('data-state');
        const status = el.getAttribute('data-status');
        if (variant !== null) expect(listed(THEME_PART_VARIANTS, name), `${name} variant=${variant}`).toContain(variant);
        if (size !== null) expect(listed(THEME_PART_SIZES, name), `${name} size=${size}`).toContain(size);
        if (tone !== null) expect(listed(THEME_PART_TONES, name), `${name} tone=${tone}`).toContain(tone);
        if (kind !== null) expect(listed(THEME_PART_KINDS, name), `${name} kind=${kind}`).toContain(kind);
        if (status !== null) expect(listed(THEME_PART_STATUSES, name), `${name} status=${status}`).toContain(status);
        for (const s of state?.split(' ').filter((v) => v.length > 0) ?? []) {
          expect(listed(THEME_PART_STATES, name), `${name} state=${s}`).toContain(s);
        }
      }
    }
  });

  it('renders every button variant/size, node-card variant, edge kind, and terminal sample', () => {
    render(<ThemeSpecimen pack={null} mode="light" />);
    const pane = screen.getByTestId('theme-specimen-light');

    const btnVariants = new Set([...pane.querySelectorAll('[data-part="button"]')].map((e) => e.getAttribute('data-variant')));
    for (const v of THEME_PART_VARIANTS.button) expect(btnVariants.has(v)).toBe(true);

    const btnSizes = new Set([...pane.querySelectorAll('[data-part="button"]')].map((e) => e.getAttribute('data-size')));
    for (const s of THEME_PART_SIZES.button) expect(btnSizes.has(s)).toBe(true);

    const cardVariants = new Set([...pane.querySelectorAll('[data-part="node-card"]')].map((e) => e.getAttribute('data-variant')));
    for (const v of THEME_PART_VARIANTS['node-card']) expect(cardVariants.has(v)).toBe(true);

    const edgeKinds = new Set([...pane.querySelectorAll('[data-part="edge-label"]')].map((e) => e.getAttribute('data-kind')));
    for (const k of THEME_PART_KINDS['edge-label']) expect(edgeKinds.has(k)).toBe(true);

    const term = pane.querySelector('[data-part="terminal"]');
    expect(term).not.toBeNull();
    expect(term?.textContent).toContain('Build finished in 2.4 s');
  });

  it('applies a custom compiled pack inside ThemePreviewProvider without changing the global active pack', () => {
    const pack = makePack();
    render(<ThemeSpecimen pack={pack} />);
    expect(getActiveThemePack()).toBeNull();
    const lightPane = screen.getByTestId('theme-specimen-light');
    expect(lightPane.getAttribute('data-theme-preview')).toBe('specimen-custom');

    const styleEl = document.head.querySelector('style[data-theme-preview-style="specimen-custom"]');
    expect(styleEl).not.toBeNull();

    // Terminal follows `scheme: 'dark'` from pack runtime even inside the light pane.
    const term = lightPane.querySelector<HTMLElement>('[data-part="terminal"]');
    expect(term?.style.fontSize).toBe('14px');
    expect(term?.style.backgroundColor).toBe('var(--canvas)');

    // Custom edge paint reflects on the SVG line for `handoff`.
    const graphGroup = within(lightPane).getByTestId('specimen-group-graph');
    const handoffLine = graphGroup.querySelector('svg line[stroke="var(--status-accent)"][stroke-width="3"]');
    expect(handoffLine).not.toBeNull();
    expect(handoffLine?.getAttribute('stroke-dasharray')).toBe('4 2');
  });

  it('renders only the single forced mode for a one-mode pack', () => {
    const darkOnly = makePack({ id: 'dark-only', modes: ['dark'] });
    render(<ThemeSpecimen pack={darkOnly} />);
    expect(screen.queryByTestId('theme-specimen-light')).toBeNull();
    const darkPane = screen.getByTestId('theme-specimen-dark');
    expect(darkPane.getAttribute('data-theme')).toBe('dark');
    expect(darkPane.getAttribute('data-theme-preview')).toBe('dark-only');
  });
});

/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  THEME_ANNOTATION_ANCHORS,
  THEME_GUARDED_SLOTS,
  THEME_SLOT_DEFAULTS,
  THEME_SLOT_NAMES,
} from '@prometheon/contracts';
import type { CompiledThemePack, ThemeSlotName } from '@prometheon/contracts';
import { THEME_STORAGE_KEY, ThemeToggle, setThemePreference, useTheme } from '../theme';
import {
  ACTIVE_THEME_STYLE_ID,
  BUILTIN_THEME_RUNTIME,
  Protected,
  ThemePreviewProvider,
  clearActiveThemePack,
  getActiveThemePack,
  getEffectsLevel,
  getThemeRuntime,
  resolveEffectsLevel,
  resolveThemeRuntime,
  setActiveThemePack,
  setEffectsLevel,
  setThemeAssetResolver,
  subscribeThemeRuntime,
  syncEffectsLevelFromDocument,
  useEffectsLevel,
  useThemeAssetUrl,
  useThemeRuntime,
  useThemeSlot,
  useThemeVoice,
} from './index';
import type { ThemeAssetResolver, ThemeEffectsLevel } from './index';

function makePack(overrides?: Partial<CompiledThemePack>): CompiledThemePack {
  return {
    id: 'kiln',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_kiln_1',
    stylesheet:
      '@layer pm-pack { :root[data-theme-pack="kiln"] { --primary: oklch(0.7 0.2 35); background: url("/api/themes/kiln/assets/smoke.webp"); } }',
    assets: [
      {
        id: 'smoke',
        hash: 'h_smoke',
        media_type: 'image/webp',
        path: '/api/themes/kiln/assets/smoke.webp',
      },
      {
        id: 'frame_card_light',
        hash: 'h_frame',
        media_type: 'image/svg+xml',
        path: '/api/themes/kiln/assets/frame_card_light.svg',
        generated: true,
      },
    ],
    runtime: {
      slots: {
        'nav.model': 'dock',
        'hud.position': 'top',
        'tiles.columns': 4,
        'glass.max': 4,
        'voice.hero': 'sentence',
        'voice.output': 'sentence',
        'question.layout': 'spotlight',
      },
      annotations: ['home.live', 'quota.lowest'],
      graph: {
        background: { pattern: 'transparent' },
        ports: { shape: 'socket' },
        edges: {
          all: {
            color: 'var(--primary)',
            path: 'bezier',
            running: { dash: [] },
          },
          handoff: { width: 3 },
        },
      },
      terminal: {
        cursor: 'bar',
        blink: true,
        font_size: 13,
        colors: {
          dark: { background: 'var(--term-background)', scheme: 'dark' },
        },
      },
      art: {
        'backdrop.app': { image: 'smoke', fit: 'cover', drift: 'slow' },
      },
      sounds: {
        notify: 'chime',
      },
      icons: {
        nav: { grid: 24, style: 'stroke', stroke_width: 1.5, icons: { home: ['M3 12L12 3L21 12'] } },
      },
    },
    ...overrides,
  };
}

function makePreviewPack(overrides?: Partial<CompiledThemePack>): CompiledThemePack {
  return makePack({
    id: 'galley',
    version: '0.2.0',
    compiled_hash: 'h_galley_1',
    stylesheet:
      '@layer pm-pack { [data-theme-preview="galley"] { --primary: oklch(0.6 0.2 25); } }',
    assets: [
      {
        id: 'paper',
        hash: 'h_paper',
        media_type: 'image/png',
        path: 'data:image/png;base64,iVBORw0KGgo=',
      },
      {
        id: 'mark_ring',
        hash: 'h_ring',
        media_type: 'image/svg+xml',
        path: 'data:image/svg+xml;base64,PHN2Zy8+',
        generated: true,
      },
    ],
    runtime: {
      slots: {
        'nav.model': 'topbar',
        'voice.hero': 'count-sentence',
        'meter.quota': 'numeral',
      },
    },
    ...overrides,
  });
}

beforeEach(() => {
  clearActiveThemePack();
  setThemeAssetResolver(null);
  setThemePreference('light');
  delete document.documentElement.dataset['effects'];
  syncEffectsLevelFromDocument();
});

afterEach(() => {
  cleanup();
  clearActiveThemePack();
  setThemeAssetResolver(null);
  setThemePreference('light');
  delete document.documentElement.dataset['effects'];
  syncEffectsLevelFromDocument();
  vi.restoreAllMocks();
});

describe('theme runtime store: built-in defaults and document application', () => {
  it('returns built-in defaults for runtime, slots, voice, effects and assets when no pack is active', () => {
    function Probe(): ReactElement {
      const runtime = useThemeRuntime();
      const nav = useThemeSlot('nav.model');
      const cols = useThemeSlot('tiles.columns');
      const voice = useThemeVoice();
      const effects = useEffectsLevel();
      const smoke = useThemeAssetUrl('smoke');
      return (
        <div
          data-testid="probe"
          data-builtin={String(runtime.isBuiltin)}
          data-pack-id={runtime.packId ?? 'none'}
          data-nav={nav}
          data-cols={String(cols)}
          data-voice={`${voice.hero}:${voice.output}`}
          data-effects={effects}
          data-smoke={smoke ?? 'none'}
          data-anchors={String(runtime.annotations.length)}
        />
      );
    }

    render(<Probe />);
    const probe = screen.getByTestId('probe');
    expect(probe.getAttribute('data-builtin')).toBe('true');
    expect(probe.getAttribute('data-pack-id')).toBe('none');
    expect(probe.getAttribute('data-nav')).toBe(THEME_SLOT_DEFAULTS['nav.model']);
    expect(probe.getAttribute('data-cols')).toBe(String(THEME_SLOT_DEFAULTS['tiles.columns']));
    expect(probe.getAttribute('data-voice')).toBe('count:label');
    expect(probe.getAttribute('data-effects')).toBe('full');
    expect(probe.getAttribute('data-smoke')).toBe('none');
    expect(probe.getAttribute('data-anchors')).toBe(String(THEME_ANNOTATION_ANCHORS.length));
    expect(document.documentElement.hasAttribute('data-theme-pack')).toBe(false);
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).toBeNull();
    expect(getThemeRuntime().terminal['cursor']).toBe(BUILTIN_THEME_RUNTIME.terminal?.['cursor']);
  });

  it('puts data-theme-pack and the compiled stylesheet on the page, updates hooks, and removes both on clear', () => {
    const listener = vi.fn<() => void>();
    const unsubscribe = subscribeThemeRuntime(listener);

    function Probe(): ReactElement {
      const runtime = useThemeRuntime();
      const nav = useThemeSlot('nav.model');
      const hud = useThemeSlot('hud.position');
      const card = useThemeSlot('node.card');
      const voice = useThemeVoice();
      return (
        <div
          data-testid="probe"
          data-pack={runtime.packId ?? 'base'}
          data-nav={nav}
          data-hud={hud}
          data-card={card}
          data-voice={`${voice.hero}:${voice.output}`}
        />
      );
    }

    render(<Probe />);
    const pack = makePack();
    act(() => {
      setActiveThemePack(pack);
    });

    expect(getActiveThemePack()).toBe(pack);
    expect(document.documentElement.getAttribute('data-theme-pack')).toBe('kiln');
    const style = document.getElementById(ACTIVE_THEME_STYLE_ID);
    expect(style?.tagName).toBe('STYLE');
    expect(style?.getAttribute('data-theme-pack')).toBe('kiln');
    expect(style?.textContent).toBe(pack.stylesheet);
    expect(listener).toHaveBeenCalledTimes(1);

    const probe = screen.getByTestId('probe');
    expect(probe.getAttribute('data-pack')).toBe('kiln');
    expect(probe.getAttribute('data-nav')).toBe('dock');
    expect(probe.getAttribute('data-hud')).toBe('top');
    // Unset slot keeps the built-in default.
    expect(probe.getAttribute('data-card')).toBe('standard');
    expect(probe.getAttribute('data-voice')).toBe('sentence:sentence');

    // Reuses the existing style element when switching packs (e.g. after first-paint boot script).
    const nextPack = makePack({ id: 'ink', compiled_hash: 'h_ink', stylesheet: '@layer pm-pack {}' });
    act(() => {
      setActiveThemePack(nextPack);
    });
    expect(document.querySelectorAll(`#${ACTIVE_THEME_STYLE_ID}`)).toHaveLength(1);
    expect(document.documentElement.getAttribute('data-theme-pack')).toBe('ink');
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)?.textContent).toBe('@layer pm-pack {}');

    act(() => {
      clearActiveThemePack();
    });
    expect(getActiveThemePack()).toBeNull();
    expect(document.documentElement.hasAttribute('data-theme-pack')).toBe(false);
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).toBeNull();
    expect(probe.getAttribute('data-pack')).toBe('base');
    expect(probe.getAttribute('data-nav')).toBe('sidebar');
    expect(probe.getAttribute('data-voice')).toBe('count:label');

    unsubscribe();
  });
});

describe('slots, graph, terminal, annotations and asset resolution', () => {
  it('validates every slot against the contract and falls back to defaults for invalid values', () => {
    const invalidPack = makePack({
      runtime: {
        slots: {
          'nav.model': 'not-a-nav',
          'tiles.columns': 99,
          'glass.max': 1.5, // integer required
          'meter.low-zone': 5, // out of [0.05, 0.5]
          'annotations.max-per-view': 0, // out of [1, 3]
          'hud.align': 'end', // valid
          'meter.good-zone': 0.85, // valid float
        },
      },
    });
    const resolved = resolveThemeRuntime(invalidPack);
    expect(resolved.slots['nav.model']).toBe(THEME_SLOT_DEFAULTS['nav.model']);
    expect(resolved.slots['tiles.columns']).toBe(THEME_SLOT_DEFAULTS['tiles.columns']);
    expect(resolved.slots['glass.max']).toBe(THEME_SLOT_DEFAULTS['glass.max']);
    expect(resolved.slots['meter.low-zone']).toBe(THEME_SLOT_DEFAULTS['meter.low-zone']);
    expect(resolved.slots['annotations.max-per-view']).toBe(THEME_SLOT_DEFAULTS['annotations.max-per-view']);
    expect(resolved.slots['hud.align']).toBe('end');
    expect(resolved.slots['meter.good-zone']).toBe(0.85);
    // Every contract slot exists on the resolved map.
    for (const slot of THEME_SLOT_NAMES) {
      expect(resolved.slots[slot]).toBeDefined();
    }
  });

  it('rejects unknown slot names at compile time', () => {
    const neverCalled = (): void => {
      // @ts-expect-error: unknown slot name
      useThemeSlot('nav.unknown');
      const known: ThemeSlotName = 'nav.model';
      useThemeSlot(known);
    };
    expect(neverCalled).toBeTypeOf('function');
  });

  it('merges graph edges with contract precedence (pack[kind] > pack.all > base[kind] > base.all) and terminal over base', () => {
    const resolved = resolveThemeRuntime(makePack());
    const edges = resolved.graph['edges'];
    if (typeof edges !== 'object' || edges === null || Array.isArray(edges)) {
      throw new Error('edges object expected');
    }
    const handoff = edges['handoff'];
    const talk = edges['talk'];
    if (
      typeof handoff !== 'object' ||
      handoff === null ||
      Array.isArray(handoff) ||
      typeof talk !== 'object' ||
      talk === null ||
      Array.isArray(talk)
    ) {
      throw new Error('handoff and talk edges expected');
    }
    // handoff gets width from pack.handoff, color & path from pack.all (beating base.handoff!), arrow from base.all.
    expect(handoff['width']).toBe(3);
    expect(handoff['color']).toBe('var(--primary)');
    expect(handoff['path']).toBe('bezier');
    expect(handoff['arrow']).toBe('triangle');
    // Inside running state, pack.all.running overrides dash to [] while keeping base.all.running color & width.
    expect(handoff['running']).toEqual({
      color: 'var(--status-running)',
      dash: [],
      march: 325,
      width: 2,
    });
    // talk was not set by the pack, so pack.all overrides base.talk.color while base.talk.dash stays.
    expect(talk['color']).toBe('var(--primary)');
    expect(talk['dash']).toEqual([3, 4]);

    // Terminal merges scalar settings and per-mode colors over built-in values.
    expect(resolved.terminal['cursor']).toBe('bar');
    expect(resolved.terminal['blink']).toBe(true);
    expect(resolved.terminal['font_size']).toBe(13);
    expect(resolved.terminal['line_height']).toBe(1.35);
    const colors = resolved.terminal['colors'];
    if (typeof colors !== 'object' || colors === null || Array.isArray(colors)) {
      throw new Error('terminal colors expected');
    }
    const dark = colors['dark'];
    const light = colors['light'];
    if (
      typeof dark !== 'object' ||
      dark === null ||
      Array.isArray(dark) ||
      typeof light !== 'object' ||
      light === null ||
      Array.isArray(light)
    ) {
      throw new Error('light and dark terminal colors expected');
    }
    expect(dark['scheme']).toBe('dark');
    expect(Array.isArray(dark['ansi'])).toBe(true);
    expect(light['scheme']).toBe('follow');

    // Annotations filter unknown entries and keep valid ones; omitted means all anchors.
    expect(resolved.annotations).toEqual(['home.live', 'quota.lowest']);
    expect(resolveThemeRuntime(makePack({ runtime: { annotations: ['home.live', 'made-up', 'home.live'] } })).annotations).toEqual([
      'home.live',
    ]);
    expect(resolveThemeRuntime(makePack({ runtime: {} })).annotations).toEqual(THEME_ANNOTATION_ANCHORS);
  });

  it('hands out packaged and generated asset addresses via the host resolver without building daemon URLs itself (HC6)', () => {
    const pack = makePack();

    // Without a host resolver, relative daemon paths are refused (ui never guesses an origin).
    act(() => {
      setActiveThemePack(pack);
    });
    expect(getThemeRuntime().assetUrl('smoke')).toBeNull();
    expect(getThemeRuntime().assetUrl('frame_card_light')).toBeNull();

    function AssetProbe(): ReactElement {
      const smoke = useThemeAssetUrl('smoke');
      const frame = useThemeAssetUrl('frame_card_light');
      const missing = useThemeAssetUrl('missing');
      const runtime = useThemeRuntime();
      return (
        <div
          data-testid="assets"
          data-smoke={smoke ?? 'none'}
          data-frame={frame ?? 'none'}
          data-missing={missing ?? 'none'}
          data-frame-generated={String(runtime.assets['frame_card_light']?.generated ?? false)}
        />
      );
    }

    render(<AssetProbe />);
    const hostResolver: ThemeAssetResolver = (path) =>
      path.startsWith('/api/themes/') ? `http://127.0.0.1:4199${path}` : null;

    act(() => {
      setThemeAssetResolver(hostResolver);
    });

    const node = screen.getByTestId('assets');
    expect(node.getAttribute('data-smoke')).toBe('http://127.0.0.1:4199/api/themes/kiln/assets/smoke.webp');
    expect(node.getAttribute('data-frame')).toBe(
      'http://127.0.0.1:4199/api/themes/kiln/assets/frame_card_light.svg',
    );
    expect(node.getAttribute('data-frame-generated')).toBe('true');
    expect(node.getAttribute('data-missing')).toBe('none');
    // The injected stylesheet rewrites relative asset URLs onto the host resolver's origin.
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)?.textContent).toContain(
      'url("http://127.0.0.1:4199/api/themes/kiln/assets/smoke.webp")',
    );

    // Source-level HC6 check: runtime.ts never imports @prometheon/domain or hardcodes /api/themes.
    const source = readFileSync(
      join(dirname(fileURLToPath(import.meta.url)), 'runtime.ts'),
      'utf8',
    );
    expect(source).not.toContain('@prometheon/domain');
    expect(source).not.toContain('/api/themes');
  });
});

describe('ThemePreviewProvider', () => {
  it('gives a subtree another compiled theme with data URLs, ref-counts its stylesheet, and leaves the active theme untouched', () => {
    const active = makePack();
    const preview = makePreviewPack();
    act(() => {
      setActiveThemePack(active);
    });

    function Probe(props: { readonly id: string }): ReactElement {
      const runtime = useThemeRuntime();
      const nav = useThemeSlot('nav.model');
      const voice = useThemeVoice();
      const effects = useEffectsLevel();
      const paper = useThemeAssetUrl('paper');
      const ring = useThemeAssetUrl('mark_ring');
      return (
        <div
          data-testid={props.id}
          data-pack={runtime.packId ?? 'base'}
          data-nav={nav}
          data-voice={voice.hero}
          data-effects={effects}
          data-paper={paper ?? 'none'}
          data-ring={ring ?? 'none'}
        />
      );
    }

    function Harness(): ReactElement {
      const [showSecond, setShowSecond] = useState(true);
      const [showFirst, setShowFirst] = useState(true);
      return (
        <>
          <Probe id="outside" />
          {showFirst ? (
            <ThemePreviewProvider pack={preview} mode="dark" effectsLevel="reduced" testId="preview-1">
              <Probe id="inside-1" />
            </ThemePreviewProvider>
          ) : null}
          {showSecond ? (
            <ThemePreviewProvider pack={preview} mode="light" testId="preview-2">
              <Probe id="inside-2" />
            </ThemePreviewProvider>
          ) : null}
          <ThemePreviewProvider pack={null} testId="preview-base">
            <Probe id="inside-base" />
          </ThemePreviewProvider>
          <button type="button" onClick={(): void => setShowSecond(false)}>
            hide-2
          </button>
          <button type="button" onClick={(): void => setShowFirst(false)}>
            hide-1
          </button>
        </>
      );
    }

    render(<Harness />);
    expect(screen.getByTestId('outside').getAttribute('data-pack')).toBe('kiln');
    expect(screen.getByTestId('outside').getAttribute('data-nav')).toBe('dock');

    const p1 = screen.getByTestId('preview-1');
    expect(p1.getAttribute('data-theme-preview')).toBe('galley');
    expect(p1.classList.contains('dark')).toBe(true);
    expect(p1.getAttribute('data-effects')).toBe('reduced');
    expect(screen.getByTestId('inside-1').getAttribute('data-pack')).toBe('galley');
    expect(screen.getByTestId('inside-1').getAttribute('data-nav')).toBe('topbar');
    expect(screen.getByTestId('inside-1').getAttribute('data-voice')).toBe('count-sentence');
    expect(screen.getByTestId('inside-1').getAttribute('data-effects')).toBe('reduced');
    expect(screen.getByTestId('inside-1').getAttribute('data-paper')).toBe('data:image/png;base64,iVBORw0KGgo=');
    expect(screen.getByTestId('inside-1').getAttribute('data-ring')).toBe('data:image/svg+xml;base64,PHN2Zy8+');

    const p2 = screen.getByTestId('preview-2');
    expect(p2.classList.contains('dark')).toBe(false);
    expect(screen.getByTestId('inside-base').getAttribute('data-pack')).toBe('base');
    expect(screen.getByTestId('inside-base').getAttribute('data-nav')).toBe('sidebar');

    // Two mounted previews of the same pack share one `<style>` element in `<head>`.
    expect(document.querySelectorAll('style[data-theme-preview-style="galley"]')).toHaveLength(1);

    // Unmounting one keeps the shared style; unmounting the second removes it.
    fireEvent.click(screen.getByRole('button', { name: 'hide-2' }));
    expect(document.querySelectorAll('style[data-theme-preview-style="galley"]')).toHaveLength(1);
    fireEvent.click(screen.getByRole('button', { name: 'hide-1' }));
    expect(document.querySelectorAll('style[data-theme-preview-style="galley"]')).toHaveLength(0);
    // Global document mode was never changed by the dark preview.
    expect(document.documentElement.classList.contains('dark')).toBe(false);
  });

  it('previews a one-mode pack in its own mode without changing the global mode', () => {
    const darkOnly = makePreviewPack({ id: 'phosphor', modes: ['dark'] });
    render(
      <ThemePreviewProvider pack={darkOnly} mode="light" testId="preview-dark-only">
        <span>Preview</span>
      </ThemePreviewProvider>,
    );
    const box = screen.getByTestId('preview-dark-only');
    expect(box.getAttribute('data-theme')).toBe('dark');
    expect(box.classList.contains('dark')).toBe(true);
    expect(document.documentElement.classList.contains('dark')).toBe(false);
  });
});

describe('one-mode packs and useTheme()', () => {
  it('decides the resolved mode while active, leaves saved preference alone, disables other toggle choices, and restores on clear', () => {
    setThemePreference('light');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');

    let observedKeys: readonly string[] = [];
    function ThemeProbe(): ReactElement {
      const theme = useTheme();
      observedKeys = Object.keys(theme).sort();
      return (
        <>
          <div
            data-testid="theme-probe"
            data-pref={theme.preference}
            data-resolved={theme.resolvedTheme}
          />
          <ThemeToggle />
          <ThemeToggle compact testId="theme-toggle-compact" />
        </>
      );
    }

    render(<ThemeProbe />);
    expect(observedKeys).toEqual(['preference', 'resolvedTheme', 'setPreference']);
    expect(screen.getByTestId('theme-probe').getAttribute('data-pref')).toBe('light');
    expect(screen.getByTestId('theme-probe').getAttribute('data-resolved')).toBe('light');
    expect(document.documentElement.classList.contains('dark')).toBe(false);

    const darkOnly = makePack({ id: 'phosphor', modes: ['dark'] });
    act(() => {
      setActiveThemePack(darkOnly);
    });

    // Resolved mode is dark on both the document and useTheme(), while saved preference stays light.
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');
    expect(screen.getByTestId('theme-probe').getAttribute('data-pref')).toBe('light');
    expect(screen.getByTestId('theme-probe').getAttribute('data-resolved')).toBe('dark');

    // Unavailable choices in ThemeToggle are disabled; clicking dark does not overwrite light.
    expect(screen.getByTestId('theme-option-light').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('theme-option-system').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('theme-option-dark').hasAttribute('disabled')).toBe(false);
    expect(screen.getByTestId('theme-option-dark').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('theme-toggle-compact').hasAttribute('disabled')).toBe(true);

    fireEvent.click(screen.getByTestId('theme-option-dark'));
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');

    // Returning to a two-mode pack restores the saved light mode and re-enables the toggle.
    act(() => {
      setActiveThemePack(makePack({ id: 'kiln', modes: ['light', 'dark'] }));
    });
    expect(document.documentElement.classList.contains('dark')).toBe(false);
    expect(screen.getByTestId('theme-probe').getAttribute('data-resolved')).toBe('light');
    expect(screen.getByTestId('theme-option-light').hasAttribute('disabled')).toBe(false);
    expect(screen.getByTestId('theme-option-system').hasAttribute('disabled')).toBe(false);
    expect(screen.getByTestId('theme-toggle-compact').hasAttribute('disabled')).toBe(false);

    // Changing the saved preference programmatically while a light-only pack is active keeps the
    // document light until the pack is cleared, then applies the newly saved dark mode.
    act(() => {
      setActiveThemePack(makePack({ id: 'paper', modes: ['light'] }));
      setThemePreference('dark');
    });
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('dark');
    expect(document.documentElement.classList.contains('dark')).toBe(false);
    expect(screen.getByTestId('theme-probe').getAttribute('data-pref')).toBe('dark');
    expect(screen.getByTestId('theme-probe').getAttribute('data-resolved')).toBe('light');

    act(() => {
      clearActiveThemePack();
    });
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(screen.getByTestId('theme-probe').getAttribute('data-resolved')).toBe('dark');
  });
});

describe('protected surfaces and effects level', () => {
  it('gives locked surfaces the built-in runtime and filters guarded slots through THEME_GUARDED_SLOTS', () => {
    act(() => {
      setActiveThemePack(makePack(), {
        resolveAsset: (path) => `http://127.0.0.1:4199${path}`,
      });
    });

    function Probe(props: { readonly id: string }): ReactElement {
      const runtime = useThemeRuntime();
      const nav = useThemeSlot('nav.model');
      const question = useThemeSlot('question.layout');
      const voice = useThemeVoice();
      const smoke = useThemeAssetUrl('smoke');
      return (
        <div
          data-testid={props.id}
          data-builtin={String(runtime.isBuiltin)}
          data-nav={nav}
          data-question={question}
          data-voice={voice.hero}
          data-smoke={smoke ?? 'none'}
        />
      );
    }

    render(
      <>
        <Probe id="open" />
        <Protected level="guarded">
          <div>
            <Probe id="guarded" />
          </div>
        </Protected>
        <Protected level="locked">
          <div>
            <Probe id="locked" />
          </div>
        </Protected>
      </>,
    );

    expect(screen.getByTestId('open').getAttribute('data-nav')).toBe('dock');
    expect(screen.getByTestId('open').getAttribute('data-question')).toBe('spotlight');
    expect(screen.getByTestId('open').getAttribute('data-voice')).toBe('sentence');
    expect(screen.getByTestId('open').getAttribute('data-smoke')).toContain('smoke.webp');

    const guardedQuestion = THEME_GUARDED_SLOTS.includes('question.layout') ? 'spotlight' : 'form';
    expect(screen.getByTestId('guarded').getAttribute('data-nav')).toBe('sidebar');
    expect(screen.getByTestId('guarded').getAttribute('data-question')).toBe(guardedQuestion);
    expect(screen.getByTestId('guarded').getAttribute('data-voice')).toBe('count');

    expect(screen.getByTestId('locked').getAttribute('data-builtin')).toBe('true');
    expect(screen.getByTestId('locked').getAttribute('data-nav')).toBe('sidebar');
    expect(screen.getByTestId('locked').getAttribute('data-question')).toBe('form');
    expect(screen.getByTestId('locked').getAttribute('data-smoke')).toBe('none');
  });

  it('tracks effects level on the document and notifies useEffectsLevel()', () => {
    expect(resolveEffectsLevel('full')).toBe('full');
    expect(resolveEffectsLevel('reduced')).toBe('reduced');
    expect(resolveEffectsLevel('auto', false)).toBe('full');
    expect(resolveEffectsLevel('auto', true)).toBe('reduced');

    function EffectsProbe(): ReactElement {
      const level: ThemeEffectsLevel = useEffectsLevel();
      return <span data-testid="effects">{level}</span>;
    }

    render(<EffectsProbe />);
    expect(screen.getByTestId('effects').textContent).toBe('full');

    act(() => {
      setEffectsLevel('reduced');
    });
    expect(getEffectsLevel()).toBe('reduced');
    expect(document.documentElement.getAttribute('data-effects')).toBe('reduced');
    expect(screen.getByTestId('effects').textContent).toBe('reduced');

    document.documentElement.dataset['effects'] = 'full';
    act(() => {
      syncEffectsLevelFromDocument();
    });
    expect(screen.getByTestId('effects').textContent).toBe('full');
  });
});

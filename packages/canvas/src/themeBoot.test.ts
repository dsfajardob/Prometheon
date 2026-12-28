import vm from 'node:vm';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import indexHtml from '../index.html?raw';
import { ACTIVE_THEME_STYLE_ID, EFFECTS_PROBE_STORAGE_KEY, THEME_STORAGE_KEY } from '@prometheon/ui';
import { PREFS_STORAGE_KEY, THEME_PACK_STORAGE_KEY } from './settings/applySettings';

/** Extracts the inline boot `<script>` from `packages/canvas/index.html` and executes it in jsdom. */
function runBootScript(): void {
  const match = /<script>\s*([\s\S]*?)\s*<\/script>/u.exec(indexHtml);
  if (match?.[1] === undefined) throw new Error('Inline boot script not found in packages/canvas/index.html');
  // Execute the real inline boot script verbatim against the current jsdom globals.
  vm.runInNewContext(match[1], { window, document, localStorage, navigator, URLSearchParams });
}

function resetDocument(): void {
  const root = document.documentElement;
  root.className = '';
  for (const key of Object.keys(root.dataset)) delete root.dataset[key];
  root.style.colorScheme = '';
  root.lang = 'en';
  document.getElementById(ACTIVE_THEME_STYLE_ID)?.remove();
  for (const link of document.head.querySelectorAll('link[data-theme-preload]')) link.remove();
  Reflect.deleteProperty(window, '__PROMETHEON_DAEMON_ORIGIN__');
}

function stubMatchMedia(flags: { dark?: boolean; reducedMotion?: boolean; reducedTransparency?: boolean } = {}): void {
  vi.stubGlobal('matchMedia', (query: string) => ({
    matches:
      (query.includes('prefers-color-scheme: dark') && flags.dark === true) ||
      (query.includes('prefers-reduced-motion: reduce') && flags.reducedMotion === true) ||
      (query.includes('prefers-reduced-transparency: reduce') && flags.reducedTransparency === true),
  }));
}

beforeEach(() => {
  localStorage.clear();
  resetDocument();
  window.history.replaceState(null, '', '/');
  stubMatchMedia();
});

afterEach(() => {
  vi.unstubAllGlobals();
  resetDocument();
  window.history.replaceState(null, '', '/');
});

describe('index.html zero-flash boot script (APPEARANCE-01, §6.7)', () => {
  it('applies the saved theme pack copy, resolves daemon origin URLs, and preloads fonts before first paint', () => {
    Reflect.set(window, '__PROMETHEON_DAEMON_ORIGIN__', 'http://127.0.0.1:41234/');
    localStorage.setItem(THEME_STORAGE_KEY, 'light');
    localStorage.setItem(THEME_PACK_STORAGE_KEY, JSON.stringify({
      id: 'kiln',
      version: '1.0.0',
      modes: ['light', 'dark'],
      compiled_hash: 'h1',
      stylesheet: '@layer pm-pack { @font-face { src: url("/api/themes/kiln/assets/f1.woff2"); } }',
      assets: [{ id: 'sans', hash: 'f1', media_type: 'font/woff2', path: '/api/themes/kiln/assets/f1.woff2' }],
      preload_fonts: ['sans'],
      raw_css_path: '/api/themes/kiln/raw/should-never-load.css',
      runtime: {},
    }));

    runBootScript();

    const root = document.documentElement;
    expect(root.dataset['themePack']).toBe('kiln');
    expect(root.dataset['theme']).toBe('light');
    expect(root.dataset['effects']).toBe('full');
    const style = document.getElementById(ACTIVE_THEME_STYLE_ID);
    expect(style?.tagName).toBe('STYLE');
    expect(style?.textContent).toContain('http://127.0.0.1:41234/api/themes/kiln/assets/f1.woff2');
    expect(style?.textContent).not.toContain('should-never-load.css');
    const preload = document.head.querySelector('link[data-theme-preload="kiln"]');
    expect(preload?.getAttribute('rel')).toBe('preload');
    expect(preload?.getAttribute('as')).toBe('font');
    expect(preload?.getAttribute('href')).toBe('http://127.0.0.1:41234/api/themes/kiln/assets/f1.woff2');
  });

  it('lets a one-mode pack override the resolved mode while keeping data-theme-preference intact', () => {
    localStorage.setItem(THEME_STORAGE_KEY, 'light');
    localStorage.setItem(THEME_PACK_STORAGE_KEY, JSON.stringify({
      id: 'night',
      version: '1.0.0',
      modes: ['dark'],
      compiled_hash: 'h2',
      stylesheet: ':root[data-theme-pack="night"] {}',
      runtime: {},
    }));

    runBootScript();

    const root = document.documentElement;
    expect(root.dataset['themePack']).toBe('night');
    expect(root.classList.contains('dark')).toBe(true);
    expect(root.dataset['theme']).toBe('dark');
    expect(root.style.colorScheme).toBe('dark');
    expect(root.dataset['themePreference']).toBe('light');
  });

  it('honours ?theme=safe: skips the pack copy, clears any stale pack style, and forces data-effects="reduced"', () => {
    window.history.replaceState(null, '', '/?theme=safe');
    localStorage.setItem(THEME_STORAGE_KEY, 'light');
    localStorage.setItem(PREFS_STORAGE_KEY, JSON.stringify({ effects: 'full' }));
    localStorage.setItem(THEME_PACK_STORAGE_KEY, JSON.stringify({
      id: 'night',
      version: '1.0.0',
      modes: ['dark'],
      compiled_hash: 'h2',
      stylesheet: ':root[data-theme-pack="night"] {}',
      runtime: {},
    }));
    const stale = document.createElement('style');
    stale.id = ACTIVE_THEME_STYLE_ID;
    stale.textContent = 'stale';
    document.head.append(stale);
    document.documentElement.dataset['themePack'] = 'night';

    runBootScript();

    const root = document.documentElement;
    expect(root.dataset['themePack']).toBeUndefined();
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).toBeNull();
    expect(root.dataset['theme']).toBe('light');
    expect(root.classList.contains('dark')).toBe(false);
    expect(root.dataset['effects']).toBe('reduced');
  });

  it.each([
    ['corrupt JSON', '{not json'],
    ['reserved base id', JSON.stringify({ id: 'base', modes: ['light'], stylesheet: 'x' })],
    ['unsafe id', JSON.stringify({ id: '../evil', modes: ['light'], stylesheet: 'x' })],
    ['missing stylesheet', JSON.stringify({ id: 'kiln', modes: ['dark'] })],
  ])('falls back cleanly to the built-in theme on %s', (_label, payload) => {
    localStorage.setItem(THEME_STORAGE_KEY, 'light');
    localStorage.setItem(THEME_PACK_STORAGE_KEY, payload);

    expect(() => { runBootScript(); }).not.toThrow();

    const root = document.documentElement;
    expect(root.dataset['themePack']).toBeUndefined();
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).toBeNull();
    expect(root.dataset['theme']).toBe('light');
    expect(root.classList.contains('dark')).toBe(false);
  });

  it.each([
    ['explicit reduced setting', { effects: 'reduced' }, {}, null, 'reduced'],
    ['explicit full setting overrides OS reduced motion', { effects: 'full' }, { reducedMotion: true }, 'reduced', 'full'],
    ['auto with OS reduced motion', { effects: 'auto' }, { reducedMotion: true }, null, 'reduced'],
    ['auto with OS reduced transparency', { effects: 'auto' }, { reducedTransparency: true }, null, 'reduced'],
    ['auto with remembered reduced probe', { effects: 'auto' }, {}, 'reduced', 'reduced'],
    ['auto with remembered full probe', { effects: 'auto' }, {}, 'full', 'full'],
    ['missing prefs defaults to full', {}, {}, null, 'full'],
  ] as const)('sets data-effects before first paint: %s', (_label, prefs, media, probe, expected) => {
    localStorage.setItem(PREFS_STORAGE_KEY, JSON.stringify(prefs));
    if (probe !== null) localStorage.setItem(EFFECTS_PROBE_STORAGE_KEY, probe);
    stubMatchMedia(media);

    runBootScript();

    expect(document.documentElement.dataset['effects']).toBe(expected);
  });
});

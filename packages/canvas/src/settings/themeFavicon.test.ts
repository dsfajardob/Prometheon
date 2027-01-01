import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { AppSettings, EffectivePreferences, InstalledThemePack, ThemesListResponse } from '@prometheon/contracts';
import { ThemesApiError, useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient } from '@prometheon/domain';
import { ACTIVE_THEME_STYLE_ID, THEME_STORAGE_KEY, clearActiveThemePack, setEffectsLevel } from '@prometheon/ui';
import indexHtml from '../../index.html?raw';
import { THEME_PACK_STORAGE_KEY, startApplyingSettings } from './applySettings';
import { isValidThemeFaviconPath, syncThemeFavicon } from './themeFavicon';
import {
  enterSafeTheme,
  readThemePackCopy,
  syncFontPreloadLinks,
  useSafeThemeStore,
  writeThemePackCopy,
} from './themeRuntimeHost';
import type { CompiledThemePackWithIcon } from './themeRuntimeHost';

const SAMPLE_DATA_PNG =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';

function runBootScript(): void {
  const match = /<script>\s*([\s\S]*?)\s*<\/script>/u.exec(indexHtml);
  if (match?.[1] === undefined) throw new Error('Inline boot script not found in packages/canvas/index.html');
  vm.runInNewContext(match[1], { window, document, localStorage, navigator, URLSearchParams });
}

function resetHeadAndStorage(): void {
  localStorage.clear();
  clearActiveThemePack();
  setEffectsLevel('full');
  const root = document.documentElement;
  root.className = '';
  for (const key of Object.keys(root.dataset)) delete root.dataset[key];
  root.style.colorScheme = '';
  document.getElementById(ACTIVE_THEME_STYLE_ID)?.remove();
  for (const el of document.head.querySelectorAll('link[data-theme-preload], link[data-theme-favicon], link[data-default-favicon]')) {
    el.remove();
  }
  Reflect.deleteProperty(window, '__PROMETHEON_DAEMON_ORIGIN__');
  window.history.replaceState(null, '', '/');
  useSafeThemeStore.setState({ active: false });
  useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {} });
  useThemePackStore.setState({
    list: null, listError: null, preview: null, previewing: false, failure: null, active: null, activeFailure: null,
  });
}

function makePackWithIcon(overrides: Partial<CompiledThemePackWithIcon> = {}): CompiledThemePackWithIcon {
  return {
    id: 'kiln',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_icon_1',
    stylesheet: '@layer pm-pack { :root[data-theme-pack="kiln"] { --primary: oklch(0.6 0.2 30); } }',
    assets: [{ id: 'app-icon', hash: 'iconhash1', media_type: 'image/png', path: '/api/themes/kiln/assets/iconhash1.png' }],
    app_icon_path: '/api/themes/kiln/assets/iconhash1.png',
    runtime: {},
    ...overrides,
  };
}

let stopApplying: (() => void) | null = null;

beforeEach(() => {
  resetHeadAndStorage();
});

afterEach(() => {
  stopApplying?.();
  stopApplying = null;
  vi.unstubAllGlobals();
  resetHeadAndStorage();
});

describe('isValidThemeFaviconPath', () => {
  it('accepts safe served theme asset paths and base64 PNG data URIs', () => {
    expect(isValidThemeFaviconPath('/api/themes/kiln/assets/abc123_def.png')).toBe(true);
    expect(isValidThemeFaviconPath('/api/themes/ink_2/assets/h1.webp')).toBe(true);
    expect(isValidThemeFaviconPath(SAMPLE_DATA_PNG)).toBe(true);
  });

  it.each([
    ['external https URL', 'https://evil.example/icon.png'],
    ['javascript URI', 'javascript:alert(1)'],
    ['SVG data URI', 'data:image/svg+xml;base64,PHN2Zz48L3N2Zz4='],
    ['path traversal', '/api/themes/../assets/abc.png'],
    ['raw CSS path', '/api/themes/kiln/raw/abc.css'],
    ['query string injection', '/api/themes/kiln/assets/abc.png?x=1'],
    ['invalid base64 payload', 'data:image/png;base64,not!valid*base64'],
    ['empty string', ''],
  ])('rejects unsafe icon path: %s', (_label, candidate) => {
    expect(isValidThemeFaviconPath(candidate)).toBe(false);
  });
});

describe('syncThemeFavicon', () => {
  it('replaces default favicons with a single active theme favicon link, stays idempotent, and restores defaults on clear', () => {
    const defaultLink = document.createElement('link');
    defaultLink.rel = 'icon';
    defaultLink.href = '/favicon.ico?v=3';
    defaultLink.dataset['defaultFavicon'] = 'true';
    document.head.append(defaultLink);

    syncThemeFavicon(
      '/api/themes/kiln/assets/iconhash1.png',
      'kiln',
      (assetPath) => `http://127.0.0.1:8421${assetPath}`,
    );

    // Only the active theme favicon remains in <head> so Chromium & Safari never prefer static defaults.
    expect(document.head.querySelectorAll('link[rel="icon"]')).toHaveLength(1);
    expect(document.head.querySelectorAll('link[data-default-favicon]')).toHaveLength(0);
    const themeLinks = document.head.querySelectorAll('link[data-theme-favicon]');
    expect(themeLinks).toHaveLength(1);
    const link = themeLinks[0];
    expect(link?.getAttribute('rel')).toBe('icon');
    expect(link?.getAttribute('sizes')).toBe('any');
    expect(link?.getAttribute('type')).toBe('image/png');
    expect(link?.getAttribute('data-theme-favicon')).toBe('kiln');
    expect(link?.getAttribute('href')).toBe('http://127.0.0.1:8421/api/themes/kiln/assets/iconhash1.png');
    expect(document.head.lastElementChild).toBe(link);

    // Re-syncing identical theme & href is idempotent (same DOM node, zero flicker).
    syncThemeFavicon(
      '/api/themes/kiln/assets/iconhash1.png',
      'kiln',
      (assetPath) => `http://127.0.0.1:8421${assetPath}`,
    );
    expect(document.head.querySelector('link[data-theme-favicon="kiln"]')).toBe(link);

    // Switching themes replaces the previous theme favicon instead of accumulating duplicates.
    syncThemeFavicon('/api/themes/bitfire/assets/bf01.webp', 'bitfire');
    const updatedLinks = document.head.querySelectorAll('link[data-theme-favicon]');
    expect(updatedLinks).toHaveLength(1);
    expect(updatedLinks[0]?.getAttribute('data-theme-favicon')).toBe('bitfire');
    expect(updatedLinks[0]?.getAttribute('sizes')).toBe('any');
    expect(updatedLinks[0]?.getAttribute('type')).toBe('image/webp');
    expect(updatedLinks[0]?.getAttribute('href')).toBe('/api/themes/bitfire/assets/bf01.webp');
    expect(document.head.querySelectorAll('link[data-default-favicon]')).toHaveLength(0);

    // Clearing removes the theme favicon and re-inserts fresh built-in default favicon links.
    syncThemeFavicon(null, BUILTIN_THEME_ID);
    expect(document.head.querySelectorAll('link[data-theme-favicon]')).toHaveLength(0);
    const restoredDefaults = document.head.querySelectorAll('link[data-default-favicon="true"]');
    expect(restoredDefaults.length).toBeGreaterThanOrEqual(4);
    expect(restoredDefaults[0]?.getAttribute('type')).toBe('image/svg+xml');
    expect(restoredDefaults[0]?.getAttribute('href')).toBe('/favicon.svg?v=3');
  });

  it('accepts base64 PNG data URIs directly even when resolveAsset rejects non-API paths', () => {
    const apiOnlyResolver = (assetPath: string): string | null =>
      assetPath.startsWith('/api/themes/') ? `http://127.0.0.1:8421${assetPath}` : null;

    syncThemeFavicon(SAMPLE_DATA_PNG, 'kiln', apiOnlyResolver);

    const link = document.head.querySelector('link[data-theme-favicon="kiln"]');
    expect(link?.getAttribute('type')).toBe('image/png');
    expect(link?.getAttribute('href')).toBe(SAMPLE_DATA_PNG);
  });

  it('removes stale favicons and refuses to insert when iconPath, packId, or resolved href is invalid', () => {
    syncThemeFavicon('/api/themes/kiln/assets/icon1.png', 'kiln');
    expect(document.head.querySelectorAll('link[data-theme-favicon]')).toHaveLength(1);

    syncThemeFavicon('https://evil.example/a.png', 'kiln');
    expect(document.head.querySelectorAll('link[data-theme-favicon]')).toHaveLength(0);

    syncThemeFavicon('/api/themes/kiln/assets/icon1.png', 'kiln');
    syncThemeFavicon('/api/themes/kiln/assets/icon1.png', BUILTIN_THEME_ID);
    expect(document.head.querySelectorAll('link[data-theme-favicon]')).toHaveLength(0);

    syncThemeFavicon('/api/themes/kiln/assets/icon1.png', '../evil');
    expect(document.head.querySelectorAll('link[data-theme-favicon]')).toHaveLength(0);

    syncThemeFavicon('/api/themes/kiln/assets/icon1.png', 'kiln', () => null);
    expect(document.head.querySelectorAll('link[data-theme-favicon]')).toHaveLength(0);
  });
});

describe('themeRuntimeHost and applySettings favicon integration', () => {
  it('syncs favicon via syncFontPreloadLinks even when a pack has no preloaded fonts, and clears on enterSafeTheme', () => {
    const pack = makePackWithIcon({ preload_fonts: [] });
    syncFontPreloadLinks(pack, (p) => `http://127.0.0.1:8421${p}`);

    const link = document.head.querySelector('link[data-theme-favicon="kiln"]');
    expect(link?.getAttribute('href')).toBe('http://127.0.0.1:8421/api/themes/kiln/assets/iconhash1.png');

    enterSafeTheme();
    expect(document.head.querySelector('link[data-theme-favicon]')).toBeNull();
  });

  it('persists valid app_icon_path in the first-paint copy and drops invalid values on read', () => {
    const pack = makePackWithIcon({ raw_css_path: '/api/themes/kiln/raw/r1.css' });
    writeThemePackCopy(pack);

    const saved = readThemePackCopy();
    expect(saved?.app_icon_path).toBe('/api/themes/kiln/assets/iconhash1.png');
    expect(saved?.raw_css_path).toBeUndefined();

    // Tampered storage with an unsafe app_icon_path drops only the unsafe icon field.
    const parsed: Record<string, unknown> = JSON.parse(localStorage.getItem(THEME_PACK_STORAGE_KEY) ?? '{}');
    parsed['app_icon_path'] = 'javascript:alert(1)';
    localStorage.setItem(THEME_PACK_STORAGE_KEY, JSON.stringify(parsed));
    expect(readThemePackCopy()?.app_icon_path).toBeUndefined();
  });

  it('keeps favicon in lockstep across startApplyingSettings activation, safe theme toggle, and switch back to base', async () => {
    const kiln = makePackWithIcon();
    let savedSettings: AppSettings = { appearance: { theme_pack: 'kiln' } };
    const settingsClient = {
      getSettings: vi.fn(async () => savedSettings),
      getEffectivePreferences: vi.fn(async (): Promise<EffectivePreferences> => ({
        settings: savedSettings,
        sources: {},
        default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
      })),
      patchSettings: vi.fn(async (patch: AppSettings) => {
        savedSettings = {
          ...savedSettings,
          appearance: { ...(savedSettings.appearance ?? {}), ...(patch.appearance ?? {}) },
        };
        return savedSettings;
      }),
    };
    const installedKiln: InstalledThemePack = {
      manifest: {
        schema_version: 1, id: 'kiln', name: 'Kiln', version: '1.0.0', author: 'Prometheon',
        core: { min: '0.1.0' }, contract: 1, modes: ['light', 'dark'], theme: 'theme.json', touches: ['tokens', 'images'],
      },
      compatibility: { status: 'compatible' },
      report: { applied: [{ layer: 'tokens', applied: 1 }], unknown: 0, unknown_names: [], aliased: 0, aliases: [], contrast: [], assets: [] },
      record: { installed_at_utc_ms: 1, confirmed_notice_hash: 'nh', content_hash: 'ch', origin: 'bundled' },
      compiled_hash: kiln.compiled_hash,
    };
    const themesClient: ThemesApiClient = {
      list: vi.fn(async (): Promise<ThemesListResponse> => ({
        core_version: '0.1.0', contract_version: 1,
        builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
        installed: [installedKiln],
      })),
      preview: vi.fn(),
      install: vi.fn(),
      get: vi.fn(async (id: string) => {
        if (id !== 'kiln') throw new ThemesApiError(404, 'missing', [], { code: 'not_installed', id });
        return installedKiln;
      }),
      compiled: vi.fn(async (id: string) => {
        if (id !== 'kiln') throw new ThemesApiError(404, 'missing', [], { code: 'not_installed', id });
        return kiln;
      }),
      setRawCss: vi.fn(),
      remove: vi.fn(),
      address: (p: string) => (p.startsWith('/api/themes/') ? `http://127.0.0.1:8421${p}` : null),
    };

    stopApplying = startApplyingSettings(settingsClient, themesClient);
    await useAppSettingsStore.getState().load(settingsClient);

    await vi.waitFor(() => {
      const link = document.head.querySelector('link[data-theme-favicon="kiln"]');
      expect(link?.getAttribute('href')).toBe('http://127.0.0.1:8421/api/themes/kiln/assets/iconhash1.png');
    });

    // Safe theme removes the favicon immediately.
    useSafeThemeStore.getState().enter();
    expect(document.head.querySelector('link[data-theme-favicon]')).toBeNull();

    // Leaving safe theme restores it.
    useSafeThemeStore.getState().exit();
    await vi.waitFor(() => {
      expect(document.head.querySelector('link[data-theme-favicon="kiln"]')).not.toBeNull();
    });

    // Switching back to base clears it.
    await useAppSettingsStore.getState().patch(settingsClient, { appearance: { theme_pack: BUILTIN_THEME_ID } });
    await vi.waitFor(() => {
      expect(document.head.querySelector('link[data-theme-favicon]')).toBeNull();
    });
  });
});

describe('index.html first-paint favicon sync', () => {
  it('sets <link rel="icon" data-theme-favicon> as the sole active icon on first paint with daemon origin resolution', () => {
    const initialDefault = document.createElement('link');
    initialDefault.rel = 'icon';
    initialDefault.href = '/favicon.svg?v=3';
    initialDefault.dataset['defaultFavicon'] = 'true';
    document.head.append(initialDefault);
    Reflect.set(window, '__PROMETHEON_DAEMON_ORIGIN__', 'http://127.0.0.1:41234/');
    localStorage.setItem(THEME_STORAGE_KEY, 'dark');
    localStorage.setItem(THEME_PACK_STORAGE_KEY, JSON.stringify(makePackWithIcon()));

    runBootScript();

    expect(document.head.querySelectorAll('link[data-default-favicon]')).toHaveLength(0);
    expect(document.head.querySelectorAll('link[rel="icon"]')).toHaveLength(1);
    const fav = document.head.querySelector('link[data-theme-favicon="kiln"]');
    expect(fav?.getAttribute('rel')).toBe('icon');
    expect(fav?.getAttribute('sizes')).toBe('any');
    expect(fav?.getAttribute('type')).toBe('image/png');
    expect(fav?.getAttribute('href')).toBe('http://127.0.0.1:41234/api/themes/kiln/assets/iconhash1.png');
  });

  it('removes stale theme favicons and restores defaults on ?theme=safe, base (no stored pack), or invalid app_icon_path', () => {
    const injectStale = (): void => {
      const stale = document.createElement('link');
      stale.rel = 'icon';
      stale.dataset['themeFavicon'] = 'kiln';
      stale.href = '/api/themes/kiln/assets/old.png';
      document.head.append(stale);
    };

    // ?theme=safe clears stale favicon and restores default icon links.
    injectStale();
    window.history.replaceState(null, '', '/?theme=safe');
    localStorage.setItem(THEME_PACK_STORAGE_KEY, JSON.stringify(makePackWithIcon()));
    runBootScript();
    expect(document.head.querySelector('link[data-theme-favicon]')).toBeNull();
    expect(document.head.querySelector('link[data-default-favicon="true"]')?.getAttribute('href')).toBe('/favicon.svg?v=3');

    // Base (empty storage) clears stale favicon and restores default icon links.
    window.history.replaceState(null, '', '/');
    localStorage.removeItem(THEME_PACK_STORAGE_KEY);
    injectStale();
    runBootScript();
    expect(document.head.querySelector('link[data-theme-favicon]')).toBeNull();
    expect(document.head.querySelector('link[data-default-favicon="true"]')?.getAttribute('href')).toBe('/favicon.svg?v=3');

    // Unsafe app_icon_path is ignored, clears any stale favicon, and restores defaults.
    injectStale();
    localStorage.setItem(
      THEME_PACK_STORAGE_KEY,
      JSON.stringify(makePackWithIcon({ app_icon_path: 'https://evil.example/x.png' })),
    );
    runBootScript();
    expect(document.head.querySelector('link[data-theme-favicon]')).toBeNull();
    expect(document.head.querySelector('link[data-default-favicon="true"]')?.getAttribute('href')).toBe('/favicon.svg?v=3');
  });

  it('declares full-bleed SVG/PNG/ICO default favicon assets in index.html backed by packages/canvas/public/', () => {
    expect(indexHtml).toContain('type="image/svg+xml" href="/favicon.svg?v=3" data-default-favicon="true"');
    expect(indexHtml).toContain('href="/favicon-32x32.png?v=3" data-default-favicon="true"');
    expect(indexHtml).toContain('href="/favicon-16x16.png?v=3" data-default-favicon="true"');
    expect(indexHtml).toContain('href="/favicon.ico?v=3" sizes="any" data-default-favicon="true"');
    expect(indexHtml).toContain('href="/apple-touch-icon.png"');

    const publicDir = resolve(process.cwd(), 'packages/canvas/public');
    const svgText = readFileSync(resolve(publicDir, 'favicon.svg'), 'utf8');
    expect(svgText).toContain('<svg');
    expect(svgText).toContain('viewBox="0 0 32 32"');
    expect(svgText).toContain('#FF6C2A');
    for (const pngFile of ['favicon-16x16.png', 'favicon-32x32.png', 'apple-touch-icon.png']) {
      const bytes = readFileSync(resolve(publicDir, pngFile));
      expect(bytes.subarray(0, 4).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47]))).toBe(true);
    }
    const icoBytes = readFileSync(resolve(publicDir, 'favicon.ico'));
    expect(icoBytes.subarray(0, 4).equals(Buffer.from([0x00, 0x00, 0x01, 0x00]))).toBe(true);
  });
});

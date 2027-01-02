import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { AppSettings, CompiledThemePack, EffectivePreferences, InstalledThemePack, ThemesListResponse } from '@prometheon/contracts';
import { ThemesApiError, useAppSettingsStore, useNavigationStore, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient } from '@prometheon/domain';
import {
  ACTIVE_THEME_STYLE_ID,
  THEME_STORAGE_KEY,
  clearActiveThemePack,
  clearStoredEffectsProbe,
  getActiveThemePack,
  getStoredThemePreference,
  setEffectsLevel,
  setThemePreference,
} from '@prometheon/ui';
import {
  formatClockTime,
  formatDateTimeStamp,
  setDateTimeFormat,
} from '../session/sessionFormatters';
import type { DateTimeFormat } from '../session/sessionFormatters';
import { PREFS_STORAGE_KEY, THEME_PACK_STORAGE_KEY, motionDuration, readPrefsCopy, startApplyingSettings } from './applySettings';
import { readThemePackCopy, useSafeThemeStore, writeThemePackCopy } from './themeRuntimeHost';

/** RFC 7396 merge patch, as the daemon applies it: objects merge key by key, null removes a key. */
function mergePatch(target: unknown, patch: unknown): unknown {
  if (typeof patch !== 'object' || patch === null || Array.isArray(patch)) return patch;
  const base: Record<string, unknown> = typeof target === 'object' && target !== null && !Array.isArray(target) ? { ...target } : {};
  for (const [key, value] of Object.entries(patch)) {
    if (value === null) delete base[key];
    else base[key] = mergePatch(base[key], value);
  }
  return base;
}

function inForce(settings: AppSettings): EffectivePreferences {
  return { settings, sources: {}, default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true } };
}

function fakeClient(file: AppSettings, effectiveSettings: AppSettings = {}) {
  let saved = file;
  const apply = (patch: AppSettings): AppSettings => {
    const merged: AppSettings = { ...saved };
    for (const [key, value] of Object.entries(patch)) Reflect.set(merged, key, mergePatch(Reflect.get(saved, key), value));
    saved = merged;
    return saved;
  };
  return {
    getSettings: vi.fn(() => Promise.resolve(saved)),
    getEffectivePreferences: vi.fn(() => Promise.resolve(inForce(effectiveSettings))),
    patchSettings: vi.fn((patch: AppSettings) => Promise.resolve(apply(patch))),
    apply,
    current: (): AppSettings => saved,
  };
}

let stop: (() => void) | null = null;

beforeEach(() => {
  localStorage.clear();
  clearStoredEffectsProbe();
  clearActiveThemePack();
  setEffectsLevel('full');
  setThemePreference('light');
  useSafeThemeStore.setState({ active: false });
  useNavigationStore.getState().resetNavigation();
  useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {} });
  useThemePackStore.setState({ list: null, listError: null, preview: null, previewing: false, failure: null, active: null, activeFailure: null });
});

afterEach(() => {
  stop?.();
  stop = null;
  clearActiveThemePack();
  setDateTimeFormat({ hourCycle: 'h24', dateStyle: 'day_month_year' });
  window.history.replaceState(null, '', '/');
});

describe('startApplyingSettings', () => {
  it.each([
    ['the file wins over the copy', { appearance: { theme: 'dark', density: 'compact' }, start_page: 'flows' }, {}, 'dark', 'compact', 'flows'],
    ['a key reset on another device (absent from the file) takes the value in force', {}, { appearance: { density: 'compact' }, start_page: 'home' }, 'system', 'compact', 'home'],
  ] as const)('%s', async (_name, file, effective, theme, density, startPage) => {
    localStorage.setItem(THEME_STORAGE_KEY, 'system');
    localStorage.setItem(PREFS_STORAGE_KEY, JSON.stringify({ density: 'comfortable', start_page: 'library' }));
    const client = fakeClient(file, effective);
    stop = startApplyingSettings(client);
    expect(document.documentElement.dataset['density']).toBe('comfortable');
    expect(useNavigationStore.getState().activePage).toBe('library');
    await useAppSettingsStore.getState().load(client);
    expect(getStoredThemePreference()).toBe(theme);
    expect(document.documentElement.dataset['density']).toBe(density);
    expect(readPrefsCopy()).toMatchObject({ density, start_page: startPage });
    // The start screen came from the copy before the first render: a later load never navigates.
    expect(useNavigationStore.getState().activePage).toBe('library');
    expect(client.patchSettings).not.toHaveBeenCalled();
  });

  it('a key the file lacks keeps the copy while the values in force are unknown', () => {
    localStorage.setItem(PREFS_STORAGE_KEY, JSON.stringify({ density: 'comfortable', start_page: 'library' }));
    stop = startApplyingSettings(fakeClient({}));
    useAppSettingsStore.setState({ settings: { start_page: 'flows' }, effective: null });
    expect(document.documentElement.dataset['density']).toBe('comfortable');
    expect(readPrefsCopy()).toMatchObject({ density: 'comfortable', start_page: 'flows' });
  });

  it('takes the start screen from the first load only when there is no copy and nobody navigated', async () => {
    const client = fakeClient({ start_page: 'flows' });
    stop = startApplyingSettings(client);
    await useAppSettingsStore.getState().load(client);
    expect(useNavigationStore.getState().activePage).toBe('flows');
    useNavigationStore.getState().setActivePage('home');
    await useAppSettingsStore.getState().patch(client, { start_page: 'agents' });
    expect(useNavigationStore.getState().activePage).toBe('home');
  });

  it('saves a theme the user picks with one PATCH', async () => {
    const client = fakeClient({ appearance: { density: 'compact', theme: 'light' } });
    stop = startApplyingSettings(client);
    await useAppSettingsStore.getState().load(client);
    setThemePreference('dark');
    await vi.waitFor(() => expect(useAppSettingsStore.getState().settings.appearance?.theme).toBe('dark'));
    expect(client.patchSettings).toHaveBeenCalledTimes(1);
    expect(client.patchSettings).toHaveBeenCalledWith({ appearance: { theme: 'dark' } });
  });

  it('a theme picked while a density change is in flight never restores the old density', async () => {
    const client = fakeClient({ appearance: { density: 'comfortable', theme: 'light' } });
    stop = startApplyingSettings(client);
    await useAppSettingsStore.getState().load(client);
    // The daemon saves the density at once; its answer reaches the app later.
    let answerDensity: () => void = () => undefined;
    client.patchSettings.mockImplementationOnce((patch: AppSettings) => {
      client.apply(patch);
      return new Promise<AppSettings>((resolve) => { answerDensity = (): void => { resolve(client.current()); }; });
    });
    const densityChange = useAppSettingsStore.getState().patch(client, { appearance: { density: 'compact' } });
    setThemePreference('dark');
    await vi.waitFor(() => expect(client.patchSettings).toHaveBeenCalledTimes(2));
    expect(client.patchSettings).toHaveBeenLastCalledWith({ appearance: { theme: 'dark' } });
    answerDensity();
    await densityChange;
    await useAppSettingsStore.getState().load(client);
    expect(client.current().appearance).toEqual({ density: 'compact', theme: 'dark' });
    expect(document.documentElement.dataset['density']).toBe('compact');
    expect(getStoredThemePreference()).toBe('dark');
  });

  it('keeps a theme picked while a slower first load is in flight', async () => {
    const client = fakeClient({ appearance: { theme: 'light' } });
    let finishLoad: (file: AppSettings) => void = () => undefined;
    client.getSettings.mockImplementationOnce(() => new Promise<AppSettings>((resolve) => { finishLoad = resolve; }));
    stop = startApplyingSettings(client);
    const firstLoad = useAppSettingsStore.getState().load(client);
    setThemePreference('dark');
    await vi.waitFor(() => expect(client.patchSettings).toHaveBeenCalledTimes(1));
    await Promise.resolve();
    finishLoad({ appearance: { theme: 'light' } });
    await firstLoad;
    expect(getStoredThemePreference()).toBe('dark');
    await useAppSettingsStore.getState().load(client);
    expect(getStoredThemePreference()).toBe('dark');
  });

  it('a first load whose file has no theme keeps the theme the browser saved, never flashing to Light', async () => {
    setThemePreference('dark');
    const client = fakeClient({}, { appearance: { theme: 'light' } });
    stop = startApplyingSettings(client);
    const seen: string[] = [];
    const stopWatching = useAppSettingsStore.subscribe(() => { seen.push(getStoredThemePreference(), document.documentElement.dataset['theme'] ?? ''); });
    await useAppSettingsStore.getState().load(client);
    stopWatching();
    expect(seen).not.toContain('light');
    expect(getStoredThemePreference()).toBe('dark');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('dark');
    expect(document.documentElement.dataset['theme']).toBe('dark');
    expect(client.patchSettings).not.toHaveBeenCalled();
  });

  it('a reset that leaves the file without a theme shows the app default Light and saves it in the browser', async () => {
    const client = fakeClient({ appearance: { theme: 'dark' } });
    stop = startApplyingSettings(client);
    await useAppSettingsStore.getState().load(client);
    expect(getStoredThemePreference()).toBe('dark');
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    client.getSettings.mockImplementation(() => Promise.resolve({}));
    await useAppSettingsStore.getState().load(client);
    expect(getStoredThemePreference()).toBe('light');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');
    expect(document.documentElement.classList.contains('dark')).toBe(false);
    expect(document.documentElement.dataset['theme']).toBe('light');
    expect(client.patchSettings).not.toHaveBeenCalled();
  });

  it('a reset that leaves the file without a theme never replaces a theme picked meanwhile', async () => {
    const client = fakeClient({ appearance: { theme: 'dark' } });
    stop = startApplyingSettings(client);
    await useAppSettingsStore.getState().load(client);
    // The reset's load is slow; the person picks System while it is in flight.
    let finishLoad: (file: AppSettings) => void = () => undefined;
    client.getSettings.mockImplementationOnce(() => new Promise<AppSettings>((resolve) => { finishLoad = resolve; }));
    const resetLoad = useAppSettingsStore.getState().load(client);
    setThemePreference('system');
    await vi.waitFor(() => expect(client.patchSettings).toHaveBeenCalledWith({ appearance: { theme: 'system' } }));
    finishLoad({});
    await resetLoad;
    expect(getStoredThemePreference()).toBe('system');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('system');
  });

  it('follows the browser locale when neither the file nor the copy sets the format', async () => {
    class EnUsDateTimeFormat {
      resolvedOptions(): { hourCycle: string } { return { hourCycle: 'h12' }; }
      formatToParts(): { type: string; value: string }[] {
        return [{ type: 'month', value: '12' }, { type: 'literal', value: '/' }, { type: 'day', value: '31' }, { type: 'literal', value: '/' }, { type: 'year', value: '2000' }];
      }
    }
    const real = Intl.DateTimeFormat;
    Object.defineProperty(Intl, 'DateTimeFormat', { value: EnUsDateTimeFormat, configurable: true, writable: true });
    try {
      const client = fakeClient({});
      stop = startApplyingSettings(client);
      await useAppSettingsStore.getState().load(client);
      // The format is resolved; the stamp itself is written by the real Intl, in the locale's words.
      Object.defineProperty(Intl, 'DateTimeFormat', { value: real, configurable: true, writable: true });
      // Local time, in a zone pinned for the test (UTC-5 all year): 21:07 UTC is 04:07 PM.
      vi.stubEnv('TZ', 'America/Bogota');
      expect(formatDateTimeStamp(Date.UTC(2026, 0, 5, 21, 7))).toBe('Jan 5, 2026 at 04:07 PM');
    } finally {
      Object.defineProperty(Intl, 'DateTimeFormat', { value: real, configurable: true, writable: true });
      vi.unstubAllEnvs();
    }
  });
});

describe('after a user change', () => {
  it('shows a reset density at once and writes the value in force to the copy', async () => {
    let saved: AppSettings = { appearance: { density: 'compact' } };
    const effective = (): EffectivePreferences => ({
      settings: { appearance: { density: saved.appearance?.density ?? 'comfortable' } }, sources: {},
      default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
    });
    const client = {
      getSettings: vi.fn(() => Promise.resolve(saved)),
      getEffectivePreferences: vi.fn(() => Promise.resolve(effective())),
      patchSettings: vi.fn((patch: AppSettings) => { saved = patch.appearance?.density === null ? {} : { ...saved, ...patch }; return Promise.resolve(saved); }),
    };
    stop = startApplyingSettings(client);
    await useAppSettingsStore.getState().load(client);
    expect(document.documentElement.dataset['density']).toBe('compact');
    await useAppSettingsStore.getState().patch(client, { appearance: { density: null } });
    expect(document.documentElement.dataset['density']).toBe('comfortable');
    expect(readPrefsCopy().density).toBe('comfortable');
  });

  it.each([
    ['motion in force', 'system', false, 240],
    ['Reduced chosen here', 'reduced', false, 0],
    ['the system asks for less motion', 'system', true, 0],
  ] as const)('motionDuration: %s', (_name, motion, systemReduces, expected) => {
    document.documentElement.dataset['motion'] = motion;
    vi.stubGlobal('matchMedia', (query: string) => ({ matches: systemReduces && query.includes('reduce') }));
    try {
      expect(motionDuration(240)).toBe(expected);
    } finally {
      vi.unstubAllGlobals();
      delete document.documentElement.dataset['motion'];
    }
  });
});

describe('date and time format', () => {
  // 2026-01-06 02:07:09 UTC: in the zone pinned here (UTC-5 all year) the local day is still Jan 5.
  const ms = Date.UTC(2026, 0, 6, 2, 7, 9);
  beforeEach(() => { vi.stubEnv('TZ', 'America/Bogota'); });
  afterEach(() => { vi.unstubAllEnvs(); });
  it.each<[DateTimeFormat, string, string, string]>([
    [{ hourCycle: 'h24', dateStyle: 'day_month_year' }, '5 Jan 2026 at 21:07', '21:07:09', '21:07'],
    [{ hourCycle: 'h12', dateStyle: 'day_month_year' }, '5 Jan 2026 at 09:07 PM', '09:07:09 PM', '09:07 PM'],
    [{ hourCycle: 'h24', dateStyle: 'month_day_year' }, 'Jan 5, 2026 at 21:07', '21:07:09', '21:07'],
    [{ hourCycle: 'h12', dateStyle: 'iso' }, '2026-01-05 at 09:07 PM', '09:07:09 PM', '09:07 PM'],
  ])('%o, in local time', (format, stamp, clock, tick) => {
    setDateTimeFormat(format);
    expect(formatDateTimeStamp(ms)).toBe(stamp);
    expect(formatClockTime(ms)).toBe(clock);
    expect(formatClockTime(ms, false)).toBe(tick);
    expect(formatDateTimeStamp(null)).toBe('—');
  });
});

function makeCompiledPack(overrides: Partial<CompiledThemePack> = {}): CompiledThemePack {
  return {
    id: 'kiln',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'hash_v1',
    stylesheet: '@layer pm-pack { :root[data-theme-pack="kiln"] { --primary: oklch(0.6 0.2 30); } }',
    assets: [{ id: 'mono', hash: 'abc123', media_type: 'font/woff2', path: '/api/themes/kiln/assets/abc123.woff2' }],
    preload_fonts: ['mono'],
    runtime: { slots: { 'nav.model': 'dock' } },
    ...overrides,
  };
}

function makeInstalledPack(pack: CompiledThemePack, overrides: Partial<InstalledThemePack> = {}): InstalledThemePack {
  return {
    manifest: {
      schema_version: 1, id: pack.id, name: 'Kiln', version: pack.version, author: 'Prometheon',
      core: { min: '0.1.0' }, contract: 1, modes: pack.modes, theme: 'theme.json', touches: ['tokens'],
    },
    compatibility: { status: 'compatible' },
    report: { applied: [{ layer: 'tokens', applied: 1 }], unknown: 0, unknown_names: [], aliased: 0, aliases: [], contrast: [], assets: [] },
    record: { installed_at_utc_ms: 1, confirmed_notice_hash: 'nh', content_hash: 'ch', origin: 'bundled' },
    compiled_hash: pack.compiled_hash,
    ...overrides,
  };
}

function fakeThemesClient(initial: CompiledThemePack | null) {
  let current: CompiledThemePack | null = initial;
  let installedOverride: Partial<InstalledThemePack> = {};
  const client: ThemesApiClient & { setCurrent: (next: CompiledThemePack | null, extra?: Partial<InstalledThemePack>) => void } = {
    setCurrent: (next, extra = {}) => { current = next; installedOverride = extra; },
    list: vi.fn(async (): Promise<ThemesListResponse> => ({
      core_version: '0.1.0', contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: current === null ? [] : [makeInstalledPack(current, installedOverride)],
    })),
    preview: vi.fn(),
    install: vi.fn(),
    get: vi.fn(async (id: string) => {
      if (current === null || current.id !== id) {
        throw new ThemesApiError(404, 'Not installed', [], { code: 'not_installed', id });
      }
      return makeInstalledPack(current, installedOverride);
    }),
    compiled: vi.fn(async (id: string) => {
      if (current === null || current.id !== id) {
        throw new ThemesApiError(404, 'Not installed', [], { code: 'not_installed', id });
      }
      return current;
    }),
    setRawCss: vi.fn(),
    remove: vi.fn(async () => { current = null; }),
    address: (path: string) => (path.startsWith('/api/themes/') ? `http://127.0.0.1:8421${path}` : null),
  };
  return client;
}

describe('theme pack and effects lifecycle (APPEARANCE-01)', () => {
  it('hydrates from the first-paint copy at once, syncs the default pack on fresh install, and strips raw_css_path from storage', async () => {
    const packWithRaw = makeCompiledPack({ raw_css_path: '/api/themes/kiln/raw/r1.css' });
    const themes = fakeThemesClient(packWithRaw);
    const settings = fakeClient({}, { appearance: { theme_pack: 'kiln', effects: 'reduced' } });
    stop = startApplyingSettings(settings, themes);
    await useAppSettingsStore.getState().load(settings);

    await vi.waitFor(() => expect(getActiveThemePack()?.compiled_hash).toBe('hash_v1'));
    expect(document.documentElement.dataset['themePack']).toBe('kiln');
    expect(document.documentElement.dataset['effects']).toBe('reduced');
    expect(readPrefsCopy().effects).toBe('reduced');
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)?.textContent).toContain('--primary');
    expect(document.head.querySelector('link[data-theme-preload="kiln"]')?.getAttribute('href')).toBe('http://127.0.0.1:8421/api/themes/kiln/assets/abc123.woff2');

    // First-paint copy is saved and NEVER stores raw_css_path.
    const rawSaved = localStorage.getItem(THEME_PACK_STORAGE_KEY);
    expect(rawSaved).toBeTruthy();
    expect(rawSaved).not.toContain('raw_css_path');
    expect(readThemePackCopy()?.id).toBe('kiln');
  });

  it('maps BUILTIN_THEME_ID ("base") to null without calling GET /api/themes/base (PACK-04 #10)', async () => {
    const cached = makeCompiledPack();
    writeThemePackCopy(cached);
    const themes = fakeThemesClient(cached);
    const settings = fakeClient({ appearance: { theme_pack: BUILTIN_THEME_ID } }, { appearance: { theme_pack: BUILTIN_THEME_ID } });
    stop = startApplyingSettings(settings, themes);
    expect(document.documentElement.dataset['themePack']).toBe('kiln');

    await useAppSettingsStore.getState().load(settings);
    await vi.waitFor(() => expect(getActiveThemePack()).toBeNull());
    expect(themes.get).not.toHaveBeenCalled();
    expect(document.documentElement.dataset['themePack']).toBeUndefined();
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).toBeNull();
    expect(localStorage.getItem(THEME_PACK_STORAGE_KEY)).toBeNull();
    expect(useThemePackStore.getState().activeFailure).toBeNull();
  });

  it('checks the active pack hash on window focus, updates on reinstall, and clears when removed outside the app', async () => {
    const v1 = makeCompiledPack({ compiled_hash: 'hash_v1' });
    writeThemePackCopy(v1);
    const themes = fakeThemesClient(v1);
    const settings = fakeClient({ appearance: { theme_pack: 'kiln' } }, { appearance: { theme_pack: 'kiln' } });
    stop = startApplyingSettings(settings, themes);
    await useAppSettingsStore.getState().load(settings);
    await vi.waitFor(() => expect(themes.get).toHaveBeenCalledTimes(1));
    // Hash already matches the hydrated boot copy, so /compiled was not fetched redundantly.
    expect(themes.compiled).not.toHaveBeenCalled();

    // Outside reinstall changes compiled_hash -> focus triggers fetch and rewrites copy & style.
    const v2 = makeCompiledPack({
      compiled_hash: 'hash_v2',
      stylesheet: '@layer pm-pack { :root[data-theme-pack="kiln"] { --primary: oklch(0.7 0.25 40); } }',
    });
    themes.setCurrent(v2);
    window.dispatchEvent(new Event('focus'));
    await vi.waitFor(() => expect(getActiveThemePack()?.compiled_hash).toBe('hash_v2'));
    expect(themes.compiled).toHaveBeenCalledTimes(1);
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)?.textContent).toContain('oklch(0.7 0.25 40)');
    expect(readThemePackCopy()?.compiled_hash).toBe('hash_v2');

    // Pack removed outside the app -> focus clears the stylesheet and first-paint copy.
    themes.setCurrent(null);
    window.dispatchEvent(new Event('focus'));
    await vi.waitFor(() => expect(getActiveThemePack()).toBeNull());
    expect(document.documentElement.dataset['themePack']).toBeUndefined();
    expect(document.getElementById(ACTIVE_THEME_STYLE_ID)).toBeNull();
    expect(localStorage.getItem(THEME_PACK_STORAGE_KEY)).toBeNull();
  });

  it('lets a one-mode pack decide the resolved mode while leaving the saved mode preference untouched', async () => {
    setThemePreference('light');
    const darkOnly = makeCompiledPack({ id: 'night', modes: ['dark'], compiled_hash: 'h_night' });
    const themes = fakeThemesClient(darkOnly);
    const settings = fakeClient({ appearance: { theme: 'light', theme_pack: 'night' } }, { appearance: { theme: 'light', theme_pack: 'night' } });
    stop = startApplyingSettings(settings, themes);
    await useAppSettingsStore.getState().load(settings);

    await vi.waitFor(() => expect(getActiveThemePack()?.id).toBe('night'));
    expect(document.documentElement.classList.contains('dark')).toBe(true);
    expect(document.documentElement.dataset['theme']).toBe('dark');
    expect(getStoredThemePreference()).toBe('light');
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('light');

    // Switching back to base restores the saved light mode.
    await useAppSettingsStore.getState().patch(settings, { appearance: { theme_pack: BUILTIN_THEME_ID } });
    await vi.waitFor(() => expect(getActiveThemePack()).toBeNull());
    expect(document.documentElement.classList.contains('dark')).toBe(false);
    expect(document.documentElement.dataset['theme']).toBe('light');
  });
});

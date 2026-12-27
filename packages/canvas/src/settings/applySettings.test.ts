import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, EffectivePreferences } from '@prometheon/contracts';
import { useAppSettingsStore, useNavigationStore } from '@prometheon/domain';
import { THEME_STORAGE_KEY, getStoredThemePreference, setThemePreference } from '@prometheon/ui';
import {
  formatClockTime,
  formatDateTimeStamp,
  setDateTimeFormat,
} from '../session/sessionFormatters';
import type { DateTimeFormat } from '../session/sessionFormatters';
import { PREFS_STORAGE_KEY, motionDuration, readPrefsCopy, startApplyingSettings } from './applySettings';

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
  setThemePreference('light');
  useNavigationStore.getState().resetNavigation();
  useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {} });
});

afterEach(() => {
  stop?.();
  stop = null;
  setDateTimeFormat({ hourCycle: 'h24', dateStyle: 'day_month_year' });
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

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, EffectivePreferences } from '@prometheon/contracts';
import { useAppSettingsStore, useNavigationStore } from '@prometheon/domain';
import { THEME_STORAGE_KEY, getStoredThemePreference, setThemePreference } from '@prometheon/ui';
import {
  formatClockTime,
  formatDateTimeStamp,
  formatLocalDateTimeStamp,
  formatTimelineTick,
  setDateTimeFormat,
} from '../session/sessionFormatters';
import type { DateTimeFormat } from '../session/sessionFormatters';
import { PREFS_STORAGE_KEY, motionDuration, readPrefsCopy, startApplyingSettings } from './applySettings';

function fakeClient(file: AppSettings) {
  let saved = file;
  const effective: EffectivePreferences = {
    settings: {}, sources: {}, default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
  };
  return {
    getSettings: vi.fn(() => Promise.resolve(saved)),
    getEffectivePreferences: vi.fn(() => Promise.resolve(effective)),
    patchSettings: vi.fn((patch: AppSettings) => {
      saved = { ...saved, ...patch };
      return Promise.resolve(saved);
    }),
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
    ['the file wins over the copy', { appearance: { theme: 'dark', density: 'compact' }, start_page: 'flows' }, 'dark', 'compact', 'flows'],
    ['a key the file lacks keeps the copy', {}, 'system', 'comfortable', 'library'],
  ] as const)('%s', async (_name, file, theme, density, startPage) => {
    localStorage.setItem(THEME_STORAGE_KEY, 'system');
    localStorage.setItem(PREFS_STORAGE_KEY, JSON.stringify({ density: 'comfortable', start_page: 'library' }));
    const client = fakeClient(file);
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
    expect(client.patchSettings).toHaveBeenCalledWith({ appearance: { density: 'compact', theme: 'dark' } });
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
      expect(formatDateTimeStamp(Date.UTC(2026, 0, 5, 21, 7))).toBe('Jan 5, 2026 at 09:07 PM');
    } finally {
      Object.defineProperty(Intl, 'DateTimeFormat', { value: real, configurable: true, writable: true });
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
  // 2026-01-05 21:07:09 UTC
  const ms = Date.UTC(2026, 0, 5, 21, 7, 9);
  it.each<[DateTimeFormat, string, string, string]>([
    [{ hourCycle: 'h24', dateStyle: 'day_month_year' }, '5 Jan 2026 at 21:07', '21:07:09', '21:07'],
    [{ hourCycle: 'h12', dateStyle: 'day_month_year' }, '5 Jan 2026 at 09:07 PM', '09:07:09 PM', '09:07 PM'],
    [{ hourCycle: 'h24', dateStyle: 'month_day_year' }, 'Jan 5, 2026 at 21:07', '21:07:09', '21:07'],
    [{ hourCycle: 'h12', dateStyle: 'iso' }, '2026-01-05 at 09:07 PM', '09:07:09 PM', '09:07 PM'],
  ])('%o', (format, stamp, clock, tick) => {
    setDateTimeFormat(format);
    expect(formatDateTimeStamp(ms)).toBe(stamp);
    expect(formatClockTime(ms)).toBe(clock);
    expect(formatTimelineTick(ms)).toBe(tick);
    const local = new Date(ms);
    expect(formatLocalDateTimeStamp(ms)).toContain(String(local.getFullYear()));
    expect(formatDateTimeStamp(null)).toBe('—');
  });
});

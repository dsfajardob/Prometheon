import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, EffectivePreferences, ProjectId } from '@prometheon/contracts';
import { useAppSettingsStore } from './settingsStore';
import { Spec002ApiError } from './wireHelpers';
import { parseAppSettings } from './workerApiClient';

function effective(settings: AppSettings): EffectivePreferences {
  return {
    settings,
    sources: { 'appearance.theme': settings.appearance?.theme === 'dark' ? 'user' : 'app_default' },
    default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
  };
}

function fakeClient(saved: AppSettings) {
  let current = saved;
  return {
    getSettings: vi.fn(async () => current),
    getEffectivePreferences: vi.fn(async (_projectId: ProjectId | null) => effective(current)),
    patchSettings: vi.fn(async (patch: AppSettings) => {
      if (patch.stall_warn_minutes === 0) {
        throw new Spec002ApiError(422, 'Settings validation failed', [{ field: 'stall_warn_minutes', code: 'invalid_field', message: 'Must be at least 1' }]);
      }
      const next: Record<string, unknown> = { ...current, ...patch };
      for (const [key, value] of Object.entries(patch)) if (value === null) delete next[key];
      current = parseAppSettings(next, 'settings');
      return current;
    }),
  };
}

describe('useAppSettingsStore', () => {
  beforeEach(() => {
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  });

  it('parses every settings key, including the ones it dropped before', () => {
    const raw = {
      after_restart: 'auto_resume', concurrency: { global_max_workers: 2, per_harness_caps: { claude: 1 } }, keep_awake_while_running: true,
      profile: { display_name: 'Ada' }, locale: { language: 'qps', hour_cycle: 'h24', date_style: 'iso' }, start_page: 'flows',
      default_cli: { harness_id: 'claude', model: null }, default_yolo: { auto_resolve_gates: ['approve_card'] },
      appearance: { theme: 'dark', density: 'compact', theme_pack: 'kiln', effects: 'reduced', raw_theme_css: false }, notifications: { enabled: true, kinds: ['needs_you'] }, confirmations: { skip: ['delete_flow'] },
      setup_completed: true,
    };
    expect(parseAppSettings(raw, 'settings')).toEqual(raw);
    expect(parseAppSettings({ setup_completed: null }, 'settings')).toEqual({ setup_completed: null });
    expect(() => parseAppSettings({ setup_completed: 'yes' }, 'settings')).toThrow('settings.setup_completed');
    expect(() => parseAppSettings({ appearance: { theme: 'neon' } }, 'settings')).toThrow('settings.appearance.theme');
    expect(() => parseAppSettings({ appearance: { effects: 'turbo' } }, 'settings')).toThrow('settings.appearance.effects');
  });

  it('loads settings and effective preferences, and keeps a project beside the user', async () => {
    const client = fakeClient({ appearance: { theme: 'dark' } });
    await useAppSettingsStore.getState().load(client);
    await useAppSettingsStore.getState().loadForProject(client, 'prj_1');
    const state = useAppSettingsStore.getState();
    expect(state.settings).toEqual({ appearance: { theme: 'dark' } });
    expect(state.effective?.sources['appearance.theme']).toBe('user');
    expect(Object.keys(state.projectEffective)).toEqual(['prj_1']);
    expect(client.getEffectivePreferences).toHaveBeenCalledWith('prj_1');

    // Check again (a second load) reads the loaded project again too.
    client.getEffectivePreferences.mockClear();
    await useAppSettingsStore.getState().load(client);
    expect(client.getEffectivePreferences.mock.calls).toEqual([[null], ['prj_1']]);
    expect(Object.keys(useAppSettingsStore.getState().projectEffective)).toEqual(['prj_1']);
  });

  it.each([
    ['a partial patch sends only changed keys', { appearance: { theme: 'dark' as const }, start_page: 'flows' as const }, { start_page: 'flows' }, { appearance: { theme: 'dark' }, start_page: 'flows' }],
    ['a reset through null removes the key', { appearance: null }, { appearance: null }, {}],
  ])('%s', async (_name, changes: AppSettings, sent, saved) => {
    const client = fakeClient({ appearance: { theme: 'dark' } });
    await useAppSettingsStore.getState().load(client);
    expect(await useAppSettingsStore.getState().patch(client, changes)).toBe(true);
    expect(client.patchSettings).toHaveBeenCalledWith(sent);
    expect(useAppSettingsStore.getState().settings).toEqual(saved);
    expect(useAppSettingsStore.getState().effective?.settings).toEqual(saved);
    expect(client.getEffectivePreferences).toHaveBeenCalledTimes(2);
  });

  it('keeps the last saved value and records the refusal under its field', async () => {
    const client = fakeClient({ stall_warn_minutes: 5 });
    await useAppSettingsStore.getState().load(client);
    expect(await useAppSettingsStore.getState().patch(client, { stall_warn_minutes: 0 })).toBe(false);
    const state = useAppSettingsStore.getState();
    expect(state.settings).toEqual({ stall_warn_minutes: 5 });
    expect(state.fieldErrors).toEqual({ stall_warn_minutes: 'Must be at least 1' });
  });
});

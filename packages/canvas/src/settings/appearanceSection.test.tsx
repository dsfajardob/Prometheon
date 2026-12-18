import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AppSettings, AppearancePreferences, EffectivePreferences } from '@prometheon/contracts';
import { useAppSettingsStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { PageContainer } from '@prometheon/ui';
import AppearanceSection from './AppearanceSection';
import { startApplyingSettings } from './applySettings';
import { appearanceSectionPlugin } from './builtinSections';
import { SettingsClientsContext } from './SettingsPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

/** The appearance group merged key by key, as PATCH /api/settings does; `null` removes a key. */
function mergeAppearance(prev: AppearancePreferences | null | undefined, next: AppearancePreferences | null | undefined): AppearancePreferences {
  const theme = next?.theme === undefined ? prev?.theme : next.theme;
  const density = next?.density === undefined ? prev?.density : next.density;
  const motion = next?.motion === undefined ? prev?.motion : next.motion;
  return { ...(theme != null ? { theme } : {}), ...(density != null ? { density } : {}), ...(motion != null ? { motion } : {}) };
}

function fakeClient(initial: AppSettings): { client: WorkerApiClient; patch: ReturnType<typeof vi.fn> } {
  let current: AppSettings = initial;
  const patch = vi.fn((body: AppSettings) => {
    current = { ...current, appearance: mergeAppearance(current.appearance, body.appearance) };
    return Promise.resolve(current);
  });
  const effective = (): EffectivePreferences => ({ settings: current, sources: {}, default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false } });
  const client: WorkerApiClient = {
    getSettings: vi.fn(() => Promise.resolve(current)), getEffectivePreferences: vi.fn(() => Promise.resolve(effective())), patchSettings: patch,
    checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
  return { client, patch };
}

describe('Appearance section (1440x900)', () => {
  let stop: () => void = () => undefined;
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    localStorage.clear();
    delete document.documentElement.dataset['density'];
    delete document.documentElement.dataset['motion'];
  });
  afterEach(() => { stop(); cleanup(); vi.restoreAllMocks(); });

  it('saves theme, density and motion on change, applies the root attributes, and Reset removes only its key', async () => {
    const { client, patch } = fakeClient({ appearance: { density: 'comfortable' } });
    useAppSettingsStore.setState({ settings: { appearance: { density: 'comfortable' } }, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
    stop = startApplyingSettings(client);
    render(
      <SettingsClientsContext.Provider value={{ workerClient: client }}>
        <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </SettingsClientsContext.Provider>,
    );
    fireEvent.change(screen.getByTestId('settings-density-select'), { target: { value: 'compact' } });
    await waitFor(() => { expect(document.documentElement.dataset['density']).toBe('compact'); });
    expect(patch).toHaveBeenLastCalledWith({ appearance: { density: 'compact' } });
    fireEvent.change(screen.getByTestId('settings-motion-select'), { target: { value: 'reduced' } });
    await waitFor(() => { expect(document.documentElement.dataset['motion']).toBe('reduced'); });
    fireEvent.click(screen.getByTestId('theme-option-dark'));
    await waitFor(() => { expect(useAppSettingsStore.getState().settings.appearance?.theme).toBe('dark'); });
    fireEvent.click(screen.getByTestId('settings-motion-reset'));
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ appearance: { motion: null } }); });
    expect(useAppSettingsStore.getState().settings.appearance).toEqual({ density: 'compact', theme: 'dark' });
    expect(screen.queryByTestId('settings-motion-reset')).toBeNull();
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('marks the page column that compact density targets and lists its rows at order 30', () => {
    render(<PageContainer testId="page">x</PageContainer>);
    expect(screen.getByTestId('page').classList.contains('prometheon-page')).toBe(true);
    expect(appearanceSectionPlugin.order).toBe(30);
    expect(appearanceSectionPlugin.searchEntries?.().map((e) => e.id)).toEqual(['theme', 'density', 'motion']);
  });
});

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, EffectivePreferences } from '@prometheon/contracts';
import { useAppSettingsStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { getLocale, setLocale } from '@prometheon/ui';
import { FlowWorkbench } from './FlowWorkbench';
import { startApplyingSettings } from './settings/applySettings';
import PersonalSection from './settings/PersonalSection';
import { SettingsClientsContext } from './settings/SettingsPage';

const flush = async (): Promise<void> => { await act(async () => { await new Promise((r) => { setTimeout(r, 0); }); }); };

function workerClient(start: AppSettings): WorkerApiClient & { readonly patchSettings: ReturnType<typeof vi.fn> } {
  let current = start;
  const effective = (): EffectivePreferences => ({ settings: current, sources: {}, default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false } });
  return {
    getSettings: vi.fn(() => Promise.resolve(current)), getEffectivePreferences: vi.fn(() => Promise.resolve(effective())),
    patchSettings: vi.fn((patch: AppSettings) => { current = { ...current, ...patch }; return Promise.resolve(current); }),
    checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
}

beforeEach(() => {
  vi.stubGlobal('fetch', () => Promise.reject(new TypeError('no daemon in tests')));
  localStorage.clear();
  setLocale('en');
  useNavigationStore.getState().resetNavigation();
  useSessionStore.getState().setSessions([]);
  useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); setLocale('en'); });

describe('the shell speaks English or Spanish (LANGUAGE-03)', () => {
  it('switches the sidebar, footer, palette, Home and Glossary at once from the palette', async () => {
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    await flush();
    const copy = (): readonly (string | null)[] => [
      screen.getByTestId('nav-item-home').textContent,
      screen.getByTestId('nav-item-settings').getAttribute('aria-label'),
      screen.getByTestId('sidebar-server-status').getAttribute('aria-label'),
      screen.getByTestId('home-new-session-button').textContent,
    ];
    expect(copy()).toEqual(['Home', 'Settings', expect.stringMatching(/^Local server: /u), 'New session']);
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    fireEvent.click(screen.getByTestId('palette-language-es'));
    expect(getLocale()).toBe('es');
    expect(copy()).toEqual(['Inicio', 'Ajustes', expect.stringMatching(/^Servidor local: /u), 'Nueva sesión']);
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    const palette = screen.getByTestId('global-command-palette');
    expect(within(palette).getByTestId('palette-page-glossary').textContent).toBe('Glosario');
    expect(within(palette).getByTestId('palette-language-en').textContent).toBe('Cambiar a inglés (English)');
    fireEvent.click(within(palette).getByTestId('palette-page-glossary'));
    expect(screen.getAllByRole('heading', { level: 1 }).map((h) => h.textContent)).toEqual(['Glosario']);
    expect(screen.getByTestId('glossary-term-round').textContent).toContain('Una pasada por un bucle.');
  });

  it('keeps the picked language in Settings > Personal, Reset follows the browser, and a load applies the saved one', async () => {
    const client = workerClient({});
    render(<SettingsClientsContext.Provider value={{ workerClient: client }}><PersonalSection onDirtyChange={vi.fn()} focusedEntryId={null} /></SettingsClientsContext.Provider>);
    fireEvent.change(screen.getByTestId('settings-language-select'), { target: { value: 'es' } });
    expect(client.patchSettings).toHaveBeenLastCalledWith({ locale: { language: 'es' } });
    expect(screen.getByTestId('settings-time-format-select').closest('[data-testid="settings-time-format"]')?.textContent).toContain('Formato de hora');
    await flush();
    fireEvent.click(screen.getByTestId('settings-language-reset'));
    expect(client.patchSettings).toHaveBeenLastCalledWith({ locale: { language: null } });
    expect(getLocale()).toBe('en');
    cleanup();

    const stop = startApplyingSettings(workerClient({ locale: { language: 'es' } }));
    await useAppSettingsStore.getState().load(workerClient({ locale: { language: 'es' } }));
    expect(getLocale()).toBe('es');
    stop();
  });
});

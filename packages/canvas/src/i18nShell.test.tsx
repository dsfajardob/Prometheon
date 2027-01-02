import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AppSettings, EffectivePreferences, InstalledLanguagePack, LanguageCatalogResponse } from '@prometheon/contracts';
import { useAppSettingsStore, useLanguagesStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { LanguagesApiClient, WorkerApiClient } from '@prometheon/domain';
import { getLocale, setLanguagePack, setLocale } from '@prometheon/ui';
import { FlowWorkbench } from './FlowWorkbench';
import { startApplyingSettings } from './settings/applySettings';
import { LanguagesClientContext } from './settings/LanguagePacksPanel';
import PersonalSection from './settings/PersonalSection';
import { SettingsClientsContext } from './settings/SettingsPage';

const flush = async (): Promise<void> => { await act(async () => { await new Promise((r) => { setTimeout(r, 0); }); }); };

/** A made-up pack: `qps` is a private-use code, so the core's tests read no real language. */
const CATALOG: LanguageCatalogResponse = {
  language: 'qps', name: 'Pseudo', version: '1.0.0', messages_hash: 'h1',
  messages: {
    'shell.page.home': '[Home]', 'shell.page.settings': '[Settings]', 'shell.page.glossary': '[Glossary]',
    'shell.server.connecting': '[Local server: connecting]', 'shell.server.offline': '[Local server: not reachable]',
    'palette.newSession': '[New session]', 'glossary.round.explanation': '[One pass through a loop.]',
    'settings.personal.timeFormat': '[Time format]',
  },
};

const PACK: InstalledLanguagePack = {
  manifest: { schema_version: 1, language: 'qps', name: 'Pseudo', version: '1.0.0', author: 'Pat', core: { min: '0.1.0' }, catalog: 'qps.json' },
  compatibility: { status: 'compatible' },
  report: { english_keys: 10, translated: 8, missing: 2, missing_keys: [], unknown: 0, unknown_keys: [], mismatched: 0, placeholder_mismatches: [] },
  record: { installed_at_utc_ms: 1, confirmed_notice_hash: 'n', content_hash: 'c' },
};

function languagesClient(): LanguagesApiClient {
  return {
    list: vi.fn(() => Promise.resolve({ core_version: '0.9.0', builtin: { language: 'en', name: 'English', keys: 10 }, installed: [PACK] })),
    catalog: vi.fn(() => Promise.resolve(CATALOG)),
    preview: vi.fn(() => Promise.reject(new Error('unused'))), install: vi.fn(() => Promise.reject(new Error('unused'))),
    get: vi.fn(() => Promise.resolve(PACK)), remove: vi.fn(() => Promise.resolve()),
  };
}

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
  setLanguagePack(null);
  setLocale(null);
  useLanguagesStore.setState({ list: null, error: null });
  useNavigationStore.getState().resetNavigation();
  useSessionStore.getState().setSessions([]);
  useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); setLanguagePack(null); setLocale(null); });

describe('the shell speaks the chosen language (LANGUAGE-03, C2)', () => {
  it('switches the sidebar, footer, Home and Glossary at once, and every gap reads in English', async () => {
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    await flush();
    const copy = (): readonly (string | null)[] => [
      screen.getByTestId('nav-item-home').textContent,
      screen.getByTestId('nav-item-settings').getAttribute('aria-label'),
      screen.getByTestId('sidebar-server-status').getAttribute('aria-label'),
      screen.getByTestId('home-new-session-button').textContent,
    ];
    expect(copy()).toEqual(['Home', 'Settings', expect.stringMatching(/^Local server: /u), 'New session']);
    act(() => { setLanguagePack(CATALOG); setLocale('qps'); });
    expect(copy()).toEqual(['[Home]', '[Settings]', expect.stringMatching(/^\[Local server: /u), '[New session]']);
    expect(document.documentElement.lang).toBe('qps');
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    const palette = await screen.findByTestId('global-command-palette');
    expect(within(palette).getByTestId('palette-page-glossary').textContent).toBe('[Glossary]');
    expect(within(palette).queryByTestId('palette-language-en')).toBeNull();
    fireEvent.click(within(palette).getByTestId('palette-page-glossary'));
    expect(screen.getAllByRole('heading', { level: 1 }).map((h) => h.textContent)).toEqual(['[Glossary]']);
    expect(screen.getByTestId('glossary-term-round').textContent).toContain('[One pass through a loop.]');
    // A message the pack lacks reads in English, never as its key.
    expect(screen.getByTestId('glossary-term-round').textContent).toContain('Round');
  });

  it('keeps the picked language in Settings > Personal, Reset follows the browser, and a load applies the saved one', async () => {
    const client = workerClient({});
    const languages = languagesClient();
    render(
      <SettingsClientsContext.Provider value={{ workerClient: client }}>
        <LanguagesClientContext.Provider value={languages}>
          <PersonalSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </LanguagesClientContext.Provider>
      </SettingsClientsContext.Provider>,
    );
    await flush();
    fireEvent.change(screen.getByTestId('settings-language-select'), { target: { value: 'qps' } });
    await flush();
    expect(languages.catalog).toHaveBeenCalledWith('qps');
    expect(client.patchSettings).toHaveBeenLastCalledWith({ locale: { language: 'qps' } });
    expect(getLocale()).toBe('qps');
    expect(screen.getByTestId('settings-time-format').textContent).toContain('[Time format]');
    fireEvent.click(screen.getByTestId('settings-language-reset'));
    expect(client.patchSettings).toHaveBeenLastCalledWith({ locale: { language: null } });
    expect(getLocale()).toBe('en');
    cleanup();

    // A fresh start: the saved tag's served words are fetched and shown.
    setLanguagePack(null);
    useLanguagesStore.setState({ list: null, error: null });
    const saved = workerClient({ locale: { language: 'qps' } });
    const stop = startApplyingSettings(saved, languagesClient());
    await useAppSettingsStore.getState().load(saved);
    await flush();
    expect(getLocale()).toBe('qps');
    stop();
  });
});

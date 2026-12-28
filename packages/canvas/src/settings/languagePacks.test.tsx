import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Mock } from 'vitest';
import type {
  AppSettings, EffectivePreferences, ExtensionCompatibility, InstalledLanguagePack, LanguageCatalogResponse, LanguagePackPreview, LanguagesListResponse,
} from '@prometheon/contracts';
import { useAppSettingsStore, useLanguagesStore } from '@prometheon/domain';
import type { LanguagesApiClient, WorkerApiClient } from '@prometheon/domain';
import { LANGUAGE_PACK_STORAGE_KEY, LOCALE_STORAGE_KEY, getLanguagePack, getLocale, setLanguagePack, setLocale, syncLocaleFromStorage } from '@prometheon/ui';
import { startApplyingSettings, wantedLanguagePack } from './applySettings';
import { LanguagesClientContext } from './LanguagePacksPanel';
import { PackNotice } from './PackNotice';
import PersonalSection from './PersonalSection';
import { SettingsClientsContext } from './SettingsPage';

/** The page whose inline boot script paints the first frame. */
const INDEX_HTML = Object.values(import.meta.glob<string>('../../index.html', { query: '?raw', import: 'default', eager: true }))[0] ?? '';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

/** Made-up packs: `qps`, `qpt` and `qpu` are private-use codes, so the core's tests read no real language. */
function pack(language: string, name: string, compatibility: ExtensionCompatibility = { status: 'compatible' }): InstalledLanguagePack {
  return {
    manifest: { schema_version: 1, language, name, version: '1.2.0', author: 'Pat', core: { min: '0.1.0' }, catalog: `${language}.json` },
    compatibility,
    report: { english_keys: 10, translated: 8, missing: 2, missing_keys: [], unknown: 0, unknown_keys: [], mismatched: 0, placeholder_mismatches: [] },
    record: { installed_at_utc_ms: 1, confirmed_notice_hash: 'n', content_hash: 'c' },
  };
}

const PSEUDO = pack('qps', 'Pseudo');
const NEWER = pack('qpt', 'Pseudo Two', { status: 'needs_newer_core', core: '0.9.0', min: '9.0.0' });
const listOf = (...installed: InstalledLanguagePack[]): LanguagesListResponse => ({ core_version: '0.9.0', builtin: { language: 'en', name: 'English', keys: 10 }, installed });

const CATALOG: LanguageCatalogResponse = {
  language: 'qps', name: 'Pseudo', version: '1.2.0', messages_hash: 'h1',
  messages: { 'settings.personal.timeFormat': '[Time format]', 'language.packs.title': '[Language packs]' },
};

const PREVIEW: LanguagePackPreview = {
  manifest: { ...PSEUDO.manifest, language: 'qpu', name: 'Pseudo Three', version: '2.0.0', author: 'Robin', catalog: 'qpu.json' },
  compatibility: { status: 'compatible' }, report: { ...PSEUDO.report, unknown: 1 },
  notice: { language: 'qpu', name: 'Pseudo Three', version: '2.0.0', author: 'Robin', reviewed_by_prometheon: false, notice_hash: 'notice-1' },
  replaces_version: '1.0.0', unchanged: false,
};

type Fake = { readonly [K in keyof LanguagesApiClient]: Mock<LanguagesApiClient[K]> };

function languagesClient(list: LanguagesListResponse, preview: LanguagePackPreview = PREVIEW): Fake {
  return {
    list: vi.fn(() => Promise.resolve(list)),
    catalog: vi.fn(() => Promise.resolve(CATALOG)),
    preview: vi.fn(() => Promise.resolve(preview)),
    install: vi.fn(() => Promise.resolve(PSEUDO)),
    get: vi.fn(() => Promise.resolve(PSEUDO)),
    remove: vi.fn(() => Promise.resolve()),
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

const flush = async (): Promise<void> => { await act(async () => { await new Promise((r) => { setTimeout(r, 0); }); }); };

function renderPersonal(languages: LanguagesApiClient, settings: AppSettings = {}): ReturnType<typeof workerClient> {
  const client = workerClient(settings);
  useAppSettingsStore.setState({ settings, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  render(
    <SettingsClientsContext.Provider value={{ workerClient: client }}>
      <LanguagesClientContext.Provider value={languages}>
        <PersonalSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </LanguagesClientContext.Provider>
    </SettingsClientsContext.Provider>,
  );
  return client;
}

const options = (): readonly (readonly [string | null, string, boolean])[] =>
  within(screen.getByTestId('settings-language-select')).getAllByRole('option')
    .map((o) => [o.textContent, o.getAttribute('value') ?? '', o.hasAttribute('disabled')] as const);

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  localStorage.clear();
  setLanguagePack(null);
  setLocale(null);
  useLanguagesStore.setState({ list: null, error: null });
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); setLanguagePack(null); setLocale(null); });

describe('installed languages in Settings > Personal (C2, 1440x900)', () => {
  it('lists English and the installed packs under their own names; one this version cannot use is listed and cannot be chosen', async () => {
    const languages = languagesClient(listOf(PSEUDO, NEWER));
    const settings = renderPersonal(languages);
    await flush();
    expect(options()).toEqual([
      ['English', 'en', false], ['Pseudo', 'qps', false], ['Pseudo Two · needs Prometheon 9.0.0 or newer', 'qpt', true],
    ]);
    expect(screen.getByTestId('language-pack-note-qpt').textContent).toBe('needs Prometheon 9.0.0 or newer');
    expect(screen.getByTestId('language-pack-qps').textContent).toContain('1.2.0 · by Pat · 8 of 10 messages translated');

    // The pack's words are fetched first, then the switch shows at once and is saved.
    fireEvent.change(screen.getByTestId('settings-language-select'), { target: { value: 'qps' } });
    await flush();
    expect(languages.catalog).toHaveBeenCalledWith('qps');
    expect(getLocale()).toBe('qps');
    expect(settings.patchSettings).toHaveBeenLastCalledWith({ locale: { language: 'qps' } });
    expect(screen.getByTestId('settings-time-format').textContent).toContain('[Time format]');
    expect(screen.getByTestId('language-pack-in-use-qps')).toBeDefined();
    expect(JSON.parse(localStorage.getItem(LANGUAGE_PACK_STORAGE_KEY) ?? '{}')).toMatchObject({ language: 'qps', messages_hash: 'h1' });
    expect(screen.getByTestId('language-packs').innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });

  it('a saved tag with no usable pack shows English and is kept, and the picker says it is not installed', async () => {
    const languages = languagesClient(listOf(NEWER));
    renderPersonal(languages, { locale: { language: 'qpt' } });
    setLocale('qpt');
    await flush();
    expect(getLocale()).toBe('en');
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('qpt');
    expect(screen.getByTestId('settings-language-select')).toHaveProperty('value', 'qpt');

    cleanup();
    useLanguagesStore.setState({ list: listOf() });
    renderPersonal(languagesClient(listOf()), { locale: { language: 'qpv' } });
    await flush();
    expect(options()).toEqual([['English', 'en', false], ['qpv, not installed', 'qpv', true]]);
    expect(screen.getByTestId('language-packs-empty').textContent).toBe('No language is installed. English is built in.');
  });

  it('install shows the notice and the report before anything is written, then sends the confirmed notice', async () => {
    const languages = languagesClient(listOf(PSEUDO));
    renderPersonal(languages);
    await flush();
    const file = new File([JSON.stringify({ manifest: PSEUDO.manifest, catalog: { 'language.label': '[Language]' } })], 'qpu.prometheon-language-pack.json', { type: 'application/json' });
    fireEvent.change(screen.getByTestId('language-packs-file'), { target: { files: [file] } });
    const notice = await screen.findByTestId('language-notice');
    expect(languages.preview).toHaveBeenCalledWith({ kind: 'inline', pack: { manifest: { ...PSEUDO.manifest, english_name: null, homepage: null, license: null, core: { min: '0.1.0', max: null } }, catalog: { 'language.label': '[Language]' } } });
    expect(languages.install).not.toHaveBeenCalled();
    expect(within(notice).getByRole('heading').textContent).toBe('Install Pseudo Three?');
    expect(screen.getByTestId('language-notice-version').textContent).toBe('2.0.0');
    expect(screen.getByTestId('language-notice-identifier').textContent).toBe('qpu');
    expect(notice.textContent).toContain('Language pack · 2.0.0 · qpu');
    expect(screen.getByTestId('language-notice-author').textContent).toBe('Made by Robin.');
    expect(screen.getByTestId('language-notice-not-reviewed').textContent).toBe('Prometheon did not make this translation and has not reviewed it.');
    const report = screen.getByTestId('language-notice-report').textContent;
    expect(report).toContain('8 of 10 messages are translated; the others read in English.');
    expect(report).toContain('1 of its messages are not used by this version and are left out.');
    expect(report).toContain('It replaces the installed version 1.0.0.');
    expect(notice.innerHTML).not.toMatch(FORBIDDEN_CLASSES);

    fireEvent.click(screen.getByTestId('language-notice-install'));
    await flush();
    expect(languages.install).toHaveBeenCalledWith({
      source: languages.preview.mock.calls[0]?.[0], confirmed_notice_hash: 'notice-1', replace: true,
    });
    expect(languages.list).toHaveBeenCalledTimes(2);
    expect(screen.queryByTestId('language-notice')).toBeNull();
    expect(screen.getByTestId('language-packs-message').textContent).toBe('Pseudo Three is installed. Choose it under Language.');
  });

  it('a pack this version cannot take is shown with why, and offers no Install', async () => {
    const languages = languagesClient(listOf(), { ...PREVIEW, compatibility: { status: 'needs_newer_core', core: '0.9.0', min: '9.0.0' }, replaces_version: null });
    renderPersonal(languages);
    await flush();
    fireEvent.change(screen.getByTestId('language-packs-file'), { target: { files: [new File([JSON.stringify({ manifest: PSEUDO.manifest, catalog: {} })], 'p.json')] } });
    await screen.findByTestId('language-notice');
    expect(screen.getByTestId('language-notice-compatibility').textContent).toBe('It needs Prometheon 9.0.0 or newer, and this is 0.9.0, so it cannot be installed.');
    expect(screen.queryByTestId('language-notice-install')).toBeNull();
    fireEvent.click(screen.getByTestId('language-notice-cancel'));
    expect(languages.install).not.toHaveBeenCalled();
    // A file that is not a pack is refused before the daemon is asked.
    fireEvent.change(screen.getByTestId('language-packs-file'), { target: { files: [new File(['not json'], 'p.json')] } });
    await waitFor(() => { expect(screen.getByTestId('language-packs-message').textContent).not.toBe(''); });
    expect(languages.preview).toHaveBeenCalledTimes(1);
  });

  it('installs from a local folder picked through FolderPickerModal after showing the notice and tag', async () => {
    const languages = languagesClient(listOf());
    const browse = vi.fn(() => Promise.resolve({
      current_path: '/packs/qpu', parent_path: '/packs', is_writable_on_disk: true, shortcuts: [], entries: [],
    }));
    const client = workerClient({});
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
    render(
      <SettingsClientsContext.Provider value={{ workerClient: client, onBrowseDirectory: browse }}>
        <LanguagesClientContext.Provider value={languages}>
          <PersonalSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </LanguagesClientContext.Provider>
      </SettingsClientsContext.Provider>,
    );
    await flush();
    fireEvent.click(screen.getByTestId('language-packs-choose-folder'));
    const picker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => { expect(within(picker).getByTestId('folder-picker-confirm').hasAttribute('disabled')).toBe(false); });
    fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));
    const notice = await screen.findByTestId('language-notice');
    expect(languages.preview).toHaveBeenCalledWith({ kind: 'folder', path: '/packs/qpu' });
    expect(screen.getByTestId('language-notice-identifier').textContent).toBe('qpu');
    expect(languages.install).not.toHaveBeenCalled();
    expect(notice.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
    fireEvent.click(screen.getByTestId('language-notice-install'));
    await flush();
    expect(languages.install).toHaveBeenCalledWith({
      source: { kind: 'folder', path: '/packs/qpu' }, confirmed_notice_hash: 'notice-1', replace: true,
    });
  });

  it('removing the pack in use shows English at once and keeps the saved tag', async () => {
    let answerList: (list: LanguagesListResponse) => void = () => undefined;
    const languages = languagesClient(listOf(PSEUDO));
    renderPersonal(languages, { locale: { language: 'qps' } });
    await flush();
    act(() => { setLanguagePack(CATALOG); setLocale('qps'); });
    expect(screen.getByTestId('language-packs').textContent).toContain('[Language packs]');
    // The list after the removal is slow: English must not wait for it.
    languages.list.mockImplementation(() => new Promise((resolve) => { answerList = resolve; }));
    fireEvent.click(screen.getByTestId('language-pack-menu-qps'));
    fireEvent.click(screen.getByTestId('language-pack-remove-qps'));
    fireEvent.click(within(screen.getByTestId('language-pack-remove-dialog')).getByTestId('language-pack-remove-confirm'));
    await flush();
    expect(languages.remove).toHaveBeenCalledWith('qps');
    expect(getLocale()).toBe('en');
    expect(getLanguagePack()).toBeNull();
    expect(localStorage.getItem(LANGUAGE_PACK_STORAGE_KEY)).toBeNull();
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('qps');
    expect(screen.getByTestId('language-packs').textContent).toContain('Language packs');
    await act(async () => { answerList(listOf()); await Promise.resolve(); });
    expect(options()).toEqual([['English', 'en', false], ['qps, not installed', 'qps', true]]);
  });
});

describe('the language shown on start (C2)', () => {
  it('picks the saved tag\'s usable pack, else the one the browser asks for, else English', () => {
    const list = listOf(PSEUDO, NEWER, pack('qpu-XA', 'Pseudo Region'));
    expect(wantedLanguagePack(list, 'qps')?.manifest.language).toBe('qps');
    expect(wantedLanguagePack(list, 'qpt', ['qpt'])).toBeNull();
    expect(wantedLanguagePack(list, null, ['de', 'qpu'])?.manifest.language).toBe('qpu-XA');
    expect(wantedLanguagePack(list, null, ['en-US', 'qps'])).toBeNull();
    expect(wantedLanguagePack(list, null, ['qpt', 'de'])).toBeNull();
  });

  it('follows the browser while nothing is saved, and lets go of a pack once it is gone', async () => {
    vi.spyOn(navigator, 'languages', 'get').mockReturnValue(['qps-XA', 'en']);
    const languages = languagesClient(listOf(PSEUDO));
    const settings = workerClient({});
    const stop = startApplyingSettings(settings, languages);
    await useAppSettingsStore.getState().load(settings);
    await flush();
    expect(languages.catalog).toHaveBeenCalledWith('qps');
    expect(getLocale()).toBe('qps');
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBeNull();

    // Removed elsewhere: the next list (on focus) lets go, and English shows.
    languages.list.mockResolvedValue(listOf());
    window.dispatchEvent(new Event('focus'));
    await flush();
    expect(getLocale()).toBe('en');
    expect(getLanguagePack()).toBeNull();
    stop();
  });

  it('the boot script of index.html paints the kept copy\'s language before the app loads', () => {
    const script = /<script>([\s\S]*?)<\/script>/u.exec(INDEX_HTML)?.[1] ?? '';
    expect(script).toContain('prometheon.locale.pack.v1');
    const boot = (): string => {
      document.documentElement.lang = '';
      // oxlint-disable-next-line typescript/no-implied-eval -- runs the page's own inline boot script, read from the repo
      new Function(script)();
      return document.documentElement.lang;
    };
    const copy = JSON.stringify({ language: 'qps', name: 'Pseudo', messages_hash: 'h1', messages: { 'language.label': '[Language]' } });
    const languages = vi.spyOn(navigator, 'languages', 'get');
    languages.mockReturnValue(['en-US']);
    expect(boot()).toBe('en');
    localStorage.setItem(LANGUAGE_PACK_STORAGE_KEY, copy);
    expect(boot()).toBe('en');
    languages.mockReturnValue(['de', 'qps-XA']);
    expect(boot()).toBe('qps');
    localStorage.setItem(LOCALE_STORAGE_KEY, 'en');
    expect(boot()).toBe('en');
    localStorage.setItem(LOCALE_STORAGE_KEY, 'qps');
    languages.mockReturnValue(['en-US']);
    expect(boot()).toBe('qps');
    // The same answer as the i18n module, which reads the same copy.
    expect(syncLocaleFromStorage()).toBe('qps');
    localStorage.setItem(LOCALE_STORAGE_KEY, 'qpt');
    expect(boot()).toBe('en');
    localStorage.setItem(LANGUAGE_PACK_STORAGE_KEY, '{"language":"qps","messages":{}}');
    localStorage.setItem(LOCALE_STORAGE_KEY, 'qps');
    expect(boot()).toBe('en');
  });
});

describe('PackNotice', () => {
  it('names the kind, version and author, says Prometheon did not review it, and closes without writing', () => {
    const onCancel = vi.fn();
    render(
      <PackNotice open onCancel={onCancel} kind="Theme" name="Dusk" version="0.3.0" author={null} notReviewed="Not reviewed by Prometheon."
        actions={<button type="button" data-testid="pack-notice-close" onClick={onCancel}>Cancel</button>} />,
    );
    const notice = screen.getByTestId('pack-notice');
    expect(within(notice).getByRole('heading').textContent).toBe('Install Dusk?');
    expect(notice.textContent).toContain('Theme · 0.3.0');
    expect(screen.getByTestId('pack-notice-author').textContent).toBe('No stated author.');
    expect(screen.getByTestId('pack-notice-not-reviewed').textContent).toBe('Not reviewed by Prometheon.');
    expect(screen.queryByTestId('pack-notice-report')).toBeNull();
    fireEvent.keyDown(notice, { key: 'Escape' });
    expect(onCancel).toHaveBeenCalled();
  });
});

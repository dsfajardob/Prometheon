import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type {
  AppSettings,
  AppearancePreferences,
  BrowseDirectoryResponse,
  CompiledThemePack,
  EffectivePreferences,
  InstalledThemePack,
  ThemePackPreview,
  ThemesListResponse,
} from '@prometheon/contracts';
import { ThemesApiError, useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient, WorkerApiClient } from '@prometheon/domain';
import { ARMED_CONFIRM_DELAY_MS, PageContainer, clearActiveThemePack } from '@prometheon/ui';
import AppearanceSection from './AppearanceSection';
import { startApplyingSettings } from './applySettings';
import { appearanceSectionPlugin } from './builtinSections';
import { SettingsClientsContext } from './SettingsPage';
import {
  KEEP_THEME_TIMEOUT_SECONDS,
  ThemeKeepBar,
  clearKeptThemeVersions,
  useThemeKeepStore,
} from './ThemeKeepBar';
import { ThemePackProvider } from './ThemePackProvider';
import { useSafeThemeStore } from './themeRuntimeHost';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

/** The appearance group merged key by key, as PATCH /api/settings does; `null` removes a key. */
function mergeAppearance(
  prev: AppearancePreferences | null | undefined,
  next: AppearancePreferences | null | undefined,
): AppearancePreferences {
  const theme = next?.theme === undefined ? prev?.theme : next.theme;
  const density = next?.density === undefined ? prev?.density : next.density;
  const motion = next?.motion === undefined ? prev?.motion : next.motion;
  const themePack = next?.theme_pack === undefined ? prev?.theme_pack : next.theme_pack;
  const effects = next?.effects === undefined ? prev?.effects : next.effects;
  const rawThemeCss = next?.raw_theme_css === undefined ? prev?.raw_theme_css : next.raw_theme_css;
  return {
    ...(theme != null ? { theme } : {}),
    ...(density != null ? { density } : {}),
    ...(motion != null ? { motion } : {}),
    ...(themePack != null ? { theme_pack: themePack } : {}),
    ...(effects != null ? { effects } : {}),
    ...(rawThemeCss != null ? { raw_theme_css: rawThemeCss } : {}),
  };
}

function fakeWorkerClient(initial: AppSettings): { client: WorkerApiClient; patch: ReturnType<typeof vi.fn> } {
  let current: AppSettings = initial;
  const patch = vi.fn((body: AppSettings) => {
    current = { ...current, appearance: mergeAppearance(current.appearance, body.appearance) };
    return Promise.resolve(current);
  });
  const effective = (): EffectivePreferences => ({
    settings: current,
    sources: {},
    default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false },
  });
  const client: WorkerApiClient = {
    getSettings: vi.fn(() => Promise.resolve(current)),
    getEffectivePreferences: vi.fn(() => Promise.resolve(effective())),
    patchSettings: patch,
    checkLocalModels: vi.fn(),
    uploadAgentAvatar: vi.fn(),
    deleteAgentAvatar: vi.fn(),
    agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(),
    importSettings: vi.fn(),
    resetSettings: vi.fn(),
    getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
  return { client, patch };
}

function makeCompiled(id: string, modes: ('light' | 'dark')[] = ['light', 'dark'], version = '1.0.0'): CompiledThemePack {
  return {
    id,
    version,
    modes,
    compiled_hash: `hash-${id}-${version}`,
    stylesheet: `[data-theme-preview="${id}"] { --card: var(--background); }`,
    runtime: { slots: {} },
    assets: [],
  };
}

function makeInstalled(
  id: string,
  opts: {
    name?: string;
    version?: string;
    author?: string;
    modes?: ('light' | 'dark')[];
    origin?: 'user' | 'bundled' | 'dev';
    unusable?: InstalledThemePack['unusable'];
    description?: string;
  } = {},
): InstalledThemePack {
  const version = opts.version ?? '1.0.0';
  const modes = opts.modes ?? ['light', 'dark'];
  return {
    manifest: {
      schema_version: 1,
      id,
      name: opts.name ?? id,
      ...(opts.description !== undefined ? { description: opts.description } : {}),
      version,
      author: opts.author ?? 'Theme Studio',
      core: { min: '0.1.0' },
      contract: 1,
      modes,
      theme: 'theme.json',
      touches: ['tokens'],
    },
    compatibility: { status: 'compatible' },
    report: {
      applied: [{ layer: 'tokens', applied: 12 }],
      unknown: 0,
      unknown_names: [],
      aliased: 0,
      aliases: [],
      contrast: [],
      assets: [],
    },
    record: {
      installed_at_utc_ms: 1700000000000,
      confirmed_notice_hash: `nh-${id}-${version}`,
      content_hash: `ch-${id}-${version}`,
      origin: opts.origin ?? 'user',
    },
    ...(opts.unusable != null ? { unusable: opts.unusable } : { compiled_hash: `hash-${id}-${version}` }),
  };
}

function makePreview(
  id: string,
  opts: {
    name?: string;
    version?: string;
    author?: string;
    modes?: ('light' | 'dark')[];
    replacesVersion?: string;
    replacesAuthor?: string;
    newTouches?: ('tokens' | 'fonts' | 'sounds')[];
    noticeHash?: string;
    hasRawCss?: boolean;
  } = {},
): ThemePackPreview {
  const version = opts.version ?? '1.0.0';
  const modes = opts.modes ?? ['dark'];
  const touches: ('tokens' | 'fonts' | 'sounds' | 'raw_css')[] = opts.hasRawCss
    ? ['tokens', 'sounds', 'raw_css']
    : ['tokens', 'sounds'];
  return {
    manifest: {
      schema_version: 1,
      id,
      name: opts.name ?? 'Phosphor',
      version,
      author: opts.author ?? 'Alex',
      core: { min: '0.1.0' },
      contract: 1,
      modes,
      theme: 'theme.json',
      touches,
    },
    compatibility: { status: 'compatible' },
    report: {
      applied: [{ layer: 'tokens', applied: 8 }, { layer: 'sounds', applied: 1 }],
      unknown: 2,
      unknown_names: ['parts.unknown'],
      aliased: 1,
      aliases: [{ path: 'tokens.radius.sm', name: 'radius-sm' }],
      contrast: [{ mode: 'dark', color: 'foreground', surface: 'background', ratio: 12.4, floor: 4.5 }],
      assets: [{ id: 'mono', kind: 'font', bytes: 24576 }],
      ...(opts.hasRawCss ? { raw_css: { bytes: 2048, used: false } } : {}),
    },
    notice: {
      id,
      name: opts.name ?? 'Phosphor',
      version,
      author: opts.author ?? 'Alex',
      reviewed_by_prometheon: false,
      touches,
      modes,
      ignored: 2,
      ...(opts.hasRawCss ? { raw_css: { bytes: 2048, notice_hash: 'raw-nh-1' } } : {}),
      notice_hash: opts.noticeHash ?? `nh-${id}-${version}`,
    },
    ...(opts.replacesVersion !== undefined ? { replaces_version: opts.replacesVersion } : {}),
    ...(opts.replacesAuthor !== undefined ? { replaces_author: opts.replacesAuthor } : {}),
    ...(opts.newTouches !== undefined ? { new_touches: opts.newTouches } : {}),
    compiled: makeCompiled(id, modes, version),
  };
}

function fakeThemesClient(initialList: ThemesListResponse, overrides: Partial<ThemesApiClient> = {}): {
  readonly client: ThemesApiClient;
  readonly list: ThemesApiClient['list'];
  readonly preview: ThemesApiClient['preview'];
  readonly install: ThemesApiClient['install'];
  readonly get: ThemesApiClient['get'];
  readonly compiled: ThemesApiClient['compiled'];
  readonly remove: ThemesApiClient['remove'];
} {
  let installedPacks = [...initialList.installed];
  const list = vi.fn(() => Promise.resolve({ ...initialList, installed: installedPacks }));
  const preview = vi.fn(() => Promise.resolve(makePreview('phosphor')));
  const install = vi.fn(() => {
    const added = makeInstalled('phosphor', { name: 'Phosphor', author: 'Alex', modes: ['dark'] });
    installedPacks = [...installedPacks.filter((p) => p.manifest.id !== 'phosphor'), added];
    return Promise.resolve(added);
  });
  const get = vi.fn((id: string) => {
    const found = installedPacks.find((p) => p.manifest.id === id);
    if (found === undefined) {
      return Promise.reject(new ThemesApiError(404, 'Not found', [], { code: 'not_installed', id }));
    }
    return Promise.resolve(found);
  });
  const compiled = vi.fn((id: string) => {
    const found = installedPacks.find((p) => p.manifest.id === id);
    return Promise.resolve(makeCompiled(id, found?.manifest.modes ?? ['light', 'dark'], found?.manifest.version ?? '1.0.0'));
  });
  const remove = vi.fn((id: string) => {
    installedPacks = installedPacks.filter((p) => p.manifest.id !== id);
    return Promise.resolve();
  });
  const previewFn = overrides.preview ?? preview;
  const installFn = overrides.install ?? install;
  const removeFn = overrides.remove ?? remove;
  const client: ThemesApiClient = {
    list,
    preview: previewFn,
    install: installFn,
    get,
    compiled,
    setRawCss: vi.fn(),
    remove: removeFn,
    address: (path) => path,
    ...overrides,
  };
  return { client, list, preview: previewFn, install: installFn, get, compiled, remove: removeFn };
}

const flush = (): Promise<void> =>
  act(async () => {
    for (let i = 0; i < 8; i += 1) await Promise.resolve();
  });

describe('Appearance section (1440x900)', () => {
  let stop: () => void = () => undefined;

  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    localStorage.clear();
    clearKeptThemeVersions();
    clearActiveThemePack();
    useThemeKeepStore.setState({ pending: null });
    useSafeThemeStore.setState({ active: false });
    useThemePackStore.setState({
      list: null,
      listError: null,
      preview: null,
      previewing: false,
      failure: null,
      active: null,
      activeFailure: null,
    });
    delete document.documentElement.dataset['density'];
    delete document.documentElement.dataset['motion'];
    delete document.documentElement.dataset['effects'];
  });

  afterEach(() => {
    stop();
    cleanup();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('saves mode, effects, density and motion on change, applies root attributes, and Reset removes only its key', async () => {
    const { client, patch } = fakeWorkerClient({ appearance: { density: 'comfortable' } });
    useAppSettingsStore.setState({
      settings: { appearance: { density: 'comfortable' } },
      effective: null,
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    stop = startApplyingSettings(client);
    render(
      <SettingsClientsContext.Provider value={{ workerClient: client }}>
        <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </SettingsClientsContext.Provider>,
    );

    fireEvent.change(screen.getByTestId('settings-effects-select'), { target: { value: 'reduced' } });
    await waitFor(() => { expect(document.documentElement.dataset['effects']).toBe('reduced'); });
    expect(patch).toHaveBeenLastCalledWith({ appearance: { effects: 'reduced' } });

    fireEvent.change(screen.getByTestId('settings-density-select'), { target: { value: 'compact' } });
    await waitFor(() => { expect(document.documentElement.dataset['density']).toBe('compact'); });
    expect(patch).toHaveBeenLastCalledWith({ appearance: { density: 'compact' } });

    fireEvent.change(screen.getByTestId('settings-motion-select'), { target: { value: 'reduced' } });
    await waitFor(() => { expect(document.documentElement.dataset['motion']).toBe('reduced'); });

    fireEvent.click(screen.getByTestId('theme-option-dark'));
    await waitFor(() => { expect(useAppSettingsStore.getState().settings.appearance?.theme).toBe('dark'); });

    fireEvent.click(screen.getByTestId('settings-motion-reset'));
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ appearance: { motion: null } }); });
    expect(useAppSettingsStore.getState().settings.appearance).toEqual({
      density: 'compact',
      effects: 'reduced',
      theme: 'dark',
    });
    expect(screen.queryByTestId('settings-motion-reset')).toBeNull();

    fireEvent.click(screen.getByTestId('settings-effects-reset'));
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ appearance: { effects: null } }); });
    expect(screen.queryByTestId('settings-effects-reset')).toBeNull();

    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('lists base and installed themes with Included/Default badges, one-mode hints, and words activeFailure without raw detail', async () => {
    const kiln = makeInstalled('kiln', { name: 'Kiln', version: '1.2.0', author: 'Prometheon', origin: 'bundled', modes: ['light', 'dark'] });
    const broken = makeInstalled('broken', {
      name: 'Broken',
      version: '0.1.0',
      author: 'Someone',
      unusable: { code: 'low_contrast', pair: { mode: 'dark', color: 'foreground', surface: 'background', ratio: 2.1, floor: 4.5 } },
    });
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      default_pack: 'kiln',
      installed: [kiln, broken],
    };
    const { client: worker } = fakeWorkerClient({ appearance: { theme_pack: 'broken' } });
    const { client: themes } = fakeThemesClient(listResponse);
    useAppSettingsStore.setState({
      settings: { appearance: { theme_pack: 'broken' } },
      effective: null,
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    useThemePackStore.setState({
      active: null,
      activeFailure: { refusal: null, detail: 'RAW_ENGLISH_SHOULD_NEVER_SHOW' },
    });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );

    await screen.findByTestId('theme-pack-row-kiln');
    expect(screen.getByTestId('theme-pack-row-base')).toBeDefined();
    expect(screen.getByTestId('theme-pack-origin-kiln').textContent).toBe('Included');
    expect(screen.getByTestId('theme-pack-default-kiln').textContent).toBe('Default');
    expect(screen.getByTestId('theme-pack-unusable-broken').textContent).toContain('2.10:1');
    expect(screen.queryByTestId('theme-pack-use-broken')).toBeNull();

    // PACK-04 #10: activeFailure is worded via formatThemeActiveFailure / catalog, never raw detail.
    const activeBanner = screen.getByTestId('settings-theme-active-failure');
    expect(activeBanner.textContent).not.toContain('RAW_ENGLISH_SHOULD_NEVER_SHOW');
    expect(activeBanner.textContent).toContain('Broken');
  });

  it('installs from folder with locked notice, report, specimen and late-armed confirm button, writing nothing before confirm', async () => {
    vi.useFakeTimers();
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [],
    };
    const { client: worker } = fakeWorkerClient({});
    const { client: themes, preview, install } = fakeThemesClient(listResponse, {
      preview: vi.fn(() => Promise.resolve(makePreview('phosphor', {
        replacesVersion: '0.9.0',
        replacesAuthor: 'Old Author',
        newTouches: ['sounds'],
        hasRawCss: true,
      }))),
    });
    const onBrowseDirectory = vi.fn<() => Promise<BrowseDirectoryResponse>>(() => Promise.resolve({
      current_path: '/themes/phosphor',
      parent_path: '/themes',
      is_writable_on_disk: true,
      entries: [],
      shortcuts: [],
    }));
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker, onBrowseDirectory }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );
    await flush();

    fireEvent.click(screen.getByTestId('settings-theme-install'));
    const dialog = screen.getByTestId('theme-install-dialog');
    expect(dialog.closest('[data-protected]')?.getAttribute('data-protected')).toBe('locked');
    expect(document.activeElement).toBe(screen.getByTestId('theme-install-cancel'));

    // Pick a folder via FolderPickerModal; only preview is called, nothing installed yet.
    fireEvent.click(screen.getByTestId('theme-install-choose-folder'));
    await flush();
    const confirmFolder = screen.getByTestId('folder-picker-confirm');
    expect(confirmFolder.hasAttribute('disabled')).toBe(false);
    fireEvent.click(confirmFolder);
    await flush();

    expect(preview).toHaveBeenCalledWith({ kind: 'folder', path: '/themes/phosphor' });
    expect(install).not.toHaveBeenCalled();

    // Locked notice (§6.8), report, and specimen (PARTS-06 #107) are all rendered inside locked protection.
    const notice = screen.getByTestId('theme-install-notice');
    expect(notice.closest('[data-protected]')?.getAttribute('data-protected')).toBe('locked');
    expect(notice.textContent).toContain('Update from 0.9.0 to 1.0.0');
    expect(notice.textContent).toContain('The author changed from Old Author to Alex');
    expect(notice.textContent).toContain('raw CSS is off in Settings');
    expect(screen.getByTestId('theme-install-report').textContent).toContain('8 settings apply');
    const specimen = screen.getByTestId('theme-install-specimen');
    expect(specimen.closest('[data-protected]')?.getAttribute('data-protected')).toBe('locked');
    expect(screen.getByTestId('theme-install-specimen-dark').getAttribute('data-theme-preview')).toBe('phosphor');
    expect(document.activeElement).toBe(screen.getByTestId('theme-install-cancel'));

    // Late-armed confirm button ignores clicks for the first 800 ms.
    const confirm = screen.getByTestId('theme-install-confirm');
    fireEvent.click(confirm);
    act(() => { vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS - 1); });
    fireEvent.click(confirm);
    await flush();
    expect(install).not.toHaveBeenCalled();

    act(() => { vi.advanceTimersByTime(1); });
    fireEvent.click(confirm);
    await flush();
    expect(install).toHaveBeenCalledWith({
      source: { kind: 'folder', path: '/themes/phosphor' },
      confirmed_notice_hash: 'nh-phosphor-1.0.0',
      replace: true,
    });
    expect(screen.queryByTestId('theme-install-dialog')).toBeNull();
  });

  it('previews a single-file .prometheon-theme-pack.json chosen from disk via inline source', async () => {
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [],
    };
    const { client: worker } = fakeWorkerClient({});
    const { client: themes, preview } = fakeThemesClient(listResponse);
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );
    await flush();

    fireEvent.click(screen.getByTestId('settings-theme-install'));
    const packPayload = {
      manifest: {
        schema_version: 1,
        id: 'phosphor',
        name: 'Phosphor',
        version: '1.0.0',
        author: 'Alex',
        core: { min: '0.1.0' },
        contract: 1,
        modes: ['dark'],
        theme: 'theme.json',
        touches: ['tokens'],
      },
      theme: { tokens: {} },
    };
    const file = new File([JSON.stringify(packPayload)], 'phosphor.prometheon-theme-pack.json', { type: 'application/json' });
    Object.defineProperty(file, 'text', { value: () => Promise.resolve(JSON.stringify(packPayload)) });
    fireEvent.change(screen.getByTestId('theme-install-file-input'), { target: { files: [file] } });

    await waitFor(() => {
      expect(preview).toHaveBeenCalledWith({ kind: 'inline', pack: packPayload });
    });
    expect(await screen.findByTestId('theme-install-notice')).toBeDefined();
  });

  it('shows the locked 15s keep-or-revert bar on first apply, auto-reverts after 15s, and remembers kept versions', async () => {
    vi.useFakeTimers();
    const ink = makeInstalled('ink', { name: 'Ink', version: '1.0.0', author: 'Studio' });
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [ink],
    };
    const { client: worker, patch } = fakeWorkerClient({});
    const { client: themes } = fakeThemesClient(listResponse);
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <ThemeKeepBar workerClient={worker} themesClient={themes} />
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );
    await flush();

    // First apply shows the locked keep-or-revert bar counting down from 15 seconds.
    fireEvent.click(screen.getByTestId('theme-pack-use-ink'));
    await flush();
    const bar = screen.getByTestId('theme-keep-bar');
    expect(bar.getAttribute('data-protected')).toBe('locked');
    expect(screen.getByTestId('theme-keep-countdown').textContent).toContain('15');
    expect(patch).toHaveBeenLastCalledWith({ appearance: { theme_pack: 'ink' } });

    // Letting 15 seconds elapse reverts to the previous theme_pack (null).
    act(() => { vi.advanceTimersByTime(KEEP_THEME_TIMEOUT_SECONDS * 1000); });
    await flush();
    expect(screen.queryByTestId('theme-keep-bar')).toBeNull();
    expect(patch).toHaveBeenLastCalledWith({ appearance: { theme_pack: null } });

    // Apply again and click Keep: remembers (ink, 1.0.0).
    fireEvent.click(screen.getByTestId('theme-pack-use-ink'));
    await flush();
    expect(screen.getByTestId('theme-keep-bar')).toBeDefined();
    fireEvent.click(screen.getByTestId('theme-keep-confirm'));
    expect(screen.queryByTestId('theme-keep-bar')).toBeNull();

    // Switch back to base and re-apply ink 1.0.0: already kept, so no bar shows again.
    fireEvent.click(screen.getByTestId('theme-pack-use-base'));
    await flush();
    fireEvent.click(screen.getByTestId('theme-pack-use-ink'));
    await flush();
    expect(screen.queryByTestId('theme-keep-bar')).toBeNull();

    // Clicking Go back immediately reverts, and entering safe theme cancels without patching.
    act(() => {
      useThemeKeepStore.getState().start({ packId: 'ink', packName: 'Ink', version: '2.0.0', previousPackId: BUILTIN_THEME_ID });
    });
    await flush();
    fireEvent.click(screen.getByTestId('theme-keep-revert'));
    await flush();
    expect(screen.queryByTestId('theme-keep-bar')).toBeNull();
    expect(patch).toHaveBeenLastCalledWith({ appearance: { theme_pack: BUILTIN_THEME_ID } });

    const callsBeforeSafe = patch.mock.calls.length;
    act(() => {
      useThemeKeepStore.getState().start({ packId: 'ink', packName: 'Ink', version: '2.0.0', previousPackId: BUILTIN_THEME_ID });
    });
    await flush();
    act(() => { useSafeThemeStore.getState().enter(); });
    await flush();
    expect(screen.queryByTestId('theme-keep-bar')).toBeNull();
    act(() => { vi.advanceTimersByTime(KEEP_THEME_TIMEOUT_SECONDS * 1000); });
    await flush();
    expect(patch.mock.calls.length).toBe(callsBeforeSafe);
  });

  it('shows fixed-mode explanation for one-mode packs, formats preview refusals, and rejects malformed files', async () => {
    const darkPack = makeCompiled('phosphor', ['dark']);
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [makeInstalled('phosphor', { name: 'Phosphor', modes: ['dark'] })],
    };
    const { client: worker } = fakeWorkerClient({ appearance: { theme_pack: 'phosphor' } });
    const { client: themes, preview } = fakeThemesClient(listResponse, {
      preview: vi.fn(() => Promise.reject(
        new ThemesApiError(422, 'low contrast', [], {
          code: 'low_contrast',
          pair: { mode: 'dark', color: 'foreground', surface: 'card', ratio: 2.5, floor: 4.5 },
        }),
      )),
    });
    useAppSettingsStore.setState({
      settings: { appearance: { theme_pack: 'phosphor' } },
      effective: null,
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    useThemePackStore.setState({ active: darkPack });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );

    await screen.findByTestId('theme-pack-row-phosphor');
    expect(screen.getByTestId('settings-mode').textContent).toContain('dark mode only');

    // Refused preview shows localized contrast refusal and no confirm button.
    fireEvent.click(screen.getByTestId('settings-theme-install'));
    fireEvent.change(screen.getByTestId('theme-install-path'), { target: { value: '/themes/bad' } });
    fireEvent.click(screen.getByTestId('theme-install-preview-button'));
    const err = await screen.findByTestId('theme-install-error');
    expect(err.textContent).toContain('2.50:1');
    expect(screen.queryByTestId('theme-install-confirm')).toBeNull();

    // Malformed single-file JSON shows localized error without calling preview again.
    const callsBefore = vi.mocked(preview).mock.calls.length;
    const badFile = new File(['{not json'], 'broken.prometheon-theme-pack.json', { type: 'application/json' });
    Object.defineProperty(badFile, 'text', { value: () => Promise.resolve('{not json') });
    fireEvent.change(screen.getByTestId('theme-install-file-input'), { target: { files: [badFile] } });
    await waitFor(() => {
      expect(screen.getByTestId('theme-install-error').textContent).toContain('broken.prometheon-theme-pack.json');
    });
    expect(vi.mocked(preview).mock.calls.length).toBe(callsBefore);
  });

  it('asks before removing a theme and falls back to the built-in theme when removing the active one', async () => {
    const kiln = makeInstalled('kiln', { name: 'Kiln', version: '1.0.0', author: 'Studio' });
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [kiln],
    };
    const { client: worker, patch } = fakeWorkerClient({ appearance: { theme_pack: 'kiln' } });
    const { client: themes, remove } = fakeThemesClient(listResponse);
    useAppSettingsStore.setState({
      settings: { appearance: { theme_pack: 'kiln' } },
      effective: null,
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    useThemePackStore.setState({ active: makeCompiled('kiln') });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );

    await screen.findByTestId('theme-pack-row-kiln');
    fireEvent.click(screen.getByTestId('theme-pack-remove-kiln'));
    const removeDialog = screen.getByTestId('theme-remove-dialog');
    expect(removeDialog.closest('[data-protected]')?.getAttribute('data-protected')).toBe('guarded');
    expect(screen.getByTestId('theme-remove-in-use-note')).toBeDefined();

    // Cancel keeps the theme installed.
    fireEvent.click(screen.getByTestId('theme-remove-cancel'));
    expect(screen.queryByTestId('theme-remove-dialog')).toBeNull();
    expect(remove).not.toHaveBeenCalled();

    // Confirm removes the pack and clears appearance.theme_pack back to built-in.
    fireEvent.click(screen.getByTestId('theme-pack-remove-kiln'));
    fireEvent.click(screen.getByTestId('theme-remove-confirm'));
    await waitFor(() => { expect(remove).toHaveBeenCalledWith('kiln'); });
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ appearance: { theme_pack: null } }); });
    expect(useThemePackStore.getState().active).toBeNull();
    expect(screen.queryByTestId('theme-pack-row-kiln')).toBeNull();
  });

  it('reverts to the configured bundled default_pack on Go back and never queries GET /api/themes/base', async () => {
    const kiln = makeInstalled('kiln', { name: 'Kiln', version: '1.0.0', author: 'Prometheon', origin: 'bundled' });
    const ink = makeInstalled('ink', { name: 'Ink', version: '1.0.0', author: 'Studio', origin: 'bundled' });
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      default_pack: 'kiln',
      installed: [kiln, ink],
    };
    let currentSettings: AppSettings = {};
    const patch = vi.fn((body: AppSettings) => {
      currentSettings = { ...currentSettings, appearance: mergeAppearance(currentSettings.appearance, body.appearance) };
      return Promise.resolve(currentSettings);
    });
    const getEffective = vi.fn((): Promise<EffectivePreferences> => Promise.resolve({
      settings: {
        ...currentSettings,
        appearance: {
          ...currentSettings.appearance,
          theme_pack: currentSettings.appearance?.theme_pack ?? 'kiln',
        },
      },
      sources: {},
      default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false },
    }));
    const worker: WorkerApiClient = {
      ...fakeWorkerClient({}).client,
      getSettings: vi.fn(() => Promise.resolve(currentSettings)),
      getEffectivePreferences: getEffective,
      patchSettings: patch,
    };
    const { client: themes, get } = fakeThemesClient(listResponse);
    useAppSettingsStore.setState({
      settings: currentSettings,
      effective: await getEffective(),
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    useThemePackStore.setState({ active: makeCompiled('kiln') });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <ThemeKeepBar workerClient={worker} themesClient={themes} />
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );

    await screen.findByTestId('theme-pack-row-ink');
    fireEvent.click(screen.getByTestId('theme-pack-use-ink'));
    await screen.findByTestId('theme-keep-bar');
    expect(useThemePackStore.getState().active?.id).toBe('ink');

    // Go back clears appearance.theme_pack and restores the configured default_pack (`kiln`), not `base`.
    fireEvent.click(screen.getByTestId('theme-keep-revert'));
    await waitFor(() => { expect(screen.queryByTestId('theme-keep-bar')).toBeNull(); });
    expect(patch).toHaveBeenLastCalledWith({ appearance: { theme_pack: null } });
    await waitFor(() => { expect(useThemePackStore.getState().active?.id).toBe('kiln'); });

    // Without a workerClient and with list unloaded, reverting to BUILTIN_THEME_ID never fetches GET /api/themes/base.
    cleanup();
    useThemePackStore.setState({ list: null, active: makeCompiled('ink'), activeFailure: null });
    act(() => {
      useThemeKeepStore.getState().start({
        packId: 'ink',
        packName: 'Ink',
        version: '1.0.0',
        previousPackId: BUILTIN_THEME_ID,
      });
    });
    render(<ThemeKeepBar workerClient={null} themesClient={themes} />);
    fireEvent.click(screen.getByTestId('theme-keep-revert'));
    await waitFor(() => { expect(useThemePackStore.getState().active).toBeNull(); });
    expect(vi.mocked(get)).not.toHaveBeenCalledWith(BUILTIN_THEME_ID);
  });

  it('falls back cleanly to Base (In use) when removing the active bundled default_pack', async () => {
    const kiln = makeInstalled('kiln', { name: 'Kiln', version: '1.0.0', author: 'Prometheon', origin: 'bundled' });
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      default_pack: 'kiln',
      installed: [kiln],
    };
    let kilnRemoved = false;
    const getEffective = vi.fn((): Promise<EffectivePreferences> => Promise.resolve({
      settings: { appearance: { theme_pack: kilnRemoved ? BUILTIN_THEME_ID : 'kiln' } },
      sources: {},
      default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false },
    }));
    const worker: WorkerApiClient = {
      ...fakeWorkerClient({}).client,
      getSettings: vi.fn(() => Promise.resolve({})),
      getEffectivePreferences: getEffective,
    };
    const { client: themes } = fakeThemesClient(listResponse, {
      remove: vi.fn((id: string) => {
        if (id === 'kiln') kilnRemoved = true;
        return Promise.resolve();
      }),
    });
    useAppSettingsStore.setState({
      settings: {},
      effective: await getEffective(),
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    useThemePackStore.setState({ active: makeCompiled('kiln') });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );

    await screen.findByTestId('theme-pack-row-kiln');
    expect(screen.getByTestId('theme-pack-in-use-kiln')).toBeDefined();

    fireEvent.click(screen.getByTestId('theme-pack-remove-kiln'));
    expect(screen.getByTestId('theme-remove-in-use-note')).toBeDefined();
    fireEvent.click(screen.getByTestId('theme-remove-confirm'));

    await waitFor(() => {
      expect(screen.getByTestId(`theme-pack-in-use-${BUILTIN_THEME_ID}`)).toBeDefined();
    });
    expect(screen.queryByTestId(`theme-pack-use-${BUILTIN_THEME_ID}`)).toBeNull();
    expect(useAppSettingsStore.getState().effective?.settings.appearance?.theme_pack).toBe(BUILTIN_THEME_ID);
  });

  it('clears stale preview and returns to preview button when install fails with notice_not_confirmed', async () => {
    vi.useFakeTimers();
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [],
    };
    const { client: worker } = fakeWorkerClient({});
    const { client: themes, install } = fakeThemesClient(listResponse, {
      install: vi.fn(() => Promise.reject(
        new ThemesApiError(409, 'notice mismatch', [], { code: 'notice_not_confirmed' }),
      )),
    });
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );
    await flush();

    fireEvent.click(screen.getByTestId('settings-theme-install'));
    fireEvent.change(screen.getByTestId('theme-install-path'), { target: { value: '/themes/phosphor' } });
    fireEvent.click(screen.getByTestId('theme-install-preview-button'));
    await flush();
    expect(screen.getByTestId('theme-install-confirm')).toBeDefined();

    act(() => { vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS); });
    fireEvent.click(screen.getByTestId('theme-install-confirm'));
    await flush();

    expect(install).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('theme-install-dialog')).toBeDefined();
    expect(screen.getByTestId('theme-install-error').textContent).toContain('The theme changed after its notice was shown');
    expect(screen.queryByTestId('theme-install-confirm')).toBeNull();
    expect(screen.getByTestId('theme-install-preview-button')).toBeDefined();
  });

  it('applies a theme pack by running settings PATCH and theme syncActive in parallel (PERF-011)', async () => {
    const ink = makeInstalled('ink', { name: 'Ink', version: '1.0.0', author: 'Studio' });
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [ink],
    };
    let resolvePatch: (saved: AppSettings) => void = (): void => {};
    const patchSettings = vi.fn(() => new Promise<AppSettings>((resolve) => {
      resolvePatch = resolve;
    }));
    const worker: WorkerApiClient = {
      ...fakeWorkerClient({}).client,
      patchSettings,
    };
    const { client: themes, get, compiled } = fakeThemesClient(listResponse);
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <ThemeKeepBar workerClient={worker} themesClient={themes} />
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );

    await screen.findByTestId('theme-pack-use-ink');
    fireEvent.click(screen.getByTestId('theme-pack-use-ink'));

    // `syncActive` starts immediately in parallel while `patchSettings` is still pending.
    await waitFor(() => {
      expect(patchSettings).toHaveBeenCalledWith({ appearance: { theme_pack: 'ink' } });
      expect(vi.mocked(get)).toHaveBeenCalledWith('ink');
      expect(vi.mocked(compiled)).toHaveBeenCalledWith('ink');
      expect(useThemePackStore.getState().active?.id).toBe('ink');
    });

    // Keep bar waits until the settings PATCH also completes.
    expect(screen.queryByTestId('theme-keep-bar')).toBeNull();

    resolvePatch({ appearance: { theme_pack: 'ink' } });
    await screen.findByTestId('theme-keep-bar');
    expect(useThemePackStore.getState().active?.id).toBe('ink');
  });

  it('rolls back the active theme pack cleanly if settings PATCH fails during parallel apply (PERF-011)', async () => {
    const kiln = makeInstalled('kiln', { name: 'Kiln', version: '1.0.0', author: 'Studio' });
    const ink = makeInstalled('ink', { name: 'Ink', version: '1.0.0', author: 'Studio' });
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: [kiln, ink],
    };
    let rejectPatch: (err: Error) => void = (): void => {};
    const patchSettings = vi.fn(() => new Promise<AppSettings>((_resolve, reject) => {
      rejectPatch = reject;
    }));
    const worker: WorkerApiClient = {
      ...fakeWorkerClient({ appearance: { theme_pack: 'kiln' } }).client,
      patchSettings,
    };
    const { client: themes } = fakeThemesClient(listResponse);
    useAppSettingsStore.setState({
      settings: { appearance: { theme_pack: 'kiln' } },
      effective: null,
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    useThemePackStore.setState({ active: makeCompiled('kiln'), activeFailure: null });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <ThemeKeepBar workerClient={worker} themesClient={themes} />
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );

    await screen.findByTestId('theme-pack-use-ink');
    fireEvent.click(screen.getByTestId('theme-pack-use-ink'));

    // Parallel syncActive finishes first while PATCH is still in flight.
    await waitFor(() => {
      expect(useThemePackStore.getState().active?.id).toBe('ink');
    });

    // PATCH fails -> active pack rolls back to kiln, keep bar never opens, error is preserved.
    rejectPatch(new Error('Settings write refused'));
    await waitFor(() => {
      expect(useThemePackStore.getState().active?.id).toBe('kiln');
      expect(useAppSettingsStore.getState().fieldErrors['appearance']).toBe('Settings write refused');
      expect(screen.getByTestId('theme-pack-use-ink').hasAttribute('disabled')).toBe(false);
    });
    expect(useThemeKeepStore.getState().pending).toBeNull();
    expect(screen.queryByTestId('theme-keep-bar')).toBeNull();
  });

  it('prefers app_icon_path over preview_path for theme thumbnails and shows the bundled + GitHub install note', async () => {
    const kiln: InstalledThemePack = {
      ...makeInstalled('kiln', { name: 'Kiln', origin: 'bundled' }),
      app_icon_path: '/api/themes/kiln/assets/app_icon.png',
      preview_path: '/api/themes/kiln/assets/preview.png',
    };
    const ink: InstalledThemePack = {
      ...makeInstalled('ink', { name: 'Ink', origin: 'bundled' }),
      preview_path: '/api/themes/ink/assets/preview.png',
    };
    const listResponse: ThemesListResponse = {
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      default_pack: 'kiln',
      installed: [kiln, ink],
    };
    const { client: worker } = fakeWorkerClient({});
    const { client: themes } = fakeThemesClient(listResponse);
    useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );

    const kilnRow = await screen.findByTestId('theme-pack-row-kiln');
    const inkRow = screen.getByTestId('theme-pack-row-ink');
    const baseRow = screen.getByTestId('theme-pack-row-base');
    expect(kilnRow.querySelector('img')?.getAttribute('src')).toBe('/api/themes/kiln/assets/app_icon.png');
    expect(inkRow.querySelector('img')?.getAttribute('src')).toBe('/api/themes/ink/assets/preview.png');
    expect(baseRow.querySelector('img')?.getAttribute('src')).toBe('/apple-touch-icon.png');
    const bundledNote = screen.getByTestId('settings-theme-bundled-note');
    expect(bundledNote.textContent).toContain('Kiln');
    expect(bundledNote.textContent).toContain('Bitfire');
    expect(bundledNote.textContent).toContain('GitHub');
  });

  it('marks the page column that compact density targets and lists its rows at order 30', () => {
    render(<PageContainer testId="page">x</PageContainer>);
    expect(screen.getByTestId('page').classList.contains('prometheon-page')).toBe(true);
    expect(appearanceSectionPlugin.order).toBe(30);
    expect(appearanceSectionPlugin.searchEntries?.().map((e) => e.id)).toEqual([
      'theme',
      'mode',
      'effects',
      'density',
      'motion',
      'raw-theme-css',
    ]);
  });
});

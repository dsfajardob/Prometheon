import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type {
  AppSettings,
  AppearancePreferences,
  CompiledThemePack,
  EffectivePreferences,
  InstalledThemePack,
  ThemePackPreview,
  ThemeRawCssConsentRequest,
} from '@prometheon/contracts';
import { ThemesApiError, useAppSettingsStore, useThemePackStore } from '@prometheon/domain';
import type { ThemesApiClient, WorkerApiClient } from '@prometheon/domain';
import {
  ARMED_CONFIRM_DELAY_MS,
  LiveAnnouncer,
  clearActiveThemePack,
  isRawCssActive,
  isRawCssEnabled,
  isRawCssSuspended,
  setActiveThemePack,
} from '@prometheon/ui';
import AppearanceSection from './AppearanceSection';
import { appearanceSectionPlugin } from './builtinSections';
import { RAW_CSS_TRIAL_DECISION_SECONDS } from './RawCssTrialDialog';
import { SafeThemeBanner } from './SafeThemeBanner';
import { SettingsClientsContext } from './SettingsPage';
import {
  RAW_CSS_TRIAL_SECONDS,
  ThemeKeepBar,
  clearKeptRawCssVersions,
  clearKeptThemeVersions,
  useThemeKeepStore,
} from './ThemeKeepBar';
import { ThemePackProvider } from './ThemePackProvider';
import { useSafeThemeStore } from './themeRuntimeHost';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

const SAMPLE_CSS = '.card { border-width: 2px; }\n/* <script>window.__xss = 1;</script> */';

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

function fakeWorkerClient(initial: AppSettings): {
  readonly client: WorkerApiClient;
  readonly patch: ReturnType<typeof vi.fn>;
} {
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

function makeRawInstalled(opts: {
  id?: string;
  name?: string;
  version?: string;
  rawHash?: string;
  used?: boolean;
  includeCss?: boolean;
} = {}): InstalledThemePack {
  const id = opts.id ?? 'ember';
  const version = opts.version ?? '1.0.0';
  const rawHash = opts.rawHash ?? 'raw-hash-1';
  const used = opts.used ?? false;
  return {
    manifest: {
      schema_version: 1,
      id,
      name: opts.name ?? 'Ember',
      version,
      author: 'Studio',
      core: { min: '0.1.0' },
      contract: 1,
      modes: ['light', 'dark'],
      theme: 'theme.json',
      raw_css: 'raw.css',
      touches: ['tokens', 'raw_css'],
    },
    compatibility: { status: 'compatible' },
    report: {
      applied: [{ layer: 'tokens', applied: 4 }],
      unknown: 0,
      unknown_names: [],
      aliased: 0,
      aliases: [],
      contrast: [],
      assets: [],
      raw_css: { bytes: SAMPLE_CSS.length, used },
    },
    record: {
      installed_at_utc_ms: 1700000000000,
      confirmed_notice_hash: `nh-${id}-${version}`,
      content_hash: `ch-${id}-${version}`,
      origin: 'user',
      ...(used ? { confirmed_raw_css_notice_hash: rawHash } : {}),
    },
    compiled_hash: `compiled-${id}-${version}`,
    raw_css: {
      bytes: SAMPLE_CSS.length,
      notice_hash: rawHash,
      ...(opts.includeCss ? { css: SAMPLE_CSS } : {}),
    },
  };
}

function makeCompiled(id: string, rawCssPath?: string, version = '1.0.0'): CompiledThemePack {
  return {
    id,
    version,
    modes: ['light', 'dark'],
    compiled_hash: `compiled-${id}-${version}`,
    stylesheet: `:root[data-theme-pack="${id}"] { --card: var(--background); }`,
    runtime: { slots: {} },
    ...(rawCssPath !== undefined ? { raw_css_path: rawCssPath } : {}),
  };
}

function makeRawPreview(rawHash = 'raw-hash-1'): ThemePackPreview {
  return {
    manifest: {
      schema_version: 1,
      id: 'ember',
      name: 'Ember',
      version: '1.0.0',
      author: 'Studio',
      core: { min: '0.1.0' },
      contract: 1,
      modes: ['dark'],
      theme: 'theme.json',
      raw_css: 'raw.css',
      touches: ['tokens', 'raw_css'],
    },
    compatibility: { status: 'compatible' },
    report: {
      applied: [{ layer: 'tokens', applied: 4 }],
      unknown: 0,
      unknown_names: [],
      aliased: 0,
      aliases: [],
      contrast: [],
      assets: [],
      raw_css: { bytes: SAMPLE_CSS.length, used: false },
    },
    notice: {
      id: 'ember',
      name: 'Ember',
      version: '1.0.0',
      author: 'Studio',
      reviewed_by_prometheon: false,
      touches: ['tokens', 'raw_css'],
      modes: ['dark'],
      ignored: 0,
      raw_css: { bytes: SAMPLE_CSS.length, notice_hash: rawHash, css: SAMPLE_CSS },
      notice_hash: 'nh-ember-1.0.0',
    },
    compiled: makeCompiled('ember'),
  };
}

function fakeThemes(initialInstalled: readonly InstalledThemePack[], previewData: ThemePackPreview = makeRawPreview()) {
  let installed = [...initialInstalled];
  const state = { rawSwitchOn: true };
  const list = vi.fn<ThemesApiClient['list']>(() =>
    Promise.resolve({
      core_version: '0.2.0',
      contract_version: 1,
      builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
      installed: installed.map((entry): InstalledThemePack => {
        const rawReport = entry.report.raw_css;
        const rawNotice = entry.raw_css;
        return {
          ...entry,
          report: {
            ...entry.report,
            ...(rawReport != null
              ? {
                  raw_css: {
                    ...rawReport,
                    used: state.rawSwitchOn && entry.record.confirmed_raw_css_notice_hash != null,
                  },
                }
              : {}),
          },
          ...(rawNotice != null ? { raw_css: { bytes: rawNotice.bytes, notice_hash: rawNotice.notice_hash } } : {}),
        };
      }),
    }),
  );
  const preview = vi.fn<ThemesApiClient['preview']>(() => Promise.resolve(previewData));
  const install = vi.fn<ThemesApiClient['install']>((req) => {
    const consented = req.confirmed_raw_css_notice_hash != null;
    const entry = makeRawInstalled({ used: consented, rawHash: req.confirmed_raw_css_notice_hash ?? 'raw-hash-1' });
    installed = [...installed.filter((p) => p.manifest.id !== entry.manifest.id), entry];
    return Promise.resolve(entry);
  });
  const get = vi.fn<ThemesApiClient['get']>((id) => {
    const found = installed.find((p) => p.manifest.id === id);
    if (found === undefined) {
      return Promise.reject(new ThemesApiError(404, 'missing', [], { code: 'not_installed', id }));
    }
    const rawReport = found.report.raw_css;
    const rawNotice = found.raw_css;
    return Promise.resolve({
      ...found,
      report: {
        ...found.report,
        ...(rawReport != null
          ? {
              raw_css: {
                ...rawReport,
                used: state.rawSwitchOn && found.record.confirmed_raw_css_notice_hash != null,
              },
            }
          : {}),
      },
      ...(rawNotice != null ? { raw_css: { ...rawNotice, css: SAMPLE_CSS } } : {}),
    });
  });
  const compiled = vi.fn<ThemesApiClient['compiled']>((id) => {
    const found = installed.find((p) => p.manifest.id === id);
    const activeRaw =
      state.rawSwitchOn && found?.record.confirmed_raw_css_notice_hash != null
        ? `/api/themes/${id}/raw/abc123.css`
        : undefined;
    return Promise.resolve(makeCompiled(id, activeRaw, found?.manifest.version ?? '1.0.0'));
  });
  const setRawCss = vi.fn<ThemesApiClient['setRawCss']>((id, req: ThemeRawCssConsentRequest) => {
    if (!state.rawSwitchOn) {
      return Promise.reject(new ThemesApiError(409, 'off', [], { code: 'raw_css_off' }));
    }
    const found = installed.find((p) => p.manifest.id === id);
    if (found === undefined) {
      return Promise.reject(new ThemesApiError(404, 'missing', [], { code: 'not_installed', id }));
    }
    const rawReport = found.report.raw_css;
    const rawNotice = found.raw_css;
    const updated: InstalledThemePack = {
      ...found,
      record: {
        ...found.record,
        ...(req.use && req.confirmed_notice_hash != null
          ? { confirmed_raw_css_notice_hash: req.confirmed_notice_hash }
          : {}),
      },
      report: {
        ...found.report,
        ...(rawReport != null ? { raw_css: { ...rawReport, used: req.use } } : {}),
      },
    };
    if (!req.use) {
      delete updated.record.confirmed_raw_css_notice_hash;
    }
    installed = installed.map((entry) => (entry.manifest.id === id ? updated : entry));
    return Promise.resolve({
      ...updated,
      ...(rawNotice != null ? { raw_css: { ...rawNotice, css: SAMPLE_CSS } } : {}),
    });
  });
  const remove = vi.fn<ThemesApiClient['remove']>((id) => {
    installed = installed.filter((p) => p.manifest.id !== id);
    return Promise.resolve();
  });
  const client: ThemesApiClient = { list, preview, install, get, compiled, setRawCss, remove, address: (p) => p };
  return { client, state, list, preview, install, get, compiled, setRawCss, remove };
}

const flush = (): Promise<void> =>
  act(async () => {
    for (let i = 0; i < 10; i += 1) await Promise.resolve();
  });

const advance = (ms: number): void => {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
};

describe('Raw theme CSS developer switch, notice, and trial (RAW-03, §4.6)', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
    clearKeptThemeVersions();
    clearKeptRawCssVersions();
    clearActiveThemePack();
    useThemeKeepStore.setState({ pending: null, rawCssTrial: null });
    useSafeThemeStore.setState({ active: false });
    useAppSettingsStore.setState({
      settings: {},
      effective: null,
      projectEffective: {},
      loading: false,
      fieldErrors: {},
    });
    useThemePackStore.setState({
      list: null,
      listError: null,
      preview: null,
      previewing: false,
      failure: null,
      active: null,
      activeFailure: null,
    });
  });

  afterEach(() => {
    cleanup();
    clearActiveThemePack();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('registers raw-theme-css in Appearance search and gates enabling behind the locked warning dialog', async () => {
    expect(appearanceSectionPlugin.searchEntries?.().some((e) => e.id === 'raw-theme-css')).toBe(true);

    const { client: worker, patch } = fakeWorkerClient({});
    const { client: themes, state } = fakeThemes([makeRawInstalled({ used: false })]);
    state.rawSwitchOn = false;

    render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId="raw-theme-css" />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );
    await flush();

    const toggle = screen.getByTestId<HTMLInputElement>('settings-raw-theme-css-switch');
    expect(toggle.checked).toBe(false);

    // Turning ON opens the locked warning dialog without patching settings yet.
    fireEvent.click(toggle);
    const dialog = screen.getByTestId('raw-css-warning-dialog');
    expect(dialog.closest('[data-protected]')?.getAttribute('data-protected')).toBe('locked');
    expect(dialog.textContent).toContain('Allow raw CSS in themes?');
    expect(dialog.textContent).toContain('hide, move or cover any part of the app');
    expect(document.activeElement).toBe(screen.getByTestId('raw-css-warning-cancel'));
    expect(patch).not.toHaveBeenCalled();

    // Confirm button arms late (800 ms).
    const confirm = screen.getByTestId('raw-css-warning-confirm');
    fireEvent.click(confirm);
    advance(ARMED_CONFIRM_DELAY_MS - 1);
    fireEvent.click(confirm);
    await flush();
    expect(patch).not.toHaveBeenCalled();

    // Cancel leaves the switch off.
    fireEvent.click(screen.getByTestId('raw-css-warning-cancel'));
    expect(screen.queryByTestId('raw-css-warning-dialog')).toBeNull();
    expect(patch).not.toHaveBeenCalled();

    // Re-open, wait 800 ms, confirm: enables raw_theme_css.
    fireEvent.click(toggle);
    advance(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(screen.getByTestId('raw-css-warning-confirm'));
    await flush();
    state.rawSwitchOn = true;
    expect(patch).toHaveBeenLastCalledWith({ appearance: { raw_theme_css: true } });
    expect(screen.getByTestId<HTMLInputElement>('settings-raw-theme-css-switch').checked).toBe(true);

    // Zero forbidden DESIGN.md classes across rendered nodes.
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) =>
      (el.getAttribute('class') ?? '').split(/\s+/),
    );
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);

    // Turning OFF patches immediately and cancels any active trial without a dialog.
    act(() => {
      useThemeKeepStore.getState().startRawCssTrial({
        packId: 'ember',
        packName: 'Ember',
        version: '1.0.0',
        rawCssNoticeHash: 'raw-hash-1',
        previousPackId: null,
        withdrawConsentOnRevert: true,
      });
    });
    fireEvent.click(screen.getByTestId('settings-raw-theme-css-switch'));
    await flush();
    expect(patch).toHaveBeenLastCalledWith({ appearance: { raw_theme_css: false } });
    expect(useThemeKeepStore.getState().rawCssTrial).toBeNull();
  });

  it('install notice shows one line when switch is off, plain-text CSS and armed checkbox when on', async () => {
    const { client: worker } = fakeWorkerClient({});
    const { client: themes, install } = fakeThemes([]);

    const { rerender } = render(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );
    await flush();

    // Switch off: one-line note, no Show the CSS or checkbox.
    fireEvent.click(screen.getByTestId('settings-theme-install'));
    fireEvent.change(screen.getByTestId('theme-install-path'), { target: { value: '/themes/ember' } });
    fireEvent.click(screen.getByTestId('theme-install-preview-button'));
    await flush();
    expect(screen.getByTestId('theme-install-raw-css-off').textContent).toContain('raw CSS is off in Settings');
    expect(screen.queryByTestId('theme-install-raw-css-consent')).toBeNull();

    // Leaving unticked installs without raw CSS consent.
    advance(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(screen.getByTestId('theme-install-confirm'));
    await flush();
    expect(install).toHaveBeenLastCalledWith({
      source: { kind: 'folder', path: '/themes/ember' },
      confirmed_notice_hash: 'nh-ember-1.0.0',
    });

    // Now turn switch ON and preview again.
    act(() => {
      useAppSettingsStore.setState({ settings: { appearance: { raw_theme_css: true } } });
    });
    rerender(
      <ThemePackProvider themesClient={themes}>
        <SettingsClientsContext.Provider value={{ workerClient: worker }}>
          <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
        </SettingsClientsContext.Provider>
      </ThemePackProvider>,
    );
    fireEvent.click(screen.getByTestId('settings-theme-install'));
    fireEvent.change(screen.getByTestId('theme-install-path'), { target: { value: '/themes/ember' } });
    fireEvent.click(screen.getByTestId('theme-install-preview-button'));
    await flush();

    // Show the CSS renders raw text inside <pre> with no HTML injection.
    fireEvent.click(screen.getByTestId('theme-install-raw-css-show-toggle'));
    const pre = screen.getByTestId('theme-install-raw-css-plain-text');
    expect(pre.tagName).toBe('PRE');
    expect(pre.textContent).toBe(SAMPLE_CSS);
    expect(pre.querySelector('script')).toBeNull();

    // Checkbox ignores clicks during the armed delay (800 ms).
    const checkbox = screen.getByTestId<HTMLInputElement>('theme-install-raw-css-consent');
    fireEvent.click(checkbox);
    expect(checkbox.checked).toBe(false);
    advance(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(checkbox);
    expect(checkbox.checked).toBe(true);

    fireEvent.click(screen.getByTestId('theme-install-confirm'));
    await flush();
    expect(install).toHaveBeenLastCalledWith({
      source: { kind: 'folder', path: '/themes/ember' },
      confirmed_notice_hash: 'nh-ember-1.0.0',
      confirmed_raw_css_notice_hash: 'raw-hash-1',
    });
  });

  it('offers "Use its raw CSS…" for an unused pack, runs 15s trial with no bar, suspends raw CSS at trial end, and supports all 3 outcomes + 30s auto-revert', async () => {
    const { client: worker, patch } = fakeWorkerClient({ appearance: { raw_theme_css: true } });
    const { client: themes, get, setRawCss } = fakeThemes([makeRawInstalled({ used: false })]);
    useAppSettingsStore.setState({ settings: { appearance: { raw_theme_css: true } } });

    // Sync active stylesheet when store.active changes (mirrors applySettings).
    const stopSync = useThemePackStore.subscribe((s, prev) => {
      if (s.active !== prev.active) {
        setActiveThemePack(s.active, { resolveAsset: themes.address });
      }
    });

    try {
      render(
        <ThemePackProvider themesClient={themes}>
          <LiveAnnouncer />
          <ThemeKeepBar workerClient={worker} themesClient={themes} />
          <SettingsClientsContext.Provider value={{ workerClient: worker }}>
            <AppearanceSection onDirtyChange={vi.fn()} focusedEntryId={null} />
          </SettingsClientsContext.Provider>
        </ThemePackProvider>,
      );
      await flush();

      expect(screen.getByTestId('theme-pack-raw-css-badge-ember').textContent).toBe('Raw CSS not used');
      fireEvent.click(screen.getByTestId('theme-pack-raw-css-use-ember'));
      await flush();

      // Fetched full CSS from GET /api/themes/{id}.
      expect(get).toHaveBeenCalledWith('ember');
      const useDialog = screen.getByTestId('raw-css-use-dialog');
      expect(useDialog.closest('[data-protected]')?.getAttribute('data-protected')).toBe('locked');
      expect(document.activeElement).toBe(screen.getByTestId('raw-css-use-cancel'));

      // Show the CSS displays plain text.
      fireEvent.click(screen.getByTestId('raw-css-use-block-show-toggle'));
      expect(screen.getByTestId('raw-css-use-block-plain-text').textContent).toBe(SAMPLE_CSS);

      // Confirm stays disabled until checkbox is ticked after 800 ms.
      const useConfirm = screen.getByTestId('raw-css-use-confirm');
      expect(useConfirm.hasAttribute('disabled')).toBe(true);
      advance(ARMED_CONFIRM_DELAY_MS);
      fireEvent.click(screen.getByTestId('raw-css-use-block-consent'));
      expect(useConfirm.hasAttribute('disabled')).toBe(false);
      fireEvent.click(useConfirm);
      await flush();

      expect(setRawCss).toHaveBeenCalledWith('ember', {
        use: true,
        confirmed_notice_hash: 'raw-hash-1',
      });
      // Trial observing phase: raw CSS is enabled, NO host bar or dialog is on screen!
      expect(isRawCssActive()).toBe(true);
      expect(isRawCssEnabled()).toBe(true);
      expect(isRawCssSuspended()).toBe(false);
      expect(screen.queryByTestId('theme-keep-bar')).toBeNull();
      expect(screen.queryByTestId('raw-css-trial-dialog')).toBeNull();
      expect(screen.getByTestId('live-announcer').textContent).toContain('15 seconds');

      // After 15 seconds, the locked trial-end dialog opens and raw CSS is suspended.
      advance(RAW_CSS_TRIAL_SECONDS * 1000);
      await flush();
      const trialDialog = screen.getByTestId('raw-css-trial-dialog');
      expect(trialDialog.closest('[data-protected]')?.getAttribute('data-protected')).toBe('locked');
      expect(isRawCssSuspended()).toBe(true);
      expect(isRawCssEnabled()).toBe(false);
      expect(document.activeElement).toBe(screen.getByTestId('raw-css-trial-back'));
      expect(screen.getByTestId('raw-css-trial-countdown').textContent).toContain('30');

      // "Keep it" ignores clicks during its first 800 ms, then keeps raw CSS and re-enables it.
      fireEvent.click(screen.getByTestId('raw-css-trial-keep'));
      expect(screen.getByTestId('raw-css-trial-dialog')).toBeDefined();
      advance(ARMED_CONFIRM_DELAY_MS);
      fireEvent.click(screen.getByTestId('raw-css-trial-keep'));
      await flush();
      expect(screen.queryByTestId('raw-css-trial-dialog')).toBeNull();
      expect(isRawCssSuspended()).toBe(false);
      expect(isRawCssEnabled()).toBe(true);

      // Re-applying an already-kept raw CSS version does not trigger another trial.
      fireEvent.click(screen.getByTestId('theme-pack-use-base'));
      await flush();
      fireEvent.click(screen.getByTestId('theme-pack-use-ember'));
      await flush();
      expect(useThemeKeepStore.getState().rawCssTrial).toBeNull();

      // Test "Use it without its raw CSS" on a new raw hash.
      act(() => {
        useThemeKeepStore.getState().startRawCssTrial({
          packId: 'ember',
          packName: 'Ember',
          version: '1.0.0',
          rawCssNoticeHash: 'raw-hash-2',
          previousPackId: null,
          withdrawConsentOnRevert: true,
        });
      });
      advance(RAW_CSS_TRIAL_SECONDS * 1000);
      await flush();
      fireEvent.click(screen.getByTestId('raw-css-trial-without-raw'));
      await flush();
      expect(setRawCss).toHaveBeenLastCalledWith('ember', { use: false });
      expect(screen.queryByTestId('raw-css-trial-dialog')).toBeNull();
      expect(isRawCssActive()).toBe(false);

      // Test 30-second auto-revert ("Go back") withdrawing consent and restoring previous theme.
      act(() => {
        useThemeKeepStore.getState().startRawCssTrial({
          packId: 'ember',
          packName: 'Ember',
          version: '1.0.0',
          rawCssNoticeHash: 'raw-hash-3',
          previousPackId: BUILTIN_THEME_ID,
          withdrawConsentOnRevert: true,
        });
      });
      advance(RAW_CSS_TRIAL_SECONDS * 1000);
      await flush();
      expect(screen.getByTestId('raw-css-trial-dialog')).toBeDefined();
      advance(RAW_CSS_TRIAL_DECISION_SECONDS * 1000);
      await flush();
      expect(screen.queryByTestId('raw-css-trial-dialog')).toBeNull();
      expect(patch).toHaveBeenLastCalledWith({ appearance: { theme_pack: BUILTIN_THEME_ID } });
    } finally {
      stopSync();
    }
  });

  it('cancels an active raw CSS trial immediately when safe theme activates', async () => {
    const { client: worker, patch } = fakeWorkerClient({ appearance: { theme_pack: 'ember', raw_theme_css: true } });
    const { client: themes } = fakeThemes([makeRawInstalled({ used: true })]);

    render(<ThemeKeepBar workerClient={worker} themesClient={themes} />);
    act(() => {
      useThemeKeepStore.getState().startRawCssTrial({
        packId: 'ember',
        packName: 'Ember',
        version: '1.0.0',
        rawCssNoticeHash: 'raw-hash-1',
        previousPackId: null,
        withdrawConsentOnRevert: true,
      });
    });
    expect(useThemeKeepStore.getState().rawCssTrial).not.toBeNull();

    act(() => {
      useSafeThemeStore.getState().enter();
    });
    await flush();
    expect(useThemeKeepStore.getState().rawCssTrial).toBeNull();
    expect(patch).not.toHaveBeenCalled();
  });

  it('SafeThemeBanner hides "without its raw CSS" when raw CSS is unconsented and exits cleanly on raw_css_off', async () => {
    const unconsented = makeRawInstalled({ used: false });
    const { client: themes } = fakeThemes([unconsented]);
    useSafeThemeStore.setState({ active: true });
    useAppSettingsStore.setState({ settings: { appearance: { theme_pack: 'ember', raw_theme_css: true } } });
    useThemePackStore.setState({
      list: {
        core_version: '0.2.0',
        contract_version: 1,
        builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
        installed: [unconsented],
      },
      active: makeCompiled('ember'),
    });

    const { rerender } = render(<SafeThemeBanner themesClient={themes} />);
    expect(screen.queryByTestId('safe-theme-without-raw-css')).toBeNull();

    // When raw CSS IS active, clicking exits cleanly even if the daemon reports raw_css_off.
    const rawOffThemes = fakeThemes([makeRawInstalled({ used: true })]);
    rawOffThemes.state.rawSwitchOn = false;
    useThemePackStore.setState({ active: makeCompiled('ember', '/api/themes/ember/raw/r1.css') });
    rerender(<SafeThemeBanner themesClient={rawOffThemes.client} />);
    fireEvent.click(screen.getByTestId('safe-theme-without-raw-css'));
    await flush();
    expect(useSafeThemeStore.getState().active).toBe(false);
  });
});

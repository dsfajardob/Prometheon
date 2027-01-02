import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type {
  CompiledThemePack,
  CoordinatorSettings,
  CoordinatorSettingsResponse,
  EffectivePreferences,
  HarnessCapabilities,
  HarnessOverview,
  InstalledThemePack,
  LanguagesListResponse,
  ThemesListResponse,
} from '@prometheon/contracts';
import {
  createHarnessConfigApiClient,
  useAgentRosterStore,
  useAppSettingsStore,
  useLanguagesStore,
  useThemePackStore,
} from '@prometheon/domain';
import type {
  AppSettingsWithSetup,
  HarnessConfigApiClient,
  LanguagesApiClient,
  SettingsApiClient,
  ThemesApiClient,
  WorkerApiClient,
} from '@prometheon/domain';
import { clearActiveThemePack, setLanguagePack, setLocale, setThemePreference } from '@prometheon/ui';
import AboutSection from '../settings/AboutSection';
import { SettingsClientsContext } from '../settings/SettingsPage';
import { useThemeKeepStore } from '../settings/ThemeKeepBar';
import { FirstRunSetupWizard } from './FirstRunSetupWizard';
import {
  SETUP_COMPLETED_STORAGE_KEY,
  clearLocalSetupCompleted,
  shouldAutoOpenSetupWizard,
  sortWizardThemePacks,
  useSetupWizardStore,
} from './setupWizardStore';

const FORBIDDEN_CLASSES =
  /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

function makeCaps(): HarnessCapabilities {
  return {
    structured_stream: true,
    system_prompt: true,
    resume: true,
    fork: false,
    reasoning_stream: false,
    mcp: true,
    sub_agents: false,
    plan_windows: false,
    list_models: false,
    asset_generation: false,
    reasoning: true,
    session_resume: false,
    session_fork: false,
    cost_reporting: false,
    web_tools: false,
    permission_rules: false,
    local_model_server: false,
  };
}

function makeHarness(
  id: string,
  displayName: string,
  opts: {
    readonly installed: boolean;
    readonly login?: 'signed_in' | 'signed_out' | 'unknown';
    readonly version?: string;
    readonly installHint?: string;
  },
): HarnessOverview {
  return {
    descriptor: {
      harness_id: id,
      harness_class: `${id}Harness`,
      display_name: displayName,
      binary_name: id.toLowerCase(),
      capabilities: makeCaps(),
      commands: [],
      models: [
        { id: `${id}-pro`, label: `${displayName} Pro`, efforts: ['low', 'medium', 'high'] },
        { id: `${id}-fast`, label: `${displayName} Fast`, efforts: [] },
      ],
      default_model: `${id}-pro`,
      ...(opts.installHint !== undefined ? { install_hint: opts.installHint } : {}),
    },
    detection: {
      harness_id: id,
      installed: opts.installed,
      ...(opts.version !== undefined ? { version: opts.version } : {}),
      login: opts.login ?? 'unknown',
    },
  };
}

function makeInstalledPack(
  id: string,
  name: string,
  opts: {
    readonly description?: string;
    readonly appIconPath?: string;
    readonly previewPath?: string;
    readonly modes?: ('light' | 'dark')[];
  } = {},
): InstalledThemePack {
  return {
    manifest: {
      schema_version: 1,
      id,
      name,
      ...(opts.description !== undefined ? { description: opts.description } : {}),
      version: '1.0.0',
      author: 'Prometheon',
      core: { min: '0.1.0' },
      contract: 1,
      modes: opts.modes ?? ['light', 'dark'],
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
      confirmed_notice_hash: `nh-${id}`,
      content_hash: `ch-${id}`,
      origin: 'bundled',
    },
    compiled_hash: `hash-${id}`,
    ...(opts.appIconPath !== undefined ? { app_icon_path: opts.appIconPath } : {}),
    ...(opts.previewPath !== undefined ? { preview_path: opts.previewPath } : {}),
  };
}

function makeCompiled(id: string): CompiledThemePack {
  return {
    id,
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: `hash-${id}`,
    stylesheet: `[data-theme-pack="${id}"] {}`,
    runtime: { slots: {} },
    assets: [],
  };
}

const SAMPLE_THEMES: readonly InstalledThemePack[] = [
  makeInstalledPack('bitfire', 'Bitfire', { description: 'High-contrast ember accent.', previewPath: '/api/themes/bitfire/assets/preview.png' }),
  makeInstalledPack('ink', 'Ink', { description: 'Crisp editorial ink.', appIconPath: '/api/themes/ink/assets/icon.png', previewPath: '/api/themes/ink/assets/preview.png' }),
  makeInstalledPack('bored', 'Bored', { description: 'Calm monochrome craft.' }),
  makeInstalledPack('kiln', 'Kiln', { description: 'Warm ceramic workbench.', appIconPath: '/api/themes/kiln/assets/icon.png', previewPath: '/api/themes/kiln/assets/preview.png' }),
  makeInstalledPack('faceplate', 'Faceplate', { description: 'Tactile hardware faceplate.' }),
  makeInstalledPack('galley', 'Galley', { description: 'Optional community theme.' }),
];

const SAMPLE_HARNESSES: readonly HarnessOverview[] = [
  makeHarness('OpenCode', 'OpenCode', { installed: false, installHint: 'brew install opencode' }),
  makeHarness('Codex', 'Codex', { installed: true, login: 'signed_out', version: '0.32.0' }),
  makeHarness('ClaudeCode', 'Claude Code', { installed: true, login: 'signed_in', version: '2.1.12' }),
];

function fakeWorkerClient(initial: AppSettingsWithSetup = {}) {
  let current: AppSettingsWithSetup = initial;
  const patchSettings = vi.fn((body: AppSettingsWithSetup) => {
    current = {
      ...current,
      ...body,
      ...(body.appearance !== undefined
        ? { appearance: body.appearance === null ? null : { ...(current.appearance ?? {}), ...body.appearance } }
        : {}),
    };
    return Promise.resolve(current);
  });
  const effective = (): EffectivePreferences => ({
    settings: current,
    sources: {},
    default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
  });
  const client: WorkerApiClient = {
    getSettings: vi.fn(() => Promise.resolve(current)),
    patchSettings,
    getEffectivePreferences: vi.fn(() => Promise.resolve(effective())),
    checkLocalModels: vi.fn(),
    uploadAgentAvatar: vi.fn(),
    deleteAgentAvatar: vi.fn(),
    agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(),
    importSettings: vi.fn(),
    resetSettings: vi.fn(),
    getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
  return { client, patchSettings, current: (): AppSettingsWithSetup => current };
}

function fakeThemesClient(installed: readonly InstalledThemePack[] = SAMPLE_THEMES) {
  const listResponse: ThemesListResponse = {
    core_version: '0.2.0',
    contract_version: 1,
    builtin: { id: BUILTIN_THEME_ID, name: 'Base', modes: ['light', 'dark'] },
    default_pack: 'kiln',
    installed: [...installed],
  };
  const compiled = vi.fn((id: string) => Promise.resolve(makeCompiled(id)));
  const get = vi.fn((id: string) => {
    const found = installed.find((p) => p.manifest.id === id);
    return found !== undefined ? Promise.resolve(found) : Promise.reject(new Error('not found'));
  });
  const client: ThemesApiClient = {
    list: vi.fn(() => Promise.resolve(listResponse)),
    preview: vi.fn(),
    install: vi.fn(),
    get,
    compiled,
    setRawCss: vi.fn(),
    remove: vi.fn(),
    address: (path) => path,
  };
  return { client, compiled, get };
}

function fakeHarnessClient(initial: readonly HarnessOverview[] = SAMPLE_HARNESSES) {
  let list = [...initial];
  const listHarnesses = vi.fn(() => Promise.resolve(list));
  const refreshHarnesses = vi.fn(() => Promise.resolve(list));
  const client: HarnessConfigApiClient = {
    ...createHarnessConfigApiClient('http://127.0.0.1:1'),
    listHarnesses,
    refreshHarnesses,
  };
  return {
    client,
    listHarnesses,
    refreshHarnesses,
    setList: (next: readonly HarnessOverview[]): void => { list = [...next]; },
  };
}

function fakeSettingsApiClient(initial: CoordinatorSettings = {}) {
  let current = initial;
  const response = (): CoordinatorSettingsResponse => ({ settings: current, commands: [] });
  const getCoordinatorSettings = vi.fn(() => Promise.resolve(response()));
  const updateCoordinatorSettings = vi.fn((next: CoordinatorSettings) => {
    current = next;
    return Promise.resolve(response());
  });
  const client: SettingsApiClient = { getCoordinatorSettings, updateCoordinatorSettings };
  return { client, getCoordinatorSettings, updateCoordinatorSettings };
}

function fakeLanguagesClient(): LanguagesApiClient {
  const listResp: LanguagesListResponse = {
    core_version: '0.2.0',
    builtin: { language: 'en', name: 'English', keys: 6000 },
    installed: [
      {
        manifest: {
          schema_version: 1,
          language: 'es',
          name: 'Español',
          english_name: 'Spanish',
          version: '1.0.0',
          author: 'Prometheon',
          homepage: null,
          license: 'MIT',
          core: { min: '0.1.0', max: null },
          catalog: 'catalog.json',
        },
        compatibility: { status: 'compatible' },
        report: {
          english_keys: 6000,
          translated: 6000,
          missing: 0,
          missing_keys: [],
          unknown: 0,
          unknown_keys: [],
          mismatched: 0,
          placeholder_mismatches: [],
        },
        record: {
          installed_at_utc_ms: 1700000000000,
          confirmed_notice_hash: 'nh-es',
          content_hash: 'ch-es',
        },
        unusable_reason: null,
      },
    ],
  };
  return {
    list: vi.fn(() => Promise.resolve(listResp)),
    preview: vi.fn(),
    install: vi.fn(),
    get: vi.fn(),
    catalog: vi.fn(() => Promise.resolve({ language: 'es', name: 'Español', version: '1.0.0', messages_hash: 'mh-es', messages: {} })),
    remove: vi.fn(),
  };
}

describe('FirstRunSetupWizard (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    localStorage.clear();
    clearLocalSetupCompleted();
    clearActiveThemePack();
    setThemePreference('light');
    setLanguagePack(null);
    setLocale('en');
    useThemeKeepStore.setState({ pending: null });
    useSetupWizardStore.getState().reset();
    useAgentRosterStore.getState().reset();
    useLanguagesStore.setState({ list: null, error: null });
    useAppSettingsStore.setState({
      settings: {},
      effective: {
        settings: {},
        sources: {},
        default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
      },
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
    setLanguagePack(null);
    setLocale('en');
    vi.restoreAllMocks();
  });

  it('walks through all 4 steps, live-applies themes & color mode, re-checks harnesses, and persists all chosen settings on Finish', async () => {
    const worker = fakeWorkerClient();
    const themes = fakeThemesClient();
    const harness = fakeHarnessClient();
    const settingsApi = fakeSettingsApiClient();
    const languages = fakeLanguagesClient();
    const onClose = vi.fn();

    render(
      <FirstRunSetupWizard
        open
        onClose={onClose}
        workerClient={worker.client}
        themesClient={themes.client}
        harnessClient={harness.client}
        settingsApiClient={settingsApi.client}
        languagesClient={languages}
      />,
    );

    // Step 1: sorted theme cards (kiln first with Recommended badge, then bored, ink, faceplate, bitfire, galley, base)
    await screen.findByTestId('setup-wizard-theme-kiln');
    expect(screen.getByTestId('setup-wizard-step-counter').textContent).toBe('1 / 4');
    const themeCards = Array.from(
      screen.getByTestId('setup-wizard-theme-grid').querySelectorAll<HTMLElement>('[data-testid^="setup-wizard-theme-"]'),
    )
      .map((el) => el.getAttribute('data-testid'))
      .filter((id): id is string => id !== null && !id.startsWith('setup-wizard-theme-badge-'));
    expect(themeCards).toEqual([
      'setup-wizard-theme-kiln',
      'setup-wizard-theme-bored',
      'setup-wizard-theme-ink',
      'setup-wizard-theme-faceplate',
      'setup-wizard-theme-bitfire',
      'setup-wizard-theme-galley',
      'setup-wizard-theme-base',
    ]);
    expect(screen.getByTestId('setup-wizard-theme-badge-kiln').textContent).toBe('Recommended');

    // Prefers app_icon_path over preview_path for Kiln, uses preview_path for Bitfire, and chip-flame icon for Base.
    expect(screen.getByTestId('setup-wizard-theme-kiln').querySelector('img')?.getAttribute('src')).toBe('/api/themes/kiln/assets/icon.png');
    expect(screen.getByTestId('setup-wizard-theme-bitfire').querySelector('img')?.getAttribute('src')).toBe('/api/themes/bitfire/assets/preview.png');
    expect(screen.getByTestId('setup-wizard-theme-base').querySelector('img')?.getAttribute('src')).toBe('/apple-touch-icon.png');

    // Live-applying color mode and theme card triggers immediate PATCH + syncActive.
    fireEvent.click(screen.getByTestId('setup-wizard-mode-dark'));
    await waitFor(() => {
      expect(worker.patchSettings).toHaveBeenCalledWith({ appearance: { theme: 'dark' } });
    });

    fireEvent.click(screen.getByTestId('setup-wizard-theme-ink'));
    await waitFor(() => {
      expect(worker.patchSettings).toHaveBeenCalledWith({ appearance: { theme_pack: 'ink' } });
      expect(themes.compiled).toHaveBeenCalledWith('ink');
    });

    // Zero hardcoded colors / raw palette / transition-all in Step 1.
    const step1Classes = Array.from(screen.getByTestId('first-run-setup-wizard').querySelectorAll('[class]')).flatMap((el) =>
      (el.getAttribute('class') ?? '').split(/\s+/),
    );
    expect(step1Classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);

    // Step 2: Detected Harnesses (live scanner + Re-check button)
    fireEvent.click(screen.getByTestId('setup-wizard-next'));
    expect(screen.getByTestId('setup-wizard-step-counter').textContent).toBe('2 / 4');
    await screen.findByTestId('setup-wizard-harness-ClaudeCode');
    expect(harness.listHarnesses).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('setup-wizard-harnesses-summary').textContent).toBe('1 of 3 harnesses ready');
    expect(screen.getByTestId('setup-wizard-harness-ClaudeCode').getAttribute('data-status')).toBe('ready');
    expect(screen.getByTestId('setup-wizard-harness-Codex').getAttribute('data-status')).toBe('needs_signin');
    expect(screen.getByTestId('setup-wizard-harness-OpenCode').getAttribute('data-status')).toBe('not_installed');
    expect(screen.getByTestId('setup-wizard-harness-OpenCode').textContent).toContain('brew install opencode');

    // Simulate user signing in to Codex in terminal and clicking Re-check harnesses.
    harness.setList([
      makeHarness('ClaudeCode', 'Claude Code', { installed: true, login: 'signed_in', version: '2.1.12' }),
      makeHarness('Codex', 'Codex', { installed: true, login: 'signed_in', version: '0.32.0' }),
      makeHarness('OpenCode', 'OpenCode', { installed: false, installHint: 'brew install opencode' }),
    ]);
    fireEvent.click(screen.getByTestId('setup-wizard-recheck-harnesses'));
    await waitFor(() => {
      expect(harness.refreshHarnesses).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId('setup-wizard-harnesses-summary').textContent).toBe('2 of 3 harnesses ready');
    });

    // Step 3: Default Chat & Orchestrator Harnesses (auto-suggests first ready harness: ClaudeCode)
    fireEvent.click(screen.getByTestId('setup-wizard-next'));
    expect(screen.getByTestId('setup-wizard-step-counter').textContent).toBe('3 / 4');
    const chatSelect = screen.getByTestId('setup-wizard-chat-harness');
    expect(chatSelect).toHaveProperty('value', 'ClaudeCode');
    expect(screen.getByTestId('setup-wizard-chat-suggested')).toBeDefined();

    fireEvent.change(screen.getByTestId('setup-wizard-chat-model'), { target: { value: 'ClaudeCode-pro' } });
    fireEvent.change(screen.getByTestId('setup-wizard-chat-effort'), { target: { value: 'high' } });

    // Pick a dedicated orchestrator harness + model.
    const orchSelect = screen.getByTestId('setup-wizard-orchestrator-harness');
    expect(within(orchSelect).getAllByRole('option')[0]?.textContent).toBe('Same as default harness');
    fireEvent.change(orchSelect, { target: { value: 'Codex' } });
    fireEvent.change(screen.getByTestId('setup-wizard-orchestrator-model'), { target: { value: 'Codex-pro' } });

    // Step 4: Quick preferences & summary (also verify Back navigation preserves choices)
    fireEvent.click(screen.getByTestId('setup-wizard-next'));
    expect(screen.getByTestId('setup-wizard-step-counter').textContent).toBe('4 / 4');
    fireEvent.click(screen.getByTestId('setup-wizard-back'));
    expect(screen.getByTestId('setup-wizard-step-counter').textContent).toBe('3 / 4');
    expect(screen.getByTestId('setup-wizard-chat-model')).toHaveProperty('value', 'ClaudeCode-pro');
    expect(screen.getByTestId('setup-wizard-orchestrator-harness')).toHaveProperty('value', 'Codex');
    fireEvent.click(screen.getByTestId('setup-wizard-next'));
    expect(screen.getByTestId('setup-wizard-step-counter').textContent).toBe('4 / 4');
    fireEvent.change(screen.getByTestId('setup-wizard-display-name'), { target: { value: 'Ada' } });
    fireEvent.change(screen.getByTestId('setup-wizard-language'), { target: { value: 'es' } });
    fireEvent.click(screen.getByTestId('setup-wizard-start-page-dashboard'));
    fireEvent.click(screen.getByTestId('setup-wizard-keep-awake'));
    fireEvent.click(screen.getByTestId('setup-wizard-notifications'));

    expect(screen.getByTestId('setup-wizard-summary-theme').textContent).toBe('Ink');
    expect(screen.getByTestId('setup-wizard-summary-mode').textContent).toBe('Dark');
    expect(screen.getByTestId('setup-wizard-summary-chat').textContent).toBe('Claude Code · Claude Code Pro');
    expect(screen.getByTestId('setup-wizard-summary-orchestrator').textContent).toBe('Codex · Codex Pro');

    // Finish setup saves setup_completed: true + chosen preferences + coordinator settings + localStorage flag.
    fireEvent.click(screen.getByTestId('setup-wizard-finish'));
    await waitFor(() => {
      expect(onClose).toHaveBeenCalledTimes(1);
    });

    expect(localStorage.getItem(SETUP_COMPLETED_STORAGE_KEY)).toBe('1');
    expect(worker.current()).toMatchObject({
      setup_completed: true,
      appearance: { theme: 'dark', theme_pack: 'ink' },
      default_cli: { harness_id: 'ClaudeCode', model: 'ClaudeCode-pro', effort: 'high' },
      profile: { display_name: 'Ada' },
      locale: { language: 'es' },
      start_page: 'dashboard',
      keep_awake_while_running: true,
      notifications: { enabled: true },
    });
    expect(settingsApi.updateCoordinatorSettings).toHaveBeenCalledWith({
      default_harness_id: 'Codex',
      model_override: 'Codex-pro',
    });
  });

  it('persists setup_completed and localStorage fallback when skipping or pressing Escape', async () => {
    const worker = fakeWorkerClient();
    const onClose = vi.fn();

    const { rerender } = render(
      <FirstRunSetupWizard open onClose={onClose} workerClient={worker.client} />,
    );
    fireEvent.click(screen.getByTestId('setup-wizard-skip'));
    await waitFor(() => {
      expect(onClose).toHaveBeenCalledTimes(1);
    });
    expect(worker.patchSettings).toHaveBeenCalledWith({ setup_completed: true });
    expect(localStorage.getItem(SETUP_COMPLETED_STORAGE_KEY)).toBe('1');

    // Pressing Escape also closes cleanly and sets fallback.
    clearLocalSetupCompleted();
    const worker2 = fakeWorkerClient();
    const onClose2 = vi.fn();
    act(() => {
      useAppSettingsStore.setState({
        settings: {},
        effective: {
          settings: {},
          sources: {},
          default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
        },
      });
    });
    rerender(<FirstRunSetupWizard open onClose={onClose2} workerClient={worker2.client} />);
    await act(async () => {
      fireEvent.keyDown(window, { key: 'Escape' });
      await Promise.resolve();
    });
    await waitFor(() => {
      expect(onClose2).toHaveBeenCalledTimes(1);
    });
    expect(localStorage.getItem(SETUP_COMPLETED_STORAGE_KEY)).toBe('1');
  });

  it('enforces all four first-run auto-open guards strictly and supports replay from Settings -> About', () => {
    const loadedEffective: EffectivePreferences = {
      settings: {},
      sources: {},
      default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
    };

    // Guard 1: disabled by default (protects existing unit tests)
    expect(shouldAutoOpenSetupWizard({ enabled: false, settings: {}, effective: loadedEffective })).toBe(false);
    // Guard 2: daemon settings not loaded yet
    expect(shouldAutoOpenSetupWizard({ enabled: true, settings: {}, effective: null })).toBe(false);
    // All 4 guards satisfied -> opens!
    expect(shouldAutoOpenSetupWizard({ enabled: true, settings: {}, effective: loadedEffective })).toBe(true);
    // Guard 3a: setup_completed === true
    expect(
      shouldAutoOpenSetupWizard({ enabled: true, settings: { setup_completed: true }, effective: loadedEffective }),
    ).toBe(false);
    // Guard 3b: localStorage fallback
    localStorage.setItem(SETUP_COMPLETED_STORAGE_KEY, '1');
    expect(shouldAutoOpenSetupWizard({ enabled: true, settings: {}, effective: loadedEffective })).toBe(false);
    clearLocalSetupCompleted();
    // Guard 4: pre-existing configured setup
    expect(
      shouldAutoOpenSetupWizard({
        enabled: true,
        settings: { default_cli: { harness_id: 'ClaudeCode' } },
        effective: loadedEffective,
      }),
    ).toBe(false);
    expect(
      shouldAutoOpenSetupWizard({
        enabled: true,
        settings: { appearance: { theme_pack: 'kiln' } },
        effective: loadedEffective,
      }),
    ).toBe(false);
    expect(
      shouldAutoOpenSetupWizard({
        enabled: true,
        settings: { profile: { display_name: 'Ada' } },
        effective: loadedEffective,
      }),
    ).toBe(false);

    // Replay button in Settings -> About reopens the wizard store anytime.
    const { client } = fakeWorkerClient({ setup_completed: true });
    render(
      <SettingsClientsContext.Provider value={{ workerClient: client }}>
        <AboutSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </SettingsClientsContext.Provider>,
    );
    expect(useSetupWizardStore.getState().isOpen).toBe(false);
    fireEvent.click(screen.getByTestId('settings-run-setup-wizard'));
    expect(useSetupWizardStore.getState().isOpen).toBe(true);
  });

  it('sorts featured theme packs cleanly and filters out unusable packs', () => {
    const unusable: InstalledThemePack = {
      ...makeInstalledPack('broken', 'Broken'),
      compiled_hash: null,
      unusable: { code: 'nothing_to_use' },
    };
    const sorted = sortWizardThemePacks([...SAMPLE_THEMES, unusable]);
    expect(sorted.map((p) => p.manifest.id)).toEqual(['kiln', 'bored', 'ink', 'faceplate', 'bitfire', 'galley']);
  });
});

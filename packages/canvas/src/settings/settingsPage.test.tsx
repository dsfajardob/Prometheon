import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { createPluginRegistry } from '@prometheon/contracts';
import type {
  AgentProfile,
  AppSettings,
  EffectivePreferences,
  HarnessCapabilities,
  HarnessOverview,
  SettingsSectionPlugin,
  SettingsSectionProps,
} from '@prometheon/contracts';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';
import {
  useAgentRosterStore,
  useAppSettingsStore,
  useNavigationStore,
} from '@prometheon/domain';
import type { CatalogApiClient, WorkerApiClient } from '@prometheon/domain';
import { AppSidebar } from '../AppSidebar';
import { AgentsTab } from '../workspace/AgentsTab';
import { createDefaultPluginRegistry } from '../registry';
import { runtimeLimitsSectionPlugin } from './builtinSections';
import { SettingsPage } from './SettingsPage';
import { searchSettings } from './settingsSearch';

const REGISTRY = createDefaultPluginRegistry();
const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

const EMPTY_CAPS: HarnessCapabilities = {
  structured_stream: true,
  system_prompt: true,
  resume: true,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
  reasoning: false,
  session_resume: false,
  session_fork: false,
  cost_reporting: false,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
};

const HARNESSES: readonly HarnessOverview[] = [
  {
    descriptor: {
      harness_id: 'ClaudeCode',
      harness_class: 'ClaudeCodeHarness',
      display_name: 'Claude Code',
      binary_name: 'claude',
      capabilities: EMPTY_CAPS,
      commands: [],
      models: [{ id: 'claude-sonnet-4-6', label: 'Claude Sonnet 4.6', efforts: ['Medium'] }],
    },
    detection: {
      harness_id: 'ClaudeCode',
      installed: true,
      version: '2.1.12',
      resolved_path: '/usr/local/bin/claude',
      login: 'unknown',
    },
  },
  {
    descriptor: {
      harness_id: 'Codex',
      harness_class: 'CodexHarness',
      display_name: 'Codex',
      binary_name: 'codex',
      capabilities: EMPTY_CAPS,
      commands: [],
      models: [{ id: 'gpt-5.4', label: 'GPT-5.4', efforts: ['High'] }],
    },
    detection: {
      harness_id: 'Codex',
      installed: true,
      version: '0.32.0',
      resolved_path: '/usr/local/bin/codex',
      login: 'unknown',
    },
  },
];

const CATALOG_CLIENT: CatalogApiClient = {
  getCatalog: () => Promise.resolve({ schema_version: 1, harnesses: {} }),
  putCatalog: (file) => Promise.resolve(file),
  refreshCatalog: () => Promise.resolve([]),
};

describe('SettingsPage (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useNavigationStore.getState().resetNavigation();
  });

  afterEach(() => {
    cleanup();
    useNavigationStore.getState().resetNavigation();
    useAgentRosterStore.getState().reset();
    vi.restoreAllMocks();
  });

  it('opens Settings from sidebar footer, shows Runtime and limits without the moved folder control, and asks once when leaving with unsaved edits', async () => {
    const workerClient: WorkerApiClient = {
      getSettings: vi.fn<() => Promise<AppSettings>>().mockResolvedValue({ workspace_root: '/Users/dev/old', legacy_code_check_command: 'cargo test' }),
      patchSettings: vi.fn<(settings: AppSettings) => Promise<AppSettings>>(),
      getEffectivePreferences: vi.fn(),
      checkLocalModels: vi.fn(),
      uploadAgentAvatar: vi.fn(),
      deleteAgentAvatar: vi.fn(),
      agentAvatarUrl: (id) => `http://127.0.0.1:4321/api/agents/${id}/avatar`,
      exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
    };

    function SettingsShell() {
      const activePage = useNavigationStore((s) => s.activePage);
      return (
        <div className="flex">
          <AppSidebar
            savedFlows={[]}
            activeFlowId="flow_1"
            onSelectFlow={vi.fn()}
            onCreateNewFlowForProject={vi.fn()}
            onApplyProjectRepo={vi.fn()}
          />
          {activePage === 'settings' ? (
            <SettingsPage registry={REGISTRY} harnesses={HARNESSES} workerClient={workerClient} catalogClient={CATALOG_CLIENT} />
          ) : (
            <AgentsTab
              projectId={null}
              agents={[]}
              harnesses={HARNESSES}
              workerClient={workerClient}
              onCreateAgent={vi.fn()}
              onUpdateAgent={vi.fn()}
              onDuplicateAgent={vi.fn()}
              onDeleteAgent={vi.fn()}
            />
          )}
        </div>
      );
    }

    render(<SettingsShell />);

    // Runtime settings is no longer in the Agents menu.
    fireEvent.pointerDown(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    expect(screen.queryByTestId('agents-runtime-settings-button')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
    expect(screen.getByTestId('page-settings')).toBeDefined();
    expect(navLabels()).toEqual(['Personal', 'Defaults', 'Orchestrator', 'Appearance', 'Notifications', 'Projects', 'Runtime and limits', 'Plans and prices', 'Plugins', 'Data and storage', 'About']);
    fireEvent.click(screen.getByTestId('settings-nav-runtime'));
    expect(await screen.findByTestId('settings-section-stall-guard')).toBeDefined();
    expect(screen.queryByTestId('settings-workspace-root-input')).toBeNull();
    expect(screen.queryByText(/settings\.json/i)).toBeNull();
    expect(screen.queryByText('cargo test')).toBeNull();

    // An unsaved edit asks once on leaving; Stay keeps Settings, Leave proceeds.
    fireEvent.change(screen.getByTestId('stall-warn-minutes'), { target: { value: '7' } });
    act(() => { useNavigationStore.getState().setActivePage('agents'); });
    expect(useNavigationStore.getState().activePage).toBe('settings');
    fireEvent.click(screen.getByTestId('settings-leave-stay'));
    expect(screen.queryByTestId('settings-leave-dialog')).toBeNull();
    act(() => { useNavigationStore.getState().setActivePage('agents'); });
    fireEvent.click(screen.getByTestId('settings-leave-confirm'));
    expect(useNavigationStore.getState().activePage).toBe('agents');
  });

  function sectionsRegistry(runtimeLoad: SettingsSectionPlugin['loadComponent'], personalLoad: SettingsSectionPlugin['loadComponent']) {
    const personal: SettingsSectionPlugin = {
      id: 'personal', label: 'Personal', order: 10, loadComponent: personalLoad,
      searchEntries: () => [{ id: 'theme', label: 'Theme', keywords: ['dark', 'light'] }],
    };
    const hidden: SettingsSectionPlugin = { id: 'hidden', label: 'Hidden', order: 20, loadComponent: personalLoad, isAvailable: () => false };
    return createPluginRegistry(STARTER_NODE_PLUGINS, [], {
      settingsSections: [{ ...runtimeLimitsSectionPlugin, loadComponent: runtimeLoad }, hidden, personal],
    });
  }
  const personalModule = { default: (p: SettingsSectionProps) => <p data-testid="personal-body">{p.focusedEntryId ?? 'none'}</p> };
  function fakeWorker(): WorkerApiClient {
    return {
      getSettings: vi.fn<() => Promise<AppSettings>>().mockResolvedValue({ default_orchestrator_harness: 'ClaudeCode', workspace_root: '/w', default_max_parallel_cards: 2 }),
      patchSettings: vi.fn(), getEffectivePreferences: vi.fn(), checkLocalModels: vi.fn(),
      uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
      exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
    };
  }
  const navLabels = (): string[] => Array.from(screen.getByTestId('settings-section-list').querySelectorAll('button')).map((b) => b.textContent ?? '');

  it('lists sections by order, loads only the open one, hides unavailable ones and worker-backed ones without a client', async () => {
    const runtimeLoad = vi.fn(runtimeLimitsSectionPlugin.loadComponent);
    const personalLoad = vi.fn(() => Promise.resolve(personalModule));
    const registry = sectionsRegistry(runtimeLoad, personalLoad);
    useNavigationStore.getState().setActivePage('settings');
    const view = render(<SettingsPage registry={registry} harnesses={HARNESSES} workerClient={fakeWorker()} catalogClient={CATALOG_CLIENT} />);
    expect(navLabels()).toEqual(['Personal', 'Runtime and limits']);
    expect(screen.getByTestId('settings-nav-personal').getAttribute('aria-current')).toBe('page');
    expect(await screen.findByTestId('personal-body')).toBeDefined();
    expect(runtimeLoad).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('settings-nav-runtime'));
    expect(await screen.findByTestId('settings-section-stall-guard')).toBeDefined();
    expect(screen.getByTestId('settings-section-models')).toBeDefined();
    expect(screen.getByTestId('settings-nav-runtime').getAttribute('aria-current')).toBe('page');
    expect(runtimeLoad).toHaveBeenCalledTimes(1);
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
    view.unmount();

    const fetchSpy = vi.spyOn(globalThis, 'fetch');
    render(<SettingsPage registry={registry} harnesses={HARNESSES} catalogClient={null} />);
    expect(navLabels()).toEqual(['Personal']);
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it('search replaces the list, Escape clears it, and a hit opens its section and focuses its row', async () => {
    const registry = sectionsRegistry(runtimeLimitsSectionPlugin.loadComponent, () => Promise.resolve(personalModule));
    useNavigationStore.getState().setActivePage('settings');
    render(<SettingsPage registry={registry} harnesses={HARNESSES} workerClient={fakeWorker()} catalogClient={CATALOG_CLIENT} />);
    const search = screen.getByTestId('settings-search');
    fireEvent.change(search, { target: { value: 'STALL' } });
    expect(screen.queryByTestId('settings-section-list')).toBeNull();
    fireEvent.keyDown(search, { key: 'Escape' });
    expect(navLabels()).toEqual(['Personal', 'Runtime and limits']);
    fireEvent.change(search, { target: { value: 'stall minutes' } });
    fireEvent.click(screen.getByTestId('settings-search-hit-runtime-stall-guard'));
    expect(screen.getByTestId('settings-nav-runtime').getAttribute('aria-current')).toBe('page');
    const row = await screen.findByTestId('settings-section-stall-guard');
    await waitFor(() => { expect(document.activeElement).toBe(row); });
  });

  it('a Runtime panel save reloads the settings store, so settings and effective match the saved values', async () => {
    let current: AppSettings = { default_orchestrator_harness: 'ClaudeCode', workspace_root: '/w', default_max_parallel_cards: 2 };
    const effective = (settings: AppSettings): EffectivePreferences => ({
      settings, sources: {}, default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
    });
    const workerClient: WorkerApiClient = {
      ...fakeWorker(),
      getSettings: vi.fn(() => Promise.resolve(current)),
      getEffectivePreferences: vi.fn(() => Promise.resolve(effective(current))),
      patchSettings: vi.fn((patch: AppSettings) => { current = { ...current, ...patch }; return Promise.resolve(current); }),
    };
    useAppSettingsStore.setState({ settings: current, effective: effective(current), projectEffective: {}, loading: false, fieldErrors: {} });
    const registry = sectionsRegistry(runtimeLimitsSectionPlugin.loadComponent, () => Promise.resolve(personalModule));
    useNavigationStore.getState().openSettings('runtime');
    render(<SettingsPage registry={registry} harnesses={HARNESSES} workerClient={workerClient} catalogClient={CATALOG_CLIENT} />);
    await waitFor(() => { expect(screen.getByTestId('stall-warn-minutes').getAttribute('value')).toBe('5'); });
    fireEvent.change(screen.getByTestId('stall-warn-minutes'), { target: { value: '7' } });
    fireEvent.click(screen.getByTestId('stall-guard-save'));
    await waitFor(() => { expect(useAppSettingsStore.getState().settings.stall_warn_minutes).toBe(7); });
    const state = useAppSettingsStore.getState();
    expect(state.settings).toEqual(current);
    expect(state.effective?.settings).toEqual(current);
  });

  it('finds Rounds kept in full by rounds, and opens the panel that holds it', () => {
    const hits = searchSettings([runtimeLimitsSectionPlugin], 'rounds');
    expect(hits.map((h) => [h.entryId, h.label])).toEqual([['kept-rounds', 'Rounds kept in full']]);
  });

  it('announces the result count, and a section hit moves focus to that section in the list', async () => {
    const registry = sectionsRegistry(runtimeLimitsSectionPlugin.loadComponent, () => Promise.resolve(personalModule));
    useNavigationStore.getState().setActivePage('settings');
    render(<SettingsPage registry={registry} harnesses={HARNESSES} workerClient={fakeWorker()} catalogClient={CATALOG_CLIENT} />);
    const status = screen.getByRole('status');
    expect(status.getAttribute('aria-live')).toBe('polite');
    const search = screen.getByTestId('settings-search');
    fireEvent.change(search, { target: { value: 'nothing like this' } });
    expect(status.textContent).toBe('No setting matches.');
    fireEvent.change(search, { target: { value: 'theme' } });
    expect(status.textContent).toBe('1 setting found.');
    fireEvent.change(search, { target: { value: 'runtime and' } });
    search.focus();
    fireEvent.click(screen.getByTestId('settings-search-hit-runtime-section'));
    expect(status.textContent).toBe('');
    await waitFor(() => { expect(document.activeElement).toBe(screen.getByTestId('settings-nav-runtime')); });
    expect(screen.getByTestId('settings-nav-runtime').getAttribute('aria-current')).toBe('page');
  });

  it('asks once before switching section with unsaved changes', async () => {
    const registry = sectionsRegistry(runtimeLimitsSectionPlugin.loadComponent, () => Promise.resolve(personalModule));
    useNavigationStore.getState().openSettings('runtime');
    render(<SettingsPage registry={registry} harnesses={HARNESSES} workerClient={fakeWorker()} catalogClient={CATALOG_CLIENT} />);
    await waitFor(() => { expect(screen.getByTestId('stall-warn-minutes').getAttribute('value')).toBe('5'); });
    fireEvent.change(screen.getByTestId('stall-warn-minutes'), { target: { value: '7' } });
    fireEvent.click(screen.getByTestId('settings-nav-personal'));
    fireEvent.click(screen.getByTestId('settings-leave-stay'));
    expect(screen.getByTestId('settings-nav-runtime').getAttribute('aria-current')).toBe('page');
    fireEvent.click(screen.getByTestId('settings-nav-personal'));
    fireEvent.click(screen.getByTestId('settings-leave-confirm'));
    expect(await screen.findByTestId('personal-body')).toBeDefined();
    expect(screen.queryByTestId('settings-leave-dialog')).toBeNull();
  });

  it('routes avatar upload through roster store + workerClient without raw fetch and shows versioned URL on card', async () => {
    const fetchSpy = vi.fn<typeof fetch>();
    vi.stubGlobal('fetch', fetchSpy);
    const baseUiMeta = {
      category: 'Dev' as const,
      archived: false,
      icon_glyph: null,
      icon_color: 'blue',
      brain_write: false,
      stop_on_repeat: true,
      fallback_models: [],
      fallback_when_judging: false,
      quota_windows: [],
      avatar_file: null,
    };
    const agent: AgentProfile = {
      id: 'agt_avatar_01',
      project_id: null,
      name: 'Avatar Worker',
      role: 'Handles pictures',
      avatar_cas_hash: null,
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'ClaudeCode',
        model: 'claude-sonnet-4-6',
        effort: 'Medium',
        system_prompt: '',
        main_prompt: '{{brief}}',
        tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      },
      output_contract: { kind: 'text', expected_files: [] },
      budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
      ui_meta: baseUiMeta,
      created_at_utc_ms: 1700000000000,
      updated_at_utc_ms: 1700000000000,
    };
    const updatedAgent: AgentProfile = {
      ...agent,
      updated_at_utc_ms: 1700000042000,
      ui_meta: { ...baseUiMeta, avatar_file: 'agt_avatar_01.avatar.png' },
    };
    useAgentRosterStore.setState({ agents: [agent] });
    const uploadAgentAvatar = vi.fn<WorkerApiClient['uploadAgentAvatar']>().mockResolvedValue(updatedAgent);
    const workerClient: WorkerApiClient = {
      getSettings: vi.fn<() => Promise<AppSettings>>().mockResolvedValue({}),
      patchSettings: vi.fn(),
      getEffectivePreferences: vi.fn(),
      checkLocalModels: vi.fn(),
      uploadAgentAvatar,
      deleteAgentAvatar: vi.fn(),
      agentAvatarUrl: (id) => `http://127.0.0.1:4321/api/agents/${id}/avatar`,
      exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
    };
    function StoreBoundAgentsTab() {
      const storeAgents = useAgentRosterStore((s) => s.agents);
      return (
        <AgentsTab
          projectId={null}
          agents={storeAgents}
          harnesses={HARNESSES}
          workerClient={workerClient}
          onCreateAgent={vi.fn()}
          onUpdateAgent={vi.fn()}
          onDuplicateAgent={vi.fn()}
          onDeleteAgent={vi.fn()}
        />
      );
    }
    render(<StoreBoundAgentsTab />);
    fireEvent.click(screen.getByTestId('agent-edit-agt_avatar_01'));
    const png = new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'local.png', { type: 'image/png' });
    fireEvent.change(screen.getByTestId('agent-avatar-file-input'), { target: { files: [png] } });
    await waitFor(() => {
      expect(uploadAgentAvatar).toHaveBeenCalledWith('agt_avatar_01', png);
    });
    expect(useAgentRosterStore.getState().agents[0]?.ui_meta?.avatar_file).toBe('agt_avatar_01.avatar.png');
    fireEvent.click(screen.getByRole('button', { name: /back to agents/i }));
    const cardAvatar = await screen.findByTestId('agent-avatar-agt_avatar_01');
    expect(cardAvatar.tagName).toBe('IMG');
    expect(cardAvatar.getAttribute('src')).toBe('http://127.0.0.1:4321/api/agents/agt_avatar_01/avatar?v=1700000042000');
    expect(fetchSpy).not.toHaveBeenCalled();
  });
});

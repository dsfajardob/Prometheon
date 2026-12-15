import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type {
  AgentProfile,
  AppSettings,
  BrowseDirectoryResponse,
  HarnessCapabilities,
  HarnessOverview,
} from '@prometheon/contracts';
import { Spec002ApiError, useAgentRosterStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { AgentsTab } from './AgentsTab';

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

describe('RuntimeSettingsDrawer via AgentsTab ActionMenu (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('opens from ActionMenu, loads settings, selects workspace_root via FolderPickerModal, saves, and shows 422 errors', async () => {
    const initialSettings: AppSettings = {
      default_orchestrator_harness: 'ClaudeCode',
      workspace_root: '/Users/dev/old',
      default_max_parallel_cards: 2,
      legacy_code_check_command: 'cargo test',
    };
    const putSettings = vi
      .fn<(settings: AppSettings) => Promise<AppSettings>>()
      .mockResolvedValueOnce({
        default_orchestrator_harness: 'Codex',
        workspace_root: '/Users/dev/repos',
        default_max_parallel_cards: 4,
        legacy_code_check_command: 'cargo test',
      })
      .mockRejectedValueOnce(
        new Spec002ApiError(422, 'Settings validation failed', [
          {
            field: 'default_max_parallel_cards',
            code: 'invalid_field',
            message: 'Daemon rejected parallel card cap',
          },
        ]),
      );

    const workerClient: WorkerApiClient = {
      getSettings: vi.fn<() => Promise<AppSettings>>().mockResolvedValue(initialSettings),
      putSettings,
      uploadAgentAvatar: vi.fn(),
      deleteAgentAvatar: vi.fn(),
      agentAvatarUrl: (id) => `http://127.0.0.1:4321/api/agents/${id}/avatar`,
    };

    const onBrowseDirectory = vi
      .fn<(path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>>()
      .mockResolvedValue({
        current_path: '/Users/dev/repos',
        parent_path: '/Users/dev',
        is_writable_on_disk: true,
        entries: [],
        shortcuts: [],
      });

    render(
      <AgentsTab
        projectId={null}
        agents={[]}
        harnesses={HARNESSES}
        workerClient={workerClient}
        onBrowseDirectory={onBrowseDirectory}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
      />,
    );

    // Open ActionMenu and click Runtime settings.
    fireEvent.pointerDown(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    const menuItem = await screen.findByTestId('agents-runtime-settings-button');
    fireEvent.click(menuItem);

    // Drawer loads settings and never renders legacy_code_check_command.
    await waitFor(() => {
      expect(
        screen.getByTestId('settings-workspace-root-input').getAttribute('value'),
      ).toBe('/Users/dev/old');
    });
    expect(screen.queryByText('cargo test')).toBeNull();

    // Pick workspace_root via FolderPickerModal.
    fireEvent.click(screen.getByTestId('settings-workspace-root-browse'));
    const selectBtn = await screen.findByRole('button', { name: /select folder/i });
    fireEvent.click(selectBtn);

    await waitFor(() => {
      expect(
        screen.getByTestId('settings-workspace-root-input').getAttribute('value'),
      ).toBe('/Users/dev/repos');
    });

    // Update harness + max parallel cards and save.
    fireEvent.change(screen.getByLabelText('Default orchestrator harness'), {
      target: { value: 'Codex' },
    });
    fireEvent.change(screen.getByTestId('settings-max-parallel-input'), {
      target: { value: '4' },
    });
    fireEvent.click(screen.getByTestId('runtime-settings-save'));

    await waitFor(() => {
      expect(putSettings).toHaveBeenCalledTimes(1);
    });
    expect(putSettings.mock.calls[0]?.[0]).toEqual({
      default_orchestrator_harness: 'Codex',
      workspace_root: '/Users/dev/repos',
      default_max_parallel_cards: 4,
      legacy_code_check_command: 'cargo test',
    });
    expect(screen.getByTestId('runtime-settings-status').textContent).toBe('Settings saved.');

    // Trigger 422 error from daemon on second save and verify inline error.
    fireEvent.click(screen.getByTestId('runtime-settings-save'));
    expect(await screen.findByText('Daemon rejected parallel card cap')).toBeDefined();
  });

  it('keeps Save disabled after a failed settings load so stored values cannot be erased', async () => {
    const putSettings = vi.fn<(settings: AppSettings) => Promise<AppSettings>>();
    const workerClient: WorkerApiClient = {
      getSettings: vi.fn<() => Promise<AppSettings>>().mockRejectedValue(new Error('Daemon offline')),
      putSettings, uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(),
      agentAvatarUrl: (id) => `http://127.0.0.1:4321/api/agents/${id}/avatar`,
    };
    render(
      <AgentsTab
        projectId={null} agents={[]} harnesses={HARNESSES} workerClient={workerClient}
        onCreateAgent={vi.fn()} onUpdateAgent={vi.fn()} onDuplicateAgent={vi.fn()} onDeleteAgent={vi.fn()}
      />,
    );
    fireEvent.pointerDown(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(await screen.findByTestId('agents-runtime-settings-button'));
    expect(await screen.findByText('Daemon offline')).toBeDefined();
    expect(screen.getByTestId('runtime-settings-save').hasAttribute('disabled')).toBe(true);
    fireEvent.submit(screen.getByTestId('runtime-settings-form'));
    expect(putSettings).not.toHaveBeenCalled();
  });

  it('routes avatar upload through roster store + workerClient without raw fetch and shows versioned URL on card', async () => {
    const fetchSpy = vi.fn<typeof fetch>();
    vi.stubGlobal('fetch', fetchSpy);
    const baseUiMeta = {
      category: 'Dev' as const, archived: false, icon_glyph: null, icon_color: 'blue',
      brain_write: false, stop_on_repeat: true, fallback_models: [], fallback_when_judging: false, quota_windows: [], avatar_file: null,
    };
    const agent: AgentProfile = {
      id: 'agt_avatar_01', project_id: null, name: 'Avatar Worker', role: 'Handles pictures', avatar_cas_hash: null,
      runtime: {
        runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'claude-sonnet-4-6', effort: 'Medium',
        system_prompt: '', main_prompt: '{{brief}}', tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      },
      output_contract: { kind: 'text', expected_files: [] },
      budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
      ui_meta: baseUiMeta, created_at_utc_ms: 1700000000000, updated_at_utc_ms: 1700000000000,
    };
    const updatedAgent: AgentProfile = {
      ...agent, updated_at_utc_ms: 1700000042000,
      ui_meta: { ...baseUiMeta, avatar_file: 'agt_avatar_01.avatar.png' },
    };
    useAgentRosterStore.setState({ agents: [agent] });
    const uploadAgentAvatar = vi.fn<WorkerApiClient['uploadAgentAvatar']>().mockResolvedValue(updatedAgent);
    const workerClient: WorkerApiClient = {
      getSettings: vi.fn<() => Promise<AppSettings>>().mockResolvedValue({}),
      putSettings: vi.fn(), uploadAgentAvatar, deleteAgentAvatar: vi.fn(),
      agentAvatarUrl: (id) => `http://127.0.0.1:4321/api/agents/${id}/avatar`,
    };
    function StoreBoundAgentsTab() {
      const storeAgents = useAgentRosterStore((s) => s.agents);
      return (
        <AgentsTab
          projectId={null} agents={storeAgents} harnesses={HARNESSES} workerClient={workerClient}
          onCreateAgent={vi.fn()} onUpdateAgent={vi.fn()} onDuplicateAgent={vi.fn()} onDeleteAgent={vi.fn()}
        />
      );
    }
    render(<StoreBoundAgentsTab />);
    fireEvent.click(screen.getByTestId('agent-edit-agt_avatar_01'));
    const png = new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'local.png', { type: 'image/png' });
    fireEvent.change(screen.getByTestId('agent-avatar-file-input'), { target: { files: [png] } });
    await waitFor(() => { expect(uploadAgentAvatar).toHaveBeenCalledWith('agt_avatar_01', png); });
    expect(useAgentRosterStore.getState().agents[0]?.ui_meta?.avatar_file).toBe('agt_avatar_01.avatar.png');
    fireEvent.click(screen.getByRole('button', { name: /back to agents/i }));
    const cardAvatar = await screen.findByTestId('agent-avatar-agt_avatar_01');
    expect(cardAvatar.tagName).toBe('IMG');
    expect(cardAvatar.getAttribute('src')).toBe('http://127.0.0.1:4321/api/agents/agt_avatar_01/avatar?v=1700000042000');
    expect(fetchSpy).not.toHaveBeenCalled();
    useAgentRosterStore.getState().reset();
  });
});

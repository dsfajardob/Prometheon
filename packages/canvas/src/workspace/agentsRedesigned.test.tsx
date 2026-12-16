import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  FlowGraph,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { createStarterAgents, useNavigationStore } from '@prometheon/domain';
import type { HarnessConfigApiClient } from '@prometheon/domain';
import {
  AgentsTab,
  resolveProviderFromDescription,
} from './AgentsTab';

const EMPTY_CAPABILITIES: HarnessOverview['descriptor']['capabilities'] = {
  structured_stream: false,
  system_prompt: false,
  resume: false,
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

function makeHarnesses(): readonly HarnessOverview[] {
  const entries: readonly {
    readonly id: string;
    readonly display_name: string;
    readonly binary_name: string;
    readonly installed: boolean;
    readonly version: string | null;
    readonly resolved_path: string | null;
    readonly models: readonly {
      readonly id: string;
      readonly label: string;
      readonly efforts: readonly string[];
    }[];
  }[] = [
    {
      id: 'ClaudeCode',
      display_name: 'Claude Code',
      binary_name: 'claude',
      installed: true,
      version: '2.1.0',
      resolved_path: '/usr/local/bin/claude',
      models: [
        {
          id: 'claude-sonnet-4-6',
          label: 'Claude Sonnet 4.6',
          efforts: ['low', 'medium', 'high'],
        },
        {
          id: 'claude-opus-4-6',
          label: 'Claude Opus 4.6',
          efforts: ['low', 'medium', 'high', 'max'],
        },
      ],
    },
    {
      id: 'Codex',
      display_name: 'Codex',
      binary_name: 'codex',
      installed: true,
      version: '0.9.1',
      resolved_path: '/usr/local/bin/codex',
      models: [
        {
          id: 'gpt-5.4',
          label: 'GPT-5.4',
          efforts: ['low', 'medium', 'high', 'max'],
        },
      ],
    },
    {
      id: 'Antigravity',
      display_name: 'Antigravity',
      binary_name: 'agy',
      installed: true,
      version: '1.5.0',
      resolved_path: '/usr/local/bin/agy',
      models: [
        {
          id: 'gemini-3-pro',
          label: 'Gemini 3 Pro',
          efforts: ['low', 'medium', 'high'],
        },
      ],
    },
    {
      id: 'Pi',
      display_name: 'Pi',
      binary_name: 'pi',
      installed: true,
      version: '0.4.0',
      resolved_path: '/usr/local/bin/pi',
      models: [{ id: 'pi-default', label: 'Pi Default', efforts: [] }],
    },
    {
      id: 'OpenCode',
      display_name: 'OpenCode',
      binary_name: 'opencode',
      installed: true,
      version: '0.3.0',
      resolved_path: '/usr/local/bin/opencode',
      models: [
        {
          id: 'claude-sonnet-4-6',
          label: 'Claude Sonnet 4.6',
          efforts: ['low', 'medium', 'high'],
        },
      ],
    },
    {
      id: 'Hermes',
      display_name: 'Hermes',
      binary_name: 'hermes',
      installed: false,
      version: null,
      resolved_path: null,
      models: [],
    },
  ];
  return entries.map((entry) => ({
    descriptor: {
      harness_id: entry.id,
      harness_class: `${entry.id}Harness`,
      display_name: entry.display_name,
      binary_name: entry.binary_name,
      capabilities: EMPTY_CAPABILITIES,
      commands: [],
      models: entry.models.map((m) => ({
        id: m.id,
        label: m.label,
        efforts: [...m.efforts],
      })),
    },
    detection: {
      harness_id: entry.id,
      installed: entry.installed,
      version: entry.version,
      resolved_path: entry.resolved_path,
      login: 'unknown',
    },
  }));
}

describe('Redesigned Agents Page & InsideAgentEditor', () => {
  beforeEach(() => {
    useNavigationStore.getState().resetNavigation();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('renders List/Cards toggle, category filter pills, Show archived, grouped sections, Library callout, quick model change, and New agent by chat -> InsideAgentEditor', async () => {
    const starterAgents = createStarterAgents();
    const archivedAgent: AgentProfile = {
      ...starterAgents[0]!,
      id: 'agt_archived_test',
      name: 'Archived Helper',
      ui_meta: {
        ...starterAgents[0]!.ui_meta!,
        archived: true,
      },
    };
    const agents: readonly AgentProfile[] = [...starterAgents, archivedAgent];
    const harnesses = makeHarnesses();

    const onUpdateAgent = vi
      .fn<
        (
          id: AgentId,
          req: UpdateAgentProfileRequest,
        ) => Promise<AgentProfile | null>
      >()
      .mockResolvedValue(starterAgents[0] ?? null);
    const onCreateAgent = vi
      .fn<(req: CreateAgentProfileRequest) => Promise<AgentProfile | null>>()
      .mockResolvedValue(starterAgents[0] ?? null);
    const onOpenLibrary = vi.fn<() => void>();
    const harnessClient: HarnessConfigApiClient = {
      listHarnesses: (): Promise<HarnessOverview[]> =>
        Promise.resolve([...harnesses]),
      refreshHarnesses: (): Promise<HarnessOverview[]> =>
        Promise.resolve([...harnesses]),
      seedDefaultAgents: (): Promise<AgentProfile[]> => Promise.resolve([]),
      getAgentConfigFile: (agentId: AgentId): Promise<AgentConfigFileDocument> =>
        Promise.resolve({
          agent_id: agentId,
          backing_kind: 'ConfigFile',
          harness_class: 'ClaudeCodeHarness',
          file_path: `agents/${agentId}.json`,
          config: null,
          raw_json: '{}',
        }),
      runHarnessCommand: (
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ): Promise<HarnessCommandReport> =>
        Promise.resolve({
          harness_id: harnessId,
          command: req.command,
          invoked: `${harnessId} ${req.command}`,
          exit_code: 0,
          timed_out: false,
          executed_at_utc_ms: 1_765_000_000_000,
          sections: [],
          raw: '',
        }),
      listFlowGraphTemplates: (): Promise<FlowGraph[]> => Promise.resolve([]),
    };

    render(
      <AgentsTab
        projectId={null}
        agents={agents}
        onRefreshHarnesses={vi.fn()}
        onCreateAgent={onCreateAgent}
        onUpdateAgent={onUpdateAgent}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        onOpenLibrary={onOpenLibrary}
        harnessClient={harnessClient}
      />,
    );

    await waitFor(() => {
      expect(
        screen.getByTestId('provider-pill-ClaudeCode').textContent,
      ).toContain('2.1.0');
    });

    // Archived agent hidden initially; visible when Show archived checked
    expect(screen.queryByTestId('agent-card-agt_archived_test')).toBeNull();
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-show-archived'));
    expect(screen.getByTestId('agent-card-agt_archived_test')).toBeTruthy();
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-show-archived'));
    expect(screen.queryByTestId('agent-card-agt_archived_test')).toBeNull();

    // View mode toggle: Cards <-> List
    const sampleCard = screen.getByTestId('agent-card-agt_starter_architect');
    expect(sampleCard.getAttribute('data-view-mode')).toBe('cards');
    fireEvent.click(screen.getByTestId('agents-view-list'));
    expect(
      screen
        .getByTestId('agent-card-agt_starter_architect')
        .getAttribute('data-view-mode'),
    ).toBe('list');
    fireEvent.click(screen.getByTestId('agents-view-cards'));

    // Category filter pills filter sections cleanly
    fireEvent.click(screen.getByTestId('agents-category-filter-Cli'));
    expect(screen.getByTestId('agents-group-Cli')).toBeTruthy();
    expect(screen.queryByTestId('agents-group-Dev')).toBeNull();

    fireEvent.click(screen.getByTestId('agents-category-filter-All'));
    expect(screen.getByTestId('agents-group-Dev')).toBeTruthy();
    expect(screen.getByTestId('agents-group-Artist')).toBeTruthy();

    // Quick model change on AgentCard immediately fires onUpdateAgent
    const modelSelect = screen.getByTestId(
      'agent-card-model-select-agt_starter_architect',
    );
    fireEvent.change(modelSelect, { target: { value: 'claude-sonnet-4-6' } });
    await waitFor(() => {
      expect(onUpdateAgent).toHaveBeenCalledWith(
        'agt_starter_architect',
        expect.objectContaining({
          runtime: expect.objectContaining({
            model: 'claude-sonnet-4-6',
          }),
        }),
      );
    });

    // Right-hand Library callout navigates to Library
    fireEvent.click(screen.getByTestId('agents-open-library-link'));
    expect(onOpenLibrary).toHaveBeenCalledTimes(1);

    // New agent by chat opens the blocking BuilderModalSheet
    fireEvent.click(screen.getByTestId('new-agent-by-chat-button'));
    const builderSheet = screen.getByTestId('builder-modal-sheet');
    expect(builderSheet.getAttribute('aria-modal')).toBe('true');
    fireEvent.click(within(builderSheet).getByRole('button', { name: 'Close dialog' }));
    expect(screen.queryByTestId('builder-modal-sheet')).toBeNull();

    // + New agent opens InsideAgentEditor and supports picking a role template + Ask Builder callback
    fireEvent.click(screen.getByTestId('new-agent-button'));
    const editor = screen.getByTestId('inside-agent-editor');
    expect(editor).toBeTruthy();
    expect(
      within(editor)
        .getByTestId('agent-category-pill-None')
        .getAttribute('aria-pressed'),
    ).toBe('true');
    expect(within(editor).getByTestId('agent-editor-ask-builder-btn')).toBeTruthy();

    fireEvent.click(within(editor).getByTestId('agent-editor-more-actions'));
    fireEvent.click(screen.getByTestId('agent-editor-builder-btn'));
    fireEvent.click(within(editor).getByTestId('agent-builder-preset-agt_starter_artist'));
    expect(
      within(editor)
        .getByTestId('agent-category-pill-Artist')
        .getAttribute('aria-pressed'),
    ).toBe('true');

    // Submit pre-populated InsideAgentEditor with a unique name -> calls onCreateAgent with ui_meta
    fireEvent.change(within(editor).getByPlaceholderText('Agent name'), {
      target: { value: '3D asset artist' },
    });
    fireEvent.click(within(editor).getByTestId('agent-form-submit'));
    await waitFor(() => {
      expect(onCreateAgent).toHaveBeenCalledWith(
        expect.objectContaining({
          ui_meta: expect.objectContaining({
            category: 'Artist',
          }),
        }),
      );
    });
  });

  it('matches whole harness id, binary_name, or display_name as whole words without model-token false positives', () => {
    const harnesses = makeHarnesses();
    const cases: ReadonlyArray<readonly [string, string]> = [
      ['a codex backend agent', 'Codex'],
      ['use opencode', 'OpenCode'],
      ['Claude Code reviewer', 'ClaudeCode'],
      ['build an agy artist', 'Antigravity'],
      ['use pi for quick edits', 'Pi'],
      ['a pro agent using default settings', 'ClaudeCode'],
      ['spin up an api helper', 'ClaudeCode'],
      ['use hermes uninstalled fallback', 'ClaudeCode'],
    ];

    for (const [description, expectedHarness] of cases) {
      expect(resolveProviderFromDescription(description, harnesses)).toBe(
        expectedHarness,
      );
    }
  });
});

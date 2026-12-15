import type { ReactElement } from 'react';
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
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  DetectedProvider,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  FlowGraph,
  HarnessClassDescriptor,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  agentConfigFileToProfile,
  defaultDefinitionRegistry,
  useAgentRosterStore,
  useNavigationStore,
} from '@prometheon/domain';
import type { HarnessConfigApiClient } from '@prometheon/domain';
import { AgentsTab } from './AgentsTab';

function makeProviders(): readonly DetectedProvider[] {
  return [
    {
      id: 'ClaudeCode',
      display_name: 'Claude Code',
      binary_name: 'claude',
      installed: true,
      version: '2.1.0',
      resolved_path: '/usr/local/bin/claude',
      catalog_models: [
        {
          id: 'claude-sonnet-4-6',
          label: 'Claude Sonnet 4.6',
          supported_efforts: ['Low', 'Medium', 'High'],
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
      catalog_models: [
        {
          id: 'gpt-5.4',
          label: 'GPT-5.4',
          supported_efforts: ['Low', 'Medium', 'High', 'Max'],
        },
      ],
    },
  ];
}

function makeSprintPlannerConfig(
  overrides: Partial<AgentConfigFile> = {},
): AgentConfigFile {
  return {
    schema_version: 1,
    agent_id: 'agt_custom_sprint_planner',
    name: 'Custom Sprint Planner',
    role: 'Decomposes specs into dependency-ordered Kanban cards',
    category: 'Product',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'High',
    system_prompt:
      'You are an Agile sprint planner emitting typed structured Kanban cards JSON.',
    main_prompt: 'Plan deliverables for {{brief}} in {{project.name}}.',
    output_contract: { kind: 'cards' },
    tools: {
      read: true,
      edit: false,
      shell: false,
      web: true,
      library_item_ids: [],
    },
    fallback_models: [],
    fallback_when_judging: false,
    capabilities: ['structured-cards', 'kanban-planning'],
    budgets: {
      timeout_secs: 300,
      max_turns: 12,
      max_consults: 3,
    },
    icon_glyph: 'SP',
    icon_color: 'violet',
    ...overrides,
  };
}

function makeMockHarnessClient(
  importImpl: (config: AgentConfigFile) => Promise<AgentProfile>,
): HarnessConfigApiClient {
  return {
    listHarnesses: (): Promise<HarnessClassDescriptor[]> => Promise.resolve([]),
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
    executeAgentCommand: (
      agentId: AgentId,
      req: ExecuteHarnessCommandRequest,
    ): Promise<ExecuteHarnessCommandResponse> =>
      Promise.resolve({
        agent_id: agentId,
        provider: 'ClaudeCode',
        harness_class: 'ClaudeCodeHarness',
        command: req.command,
        invoked_cli: `claude ${req.command}`,
        live_host_output: false,
        exit_code: 0,
        stdout: 'ok',
        executed_at_utc_ms: 1_765_000_000_000,
      }),
    listFlowGraphTemplates: (): Promise<FlowGraph[]> => Promise.resolve([]),
    importAgentConfig: importImpl,
  };
}

describe('AgentsTab Declarative Agent JSON Import & Export', () => {
  beforeEach(() => {
    useAgentRosterStore.getState().reset();
    useNavigationStore.getState().resetNavigation();
    defaultDefinitionRegistry.reset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('imports a valid AgentConfigFile JSON via harnessClient.importAgentConfig, shows Cards badge without Placeholder text, and exports .json', async () => {
    const plannerConfig = makeSprintPlannerConfig();
    const importAgentConfigMock = vi
      .fn<(config: AgentConfigFile) => Promise<AgentProfile>>()
      .mockImplementation((config) =>
        Promise.resolve(agentConfigFileToProfile(config, 1_765_000_000_000)),
      );
    const harnessClient = makeMockHarnessClient(importAgentConfigMock);
    const onCreateAgent = vi
      .fn<(req: CreateAgentProfileRequest) => Promise<AgentProfile | null>>()
      .mockResolvedValue(null);

    const { container } = render(
      <AgentsTab
        projectId={null}
        agents={[]}
        providers={makeProviders()}
        onRefreshProviders={vi.fn()}
        onCreateAgent={onCreateAgent}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        harnessClient={harnessClient}
      />,
    );

    // Zero credential inputs anywhere on screen
    expect(container.querySelector('input[type="password"]')).toBeNull();

    // Open Import Agent JSON modal
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-import-json-button'));
    const modal = screen.getByTestId('agent-import-json-modal');
    expect(modal.textContent).toContain('Import Declarative Agent JSON');

    // Paste valid AgentConfigFile JSON and submit
    fireEvent.change(
      within(modal).getByTestId('agent-import-json-textarea'),
      {
        target: { value: JSON.stringify(plannerConfig, null, 2) },
      },
    );
    fireEvent.click(within(modal).getByTestId('agent-import-submit'));

    await waitFor(() => {
      expect(importAgentConfigMock).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId('agent-import-json-modal')).toBeNull();
    });

    expect(importAgentConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({
        agent_id: 'agt_custom_sprint_planner',
        harness_class: 'ClaudeCodeHarness',
        provider: 'ClaudeCode',
      }),
    );
    expect(onCreateAgent).not.toHaveBeenCalled();

    // Roster store and visible card list both contain the imported agent with Cards badge
    expect(
      useAgentRosterStore
        .getState()
        .agents.some((agent) => agent.id === 'agt_custom_sprint_planner'),
    ).toBe(true);

    const importedCard = screen.getByTestId(
      'agent-card-agt_custom_sprint_planner',
    );
    expect(importedCard.textContent).toContain('Custom Sprint Planner');
    const outputBadge = within(importedCard).getByTestId(
      'agent-output-badge-agt_custom_sprint_planner',
    );
    expect(outputBadge.textContent).toBe('Cards');
    expect(importedCard.textContent ?? '').not.toMatch(/placeholder/i);
    expect(container.textContent ?? '').not.toMatch(/placeholder/i);

    // Open the imported CliHarness agent for editing and test Export .json
    const getAgentConfigSpy = vi.spyOn(harnessClient, 'getAgentConfigFile');
    fireEvent.click(
      within(importedCard).getByTestId('agent-edit-agt_custom_sprint_planner'),
    );
    await waitFor(() => {
      expect(getAgentConfigSpy).toHaveBeenCalledWith(
        'agt_custom_sprint_planner',
      );
    });
    const exportButton = screen.getByTestId('agent-export-json-button');
    expect(exportButton.textContent).toContain('Export .json');

    const capturedBlobs: Blob[] = [];
    const createObjectUrlSpy = vi
      .spyOn(URL, 'createObjectURL')
      .mockImplementation((obj: Blob | MediaSource): string => {
        if (obj instanceof Blob) {
          capturedBlobs.push(obj);
        }
        return 'blob:prometheon-test-export';
      });
    const revokeObjectUrlSpy = vi
      .spyOn(URL, 'revokeObjectURL')
      .mockImplementation((): void => undefined);
    const anchorClickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, 'click')
      .mockImplementation((): void => undefined);

    fireEvent.click(exportButton);

    expect(exportButton.textContent).toContain('Exported');
    expect(createObjectUrlSpy).toHaveBeenCalledTimes(1);
    expect(anchorClickSpy).toHaveBeenCalledTimes(1);
    expect(revokeObjectUrlSpy).toHaveBeenCalledWith(
      'blob:prometheon-test-export',
    );
    const exportedBlob = capturedBlobs[0];
    expect(exportedBlob).toBeDefined();
    if (exportedBlob !== undefined) {
      const exportedText = await exportedBlob.text();
      const exportedObj: unknown = JSON.parse(exportedText);
      expect(exportedObj).toEqual(
        expect.objectContaining({
          schema_version: 1,
          agent_id: 'agt_custom_sprint_planner',
          harness_class: 'ClaudeCodeHarness',
          output_contract: { kind: 'cards', placeholder_note: null },
        }),
      );
    }
  });

  it('imports a .json file via file picker and falls back cleanly to onCreateAgent when harnessClient is omitted', async () => {
    const plannerConfig = makeSprintPlannerConfig();
    const rawJson = JSON.stringify(plannerConfig, null, 2);

    const onCreateAgent = vi
      .fn<(req: CreateAgentProfileRequest) => Promise<AgentProfile | null>>()
      .mockImplementation((req) =>
        Promise.resolve({
          id: 'agt_custom_sprint_planner',
          project_id: req.project_id ?? null,
          name: req.name,
          role: req.role,
          avatar_cas_hash: req.avatar_cas_hash ?? null,
          runtime: req.runtime,
          output_contract: req.output_contract,
          budgets: req.budgets,
          ...(req.ui_meta !== undefined && req.ui_meta !== null
            ? { ui_meta: req.ui_meta }
            : {}),
          created_at_utc_ms: 1_765_000_000_000,
          updated_at_utc_ms: 1_765_000_000_000,
        }),
      );

    render(
      <AgentsTab
        projectId={null}
        agents={[]}
        providers={makeProviders()}
        onRefreshProviders={vi.fn()}
        onCreateAgent={onCreateAgent}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-import-json-button'));
    const modal = screen.getByTestId('agent-import-json-modal');

    const fileInput = within(modal).getByTestId('agent-import-file-input');
    const jsonFile = new File([rawJson], 'agt_custom_sprint_planner.json', {
      type: 'application/json',
    });
    fireEvent.change(fileInput, { target: { files: [jsonFile] } });

    const textarea = within(modal).getByTestId('agent-import-json-textarea');
    await waitFor(() => {
      expect(
        textarea instanceof HTMLTextAreaElement ? textarea.value : '',
      ).toContain('agt_custom_sprint_planner');
    });

    fireEvent.click(within(modal).getByTestId('agent-import-submit'));

    await waitFor(() => {
      expect(onCreateAgent).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId('agent-import-json-modal')).toBeNull();
    });

    expect(onCreateAgent).toHaveBeenCalledWith(
      expect.objectContaining({
        name: 'Custom Sprint Planner',
        output_contract: { kind: 'cards', placeholder_note: null },
      }),
    );

    const badge = screen.getByTestId(
      'agent-output-badge-agt_custom_sprint_planner',
    );
    expect(badge.textContent).toBe('Cards');
  });

  it('rejects malformed JSON, mismatched harness_class, invalid agent_id, and embedded sk-ant- credentials in agent-import-error-banner', () => {
    const importAgentConfigMock =
      vi.fn<(config: AgentConfigFile) => Promise<AgentProfile>>();
    const harnessClient = makeMockHarnessClient(importAgentConfigMock);
    const onCreateAgent =
      vi.fn<(req: CreateAgentProfileRequest) => Promise<AgentProfile | null>>();

    render(
      <AgentsTab
        projectId={null}
        agents={[]}
        providers={makeProviders()}
        onRefreshProviders={vi.fn()}
        onCreateAgent={onCreateAgent}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        harnessClient={harnessClient}
      />,
    );

    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-import-json-button'));
    const modal = screen.getByTestId('agent-import-json-modal');
    const textarea = within(modal).getByTestId('agent-import-json-textarea');
    const submitBtn = within(modal).getByTestId('agent-import-submit');

    // 1. Malformed JSON
    fireEvent.change(textarea, { target: { value: '{not valid json' } });
    fireEvent.click(submitBtn);
    expect(screen.getByTestId('agent-import-json-modal')).toBeTruthy();
    expect(
      within(modal).getByTestId('agent-import-error-banner').textContent,
    ).toContain('Invalid JSON in agent definition');

    // 2. Mismatched harness_class for provider
    const mismatched = makeSprintPlannerConfig({
      provider: 'ClaudeCode',
      harness_class: 'CodexHarness',
    });
    fireEvent.change(textarea, {
      target: { value: JSON.stringify(mismatched, null, 2) },
    });
    fireEvent.click(submitBtn);
    expect(screen.getByTestId('agent-import-json-modal')).toBeTruthy();
    const mismatchBanner = within(modal).getByTestId(
      'agent-import-error-banner',
    );
    expect(mismatchBanner.textContent).toContain(
      'harness_class "CodexHarness" does not match provider "ClaudeCode"',
    );
    expect(mismatchBanner.textContent).toContain('ClaudeCodeHarness');

    // 3. Embedded sk-ant-* credential (Zero-Credential Policy)
    const withSecret = makeSprintPlannerConfig({
      system_prompt: 'Use sk-ant-api03-secret-token-value-123456',
    });
    fireEvent.change(textarea, {
      target: { value: JSON.stringify(withSecret, null, 2) },
    });
    fireEvent.click(submitBtn);
    expect(screen.getByTestId('agent-import-json-modal')).toBeTruthy();
    const secretBanner = within(modal).getByTestId(
      'agent-import-error-banner',
    );
    expect(secretBanner.textContent).toContain(
      'must not contain credentials or API key patterns',
    );
    expect(secretBanner.textContent).toContain('sk-ant-');

    // 4. Unsafe agent_id
    const badId = makeSprintPlannerConfig({
      agent_id: '../outside-dir',
    });
    fireEvent.change(textarea, {
      target: { value: JSON.stringify(badId, null, 2) },
    });
    fireEvent.click(submitBtn);
    expect(screen.getByTestId('agent-import-json-modal')).toBeTruthy();
    expect(
      within(modal).getByTestId('agent-import-error-banner').textContent,
    ).toContain('Invalid agent_id');

    expect(importAgentConfigMock).not.toHaveBeenCalled();
    expect(onCreateAgent).not.toHaveBeenCalled();
  });

  it('surfaces daemon 422 import errors inside agent-import-error-banner and syncs store-backed roster without duplicates', async () => {
    const plannerConfig = makeSprintPlannerConfig();
    const importAgentConfigMock = vi
      .fn<(config: AgentConfigFile) => Promise<AgentProfile>>()
      .mockRejectedValueOnce(
        new Spec002ApiError(422, 'Agent import rejected by daemon', [
          {
            field: 'config',
            code: 'invalid_agent_config',
            message: 'Backend policy rejected agent_id agt_custom_sprint_planner.',
          },
        ]),
      )
      .mockImplementationOnce((config) =>
        Promise.resolve(agentConfigFileToProfile(config, 1_765_000_000_000)),
      );
    const harnessClient = makeMockHarnessClient(importAgentConfigMock);

    function StoreBoundAgentsHarness(): ReactElement {
      const agents = useAgentRosterStore((state) => state.agents);
      return (
        <AgentsTab
          projectId={null}
          agents={agents}
          providers={makeProviders()}
          onRefreshProviders={vi.fn()}
          onCreateAgent={vi.fn()}
          onUpdateAgent={vi.fn()}
          onDuplicateAgent={vi.fn()}
          onDeleteAgent={vi.fn()}
          harnessClient={harnessClient}
        />
      );
    }

    render(<StoreBoundAgentsHarness />);

    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-import-json-button'));
    const modal = screen.getByTestId('agent-import-json-modal');
    fireEvent.change(
      within(modal).getByTestId('agent-import-json-textarea'),
      {
        target: { value: JSON.stringify(plannerConfig, null, 2) },
      },
    );

    // First attempt -> daemon 422 keeps modal open and shows error banner
    fireEvent.click(within(modal).getByTestId('agent-import-submit'));
    await waitFor(() => {
      const banner = within(modal).getByTestId('agent-import-error-banner');
      expect(banner.textContent).toContain(
        'Backend policy rejected agent_id agt_custom_sprint_planner.',
      );
    });
    expect(screen.getByTestId('agent-import-json-modal')).toBeTruthy();

    // Second attempt -> succeeds, closes modal, updates store once without duplicates
    fireEvent.click(within(modal).getByTestId('agent-import-submit'));
    await waitFor(() => {
      expect(screen.queryByTestId('agent-import-json-modal')).toBeNull();
    });

    expect(screen.getAllByTestId('agent-card-agt_custom_sprint_planner')).toHaveLength(1);
    expect(screen.getByTestId('agents-count-badge').textContent).toBe('1 agent');
  });

  it('loads personalized commands from harnessClient.listHarnesses() so user harness overrides appear in the agent editor', async () => {
    const planner = agentConfigFileToProfile(
      makeSprintPlannerConfig(),
      1_765_000_000_000,
    );
    const harnessClient: HarnessConfigApiClient = {
      ...makeMockHarnessClient(() => Promise.resolve(planner)),
      listHarnesses: (): Promise<HarnessClassDescriptor[]> =>
        Promise.resolve([
          {
            provider: 'ClaudeCode',
            class_name: 'ClaudeCodeHarness',
            display_name: 'Claude Code',
            binary_name: 'claude',
            capabilities: ['raw-cli', 'slash-commands'],
            commands: [
              {
                command: '/usage',
                label: 'Team Quota Override',
                description: 'Relabeled by user harness file',
                cli_args_preview: '/usage',
                supports_inline_run: false,
              },
              {
                command: '/team-check',
                label: 'Team Check',
                description: 'Added in user harness file',
                cli_args_preview: '/team-check',
                supports_inline_run: false,
              },
            ],
          },
        ]),
    };

    render(
      <AgentsTab
        projectId={null}
        agents={[planner]}
        providers={makeProviders()}
        onRefreshProviders={vi.fn()}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        harnessClient={harnessClient}
      />,
    );

    fireEvent.click(screen.getByTestId('agent-edit-agt_custom_sprint_planner'));
    await waitFor(() => {
      expect(screen.getByTestId('harness-cmd-/team-check')).toBeTruthy();
      expect(screen.getByTestId('harness-cmd-/usage').textContent).toContain(
        'Team Quota Override',
      );
    });
  });
});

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
  FlowGraph,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  RunHarnessCommandRequest,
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
  return [
    {
      descriptor: {
        harness_id: 'ClaudeCode',
        harness_class: 'ClaudeCodeHarness',
        display_name: 'Claude Code',
        binary_name: 'claude',
        capabilities: EMPTY_CAPABILITIES,
        commands: [],
        models: [
          {
            id: 'claude-sonnet-4-6',
            label: 'Claude Sonnet 4.6',
            efforts: ['low', 'medium', 'high'],
          },
        ],
      },
      detection: {
        harness_id: 'ClaudeCode',
        installed: true,
        version: '2.1.0',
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
        capabilities: EMPTY_CAPABILITIES,
        commands: [],
        models: [
          {
            id: 'gpt-5.4',
            label: 'GPT-5.4',
            efforts: ['low', 'medium', 'high', 'max'],
          },
        ],
      },
      detection: {
        harness_id: 'Codex',
        installed: true,
        version: '0.9.1',
        resolved_path: '/usr/local/bin/codex',
        login: 'unknown',
      },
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
    effort: 'high',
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
    listHarnesses: (): Promise<HarnessOverview[]> =>
      Promise.resolve([...makeHarnesses()]),
    refreshHarnesses: (): Promise<HarnessOverview[]> =>
      Promise.resolve([...makeHarnesses()]),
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
        invoked: `claude ${req.command}`,
        exit_code: 0,
        timed_out: false,
        executed_at_utc_ms: 1_765_000_000_000,
        sections: [],
        raw: 'ok',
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
        onRefreshHarnesses={vi.fn()}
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
        onRefreshHarnesses={vi.fn()}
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
        onRefreshHarnesses={vi.fn()}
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
    expect(secretBanner.textContent).toContain('sk-*');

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
          onRefreshHarnesses={vi.fn()}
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

  it('loads provider strip, models, efforts, and commands from one harnessClient.listHarnesses() call', async () => {
    const planner = agentConfigFileToProfile(
      makeSprintPlannerConfig(),
      1_765_000_000_000,
    );
    const listHarnessesSpy = vi
      .fn<() => Promise<HarnessOverview[]>>()
      .mockResolvedValue([
        {
          descriptor: {
            harness_id: 'ClaudeCode',
            harness_class: 'ClaudeCodeHarness',
            display_name: 'Claude Code',
            binary_name: 'claude',
            capabilities: EMPTY_CAPABILITIES,
            models: [
              {
                id: 'claude-sonnet-4-6',
                label: 'Claude Sonnet 4.6',
                efforts: ['low', 'medium', 'high'],
              },
              {
                id: 'claude-custom-override',
                label: 'Claude Override Model',
                efforts: ['low', 'xhigh'],
              },
            ],
            commands: [
              {
                command: '/usage',
                label: 'Team Quota Override',
                description: 'Relabeled by user harness file',
                cli_args_preview: '/usage',
              },
              {
                command: '/team-check',
                label: 'Team Check',
                description: 'Added in user harness file',
                cli_args_preview: '/team-check',
              },
            ],
          },
          detection: {
            harness_id: 'ClaudeCode',
            installed: true,
            version: '2.1.332',
            resolved_path: '/usr/local/bin/claude',
            login: 'unknown',
          },
        },
        {
          descriptor: {
            harness_id: 'Hermes',
            harness_class: 'HermesHarness',
            display_name: 'Hermes',
            binary_name: 'hermes',
            capabilities: EMPTY_CAPABILITIES,
            models: [],
            commands: [],
            install_hint: 'brew install hermes',
          },
          detection: {
            harness_id: 'Hermes',
            installed: false,
            version: null,
            resolved_path: null,
            login: 'unknown',
          },
        },
      ]);
    const previewInvocationSpy = vi
      .fn<
        (
          harnessId: HarnessId,
          req: InvocationPreviewRequest,
        ) => Promise<InvocationPreview>
      >()
      .mockImplementation(async (_harnessId, req) => ({
        program: 'claude',
        args: ['--print', '--model', req.model ?? 'default', req.prompt],
      }));
    const harnessClient: HarnessConfigApiClient = {
      ...makeMockHarnessClient(() => Promise.resolve(planner)),
      listHarnesses: listHarnessesSpy,
      previewHarnessInvocation: previewInvocationSpy,
    };

    render(
      <AgentsTab
        projectId={null}
        agents={[planner]}
        onRefreshHarnesses={vi.fn()}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        harnessClient={harnessClient}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('provider-pill-ClaudeCode').textContent).toContain(
        '2.1.332',
      );
      const hermesPill = screen.getByTestId('provider-pill-Hermes');
      expect(hermesPill.textContent).toContain('Not installed');
    });
    expect(listHarnessesSpy).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId('agent-edit-agt_custom_sprint_planner'));
    await waitFor(() => {
      expect(screen.getByTestId('harness-cmd-info-/team-check')).toBeTruthy();
      expect(screen.queryByTestId('harness-cmd-/usage')).toBeNull();
      expect(
        screen.getByTestId('harness-cmd-info-/usage').textContent,
      ).toContain('Team Quota Override');
    });

    // Editor reuses the same listHarnesses() response: no second request, models & efforts match.
    expect(listHarnessesSpy).toHaveBeenCalledTimes(1);
    const modelSelect = screen.getByLabelText(/^Model/i);
    expect(
      modelSelect.querySelector('option[value="claude-custom-override"]'),
    ).not.toBeNull();
    fireEvent.change(modelSelect, { target: { value: 'claude-custom-override' } });
    const effortSelect = screen.getByLabelText(/Effort/i);
    expect(
      Array.from(effortSelect.querySelectorAll('option')).map((opt) => opt.value),
    ).toEqual(['', 'low', 'xhigh']);
    const providerSelect = screen.getByLabelText(/^Provider/i);
    const hermesOpt = providerSelect.querySelector('option[value="Hermes"]');
    expect(hermesOpt instanceof HTMLOptionElement && hermesOpt.disabled).toBe(
      true,
    );

    expect(screen.queryByTestId('agent-invocation-preview')).toBeNull();
    expect(previewInvocationSpy).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('agent-toggle-command-preview'));
    await waitFor(() => {
      expect(
        screen.getByTestId('agent-invocation-preview-command').textContent,
      ).toContain('claude --print --model claude-custom-override');
    });
    expect(previewInvocationSpy).toHaveBeenCalledWith(
      'ClaudeCode',
      expect.objectContaining({ model: 'claude-custom-override' }),
    );
  });

  it('shows no CLI Missing badge while harnessClient.listHarnesses() is pending and surfaces errors if it fails', async () => {
    const planner = agentConfigFileToProfile(
      makeSprintPlannerConfig(),
      1_765_000_000_000,
    );
    let rejectListHarnesses: ((reason: Error) => void) | undefined;
    const pendingHarnesses = new Promise<HarnessOverview[]>((_resolve, reject) => {
      rejectListHarnesses = reject;
    });
    const harnessClient: HarnessConfigApiClient = {
      ...makeMockHarnessClient(() => Promise.resolve(planner)),
      listHarnesses: (): Promise<HarnessOverview[]> => pendingHarnesses,
    };

    render(
      <AgentsTab
        projectId={null}
        agents={[planner]}
        onRefreshHarnesses={vi.fn()}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        harnessClient={harnessClient}
      />,
    );

    expect(
      screen.getByTestId('agent-card-agt_custom_sprint_planner'),
    ).toBeTruthy();
    expect(screen.queryByTestId('cli-missing-badge')).toBeNull();
    expect(
      screen.getByTestId('refresh-clis-button').getAttribute('aria-label'),
    ).toBe('Refreshing CLIs');

    rejectListHarnesses?.(new Error('Daemon offline'));
    await waitFor(() => {
      expect(screen.getByTestId('agents-error-banner').textContent).toContain(
        'Daemon offline',
      );
    });
    expect(screen.queryByTestId('cli-missing-badge')).toBeNull();
  });

  it('keeps fallbacks, plugins (with switches), loop_guard, context_mode, env_names and sort_index through AgentsTab import and Export .json', async () => {
    const richFields = {
      fallbacks: [{ harness_id: 'Codex', model: 'gpt-5.4', effort: 'low' }],
      plugins: { plg_notes: { enabled: false, settings: { depth: 2 }, context_providers: ['recent'], switches: { save_notes: true } } },
      loop_guard: { enabled: false, repeat_threshold: 4 },
      context_mode: 'resume' as const,
      env_names: ['HOME'],
      sort_index: 5,
    };
    const richConfig = makeSprintPlannerConfig(richFields);
    const importAgentConfigMock = vi
      .fn<(config: AgentConfigFile) => Promise<AgentProfile>>()
      .mockImplementation((config) => Promise.resolve(agentConfigFileToProfile(config, 1_765_000_000_000)));
    const harnessClient = makeMockHarnessClient(importAgentConfigMock);

    render(
      <AgentsTab
        projectId={null}
        agents={[]}
        onRefreshHarnesses={vi.fn()}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        harnessClient={harnessClient}
      />,
    );

    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-import-json-button'));
    const modal = screen.getByTestId('agent-import-json-modal');
    fireEvent.change(within(modal).getByTestId('agent-import-json-textarea'), {
      target: { value: JSON.stringify(richConfig, null, 2) },
    });
    fireEvent.click(within(modal).getByTestId('agent-import-submit'));

    await waitFor(() => {
      expect(screen.queryByTestId('agent-import-json-modal')).toBeNull();
    });

    const card = screen.getByTestId('agent-card-agt_custom_sprint_planner');
    fireEvent.click(within(card).getByTestId('agent-edit-agt_custom_sprint_planner'));
    const exportButton = await screen.findByTestId('agent-export-json-button');

    const capturedBlobs: Blob[] = [];
    vi.spyOn(URL, 'createObjectURL').mockImplementation((obj: Blob | MediaSource): string => {
      if (obj instanceof Blob) capturedBlobs.push(obj);
      return 'blob:prometheon-rich-export';
    });
    vi.spyOn(URL, 'revokeObjectURL').mockImplementation((): void => undefined);
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation((): void => undefined);

    fireEvent.click(exportButton);

    const exportedBlob = capturedBlobs[0];
    expect(exportedBlob).toBeDefined();
    if (exportedBlob !== undefined) {
      const exportedObj: unknown = JSON.parse(await exportedBlob.text());
      expect(exportedObj).toMatchObject(richFields);
    }
  });
});

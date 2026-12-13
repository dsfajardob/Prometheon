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
  CancelRunResponse,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  FlowGraph,
  FlowSummary,
  HarnessClassDescriptor,
  RunDetailsResponse,
  StartRunResponse,
} from '@prometheon/contracts';
import {
  buildAgentConfigFileDocument,
  createParallelFanOutFlow,
  createStarterAgents,
  getHarnessClass,
  listBuiltInFlowGraphTemplates,
  listCliHarnessClasses,
  useAgentRosterStore,
  useFlowGraphStore,
  useNavigationStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  FlowApiClient,
  HarnessConfigApiClient,
  RunEventHandlers,
} from '@prometheon/domain';
import { FlowWorkbench } from '../FlowWorkbench';
import { toReactFlowEdge } from '../FlowCanvas';

function createMockFlowClient(
  initialFlows: readonly FlowSummary[] = [],
): FlowApiClient {
  return {
    listFlows: vi
      .fn<() => Promise<FlowSummary[]>>()
      .mockResolvedValue([...initialFlows]),
    getFlow: vi
      .fn<(id: string) => Promise<FlowGraph>>()
      .mockImplementation(() => Promise.resolve(createParallelFanOutFlow())),
    saveFlow: vi
      .fn<(graph: FlowGraph) => Promise<FlowGraph>>()
      .mockImplementation((graph) => Promise.resolve(graph)),
    startRun: vi
      .fn<(flowId: string) => Promise<StartRunResponse>>()
      .mockImplementation((flowId) =>
        Promise.resolve({
          run_id: 'run-flows-test',
          flow_id: flowId,
          status: 'Queued',
        }),
      ),
    getRun: vi
      .fn<(runId: string) => Promise<RunDetailsResponse>>()
      .mockImplementation((runId) =>
        Promise.resolve({
          summary: {
            run_id: runId,
            flow_id: useFlowGraphStore.getState().flowId,
            status: 'Running',
            started_at_ms: 1_700_000_000_000,
            finished_at_ms: null,
            total_tokens: { input_tokens: 0, output_tokens: 0 },
          },
          nodes: [],
        }),
      ),
    cancelRun: vi
      .fn<(runId: string) => Promise<CancelRunResponse>>()
      .mockImplementation((runId) =>
        Promise.resolve({
          run_id: runId,
          cancelled: true,
        }),
      ),
    assetUrl: (hash: string): string =>
      `http://127.0.0.1:4310/api/assets/${encodeURIComponent(hash)}`,
    fetchAssetText: (): Promise<string> => Promise.resolve(''),
    connectRunEvents: (
      _runId: string,
      handlers: RunEventHandlers,
    ): (() => void) => {
      handlers.onStateChange?.('connected');
      return (): void => undefined;
    },
  };
}

interface MockHarnessClientResult {
  readonly client: HarnessConfigApiClient;
  readonly seedDefaultAgentsMock: ReturnType<
    typeof vi.fn<() => Promise<AgentProfile[]>>
  >;
  readonly executeAgentCommandMock: ReturnType<
    typeof vi.fn<
      (
        agentId: AgentId,
        req: ExecuteHarnessCommandRequest,
      ) => Promise<ExecuteHarnessCommandResponse>
    >
  >;
}

function createMockHarnessClient(
  starterAgents: readonly AgentProfile[],
): MockHarnessClientResult {
  const seedDefaultAgentsMock = vi
    .fn<() => Promise<AgentProfile[]>>()
    .mockResolvedValue([...starterAgents]);

  const executeAgentCommandMock = vi
    .fn<
      (
        agentId: AgentId,
        req: ExecuteHarnessCommandRequest,
      ) => Promise<ExecuteHarnessCommandResponse>
    >()
    .mockImplementation(async (agentId, req) => {
      const target = starterAgents.find((agent) => agent.id === agentId);
      const provider =
        target !== undefined && target.runtime.runtime_kind === 'cli_harness'
          ? target.runtime.provider
          : 'ClaudeCode';
      return getHarnessClass(provider).executeOfflineCommand(agentId, req);
    });

  const client: HarnessConfigApiClient = {
    listHarnesses: vi
      .fn<() => Promise<HarnessClassDescriptor[]>>()
      .mockResolvedValue(
        listCliHarnessClasses().map((harness) => harness.toDescriptor()),
      ),
    seedDefaultAgents: seedDefaultAgentsMock,
    getAgentConfigFile: vi
      .fn<(agentId: AgentId) => Promise<AgentConfigFileDocument>>()
      .mockImplementation(async (agentId) => {
        const target = starterAgents.find((agent) => agent.id === agentId);
        if (target === undefined) {
          throw new Error(`Unknown agent ${agentId}`);
        }
        return buildAgentConfigFileDocument(target);
      }),
    executeAgentCommand: executeAgentCommandMock,
    listFlowGraphTemplates: vi
      .fn<() => Promise<FlowGraph[]>>()
      .mockResolvedValue([...listBuiltInFlowGraphTemplates()]),
  };

  return {
    client,
    seedDefaultAgentsMock,
    executeAgentCommandMock,
  };
}

beforeEach(() => {
  useNavigationStore.getState().resetNavigation();
  useFlowGraphStore.getState().loadFlow(createParallelFanOutFlow());
  useRunTelemetryStore.getState().reset();
  useSessionStore.getState().reset();
  useAgentRosterStore.getState().reset();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('Flows Page Directory, Turn-Aware Graph, and 14 Out-of-the-Box Agents (1440x900)', () => {
  it('1) renders Created Flows at the beginning, + New Flow, and Templates at the end including Software Factory and Nano Banana Asset Studio', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockFlow = createMockFlowClient();
    const mockHarness = createMockHarnessClient(starterAgents);

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockFlow}
        harnessClient={mockHarness.client}
      />,
    );

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents).toHaveLength(14);
    });

    const shelf = screen.getByTestId('flows-directory-shelf');
    const createdSection = within(shelf).getByTestId('flows-created-section');
    const templatesSection = within(shelf).getByTestId(
      'flows-templates-section',
    );
    expect(within(createdSection).getByTestId('flows-create-new')).toBeTruthy();

    // Created Flows precedes Templates in DOM order
    const positionBitmask = createdSection.compareDocumentPosition(
      templatesSection,
    );
    expect(
      (positionBitmask & Node.DOCUMENT_POSITION_FOLLOWING) !== 0,
    ).toBe(true);

    // Built-in templates render cleanly
    expect(
      within(templatesSection).getByTestId(
        'flow-template-card-tpl-software-factory',
      ).textContent,
    ).toContain('Software Factory');
    expect(
      within(templatesSection).getByTestId(
        'flow-template-card-tpl-nano-banana-studio',
      ).textContent,
    ).toContain('Nano Banana Asset Studio');
    expect(
      within(templatesSection).getByTestId(
        'flow-template-card-tpl-code-verification-loop',
      ).textContent,
    ).toContain('Code Verification Loop');
    expect(
      within(templatesSection).getByTestId(
        'flow-template-card-tpl-direct-cli-harness',
      ).textContent,
    ).toContain('Direct CLI Harness');

    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('2) instantiates Software Factory into Created Flows, renders 5 turns, [Input, Agent, Loop] nodes with Output Kind badges, and OutputHandoff/Conversation/LoopBack edges with Valid status', async () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockFlow = createMockFlowClient();
    const mockHarness = createMockHarnessClient(starterAgents);

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockFlow}
        harnessClient={mockHarness.client}
      />,
    );

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents).toHaveLength(14);
    });

    // Click Use Template on Software Factory
    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl-software-factory'),
    );

    const activeState = useFlowGraphStore.getState();
    expect(activeState.name).toBe('Software Factory');
    expect(activeState.validationErrors).toHaveLength(0);
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );

    // Instantiated flow appears inside Created Flows section as Active
    const createdSection = screen.getByTestId('flows-created-section');
    expect(
      within(createdSection).getByTestId(`created-flow-card-${activeState.flowId}`),
    ).toBeTruthy();
    expect(
      within(createdSection).getByTestId(
        `created-flow-active-${activeState.flowId}`,
      ).textContent,
    ).toBe('Active');

    // 5 personalized turns render in FlowTurnsStrip
    const turnsStrip = screen.getByTestId('flow-turns-strip');
    expect(within(turnsStrip).getByTestId('flow-turn-filter-all')).toBeTruthy();
    expect(within(turnsStrip).getByTestId('flow-turn-pill-turn_1_spec').textContent).toContain('1 Spec');
    expect(within(turnsStrip).getByTestId('flow-turn-pill-turn_2_plan').textContent).toContain('2 Planning');
    expect(within(turnsStrip).getByTestId('flow-turn-pill-turn_3_impl').textContent).toContain('3 Implementation');
    expect(within(turnsStrip).getByTestId('flow-turn-pill-turn_4_assets').textContent).toContain('4 Visual Assets');
    expect(within(turnsStrip).getByTestId('flow-turn-pill-turn_5_ship').textContent).toContain('5 Integration');

    // [Input, Agent, Loop] nodes and Output Kind badges render on canvas
    const canvas = screen.getByTestId('flow-canvas');
    expect(within(canvas).getByTestId('node-card-input-workspace')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-pm')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-backend-dev')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-qa')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-artist')).toBeTruthy();
    expect(within(canvas).getByTestId('loop-package-grid-dev-loop')).toBeTruthy();

    const outputKindText = within(canvas)
      .getAllByTestId('agent-node-output-kind')
      .map((el) => el.textContent ?? '')
      .join(' | ');
    expect(outputKindText).toContain('Cards');
    expect(outputKindText).toContain('Code');
    expect(outputKindText).toContain('Asset');
    expect(outputKindText).toContain('Verdict');
    expect(outputKindText).toContain('Text');

    // OutputHandoff (#38bdf8), Conversation (#a78bfa dotted), and LoopBack (#f59e0b dashed)
    const handoffEdge = activeState.edges.find(
      (edge) =>
        edge.kind === 'Forward' && edge.interaction !== 'Conversation',
    );
    const conversationEdge = activeState.edges.find(
      (edge) =>
        edge.kind === 'Forward' && edge.interaction === 'Conversation',
    );
    const loopBackEdge = activeState.edges.find(
      (edge) => edge.kind === 'LoopBack',
    );

    expect(handoffEdge).toBeDefined();
    expect(conversationEdge).toBeDefined();
    expect(loopBackEdge).toBeDefined();

    if (
      handoffEdge !== undefined &&
      conversationEdge !== undefined &&
      loopBackEdge !== undefined
    ) {
      const rfHandoff = toReactFlowEdge(handoffEdge);
      expect(rfHandoff.style?.stroke).toBe('#38bdf8');

      const rfTalk = toReactFlowEdge(conversationEdge);
      expect(rfTalk.label).toBe('Talk');
      expect(rfTalk.style?.stroke).toBe('#a78bfa');
      expect(rfTalk.style?.strokeDasharray).toBe('3 3');

      const rfLoopBack = toReactFlowEdge(loopBackEdge);
      expect(rfLoopBack.animated).toBe(true);
      expect(rfLoopBack.style?.stroke).toBe('#f59e0b');
      expect(rfLoopBack.style?.strokeDasharray).toBe('6 4');
    }

    // Selecting a node reveals Turn assignment selector and updates node's turn_id
    fireEvent.click(within(canvas).getByTestId('node-card-agent-pm'));
    const assignSelect = within(turnsStrip).getByTestId(
      'flow-assign-node-turn-select',
    );
    fireEvent.change(assignSelect, { target: { value: 'turn_1_spec' } });
    const updatedPm = useFlowGraphStore
      .getState()
      .nodes.find((node) => node.id === 'agent-pm');
    expect(updatedPm?.ui_meta?.turn_id).toBe('turn_1_spec');
  });

  it('3) creates a blank turn-aware flow via + New Flow, adds a personalized turn, adds [Input, Agent, Loop] nodes, and toggles Conversation edge mode with zero password fields', async () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockFlow = createMockFlowClient();
    const mockHarness = createMockHarnessClient(starterAgents);

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockFlow}
        harnessClient={mockHarness.client}
      />,
    );

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents).toHaveLength(14);
    });

    // Click + New Flow
    fireEvent.click(screen.getByTestId('flows-create-new'));

    const blankState = useFlowGraphStore.getState();
    expect(blankState.name).toBe('Untitled Flow');
    expect(blankState.nodes).toHaveLength(1);
    expect(blankState.flowUiMeta?.turns).toHaveLength(2);

    // Add a personalized turn via FlowTurnsStrip
    fireEvent.change(screen.getByTestId('flow-add-turn-input'), {
      target: { value: '3 Review Gate' },
    });
    fireEvent.click(screen.getByTestId('flow-add-turn-submit'));

    const turnsAfterAdd = useFlowGraphStore.getState().flowUiMeta?.turns ?? [];
    expect(turnsAfterAdd).toHaveLength(3);
    const customTurn = turnsAfterAdd.find(
      (turn) => turn.title === '3 Review Gate',
    );
    expect(customTurn).toBeDefined();
    if (customTurn !== undefined) {
      expect(
        screen.getByTestId(`flow-turn-pill-${customTurn.id}`).textContent,
      ).toContain('3 Review Gate');
    }

    // Node palette uses [Input, Agent, Loop] labels while keeping testIds
    expect(screen.getByTestId('palette-add-input').textContent).toContain(
      'Input',
    );
    expect(screen.getByTestId('palette-add-harness').textContent).toContain(
      'Agent',
    );
    expect(screen.getByTestId('palette-add-loop').textContent).toContain('Loop');

    fireEvent.click(screen.getByTestId('palette-add-input'));
    fireEvent.click(screen.getByTestId('palette-add-harness'));
    fireEvent.click(screen.getByTestId('palette-add-loop'));

    expect(useFlowGraphStore.getState().nodes).toHaveLength(4);

    // Edge Mode includes Forward, Conversation, and LoopBack
    fireEvent.click(screen.getByTestId('edge-mode-conversation'));
    expect(
      screen.getByTestId('flow-canvas').getAttribute('data-edge-interaction'),
    ).toBe('Conversation');
    expect(
      screen.getByTestId('edge-mode-conversation').getAttribute('aria-pressed'),
    ).toBe('true');

    // Catalog toggle collapses and expands FlowsDirectoryShelf
    fireEvent.click(screen.getByTestId('toolbar-toggle-catalog'));
    expect(screen.queryByTestId('flows-templates-section')).toBeNull();
    fireEvent.click(screen.getByTestId('toolbar-toggle-catalog'));
    expect(screen.getByTestId('flows-templates-section')).toBeTruthy();

    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('4) seeds 14 out-of-the-box agents on boot, displays 5 raw CLIs, 3 Devs, Nano Banana Artist, PM (Cards · Placeholder), QA, and runs /status & /usage commands in InsideAgentEditor', async () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockFlow = createMockFlowClient();
    const mockHarness = createMockHarnessClient(starterAgents);

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockFlow}
        harnessClient={mockHarness.client}
      />,
    );

    // Wait for auto-seed to populate all 14 starter agents
    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents).toHaveLength(14);
    });
    expect(mockHarness.seedDefaultAgentsMock).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId('nav-item-agents'));

    const agentsPage = screen.getByTestId('page-agents');
    expect(
      within(agentsPage).getByTestId('agents-count-badge').textContent,
    ).toBe('14 agents');

    // 5 raw CLI harnesses
    expect(
      within(agentsPage).getByTestId('agent-card-agt_cli_antigravity').textContent,
    ).toContain('Antigravity');
    expect(
      within(agentsPage).getByTestId('agent-card-agt_cli_claude').textContent,
    ).toContain('Claude Code');
    expect(
      within(agentsPage).getByTestId('agent-card-agt_cli_codex').textContent,
    ).toContain('Codex');
    expect(
      within(agentsPage).getByTestId('agent-card-agt_cli_pi').textContent,
    ).toContain('Pi');
    expect(
      within(agentsPage).getByTestId('agent-card-agt_cli_opencode').textContent,
    ).toContain('OpenCode');

    // 3 Devs + Architect
    expect(
      within(agentsPage).getByTestId('agent-card-agt_starter_backend').textContent,
    ).toContain('Backend Dev');
    expect(
      within(agentsPage).getByTestId('agent-card-agt_starter_frontend').textContent,
    ).toContain('Frontend Dev');
    expect(
      within(agentsPage).getByTestId('agent-card-agt_starter_systems').textContent,
    ).toContain('Systems Dev');

    // Nano Banana Artist with Nano Banana badge
    expect(
      within(agentsPage).getByTestId('agent-nano-banana-badge-agt_starter_artist')
        .textContent,
    ).toBe('Nano Banana');

    // PM with Cards · Placeholder badge
    expect(
      within(agentsPage).getByTestId('agent-output-badge-agt_starter_pm')
        .textContent,
    ).toBe('Cards · Placeholder');

    // QA
    expect(
      within(agentsPage).getByTestId('agent-card-agt_starter_qa').textContent,
    ).toContain('QA');

    // Open Nano Banana Artist into InsideAgentEditor and run /status and /usage
    fireEvent.click(
      within(agentsPage).getByRole('button', { name: 'Nano Banana Artist' }),
    );
    expect(screen.getByTestId('inside-agent-editor')).toBeTruthy();

    fireEvent.click(screen.getByTestId('harness-cmd-/status'));
    await waitFor(() => {
      expect(mockHarness.executeAgentCommandMock).toHaveBeenCalledWith(
        'agt_starter_artist',
        { command: '/status' },
      );
      expect(screen.getByTestId('harness-command-output').textContent).toContain(
        'Antigravity',
      );
    });

    fireEvent.click(screen.getByTestId('harness-cmd-/usage'));
    await waitFor(() => {
      expect(mockHarness.executeAgentCommandMock).toHaveBeenCalledWith(
        'agt_starter_artist',
        { command: '/usage' },
      );
      expect(screen.getByTestId('harness-command-output').textContent).toContain(
        'usage',
      );
    });
  });
});

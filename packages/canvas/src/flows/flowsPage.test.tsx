import {
  act,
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
  CancelRunResponse,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  FlowConfigFile,
  FlowGraph,
  FlowId,
  FlowSummary,
  HarnessClassDescriptor,
  RunDetailsResponse,
  StartRunResponse,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  buildAgentConfigFileDocument,
  createParallelFanOutFlow,
  createStarterAgents,
  defaultDefinitionRegistry,
  deriveEndTerminationTurnId,
  detectLoopExecutionGroups,
  getHarnessClass,
  getLoopParentMap,
  listBuiltInFlowGraphTemplates,
  listCliHarnessClasses,
  parseFlowConfigFile,
  turnRoundFlowEngine,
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
import { createDefaultPluginRegistry } from '../registry';
import { FlowWorkbench } from '../FlowWorkbench';
import { buildFlowCanvasTopology, toReactFlowEdge } from '../FlowCanvas';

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
  readonly importFlowConfigMock: ReturnType<
    typeof vi.fn<
      (config: FlowConfigFile, asTemplate?: boolean) => Promise<FlowGraph>
    >
  >;
  readonly exportFlowConfigMock: ReturnType<
    typeof vi.fn<
      (flowId: FlowId, isTemplate?: boolean) => Promise<FlowConfigFile>
    >
  >;
  readonly importAgentConfigMock: ReturnType<
    typeof vi.fn<(config: AgentConfigFile) => Promise<AgentProfile>>
  >;
  readonly exportAgentConfigMock: ReturnType<
    typeof vi.fn<(agentId: AgentId) => Promise<AgentConfigFile>>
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

  const importFlowConfigMock = vi
    .fn<
      (config: FlowConfigFile, asTemplate?: boolean) => Promise<FlowGraph>
    >()
    .mockImplementation(async (config, asTemplate) => {
      const resolvedConfig: FlowConfigFile =
        asTemplate !== undefined && asTemplate !== config.is_template
          ? { ...config, is_template: asTemplate }
          : config;
      return turnRoundFlowEngine.compileConfigToGraph(resolvedConfig);
    });

  const exportFlowConfigMock = vi
    .fn<
      (flowId: FlowId, isTemplate?: boolean) => Promise<FlowConfigFile>
    >()
    .mockImplementation(async (flowId, isTemplate) => {
      const templates = listBuiltInFlowGraphTemplates();
      const matched = templates.find((tpl) => tpl.id === flowId);
      if (matched !== undefined) {
        return turnRoundFlowEngine.extractConfigFile(matched, {
          isTemplate: isTemplate ?? true,
        });
      }
      throw new Error(`Unknown flow ${flowId}`);
    });

  const importAgentConfigMock = vi
    .fn<(config: AgentConfigFile) => Promise<AgentProfile>>()
    .mockImplementation(async (config) => {
      const result = defaultDefinitionRegistry.registerAgentJson(
        JSON.stringify(config),
      );
      if (!result.ok) {
        throw new Error(result.errors.join('; '));
      }
      return result.profile;
    });

  const exportAgentConfigMock = vi
    .fn<(agentId: AgentId) => Promise<AgentConfigFile>>()
    .mockImplementation(async (agentId) => {
      const target = starterAgents.find((agent) => agent.id === agentId);
      if (target === undefined) {
        throw new Error(`Unknown agent ${agentId}`);
      }
      const doc = buildAgentConfigFileDocument(target);
      if (doc.config === null || doc.config === undefined) {
        throw new Error(`Agent ${agentId} has no exportable config`);
      }
      return doc.config;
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
    importFlowConfig: importFlowConfigMock,
    exportFlowConfig: exportFlowConfigMock,
    importAgentConfig: importAgentConfigMock,
    exportAgentConfig: exportAgentConfigMock,
  };

  return {
    client,
    seedDefaultAgentsMock,
    executeAgentCommandMock,
    importFlowConfigMock,
    exportFlowConfigMock,
    importAgentConfigMock,
    exportAgentConfigMock,
  };
}

interface MockDataTransfer {
  effectAllowed: string;
  dropEffect: string;
  setData: (type: string, value: string) => void;
  getData: (type: string) => string;
}

function createMockDataTransfer(): MockDataTransfer {
  const store = new Map<string, string>();
  return {
    effectAllowed: 'all',
    dropEffect: 'copy',
    setData: (type: string, value: string): void => {
      store.set(type, value);
    },
    getData: (type: string): string => store.get(type) ?? '',
  };
}

beforeEach(() => {
  defaultDefinitionRegistry.reset();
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

describe('Flows Overview Directory, Confirmation Modals, Dedicated Graph View, and 14 Starter Agents (1440x900)', () => {
  it('1) renders FlowsOverviewPage with ONLY Created Flows + Templates, MiniFlowGraphPreviews, and confirmation modals for Duplicate & Delete', async () => {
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

    // Directory view is separate from Graph view
    const overviewPage = screen.getByTestId('flows-overview-page');
    expect(screen.queryByTestId('flow-canvas')).toBeNull();
    expect(screen.queryByTestId('workbench-toolbar')).toBeNull();
    expect(screen.queryByTestId('dedicated-flow-graph-view')).toBeNull();

    const createdSection = within(overviewPage).getByTestId(
      'flows-created-section',
    );
    const templatesSection = within(overviewPage).getByTestId(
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

    // MiniGraphPreviews render on both created flow and templates
    expect(
      within(createdSection).getByTestId(
        'mini-graph-preview-flow-parallel-fanout',
      ),
    ).toBeTruthy();
    expect(
      within(templatesSection).getByTestId(
        'mini-graph-preview-tpl_software_factory',
      ),
    ).toBeTruthy();
    expect(
      within(templatesSection).getByTestId(
        'flow-template-card-tpl_software_factory',
      ).textContent,
    ).toContain('Software Factory');
    expect(
      within(templatesSection).getByTestId(
        'flow-template-card-tpl_nano_banana_studio',
      ).textContent,
    ).toContain('Nano Banana Asset Studio');

    // Confirmation Pop-up: Duplicate Template (Cancel aborts, Confirm duplicates)
    fireEvent.click(
      screen.getByTestId('duplicate-flow-template-tpl_software_factory'),
    );
    const dupTplModal = screen.getByTestId('flow-confirm-modal');
    expect(dupTplModal.textContent).toContain('Duplicate template?');
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
    expect(screen.getByTestId('flows-templates-count').textContent).toBe('4');

    fireEvent.click(
      screen.getByTestId('duplicate-flow-template-tpl_software_factory'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
      expect(screen.getByTestId('flows-templates-count').textContent).toBe('5');
    });

    // Confirmation Pop-up: Delete Template (Cancel aborts, Confirm deletes)
    fireEvent.click(
      screen.getByTestId('delete-flow-template-tpl_direct_cli_harness'),
    );
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain(
      'Delete template?',
    );
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(screen.getByTestId('flows-templates-count').textContent).toBe('5');

    fireEvent.click(
      screen.getByTestId('delete-flow-template-tpl_direct_cli_harness'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
      expect(
        screen.queryByTestId('flow-template-card-tpl_direct_cli_harness'),
      ).toBeNull();
      expect(screen.getByTestId('flows-templates-count').textContent).toBe('4');
    });

    // Confirmation Pop-up: Duplicate & Delete Created Flow
    fireEvent.click(
      screen.getByTestId('duplicate-created-flow-flow-parallel-fanout'),
    );
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain(
      'Duplicate flow?',
    );
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(screen.getByTestId('flows-created-count').textContent).toBe('1');

    fireEvent.click(
      screen.getByTestId('duplicate-created-flow-flow-parallel-fanout'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
      expect(screen.getByTestId('flows-created-count').textContent).toBe('2');
    });

    fireEvent.click(
      screen.getByTestId('delete-created-flow-flow-parallel-fanout'),
    );
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain(
      'Delete flow?',
    );
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(screen.getByTestId('flows-created-count').textContent).toBe('2');

    fireEvent.click(
      screen.getByTestId('delete-created-flow-flow-parallel-fanout'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
      expect(
        screen.queryByTestId('created-flow-card-flow-parallel-fanout'),
      ).toBeNull();
      expect(screen.getByTestId('flows-created-count').textContent).toBe('1');
    });

    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('2) transitions from Use Template (Software Factory) into DedicatedFlowGraphView with Start/End, Upper Timeline, Turn Group Containers, Drag-and-Drop Agent Palette, Hide Talk Lines, Config JSON, and ← Flows back navigation', async () => {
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

    // Instantiate Software Factory -> transitions to DedicatedFlowGraphView
    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );

    expect(screen.queryByTestId('flows-overview-page')).toBeNull();
    const graphView = screen.getByTestId('dedicated-flow-graph-view');
    expect(graphView).toBeTruthy();

    const activeState = useFlowGraphStore.getState();
    expect(activeState.name).toBe('Software Factory');
    expect(activeState.validationErrors).toHaveLength(0);
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );

    // Upper Turn & Round Timeline displays Turns 1..5 and Rounds R1, R2, R3
    const upperTimeline = screen.getByTestId('flow-upper-timeline');
    expect(within(upperTimeline).getByTestId('timeline-turn-turn_1_spec')).toBeTruthy();
    expect(within(upperTimeline).getByTestId('timeline-turn-turn_2_plan')).toBeTruthy();
    expect(within(upperTimeline).getByTestId('timeline-turn-turn_3_impl')).toBeTruthy();
    expect(within(upperTimeline).getByTestId('timeline-turn-turn_4_assets')).toBeTruthy();
    expect(within(upperTimeline).getByTestId('timeline-turn-turn_5_ship')).toBeTruthy();
    expect(within(upperTimeline).getByTestId('timeline-round-round_1')).toBeTruthy();
    expect(within(upperTimeline).getByTestId('timeline-round-round_2')).toBeTruthy();
    expect(
      within(upperTimeline).getByTestId('timeline-round-container-round_3'),
    ).toBeTruthy();

    // Row 3 Turn & Round pills render cleanly
    const turnsStrip = screen.getByTestId('flow-turns-strip');
    expect(within(turnsStrip).getByTestId('flow-turn-filter-all')).toBeTruthy();
    expect(
      within(turnsStrip).getByTestId('flow-turn-pill-turn_1_spec').textContent,
    ).toContain('1 Spec');
    expect(
      within(turnsStrip).getByTestId('flow-turn-pill-turn_4_assets').textContent,
    ).toContain('4 Review');
    expect(within(turnsStrip).getByTestId('flow-round-pill-round_1')).toBeTruthy();
    expect(within(turnsStrip).getByTestId('flow-round-pill-round_2')).toBeTruthy();
    expect(within(turnsStrip).getByTestId('flow-round-pill-round_3')).toBeTruthy();

    // Start, End, Turn Group Containers, and Agent/Loop nodes render on canvas
    const canvas = screen.getByTestId('flow-canvas');
    expect(within(canvas).getByTestId('node-card-node-start')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-node-end')).toBeTruthy();
    expect(
      within(canvas).getByTestId('turn-group-container-turn_1_spec'),
    ).toBeTruthy();
    expect(
      within(canvas).getByTestId('turn-group-container-turn_3_impl'),
    ).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-input-workspace')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-pm')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-backend-dev')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-qa')).toBeTruthy();
    expect(within(canvas).getByTestId('loop-package-grid-dev-loop')).toBeTruthy();

    // Edge conversions: OutputHandoff (#64748b / #38bdf8 selected), Conversation (#d97706 dotted, no label unless selected), NextRound (#71717a dashed), LoopBack (#d97706)
    const handoffEdge = activeState.edges.find(
      (edge) =>
        edge.kind === 'Forward' &&
        (edge.interaction === undefined ||
          edge.interaction === null ||
          edge.interaction === 'OutputHandoff'),
    );
    const conversationEdge = activeState.edges.find(
      (edge) =>
        edge.kind === 'Forward' && edge.interaction === 'Conversation',
    );
    const nextRoundEdge = activeState.edges.find(
      (edge) => edge.kind === 'Forward' && edge.interaction === 'NextRound',
    );
    const loopBackEdge = activeState.edges.find(
      (edge) => edge.kind === 'LoopBack',
    );

    expect(handoffEdge).toBeDefined();
    expect(conversationEdge).toBeDefined();
    expect(nextRoundEdge).toBeDefined();
    expect(loopBackEdge).toBeDefined();

    if (
      handoffEdge !== undefined &&
      conversationEdge !== undefined &&
      nextRoundEdge !== undefined &&
      loopBackEdge !== undefined
    ) {
      expect(toReactFlowEdge(handoffEdge).style?.stroke).toBe('#64748b');
      expect(toReactFlowEdge(handoffEdge, { selected: true }).style?.stroke).toBe(
        '#38bdf8',
      );
      expect(
        toReactFlowEdge(handoffEdge, { isInternalLoopEdge: true }).style?.stroke,
      ).toBe('#94a3b8');

      const rfTalk = toReactFlowEdge(conversationEdge);
      expect(rfTalk.label).toBeUndefined();
      expect(rfTalk.style?.stroke).toBe('#d97706');
      expect(rfTalk.style?.strokeDasharray).toBe('3 4');
      expect(toReactFlowEdge(conversationEdge, { selected: true }).label).toBe(
        'Talk',
      );

      const rfNextRound = toReactFlowEdge(nextRoundEdge);
      expect(rfNextRound.label).toBe('next round');
      expect(rfNextRound.style?.stroke).toBe('#71717a');
      expect(rfNextRound.style?.strokeDasharray).toBe('6 4');

      const rfLoopBack = toReactFlowEdge(loopBackEdge);
      expect(rfLoopBack.animated).toBe(false);
      expect(rfLoopBack.label).toBeUndefined();
      expect(rfLoopBack.style?.stroke).toBe('#d97706');
      expect(rfLoopBack.style?.strokeDasharray).toBe('5 4');
      expect(toReactFlowEdge(loopBackEdge, { selected: true }).label).toBe(
        'LoopBack',
      );
    }

    // Toggle Hide talk lines
    const toggleTalkBtn = screen.getByTestId('toggle-talk-lines');
    expect(canvas.getAttribute('data-hide-talk-lines')).toBe('false');
    fireEvent.click(toggleTalkBtn);
    expect(canvas.getAttribute('data-hide-talk-lines')).toBe('true');
    expect(toggleTalkBtn.textContent).toContain('Show talk lines');
    fireEvent.click(toggleTalkBtn);
    expect(canvas.getAttribute('data-hide-talk-lines')).toBe('false');

    // Left Drag-and-Drop Sidebar: drag Deep Researcher directly into turn_1_spec container
    const paletteSidebar = screen.getByTestId('flow-graph-palette-sidebar');
    const researcherDragItem = within(paletteSidebar).getByTestId(
      'palette-drag-agent-agt_starter_researcher',
    );
    const turn1Container = turnRoundFlowEngine
      .computeTurnGroupContainers({
        id: activeState.flowId,
        name: activeState.name,
        description: activeState.description,
        nodes: [...activeState.nodes],
        edges: [...activeState.edges],
        ...(activeState.flowUiMeta !== null
          ? { ui_meta: activeState.flowUiMeta }
          : {}),
      })
      .find((c) => c.turn.id === 'turn_1_spec');
    expect(turn1Container).toBeDefined();

    const dataTransfer = createMockDataTransfer();
    fireEvent.dragStart(researcherDragItem, { dataTransfer });
    fireEvent.dragOver(canvas, { dataTransfer });
    fireEvent.drop(canvas, {
      dataTransfer,
      clientX: (turn1Container?.x ?? 200) + 40,
      clientY: (turn1Container?.y ?? 100) + 70,
    });

    const droppedResearcher = useFlowGraphStore
      .getState()
      .nodes.find((node) => node.ui_meta?.agent_id === 'agt_starter_researcher');
    expect(droppedResearcher).toBeDefined();
    expect(droppedResearcher?.ui_meta?.turn_id).toBe('turn_1_spec');

    // Open Config JSON modal
    fireEvent.click(screen.getByTestId('toggle-flow-config-modal'));
    const configModal = screen.getByTestId('flow-config-json-modal');
    expect(configModal.textContent).toContain('TurnRoundFlowEngine');
    expect(
      within(configModal).getByTestId('flow-config-json-content').textContent,
    ).toContain('"connections"');
    fireEvent.click(screen.getByTestId('flow-config-close'));
    expect(screen.queryByTestId('flow-config-json-modal')).toBeNull();

    // Clicking ← Flows returns to FlowsOverviewPage with instantiated flow listed
    fireEvent.click(screen.getByTestId('back-to-flows-directory'));
    expect(screen.getByTestId('flows-overview-page')).toBeTruthy();
    expect(screen.queryByTestId('dedicated-flow-graph-view')).toBeNull();
    expect(
      screen.getByTestId(`created-flow-card-${activeState.flowId}`),
    ).toBeTruthy();
  });

  it('3) creates a blank turn-aware flow via + New Flow, adds turns & rounds, adds [Input, Agent, Loop] nodes, and toggles Conversation edge mode with zero password fields', async () => {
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

    // Click + New Flow -> transitions to DedicatedFlowGraphView
    fireEvent.click(screen.getByTestId('flows-create-new'));
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    const blankState = useFlowGraphStore.getState();
    expect(blankState.name).toBe('Untitled Flow');
    expect(blankState.nodes).toHaveLength(3);
    expect(blankState.flowUiMeta?.turns).toHaveLength(1);

    // Add a personalized turn via FlowTurnsStrip
    fireEvent.change(screen.getByTestId('flow-add-turn-input'), {
      target: { value: '3 Review Gate' },
    });
    fireEvent.click(screen.getByTestId('flow-add-turn-submit'));

    const turnsAfterAdd = useFlowGraphStore.getState().flowUiMeta?.turns ?? [];
    expect(turnsAfterAdd).toHaveLength(2);
    const customTurn = turnsAfterAdd.find(
      (turn) => turn.title === '3 Review Gate',
    );
    expect(customTurn).toBeDefined();
    if (customTurn !== undefined) {
      expect(
        screen.getByTestId(`flow-turn-pill-${customTurn.id}`).textContent,
      ).toContain('3 Review Gate');
    }

    // Add a Round via upper timeline + Round button (opens Define Rounds popover)
    fireEvent.click(screen.getByTestId('timeline-add-round'));
    expect(useFlowGraphStore.getState().flowUiMeta?.rounds).toHaveLength(2);
    expect(screen.getByTestId('flow-rounds-manager-popover')).toBeTruthy();
    fireEvent.click(screen.getByTestId('round-editor-close'));
    expect(screen.queryByTestId('flow-rounds-manager-popover')).toBeNull();

    // Left palette sidebar uses [Input, Agent, Loop] buttons
    const paletteSidebar = screen.getByTestId('flow-graph-palette-sidebar');
    expect(
      within(paletteSidebar).getByTestId('palette-add-input').textContent,
    ).toContain('Input');
    expect(
      within(paletteSidebar).getByTestId('palette-add-harness').textContent,
    ).toContain('Agent');
    expect(
      within(paletteSidebar).getByTestId('palette-add-loop').textContent,
    ).toContain('Loop');

    fireEvent.click(within(paletteSidebar).getByTestId('palette-add-input'));
    fireEvent.click(within(paletteSidebar).getByTestId('palette-add-harness'));
    fireEvent.click(within(paletteSidebar).getByTestId('palette-add-loop'));

    expect(useFlowGraphStore.getState().nodes).toHaveLength(6);

    // Edge Mode includes Output, Talk line (Conversation), Next round, and LoopBack
    fireEvent.click(screen.getByTestId('edge-mode-conversation'));
    expect(
      screen.getByTestId('flow-canvas').getAttribute('data-edge-interaction'),
    ).toBe('Conversation');
    expect(
      screen.getByTestId('edge-mode-conversation').getAttribute('aria-pressed'),
    ).toBe('true');

    fireEvent.click(screen.getByTestId('edge-mode-next-round'));
    expect(
      screen.getByTestId('flow-canvas').getAttribute('data-edge-interaction'),
    ).toBe('NextRound');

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

    // PM with Cards badge
    expect(
      within(agentsPage).getByTestId('agent-output-badge-agt_starter_pm')
        .textContent,
    ).toBe('Cards');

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

  it('5) supports Tidy layout & overlap resolution, + Quick add & pane double-click popover, Graph | List switching with node/edge edits, Turn + Agent & inline rename, sidebar collapse, heat overlay, and node + Add connected agent', async () => {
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

    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    // Verify enhanced toReactFlowEdge routing, interactionWidth, and selected state
    const activeEdges = useFlowGraphStore.getState().edges;
    const talkEdge = activeEdges.find(
      (edge) =>
        edge.kind === 'Forward' && edge.interaction === 'Conversation',
    );
    const handoffEdge = activeEdges.find(
      (edge) =>
        edge.kind === 'Forward' &&
        (edge.interaction === undefined ||
          edge.interaction === null ||
          edge.interaction === 'OutputHandoff'),
    );
    expect(talkEdge).toBeDefined();
    expect(handoffEdge).toBeDefined();
    if (talkEdge !== undefined && handoffEdge !== undefined) {
      const rfTalk = toReactFlowEdge(talkEdge, { selected: true });
      expect(rfTalk.type).toBe('default');
      expect(rfTalk.interactionWidth).toBe(24);
      expect(rfTalk.selected).toBe(true);

      const rfHandoff = toReactFlowEdge(handoffEdge, { selected: false });
      expect(rfHandoff.type).toBe('smoothstep');
      expect(rfHandoff.interactionWidth).toBe(24);
      expect(rfHandoff.selected).toBe(false);
    }

    // Collapsible Left Palette Sidebar toggle
    expect(screen.getByTestId('flow-graph-palette-sidebar')).toBeTruthy();
    fireEvent.click(screen.getByTestId('flow-toggle-palette-sidebar'));
    expect(screen.queryByTestId('flow-graph-palette-sidebar')).toBeNull();
    fireEvent.click(screen.getByTestId('flow-toggle-palette-sidebar'));
    expect(screen.getByTestId('flow-graph-palette-sidebar')).toBeTruthy();

    // Heat overlay selector updates data-heat-mode
    const canvas = screen.getByTestId('flow-canvas');
    expect(canvas.getAttribute('data-heat-mode')).toBe('none');
    fireEvent.change(screen.getByTestId('flow-canvas-heat-select'), {
      target: { value: 'tokens' },
    });
    expect(canvas.getAttribute('data-heat-mode')).toBe('tokens');

    // Create an intentional overlap and resolve via Overlap detected / Tidy layout
    const pmNode = useFlowGraphStore
      .getState()
      .nodes.find((node) => node.id === 'agent-pm');
    const backendNode = useFlowGraphStore
      .getState()
      .nodes.find((node) => node.id === 'agent-backend-dev');
    expect(pmNode).toBeDefined();
    expect(backendNode).toBeDefined();
    if (pmNode !== undefined && backendNode !== undefined) {
      act(() => {
        useFlowGraphStore
          .getState()
          .updateNodePosition(backendNode.id, pmNode.position);
      });
    }
    expect(screen.getByTestId('flow-canvas-fix-overlap')).toBeTruthy();
    fireEvent.click(screen.getByTestId('flow-canvas-auto-layout'));
    expect(screen.queryByTestId('flow-canvas-fix-overlap')).toBeNull();
    expect(
      turnRoundFlowEngine.hasNodeCardOverlap(
        useFlowGraphStore.getState().toFlowGraph(),
      ),
    ).toBe(false);

    // + Quick add popover search & add an agent
    const nodeCountBeforeQuickAdd = useFlowGraphStore.getState().nodes.length;
    fireEvent.click(screen.getByTestId('flow-canvas-quick-add-trigger'));
    expect(screen.getByTestId('flow-canvas-quick-add-popover')).toBeTruthy();
    const quickSearch = screen.getByTestId('flow-quick-add-search');
    fireEvent.change(quickSearch, { target: { value: 'Deep Researcher' } });
    fireEvent.click(screen.getByTestId('quick-add-agent-agt_starter_researcher'));
    expect(screen.queryByTestId('flow-canvas-quick-add-popover')).toBeNull();
    expect(useFlowGraphStore.getState().nodes).toHaveLength(
      nodeCountBeforeQuickAdd + 1,
    );

    // Double-click empty pane opens popover and Escape closes it
    const paneEl = container.querySelector('.react-flow__pane');
    expect(paneEl).not.toBeNull();
    if (paneEl !== null) {
      fireEvent.doubleClick(paneEl, { clientX: 420, clientY: 320 });
      expect(screen.getByTestId('flow-canvas-quick-add-popover')).toBeTruthy();
      fireEvent.keyDown(screen.getByTestId('flow-quick-add-search'), {
        key: 'Escape',
      });
      expect(screen.queryByTestId('flow-canvas-quick-add-popover')).toBeNull();
    }

    // Turn Container: + Agent quick-add & inline rename
    const countBeforeTurnAdd = useFlowGraphStore.getState().nodes.length;
    fireEvent.click(screen.getByTestId('turn-group-add-agent-turn_1_spec'));
    expect(useFlowGraphStore.getState().nodes).toHaveLength(
      countBeforeTurnAdd + 1,
    );
    const addedInTurn1 = useFlowGraphStore
      .getState()
      .nodes.find((node) => node.id === useFlowGraphStore.getState().selectedNodeId);
    expect(addedInTurn1?.ui_meta?.turn_id).toBe('turn_1_spec');

    fireEvent.click(screen.getByTestId('turn-group-rename-btn-turn_1_spec'));
    const renameInput = screen.getByTestId(
      'turn-group-rename-input-turn_1_spec',
    );
    fireEvent.change(renameInput, { target: { value: '1 Product Spec' } });
    fireEvent.keyDown(renameInput, { key: 'Enter' });
    const renamedTurn = useFlowGraphStore
      .getState()
      .flowUiMeta?.turns.find((turn) => turn.id === 'turn_1_spec');
    expect(renamedTurn?.title).toBe('1 Product Spec');

    // Select node on canvas -> floating quick-bar + Add connected agent
    const countBeforeQuickConnect = useFlowGraphStore.getState().nodes.length;
    const edgesBeforeQuickConnect = useFlowGraphStore.getState().edges.length;
    fireEvent.click(screen.getByTestId('node-card-agent-pm'));
    expect(screen.getByTestId('flow-node-quick-bar')).toBeTruthy();
    fireEvent.click(screen.getByTestId('node-quick-connect-agent'));
    expect(useFlowGraphStore.getState().nodes).toHaveLength(
      countBeforeQuickConnect + 1,
    );
    expect(useFlowGraphStore.getState().edges).toHaveLength(
      edgesBeforeQuickConnect + 1,
    );

    // Switch to List view via Graph | List toggle, edit edge mode & node turn, and switch back
    fireEvent.click(screen.getByTestId('flow-view-mode-list'));
    expect(screen.getByTestId('flow-graph-list-view')).toBeTruthy();
    expect(screen.queryByTestId('flow-canvas')).toBeNull();

    // Update a node's Turn in List view
    fireEvent.change(screen.getByTestId('flow-list-node-turn-agent-pm'), {
      target: { value: 'turn_2_plan' },
    });
    const pmAfterListEdit = useFlowGraphStore
      .getState()
      .nodes.find((node) => node.id === 'agent-pm');
    expect(pmAfterListEdit?.ui_meta?.turn_id).toBe('turn_2_plan');

    // Update a Forward OutputHandoff edge to Conversation (Talk line) in List view
    if (handoffEdge !== undefined) {
      fireEvent.change(
        screen.getByTestId(`flow-list-edge-mode-${handoffEdge.id}`),
        { target: { value: 'Conversation' } },
      );
      const updatedEdge = useFlowGraphStore
        .getState()
        .edges.find((edge) => edge.id === handoffEdge.id);
      expect(updatedEdge?.kind).toBe('Forward');
      expect(updatedEdge?.interaction).toBe('Conversation');
    }

    // Switch back to Graph view
    fireEvent.click(screen.getByTestId('flow-list-back-to-graph'));
    expect(screen.getByTestId('flow-canvas')).toBeTruthy();
    expect(screen.queryByTestId('flow-graph-list-view')).toBeNull();
  });

  it('6) shows turn count on All turns, clean turn pill labels, grouped R1/R2/R3 round containers with Define Rounds editor, and Start/End initial-turn focus without opening inspector (1440x900)', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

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

    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    // 1. All turns badge shows 5 turns (not 14 inner nodes), and turn pills show only turn names
    expect(screen.getByTestId('flow-turn-filter-all-count').textContent).toBe(
      '5',
    );
    expect(screen.getByTestId('flow-turn-pill-turn_1_spec').textContent).toBe(
      '1 Spec',
    );
    expect(screen.getByTestId('flow-turn-pill-turn_4_assets').textContent).toBe(
      '4 Review',
    );

    // 2. All 3 Rounds render as labeled containers in FlowUpperTimelineHeader
    const upperTimeline = screen.getByTestId('flow-upper-timeline');
    expect(
      within(upperTimeline).getByTestId('timeline-round-container-round_1'),
    ).toBeTruthy();
    expect(
      within(upperTimeline).getByTestId('timeline-round-container-round_2'),
    ).toBeTruthy();
    expect(
      within(upperTimeline).getByTestId('timeline-round-container-round_3'),
    ).toBeTruthy();
    expect(
      within(
        within(upperTimeline).getByTestId('timeline-round-container-round_1'),
      ).getByTestId('timeline-turn-turn_1_spec'),
    ).toBeTruthy();

    // Open Define Rounds popover, verify explanation, rename round_1, toggle turn membership
    fireEvent.click(screen.getByTestId('timeline-define-rounds'));
    const popover = screen.getByTestId('flow-rounds-manager-popover');
    expect(popover.textContent).toContain('What is a Round?');

    fireEvent.change(within(popover).getByTestId('round-editor-title-round_1'), {
      target: { value: 'Discovery & Plan' },
    });
    const renamedRound = useFlowGraphStore
      .getState()
      .flowUiMeta?.rounds?.find((round) => round.id === 'round_1');
    expect(renamedRound?.title).toBe('Discovery & Plan');

    // Toggle turn_3_impl into round_1 and back
    fireEvent.click(
      within(popover).getByTestId('round-editor-turn-round_1-turn_3_impl'),
    );
    const updatedRoundWithTurn3 = useFlowGraphStore
      .getState()
      .flowUiMeta?.rounds?.find((round) => round.id === 'round_1');
    expect(updatedRoundWithTurn3?.turn_ids).toContain('turn_3_impl');

    fireEvent.click(
      within(popover).getByTestId('round-editor-turn-round_1-turn_3_impl'),
    );
    const revertedRound = useFlowGraphStore
      .getState()
      .flowUiMeta?.rounds?.find((round) => round.id === 'round_1');
    expect(revertedRound?.turn_ids).not.toContain('turn_3_impl');

    fireEvent.click(within(popover).getByTestId('round-editor-close'));
    expect(screen.queryByTestId('flow-rounds-manager-popover')).toBeNull();

    // Clicking a round pill focuses that round on the canvas and toggles off cleanly
    fireEvent.click(screen.getByTestId('flow-round-pill-round_2'));
    expect(
      screen.getByTestId('flow-round-pill-round_2').getAttribute('aria-pressed'),
    ).toBe('true');
    fireEvent.click(screen.getByTestId('flow-turn-filter-all'));
    expect(
      screen.getByTestId('flow-round-pill-round_2').getAttribute('aria-pressed'),
    ).toBe('false');

    // 3. Clicking Start or End focuses the initial turn without opening node-inspector-drawer
    fireEvent.click(screen.getByTestId('node-card-node-start'));
    expect(screen.queryByTestId('node-inspector-drawer')).toBeNull();
    expect(screen.queryByTestId('lazy-inspector-host')).toBeNull();
    expect(useFlowGraphStore.getState().selectedNodeId).toBeNull();
    expect(
      screen
        .getByTestId('flow-turn-pill-turn_1_spec')
        .getAttribute('aria-pressed'),
    ).toBe('true');
    expect(screen.getByTestId('flow-canvas-check-chip').textContent).toContain(
      'Checking flow from 1 Spec',
    );

    fireEvent.click(screen.getByTestId('flow-turn-filter-all'));
    fireEvent.click(screen.getByTestId('node-card-node-end'));
    expect(screen.queryByTestId('node-inspector-drawer')).toBeNull();
    expect(screen.queryByTestId('lazy-inspector-host')).toBeNull();
    expect(useFlowGraphStore.getState().selectedNodeId).toBeNull();
    expect(
      screen
        .getByTestId('flow-turn-pill-turn_1_spec')
        .getAttribute('aria-pressed'),
    ).toBe('true');
  });

  it('7) enforces strict visual-only End node UI and topology invariants across palette, quick-bar, List view, and connectEdge', async () => {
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

    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    // 1. Software Factory has 0 graph edges touching node-end
    const initialEdges = useFlowGraphStore.getState().edges;
    expect(
      initialEdges.some(
        (edge) =>
          edge.source_node === 'node-end' || edge.target_node === 'node-end',
      ),
    ).toBe(false);

    // 2. palette-add-start and palette-add-end are absent from FlowGraphPaletteSidebar
    const paletteSidebar = screen.getByTestId('flow-graph-palette-sidebar');
    expect(within(paletteSidebar).queryByTestId('palette-add-start')).toBeNull();
    expect(within(paletteSidebar).queryByTestId('palette-add-end')).toBeNull();
    expect(within(paletteSidebar).getByTestId('palette-add-input')).toBeTruthy();
    expect(within(paletteSidebar).getByTestId('palette-add-harness')).toBeTruthy();
    expect(within(paletteSidebar).getByTestId('palette-add-loop')).toBeTruthy();

    // 3. flow-node-quick-bar never mounts for Start or End even if selected directly
    act(() => {
      useFlowGraphStore.getState().selectNode('node-end');
    });
    expect(screen.queryByTestId('flow-node-quick-bar')).toBeNull();
    act(() => {
      useFlowGraphStore.getState().selectNode('node-start');
    });
    expect(screen.queryByTestId('flow-node-quick-bar')).toBeNull();
    act(() => {
      useFlowGraphStore.getState().selectNode(null);
    });

    // 4. Attempting connectEdge onto node-end fails with InvalidEndConnection
    act(() => {
      const connectResult = useFlowGraphStore.getState().connectEdge({
        sourceNode: 'agent-qa',
        sourcePort: 'text',
        targetNode: 'node-end',
        targetPort: 'in',
        kind: 'Forward',
      });
      expect(connectResult.ok).toBe(false);
      expect(
        connectResult.errors.some((err) => 'InvalidEndConnection' in err),
      ).toBe(true);
    });
    expect(
      useFlowGraphStore
        .getState()
        .edges.some(
          (edge) =>
            edge.source_node === 'node-end' || edge.target_node === 'node-end',
        ),
    ).toBe(false);

    // Clear error banner before checking List view
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss error' }));

    // 5. FlowGraphListView renders Start/End read-only without turn dropdowns and excludes End from connection selectors
    fireEvent.click(screen.getByTestId('flow-view-mode-list'));
    const listView = screen.getByTestId('flow-graph-list-view');

    expect(
      within(listView).queryByTestId('flow-list-node-turn-node-start'),
    ).toBeNull();
    expect(
      within(listView).queryByTestId('flow-list-node-turn-node-end'),
    ).toBeNull();
    expect(
      within(listView).queryByTestId('flow-list-remove-node-node-start'),
    ).toBeNull();
    expect(
      within(listView).queryByTestId('flow-list-remove-node-node-end'),
    ).toBeNull();
    expect(
      within(listView).queryByTestId('flow-list-connect-next-node-end'),
    ).toBeNull();

    expect(
      within(listView).getByTestId('flow-list-node-row-node-start').textContent,
    ).toContain('Entry anchor');
    expect(
      within(listView).getByTestId('flow-list-node-row-node-end').textContent,
    ).toContain('Visual termination · Final turn');

    const sourceSelect = within(listView).getByTestId(
      'flow-list-connect-source',
    );
    const targetSelect = within(listView).getByTestId(
      'flow-list-connect-target',
    );
    const sourceValues = Array.from(sourceSelect.querySelectorAll('option')).map(
      (opt) => opt.value,
    );
    const targetValues = Array.from(targetSelect.querySelectorAll('option')).map(
      (opt) => opt.value,
    );
    expect(sourceValues).not.toContain('node-end');
    expect(targetValues).not.toContain('node-end');
  });

  it('8) supports zero-code-change Flow JSON Import & Export with End-edge, credential, and daemon validation rejections', async () => {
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

    // Export JSON directly from a template card in FlowsOverviewPage
    fireEvent.click(
      screen.getByTestId('export-flow-template-tpl_software_factory'),
    );
    const tplExportModal = screen.getByTestId('flow-config-json-modal');
    const tplRawJson = within(tplExportModal).getByTestId(
      'flow-config-json-content',
    ).textContent;
    const parsedTplConfig: FlowConfigFile = parseFlowConfigFile(
      JSON.parse(tplRawJson ?? '{}'),
    );
    expect(parsedTplConfig.flow_id).toBe('tpl_software_factory');
    expect(parsedTplConfig.is_template).toBe(true);
    fireEvent.click(within(tplExportModal).getByTestId('flow-config-export-json'));
    expect(
      within(tplExportModal).getByTestId('flow-config-exported-badge')
        .textContent,
    ).toBe('Exported');
    fireEvent.click(within(tplExportModal).getByTestId('flow-config-close'));

    const validConfig: FlowConfigFile = {
      schema_version: 1,
      flow_id: 'flw_custom_review_factory',
      name: 'Custom Review Factory',
      description: 'Imported 2-turn Architect and QA flow.',
      is_template: false,
      template_badge: null,
      engine_class: 'TurnRoundFlowEngine',
      start_node: {
        node_id: 'node-start',
        label: 'Start',
        position: { x: 40, y: 240 },
      },
      end_node: {
        node_id: 'node-end',
        label: 'End',
        position: { x: 1180, y: 240 },
      },
      rounds: [
        {
          id: 'round_1',
          order_index: 1,
          short_label: 'R1',
          title: 'Review Pass',
          turn_ids: ['turn_1_arch', 'turn_2_qa'],
          auto_advance: true,
        },
      ],
      turns: [
        {
          id: 'turn_1_arch',
          order_index: 1,
          title: '1 Architecture',
          description: 'Review system architecture',
        },
        {
          id: 'turn_2_qa',
          order_index: 2,
          title: '2 QA Verification',
          description: 'Verify constraints and tests',
        },
      ],
      inputs: [
        {
          node_id: 'input-workspace',
          label: 'Workspace',
          media_kind: 'Workspace',
          value: {
            Workspace: {
              repo_root: '.',
              commit_sha: 'HEAD',
              hidden_ref: 'HEAD',
              diff_asset: null,
            },
          },
          turn_id: 'turn_1_arch',
          position: { x: 260, y: 220 },
        },
      ],
      agents: [
        {
          node_id: 'agent-architect',
          label: 'Architect',
          agent_id: 'agt_starter_architect',
          agent_name: 'Architect',
          agent_role: 'System Architect',
          cli_bin: 'claude',
          args_template: ['--prompt', '{{prompt}}'],
          prompt_template: 'Audit module boundaries.',
          output_kind: 'Text',
          turn_id: 'turn_1_arch',
          round_id: 'round_1',
          parent_loop_id: null,
          gate_role: null,
          consult_agent_names: null,
          output_globs: ['docs/arch.md'],
          position: { x: 580, y: 220 },
        },
        {
          node_id: 'agent-qa',
          label: 'QA',
          agent_id: 'agt_starter_qa',
          agent_name: 'QA',
          agent_role: 'Quality Assurance',
          cli_bin: 'claude',
          args_template: ['--prompt', '{{prompt}}'],
          prompt_template: 'Verify architecture and emit verdict.',
          output_kind: 'Verdict',
          turn_id: 'turn_2_qa',
          round_id: 'round_1',
          parent_loop_id: null,
          gate_role: null,
          consult_agent_names: null,
          output_globs: ['qa.json'],
          position: { x: 900, y: 220 },
        },
      ],
      loops: [],
      connections: [
        {
          id: 'edge-ws-arch',
          from_node: 'input-workspace',
          from_port: 'out',
          to_node: 'agent-architect',
          to_port: 'workspace',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
        {
          id: 'edge-ws-qa',
          from_node: 'input-workspace',
          from_port: 'out',
          to_node: 'agent-qa',
          to_port: 'workspace',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
        {
          id: 'edge-arch-qa',
          from_node: 'agent-architect',
          from_port: 'text',
          to_node: 'agent-qa',
          to_port: 'prompt',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
      ],
    };

    const invalidEndConfig: FlowConfigFile = {
      ...validConfig,
      connections: [
        ...validConfig.connections,
        {
          id: 'edge-bad-end',
          from_node: 'agent-qa',
          from_port: 'text',
          to_node: 'node-end',
          to_port: 'in',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
      ],
    };

    const secretConfig: FlowConfigFile = {
      ...validConfig,
      agents: validConfig.agents.map((agent, index) =>
        index === 0
          ? {
              ...agent,
              prompt_template: 'Use sk-ant-api03-secret12345 to authenticate.',
            }
          : agent,
      ),
    };

    // Open Import JSON modal
    fireEvent.click(screen.getByTestId('flows-import-json-button'));
    const importModal = screen.getByTestId('flow-import-json-modal');
    expect(importModal).toBeTruthy();

    // 1. Reject invalid flow JSON containing an edge to node-end
    fireEvent.change(
      within(importModal).getByTestId('flow-import-json-textarea'),
      { target: { value: JSON.stringify(invalidEndConfig, null, 2) } },
    );
    fireEvent.click(within(importModal).getByTestId('flow-import-submit'));

    const endErrorBanner = within(importModal).getByTestId(
      'flow-import-error-banner',
    );
    expect(endErrorBanner.textContent).toContain('node-end');
    expect(endErrorBanner.textContent).toContain('End');
    expect(screen.getByTestId('flow-import-json-modal')).toBeTruthy();

    // 2. Reject flow JSON containing an embedded sk-ant-* credential
    fireEvent.change(
      within(importModal).getByTestId('flow-import-json-textarea'),
      { target: { value: JSON.stringify(secretConfig, null, 2) } },
    );
    fireEvent.click(within(importModal).getByTestId('flow-import-submit'));

    const secretErrorBanner = within(importModal).getByTestId(
      'flow-import-error-banner',
    );
    expect(secretErrorBanner.textContent).toContain('sk-ant-');
    expect(screen.getByTestId('flow-import-json-modal')).toBeTruthy();

    // 3. Surface daemon 422 Spec002ApiError if daemon rejects
    mockHarness.importFlowConfigMock.mockRejectedValueOnce(
      new Spec002ApiError(422, 'Daemon flow validation rejected', [
        {
          field: 'connections',
          code: 'invalid',
          message: 'Server rejected imported config',
        },
      ]),
    );
    const validRawJson = JSON.stringify(validConfig, null, 2);
    fireEvent.change(
      within(importModal).getByTestId('flow-import-json-textarea'),
      { target: { value: validRawJson } },
    );
    fireEvent.click(within(importModal).getByTestId('flow-import-submit'));

    await waitFor(() => {
      const daemonBanner = within(importModal).getByTestId(
        'flow-import-error-banner',
      );
      expect(daemonBanner.textContent).toContain(
        'Daemon flow validation rejected',
      );
      expect(daemonBanner.textContent).toContain(
        'Server rejected imported config',
      );
    });
    expect(screen.getByTestId('flow-import-json-modal')).toBeTruthy();

    // 4. Upload valid FlowConfigFile JSON via file input -> opens DedicatedFlowGraphView with Valid status
    const jsonFile = new File([validRawJson], 'flw_custom_review_factory.json', {
      type: 'application/json',
    });
    fireEvent.change(
      within(importModal).getByTestId('flow-import-file-input'),
      { target: { files: [jsonFile] } },
    );
    await waitFor(() => {
      const textareaEl = within(importModal).getByTestId(
        'flow-import-json-textarea',
      );
      expect(
        textareaEl instanceof HTMLTextAreaElement ? textareaEl.value : '',
      ).toContain('flw_custom_review_factory');
    });

    fireEvent.click(within(importModal).getByTestId('flow-import-submit'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-import-json-modal')).toBeNull();
    });

    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();
    const importedState = useFlowGraphStore.getState();
    expect(importedState.flowId).toBe('flw_custom_review_factory');
    expect(importedState.name).toBe('Custom Review Factory');
    expect(importedState.validationErrors).toHaveLength(0);
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );
    expect(mockHarness.importFlowConfigMock).toHaveBeenCalledWith(
      expect.objectContaining({ flow_id: 'flw_custom_review_factory' }),
      false,
    );

    // 5. FlowConfigModal exports lossless JSON with zero node-end connections
    fireEvent.click(screen.getByTestId('toggle-flow-config-modal'));
    const exportedModal = screen.getByTestId('flow-config-json-modal');
    const exportedJsonText = within(exportedModal).getByTestId(
      'flow-config-json-content',
    ).textContent;
    const exportedParsed: FlowConfigFile = parseFlowConfigFile(
      JSON.parse(exportedJsonText ?? '{}'),
    );
    expect(exportedParsed.flow_id).toBe('flw_custom_review_factory');
    expect(exportedParsed.turns).toHaveLength(2);
    expect(exportedParsed.agents).toHaveLength(2);
    expect(exportedParsed.inputs).toHaveLength(1);
    expect(exportedParsed.connections).toHaveLength(3);
    expect(
      exportedParsed.connections.some(
        (conn) => conn.from_node === 'node-end' || conn.to_node === 'node-end',
      ),
    ).toBe(false);

    fireEvent.click(within(exportedModal).getByTestId('flow-config-export-json'));
    expect(
      within(exportedModal).getByTestId('flow-config-exported-badge')
        .textContent,
    ).toBe('Exported');
    fireEvent.click(within(exportedModal).getByTestId('flow-config-close'));

    // 6. Navigate back to FlowsOverviewPage -> created card & Export JSON button appear; also import as template
    fireEvent.click(screen.getByTestId('back-to-flows-directory'));
    expect(
      screen.getByTestId('created-flow-card-flw_custom_review_factory'),
    ).toBeTruthy();
    expect(
      screen.getByTestId('export-created-flow-flw_custom_review_factory'),
    ).toBeTruthy();

    const templateImportConfig: FlowConfigFile = {
      ...validConfig,
      flow_id: 'flw_imported_tpl_review',
      name: 'Imported Review Template',
    };
    fireEvent.click(screen.getByTestId('flows-import-json-button'));
    const tplImportModal = screen.getByTestId('flow-import-json-modal');
    fireEvent.change(
      within(tplImportModal).getByTestId('flow-import-json-textarea'),
      { target: { value: JSON.stringify(templateImportConfig, null, 2) } },
    );
    fireEvent.click(
      within(tplImportModal).getByTestId('flow-import-as-template'),
    );
    fireEvent.click(within(tplImportModal).getByTestId('flow-import-submit'));

    await waitFor(() => {
      expect(screen.queryByTestId('flow-import-json-modal')).toBeNull();
    });
    expect(screen.getByTestId('flows-overview-page')).toBeTruthy();
    expect(
      screen.getByTestId('flow-template-card-flw_imported_tpl_review'),
    ).toBeTruthy();
    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('9) renders connected Consult Agent Chips, Same-agent multi-turn identity badges & highlights, Palette In-N-turns pills, Visual Loop Router, and Data wires toggle with Macro Spine', async () => {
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

    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    const canvas = screen.getByTestId('flow-canvas');

    // 1. Visual ⇄ ▷ Router renders inside dev-loop and clicking it selects dev-loop
    const devRouter = within(canvas).getByTestId('visual-loop-router-dev-loop');
    expect(devRouter.textContent).toContain('⇄ ▷ Router');
    fireEvent.click(devRouter);
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('dev-loop');
    act(() => {
      useFlowGraphStore.getState().selectNode(null);
    });

    // 2. Connected Consult Agent Chips render under Turns 1, 2, and 3 while sr-only turn-group-consults-* preserves testids
    const chipTurn1Backend = within(canvas).getByTestId(
      'visual-consult-chip-turn_1_spec-backend-dev',
    );
    const chipTurn1Frontend = within(canvas).getByTestId(
      'visual-consult-chip-turn_1_spec-frontend-dev',
    );
    const chipTurn2Architect = within(canvas).getByTestId(
      'visual-consult-chip-turn_2_plan-architect',
    );
    const chipTurn3Pm = within(canvas).getByTestId(
      'visual-consult-chip-turn_3_impl-pm',
    );
    expect(chipTurn1Backend.getAttribute('data-agent-id')).toBe(
      'agt_starter_backend',
    );
    expect(chipTurn1Frontend.getAttribute('data-agent-id')).toBe(
      'agt_starter_frontend',
    );
    expect(chipTurn2Architect.getAttribute('data-agent-id')).toBe(
      'agt_starter_architect',
    );
    expect(chipTurn3Pm.getAttribute('data-agent-id')).toBe('agt_starter_pm');

    const srConsultsTurn1 = within(canvas).getByTestId(
      'turn-group-consults-turn_1_spec',
    );
    expect(srConsultsTurn1.className).toContain('sr-only');
    expect(srConsultsTurn1.textContent).toContain('Backend Dev');

    // 3. Clicking Consult Chip PM highlights all PM working nodes & chips across turns and sets flowCheckNotice without mutating graph
    const nodeCountBeforeChipClick = useFlowGraphStore.getState().nodes.length;
    const edgeCountBeforeChipClick = useFlowGraphStore.getState().edges.length;
    fireEvent.click(chipTurn3Pm);
    expect(useFlowGraphStore.getState().nodes).toHaveLength(
      nodeCountBeforeChipClick,
    );
    expect(useFlowGraphStore.getState().edges).toHaveLength(
      edgeCountBeforeChipClick,
    );
    const checkChip = screen.getByTestId('flow-canvas-check-chip');
    expect(checkChip.textContent).toContain('Same agent: PM');
    expect(checkChip.textContent).toContain('4 turns');
    expect(chipTurn3Pm.getAttribute('data-same-agent-highlight')).toBe('true');
    expect(
      within(canvas)
        .getByTestId('visual-consult-chip-turn_5_ship-pm')
        .getAttribute('data-same-agent-highlight'),
    ).toBe('true');
    expect(chipTurn3Pm.className).toContain('ring-amber-400/60');

    // 4. Selecting agent-pm shows same-agent-multi-turn-badge in flow-node-quick-bar & highlights PM chips
    fireEvent.click(within(canvas).getByTestId('node-card-agent-pm'));
    const quickBar = screen.getByTestId('flow-node-quick-bar');
    expect(
      within(quickBar).getByTestId('same-agent-multi-turn-badge').textContent,
    ).toBe('Same agent · 4 turns');
    expect(
      within(canvas)
        .getByTestId('visual-consult-chip-turn_3_impl-pm')
        .getAttribute('data-same-agent-highlight'),
    ).toBe('true');
    expect(
      within(canvas)
        .getByTestId('visual-consult-chip-turn_5_ship-pm')
        .getAttribute('data-same-agent-highlight'),
    ).toBe('true');

    // Palette sidebar shows "In 2 turns" badge for PM
    const paletteSidebar = screen.getByTestId('flow-graph-palette-sidebar');
    expect(
      within(paletteSidebar).getByTestId('palette-agent-turns-agt_starter_pm')
        .textContent,
    ).toBe('In 2 turns');

    // 5. Data wires toggle defaults to false and toggles raw broadcast wires on/off
    const dataWiresBtn = screen.getByTestId('flow-canvas-toggle-data-wires');
    expect(dataWiresBtn.getAttribute('aria-pressed')).toBe('false');
    expect(canvas.getAttribute('data-show-data-wires')).toBe('false');
    fireEvent.click(dataWiresBtn);
    expect(dataWiresBtn.getAttribute('aria-pressed')).toBe('true');
    expect(canvas.getAttribute('data-show-data-wires')).toBe('true');
    fireEvent.click(dataWiresBtn);
    expect(dataWiresBtn.getAttribute('aria-pressed')).toBe('false');

    // 6. Verify topology filtering, Macro Spine (including row-wrap), and Hide talk lines edge behavior
    const sfGraph = useFlowGraphStore.getState().toFlowGraph();
    const wrappedGraph: FlowGraph = {
      ...sfGraph,
      nodes: sfGraph.nodes.map((node) =>
        node.ui_meta?.turn_id === 'turn_5_ship'
          ? {
              ...node,
              position: { x: node.position.x - 3000, y: node.position.y + 420 },
            }
          : node,
      ),
    };
    const turnContainers = turnRoundFlowEngine.computeTurnGroupContainers(
      wrappedGraph,
    );
    const loopGroups = detectLoopExecutionGroups(
      wrappedGraph.nodes,
      wrappedGraph.edges,
    );
    const loopGroupMap = new Map(
      loopGroups.map((g) => [g.loopNodeId, g] as const),
    );
    const loopParentMap = getLoopParentMap(loopGroups);
    const internalLoopIds = new Set(
      loopGroups.flatMap((g) => g.internalEdgeIds),
    );

    const readableTopology = buildFlowCanvasTopology({
      graph: wrappedGraph,
      turnContainers,
      endTerminationTurnId: deriveEndTerminationTurnId(wrappedGraph),
      loopGroups,
      loopGroupByControllerId: loopGroupMap,
      loopParentMap,
      internalLoopEdgeIds: internalLoopIds,
      availableAgents: starterAgents,
      liveTurnPositions: new Map(),
      selectedNodeId: null,
      selectedEdgeId: null,
      highlightedAgentId: null,
      activeRound: null,
      roundTurnSet: new Set(),
      hideTalkLines: false,
      showAllDataWires: false,
      heatMode: 'none',
      registry: createDefaultPluginRegistry(),
    });

    // Cross-turn Workspace broadcast & cross-turn OutputHandoff wires are hidden in readable mode
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-ws-backend'),
    ).toBe(false);
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-arch-pm'),
    ).toBe(false);
    // Intra-turn & NextRound edges remain visible
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-brief-arch'),
    ).toBe(true);
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-review-writer'),
    ).toBe(true);
    // Macro Pipeline Spine arrows connect Start -> Turn 1 -> Turn 2 -> Gate -> Turn 3 -> Turn 4 -> (row-wrap) -> Turn 5 -> End
    const spineEdges = readableTopology.rfEdges.filter((e) =>
      e.id.startsWith('__visual_spine__'),
    );
    expect(spineEdges.length).toBeGreaterThanOrEqual(5);
    expect(
      spineEdges.some((e) => e.id.startsWith('__visual_spine__wrap__')),
    ).toBe(true);
    expect(
      readableTopology.rfEdges.some((e) => e.id === '__visual_turn_to_end__'),
    ).toBe(true);
    // Dotted consult curves appear when hideTalkLines=false and disappear when hideTalkLines=true
    const consultEdgesVisible = readableTopology.rfEdges.filter((e) =>
      e.id.startsWith('__visual_consult_edge__'),
    );
    expect(consultEdgesVisible.length).toBeGreaterThan(0);

    const hiddenTalkTopology = buildFlowCanvasTopology({
      graph: wrappedGraph,
      turnContainers,
      endTerminationTurnId: deriveEndTerminationTurnId(wrappedGraph),
      loopGroups,
      loopGroupByControllerId: loopGroupMap,
      loopParentMap,
      internalLoopEdgeIds: internalLoopIds,
      availableAgents: starterAgents,
      liveTurnPositions: new Map(),
      selectedNodeId: null,
      selectedEdgeId: null,
      highlightedAgentId: null,
      activeRound: null,
      roundTurnSet: new Set(),
      hideTalkLines: true,
      showAllDataWires: false,
      heatMode: 'none',
      registry: createDefaultPluginRegistry(),
    });
    expect(
      hiddenTalkTopology.rfEdges.some((e) =>
        e.id.startsWith('__visual_consult_edge__'),
      ),
    ).toBe(false);

    // Raw Data wires mode shows all broadcast wires again
    const rawWiresTopology = buildFlowCanvasTopology({
      graph: wrappedGraph,
      turnContainers,
      endTerminationTurnId: deriveEndTerminationTurnId(wrappedGraph),
      loopGroups,
      loopGroupByControllerId: loopGroupMap,
      loopParentMap,
      internalLoopEdgeIds: internalLoopIds,
      availableAgents: starterAgents,
      liveTurnPositions: new Map(),
      selectedNodeId: null,
      selectedEdgeId: null,
      highlightedAgentId: null,
      activeRound: null,
      roundTurnSet: new Set(),
      hideTalkLines: false,
      showAllDataWires: true,
      heatMode: 'none',
      registry: createDefaultPluginRegistry(),
    });
    expect(
      rawWiresTopology.rfEdges.some((e) => e.id === 'edge-sf-ws-backend'),
    ).toBe(true);
    expect(
      rawWiresTopology.rfEdges.some((e) => e.id === 'edge-sf-arch-pm'),
    ).toBe(true);
  });
});

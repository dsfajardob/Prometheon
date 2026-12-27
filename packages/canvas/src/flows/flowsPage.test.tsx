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
  FlowConfigFile,
  FlowGraph,
  FlowId,
  FlowNode,
  FlowSummary,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  RunDetailsResponse,
  RunHarnessCommandRequest,
  StartRunResponse,
} from '@prometheon/contracts';
import {
  FlowApiError,
  Spec002ApiError,
  createHarnessConfigApiClient,
  createSpec002ApiClient,
  instantiateFlowFromTemplate,
  createStarterAgents,
  defaultDefinitionRegistry,
  deriveEndTerminationTurnId,
  detectLoopExecutionGroups,
  findBuiltInFlowGraphTemplate,
  getLoopParentMap,
  isFlowNodeDisabled,
  listBuiltInFlowGraphTemplates,
  parseFlowConfigFile,
  parseFlowConfigFileDocument,
  scanFlowConfigExportWarnings,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useAppSettingsStore,
  useFlowGraphStore,
  useNavigationStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import {
  makeHarnessOverviewsFromDefinitions,
  makeMockAgentConfigDocument,
} from '@prometheon/domain/testing';
import type {
  FlowApiClient,
  FlowConfigFileDocumentWithWarnings,
  HarnessConfigApiClient,
  ImportFlowResult,
  RunEventHandlers,
  VersionsApiClient,
} from '@prometheon/domain';
import { createDefaultPluginRegistry } from '../registry';
import { FlowWorkbench } from '../FlowWorkbench';
import type { ReactElement } from 'react';
import { setLocale } from '@prometheon/ui';
import { FlowConfigModal } from './FlowConfigModal';
import { FlowConfirmModal } from './FlowConfirmModal';
import { FlowValidationPanel } from './FlowValidationPanel';
import { NewFlowModal } from './NewFlowModal';
import { FlowsOverviewPage } from './FlowsOverviewPage';
import { FlowGraphListView } from './FlowGraphListView';
import { FlowGraphPaletteSidebar } from './FlowGraphPaletteSidebar';
import { StepInspectorDrawer } from './StepInspectorDrawer';
import {
  FlowCanvas,
  buildFlowCanvasTopology,
  isHandleCompatibleWithDragSource,
  toReactFlowEdge,
} from '../FlowCanvas';

/**
 * The shipped team flow with the talk the canvas chips read and the flow itself no longer has
 * (it declares talk lines): Conversation edges Architect-PM in Spec and Backend-Frontend in
 * Implementation, and consult names on both developers and on Integration's Backend Dev.
 */
function withConversationsAndConsults(graph: FlowGraph): FlowGraph {
  const consulting = new Set(['agent-backend-dev', 'agent-frontend-dev', 'agent-backend-int']);
  const talk = (id: string, source: string, target: string): FlowGraph['edges'][number] => ({
    id,
    source_node: source,
    source_port: 'text',
    target_node: target,
    target_port: 'feedback',
    kind: 'Forward',
    interaction: 'Conversation',
  });
  return {
    ...graph,
    nodes: graph.nodes.map((n) =>
      consulting.has(n.id)
        ? { ...n, ui_meta: { ...n.ui_meta, consult_agent_names: ['Architect', 'PM'] } }
        : n,
    ),
    edges: [
      ...graph.edges,
      talk('edge-sf-arch-pm-spec-talk', 'agent-architect', 'agent-pm-spec'),
      talk('edge-sf-dev-talk', 'agent-backend-dev', 'agent-frontend-dev'),
    ],
  };
}

function makeCreatedParallelFlow(): FlowGraph {
  const tpl = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
  return {
    ...tpl,
    id: 'flow-parallel-fanout',
    ui_meta: {
      turns: tpl.ui_meta?.turns ?? [],
      is_template: false,
      template_badge: null,
    },
  };
}

function createMockFlowClient(
  initialFlows: readonly FlowSummary[] = [],
): FlowApiClient {
  return {
    listFlows: vi
      .fn<() => Promise<FlowSummary[]>>()
      .mockResolvedValue([...initialFlows]),
    getFlow: vi
      .fn<(id: string) => Promise<FlowGraph>>()
      .mockImplementation(() => Promise.resolve(makeCreatedParallelFlow())),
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
  readonly runHarnessCommandMock: ReturnType<
    typeof vi.fn<
      (
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ) => Promise<HarnessCommandReport>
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

  const runHarnessCommandMock = vi
    .fn<
      (
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ) => Promise<HarnessCommandReport>
    >()
    .mockImplementation(async (harnessId, req) => ({
      harness_id: harnessId,
      command: req.command,
      invoked: `${harnessId} ${req.command}`,
      exit_code: 0,
      timed_out: false,
      executed_at_utc_ms: 1_765_000_000_000,
      sections: [],
      raw: `${harnessId} ${req.command} report`,
    }));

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
      const doc = makeMockAgentConfigDocument(target);
      if (doc.config === null || doc.config === undefined) {
        throw new Error(`Agent ${agentId} has no exportable config`);
      }
      return doc.config;
    });

  const client: HarnessConfigApiClient = {
    listHarnesses: vi
      .fn<() => Promise<HarnessOverview[]>>()
      .mockResolvedValue(makeHarnessOverviewsFromDefinitions()),
    refreshHarnesses: vi
      .fn<() => Promise<HarnessOverview[]>>()
      .mockResolvedValue(makeHarnessOverviewsFromDefinitions()),
    seedDefaultAgents: seedDefaultAgentsMock,
    getAgentConfigFile: vi
      .fn<(agentId: AgentId) => Promise<AgentConfigFileDocument>>()
      .mockImplementation(async (agentId) => {
        const target = starterAgents.find((agent) => agent.id === agentId);
        if (target === undefined) {
          throw new Error(`Unknown agent ${agentId}`);
        }
        return makeMockAgentConfigDocument(target);
      }),
    runHarnessCommand: runHarnessCommandMock,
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
    runHarnessCommandMock,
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
  useFlowGraphStore.getState().loadFlow(makeCreatedParallelFlow());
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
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
    ).toContain('Standard product team');
    expect(
      within(templatesSection).getByTestId(
        'flow-template-card-tpl_nano_banana_studio',
      ).textContent,
    ).toContain('Nano Banana Asset Studio');

    // Confirmation Pop-up: Duplicate Template (Cancel aborts, Confirm duplicates)
    fireEvent.click(screen.getByTestId('flow-template-menu-tpl_software_factory'));
    fireEvent.click(
      screen.getByTestId('duplicate-flow-template-tpl_software_factory'),
    );
    const dupTplModal = screen.getByTestId('flow-confirm-modal');
    expect(dupTplModal.textContent).toContain('Duplicate template?');
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
    expect(screen.getByTestId('flows-templates-count').textContent).toBe('18');

    fireEvent.click(screen.getByTestId('flow-template-menu-tpl_software_factory'));
    fireEvent.click(
      screen.getByTestId('duplicate-flow-template-tpl_software_factory'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
      expect(screen.getByTestId('flows-templates-count').textContent).toBe('19');
    });

    // Confirmation Pop-up: Delete Template (Cancel aborts, Confirm deletes)
    fireEvent.click(screen.getByTestId('flow-template-menu-tpl_direct_cli_harness'));
    fireEvent.click(
      screen.getByTestId('delete-flow-template-tpl_direct_cli_harness'),
    );
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain(
      'Delete template?',
    );
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(screen.getByTestId('flows-templates-count').textContent).toBe('19');

    fireEvent.click(screen.getByTestId('flow-template-menu-tpl_direct_cli_harness'));
    fireEvent.click(
      screen.getByTestId('delete-flow-template-tpl_direct_cli_harness'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
      expect(
        screen.queryByTestId('flow-template-card-tpl_direct_cli_harness'),
      ).toBeNull();
      expect(screen.getByTestId('flows-templates-count').textContent).toBe('18');
    });

    // Confirmation Pop-up: Duplicate & Delete Created Flow
    fireEvent.click(screen.getByTestId('created-flow-menu-flow-parallel-fanout'));
    fireEvent.click(
      screen.getByTestId('duplicate-created-flow-flow-parallel-fanout'),
    );
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain(
      'Duplicate flow?',
    );
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(screen.getByTestId('flows-created-count').textContent).toBe('1');

    fireEvent.click(screen.getByTestId('created-flow-menu-flow-parallel-fanout'));
    fireEvent.click(
      screen.getByTestId('duplicate-created-flow-flow-parallel-fanout'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
      expect(screen.getByTestId('flows-created-count').textContent).toBe('2');
    });

    fireEvent.click(screen.getByTestId('created-flow-menu-flow-parallel-fanout'));
    fireEvent.click(
      screen.getByTestId('delete-created-flow-flow-parallel-fanout'),
    );
    expect(screen.getByTestId('delete-impact-dialog').textContent).toContain(
      'Recently Deleted',
    );
    fireEvent.click(screen.getByTestId('delete-impact-cancel'));
    expect(screen.getByTestId('flows-created-count').textContent).toBe('2');

    fireEvent.click(screen.getByTestId('created-flow-menu-flow-parallel-fanout'));
    fireEvent.click(
      screen.getByTestId('delete-created-flow-flow-parallel-fanout'),
    );
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    await waitFor(() => {
      expect(screen.queryByTestId('delete-impact-dialog')).toBeNull();
      expect(
        screen.queryByTestId('created-flow-card-flow-parallel-fanout'),
      ).toBeNull();
      expect(screen.getByTestId('flows-created-count').textContent).toBe('1');
    });

    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('1b) a delete without its confirmation shows exactly one undo, the workbench banner, which brings the flow back', async () => {
    useAppSettingsStore.setState({ settings: { confirmations: { skip: ['delete_flow'] } } });
    const flow = makeCreatedParallelFlow();
    const restoreDeletedItem = vi.fn(() => Promise.resolve(flow));
    const savedSummary: FlowSummary = { id: flow.id, name: flow.name, description: flow.description, node_count: flow.nodes.length, edge_count: flow.edges.length, updated_at_ms: 1_760_000_000_000 };
    const versionsClient: VersionsApiClient = {
      listVersions: vi.fn(), getVersion: vi.fn(), diffVersions: vi.fn(), restoreVersion: vi.fn(), listDeletedItems: vi.fn(), restoreDeletedItem, purgeDeletedItem: vi.fn(),
    };
    render(
      <FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" apiClient={createMockFlowClient([savedSummary])} harnessClient={createMockHarnessClient(createStarterAgents(1_765_000_000_000)).client} versionsClient={versionsClient} />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    // Only a flow the daemon has (saved, no unsaved edits) skips the question: Undo restores the daemon's copy.
    await screen.findByTestId('created-flow-card-flow-parallel-fanout');
    await waitFor(() => { expect(useFlowGraphStore.getState().isDirty).toBe(false); });
    fireEvent.click(screen.getByTestId('created-flow-menu-flow-parallel-fanout'));
    fireEvent.click(screen.getByTestId('delete-created-flow-flow-parallel-fanout'));
    expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
    await waitFor(() => { expect(screen.getByTestId('flows-created-count').textContent).toBe('0'); });
    expect(screen.getAllByRole('button', { name: /undo/i })).toHaveLength(1);
    fireEvent.click(screen.getByTestId('undo-action-button'));
    await waitFor(() => { expect(screen.getByTestId('flows-created-count').textContent).toBe('1'); });
    expect(restoreDeletedItem).toHaveBeenCalledWith('flow', 'flow-parallel-fanout');
    useAppSettingsStore.setState({ settings: {} });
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });

    // Instantiate Software Factory -> transitions to DedicatedFlowGraphView
    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );

    expect(screen.queryByTestId('flows-overview-page')).toBeNull();
    const graphView = screen.getByTestId('dedicated-flow-graph-view');
    expect(graphView).toBeTruthy();

    const activeState = useFlowGraphStore.getState();
    expect(activeState.name).toBe('Standard product team');
    expect(activeState.validationErrors).toHaveLength(0);
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );

    // Upper Step DAG Timeline displays Steps 1..5 with named & typed outputs (no outer TurnRound)
    const upperTimeline = screen.getByTestId('flow-upper-timeline');
    expect(upperTimeline.textContent).toContain('Step DAG');
    expect(
      within(upperTimeline).getByTestId('timeline-turn-turn_1_spec').textContent,
    ).toContain('spec · Text');
    expect(
      within(upperTimeline).getByTestId('timeline-turn-turn_2_plan').textContent,
    ).toContain('cards · Cards');
    expect(
      within(upperTimeline).getByTestId('timeline-turn-turn_3_impl').textContent,
    ).toContain('implementation · Code');
    expect(
      within(upperTimeline).getByTestId('timeline-turn-turn_4_assets').textContent,
    ).toContain('review_verdict · Verdict');
    expect(
      within(upperTimeline).getByTestId('timeline-turn-turn_5_ship').textContent,
    ).toContain('integration · Any');
    expect(
      within(upperTimeline).queryByTestId('timeline-add-round'),
    ).toBeNull();

    // The Step DAG timeline is the single step navigator: All steps + clean step names
    expect(screen.queryByTestId('flow-turns-strip')).toBeNull();
    expect(
      within(upperTimeline).getByTestId('flow-turn-filter-all').textContent,
    ).toContain('All steps');
    expect(
      within(upperTimeline).getByTestId('timeline-turn-label-turn_1_spec')
        .textContent,
    ).toContain('1 Spec');
    expect(
      within(upperTimeline).getByTestId('timeline-turn-label-turn_4_assets')
        .textContent,
    ).toContain('4 Review');

    // Start, Entry Inputs frame, End, Step Group Containers, and Agent/Loop nodes render on canvas
    const canvas = screen.getByTestId('flow-canvas');
    expect(
      within(canvas).getByTestId('flow-entry-inputs-container').textContent,
    ).toContain('Inputs');
    expect(within(canvas).getByTestId('node-card-node-start')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-node-end')).toBeTruthy();
    expect(
      within(canvas).getByTestId('turn-group-container-turn_1_spec'),
    ).toBeTruthy();
    // Spec runs PM then Architect once each; a step that declares conversation turns shows them.
    expect(
      within(canvas).queryByTestId('step-conversation-badge-turn_1_spec'),
    ).toBeNull();
    act(() => {
      useFlowGraphStore
        .getState()
        .updateFlowStep('turn_1_spec', { conversation_turns: 4 });
    });
    expect(
      within(canvas).getByTestId('step-conversation-badge-turn_1_spec')
        .textContent,
    ).toBe('Conversation · 4 turns');
    expect(
      within(canvas).getByTestId('turn-group-container-turn_3_impl'),
    ).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-input-workspace')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-pm')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-backend-dev')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-qa')).toBeTruthy();
    expect(within(canvas).getByTestId('loop-package-grid-dev-loop')).toBeTruthy();

    // Edge conversions: OutputHandoff, Conversation (dotted, no label unless selected), LoopBack
    const handoffEdge = activeState.edges.find(
      (edge) =>
        edge.kind === 'Forward' &&
        (edge.interaction === undefined ||
          edge.interaction === null ||
          edge.interaction === 'OutputHandoff'),
    );
    // The flow talks along talk lines only; a Conversation edge is drawn from a copy of a handoff.
    expect(
      activeState.edges.some((edge) => edge.interaction === 'Conversation'),
    ).toBe(false);
    const conversationEdge =
      handoffEdge === undefined
        ? undefined
        : { ...handoffEdge, id: 'inline-talk', interaction: 'Conversation' as const };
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
      expect(toReactFlowEdge(handoffEdge).style?.stroke).toBe('var(--edge-default)');
      expect(toReactFlowEdge(handoffEdge, { selected: true }).style?.stroke).toBe(
        'var(--edge-active)',
      );
      expect(
        toReactFlowEdge(handoffEdge, { isInternalLoopEdge: true }).style?.stroke,
      ).toBe('var(--edge-internal)');

      const rfTalk = toReactFlowEdge(conversationEdge);
      expect(rfTalk.label).toBeUndefined();
      expect(rfTalk.style?.stroke).toBe('var(--status-accent)');
      expect(rfTalk.style?.strokeDasharray).toBe('3 4');
      expect(toReactFlowEdge(conversationEdge, { selected: true }).label).toBe(
        'Talk',
      );

      const rfLoopBack = toReactFlowEdge(loopBackEdge);
      expect(rfLoopBack.animated).toBe(false);
      expect(rfLoopBack.label).toBeUndefined();
      expect(rfLoopBack.style?.stroke).toBe('var(--status-warning)');
      expect(rfLoopBack.style?.strokeDasharray).toBe('5 4');
      expect(toReactFlowEdge(loopBackEdge, { selected: true }).label).toBe(
        'LoopBack',
      );
    }

    // Toggle Hide talk lines (HUD View menu)
    fireEvent.click(screen.getByTestId('flow-canvas-view-menu'));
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
      .nodes.find(
        (node) =>
          'Agent' in node.kind &&
          node.kind.Agent.agent_id === 'agt_starter_researcher',
      );
    expect(droppedResearcher).toBeDefined();
    expect(droppedResearcher?.ui_meta?.turn_id).toBe('turn_1_spec');

    // Open Config JSON modal (toolbar overflow menu)
    fireEvent.click(screen.getByTestId('toolbar-more-actions'));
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });

    // Click + New Flow -> transitions to DedicatedFlowGraphView
    fireEvent.click(screen.getByTestId('flows-create-new'));
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    const blankState = useFlowGraphStore.getState();
    expect(blankState.name).toBe('Untitled Flow');
    expect(blankState.nodes).toHaveLength(3);
    expect(blankState.flowUiMeta?.turns).toHaveLength(1);

    // Add a personalized step via the timeline + Step, then name it in the step inspector it opens
    fireEvent.click(screen.getByTestId('timeline-add-turn'));
    const addedStepTitleInput = within(
      screen.getByTestId('step-inspector-drawer'),
    ).getByTestId('step-inspector-title-input');
    fireEvent.change(addedStepTitleInput, {
      target: { value: '3 Review Gate' },
    });
    fireEvent.blur(addedStepTitleInput);

    const turnsAfterAdd = useFlowGraphStore.getState().flowUiMeta?.turns ?? [];
    expect(turnsAfterAdd).toHaveLength(2);
    const customTurn = turnsAfterAdd.find(
      (turn) => turn.title === '3 Review Gate',
    );
    expect(customTurn).toBeDefined();
    if (customTurn !== undefined) {
      expect(
        screen.getByTestId(`timeline-turn-label-${customTurn.id}`).textContent,
      ).toContain('3 Review Gate');
    }

    // Add another step via upper timeline + Step button
    fireEvent.click(screen.getByTestId('timeline-add-turn'));
    expect(useFlowGraphStore.getState().flowUiMeta?.turns).toHaveLength(3);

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

    // Edge Mode includes Output, Talk line (Conversation), and LoopBack (for inner-step loops)
    fireEvent.click(screen.getByTestId('edge-mode-conversation'));
    expect(
      screen.getByTestId('flow-canvas').getAttribute('data-edge-interaction'),
    ).toBe('Conversation');
    expect(
      screen.getByTestId('edge-mode-conversation').getAttribute('aria-pressed'),
    ).toBe('true');

    fireEvent.click(screen.getByTestId('edge-mode-loopback'));
    expect(
      screen.getByTestId('flow-canvas').getAttribute('data-edge-mode'),
    ).toBe('LoopBack');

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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });
    expect(mockHarness.seedDefaultAgentsMock).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId('nav-item-agents'));

    const agentsPage = screen.getByTestId('page-agents');
    expect(
      within(agentsPage).getByTestId('agents-count-badge').textContent,
    ).toBe('26 agents');

    // 6 raw CLI harnesses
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
    expect(
      within(agentsPage).getByTestId('agent-card-agt_cli_hermes').textContent,
    ).toContain('Hermes');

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

    // Artist renders with Asset output badge and no asset_generation pill when no harness declares it
    expect(
      within(agentsPage).getByTestId('agent-output-badge-agt_starter_artist')
        .textContent,
    ).toBe('Asset');
    expect(
      within(agentsPage).queryByTestId(
        'agent-asset-generation-badge-agt_starter_artist',
      ),
    ).toBeNull();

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

    await waitFor(() => {
      expect(screen.getByTestId('harness-cmd-info-/status').textContent).toContain(
        'Inspect active Antigravity workspace',
      );
    });
    expect(screen.queryByTestId('harness-cmd-/status')).toBeNull();

    fireEvent.click(screen.getByTestId('harness-cmd-/usage'));
    await waitFor(() => {
      expect(mockHarness.runHarnessCommandMock).toHaveBeenCalledWith(
        'Antigravity',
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });

    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    // Verify enhanced toReactFlowEdge routing, interactionWidth, and selected state
    const activeEdges = useFlowGraphStore.getState().edges;
    const handoffEdge = activeEdges.find(
      (edge) =>
        edge.kind === 'Forward' &&
        (edge.interaction === undefined ||
          edge.interaction === null ||
          edge.interaction === 'OutputHandoff'),
    );
    // The flow talks along talk lines only; a Conversation edge is drawn from a copy of a handoff.
    const talkEdge =
      handoffEdge === undefined
        ? undefined
        : { ...handoffEdge, id: 'inline-talk', interaction: 'Conversation' as const };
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

    // Heat overlay selector (HUD View menu) updates data-heat-mode
    const canvas = screen.getByTestId('flow-canvas');
    expect(canvas.getAttribute('data-heat-mode')).toBe('none');
    fireEvent.click(screen.getByTestId('flow-canvas-view-menu'));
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

    // Select node on canvas -> inspector drawer opens with "Add connected agent" and no floating quick-bar
    const countBeforeQuickConnect = useFlowGraphStore.getState().nodes.length;
    const edgesBeforeQuickConnect = useFlowGraphStore.getState().edges.length;
    fireEvent.click(screen.getByTestId('node-card-agent-pm'));
    const drawer = screen.getByTestId('lazy-inspector-host');
    expect(screen.queryByTestId('flow-node-quick-bar')).toBeNull();
    fireEvent.click(
      within(drawer).getByRole('button', { name: 'Add connected agent' }),
    );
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

  it('6) shows step count on All steps, clean step pill labels, interactive Step Output & Conversation editor with Undo, and Start/End initial-step focus without opening inspector (1440x900)', async () => {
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });

    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    // 1. All steps badge shows 5 steps, and timeline steps show clean step names
    expect(screen.getByTestId('flow-turn-filter-all-count').textContent).toBe(
      '5',
    );
    expect(
      screen.getByTestId('timeline-turn-label-turn_1_spec').textContent,
    ).toBe('1 Spec');
    expect(
      screen.getByTestId('timeline-turn-label-turn_4_assets').textContent,
    ).toBe('4 Review');

    // 2. Interactive Step Output Popover on Step 1 ("Out: spec · Text") renames output, changes type & conversation turns, and supports 1-click Undo
    const canvas = screen.getByTestId('flow-canvas');
    const step1OutTrigger = within(canvas).getByTestId(
      'step-output-trigger-turn_1_spec',
    );
    expect(step1OutTrigger.textContent).toContain('Out:');
    expect(step1OutTrigger.textContent).toContain('spec · Text');

    fireEvent.click(step1OutTrigger);
    const step1Popover = within(canvas).getByTestId(
      'step-output-popover-turn_1_spec',
    );
    const outNameInput = within(step1Popover).getByTestId(
      'step-output-name-input-turn_1_spec',
    );
    fireEvent.change(outNameInput, { target: { value: 'product_spec' } });
    fireEvent.blur(outNameInput);
    fireEvent.click(
      within(step1Popover).getByTestId('step-output-kind-turn_1_spec-Data'),
    );
    const convTurnsInput = within(step1Popover).getByTestId(
      'step-conversation-turns-input-turn_1_spec',
    );
    fireEvent.change(convTurnsInput, { target: { value: '6' } });

    const updatedStep1 = useFlowGraphStore
      .getState()
      .flowUiMeta?.turns.find((t) => t.id === 'turn_1_spec');
    expect(updatedStep1?.output_name).toBe('product_spec');
    expect(updatedStep1?.output_kind).toBe('Data');
    expect(updatedStep1?.conversation_turns).toBe(6);

    // Consumer PM card in Step 2 immediately reflects renamed Step 1 output "product_spec · Data"!
    expect(
      within(canvas).getByTestId('node-data-in-source-agent-pm-agent-architect')
        .textContent,
    ).toContain('product_spec · Data');
    expect(
      within(canvas).getByTestId('step-conversation-badge-turn_1_spec')
        .textContent,
    ).toBe('Conversation · 6 turns');

    // Undo restores conversation_turns -> output_kind -> output_name
    fireEvent.click(screen.getByTestId('flow-canvas-undo'));
    fireEvent.click(screen.getByTestId('flow-canvas-undo'));
    fireEvent.click(screen.getByTestId('flow-canvas-undo'));
    expect(
      within(canvas).getByTestId('node-data-in-source-agent-pm-agent-architect')
        .textContent,
    ).toContain('spec · Text');

    // 3. Clicking Start or End focuses the initial step without opening node-inspector-drawer
    fireEvent.click(screen.getByTestId('node-card-node-start'));
    expect(screen.queryByTestId('node-inspector-drawer')).toBeNull();
    expect(screen.queryByTestId('lazy-inspector-host')).toBeNull();
    expect(useFlowGraphStore.getState().selectedNodeId).toBeNull();
    expect(
      screen
        .getByTestId('timeline-turn-turn_1_spec')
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
        .getByTestId('timeline-turn-turn_1_spec')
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });

    // Export JSON directly from a template card in FlowsOverviewPage
    fireEvent.click(screen.getByTestId('flow-template-menu-tpl_software_factory'));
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
          overrides: { main_prompt: 'Audit module boundaries.' },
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
          overrides: {
            main_prompt: 'Verify architecture and emit verdict.',
          },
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
              overrides: {
                main_prompt: 'Use sk-ant-api03-secret12345 to authenticate.',
              },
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
    expect(secretErrorBanner.textContent).toContain('sk-*');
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
    fireEvent.click(screen.getByTestId('toolbar-more-actions'));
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
    fireEvent.click(
      screen.getByTestId('created-flow-menu-flw_custom_review_factory'),
    );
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

  /** The workbench on the production path: the harness client imports with a report. */
  function renderImportingWorkbench(quarantine: ImportFlowResult['quarantine']) {
    const mockHarness = createMockHarnessClient(createStarterAgents(1_765_000_000_000));
    const importWithReport = vi.fn((config: FlowConfigFile, asTemplate?: boolean): Promise<ImportFlowResult> =>
      Promise.resolve({ flow: turnRoundFlowEngine.compileConfigToGraph({ ...config, is_template: asTemplate ?? config.is_template }), quarantine }));
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" apiClient={createMockFlowClient()} harnessClient={{ ...mockHarness.client, importFlowConfigWithReport: importWithReport }} />);
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    return { importWithReport, importFlowConfig: mockHarness.importFlowConfigMock };
  }
  const submitImport = (config: FlowConfigFile): void => {
    fireEvent.click(screen.getByTestId('flows-import-json-button'));
    const importModal = screen.getByTestId('flow-import-json-modal');
    fireEvent.change(within(importModal).getByTestId('flow-import-json-textarea'), { target: { value: JSON.stringify(config) } });
    fireEvent.click(within(importModal).getByTestId('flow-import-submit'));
  };

  it('8b) a flow imported on the Flows page reaches the daemon once', async () => {
    const mocks = renderImportingWorkbench(undefined);
    submitImport(turnRoundFlowEngine.extractConfigFile({ ...makeCreatedParallelFlow(), id: 'flw_imported_once' }));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-import-json-modal')).toBeNull();
    });
    expect(mocks.importWithReport.mock.calls.length + mocks.importFlowConfig.mock.calls.length).toBe(1);
    // The page's own import with a report, the one that also lists code nodes for review.
    expect(mocks.importWithReport).toHaveBeenCalledTimes(1);
    expect(useFlowGraphStore.getState().flowId).toBe('flw_imported_once');
  });

  it('8c) a flow held for review is in Created flows at once, opened or not', async () => {
    const config = turnRoundFlowEngine.extractConfigFile({ ...makeCreatedParallelFlow(), id: 'flw_held_for_review' });
    const quarantine = { unreviewed_code_node_ids: [config.agents[0]?.node_id ?? 'agent-1'], requested_brain_write_node_ids: [], required_env_names: [], unresolved_agent_names: [] };
    renderImportingWorkbench(quarantine);
    submitImport(config);
    await screen.findByTestId('flow-import-quarantine-checklist');
    expect(screen.getByTestId('created-flow-card-flw_held_for_review')).toBeTruthy();
    // Closing the review keeps it listed; "Review in Flow" opens it.
    fireEvent.click(screen.getByTestId('quarantine-review-in-flow'));
    await waitFor(() => { expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy(); });
    expect(useFlowGraphStore.getState().flowId).toBe('flw_held_for_review');
  });

  it('8d) agents a template makes on the daemon join the roster at once', async () => {
    const starters = createStarterAgents(1_765_000_000_000);
    const first = starters[0];
    if (first === undefined) throw new Error('no starter agent');
    const made: AgentProfile = { ...first, id: 'agt_made_by_template', name: 'Made by template' };
    let roster: AgentProfile[] = [...starters];
    const listAgents = vi.fn((): Promise<AgentProfile[]> => Promise.resolve(roster));
    const mockHarness = createMockHarnessClient(starters);
    const instantiateFlowTemplate = vi.fn((id: string) => {
      roster = [...starters, made];
      const source = findBuiltInFlowGraphTemplate(id);
      return Promise.resolve({ flow: instantiateFlowFromTemplate(source), created_agents: [made], reused_agent_ids: [] });
    });
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" apiClient={createMockFlowClient()} spec002Client={{ ...createSpec002ApiClient('http://127.0.0.1:1'), listAgents }}
      harnessClient={{ ...mockHarness.client, instantiateFlowTemplate }} />);
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => { expect(useAgentRosterStore.getState().agents.length).toBeGreaterThan(0); });
    fireEvent.click(screen.getByTestId('flows-open-new-flow-modal'));
    fireEvent.click(within(screen.getByTestId('new-flow-modal')).getByTestId('new-flow-template-use-tpl_small_fix'));
    await waitFor(() => { expect(useAgentRosterStore.getState().agents.map((a) => a.id)).toContain('agt_made_by_template'); });
    expect(instantiateFlowTemplate).toHaveBeenCalledTimes(1);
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });

    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();
    act(() => {
      const store = useFlowGraphStore.getState();
      store.loadFlow(withConversationsAndConsults(store.toFlowGraph()));
    });

    const canvas = screen.getByTestId('flow-canvas');

    // 1. Visual ⇄ ▷ Router renders inside dev-loop and clicking it selects dev-loop
    const devRouter = within(canvas).getByTestId('visual-loop-router-dev-loop');
    expect(devRouter.textContent).toContain('⇄ ▷ Router');
    fireEvent.click(devRouter);
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('dev-loop');
    act(() => {
      useFlowGraphStore.getState().selectNode(null);
    });

    // 2. On-card "Can talk" footers render compact counts when paired with Data inputs (leaving names to the popover)
    expect(
      within(canvas).queryByTestId('visual-consult-chip-turn_1_spec-backend-dev'),
    ).toBeNull();
    expect(
      within(canvas).getByTestId('node-can-talk-trigger-agent-architect')
        .textContent,
    ).toBe('Talks to 1');
    expect(
      within(canvas).getByTestId('node-can-talk-trigger-agent-pm-spec')
        .textContent,
    ).toBe('Talks to 1');
    expect(
      within(canvas).getByTestId('node-can-talk-trigger-agent-backend-dev')
        .textContent,
    ).toBe('Talks to 3');
    expect(
      within(canvas).getByTestId('node-can-talk-trigger-agent-backend-int')
        .textContent,
    ).toBe('Talks to 2');

    const srConsultsTurn3 = within(canvas).getByTestId(
      'turn-group-consults-turn_3_impl',
    );
    expect(srConsultsTurn3.className).toContain('sr-only');
    expect(srConsultsTurn3.textContent).toContain('Architect');

    // 3. Selecting agent-pm opens inspector with "Same agent · 4 turns" badge and no floating quick-bar
    fireEvent.click(within(canvas).getByTestId('node-card-agent-pm'));
    const pmDrawer = screen.getByTestId('lazy-inspector-host');
    expect(screen.queryByTestId('flow-node-quick-bar')).toBeNull();
    expect(
      within(pmDrawer).getByTestId('same-agent-multi-turn-badge').textContent,
    ).toBe('Same agent · 4 turns');

    // 4. On a card with consult partners and no data inputs (non-compact), clicking a partner pill highlights same-agent pills and sets flowCheckNotice without mutating graph
    // Integration's Backend Dev takes the review's data directly and through its loop: both go.
    act(() => {
      useFlowGraphStore.getState().selectNode(null);
      useFlowGraphStore
        .getState()
        .toggleWirelessDataLink('agent-review-gate', 'agent-backend-int');
      useFlowGraphStore
        .getState()
        .toggleWirelessDataLink('agent-review-gate', 'int-loop');
    });
    const chipWriterPm = within(canvas).getByTestId(
      'node-can-talk-partner-agent-backend-int-pm',
    );
    const nodeCountBeforeChipClick = useFlowGraphStore.getState().nodes.length;
    const edgeCountBeforeChipClick = useFlowGraphStore.getState().edges.length;
    fireEvent.click(chipWriterPm);
    expect(useFlowGraphStore.getState().nodes).toHaveLength(
      nodeCountBeforeChipClick,
    );
    expect(useFlowGraphStore.getState().edges).toHaveLength(
      edgeCountBeforeChipClick,
    );
    const checkChip = screen.getByTestId('flow-canvas-check-chip');
    expect(checkChip.textContent).toContain('Same agent: PM');
    expect(checkChip.textContent).toContain('4 turns');
    expect(chipWriterPm.getAttribute('data-same-agent-highlight')).toBe('true');
    // Restore Integration Backend Dev's data links before remaining assertions
    fireEvent.click(screen.getByTestId('flow-canvas-undo'));
    fireEvent.click(screen.getByTestId('flow-canvas-undo'));

    // 1-click On-Card "Can talk" Popover checklist edits consult_agent_names and supports Undo
    fireEvent.click(
      within(canvas).getByTestId('node-can-talk-trigger-agent-pm-spec'),
    );
    const consultPopover = within(canvas).getByTestId(
      'node-can-talk-popover-agent-pm-spec',
    );
    expect(consultPopover.textContent).toContain('Can talk to');
    fireEvent.click(
      within(consultPopover).getByTestId(
        'node-can-talk-option-agent-pm-spec-qa',
      ),
    );
    expect(
      within(canvas).getByTestId('node-can-talk-trigger-agent-pm-spec')
        .textContent,
    ).toBe('Talks to 2');
    fireEvent.click(screen.getByTestId('flow-canvas-undo'));
    expect(
      within(canvas).getByTestId('node-can-talk-trigger-agent-pm-spec')
        .textContent,
    ).toBe('Talks to 1');

    // Palette sidebar shows "In 2 steps" badge for PM
    const paletteSidebar = screen.getByTestId('flow-graph-palette-sidebar');
    expect(
      within(paletteSidebar).getByTestId('palette-agent-turns-agt_starter_pm')
        .textContent,
    ).toBe('In 2 steps');

    // Step-Output-Aware Wireless Data Portals:
    // - Entry Inputs frame contains Workspace ("Feeds 1") and Product Brief
    // - Cards with both Data inputs & Can talk show compact "⇥ N" counts; cards with only Data inputs (PM) show names directly
    expect(
      within(canvas).getByTestId('flow-entry-inputs-container').textContent,
    ).toContain('2 sources');
    const workspaceFeedsBar = within(canvas).getByTestId(
      'node-data-feeds-bar-input-workspace',
    );
    expect(workspaceFeedsBar.textContent).toContain('Feeds 1');
    // The workspace goes to the PM, who writes the specification first.
    expect(workspaceFeedsBar.textContent).toContain('PM');
    expect(
      within(canvas).getByTestId('node-data-feeds-trigger-input-workspace'),
    ).toBeTruthy();

    expect(
      within(canvas).getByTestId('node-data-in-trigger-agent-pm-spec')
        .textContent,
    ).toBe('⇥ 2');
    // The Architect takes only the brief from outside Spec; the PM's text reaches it within Spec.
    expect(
      within(canvas).getByTestId('node-data-in-trigger-agent-architect')
        .textContent,
    ).toBe('⇥ 1');
    expect(
      within(canvas).getByTestId('node-data-in-trigger-agent-backend-dev')
        .textContent,
    ).toBe('⇥ 1');
    expect(
      within(canvas).getByTestId('node-data-in-trigger-agent-frontend-dev')
        .textContent,
    ).toBe('⇥ 1');
    expect(
      within(canvas).getByTestId('node-data-in-trigger-agent-backend-int')
        .textContent,
    ).toBe('⇥ 1');

    // Close inspector so PM has only Data inputs footer (non-compact) and shows "spec · Text" directly
    act(() => {
      useFlowGraphStore.getState().selectNode(null);
    });
    expect(
      within(canvas).getByTestId('node-data-in-source-agent-pm-agent-architect')
        .textContent,
    ).toBe('spec · Text');
    expect(
      within(canvas).queryByTestId(
        'node-data-in-source-agent-pm-agent-pm-spec',
      ),
    ).toBeNull();

    // Clicking an inbound wireless Step output pill focuses the upstream producer node and shows explicit provenance notice
    fireEvent.click(
      within(canvas).getByTestId(
        'node-data-in-source-agent-pm-agent-architect',
      ),
    );
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('agent-architect');
    expect(screen.getByTestId('flow-canvas-check-chip').textContent).toContain(
      'Data input: spec (Text) → PM',
    );

    // Clear selection so PM stays non-compact while testing the 1-click Data Inputs Popover
    act(() => {
      useFlowGraphStore.getState().selectNode(null);
    });
    fireEvent.click(
      within(canvas).getByTestId('node-data-in-trigger-agent-pm'),
    );
    const dataInPopover = within(canvas).getByTestId(
      'node-data-in-popover-agent-pm',
    );
    expect(dataInPopover.textContent).toContain('Data inputs');
    fireEvent.click(
      within(dataInPopover).getByTestId(
        'node-data-in-option-agent-pm-input-workspace',
      ),
    );
    // Once a card has more than one data input it collapses to the count ("⇥ 2") rather than truncating names
    expect(
      within(canvas).getByTestId('node-data-in-trigger-agent-pm').textContent,
    ).toBe('⇥ 2');
    expect(
      within(canvas).queryByTestId(
        'node-data-in-source-agent-pm-input-workspace',
      ),
    ).toBeNull();
    expect(
      within(canvas).getByTestId('node-data-feeds-bar-input-workspace')
        .textContent,
    ).toContain('Feeds 2');
    fireEvent.click(screen.getByTestId('flow-canvas-undo'));
    expect(
      within(canvas).getByTestId('node-data-in-source-agent-pm-agent-architect')
        .textContent,
    ).toBe('spec · Text');
    expect(
      within(canvas).getByTestId('node-data-feeds-bar-input-workspace')
        .textContent,
    ).toContain('Feeds 1');

    // 5. Obsolete "Data wires" HUD toggle button is removed
    expect(
      screen.queryByTestId('flow-canvas-toggle-data-wires'),
    ).toBeNull();

    // 6. Verify topology filtering, Step-to-Step DAG Spine (including Entry Inputs + row-wrap), and named Step output pills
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
      heatMode: 'none',
      registry: createDefaultPluginRegistry(),
    });

    // Cross-step OutputHandoff & Entry-Input->Step edges are represented wirelessly in readable mode
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-ws-input-pm-spec'),
    ).toBe(false);
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-spec-to-pm'),
    ).toBe(false);
    // Inner-loop edges remain visible inside dev-loop
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-backend-breaker'),
    ).toBe(true);
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-frontend-breaker'),
    ).toBe(true);
    expect(
      readableTopology.rfEdges.some((e) => e.id === 'edge-sf-qa-loopback'),
    ).toBe(true);
    // Macro Step-DAG Spine arrows connect Start -> Inputs -> Step 1 -> Step 2 -> Step 3 -> (row-wrap) -> Step 4 -> Step 5 -> End
    const spineEdges = readableTopology.rfEdges.filter((e) =>
      e.id.startsWith('__visual_spine__'),
    );
    expect(spineEdges.length).toBeGreaterThanOrEqual(6);
    expect(
      spineEdges.some((e) => e.target === '__visual_inputs_group__'),
    ).toBe(true);
    expect(
      spineEdges.some((e) => e.id.startsWith('__visual_spine__wrap__')),
    ).toBe(true);
    expect(
      readableTopology.rfEdges.some((e) => e.id === '__visual_turn_to_end__'),
    ).toBe(true);
    // Step-to-Step macro spine arrows carry compact output-kind labels (full name stays in the step's Out footer)
    const spinePayloadLabels = spineEdges
      .map((e) => e.label)
      .filter((label): label is string => typeof label === 'string');
    expect(spinePayloadLabels).toContain('Text');
    expect(spinePayloadLabels).toContain('Cards');
    expect(spinePayloadLabels).toContain('Code');
    expect(spinePayloadLabels).toContain('Verdict');
    // Readable topology emits zero synthetic hover/consult curves and hides raw Conversation wires (represented cleanly by On-Card "Can talk" chips)
    expect(
      readableTopology.rfEdges.some(
        (e) =>
          e.id.startsWith('__visual_consult') ||
          e.data?.interaction === 'Conversation',
      ),
    ).toBe(false);

    const selectedAgentTopology = buildFlowCanvasTopology({
      graph: wrappedGraph,
      turnContainers,
      endTerminationTurnId: deriveEndTerminationTurnId(wrappedGraph),
      loopGroups,
      loopGroupByControllerId: loopGroupMap,
      loopParentMap,
      internalLoopEdgeIds: internalLoopIds,
      availableAgents: starterAgents,
      liveTurnPositions: new Map(),
      selectedNodeId: 'agent-architect',
      selectedEdgeId: null,
      highlightedAgentId: 'agt_starter_architect',
      activeRound: null,
      roundTurnSet: new Set(),
      hideTalkLines: false,
      heatMode: 'none',
      registry: createDefaultPluginRegistry(),
    });
    expect(
      selectedAgentTopology.rfEdges.some(
        (e) =>
          e.id.startsWith('__visual_consult') ||
          e.data?.interaction === 'Conversation',
      ),
    ).toBe(false);

    // Executing edge telemetry class attaches cleanly when source/target node is Running
    const executingTopology = buildFlowCanvasTopology({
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
      runningNodeIds: new Set(['agent-backend-dev']),
      selectedEdgeId: null,
      highlightedAgentId: null,
      activeRound: null,
      roundTurnSet: new Set(),
      hideTalkLines: false,
      heatMode: 'none',
      registry: createDefaultPluginRegistry(),
    });
    const wsEdge = executingTopology.rfEdges.find(
      (e) => e.id === 'edge-sf-backend-breaker',
    );
    expect(wsEdge?.className).toContain('prometheon-edge-executing');
  });

  it('10) supports HUD zoom/undo/theme controls, Quick Add core nodes & keyboard nav, node duplication, focus-guarded shortcuts, empty onboarding, and safe multi-node deletion confirmation', async () => {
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });

    fireEvent.click(screen.getByTestId('flows-create-new'));
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    // HUD controls: theme toggle (app sidebar), zoom-reset, undo
    expect(screen.getByTestId('theme-toggle')).toBeTruthy();
    const zoomResetBtn = screen.getByTestId('flow-canvas-zoom-reset');
    expect(zoomResetBtn.textContent).toMatch(/^\d+%$/);
    fireEvent.click(zoomResetBtn);
    expect(zoomResetBtn.textContent).toBe('100%');

    const undoBtn = screen.getByTestId('flow-canvas-undo');
    expect(undoBtn.hasAttribute('disabled')).toBe(true);

    // Live drag-time port compatibility helper checks
    const nodesForCompat = useFlowGraphStore.getState().nodes;
    // Delete initial working input node -> triggers empty onboarding state!
    const initialWorking = nodesForCompat.find(
      (n) => !('Start' in n.kind) && !('End' in n.kind),
    );
    expect(initialWorking).toBeDefined();
    if (initialWorking !== undefined) {
      fireEvent.click(screen.getByTestId(`node-card-${initialWorking.id}`));
      expect(screen.queryByTestId('flow-node-quick-bar')).toBeNull();
      fireEvent.click(screen.getByTestId('inspector-delete-node'));
    }

    expect(screen.getByTestId('flow-canvas-empty-onboarding')).toBeTruthy();
    expect(undoBtn.hasAttribute('disabled')).toBe(false);

    // Undo restores the deleted node and dismisses empty onboarding
    fireEvent.click(undoBtn);
    expect(screen.queryByTestId('flow-canvas-empty-onboarding')).toBeNull();

    // Quick Add command menu includes Core Nodes (Input, Agent, Loop) + keyboard ArrowDown + Enter
    fireEvent.keyDown(window, { key: '/' });
    const quickPopover = screen.getByTestId('flow-canvas-quick-add-popover');
    expect(within(quickPopover).getByTestId('quick-add-node-input')).toBeTruthy();
    expect(within(quickPopover).getByTestId('quick-add-node-agent')).toBeTruthy();
    expect(within(quickPopover).getByTestId('quick-add-node-loop')).toBeTruthy();

    const searchInput = screen.getByTestId('flow-quick-add-search');
    // ArrowDown moves from Input (0) -> Agent (1), Enter inserts Agent node
    fireEvent.keyDown(searchInput, { key: 'ArrowDown' });
    fireEvent.keyDown(searchInput, { key: 'Enter' });
    expect(screen.queryByTestId('flow-canvas-quick-add-popover')).toBeNull();

    const selectedAgentId = useFlowGraphStore.getState().selectedNodeId;
    expect(selectedAgentId).not.toBeNull();

    // Duplicate node via inspector header button (floating quick-bar stays hidden while inspector is open)
    const countBeforeDup = useFlowGraphStore.getState().nodes.length;
    expect(screen.queryByTestId('flow-node-quick-bar')).toBeNull();
    fireEvent.click(screen.getByTestId('inspector-duplicate-node'));
    expect(useFlowGraphStore.getState().nodes).toHaveLength(countBeforeDup + 1);

    // Focus guard: pressing Backspace or '/' inside flow name input NEVER deletes selected node or opens Quick Add
    const countBeforeInputKeys = useFlowGraphStore.getState().nodes.length;
    const flowNameInput = screen.getByTestId('toolbar-flow-name');
    flowNameInput.focus();
    fireEvent.keyDown(flowNameInput, { key: 'Backspace' });
    fireEvent.keyDown(flowNameInput, { key: '/' });
    expect(useFlowGraphStore.getState().nodes).toHaveLength(
      countBeforeInputKeys,
    );
    expect(screen.queryByTestId('flow-canvas-quick-add-popover')).toBeNull();
    flowNameInput.blur();

    // Port compatibility checks: self-loop false, End node false, Text -> Prompt true, Text -> Workspace false
    const allNodes = useFlowGraphStore.getState().nodes;
    const harnessNodes = allNodes.filter(
      (n) => 'Agent' in n.kind || 'Harness' in n.kind,
    );
    const firstHarness = harnessNodes[0];
    const secondHarness = harnessNodes[1];
    expect(firstHarness).toBeDefined();
    expect(secondHarness).toBeDefined();
    if (firstHarness !== undefined && secondHarness !== undefined) {
      expect(
        isHandleCompatibleWithDragSource({
          nodes: allNodes,
          originNodeId: firstHarness.id,
          originPortId: 'text',
          originHandleType: 'source',
          candidateNodeId: firstHarness.id,
          candidatePortId: 'prompt',
          candidateHandleType: 'target',
          edgeMode: 'Forward',
        }),
      ).toBe(false);
      expect(
        isHandleCompatibleWithDragSource({
          nodes: allNodes,
          originNodeId: firstHarness.id,
          originPortId: 'text',
          originHandleType: 'source',
          candidateNodeId: secondHarness.id,
          candidatePortId: 'prompt',
          candidateHandleType: 'target',
          edgeMode: 'Forward',
        }),
      ).toBe(true);
      expect(
        isHandleCompatibleWithDragSource({
          nodes: allNodes,
          originNodeId: firstHarness.id,
          originPortId: 'text',
          originHandleType: 'source',
          candidateNodeId: secondHarness.id,
          candidatePortId: 'workspace',
          candidateHandleType: 'target',
          edgeMode: 'Forward',
        }),
      ).toBe(false);
      expect(
        isHandleCompatibleWithDragSource({
          nodes: allNodes,
          originNodeId: firstHarness.id,
          originPortId: 'text',
          originHandleType: 'source',
          candidateNodeId: 'node-end',
          candidatePortId: 'in',
          candidateHandleType: 'target',
          edgeMode: 'Forward',
        }),
      ).toBe(false);

      // Multi-select 2 working nodes via Shift+Click and press Delete -> prompts flow-multi-delete-confirm AlertDialog
      fireEvent.click(screen.getByTestId(`node-card-${firstHarness.id}`));
      fireEvent.click(screen.getByTestId(`node-card-${secondHarness.id}`), {
        shiftKey: true,
      });
      const countBeforeMultiDelete = useFlowGraphStore.getState().nodes.length;
      fireEvent.keyDown(window, { key: 'Delete' });
      expect(screen.getByTestId('flow-multi-delete-confirm')).toBeTruthy();
      expect(useFlowGraphStore.getState().nodes).toHaveLength(
        countBeforeMultiDelete,
      );

      // Confirm multi-delete removes both selected nodes
      fireEvent.click(screen.getByTestId('flow-multi-delete-accept'));
      expect(screen.queryByTestId('flow-multi-delete-confirm')).toBeNull();
      expect(useFlowGraphStore.getState().nodes).toHaveLength(
        countBeforeMultiDelete - 2,
      );
    }

    // Escape closes Step Output popover cleanly
    fireEvent.click(screen.getByTestId('step-output-trigger-turn_1_spec'));
    expect(screen.getByTestId('step-output-popover-turn_1_spec')).toBeTruthy();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('step-output-popover-turn_1_spec')).toBeNull();
  });

  it('11) opens StepInspectorDrawer on clicking a Step, edits step output & conversation turns, and transitions between Step and Agent/Loop side panels', async () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockFlow = createMockFlowClient();
    const freshTemplates = listBuiltInFlowGraphTemplates('/tmp/prometheon-repo');
    const listTemplatesMock = vi
      .fn<() => Promise<FlowGraph[]>>()
      .mockResolvedValue([...freshTemplates]);
    const mockHarness = createMockHarnessClient(starterAgents);
    const customHarnessClient: HarnessConfigApiClient = {
      ...mockHarness.client,
      listFlowGraphTemplates: listTemplatesMock,
    };

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockFlow}
        harnessClient={customHarnessClient}
      />,
    );

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(listTemplatesMock).toHaveBeenCalled();
    });

    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();

    expect(useFlowGraphStore.getState().flowUiMeta?.rounds ?? []).toHaveLength(0);
    expect(
      useFlowGraphStore.getState().flowUiMeta?.turns[0]?.output_name,
    ).toBe('spec');

    const canvas = screen.getByTestId('flow-canvas');

    // 1. Clicking Step 1 header opens the right-hand Step Side Panel (StepInspectorDrawer)
    fireEvent.click(within(canvas).getByTestId('turn-group-subtitle-turn_1_spec'));
    const stepDrawer = screen.getByTestId('step-inspector-drawer');
    expect(stepDrawer.textContent).toContain('1 Spec');
    expect(stepDrawer.textContent).toContain('Workspace · Workspace');
    expect(stepDrawer.textContent).toContain('Product Brief · Text');

    // 2. Edit final step output name & conversation turns in StepInspectorDrawer
    const outputNameInput = within(stepDrawer).getByTestId(
      'step-inspector-output-name',
    );
    fireEvent.change(outputNameInput, { target: { value: 'product_spec' } });
    fireEvent.blur(outputNameInput);
    expect(
      within(canvas).getByTestId('step-output-trigger-turn_1_spec').textContent,
    ).toContain('product_spec · Text');

    // Spec runs each agent once: switching it to a conversation starts at four turns.
    expect(
      within(stepDrawer).queryByTestId('step-inspector-conversation-turns'),
    ).toBeNull();
    fireEvent.click(within(stepDrawer).getByTestId('step-inspector-mode-conversation'));
    expect(
      useFlowGraphStore.getState().flowUiMeta?.turns[0]?.conversation_turns,
    ).toBe(4);
    const convTurnsInput = within(stepDrawer).getByTestId(
      'step-inspector-conversation-turns',
    );
    fireEvent.change(convTurnsInput, { target: { value: '6' } });
    expect(
      useFlowGraphStore.getState().flowUiMeta?.turns[0]?.conversation_turns,
    ).toBe(6);

    // 3. Clicking an agent inside StepInspectorDrawer switches side panel to that Agent's inspector
    fireEvent.click(
      within(stepDrawer).getByTestId('step-inspector-member-agent-architect'),
    );
    expect(screen.queryByTestId('step-inspector-drawer')).toBeNull();
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('agent-architect');

    // 4. Clicking Step 3 in the upper timeline opens Step 3 in StepInspectorDrawer with inner loop jump
    fireEvent.click(screen.getByTestId('timeline-turn-turn_3_impl'));
    expect(useFlowGraphStore.getState().selectedNodeId).toBeNull();
    const step3Drawer = screen.getByTestId('step-inspector-drawer');
    expect(step3Drawer.textContent).toContain('3 Implementation');
    expect(step3Drawer.textContent).toContain('cards · Cards');
    fireEvent.click(
      within(step3Drawer).getByTestId('step-inspector-select-loop-dev-loop'),
    );
    expect(screen.queryByTestId('step-inspector-drawer')).toBeNull();
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('dev-loop');
  });

  it('FlowGraphPaletteSidebar lists only supplied definitions with no starter fallback', () => {
    const { rerender } = render(
      <FlowGraphPaletteSidebar
        rosterAgents={[]}
        onAddNodeKind={vi.fn()}
        onAddAgent={vi.fn()}
      />,
    );
    expect(
      screen.getByTestId('flow-graph-palette-sidebar').textContent,
    ).toContain('No agents defined yet.');
    expect(
      screen.queryByTestId('palette-drag-agent-agt_cli_hermes'),
    ).toBeNull();

    const hermesOnly = defaultDefinitionRegistry
      .listAgents()
      .filter((a) => a.id === 'agt_cli_hermes');
    expect(hermesOnly).toHaveLength(1);
    rerender(
      <FlowGraphPaletteSidebar
        rosterAgents={hermesOnly}
        onAddNodeKind={vi.fn()}
        onAddAgent={vi.fn()}
      />,
    );
    expect(
      screen.getByTestId('palette-drag-agent-agt_cli_hermes'),
    ).toBeTruthy();
    expect(
      screen.queryByTestId('palette-drag-agent-agt_cli_claude'),
    ).toBeNull();
  });

  it('disables add-agent-to-step with hint and hides starter fallback when roster is empty', () => {
    const step = {
      id: 'turn_1',
      order_index: 1,
      title: 'Step 1',
      description: 'First step',
    };
    const { unmount } = render(
      <StepInspectorDrawer
        step={step}
        orderedSteps={[step]}
        nodes={[]}
        edges={[]}
        rosterAgents={[]}
        onClose={vi.fn()}
        onSelectStep={vi.fn()}
        onSelectNode={vi.fn()}
        onAddAgentToStep={vi.fn()}
        onDeleteStep={vi.fn()}
      />,
    );
    const addBtn = screen.getByTestId('step-inspector-add-agent');
    expect(addBtn.hasAttribute('disabled')).toBe(true);
    expect(addBtn.getAttribute('title')).toBe('Define an agent first');
    unmount();

    render(
      <FlowGraphListView
        rosterAgents={[]}
        activeTurnFilter={null}
        onChangeViewMode={vi.fn()}
        onAddAgent={vi.fn()}
      />,
    );
    expect(screen.queryByTestId('flow-list-quick-add-agent')).toBeNull();
  });

  it('renders dedicated graph view for a saved flow with a raw Harness node and shows extraction error in config JSON modal', async () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const base = makeCreatedParallelFlow();
    const rawHarnessGraph: FlowGraph = {
      ...base,
      id: 'flw_raw_harness_saved',
      name: 'Raw Harness Saved Flow',
      nodes: base.nodes.map((node) =>
        node.id === 'harness-branch-a'
          ? {
              ...node,
              kind: {
                Harness: {
                  cli_bin: 'fake-harness',
                  args_template: ['--ok'],
                  prompt_template: '{{prompt}}',
                  output_globs: [],
                },
              },
            }
          : node,
      ),
    };
    const mockFlow: FlowApiClient = {
      ...createMockFlowClient([
        {
          id: rawHarnessGraph.id,
          name: rawHarnessGraph.name,
          description: rawHarnessGraph.description,
          node_count: rawHarnessGraph.nodes.length,
          edge_count: rawHarnessGraph.edges.length,
          updated_at_ms: 1_765_000_000_000,
        },
      ]),
      getFlow: vi
        .fn<(id: string) => Promise<FlowGraph>>()
        .mockResolvedValue(rawHarnessGraph),
    };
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
      expect(
        screen.getByTestId('open-created-flow-flw_raw_harness_saved'),
      ).toBeTruthy();
    });
    fireEvent.click(
      screen.getByTestId('open-created-flow-flw_raw_harness_saved'),
    );
    await waitFor(() => {
      expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();
      expect(useFlowGraphStore.getState().flowId).toBe('flw_raw_harness_saved');
    });

    fireEvent.click(screen.getByTestId('toolbar-more-actions'));
    fireEvent.click(screen.getByTestId('toggle-flow-config-modal'));
    const configModal = screen.getByTestId('flow-config-json-modal');
    const errorEl = within(configModal).getByTestId('flow-config-json-error');
    expect(errorEl.textContent).toContain('harness-branch-a');
    expect(errorEl.textContent).toContain('Raw Harness node');
  });

  it('StepInspectorDrawer reads agent metadata from roster across live, unassigned, unknown, and bound snapshot nodes', () => {
    const backend = createStarterAgents(1_765_000_000_000).find((a) => a.id === 'agt_starter_backend');
    expect(backend).toBeDefined();
    if (backend === undefined) {
      return;
    }
    const renamed: AgentProfile = { ...backend, name: 'Principal Rust Engineer', role: 'Core Systems', output_contract: { kind: 'verdict' } };
    const step = { id: 'turn_1', order_index: 1, title: '1 Build', description: 'Build step' };
    const mk = (id: string, kind: FlowNode['kind']): FlowNode => ({
      id, label: 'Stale', position: { x: 0, y: 0 }, kind, inputs: [], outputs: [], ui_meta: { turn_id: 'turn_1' },
    });
    const nodes: readonly FlowNode[] = [
      mk('n_live', { Agent: { agent_id: backend.id, overrides: null, output_globs: [] } }),
      mk('n_unassigned', { Agent: { agent_id: null, overrides: null, output_globs: [] } }),
      mk('n_unknown', { Agent: { agent_id: 'agt_deleted_9', overrides: null, output_globs: [] } }),
      mk('n_bound', { Harness: { cli_bin: '/usr/bin/codex', args_template: ['exec'], prompt_template: 'run', output_globs: [], agent_id: backend.id } }),
    ];

    render(
      <StepInspectorDrawer
        step={step} orderedSteps={[step]} nodes={nodes} edges={[]} rosterAgents={[renamed]}
        onClose={(): void => undefined} onSelectStep={(): void => undefined}
        onSelectNode={(): void => undefined} onAddAgentToStep={(): void => undefined} onDeleteStep={(): void => undefined}
      />,
    );

    expect(screen.getByTestId('step-inspector-member-n_live').textContent).toContain('Principal Rust Engineer');
    expect(screen.getByTestId('step-inspector-member-n_live').textContent).toContain('Core Systems');
    expect(screen.getByTestId('step-inspector-member-n_unassigned').textContent).toContain('No agent chosen');
    expect(screen.getByTestId('step-inspector-member-n_unknown').textContent).toContain('Unknown agent');
    expect(screen.getByTestId('step-inspector-member-n_unknown').textContent).toContain('agt_deleted_9');
    expect(screen.getByTestId('step-inspector-member-n_bound').textContent).toContain('Principal Rust Engineer');
    expect(screen.getByTestId('step-inspector-member-n_bound').textContent).not.toContain('/usr/bin/codex');
  });

  it('renders "Add connected agent" in the inspector drawer when a node is selected and adds a connected node', async () => {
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });
    fireEvent.click(screen.getByTestId('use-flow-template-tpl_code_qa_loop'));

    const nodesBefore = useFlowGraphStore.getState().nodes.length;
    const edgesBefore = useFlowGraphStore.getState().edges.length;

    fireEvent.click(screen.getByTestId('node-card-agent-architect'));
    const drawer = screen.getByTestId('lazy-inspector-host');
    expect(screen.queryByTestId('flow-node-quick-bar')).toBeNull();

    const addConnectedButton = within(drawer).getByRole('button', {
      name: 'Add connected agent',
    });
    const duplicateButton = within(drawer).getByRole('button', {
      name: 'Duplicate node',
    });
    const deleteButton = within(drawer).getByRole('button', {
      name: 'Delete node',
    });
    for (const button of [addConnectedButton, duplicateButton, deleteButton]) {
      expect(button.textContent).toBe('');
      expect(button.getAttribute('title')).toBeTruthy();
    }

    fireEvent.click(addConnectedButton);

    expect(useFlowGraphStore.getState().nodes).toHaveLength(nodesBefore + 1);
    expect(useFlowGraphStore.getState().edges).toHaveLength(edgesBefore + 1);
  });

  it('saves dirty edits before running a flow, and aborts run with the save error when saving fails', async () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const callOrder: string[] = [];
    const mockFlow = createMockFlowClient();
    const saveFlowMock = vi
      .fn<(graph: FlowGraph) => Promise<FlowGraph>>()
      .mockImplementationOnce(async (graph) => {
        callOrder.push(`save:${graph.name}`);
        return graph;
      })
      .mockRejectedValueOnce(new FlowApiError(500, 'save_failed', 'Disk full while saving flow'));
    const startRunMock = vi
      .fn<(flowId: string) => Promise<StartRunResponse>>()
      .mockImplementation(async (flowId) => {
        callOrder.push(`run:${flowId}`);
        return { run_id: 'run-after-save', flow_id: flowId, status: 'Queued' };
      });
    const flowClient: FlowApiClient = {
      ...mockFlow,
      saveFlow: saveFlowMock,
      startRun: startRunMock,
    };
    const mockHarness = createMockHarnessClient(starterAgents);

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={flowClient}
        harnessClient={mockHarness.client}
      />,
    );

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });
    fireEvent.click(screen.getByTestId('use-flow-template-tpl_code_qa_loop'));
    const baseGraph = useFlowGraphStore.getState().toFlowGraph();
    act(() => {
      useFlowGraphStore.getState().loadFlow({
        ...baseGraph,
        nodes: baseGraph.nodes.map((n) =>
          'Input' in n.kind &&
          n.kind.Input.value !== 'Skip' &&
          'Workspace' in n.kind.Input.value
            ? {
                ...n,
                kind: {
                  Input: {
                    value: {
                      Workspace: {
                        ...n.kind.Input.value.Workspace,
                        repo_root: '/tmp/prometheon-save-first',
                      },
                    },
                  },
                },
              }
            : n,
        ),
      });
      useFlowGraphStore.getState().setMetadata('Edited Before Run', baseGraph.description);
    });
    expect(useFlowGraphStore.getState().isDirty).toBe(true);

    fireEvent.click(screen.getByTestId('toolbar-run'));
    await waitFor(() => {
      expect(startRunMock).toHaveBeenCalledTimes(1);
    });
    expect(saveFlowMock).toHaveBeenCalledTimes(1);
    expect(callOrder[0]).toBe('save:Edited Before Run');
    expect(callOrder[1]).toMatch(/^run:/);
    expect(useFlowGraphStore.getState().isDirty).toBe(false);

    // Edit again; when save fails, Run must NOT start and must show the save error.
    act(() => {
      useRunTelemetryStore.getState().reset();
      useFlowGraphStore.getState().setMetadata('Failing Save Edit', baseGraph.description);
    });
    fireEvent.click(screen.getByTestId('toolbar-run'));
    await waitFor(() => {
      expect(screen.getByTestId('workbench-error-banner').textContent).toContain(
        'Disk full while saving flow',
      );
    });
    expect(saveFlowMock).toHaveBeenCalledTimes(2);
    expect(startRunMock).toHaveBeenCalledTimes(1);
  });

  it('reads flow templates and agents from the daemon on the production path without falling back to the bundle on errors', async () => {
    const roleStarter = createStarterAgents(1_765_000_000_000).find(
      (agent) => agent.ui_meta?.category !== 'Cli',
    )!;
    const customSeeded = [roleStarter];
    const baseTemplate = listBuiltInFlowGraphTemplates()[0]!;
    // Keep same id as a bundled template with no step output_name to prove daemon data is never swapped for the bundle.
    const daemonTemplate: FlowGraph = {
      ...baseTemplate,
      name: 'Daemon Custom Software Factory',
      ui_meta: {
        ...baseTemplate.ui_meta!,
        turns: baseTemplate.ui_meta!.turns.map((turn) => ({
          id: turn.id,
          order_index: turn.order_index,
          title: turn.title,
          description: turn.description,
        })),
      },
    };
    let seedCalls = 0;
    let failTemplates = true;
    let failSeed = true;

    const jsonResponse = (body: unknown): Response =>
      new Response(JSON.stringify(body), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      });

    vi.spyOn(globalThis, 'fetch').mockImplementation(async (input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      const method = (init?.method ?? 'GET').toUpperCase();
      if (url.endsWith('/api/flow-graph-templates') && method === 'GET') {
        if (failTemplates) {
          throw new TypeError('templates daemon unreachable');
        }
        return jsonResponse([daemonTemplate]);
      }
      if (url.endsWith('/api/agents/seed-defaults') && method === 'POST') {
        seedCalls += 1;
        if (failSeed) {
          throw new TypeError('seed daemon unreachable');
        }
        return jsonResponse(customSeeded);
      }
      if (url.endsWith('/api/harnesses') && method === 'GET') {
        return jsonResponse(makeHarnessOverviewsFromDefinitions());
      }
      if (
        url.endsWith('/api/flows') ||
        url.endsWith('/api/projects') ||
        url.endsWith('/api/agents') ||
        url.endsWith('/api/sessions')
      ) {
        return jsonResponse([]);
      }
      if (url.endsWith('/api/attention')) return jsonResponse({ items: [], notices: [], activity: [] });
      return jsonResponse([]);
    });

    // 1. Failed template & seed requests keep lists empty and show errors (no bundle fallback).
    const firstMount = render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(screen.getByTestId('flows-overview-error-banner').textContent).toContain(
        'templates daemon unreachable',
      );
    });
    expect(screen.getByTestId('flows-templates-count').textContent).toBe('0');
    expect(screen.queryByTestId('flow-template-card-tpl_software_factory')).toBeNull();

    fireEvent.click(screen.getByTestId('nav-item-agents'));
    await waitFor(() => {
      expect(seedCalls).toBe(1);
      expect(useAgentRosterStore.getState().errorMessage).toContain('seed daemon unreachable');
    });
    expect(useAgentRosterStore.getState().agents).toHaveLength(0);

    // 2. Clicking "Load starter agents" calls POST /api/agents/seed-defaults and loads only daemon data.
    failSeed = false;
    const loadBtn = await screen.findByTestId('load-starter-agents-button');
    fireEvent.click(loadBtn);
    await waitFor(() => {
      expect(seedCalls).toBe(2);
      expect(useAgentRosterStore.getState().agents).toHaveLength(1);
    });
    expect(screen.getByTestId('agents-count-badge').textContent).toBe('1 agent');

    act(() => {
      useNavigationStore.getState().setActivePage('library');
    });
    expect(screen.getByTestId('page-library')).toBeTruthy();
    firstMount.unmount();

    // 3. Successful daemon template fetch renders the daemon's copy verbatim without swapping for the bundle.
    failTemplates = false;
    useNavigationStore.getState().resetNavigation();
    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" />);
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(screen.getByTestId('flows-templates-count').textContent).toBe('1');
    });
    expect(screen.getByTestId('flow-template-card-tpl_software_factory').textContent).toContain(
      'Daemon Custom Software Factory',
    );
    expect(screen.queryByTestId('flow-template-card-tpl_code_qa_loop')).toBeNull();
  });

  it('12) turn focus fades non-focused turn boxes, nodes, Start/End, and connectors to opacity-25 and restores via Escape (focus-guarded) or All turns', async () => {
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
      expect(useAgentRosterStore.getState().agents).toHaveLength(
        starterAgents.length,
      );
    });
    fireEvent.click(
      screen.getByTestId('use-flow-template-tpl_software_factory'),
    );

    const canvas = screen.getByTestId('flow-canvas');
    // Click Step 2 in the upper timeline to focus turn_2_plan
    fireEvent.click(screen.getByTestId('timeline-turn-turn_2_plan'));
    expect(canvas.getAttribute('data-focused-turn-id')).toBe('turn_2_plan');

    // Non-focused turn box, non-focused nodes, Start and End fade to opacity-25 with data-turn-faded="true"
    const fadedTurn1 = within(canvas)
      .getByTestId('turn-group-container-turn_1_spec')
      .closest('[data-turn-faded]');
    expect(fadedTurn1?.getAttribute('data-turn-faded')).toBe('true');
    expect(
      within(canvas)
        .getByTestId('turn-group-container-turn_1_spec')
        .closest('.react-flow__node')?.className,
    ).toContain('opacity-25');

    const focusedTurn2 = within(canvas)
      .getByTestId('turn-group-container-turn_2_plan')
      .closest('.react-flow__node');
    expect(focusedTurn2?.className).not.toContain('opacity-25');
    expect(
      within(canvas)
        .getByTestId('turn-group-container-turn_2_plan')
        .closest('[data-turn-faded]'),
    ).toBeNull();

    expect(
      within(canvas)
        .getByTestId('node-card-node-start')
        .closest('[data-turn-faded]')
        ?.getAttribute('data-turn-faded'),
    ).toBe('true');
    expect(
      within(canvas)
        .getByTestId('node-card-node-end')
        .closest('[data-turn-faded]')
        ?.getAttribute('data-turn-faded'),
    ).toBe('true');
    expect(
      within(canvas)
        .getByTestId('node-card-agent-architect')
        .closest('[data-turn-faded]')
        ?.getAttribute('data-turn-faded'),
    ).toBe('true');
    expect(
      within(canvas)
        .getByTestId('node-card-agent-pm')
        .closest('[data-turn-faded]'),
    ).toBeNull();

    // Verify non-focused connectors are faded in topology output
    const currentGraph = {
      id: useFlowGraphStore.getState().flowId,
      name: useFlowGraphStore.getState().name,
      description: useFlowGraphStore.getState().description,
      nodes: [...useFlowGraphStore.getState().nodes],
      edges: [...useFlowGraphStore.getState().edges],
      ...(useFlowGraphStore.getState().flowUiMeta !== null
        ? { ui_meta: useFlowGraphStore.getState().flowUiMeta! }
        : {}),
    };
    const turnContainers = turnRoundFlowEngine.computeTurnGroupContainers(currentGraph);
    const loopGroups = detectLoopExecutionGroups(currentGraph.nodes, currentGraph.edges);
    const loopParentMap = getLoopParentMap(loopGroups);
    const focusedTopology = buildFlowCanvasTopology({
      graph: currentGraph,
      turnContainers,
      endTerminationTurnId: deriveEndTerminationTurnId(currentGraph),
      loopGroups,
      loopGroupByControllerId: new Map(loopGroups.map((g) => [g.loopNodeId, g])),
      loopParentMap,
      internalLoopEdgeIds: new Set(),
      availableAgents: starterAgents,
      liveTurnPositions: new Map(),
      selectedNodeId: null,
      selectedEdgeId: null,
      highlightedAgentId: null,
      activeTurnFilter: 'turn_2_plan',
      activeRound: null,
      roundTurnSet: new Set(),
      hideTalkLines: false,
      heatMode: 'none',
      registry: createDefaultPluginRegistry(),
    });
    expect(
      focusedTopology.rfEdges.some(
        (edge) =>
          edge.className?.includes('opacity-25') === true &&
          edge.style?.opacity === 0.25,
      ),
    ).toBe(true);

    // Editable input focus guards Escape from clearing turn focus
    const stepTitleInput = within(
      screen.getByTestId('step-inspector-drawer'),
    ).getByTestId('step-inspector-title-input');
    stepTitleInput.focus();
    fireEvent.keyDown(stepTitleInput, { key: 'Escape' });
    expect(canvas.getAttribute('data-focused-turn-id')).toBe('turn_2_plan');

    // Escape on window restores full opacity (100%)
    stepTitleInput.blur();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(canvas.getAttribute('data-focused-turn-id')).toBe('');
    expect(
      within(canvas)
        .getByTestId('node-card-node-start')
        .closest('[data-turn-faded]'),
    ).toBeNull();
    expect(
      within(canvas)
        .getByTestId('turn-group-container-turn_1_spec')
        .closest('.react-flow__node')?.className,
    ).not.toContain('opacity-25');

    // Clicking a turn box header focuses that turn, and clicking "All turns" restores 100%
    fireEvent.click(within(canvas).getByTestId('turn-group-subtitle-turn_1_spec'));
    expect(canvas.getAttribute('data-focused-turn-id')).toBe('turn_1_spec');
    expect(
      within(canvas)
        .getByTestId('turn-group-container-turn_2_plan')
        .closest('[data-turn-faded]')
        ?.getAttribute('data-turn-faded'),
    ).toBe('true');

    fireEvent.click(screen.getByTestId('timeline-focus-all-turns'));
    expect(canvas.getAttribute('data-focused-turn-id')).toBe('');
    expect(
      within(canvas)
        .getByTestId('turn-group-container-turn_2_plan')
        .closest('[data-turn-faded]'),
    ).toBeNull();
  });

  it('13) FlowGraphListView syncs multi-turn turn_tasks, Router route_field & branch count, when/is_default/fan_out edge badges, and Disabled nodes', () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const base = findBuiltInFlowGraphTemplate('tpl_software_factory');
    const turns = base.ui_meta?.turns ?? [];
    const firstTurnId = turns[0]?.id ?? 'turn_1_spec';
    const secondTurnId = turns[1]?.id ?? 'turn_2_plan';

    const syncGraph: FlowGraph = {
      ...base,
      nodes: [
        ...base.nodes.map((node) =>
          node.id === 'agent-architect'
            ? {
                ...node,
                ui_meta: {
                  ...(node.ui_meta ?? {}),
                  turn_id: firstTurnId,
                  enabled: false,
                  turn_tasks: [
                    { turn_id: firstTurnId, task_prompt: 'Initial pass' },
                    { turn_id: secondTurnId, task_prompt: 'Follow-up review', output_kind: 'Verdict' as const },
                  ],
                },
              }
            : node,
        ),
        {
          id: 'router-verdict',
          label: 'Verdict Router',
          kind: {
            Router: {
              route_field: 'verdict',
              routes: [
                { id: 'r_approve', label: 'Approved', when: 'verdict == "approve"', is_default: false },
                { id: 'r_fallback', label: 'Default', when: null, is_default: true },
              ],
            },
          },
          inputs: [{ id: 'in', label: 'In', data_type: 'Any', required: false, is_loop_feedback: false }],
          outputs: [{ id: 'out', label: 'Out', data_type: 'Any', required: false, is_loop_feedback: false }],
          position: { x: 600, y: 200 },
          ui_meta: { turn_id: secondTurnId },
        },
      ],
      edges: [
        ...base.edges,
        {
          id: 'edge_cond_fanout',
          source_node: 'router-verdict',
          source_port: 'out',
          target_node: 'agent-architect',
          target_port: 'in',
          kind: 'Forward',
          interaction: 'OutputHandoff',
          when: 'verdict == "approve"',
          fan_out: true,
        },
        {
          id: 'edge_default_branch',
          source_node: 'router-verdict',
          source_port: 'out',
          target_node: 'agent-pm',
          target_port: 'in',
          kind: 'Forward',
          interaction: 'OutputHandoff',
          is_default: true,
        },
      ],
    };

    act(() => {
      useFlowGraphStore.getState().loadFlow(syncGraph);
    });

    render(
      <FlowGraphListView
        rosterAgents={starterAgents}
        activeTurnFilter={secondTurnId}
        onChangeViewMode={vi.fn()}
        onAddAgent={vi.fn()}
      />,
    );

    const listView = screen.getByTestId('flow-graph-list-view');
    const sharedNodeId = 'agent-architect';
    expect(
      within(listView).getByTestId(`flow-list-node-disabled-${sharedNodeId}`).textContent,
    ).toBe('Disabled');
    expect(
      within(listView).getByTestId(`flow-list-node-turn-tasks-${sharedNodeId}`).textContent,
    ).toContain('Verdict');
    expect(
      within(listView).getByTestId(`flow-list-node-row-${sharedNodeId}`).className,
    ).toContain('bg-primary/6');

    expect(
      within(listView).getByTestId('flow-list-router-meta-router-verdict').textContent,
    ).toContain('verdict · 2 branches');

    expect(
      within(listView).getByTestId('flow-list-edge-when-edge_cond_fanout').textContent,
    ).toContain('when: verdict == "approve"');
    expect(
      within(listView).getByTestId('flow-list-edge-fanout-edge_cond_fanout').textContent,
    ).toBe('fan_out');
    expect(
      within(listView).getByTestId('flow-list-edge-default-edge_default_branch').textContent,
    ).toBe('default');
  });

  it('14) FlowCanvas mode="live" disables canvas mutations while preserving selection and turn focus', () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const tpl = findBuiltInFlowGraphTemplate('tpl_software_factory');
    act(() => {
      useFlowGraphStore.getState().loadFlow(tpl);
    });
    const initialNodeCount = useFlowGraphStore.getState().nodes.length;
    const initialEdgeCount = useFlowGraphStore.getState().edges.length;

    render(
      <div style={{ width: 1200, height: 800 }}>
        <FlowCanvas
          registry={createDefaultPluginRegistry()}
          edgeMode="Forward"
          mode="live"
          paletteAgents={starterAgents}
        />
      </div>,
    );

    const canvas = screen.getByTestId('flow-canvas');
    expect(canvas.getAttribute('data-canvas-mode')).toBe('live');

    // Mutating HUD controls are hidden in live mode
    expect(screen.queryByTestId('flow-canvas-quick-add-trigger')).toBeNull();
    expect(screen.queryByTestId('flow-canvas-undo')).toBeNull();
    expect(screen.queryByTestId('flow-canvas-auto-layout')).toBeNull();

    // Selecting a node still works in live mode, while Delete and '/' quick-add are blocked
    fireEvent.click(screen.getByTestId('node-card-agent-architect'));
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('agent-architect');

    fireEvent.keyDown(window, { key: 'Delete' });
    fireEvent.keyDown(window, { key: '/' });
    expect(screen.queryByTestId('flow-canvas-quick-add-popover')).toBeNull();
    expect(useFlowGraphStore.getState().nodes).toHaveLength(initialNodeCount);
    expect(useFlowGraphStore.getState().edges).toHaveLength(initialEdgeCount);

    // Escape still clears selection/focus in live mode
    fireEvent.click(within(canvas).getByTestId('turn-group-subtitle-turn_1_spec'));
    expect(canvas.getAttribute('data-focused-turn-id')).toBe('turn_1_spec');
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(canvas.getAttribute('data-focused-turn-id')).toBe('');
  });

  it('14b) the off-by-default Breaker renders dimmed in the standard team and the Step drawer turns it on (1440x900)', async () => {
    expect(window.innerWidth).toBe(1440);
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockHarness = createMockHarnessClient(starterAgents);
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={createMockFlowClient()}
        harnessClient={mockHarness.client}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents.length).toBeGreaterThan(0);
    });
    fireEvent.click(screen.getByTestId('use-flow-template-tpl_software_factory'));
    const canvas = screen.getByTestId('flow-canvas');
    const card = (): HTMLElement => within(canvas).getByTestId('node-card-agent-breaker');
    expect(card().getAttribute('data-disabled')).toBe('true');
    expect(card().className).toContain('opacity-60');
    expect(within(canvas).getByTestId('node-card-disabled-badge-agent-breaker')).toBeTruthy();
    expect(within(canvas).getByTestId('node-card-agent-qa').getAttribute('data-disabled')).toBe('false');
    const tokenViolation = /#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|dark:|transition-all/;
    for (const el of [card(), ...card().querySelectorAll('*')]) {
      expect(el.getAttribute('class') ?? '').not.toMatch(tokenViolation);
    }

    // The standard Enable control of the Step drawer turns it on at once; the card is no longer dimmed.
    fireEvent.click(screen.getByTestId('timeline-turn-turn_3_impl'));
    const drawer = screen.getByTestId('step-inspector-drawer');
    expect(within(drawer).getByTestId('step-node-disabled-badge-agent-breaker').textContent).toBe('Disabled');
    const toggle = within(drawer).getByTestId('step-node-toggle-enabled-agent-breaker');
    expect(toggle.getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(toggle);
    const breaker = useFlowGraphStore.getState().nodes.find((n) => n.id === 'agent-breaker');
    expect(breaker !== undefined && isFlowNodeDisabled(breaker)).toBe(false);
    expect(card().getAttribute('data-disabled')).toBe('false');
    expect(within(drawer).queryByTestId('step-node-disabled-badge-agent-breaker')).toBeNull();
  });

  it('15) FlowConfigModal displays pre-export secret warnings with location and gates copy/download until acknowledged (1440x900)', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockHarness = createMockHarnessClient(starterAgents);
    const baseGraph = makeCreatedParallelFlow();
    const firstAgentNode = baseGraph.nodes.find((node) => 'Agent' in node.kind);
    expect(firstAgentNode).toBeDefined();
    const leakedNodeId = firstAgentNode?.id ?? 'harness-branch-a';
    const leakedGraph: FlowGraph = {
      ...baseGraph,
      nodes: baseGraph.nodes.map((node) =>
        'Agent' in node.kind && node.id === leakedNodeId
          ? {
              ...node,
              kind: {
                Agent: {
                  ...node.kind.Agent,
                  overrides: {
                    ...(node.kind.Agent.overrides ?? {}),
                    main_prompt: 'Use sk-ant-api03-leak1234567890abcdef to call API.',
                  },
                },
              },
            }
          : node,
      ),
    };
    const extractedDoc = turnRoundFlowEngine.buildConfigFileDocument(leakedGraph);
    const clientWithServerWarnings: HarnessConfigApiClient = {
      ...mockHarness.client,
      getFlowConfigFile: vi
        .fn<(flowId: FlowId) => Promise<FlowConfigFileDocumentWithWarnings>>()
        .mockResolvedValue({
          ...extractedDoc,
          secret_warnings: [
            {
              location: 'agents/custom_script.py',
              pattern_id: 'ghp_*',
              message: 'Hardcoded GitHub token detected in custom script.',
            },
          ],
        }),
    };

    const writeTextSpy = vi.fn<(text: string) => Promise<void>>().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: writeTextSpy },
    });

    render(
      <FlowConfigModal
        isOpen={true}
        graph={leakedGraph}
        harnessClient={clientWithServerWarnings}
        onClose={vi.fn()}
      />,
    );

    const warningsBox = await screen.findByTestId('flow-config-secret-warnings');
    expect(warningsBox.textContent).toContain(`agents.${leakedNodeId}.overrides.main_prompt`);
    expect(warningsBox.textContent).toContain('sk-*');
    await waitFor(() => {
      expect(warningsBox.textContent).toContain('agents/custom_script.py');
      expect(warningsBox.textContent).toContain('ghp_*');
    });

    const exportBtn = screen.getByTestId('flow-config-export-json');
    const copyBtn = screen.getByTestId('flow-config-copy-json');
    expect(exportBtn instanceof HTMLButtonElement && exportBtn.disabled).toBe(true);
    expect(copyBtn instanceof HTMLButtonElement && copyBtn.disabled).toBe(true);

    fireEvent.click(exportBtn);
    fireEvent.click(copyBtn);
    expect(screen.queryByTestId('flow-config-exported-badge')).toBeNull();
    expect(writeTextSpy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('flow-config-acknowledge-secrets'));
    expect(exportBtn instanceof HTMLButtonElement && exportBtn.disabled).toBe(false);
    expect(copyBtn instanceof HTMLButtonElement && copyBtn.disabled).toBe(false);

    fireEvent.click(exportBtn);
    expect(screen.getByTestId('flow-config-exported-badge').textContent).toBe('Exported');
    fireEvent.click(copyBtn);
    await waitFor(() => {
      expect(writeTextSpy).toHaveBeenCalledTimes(1);
    });
  });

  it('16) FlowImportModal renders post-import quarantine checklist (code nodes + jump link, unticked brain_write checkboxes, read-only env_names with zero password inputs) and opens DedicatedFlowGraphView (1440x900)', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockHarness = createMockHarnessClient(starterAgents);
    const baseGraph = makeCreatedParallelFlow();
    const baseConfig = turnRoundFlowEngine.extractConfigFile(baseGraph);
    const firstAgent = baseConfig.agents[0];
    const secondAgent = baseConfig.agents[1] ?? baseConfig.agents[0];
    expect(firstAgent).toBeDefined();
    expect(secondAgent).toBeDefined();
    const codeNodeId = firstAgent?.node_id ?? 'agent-1';
    const brainNodeId = secondAgent?.node_id ?? 'agent-2';

    const quarantineConfig: FlowConfigFile = {
      ...baseConfig,
      flow_id: 'flw_quarantined_import',
      name: 'Quarantined Import Flow',
      agents: baseConfig.agents.map((agent) =>
        agent.node_id === brainNodeId
          ? {
              ...agent,
              overrides: {
                ...(agent.overrides ?? {}),
                brain_write: true,
                env_names: ['OPENAI_API_KEY', 'GITHUB_TOKEN'],
              },
            }
          : agent,
      ),
    };
    const compiledQuarantineGraph = turnRoundFlowEngine.compileConfigToGraph(quarantineConfig);
    const importWithReportSpy = vi
      .fn<(config: FlowConfigFile, asTemplate?: boolean) => Promise<ImportFlowResult>>()
      .mockResolvedValue({
        flow: compiledQuarantineGraph,
        quarantine: {
          unreviewed_code_node_ids: [codeNodeId],
          requested_brain_write_node_ids: [brainNodeId],
          required_env_names: ['OPENAI_API_KEY', 'GITHUB_TOKEN'],
          unresolved_agent_names: ['External Helper'],
        },
      });
    const onOpenCreatedFlowSpy = vi.fn<(flow: FlowGraph) => void>();

    const { container } = render(
      <FlowsOverviewPage
        savedFlows={[]}
        createdFlows={[baseGraph]}
        deletedFlowIds={new Set()}
        activeFlowGraph={baseGraph}
        templates={[findBuiltInFlowGraphTemplate('tpl_software_factory')]}
        harnessClient={{
          ...mockHarness.client,
          importFlowConfigWithReport: importWithReportSpy,
        }}
        onOpenActiveGraph={vi.fn()}
        onCreateNewFlow={vi.fn()}
        onOpenCreatedFlow={onOpenCreatedFlowSpy}
        onOpenSavedFlow={vi.fn()}
        onDuplicateFlow={vi.fn()}
        onDeleteFlow={vi.fn()}
        onUseTemplate={vi.fn()}
        onDuplicateTemplate={vi.fn()}
        onDeleteTemplate={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('flows-import-json-button'));
    const importModal = screen.getByTestId('flow-import-json-modal');
    fireEvent.change(within(importModal).getByTestId('flow-import-json-textarea'), {
      target: { value: JSON.stringify(quarantineConfig, null, 2) },
    });
    fireEvent.click(within(importModal).getByTestId('flow-import-submit'));

    const checklist = await screen.findByTestId('flow-import-quarantine-checklist');
    expect(importWithReportSpy).toHaveBeenCalledTimes(1);
    expect(within(checklist).getByTestId(`quarantine-code-node-${codeNodeId}`)).toBeTruthy();

    // Brain write checkbox is unticked by default
    const brainCheckbox = within(checklist).getByTestId(
      `quarantine-brain-write-checkbox-${brainNodeId}`,
    );
    expect(brainCheckbox instanceof HTMLInputElement && brainCheckbox.checked).toBe(false);
    fireEvent.click(brainCheckbox);
    expect(brainCheckbox instanceof HTMLInputElement && brainCheckbox.checked).toBe(true);

    // Env names checklist is read-only with zero password or value inputs
    const envSection = within(checklist).getByTestId('quarantine-env-names-section');
    expect(within(envSection).getByTestId('quarantine-env-name-OPENAI_API_KEY')).toBeTruthy();
    expect(within(envSection).getByTestId('quarantine-env-name-GITHUB_TOKEN')).toBeTruthy();
    expect(envSection.querySelectorAll('input')).toHaveLength(0);
    expect(container.querySelector('input[type="password"]')).toBeNull();

    // Jump to editor closes modal and passes updated flow with brain_write grant applied
    fireEvent.click(within(checklist).getByTestId(`quarantine-jump-to-editor-${codeNodeId}`));
    expect(screen.queryByTestId('flow-import-json-modal')).toBeNull();
    expect(onOpenCreatedFlowSpy).toHaveBeenCalledTimes(1);
    const openedFlow = onOpenCreatedFlowSpy.mock.calls[0]?.[0];
    const openedBrainNode = openedFlow?.nodes.find((n) => n.id === brainNodeId);
    expect(
      openedBrainNode !== undefined && 'Agent' in openedBrainNode.kind
        ? openedBrainNode.kind.Agent.overrides?.brain_write
        : undefined,
    ).toBe(true);

    // Also verify FlowWorkbench transition into DedicatedFlowGraphView via "Review in Flow"
    cleanup();
    const workbenchMockFlow = createMockFlowClient();
    const workbenchMockHarness = createMockHarnessClient(starterAgents);
    const wb = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={workbenchMockFlow}
        harnessClient={workbenchMockHarness.client}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    await waitFor(() => {
      expect(useAgentRosterStore.getState().agents).toHaveLength(26);
    });
    fireEvent.click(screen.getByTestId('flows-import-json-button'));
    const wbModal = screen.getByTestId('flow-import-json-modal');
    fireEvent.change(within(wbModal).getByTestId('flow-import-json-textarea'), {
      target: { value: JSON.stringify(quarantineConfig, null, 2) },
    });
    fireEvent.click(within(wbModal).getByTestId('flow-import-submit'));
    const wbChecklist = await screen.findByTestId('flow-import-quarantine-checklist');
    expect(wb.container.querySelector('input[type="password"]')).toBeNull();
    fireEvent.click(within(wbModal).getByTestId('quarantine-review-in-flow'));
    await waitFor(() => {
      expect(screen.queryByTestId('flow-import-json-modal')).toBeNull();
    });
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();
    expect(useFlowGraphStore.getState().flowId).toBe('flw_quarantined_import');
    expect(wbChecklist).toBeTruthy();
  });

  it('16b) FlowImportModal says a flow whose name was taken was imported as Name 2 (1440x900)', async () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const mockHarness = createMockHarnessClient(starterAgents);
    const baseGraph = makeCreatedParallelFlow();
    const config: FlowConfigFile = { ...turnRoundFlowEngine.extractConfigFile(baseGraph), flow_id: 'flw_dup', name: 'Review loop' };
    const imported = { ...turnRoundFlowEngine.compileConfigToGraph(config), name: 'Review loop 2' };
    const importWithReport = vi
      .fn<(c: FlowConfigFile, asTemplate?: boolean) => Promise<ImportFlowResult>>()
      .mockResolvedValue({ flow: imported, quarantine: { unreviewed_code_node_ids: [], requested_brain_write_node_ids: [], required_env_names: [] }, renamed_from: 'Review loop' });
    render(
      <FlowsOverviewPage
        savedFlows={[]}
        createdFlows={[baseGraph]}
        deletedFlowIds={new Set()}
        activeFlowGraph={baseGraph}
        templates={[findBuiltInFlowGraphTemplate('tpl_software_factory')]}
        harnessClient={{ ...mockHarness.client, importFlowConfigWithReport: importWithReport }}
        onOpenActiveGraph={vi.fn()}
        onCreateNewFlow={vi.fn()}
        onOpenCreatedFlow={vi.fn()}
        onOpenSavedFlow={vi.fn()}
        onDuplicateFlow={vi.fn()}
        onDeleteFlow={vi.fn()}
        onUseTemplate={vi.fn()}
        onDuplicateTemplate={vi.fn()}
        onDeleteTemplate={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('flows-import-json-button'));
    const modal = screen.getByTestId('flow-import-json-modal');
    fireEvent.change(within(modal).getByTestId('flow-import-json-textarea'), { target: { value: JSON.stringify(config) } });
    fireEvent.click(within(modal).getByTestId('flow-import-submit'));
    const notice = await screen.findByTestId('flow-import-renamed-notice');
    expect(notice.textContent).toBe('Imported as “Review loop 2”: a flow named “Review loop” already exists.');
    expect(notice.className).toContain('bg-muted');
    expect(notice.className).not.toMatch(/bg-(zinc|slate|gray|neutral|white|black)/);
    expect(screen.queryByTestId('flow-import-submit')).toBeNull();
    fireEvent.click(screen.getByTestId('flow-import-done'));
    expect(screen.queryByTestId('flow-import-json-modal')).toBeNull();
  });

  it('17) harnessApiClient scans Bearer/sk- warnings, parses document secret_warnings, and supports importFlowConfigWithReport fallback', async () => {
    const baseGraph = makeCreatedParallelFlow();
    const baseConfig = turnRoundFlowEngine.extractConfigFile(baseGraph);
    const firstNode = baseConfig.agents[0];
    expect(firstNode).toBeDefined();
    const nodeId = firstNode?.node_id ?? 'agent-1';
    const flaggedConfig: FlowConfigFile = {
      ...baseConfig,
      agents: baseConfig.agents.map((agent) =>
        agent.node_id === nodeId
          ? {
              ...agent,
              overrides: {
                system_prompt: 'Authorization: Bearer token_secret_abcdef123456',
                main_prompt: 'Key sk-live-1234567890abcdef1234',
                brain_write: true,
                env_names: ['SERPER_API_KEY'],
              },
            }
          : agent,
      ),
    };

    const warnings = scanFlowConfigExportWarnings(flaggedConfig);
    expect(warnings.some((w) => w.location === `agents.${nodeId}.overrides.system_prompt` && w.pattern_id === 'bearer-token')).toBe(true);
    expect(warnings.some((w) => w.location === `agents.${nodeId}.overrides.main_prompt` && w.pattern_id === 'sk-*')).toBe(true);

    const parsedDoc = parseFlowConfigFileDocument({
      flow_id: flaggedConfig.flow_id,
      is_template: false,
      engine_class: flaggedConfig.engine_class,
      file_path: `flows/${flaggedConfig.flow_id}.json`,
      config: flaggedConfig,
      raw_json: JSON.stringify(flaggedConfig),
      secret_warnings: [
        { location: 'scripts/run.py', pattern_id: 'AKIA*', message: 'AWS key detected' },
      ],
    });
    expect(parsedDoc.secret_warnings).toHaveLength(1);
    expect(parsedDoc.secret_warnings?.[0]?.location).toBe('scripts/run.py');

    const compiled = turnRoundFlowEngine.compileConfigToGraph(flaggedConfig);
    const fetchSpy = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            flow: compiled,
            quarantine: {
              unreviewed_code_node_ids: ['code-1'],
              requested_brain_write_node_ids: [nodeId],
              required_env_names: ['SERPER_API_KEY'],
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(JSON.stringify(compiled), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        }),
      );
    vi.stubGlobal('fetch', fetchSpy);
    try {
      const api = createHarnessConfigApiClient('http://127.0.0.1:4310');
      const serverReport = await api.importFlowConfigWithReport(flaggedConfig, false);
      expect(serverReport.quarantine?.unreviewed_code_node_ids).toEqual(['code-1']);
      expect(serverReport.quarantine?.required_env_names).toEqual(['SERPER_API_KEY']);

      const fallbackReport = await api.importFlowConfigWithReport(flaggedConfig, false);
      expect(fallbackReport.quarantine?.requested_brain_write_node_ids).toEqual([nodeId]);
      expect(fallbackReport.quarantine?.required_env_names).toEqual(['SERPER_API_KEY']);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe('Flows editor components in Spanish (1440x900)', () => {
  afterEach(() => { act(() => { setLocale('en'); }); });

  it.each<[string, () => ReactElement, readonly string[]]>([
    ['delete confirmation', (): ReactElement => <FlowConfirmModal isOpen action="delete" targetKind="flow" targetName="Dev" targetId="flw_dev" onCancel={vi.fn()} onConfirm={vi.fn()} />,
      ['¿Eliminar el flujo?', 'Esto elimina para siempre la definición del flujo flows/flw_dev.json. No se puede deshacer.', 'Cancelar']],
    ['validation panel', (): ReactElement => <FlowValidationPanel diagnostics={[]} nodes={[]} turns={[]} onSelectDiagnostic={vi.fn()} onClose={vi.fn()} />,
      ['Validación', '0 errores', 'No hay errores ni avisos de validación.']],
    ['new flow dialog', (): ReactElement => <NewFlowModal isOpen templates={[]} onClose={vi.fn()} onCreateBlankFlow={vi.fn()} onTemplateInstantiated={vi.fn()} />,
      ['Nuevo flujo', 'Empezar un flujo en blanco', 'No hay plantillas iniciales disponibles.']],
  ])('speaks Spanish in the %s', (_name, view, texts) => {
    act(() => { setLocale('es'); });
    render(view());
    for (const text of texts) expect(document.body.textContent).toContain(text);
  });
});

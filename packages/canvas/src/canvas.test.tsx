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
import { CANONICAL_PORTS, createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  BrowseDirectoryResponse,
  CancelRunResponse,
  CheckDirectoryResponse,
  CreateProjectRequest,
  FlowGraph,
  FlowSummary,
  Project,
  RunDetailsResponse,
  RunEvent,
  StartRunRequest,
  StartRunResponse,
} from '@prometheon/contracts';
import {
  FLOW_WORKSPACES_STORAGE_KEY,
  FlowApiError,
  createEventStreamClient,
  createHarnessConfigApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  detectLoopExecutionGroups,
  createStarterAgents,
  findBuiltInFlowGraphTemplate,
  getRememberedFlowWorkspace,
  useAgentRosterStore,
  useFlowGraphStore,
  useNavigationStore,
  useProjectStore,
  useRunTelemetryStore,
  useSessionStore,
} from '@prometheon/domain';
import type {
  EventWebSocketLike,
  FlowApiClient,
  HarnessConfigApiClient,
  RunEventHandlers,
  Spec002ApiClient,
  Spec003ApiClient,
} from '@prometheon/domain';
import {
  CANVAS_READY,
  FlowWorkbench,
  createDefaultPluginRegistry,
  handleCanvasConnection,
  resolveApiBaseUrl,
  toReactFlowEdge,
} from './index';
import { buildFlowCanvasTopology } from './FlowCanvas';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { TurnView } from './session/TurnView';

interface MockApiHarness {
  readonly client: FlowApiClient;
  readonly harnessClient: HarnessConfigApiClient;
  readonly listFlowsMock: ReturnType<typeof vi.fn<() => Promise<FlowSummary[]>>>;
  readonly getFlowMock: ReturnType<typeof vi.fn<(id: string) => Promise<FlowGraph>>>;
  readonly saveFlowMock: ReturnType<
    typeof vi.fn<(graph: FlowGraph) => Promise<FlowGraph>>
  >;
  readonly startRunMock: ReturnType<
    typeof vi.fn<
      (flowId: string, req?: StartRunRequest) => Promise<StartRunResponse>
    >
  >;
  readonly cancelRunMock: ReturnType<
    typeof vi.fn<(runId: string) => Promise<CancelRunResponse>>
  >;
  readonly unsubscribeMock: ReturnType<typeof vi.fn<() => void>>;
  readonly getActiveHandlers: () => RunEventHandlers | null;
}

function createMockApiClient(
  initialFlows: readonly FlowSummary[] = [],
): MockApiHarness {
  let activeHandlers: RunEventHandlers | null = null;
  const unsubscribeMock = vi.fn<() => void>();

  const listFlowsMock = vi
    .fn<() => Promise<FlowSummary[]>>()
    .mockResolvedValue([...initialFlows]);

  const getFlowMock = vi
    .fn<(id: string) => Promise<FlowGraph>>()
    .mockImplementation(() => Promise.resolve(findBuiltInFlowGraphTemplate('tpl_parallel_fanout')));

  const saveFlowMock = vi
    .fn<(graph: FlowGraph) => Promise<FlowGraph>>()
    .mockImplementation((graph) => Promise.resolve(graph));

  const startRunMock = vi
    .fn<(flowId: string, req?: StartRunRequest) => Promise<StartRunResponse>>()
    .mockImplementation((flowId) =>
      Promise.resolve({
        run_id: 'run-test-001',
        flow_id: flowId,
        status: 'Queued',
      }),
    );

  const getRunMock = vi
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
    );

  const cancelRunMock = vi
    .fn<(runId: string) => Promise<CancelRunResponse>>()
    .mockImplementation((runId) =>
      Promise.resolve({
        run_id: runId,
        cancelled: true,
      }),
    );

  const client: FlowApiClient = {
    listFlows: listFlowsMock,
    getFlow: getFlowMock,
    saveFlow: saveFlowMock,
    startRun: startRunMock,
    getRun: getRunMock,
    cancelRun: cancelRunMock,
    assetUrl: (hash: string): string =>
      `http://127.0.0.1:4310/api/assets/${encodeURIComponent(hash)}`,
    fetchAssetText: (): Promise<string> => Promise.resolve(''),
    connectRunEvents: (_runId: string, handlers: RunEventHandlers): (() => void) => {
      activeHandlers = handlers;
      handlers.onStateChange?.('connected');
      return unsubscribeMock;
    },
  };

  const harnessClient: HarnessConfigApiClient = {
    ...createHarnessConfigApiClient('http://127.0.0.1:4310'),
    listFlowGraphTemplates: vi.fn<() => Promise<FlowGraph[]>>().mockResolvedValue([]),
    seedDefaultAgents: vi.fn().mockResolvedValue([]),
  };

  return {
    client,
    harnessClient,
    listFlowsMock,
    getFlowMock,
    saveFlowMock,
    startRunMock,
    cancelRunMock,
    unsubscribeMock,
    getActiveHandlers: (): RunEventHandlers | null => activeHandlers,
  };
}

beforeEach(() => {
  window.localStorage.removeItem(FLOW_WORKSPACES_STORAGE_KEY);
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
  useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_parallel_fanout'));
  useRunTelemetryStore.getState().reset();
  useSessionStore.getState().reset();
  // The starter flows name the starter agents; without them the toolbar counts unknown agents.
  useAgentRosterStore.setState({ agents: createStarterAgents(0) });
});

afterEach(() => {
  cleanup();
  useAgentRosterStore.getState().reset();
  vi.restoreAllMocks();
  Reflect.deleteProperty(globalThis, '__PROMETHEON_DAEMON_ORIGIN__');
});

describe('@prometheon/canvas FlowWorkbench (1440x900 desktop baseline)', () => {
  it('1) renders FlowWorkbench at 1440x900 with toolbar, starter nodes, Valid status, and zero credential fields', async () => {
    expect(CANVAS_READY).toBe(true);
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);

    const savedSummary: FlowSummary = {
      id: 'flow-saved-custom',
      name: 'Custom Saved Flow',
      description: 'Saved flow from daemon',
      node_count: 3,
      edge_count: 2,
      updated_at_ms: 1_700_000_000_000,
    };
    const mockApi = createMockApiClient([savedSummary]);

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
      />,
    );

    // Default landing page is Home (without Parallel Fan-Out or Bounded Loop buttons)
    expect(screen.getByTestId('home-overview-page')).toBeTruthy();
    expect(screen.queryByText('Parallel Fan-Out')).toBeNull();
    expect(screen.queryByText('Bounded Loop')).toBeNull();

    // Navigate to Flows directory, then open active Graph View
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    expect(screen.getByTestId('flows-overview-page')).toBeTruthy();
    expect(screen.queryByTestId('flow-canvas')).toBeNull();
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    expect(screen.getByTestId('flow-workbench')).toBeTruthy();
    expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();
    expect(screen.getByTestId('workbench-toolbar')).toBeTruthy();
    expect(screen.queryByTestId('template-parallel-fanout')).toBeNull();
    expect(screen.queryByTestId('template-bounded-loop')).toBeNull();
    expect(screen.queryByText('Parallel Fan-Out')).toBeNull();
    expect(screen.queryByText('Bounded Loop')).toBeNull();
    expect(screen.getByTestId('flow-canvas')).toBeTruthy();
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );
    expect(screen.getByTestId('toolbar-graph-counts').textContent).toBe(
      '6 nodes · 6 edges',
    );

    // Starter Parallel Fan-Out nodes are rendered on the canvas
    expect(screen.getByTestId('node-card-input-workspace')).toBeTruthy();
    expect(screen.getByTestId('node-card-harness-branch-a')).toBeTruthy();
    expect(screen.getByTestId('node-card-harness-branch-b')).toBeTruthy();

    // Inspector is NOT mounted before a node is selected
    expect(screen.queryByTestId('lazy-inspector-host')).toBeNull();

    // Toolbar omits redundant saved-flows select; saved flows open from the Flows directory
    expect(screen.queryByTestId('toolbar-saved-flows')).toBeNull();
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });

    fireEvent.click(screen.getByTestId('back-to-flows-directory'));
    fireEvent.click(screen.getByTestId('open-created-flow-flow-saved-custom'));
    await waitFor(() => {
      expect(mockApi.getFlowMock).toHaveBeenCalledWith('flow-saved-custom');
    });

    // Zero credentials policy: never render password/API key inputs
    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('2) loads Parallel Fan-Out and Bounded Loop graphs with Forward and animated dashed LoopBack edges without legacy template buttons', async () => {
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
        harnessClient={mockApi.harnessClient}
      />,
    );
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });

    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));
    expect(screen.queryByTestId('template-bounded-loop')).toBeNull();
    expect(screen.queryByTestId('template-parallel-fanout')).toBeNull();

    // Load Bounded Loop graph
    act(() => {
      useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_bounded_loop'));
    });

    const loopState = useFlowGraphStore.getState();
    expect(loopState.flowId).toBe('tpl_bounded_loop');
    expect(loopState.nodes.map((n) => n.id)).toEqual([
      'node-start',
      'input-workspace',
      'input-prompt',
      'loop-controller',
      'harness-loop-body',
      'harness-exit',
      'node-end',
    ]);
    expect(loopState.edges).toHaveLength(8);

    const loopBackEdges = loopState.edges.filter((e) => e.kind === 'LoopBack');
    const forwardEdges = loopState.edges.filter((e) => e.kind === 'Forward');
    expect(loopBackEdges).toHaveLength(1);
    expect(forwardEdges).toHaveLength(7);

    // Verify React Flow edge conversion renders sober carbon Forward vs dashed amber LoopBack
    const firstForward = forwardEdges[0];
    const firstLoopBack = loopBackEdges[0];
    expect(firstForward).toBeDefined();
    expect(firstLoopBack).toBeDefined();
    if (firstForward !== undefined && firstLoopBack !== undefined) {
      const rfForward = toReactFlowEdge(firstForward);
      expect(rfForward.animated).toBe(false);
      expect(rfForward.style?.stroke).toBe('var(--edge-default)');
      expect(toReactFlowEdge(firstForward, { selected: true }).style?.stroke).toBe(
        'var(--edge-active)',
      );
      expect(
        toReactFlowEdge(firstForward, { isInternalLoopEdge: true }).style?.stroke,
      ).toBe('var(--edge-internal)');

      const rfLoopBack = toReactFlowEdge(firstLoopBack);
      expect(rfLoopBack.animated).toBe(false);
      expect(rfLoopBack.label).toBeUndefined();
      expect(rfLoopBack.style?.stroke).toBe('var(--status-warning)');
      expect(rfLoopBack.style?.strokeDasharray).toBe('5 4');

      const rfSelectedLoopBack = toReactFlowEdge(firstLoopBack, {
        selected: true,
      });
      expect(rfSelectedLoopBack.label).toBe('LoopBack');
      expect(rfSelectedLoopBack.style?.stroke).toBe('var(--status-warning)');
      expect(
        toReactFlowEdge(firstForward, { executing: true }).className,
      ).toContain('prometheon-edge-executing');
    }

    expect(screen.getByTestId('node-card-loop-controller')).toBeTruthy();
    expect(screen.getByTestId('node-card-harness-loop-body')).toBeTruthy();
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );
    expect(screen.getByTestId('toolbar-graph-counts').textContent).toBe(
      '7 nodes · 8 edges',
    );

    // Load Parallel Fan-Out graph
    act(() => {
      useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_parallel_fanout'));
    });

    const fanOutState = useFlowGraphStore.getState();
    expect(fanOutState.flowId).toBe('tpl_parallel_fanout');
    expect(fanOutState.nodes).toHaveLength(6);
    expect(fanOutState.edges).toHaveLength(6);
    expect(fanOutState.edges.every((e) => e.kind === 'Forward')).toBe(true);
    expect(screen.getByTestId('toolbar-graph-counts').textContent).toBe(
      '6 nodes · 6 edges',
    );
  });

  it('3) SPEC-001 Scenario 1: rejects Text->Workspace port mismatch and unguarded Forward cycles in ErrorBanner with edge count unchanged', async () => {
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
        harnessClient={mockApi.harnessClient}
      />,
    );
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    // Add a default Input node (emits Text) via palette button
    fireEvent.click(screen.getByTestId('palette-add-input'));
    const addedInput = useFlowGraphStore
      .getState()
      .nodes.find((node) => node.id !== 'input-workspace' && 'Input' in node.kind);
    expect(addedInput).toBeDefined();
    if (addedInput === undefined) {
      return;
    }

    const edgeCountBeforeMismatch = useFlowGraphStore.getState().edges.length;

    // Attempt invalid connection: Text output -> Harness Workspace input
    act(() => {
      const result = handleCanvasConnection(
        {
          source: addedInput.id,
          sourceHandle: CANONICAL_PORTS.INPUT_OUT,
          target: 'harness-branch-a',
          targetHandle: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        },
        'Forward',
      );
      expect(result?.ok).toBe(false);
    });

    expect(useFlowGraphStore.getState().edges).toHaveLength(
      edgeCountBeforeMismatch,
    );
    const mismatchBanner = screen.getByTestId('workbench-error-banner');
    expect(mismatchBanner.textContent).toContain('Connection Rejected');
    expect(mismatchBanner.textContent).toContain(
      'cannot connect Text output to Workspace input',
    );

    // Connect valid Forward edge: harness-branch-a (text) -> harness-branch-b (prompt)
    act(() => {
      const validResult = handleCanvasConnection(
        {
          source: 'harness-branch-a',
          sourceHandle: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          target: 'harness-branch-b',
          targetHandle: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        },
        'Forward',
      );
      expect(validResult?.ok).toBe(true);
    });

    const edgeCountBeforeCycle = useFlowGraphStore.getState().edges.length;
    expect(edgeCountBeforeCycle).toBe(edgeCountBeforeMismatch + 1);
    expect(screen.queryByTestId('workbench-error-banner')).toBeNull();

    // Attempt unguarded cycle: harness-branch-b (text) -> harness-branch-a (prompt) with Forward edge
    act(() => {
      const cycleResult = handleCanvasConnection(
        {
          source: 'harness-branch-b',
          sourceHandle: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          target: 'harness-branch-a',
          targetHandle: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        },
        'Forward',
      );
      expect(cycleResult?.ok).toBe(false);
    });

    expect(useFlowGraphStore.getState().edges).toHaveLength(
      edgeCountBeforeCycle,
    );
    const cycleBanner = screen.getByTestId('workbench-error-banner');
    expect(cycleBanner.textContent).toContain('Unguarded cycle');

    // Attempt invalid LoopBack into non-LoopController node (via LoopBack edge mode toggle)
    fireEvent.click(screen.getByTestId('edge-mode-loopback'));
    expect(
      screen.getByTestId('flow-canvas').getAttribute('data-edge-mode'),
    ).toBe('LoopBack');

    act(() => {
      const badLoopBack = handleCanvasConnection(
        {
          source: 'harness-branch-b',
          sourceHandle: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          target: 'harness-branch-a',
          targetHandle: CANONICAL_PORTS.HARNESS_IN_PROMPT,
        },
        'LoopBack',
      );
      expect(badLoopBack?.ok).toBe(false);
    });

    expect(useFlowGraphStore.getState().edges).toHaveLength(
      edgeCountBeforeCycle,
    );
    expect(screen.getByTestId('workbench-error-banner').textContent).toContain(
      'LoopController feedback port',
    );
  });

  it('4) selecting a node lazily mounts LazyInspectorHost (NodeInspectorDrawer + config editor), edits node, and closing unmounts it', async () => {
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
        harnessClient={mockApi.harnessClient}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    expect(screen.queryByTestId('lazy-inspector-host')).toBeNull();
    expect(screen.queryByTestId('node-inspector-drawer')).toBeNull();

    // Click a node card on the canvas to select it
    fireEvent.click(screen.getByTestId('node-card-harness-branch-a'));

    expect(useFlowGraphStore.getState().selectedNodeId).toBe('harness-branch-a');
    expect(screen.getByTestId('lazy-inspector-host')).toBeTruthy();

    // Wait for React.lazy NodeInspectorDrawer to resolve
    await waitFor(() => {
      expect(screen.getByTestId('node-inspector-drawer')).toBeTruthy();
    });

    // Switch to Configure tab and edit Agent step task override
    fireEvent.click(screen.getByTestId('inspector-host-tab-config'));
    expect(screen.getByTestId('node-config-drawer')).toBeTruthy();

    fireEvent.change(screen.getByLabelText('Task for this step'), {
      target: { value: 'Execute branch A inside worktree.' },
    });
    const updatedNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'harness-branch-a');
    expect(updatedNode).toBeDefined();
    expect(
      updatedNode !== undefined &&
        'Agent' in updatedNode.kind &&
        updatedNode.kind.Agent.overrides?.main_prompt,
    ).toBe('Execute branch A inside worktree.');

    // Switch back to Inspect tab and close the drawer
    fireEvent.click(screen.getByTestId('inspector-host-tab-inspect'));
    await waitFor(() => {
      expect(screen.getByTestId('node-inspector-drawer')).toBeTruthy();
    });

    fireEvent.click(screen.getByRole('button', { name: 'Close drawer' }));

    expect(useFlowGraphStore.getState().selectedNodeId).toBeNull();
    expect(screen.queryByTestId('lazy-inspector-host')).toBeNull();
    expect(screen.queryByTestId('node-inspector-drawer')).toBeNull();
  });

  it('5) clicking Save, Run (with streamed RunEvents), and Cancel updates telemetry badges and invokes API endpoints', async () => {
    useFlowGraphStore
      .getState()
      .loadFlow(
        findBuiltInFlowGraphTemplate('tpl_parallel_fanout', '/tmp/demo-repo'),
      );
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
        harnessClient={mockApi.harnessClient}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    // 1. Save flow -> PUT /api/flows/{id}
    fireEvent.click(screen.getByTestId('toolbar-save'));
    await waitFor(() => {
      expect(mockApi.saveFlowMock).toHaveBeenCalledTimes(1);
    });
    const savedArg = mockApi.saveFlowMock.mock.calls[0]?.[0];
    expect(savedArg?.id).toBe('tpl_parallel_fanout');

    // 2. Verify 422 server validation errors on Save render in ErrorBanner
    mockApi.saveFlowMock.mockRejectedValueOnce(
      new FlowApiError(422, 'validation_failed', 'Flow graph failed validation', [
        {
          UnguardedCycle: {
            nodes: ['harness-branch-a', 'harness-branch-b'],
          },
        },
      ]),
    );
    fireEvent.click(screen.getByTestId('toolbar-save'));
    await waitFor(() => {
      const banner = screen.getByTestId('workbench-error-banner');
      expect(banner.textContent).toContain('Flow graph failed validation');
      expect(banner.textContent).toContain('Unguarded cycle');
    });

    // 3. Click Run -> POST /api/flows/{id}/runs -> beginRun -> connectRunEvents -> applyRunEvent
    fireEvent.click(screen.getByTestId('toolbar-run'));
    await waitFor(() => {
      expect(mockApi.startRunMock).toHaveBeenCalledWith('tpl_parallel_fanout');
    });

    const handlers = mockApi.getActiveHandlers();
    expect(handlers).not.toBeNull();
    expect(screen.getByTestId('toolbar-run-status').textContent).toContain(
      'Queued',
    );

    // Stream simulated RunEvents over the mocked WebSocket handler
    const events: readonly RunEvent[] = [
      {
        RunStateChanged: {
          run_id: 'run-test-001',
          status: 'Running',
          timestamp_unix_ms: 1_700_000_000_100,
          error: null,
        },
      },
      {
        NodeStateChanged: {
          run_id: 'run-test-001',
          node_id: 'harness-branch-a',
          status: 'Running',
          iteration: 1,
          timestamp_unix_ms: 1_700_000_000_200,
          error: null,
        },
      },
      {
        NodeTelemetry: {
          run_id: 'run-test-001',
          node_id: 'harness-branch-a',
          iteration: 1,
          token_usage: { input_tokens: 320, output_tokens: 80 },
          run_tokens: { input_tokens: 500, output_tokens: 150 },
          quota_status: {
            Warning: { message: '85% subscription quota reached' },
          },
        },
      },
    ];

    act(() => {
      for (const event of events) {
        handlers?.onEvent(event);
      }
    });

    expect(screen.getByTestId('toolbar-run-status').textContent).toContain(
      'Running',
    );
    expect(screen.getByTestId('toolbar-run-tokens').textContent).toContain(
      '500 in',
    );
    expect(screen.getByTestId('toolbar-run-tokens').textContent).toContain(
      '150 out',
    );
    expect(screen.getByTestId('toolbar-run-tokens').textContent).toContain(
      '650 tok',
    );
    expect(screen.getByTestId('node-status-harness-branch-a').textContent).toBe(
      'Running',
    );
    expect(screen.getByTestId('node-tokens-harness-branch-a').textContent).toBe(
      '400 tok',
    );
    expect(
      screen.getByTestId('node-quota-harness-branch-a').textContent,
    ).toContain('Quota Warning');

    // 4. Click Cancel -> POST /api/runs/{id}/cancel
    const cancelButton = screen.getByTestId('toolbar-cancel');
    expect(cancelButton.hasAttribute('disabled')).toBe(false);

    fireEvent.click(cancelButton);
    await waitFor(() => {
      expect(mockApi.cancelRunMock).toHaveBeenCalledWith('run-test-001');
    });

    await waitFor(() => {
      expect(screen.getByTestId('toolbar-run-status').textContent).toContain(
        'Cancelled',
      );
    });
  });

  it('resolves runtime API base URL cleanly from window origin and global daemon origin without unsafe casts', () => {
    // Browser mode uses window.location.origin when served over http(s)
    expect(resolveApiBaseUrl()).toBe(window.location.origin);

    // Tauri WebView runtime injection via globalThis.__PROMETHEON_DAEMON_ORIGIN__ takes priority
    Object.defineProperty(globalThis, '__PROMETHEON_DAEMON_ORIGIN__', {
      value: 'http://127.0.0.1:48123/',
      configurable: true,
      writable: true,
    });
    expect(resolveApiBaseUrl()).toBe('http://127.0.0.1:48123');
  });

  it('7) renders left sidebar with all 6 navigation items, routes across all workspace pages, returns to Flows, and toggles collapse/expand', async () => {
    const mockApi = createMockApiClient();
    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
      />,
    );
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });

    const sidebar = screen.getByTestId('app-sidebar');
    expect(sidebar.getAttribute('data-collapsed')).toBe('false');

    // All 6 primary navigation items render in exact order
    const navItems = [
      { testId: 'nav-item-home', label: 'Home', pageTestId: 'page-home' },
      {
        testId: 'nav-item-dashboard',
        label: 'Dashboard',
        pageTestId: 'page-dashboard',
      },
      { testId: 'nav-item-watch', label: 'Watch', pageTestId: 'page-watch' },
      { testId: 'nav-item-agents', label: 'Agents', pageTestId: 'page-agents' },
      {
        testId: 'nav-item-library',
        label: 'Library',
        pageTestId: 'page-library',
      },
    ] as const;

    for (const item of navItems) {
      const button = screen.getByTestId(item.testId);
      expect(button.textContent).toContain(item.label);
    }
    expect(screen.getByTestId('nav-item-flows').textContent).toContain('Flows');
    expect(
      screen.getByTestId('nav-item-home').getAttribute('aria-current'),
    ).toBe('page');

    // Click each non-Flows nav item and verify its workspace page mounts
    for (const item of navItems) {
      fireEvent.click(screen.getByTestId(item.testId));
      expect(screen.getByTestId(item.pageTestId)).toBeTruthy();
      expect(screen.queryByTestId('flow-canvas')).toBeNull();
      expect(
        screen.getByTestId(item.testId).getAttribute('aria-current'),
      ).toBe('page');
      // Zero credentials policy on every workspace page
      expect(container.querySelector('input[type="password"]')).toBeNull();
    }

    // Click Flows to open FlowsOverviewPage, then open active Graph View
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    expect(screen.getByTestId('flows-overview-page')).toBeTruthy();
    expect(screen.queryByTestId('page-library')).toBeNull();
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));
    expect(screen.getByTestId('flow-canvas')).toBeTruthy();

    // Toggle sidebar collapse and expand
    const toggleBtn = screen.getByTestId('sidebar-toggle');
    expect(toggleBtn.getAttribute('aria-label')).toBe('Collapse sidebar');
    fireEvent.click(toggleBtn);
    expect(sidebar.getAttribute('data-collapsed')).toBe('true');
    expect(toggleBtn.getAttribute('aria-label')).toBe('Expand sidebar');

    fireEvent.click(toggleBtn);
    expect(sidebar.getAttribute('data-collapsed')).toBe('false');
    expect(toggleBtn.getAttribute('aria-label')).toBe('Collapse sidebar');
  });

  it('8) Projects Browser adds a local Git project (zero credentials) via useProjectStore, selects it, applies its repo path to Workspace InputNode, and removes it', async () => {
    const mockApi = createMockApiClient();
    const storedProjects: Project[] = [];
    const mockSpec002Client: Spec002ApiClient = {
      ...createSpec002ApiClient('http://127.0.0.1:4310'),
      listProjects: vi.fn(() => Promise.resolve([...storedProjects])),
      listAgents: vi.fn(() => Promise.resolve([])),
      createProject: vi.fn((req: CreateProjectRequest) => {
        const created: Project = {
          id: `prj_${String(storedProjects.length + 1)}`,
          name: req.name,
          description: req.description,
          root_path: req.root_path,
          asset_output_subdir: req.asset_output_subdir ?? 'outputs',
          linked_folders: [],
          core_instruction: '',
          created_at_utc_ms: 1_700_000_000_000,
          updated_at_utc_ms: 1_700_000_000_000,
        };
        storedProjects.push(created);
        return Promise.resolve(created);
      }),
      getProject: vi.fn((id: string) => {
        const found = storedProjects.find((p) => p.id === id);
        if (found === undefined) {
          return Promise.reject(new Error(`Missing project ${id}`));
        }
        return Promise.resolve(found);
      }),
      listProjectSpecs: vi.fn(() => Promise.resolve([])),
      listProjectFlows: vi.fn(() => Promise.resolve([])),
      listProjectRagStrategies: vi.fn(() => Promise.resolve([])),
      deleteProject: vi.fn((id: string) => {
        const idx = storedProjects.findIndex((p) => p.id === id);
        if (idx >= 0) {
          storedProjects.splice(idx, 1);
        }
        return Promise.resolve();
      }),
    };

    const { container } = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
        spec002Client={mockSpec002Client}
      />,
    );
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });

    expect(screen.getByTestId('projects-browser')).toBeTruthy();

    // Open inline Add Project form
    fireEvent.click(screen.getByTestId('projects-add-toggle'));
    expect(screen.getByTestId('project-add-form')).toBeTruthy();
    expect(container.querySelector('input[type="password"]')).toBeNull();

    // Fill out Project Name + Local Git Repo Path and submit
    fireEvent.change(screen.getByTestId('project-name-input'), {
      target: { value: 'Alpha Service' },
    });
    fireEvent.change(screen.getByTestId('project-path-input'), {
      target: { value: '/workspace/alpha-service' },
    });
    fireEvent.click(screen.getByTestId('project-add-submit'));

    // Form closes and new project is added and selected via useProjectStore
    await waitFor(() => {
      expect(screen.queryByTestId('project-add-form')).toBeNull();
    });
    const addedProject = useProjectStore
      .getState()
      .projects.find((project) => project.name === 'Alpha Service');
    expect(addedProject).toBeDefined();
    if (addedProject === undefined) {
      return;
    }

    const projectRow = screen.getByTestId(`project-item-${addedProject.id}`);
    expect(projectRow.getAttribute('data-active')).toBe('true');
    expect(projectRow.textContent).toContain('/workspace/alpha-service');

    // Navigate away to Home, re-select the project in Projects Browser, then click "Apply Repo" to update active Workspace InputNode and return to Flows
    fireEvent.click(screen.getByTestId('nav-item-home'));
    expect(screen.getByTestId('page-home')).toBeTruthy();

    fireEvent.click(within(projectRow).getByRole('button', { name: /Alpha Service/i }));
    await waitFor(() => {
      expect(screen.getByTestId(`project-apply-repo-${addedProject.id}`)).toBeTruthy();
    });
    fireEvent.click(screen.getByTestId(`project-apply-repo-${addedProject.id}`));

    expect(screen.getByTestId('flow-canvas')).toBeTruthy();
    const workspaceInput = useFlowGraphStore
      .getState()
      .nodes.find((node) => node.id === 'input-workspace');
    expect(workspaceInput).toBeDefined();
    if (
      workspaceInput !== undefined &&
      'Input' in workspaceInput.kind &&
      workspaceInput.kind.Input.value !== 'Skip' &&
      'Workspace' in workspaceInput.kind.Input.value
    ) {
      expect(workspaceInput.kind.Input.value.Workspace.repo_root).toBe(
        '/workspace/alpha-service',
      );
    }

    // Remove the custom project cleanly via useProjectStore
    fireEvent.click(screen.getByTestId(`project-remove-${addedProject.id}`));
    await waitFor(() => {
      expect(screen.queryByTestId(`project-item-${addedProject.id}`)).toBeNull();
    });
    expect(
      useProjectStore
        .getState()
        .projects.some((project) => project.id === addedProject.id),
    ).toBe(false);
  });

  it('9) Bounded Loop renders LoopPackageContainer grid, packages Iterative Harness inside while keeping Exit Summary outside, and + Add Step packages a 2nd step validly', async () => {
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
        harnessClient={mockApi.harnessClient}
      />,
    );
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    // Load Bounded Loop graph
    act(() => {
      useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_bounded_loop'));
    });

    // LoopPackageContainer renders its execution grid and packages 1 step
    expect(screen.getByTestId('loop-package-grid-loop-controller')).toBeTruthy();
    expect(
      screen.getByTestId('loop-step-count-loop-controller').textContent,
    ).toBe('1 step packaged');
    expect(screen.getByTestId('node-card-harness-loop-body')).toBeTruthy();
    expect(screen.getByTestId('node-card-harness-exit')).toBeTruthy();

    const initialState = useFlowGraphStore.getState();
    const initialGroups = detectLoopExecutionGroups(
      initialState.nodes,
      initialState.edges,
    );
    expect(initialGroups).toHaveLength(1);
    const loopGroup = initialGroups[0];
    expect(loopGroup?.loopNodeId).toBe('loop-controller');
    expect(loopGroup?.memberNodeIds).toEqual(['harness-loop-body']);
    expect(loopGroup?.memberNodeIds.includes('harness-exit')).toBe(false);

    // Verify edge z-index elevation for internal vs external edges
    const internalContinueEdge = initialState.edges.find(
      (edge) => edge.id === 'edge-loop-continue',
    );
    const externalExitEdge = initialState.edges.find(
      (edge) => edge.id === 'edge-loop-exit',
    );
    const loopBackEdge = initialState.edges.find(
      (edge) => edge.kind === 'LoopBack',
    );
    expect(internalContinueEdge).toBeDefined();
    expect(externalExitEdge).toBeDefined();
    expect(loopBackEdge).toBeDefined();
    if (
      internalContinueEdge !== undefined &&
      externalExitEdge !== undefined &&
      loopBackEdge !== undefined
    ) {
      expect(
        toReactFlowEdge(internalContinueEdge, { isInternalLoopEdge: true })
          .zIndex,
      ).toBe(20);
      expect(
        toReactFlowEdge(externalExitEdge, { isInternalLoopEdge: false }).zIndex,
      ).toBe(15);
      expect(toReactFlowEdge(loopBackEdge).zIndex).toBe(20);
    }

    // Click "+ Add Step" inside LoopPackageContainer to package a 2nd step cleanly
    fireEvent.click(screen.getByTestId('loop-add-step-loop-controller'));

    expect(
      screen.getByTestId('loop-step-count-loop-controller').textContent,
    ).toBe('2 steps packaged');
    // The new step still needs an agent and a step: the toolbar counts what the header counts.
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      '2 errors',
    );

    const updatedState = useFlowGraphStore.getState();
    expect(updatedState.validationErrors).toHaveLength(0);
    const updatedGroups = detectLoopExecutionGroups(
      updatedState.nodes,
      updatedState.edges,
    );
    expect(updatedGroups[0]?.memberNodeIds).toHaveLength(2);
    expect(updatedGroups[0]?.memberNodeIds.includes('harness-exit')).toBe(false);
  });

  it('10) renders visual ⇄ ▷ Router node inside packaged loops, routes continue/LoopBack via Router, and selects loop controller on click', async () => {
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
        harnessClient={mockApi.harnessClient}
      />,
    );
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    act(() => {
      useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_bounded_loop'));
    });

    const routerEl = screen.getByTestId('visual-loop-router-loop-controller');
    expect(routerEl.textContent).toContain('⇄ ▷ Router');
    expect(useFlowGraphStore.getState().selectedNodeId).toBeNull();

    // Clicking visual Router selects loop-controller and opens its inspector
    fireEvent.click(routerEl);
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('loop-controller');
    expect(screen.getByTestId('lazy-inspector-host')).toBeTruthy();

    // Verify continue & LoopBack edges route through __visual_loop_router__loop-controller
    const loopGraph = useFlowGraphStore.getState().toFlowGraph();
    const groups = detectLoopExecutionGroups(loopGraph.nodes, loopGraph.edges);
    const loopGroupMap = new Map(groups.map((g) => [g.loopNodeId, g] as const));
    const loopParentMap = new Map(
      groups.flatMap((g) =>
        g.memberNodeIds.map((memberId) => [memberId, g] as const),
      ),
    );
    const internalIds = new Set(groups.flatMap((g) => g.internalEdgeIds));

    const topology = buildFlowCanvasTopology({
      graph: loopGraph,
      turnContainers: [],
      endTerminationTurnId: null,
      loopGroups: groups,
      loopGroupByControllerId: loopGroupMap,
      loopParentMap,
      internalLoopEdgeIds: internalIds,
      availableAgents: [],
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

    const routerNode = topology.rfNodes.find(
      (n) => n.id === '__visual_loop_router__loop-controller',
    );
    expect(routerNode).toBeDefined();
    expect(routerNode?.parentId).toBe('loop-controller');
    expect(routerNode?.selectable).toBe(false);
    expect(routerNode?.draggable).toBe(false);

    const continueEdge = topology.rfEdges.find(
      (e) => e.id === 'edge-loop-continue',
    );
    expect(continueEdge?.source).toBe('__visual_loop_router__loop-controller');
    expect(continueEdge?.sourceHandle).toBe('router-out');
    expect(continueEdge?.target).toBe('harness-loop-body');
    expect(continueEdge?.style?.stroke).toBe('var(--edge-internal)');
    expect(continueEdge?.style?.strokeDasharray).toBe('4 3');

    const feedbackEdge = topology.rfEdges.find(
      (e) => e.id === 'edge-loop-feedback',
    );
    expect(feedbackEdge?.target).toBe('__visual_loop_router__loop-controller');
    expect(feedbackEdge?.targetHandle).toBe('router-feedback');
    expect(feedbackEdge?.label).toBeUndefined();
    expect(feedbackEdge?.style?.stroke).toBe('var(--status-warning)');
    expect(feedbackEdge?.style?.strokeOpacity).toBe(0.5);
    expect(feedbackEdge?.style?.strokeDasharray).toBe('4 4');
  });

  it('9) Run asks for a folder via FolderPickerModal when a flow has no Workspace input, sends workspace_root, and remembers it', async () => {
    const base = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
    const noWsFlow: FlowGraph = {
      ...base,
      id: 'flow-no-ws-ui',
      nodes: base.nodes.filter((n) => n.id !== 'input-workspace'),
      edges: base.edges.filter((e) => e.source_node !== 'input-workspace'),
    };
    useFlowGraphStore.getState().loadFlow(noWsFlow);

    const mockApi = createMockApiClient();
    const browseDirectory = vi
      .fn<(path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>>()
      .mockImplementation((path) =>
        Promise.resolve(
          path === '/Users/dev/picked-repo' || path === '/Users/dev/other-repo'
            ? { current_path: path, parent_path: '/Users/dev', is_writable_on_disk: true, git_branch: 'main', shortcuts: [], entries: [] }
            : {
                current_path: '/Users/dev',
                parent_path: '/Users',
                is_writable_on_disk: true,
                git_branch: null,
                shortcuts: [],
                entries: [
                  { name: 'picked-repo', path: '/Users/dev/picked-repo', is_writable_on_disk: true, git_branch: 'main', is_hidden: false },
                  { name: 'other-repo', path: '/Users/dev/other-repo', is_writable_on_disk: true, git_branch: 'main', is_hidden: false },
                ],
              },
        ),
      );
    const spec003Client: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      browseDirectory,
      checkDirectory: vi
        .fn<(path: string) => Promise<CheckDirectoryResponse>>()
        .mockImplementation((path) => Promise.resolve({ canonical_path: path, is_writable_on_disk: true, git_branch: 'main' })),
    };

    render(<FlowWorkbench apiBaseUrl="http://127.0.0.1:4310" apiClient={mockApi.client} spec003Client={spec003Client} />);
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));
    expect(screen.queryByRole('button', { name: /^Change run folder/ })).toBeNull();

    fireEvent.click(screen.getByTestId('toolbar-run'));
    const picker = await screen.findByTestId('folder-picker-modal');
    expect(mockApi.startRunMock).not.toHaveBeenCalled();

    fireEvent.click(await within(picker).findByTestId('folder-picker-enter-picked-repo'));
    await waitFor(() => {
      expect(browseDirectory).toHaveBeenCalledWith('/Users/dev/picked-repo', false);
      expect(within(picker).getByTestId('folder-picker-confirm').hasAttribute('disabled')).toBe(false);
    });
    fireEvent.click(within(picker).getByTestId('folder-picker-confirm'));

    await waitFor(() => {
      expect(mockApi.startRunMock).toHaveBeenCalledWith('flow-no-ws-ui', { workspace_root: '/Users/dev/picked-repo' });
    });
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();
    expect(getRememberedFlowWorkspace('flow-no-ws-ui')).toBe('/Users/dev/picked-repo');

    const changeFolderBtn = screen.getByRole('button', { name: 'Change run folder: picked-repo' });
    expect(changeFolderBtn.textContent).toBe('picked-repo');
    expect(changeFolderBtn.getAttribute('title')).toBe('/Users/dev/picked-repo');
    expect(changeFolderBtn.querySelector('span')?.className).toContain('min-w-0');

    act(() => {
      useRunTelemetryStore.getState().applyRunEvent({
        RunStateChanged: { run_id: 'run-test-001', status: 'Succeeded', timestamp_unix_ms: Date.now(), error: null },
      });
    });

    fireEvent.click(changeFolderBtn);
    const changePicker = await screen.findByTestId('folder-picker-modal');
    await waitFor(() => {
      expect(browseDirectory).toHaveBeenLastCalledWith('/Users/dev/picked-repo', false);
    });
    fireEvent.click(within(changePicker).getByTestId('folder-picker-up'));
    fireEvent.click(await within(changePicker).findByTestId('folder-picker-enter-other-repo'));
    await waitFor(() => {
      expect(browseDirectory).toHaveBeenLastCalledWith('/Users/dev/other-repo', false);
      expect(within(changePicker).getByTestId('folder-picker-confirm').hasAttribute('disabled')).toBe(false);
    });
    fireEvent.click(within(changePicker).getByTestId('folder-picker-confirm'));

    await waitFor(() => {
      expect(screen.queryByTestId('folder-picker-modal')).toBeNull();
    });
    expect(mockApi.startRunMock).toHaveBeenCalledTimes(1);
    expect(getRememberedFlowWorkspace('flow-no-ws-ui')).toBe('/Users/dev/other-repo');
    expect(screen.getByRole('button', { name: 'Change run folder: other-repo' }).textContent).toBe('other-repo');

    fireEvent.click(screen.getByTestId('toolbar-run'));
    await waitFor(() => {
      expect(mockApi.startRunMock).toHaveBeenCalledTimes(2);
      expect(mockApi.startRunMock).toHaveBeenLastCalledWith('flow-no-ws-ui', { workspace_root: '/Users/dev/other-repo' });
    });
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();

    act(() => {
      useRunTelemetryStore.getState().applyRunEvent({
        RunStateChanged: { run_id: 'run-test-001', status: 'Succeeded', timestamp_unix_ms: Date.now(), error: null },
      });
    });
    mockApi.startRunMock.mockRejectedValueOnce(
      new FlowApiError(422, 'unprocessable', 'workspace missing', []),
    );
    fireEvent.click(screen.getByTestId('toolbar-run'));
    await waitFor(() => {
      expect(getRememberedFlowWorkspace('flow-no-ws-ui')).toBeNull();
      expect(screen.queryByRole('button', { name: /^Change run folder/ })).toBeNull();
    });
  });

  it('11) multi-turn shared node renders "also in <Step>" badge across turns, highlights siblings on hover, and edits turn_tasks in inspector (1440x900)', async () => {
    const mockApi = createMockApiClient();
    const multiTurnFlow: FlowGraph = {
      id: 'flow-multi-turn-canvas03',
      name: 'Multi-Turn Shared Agent',
      description: 'Tests shared multi-turn instances',
      nodes: [
        {
          id: 'node-start',
          label: 'Start',
          position: { x: 40, y: 120 },
          kind: { Start: {} },
          ...createDefaultPortsForKind({ Start: {} }),
        },
        {
          id: 'agent-arch',
          label: 'Architect',
          position: { x: 240, y: 100 },
          kind: {
            Agent: {
              agent_id: 'agt_arch',
              overrides: null,
              output_globs: [],
              required_output: null,
            },
          },
          ...createDefaultPortsForKind({
            Agent: { agent_id: 'agt_arch', overrides: null, output_globs: [], required_output: null },
          }),
          ui_meta: {
            turn_id: 'turn_spec',
            turn_tasks: [
              { turn_id: 'turn_spec', task_prompt: 'Write architecture spec', output_kind: 'Text' },
              { turn_id: 'turn_review', task_prompt: 'Audit diff against spec', output_kind: 'Verdict' },
            ],
          },
        },
        {
          id: 'agent-builder',
          label: 'Builder',
          position: { x: 560, y: 100 },
          kind: {
            Agent: {
              agent_id: 'agt_builder',
              overrides: null,
              output_globs: [],
              required_output: null,
            },
          },
          ...createDefaultPortsForKind({
            Agent: { agent_id: 'agt_builder', overrides: null, output_globs: [], required_output: null },
          }),
          ui_meta: { turn_id: 'turn_build' },
        },
        {
          id: 'node-end',
          label: 'End',
          position: { x: 960, y: 120 },
          kind: { End: {} },
          inputs: [],
          outputs: [],
        },
      ],
      edges: [
        {
          id: 'e-arch-build',
          source_node: 'agent-arch',
          source_port: 'text',
          target_node: 'agent-builder',
          target_port: 'prompt',
          kind: 'Forward',
          interaction: 'OutputHandoff',
        },
      ],
      ui_meta: {
        is_template: false,
        turns: [
          { id: 'turn_spec', title: '1 Spec', description: 'Spec', order_index: 1 },
          { id: 'turn_build', title: '2 Build', description: 'Build', order_index: 2 },
          { id: 'turn_review', title: '3 Review', description: 'Review', order_index: 3 },
        ],
      },
    };
    useFlowGraphStore.getState().loadFlow(multiTurnFlow);

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    const primaryAlsoIn = screen.getByTestId('node-also-in-badge-agent-arch');
    const secondaryAlsoIn = screen.getByTestId('node-also-in-badge-agent-arch::turn::turn_review');
    expect(primaryAlsoIn.textContent).toContain('also in 3 Review');
    expect(secondaryAlsoIn.textContent).toContain('also in 1 Spec');

    const canvas = screen.getByTestId('flow-canvas');
    const secondaryWrapper = canvas.querySelector('[data-instance-id="agent-arch::turn::turn_review"]');
    const primaryWrapper = canvas.querySelector('[data-instance-id="agent-arch"]');
    expect(primaryWrapper?.getAttribute('data-same-agent-highlight')).toBe('false');
    expect(secondaryWrapper?.getAttribute('data-same-agent-highlight')).toBe('false');

    const secondaryRfNode = secondaryWrapper?.closest('.react-flow__node') ?? null;
    expect(secondaryRfNode).not.toBeNull();
    if (secondaryRfNode !== null) {
      fireEvent.mouseEnter(secondaryRfNode);
      expect(primaryWrapper?.getAttribute('data-same-agent-highlight')).toBe('true');
      expect(secondaryWrapper?.getAttribute('data-same-agent-highlight')).toBe('true');
      fireEvent.mouseLeave(secondaryRfNode);
      expect(primaryWrapper?.getAttribute('data-same-agent-highlight')).toBe('false');
    }

    // Open inspector -> Details tab -> edit per-turn turn_tasks
    const archCard = screen.getAllByTestId('node-card-agent-arch')[0];
    expect(archCard).toBeDefined();
    if (archCard !== undefined) {
      fireEvent.click(archCard);
    }
    const detailsTab = await screen.findByTestId('inspector-tab-details');
    fireEvent.click(detailsTab);
    expect(screen.getByTestId('inspector-turn-tasks-panel')).toBeTruthy();

    const reviewPrompt = screen.getByTestId('inspector-turn-task-prompt-turn_review');
    const reviewOutput = screen.getByTestId('inspector-turn-task-output-turn_review');
    fireEvent.change(reviewPrompt, { target: { value: 'Verify security and types' } });
    fireEvent.change(reviewOutput, { target: { value: 'Code' } });

    const updatedArch = useFlowGraphStore.getState().nodes.find((n) => n.id === 'agent-arch');
    const updatedReviewTask = updatedArch?.ui_meta?.turn_tasks?.find((t) => t.turn_id === 'turn_review');
    expect(updatedReviewTask?.task_prompt).toBe('Verify security and types');
    expect(updatedReviewTask?.output_kind).toBe('Code');
  });

  it('12) selecting eligible nodes in a turn and clicking Group as loop wraps them in a LoopController (1440x900)', () => {
    const mockApi = createMockApiClient();
    const twoAgentStepFlow: FlowGraph = {
      id: 'flow-group-loop-canvas03',
      name: 'Group As Loop Flow',
      description: 'Two agents in one turn',
      nodes: [
        {
          id: 'node-start',
          label: 'Start',
          position: { x: 40, y: 120 },
          kind: { Start: {} },
          ...createDefaultPortsForKind({ Start: {} }),
        },
        {
          id: 'agent-one',
          label: 'Coder',
          position: { x: 240, y: 100 },
          kind: {
            Agent: { agent_id: 'agt_coder', overrides: null, output_globs: [], required_output: null },
          },
          ...createDefaultPortsForKind({
            Agent: { agent_id: 'agt_coder', overrides: null, output_globs: [], required_output: null },
          }),
          ui_meta: { turn_id: 'turn_1' },
        },
        {
          id: 'agent-two',
          label: 'Reviewer',
          position: { x: 500, y: 100 },
          kind: {
            Agent: { agent_id: 'agt_reviewer', overrides: null, output_globs: [], required_output: null },
          },
          ...createDefaultPortsForKind({
            Agent: { agent_id: 'agt_reviewer', overrides: null, output_globs: [], required_output: null },
          }),
          ui_meta: { turn_id: 'turn_1' },
        },
        {
          id: 'node-end',
          label: 'End',
          position: { x: 820, y: 120 },
          kind: { End: {} },
          inputs: [],
          outputs: [],
        },
      ],
      edges: [],
      ui_meta: {
        is_template: false,
        turns: [{ id: 'turn_1', title: '1 Build', description: 'Build', order_index: 1 }],
      },
    };
    useFlowGraphStore.getState().loadFlow(twoAgentStepFlow);

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    const groupBtn = screen.getByTestId('toolbar-group-as-loop-btn');
    expect(groupBtn.hasAttribute('disabled')).toBe(true);

    fireEvent.click(screen.getByTestId('node-card-agent-one'));
    fireEvent.click(screen.getByTestId('node-card-agent-two'), { shiftKey: true });
    expect(groupBtn.hasAttribute('disabled')).toBe(false);

    fireEvent.click(groupBtn);
    const loopNode = useFlowGraphStore.getState().nodes.find((n) => 'LoopController' in n.kind);
    expect(loopNode).toBeDefined();
    expect(loopNode?.ui_meta?.loop_member_ids).toEqual(['agent-one', 'agent-two']);
    expect(screen.getByTestId(`loop-package-grid-${loopNode!.id}`)).toBeTruthy();
  });

  it('13) supports Undo and Redo via toolbar buttons and Ctrl+Shift+Z guarded by isEditableElementFocused, plus last-instance delete confirmation (1440x900)', () => {
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));
    fireEvent.click(screen.getByTestId('flows-open-active-graph'));

    const undoBtn = screen.getByTestId('toolbar-undo-btn');
    const redoBtn = screen.getByTestId('toolbar-redo-btn');
    const toggleTalkBtn = screen.getByTestId('toolbar-toggle-talk-lines');
    const canvas = screen.getByTestId('flow-canvas');

    expect(undoBtn.hasAttribute('disabled')).toBe(true);
    expect(redoBtn.hasAttribute('disabled')).toBe(true);
    expect(canvas.getAttribute('data-hide-talk-lines')).toBe('false');
    fireEvent.click(toggleTalkBtn);
    expect(canvas.getAttribute('data-hide-talk-lines')).toBe('true');

    const initialCount = useFlowGraphStore.getState().nodes.length;
    const firstAgent = useFlowGraphStore.getState().nodes.find((n) => 'Agent' in n.kind || 'Harness' in n.kind);
    expect(firstAgent).toBeDefined();
    let duplicatedId: string | null = null;
    act(() => {
      const dup = useFlowGraphStore.getState().duplicateNode(firstAgent!.id);
      duplicatedId = dup?.id ?? null;
    });
    expect(duplicatedId).not.toBeNull();
    expect(useFlowGraphStore.getState().nodes).toHaveLength(initialCount + 1);
    expect(undoBtn.hasAttribute('disabled')).toBe(false);
    expect(redoBtn.hasAttribute('disabled')).toBe(true);

    // Toolbar Undo -> Redo
    fireEvent.click(undoBtn);
    expect(useFlowGraphStore.getState().nodes).toHaveLength(initialCount);
    expect(redoBtn.hasAttribute('disabled')).toBe(false);

    fireEvent.click(redoBtn);
    expect(useFlowGraphStore.getState().nodes).toHaveLength(initialCount + 1);
    expect(redoBtn.hasAttribute('disabled')).toBe(true);

    // Undo again, then verify Ctrl+Shift+Z is ignored while an input is focused
    fireEvent.click(undoBtn);
    expect(useFlowGraphStore.getState().nodes).toHaveLength(initialCount);
    const flowNameInput = screen.getByTestId('toolbar-flow-name');
    flowNameInput.focus();
    fireEvent.keyDown(flowNameInput, { key: 'Z', ctrlKey: true, shiftKey: true });
    expect(useFlowGraphStore.getState().nodes).toHaveLength(initialCount);
    expect(redoBtn.hasAttribute('disabled')).toBe(false);

    // Blur input -> Ctrl+Shift+Z triggers Redo
    flowNameInput.blur();
    fireEvent.keyDown(window, { key: 'Z', ctrlKey: true, shiftKey: true });
    expect(useFlowGraphStore.getState().nodes).toHaveLength(initialCount + 1);
    expect(redoBtn.hasAttribute('disabled')).toBe(true);

    // Selecting the step agent and pressing Delete prompts last-instance confirmation
    fireEvent.click(screen.getByTestId(`node-card-${duplicatedId!}`));
    fireEvent.keyDown(window, { key: 'Delete' });
    expect(screen.getByTestId('flow-last-instance-delete-confirm')).toBeTruthy();
    fireEvent.click(screen.getByTestId('flow-last-instance-delete-accept'));
    expect(screen.queryByTestId('flow-last-instance-delete-confirm')).toBeNull();
    expect(useFlowGraphStore.getState().nodes).toHaveLength(initialCount);
  });

  it('14) gives the session store its event stream client, so a frame on the session socket reaches a live line, and takes it back on unmount (LIVE-06)', async () => {
    class Socket implements EventWebSocketLike {
      readyState = 0;
      private readonly listeners = new Map<string, Array<(event: unknown) => void>>();
      constructor(readonly url: string) {}
      send(): void {}
      close(): void { this.readyState = 3; }
      addEventListener(type: string, listener: (event: unknown) => void): void { this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]); }
      fire(type: string, event: unknown): void { act(() => { for (const l of this.listeners.get(type) ?? []) l(event); }); }
    }
    const sockets: Socket[] = [];
    const streamClient = createEventStreamClient({ baseUrl: 'http://127.0.0.1:4310', webSocketFactory: (url) => { const s = new Socket(url); sockets.push(s); return s; } });
    const session = makeSession({ id: 'ses_wb', status: 'Running', turns: [makeTurn({ id: 'trn_wb', session_id: 'ses_wb', status: 'Running', agents: [makeExec({ agent_id: 'agt_wb', agent_name: 'Builder', status: 'Running' })] })] });
    const spec003Client: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      listSessions: vi.fn(async () => [session]), listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })), listSessionInvocations: vi.fn(async () => []),
    };
    const view = render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310" apiClient={{ ...createMockApiClient().client, eventStreamClient: () => streamClient }} spec003Client={spec003Client}
        renderSessionWorkspace={(s) => <TurnView session={s} agents={[]} flows={[]} selectedTurnId="trn_wb" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />}
      />,
    );
    expect(useSessionStore.getState().eventStreamClient).toBe(streamClient);
    await waitFor(() => { expect(useSessionStore.getState().sessions.map((s) => s.id)).toContain('ses_wb'); });
    act(() => { useNavigationStore.getState().openSession('ses_wb', 'turn'); });
    const socket = sockets.find((s) => s.url.endsWith('/ws/sessions/ses_wb'));
    if (socket === undefined) throw new Error('the session socket did not open');
    socket.fire('open', {});
    const frame = (seq: number, payload: unknown): void => { socket.fire('message', { data: JSON.stringify({ seq, ts_utc_ms: 1, session_id: 'ses_wb', invocation_id: 'inv_wb', payload }) }); };
    // The replay is empty: the daemon says at once that it is over.
    frame(0, { type: 'replay_done' });
    frame(1, { stream: 'session', event: { type: 'invocation_started', invocation_id: 'inv_wb', turn_id: 'trn_wb', agent_id: 'agt_wb', run_id: 'run_wb', node_id: 'n_wb' } });
    frame(0, { type: 'progress', state: { kind: 'thinking' }, telemetry: 'unreported', elapsed_ms: 2_000 });
    expect(screen.getByTestId('live-activity-inv_wb').textContent).toBe('Thinking · 0:02');

    view.unmount();
    expect(useSessionStore.getState().eventStreamClient).toBeNull();
    expect(socket.readyState).toBe(3);
  });
});

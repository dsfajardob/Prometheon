import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CANONICAL_PORTS } from '@prometheon/contracts';
import type {
  CancelRunResponse,
  FlowGraph,
  FlowSummary,
  RunDetailsResponse,
  RunEvent,
  StartRunResponse,
} from '@prometheon/contracts';
import {
  FlowApiError,
  createParallelFanOutFlow,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type { FlowApiClient, RunEventHandlers } from '@prometheon/domain';
import {
  CANVAS_READY,
  FlowWorkbench,
  handleCanvasConnection,
  resolveApiBaseUrl,
  toReactFlowEdge,
} from './index';

interface MockApiHarness {
  readonly client: FlowApiClient;
  readonly listFlowsMock: ReturnType<typeof vi.fn<() => Promise<FlowSummary[]>>>;
  readonly getFlowMock: ReturnType<typeof vi.fn<(id: string) => Promise<FlowGraph>>>;
  readonly saveFlowMock: ReturnType<
    typeof vi.fn<(graph: FlowGraph) => Promise<FlowGraph>>
  >;
  readonly startRunMock: ReturnType<
    typeof vi.fn<(flowId: string) => Promise<StartRunResponse>>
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
    .mockImplementation(() => Promise.resolve(createParallelFanOutFlow()));

  const saveFlowMock = vi
    .fn<(graph: FlowGraph) => Promise<FlowGraph>>()
    .mockImplementation((graph) => Promise.resolve(graph));

  const startRunMock = vi
    .fn<(flowId: string) => Promise<StartRunResponse>>()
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

  return {
    client,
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
  useFlowGraphStore.getState().loadFlow(createParallelFanOutFlow());
  useRunTelemetryStore.getState().reset();
});

afterEach(() => {
  cleanup();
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

    expect(screen.getByTestId('flow-workbench')).toBeTruthy();
    expect(screen.getByTestId('workbench-toolbar')).toBeTruthy();
    expect(screen.getByTestId('flow-canvas')).toBeTruthy();
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );
    expect(screen.getByTestId('toolbar-graph-counts').textContent).toBe(
      '3 nodes · 2 edges',
    );

    // Starter Parallel Fan-Out nodes are rendered on the canvas
    expect(screen.getByTestId('node-card-input-workspace')).toBeTruthy();
    expect(screen.getByTestId('node-card-harness-branch-a')).toBeTruthy();
    expect(screen.getByTestId('node-card-harness-branch-b')).toBeTruthy();

    // Inspector is NOT mounted before a node is selected
    expect(screen.queryByTestId('lazy-inspector-host')).toBeNull();

    // Saved flows dropdown hydrates via GET /api/flows and loads selected flow via GET /api/flows/{id}
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
      expect(
        screen.getByTestId('toolbar-saved-flows').textContent,
      ).toContain('Custom Saved Flow');
    });

    fireEvent.change(screen.getByTestId('toolbar-saved-flows'), {
      target: { value: 'flow-saved-custom' },
    });
    await waitFor(() => {
      expect(mockApi.getFlowMock).toHaveBeenCalledWith('flow-saved-custom');
    });

    // Zero credentials policy: never render password/API key inputs
    expect(container.querySelector('input[type="password"]')).toBeNull();
  });

  it('2) switches between Parallel Fan-Out and Bounded Loop templates with Forward and animated dashed LoopBack edges', async () => {
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
      />,
    );
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });

    // Switch to Bounded Loop template
    fireEvent.click(screen.getByTestId('template-bounded-loop'));

    const loopState = useFlowGraphStore.getState();
    expect(loopState.flowId).toBe('flow-bounded-loop');
    expect(loopState.nodes.map((n) => n.id)).toEqual([
      'input-workspace',
      'loop-controller',
      'harness-loop-body',
      'harness-exit',
    ]);
    expect(loopState.edges).toHaveLength(5);

    const loopBackEdges = loopState.edges.filter((e) => e.kind === 'LoopBack');
    const forwardEdges = loopState.edges.filter((e) => e.kind === 'Forward');
    expect(loopBackEdges).toHaveLength(1);
    expect(forwardEdges).toHaveLength(4);

    // Verify React Flow edge conversion renders solid Forward vs animated dashed amber LoopBack
    const firstForward = forwardEdges[0];
    const firstLoopBack = loopBackEdges[0];
    expect(firstForward).toBeDefined();
    expect(firstLoopBack).toBeDefined();
    if (firstForward !== undefined && firstLoopBack !== undefined) {
      const rfForward = toReactFlowEdge(firstForward);
      expect(rfForward.animated).toBe(false);
      expect(rfForward.style?.stroke).toBe('#38bdf8');

      const rfLoopBack = toReactFlowEdge(firstLoopBack);
      expect(rfLoopBack.animated).toBe(true);
      expect(rfLoopBack.label).toBe('LoopBack');
      expect(rfLoopBack.style?.stroke).toBe('#f59e0b');
      expect(rfLoopBack.style?.strokeDasharray).toBe('6 4');
    }

    expect(screen.getByTestId('node-card-loop-controller')).toBeTruthy();
    expect(screen.getByTestId('node-card-harness-loop-body')).toBeTruthy();
    expect(screen.getByTestId('toolbar-validation-status').textContent).toBe(
      'Valid',
    );
    expect(screen.getByTestId('toolbar-graph-counts').textContent).toBe(
      '4 nodes · 5 edges',
    );

    // Switch back to Parallel Fan-Out template
    fireEvent.click(screen.getByTestId('template-parallel-fanout'));

    const fanOutState = useFlowGraphStore.getState();
    expect(fanOutState.flowId).toBe('flow-parallel-fanout');
    expect(fanOutState.nodes).toHaveLength(3);
    expect(fanOutState.edges).toHaveLength(2);
    expect(fanOutState.edges.every((e) => e.kind === 'Forward')).toBe(true);
    expect(screen.getByTestId('toolbar-graph-counts').textContent).toBe(
      '3 nodes · 2 edges',
    );
  });

  it('3) SPEC-001 Scenario 1: rejects Text->Workspace port mismatch and unguarded Forward cycles in ErrorBanner with edge count unchanged', async () => {
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
      />,
    );
    await waitFor(() => {
      expect(mockApi.listFlowsMock).toHaveBeenCalledTimes(1);
    });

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
      />,
    );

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

    // Switch to Configure tab and edit Harness CLI profile preset (zero credentials)
    fireEvent.click(screen.getByTestId('inspector-host-tab-config'));
    expect(screen.getByTestId('node-config-drawer')).toBeTruthy();

    fireEvent.click(screen.getByTestId('harness-preset-codex'));
    const updatedNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'harness-branch-a');
    expect(updatedNode).toBeDefined();
    if (updatedNode !== undefined && 'Harness' in updatedNode.kind) {
      expect(updatedNode.kind.Harness.cli_bin).toBe('codex');
    }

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
    const mockApi = createMockApiClient();
    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={mockApi.client}
      />,
    );

    // 1. Save flow -> PUT /api/flows/{id}
    fireEvent.click(screen.getByTestId('toolbar-save'));
    await waitFor(() => {
      expect(mockApi.saveFlowMock).toHaveBeenCalledTimes(1);
    });
    const savedArg = mockApi.saveFlowMock.mock.calls[0]?.[0];
    expect(savedArg?.id).toBe('flow-parallel-fanout');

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
      expect(mockApi.startRunMock).toHaveBeenCalledWith('flow-parallel-fanout');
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
});

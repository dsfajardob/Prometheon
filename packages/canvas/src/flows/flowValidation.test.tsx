import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowGraph,
  FlowTurnDef,
  ValidateFlowResponse,
  ValidationDiagnostic,
} from '@prometheon/contracts';
import {
  createFlowApiClient,
  createStarterAgents,
  useAgentRosterStore,
  useFlowGraphStore,
} from '@prometheon/domain';
import type { FlowApiClient } from '@prometheon/domain';
import { createDefaultPluginRegistry } from '../registry';
import { DedicatedFlowGraphView } from './DedicatedFlowGraphView';
import { FlowUpperTimelineHeader } from './FlowUpperTimelineHeader';
import { FlowValidationPanel } from './FlowValidationPanel';

function makeTurn(id: string, order_index: number, title: string): FlowTurnDef {
  return { id, order_index, title, description: '' };
}

function makeTestGraph(roster: readonly AgentProfile[]): FlowGraph {
  const firstAgent = roster[0];
  const startPorts = createDefaultPortsForKind({ Start: {} });
  const loopPorts = createDefaultPortsForKind({
    LoopController: {
      policy: {
        max_iterations: 12,
        max_duration_ms: null,
        max_loop_tokens: null,
        max_run_tokens: null,
        break_on_quota_warning: false,
        until_data: [],
      },
    },
  });
  const agentPorts = createDefaultPortsForKind({
    Agent: { agent_id: firstAgent?.id ?? null, overrides: null, output_globs: [] },
  });
  return {
    id: 'flw_validation_ui',
    name: 'Validation UI Flow',
    description: '',
    nodes: [
      {
        id: 'start_1',
        label: 'Start',
        position: { x: 40, y: 120 },
        kind: { Start: {} },
        inputs: startPorts.inputs,
        outputs: startPorts.outputs,
      },
      {
        id: 'loop_1',
        label: 'Review Loop',
        position: { x: 260, y: 120 },
        kind: {
          LoopController: {
            policy: {
              max_iterations: 12,
              max_duration_ms: null,
              max_loop_tokens: null,
              max_run_tokens: null,
              break_on_quota_warning: false,
              until_data: [],
            },
          },
        },
        inputs: loopPorts.inputs,
        outputs: loopPorts.outputs,
        ui_meta: { turn_id: 't1', loop_member_ids: ['agent_bad'] },
      },
      {
        id: 'agent_bad',
        label: 'Unchosen Slot',
        position: { x: 320, y: 200 },
        kind: { Agent: { agent_id: null, overrides: null, output_globs: [] } },
        inputs: agentPorts.inputs,
        outputs: agentPorts.outputs,
        ui_meta: { turn_id: 't1', parent_loop_id: 'loop_1' },
      },
    ],
    edges: [
      {
        id: 'edge_fanout_bad',
        source_node: 'agent_bad',
        source_port: agentPorts.outputs[0]?.id ?? 'out_result',
        target_node: 'loop_1',
        target_port: loopPorts.inputs[0]?.id ?? 'in',
        kind: 'Forward',
        fan_out: true,
      },
    ],
    ui_meta: {
      is_template: false,
      turns: [makeTurn('t1', 1, '1 Build')],
    },
  };
}

describe('Flow validation UI (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    const roster = createStarterAgents(1_765_000_000_000);
    useAgentRosterStore.setState({ agents: [...roster], harnesses: [], errorMessage: null, fieldErrors: {} });
    useFlowGraphStore.getState().loadFlow(makeTestGraph(roster));
  });

  afterEach(() => {
    cleanup();
    useAgentRosterStore.getState().reset();
  });

  it('FlowValidationPanel lists errors and warnings with tabular counts and click-to-focus targets', () => {
    const diagnostics: readonly ValidationDiagnostic[] = [
      { severity: 'error', code: 'agent_not_chosen', message: 'Choose an agent', node_id: 'agent_bad', turn_id: 't1' },
      { severity: 'warning', code: 'loop_max_iterations_high', message: 'Loop > 10', loop_id: 'loop_1', turn_id: 't1' },
    ];
    const onSelect = vi.fn();
    const onClose = vi.fn();
    const state = useFlowGraphStore.getState();

    render(
      <FlowValidationPanel
        diagnostics={diagnostics}
        nodes={state.nodes}
        turns={state.flowUiMeta?.turns ?? []}
        onSelectDiagnostic={onSelect}
        onClose={onClose}
      />,
    );

    expect(screen.getByTestId('validation-panel-error-count').textContent).toBe('1 error');
    expect(screen.getByTestId('validation-panel-error-count').className).toContain('tabular-nums');
    expect(screen.getByTestId('validation-panel-warning-count').textContent).toBe('1 warning');

    fireEvent.click(screen.getByTestId('validation-diagnostic-0'));
    expect(onSelect).toHaveBeenCalledWith(diagnostics[0]);

    fireEvent.click(screen.getByTestId('validation-diagnostic-1'));
    expect(onSelect).toHaveBeenCalledWith(diagnostics[1]);

    fireEvent.click(screen.getByTestId('flow-validation-panel-close'));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('FlowUpperTimelineHeader shows step validation indicators and status pill toggling panel', () => {
    const onToggle = vi.fn();
    render(
      <FlowUpperTimelineHeader
        activeTurnFilter={null}
        onSelectTurn={vi.fn()}
        isValidationPanelOpen={false}
        onToggleValidationPanel={onToggle}
      />,
    );

    const stepButton = screen.getByTestId('timeline-turn-t1');
    expect(stepButton.getAttribute('data-validation-severity')).toBe('error');
    expect(screen.getByTestId('timeline-turn-validation-t1')).toBeTruthy();

    const pill = screen.getByTestId('flow-validation-status-pill');
    expect(pill.textContent).toContain('error');
    expect(pill.className).toContain('tabular-nums');
    fireEvent.click(pill);
    expect(onToggle).toHaveBeenCalledTimes(1);
  });

  it('DedicatedFlowGraphView decorates offending nodes/edges, toggles panel, focuses node, and runs non-blocking draft validation', async () => {
    const roster = useAgentRosterStore.getState().agents;
    const serverResponse: ValidateFlowResponse = {
      valid: false,
      errors: [
        { severity: 'error', code: 'agent_not_chosen', message: 'Choose an agent for Unchosen Slot.', node_id: 'agent_bad', turn_id: 't1' },
        { severity: 'error', code: 'invalid_fan_out_source', message: 'Fan-out needs Cards.', edge_id: 'edge_fanout_bad', node_id: 'agent_bad', turn_id: 't1' },
      ],
      warnings: [
        { severity: 'warning', code: 'loop_max_iterations_high', message: 'Loop exceeds 10.', node_id: 'loop_1', loop_id: 'loop_1', turn_id: 't1' },
      ],
    };
    const validateFlowDraft = vi.fn(async () => serverResponse);
    const flowClient: FlowApiClient = {
      ...createFlowApiClient('http://127.0.0.1:4310'),
      validateFlowDraft,
    };

    const observeSpy = vi.spyOn(MutationObserver.prototype, 'observe');

    render(
      <DedicatedFlowGraphView
        registry={createDefaultPluginRegistry()}
        apiBaseUrl="http://127.0.0.1:4310"
        rosterAgents={roster}
        savedFlows={[]}
        edgeMode="Forward"
        edgeInteraction="OutputHandoff"
        activeTurnFilter={null}
        hideTalkLines={false}
        isSaving={false}
        isStartingRun={false}
        isCancellingRun={false}
        selectedNode={null}
        bannerTitle=""
        bannerMessages={[]}
        canDismissBanner={false}
        onBackToFlows={vi.fn()}
        onChangeEdgeMode={vi.fn()}
        onChangeEdgeInteraction={vi.fn()}
        onChangeTurnFilter={vi.fn()}
        onToggleHideTalkLines={vi.fn()}
        onRefreshSavedFlows={vi.fn()}
        onSave={vi.fn()}
        onRun={vi.fn(async () => undefined)}
        onCancel={vi.fn()}
        onBrowseDirectory={vi.fn(async () => ({
          current_path: '/workspace', parent_path: null, is_writable_on_disk: true, entries: [], shortcuts: [],
        }))}
        onCloseInspector={vi.fn()}
        onUpdateNode={vi.fn()}
        onDeleteNode={vi.fn()}
        onDismissBanner={vi.fn()}
        flowClient={flowClient}
      />,
    );

    await waitFor(() => {
      expect(validateFlowDraft).toHaveBeenCalled();
    });

    const scope = screen.getByTestId('flow-canvas-validation-scope');
    await waitFor(() => {
      const badCard = scope.querySelector('[data-node-id="agent_bad"]');
      const warnLoop = scope.querySelector('[data-node-id="loop_1"]');
      expect(badCard?.getAttribute('data-validation-severity')).toBe('error');
      expect(warnLoop?.getAttribute('data-validation-severity')).toBe('warning');
    });

    // Zero canvas-wide MutationObserver attached to validation scope (PERF-007):
    expect(
      observeSpy.mock.calls.some(([target]) => target === scope),
    ).toBe(false);
    observeSpy.mockRestore();

    // Scoped CSS decorates dynamically mounted/virtualized ReactFlow edges with 0 JS cost:
    const scopeStyle = scope.querySelector('style')?.textContent ?? '';
    expect(scopeStyle).toContain(
      '[data-testid="flow-canvas-validation-scope"] .react-flow__edge[data-id="edge_fanout_bad"] .react-flow__edge-path { stroke: var(--status-error); stroke-width: 2.5px; }',
    );
    const mockEdgeEl = document.createElementNS('http://www.w3.org/2000/svg', 'g');
    mockEdgeEl.setAttribute('class', 'react-flow__edge');
    mockEdgeEl.setAttribute('data-id', 'edge_fanout_bad');
    act(() => {
      scope.appendChild(mockEdgeEl);
    });
    expect(
      mockEdgeEl.matches('.react-flow__edge[data-id="edge_fanout_bad"]'),
    ).toBe(true);

    // Toggle validation panel from header pill and click-to-focus offending node:
    fireEvent.click(screen.getByTestId('flow-validation-status-pill'));
    expect(screen.getByTestId('flow-validation-panel')).toBeTruthy();

    fireEvent.click(screen.getByTestId('validation-diagnostic-0'));
    expect(useFlowGraphStore.getState().selectedNodeId).toBe('agent_bad');
  });
});

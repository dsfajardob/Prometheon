import { Profiler } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { AgentProfile, FlowGraph } from '@prometheon/contracts';
import {
  createStarterAgents,
  useAgentRosterStore,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import { createDefaultPluginRegistry } from '../registry';
import { FlowCanvas } from '../FlowCanvas';
import { FlowUpperTimelineHeader } from './FlowUpperTimelineHeader';

function makeGraph(roster: readonly AgentProfile[]): FlowGraph {
  const agent = roster[0];
  const startPorts = createDefaultPortsForKind({ Start: {} });
  const agentPorts = createDefaultPortsForKind({
    Agent: { agent_id: agent?.id ?? null, overrides: null, output_globs: [] },
  });
  const endPorts = createDefaultPortsForKind({ End: {} });
  return {
    id: 'flw_phase8_lifecycle',
    name: 'Phase 8 Lifecycle Flow',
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
        id: 'agent_1',
        label: 'Coder A',
        position: { x: 240, y: 120 },
        kind: { Agent: { agent_id: agent?.id ?? null, overrides: null, output_globs: [] } },
        inputs: agentPorts.inputs,
        outputs: agentPorts.outputs,
        ui_meta: { turn_id: 'turn_1' },
      },
      {
        id: 'agent_2',
        label: 'Coder B',
        position: { x: 460, y: 120 },
        kind: { Agent: { agent_id: agent?.id ?? null, overrides: null, output_globs: [] } },
        inputs: agentPorts.inputs,
        outputs: agentPorts.outputs,
        ui_meta: { turn_id: 'turn_2' },
      },
      {
        id: 'end_1',
        label: 'End',
        position: { x: 680, y: 120 },
        kind: { End: {} },
        inputs: endPorts.inputs,
        outputs: endPorts.outputs,
      },
    ],
    edges: [
      {
        id: 'e1',
        source_node: 'start_1',
        source_port: startPorts.outputs[0]?.id ?? 'out',
        target_node: 'agent_1',
        target_port: agentPorts.inputs[0]?.id ?? 'in',
        kind: 'Forward',
      },
      {
        id: 'e2',
        source_node: 'agent_1',
        source_port: agentPorts.outputs[0]?.id ?? 'out_result',
        target_node: 'agent_2',
        target_port: agentPorts.inputs[0]?.id ?? 'in',
        kind: 'Forward',
      },
      {
        id: 'e3',
        source_node: 'agent_2',
        source_port: agentPorts.outputs[0]?.id ?? 'out_result',
        target_node: 'end_1',
        target_port: endPorts.inputs[0]?.id ?? 'in',
        kind: 'Forward',
      },
    ],
    ui_meta: {
      is_template: false,
      turns: [
        { id: 'turn_1', order_index: 1, title: '1 Build', description: '' },
        { id: 'turn_2', order_index: 2, title: '2 Review', description: '' },
      ],
    },
  };
}

describe('Phase 8 canvas lifecycle & O(1) scalar wiring', () => {
  beforeEach(() => {
    const roster = createStarterAgents(1_765_000_000_000);
    useAgentRosterStore.setState({
      agents: [...roster],
      harnesses: [],
      errorMessage: null,
      fieldErrors: {},
    });
    useFlowGraphStore.getState().loadFlow(makeGraph(roster));
    useRunTelemetryStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    useRunTelemetryStore.getState().reset();
    useAgentRosterStore.getState().reset();
  });

  it('attaches FlowCanvas window keydown listener once per mount across selection changes (PERF-012)', () => {
    const originalAdd = window.addEventListener.bind(window);
    const originalRemove = window.removeEventListener.bind(window);
    let keydownAdds = 0;
    let keydownRemoves = 0;

    vi.spyOn(window, 'addEventListener').mockImplementation(
      (
        type: string,
        listener: EventListenerOrEventListenerObject,
        options?: boolean | AddEventListenerOptions,
      ): void => {
        if (type === 'keydown') keydownAdds += 1;
        originalAdd(type, listener, options);
      },
    );
    vi.spyOn(window, 'removeEventListener').mockImplementation(
      (
        type: string,
        listener: EventListenerOrEventListenerObject,
        options?: boolean | EventListenerOptions,
      ): void => {
        if (type === 'keydown') keydownRemoves += 1;
        originalRemove(type, listener, options);
      },
    );

    const roster = useAgentRosterStore.getState().agents;
    const view = render(
      <div style={{ width: 1200, height: 700 }}>
        <FlowCanvas
          registry={createDefaultPluginRegistry()}
          edgeMode="Forward"
          paletteAgents={roster}
        />
      </div>,
    );

    const addsAfterMount = keydownAdds;
    const removesAfterMount = keydownRemoves;
    expect(addsAfterMount).toBeGreaterThanOrEqual(1);

    // Thrash selection multiple times — FlowCanvas must NOT re-attach window keydown.
    act(() => {
      useFlowGraphStore.getState().selectNode('agent_1');
    });
    act(() => {
      useFlowGraphStore.getState().selectNode('agent_2');
    });
    act(() => {
      useFlowGraphStore.getState().selectNode('agent_1');
    });

    expect(keydownAdds).toBe(addsAfterMount);
    expect(keydownRemoves).toBe(removesAfterMount);

    // Shortcut handler still sees the latest selection via ref (Escape clears selection).
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(useFlowGraphStore.getState().selectedNodeId).toBeNull();

    view.unmount();
    expect(keydownRemoves).toBe(keydownAdds);
  });

  it('does not re-render FlowUpperTimelineHeader across 30 Hz log and token telemetry chunks', () => {
    let headerRenderCount = 0;
    const onRender = (): void => {
      headerRenderCount += 1;
    };

    render(
      <Profiler id="flow-upper-timeline-header" onRender={onRender}>
        <FlowUpperTimelineHeader
          activeTurnFilter={null}
          onSelectTurn={vi.fn()}
          isValidationPanelOpen={false}
          onToggleValidationPanel={vi.fn()}
        />
      </Profiler>,
    );

    act(() => {
      useRunTelemetryStore.getState().beginRun('run_phase8');
      useRunTelemetryStore.getState().applyRunEvent(
        {
          NodeStateChanged: {
            run_id: 'run_phase8',
            node_id: 'agent_1',
            status: 'Running',
            iteration: 1,
            timestamp_unix_ms: 1_765_000_000_000,
          },
        },
        1,
      );
    });

    expect(screen.getByTestId('timeline-turn-turn_1')).toBeTruthy();
    const rendersWhileRunning = headerRenderCount;

    // Stream 20 log chunks + 20 token telemetry chunks with no status transition.
    act(() => {
      const store = useRunTelemetryStore.getState();
      for (let i = 0; i < 20; i += 1) {
        store.applyRunEvent(
          {
            NodeLogChunk: {
              run_id: 'run_phase8',
              node_id: 'agent_1',
              stream: 'Stdout',
              text: `chunk ${String(i)}\n`,
              timestamp_unix_ms: 1_765_000_000_000 + i * 33,
            },
          },
          2 + i * 2,
        );
        store.applyRunEvent(
          {
            NodeTelemetry: {
              run_id: 'run_phase8',
              node_id: 'agent_1',
              iteration: 1,
              token_usage: { input_tokens: 10, output_tokens: 5 },
              run_tokens: { input_tokens: (i + 1) * 10, output_tokens: (i + 1) * 5 },
              quota_status: 'Healthy',
            },
          },
          3 + i * 2,
        );
      }
    });

    expect(headerRenderCount).toBe(rendersWhileRunning);

    // Status transition still updates immediately.
    act(() => {
      useRunTelemetryStore.getState().applyRunEvent(
        {
          NodeStateChanged: {
            run_id: 'run_phase8',
            node_id: 'agent_1',
            status: 'Succeeded',
            iteration: 1,
            timestamp_unix_ms: 1_765_000_005_000,
          },
        },
        100,
      );
    });

    expect(headerRenderCount).toBe(rendersWhileRunning + 1);
  });
});

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { AgentProfile, FlowGraph } from '@prometheon/contracts';
import {
  createStarterAgents,
  deriveEndTerminationTurnId,
  detectLoopExecutionGroups,
  getLoopParentMap,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import { createDefaultPluginRegistry } from '../../registry';
import { FlowCanvas } from '../../FlowCanvas';
import * as consultAndWireless from './flowCanvasConsultAndWireless';
import {
  applyFlowCanvasVisualState,
  buildFlowCanvasStructuralTopology,
  buildFlowCanvasTopology,
} from './flowCanvasTopology';

function makeMultiTurnGraph(roster: readonly AgentProfile[]): FlowGraph {
  const agentA = roster[0];
  const agentB = roster[1] ?? roster[0];
  const agentC = roster[2] ?? roster[0];
  const snapshot = {
    repo_root: '/workspace',
    commit_sha: '0123456789abcdef',
    hidden_ref: 'refs/prometheon/base',
  };
  const startPorts = createDefaultPortsForKind({ Start: {} });
  const inputPorts = createDefaultPortsForKind({
    Input: { value: { Workspace: snapshot } },
  });
  const agentPortsA = createDefaultPortsForKind({
    Agent: { agent_id: agentA?.id ?? null, overrides: null, output_globs: [] },
  });
  const agentPortsB = createDefaultPortsForKind({
    Agent: { agent_id: agentB?.id ?? null, overrides: null, output_globs: [] },
  });
  const agentPortsC = createDefaultPortsForKind({
    Agent: { agent_id: agentC?.id ?? null, overrides: null, output_globs: [] },
  });
  const loopPorts = createDefaultPortsForKind({
    LoopController: {
      policy: {
        max_iterations: 3,
        max_duration_ms: null,
        max_loop_tokens: null,
        max_run_tokens: null,
        break_on_quota_warning: false,
        until_data: [],
      },
    },
  });
  const endPorts = createDefaultPortsForKind({ End: {} });

  return {
    id: 'flw_perf_003',
    name: 'PERF-003 Topology Test Flow',
    description: '',
    nodes: [
      {
        id: 'start_1',
        label: 'Start',
        position: { x: 20, y: 120 },
        kind: { Start: {} },
        inputs: startPorts.inputs,
        outputs: startPorts.outputs,
      },
      {
        id: 'in_ws',
        label: 'Workspace',
        position: { x: 40, y: 260 },
        kind: { Input: { value: { Workspace: snapshot } } },
        inputs: inputPorts.inputs,
        outputs: inputPorts.outputs,
      },
      {
        id: 'agent_1',
        label: 'Architect',
        position: { x: 260, y: 120 },
        kind: {
          Agent: {
            agent_id: agentA?.id ?? null,
            overrides: null,
            output_globs: [],
          },
        },
        inputs: agentPortsA.inputs,
        outputs: agentPortsA.outputs,
        ui_meta: { turn_id: 't1' },
      },
      {
        id: 'agent_2',
        label: 'Planner',
        position: { x: 260, y: 260 },
        kind: {
          Agent: {
            agent_id: agentB?.id ?? null,
            overrides: null,
            output_globs: [],
          },
        },
        inputs: agentPortsB.inputs,
        outputs: agentPortsB.outputs,
        ui_meta: { turn_id: 't1' },
      },
      {
        id: 'loop_1',
        label: 'Review Loop',
        position: { x: 560, y: 120 },
        kind: {
          LoopController: {
            policy: {
              max_iterations: 3,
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
        ui_meta: { turn_id: 't2', loop_member_ids: ['agent_3'] },
      },
      {
        id: 'agent_3',
        label: 'Reviewer',
        position: { x: 640, y: 180 },
        kind: {
          Agent: {
            agent_id: agentC?.id ?? null,
            overrides: null,
            output_globs: [],
          },
        },
        inputs: agentPortsC.inputs,
        outputs: agentPortsC.outputs,
        ui_meta: { turn_id: 't2', parent_loop_id: 'loop_1' },
      },
      {
        id: 'agent_4',
        label: 'Shipper',
        position: { x: 960, y: 120 },
        kind: {
          Agent: {
            agent_id: agentA?.id ?? null,
            overrides: null,
            output_globs: [],
          },
        },
        inputs: agentPortsA.inputs,
        outputs: agentPortsA.outputs,
        ui_meta: { turn_id: 't3' },
      },
      {
        id: 'end_1',
        label: 'End',
        position: { x: 1220, y: 120 },
        kind: { End: {} },
        inputs: endPorts.inputs,
        outputs: endPorts.outputs,
      },
    ],
    edges: [
      {
        id: 'e_ws_a1',
        source_node: 'in_ws',
        source_port: inputPorts.outputs[0]?.id ?? 'out',
        target_node: 'agent_1',
        target_port: agentPortsA.inputs[0]?.id ?? 'in',
        kind: 'Forward',
      },
      {
        id: 'e_talk_t1',
        source_node: 'agent_1',
        source_port: agentPortsA.outputs[0]?.id ?? 'out_result',
        target_node: 'agent_2',
        target_port: agentPortsB.inputs[0]?.id ?? 'in',
        kind: 'Forward',
        interaction: 'Conversation',
      },
      {
        id: 'e_a1_a3',
        source_node: 'agent_1',
        source_port: agentPortsA.outputs[0]?.id ?? 'out_result',
        target_node: 'agent_3',
        target_port: agentPortsC.inputs[0]?.id ?? 'in',
        kind: 'Forward',
      },
      {
        id: 'e_talk_t2_inside_loop',
        source_node: 'agent_3',
        source_port: agentPortsC.outputs[0]?.id ?? 'out_result',
        target_node: 'agent_3',
        target_port: agentPortsC.inputs[0]?.id ?? 'in',
        kind: 'Forward',
        interaction: 'Conversation',
      },
      {
        id: 'e_cross_talk',
        source_node: 'agent_2',
        source_port: agentPortsB.outputs[0]?.id ?? 'out_result',
        target_node: 'agent_4',
        target_port: agentPortsA.inputs[0]?.id ?? 'in',
        kind: 'Forward',
        interaction: 'Conversation',
      },
    ],
    ui_meta: {
      is_template: false,
      turns: [
        { id: 't1', order_index: 1, title: '1 Design', description: '' },
        { id: 't2', order_index: 2, title: '2 Review', description: '' },
        {
          id: 't3',
          order_index: 3,
          title: '3 Ship',
          description: '',
          conversation_turns: 2,
        },
      ],
    },
  };
}

function buildStructuralFromGraph(
  graph: FlowGraph,
  roster: readonly AgentProfile[],
) {
  const turnContainers = turnRoundFlowEngine.computeTurnGroupContainers(graph);
  const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
  const loopGroupByControllerId = new Map(
    loopGroups.map((g) => [g.loopNodeId, g]),
  );
  const loopParentMap = getLoopParentMap(loopGroups);
  const internalLoopEdgeIds = new Set<string>();
  for (const g of loopGroups) {
    for (const eid of g.internalEdgeIds) {
      internalLoopEdgeIds.add(eid);
    }
  }
  return buildFlowCanvasStructuralTopology({
    graph,
    turnContainers,
    endTerminationTurnId: deriveEndTerminationTurnId(graph),
    loopGroups,
    loopGroupByControllerId,
    loopParentMap,
    internalLoopEdgeIds,
    availableAgents: roster,
    registry: createDefaultPluginRegistry(),
  });
}

describe('FlowCanvas PERF-003 optimizations', () => {
  let roster: readonly AgentProfile[];

  beforeEach(() => {
    roster = createStarterAgents(1_765_000_000_000);
    useAgentRosterStore.setState({
      agents: [...roster],
      harnesses: [],
      errorMessage: null,
      fieldErrors: {},
    });
    useFlowGraphStore.getState().loadFlow(makeMultiTurnGraph(roster));
    useRunTelemetryStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    useRunTelemetryStore.getState().reset();
    useAgentRosterStore.getState().reset();
  });

  it('does NOT recompute consult or wireless structural projection on node hover, selection, or popover open', () => {
    const consultSpy = vi.spyOn(consultAndWireless, 'buildNodeConsultData');
    const wirelessSpy = vi.spyOn(consultAndWireless, 'buildNodeWirelessData');
    const feedCandidateSpy = vi.spyOn(
      consultAndWireless,
      'computeDataFeedCandidatesForInput',
    );

    render(
      <div style={{ width: 1400, height: 800 }}>
        <FlowCanvas
          registry={createDefaultPluginRegistry()}
          edgeMode="Forward"
          paletteAgents={roster}
        />
      </div>,
    );

    const consultCallsAfterMount = consultSpy.mock.calls.length;
    const wirelessCallsAfterMount = wirelessSpy.mock.calls.length;
    expect(consultCallsAfterMount).toBeGreaterThanOrEqual(1);
    expect(wirelessCallsAfterMount).toBeGreaterThanOrEqual(1);
    expect(feedCandidateSpy).toHaveBeenCalledTimes(0);

    // Hover and unhover an agent node card — structural projection must NOT re-run.
    const canvas = screen.getByTestId('flow-canvas');
    const agentNodeEl = canvas.querySelector('.react-flow__node[data-id="agent_1"]');
    expect(agentNodeEl).not.toBeNull();
    if (agentNodeEl !== null) {
      fireEvent.mouseEnter(agentNodeEl);
      fireEvent.mouseLeave(agentNodeEl);
    }

    // Select nodes — structural projection must NOT re-run.
    act(() => {
      useFlowGraphStore.getState().selectNode('agent_1');
    });
    act(() => {
      useFlowGraphStore.getState().selectNode('agent_2');
    });

    expect(consultSpy).toHaveBeenCalledTimes(consultCallsAfterMount);
    expect(wirelessSpy).toHaveBeenCalledTimes(wirelessCallsAfterMount);
    expect(feedCandidateSpy).toHaveBeenCalledTimes(0);

    // Open Input node's data-feeds popover — computes feed candidates lazily for 'in_ws' ONLY,
    // without re-running buildNodeConsultData or buildNodeWirelessData.
    fireEvent.click(within(canvas).getByTestId('node-data-feeds-trigger-in_ws'));

    expect(consultSpy).toHaveBeenCalledTimes(consultCallsAfterMount);
    expect(wirelessSpy).toHaveBeenCalledTimes(wirelessCallsAfterMount);
    expect(feedCandidateSpy).toHaveBeenCalledTimes(1);
    expect(
      within(canvas).getByTestId('node-data-feeds-popover-in_ws'),
    ).toBeTruthy();
    expect(
      within(canvas).getByTestId('node-data-feeds-option-in_ws-agent_1'),
    ).toBeTruthy();
  });

  it('defers dataFeedCandidates and dataInputCandidates until their popover opens and matches exact candidates', () => {
    const graph = makeMultiTurnGraph(roster);
    const feedSpy = vi.spyOn(
      consultAndWireless,
      'computeDataFeedCandidatesForInput',
    );
    const inputSpy = vi.spyOn(
      consultAndWireless,
      'computeDataInputCandidatesForAgent',
    );

    const structural = buildStructuralFromGraph(graph, roster);
    expect(structural.wirelessData.dataFeedCandidatesByInputId.size).toBe(0);
    expect(structural.wirelessData.dataInputCandidatesByNodeId.size).toBe(0);
    expect(feedSpy).toHaveBeenCalledTimes(0);
    expect(inputSpy).toHaveBeenCalledTimes(0);

    const baseVisual = {
      liveTurnPositions: new Map(),
      selectedNodeId: null,
      selectedEdgeId: null,
      highlightedAgentId: null,
      activeRound: null,
      roundTurnSet: new Set<string>(),
      hideTalkLines: false,
      heatMode: 'none' as const,
    };

    const closed = applyFlowCanvasVisualState(structural, {
      ...baseVisual,
      openCardPopover: null,
    });
    expect(feedSpy).toHaveBeenCalledTimes(0);
    expect(inputSpy).toHaveBeenCalledTimes(0);
    for (const node of closed.rfNodes) {
      if (node.type === 'prometheon-node') {
        expect(node.data.dataFeedCandidates).toBeUndefined();
        expect(node.data.dataInputCandidates).toBeUndefined();
      }
    }

    const withFeedOpen = applyFlowCanvasVisualState(structural, {
      ...baseVisual,
      openCardPopover: { nodeId: 'in_ws', kind: 'data-feeds' },
    });
    expect(feedSpy).toHaveBeenCalledTimes(1);
    expect(inputSpy).toHaveBeenCalledTimes(0);

    const inputRfNode = withFeedOpen.rfNodes.find(
      (n) => n.type === 'prometheon-node' && n.id === 'in_ws',
    );
    expect(inputRfNode?.type).toBe('prometheon-node');
    if (inputRfNode?.type === 'prometheon-node') {
      const candidateIds = (inputRfNode.data.dataFeedCandidates ?? []).map(
        (c) => `${c.nodeId}:${String(c.connected)}`,
      );
      expect(candidateIds).toContain('agent_1:true');
      expect(candidateIds).toContain('agent_2:false');
      expect(candidateIds).not.toContain('in_ws:false');
      expect(candidateIds).not.toContain('start_1:false');
      expect(candidateIds).not.toContain('end_1:false');
    }

    const withDataInOpen = applyFlowCanvasVisualState(structural, {
      ...baseVisual,
      openCardPopover: { nodeId: 'agent_4', kind: 'data-in' },
    });
    expect(inputSpy).toHaveBeenCalledTimes(1);
    const agent4Node = withDataInOpen.rfNodes.find(
      (n) => n.type === 'prometheon-node' && n.id === 'agent_4',
    );
    expect(agent4Node?.type).toBe('prometheon-node');
    if (agent4Node?.type === 'prometheon-node') {
      const candidateIds = (agent4Node.data.dataInputCandidates ?? []).map(
        (c) => c.nodeId,
      );
      expect(candidateIds).toContain('in_ws');
      expect(candidateIds).toContain('agent_1');
      expect(candidateIds).not.toContain('agent_4');
      expect(candidateIds).not.toContain('loop_1');
    }
  });

  it('pre-indexes intra-step talk turns in O(E + T) with exact badge parity', () => {
    const graph = makeMultiTurnGraph(roster);
    const turnContainers = turnRoundFlowEngine.computeTurnGroupContainers(graph);
    const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
    const loopGroupByControllerId = new Map(
      loopGroups.map((g) => [g.loopNodeId, g]),
    );
    const loopParentMap = getLoopParentMap(loopGroups);
    const internalLoopEdgeIds = new Set<string>();
    for (const g of loopGroups) {
      for (const eid of g.internalEdgeIds) internalLoopEdgeIds.add(eid);
    }

    const topology = buildFlowCanvasTopology({
      graph,
      turnContainers,
      endTerminationTurnId: deriveEndTerminationTurnId(graph),
      loopGroups,
      loopGroupByControllerId,
      loopParentMap,
      internalLoopEdgeIds,
      availableAgents: roster,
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

    const badgeByTurn = new Map<string, string | undefined>();
    for (const node of topology.rfNodes) {
      if (node.type === 'prometheon-turn-group') {
        badgeByTurn.set(node.data.layout.turn.id, node.data.conversationBadgeLabel);
      }
    }

    // t1 has intra-step Conversation edge and no loop -> 'Conversation'
    expect(badgeByTurn.get('t1')).toBe('Conversation');
    // t2 has a LoopController -> suppresses implicit 'Conversation' badge
    expect(badgeByTurn.get('t2')).toBeUndefined();
    // t3 has explicit conversation_turns: 2 -> localized turns count
    expect(badgeByTurn.get('t3')).toContain('2');
  });

  it('surfaces overlap indicator immediately on non-drag overlapping position edits and clears after tidy', () => {
    const overlapSpy = vi.spyOn(turnRoundFlowEngine, 'hasNodeCardOverlap');

    render(
      <div style={{ width: 1400, height: 800 }}>
        <FlowCanvas
          registry={createDefaultPluginRegistry()}
          edgeMode="Forward"
          paletteAgents={roster}
        />
      </div>,
    );

    expect(overlapSpy).toHaveBeenCalled();
    expect(screen.queryByTestId('flow-canvas-fix-overlap')).toBeNull();

    // Move agent_2 directly on top of agent_1 programmatically (non-drag).
    act(() => {
      useFlowGraphStore.getState().updateNodePosition('agent_2', { x: 260, y: 120 });
    });

    expect(screen.getByTestId('flow-canvas-fix-overlap')).toBeTruthy();

    fireEvent.click(screen.getByTestId('flow-canvas-fix-overlap'));
    expect(screen.queryByTestId('flow-canvas-fix-overlap')).toBeNull();
  });

  it('keeps consult partners referentially stable when unhighlighted and applies highlight cleanly on overlay pass', () => {
    const graph = makeMultiTurnGraph(roster);
    const structural = buildStructuralFromGraph(graph, roster);
    const agentAId = roster[0]?.id ?? null;

    const idle = applyFlowCanvasVisualState(structural, {
      liveTurnPositions: new Map(),
      selectedNodeId: null,
      selectedEdgeId: null,
      highlightedAgentId: null,
      activeRound: null,
      roundTurnSet: new Set(),
      hideTalkLines: false,
      heatMode: 'none',
    });

    const highlighted = applyFlowCanvasVisualState(structural, {
      liveTurnPositions: new Map(),
      selectedNodeId: null,
      selectedEdgeId: null,
      highlightedAgentId: agentAId,
      activeRound: null,
      roundTurnSet: new Set(),
      hideTalkLines: false,
      heatMode: 'none',
    });

    const idleAgent2 = idle.rfNodes.find(
      (n) => n.type === 'prometheon-node' && n.id === 'agent_2',
    );
    const highlightedAgent2 = highlighted.rfNodes.find(
      (n) => n.type === 'prometheon-node' && n.id === 'agent_2',
    );
    expect(idleAgent2?.type).toBe('prometheon-node');
    expect(highlightedAgent2?.type).toBe('prometheon-node');
    if (
      idleAgent2?.type === 'prometheon-node' &&
      highlightedAgent2?.type === 'prometheon-node'
    ) {
      // Unhighlighted overlay reuses structural array reference directly (0 allocations).
      expect(idleAgent2.data.consultPartners).toBe(
        structural.consultData.partnersByNodeId.get('agent_2'),
      );
      expect(
        (idleAgent2.data.consultPartners ?? []).some((p) => p.highlighted),
      ).toBe(false);
      // Highlighting agentA marks partner entry without re-running buildNodeConsultData.
      expect(
        (highlightedAgent2.data.consultPartners ?? []).some(
          (p) => p.agentId === agentAId && p.highlighted,
        ),
      ).toBe(true);
    }
  });
});

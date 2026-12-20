import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowGraph, NodeRunStatus } from '@prometheon/contracts';
import {
  createStarterAgents,
  getTurnContainerTone,
  listBuiltInFlowGraphTemplates,
  useAgentRosterStore,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import { FlowUpperTimelineHeader } from './FlowUpperTimelineHeader';
import { useStepHoverStore } from './stepHoverStore';

const STEP_IDS: readonly string[] = [
  'turn_1_spec',
  'turn_2_plan',
  'turn_3_impl',
  'turn_4_assets',
  'turn_5_ship',
];

function loadSoftwareFactory(): FlowGraph {
  const template = listBuiltInFlowGraphTemplates().find(
    (graph) => graph.id === 'tpl_software_factory',
  );
  if (template === undefined) {
    throw new Error('Software Factory template is missing from the bundle.');
  }
  useFlowGraphStore.getState().loadFlow(template);
  return template;
}

function setStepAgentStatus(
  graph: FlowGraph,
  stepId: string,
  status: NodeRunStatus,
): void {
  const runId = 'run_step_dag';
  for (const node of graph.nodes) {
    if (
      node.ui_meta?.turn_id === stepId &&
      ('Agent' in node.kind || 'Harness' in node.kind)
    ) {
      useRunTelemetryStore.getState().applyRunEvent({
        NodeStateChanged: {
          run_id: runId,
          node_id: node.id,
          status,
          iteration: 1,
          timestamp_unix_ms: 1_700_000_000_000,
          error: null,
        },
      });
    }
  }
}

describe('Step DAG timeline rail', () => {
  beforeEach(() => {
    useRunTelemetryStore.getState().reset();
    useStepHoverStore.getState().setHoveredStepId(null);
    useAgentRosterStore.setState({
      agents: [...createStarterAgents(1_700_000_000_000)],
      errorMessage: null,
      fieldErrors: {},
    });
  });

  afterEach(() => {
    cleanup();
    useAgentRosterStore.getState().reset();
  });

  it('draws one node per step in the same tint as its canvas frame and tracks live run progress', () => {
    const graph = loadSoftwareFactory();
    render(
      <FlowUpperTimelineHeader activeTurnFilter={null} onSelectTurn={vi.fn()} />,
    );

    STEP_IDS.forEach((stepId, index) => {
      const node = screen.getByTestId(`timeline-turn-${stepId}`);
      expect(node.getAttribute('data-step-tone')).toBe(
        getTurnContainerTone(index),
      );
      expect(node.getAttribute('data-step-run-state')).toBe('idle');
    });

    // The rail follows run telemetry live, with no re-mount.
    act(() => {
      setStepAgentStatus(graph, 'turn_1_spec', 'Succeeded');
      setStepAgentStatus(graph, 'turn_2_plan', 'Running');
    });
    expect(
      screen
        .getByTestId('timeline-turn-turn_1_spec')
        .getAttribute('data-step-run-state'),
    ).toBe('done');
    expect(
      screen
        .getByTestId('timeline-turn-turn_2_plan')
        .getAttribute('data-step-run-state'),
    ).toBe('running');
    // The done step keeps its accessible name even though its node shows a check.
    expect(
      screen.getByTestId('timeline-turn-label-turn_1_spec').textContent,
    ).toBe('1 Spec');

    act(() => {
      setStepAgentStatus(graph, 'turn_2_plan', 'Failed');
    });
    expect(
      screen
        .getByTestId('timeline-turn-turn_2_plan')
        .getAttribute('data-step-run-state'),
    ).toBe('failed');
  });

  it('previews a pointed-at step, lights its canvas frame, and walks the rail with arrow keys', () => {
    loadSoftwareFactory();
    const onSelectTurn = vi.fn();
    render(
      <FlowUpperTimelineHeader
        activeTurnFilter={null}
        onSelectTurn={onSelectTurn}
      />,
    );

    const implementation = screen.getByTestId('timeline-turn-turn_3_impl');
    expect(screen.queryByTestId('timeline-step-preview')).toBeNull();

    fireEvent.mouseEnter(implementation);
    const preview = screen.getByTestId('timeline-step-preview');
    expect(preview.textContent).toContain('3 Implementation');
    expect(preview.textContent).toContain('Backend Dev');
    expect(preview.textContent).toContain('Repeats up to 3 rounds');
    expect(preview.textContent).toContain('implementation · Code');
    expect(useStepHoverStore.getState().hoveredStepId).toBe('turn_3_impl');

    fireEvent.mouseLeave(implementation);
    expect(screen.queryByTestId('timeline-step-preview')).toBeNull();
    expect(useStepHoverStore.getState().hoveredStepId).toBeNull();

    const spec = screen.getByTestId('timeline-turn-turn_1_spec');
    spec.focus();
    fireEvent.keyDown(spec, { key: 'ArrowRight' });
    expect(document.activeElement).toBe(
      screen.getByTestId('timeline-turn-turn_2_plan'),
    );
    fireEvent.keyDown(document.activeElement ?? spec, { key: 'End' });
    expect(document.activeElement).toBe(
      screen.getByTestId('timeline-turn-turn_5_ship'),
    );

    fireEvent.click(screen.getByTestId('timeline-turn-turn_5_ship'));
    expect(onSelectTurn).toHaveBeenCalledWith('turn_5_ship');
  });

  it('renders gate diamonds from FlowTurnDef.gate, dashed NextRound connectors, and All turns focus reset', () => {
    const base = listBuiltInFlowGraphTemplates().find(
      (graph) => graph.id === 'tpl_parallel_fanout',
    );
    if (base === undefined) {
      throw new Error('Parallel fan-out template is missing from the bundle.');
    }

    // Linear flow without gates, loops, or NextRound edges renders neither diamonds nor Next round connectors
    useFlowGraphStore.getState().loadFlow(base);
    const onSelectTurn = vi.fn();
    const { rerender } = render(
      <FlowUpperTimelineHeader activeTurnFilter={null} onSelectTurn={onSelectTurn} />,
    );
    expect(screen.queryByTestId('timeline-next-round-connector')).toBeNull();
    expect(screen.queryByTestId('timeline-focus-all-turns')).toBeNull();

    // Add a second turn, a gate on turn 1, and a NextRound edge back to turn 1
    const firstTurn = base.ui_meta?.turns[0];
    const workingNodes = base.nodes.filter((n) => 'Agent' in n.kind || 'Harness' in n.kind);
    const targetNode = workingNodes[0];
    const sourceNode = workingNodes[1];
    if (firstTurn === undefined || sourceNode === undefined || targetNode === undefined) {
      throw new Error('Expected initial turn and at least 2 working nodes in tpl_parallel_fanout');
    }
    const secondTurnId = 'turn_2_review';

    const gatedGraph: FlowGraph = {
      ...base,
      nodes: base.nodes.map((n) =>
        n.id === sourceNode.id
          ? { ...n, ui_meta: { ...(n.ui_meta ?? {}), turn_id: secondTurnId } }
          : n.id === targetNode.id
            ? { ...n, ui_meta: { ...(n.ui_meta ?? {}), turn_id: firstTurn.id } }
            : n,
      ),
      ui_meta: {
        ...(base.ui_meta ?? { turns: [], is_template: false }),
        turns: [
          {
            ...firstTurn,
            gate: {
              kind: 'approve_output',
              prompt: 'Approve spec before parallel execution',
            },
          },
          {
            id: secondTurnId,
            order_index: firstTurn.order_index + 1,
            title: '2 Review',
            description: 'Review parallel outputs',
          },
        ],
      },
      edges: [
        ...base.edges,
        {
          id: 'edge_next_round_1',
          source_node: sourceNode.id,
          source_port: sourceNode.outputs[0]?.id ?? 'text',
          target_node: targetNode.id,
          target_port: targetNode.inputs[0]?.id ?? 'in',
          kind: 'Forward',
          interaction: 'NextRound',
        },
      ],
    };

    act(() => {
      useFlowGraphStore.getState().loadFlow(gatedGraph);
    });

    const diamond = screen.getByTestId(`timeline-gate-diamond-${firstTurn.id}`);
    expect(diamond.getAttribute('data-gate-kind')).toBe('approve_output');
    expect(screen.queryByTestId(`timeline-gate-diamond-${secondTurnId}`)).toBeNull();

    const nextRoundConnector = screen.getByTestId('timeline-next-round-connector');
    expect(nextRoundConnector.textContent).toContain('Next round');
    expect(nextRoundConnector.className).toContain('border-dashed');

    fireEvent.click(nextRoundConnector);
    expect(onSelectTurn).toHaveBeenCalledWith(firstTurn.id);

    // Focused turn reveals "All turns" reset button, which restores all steps
    rerender(
      <FlowUpperTimelineHeader
        activeTurnFilter={firstTurn.id}
        onSelectTurn={onSelectTurn}
      />,
    );
    const allTurnsBtn = screen.getByTestId('timeline-focus-all-turns');
    expect(allTurnsBtn.textContent).toContain('All turns');
    fireEvent.click(allTurnsBtn);
    expect(onSelectTurn).toHaveBeenLastCalledWith(null);
  });
});

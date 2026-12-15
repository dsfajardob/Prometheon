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
    expect(preview.textContent).toContain('Repeats up to 5 rounds');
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
});

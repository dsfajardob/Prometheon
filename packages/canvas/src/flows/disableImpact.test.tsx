import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AgentProfile,
  DisabledNodeEffect,
  FlowGraph,
  FlowTurnDef,
  NodeKind,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  isFlowNodeDisabled,
  useFlowGraphStore,
} from '@prometheon/domain';
import type { OverridesApiClient } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import { DisableImpactConfirmModal } from './DisableImpactConfirmModal';
import { StepInspectorDrawer } from './StepInspectorDrawer';

afterEach(() => {
  cleanup();
});

function createMockOverridesClient(
  predictImpl: OverridesApiClient['predictDisabledEffects'],
): {
  readonly client: OverridesApiClient;
  readonly predictMock: ReturnType<
    typeof vi.fn<OverridesApiClient['predictDisabledEffects']>
  >;
} {
  const predictMock = vi.fn<OverridesApiClient['predictDisabledEffects']>(predictImpl);
  return {
    predictMock,
    client: {
      getProjectAgentOverrides: vi.fn(),
      upsertProjectAgentOverrides: vi.fn(),
      getResolvedAgentSettings: vi.fn(),
      predictDisabledEffects: predictMock,
    },
  };
}

function makeTestFlow(): {
  readonly flow: FlowGraph;
  readonly step: FlowTurnDef;
  readonly roster: readonly AgentProfile[];
} {
  const roster = createStarterAgents(1_765_000_000_000);
  const firstAgent = roster[0];
  const secondAgent = roster[1] ?? roster[0];
  if (firstAgent === undefined || secondAgent === undefined) {
    throw new Error('Expected starter agents in bundle.');
  }
  const step: FlowTurnDef = {
    id: 'turn_1_build',
    order_index: 1,
    title: '1 Build',
    description: 'Build step',
    output_name: 'patch',
    output_kind: 'Code',
  };
  const startKind: NodeKind = { Start: {} };
  const builderKind: NodeKind = {
    Agent: {
      agent_id: firstAgent.id,
      overrides: null,
      output_globs: [],
    },
  };
  const reviewerKind: NodeKind = {
    Agent: {
      agent_id: secondAgent.id,
      overrides: null,
      output_globs: [],
    },
  };
  const endKind: NodeKind = { End: {} };
  const startPorts = createDefaultPortsForKind(startKind);
  const builderPorts = createDefaultPortsForKind(builderKind);
  const reviewerPorts = createDefaultPortsForKind(reviewerKind);
  const endPorts = createDefaultPortsForKind(endKind);
  const flow: FlowGraph = {
    id: 'flw_disable_test',
    name: 'Disable Impact Test Flow',
    description: 'Test flow',
    ui_meta: {
      is_template: false,
      turns: [step],
      rounds: [],
    },
    nodes: [
      {
        id: 'start',
        label: 'Start',
        position: { x: 0, y: 0 },
        kind: startKind,
        inputs: startPorts.inputs,
        outputs: startPorts.outputs,
      },
      {
        id: 'agent-builder',
        label: firstAgent.name,
        position: { x: 240, y: 0 },
        kind: builderKind,
        inputs: builderPorts.inputs,
        outputs: builderPorts.outputs,
        ui_meta: {
          turn_id: step.id,
          override_patch: { model: 'custom-model' },
        },
      },
      {
        id: 'agent-reviewer',
        label: secondAgent.name,
        position: { x: 480, y: 0 },
        kind: reviewerKind,
        inputs: reviewerPorts.inputs,
        outputs: reviewerPorts.outputs,
        ui_meta: {
          turn_id: step.id,
        },
      },
      {
        id: 'end',
        label: 'End',
        position: { x: 720, y: 0 },
        kind: endKind,
        inputs: endPorts.inputs,
        outputs: endPorts.outputs,
      },
    ],
    edges: [
      {
        id: 'e-start-builder',
        source_node: 'start',
        source_port: 'out',
        target_node: 'agent-builder',
        target_port: 'in',
        kind: 'Forward',
      },
      {
        id: 'e-builder-reviewer',
        source_node: 'agent-builder',
        source_port: 'out',
        target_node: 'agent-reviewer',
        target_port: 'in',
        kind: 'Forward',
      },
    ],
  };
  return { flow, step, roster };
}

function ConnectedStepInspector(props: {
  readonly step: FlowTurnDef;
  readonly roster: readonly AgentProfile[];
  readonly overridesClient: OverridesApiClient;
}): ReactElement {
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  return (
    <StepInspectorDrawer
      step={props.step}
      orderedSteps={[props.step]}
      nodes={nodes}
      edges={edges}
      rosterAgents={props.roster}
      overridesClient={props.overridesClient}
      onClose={(): void => undefined}
      onSelectStep={(): void => undefined}
      onSelectNode={(): void => undefined}
      onAddAgentToStep={(): void => undefined}
      onDeleteStep={(): void => undefined}
    />
  );
}

describe('DisableImpactConfirmModal', () => {
  it('speaks Spanish', () => {
    setLocale('es');
    try {
      render(<DisableImpactConfirmModal open={true} mode="disable_node" targetLabel="Builder" onConfirm={vi.fn()} onCancel={vi.fn()}
        effects={[{ node_id: 'node-warn', severity: 'changes_flow', summary: 'x', affected_downstream: ['node-ship'], validation_errors: [] }]} />);
      const modal = screen.getByTestId('disable-impact-confirm-modal');
      expect(modal.textContent).toContain('¿Desactivar Builder?');
      expect(within(modal).getByTestId('disable-impact-severity-node-warn').textContent).toBe('Cambia el flujo');
      expect(screen.getByTestId('disable-impact-confirm-button').textContent).toBe('Desactivar de todos modos');
    } finally {
      setLocale(null);
    }
  });

  it('renders no_effect, changes_flow, and breaks_flow severities, errors, and both modes', () => {
    const effects: readonly DisabledNodeEffect[] = [
      {
        node_id: 'node-ok',
        severity: 'no_effect',
        summary: 'Optional helper node can be skipped safely.',
        affected_downstream: [],
        validation_errors: [],
      },
      {
        node_id: 'node-warn',
        severity: 'changes_flow',
        summary: 'Skips review branch before handoff.',
        affected_downstream: ['node-ship'],
        validation_errors: [],
      },
      {
        node_id: 'node-break',
        severity: 'breaks_flow',
        summary: 'Breaks required Code input for downstream step.',
        affected_downstream: ['node-ship', 'node-qa'],
        validation_errors: ['Missing required producer for port "in".'],
      },
    ];
    const onConfirm = vi.fn();
    const onCancel = vi.fn();

    const { rerender } = render(
      <DisableImpactConfirmModal
        open={true}
        mode="disable_node"
        targetLabel="Builder"
        effects={effects}
        onConfirm={onConfirm}
        onCancel={onCancel}
      />,
    );

    const modal = screen.getByTestId('disable-impact-confirm-modal');
    expect(within(modal).getByTestId('disable-impact-severity-node-ok').textContent).toBe(
      'No effect',
    );
    expect(within(modal).getByTestId('disable-impact-severity-node-warn').textContent).toBe(
      'Changes flow',
    );
    expect(within(modal).getByTestId('disable-impact-severity-node-break').textContent).toBe(
      'Breaks flow',
    );
    expect(modal.textContent).toContain('Optional helper node can be skipped safely.');
    expect(modal.textContent).toContain('2 downstream:');
    expect(modal.textContent).toContain('Missing required producer for port "in".');
    expect(within(modal).getByTestId('disable-impact-confirm-button').textContent).toBe(
      'Disable anyway',
    );
    expect(within(modal).getByTestId('disable-impact-cancel-button').textContent).toBe(
      'Cancel',
    );

    fireEvent.click(within(modal).getByTestId('disable-impact-confirm-button'));
    expect(onConfirm).toHaveBeenCalledTimes(1);

    rerender(
      <DisableImpactConfirmModal
        open={true}
        mode="start_run"
        targetLabel="Release Flow"
        effects={effects}
        onConfirm={onConfirm}
        onCancel={onCancel}
      />,
    );

    expect(
      screen.getByTestId('disable-impact-confirm-button').textContent,
    ).toBe('Start anyway');
    expect(
      screen.getByTestId('disable-impact-cancel-button').textContent,
    ).toBe('Go back');

    fireEvent.click(screen.getByTestId('disable-impact-cancel-button'));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });
});

describe('StepInspectorDrawer node enable/disable flow', () => {
  it('predicts disabled effects, cancels cleanly, disables on confirm, re-enables immediately, and preserves ui_meta fields', async () => {
    const { flow, step, roster } = makeTestFlow();
    useFlowGraphStore.getState().loadFlow(flow);

    const { client, predictMock } = createMockOverridesClient(
      async (_flowId, req) => [
        {
          node_id: req.disabled_node_ids[0] ?? 'agent-builder',
          severity: 'changes_flow',
          summary: 'Downstream reviewer will receive unreviewed workspace state.',
          affected_downstream: ['agent-reviewer'],
          validation_errors: [],
        },
      ],
    );

    render(
      <ConnectedStepInspector
        step={step}
        roster={roster}
        overridesClient={client}
      />,
    );

    const toggleBtn = screen.getByTestId('step-node-toggle-enabled-agent-builder');
    expect(toggleBtn.getAttribute('aria-pressed')).toBe('true');

    // 1. Toggle OFF -> predicts impact & opens modal -> Cancel leaves enabled
    fireEvent.click(toggleBtn);
    await waitFor(() => {
      expect(screen.getByTestId('disable-impact-confirm-modal')).toBeTruthy();
    });
    expect(predictMock).toHaveBeenCalledWith(
      'flw_disable_test',
      { disabled_node_ids: ['agent-builder'] },
    );

    fireEvent.click(screen.getByTestId('disable-impact-cancel-button'));
    expect(screen.queryByTestId('disable-impact-confirm-modal')).toBeNull();
    const afterCancelNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-builder');
    expect(afterCancelNode?.ui_meta?.enabled).toBeUndefined();
    expect(screen.queryByTestId('step-node-disabled-badge-agent-builder')).toBeNull();

    // 2. Toggle OFF -> Confirm sets ui_meta.enabled = false and shows Disabled badge
    fireEvent.click(screen.getByTestId('step-node-toggle-enabled-agent-builder'));
    await waitFor(() => {
      expect(screen.getByTestId('disable-impact-confirm-modal')).toBeTruthy();
    });
    fireEvent.click(screen.getByTestId('disable-impact-confirm-button'));
    expect(screen.queryByTestId('disable-impact-confirm-modal')).toBeNull();

    const disabledNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-builder');
    expect(disabledNode?.ui_meta?.enabled).toBe(false);
    expect(disabledNode?.ui_meta?.override_patch).toEqual({ model: 'custom-model' });
    expect(disabledNode !== undefined && isFlowNodeDisabled(disabledNode)).toBe(true);
    expect(screen.getByTestId('step-node-disabled-badge-agent-builder').textContent).toBe(
      'Disabled',
    );
    expect(
      screen.getByTestId('step-node-toggle-enabled-agent-builder').getAttribute('aria-pressed'),
    ).toBe('false');

    // Verify consult partner edits preserve override_patch and enabled
    act(() => {
      useFlowGraphStore
        .getState()
        .toggleNodeConsultPartner('agent-builder', 'Reviewer');
      useFlowGraphStore.getState().clearNodeConsultPartners('agent-builder');
    });
    const afterConsultNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-builder');
    expect(afterConsultNode?.ui_meta?.enabled).toBe(false);
    expect(afterConsultNode?.ui_meta?.override_patch).toEqual({
      model: 'custom-model',
    });

    // Start/End cannot be disabled
    act(() => {
      useFlowGraphStore.getState().setNodeEnabled('start', false);
    });
    const startNode = useFlowGraphStore.getState().nodes.find((n) => n.id === 'start');
    expect(startNode !== undefined && isFlowNodeDisabled(startNode)).toBe(false);

    // 3. Toggle back ON immediately re-enables without opening modal
    fireEvent.click(screen.getByTestId('step-node-toggle-enabled-agent-builder'));
    expect(screen.queryByTestId('disable-impact-confirm-modal')).toBeNull();
    const reenabledNode = useFlowGraphStore
      .getState()
      .nodes.find((n) => n.id === 'agent-builder');
    expect(reenabledNode?.ui_meta?.enabled).toBe(true);
    expect(screen.queryByTestId('step-node-disabled-badge-agent-builder')).toBeNull();
  });

  it('falls back gracefully when predictDisabledEffects fails offline', async () => {
    const { flow, step, roster } = makeTestFlow();
    useFlowGraphStore.getState().loadFlow(flow);

    const { client: offlineClient } = createMockOverridesClient(async () => {
      throw new Error('Network unavailable');
    });

    render(
      <ConnectedStepInspector
        step={step}
        roster={roster}
        overridesClient={offlineClient}
      />,
    );

    fireEvent.click(screen.getByTestId('step-node-toggle-enabled-agent-builder'));
    await waitFor(() => {
      expect(screen.getByTestId('disable-impact-confirm-modal')).toBeTruthy();
    });
    expect(
      screen.getByTestId('disable-impact-severity-agent-builder').textContent,
    ).toBe('Changes flow');
  });
});

describe('StepInspectorDrawer handoff and context selectors', () => {
  it('edits handoff_mode on incoming edges and context_mode on member nodes', () => {
    const { flow, step, roster } = makeTestFlow();
    const nodes = flow.nodes.map((node) =>
      node.id === 'agent-builder' ? { ...node, ui_meta: { turn_id: 'turn_0_plan' } } : node,
    );
    useFlowGraphStore.getState().loadFlow({ ...flow, nodes });
    const { client } = createMockOverridesClient(async () => []);
    render(<ConnectedStepInspector step={step} roster={roster} overridesClient={client} />);

    const passThrough = screen.getByTestId('step-inspector-handoff-node:agent-builder-pass_through');
    expect(passThrough.getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(passThrough);
    const edge = useFlowGraphStore.getState().edges.find((e) => e.id === 'e-builder-reviewer');
    expect(edge?.handoff_mode).toBe('pass_through');
    expect(screen.getByTestId('step-inspector-handoff-node:agent-builder-pass_through').getAttribute('aria-pressed')).toBe('true');
    if (edge !== undefined) {
      useFlowGraphStore.getState().updateEdgeModeAndInteraction(edge.id, edge.kind);
    }
    expect(
      useFlowGraphStore.getState().edges.find((e) => e.id === 'e-builder-reviewer')?.handoff_mode,
    ).toBe('pass_through');

    fireEvent.click(screen.getByTestId('step-inspector-context-agent-reviewer-resume'));
    const reviewer = useFlowGraphStore.getState().nodes.find((n) => n.id === 'agent-reviewer');
    expect(reviewer?.ui_meta?.override_patch?.context_mode).toBe('resume');
    expect(reviewer?.ui_meta?.turn_id).toBe(step.id);
  });
});

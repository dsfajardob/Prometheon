import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type { FlowEdge, FlowNode, NodeKind } from '@prometheon/contracts';
import { NodeReplacementPanel } from './index';
import type {
  NodeReplacementEvaluationView,
  ReplacementCandidateView,
} from './index';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function makeHarnessNode(
  id: string,
  label: string,
  turnId: string | null = 'turn_3_impl',
): FlowNode {
  const kind: NodeKind = {
    Harness: {
      cli_bin: 'codex',
      args_template: ['exec', '--json'],
      prompt_template: 'Implement backend routes with strict error types.',
      output_globs: ['crates/flow-daemon/src/*.rs'],
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { x: 400, y: 200 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: turnId,
      agent_id: 'agt_starter_backend',
      agent_name: label,
      agent_role: 'Backend Developer',
      agent_output_kind: 'Code',
    },
  };
}

function makeCandidate(
  overrides: Partial<ReplacementCandidateView> & {
    readonly candidateId: string;
    readonly label: string;
  },
): ReplacementCandidateView {
  const targetNode = makeHarnessNode('agent-backend-dev', overrides.label);
  return {
    candidateKind: 'agent',
    subtitle: 'Role Subtitle',
    outputKind: 'Code',
    compatible: true,
    incompatibilityReasons: [],
    lostConfigWarnings: [],
    preservedUpstreamCount: 2,
    preservedDownstreamCount: 2,
    replacementNode: targetNode,
    remappedEdges: [
      {
        id: 'edge-up',
        source_node: 'input-workspace',
        source_port: CANONICAL_PORTS.INPUT_OUT,
        target_node: 'agent-backend-dev',
        target_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
      },
    ],
    ...overrides,
  };
}

describe('@prometheon/inspectors NodeReplacementPanel (1440x900 desktop baseline)', () => {
  it('renders sober non-replaceable notice for boundary anchors', () => {
    const startKind: NodeKind = { Start: {} };
    const startPorts = createDefaultPortsForKind(startKind);
    const startNode: FlowNode = {
      id: 'node-start',
      label: 'Start',
      position: { x: 40, y: 300 },
      kind: startKind,
      inputs: startPorts.inputs,
      outputs: startPorts.outputs,
    };

    const evaluation: NodeReplacementEvaluationView = {
      targetNodeId: 'node-start',
      isReplaceable: false,
      nonReplaceableReason:
        'Start and End are flow boundary anchors and cannot be replaced.',
      compatible: [],
      incompatible: [],
    };

    render(
      <NodeReplacementPanel
        node={startNode}
        evaluation={evaluation}
        onReplaceNode={vi.fn()}
      />,
    );

    expect(screen.getByTestId('replace-current-summary').textContent).toContain(
      'Start',
    );
    expect(
      screen.getByTestId('replace-non-replaceable-notice').textContent,
    ).toContain(
      'Start and End are flow boundary anchors and cannot be replaced.',
    );
    expect(screen.queryByTestId('replace-candidate-search')).toBeNull();
    expect(screen.queryByTestId('replace-compatible-list')).toBeNull();
  });

  it('filters candidates by search and kind, shows lost config warnings, expands incompatible reasons, and invokes onReplaceNode', () => {
    const node = makeHarnessNode('agent-backend-dev', 'Backend Dev');
    const remappedEdges: readonly FlowEdge[] = [
      {
        id: 'edge-1',
        source_node: 'input-workspace',
        source_port: CANONICAL_PORTS.INPUT_OUT,
        target_node: 'agent-backend-dev',
        target_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
      },
      {
        id: 'edge-2',
        source_node: 'agent-backend-dev',
        source_port: CANONICAL_PORTS.HARNESS_OUT_WORKSPACE,
        target_node: 'agent-qa',
        target_port: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
        kind: 'Forward',
      },
    ];

    const frontendCandidate = makeCandidate({
      candidateId: 'agent:agt_starter_frontend',
      label: 'Frontend Dev',
      subtitle: 'UI Engineer',
      outputKind: 'Code',
      preservedUpstreamCount: 2,
      preservedDownstreamCount: 2,
      remappedEdges,
      lostConfigWarnings: [
        {
          field: 'prompt_template',
          summary:
            'Custom node prompt template will be replaced by the new selection.',
        },
        {
          field: 'output_globs',
          summary:
            'Output globs (crates/flow-daemon/src/*.rs) will be replaced.',
        },
      ],
    });

    const loopCandidate = makeCandidate({
      candidateId: 'node:LoopController',
      candidateKind: 'node-kind',
      label: 'Loop',
      subtitle: 'Bounded Cycle Controller',
      outputKind: null,
      preservedUpstreamCount: 2,
      preservedDownstreamCount: 2,
      lostConfigWarnings: [],
    });

    const incompatibleInput = makeCandidate({
      candidateId: 'input:Text',
      candidateKind: 'node-kind',
      label: 'Text Input',
      subtitle: 'Input',
      outputKind: null,
      compatible: false,
      incompatibilityReasons: [
        'Upstream edge "edge-1" from "Workspace" cannot connect because Text Input has no input ports.',
      ],
      preservedUpstreamCount: 0,
      preservedDownstreamCount: 0,
      remappedEdges: [],
    });

    const incompatibleWriter = makeCandidate({
      candidateId: 'agent:agt_starter_writer',
      candidateKind: 'agent',
      label: 'Technical Writer',
      subtitle: 'Documentation Author',
      outputKind: 'Text',
      compatible: false,
      incompatibilityReasons: [
        'Technical Writer (Text) does not emit Verdict, Data, Cards, or Any output required by LoopBack edge "edge-qa-loop" into loop "dev-loop" until_data predicates.',
      ],
      preservedUpstreamCount: 1,
      preservedDownstreamCount: 0,
      remappedEdges: [],
    });

    const evaluation: NodeReplacementEvaluationView = {
      targetNodeId: 'agent-backend-dev',
      isReplaceable: true,
      nonReplaceableReason: null,
      compatible: [frontendCandidate, loopCandidate],
      incompatible: [incompatibleInput, incompatibleWriter],
    };

    const onReplaceNode = vi.fn<
      (replacementNode: FlowNode, remappedEdges: readonly FlowEdge[]) => void
    >();

    const { container, rerender } = render(
      <NodeReplacementPanel
        node={node}
        evaluation={evaluation}
        currentTurnTitle="3 Implementation"
        incidentUpstreamCount={2}
        incidentDownstreamCount={2}
        onReplaceNode={onReplaceNode}
      />,
    );

    expect(container.querySelector('input[type="password"]')).toBeNull();

    const summary = screen.getByTestId('replace-current-summary');
    expect(summary.textContent).toContain('Backend Dev');
    expect(summary.textContent).toContain('3 Implementation');
    expect(summary.textContent).toContain('2 upstream · 2 downstream');

    expect(screen.getByTestId('replace-compatible-count').textContent).toBe('2');
    const frontendCard = screen.getByTestId(
      'replace-candidate-agent:agt_starter_frontend',
    );
    expect(frontendCard.textContent).toContain('Frontend Dev');
    expect(frontendCard.textContent).toContain('Code');
    expect(frontendCard.textContent).toContain(
      '2 upstream · 2 downstream preserved',
    );

    const lostConfigBox = screen.getByTestId(
      'replace-lost-config-agent:agt_starter_frontend',
    );
    expect(lostConfigBox.textContent).toContain(
      'Custom node prompt template will be replaced',
    );
    expect(lostConfigBox.textContent).toContain(
      'Output globs (crates/flow-daemon/src/*.rs) will be replaced.',
    );

    // Filter pills: Nodes -> only Loop
    fireEvent.click(screen.getByTestId('replace-filter-nodes'));
    expect(screen.getByTestId('replace-compatible-count').textContent).toBe('1');
    expect(
      screen.queryByTestId('replace-candidate-agent:agt_starter_frontend'),
    ).toBeNull();
    expect(
      screen.getByTestId('replace-candidate-node:LoopController'),
    ).toBeTruthy();

    // Filter pills: Agents -> only Frontend Dev
    fireEvent.click(screen.getByTestId('replace-filter-agents'));
    expect(screen.getByTestId('replace-compatible-count').textContent).toBe('1');
    expect(
      screen.getByTestId('replace-candidate-agent:agt_starter_frontend'),
    ).toBeTruthy();

    // Search miss shows clear empty state
    fireEvent.change(screen.getByTestId('replace-candidate-search'), {
      target: { value: 'nonexistent-xyz' },
    });
    expect(screen.getByTestId('replace-compatible-count').textContent).toBe('0');
    expect(screen.getByTestId('replace-compatible-empty').textContent).toContain(
      'No compatible replacements match',
    );

    // Reset filter & search, expand incompatible section
    fireEvent.click(screen.getByTestId('replace-filter-all'));
    fireEvent.change(screen.getByTestId('replace-candidate-search'), {
      target: { value: '' },
    });

    const toggleBtn = screen.getByTestId('replace-incompatible-toggle');
    expect(toggleBtn.getAttribute('aria-expanded')).toBe('false');
    expect(toggleBtn.textContent).toContain('Incompatible candidates (2)');
    expect(screen.queryByTestId('replace-incompatible-input:Text')).toBeNull();

    fireEvent.click(toggleBtn);
    expect(toggleBtn.getAttribute('aria-expanded')).toBe('true');

    const disabledInputBtn = screen.getByTestId('replace-disabled-input:Text');
    expect(disabledInputBtn.hasAttribute('disabled')).toBe(true);
    expect(disabledInputBtn.getAttribute('aria-disabled')).toBe('true');
    expect(disabledInputBtn.textContent).toBe('Incompatible');
    expect(
      screen.getByTestId('replace-incompatible-input:Text').textContent,
    ).toContain('has no input ports');

    const disabledWriterBtn = screen.getByTestId(
      'replace-disabled-agent:agt_starter_writer',
    );
    expect(disabledWriterBtn.hasAttribute('disabled')).toBe(true);
    expect(
      screen.getByTestId('replace-incompatible-agent:agt_starter_writer')
        .textContent,
    ).toContain('until_data');

    // Click Replace on Frontend Dev
    fireEvent.click(
      screen.getByTestId('replace-apply-agent:agt_starter_frontend'),
    );
    expect(onReplaceNode).toHaveBeenCalledTimes(1);
    expect(onReplaceNode).toHaveBeenCalledWith(
      frontendCandidate.replacementNode,
      remappedEdges,
    );
    expect(
      screen.getByTestId('replace-confirmation-banner').textContent,
    ).toContain('Frontend Dev');

    // Switching to another node ID clears confirmation feedback
    const otherNode = makeHarnessNode('agent-qa', 'QA Reviewer');
    rerender(
      <NodeReplacementPanel
        node={otherNode}
        evaluation={{ ...evaluation, targetNodeId: 'agent-qa' }}
        onReplaceNode={onReplaceNode}
      />,
    );
    expect(screen.queryByTestId('replace-confirmation-banner')).toBeNull();
  });
});

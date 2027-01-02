import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  AgentProfile,
  DataFieldDef,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowTurnDef,
  NodeKind,
} from '@prometheon/contracts';
import { createStarterAgents, useAgentRosterStore, useFlowGraphStore } from '@prometheon/domain';
import { FlowGraphListView } from './FlowGraphListView';
import { StepInspectorDrawer } from './StepInspectorDrawer';

const FORBIDDEN_CLASSES =
  /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)(?:-\d+|\b)|\bdark:|transition-all/i;
const FORBIDDEN_WORDS = /\b(context|contract|previous|snapshot|hidden)\b/i;

const baseStarter = createStarterAgents(1_765_000_000_000);
const templateAgent = baseStarter[0];
if (templateAgent === undefined) {
  throw new Error('Expected at least one starter agent');
}

const PRICER_FIELDS: readonly DataFieldDef[] = [
  { name: 'total_eur', field_type: 'number', required: true, description: 'Total amount in euros' },
  { name: 'summary', field_type: 'text', required: true, description: 'One-line quote summary' },
  { name: 'expedited', field_type: 'yes_no', required: false, description: null },
];

const PRICER_AGENT: AgentProfile = {
  ...templateAgent,
  id: 'agt_pricer',
  name: 'Pricer',
  role: 'Pricing Analyst',
  output_contract: { kind: 'data', json_schema: null, fields: [...PRICER_FIELDS] },
};

const NOTES_AGENT: AgentProfile = {
  ...templateAgent,
  id: 'agt_notes',
  name: 'Notes Collector',
  role: 'Note Gatherer',
  output_contract: { kind: 'data', json_schema: null },
};

const REVIEWER_AGENT: AgentProfile = {
  ...templateAgent,
  id: 'agt_reviewer',
  name: 'Reviewer',
  role: 'Quality Reviewer',
  output_contract: { kind: 'verdict' },
};

const ROSTER: readonly AgentProfile[] = [PRICER_AGENT, NOTES_AGENT, REVIEWER_AGENT];

function makeAgentNode(id: string, label: string, agentId: string, stepId: string, x: number): FlowNode {
  const kind: NodeKind = { Agent: { agent_id: agentId, overrides: null, output_globs: [] } };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { x, y: 0 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: { turn_id: stepId },
  };
}

function makeCodeNode(id: string, label: string, stepId: string, fields: readonly DataFieldDef[], x: number): FlowNode {
  const kind: NodeKind = {
    Code: {
      language: 'Python',
      script: 'print("{}")',
      output_kind: 'Data',
      data_fields: [...fields],
      reviewed: true,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { x, y: 120 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: { turn_id: stepId },
  };
}

function makeAnchorNode(id: string, label: string, kind: NodeKind, x: number): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label, position: { x, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
}

function makeHandoffEdge(from: FlowNode, to: FlowNode, mode: 'Forward' | 'NextRound' | 'LoopBack' = 'Forward'): FlowEdge {
  const sourcePort = from.outputs[0]?.id ?? 'result';
  const targetPort =
    (mode === 'LoopBack' ? to.inputs.find((p) => p.is_loop_feedback)?.id : undefined) ??
    to.inputs[0]?.id ??
    'prompt';
  if (mode === 'LoopBack') {
    return {
      id: `e_${from.id}_${to.id}_loopback`,
      source_node: from.id,
      source_port: sourcePort,
      target_node: to.id,
      target_port: targetPort,
      kind: 'LoopBack',
    };
  }
  return {
    id: `e_${from.id}_${to.id}_${mode.toLowerCase()}`,
    source_node: from.id,
    source_port: sourcePort,
    target_node: to.id,
    target_port: targetPort,
    kind: 'Forward',
    interaction: mode === 'NextRound' ? 'NextRound' : 'OutputHandoff',
  };
}

function buildThreeStepFlow(roundBeforeMode: 'NextRound' | 'LoopBack' = 'NextRound'): FlowGraph {
  const startNode = makeAnchorNode('node-start', 'Start', { Start: {} }, 0);
  const pricerNode = makeAgentNode('node_pricer', 'Pricer', PRICER_AGENT.id, 'turn_1', 240);
  const codeNode = makeCodeNode(
    'node_tax_code',
    'Tax Calculator',
    'turn_2',
    [{ name: 'net_eur', field_type: 'number', required: true, description: null }],
    520,
  );
  const notesNode = makeAgentNode('node_notes', 'Notes Collector', NOTES_AGENT.id, 'turn_2', 760);
  const reviewerNode = makeAgentNode('node_reviewer', 'Reviewer', REVIEWER_AGENT.id, 'turn_3', 1040);
  const endNode = makeAnchorNode('node-end', 'End', { End: {} }, 1280);

  const turns: FlowTurnDef[] = [
    { id: 'turn_1', order_index: 1, title: 'Plan', description: '' },
    {
      id: 'turn_2',
      order_index: 2,
      title: 'Calculate',
      description: '',
      inputs: [{ mode: 'selected_fields', source: 'node_pricer', fields: ['total_eur', 'stale_discount'] }],
    },
    {
      id: 'turn_3',
      order_index: 3,
      title: 'Verify',
      description: '',
      inputs: [{ mode: 'none', source: 'node_notes' }],
    },
  ];

  return {
    id: 'flw_takes_returns',
    name: 'Quote verification flow',
    description: '',
    ui_meta: { is_template: false, turns, rounds: [] },
    nodes: [startNode, pricerNode, codeNode, notesNode, reviewerNode, endNode],
    edges: [
      makeHandoffEdge(startNode, pricerNode),
      makeHandoffEdge(pricerNode, codeNode),
      makeHandoffEdge(codeNode, notesNode),
      makeHandoffEdge(notesNode, reviewerNode),
      makeHandoffEdge(reviewerNode, pricerNode, roundBeforeMode),
    ],
  };
}

function LiveStepDrawer(props: { readonly stepId: string }): ReactElement | null {
  const turns = useFlowGraphStore((state) => state.flowUiMeta?.turns ?? []);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const ordered = [...turns].sort((a, b) => a.order_index - b.order_index);
  const step = ordered.find((entry) => entry.id === props.stepId);
  if (step === undefined) return null;
  return (
    <StepInspectorDrawer
      step={step}
      orderedSteps={ordered}
      nodes={nodes}
      edges={edges}
      rosterAgents={ROSTER}
      onClose={vi.fn()}
      onSelectStep={vi.fn()}
      onSelectNode={vi.fn()}
      onAddAgentToStep={vi.fn()}
      onDeleteStep={vi.fn()}
    />
  );
}

const stepOf = (id: string): FlowTurnDef | undefined =>
  useFlowGraphStore.getState().flowUiMeta?.turns.find((step) => step.id === id);

describe('Flow Takes & Returns in list view and Some fields pick list in step drawer (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    useAgentRosterStore.setState({ agents: [...ROSTER], errorMessage: null, fieldErrors: {} });
    act(() => {
      useFlowGraphStore.getState().loadFlow(buildThreeStepFlow('NextRound'));
    });
  });

  afterEach(() => {
    cleanup();
    useAgentRosterStore.getState().reset();
  });

  it('shows Takes and Returns on each agent and code node in FlowGraphListView without extra columns or forbidden words/classes', () => {
    const { container } = render(
      <FlowGraphListView
        rosterAgents={ROSTER}
        activeTurnFilter={null}
        onChangeViewMode={vi.fn()}
        onAddAgent={vi.fn()}
      />,
    );

    const nodesTable = screen.getByTestId('flow-list-nodes-table');
    const headers = Array.from(nodesTable.querySelectorAll('thead th')).map((th) => th.textContent?.trim());
    expect(headers).toEqual(['Node', 'Kind / role', 'Output', 'Step', 'Actions']);

    expect(screen.queryByTestId('flow-list-node-takes-node-start')).toBeNull();
    expect(screen.queryByTestId('flow-list-node-returns-node-end')).toBeNull();

    // Step 1: Pricer receives a Next round edge from Reviewer and returns Data with declared fields & types
    expect(screen.getByTestId('flow-list-node-takes-node_pricer').textContent).toBe(
      'Takes: Reviewer (From the round before)',
    );
    expect(screen.getByTestId('flow-list-node-returns-node_pricer').textContent).toBe(
      'Returns: Data · total_eur (Number), summary (Text), expedited (Yes / No)',
    );

    // Step 2: Code node narrowed to Some fields of Pricer, returning Data with net_eur (Number)
    expect(screen.getByTestId('flow-list-node-takes-node_tax_code').textContent).toBe(
      'Takes: Pricer (Some fields: total_eur, stale_discount)',
    );
    expect(screen.getByTestId('flow-list-node-returns-node_tax_code').textContent).toBe(
      'Returns: Data · net_eur (Number)',
    );

    // Step 2: Data agent with no declared fields shows 'any fields'
    expect(screen.getByTestId('flow-list-node-takes-node_notes').textContent).toBe(
      'Takes: Tax Calculator',
    );
    expect(screen.getByTestId('flow-list-node-returns-node_notes').textContent).toBe(
      'Returns: Data · any fields',
    );

    // Step 3: Verdict agent whose step narrows Notes Collector to Nothing
    expect(screen.getByTestId('flow-list-node-takes-node_reviewer').textContent).toBe(
      'Takes: Notes Collector (Nothing)',
    );
    expect(screen.getByTestId('flow-list-node-returns-node_reviewer').textContent).toBe(
      'Returns: Verdict',
    );

    // A direct LoopBack edge also renders 'From the round before'
    act(() => {
      useFlowGraphStore.getState().loadFlow(buildThreeStepFlow('LoopBack'));
    });
    expect(screen.getByTestId('flow-list-node-takes-node_pricer').textContent).toBe(
      'Takes: Reviewer (From the round before)',
    );

    expect(container.textContent ?? '').not.toMatch(FORBIDDEN_WORDS);
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });

  it('offers declared fields to tick in StepInspectorDrawer, marks undeclared stored fields, and keeps typed input when no fields are declared', () => {
    const { container, rerender } = render(
      <>
        <LiveStepDrawer stepId="turn_2" />
        <FlowGraphListView
          rosterAgents={ROSTER}
          activeTurnFilter={null}
          onChangeViewMode={vi.fn()}
          onAddAgent={vi.fn()}
        />
      </>,
    );

    const drawer = screen.getByTestId('step-inspector-drawer');
    const pricerTakes = 'step-inspector-takes-step:turn_1';

    // Pricer declares fields: checklist renders instead of typed input
    expect(within(drawer).queryByTestId(`${pricerTakes}-fields`)).toBeNull();
    const fieldList = within(drawer).getByTestId(`${pricerTakes}-field-list`);
    expect(fieldList.textContent ?? '').not.toMatch(FORBIDDEN_WORDS);

    const totalCheckbox = within(drawer).getByTestId<HTMLInputElement>(`${pricerTakes}-field-total_eur`);
    const summaryCheckbox = within(drawer).getByTestId<HTMLInputElement>(`${pricerTakes}-field-summary`);
    const expeditedCheckbox = within(drawer).getByTestId<HTMLInputElement>(`${pricerTakes}-field-expedited`);
    const staleCheckbox = within(drawer).getByTestId<HTMLInputElement>(`${pricerTakes}-field-stale_discount`);

    expect(totalCheckbox.checked).toBe(true);
    expect(summaryCheckbox.checked).toBe(false);
    expect(expeditedCheckbox.checked).toBe(false);
    expect(staleCheckbox.checked).toBe(true);
    expect(within(drawer).getByTestId(`${pricerTakes}-undeclared-stale_discount`).textContent).toBe(
      "Not in this agent's fields",
    );

    // Ticking a declared field keeps the undeclared stored field visible until unticked
    fireEvent.click(summaryCheckbox);
    expect(stepOf('turn_2')?.inputs).toEqual([
      { mode: 'selected_fields', source: 'node_pricer', fields: ['total_eur', 'stale_discount', 'summary'] },
    ]);
    expect(within(drawer).getByTestId(`${pricerTakes}-undeclared-stale_discount`).textContent).toBe(
      "Not in this agent's fields",
    );

    // Unticking the undeclared stored field removes it cleanly and updates the list view
    fireEvent.click(staleCheckbox);
    expect(stepOf('turn_2')?.inputs).toEqual([
      { mode: 'selected_fields', source: 'node_pricer', fields: ['total_eur', 'summary'] },
    ]);
    expect(within(drawer).queryByTestId(`${pricerTakes}-undeclared-stale_discount`)).toBeNull();
    expect(screen.getByTestId('flow-list-node-takes-node_tax_code').textContent).toBe(
      'Takes: Pricer (Some fields: total_eur, summary)',
    );

    // Unticking all fields clears invalid empty selected_fields while keeping the pick list open to re-tick
    fireEvent.click(totalCheckbox);
    fireEvent.click(summaryCheckbox);
    expect(stepOf('turn_2')?.inputs ?? null).toBeNull();
    expect(within(drawer).getByTestId(`${pricerTakes}-field-list`)).toBeTruthy();
    fireEvent.click(expeditedCheckbox);
    expect(stepOf('turn_2')?.inputs).toEqual([
      { mode: 'selected_fields', source: 'node_pricer', fields: ['expedited'] },
    ]);

    // Step 3 receives Notes Collector (Data with no declared fields): typed input fallback stays
    rerender(<LiveStepDrawer stepId="turn_3" />);
    const step3Drawer = screen.getByTestId('step-inspector-drawer');
    const notesTakes = 'step-inspector-takes-step:turn_2';
    fireEvent.click(within(step3Drawer).getByTestId(`${notesTakes}-selected_fields`));
    expect(within(step3Drawer).queryByTestId(`${notesTakes}-field-list`)).toBeNull();
    const typedInput = within(step3Drawer).getByTestId<HTMLInputElement>(`${notesTakes}-fields`);
    fireEvent.change(typedInput, { target: { value: 'note_body, author' } });
    fireEvent.keyDown(typedInput, { key: 'Enter' });
    expect(stepOf('turn_3')?.inputs).toEqual([
      { mode: 'selected_fields', source: 'node_notes', fields: ['note_body', 'author'] },
    ]);

    // Step 1 receives Reviewer via Next round edge: drawer surfaces 'From the round before'
    rerender(<LiveStepDrawer stepId="turn_1" />);
    const step1Drawer = screen.getByTestId('step-inspector-drawer');
    expect(within(step1Drawer).getByTestId('step-inspector-upstream-step:turn_3').textContent).toContain(
      'From the round before',
    );
    const takesSection = within(step1Drawer).getByText('Inputs and output').closest('section');
    expect(takesSection?.textContent ?? '').not.toMatch(FORBIDDEN_WORDS);
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });
});

describe('a step\'s relationships and talking turns in the flow editor\'s step drawer (W7-STEP, 1440x900)', () => {
  beforeEach(() => {
    useAgentRosterStore.setState({ agents: [...ROSTER], errorMessage: null, fieldErrors: {} });
    act(() => {
      useFlowGraphStore.getState().loadFlow(buildThreeStepFlow('NextRound'));
    });
  });

  afterEach(() => {
    cleanup();
    useAgentRosterStore.getState().reset();
  });

  it('shows what feeds the step and what it feeds, edits handoffs in the neighbourhood editor, and says what talking turns mean', async () => {
    render(<LiveStepDrawer stepId="turn_3" />);
    expect(screen.getByTestId('step-inspector-relations-takes').textContent).toBe('Calculate');
    // The way back to the next round is no handoff to a later step.
    expect(screen.getByTestId('step-inspector-relations-feeds').textContent).toBe('None');
    expect(screen.getByTestId('step-inspector-turns-meaning').textContent).toBe('Each agent works once, then the step hands over.');
    fireEvent.click(within(screen.getByTestId('step-inspector-output-requirement')).getByRole('button', { name: 'Optional' }));
    expect(stepOf('turn_3')?.optional).toBe(true);

    fireEvent.click(screen.getByTestId('step-inspector-relations-expand'));
    const dialog = screen.getByTestId('step-inspector-relations-dialog');
    fireEvent.change(within(dialog).getByTestId('step-inspector-relations-dialog-in-from'), { target: { value: 'node_pricer' } });
    fireEvent.click(within(dialog).getByTestId('step-inspector-relations-dialog-in-add'));
    const added = useFlowGraphStore.getState().edges.find((e) => e.source_node === 'node_pricer' && e.target_node === 'node_reviewer');
    if (added === undefined) throw new Error('no handoff added');
    expect(screen.getByTestId('step-inspector-relations-takes').textContent).toBe('CalculatePlan');
    const remove = within(dialog).getByTestId(`step-inspector-relations-remove-${added.id}`);
    await waitFor(() => { expect(remove.hasAttribute('disabled')).toBe(false); });
    fireEvent.click(remove);
    expect(useFlowGraphStore.getState().edges.some((e) => e.id === added.id)).toBe(false);
    act(() => { useFlowGraphStore.getState().undoGraphMutation(); });
    expect(useFlowGraphStore.getState().edges.some((e) => e.id === added.id)).toBe(true);
  });
  it('adds a handoff without taking a next-round one away, and draws a talk line for this step alone', async () => {
    const nextRound = (): boolean => useFlowGraphStore.getState().edges.some((e) => e.interaction === 'NextRound');
    // The Reviewer hands over to the Pricer's next round; a handoff between the same two is no toggle of it.
    act(() => { useFlowGraphStore.getState().toggleWirelessDataLink('node_reviewer', 'node_pricer'); });
    act(() => { useFlowGraphStore.getState().addDataLink('node_reviewer', 'node_pricer'); });
    expect(nextRound()).toBe(true);

    const graph = buildThreeStepFlow('NextRound');
    const checker = makeAgentNode('node_checker', 'Checker', REVIEWER_AGENT.id, 'turn_3', 1160);
    act(() => { useFlowGraphStore.getState().loadFlow({ ...graph, nodes: [...graph.nodes, checker] }); });
    render(<LiveStepDrawer stepId="turn_3" />);
    fireEvent.click(screen.getByTestId('step-inspector-mode-conversation'));
    // No talk line joins the Reviewer and the Checker yet: the turns would do nothing, and the drawer says so.
    expect(screen.getByTestId('step-inspector-turns-why')).toBeTruthy();
    fireEvent.click(screen.getByTestId('step-inspector-relations-expand'));
    const dialog = screen.getByTestId('step-inspector-relations-dialog');
    fireEvent.change(within(dialog).getByTestId('step-inspector-relations-dialog-talk-a'), { target: { value: 'node_reviewer' } });
    fireEvent.change(within(dialog).getByTestId('step-inspector-relations-dialog-talk-b'), { target: { value: 'node_checker' } });
    fireEvent.click(within(dialog).getByTestId('step-inspector-relations-dialog-talk-add'));
    await waitFor(() => { expect(useFlowGraphStore.getState().flowUiMeta?.talk_lines?.length).toBe(1); });
    expect(useFlowGraphStore.getState().flowUiMeta?.talk_lines?.[0]).toMatchObject({ from_node: 'node_reviewer', to_node: 'node_checker', turn_id: 'turn_3' });
    expect(screen.queryByTestId('step-inspector-turns-why')).toBeNull();
  });
});

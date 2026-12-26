import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowEdge, FlowGraph, FlowNode, FlowTurnDef, NodeKind } from '@prometheon/contracts';
import { createStarterAgents, useAgentRosterStore, useFlowGraphStore } from '@prometheon/domain';
import { Toaster, clearToasts } from '@prometheon/ui';
import { FlowUpperTimelineHeader } from './FlowUpperTimelineHeader';
import { StepInspectorDrawer } from './StepInspectorDrawer';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const roster = createStarterAgents(1_765_000_000_000);
const AGENT_KIND: NodeKind = { Agent: { agent_id: roster[0]?.id ?? null, overrides: null, output_globs: [] } };
const PORTS = createDefaultPortsForKind(AGENT_KIND);

function agent(id: string, stepId: string, x: number): FlowNode {
  return { id, label: id, position: { x, y: 0 }, kind: AGENT_KIND, inputs: PORTS.inputs, outputs: PORTS.outputs, ui_meta: { turn_id: stepId } };
}

function edge(from: string, to: string): FlowEdge {
  return { id: `e_${from}_${to}`, source_node: from, source_port: PORTS.outputs[0]?.id ?? 'out', target_node: to, target_port: PORTS.inputs[0]?.id ?? 'in', kind: 'Forward' };
}

/** Plan (cards), Build (card by card), then Research and Notes, two ordinary steps; `cards: false` makes Build an ordinary step too. */
function flow(cards = true): FlowGraph {
  const turns: FlowTurnDef[] = [
    { id: 'plan', order_index: 1, title: 'Plan', description: '', output_kind: 'Cards' },
    { id: 'build', order_index: 2, title: 'Build', description: '', ...(cards ? { step_mode: 'per_card_loop' } : {}) },
    { id: 'research', order_index: 3, title: 'Research', description: '' },
    { id: 'notes', order_index: 4, title: 'Notes', description: '' },
  ];
  return {
    id: 'flw_marks', name: 'Marks', description: '',
    ui_meta: { is_template: false, turns, rounds: [] },
    nodes: turns.map((turn, i) => agent(`a_${turn.id}`, turn.id, i * 400)),
    edges: [edge('a_plan', 'a_build'), edge('a_build', 'a_research'), edge('a_research', 'a_notes')],
  };
}

const steps = (): FlowTurnDef[] => [...(useFlowGraphStore.getState().flowUiMeta?.turns ?? [])].sort((a, b) => a.order_index - b.order_index);
const order = (): string[] => steps().map((step) => step.id);
const stepOf = (id: string): FlowTurnDef | undefined => steps().find((step) => step.id === id);
const pressed = (testId: string): string | null => screen.getByTestId(testId).getAttribute('aria-pressed');
const markOf = (id: string): string | null => screen.queryByTestId(`timeline-turn-mark-${id}`)?.textContent ?? null;

/** The timeline and the drawer of one step, both reading the store, as the flow editor mounts them. */
function Editor(props: { readonly stepId: string }): ReactElement {
  const turns = useFlowGraphStore((state) => state.flowUiMeta?.turns ?? []);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const ordered = [...turns].sort((a, b) => a.order_index - b.order_index);
  const step = ordered.find((entry) => entry.id === props.stepId);
  return (
    <>
      <FlowUpperTimelineHeader activeTurnFilter={null} onSelectTurn={vi.fn()} rosterAgents={roster} />
      {step !== undefined ? (
        <StepInspectorDrawer
          step={step} orderedSteps={ordered} nodes={nodes} edges={edges} rosterAgents={roster}
          onClose={vi.fn()} onSelectStep={vi.fn()} onSelectNode={vi.fn()} onAddAgentToStep={vi.fn()} onDeleteStep={vi.fn()}
        />
      ) : null}
      <Toaster />
    </>
  );
}

describe('Flow editor: a step runs before or after the card rounds (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    useAgentRosterStore.setState({ agents: [...roster], errorMessage: null, fieldErrors: {} });
    act(() => { useFlowGraphStore.getState().loadFlow(flow()); });
  });
  afterEach(() => { cleanup(); clearToasts(); useAgentRosterStore.getState().reset(); });

  it('marks a step before the cards: it moves to the front in one undo entry, the timeline and its preview say so, and Undo takes both back', () => {
    render(<Editor stepId="research" />);
    expect(pressed('step-inspector-segment-main')).toBe('true');
    expect(screen.queryByTestId('step-inspector-cadence')).toBeNull();
    const depth = useFlowGraphStore.getState().undoStack.length;

    fireEvent.click(screen.getByTestId('step-inspector-segment-before'));
    expect(order()).toEqual(['research', 'plan', 'build', 'notes']);
    expect(stepOf('research')?.segment).toBe('before');
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(depth + 1);
    expect(pressed('step-inspector-segment-before')).toBe('true');
    expect(markOf('research')).toBe('Once · before');
    fireEvent.mouseEnter(screen.getByTestId('timeline-turn-research'));
    expect(screen.getByTestId('timeline-step-preview').textContent).toContain('Once · before');
    expect(screen.getByText("Step 'Research' moved to position 1.")).toBeTruthy();

    fireEvent.click(screen.getByText('Undo'));
    expect(order()).toEqual(['plan', 'build', 'research', 'notes']);
    expect(stepOf('research')?.segment ?? null).toBeNull();
    expect(markOf('research')).toBeNull();
    expect(pressed('step-inspector-segment-main')).toBe('true');
  });

  it('marks a step after the rounds and switches when it runs; a session-end step moves behind the each-round ones; the note names round or session', () => {
    act(() => { useFlowGraphStore.getState().updateFlowStep('notes', { segment: 'after' }); });
    const { container } = render(<Editor stepId="research" />);
    expect(markOf('notes')).toBe('After each round');

    fireEvent.click(screen.getByTestId('step-inspector-segment-after'));
    expect(order()).toEqual(['plan', 'build', 'research', 'notes']);
    expect(screen.queryByText('Undo')).toBeNull();
    expect(pressed('step-inspector-cadence-each_round')).toBe('true');
    expect(screen.getByTestId('step-inspector-cadence-note').textContent).toBe("Its brief receives the round's finished cards and deliveries.");
    expect(markOf('research')).toBe('After each round');

    fireEvent.click(screen.getByTestId('step-inspector-cadence-session_end'));
    expect(stepOf('research')).toMatchObject({ segment: 'after', after_cadence: 'session_end' });
    expect(order()).toEqual(['plan', 'build', 'notes', 'research']);
    expect(screen.getByText("Step 'Research' moved to position 4.")).toBeTruthy();
    expect(screen.getByTestId('step-inspector-cadence-note').textContent).toBe(
      "Its brief receives the session's finished cards and deliveries. It does not run if the session is stopped or reaches its round limit, and runs again when Finish session picks up requeued cards or the session is reopened.",
    );
    expect(markOf('research')).toBe('Once · at end');
    fireEvent.mouseEnter(screen.getByTestId('timeline-turn-research'));
    expect(screen.getByTestId('timeline-step-preview').textContent).toContain('Once · at end');
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);

    fireEvent.click(screen.getByTestId('step-inspector-cadence-each_round'));
    expect(stepOf('research')?.after_cadence ?? null).toBeNull();
    expect(markOf('research')).toBe('After each round');
  });

  it('card steps and flows without a step that works card by card show nothing new', () => {
    const { rerender } = render(<Editor stepId="plan" />);
    expect(screen.queryByTestId('step-inspector-segment')).toBeNull();
    rerender(<Editor stepId="build" />);
    expect(screen.queryByTestId('step-inspector-segment')).toBeNull();
    act(() => { useFlowGraphStore.getState().loadFlow(flow(false)); });
    rerender(<Editor stepId="research" />);
    expect(screen.getByTestId('step-inspector-drawer')).toBeTruthy();
    expect(screen.queryByTestId('step-inspector-segment')).toBeNull();
    expect(screen.queryAllByTestId(/^timeline-turn-mark-/)).toHaveLength(0);
  });
});

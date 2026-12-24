import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowEdge, FlowGraph, FlowNode, FlowTurnDef, NodeKind } from '@prometheon/contracts';
import { createStarterAgents, useAgentRosterStore, useFlowGraphStore } from '@prometheon/domain';
import { Toaster, clearToasts } from '@prometheon/ui';
import { createDefaultPluginRegistry } from '../registry';
import { FlowCanvas } from '../FlowCanvas';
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

function threeSteps(firstTitle = 'Spec'): FlowGraph {
  const turns: FlowTurnDef[] = [
    { id: 'turn_1', order_index: 1, title: firstTitle, description: '' },
    { id: 'turn_2', order_index: 2, title: 'Build', description: '' },
    { id: 'turn_3', order_index: 3, title: 'Check', description: '', inputs: [{ mode: 'none', source: 'agent_2' }] },
  ];
  return {
    id: 'flw_custom_turns', name: 'Custom turns', description: '',
    ui_meta: { is_template: false, turns, rounds: [] },
    nodes: [agent('agent_1', 'turn_1', 0), agent('agent_2', 'turn_2', 400), agent('agent_3', 'turn_3', 800)],
    edges: [edge('agent_1', 'agent_2'), edge('agent_2', 'agent_3')],
  };
}

const steps = (): FlowTurnDef[] => [...(useFlowGraphStore.getState().flowUiMeta?.turns ?? [])].sort((a, b) => a.order_index - b.order_index);
const order = (): string[] => steps().map((step) => step.id);
const stepOf = (id: string): FlowTurnDef | undefined => steps().find((step) => step.id === id);

/** The timeline and the drawer of one step, both reading the store, as the flow editor mounts them. */
function Editor(props: { readonly stepId: string; readonly canvas?: boolean }): ReactElement {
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
          onClose={vi.fn()} onSelectStep={vi.fn()} onSelectNode={vi.fn()} onAddAgentToStep={vi.fn()}
          onDeleteStep={(id): void => { useFlowGraphStore.getState().removeFlowTurn(id); }}
        />
      ) : null}
      {props.canvas === true ? <div style={{ width: 1200, height: 700 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" paletteAgents={roster} /></div> : null}
      <Toaster />
    </>
  );
}

describe('Flow editor: a person builds their own steps (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    useAgentRosterStore.setState({ agents: [...roster], errorMessage: null, fieldErrors: {} });
    act(() => { useFlowGraphStore.getState().loadFlow(threeSteps()); });
  });
  afterEach(() => { cleanup(); clearToasts(); useAgentRosterStore.getState().reset(); });

  it('moves a step by Alt+arrows on the timeline and by the drawer buttons, keeps every id and the focus, and is off at the ends', () => {
    render(<Editor stepId="turn_3" />);
    const stepButton = (id: string): HTMLElement => screen.getByTestId(`timeline-turn-${id}`);
    act(() => { stepButton('turn_1').focus(); });
    fireEvent.keyDown(stepButton('turn_1'), { key: 'ArrowLeft', altKey: true });
    expect(order()).toEqual(['turn_1', 'turn_2', 'turn_3']);
    fireEvent.keyDown(stepButton('turn_1'), { key: 'ArrowRight', altKey: true });
    expect(order()).toEqual(['turn_2', 'turn_1', 'turn_3']);
    expect(document.activeElement).toBe(stepButton('turn_1'));
    fireEvent.keyDown(stepButton('turn_1'), { key: 'ArrowRight' });
    expect(order()).toEqual(['turn_2', 'turn_1', 'turn_3']);
    expect(document.activeElement).toBe(stepButton('turn_3'));

    const earlier = (): HTMLButtonElement => screen.getByRole('button', { name: 'Move earlier' });
    const later = (): HTMLButtonElement => screen.getByRole('button', { name: 'Move later' });
    expect(later().disabled).toBe(true);
    fireEvent.click(earlier());
    fireEvent.click(earlier());
    expect(order()).toEqual(['turn_3', 'turn_2', 'turn_1']);
    expect(earlier().disabled).toBe(true);
    expect(document.activeElement).toBe(later());
    expect(steps().map((step) => step.order_index)).toEqual([1, 2, 3]);
  });

  it('a step moved after the step that takes its output is an error, and the canvas toolbar counts what the header counts', () => {
    render(
      <>
        <FlowUpperTimelineHeader activeTurnFilter={null} onSelectTurn={vi.fn()} rosterAgents={roster} onToggleValidationPanel={vi.fn()} />
        <div style={{ width: 1200, height: 700 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" paletteAgents={roster} /></div>
      </>,
    );
    const errorsIn = (testId: string): number => Number(/^(\d+) errors?/.exec(screen.getByTestId(testId).textContent ?? '')?.[1] ?? 0);
    const before = errorsIn('flow-validation-status-pill');
    act(() => { useFlowGraphStore.getState().moveFlowTurn('turn_2', 2); });
    expect(order()).toEqual(['turn_1', 'turn_3', 'turn_2']);
    expect(errorsIn('flow-validation-status-pill')).toBe(before + 1);
    expect(errorsIn('toolbar-validation-status')).toBe(before + 1);
    expect(screen.getByTestId('toolbar-validation-status').textContent).not.toBe('Valid');
  });

  it('renames in place on the timeline: F2 or a double click, the 40-character edge, a taken name, Enter, Escape and blur; canvas keys stay silent', () => {
    render(<Editor stepId="none" canvas />);
    const field = (id: string): HTMLInputElement => screen.getByTestId<HTMLInputElement>(`timeline-turn-rename-${id}`);
    fireEvent.keyDown(screen.getByTestId('timeline-turn-turn_1'), { key: 'F2' });
    expect(document.activeElement).toBe(field('turn_1'));
    fireEvent.change(field('turn_1'), { target: { value: 'a'.repeat(41) } });
    expect(screen.getByTestId('timeline-rename-error').textContent).toBe('A step name has at most 40 characters');
    expect(field('turn_1').getAttribute('aria-invalid')).toBe('true');
    expect(field('turn_1').getAttribute('aria-describedby')).toBe(screen.getByTestId('timeline-rename-error').id);
    fireEvent.keyDown(field('turn_1'), { key: 'Enter' });
    expect(stepOf('turn_1')?.title).toBe('Spec');
    fireEvent.change(field('turn_1'), { target: { value: 'a'.repeat(40) } });
    expect(screen.queryByTestId('timeline-rename-error')).toBeNull();
    fireEvent.keyDown(field('turn_1'), { key: 'Enter' });
    expect(stepOf('turn_1')?.title).toBe('a'.repeat(40));
    expect(document.activeElement).toBe(screen.getByTestId('timeline-turn-turn_1'));

    fireEvent.doubleClick(screen.getByTestId('timeline-turn-turn_2'));
    fireEvent.change(field('turn_2'), { target: { value: 'CHECK' } });
    expect(screen.getByTestId('timeline-rename-error').textContent).toBe("Two steps are named 'CHECK'");
    const undoDepth = useFlowGraphStore.getState().undoStack.length;
    fireEvent.keyDown(field('turn_2'), { key: 'z', metaKey: true });
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(undoDepth);
    expect(stepOf('turn_1')?.title).toBe('a'.repeat(40));
    fireEvent.blur(field('turn_2'));
    expect(screen.queryByTestId('timeline-turn-rename-turn_2')).toBeNull();
    expect(stepOf('turn_2')?.title).toBe('Build');

    fireEvent.keyDown(screen.getByTestId('timeline-turn-turn_3'), { key: 'F2' });
    fireEvent.change(field('turn_3'), { target: { value: 'Gone' } });
    fireEvent.keyDown(field('turn_3'), { key: 'Escape' });
    expect(stepOf('turn_3')?.title).toBe('Check');
    expect(order()).toEqual(['turn_1', 'turn_2', 'turn_3']);

    // The step's title on the canvas: the store's answer shows beside the field and the old name stays.
    fireEvent.click(screen.getByTestId('turn-group-rename-btn-turn_2'));
    const frameField = screen.getByTestId('turn-group-rename-input-turn_2');
    fireEvent.change(frameField, { target: { value: 'b'.repeat(41) } });
    fireEvent.keyDown(frameField, { key: 'Enter' });
    expect(screen.getByTestId('turn-group-rename-error-turn_2').textContent).toBe('A step name has at most 40 characters');
    expect(frameField.getAttribute('aria-describedby')).toBe('turn-group-rename-error-turn_2');
    fireEvent.change(frameField, { target: { value: 'check' } });
    fireEvent.keyDown(frameField, { key: 'Enter' });
    expect(screen.getByTestId('turn-group-rename-error-turn_2').textContent).toBe("Two steps are named 'check'");
    fireEvent.change(frameField, { target: { value: 'b'.repeat(40) } });
    fireEvent.keyDown(frameField, { key: 'Enter' });
    expect(stepOf('turn_2')?.title).toBe('b'.repeat(40));
    expect(order()).toEqual(['turn_1', 'turn_2', 'turn_3']);
  });

  it('deletes a step without a question and Undo brings back the step, its nodes, their edges and the inputs that pointed at it', () => {
    const before = useFlowGraphStore.getState();
    render(<Editor stepId="turn_2" />);
    fireEvent.click(screen.getByTestId('step-inspector-delete'));
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(order()).toEqual(['turn_1', 'turn_3']);
    expect(useFlowGraphStore.getState().nodes.map((node) => node.id)).toEqual(['agent_1', 'agent_3']);
    expect(useFlowGraphStore.getState().edges).toHaveLength(0);
    expect(stepOf('turn_3')?.inputs ?? null).toBeNull();
    expect(screen.getByText("Step 'Build' was removed.")).toBeTruthy();
    fireEvent.click(screen.getByText('Undo'));
    expect(steps()).toEqual([...(before.flowUiMeta?.turns ?? [])]);
    expect(useFlowGraphStore.getState().nodes).toEqual(before.nodes);
    expect(useFlowGraphStore.getState().edges).toEqual(before.edges);
    expect(screen.queryByText('Undo')).toBeNull();
  });

  it('switches Wait for me, which writes wait_for_me (never a gate) and draws the gate mark before the step; the old gate spelling reads as on', () => {
    render(<Editor stepId="turn_2" />);
    const toggle = screen.getByTestId<HTMLInputElement>('step-inspector-wait-for-me');
    expect(toggle.checked).toBe(false);
    expect(screen.queryByTestId('timeline-wait-diamond-turn_2')).toBeNull();
    fireEvent.click(toggle);
    expect(stepOf('turn_2')?.wait_for_me).toBe(true);
    expect(stepOf('turn_2')?.gate ?? null).toBeNull();
    expect(screen.getByTestId('timeline-wait-diamond-turn_2').getAttribute('data-gate-kind')).toBe('wait_for_me');
    fireEvent.click(toggle);
    expect(stepOf('turn_2')?.wait_for_me ?? null).toBeNull();
    expect(screen.queryByTestId('timeline-wait-diamond-turn_2')).toBeNull();

    act(() => { useFlowGraphStore.getState().updateFlowStep('turn_2', { gate: { kind: 'pre_turn_wait_for_me' } }); });
    expect(screen.getByTestId<HTMLInputElement>('step-inspector-wait-for-me').checked).toBe(true);
    expect(screen.getByTestId('timeline-wait-diamond-turn_2')).toBeTruthy();
    expect(screen.queryByTestId('timeline-gate-diamond-turn_2')).toBeNull();
  });

  it('chooses what a step takes: Everything, Some fields and Nothing per source, and What you asked for, stored as the contract says', () => {
    const { container } = render(<Editor stepId="turn_2" />);
    const takes = 'step-inspector-takes-step:turn_1';
    expect(screen.getByText('What you asked for')).toBeTruthy();
    expect(screen.getByTestId(`${takes}-whole`).getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(screen.getByTestId(`${takes}-none`));
    expect(stepOf('turn_2')?.inputs).toEqual([{ mode: 'none', source: 'agent_1' }]);
    fireEvent.click(screen.getByTestId(`${takes}-selected_fields`));
    expect(stepOf('turn_2')?.inputs).toEqual([{ mode: 'none', source: 'agent_1' }]);
    const fields = screen.getByTestId(`${takes}-fields`);
    expect(document.activeElement).toBe(fields);
    fireEvent.change(fields, { target: { value: ['sk', 'a1'.repeat(10)].join('-') } });
    fireEvent.keyDown(fields, { key: 'Enter' });
    expect(screen.getByTestId(`${takes}-error`).textContent).toContain('looks like a key or a token');
    expect(fields.getAttribute('aria-invalid')).toBe('true');
    expect(stepOf('turn_2')?.inputs).toEqual([{ mode: 'none', source: 'agent_1' }]);
    fireEvent.change(fields, { target: { value: 'summary, risks' } });
    fireEvent.keyDown(fields, { key: 'Enter' });
    expect(stepOf('turn_2')?.inputs).toEqual([{ mode: 'selected_fields', source: 'agent_1', fields: ['summary', 'risks'] }]);
    fireEvent.click(screen.getByTestId('step-inspector-takes-input-none'));
    expect(stepOf('turn_2')?.inputs).toEqual([
      { mode: 'selected_fields', source: 'agent_1', fields: ['summary', 'risks'] },
      { mode: 'none', source: 'input' },
    ]);
    fireEvent.click(screen.getByTestId(`${takes}-whole`));
    fireEvent.click(screen.getByTestId('step-inspector-takes-input-whole'));
    expect(stepOf('turn_2')?.inputs ?? null).toBeNull();
    // The brief / pass-through control stays beside each source.
    expect(screen.getByTestId('step-inspector-handoff-step:turn_1')).toBeTruthy();

    // The name field of the drawer: the rule's sentence beside it, Enter keeps the field, leaving gives back the name.
    const title = screen.getByTestId<HTMLInputElement>('step-inspector-title-input');
    fireEvent.change(title, { target: { value: 'A & B' } });
    expect(screen.getByTestId('step-inspector-title-error').textContent).toBe("A step name uses letters, digits, spaces, _ and - only, not '&'");
    expect(title.getAttribute('aria-describedby')).toBe('step-inspector-title-error');
    fireEvent.change(title, { target: { value: 'c'.repeat(41) } });
    fireEvent.keyDown(title, { key: 'Enter' });
    expect(screen.getByTestId('step-inspector-title-error').textContent).toBe('A step name has at most 40 characters');
    fireEvent.change(title, { target: { value: 'spec' } });
    expect(screen.getByTestId('step-inspector-title-error').textContent).toBe("Two steps are named 'spec'");
    fireEvent.blur(title);
    expect(title.value).toBe('Build');
    expect(stepOf('turn_2')?.title).toBe('Build');
    fireEvent.change(title, { target: { value: 'c'.repeat(40) } });
    fireEvent.keyDown(title, { key: 'Enter' });
    expect(stepOf('turn_2')?.title).toBe('c'.repeat(40));
    expect(order()).toEqual(['turn_1', 'turn_2', 'turn_3']);
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });

  it('opens a flow whose step name breaks the rule with a warning, and blocks nothing', () => {
    act(() => { useFlowGraphStore.getState().loadFlow(threeSteps('2 Implement & Verify')); });
    const { container } = render(<Editor stepId="turn_1" />);
    expect(screen.getByTestId('timeline-turn-turn_1').getAttribute('data-validation-severity')).toBe('warning');
    fireEvent.click(screen.getByRole('button', { name: 'Move later' }));
    expect(order()).toEqual(['turn_2', 'turn_1', 'turn_3']);
    fireEvent.click(screen.getByTestId('step-inspector-wait-for-me'));
    expect(stepOf('turn_1')?.wait_for_me).toBe(true);
    fireEvent.keyDown(screen.getByTestId('timeline-turn-turn_1'), { key: 'F2' });
    expect(screen.getByTestId('timeline-rename-error')).toBeTruthy();
    fireEvent.change(screen.getByTestId('timeline-turn-rename-turn_1'), { target: { value: '2 Implement and Verify' } });
    fireEvent.keyDown(screen.getByTestId('timeline-turn-rename-turn_1'), { key: 'Enter' });
    expect(stepOf('turn_1')?.title).toBe('2 Implement and Verify');
    expect(screen.getByTestId('timeline-turn-turn_1').getAttribute('data-validation-severity')).toBe('none');
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });
});

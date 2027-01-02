import { beforeEach, describe, expect, it } from 'vitest';
import { CANONICAL_PORTS, createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowEdge, FlowGraph, FlowNode, FlowTurnDef, NodeKind } from '@prometheon/contracts';
import { useFlowGraphStore } from './flowGraphStore';
import { createStarterAgents } from './sessionRules';
import { isAutoGate, yoloCanDecide } from './sessionYolo';

const store = useFlowGraphStore.getState;

function node(id: string, step: string | null, kind: NodeKind = { Agent: { agent_id: 'writer', output_globs: [] } }): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: id, position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs, ui_meta: step === null ? null : { turn_id: step } };
}
const edge = (from: string, to: string, kind: FlowEdge['kind'] = 'Forward'): FlowEdge => ({
  id: `${from}>${to}`, source_node: from, source_port: CANONICAL_PORTS.HARNESS_OUT_TEXT, target_node: to, target_port: CANONICAL_PORTS.HARNESS_IN_PROMPT, kind,
});
const step = (id: string, order: number, title: string, extra: Partial<FlowTurnDef> = {}): FlowTurnDef => ({ id, order_index: order, title, description: '', ...extra });
function load(turns: FlowTurnDef[], nodes: FlowNode[] = [], edges: FlowEdge[] = []): void {
  const graph: FlowGraph = { id: 'flow-custom', name: 'Custom', description: '', nodes, edges, ui_meta: { is_template: false, turns } };
  store().loadFlow(graph);
}
const steps = (): Array<[string, number, string]> => (store().flowUiMeta?.turns ?? []).map((t) => [t.id, t.order_index, t.title]);

describe('step names where a person writes them', () => {
  beforeEach(() => { load([step('turn_1', 1, 'Research'), step('turn_2', 2, 'Report')], [node('a', 'turn_1'), node('b', 'turn_2')]); });

  it.each([
    ['A & B', "A step name uses letters, digits, spaces, _ and - only, not '&'"],
    ['x'.repeat(41), 'A step name has at most 40 characters'],
    ['   ', 'A step needs a name'],
    [' report ', "Two steps are named 'report'"],
  ])('refuses renaming to %j, changes nothing and adds no undo entry', (name, sentence) => {
    const before = store();
    expect(store().renameFlowTurn('turn_1', name)).toBe(sentence);
    expect(store()).toBe(before);
  });

  it('renames under a good name, keeps the id and adds one undo entry per rename', () => {
    expect(store().renameFlowTurn('turn_1', '  Ingest market  ')).toBeNull();
    expect(steps()).toEqual([['turn_1', 1, 'Ingest market'], ['turn_2', 2, 'Report']]);
    expect(store().renameFlowTurn('turn_1', 'ingest MARKET')).toBeNull();
    expect(store().undoStack).toHaveLength(2);
    store().updateFlowStep('turn_1', { title: 'a/b' });
    expect(steps()[0]?.[2]).toBe('ingest MARKET');
  });

  it('adds a step under the next free name when the one given is refused, with the same signature', () => {
    expect(store().addFlowTurn('a & b').title).toBe('3 Step 3');
    expect(store().addFlowTurn('3 step 3').title).toBe('4 Step 4');
    expect(store().addFlowTurn('REPORT').title).toBe('5 Step 5');
    expect(store().addFlowTurn('Ship').id).toBe('turn_6');
  });

  it('opens and keeps a flow that already holds a name the rule dislikes, with a warning only', () => {
    load([step('turn_1', 1, '2 Implement & Verify')], [node('start', null, { Start: {} }), node('a', 'turn_1')]);
    expect(store().toFlowGraph().ui_meta?.turns[0]?.title).toBe('2 Implement & Verify');
    expect(store().validationWarnings.map((w) => w.code)).toEqual(['step_name_invalid']);
    expect(store().validationDiagnostics.filter((d) => d.severity === 'error')).toEqual([]);
  });
});

describe('Wait for me and what a step takes', () => {
  it('applies wait_for_me and inputs; turning Wait for me off drops the old gate spelling too', () => {
    load([step('s', 1, 'S', { gate: { kind: 'pre_turn_wait_for_me' } })], [node('a', 's')]);
    store().updateFlowStep('s', { wait_for_me: true, inputs: [{ mode: 'none', source: 'input' }] });
    expect(store().flowUiMeta?.turns[0]).toMatchObject({ wait_for_me: true, inputs: [{ mode: 'none', source: 'input' }] });
    const before = store();
    store().updateFlowStep('s', { wait_for_me: true, inputs: [{ mode: 'none', source: 'input' }] });
    expect(store()).toBe(before);
    store().updateFlowStep('s', { wait_for_me: false, inputs: [] });
    expect(store().flowUiMeta?.turns[0]).toMatchObject({ wait_for_me: null, inputs: null, gate: null });
  });

  it('never lets YOLO pass a step that waits for the person, whatever the switches are', () => {
    expect(yoloCanDecide('pre_turn_wait_for_me')).toBe(false);
    expect(isAutoGate('pre_turn_wait_for_me', { auto_resolve_gates: ['pre_turn_wait_for_me', 'approve_output'] })).toBe(false);
    expect(isAutoGate('approve_output', { auto_resolve_gates: ['pre_turn_wait_for_me', 'approve_output'] })).toBe(true);
  });
});

describe('moving a step', () => {
  beforeEach(() => { load([step('a', 1, 'A'), step('b', 2, 'B'), step('c', 3, 'C')], [node('na', 'a'), node('nc', 'c')]); });

  it.each<[string, number, Array<[string, number, string]>]>([
    ['c', 0, [['c', 1, 'C'], ['a', 2, 'A'], ['b', 3, 'B']]],
    ['a', 2, [['b', 1, 'B'], ['c', 2, 'C'], ['a', 3, 'A']]],
  ])('moves %s to place %i, renumbers 1..n and keeps every id and node', (id, to, expected) => {
    const nodes = store().nodes;
    store().moveFlowTurn(id, to);
    expect(steps()).toEqual(expected);
    expect(store().nodes).toBe(nodes);
    store().undoGraphMutation();
    expect(steps()).toEqual([['a', 1, 'A'], ['b', 2, 'B'], ['c', 3, 'C']]);
  });

  it('moves a step after the step that takes its output, and the flow then shows the problem', () => {
    load([step('a', 1, 'A'), step('b', 2, 'B'), step('c', 3, 'C')], [node('start', null, { Start: {} }), node('na', 'a'), node('nb', 'b'), node('nc', 'c')], [edge('na', 'nb'), edge('nb', 'nc')]);
    expect(store().validationDiagnostics.filter((d) => d.severity === 'error')).toEqual([]);
    store().moveFlowTurn('b', 2);
    expect(steps()).toEqual([['a', 1, 'A'], ['c', 2, 'C'], ['b', 3, 'B']]);
    const errors = store().validationDiagnostics.filter((d) => d.severity === 'error');
    expect(errors.map((d) => [d.code, d.turn_id, d.message])).toEqual([['step_takes_later_output', 'c', "Step 'C' takes the output of step 'B', which runs after it"]]);
  });

  it.each([['a', -1], ['a', 3], ['a', 1.5], ['nope', 0], ['b', 1]])('leaves the state untouched for %s to %d', (id, to) => {
    const before = store();
    store().moveFlowTurn(id, to);
    expect(store()).toBe(before);
  });
});

describe('deleting a step', () => {
  it('takes its nodes, their edges and the other steps entries for them, and undo brings it all back', () => {
    const shared: FlowNode = { ...node('shared', 'two'), ui_meta: { turn_id: 'two', turn_tasks: [{ turn_id: 'three' }] } };
    load(
      [step('one', 1, 'One'), step('two', 2, 'Two'), step('three', 3, 'Three', { inputs: [{ mode: 'none', source: 'b' }, { mode: 'whole', source: 'a' }] })],
      [node('a', 'one'), node('b', 'two'), shared, node('c', 'three')],
      [edge('a', 'b'), edge('b', 'c'), edge('a', 'c')],
    );
    const before = store().toFlowGraph();
    store().removeFlowTurn('two');
    expect(steps().map(([id]) => id)).toEqual(['one', 'three']);
    expect(store().nodes.map((n) => n.id)).toEqual(['a', 'shared', 'c']);
    expect(store().nodes[1]?.ui_meta).toMatchObject({ turn_id: null, turn_tasks: [{ turn_id: 'three' }] });
    expect(store().edges.map((e) => e.id)).toEqual(['a>c']);
    expect(store().flowUiMeta?.turns[1]?.inputs).toEqual([{ mode: 'whole', source: 'a' }]);
    // A later edit is undone first, as every edit of the store; the next undo brings the step back.
    store().renameFlowTurn('one', 'First');
    store().undoGraphMutation();
    expect(steps().map(([id]) => id)).toEqual(['one', 'three']);
    store().undoGraphMutation();
    expect(store().toFlowGraph()).toEqual(before);
  });
});

describe('the default edge of a step', () => {
  it('feeds the first node of a step from the last nodes of the step before, and only the first', () => {
    const router = node('r', 'one', { Router: { routes: [] } });
    load([step('one', 1, 'One'), step('two', 2, 'Two')], [node('a', 'one'), router, node('b', 'one'), node('c', 'one')], [edge('a', 'r'), edge('r', 'b'), edge('r', 'c')]);
    const agent = createStarterAgents(0)[0];
    if (agent === undefined) throw new Error('no starter agent');
    const first = store().addAgentProfileNode(agent, { x: 0, y: 0 }, 'two');
    const fed = store().edges.filter((e) => e.target_node === first.id);
    expect(fed.map((e) => [e.source_node, e.source_port, e.target_port, e.kind, e.interaction])).toEqual([
      ['b', 'text', 'prompt', 'Forward', 'OutputHandoff'],
      ['c', 'text', 'prompt', 'Forward', 'OutputHandoff'],
    ]);
    const count = store().edges.length;
    store().addAgentProfileNode(agent, { x: 0, y: 200 }, 'two');
    store().addAgentProfileNode(agent, { x: 0, y: 400 }, 'one');
    expect(store().edges).toHaveLength(count);
  });
});

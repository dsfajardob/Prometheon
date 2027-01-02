import { beforeEach, describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowNode, FlowTurnDef, NodeKind } from '@prometheon/contracts';
import type { FlowStepPatch } from './flowGraphStore';
import { useFlowGraphStore } from './flowGraphStore';

const store = useFlowGraphStore.getState;
const MIXED_CODES = new Set(['segment_without_cards', 'segment_on_card_step', 'segment_before_misplaced', 'segment_after_misplaced', 'segment_skippable', 'after_cadence_without_after']);

function node(id: string, step: string | null, kind: NodeKind = { Agent: { agent_id: 'writer', output_globs: [] } }): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: id, position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs, ui_meta: step === null ? null : { turn_id: step } };
}
const step = (id: string, order: number, extra: Partial<FlowTurnDef> = {}): FlowTurnDef => ({ id, order_index: order, title: id, description: '', ...extra });
const BASE: readonly FlowTurnDef[] = [
  step('research', 1), step('plan', 2, { output_kind: 'Cards' }), step('build', 3, { step_mode: 'per_card_loop' }), step('integrate', 4), step('notes', 5),
];
function load(turns: readonly FlowTurnDef[] = BASE): void {
  const nodes = [node('start', null, { Start: {} }), ...turns.map((t) => node(`a_${t.id}`, t.id))];
  store().loadFlow({ id: 'flow-mixed', name: 'Mixed', description: '', nodes, edges: [], ui_meta: { is_template: false, turns: [...turns] } });
}
const turns = (): FlowTurnDef[] => [...(store().flowUiMeta?.turns ?? [])].sort((a, b) => a.order_index - b.order_index);
const order = (): string => turns().map((t) => t.id).join(' ');
const marksOf = (id: string): [unknown, unknown] => ((t) => [t?.segment, t?.after_cadence])(turns().find((t) => t.id === id));
const mixedCodes = (): string[] => store().validationDiagnostics.filter((d) => MIXED_CODES.has(d.code)).map((d) => `${d.turn_id ?? ''}:${d.code}`);

describe('marking a step before or after the card rounds in the flow editor', () => {
  beforeEach(() => { load(); });

  it.each<[string, FlowStepPatch, string, [unknown, unknown], string[]]>([
    ['research', { segment: 'before' }, 'research plan build integrate notes', ['before', null], []],
    ['notes', { segment: 'before' }, 'notes research plan build integrate', ['before', null], []],
    ['research', { segment: 'after' }, 'plan build integrate notes research', ['after', null], []],
    ['integrate', { segment: 'after', after_cadence: 'each_round' }, 'research plan build notes integrate', ['after', null], []],
    ['notes', { segment: 'after', after_cadence: 'session_end' }, 'research plan build integrate notes', ['after', 'session_end'], []],
    ['build', { segment: 'before' }, 'research plan build integrate notes', ['before', null], ['build:segment_on_card_step']],
  ])('marks %s with %j: the steps stand as %j, in one undo entry', (id, patch, expected, marks, codes) => {
    const before = order();
    const undo = store().undoStack.length;
    store().updateFlowStep(id, patch);
    expect([order(), marksOf(id), mixedCodes()]).toEqual([expected, marks, codes]);
    expect(turns().map((t) => t.order_index)).toEqual([1, 2, 3, 4, 5]);
    expect(store().undoStack).toHaveLength(undo + 1);
    store().undoGraphMutation();
    expect([order(), marksOf(id)]).toEqual([before, [undefined, undefined]]);
  });

  it('moves a step whose cadence changes, clears the cadence when it leaves after, and stores no default twice', () => {
    store().updateFlowStep('integrate', { segment: 'after', after_cadence: 'session_end' });
    store().updateFlowStep('notes', { segment: 'after' });
    expect([order(), mixedCodes()]).toEqual(['research plan build notes integrate', []]);
    // A step switched to session end moves behind every after-each-round step.
    store().updateFlowStep('integrate', { after_cadence: null });
    store().updateFlowStep('notes', { after_cadence: 'session_end' });
    expect([order(), marksOf('integrate'), marksOf('notes'), mixedCodes()]).toEqual(['research plan build integrate notes', ['after', null], ['after', 'session_end'], []]);
    const same = store();
    store().updateFlowStep('integrate', { segment: 'after', after_cadence: 'each_round' });
    expect(store()).toBe(same);
    store().updateFlowStep('notes', { segment: null });
    expect(marksOf('notes')).toEqual([null, null]);
    const unmarked = store();
    store().updateFlowStep('notes', { after_cadence: 'session_end' });
    expect(store()).toBe(unmarked);
  });
});

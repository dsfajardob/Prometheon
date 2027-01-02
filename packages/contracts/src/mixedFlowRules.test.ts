import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { AfterCadence, FlowTurnDef, OutputKind, StepMode, StepSegment, StepSkipCondition } from './bindings';
import { flowHasCardSteps, isCardWorkStep, mixedStepProblems, stepAfterCadence, stepSegment } from './mixedFlowRules';

// `tests/fixtures/mixed-flow-cases.json` is the file the engine's `mixed_flow` tests read too: the
// same codes, severities, sentences and order.

function record(value: unknown): Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) throw new Error(`not an object: ${JSON.stringify(value)}`);
  return Object.fromEntries(Object.entries(value));
}

function list(value: unknown): readonly unknown[] {
  if (!Array.isArray(value)) throw new Error(`not a list: ${JSON.stringify(value)}`);
  return value;
}

const oneOf = <T extends string>(allowed: readonly T[], value: unknown): T | undefined => allowed.find((a) => a === value);
const SEGMENTS: readonly StepSegment[] = ['before', 'main', 'after'];
const CADENCES: readonly AfterCadence[] = ['each_round', 'session_end'];
const KINDS: readonly OutputKind[] = ['Any', 'Text', 'Code', 'Data', 'Verdict', 'Asset', 'Cards'];
const MODES: readonly StepMode[] = ['standard', 'per_card_loop'];
const SKIPS: readonly StepSkipCondition[] = ['input_is_spec', 'user_authored_cards'];

/** A step of the fixture, read field by field; the test fails below when a field is dropped. */
function stepOf(value: unknown): FlowTurnDef {
  const rec = record(value);
  const [segment, cadence] = [oneOf(SEGMENTS, rec['segment']), oneOf(CADENCES, rec['after_cadence'])];
  const [kind, mode, skip] = [oneOf(KINDS, rec['output_kind']), oneOf(MODES, rec['step_mode']), oneOf(SKIPS, rec['skippable_when'])];
  return {
    id: String(rec['id']), order_index: Number(rec['order_index']), title: String(rec['title']), description: String(rec['description']),
    ...(segment !== undefined ? { segment } : {}), ...(cadence !== undefined ? { after_cadence: cadence } : {}),
    ...(kind !== undefined ? { output_kind: kind } : {}), ...(mode !== undefined ? { step_mode: mode } : {}),
    ...(skip !== undefined ? { skippable_when: skip } : {}),
  };
}

const SHARED = record(JSON.parse(
  readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'mixed-flow-cases.json'), 'utf8'),
));
const PARSE = list(SHARED['parse']).map(record).filter((c) => c['ok'] === true);
const PROBLEMS = list(SHARED['problems']).map(record);
const stepsOf = (item: Record<string, unknown>): FlowTurnDef[] => {
  const raw = list(item['turns']);
  const steps = raw.map(stepOf);
  expect(steps).toEqual(raw);
  return steps;
};

describe('steps marked before or after the card rounds (twin of flow_engine::mixed_flow)', () => {
  it.each(PARSE)('reads the effective mark and cadence of parse case %#', (item) => {
    const [step] = stepsOf({ turns: [item['turn']] });
    if (step === undefined) throw new Error('a parse case holds a step');
    expect([stepSegment(step), stepAfterCadence(step)]).toEqual([item['effective_segment'], item['effective_after_cadence']]);
  });

  it.each(PROBLEMS)('finds the problems of $name, in order and with the sentences of the engine', (item) => {
    const steps = stepsOf(item);
    expect(mixedStepProblems(steps)).toEqual(item['problems']);
    expect(mixedStepProblems([...steps].reverse())).toEqual(item['problems']);
  });

  it('covers every code, and tells card steps and card flows apart', () => {
    const codes = new Set(PROBLEMS.flatMap((item) => list(item['problems']).map((p) => record(p)['code'])));
    expect(codes).toEqual(new Set(['segment_without_cards', 'segment_on_card_step', 'segment_before_misplaced', 'segment_after_misplaced', 'segment_skippable', 'after_cadence_without_after']));
    const steps = PROBLEMS.flatMap(stepsOf);
    // The fixture plans its cards in 'plan' and works card by card in 'build', and nowhere else.
    expect(new Set(steps.filter(isCardWorkStep).map((s) => s.id))).toEqual(new Set(['plan', 'build']));
    expect(PROBLEMS.filter((item) => !flowHasCardSteps(stepsOf(item))).map((item) => item['name'])).toEqual(['marks in a flow that plans cards but has no step that works card by card']);
  });

  it('gives a step at most one misplaced problem: "only steps marked after may follow it" wins', () => {
    const shared = PROBLEMS.find((item) => list(item['problems']).some((p) => record(p)['message'] === "Step 'Release notes' is marked after: only steps marked after may follow it."));
    const [plan, notes, build] = stepsOf(shared ?? {});
    if (plan === undefined || notes === undefined || build === undefined) throw new Error('the shared case has plan, notes and build');
    const wrapup: FlowTurnDef = { id: 'wrapup', order_index: 0, title: 'Wrap up', description: '', segment: 'after', after_cadence: 'session_end' };
    const found = mixedStepProblems([plan, wrapup, notes, build].map((s, i) => ({ ...s, order_index: i })));
    expect(found.filter((d) => d.turn_id === 'notes')).toEqual(list(shared?.['problems']));
  });
});

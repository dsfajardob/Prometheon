/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { FlowEdge, FlowNode, FlowTurnDef, NodeKind } from './bindings';
import {
  RESERVED_STEP_IDS, stepIdProblem, stepLastNodes, stepNameError, stepNameProblem, stepNameRefusal, stepWaitsForMe,
} from './stepRules';
import type { StepNameProblem } from './stepRules';

// The tables of `crates/flow-engine/src/custom_turns.rs` tests. The name cases are one file that
// the Rust test reads too, `tests/fixtures/step-name-cases.json`: it pins both sides and the sentences.

interface NameCase {
  readonly name: string;
  readonly problem: StepNameProblem | null;
  readonly error: string | null;
}

function nameCase(item: unknown): NameCase {
  if (typeof item !== 'object' || item === null || !('name' in item) || !('problem' in item) || !('error' in item)) {
    throw new Error(`not a name case: ${JSON.stringify(item)}`);
  }
  const { name, problem, error } = item;
  if (typeof name !== 'string' || (error !== null && typeof error !== 'string')) throw new Error(`bad case ${JSON.stringify(item)}`);
  if (problem === null || problem === 'empty' || problem === 'too_long') {
    return { name, problem: problem === null ? null : { kind: problem }, error };
  }
  if (typeof problem === 'object' && 'character' in problem && typeof problem.character === 'string') {
    return { name, problem: { kind: 'character', character: problem.character }, error };
  }
  throw new Error(`unknown problem in ${JSON.stringify(item)}`);
}

const parsedCases: unknown = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'step-name-cases.json'), 'utf8'));
const NAME_CASES: readonly NameCase[] = (Array.isArray(parsedCases) ? parsedCases : []).map(nameCase);

const node = (id: string, kind: NodeKind, step = 's'): FlowNode => ({
  id, label: id, position: { x: 0, y: 0 }, kind, inputs: [], outputs: [], ui_meta: { turn_id: step },
});
const agent = (id: string, step = 's'): FlowNode => node(id, { Agent: { agent_id: 'writer', output_globs: [] } }, step);
const router = (id: string): FlowNode => node(id, { Router: { routes: [] } });
const edge = (from: string, to: string, kind: FlowEdge['kind'] = 'Forward'): FlowEdge => ({
  id: `${from}>${to}`, source_node: from, source_port: 'out', target_node: to, target_port: 'in', kind,
});

describe('step name rule (twin of step_name_problem and step_name_error)', () => {
  it('reads the shared cases', () => {
    expect(NAME_CASES.length).toBeGreaterThan(30);
  });

  it.each(NAME_CASES)('gives %j its problem and its sentence', ({ name, problem, error }) => {
    expect(stepNameProblem(name)).toEqual(problem);
    expect(stepNameError(name)).toBe(error);
  });

  it('refuses a lone surrogate, which a Rust string cannot hold', () => {
    expect(stepNameProblem('a\uD83Db')).toEqual({ kind: 'character', character: '\uD83D' });
  });

  it('refuses where a person writes a name another step has, in any letter case', () => {
    expect(stepNameRefusal(' report ', ['Research', 'Report'])).toBe("Two steps are named 'report'");
    expect(stepNameRefusal('A & B', ['a & b'])).toBe("A step name uses letters, digits, spaces, _ and - only, not '&'");
    expect(stepNameRefusal('Review', ['Research', 'Report'])).toBeNull();
  });
});

describe('step id rule (twin of step_id_problem)', () => {
  it.each(['turn_1', 't', 'ending', 'inputs', 'turn_1_spec', 'élan'])('keeps %j', (id) => {
    expect(stepIdProblem(id)).toBeNull();
  });
  it.each(['', '1turn', '_turn', '-a'])('needs a leading letter: %j', (id) => {
    expect(stepIdProblem(id)).toBe('no_leading_letter');
  });
  const anyCase = RESERVED_STEP_IDS.flatMap((id) => [id, id.toUpperCase(), `${id.charAt(0).toUpperCase()}${id.slice(1)}`]);
  it.each(anyCase)('keeps %j for the protocol', (id) => {
    expect(stepIdProblem(id)).toBe('reserved');
  });
  it('holds the seven reserved names', () => {
    expect(RESERVED_STEP_IDS).toEqual(['input', 'round', 'previous', 'given', 'none', 'end', 'next_round']);
  });
});

describe('the nodes a step ends in (twin of step_last_nodes)', () => {
  const last = (nodes: FlowNode[], edges: FlowEdge[], off: readonly string[] = []): string[] =>
    stepLastNodes({ nodes, edges }, 's', (n) => off.includes(n.id)).map((n) => n.id);

  it('finds none in an empty step or one with only a router', () => {
    expect(last([], [])).toEqual([]);
    expect(last([router('r')], [])).toEqual([]);
  });

  it('ends a loop of writer and reviewer in the reviewer, whatever router follows', () => {
    const nodes = [agent('dev'), agent('qa'), router('r')];
    const edges = [edge('dev', 'qa'), edge('qa', 'dev', 'LoopBack'), edge('qa', 'r')];
    expect(last(nodes, edges)).toEqual(['qa']);
    expect(last(nodes, edges, ['qa'])).toEqual(['dev']);
    expect(last(nodes, edges, ['dev', 'qa'])).toEqual([]);
  });

  it('ends a step whose reviewer hands to the next round in that reviewer', () => {
    const next = (from: string, to: string): FlowEdge => ({ ...edge(from, to), interaction: 'NextRound' });
    expect(last([agent('dev'), agent('qa')], [edge('dev', 'qa'), next('qa', 'dev'), next('qa', 'qa')])).toEqual(['qa']);
  });

  it('ends two branches after a router in both, and never in a node of another step', () => {
    const nodes = [agent('a'), router('r'), agent('b'), agent('c'), agent('x', 'other')];
    expect(last(nodes, [edge('a', 'r'), edge('r', 'b'), edge('r', 'c'), edge('c', 'x')])).toEqual(['b', 'c']);
  });

  it('ends a step in a flow step after an agent, as a node that returns a value', () => {
    const sub = node('f', { SubFlow: { flow_id: 'child', output_kind: 'Text' } });
    expect(last([agent('a'), sub], [edge('a', 'f')])).toEqual(['f']);
  });
});

describe('Wait for me (twin of FlowTurnDef::waits_for_me)', () => {
  it.each<[Pick<FlowTurnDef, 'wait_for_me' | 'gate'>, boolean]>([
    [{}, false],
    [{ wait_for_me: true }, true],
    [{ wait_for_me: false }, false],
    [{ gate: { kind: 'pre_turn_wait_for_me' } }, true],
    [{ gate: { kind: 'approve_output' } }, false],
    [{ wait_for_me: true, gate: { kind: 'approve_output' } }, true],
  ])('%j waits: %s', (step, waits) => {
    expect(stepWaitsForMe(step)).toBe(waits);
  });
});

import { describe, expect, it } from 'vitest';
import type { FlowEdge, FlowNode, FlowTurnDef, NodeKind } from './bindings';
import {
  RESERVED_STEP_IDS, STEP_NAME_MAX_CHARS, stepIdProblem, stepLastNodes, stepNameError, stepNameProblem,
  stepNameRefusal, stepWaitsForMe,
} from './stepRules';
import type { StepNameProblem } from './stepRules';

// The tables of `crates/flow-engine/src/custom_turns.rs` tests, plus the places where JavaScript
// strings and Rust strings count or trim differently.

const node = (id: string, kind: NodeKind, step = 's'): FlowNode => ({
  id, label: id, position: { x: 0, y: 0 }, kind, inputs: [], outputs: [], ui_meta: { turn_id: step },
});
const agent = (id: string, step = 's'): FlowNode => node(id, { Agent: { agent_id: 'writer', output_globs: [] } }, step);
const router = (id: string): FlowNode => node(id, { Router: { routes: [] } });
const edge = (from: string, to: string, kind: FlowEdge['kind'] = 'Forward'): FlowEdge => ({
  id: `${from}>${to}`, source_node: from, source_port: 'out', target_node: to, target_port: 'in', kind,
});

describe('step name rule (twin of step_name_problem and step_name_error)', () => {
  const longest = 'é'.repeat(STEP_NAME_MAX_CHARS);
  it.each(['A', 'Ingest market_2 - día', '  2 Plan  ', longest, '٣ Plan', 'Plan\u0085'])('keeps %j', (name) => {
    expect(stepNameProblem(name)).toBeNull();
    expect(stepNameError(name)).toBeNull();
  });

  it.each<[string, StepNameProblem, string]>([
    ['', { kind: 'empty' }, 'A step needs a name'],
    ['   ', { kind: 'empty' }, 'A step needs a name'],
    [`${longest}x`, { kind: 'too_long' }, 'A step name has at most 40 characters'],
    ['x'.repeat(41), { kind: 'too_long' }, 'A step name has at most 40 characters'],
    ['Implement & Verify', { kind: 'character', character: '&' }, "A step name uses letters, digits, spaces, _ and - only, not '&'"],
    ['spec.md', { kind: 'character', character: '.' }, "A step name uses letters, digits, spaces, _ and - only, not '.'"],
    ['a/b', { kind: 'character', character: '/' }, "A step name uses letters, digits, spaces, _ and - only, not '/'"],
    // Code points, as Rust counts: 39 letters and one emoji are 40 (41 UTF-16 units), so the emoji is the problem.
    [`${'a'.repeat(39)}😀`, { kind: 'character', character: '😀' }, "A step name uses letters, digits, spaces, _ and - only, not '😀'"],
    // A combining mark is a code point of its own and no letter (Rust's is_alphanumeric says the same).
    ['Cafe\u0301', { kind: 'character', character: '\u0301' }, "A step name uses letters, digits, spaces, _ and - only, not '\u0301'"],
    // Rust's trim keeps U+FEFF (JavaScript's would strip it).
    ['\uFEFFPlan', { kind: 'character', character: '\uFEFF' }, "A step name uses letters, digits, spaces, _ and - only, not '\uFEFF'"],
  ])('refuses %j', (name, problem, sentence) => {
    expect(stepNameProblem(name)).toEqual(problem);
    expect(stepNameError(name)).toBe(sentence);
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

  it('ends two branches after a router in both, and never in a node of another step', () => {
    const nodes = [agent('a'), router('r'), agent('b'), agent('c'), agent('x', 'other')];
    expect(last(nodes, [edge('a', 'r'), edge('r', 'b'), edge('r', 'c'), edge('c', 'x')])).toEqual(['b', 'c']);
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

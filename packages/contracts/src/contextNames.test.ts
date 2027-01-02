import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { AgentProfile, ContextNodeValue, DataFieldDef, FlowContextSnapshot, FlowGraph, FlowNode, NodeKind, OutputContract, OutputKind, Value } from './bindings';
import { ALL_DATA_FIELD_TYPES } from './agentProfileRules';
import {
  CONTEXT_NAME_MAX_CHARS,
  checkContextRef,
  checkContextRefWithTakes,
  contextRefProblemText,
  contextRefText,
  nodeContracts,
  parseContextRef,
  resolveContextRef,
} from './contextNames';

// `tests/fixtures/context-name-cases.json` is one file that the engine's test of
// `flow_engine::flow_context` reads too: the same names, the same answers, the same sentences.

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function record(value: unknown): Record<string, unknown> {
  if (!isRecord(value)) throw new Error(`not an object: ${JSON.stringify(value)}`);
  return value;
}

function list(value: unknown): readonly unknown[] {
  if (!Array.isArray(value)) throw new Error(`not a list: ${JSON.stringify(value)}`);
  return value;
}

function text(value: unknown): string {
  if (typeof value !== 'string') throw new Error(`not text: ${JSON.stringify(value)}`);
  return value;
}

function fieldDef(value: unknown): DataFieldDef {
  const item = record(value);
  const fieldType = ALL_DATA_FIELD_TYPES.find((known) => known === item['field_type']);
  if (fieldType === undefined) throw new Error(`unknown type in ${JSON.stringify(item)}`);
  const { required, description } = item;
  return {
    name: text(item['name']),
    field_type: fieldType,
    ...(typeof required === 'boolean' ? { required } : {}),
    ...(typeof description === 'string' ? { description } : {}),
  };
}

/** A contract of the fixture, by its kind: the kinds the fixture holds. */
function contract(value: unknown): OutputContract {
  const item = record(value);
  switch (item['kind']) {
    case 'verdict':
      return { kind: 'verdict' };
    case 'code':
      return { kind: 'code', check_command: null };
    case 'text':
      return { kind: 'text', expected_files: list(item['expected_files']).map(text) };
    case 'data':
      return { kind: 'data', json_schema: null, ...(item['fields'] !== undefined ? { fields: list(item['fields']).map(fieldDef) } : {}) };
    default:
      throw new Error(`no such contract in the fixture: ${JSON.stringify(item)}`);
  }
}

const SHARED = record(JSON.parse(
  readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'context-name-cases.json'), 'utf8'),
));
const CONTRACTS = new Map(Object.entries(record(SHARED['contracts'])).map(([id, item]) => [id, contract(item)]));
const GIVEN = record(SHARED['given']);
const TAKES = list(GIVEN['takes']).map(fieldDef);
const PARSE = [...list(SHARED['parse']), ...list(GIVEN['parse'])].map(record);
const CHECK = [...list(SHARED['check']), ...list(GIVEN['check'])].map(record);
const RESOLVE = [...list(SHARED['resolve']), ...list(GIVEN['resolve'])].map(record);

/** A JSON value of the fixture as a `Value`: the fixture holds only JSON. */
function json(value: unknown): Value {
  if (value === null || typeof value === 'boolean' || typeof value === 'number' || typeof value === 'string') return value;
  if (Array.isArray(value)) return value.map(json);
  return Object.fromEntries(Object.entries(record(value)).map(([key, item]) => [key, json(item)]));
}

function nodeValue(value: unknown): ContextNodeValue {
  const item = record(value);
  switch (item['kind']) {
    case 'data':
      return { kind: 'data', fields: Object.fromEntries(Object.entries(record(item['fields'])).map(([key, v]) => [key, json(v)])) };
    case 'verdict':
      return { kind: 'verdict', passed: item['passed'] === true, findings: list(item['findings']).map(text) };
    case 'text':
      return { kind: 'text', text: text(item['text']) };
    case 'changes': {
      const said = item['text'];
      return {
        kind: 'changes',
        summary: text(item['summary']),
        files: list(item['files']).map(text),
        lines: Number(item['lines']),
        commit: text(item['commit']),
        ...(typeof said === 'string' ? { text: said } : {}),
      };
    }
    default:
      throw new Error(`no such value in the fixture: ${JSON.stringify(item)}`);
  }
}

const nodeValues = (value: unknown): Record<string, ContextNodeValue> =>
  Object.fromEntries(Object.entries(record(value)).map(([id, item]) => [id, nodeValue(item)]));
const RAW_SNAPSHOT = record(SHARED['snapshot']);
const SNAPSHOT: FlowContextSnapshot = {
  input: text(RAW_SNAPSHOT['input']),
  round: Number(RAW_SNAPSHOT['round']),
  nodes: nodeValues(RAW_SNAPSHOT['nodes']),
  previous: nodeValues(RAW_SNAPSHOT['previous']),
  given: Object.fromEntries(Object.entries(record(GIVEN['values'])).map(([name, v]) => [name, text(v)])),
};

describe('names of the flow context (twin of flow_engine::flow_context)', () => {
  it('keeps the limit of the shared cases', () => {
    expect(SHARED['name_max_chars']).toBe(CONTEXT_NAME_MAX_CHARS);
    expect([PARSE.length, CONTRACTS.size, CHECK.length, RESOLVE.length, TAKES.length]).toEqual([28, 5, 25, 21, 1]);
  });

  it.each(PARSE)('reads $text', (item) => {
    const source = text(item['text']);
    const parsed = parseContextRef(source);
    if (item['ref'] !== undefined) {
      expect(parsed).toEqual({ ok: true, ref: item['ref'] });
      if (parsed.ok) expect(contextRefText(parsed.ref)).toBe(source);
    } else {
      expect(parsed).toEqual({ ok: false, problem: item['problem'] });
      if (!parsed.ok) expect(contextRefProblemText(parsed.problem, source)).toBe(item['error']);
    }
  });

  it.each(CHECK)('checks $text', (item) => {
    const source = text(item['text']);
    const parsed = parseContextRef(source);
    if (!parsed.ok) throw new Error(`not a name: ${source}`);
    const checked = checkContextRefWithTakes(parsed.ref, CONTRACTS, TAKES);
    const { check, problem } = item;
    expect(checked).toEqual(problem === undefined ? { check } : { check, problem });
    if (checked.check === 'refused') expect(contextRefProblemText(checked.problem, source)).toBe(item['error']);
  });

  it('leaves a value the flow takes to the caller in the check without takes', () => {
    const parsed = parseContextRef('given.size');
    if (!parsed.ok) throw new Error('not a name');
    expect(checkContextRef(parsed.ref, CONTRACTS)).toEqual({ check: 'unchecked' });
  });

  it.each(RESOLVE)('resolves $text', (item) => {
    const parsed = parseContextRef(text(item['text']));
    if (!parsed.ok) throw new Error(`not a name: ${String(item['text'])}`);
    expect(resolveContextRef(parsed.ref, SNAPSHOT)).toEqual(item['value']);
  });

  it('quotes at most a name of the longest length in a sentence', () => {
    expect(contextRefProblemText({ code: 'no_part' }, 'n'.repeat(500))).toBe(`'${'n'.repeat(CONTEXT_NAME_MAX_CHARS)}' needs a part after a dot: a field, text, verdict or findings`);
  });

  it('says what each enabled agent, code node and flow step returns', () => {
    const fields: DataFieldDef[] = [{ name: 'total_eur', field_type: 'number' }];
    const node = (id: string, kind: NodeKind, step = 'one'): FlowNode => ({ id, label: id, position: { x: 0, y: 0 }, kind, inputs: [], outputs: [], ui_meta: { turn_id: step } });
    const agent = (id: string, agentId: string, step = 'one', asked?: OutputKind): FlowNode =>
      node(id, { Agent: { agent_id: agentId, output_globs: [], ...(asked !== undefined ? { required_output: asked } : {}) } }, step);
    const graph: Pick<FlowGraph, 'nodes' | 'ui_meta'> = {
      nodes: [
        agent('pricer', 'agt_pricer'),
        agent('asked', 'agt_pricer', 'one', 'Verdict'),
        agent('same', 'agt_pricer', 'one', 'Data'),
        agent('free', 'agt_any', 'two'),
        agent('ghost', 'agt_missing'),
        agent('off', 'agt_pricer'),
        node('calc', { Code: { language: 'Python', script: 'print(1)', output_kind: 'Data', data_fields: fields } }),
        node('note', { Code: { language: 'Python', script: 'print(1)', output_kind: 'Text', data_fields: fields } }),
        node('start', { Start: {} }),
        node('art', { SubFlow: { flow_id: 'flw_art', output_kind: 'Text' } }),
      ],
      ui_meta: {
        is_template: false,
        turns: [{ id: 'one', order_index: 1, title: 'One', description: '' }, { id: 'two', order_index: 2, title: 'Two', description: '', output_kind: 'Data' }],
      },
    };
    const agents = new Map<string, Pick<AgentProfile, 'output_contract'>>([
      ['agt_pricer', { output_contract: { kind: 'data', fields } }],
      ['agt_any', { output_contract: { kind: 'any' } }],
    ]);
    expect(Object.fromEntries(nodeContracts(graph, agents, (n) => n.id === 'off'))).toEqual({
      pricer: { kind: 'data', fields },
      asked: { kind: 'verdict' },
      same: { kind: 'data', fields },
      free: { kind: 'data', json_schema: null },
      ghost: { kind: 'any' },
      calc: { kind: 'data', fields },
      note: { kind: 'text', expected_files: [] },
      art: { kind: 'data', json_schema: null },
    });
  });
});

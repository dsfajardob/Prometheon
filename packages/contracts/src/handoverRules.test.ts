import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { DataFieldDef, FlowContextSnapshot, FlowGraph, FlowInterfaceDef, FlowNode, NodeKind, OutputKind, SubFlowGiven } from './bindings';
import { ALL_DATA_FIELD_TYPES } from './agentProfileRules';
import { checkContextRef, parseContextRef } from './contextNames';
import {
  buildDefaultSubflowInput, CARD_FLOW_RETURNS, checkInterfaceBreakage, collectFlowUsages, FLOW_RETURNS_MAX, HANDOVER_ASSETS_MAX,
  HANDOVER_DELIVERIES_MAX, HANDOVER_NOTE_MAX_CHARS, HANDOVER_NOTE_TEXT_MAX_CHARS, HANDOVER_OPEN_ITEMS_MAX, HANDOVERS_PAGE_MAX,
  previewSubflowInput, renderSubflowInputTemplate, RESERVED_HANDOVER_FIELDS, returnKindOk, SUBFLOW_INPUT_MAX_CHARS, subflowContract,
  validateFlowInterface,
} from './handoverRules';
import { ALL_OUTPUT_KINDS } from './projectsAgents';
import { validateSubflowTree } from './subflowRules';
import type { SubflowRulesFlow } from './subflowRules';

// `tests/fixtures/handover-cases.json` is the file the engine's `flow_engine::handover` tests read
// too; its `about` says how a case is read. The briefs mirror the engine's own test of them.

const record = (value: unknown): Record<string, unknown> => {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) throw new Error(`not an object: ${JSON.stringify(value)}`);
  return Object.fromEntries(Object.entries(value));
};
const list = (value: unknown): readonly unknown[] => (Array.isArray(value) ? value : []);
const text = (value: unknown): string => {
  if (typeof value !== 'string') throw new Error(`not text: ${JSON.stringify(value)}`);
  return value;
};
const oneOf = <T,>(all: readonly T[], value: unknown): T => {
  const found = all.find((known) => known === value);
  if (found === undefined) throw new Error(`unknown: ${JSON.stringify(value)}`);
  return found;
};

const fieldDef = (value: unknown): DataFieldDef => {
  const item = record(value);
  const { required } = item;
  return { name: text(item['name']), field_type: oneOf(ALL_DATA_FIELD_TYPES, item['field_type']), ...(typeof required === 'boolean' ? { required } : {}) };
};
const iface = (value: unknown): FlowInterfaceDef => {
  const item = record(value);
  return {
    takes: list(item['takes']).map(fieldDef),
    returns: list(item['returns']).map(record).map((r) => ({ name: text(r['name']), source: text(r['source']), field_type: oneOf(ALL_DATA_FIELD_TYPES, r['field_type']) })),
  };
};
const given = (value: unknown): SubFlowGiven => {
  const item = record(value);
  const from = record(item['value']);
  return { name: text(item['name']), value: from['from'] === 'text' ? { from: 'text', text: text(from['text']) } : { from: 'context', source: text(from['source']) } };
};

const SHARED = record(JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'handover-cases.json'), 'utf8')));
const DEFAULTS = record(SHARED['defaults']);

/** A flow of the shared cases: defaults, then its id and name, then its own fields. */
function flowOf(id: string, own: unknown): SubflowRulesFlow {
  const raw: Record<string, unknown> = { ...record(DEFAULTS['flow']), flow_id: id, name: id, ...record(own) };
  return {
    flow_id: text(raw['flow_id']), name: text(raw['name']), agents: [],
    turns: list(raw['turns']).map((t) => ({ ...record(DEFAULTS['step']), ...record(t) })).map((t) => ({
      id: text(t['id']), order_index: Number(t['order_index']), ...(t['step_mode'] === 'per_card_loop' ? { step_mode: 'per_card_loop' as const } : {}),
    })),
    subflow_nodes: list(raw['subflow_nodes']).map((n) => ({ ...record(DEFAULTS['node']), ...record(n) })).map((n) => ({
      node_id: text(n['node_id']), label: text(n['label']), flow_id: text(n['flow_id']), output_kind: oneOf(ALL_OUTPUT_KINDS, n['output_kind']),
      ...(typeof n['turn_id'] === 'string' ? { turn_id: n['turn_id'] } : {}),
      ...(typeof n['pinned_version'] === 'number' ? { pinned_version: n['pinned_version'] } : {}),
      ...(n['given_bindings'] !== undefined ? { given_bindings: list(n['given_bindings']).map(given) } : {}),
    })),
    ...(raw['interface'] !== undefined ? { interface: iface(raw['interface']) } : {}),
  };
}

describe('team handover rules (twin of flow_engine::handover)', () => {
  it('keeps the bounds of the shared cases', () => {
    expect({
      flow_returns_max: FLOW_RETURNS_MAX, handover_assets_max: HANDOVER_ASSETS_MAX, handover_deliveries_max: HANDOVER_DELIVERIES_MAX,
      handover_open_items_max: HANDOVER_OPEN_ITEMS_MAX, handover_note_max_chars: HANDOVER_NOTE_MAX_CHARS, handover_note_text_max_chars: HANDOVER_NOTE_TEXT_MAX_CHARS,
      subflow_input_max_chars: SUBFLOW_INPUT_MAX_CHARS, handovers_page_max: HANDOVERS_PAGE_MAX, reserved_handover_fields: RESERVED_HANDOVER_FIELDS,
    }).toEqual(SHARED['limits']);
  });

  it.each(list(SHARED['interface_cases']).map(record))('checks a flow interface: $about', (item) => {
    const codes = new Set(validateFlowInterface(iface(item['interface']), new Map()).map((p) => p.code));
    expect(codes).toEqual(new Set(list(item['codes'])));
  });

  it('refuses more returns than the bound first', () => {
    const many = Array.from({ length: FLOW_RETURNS_MAX + 1 }, (_, i) => ({ name: `r${String(i)}`, source: 'input', field_type: 'text' as const }));
    expect(validateFlowInterface({ returns: many }, new Map()).map((p) => p.code)).toEqual(['flow_returns_too_many']);
  });

  it.each(list(SHARED['breakage_cases']).map(record))('finds every use a changed interface breaks: $about', (item) => {
    const flows = Object.entries(record(item['flows'])).map(([id, own]) => flowOf(id, own));
    const target = flows.find((f) => f.flow_id === item['target']);
    if (target === undefined) throw new Error('no target');
    const [usages, broken] = [collectFlowUsages(target.flow_id, flows), checkInterfaceBreakage(target, flows)];
    expect(usages).toHaveLength(list(item['usages']).length);
    expect(usages).toEqual(expect.arrayContaining([...list(item['usages'])]));
    expect(broken).toHaveLength(list(item['breakages']).length);
    expect(broken).toEqual(expect.arrayContaining([...list(item['breakages'])]));
    // A step not pinned to a version runs the flow as it is: its tree says the same.
    for (const flow of flows.filter((f) => usages.some((u) => u.flow_id === f.flow_id && u.pinned_version == null))) {
      const tree = validateSubflowTree(flow, (id) => flows.find((f) => f.flow_id === id));
      expect(new Set(tree.map((d) => d.code))).toEqual(new Set(broken.map((b) => b.code)));
    }
  });

  it('gives a flow step what its flow returns and four fields more, and what kinds it may return as', () => {
    const declared = flowOf('flw_art', { interface: { returns: [{ name: 'picture', source: 'input', field_type: 'text' }] } });
    const card = flowOf('flw_game', { turns: [{ id: 't1', step_mode: 'per_card_loop' }] });
    const names = (flow: SubflowRulesFlow | undefined): string[] | undefined => {
      const contract = subflowContract(flow);
      return contract.kind === 'data' ? contract.fields?.map((f) => f.name) : [];
    };
    expect(names(declared)).toEqual(['picture', ...RESERVED_HANDOVER_FIELDS]);
    expect(names(card)).toEqual([...CARD_FLOW_RETURNS, ...RESERVED_HANDOVER_FIELDS]);
    expect([names(flowOf('flw_x', {})), names(undefined)]).toEqual([undefined, undefined]);
    const contracts = new Map([['s1', subflowContract(declared)]]);
    const checks = ['s1.picture', 's1.session', 's1.colours'].map((t) => {
      const parsed = parseContextRef(t);
      return parsed.ok ? checkContextRef(parsed.ref, contracts).check : 'unread';
    });
    expect(checks).toEqual(['known', 'known', 'refused']);
    const returning = (name: string): SubflowRulesFlow => flowOf(`flw_${name}`, { interface: { returns: [{ name, source: 'input', field_type: 'list' }] } });
    // A flow whose last step makes assets fills a place for code, as the engine's rule says.
    const lastStep = (id: string, kind: OutputKind): SubflowRulesFlow => ({ ...flowOf(id, {}), turns: [{ id: 't1', order_index: 1, output_kind: kind }] });
    const [assets, said] = [lastStep('flw_a', 'Asset'), lastStep('flw_t', 'Text')];
    const table: Array<readonly [SubflowRulesFlow, OutputKind, boolean]> = [
      [card, 'Data', true], [card, 'Code', true], [card, 'Verdict', false], [card, 'Cards', false],
      [returning('cards'), 'Cards', true], [returning('notes'), 'Data', true], [returning('notes'), 'Cards', false], [returning('notes'), 'Any', true],
      [assets, 'Code', true], [assets, 'Asset', true], [assets, 'Text', false], [said, 'Code', false],
    ];
    expect(table.map(([flow, kind]) => returnKindOk(flow, kind))).toEqual(table.map(([, , ok]) => ok));
  });

  it('fills a brief the way the engine does: fenced, bounded and the same each time', () => {
    const context: FlowContextSnapshot = {
      input: 'Draw a fox', round: 1, previous: {}, given: { way: 'with ink' },
      nodes: {
        writer: { kind: 'text', text: 'a ```tricky``` text' },
        art: { kind: 'data', fields: { handover: 'Art completed.' } },
        off: { kind: 'data', fields: { handover: 'Not this one.' } },
      },
    };
    const template = 'Brief: {input} in round {round}.\nUse {writer.text}\n{given.way}{ghost.text} {not a name} {{input}}';
    const want = 'Brief: Draw a fox in round 1.\nUse \n````\na ```tricky``` text\n````\n\n```\nwith ink\n```\n {not a name} {Draw a fox}';
    expect(renderSubflowInputTemplate(template, context)).toBe(want);
    const huge: FlowContextSnapshot = { ...context, nodes: { writer: { kind: 'text', text: 'é'.repeat(SUBFLOW_INPUT_MAX_CHARS) } } };
    expect(Array.from(renderSubflowInputTemplate('{writer.text}'.repeat(9), huge))).toHaveLength(SUBFLOW_INPUT_MAX_CHARS);

    const node = (id: string, turn: string, kind: NodeKind, label = id): FlowNode => ({ id, label, position: { x: 0, y: 0 }, kind, inputs: [], outputs: [], ui_meta: { turn_id: turn } });
    const flowStep = (id: string, turn: string, label = id, input_template?: string): FlowNode =>
      node(id, turn, { SubFlow: { flow_id: 'flw_art', output_kind: 'Any', ...(input_template !== undefined ? { input_template } : {}) } }, label);
    const off: FlowNode = { ...flowStep('off', 't1'), ui_meta: { turn_id: 't1', enabled: false } };
    const graph: Pick<FlowGraph, 'nodes' | 'ui_meta'> = {
      nodes: [flowStep('art', 't1', 'Art'), off, node('writer', 't1', { Agent: { agent_id: 'agt_x', output_globs: [] } }), flowStep('print', 't2'), flowStep('late', 't3'), flowStep('own', 't2', 'Own', 'Use {given.way}')],
      ui_meta: { is_template: false, turns: [1, 2, 3].map((n) => ({ id: `t${String(n)}`, order_index: n, title: `t${String(n)}`, description: '' })) },
    };
    const disabled = (n: FlowNode): boolean => n.ui_meta?.enabled === false;
    const briefs = ['print', 'art', 'late'].map((id) => buildDefaultSubflowInput(graph, id, context, disabled));
    expect(briefs).toEqual(['Draw a fox\n\nFrom Art:\n```\nArt completed.\n```\n', 'Draw a fox', 'Draw a fox']);
    expect(['print', 'own'].map((id) => previewSubflowInput(graph, id, context, disabled))).toEqual([briefs[0], 'Use \n```\nwith ink\n```\n']);
  });
});

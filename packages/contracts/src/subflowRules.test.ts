import { describe, expect, it } from 'vitest';
import type { FlowId, FlowNode, SubFlowGiven } from './bindings';
import {
  collectNestedFlowPreview, MAX_GIVEN_BINDINGS, SUBFLOW_GIVEN_VALUE_MAX_BYTES, SUBFLOW_INPUT_TEMPLATE_MAX_CHARS, subflowNodeProblems,
  validateSubflowTree,
} from './subflowRules';
import type { SubflowRulesFlow } from './subflowRules';

// The engine's own tests of `flow_engine::subflow_validation` beside the shared cases, which
// `packages/domain/src/validation.test.ts` reads; and the launch's list of the flows inside.

type Step = readonly [node: string, flow: string, pinned?: number | null, enabled?: boolean];

const flow = (flowId: FlowId, steps: readonly Step[], name = ''): SubflowRulesFlow => ({
  flow_id: flowId, name, turns: [], agents: [],
  subflow_nodes: steps.map(([node_id, flow_id, pinned, enabled]) => ({
    node_id, label: '', flow_id, output_kind: 'Any', ...(pinned != null ? { pinned_version: pinned } : {}), ...(enabled === false ? { enabled } : {}),
  })),
});
const loader = (flows: readonly SubflowRulesFlow[], pinned: Readonly<Record<string, number>> = {}) =>
  (id: FlowId, version: number | null): SubflowRulesFlow | undefined =>
    flows.find((f) => f.flow_id === id && (pinned[id] ?? null) === version);

describe('flow step rules (twin of subflow_validation)', () => {
  it('bounds the text and the values a flow step hands its flow, in characters and in bytes', () => {
    const values = (n: number): SubFlowGiven[] => Array.from({ length: n }, (_, i) => ({ name: `v${String(i)}`, value: { from: 'text', text: 'x' } }));
    const text = (name: string, length: number, character = 'x'): SubFlowGiven[] => [{ name, value: { from: 'text', text: character.repeat(length) } }];
    const step = (id: string, template: string, given: SubFlowGiven[], enabled = true): FlowNode => ({
      id, label: id, position: { x: 0, y: 0 }, inputs: [], outputs: [],
      kind: { SubFlow: { flow_id: 'flw_b', output_kind: 'Any', input_template: template, given_bindings: given } },
      ui_meta: { turn_id: 't1', ...(enabled ? {} : { enabled: false }) },
    });
    const over = 'x'.repeat(SUBFLOW_INPUT_TEMPLATE_MAX_CHARS + 1);
    const nodes = [
      step('s1', '', values(MAX_GIVEN_BINDINGS + 1)),
      step('s2', over, text('big', SUBFLOW_GIVEN_VALUE_MAX_BYTES + 1)),
      step('s3', over, text('big', SUBFLOW_GIVEN_VALUE_MAX_BYTES + 1), false),
      step('s4', '✓'.repeat(SUBFLOW_INPUT_TEMPLATE_MAX_CHARS), values(MAX_GIVEN_BINDINGS)),
      // Two bytes each: fewer characters than the bound, more bytes.
      step('s5', '', text('wide', SUBFLOW_GIVEN_VALUE_MAX_BYTES / 2 + 1, 'é')),
    ];
    const found = subflowNodeProblems({ nodes }, new Map(), (node) => node.ui_meta?.enabled === false);
    expect(found.map((d) => [d.code, d.node_id, d.turn_id, d.message])).toEqual([
      ['subflow_given_invalid', 's1', 't1', "'s1' hands 33 values to its flow; at most 32 are allowed."],
      ['subflow_input_too_long', 's2', 't1', "The text 's2' hands its flow is longer than 8000 characters."],
      ['subflow_given_invalid', 's2', 't1', "'s2' hands 'big' a text longer than 16384 bytes."],
      ['subflow_given_invalid', 's5', 't1', "'s5' hands 'wide' a text longer than 16384 bytes."],
    ]);
  });

  it('reads each flow of a tree once however many steps run it', () => {
    const steps = (to: string): Step[] => Array.from({ length: 40 }, (_, i) => [`s${String(i)}`, to]);
    const top = flow('flw_a', steps('flw_b'));
    const load = loader([top, flow('flw_b', steps('flw_c')), flow('flw_c', steps('flw_d')), flow('flw_d', [])]);
    let asked = 0;
    const found = validateSubflowTree(top, (id, version) => { asked += 1; return load(id, version); });
    expect(found).toEqual([]);
    // 40 steps in each of three flows, each flow below read once: not 40 + 40² + 40³.
    expect(asked).toBe(120);
  });
});

describe('collectNestedFlowPreview', () => {
  it('lists each flow inside after the step that runs it, opens a flow once and stops at the depth limit', () => {
    const top = flow('flw_top', [['s1', 'flw_a', 2], ['s2', 'flw_c'], ['s3', 'flw_x'], ['s9', 'flw_b', null, false]]);
    const flows = [
      flow('flw_a', [['s4', 'flw_c']], 'Art'),
      flow('flw_c', [['s5', 'flw_a', 2], ['s6', 'flw_d']], ' Polish '),
      flow('flw_d', [['s7', 'flw_e']]),
      flow('flw_e', []),
    ];
    const rows = collectNestedFlowPreview(top, loader(flows, { flw_a: 2 }));
    expect(rows.map((r) => [r.depth, r.node_id, r.step_label, r.flow_id, r.pinned_version, r.flow_name])).toEqual([
      [1, 's1', 's1', 'flw_a', 2, 'Art'],
      [2, 's4', 's4', 'flw_c', null, 'Polish'],
      [3, 's5', 's5', 'flw_a', 2, 'Art'],
      [3, 's6', 's6', 'flw_d', null, 'flw_d'],
      [1, 's2', 's2', 'flw_c', null, 'Polish'],
      [1, 's3', 's3', 'flw_x', null, null],
    ]);
  });
});

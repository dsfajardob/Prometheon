import { afterEach, describe, expect, it } from 'vitest';
import { flowInterfaceFindingText, subflowNodeFindingText, subflowTreeFindingText } from '@prometheon/contracts';
import type { FlowInterfaceFinding, SubflowNodeFinding, SubflowTreeFinding } from '@prometheon/contracts';
import { setLocale } from '@prometheon/ui';
import { formatFlowInterfaceFinding, formatSubflowNodeFinding, formatSubflowTreeFinding } from './subflowProblemWords';

afterEach(() => { setLocale(null); });

const at = { node_id: 'n1', turn_id: null };
const tree: SubflowTreeFinding[] = [
  { node_id: 'n1', code: 'subflow_self_cycle' },
  { node_id: 'n1', code: 'subflow_cycle', outer: 'A', inner: 'B' },
  { node_id: 'n1', code: 'subflow_output_mismatch', flow: 'Review', kind: 'Verdict' },
  { node_id: 'n1', code: 'subflow_missing_required_given', step: 'Run', name: 'brief', flow: 'Review' },
  { node_id: 'n1', code: 'subflow_max_depth', levels: 4, max: 3 },
];
const nodes: SubflowNodeFinding[] = [
  { ...at, code: 'step_disallows_subflow', step: 'Plan' },
  { ...at, code: 'subflow_input_ref_invalid', name: 'Run', text: 'later.text', read: { why: 'later_step', node: 'later', step: 'Ship' } },
  { ...at, code: 'subflow_given_invalid', name: 'Run', given: { what: 'read', given: 'spec', read: { why: 'name', problem: { code: 'empty' }, text: '' } } },
  { ...at, code: 'subflow_given_invalid', name: 'Run', given: { what: 'twice', given: 'spec' } },
];
const iface: FlowInterfaceFinding[] = [
  { code: 'flow_returns_too_many', max: 40 },
  { code: 'flow_return_duplicate', name: 'spec' },
  { code: 'flow_return_source_invalid', name: 'spec', problem: { code: 'unknown_node', node_id: 'x' }, text: 'x.text' },
];

describe('subflow and interface problems in words', () => {
  it('says each finding in English as the contracts sentence does', () => {
    setLocale('en');
    for (const f of tree) expect(formatSubflowTreeFinding(f)).toBe(subflowTreeFindingText(f));
    for (const f of nodes) expect(formatSubflowNodeFinding(f)).toBe(subflowNodeFindingText(f));
    for (const f of iface) expect(formatFlowInterfaceFinding(f)).toBe(flowInterfaceFindingText(f));
  });

  it.each([
    [() => formatSubflowTreeFinding(tree[0]!), 'Un paso no puede ejecutar su propio flujo.'],
    [() => formatSubflowTreeFinding(tree[1]!), '\'A\' ejecuta \'B\', que vuelve a ejecutar \'A\': un flujo no puede contenerse a sí mismo.'],
    [() => formatSubflowTreeFinding(tree[4]!), 'Este flujo anida 4 niveles de flujos; se permiten como máximo 3.'],
    [() => formatSubflowNodeFinding(nodes[1]!), '\'Run\' pasa a su flujo \'{later.text}\': \'later\' se ejecuta en un paso posterior, \'Ship\', así que aún no ha devuelto nada.'],
    [() => formatSubflowNodeFinding(nodes[2]!), '\'Run\' pasa \'spec\': Nombra un valor.'],
    [() => formatFlowInterfaceFinding(iface[2]!), 'Este flujo devuelve \'spec\': No hay ningún agente ni nodo de código \'x\' en este flujo, o está desactivado.'],
  ])('in Spanish (%#)', (say, text) => {
    setLocale('es');
    expect(say()).toBe(text);
  });
});

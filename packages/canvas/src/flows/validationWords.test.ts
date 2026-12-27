import { afterEach, describe, expect, it } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowGraph, FlowNode } from '@prometheon/contracts';
import { validateFlowFindings } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import { connectionErrorText } from '../connectionErrorText';
import { diagnosticText, validationErrorText } from './validationWords';

const kind = { Agent: { agent_id: null, overrides: null, output_globs: [] } };
const ports = createDefaultPortsForKind(kind);
const writer: FlowNode = { id: 'writer', label: 'Writer', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs, ui_meta: { turn_id: 'ghost' } };
const graph: FlowGraph = { id: 'flow-1', name: 'Flow', description: '', nodes: [writer], edges: [] };

describe('flow validation in Spanish (LANGUAGE-VALID1)', () => {
  afterEach(() => { setLocale(null); });

  it('says the local findings, the graph errors and the connection error in Spanish, and keeps other text as sent', () => {
    setLocale('es');
    const found = validateFlowFindings(graph);
    const all = [...found.errors, ...found.warnings];
    const said = (code: string): string => {
      const f = all.find((x) => x.diagnostic.code === code);
      return f === undefined ? '' : diagnosticText(f.diagnostic, all, graph);
    };
    const duplicate = { DuplicateNodeId: { node_id: 'writer' } };
    const cases: readonly (readonly [string, string])[] = [
      [said('missing_start_node'), 'Al flow le falta un nodo Inicio.'],
      [said('agent_not_chosen'), 'Elige un agente para "Writer".'],
      [said('unknown_turn'), 'Writer apunta al paso "ghost", que no existe.'],
      [validationErrorText({ AgentNotChosen: { node_id: 'writer' } }, graph), 'Elige un agente para Writer'],
      [connectionErrorText('Duplicate node ID "writer".', { text: 'Duplicate node ID "writer".', messages: [{ code: 'validation', text: 'Duplicate node ID "writer".', error: duplicate }] }), 'El id de nodo "writer" está repetido.'],
      [diagnosticText({ severity: 'error', code: 'from_daemon', message: 'As the daemon said.' }, all), 'As the daemon said.'],
    ];
    for (const [text, expected] of cases) expect(text).toBe(expected);
  });
});

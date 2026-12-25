import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FlowGraph, FlowInterfaceDef, FlowNode, NodeKind } from '@prometheon/contracts';
import { useFlowGraphStore } from './flowGraphStore';
import { createHandoversApiClient, parseFlowUsageRef, parseHandoverRecord } from './handoversApiClient';
import { isLoopMemberEligible } from './loopGroups';

// The record of `tests/fixtures/handover-cases.json` is the wire shape the engine's test reads too.
const SHARED: unknown = JSON.parse(readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'handover-cases.json'), 'utf8'));
const field = (value: unknown, key: string): unknown => (typeof value === 'object' && value !== null && key in value ? Object.fromEntries(Object.entries(value))[key] : undefined);
const RECORD = field(SHARED, 'record');
const USAGE = { flow_id: 'flw_main', flow_name: 'Main', node_id: 's1', node_label: 'Art', pinned_version: 2 };

describe('handovers over the API', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('reads a handover record and a use of a flow as they are on the wire, and refuses a bad one', () => {
    expect(parseHandoverRecord(RECORD)).toEqual(RECORD);
    expect(parseFlowUsageRef(USAGE)).toEqual(USAGE);
    const { pinned_version: _pinned, ...unpinned } = USAGE;
    expect(parseFlowUsageRef(unpinned)).toEqual(unpinned);
    const bad = (key: string, value: unknown): Record<string, unknown> => ({ ...Object.fromEntries(Object.entries(RECORD ?? {})), [key]: value });
    expect(() => parseHandoverRecord(bad('status', 'lost'))).toThrow('HandoverRecord.status');
    expect(() => parseHandoverRecord(bad('assets', [{ path: 'x' }]))).toThrow(/assets\[0\]\.asset/);
    expect(() => parseHandoverRecord(bad('values', { n: Number.NaN }))).toThrow(/values\.n/);
  });

  it('calls used-by, handovers, handover and handover/text and parses each answer', async () => {
    const answers: unknown[] = [[USAGE], [RECORD], RECORD, { ...Object.fromEntries(Object.entries(RECORD ?? {})), note_text: 'Prose' }];
    const fetchMock = vi.fn((_url: string, _init: RequestInit) => Promise.resolve(new Response(JSON.stringify(answers.shift()))));
    vi.stubGlobal('fetch', fetchMock);
    const client = createHandoversApiClient('http://127.0.0.1:1/');
    expect(await client.listFlowUsages('flw_art')).toEqual([USAGE]);
    expect(await client.listHandovers('ses_top')).toEqual([RECORD]);
    expect(await client.getHandover('ses_kid')).toEqual(RECORD);
    expect((await client.writeHandoverText('ses_kid')).note_text).toBe('Prose');
    expect(fetchMock.mock.calls.map(([url, init]) => [url, init.method])).toEqual([
      ['http://127.0.0.1:1/api/flows/flw_art/used-by', 'GET'],
      ['http://127.0.0.1:1/api/sessions/ses_top/handovers', 'GET'],
      ['http://127.0.0.1:1/api/sessions/ses_kid/handover', 'GET'],
      ['http://127.0.0.1:1/api/sessions/ses_kid/handover/text', 'POST'],
    ]);
  });
});

describe('a flow interface in the editor', () => {
  it('writes ui_meta.interface as one undo step and removes it when it takes and returns nothing', () => {
    const flow: FlowGraph = { id: 'flw_if', name: 'If', description: '', nodes: [], edges: [], ui_meta: { is_template: false, turns: [] } };
    const store = useFlowGraphStore.getState();
    store.loadFlow(flow);
    const def: FlowInterfaceDef = { takes: [{ name: 'way', field_type: 'text', required: true }], returns: [{ name: 'brief', source: 'input', field_type: 'text' }] };
    store.setFlowInterface(def);
    expect(useFlowGraphStore.getState().flowUiMeta?.interface).toEqual(def);
    expect(useFlowGraphStore.getState().isDirty).toBe(true);
    for (const empty of [{}, null]) {
      store.setFlowInterface(empty);
      expect(useFlowGraphStore.getState().flowUiMeta).not.toHaveProperty('interface');
    }
    expect(store.undoGraphMutation()).toBe(true);
    expect(store.undoGraphMutation()).toBe(true);
    expect(useFlowGraphStore.getState().flowUiMeta?.interface).toEqual(def);
  });

  it('lets a flow step and a code node sit inside a loop', () => {
    const node = (kind: NodeKind): FlowNode => ({ id: 'n', label: 'n', position: { x: 0, y: 0 }, kind, inputs: [], outputs: [] });
    const kinds: NodeKind[] = [
      { SubFlow: { flow_id: 'flw_art', output_kind: 'Any' } },
      { Code: { language: 'Python', script: 'print(1)', output_kind: 'Text' } },
      { Agent: { agent_id: 'agt_x', output_globs: [] } },
      { Start: {} },
    ];
    expect(kinds.map((kind) => isLoopMemberEligible(node(kind)))).toEqual([true, true, true, false]);
  });
});

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowGraph, SessionTreeRow } from '@prometheon/contracts';
import { useFlowGraphStore } from './flowGraphStore';
import { createSpec003ApiClient } from './spec003ApiClient';
import { makeSession } from './testing';

const store = useFlowGraphStore.getState;

describe('flow steps in the flow graph store', () => {
  beforeEach(() => {
    const graph: FlowGraph = {
      id: 'flw_top', name: 'Top', description: '', edges: [],
      nodes: [{ id: 'start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, inputs: [], outputs: [] }],
      ui_meta: { is_template: false, turns: [{ id: 'turn_1', order_index: 1, title: 'Draw', description: '' }] },
    };
    store().loadFlow(graph);
  });

  it('adds and changes a flow step and fences its step, each as one undo step that undo walks back', () => {
    const step = (): unknown => store().nodes.find((n) => n.id === 'flow-step');
    const fenced = (): unknown => store().flowUiMeta?.turns[0]?.allow_subflow;
    const refused = (): string[] => store().validationDiagnostics.filter((d) => d.code === 'step_disallows_subflow').map((d) => `${d.node_id ?? ''}: ${d.message}`);
    const added = store().addSubFlowNode({ flow_id: 'flw_art', name: ' Art ' }, { x: 0, y: 0 }, 'turn_1');
    expect([added.id, added.label, added.kind, added.ui_meta?.turn_id, store().selectedNodeId]).toEqual(['flow-step', 'Art', { SubFlow: { flow_id: 'flw_art', output_kind: 'Any' } }, 'turn_1', 'flow-step']);
    const kinds: unknown[] = [];
    const changes: ReadonlyArray<() => void> = [
      () => store().updateSubFlowNode('flow-step', { pinned_version: 3, output_kind: 'Cards', label: 'Art v3' }),
      // Another flow drops the version the step was pinned to.
      () => store().updateSubFlowNode('flow-step', { flow_id: 'flw_sketch' }),
      () => store().updateFlowStep('turn_1', { allow_subflow: false }),
    ];
    for (const change of changes) {
      change();
      kinds.push([step(), fenced(), refused()]);
    }
    expect(kinds).toEqual([
      [{ ...added, label: 'Art v3', kind: { SubFlow: { flow_id: 'flw_art', output_kind: 'Cards', pinned_version: 3 } } }, undefined, []],
      [{ ...added, label: 'Art v3', kind: { SubFlow: { flow_id: 'flw_sketch', output_kind: 'Cards', pinned_version: null } } }, undefined, []],
      [{ ...added, label: 'Art v3', kind: { SubFlow: { flow_id: 'flw_sketch', output_kind: 'Cards', pinned_version: null } } }, false, ["flow-step: 'Draw' does not allow a flow inside it."]],
    ]);
    // The same values again, or a node that is no flow step, change nothing.
    const before = store();
    store().updateSubFlowNode('flow-step', { flow_id: 'flw_sketch' });
    store().updateSubFlowNode('start', { flow_id: 'flw_art' });
    store().updateFlowStep('turn_1', { allow_subflow: false });
    expect(store()).toBe(before);
    expect(store().undoStack).toHaveLength(4);
    store().updateFlowStep('turn_1', { allow_subflow: true });
    expect([fenced(), refused()]).toEqual([null, []]);
    store().undoGraphMutation();
    expect(fenced()).toBe(false);
    for (let i = 0; i < 4; i += 1) store().undoGraphMutation();
    expect([step(), store().undoStack.length, store().redoStack.length]).toEqual([undefined, 0, 5]);
  });
});

describe('child sessions in the session client', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('lists top sessions, reads a tree and starts a flow step again, refusing a bad tree', async () => {
    const tokens = { input_tokens: 10, output_tokens: 5 };
    const row = (session_id: string, depth: number, extra: Partial<SessionTreeRow> = {}): SessionTreeRow => ({
      session_id, depth, title: session_id, status: 'Running', waiting_count: 0, cards_count: 1, tokens, active_ms: 1000, ...extra,
    });
    const tree = {
      top_session_id: 'ses_top', waiting_count: 1, cards_count: 2, tokens: { input_tokens: 20, output_tokens: 10 }, active_ms: 2000,
      rows: [row('ses_top', 0), row('ses_kid', 1, { parent_session_id: 'ses_top', parent_node_id: 'art', attempt: 2, flow_id: 'flw_art', waiting_count: 1 })],
    };
    const again = makeSession({ id: 'ses_kid_2' });
    const answers = [[makeSession({ id: 'ses_top' })], [], tree, again, { ...tree, rows: [{ ...row('ses_x', 0), status: 'Sleeping' }] }];
    const fetchMock = vi.fn((_url: string, init: RequestInit) => {
      const answer = answers.shift();
      return Promise.resolve(new Response(JSON.stringify(answer), { status: init.method === 'POST' ? 202 : 200 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    const client = createSpec003ApiClient('http://127.0.0.1:4321');
    expect((await client.listSessions('prj 1', { top: true })).map((s) => s.id)).toEqual(['ses_top']);
    expect(await client.listSessions()).toEqual([]);
    expect(await client.getSessionTree('ses_kid')).toEqual(tree);
    expect((await client.restartSubFlow('ses_top', 'art')).id).toBe('ses_kid_2');
    await expect(client.getSessionTree('ses_x')).rejects.toThrow(/SessionTreeResponse\.rows\[0\]\.status/);
    expect(fetchMock.mock.calls.map(([url, init]) => `${init.method ?? ''} ${url}`)).toEqual([
      'GET http://127.0.0.1:4321/api/sessions?project_id=prj%201&top=true',
      'GET http://127.0.0.1:4321/api/sessions',
      'GET http://127.0.0.1:4321/api/sessions/ses_kid/tree',
      'POST http://127.0.0.1:4321/api/sessions/ses_top/subflows/art/restart',
      'GET http://127.0.0.1:4321/api/sessions/ses_x/tree',
    ]);
  });
});

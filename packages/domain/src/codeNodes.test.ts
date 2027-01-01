import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowEdge, FlowNode, NodeKind } from '@prometheon/contracts';
import { createCodeNodesApiClient, parseBrowseWithFilesResponse } from './codeNodesApiClient';
import { pickCodeFeedbackPorts } from './flowGraphStore';
import { codeLoopFacts } from './loopGroups';
import { useRunTelemetryStore } from './runTelemetryStore';

function node(id: string, kind: NodeKind): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: id, position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
}

const code = (id: string, fields: readonly string[] = []): FlowNode => node(id, {
  Code: {
    language: 'Python', script: 'print(1)', output_kind: 'Data', reviewed: true,
    ...(fields.length > 0 ? { data_fields: fields.map((name) => ({ name, field_type: 'number' as const, required: true, description: null })) } : {}),
  },
});

const loop = (id: string, max: number): FlowNode => node(id, {
  LoopController: {
    policy: { max_iterations: max, max_duration_ms: null, max_loop_tokens: null, max_run_tokens: null, break_on_quota_warning: false, until_data: [], exit_when: null },
  },
});

const edge = (id: string, from: string, fromPort: string, to: string, toPort: string, kind: FlowEdge['kind'] = 'Forward'): FlowEdge => ({
  id, source_node: from, source_port: fromPort, target_node: to, target_port: toPort, kind,
});

describe('the Code node in the domain', () => {
  beforeEach(() => { useRunTelemetryStore.getState().reset(); });
  afterEach(() => { vi.restoreAllMocks(); });

  it('keeps when a round started and how long the one before took', () => {
    const store = useRunTelemetryStore.getState();
    store.beginRun('run-1');
    const state = (status: 'Running' | 'Succeeded', iteration: number, at: number): void => {
      store.applyRunEvent({ NodeStateChanged: { run_id: 'run-1', node_id: 'c', status, iteration, timestamp_unix_ms: at, error: null } });
    };
    const runtime = () => useRunTelemetryStore.getState().nodesById['c'];

    state('Running', 1, 1_000);
    expect(runtime()?.startedAtMs).toBe(1_000);
    // The same round said again keeps its start.
    state('Running', 1, 1_400);
    expect(runtime()?.startedAtMs).toBe(1_000);
    // The next round ends the one before.
    state('Running', 2, 4_000);
    expect([runtime()?.startedAtMs, runtime()?.lastMs]).toEqual([4_000, 3_000]);
    state('Succeeded', 2, 6_500);
    expect(runtime()?.lastMs).toBe(2_500);
  });

  it('reads the round cap of the loop around a Code node, and the fields a loop\'s Code nodes declare', () => {
    const nodes = [loop('loop', 7), code('fetch', ['step', 'wanted']), code('count', ['wanted', 'total']), code('outside')];
    const edges = [
      edge('e1', 'loop', 'continue', 'fetch', 'feedback'),
      edge('e2', 'fetch', 'result', 'count', 'feedback'),
      edge('e3', 'count', 'result', 'loop', 'feedback', 'LoopBack'),
    ];
    expect(codeLoopFacts(nodes, edges, 'fetch')).toEqual({ maxRounds: 7, fields: [] });
    expect(codeLoopFacts(nodes, edges, 'loop')).toEqual({ maxRounds: null, fields: ['step', 'wanted', 'total'] });
    expect(codeLoopFacts(nodes, edges, 'outside')).toEqual({ maxRounds: null, fields: [] });
  });

  it('lands a link into a Code node on feedback, from the structured result', () => {
    const agent = node('agent', { Agent: { agent_id: 'writer', output_globs: [] } });
    expect(pickCodeFeedbackPorts(agent, code('c'))).toEqual({ sourcePort: 'result', targetPort: 'feedback' });
    expect(pickCodeFeedbackPorts(code('a'), code('b'))).toEqual({ sourcePort: 'result', targetPort: 'feedback' });
    // Into anything but a Code node the common rule applies.
    expect(pickCodeFeedbackPorts(code('c'), agent)).toBeNull();
  });

  it('asks the daemon for files with the folder, and reads an answer without files as none', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(JSON.stringify({
      current_path: '/work/calc', parent_path: '/work', is_writable_on_disk: true, shortcuts: [], entries: [],
      files: [{ name: 'run_tests.py', path: '/work/calc/run_tests.py', is_hidden: false }, { name: 7 }],
    }), { status: 200, headers: { 'Content-Type': 'application/json' } }));
    const answer = await createCodeNodesApiClient('http://127.0.0.1:4310/').browseFiles('/work/calc', false);
    expect(fetchSpy.mock.calls[0]?.[0]).toBe('http://127.0.0.1:4310/api/fs/browse?include_files=true&path=%2Fwork%2Fcalc&include_hidden=false');
    expect(answer.files).toEqual([{ name: 'run_tests.py', path: '/work/calc/run_tests.py', is_hidden: false }]);
    expect(parseBrowseWithFilesResponse({ current_path: '/w', is_writable_on_disk: true, shortcuts: [], entries: [] }).files).toBeNull();
  });
});

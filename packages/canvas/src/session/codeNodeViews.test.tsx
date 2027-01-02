import type { ReactElement } from 'react';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type { FlowGraph, FlowNode, NodeKind, Session, SessionCodeNodeView, SessionCodeNodesResponse } from '@prometheon/contracts';
import { createStarterAgents, turnRoundFlowEngine, useAgentRosterStore, useSessionStore } from '@prometheon/domain';
import type { CodeNodesApiClient } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { SessionGraphView } from './SessionGraphView';
import { TurnView } from './TurnView';
import { SessionCodeNodesClientContext } from './useSessionCodeNodes';

const roster = createStarterAgents(1_765_000_000_000);
const NOW = Date.UTC(2027, 0, 1, 10, 0, 0);

function node(id: string, kind: NodeKind, turnId: string): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: id === 'fetch' ? 'Fetch Pokémon' : id, position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs, ui_meta: { turn_id: turnId } };
}

function flowConfig(): ReturnType<typeof turnRoundFlowEngine.extractConfigFile> {
  const start = createDefaultPortsForKind({ Start: {} }), end = createDefaultPortsForKind({ End: {} });
  const code: NodeKind = {
    Code: {
      language: 'Python', script: '', output_kind: 'Data', reviewed: true, timeout_secs: 60,
      data_fields: [{ name: 'step', field_type: 'number', required: true, description: null }],
      program: { file: 'scripts/fetch.py', runner: 'Python' },
    },
  };
  const graph: FlowGraph = {
    id: 'flw_code', name: 'Code', description: '', edges: [],
    nodes: [
      { id: 'start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, ...start },
      node('fetch', code, 's1'),
      { id: 'end', label: 'End', position: { x: 0, y: 0 }, kind: { End: {} }, ...end },
    ],
    ui_meta: { is_template: false, turns: [{ id: 's1', order_index: 1, title: 'Fetch', description: '' }], rounds: [] },
  };
  return turnRoundFlowEngine.extractConfigFile(graph);
}

const SESSION: Session = makeSession({
  id: 'ses_code', title: 'Pokémon', status: 'Running',
  launch_snapshot: { flow: flowConfig(), skipped_step_ids: [], launched_at_utc_ms: 1 },
  turns: [makeTurn({ id: 'trn_fetch', session_id: 'ses_code', step_id: 's1', title: 'Fetch', status: 'Running' })],
});

const running: SessionCodeNodeView = {
  node_id: 'fetch', label: 'Fetch Pokémon', turn_id: 'trn_fetch', status: 'Running', round: 3, max_rounds: 7,
  started_at_utc_ms: NOW - 2_000, last_ms: 3_500, typical_ms: 4_000, samples: 4, result: null, error: null,
  log: [{ stream: 'Stdout', text: 'asking the API' }, { stream: 'Stdout', text: 'step: 3' }],
};
const failed: SessionCodeNodeView = {
  ...running, status: 'Failed', started_at_utc_ms: null, last_ms: 3_200,
  result: { step: 'three', fetched: 2 }, error: "Field 'step' must be a number.",
  log: [{ stream: 'Stdout', text: 'asking the API' }, { stream: 'Stdout', text: 'step: three' }, { stream: 'Stdout', text: '{"fetched": 2}' }, { stream: 'Stderr', text: 'slow answer' }],
};

function fakeClient(view: SessionCodeNodeView): CodeNodesApiClient & { readonly listSessionCodeNodes: ReturnType<typeof vi.fn<(id: string) => Promise<SessionCodeNodesResponse>>> } {
  return {
    listSessionCodeNodes: vi.fn<(id: string) => Promise<SessionCodeNodesResponse>>().mockResolvedValue({ nodes: [view] }),
    browseFiles: vi.fn(),
  };
}

function withClient(client: CodeNodesApiClient, element: ReactElement): ReactElement {
  return <SessionCodeNodesClientContext.Provider value={client}>{element}</SessionCodeNodesClientContext.Provider>;
}

describe('Code nodes in the session views (1440x900)', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'] });
    vi.setSystemTime(NOW);
    useAgentRosterStore.setState({ agents: roster, harnesses: [], errorMessage: null, fieldErrors: {} });
    useSessionStore.setState({ sessions: [SESSION] });
  });
  afterEach(() => { cleanup(); vi.useRealTimers(); useSessionStore.getState().reset(); useAgentRosterStore.getState().reset(); });

  it('gives a step card of the Graph a Code row: </>, its name, its state and its time line', async () => {
    const client = fakeClient(running);
    render(withClient(client, <SessionGraphView session={SESSION} agents={roster} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />));
    const row = await screen.findByTestId('graph-turn-code-trn_fetch-fetch');
    expect(client.listSessionCodeNodes).toHaveBeenCalledWith('ses_code');
    expect(row.textContent).toContain('</>');
    expect(row.textContent).toContain('Fetch Pokémon');
    const line = screen.getByTestId('graph-code-latency-trn_fetch-fetch');
    expect(line.className).toContain('tabular-nums');
    // Round 3 of 7 at 0:02, about 4 s a round: this round and the four after it, less the 2 s gone.
    expect(line.textContent).toBe('Round 3 of up to 7 · 0:02 · about 18 s left at most');
  });

  it('gives the Turn view a Code block: printed lines by weight, the values as key and value, and why it failed', async () => {
    const client = fakeClient(failed);
    render(withClient(client, <TurnView session={SESSION} agents={roster} flows={[]} selectedTurnId="trn_fetch" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />));
    const block = await screen.findByTestId('turn-code-fetch');
    expect(block.textContent).toContain('Fetch Pokémon');
    expect(screen.getByTestId('turn-code-latency-fetch').textContent).toBe('3 rounds · the last took 3.2s');
    const lines = Array.from(screen.getByTestId('turn-code-output-fetch-lines').children);
    // `step: three` names a declared field and `{"fetched": 2}` is a JSON object: both give values.
    expect(lines.map((line) => line.getAttribute('data-line-kind'))).toEqual(['log', 'value', 'value', 'log']);
    expect(screen.getByTestId('turn-code-output-fetch-value-step').textContent).toBe('stepthree');
    expect(screen.getByTestId('turn-code-output-fetch-value-fetched').textContent).toBe('fetched2');
    expect(screen.getByTestId('turn-code-output-fetch-error').textContent).toBe("Field 'step' must be a number.");
  });

  it('says once, as a plain line, the files a node that changes nothing wrote and did not keep', async () => {
    const note = "It wrote 2 files that were not kept, because this node doesn't change the project: data.json, out.txt";
    const client = fakeClient({ ...running, status: 'Succeeded', started_at_utc_ms: null, log: [...running.log, { stream: 'System', text: note }], not_kept: note });
    render(withClient(client, <TurnView session={SESSION} agents={roster} flows={[]} selectedTurnId="trn_fetch" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />));
    expect((await screen.findByTestId('turn-code-not-kept-fetch')).textContent).toBe(note);
    expect(screen.getByTestId('turn-code-output-fetch-lines').textContent).not.toContain('not kept');
  });

  it('reads one answer at a time, applies a slow one, polls 1.5 s after each answer while a node runs, and shares one reader', async () => {
    vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'] });
    vi.setSystemTime(NOW);
    const answers: ((value: SessionCodeNodesResponse) => void)[] = [];
    const client: CodeNodesApiClient & { readonly listSessionCodeNodes: ReturnType<typeof vi.fn<(id: string) => Promise<SessionCodeNodesResponse>>> } = {
      listSessionCodeNodes: vi.fn<(id: string) => Promise<SessionCodeNodesResponse>>().mockImplementation(() => new Promise((resolve) => { answers.push(resolve); })),
      browseFiles: vi.fn(),
    };
    const tick = async (ms: number): Promise<void> => { await act(async () => { await vi.advanceTimersByTimeAsync(ms); }); };
    render(withClient(client, (
      <>
        <SessionGraphView session={SESSION} agents={roster} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />
        <TurnView session={SESSION} agents={roster} flows={[]} selectedTurnId="trn_fetch" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />
      </>
    )));
    await tick(0);
    // Both views, one reader: one request.
    expect(client.listSessionCodeNodes).toHaveBeenCalledTimes(1);
    // A slow answer: nothing else goes out meanwhile, and it is still applied.
    await tick(5_000);
    expect(client.listSessionCodeNodes).toHaveBeenCalledTimes(1);
    await act(async () => { answers[0]?.({ nodes: [running] }); await Promise.resolve(); });
    expect(screen.getByTestId('graph-turn-code-trn_fetch-fetch')).toBeTruthy();
    expect(screen.getByTestId('turn-code-fetch')).toBeTruthy();
    // Running: the next read goes 1.5 s after the answer, not before.
    await tick(1_400);
    expect(client.listSessionCodeNodes).toHaveBeenCalledTimes(1);
    await tick(200);
    expect(client.listSessionCodeNodes).toHaveBeenCalledTimes(2);
    // Done: no more reads.
    await act(async () => { answers[1]?.({ nodes: [failed] }); await Promise.resolve(); });
    await tick(10_000);
    expect(client.listSessionCodeNodes).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId('turn-code-output-fetch-error')).toBeTruthy();
  });

  it('asks nothing for a session whose flow has no Code node', async () => {
    const client = fakeClient(running);
    const plain = makeSession({ id: 'ses_plain', turns: [makeTurn({ id: 'trn_a', session_id: 'ses_plain', title: 'A' })] });
    render(withClient(client, <TurnView session={plain} agents={roster} flows={[]} selectedTurnId="trn_a" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />));
    await waitFor(() => { expect(screen.getByTestId('session-view-turn')).toBeTruthy(); });
    expect(client.listSessionCodeNodes).not.toHaveBeenCalled();
    expect(screen.queryByTestId('turn-code-section')).toBeNull();
  });
});

import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  FlowGraph, FlowId, FlowNode, HandoverRecord, InvocationRecord, NodeKind, SessionPipelineNodeSummary, SessionPipelineResponse, SessionStatus,
} from '@prometheon/contracts';
import { createSpec003ApiClient, createStarterAgents, parseSessionEventFrame, turnRoundFlowEngine, useAgentRosterStore, useSessionStore } from '@prometheon/domain';
import type { SessionEventHandlers } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { GRAPH_ORIGIN_X, GRAPH_ROW_SPACING, SessionGraphView } from './SessionGraphView';
import { PIPELINE_POLL_MS, PIPELINE_READ_GAP_MS, buildNestedLayer, composeSessionTree } from './useLiveNestedPipeline';

const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring)-(zinc|slate|gray|neutral|black|white)(?:-\d+|\b)|\bdark:|transition-all/i;
const SOURCES = Object.values(import.meta.glob<string>(['./useLiveNestedPipeline.ts', '../../../nodes/src/SubFlowFrameNode.tsx'], { query: '?raw', import: 'default', eager: true }));
const roster = createStarterAgents(1_765_000_000_000);
const AGENT: NodeKind = { Agent: { agent_id: roster[0]?.id ?? null, overrides: null, output_globs: [] } };

function node(id: string, kind: NodeKind, turnId: string): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: id, position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs, ui_meta: { turn_id: turnId } };
}
function config(id: FlowId, steps: readonly [string, string][], members: readonly FlowNode[]): ReturnType<typeof turnRoundFlowEngine.extractConfigFile> {
  const start = createDefaultPortsForKind({ Start: {} }), end = createDefaultPortsForKind({ End: {} });
  const graph: FlowGraph = {
    id, name: id, description: '', edges: [],
    nodes: [{ id: 'start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, ...start }, ...members, { id: 'end', label: 'End', position: { x: 0, y: 0 }, kind: { End: {} }, ...end }],
    ui_meta: { is_template: false, turns: steps.map(([stepId, title], i) => ({ id: stepId, order_index: i + 1, title, description: '' })), rounds: [] },
  };
  return turnRoundFlowEngine.extractConfigFile(graph);
}

const TOP = config('flw_top', [['s1', 'Build'], ['s2', 'Ship']], [node('studio', { SubFlow: { flow_id: 'flw_dev', output_kind: 'Code' } }, 's1'), node('critic', AGENT, 's2')]);
const DEV = config('flw_dev', [['d1', 'Code'], ['d2', 'Review']], [node('coder', AGENT, 'd1'), node('qa', { SubFlow: { flow_id: 'flw_qa', output_kind: 'Verdict' } }, 'd2')]);
const QA = config('flw_qa', [['q1', 'Check']], [node('checker', AGENT, 'q1')]);
const QA_FRAME = 'flw_top/studio>>flw_dev/qa';
const CHECKER = `${QA_FRAME}>>flw_qa/checker`;
const SESSION = makeSession({
  id: 'ses_top', title: 'Top session', status: 'Running',
  launch_snapshot: { flow: TOP, skipped_step_ids: [], launched_at_utc_ms: 1 },
  turns: [makeTurn({ id: 'trn_build', session_id: 'ses_top', step_id: 's1', title: 'Build', status: 'Running' }), makeTurn({ id: 'trn_ship', session_id: 'ses_top', order_index: 1, step_id: 's2', title: 'Ship' })],
});

const handover = (child: string): HandoverRecord => ({
  child_session_id: child, parent_session_id: 'ses_top', top_session_id: 'ses_top', parent_node_id: 'studio', parent_round: 1, parent_iteration: 1, attempt: 1,
  flow_id: 'flw_dev', status: 'completed', values: { summary: 'Login works' }, deliveries: [], assets: [], deterministic_note: 'Built the login.', open_items: [], created_at_utc_ms: 5,
});
function piece(id: string, parent: string | null, nodeId: string | null, status: SessionStatus, more: Partial<SessionPipelineNodeSummary> = {}): SessionPipelineNodeSummary {
  return {
    session: { session_id: id, parent_session_id: parent, parent_node_id: nodeId, depth: parent === null ? 0 : 1, title: id, status, waiting_count: 0, cards_count: 0, tokens: { input_tokens: 0, output_tokens: 0 }, active_ms: 0 },
    active_node_ids: [], waiting_node_ids: [], summary: status, started_at_utc_ms: 1, ...more,
  };
}
const pipeline = (c2: SessionStatus, g: SessionStatus = 'NeedsYou'): SessionPipelineResponse => ({
  top_session_id: 'ses_top', tree_flows: [{ flow_id: 'flw_dev', flow: DEV }, { flow_id: 'flw_qa', flow: QA }],
  nodes: [
    piece('ses_top', null, null, 'Running'),
    piece('ses_c1', 'ses_top', 'studio', 'Completed', { card_code: 'C-1', handover: handover('ses_c1'), summary: 'Completed · 2 steps done' }),
    piece('ses_c2', 'ses_top', 'studio', c2, { card_code: 'C-2', current_turn_id: 'd2', active_node_ids: ['qa'], summary: 'Running · step 2 of 2' }),
    piece('ses_g', 'ses_c2', 'qa', g, { current_turn_id: 'q1', waiting_node_ids: ['checker'], summary: 'Needs you · 1 waiting' }),
  ],
});
const RUN: InvocationRecord = {
  id: 'inv_check', run_id: 'run_g', node_id: 'checker', agent_id: roster[0]?.id ?? 'a', iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: 10,
  duration_ms: 5, input_tokens: 3, output_tokens: 4, incomplete_metrics: false, reasoning_text: 'reading the diff\nrunning the tests', sub_agent_count: 2,
};

let handlers: SessionEventHandlers | null = null;
let sockets = 0;
const getSessionPipeline = vi.fn(async () => pipeline('Running'));
const emit = (seq: number, type: string): void => {
  const event = type === 'card_moved'
    ? { type, card_id: 'crd_1', from: 'Backlog', to: 'InProgress', by: 'User' }
    : { type, node_id: 'studio', child_session_id: 'ses_c2', ...(type === 'handover_made' ? { status: 'completed' } : type === 'child_session_ended' ? { status: 'Completed' } : { run_key: 'r=1', attempt: 1 }) };
  act(() => { handlers?.onEvent(parseSessionEventFrame({ seq, ts_utc_ms: 1, payload: { stream: 'session', event } })); });
};
const view = (): ReturnType<typeof render> => render(<SessionGraphView session={SESSION} agents={roster} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
const light = (testId: string): string | null => screen.getByTestId(testId).getAttribute('data-light');

describe('Live nested frames on the session graph (1440x900)', () => {
  beforeEach(() => {
    handlers = null;
    sockets = 0;
    getSessionPipeline.mockImplementation(async () => pipeline('Running'));
    getSessionPipeline.mockClear();
    useAgentRosterStore.setState({ agents: roster, harnesses: [], errorMessage: null, fieldErrors: {} });
    useSessionStore.setState({ sessions: [SESSION], client: {
      ...createSpec003ApiClient('http://127.0.0.1:1'), getSessionPipeline, getSession: vi.fn(async () => SESSION), listSessionInvocations: vi.fn(async () => [RUN]),
      connectSessionEvents: (_id: string, h: SessionEventHandlers): (() => void) => { sockets += 1; handlers = h; return (): void => {}; },
    } });
  });
  afterEach(() => { cleanup(); vi.useRealTimers(); useSessionStore.getState().reset(); useAgentRosterStore.getState().reset(); });

  it('reads /pipeline once, again after each tree event (one in flight, one waiting, a second apart), and every 2 s only while a child runs, on the shared socket', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] });
    getSessionPipeline.mockImplementation(async () => pipeline('Completed', 'Completed'));
    const unwatch = useSessionStore.getState().watchSession('ses_top');
    view();
    const tick = async (ms: number): Promise<void> => { await act(async () => { await vi.advanceTimersByTimeAsync(ms); }); };
    await tick(0);
    expect(getSessionPipeline).toHaveBeenCalledTimes(1);
    let seq = 1;
    for (const type of ['child_session_started', 'child_session_ended', 'handover_made']) {
      const before = getSessionPipeline.mock.calls.length;
      for (let i = 0; i < 3; i += 1) emit((seq += 1), type);
      await tick(PIPELINE_READ_GAP_MS);
      expect(getSessionPipeline).toHaveBeenCalledTimes(before + 1);
    }
    emit((seq += 1), 'card_moved');
    await tick(PIPELINE_POLL_MS * 2);
    expect(getSessionPipeline).toHaveBeenCalledTimes(4);
    getSessionPipeline.mockImplementation(async () => pipeline('Running'));
    emit((seq += 1), 'child_session_started');
    await tick(PIPELINE_READ_GAP_MS);
    expect(getSessionPipeline).toHaveBeenCalledTimes(5);
    // Fake timers start a 0 ms wait set inside a tick 1 ms later.
    await tick(PIPELINE_POLL_MS * 2 + 10);
    expect(getSessionPipeline).toHaveBeenCalledTimes(7);
    expect(sockets).toBe(1);
    unwatch();
  });

  it('lights steps, running nodes and amber gates at every depth; a header opens its session, a deep node its drawer with path, log and sub-agents', async () => {
    const { container } = view();
    expect(await screen.findByTestId('subflow-frame-studio')).toBeDefined();
    expect([light('subflow-frame-light-studio'), light('subflow-frame-light-studio-d1'), light('subflow-frame-light-studio-d2')]).toEqual(['running', 'done', 'running']);
    expect(screen.getByTestId('subflow-frame-light-studio').className).toContain('animate-pulse');
    expect([light(`subflow-frame-light-${QA_FRAME}`), light(`subflow-frame-light-${QA_FRAME}-q1`), light(`subflow-frame-node-${QA_FRAME}-${CHECKER}`)]).toEqual(['waiting', 'waiting', 'waiting']);
    expect(screen.getByTestId(`subflow-frame-light-${QA_FRAME}`).className).toContain('bg-status-warning');
    expect(screen.getByTestId('subflow-frame-light-studio-d1').className).not.toContain('animate-pulse');
    // A double click on the canvas does not zoom (`zoomOnDoubleClick={false}`).
    const viewport = (): string | null | undefined => container.querySelector('.react-flow__viewport')?.getAttribute('style');
    const before = viewport();
    const pane = container.querySelector('.react-flow__pane');
    if (pane !== null) fireEvent.doubleClick(pane, { clientX: 300, clientY: 300 });
    await act(async () => { await new Promise((resolve) => { setTimeout(resolve, 400); }); });
    expect(viewport()).toBe(before);
    fireEvent.click(screen.getByTestId('subflow-frame-header-studio'));
    const overview = screen.getByTestId('nested-session-overview');
    expect(within(overview).getByText('Running · step 2 of 2')).toBeDefined();
    fireEvent.click(screen.getByTestId(`subflow-frame-node-${QA_FRAME}-${CHECKER}`));
    expect((await screen.findByTestId('inspector-tree-path')).textContent).toBe('Top session › studio › qa › checker');
    expect((await screen.findByTestId('inspector-sub-agents')).textContent).toContain('2 sub-agents worked inside this run');
    expect(screen.getByTestId('node-inspector-drawer').textContent).toContain('checker');
    expect(SOURCES).toHaveLength(2);
    for (const source of SOURCES) expect(source).not.toMatch(FORBIDDEN);
    for (const el of container.querySelectorAll('[class]')) expect(el.getAttribute('class') ?? '').not.toMatch(FORBIDDEN);
  });

  it('a card frame counts "N at work", its strip switches the card with the Board, and the arrow leaving it opens what that card handed back', async () => {
    view();
    expect((await screen.findByTestId('subflow-frame-at-work-studio')).textContent).toBe('1 at work');
    expect(screen.getByTestId('subflow-frame-card-studio-C-2').getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(screen.getByTestId('subflow-frame-card-studio-C-1'));
    expect(useSessionStore.getState().boardCardFocus['ses_top']).toBe('C-1');
    expect(screen.getByTestId('subflow-frame-interface-studio').textContent).toBe('Completed · 2 steps done');
    // The Board picks a card through the same store value: the frame follows.
    act(() => { useSessionStore.getState().focusBoardCard('ses_top', 'C-2'); });
    expect(screen.getByTestId('subflow-frame-interface-studio').textContent).toBe('Running · step 2 of 2');
    const tree = composeSessionTree(TOP, pipeline('Running'), {});
    if (tree === null) throw new Error('no frames');
    const layer = buildNestedLayer({
      composed: tree, session: SESSION, pipeline: pipeline('Running'), turnNodes: [{ id: 'graph-turn-trn_build', position: { x: 160, y: 48 } }], bandGap: GRAPH_ROW_SPACING, originX: GRAPH_ORIGIN_X,
      cardFocus: { ses_top: 'C-1' }, onToggleFrame: vi.fn(), onOpenSession: vi.fn(), onOpenNode: vi.fn(), onSelectCard: vi.fn(),
    });
    expect(layer.edges.find((e) => e.id === 'nested-out-studio')).toMatchObject({ source: 'studio', sourceHandle: 'out', target: 'graph-turn-trn_build', targetHandle: 'loop-in' });
    expect(layer.exits.get('nested-out-studio')?.child_session_id).toBe('ses_c1');
    act(() => { useSessionStore.getState().focusBoardCard('ses_top', 'C-1'); });
    fireEvent.click(screen.getByTestId('subflow-frame-header-studio'));
    fireEvent.click(screen.getByTestId('nested-session-handover'));
    expect((await screen.findByTestId('handover-drawer')).textContent).toContain('Built the login.');
  });
});

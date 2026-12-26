import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ReactElement } from 'react';
import type { FlowConfigFile, HandoverRecord, LoopPolicy, Session, SessionStatus } from '@prometheon/contracts';
import { createSpec003ApiClient, turnRoundFlowEngine, useFlowGraphStore, useSessionStore } from '@prometheon/domain';
import type { DurableEventFrame, EventStreamClient, EventStreamListener } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { FlowCanvas } from '../FlowCanvas';
import { createDefaultPluginRegistry } from '../registry';
import { handoverChipsByTurn } from './ChildHandoversSection';
import { SessionGraphView, buildSessionGraphTopology, handoverExitEdges } from './SessionGraphView';
import { SummaryView } from './SummaryView';
import { TurnView } from './TurnView';

const DAEMON = 'http://127.0.0.1:4545';
const TOKEN_VIOLATION = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const POLICY: LoopPolicy = { max_iterations: 3, break_on_quota_warning: false, until_data: [] };
const AT = { x: 0, y: 0 };

const FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_top', name: 'Top', description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
  start_node: { node_id: 'start', label: 'Start', position: AT }, end_node: { node_id: 'end', label: 'End', position: AT },
  turns: [{ id: 'step_build', order_index: 1, title: 'Build', description: '' }], inputs: [], agents: [], connections: [],
  loops: [{ node_id: 'loop_b', label: 'Again', turn_id: 'step_build', member_node_ids: ['n_build'], policy: POLICY, position: AT }],
  subflow_nodes: [{ node_id: 'n_build', label: 'Build app', flow_id: 'flw_child', output_kind: 'Text', turn_id: 'step_build', parent_loop_id: 'loop_b', position: AT }],
};

const SESSION: Session = makeSession({
  id: 'ses_top', status: 'Running',
  launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1, tree_flows: [{ flow_id: 'flw_child', flow: { ...FLOW, flow_id: 'flw_child', name: 'Build the app' } }] },
  turns: [makeTurn({ id: 'trn_build', session_id: 'ses_top', step_id: 'step_build', round: 1, status: 'Running', agents: [] })],
});

let grandCards = 4;
let prose: string | null = null;
const record = (): HandoverRecord => ({
  child_session_id: 'ses_child', parent_session_id: 'ses_top', top_session_id: 'ses_top', parent_node_id: 'n_build',
  parent_round: 1, parent_iteration: 1, attempt: 1, flow_id: 'flw_child', status: 'completed', values: { summary: 'ok' }, deliveries: [],
  assets: [{ asset: { hash: 'abc123', kind: 'Image', mime: 'image/png', size_bytes: 10, filename: 'shot.png', producer_node: 'n_x' }, path: 'shots/shot.png' }],
  deterministic_note: 'Built the app; 3 cards done.', open_items: [], created_at_utc_ms: 5,
  ...(prose === null ? {} : { note_text: prose, note_attribution: { agent_id: 'agt_o', agent_name: 'Coordinator', harness_id: 'fake', harness_display_name: 'Fake CLI' } }),
});
const row = (id: string, parent: string | null, cards: number, status: SessionStatus) => ({
  session_id: id, parent_session_id: parent, parent_node_id: parent === null ? null : 'n_build', attempt: 1, depth: parent === null ? 0 : 1,
  title: id, flow_id: 'flw_child', status, waiting_count: 0, cards_count: cards, tokens: { input_tokens: 0, output_tokens: 0 }, active_ms: 0,
});
const tree = () => ({
  top_session_id: 'ses_top', waiting_count: 0, cards_count: 0, tokens: { input_tokens: 0, output_tokens: 0 }, active_ms: 0,
  rows: [row('ses_top', null, 2, 'Running'), row('ses_child', 'ses_top', 3, 'Completed'), row('ses_grand', 'ses_child', grandCards, 'Completed')],
});

const fetchMock = vi.fn(async (url: string, init?: RequestInit): Promise<Response> => {
  const json = (body: unknown): Response => new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } });
  if (url === `${DAEMON}/api/sessions/ses_top/tree`) return json(tree());
  if (url === `${DAEMON}/api/sessions/ses_top/handovers`) return json([record()]);
  if (url === `${DAEMON}/api/sessions/ses_child/handover/text` && init?.method === 'POST') { prose = 'The app was built.'; return json(record()); }
  return new Response(JSON.stringify({ error: 'not here' }), { status: 404 });
});

const listeners = new Set<EventStreamListener>();
const STREAM: EventStreamClient = {
  openSessionStream: (sessionId, listener) => {
    listeners.add(listener);
    return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: () => { listeners.delete(listener); } };
  },
  follow: vi.fn(), unfollow: vi.fn(), subscribeGlobal: () => () => {}, subscribeInvocation: () => () => {},
  getSessionLastSeq: () => 0, getGlobalLastSeq: () => 0, closeAll: vi.fn(),
};
function emit(eventType: string, event: Readonly<Record<string, unknown>>): void {
  const frame: DurableEventFrame = {
    seq: 9, ts_utc_ms: 9, session_id: 'ses_top', run_id: null, turn_id: null, card_id: null, node_id: null, invocation_id: null,
    top_session_id: null, session_path: null, stream: 'session', eventType, event,
  };
  act(() => { for (const listener of [...listeners]) listener.onEvent?.(frame); });
}

const VIEW = { agents: [], flows: [], selectedTurnId: 'trn_build', onSelectTurn: (): void => {}, onOpenView: (): void => {}, visibleViewIds: ['turn', 'summary'] as const, onAddTurn: (): void => {} };

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  grandCards = 4;
  prose = null;
  fetchMock.mockClear();
  vi.stubGlobal('fetch', fetchMock);
  vi.stubGlobal('__PROMETHEON_DAEMON_ORIGIN__', DAEMON);
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client: createSpec003ApiClient(DAEMON), eventStreamClient: STREAM });
});

afterEach(() => {
  cleanup();
  listeners.clear();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
});

describe('session handover views (1440x900)', () => {
  it('a flow step chip on the graph opens its handover, and "Write it as text" posts and shows the prose', async () => {
    render(<SessionGraphView session={SESSION} agents={[]} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    fireEvent.click(await screen.findByTestId('graph-handover-chip-ses_child'));
    const drawer = await screen.findByTestId('handover-drawer');
    // The header names the flow the child ran, not its id.
    expect(drawer.textContent).toContain('Build the app');
    expect(drawer.textContent).not.toContain('flw_child');
    expect(within(drawer).getByTestId('handover-asset-thumb-abc123').getAttribute('src')).toBe(`${DAEMON}/api/assets/abc123`);
    expect(within(drawer).getByTestId('handover-pass').textContent).toBe('pass 1 / 3');
    fireEvent.click(within(drawer).getByTestId('handover-write-text'));
    await waitFor(() => { expect(within(drawer).getByTestId('handover-note-text').textContent).toBe('The app was built.'); });
    expect(fetchMock).toHaveBeenCalledWith(`${DAEMON}/api/sessions/ses_child/handover/text`, expect.objectContaining({ method: 'POST' }));
    expect(document.body.innerHTML).not.toMatch(TOKEN_VIOLATION);
    // The step arrow leaving the turn opens the same handover.
    const topology = buildSessionGraphTopology({ session: SESSION, filterMode: 'ALL', selectedTurnId: null, heatMode: 'none', showTalkLines: false, onInspect: vi.fn(), onInspectAgent: vi.fn() });
    expect([...handoverExitEdges(topology, handoverChipsByTurn(SESSION, new Map([['ses_child', record()]])))]).toEqual([['edge-graph-turn-trn_build-graph-end', 'ses_child']]);
  });

  it.each([
    ['Turn', (): ReactElement => <TurnView {...VIEW} session={SESSION} />],
    ['Summary', (): ReactElement => <SummaryView {...VIEW} session={SESSION} />],
  ])('%s lists the child with its status, note and nested cards, read again on handover_made', async (_view, view) => {
    render(view());
    const child = await screen.findByTestId('child-handover-ses_child');
    await waitFor(() => { expect(within(child).getByTestId('child-handover-cards-ses_child').textContent).toBe('7 cards inside'); });
    expect(within(child).getByTestId('child-handover-status-ses_child').textContent).toBe('Completed');
    expect(within(child).getByTestId('child-handover-note-ses_child').textContent).toBe('Built the app; 3 cards done.');
    grandCards = 6;
    emit('handover_made', { type: 'handover_made', node_id: 'n_build', child_session_id: 'ses_child', status: 'completed' });
    await waitFor(() => { expect(within(child).getByTestId('child-handover-cards-ses_child').textContent).toBe('9 cards inside'); });
    expect(child.outerHTML).not.toMatch(TOKEN_VIOLATION);
  });

  it('the flow canvas frames a loop of flow steps', () => {
    act(() => { useFlowGraphStore.getState().loadFlow(turnRoundFlowEngine.compileConfigToGraph(FLOW)); });
    render(<div style={{ width: 1440, height: 900 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" /></div>);
    expect(screen.getByTestId('loop-flow-count-loop_b').textContent).toBe('1 flow');
  });
});

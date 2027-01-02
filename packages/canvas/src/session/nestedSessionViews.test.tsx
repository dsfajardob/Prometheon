import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  FlowConfigFile, HandoverRecord, Session, SessionPipelineNodeSummary, SessionPipelineResponse, SessionStatus, SessionTreeRow, SessionViewProps,
} from '@prometheon/contracts';
import { createSpec003ApiClient, isKanbanBoardAvailable, turnRoundFlowEngine, useNavigationStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { SummaryView } from './SummaryView';
import { TurnView } from './TurnView';

const DAEMON = 'http://127.0.0.1:4546';
const TOKEN_VIOLATION = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const AT = { x: 0, y: 0 };

function flow(id: string, cards: boolean, steps: FlowConfigFile['subflow_nodes'] = []): FlowConfigFile {
  return {
    schema_version: 1, flow_id: id, name: id, description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
    start_node: { node_id: 'start', label: 'Start', position: AT }, end_node: { node_id: 'end', label: 'End', position: AT },
    turns: [{ id: 'step_a', order_index: 1, title: 'Work', description: '', ...(cards ? { output_kind: 'Cards' } : {}) }],
    inputs: [], agents: [], loops: [], connections: [], subflow_nodes: steps,
  };
}
const TOP = flow('flw_top', false, [
  { node_id: 'n_build', label: 'Build app', flow_id: 'flw_work', output_kind: 'Text', turn_id: 'step_a', position: AT },
  { node_id: 'n_plan', label: 'Plan it', flow_id: 'flw_plan', output_kind: 'Cards', turn_id: 'step_a', position: AT },
  { node_id: 'n_card', label: 'Per card', flow_id: 'flw_work', output_kind: 'Text', turn_id: 'step_a', position: AT },
]);
const SESSION: Session = makeSession({
  id: 'ses_top', status: 'Running', current_round: 2, launch_snapshot: { flow: TOP, skipped_step_ids: [], launched_at_utc_ms: 1 },
  turns: [
    makeTurn({ id: 'trn_r1', session_id: 'ses_top', step_id: 'step_a', round: 1, status: 'Done', agents: [] }),
    makeTurn({ id: 'trn_r2', session_id: 'ses_top', step_id: 'step_a', round: 2, status: 'Running', agents: [] }),
  ],
  cards: [makeCard({ id: 'crd_1', session_id: 'ses_top', code: 'C-1', title: 'Login', column: 'InProgress' })],
});

const row = (id: string, parent: string | null, attempt: number, status: SessionStatus, more: Partial<SessionTreeRow> = {}): SessionTreeRow => ({
  session_id: id, parent_session_id: parent, parent_node_id: parent === null ? null : 'n_build', attempt, depth: parent === null ? 0 : 1, title: id,
  flow_id: 'flw_work', status, waiting_count: 0, cards_count: 0, tokens: { input_tokens: 0, output_tokens: 0 }, active_ms: 0, ...more,
});
const handover = (child: string, attempt: number, more: Partial<HandoverRecord> = {}): HandoverRecord => ({
  child_session_id: child, parent_session_id: 'ses_top', top_session_id: 'ses_top', parent_node_id: 'n_build', parent_round: 1, parent_iteration: 1, attempt,
  flow_id: 'flw_work', status: 'completed', values: {}, deliveries: [], assets: [], deterministic_note: `Note of ${child}.`, open_items: [], created_at_utc_ms: 5, ...more,
});
// A step run once per card: cards C-1 and C-2 in round 1, C-1 again after it failed, and C-2 in round 2.
// Each row says its card and round; no handover names them.
const card = (id: string, code: string, round: number, attempt: number, status: SessionStatus): SessionTreeRow =>
  row(id, 'ses_top', attempt, status, { parent_node_id: 'n_card', card_code: code, round });
const CARD_ROWS: readonly SessionTreeRow[] = [
  card('ses_c1', 'C-1', 1, 1, 'Failed'),
  card('ses_c2', 'C-2', 1, 1, 'Completed'),
  card('ses_c1_again', 'C-1', 1, 2, 'Completed'),
  card('ses_c2_r2', 'C-2', 2, 1, 'Running'),
];
const TREE_ROWS: readonly SessionTreeRow[] = [
  row('ses_top', null, 1, 'Running'),
  row('ses_a1', 'ses_top', 1, 'Failed'),
  row('ses_a2', 'ses_top', 2, 'Completed', { tokens: { input_tokens: 1200, output_tokens: 300 }, active_ms: 120_000 }),
  row('ses_b1', 'ses_top', 1, 'Running'),
  ...CARD_ROWS,
];
const piece = (r: SessionTreeRow, more: Partial<SessionPipelineNodeSummary> = {}): SessionPipelineNodeSummary => ({
  session: r, active_node_ids: [], waiting_node_ids: [], summary: r.status, started_at_utc_ms: 1, ...more,
});
const PIPELINE: SessionPipelineResponse = {
  top_session_id: 'ses_top',
  tree_flows: [{ flow_id: 'flw_work', flow: flow('flw_work', false) }, { flow_id: 'flw_plan', flow: flow('flw_plan', true) }],
  nodes: [
    piece(TREE_ROWS[0] ?? row('ses_top', null, 1, 'Running')),
    piece(row('ses_w1', 'ses_top', 1, 'Failed'), { card_code: 'C-1', summary: 'Failed · step 1 of 2' }),
    piece(row('ses_w2', 'ses_top', 2, 'Completed'), { card_code: 'C-1', summary: 'Completed · 2 steps done', handover: handover('ses_w2', 2, { deterministic_note: 'Built *login*.', open_items: ['Card C-3 not done'] }) }),
    piece(row('ses_plan', 'ses_top', 1, 'Completed', { parent_node_id: 'n_plan', flow_id: 'flw_plan', title: 'Plan board', cards_count: 1 }), { summary: 'Completed · 1 step done' }),
    piece(row('ses_g', 'ses_w2', 1, 'Completed', { depth: 2 }), { summary: 'Completed · checked' }),
  ],
};
const PLAN_SESSION = makeSession({ id: 'ses_plan', cards: [makeCard({ id: 'crd_p1', session_id: 'ses_plan', code: 'P-1', title: 'Schema', column: 'Done' })] });

const fetchMock = vi.fn(async (url: string): Promise<Response> => {
  const json = (body: unknown): Response => new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } });
  if (url === `${DAEMON}/api/sessions/ses_top/tree`) return json({ top_session_id: 'ses_top', rows: TREE_ROWS, waiting_count: 0, cards_count: 0, tokens: { input_tokens: 0, output_tokens: 0 }, active_ms: 0 });
  if (url === `${DAEMON}/api/sessions/ses_top/handovers`) return json([handover('ses_a1', 1, { status: 'stopped' }), handover('ses_a2', 2)]);
  return new Response(JSON.stringify({ error: 'not here' }), { status: 404 });
});
const VIEW: Omit<SessionViewProps, 'session'> = {
  agents: [], flows: [], selectedTurnId: 'trn_r1', onSelectTurn: (): void => {}, onOpenView: (): void => {}, visibleViewIds: ['summary', 'turn', 'board'], onAddTurn: (): void => {},
};

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  fetchMock.mockClear();
  vi.stubGlobal('fetch', fetchMock);
  vi.stubGlobal('__PROMETHEON_DAEMON_ORIGIN__', DAEMON);
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], gates: [], client: {
    ...createSpec003ApiClient(DAEMON), getSessionPipeline: vi.fn(async () => PIPELINE),
    getSession: vi.fn(async (id: string) => (id === 'ses_plan' ? PLAN_SESSION : SESSION)), connectSessionEvents: () => (): void => {},
  } });
  useNavigationStore.setState({ activeSessionId: null, beforeLeaveGuard: null });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
});

describe('nested session views (1440x900)', () => {
  it('lists the flow steps\' sessions by round, a retry under the attempt that counts, with usage and Open session', async () => {
    render(<SummaryView {...VIEW} session={SESSION} />);
    const round1 = await screen.findByTestId('child-flows-round-1');
    const active = within(round1).getByTestId('child-handover-ses_a2');
    expect(within(active).getByTestId('child-handover-status-ses_a2').textContent).toBe('Finished');
    expect(within(active).getByTestId('child-flow-usage-ses_a2').textContent).toBe('1.5k tok · 2 min 0 s');
    expect(within(active).getByTestId('child-handover-note-ses_a2').textContent).toBe('Note of ses_a2.');
    expect(within(active).getByTestId('child-flow-earlier-ses_a2').textContent).toContain('Attempt 1 · Failed');
    expect(screen.queryByTestId('child-handover-ses_a1')).toBeNull();
    expect(within(screen.getByTestId('child-flows-round-2')).getByTestId('child-handover-ses_b1')).toBeTruthy();
    fireEvent.click(within(active).getByTestId('child-flow-open-ses_a2'));
    await waitFor(() => { expect(useNavigationStore.getState().activeSessionId).toBe('ses_a2'); });
    expect(screen.getByTestId('child-handovers').outerHTML).not.toMatch(TOKEN_VIOLATION);
    cleanup();
    // The Turn view lists its own round only, with no round heading.
    render(<TurnView {...VIEW} session={SESSION} />);
    expect(await screen.findByTestId('child-handover-ses_a2')).toBeTruthy();
    expect(screen.queryByTestId('child-handover-ses_b1')).toBeNull();
    expect(screen.getByTestId('child-flows-round-1').textContent).not.toContain('Round 1');
  });

  it('folds each session inside, under its parent, into the Markdown export', async () => {
    const writeText = vi.fn(async (_text: string): Promise<void> => {});
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    render(<SummaryView {...VIEW} session={SESSION} />);
    // Copied again until the pipeline has been read.
    await waitFor(() => {
      fireEvent.click(screen.getByTestId('summary-copy-markdown'));
      expect(writeText.mock.calls.at(-1)?.[0]).toContain('## Sessions inside');
    });
    const markdown = writeText.mock.calls.at(-1)?.[0] ?? '';
    expect(markdown.slice(markdown.indexOf('## Sessions inside'))).toBe([
      '## Sessions inside', '',
      '- **ses\\_w1**: Failed · step 1 of 2',
      '- **ses\\_w2** (attempt 2): Completed · 2 steps done',
      '  - Handed back: Built \\*login\\*.',
      '  - Left open: Card C-3 not done',
      '  - **ses\\_g**: Completed · checked',
      '- **Plan board**: Completed · 1 step done', '',
    ].join('\n'));
  });

  it('opens Board on a tree whose flows make cards: All boards lanes open the session inside, a card shows who worked it', async () => {
    const bare = makeSession({ id: 'ses_x', cards: [], turns: [] });
    const snap = (cards: boolean): Session => ({ ...bare, launch_snapshot: { flow: TOP, skipped_step_ids: [], launched_at_utc_ms: 1, tree_flows: [{ flow_id: 'flw_plan', flow: flow('flw_plan', cards) }] } });
    expect([snap(true), snap(false), bare].map((session) => isKanbanBoardAvailable({ session }))).toEqual([true, false, false]);

    render(<BoardView {...VIEW} session={SESSION} />);
    // The "inside" chip counts the runs; it opens the list of them.
    const inside = await screen.findByTestId('board-card-inside-C-1');
    expect([inside.textContent, inside.title]).toEqual(['2', 'Worked inside · 2 runs']);
    fireEvent.click(inside);
    expect([...screen.getByTestId('board-card-inside-runs-C-1').querySelectorAll('li')].map((li) => li.getAttribute('data-testid'))).toEqual(['board-card-inside-run-ses_w2', 'board-card-inside-run-ses_w1']);
    fireEvent.click(inside);
    expect(screen.queryByTestId('board-card-inside-runs-C-1')).toBeNull();
    // A card picked on the Board is the one the graph's card strips show, and the other way round.
    fireEvent.click(screen.getByTestId('board-card-C-1'));
    expect(useSessionStore.getState().boardCardFocus['ses_top']).toBe('C-1');
    expect(screen.getByTestId('board-card-C-1').getAttribute('data-focused')).toBe('true');
    act(() => { useSessionStore.getState().focusBoardCard('ses_top', null); });
    expect(screen.getByTestId('board-card-C-1').getAttribute('data-focused')).toBeNull();

    fireEvent.click(screen.getByTestId('board-scope-all'));
    const lane = await screen.findByTestId('board-lane-ses_plan');
    expect(screen.queryByTestId('board-lane-ses_w2')).toBeNull();
    fireEvent.click(await within(lane).findByTestId('board-lane-card-ses_plan-P-1'));
    expect(useSessionStore.getState().boardCardFocus['ses_plan']).toBe('P-1');
    await waitFor(() => { expect(useNavigationStore.getState().activeSessionId).toBe('ses_plan'); });
    expect(useNavigationStore.getState().activeSessionTab).toBe('board');
    expect(lane.outerHTML).not.toMatch(TOKEN_VIOLATION);
  });

  it('files a card\'s retry under that card and each run under the round its row says', async () => {
    const twoCards: Session = { ...SESSION, cards: [...SESSION.cards, makeCard({ id: 'crd_2', session_id: 'ses_top', code: 'C-2', title: 'Signup', column: 'InProgress' })] };
    const client = useSessionStore.getState().client;
    if (client == null) throw new Error('no client');
    // The pipeline's own card code is left out: the row's is read.
    const pipeline: SessionPipelineResponse = { ...PIPELINE, nodes: [...PIPELINE.nodes, ...CARD_ROWS.map((r) => piece(r, { summary: r.session_id }))] };
    useSessionStore.setState({ sessions: [twoCards], client: { ...client, getSessionPipeline: vi.fn(async () => pipeline) } });

    render(<SummaryView {...VIEW} session={twoCards} />);
    const round1 = await screen.findByTestId('child-flows-round-1');
    const again = within(round1).getByTestId('child-handover-ses_c1_again');
    expect(within(again).getByTestId('child-flow-card-ses_c1_again').textContent).toBe('C-1');
    expect(within(again).getByTestId('child-flow-earlier-ses_c1_again').textContent).toContain('Attempt 1 · Failed');
    const other = within(round1).getByTestId('child-handover-ses_c2');
    expect(within(other).getByTestId('child-flow-card-ses_c2').textContent).toBe('C-2');
    expect(within(other).queryByTestId('child-flow-earlier-ses_c2')).toBeNull();
    expect(screen.queryByTestId('child-handover-ses_c1')).toBeNull();
    expect(within(screen.getByTestId('child-flows-round-2')).getByTestId('child-handover-ses_c2_r2')).toBeTruthy();
    cleanup();

    render(<BoardView {...VIEW} session={twoCards} />);
    // Each card's "inside" chip opens the runs filed under it.
    const runs = async (code: string): Promise<(string | null)[]> => {
      fireEvent.click(await screen.findByTestId(`board-card-inside-${code}`));
      const rows = [...screen.getByTestId(`board-card-inside-runs-${code}`).querySelectorAll('li')].map((li) => li.getAttribute('data-testid'));
      fireEvent.click(screen.getByTestId(`board-card-inside-${code}`));
      return rows;
    };
    expect(await runs('C-2')).toEqual(['board-card-inside-run-ses_c2_r2', 'board-card-inside-run-ses_c2']);
    expect((await runs('C-1')).filter((id) => id?.includes('ses_c1') === true)).toEqual(['board-card-inside-run-ses_c1_again', 'board-card-inside-run-ses_c1']);
    fireEvent.click(screen.getByTestId('board-card-inside-C-2'));
    expect(screen.getByTestId('board-card-inside-run-ses_c2_r2').textContent).toContain('Round 2 · Attempt 1');
  });
});

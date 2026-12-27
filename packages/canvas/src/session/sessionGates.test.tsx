import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { OpenGate, Session, SessionCard, SessionTurn } from '@prometheon/contracts';
import { createSpec003ApiClient, useAttentionStore, useSessionStore } from '@prometheon/domain';
import type { AttentionRow } from '@prometheon/domain';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { BoardView } from './BoardView';
import { PersonalizedTurnDialog } from './PersonalizedTurnDialog';
import { buildSessionGraphTopology } from './SessionGraphView';
import { TurnView } from './TurnView';
import { TurnGateBanner } from './TurnGateBanner';
import { SessionControlConfirm } from './SessionPauseBanner';
import { setLocale } from '@prometheon/ui';

const TURN: SessionTurn = {
  id: 'trn_build', session_id: 'ses_g', order_index: 0, round: 1, title: 'Build', requires: 'Spec',
  output_spec: { requirement: 'Optional', expected_kind: 'Text', description: '' },
  human_gate: true, loop_label: null, status: 'WaitingForYou', started_at_utc_ms: null, ended_at_utc_ms: null,
  duration_ms: 0, tokens: { input_tokens: 0, output_tokens: 0 }, agents: [], outputs: [], conversation: [], activity: [],
};

function card(id: string, code: string): SessionCard {
  return {
    id, session_id: 'ses_g', code, title: `Card ${code}`, brief: '', column: 'Backlog', tags: [], depends_on_codes: [],
    author_name: 'Planner', round: 1, iteration: 0, max_iterations: 3, size: 'M', commits_count: 0,
    passed_qa_first_try: false, sent_back_count: 0, total_tokens: 0, updated_at_utc_ms: 1,
  };
}

const SESSION: Session = {
  id: 'ses_g', project_id: null, flow_id: null, project_name: 'demo', title: 'Gates', brief: '', status: 'NeedsYou',
  yolo_enabled: false, delivered_round: 0, current_round: 1, delivery_policy: 'AfterEachRoundIntegration',
  commit_author_mode: 'KeepAgentName', active_turn_id: 'trn_build', linked_run_id: null, turns: [TURN],
  cards: [card('card_1', 'C-1'), card('card_2', 'C-2')], timeline: [], assets: [], created_at_utc_ms: 1, updated_at_utc_ms: 2,
};

function gate(kind: OpenGate['kind'], version: number): OpenGate {
  return { gate_id: 'gate_1', session_id: 'ses_g', kind, version, prompt: `Decide ${kind}`, turn_id: 'trn_build', card_id: null, opened_at_utc_ms: 1 };
}

let openGates: OpenGate[] = [];
// What the daemon lists: a row per open gate, else the waiting turn's own row.
const TURN_ROW = {
  id: 'att_turn_trn_build', kind: 'HumanReviewGate' as const, session_id: 'ses_g', session_title: 'Gates', project_name: 'demo',
  turn_id: 'trn_build', sentence: "Turn 'Build' requires human review", action_label: 'Review', waiting_since_utc_ms: 2,
};
// The same turn as a plain wait: Home goes on with it in place (a review without a gate opens the turn).
const WAIT_ROW: AttentionRow = { ...TURN_ROW, kind: 'TurnWaitingForYou', sentence: "Turn 'Build' is waiting for your input", action_label: 'Continue' };
let turnRow: AttentionRow = TURN_ROW;
const attention = (): unknown => ({
  items: openGates.length === 0 ? [turnRow] : openGates.map((g) => ({
    id: `att_gate_${g.gate_id}`, kind: 'HumanReviewGate', session_id: g.session_id, session_title: 'Gates', project_name: 'demo',
    turn_id: g.turn_id, sentence: g.prompt, action_label: 'Approve', waiting_since_utc_ms: 1, gate: g,
  })),
  notices: [], activity: [],
});
let attentionFails = false;
let decideReply: { status: number; body: unknown } = { status: 202, body: {} };
const posts: { url: string; body: unknown }[] = [];
const patches: string[] = [];

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
}

beforeEach(() => {
  openGates = [];
  turnRow = TURN_ROW;
  attentionFails = false;
  decideReply = { status: 202, body: {} };
  posts.length = 0;
  patches.length = 0;
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit): Promise<Response> => {
    if (url.endsWith('/api/attention')) {
      if (attentionFails) return json({ error: 'A workspace store is locked' }, 500);
      return json(attention());
    }
    if (init?.method === 'PATCH') {
      patches.push(url);
      return json(SESSION);
    }
    if (init?.method === 'POST') {
      posts.push({ url, body: JSON.parse(typeof init.body === 'string' ? init.body : '') });
      return json(decideReply.body, decideReply.status);
    }
    return json(SESSION);
  }));
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client: createSpec003ApiClient('http://daemon') });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
});

const VIEW_PROPS = {
  session: SESSION, agents: [], flows: [], selectedTurnId: 'trn_build', onSelectTurn: (): void => {},
  onOpenView: (): void => {}, visibleViewIds: ['turn', 'board'] as const, onAddTurn: (): void => {},
};

describe('human gates in the session views', () => {
  it('Wait for me is saved on the turn config', async () => {
    const onCreateTurn = vi.fn();
    render(<PersonalizedTurnDialog isOpen mode="create" defaultRound={1} agents={[]} onClose={() => {}} onCreateTurn={onCreateTurn} />);
    fireEvent.change(screen.getByTestId('turn-dialog-title'), { target: { value: 'Review' } });
    fireEvent.click(screen.getByTestId('turn-dialog-wait-for-me'));
    fireEvent.click(screen.getByTestId('turn-dialog-submit'));
    await waitFor(() => { expect(onCreateTurn).toHaveBeenCalledWith(expect.objectContaining({ human_gate: true })); });
  });

  it('Stop here sends a stop decision against the version shown', async () => {
    openGates = [gate('pre_turn_wait_for_me', 2)];
    render(<TurnView {...VIEW_PROPS} />);
    expect((await screen.findByTestId('turn-gate-go-on')).textContent).toBe('Continue');
    fireEvent.click(screen.getByTestId('turn-gate-menu'));
    expect(screen.queryByTestId('turn-gate-send-back')).toBeNull();
    fireEvent.click(screen.getByTestId('turn-gate-stop'));
    expect(posts).toHaveLength(0);
    expect(document.activeElement).toBe(await screen.findByTestId('turn-gate-stop-cancel'));
    fireEvent.click(await screen.findByTestId('turn-gate-stop-accept'));
    await waitFor(() => { expect(posts).toHaveLength(1); });
    expect(posts[0]).toEqual({
      url: 'http://daemon/api/sessions/ses_g/gates/gate_1/decide',
      body: { expected_version: 2, round: 1, decision: { decision: 'stop' } },
    });
  });

  it('a review gate offers Send back only when a step feeds the review', async () => {
    openGates = [{ ...gate('node_human_review', 1), sends_back: false }];
    render(<TurnView {...VIEW_PROPS} />);
    expect((await screen.findByTestId('turn-gate-go-on')).textContent).toBe('Approve');
    fireEvent.click(screen.getByTestId('turn-gate-menu'));
    expect(screen.queryByTestId('turn-gate-send-back')).toBeNull();
    cleanup();
    openGates = [gate('node_human_review', 1)];
    render(<TurnView {...VIEW_PROPS} />);
    fireEvent.click(await screen.findByTestId('turn-gate-menu'));
    expect(await screen.findByTestId('turn-gate-send-back')).toBeTruthy();
  });

  it('select-cards sends the chosen cards', async () => {
    openGates = [{ ...gate('select_items', 1), turn_id: null }];
    render(<BoardView {...VIEW_PROPS} />);
    fireEvent.click(await screen.findByTestId('board-choose-C-2'));
    fireEvent.click(screen.getByTestId('board-select-gate-submit'));
    await waitFor(() => { expect(posts).toHaveLength(1); });
    expect(posts[0]).toEqual({
      url: 'http://daemon/api/sessions/ses_g/gates/gate_1/select-cards',
      body: { expected_version: 1, round: 1, card_ids: ['card_2'] },
    });
  });

  it('a 409 shows the newer version when stale and drops the gate when closed', async () => {
    openGates = [gate('approve_output', 1)];
    render(<TurnView {...VIEW_PROPS} />);
    decideReply = { status: 409, body: { error: 'The gate changed', reason: 'stale', current_version: 3 } };
    openGates = [gate('approve_output', 3)];
    fireEvent.click(await screen.findByTestId('turn-gate-go-on'));
    expect((await screen.findByTestId('gate-notice')).textContent).toContain('here it is again');
    expect(screen.getByTestId('turn-gate-banner')).toBeDefined();
    expect(useSessionStore.getState().gates?.[0]?.version).toBe(3);

    decideReply = { status: 409, body: { error: 'Already decided', reason: 'closed', current_version: 4 } };
    openGates = [];
    fireEvent.click(screen.getByTestId('turn-gate-go-on'));
    await waitFor(() => { expect(screen.queryByTestId('turn-gate-banner')).toBeNull(); });
    expect(screen.queryByTestId('gate-notice')).toBeNull();
    expect(posts.map((p) => p.body)).toEqual([
      { expected_version: 1, round: 1, decision: { decision: 'approve' } },
      { expected_version: 3, round: 1, decision: { decision: 'approve' } },
    ]);
  });

  it('Home resolve with gates not yet read decides the gate and never marks the turn done', async () => {
    openGates = [gate('approve_output', 1)];
    expect(useSessionStore.getState().gates).toBeNull();
    // The row Home showed before the gate opened: the turn's own.
    await useSessionStore.getState().resolveAttentionItem(TURN_ROW, 'approve');
    expect(patches).toEqual([]);
    expect(posts).toEqual([{
      url: 'http://daemon/api/sessions/ses_g/gates/gate_1/decide',
      body: { expected_version: 1, round: 1, decision: { decision: 'approve' } },
    }]);
  });

  it('Home never decides a select-cards gate it finds on the re-read: it opens the Board', async () => {
    turnRow = WAIT_ROW;
    const onOpenSession = vi.fn();
    render(
      <HomeOverviewPage
        sessions={[SESSION]} agents={[]} projects={[]} onOpenSession={onOpenSession}
        onResolveAttention={(item, decision) => useSessionStore.getState().resolveAttentionItem(item, decision)}
        onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn().mockResolvedValue(true)}
      />,
    );
    await waitFor(() => { expect(useSessionStore.getState().gates).toEqual([]); });
    openGates = [gate('select_items', 1)];
    fireEvent.click(screen.getByTestId(`attention-resolve-${TURN_ROW.id}`));
    await waitFor(() => { expect(onOpenSession).toHaveBeenCalledWith('ses_g', 'board'); });
    expect(posts).toEqual([]);
    expect(patches).toEqual([]);
    expect(screen.queryByTestId(`attention-resolve-${TURN_ROW.id}`)).toBeNull();
  });

  it('Home mounted before the daemon client arrives reads the gates when it does (a cold start)', async () => {
    openGates = [gate('select_items', 1)];
    useSessionStore.setState({ client: null });
    // The list an earlier read left, before the gate opened.
    useAttentionStore.setState({ items: [WAIT_ROW], loaded: true });
    render(
      <HomeOverviewPage
        sessions={[SESSION]} agents={[]} projects={[]} onOpenSession={vi.fn()}
        onResolveAttention={(item, decision) => useSessionStore.getState().resolveAttentionItem(item, decision)}
        onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn().mockResolvedValue(true)}
      />,
    );
    // With no gates read the row offers the turn's own action.
    expect(screen.getByTestId(`attention-resolve-${TURN_ROW.id}`)).toBeTruthy();
    act(() => { useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon')); });
    // A select-cards gate is never decided from Home: once it is read the action is gone.
    await waitFor(() => { expect(screen.queryByTestId(`attention-resolve-${TURN_ROW.id}`)).toBeNull(); });
  });

  it('a failed gate read says so with Try again, and the last good list keeps the turn usable', async () => {
    attentionFails = true;
    render(<TurnView {...VIEW_PROPS} />);
    expect((await screen.findByTestId('turn-gates-read-failed')).textContent).toContain('Could not read decisions');
    expect(screen.queryByText('Approve & Continue')).toBeNull();
    attentionFails = false;
    fireEvent.click(screen.getByTestId('turn-gates-retry'));
    await waitFor(() => { expect(screen.queryByTestId('turn-gates-read-failed')).toBeNull(); });
    expect(screen.getByText('Approve & Continue')).toBeDefined();
    attentionFails = true;
    expect(await useSessionStore.getState().loadGates()).toBe(false);
    expect(await screen.findByTestId('turn-gates-read-failed')).toBeDefined();
    expect(screen.getByText('Approve & Continue')).toBeDefined();
  });

  it('unticking Wait for me while it is open says to decide it first', () => {
    useSessionStore.setState({ gates: [gate('pre_turn_wait_for_me', 1)] });
    render(<PersonalizedTurnDialog isOpen mode="edit" initialTurn={TURN} defaultRound={1} agents={[]} onClose={() => {}} onCreateTurn={() => {}} />);
    expect(screen.queryByTestId('turn-dialog-open-wait')).toBeNull();
    fireEvent.click(screen.getByTestId('turn-dialog-wait-for-me'));
    expect(screen.getByTestId('turn-dialog-open-wait').textContent).toContain('decide it first');
  });

  it('a turn with an open gate offers only the gate decision, never Complete', async () => {
    openGates = [gate('approve_output', 1)];
    render(<TurnView {...VIEW_PROPS} />);
    expect(await screen.findByTestId('turn-gate-banner')).toBeDefined();
    expect(screen.queryByTestId('turn-complete-no-output')).toBeNull();
    expect(screen.queryByText('Record output and complete')).toBeNull();
    expect(screen.queryByTestId('turn-output-label-input')).toBeNull();
  });

  it('a refused decision shows on the banner, and a select-cards gate leads to the Board', async () => {
    openGates = [gate('approve_output', 1)];
    const { unmount } = render(<TurnView {...VIEW_PROPS} />);
    decideReply = { status: 422, body: { error: 'Refused' } };
    fireEvent.click(await screen.findByTestId('turn-gate-go-on'));
    expect((await screen.findByTestId('turn-gate-refused')).getAttribute('role')).toBe('alert');
    unmount();
    openGates = [gate('select_items', 1)];
    await useSessionStore.getState().loadGates();
    const onOpenView = vi.fn();
    render(<TurnView {...VIEW_PROPS} onOpenView={onOpenView} />);
    expect(screen.queryByTestId('turn-gate-go-on')).toBeNull();
    fireEvent.click(await screen.findByTestId('turn-gate-choose-cards'));
    expect(onOpenView).toHaveBeenCalledWith('board');
  });

  it('the graph shows a gate only where one is: Waits for you, or Needs you when open', () => {
    const base = { session: SESSION, filterMode: 'ALL' as const, selectedTurnId: null, heatMode: 'none' as const, showTalkLines: false, onInspect: (): void => {}, onInspectAgent: (): void => {} };
    const closed = buildSessionGraphTopology(base);
    expect(closed.nodes.map((n) => n.type)).toEqual(['graph-terminal', 'graph-turn', 'graph-terminal']);
    const needs = (t: typeof closed): boolean => t.nodes.some((n) => n.type === 'graph-turn' && n.data.needsYou);
    expect(needs(closed)).toBe(false);
    expect(needs(buildSessionGraphTopology({ ...base, gates: [gate('pre_turn_wait_for_me', 1)] }))).toBe(true);
  });

  it('says the gate banner and the stop confirmation in Spanish, keeping the gate prompt as written', () => {
    setLocale('es');
    try {
      render(<TurnGateBanner gate={gate('limit_decision', 1)} onOpenBoard={vi.fn()} drafts={2} />);
      render(<SessionControlConfirm action="finish" onConfirm={vi.fn()} onClose={vi.fn()} />);
      const texts = [
        screen.getByTestId('turn-gate-go-on').textContent, screen.getByRole('region', { name: 'Hace falta una decisión' }).textContent?.includes('Decide limit_decision'),
        screen.getByTestId('session-control-confirm-keep').textContent, screen.getByTestId('session-control-confirm-go').textContent,
      ];
      expect(texts).toEqual(['Continuar', true, 'Seguir', 'Terminar la sesión']);
    } finally {
      setLocale(null);
    }
  });
});

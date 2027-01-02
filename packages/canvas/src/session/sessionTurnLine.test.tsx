import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, SessionTurn, TurnLineResponse } from '@prometheon/contracts';
import { readTurnQuery, turnRoundFlowEngine, useNavigationStore } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { SessionGraphView } from './SessionGraphView';
import { SessionTurnLine } from './SessionTurnLine';

const FORBIDDEN_CLASSES = /\b(?:bg|text|border)-(?:zinc|slate|gray|neutral)-\d|bg-black|bg-white|transition-all|#[0-9a-fA-F]{3,6}\b/;

beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
  Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
});
afterEach(() => {
  cleanup();
  useNavigationStore.getState().resetNavigation();
});

const turns = [
  makeTurn({ id: 'trn_spec', session_id: 'ses_t', title: 'Spec', round: 0, status: 'Done' }),
  makeTurn({ id: 'trn_b1', session_id: 'ses_t', title: 'Build', round: 1, status: 'Done' }),
  makeTurn({ id: 'trn_r1', session_id: 'ses_t', title: 'Check', round: 1, status: 'Done' }),
  makeTurn({ id: 'trn_b2', session_id: 'ses_t', title: 'Build', round: 2, status: 'Running' }),
  makeTurn({ id: 'trn_r2', session_id: 'ses_t', title: 'Check', round: 2, status: 'Pending' }),
];
const session = makeSession({ id: 'ses_t', turns, active_turn_id: 'trn_b2', current_round: 2 });

function lineOf(): TurnLineResponse {
  return {
    turns: turns.map((t) => ({
      turn_id: t.id, order_index: 0, round: t.round, title: t.title, status: t.status, human_gate: false,
      gate_waiting: t.id === 'trn_b2', progress: t.id === 'trn_b2' ? { done: 2, total: 5 } : { done: 0, total: 1 },
      facts: t.id === 'trn_b2' ? ['5 cards'] : [], duration_ms: 0, tokens: 0,
    })),
    live_turn_id: 'trn_b2',
    last_seq: 9,
    agent_names: {},
  };
}

/** Spec hands on through a select_items gate, Build through approve_card, Review through approve_output. */
const GATED_FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_line_gates', name: 'Gates', description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
  end_node: { node_id: 'end', label: 'End', position: { x: 900, y: 0 } },
  turns: [
    { id: 's_spec', order_index: 1, title: 'Spec', description: '', gate: { kind: 'select_items' } },
    { id: 's_build', order_index: 2, title: 'Implementation', description: '', gate: { kind: 'approve_card' } },
    { id: 's_review', order_index: 3, title: 'Review', description: '', gate: { kind: 'approve_output' } },
    { id: 's_ship', order_index: 4, title: 'Integration', description: '' },
  ],
  inputs: [], agents: [], loops: [], connections: [],
};

describe('Session turn line (1440x900)', () => {
  it('says only the gate it waits at now waits: one it went past reads passed, one ahead is a plain outline', async () => {
    // As on the ghost-merge Board: the cards were chosen, Implementation runs and its cards wait for review.
    const status: ReadonlyMap<string, SessionTurn['status']> = new Map([['s_spec', 'Done'], ['s_build', 'Running']]);
    const gated = GATED_FLOW.turns.map((t, i) => makeTurn({ id: `trn_${t.id}`, session_id: 'ses_g', step_id: t.id, title: t.title, order_index: i, round: 0, status: status.get(t.id) ?? 'Pending' }));
    const line: TurnLineResponse = {
      turns: gated.map((t) => ({
        turn_id: t.id, order_index: t.order_index, round: 0, title: t.title, status: t.status, human_gate: false,
        gate_waiting: t.id === 'trn_s_build', progress: { done: 0, total: 1 }, facts: [], duration_ms: 0, tokens: 0,
      })),
      live_turn_id: 'trn_s_build',
      last_seq: 3,
      agent_names: {},
    };
    const client = { getTurnLine: vi.fn(() => Promise.resolve(line)) };
    const gatedSession = makeSession({ id: 'ses_g', turns: gated, active_turn_id: 'trn_s_build', launch_snapshot: { flow: GATED_FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 } });
    render(<SessionTurnLine session={gatedSession} selectedTurnId={null} onSelectTurn={vi.fn()} client={client} />);
    await waitFor(() => { expect(screen.getByTestId('turn-line-gate-trn_s_review').getAttribute('data-gate-state')).toBe('waiting'); });
    const gate = (id: string): readonly [string | null, string | null, string | null, boolean] => {
      const el = screen.getByTestId(`turn-line-gate-${id}`);
      const diamond = el.querySelector('svg')?.getAttribute('class') ?? '';
      return [el.getAttribute('data-gate-kind'), el.getAttribute('data-gate-state'), el.getAttribute('title'), /\bfill-/.test(diamond)];
    };
    expect(gate('trn_s_build')).toEqual(['select_items', 'passed', 'Passed', true]);
    expect(gate('trn_s_review')).toEqual(['approve_card', 'waiting', 'Waits for you here', true]);
    expect(gate('trn_s_ship')).toEqual(['approve_output', 'ahead', 'Will wait for you here', false]);
    expect(screen.getAllByTitle('Waits for you here')).toHaveLength(1);
  });


  it('collapses older rounds into one circle that expands on click', () => {
    const { container } = render(<SessionTurnLine session={session} selectedTurnId="trn_b2" onSelectTurn={vi.fn()} client={null} />);
    const older = screen.getByTestId('turn-line-round-1');
    expect(older.getAttribute('aria-expanded')).toBe('false');
    expect(screen.queryByTestId('turn-line-node-trn_b1')).toBeNull();
    expect(screen.getByTestId('turn-line-node-trn_b2').getAttribute('data-status')).toBe('running');
    fireEvent.click(older);
    expect(screen.getByTestId('turn-line-node-trn_b1')).toBeDefined();
    expect(screen.getByTestId('turn-line-round-1').getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByTestId('turn-line-gate-trn_r2-line').getAttribute('data-started')).toBe('false');
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });

  it('draws each status as a ring around a number in the page ink, never a number on a solid status fill', () => {
    const statuses = ['Done', 'Running', 'WaitingForYou', 'Failed'] as const;
    const ringed = statuses.map((status, i) => makeTurn({ id: `trn_${status}`, session_id: 'ses_c', title: `Step ${String(i)}`, round: 0, status }));
    render(<SessionTurnLine session={makeSession({ id: 'ses_c', turns: ringed })} selectedTurnId={null} onSelectTurn={vi.fn()} client={null} />);
    for (const turn of ringed) {
      const circle = screen.getByTestId(`turn-line-node-${turn.id}`).querySelector('span.rounded-full');
      const classes = (circle?.className ?? '').split(' ');
      expect(classes).toContain('text-foreground');
      expect(classes).toContain('border-2');
      expect(classes.some((c) => /^border-status-/.test(c))).toBe(true);
      expect(classes.some((c) => /^bg-status-[a-z]+$/.test(c))).toBe(false);
    }
  });

  it('shows the server progress, the facts on hover and a quiet gate action, and Back to live returns to the live turn', async () => {
    const client = { getTurnLine: vi.fn(() => Promise.resolve(lineOf())) };
    const onSelectTurn = vi.fn();
    const onOpenGate = vi.fn();
    render(<SessionTurnLine session={session} selectedTurnId="trn_spec" onSelectTurn={onSelectTurn} onOpenGate={onOpenGate} client={client} />);
    await waitFor(() => {
      expect(screen.getByTestId('turn-line-progress-trn_b2').getAttribute('data-progress')).toBe('2/5');
    });
    expect(client.getTurnLine).toHaveBeenCalledWith('ses_t');
    // The figures are no caption under the circle: they show in its hover card and stay in its name for a screen reader.
    expect(screen.getByTestId('turn-line-facts-trn_b2').textContent).toContain('5 cards');
    expect(screen.getByTestId('turn-line-facts-trn_b2').className).toBe('sr-only');
    expect(screen.queryByTestId('turn-line-facts-tip-trn_b2')).toBeNull();
    fireEvent.mouseEnter(screen.getByTestId('turn-line-node-trn_b2'));
    expect(screen.getByTestId('turn-line-facts-tip-trn_b2').textContent).toContain('5 cards');
    // The gate's button is not filled: the one filled action is where the decision is made.
    expect(screen.getByTestId('turn-line-gate-action').getAttribute('data-variant')).toBe('secondary');
    fireEvent.click(screen.getByTestId('turn-line-gate-action'));
    expect(onOpenGate).toHaveBeenCalledWith('trn_b2');
    fireEvent.click(screen.getByTestId('turn-line-back-to-live'));
    expect(onSelectTurn).toHaveBeenCalledWith('trn_b2');
  });

  it('keeps the picked turn in the address and highlights its slice on the graph without changing the run', () => {
    useNavigationStore.getState().setActiveTurnId('trn_b1');
    expect(readTurnQuery()).toBe('trn_b1');
    expect(new URLSearchParams(window.location.search).get('turn')).toBe('trn_b1');
    render(
      <div style={{ width: 1440, height: 900 }}>
        <SessionGraphView session={session} selectedTurnId="trn_b1" onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />
      </div>,
    );
    expect(screen.getByTestId('graph-node-trn_b1').getAttribute('data-selected')).toBe('true');
    expect(screen.getByTestId('graph-node-trn_b2').getAttribute('data-selected')).toBe('false');
    expect(session.active_turn_id).toBe('trn_b2');
    useNavigationStore.getState().openSession('ses_t');
    useNavigationStore.getState().openSession('ses_other');
    expect(readTurnQuery()).toBeNull();
  });
});

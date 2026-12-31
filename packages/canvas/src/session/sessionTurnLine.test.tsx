import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TurnLineResponse } from '@prometheon/contracts';
import { readTurnQuery, useNavigationStore } from '@prometheon/domain';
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

describe('Session turn line (1440x900)', () => {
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

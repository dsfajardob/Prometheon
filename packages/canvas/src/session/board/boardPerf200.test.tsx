import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { BoardColumn, Session, SessionCard, SessionViewProps } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { BoardView } from '../BoardView';
import { setBoardCardRenderProbe } from './BoardCard';

const S = 'ses_perf200';
const COLUMNS: readonly BoardColumn[] = ['Backlog', 'InProgress', 'ToTest', 'HumanReview', 'Done', 'Blocked'];
const NO_AGENTS: SessionViewProps['agents'] = [];

function cards(): SessionCard[] {
  return Array.from({ length: 200 }, (_, i) => {
    const code = `K-${String(i + 1)}`;
    return makeCard({
      id: `crd_${code}`, session_id: S, code, title: `Card ${code}`, column: COLUMNS[i % COLUMNS.length] ?? 'Backlog',
      // A chain of dependencies, tags and criteria: the faces carry chips, as a real Board does.
      depends_on_codes: i > 5 && i % 7 === 0 ? [`K-${String(i - 5)}`] : [], tags: i % 3 === 0 ? ['site'] : [],
      acceptance_criteria: i % 2 === 0 ? 'One\nTwo' : null, assigned_agent_name: i % 4 === 0 ? 'Builder' : null,
    });
  });
}

function view(session: Session): ReactElement {
  return <BoardView session={session} agents={NO_AGENTS} flows={[]} selectedTurnId={null} visibleViewIds={['board']} onSelectTurn={() => {}} onOpenView={() => {}} onAddTurn={() => {}} />;
}

const rendered: string[] = [];

beforeEach(() => {
  rendered.length = 0;
  setBoardCardRenderProbe((code) => { rendered.push(code); });
  useSessionStore.setState({ sessions: [], gates: [], cardMoves: {}, boardCardFocus: {} });
});
afterEach(() => {
  setBoardCardRenderProbe(null);
  cleanup();
});

describe('a Board of 200 cards (W8-BOARD §5.14)', () => {
  it('mounts every card once, and a change re-renders only the faces it changes', () => {
    const session = makeSession({ id: S, status: 'Running', cards: cards() });
    useSessionStore.setState({ sessions: [session] });
    const { rerender } = render(view(session));
    expect(screen.getAllByRole('listitem')).toHaveLength(200);
    expect(new Set(rendered).size).toBe(200);
    expect(rendered).toHaveLength(200);

    // A session update that changes one card re-renders that one card.
    rendered.length = 0;
    const next: Session = { ...session, updated_at_utc_ms: session.updated_at_utc_ms + 1, cards: session.cards.map((c) => (c.code === 'K-9' ? { ...c, title: 'Renamed' } : c)) };
    rerender(view(next));
    expect(rendered).toEqual(['K-9']);
    expect(screen.getByTestId('board-card-K-9').textContent).toContain('Renamed');

    // The pointer entering or leaving a card re-renders none.
    rendered.length = 0;
    fireEvent.mouseEnter(screen.getByTestId('board-card-K-20'));
    fireEvent.pointerEnter(screen.getByTestId('board-card-K-20'));
    fireEvent.mouseLeave(screen.getByTestId('board-card-K-20'));
    expect(rendered).toEqual([]);

    // Moving the cursor re-renders the card it leaves and the card it reaches.
    act(() => { useSessionStore.getState().focusBoardCard(S, 'K-30'); });
    rendered.length = 0;
    act(() => { useSessionStore.getState().focusBoardCard(S, 'K-31'); });
    expect([...rendered].sort()).toEqual(['K-30', 'K-31']);

    // Off-screen cards skip layout and paint.
    expect(screen.getByTestId('board-card-K-200').className).toContain('[content-visibility:auto]');
  });

  it('lights the relations of a "waits on" chip with one render of each card, and clears them the same way', () => {
    const session = makeSession({ id: S, status: 'Running', cards: cards() });
    useSessionStore.setState({ sessions: [session] });
    render(view(session));
    const chip = screen.getAllByTestId(/^board-card-blocked-deps-/)[0];
    if (chip === undefined) throw new Error('expected a card that waits');
    rendered.length = 0;
    fireEvent.pointerEnter(chip);
    // Every card takes a mark (related or dimmed) once, and none twice.
    expect(new Set(rendered).size).toBe(rendered.length);
    expect(rendered).toHaveLength(200);
    rendered.length = 0;
    fireEvent.pointerLeave(chip);
    expect(rendered).toHaveLength(200);
  });
});

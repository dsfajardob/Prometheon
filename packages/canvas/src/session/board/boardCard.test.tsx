import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { OpenGate, Session, SessionCard, SessionViewProps } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { BoardView } from '../BoardView';
import { resetCardPeek, showInPeek } from '../cardPeek';

const S = 'ses_card_face';
const TOKEN_VIOLATION = /(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{6}\b|transition-all|dark:/;
const LONG = 'Download button on the hero, with a fallback link for browsers that block downloads, and a note under it that says what the file is';

const card = (code: string, extra: Partial<SessionCard> = {}): SessionCard =>
  makeCard({ id: `crd_${code}`, session_id: S, code, title: `Card ${code}`, ...extra });

const props = (session: Session): SessionViewProps => ({
  session, agents: [], flows: [], selectedTurnId: null,
  onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['board'], onAddTurn: () => {},
});

const review: OpenGate = { gate_id: 'gat_r', session_id: S, kind: 'approve_output', version: 1, prompt: 'Approve K-2', card_id: 'crd_K-2', opened_at_utc_ms: 1 };

beforeEach(() => {
  useSessionStore.setState({ sessions: [], gates: [], cardMoves: {}, boardCardFocus: {} });
});
afterEach(() => { cleanup(); resetCardPeek(); });

describe('a Board card (W8-BOARD §5.4)', () => {
  it('says one signal line with one action, keeps the full title and names the agent and its face', () => {
    const session = makeSession({
      id: S, status: 'Running',
      cards: [
        card('K-1', { column: 'InProgress', title: LONG, assigned_agent_name: 'Builder', column_entered_at_utc_ms: Date.now() }),
        // A review and a failure at once: the review speaks, the failure waits in the panel.
        card('K-2', { column: 'HumanReview', sent_back_count: 1 }),
        card('K-3', { column: 'Backlog' }),
      ],
      card_failures: { 'crd_K-2': { kind: 'cli_exit', summary: 'The CLI stopped', retryable: true, at_utc_ms: 1 } },
    });
    useSessionStore.setState({ sessions: [session], gates: [review] });
    const { container } = render(<BoardView {...props(session)} />);

    const k2 = screen.getByTestId('board-card-K-2');
    expect(k2.querySelectorAll('[data-testid^="board-card-signal-"]')).toHaveLength(1);
    const signal = screen.getByTestId('board-card-signal-K-2');
    expect([signal.dataset['kind'], signal.dataset['tone']]).toEqual(['review', 'warning']);
    expect(signal.textContent).toContain('Waits for your review');
    expect(within(signal).getAllByRole('button').map((b) => b.dataset['testid'])).toEqual(['board-approve-K-2']);
    expect(screen.queryByTestId('board-card-failure-K-2')).toBeNull();
    // The only other buttons on a face are the title, the menu and the chips that open something.
    const loose = [...k2.querySelectorAll('button')].filter((b) => !signal.contains(b)).map((b) => b.dataset['testid']);
    expect(loose).toEqual(['board-card-menu-K-2']);

    // The title is cut at three lines; the whole of it is in its title.
    const k1 = screen.getByTestId('board-card-K-1');
    expect(k1.querySelector('h4')?.title).toBe(LONG);
    expect(k1.querySelector('h4')?.textContent).toBe(LONG);
    expect(k1.querySelector('h4 > *')?.className).toContain('line-clamp-3');
    // The agent is named by its face: a title on the slot, the name on the picture.
    const agent = screen.getByTestId('board-card-agent-K-1');
    expect(agent.title).toBe('Builder');
    expect(within(agent).getByRole('img').getAttribute('aria-label')).toContain('Builder');
    // A card with nothing to say has no signal line and no chip row.
    expect(screen.queryByTestId('board-card-signal-K-3')).toBeNull();
    expect(screen.queryByTestId('board-card-agent-K-3')).toBeNull();
    expect(container.innerHTML).not.toMatch(TOKEN_VIOLATION);
  });

  it('speaks key, title, stage, light and signal, and keeps one tab stop that follows the cursor', () => {
    const session = makeSession({
      id: S, status: 'Running',
      cards: [card('K-1', { column: 'InProgress' }), card('K-2', { column: 'HumanReview' }), card('K-3', { column: 'Backlog' })],
      active_nodes: [{ node_id: 'n_1', card_ids: ['crd_K-1'], active_count: 1 }],
    });
    useSessionStore.setState({ sessions: [session], gates: [review] });
    render(<BoardView {...props(session)} />);

    const k1 = screen.getByTestId('board-card-K-1');
    expect(k1.getAttribute('role')).toBe('listitem');
    expect(k1.getAttribute('aria-label')).toBe('K-1, Card K-1. In progress. Working.');
    expect(screen.getByTestId('board-card-K-2').getAttribute('aria-label')).toBe('K-2, Card K-2. Human review. Waits for review. Waits for your review.');
    expect(screen.getByTestId('board-card-light-K-1').dataset['live']).toBe('true');
    expect(screen.getByTestId('session-view-board').querySelector('[data-testid="board-lanes"]')?.getAttribute('aria-label')).toBe('Board');
    expect(screen.getAllByRole('list').map((list) => list.getAttribute('aria-label'))).toContain('In progress, 1 card');

    // One tab stop: the first card, then the cursor's.
    const stops = (): readonly string[] => [...document.querySelectorAll('[data-part="board-card"][tabindex="0"]')].map((el) => el.getAttribute('data-testid') ?? '');
    expect(stops()).toEqual(['board-card-K-3']);
    fireEvent.click(screen.getByTestId('board-card-K-2'));
    expect(stops()).toEqual(['board-card-K-2']);
    expect(screen.getByTestId('board-card-K-2').dataset['focused']).toBe('true');
    // The cursor is an outline, not a ring: a look with no card elevation would drop a ring with the shadow.
    expect(screen.getByTestId('board-card-K-2').className).toContain('outline-ring/60');
    expect(screen.getByTestId('board-card-K-2').className).not.toMatch(/(^|\s)ring-/u);
    act(() => { useSessionStore.getState().focusBoardCard(S, null); });
    expect(stops()).toEqual(['board-card-K-3']);
  });

  it('marks the open card’s relations without dimming the Board; only the "waits on" chip dims the rest', () => {
    const session = makeSession({
      id: S, status: 'Running',
      cards: [card('K-1'), card('K-2', { depends_on_codes: ['K-1'] }), card('K-3')],
    });
    useSessionStore.setState({ sessions: [session] });
    render(<BoardView {...props(session)} />);
    const hover = (code: string): string | undefined => screen.getByTestId(`board-card-${code}`).dataset['hover'];
    act(() => { showInPeek('crd_K-2', () => {}); });
    expect(screen.getByTestId('board-card-K-2').getAttribute('aria-current')).toBe('true');
    // The open card keeps its selected look; what it waits on is related; nothing is dimmed.
    expect([hover('K-1'), hover('K-2'), hover('K-3')]).toEqual(['related', undefined, undefined]);
    // The chip lights the same relations and dims the rest while it is pointed at.
    fireEvent.pointerEnter(screen.getByTestId('board-card-blocked-deps-K-2'));
    expect([hover('K-1'), hover('K-3')]).toEqual(['related', 'dimmed']);
    fireEvent.pointerLeave(screen.getByTestId('board-card-blocked-deps-K-2'));
    expect([hover('K-1'), hover('K-2'), hover('K-3')]).toEqual(['related', undefined, undefined]);
  });

  it('lets the chips give way in a narrow row: each truncates with its words in the title, "+N" keeps its width', () => {
    const tags = ['a-rather-long-tag-name', 'another-long-tag', 'third-tag', 'fourth-tag', 'fifth-tag'];
    const session = makeSession({ id: S, status: 'Running', cards: [card('K-1', { column: 'InProgress', tags })] });
    useSessionStore.setState({ sessions: [session] });
    render(<BoardView {...props(session)} />);
    const row = screen.getByTestId('board-card-chips-K-1');
    const chips = [...row.children].filter((el): el is HTMLElement => el instanceof HTMLElement);
    const more = screen.getByTestId('board-card-more-K-1');
    expect(chips.at(-1)).toBe(more);
    expect(more.className).toContain('shrink-0');
    for (const chip of chips.slice(0, -1)) {
      expect(chip.className).toContain('min-w-0');
      expect(chip.querySelector('.truncate')).not.toBeNull();
      expect(chip.title).toContain(chip.textContent ?? '-');
    }
  });

  it('draws the lanes as fixed columns that scroll sideways, each column on its own', () => {
    const session = makeSession({ id: S, cards: [card('K-1')] });
    useSessionStore.setState({ sessions: [session] });
    render(<BoardView {...props(session)} />);
    const lanes = screen.getByTestId('board-lanes');
    expect(lanes.className).toContain('overflow-x-auto');
    // The columns narrow to fit: 288 px at most, 228 px at least; below that the lanes scroll.
    expect(lanes.firstElementChild?.className.split(/\s+/u)).toEqual(expect.arrayContaining(['min-w-min', 'auto-cols-[minmax(14.25rem,18rem)]']));
    expect(screen.getByTestId('board-col-Backlog').className).not.toMatch(/\b(w-72|shrink-0)\b/u);
    const backlogBody = within(screen.getByTestId('board-col-Backlog')).getByRole('list');
    expect(backlogBody.className).toContain('overflow-y-auto');
    // An empty stage says nothing; its header still counts.
    expect(screen.getByTestId('board-col-Done').textContent).toBe('Done0');
    expect(screen.getByTestId('board-col-glyph-Done').dataset['shape']).toBe('check');
  });
});
